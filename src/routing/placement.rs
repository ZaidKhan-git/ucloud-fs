use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use dashmap::DashMap;
use tracing::{debug, info, warn};

use crate::error::VfsError;
use crate::network::limiter::MultiTierLimiter;
use crate::vfs::prompt::ChunkPrompter;

/// Exactly 20 MiB (20,971,520 bytes), the LCM of Google (256 KiB), OneDrive (320 KiB), and Dropbox (4 MiB).
pub const CHUNK_SIZE: u64 = 20 * 1024 * 1024;
/// Safety margin required per account before routing writes (16 MB).
pub const SAFETY_MARGIN_BYTES: u64 = 16 * 1024 * 1024;

/// Upload routing policy across pooled accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum RoutingMode {
    #[default]
    MostAvailable,
    RoundRobin,
    CustomPriority,
}

/// In-memory quota accounting tracking remote usage and local in-flight reservations.
#[derive(Debug)]
pub struct AccountQuota {
    pub account_id: String,
    pub limit_bytes: u64,
    pub used_bytes: Arc<AtomicU64>,
    pub reserved_in_flight_bytes: Arc<AtomicU64>,
    pub healthy: AtomicBool,
}

impl AccountQuota {
    #[must_use]
    pub fn new(account_id: String, limit_bytes: u64, used_bytes: u64) -> Self {
        Self {
            account_id,
            limit_bytes,
            used_bytes: Arc::new(AtomicU64::new(used_bytes)),
            reserved_in_flight_bytes: Arc::new(AtomicU64::new(0)),
            healthy: AtomicBool::new(true),
        }
    }

    /// Computes real effective free space: `limit - used - reserved_in_flight`.
    #[must_use]
    pub fn effective_free_bytes(&self) -> u64 {
        let used = self.used_bytes.load(Ordering::Relaxed);
        let in_flight = self.reserved_in_flight_bytes.load(Ordering::Relaxed);
        self.limit_bytes.saturating_sub(used).saturating_sub(in_flight)
    }

    /// Reserves bytes in-flight atomically if effective free space permits.
    pub fn try_reserve(&self, bytes: u64, safety_margin: u64) -> bool {
        let needed = bytes.saturating_add(safety_margin);
        let mut in_flight = self.reserved_in_flight_bytes.load(Ordering::SeqCst);
        loop {
            let used = self.used_bytes.load(Ordering::SeqCst);
            let free = self.limit_bytes.saturating_sub(used).saturating_sub(in_flight);
            if free < needed {
                return false;
            }
            let new_in_flight = in_flight.saturating_add(bytes);
            match self.reserved_in_flight_bytes.compare_exchange_weak(
                in_flight,
                new_in_flight,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return true,
                Err(actual) => in_flight = actual,
            }
        }
    }

    /// Releases reserved in-flight bytes.
    pub fn release_reservation(&self, bytes: u64) {
        self.reserved_in_flight_bytes.fetch_sub(bytes, Ordering::SeqCst);
    }
}

/// RAII reservation guard for a single account.
///
/// Automatically decrements `reserved_in_flight_bytes` if dropped without being committed.
#[derive(Debug)]
pub struct SingleReservationGuard {
    pub account_id: String,
    pub reserved_bytes: u64,
    counter: Arc<AtomicU64>,
    used_counter: Option<Arc<AtomicU64>>,
    committed: bool,
}

impl SingleReservationGuard {
    #[must_use]
    pub fn new(
        account_id: String,
        reserved_bytes: u64,
        counter: Arc<AtomicU64>,
        used_counter: Option<Arc<AtomicU64>>,
    ) -> Self {
        Self {
            account_id,
            reserved_bytes,
            counter,
            used_counter,
            committed: false,
        }
    }

    /// Commits the reservation when an upload finishes successfully.
    pub fn commit(&mut self) {
        if !self.committed {
            self.committed = true;
            if let Some(used) = &self.used_counter {
                used.fetch_add(self.reserved_bytes, Ordering::SeqCst);
            }
            self.counter.fetch_sub(self.reserved_bytes, Ordering::SeqCst);
        }
    }
}

impl Drop for SingleReservationGuard {
    fn drop(&mut self) {
        if !self.committed {
            self.counter.fetch_sub(self.reserved_bytes, Ordering::SeqCst);
            debug!(
                account = %self.account_id,
                released_bytes = self.reserved_bytes,
                "Released uncommitted single-account write reservation"
            );
        }
    }
}

/// Planned chunk assignment for multi-account striping.
#[derive(Debug, Clone)]
pub struct ChunkAssignment {
    pub chunk_index: usize,
    pub account_id: String,
    pub byte_offset: u64,
    pub byte_len: u64,
}

/// Ordered plan for striping an oversized file across accounts.
#[derive(Debug, Clone)]
pub struct StripedPlacementPlan {
    pub manifest_id: String,
    pub filename: String,
    pub total_size: u64,
    pub chunks: Vec<ChunkAssignment>,
    pub manifest_account_id: String,
}

/// RAII reservation guard for a multi-account striped file.
#[derive(Debug)]
pub struct StripedReservationGuard {
    pub plan: StripedPlacementPlan,
    reservations: Vec<SingleReservationGuard>,
}

impl StripedReservationGuard {
    #[must_use]
    pub fn new(plan: StripedPlacementPlan, reservations: Vec<SingleReservationGuard>) -> Self {
        Self { plan, reservations }
    }

    /// Commits all chunk reservations upon successful manifest creation.
    pub fn commit(&mut self) {
        for res in &mut self.reservations {
            res.commit();
        }
    }
}

/// Placement decision produced by the Placement Engine.
#[derive(Debug)]
pub enum PlacementDecision {
    /// Fits entirely within a single account's quota.
    SingleAccount(SingleReservationGuard),
    /// Split into 16 MB chunks across multiple accounts.
    StripedManifest(StripedReservationGuard),
}

pub type QueueDepthProbe = Arc<dyn Fn(&str) -> usize + Send + Sync>;

/// Smart placement engine managing three-tier allocation and quota reservations.
pub struct PlacementEngine {
    accounts: DashMap<String, Arc<AccountQuota>>,
    safety_margin: u64,
    enable_striping: AtomicBool,
    priority_order: std::sync::RwLock<Option<Vec<String>>>,
    routing_mode: std::sync::RwLock<RoutingMode>,
    round_robin_cursor: AtomicUsize,
    limiter: std::sync::RwLock<Option<Arc<MultiTierLimiter>>>,
    queue_depth_probe: std::sync::RwLock<Option<QueueDepthProbe>>,
    spillover_threshold: AtomicUsize,
    spillover_on_custom_priority: AtomicBool,
}

impl PlacementEngine {
    /// Creates a new `PlacementEngine` with the standard 16 MB safety margin and striping disabled by default.
    #[must_use]
    pub fn new() -> Self {
        Self {
            accounts: DashMap::new(),
            safety_margin: SAFETY_MARGIN_BYTES,
            enable_striping: AtomicBool::new(false),
            priority_order: std::sync::RwLock::new(None),
            routing_mode: std::sync::RwLock::new(RoutingMode::MostAvailable),
            round_robin_cursor: AtomicUsize::new(0),
            limiter: std::sync::RwLock::new(None),
            queue_depth_probe: std::sync::RwLock::new(None),
            spillover_threshold: AtomicUsize::new(5),
            spillover_on_custom_priority: AtomicBool::new(false),
        }
    }

    /// Creates an engine with a custom safety margin (useful for testing small buffers).
    #[must_use]
    pub fn with_safety_margin(safety_margin: u64) -> Self {
        Self {
            accounts: DashMap::new(),
            safety_margin,
            enable_striping: AtomicBool::new(false),
            priority_order: std::sync::RwLock::new(None),
            routing_mode: std::sync::RwLock::new(RoutingMode::MostAvailable),
            round_robin_cursor: AtomicUsize::new(0),
            limiter: std::sync::RwLock::new(None),
            queue_depth_probe: std::sync::RwLock::new(None),
            spillover_threshold: AtomicUsize::new(5),
            spillover_on_custom_priority: AtomicBool::new(false),
        }
    }

    /// Attaches a `MultiTierLimiter` for cooldown-aware spillover.
    pub fn set_limiter(&self, limiter: Arc<MultiTierLimiter>) {
        if let Ok(mut g) = self.limiter.write() {
            *g = Some(limiter);
        }
    }

    /// Attaches a live queue-depth probe (e.g. from `MutationCoalescer`).
    pub fn set_queue_depth_probe(&self, probe: QueueDepthProbe) {
        if let Ok(mut g) = self.queue_depth_probe.write() {
            *g = Some(probe);
        }
    }

    /// Configures whether `CustomPriority` may spill over when the top account is throttled.
    pub fn set_spillover_on_custom_priority(&self, enabled: bool) {
        self.spillover_on_custom_priority
            .store(enabled, Ordering::Relaxed);
    }

    fn is_account_backpressured(&self, account_id: &str) -> bool {
        let cooling = self
            .limiter
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|l| l.is_cooling_down(account_id)))
            .unwrap_or(false);
        if cooling {
            return true;
        }
        let threshold = self.spillover_threshold.load(Ordering::Relaxed);
        let depth = self
            .queue_depth_probe
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|f| f(account_id)))
            .unwrap_or(0);
        depth > threshold
    }

    /// Sets or clears a custom account upload priority order (`None` restores free-space ordering).
    pub fn set_priority_order(&self, order: Option<Vec<String>>) {
        let normalized = order.filter(|v| !v.is_empty());
        let is_some = normalized.is_some();
        let mut guard = self
            .priority_order
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *guard = normalized;
        if is_some {
            self.set_routing_mode(RoutingMode::CustomPriority);
        } else if self.routing_mode() == RoutingMode::CustomPriority {
            self.set_routing_mode(RoutingMode::MostAvailable);
        }
    }

    /// Sets the active upload routing policy.
    pub fn set_routing_mode(&self, mode: RoutingMode) {
        let mut guard = self
            .routing_mode
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *guard = mode;
    }

    /// Returns the active upload routing policy.
    #[must_use]
    pub fn routing_mode(&self) -> RoutingMode {
        *self
            .routing_mode
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Marks an account healthy or unhealthy for placement eligibility.
    pub fn set_account_health(&self, account_id: &str, healthy: bool) {
        if let Some(acc) = self.accounts.get(account_id) {
            acc.healthy.store(healthy, Ordering::Relaxed);
        }
    }

    /// Returns whether a custom account upload priority order is active.
    #[must_use]
    pub fn has_custom_priority(&self) -> bool {
        self.routing_mode() == RoutingMode::CustomPriority
            && self
                .priority_order
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
    }

    /// Enables or disables multi-account file striping (disabled by default).
    pub fn set_striping_enabled(&self, enabled: bool) {
        self.enable_striping.store(enabled, Ordering::Relaxed);
    }

    /// Returns whether multi-account file striping is currently enabled.
    #[must_use]
    pub fn is_striping_enabled(&self) -> bool {
        self.enable_striping.load(Ordering::Relaxed)
    }

    /// Registers or updates an account's quota in RAM.
    pub fn register_account(&self, account_id: &str, limit_bytes: u64, used_bytes: u64) {
        if let Some(existing) = self.accounts.get(account_id) {
            existing.used_bytes.store(used_bytes, Ordering::SeqCst);
            existing.reserved_in_flight_bytes.store(0, Ordering::SeqCst);
            return;
        }

        self.accounts.insert(
            account_id.to_string(),
            Arc::new(AccountQuota::new(
                account_id.to_string(),
                limit_bytes,
                used_bytes,
            )),
        );
    }

    /// Updates the actual used bytes reported by Google for an account.
    pub fn update_used_bytes(&self, account_id: &str, used_bytes: u64) {
        if let Some(acc) = self.accounts.get(account_id) {
            acc.used_bytes.store(used_bytes, Ordering::Relaxed);
        }
    }

    /// Releases used bytes after a cloud file deletion.
    pub fn release_used_bytes(&self, account_id: &str, bytes: u64) {
        if let Some(acc) = self.accounts.get(account_id) {
            let current = acc.used_bytes.load(Ordering::Relaxed);
            acc.used_bytes.store(current.saturating_sub(bytes), Ordering::Relaxed);
        }
    }

    /// Returns the effective free space for a specific account.
    #[must_use]
    pub fn effective_free_space(&self, account_id: &str) -> Option<u64> {
        let guard = self.accounts.get(account_id)?;
        Some(guard.effective_free_bytes())
    }

    /// Returns the combined effective free space across all registered accounts.
    #[must_use]
    pub fn total_combined_free_space(&self) -> u64 {
        self.accounts
            .iter()
            .map(|entry| entry.value().effective_free_bytes())
            .sum()
    }

    /// Returns the combined total capacity limit across all registered accounts.
    #[must_use]
    pub fn total_pool_capacity(&self) -> u64 {
        self.accounts
            .iter()
            .map(|entry| entry.value().limit_bytes)
            .sum()
    }

    /// Resolves file placement across the three tiers.
    pub async fn resolve_placement<P: ChunkPrompter + ?Sized>(
        &self,
        size: u64,
        filename: &str,
        prompter: &P,
    ) -> Result<PlacementDecision, VfsError> {
        self.resolve_placement_with_affinity(size, filename, prompter, None)
            .await
    }

    /// Resolves file placement across the three tiers with optional parent directory account affinity.
    pub async fn resolve_placement_with_affinity<P: ChunkPrompter + ?Sized>(
        &self,
        size: u64,
        filename: &str,
        prompter: &P,
        preferred_account: Option<&str>,
    ) -> Result<PlacementDecision, VfsError> {
        let mode = self.routing_mode();
        let custom_order = self
            .priority_order
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        let mut candidates: Vec<Arc<AccountQuota>> = self
            .accounts
            .iter()
            .map(|entry| Arc::clone(entry.value()))
            .filter(|acc| acc.healthy.load(Ordering::Relaxed))
            .collect();

        if candidates.is_empty() {
            return Err(VfsError::DiskFull);
        }

        let mut rr_start: Option<usize> = None;
        match mode {
            RoutingMode::CustomPriority => {
                if let Some(order) = custom_order {
                    candidates.sort_by_key(|acc| {
                        let rank = order
                            .iter()
                            .position(|id| id == &acc.account_id)
                            .unwrap_or(usize::MAX);
                        (rank, std::cmp::Reverse(acc.effective_free_bytes()))
                    });
                } else {
                    candidates.sort_by_key(|b| std::cmp::Reverse(b.effective_free_bytes()));
                }
            }
            RoutingMode::RoundRobin => {
                candidates.sort_by(|a, b| a.account_id.cmp(&b.account_id));
                let len = candidates.len();
                let start = self.round_robin_cursor.load(Ordering::Relaxed) % len;
                candidates.rotate_left(start);
                rr_start = Some(start);
            }
            RoutingMode::MostAvailable => {
                candidates.sort_by_key(|b| std::cmp::Reverse(b.effective_free_bytes()));
            }
        }

        let max_single_free = candidates
            .iter()
            .map(|a| a.effective_free_bytes())
            .max()
            .unwrap_or(0);
        let total_pool_free: u64 = candidates.iter().map(|a| a.effective_free_bytes()).sum();

        let spillover_enabled = mode == RoutingMode::MostAvailable
            || (mode == RoutingMode::CustomPriority
                && self.spillover_on_custom_priority.load(Ordering::Relaxed));

        if spillover_enabled {
            let has_idle = candidates
                .iter()
                .any(|c| !self.is_account_backpressured(&c.account_id));
            if has_idle {
                candidates.sort_by_key(|c| self.is_account_backpressured(&c.account_id));
            }
        }

        // Tier 1a: Check preferred account affinity first (overwrite affinity or MostAvailable folder affinity)
        if let Some(pref_id) = preferred_account
            && !(spillover_enabled
                && self.is_account_backpressured(pref_id)
                && candidates
                    .iter()
                    .any(|c| c.account_id != pref_id && !self.is_account_backpressured(&c.account_id)))
            && let Some(acc) = self.accounts.get(pref_id)
            && acc.healthy.load(Ordering::Relaxed)
            && acc.try_reserve(size, self.safety_margin)
        {
            info!(
                account = %acc.account_id,
                size,
                filename,
                "Tier 1 (Affinity): Routed file to preferred account"
            );
            return Ok(PlacementDecision::SingleAccount(SingleReservationGuard::new(
                acc.account_id.clone(),
                size,
                Arc::clone(&acc.reserved_in_flight_bytes),
                Some(Arc::clone(&acc.used_bytes)),
            )));
        }

        // Tier 1b: Fits single account with safety margin
        for (offset, acc) in candidates.iter().enumerate() {
            if acc.try_reserve(size, self.safety_margin) {
                if let Some(start) = rr_start {
                    let next = (start + offset + 1) % candidates.len();
                    self.round_robin_cursor.store(next, Ordering::Relaxed);
                }
                info!(
                    account = %acc.account_id,
                    size,
                    filename,
                    "Tier 1: Routed file to single account"
                );
                return Ok(PlacementDecision::SingleAccount(SingleReservationGuard::new(
                    acc.account_id.clone(),
                    size,
                    Arc::clone(&acc.reserved_in_flight_bytes),
                    Some(Arc::clone(&acc.used_bytes)),
                )));
            }
        }

        // Tier 2: Exceeds single account, but fits combined storage pool
        if !self.is_striping_enabled() {
            warn!(
                filename,
                size,
                max_single_free,
                "Tier 2: File exceeds single account free space and multi-account striping is disabled"
            );
            return Err(VfsError::DiskFull);
        }

        let num_accounts = candidates.len() as u64;
        let required_pool_margin = num_accounts.saturating_mul(self.safety_margin);

        if total_pool_free >= size.saturating_add(required_pool_margin) {
            info!(
                filename,
                size,
                max_single_free,
                total_pool_free,
                "Tier 2: File exceeds single accounts; prompting user for multi-account chunking"
            );

            // Trigger non-blocking native permission modal dialog
            let approved = prompter
                .prompt_chunking(filename, size, max_single_free, total_pool_free)
                .await?;

            if !approved {
                warn!(filename, "User cancelled multi-account file chunking");
                return Err(VfsError::UserCancelledChunking);
            }

            // User granted permission: generate optimal 16 MB chunk striping plan
            let (plan, reservations) = self.build_striping_plan(&candidates, filename, size)?;
            info!(
                filename,
                manifest_id = %plan.manifest_id,
                chunks_count = plan.chunks.len(),
                "Generated multi-account chunk striping plan and reserved quota"
            );

            return Ok(PlacementDecision::StripedManifest(
                StripedReservationGuard::new(plan, reservations),
            ));
        }

        // Tier 3: Exceeds combined pool
        warn!(
            filename,
            size,
            total_pool_free,
            "Tier 3: File exceeds combined storage pool; rejecting with DiskFull"
        );
        Err(VfsError::DiskFull)
    }

    /// Plans 16 MB chunk distribution and reserves quota across accounts.
    fn build_striping_plan(
        &self,
        candidates: &[Arc<AccountQuota>],
        filename: &str,
        total_size: u64,
    ) -> Result<(StripedPlacementPlan, Vec<SingleReservationGuard>), VfsError> {
        let manifest_id = uuid::Uuid::new_v4().to_string();
        let mut chunks = Vec::new();
        let mut reservations = Vec::new();

        // Calculate chunk boundaries
        let mut byte_offset = 0u64;
        let mut chunk_index = 0usize;

        // Track local account allocations during planning
        let mut remaining_account_free: Vec<(Arc<AccountQuota>, u64)> = candidates
            .iter()
            .map(|a| {
                let free = a.effective_free_bytes().saturating_sub(self.safety_margin);
                (Arc::clone(a), free)
            })
            .collect();

        while byte_offset < total_size {
            let remaining_file = total_size - byte_offset;

            // Pick account with largest remaining free space
            remaining_account_free.sort_by_key(|(_, free)| std::cmp::Reverse(*free));

            let (assigned_account, free) = match remaining_account_free.first_mut() {
                Some(entry) if entry.1 >= 256 * 1024 => entry,
                _ => return Err(VfsError::DiskFull),
            };

            // Prefer full 16 MB chunks, packing tightly into remaining account capacity (multiple of 256 KB)
            let chunk_len = if *free >= CHUNK_SIZE {
                CHUNK_SIZE.min(remaining_file)
            } else {
                let packable = *free - (*free % (256 * 1024));
                CHUNK_SIZE.min(remaining_file).min(packable)
            };

            if chunk_len == 0 {
                return Err(VfsError::DiskFull);
            }

            chunks.push(ChunkAssignment {
                chunk_index,
                account_id: assigned_account.account_id.clone(),
                byte_offset,
                byte_len: chunk_len,
            });

            *free = free.saturating_sub(chunk_len);
            byte_offset += chunk_len;
            chunk_index += 1;
        }

        // Account with the most remaining space holds the small manifest JSON
        remaining_account_free.sort_by_key(|(_, free)| std::cmp::Reverse(*free));
        let manifest_account_id = remaining_account_free
            .first()
            .map(|(a, _)| a.account_id.clone())
            .unwrap_or_else(|| candidates[0].account_id.clone());

        // Perform atomic reservations for all assigned chunks per account
        let mut account_totals: std::collections::HashMap<String, (Arc<AccountQuota>, u64)> =
            std::collections::HashMap::new();

        for c in &chunks {
            if let Some(entry) = account_totals.get_mut(&c.account_id) {
                entry.1 += c.byte_len;
            } else if let Some(a) = candidates.iter().find(|cand| cand.account_id == c.account_id) {
                account_totals.insert(c.account_id.clone(), (Arc::clone(a), c.byte_len));
            }
        }

        for (acc_id, (acc, needed)) in account_totals {
            acc.reserved_in_flight_bytes
                .fetch_add(needed, Ordering::SeqCst);
            reservations.push(SingleReservationGuard::new(
                acc_id,
                needed,
                Arc::clone(&acc.reserved_in_flight_bytes),
                Some(Arc::clone(&acc.used_bytes)),
            ));
        }

        let plan = StripedPlacementPlan {
            manifest_id,
            filename: filename.to_string(),
            total_size,
            chunks,
            manifest_account_id,
        };

        Ok((plan, reservations))
    }
}

impl Default for PlacementEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfs::prompt::{AutoAcceptPrompter, AutoRejectPrompter};

    #[tokio::test]
    async fn test_tier1_single_account_placement() {
        let engine = PlacementEngine::with_safety_margin(16 * 1024 * 1024);
        let gb = 1024 * 1024 * 1024;

        // Account A: 15 GB limit, 5 GB used -> 10 GB free
        engine.register_account("acc_a", 15 * gb, 5 * gb);
        // Account B: 15 GB limit, 10 GB used -> 5 GB free
        engine.register_account("acc_b", 15 * gb, 10 * gb);

        // Upload 4 GB file -> fits in Account A (largest free space)
        let prompter = AutoRejectPrompter;
        let decision = engine
            .resolve_placement(4 * gb, "video.mp4", &prompter)
            .await
            .unwrap();

        match decision {
            PlacementDecision::SingleAccount(guard) => {
                assert_eq!(guard.account_id, "acc_a");
                assert_eq!(guard.reserved_bytes, 4 * gb);

                // Check in-flight reservation
                let free_after = engine.effective_free_space("acc_a").unwrap();
                assert_eq!(free_after, 6 * gb);
            }
            PlacementDecision::StripedManifest(_) => panic!("Expected single account placement"),
        }

        // Dropping guard uncommitted should restore effective free space
        assert_eq!(engine.effective_free_space("acc_a").unwrap(), 10 * gb);
    }

    #[tokio::test]
    async fn test_tier2_exceeds_single_fits_combined() {
        let engine = PlacementEngine::with_safety_margin(16 * 1024 * 1024);
        let gb = 1024 * 1024 * 1024;

        // Two accounts with 5 GB free each -> Max single: 5 GB, Total pool: 10 GB
        engine.register_account("acc_1", 10 * gb, 5 * gb);
        engine.register_account("acc_2", 10 * gb, 5 * gb);

        // Upload 7 GB file (exceeds single 5 GB, but fits in pool 10 GB)
        // Striping is disabled by default -> must reject with DiskFull without prompting
        let accept_prompter = AutoAcceptPrompter;
        let disabled_err = engine
            .resolve_placement(7 * gb, "huge.iso", &accept_prompter)
            .await
            .unwrap_err();
        assert_eq!(disabled_err, VfsError::DiskFull);

        // Once explicitly enabled:
        engine.set_striping_enabled(true);
        // With AutoRejectPrompter -> should return UserCancelledChunking
        let reject_prompter = AutoRejectPrompter;
        let err = engine
            .resolve_placement(7 * gb, "huge.iso", &reject_prompter)
            .await
            .unwrap_err();
        assert_eq!(err, VfsError::UserCancelledChunking);

        // With AutoAcceptPrompter -> should return StripedManifest
        let decision = engine
            .resolve_placement(7 * gb, "huge.iso", &accept_prompter)
            .await
            .unwrap();

        match decision {
            PlacementDecision::StripedManifest(guard) => {
                assert_eq!(guard.plan.filename, "huge.iso");
                assert_eq!(guard.plan.total_size, 7 * gb);
                assert!(!guard.plan.chunks.is_empty());
            }
            PlacementDecision::SingleAccount(_) => panic!("Expected striped manifest placement"),
        }
    }

    #[tokio::test]
    async fn test_tier3_exceeds_combined_pool() {
        let engine = PlacementEngine::with_safety_margin(16 * 1024 * 1024);
        let gb = 1024 * 1024 * 1024;

        engine.register_account("acc_small", gb, 500 * 1024 * 1024);

        // Request 100 GB -> exceeds pool
        let prompter = AutoAcceptPrompter;
        let err = engine
            .resolve_placement(100 * gb, "infinite.dat", &prompter)
            .await
            .unwrap_err();
        assert_eq!(err, VfsError::DiskFull);
    }

    #[tokio::test]
    async fn test_parent_folder_account_affinity() {
        let engine = PlacementEngine::with_safety_margin(16 * 1024 * 1024);
        let gb = 1024 * 1024 * 1024;

        // Account A: 10 GB free
        engine.register_account("acc_a", 15 * gb, 5 * gb);
        // Account B: 30 GB free (3x more than Account A!)
        engine.register_account("acc_b", 50 * gb, 20 * gb);

        let prompter = AutoRejectPrompter;

        // Upload into folder owned by Account A:
        // Even though Account B has 30 GB free and Account A only has 10 GB free,
        // it MUST reserve quota on Account A because of parent affinity!
        let decision = engine
            .resolve_placement_with_affinity(2 * gb, "file_in_a.pdf", &prompter, Some("acc_a"))
            .await
            .unwrap();

        match decision {
            PlacementDecision::SingleAccount(guard) => {
                assert_eq!(guard.account_id, "acc_a", "Must place on preferred Account A");
                assert_eq!(guard.reserved_bytes, 2 * gb);
            }
            PlacementDecision::StripedManifest(_) => panic!("Expected single account placement"),
        }

        // Now test fallback when preferred account has insufficient space:
        // Account A has 10 GB free. Upload 12 GB file with preferred_account = Some("acc_a").
        // Since Account A cannot hold 12 GB, it falls back to Account B (30 GB free)!
        let decision_fallback = engine
            .resolve_placement_with_affinity(12 * gb, "big_in_a.zip", &prompter, Some("acc_a"))
            .await
            .unwrap();

        match decision_fallback {
            PlacementDecision::SingleAccount(guard) => {
                assert_eq!(
                    guard.account_id, "acc_b",
                    "Must fallback to Account B when Account A is full"
                );
                assert_eq!(guard.reserved_bytes, 12 * gb);
            }
            PlacementDecision::StripedManifest(_) => panic!("Expected single account placement"),
        }
    }

    #[tokio::test]
    async fn test_custom_priority_order_and_fallback() {
        let engine = PlacementEngine::new();
        let gb = 1024 * 1024 * 1024;
        engine.register_account("acc_small", 15 * gb, 10 * gb); // 5 GB free
        engine.register_account("acc_large", 30 * gb, 0); // 30 GB free
        engine.register_account("acc_unlisted", 20 * gb, 0); // 20 GB free

        engine.set_priority_order(Some(vec!["acc_small".to_string(), "acc_large".to_string()]));
        let prompter = AutoAcceptPrompter;

        // 2 GB fits on acc_small even though acc_large has more free space
        match engine.resolve_placement(2 * gb, "p1.bin", &prompter).await.unwrap() {
            PlacementDecision::SingleAccount(mut g) => {
                assert_eq!(g.account_id, "acc_small");
                g.commit();
            }
            PlacementDecision::StripedManifest(_) => panic!("Expected single account"),
        }

        // 10 GB exceeds remaining space on acc_small -> falls back to acc_large (next in priority)
        match engine.resolve_placement(10 * gb, "p2.bin", &prompter).await.unwrap() {
            PlacementDecision::SingleAccount(mut g) => {
                assert_eq!(g.account_id, "acc_large");
                g.commit();
            }
            PlacementDecision::StripedManifest(_) => panic!("Expected single account"),
        }

        // Clearing priority order restores largest-free-space ordering (acc_large & acc_unlisted tie at 20 GB)
        engine.set_priority_order(None);
        assert!(!engine.has_custom_priority());
        match engine.resolve_placement(15 * gb, "p3.bin", &prompter).await.unwrap() {
            PlacementDecision::SingleAccount(g) => {
                assert!(g.account_id == "acc_large" || g.account_id == "acc_unlisted");
            }
            PlacementDecision::StripedManifest(_) => panic!("Expected single account"),
        }
    }

    #[tokio::test]
    async fn test_round_robin_routing_and_skip_full() {
        let engine = PlacementEngine::new();
        let gb = 1024 * 1024 * 1024;
        engine.register_account("a", 15 * gb, 14 * gb); // < 1 GB free
        engine.register_account("b", 15 * gb, 0);
        engine.register_account("c", 15 * gb, 0);
        engine.set_routing_mode(RoutingMode::RoundRobin);
        let prompter = AutoAcceptPrompter;

        // First 2 GB skips 'a' (full), picks 'b', advances cursor to 'c'
        match engine.resolve_placement(2 * gb, "f1.bin", &prompter).await.unwrap() {
            PlacementDecision::SingleAccount(mut g) => {
                assert_eq!(g.account_id, "b");
                g.commit();
            }
            _ => panic!("Expected single account"),
        }
        // Next 2 GB picks 'c', advances cursor past 'a' on next wrap
        match engine.resolve_placement(2 * gb, "f2.bin", &prompter).await.unwrap() {
            PlacementDecision::SingleAccount(mut g) => {
                assert_eq!(g.account_id, "c");
                g.commit();
            }
            _ => panic!("Expected single account"),
        }
        match engine.resolve_placement(2 * gb, "f3.bin", &prompter).await.unwrap() {
            PlacementDecision::SingleAccount(mut g) => {
                assert_eq!(g.account_id, "b");
                g.commit();
            }
            _ => panic!("Expected single account"),
        }
    }
}
