# ucloud-fs v2.2 Upgrade Plan: S3 Buckets, Account Health, Storage Breakdown & Round-Robin Routing

**Author:** ucloud-fs Team  
**Date:** 2026-11-30  
**Status:** Goldfish-Audited Draft (Ready for Author Review & Interview)

---

## 1. Overview, Goals & Non-Goals

### The Problem
`ucloud-fs` pools personal OAuth cloud drives (Google Drive, OneDrive, Dropbox) into a native Windows virtual drive (`X:\`) with zero persistent disk cache, 20 MiB cross-account striping, and `changes.list` delta sync. Inspecting `zenhosta/9drive` surfaced four gaps in `ucloud-fs`:
1. **No S3-Compatible Object Storage:** Users with Cloudflare R2, Backblaze B2, MinIO, Wasabi, or AWS S3 cannot pool those buckets alongside OAuth drives.
2. **Silent Account Health Failures:** When an OAuth token expires/revokes or a provider API fails, `get_state` silently falls back to `0.00 GB / 15.00 GB` and `"Ready"`, hiding broken accounts and leaving them eligible for placement.
3. **Opaque Pool Composition:** Users see total used/free GB per account, but cannot see what file categories (Photos, Videos, Docs & Other) consume their pool.
4. **Missing Round-Robin Policy:** `PlacementEngine` supports *Most Available* and *Custom Priority*, but lacks *Round-Robin* distribution to spread consecutive uploads and rate-limit pressure evenly across accounts.

### Goals
- Add `ProviderKind::S3` (`S3Client`) supporting AWS S3, Cloudflare R2, MinIO, Backblaze B2, Wasabi, and custom S3 endpoints while preserving WinFsp mounting, DPAPI vault encryption, 20 MiB striping, and zero persistent disk cache.
- Surface per-account `healthy`, `last_error`, and `last_synced_unix` in the backend and UI, with concurrent background/on-demand quota refreshes (`> 5 min` staleness), automatic OAuth token renewal, and a 1-second `"Refreshing..."` indicator when `Refresh` is clicked.
- Use a `2×2` provider card grid in `Add Storage Provider` where cards are passive until the user selects a provider via `+ Connect`, and support non-blocking OAuth cancellation (`Cancel` aborts the loopback listener immediately).
- Deduplicate `open()` activity events and rename them from `"Streaming <path>"` to `"Accessed <path>"` (suppressing Windows Explorer thumbnail/EXIF multi-open bursts).
- Compute pooled storage breakdown (Photos, Videos, Docs & Other) in RAM from `InMemoryRoutingTable` using MIME type plus file-extension fallback (so S3 and Dropbox media classify accurately) with zero extra network calls.
- Add `RoutingMode::RoundRobin` alongside `MostAvailable` and `CustomPriority`, controlled via a 3-way selector in Settings (locked while mounted).

### Non-Goals
- Multi-user authentication, public share links, or an HTTP upload gateway (`9drive` server features).
- Replacing `InMemoryRoutingTable` with SQLite or MySQL.
- Subfolder isolation (`ucloud-fs/`) or Google Workspace PDF/XLSX export (deferred).

---

## 2. Technical Plan & Architecture

```mermaid
flowchart LR
    UI["Tauri 2 UI (App.tsx)"] -->|invoke| Tauri["src-tauri/src/main.rs"]
    Tauri -->|DPAPI| Vault["vault.enc (AccountCredentials)"]
    Tauri -->|JoinSet + refresh_lock| Quota["Quota & Health Sync"]
    Tauri -->|mount| Driver["UcloudFsDriver (WinFsp)"]
    Driver --> Table["InMemoryRoutingTable (+ storage_breakdown + prune_account)"]
    Driver --> Placement["PlacementEngine (MostAvailable | RoundRobin | CustomPriority)"]
    Driver --> Client["ProviderClient"]
    Client --> GDrive["GoogleDriveClient"]
    Client --> OneDrive["OneDriveClient"]
    Client --> Dropbox["DropboxClient"]
    Client --> S3["S3Client (SigV4 + reqwest + quick-xml)"]
```

### Component 1: S3-Compatible Storage Provider (`src/network/s3.rs`)
- **HTTP, SigV4 & XML:** Implement `S3Client` using `reqwest` + AWS SigV4 (`sha2`, `hmac`, `hex`) + `quick-xml` (no `aws-sdk-s3` bloat). Each S3 account instantiates its own `Arc<S3Client>` (holding its `S3Config`) inserted into `ProviderClient::Multi(map)`.
- **Multipart Upload & 5 MiB Part Minimum:**
  - `EphemeralWriteHandle` (`src/stream/write_spool.rs`) flushes single-account writes at `4 MiB` (`DEFAULT_FLUSH_THRESHOLD`), whereas S3 rejects any non-final `UploadPart` `< 5 MiB` (`EntityTooSmall`) and rejects 0-part `CompleteMultipartUpload`.
  - Fix: `S3Client` maintains `DashMap<String, S3UploadSession>` keyed by an opaque UUID `session_uri` (`s3-session://<uuid>`, avoiding delimiter collisions on S3 keys). Each session holds `bucket`, `key`, `upload_id: Option<String>`, `buffer: Vec<u8>`, and `parts: Vec<(u32, String)>` (`PartNumber`, `ETag`).
  - `upload_resumable_chunk_opt` / `upload_resumable_chunk` appends incoming bytes to `session.buffer` and flushes `UploadPart` (`CreateMultipartUpload` lazily on first flush) only when `buffer.len() >= 5 MiB` (leaving `< 5 MiB` for the final chunk).
  - On final commit (when `total_size` is known and reached, or final 0-byte flush after prior bytes): if `upload_id` is `None` (total `< 5 MiB` including 0-byte files), upload in one `PutObject` call; otherwise upload the remaining `buffer` as the final `UploadPart` (if non-empty) and call `CompleteMultipartUpload` with `parts`.
  - On write abort/drop (`WritePendingState`), call `AbortMultipartUpload` and remove the session so orphaned parts do not leak bucket storage.
- **All 12 `ProviderClient` Methods:**
  - `get_about`: Sums `used_bytes` via `ListObjectsV2` (used on initial add/hydration; see Component 2 for avoiding 5-minute background `ListObjectsV2` amplification). Returns `limit = s3_quota_bytes.unwrap_or(100 GiB)` (avoiding `hydrate_provider`'s `15 GiB` fallback).
  - `get_start_page_token`: Returns `Ok("s3-static".to_string())`.
  - `list_files_page`: Calls `ListObjectsV2` under `prefix` without `Delimiter`, synthesizing virtual folder `GoogleFileMetadata` entries for every intermediate path segment (even without trailing-`/` marker objects) and setting `parents` accurately for `hydrate_account_into_table`.
  - `get_file_metadata`: Calls `HeadObject` (or returns synthetic folder metadata for `/` marker keys).
  - `download_stream`: Calls `GetObject` with `Range: bytes=start-end` for `SharedBlockCache` random-access streaming.
  - `delete_file`: Calls `DeleteObject`.
  - `create_folder`: Emits a zero-byte `<key>/` marker via `PutObject`.
  - `rename_file`: Maps `add_parents = Some("root")` to `<prefix>/` and `None` to the object's current parent prefix; copies and deletes single objects via `CopyObject` (with URL-encoded `x-amz-copy-source` in `SignedHeaders`) + `DeleteObject`. For virtual folders, recursively copies/deletes all keys under the old prefix.
  - `list_changes`: Returns an empty `GoogleChangesList` (`sync_now` performs a single `ListObjectsV2` pass for S3 that updates `used_bytes` and prunes deleted S3 keys from `InMemoryRoutingTable`).
- **Vault & Exhaustive Matches:**
  - Add dedicated `#[serde(default)]` fields to `AccountCredentials` (`src/security/vault.rs`): `s3_endpoint`, `s3_region`, `s3_bucket`, `s3_prefix`, `s3_quota_bytes`, `s3_force_path_style`, `s3_access_key_id`, and `s3_secret_access_key` (redacted in `fmt::Debug`, zeroized on drop).
  - Add `ProviderKind::S3` arms to `src/security/oauth.rs` (error if OAuth endpoint requested), `src/main.rs` CLI, and `src-tauri/src/main.rs` (skipping OAuth refresh & `AccountTokenManager` for `S3`).

### Component 2: Per-Account Health, Error Status & Concurrent Quota Refresh
- **AccountInfo Extension:** Add `healthy: bool`, `last_error: Option<String>`, and `last_synced_unix: Option<u64>` to `AccountInfo` (`src-tauri/src/main.rs` & `ui/src/types.ts`).
- **Concurrency & Token Persistence:**
  - Use `tokio::task::JoinSet` (no `futures` crate) guarded by `refresh_lock: tokio::sync::Mutex<()>` on `AppState` so concurrent `get_state` / `refresh_accounts` calls deduplicate cleanly and never hold `std::sync::Mutex` across `.await`.
  - Extract a shared OAuth refresh helper used by both `refresh_account_statuses` and `mount_drive` (skipping `ProviderKind::S3`), collecting updated tokens and performing one `save_vault_creds` write after `JoinSet` completes.
  - **Avoid `ListObjectsV2` amplification:** When mounted, background 5-minute refreshes derive S3 `used_bytes` from `InMemoryRoutingTable` (for that account) instead of re-listing the whole bucket; manual `Refresh` / `Sync Now` runs a single `ListObjectsV2` pass.
- **Fault Isolation:**
  - `mount_drive` hydrates accounts concurrently, excludes failed accounts from `MountRuntime::account_ids` (failing only if 0 healthy accounts remain), and marks failed accounts `healthy = false` + `last_error` in `cached_accounts`.
  - `sync_now` isolates per-account errors (no `?` aborting subsequent healthy accounts), updates `PlacementEngine` account health, and surfaces failures on UI cards.

### Component 3: Storage Breakdown by File Type (`InMemoryRoutingTable`)
- Add `StorageBreakdown { photo_bytes: u64, video_bytes: u64, document_bytes: u64 }` and `InMemoryRoutingTable::storage_breakdown(&self) -> StorageBreakdown`.
- Classify active non-directory, non-warning-note inodes by `mime_type` first (`image/*`, `video/*`), falling back to file extension when `mime_type == "application/octet-stream"` (fixing Dropbox and S3 media, e.g., `.jpg/.jpeg/.png/.webp/.gif/.heic/.svg` -> Photos; `.mp4/.mkv/.mov/.avi/.webm/.m4v` -> Videos; else Docs & Other).
- Return `breakdown` in `TelemetrySnapshot` and render it inside `DriveView`'s **Unified Pool Capacity** card when mounted.

### Component 4: Round-Robin Upload Routing Policy
- Retain `priority_order: std::sync::RwLock<Option<Vec<String>>>` in `PlacementEngine` (`src/routing/placement.rs`) and add `routing_mode: std::sync::RwLock<RoutingMode>` (`MostAvailable` | `RoundRobin` | `CustomPriority`), `round_robin_cursor: AtomicUsize`, and `healthy: AtomicBool` on `AccountQuota`.
- Add explicit `is_overwrite: bool` (or `AffinityKind`) to `resolve_placement_with_affinity`:
  - Overwrite affinity (`is_overwrite == true`) always runs in Tier 1a.
  - Folder affinity runs in Tier 1a **only** when `routing_mode == MostAvailable`.
  - In `RoundRobin`, sort healthy candidates deterministically by `account_id`, rotate by `cursor % len`, and advance `round_robin_cursor` to `(chosen_idx + 1) % len` (preventing head-of-line skew when an earlier account is full).
  - In `CustomPriority`, sort by `priority_order` (falling back to free-space descending if `priority_order` is `None`/empty).
- Replace the `SettingsView` priority toggle with a 3-way **Upload Routing Policy** selector (`Most Free` | `Round-Robin` | `Custom Priority`), locked while mounted (`disabled={props.isMounted}`).

### Component 5: Accounts UX, Cancellable OAuth, Refresh Indicator & Activity Deduplication
- **Passive `2×2` Provider Grid (`ui/src/App.tsx`):**
  - Change `Add Storage Provider` from `grid-cols-3` to `grid-cols-2` (`Google Drive`, `OneDrive`, `Dropbox`, `S3 Storage`).
  - Convert the `Add Storage Provider` cards from `<button>` to non-interactive `<div>` tiles (no `cursor-pointer`), and update the empty-state copy to direct users to `+ Connect`.
  - Disable `+ Connect` (`disabled={props.addBusy}`) while an auth flow is in progress so `addProvider` cannot be mutated mid-flight; only selecting a provider in the `+ Connect` modal opens the auth form below.
- **Cancellable OAuth Across Full Flow (`src-tauri/src/main.rs`, `ui/src/App.tsx`):**
  - Store `oauth_cancel: std::sync::Mutex<Option<(u64, tokio::sync::watch::Sender<bool>)>>` on `AppState` (tagged with a monotonic `u64` attempt ID so an older unwinding `add_account` never clears a newer attempt's sender).
  - In `add_account`, `tokio::select!` against `cancel_rx.changed()` across **both** `capture_loopback_code(...)` and the post-code `exchange_code_for_tokens` + `pc.get_about` phase, plus a final check before `save_vault_creds` (and drop the `TcpListener` immediately on cancel).
  - Add `cancel_oauth` Tauri command; keep `Cancel` enabled while `addBusy` is true. In `handleAddAccount`, guard state resets with an attempt counter and suppress `setErrorBanner` on `"Authentication cancelled"`.
- **`Refreshing...` 1-Second Indicator (`ui/src/App.tsx`):**
  - Add `refreshBusy` state (`disabled={refreshBusy}` on `Refresh`, `try ... finally { setRefreshBusy(false) }`).
  - Clicking `Refresh` runs `Promise.all([(async () => { await invoke("refresh_accounts"); await refreshState(); })(), minDelay(1000)])` sequentially so `get_state()` always reads updated `cached_accounts`, while showing a subtle `"Refreshing..."` badge in the Accounts header for at least `1000 ms`.
- **Deduplicated `Accessed <path>` Activity (`src/vfs/driver.rs`):**
  - Change `open()` activity text from `"Streaming {path}"` to `"Accessed {path}"` (only on successful `ReadShared` opens).
  - Add `recent_access_events: DashMap<u64, std::time::Instant>` and `last_access_prune: std::sync::Mutex<std::time::Instant>` on `UcloudFsDriver`. Check/update `entry(ino)` atomically against a `15s` cooldown, drop the `entry` guard **before** calling `retain` (avoiding `DashMap` shard deadlock), gate pruning on `len() > 256` and `15s` since last prune (avoiding $O(N^2)$ scans), and clear `recent_access_events` inside `purge_all_caches()`.

---

## 3. Alternatives Considered

1. **Full `aws-sdk-s3` crate vs. `reqwest` + SigV4 + `quick-xml`**
   - *Rejected `aws-sdk-s3`*: Adds 80+ crates and heavy Windows GNU compile/link times while duplicating `reqwest` + `MultiTierLimiter`.
2. **Raising `EphemeralWriteHandle` flush threshold globally vs. buffering `< 5 MiB` inside `S3Client`**
   - *Rejected global threshold bump*: Changing `DEFAULT_FLUSH_THRESHOLD` from `4 MiB` would increase RAM pressure for Google Drive, OneDrive, and Dropbox. Buffering inside `S3Client` keeps other providers untouched.
3. **MIME-only `StorageBreakdown` vs. MIME + extension fallback**
   - *Rejected MIME-only*: Dropbox hardcodes `"application/octet-stream"` and S3 `ListObjectsV2` omits `Content-Type`, which would count all S3/Dropbox media as documents.

---

## 4. Detailed Implementation Plan

1. **`Cargo.toml`**: Add `hmac = "0.12"`, `hex = "0.4"`, and `quick-xml = "0.37"`.
2. **`src/network/s3.rs` [NEW]**: Implement `S3Config`, SigV4 canonical signer (including sorted query strings and `x-amz-copy-source`), `quick-xml` parsers, `S3UploadSession` (`DashMap` + 5 MiB buffering + `AbortMultipartUpload`), and all 12 `ProviderClient` methods + `wiremock` unit tests.
3. **`src/network/provider.rs` & `src/network/mod.rs`**: Add `ProviderKind::S3` and `ProviderClient::S3(Arc<S3Client>)`.
4. **`src/security/vault.rs` & `src/security/oauth.rs`**: Add optional `s3_*` fields to `AccountCredentials` (with `Debug` redaction and `ZeroizeOnDrop`), and handle `ProviderKind::S3` in `provider_oauth_endpoints`.
5. **`src/routing/table.rs`**: Add `StorageBreakdown`, `storage_breakdown(&self)` (MIME + extension fallback), `prune_account_missing_keys(&self, account_id, &HashSet<String>)`, and `account_used_bytes(&self, account_id)` + unit tests.
6. **`src/routing/placement.rs`**: Add `RoutingMode`, `round_robin_cursor`, `AccountQuota::healthy`, explicit overwrite vs. folder affinity parameter, and `RoundRobin` unit tests.
7. **`src/vfs/driver.rs` & `src/main.rs`**: Update `create` affinity call sites for `RoutingMode` + `is_overwrite`, abort S3 multipart sessions if uncommitted `WritePendingState` is dropped, rename `"Streaming {path}"` to `"Accessed {path}"` with `15s` per-inode cooldown (`recent_access_events: DashMap<u64, Instant>`), and add `ProviderKind::S3` match arms in CLI `src/main.rs`.
8. **`src-tauri/src/main.rs`**: Add `AccountInfo` health fields, `refresh_lock` + `JoinSet` `refresh_account_statuses`, single `save_vault_creds` update, `add_s3_account`, `refresh_accounts`, and `cancel_oauth` commands, `oauth_cancel_tx` `tokio::select!` cancellation in `add_account`, concurrent `mount_drive` hydration with unhealthy-account isolation, single-pass S3 `sync_now` reconciliation, and `breakdown` in `TelemetrySnapshot`.
9. **`ui/src/types.ts`, `ui/src/assets/provider-s3.svg` [NEW] & `ui/src/App.tsx`**: Add `S3` provider form & picker entry, `2×2` passive provider grid (only `+ Connect` modal opens the auth form), non-blocking `Cancel` during OAuth, `1s` `"Refreshing..."` top indicator on `Refresh`, health/error badges on account cards, `Photos · Videos · Docs & Other` breakdown on Drive page, and 3-way `Upload Routing Policy` selector in Settings (locked while mounted).

### Verification Plan
- `cargo test -p ucloud-fs` (all existing 84 tests + new `S3Client` `wiremock`, `StorageBreakdown`, `prune_account_missing_keys`, and `RoutingMode::RoundRobin` tests).
- `npm --prefix ui run build`, `cargo check --workspace`, and `cargo build --release --workspace`.
