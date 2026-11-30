use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use rand::Rng;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, RANGE, RETRY_AFTER};
use reqwest::{Client, Response, StatusCode};
use serde::Deserialize;
use tracing::{info, warn};

use crate::error::VfsError;
use crate::network::client::{
    BackoffConfig, ChunkUploadResult, GoogleAbout, GoogleChangeItem, GoogleChangesList,
    GoogleFileInput, GoogleFileList, GoogleFileMetadata, GoogleStorageQuota, GoogleUser,
};
use crate::network::limiter::{MultiTierLimiter, QuotaCost};

const DEFAULT_RPC_BASE_URL: &str = "https://api.dropboxapi.com/2";
const DEFAULT_CONTENT_BASE_URL: &str = "https://content.dropboxapi.com/2";
const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
const SESSION_PREFIX: &str = "dropbox-session://";

/// Dropbox API v2 client sharing the global `MultiTierLimiter` and exponential backoff.
pub struct DropboxClient {
    http: Client,
    limiter: Arc<MultiTierLimiter>,
    rpc_base_url: String,
    content_base_url: String,
    backoff: BackoffConfig,
}

#[derive(Debug, Deserialize)]
struct DropboxAccount {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<DropboxName>,
}

#[derive(Debug, Deserialize)]
struct DropboxName {
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DropboxSpaceUsage {
    #[serde(default)]
    used: u64,
    #[serde(default)]
    allocation: Option<DropboxAllocation>,
}

#[derive(Debug, Deserialize)]
struct DropboxAllocation {
    #[serde(default)]
    allocated: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct DropboxListFolderResp {
    #[serde(default)]
    entries: Vec<DropboxMetadata>,
    cursor: String,
    #[serde(default)]
    has_more: bool,
}

#[derive(Debug, Deserialize)]
struct DropboxMetadata {
    #[serde(rename = ".tag")]
    tag: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    path_display: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    server_modified: Option<String>,
}

impl DropboxMetadata {
    fn into_google_metadata(self) -> GoogleFileMetadata {
        let is_folder = self.tag == "folder";
        let is_deleted = self.tag == "deleted";
        let id = if self.id.is_empty() {
            self.path_display.clone().unwrap_or_else(|| format!("/{}", self.name))
        } else {
            self.id
        };
        GoogleFileMetadata {
            id,
            name: self.name,
            mime_type: if is_folder {
                FOLDER_MIME.to_string()
            } else {
                "application/octet-stream".to_string()
            },
            size: self.size.map(|s| s.to_string()),
            modified_time: self.server_modified,
            parents: None,
            trashed: Some(is_deleted),
            app_properties: None,
            web_view_link: None,
        }
    }
}

impl DropboxClient {
    pub fn new(limiter: Arc<MultiTierLimiter>) -> Result<Self, VfsError> {
        Self::with_endpoints(
            limiter,
            DEFAULT_RPC_BASE_URL.to_string(),
            DEFAULT_CONTENT_BASE_URL.to_string(),
            BackoffConfig::default(),
        )
    }

    pub fn with_endpoints(
        limiter: Arc<MultiTierLimiter>,
        rpc_base_url: String,
        content_base_url: String,
        backoff: BackoffConfig,
    ) -> Result<Self, VfsError> {
        let http = Client::builder()
            .pool_max_idle_per_host(16)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| VfsError::InternalFault(format!("Failed to build Dropbox HTTP client: {e}")))?;

        Ok(Self {
            http,
            limiter,
            rpc_base_url: rpc_base_url.trim_end_matches('/').to_string(),
            content_base_url: content_base_url.trim_end_matches('/').to_string(),
            backoff,
        })
    }

    async fn execute_request<F, Fut>(
        &self,
        account_id: &str,
        cost: QuotaCost,
        mut make_req: F,
    ) -> Result<Response, VfsError>
    where
        F: FnMut(Client) -> Fut,
        Fut: std::future::Future<Output = Result<Response, reqwest::Error>>,
    {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let _permit = self.limiter.acquire_budget(account_id, cost).await?;
            match make_req(self.http.clone()).await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        return Ok(resp);
                    }
                    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                        if attempt >= self.backoff.max_attempts {
                            return Err(VfsError::InternalFault(format!("Dropbox HTTP {status}")));
                        }
                        let retry_after = resp
                            .headers()
                            .get(RETRY_AFTER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.parse::<u64>().ok())
                            .map(Duration::from_secs);
                        let exp = self.backoff.base_ms.saturating_mul(2u64.saturating_pow(attempt - 1));
                        let jitter: u64 = rand::thread_rng().gen_range(0..=150);
                        let wait = retry_after
                            .unwrap_or_else(|| Duration::from_millis((exp + jitter).min(self.backoff.max_backoff_ms)));
                        warn!(account = %account_id, status = %status, attempt, "Dropbox retry backoff");
                        self.limiter.trip_account_cooldown(account_id, wait).await;
                        drop(_permit);
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    if status == StatusCode::CONFLICT || status == StatusCode::NOT_FOUND {
                        return Err(VfsError::NotFound("Dropbox path/item not found".to_string()));
                    }
                    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                        return Err(VfsError::PermissionDenied(format!("Dropbox auth failed ({status})")));
                    }
                    return Err(VfsError::InternalFault(format!("Dropbox HTTP {status}")));
                }
                Err(e) => {
                    if attempt >= self.backoff.max_attempts {
                        return Err(VfsError::InternalFault(format!("Dropbox network error: {e}")));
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
        let auth = format!("Bearer {access_token}");
        let acc_url = format!("{}/users/get_current_account", self.rpc_base_url);
        let usage_url = format!("{}/users/get_space_usage", self.rpc_base_url);

        let acc_resp = self
            .execute_request(account_id, QuotaCost::AboutGet, |c| {
                let u = acc_url.clone();
                let a = auth.clone();
                async move { c.post(&u).header(AUTHORIZATION, a).send().await }
            })
            .await?;
        let acc: DropboxAccount = acc_resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse Dropbox account: {e}")))?;

        let usage_resp = self
            .execute_request(account_id, QuotaCost::AboutGet, |c| {
                let u = usage_url.clone();
                let a = auth.clone();
                async move { c.post(&u).header(AUTHORIZATION, a).send().await }
            })
            .await?;
        let usage: DropboxSpaceUsage = usage_resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse Dropbox space usage: {e}")))?;

        Ok(GoogleAbout {
            storage_quota: Some(GoogleStorageQuota {
                limit: usage.allocation.and_then(|a| a.allocated).map(|v| v.to_string()),
                usage: Some(usage.used.to_string()),
                usage_in_drive: Some(usage.used.to_string()),
                usage_in_drive_trash: None,
            }),
            user: Some(GoogleUser {
                email_address: acc.email,
                display_name: acc.name.and_then(|n| n.display_name),
            }),
        })
    }

    pub async fn get_start_page_token(&self, account_id: &str, access_token: &str) -> Result<String, VfsError> {
        let url = format!("{}/files/list_folder/get_latest_cursor", self.rpc_base_url);
        let auth = format!("Bearer {access_token}");
        let body = serde_json::json!({ "path": "", "recursive": true });
        let resp = self
            .execute_request(account_id, QuotaCost::AboutGet, |c| {
                let u = url.clone();
                let a = auth.clone();
                let b = body.clone();
                async move { c.post(&u).header(AUTHORIZATION, a).json(&b).send().await }
            })
            .await?;
        #[derive(Deserialize)]
        struct CursorResp {
            cursor: String,
        }
        let c: CursorResp = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse Dropbox cursor: {e}")))?;
        Ok(c.cursor)
    }

    pub async fn list_files_page(
        &self,
        account_id: &str,
        access_token: &str,
        page_token: Option<&str>,
        _page_size: u32,
    ) -> Result<GoogleFileList, VfsError> {
        let auth = format!("Bearer {access_token}");
        let (url, body) = match page_token {
            Some(cursor) => (
                format!("{}/files/list_folder/continue", self.rpc_base_url),
                serde_json::json!({ "cursor": cursor }),
            ),
            None => (
                format!("{}/files/list_folder", self.rpc_base_url),
                serde_json::json!({ "path": "", "recursive": true }),
            ),
        };
        let resp = self
            .execute_request(account_id, QuotaCost::FilesList, |c| {
                let u = url.clone();
                let a = auth.clone();
                let b = body.clone();
                async move { c.post(&u).header(AUTHORIZATION, a).json(&b).send().await }
            })
            .await?;
        let page: DropboxListFolderResp = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse Dropbox list_folder: {e}")))?;
        let files = page
            .entries
            .into_iter()
            .filter(|e| e.tag != "deleted")
            .map(DropboxMetadata::into_google_metadata)
            .collect();
        Ok(GoogleFileList {
            next_page_token: page.has_more.then_some(page.cursor),
            files,
        })
    }

    pub async fn list_changes(
        &self,
        account_id: &str,
        access_token: &str,
        page_token: &str,
    ) -> Result<GoogleChangesList, VfsError> {
        let url = format!("{}/files/list_folder/continue", self.rpc_base_url);
        let auth = format!("Bearer {access_token}");
        let body = serde_json::json!({ "cursor": page_token });
        let resp = self
            .execute_request(account_id, QuotaCost::ChangesList, |c| {
                let u = url.clone();
                let a = auth.clone();
                let b = body.clone();
                async move { c.post(&u).header(AUTHORIZATION, a).json(&b).send().await }
            })
            .await?;
        let page: DropboxListFolderResp = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse Dropbox delta: {e}")))?;
        let changes = page
            .entries
            .into_iter()
            .map(|entry| {
                let removed = entry.tag == "deleted";
                let file_id = if entry.id.is_empty() {
                    entry.path_display.clone().unwrap_or_else(|| format!("/{}", entry.name))
                } else {
                    entry.id.clone()
                };
                GoogleChangeItem {
                    file_id,
                    removed: Some(removed),
                    file: if removed { None } else { Some(entry.into_google_metadata()) },
                }
            })
            .collect();
        Ok(GoogleChangesList {
            new_start_page_token: (!page.has_more).then_some(page.cursor.clone()),
            next_page_token: page.has_more.then_some(page.cursor),
            changes,
        })
    }

    pub async fn get_file_metadata(
        &self,
        account_id: &str,
        access_token: &str,
        file_id: &str,
    ) -> Result<GoogleFileMetadata, VfsError> {
        let url = format!("{}/files/get_metadata", self.rpc_base_url);
        let auth = format!("Bearer {access_token}");
        let body = serde_json::json!({ "path": file_id });
        let resp = self
            .execute_request(account_id, QuotaCost::FilesGet, |c| {
                let u = url.clone();
                let a = auth.clone();
                let b = body.clone();
                async move { c.post(&u).header(AUTHORIZATION, a).json(&b).send().await }
            })
            .await?;
        let meta: DropboxMetadata = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse Dropbox metadata: {e}")))?;
        Ok(meta.into_google_metadata())
    }

    pub async fn download_stream(
        &self,
        account_id: &str,
        access_token: &str,
        file_id: &str,
        byte_range: Option<(u64, u64)>,
    ) -> Result<Response, VfsError> {
        let url = format!("{}/files/download", self.content_base_url);
        let auth = format!("Bearer {access_token}");
        let api_arg = serde_json::json!({ "path": file_id }).to_string();
        let range = byte_range.map(|(s, e)| format!("bytes={s}-{e}"));
        self.execute_request(account_id, QuotaCost::MediaStream, |c| {
            let u = url.clone();
            let a = auth.clone();
            let arg = api_arg.clone();
            let r = range.clone();
            async move {
                let mut req = c.post(&u).header(AUTHORIZATION, a).header("Dropbox-API-Arg", arg);
                if let Some(rv) = r {
                    req = req.header(RANGE, rv);
                }
                req.send().await
            }
        })
        .await
    }

    pub async fn delete_file(&self, account_id: &str, access_token: &str, file_id: &str) -> Result<(), VfsError> {
        let url = format!("{}/files/delete_v2", self.rpc_base_url);
        let auth = format!("Bearer {access_token}");
        let body = serde_json::json!({ "path": file_id });
        let _ = self
            .execute_request(account_id, QuotaCost::FilesUpdate, |c| {
                let u = url.clone();
                let a = auth.clone();
                let b = body.clone();
                async move { c.post(&u).header(AUTHORIZATION, a).json(&b).send().await }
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
        _add_parents: Option<&str>,
    ) -> Result<(), VfsError> {
        let url = format!("{}/files/move_v2", self.rpc_base_url);
        let auth = format!("Bearer {access_token}");
        let to_path = if new_name.starts_with('/') {
            new_name.to_string()
        } else {
            format!("/{new_name}")
        };
        let body = serde_json::json!({ "from_path": file_id, "to_path": to_path, "autorename": false });
        let _ = self
            .execute_request(account_id, QuotaCost::FilesUpdate, |c| {
                let u = url.clone();
                let a = auth.clone();
                let b = body.clone();
                async move { c.post(&u).header(AUTHORIZATION, a).json(&b).send().await }
            })
            .await?;
        Ok(())
    }

    pub async fn create_folder(
        &self,
        account_id: &str,
        access_token: &str,
        name: &str,
        _parent_id: Option<&str>,
    ) -> Result<String, VfsError> {
        let url = format!("{}/files/create_folder_v2", self.rpc_base_url);
        let auth = format!("Bearer {access_token}");
        let path = if name.starts_with('/') { name.to_string() } else { format!("/{name}") };
        let body = serde_json::json!({ "path": path, "autorename": false });
        let resp = self
            .execute_request(account_id, QuotaCost::FilesCreate, |c| {
                let u = url.clone();
                let a = auth.clone();
                let b = body.clone();
                async move { c.post(&u).header(AUTHORIZATION, a).json(&b).send().await }
            })
            .await?;
        #[derive(Deserialize)]
        struct FolderWrap {
            metadata: DropboxMetadata,
        }
        let wrap: FolderWrap = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse Dropbox create_folder: {e}")))?;
        Ok(if wrap.metadata.id.is_empty() {
            wrap.metadata.path_display.unwrap_or(path)
        } else {
            wrap.metadata.id
        })
    }

    pub async fn initiate_resumable_upload(
        &self,
        account_id: &str,
        access_token: &str,
        metadata: &GoogleFileInput,
    ) -> Result<String, VfsError> {
        let url = format!("{}/files/upload_session/start", self.content_base_url);
        let auth = format!("Bearer {access_token}");
        let api_arg = serde_json::json!({ "close": false }).to_string();
        let resp = self
            .execute_request(account_id, QuotaCost::FilesCreate, |c| {
                let u = url.clone();
                let a = auth.clone();
                let arg = api_arg.clone();
                async move {
                    c.post(&u)
                        .header(AUTHORIZATION, a)
                        .header("Dropbox-API-Arg", arg)
                        .header(CONTENT_TYPE, "application/octet-stream")
                        .body(Bytes::new())
                        .send()
                        .await
                }
            })
            .await?;
        #[derive(Deserialize)]
        struct StartResp {
            session_id: String,
        }
        let s: StartResp = resp
            .json()
            .await
            .map_err(|e| VfsError::InternalFault(format!("Failed to parse Dropbox session_id: {e}")))?;
        let target_path = format!("/{}", metadata.name.trim_start_matches('/'));
        info!(account = %account_id, "Initiated Dropbox upload session");
        Ok(format!("{SESSION_PREFIX}{}|{target_path}|{access_token}", s.session_id))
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
        let rest = session_uri
            .strip_prefix(SESSION_PREFIX)
            .ok_or_else(|| VfsError::InternalFault("Invalid Dropbox session URI".to_string()))?;
        let mut parts = rest.splitn(3, '|');
        let session_id = parts.next().unwrap_or_default();
        let target_path = parts.next().unwrap_or("/");
        let access_token = parts.next().unwrap_or_default();
        let auth = format!("Bearer {access_token}");

        let is_final = total_size.is_some_and(|tot| chunk.is_empty() || end_byte + 1 >= tot);
        if is_final {
            let url = format!("{}/files/upload_session/finish", self.content_base_url);
            let api_arg = serde_json::json!({
                "cursor": { "session_id": session_id, "offset": start_byte },
                "commit": { "path": target_path, "mode": "overwrite" }
            })
            .to_string();
            let resp = self
                .execute_request(account_id, QuotaCost::MediaStream, |c| {
                    let u = url.clone();
                    let a = auth.clone();
                    let arg = api_arg.clone();
                    let b = chunk.clone();
                    async move {
                        c.post(&u)
                            .header(AUTHORIZATION, a)
                            .header("Dropbox-API-Arg", arg)
                            .header(CONTENT_TYPE, "application/octet-stream")
                            .body(b)
                            .send()
                            .await
                    }
                })
                .await?;
            let meta: DropboxMetadata = resp
                .json()
                .await
                .map_err(|e| VfsError::InternalFault(format!("Failed to parse Dropbox finish response: {e}")))?;
            let file_id = if meta.id.is_empty() { target_path.to_string() } else { meta.id };
            Ok(ChunkUploadResult::Complete { file_id })
        } else {
            let url = format!("{}/files/upload_session/append_v2", self.content_base_url);
            let api_arg = serde_json::json!({
                "cursor": { "session_id": session_id, "offset": start_byte },
                "close": false
            })
            .to_string();
            let _ = self
                .execute_request(account_id, QuotaCost::MediaStream, |c| {
                    let u = url.clone();
                    let a = auth.clone();
                    let arg = api_arg.clone();
                    let b = chunk.clone();
                    async move {
                        c.post(&u)
                            .header(AUTHORIZATION, a)
                            .header("Dropbox-API-Arg", arg)
                            .header(CONTENT_TYPE, "application/octet-stream")
                            .body(b)
                            .send()
                            .await
                    }
                })
                .await?;
            Ok(ChunkUploadResult::Incomplete { range_end: end_byte })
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn test_dropbox_about_and_upload_session() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/users/get_current_account"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "email": "user@dropbox.com",
                "name": { "display_name": "DB User" }
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/users/get_space_usage"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "used": 2048u64,
                "allocation": { "allocated": 2147483648u64 }
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/files/upload_session/start"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "session_id": "db_sess_1"
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/files/upload_session/finish"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                ".tag": "file",
                "id": "id:db_file_1",
                "name": "test.bin",
                "size": 5
            })))
            .mount(&server)
            .await;

        let client = DropboxClient::with_endpoints(
            Arc::new(MultiTierLimiter::new()),
            server.uri(),
            server.uri(),
            BackoffConfig::default(),
        )
        .unwrap();

        let about = client.get_about("acc", "tok").await.unwrap();
        assert_eq!(about.user.unwrap().email_address.as_deref(), Some("user@dropbox.com"));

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
        assert_eq!(res, ChunkUploadResult::Complete { file_id: "id:db_file_1".to_string() });
    }
}
