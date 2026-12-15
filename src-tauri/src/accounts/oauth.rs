use super::cli_import::find_installed_colab_cli_oauth_config;
use super::store::{AccountRecord, AuthorizedUserCredentials, CachedAccessToken};
use super::usage::refresh_account_usage;
use super::{
    default_authorized_user_type, oauth_auth_url, oauth_callback_timeout_secs, oauth_token_url,
    oauth_userinfo_url, OAuthCallbackResult, PendingOAuthSession, COLAB_OAUTH_SCOPES,
    DEFAULT_OAUTH_AUTH_URL, DEFAULT_OAUTH_TOKEN_URL,
};
use crate::config::AppConfig;
use crate::state::{AppState, ColabAccountSummary, LogLevel, OAuthPendingInfo};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{Duration as ChronoDuration, Utc};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use uuid::Uuid;

/// Per-request timeout for Google OAuth token endpoint calls (code exchange and refresh).
const OAUTH_TOKEN_TIMEOUT: Duration = Duration::from_secs(20);
/// Per-request timeout for the Google userinfo lookup.
const OAUTH_USERINFO_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct OAuthClientConfig {
    pub client_id: String,
    pub client_secret: String,
    pub auth_uri: String,
    pub token_uri: String,
}


#[derive(Debug, Deserialize)]
struct InstalledOAuthWrapper {
    installed: Option<RawOAuthClientJson>,
    web: Option<RawOAuthClientJson>,
    client_id: Option<String>,
    client_secret: Option<String>,
    auth_uri: Option<String>,
    token_uri: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawOAuthClientJson {
    client_id: String,
    #[serde(default)]
    client_secret: String,
    #[serde(default)]
    auth_uri: Option<String>,
    #[serde(default)]
    token_uri: Option<String>,
}

pub(crate) fn parse_oauth_client_config_str(raw: &str) -> Result<OAuthClientConfig, String> {
    let parsed: InstalledOAuthWrapper = serde_json::from_str(raw)
        .map_err(|e| format!("Invalid OAuth client config JSON: {e}"))?;
    let raw_client = parsed
        .installed
        .or(parsed.web)
        .or_else(|| {
            parsed.client_id.map(|cid| RawOAuthClientJson {
                client_id: cid,
                client_secret: parsed.client_secret.unwrap_or_default(),
                auth_uri: parsed.auth_uri,
                token_uri: parsed.token_uri,
            })
        })
        .ok_or_else(|| "OAuth client config JSON missing `installed` or `client_id`".to_string())?;

    if raw_client.client_id.trim().is_empty() {
        return Err("OAuth client config `client_id` is empty".to_string());
    }

    Ok(OAuthClientConfig {
        client_id: raw_client.client_id.trim().to_string(),
        client_secret: raw_client.client_secret.trim().to_string(),
        auth_uri: raw_client
            .auth_uri
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_OAUTH_AUTH_URL.to_string()),
        token_uri: raw_client
            .token_uri
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_OAUTH_TOKEN_URL.to_string()),
    })
}

pub(crate) fn load_oauth_client_config_file(path: &Path) -> Option<OAuthClientConfig> {
    let raw = std::fs::read_to_string(path).ok()?;
    parse_oauth_client_config_str(&raw).ok()
}


pub async fn resolve_oauth_client_config(
    store_root: Option<&Path>,
) -> Result<OAuthClientConfig, String> {
    if let Ok(cid) = std::env::var("COLAB_OAUTH_CLIENT_ID") {
        let trimmed = cid.trim();
        if !trimmed.is_empty() {
            let secret = std::env::var("COLAB_OAUTH_CLIENT_SECRET")
                .unwrap_or_default()
                .trim()
                .to_string();
            return Ok(OAuthClientConfig {
                client_id: trimmed.to_string(),
                client_secret: secret,
                auth_uri: oauth_auth_url(DEFAULT_OAUTH_AUTH_URL),
                token_uri: oauth_token_url(DEFAULT_OAUTH_TOKEN_URL),
            });
        }
    }

    if let Ok(cfg_path) = std::env::var("COLAB_OAUTH_CLIENT_CONFIG") {
        let trimmed = cfg_path.trim();
        if !trimmed.is_empty() {
            let raw = std::fs::read_to_string(trimmed).map_err(|e| {
                format!("Failed to read COLAB_OAUTH_CLIENT_CONFIG at {trimmed}: {e}")
            })?;
            return parse_oauth_client_config_str(&raw);
        }
    }

    if let Some(root) = store_root {
        if let Some(cfg) = load_oauth_client_config_file(&root.join("oauth_config.json")) {
            return Ok(cfg);
        }
    }

    if let Some(cfg) =
        load_oauth_client_config_file(&AppConfig::app_config_dir().join("oauth_config.json"))
    {
        return Ok(cfg);
    }

    if let Some(home) = dirs::home_dir() {
        if let Some(cfg) = load_oauth_client_config_file(&home.join(".colab-cli-oauth-config.json"))
        {
            return Ok(cfg);
        }
    }

    if let Some(cfg) = find_installed_colab_cli_oauth_config().await {
        return Ok(cfg);
    }

    Err("OAuth client configuration not found. Install google-colab-cli, set COLAB_OAUTH_CLIENT_ID/COLAB_OAUTH_CLIENT_CONFIG, or place oauth_config.json in the colab-dashboard config directory.".to_string())
}

pub fn generate_pkce_verifier() -> String {
    let mut bytes = [0u8; 32];
    bytes[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    bytes[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn pkce_challenge_s256(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

pub fn parse_oauth_callback_input(raw: &str) -> Result<(String, Option<String>), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("OAuth authorization code or redirect URL is empty.".to_string());
    }

    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let parsed = reqwest::Url::parse(trimmed)
            .map_err(|e| format!("Invalid OAuth redirect URL: {e}"))?;
        let mut code = None;
        let mut state = None;
        let mut err = None;
        let mut err_desc = None;
        for (k, v) in parsed.query_pairs() {
            match k.as_ref() {
                "code" => code = Some(v.into_owned()),
                "state" => state = Some(v.into_owned()),
                "error" => err = Some(v.into_owned()),
                "error_description" => err_desc = Some(v.into_owned()),
                _ => {}
            }
        }
        if let Some(e) = err {
            let detail = err_desc.map(|desc|format!("{e}: {desc}")).unwrap_or(e);
            return Err(format!("OAuth authorization denied: {detail}"));
        }
        let auth_code = code
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            .ok_or_else(|| "OAuth redirect URL did not contain a `code` parameter.".to_string())?;
        return Ok((auth_code, state));
    }

    if trimmed.contains("code=") || trimmed.contains("error=") {
        let query = trimmed.trim_start_matches('?');
        let dummy = format!("http://localhost/?{query}");
        return parse_oauth_callback_input(&dummy);
    }

    Ok((trimmed.to_string(), None))
}

fn parse_http_request_target(req_text: &str) -> Option<String> {
    let first_line = req_text.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let method = parts.next()?;
    if !method.eq_ignore_ascii_case("GET") {
        return None;
    }
    let target = parts.next()?;
    Some(target.to_string())
}

pub(crate) async fn run_oauth_loopback_listener(
    listener: TcpListener,
    tx: oneshot::Sender<OAuthCallbackResult>,
) {
    let mut tx_opt = Some(tx);
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            break;
        };
        let mut buf = vec![0u8; 8192];
        let n = match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => n,
            _ => continue,
        };
        let req_text = String::from_utf8_lossy(&buf[..n]);
        let Some(target) = parse_http_request_target(&req_text) else {
            let _ = stream
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                .await;
            continue;
        };

        if target.starts_with("/favicon.ico") {
            let _ = stream
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
            continue;
        }

        let full_url = format!("http://127.0.0.1{target}");
        let parsed = parse_oauth_callback_input(&full_url);
        let (status_line, body) = match &parsed {
            Ok(_) => (
                "HTTP/1.1 200 OK",
                "<!doctype html><html><body style=\"font-family:system-ui,sans-serif;background:#0b0e14;color:#f1f5f9;padding:2.5rem;text-align:center\"><h2>Response received</h2><p style=\"color:#94a3b8\">Check Colab Dashboard for the final sign-in result.</p><script>setTimeout(function(){try{window.close();}catch(e){}},600);</script></body></html>",
            ),
            Err(_) => (
                "HTTP/1.1 400 Bad Request",
                "<!doctype html><html><body style=\"font-family:system-ui,sans-serif;background:#0b0e14;color:#f1f5f9;padding:2.5rem;text-align:center\"><h2>Authorization failed</h2><p style=\"color:#94a3b8\">Return to Colab Dashboard to see the sign-in error.</p></body></html>",
            ),
        };
        let resp = format!(
            "{status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes()).await;
        let _ = stream.shutdown().await;

        if let Some(sender) = tx_opt.take() {
            let _ = sender.send(parsed);
        }
        break;
    }
}

pub async fn start_add_account(state: &Arc<AppState>) -> Result<OAuthPendingInfo, String> {
    let store_root = {
        let guard = state.accounts.read().await;
        guard.root_dir().map(|p| p.to_path_buf())
    };
    let client = resolve_oauth_client_config(store_root.as_deref()).await?;

    // Cancel any existing pending flow cleanly
    {
        let mut guard = state.pending_oauth.lock().await;
        if let Some(old) = guard.take() {
            old.task.abort();
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Failed to bind local OAuth callback listener: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to read OAuth callback port: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}");

    let oauth_state = Uuid::new_v4().to_string();
    let code_verifier = generate_pkce_verifier();
    let code_challenge = pkce_challenge_s256(&code_verifier);
    let scope = COLAB_OAUTH_SCOPES.join(" ");

    let auth_base = oauth_auth_url(&client.auth_uri);
    let url = reqwest::Url::parse_with_params(
        &auth_base,
        &[
            ("client_id", client.client_id.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
            ("response_type", "code"),
            ("scope", scope.as_str()),
            ("state", oauth_state.as_str()),
            ("code_challenge", code_challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("access_type", "offline"),
            ("prompt", "consent select_account"),
        ],
    )
    .map_err(|e| format!("Failed to construct OAuth URL: {e}"))?;
    let auth_url = url.to_string();

    let (tx, rx) = oneshot::channel();
    let task = tokio::spawn(run_oauth_loopback_listener(listener, tx));

    {
        let mut guard = state.pending_oauth.lock().await;
        *guard = Some(PendingOAuthSession {
            state: oauth_state.clone(),
            code_verifier,
            redirect_uri: redirect_uri.clone(),
            client,
            rx: Some(rx),
            manual_tx: None,
            task,
        });
    }

    Ok(OAuthPendingInfo {
        auth_url,
        state: oauth_state,
        redirect_uri,
    })
}

#[derive(Debug, Deserialize)]
pub(crate) struct OAuthTokenResponse {
    pub(crate) access_token: String,
    #[serde(default)]
    pub(crate) refresh_token: Option<String>,
    #[serde(default)]
    pub(crate) expires_in: Option<i64>,
    #[serde(default)]
    pub(crate) scope: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OAuthErrorResponse {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UserInfoResponse {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

fn format_oauth_http_error(status: reqwest::StatusCode, body: &str) -> String {
    if let Ok(parsed) = serde_json::from_str::<OAuthErrorResponse>(body) {
        if let Some(err) = parsed.error {
            if let Some(desc) = parsed.error_description {
                return format!("OAuth error ({status}): {err} — {desc}");
            }
            return format!("OAuth error ({status}): {err}");
        }
    }
    format!("OAuth request failed with HTTP {status}: {}", body.trim())
}

async fn exchange_authorization_code(
    http: &reqwest::Client,
    client: &OAuthClientConfig,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
) -> Result<OAuthTokenResponse, String> {
    let token_endpoint = oauth_token_url(&client.token_uri);
    let resp = http
        .post(&token_endpoint)
        .timeout(OAUTH_TOKEN_TIMEOUT)
        .form(&[
            ("client_id", client.client_id.as_str()),
            ("client_secret", client.client_secret.as_str()),
            ("code", code),
            ("code_verifier", code_verifier),
            ("redirect_uri", redirect_uri),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await
        .map_err(|e| format!("Failed to reach OAuth token endpoint: {e}"))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format_oauth_http_error(status, &body));
    }
    serde_json::from_str::<OAuthTokenResponse>(&body)
        .map_err(|e| format!("Invalid OAuth token response: {e}"))
}

pub(crate) async fn refresh_oauth_access_token(
    http: &reqwest::Client,
    creds: &AuthorizedUserCredentials,
) -> Result<OAuthTokenResponse, String> {
    let default_uri = creds
        .token_uri
        .as_deref()
        .unwrap_or(DEFAULT_OAUTH_TOKEN_URL);
    let token_endpoint = oauth_token_url(default_uri);
    let resp = http
        .post(&token_endpoint)
        .timeout(OAUTH_TOKEN_TIMEOUT)
        .form(&[
            ("client_id", creds.client_id.as_str()),
            ("client_secret", creds.client_secret.as_str()),
            ("refresh_token", creds.refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ])
        .send()
        .await
        .map_err(|e| format!("Failed to reach OAuth token refresh endpoint: {e}"))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format_oauth_http_error(status, &body));
    }
    serde_json::from_str::<OAuthTokenResponse>(&body)
        .map_err(|e| format!("Invalid OAuth refresh response: {e}"))
}

pub(crate) async fn fetch_userinfo(
    http: &reqwest::Client,
    access_token: &str,
) -> Result<(String, Option<String>), String> {
    let url = oauth_userinfo_url();
    let resp = http
        .get(&url)
        .timeout(OAUTH_USERINFO_TIMEOUT)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| format!("Failed to fetch Google userinfo: {e}"))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format_oauth_http_error(status, &body));
    }
    let info = serde_json::from_str::<UserInfoResponse>(&body)
        .map_err(|e| format!("Invalid Google userinfo JSON: {e}"))?;
    let email = info
        .email
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Google userinfo response missing email address".to_string())?;
    let name = info
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    Ok((email, name))
}

pub(crate) fn generate_account_id(email: &str) -> String {
    let digest = Sha256::digest(email.trim().to_ascii_lowercase().as_bytes());
    let hex_part: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("acct_{hex_part}")
}

async fn finish_oauth_add_account(
    state: &Arc<AppState>,
    client: &OAuthClientConfig,
    code_verifier: &str,
    redirect_uri: &str,
    auth_code: &str,
) -> Result<ColabAccountSummary, String> {
    let token_resp = exchange_authorization_code(
        &state.http_client,
        client,
        auth_code,
        code_verifier,
        redirect_uri,
    )
    .await?;

    let refresh_token = token_resp
        .refresh_token
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            "OAuth token response did not include a refresh_token. Revoke prior app consent or retry with prompt=consent.".to_string()
        })?;

    let (email, name) = fetch_userinfo(&state.http_client, &token_resp.access_token).await?;

    let account_id = {
        let guard = state.accounts.read().await;
        guard
            .accounts
            .iter()
            .find(|a| a.email.eq_ignore_ascii_case(&email))
            .map(|a| a.id.clone())
            .unwrap_or_else(|| generate_account_id(&email))
    };

    let expires_at = Utc::now() + ChronoDuration::seconds(token_resp.expires_in.unwrap_or(3600));
    let scopes: Vec<String> = token_resp
        .scope
        .as_deref()
        .map(|s| s.split_whitespace().map(str::to_string).collect())
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| COLAB_OAUTH_SCOPES.iter().map(|s| (*s).to_string()).collect());

    let creds = AuthorizedUserCredentials {
        cred_type: default_authorized_user_type(),
        client_id: client.client_id.clone(),
        client_secret: client.client_secret.clone(),
        refresh_token,
        token: Some(token_resp.access_token.clone()),
        token_uri: Some(oauth_token_url(&client.token_uri)),
        scopes: Some(scopes),
        expiry: Some(expires_at.to_rfc3339()),
        account: Some(email.clone()),
        universe_domain: Some("googleapis.com".to_string()),
    };

    {
        let guard = state.accounts.read().await;
        if guard.root_dir().is_some() {
            guard.write_authorized_user(&account_id, &creds)?;
            guard.ensure_sessions_file(&account_id)?;
        }
    }

    {
        let mut cache = state.account_token_cache.lock().await;
        cache.insert(
            account_id.clone(),
            CachedAccessToken {
                access_token: token_resp.access_token,
                expires_at,
            },
        );
    }

    let record = AccountRecord {
        id: account_id.clone(),
        email: email.clone(),
        label: name.unwrap_or_else(|| email.clone()),
        added_at: Utc::now().to_rfc3339(),
        reauth_required: false,
        last_usage: None,
    };

    let summary = state.upsert_account_record(record, false).await?;
    state
        .push_log(
            None,
            LogLevel::Info,
            format!("Added Google/Colab account `{}`", summary.id),
        )
        .await;

    let _ = refresh_account_usage(state, &summary.id).await;
    state.focus_main_window().await;
    Ok(state
        .list_account_summaries()
        .await
        .into_iter()
        .find(|a| a.id == summary.id)
        .unwrap_or(summary))
}

pub async fn cancel_add_account(state: &Arc<AppState>) {
    let mut guard = state.pending_oauth.lock().await;
    if let Some(pending) = guard.take() {
        pending.task.abort();
    }
}

pub async fn complete_add_account(
    state: &Arc<AppState>,
    code_or_redirect: Option<String>,
) -> Result<ColabAccountSummary, String> {
    let outcome = complete_add_account_inner(state, code_or_redirect).await;
    match &outcome {
        Ok(acct) => {
            state
                .metrics
                .oauth_completions_total
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            tracing::info!(account_id = %acct.id, "oauth.complete");
        }
        Err(err) => {
            state
                .metrics
                .oauth_failures_total
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let sanitized = state.redact_for_structured_log(err);
            tracing::warn!(error = %sanitized, "oauth.failed");
        }
    }
    outcome
}

async fn complete_add_account_inner(
    state: &Arc<AppState>,
    code_or_redirect: Option<String>,
) -> Result<ColabAccountSummary, String> {
    let manual_input = code_or_redirect
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if let Some(input) = manual_input {
        let forwarded_rx = {
            let mut guard = state.pending_oauth.lock().await;
            let pending = guard
                .as_mut()
                .ok_or_else(|| "No OAuth account flow is currently pending.".to_string())?;
            if let Some(tx) = pending.manual_tx.take() {
                let (res_tx, res_rx) = oneshot::channel();
                if tx.send((input.clone(), res_tx)).is_ok() {
                    Some(res_rx)
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(res_rx) = forwarded_rx {
            return res_rx
                .await
                .map_err(|_| "OAuth completion cancelled before manual code resolved.".to_string())?;
        }

        let pending = {
            let mut guard = state.pending_oauth.lock().await;
            guard
                .take()
                .ok_or_else(|| "No OAuth account flow is currently pending.".to_string())?
        };
        pending.task.abort();
        let (auth_code, returned_state) = parse_oauth_callback_input(&input)?;
        if let Some(st) = returned_state {
            if st != pending.state {
                return Err("OAuth state mismatch — rejecting callback for security.".to_string());
            }
        }
        return finish_oauth_add_account(
            state,
            &pending.client,
            &pending.code_verifier,
            &pending.redirect_uri,
            &auth_code,
        )
        .await;
    }

    let (expected_state, code_verifier, redirect_uri, client, rx, manual_rx) = {
        let mut guard = state.pending_oauth.lock().await;
        let pending = guard
            .as_mut()
            .ok_or_else(|| "No OAuth account flow is currently pending.".to_string())?;
        let rx = pending
            .rx
            .take()
            .ok_or_else(|| "OAuth callback channel unavailable.".to_string())?;
        let (m_tx, m_rx) = oneshot::channel();
        pending.manual_tx = Some(m_tx);
        (
            pending.state.clone(),
            pending.code_verifier.clone(),
            pending.redirect_uri.clone(),
            pending.client.clone(),
            rx,
            m_rx,
        )
    };

    let timeout_secs = oauth_callback_timeout_secs();
    tokio::select! {
        loopback_res = tokio::time::timeout(Duration::from_secs(timeout_secs), rx) => {
            {
                let mut guard = state.pending_oauth.lock().await;
                if let Some(pending) = guard.take() {
                    pending.task.abort();
                }
            }
            let inner = loopback_res
                .map_err(|_| {
                    format!("Timed out after {timeout_secs}s waiting for OAuth browser callback.")
                })?
                .map_err(|_| {
                    "OAuth callback listener closed before receiving authorization code.".to_string()
                })?;
            let (auth_code, returned_state) = inner?;
            match returned_state {
                Some(st) if st == expected_state => {}
                Some(_) => {
                    return Err("OAuth state mismatch — rejecting callback for security.".to_string());
                }
                None => {
                    return Err("OAuth loopback callback did not include expected `state` parameter.".to_string());
                }
            }
            finish_oauth_add_account(state, &client, &code_verifier, &redirect_uri, &auth_code).await
        }
        manual_msg = manual_rx => {
            {
                let mut guard = state.pending_oauth.lock().await;
                if let Some(pending) = guard.take() {
                    pending.task.abort();
                }
            }
            let Ok((input, res_tx)) = manual_msg else {
                return Err("OAuth sign-in cancelled.".to_string());
            };
            let result = match parse_oauth_callback_input(&input) {
                Ok((_auth_code, Some(st))) if st != expected_state => {
                    Err("OAuth state mismatch — rejecting callback for security.".to_string())
                }
                Ok((auth_code, _)) => {
                    finish_oauth_add_account(state, &client, &code_verifier, &redirect_uri, &auth_code).await
                }
                Err(e) => Err(e),
            };
            let _ = res_tx.send(result.clone());
            result
        }
    }
}

