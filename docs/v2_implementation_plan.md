# v2.0 Implementation Plan: Zero-Regression Multi-Cloud & Striping Guardrails

**Date:** 2026-11-28  
**Baseline:** `ucloud-fs` v1.0 (Google Drive + WinFsp + CLI)  
**Goal:** Evolve the core daemon to support Google Drive, OneDrive, and Dropbox with opt-in cross-provider striping and zero regressions to v1.0.

---

## 1. Key Architectural Decisions (Research-Backed & Approved)

| Decision | Choice | Rationale & Confidence |
|---|---|---|
| **Provider Abstraction** | **Enum Dispatch** (`enum ProviderClient { GoogleDrive(Arc<GoogleDriveClient>), OneDrive(Arc<OneDriveClient>), Dropbox(Arc<DropboxClient>) }`) | `[HIGH]` Closed set of 3 known providers; avoids `#[async_trait]` Future heap-boxing and `dyn Trait` `Send + Sync` lifetime friction; keeps `GoogleDriveClient` untouched as a variant. |
| **Upload Chunk Alignment** | **Global `CHUNK_SIZE = 20 MiB` (`20,971,520` bytes)** | `[HIGH]` Exact LCM of Google Drive (`256 KiB` multiples), OneDrive (`320 KiB` multiples required for all non-final fragments, max `60 MiB`), and Dropbox (`4 MiB` recommended multiples, max `150 MiB`). Fits comfortably within `MemoryBackpressureValve`'s `150 MB` ceiling. |
| **Schema Backward Compatibility** | **Additive Serde Defaults & Aliases** | `[HIGH]` Existing `vault.enc` files default missing `provider` to `GoogleDrive`; `UploadedChunk` uses `#[serde(alias = "googleFileId")] remote_file_id` so existing v1.0 vaults and `16 MiB` striped manifests continue to load/read without migration. |
| **Rollout Strategy** | **3-Stage Strangler Sequence** | `[HIGH]` Isolate pure refactoring from new provider behavior; run full `cargo test` (`proptest`, `wiremock`, `delta_sync`, `overwrite_integrity`) at each gate before advancing. |

---

## 2. Step-by-Step Execution Sequence

### Stage 1: Pure Refactor (`ProviderClient` Wrapping Google Drive Only + 20 MiB Alignment)
*Zero new external behavior; proves the abstraction layer does not break v1.0.*

1. Create `src/network/provider.rs`:
   - Define `ProviderKind` (`GoogleDrive`, `OneDrive`, `Dropbox` with `#[derive(Default)]` defaulting to `GoogleDrive`).
   - Define provider-agnostic DTOs (`CloudAbout`, `CloudQuota`, `CloudFileMetadata`, `CloudChangeItem`, `CloudFileInput`, `CloudDeltaPage`).
   - Define `enum ProviderClient` with `GoogleDrive(Arc<GoogleDriveClient>)` initially, delegating async methods directly to `GoogleDriveClient`.
2. Update `src/routing/placement.rs`:
   - Update `CHUNK_SIZE` from `16 * 1024 * 1024` to `20 * 1024 * 1024` (`20,971,520` bytes) and `SAFETY_MARGIN_BYTES` accordingly.
3. Update `src/security/vault.rs` & `src/routing/chunker.rs`:
   - Add `#[serde(default)] pub provider: ProviderKind` to `AccountCredentials`.
   - Rename `UploadedChunk::google_file_id` -> `remote_file_id` with `#[serde(alias = "googleFileId")]` and add `#[serde(default)] pub provider: ProviderKind`.
4. Wire `ProviderClient` into `SingleAccountByteSource` (`src/stream/read_window.rs`), `OversizedFileChunker` (`src/routing/chunker.rs`), `DeltaSyncEngine` (`src/routing/sync.rs`), and `UcloudFsDriver` (`src/vfs/driver.rs`).
5. **Gate 1:** Run `cargo test` — all existing unit, `proptest`, and `wiremock` tests must pass 100%.

### Stage 2: Striping Guardrails, `.ucloud-fs/` Manifests & Cloud-Native Docs
*Hardens striping UX and doc handling on the proven `ProviderClient` foundation.*

1. **Opt-In Striping (`enable_striping: bool`, default `false`):**
   - Add `--enable-striping` flag to `mount` in `src/main.rs`.
   - In `PlacementEngine`, return `VfsError::InsufficientSpace` (`ENOSPC`) immediately when `enable_striping == false` and no single account fits the file.
2. **Strict Portability Warning (`src/vfs/prompt.rs`):**
   - Update `NativeModalPrompter::prompt_chunking` message to explicitly state that striped files **cannot be opened or reconstructed by any other device, web browser, or third-party software**—only `ucloud-fs` with all participating accounts linked.
3. **Hidden `.ucloud-fs/` Manifest Folder & Fast-Fail:**
   - Write new `FileManifest` files into `.ucloud-fs/` on the primary account (while still supporting reads of legacy v1.0 manifests in user folders).
   - Hide `.ucloud-fs/` from normal WinFsp directory enumerations.
   - Before reading a striped file, verify every `chunk.account_id` is linked and unlocked; fail fast with a clear error naming missing account(s).
4. **Cloud-Native Docs (`.url` / `.gdoc` + optional `--export-native-docs`):**
   - Represent 0-byte cloud-native docs (Google Docs/Sheets/Slides, etc.) as `.url` shortcuts opening `webViewLink` in browser, with optional read-only export.
5. **Gate 2:** Add unit + `proptest` tests for `enable_striping = false`, legacy manifest alias loading, and unlinked-account fast-fail; run `cargo test`.

### Stage 3: OneDrive & Dropbox Clients + Multi-Provider OAuth
*Adds the new providers behind `ProviderClient` with independent `wiremock` suites.*

1. **Multi-Provider OAuth (`src/security/oauth.rs`, `src/main.rs`):**
   - Add Microsoft Graph (`Files.ReadWrite.All`, `offline_access`) and Dropbox (`files.content.write`, `files.content.read`) PKCE flows.
   - Add `--provider google|onedrive|dropbox` to `login` and `add-account`.
2. **OneDrive Client (`src/network/onedrive.rs`):**
   - Implement `ProviderClient::OneDrive` using Microsoft Graph (`/me/drive/root`, `createUploadSession` with `320 KiB`-aligned fragments and `nextExpectedRanges` recovery, `/delta` cursor sync).
3. **Dropbox Client (`src/network/dropbox.rs`):**
   - Implement `ProviderClient::Dropbox` using Dropbox API v2 (`files/list_folder` + `files/list_folder/continue` opaque cursor, `files/download` with `Range`, `files/upload_session/start|append_v2|finish` with `4 MiB` multiples).
4. **Provider-Scoped Rate Limiting (`src/network/limiter.rs`):**
   - Configure `MultiTierLimiter` per `ProviderKind`.
5. **Gate 3:** Run full `wiremock` contract & chaos suites (`429`, `5xx`, range reads, cursor pagination/reset) for Google Drive, OneDrive, and Dropbox, followed by `test-live` cross-provider mount & striping verification.

---

## 3. Saved Research Notes & Provider API Constraints

- **Google Drive v3 (`[HIGH]`):**
  - Resumable upload fragments must be multiples of **256 KiB** (`262,144` bytes), except the final fragment.
  - Incremental sync via `changes.list` (`pageToken` / `startPageToken`).
- **Microsoft OneDrive / Graph API (`[HIGH]`):**
  - `createUploadSession` fragments **must** be multiples of **320 KiB** (`327,680` bytes) for all non-final chunks; max **60 MiB** per `PUT`.
  - Interrupted uploads recover via `GET <uploadUrl>` inspecting `nextExpectedRanges`.
  - Incremental sync via `/me/drive/root/delta` using opaque `@odata.deltaLink` / `@odata.nextLink` cursors.
- **Dropbox API v2 (`[HIGH]`):**
  - `upload_session/start`, `upload_session/append_v2`, `upload_session/finish`: max **150 MB** per request; recommended **4 MiB** (`4,194,304` bytes) multiples for non-final chunks.
  - Incremental sync via `files/list_folder` + `files/list_folder/continue` using opaque `cursor` strings and `has_more` loop; handle expired/reset cursors by falling back to a fresh `list_folder` crawl.
- **Rust Dispatch (`[HIGH]`):**
  - Enum dispatch (`enum ProviderClient`) outperforms `dyn Trait` on stack/cache locality and avoids `Pin<Box<dyn Future + Send>>` per-request heap allocations while keeping `Send + Sync` derivation straightforward for WinFsp + Tokio.

