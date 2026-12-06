use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use bytes::Bytes;
use dashmap::DashMap;
use hmac::{Hmac, Mac};
use md5::Md5;
use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, CONTENT_TYPE, HOST, RANGE};
use reqwest::{Client, Method, Response};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::error::VfsError;
use crate::network::client::{
    ChunkUploadResult, GoogleAbout, GoogleChangesList, GoogleFileInput, GoogleFileList,
    GoogleFileMetadata, GoogleStorageQuota, GoogleUser,
};
use crate::network::limiter::{MultiTierLimiter, OpKind, ProviderRateProfile, QuotaCost};
use crate::network::provider::{BatchDeleteItem, BatchDeleteResult, BatchDeleteStatus};

type HmacSha256 = Hmac<Sha256>;

const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
const SESSION_PREFIX: &str = "s3-session://";
const MIN_MULTIPART_PART_BYTES: usize = 5 * 1024 * 1024;
pub const DEFAULT_S3_QUOTA_BYTES: u64 = 100 * 1024 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct S3Config {
    pub account_id: String,
    pub bucket: String,
    pub region: String,
    pub endpoint: Option<String>,
    pub prefix: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub force_path_style: bool,
    pub quota_bytes: u64,
}

impl S3Config {
    #[must_use]
    pub fn normalized_prefix(&self) -> String {
        self.prefix.trim_matches('/').to_string()
    }
}

struct S3UploadSession {
    key: String,
    upload_id: Option<String>,
    buffer: Vec<u8>,
    parts: Vec<(u32, String)>,
    total_written: u64,
    next_part_number: u32,
}

/// S3-compatible storage client (AWS S3, Cloudflare R2, MinIO, Backblaze B2, Wasabi).
pub struct S3Client {
    http: Client,
    limiter: Arc<MultiTierLimiter>,
    config: S3Config,
    sessions: DashMap<String, Mutex<S3UploadSession>>,
}

impl S3Client {
    pub fn new(config: S3Config, limiter: Arc<MultiTierLimiter>) -> Result<Self, VfsError> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|e| VfsError::InternalFault(format!("S3 HTTP client init failed: {e}")))?;
        Ok(Self {
            http,
            limiter,
            config,
            sessions: DashMap::new(),
        })
    }

    #[must_use]
    pub fn config(&self) -> &S3Config {
        &self.config
    }

    fn is_path_style(&self) -> bool {
        self.config.force_path_style || self.config.endpoint.is_some()
    }

    fn base_origin(&self) -> String {
        if let Some(ep) = &self.config.endpoint {
            ep.trim_end_matches('/').to_string()
        } else if self.is_path_style() {
            format!("https://s3.{}.amazonaws.com", self.config.region)
        } else {
            format!(
                "https://{}.s3.{}.amazonaws.com",
                self.config.bucket, self.config.region
            )
        }
    }

    fn object_path(&self, key: Option<&str>) -> String {
        let mut path = String::new();
        if self.is_path_style() {
            path.push('/');
            path.push_str(&self.config.bucket);
        }
        if let Some(k) = key {
            let trimmed = k.trim_start_matches('/');
            if !trimmed.is_empty() {
                path.push('/');
                path.push_str(trimmed);
            } else if path.is_empty() {
                path.push('/');
            }
        } else if path.is_empty() {
            path.push('/');
        }
        path
    }

    fn build_key(&self, parent_id: Option<&str>, name: &str, is_folder: bool) -> String {
        let clean_name = name.trim_matches('/');
        let base_prefix = match parent_id {
            Some(p) if !p.is_empty() && p != "root" => p.trim_matches('/').to_string(),
            _ => self.config.normalized_prefix(),
        };
        let mut key = if base_prefix.is_empty() {
            clean_name.to_string()
        } else {
            format!("{base_prefix}/{clean_name}")
        };
        if is_folder && !key.ends_with('/') {
            key.push('/');
        }
        key
    }

    #[must_use]
    pub fn limiter(&self) -> &Arc<MultiTierLimiter> {
        &self.limiter
    }

    async fn send_signed(
        &self,
        method: Method,
        key: Option<&str>,
        query: &[(&str, &str)],
        extra_headers: &[(&str, &str)],
        body: Bytes,
    ) -> Result<Response, VfsError> {
        let (cost, op_kind) = match method {
            Method::GET | Method::HEAD => (QuotaCost::FilesGet, OpKind::Read),
            _ => (QuotaCost::FilesCreate, OpKind::Mutation),
        };
        let _permit = self
            .limiter
            .acquire_budget_for(&self.config.account_id, cost, op_kind, ProviderRateProfile::S3)
            .await?;

        let origin = self.base_origin();
        let raw_path = self.object_path(key);
        let canonical_uri = uri_encode_path(&raw_path);
        let canonical_query = canonical_query_string(query);

        let url = if canonical_query.is_empty() {
            format!("{origin}{canonical_uri}")
        } else {
            format!("{origin}{canonical_uri}?{canonical_query}")
        };

        let host = origin
            .split("://")
            .nth(1)
            .unwrap_or(&origin)
            .split('/')
            .next()
            .unwrap_or(&origin);

        let (amz_date, date_stamp) = sigv4_timestamps();
        let payload_hash = hex::encode(Sha256::digest(&body));

        let mut signed_headers_map: BTreeMap<String, String> = BTreeMap::new();
        signed_headers_map.insert("host".to_string(), host.to_string());
        signed_headers_map.insert("x-amz-content-sha256".to_string(), payload_hash.clone());
        signed_headers_map.insert("x-amz-date".to_string(), amz_date.clone());
        for (k, v) in extra_headers {
            signed_headers_map.insert(k.to_ascii_lowercase(), v.trim().to_string());
        }

        let mut canonical_headers = String::new();
        let mut signed_header_names = Vec::with_capacity(signed_headers_map.len());
        for (k, v) in &signed_headers_map {
            canonical_headers.push_str(k);
            canonical_headers.push(':');
            canonical_headers.push_str(v);
            canonical_headers.push('\n');
            signed_header_names.push(k.as_str());
        }
        let signed_headers_str = signed_header_names.join(";");

        let canonical_request = format!(
            "{}\n{}\n{}\n{}\n{}\n{}",
            method.as_str(),
            canonical_uri,
            canonical_query,
            canonical_headers,
            signed_headers_str,
            payload_hash
        );

        let scope = format!("{date_stamp}/{}/s3/aws4_request", self.config.region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            hex::encode(Sha256::digest(canonical_request.as_bytes()))
        );

        let signing_key = derive_sigv4_key(
            &self.config.secret_access_key,
            &date_stamp,
            &self.config.region,
        )?;
        let mut mac = HmacSha256::new_from_slice(&signing_key)
            .map_err(|e| VfsError::InternalFault(format!("HMAC error: {e}")))?;
        mac.update(string_to_sign.as_bytes());
        let signature = hex::encode(mac.finalize().into_bytes());

        let auth_header = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers_str}, Signature={signature}",
            self.config.access_key_id
        );

        let mut headers = HeaderMap::new();
        headers.insert(
            HOST,
            HeaderValue::from_str(host)
                .map_err(|e| VfsError::InternalFault(format!("Invalid host header: {e}")))?,
        );
        headers.insert(
            HeaderName::from_static("x-amz-date"),
            HeaderValue::from_str(&amz_date)
                .map_err(|e| VfsError::InternalFault(format!("Invalid date header: {e}")))?,
        );
        headers.insert(
            HeaderName::from_static("x-amz-content-sha256"),
            HeaderValue::from_str(&payload_hash)
                .map_err(|e| VfsError::InternalFault(format!("Invalid hash header: {e}")))?,
        );
        headers.insert(
            reqwest::header::AUTHORIZATION,
            HeaderValue::from_str(&auth_header)
                .map_err(|e| VfsError::InternalFault(format!("Invalid auth header: {e}")))?,
        );
        for (k, v) in extra_headers {
            let name = HeaderName::from_bytes(k.as_bytes())
                .map_err(|e| VfsError::InternalFault(format!("Invalid header name {k}: {e}")))?;
            let val = HeaderValue::from_str(v)
                .map_err(|e| VfsError::InternalFault(format!("Invalid header val: {e}")))?;
            headers.insert(name, val);
        }

        let resp = self
            .http
            .request(method, &url)
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| VfsError::InternalFault(format!("S3 request failed: {e}")))?;

        Ok(resp)
    }

    pub async fn test_connection(&self) -> Result<(), VfsError> {
        let resp = self
            .send_signed(Method::HEAD, None, &[], &[], Bytes::new())
            .await?;
        if !resp.status().is_success() {
            let code = resp.status();
            return Err(VfsError::PermissionDenied(format!(
                "S3 HeadBucket failed with status {code}"
            )));
        }
        Ok(())
    }

    pub async fn get_about(
        &self,
        _account_id: &str,
        _access_token: &str,
    ) -> Result<GoogleAbout, VfsError> {
        let mut used_bytes: u64 = 0;
        let mut token: Option<String> = None;
        let prefix = self.config.normalized_prefix();
        let prefix_arg = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}/")
        };

        loop {
            let mut query: Vec<(&str, &str)> = vec![("list-type", "2"), ("max-keys", "1000")];
            if !prefix_arg.is_empty() {
                query.push(("prefix", &prefix_arg));
            }
            if let Some(t) = token.as_deref() {
                query.push(("continuation-token", t));
            }
            let resp = self
                .send_signed(Method::GET, None, &query, &[], Bytes::new())
                .await?;
            if !resp.status().is_success() {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                return Err(VfsError::InternalFault(format!(
                    "S3 ListObjectsV2 failed ({status}): {body}"
                )));
            }
            let xml = resp
                .text()
                .await
                .map_err(|e| VfsError::InternalFault(format!("S3 read body failed: {e}")))?;
            let page = parse_list_objects_v2(&xml)?;
            for item in page.objects {
                used_bytes = used_bytes.saturating_add(item.size);
            }
            if page.is_truncated {
                token = page.next_continuation_token;
                if token.is_none() {
                    break;
                }
            } else {
                break;
            }
        }

        Ok(GoogleAbout {
            user: Some(GoogleUser {
                email_address: Some(self.config.account_id.clone()),
                display_name: Some(format!("S3 ({})", self.config.bucket)),
            }),
            storage_quota: Some(GoogleStorageQuota {
                limit: Some(self.config.quota_bytes.to_string()),
                usage: Some(used_bytes.to_string()),
                usage_in_drive: None,
                usage_in_drive_trash: None,
            }),
        })
    }

    pub async fn get_start_page_token(
        &self,
        _account_id: &str,
        _access_token: &str,
    ) -> Result<String, VfsError> {
        Ok("s3-static".to_string())
    }

    pub async fn list_files_page(
        &self,
        _account_id: &str,
        _access_token: &str,
        page_token: Option<&str>,
        page_size: u32,
    ) -> Result<GoogleFileList, VfsError> {
        let prefix = self.config.normalized_prefix();
        let prefix_arg = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}/")
        };
        let max_keys = page_size.clamp(1, 1000).to_string();
        let mut query: Vec<(&str, &str)> = vec![("list-type", "2"), ("max-keys", &max_keys)];
        if !prefix_arg.is_empty() {
            query.push(("prefix", &prefix_arg));
        }
        if let Some(t) = page_token {
            query.push(("continuation-token", t));
        }

        let resp = self
            .send_signed(Method::GET, None, &query, &[], Bytes::new())
            .await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(VfsError::InternalFault(format!(
                "S3 list_files_page failed ({status}): {body}"
            )));
        }
        let xml = resp
            .text()
            .await
            .map_err(|e| VfsError::InternalFault(format!("S3 XML read failed: {e}")))?;
        let parsed = parse_list_objects_v2(&xml)?;

        let mut seen_folders: HashSet<String> = HashSet::new();
        let mut files: Vec<GoogleFileMetadata> = Vec::new();

        for obj in parsed.objects {
            let rel = if !prefix_arg.is_empty() {
                obj.key.strip_prefix(&prefix_arg).unwrap_or(&obj.key)
            } else {
                obj.key.as_str()
            };
            if rel.is_empty() {
                continue;
            }

            let is_explicit_folder = rel.ends_with('/');
            let trimmed_rel = rel.trim_end_matches('/');
            let parts: Vec<&str> = trimmed_rel.split('/').collect();

            // Synthesize intermediate virtual folders so nested S3 keys always have parents.
            let folder_depth = if is_explicit_folder {
                parts.len()
            } else {
                parts.len().saturating_sub(1)
            };

            let mut cur_prefix = prefix_arg.clone();
            let mut parent_id: Option<String> = None;
            for seg in parts.iter().take(folder_depth) {
                if seg.is_empty() {
                    continue;
                }
                let folder_key = format!("{cur_prefix}{seg}/");
                if seen_folders.insert(folder_key.clone()) {
                    files.push(GoogleFileMetadata {
                        id: folder_key.clone(),
                        name: (*seg).to_string(),
                        mime_type: FOLDER_MIME.to_string(),
                        size: None,
                        parents: parent_id.as_ref().map(|p| vec![p.clone()]),
                        modified_time: obj.last_modified.clone(),
                        web_view_link: None,
                        trashed: Some(false),
                        app_properties: None,
                    });
                }
                parent_id = Some(folder_key);
                cur_prefix = format!("{cur_prefix}{seg}/");
            }

            if !is_explicit_folder {
                let name = parts.last().copied().unwrap_or(trimmed_rel).to_string();
                files.push(GoogleFileMetadata {
                    id: obj.key,
                    name,
                    mime_type: "application/octet-stream".to_string(),
                    size: Some(obj.size.to_string()),
                    parents: parent_id.map(|p| vec![p]),
                    modified_time: obj.last_modified.clone(),
                    web_view_link: None,
                    trashed: Some(false),
                    app_properties: None,
                });
            }
        }

        Ok(GoogleFileList {
            next_page_token: if parsed.is_truncated {
                parsed.next_continuation_token
            } else {
                None
            },
            files,
        })
    }

    pub async fn list_changes(
        &self,
        _account_id: &str,
        _access_token: &str,
        _page_token: &str,
    ) -> Result<GoogleChangesList, VfsError> {
        Ok(GoogleChangesList {
            next_page_token: None,
            new_start_page_token: Some("s3-static".to_string()),
            changes: Vec::new(),
        })
    }

    pub async fn get_file_metadata(
        &self,
        _account_id: &str,
        _access_token: &str,
        file_id: &str,
    ) -> Result<GoogleFileMetadata, VfsError> {
        let is_folder = file_id.ends_with('/');
        let name = file_id
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or(file_id)
            .to_string();
        if is_folder {
            return Ok(GoogleFileMetadata {
                id: file_id.to_string(),
                name,
                mime_type: FOLDER_MIME.to_string(),
                size: None,
                parents: None,
                modified_time: None,
                web_view_link: None,
                trashed: Some(false),
                app_properties: None,
            });
        }
        let resp = self
            .send_signed(Method::HEAD, Some(file_id), &[], &[], Bytes::new())
            .await?;
        if !resp.status().is_success() {
            return Err(VfsError::NotFound(format!(
                "S3 object '{file_id}' not found ({})",
                resp.status()
            )));
        }
        let size = resp
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string);
        Ok(GoogleFileMetadata {
            id: file_id.to_string(),
            name,
            mime_type: "application/octet-stream".to_string(),
            size,
            parents: None,
            modified_time: None,
            web_view_link: None,
            trashed: Some(false),
            app_properties: None,
        })
    }

    pub async fn download_stream(
        &self,
        _account_id: &str,
        _access_token: &str,
        file_id: &str,
        byte_range: Option<(u64, u64)>,
    ) -> Result<Response, VfsError> {
        let range_val;
        let extra = if let Some((start, end)) = byte_range {
            range_val = format!("bytes={start}-{end}");
            vec![(RANGE.as_str(), range_val.as_str())]
        } else {
            Vec::new()
        };
        let resp = self
            .send_signed(Method::GET, Some(file_id), &[], &extra, Bytes::new())
            .await?;
        if !resp.status().is_success() {
            return Err(VfsError::InternalFault(format!(
                "S3 GetObject '{file_id}' failed ({})",
                resp.status()
            )));
        }
        Ok(resp)
    }

    pub async fn delete_file(
        &self,
        _account_id: &str,
        _access_token: &str,
        file_id: &str,
    ) -> Result<(), VfsError> {
        let resp = self
            .send_signed(Method::DELETE, Some(file_id), &[], &[], Bytes::new())
            .await?;
        if !resp.status().is_success() && resp.status().as_u16() != 404 {
            return Err(VfsError::InternalFault(format!(
                "S3 DeleteObject '{file_id}' failed ({})",
                resp.status()
            )));
        }
        Ok(())
    }

    pub async fn create_folder(
        &self,
        _account_id: &str,
        _access_token: &str,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<String, VfsError> {
        let key = self.build_key(parent_id, name, true);
        let resp = self
            .send_signed(Method::PUT, Some(&key), &[], &[], Bytes::new())
            .await?;
        if !resp.status().is_success() {
            return Err(VfsError::InternalFault(format!(
                "S3 create_folder '{key}' failed ({})",
                resp.status()
            )));
        }
        Ok(key)
    }

    pub async fn rename_file(
        &self,
        _account_id: &str,
        _access_token: &str,
        file_id: &str,
        new_name: &str,
        _remove_parents: Option<&str>,
        add_parents: Option<&str>,
    ) -> Result<(), VfsError> {
        let is_folder = file_id.ends_with('/');
        let derived_parent = match add_parents {
            Some("root") => {
                let p = self.config.normalized_prefix();
                if p.is_empty() { None } else { Some(p) }
            }
            Some(p) if !p.is_empty() => Some(p.trim_matches('/').to_string()),
            _ => {
                let trimmed = file_id.trim_end_matches('/');
                trimmed
                    .rsplit_once('/')
                    .map(|(dir, _)| dir.to_string())
            }
        };
        let dest_key = self.build_key(derived_parent.as_deref(), new_name, is_folder);
        if dest_key == file_id {
            return Ok(());
        }

        if !is_folder {
            let copy_source = uri_encode_path(&format!("/{}/{file_id}", self.config.bucket));
            let resp = self
                .send_signed(
                    Method::PUT,
                    Some(&dest_key),
                    &[],
                    &[("x-amz-copy-source", &copy_source)],
                    Bytes::new(),
                )
                .await?;
            if !resp.status().is_success() {
                return Err(VfsError::InternalFault(format!(
                    "S3 CopyObject '{file_id}' -> '{dest_key}' failed ({})",
                    resp.status()
                )));
            }
            self.delete_file("", "", file_id).await?;
            return Ok(());
        }

        // Folder rename: move all objects under `file_id` prefix to `dest_key`.
        let mut token: Option<String> = None;
        let mut keys_to_move = Vec::new();
        loop {
            let mut query: Vec<(&str, &str)> = vec![("list-type", "2"), ("prefix", file_id)];
            if let Some(t) = token.as_deref() {
                query.push(("continuation-token", t));
            }
            let resp = self
                .send_signed(Method::GET, None, &query, &[], Bytes::new())
                .await?;
            if !resp.status().is_success() {
                return Err(VfsError::InternalFault(format!(
                    "S3 folder rename list failed ({})",
                    resp.status()
                )));
            }
            let xml = resp.text().await.unwrap_or_default();
            let parsed = parse_list_objects_v2(&xml)?;
            for obj in parsed.objects {
                keys_to_move.push(obj.key);
            }
            if parsed.is_truncated {
                token = parsed.next_continuation_token;
                if token.is_none() {
                    break;
                }
            } else {
                break;
            }
        }
        if keys_to_move.is_empty() {
            keys_to_move.push(file_id.to_string());
        }
        for old_k in keys_to_move {
            let suffix = old_k.strip_prefix(file_id).unwrap_or("");
            let new_k = format!("{dest_key}{suffix}");
            let copy_source = uri_encode_path(&format!("/{}/{old_k}", self.config.bucket));
            let resp = self
                .send_signed(
                    Method::PUT,
                    Some(&new_k),
                    &[],
                    &[("x-amz-copy-source", &copy_source)],
                    Bytes::new(),
                )
                .await?;
            if !resp.status().is_success() {
                return Err(VfsError::InternalFault(format!(
                    "S3 folder CopyObject '{old_k}' -> '{new_k}' failed ({})",
                    resp.status()
                )));
            }
            self.delete_file("", "", &old_k).await?;
        }
        Ok(())
    }

    pub async fn initiate_resumable_upload(
        &self,
        _account_id: &str,
        _access_token: &str,
        metadata: &GoogleFileInput,
    ) -> Result<String, VfsError> {
        let parent = metadata.parents.as_ref().and_then(|v| v.first()).map(String::as_str);
        let key = self.build_key(parent, &metadata.name, false);
        let session_uri = format!("{SESSION_PREFIX}{}", Uuid::new_v4());
        self.sessions.insert(
            session_uri.clone(),
            Mutex::new(S3UploadSession {
                key,
                upload_id: None,
                buffer: Vec::new(),
                parts: Vec::new(),
                total_written: 0,
                next_part_number: 1,
            }),
        );
        Ok(session_uri)
    }

    async fn ensure_multipart_started(&self, session: &mut S3UploadSession) -> Result<String, VfsError> {
        if let Some(id) = &session.upload_id {
            return Ok(id.clone());
        }
        let resp = self
            .send_signed(
                Method::POST,
                Some(&session.key),
                &[("uploads", "")],
                &[],
                Bytes::new(),
            )
            .await?;
        if !resp.status().is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(VfsError::InternalFault(format!(
                "S3 CreateMultipartUpload failed: {body}"
            )));
        }
        let xml = resp.text().await.unwrap_or_default();
        let upload_id = parse_upload_id(&xml)?;
        session.upload_id = Some(upload_id.clone());
        Ok(upload_id)
    }

    async fn upload_single_part(
        &self,
        session: &mut S3UploadSession,
        data: Bytes,
    ) -> Result<(), VfsError> {
        let upload_id = self.ensure_multipart_started(session).await?;
        let part_num = session.next_part_number;
        let part_str = part_num.to_string();
        let resp = self
            .send_signed(
                Method::PUT,
                Some(&session.key),
                &[("partNumber", &part_str), ("uploadId", &upload_id)],
                &[],
                data,
            )
            .await?;
        if !resp.status().is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(VfsError::InternalFault(format!(
                "S3 UploadPart {part_num} failed: {body}"
            )));
        }
        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("\"\"")
            .to_string();
        session.parts.push((part_num, etag));
        session.next_part_number += 1;
        Ok(())
    }

    pub async fn upload_resumable_chunk_opt(
        &self,
        _account_id: &str,
        session_uri: &str,
        chunk: Bytes,
        start_byte: u64,
        _end_byte: u64,
        total_size: Option<u64>,
    ) -> Result<ChunkUploadResult, VfsError> {
        let entry = self.sessions.get(session_uri).ok_or_else(|| {
            VfsError::InternalFault(format!("Unknown S3 upload session: {session_uri}"))
        })?;

        let is_final = match total_size {
            Some(total) => start_byte.saturating_add(chunk.len() as u64) >= total,
            None => chunk.is_empty(),
        };

        let mut session = entry.value().lock().await;
        session.total_written = session.total_written.saturating_add(chunk.len() as u64);
        session.buffer.extend_from_slice(&chunk);

        if !is_final {
            while session.buffer.len() >= MIN_MULTIPART_PART_BYTES {
                let tail = session.buffer.split_off(MIN_MULTIPART_PART_BYTES);
                let part_bytes = Bytes::from(std::mem::replace(&mut session.buffer, tail));
                self.upload_single_part(&mut session, part_bytes).await?;
            }
            return Ok(ChunkUploadResult::Incomplete {
                range_end: session.total_written.saturating_sub(1),
            });
        }

        // Finalize upload
        let key = session.key.clone();

        if session.upload_id.is_none() && session.buffer.len() < MIN_MULTIPART_PART_BYTES {
            let body = Bytes::from(std::mem::take(&mut session.buffer));
            let resp = self
                .send_signed(Method::PUT, Some(&key), &[], &[], body)
                .await?;
            if !resp.status().is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(VfsError::InternalFault(format!(
                    "S3 PutObject failed: {text}"
                )));
            }
        } else {
            while session.buffer.len() >= MIN_MULTIPART_PART_BYTES {
                let tail = session.buffer.split_off(MIN_MULTIPART_PART_BYTES);
                let part_bytes = Bytes::from(std::mem::replace(&mut session.buffer, tail));
                self.upload_single_part(&mut session, part_bytes).await?;
            }
            if !session.buffer.is_empty() {
                let rem = Bytes::from(std::mem::take(&mut session.buffer));
                self.upload_single_part(&mut session, rem).await?;
            }
            let upload_id = session.upload_id.clone().ok_or_else(|| {
                VfsError::InternalFault("Missing S3 uploadId on multipart complete".to_string())
            })?;
            let mut xml = String::from("<CompleteMultipartUpload>");
            for (num, etag) in &session.parts {
                xml.push_str(&format!(
                    "<Part><PartNumber>{num}</PartNumber><ETag>{etag}</ETag></Part>"
                ));
            }
            xml.push_str("</CompleteMultipartUpload>");
            let resp = self
                .send_signed(
                    Method::POST,
                    Some(&key),
                    &[("uploadId", &upload_id)],
                    &[(CONTENT_TYPE.as_str(), "application/xml")],
                    Bytes::from(xml),
                )
                .await?;
            if !resp.status().is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(VfsError::InternalFault(format!(
                    "S3 CompleteMultipartUpload failed: {text}"
                )));
            }
        }

        drop(session);
        drop(entry);
        self.sessions.remove(session_uri);

        Ok(ChunkUploadResult::Complete { file_id: key })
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
        self.upload_resumable_chunk_opt(
            account_id,
            session_uri,
            chunk,
            start_byte,
            end_byte,
            Some(total_size),
        )
        .await
    }

    /// Single-shot S3 `PutObject` (`<= 5 MiB`), skipping multipart initiation/completion.
    pub async fn upload_single_shot(
        &self,
        _account_id: &str,
        _access_token: &str,
        metadata: &GoogleFileInput,
        data: Bytes,
        _modified_time_rfc3339: Option<&str>,
    ) -> Result<String, VfsError> {
        let parent_id = metadata.parents.as_ref().and_then(|p| p.first()).map(String::as_str);
        let key = self.build_key(parent_id, &metadata.name, false);
        let resp = self
            .send_signed(Method::PUT, Some(&key), &[], &[], data)
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(VfsError::InternalFault(format!(
                "S3 PutObject failed ({status}): {text}"
            )));
        }
        Ok(key)
    }

    /// Batch-deletes up to 1,000 S3 object keys per `POST /?delete` (`DeleteObjects` XML) call.
    pub async fn delete_batch(
        &self,
        _account_id: &str,
        _access_token: &str,
        items: &[BatchDeleteItem],
    ) -> Result<Vec<BatchDeleteResult>, VfsError> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let mut all_results = Vec::with_capacity(items.len());
        for chunk in items.chunks(1000) {
            let mut xml = String::from("<Delete><Quiet>false</Quiet>");
            for item in chunk {
                xml.push_str("<Object><Key>");
                xml.push_str(&xml_escape(&item.remote_id));
                xml.push_str("</Key></Object>");
            }
            xml.push_str("</Delete>");
            let xml_bytes = xml.into_bytes();
            let md5_digest = Md5::digest(&xml_bytes);
            let md5_b64 = BASE64_STANDARD.encode(md5_digest);

            let resp = self
                .send_signed(
                    Method::POST,
                    None,
                    &[("delete", "")],
                    &[
                        ("content-md5", &md5_b64),
                        ("content-type", "application/xml"),
                    ],
                    Bytes::from(xml_bytes),
                )
                .await?;

            let status = resp.status();
            let resp_xml = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                let is_retryable = status.as_u16() == 429 || status.is_server_error();
                for item in chunk {
                    all_results.push(BatchDeleteResult {
                        remote_id: item.remote_id.clone(),
                        status: if is_retryable {
                            BatchDeleteStatus::Retryable {
                                retry_after: None,
                                error: format!("S3 DeleteObjects HTTP {status}: {resp_xml}"),
                            }
                        } else {
                            BatchDeleteStatus::Permanent {
                                error: format!("S3 DeleteObjects HTTP {status}: {resp_xml}"),
                            }
                        },
                    });
                }
                continue;
            }

            let errors = parse_s3_delete_errors(&resp_xml);
            for item in chunk {
                if let Some((code, msg)) = errors.get(&item.remote_id) {
                    let retryable = code == "SlowDown"
                        || code == "ServiceUnavailable"
                        || code == "InternalError";
                    all_results.push(BatchDeleteResult {
                        remote_id: item.remote_id.clone(),
                        status: if retryable {
                            BatchDeleteStatus::Retryable {
                                retry_after: None,
                                error: format!("S3 {code}: {msg}"),
                            }
                        } else {
                            BatchDeleteStatus::Permanent {
                                error: format!("S3 {code}: {msg}"),
                            }
                        },
                    });
                } else {
                    all_results.push(BatchDeleteResult {
                        remote_id: item.remote_id.clone(),
                        status: BatchDeleteStatus::Ok,
                    });
                }
            }
        }
        Ok(all_results)
    }

    pub async fn abort_upload_session(&self, session_uri: &str) {
        if let Some((_, mutex)) = self.sessions.remove(session_uri) {
            let session = mutex.into_inner();
            if let Some(upload_id) = session.upload_id {
                let _ = self
                    .send_signed(
                        Method::DELETE,
                        Some(&session.key),
                        &[("uploadId", &upload_id)],
                        &[],
                        Bytes::new(),
                    )
                    .await;
            }
        }
    }
}

struct S3ObjectEntry {
    key: String,
    size: u64,
    last_modified: Option<String>,
}

struct ListObjectsPage {
    objects: Vec<S3ObjectEntry>,
    is_truncated: bool,
    next_continuation_token: Option<String>,
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

fn parse_s3_delete_errors(xml: &str) -> std::collections::HashMap<String, (String, String)> {
    let mut errors = std::collections::HashMap::new();
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut in_error = false;
    let mut current_tag = String::new();
    let mut cur_key = String::new();
    let mut cur_code = String::new();
    let mut cur_msg = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "Error" {
                    in_error = true;
                    cur_key.clear();
                    cur_code.clear();
                    cur_msg.clear();
                }
                current_tag = name;
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "Error" && in_error {
                    if !cur_key.is_empty() {
                        errors.insert(
                            std::mem::take(&mut cur_key),
                            (std::mem::take(&mut cur_code), std::mem::take(&mut cur_msg)),
                        );
                    }
                    in_error = false;
                }
                current_tag.clear();
            }
            Ok(Event::Text(e)) => {
                if in_error
                    && let Ok(val) = e.unescape()
                {
                    match current_tag.as_str() {
                        "Key" => cur_key.push_str(val.as_ref()),
                        "Code" => cur_code.push_str(val.as_ref()),
                        "Message" => cur_msg.push_str(val.as_ref()),
                        _ => {}
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    errors
}

fn parse_list_objects_v2(xml: &str) -> Result<ListObjectsPage, VfsError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut objects = Vec::new();
    let mut is_truncated = false;
    let mut next_token = None;
    let mut in_contents = false;
    let mut current_tag = String::new();
    let mut cur_key = String::new();
    let mut cur_size: u64 = 0;
    let mut cur_mtime: Option<String> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "Contents" {
                    in_contents = true;
                    cur_key.clear();
                    cur_size = 0;
                    cur_mtime = None;
                }
                current_tag = name;
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if name == "Contents" && in_contents {
                    if !cur_key.is_empty() {
                        objects.push(S3ObjectEntry {
                            key: std::mem::take(&mut cur_key),
                            size: cur_size,
                            last_modified: cur_mtime.take(),
                        });
                    }
                    in_contents = false;
                }
                current_tag.clear();
            }
            Ok(Event::Text(e)) => {
                let val = e
                    .unescape()
                    .map_err(|err| VfsError::InternalFault(format!("XML unescape error: {err}")))?
                    .to_string();
                if in_contents {
                    match current_tag.as_str() {
                        "Key" => cur_key.push_str(&val),
                        "Size" => cur_size = val.parse::<u64>().unwrap_or(0),
                        "LastModified" => cur_mtime = Some(val),
                        _ => {}
                    }
                } else {
                    match current_tag.as_str() {
                        "IsTruncated" => is_truncated = val.eq_ignore_ascii_case("true"),
                        "NextContinuationToken" => next_token = Some(val),
                        _ => {}
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(VfsError::InternalFault(format!(
                    "S3 XML parse error: {e}"
                )));
            }
            _ => {}
        }
    }

    Ok(ListObjectsPage {
        objects,
        is_truncated,
        next_continuation_token: next_token,
    })
}

fn parse_upload_id(xml: &str) -> Result<String, VfsError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut in_upload_id = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                in_upload_id = e.name().as_ref() == b"UploadId";
            }
            Ok(Event::Text(e)) if in_upload_id => {
                return e
                    .unescape()
                    .map(|s| s.to_string())
                    .map_err(|err| VfsError::InternalFault(format!("XML error: {err}")));
            }
            Ok(Event::End(_)) => in_upload_id = false,
            Ok(Event::Eof) => break,
            Err(e) => return Err(VfsError::InternalFault(format!("S3 XML error: {e}"))),
            _ => {}
        }
    }
    Err(VfsError::InternalFault(
        "Missing UploadId in S3 CreateMultipartUpload response".to_string(),
    ))
}

fn derive_sigv4_key(secret: &str, date_stamp: &str, region: &str) -> Result<Vec<u8>, VfsError> {
    let k_secret = format!("AWS4{secret}");
    let k_date = hmac_sha256(k_secret.as_bytes(), date_stamp.as_bytes())?;
    let k_region = hmac_sha256(&k_date, region.as_bytes())?;
    let k_service = hmac_sha256(&k_region, b"s3")?;
    hmac_sha256(&k_service, b"aws4_request")
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<Vec<u8>, VfsError> {
    let mut mac = HmacSha256::new_from_slice(key)
        .map_err(|e| VfsError::InternalFault(format!("HMAC key error: {e}")))?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().to_vec())
}

fn uri_encode(input: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved || (!encode_slash && b == b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn uri_encode_path(path: &str) -> String {
    uri_encode(path, false)
}

fn canonical_query_string(params: &[(&str, &str)]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let mut encoded: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| (uri_encode(k, true), uri_encode(v, true)))
        .collect();
    encoded.sort();
    encoded
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn sigv4_timestamps() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;

    // Howard Hinnant civil-from-days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);

    let date_stamp = format!("{year:04}{m:02}{d:02}");
    let amz_date = format!("{date_stamp}T{hh:02}{mm:02}{ss:02}Z");
    (amz_date, date_stamp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_s3_client(endpoint: String) -> S3Client {
        let limiter = Arc::new(MultiTierLimiter::new());
        S3Client::new(
            S3Config {
                account_id: "s3:r2-test".to_string(),
                bucket: "my-bucket".to_string(),
                region: "auto".to_string(),
                endpoint: Some(endpoint),
                prefix: "ucloud-fs".to_string(),
                access_key_id: "AKIA_TEST".to_string(),
                secret_access_key: "SECRET_TEST".to_string(),
                force_path_style: true,
                quota_bytes: DEFAULT_S3_QUOTA_BYTES,
            },
            limiter,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn test_s3_list_about_and_small_put() {
        let server = MockServer::start().await;
        let list_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ListBucketResult>
  <IsTruncated>false</IsTruncated>
  <Contents>
    <Key>ucloud-fs/photos/cat.jpg</Key>
    <Size>2048</Size>
    <LastModified>2026-11-30T00:00:00Z</LastModified>
  </Contents>
</ListBucketResult>"#;

        Mock::given(method("GET"))
            .and(path("/my-bucket"))
            .and(query_param("list-type", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_string(list_xml))
            .mount(&server)
            .await;

        Mock::given(method("PUT"))
            .and(path("/my-bucket/ucloud-fs/hello.txt"))
            .respond_with(ResponseTemplate::new(200).insert_header("etag", "\"abc\""))
            .mount(&server)
            .await;

        let client = test_s3_client(server.uri());
        let about = client.get_about("s3:r2-test", "").await.unwrap();
        assert_eq!(about.storage_quota.unwrap().usage.as_deref(), Some("2048"));

        let list = client.list_files_page("s3:r2-test", "", None, 100).await.unwrap();
        // Should synthesize virtual folder `ucloud-fs/photos/` plus file `cat.jpg`
        assert_eq!(list.files.len(), 2);
        assert_eq!(list.files[0].name, "photos");
        assert_eq!(list.files[0].mime_type, FOLDER_MIME);
        assert_eq!(list.files[1].name, "cat.jpg");
        assert_eq!(list.files[1].parents.as_deref(), Some(&["ucloud-fs/photos/".to_string()][..]));

        let session_uri = client
            .initiate_resumable_upload(
                "s3:r2-test",
                "",
                &GoogleFileInput {
                    name: "hello.txt".to_string(),
                    mime_type: Some("text/plain".to_string()),
                    parents: None,
                    app_properties: None,
                },
            )
            .await
            .unwrap();
        let res = client
            .upload_resumable_chunk("s3:r2-test", &session_uri, Bytes::from_static(b"hello"), 0, 4, 5)
            .await
            .unwrap();
        assert!(matches!(res, ChunkUploadResult::Complete { ref file_id } if file_id == "ucloud-fs/hello.txt"));
    }
}
