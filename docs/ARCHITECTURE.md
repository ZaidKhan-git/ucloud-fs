# UcloudFS v3.1.0 Architecture

## 1. High-Level Overview

`UcloudFS` is structured as a Cargo workspace with two crates and an embedded frontend (`x86_64-pc-windows-msvc` with static `WebView2LoaderStatic.lib` and `static_vcruntime` for zero external runtime DLLs):
- **`ucloud-fs` (`src/`)**: Core VFS library and CLI binary (`ucloud-fs.exe`). Owns WinFsp callbacks, in-memory routing, placement policies, streaming caches, encryption, and cloud provider clients.
- **`ucloud-fs-desktop` (`src-tauri/` + `ui/`)**: Tauri 2 desktop shell (`ucloud-fs-desktop.exe`) embedding the React + Vite + Tailwind CSS v4 Command Deck (`ui/dist`) via `custom-protocol`, with custom Figma app/tray icons (`src-tauri/icons/icon.ico`, `icon.png`), a `380×500` System Tray Flyout (`TrayFlyout.tsx` at `?view=tray`), a Windows Named Pipe single-instance lock (`\\.\pipe\ucloud-fs-desktop-wakeup`), and a 3-step Onboarding Wizard / `?` Help modal.

```mermaid
flowchart TB
    subgraph UI["Tauri 2 Command Deck (ui/src/App.tsx)"]
        DriveTab["Drive Tab (Mount, Sync Now, Pool Priority, Breakdown)"]
        AccountsTab["Accounts Tab (+ Connect Modal, Health, OAuth/S3)"]
        ActivityTab["Activity Tab (Ring Buffer, Live RAM Bar)"]
        SettingsTab["Settings Tab (Theme, Striping, Routing Mode)"]
    end

    subgraph Backend["Tauri Backend (src-tauri/src/main.rs)"]
        AppState["AppState (MountRuntime, cached_accounts, events, refresh_lock, oauth_cancel)"]
        Tray["Native System Tray (Show / Quit)"]
    end

    subgraph Core["ucloud-fs Core (src/)"]
        WinFsp["WinFspMountGuard (src/vfs/driver_winfsp.rs)"]
        Driver["UcloudFsDriver + SharedBlockCache (src/vfs/driver.rs)"]
        Table["InMemoryRoutingTable (src/routing/table.rs)"]
        Placement["PlacementEngine (src/routing/placement.rs)"]
        Sync["DeltaSyncEngine (src/routing/sync.rs)"]
        Vault["DPAPI / Argon2id Vault (src/security/vault.rs)"]
        Providers["ProviderClient (src/network/provider.rs)"]
    end

    UI -->|invoke| Backend
    Backend --> Vault
    Backend --> WinFsp
    WinFsp --> Driver
    Driver --> Table
    Driver --> Placement
    Driver --> Sync
    Driver --> Providers
```

---

## 2. Core Subsystems

### 2.1 Virtual Filesystem & Memory Management (`src/vfs/`, `src/stream/`)
- **`UcloudFsDriver` (`src/vfs/driver.rs`)**: Translates WinFsp IRPs (`open`, `read`, `create`, `write`, `set_basic_info`, `cleanup`, `rename`, `delete`, `create_directory`) into lock-free async operations without writing files to local disk.
- **`MutationCoalescer` (`src/routing/coalescer.rs`)**: Background `mpsc` actor owned by `UcloudFsDriver` providing write-behind micro-coalescing (`<= 4 MB` RAM-accounted single-shot uploads via `ProviderClient::upload_single_shot`), path barriers on `create`/`open`/`get_file_info`/`rename`, per-account folder collapse (`InMemoryRoutingTable::has_account_entries_under`), and native `ProviderClient::delete_batch` dispatch with `WinFspMountGuard` / `stop_mount` drain.
- **`SharedBlockCache` + `MemoryBackpressureValve` (`src/stream/backpressure.rs`)**: Caches `512 KB` read blocks in RAM with paced 16-block readahead under a `150 MB` global ceiling (`DEFAULT_MAX_CEILING_BYTES`). `UcloudFsDriver::cached_ram_bytes()` reports `shared_block_cache.cached_bytes() + valve.current_usage()` to the Activity telemetry bar.
- **Activity Deduplication**: `UcloudFsDriver::read()` calls `emit_access_event` only when `should_emit_read_access(offset, len, source.file_size)` is true (`> 64 KiB` read, or EOF for files `<= 64 KiB`), with a `15s` per-inode cooldown (`recent_access_events`) so Explorer directory scans and thumbnail probes do not flood the `100`-entry `AppState.events` ring buffer.

### 2.2 Multi-Cloud Dispatch & S3 Integration (`src/network/`)
- **`ProviderClient` (`src/network/provider.rs`)**: Static-dispatch enum (`GoogleDrive`, `OneDrive`, `Dropbox`, `S3`, `Multi`) sharing split Read/Write `MultiTierLimiter` rate limiting (`src/network/limiter.rs`) with AIMD mutation pacing, lock-free `cooldown_until_ms`, and Google `403` `reason` classification.
- **`S3Client` (`src/network/s3.rs`)**:
  - Uses `reqwest`, AWS SigV4 (`hmac`, `sha2`, `hex`), and `quick-xml` (no `aws-sdk-s3` dependency).
  - Buffers `< 5 MiB` inside `S3UploadSession` (`DashMap` keyed by `s3-session://<uuid>`) so `EphemeralWriteHandle`'s `4 MiB` flushes satisfy S3's `5 MiB` minimum `UploadPart` requirement; files `< 5 MiB` (including 0-byte files) commit via a single `PutObject`.
  - Synthesizes virtual folder hierarchies in `list_files_page` from object key prefixes and supports recursive folder prefix renames.

### 2.3 Upload Routing & Striping (`src/routing/placement.rs`)
- **Tier 1a (Overwrite / Folder Affinity)**: Overwriting an existing file always routes to the file's current account. Folder affinity applies only in `RoutingMode::MostAvailable`.
- **Tier 1b (`RoutingMode`)**:
  - `MostAvailable` (default): Selects the healthy account with maximum `effective_free_bytes()`.
  - `RoundRobin`: Rotates through healthy accounts sorted by `account_id` and advances `round_robin_cursor` to `(chosen_offset + 1) % len` when an earlier account is full.
  - `CustomPriority`: Uses the user-defined `priority_order` (appending unlisted accounts sorted by free space).
- **Tier 2 (Opt-In Striping)**: Splits oversized files into `20 MiB` (`20,971,520` bytes) chunks across accounts with a `.ucloud_manifest.json` index.

### 2.4 Sync, Health & Security (`src/routing/sync.rs`, `src/security/`, `src-tauri/src/main.rs`)
- **Delta Sync & S3 Reconciliation**:
  - OAuth providers poll `changes.list` via `DeltaSyncEngine` (serialized per-account via `poll_locks`, skipping `*.ucloud_manifest.json`, preserving `open_handles` and `30s` `SELF_ECHO_TTL`, and invalidating `SharedBlockCache` on remote edits/deletes).
  - S3 accounts reconcile on `Sync Now` via a single `ListObjectsV2` pass that updates `used_bytes` and prunes deleted keys (`InMemoryRoutingTable::prune_account_missing_keys`).
- **Account Health & Concurrent Refresh**: `refresh_account_statuses` runs under `refresh_lock` using `tokio::task::JoinSet`, renews expiring OAuth tokens in a single `save_vault_creds` write, and tracks `healthy`, `last_error`, and `last_synced_unix` per account.
- **Credential Vault & OAuth Loading (`src/security/vault.rs`, `src/security/oauth.rs`)**: Desktop GUI encrypts `vault.enc` with Windows DPAPI (`UCLOUD_DPAPI_V1:`); CLI supports DPAPI (`UCLOUD_DPAPI_V1\0`) or `Argon2id` + `ChaCha20-Poly1305` (`UCLOUD_PASSPHRASE`) with `ZeroizeOnDrop`. Account linking (`add_account`, `add_s3_account`) is guarded by `ensure_unmounted` while mounted. Users bring their own OAuth credentials (or maintainers use `Argon2id` + `ChaCha20-Poly1305` sealed `unlock_superuser_google_oauth` via GUI Developer Unlock / CLI `--superuser`), and OAuth/mount flows can be cancelled mid-flight via `cancel_oauth` / `cancel_mount` (`watch::Sender<bool>`).
