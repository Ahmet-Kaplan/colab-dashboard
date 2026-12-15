//! Native desktop Google Drive OAuth2 tests (PKCE, loopback callback, per-account storage,
//! custom/Colab client resolution, account verification, token refresh caching, and reauth state).
//! Uses local loopback mock HTTP servers and temp directories only — no real browser or network.

use crate::accounts::oauth::pkce_challenge_s256;
use crate::accounts::{AccountRecord, AccountsStore, COLAB_OAUTH_SCOPES};
use crate::colab::drive_oauth::{
    access_token, clear_persistent_drive, custom_drive_client_from_config, read_drive_credentials,
    resolve_drive_oauth_client, run_drive_oauth_setup_with_opener, write_drive_credentials,
    DriveOAuthCredentials, DRIVE_OAUTH_SCOPE,
};
use crate::config::AppConfig;
use crate::state::{AppState, DriveStatus};
use axum::extract::State as AxumState;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::Router;
use chrono::{Duration as ChronoDuration, Utc};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::net::TcpListener;
use uuid::Uuid;

// Fixtures are deliberately not shaped like real Google credentials.
const CUSTOM_CLIENT_ID: &str = "fixture-client-id.apps.example";
const CUSTOM_CLIENT_SECRET: &str = "fixture-client-secret-value";
const COLAB_CLIENT_ID: &str = "fixture-colab-desktop-id.apps.example";
const COLAB_CLIENT_SECRET: &str = "fixture-colab-desktop-secret";

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct EnvGuard {
    saved: Vec<(&'static str, Option<String>)>,
}

impl EnvGuard {
    fn new() -> Self {
        Self { saved: Vec::new() }
    }

    fn set(&mut self, key: &'static str, val: Option<&str>) {
        if !self.saved.iter().any(|(k, _)| *k == key) {
            self.saved.push((key, std::env::var(key).ok()));
        }
        match val {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, prev) in self.saved.drain(..).rev() {
            match prev {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn write_colab_oauth_config(root: &Path) {
    let json = serde_json::json!({
        "installed": {
            "client_id": COLAB_CLIENT_ID,
            "client_secret": COLAB_CLIENT_SECRET,
            "auth_uri": "https://accounts.google.com/o/oauth2/auth",
            "token_uri": "https://oauth2.googleapis.com/token"
        }
    });
    std::fs::write(root.join("oauth_config.json"), json.to_string()).unwrap();
}

fn state_with_accounts(root: &Path, accounts: &[(&str, &str)], cfg: AppConfig) -> Arc<AppState> {
    let mut store = AccountsStore::load_from_dir(root.to_path_buf());
    for (idx, (id, email)) in accounts.iter().enumerate() {
        store.accounts.push(AccountRecord {
            id: (*id).to_string(),
            email: (*email).to_string(),
            label: (*email).to_string(),
            added_at: Utc::now().to_rfc3339(),
            reauth_required: false,
            last_usage: None,
        });
        if idx == 0 {
            store.active_account_id = Some((*id).to_string());
        }
    }
    store.save().unwrap();
    AppState::new_with_accounts(cfg, store)
}

#[derive(Clone)]
struct MockOAuthServerState {
    token_status: StatusCode,
    token_body: String,
    refresh_status: StatusCode,
    refresh_body: String,
    about_status: StatusCode,
    about_body: String,
    token_calls: Arc<AtomicUsize>,
    refresh_calls: Arc<AtomicUsize>,
    last_token_form: Arc<StdMutex<HashMap<String, String>>>,
    last_refresh_form: Arc<StdMutex<HashMap<String, String>>>,
}

impl Default for MockOAuthServerState {
    fn default() -> Self {
        Self {
            token_status: StatusCode::OK,
            token_body: serde_json::json!({
                "access_token": "drive-at-initial",
                "refresh_token": "drive-rt-initial",
                "expires_in": 3600,
                "scope": DRIVE_OAUTH_SCOPE,
            })
            .to_string(),
            refresh_status: StatusCode::OK,
            refresh_body: serde_json::json!({
                "access_token": "drive-at-refreshed",
                "expires_in": 3600,
                "scope": DRIVE_OAUTH_SCOPE,
            })
            .to_string(),
            about_status: StatusCode::OK,
            about_body: serde_json::json!({
                "user": { "emailAddress": "alice@example.com" }
            })
            .to_string(),
            token_calls: Arc::new(AtomicUsize::new(0)),
            refresh_calls: Arc::new(AtomicUsize::new(0)),
            last_token_form: Arc::new(StdMutex::new(HashMap::new())),
            last_refresh_form: Arc::new(StdMutex::new(HashMap::new())),
        }
    }
}

async fn spawn_mock_oauth_server(
    srv_state: MockOAuthServerState,
) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route(
            "/token",
            post(
                |AxumState(st): AxumState<MockOAuthServerState>, body: String| async move {
                    let parsed: HashMap<String, String> =
                        reqwest::Url::parse(&format!("http://localhost/?{body}"))
                            .map(|u| u.query_pairs().into_owned().collect())
                            .unwrap_or_default();
                    let grant = parsed.get("grant_type").map(String::as_str).unwrap_or("");
                    if grant == "refresh_token" {
                        st.refresh_calls.fetch_add(1, Ordering::SeqCst);
                        *st.last_refresh_form.lock().unwrap() = parsed;
                        (st.refresh_status, st.refresh_body.clone())
                    } else {
                        st.token_calls.fetch_add(1, Ordering::SeqCst);
                        *st.last_token_form.lock().unwrap() = parsed;
                        (st.token_status, st.token_body.clone())
                    }
                },
            ),
        )
        .route(
            "/drive/v3/about",
            get(
                |AxumState(st): AxumState<MockOAuthServerState>| async move {
                    (st.about_status, st.about_body.clone())
                },
            ),
        )
        .with_state(srv_state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

fn spawn_loopback_callback(auth_url: &str, query_override: Option<String>) {
    let parsed = reqwest::Url::parse(auth_url).unwrap();
    let mut redirect_uri = String::new();
    let mut state_param = String::new();
    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "redirect_uri" => redirect_uri = v.into_owned(),
            "state" => state_param = v.into_owned(),
            _ => {}
        }
    }
    let callback_url = match query_override {
        Some(q) => format!("{redirect_uri}/?{q}"),
        None => format!("{redirect_uri}/?code=test-auth-code&state={state_param}"),
    };
    tokio::spawn(async move {
        let _ = reqwest::get(&callback_url).await;
    });
}

#[test]
fn colab_oauth_scopes_remain_unchanged_and_separate_from_drive() {
    assert!(!COLAB_OAUTH_SCOPES.contains(&DRIVE_OAUTH_SCOPE));
    assert_eq!(DRIVE_OAUTH_SCOPE, "https://www.googleapis.com/auth/drive");
}

#[test]
fn custom_client_comes_from_config_and_debug_output_hides_secret() {
    let mut cfg = AppConfig::default();
    assert!(custom_drive_client_from_config(&cfg).is_none());

    cfg.drive_client_secret = Some("orphan-secret-value".into());
    assert!(
        custom_drive_client_from_config(&cfg).is_none(),
        "a secret alone is not a client"
    );

    cfg.drive_client_id = Some(format!("  {CUSTOM_CLIENT_ID}  "));
    cfg.drive_client_secret = Some(format!(" {CUSTOM_CLIENT_SECRET}\n"));
    let client = custom_drive_client_from_config(&cfg).unwrap();
    assert_eq!(client.client_id, CUSTOM_CLIENT_ID);
    assert_eq!(client.client_secret, CUSTOM_CLIENT_SECRET);

    cfg.normalize();
    assert_eq!(cfg.drive_client_id.as_deref(), Some(CUSTOM_CLIENT_ID));
    assert_eq!(
        cfg.drive_client_secret.as_deref(),
        Some(CUSTOM_CLIENT_SECRET)
    );
    cfg.drive_client_id = Some("   ".into());
    cfg.drive_client_secret = Some(String::new());
    cfg.normalize();
    assert_eq!((cfg.drive_client_id, cfg.drive_client_secret), (None, None));

    let old: AppConfig = serde_json::from_str(r#"{"api_port": 8765}"#).unwrap();
    assert_eq!((old.drive_client_id, old.drive_client_secret), (None, None));

    let creds = DriveOAuthCredentials {
        login_id: Uuid::new_v4().to_string(),
        client_id: CUSTOM_CLIENT_ID.into(),
        client_secret: CUSTOM_CLIENT_SECRET.into(),
        custom_client: true,
        refresh_token: "fixture-refresh-token-secret".into(),
        access_token: Some("fixture-access-token-secret".into()),
        token_uri: None,
        scopes: Some(vec![DRIVE_OAUTH_SCOPE.into()]),
        expiry: None,
        account_email: Some("alice@example.com".into()),
    };
    let dbg = format!("{creds:?}");
    assert!(dbg.contains(CUSTOM_CLIENT_ID), "{dbg}");
    assert!(!dbg.contains(CUSTOM_CLIENT_SECRET), "{dbg}");
    assert!(!dbg.contains("fixture-refresh-token-secret"), "{dbg}");
    assert!(!dbg.contains("fixture-access-token-secret"), "{dbg}");
}

#[tokio::test]
async fn client_resolution_uses_custom_config_or_falls_back_to_colab_desktop_client() {
    let _env_guard = crate::accounts::ACCOUNTS_TEST_ENV_LOCK.lock().await;
    let mut env = EnvGuard::new();
    env.set("COLAB_OAUTH_CLIENT_ID", None);
    env.set("COLAB_OAUTH_CLIENT_SECRET", None);
    env.set("COLAB_OAUTH_CLIENT_CONFIG", None);

    let tmp = TempDirGuard::new("cd-drive-resolve");
    write_colab_oauth_config(tmp.path());

    // Default: resolves the existing desktop Colab client from oauth_config.json.
    let state = state_with_accounts(
        tmp.path(),
        &[("acct_a", "alice@example.com")],
        AppConfig::default(),
    );
    let resolved = resolve_drive_oauth_client(&state).await.unwrap();
    assert!(!resolved.is_custom);
    assert_eq!(resolved.config.client_id, COLAB_CLIENT_ID);
    assert_eq!(resolved.config.client_secret, COLAB_CLIENT_SECRET);
    let dbg = format!("{resolved:?}");
    assert!(!dbg.contains(COLAB_CLIENT_SECRET), "{dbg}");

    // Custom config overrides desktop Colab client.
    {
        let mut cfg = state.config.write().await;
        cfg.drive_client_id = Some(CUSTOM_CLIENT_ID.into());
        cfg.drive_client_secret = Some(CUSTOM_CLIENT_SECRET.into());
    }
    let resolved = resolve_drive_oauth_client(&state).await.unwrap();
    assert!(resolved.is_custom);
    assert_eq!(resolved.config.client_id, CUSTOM_CLIENT_ID);
    assert_eq!(resolved.config.client_secret, CUSTOM_CLIENT_SECRET);
}

#[tokio::test]
async fn native_drive_oauth_pkce_loopback_flow_persists_private_credentials() {
    let _env_guard = crate::accounts::ACCOUNTS_TEST_ENV_LOCK.lock().await;
    let mut env = EnvGuard::new();
    let mock = MockOAuthServerState::default();
    let (base_url, srv_handle) = spawn_mock_oauth_server(mock.clone()).await;

    env.set("COLAB_OAUTH_CLIENT_ID", None);
    env.set("COLAB_OAUTH_CLIENT_SECRET", None);
    env.set("COLAB_OAUTH_CLIENT_CONFIG", None);
    env.set("OAUTH_AUTH_URL", Some(&format!("{base_url}/auth")));
    env.set("OAUTH_TOKEN_URL", Some(&format!("{base_url}/token")));
    env.set("DRIVE_API_BASE_URL", Some(&format!("{base_url}/drive/v3")));

    let tmp = TempDirGuard::new("cd-drive-pkce");
    write_colab_oauth_config(tmp.path());
    let state = state_with_accounts(
        tmp.path(),
        &[("acct_a", "alice@example.com")],
        AppConfig {
            drive_client_id: Some(CUSTOM_CLIENT_ID.into()),
            drive_client_secret: Some(CUSTOM_CLIENT_SECRET.into()),
            ..Default::default()
        },
    );

    state
        .set_drive_state(DriveStatus::Mounted, None, None, None)
        .await;
    let captured_auth_url = Arc::new(StdMutex::new(String::new()));
    let captured_clone = captured_auth_url.clone();

    let drive_state =
        run_drive_oauth_setup_with_opener(&state, Duration::from_secs(10), move |url| {
            *captured_clone.lock().unwrap() = url.to_string();
            spawn_loopback_callback(url, None);
            Ok(())
        })
        .await
        .unwrap();

    assert_eq!(drive_state.drive_status, DriveStatus::Mounted);
    assert!(drive_state.drive_persistent_configured);
    assert!(!drive_state.drive_client_reauth_needed);

    // Inspect the authorization URL sent to the browser.
    let auth_url = captured_auth_url.lock().unwrap().clone();
    let parsed = reqwest::Url::parse(&auth_url).unwrap();
    let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
    assert_eq!(
        params.get("client_id").map(String::as_str),
        Some(CUSTOM_CLIENT_ID)
    );
    assert_eq!(
        params.get("scope").map(String::as_str),
        Some(DRIVE_OAUTH_SCOPE)
    );
    assert_eq!(
        params.get("response_type").map(String::as_str),
        Some("code")
    );
    assert_eq!(
        params.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    assert_eq!(
        params.get("access_type").map(String::as_str),
        Some("offline")
    );
    assert_eq!(
        params.get("prompt").map(String::as_str),
        Some("consent select_account")
    );
    assert_eq!(
        params.get("login_hint").map(String::as_str),
        Some("alice@example.com")
    );
    let sent_challenge = params.get("code_challenge").unwrap();

    // Verify PKCE code_verifier exchanged at token endpoint matches the S256 challenge.
    assert_eq!(mock.token_calls.load(Ordering::SeqCst), 1);
    let token_form = mock.last_token_form.lock().unwrap().clone();
    assert_eq!(
        token_form.get("grant_type").map(String::as_str),
        Some("authorization_code")
    );
    assert_eq!(
        token_form.get("code").map(String::as_str),
        Some("test-auth-code")
    );
    assert_eq!(
        token_form.get("client_id").map(String::as_str),
        Some(CUSTOM_CLIENT_ID)
    );
    assert_eq!(
        token_form.get("client_secret").map(String::as_str),
        Some(CUSTOM_CLIENT_SECRET)
    );
    let verifier = token_form.get("code_verifier").unwrap();
    assert_eq!(pkce_challenge_s256(verifier), *sent_challenge);

    // Verify private per-account file on disk and stable UUID login_id.
    let creds_path = state.active_drive_credentials_path().await;
    assert!(creds_path.starts_with(tmp.path().join("accounts").join("acct_a")));
    assert!(creds_path.is_file());
    #[cfg(unix)]
    assert_eq!(mode_of(&creds_path), 0o600);

    let creds = read_drive_credentials(&creds_path).unwrap();
    assert!(
        Uuid::parse_str(&creds.login_id).is_ok(),
        "login_id must be a UUID"
    );
    assert!(!creds.login_id.contains("drive-rt-initial"));
    assert!(!creds.login_id.contains("drive-at-initial"));
    assert!(creds.custom_client);
    assert_eq!(creds.account_email.as_deref(), Some("alice@example.com"));

    // Verify no leftover temp files.
    let leftovers: Vec<String> = std::fs::read_dir(creds_path.parent().unwrap())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "drive_oauth.json")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    // access_token returns cached token without hitting refresh endpoint.
    let (tok, login_id) = access_token(&state).await.unwrap().unwrap();
    assert_eq!(tok, "drive-at-initial");
    assert_eq!(login_id, creds.login_id);
    assert_eq!(mock.refresh_calls.load(Ordering::SeqCst), 0);

    // A different account may be selected while the browser consent screen is open.
    let error = run_drive_oauth_setup_with_opener(&state, Duration::from_secs(5), |url| {
        state.accounts.try_write().unwrap().active_account_id = None;
        spawn_loopback_callback(url, None);
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(error.contains("Active account changed"));
    assert!(!state.active_drive_credentials_path().await.exists());
    srv_handle.abort();
}

#[tokio::test]
async fn state_mismatch_account_mismatch_missing_scope_and_timeout_preserve_previous_login() {
    let _env_guard = crate::accounts::ACCOUNTS_TEST_ENV_LOCK.lock().await;
    let mut env = EnvGuard::new();
    let mock = MockOAuthServerState::default();
    let (base_url, srv_handle) = spawn_mock_oauth_server(mock.clone()).await;

    env.set("OAUTH_AUTH_URL", Some(&format!("{base_url}/auth")));
    env.set("OAUTH_TOKEN_URL", Some(&format!("{base_url}/token")));
    env.set("DRIVE_API_BASE_URL", Some(&format!("{base_url}/drive/v3")));

    let tmp = TempDirGuard::new("cd-drive-failures");
    write_colab_oauth_config(tmp.path());
    let state = state_with_accounts(
        tmp.path(),
        &[("acct_a", "alice@example.com")],
        AppConfig::default(),
    );

    // Seed an existing valid login.
    let creds_path = state.active_drive_credentials_path().await;
    let original_login_id = Uuid::new_v4().to_string();
    let original = DriveOAuthCredentials {
        login_id: original_login_id.clone(),
        client_id: COLAB_CLIENT_ID.into(),
        client_secret: COLAB_CLIENT_SECRET.into(),
        custom_client: false,
        refresh_token: "keep-old-rt".into(),
        access_token: Some("keep-old-at".into()),
        token_uri: Some(format!("{base_url}/token")),
        scopes: Some(vec![DRIVE_OAUTH_SCOPE.into()]),
        expiry: Some((Utc::now() + ChronoDuration::hours(1)).to_rfc3339()),
        account_email: Some("alice@example.com".into()),
    };
    write_drive_credentials(&creds_path, &original).unwrap();

    // 1. State mismatch rejected.
    let err = run_drive_oauth_setup_with_opener(&state, Duration::from_secs(5), |url| {
        spawn_loopback_callback(url, Some("code=abc&state=wrong-state".into()));
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(err.contains("state mismatch"), "{err}");
    assert_eq!(
        read_drive_credentials(&creds_path).unwrap().login_id,
        original_login_id
    );

    // 2. Missing state parameter rejected.
    let err = run_drive_oauth_setup_with_opener(&state, Duration::from_secs(5), |url| {
        spawn_loopback_callback(url, Some("code=abc".into()));
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(err.contains("state"), "{err}");
    assert_eq!(
        read_drive_credentials(&creds_path).unwrap().login_id,
        original_login_id
    );

    // 3. Timeout preserves previous login.
    let started = std::time::Instant::now();
    let err = run_drive_oauth_setup_with_opener(&state, Duration::from_millis(250), |_url| Ok(()))
        .await
        .unwrap_err();
    assert!(err.contains("Timed out"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(
        read_drive_credentials(&creds_path).unwrap().login_id,
        original_login_id
    );

    srv_handle.abort();

    // 4. Account email mismatch rejected.
    let mismatch_mock = MockOAuthServerState {
        about_body: serde_json::json!({
            "user": { "emailAddress": "other-person@example.com" }
        })
        .to_string(),

        ..Default::default()
    };
    let (base2, h2) = spawn_mock_oauth_server(mismatch_mock).await;
    env.set("OAUTH_AUTH_URL", Some(&format!("{base2}/auth")));
    env.set("OAUTH_TOKEN_URL", Some(&format!("{base2}/token")));
    env.set("DRIVE_API_BASE_URL", Some(&format!("{base2}/drive/v3")));

    let err = run_drive_oauth_setup_with_opener(&state, Duration::from_secs(5), |url| {
        spawn_loopback_callback(url, None);
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(err.contains("does not match"), "{err}");
    assert_eq!(
        read_drive_credentials(&creds_path).unwrap().login_id,
        original_login_id
    );
    h2.abort();

    // 5. Granular consent without Drive scope rejected.
    let no_scope_mock = MockOAuthServerState {
        token_body: serde_json::json!({
            "access_token": "at-no-drive",
            "refresh_token": "rt-no-drive",
            "expires_in": 3600,
            "scope": "openid email",
        })
        .to_string(),

        ..Default::default()
    };
    let (base3, h3) = spawn_mock_oauth_server(no_scope_mock).await;
    env.set("OAUTH_AUTH_URL", Some(&format!("{base3}/auth")));
    env.set("OAUTH_TOKEN_URL", Some(&format!("{base3}/token")));
    env.set("DRIVE_API_BASE_URL", Some(&format!("{base3}/drive/v3")));

    let err = run_drive_oauth_setup_with_opener(&state, Duration::from_secs(5), |url| {
        spawn_loopback_callback(url, None);
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(err.contains("not granted"), "{err}");
    assert_eq!(
        read_drive_credentials(&creds_path).unwrap().login_id,
        original_login_id
    );
    h3.abort();

    // 6. Token error echoing client_secret is scrubbed.
    {
        let mut cfg = state.config.write().await;
        cfg.drive_client_id = Some(CUSTOM_CLIENT_ID.into());
        cfg.drive_client_secret = Some(CUSTOM_CLIENT_SECRET.into());
    }
    let err_mock = MockOAuthServerState {
        token_status: StatusCode::BAD_REQUEST,
        token_body: format!(
            r#"{{"error":"invalid_client","error_description":"bad secret {CUSTOM_CLIENT_SECRET}"}}"#
        ),

        ..Default::default()
    };
    let (base4, h4) = spawn_mock_oauth_server(err_mock).await;
    env.set("OAUTH_AUTH_URL", Some(&format!("{base4}/auth")));
    env.set("OAUTH_TOKEN_URL", Some(&format!("{base4}/token")));
    env.set("DRIVE_API_BASE_URL", Some(&format!("{base4}/drive/v3")));

    let err = run_drive_oauth_setup_with_opener(&state, Duration::from_secs(5), |url| {
        spawn_loopback_callback(url, None);
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(!err.contains(CUSTOM_CLIENT_SECRET), "{err}");
    assert!(err.contains("<REDACTED_CLIENT_SECRET>"), "{err}");
    assert_eq!(
        read_drive_credentials(&creds_path).unwrap().login_id,
        original_login_id
    );
    h4.abort();
}

#[tokio::test]
async fn unavailable_drive_about_cannot_bind_an_unknown_account() {
    let _env_guard = crate::accounts::ACCOUNTS_TEST_ENV_LOCK.lock().await;
    let mut env = EnvGuard::new();
    let mock = MockOAuthServerState {
        about_status: StatusCode::INTERNAL_SERVER_ERROR,
        about_body: "temporarily unavailable".into(),

        ..Default::default()
    };
    let (base_url, srv_handle) = spawn_mock_oauth_server(mock).await;

    env.set("OAUTH_AUTH_URL", Some(&format!("{base_url}/auth")));
    env.set("OAUTH_TOKEN_URL", Some(&format!("{base_url}/token")));
    env.set("DRIVE_API_BASE_URL", Some(&format!("{base_url}/drive/v3")));

    let tmp = TempDirGuard::new("cd-drive-about-500");
    write_colab_oauth_config(tmp.path());
    let state = state_with_accounts(
        tmp.path(),
        &[("acct_a", "alice@example.com")],
        AppConfig::default(),
    );

    let error = run_drive_oauth_setup_with_opener(&state, Duration::from_secs(5), |url| {
        spawn_loopback_callback(url, None);
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(error.contains("verify the Google Drive account"));
    assert!(!state.active_drive_credentials_path().await.exists());
    srv_handle.abort();
}

#[tokio::test]
async fn access_token_refreshes_with_caching_preserves_login_id_and_clear_disconnects() {
    let _env_guard = crate::accounts::ACCOUNTS_TEST_ENV_LOCK.lock().await;
    let mut env = EnvGuard::new();
    let mock = MockOAuthServerState::default();
    let (base_url, srv_handle) = spawn_mock_oauth_server(mock.clone()).await;

    env.set("OAUTH_AUTH_URL", Some(&format!("{base_url}/auth")));
    env.set("OAUTH_TOKEN_URL", Some(&format!("{base_url}/token")));
    env.set("DRIVE_API_BASE_URL", Some(&format!("{base_url}/drive/v3")));

    let tmp = TempDirGuard::new("cd-drive-refresh");
    write_colab_oauth_config(tmp.path());
    let state = state_with_accounts(
        tmp.path(),
        &[("acct_a", "alice@example.com")],
        AppConfig::default(),
    );

    // Disconnected returns Ok(None).
    assert_eq!(access_token(&state).await.unwrap(), None);

    // Write an expired token on disk.
    let creds_path = state.active_drive_credentials_path().await;
    let initial_login_id = Uuid::new_v4().to_string();
    let expired_creds = DriveOAuthCredentials {
        login_id: initial_login_id.clone(),
        client_id: COLAB_CLIENT_ID.into(),
        client_secret: COLAB_CLIENT_SECRET.into(),
        custom_client: false,
        refresh_token: "drive-rt-refreshable".into(),
        access_token: Some("drive-at-expired".into()),
        token_uri: Some(format!("{base_url}/token")),
        scopes: Some(vec![DRIVE_OAUTH_SCOPE.into()]),
        expiry: Some((Utc::now() - ChronoDuration::minutes(5)).to_rfc3339()),
        account_email: Some("alice@example.com".into()),
    };
    write_drive_credentials(&creds_path, &expired_creds).unwrap();

    // First call refreshes and returns the new token with the SAME login_id.
    let (tok1, id1) = access_token(&state).await.unwrap().unwrap();
    assert_eq!(tok1, "drive-at-refreshed");
    assert_eq!(id1, initial_login_id);
    assert_eq!(mock.refresh_calls.load(Ordering::SeqCst), 1);
    let refresh_form = mock.last_refresh_form.lock().unwrap().clone();
    assert_eq!(
        refresh_form.get("grant_type").map(String::as_str),
        Some("refresh_token")
    );
    assert_eq!(
        refresh_form.get("refresh_token").map(String::as_str),
        Some("drive-rt-refreshable")
    );

    // Second call uses in-memory cache (no additional refresh call).
    let (tok2, id2) = access_token(&state).await.unwrap().unwrap();
    assert_eq!(tok2, "drive-at-refreshed");
    assert_eq!(id2, initial_login_id);
    assert_eq!(mock.refresh_calls.load(Ordering::SeqCst), 1);

    // A fresh login replaces login_id with a new random UUID.
    run_drive_oauth_setup_with_opener(&state, Duration::from_secs(5), |url| {
        spawn_loopback_callback(url, None);
        Ok(())
    })
    .await
    .unwrap();
    let (tok3, id3) = access_token(&state).await.unwrap().unwrap();
    assert_eq!(tok3, "drive-at-initial");
    assert_ne!(id3, initial_login_id);

    // Clear disconnects cleanly.
    let cleared = clear_persistent_drive(&state).await.unwrap();
    assert!(!cleared.drive_persistent_configured);
    assert!(!creds_path.exists());
    assert_eq!(access_token(&state).await.unwrap(), None);

    srv_handle.abort();
}

#[tokio::test]
async fn refresh_invalid_grant_returns_safe_error_without_leaking_secrets() {
    let _env_guard = crate::accounts::ACCOUNTS_TEST_ENV_LOCK.lock().await;
    let mut env = EnvGuard::new();
    let mock = MockOAuthServerState {
        refresh_status: StatusCode::BAD_REQUEST,
        refresh_body: serde_json::json!({
            "error": "invalid_grant",
            "error_description": format!("revoked token drive-rt-secret-val {CUSTOM_CLIENT_SECRET}")
        })
        .to_string(),

        ..Default::default()
    };
    let (base_url, srv_handle) = spawn_mock_oauth_server(mock).await;
    env.set("OAUTH_TOKEN_URL", Some(&format!("{base_url}/token")));

    let tmp = TempDirGuard::new("cd-drive-revoked");
    let state = state_with_accounts(
        tmp.path(),
        &[("acct_a", "alice@example.com")],
        AppConfig::default(),
    );
    let creds_path = state.active_drive_credentials_path().await;
    write_drive_credentials(
        &creds_path,
        &DriveOAuthCredentials {
            login_id: Uuid::new_v4().to_string(),
            client_id: CUSTOM_CLIENT_ID.into(),
            client_secret: CUSTOM_CLIENT_SECRET.into(),
            custom_client: true,
            refresh_token: "drive-rt-secret-val".into(),
            access_token: None,
            token_uri: Some(format!("{base_url}/token")),
            scopes: Some(vec![DRIVE_OAUTH_SCOPE.into()]),
            expiry: None,
            account_email: Some("alice@example.com".into()),
        },
    )
    .unwrap();

    let err = access_token(&state).await.unwrap_err();
    assert!(err.contains("expired or been revoked"), "{err}");
    assert!(!err.contains("drive-rt-secret-val"), "{err}");
    assert!(!err.contains(CUSTOM_CLIENT_SECRET), "{err}");

    srv_handle.abort();
}

#[tokio::test]
async fn drive_state_tracks_per_account_isolation_and_client_reauth_transitions() {
    let tmp = TempDirGuard::new("cd-drive-reauth");
    let state = state_with_accounts(
        tmp.path(),
        &[
            ("acct_a", "alice@example.com"),
            ("acct_b", "bob@example.com"),
        ],
        AppConfig::default(),
    );
    let path_a = state.active_drive_credentials_path().await;
    assert!(path_a.starts_with(tmp.path().join("accounts").join("acct_a")));

    // No saved login: disconnected, no reauth needed.
    let st = state.get_drive_state().await;
    assert!(!st.drive_persistent_configured && !st.drive_client_reauth_needed);

    // Saved with desktop Colab client, no custom client configured: connected, no reauth.
    write_drive_credentials(
        &path_a,
        &DriveOAuthCredentials {
            login_id: Uuid::new_v4().to_string(),
            client_id: COLAB_CLIENT_ID.into(),
            client_secret: COLAB_CLIENT_SECRET.into(),
            custom_client: false,
            refresh_token: "rt-a".into(),
            access_token: Some("at-a".into()),
            token_uri: None,
            scopes: Some(vec![DRIVE_OAUTH_SCOPE.into()]),
            expiry: Some((Utc::now() + ChronoDuration::hours(1)).to_rfc3339()),
            account_email: Some("alice@example.com".into()),
        },
    )
    .unwrap();
    let st = state.get_drive_state().await;
    assert!(st.drive_persistent_configured && !st.drive_client_reauth_needed);

    // User configures a custom Drive client: reauth needed.
    state.config.write().await.drive_client_id = Some(CUSTOM_CLIENT_ID.into());
    assert!(state.get_drive_state().await.drive_client_reauth_needed);
    let snap = state.dashboard_snapshot().await;
    assert!(snap.drive_persistent_configured && snap.drive_client_reauth_needed);

    // Re-authenticated with custom client: reauth clears.
    write_drive_credentials(
        &path_a,
        &DriveOAuthCredentials {
            login_id: Uuid::new_v4().to_string(),
            client_id: CUSTOM_CLIENT_ID.into(),
            client_secret: CUSTOM_CLIENT_SECRET.into(),
            custom_client: true,
            refresh_token: "rt-a-custom".into(),
            access_token: Some("at-a-custom".into()),
            token_uri: None,
            scopes: Some(vec![DRIVE_OAUTH_SCOPE.into()]),
            expiry: Some((Utc::now() + ChronoDuration::hours(1)).to_rfc3339()),
            account_email: Some("alice@example.com".into()),
        },
    )
    .unwrap();
    assert!(!state.get_drive_state().await.drive_client_reauth_needed);

    // Removing custom client flags reauth again (saved login was custom).
    state.config.write().await.drive_client_id = None;
    assert!(
        state
            .set_drive_state(DriveStatus::Configured, None, None, None)
            .await
            .drive_client_reauth_needed
    );

    // Switching to acct_b isolates Drive credentials: acct_b is disconnected.
    state.switch_active_account_state("acct_b").await.unwrap();
    let path_b = state.active_drive_credentials_path().await;
    assert_ne!(path_a, path_b);
    let st_b = state.get_drive_state().await;
    assert!(!st_b.drive_persistent_configured && !st_b.drive_client_reauth_needed);
    assert_eq!(access_token(&state).await.unwrap(), None);
}

#[tokio::test]
async fn desktop_authorization_is_cancellable_and_never_resets_vm_approval() {
    let _env_guard = crate::accounts::ACCOUNTS_TEST_ENV_LOCK.lock().await;
    let tmp = TempDirGuard::new("drive-cancel");
    write_colab_oauth_config(tmp.path());
    let state = state_with_accounts(
        tmp.path(),
        &[("a", "alice@example.com")],
        AppConfig::default(),
    );
    state
        .set_drive_state(
            DriveStatus::AuthRequired,
            Some("https://example.org/approve".into()),
            None,
            None,
        )
        .await;
    let result = run_drive_oauth_setup_with_opener(&state, Duration::from_secs(2), |_| {
        state.desktop_drive_cancel.send(()).unwrap();
        Ok(())
    })
    .await
    .unwrap_err();
    assert!(result.contains("cancelled"));
    assert!(state.desktop_drive_cancel.send(()).is_err());
    let retry = run_drive_oauth_setup_with_opener(&state, Duration::from_secs(2), |url| {
        spawn_loopback_callback(
            url,
            Some("error=access_denied&error_description=private-text".into()),
        );
        Ok(())
    })
    .await
    .unwrap_err();
    assert_eq!(retry, "Drive consent denied (access_denied)");
    let drive = clear_persistent_drive(&state).await.unwrap();
    assert_eq!(drive.drive_status, DriveStatus::AuthRequired);
    assert_eq!(
        drive.drive_auth_url.as_deref(),
        Some("https://example.org/approve")
    );
}

#[tokio::test]
async fn disabled_drive_api_is_not_reported_as_a_bad_login() {
    let _env_guard = crate::accounts::ACCOUNTS_TEST_ENV_LOCK.lock().await;
    let mut env = EnvGuard::new();
    let mock = MockOAuthServerState {
        about_status: StatusCode::FORBIDDEN,
        about_body: r#"{"error":{"details":[{"reason":"SERVICE_DISABLED"}]}}"#.into(),
        ..Default::default()
    };
    let (base, srv) = spawn_mock_oauth_server(mock).await;
    env.set("OAUTH_TOKEN_URL", Some(&format!("{base}/token")));
    env.set("DRIVE_API_BASE_URL", Some(&format!("{base}/drive/v3")));
    let tmp = TempDirGuard::new("drive-api-off");
    write_colab_oauth_config(tmp.path());
    let state = state_with_accounts(
        tmp.path(),
        &[("a", "alice@example.com")],
        AppConfig::default(),
    );
    let err = run_drive_oauth_setup_with_opener(&state, Duration::from_secs(3), |url| {
        spawn_loopback_callback(url, None);
        Ok(())
    })
    .await
    .unwrap_err();
    assert_eq!(err, "Drive API disabled (403)");
    assert!(!state.active_drive_credentials_path().await.exists());
    srv.abort();
}
