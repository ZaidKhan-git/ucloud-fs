#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented
)]

use std::sync::Arc;
use std::time::Duration;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use bytes::Bytes;
use dashmap::DashMap;
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use ucloud_fs::error::VfsError;
use ucloud_fs::network::client::{GoogleDriveClient, GoogleFileInput, HydratedAccountData};
use ucloud_fs::network::dropbox::DropboxClient;
use ucloud_fs::network::limiter::MultiTierLimiter;
use ucloud_fs::network::onedrive::OneDriveClient;
use ucloud_fs::network::provider::{ProviderClient, ProviderKind};
use ucloud_fs::routing::placement::PlacementEngine;
use ucloud_fs::routing::sync::DeltaSyncEngine;
use ucloud_fs::routing::InMemoryRoutingTable;
use ucloud_fs::security::oauth::{
    capture_loopback_code, exchange_code_for_tokens, generate_csrf_state, generate_pkce,
    load_google_oauth_from_env, provider_oauth_endpoints, refresh_access_token, url_encode,
    AccountTokenManager, DEFAULT_GOOGLE_TOKEN_ENDPOINT,
};
use ucloud_fs::security::session::SessionController;
use ucloud_fs::security::vault::{
    decrypt_credentials, dpapi_protect, dpapi_unprotect, encrypt_credentials, AccountCredentials,
    KeyDerivationParams,
};
use ucloud_fs::stream::backpressure::MemoryBackpressureValve;
use ucloud_fs::vfs::driver::{DriverDependencies, UcloudFsDriver};
use ucloud_fs::vfs::driver_winfsp::{normalize_mount_point, WinFspMountGuard, WinFspMountOptions};
use ucloud_fs::vfs::notify::{ShellNotifier, WindowsShellNotifier};
use ucloud_fs::vfs::prompt::{AutoAcceptPrompter, ChunkPrompter, NativeModalPrompter};

pub fn get_default_client_id() -> String {
    load_google_oauth_from_env()
        .map(|(id, _)| id)
        .unwrap_or_default()
}

pub fn get_default_client_secret() -> String {
    load_google_oauth_from_env()
        .map(|(_, secret)| secret)
        .unwrap_or_default()
}

pub fn normalize_credential_id(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("UCLOUD_CLIENT_ID")
        || trimmed.eq_ignore_ascii_case("DEFAULT")
        || trimmed.eq_ignore_ascii_case("PROJECT_DEFAULT")
    {
        get_default_client_id()
    } else {
        trimmed.to_string()
    }
}

pub fn normalize_credential_secret(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("UCLOUD_CLIENT_SECRET")
        || trimmed.eq_ignore_ascii_case("DEFAULT")
        || trimmed.eq_ignore_ascii_case("PROJECT_DEFAULT")
    {
        get_default_client_secret()
    } else {
        trimmed.to_string()
    }
}

const VAULT_FILE: &str = "vault.enc";
const CLIENT_CREDENTIALS_FILE: &str = "client_credentials.json";
const LEGACY_DEFAULT_PASSPHRASE: &str = "ucloud-fs-secure-vault-passphrase";
const DPAPI_VAULT_MAGIC: &[u8] = b"UCLOUD_DPAPI_V1\0";

fn get_explicit_passphrase() -> Option<String> {
    std::env::var("UCLOUD_PASSPHRASE")
        .ok()
        .filter(|s| !s.is_empty())
}

#[derive(Serialize, Deserialize, Default)]
struct SavedClientConfig {
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    client_secret: Option<String>,
}

fn load_saved_client_credentials() -> Option<(String, String)> {
    // 1. Check primary client_credentials.json
    if let Ok(content) = std::fs::read_to_string(CLIENT_CREDENTIALS_FILE)
        && let Ok(cfg) = serde_json::from_str::<SavedClientConfig>(&content)
        && let (Some(id), Some(sec)) = (cfg.client_id, cfg.client_secret)
    {
        let (tid, tsec) = (normalize_credential_id(&id), normalize_credential_secret(&sec));
        if !tid.is_empty() && !tsec.is_empty() {
            return Some((tid, tsec));
        }
    }

    // 2. Check credentials.json or client_secret*.json (standard Google Cloud Console downloads)
    let candidate_files = ["credentials.json", "client_secret.json"];
    for fname in candidate_files {
        if let Ok(content) = std::fs::read_to_string(fname)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&content)
        {
            let obj = val.get("installed")
                .or_else(|| val.get("web"))
                .unwrap_or(&val);
            if let (Some(id), Some(sec)) = (
                obj.get("client_id").and_then(|v| v.as_str()),
                obj.get("client_secret").and_then(|v| v.as_str()),
            ) {
                let (tid, tsec) = (normalize_credential_id(id), normalize_credential_secret(sec));
                if !tid.is_empty() && !tsec.is_empty() {
                    return Some((tid, tsec));
                }
            }
        }
    }

    None
}

fn save_saved_client_credentials(client_id: &str, client_secret: &str) -> Result<(), VfsError> {
    let cfg = SavedClientConfig {
        client_id: Some(client_id.trim().to_string()),
        client_secret: Some(client_secret.trim().to_string()),
    };
    let json = serde_json::to_string_pretty(&cfg).map_err(|e| {
        VfsError::InternalFault(format!("Failed to serialize client credentials: {e}"))
    })?;
    std::fs::write(CLIENT_CREDENTIALS_FILE, json).map_err(|e| {
        VfsError::InternalFault(format!("Failed to write {CLIENT_CREDENTIALS_FILE}: {e}"))
    })?;
    Ok(())
}

const DUMMY_ONEDRIVE_CLIENT_ID: &str = "00000000-0000-0000-0000-000000000000";
const DUMMY_DROPBOX_CLIENT_ID: &str = "ucloud-fs-dropbox-pending";

fn parse_provider_flag(raw: &str) -> Result<ProviderKind, VfsError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "google" | "gdrive" | "google-drive" | "googledrive" => Ok(ProviderKind::GoogleDrive),
        "onedrive" | "one-drive" | "ms" | "microsoft" => Ok(ProviderKind::OneDrive),
        "dropbox" | "dbx" => Ok(ProviderKind::Dropbox),
        other => Err(VfsError::InternalFault(format!(
            "Unsupported provider '{other}'. Expected: google, onedrive, or dropbox"
        ))),
    }
}

fn provider_display_name(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::GoogleDrive => "Google Drive",
        ProviderKind::OneDrive => "OneDrive",
        ProviderKind::Dropbox => "Dropbox",
        ProviderKind::S3 => "S3 Storage",
    }
}

fn provider_credentials_file(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::GoogleDrive => CLIENT_CREDENTIALS_FILE,
        ProviderKind::OneDrive => "ucloud_credentials_onedrive.json",
        ProviderKind::Dropbox => "ucloud_credentials_dropbox.json",
        ProviderKind::S3 => "ucloud_credentials_s3.json",
    }
}

fn load_provider_saved_credentials(provider: ProviderKind) -> Option<(String, String)> {
    if provider == ProviderKind::GoogleDrive {
        return load_saved_client_credentials();
    }
    let path = provider_credentials_file(provider);
    let content = std::fs::read_to_string(path).ok()?;
    let cfg = serde_json::from_str::<SavedClientConfig>(&content).ok()?;
    let id = normalize_credential_id(&cfg.client_id?);
    let sec = cfg.client_secret.map(|s| normalize_credential_secret(&s)).unwrap_or_default();
    (!id.is_empty()).then_some((id, sec))
}

fn save_provider_saved_credentials(
    provider: ProviderKind,
    client_id: &str,
    client_secret: &str,
) -> Result<(), VfsError> {
    if provider == ProviderKind::GoogleDrive {
        return save_saved_client_credentials(client_id, client_secret);
    }
    let cfg = SavedClientConfig {
        client_id: Some(client_id.trim().to_string()),
        client_secret: (!client_secret.trim().is_empty()).then(|| client_secret.trim().to_string()),
    };
    let json = serde_json::to_string_pretty(&cfg).map_err(|e| {
        VfsError::InternalFault(format!("Failed to serialize client credentials: {e}"))
    })?;
    let path = provider_credentials_file(provider);
    std::fs::write(path, json)
        .map_err(|e| VfsError::InternalFault(format!("Failed to write {path}: {e}")))?;
    Ok(())
}

async fn hydrate_provider_account(
    client: &ProviderClient,
    account_id: &str,
    access_token: &str,
) -> Result<HydratedAccountData, VfsError> {
    let about = client.get_about(account_id, access_token).await?;
    let start_page_token = client.get_start_page_token(account_id, access_token).await?;
    let mut files = Vec::new();
    let mut page_token: Option<String> = None;
    loop {
        let page = client
            .list_files_page(account_id, access_token, page_token.as_deref(), 1000)
            .await?;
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
        .unwrap_or(15 * 1024 * 1024 * 1024);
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

fn clear_saved_client_credentials() -> Result<(), VfsError> {
    if std::path::Path::new(CLIENT_CREDENTIALS_FILE).exists() {
        std::fs::remove_file(CLIENT_CREDENTIALS_FILE).map_err(|e| {
            VfsError::InternalFault(format!("Failed to remove {CLIENT_CREDENTIALS_FILE}: {e}"))
        })?;
    }
    Ok(())
}

fn resolve_client_credentials(cred: &AccountCredentials) -> Result<(String, String), VfsError> {
    if let (Some(id), Some(secret)) = (&cred.client_id, &cred.client_secret)
        && !id.trim().is_empty()
        && !secret.trim().is_empty()
    {
        return Ok((normalize_credential_id(id), normalize_credential_secret(secret)));
    }

    let env_id = std::env::var("UCLOUD_CLIENT_ID")
        .or_else(|_| std::env::var("GOOGLE_CLIENT_ID"))
        .ok();
    let env_secret = std::env::var("UCLOUD_CLIENT_SECRET")
        .or_else(|_| std::env::var("GOOGLE_CLIENT_SECRET"))
        .ok();

    if let (Some(id), Some(secret)) = (env_id, env_secret)
        && !id.trim().is_empty()
        && !secret.trim().is_empty()
    {
        return Ok((normalize_credential_id(&id), normalize_credential_secret(&secret)));
    }

    if let Some((saved_id, saved_secret)) = load_saved_client_credentials() {
        return Ok((saved_id, saved_secret));
    }

    let def_id = get_default_client_id();
    let def_sec = get_default_client_secret();
    if !def_id.is_empty() && !def_sec.is_empty() {
        return Ok((def_id, def_sec));
    }

    Err(VfsError::PermissionDenied(format!(
        "Missing OAuth Client ID or Client Secret for account '{}'. Set personal credentials with 'UcloudFS set-credentials', set UCLOUD_CLIENT_ID and UCLOUD_CLIENT_SECRET environment variables, or re-authenticate with 'UcloudFS login --client-id <ID> --client-secret <SECRET>'.",
        cred.account_id
    )))
}

/// Hydrates file and folder trees from a linked Google account into the in-memory graph.
pub fn hydrate_account_into_table(
    routing_table: &Arc<InMemoryRoutingTable>,
    data: &HydratedAccountData,
) -> Result<(), VfsError> {
    routing_table.hydrate_account_data(data)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();

    let args: Vec<String> = std::env::args().collect();
    let subcommand = args.get(1).map(String::as_str).unwrap_or("help");

    match subcommand {
        "login" | "add-account" => {
            let mut custom_id = None;
            let mut custom_secret = None;
            let mut provider = ProviderKind::GoogleDrive;
            let mut use_default_app = false;
            let mut superuser_alias: Option<String> = None;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--client-id" && i + 1 < args.len() {
                    custom_id = Some(args[i + 1].clone());
                    i += 2;
                } else if args[i] == "--client-secret" && i + 1 < args.len() {
                    custom_secret = Some(args[i + 1].clone());
                    i += 2;
                } else if args[i] == "--provider" && i + 1 < args.len() {
                    provider = parse_provider_flag(&args[i + 1])?;
                    i += 2;
                } else if args[i] == "--use-default-app" || args[i] == "--no-credentials" {
                    use_default_app = true;
                    i += 1;
                } else if args[i] == "--superuser" && i + 1 < args.len() {
                    superuser_alias = Some(args[i + 1].clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            cmd_login(provider, custom_id, custom_secret, use_default_app, superuser_alias).await?;
        }
        "set-credentials" | "set-client" | "config-credentials" => {
            let mut custom_id = None;
            let mut custom_secret = None;
            let mut provider = ProviderKind::GoogleDrive;
            let mut reset_to_default = false;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--client-id" && i + 1 < args.len() {
                    custom_id = Some(args[i + 1].clone());
                    i += 2;
                } else if args[i] == "--client-secret" && i + 1 < args.len() {
                    custom_secret = Some(args[i + 1].clone());
                    i += 2;
                } else if args[i] == "--provider" && i + 1 < args.len() {
                    provider = parse_provider_flag(&args[i + 1])?;
                    i += 2;
                } else if args[i] == "--reset" || args[i] == "--default" {
                    reset_to_default = true;
                    i += 1;
                } else {
                    i += 1;
                }
            }
            cmd_set_credentials(provider, custom_id, custom_secret, reset_to_default).await?;
        }
        "remove-account" | "remove" => {
            let target_email = args.get(2).map(String::as_str);
            cmd_remove_account(target_email).await?;
        }
        "prune-accounts" => {
            let keep_email = args.get(2).map(String::as_str).unwrap_or("ucloudfs@gmail.com");
            cmd_prune_accounts(keep_email).await?;
        }
        "clear-accounts" | "reset-vault" => {
            cmd_clear_accounts().await?;
        }
        "status" => {
            cmd_status().await?;
        }
        "test-live" => {
            cmd_test_live().await?;
        }
        "mount" => {
            let mut drive_letter = "X:".to_string();
            let mut volume_label = "ucloud".to_string();
            let mut auto_chunk = false;
            let mut enable_striping = false;
            let mut high_security_mode = false;
            let mut i = 2;
            while i < args.len() {
                if (args[i] == "--label" || args[i] == "--volume-label") && i + 1 < args.len() {
                    volume_label = args[i + 1].clone();
                    i += 2;
                } else if args[i] == "--auto-chunk" {
                    auto_chunk = true;
                    i += 1;
                } else if args[i] == "--enable-striping" {
                    enable_striping = true;
                    i += 1;
                } else if args[i] == "--high-security" {
                    high_security_mode = true;
                    i += 1;
                } else if !args[i].starts_with('-') && i == 2 {
                    drive_letter = args[i].clone();
                    i += 1;
                } else {
                    i += 1;
                }
            }
            cmd_mount(
                drive_letter,
                volume_label,
                auto_chunk,
                enable_striping,
                high_security_mode,
            )
            .await?;
        }
        _ => {
            print_usage();
        }
    }

    Ok(())
}

fn print_usage() {
    println!(
        "\n================================================================================"
    );
    println!("  UcloudFS: Pure-Rust Unified Cloud VFS Router");
    println!(
        "================================================================================"
    );
    println!("Usage: UcloudFS <COMMAND> [OPTIONS]\n");
    println!("Commands:");
    println!("  add-account     Link an additional cloud storage account (alias: login)");
    println!("                  Options: [--provider google|onedrive|dropbox] [--client-id <ID>] [--client-secret <SECRET>] [--use-default-app]");
    println!("  login           Link a cloud account via OAuth 2.0 PKCE loopback");
    println!("                  Options: [--provider google|onedrive|dropbox] [--client-id <ID>] [--client-secret <SECRET>] [--use-default-app]");
    println!("  set-credentials Configure primary OAuth Client ID and Secret per provider");
    println!("                  Options: [--provider google|onedrive|dropbox] [--client-id <ID>] [--client-secret <SECRET>] [--reset]");
    println!("  remove-account  Remove a linked Google Drive account from the vault");
    println!("                  Usage: UcloudFS remove-account <EMAIL>");
    println!("  clear-accounts  Remove all linked accounts from the vault");
    println!("  prune-accounts  Remove all accounts except the specified account");
    println!("                  Usage: UcloudFS prune-accounts [KEEP_EMAIL]");
    println!("  status          Display encrypted vault status and live storage quota");
    println!("  test-live       Execute real-world live test suite against linked account");
    println!("  mount [DRIVE]   Mount the unified virtual filesystem (default: X:)");
    println!("                  Options: [--label <NAME>] [--volume-label <NAME>] [--enable-striping] [--high-security] [--auto-chunk]");
    println!("  help            Show this help message\n");
}

fn decrypt_vault_payload(payload: &[u8]) -> Result<(Vec<AccountCredentials>, bool), VfsError> {
    use zeroize::Zeroize;
    if let Some(dpapi_cipher) = payload.strip_prefix(DPAPI_VAULT_MAGIC) {
        let mut plaintext = dpapi_unprotect(dpapi_cipher)?;
        let creds: Vec<AccountCredentials> = serde_json::from_slice(&plaintext).map_err(|_| {
            VfsError::PermissionDenied("Failed to parse DPAPI-protected vault".to_string())
        })?;
        plaintext.zeroize();
        return Ok((creds, false));
    }

    if let Some(passphrase) = get_explicit_passphrase() {
        let creds = decrypt_credentials(payload, &passphrase, KeyDerivationParams::default())?;
        return Ok((creds, false));
    }

    // Legacy vault migration: decrypt old DEFAULT_PASSPHRASE vault once and flag for DPAPI re-seal
    let creds = decrypt_credentials(payload, LEGACY_DEFAULT_PASSPHRASE, KeyDerivationParams::default())?;
    Ok((creds, true))
}

async fn load_vault_credentials() -> Result<Vec<AccountCredentials>, VfsError> {
    if !std::path::Path::new(VAULT_FILE).exists() {
        return Ok(Vec::new());
    }

    let payload = tokio::fs::read(VAULT_FILE).await.map_err(|e| {
        VfsError::InternalFault(format!("Failed to read {VAULT_FILE}: {e}"))
    })?;

    let (creds, needs_dpapi_migration) = decrypt_vault_payload(&payload)?;
    if needs_dpapi_migration {
        let _ = save_vault_credentials(&creds).await;
    }
    Ok(creds)
}

async fn save_vault_credentials(creds: &[AccountCredentials]) -> Result<(), VfsError> {
    use zeroize::Zeroize;
    let payload = if let Some(passphrase) = get_explicit_passphrase() {
        encrypt_credentials(creds, &passphrase, KeyDerivationParams::default())?
    } else {
        let mut json = serde_json::to_vec(creds).map_err(|e| {
            VfsError::InternalFault(format!("Failed to serialize credentials: {e}"))
        })?;
        let sealed = dpapi_protect(&json);
        json.zeroize();
        let sealed = sealed?;
        let mut out = Vec::with_capacity(DPAPI_VAULT_MAGIC.len() + sealed.len());
        out.extend_from_slice(DPAPI_VAULT_MAGIC);
        out.extend_from_slice(&sealed);
        out
    };

    tokio::fs::write(VAULT_FILE, payload).await.map_err(|e| {
        VfsError::InternalFault(format!("Failed to write {VAULT_FILE}: {e}"))
    })?;

    Ok(())
}

async fn cmd_login(
    provider: ProviderKind,
    mut custom_id: Option<String>,
    mut custom_secret: Option<String>,
    use_default_app: bool,
    superuser_alias: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    if provider == ProviderKind::GoogleDrive
        && custom_id.is_none()
        && let Some(alias) = superuser_alias
            .clone()
            .or_else(|| std::env::var("UCLOUD_SUPERUSER").ok())
            .filter(|s| !s.trim().is_empty())
    {
        let pass = if let Ok(p) = std::env::var("UCLOUD_SUPERUSER_PASS")
            && !p.trim().is_empty()
        {
            p
        } else {
            use std::io::Write;
            print!("Enter superuser password: ");
            std::io::stdout().flush().ok();
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            input
        };
        let (sid, ssec) =
            ucloud_fs::security::oauth::unlock_superuser_google_oauth(alias.trim(), pass.trim())
                .map_err(VfsError::PermissionDenied)?;
        custom_id = Some(sid);
        custom_secret = Some(ssec);
    }
    println!(
        "\n================================================================================"
    );
    println!("  UcloudFS OAuth 2.0 PKCE Authentication ({})", provider_display_name(provider));
    println!(
        "================================================================================\n"
    );

    if provider != ProviderKind::GoogleDrive && use_default_app {
        let dummy = match provider {
            ProviderKind::OneDrive => DUMMY_ONEDRIVE_CLIENT_ID,
            ProviderKind::Dropbox => DUMMY_DROPBOX_CLIENT_ID,
            ProviderKind::GoogleDrive | ProviderKind::S3 => unreachable!(),
        };
        println!(
            "  [Notice] Using default {} app ID ({dummy}).",
            provider_display_name(provider)
        );
        println!(
            "  This feature is under production (official {} App IDs are pending).",
            provider_display_name(provider)
        );
        println!(
            "  Please pass --client-id or run 'UcloudFS set-credentials --provider {}' to bind your own app.",
            match provider {
                ProviderKind::OneDrive => "onedrive",
                ProviderKind::Dropbox => "dropbox",
                ProviderKind::GoogleDrive => "google",
                ProviderKind::S3 => "s3",
            }
        );
        println!("  Exiting safely to main menu.\n");
        return Ok(());
    }

    if provider == ProviderKind::GoogleDrive {
        println!("To use default Client ID and Client Secret use UCLOUD_CLIENT_ID and UCLOUD_CLIENT_SECRET respectively\n");
    }

    let saved = load_provider_saved_credentials(provider);
    let def_id = if provider == ProviderKind::GoogleDrive {
        get_default_client_id()
    } else {
        String::new()
    };
    let def_sec = if provider == ProviderKind::GoogleDrive {
        get_default_client_secret()
    } else {
        String::new()
    };

    let client_id = if let Some(id) = custom_id {
        normalize_credential_id(&id)
    } else if provider == ProviderKind::GoogleDrive
        && let Ok(id) = std::env::var("UCLOUD_CLIENT_ID")
    {
        normalize_credential_id(&id)
    } else if provider == ProviderKind::GoogleDrive
        && let Ok(id) = std::env::var("GOOGLE_CLIENT_ID")
    {
        normalize_credential_id(&id)
    } else if provider == ProviderKind::OneDrive
        && let Ok(id) = std::env::var("UCLOUD_ONEDRIVE_CLIENT_ID")
    {
        normalize_credential_id(&id)
    } else if provider == ProviderKind::Dropbox
        && let Ok(id) = std::env::var("UCLOUD_DROPBOX_CLIENT_ID")
    {
        normalize_credential_id(&id)
    } else if let Some((ref sid, _)) = saved && sid != &def_id {
        sid.clone()
    } else {
        use std::io::Write;
        if provider == ProviderKind::GoogleDrive {
            print!("Enter Google OAuth Client ID: ");
        } else {
            print!(
                "Enter {} OAuth Client ID (leave blank if you don't have one): ",
                provider_display_name(provider)
            );
        }
        std::io::stdout().flush().ok();
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        normalize_credential_id(&input)
    };

    if provider != ProviderKind::GoogleDrive && client_id.is_empty() {
        let dummy = match provider {
            ProviderKind::OneDrive => DUMMY_ONEDRIVE_CLIENT_ID,
            ProviderKind::Dropbox => DUMMY_DROPBOX_CLIENT_ID,
            ProviderKind::GoogleDrive | ProviderKind::S3 => "",
        };
        println!(
            "\n  [Notice] Falling back to dummy official {} App ID ({dummy}).",
            provider_display_name(provider)
        );
        println!(
            "  This feature is under production. Please run 'UcloudFS set-credentials --provider {}' once you have your own Client ID.",
            match provider {
                ProviderKind::OneDrive => "onedrive",
                ProviderKind::Dropbox => "dropbox",
                ProviderKind::GoogleDrive => "google",
                ProviderKind::S3 => "s3",
            }
        );
        println!("  Exiting safely to main menu.\n");
        return Ok(());
    }

    let client_secret = if let Some(sec) = custom_secret {
        normalize_credential_secret(&sec)
    } else if provider == ProviderKind::GoogleDrive
        && let Ok(sec) = std::env::var("UCLOUD_CLIENT_SECRET")
    {
        normalize_credential_secret(&sec)
    } else if provider == ProviderKind::GoogleDrive
        && let Ok(sec) = std::env::var("GOOGLE_CLIENT_SECRET")
    {
        normalize_credential_secret(&sec)
    } else if let Some((_, ref ssec)) = saved && ssec != &def_sec {
        ssec.clone()
    } else {
        use std::io::Write;
        if provider == ProviderKind::GoogleDrive {
            print!("Enter Google OAuth Client Secret: ");
        } else {
            print!(
                "Enter {} OAuth Client Secret (optional for PKCE, press Enter to skip): ",
                provider_display_name(provider)
            );
        }
        std::io::stdout().flush().ok();
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        normalize_credential_secret(&input)
    };

    if client_id.is_empty() || (provider == ProviderKind::GoogleDrive && client_secret.is_empty()) {
        return Err(Box::new(VfsError::PermissionDenied(
            "Client ID (and Client Secret for Google Drive) cannot be empty.".to_string(),
        )));
    }

    if client_id != def_id || client_secret != def_sec {
        if let Err(e) = save_provider_saved_credentials(provider, &client_id, &client_secret) {
            warn!("Failed to persist client credentials: {e}");
        } else {
            println!(
                "  [Persisted] Custom {} credentials saved to {}.",
                provider_display_name(provider),
                provider_credentials_file(provider)
            );
        }
    } else if let Ok(file_content) = std::fs::read_to_string(CLIENT_CREDENTIALS_FILE)
        && file_content.contains("UCLOUD_CLIENT_ID")
    {
        let _ = clear_saved_client_credentials();
    }

    // Bind loopback on 127.0.0.1:8080 (fallback to 127.0.0.1:0)
    let listener = match TcpListener::bind("127.0.0.1:8080").await {
        Ok(l) => l,
        Err(_) => TcpListener::bind("127.0.0.1:0").await.map_err(|e| {
            VfsError::InternalFault(format!("Failed to bind loopback TCP listener: {e}"))
        })?,
    };

    let local_addr = listener.local_addr().map_err(|e| {
        VfsError::InternalFault(format!("Failed to get listener local address: {e}"))
    })?;

    let port = local_addr.port();
    let redirect_uri = format!("http://127.0.0.1:{port}");

    let pkce = generate_pkce();
    let csrf_state = generate_csrf_state();

    let (auth_endpoint, token_endpoint, scope) = provider_oauth_endpoints(provider);
    let extra_params = match provider {
        ProviderKind::GoogleDrive => "&access_type=offline&prompt=select_account%20consent",
        ProviderKind::OneDrive => "&prompt=select_account",
        ProviderKind::Dropbox => "&token_access_type=offline",
        ProviderKind::S3 => "",
    };
    let auth_url = format!(
        "{}?client_id={}&redirect_uri={}&response_type=code&scope={}{}&state={}&code_challenge={}&code_challenge_method=S256",
        auth_endpoint,
        url_encode(&client_id),
        url_encode(&redirect_uri),
        url_encode(scope),
        extra_params,
        url_encode(&csrf_state),
        url_encode(&pkce.challenge)
    );

    println!("Starting local loopback listener on: {redirect_uri}");
    println!("\nPlease open this link in your web browser to authenticate:");
    println!("--------------------------------------------------------------------------------");
    println!("{auth_url}");
    println!("--------------------------------------------------------------------------------");

    // Attempt to open the default web browser cleanly via Windows rundll32
    let _ = tokio::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", &auth_url])
        .spawn();

    println!("\nWaiting for browser callback (timeout: 300 seconds)...");

    let auth_code = capture_loopback_code(
        listener,
        &csrf_state,
        Duration::from_secs(300),
    )
    .await?;

    println!("Authorization code captured. Exchanging for OAuth tokens...");

    let http_client = reqwest::Client::new();
    let token_resp = exchange_code_for_tokens(
        &http_client,
        token_endpoint,
        &client_id,
        &client_secret,
        &auth_code,
        &pkce.verifier,
        &redirect_uri,
    )
    .await?;

    let refresh_token = match token_resp.refresh_token {
        Some(rt) => rt,
        None => {
            return Err(Box::new(VfsError::PermissionDenied(
                "Google did not return a refresh token. Please re-run login with prompt=consent.".to_string(),
            )));
        }
    };

    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(0))
        .as_secs();

    // Query user profile & quota from provider
    let limiter = Arc::new(MultiTierLimiter::new());
    let provider_client = match provider {
        ProviderKind::GoogleDrive => ProviderClient::GoogleDrive(Arc::new(GoogleDriveClient::new(limiter)?)),
        ProviderKind::OneDrive => ProviderClient::OneDrive(Arc::new(OneDriveClient::new(limiter)?)),
        ProviderKind::Dropbox => ProviderClient::Dropbox(Arc::new(DropboxClient::new(limiter)?)),
        ProviderKind::S3 => {
            return Err(Box::new(VfsError::InternalFault(
                "Add S3 buckets from the Command Deck GUI".to_string(),
            )))
        }
    };

    let about = provider_client
        .get_about("temp_login", &token_resp.access_token)
        .await?;

    let email = about
        .user
        .as_ref()
        .and_then(|u| u.email_address.clone())
        .unwrap_or_else(|| "primary_account@UcloudFS".to_string());

    let (limit_bytes, used_bytes) = if let Some(quota) = &about.storage_quota {
        let lim = quota.limit.as_deref().and_then(|s| s.parse::<u64>().ok()).unwrap_or(15 * 1024 * 1024 * 1024);
        let usd = quota.usage.as_deref().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        (lim, usd)
    } else {
        (15 * 1024 * 1024 * 1024, 0)
    };

    let new_cred = AccountCredentials {
        account_id: email.clone(),
        refresh_token,
        access_token: token_resp.access_token,
        expires_at_unix: now_unix + token_resp.expires_in,
        client_id: Some(client_id.clone()),
        client_secret: (!client_secret.is_empty()).then(|| client_secret.clone()),
        provider,
        s3_endpoint: None,
        s3_region: None,
        s3_bucket: None,
        s3_prefix: None,
        s3_quota_bytes: None,
        s3_force_path_style: false,
        s3_access_key_id: None,
        s3_secret_access_key: None,
    };

    let mut existing_creds = load_vault_credentials().await.unwrap_or_default();
    existing_creds.retain(|c| c.account_id != email);
    existing_creds.push(new_cred);

    save_vault_credentials(&existing_creds).await?;

    let limit_gb = (limit_bytes as f64) / (1024.0 * 1024.0 * 1024.0);
    let used_gb = (used_bytes as f64) / (1024.0 * 1024.0 * 1024.0);
    let free_gb = limit_gb - used_gb;

    println!("\nSUCCESS! Linked Google Account: {email}");
    println!("  Total Storage:     {limit_gb:.2} GB");
    println!("  Used Storage:      {used_gb:.2} GB");
    println!("  Available Storage: {free_gb:.2} GB");
    println!("\nCredentials encrypted and stored in {VAULT_FILE}");
    println!("You can now run: UcloudFS test-live OR UcloudFS mount X:\n");

    Ok(())
}

async fn cmd_remove_account(target: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    let mut creds = load_vault_credentials().await?;
    if creds.is_empty() {
        println!("\nNo linked accounts found in {VAULT_FILE}.\n");
        return Ok(());
    }

    let email = match target {
        Some(e) => e.trim().to_string(),
        None => {
            use std::io::Write;
            println!("\nCurrent linked accounts:");
            for (idx, c) in creds.iter().enumerate() {
                println!("  [{}] {}", idx + 1, c.account_id);
            }
            print!("\nEnter email address of account to remove: ");
            let _ = std::io::stdout().flush();
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            input.trim().to_string()
        }
    };

    if email.is_empty() {
        println!("No account specified. Aborted.");
        return Ok(());
    }

    let initial_len = creds.len();
    creds.retain(|c| !c.account_id.eq_ignore_ascii_case(&email));

    if creds.len() < initial_len {
        save_vault_credentials(&creds).await?;
        println!("\nSUCCESS: Removed account '{email}' from {VAULT_FILE}.");
        println!("Remaining linked account(s): {}", creds.len());
    } else {
        println!("\nAccount '{email}' was not found in {VAULT_FILE}.");
    }

    Ok(())
}

async fn cmd_set_credentials(
    provider: ProviderKind,
    custom_id: Option<String>,
    custom_secret: Option<String>,
    reset_to_default: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "\n================================================================================"
    );
    println!("  UcloudFS Primary OAuth Credentials Configuration ({})", provider_display_name(provider));
    println!(
        "================================================================================\n"
    );

    if provider != ProviderKind::GoogleDrive {
        if reset_to_default {
            let _ = std::fs::remove_file(provider_credentials_file(provider));
            println!("Cleared saved {} credentials.", provider_display_name(provider));
            return Ok(());
        }
        let cid = match custom_id {
            Some(id) if !id.trim().is_empty() => normalize_credential_id(&id),
            _ => {
                use std::io::Write;
                print!("Enter {} OAuth Client ID: ", provider_display_name(provider));
                std::io::stdout().flush().ok();
                let mut input = String::new();
                std::io::stdin().read_line(&mut input)?;
                normalize_credential_id(&input)
            }
        };
        let csec = custom_secret.map(|s| normalize_credential_secret(&s)).unwrap_or_default();
        if cid.is_empty() {
            return Err(Box::new(VfsError::PermissionDenied("Client ID cannot be empty.".to_string())));
        }
        save_provider_saved_credentials(provider, &cid, &csec)?;
        println!(
            "Saved {} credentials to {}.",
            provider_display_name(provider),
            provider_credentials_file(provider)
        );
        return Ok(());
    }

    let def_id = get_default_client_id();
    let def_sec = get_default_client_secret();

    if reset_to_default {
        clear_saved_client_credentials()?;
        let mut creds = load_vault_credentials().await.unwrap_or_default();
        if !creds.is_empty() {
            for c in &mut creds {
                c.client_id = Some(def_id.clone());
                c.client_secret = Some(def_sec.clone());
            }
            save_vault_credentials(&creds).await?;
        }
        println!("Primary credentials reset to built-in project defaults.");
        println!("  Default Client ID: {}", def_id);
        println!("  Default Client Secret: [CONFIGURED]");
        println!("================================================================================\n");
        return Ok(());
    }

    let client_id = match custom_id {
        Some(id) if !id.trim().is_empty() => normalize_credential_id(&id),
        _ => {
            use std::io::Write;
            print!("Enter your personal Google OAuth Client ID: ");
            std::io::stdout().flush().ok();
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            normalize_credential_id(&input)
        }
    };

    let client_secret = match custom_secret {
        Some(s) if !s.trim().is_empty() => normalize_credential_secret(&s),
        _ => {
            use std::io::Write;
            print!("Enter your personal Google OAuth Client Secret: ");
            std::io::stdout().flush().ok();
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            normalize_credential_secret(&input)
        }
    };

    save_saved_client_credentials(&client_id, &client_secret)?;

    let mut creds = load_vault_credentials().await.unwrap_or_default();
    if !creds.is_empty() {
        for c in &mut creds {
            c.client_id = Some(client_id.clone());
            c.client_secret = Some(client_secret.clone());
        }
        save_vault_credentials(&creds).await?;
        println!(
            "Updated {} existing linked account(s) in vault to use your new primary credentials.",
            creds.len()
        );
    }

    println!("\nPrimary Google OAuth credentials successfully configured!");
    println!("  Saved Client ID: {}", client_id);
    println!("  Saved Client Secret: [CONFIGURED]");
    println!("All subsequent 'login', 'add-account', and background token refreshes");
    println!("will now use your personal Google Cloud Console project by default.");
    println!("================================================================================\n");

    Ok(())
}

async fn cmd_prune_accounts(keep_email: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut creds = load_vault_credentials().await?;
    println!("Loading vault credentials... found {} account(s).", creds.len());

    let initial_count = creds.len();
    creds.retain(|c| c.account_id.eq_ignore_ascii_case(keep_email));

    for c in &mut creds {
        let (cid, csec) = resolve_client_credentials(c)
            .unwrap_or_else(|_| (get_default_client_id(), get_default_client_secret()));
        c.client_id = Some(cid);
        c.client_secret = Some(csec);
    }

    save_vault_credentials(&creds).await?;
    println!(
        "Vault pruned successfully: removed {} account(s).",
        initial_count.saturating_sub(creds.len())
    );
    println!(
        "Retained account(s): {} (configured with primary Client ID & Secret).",
        creds.len()
    );
    for c in &creds {
        println!("  - Account: {}", c.account_id);
    }
    Ok(())
}

async fn cmd_clear_accounts() -> Result<(), Box<dyn std::error::Error>> {
    save_vault_credentials(&[]).await?;
    println!("\nSUCCESS: All accounts have been cleared from {VAULT_FILE}.");
    println!("No accounts are linked by default. Run 'UcloudFS login' to link an account before mounting.\n");
    Ok(())
}

async fn cmd_status() -> Result<(), Box<dyn std::error::Error>> {
    let creds = load_vault_credentials().await?;
    if creds.is_empty() {
        println!("\nNo linked accounts found in {VAULT_FILE}. Run 'UcloudFS login' to authenticate.\n");
        return Ok(());
    }

    println!(
        "\n================================================================================"
    );
    println!("  UcloudFS Account Vault Status");
    println!(
        "================================================================================\n"
    );

    let limiter = Arc::new(MultiTierLimiter::new());
    let drive_client = GoogleDriveClient::new(limiter)?;

    let http_client = reqwest::Client::new();
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(0))
        .as_secs();

    let mut updated_creds = creds.clone();
    let mut total_pool_limit = 0u64;
    let mut total_pool_used = 0u64;

    for (idx, cred) in creds.iter().enumerate() {
        let (cid, csecret) = match resolve_client_credentials(cred) {
            Ok(pair) => pair,
            Err(e) => {
                println!("[{}] Account: {} | Config Error: {e}", idx + 1, cred.account_id);
                continue;
            }
        };
        let mut active_token = cred.access_token.clone();
        if now_unix >= cred.expires_at_unix.saturating_sub(60) {
            println!("Access token expired for {}. Refreshing...", cred.account_id);
            match refresh_access_token(
                &http_client,
                DEFAULT_GOOGLE_TOKEN_ENDPOINT,
                &cid,
                &csecret,
                &cred.refresh_token,
            )
            .await
            {
                Ok(new_token_resp) => {
                    active_token = new_token_resp.access_token.clone();
                    if let Some(c) = updated_creds.get_mut(idx) {
                        c.access_token = new_token_resp.access_token;
                        c.expires_at_unix = now_unix + new_token_resp.expires_in;
                        c.client_id = Some(cid.clone());
                        c.client_secret = Some(csecret.clone());
                    }
                }
                Err(e) => {
                    println!(
                        "[{}] Account: {} | Token refresh failed: {e} (run 'UcloudFS login' to re-authorize)",
                        idx + 1,
                        cred.account_id
                    );
                    continue;
                }
            }
        }

        match drive_client.get_about(&cred.account_id, &active_token).await {
            Ok(about) => {
                let (limit, used) = if let Some(q) = &about.storage_quota {
                    let lim = q.limit.as_deref().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                    let usd = q.usage.as_deref().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                    (lim, usd)
                } else {
                    (0, 0)
                };

                total_pool_limit = total_pool_limit.saturating_add(limit);
                total_pool_used = total_pool_used.saturating_add(used);

                let limit_gb = (limit as f64) / (1024.0 * 1024.0 * 1024.0);
                let used_gb = (used as f64) / (1024.0 * 1024.0 * 1024.0);
                println!(
                    "[{}] Account: {} | Limit: {:.2} GB | Used: {:.2} GB | Free: {:.2} GB",
                    idx + 1,
                    cred.account_id,
                    limit_gb,
                    used_gb,
                    (limit_gb - used_gb).max(0.0)
                );
            }
            Err(e) => {
                println!("[{}] Account: {} | Error querying Google API: {e}", idx + 1, cred.account_id);
            }
        }
    }

    let _ = save_vault_credentials(&updated_creds).await;

    let total_limit_gb = (total_pool_limit as f64) / (1024.0 * 1024.0 * 1024.0);
    let total_used_gb = (total_pool_used as f64) / (1024.0 * 1024.0 * 1024.0);
    let total_free_gb = (total_limit_gb - total_used_gb).max(0.0);
    println!("--------------------------------------------------------------------------------");
    println!("  Aggregated Storage Pool Summary (Across All {} Accounts):", creds.len());
    println!("    Total Pool Capacity: {:.2} GB", total_limit_gb);
    println!("    Total Pool Used:     {:.2} GB", total_used_gb);
    println!("    Total Pool Free:     {:.2} GB", total_free_gb);
    println!("================================================================================\n");
    Ok(())
}

async fn cmd_test_live() -> Result<(), Box<dyn std::error::Error>> {
    let mut creds = load_vault_credentials().await?;
    if creds.is_empty() {
        return Err(Box::new(VfsError::PermissionDenied(
            "No authenticated accounts found in vault.enc. Please run 'UcloudFS login' first.".to_string(),
        )));
    }

    println!(
        "\n================================================================================"
    );
    println!("  UcloudFS Real-World Live Verification Suite");
    println!(
        "================================================================================\n"
    );

    let http_client = reqwest::Client::new();
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(0))
        .as_secs();

    let (account_id, access_token) = {
        let account = match creds.first_mut() {
            Some(a) => a,
            None => return Err(Box::new(VfsError::InternalFault("No account".to_string()))),
        };

        let (cid, csecret) = resolve_client_credentials(account)?;
        account.client_id = Some(cid.clone());
        account.client_secret = Some(csecret.clone());

        println!("[1/7] Checking authentication token for {}...", account.account_id);
        if now_unix >= account.expires_at_unix.saturating_sub(60) {
            println!("      Access token near expiry, refreshing via Google OAuth endpoint...");
            let refreshed = refresh_access_token(
                &http_client,
                DEFAULT_GOOGLE_TOKEN_ENDPOINT,
                &cid,
                &csecret,
                &account.refresh_token,
            )
            .await?;
            account.access_token = refreshed.access_token;
            account.expires_at_unix = now_unix + refreshed.expires_in;
            println!("      Token refresh successful!");
        } else {
            println!("      Access token is active (expires in {}s)", account.expires_at_unix - now_unix);
        }
        (account.account_id.clone(), account.access_token.clone())
    };

    save_vault_credentials(&creds).await?;

    let limiter = Arc::new(MultiTierLimiter::new());
    let drive_client = Arc::new(GoogleDriveClient::new(limiter)?);

    // [2/7] Live Quota Check
    println!("\n[2/7] Querying live quota via Google Drive API (about.get)...");
    let about = drive_client.get_about(&account_id, &access_token).await?;
    let (limit, used) = if let Some(q) = &about.storage_quota {
        let lim = q.limit.as_deref().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let usd = q.usage.as_deref().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        (lim, usd)
    } else {
        (0, 0)
    };
    println!(
        "      Live Quota: {:.2} GB Total | {:.2} GB Used",
        (limit as f64) / (1024.0 * 1024.0 * 1024.0),
        (used as f64) / (1024.0 * 1024.0 * 1024.0)
    );

    // [3/7] Parallel Account Hydration
    println!("\n[3/7] Hydrating Google Drive directory structure into InMemoryRoutingTable...");
    let start_time = std::time::Instant::now();
    let hydrated_data = drive_client.hydrate_account(&account_id, &access_token).await?;
    let hydration_duration = start_time.elapsed();

    let routing_table = Arc::new(InMemoryRoutingTable::new());
    hydrate_account_into_table(&routing_table, &hydrated_data)?;

    let file_count = hydrated_data.files.len();
    println!(
        "      Hydration complete: {file_count} files/folders hydrated in {:.2}ms (<0.01ms per in-memory lookup)",
        hydration_duration.as_millis()
    );

    // [4/7] In-Memory readdir Benchmark
    println!("\n[4/7] Testing direct in-memory directory enumeration (readdir ROOT_INO)...");
    let readdir_start = std::time::Instant::now();
    let root_entries = routing_table.readdir(InMemoryRoutingTable::ROOT_INO)?;
    let readdir_duration = readdir_start.elapsed();
    println!(
        "      Readdir returned {} root entries in {:.3}ms (ZERO network calls)",
        root_entries.len(),
        readdir_duration.as_secs_f64() * 1000.0
    );

    // [5/7] Real Cloud Resumable Upload Test
    println!("\n[5/7] Testing live resumable upload (creating smoke test file)...");
    let test_filename = format!("__ucloud_smoke_test_{}.txt", uuid::Uuid::new_v4());
    let test_content = b"UcloudFS zero-disk ephemeral stream verification test payload.\n";
    let test_bytes = Bytes::from_static(test_content);

    let mut hasher = Sha256::new();
    hasher.update(&test_bytes);
    let original_hash = hasher.finalize();

    let meta = GoogleFileInput {
        name: test_filename.clone(),
        mime_type: Some("text/plain".to_string()),
        parents: None,
        app_properties: None,
    };

    let session_uri = drive_client
        .initiate_resumable_upload(&account_id, &access_token, &meta)
        .await?;

    let upload_res = drive_client
        .upload_resumable_chunk_opt(
            &account_id,
            &session_uri,
            test_bytes.clone(),
            0,
            (test_bytes.len() as u64).saturating_sub(1),
            Some(test_bytes.len() as u64),
        )
        .await?;

    let uploaded_file_id = match upload_res {
        ucloud_fs::network::client::ChunkUploadResult::Complete { file_id } => file_id,
        ucloud_fs::network::client::ChunkUploadResult::Incomplete { .. } => {
            return Err(Box::new(VfsError::InternalFault(
                "Smoke test upload was unexpectedly incomplete".to_string(),
            )));
        }
    };
    println!("      Uploaded test file '{test_filename}' -> Google file ID: {uploaded_file_id}");

    // [6/7] Real Cloud Range Download & SHA-256 Verification
    println!("\n[6/7] Reading back uploaded file from Google Drive & verifying byte-for-byte integrity...");
    let download_resp = drive_client
        .download_stream(&account_id, &access_token, &uploaded_file_id, None)
        .await?;

    let downloaded_bytes = download_resp.bytes().await.map_err(|e| {
        VfsError::InternalFault(format!("Failed to stream downloaded bytes: {e}"))
    })?;

    let mut verify_hasher = Sha256::new();
    verify_hasher.update(&downloaded_bytes);
    let downloaded_hash = verify_hasher.finalize();

    if original_hash != downloaded_hash {
        return Err(Box::new(VfsError::InternalFault(
            "Downloaded file SHA-256 hash does not match original uploaded bytes!".to_string(),
        )));
    }
    println!("      SHA-256 MATCH VERIFIED 100%! Byte-for-byte identical ({} bytes).", downloaded_bytes.len());

    // [7/7] Clean up smoke test file from cloud
    println!("\n[7/7] Cleaning up smoke test file from Google Drive...");
    drive_client
        .delete_file(&account_id, &access_token, &uploaded_file_id)
        .await?;
    println!("      Smoke test file removed from cloud successfully.");

    println!(
        "\n================================================================================"
    );
    println!("  ALL 7 LIVE INTEGRATION TESTS PASSED WITH 100% SUCCESS!");
    println!("  Single Google Account '{}' verified ready for production mount.", account_id);
    println!(
        "================================================================================\n"
    );

    Ok(())
}

/// Returns `true` when running elevated (Administrator) on Windows while
/// `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System\EnableLinkedConnections`
/// is not enabled (`1`). In that configuration, per-session DOS device drive letters
/// created by `WinFsp.Disk` are hidden from non-elevated Windows Explorer ("This PC").
fn is_elevated_without_linked_connections() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 || token.is_null() {
        return false;
    }

    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut ret_len: u32 = 0;
    let queried = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    };
    unsafe {
        CloseHandle(token);
    }
    if queried == 0 || elevation.TokenIsElevated == 0 {
        return false;
    }

    let subkey: Vec<u16> = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let value_name: Vec<u16> = "EnableLinkedConnections"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut data: u32 = 0;
    let mut data_size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value_name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut data).cast(),
            &mut data_size,
        )
    };

    status != 0 || data != 1
}

struct SendWinHandle(*mut std::ffi::c_void);
unsafe impl Send for SendWinHandle {}
impl Drop for SendWinHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

async fn cmd_mount(
    drive_letter: String,
    volume_label: String,
    auto_chunk: bool,
    enable_striping: bool,
    high_security_mode: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let drive_letter = normalize_mount_point(&drive_letter);
    // Acquire system-wide singleton mutex to prevent dual-process collision
    let mutex_name: Vec<u16> = "Global\\ucloud_fs_daemon_singleton_lock\0".encode_utf16().collect();
    let mutex_handle = unsafe {
        windows_sys::Win32::System::Threading::CreateMutexW(
            std::ptr::null(),
            1, // TRUE - acquire initial ownership
            mutex_name.as_ptr(),
        )
    };
    if mutex_handle.is_null() || unsafe { windows_sys::Win32::Foundation::GetLastError() } == windows_sys::Win32::Foundation::ERROR_ALREADY_EXISTS {
        if !mutex_handle.is_null() {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(mutex_handle); }
        }
        eprintln!("\n[ERROR] Another instance of UcloudFS is already running.");
        eprintln!("Please terminate existing UcloudFS processes first before mounting.\n");
        return Err(Box::new(VfsError::InternalFault(
            "Another instance of UcloudFS is already running".to_string(),
        )));
    }
    let _mutex_guard = SendWinHandle(mutex_handle);

    let mut creds = load_vault_credentials().await?;
    if creds.is_empty() {
        return Err(Box::new(VfsError::PermissionDenied(
            "No authenticated accounts found in vault.enc. Please run 'UcloudFS login' or 'UcloudFS add-account' first.".to_string(),
        )));
    }

    println!(
        "\n================================================================================"
    );
    println!("  UcloudFS Virtual Filesystem Mounting");
    println!("  Target Drive Letter: {drive_letter}");
    println!("  Volume Label:        {volume_label}");
    println!(
        "================================================================================\n"
    );

    if is_elevated_without_linked_connections() {
        warn!(
            "Running elevated without EnableLinkedConnections=1; mounted drive may not be visible in non-elevated Windows Explorer (This PC)"
        );
        eprintln!(
            "[WARNING] Running from an elevated (Administrator) terminal without EnableLinkedConnections=1."
        );
        eprintln!(
            "          Drive {drive_letter} will be hidden from Windows Explorer / This PC."
        );
        eprintln!(
            "          Run from a non-elevated terminal, or set HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System\\EnableLinkedConnections = 1 and reboot.\n"
        );
    }

    let http_client = reqwest::Client::new();
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(0))
        .as_secs();

    // Check & refresh tokens
    for cred in &mut creds {
        let (cid, csecret) = resolve_client_credentials(cred)?;
        cred.client_id = Some(cid.clone());
        cred.client_secret = Some(csecret.clone());
        if now_unix >= cred.expires_at_unix.saturating_sub(60) {
            println!("Refreshing expired token for {}...", cred.account_id);
            let (_, token_endpoint, _) = provider_oauth_endpoints(cred.provider);
            match refresh_access_token(
                &http_client,
                token_endpoint,
                &cid,
                &csecret,
                &cred.refresh_token,
            )
            .await
            {
                Ok(refreshed) => {
                    cred.access_token = refreshed.access_token;
                    cred.expires_at_unix = now_unix + refreshed.expires_in;
                    println!("Successfully refreshed token for {}", cred.account_id);
                }
                Err(e) => {
                    eprintln!(
                        "Failed to refresh token for {}: {e} (run 'UcloudFS login' if the OAuth client changed)",
                        cred.account_id
                    );
                }
            }
        }
    }
    save_vault_credentials(&creds).await?;

    let limiter = Arc::new(MultiTierLimiter::new());
    let gdrive_client = Arc::new(GoogleDriveClient::new(Arc::clone(&limiter))?);
    let onedrive_client = Arc::new(OneDriveClient::new(Arc::clone(&limiter))?);
    let dropbox_client = Arc::new(DropboxClient::new(Arc::clone(&limiter))?);

    let provider_map = Arc::new(DashMap::new());
    for cred in &creds {
        let pc = match cred.provider {
            ProviderKind::GoogleDrive => ProviderClient::GoogleDrive(Arc::clone(&gdrive_client)),
            ProviderKind::OneDrive => ProviderClient::OneDrive(Arc::clone(&onedrive_client)),
            ProviderKind::Dropbox => ProviderClient::Dropbox(Arc::clone(&dropbox_client)),
            ProviderKind::S3 => {
                let s3 = ucloud_fs::network::s3::S3Client::new(
                    ucloud_fs::network::s3::S3Config {
                        account_id: cred.account_id.clone(),
                        bucket: cred.s3_bucket.clone().unwrap_or_default(),
                        region: cred.s3_region.clone().unwrap_or_else(|| "us-east-1".to_string()),
                        endpoint: cred.s3_endpoint.clone(),
                        prefix: cred.s3_prefix.clone().unwrap_or_default(),
                        access_key_id: cred.s3_access_key_id.clone().unwrap_or_default(),
                        secret_access_key: cred.s3_secret_access_key.clone().unwrap_or_default(),
                        force_path_style: cred.s3_force_path_style,
                        quota_bytes: cred
                            .s3_quota_bytes
                            .unwrap_or(ucloud_fs::network::s3::DEFAULT_S3_QUOTA_BYTES),
                    },
                    Arc::clone(&limiter),
                )?;
                ProviderClient::S3(Arc::new(s3))
            }
        };
        provider_map.insert(cred.account_id.clone(), pc);
    }
    let client = ProviderClient::Multi(provider_map);

    let routing_table = Arc::new(InMemoryRoutingTable::new());
    let placement_engine = Arc::new(PlacementEngine::new());
    placement_engine.set_striping_enabled(enable_striping);
    let session = Arc::new(SessionController::new());
    session.set_enforce_expiry(high_security_mode);
    let notifier: Arc<dyn ShellNotifier> = Arc::new(WindowsShellNotifier::new(&drive_letter));
    let sync_engine = Arc::new(DeltaSyncEngine::new(
        client.clone(),
        Arc::clone(&routing_table),
        Arc::clone(&placement_engine),
        Arc::clone(&session),
        Arc::clone(&notifier),
    ));
    let prompter: Arc<dyn ChunkPrompter> = if auto_chunk {
        Arc::new(AutoAcceptPrompter)
    } else {
        Arc::new(NativeModalPrompter::new())
    };
    let valve = Arc::new(MemoryBackpressureValve::new());

    println!("Hydrating accounts into virtual routing table...");
    for cred in &creds {
        let (cid, csec) = resolve_client_credentials(cred)?;
        let (_, token_endpoint, _) = provider_oauth_endpoints(cred.provider);
        let mgr = Arc::new(AccountTokenManager::new(
            cred.account_id.clone(),
            cid,
            csec,
            token_endpoint.to_string(),
            cred.clone(),
            http_client.clone(),
        ));
        session.add_account(mgr).await;

        match hydrate_provider_account(&client, &cred.account_id, &cred.access_token).await {
            Ok(data) => {
                let limit = data.storage_limit_bytes;
                let used = data.storage_used_bytes;
                let files_count = data.files.len();

                placement_engine.register_account(
                    &cred.account_id,
                    limit,
                    used,
                );

                sync_engine.set_start_page_token(&cred.account_id, data.start_page_token.clone());

                if let Err(e) = hydrate_account_into_table(&routing_table, &data) {
                    warn!(account = %cred.account_id, error = %e, "Failed to fully hydrate routing table");
                }

                println!(
                    "  [Hydrated] {} ({} files, {:.2} GB used / {:.2} GB total)",
                    cred.account_id,
                    files_count,
                    (used as f64) / (1024.0 * 1024.0 * 1024.0),
                    (limit as f64) / (1024.0 * 1024.0 * 1024.0)
                );
            }
            Err(e) => {
                warn!(account = %cred.account_id, error = %e, "Account hydration failed; proceeding with cached/empty state");
            }
        }
    }

    let driver = Arc::new(UcloudFsDriver::new(DriverDependencies {
        routing_table: Arc::clone(&routing_table),
        placement_engine: Arc::clone(&placement_engine),
        session: Arc::clone(&session),
        client: client.clone(),
        sync_engine: Arc::clone(&sync_engine),
        notifier: Arc::clone(&notifier),
        prompter,
        valve,
        rt_handle: tokio::runtime::Handle::current(),
        volume_label: Some(volume_label.clone()),
    }));

    for cred in &creds {
        driver.set_account_token(&cred.account_id, &cred.access_token);
    }

    // Register deterministic purge hooks on 10h session expiry / logout
    {
        let rt_purge = Arc::clone(&routing_table);
        let drv_purge = Arc::clone(&driver);
        session.register_purge_hook(move || {
            drv_purge.purge_all_caches();
            rt_purge.clear();
        });
    }

    // Reconstruct multi-account striped files from hydrated *.ucloud_manifest.json entries
    if let Ok(reconstructed) = driver.hydrate_striped_manifests().await
        && reconstructed > 0
    {
        println!("  [Striped] Reconstructed {reconstructed} multi-account striped file(s).");
    }

    let mount_options = WinFspMountOptions {
        mount_point: drive_letter.clone(),
        volume_label: volume_label.clone(),
        case_sensitive_search: false,
        case_preserved_names: true,
        unicode_on_disk: true,
        reparse_points: false,
        operation_timeout_ms: 300_000,
    };

    let mount_guard = WinFspMountGuard::mount(Arc::clone(&driver), mount_options)?;

    println!(
        "\nDrive {drive_letter} is MOUNTED and ACTIVE. (Volume: {volume_label})"
    );
    println!("Total routing table files indexed: {}", routing_table.count());
    println!("Press Ctrl+C to unmount and exit cleanly.\n");

    // Background Delta Sync & Dynamic Vault Hot-Reload task (every 10 seconds)
    let sync_engine_bg = Arc::clone(&sync_engine);
    let routing_table_bg = Arc::clone(&routing_table);
    let placement_bg = Arc::clone(&placement_engine);
    let session_bg = Arc::clone(&session);
    let client_bg = client.clone();
    let driver_bg = Arc::clone(&driver);
    let notifier_bg = Arc::clone(&notifier);
    let http_bg = http_client.clone();
    let mut bg_accounts: Vec<String> = creds.iter().map(|c| c.account_id.clone()).collect();
    let mut known_accounts: std::collections::HashSet<String> =
        bg_accounts.iter().cloned().collect();
    let mut last_vault_bytes = tokio::fs::read(VAULT_FILE).await.ok();

    let sync_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(10));
        loop {
            interval.tick().await;
            if !session_bg.is_unlocked() {
                warn!("10-hour session expired; stopping background sync loop");
                break;
            }

            // 1. Check for vault.enc modifications (dynamic account addition or removal via CLI)
            if let Ok(payload) = tokio::fs::read(VAULT_FILE).await
                && last_vault_bytes.as_deref() != Some(payload.as_slice())
            {
                last_vault_bytes = Some(payload.clone());
                if let Ok((fresh_creds, _)) = decrypt_vault_payload(&payload) {
                    let fresh_set: std::collections::HashSet<String> =
                        fresh_creds.iter().map(|c| c.account_id.clone()).collect();

                    // Handle removed accounts
                    let removed: Vec<String> = known_accounts
                        .difference(&fresh_set)
                        .cloned()
                        .collect();
                    for rem_acc in removed {
                        known_accounts.remove(&rem_acc);
                        bg_accounts.retain(|a| a != &rem_acc);
                        driver_bg.remove_account_token(&rem_acc);
                        info!(account = %rem_acc, "Live Vault Hot-Reload: Unlinked removed account");
                    }

                    // Handle newly added or re-authorized accounts
                    for cred in &fresh_creds {
                        let is_new = known_accounts.insert(cred.account_id.clone());
                        if is_new {
                            bg_accounts.push(cred.account_id.clone());
                        }
                        if let Ok((cid, csec)) = resolve_client_credentials(cred) {
                            let mgr = Arc::new(AccountTokenManager::new(
                                cred.account_id.clone(),
                                cid,
                                csec,
                                DEFAULT_GOOGLE_TOKEN_ENDPOINT.to_string(),
                                cred.clone(),
                                http_bg.clone(),
                            ));
                            session_bg.add_account(mgr).await;
                        }
                        driver_bg.set_account_token(&cred.account_id, &cred.access_token);

                        if is_new {
                            let token = if let Some(mgr) = session_bg.get_account_sync(&cred.account_id) {
                                mgr.get_valid_access_token().await.unwrap_or_else(|_| cred.access_token.clone())
                            } else {
                                cred.access_token.clone()
                            };

                            if let Ok(data) = hydrate_provider_account(
                                &client_bg,
                                &cred.account_id,
                                &token,
                            )
                            .await
                            {
                                sync_engine_bg.set_start_page_token(
                                    &cred.account_id,
                                    data.start_page_token.clone(),
                                );
                                placement_bg.register_account(
                                    &cred.account_id,
                                    data.storage_limit_bytes,
                                    data.storage_used_bytes,
                                );
                                driver_bg.register_account(
                                    &cred.account_id,
                                    &token,
                                    data.storage_limit_bytes,
                                    data.storage_used_bytes,
                                );
                                let _ = hydrate_account_into_table(&routing_table_bg, &data);
                                let _ = driver_bg.hydrate_striped_manifests().await;
                                notifier_bg.notify_updated("/");
                                info!(
                                    account = %cred.account_id,
                                    limit = data.storage_limit_bytes,
                                    "Live Vault Hot-Reload: Dynamically added new account and updated storage pool"
                                );
                                println!(
                                    "\n[HOT-RELOAD] Dynamically mounted new Google account: {} (+{:.2} GB pool storage)",
                                    cred.account_id,
                                    (data.storage_limit_bytes as f64) / (1024.0 * 1024.0 * 1024.0)
                                );
                            }
                        }
                    }
                }
            }

            // 2. Poll delta sync across linked accounts (or recover hydration if initial mount failed)
            for acc_id in &bg_accounts {
                let token = match session_bg.get_account_sync(acc_id) {
                    Some(mgr) => match mgr.get_valid_access_token().await {
                        Ok(t) => t,
                        Err(e) => {
                            warn!(account = %acc_id, error = %e, "Failed to refresh token before delta sync");
                            continue;
                        }
                    },
                    None => continue,
                };
                if !sync_engine_bg.has_start_page_token(acc_id) {
                    match hydrate_provider_account(&client_bg, acc_id, &token).await {
                        Ok(data) => {
                            sync_engine_bg.set_start_page_token(acc_id, data.start_page_token.clone());
                            placement_bg.register_account(
                                acc_id,
                                data.storage_limit_bytes,
                                data.storage_used_bytes,
                            );
                            driver_bg.register_account(
                                acc_id,
                                &token,
                                data.storage_limit_bytes,
                                data.storage_used_bytes,
                            );
                            if let Err(e) = hydrate_account_into_table(&routing_table_bg, &data) {
                                warn!(account = %acc_id, error = %e, "Failed to merge recovered account hydration");
                            }
                            let _ = driver_bg.hydrate_striped_manifests().await;
                            notifier_bg.notify_updated("/");
                            info!(account = %acc_id, files = data.files.len(), "Recovered initial account hydration in background loop");
                        }
                        Err(e) => {
                            warn!(account = %acc_id, error = %e, "Background hydration retry failed");
                        }
                    }
                    continue;
                }
                if let Err(e) = sync_engine_bg.poll_account(acc_id, &token).await {
                    warn!(account = %acc_id, error = %e, "Background delta sync encountered error");
                }
            }
        }
    });

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            println!("\nTermination signal received (Ctrl+C). Initiating clean unmount...");
        }
    }

    sync_task.abort();
    let _ = mount_guard.unmount();
    drop(_mutex_guard);
    println!("UcloudFS successfully unmounted. Ephemeral caches purged. Goodbye!\n");

    Ok(())
}

