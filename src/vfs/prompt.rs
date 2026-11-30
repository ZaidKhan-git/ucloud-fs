use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use dashmap::DashMap;
use tokio::sync::{broadcast, oneshot};
use tokio::time::Instant;
use tracing::{info, warn};

use crate::error::VfsError;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Trait for asking user permission to split an oversized file across accounts.
pub trait ChunkPrompter: Send + Sync {
    /// Asks the user whether to chunk an oversized file.
    ///
    /// Returns `Ok(true)` if granted, `Ok(false)` if denied.
    fn prompt_chunking<'a>(
        &'a self,
        filename: &'a str,
        file_size: u64,
        max_single_free: u64,
        total_pool_free: u64,
    ) -> BoxFuture<'a, Result<bool, VfsError>>;
}

/// Native OS modal prompt with 60-second deduplication cache and single-flight coalescing.
///
/// Prevents Explorer from spamming the user with duplicate dialogs when repeating IRPs.
pub struct NativeModalPrompter {
    dedup_cache: DashMap<String, (bool, Instant)>,
    in_flight: DashMap<String, broadcast::Sender<bool>>,
    cache_ttl: Duration,
}

impl NativeModalPrompter {
    /// Default deduplication cache TTL: 60 seconds.
    pub const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(60);

    /// Creates a new `NativeModalPrompter`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            dedup_cache: DashMap::new(),
            in_flight: DashMap::new(),
            cache_ttl: Self::DEFAULT_CACHE_TTL,
        }
    }

    /// Creates a prompter with custom deduplication TTL (useful for testing).
    #[must_use]
    pub fn with_ttl(cache_ttl: Duration) -> Self {
        Self {
            dedup_cache: DashMap::new(),
            in_flight: DashMap::new(),
            cache_ttl,
        }
    }

    /// Formats the official warning message per project specification.
    #[must_use]
    pub fn format_prompt_message(
        filename: &str,
        file_size: u64,
        max_single_free: u64,
        total_pool_free: u64,
    ) -> String {
        let size_gb = file_size as f64 / (1024.0 * 1024.0 * 1024.0);
        let max_single_gb = max_single_free as f64 / (1024.0 * 1024.0 * 1024.0);
        let total_pool_gb = total_pool_free as f64 / (1024.0 * 1024.0 * 1024.0);

        format!(
            "The file '{filename}' ({size_gb:.2} GB) is larger than the free space on any single linked account \
            (Max single account free: {max_single_gb:.2} GB), but fits in your combined storage pool ({total_pool_gb:.2} GB free).\n\n\
            Do you grant permission to split it into 20 MiB chunks across multiple accounts?\n\n\
            STRICT WARNING: This striped file CANNOT be opened, read, or reconstructed by any other device, \
            cloud web interface, or third-party software—only through ucloud-fs with all participating accounts linked."
        )
    }

    /// Clears the deduplication cache.
    pub fn clear_cache(&self) {
        self.dedup_cache.clear();
    }
}

impl Default for NativeModalPrompter {
    fn default() -> Self {
        Self::new()
    }
}

impl ChunkPrompter for NativeModalPrompter {
    fn prompt_chunking<'a>(
        &'a self,
        filename: &'a str,
        file_size: u64,
        max_single_free: u64,
        total_pool_free: u64,
    ) -> BoxFuture<'a, Result<bool, VfsError>> {
        Box::pin(async move {
            let cache_key = format!("{filename}:{file_size}");

            // 1. Check deduplication cache (opportunistically pruning expired entries)
            if let Some(entry) = self.dedup_cache.get(&cache_key) {
                let (cached_decision, timestamp) = *entry.value();
                if timestamp.elapsed() < self.cache_ttl {
                    info!(
                        filename,
                        cached_decision,
                        "Reusing recent chunking prompt decision from deduplication cache"
                    );
                    return Ok(cached_decision);
                }
            }
            if self.dedup_cache.len() > 64 {
                self.dedup_cache.retain(|_, (_, ts)| ts.elapsed() < self.cache_ttl);
            }

            // 2. Coalesce concurrent prompts for the same file into one OS dialog
            enum PromptRole {
                Leader(broadcast::Sender<bool>),
                Follower(broadcast::Receiver<bool>),
            }
            let role = {
                use dashmap::mapref::entry::Entry;
                match self.in_flight.entry(cache_key.clone()) {
                    Entry::Occupied(occ) => PromptRole::Follower(occ.get().subscribe()),
                    Entry::Vacant(vac) => {
                        let (tx, _) = broadcast::channel(1);
                        vac.insert(tx.clone());
                        PromptRole::Leader(tx)
                    }
                }
            };

            match role {
                PromptRole::Follower(mut rx) => {
                    return rx.recv().await.map_err(|_| {
                        VfsError::InternalFault("Native dialog leader cancelled".to_string())
                    });
                }
                PromptRole::Leader(bcast_tx) => {
                    let message = Self::format_prompt_message(
                        filename,
                        file_size,
                        max_single_free,
                        total_pool_free,
                    );

                    // Spawn on a dedicated OS thread linked via oneshot channel to NEVER block Tokio workers
                    let (tx, rx) = oneshot::channel();
                    let fname_owned = filename.to_string();

                    std::thread::spawn(move || {
                        let res = rfd::MessageDialog::new()
                            .set_title("ucloud-fs: Oversized File Split Confirmation")
                            .set_description(&message)
                            .set_buttons(rfd::MessageButtons::YesNo)
                            .show();

                        let approved = matches!(res, rfd::MessageDialogResult::Yes);
                        let _ = tx.send(approved);
                    });

                    let res = rx.await.map_err(|_| {
                        VfsError::InternalFault("Native dialog thread cancelled".to_string())
                    });
                    self.in_flight.remove(&cache_key);

                    let approved = res?;
                    if approved {
                        info!(filename = %fname_owned, "User approved multi-account file chunking");
                    } else {
                        warn!(filename = %fname_owned, "User rejected multi-account file chunking");
                    }

                    self.dedup_cache
                        .insert(cache_key, (approved, Instant::now()));
                    let _ = bcast_tx.send(approved);

                    Ok(approved)
                }
            }
        })
    }
}

/// Headless prompter that automatically accepts chunking (for non-interactive runs / tests).
#[derive(Debug, Clone, Copy, Default)]
pub struct AutoAcceptPrompter;

impl ChunkPrompter for AutoAcceptPrompter {
    fn prompt_chunking<'a>(
        &'a self,
        _filename: &'a str,
        _file_size: u64,
        _max_single_free: u64,
        _total_pool_free: u64,
    ) -> BoxFuture<'a, Result<bool, VfsError>> {
        Box::pin(async move { Ok(true) })
    }
}

/// Headless prompter that automatically rejects chunking.
#[derive(Debug, Clone, Copy, Default)]
pub struct AutoRejectPrompter;

impl ChunkPrompter for AutoRejectPrompter {
    fn prompt_chunking<'a>(
        &'a self,
        _filename: &'a str,
        _file_size: u64,
        _max_single_free: u64,
        _total_pool_free: u64,
    ) -> BoxFuture<'a, Result<bool, VfsError>> {
        Box::pin(async move { Ok(false) })
    }
}
