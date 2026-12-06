# UcloudFS (v3.1.0)

**Multi-Cloud Virtual Filesystem & Tauri 2 Command Deck** for Windows 11 / 10.

`ucloud-fs` pools **Google Drive**, **OneDrive**, **Dropbox**, and **S3-compatible object storage** (Cloudflare R2, MinIO, Backblaze B2, AWS S3, Wasabi) into a unified native Windows drive (`X:\`) backed by [WinFsp](https://winfsp.dev/), with a **Tauri 2 + React** Command Deck GUI, zero persistent disk caching, and progressive media streaming.

---

## Key Features

- **Native Windows Drive (`X:\`) + Tauri 2 Command Deck**: Mounts as a real Explorer volume alongside a frameless Windows 11 Command Deck UI (`Drive`, `Accounts`, `Activity`, `Settings`) with Light/Dark themes, a 3-step first-launch Setup Wizard (with WinFsp/WebView2 downloaders), a `?` Help modal, Figma app/tray icon branding, a `380×500` System Tray Flyout, and single-instance background wakeup.
- **Multi-Cloud & S3-Compatible Pooling**:
  - **OAuth Providers**: Google Drive (custom Client ID/Secret or sealed Developer Unlock with cancellable PKCE loopback), OneDrive, and Dropbox.
  - **S3-Compatible Buckets**: AWS S3, Cloudflare R2, MinIO, Backblaze B2, Wasabi, and custom endpoints via SigV4 + `quick-xml`, with automatic `>= 5 MiB` multipart buffering.
- **Batch Mutations, Single-Shot Fast Paths & AIMD Rate Control**:
  - **3-Stage `MutationCoalescer`**: Batches Explorer deletes into native provider batch APIs (Google Drive `/batch/drive/v3`, OneDrive `$batch`, Dropbox `delete_batch`, S3 `DeleteObjects`) with per-account folder collapse.
  - **Single-Shot Small-File Uploads**: Buffers files `<= 4 MB` in RAM (`MemoryBackpressureValve`) and uploads metadata + content in 1 HTTP request, dropping cancelled temp files with 0 API calls.
  - **Split Read/Write `MultiTierLimiter`**: Isolates high-concurrency media reads from AIMD-paced mutation buckets with shared cooldown and `PlacementEngine` spillover.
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

## Download & Quick Start

### 1. Download
- **Pre-built Binaries (Easiest):** Download `ucloud-fs-desktop.exe` (GUI) and/or `ucloud-fs.exe` (CLI) from the [GitHub Releases](https://github.com/ZaidKhan-git/ucloud-fs/releases) page.
- **Or Build From Source:** See [Building & Testing From Source](#building--testing-from-source) below.

### 2. Desktop GUI (Recommended)

Run `ucloud-fs-desktop.exe` (or `.\target\x86_64-pc-windows-msvc\release\ucloud-fs-desktop.exe` if built from source):

1. Open the **Accounts** tab and click **+ Connect** to link Google Drive, OneDrive, Dropbox, or an S3-compatible bucket.
2. Open the **Settings** tab to choose your drive letter (default `X:`), volume label, theme, and **Upload Routing Policy** (`Most Free`, `Round-Robin`, or `Custom Priority`).
3. Open the **Drive** tab and click **Connect Drive X:**. Your unified cloud drive will appear in Windows Explorer. Use **Sync Now** anytime to reconcile remote cloud changes and refresh quotas.

### 3. CLI Usage (`ucloud-fs.exe`)

```powershell
# Link an OAuth account (Google Drive, OneDrive, or Dropbox)
.\ucloud-fs.exe login --provider google

# Add another account or check linked accounts & quotas
.\ucloud-fs.exe add-account --provider google
.\ucloud-fs.exe status

# Mount the virtual drive (add --auto-chunk for headless >20 MiB striping)
.\ucloud-fs.exe mount X:
```

> **Optional Passphrase Vault (CLI Only):** Set `UCLOUD_PASSPHRASE` in your environment before running CLI commands to encrypt `vault.enc` with `Argon2id + ChaCha20-Poly1305` instead of Windows DPAPI.

---

## User Manual

### Command Deck Tabs (GUI)
- **Drive:** Mount/unmount your virtual drive, trigger **Sync Now**, view the **Unified Pool Capacity** bar (`Photos · Videos · Docs & Other`), and drag-reorder accounts when using **Custom Priority**.
- **Accounts:** Connect or remove Google Drive, OneDrive, Dropbox, and S3-compatible buckets (AWS S3, Cloudflare R2, MinIO, Backblaze B2, Wasabi), and monitor per-account health. *(Disconnect the drive before adding new accounts.)*
- **Activity:** Watch real-time mount, sync, upload, and file-access events alongside live **RAM Buffer** usage (`150 MB` ceiling).
- **Settings:** Configure Drive Letter, Volume Label, Light/Dark theme, **Auto-Open Explorer on Mount**, **20 MiB Striping**, **High Security** (10-hour auto-lock), **Upload Routing Policy**, and **Reset App Data** (`Format & Reset App`).
- **`?` Help Button (Top-Right):** Opens the built-in quick guide anytime.

---

## How to Create Your Own Google OAuth Client ID & Secret

Because `ucloud-fs` does not hardcode personal OAuth secrets in the public repository, you can create your own free Google Cloud OAuth credentials in ~2 minutes:

1. Go to the [Google Cloud Console](https://console.cloud.google.com/) and create a new project (e.g., `ucloud-fs`).
2. Open **APIs & Services → Library**, search for **Google Drive API**, and click **Enable**.
3. Open **APIs & Services → OAuth consent screen**:
   - Choose **External** (or **Internal** if using Google Workspace) and fill in the app name & your email.
   - Under **Test users**, add the Gmail address(es) you plan to connect.
4. Open **APIs & Services → Credentials → + Create Credentials → OAuth client ID**:
   - Application type: **Desktop app**
   - Click **Create** and copy your **Client ID** and **Client Secret**.
5. **Use them in `ucloud-fs`:**
   - **Option A (`.env` file):** Copy `.env.example` to `.env` in the same folder as the `.exe` (or repo root) and paste:
     ```env
     UCLOUD_GOOGLE_CLIENT_ID=your-client-id.apps.googleusercontent.com
     UCLOUD_GOOGLE_CLIENT_SECRET=your-client-secret
     ```
   - **Option B (In-App / CLI):** Paste your Client ID & Secret directly in the GUI's Google Drive sign-in form, or run `ucloud-fs.exe login --provider google --client-id <ID> --client-secret <SECRET>` (maintainers can also use **Developer Unlock** in the GUI or `--superuser <ALIAS>` in the CLI).

---

## Documentation

- [Architecture & System Design](docs/ARCHITECTURE.md) — Tauri 2 + Rust VFS architecture, `ProviderClient` dispatch, S3 SigV4 & multipart buffering, `PlacementEngine`, and security model.
- [Changelog](CHANGELOG.md) — Version history from v1.0 through v3.0.1.
- [System Requirements (SRD)](docs/SRD.md) — Core VFS invariants, security model, and v3.0.1 specifications.
- [Contributing Guide](CONTRIBUTING.md) — Local `.env` setup, build/test commands, and PR guidelines.

---

## Building & Testing From Source

Prerequisites:
- **Rust toolchain** (`x86_64-pc-windows-msvc`) + **Visual Studio Build Tools** (Desktop development with C++ / Windows SDK)
- **Node.js 20+** and **npm**
- **WinFsp Developer SDK**

```powershell
# 1. Install and build the Command Deck frontend (required before compiling src-tauri)
npm --prefix ui install
npm --prefix ui run build

# 2. Run all unit and integration tests (55 unit tests + 13 integration test suites)
cargo test -p ucloud-fs

# 3. Build optimized release binaries (CLI + Tauri 2 Desktop)
cargo build --release --workspace
```

---

## Contributing & Developers Welcome!

We welcome developers, Rustaceans, and frontend contributors to explore `ucloud-fs`, report issues, and submit Pull Requests! Whether you want to add new cloud providers, improve streaming performance, or polish the Command Deck UI, check out [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) to get started.

---

## License

Licensed under the MIT License. See [LICENSE](LICENSE) for details.
