#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::{HashSet, VecDeque};
use std::io::ErrorKind;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dashmap::DashMap;
use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, PhysicalPosition, State};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinSet;

use ucloud_fs::network::client::{GoogleDriveClient, HydratedAccountData};
use ucloud_fs::network::dropbox::DropboxClient;
use ucloud_fs::network::limiter::MultiTierLimiter;
use ucloud_fs::network::onedrive::OneDriveClient;
use ucloud_fs::network::provider::{ProviderClient, ProviderKind};
use ucloud_fs::network::s3::{S3Client, S3Config, DEFAULT_S3_QUOTA_BYTES};
use ucloud_fs::routing::placement::{PlacementEngine, RoutingMode};
use ucloud_fs::routing::sync::DeltaSyncEngine;
use ucloud_fs::routing::table::{hydrate_account_into_table, StorageBreakdown};
use ucloud_fs::routing::InMemoryRoutingTable;
use ucloud_fs::security::oauth::{
    capture_loopback_code, exchange_code_for_tokens, generate_csrf_state, generate_pkce,
    provider_oauth_endpoints, refresh_access_token, unlock_superuser_google_oauth, url_encode,
    AccountTokenManager,
};
use ucloud_fs::security::session::SessionController;
use ucloud_fs::security::vault::{dpapi_protect, dpapi_unprotect, AccountCredentials};
use ucloud_fs::stream::backpressure::MemoryBackpressureValve;
use ucloud_fs::vfs::driver::{DriverDependencies, UcloudFsDriver};
use ucloud_fs::vfs::driver_winfsp::{normalize_mount_point, WinFspMountGuard, WinFspMountOptions};
use ucloud_fs::vfs::notify::{ShellNotifier, WindowsShellNotifier};
use ucloud_fs::vfs::prompt::{ChunkPrompter, NativeModalPrompter};

const VAULT_FILE: &str = "vault.enc";
const DPAPI_VAULT_MAGIC: &[u8] = b"UCLOUD_DPAPI_V1:";
const QUOTA_STALE_SECS: u64 = 300;

#[derive(Debug, Clone, Serialize)]
struct AccountInfo {
    account_id: String,
    provider: ProviderKind,
    used_bytes: u64,
    limit_bytes: u64,
    healthy: bool,
    last_error: Option<String>,
    last_synced_unix: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
struct TelemetrySnapshot {
    ram_used_bytes: usize,
    ram_ceiling_bytes: usize,
    indexed_inodes: usize,
    session_elapsed_secs: u64,
    recent_events: Vec<String>,
    breakdown: StorageBreakdown,
    pending_uploads: usize,
    pending_deletes: usize,
    throttled_accounts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct BackendState {
    accounts: Vec<AccountInfo>,
    is_mounted: bool,
    is_mounting: bool,
    mount_pages_loaded: u32,
    mount_files_loaded: u64,
    mount_elapsed_secs: u64,
    drive_letter: String,
    volume_label: String,
    enable_striping: bool,
    high_security_mode: bool,
    status_banner: String,
    telemetry: TelemetrySnapshot,
}

struct MountRuntime {
    drive_letter: String,
    volume_label: String,
    enable_striping: bool,
    high_security_mode: bool,
    shutdown_tx: oneshot::Sender<()>,
    poll_handle: tokio::task::JoinHandle<()>,
    driver: Arc<UcloudFsDriver>,
    sync_engine: Arc<DeltaSyncEngine>,
    placement_engine: Arc<PlacementEngine>,
    client: ProviderClient,
    account_ids: Vec<(String, ProviderKind)>,
    routing_table: Arc<InMemoryRoutingTable>,
    session: Arc<SessionController>,
}

struct MountAttempt {
    id: u64,
    cancel_tx: watch::Sender<bool>,
    pages_loaded: Arc<AtomicU32>,
    files_loaded: Arc<AtomicU64>,
    started_at: Instant,
}

struct AppState {
    mount: tokio::sync::Mutex<Option<MountRuntime>>,
    mount_op_lock: tokio::sync::Mutex<()>,
    mount_attempt: Mutex<Option<MountAttempt>>,
    next_mount_id: AtomicU64,
    cached_accounts: Mutex<Vec<AccountInfo>>,
    events: Arc<Mutex<VecDeque<String>>>,
    refresh_lock: tokio::sync::Mutex<()>,
    oauth_cancel: Mutex<Option<(u64, watch::Sender<bool>)>>,
    next_oauth_id: AtomicU64,
    last_tray_blur: Mutex<Option<Instant>>,
}

impl AppState {
    fn new() -> Self {
        Self {
            mount: tokio::sync::Mutex::new(None),
            mount_op_lock: tokio::sync::Mutex::new(()),
            mount_attempt: Mutex::new(None),
            next_mount_id: AtomicU64::new(1),
            cached_accounts: Mutex::new(Vec::new()),
            events: Arc::new(Mutex::new(VecDeque::with_capacity(100))),
            refresh_lock: tokio::sync::Mutex::new(()),
            oauth_cancel: Mutex::new(None),
            next_oauth_id: AtomicU64::new(1),
            last_tray_blur: Mutex::new(None),
        }
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn push_event(events: &Arc<Mutex<VecDeque<String>>>, msg: impl AsRef<str>) {
    let secs = now_unix_secs() % 86_400;
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    let line = format!("[{h:02}:{m:02}:{s:02}] {}", msg.as_ref());
    let mut q = events.lock().unwrap_or_else(|e| e.into_inner());
    while q.len() >= 100 {
        q.pop_front();
    }
    q.push_back(line);
}

fn load_vault_creds() -> Result<Vec<AccountCredentials>, String> {
    let Ok(payload) = std::fs::read(VAULT_FILE) else {
        return Ok(Vec::new());
    };
    if let Some(cipher) = payload.strip_prefix(DPAPI_VAULT_MAGIC) {
        let pt = dpapi_unprotect(cipher).map_err(|e| e.to_string())?;
        serde_json::from_slice::<Vec<AccountCredentials>>(&pt).map_err(|e| e.to_string())
    } else {
        Err("Vault is passphrase-encrypted; run CLI login/mount or unlock first.".to_string())
    }
}

fn save_vault_creds(creds: &[AccountCredentials]) -> Result<(), String> {
    let json = serde_json::to_vec(creds).map_err(|e| e.to_string())?;
    let cipher = dpapi_protect(&json).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(DPAPI_VAULT_MAGIC.len() + cipher.len());
    out.extend_from_slice(DPAPI_VAULT_MAGIC);
    out.extend_from_slice(&cipher);
    std::fs::write(VAULT_FILE, out).map_err(|e| e.to_string())
}

fn build_s3_client(cred: &AccountCredentials, limiter: Arc<MultiTierLimiter>) -> Result<S3Client, String> {
    let cfg = S3Config {
        account_id: cred.account_id.clone(),
        bucket: cred.s3_bucket.clone().unwrap_or_default(),
        region: cred.s3_region.clone().unwrap_or_else(|| "us-east-1".to_string()),
        endpoint: cred.s3_endpoint.clone(),
        prefix: cred.s3_prefix.clone().unwrap_or_default(),
        access_key_id: cred.s3_access_key_id.clone().unwrap_or_default(),
        secret_access_key: cred.s3_secret_access_key.clone().unwrap_or_default(),
        force_path_style: cred.s3_force_path_style,
        quota_bytes: cred.s3_quota_bytes.unwrap_or(DEFAULT_S3_QUOTA_BYTES),
    };
    S3Client::new(cfg, limiter).map_err(|e| e.to_string())
}

fn build_provider_client_for_cred(
    cred: &AccountCredentials,
    limiter: &Arc<MultiTierLimiter>,
    gdrive: &Arc<GoogleDriveClient>,
    onedrive: &Arc<OneDriveClient>,
    dropbox: &Arc<DropboxClient>,
) -> Result<ProviderClient, String> {
    match cred.provider {
        ProviderKind::GoogleDrive => Ok(ProviderClient::GoogleDrive(Arc::clone(gdrive))),
        ProviderKind::OneDrive => Ok(ProviderClient::OneDrive(Arc::clone(onedrive))),
        ProviderKind::Dropbox => Ok(ProviderClient::Dropbox(Arc::clone(dropbox))),
        ProviderKind::S3 => Ok(ProviderClient::S3(Arc::new(build_s3_client(
            cred,
            Arc::clone(limiter),
        )?))),
    }
}

async fn wait_for_cancel(rx: &mut Option<watch::Receiver<bool>>) {
    match rx {
        Some(r) => {
            if *r.borrow() {
                return;
            }
            let _ = r.changed().await;
        }
        None => std::future::pending().await,
    }
}

async fn hydrate_provider(
    client: &ProviderClient,
    account_id: &str,
    access_token: &str,
    default_limit: u64,
    mut cancel_rx: Option<watch::Receiver<bool>>,
    pages_loaded: Option<&AtomicU32>,
    files_loaded: Option<&AtomicU64>,
) -> Result<HydratedAccountData, String> {
    let about = tokio::select! {
        biased;
        _ = wait_for_cancel(&mut cancel_rx) => return Err("Mount cancelled".to_string()),
        res = client.get_about(account_id, access_token) => res.map_err(|e| e.to_string())?,
    };
    let start_page_token = tokio::select! {
        biased;
        _ = wait_for_cancel(&mut cancel_rx) => return Err("Mount cancelled".to_string()),
        res = client.get_start_page_token(account_id, access_token) => res.map_err(|e| e.to_string())?,
    };
    let mut files = Vec::new();
    let mut page_token: Option<String> = None;
    loop {
        let page = tokio::select! {
            biased;
            _ = wait_for_cancel(&mut cancel_rx) => return Err("Mount cancelled".to_string()),
            res = client.list_files_page(account_id, access_token, page_token.as_deref(), 1000) => {
                res.map_err(|e| e.to_string())?
            }
        };
        if let Some(p) = pages_loaded {
            p.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(f) = files_loaded {
            f.fetch_add(page.files.len() as u64, Ordering::Relaxed);
        }
        files.extend(page.files);
        match page.next_page_token {
            Some(next) if !next.is_empty() => page_token = Some(next),
            _ => break,
        }
    }
    let storage_limit_bytes = about
        .storage_quota
        .as_ref()
        .and_then(|q| q.limit.as_deref())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(default_limit);
    let storage_used_bytes = about
        .storage_quota
        .as_ref()
        .and_then(|q| q.usage.as_deref())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    Ok(HydratedAccountData {
        account_id: account_id.to_string(),
        user_email: about.user.and_then(|u| u.email_address),
        storage_limit_bytes,
        storage_used_bytes,
        start_page_token,
        files,
    })
}

async fn refresh_account_statuses(state: &AppState, force: bool) -> Result<Vec<AccountInfo>, String> {
    let _refresh_guard = state.refresh_lock.lock().await;
    let now = now_unix_secs();

    let existing_cache = state
        .cached_accounts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    let is_stale = existing_cache.is_empty()
        || existing_cache
            .iter()
            .any(|a| now.saturating_sub(a.last_synced_unix.unwrap_or(0)) > QUOTA_STALE_SECS);

    if !force && !is_stale {
        return Ok(existing_cache);
    }

    let mut creds = load_vault_creds()?;
    if creds.is_empty() {
        let mut g = state.cached_accounts.lock().unwrap_or_else(|e| e.into_inner());
        g.clear();
        return Ok(Vec::new());
    }

    // Check mounted routing table for S3 usage when !force so 5-min background ticks avoid ListObjectsV2.
    let (mounted_rt, mounted_placement) = {
        let m = state.mount.lock().await;
        if let Some(rt) = m.as_ref() {
            (Some(Arc::clone(&rt.routing_table)), Some(Arc::clone(&rt.placement_engine)))
        } else {
            (None, None)
        }
    };

    let limiter = Arc::new(MultiTierLimiter::new());
    let gdrive = Arc::new(GoogleDriveClient::new(Arc::clone(&limiter)).map_err(|e| e.to_string())?);
    let onedrive = Arc::new(OneDriveClient::new(Arc::clone(&limiter)).map_err(|e| e.to_string())?);
    let dropbox = Arc::new(DropboxClient::new(Arc::clone(&limiter)).map_err(|e| e.to_string())?);
    let http_client = reqwest::Client::new();

    struct RefreshOutcome {
        idx: usize,
        info: AccountInfo,
        updated_token: Option<(String, u64)>,
    }

    let mut join_set = JoinSet::new();
    for (idx, cred) in creds.iter().cloned().enumerate() {
        let limiter_c = Arc::clone(&limiter);
        let gdrive_c = Arc::clone(&gdrive);
        let onedrive_c = Arc::clone(&onedrive);
        let dropbox_c = Arc::clone(&dropbox);
        let http_c = http_client.clone();
        let rt_c = mounted_rt.clone();

        join_set.spawn(async move {
            let default_limit = cred
                .s3_quota_bytes
                .unwrap_or(if cred.provider == ProviderKind::S3 {
                    DEFAULT_S3_QUOTA_BYTES
                } else {
                    15 * 1024 * 1024 * 1024
                });

            if cred.provider == ProviderKind::S3
                && !force
                && let Some(rt) = rt_c
            {
                let used = rt.account_used_bytes(&cred.account_id);
                return RefreshOutcome {
                    idx,
                    info: AccountInfo {
                        account_id: cred.account_id.clone(),
                        provider: ProviderKind::S3,
                        used_bytes: used,
                        limit_bytes: default_limit,
                        healthy: true,
                        last_error: None,
                        last_synced_unix: Some(now),
                    },
                    updated_token: None,
                };
            }

            let mut active_token = cred.access_token.clone();
            let mut updated_token: Option<(String, u64)> = None;
            let mut token_err: Option<String> = None;

            if cred.provider != ProviderKind::S3 && now >= cred.expires_at_unix.saturating_sub(60) {
                if let Some(cid) = cred.client_id.as_deref() {
                    let csec = cred.client_secret.as_deref().unwrap_or("");
                    let (_, token_ep, _) = provider_oauth_endpoints(cred.provider);
                    match refresh_access_token(&http_c, token_ep, cid, csec, &cred.refresh_token).await {
                        Ok(refreshed) => {
                            active_token = refreshed.access_token.clone();
                            updated_token = Some((refreshed.access_token, now + refreshed.expires_in));
                        }
                        Err(e) => {
                            token_err = Some(format!("Token refresh failed: {e}"));
                        }
                    }
                } else {
                    token_err = Some("Token expired and no Client ID stored; re-authenticate".to_string());
                }
            }

            if let Some(err) = token_err {
                return RefreshOutcome {
                    idx,
                    info: AccountInfo {
                        account_id: cred.account_id.clone(),
                        provider: cred.provider,
                        used_bytes: 0,
                        limit_bytes: default_limit,
                        healthy: false,
                        last_error: Some(err),
                        last_synced_unix: Some(now),
                    },
                    updated_token: None,
                };
            }

            let pc = match build_provider_client_for_cred(&cred, &limiter_c, &gdrive_c, &onedrive_c, &dropbox_c) {
                Ok(c) => c,
                Err(e) => {
                    return RefreshOutcome {
                        idx,
                        info: AccountInfo {
                            account_id: cred.account_id.clone(),
                            provider: cred.provider,
                            used_bytes: 0,
                            limit_bytes: default_limit,
                            healthy: false,
                            last_error: Some(e),
                            last_synced_unix: Some(now),
                        },
                        updated_token,
                    };
                }
            };

            match pc.get_about(&cred.account_id, &active_token).await {
                Ok(about) => {
                    let (used, limit) = if let Some(q) = about.storage_quota {
                        (
                            q.usage.as_deref().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0),
                            q.limit.as_deref().and_then(|s| s.parse::<u64>().ok()).unwrap_or(default_limit),
                        )
                    } else {
                        (0, default_limit)
                    };
                    RefreshOutcome {
                        idx,
                        info: AccountInfo {
                            account_id: cred.account_id.clone(),
                            provider: cred.provider,
                            used_bytes: used,
                            limit_bytes: limit,
                            healthy: true,
                            last_error: None,
                            last_synced_unix: Some(now),
                        },
                        updated_token,
                    }
                }
                Err(e) => RefreshOutcome {
                    idx,
                    info: AccountInfo {
                        account_id: cred.account_id.clone(),
                        provider: cred.provider,
                        used_bytes: 0,
                        limit_bytes: default_limit,
                        healthy: false,
                        last_error: Some(e.to_string()),
                        last_synced_unix: Some(now),
                    },
                    updated_token,
                },
            }
        });
    }

    let mut outcomes = Vec::with_capacity(creds.len());
    while let Some(res) = join_set.join_next().await {
        if let Ok(out) = res {
            outcomes.push(out);
        }
    }
    outcomes.sort_by_key(|o| o.idx);

    let mut any_token_updated = false;
    let mut refreshed = Vec::with_capacity(outcomes.len());
    for out in outcomes {
        if let Some((new_tok, new_exp)) = out.updated_token {
            creds[out.idx].access_token = new_tok;
            creds[out.idx].expires_at_unix = new_exp;
            any_token_updated = true;
        }
        if let Some(pe) = &mounted_placement {
            pe.set_account_health(&out.info.account_id, out.info.healthy);
            if out.info.healthy {
                pe.update_used_bytes(&out.info.account_id, out.info.used_bytes);
            }
        }
        refreshed.push(out.info);
    }

    if any_token_updated {
        let _ = save_vault_creds(&creds);
    }

    *state.cached_accounts.lock().unwrap_or_else(|e| e.into_inner()) = refreshed.clone();
    Ok(refreshed)
}

#[tauri::command]
async fn get_state(state: State<'_, AppState>) -> Result<BackendState, String> {
    let accounts = refresh_account_statuses(&state, false).await.unwrap_or_else(|_| {
        state
            .cached_accounts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    });

    let events: Vec<String> = state
        .events
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect();

    let (is_mounting, mount_pages_loaded, mount_files_loaded, mount_elapsed_secs) = {
        let g = state.mount_attempt.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(a) = g.as_ref() {
            (
                true,
                a.pages_loaded.load(Ordering::Relaxed),
                a.files_loaded.load(Ordering::Relaxed),
                a.started_at.elapsed().as_secs(),
            )
        } else {
            (false, 0, 0, 0)
        }
    };

    let mount_guard = state.mount.lock().await;
    if let Some(m) = mount_guard.as_ref() {
        let cstats = m.driver.coalescer_stats();
        Ok(BackendState {
            accounts,
            is_mounted: true,
            is_mounting: false,
            mount_pages_loaded: 0,
            mount_files_loaded: 0,
            mount_elapsed_secs: 0,
            drive_letter: m.drive_letter.clone(),
            volume_label: m.volume_label.clone(),
            enable_striping: m.enable_striping,
            high_security_mode: m.high_security_mode,
            status_banner: format!("Connected · {}", m.drive_letter),
            telemetry: TelemetrySnapshot {
                ram_used_bytes: m.driver.cached_ram_bytes(),
                ram_ceiling_bytes: MemoryBackpressureValve::DEFAULT_MAX_CEILING_BYTES,
                indexed_inodes: m.routing_table.count(),
                session_elapsed_secs: m.session.elapsed().as_secs(),
                recent_events: events,
                breakdown: m.routing_table.storage_breakdown(),
                pending_uploads: cstats.pending_uploads,
                pending_deletes: cstats.pending_deletes,
                throttled_accounts: m.driver.throttled_accounts(),
            },
        })
    } else {
        Ok(BackendState {
            accounts,
            is_mounted: false,
            is_mounting,
            mount_pages_loaded,
            mount_files_loaded,
            mount_elapsed_secs,
            drive_letter: "X:".to_string(),
            volume_label: "CloudPool".to_string(),
            enable_striping: false,
            high_security_mode: false,
            status_banner: if is_mounting {
                "Connecting...".to_string()
            } else {
                "Ready".to_string()
            },
            telemetry: TelemetrySnapshot {
                ram_used_bytes: 0,
                ram_ceiling_bytes: MemoryBackpressureValve::DEFAULT_MAX_CEILING_BYTES,
                indexed_inodes: 0,
                session_elapsed_secs: 0,
                recent_events: events,
                breakdown: StorageBreakdown::default(),
                pending_uploads: 0,
                pending_deletes: 0,
                throttled_accounts: Vec::new(),
            },
        })
    }
}

#[tauri::command]
async fn refresh_accounts(state: State<'_, AppState>) -> Result<(), String> {
    refresh_account_statuses(&state, true).await?;
    Ok(())
}

struct MountAttemptGuard<'a> {
    state: &'a AppState,
    id: u64,
}

impl Drop for MountAttemptGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut g) = self.state.mount_attempt.lock()
            && g.as_ref().is_some_and(|a| a.id == self.id)
        {
            *g = None;
        }
    }
}

#[tauri::command]
async fn cancel_mount(state: State<'_, AppState>) -> Result<(), String> {
    let tx_opt = {
        let g = state.mount_attempt.lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref().map(|a| a.cancel_tx.clone())
    };
    if let Some(tx) = tx_opt {
        let _ = tx.send(true);
    }
    Ok(())
}

#[tauri::command]
async fn mount_drive(
    state: State<'_, AppState>,
    drive_letter: String,
    volume_label: String,
    enable_striping: bool,
    high_security_mode: bool,
    routing_mode: RoutingMode,
    priority_order: Option<Vec<String>>,
) -> Result<(), String> {
    let _op_guard = state.mount_op_lock.lock().await;
    if state.mount.lock().await.is_some() {
        return Err("Drive is already mounted".to_string());
    }
    let mut creds = load_vault_creds()?;
    if creds.is_empty() {
        return Err("No linked accounts found. Link an account in the Accounts tab first.".to_string());
    }

    let attempt_id = state.next_mount_id.fetch_add(1, Ordering::Relaxed);
    let (cancel_tx, mut cancel_rx) = watch::channel(false);
    let pages_loaded = Arc::new(AtomicU32::new(0));
    let files_loaded = Arc::new(AtomicU64::new(0));
    {
        let mut g = state.mount_attempt.lock().unwrap_or_else(|e| e.into_inner());
        *g = Some(MountAttempt {
            id: attempt_id,
            cancel_tx,
            pages_loaded: Arc::clone(&pages_loaded),
            files_loaded: Arc::clone(&files_loaded),
            started_at: Instant::now(),
        });
    }
    let _attempt_guard = MountAttemptGuard {
        state: &state,
        id: attempt_id,
    };

    let http_client = reqwest::Client::new();
    let now_unix = now_unix_secs();

    for cred in &mut creds {
        if *cancel_rx.borrow() {
            return Err("Mount cancelled".to_string());
        }
        if cred.provider != ProviderKind::S3
            && now_unix >= cred.expires_at_unix.saturating_sub(60)
            && let (Some(cid), csec) = (cred.client_id.clone(), cred.client_secret.clone().unwrap_or_default())
        {
            let (_, token_ep, _) = provider_oauth_endpoints(cred.provider);
            tokio::select! {
                biased;
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        return Err("Mount cancelled".to_string());
                    }
                }
                res = refresh_access_token(&http_client, token_ep, &cid, &csec, &cred.refresh_token) => {
                    if let Ok(refreshed) = res {
                        cred.access_token = refreshed.access_token;
                        cred.expires_at_unix = now_unix + refreshed.expires_in;
                    }
                }
            }
        }
    }
    let _ = save_vault_creds(&creds);

    let limiter = Arc::new(MultiTierLimiter::new());
    let gdrive = Arc::new(GoogleDriveClient::new(Arc::clone(&limiter)).map_err(|e| e.to_string())?);
    let onedrive = Arc::new(OneDriveClient::new(Arc::clone(&limiter)).map_err(|e| e.to_string())?);
    let dropbox = Arc::new(DropboxClient::new(Arc::clone(&limiter)).map_err(|e| e.to_string())?);

    let map = Arc::new(DashMap::new());
    for cred in &creds {
        let pc = build_provider_client_for_cred(cred, &limiter, &gdrive, &onedrive, &dropbox)?;
        map.insert(cred.account_id.clone(), pc);
    }
    let client = ProviderClient::Multi(map);
    let drive_norm = normalize_mount_point(&drive_letter);

    let routing_table = Arc::new(InMemoryRoutingTable::new());
    let placement_engine = Arc::new(PlacementEngine::new());
    placement_engine.set_striping_enabled(enable_striping);
    placement_engine.set_priority_order(priority_order);
    placement_engine.set_routing_mode(routing_mode);
    let session = Arc::new(SessionController::new());
    session.set_enforce_expiry(high_security_mode);
    let notifier: Arc<dyn ShellNotifier> = Arc::new(WindowsShellNotifier::new(&drive_norm));
    let sync_engine = Arc::new(DeltaSyncEngine::new(
        client.clone(),
        Arc::clone(&routing_table),
        Arc::clone(&placement_engine),
        Arc::clone(&session),
        Arc::clone(&notifier),
    ));
    let events_sink_ref = Arc::clone(&state.events);
    sync_engine.set_event_sink(Arc::new(move |msg| {
        push_event(&events_sink_ref, msg);
    }));
    let prompter: Arc<dyn ChunkPrompter> = Arc::new(NativeModalPrompter::new());
    let valve = Arc::new(MemoryBackpressureValve::new());

    // Hydrate all accounts concurrently, isolating failures.
    let mut hyd_set = JoinSet::new();
    for cred in creds.clone() {
        let client_c = client.clone();
        let cancel_c = cancel_rx.clone();
        let pages_c = Arc::clone(&pages_loaded);
        let files_c = Arc::clone(&files_loaded);
        let default_limit = cred
            .s3_quota_bytes
            .unwrap_or(if cred.provider == ProviderKind::S3 {
                DEFAULT_S3_QUOTA_BYTES
            } else {
                15 * 1024 * 1024 * 1024
            });
        hyd_set.spawn(async move {
            let res = hydrate_provider(
                &client_c,
                &cred.account_id,
                &cred.access_token,
                default_limit,
                Some(cancel_c),
                Some(pages_c.as_ref()),
                Some(files_c.as_ref()),
            )
            .await;
            (cred, default_limit, res)
        });
    }

    let mut healthy_accounts: Vec<(AccountCredentials, HydratedAccountData)> = Vec::new();
    let mut updated_cache: Vec<AccountInfo> = Vec::new();
    loop {
        tokio::select! {
            biased;
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    hyd_set.abort_all();
                    return Err("Mount cancelled".to_string());
                }
            }
            joined = hyd_set.join_next() => {
                let Some(joined) = joined else { break; };
                if let Ok((cred, default_limit, res)) = joined {
                    if *cancel_rx.borrow() {
                        hyd_set.abort_all();
                        return Err("Mount cancelled".to_string());
                    }
                    match res {
                Ok(data) => {
                    updated_cache.push(AccountInfo {
                        account_id: cred.account_id.clone(),
                        provider: cred.provider,
                        used_bytes: data.storage_used_bytes,
                        limit_bytes: data.storage_limit_bytes,
                        healthy: true,
                        last_error: None,
                        last_synced_unix: Some(now_unix),
                    });
                    healthy_accounts.push((cred, data));
                }
                    Err(err) => {
                        push_event(&state.events, format!("Skipped unhealthy account {}: {err}", cred.account_id));
                        updated_cache.push(AccountInfo {
                            account_id: cred.account_id.clone(),
                            provider: cred.provider,
                            used_bytes: 0,
                            limit_bytes: default_limit,
                            healthy: false,
                            last_error: Some(err),
                            last_synced_unix: Some(now_unix),
                        });
                    }
                }
            }
        }
    }
    }
    *state.cached_accounts.lock().unwrap_or_else(|e| e.into_inner()) = updated_cache;

    if healthy_accounts.is_empty() {
        return Err("No healthy accounts could be connected. Check account errors in Accounts tab.".to_string());
    }

    let mut account_ids = Vec::with_capacity(healthy_accounts.len());
    for (cred, data) in &healthy_accounts {
        account_ids.push((cred.account_id.clone(), cred.provider));
        if cred.provider != ProviderKind::S3 {
            let cid = cred.client_id.clone().unwrap_or_default();
            let csec = cred.client_secret.clone().unwrap_or_default();
            let (_, token_ep, _) = provider_oauth_endpoints(cred.provider);
            let mgr = Arc::new(AccountTokenManager::new(
                cred.account_id.clone(),
                cid,
                csec,
                token_ep.to_string(),
                cred.clone(),
                http_client.clone(),
            ));
            session.add_account(mgr).await;
        }
        placement_engine.register_account(&cred.account_id, data.storage_limit_bytes, data.storage_used_bytes);
        sync_engine.set_start_page_token(&cred.account_id, data.start_page_token.clone());
        let _ = hydrate_account_into_table(&routing_table, data);
    }

    let driver = Arc::new(UcloudFsDriver::new(DriverDependencies {
        routing_table: Arc::clone(&routing_table),
        placement_engine: Arc::clone(&placement_engine),
        session: Arc::clone(&session),
        client: client.clone(),
        sync_engine: Arc::clone(&sync_engine),
        notifier,
        prompter,
        valve,
        rt_handle: tokio::runtime::Handle::current(),
        volume_label: Some(volume_label.clone()),
    }));
    let driver_events_ref = Arc::clone(&state.events);
    driver.set_event_sink(Arc::new(move |msg| {
        push_event(&driver_events_ref, msg);
    }));
    let block_cache_ref = Arc::clone(&driver.shared_block_cache);
    sync_engine.set_cache_invalidator(Arc::new(move |ino| {
        block_cache_ref.invalidate_inode(ino);
    }));
    for (cred, _) in &healthy_accounts {
        driver.set_account_token(&cred.account_id, &cred.access_token);
    }

    if *cancel_rx.borrow() {
        return Err("Mount cancelled".to_string());
    }

    let mount_guard = WinFspMountGuard::mount(
        Arc::clone(&driver),
        WinFspMountOptions {
            mount_point: drive_norm.clone(),
            volume_label: volume_label.clone(),
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _guard = mount_guard;
        let _ = shutdown_rx.await;
    });

    // Session-backed background delta polling loop (OAuth accounts only; S3 syncs on Sync Now).
    let poll_sync = Arc::clone(&sync_engine);
    let poll_session = Arc::clone(&session);
    let poll_client = client.clone();
    let poll_placement = Arc::clone(&placement_engine);
    let poll_rt = Arc::clone(&routing_table);
    let poll_accounts = account_ids.clone();
    let poll_handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval(DeltaSyncEngine::DEFAULT_POLL_INTERVAL);
        interval.tick().await;
        loop {
            interval.tick().await;
            if !poll_session.is_unlocked() {
                break;
            }
            for (acc_id, prov) in &poll_accounts {
                if *prov == ProviderKind::S3 {
                    continue;
                }
                let Some(mgr) = poll_session.get_account_sync(acc_id) else {
                    continue;
                };
                let Ok(tok) = mgr.get_valid_access_token().await else {
                    continue;
                };
                if !poll_sync.has_start_page_token(acc_id) {
                    if let Ok(data) = hydrate_provider(&poll_client, acc_id, &tok, 15 * 1024 * 1024 * 1024, None, None, None).await {
                        poll_placement.register_account(acc_id, data.storage_limit_bytes, data.storage_used_bytes);
                        poll_sync.set_start_page_token(acc_id, data.start_page_token.clone());
                        let _ = hydrate_account_into_table(&poll_rt, &data);
                    }
                    continue;
                }
                let _ = poll_sync.poll_account(acc_id, &tok).await;
            }
        }
    });

    push_event(&state.events, format!("Mounted Drive {drive_norm} ({volume_label})"));

    let mut guard = state.mount.lock().await;
    *guard = Some(MountRuntime {
        drive_letter: drive_norm,
        volume_label,
        enable_striping,
        high_security_mode,
        shutdown_tx,
        poll_handle,
        driver,
        sync_engine,
        placement_engine,
        client,
        account_ids,
        routing_table,
        session,
    });
    Ok(())
}

async fn stop_mount(state: &AppState) -> Option<String> {
    if let Some(rt) = state.mount.lock().await.take() {
        rt.poll_handle.abort();
        rt.driver.flush_coalescer().await;
        let _ = rt.shutdown_tx.send(());
        return Some(rt.drive_letter);
    }
    None
}

#[tauri::command]
async fn unmount_drive(state: State<'_, AppState>) -> Result<(), String> {
    if let Some(letter) = stop_mount(&state).await {
        push_event(&state.events, format!("Unmounted Drive {letter}"));
    }
    Ok(())
}

#[tauri::command]
async fn sync_now(state: State<'_, AppState>) -> Result<String, String> {
    let (sync_engine, session, client, placement_engine, routing_table, account_ids) = {
        let guard = state.mount.lock().await;
        let Some(m) = guard.as_ref() else {
            return Err("Mount the drive first to sync.".to_string());
        };
        (
            Arc::clone(&m.sync_engine),
            Arc::clone(&m.session),
            m.client.clone(),
            Arc::clone(&m.placement_engine),
            Arc::clone(&m.routing_table),
            m.account_ids.clone(),
        )
    };

    let now = now_unix_secs();
    let mut total_created = 0usize;
    let mut total_updated = 0usize;
    let mut total_deleted = 0usize;
    let mut failed_count = 0usize;

    for (acc_id, prov) in &account_ids {
        let result: Result<(Option<u64>, usize, usize, usize), String> = if *prov == ProviderKind::S3 {
            match hydrate_provider(&client, acc_id, "", DEFAULT_S3_QUOTA_BYTES, None, None, None).await {
                Ok(data) => {
                    let live_keys: HashSet<String> = data
                        .files
                        .iter()
                        .filter(|f| f.mime_type != "application/vnd.google-apps.folder")
                        .map(|f| f.id.clone())
                        .collect();
                    let pruned = routing_table.prune_account_missing_keys(acc_id, &live_keys);
                    let _ = hydrate_account_into_table(&routing_table, &data);
                    placement_engine.update_used_bytes(acc_id, data.storage_used_bytes);
                    if pruned > 0 {
                        push_event(&state.events, format!("Synced {acc_id}: -{pruned} deleted"));
                    }
                    Ok((Some(data.storage_used_bytes), 0, 0, pruned))
                }
                Err(e) => Err(e),
            }
        } else {
            let tok_res = match session.get_account(acc_id).await {
                Ok(mgr) => mgr.get_valid_access_token().await.map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            match tok_res {
                Ok(tok) => {
                    if !sync_engine.has_start_page_token(acc_id) {
                        match hydrate_provider(&client, acc_id, &tok, 15 * 1024 * 1024 * 1024, None, None, None).await {
                            Ok(data) => {
                                placement_engine.register_account(acc_id, data.storage_limit_bytes, data.storage_used_bytes);
                                sync_engine.set_start_page_token(acc_id, data.start_page_token.clone());
                                let _ = hydrate_account_into_table(&routing_table, &data);
                                Ok((Some(data.storage_used_bytes), 0, 0, 0))
                            }
                            Err(e) => Err(e),
                        }
                    } else {
                        match sync_engine.poll_account(acc_id, &tok).await {
                            Ok(stats) => {
                                let mut used_opt = None;
                                if let Ok(about) = client.get_about(acc_id, &tok).await
                                    && let Some(used) = about
                                        .storage_quota
                                        .and_then(|q| q.usage)
                                        .and_then(|s| s.parse::<u64>().ok())
                                {
                                    placement_engine.update_used_bytes(acc_id, used);
                                    used_opt = Some(used);
                                }
                                Ok((used_opt, stats.created, stats.updated, stats.deleted))
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                }
                Err(e) => Err(e),
            }
        };

        let mut cached = state.cached_accounts.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok((used_opt, c, u, d)) => {
                total_created += c;
                total_updated += u;
                total_deleted += d;
                placement_engine.set_account_health(acc_id, true);
                if let Some(item) = cached.iter_mut().find(|a| a.account_id == *acc_id) {
                    if let Some(used) = used_opt {
                        item.used_bytes = used;
                    }
                    item.healthy = true;
                    item.last_error = None;
                    item.last_synced_unix = Some(now);
                }
            }
            Err(err) => {
                failed_count += 1;
                placement_engine.set_account_health(acc_id, false);
                push_event(&state.events, format!("Sync error ({acc_id}): {err}"));
                if let Some(item) = cached.iter_mut().find(|a| a.account_id == *acc_id) {
                    item.healthy = false;
                    item.last_error = Some(err);
                    item.last_synced_unix = Some(now);
                }
            }
        }
    }

    let summary = if total_created + total_updated + total_deleted > 0 {
        format!("Synced pool: +{total_created} ~{total_updated} -{total_deleted}")
    } else if failed_count > 0 {
        format!("Sync completed with {failed_count} account error(s)")
    } else {
        let msg = "Sync check complete (no changes)".to_string();
        push_event(&state.events, &msg);
        msg
    };
    Ok(summary)
}

#[tauri::command]
fn open_in_explorer(drive_letter: String) -> Result<(), String> {
    let target = format!("{}\\", drive_letter.trim_end_matches(['\\', '/']));
    std::process::Command::new("explorer.exe")
        .arg(target)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

struct OauthCancelGuard<'a> {
    state: &'a AppState,
    id: u64,
}

impl Drop for OauthCancelGuard<'_> {
    fn drop(&mut self) {
        let mut g = self.state.oauth_cancel.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cur_id, _)) = g.as_ref()
            && *cur_id == self.id
        {
            *g = None;
        }
    }
}

#[tauri::command]
async fn cancel_oauth(state: State<'_, AppState>) -> Result<(), String> {
    let tx_opt = {
        let g = state.oauth_cancel.lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref().map(|(_, tx)| tx.clone())
    };
    if let Some(tx) = tx_opt {
        let _ = tx.send(true);
    }
    Ok(())
}

async fn ensure_unmounted(state: &AppState) -> Result<(), String> {
    if state.mount.lock().await.is_some()
        || state
            .mount_attempt
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    {
        return Err("Disconnect the drive before connecting a new account.".to_string());
    }
    Ok(())
}

#[tauri::command]
async fn add_account(
    state: State<'_, AppState>,
    provider: ProviderKind,
    client_id: Option<String>,
    client_secret: Option<String>,
    superuser_alias: Option<String>,
    superuser_password: Option<String>,
) -> Result<String, String> {
    ensure_unmounted(&state).await?;
    if provider == ProviderKind::S3 {
        return Err("Use add_s3_account for S3-compatible storage.".to_string());
    }
    let has_superuser = superuser_alias
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    if provider != ProviderKind::GoogleDrive
        && (has_superuser || client_id.as_deref().unwrap_or("").trim().is_empty())
    {
        return Err(format!(
            "This feature is under production (official {:?} App IDs are pending). Provide your own Client ID.",
            provider
        ));
    }
    let (cid, csec) = if provider == ProviderKind::GoogleDrive && has_superuser {
        let alias = superuser_alias.as_deref().unwrap_or("").trim();
        let pass = superuser_password.as_deref().unwrap_or("").trim();
        unlock_superuser_google_oauth(alias, pass)?
    } else {
        let cid = client_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Client ID is required.".to_string())?;
        let csec = client_secret.map(|s| s.trim().to_string()).unwrap_or_default();
        (cid, csec)
    };

    let attempt_id = state.next_oauth_id.fetch_add(1, Ordering::Relaxed);
    let (cancel_tx, mut cancel_rx) = watch::channel(false);
    {
        let mut g = state.oauth_cancel.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, prev_tx)) = g.take() {
            let _ = prev_tx.send(true);
        }
        *g = Some((attempt_id, cancel_tx));
    }
    let _guard = OauthCancelGuard {
        state: &state,
        id: attempt_id,
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}");
    let pkce = generate_pkce();
    let csrf = generate_csrf_state();
    let (auth_ep, token_ep, scope) = provider_oauth_endpoints(provider);
    let auth_url = format!(
        "{auth_ep}?client_id={}&redirect_uri={}&response_type=code&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        url_encode(&cid),
        url_encode(&redirect_uri),
        url_encode(scope),
        url_encode(&csrf),
        url_encode(&pkce.challenge),
    );
    let _ = launch_browser_url(&auth_url);

    let code = tokio::select! {
        res = capture_loopback_code(listener, &csrf, Duration::from_secs(300)) => {
            res.map_err(|e| e.to_string())?
        }
        _ = cancel_rx.changed() => {
            return Err("Authentication cancelled".to_string());
        }
    };

    if *cancel_rx.borrow() {
        return Err("Authentication cancelled".to_string());
    }

    let http = reqwest::Client::new();
    let tok = tokio::select! {
        res = exchange_code_for_tokens(&http, token_ep, &cid, &csec, &code, &pkce.verifier, &redirect_uri) => {
            res.map_err(|e| e.to_string())?
        }
        _ = cancel_rx.changed() => {
            return Err("Authentication cancelled".to_string());
        }
    };
    let rt = tok.refresh_token.ok_or_else(|| "No refresh token returned".to_string())?;

    let limiter = Arc::new(MultiTierLimiter::new());
    let pc = match provider {
        ProviderKind::GoogleDrive => ProviderClient::GoogleDrive(Arc::new(
            GoogleDriveClient::new(limiter).map_err(|e| e.to_string())?,
        )),
        ProviderKind::OneDrive => ProviderClient::OneDrive(Arc::new(
            OneDriveClient::new(limiter).map_err(|e| e.to_string())?,
        )),
        ProviderKind::Dropbox => ProviderClient::Dropbox(Arc::new(
            DropboxClient::new(limiter).map_err(|e| e.to_string())?,
        )),
        ProviderKind::S3 => unreachable!(),
    };
    let about = tokio::select! {
        res = pc.get_about("temp_login", &tok.access_token) => {
            res.map_err(|e| e.to_string())?
        }
        _ = cancel_rx.changed() => {
            return Err("Authentication cancelled".to_string());
        }
    };

    if *cancel_rx.borrow() {
        return Err("Authentication cancelled".to_string());
    }

    let email = about
        .user
        .and_then(|u| u.email_address)
        .unwrap_or_else(|| "account@ucloud-fs".to_string());
    let now_unix = now_unix_secs();

    let mut creds = load_vault_creds().unwrap_or_default();
    creds.retain(|c| c.account_id != email);
    creds.push(AccountCredentials {
        account_id: email.clone(),
        refresh_token: rt,
        access_token: tok.access_token,
        expires_at_unix: now_unix + tok.expires_in,
        client_id: Some(cid),
        client_secret: (!csec.is_empty()).then_some(csec),
        provider,
        s3_endpoint: None,
        s3_region: None,
        s3_bucket: None,
        s3_prefix: None,
        s3_quota_bytes: None,
        s3_force_path_style: false,
        s3_access_key_id: None,
        s3_secret_access_key: None,
    });
    ensure_unmounted(&state).await?;
    save_vault_creds(&creds)?;
    state.cached_accounts.lock().unwrap_or_else(|e| e.into_inner()).clear();
    push_event(&state.events, format!("Linked account {email}"));
    Ok(email)
}

#[tauri::command]
async fn add_s3_account(
    state: State<'_, AppState>,
    display_name: String,
    bucket: String,
    region: String,
    endpoint: Option<String>,
    access_key_id: String,
    secret_access_key: String,
    prefix: Option<String>,
    quota_gb: Option<f64>,
) -> Result<String, String> {
    ensure_unmounted(&state).await?;
    let bucket = bucket.trim().to_string();
    let region = region.trim().to_string();
    let access_key_id = access_key_id.trim().to_string();
    let secret_access_key = secret_access_key.trim().to_string();
    if bucket.is_empty() || region.is_empty() || access_key_id.is_empty() || secret_access_key.is_empty() {
        return Err("Bucket, Region, Access Key ID, and Secret Access Key are required.".to_string());
    }
    let endpoint = endpoint.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let prefix = prefix
        .map(|s| s.trim_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "ucloud-fs".to_string());
    let quota_bytes = quota_gb
        .filter(|g| *g > 0.0 && g.is_finite())
        .map(|g| (g * 1024.0 * 1024.0 * 1024.0) as u64)
        .unwrap_or(DEFAULT_S3_QUOTA_BYTES);

    let label = display_name.trim();
    let account_id = if label.is_empty() {
        format!("s3:{bucket}")
    } else {
        format!("s3:{label} ({bucket})")
    };

    let limiter = Arc::new(MultiTierLimiter::new());
    let s3 = S3Client::new(
        S3Config {
            account_id: account_id.clone(),
            bucket: bucket.clone(),
            region: region.clone(),
            endpoint: endpoint.clone(),
            prefix: prefix.clone(),
            access_key_id: access_key_id.clone(),
            secret_access_key: secret_access_key.clone(),
            force_path_style: endpoint.is_some(),
            quota_bytes,
        },
        limiter,
    )
    .map_err(|e| e.to_string())?;

    s3.test_connection().await.map_err(|e| e.to_string())?;

    let mut creds = load_vault_creds().unwrap_or_default();
    creds.retain(|c| c.account_id != account_id);
    creds.push(AccountCredentials {
        account_id: account_id.clone(),
        refresh_token: String::new(),
        access_token: String::new(),
        expires_at_unix: 0,
        client_id: None,
        client_secret: None,
        provider: ProviderKind::S3,
        s3_endpoint: endpoint,
        s3_region: Some(region),
        s3_bucket: Some(bucket),
        s3_prefix: Some(prefix),
        s3_quota_bytes: Some(quota_bytes),
        s3_force_path_style: true,
        s3_access_key_id: Some(access_key_id),
        s3_secret_access_key: Some(secret_access_key),
    });
    ensure_unmounted(&state).await?;
    save_vault_creds(&creds)?;
    state.cached_accounts.lock().unwrap_or_else(|e| e.into_inner()).clear();
    push_event(&state.events, format!("Linked S3 storage {account_id}"));
    Ok(account_id)
}

#[derive(Debug, Clone, Serialize)]
struct DependencyStatus {
    winfsp_installed: bool,
    winfsp_path: Option<String>,
}

fn launch_browser_url(url: &str) -> Result<(), String> {
    std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn()
        .map_err(|e| format!("Failed to open browser: {e}"))?;
    Ok(())
}

#[tauri::command]
fn check_dependencies() -> DependencyStatus {
    let candidates = [
        r"C:\Program Files (x86)\WinFsp\bin\winfsp-x64.dll",
        r"C:\Program Files\WinFsp\bin\winfsp-x64.dll",
    ];
    for p in candidates {
        if std::path::Path::new(p).exists() {
            return DependencyStatus {
                winfsp_installed: true,
                winfsp_path: Some(p.to_string()),
            };
        }
    }
    DependencyStatus {
        winfsp_installed: false,
        winfsp_path: None,
    }
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    const ALLOWED_URLS: &[&str] = &[
        "https://winfsp.dev/rel/",
        "https://developer.microsoft.com/en-us/microsoft-edge/webview2/#download-section",
        "https://github.com/ZaidKhan-git/ucloud-fs",
        "https://github.com/ZaidKhan-git/ucloud-fs#how-to-create-your-own-google-oauth-client-id--secret",
        "https://github.com/ZaidKhan-git/ucloud-fs/blob/main/CONTRIBUTING.md",
    ];
    if !ALLOWED_URLS.contains(&url.as_str()) {
        return Err("Blocked unrecognized external URL".to_string());
    }
    launch_browser_url(&url)
}

#[tauri::command]
fn submit_feedback(message: String) -> Result<(), String> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err("Please enter feedback before sending.".to_string());
    }
    let url = format!(
        "https://github.com/ZaidKhan-git/ucloud-fs/issues/new?title=UcloudFS%20Feedback&body={}",
        url_encode(trimmed)
    );
    launch_browser_url(&url)
}

#[tauri::command]
fn show_command_deck(app: tauri::AppHandle, tab: Option<String>) -> Result<(), String> {
    if let Some(tray_win) = app.get_webview_window("tray") {
        let _ = tray_win.hide();
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_always_on_top(true);
        let _ = w.set_focus();
        let _ = w.set_always_on_top(false);
    }
    if let Some(target_tab) = tab {
        let _ = app.emit_to("main", "navigate-tab", target_tab);
    }
    Ok(())
}

fn toggle_tray_flyout(app: &tauri::AppHandle, click_pos: PhysicalPosition<f64>) {
    let Some(tray_win) = app.get_webview_window("tray") else {
        return;
    };
    if tray_win.is_visible().unwrap_or(false) {
        let _ = tray_win.hide();
        return;
    }
    let st: State<'_, AppState> = app.state();
    if let Ok(guard) = st.last_tray_blur.lock()
        && let Some(t) = *guard
        && t.elapsed() < Duration::from_millis(250)
    {
        return;
    }

    let monitor = tray_win
        .available_monitors()
        .ok()
        .and_then(|ms| {
            ms.into_iter().find(|m| {
                let pos = m.position();
                let sz = m.size();
                let x = click_pos.x as i32;
                let y = click_pos.y as i32;
                x >= pos.x && x < pos.x + sz.width as i32 && y >= pos.y && y < pos.y + sz.height as i32
            })
        })
        .or_else(|| tray_win.primary_monitor().ok().flatten());

    if let Some(m) = monitor {
        let scale = m.scale_factor();
        let win_w = (380.0 * scale).round() as i32;
        let win_h = (500.0 * scale).round() as i32;
        let gap = (8.0 * scale).round() as i32;
        let work = m.work_area();
        let min_x = work.position.x;
        let max_x = (work.position.x + work.size.width as i32 - win_w).max(min_x);
        let min_y = work.position.y;
        let max_y = (work.position.y + work.size.height as i32 - win_h).max(min_y);
        let target_x = (click_pos.x as i32 - win_w / 2).clamp(min_x, max_x);
        let target_y = (click_pos.y as i32 - win_h - gap).clamp(min_y, max_y);
        let _ = tray_win.set_position(PhysicalPosition::new(target_x, target_y));
    }

    let _ = tray_win.show();
    let _ = tray_win.set_focus();
    let _ = app.emit_to("tray", "tray-shown", ());
}

#[tauri::command]
async fn remove_account(state: State<'_, AppState>, email: String) -> Result<(), String> {
    let mut creds = load_vault_creds()?;
    creds.retain(|c| c.account_id != email);
    save_vault_creds(&creds)?;
    state.cached_accounts.lock().unwrap_or_else(|e| e.into_inner()).clear();
    push_event(&state.events, format!("Removed account {email}"));
    Ok(())
}

#[tauri::command]
async fn reset_app_data(state: State<'_, AppState>) -> Result<(), String> {
    if let Ok(mut g) = state.oauth_cancel.lock()
        && let Some((_, tx)) = g.take()
    {
        let _ = tx.send(true);
    }
    if let Ok(g) = state.mount_attempt.lock()
        && let Some(attempt) = g.as_ref()
    {
        let _ = attempt.cancel_tx.send(true);
    }
    let _op_guard = state.mount_op_lock.lock().await;
    let _ = stop_mount(&state).await;
    let _refresh_guard = state.refresh_lock.lock().await;

    let files_to_wipe = [
        VAULT_FILE,
        "client_credentials.json",
        "ucloud_credentials_onedrive.json",
        "ucloud_credentials_dropbox.json",
        "ucloud_credentials_s3.json",
    ];
    for file in files_to_wipe {
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Failed to remove {file}: {e}")),
        }
    }

    state
        .cached_accounts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    state
        .events
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    Ok(())
}

const SINGLE_INSTANCE_PIPE: &str = r"\\.\pipe\ucloud-fs-desktop-wakeup";

fn start_single_instance_guard() -> Option<Arc<OnceLock<tauri::AppHandle>>> {
    use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};

    let app_cell = Arc::new(OnceLock::<tauri::AppHandle>::new());
    let thread_cell = Arc::clone(&app_cell);
    let (tx, rx) = std::sync::mpsc::channel::<bool>();

    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            let _ = tx.send(true);
            return;
        };
        rt.block_on(async move {
            match ServerOptions::new()
                .first_pipe_instance(true)
                .create(SINGLE_INSTANCE_PIPE)
            {
                Ok(mut server) => {
                    let _ = tx.send(true);
                    loop {
                        if server.connect().await.is_err() {
                            break;
                        }
                        // Create the next pipe instance before dropping the connected one
                        let next_server = ServerOptions::new().create(SINGLE_INSTANCE_PIPE);
                        if let Some(app) = thread_cell.get() {
                            let _ = show_command_deck(app.clone(), None);
                        }
                        match next_server {
                            Ok(s) => server = s,
                            Err(_) => break,
                        }
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::PermissionDenied | ErrorKind::AlreadyExists
                    ) =>
                {
                    for _ in 0..15 {
                        match ClientOptions::new().open(SINGLE_INSTANCE_PIPE) {
                            Ok(_) => break,
                            Err(ce) if ce.raw_os_error() == Some(231) => {
                                tokio::time::sleep(Duration::from_millis(100)).await;
                            }
                            Err(_) => break,
                        }
                    }
                    let _ = tx.send(false);
                }
                Err(_) => {
                    let _ = tx.send(true);
                }
            }
        });
    });

    if rx.recv().unwrap_or(true) {
        Some(app_cell)
    } else {
        None
    }
}

fn main() {
    tracing_subscriber::fmt::init();

    let Some(app_cell) = start_single_instance_guard() else {
        return;
    };

    tauri::Builder::default()
        .manage(AppState::new())
        .setup(move |app| {
            let _ = app_cell.set(app.handle().clone());
            let show_i = MenuItem::with_id(app, "show", "Show Command Deck", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "Quit UcloudFS", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &quit_i])?;
            let mut tray = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("UcloudFS Command Deck")
                .on_tray_icon_event(|tray_icon, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        position,
                        ..
                    } = event
                    {
                        toggle_tray_flyout(tray_icon.app_handle(), position);
                    }
                })
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        let _ = show_command_deck(app.clone(), None);
                    }
                    "quit" => {
                        let app_handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let st: State<'_, AppState> = app_handle.state();
                            if let Ok(mut g) = st.oauth_cancel.lock()
                                && let Some((_, tx)) = g.take()
                            {
                                let _ = tx.send(true);
                            }
                            if let Ok(g) = st.mount_attempt.lock()
                                && let Some(attempt) = g.as_ref()
                            {
                                let _ = attempt.cancel_tx.send(true);
                            }
                            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                                let _ = stop_mount(&st).await;
                            })
                            .await;
                            app_handle.exit(0);
                        });
                    }
                    _ => {}
                });
            if let Some(ic) = app.default_window_icon().cloned() {
                tray = tray.icon(ic);
            }
            let tray_handle = tray.build(app)?;
            app.manage(tray_handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "tray" {
                if let tauri::WindowEvent::Focused(false) = event {
                    let st: State<'_, AppState> = window.state();
                    if let Ok(mut g) = st.last_tray_blur.lock() {
                        *g = Some(Instant::now());
                    }
                    let _ = window.hide();
                }
                return;
            }
            if window.label() == "main"
                && let tauri::WindowEvent::CloseRequested { api, .. } = event
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            refresh_accounts,
            mount_drive,
            cancel_mount,
            unmount_drive,
            sync_now,
            open_in_explorer,
            add_account,
            add_s3_account,
            cancel_oauth,
            remove_account,
            check_dependencies,
            open_external_url,
            submit_feedback,
            show_command_deck,
            reset_app_data,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
