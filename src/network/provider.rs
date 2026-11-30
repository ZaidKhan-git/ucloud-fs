use std::sync::Arc;

use bytes::Bytes;
use dashmap::DashMap;
use reqwest::Response;
use serde::{Deserialize, Serialize};

use crate::error::VfsError;
use crate::network::client::{
    ChunkUploadResult, GoogleAbout, GoogleChangesList, GoogleDriveClient, GoogleFileInput,
    GoogleFileList, GoogleFileMetadata,
};
use crate::network::dropbox::DropboxClient;
use crate::network::onedrive::OneDriveClient;
use crate::network::s3::S3Client;

/// Supported cloud storage providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum ProviderKind {
    #[default]
    GoogleDrive,
    OneDrive,
    Dropbox,
    S3,
}

/// Static-dispatch wrapper over provider-specific cloud clients and multi-provider pools.
#[derive(Clone)]
pub enum ProviderClient {
    GoogleDrive(Arc<GoogleDriveClient>),
    OneDrive(Arc<OneDriveClient>),
    Dropbox(Arc<DropboxClient>),
    S3(Arc<S3Client>),
    Multi(Arc<DashMap<String, ProviderClient>>),
}

impl From<Arc<GoogleDriveClient>> for ProviderClient {
    fn from(client: Arc<GoogleDriveClient>) -> Self {
        Self::GoogleDrive(client)
    }
}

impl From<Arc<OneDriveClient>> for ProviderClient {
    fn from(client: Arc<OneDriveClient>) -> Self {
        Self::OneDrive(client)
    }
}

impl From<Arc<DropboxClient>> for ProviderClient {
    fn from(client: Arc<DropboxClient>) -> Self {
        Self::Dropbox(client)
    }
}

impl From<Arc<S3Client>> for ProviderClient {
    fn from(client: Arc<S3Client>) -> Self {
        Self::S3(client)
    }
}

macro_rules! dispatch_account {
    ($self:expr, $account_id:expr, $method:ident ( $($arg:expr),* )) => {
        match $self {
            Self::GoogleDrive(c) => c.$method($account_id, $($arg),*).await,
            Self::OneDrive(c) => c.$method($account_id, $($arg),*).await,
            Self::Dropbox(c) => c.$method($account_id, $($arg),*).await,
            Self::S3(c) => c.$method($account_id, $($arg),*).await,
            Self::Multi(map) => {
                let target = map
                    .get($account_id)
                    .map(|g| g.value().clone())
                    .ok_or_else(|| {
                        VfsError::PermissionDenied(format!(
                            "No provider registered for account '{}'",
                            $account_id
                        ))
                    })?;
                Box::pin(target.$method($account_id, $($arg),*)).await
            }
        }
    };
}

impl ProviderClient {
    #[must_use]
    pub fn kind(&self) -> ProviderKind {
        match self {
            Self::GoogleDrive(_) | Self::Multi(_) => ProviderKind::GoogleDrive,
            Self::OneDrive(_) => ProviderKind::OneDrive,
            Self::Dropbox(_) => ProviderKind::Dropbox,
            Self::S3(_) => ProviderKind::S3,
        }
    }

    #[must_use]
    pub fn kind_for_account(&self, account_id: &str) -> ProviderKind {
        match self {
            Self::Multi(map) => map
                .get(account_id)
                .map(|g| g.value().kind())
                .unwrap_or(ProviderKind::GoogleDrive),
            other => other.kind(),
        }
    }

    pub async fn get_about(
        &self,
        account_id: &str,
        access_token: &str,
    ) -> Result<GoogleAbout, VfsError> {
        dispatch_account!(self, account_id, get_about(access_token))
    }

    pub async fn get_start_page_token(
        &self,
        account_id: &str,
        access_token: &str,
    ) -> Result<String, VfsError> {
        dispatch_account!(self, account_id, get_start_page_token(access_token))
    }

    pub async fn list_files_page(
        &self,
        account_id: &str,
        access_token: &str,
        page_token: Option<&str>,
        page_size: u32,
    ) -> Result<GoogleFileList, VfsError> {
        dispatch_account!(
            self,
            account_id,
            list_files_page(access_token, page_token, page_size)
        )
    }

    pub async fn list_changes(
        &self,
        account_id: &str,
        access_token: &str,
        page_token: &str,
    ) -> Result<GoogleChangesList, VfsError> {
        dispatch_account!(self, account_id, list_changes(access_token, page_token))
    }

    pub async fn get_file_metadata(
        &self,
        account_id: &str,
        access_token: &str,
        file_id: &str,
    ) -> Result<GoogleFileMetadata, VfsError> {
        dispatch_account!(self, account_id, get_file_metadata(access_token, file_id))
    }

    pub async fn download_stream(
        &self,
        account_id: &str,
        access_token: &str,
        file_id: &str,
        byte_range: Option<(u64, u64)>,
    ) -> Result<Response, VfsError> {
        dispatch_account!(
            self,
            account_id,
            download_stream(access_token, file_id, byte_range)
        )
    }

    pub async fn delete_file(
        &self,
        account_id: &str,
        access_token: &str,
        file_id: &str,
    ) -> Result<(), VfsError> {
        dispatch_account!(self, account_id, delete_file(access_token, file_id))
    }

    pub async fn rename_file(
        &self,
        account_id: &str,
        access_token: &str,
        file_id: &str,
        new_name: &str,
        remove_parents: Option<&str>,
        add_parents: Option<&str>,
    ) -> Result<(), VfsError> {
        dispatch_account!(
            self,
            account_id,
            rename_file(access_token, file_id, new_name, remove_parents, add_parents)
        )
    }

    pub async fn create_folder(
        &self,
        account_id: &str,
        access_token: &str,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<String, VfsError> {
        dispatch_account!(self, account_id, create_folder(access_token, name, parent_id))
    }

    pub async fn initiate_resumable_upload(
        &self,
        account_id: &str,
        access_token: &str,
        metadata: &GoogleFileInput,
    ) -> Result<String, VfsError> {
        dispatch_account!(
            self,
            account_id,
            initiate_resumable_upload(access_token, metadata)
        )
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
        dispatch_account!(
            self,
            account_id,
            upload_resumable_chunk_opt(session_uri, chunk, start_byte, end_byte, total_size)
        )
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
        dispatch_account!(
            self,
            account_id,
            upload_resumable_chunk(session_uri, chunk, start_byte, end_byte, total_size)
        )
    }

    pub async fn abort_upload_session(&self, account_id: &str, session_uri: &str) {
        match self {
            Self::S3(c) => c.abort_upload_session(session_uri).await,
            Self::Multi(map) => {
                if let Some(target) = map.get(account_id).map(|g| g.value().clone()) {
                    Box::pin(target.abort_upload_session(account_id, session_uri)).await;
                }
            }
            _ => {}
        }
    }
}
