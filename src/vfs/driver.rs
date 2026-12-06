use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use dashmap::DashMap;
use tokio::sync::{Mutex, Notify, Semaphore};
use tracing::{debug, info, warn};

use crate::error::VfsError;
use crate::network::client::GoogleFileInput;
use crate::network::provider::ProviderClient;
use crate::routing::chunker::{FileManifest, OversizedFileChunker, StreamingStripedUpload};
use crate::routing::coalescer::{
    CoalescerContext, CoalescerStats, MutationCoalescer, PendingDelete, PendingUpload,
    SINGLE_SHOT_RAM_CAP_BYTES,
};
use crate::routing::inode::{NewFileParams, StorageLocation, VirtualInode};
use crate::routing::placement::{
    PlacementDecision, PlacementEngine, SingleReservationGuard, StripedPlacementPlan,
    StripedReservationGuard,
};
use crate::routing::sync::DeltaSyncEngine;
use crate::routing::InMemoryRoutingTable;
use crate::security::session::SessionController;
use crate::stream::backpressure::{MemoryBackpressureValve, MemoryReservation};
use crate::stream::read_window::{
    ByteSource, MockByteSource, SingleAccountByteSource, StripedManifestByteSource,
};
use crate::stream::write_spool::EphemeralWriteHandle;
use crate::vfs::notify::ShellNotifier;
use crate::vfs::prompt::ChunkPrompter;
use crate::vfs::sandbox::{self, ffi_boundary_guard};

/// Volume metrics and filesystem capabilities reported to the OS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub case_sensitive_search: bool,
    pub case_preserved_names: bool,
    pub unicode_on_disk: bool,
    pub reparse_points: bool,
    pub operation_timeout_ms: u32,
    pub volume_label: String,
}

/// Metadata attributes for a virtual file or directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    pub ino: u64,
    pub size: u64,
    pub allocation_size: u64,
    pub is_directory: bool,
    pub is_readonly: bool,
    pub created_time: u64,
    pub modified_time: u64,
    pub file_attributes: u32,
}

pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
pub const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;
pub const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;

/// Directory entry returned during directory enumeration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub ino: u64,
    pub name: String,
    pub is_directory: bool,
    pub size: u64,
}

/// State of a file in pending write / upload lifecycle.
struct WritePendingState {
    path: String,
    parent_ino: u64,
    filename: String,
    #[allow(dead_code)]
    allocation_size: u64,
    write_spool: Option<EphemeralWriteHandle>,
    single_guard: Option<SingleReservationGuard>,
    striped_guard: Option<StripedReservationGuard>,
    striped_plan: Option<StripedPlacementPlan>,
    striped_uploader: Option<StreamingStripedUpload>,
    uploaded_bytes: Vec<u8>,
    ram_reservations: Vec<MemoryReservation>,
    modified_time_rfc3339: Option<String>,
    delete_on_close: bool,
    preferred_account: Option<String>,
    overwriting_existing: Option<(u64, String, String)>,
}

/// Block size for the shared inode page cache (512 KB fast blocks).
pub const SHARED_BLOCK_SIZE: u64 = 512 * 1024;
/// Maximum number of blocks stored in the shared inode page cache (128 MB total shared cache).
pub const MAX_SHARED_BLOCKS: usize = 256;
/// Lookahead window for continuous background prefetching (8 MB continuous lookahead).
pub const READAHEAD_BLOCKS: u64 = 16;
/// Maximum concurrent HTTP/2 prefetch streams per cached source.
pub const MAX_CONCURRENT_PREFETCH: usize = 4;

struct CachedBlockEntry {
    seq: u64,
    bytes: Bytes,
}

/// Shared Inode Page Cache dividing files into 512 KB blocks with LRU eviction,
/// `MemoryBackpressureValve` ceiling awareness, and single-flight Notify coordination.
pub struct SharedBlockCache {
    blocks: DashMap<(u64, u64), CachedBlockEntry>,
    in_flight: DashMap<(u64, u64), Arc<Notify>>,
    max_blocks: usize,
    access_seq: AtomicU64,
    cached_bytes: AtomicUsize,
    valve: Option<Arc<MemoryBackpressureValve>>,
}

impl Default for SharedBlockCache {
    fn default() -> Self {
        Self::new(MAX_SHARED_BLOCKS)
    }
}

impl SharedBlockCache {
    #[must_use]
    pub fn new(max_blocks: usize) -> Self {
        Self {
            blocks: DashMap::new(),
            in_flight: DashMap::new(),
            max_blocks: max_blocks.max(1),
            access_seq: AtomicU64::new(1),
            cached_bytes: AtomicUsize::new(0),
            valve: None,
        }
    }

    #[must_use]
    pub fn with_valve(max_blocks: usize, valve: Arc<MemoryBackpressureValve>) -> Self {
        Self {
            blocks: DashMap::new(),
            in_flight: DashMap::new(),
            max_blocks: max_blocks.max(1),
            access_seq: AtomicU64::new(1),
            cached_bytes: AtomicUsize::new(0),
            valve: Some(valve),
        }
    }

    fn next_seq(&self) -> u64 {
        self.access_seq.fetch_add(1, Ordering::Relaxed)
    }

    /// Retrieves a block from cache if present, updating its LRU access sequence.
    #[must_use]
    pub fn get(&self, ino: u64, block_index: u64) -> Option<Bytes> {
        if let Some(mut entry) = self.blocks.get_mut(&(ino, block_index)) {
            entry.seq = self.access_seq.fetch_add(1, Ordering::Relaxed);
            Some(entry.bytes.clone())
        } else {
            None
        }
    }

    /// Returns whether a block is currently resident in cache.
    #[must_use]
    pub fn contains(&self, ino: u64, block_index: u64) -> bool {
        self.blocks.contains_key(&(ino, block_index))
    }

    /// Returns whether a block is currently in-flight being downloaded.
    #[must_use]
    pub fn is_in_flight(&self, ino: u64, block_index: u64) -> bool {
        self.in_flight.contains_key(&(ino, block_index))
    }

    /// Returns whether a block is resident in cache or currently in-flight.
    #[must_use]
    pub fn contains_or_in_flight(&self, ino: u64, block_index: u64) -> bool {
        self.blocks.contains_key(&(ino, block_index)) || self.in_flight.contains_key(&(ino, block_index))
    }

    /// Registers or retrieves an in-flight Notify for a block.
    /// Returns `(Arc<Notify>, bool)` where bool is `true` if this caller is the leader that must initiate the fetch.
    pub fn get_or_create_in_flight(&self, ino: u64, block_index: u64) -> (Arc<Notify>, bool) {
        use dashmap::mapref::entry::Entry;
        match self.in_flight.entry((ino, block_index)) {
            Entry::Occupied(occ) => (Arc::clone(occ.get()), false),
            Entry::Vacant(vac) => {
                let notify = Arc::new(Notify::new());
                vac.insert(Arc::clone(&notify));
                (notify, true)
            }
        }
    }

    /// Removes an in-flight entry for a completed or aborted block fetch.
    pub fn remove_in_flight(&self, ino: u64, block_index: u64) {
        self.in_flight.remove(&(ino, block_index));
    }

    fn evict_oldest(&self) -> bool {
        let oldest_key = self
            .blocks
            .iter()
            .min_by_key(|entry| entry.value().seq)
            .map(|entry| *entry.key());
        if let Some((_, removed)) = oldest_key.and_then(|key| self.blocks.remove(&key)) {
            self.cached_bytes
                .fetch_sub(removed.bytes.len(), Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    fn exceeds_valve_ceiling(&self, extra_bytes: usize) -> bool {
        let Some(valve) = &self.valve else {
            return false;
        };
        valve
            .current_usage()
            .saturating_add(self.cached_bytes.load(Ordering::Relaxed))
            .saturating_add(extra_bytes)
            > valve.ceiling()
    }

    /// Inserts a block into cache with LRU eviction and optional `MemoryBackpressureValve` ceiling check.
    pub fn insert(&self, ino: u64, block_index: u64, bytes: Bytes) {
        let seq = self.next_seq();
        if let Some((_, removed)) = self.blocks.remove(&(ino, block_index)) {
            self.cached_bytes
                .fetch_sub(removed.bytes.len(), Ordering::Relaxed);
        }

        if self.blocks.len() >= self.max_blocks {
            self.evict_oldest();
        }

        let needed = bytes.len();
        while self.exceeds_valve_ceiling(needed) && self.evict_oldest() {}
        if self.exceeds_valve_ceiling(needed) {
            // Global RAM ceiling is saturated by higher-priority active streams; skip caching.
            return;
        }

        self.cached_bytes.fetch_add(needed, Ordering::Relaxed);
        if let Some(prev) = self.blocks.insert(
            (ino, block_index),
            CachedBlockEntry { seq, bytes },
        ) {
            self.cached_bytes
                .fetch_sub(prev.bytes.len(), Ordering::Relaxed);
        }
    }

    /// Total cached bytes currently held in the page cache.
    #[must_use]
    pub fn cached_bytes(&self) -> usize {
        self.cached_bytes.load(Ordering::Relaxed)
    }

    /// Evicts all cached blocks belonging to `ino` (called on file overwrite/delete).
    pub fn invalidate_inode(&self, ino: u64) {
        self.blocks.retain(|(entry_ino, _), entry| {
            if *entry_ino == ino {
                self.cached_bytes
                    .fetch_sub(entry.bytes.len(), Ordering::Relaxed);
                false
            } else {
                true
            }
        });
    }

    /// Clears all cached blocks and in-flight tracking.
    pub fn clear(&self) {
        self.blocks.clear();
        self.in_flight.clear();
        self.cached_bytes.store(0, Ordering::Relaxed);
    }

    /// Number of cached blocks currently stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    /// Returns whether the cache is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

/// Direct page-cache byte source with 512 KB fast blocks, smart tail-seek awareness,
/// lock-free parallel reads, and paced background read-ahead.
pub struct CachedByteSource {
    pub ino: u64,
    pub file_size: u64,
    pub inner: Arc<dyn ByteSource>,
    pub cache: Arc<SharedBlockCache>,
    pub hot_header_cache: Arc<DashMap<u64, HotHeaderCacheEntry>>,
    pub rt_handle: tokio::runtime::Handle,
    pub active_cursor: Arc<AtomicU64>,
    pub prefetch_semaphore: Arc<Semaphore>,
}

impl CachedByteSource {
    #[must_use]
    pub fn new(
        ino: u64,
        file_size: u64,
        inner: Arc<dyn ByteSource>,
        cache: Arc<SharedBlockCache>,
        hot_header_cache: Arc<DashMap<u64, HotHeaderCacheEntry>>,
        rt_handle: tokio::runtime::Handle,
    ) -> Self {
        Self {
            ino,
            file_size,
            inner,
            cache,
            hot_header_cache,
            rt_handle,
            active_cursor: Arc::new(AtomicU64::new(0)),
            prefetch_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_PREFETCH)),
        }
    }

    /// Clones Arc references to produce an owned source instance for moving into detached tokio::spawn tasks.
    #[must_use]
    pub fn clone_source(&self) -> Self {
        Self {
            ino: self.ino,
            file_size: self.file_size,
            inner: Arc::clone(&self.inner),
            cache: Arc::clone(&self.cache),
            hot_header_cache: Arc::clone(&self.hot_header_cache),
            rt_handle: self.rt_handle.clone(),
            active_cursor: Arc::clone(&self.active_cursor),
            prefetch_semaphore: Arc::clone(&self.prefetch_semaphore),
        }
    }

    /// Spawns a background task to fetch a single block into shared cache if not already cached or in-flight.
    pub fn prefetch_block(&self, block_index: u64) {
        if self.cache.contains_or_in_flight(self.ino, block_index) {
            return;
        }

        let b_start = block_index * SHARED_BLOCK_SIZE;
        if b_start >= self.file_size {
            return;
        }

        let source = self.clone_source();
        self.rt_handle.spawn(async move {
            let _ = source.get_or_fetch_block(block_index).await;
        });
    }

    /// Triggers paced sequential read-ahead for up to READAHEAD_BLOCKS ahead of `current_block`,
    /// bounded by the prefetch semaphore (up to MAX_CONCURRENT_PREFETCH parallel HTTP/2 streams).
    pub fn trigger_paced_readahead(&self, current_block: u64) {
        let max_block = self.file_size.saturating_sub(1) / SHARED_BLOCK_SIZE;
        let target_start = current_block + 1;
        let target_end = (current_block + READAHEAD_BLOCKS).min(max_block);
        if target_start > target_end {
            return;
        }

        self.active_cursor.store(current_block, Ordering::SeqCst);

        for next_b in target_start..=target_end {
            if self.cache.contains_or_in_flight(self.ino, next_b) {
                continue;
            }

            let Ok(permit) = self.prefetch_semaphore.clone().try_acquire_owned() else {
                // Concurrency throttle: all prefetch slots are busy
                break;
            };

            let source = self.clone_source();
            self.rt_handle.spawn(async move {
                let _permit = permit;
                let _ = source.get_or_fetch_block(next_b).await;
            });
        }
    }

    /// Ensures the blocks ahead of `current_block` are prefetched.
    pub fn ensure_readahead_buffered(&self, current_block: u64) {
        self.trigger_paced_readahead(current_block);
    }

    /// Fetches a single 512 KB block from cache or network with single-flight detached background fetching.
    pub async fn get_or_fetch_block(&self, block_index: u64) -> Result<Bytes, VfsError> {
        if let Some(bytes) = self.cache.get(self.ino, block_index) {
            return Ok(bytes);
        }

        let b_start = block_index * SHARED_BLOCK_SIZE;
        if b_start >= self.file_size {
            return Ok(Bytes::new());
        }

        let (notify, is_leader) = self.cache.get_or_create_in_flight(self.ino, block_index);

        if is_leader {
            let source = self.clone_source();
            let notify_task = Arc::clone(&notify);
            self.rt_handle.spawn(async move {
                let b_end = ((block_index + 1) * SHARED_BLOCK_SIZE)
                    .min(source.file_size)
                    .saturating_sub(1);
                let res = source.inner.fetch_range(b_start, b_end).await;
                match res {
                    Ok(bytes) => {
                        source.cache.insert(source.ino, block_index, bytes);
                    }
                    Err(err) => {
                        warn!(
                            ino = source.ino,
                            block_index,
                            error = %err,
                            "Block fetch failed in background task"
                        );
                    }
                }
                // CRITICAL ANTI-HANG INVARIANT: Always remove in-flight and notify waiters on both Ok and Err
                source.cache.remove_in_flight(source.ino, block_index);
                notify_task.notify_waiters();
            });
        }

        let notified = notify.notified();
        if let Some(bytes) = self.cache.get(self.ino, block_index) {
            return Ok(bytes);
        }
        if !self.cache.is_in_flight(self.ino, block_index) {
            return self.cache.get(self.ino, block_index).ok_or_else(|| {
                VfsError::InternalFault(format!(
                    "Failed to fetch block {block_index} for inode {}",
                    self.ino
                ))
            });
        }

        notified.await;

        if let Some(bytes) = self.cache.get(self.ino, block_index) {
            Ok(bytes)
        } else {
            Err(VfsError::InternalFault(format!(
                "Failed to fetch block {block_index} for inode {}",
                self.ino
            )))
        }
    }

    /// Fetches an exact byte range directly and lock-free for OS ReadFile requests.
    pub async fn fetch_range(&self, offset: u64, length: usize) -> Result<Bytes, VfsError> {
        let file_size = self.file_size;
        if offset >= file_size || length == 0 {
            return Ok(Bytes::new());
        }

        let req_len = (length as u64).min(file_size - offset) as usize;

        // 1. Check Hot Header Cache for head slice (<512 KB, 30s TTL)
        if offset + req_len as u64 <= 512 * 1024
            && let Some(entry) = self.hot_header_cache.get(&self.ino)
            && entry.timestamp.elapsed() < Duration::from_secs(30)
            && let Some(head) = &entry.head
        {
            let off = offset as usize;
            if off + req_len <= head.len() {
                debug!(ino = self.ino, offset, req_len, "Hot Header Cache head hit (<0.001 ms)");
                self.trigger_paced_readahead(0);
                return Ok(Bytes::copy_from_slice(&head[off..off + req_len]));
            }
        }

        // 2. Check Hot Header Cache for tail slice
        if let Some(entry) = self.hot_header_cache.get(&self.ino)
            && entry.timestamp.elapsed() < Duration::from_secs(30)
            && let Some((tail_start, tail_bytes)) = &entry.tail
        {
            let t_start = *tail_start;
            let t_end = t_start + tail_bytes.len() as u64;
            if offset >= t_start && offset + req_len as u64 <= t_end {
                let off = (offset - t_start) as usize;
                debug!(ino = self.ino, offset, req_len, "Hot Header Cache tail hit (<0.001 ms)");
                return Ok(Bytes::copy_from_slice(&tail_bytes[off..off + req_len]));
            }
        }

        let inclusive_end = offset + req_len as u64 - 1;
        let start_block = offset / SHARED_BLOCK_SIZE;
        let end_block = inclusive_end / SHARED_BLOCK_SIZE;

        // Check if offset is in the Tail Zone (final 4 MB of a file > 16 MB)
        let in_tail_zone = file_size > 16 * 1024 * 1024
            && offset >= file_size.saturating_sub(4 * 1024 * 1024);

        // Always proactively trigger background readahead ahead of the current read point if not in tail zone
        if !in_tail_zone {
            self.trigger_paced_readahead(end_block);
        }

        // Fetch required block(s) concurrently across HTTP/2 streams
        let mut assembled = Vec::with_capacity(req_len);
        if start_block == end_block {
            let block_bytes = self.get_or_fetch_block(start_block).await?;
            let b_start = start_block * SHARED_BLOCK_SIZE;
            let b_end = ((start_block + 1) * SHARED_BLOCK_SIZE)
                .min(file_size)
                .saturating_sub(1);
            let overlap_start = offset.max(b_start);
            let overlap_end = inclusive_end.min(b_end);
            if overlap_start <= overlap_end {
                let rel_start = (overlap_start - b_start) as usize;
                let rel_end = (overlap_end - b_start + 1) as usize;
                if rel_start < block_bytes.len() {
                    let slice_end = rel_end.min(block_bytes.len());
                    assembled.extend_from_slice(&block_bytes[rel_start..slice_end]);
                }
            }
        } else {
            let mut set = tokio::task::JoinSet::new();
            for b in start_block..=end_block {
                let src = self.clone_source();
                set.spawn(async move {
                    let bytes = src.get_or_fetch_block(b).await?;
                    Ok::<(u64, Bytes), VfsError>((b, bytes))
                });
            }
            let count = (end_block - start_block + 1) as usize;
            let mut fetched_blocks = vec![None; count];
            while let Some(joined) = set.join_next().await {
                let (b, bytes) = joined.map_err(|e| {
                    VfsError::InternalFault(format!("Block fetch task panicked: {e}"))
                })??;
                fetched_blocks[(b - start_block) as usize] = Some(bytes);
            }
            for (idx, maybe_bytes) in fetched_blocks.into_iter().enumerate() {
                let cur_block = start_block + idx as u64;
                let block_bytes = maybe_bytes.ok_or_else(|| {
                    VfsError::InternalFault(format!("Missing block {cur_block}"))
                })?;
                let b_start = cur_block * SHARED_BLOCK_SIZE;
                let b_end = ((cur_block + 1) * SHARED_BLOCK_SIZE)
                    .min(file_size)
                    .saturating_sub(1);
                let overlap_start = offset.max(b_start);
                let overlap_end = inclusive_end.min(b_end);
                if overlap_start <= overlap_end {
                    let rel_start = (overlap_start - b_start) as usize;
                    let rel_end = (overlap_end - b_start + 1) as usize;
                    if rel_start < block_bytes.len() {
                        let slice_end = rel_end.min(block_bytes.len());
                        assembled.extend_from_slice(&block_bytes[rel_start..slice_end]);
                    }
                }
            }
        }

        if self.hot_header_cache.len() > 64 {
            self.hot_header_cache
                .retain(|_, e| e.timestamp.elapsed() < Duration::from_secs(30));
        }

        // Populate Hot Header Cache for head (if reading from offset 0)
        if offset == 0 && !assembled.is_empty() {
            let head_len = (512 * 1024).min(assembled.len());
            let head_bytes = Bytes::copy_from_slice(&assembled[..head_len]);
            let mut entry = self.hot_header_cache.entry(self.ino).or_insert_with(|| HotHeaderCacheEntry {
                head: None,
                tail: None,
                timestamp: Instant::now(),
            });
            entry.head = Some(head_bytes);
            entry.timestamp = Instant::now();
        }

        // Populate Hot Header Cache for tail (if in tail zone)
        if in_tail_zone && !assembled.is_empty() {
            let mut entry = self.hot_header_cache.entry(self.ino).or_insert_with(|| HotHeaderCacheEntry {
                head: None,
                tail: None,
                timestamp: Instant::now(),
            });
            entry.tail = Some((offset, Bytes::copy_from_slice(&assembled)));
            entry.timestamp = Instant::now();
        }

        Ok(Bytes::from(assembled))
    }
}

impl ByteSource for CachedByteSource {
    fn file_size(&self) -> u64 {
        self.file_size
    }

    fn fetch_range<'a>(
        &'a self,
        start: u64,
        end: u64,
    ) -> crate::stream::read_window::BoxFuture<'a, Result<Bytes, VfsError>> {
        let length = (end.saturating_sub(start) + 1) as usize;
        Box::pin(self.fetch_range(start, length))
    }
}

/// In-flight state of an open file or directory handle.
#[derive(Clone)]
enum HandleState {
    Directory {
        #[allow(dead_code)]
        ino: u64,
    },
    ReadShared {
        ino: u64,
        source: Arc<CachedByteSource>,
    },
    ReadVirtual {
        ino: u64,
        bytes: Bytes,
    },
    WritePending(Arc<Mutex<WritePendingState>>),
}

/// Hot Header Cache entry storing initial 512 KB and tail 512 KB of recently accessed files.
#[derive(Debug, Clone)]
pub struct HotHeaderCacheEntry {
    pub head: Option<Bytes>,
    pub tail: Option<(u64, Bytes)>,
    pub timestamp: std::time::Instant,
}

/// Core dependencies required to initialize the VFS driver.
pub struct DriverDependencies {
    pub routing_table: Arc<InMemoryRoutingTable>,
    pub placement_engine: Arc<PlacementEngine>,
    pub session: Arc<SessionController>,
    pub client: ProviderClient,
    pub sync_engine: Arc<DeltaSyncEngine>,
    pub notifier: Arc<dyn ShellNotifier>,
    pub prompter: Arc<dyn ChunkPrompter>,
    pub valve: Arc<MemoryBackpressureValve>,
    pub rt_handle: tokio::runtime::Handle,
    pub volume_label: Option<String>,
}

/// A file replaced by an in-place overwrite. It is detached from the routing table before the
/// replacement is inserted (to avoid a false name collision) but stays recoverable until the
/// replacement is fully committed.
struct DetachedOverwrite {
    /// Routing-table node removed for the overwrite; `None` if the entry had already vanished.
    node: Option<VirtualInode>,
    account_id: String,
    google_file_id: String,
}

pub type EventSink = Arc<dyn Fn(String) + Send + Sync>;

/// Unified sandboxed VFS Driver bridging OS filesystem IRPs into the core ucloud-fs engine.
pub struct UcloudFsDriver {
    routing_table: Arc<InMemoryRoutingTable>,
    placement_engine: Arc<PlacementEngine>,
    session: Arc<SessionController>,
    client: ProviderClient,
    sync_engine: Arc<DeltaSyncEngine>,
    notifier: Arc<dyn ShellNotifier>,
    prompter: Arc<dyn ChunkPrompter>,
    valve: Arc<MemoryBackpressureValve>,
    rt_handle: tokio::runtime::Handle,
    open_handles: DashMap<u64, HandleState>,
    next_fh: AtomicU64,
    account_tokens: DashMap<String, String>,
    mock_files: DashMap<String, Bytes>,
    pub hot_header_cache: Arc<DashMap<u64, HotHeaderCacheEntry>>,
    pub shared_block_cache: Arc<SharedBlockCache>,
    manifest_cache: DashMap<u64, FileManifest>,
    volume_label: RwLock<String>,
    is_mounted: AtomicBool,
    event_sink: Arc<RwLock<Option<EventSink>>>,
    recent_access_events: DashMap<u64, std::time::Instant>,
    last_access_prune: std::sync::Mutex<std::time::Instant>,
    coalescer: MutationCoalescer,
    coalescer_tokens: Arc<DashMap<String, String>>,
    mkdir_inflight: Arc<DashMap<(String, String), Arc<Notify>>>,
}

impl UcloudFsDriver {
    /// Creates a new `UcloudFsDriver`.
    #[must_use]
    pub fn new(deps: DriverDependencies) -> Self {
        let shared_block_cache = Arc::new(SharedBlockCache::with_valve(
            MAX_SHARED_BLOCKS,
            Arc::clone(&deps.valve),
        ));
        let event_sink = Arc::new(RwLock::new(None::<EventSink>));
        let is_mounted = AtomicBool::new(true);
        let coalescer_tokens = Arc::new(DashMap::new());
        let mkdir_inflight = Arc::new(DashMap::new());
        let sink_ref = Arc::clone(&event_sink);
        if let Some(lim) = deps.client.limiter_arc(None) {
            deps.placement_engine.set_limiter(lim);
        }
        let coalescer = MutationCoalescer::spawn(
            CoalescerContext {
                routing_table: Arc::clone(&deps.routing_table),
                placement_engine: Arc::clone(&deps.placement_engine),
                session: Arc::clone(&deps.session),
                client: deps.client.clone(),
                sync_engine: Arc::clone(&deps.sync_engine),
                notifier: Arc::clone(&deps.notifier),
                prompter: Arc::clone(&deps.prompter),
                account_tokens: Arc::clone(&coalescer_tokens),
                mkdir_inflight: Arc::clone(&mkdir_inflight),
                on_event: Arc::new(move |msg| {
                    if let Ok(g) = sink_ref.read()
                        && let Some(cb) = g.as_ref()
                    {
                        cb(msg);
                    }
                }),
            },
            &deps.rt_handle,
        );
        Self {
            routing_table: deps.routing_table,
            placement_engine: deps.placement_engine,
            session: deps.session,
            client: deps.client,
            sync_engine: deps.sync_engine,
            notifier: deps.notifier,
            prompter: deps.prompter,
            valve: deps.valve,
            rt_handle: deps.rt_handle,
            open_handles: DashMap::new(),
            next_fh: AtomicU64::new(100),
            account_tokens: DashMap::new(),
            mock_files: DashMap::new(),
            hot_header_cache: Arc::new(DashMap::new()),
            shared_block_cache,
            manifest_cache: DashMap::new(),
            volume_label: RwLock::new(
                deps.volume_label.unwrap_or_else(|| "ucloud".to_string()),
            ),
            is_mounted,
            event_sink,
            recent_access_events: DashMap::new(),
            last_access_prune: std::sync::Mutex::new(std::time::Instant::now()),
            coalescer,
            coalescer_tokens,
            mkdir_inflight,
        }
    }

    /// Registers an optional activity event sink for UI telemetry.
    pub fn set_event_sink(&self, sink: EventSink) {
        if let Ok(mut guard) = self.event_sink.write() {
            *guard = Some(sink);
        }
    }

    /// Flushes all pending coalesced uploads and batch deletes.
    pub async fn flush_coalescer(&self) {
        self.coalescer.flush_all().await;
    }

    /// Synchronous coalescer drain for OS threads outside a Tokio runtime.
    pub fn block_on_flush_coalescer(&self) {
        self.rt_handle.block_on(self.coalescer.flush_all());
    }

    /// Returns live `MutationCoalescer` queue depth for UI telemetry.
    #[must_use]
    pub fn coalescer_stats(&self) -> CoalescerStats {
        self.coalescer.stats()
    }

    /// Returns currently throttled account IDs from the underlying limiter.
    #[must_use]
    pub fn throttled_accounts(&self) -> Vec<String> {
        self.client
            .limiter_arc(None)
            .map(|l| l.throttled_accounts())
            .unwrap_or_default()
    }

    /// Returns the number of queued coalescer writes targeting `account_id`.
    #[must_use]
    pub fn account_queue_depth(&self, account_id: &str) -> usize {
        self.coalescer.account_queue_depth(account_id)
    }

    /// Marks an open `WritePending` handle for `delete_on_close` and returns `true` if handled.
    pub fn mark_delete_on_close(&self, fh: u64) -> bool {
        let Some(HandleState::WritePending(wp_mutex)) = self.open_handles.get(&fh).map(|g| g.value().clone()) else {
            return false;
        };
        if let Ok(mut wp) = wp_mutex.try_lock() {
            wp.delete_on_close = true;
            wp.ram_reservations.clear();
            wp.uploaded_bytes.clear();
            return true;
        }
        false
    }

    /// Stores a pending `modifiedTime` RFC3339 timestamp on an open `WritePending` handle.
    pub fn set_basic_info_mtime(&self, fh: u64, mtime_rfc3339: Option<String>) {
        let Some(mtime) = mtime_rfc3339 else {
            return;
        };
        if let Some(HandleState::WritePending(wp_mutex)) = self.open_handles.get(&fh).map(|g| g.value().clone())
            && let Ok(mut wp) = wp_mutex.try_lock()
        {
            wp.modified_time_rfc3339 = Some(mtime);
        }
    }

    fn emit_event(&self, msg: impl Into<String>) {
        if !self.is_mounted.load(Ordering::Relaxed) {
            return;
        }
        let sink = self
            .event_sink
            .read()
            .ok()
            .and_then(|g| g.clone());
        if let Some(cb) = sink {
            cb(msg.into());
        }
    }

    fn emit_access_event(&self, ino: u64, path: &str) {
        let now = std::time::Instant::now();
        let cooldown = Duration::from_secs(15);
        let should_emit = {
            match self.recent_access_events.entry(ino) {
                dashmap::mapref::entry::Entry::Occupied(mut occ) => {
                    if now.duration_since(*occ.get()) >= cooldown {
                        occ.insert(now);
                        true
                    } else {
                        false
                    }
                }
                dashmap::mapref::entry::Entry::Vacant(vac) => {
                    vac.insert(now);
                    true
                }
            }
        };
        if self.recent_access_events.len() > 256
            && let Ok(mut last) = self.last_access_prune.try_lock()
            && now.duration_since(*last) >= cooldown
        {
            *last = now;
            self.recent_access_events
                .retain(|_, ts| now.duration_since(*ts) < cooldown);
        }
        if should_emit {
            self.emit_event(format!("Accessed {path}"));
        }
    }

    /// Returns combined RAM usage across the resident block cache and active backpressure reservations.
    #[must_use]
    pub fn cached_ram_bytes(&self) -> usize {
        self.shared_block_cache
            .cached_bytes()
            .saturating_add(self.valve.current_usage())
    }

    /// Sets a new volume label dynamically (e.g. from Windows Explorer rename).
    pub fn set_volume_label(&self, label: &str) {
        if let Ok(mut guard) = self.volume_label.write() {
            *guard = label.to_string();
        }
    }

    /// Retrieves the current volume label.
    #[must_use]
    pub fn get_volume_label(&self) -> String {
        self.volume_label
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    /// Dynamically registers a newly added Google account into the live driver,
    /// updating routing tables, token cache, and placement engine storage quotas.
    pub fn register_account(&self, account_id: &str, token: &str, limit_bytes: u64, used_bytes: u64) {
        self.set_account_token(account_id, token);
        self.placement_engine.register_account(account_id, limit_bytes, used_bytes);
        info!(account = %account_id, limit_bytes, used_bytes, "Dynamically registered new account in driver");
    }

    /// Registers an OAuth token for a linked Google account.
    pub fn set_account_token(&self, account_id: &str, token: &str) {
        self.account_tokens.insert(account_id.to_string(), token.to_string());
        self.coalescer_tokens.insert(account_id.to_string(), token.to_string());
    }

    /// Removes a linked account's cached OAuth token.
    pub fn remove_account_token(&self, account_id: &str) {
        self.account_tokens.remove(account_id);
        self.coalescer_tokens.remove(account_id);
        self.session.remove_account(account_id);
    }

    /// Resolves a fresh access token via `SessionController` (auto-refreshing near expiry),
    /// falling back to the static `account_tokens` map for headless/test harnesses.
    async fn resolve_account_token_async(&self, account_id: &str) -> Result<String, VfsError> {
        if let Some(mgr) = self.session.get_account_sync(account_id) {
            return mgr.get_valid_access_token().await;
        }
        self.account_tokens
            .get(account_id)
            .map(|t| t.clone())
            .ok_or_else(|| {
                VfsError::PermissionDenied(format!("Missing OAuth token for account '{account_id}'"))
            })
    }

    fn all_token_fallbacks(&self) -> HashMap<String, String> {
        self.account_tokens
            .iter()
            .map(|item| (item.key().clone(), item.value().clone()))
            .collect()
    }

    /// Purges all ephemeral driver caches and tokens (used by session lock/expiry hooks).
    pub fn purge_all_caches(&self) {
        self.open_handles.clear();
        self.shared_block_cache.clear();
        self.hot_header_cache.clear();
        self.manifest_cache.clear();
        self.account_tokens.clear();
        self.recent_access_events.clear();
    }

    /// Reconstructs `StripedManifest` virtual files from hydrated `*.ucloud_manifest.json` entries.
    pub async fn hydrate_striped_manifests(&self) -> Result<usize, VfsError> {
        let count_hint = self.routing_table.count();
        let mut manifests_to_reconstruct = Vec::new();
        // Walk from root recursively using readdir_entries
        let mut stack = vec![InMemoryRoutingTable::ROOT_INO];
        while let Some(dir_ino) = stack.pop() {
            if let Ok(entries) = self.routing_table.readdir_entries(dir_ino) {
                for (ino, name, is_dir, _) in entries {
                    if is_dir {
                        stack.push(ino);
                    } else if name.ends_with(".ucloud_manifest.json") {
                        manifests_to_reconstruct.push((dir_ino, ino, name));
                    }
                }
            }
        }

        if manifests_to_reconstruct.is_empty() {
            let _ = count_hint;
            return Ok(0);
        }

        let mut reconstructed = 0usize;
        for (parent_ino, manifest_ino, manifest_name) in manifests_to_reconstruct {
            let Some(node) = self.routing_table.get_inode(manifest_ino) else {
                continue;
            };
            let StorageLocation::SingleAccount {
                account_id,
                google_file_id,
            } = &node.location
            else {
                continue;
            };

            let Ok(token) = self.resolve_account_token_async(account_id).await else {
                continue;
            };
            let Ok(resp) = self
                .client
                .download_stream(account_id, &token, google_file_id, None)
                .await
            else {
                continue;
            };
            let Ok(bytes) = resp.bytes().await else {
                continue;
            };
            let Ok(manifest) = serde_json::from_slice::<FileManifest>(&bytes) else {
                continue;
            };

            let _ = self.routing_table.remove(parent_ino, &manifest_name);
            let striped_location = StorageLocation::StripedManifest {
                manifest_id: manifest.manifest_id.clone(),
                manifest_account_id: account_id.clone(),
                manifest_google_file_id: google_file_id.clone(),
            };
            if let Ok(unified_ino) = self.routing_table.insert_file(NewFileParams {
                parent_ino,
                name: &manifest.filename,
                size: manifest.total_size,
                mime_type: "application/octet-stream",
                modified_time: node.modified_time,
                created_time: node.created_time,
                location: striped_location,
                web_view_link: None,
            }) {
                for chunk in &manifest.chunks {
                    self.routing_table.register_chunk_cloud_id(
                        &chunk.account_id,
                        &chunk.google_file_id,
                        unified_ino,
                    );
                }
                let warning_filename = format!(
                    "{}.CANNOT_ACCESS_WITHOUT_DOWNLOADING.txt",
                    manifest.filename
                );
                let warning_content = OversizedFileChunker::generate_warning_note_content(
                    &manifest.filename,
                    &manifest.chunks,
                );
                let warning_len = warning_content.len() as u64;
                let _ = self.routing_table.insert_file(NewFileParams {
                    parent_ino,
                    name: &warning_filename,
                    size: warning_len,
                    mime_type: "text/plain",
                    modified_time: node.modified_time,
                    created_time: node.created_time,
                    location: StorageLocation::VirtualWarningNote {
                        parent_striped_file_name: manifest.filename.clone(),
                        content: warning_content,
                    },
                    web_view_link: None,
                });
                self.manifest_cache.insert(unified_ino, manifest);
                reconstructed += 1;
            }
        }

        Ok(reconstructed)
    }

    /// Registers a mock file payload for testing mode.
    pub fn set_mock_file(&self, path: &str, data: Bytes) {
        self.mock_files.insert(path.to_string(), data);
    }

    /// Allocates a unique file handle ID.
    fn allocate_fh(&self) -> u64 {
        self.next_fh.fetch_add(1, Ordering::SeqCst)
    }

    /// Mandatory 4-step wrapper guard for synchronous VFS operations.
    pub fn execute_vfs_op<F, R>(&self, path_for_validation: Option<&str>, op: F) -> Result<R, VfsError>
    where
        F: FnOnce() -> Result<R, VfsError>,
    {
        ffi_boundary_guard(
            "vfs_op",
            Err(VfsError::InternalFault("FFI panic contained".to_string())),
            || {
                if !self.is_mounted.load(Ordering::SeqCst) {
                    return Err(VfsError::SessionLocked);
                }
                self.session.verify_session_active()?;

                if let Some(path) = path_for_validation {
                    sandbox::validate_path(path)?;
                }

                op()
            },
        )
    }

    /// Mandatory 4-step wrapper guard for asynchronous VFS operations with 120s timeout.
    pub fn execute_vfs_async_op<F, Fut, R>(&self, path_for_validation: Option<&str>, async_op: F) -> Result<R, VfsError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<R, VfsError>>,
    {
        self.execute_vfs_op(path_for_validation, || {
            let res = if tokio::runtime::Handle::try_current().is_ok() {
                tokio::task::block_in_place(|| {
                    self.rt_handle.block_on(async {
                        tokio::time::timeout(Duration::from_secs(120), async_op()).await
                    })
                })
            } else {
                self.rt_handle.block_on(async {
                    tokio::time::timeout(Duration::from_secs(120), async_op()).await
                })
            };
            res.map_err(|_| VfsError::RateLimitTimeout)?
        })
    }

    /// Volume Parameters: Reports total pool capacity and free space across all linked accounts.
    pub fn get_volume_info(&self) -> Result<VolumeInfo, VfsError> {
        self.execute_vfs_op(None, || {
            let total_bytes = self.placement_engine.total_pool_capacity();
            let free_bytes = self.placement_engine.total_combined_free_space();

            Ok(VolumeInfo {
                total_bytes,
                free_bytes,
                case_sensitive_search: false,
                case_preserved_names: true,
                unicode_on_disk: true,
                reparse_points: false,
                operation_timeout_ms: 300_000,
                volume_label: self.get_volume_label(),
            })
        })
    }

    /// Resolves virtual path to parent inode and basename.
    fn resolve_path_parent_and_name(&self, path: &str) -> Result<(u64, String), VfsError> {
        let clean = path.trim_start_matches('/').trim_start_matches('\\');
        if clean.is_empty() {
            return Ok((InMemoryRoutingTable::ROOT_INO, String::new()));
        }

        let parts: Vec<&str> = clean.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            return Ok((InMemoryRoutingTable::ROOT_INO, String::new()));
        }

        let mut current_ino = InMemoryRoutingTable::ROOT_INO;
        for &name in parts.iter().take(parts.len().saturating_sub(1)) {
            current_ino = self.routing_table.lookup(current_ino, name).ok_or_else(|| {
                VfsError::NotFound(format!("Directory component '{name}' not found"))
            })?;
        }

        let filename = parts.last().map(|s| (*s).to_string()).unwrap_or_default();
        Ok((current_ino, filename))
    }

    /// Resolves virtual path to its inode ID.
    fn resolve_path(&self, path: &str) -> Result<u64, VfsError> {
        let clean = path.trim_start_matches('/').trim_start_matches('\\');
        if clean.is_empty() {
            return Ok(InMemoryRoutingTable::ROOT_INO);
        }

        let (parent_ino, filename) = self.resolve_path_parent_and_name(path)?;
        self.routing_table
            .lookup(parent_ino, &filename)
            .ok_or_else(|| VfsError::NotFound(format!("File or directory '{path}' not found")))
    }

    /// File Info: Evaluated from in-memory routing table (<0.01 ms), flushing any pending
    /// write-behind upload on the target path if not yet materialized.
    pub fn get_file_info(&self, path: &str) -> Result<FileInfo, VfsError> {
        if self.coalescer.stats().pending_uploads > 0 && self.resolve_path(path).is_err() {
            let _ = self.execute_vfs_async_op(Some(path), || async move {
                self.coalescer.wait_path_barrier(path).await;
                Ok(())
            });
        }
        self.execute_vfs_op(Some(path), || {
            let ino = self.resolve_path(path)?;
            let node = self
                .routing_table
                .get_inode(ino)
                .ok_or_else(|| VfsError::NotFound(format!("Inode {ino} not found")))?;

            let attributes = if node.is_directory {
                FILE_ATTRIBUTE_DIRECTORY
            } else if node.is_workspace_doc {
                FILE_ATTRIBUTE_NORMAL | FILE_ATTRIBUTE_READONLY
            } else {
                FILE_ATTRIBUTE_NORMAL
            };

            Ok(FileInfo {
                ino,
                size: node.size,
                allocation_size: node.size,
                is_directory: node.is_directory,
                is_readonly: node.is_workspace_doc,
                created_time: node.created_time,
                modified_time: node.modified_time,
                file_attributes: attributes,
            })
        })
    }

    /// Retrieves file information for an active open handle, including in-flight writes.
    fn file_info_from_handle_state(&self, fh: u64, state: &HandleState) -> Result<FileInfo, VfsError> {
        match state {
            HandleState::Directory { ino } => {
                let node = self
                    .routing_table
                    .get_inode(*ino)
                    .ok_or_else(|| VfsError::NotFound(format!("Inode {ino} not found")))?;
                Ok(FileInfo {
                    ino: *ino,
                    size: 0,
                    allocation_size: 0,
                    is_directory: true,
                    is_readonly: false,
                    created_time: node.created_time,
                    modified_time: node.modified_time,
                    file_attributes: FILE_ATTRIBUTE_DIRECTORY,
                })
            }
            HandleState::ReadShared { ino, .. } | HandleState::ReadVirtual { ino, .. } => {
                let node = self
                    .routing_table
                    .get_inode(*ino)
                    .ok_or_else(|| VfsError::NotFound(format!("Inode {ino} not found")))?;
                let attributes = if node.is_workspace_doc {
                    FILE_ATTRIBUTE_NORMAL | FILE_ATTRIBUTE_READONLY
                } else {
                    FILE_ATTRIBUTE_NORMAL
                };
                Ok(FileInfo {
                    ino: *ino,
                    size: node.size,
                    allocation_size: node.size,
                    is_directory: false,
                    is_readonly: node.is_workspace_doc,
                    created_time: node.created_time,
                    modified_time: node.modified_time,
                    file_attributes: attributes,
                })
            }
            HandleState::WritePending(wp_mutex) => {
                let wp = wp_mutex.try_lock().map_err(|_| VfsError::InternalFault("Write handle busy".to_string()))?;
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let size = if let Some(spool) = &wp.write_spool {
                    spool.flushed_bytes() + spool.current_ram_usage() as u64
                } else {
                    wp.uploaded_bytes.len() as u64
                };
                let alloc = size.max(wp.allocation_size);
                Ok(FileInfo {
                    ino: fh,
                    size,
                    allocation_size: alloc,
                    is_directory: false,
                    is_readonly: false,
                    created_time: now,
                    modified_time: now,
                    file_attributes: FILE_ATTRIBUTE_NORMAL,
                })
            }
        }
    }

    /// Retrieves file information for an active open handle, with instantaneous non-blocking fast path.
    pub fn get_file_info_by_handle(&self, fh: u64) -> Result<FileInfo, VfsError> {
        let handle_state = self
            .open_handles
            .get(&fh)
            .map(|g| g.value().clone())
            .ok_or_else(|| VfsError::NotFound(format!("File handle {fh} not found")))?;

        match &handle_state {
            HandleState::Directory { .. }
            | HandleState::ReadShared { .. }
            | HandleState::ReadVirtual { .. } => {
                self.file_info_from_handle_state(fh, &handle_state)
            }
            HandleState::WritePending(wp_mutex) => {
                if let Ok(wp) = wp_mutex.try_lock() {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let size = if let Some(spool) = &wp.write_spool {
                        spool.flushed_bytes() + spool.current_ram_usage() as u64
                    } else {
                        wp.uploaded_bytes.len() as u64
                    };
                    let alloc = size.max(wp.allocation_size);
                    Ok(FileInfo {
                        ino: fh,
                        size,
                        allocation_size: alloc,
                        is_directory: false,
                        is_readonly: false,
                        created_time: now,
                        modified_time: now,
                        file_attributes: FILE_ATTRIBUTE_NORMAL,
                    })
                } else {
                    self.execute_vfs_async_op(None, || async {
                        let wp = wp_mutex.lock().await;
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        let size = if let Some(spool) = &wp.write_spool {
                            spool.flushed_bytes() + spool.current_ram_usage() as u64
                        } else {
                            wp.uploaded_bytes.len() as u64
                        };
                        let alloc = size.max(wp.allocation_size);
                        Ok(FileInfo {
                            ino: fh,
                            size,
                            allocation_size: alloc,
                            is_directory: false,
                            is_readonly: false,
                            created_time: now,
                            modified_time: now,
                            file_attributes: FILE_ATTRIBUTE_NORMAL,
                        })
                    })
                }
            }
        }
    }

    /// Opens an existing file for reading, flushing any pending write-behind upload on `path`.
    pub fn open(&self, path: &str) -> Result<u64, VfsError> {
        if self.coalescer.stats().pending_uploads > 0 && self.resolve_path(path).is_err() {
            let _ = self.execute_vfs_async_op(Some(path), || async move {
                self.coalescer.wait_path_barrier(path).await;
                Ok(())
            });
        }
        self.execute_vfs_op(Some(path), || {
            let ino = self.resolve_path(path)?;
            let node = self
                .routing_table
                .get_inode(ino)
                .ok_or_else(|| VfsError::NotFound(format!("Inode {ino} not found")))?;

            if node.is_directory {
                let fh = self.allocate_fh();
                self.open_handles.insert(fh, HandleState::Directory { ino });
                return Ok(fh);
            }

            if node.is_workspace_doc
                && let StorageLocation::SingleAccount { google_file_id, .. } = &node.location
            {
                let shortcut = VirtualInode::workspace_url_shortcut_content(
                    google_file_id,
                    node.web_view_link.as_deref(),
                );
                let fh = self.allocate_fh();
                let _ = self.sync_engine.register_open_handle(ino);
                self.open_handles.insert(
                    fh,
                    HandleState::ReadVirtual {
                        ino,
                        bytes: Bytes::from(shortcut),
                    },
                );
                return Ok(fh);
            }

            // Construct ByteSource
            let byte_source: Arc<dyn ByteSource> = if let Some(mock) = self.mock_files.get(path) {
                Arc::new(MockByteSource::new(mock.clone()))
            } else {
                match &node.location {
                    StorageLocation::SingleAccount {
                        account_id,
                        google_file_id,
                    } => {
                        let token = self.account_tokens.get(account_id).map(|t| t.clone()).unwrap_or_default();
                        Arc::new(
                            SingleAccountByteSource::new(
                                self.client.clone(),
                                account_id.clone(),
                                token,
                                google_file_id.clone(),
                                node.size,
                            )
                            .with_session(Arc::clone(&self.session)),
                        )
                    }
                    StorageLocation::StripedManifest {
                        manifest_account_id,
                        manifest_google_file_id,
                        ..
                    } => {
                        let tokens = self.all_token_fallbacks();
                        let chunks = if let Some(cached) = self.manifest_cache.get(&ino) {
                            cached.chunks.clone()
                        } else {
                            let client = self.client.clone();
                            let m_acc = manifest_account_id.clone();
                            let m_fid = manifest_google_file_id.clone();
                            let download_fut = async move {
                                let token = self.resolve_account_token_async(&m_acc).await.ok()?;
                                let resp = client.download_stream(&m_acc, &token, &m_fid, None).await.ok()?;
                                let bytes = resp.bytes().await.ok()?;
                                serde_json::from_slice::<FileManifest>(&bytes).ok()
                            };
                            let manifest_opt = if tokio::runtime::Handle::try_current().is_ok() {
                                tokio::task::block_in_place(|| self.rt_handle.block_on(download_fut))
                            } else {
                                self.rt_handle.block_on(download_fut)
                            };
                            if let Some(manifest) = manifest_opt {
                                let chunks = manifest.chunks.clone();
                                self.manifest_cache.insert(ino, manifest);
                                chunks
                            } else {
                                Vec::new()
                            }
                        };

                        let mut missing_accounts: Vec<String> = chunks
                            .iter()
                            .map(|c| &c.account_id)
                            .filter(|acc| {
                                !tokens.contains_key(acc.as_str())
                                    && self.session.get_account_sync(acc).is_none()
                            })
                            .cloned()
                            .collect();
                        missing_accounts.sort();
                        missing_accounts.dedup();
                        if !missing_accounts.is_empty() {
                            return Err(VfsError::PermissionDenied(format!(
                                "Cannot open striped file '{}': missing or unlinked account(s): {}",
                                node.name,
                                missing_accounts.join(", ")
                            )));
                        }

                        Arc::new(
                            StripedManifestByteSource::new(
                                self.client.clone(),
                                tokens,
                                chunks,
                                node.size,
                            )
                            .with_session(Arc::clone(&self.session)),
                        )
                    }
                    StorageLocation::VirtualWarningNote { content, .. } => {
                        let fh = self.allocate_fh();
                        let _ = self.sync_engine.register_open_handle(ino);
                        self.open_handles.insert(
                            fh,
                            HandleState::ReadVirtual {
                                ino,
                                bytes: Bytes::from(content.clone()),
                            },
                        );
                        debug!(fh, path, ino, "Opened virtual warning note for direct lock-free reading");
                        return Ok(fh);
                    }
                    StorageLocation::VirtualDirectory => {
                        return Err(VfsError::InternalFault("Cannot open directory as file".to_string()));
                    }
                }
            };

            let cached_source = Arc::new(CachedByteSource::new(
                ino,
                node.size,
                byte_source,
                Arc::clone(&self.shared_block_cache),
                Arc::clone(&self.hot_header_cache),
                self.rt_handle.clone(),
            ));

            let fh = self.allocate_fh();
            let _ = self.sync_engine.register_open_handle(ino);

            self.open_handles.insert(
                fh,
                HandleState::ReadShared {
                    ino,
                    source: cached_source,
                },
            );

            debug!(fh, path, ino, "Opened file for lock-free shared cached reading");
            Ok(fh)
        })
    }

    /// Creates a new virtual file in pending write state.
    pub fn create(&self, path: &str) -> Result<u64, VfsError> {
        self.execute_vfs_async_op(Some(path), || async move {
            self.coalescer.wait_path_barrier(path).await;
            let (parent_ino, filename) = self.resolve_path_parent_and_name(path)?;
            let fh = self.allocate_fh();

            let (preferred_account, overwriting_existing) =
                if let Some(existing_ino) = self.routing_table.lookup(parent_ino, &filename) {
                    if let Some(node) = self.routing_table.get_inode(existing_ino) {
                        match &node.location {
                            StorageLocation::SingleAccount {
                                account_id,
                                google_file_id,
                            } => (
                                Some(account_id.clone()),
                                Some((existing_ino, account_id.clone(), google_file_id.clone())),
                            ),
                            StorageLocation::StripedManifest {
                                manifest_account_id,
                                manifest_google_file_id,
                                ..
                            } => (
                                Some(manifest_account_id.clone()),
                                Some((
                                    existing_ino,
                                    manifest_account_id.clone(),
                                    manifest_google_file_id.clone(),
                                )),
                            ),
                            _ => (None, None),
                        }
                    } else {
                        (None, None)
                    }
                } else {
                    let pref = if self.placement_engine.routing_mode()
                        != crate::routing::placement::RoutingMode::MostAvailable
                    {
                        None
                    } else {
                        self.routing_table.get_preferred_account_for_folder(parent_ino)
                    };
                    (pref, None)
                };

            self.open_handles.insert(
                fh,
                HandleState::WritePending(Arc::new(Mutex::new(WritePendingState {
                    path: path.to_string(),
                    parent_ino,
                    filename,
                    allocation_size: 0,
                    write_spool: None,
                    single_guard: None,
                    striped_guard: None,
                    striped_plan: None,
                    striped_uploader: None,
                    uploaded_bytes: Vec::new(),
                    ram_reservations: Vec::new(),
                    modified_time_rfc3339: None,
                    delete_on_close: false,
                    preferred_account,
                    overwriting_existing,
                }))),
            );

            debug!(fh, path, "Created pending write handle");
            Ok(fh)
        })
    }

    /// Single-flight `mkdir` deduplication wrapper around `ensure_remote_folder_chain_impl`.
    /// Prevents concurrent uploads into a newly created folder from racing duplicate `create_folder` calls.
    pub async fn ensure_remote_folder_chain_single_flight(
        routing_table: &InMemoryRoutingTable,
        client: &ProviderClient,
        sync_engine: &DeltaSyncEngine,
        mkdir_inflight: &DashMap<(String, String), Arc<Notify>>,
        target_ino: u64,
        account_id: &str,
        token: &str,
    ) -> Result<Option<String>, VfsError> {
        if target_ino == InMemoryRoutingTable::ROOT_INO {
            return Ok(None);
        }
        if let Some(fid) = routing_table.get_remote_folder_id(target_ino, account_id) {
            return Ok(Some(fid));
        }

        let canonical_path = routing_table
            .get_path_for_inode(target_ino)
            .unwrap_or_else(|| format!("ino:{target_ino}"))
            .to_ascii_lowercase();
        let key = (account_id.to_string(), canonical_path);

        loop {
            if let Some(fid) = routing_table.get_remote_folder_id(target_ino, account_id) {
                return Ok(Some(fid));
            }
            let existing_notify = mkdir_inflight.get(&key).map(|g| Arc::clone(g.value()));
            if let Some(notify) = existing_notify {
                notify.notified().await;
                continue;
            }
            let notify = Arc::new(Notify::new());
            mkdir_inflight.insert(key.clone(), Arc::clone(&notify));
            let res = Self::ensure_remote_folder_chain_impl(
                routing_table,
                client,
                sync_engine,
                target_ino,
                account_id,
                token,
            )
            .await;
            mkdir_inflight.remove(&key);
            notify.notify_waiters();
            return res;
        }
    }

    /// Creates a new directory purely in RAM (<0.001 ms). Remote folders are lazily materialized on upload.
    pub fn create_directory(&self, path: &str) -> Result<u64, VfsError> {
        self.execute_vfs_op(Some(path), || {
            let (parent_ino, dirname) = self.resolve_path_parent_and_name(path)?;
            let ino = self.routing_table.create_virtual_directory(parent_ino, &dirname)?;
            let fh = self.allocate_fh();
            self.open_handles.insert(fh, HandleState::Directory { ino });
            self.notifier.notify_created(path);
            let parent_path = self.routing_table.get_path_for_inode(parent_ino).unwrap_or_else(|| "/".to_string());
            self.notifier.notify_updated(&parent_path);
            self.emit_event(format!("Created folder {path}"));

            debug!(fh, path, ino, "Created in-memory virtual directory handle (lazy cloud materialization)");
            Ok(fh)
        })
    }

    /// Ensures the hidden `.ucloud-fs` manifest directory exists at root for `account_id`.
    async fn ensure_hidden_manifest_folder(&self, account_id: &str, token: &str) -> Option<String> {
        let hidden_ino = self
            .routing_table
            .insert_or_merge_directory(InMemoryRoutingTable::ROOT_INO, ".ucloud-fs", None, None)
            .ok()?;
        self.ensure_remote_folder_chain(hidden_ino, account_id, token)
            .await
            .ok()
            .flatten()
    }

    /// Ensures that virtual directory `target_ino` and all unmaterialized ancestors up to ROOT_INO
    /// are materialized on `account_id` before file upload or cross-parent move.
    /// Returns the remote Google folder ID for `target_ino`, or `None` if `target_ino == ROOT_INO`.
    pub async fn ensure_remote_folder_chain_impl(
        routing_table: &InMemoryRoutingTable,
        client: &ProviderClient,
        sync_engine: &DeltaSyncEngine,
        target_ino: u64,
        account_id: &str,
        token: &str,
    ) -> Result<Option<String>, VfsError> {
        if target_ino == InMemoryRoutingTable::ROOT_INO {
            return Ok(None);
        }

        if let Some(folder_id) = routing_table.get_remote_folder_id(target_ino, account_id) {
            return Ok(Some(folder_id));
        }

        // Walk up from target_ino collecting unmaterialized ancestors
        let mut unmaterialized = Vec::new();
        let mut curr_ino = target_ino;

        while curr_ino != InMemoryRoutingTable::ROOT_INO {
            if routing_table.get_remote_folder_id(curr_ino, account_id).is_some() {
                break;
            }

            let node = routing_table.get_inode(curr_ino).ok_or_else(|| {
                VfsError::NotFound(format!("Directory inode {curr_ino} not found during materialization"))
            })?;

            if !node.is_directory {
                return Err(VfsError::NotFound(format!("Inode {curr_ino} is not a directory")));
            }

            unmaterialized.push((curr_ino, node.name.clone()));
            curr_ino = node.parent_ino;
        }

        unmaterialized.reverse();

        let mut parent_remote = if curr_ino == InMemoryRoutingTable::ROOT_INO {
            None
        } else {
            routing_table.get_remote_folder_id(curr_ino, account_id)
        };

        for (dir_ino, dir_name) in unmaterialized {
            info!(
                account = %account_id,
                dir_ino,
                dir_name = %dir_name,
                parent_remote = ?parent_remote,
                "Lazy folder materialization: creating remote folder on Google Drive"
            );

            let remote_id = client
                .create_folder(
                    account_id,
                    token,
                    &dir_name,
                    parent_remote.as_deref(),
                )
                .await?;

            routing_table.record_remote_folder_id(dir_ino, account_id, &remote_id);
            sync_engine.record_local_upsert(account_id, &remote_id);

            parent_remote = Some(remote_id);
        }

        Ok(parent_remote)
    }

    /// Public convenience helper calling `ensure_remote_folder_chain_impl` with driver dependencies.
    pub async fn ensure_remote_folder_chain(
        &self,
        target_ino: u64,
        account_id: &str,
        token: &str,
    ) -> Result<Option<String>, VfsError> {
        Self::ensure_remote_folder_chain_single_flight(
            &self.routing_table,
            &self.client,
            &self.sync_engine,
            &self.mkdir_inflight,
            target_ino,
            account_id,
            token,
        )
        .await
    }

    /// Transitions an existing read handle into an overwrite (`WritePending`) state
    /// when Windows opens a file with `TRUNCATE_EXISTING` / `CREATE_ALWAYS`.
    pub fn overwrite(&self, fh: u64, allocation_size: u64) -> Result<(), VfsError> {
        let existing_ino = self.execute_vfs_op(None, || {
            let state = self
                .open_handles
                .get(&fh)
                .map(|g| g.value().clone())
                .ok_or_else(|| VfsError::NotFound("Invalid file handle".to_string()))?;

            match state {
                HandleState::WritePending(_) => Ok(None),
                HandleState::ReadShared { ino, .. } | HandleState::ReadVirtual { ino, .. } => {
                    Ok(Some(ino))
                }
                HandleState::Directory { .. } => {
                    Err(VfsError::InternalFault("Cannot overwrite directory handle".to_string()))
                }
            }
        })?;

        if let Some(ino) = existing_ino {
            let node = self
                .routing_table
                .get_inode(ino)
                .ok_or_else(|| VfsError::NotFound(format!("Inode {ino} not found")))?;
            if node.is_workspace_doc {
                return Err(VfsError::PermissionDenied(
                    "Google Workspace shortcut files are read-only".to_string(),
                ));
            }
            let path = self
                .routing_table
                .get_path_for_inode(ino)
                .unwrap_or_else(|| format!("/{}", node.name));
            let (preferred_account, overwriting_existing) = match &node.location {
                StorageLocation::SingleAccount {
                    account_id,
                    google_file_id,
                } => (
                    Some(account_id.clone()),
                    Some((ino, account_id.clone(), google_file_id.clone())),
                ),
                StorageLocation::StripedManifest {
                    manifest_account_id,
                    manifest_google_file_id,
                    ..
                } => (
                    Some(manifest_account_id.clone()),
                    Some((
                        ino,
                        manifest_account_id.clone(),
                        manifest_google_file_id.clone(),
                    )),
                ),
                _ => (None, None),
            };
            self.sync_engine.unregister_open_handle(ino);
            self.open_handles.insert(
                fh,
                HandleState::WritePending(Arc::new(Mutex::new(WritePendingState {
                    path,
                    parent_ino: node.parent_ino,
                    filename: node.name,
                    allocation_size: 0,
                    write_spool: None,
                    single_guard: None,
                    striped_guard: None,
                    striped_plan: None,
                    striped_uploader: None,
                    uploaded_bytes: Vec::new(),
                    ram_reservations: Vec::new(),
                    modified_time_rfc3339: None,
                    delete_on_close: false,
                    preferred_account,
                    overwriting_existing,
                }))),
            );
        }

        if allocation_size > 0 {
            self.set_file_size(fh, allocation_size)?;
        }
        Ok(())
    }

    async fn promote_write_pending(
        &self,
        fh: u64,
        wp: &mut WritePendingState,
        declared_size: u64,
    ) -> Result<(), VfsError> {
        if wp.write_spool.is_some()
            || wp.striped_plan.is_some()
            || wp.striped_uploader.is_some()
        {
            return Ok(());
        }
        let decision = self
            .placement_engine
            .resolve_placement_with_affinity(
                declared_size.max(1),
                &wp.filename,
                &*self.prompter,
                wp.preferred_account.as_deref(),
            )
            .await?;

        match decision {
            PlacementDecision::SingleAccount(guard) => {
                let account_id = guard.account_id.clone();
                let token = self.resolve_account_token_async(&account_id).await?;
                let parent_remote = self
                    .ensure_remote_folder_chain(wp.parent_ino, &account_id, &token)
                    .await?;
                let metadata = GoogleFileInput {
                    name: wp.filename.clone(),
                    mime_type: Some("application/octet-stream".to_string()),
                    parents: parent_remote.map(|pid| vec![pid]),
                    app_properties: None,
                };

                let session_uri = self
                    .client
                    .initiate_resumable_upload(&account_id, &token, &metadata)
                    .await?;

                let mut spool = EphemeralWriteHandle::new(
                    fh,
                    self.client.clone(),
                    account_id,
                    session_uri,
                    &self.valve,
                )?;
                spool.set_declared_size(declared_size);

                if !wp.uploaded_bytes.is_empty() {
                    let buffered = std::mem::take(&mut wp.uploaded_bytes);
                    wp.ram_reservations.clear();
                    spool.write(0, &buffered).await?;
                }

                wp.write_spool = Some(spool);
                wp.single_guard = Some(guard);
            }
            PlacementDecision::StripedManifest(guard) => {
                wp.striped_plan = Some(guard.plan.clone());
                let mut uploader = StreamingStripedUpload::new(wp.parent_ino, guard, &self.valve)?;
                if !wp.uploaded_bytes.is_empty() {
                    let buffered = std::mem::take(&mut wp.uploaded_bytes);
                    wp.ram_reservations.clear();
                    uploader
                        .write(0, &buffered, &self.client, |acc| async move {
                            self.resolve_account_token_async(&acc).await
                        })
                        .await?;
                }
                wp.striped_uploader = Some(uploader);
            }
        }
        Ok(())
    }

    /// Sets the file size / allocation size. Defers cloud initiation for small files (`<= 4 MB`).
    pub fn set_file_size(&self, fh: u64, size: u64) -> Result<(), VfsError> {
        self.execute_vfs_async_op(None, || async move {
            let handle_state = self
                .open_handles
                .get(&fh)
                .map(|g| g.value().clone())
                .ok_or_else(|| VfsError::NotFound("Invalid file handle".to_string()))?;

            if let HandleState::WritePending(wp_mutex) = handle_state {
                let mut wp = wp_mutex.lock().await;
                wp.allocation_size = size;

                if size > SINGLE_SHOT_RAM_CAP_BYTES as u64 {
                    self.promote_write_pending(fh, &mut wp, size).await?;
                }
            }

            Ok(())
        })
    }

    /// Reads binary content from an open file handle directly and lock-free without Mutex contention.
    pub fn read(&self, fh: u64, offset: u64, buffer: &mut [u8]) -> Result<usize, VfsError> {
        self.execute_vfs_async_op(None, || async move {
            let handle_state = self
                .open_handles
                .get(&fh)
                .map(|g| g.value().clone())
                .ok_or_else(|| VfsError::NotFound("Invalid file handle".to_string()))?;

            match handle_state {
                HandleState::ReadShared { ino, source } => {
                    let bytes = source.fetch_range(offset, buffer.len()).await?;
                    let len = bytes.len().min(buffer.len());
                    buffer[..len].copy_from_slice(&bytes[..len]);
                    if should_emit_read_access(offset, len, source.file_size)
                        && let Some(path) = self.routing_table.get_path_for_inode(ino)
                    {
                        self.emit_access_event(ino, &path);
                    }
                    Ok(len)
                }
                HandleState::ReadVirtual { ino: _, bytes } => {
                    let off = offset as usize;
                    if off >= bytes.len() {
                        return Ok(0);
                    }
                    let avail = &bytes[off..];
                    let len = avail.len().min(buffer.len());
                    buffer[..len].copy_from_slice(&avail[..len]);
                    Ok(len)
                }
                HandleState::WritePending(_) => {
                    Err(VfsError::InternalFault("Handle not open for reading".to_string()))
                }
                HandleState::Directory { .. } => {
                    Err(VfsError::InternalFault("Cannot read directory handle".to_string()))
                }
            }
        })
    }

    /// Writes binary content to an open file handle.
    pub fn write(&self, fh: u64, offset: u64, buffer: &[u8]) -> Result<usize, VfsError> {
        self.write_at_eof_or_offset(fh, offset, false, buffer)
    }

    /// Writes binary content to an open file handle, optionally appending to current EOF.
    pub fn write_at_eof_or_offset(
        &self,
        fh: u64,
        offset: u64,
        write_to_end: bool,
        buffer: &[u8],
    ) -> Result<usize, VfsError> {
        self.execute_vfs_async_op(None, || async move {
            let handle_state = self
                .open_handles
                .get(&fh)
                .map(|g| g.value().clone())
                .ok_or_else(|| VfsError::NotFound("Invalid file handle".to_string()))?;

            if let HandleState::WritePending(wp_mutex) = handle_state {
                let mut wp = wp_mutex.lock().await;
                let effective_offset = if write_to_end {
                    if let Some(spool) = &wp.write_spool {
                        spool.flushed_bytes() + spool.current_ram_usage() as u64
                    } else if let Some(uploader) = &wp.striped_uploader {
                        uploader.current_written_bytes()
                    } else {
                        wp.uploaded_bytes.len() as u64
                    }
                } else {
                    offset
                };

                if let Some(spool) = &mut wp.write_spool {
                    spool.write(effective_offset, buffer).await
                } else if let Some(mut uploader) = wp.striped_uploader.take() {
                    let res = uploader
                        .write(effective_offset, buffer, &self.client, |acc| async move {
                            self.resolve_account_token_async(&acc).await
                        })
                        .await;
                    if res.is_ok() {
                        wp.striped_uploader = Some(uploader);
                    }
                    res
                } else {
                    let rel_offset = effective_offset as usize;
                    let new_len = (rel_offset + buffer.len()).max(wp.uploaded_bytes.len());
                    let delta = new_len.saturating_sub(wp.uploaded_bytes.len());
                    let can_buffer_in_ram = new_len <= SINGLE_SHOT_RAM_CAP_BYTES
                        && (delta == 0
                            || match self.valve.try_acquire(delta) {
                                Some(res) => {
                                    wp.ram_reservations.push(res);
                                    true
                                }
                                None => false,
                            });

                    if can_buffer_in_ram {
                        if rel_offset > wp.uploaded_bytes.len() {
                            wp.uploaded_bytes.resize(rel_offset, 0);
                            wp.uploaded_bytes.extend_from_slice(buffer);
                        } else if rel_offset + buffer.len() <= wp.uploaded_bytes.len() {
                            wp.uploaded_bytes[rel_offset..rel_offset + buffer.len()]
                                .copy_from_slice(buffer);
                        } else {
                            let overwrite_len = wp.uploaded_bytes.len() - rel_offset;
                            wp.uploaded_bytes[rel_offset..]
                                .copy_from_slice(&buffer[..overwrite_len]);
                            wp.uploaded_bytes.extend_from_slice(&buffer[overwrite_len..]);
                        }
                        Ok(buffer.len())
                    } else {
                        self.promote_write_pending(fh, &mut wp, new_len as u64).await?;
                        if let Some(spool) = &mut wp.write_spool {
                            spool.write(effective_offset, buffer).await
                        } else if let Some(mut uploader) = wp.striped_uploader.take() {
                            let res = uploader
                                .write(effective_offset, buffer, &self.client, |acc| async move {
                                    self.resolve_account_token_async(&acc).await
                                })
                                .await;
                            if res.is_ok() {
                                wp.striped_uploader = Some(uploader);
                            }
                            res
                        } else {
                            Err(VfsError::InternalFault(
                                "Failed to promote write handle".to_string(),
                            ))
                        }
                    }
                }
            } else {
                Err(VfsError::InternalFault("Handle not open for writing".to_string()))
            }
        })
    }

    /// Reads directory contents directly from in-memory routing table in <0.01 ms with ZERO network calls.
    pub fn read_directory(&self, path: &str) -> Result<Vec<DirEntry>, VfsError> {
        self.execute_vfs_op(Some(path), || {
            let ino = self.resolve_path(path)?;
            let children = self.routing_table.readdir_entries(ino)?;

            let entries = children
                .into_iter()
                .filter(|(_, name, is_directory, _)| {
                    !(ino == InMemoryRoutingTable::ROOT_INO && *is_directory && name == ".ucloud-fs")
                })
                .map(|(ino, name, is_directory, size)| DirEntry {
                    ino,
                    name,
                    is_directory,
                    size,
                })
                .collect();

            Ok(entries)
        })
    }

    /// Renames a virtual file or directory, awaiting Google Drive synchronization and rolling back on failure.
    pub fn rename(&self, old_path: &str, new_path: &str) -> Result<(), VfsError> {
        self.rename_with_replace(old_path, new_path, false)
    }

    /// Renames or moves a virtual file or directory, optionally replacing an existing target.
    pub fn rename_with_replace(
        &self,
        old_path: &str,
        new_path: &str,
        replace_if_exists: bool,
    ) -> Result<(), VfsError> {
        self.execute_vfs_async_op(Some(old_path), || async move {
            sandbox::validate_path(new_path)?;
            self.coalescer.wait_path_barrier(old_path).await;
            self.coalescer.wait_path_barrier(new_path).await;

            let (old_parent, old_name) = self.resolve_path_parent_and_name(old_path)?;
            let (new_parent, new_name) = self.resolve_path_parent_and_name(new_path)?;

            let target_ino = self
                .routing_table
                .lookup(old_parent, &old_name)
                .ok_or_else(|| VfsError::NotFound(format!("File or directory '{old_name}' not found for rename")))?;

            let node = self
                .routing_table
                .get_inode(target_ino)
                .ok_or_else(|| VfsError::NotFound(format!("Inode {target_ino} not found for rename")))?;

            let mut detached_target: Option<DetachedOverwrite> = None;
            if let Some(existing_dest_ino) = self.routing_table.lookup(new_parent, &new_name)
                && existing_dest_ino != target_ino
            {
                if !replace_if_exists {
                    return Err(VfsError::InternalFault("Target already exists".to_string()));
                }
                if let Some(dest_node) = self.routing_table.get_inode(existing_dest_ino) {
                    if dest_node.is_directory {
                        return Err(VfsError::PermissionDenied(
                            "Cannot replace a directory via rename".to_string(),
                        ));
                    }
                    let over = match &dest_node.location {
                        StorageLocation::SingleAccount {
                            account_id,
                            google_file_id,
                        } => Some((existing_dest_ino, account_id.clone(), google_file_id.clone())),
                        StorageLocation::StripedManifest {
                            manifest_account_id,
                            manifest_google_file_id,
                            ..
                        } => Some((
                            existing_dest_ino,
                            manifest_account_id.clone(),
                            manifest_google_file_id.clone(),
                        )),
                        _ => None,
                    };
                    detached_target = self.detach_overwritten_file(new_parent, &new_name, over);
                }
            }

            let is_cross_parent = new_parent != old_parent;

            let mut cloud_renames = Vec::new();
            match &node.location {
                StorageLocation::SingleAccount { account_id, google_file_id } => {
                    self.sync_engine.record_local_upsert(account_id, google_file_id);
                    cloud_renames.push((account_id.clone(), google_file_id.clone()));
                }
                StorageLocation::StripedManifest { manifest_account_id, manifest_google_file_id, .. } => {
                    self.sync_engine.record_local_upsert(manifest_account_id, manifest_google_file_id);
                    cloud_renames.push((manifest_account_id.clone(), manifest_google_file_id.clone()));
                }
                StorageLocation::VirtualDirectory => {
                    for (acc_id, folder_id) in self.routing_table.get_all_remote_folder_ids(target_ino) {
                        self.sync_engine.record_local_upsert(&acc_id, &folder_id);
                        cloud_renames.push((acc_id, folder_id));
                    }
                }
                StorageLocation::VirtualWarningNote { .. } => {}
            }

            for (account_id, file_id) in &cloud_renames {
                let token = match self.resolve_account_token_async(account_id).await {
                    Ok(t) => t,
                    Err(e) => {
                        self.finish_overwrite(detached_target, new_parent, false);
                        return Err(e);
                    }
                };

                let (remove_parent, add_parent) = if is_cross_parent {
                    let add_p = if new_parent == InMemoryRoutingTable::ROOT_INO {
                        Some("root".to_string())
                    } else {
                        match Self::ensure_remote_folder_chain_impl(
                            &self.routing_table,
                            &self.client,
                            &self.sync_engine,
                            new_parent,
                            account_id,
                            &token,
                        )
                        .await
                        {
                            Ok(Some(id)) => Some(id),
                            Ok(None) => Some("root".to_string()),
                            Err(e) => {
                                self.finish_overwrite(detached_target, new_parent, false);
                                return Err(e);
                            }
                        }
                    };

                    let rem_p = if old_parent == InMemoryRoutingTable::ROOT_INO {
                        Some("root".to_string())
                    } else {
                        self.routing_table
                            .get_remote_folder_id(old_parent, account_id)
                            .or_else(|| Some("root".to_string()))
                    };

                    (rem_p, add_p)
                } else {
                    (None, None)
                };

                if let Err(e) = self
                    .client
                    .rename_file(
                        account_id,
                        &token,
                        file_id,
                        &new_name,
                        remove_parent.as_deref(),
                        add_parent.as_deref(),
                    )
                    .await
                {
                    warn!(account = %account_id, file_id = %file_id, new_name = %new_name, error = %e, "Google Drive rejected rename; rolling back local VFS");
                    self.finish_overwrite(detached_target, new_parent, false);
                    return Err(e);
                }
            }

            if let Err(e) = self.routing_table.rename(old_parent, &old_name, new_parent, &new_name) {
                self.finish_overwrite(detached_target, new_parent, false);
                return Err(e);
            }
            self.finish_overwrite(detached_target, new_parent, true);

            self.notifier.notify_deleted(old_path);
            self.notifier.notify_created(new_path);
            let old_parent_path = self.routing_table.get_path_for_inode(old_parent).unwrap_or_else(|| "/".to_string());
            self.notifier.notify_updated(&old_parent_path);
            if new_parent != old_parent {
                let new_parent_path = self.routing_table.get_path_for_inode(new_parent).unwrap_or_else(|| "/".to_string());
                self.notifier.notify_updated(&new_parent_path);
            }

            self.emit_event(format!("Renamed {old_path} -> {new_path}"));
            info!(old_path, new_path, "Renamed filesystem entry and synchronized with Google Drive");
            Ok(())
        })
    }

    /// Collects remote `(account_id, google_file_id, size_bytes)` deletions for a striped file,
    /// using cached manifest or downloading it before deletion.
    async fn collect_striped_cloud_deletions(
        &self,
        ino: u64,
        manifest_account_id: &str,
        manifest_google_file_id: &str,
    ) -> Vec<(String, String, u64)> {
        let mut deletions = Vec::new();
        let manifest_opt = if let Some((_, cached)) = self.manifest_cache.remove(&ino) {
            Some(cached)
        } else if let Ok(token) = self.resolve_account_token_async(manifest_account_id).await
            && let Ok(resp) = self
                .client
                .download_stream(manifest_account_id, &token, manifest_google_file_id, None)
                .await
            && let Ok(bytes) = resp.bytes().await
        {
            serde_json::from_slice::<FileManifest>(&bytes).ok()
        } else {
            None
        };

        if let Some(manifest) = manifest_opt {
            for chunk in manifest.chunks {
                self.sync_engine
                    .record_local_mutation(&chunk.account_id, &chunk.google_file_id);
                deletions.push((chunk.account_id, chunk.google_file_id, chunk.byte_len));
            }
        }
        deletions
    }

    /// Deletes a file or directory, propagating the deletion to Google Drive (including all striped chunks).
    pub fn delete(&self, path: &str) -> Result<(), VfsError> {
        self.execute_vfs_op(Some(path), || {
            let (parent_ino, filename) = self.resolve_path_parent_and_name(path)?;
            let ino = self.routing_table.lookup(parent_ino, &filename).ok_or_else(|| {
                VfsError::NotFound(format!("File or directory '{path}' not found for deletion"))
            })?;

            let node = self.routing_table.get_inode(ino).ok_or_else(|| {
                VfsError::NotFound(format!("Inode {ino} not found for deletion"))
            })?;

            if node.is_directory && !node.children.is_empty() {
                return Err(VfsError::InternalFault(
                    "Directory not empty".to_string(),
                ));
            }
            let is_dir = node.is_directory;

            let mut cloud_deletions: Vec<(String, String)> = Vec::new();
            let mut striped_manifest_ref: Option<(String, String)> = None;
            let mut striped_warning_name: Option<String> = None;
            match &node.location {
                StorageLocation::SingleAccount { account_id, google_file_id } => {
                    self.sync_engine.record_local_mutation(account_id, google_file_id);
                    cloud_deletions.push((account_id.clone(), google_file_id.clone()));
                    self.placement_engine.release_used_bytes(account_id, node.size);
                }
                StorageLocation::StripedManifest {
                    manifest_account_id,
                    manifest_google_file_id,
                    ..
                } => {
                    self.sync_engine.record_local_mutation(manifest_account_id, manifest_google_file_id);
                    cloud_deletions.push((manifest_account_id.clone(), manifest_google_file_id.clone()));
                    striped_manifest_ref = Some((manifest_account_id.clone(), manifest_google_file_id.clone()));
                    striped_warning_name = Some(format!("{}.CANNOT_ACCESS_WITHOUT_DOWNLOADING.txt", node.name));
                }
                StorageLocation::VirtualDirectory => {
                    for (acc_id, folder_id) in self.routing_table.get_all_remote_folder_ids(ino) {
                        self.sync_engine.record_local_mutation(&acc_id, &folder_id);
                        cloud_deletions.push((acc_id, folder_id));
                    }
                }
                StorageLocation::VirtualWarningNote { .. } => {}
            }

            self.shared_block_cache.invalidate_inode(ino);
            self.hot_header_cache.remove(&ino);

            if let Some((m_acc, m_fid)) = striped_manifest_ref {
                let extra_chunks = if tokio::runtime::Handle::try_current().is_ok() {
                    tokio::task::block_in_place(|| {
                        self.rt_handle
                            .block_on(self.collect_striped_cloud_deletions(ino, &m_acc, &m_fid))
                    })
                } else {
                    self.rt_handle
                        .block_on(self.collect_striped_cloud_deletions(ino, &m_acc, &m_fid))
                };
                for (acc_id, fid, bytes) in extra_chunks {
                    self.placement_engine.release_used_bytes(&acc_id, bytes);
                    cloud_deletions.push((acc_id, fid));
                }
            }

            let _ = self.routing_table.remove(parent_ino, &filename)?;
            self.notifier.notify_deleted(path);
            if let Some(warn_name) = striped_warning_name
                && self.routing_table.remove(parent_ino, &warn_name).is_ok()
            {
                let warn_path = crate::routing::sync::format_notify_path(
                    &self.routing_table,
                    parent_ino,
                    &warn_name,
                );
                self.notifier.notify_deleted(&warn_path);
            }
            let parent_path = self.routing_table.get_path_for_inode(parent_ino).unwrap_or_else(|| "/".to_string());
            self.notifier.notify_updated(&parent_path);

            if !cloud_deletions.is_empty() {
                for (account_id, file_id) in cloud_deletions {
                    let _ = self.coalescer.enqueue_delete(PendingDelete {
                        account_id,
                        remote_id: file_id,
                        virtual_path: path.to_string(),
                        is_dir,
                        size_bytes: node.size,
                        parent_ino,
                        name: filename.clone(),
                        location: node.location.clone(),
                        modified_time: node.modified_time,
                        created_time: node.created_time,
                        is_striped_chunk: false,
                    });
                }
            }

            self.emit_event(format!(
                "{} {path}",
                if is_dir { "Removed folder" } else { "Deleted" }
            ));
            info!(path, "Deleted filesystem entry and dispatched cloud deletions");
            Ok(())
        })
    }

    /// Detaches the file being overwritten (if any) from the routing table without touching Drive.
    fn detach_overwritten_file(
        &self,
        parent_ino: u64,
        filename: &str,
        overwriting: Option<(u64, String, String)>,
    ) -> Option<DetachedOverwrite> {
        let (_old_ino, account_id, google_file_id) = overwriting?;
        let node = self.routing_table.remove(parent_ino, filename).ok();
        Some(DetachedOverwrite { node, account_id, google_file_id })
    }

    /// Completes an overwrite. On success the old cloud copy is deleted (including striped chunks)
    /// and its quota released; on failure the old routing entry is restored so the original file stays intact.
    fn finish_overwrite(&self, detached: Option<DetachedOverwrite>, parent_ino: u64, committed: bool) {
        let Some(old) = detached else { return };
        if !committed {
            if let Some(node) = old.node {
                let restored = self.routing_table.insert_file(NewFileParams {
                    parent_ino,
                    name: &node.name,
                    size: node.size,
                    mime_type: &node.mime_type,
                    modified_time: node.modified_time,
                    created_time: node.created_time,
                    location: node.location.clone(),
                    web_view_link: node.web_view_link.clone(),
                });
                if let Err(e) = restored {
                    warn!(name = %node.name, error = %e, "Failed to restore original file after aborted overwrite");
                }
            }
            return;
        }
        let mut deletions = vec![(old.account_id.clone(), old.google_file_id.clone())];
        if let Some(node) = &old.node {
            self.shared_block_cache.invalidate_inode(node.ino);
            self.hot_header_cache.remove(&node.ino);
            match &node.location {
                StorageLocation::SingleAccount { .. } => {
                    self.placement_engine.release_used_bytes(&old.account_id, node.size);
                }
                StorageLocation::StripedManifest {
                    manifest_account_id,
                    manifest_google_file_id,
                    ..
                } => {
                    let warn_name = format!("{}.CANNOT_ACCESS_WITHOUT_DOWNLOADING.txt", node.name);
                    let _ = self.routing_table.remove(parent_ino, &warn_name);
                    let m_acc = manifest_account_id.clone();
                    let m_fid = manifest_google_file_id.clone();
                    let extra_chunks = if tokio::runtime::Handle::try_current().is_ok() {
                        tokio::task::block_in_place(|| {
                            self.rt_handle
                                .block_on(self.collect_striped_cloud_deletions(node.ino, &m_acc, &m_fid))
                        })
                    } else {
                        self.rt_handle
                            .block_on(self.collect_striped_cloud_deletions(node.ino, &m_acc, &m_fid))
                    };
                    for (acc_id, fid, bytes) in extra_chunks {
                        self.placement_engine.release_used_bytes(&acc_id, bytes);
                        deletions.push((acc_id, fid));
                    }
                }
                _ => {}
            }
        }
        self.sync_engine.record_local_mutation(&old.account_id, &old.google_file_id);
        let client = self.client.clone();
        let session = Arc::clone(&self.session);
        let tokens = self.all_token_fallbacks();
        self.rt_handle.spawn(async move {
            for (acc_id, fid) in deletions {
                let token = if let Some(mgr) = session.get_account_sync(&acc_id) {
                    mgr.get_valid_access_token().await.unwrap_or_default()
                } else {
                    tokens.get(&acc_id).cloned().unwrap_or_default()
                };
                if let Err(e) = client.delete_file(&acc_id, &token, &fid).await {
                    warn!(
                        account = %acc_id,
                        file_id = %fid,
                        error = %e,
                        "Failed to delete overwritten file on Google Drive; it may leak quota until the next sync"
                    );
                }
            }
        });
    }

    /// Finalizes open write streams on close, committing files to routing table and zeroizing RAM.
    pub fn cleanup(&self, fh: u64) -> Result<(), VfsError> {
        self.execute_vfs_async_op(None, || async move {
            let handle_state = match self.open_handles.get(&fh) {
                Some(g) => g.value().clone(),
                None => return Ok(()),
            };

            if let HandleState::WritePending(wp_mutex) = handle_state {
                let mut wp = wp_mutex.lock().await;
                if wp.delete_on_close {
                    wp.ram_reservations.clear();
                    wp.uploaded_bytes.clear();
                    debug!(fh, path = %wp.path, "Cancelled write handle with delete_on_close (0 API calls)");
                    return Ok(());
                }

                // Deferred single-shot fast path: enqueue small files (<= 4 MB) into the
                // write-behind MutationCoalescer and return immediately to Explorer.
                if wp.write_spool.is_none()
                    && wp.striped_guard.is_none()
                    && wp.striped_uploader.is_none()
                {
                    let bytes = std::mem::take(&mut wp.uploaded_bytes);
                    let reservations = std::mem::take(&mut wp.ram_reservations);
                    self.coalescer.enqueue_upload(PendingUpload {
                        parent_ino: wp.parent_ino,
                        filename: wp.filename.clone(),
                        virtual_path: wp.path.clone(),
                        data: Bytes::from(bytes),
                        modified_time_rfc3339: wp.modified_time_rfc3339.clone(),
                        preferred_account: wp.preferred_account.clone(),
                        overwriting_existing: wp.overwriting_existing.take(),
                        ram_reservations: reservations,
                    })?;
                    return Ok(());
                }

                if let Some(mut spool) = wp.write_spool.take() {
                    let account_id = spool.account_id().to_string();
                    let commit_res = spool.commit().await?;

                    if let Some(mut guard) = wp.single_guard.take() {
                        guard.commit();
                    }

                    // The new bytes are safely on Drive. Detach the file being overwritten (if any) so
                    // insert_file does not see a false name collision. It is restored if registering the
                    // replacement fails, and its cloud copy is only deleted once the replacement is routed.
                    let overwriting = wp.overwriting_existing.take();
                    let is_overwrite = overwriting.is_some();
                    let detached =
                        self.detach_overwritten_file(wp.parent_ino, &wp.filename, overwriting);

                    let location = StorageLocation::SingleAccount {
                        account_id: account_id.clone(),
                        google_file_id: commit_res.file_id.clone(),
                    };

                    let now_secs = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);

                    if let Err(e) = self.routing_table.insert_file(NewFileParams {
                        parent_ino: wp.parent_ino,
                        name: &wp.filename,
                        size: commit_res.total_bytes,
                        mime_type: "application/octet-stream",
                        modified_time: now_secs,
                        created_time: now_secs,
                        location,
                        web_view_link: None,
                    }) {
                        self.finish_overwrite(detached, wp.parent_ino, false);
                        return Err(e);
                    }

                    self.finish_overwrite(detached, wp.parent_ino, true);
                    self.sync_engine.record_local_upsert(&account_id, &commit_res.file_id);
                    self.notifier.notify_created(&wp.path);
                    self.emit_event(format!(
                        "{} {}",
                        if is_overwrite { "Overwrote" } else { "Uploaded" },
                        wp.path
                    ));
                    info!(path = %wp.path, total_bytes = commit_res.total_bytes, "Committed single file upload to VFS");
                } else if let Some(uploader) = wp.striped_uploader.take() {
                    let overwriting = wp.overwriting_existing.take();
                    let is_overwrite = overwriting.is_some();
                    let detached =
                        self.detach_overwritten_file(wp.parent_ino, &wp.filename, overwriting);

                    let manifest_acc = uploader.plan().manifest_account_id.clone();
                    let manifest_parent_remote = if let Ok(tok) = self.resolve_account_token_async(&manifest_acc).await {
                        self.ensure_hidden_manifest_folder(&manifest_acc, &tok).await
                    } else {
                        None
                    };

                    let (unified_ino, manifest) = match uploader
                        .commit(
                            manifest_parent_remote,
                            &self.client,
                            &self.routing_table,
                            |acc| async move { self.resolve_account_token_async(&acc).await },
                        )
                        .await
                    {
                        Ok(res) => res,
                        Err(e) => {
                            self.finish_overwrite(detached, wp.parent_ino, false);
                            return Err(e);
                        }
                    };

                    self.manifest_cache.insert(unified_ino, manifest);
                    self.finish_overwrite(detached, wp.parent_ino, true);

                    if let Some(node) = self.routing_table.get_inode(unified_ino)
                        && let StorageLocation::StripedManifest {
                            manifest_account_id,
                            manifest_google_file_id,
                            ..
                        } = &node.location
                    {
                        self.sync_engine
                            .record_local_upsert(manifest_account_id, manifest_google_file_id);
                    }

                    self.notifier.notify_created(&wp.path);
                    self.emit_event(format!(
                        "{} {} (striped)",
                        if is_overwrite { "Overwrote" } else { "Uploaded" },
                        wp.path
                    ));
                    info!(path = %wp.path, unified_ino, "Committed streaming multi-account striped upload to VFS");
                } else if let Some(guard) = wp.striped_guard.take() {
                    // Detach (not delete) the file being overwritten: the striped upload below can fail,
                    // in which case the original must survive both in the routing table and on Drive.
                    let overwriting = wp.overwriting_existing.take();
                    let is_overwrite = overwriting.is_some();
                    let detached =
                        self.detach_overwritten_file(wp.parent_ino, &wp.filename, overwriting);

                    let mut account_tokens = self.all_token_fallbacks();
                    for chunk in &guard.plan.chunks {
                        if !account_tokens.contains_key(&chunk.account_id)
                            && let Ok(tok) = self.resolve_account_token_async(&chunk.account_id).await
                        {
                            account_tokens.insert(chunk.account_id.clone(), tok);
                        }
                    }
                    if !account_tokens.contains_key(&guard.plan.manifest_account_id)
                        && let Ok(tok) = self
                            .resolve_account_token_async(&guard.plan.manifest_account_id)
                            .await
                    {
                        account_tokens.insert(guard.plan.manifest_account_id.clone(), tok);
                    }

                    let manifest_parent_remote = if let Some(tok) = account_tokens.get(&guard.plan.manifest_account_id) {
                        self.ensure_hidden_manifest_folder(&guard.plan.manifest_account_id, tok).await
                    } else {
                        None
                    };

                    let chunker = OversizedFileChunker::new(
                        self.client.clone(),
                        Arc::clone(&self.routing_table),
                    );

                    let unified_ino = match chunker
                        .upload_striped_file_with_parent(
                            wp.parent_ino,
                            manifest_parent_remote,
                            guard,
                            &wp.uploaded_bytes,
                            &account_tokens,
                        )
                        .await
                    {
                        Ok(ino) => ino,
                        Err(e) => {
                            self.finish_overwrite(detached, wp.parent_ino, false);
                            return Err(e);
                        }
                    };

                    self.finish_overwrite(detached, wp.parent_ino, true);

                    if let Some(node) = self.routing_table.get_inode(unified_ino)
                        && let StorageLocation::StripedManifest {
                            manifest_account_id,
                            manifest_google_file_id,
                            ..
                        } = &node.location
                    {
                        self.sync_engine
                            .record_local_upsert(manifest_account_id, manifest_google_file_id);
                    }

                    self.notifier.notify_created(&wp.path);
                    self.emit_event(format!(
                        "{} {} (striped)",
                        if is_overwrite { "Overwrote" } else { "Uploaded" },
                        wp.path
                    ));
                    info!(path = %wp.path, unified_ino, "Committed multi-account striped upload to VFS");
                }
            }

            Ok(())
        })
    }

    /// Closes an open file handle and releases all associated memory.
    pub fn close(&self, fh: u64) -> Result<(), VfsError> {
        self.execute_vfs_op(None, || {
            if let Some((_, handle_state)) = self.open_handles.remove(&fh) {
                if let HandleState::ReadShared { ino, .. } | HandleState::ReadVirtual { ino, .. } = handle_state {
                    self.sync_engine.unregister_open_handle(ino);
                }
                debug!(fh, "Closed and unregistered file handle");
            }
            Ok(())
        })
    }

    /// Cleanly unmounts the filesystem.
    pub fn unmount(&self) -> Result<(), VfsError> {
        info!("Unmounting ucloud-fs VFS driver");
        self.is_mounted.store(false, Ordering::SeqCst);
        self.purge_all_caches();
        self.session.lock_and_purge_all_caches();
        Ok(())
    }

    /// Returns whether the driver is actively mounted.
    #[must_use]
    pub fn is_mounted(&self) -> bool {
        self.is_mounted.load(Ordering::SeqCst)
    }

    /// Number of active open file handles.
    #[must_use]
    pub fn active_handles_count(&self) -> usize {
        self.open_handles.len()
    }

    /// Debug helper to inspect open handles.
    #[must_use]
    pub fn open_handles_debug(&self) -> Vec<(u64, String)> {
        self.open_handles
            .iter()
            .map(|entry| {
                let state_str = match entry.value() {
                    HandleState::ReadShared { ino, .. } => format!("ReadShared(ino: {ino})"),
                    HandleState::ReadVirtual { ino, .. } => format!("ReadVirtual(ino: {ino})"),
                    HandleState::WritePending(_) => "WritePending".to_string(),
                    HandleState::Directory { ino } => format!("Directory(ino: {ino})"),
                };
                (*entry.key(), state_str)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::client::GoogleDriveClient;
    use crate::network::limiter::MultiTierLimiter;
    use crate::vfs::notify::MockShellNotifier;
    use crate::vfs::prompt::AutoAcceptPrompter;

    #[test]
    fn test_cached_ram_bytes_and_event_sink() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let limiter = Arc::new(MultiTierLimiter::new());
        let client = ProviderClient::GoogleDrive(Arc::new(GoogleDriveClient::new(limiter).unwrap()));
        let routing_table = Arc::new(InMemoryRoutingTable::new());
        let placement_engine = Arc::new(PlacementEngine::new());
        let session = Arc::new(SessionController::new());
        let notifier: Arc<dyn ShellNotifier> = Arc::new(MockShellNotifier::new());
        let sync_engine = Arc::new(DeltaSyncEngine::new(
            client.clone(),
            Arc::clone(&routing_table),
            Arc::clone(&placement_engine),
            Arc::clone(&session),
            Arc::clone(&notifier),
        ));
        let valve = Arc::new(MemoryBackpressureValve::new());
        let driver = UcloudFsDriver::new(DriverDependencies {
            routing_table,
            placement_engine,
            session,
            client,
            sync_engine,
            notifier,
            prompter: Arc::new(AutoAcceptPrompter),
            valve: Arc::clone(&valve),
            rt_handle: rt.handle().clone(),
            volume_label: None,
        });

        let events = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let events_ref = Arc::clone(&events);
        driver.set_event_sink(Arc::new(move |msg| {
            events_ref.lock().unwrap().push(msg);
        }));
        driver.create_directory("/docs").unwrap();
        assert_eq!(events.lock().unwrap().as_slice(), &["Created folder /docs"]);

        driver.shared_block_cache.insert(1, 0, Bytes::from(vec![7u8; 4096]));
        let res = valve.try_acquire(1024).unwrap();
        assert_eq!(driver.cached_ram_bytes(), 4096 + 1024);
        drop(res);
        assert_eq!(driver.cached_ram_bytes(), 4096);
    }

    #[test]
    fn test_should_emit_read_access_threshold() {
        // Empty reads or 0-byte files never emit
        assert!(!should_emit_read_access(0, 0, 100_000));
        assert!(!should_emit_read_access(0, 0, 0));

        // Large file (> 64 KiB): header/thumbnail probe <= 64 KiB stays silent
        assert!(!should_emit_read_access(0, 4096, 1_000_000));
        assert!(!should_emit_read_access(0, 65_536, 1_000_000));
        // Reading past 64 KiB emits
        assert!(should_emit_read_access(65_536, 4096, 1_000_000));
        assert!(should_emit_read_access(0, 65_537, 1_000_000));

        // Small file (<= 64 KiB): partial read stays silent, full read to EOF emits
        assert!(!should_emit_read_access(0, 1024, 32_768));
        assert!(should_emit_read_access(0, 32_768, 32_768));
        assert!(should_emit_read_access(16_384, 16_384, 32_768));
    }
}

/// Returns true only when a read indicates genuine user file access rather than
/// an Explorer header/thumbnail probe (<= 64 KiB on larger files).
fn should_emit_read_access(offset: u64, len: usize, file_size: u64) -> bool {
    const ACCESS_EVENT_THRESHOLD: u64 = 65_536;
    if len == 0 || file_size == 0 {
        return false;
    }
    let end = offset.saturating_add(len as u64);
    end > ACCESS_EVENT_THRESHOLD || (file_size <= ACCESS_EVENT_THRESHOLD && end >= file_size)
}
