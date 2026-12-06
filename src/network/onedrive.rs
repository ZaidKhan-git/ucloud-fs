use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use rand::Rng;
use reqwest::header::{AUTHORIZATION, CONTENT_RANGE, CONTENT_TYPE, RANGE, RETRY_AFTER};
use reqwest::{Client, Response, StatusCode};
use serde::Deserialize;
use tracing::{info, warn};

use crate::error::VfsError;
use crate::network::client::{
    BackoffConfig, ChunkUploadResult, GoogleAbout, GoogleChangeItem, GoogleChangesList,
    GoogleFileInput, GoogleFileList, GoogleFileMetadata, GoogleStorageQuota, GoogleUser,
};
use crate::network::limiter::{MultiTierLimiter, OpKind, ProviderRateProfile, QuotaCost};
use crate::network::provider::{BatchDeleteItem, BatchDeleteResult, BatchDeleteStatus};

const DEFAULT_GRAPH_BASE_URL: &str = "https://graph.microsoft.com/v1.0";
const FOLDER_MIME: &str = "application/vnd.google-apps.folder";

/// Microsoft Graph OneDrive client sharing the global `MultiTierLimiter` and exponential backoff.
pub struct OneDriveClient {
    http: Client,
    limiter: Arc<MultiTierLimiter>,
    base_url: String,
    backoff: BackoffConfig,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphDrive {
    #[serde(default)]
    quota: Option<GraphQuota>,
    #[serde(default)]
    owner: Option<GraphOwner>,
}

#[derive(Debug, Deserialize)]
struct GraphQuota {
    #[serde(default)]
    total: Option<u64>,
    #[serde(default)]
    used: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct GraphOwner {
    #[serde(default)]
    user: Option<GraphUser>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphUser {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphDeltaResponse {
    #[serde(default)]
    value: Vec<GraphDriveItem>,
    #[serde(rename = "@odata.nextLink", default)]
    next_link: Option<String>,
    #[serde(rename = "@odata.deltaLink", default)]
    delta_link: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphDriveItem {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    last_modified_date_time: Option<String>,
    #[serde(default)]
    parent_reference: Option<GraphParentRef>,
    #[serde(default)]
    folder: Option<serde_json::Value>,
    #[serde(default)]
    file: Option<GraphFileFacet>,
    #[serde(default)]
    deleted: Option<serde_json::Value>,
    #[serde(default)]
    web_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphParentRef {
    #[serde(default)]
    id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphFileFacet {
    #[serde(default)]
    mime_type: Option<String>,
}

impl GraphDriveItem {
    fn into_metadata(self) -> GoogleFileMetadata {
        let is_folder = self.folder.is_some();
        let mime_type = if is_folder {
            FOLDER_MIME.to_string()
        } else {
            self.file
                .and_then(|f| f.mime_type)
                .unwrap_or_else(|| "application/octet-stream".to_string())
        };
        let parents = self
            .parent_reference
            .and_then(|p| p.id)
            .map(|pid| vec![pid]);
        GoogleFileMetadata {
            id: self.id,
            name: self.name,
            mime_type,
            size: self.size.map(|s| s.to_string()),
            modified_time: self.last_modified_date_time,
            parents,
            trashed: Some(self.deleted.is_some()),
            app_properties: None,
            web_view_link: self.web_url,
        }
    }
}

impl OneDriveClient {
    pub fn new(limiter: Arc<MultiTierLimiter>) -> Result<Self, VfsError> {
        Self::with_endpoints(
            limiter,
            DEFAULT_GRAPH_BASE_URL.to_string(),
            BackoffConfig::default(),
        )
    }

    pub fn with_endpoints(
        limiter: Arc<MultiTierLimiter>,
        base_url: String,
        backoff: BackoffConfig,
    ) -> Result<Self, VfsError> {
        let http = Client::builder()
            .pool_max_idle_per_host(16)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| VfsError::InternalFault(format!("Failed to build OneDrive HTTP client: {e}")))?;

        Ok(Self {
            http,
            limiter,
            base_url: base_url.trim_end_matches('/').to_string(),
            backoff,
        })
    }

    #[must_use]
    pub fn limiter(&self) -> &Arc<MultiTierLimiter> {
        &self.limiter
    }

    async fn execute_request<F, Fut>(
        &self,
        account_id: &str,
        cost: QuotaCost,
        make_req: F,
    ) -> Result<Response, VfsError>
    where
        F: FnMut(Client) -> Fut,
        Fut: std::future::Future<Output = Result<Response, reqwest::Error>>,
    {
        let op_kind = match cost {
            QuotaCost::FilesCreate | QuotaCost::FilesUpdate => OpKind::Mutation,
            _ => OpKind::Read,
        };
        self.execute_request_kind(account_id, cost, op_kind, make_req).await
    }

    async fn execute_request_kind<F, Fut>(
        &self,
        account_id: &str,
        cost: QuotaCost,
        op_kind: OpKind,
        mut make_req: F,
    ) -> Result<Response, VfsError>
    where
        F: FnMut(Client) -> Fut,
        Fut: std::future::Future<Output = Result<Response, reqwest::Error>>,
    {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let _permit = self
                .limiter
                .acquire_budget_for(account_id, cost, op_kind, ProviderRateProfile::OneDrive)
                .await?;
            match make_req(self.http.clone()).await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() || status.as_u16() == 308 {
                        if op_kind == OpKind::Mutation {
                            self.limiter
                                .record_mutation_success(account_id, ProviderRateProfile::OneDrive);
                        }
                        return Ok(resp);
                    }
                    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                        if attempt >= self.backoff.max_attempts {
                            return Err(VfsError::InternalFault(format!("OneDrive HTTP {status}")));
                        }
                        let retry_after = resp
                            .headers()
                            .get(RETRY_AFTER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.parse::<u64>().ok())
                            .map(Duration::from_secs);
                        let wait = if op_kind == OpKind::Mutation && status == StatusCode::TOO_MANY_REQUESTS {
                            self.limiter.record_mutation_throttle(
                                account_id,
                                ProviderRateProfile::OneDrive,
                                retry_after,
                            )
                        } else {
                            let exp = self.backoff.base_ms.saturating_mul(2u64.saturating_pow(attempt - 1));
                            let jitter: u64 = rand::thread_rng().gen_range(0..=150);
                            let w = retry_after.unwrap_or_else(|| {
                                Duration::from_millis((exp + jitter).min(self.backoff.max_backoff_ms))
                            });
                            self.limiter.trip_account_cooldown(account_id, w).await;
                            w
                        };
                        warn!(account = %account_id, status = %status, attempt, "OneDrive retry backoff");
                        drop(_permit);
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    if status == StatusCode::NOT_FOUND {
                        return Err(VfsError::NotFound("OneDrive item not found".to_string()));
                    }
                    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                        return Err(VfsError::PermissionDenied(format!("OneDrive auth failed ({status})")));
                    }
                    return Err(VfsError::InternalFault(format!("OneDrive HTTP {status}")));
                }
                Err(e) => {
                    if attempt >= self.backoff.max_attempts {
                        return Err(VfsError::InternalFault(format!("OneDrive network error: {e}")));
                    }
                    let exp = self.backoff.base_ms.saturating_mul(2u64.saturating_pow(attempt - 1));
                    let wait = Duration::from_millis(exp.min(self.backoff.max_backoff_ms));
                    self.limiter.trip_account_cooldown(account_id, wait).await;
                    drop(_permit);
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    pub async fn get_about(&self, account_id: &str, access_token: &str) -> Result<GoogleAbout, VfsError> {
        let url = format!("{}/me/drive", self.base_url);
        let auth = format!("Bearer {access_token}");
        let resp = self
            .execute_request(account_id, QuotaCost::AboutGet, |c| {
                let u = url.clone();
                let a = auth.clone();
                async move { c.get(&u).header(AUTHORIZATION, a).send().await }
            })
            .await?;
        let drive: GraphDrive = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse OneDrive drive info: {e}")))?;

        Ok(GoogleAbout {
            storage_quota: drive.quota.map(|q| GoogleStorageQuota {
                limit: q.total.map(|v| v.to_string()),
                usage: q.used.map(|v| v.to_string()),
                usage_in_drive: q.used.map(|v| v.to_string()),
                usage_in_drive_trash: None,
            }),
            user: drive.owner.and_then(|o| o.user).map(|u| GoogleUser {
                email_address: u.email,
                display_name: u.display_name,
            }),
        })
    }

    pub async fn get_start_page_token(&self, account_id: &str, access_token: &str) -> Result<String, VfsError> {
        let url = format!("{}/me/drive/root/delta?token=latest", self.base_url);
        let auth = format!("Bearer {access_token}");
        let resp = self
            .execute_request(account_id, QuotaCost::AboutGet, |c| {
                let u = url.clone();
                let a = auth.clone();
                async move { c.get(&u).header(AUTHORIZATION, a).send().await }
            })
            .await?;
        let body: GraphDeltaResponse = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse OneDrive delta token: {e}")))?;
        Ok(body.delta_link.unwrap_or_else(|| format!("{}/me/drive/root/delta", self.base_url)))
    }

    pub async fn list_files_page(
        &self,
        account_id: &str,
        access_token: &str,
        page_token: Option<&str>,
        _page_size: u32,
    ) -> Result<GoogleFileList, VfsError> {
        let url = page_token
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{}/me/drive/root/delta", self.base_url));
        let auth = format!("Bearer {access_token}");
        let resp = self
            .execute_request(account_id, QuotaCost::FilesList, |c| {
                let u = url.clone();
                let a = auth.clone();
                async move { c.get(&u).header(AUTHORIZATION, a).send().await }
            })
            .await?;
        let page: GraphDeltaResponse = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse OneDrive list: {e}")))?;
        let files = page
            .value
            .into_iter()
            .filter(|i| i.deleted.is_none() && !i.name.is_empty())
            .map(GraphDriveItem::into_metadata)
            .collect();
        Ok(GoogleFileList {
            next_page_token: page.next_link,
            files,
        })
    }

    pub async fn list_changes(
        &self,
        account_id: &str,
        access_token: &str,
        page_token: &str,
    ) -> Result<GoogleChangesList, VfsError> {
        let url = if page_token.starts_with("http") {
            page_token.to_string()
        } else {
            format!("{}/me/drive/root/delta?token={page_token}", self.base_url)
        };
        let auth = format!("Bearer {access_token}");
        let resp = self
            .execute_request(account_id, QuotaCost::ChangesList, |c| {
                let u = url.clone();
                let a = auth.clone();
                async move { c.get(&u).header(AUTHORIZATION, a).send().await }
            })
            .await?;
        let page: GraphDeltaResponse = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse OneDrive delta: {e}")))?;

        let changes = page
            .value
            .into_iter()
            .map(|item| {
                let removed = item.deleted.is_some();
                let file_id = item.id.clone();
                GoogleChangeItem {
                    file_id,
                    removed: Some(removed),
                    file: if removed { None } else { Some(item.into_metadata()) },
                }
            })
            .collect();
        Ok(GoogleChangesList {
            new_start_page_token: page.delta_link,
            next_page_token: page.next_link,
            changes,
        })
    }

    pub async fn get_file_metadata(
        &self,
        account_id: &str,
        access_token: &str,
        file_id: &str,
    ) -> Result<GoogleFileMetadata, VfsError> {
        let url = format!("{}/me/drive/items/{file_id}", self.base_url);
        let auth = format!("Bearer {access_token}");
        let resp = self
            .execute_request(account_id, QuotaCost::FilesGet, |c| {
                let u = url.clone();
                let a = auth.clone();
                async move { c.get(&u).header(AUTHORIZATION, a).send().await }
            })
            .await?;
        let item: GraphDriveItem = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse OneDrive metadata: {e}")))?;
        Ok(item.into_metadata())
    }

    pub async fn download_stream(
        &self,
        account_id: &str,
        access_token: &str,
        file_id: &str,
        byte_range: Option<(u64, u64)>,
    ) -> Result<Response, VfsError> {
        let url = format!("{}/me/drive/items/{file_id}/content", self.base_url);
        let auth = format!("Bearer {access_token}");
        let range = byte_range.map(|(s, e)| format!("bytes={s}-{e}"));
        self.execute_request(account_id, QuotaCost::MediaStream, |c| {
            let u = url.clone();
            let a = auth.clone();
            let r = range.clone();
            async move {
                let mut req = c.get(&u).header(AUTHORIZATION, a);
                if let Some(rv) = r {
                    req = req.header(RANGE, rv);
                }
                req.send().await
            }
        })
        .await
    }

    pub async fn delete_file(&self, account_id: &str, access_token: &str, file_id: &str) -> Result<(), VfsError> {
        let url = format!("{}/me/drive/items/{file_id}", self.base_url);
        let auth = format!("Bearer {access_token}");
        let _ = self
            .execute_request(account_id, QuotaCost::FilesUpdate, |c| {
                let u = url.clone();
                let a = auth.clone();
                async move { c.delete(&u).header(AUTHORIZATION, a).send().await }
            })
            .await?;
        Ok(())
    }

    pub async fn rename_file(
        &self,
        account_id: &str,
        access_token: &str,
        file_id: &str,
        new_name: &str,
        _remove_parents: Option<&str>,
        add_parents: Option<&str>,
    ) -> Result<(), VfsError> {
        let url = format!("{}/me/drive/items/{file_id}", self.base_url);
        let auth = format!("Bearer {access_token}");
        let mut body = serde_json::Map::new();
        body.insert("name".to_string(), serde_json::Value::String(new_name.to_string()));
        if let Some(parent) = add_parents {
            body.insert(
                "parentReference".to_string(),
                serde_json::json!({ "id": parent }),
            );
        }
        let payload = serde_json::Value::Object(body);
        let _ = self
            .execute_request(account_id, QuotaCost::FilesUpdate, |c| {
                let u = url.clone();
                let a = auth.clone();
                let p = payload.clone();
                async move {
                    c.patch(&u)
                        .header(AUTHORIZATION, a)
                        .header(CONTENT_TYPE, "application/json")
                        .json(&p)
                        .send()
                        .await
                }
            })
            .await?;
        Ok(())
    }

    pub async fn create_folder(
        &self,
        account_id: &str,
        access_token: &str,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<String, VfsError> {
        let url = match parent_id {
            Some(pid) => format!("{}/me/drive/items/{pid}/children", self.base_url),
            None => format!("{}/me/drive/root/children", self.base_url),
        };
        let auth = format!("Bearer {access_token}");
        let payload = serde_json::json!({
            "name": name,
            "folder": {},
            "@microsoft.graph.conflictBehavior": "replace"
        });
        let resp = self
            .execute_request(account_id, QuotaCost::FilesCreate, |c| {
                let u = url.clone();
                let a = auth.clone();
                let p = payload.clone();
                async move { c.post(&u).header(AUTHORIZATION, a).json(&p).send().await }
            })
            .await?;
        let item: GraphDriveItem = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse OneDrive folder response: {e}")))?;
        Ok(item.id)
    }

    pub async fn initiate_resumable_upload(
        &self,
        account_id: &str,
        access_token: &str,
        metadata: &GoogleFileInput,
    ) -> Result<String, VfsError> {
        let parent_seg = metadata
            .parents
            .as_ref()
            .and_then(|p| p.first())
            .map(|pid| format!("items/{pid}:/{}:/createUploadSession", metadata.name))
            .unwrap_or_else(|| format!("root:/{}:/createUploadSession", metadata.name));
        let url = format!("{}/me/drive/{parent_seg}", self.base_url);
        let auth = format!("Bearer {access_token}");
        let payload = serde_json::json!({
            "item": {
                "@microsoft.graph.conflictBehavior": "replace",
                "name": metadata.name
            }
        });
        let resp = self
            .execute_request(account_id, QuotaCost::FilesCreate, |c| {
                let u = url.clone();
                let a = auth.clone();
                let p = payload.clone();
                async move { c.post(&u).header(AUTHORIZATION, a).json(&p).send().await }
            })
            .await?;

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SessionResp {
            upload_url: String,
        }
        let s: SessionResp = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse OneDrive uploadUrl: {e}")))?;
        info!(account = %account_id, "Initiated OneDrive upload session");
        Ok(s.upload_url)
    }

    pub async fn upload_resumable_chunk_opt(
        &self,
        account_id: &str,
        session_uri: &str,
        chunk: Bytes,
        start_byte: u64,
        end_byte: u64,
        total_size: Option<u64>,
    ) -> Result<ChunkUploadResult, VfsError> {
        let total_str = total_size.map_or_else(|| "*".to_string(), |t| t.to_string());
        let content_range = if chunk.is_empty() {
            format!("bytes */{total_str}")
        } else {
            format!("bytes {start_byte}-{end_byte}/{total_str}")
        };
        let url = session_uri.to_string();
        let resp = self
            .execute_request_kind(account_id, QuotaCost::MediaStream, OpKind::Mutation, |c| {
                let u = url.clone();
                let r = content_range.clone();
                let b = chunk.clone();
                async move { c.put(&u).header(CONTENT_RANGE, r).body(b).send().await }
            })
            .await?;
        let status = resp.status();
        if status == StatusCode::ACCEPTED {
            Ok(ChunkUploadResult::Incomplete { range_end: end_byte })
        } else if status == StatusCode::OK || status == StatusCode::CREATED {
            let item: GraphDriveItem = resp
                .json()
                .await
                .map_err(|e| VfsError::InternalFault(format!("Failed to parse OneDrive completed upload: {e}")))?;
            Ok(ChunkUploadResult::Complete { file_id: item.id })
        } else {
            Err(VfsError::InternalFault(format!("Unexpected OneDrive upload status: {status}")))
        }
    }

    pub async fn upload_resumable_chunk(
        &self,
        account_id: &str,
        session_uri: &str,
        chunk: Bytes,
        start_byte: u64,
        end_byte: u64,
        total_size: u64,
    ) -> Result<ChunkUploadResult, VfsError> {
        self.upload_resumable_chunk_opt(account_id, session_uri, chunk, start_byte, end_byte, Some(total_size))
            .await
    }

    /// Single-shot small-file upload (`<= 4 MB`) via `PUT /me/drive/...:/content`.
    pub async fn upload_single_shot(
        &self,
        account_id: &str,
        access_token: &str,
        metadata: &GoogleFileInput,
        data: Bytes,
        _modified_time_rfc3339: Option<&str>,
    ) -> Result<String, VfsError> {
        let parent_seg = metadata
            .parents
            .as_ref()
            .and_then(|p| p.first())
            .map(|pid| format!("items/{pid}:/{}:/content", metadata.name))
            .unwrap_or_else(|| format!("root:/{}:/content", metadata.name));
        let url = format!("{}/me/drive/{parent_seg}", self.base_url);
        let auth = format!("Bearer {access_token}");
        let resp = self
            .execute_request_kind(account_id, QuotaCost::FilesCreate, OpKind::Mutation, |c| {
                let u = url.clone();
                let a = auth.clone();
                let b = data.clone();
                async move {
                    c.put(&u)
                        .header(AUTHORIZATION, a)
                        .header(CONTENT_TYPE, "application/octet-stream")
                        .body(b)
                        .send()
                        .await
                }
            })
            .await?;

        #[derive(Deserialize)]
        struct ItemResp {
            id: String,
        }
        let parsed: ItemResp = resp.json().await.map_err(|e| {
            VfsError::InternalFault(format!("Failed to parse OneDrive single-shot response: {e}"))
        })?;
        Ok(parsed.id)
    }

    /// Batch-deletes up to 20 OneDrive items per `POST /$batch` Graph request.
    pub async fn delete_batch(
        &self,
        account_id: &str,
        access_token: &str,
        items: &[BatchDeleteItem],
    ) -> Result<Vec<BatchDeleteResult>, VfsError> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!("{}/$batch", self.base_url);
        let auth = format!("Bearer {access_token}");
        let mut all_results = Vec::with_capacity(items.len());

        for chunk in items.chunks(20) {
            let requests: Vec<serde_json::Value> = chunk
                .iter()
                .enumerate()
                .map(|(idx, item)| {
                    serde_json::json!({
                        "id": idx.to_string(),
                        "method": "DELETE",
                        "url": format!("/me/drive/items/{}", item.remote_id),
                    })
                })
                .collect();
            let payload = serde_json::json!({ "requests": requests });

            let resp = self
                .execute_request_kind(account_id, QuotaCost::FilesUpdate, OpKind::Mutation, |c| {
                    let u = url.clone();
                    let a = auth.clone();
                    let p = payload.clone();
                    async move { c.post(&u).header(AUTHORIZATION, a).json(&p).send().await }
                })
                .await?;

            #[derive(Deserialize)]
            struct BatchItemResp {
                id: String,
                status: u16,
                #[serde(default)]
                headers: Option<std::collections::HashMap<String, String>>,
            }
            #[derive(Deserialize)]
            struct BatchResp {
                responses: Vec<BatchItemResp>,
            }
            let parsed: BatchResp = resp.json().await.map_err(|e| {
                VfsError::InternalFault(format!("Failed to parse OneDrive $batch response: {e}"))
            })?;

            let mut by_idx: Vec<Option<BatchDeleteStatus>> = vec![None; chunk.len()];
            for r in parsed.responses {
                if let Ok(idx) = r.id.parse::<usize>()
                    && let Some(slot) = by_idx.get_mut(idx)
                {
                    let retry_after = r.headers.as_ref().and_then(|h| {
                        h.iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))
                            .and_then(|(_, v)| v.parse::<u64>().ok())
                            .map(Duration::from_secs)
                    });
                    let st = match r.status {
                        200 | 202 | 204 | 404 => BatchDeleteStatus::Ok,
                        429 | 500..=599 => BatchDeleteStatus::Retryable {
                            retry_after,
                            error: format!("OneDrive $batch HTTP {}", r.status),
                        },
                        code => BatchDeleteStatus::Permanent {
                            error: format!("OneDrive $batch HTTP {code}"),
                        },
                    };
                    *slot = Some(st);
                }
            }
            for (idx, item) in chunk.iter().enumerate() {
                all_results.push(BatchDeleteResult {
                    remote_id: item.remote_id.clone(),
                    status: by_idx
                        .get(idx)
                        .and_then(|s| s.clone())
                        .unwrap_or(BatchDeleteStatus::Retryable {
                            retry_after: None,
                            error: "Missing item in OneDrive $batch response".to_string(),
                        }),
                });
            }
        }
        Ok(all_results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn test_onedrive_about_upload_and_delta() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me/drive"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "quota": { "total": 5368709120u64, "used": 1024u64 },
                "owner": { "user": { "email": "user@outlook.com", "displayName": "User" } }
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/me/drive/root:/test.bin:/createUploadSession"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "uploadUrl": format!("{}/upload/sess1", server.uri())
            })))
            .mount(&server)
            .await;

        Mock::given(method("PUT"))
            .and(path("/upload/sess1"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "id": "od_item_1",
                "name": "test.bin",
                "size": 5
            })))
            .mount(&server)
            .await;

        let client = OneDriveClient::with_endpoints(
            Arc::new(MultiTierLimiter::new()),
            server.uri(),
            BackoffConfig::default(),
        )
        .unwrap();

        let about = client.get_about("acc", "tok").await.unwrap();
        assert_eq!(about.user.unwrap().email_address.as_deref(), Some("user@outlook.com"));

        let sess = client
            .initiate_resumable_upload(
                "acc",
                "tok",
                &GoogleFileInput {
                    name: "test.bin".to_string(),
                    mime_type: None,
                    parents: None,
                    app_properties: None,
                },
            )
            .await
            .unwrap();
        let res = client
            .upload_resumable_chunk("acc", &sess, Bytes::from_static(b"hello"), 0, 4, 5)
            .await
            .unwrap();
        assert_eq!(res, ChunkUploadResult::Complete { file_id: "od_item_1".to_string() });
    }
}
