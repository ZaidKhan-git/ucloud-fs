# Software Requirements Document (SRD): `ucloud-fs`

**Version:** 1.0  
**Date:** 2026-11-28  
**Status:** v1.0 Baseline (Completed) + Final Product Scope (Future Releases)

---

## 1. Purpose & Scope

This Software Requirements Document (SRD) defines the functional, architectural, security, and non-functional requirements for **`ucloud-fs`** — a pure-Rust Unified Cloud Virtual Filesystem (VFS) daemon and desktop application.

It serves two purposes:
1. **Formalize the v1.0 Baseline (Completed):** Document the working pure-Rust CLI, WinFsp driver, Google Drive integration, streaming engine, and encrypted vault (currently `0.1.0` in `Cargo.toml`).
2. **Specify the Final Product Scope (Future Versions / v2.0+):** Capture the full desired end-state of `ucloud-fs` — evolving it into a multi-cloud (Google Drive, OneDrive, Dropbox), GUI-driven Windows application suitable for non-technical users, while leaving clean architectural room for additional features and cross-platform FUSE in later releases.

---

## 2. Product Vision & Target Users

### 2.1 Vision
`ucloud-fs` unifies multiple cloud storage accounts across providers into a single local virtual drive (e.g., `X:`) with **zero persistent disk caching** by default, sub-second progressive media streaming, and transparent capacity pooling.

### 2.2 Target Personas
- **Power Users & Developers (`[v1.0 Baseline]`):** Use the scriptable CLI (`ucloud-fs.exe`), Bring-Your-Own-Credentials (BYOC) OAuth support, strict 10-hour ephemeral sessions, and multi-account Google Drive pooling.
- **Non-Technical Desktop Users (`[Future Scope]`):** Want a simple Windows installer, 1-click browser login for Google/Microsoft/Dropbox, a System Tray icon, and a clean desktop dashboard to see pooled storage and mount/unmount drives without touching a terminal.

### 2.3 Core Design Principles
1. **Zero Persistent Disk Cache (Default Invariant):** File contents stream directly through RAM (`MemoryBackpressureValve`), leaving no unencrypted temp files on the user's SSD.
2. **Deadlock-Free Concurrency:** Strict separation between synchronous OS filesystem callbacks (WinFsp) and asynchronous Tokio network I/O; no blocking I/O or `.await` across lock guards.
3. **FFI & Production Panic Containment:** No panics may cross the WinFsp C FFI boundary; all errors map deterministically to `VfsError` and Windows/POSIX status codes.
4. **Progressive Extensibility:** Core daemon logic is decoupled from the UI (via future local IPC) and from specific cloud APIs (`CloudProvider` trait) so new providers, UI views, and storage policies can be added without rewriting the VFS engine.

---

## 3. System Architecture Overview

```
┌──────────────────────────────────────────────────────────────────────┐
│                     Presentation & Control Layer                     │
│  [Future] Desktop GUI + System Tray (Tauri / egui) │ [v1.0] CLI      │
└───────────────────────────────┬────────────────────┴───────┬─────────┘
                                │ Local IPC (Named Pipe)     │ Direct
┌───────────────────────────────▼────────────────────────────▼─────────┐
│                         ucloud-fs Core Daemon                        │
│                                                                      │
│  ┌──────────────────────┐   ┌──────────────────────────────────────┐ │
│  │  VFS Layer (src/vfs) │   │      Routing & Sync (src/routing)    │ │
│  │  - WinFsp Driver     │◄─►│  - InMemoryRoutingTable (VirtualInode│ │
│  │  - UcloudFsDriver    │   │  - PlacementEngine & AccountQuota    │ │
│  │  - Sandbox/Noise     │   │  - OversizedFileChunker              │ │
│  └──────────┬───────────┘   │  - DeltaSyncEngine (10s poll)        │ │
│             │               └──────────────────┬───────────────────┘ │
│  ┌──────────▼───────────┐   ┌──────────────────▼───────────────────┐ │
│  │ Streaming (src/stream│   │     Security & Vault (src/security)  │ │
│  │  - SharedBlockCache  │   │  - OAuth PKCE Loopback               │ │
│  │  - EphemeralRead/Wrt │   │  - Argon2id + ChaCha20-Poly1305 Vault│ │
│  │  - MemoryBackpressure│   │  - DPAPI + SessionController         │ │
│  └──────────┬───────────┘   └──────────────────┬───────────────────┘ │
│             │                                  │                     │
│  ┌──────────▼──────────────────────────────────▼───────────────────┐ │
│  │             Provider Abstraction Layer (src/network)            │ │
│  │  - MultiTierLimiter (Per-Account & Global Quota/Concurrency)    │ │
│  │  - [v1.0] GoogleDriveClient                                     │ │
│  │  - [Future] CloudProvider Trait -> Google Drive, OneDrive, Dropb│ │
│  └─────────────────────────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────────────────────────┘
```

### 3.1 Platform Scope
- **v1.0 (Completed) & Initial Desktop UI Releases:** Windows 10 / Windows 11 (64-bit `x86_64`), backed by WinFsp (v2.0+).
- **Later Future Scope:** Cross-platform FUSE support for macOS (macFUSE/FUSE-T) and Linux (`fuser`), enabled by keeping OS callbacks isolated behind `UcloudFsDriver`.

---

## 4. Functional Requirements

Requirements are tagged with their lifecycle stage: **`[v1.0 Baseline]`** (completed) or **`[Future Scope]`** (planned for post-v1.0 releases toward the final product).

### FR-1: Authentication & Credential Management
- **FR-1.1 `[v1.0 Baseline]` OAuth 2.0 PKCE Loopback:** Authenticate accounts via local loopback HTTP listener and system browser without requiring copy-pasted auth codes.
- **FR-1.2 `[v1.0 Baseline]` Bring Your Own Credentials (BYOC):** Support custom Client ID / Client Secret configuration via CLI (`set-credentials`) and retain it under an "Advanced" settings panel in future GUI releases.
- **FR-1.3 `[v1.0 Baseline]` Account Lifecycle:** Support linking multiple accounts (`login` / `add-account`), viewing quotas (`status`), unlinking a specific account (`remove-account`), pruning (`prune-accounts`), and clearing all accounts (`clear-accounts`).
- **FR-1.4 `[Future Scope]` Verified Official OAuth Apps:** Ship verified `ucloud-fs` OAuth client configurations for Google Drive, Microsoft OneDrive, and Dropbox so non-technical users can link accounts in 1 click without Google's `Error 403: access_denied` ("Testing" mode) block.

### FR-2: Virtual Filesystem & Windows Explorer Integration
- **FR-2.1 `[v1.0 Baseline]` Native Drive Mounting:** Mount the unified pool onto a Windows drive letter (default `X:`) with customizable volume label (`--volume-label`).
- **FR-2.2 `[v1.0 Baseline]` Standard File Operations:** Support directory enumeration, file metadata lookup, sequential/random reads, creates, overwrites, appends, renames, moves, and deletes.
- **FR-2.3 `[v1.0 Baseline]` OS Noise Filtering:** Filter Windows/Explorer/shell noise files (e.g., `desktop.ini`, `Thumbs.db` via `src/vfs/sandbox.rs`) from polluting remote cloud accounts.
- **FR-2.4 `[Future Scope]` Cloud-Native Document Representation:** Represent cloud-native documents (Google Docs, Sheets, Slides; OneDrive/Dropbox web docs) as `.url` / `.gdoc` shortcut files that open in the user's default browser on double-click. Provide an optional read-only export toggle (e.g., `.docx` / `.xlsx` / `.pdf` on read).

### FR-3: Multi-Cloud Storage Pooling, Routing & Disambiguation
- **FR-3.1 `[v1.0 Baseline]` Unified Namespace & Directory Merging:** Merge top-level and identically named directories across all linked Google Drive accounts into a single coherent directory tree in `InMemoryRoutingTable`.
- **FR-3.2 `[v1.0 Baseline]` Collision Disambiguation:** Deterministically disambiguate files with identical names across different accounts while preserving case-insensitive Windows lookup and display casing.
- **FR-3.3 `[v1.0 Baseline]` Smart Placement & Account Affinity:** Route new file writes to the parent directory's owning account when capacity permits (`AccountQuota` with `SAFETY_MARGIN_BYTES = 16 MB`), otherwise select the account with sufficient effective free space.
- **FR-3.4 `[Future Scope]` Multi-Provider Support (`CloudProvider` Trait):** Abstract `GoogleDriveClient` behind a unified async `CloudProvider` trait supporting Google Drive, Microsoft OneDrive (Microsoft Graph API), and Dropbox (Dropbox API v2).

### FR-4: File Chunking & Cross-Provider Striping
- **FR-4.1 `[v1.0 Baseline]` Chunked File Foundation:** `OversizedFileChunker` and `StripedManifest` provide 16 MB (`CHUNK_SIZE`) chunking across accounts (evolving to 20 MiB in v2.0 for cross-provider alignment).
- **FR-4.2 `[Future Scope]` Opt-In Striping Toggle (Disabled by Default):** Multi-account file striping MUST be **disabled by default** in the final product, controllable via a dedicated GUI toggle and CLI flag/config.
- **FR-4.3 `[Future Scope]` Explicit Portability Warning & Confirmation:** When striping is enabled and a file write exceeds any single account's free space, `ucloud-fs` MUST prompt the user with a strict warning that the resulting striped file **cannot be opened or reconstructed by any other device, web browser, or third-party software** — only `ucloud-fs` with all participating accounts linked. Striping proceeds only after explicit user confirmation.
- **FR-4.4 `[Future Scope]` Cross-Provider Striping & Hidden Manifest Storage:** Support striping 16 MB chunks across accounts from *any* connected provider (e.g., Google Drive + OneDrive + Dropbox). Store `StripedManifest` metadata inside a hidden `.ucloud-fs/` directory rather than cluttering user-visible folders.
- **FR-4.5 `[Future Scope]` Missing/Unlinked Account Handling:** If an account holding one or more chunks of a striped file is unlinked or offline, reads MUST fail fast with a clear, actionable error/GUI notification naming the missing account(s) rather than hanging or returning corrupted bytes.

### FR-5: Streaming Engine, Backpressure & Optional Offline Cache
- **FR-5.1 `[v1.0 Baseline]` Sub-Second Progressive Read Streaming:** `EphemeralReadHandle` + `SharedBlockCache` (512 KB blocks) + paced background read-ahead deliver instant playback/seeking in media players (e.g., VLC, Windows Media Player) without downloading entire files.
- **FR-5.2 `[v1.0 Baseline]` Resumable Write Spooling:** `EphemeralWriteHandle` streams writes in memory-bounded chunks directly to provider resumable upload endpoints.
- **FR-5.3 `[v1.0 Baseline]` Global RAM Backpressure:** `MemoryBackpressureValve` enforces a strict global streaming RAM ceiling (default **150 MB**), shrinking sliding windows under pressure rather than OOM-crashing.
- **FR-5.4 `[Future Scope]` Opt-In Encrypted Local Cache / Offline Pinning:** While Zero Persistent Disk Cache remains the default invariant, future releases may add an opt-in mode where users can pin specific folders/files for offline access using an encrypted local cache.

### FR-6: Background Delta Sync & Conflict Handling
- **FR-6.1 `[v1.0 Baseline]` Topological Delta Sync:** `DeltaSyncEngine` polls provider change feeds (every 10 seconds for Google Drive `changes.list`) and reconciles out-of-order hierarchies and remote deletions in 3 passes without parent loss, duplicate mirroring, or resurrection loops.
- **FR-6.2 `[Future Scope]` Multi-Provider Delta & Conflict Visibility:** Extend delta polling to OneDrive/Dropbox cursor APIs and surface sync activity, rate-limit backoff, and remote-conflict events in the GUI/Tray.

### FR-7: Desktop GUI & System Tray Application (`[Future Scope]`)
- **FR-7.1 System Tray Integration:** Run `ucloud-fs` as a background Windows System Tray app with quick actions: Mount/Unmount, Drive Letter selector, Pool Storage summary, Pause Sync, Open Drive in Explorer, and Quit.
- **FR-7.2 Main Dashboard:** Provide a clean GUI for non-technical users featuring:
  - Combined storage gauge + per-account/per-provider breakdown (Google Drive, OneDrive, Dropbox).
  - 1-click "Add Account" flow.
  - Drive mounting controls (letter, volume label, auto-mount on Windows startup).
  - Settings panel: Security mode toggle, Striping toggle, Cloud-native docs mode, Diagnostics export, and Advanced BYOC credentials.
- **FR-7.3 Extensible UI Architecture:** Structure the GUI with modular views/tabs and typed IPC commands so additional future features (e.g., bandwidth throttling, offline pins, per-folder provider pinning) can be added cleanly.

### FR-8: CLI Interface (`[v1.0 Baseline]` + `[Future Scope]` Parity)
- **`[v1.0 Baseline]`:** `ucloud-fs.exe` supports `login`, `add-account`, `set-credentials`, `status`, `mount`, `remove-account`, `clear-accounts`, `prune-accounts`, `test-live`, and `help`.
- **`[Future Scope]`:** Maintain full CLI parity for headless/power-user workflows, adding flags for `--enable-striping`, `--security-mode`, and `--provider google|onedrive|dropbox`.

### FR-9: Packaging, Installation & Auto-Updates (`[Future Scope]`)
- **FR-9.1 Windows Installer (`.msi` / `.exe`):** Provide a standard Windows installer (WiX or NSIS) that automatically detects and installs the WinFsp prerequisite if missing.
- **FR-9.2 Startup & Updates:** Optionally register System Tray auto-start on Windows login and support signed in-app auto-updates.
- **FR-9.3 Opt-In Diagnostics:** Never transmit telemetry without consent; provide a 1-click "Export Diagnostics Bundle" (redacted logs) for user-initiated bug reports.

---

## 5. Security & Privacy Requirements

- **SEC-1 `[v1.0 Baseline]` Encrypted Credential Vault:** Store all OAuth refresh/access tokens in `vault.enc` encrypted with `ChaCha20-Poly1305` and keys derived via `Argon2id`. Sensitive key material in RAM MUST be memory-locked where supported and zeroized on drop (`zeroize`).
- **SEC-2 `[v1.0 Baseline]` & `[Future Scope]` Session & Unlock Modes:**
  - **`[v1.0 Baseline]` High-Security 10-Hour Session:** `SessionController` enforces a strict 10-hour (`36,000s`) monotonic ceiling (`SESSION_MAX_DURATION`), automatically purging all in-memory tokens, block caches, and unmounting/locking the drive upon expiry.
  - **`[Future Scope]` Configurable Standard vs. High-Security Mode:** Default to a Windows DPAPI-backed persistent session for the logged-in Windows user (with optional Windows Hello prompt) for seamless non-technical auto-mount, while retaining the 10-hour High-Security mode as an opt-in toggle.
- **SEC-3 `[v1.0 Baseline]` Zero Persistent Disk Cache:** By default, no plaintext or cached file blocks are ever written to local disk.
- **SEC-4 `[v1.0 Baseline]` CSRF & PKCE:** All OAuth loopback flows MUST use PKCE (S256) and cryptographically random `state` validation.

---

## 6. Non-Functional Requirements (NFRs)

- **NFR-1 Performance & Streaming Latency:**
  - Media playback start (time to first byte on sequential read): **< 1.0s** under normal broadband conditions.
  - Block cache hit latency: **< 1 ms** (lock-free `SharedBlockCache` lookup).
  - Global streaming RAM usage: strictly bounded by `MemoryBackpressureValve` (default **150 MB**).
- **NFR-2 Rate Limiting & Backoff:**
  - `MultiTierLimiter` MUST enforce per-account concurrency and QPS limits plus global API quotas, with exponential backoff on HTTP `429` / `5xx`.
- **NFR-3 Reliability & Anti-Hang:**
  - All WinFsp callbacks MUST be bounded by timeouts so an unresponsive network never freezes Windows Explorer indefinitely.
  - Zero production `unwrap()`/`expect()` panics; all FFI entrypoints wrapped in panic containment.
- **NFR-4 Maintainability & Modularity:**
  - Core daemon (`ucloud-fs` crate) remains decoupled from any GUI framework so CLI and future GUI share 100% of VFS, routing, security, and provider logic.

---

## 7. Verification & Acceptance Criteria

- **Unit & Property-Based Testing (`proptest`):** Verify `InMemoryRoutingTable` invariants, `AccountQuota` atomic reservations, `MemoryBackpressureValve` ceiling enforcement, and `SessionController` expiry boundaries.
- **Simulated API & Chaos Testing (`wiremock`):** Verify `GoogleDriveClient` (and future OneDrive/Dropbox clients) against simulated `429`, `5xx`, partial range responses, and out-of-order delta sync payloads (`tests/delta_sync.rs`, `tests/overwrite_integrity.rs`).
- **Live Mount Integration Tests:** Automated and manual WinFsp mount verification (`test-live`) covering Explorer browsing, VLC 4K seeking, multi-account write routing, and (in future releases) striping warning/recovery flows.
- **Installer & Non-Technical UX QA (`[Future Scope]`):** Clean-VM Windows 10/11 test verifying fresh `.msi`/`.exe` install (auto-installing WinFsp), 1-click OAuth for all 3 providers, and Tray mount/unmount.

---

## 8. Phased Roadmap

| Milestone | Scope | Key Deliverables |
|---|---|---|
| **v1.0 (Current Completed Baseline)** | Core Rust Daemon + CLI | WinFsp driver, Google Drive client, `SharedBlockCache`, `MemoryBackpressureValve`, `PlacementEngine`, `DeltaSyncEngine`, Argon2id/ChaCha20 vault, 10h `SessionController`, CLI. |
| **v2.0 (Provider Abstraction & Striping Guardrails)** | Multi-Cloud Core | Extract `CloudProvider` trait; add OneDrive & Dropbox clients; implement `.url`/`.gdoc` cloud-native docs; move manifests to `.ucloud-fs/`; add opt-in striping toggle + strict portability warning. |
| **v2.1 (Desktop UI & Tray)** | Non-Technical UX | System Tray app + Desktop GUI over local IPC; verified official OAuth apps + BYOC advanced toggle; DPAPI persistent session default + 10h High-Security toggle. |
| **v2.2 (Packaging & Polish)** | End-User Distribution | Windows `.msi`/`.exe` installer with WinFsp auto-install, auto-updates, opt-in diagnostics export, full multi-cloud & Explorer QA sign-off. |
| **v3.0+ (Extended Vision)** | Cross-Platform & Offline | macOS/Linux FUSE backends, opt-in encrypted offline pin cache, per-folder provider pinning. |
