use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use dashmap::DashMap;
use governor::{DefaultDirectRateLimiter, Quota, RateLimiter};
use rand::Rng;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use tracing::{debug, warn};

use crate::error::VfsError;

static EPOCH_ANCHOR: OnceLock<Instant> = OnceLock::new();

fn monotonic_ms_now() -> u64 {
    let anchor = EPOCH_ANCHOR.get_or_init(Instant::now);
    u64::try_from(Instant::now().saturating_duration_since(*anchor).as_millis()).unwrap_or(u64::MAX)
}

/// Operation classification for split Read vs Mutation admission control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Read,
    Mutation,
}

/// Provider-specific mutation concurrency and AIMD rate profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderRateProfile {
    GoogleDrive,
    OneDrive,
    Dropbox,
    S3,
}

impl ProviderRateProfile {
    /// `(initial_tenths, min_tenths, max_tenths, max_mutation_concurrency)`
    #[must_use]
    pub const fn mutation_params(self) -> (u32, u32, u32, usize) {
        match self {
            Self::GoogleDrive => (25, 5, 30, 3),
            Self::OneDrive | Self::Dropbox => (40, 5, 60, 4),
            Self::S3 => (320, 20, 640, 24),
        }
    }
}

/// Weighted quota costs for Google Drive v3 API operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaCost {
    /// `about.get` - 5 quota units
    AboutGet,
    /// `files.get` (metadata) - 5 quota units
    FilesGet,
    /// `changes.list` - 10 quota units
    ChangesList,
    /// `files.create` - 50 quota units
    FilesCreate,
    /// `files.update` - 50 quota units
    FilesUpdate,
    /// `files.list` - 100 quota units
    FilesList,
    /// `media stream` initiation / chunk transfer - 200 quota units
    MediaStream,
    /// Custom weighted cost (must be >= 1)
    Custom(u32),
}

impl QuotaCost {
    /// Returns the exact numeric quota units for this operation.
    #[must_use]
    pub const fn units(&self) -> u32 {
        match self {
            Self::AboutGet | Self::FilesGet => 5,
            Self::ChangesList => 10,
            Self::FilesCreate | Self::FilesUpdate => 50,
            Self::FilesList => 100,
            Self::MediaStream => 200,
            Self::Custom(n) => *n,
        }
    }

    /// Returns the quota cost as a `NonZeroU32` for `governor`.
    #[must_use]
    pub fn nonzero_units(&self) -> NonZeroU32 {
        let u = self.units();
        NonZeroU32::new(u).unwrap_or(NonZeroU32::MIN)
    }
}

/// RAII permit guard returned upon successful admission control.
///
/// Dropping this guard automatically releases the per-account concurrency permit
/// and updates active concurrency metrics.
pub struct ApiPermitGuard {
    _permit: OwnedSemaphorePermit,
    account_id: String,
    cost_units: u32,
    active_counter: Arc<AtomicUsize>,
}

impl ApiPermitGuard {
    #[must_use]
    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    #[must_use]
    pub const fn cost_units(&self) -> u32 {
        self.cost_units
    }
}

impl Drop for ApiPermitGuard {
    fn drop(&mut self) {
        let prev = self.active_counter.fetch_sub(1, Ordering::SeqCst);
        debug!(
            account = %self.account_id,
            active_concurrency = prev.saturating_sub(1),
            cost_units = self.cost_units,
            "Released API permit guard"
        );
    }
}

/// Admission controller for a single linked account with split Read and Mutation buckets.
pub struct AccountLimiter {
    account_id: String,
    rate_limiter: Arc<DefaultDirectRateLimiter>,
    semaphore: Arc<Semaphore>,
    mutation_semaphore: Arc<Semaphore>,
    mutation_rate_tenths: Arc<AtomicU32>,
    mutation_min_tenths: u32,
    mutation_max_tenths: u32,
    next_mutation_slot_ms: Arc<AtomicU64>,
    last_throttle_ms: Arc<AtomicU64>,
    throttle_attempts: Arc<AtomicU32>,
    cooldown_until_ms: Arc<AtomicU64>,
    mutation_cooldown_until_ms: Arc<AtomicU64>,
    total_units_consumed: Arc<AtomicU64>,
    active_concurrency: Arc<AtomicUsize>,
    peak_concurrency: Arc<AtomicUsize>,
}

impl AccountLimiter {
    /// Creates a new per-account limiter with the specified quota per second and max concurrency.
    #[must_use]
    pub fn new(account_id: String, quota_per_sec: u32, max_concurrency: usize) -> Self {
        Self::with_profile(account_id, quota_per_sec, max_concurrency, ProviderRateProfile::GoogleDrive)
    }

    /// Creates a new per-account limiter configured for a specific provider rate profile.
    #[must_use]
    pub fn with_profile(
        account_id: String,
        quota_per_sec: u32,
        max_concurrency: usize,
        profile: ProviderRateProfile,
    ) -> Self {
        let nonzero_quota = NonZeroU32::new(quota_per_sec).unwrap_or(NonZeroU32::MIN);
        let quota = Quota::per_second(nonzero_quota).allow_burst(nonzero_quota);
        let rate_limiter = Arc::new(RateLimiter::direct(quota));
        let semaphore = Arc::new(Semaphore::new(max_concurrency));
        let (init_tenths, min_tenths, max_tenths, mut_conc) = profile.mutation_params();
        let effective_mut_conc = mut_conc.min(max_concurrency.max(1));

        Self {
            account_id,
            rate_limiter,
            semaphore,
            mutation_semaphore: Arc::new(Semaphore::new(effective_mut_conc)),
            mutation_rate_tenths: Arc::new(AtomicU32::new(init_tenths)),
            mutation_min_tenths: min_tenths,
            mutation_max_tenths: max_tenths,
            next_mutation_slot_ms: Arc::new(AtomicU64::new(0)),
            last_throttle_ms: Arc::new(AtomicU64::new(monotonic_ms_now())),
            throttle_attempts: Arc::new(AtomicU32::new(0)),
            cooldown_until_ms: Arc::new(AtomicU64::new(0)),
            mutation_cooldown_until_ms: Arc::new(AtomicU64::new(0)),
            total_units_consumed: Arc::new(AtomicU64::new(0)),
            active_concurrency: Arc::new(AtomicUsize::new(0)),
            peak_concurrency: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Trips the account circuit breaker for the given duration (lock-free atomic update).
    pub async fn trip_cooldown(&self, duration: Duration) {
        let dur_ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        let until_ms = monotonic_ms_now().saturating_add(dur_ms);
        self.cooldown_until_ms.fetch_max(until_ms, Ordering::SeqCst);
        warn!(
            account = %self.account_id,
            duration_ms = duration.as_millis(),
            "Tripped account circuit breaker cooldown"
        );
    }

    /// Returns true if the account is currently in an active cooldown window.
    #[must_use]
    pub fn is_cooling_down(&self) -> bool {
        let now = monotonic_ms_now();
        self.cooldown_until_ms.load(Ordering::Acquire) > now
            || self.mutation_cooldown_until_ms.load(Ordering::Acquire) > now
    }

    /// Returns the current AIMD mutation rate in ops/sec.
    #[must_use]
    pub fn current_mutation_rate_ops(&self) -> f64 {
        f64::from(self.mutation_rate_tenths.load(Ordering::Relaxed)) / 10.0
    }

    /// Records a mutation throttle (`429` or `403 userRateLimitExceeded`), halving the AIMD
    /// mutation rate, computing full-jitter exponential backoff, and tripping shared cooldown.
    pub fn record_mutation_throttle(&self, retry_after: Option<Duration>) -> Duration {
        let mut cur = self.mutation_rate_tenths.load(Ordering::Relaxed);
        loop {
            let next = (cur / 2).max(self.mutation_min_tenths);
            match self.mutation_rate_tenths.compare_exchange_weak(
                cur,
                next,
                Ordering::SeqCst,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }

        let attempt = self.throttle_attempts.fetch_add(1, Ordering::Relaxed).min(5);
        let cap_ms = (1000u64 << attempt).min(32_000);
        let jitter_ms = rand::thread_rng().gen_range(0..=cap_ms);
        let retry_ms = retry_after
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(32_000))
            .unwrap_or(0);
        let wait_ms = jitter_ms.max(retry_ms).max(50);

        let now = monotonic_ms_now();
        self.last_throttle_ms.store(now, Ordering::Relaxed);
        self.mutation_cooldown_until_ms
            .fetch_max(now.saturating_add(wait_ms), Ordering::SeqCst);

        warn!(
            account = %self.account_id,
            new_rate_ops = f64::from(self.mutation_rate_tenths.load(Ordering::Relaxed)) / 10.0,
            wait_ms,
            attempt = attempt + 1,
            "AIMD mutation throttle: halved rate and set shared cooldown"
        );
        Duration::from_millis(wait_ms)
    }

    /// Records a throttle-free mutation completion; resets backoff attempts and ramps +0.2 ops/s
    /// after 60s without throttles.
    pub fn record_mutation_success(&self) {
        self.throttle_attempts.store(0, Ordering::Relaxed);
        let now = monotonic_ms_now();
        let last = self.last_throttle_ms.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= 60_000
            && self
                .last_throttle_ms
                .compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        {
            let mut cur = self.mutation_rate_tenths.load(Ordering::Relaxed);
            loop {
                let next = (cur + 2).min(self.mutation_max_tenths);
                if next == cur {
                    break;
                }
                match self.mutation_rate_tenths.compare_exchange_weak(
                    cur,
                    next,
                    Ordering::SeqCst,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(actual) => cur = actual,
                }
            }
        }
    }

    /// Waits until any active mutation cooldown elapses.
    pub async fn wait_if_mutation_cooling_down(&self) {
        loop {
            let now = monotonic_ms_now();
            let until = self
                .cooldown_until_ms
                .load(Ordering::Acquire)
                .max(self.mutation_cooldown_until_ms.load(Ordering::Acquire));
            if until > now {
                tokio::time::sleep(Duration::from_millis(until - now)).await;
            } else {
                break;
            }
        }
    }

    /// Waits for the next AIMD-paced mutation slot for this account.
    async fn wait_for_mutation_slot(&self) {
        let rate_tenths = u64::from(self.mutation_rate_tenths.load(Ordering::Relaxed).max(1));
        let interval_ms = (10_000 / rate_tenths).max(1);
        let now = monotonic_ms_now();
        let mut scheduled = self.next_mutation_slot_ms.load(Ordering::Relaxed);
        loop {
            let slot = scheduled.max(now);
            let next = slot.saturating_add(interval_ms);
            match self.next_mutation_slot_ms.compare_exchange_weak(
                scheduled,
                next,
                Ordering::SeqCst,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    if slot > now {
                        tokio::time::sleep(Duration::from_millis(slot - now)).await;
                    }
                    break;
                }
                Err(actual) => scheduled = actual,
            }
        }
    }

    /// Returns the total quota units consumed by this account since daemon start.
    #[must_use]
    pub fn total_units_consumed(&self) -> u64 {
        self.total_units_consumed.load(Ordering::Relaxed)
    }

    /// Returns the currently active in-flight request concurrency.
    #[must_use]
    pub fn current_concurrency(&self) -> usize {
        self.active_concurrency.load(Ordering::Relaxed)
    }

    /// Returns the peak in-flight request concurrency observed.
    #[must_use]
    pub fn peak_concurrency(&self) -> usize {
        self.peak_concurrency.load(Ordering::Relaxed)
    }
}

/// Three-layer multi-tier admission controller across all linked accounts.
pub struct MultiTierLimiter {
    global_limiter: Arc<DefaultDirectRateLimiter>,
    accounts: DashMap<String, Arc<AccountLimiter>>,
    per_account_quota_per_sec: u32,
    per_account_concurrency: usize,
    backpressure_timeout: Duration,
}

impl MultiTierLimiter {
    /// Default safe Google Drive quota ceiling: 4,500 quota units / second per account.
    pub const DEFAULT_PER_ACCOUNT_QUOTA_PER_SEC: u32 = 4_500;
    /// Default global IP rate limit: 10,000 quota units / second.
    pub const DEFAULT_GLOBAL_QUOTA_PER_SEC: u32 = 10_000;
    /// Strict cap of 24 concurrent in-flight HTTP streams per account.
    pub const DEFAULT_PER_ACCOUNT_CONCURRENCY: usize = 24;
    /// Bounded queue backpressure timeout: 25 seconds.
    pub const DEFAULT_BACKPRESSURE_TIMEOUT: Duration = Duration::from_secs(25);

    /// Creates a new `MultiTierLimiter` with standard production parameters.
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(
            Self::DEFAULT_PER_ACCOUNT_QUOTA_PER_SEC,
            Self::DEFAULT_GLOBAL_QUOTA_PER_SEC,
            Self::DEFAULT_PER_ACCOUNT_CONCURRENCY,
            Self::DEFAULT_BACKPRESSURE_TIMEOUT,
        )
    }

    /// Creates a new `MultiTierLimiter` with customizable parameters (useful for tests).
    #[must_use]
    pub fn with_config(
        per_account_quota_per_sec: u32,
        global_quota_per_sec: u32,
        per_account_concurrency: usize,
        backpressure_timeout: Duration,
    ) -> Self {
        let global_nonzero = NonZeroU32::new(global_quota_per_sec).unwrap_or(NonZeroU32::MIN);
        let global_quota = Quota::per_second(global_nonzero).allow_burst(global_nonzero);
        let global_limiter = Arc::new(RateLimiter::direct(global_quota));

        Self {
            global_limiter,
            accounts: DashMap::new(),
            per_account_quota_per_sec,
            per_account_concurrency,
            backpressure_timeout,
        }
    }

    /// Retrieves or registers the limiter for an account without holding map locks across I/O.
    #[must_use]
    pub fn get_or_create_account(&self, account_id: &str) -> Arc<AccountLimiter> {
        self.get_or_create_account_with_profile(account_id, ProviderRateProfile::GoogleDrive)
    }

    /// Retrieves or registers the limiter for an account with a specific provider rate profile.
    #[must_use]
    pub fn get_or_create_account_with_profile(
        &self,
        account_id: &str,
        profile: ProviderRateProfile,
    ) -> Arc<AccountLimiter> {
        // Strict single-guard rule: drop DashMap guard immediately after lookup/insert
        if let Some(entry) = self.accounts.get(account_id) {
            return Arc::clone(entry.value());
        }

        self.accounts
            .entry(account_id.to_string())
            .or_insert_with(|| {
                Arc::new(AccountLimiter::with_profile(
                    account_id.to_string(),
                    self.per_account_quota_per_sec,
                    self.per_account_concurrency,
                    profile,
                ))
            })
            .clone()
    }

    /// Trips the circuit breaker for a specific account.
    pub async fn trip_account_cooldown(&self, account_id: &str, duration: Duration) {
        let limiter = self.get_or_create_account(account_id);
        limiter.trip_cooldown(duration).await;
    }

    /// Records a mutation throttle for an account with AIMD halving and returns the backoff wait.
    pub fn record_mutation_throttle(
        &self,
        account_id: &str,
        profile: ProviderRateProfile,
        retry_after: Option<Duration>,
    ) -> Duration {
        self.get_or_create_account_with_profile(account_id, profile)
            .record_mutation_throttle(retry_after)
    }

    /// Records a throttle-free mutation completion for AIMD ramp-up.
    pub fn record_mutation_success(&self, account_id: &str, profile: ProviderRateProfile) {
        self.get_or_create_account_with_profile(account_id, profile)
            .record_mutation_success();
    }

    /// Returns true if the account is currently in a cooldown window.
    #[must_use]
    pub fn is_cooling_down(&self, account_id: &str) -> bool {
        self.accounts
            .get(account_id)
            .is_some_and(|e| e.value().is_cooling_down())
    }

    /// Returns all account IDs currently in active throttle cooldown.
    #[must_use]
    pub fn throttled_accounts(&self) -> Vec<String> {
        self.accounts
            .iter()
            .filter(|e| e.value().is_cooling_down())
            .map(|e| e.key().clone())
            .collect()
    }

    /// Three-layer admission controller (Read path — high concurrency & burst).
    pub async fn acquire_budget(
        &self,
        account_id: &str,
        cost: QuotaCost,
    ) -> Result<ApiPermitGuard, VfsError> {
        self.acquire_budget_for(account_id, cost, OpKind::Read, ProviderRateProfile::GoogleDrive)
            .await
    }

    /// Split Read vs. Mutation admission controller.
    /// Mutations use a separate concurrency semaphore, shared atomic cooldown, and AIMD pacing
    /// so background writes never starve concurrent media reads.
    pub async fn acquire_budget_for(
        &self,
        account_id: &str,
        cost: QuotaCost,
        op_kind: OpKind,
        profile: ProviderRateProfile,
    ) -> Result<ApiPermitGuard, VfsError> {
        let limiter = self.get_or_create_account_with_profile(account_id, profile);
        let cost_units = cost.units();
        let nonzero_cost = cost.nonzero_units();
        let global_limiter = Arc::clone(&self.global_limiter);

        tokio::time::timeout(self.backpressure_timeout, async move {
            let sem = match op_kind {
                OpKind::Read => limiter.semaphore.clone(),
                OpKind::Mutation => limiter.mutation_semaphore.clone(),
            };
            let permit = match sem.acquire_owned().await {
                Ok(p) => p,
                Err(_) => {
                    return Err(VfsError::InternalFault(
                        "Account concurrency semaphore closed".to_string(),
                    ))
                }
            };

            match op_kind {
                OpKind::Read => {
                    // Reads only pause on explicit read/global circuit-breaker cooldowns,
                    // never on write-mutation throttles.
                    loop {
                        let now = monotonic_ms_now();
                        let until = limiter.cooldown_until_ms.load(Ordering::Acquire);
                        if until > now {
                            tokio::time::sleep(Duration::from_millis(until - now)).await;
                        } else {
                            break;
                        }
                    }
                    if limiter.rate_limiter.until_n_ready(nonzero_cost).await.is_err() {
                        return Err(VfsError::InternalFault(
                            "Requested quota units exceed maximum token bucket burst capacity"
                                .to_string(),
                        ));
                    }
                }
                OpKind::Mutation => {
                    limiter.wait_if_mutation_cooling_down().await;
                    limiter.wait_for_mutation_slot().await;
                }
            }

            // Layer 2: Global IP rate limiter
            if global_limiter.until_n_ready(nonzero_cost).await.is_err() {
                return Err(VfsError::InternalFault(
                    "Requested quota units exceed global token bucket burst capacity".to_string(),
                ));
            }

            // Update active concurrency metrics
            let current = limiter.active_concurrency.fetch_add(1, Ordering::SeqCst) + 1;
            let mut peak = limiter.peak_concurrency.load(Ordering::Relaxed);
            while current > peak {
                match limiter.peak_concurrency.compare_exchange_weak(
                    peak,
                    current,
                    Ordering::SeqCst,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(actual) => peak = actual,
                }
            }

            limiter
                .total_units_consumed
                .fetch_add(u64::from(cost_units), Ordering::Relaxed);

            Ok(ApiPermitGuard {
                _permit: permit,
                account_id: limiter.account_id.clone(),
                cost_units,
                active_counter: Arc::clone(&limiter.active_concurrency),
            })
        })
        .await
        .map_err(|_| VfsError::RateLimitTimeout)?
    }
}

impl Default for MultiTierLimiter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quota_costs_mapping() {
        assert_eq!(QuotaCost::AboutGet.units(), 5);
        assert_eq!(QuotaCost::FilesGet.units(), 5);
        assert_eq!(QuotaCost::ChangesList.units(), 10);
        assert_eq!(QuotaCost::FilesCreate.units(), 50);
        assert_eq!(QuotaCost::FilesUpdate.units(), 50);
        assert_eq!(QuotaCost::FilesList.units(), 100);
        assert_eq!(QuotaCost::MediaStream.units(), 200);
        assert_eq!(QuotaCost::Custom(42).units(), 42);
    }

    #[tokio::test]
    async fn test_concurrency_semaphore_cap() {
        let limiter = Arc::new(MultiTierLimiter::with_config(
            10_000,
            20_000,
            3, // Max 3 concurrent permits
            Duration::from_millis(50),
        ));

        let guard1 = limiter.acquire_budget("acc1", QuotaCost::AboutGet).await;
        let guard2 = limiter.acquire_budget("acc1", QuotaCost::AboutGet).await;
        let guard3 = limiter.acquire_budget("acc1", QuotaCost::AboutGet).await;

        assert!(guard1.is_ok());
        assert!(guard2.is_ok());
        assert!(guard3.is_ok());

        // 4th concurrent request should time out because concurrency cap (3) is exhausted
        let guard4 = limiter.acquire_budget("acc1", QuotaCost::AboutGet).await;
        assert_eq!(guard4.err(), Some(VfsError::RateLimitTimeout));

        // Dropping guard1 frees 1 permit
        drop(guard1);

        // Now 5th request should succeed
        let guard5 = limiter.acquire_budget("acc1", QuotaCost::AboutGet).await;
        assert!(guard5.is_ok());
    }

    #[tokio::test]
    async fn test_circuit_breaker_cooldown() {
        let limiter = Arc::new(MultiTierLimiter::with_config(
            10_000,
            20_000,
            10,
            Duration::from_millis(500),
        ));

        // Trip cooldown for 100ms
        limiter
            .trip_account_cooldown("acc_cb", Duration::from_millis(100))
            .await;

        let start = Instant::now();
        let guard = limiter.acquire_budget("acc_cb", QuotaCost::FilesGet).await;
        let elapsed = start.elapsed();

        assert!(guard.is_ok());
        assert!(elapsed >= Duration::from_millis(90));
    }
}
