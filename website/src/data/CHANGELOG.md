# Changelog

All notable changes to `UcloudFS` are documented in this file.

## [3.1.0] - 2026-12-06

### Added
- **Deferred Materialization & Single-Shot Upload Fast Path (`src/vfs/driver.rs`, `src/network/`):** Small files (`<= 4 MB` RAM-accounted under `MemoryBackpressureValve`) defer cloud session initiation until `cleanup()`, capture Windows `modifiedTime` via `set_basic_info_cb`, and upload in **1 HTTP request** via `ProviderClient::upload_single_shot` (Google Drive `multipart/related`, OneDrive `PUT /content`, Dropbox `/2/files/upload`, S3 `PutObject`). Pending handles deleted before `close()` drop with **0 API calls**; concurrent `mkdir` calls are deduplicated via `DashMap + Notify`.
- **3-Stage `MutationCoalescer` & Native Batch Deletes (`src/routing/coalescer.rs`, `src/network/`):** Added an `mpsc`-backed coalescing actor with 350 ms idle / 1.5 s max latency / 500-item flush triggers, per-account folder collapse (`InMemoryRoutingTable::has_account_entries_under`), `DeltaSyncEngine` delete-tombstone self-echo protection, and native `ProviderClient::delete_batch` for Google Drive (`/batch/drive/v3`, 100/call), OneDrive (`$batch`, 20/call), Dropbox (`delete_batch`, 1,000/call), and S3 (`POST /?delete` XML with `Content-MD5`, 1,000/call).
- **Split Read/Write `MultiTierLimiter` with AIMD & Shared Cooldown (`src/network/limiter.rs`):** Separated high-concurrency Read buckets from conservative per-provider Mutation buckets, added lock-free `cooldown_until_ms` / `mutation_cooldown_until_ms`, AIMD mutation rate halving on `429` / `403 userRateLimitExceeded`, and strict Google `403` `reason` classification.
- **Backpressure-Aware Spillover (`src/routing/placement.rs`):** Added cooldown and queue-depth spillover in `PlacementEngine` (enabled by default for `MostAvailable`, opt-in for `CustomPriority`).
- **Non-Blocking Cancellable Mount & Live Coalescer Telemetry (`src-tauri/src/main.rs`, `ui/src/`):** Released `state.mount` lock during hydration (`MountAttempt`, `cancel_mount`, 2s quit timeout, `WinFspMountGuard` coalescer drain), exposed `pending_uploads`, `pending_deletes`, and `throttled_accounts` to `Activity` and `TrayFlyout`, and replaced the connecting progress bar with the zero-dependency `dither` 3×3 grid loader (`ui/src/Spinner.tsx`).
- **Argon2id + ChaCha20-Poly1305 Developer Unlock (`src/security/vault.rs`, `src/security/oauth.rs`, `src/main.rs`):** Sealed developer OAuth credentials with `Argon2id` + `ChaCha20-Poly1305` (`unlock_superuser_google_oauth`), added CLI `--superuser` / `UCLOUD_SUPERUSER` support, and added GUI **Developer Unlock** + `"How to generate Client Id and Client Secret?"` guide link.
- **Redesigned Auth Success Screen, Feedback & Community Links (`src/security/oauth.rs`, `ui/src/App.tsx`):** Added `#000000` minimal loopback auth success HTML, **Feedback** (`submit_feedback` + 1-click `ucloudfs@gmail.com` copy) above **Reset App Data** in Settings, `★ Star on GitHub` highlighted text in the Drive card, and `Become a contributor` at the bottom of the Drive page.

---

## [3.0.4] - 2026-12-04

### Added
- **3-Step First-Run Onboarding Wizard (`ui/src/App.tsx`, `src-tauri/src/main.rs`):** Replaced the single-card Welcome modal with a 3-step Setup Wizard (`1. WinFsp & Dependencies` with live `check_dependencies` + **Download WinFsp** / **Download WebView2** buttons via `open_external_url`, `2. Connect Accounts`, `3. Pick Drive Letter`), gated on `ucloud_welcomed_v3` and reopenable from `?` Help.
- **`380×500` System Tray Flyout & Single-Instance Lock (`ui/src/TrayFlyout.tsx`, `src-tauri/src/main.rs`):** Added a dedicated `"tray"` window (`index.html?view=tray`) with DPI-scaled work-area positioning, 250ms blur-hide debounce, persistent `app.manage(tray_handle)`, always-hide-to-tray on `"main"` close, and a Windows Named Pipe single-instance lock (`\\.\pipe\ucloud-fs-desktop-wakeup`).
- **Settings Factory Reset (`ui/src/App.tsx`, `src-tauri/src/main.rs`):** Added **Settings → Format & Reset App** (`reset_app_data`) with confirmation modal to unmount, erase `vault.enc` + saved credential JSONs (preserving `.env`), clear `ucloud_*` `localStorage`, and relaunch Step 1 of the Setup Wizard.
- **Auto-Open Explorer & Copy Activity Log (`ui/src/App.tsx`, `ui/src/TrayFlyout.tsx`):** Added **Auto-Open Explorer on Mount** toggle in Settings (`ucloud_auto_open_explorer`) and a **Copy Log** button in the Activity tab.
- **Standalone MSVC Build & CI Workflow (`.cargo/config.toml`, `src-tauri/build.rs`, `.github/workflows/release.yml`):** Migrated default target to `x86_64-pc-windows-msvc` with `static_vcruntime` so `WebView2LoaderStatic.lib` and `libvcruntime` link statically into `ucloud-fs-desktop.exe` (zero external DLLs).

### Changed
- **Per-Provider Remember Me (`ui/src/App.tsx`):** Fixed `handleAddAccount` clearing OAuth credentials after login when `rememberOAuth` is checked, and stored credentials per-provider (`GoogleDrive`, `OneDrive`, `Dropbox`) under `ucloud_oauth_saved`.
- **Visual Branding (`ui/`, `src-tauri/`, `src/main.rs`):** Updated user-facing titles, tray tooltip/quit label, UI headings, and CLI banners/usage strings to **`UcloudFS`**.

---

## [3.0.1] - 2026-12-04

### Added
- **First-Launch Welcome & `?` Help Guide (`ui/src/App.tsx`):** Added an onboarding Welcome modal on first launch (`ucloud_welcomed`) and a titlebar `?` Help modal documenting core workflows and CLI-only capabilities (`UCLOUD_PASSPHRASE` Argon2id + ChaCha20-Poly1305 vault, `mount --auto-chunk`, and direct CLI commands).
- **Figma App & System Tray Icon (`src-tauri/icons/`, `src-tauri/tauri.conf.json`, `src-tauri/src/main.rs`):** Rendered `logo-mark.svg` onto a `#141416` rounded backdrop into multi-size `icon.ico` and `icon.png`, wired `bundle.icon`, and attached `app.default_window_icon()` to `TrayIconBuilder`.

### Changed
- **Activity Access Filtering (`src/vfs/driver.rs`):** Moved `Accessed <path>` emission from `open()` to `read()` with a `> 64 KiB` (or EOF for smaller files) read-threshold filter so Explorer folder scans and thumbnail probes no longer flood Activity.
- **Mount-Time Account Guard (`src-tauri/src/main.rs`, `ui/src/App.tsx`):** Blocked linking new OAuth or S3 accounts while the drive is mounted (`ensure_unmounted`) and updated `+ Connect` to show a `"Disconnect Drive to Add Accounts"` modal with `Go to Drive`.
- **Settings & Pool Bar Polish (`ui/src/App.tsx`):** Converted Upload Routing Policy to a `<select>` dropdown (`disabled` while mounted) and added a minimum visible width (`6px` / `2px`) to non-empty drives in the Unified Pool Capacity bar.

---

## [3.0.0] - 2026-11-30

### Added
- **S3-Compatible Storage Provider (`src/network/s3.rs`):** Added `ProviderKind::S3` and `S3Client` using `reqwest`, AWS SigV4 (`hmac`, `sha2`, `hex`), and `quick-xml` for AWS S3, Cloudflare R2, MinIO, Backblaze B2, Wasabi, and custom endpoints. Includes `< 5 MiB` in-session multipart buffering, `AbortMultipartUpload` cleanup, virtual folder prefix synthesis, and single-pass `sync_now` pruning (`InMemoryRoutingTable::prune_account_missing_keys`).
- **Per-Account Health & Concurrent Quota Refresh (`src-tauri/src/main.rs`):** Added `healthy`, `last_error`, and `last_synced_unix` to `AccountInfo`, concurrent `JoinSet` refreshes with `refresh_lock` serialization, OAuth token renewal, and unhealthy-account isolation in `mount_drive`, `sync_now`, and `PlacementEngine`.
- **Storage Breakdown by File Type (`src/routing/table.rs`, `ui/src/App.tsx`):** Added `InMemoryRoutingTable::storage_breakdown()` with MIME type + extension fallback (`Photos`, `Videos`, `Docs & Other`), displayed inside Drive's Unified Pool Capacity card.
- **Round-Robin Upload Routing (`src/routing/placement.rs`, `ui/src/App.tsx`):** Added `RoutingMode` (`MostAvailable` | `RoundRobin` | `CustomPriority`), `round_robin_cursor` fairness across skipped full accounts, and a 3-way **Upload Routing Policy** selector in Settings (locked while mounted).
- **Cancellable OAuth, Passive Provider Grid & Refresh Indicator (`src-tauri/src/main.rs`, `ui/src/App.tsx`):** Converted `Add Storage Provider` to a passive `2×2` `<div>` grid (opened only via `+ Connect`), added `cancel_oauth` (`watch::Sender<bool>`) across loopback and token/profile fetches, and added a `1000 ms` `"Refreshing..."` indicator on `Refresh`.
- **Activity Feed & Live RAM Buffer (`src/vfs/driver.rs`, `src-tauri/src/main.rs`):** Added `AppState` 100-entry `events` ring buffer, `EventSink`, `15s`-cooldown deduplicated `"Accessed <path>"` logging on `ReadShared` opens, and `UcloudFsDriver::cached_ram_bytes()` combining `SharedBlockCache` + `MemoryBackpressureValve`.

### Changed
- Replaced the pure-Rust `egui` (`src/gui/`, `eframe`) interface with a **Tauri 2 + React + Tailwind CSS v4** Command Deck (`src-tauri/`, `ui/`) matching the Windows 11 Command Deck design.
- Built `ucloud-fs-desktop` with `custom-protocol` enabled by default so `ui/dist` is embedded directly into the release executable.

### Fixed
- Fixed `PlacementEngine::resolve_placement_with_affinity` `max_single_free` calculation when custom priority ordering is active.
- Skipped `*.ucloud_manifest.json` files in `DeltaSyncEngine::apply_changes` and wired `SharedBlockCache` inode invalidation on remote edits/deletes.

---

## [2.0.0] - 2026-11-28

### Added
- Multi-cloud `ProviderClient` enum dispatch supporting **Google Drive**, **OneDrive**, and **Dropbox**.
- `20 MiB` (`20,971,520` bytes) LCM-aligned chunk sizing and opt-in Tier 2 cross-account striping (`*.ucloud_manifest.json`).

---

## [1.0.0] - 2026-11-27

### Added
- Initial WinFsp virtual filesystem driver (`UcloudFsDriver`), `InMemoryRoutingTable`, `SharedBlockCache`, `MemoryBackpressureValve`, `DeltaSyncEngine`, and `Argon2id` + `ChaCha20-Poly1305` encrypted vault.
