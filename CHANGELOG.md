# Changelog

All notable changes to `ucloud-fs` are documented in this file.

## [3.0.1] - 2026-11-30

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
