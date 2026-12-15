//! Native desktop Google Drive OAuth2 (PKCE + loopback callback).
//!
//! Credentials are stored per Colab account in `drive_oauth.json` with private
//! file permissions (`0o600` on Unix) and are kept strictly on the local
//! machine (never uploaded to Colab VMs).

use crate::accounts::oauth::{
    generate_pkce_verifier, pkce_challenge_s256, resolve_oauth_client_config,
    run_oauth_loopback_listener, OAuthClientConfig, OAuthTokenResponse,
};
use crate::accounts::store::{enforce_private_file_perms, write_private_file};
use crate::accounts::{
    oauth_auth_url, oauth_callback_timeout_secs, oauth_token_url, DEFAULT_OAUTH_AUTH_URL,
    DEFAULT_OAUTH_TOKEN_URL,
};
use crate::config::AppConfig;
use crate::state::{AppState, DriveConnectionState, LogLevel};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use uuid::Uuid;

/// Explicit Google Drive OAuth2 consent scope (kept separate from Colab auth scopes).
pub const DRIVE_OAUTH_SCOPE: &str = "https://www.googleapis.com/auth/drive";

/// Default Google Drive API v3 base URL (overridable via `DRIVE_API_BASE_URL` for tests).
pub const DEFAULT_DRIVE_API_BASE_URL: &str = "https://www.googleapis.com/drive/v3";

const DRIVE_OAUTH_TOKEN_TIMEOUT: Duration = Duration::from_secs(20);
const DRIVE_ABOUT_TIMEOUT: Duration = Duration::from_secs(15);
const TOKEN_EXPIRY_SKEW_SECS: i64 = 60;
const MAX_SAFE_ERROR_BODY_CHARS: usize = 300;

/// In-memory cached bearer token for a persisted Drive login.
#[derive(Clone)]
pub struct CachedDriveToken {
    pub access_token: String,
    pub login_id: String,
    pub expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for CachedDriveToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedDriveToken")
            .field("access_token", &"<redacted>")
            .field("login_id", &self.login_id)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// Persisted per-account Google Drive OAuth credentials (`drive_oauth.json`).
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct DriveOAuthCredentials {
    /// Random UUID generated per successful login. Stable across access-token refreshes;
    /// replaced on a new login. Never contains secrets.
    pub login_id: String,
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    /// `true` when obtained using the user's custom `drive_client_id` config;
    /// `false` when obtained using the resolved desktop Colab OAuth client.
    #[serde(default)]
    pub custom_client: bool,
    pub refresh_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
}

impl std::fmt::Debug for DriveOAuthCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriveOAuthCredentials")
            .field("login_id", &self.login_id)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &if self.client_secret.is_empty() {
                    "<none>"
                } else {
                    "<redacted>"
                },
            )
            .field("custom_client", &self.custom_client)
            .field("refresh_token", &"<redacted>")
            .field(
                "access_token",
                &self.access_token.as_ref().map(|_| "<redacted>"),
            )
            .field("token_uri", &self.token_uri)
            .field("scopes", &self.scopes)
            .field("expiry", &self.expiry)
            .field("account_email", &self.account_email)
            .finish()
    }
}

/// Resolved OAuth client for desktop Drive authorization.
#[derive(Clone)]
pub(crate) struct ResolvedDriveClient {
    pub config: OAuthClientConfig,
    pub is_custom: bool,
}

impl std::fmt::Debug for ResolvedDriveClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedDriveClient")
            .field("client_id", &self.config.client_id)
            .field(
                "client_secret",
                &if self.config.client_secret.is_empty() {
                    "<none>"
                } else {
                    "<redacted>"
                },
            )
            .field("auth_uri", &self.config.auth_uri)
            .field("token_uri", &self.config.token_uri)
            .field("is_custom", &self.is_custom)
            .finish()
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Debug, Deserialize)]
struct OAuthErrorPayload {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DriveAboutResponse {
    #[serde(default)]
    user: Option<DriveAboutUser>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveAboutUser {
    #[serde(default)]
    email_address: Option<String>,
}

pub(crate) fn drive_api_base_url() -> String {
    #[cfg(not(test))]
    return DEFAULT_DRIVE_API_BASE_URL.to_string();
    #[cfg(test)]
    std::env::var("DRIVE_API_BASE_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_DRIVE_API_BASE_URL.to_string())
}

/// Returns the user-configured custom Drive OAuth client, if `drive_client_id` is set.
/// An orphan `drive_client_secret` without `drive_client_id` is ignored.
pub(crate) fn custom_drive_client_from_config(cfg: &AppConfig) -> Option<OAuthClientConfig> {
    let clean = |v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let client_id = clean(&cfg.drive_client_id)?;
    let client_secret = clean(&cfg.drive_client_secret).unwrap_or_default();
    Some(OAuthClientConfig {
        client_id,
        client_secret,
        auth_uri: oauth_auth_url(DEFAULT_OAUTH_AUTH_URL),
        token_uri: oauth_token_url(DEFAULT_OAUTH_TOKEN_URL),
    })
}

/// Resolves the Drive OAuth client: uses optional custom `drive_client_id`/`drive_client_secret`
/// from `AppConfig`, otherwise falls back to the existing desktop Colab OAuth client.
pub(crate) async fn resolve_drive_oauth_client(
    state: &Arc<AppState>,
) -> Result<ResolvedDriveClient, String> {
    let custom = {
        let cfg = state.config.read().await;
        custom_drive_client_from_config(&cfg)
    };
    if let Some(config) = custom {
        return Ok(ResolvedDriveClient {
            config,
            is_custom: true,
        });
    }

    let store_root = {
        let guard = state.accounts.read().await;
        guard.root_dir().map(|p| p.to_path_buf())
    };
    let config = resolve_oauth_client_config(store_root.as_deref()).await?;
    Ok(ResolvedDriveClient {
        config,
        is_custom: false,
    })
}

/// Reads and validates persisted Drive OAuth credentials from `path`.
pub(crate) fn read_drive_credentials(path: &Path) -> Result<DriveOAuthCredentials, String> {
    let _ = enforce_private_file_perms(path);
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read Google Drive credentials: {e}"))?;
    let creds = serde_json::from_str::<DriveOAuthCredentials>(&raw)
        .map_err(|e| format!("Failed to parse Google Drive credentials: {e}"))?;
    if creds.login_id.trim().is_empty() {
        return Err("Saved Google Drive credentials are missing login_id.".to_string());
    }
    if creds.client_id.trim().is_empty() {
        return Err("Saved Google Drive credentials are missing client_id.".to_string());
    }
    if creds.refresh_token.trim().is_empty() {
        return Err("Saved Google Drive credentials are missing refresh_token.".to_string());
    }
    Ok(creds)
}

/// Persists Drive OAuth credentials atomically with private file permissions (`0o600`).
pub(crate) fn write_drive_credentials(
    path: &Path,
    creds: &DriveOAuthCredentials,
) -> Result<(), String> {
    let json = serde_json::to_string_pretty(creds)
        .map_err(|e| format!("Failed to serialize Google Drive credentials: {e}"))?;
    write_private_file(path, json.as_bytes())
}

/// Returns `(is_connected, client_reauth_needed)` for the active Drive credentials file.
pub(crate) fn persistent_drive_login_status(
    path: &Path,
    configured_custom_client_id: Option<&str>,
) -> (bool, bool) {
    if !path.is_file() {
        return (false, false);
    }
    let Ok(creds) = read_drive_credentials(path) else {
        return (false, false);
    };
    let configured = configured_custom_client_id
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let reauth = match configured {
        Some(cid) => creds.client_id != cid,
        None => creds.custom_client,
    };
    (true, reauth)
}

fn scrub_secrets(text: &str, client_secret: &str, extra_secrets: &[&str]) -> String {
    let mut out = text.to_string();
    if client_secret.len() >= 4 {
        out = out.replace(client_secret, "<REDACTED_CLIENT_SECRET>");
    }
    for secret in extra_secrets {
        if secret.len() >= 4 {
            out = out.replace(secret, "<REDACTED_SECRET>");
        }
    }
    out
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut s: String = trimmed.chars().take(max_chars).collect();
        s.push_str("...");
        s
    }
}

fn format_safe_oauth_http_error(
    status: reqwest::StatusCode,
    body: &str,
    client_secret: &str,
    extra_secrets: &[&str],
) -> String {
    let scrubbed_body = scrub_secrets(body, client_secret, extra_secrets);
    if let Ok(parsed) = serde_json::from_str::<OAuthErrorPayload>(&scrubbed_body) {
        if let Some(err) = parsed
            .error
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            let err_lower = err.to_ascii_lowercase();
            if matches!(err_lower.as_str(), "invalid_grant" | "invalid_token") {
                return format!(
                    "Google Drive authorization has expired or been revoked ({err}). Please reconnect Google Drive."
                );
            }
            if let Some(desc) = parsed
                .error_description
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                return format!(
                    "Google Drive OAuth error ({status}): {err} — {}",
                    truncate_chars(&desc, MAX_SAFE_ERROR_BODY_CHARS)
                );
            }
            return format!("Google Drive OAuth error ({status}): {err}");
        }
    }
    format!(
        "Google Drive OAuth request failed with HTTP {status}: {}",
        truncate_chars(&scrubbed_body, MAX_SAFE_ERROR_BODY_CHARS)
    )
}

fn open_browser_url(raw_url: &str) -> Result<(), String> {
    let trimmed = raw_url.trim();
    let parsed =
        reqwest::Url::parse(trimmed).map_err(|e| format!("Invalid Google Drive OAuth URL: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "Unsupported OAuth URL scheme `{other}`; only http and https are allowed."
            ));
        }
    }
    let valid_url = parsed.to_string();

    #[cfg(target_os = "linux")]
    {
        let mut open = std::process::Command::new("xdg-open");
        crate::process::scrub_appimage_env_std(&mut open);
        open.arg(&valid_url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to open browser via xdg-open: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&valid_url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to open browser via open: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &valid_url])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to open browser via start: {e}"))?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    Err("Unsupported operating system for opening Google Drive authorization URL.".to_string())
}

async fn exchange_drive_authorization_code(
    http: &reqwest::Client,
    client: &OAuthClientConfig,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
) -> Result<OAuthTokenResponse, String> {
    let token_endpoint = oauth_token_url(&client.token_uri);
    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", client.client_id.as_str()),
        ("code", code),
        ("code_verifier", code_verifier),
        ("redirect_uri", redirect_uri),
        ("grant_type", "authorization_code"),
    ];
    if !client.client_secret.is_empty() {
        form.push(("client_secret", client.client_secret.as_str()));
    }

    let resp = http
        .post(&token_endpoint)
        .timeout(DRIVE_OAUTH_TOKEN_TIMEOUT)
        .form(&form)
        .send()
        .await
        .map_err(|e| {
            let msg = format!("Failed to reach Google Drive OAuth token endpoint: {e}");
            scrub_secrets(&msg, &client.client_secret, &[code, code_verifier])
        })?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format_safe_oauth_http_error(
            status,
            &body,
            &client.client_secret,
            &[code, code_verifier],
        ));
    }
    serde_json::from_str::<OAuthTokenResponse>(&body)
        .map_err(|e| format!("Invalid Google Drive OAuth token response: {e}"))
}

async fn refresh_drive_access_token(
    http: &reqwest::Client,
    creds: &DriveOAuthCredentials,
) -> Result<OAuthTokenResponse, String> {
    let default_uri = creds
        .token_uri
        .as_deref()
        .unwrap_or(DEFAULT_OAUTH_TOKEN_URL);
    let token_endpoint = oauth_token_url(default_uri);
    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", creds.client_id.as_str()),
        ("refresh_token", creds.refresh_token.as_str()),
        ("grant_type", "refresh_token"),
    ];
    if !creds.client_secret.is_empty() {
        form.push(("client_secret", creds.client_secret.as_str()));
    }

    let resp = http
        .post(&token_endpoint)
        .timeout(DRIVE_OAUTH_TOKEN_TIMEOUT)
        .form(&form)
        .send()
        .await
        .map_err(|e| {
            let msg = format!("Failed to reach Google Drive OAuth token refresh endpoint: {e}");
            scrub_secrets(&msg, &creds.client_secret, &[&creds.refresh_token])
        })?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format_safe_oauth_http_error(
            status,
            &body,
            &creds.client_secret,
            &[&creds.refresh_token],
        ));
    }
    serde_json::from_str::<OAuthTokenResponse>(&body)
        .map_err(|e| format!("Invalid Google Drive OAuth refresh response: {e}"))
}

async fn fetch_drive_account_email(
    http: &reqwest::Client,
    access_token: &str,
) -> Result<String, String> {
    let url = format!("{}/about?fields=user(emailAddress)", drive_api_base_url());
    let resp = http
        .get(&url)
        .timeout(DRIVE_ABOUT_TIMEOUT)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|_| "Drive account verification network error")?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.json::<serde_json::Value>().await.unwrap_or_default();
        let disabled = body
            .pointer("/error/errors/0/reason")
            .and_then(|v| v.as_str())
            == Some("accessNotConfigured")
            || body
                .pointer("/error/details")
                .and_then(|v| v.as_array())
                .is_some_and(|details| details.iter().any(|d| d["reason"] == "SERVICE_DISABLED"));
        return Err(match status.as_u16() {
            403 if disabled => "Drive API disabled (403)".into(),
            403 => "Drive account permission denied (403)".into(),
            401 => "Drive account authorization expired (401)".into(),
            _ => format!(
                "Could not verify the Google Drive account (HTTP {}).",
                status.as_u16()
            ),
        });
    }
    resp.json::<DriveAboutResponse>()
        .await
        .ok()
        .and_then(|a| a.user)
        .and_then(|u| u.email_address)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Could not verify the Google Drive account.".into())
}

pub(crate) async fn run_drive_oauth_setup_with_opener<F>(
    state: &Arc<AppState>,
    timeout: Duration,
    open_browser: F,
) -> Result<DriveConnectionState, String>
where
    F: FnOnce(&str) -> Result<(), String>,
{
    let _setup = state
        .desktop_drive_setup
        .try_lock()
        .map_err(|_| "Drive login already pending")?;
    let mut cancel = state.desktop_drive_cancel.subscribe();
    let creds_path = state.active_drive_credentials_path().await;
    let resolved = resolve_drive_oauth_client(state).await?;
    let active_email = state.active_account_email().await;

    state
        .push_log(
            None,
            LogLevel::Info,
            if resolved.is_custom {
                "Starting native Google Drive OAuth authorization with your configured OAuth client (browser will open once)..."
            } else {
                "Starting native Google Drive OAuth authorization (browser will open once)..."
            },
        )
        .await;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Failed to bind local Google Drive OAuth callback listener: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to read Google Drive OAuth callback port: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}");

    let expected_state = Uuid::new_v4().to_string();
    let code_verifier = generate_pkce_verifier();
    let code_challenge = pkce_challenge_s256(&code_verifier);

    let mut auth_base = oauth_auth_url(&resolved.config.auth_uri);
    if auth_base == DEFAULT_OAUTH_AUTH_URL {
        auth_base = "https://accounts.google.com/o/oauth2/v2/auth".into();
    }
    let mut query_params: Vec<(&str, &str)> = vec![
        ("client_id", resolved.config.client_id.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("response_type", "code"),
        ("scope", DRIVE_OAUTH_SCOPE),
        ("state", expected_state.as_str()),
        ("code_challenge", code_challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("access_type", "offline"),
        ("prompt", "consent select_account"),
    ];
    if let Some(ref email) = active_email {
        query_params.push(("login_hint", email.as_str()));
    }
    let auth_url = reqwest::Url::parse_with_params(&auth_base, &query_params)
        .map_err(|e| format!("Failed to construct Google Drive OAuth URL: {e}"))?
        .to_string();

    let (tx, rx) = oneshot::channel();
    let _listener_guard = AbortOnDrop(tokio::spawn(run_oauth_loopback_listener(listener, tx)));

    open_browser(&auth_url)?;

    let callback = tokio::select! {
        biased;
        _ = cancel.changed() => return Err("Desktop Drive OAuth cancelled".into()),
        response = tokio::time::timeout(timeout, rx) => response,
    }
    .map_err(|_| {
        format!(
            "Timed out after {}s waiting for Google Drive browser authorization.",
            timeout.as_secs()
        )
    })?
    .map_err(|_| {
        "Google Drive OAuth callback listener closed before receiving authorization code."
            .to_string()
    })?;

    drop(cancel);
    let (auth_code, returned_state) = callback.map_err(|err| {
        if err.starts_with("OAuth authorization denied") {
            let code = match err
                .split_whitespace()
                .nth(3)
                .unwrap_or("")
                .trim_end_matches(':')
            {
                "invalid_scope" => "invalid_scope",
                "unauthorized_client" => "unauthorized_client",
                "redirect_uri_mismatch" => "redirect_uri_mismatch",
                "admin_policy_enforced" => "admin_policy_enforced",
                _ => "access_denied",
            };
            format!("Drive consent denied ({code})")
        } else {
            "Drive callback invalid".to_owned()
        }
    })?;
    match returned_state {
        Some(st) if st == expected_state => {}
        Some(_) => {
            return Err("OAuth state mismatch — rejecting callback for security.".to_string());
        }
        None => {
            return Err(
                "Google Drive OAuth loopback callback did not include expected `state` parameter."
                    .to_string(),
            );
        }
    }

    let token_resp = exchange_drive_authorization_code(
        &state.http_client,
        &resolved.config,
        &auth_code,
        &code_verifier,
        &redirect_uri,
    )
    .await?;

    let access_token = token_resp.access_token.trim().to_string();
    if access_token.is_empty() {
        return Err(
            "Google Drive OAuth token response did not include an access_token.".to_string(),
        );
    }

    let refresh_token = token_resp
        .refresh_token
        .clone()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "Google Drive authorization did not return a refresh token. Revoke prior app consent or retry."
                .to_string()
        })?;

    let scopes: Vec<String> = token_resp
        .scope
        .as_deref()
        .map(|s| s.split_whitespace().map(str::to_string).collect())
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| vec![DRIVE_OAUTH_SCOPE.to_string()]);
    if !scopes.iter().any(|s| s == DRIVE_OAUTH_SCOPE) {
        return Err(
            "Google Drive access was not granted. Please approve the Google Drive permission and retry."
                .to_string(),
        );
    }

    let verified_email = Some(fetch_drive_account_email(&state.http_client, &access_token).await?);
    if let (Some(expected), Some(actual)) = (active_email.as_deref(), verified_email.as_deref()) {
        if !expected.eq_ignore_ascii_case(actual) {
            return Err(format!(
                "Google Drive was authorized for {actual}, which does not match the active Colab account ({expected}). Please sign in with {expected} and retry."
            ));
        }
    }

    let expires_at = Utc::now() + ChronoDuration::seconds(token_resp.expires_in.unwrap_or(3600));
    let login_id = Uuid::new_v4().to_string();
    let creds = DriveOAuthCredentials {
        login_id: login_id.clone(),
        client_id: resolved.config.client_id.clone(),
        client_secret: resolved.config.client_secret.clone(),
        custom_client: resolved.is_custom,
        refresh_token,
        access_token: Some(access_token.clone()),
        token_uri: Some(oauth_token_url(&resolved.config.token_uri)),
        scopes: Some(scopes),
        expiry: Some(expires_at.to_rfc3339()),
        account_email: verified_email,
    };

    let _guard = state.drive_token_refresh_lock.lock().await;
    if state.active_drive_credentials_path().await != creds_path {
        return Err("Active account changed during Drive authorization. Connect again.".into());
    }
    write_drive_credentials(&creds_path, &creds)?;

    {
        let mut cache = state.drive_token_cache.lock().await;
        cache.insert(
            creds_path,
            CachedDriveToken {
                access_token,
                login_id,
                expires_at,
            },
        );
    }

    state
        .push_log(
            None,
            LogLevel::Info,
            "Local Google Drive OAuth authorization saved for desktop cache management (kept on this machine only; never uploaded to Colab VMs).",
        )
        .await;

    state.focus_main_window().await;
    Ok(state.refresh_desktop_drive_login().await)
}

/// Interactive desktop Google Drive OAuth setup (PKCE + loopback callback, per-account storage).
pub async fn setup_persistent_drive(state: &Arc<AppState>) -> Result<DriveConnectionState, String> {
    let timeout = Duration::from_secs(oauth_callback_timeout_secs());
    run_drive_oauth_setup_with_opener(state, timeout, open_browser_url).await
}

/// Removes the saved desktop Google Drive OAuth credentials for the active account.
pub async fn clear_persistent_drive(state: &Arc<AppState>) -> Result<DriveConnectionState, String> {
    let creds_path = state.active_drive_credentials_path().await;
    let _guard = state.drive_token_refresh_lock.lock().await;
    if creds_path.is_file() {
        std::fs::remove_file(&creds_path)
            .map_err(|e| format!("Failed to remove persistent Drive credentials: {e}"))?;
    }
    state.drive_token_cache.lock().await.remove(&creds_path);
    Ok(state.refresh_desktop_drive_login().await)
}

/// Returns a valid Google Drive bearer access token and the stable login ID (random UUID
/// persisted per successful login, never containing secrets) for the active account.
/// Returns `Ok(None)` when Drive is disconnected.
pub async fn access_token(state: &Arc<AppState>) -> Result<Option<(String, String)>, String> {
    let creds_path = state.active_drive_credentials_path().await;
    if !creds_path.is_file() {
        state.drive_token_cache.lock().await.remove(&creds_path);
        return Ok(None);
    }

    let creds = read_drive_credentials(&creds_path)?;
    let now = Utc::now();

    {
        let cache = state.drive_token_cache.lock().await;
        if let Some(entry) = cache.get(&creds_path) {
            if entry.login_id == creds.login_id
                && entry.expires_at > now + ChronoDuration::seconds(TOKEN_EXPIRY_SKEW_SECS)
            {
                return Ok(Some((entry.access_token.clone(), entry.login_id.clone())));
            }
        }
    }

    if let (Some(tok), Some(exp_str)) = (&creds.access_token, &creds.expiry) {
        let trimmed = tok.trim();
        if !trimmed.is_empty() {
            if let Ok(exp) = DateTime::parse_from_rfc3339(exp_str) {
                let exp_utc = exp.with_timezone(&Utc);
                if exp_utc > now + ChronoDuration::seconds(TOKEN_EXPIRY_SKEW_SECS) {
                    let mut cache = state.drive_token_cache.lock().await;
                    cache.insert(
                        creds_path,
                        CachedDriveToken {
                            access_token: trimmed.to_string(),
                            login_id: creds.login_id.clone(),
                            expires_at: exp_utc,
                        },
                    );
                    return Ok(Some((trimmed.to_string(), creds.login_id)));
                }
            }
        }
    }

    let _refresh_guard = state.drive_token_refresh_lock.lock().await;

    if !creds_path.is_file() {
        state.drive_token_cache.lock().await.remove(&creds_path);
        return Ok(None);
    }
    let mut latest_creds = read_drive_credentials(&creds_path)?;
    let now = Utc::now();

    {
        let cache = state.drive_token_cache.lock().await;
        if let Some(entry) = cache.get(&creds_path) {
            if entry.login_id == latest_creds.login_id
                && entry.expires_at > now + ChronoDuration::seconds(TOKEN_EXPIRY_SKEW_SECS)
            {
                return Ok(Some((entry.access_token.clone(), entry.login_id.clone())));
            }
        }
    }

    let refreshed = refresh_drive_access_token(&state.http_client, &latest_creds).await?;
    let new_access_token = refreshed.access_token.trim().to_string();
    if new_access_token.is_empty() {
        return Err(
            "Google Drive OAuth refresh response did not include an access_token.".to_string(),
        );
    }
    let expires_at = Utc::now() + ChronoDuration::seconds(refreshed.expires_in.unwrap_or(3600));
    let login_id = latest_creds.login_id.clone();

    latest_creds.access_token = Some(new_access_token.clone());
    latest_creds.expiry = Some(expires_at.to_rfc3339());
    if let Some(new_rt) = refreshed
        .refresh_token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        latest_creds.refresh_token = new_rt;
    }

    // Only write back if the same login is still on disk (do not resurrect a cleared login).
    if let Ok(current) = read_drive_credentials(&creds_path) {
        if current.login_id == login_id {
            let _ = write_drive_credentials(&creds_path, &latest_creds);
        }
    }

    {
        let mut cache = state.drive_token_cache.lock().await;
        cache.insert(
            creds_path,
            CachedDriveToken {
                access_token: new_access_token.clone(),
                login_id: login_id.clone(),
                expires_at,
            },
        );
    }

    Ok(Some((new_access_token, login_id)))
}
