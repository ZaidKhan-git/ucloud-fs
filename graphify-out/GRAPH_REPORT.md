# Graph Report - ucloud-fs  (2026-11-30)

## Corpus Check
- 85 files · ~129,552 words
- Verdict: corpus is large enough that graph structure adds value.
- Unclassified: 7 file(s) not represented in the graph (top: (none) 3, .mdc 1, .toml 1)

## Summary
- 1526 nodes · 3746 edges · 87 communities (62 shown, 25 thin omitted)
- Extraction: 98% EXTRACTED · 2% INFERRED · 0% AMBIGUOUS · INFERRED: 79 edges (avg confidence: 0.87)
- Token cost: 0 input · 0 output

## Graph Freshness
- Built from commit: `165969db`
- Run `git rev-parse HEAD` and compare to check if the graph is stale.
- Run `graphify update .` after code changes (no API cost).

## Community Hubs (Navigation)
- UcloudFsDriver
- EphemeralReadHandle
- WinFsp Driver & FFI Callbacks
- client.rs
- In-Memory Routing Table
- Account Quota Rate Limiter
- Placement Engine & Chunking
- OS Error Mapping & Panic Guard
- MemoryBackpressureValve
- Cryptographic Credential Vault
- arc
- wiremock HTTP Mock Server
- OAuth Loopback & Token Manager
- System Rules & Architecture Laws
- DeltaSyncEngine
- SharedBlockCache
- src/main.rs
- s3.rs
- Interactive Chunking Prompter
- Adversarial Delta Sync Tests
- vfs_lifecycle.rs
- Project Plan & Phase Gates
- ShellNotifier
- cmd_login
- AppState
- Chaos Network Fault Tests
- Overwrite Integrity Tests
- src-tauri/src/main.rs
- DropboxClient
- Property & Concurrency Testing
- Code Review Skill
- Incident Response Skill
- Architecture Decision Records
- Deploy Checklist Skill
- Technical Documentation Skill
- Optimistic Concurrency & ArcSwap
- Structured Debugging Skill
- DashMap Lock Ordering
- Standup Workflow Skill
- System Design Skill
- Tech Debt Prioritization
- ucloud-fs
- improvements_verification.rs
- GoogleDriveClient
- 4. Functional Requirements
- driver.rs
- .cleanup
- VfsError
- package.json
- App.tsx
- .get_or_fetch_block
- ProviderClient
- WindowsShellNotifier
- tauri.conf.json
- compilerOptions
- bytes::Bytes
- 4. Detailed Implementation Plan
- App
- 2. Step-by-Step Execution Sequence
- main.tsx
- Bytes
- default.json
- winfsp_real_mount.rs
- scripts
- Software Requirements Document (SRD): `ucloud-fs`
- ucloud-fs (v0.1.0)
- EphemeralWriteHandle
- 2. Core Subsystems
- ProviderKind
- Changelog
- read_window.rs
- sync.rs
- VfsError
- onedrive.rs
- SharedInodeBlockCache
- .execute_vfs_op
- ucloud-fs v3.0.1 Polish & Onboarding Plan
- ShellNotifier
- AccountCredentials
- SingleAccountByteSource

## God Nodes (most connected - your core abstractions)
1. `VfsError` - 219 edges
2. `UcloudFsDriver` - 85 edges
3. `InMemoryRoutingTable` - 71 edges
4. `ProviderClient` - 57 edges
5. `DeltaSyncEngine` - 48 edges
6. `MultiTierLimiter` - 45 edges
7. `PlacementEngine` - 45 edges
8. `GoogleDriveClient` - 43 edges
9. `SessionController` - 39 edges
10. `EphemeralReadHandle` - 38 edges

## Surprising Connections (you probably didn't know these)
- `Goals` --references--> `SettingsView()`  [INFERRED]
  design_draft.md → ui/src/App.tsx
- `2.3 Upload Routing & Striping (`src/routing/placement.rs`)` --references--> `RoutingMode`  [INFERRED]
  docs/ARCHITECTURE.md → ui/src/types.ts
- `Component 3: Storage Breakdown by File Type (`InMemoryRoutingTable`)` --references--> `DriveView()`  [INFERRED]
  docs/designs/v3_0_upgrade_plan.md → ui/src/App.tsx
- `Component 4: Round-Robin Upload Routing Policy` --references--> `SettingsView()`  [INFERRED]
  docs/designs/v3_0_upgrade_plan.md → ui/src/App.tsx
- `Component 2: Per-Account Health, Error Status & Concurrent Quota Refresh` --references--> `AccountInfo`  [INFERRED]
  docs/designs/v3_0_upgrade_plan.md → ui/src/types.ts

## Import Cycles
- 1-file cycle: `src/vfs/driver_winfsp.rs -> src/vfs/driver_winfsp.rs`
- 1-file cycle: `src/vfs/notify.rs -> src/vfs/notify.rs`
- 2-file cycle: `src/routing/sync.rs -> src/vfs/driver.rs -> src/routing/sync.rs`

## Hyperedges (group relationships)
- **Rust VFS Deadlock Prevention Rules** — _agents_skills_rust_vfs_concurrency_hygiene_skill_no_io_under_lock, _agents_skills_rust_vfs_concurrency_hygiene_skill_no_guard_across_await, _agents_skills_rust_vfs_concurrency_hygiene_skill_global_lock_ordering [EXTRACTED 1.00]
- **ucloud-fs OAuth & Encrypted Vault Flow** — readme_ucloud_fs, readme_zeroized_encrypted_vault, readme_oauth_pkce_credentials [EXTRACTED 1.00]
- **ucloud-fs VFS I/O and Routing Pipeline** — src_vfs_driver_winfsp, src_vfs_driver, src_routing_table, src_routing_placement, src_network_client [EXTRACTED 1.00]
- **Unified Cloud VFS Non-Negotiable Safety & Anti-Hang Rails** — _agents_plan_project_plan_anti_hang_timeout_law, _agents_plan_project_plan_ffi_panic_containment_law, _agents_plan_project_plan_single_guard_lock_hierarchy, _agents_plan_project_plan_zero_production_panics_law, _agents_plan_project_plan_path_sandbox_noise_filter [EXTRACTED 1.00]
- **10-Hour Cryptographic Session & Zero-Residue Teardown Lifecycle** — _agents_plan_project_plan_memory_locked_vault, _agents_plan_project_plan_pkce_oauth_loopback, _agents_plan_project_plan_ten_hour_session_controller, _agents_plan_project_plan_lock_free_inode_routing_table [EXTRACTED 1.00]
- **Zero-Disk Placement & Ephemeral Streaming Pipeline** — _agents_plan_project_plan_smart_placement_engine, _agents_plan_project_plan_multi_account_chunk_striping, _agents_plan_project_plan_ephemeral_read_window, _agents_plan_project_plan_resumable_write_spool, _agents_plan_project_plan_global_ram_backpressure_valve [EXTRACTED 1.00]

## Communities (87 total, 25 thin omitted)

### Community 0 - "UcloudFsDriver"
Cohesion: 0.13
Nodes (4): EventSink, should_emit_read_access(), UcloudFsDriver, VolumeInfo

### Community 1 - "EphemeralReadHandle"
Cohesion: 0.13
Nodes (7): EphemeralReadHandle, .DEFAULT_FORWARD_CAPACITY, .DEFAULT_TAIL_CAPACITY, .EXPANDED_TAIL_THRESHOLD_OFFSET, .LOOK_BEHIND_MARGIN, .TAIL_THRESHOLD_OFFSET, test_continuous_video_playback_zero_stalls_and_interleaved_av()

### Community 2 - "WinFsp Driver & FFI Callbacks"
Cohesion: 0.08
Nodes (50): Foreground OS Filesystem Threads, DirEntry, can_delete_cb(), cleanup_cb(), close_cb(), create_cb(), FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE (+42 more)

### Community 3 - "client.rs"
Cohesion: 0.10
Nodes (22): ChunkUploadResult, Complete, Incomplete, GoogleAbout, GoogleChangeItem, GoogleChangesList, GoogleFileInput, GoogleFileList (+14 more)

### Community 4 - "In-Memory Routing Table"
Cohesion: 0.07
Nodes (19): hydrate_provider_account(), HydratedAccountData, VirtualInode, hydrate_account_into_table(), InMemoryRoutingTable, .ROOT_INO, is_photo_ext(), is_video_ext() (+11 more)

### Community 5 - "Account Quota Rate Limiter"
Cohesion: 0.07
Nodes (18): AccountLimiter, ApiPermitGuard, MultiTierLimiter, .DEFAULT_BACKPRESSURE_TIMEOUT, .DEFAULT_GLOBAL_QUOTA_PER_SEC, .DEFAULT_PER_ACCOUNT_CONCURRENCY, .DEFAULT_PER_ACCOUNT_QUOTA_PER_SEC, QuotaCost (+10 more)

### Community 6 - "Placement Engine & Chunking"
Cohesion: 0.05
Nodes (27): Cross-Platform Path Edge Cases, FileManifest, OversizedFileChunker, StreamingStripedUpload, UploadedChunk, AccountQuota, CHUNK_SIZE, ChunkAssignment (+19 more)

### Community 7 - "OS Error Mapping & Panic Guard"
Cohesion: 0.05
Nodes (22): EACCES, EBUSY, EIO, ENETDOWN, ENOENT, ENOSPC, ENOTSUP, EPERM (+14 more)

### Community 8 - "MemoryBackpressureValve"
Cohesion: 0.18
Nodes (6): MemoryBackpressureValve, .DEFAULT_MAX_CEILING_BYTES, MemoryReservation, test_valve_acquire_release_and_ceiling(), DEFAULT_FLUSH_THRESHOLD, GOOGLE_CHUNK_ALIGNMENT

### Community 9 - "Cryptographic Credential Vault"
Cohesion: 0.09
Nodes (13): decrypt_credentials(), dpapi_protect(), dpapi_unprotect(), encrypt_credentials(), KEY_LEN, KeyDerivationParams, MemoryLockGuard, NONCE_LEN (+5 more)

### Community 10 - "arc"
Cohesion: 0.14
Nodes (6): NewFileParams, StorageLocation, SingleAccount, StripedManifest, VirtualDirectory, VirtualWarningNote

### Community 11 - "wiremock HTTP Mock Server"
Cohesion: 0.22
Nodes (4): Stateful Resumable Upload Simulation, toxiproxy / Custom TCP Fault Proxy, wiremock HTTP Mock Server, Testing Pyramid

### Community 12 - "OAuth Loopback & Token Manager"
Cohesion: 0.05
Nodes (23): AccountTokenManager, capture_loopback_code(), DEFAULT_DROPBOX_AUTH_ENDPOINT, DEFAULT_DROPBOX_TOKEN_ENDPOINT, DEFAULT_GOOGLE_AUTH_ENDPOINT, DEFAULT_GOOGLE_TOKEN_ENDPOINT, DEFAULT_ONEDRIVE_AUTH_ENDPOINT, DEFAULT_ONEDRIVE_TOKEN_ENDPOINT (+15 more)

### Community 13 - "System Rules & Architecture Laws"
Cohesion: 0.10
Nodes (18): Real-Time Cloud-to-Local Delta Sync (src/routing/sync.rs), Ephemeral 8 MB Sliding Read Window & 256 KB Tail Slot (src/stream/read_window.rs), Lock-Free In-Memory DNS Routing Table (src/routing/inode.rs), Memory-Locked Cryptographic Vault (src/security/vault.rs), 16 MB Multi-Account Chunk Striping & .ucloud_manifest.json, Three-Layer Quota Rate Limiter (src/network/limiter.rs), Non-Blocking Native OS Permission Prompt (src/vfs/prompt.rs), Sandboxed OS VFS Driver Adapter (driver_winfsp.rs / driver_fuse.rs) (+10 more)

### Community 14 - "DeltaSyncEngine"
Cohesion: 0.11
Nodes (8): DeltaSyncEngine, .DEFAULT_POLL_INTERVAL, .SELF_ECHO_TTL, format_notify_path(), LocalMutationKind, Delete, Upsert, SyncStats

### Community 15 - "SharedBlockCache"
Cohesion: 0.12
Nodes (3): WritePending, SharedBlockCache, test_cached_ram_bytes_and_event_sink()

### Community 16 - "src/main.rs"
Cohesion: 0.09
Nodes (26): CLIENT_CREDENTIALS_FILE, cmd_clear_accounts(), cmd_mount(), cmd_prune_accounts(), cmd_remove_account(), cmd_status(), cmd_test_live(), decrypt_vault_payload() (+18 more)

### Community 17 - "s3.rs"
Cohesion: 0.07
Nodes (20): canonical_query_string(), DEFAULT_S3_QUOTA_BYTES, derive_sigv4_key(), FOLDER_MIME, hmac_sha256(), HmacSha256, ListObjectsPage, MIN_MULTIPART_PART_BYTES (+12 more)

### Community 18 - "Interactive Chunking Prompter"
Cohesion: 0.13
Nodes (6): AutoAcceptPrompter, AutoRejectPrompter, BoxFuture, ChunkPrompter, NativeModalPrompter, .DEFAULT_CACHE_TTL

### Community 19 - "Adversarial Delta Sync Tests"
Cohesion: 0.20
Nodes (11): setup_test_env(), test_adversarial_nested_collision_and_unknown_parent_preservation(), test_adversarial_nested_parent_preservation_and_shell_notification_paths(), test_delete_while_reading_race_condition(), test_delta_sync_collision_multi_iteration_stress_matrix(), test_delta_sync_preserves_disambiguated_folder_and_file_names(), test_remote_creation_and_update(), test_self_echo_suppression() (+3 more)

### Community 20 - "vfs_lifecycle.rs"
Cohesion: 0.09
Nodes (10): ResumableUploadMockResponder, synthetic_byte_at(), SyntheticRangeResponder, GeneralGetResponder, MockCloudStorage, ResumableChunkPutResponder, ResumableInitiateResponder, setup_mock_server() (+2 more)

### Community 21 - "Project Plan & Phase Gates"
Cohesion: 0.11
Nodes (10): Unified Cloud VFS Router (ucloud-fs), Phase 1: Cryptographic Login & 10-Hour Session Gatekeeper, Phase 2: Quota-Aware Rate Limiter & Google Drive HTTP/2 Client, Phase 3: Ephemeral In-Memory DNS Routing Table, Phase 4: Smart Placement Engine & .READ_WARNING.txt Chunker, Phase 5: Real-Time Cloud-to-Local Delta Sync (changes.list), Phase 6: Sandboxed OS VFS Mount & Sliding Window Streaming, Phase 7: Cybersecurity Audit & Release Verification (+2 more)

### Community 23 - "cmd_login"
Cohesion: 0.31
Nodes (15): clear_saved_client_credentials(), cmd_login(), cmd_set_credentials(), get_default_client_id(), get_default_client_secret(), load_provider_saved_credentials(), load_saved_client_credentials(), normalize_credential_id() (+7 more)

### Community 24 - "AppState"
Cohesion: 0.27
Nodes (18): provider_oauth_endpoints(), add_account(), add_s3_account(), AppState, cancel_oauth(), ensure_unmounted(), get_state(), hydrate_provider() (+10 more)

### Community 26 - "Overwrite Integrity Tests"
Cohesion: 0.38
Nodes (8): delete_requests_for(), failed_striped_overwrite_keeps_original_file(), Harness, harness(), MB, seed_old_file(), successful_overwrite_replaces_entry_and_deletes_old_cloud_copy(), write_all()

### Community 27 - "src-tauri/src/main.rs"
Cohesion: 0.06
Nodes (11): AccountInfo, BackendState, DEFAULT_GOOGLE_CLIENT_ID, DEFAULT_GOOGLE_CLIENT_SECRET, DPAPI_VAULT_MAGIC, main(), MountRuntime, OauthCancelGuard (+3 more)

### Community 29 - "Property & Concurrency Testing"
Cohesion: 0.33
Nodes (5): cargo-fuzz (libFuzzer), loom, proptest, proptest-regressions Directory, VFS Concurrency Diagnostics

### Community 30 - "Code Review Skill"
Cohesion: 0.40
Nodes (5): /code-review Skill, Code Review Correctness Dimension, Code Review Maintainability Dimension, Code Review Performance Dimension, Code Review Security Dimension

### Community 31 - "Incident Response Skill"
Cohesion: 0.50
Nodes (3): Four-Phase Incident Lifecycle (Triage, Communicate, Mitigate, Postmortem), /incident-response Skill, Incident Severity Classification (SEV1-SEV4)

### Community 32 - "Architecture Decision Records"
Cohesion: 0.67
Nodes (3): Architecture Decision Record (ADR) Format, /architecture Skill, system-design Skill

### Community 46 - "improvements_verification.rs"
Cohesion: 0.19
Nodes (8): build_driver(), MB, mount_strict_mock(), StrictMockCloud, test_streaming_striped_upload_rehydration_and_full_delete(), test_token_auto_refresh_and_fail_fast_upload_init(), test_workspace_url_shortcut_and_lazy_open_and_multipage_sync(), test_zero_byte_commit_and_overwrite_and_rename_rollback()

### Community 47 - "GoogleDriveClient"
Cohesion: 0.14
Nodes (6): GoogleDriveClient, .DEFAULT_BASE_URL, .DEFAULT_UPLOAD_BASE_URL, test_client_about_and_start_page_token(), test_client_files_list_pagination(), test_client_resumable_upload_workflow()

### Community 48 - "4. Functional Requirements"
Cohesion: 0.20
Nodes (10): 4. Functional Requirements, FR-1: Authentication & Credential Management, FR-2: Virtual Filesystem & Windows Explorer Integration, FR-3: Multi-Cloud Storage Pooling, Routing & Disambiguation, FR-4: File Chunking & Cross-Provider Striping, FR-5: Streaming Engine, Backpressure & Optional Offline Cache, FR-6: Background Delta Sync & Conflict Handling, FR-7: Desktop GUI & System Tray Application (`[Future Scope]`) (+2 more)

### Community 49 - "driver.rs"
Cohesion: 0.12
Nodes (12): CachedBlockEntry, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, HandleState, Directory, ReadShared, ReadVirtual (+4 more)

### Community 52 - "package.json"
Cohesion: 0.13
Nodes (21): tailwindcss, @tailwindcss/vite, @tauri-apps/cli, @types/react, @types/react-dom, typescript, vite, @vitejs/plugin-react (+13 more)

### Community 53 - "App.tsx"
Cohesion: 0.16
Nodes (10): 2. Technical Plan & Architecture, AccountsView(), DriveView(), providerMeta(), TABS, BackendState, DeckTab, formatGb() (+2 more)

### Community 54 - ".get_or_fetch_block"
Cohesion: 0.26
Nodes (3): CachedByteSource, DriverDependencies, HotHeaderCacheEntry

### Community 55 - "ProviderClient"
Cohesion: 0.14
Nodes (7): dispatch_account!, ProviderClient, Dropbox, GoogleDrive, Multi, OneDrive, S3

### Community 57 - "tauri.conf.json"
Cohesion: 0.12
Nodes (16): app, security, windows, build, beforeBuildCommand, beforeDevCommand, devUrl, frontendDist (+8 more)

### Community 58 - "compilerOptions"
Cohesion: 0.13
Nodes (14): compilerOptions, allowImportingTsExtensions, isolatedModules, jsx, lib, module, moduleDetection, moduleResolution (+6 more)

### Community 59 - "bytes::Bytes"
Cohesion: 0.22
Nodes (5): bytes::Bytes, bytes::BytesMut, Streaming Performance Profiling, tokio_util Stream Adapters & Buf::chain, SharedBlockCache & Paced Readahead Engine

### Community 60 - "4. Detailed Implementation Plan"
Cohesion: 0.12
Nodes (20): Added, 1. Overview, Goals & Non-Goals, 2. Technical Plan & Architecture, 3. Alternatives Considered, 4. Detailed Implementation Plan, Component 1: S3-Compatible Storage Provider (`src/network/s3.rs`), Component 2: Per-Account Health, Error Status & Concurrent Quota Refresh, Component 3: Storage Breakdown by File Type (`InMemoryRoutingTable`) (+12 more)

### Community 61 - "App"
Cohesion: 0.22
Nodes (11): Component 5: Accounts UX, Cancellable OAuth, Refresh Indicator & Activity Deduplication, ActivityView(), App(), handleAddAccount(), handleRefreshAccounts(), handleRemoveAccount(), handleSyncNow(), handleToggleMount() (+3 more)

### Community 62 - "2. Step-by-Step Execution Sequence"
Cohesion: 0.25
Nodes (8): 1. Key Architectural Decisions (Research-Backed & Approved), 2. Step-by-Step Execution Sequence, 3. Saved Research Notes & Provider API Constraints, Stage 1: Pure Refactor (`ProviderClient` Wrapping Google Drive Only + 20 MiB Alignment), Stage 2: Striping Guardrails, `.ucloud-fs/` Manifests & Cloud-Native Docs, Stage 3: OneDrive & Dropbox Clients + Multi-Provider OAuth, v2.0 Implementation Plan: Zero-Regression Multi-Cloud & Striping Guardrails, ProviderKind

### Community 63 - "main.tsx"
Cohesion: 0.25
Nodes (7): react, react-dom, @tauri-apps/api, dependencies, react@^19.0.0, react-dom@^19.0.0, @tauri-apps/api@^2.2.0

### Community 64 - "Bytes"
Cohesion: 0.22
Nodes (3): BoxFuture, MockByteSource, StripedManifestByteSource

### Community 65 - "default.json"
Cohesion: 0.33
Nodes (5): description, identifier, permissions, $schema, windows

### Community 66 - "winfsp_real_mount.rs"
Cohesion: 0.24
Nodes (7): find_available_drive_letter(), GeneralGetResponder, MockCloudStorage, ResumableChunkPutResponder, ResumableInitiateResponder, setup_mock_server(), test_winfsp_real_kernel_mount()

### Community 67 - "scripts"
Cohesion: 0.40
Nodes (5): scripts, build, dev, preview, tauri

### Community 70 - "Software Requirements Document (SRD): `ucloud-fs`"
Cohesion: 0.15
Nodes (12): 1. Purpose & Scope, 2.1 Vision, 2.2 Target Personas, 2.3 Core Design Principles, 2. Product Vision & Target Users, 3.1 Platform Scope, 3. System Architecture Overview, 5. Security & Privacy Requirements (+4 more)

### Community 71 - "ucloud-fs (v0.1.0)"
Cohesion: 0.22
Nodes (6): ucloud-fs CLI Command Reference, Collision Disambiguation, 3-Pass Topological Delta Sync, ucloud-fs (v0.1.0), WinFsp (v2.0+), Zeroized Encrypted Vault

### Community 72 - "EphemeralWriteHandle"
Cohesion: 0.14
Nodes (3): CommitWriteResult, EphemeralWriteHandle, test_write_spool_out_of_order_and_backward_seek()

### Community 73 - "2. Core Subsystems"
Cohesion: 0.25
Nodes (7): 1. High-Level Overview, 2.1 Virtual Filesystem & Memory Management (`src/vfs/`, `src/stream/`), 2.2 Multi-Cloud Dispatch & S3 Integration (`src/network/`), 2.3 Upload Routing & Striping (`src/routing/placement.rs`), 2.4 Sync, Health & Security (`src/routing/sync.rs`, `src/security/`, `src-tauri/src/main.rs`), 2. Core Subsystems, ucloud-fs v3.0 Architecture

### Community 74 - "ProviderKind"
Cohesion: 0.33
Nodes (5): ProviderKind, Dropbox, GoogleDrive, OneDrive, S3

### Community 75 - "Changelog"
Cohesion: 0.22
Nodes (8): [1.0.0] - 2026-11-27, [2.0.0] - 2026-11-28, [3.0.0] - 2026-11-30, Added, Added, Changed, Changelog, Fixed

### Community 76 - "read_window.rs"
Cohesion: 0.27
Nodes (6): ByteSource, SyntheticByteSource, test_partial_overlap_never_corrupts_offsets(), test_progressive_fast_start_and_hot_header_cache(), test_read_window_coalescing_and_eviction(), test_tail_seek_preserves_forward_window()

### Community 77 - "sync.rs"
Cohesion: 0.19
Nodes (4): Background Tokio Tasks, BackoffConfig, parse_rfc3339_unix(), DEFAULT_MAX_STAGING_CAPACITY

### Community 78 - "VfsError"
Cohesion: 0.14
Nodes (12): VfsError, AlternateDataStreamIgnored, DiskFull, InternalFault, InvalidSeekOrOutOfOrderWrite, NetworkOffline, NotFound, PathTraversalBlocked (+4 more)

### Community 80 - "onedrive.rs"
Cohesion: 0.26
Nodes (10): DEFAULT_GRAPH_BASE_URL, FOLDER_MIME, GraphDeltaResponse, GraphDrive, GraphDriveItem, GraphFileFacet, GraphOwner, GraphParentRef (+2 more)

### Community 81 - "SharedInodeBlockCache"
Cohesion: 0.23
Nodes (4): CachedByteSource, SharedInodeBlockCache, .BLOCK_SIZE, test_multi_handle_shared_inode_cache_deduplication()

### Community 83 - "ucloud-fs v3.0.1 Polish & Onboarding Plan"
Cohesion: 0.25
Nodes (7): 1. Overview, Goals & Non-Goals, 3. Alternatives Considered, 4. Verification Plan, Goals, Non-Goals, The Problem, ucloud-fs v3.0.1 Polish & Onboarding Plan

### Community 85 - "AccountCredentials"
Cohesion: 0.40
Nodes (3): AccountCredentials, build_provider_client_for_cred(), build_s3_client()

## Knowledge Gaps
- **79 isolated node(s):** `ucloud-fs`, `ucloud-fs-desktop`, `SessionLocked`, `NotFound`, `PermissionDenied` (+74 more)
  These have ≤1 connection - possible missing edges or undocumented components. (Counts symbols only; 474 node(s) total have ≤1 connection when file, concept and rationale nodes are included.)
- **25 thin communities (<3 nodes) omitted from report** — run `graphify query` to explore isolated nodes.

## Suggested Questions
_Questions this graph is uniquely positioned to answer:_

- **Why does `VfsError` connect `VfsError` to `UcloudFsDriver`, `EphemeralReadHandle`, `WinFsp Driver & FFI Callbacks`, `client.rs`, `In-Memory Routing Table`, `Account Quota Rate Limiter`, `Placement Engine & Chunking`, `OS Error Mapping & Panic Guard`, `Cryptographic Credential Vault`, `OAuth Loopback & Token Manager`, `DeltaSyncEngine`, `SharedBlockCache`, `src/main.rs`, `s3.rs`, `Interactive Chunking Prompter`, `cmd_login`, `Overwrite Integrity Tests`, `DropboxClient`, `GoogleDriveClient`, `driver.rs`, `.cleanup`, `VfsError`, `.get_or_fetch_block`, `ProviderClient`, `Bytes`, `EphemeralWriteHandle`, `read_window.rs`, `sync.rs`, `onedrive.rs`, `.execute_vfs_op`, `SingleAccountByteSource`?**
  _High betweenness centrality (0.269) - this node is a cross-community bridge._
- **What connects `ucloud-fs`, `ucloud-fs-desktop`, `SessionLocked` to the rest of the system?**
  _79 weakly-connected nodes found - possible documentation gaps or missing edges._
- **Should `UcloudFsDriver` be split into smaller, more focused modules?**
  _Cohesion score 0.1341991341991342 - nodes in this community are weakly interconnected._
- **Why does `ucloud-fs (v0.1.0)` connect `ucloud-fs (v0.1.0)` to `2. Core Subsystems`, `Changelog`, `Software Requirements Document (SRD): `ucloud-fs``, `bytes::Bytes`?**
  _High betweenness centrality (0.169) - this node is a cross-community bridge._
- **Should `EphemeralReadHandle` be split into smaller, more focused modules?**
  _Cohesion score 0.12698412698412698 - nodes in this community are weakly interconnected._
- **Should `WinFsp Driver & FFI Callbacks` be split into smaller, more focused modules?**
  _Cohesion score 0.07950310559006211 - nodes in this community are weakly interconnected._
- **Should `client.rs` be split into smaller, more focused modules?**
  _Cohesion score 0.1021021021021021 - nodes in this community are weakly interconnected._