# Software Requirements Document (SRD): `UcloudFS`

**Version:** 3.1.0  
**Date:** 2026-12-06  
**Status:** v3.1.0 Released (Standalone MSVC CLI + Tauri 2 Command Deck)

---

## 1. Purpose & Scope

This Software Requirements Document (SRD) defines the functional, architectural, security, and non-functional requirements for **`ucloud-fs`** — a Rust Unified Cloud Virtual Filesystem (VFS) engine, CLI (`ucloud-fs.exe`), and **Tauri 2 + React** desktop application (`ucloud-fs-desktop.exe`).

It serves two purposes:
1. **Formalize the v3.0.1 Baseline (Implemented):** Document the WinFsp VFS driver, multi-cloud & S3-compatible provider pool, streaming & backpressure engine, routing policies, encrypted credential vaults, and Windows 11 Command Deck GUI.
2. **Specify Future Scope (v3.1+):** Capture planned cross-platform FUSE support, Windows MSI/NSIS packaging, and opt-in offline pinning.

---

## 2. Product Vision & Target Users

### 2.1 Vision
`ucloud-fs` unifies multiple cloud storage accounts across providers into a single local virtual drive (default `X:`) with **zero persistent disk caching** by default, sub-second progressive media streaming, and transparent capacity pooling.

### 2.2 Target Personas
- **Power Users & Developers (`ucloud-fs.exe` CLI):** Scriptable CLI (`login`, `add-account`, `status`, `mount --auto-chunk`, `set-credentials`, `test-live`, `remove-account`, `prune-accounts`, `clear-accounts`), BYOC OAuth or `.env` credentials, and optional `Argon2id + ChaCha20-Poly1305` passphrase vaults (`UCLOUD_PASSPHRASE`).
- **Desktop Users (`ucloud-fs-desktop.exe` Command Deck):** Frameless Tauri 2 + React UI with first-launch Welcome & `?` Help modals, 1-click OAuth & S3 bucket setup, System Tray integration, live Unified Pool Capacity bar, Activity telemetry, and Drive mounting without using a terminal.

### 2.3 Core Design Principles
1. **Zero Persistent Disk Cache (Default Invariant):** File contents stream directly through RAM (`MemoryBackpressureValve`), leaving no unencrypted temp files on the user's SSD.
2. **Deadlock-Free Concurrency:** Strict separation between synchronous OS filesystem callbacks (WinFsp) and asynchronous Tokio network I/O; no blocking I/O or `.await` across lock guards.
3. **FFI & Production Panic Containment:** No panics may cross the WinFsp C FFI boundary; all errors map deterministically to `VfsError` and Windows/POSIX status codes.
4. **Static-Dispatch Extensibility:** `ProviderClient` (`src/network/provider.rs`) unifies Google Drive, OneDrive, Dropbox, and S3-compatible object storage while sharing `MultiTierLimiter`, `InMemoryRoutingTable`, and `UcloudFsDriver` between CLI and Desktop.

---

## 3. System Architecture Overview

```
┌──────────────────────────────────────────────────────────────────────┐
│                     Presentation & Control Layer                     │
│  Tauri 2 + React Command Deck (src-tauri/, ui/)  │  CLI (src/main.rs)│
│  + System Tray + Welcome/Help Modals             │                   │
└───────────────────────────────┬──────────────────┴─────────┬─────────┘
                                │ Tauri IPC                  │ Direct
┌───────────────────────────────▼────────────────────────────▼─────────┐
│                         ucloud-fs Core (src/)                        │
│                                                                      │
│  ┌──────────────────────┐   ┌──────────────────────────────────────┐ │
│  │  VFS Layer (src/vfs) │   │      Routing & Sync (src/routing)    │ │
│  │  - WinFsp Driver     │◄─►│  - InMemoryRoutingTable (VirtualInode│ │
│  │  - UcloudFsDriver    │   │  - PlacementEngine & RoutingMode     │ │
│  │  - Noise Filtering   │   │  - OversizedFileChunker (20 MiB)     │ │
│  └──────────┬───────────┘   │  - DeltaSyncEngine + S3 Prune        │ │
│             │               └──────────────────┬───────────────────┘ │
│  ┌──────────▼───────────┐   ┌──────────────────▼───────────────────┐ │
│  │ Streaming (src/stream│   │     Security & Vault (src/security)  │ │
│  │  - SharedBlockCache  │   │  - OAuth PKCE Loopback + .env Loader │ │
│  │  - EphemeralRead/Wrt │   │  - Argon2id + ChaCha20-Poly1305 (CLI)│ │
│  │  - MemoryBackpressure│   │  - Windows DPAPI (GUI) + SessionCtrl │ │
│  └──────────┬───────────┘   └──────────────────┬───────────────────┘ │
│             │                                  │                     │
│  ┌──────────▼──────────────────────────────────▼───────────────────┐ │
│  │             Provider Abstraction Layer (src/network)            │ │
│  │  - MultiTierLimiter (Per-Account & Global Quota/Concurrency)    │ │
│  │  - ProviderClient -> GoogleDrive | OneDrive | Dropbox | S3      │ │
│  └─────────────────────────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────────────────────────┘
```

### 3.1 Platform Scope
- **v3.0.1 (Current):** Windows 10 / Windows 11 (64-bit `x86_64`), backed by WinFsp (v2.0+) and Microsoft Edge WebView2.
- **Future Scope (v3.1+):** Cross-platform FUSE support for macOS (macFUSE/FUSE-T) and Linux (`fuser`), enabled by keeping OS callbacks isolated behind `UcloudFsDriver`.

---

## 4. Functional Requirements

Requirements are tagged as **`[v3.0.1 Implemented]`** or **`[Future Scope]`**.

### FR-1: Authentication & Credential Management
- **FR-1.1 `[v3.0.1 Implemented]` OAuth 2.0 PKCE Loopback & Cancellation:** Authenticate Google Drive, OneDrive, and Dropbox accounts via local loopback HTTP listener and system browser, with mid-flight cancellation (`cancel_oauth`) in the GUI.
- **FR-1.2 `[v3.1.0 Implemented]` BYOC Credentials & Sealed Developer Unlock:** Accept custom Client ID / Client Secret in the UI and CLI (`login`, `set-credentials`), with optional `Argon2id` + `ChaCha20-Poly1305` sealed maintainer credentials (`unlock_superuser_google_oauth` via GUI **Developer Unlock** or CLI `--superuser`). No plaintext OAuth secrets are stored in public source.
- **FR-1.3 `[v3.0.1 Implemented]` S3-Compatible Storage Linking:** Connect AWS S3, Cloudflare R2, MinIO, Backblaze B2, Wasabi, and custom S3 endpoints from the Command Deck (`add_s3_account`) using SigV4 signing (`S3Client`).
- **FR-1.4 `[v3.0.1 Implemented]` Mount-Time Account Linking Guard:** Prevent adding new OAuth or S3 accounts while the drive is mounted (`ensure_unmounted` in backend; `"Disconnect Drive to Add Accounts"` modal with `Go to Drive` in UI).
- **FR-1.5 `[v3.0.1 Implemented]` Account Health & Concurrent Refresh:** Refresh account quotas and OAuth tokens concurrently (`JoinSet` under `refresh_lock`), surfacing `healthy`, `last_error`, and `last_synced_unix` per account and isolating unhealthy accounts during mounts/syncs.

### FR-2: Virtual Filesystem & Windows Explorer Integration
- **FR-2.1 `[v3.0.1 Implemented]` Native Drive Mounting:** Mount the unified pool onto a configurable Windows drive letter (default `X:`) with customizable volume label.
- **FR-2.2 `[v3.0.1 Implemented]` Standard File Operations:** Support directory enumeration, metadata lookup, sequential/random reads, creates, overwrites, appends, renames, moves, and deletes.
- **FR-2.3 `[v3.0.1 Implemented]` OS Noise Filtering:** Filter Windows/Explorer/shell noise files (`desktop.ini`, `Thumbs.db`) from polluting remote cloud accounts.
- **FR-2.4 `[v3.0.1 Implemented]` Cloud-Native Document Shortcuts:** Represent Google Docs/Sheets/Slides as `.url` shortcuts that open in the default browser.

### FR-3: Multi-Cloud Storage Pooling, Routing & Disambiguation
- **FR-3.1 `[v3.0.1 Implemented]` Unified Namespace & Directory Merging:** Merge directories across all linked accounts (Google Drive, OneDrive, Dropbox, S3) into a single coherent directory tree in `InMemoryRoutingTable`.
- **FR-3.2 `[v3.0.1 Implemented]` Collision Disambiguation:** Deterministically disambiguate files with identical names across accounts while preserving case-insensitive Windows lookup.
- **FR-3.3 `[v3.0.1 Implemented]` Three Upload Routing Policies (`RoutingMode`):**
  - `MostAvailable` (Default): Routes to the healthy account with the largest effective free space (preserving parent-folder affinity).
  - `RoundRobin`: Rotates evenly across healthy accounts via `round_robin_cursor`.
  - `CustomPriority`: Respects user-defined drag-and-drop account ordering on the Drive tab (locked while mounted).
- **FR-3.4 `[v3.0.1 Implemented]` Storage Breakdown:** Compute `Photos`, `Videos`, and `Docs & Other` usage breakdown in RAM (`storage_breakdown()`) and display it in the Unified Pool Capacity card.

### FR-4: File Chunking & Cross-Provider Striping
- **FR-4.1 `[v3.0.1 Implemented]` 20 MiB Aligned Chunking:** `OversizedFileChunker` splits striped files into `20 MiB` (`20,971,520` bytes) chunks across accounts using `*.ucloud_manifest.json`.
- **FR-4.2 `[v3.0.1 Implemented]` Opt-In Striping Toggle & Portability Prompt:** Multi-account striping is disabled by default; when enabled and a file exceeds single-account capacity, `NativeModalPrompter` (GUI) or `ChunkPrompter` / `--auto-chunk` (CLI) warns that striped files require `ucloud-fs` with all participating accounts linked.

### FR-5: Streaming Engine, Backpressure & Optional Offline Cache
- **FR-5.1 `[v3.0.1 Implemented]` Sub-Second Progressive Read Streaming:** `SharedBlockCache` (512 KB blocks) + paced background read-ahead deliver instant playback/seeking without downloading entire files.
- **FR-5.2 `[v3.1.0 Implemented]` Deferred Single-Shot Fast Path, `MutationCoalescer` & Resumable Streaming:** Small files (`<= 4 MB` RAM-accounted) defer initiation until `cleanup()` and upload in 1 HTTP request via `upload_single_shot`, while larger files stream via `EphemeralWriteHandle` / `S3UploadSession`; deletes coalesce through `MutationCoalescer` into native provider `delete_batch` calls with per-account folder collapse.
- **FR-5.3 `[v3.0.1 Implemented]` Global RAM Backpressure:** `MemoryBackpressureValve` enforces a strict global streaming RAM ceiling (default **150 MB**) and reports live `cached_ram_bytes()` to the Activity tab.
- **FR-5.4 `[Future Scope]` Opt-In Encrypted Local Cache / Offline Pinning:** Allow users to pin specific folders/files for offline access using an encrypted local cache.

### FR-6: Background Delta Sync & Activity Telemetry
- **FR-6.1 `[v3.0.1 Implemented]` Topological Delta Sync & S3 Prune:** `DeltaSyncEngine` polls OAuth change feeds and reconciles out-of-order hierarchies and remote deletions; `Sync Now` also reconciles S3 object listings (`prune_account_missing_keys`).
- **FR-6.2 `[v3.0.1 Implemented]` Filtered Activity Feed:** `AppState.events` (100-entry ring buffer) logs mounts, syncs, writes, and `"Accessed <path>"` events only when `UcloudFsDriver::read()` observes genuine file reads (`> 64 KiB` or EOF for smaller files, with 15s per-inode cooldown).

### FR-7: Desktop GUI & System Tray Application (`ucloud-fs-desktop`)
- **FR-7.1 `[v3.0.4 Implemented]` System Tray Integration & Single-Instance Lock:** Always hide `"main"` to tray on close, provide a `380×500` Tray Flyout (`TrayFlyout.tsx`) on left-click with DPI-scaled work-area clamping, right-click menu (`Show Command Deck`, `Quit UcloudFS`), and a Windows Named Pipe single-instance lock (`\\.\pipe\ucloud-fs-desktop-wakeup`).
- **FR-7.2 `[v3.0.4 Implemented]` Command Deck Views & Onboarding:** Four primary tabs (`Drive`, `Accounts`, `Activity`, `Settings`), Unified Pool Capacity bar, per-provider Remember Me (`ucloud_oauth_saved`), **Copy Log** in Activity, **Auto-Open Explorer on Mount** and **Format & Reset App** (`reset_app_data`) in Settings, 3-step first-launch **Welcome Wizard** (`ucloud_welcomed_v3` with live WinFsp detection & dependency download links), and titlebar `?` **Help** modal.

### FR-8: CLI Interface (`ucloud-fs.exe`)
- **`[v3.0.1 Implemented]`:** Supports `login`, `add-account`, `set-credentials`, `status`, `mount` (`--auto-chunk`, `--volume-label`), `remove-account`, `clear-accounts`, `prune-accounts`, `test-live`, and `help`.

### FR-9: Packaging, Installation & Auto-Updates (`[Future Scope]`)
- **FR-9.1 Windows Installer (`.msi` / `.exe`):** Bundle installer that detects and installs the WinFsp prerequisite if missing.
- **FR-9.2 Auto-Updates & Diagnostics Export:** Signed in-app updates and 1-click redacted diagnostics bundle export.

---

## 5. Security & Privacy Requirements

- **SEC-1 `[v3.0.1 Implemented]` Encrypted Credential Vaults:**
  - **Desktop GUI:** Encrypts `vault.enc` with Windows DPAPI (`UCLOUD_DPAPI_V1:`).
  - **CLI:** Supports Windows DPAPI (`UCLOUD_DPAPI_V1\0`) by default or `Argon2id` + `ChaCha20-Poly1305` passphrase encryption when `UCLOUD_PASSPHRASE` is set (`ZeroizeOnDrop`).
- **SEC-2 `[v3.0.1 Implemented]` High-Security 10-Hour Session Mode:** Optional `High Security` toggle enforces `SessionController`'s 10-hour (`36,000s`) ceiling, purging tokens and unmounting upon expiry.
- **SEC-3 `[v3.0.1 Implemented]` Zero Persistent Disk Cache:** No plaintext or cached file blocks are written to local disk by default.
- **SEC-4 `[v3.0.1 Implemented]` CSRF & PKCE:** All OAuth loopback flows use PKCE (S256) and cryptographically random `state` validation.

---

## 6. Non-Functional Requirements (NFRs)

- **NFR-1 Performance & Streaming Latency:** Sequential read TTFB < 1.0s under normal broadband; `SharedBlockCache` hit < 1 ms; global streaming RAM strictly bounded by `MemoryBackpressureValve` (150 MB default).
- **NFR-2 Rate Limiting & Backoff:** Split Read/Write `MultiTierLimiter` enforces high-concurrency read budgets alongside AIMD-paced per-provider mutation buckets, lock-free shared cooldown, and Google `403` `reason` classification.
- **NFR-3 Reliability & Anti-Hang:** Bounded timeouts on WinFsp callbacks; zero production `unwrap()`/`expect()` panics across FFI boundaries.
- **NFR-4 Maintainability & Modularity:** `ucloud-fs` core crate remains independent of the Tauri UI crate.

---

## 7. Verification & Acceptance Criteria

- **Unit & Integration Suites (`cargo test -p ucloud-fs`):** 55 unit tests + 13 integration test suites covering `InMemoryRoutingTable`, `PlacementEngine` (including spillover), `MutationCoalescer` (`batch_and_throttle` single-shot/folder collapse/partial retry/AIMD), `DeltaSyncEngine` (`wiremock` + `429` chaos), `MemoryBackpressureValve`, `SharedBlockCache`, striping rollback, and WinFsp kernel mount.
- **Frontend & Workspace Builds:** `npm --prefix ui run build` (`tsc && vite build`) and `cargo build --release --workspace`.

---

## 8. Release History & Future Roadmap

| Milestone | Scope | Key Deliverables |
|---|---|---|
| **v1.0 (Completed)** | Core Rust Daemon + CLI | WinFsp driver, Google Drive client, `SharedBlockCache`, `MemoryBackpressureValve`, `PlacementEngine`, `DeltaSyncEngine`, Argon2id/ChaCha20 vault, 10h `SessionController`, CLI. |
| **v2.0 (Completed)** | Multi-Cloud Core | `ProviderClient` enum dispatch (`GoogleDrive`, `OneDrive`, `Dropbox`), `20 MiB` striping & `.ucloud_manifest.json`. |
| **v3.0 (Completed)** | Command Deck + S3 | Tauri 2 + React Command Deck, `S3Client` (SigV4 + multipart), `RoutingMode` (`MostAvailable`, `RoundRobin`, `CustomPriority`), Account Health, Storage Breakdown, Activity & RAM telemetry, System Tray. |
| **v3.0.1 (Current Baseline)** | Polish, Onboarding & Security | Read-threshold `Accessed <path>` filter, mount-time account guard, Settings `<select>`, pool bar `minWidth`, Figma app/tray icon, Welcome & `?` Help modals, `.env`-backed OAuth (`load_google_oauth_from_env()`). |
| **v3.1+ (Future Scope)** | Distribution & Cross-Platform | Windows `.msi`/`.exe` installer with WinFsp bootstrap, signed auto-updates, macOS/Linux FUSE backends, opt-in encrypted offline pin cache. |
