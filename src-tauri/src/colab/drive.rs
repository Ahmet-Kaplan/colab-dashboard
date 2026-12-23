use super::backend::list_sessions_for_state;
use super::cli::{
    is_drive_service_cancelled, is_service_cancelled,
    resolve_colab_invoker, run_colab_capture_inner_with_auth_and_pgids,
    wait_for_optional_drive_service_cancel,
};
use super::progress::{
    format_drive_mount_error, parse_drive_check_details, DriveAuthLineParser,
};
use crate::accounts::ColabAccountContext;
use crate::config::ServiceId;
use crate::process::{
    configure_detached_session, kill_child_group, PgidRegistry, ProcessGroupDropGuard,
};
use crate::state::{
    AppState, BootStage, DriveAuthAutoDetect, DriveConnectionState, DriveStatus, LogLevel,
    ServiceStatus,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{oneshot, watch, Mutex};
use tokio::time::timeout;


#[derive(Debug, Clone, Copy)]
pub(crate) struct DriveMountTimeouts {
    pub pre_auth: Duration,
    pub auth_wait: Duration,
    pub post_auth: Duration,
}

impl Default for DriveMountTimeouts {
    fn default() -> Self {
        Self {
            pre_auth: Duration::from_secs(90),
            auth_wait: Duration::from_secs(300),
            post_auth: Duration::from_secs(90),
        }
    }
}

/// Default interval between bounded session-specific `credentials-propagation` dry-run checks
/// while `colab drivemount` waits for the user to finish Google Drive consent in the browser.
const DEFAULT_DRIVE_AUTH_POLL_INTERVAL: Duration = Duration::from_millis(2500);
/// Stop auto-polling and fall back to explicit manual confirmation after this many consecutive
/// transient network/server errors.
const MAX_CONSECUTIVE_DRIVE_AUTH_PROBE_ERRORS: usize = 4;
const CREDENTIALS_PROPAGATION_BOUNDARY: &str = "colabdash-dryrun-boundary";

#[derive(Debug, Clone)]
pub(crate) struct DriveAuthAutoProbeContext {
    pub account_id: String,
    pub session_name: String,
    pub sessions_path: PathBuf,
    pub api_base_url: String,
    pub poll_interval: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DriveAuthProbeOutcome {
    /// Google confirmed `credentials-propagation` (`dryrun=true`) succeeded for this
    /// session and account: safe to resume `colab drivemount` automatically.
    Approved,
    /// Still awaiting explicit Google consent in the browser.
    Pending,
    /// Transient network/server glitch; retry up to a small bound before falling back
    /// to manual confirmation.
    TransientError,
    /// Auto-detection cannot verify this CLI/account/session; stop polling and rely on
    /// explicit manual confirmation.
    Unsupported,
}

/// Parses the JSON object from a Colab `credentials-propagation` response.
/// Successful responses carry an XSSI prefix line (`)]}'\n{...}`); matches `colab-cli`'s
/// `_parse_propagation_response` without ever logging raw body contents.
pub(crate) fn parse_propagation_json(body: &str) -> Option<serde_json::Value> {
    let stripped = crate::accounts::strip_xssi_prefix(body);
    let candidates = [
        stripped,
        body,
        body.split_once('\n').map(|(_, rest)| rest).unwrap_or(""),
        body.rsplit_once('\n').map(|(_, rest)| rest).unwrap_or(""),
    ];
    for candidate in candidates {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if val.is_object() {
                return Some(val);
            }
        }
    }
    None
}

async fn load_session_endpoint(sessions_path: &Path, session_name: &str) -> Option<String> {
    let raw = tokio::fs::read_to_string(sessions_path).await.ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let entry = parsed
        .as_object()
        .and_then(|m| m.get(session_name))
        .or_else(|| {
            parsed.as_array().and_then(|arr| {
                arr.iter()
                    .find(|v| v.get("name").and_then(|n| n.as_str()) == Some(session_name))
            })
        })?;
    entry
        .get("endpoint")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Performs one read-only `credentials-propagation` (`dryrun=true`, `record=false`,
/// `authtype=dfs_ephemeral`) check for `endpoint` using the active account's existing
/// authenticated OAuth2 context. Never grants consent and never logs credentials.
pub(crate) async fn probe_drive_credentials_propagation(
    state: &Arc<AppState>,
    account_id: &str,
    api_base_url: &str,
    endpoint: &str,
) -> DriveAuthProbeOutcome {
    let base = api_base_url.trim_end_matches('/');
    let url = format!("{base}/tun/m/credentials-propagation/{endpoint}");
    const QUERY: &[(&str, &str)] = &[
        ("authuser", "0"),
        ("authtype", "dfs_ephemeral"),
        ("version", "2"),
        ("dryrun", "true"),
        ("propagate", "true"),
        ("record", "false"),
    ];

    let mut access_token =
        match crate::accounts::ensure_valid_access_token(state, account_id, false).await {
            Ok(t) => t,
            Err(err) => {
                return if crate::accounts::is_reauth_error(&err) {
                    DriveAuthProbeOutcome::Unsupported
                } else {
                    DriveAuthProbeOutcome::TransientError
                };
            }
        };

    let mut xsrf_token: Option<String> = None;
    for attempt in 0..2 {
        let resp = match state
            .http_client
            .get(&url)
            .query(QUERY)
            .timeout(Duration::from_secs(10))
            .bearer_auth(&access_token)
            .header("Accept", "application/json")
            .header("X-Colab-Client-Agent", "colab-cli")
            .send()
            .await
        {
            Ok(r) => r,
            Err(_) => return DriveAuthProbeOutcome::TransientError,
        };
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
            match crate::accounts::ensure_valid_access_token(state, account_id, true).await {
                Ok(t) => {
                    access_token = t;
                    continue;
                }
                Err(err) => {
                    return if crate::accounts::is_reauth_error(&err) {
                        DriveAuthProbeOutcome::Unsupported
                    } else {
                        DriveAuthProbeOutcome::TransientError
                    };
                }
            }
        }
        if status.is_server_error()
            || status == reqwest::StatusCode::TOO_MANY_REQUESTS
            || status == reqwest::StatusCode::REQUEST_TIMEOUT
        {
            return DriveAuthProbeOutcome::TransientError;
        }
        if !status.is_success() {
            return DriveAuthProbeOutcome::Unsupported;
        }
        let body = resp.text().await.unwrap_or_default();
        let Some(data) = parse_propagation_json(&body) else {
            return DriveAuthProbeOutcome::Unsupported;
        };
        xsrf_token = data
            .get("token")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        break;
    }

    let Some(xsrf_token) = xsrf_token else {
        return DriveAuthProbeOutcome::Unsupported;
    };

    let multipart_body = format!(
        "--{b}\r\nContent-Disposition: form-data; name=\"file_id\"\r\n\r\nempty.ipynb\r\n--{b}--\r\n",
        b = CREDENTIALS_PROPAGATION_BOUNDARY
    );
    let content_type = format!("multipart/form-data; boundary={CREDENTIALS_PROPAGATION_BOUNDARY}");

    let post_resp = match state
        .http_client
        .post(&url)
        .query(QUERY)
        .timeout(Duration::from_secs(10))
        .bearer_auth(&access_token)
        .header("x-goog-colab-token", &xsrf_token)
        .header("X-Colab-Client-Agent", "colab-cli")
        .header("Content-Type", content_type)
        .body(multipart_body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => return DriveAuthProbeOutcome::TransientError,
    };
    let post_status = post_resp.status();
    if post_status.is_server_error()
        || post_status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || post_status == reqwest::StatusCode::REQUEST_TIMEOUT
        || post_status == reqwest::StatusCode::UNAUTHORIZED
    {
        return DriveAuthProbeOutcome::TransientError;
    }
    if !post_status.is_success() {
        return DriveAuthProbeOutcome::Unsupported;
    }
    let post_body = post_resp.text().await.unwrap_or_default();
    let Some(data) = parse_propagation_json(&post_body) else {
        return DriveAuthProbeOutcome::Unsupported;
    };

    if data.get("success").and_then(|v| v.as_bool()) == Some(true) {
        return DriveAuthProbeOutcome::Approved;
    }
    let has_redirect = data
        .get("unauthorized_redirect_uri")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if has_redirect || data.get("success").and_then(|v| v.as_bool()) == Some(false) {
        DriveAuthProbeOutcome::Pending
    } else {
        DriveAuthProbeOutcome::Unsupported
    }
}

async fn wait_for_auto_resume(rx: &mut Option<oneshot::Receiver<()>>) {
    match rx {
        Some(r) => {
            if r.await.is_ok() {
                return;
            }
            // Poller fell back to manual confirmation and dropped the sender;
            // remain pending so manual confirm / cancel / timeout / child exit drive completion.
            *rx = None;
            std::future::pending::<()>().await;
        }
        None => std::future::pending::<()>().await,
    }
}

async fn collect_stream_tail(
    stderr_tail: &Arc<Mutex<Vec<String>>>,
    stdout_tail: &Arc<Mutex<Vec<String>>>,
) -> String {
    let err = stderr_tail.lock().await;
    if !err.is_empty() {
        return err.join(" | ");
    }
    let out = stdout_tail.lock().await;
    out.join(" | ")
}

pub async fn verify_drive_mounted(session_name: &str) -> Result<bool, String> {
    verify_drive_mounted_with_cancel(session_name, None, None, None).await
}

pub(super) async fn verify_drive_mounted_with_cancel(
    session_name: &str,
    cancel_ctx: Option<(&Arc<AppState>, ServiceId, watch::Receiver<u64>, bool)>,
    auth: Option<&ColabAccountContext>,
    pgid_registry: Option<PgidRegistry>,
) -> Result<bool, String> {
    let state_ref = cancel_ctx.as_ref().map(|(st, _, _, _)| Arc::clone(*st));
    let cache_path = if let Some(st) = &state_ref {
        st.config.read().await.drive_cache_path.clone()
    } else {
        "/content/drive/MyDrive/colab-dashboard-cache".to_string()
    };
    let escaped_cache = cache_path.replace('\\', "\\\\").replace('\'', "\\'");
    let script = format!(
        "import json, os, shutil, subprocess\n\
         mounted = (os.path.ismount('/content/drive') or os.path.ismount('/content/drive/MyDrive')) and os.path.isdir('/content/drive/MyDrive')\n\
         out = {{'mounted': bool(mounted)}}\n\
         if mounted:\n\
         \ttry:\n\
         \t\tu = shutil.disk_usage('/content/drive/MyDrive')\n\
         \t\tif u.total > 0:\n\
         \t\t\tout['used_gb'] = round(u.used / (1024**3), 2)\n\
         \t\t\tout['total_gb'] = round(u.total / (1024**3), 2)\n\
         \texcept Exception:\n\
         \t\tpass\n\
         \tcache_dir = '{escaped_cache}'\n\
         \tif os.path.isdir(cache_dir):\n\
         \t\ttry:\n\
         \t\t\tr = subprocess.run(['du', '-sb', cache_dir], capture_output=True, text=True, timeout=4)\n\
         \t\t\tif r.returncode == 0 and r.stdout.strip():\n\
         \t\t\t\tout['cache_used_gb'] = round(int(r.stdout.split()[0]) / (1024**3), 2)\n\
         \t\texcept Exception:\n\
         \t\t\tpass\n\
         print('__COLAB_DRIVE_CHECK__' + json.dumps(out))\n"
    );
    let (ok, stdout, stderr) = run_colab_capture_inner_with_auth_and_pgids(
        &["exec", "-s", session_name, "--timeout", "15"],
        Some(script.as_bytes()),
        20,
        cancel_ctx,
        auth,
        pgid_registry,
    )
    .await?;
    if !ok && !stdout.contains("__COLAB_DRIVE_CHECK__") {
        let detail = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        return Err(format!("`colab exec` Drive check failed: {detail}"));
    }
    let details = parse_drive_check_details(&stdout)?;
    if details.mounted {
        if let Some(st) = &state_ref {
            if details.used_gb.is_some()
                || details.total_gb.is_some()
                || details.cache_used_gb.is_some()
            {
                st.set_drive_storage(details.used_gb, details.total_gb, details.cache_used_gb)
                    .await;
            }
        }
    }
    Ok(details.mounted)
}

async fn is_drive_disabled(state: &Arc<AppState>) -> bool {
    !state.config.read().await.use_drive_cache
        || state.get_drive_state().await.drive_status == DriveStatus::Disabled
}

pub(super) async fn ensure_drive_idle_state(state: &Arc<AppState>) -> DriveConnectionState {
    let target = state.idle_drive_status().await;
    let current = state.get_drive_state().await;
    if current.drive_status == target
        && current.drive_auth_url.is_none()
        && current.drive_error.is_none()
    {
        current
    } else {
        state.set_drive_state(target, None, None, None).await
    }
}

#[cfg(test)]
pub(crate) async fn run_drivemount_with_cmd(
    state: &Arc<AppState>,
    service: Option<ServiceId>,
    cmd: Command,
    drive_cache_path: &str,
    on_initial_outcome: &mut Option<oneshot::Sender<DriveConnectionState>>,
    timeouts: DriveMountTimeouts,
) -> Result<(bool, String), String> {
    run_drivemount_with_cmd_and_probe(
        state,
        service,
        cmd,
        drive_cache_path,
        on_initial_outcome,
        timeouts,
        None,
    )
    .await
}

#[cfg(test)]
pub(crate) async fn run_drivemount_with_cmd_and_probe(
    state: &Arc<AppState>,
    service: Option<ServiceId>,
    cmd: Command,
    drive_cache_path: &str,
    on_initial_outcome: &mut Option<oneshot::Sender<DriveConnectionState>>,
    timeouts: DriveMountTimeouts,
    auto_probe_ctx: Option<DriveAuthAutoProbeContext>,
) -> Result<(bool, String), String> {
    let cancel_rx = service.map(|svc| state.subscribe_service_cancel(svc));
    let started_active = match service {
        Some(svc) => !is_service_cancelled(state, svc).await,
        None => false,
    };
    run_drivemount_with_cmd_with_cancel(DriveMountRunParams {
        state,
        service,
        cmd,
        drive_cache_path,
        on_initial_outcome,
        timeouts,
        cancel_rx,
        started_active,
        auto_probe_ctx,
    })
    .await
}

struct DriveMountRunParams<'a> {
    state: &'a Arc<AppState>,
    service: Option<ServiceId>,
    cmd: Command,
    drive_cache_path: &'a str,
    on_initial_outcome: &'a mut Option<oneshot::Sender<DriveConnectionState>>,
    timeouts: DriveMountTimeouts,
    cancel_rx: Option<watch::Receiver<u64>>,
    started_active: bool,
    auto_probe_ctx: Option<DriveAuthAutoProbeContext>,
}

async fn run_drivemount_with_cmd_with_cancel(
    params: DriveMountRunParams<'_>,
) -> Result<(bool, String), String> {
    let DriveMountRunParams {
        state,
        service,
        mut cmd,
        drive_cache_path: _drive_cache_path,
        on_initial_outcome,
        timeouts,
        mut cancel_rx,
        started_active,
        auto_probe_ctx,
    } = params;
    if is_drive_service_cancelled(state, service, cancel_rx.as_ref(), started_active).await {
        let snap = ensure_drive_idle_state(state).await;
        if let Some(tx) = on_initial_outcome.take() {
            let _ = tx.send(snap);
        }
        return Err("Startup cancelled by user".to_string());
    }

    let started_enabled = state.config.read().await.use_drive_cache;
    configure_detached_session(&mut cmd);
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn `colab drivemount`: {e}"))?;
    let pid = child.id();
    let mut guard = ProcessGroupDropGuard::new_tracked(pid, Arc::clone(&state.child_pgids));

    let mut stdin_opt = child.stdin.take();
    let stderr_tail = Arc::new(Mutex::new(Vec::<String>::new()));
    let stdout_tail = Arc::new(Mutex::new(Vec::<String>::new()));
    let (url_tx, mut url_rx) = oneshot::channel::<String>();

    let stdout_task = child.stdout.take().map(|out| {
        let st = Arc::clone(state);
        let tail_ref = Arc::clone(&stdout_tail);
        let mut url_sender = Some(url_tx);
        tokio::spawn(async move {
            let mut parser = DriveAuthLineParser::default();
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    let url = parser.feed_line(trimmed);
                    let trimmed = if url.is_some() { "[Drive authorization URL]" } else { trimmed };
                    st.push_log(service, LogLevel::Info, trimmed).await;
                    {
                        let mut buf = tail_ref.lock().await;
                        if buf.len() >= 10 {
                            buf.remove(0);
                        }
                        buf.push(trimmed.to_string());
                    }
                    if let Some(url) = url {
                        if let Some(tx) = url_sender.take() {
                            let _ = tx.send(url);
                        }
                    }
                }
            }
        })
    });

    let stderr_task = child.stderr.take().map(|err| {
        let st = Arc::clone(state);
        let tail_ref = Arc::clone(&stderr_tail);
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    st.push_log(service, LogLevel::Warn, trimmed).await;
                    let mut buf = tail_ref.lock().await;
                    if buf.len() >= 10 {
                        buf.remove(0);
                    }
                    buf.push(trimmed.to_string());
                }
            }
        })
    });

    let pre_auth_sleep = tokio::time::sleep(timeouts.pre_auth);
    tokio::pin!(pre_auth_sleep);

    let detected_url: Option<String> = tokio::select! {
        url_res = &mut url_rx => {
            url_res.ok()
        }
        wait_res = child.wait() => {
            guard.disarm();
            if let Some(t) = stdout_task {
                let _ = timeout(Duration::from_secs(2), t).await;
            }
            if let Some(t) = stderr_task {
                let _ = timeout(Duration::from_secs(2), t).await;
            }
            let tail = collect_stream_tail(&stderr_tail, &stdout_tail).await;
            return match wait_res {
                Ok(status) => Ok((status.success(), tail)),
                Err(e) => Err(format!("Failed waiting for `colab drivemount`: {e}")),
            };
        }
        _ = &mut pre_auth_sleep => {
            kill_child_group(&mut child, pid).await;
            guard.disarm();
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            let msg = format!(
                "`colab drivemount` timed out after {}s",
                timeouts.pre_auth.as_secs()
            );
            let snap = if started_enabled && is_drive_disabled(state).await {
                ensure_drive_idle_state(state).await
            } else {
                state
                    .set_drive_state(DriveStatus::Error, None, Some(msg.clone()), None)
                    .await
            };
            if let Some(tx) = on_initial_outcome.take() {
                let _ = tx.send(snap);
            }
            return Err(msg);
        }
        _ = wait_for_optional_drive_service_cancel(&mut cancel_rx, state, service, started_active) => {
            kill_child_group(&mut child, pid).await;
            guard.disarm();
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            let snap = ensure_drive_idle_state(state).await;
            if let Some(tx) = on_initial_outcome.take() {
                let _ = tx.send(snap);
            }
            return Err("Startup cancelled by user".to_string());
        }
    };

    if let Some(auth_url) = detected_url {
        let svc_cancelled =
            is_drive_service_cancelled(state, service, cancel_rx.as_ref(), started_active).await;
        if svc_cancelled || (started_enabled && is_drive_disabled(state).await) {
            kill_child_group(&mut child, pid).await;
            guard.disarm();
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            let snap = ensure_drive_idle_state(state).await;
            if let Some(tx) = on_initial_outcome.take() {
                let _ = tx.send(snap);
            }
            return Err(if svc_cancelled {
                "Startup cancelled by user".to_string()
            } else {
                "Google Drive authorization cancelled".to_string()
            });
        }

        let (confirm_tx, confirm_rx) = oneshot::channel::<bool>();
        state.register_pending_drive_auth(service, confirm_tx).await;

        let svc_cancelled_after_reg =
            is_drive_service_cancelled(state, service, cancel_rx.as_ref(), started_active).await;
        if svc_cancelled_after_reg || (started_enabled && is_drive_disabled(state).await) {
            let _ = state.take_pending_drive_auth().await;
            kill_child_group(&mut child, pid).await;
            guard.disarm();
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            let snap = ensure_drive_idle_state(state).await;
            if let Some(tx) = on_initial_outcome.take() {
                let _ = tx.send(snap);
            }
            return Err(if svc_cancelled_after_reg {
                "Startup cancelled by user".to_string()
            } else {
                "Google Drive authorization cancelled".to_string()
            });
        }

        let resolved_probe = match auto_probe_ctx {
            Some(ctx) => load_session_endpoint(&ctx.sessions_path, &ctx.session_name)
                .await
                .map(|endpoint| (ctx, endpoint)),
            None => None,
        };
        let initial_auto_detect = if resolved_probe.is_some() {
            DriveAuthAutoDetect::Checking
        } else {
            DriveAuthAutoDetect::ManualOnly
        };

        let _ = state
            .set_drive_state(
                DriveStatus::AuthRequired,
                Some(auth_url.clone()),
                None,
                None,
            )
            .await;
        let snap = state
            .set_drive_auth_auto_detect(Some(initial_auto_detect))
            .await;
        crate::notifications::send_system_notification(
            state,
            crate::notifications::NotificationEvent::DriveAuthRequired { service },
        )
        .await;
        if let Some(svc) = service {
            state
                .set_boot_stage(
                    svc,
                    BootStage::MountingDrive,
                    Some(10.0),
                    Some("Waiting for Google Drive authorization...".to_string()),
                    None,
                )
                .await;
        }
        state
            .push_log(
                service,
                LogLevel::Info,
                if initial_auto_detect == DriveAuthAutoDetect::Checking {
                    "Waiting for Google Drive authorization (checking automatically; manual confirm also available)."
                } else {
                    "Confirm Google Drive authorization in the dashboard."
                },
            )
            .await;
        if let Some(tx) = on_initial_outcome.take() {
            let _ = tx.send(snap);
        }

        let (mut auto_resume_rx, auto_probe_task) = match resolved_probe {
            Some((ctx, endpoint)) => {
                let (auto_tx, auto_rx) = oneshot::channel::<()>();
                let st = Arc::clone(state);
                let auth_wait = timeouts.auth_wait;
                let poll_interval = ctx.poll_interval.max(Duration::from_millis(10));
                let max_polls = ((auth_wait.as_millis() / poll_interval.as_millis()) as usize)
                    .clamp(1, 300);
                let task = tokio::spawn(async move {
                    let mut consecutive_errors = 0usize;
                    for _ in 0..max_polls {
                        tokio::time::sleep(poll_interval).await;
                        // Verify the selected account, session endpoint, and AuthRequired state
                        // still match what initiated this drivemount before polling.
                        if st.get_drive_state().await.drive_status != DriveStatus::AuthRequired {
                            return;
                        }
                        if st.active_account_id().await.as_deref()
                            != Some(ctx.account_id.as_str())
                        {
                            st.set_drive_auth_auto_detect(Some(DriveAuthAutoDetect::ManualOnly))
                                .await;
                            return;
                        }
                        if load_session_endpoint(&ctx.sessions_path, &ctx.session_name)
                            .await
                            .as_deref()
                            != Some(endpoint.as_str())
                        {
                            st.set_drive_auth_auto_detect(Some(DriveAuthAutoDetect::ManualOnly))
                                .await;
                            return;
                        }
                        match probe_drive_credentials_propagation(
                            &st,
                            &ctx.account_id,
                            &ctx.api_base_url,
                            &endpoint,
                        )
                        .await
                        {
                            DriveAuthProbeOutcome::Approved => {
                                // Re-verify selected account and session endpoint right before resuming.
                                if st.active_account_id().await.as_deref()
                                    == Some(ctx.account_id.as_str())
                                    && load_session_endpoint(
                                        &ctx.sessions_path,
                                        &ctx.session_name,
                                    )
                                    .await
                                    .as_deref()
                                        == Some(endpoint.as_str())
                                {
                                    let _ = auto_tx.send(());
                                } else {
                                    st.set_drive_auth_auto_detect(Some(
                                        DriveAuthAutoDetect::ManualOnly,
                                    ))
                                    .await;
                                }
                                return;
                            }
                            DriveAuthProbeOutcome::Pending => {
                                consecutive_errors = 0;
                            }
                            DriveAuthProbeOutcome::TransientError => {
                                consecutive_errors += 1;
                                if consecutive_errors >= MAX_CONSECUTIVE_DRIVE_AUTH_PROBE_ERRORS {
                                    st.push_log(
                                        service,
                                        LogLevel::Info,
                                        "Automatic Drive approval check paused after repeated errors; click Confirm after approving in your browser.",
                                    )
                                    .await;
                                    st.set_drive_auth_auto_detect(Some(
                                        DriveAuthAutoDetect::ManualOnly,
                                    ))
                                    .await;
                                    return;
                                }
                            }
                            DriveAuthProbeOutcome::Unsupported => {
                                st.push_log(
                                    service,
                                    LogLevel::Info,
                                    "Automatic Drive approval check is unavailable for this CLI/session; click Confirm after approving in your browser.",
                                )
                                .await;
                                st.set_drive_auth_auto_detect(Some(
                                    DriveAuthAutoDetect::ManualOnly,
                                ))
                                .await;
                                return;
                            }
                        }
                    }
                });
                (Some(auto_rx), Some(task))
            }
            None => (None, None),
        };

        let auth_sleep = tokio::time::sleep(timeouts.auth_wait);
        tokio::pin!(auth_sleep);
        let mut resumed_automatically = false;
        tokio::select! {
            res = confirm_rx => {
                if let Some(t) = auto_probe_task {
                    t.abort();
                }
                let _ = state.take_pending_drive_auth().await;
                if !matches!(res, Ok(true)) {
                    kill_child_group(&mut child, pid).await;
                    guard.disarm();
                    if let Some(t) = stdout_task {
                        t.abort();
                    }
                    if let Some(t) = stderr_task {
                        t.abort();
                    }
                    let _ = ensure_drive_idle_state(state).await;
                    return Err("Google Drive authorization cancelled".to_string());
                }
            }
            _ = wait_for_auto_resume(&mut auto_resume_rx) => {
                if let Some(t) = auto_probe_task {
                    t.abort();
                }
                let _ = state.take_pending_drive_auth().await;
                resumed_automatically = true;
            }
            wait_res = child.wait() => {
                if let Some(t) = auto_probe_task {
                    t.abort();
                }
                let _ = state.take_pending_drive_auth().await;
                guard.disarm();
                if let Some(t) = stdout_task {
                    let _ = timeout(Duration::from_secs(2), t).await;
                }
                if let Some(t) = stderr_task {
                    let _ = timeout(Duration::from_secs(2), t).await;
                }
                let tail = collect_stream_tail(&stderr_tail, &stdout_tail).await;
                return match wait_res {
                    Ok(status) => Ok((status.success(), tail)),
                    Err(e) => Err(format!("Failed waiting for `colab drivemount`: {e}")),
                };
            }
            _ = &mut auth_sleep => {
                if let Some(t) = auto_probe_task {
                    t.abort();
                }
                let _ = state.take_pending_drive_auth().await;
                kill_child_group(&mut child, pid).await;
                guard.disarm();
                if let Some(t) = stdout_task {
                    t.abort();
                }
                if let Some(t) = stderr_task {
                    t.abort();
                }
                let msg = format!(
                    "Timed out after {}s waiting for Google Drive authorization",
                    timeouts.auth_wait.as_secs()
                );
                if started_enabled && is_drive_disabled(state).await {
                    let _ = ensure_drive_idle_state(state).await;
                } else {
                    state
                        .set_drive_state(DriveStatus::Error, None, Some(msg.clone()), None)
                        .await;
                }
                return Err(msg);
            }
            _ = wait_for_optional_drive_service_cancel(&mut cancel_rx, state, service, started_active) => {
                if let Some(t) = auto_probe_task {
                    t.abort();
                }
                let _ = state.take_pending_drive_auth().await;
                kill_child_group(&mut child, pid).await;
                guard.disarm();
                if let Some(t) = stdout_task {
                    t.abort();
                }
                if let Some(t) = stderr_task {
                    t.abort();
                }
                let _ = ensure_drive_idle_state(state).await;
                return Err("Startup cancelled by user".to_string());
            }
        }

        let svc_cancelled_post_confirm =
            is_drive_service_cancelled(state, service, cancel_rx.as_ref(), started_active).await;
        if svc_cancelled_post_confirm || (started_enabled && is_drive_disabled(state).await) {
            kill_child_group(&mut child, pid).await;
            guard.disarm();
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            let _ = ensure_drive_idle_state(state).await;
            return Err(if svc_cancelled_post_confirm {
                "Startup cancelled by user".to_string()
            } else {
                "Google Drive authorization cancelled".to_string()
            });
        }

        if resumed_automatically {
            state
                .push_log(
                    service,
                    LogLevel::Info,
                    "Google Drive approval detected automatically; resuming mount...",
                )
                .await;
        }

        state
            .set_drive_state(DriveStatus::Mounting, None, None, None)
            .await;

        if let Some(mut stdin) = stdin_opt.take() {
            let _ = stdin.write_all(b"\n").await;
            let _ = stdin.flush().await;
            drop(stdin);
        }
    }

    let post_auth_sleep = tokio::time::sleep(timeouts.post_auth);
    tokio::pin!(post_auth_sleep);
    let status = tokio::select! {
        wait_res = child.wait() => {
            match wait_res {
                Ok(s) => {
                    guard.disarm();
                    s
                }
                Err(e) => {
                    kill_child_group(&mut child, pid).await;
                    guard.disarm();
                    if let Some(t) = stdout_task {
                        t.abort();
                    }
                    if let Some(t) = stderr_task {
                        t.abort();
                    }
                    return Err(format!("Failed waiting for `colab drivemount`: {e}"));
                }
            }
        }
        _ = &mut post_auth_sleep => {
            kill_child_group(&mut child, pid).await;
            guard.disarm();
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            let msg = format!(
                "`colab drivemount` timed out after {}s following authorization",
                timeouts.post_auth.as_secs()
            );
            if started_enabled && is_drive_disabled(state).await {
                let _ = ensure_drive_idle_state(state).await;
            } else {
                state
                    .set_drive_state(DriveStatus::Error, None, Some(msg.clone()), None)
                    .await;
            }
            return Err(msg);
        }
        _ = wait_for_optional_drive_service_cancel(&mut cancel_rx, state, service, started_active) => {
            kill_child_group(&mut child, pid).await;
            guard.disarm();
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            let _ = ensure_drive_idle_state(state).await;
            return Err("Startup cancelled by user".to_string());
        }
    };

    if let Some(t) = stdout_task {
        let _ = timeout(Duration::from_secs(2), t).await;
    }
    if let Some(t) = stderr_task {
        let _ = timeout(Duration::from_secs(2), t).await;
    }

    let tail = collect_stream_tail(&stderr_tail, &stdout_tail).await;
    Ok((status.success(), tail))
}

pub(crate) async fn mount_and_verify_drive(
    state: &Arc<AppState>,
    service: Option<ServiceId>,
    session_name: &str,
    drive_cache_path: &str,
    on_initial_outcome: Option<oneshot::Sender<DriveConnectionState>>,
) -> Result<bool, String> {
    let cancel_rx = service.map(|svc| state.subscribe_service_cancel(svc));
    let started_active = match service {
        Some(svc) => !is_service_cancelled(state, svc).await,
        None => false,
    };
    mount_and_verify_drive_with_cancel(
        state,
        service,
        session_name,
        drive_cache_path,
        DriveMountRequest::Interactive(on_initial_outcome),
        cancel_rx,
        started_active,
    )
    .await
}

pub(super) enum DriveMountRequest {
    Interactive(Option<oneshot::Sender<DriveConnectionState>>),
    Unattended,
}

pub(super) async fn mount_and_verify_drive_with_cancel(
    state: &Arc<AppState>,
    service: Option<ServiceId>,
    session_name: &str,
    drive_cache_path: &str,
    request: DriveMountRequest,
    cancel_rx: Option<watch::Receiver<u64>>,
    started_active: bool,
) -> Result<bool, String> {
    mount_and_verify_drive_inner(
        state,
        service,
        session_name,
        drive_cache_path,
        request,
        cancel_rx,
        started_active,
        false,
    )
    .await
}

/// Mounts and verifies Google Drive on the VM for a Google Drive-sourced model, even when
/// `use_drive_cache` is disabled.
pub(super) async fn mount_and_verify_drive_for_model(
    state: &Arc<AppState>,
    service: Option<ServiceId>,
    session_name: &str,
    drive_cache_path: &str,
    request: DriveMountRequest,
    cancel_rx: Option<watch::Receiver<u64>>,
    started_active: bool,
) -> Result<bool, String> {
    mount_and_verify_drive_inner(
        state,
        service,
        session_name,
        drive_cache_path,
        request,
        cancel_rx,
        started_active,
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn mount_and_verify_drive_inner(
    state: &Arc<AppState>,
    service: Option<ServiceId>,
    session_name: &str,
    drive_cache_path: &str,
    request: DriveMountRequest,
    cancel_rx: Option<watch::Receiver<u64>>,
    started_active: bool,
    require_mount: bool,
) -> Result<bool, String> {
    let interactive = matches!(request, DriveMountRequest::Interactive(_));
    let mut on_initial_outcome = match request {
        DriveMountRequest::Interactive(tx) => tx,
        DriveMountRequest::Unattended => None,
    };
    if is_drive_service_cancelled(state, service, cancel_rx.as_ref(), started_active).await {
        let snap = ensure_drive_idle_state(state).await;
        if let Some(tx) = on_initial_outcome.take() {
            let _ = tx.send(snap);
        }
        return Err("Startup cancelled by user".to_string());
    }

    let _mount_guard = state.drive_mount_lock.lock().await;

    if is_drive_service_cancelled(state, service, cancel_rx.as_ref(), started_active).await {
        let snap = ensure_drive_idle_state(state).await;
        if let Some(tx) = on_initial_outcome.take() {
            let _ = tx.send(snap);
        }
        return Err("Startup cancelled by user".to_string());
    }

    if !require_mount && !state.config.read().await.use_drive_cache {
        let snap = ensure_drive_idle_state(state).await;
        if let Some(tx) = on_initial_outcome.take() {
            let _ = tx.send(snap);
        }
        return Ok(false);
    }

    state
        .set_drive_state(
            DriveStatus::Mounting,
            None,
            None,
            Some(drive_cache_path.to_string()),
        )
        .await;

    let auth = state.active_account_context().await;

    let pre_check_cancel = match (service, cancel_rx.as_ref()) {
        (Some(svc), Some(rx)) => Some((state, svc, rx.clone(), started_active)),
        _ => None,
    };
    let pre_verify_res = verify_drive_mounted_with_cancel(
        session_name,
        pre_check_cancel,
        auth.as_ref(),
        Some(Arc::clone(&state.child_pgids)),
    )
    .await;
    if is_drive_service_cancelled(state, service, cancel_rx.as_ref(), started_active).await {
        let snap = ensure_drive_idle_state(state).await;
        if let Some(tx) = on_initial_outcome.take() {
            let _ = tx.send(snap);
        }
        return Err("Startup cancelled by user".to_string());
    }
    if matches!(pre_verify_res, Ok(true)) {
        if !require_mount && is_drive_disabled(state).await {
            let snap = ensure_drive_idle_state(state).await;
            if let Some(tx) = on_initial_outcome.take() {
                let _ = tx.send(snap);
            }
            return Ok(false);
        }
        let snap = state
            .set_drive_state(DriveStatus::Mounted, None, None, None)
            .await;
        if let Some(tx) = on_initial_outcome.take() {
            let _ = tx.send(snap);
        }
        return Ok(true);
    }

    if !require_mount && is_drive_disabled(state).await {
        let snap = ensure_drive_idle_state(state).await;
        if let Some(tx) = on_initial_outcome.take() {
            let _ = tx.send(snap);
        }
        return Ok(false);
    }

    if !interactive {
        state
            .push_log(
                service,
                LogLevel::Info,
                "Unattended start: skipping Drive cache because it needs browser authorization.",
            )
            .await;
        let snap = ensure_drive_idle_state(state).await;
        if let Some(tx) = on_initial_outcome.take() {
            let _ = tx.send(snap);
        }
        return Ok(false);
    }

    let Some(invoker) = resolve_colab_invoker() else {
        if !require_mount && is_drive_disabled(state).await {
            let snap = ensure_drive_idle_state(state).await;
            if let Some(tx) = on_initial_outcome.take() {
                let _ = tx.send(snap);
            }
            return Ok(false);
        }
        let msg = "google-colab-cli (`colab`) not found in PATH (or WSL2 on Windows)".to_string();
        let snap = state
            .set_drive_state(DriveStatus::Error, None, Some(msg.clone()), None)
            .await;
        if let Some(tx) = on_initial_outcome.take() {
            let _ = tx.send(snap);
        }
        return Err(msg);
    };

    state
        .push_log(
            service,
            LogLevel::Info,
            format!("$ colab drivemount -s {session_name}"),
        )
        .await;
    let auto_probe_ctx = auth.as_ref().map(|ctx| DriveAuthAutoProbeContext {
        account_id: ctx.account_id.clone(),
        session_name: session_name.to_string(),
        sessions_path: ctx.sessions_path.clone(),
        api_base_url: crate::accounts::colab_api_base_url(),
        poll_interval: DEFAULT_DRIVE_AUTH_POLL_INTERVAL,
    });
    let mut cmd = invoker.build_command();
    invoker.apply_auth_to_command(&mut cmd, auth.as_ref());
    cmd.args(["drivemount", "-s", session_name]);
    let outcome = run_drivemount_with_cmd_with_cancel(DriveMountRunParams {
        state,
        service,
        cmd,
        drive_cache_path,
        on_initial_outcome: &mut on_initial_outcome,
        timeouts: DriveMountTimeouts::default(),
        cancel_rx: cancel_rx.clone(),
        started_active,
        auto_probe_ctx,
    })
    .await;
    finalize_drive_mount_outcome(DriveMountOutcomeParams {
        state,
        service,
        session_name,
        drive_cache_path,
        outcome,
        on_final: on_initial_outcome.take(),
        cancel_rx,
        started_active,
        require_mount,
    })
    .await
}

struct DriveMountOutcomeParams<'a> {
    state: &'a Arc<AppState>,
    service: Option<ServiceId>,
    session_name: &'a str,
    drive_cache_path: &'a str,
    outcome: Result<(bool, String), String>,
    on_final: Option<oneshot::Sender<DriveConnectionState>>,
    cancel_rx: Option<watch::Receiver<u64>>,
    started_active: bool,
    require_mount: bool,
}

async fn finalize_drive_mount_outcome(
    params: DriveMountOutcomeParams<'_>,
) -> Result<bool, String> {
    let DriveMountOutcomeParams {
        state,
        service,
        session_name,
        drive_cache_path: _drive_cache_path,
        outcome,
        on_final,
        cancel_rx,
        started_active,
        require_mount,
    } = params;
    let (cli_ok, tail) = match outcome {
        Ok(pair) => pair,
        Err(e) => {
            if is_drive_service_cancelled(state, service, cancel_rx.as_ref(), started_active).await {
                let snap = ensure_drive_idle_state(state).await;
                if let Some(tx) = on_final {
                    let _ = tx.send(snap);
                }
                return Err(e);
            }
            let use_drive_cache = state.config.read().await.use_drive_cache;
            if !require_mount && !use_drive_cache {
                let snap = ensure_drive_idle_state(state).await;
                if let Some(tx) = on_final {
                    let _ = tx.send(snap);
                }
                return Ok(false);
            }
            if !require_mount && state.get_drive_state().await.drive_status == DriveStatus::Disabled {
                let snap = ensure_drive_idle_state(state).await;
                if let Some(tx) = on_final {
                    let _ = tx.send(snap);
                }
                return Err(e);
            }
            let snap = state
                .set_drive_state(DriveStatus::Error, None, Some(e.clone()), None)
                .await;
            if let Some(tx) = on_final {
                let _ = tx.send(snap);
            }
            return Err(e);
        }
    };

    if is_drive_service_cancelled(state, service, cancel_rx.as_ref(), started_active).await {
        let snap = ensure_drive_idle_state(state).await;
        if let Some(tx) = on_final {
            let _ = tx.send(snap);
        }
        return Err("Startup cancelled by user".to_string());
    }

    if !require_mount && is_drive_disabled(state).await {
        let snap = ensure_drive_idle_state(state).await;
        if let Some(tx) = on_final {
            let _ = tx.send(snap);
        }
        return Ok(false);
    }

    let auth = state.active_account_context().await;
    let post_check_cancel = match (service, cancel_rx.as_ref()) {
        (Some(svc), Some(rx)) => Some((state, svc, rx.clone(), started_active)),
        _ => None,
    };
    let verify_res = verify_drive_mounted_with_cancel(
        session_name,
        post_check_cancel,
        auth.as_ref(),
        Some(Arc::clone(&state.child_pgids)),
    )
    .await;

    if is_drive_service_cancelled(state, service, cancel_rx.as_ref(), started_active).await {
        let snap = ensure_drive_idle_state(state).await;
        if let Some(tx) = on_final {
            let _ = tx.send(snap);
        }
        return Err("Startup cancelled by user".to_string());
    }

    if !require_mount && is_drive_disabled(state).await {
        let snap = ensure_drive_idle_state(state).await;
        if let Some(tx) = on_final {
            let _ = tx.send(snap);
        }
        return Ok(false);
    }

    match verify_res {
        Ok(true) => {
            let snap = state
                .set_drive_state(DriveStatus::Mounted, None, None, None)
                .await;
            if let Some(tx) = on_final {
                let _ = tx.send(snap);
            }
            Ok(true)
        }
        Ok(false) => {
            let msg = if !tail.is_empty() {
                format_drive_mount_error(&tail)
            } else if !cli_ok {
                "`colab drivemount` exited with an error and /content/drive is not mounted."
                    .to_string()
            } else {
                "Google Drive verification failed: /content/drive/MyDrive is not mounted."
                    .to_string()
            };
            let snap = state
                .set_drive_state(DriveStatus::Error, None, Some(msg.clone()), None)
                .await;
            if let Some(tx) = on_final {
                let _ = tx.send(snap);
            }
            Err(msg)
        }
        Err(e) => {
            let msg = if tail.is_empty() {
                e
            } else {
                format!("{e} ({tail})")
            };
            let snap = state
                .set_drive_state(DriveStatus::Error, None, Some(msg.clone()), None)
                .await;
            if let Some(tx) = on_final {
                let _ = tx.send(snap);
            }
            Err(msg)
        }
    }
}

pub async fn connect_drive(state: &Arc<AppState>) -> Result<DriveConnectionState, String> {
    let mut cfg = state.config.read().await.clone();
    if !cfg.use_drive_cache {
        cfg.use_drive_cache = true;
        cfg.normalize();
        cfg.save()?;
        {
            let mut cfg_guard = state.config.write().await;
            *cfg_guard = cfg.clone();
        }
        state
            .set_drive_state(
                DriveStatus::Configured,
                None,
                None,
                Some(cfg.drive_cache_path.clone()),
            )
            .await;
        state
            .push_log(
                None,
                LogLevel::Info,
                "Enabled Google Drive model cache in configuration.",
            )
            .await;
    }

    if state.drive_mount_lock.try_lock().is_err() {
        return Ok(state.get_drive_state().await);
    }

    let active_service_session: Option<(Option<ServiceId>, String)> = {
        let services = state.services.read().await;
        services
            .values()
            .find(|s| s.status == ServiceStatus::Running)
            .or_else(|| {
                services
                    .values()
                    .find(|s| s.status == ServiceStatus::Starting)
            })
            .map(|s| (Some(s.service), s.session_name.clone()))
    };

    let (target_service, session_name) = match active_service_session {
        Some(pair) => pair,
        None => {
            let live_sess = list_sessions_for_state(state)
                .await
                .ok()
                .and_then(|list| list.into_iter().find(|s| s.name.starts_with("colabdash-")));
            match live_sess {
                Some(s) => (None, s.name),
                None => {
                    let snap = state
                        .set_drive_state(
                            DriveStatus::Configured,
                            None,
                            None,
                            Some(cfg.drive_cache_path.clone()),
                        )
                        .await;
                    return Ok(snap);
                }
            }
        }
    };

    let (outcome_tx, outcome_rx) = oneshot::channel::<DriveConnectionState>();
    let st = Arc::clone(state);
    let cache_path = cfg.drive_cache_path.clone();
    tokio::spawn(async move {
        if let Err(e) = mount_and_verify_drive(
            &st,
            target_service,
            &session_name,
            &cache_path,
            Some(outcome_tx),
        )
        .await
        {
            st.push_log(target_service, LogLevel::Warn, format!("Drive connect: {e}"))
                .await;
        }
    });

    match outcome_rx.await {
        Ok(snap) => {
            if snap.drive_status == DriveStatus::Error {
                Err(snap
                    .drive_error
                    .unwrap_or_else(|| "Google Drive mount failed.".to_string()))
            } else {
                Ok(snap)
            }
        }
        Err(_) => {
            let snap = state.get_drive_state().await;
            if snap.drive_status == DriveStatus::Error {
                Err(snap
                    .drive_error
                    .unwrap_or_else(|| "Google Drive mount failed.".to_string()))
            } else {
                Ok(snap)
            }
        }
    }
}

pub async fn confirm_drive_auth(state: &Arc<AppState>) -> Result<DriveConnectionState, String> {
    let Some(tx) = state.take_pending_drive_auth().await else {
        // Avoid duplicate confirmation errors if automatic dry-run detection already resumed
        // `colab drivemount` moments before a manual click arrived.
        let current = state.get_drive_state().await;
        if current.drive_status == DriveStatus::Mounted {
            return Ok(current);
        }
        if current.drive_status == DriveStatus::Mounting {
            return match timeout(Duration::from_secs(115), state.drive_mount_lock.lock()).await {
                Ok(_guard) => {
                    let snap = state.get_drive_state().await;
                    if snap.drive_status == DriveStatus::Error {
                        Err(snap
                            .drive_error
                            .unwrap_or_else(|| "Google Drive mount failed.".to_string()))
                    } else {
                        Ok(snap)
                    }
                }
                Err(_) => Err(
                    "Timed out waiting for Google Drive mount verification after authorization."
                        .to_string(),
                ),
            };
        }
        return Err("No Google Drive authorization is currently pending.".to_string());
    };

    if tx.send(true).is_err() {
        return Err("Pending Google Drive authorization already closed.".to_string());
    }

    match timeout(Duration::from_secs(115), state.drive_mount_lock.lock()).await {
        Ok(_guard) => {
            let snap = state.get_drive_state().await;
            if snap.drive_status == DriveStatus::Error {
                Err(snap
                    .drive_error
                    .unwrap_or_else(|| "Google Drive mount failed.".to_string()))
            } else {
                Ok(snap)
            }
        }
        Err(_) => Err(
            "Timed out waiting for Google Drive mount verification after authorization.".to_string(),
        ),
    }
}


#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriveCacheEntry {
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: Option<u64>,
    pub mod_time: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriveCacheSummary {
    pub drive_cache_path: String,
    pub remote_subpath: String,
    pub desktop_auth_configured: bool,
    pub exists: bool,
    pub total_bytes: u64,
    pub file_count: u64,
    pub drive_used_gb: Option<f64>,
    pub drive_total_gb: Option<f64>,
    pub entries: Vec<DriveCacheEntry>,
}

const MYDRIVE_PREFIX: &str = "/content/drive/MyDrive/";

/// Maps a VM Drive cache path like `/content/drive/MyDrive/colab-dashboard-cache`
/// to its relative Google Drive remote path (`colab-dashboard-cache`).
/// Rejects root MyDrive, paths outside `/content/drive/MyDrive/`, and traversal segments
/// so desktop cache actions can never target arbitrary Drive folders.
pub(crate) fn drive_cache_remote_subpath(drive_cache_path: &str) -> Result<String, String> {
    let trimmed = drive_cache_path.trim().trim_end_matches('/');
    let Some(rest) = trimmed.strip_prefix(MYDRIVE_PREFIX) else {
        return Err(
            "Drive cache path must be a subfolder inside /content/drive/MyDrive/.".to_string(),
        );
    };
    let rest = rest.trim_matches('/');
    if rest.is_empty() {
        return Err(
            "Drive cache path must point to a dedicated subfolder, not the root of MyDrive."
                .to_string(),
        );
    }
    for segment in rest.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains('\\')
            || segment.contains(':')
            || segment.contains('\0')
        {
            return Err("Drive cache path contains an invalid path segment.".to_string());
        }
    }
    Ok(rest.to_string())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriveBrowseResult {
    pub current_subpath: String,
    pub vm_path: String,
    pub desktop_auth_configured: bool,
    pub exists: bool,
    pub entries: Vec<DriveCacheEntry>,
}

#[cfg(all(test, unix))]
#[path = "drive_client_tests.rs"]
mod drive_client_tests;

#[cfg(all(test, unix))]
#[path = "drive_ux_tests.rs"]
mod drive_ux_tests;
