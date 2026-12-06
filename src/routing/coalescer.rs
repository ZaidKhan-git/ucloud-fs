use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use dashmap::DashMap;
use tokio::sync::{mpsc, oneshot, Notify};
use tokio::time::Instant;
use tracing::{debug, info, warn};

use crate::error::VfsError;
use crate::network::client::GoogleFileInput;
use crate::network::provider::{
    BatchDeleteItem, BatchDeleteStatus, ProviderClient, ProviderKind,
};
use crate::routing::inode::{NewFileParams, StorageLocation};
use crate::routing::placement::{PlacementDecision, PlacementEngine};
use crate::routing::sync::DeltaSyncEngine;
use crate::routing::table::InMemoryRoutingTable;
use crate::security::session::SessionController;
use crate::stream::backpressure::MemoryReservation;
use crate::vfs::driver::UcloudFsDriver;
use crate::vfs::notify::ShellNotifier;
use crate::vfs::prompt::ChunkPrompter;

/// Safe RAM cap for deferred single-shot uploads (4 MB — lowest common denominator
/// across OneDrive 4 MB, Google Drive 5 MB, and S3 5 MiB).
pub const SINGLE_SHOT_RAM_CAP_BYTES: usize = 4 * 1024 * 1024;

const IDLE_DEBOUNCE: Duration = Duration::from_millis(350);
const MAX_LATENCY_CAP: Duration = Duration::from_millis(1500);
const BATCH_CAP_TRIGGER: usize = 500;

/// Small-file upload queued for write-behind micro-coalescing and single-shot upload.
pub struct PendingUpload {
    pub parent_ino: u64,
    pub filename: String,
    pub virtual_path: String,
    pub data: Bytes,
    pub modified_time_rfc3339: Option<String>,
    pub preferred_account: Option<String>,
    pub overwriting_existing: Option<(u64, String, String)>,
    pub ram_reservations: Vec<MemoryReservation>,
}

/// Deleted file or directory queued for debounced per-account collapse and batch delete.
#[derive(Debug, Clone)]
pub struct PendingDelete {
    pub account_id: String,
    pub remote_id: String,
    pub virtual_path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub parent_ino: u64,
    pub name: String,
    pub location: StorageLocation,
    pub modified_time: u64,
    pub created_time: u64,
    pub is_striped_chunk: bool,
}

enum CoalescerMsg {
    Upload(PendingUpload),
    Delete(PendingDelete),
    Barrier {
        virtual_path: String,
        reply: oneshot::Sender<()>,
    },
    FlushAll {
        reply: oneshot::Sender<()>,
    },
}

/// Live coalescer queue depth snapshot for PlacementEngine spillover and UI telemetry.
#[derive(Debug, Clone, Copy, Default)]
pub struct CoalescerStats {
    pub pending_uploads: usize,
    pub pending_deletes: usize,
}

/// Shared dependencies passed to the `MutationCoalescer` background actor.
#[derive(Clone)]
pub struct CoalescerContext {
    pub routing_table: Arc<InMemoryRoutingTable>,
    pub placement_engine: Arc<PlacementEngine>,
    pub session: Arc<SessionController>,
    pub client: ProviderClient,
    pub sync_engine: Arc<DeltaSyncEngine>,
    pub notifier: Arc<dyn ShellNotifier>,
    pub prompter: Arc<dyn ChunkPrompter>,
    pub account_tokens: Arc<DashMap<String, String>>,
    pub mkdir_inflight: Arc<DashMap<(String, String), Arc<Notify>>>,
    pub on_event: Arc<dyn Fn(String) + Send + Sync>,
}

/// 3-stage write-behind & batch-delete coalescer owned by `UcloudFsDriver`.
pub struct MutationCoalescer {
    tx: mpsc::UnboundedSender<CoalescerMsg>,
    pending_uploads_count: Arc<AtomicUsize>,
    pending_deletes_count: Arc<AtomicUsize>,
    per_account_upload_depth: Arc<DashMap<String, usize>>,
}

impl MutationCoalescer {
    #[must_use]
    pub fn spawn(ctx: CoalescerContext, rt_handle: &tokio::runtime::Handle) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let pending_uploads_count = Arc::new(AtomicUsize::new(0));
        let pending_deletes_count = Arc::new(AtomicUsize::new(0));
        let per_account_upload_depth = Arc::new(DashMap::new());

        let actor_uploads = Arc::clone(&pending_uploads_count);
        let actor_deletes = Arc::clone(&pending_deletes_count);
        let actor_depth = Arc::clone(&per_account_upload_depth);

        rt_handle.spawn(run_coalescer_actor(
            rx,
            ctx,
            actor_uploads,
            actor_deletes,
            actor_depth,
        ));

        Self {
            tx,
            pending_uploads_count,
            pending_deletes_count,
            per_account_upload_depth,
        }
    }

    pub fn enqueue_upload(&self, upload: PendingUpload) -> Result<(), VfsError> {
        if let Some(acc) = &upload.preferred_account {
            self.per_account_upload_depth
                .entry(acc.clone())
                .and_modify(|v| *v += 1)
                .or_insert(1);
        }
        self.pending_uploads_count.fetch_add(1, Ordering::Relaxed);
        self.tx.send(CoalescerMsg::Upload(upload)).map_err(|_| {
            self.pending_uploads_count.fetch_sub(1, Ordering::Relaxed);
            VfsError::InternalFault("MutationCoalescer channel closed".to_string())
        })
    }

    pub fn enqueue_delete(&self, del: PendingDelete) -> Result<(), VfsError> {
        self.pending_deletes_count.fetch_add(1, Ordering::Relaxed);
        self.tx.send(CoalescerMsg::Delete(del)).map_err(|_| {
            self.pending_deletes_count.fetch_sub(1, Ordering::Relaxed);
            VfsError::InternalFault("MutationCoalescer channel closed".to_string())
        })
    }

    /// Flushes any pending mutations touching `virtual_path` before `create`/`rename`/`overwrite`.
    pub async fn wait_path_barrier(&self, virtual_path: &str) {
        if self.pending_uploads_count.load(Ordering::Relaxed) == 0
            && self.pending_deletes_count.load(Ordering::Relaxed) == 0
        {
            return;
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .tx
            .send(CoalescerMsg::Barrier {
                virtual_path: virtual_path.to_string(),
                reply: reply_tx,
            })
            .is_ok()
        {
            let _ = reply_rx.await;
        }
    }

    /// Flushes all pending uploads and deletes and awaits completion.
    pub async fn flush_all(&self) {
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .tx
            .send(CoalescerMsg::FlushAll { reply: reply_tx })
            .is_ok()
        {
            let _ = reply_rx.await;
        }
    }

    #[must_use]
    pub fn stats(&self) -> CoalescerStats {
        CoalescerStats {
            pending_uploads: self.pending_uploads_count.load(Ordering::Relaxed),
            pending_deletes: self.pending_deletes_count.load(Ordering::Relaxed),
        }
    }

    #[must_use]
    pub fn account_queue_depth(&self, account_id: &str) -> usize {
        self.per_account_upload_depth
            .get(account_id)
            .map(|e| *e.value())
            .unwrap_or(0)
    }
}

async fn run_coalescer_actor(
    mut rx: mpsc::UnboundedReceiver<CoalescerMsg>,
    ctx: CoalescerContext,
    uploads_counter: Arc<AtomicUsize>,
    deletes_counter: Arc<AtomicUsize>,
    per_account_upload_depth: Arc<DashMap<String, usize>>,
) {
    let mut uploads: Vec<PendingUpload> = Vec::new();
    let mut deletes: Vec<PendingDelete> = Vec::new();
    let mut oldest_at: Option<Instant> = None;
    let mut idle_deadline: Option<Instant> = None;

    loop {
        let next_wakeup = match (oldest_at, idle_deadline) {
            (Some(old), Some(idle)) => Some(idle.min(old + MAX_LATENCY_CAP)),
            (Some(old), None) => Some(old + MAX_LATENCY_CAP),
            (None, Some(idle)) => Some(idle),
            (None, None) => None,
        };

        let msg_opt = match next_wakeup {
            Some(deadline) => {
                tokio::select! {
                    biased;
                    m = rx.recv() => m,
                    _ = tokio::time::sleep_until(deadline) => {
                        flush_queues(&ctx, &mut uploads, &mut deletes, &uploads_counter, &deletes_counter, &per_account_upload_depth).await;
                        oldest_at = None;
                        idle_deadline = None;
                        continue;
                    }
                }
            }
            None => rx.recv().await,
        };

        let Some(msg) = msg_opt else {
            flush_queues(
                &ctx,
                &mut uploads,
                &mut deletes,
                &uploads_counter,
                &deletes_counter,
                &per_account_upload_depth,
            )
            .await;
            break;
        };

        match msg {
            CoalescerMsg::Upload(u) => {
                let now = Instant::now();
                if oldest_at.is_none() {
                    oldest_at = Some(now);
                }
                idle_deadline = Some(now + IDLE_DEBOUNCE);
                uploads.push(u);
                if uploads.len() + deletes.len() >= BATCH_CAP_TRIGGER {
                    flush_queues(
                        &ctx,
                        &mut uploads,
                        &mut deletes,
                        &uploads_counter,
                        &deletes_counter,
                        &per_account_upload_depth,
                    )
                    .await;
                    oldest_at = None;
                    idle_deadline = None;
                }
            }
            CoalescerMsg::Delete(d) => {
                let now = Instant::now();
                if oldest_at.is_none() {
                    oldest_at = Some(now);
                }
                idle_deadline = Some(now + IDLE_DEBOUNCE);
                deletes.push(d);
                if uploads.len() + deletes.len() >= BATCH_CAP_TRIGGER {
                    flush_queues(
                        &ctx,
                        &mut uploads,
                        &mut deletes,
                        &uploads_counter,
                        &deletes_counter,
                        &per_account_upload_depth,
                    )
                    .await;
                    oldest_at = None;
                    idle_deadline = None;
                }
            }
            CoalescerMsg::Barrier {
                virtual_path,
                reply,
            } => {
                let touches = uploads.iter().any(|u| paths_collide(&u.virtual_path, &virtual_path))
                    || deletes.iter().any(|d| paths_collide(&d.virtual_path, &virtual_path));
                if touches {
                    flush_queues(
                        &ctx,
                        &mut uploads,
                        &mut deletes,
                        &uploads_counter,
                        &deletes_counter,
                        &per_account_upload_depth,
                    )
                    .await;
                    oldest_at = None;
                    idle_deadline = None;
                }
                let _ = reply.send(());
            }
            CoalescerMsg::FlushAll { reply } => {
                flush_queues(
                    &ctx,
                    &mut uploads,
                    &mut deletes,
                    &uploads_counter,
                    &deletes_counter,
                    &per_account_upload_depth,
                )
                .await;
                oldest_at = None;
                idle_deadline = None;
                let _ = reply.send(());
            }
        }
    }
}

fn paths_collide(a: &str, b: &str) -> bool {
    let a_norm = a.trim_end_matches('/');
    let b_norm = b.trim_end_matches('/');
    a_norm.eq_ignore_ascii_case(b_norm)
        || a_norm
            .to_ascii_lowercase()
            .starts_with(&format!("{}/", b_norm.to_ascii_lowercase()))
        || b_norm
            .to_ascii_lowercase()
            .starts_with(&format!("{}/", a_norm.to_ascii_lowercase()))
}

async fn flush_queues(
    ctx: &CoalescerContext,
    uploads: &mut Vec<PendingUpload>,
    deletes: &mut Vec<PendingDelete>,
    uploads_counter: &AtomicUsize,
    deletes_counter: &AtomicUsize,
    per_account_upload_depth: &DashMap<String, usize>,
) {
    let batch_uploads = std::mem::take(uploads);
    let batch_deletes = std::mem::take(deletes);

    if !batch_deletes.is_empty() {
        let count = batch_deletes.len();
        flush_deletes(ctx, batch_deletes).await;
        deletes_counter.fetch_sub(count, Ordering::Relaxed);
    }

    if !batch_uploads.is_empty() {
        let count = batch_uploads.len();
        for u in batch_uploads {
            if let Some(acc) = &u.preferred_account {
                per_account_upload_depth
                    .entry(acc.clone())
                    .and_modify(|v| *v = v.saturating_sub(1));
            }
            flush_single_upload(ctx, u).await;
        }
        uploads_counter.fetch_sub(count, Ordering::Relaxed);
    }
}

async fn resolve_token(ctx: &CoalescerContext, account_id: &str) -> Result<String, VfsError> {
    if let Some(mgr) = ctx.session.get_account_sync(account_id)
        && let Ok(tok) = mgr.get_valid_access_token().await
    {
        return Ok(tok);
    }
    if let Some(tok) = ctx.account_tokens.get(account_id).map(|g| g.value().clone()) {
        return Ok(tok);
    }
    Err(VfsError::PermissionDenied(format!(
        "No valid token for account '{account_id}'"
    )))
}

fn provider_kind_for_account(client: &ProviderClient, account_id: &str) -> ProviderKind {
    match client {
        ProviderClient::GoogleDrive(_) => ProviderKind::GoogleDrive,
        ProviderClient::OneDrive(_) => ProviderKind::OneDrive,
        ProviderClient::Dropbox(_) => ProviderKind::Dropbox,
        ProviderClient::S3(_) => ProviderKind::S3,
        ProviderClient::Multi(map) => map
            .get(account_id)
            .map(|e| e.value().kind())
            .unwrap_or(ProviderKind::GoogleDrive),
    }
}

async fn flush_deletes(ctx: &CoalescerContext, deletes: Vec<PendingDelete>) {
    let mut by_account: HashMap<String, Vec<PendingDelete>> = HashMap::new();
    for d in deletes {
        by_account.entry(d.account_id.clone()).or_default().push(d);
    }

    for (account_id, acc_deletes) in by_account {
        let kind = provider_kind_for_account(&ctx.client, &account_id);
        let collapsed = collapse_account_deletes(ctx, &account_id, kind, acc_deletes);
        if collapsed.is_empty() {
            continue;
        }

        let token = match resolve_token(ctx, &account_id).await {
            Ok(t) => t,
            Err(e) => {
                warn!(account = %account_id, error = %e, "Skipping batch delete: token unavailable");
                for item in collapsed {
                    restore_deleted_node(ctx, &item);
                }
                continue;
            }
        };

        for item in &collapsed {
            ctx.sync_engine
                .record_local_mutation(&account_id, &item.remote_id);
        }

        let mut pending: Vec<PendingDelete> = collapsed;
        for attempt in 0..=3u32 {
            let batch_items: Vec<BatchDeleteItem> = pending
                .iter()
                .map(|d| BatchDeleteItem {
                    remote_id: d.remote_id.clone(),
                    virtual_path: d.virtual_path.clone(),
                    is_dir: d.is_dir,
                })
                .collect();

            match ctx.client.delete_batch(&account_id, &token, &batch_items).await {
                Ok(results) => {
                    let mut retry_next = Vec::new();
                    let mut max_wait = Duration::from_millis(250 * (1u64 << attempt));

                    for (item, res) in pending.into_iter().zip(results) {
                        match res.status {
                            BatchDeleteStatus::Ok => {
                                debug!(account = %account_id, remote_id = %item.remote_id, "Batch deleted item");
                            }
                            BatchDeleteStatus::Retryable { retry_after, error } => {
                                if let Some(ra) = retry_after {
                                    max_wait = max_wait.max(ra);
                                }
                                warn!(account = %account_id, remote_id = %item.remote_id, error = %error, "Retryable batch delete item");
                                retry_next.push(item);
                            }
                            BatchDeleteStatus::Permanent { error } => {
                                warn!(account = %account_id, remote_id = %item.remote_id, error = %error, "Permanent batch delete failure; restoring node");
                                restore_deleted_node(ctx, &item);
                                (ctx.on_event)(format!(
                                    "Failed to delete {} ({error})",
                                    item.virtual_path
                                ));
                            }
                        }
                    }

                    if retry_next.is_empty() || attempt == 3 {
                        for item in retry_next {
                            restore_deleted_node(ctx, &item);
                            (ctx.on_event)(format!(
                                "Delete failed after retries for {}",
                                item.virtual_path
                            ));
                        }
                        break;
                    }
                    pending = retry_next;
                    tokio::time::sleep(max_wait).await;
                }
                Err(e) => {
                    if attempt == 3 {
                        warn!(account = %account_id, error = %e, "Batch delete request failed; restoring nodes");
                        for item in pending {
                            restore_deleted_node(ctx, &item);
                        }
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(300 * (1u64 << attempt))).await;
                }
            }
        }
    }
}

fn collapse_account_deletes(
    ctx: &CoalescerContext,
    account_id: &str,
    kind: ProviderKind,
    items: Vec<PendingDelete>,
) -> Vec<PendingDelete> {
    if kind == ProviderKind::S3 {
        // S3 uses flat object keys under virtual prefixes; keep object keys and drop empty virtual dirs.
        return items
            .into_iter()
            .filter(|d| !d.remote_id.is_empty())
            .collect();
    }

    let mut collapsible_dirs: HashSet<String> = HashSet::new();
    for item in &items {
        if item.is_dir
            && !item.remote_id.is_empty()
            && !ctx
                .routing_table
                .has_account_entries_under(&item.virtual_path, account_id)
        {
            collapsible_dirs.insert(item.virtual_path.trim_end_matches('/').to_ascii_lowercase());
        }
    }

    if collapsible_dirs.is_empty() {
        return items;
    }

    items
        .into_iter()
        .filter(|item| {
            let norm = item.virtual_path.trim_end_matches('/').to_ascii_lowercase();
            // Keep the folder itself, drop any child whose ancestor is in `collapsible_dirs`.
            !collapsible_dirs.iter().any(|dir| {
                norm != *dir && norm.starts_with(&format!("{dir}/"))
            })
        })
        .collect()
}

fn restore_deleted_node(ctx: &CoalescerContext, item: &PendingDelete) {
    if item.is_striped_chunk || item.is_dir {
        return;
    }
    let _ = ctx.routing_table.insert_file(NewFileParams {
        parent_ino: item.parent_ino,
        name: &item.name,
        size: item.size_bytes,
        mime_type: "application/octet-stream",
        modified_time: item.modified_time,
        created_time: item.created_time,
        location: item.location.clone(),
        web_view_link: None,
    });
    ctx.notifier.notify_created(&item.virtual_path);
}

async fn flush_single_upload(ctx: &CoalescerContext, upload: PendingUpload) {
    let size = upload.data.len() as u64;
    let decision = match ctx
        .placement_engine
        .resolve_placement_with_affinity(
            size.max(1),
            &upload.filename,
            &*ctx.prompter,
            upload.preferred_account.as_deref(),
        )
        .await
    {
        Ok(d) => d,
        Err(e) => {
            warn!(path = %upload.virtual_path, error = %e, "Deferred upload placement failed");
            (ctx.on_event)(format!("Upload failed for {}: {e}", upload.virtual_path));
            return;
        }
    };

    let PlacementDecision::SingleAccount(mut guard) = decision else {
        warn!(path = %upload.virtual_path, "Deferred small upload resolved to striping unexpectedly");
        return;
    };

    let account_id = guard.account_id.clone();
    let token = match resolve_token(ctx, &account_id).await {
        Ok(t) => t,
        Err(e) => {
            warn!(path = %upload.virtual_path, error = %e, "Deferred upload token error");
            return;
        }
    };

    let parent_remote = match UcloudFsDriver::ensure_remote_folder_chain_single_flight(
        &ctx.routing_table,
        &ctx.client,
        &ctx.sync_engine,
        &ctx.mkdir_inflight,
        upload.parent_ino,
        &account_id,
        &token,
    )
    .await
    {
        Ok(p) => p,
        Err(e) => {
            warn!(path = %upload.virtual_path, error = %e, "Deferred upload folder chain failed");
            (ctx.on_event)(format!("Upload failed for {}: {e}", upload.virtual_path));
            return;
        }
    };

    let metadata = GoogleFileInput {
        name: upload.filename.clone(),
        mime_type: Some("application/octet-stream".to_string()),
        parents: parent_remote.map(|pid| vec![pid]),
        app_properties: None,
    };

    let file_id = match ctx
        .client
        .upload_single_shot(
            &account_id,
            &token,
            &metadata,
            upload.data,
            upload.modified_time_rfc3339.as_deref(),
        )
        .await
    {
        Ok(id) => id,
        Err(e) => {
            warn!(path = %upload.virtual_path, error = %e, "Single-shot upload failed");
            (ctx.on_event)(format!("Upload failed for {}: {e}", upload.virtual_path));
            return;
        }
    };

    guard.commit();

    let detached = if let Some((_, old_acc, old_fid)) = &upload.overwriting_existing {
        ctx.sync_engine.record_local_mutation(old_acc, old_fid);
        ctx.routing_table
            .remove(upload.parent_ino, &upload.filename)
            .ok()
    } else {
        None
    };

    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    if let Err(e) = ctx.routing_table.insert_file(NewFileParams {
        parent_ino: upload.parent_ino,
        name: &upload.filename,
        size,
        mime_type: "application/octet-stream",
        modified_time: now_secs,
        created_time: now_secs,
        location: StorageLocation::SingleAccount {
            account_id: account_id.clone(),
            google_file_id: file_id.clone(),
        },
        web_view_link: None,
    }) {
        if let Some(old_node) = detached {
            let _ = ctx.routing_table.insert_file(NewFileParams {
                parent_ino: upload.parent_ino,
                name: &old_node.name,
                size: old_node.size,
                mime_type: &old_node.mime_type,
                modified_time: old_node.modified_time,
                created_time: old_node.created_time,
                location: old_node.location,
                web_view_link: old_node.web_view_link,
            });
        }
        warn!(path = %upload.virtual_path, error = %e, "Failed to insert single-shot upload into routing table");
        return;
    }

    if let Some((_, old_acc, old_fid)) = upload.overwriting_existing
        && let Ok(old_tok) = resolve_token(ctx, &old_acc).await
    {
        let _ = ctx.client.delete_file(&old_acc, &old_tok, &old_fid).await;
    }

    ctx.sync_engine.record_local_upsert(&account_id, &file_id);
    ctx.notifier.notify_created(&upload.virtual_path);
    (ctx.on_event)(format!("Uploaded {}", upload.virtual_path));
    info!(path = %upload.virtual_path, size, "Committed single-shot deferred upload");
}
