# ucloud-fs (v3.0.0)

**Multi-Cloud Virtual Filesystem & Tauri 2 Command Deck** for Windows 11 / 10.

`ucloud-fs` pools **Google Drive**, **OneDrive**, **Dropbox**, and **S3-compatible object storage** (Cloudflare R2, MinIO, Backblaze B2, AWS S3, Wasabi) into a unified native Windows drive (`X:\`) backed by [WinFsp](https://winfsp.dev/), with a **Tauri 2 + React** Command Deck GUI, zero persistent disk caching, and progressive media streaming.

---

#### Designed by [Zaid Khan](https://github.com/ZaidKhan-git/) · Built with [Gemini](https://gemini.google.com/)

---

## Key Features

- **Native Windows Drive (`X:\`) + Tauri 2 Command Deck**: Mounts as a real Explorer volume alongside a frameless Windows 11 Command Deck UI (`Drive`, `Accounts`, `Activity`, `Settings`) with Light/Dark themes, a first-launch Welcome guide, a `?` Help modal, Figma app/tray icon branding, and System Tray hide-on-close while mounted.
- **Multi-Cloud & S3-Compatible Pooling**:
  - **OAuth Providers**: Google Drive (1-click default app or custom Client ID/Secret with cancellable PKCE loopback), OneDrive, and Dropbox.
  - **S3-Compatible Buckets**: AWS S3, Cloudflare R2, MinIO, Backblaze B2, Wasabi, and custom endpoints via SigV4 + `quick-xml`, with automatic `>= 5 MiB` multipart buffering.
- **Three Upload Routing Policies**:
  - **Most Free (Default)**: Routes new files to the healthy account with the largest free space (preserving parent-folder affinity).
  - **Round-Robin**: Distributes uploads evenly across healthy accounts.
  - **Custom Priority**: Drag-and-drop account hierarchy on the Drive page (locked while mounted).
- **Opt-In Cross-Account Striping**: Files larger than any single account can be split into `20 MiB` chunks across multiple accounts (`*.ucloud_manifest.json`).
- **Zero Persistent Disk Cache & Live RAM Buffer Telemetry**: Reads use `SharedBlockCache` (512 KB range blocks + paced readahead) and `MemoryBackpressureValve` (150 MB RAM ceiling); writes stream through `EphemeralWriteHandle`.
- **Account Health, Storage Breakdown & Safe Delta Sync**: Surfaces per-account `healthy` / `last_error` status with concurrent 5-minute quota refreshes, RAM-computed `Photos · Videos · Docs & Other` breakdown, `Accessed <path>` activity deduplication, and `Sync Now` + `DeltaSyncEngine` (`changes.list` + S3 prune).
- **Encrypted Credential Storage**: Desktop credentials are protected with Windows DPAPI (`vault.enc`); CLI vaults support `Argon2id` + `ChaCha20-Poly1305` with `ZeroizeOnDrop`.

---

## Prerequisites

1. **Windows 10 / 11** (`x86_64`)
2. **[WinFsp](https://github.com/winfsp/winfsp/releases)** (v2.0+) installed for virtual drive mounting
3. **Microsoft Edge WebView2 Runtime** (pre-installed on Windows 11)

---

## Quick Start

### Desktop GUI (Recommended)

Run the compiled Tauri 2 Command Deck binary:

```powershell
.\target\x86_64-pc-windows-gnu\release\ucloud-fs-desktop.exe
```

1. Open the **Accounts** tab and click **+ Connect** to link Google Drive, OneDrive, Dropbox, or an S3-compatible bucket.
2. Open the **Settings** tab to choose your drive letter, volume label, theme, and **Upload Routing Policy** (`Most Free`, `Round-Robin`, or `Custom Priority`).
3. Open the **Drive** tab and click **Connect Drive X:**. Use **Sync Now** anytime to reconcile remote cloud changes and refresh quotas.

### CLI Usage

```powershell
# Link an OAuth account (Google Drive, OneDrive, or Dropbox)
.\target\x86_64-pc-windows-gnu\release\ucloud-fs.exe login --provider google

# Check linked accounts and quotas
.\target\x86_64-pc-windows-gnu\release\ucloud-fs.exe status

# Mount the virtual drive
.\target\x86_64-pc-windows-gnu\release\ucloud-fs.exe mount X:
```

---

## Documentation

- [Architecture & System Design](docs/ARCHITECTURE.md) — Tauri 2 + Rust VFS architecture, `ProviderClient` dispatch, S3 SigV4 & multipart buffering, `PlacementEngine`, and security model.
- [Changelog](CHANGELOG.md) — Version history from v1.0 through v3.0.1.
- [System Requirements (SRD)](docs/SRD.md) — Core VFS invariants, security model, and v3.0.1 specifications.
- [Contributing Guide](CONTRIBUTING.md) — Local `.env` setup, build/test commands, and PR guidelines.

---

## Building & Testing From Source

Prerequisites:
- **Rust toolchain** (`x86_64-pc-windows-gnu`)
- **Node.js 20+** and **npm**
- **WinFsp Developer SDK**

```powershell
# 1. Install and build the Command Deck frontend (required before compiling src-tauri)
npm --prefix ui install
npm --prefix ui run build

# 2. Run all unit and integration tests (53 unit + 35 integration tests)
cargo test -p ucloud-fs

# 3. Build optimized release binaries (CLI + Tauri 2 Desktop)
cargo build --release --workspace
```

---

## License

Licensed under the MIT License. See [LICENSE](LICENSE) for details.
