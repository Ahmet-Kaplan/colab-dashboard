//! Deterministic mocked tests for Drive UX (issue #13):
//! - Bounded session/account-specific `credentials-propagation` (`dryrun=true`) auto-resume
//! - Explicit manual fallback for unsupported CLI / missing endpoint / non-200
//! - Selected account & session endpoint matching during polling
//! - Cancel and timeout abort polling without ever treating timers as approval
//! - No duplicate confirmation when auto-resume races with manual confirm

use super::*;
use crate::accounts::{AccountRecord, AccountsStore, AuthorizedUserCredentials};
use crate::config::AppConfig;
use axum::extract::{Query, State as AxumState};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::Router;
use chrono::{Duration as ChronoDuration, Utc};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::net::TcpListener;

const MOCK_ACCESS_TOKEN: &str = "ya29.mock-drive-probe-secret-token";
const MOCK_XSRF_TOKEN: &str = "xsrf-mock-colab-secret-token";
const MOCK_ENDPOINT: &str = "m-s-mock-endpoint-13";
const MOCK_SESSION: &str = "colabdash-qwen-vl";

struct MockPropagationState {
    mode: tokio::sync::RwLock<MockPropagationMode>,
    get_count: AtomicUsize,
    post_count: AtomicUsize,
    saw_valid_post: tokio::sync::Mutex<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MockPropagationMode {
    Pending,
    Approved,
    Unsupported404,
}

async fn start_mock_propagation_server(
    initial: MockPropagationMode,
) -> (String, Arc<MockPropagationState>, tokio::task::JoinHandle<()>) {
    let shared = Arc::new(MockPropagationState {
        mode: tokio::sync::RwLock::new(initial),
        get_count: AtomicUsize::new(0),
        post_count: AtomicUsize::new(0),
        saw_valid_post: tokio::sync::Mutex::new(false),
    });

    let app = Router::new()
        .route(
            "/tun/m/credentials-propagation/:endpoint",
            get(mock_prop_get).post(mock_prop_post),
        )
        .with_state(Arc::clone(&shared));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), shared, handle)
}

async fn mock_prop_get(
    AxumState(st): AxumState<Arc<MockPropagationState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> (StatusCode, String) {
    st.get_count.fetch_add(1, Ordering::SeqCst);
    assert_eq!(q.get("authtype").map(String::as_str), Some("dfs_ephemeral"));
    assert_eq!(q.get("dryrun").map(String::as_str), Some("true"));
    assert_eq!(q.get("record").map(String::as_str), Some("false"));
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert_eq!(auth, format!("Bearer {MOCK_ACCESS_TOKEN}"));

    match *st.mode.read().await {
        MockPropagationMode::Unsupported404 => (StatusCode::NOT_FOUND, "not found".to_string()),
        _ => (
            StatusCode::OK,
            format!(")]}}'\n{{\"token\":\"{MOCK_XSRF_TOKEN}\"}}"),
        ),
    }
}

async fn mock_prop_post(
    AxumState(st): AxumState<Arc<MockPropagationState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: String,
) -> (StatusCode, String) {
    st.post_count.fetch_add(1, Ordering::SeqCst);
    assert_eq!(q.get("authtype").map(String::as_str), Some("dfs_ephemeral"));
    assert_eq!(q.get("dryrun").map(String::as_str), Some("true"));
    assert_eq!(q.get("record").map(String::as_str), Some("false"));
    let xsrf = headers
        .get("x-goog-colab-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert_eq!(xsrf, MOCK_XSRF_TOKEN);
    assert!(body.contains("name=\"file_id\"") && body.contains("empty.ipynb"));
    *st.saw_valid_post.lock().await = true;

    match *st.mode.read().await {
        MockPropagationMode::Pending => (
            StatusCode::OK,
            ")]}'\n{\"success\":false,\"unauthorized_redirect_uri\":\"https://accounts.google.com/o/oauth2/auth?mock=1\"}".to_string(),
        ),
        MockPropagationMode::Approved => (StatusCode::OK, ")]}'\n{\"success\":true}".to_string()),
        MockPropagationMode::Unsupported404 => (StatusCode::NOT_FOUND, "not found".to_string()),
    }
}

fn setup_test_account_state(
    sessions_json: Option<&str>,
) -> (PathBuf, Arc<AppState>, String, PathBuf) {
    let root = std::env::temp_dir().join(format!("cd-drive-ux-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let mut store = AccountsStore::load_from_dir(root.clone());
    let acct = AccountRecord {
        id: "acc_test".to_string(),
        email: "tester@example.com".to_string(),
        label: "Tester".to_string(),
        added_at: Utc::now().to_rfc3339(),
        reauth_required: false,
        last_usage: None,
    };
    store.accounts.push(acct);
    store.active_account_id = Some("acc_test".to_string());
    let expiry = (Utc::now() + ChronoDuration::hours(1)).to_rfc3339();
    store
        .write_authorized_user(
            "acc_test",
            &AuthorizedUserCredentials {
                cred_type: "authorized_user".to_string(),
                client_id: "mock-client".to_string(),
                client_secret: "mock-secret".to_string(),
                refresh_token: "mock-refresh".to_string(),
                token_uri: Some("http://127.0.0.1:1/token".to_string()),
                token: Some(MOCK_ACCESS_TOKEN.to_string()),
                expiry: Some(expiry),
                scopes: None,
                account: None,
                universe_domain: None,
            },
        )
        .unwrap();
    let sessions_path = store.sessions_path("acc_test").unwrap();
    if let Some(raw) = sessions_json {
        std::fs::write(&sessions_path, raw).unwrap();
    }
    let cfg = AppConfig {
        use_drive_cache: true,
        drive_cache_path: "/content/drive/MyDrive/colab-dashboard-cache".to_string(),
        ..Default::default()
    };
    let state = AppState::new_with_accounts(cfg, store);
    (root, state, "acc_test".to_string(), sessions_path)
}

fn mock_drivemount_python_cmd(enter_count_file: &Path) -> Command {
    let py = format!(
        r#"
import sys
print('\n[colab] REQUIRED: Google Drive Authorization needed.\nPlease visit:\n\nhttps://accounts.google.com/o/oauth2/auth?mock=13\n', flush=True)
sys.stdout.write('Press Enter after you have granted access... ')
sys.stdout.flush()
lines = sys.stdin.readlines()
with open({path:?}, 'w') as f:
    f.write(str(len(lines)))
sys.exit(0 if len(lines) == 1 and lines[0] == '\n' else 3)
"#,
        path = enter_count_file.display().to_string()
    );
    let mut cmd = Command::new("python3");
    cmd.args(["-c", &py]);
    cmd
}

#[tokio::test]
async fn dry_run_probe_auto_resumes_only_after_affirmative_approval_and_prevents_duplicate_confirm() {
    let sessions = format!(
        r#"{{"{MOCK_SESSION}": {{"name": "{MOCK_SESSION}", "endpoint": "{MOCK_ENDPOINT}", "url": "https://mock", "token": "t"}}}}"#
    );
    let (root, state, account_id, sessions_path) = setup_test_account_state(Some(&sessions));
    let (base_url, mock_srv, srv_handle) =
        start_mock_propagation_server(MockPropagationMode::Pending).await;

    let enter_file = root.join("enter_count.txt");
    let cmd = mock_drivemount_python_cmd(&enter_file);

    let (ready_tx, ready_rx) = oneshot::channel::<DriveConnectionState>();
    let st = Arc::clone(&state);
    let probe_ctx = DriveAuthAutoProbeContext {
        account_id,
        session_name: MOCK_SESSION.to_string(),
        sessions_path,
        api_base_url: base_url,
        poll_interval: Duration::from_millis(30),
    };
    let mount_handle = tokio::spawn(async move {
        let _guard = st.drive_mount_lock.lock().await;
        let mut opt_tx = Some(ready_tx);
        let res = run_drivemount_with_cmd_and_probe(
            &st,
            Some(ServiceId::QwenVl),
            cmd,
            "/content/drive/MyDrive/colab-dashboard-cache",
            &mut opt_tx,
            DriveMountTimeouts {
                pre_auth: Duration::from_secs(5),
                auth_wait: Duration::from_secs(5),
                post_auth: Duration::from_secs(5),
            },
            Some(probe_ctx),
        )
        .await;
        if matches!(res, Ok((true, _))) {
            st.set_drive_state(DriveStatus::Mounted, None, None, None)
                .await;
        }
        res
    });

    let auth_snap = timeout(Duration::from_secs(5), ready_rx)
        .await
        .expect("should reach AuthRequired")
        .unwrap();
    assert_eq!(auth_snap.drive_status, DriveStatus::AuthRequired);
    assert_eq!(
        auth_snap.drive_auth_auto_detect,
        Some(DriveAuthAutoDetect::Checking)
    );

    // Wait for at least 2 Pending dry-run polls: must NOT auto-resume on a timer!
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while mock_srv.post_count.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(mock_srv.post_count.load(Ordering::SeqCst) >= 2);
    assert_eq!(
        state.get_drive_state().await.drive_status,
        DriveStatus::AuthRequired,
        "must remain waiting while dryrun=true reports pending"
    );

    // Simulate user approving Google Drive consent in browser.
    *mock_srv.mode.write().await = MockPropagationMode::Approved;

    let (ok, _tail) = timeout(Duration::from_secs(5), mount_handle)
        .await
        .expect("auto-resume should finish promptly after approval")
        .unwrap()
        .unwrap();
    assert!(ok);
    assert!(*mock_srv.saw_valid_post.lock().await);
    assert_eq!(std::fs::read_to_string(&enter_file).unwrap().trim(), "1");
    assert_eq!(
        state.get_drive_state().await.drive_status,
        DriveStatus::Mounted
    );
    assert_eq!(state.get_drive_state().await.drive_auth_auto_detect, None);

    // Late manual confirm after auto-resume is idempotent (no error, no duplicate Enter).
    let late_confirm = confirm_drive_auth(&state)
        .await
        .expect("late confirm after auto-resume should be idempotent");
    assert_eq!(late_confirm.drive_status, DriveStatus::Mounted);

    // Never expose bearer or XSRF tokens in logs.
    let logs = state.get_logs(None, Some(200)).await;
    for entry in &logs {
        assert!(!entry.message.contains(MOCK_ACCESS_TOKEN), "{entry:?}");
        assert!(!entry.message.contains(MOCK_XSRF_TOKEN), "{entry:?}");
    }

    srv_handle.abort();
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn unsupported_cli_or_404_falls_back_to_manual_confirmation() {
    // Case 1: sessions.json without endpoint -> immediate ManualOnly, manual confirm works.
    let (root1, state1, account_id1, sessions_path1) =
        setup_test_account_state(Some(r#"{"other": {"name": "other"}}"#));
    let enter_file1 = root1.join("enter1.txt");
    let cmd1 = mock_drivemount_python_cmd(&enter_file1);
    let (ready_tx1, ready_rx1) = oneshot::channel::<DriveConnectionState>();
    let st1 = Arc::clone(&state1);
    let probe_ctx1 = DriveAuthAutoProbeContext {
        account_id: account_id1,
        session_name: MOCK_SESSION.to_string(),
        sessions_path: sessions_path1,
        api_base_url: "http://127.0.0.1:1".to_string(),
        poll_interval: Duration::from_millis(20),
    };
    let h1 = tokio::spawn(async move {
        let _guard = st1.drive_mount_lock.lock().await;
        let mut opt_tx = Some(ready_tx1);
        let res = run_drivemount_with_cmd_and_probe(
            &st1,
            Some(ServiceId::QwenVl),
            cmd1,
            "/content/drive/MyDrive/colab-dashboard-cache",
            &mut opt_tx,
            DriveMountTimeouts {
                pre_auth: Duration::from_secs(5),
                auth_wait: Duration::from_secs(5),
                post_auth: Duration::from_secs(5),
            },
            Some(probe_ctx1),
        )
        .await;
        if matches!(res, Ok((true, _))) {
            st1.set_drive_state(DriveStatus::Mounted, None, None, None)
                .await;
        }
        res
    });
    let snap1 = timeout(Duration::from_secs(5), ready_rx1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        snap1.drive_auth_auto_detect,
        Some(DriveAuthAutoDetect::ManualOnly)
    );
    let confirmed1 = confirm_drive_auth(&state1).await.unwrap();
    assert_eq!(confirmed1.drive_status, DriveStatus::Mounted);
    assert!(h1.await.unwrap().unwrap().0);
    let _ = std::fs::remove_dir_all(&root1);

    // Case 2: HTTP 404 on dry-run -> transitions Checking -> ManualOnly and stops polling.
    let sessions = format!(
        r#"{{"{MOCK_SESSION}": {{"name": "{MOCK_SESSION}", "endpoint": "{MOCK_ENDPOINT}"}}}}"#
    );
    let (root2, state2, account_id2, sessions_path2) = setup_test_account_state(Some(&sessions));
    let (base_url, mock_srv, srv_handle) =
        start_mock_propagation_server(MockPropagationMode::Unsupported404).await;
    let enter_file2 = root2.join("enter2.txt");
    let cmd2 = mock_drivemount_python_cmd(&enter_file2);
    let (ready_tx2, ready_rx2) = oneshot::channel::<DriveConnectionState>();
    let st2 = Arc::clone(&state2);
    let probe_ctx2 = DriveAuthAutoProbeContext {
        account_id: account_id2,
        session_name: MOCK_SESSION.to_string(),
        sessions_path: sessions_path2,
        api_base_url: base_url,
        poll_interval: Duration::from_millis(25),
    };
    let h2 = tokio::spawn(async move {
        let _guard = st2.drive_mount_lock.lock().await;
        let mut opt_tx = Some(ready_tx2);
        let res = run_drivemount_with_cmd_and_probe(
            &st2,
            Some(ServiceId::QwenVl),
            cmd2,
            "/content/drive/MyDrive/colab-dashboard-cache",
            &mut opt_tx,
            DriveMountTimeouts {
                pre_auth: Duration::from_secs(5),
                auth_wait: Duration::from_secs(5),
                post_auth: Duration::from_secs(5),
            },
            Some(probe_ctx2),
        )
        .await;
        if matches!(res, Ok((true, _))) {
            st2.set_drive_state(DriveStatus::Mounted, None, None, None)
                .await;
        }
        res
    });
    let _ = timeout(Duration::from_secs(5), ready_rx2).await.unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while state2.get_drive_state().await.drive_auth_auto_detect
        != Some(DriveAuthAutoDetect::ManualOnly)
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        state2.get_drive_state().await.drive_auth_auto_detect,
        Some(DriveAuthAutoDetect::ManualOnly)
    );
    let gets_at_fallback = mock_srv.get_count.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(90)).await;
    assert_eq!(
        mock_srv.get_count.load(Ordering::SeqCst),
        gets_at_fallback,
        "poller must stop after falling back to manual"
    );

    let confirmed2 = confirm_drive_auth(&state2).await.unwrap();
    assert_eq!(confirmed2.drive_status, DriveStatus::Mounted);
    assert!(h2.await.unwrap().unwrap().0);

    srv_handle.abort();
    let _ = std::fs::remove_dir_all(&root2);
}

#[tokio::test]
async fn cancel_and_timeout_abort_dry_run_polling_without_auto_resuming() {
    let sessions = format!(
        r#"{{"{MOCK_SESSION}": {{"name": "{MOCK_SESSION}", "endpoint": "{MOCK_ENDPOINT}"}}}}"#
    );

    // Timeout case: auth_wait expires while dry-run stays Pending -> Error, never resumed.
    let (root1, state1, account_id1, sessions_path1) = setup_test_account_state(Some(&sessions));
    let (base_url1, mock_srv1, srv1) =
        start_mock_propagation_server(MockPropagationMode::Pending).await;
    let enter_file1 = root1.join("enter_timeout.txt");
    let cmd1 = mock_drivemount_python_cmd(&enter_file1);
    let mut opt_tx1 = None;
    let err = run_drivemount_with_cmd_and_probe(
        &state1,
        Some(ServiceId::QwenVl),
        cmd1,
        "/content/drive/MyDrive/colab-dashboard-cache",
        &mut opt_tx1,
        DriveMountTimeouts {
            pre_auth: Duration::from_secs(5),
            auth_wait: Duration::from_millis(250),
            post_auth: Duration::from_secs(5),
        },
        Some(DriveAuthAutoProbeContext {
            account_id: account_id1,
            session_name: MOCK_SESSION.to_string(),
            sessions_path: sessions_path1,
            api_base_url: base_url1,
            poll_interval: Duration::from_millis(40),
        }),
    )
    .await
    .unwrap_err();
    assert!(err.contains("Timed out"), "{err}");
    assert!(!enter_file1.exists(), "timeout must never send Enter");
    assert_eq!(state1.get_drive_state().await.drive_status, DriveStatus::Error);
    let gets_after_timeout = mock_srv1.get_count.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(mock_srv1.get_count.load(Ordering::SeqCst), gets_after_timeout);
    srv1.abort();
    let _ = std::fs::remove_dir_all(&root1);

    // Cancel case: cancelling pending drive auth aborts poller and resets to Configured.
    let (root2, state2, account_id2, sessions_path2) = setup_test_account_state(Some(&sessions));
    let (base_url2, mock_srv2, srv2) =
        start_mock_propagation_server(MockPropagationMode::Pending).await;
    let enter_file2 = root2.join("enter_cancel.txt");
    let cmd2 = mock_drivemount_python_cmd(&enter_file2);
    let (ready_tx2, ready_rx2) = oneshot::channel::<DriveConnectionState>();
    let st2 = Arc::clone(&state2);
    let h2 = tokio::spawn(async move {
        let mut opt_tx = Some(ready_tx2);
        run_drivemount_with_cmd_and_probe(
            &st2,
            Some(ServiceId::QwenVl),
            cmd2,
            "/content/drive/MyDrive/colab-dashboard-cache",
            &mut opt_tx,
            DriveMountTimeouts {
                pre_auth: Duration::from_secs(5),
                auth_wait: Duration::from_secs(5),
                post_auth: Duration::from_secs(5),
            },
            Some(DriveAuthAutoProbeContext {
                account_id: account_id2,
                session_name: MOCK_SESSION.to_string(),
                sessions_path: sessions_path2,
                api_base_url: base_url2,
                poll_interval: Duration::from_millis(30),
            }),
        )
        .await
    });
    let _ = timeout(Duration::from_secs(5), ready_rx2).await.unwrap();
    assert!(state2.cancel_pending_drive_auth().await);
    let err2 = h2.await.unwrap().unwrap_err();
    assert!(err2.contains("cancelled"), "{err2}");
    assert!(!enter_file2.exists(), "cancel must never send Enter");
    assert_eq!(
        state2.get_drive_state().await.drive_status,
        DriveStatus::Configured
    );
    let gets_after_cancel = mock_srv2.get_count.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(mock_srv2.get_count.load(Ordering::SeqCst), gets_after_cancel);
    srv2.abort();
    let _ = std::fs::remove_dir_all(&root2);
}

#[tokio::test]
async fn account_or_session_mismatch_stops_polling_without_auto_resuming() {
    let sessions = format!(
        r#"{{"{MOCK_SESSION}": {{"name": "{MOCK_SESSION}", "endpoint": "{MOCK_ENDPOINT}"}}}}"#
    );

    // Case 1: Active account switches mid-flight -> poller falls back to ManualOnly and
    // must NOT auto-resume even if the server flips to Approved.
    let (root1, state1, account_id1, sessions_path1) = setup_test_account_state(Some(&sessions));
    let (base_url1, mock_srv1, srv1) =
        start_mock_propagation_server(MockPropagationMode::Pending).await;
    let enter_file1 = root1.join("enter_acct_mismatch.txt");
    let cmd1 = mock_drivemount_python_cmd(&enter_file1);
    let (ready_tx1, ready_rx1) = oneshot::channel::<DriveConnectionState>();
    let st1 = Arc::clone(&state1);
    let h1 = tokio::spawn(async move {
        let mut opt_tx = Some(ready_tx1);
        run_drivemount_with_cmd_and_probe(
            &st1,
            Some(ServiceId::QwenVl),
            cmd1,
            "/content/drive/MyDrive/colab-dashboard-cache",
            &mut opt_tx,
            DriveMountTimeouts {
                pre_auth: Duration::from_secs(5),
                auth_wait: Duration::from_secs(5),
                post_auth: Duration::from_secs(5),
            },
            Some(DriveAuthAutoProbeContext {
                account_id: account_id1,
                session_name: MOCK_SESSION.to_string(),
                sessions_path: sessions_path1,
                api_base_url: base_url1,
                poll_interval: Duration::from_millis(25),
            }),
        )
        .await
    });
    let _ = timeout(Duration::from_secs(5), ready_rx1).await.unwrap();
    // Switch active account away from acc_test and flip server to Approved.
    state1.accounts.write().await.active_account_id = Some("acc_other".to_string());
    *mock_srv1.mode.write().await = MockPropagationMode::Approved;

    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while state1.get_drive_state().await.drive_auth_auto_detect
        != Some(DriveAuthAutoDetect::ManualOnly)
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        state1.get_drive_state().await.drive_auth_auto_detect,
        Some(DriveAuthAutoDetect::ManualOnly)
    );
    assert!(!enter_file1.exists(), "account mismatch must never auto-resume");
    assert!(state1.cancel_pending_drive_auth().await);
    let _ = h1.await;
    srv1.abort();
    let _ = std::fs::remove_dir_all(&root1);

    // Case 2: Session endpoint changes mid-flight -> poller falls back to ManualOnly and
    // must NOT auto-resume even if the server flips to Approved.
    let (root2, state2, account_id2, sessions_path2) = setup_test_account_state(Some(&sessions));
    let (base_url2, mock_srv2, srv2) =
        start_mock_propagation_server(MockPropagationMode::Pending).await;
    let enter_file2 = root2.join("enter_sess_mismatch.txt");
    let cmd2 = mock_drivemount_python_cmd(&enter_file2);
    let (ready_tx2, ready_rx2) = oneshot::channel::<DriveConnectionState>();
    let st2 = Arc::clone(&state2);
    let sessions_path2_clone = sessions_path2.clone();
    let h2 = tokio::spawn(async move {
        let mut opt_tx = Some(ready_tx2);
        run_drivemount_with_cmd_and_probe(
            &st2,
            Some(ServiceId::QwenVl),
            cmd2,
            "/content/drive/MyDrive/colab-dashboard-cache",
            &mut opt_tx,
            DriveMountTimeouts {
                pre_auth: Duration::from_secs(5),
                auth_wait: Duration::from_secs(5),
                post_auth: Duration::from_secs(5),
            },
            Some(DriveAuthAutoProbeContext {
                account_id: account_id2,
                session_name: MOCK_SESSION.to_string(),
                sessions_path: sessions_path2_clone,
                api_base_url: base_url2,
                poll_interval: Duration::from_millis(25),
            }),
        )
        .await
    });
    let _ = timeout(Duration::from_secs(5), ready_rx2).await.unwrap();
    // Replace session endpoint in sessions.json and flip server to Approved.
    let replaced = format!(
        r#"{{"{MOCK_SESSION}": {{"name": "{MOCK_SESSION}", "endpoint": "m-s-different-runtime"}}}}"#
    );
    std::fs::write(&sessions_path2, replaced).unwrap();
    *mock_srv2.mode.write().await = MockPropagationMode::Approved;

    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while state2.get_drive_state().await.drive_auth_auto_detect
        != Some(DriveAuthAutoDetect::ManualOnly)
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        state2.get_drive_state().await.drive_auth_auto_detect,
        Some(DriveAuthAutoDetect::ManualOnly)
    );
    assert!(!enter_file2.exists(), "session mismatch must never auto-resume");
    assert!(state2.cancel_pending_drive_auth().await);
    let _ = h2.await;
    srv2.abort();
    let _ = std::fs::remove_dir_all(&root2);
}

#[test]
fn drive_cache_path_validation_blocks_unsafe_targets() {
    assert_eq!(
        drive_cache_remote_subpath("/content/drive/MyDrive/colab-dashboard-cache").unwrap(),
        "colab-dashboard-cache"
    );
    assert_eq!(
        drive_cache_remote_subpath("/content/drive/MyDrive/ai/models/").unwrap(),
        "ai/models"
    );
    assert!(drive_cache_remote_subpath("/content/drive/MyDrive").is_err());
    assert!(drive_cache_remote_subpath("/content/drive/MyDrive/").is_err());
    assert!(drive_cache_remote_subpath("/tmp/cache").is_err());
    assert!(drive_cache_remote_subpath("/content/drive/MyDrive/a/../b").is_err());
    assert!(drive_cache_remote_subpath("/content/drive/MyDrive/gdrive:x").is_err());
}
