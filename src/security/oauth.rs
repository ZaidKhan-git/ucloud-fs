use crate::error::VfsError;
use crate::network::provider::ProviderKind;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub const DEFAULT_GOOGLE_TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
pub const DEFAULT_GOOGLE_AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const DEFAULT_ONEDRIVE_TOKEN_ENDPOINT: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
pub const DEFAULT_ONEDRIVE_AUTH_ENDPOINT: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
pub const DEFAULT_DROPBOX_TOKEN_ENDPOINT: &str = "https://api.dropboxapi.com/oauth2/token";
pub const DEFAULT_DROPBOX_AUTH_ENDPOINT: &str = "https://www.dropbox.com/oauth2/authorize";

/// Returns `(auth_endpoint, token_endpoint, scope)` for a given cloud provider.
#[must_use]
pub fn provider_oauth_endpoints(provider: ProviderKind) -> (&'static str, &'static str, &'static str) {
    match provider {
        ProviderKind::GoogleDrive => (
            DEFAULT_GOOGLE_AUTH_ENDPOINT,
            DEFAULT_GOOGLE_TOKEN_ENDPOINT,
            "https://www.googleapis.com/auth/drive",
        ),
        ProviderKind::OneDrive => (
            DEFAULT_ONEDRIVE_AUTH_ENDPOINT,
            DEFAULT_ONEDRIVE_TOKEN_ENDPOINT,
            "Files.ReadWrite.All User.Read offline_access",
        ),
        ProviderKind::Dropbox => (
            DEFAULT_DROPBOX_AUTH_ENDPOINT,
            DEFAULT_DROPBOX_TOKEN_ENDPOINT,
            "files.metadata.read files.content.read files.content.write account_info.read",
        ),
        ProviderKind::S3 => ("", "", ""),
    }
}

/// PKCE code verifier and S256 challenge.
#[derive(Clone)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
}

impl std::fmt::Debug for PkcePair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PkcePair")
            .field("verifier", &"[REDACTED]")
            .field("challenge", &self.challenge)
            .finish()
    }
}

/// Generates a cryptographic PKCE code verifier and S256 challenge.
#[must_use]
pub fn generate_pkce() -> PkcePair {
    let mut random_bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut random_bytes);
    let verifier = URL_SAFE_NO_PAD.encode(random_bytes);

    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let hash = hasher.finalize();
    let challenge = URL_SAFE_NO_PAD.encode(hash);

    PkcePair {
        verifier,
        challenge,
    }
}

/// Generates a random 32-character CSRF state token.
#[must_use]
pub fn generate_csrf_state() -> String {
    let mut random_bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut random_bytes);
    URL_SAFE_NO_PAD.encode(random_bytes)
}

/// Google OAuth token response payload.
#[derive(Clone, Serialize, Deserialize)]
pub struct OAuthTokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    pub expires_in: u64,
    pub token_type: Option<String>,
}

impl std::fmt::Debug for OAuthTokenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthTokenResponse")
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_in", &self.expires_in)
            .field("token_type", &self.token_type)
            .finish()
    }
}

/// Minimal HTML escaping for loopback browser error responses.
fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Percent-encodes a URL query parameter value (RFC 3986 unreserved characters kept raw).
#[must_use]
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-decodes a URL query parameter string.
#[must_use]
pub fn url_decode(s: &str) -> String {
    let mut result = Vec::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex_sub = std::str::from_utf8(&bytes[i + 1..=i + 2]).unwrap_or_default();
            if let Ok(hex_val) = u8::from_str_radix(hex_sub, 16) {
                result.push(hex_val);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            result.push(b' ');
            i += 1;
            continue;
        }
        result.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&result).into_owned()
}

/// Starts an ephemeral loopback HTTP listener on `127.0.0.1:0` to capture OAuth redirect code.
pub async fn capture_loopback_code(
    listener: TcpListener,
    expected_state: &str,
    timeout_duration: Duration,
) -> Result<String, VfsError> {
    let accept_task = async {
        loop {
            let (mut socket, _) = listener.accept().await.map_err(|e| {
                VfsError::InternalFault(format!("Failed to accept loopback connection: {}", e))
            })?;

            let mut buffer = [0u8; 4096];
            let bytes_read = match socket.read(&mut buffer).await {
                Ok(n) if n > 0 => n,
                _ => continue,
            };

            let request_str = match std::str::from_utf8(&buffer[..bytes_read]) {
                Ok(s) => s,
                Err(_) => continue,
            };

            // Extract query string from GET request line: "GET /?code=...&state=... HTTP/1.1"
            let first_line = request_str.lines().next().unwrap_or("");
            let query_path = first_line.split_whitespace().nth(1).unwrap_or("");

            if query_path.starts_with("/favicon.ico") {
                let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
                let _ = socket.write_all(resp.as_bytes()).await;
                continue;
            }

            let query = query_path.split('?').nth(1).unwrap_or("");
            let mut code: Option<String> = None;
            let mut state: Option<String> = None;
            let mut oauth_err: Option<String> = None;

            for param in query.split('&') {
                if let Some((k, v)) = param.split_once('=') {
                    if k == "code" {
                        code = Some(url_decode(v));
                    } else if k == "state" {
                        state = Some(url_decode(v));
                    } else if k == "error" {
                        oauth_err = Some(url_decode(v));
                    }
                }
            }

            if let Some(err_msg) = oauth_err {
                let safe_err = escape_html(&err_msg);
                let resp = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html\r\n\r\n<h3>Authentication Error: {safe_err}</h3>"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                return Err(VfsError::PermissionDenied(format!("Google OAuth error: {err_msg}")));
            }

            if state.as_deref() != Some(expected_state) {
                let resp = "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html\r\n\r\n<h3>CSRF State Mismatch</h3>";
                let _ = socket.write_all(resp.as_bytes()).await;
                return Err(VfsError::PermissionDenied(
                    "CSRF state validation failed".to_string(),
                ));
            }

            let auth_code = code.ok_or_else(|| {
                VfsError::PermissionDenied("Missing authorization code in OAuth redirect".to_string())
            })?;

            let success_resp = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n\
                <!DOCTYPE html><html><head><meta charset='utf-8'><title>UcloudFS — Authentication Successful</title></head>\
                <body style='margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#000000;color:#ffffff;font-family:-apple-system,BlinkMacSystemFont,Segoe UI,Inter,sans-serif;text-align:center;'>\
                <div style='padding:24px;'>\
                <h1 style='margin:0 0 12px 0;font-size:22px;font-weight:600;letter-spacing:-0.01em;color:#ffffff;'>Authentication Successful</h1>\
                <p style='margin:0 0 8px 0;font-size:14px;color:#a1a1aa;'>Your cloud storage account was successfully authenticated with UcloudFS.</p>\
                <p style='margin:0;font-size:13px;color:#71717a;'>You can now close this page.</p>\
                </div></body></html>";

            let _ = socket.write_all(success_resp.as_bytes()).await;
            let _ = socket.flush().await;

            return Ok(auth_code);
        }
    };

    match tokio::time::timeout(timeout_duration, accept_task).await {
        Ok(res) => res,
        Err(_) => Err(VfsError::RateLimitTimeout),
    }
}

/// Exchanges an authorization code for access and refresh tokens.
pub async fn exchange_code_for_tokens(
    client: &reqwest::Client,
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
) -> Result<OAuthTokenResponse, VfsError> {
    let mut params = vec![
        ("client_id", client_id),
        ("code", code),
        ("code_verifier", code_verifier),
        ("grant_type", "authorization_code"),
        ("redirect_uri", redirect_uri),
    ];
    if !client_secret.is_empty() {
        params.push(("client_secret", client_secret));
    }

    let response = client
        .post(token_url)
        .form(&params)
        .send()
        .await
        .map_err(|_| VfsError::NetworkOffline)?;

    let status = response.status();
    if !status.is_success() {
        let err_body = response.text().await.unwrap_or_else(|_| String::new());
        return Err(VfsError::PermissionDenied(format!(
            "OAuth token exchange failed with status {status}: {err_body}"
        )));
    }

    response
        .json::<OAuthTokenResponse>()
        .await
        .map_err(|e| VfsError::InternalFault(format!("Failed to parse token response: {}", e)))
}

/// Refreshes an expired access token using the stored refresh token.
pub async fn refresh_access_token(
    client: &reqwest::Client,
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<OAuthTokenResponse, VfsError> {
    let mut params = vec![
        ("client_id", client_id),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];
    if !client_secret.is_empty() {
        params.push(("client_secret", client_secret));
    }

    let response = client
        .post(token_url)
        .form(&params)
        .send()
        .await
        .map_err(|_| VfsError::NetworkOffline)?;

    let status = response.status();
    if !status.is_success() {
        let err_body = response.text().await.unwrap_or_else(|_| String::new());
        return Err(VfsError::PermissionDenied(format!(
            "OAuth token refresh failed with status {status}: {err_body}"
        )));
    }

    response
        .json::<OAuthTokenResponse>()
        .await
        .map_err(|e| VfsError::InternalFault(format!("Failed to parse refresh response: {}", e)))
}

use crate::security::vault::AccountCredentials;

/// Single-flight token coordinator preventing thundering herd refresh storms.
pub struct AccountTokenManager {
    pub account_id: String,
    pub client_id: String,
    pub client_secret: Zeroizing<String>,
    pub token_url: String,
    pub client: reqwest::Client,
    tokens: RwLock<TokenState>,
}

#[derive(Zeroize, ZeroizeOnDrop)]
struct TokenState {
    refresh_token: String,
    access_token: String,
    expires_at_unix: u64,
}

impl AccountTokenManager {
    #[must_use]
    pub fn new(
        account_id: String,
        client_id: String,
        client_secret: String,
        token_url: String,
        creds: AccountCredentials,
        client: reqwest::Client,
    ) -> Self {
        Self {
            account_id,
            client_id,
            client_secret: Zeroizing::new(client_secret),
            token_url,
            client,
            tokens: RwLock::new(TokenState {
                refresh_token: creds.refresh_token.clone(),
                access_token: creds.access_token.clone(),
                expires_at_unix: creds.expires_at_unix,
            }),
        }
    }

    /// Fetches a valid access token. If token is within 300 seconds of expiry or expired,
    /// performs a single-flight refresh while holding back other concurrent callers.
    pub async fn get_valid_access_token(&self) -> Result<String, VfsError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| VfsError::InternalFault("System clock before Unix Epoch".to_string()))?
            .as_secs();

        // 1. Fast path: check under read lock
        {
            let read_guard = self.tokens.read().await;
            if read_guard.expires_at_unix > (now + 300) {
                return Ok(read_guard.access_token.clone());
            }
        }

        // 2. Slow path: acquire exclusive write lock to prevent thundering herd
        let mut write_guard = self.tokens.write().await;

        let now_after_lock = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| VfsError::InternalFault("System clock before Unix Epoch".to_string()))?
            .as_secs();

        // Double-check: another task might have completed the refresh while we waited
        if write_guard.expires_at_unix > (now_after_lock + 300) {
            return Ok(write_guard.access_token.clone());
        }

        let resp = refresh_access_token(
            &self.client,
            &self.token_url,
            &self.client_id,
            &self.client_secret,
            &write_guard.refresh_token,
        )
        .await?;

        let refreshed_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| VfsError::InternalFault("System clock before Unix Epoch".to_string()))?
            .as_secs();

        write_guard.access_token.zeroize();
        write_guard.access_token = resp.access_token.clone();
        write_guard.expires_at_unix = refreshed_at + resp.expires_in;

        if let Some(new_refresh) = resp.refresh_token {
            write_guard.refresh_token.zeroize();
            write_guard.refresh_token = new_refresh;
        }

        Ok(resp.access_token)
    }
}

/// Loads `UCLOUD_GOOGLE_CLIENT_ID` and `UCLOUD_GOOGLE_CLIENT_SECRET` from process
/// environment variables, falling back to a local `.env` file in the working
/// directory or next to the executable.
pub fn load_google_oauth_from_env() -> Option<(String, String)> {
    let mut id = std::env::var("UCLOUD_GOOGLE_CLIENT_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut secret = std::env::var("UCLOUD_GOOGLE_CLIENT_SECRET")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if id.is_none() || secret.is_none() {
        let mut candidates = vec![std::path::PathBuf::from(".env")];
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            candidates.push(dir.join(".env"));
        }
        for path in candidates {
            if let Ok(contents) = std::fs::read_to_string(&path) {
                let (parsed_id, parsed_secret) = parse_google_oauth_dotenv(&contents);
                if id.is_none() {
                    id = parsed_id;
                }
                if secret.is_none() {
                    secret = parsed_secret;
                }
                if id.is_some() && secret.is_some() {
                    break;
                }
            }
        }
    }

    match (id, secret) {
        (Some(i), Some(s)) => Some((i, s)),
        _ => None,
    }
}

fn parse_google_oauth_dotenv(contents: &str) -> (Option<String>, Option<String>) {
    let mut id = None;
    let mut secret = None;
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim().trim_matches('"').trim_matches('\'').trim();
        if val.is_empty() {
            continue;
        }
        if key == "UCLOUD_GOOGLE_CLIENT_ID" {
            id = Some(val.to_string());
        } else if key == "UCLOUD_GOOGLE_CLIENT_SECRET" {
            secret = Some(val.to_string());
        }
    }
    (id, secret)
}

#[derive(Deserialize)]
struct SealedOAuthPayload {
    id: String,
    secret: String,
}

/// Argon2id + ChaCha20-Poly1305 encrypted built-in Google OAuth credentials.
/// Contains `[16B salt][12B nonce][ciphertext + 16B tag]` — zero plaintext secrets.
const SUPERUSER_GOOGLE_OAUTH_BLOB: &[u8] = &[
    188, 210, 160, 51, 16, 162, 146, 8, 25, 130, 206, 165, 4, 214, 101, 97, 104, 236, 123, 236,
    226, 115, 142, 94, 137, 8, 115, 187, 243, 227, 51, 89, 165, 234, 220, 26, 153, 89, 33, 116,
    149, 236, 80, 190, 0, 71, 34, 201, 131, 181, 172, 100, 72, 239, 81, 228, 189, 64, 119, 179,
    63, 82, 172, 94, 99, 23, 190, 155, 181, 83, 60, 114, 21, 213, 179, 86, 148, 72, 150, 39,
    174, 0, 49, 188, 136, 128, 220, 135, 100, 2, 72, 134, 107, 208, 201, 172, 147, 78, 152, 86,
    123, 152, 45, 193, 141, 212, 252, 61, 177, 72, 154, 224, 237, 114, 37, 186, 76, 24, 50, 67,
    199, 95, 118, 9, 88, 37, 138, 161, 130, 243, 152, 133, 232, 204, 202, 136, 43, 132, 28, 156,
    9, 139, 79, 249, 59, 57, 206, 26, 34, 114, 166, 239, 33, 39, 147, 26, 185, 93, 171, 204,
    212, 123, 6, 106, 90, 99, 100, 78, 86, 38, 142, 220,
];

/// Decrypts an Argon2id + ChaCha20-Poly1305 OAuth credential blob using `alias` and `password`.
pub fn decrypt_oauth_blob(blob: &[u8], alias: &str, password: &str) -> Result<(String, String), String> {
    let a = alias.trim();
    if a.is_empty() || password.is_empty() {
        return Err("Superuser alias and password are required.".to_string());
    }
    let mut combined = Zeroizing::new(format!("{a}:{password}"));
    let mut decrypted = Zeroizing::new(
        crate::security::vault::unseal_bytes(
            blob,
            &combined,
            crate::security::vault::KeyDerivationParams::default(),
        )
        .map_err(|_| "Invalid superuser alias or password.".to_string())?,
    );
    combined.zeroize();
    let parsed: SealedOAuthPayload = serde_json::from_slice(&decrypted)
        .map_err(|_| "Failed to parse decrypted OAuth payload.".to_string())?;
    decrypted.zeroize();
    Ok((parsed.id, parsed.secret))
}

/// Unlocks the built-in encrypted Google OAuth credentials for an authorized superuser.
pub fn unlock_superuser_google_oauth(alias: &str, password: &str) -> Result<(String, String), String> {
    decrypt_oauth_blob(SUPERUSER_GOOGLE_OAUTH_BLOB, alias, password)
}

#[cfg(test)]
mod dotenv_tests {
    use super::{decrypt_oauth_blob, parse_google_oauth_dotenv, unlock_superuser_google_oauth};
    use crate::security::vault::{seal_bytes, KeyDerivationParams};

    #[test]
    fn test_parse_google_oauth_dotenv() {
        let sample = "# comment\nUCLOUD_GOOGLE_CLIENT_ID=\"id-123\"\nUCLOUD_GOOGLE_CLIENT_SECRET='sec-456'\n";
        let (id, sec) = parse_google_oauth_dotenv(sample);
        assert_eq!(id.as_deref(), Some("id-123"));
        assert_eq!(sec.as_deref(), Some("sec-456"));
    }

    #[test]
    fn test_synthetic_oauth_blob_roundtrip_and_rejection() {
        let json = br#"{"id":"synthetic-id","secret":"synthetic-secret"}"#;
        let blob = seal_bytes(json, "test-alias:test-pass", KeyDerivationParams::default()).unwrap();
        let (id, sec) = decrypt_oauth_blob(&blob, "test-alias", "test-pass").unwrap();
        assert_eq!(id, "synthetic-id");
        assert_eq!(sec, "synthetic-secret");
        assert!(decrypt_oauth_blob(&blob, "test-alias", "wrong-pass").is_err());
        assert!(unlock_superuser_google_oauth("wrong-alias", "wrong-pass").is_err());
    }
}
