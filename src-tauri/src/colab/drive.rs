use serde::{Deserialize, Serialize};
use std::path::Path;
use super::cli::{
    is_drive_service_cancelled, is_service_cancelled, list_sessions_for_state,
    resolve_colab_invoker, run_colab_capture_inner_with_auth_and_pgids,
    run_colab_capture_with_auth_and_pgids, wait_for_optional_drive_service_cancel, ColabInvoker,
};
use super::progress::{
    format_drive_mount_error, parse_drive_check_details, strip_ipython_ansi, DriveAuthLineParser,
};
use crate::accounts::ColabAccountContext;
use crate::config::ServiceId;
use crate::process::{
    configure_detached_session, kill_child_group, PgidRegistry, ProcessGroupDropGuard,
};
use crate::state::{
    AppState, BootStage, DriveConnectionState, DriveStatus, LogLevel, ServiceStatus,
};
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

async fn verify_drive_mounted_with_cancel(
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

        let snap = state
            .set_drive_state(
                DriveStatus::AuthRequired,
                Some(auth_url.clone()),
                None,
                None,
            )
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
                "Confirm Google Drive authorization in the dashboard.",
            )
            .await;
        if let Some(tx) = on_initial_outcome.take() {
            let _ = tx.send(snap);
        }

        let auth_sleep = tokio::time::sleep(timeouts.auth_wait);
        tokio::pin!(auth_sleep);
        tokio::select! {
            res = confirm_rx => {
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
            wait_res = child.wait() => {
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

/// A user-owned Google OAuth client for the permanent Drive login (`drive_client_id` /
/// `drive_client_secret` in the config). Without one rclone's shared client is used.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DriveOauthClient {
    pub id: String,
    pub secret: Option<String>,
}

// Hand-written so a `{:?}` in a log line or a panic message can never print the secret.
impl std::fmt::Debug for DriveOauthClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriveOauthClient")
            .field("id", &self.id)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl DriveOauthClient {
    /// The client configured by the user, if any (a secret without an id is ignored).
    pub(crate) fn from_config(cfg: &crate::config::AppConfig) -> Option<Self> {
        let clean = |v: &Option<String>| {
            v.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        Some(Self {
            id: clean(&cfg.drive_client_id)?,
            secret: clean(&cfg.drive_client_secret),
        })
    }
}

/// Name of the rclone remote the app creates and mounts.
const RCLONE_REMOTE: &str = "gdrive";
const MYDRIVE_PREFIX: &str = "/content/drive/MyDrive/";

/// Lines of the `[gdrive]` section of an rclone config, as `(key, value)`.
fn rclone_remote_entries(conf: &str) -> Vec<(String, String)> {
    let header = format!("[{RCLONE_REMOTE}]");
    let mut inside = false;
    let mut out = Vec::new();
    for line in conf.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            inside = t == header;
            continue;
        }
        if inside {
            if let Some((k, v)) = t.split_once('=') {
                out.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
    }
    out
}

/// Whether the config holds a Drive token (a config without one cannot mount anything).
pub(crate) fn rclone_conf_has_token(conf: &str) -> bool {
    rclone_remote_entries(conf)
        .iter()
        .any(|(k, v)| k == "token" && !v.is_empty())
}

/// The OAuth client id the saved Drive login was made with (`None` = rclone's shared client).
pub(crate) fn rclone_conf_client_id(conf: &str) -> Option<String> {
    rclone_remote_entries(conf)
        .into_iter()
        .find(|(k, v)| k == "client_id" && !v.is_empty())
        .map(|(_, v)| v)
}

/// Writes the user's OAuth client into the `[gdrive]` section. rclone refreshes the Drive token
/// with the client stored next to it, also on the VM the config is uploaded to, so a token that
/// was issued to the user's client is useless without these two lines.
pub(crate) fn rclone_conf_with_client(conf: &str, client: &DriveOauthClient) -> String {
    let header = format!("[{RCLONE_REMOTE}]");
    let mut out = String::with_capacity(conf.len() + 128);
    let mut inside = false;
    for line in conf.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            inside = t == header;
            out.push_str(line);
            out.push('\n');
            if inside {
                out.push_str(&format!("client_id = {}\n", client.id));
                if let Some(secret) = &client.secret {
                    out.push_str(&format!("client_secret = {secret}\n"));
                }
            }
            continue;
        }
        if inside {
            let key = t.split_once('=').map(|(k, _)| k.trim()).unwrap_or("");
            if key == "client_id" || key == "client_secret" {
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Removes the client secret (and id) from text that came out of rclone before it is shown.
fn scrub_client(text: &str, client: Option<&DriveOauthClient>) -> String {
    let Some(secret) = client.and_then(|c| c.secret.as_deref()) else {
        return text.to_string();
    };
    if secret.len() < 4 {
        return text.to_string();
    }
    text.replace(secret, "<REDACTED_CLIENT_SECRET>")
}

/// Runs `rclone config create` for the Drive remote and installs the result at `conf_path`.
///
/// - The user's OAuth client goes to rclone through its environment (`RCLONE_DRIVE_CLIENT_ID`,
///   `RCLONE_DRIVE_CLIENT_SECRET`), never through the command line, where any local user could
///   read the secret from the process list. rclone uses an environment client for the browser
///   login but does not store it, so it is written into the config afterwards.
/// - rclone works on a temporary file. `conf_path` is replaced only by a config that holds a
///   token: a login that was abandoned, timed out or failed leaves a previous working login in
///   place and never leaves a token-less config that would count as "connected".
pub(crate) async fn run_rclone_drive_setup(
    program: &std::ffi::OsStr,
    conf_path: &std::path::Path,
    client: Option<&DriveOauthClient>,
    wait: Duration,
) -> Result<(), String> {
    if let Some(parent) = conf_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create rclone config dir: {e}"))?;
    }
    let file_name = conf_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rclone.conf".to_string());
    let tmp_path = conf_path.with_file_name(format!(".{file_name}.setup-{}", uuid::Uuid::new_v4()));
    struct RemoveOnDrop(std::path::PathBuf);
    impl Drop for RemoveOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _cleanup = RemoveOnDrop(tmp_path.clone());

    let mut cmd = Command::new(program);
    cmd.args(["config", "create", RCLONE_REMOTE, "drive", "scope=drive", "--config"])
        .arg(&tmp_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // An abandoned login (timeout) must not keep rclone's local callback port occupied.
        .kill_on_drop(true);
    if let Some(c) = client {
        cmd.env("RCLONE_DRIVE_CLIENT_ID", &c.id);
        match &c.secret {
            Some(secret) => cmd.env("RCLONE_DRIVE_CLIENT_SECRET", secret),
            None => cmd.env_remove("RCLONE_DRIVE_CLIENT_SECRET"),
        };
    }

    let output = tokio::time::timeout(wait, cmd.output())
        .await
        .map_err(|_| {
            format!(
                "Timed out waiting for rclone browser authorization ({}s).",
                wait.as_secs()
            )
        })?
        .map_err(|e| {
            format!("`rclone` is not installed or could not be started ({e}). Install rclone and retry.")
        })?;

    if !output.status.success() || !tmp_path.is_file() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        return Err(format!(
            "rclone Google Drive setup failed: {}",
            scrub_client(&detail, client)
        ));
    }

    let mut conf = std::fs::read_to_string(&tmp_path)
        .map_err(|e| format!("Failed to read the rclone config: {e}"))?;
    if !rclone_conf_has_token(&conf) {
        return Err(
            "rclone Google Drive setup failed: the browser authorization did not finish, so no Drive token was saved."
                .to_string(),
        );
    }
    if let Some(c) = client {
        conf = rclone_conf_with_client(&conf, c);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("Failed to protect the rclone config: {e}"))?;
    }
    std::fs::write(&tmp_path, conf).map_err(|e| format!("Failed to write the rclone config: {e}"))?;
    std::fs::rename(&tmp_path, conf_path)
        .map_err(|e| format!("Failed to save the rclone config: {e}"))?;
    Ok(())
}

/// One-time local `rclone` Google Drive OAuth setup (loopback, zero future prompts on new VMs).
pub async fn setup_persistent_drive_rclone(
    state: &Arc<AppState>,
) -> Result<DriveConnectionState, String> {
    let conf_path = state.active_rclone_config_path().await;
    let client = DriveOauthClient::from_config(&*state.config.read().await);

    state
        .push_log(
            None,
            LogLevel::Info,
            if client.is_some() {
                "Starting one-time persistent Google Drive authorization via rclone with your own Google OAuth client (browser will open once)..."
            } else {
                "Starting one-time persistent Google Drive authorization via rclone (browser will open once)..."
            },
        )
        .await;

    run_rclone_drive_setup(
        std::ffi::OsStr::new("rclone"),
        &conf_path,
        client.as_ref(),
        Duration::from_secs(180),
    )
    .await?;

    state
        .push_log(
            None,
            LogLevel::Info,
            "Permanent Google Drive token saved via rclone. Future Colab VMs will mount Drive automatically with zero prompts.",
        )
        .await;

    let status = state.idle_drive_status().await;
    Ok(state.set_drive_state(status, None, None, None).await)
}

pub async fn clear_persistent_drive_rclone(
    state: &Arc<AppState>,
) -> Result<DriveConnectionState, String> {
    let conf_path = state.active_rclone_config_path().await;
    if conf_path.is_file() {
        std::fs::remove_file(&conf_path)
            .map_err(|e| format!("Failed to remove persistent Drive config: {e}"))?;
    }
    let status = state.idle_drive_status().await;
    Ok(state.set_drive_state(status, None, None, None).await)
}

/// Why the permanent Drive login is not used on the VM unless `drive_rclone_on_vm` is set.
/// Reproduced with the plain CLI on 2026-12-13 (T4, every time): a fresh runtime leaves Colab's
/// assignment list within seconds of the first `rclone ... gdrive:` call, mounted or not. The
/// app's own logs show the same on A100 and G4. An idle runtime, rclone without Drive and a
/// plain Drive API call from the VM did not trigger it.
pub(crate) const RCLONE_ON_VM_BLOCKED_MSG: &str = "the permanent Drive login (rclone) is not \
     used on the VM: Colab removes a runtime within seconds after rclone connects to Google \
     Drive from it. Starting without Drive. Set `drive_rclone_on_vm` to true in config.json \
     to try it again.";

pub(super) async fn vm_rclone_enabled(state: &Arc<AppState>) -> bool {
    let enabled = state.config.read().await.drive_rclone_on_vm;
    enabled && state.active_rclone_config_path().await.is_file()
}

pub(super) async fn try_mount_drive_via_rclone(
    state: &Arc<AppState>,
    service: Option<ServiceId>,
    session_name: &str,
    invoker: &ColabInvoker,
    auth: Option<&ColabAccountContext>,
    cancel_rx: Option<watch::Receiver<u64>>,
    started_active: bool,
) -> Result<bool, String> {
    let conf_path = state.active_rclone_config_path().await;
    if !conf_path.is_file() {
        return Ok(false);
    }
    if !state.config.read().await.drive_rclone_on_vm {
        return Err(RCLONE_ON_VM_BLOCKED_MSG.to_string());
    }

    state
        .push_log(
            service,
            LogLevel::Info,
            format!("Mounting Google Drive automatically via permanent rclone token on `{session_name}`..."),
        )
        .await;

    let remote_conf = "/root/.config/rclone/colabdash.conf";

    // Ensure /root/.config/rclone exists before upload
    let prep_script = "import os\nos.makedirs('/root/.config/rclone', mode=0o700, exist_ok=True)\nos.makedirs('/content/drive/MyDrive', exist_ok=True)\n";
    let _ = run_colab_capture_inner_with_auth_and_pgids(
        &["exec", "-s", session_name, "--timeout", "15"],
        Some(prep_script.as_bytes()),
        20,
        None,
        auth,
        Some(Arc::clone(&state.child_pgids)),
    )
    .await?;

    let upload_args = [
        "upload".to_string(),
        "-s".to_string(),
        session_name.to_string(),
        invoker.format_local_path(&conf_path),
        remote_conf.to_string(),
    ];
    let upload_refs: Vec<&str> = upload_args.iter().map(String::as_str).collect();
    let (up_ok, up_out, up_err) = run_colab_capture_with_auth_and_pgids(
        &upload_refs,
        30,
        auth,
        Some(Arc::clone(&state.child_pgids)),
    )
    .await?;
    if !up_ok {
        return Err(format!(
            "Failed uploading rclone config: {}",
            if !up_err.trim().is_empty() {
                up_err.trim()
            } else {
                up_out.trim()
            }
        ));
    }

    let mount_script = rclone_mount_script(remote_conf);
    let cancel_ctx = match (service, cancel_rx.as_ref()) {
        (Some(svc), Some(rx)) => Some((state, svc, rx.clone(), started_active)),
        _ => None,
    };
    let (m_ok, m_out, m_err) = run_colab_capture_inner_with_auth_and_pgids(
        &["exec", "-s", session_name, "--timeout", "120"],
        Some(mount_script.as_bytes()),
        135,
        cancel_ctx,
        auth,
        Some(Arc::clone(&state.child_pgids)),
    )
    .await?;
    if !m_ok || !m_out.contains("RCLONE_MOUNTED=True") {
        let detail = if !m_err.trim().is_empty() {
            m_err.trim()
        } else {
            m_out.trim()
        };
        return Err(format!("rclone mount failed: {}", strip_ipython_ansi(detail)));
    }
    Ok(true)
}

/// Python run on the VM (via `colab exec`) that installs rclone/fuse3 when missing and mounts
/// Drive at `/content/drive/MyDrive`. Live M0 findings (T4, 2026-12-11):
/// - Colab images ship only fuse2's `fusermount`, but rclone needs `fusermount3`; checking for
///   either skipped the fuse3 install and the mount failed with "fusermount3 not found".
/// - A `--daemon` rclone keeps inherited stdout/stderr pipes open, so `capture_output` always
///   hit `TimeoutExpired`. Output goes to a log file instead (read back on failure).
pub(super) fn rclone_mount_script(remote_conf: &str) -> String {
    format!(
        "import os, shutil, subprocess, time\n\
         os.chmod('{remote_conf}', 0o600)\n\
         if not shutil.which('rclone'):\n\
         \tsubprocess.run(['bash', '-c', 'curl -fsSL https://rclone.org/install.sh | bash >/dev/null 2>&1'], check=False, timeout=90)\n\
         if not shutil.which('rclone'):\n\
         \traise RuntimeError('rclone installation failed on Colab VM')\n\
         if not shutil.which('fusermount3'):\n\
         \tsubprocess.run(['bash', '-c', 'apt-get -qq update && apt-get -qq install -y fuse3 >/dev/null 2>&1'], check=False, timeout=90)\n\
         os.makedirs('/content/drive/MyDrive', exist_ok=True)\n\
         def _mount_log_tail():\n\
         \ttry:\n\
         \t\twith open('{RCLONE_MOUNT_LOG}', errors='replace') as f:\n\
         \t\t\treturn f.read()[-800:].strip()\n\
         \texcept OSError:\n\
         \t\treturn ''\n\
         if not os.path.ismount('/content/drive/MyDrive'):\n\
         \ttry:\n\
         \t\trc = subprocess.run(['rclone', 'mount', 'gdrive:', '/content/drive/MyDrive', '--config', '{remote_conf}', '--daemon', '--links', '--dir-cache-time', '5m', '--vfs-cache-mode', 'writes', '--vfs-cache-max-age', '15m', '--log-file', '{RCLONE_MOUNT_LOG}'], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=45).returncode\n\
         \texcept subprocess.TimeoutExpired:\n\
         \t\trc = None\n\
         \tif rc not in (0, None):\n\
         \t\traise RuntimeError(('rclone mount exited with ' + str(rc) + ': ' + _mount_log_tail()).strip())\n\
         \tfor _ in range(24):\n\
         \t\tif os.path.ismount('/content/drive/MyDrive'):\n\
         \t\t\tbreak\n\
         \t\ttime.sleep(0.5)\n\
         \tif not os.path.ismount('/content/drive/MyDrive'):\n\
         \t\tprint('RCLONE_MOUNT_LOG=' + _mount_log_tail().replace(chr(10), ' | '))\n\
         print('RCLONE_MOUNTED=' + str(os.path.ismount('/content/drive/MyDrive')))\n"
    )
}

/// VM-side log of the rclone mount daemon (read back when the mount fails).
const RCLONE_MOUNT_LOG: &str = "/tmp/colabdash-rclone-mount.log";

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

    if interactive && !vm_rclone_enabled(state).await {
        state
            .push_log(
                service,
                LogLevel::Info,
                format!("$ colab drivemount -s {session_name}"),
            )
            .await;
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
        })
        .await;
        return finalize_drive_mount_outcome(DriveMountOutcomeParams {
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
        .await;
    }

    let outcome = match try_mount_drive_via_rclone(
        state,
        service,
        session_name,
        &invoker,
        auth.as_ref(),
        cancel_rx.clone(),
        started_active,
    )
    .await
    {
        Ok(true) => Ok((true, String::new())),
        Ok(false) => Err(
            "Google Drive (rclone) config was not found for the active account.".to_string(),
        ),
        Err(rclone_err) => Err(rclone_err),
    };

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

    // Ensure one-time permanent rclone token is configured before attempting mount.
    #[cfg(not(test))]
    if cfg.drive_rclone_on_vm && !state.active_rclone_config_path().await.is_file() {
        setup_persistent_drive_rclone(state).await?;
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
    let tx = state
        .take_pending_drive_auth()
        .await
        .ok_or_else(|| "No Google Drive authorization is currently pending.".to_string())?;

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

fn is_rclone_not_found_output(stderr: &str, stdout: &str) -> bool {
    let combined = format!("{stderr}\n{stdout}").to_ascii_lowercase();
    combined.contains("directory not found")
        || combined.contains("object not found")
        || combined.contains("doesn't exist")
        || combined.contains("not found")
}

async fn run_local_rclone_cmd(
    program: &std::ffi::OsStr,
    args: &[&str],
    conf_path: Option<&Path>,
    wait: Duration,
) -> Result<std::process::Output, String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    if let Some(conf) = conf_path {
        cmd.arg("--config").arg(conf);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    tokio::time::timeout(wait, cmd.output())
        .await
        .map_err(|_| format!("Local rclone command timed out after {}s.", wait.as_secs()))?
        .map_err(|e| format!("`rclone` is not installed or could not be started ({e})."))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriveBrowseResult {
    pub current_subpath: String,
    pub vm_path: String,
    pub rclone_installed: bool,
    pub desktop_auth_configured: bool,
    pub exists: bool,
    pub entries: Vec<DriveCacheEntry>,
}

fn parse_rclone_lsjson_entries(stdout: &[u8]) -> Vec<DriveCacheEntry> {
    let mut entries = Vec::new();
    if let Ok(items) = serde_json::from_slice::<Vec<serde_json::Value>>(stdout) {
        for item in items {
            let Some(name) = item
                .get("Name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let is_dir = item.get("IsDir").and_then(|v| v.as_bool()).unwrap_or(false);
            let size_bytes = item
                .get("Size")
                .and_then(|v| v.as_i64())
                .and_then(|n| if n >= 0 { Some(n as u64) } else { None });
            let mod_time = item
                .get("ModTime")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            entries.push(DriveCacheEntry {
                name: name.to_string(),
                is_dir,
                size_bytes,
                mod_time,
            });
        }
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    entries
}

pub(crate) async fn browse_local_drive_with_program(
    program: &std::ffi::OsStr,
    conf_path: &Path,
    subpath: Option<&str>,
    client: Option<&DriveOauthClient>,
    wait: Duration,
) -> Result<DriveBrowseResult, String> {
    let current_subpath = super::model_validation::normalize_drive_browse_subpath(subpath)?;
    let vm_path = if current_subpath.is_empty() {
        "/content/drive/MyDrive".to_string()
    } else {
        format!("{MYDRIVE_PREFIX}{current_subpath}")
    };
    let desktop_auth_configured = std::fs::read_to_string(conf_path)
        .ok()
        .map(|raw| rclone_conf_has_token(&raw))
        .unwrap_or(false);
    let version_ok = run_local_rclone_cmd(program, &["version"], None, Duration::from_secs(5))
        .await
        .map(|out| out.status.success())
        .unwrap_or(false);

    if !version_ok || !desktop_auth_configured {
        return Ok(DriveBrowseResult {
            current_subpath,
            vm_path,
            rclone_installed: version_ok,
            desktop_auth_configured,
            exists: false,
            entries: Vec::new(),
        });
    }

    let remote_target = if current_subpath.is_empty() {
        format!("{RCLONE_REMOTE}:")
    } else {
        format!("{RCLONE_REMOTE}:{current_subpath}")
    };
    let ls_out = run_local_rclone_cmd(
        program,
        &["lsjson", &remote_target],
        Some(conf_path),
        wait,
    )
    .await?;

    if !ls_out.status.success() {
        let stderr = String::from_utf8_lossy(&ls_out.stderr);
        let stdout = String::from_utf8_lossy(&ls_out.stdout);
        if is_rclone_not_found_output(&stderr, &stdout) {
            return Ok(DriveBrowseResult {
                current_subpath,
                vm_path,
                rclone_installed: true,
                desktop_auth_configured: true,
                exists: false,
                entries: Vec::new(),
            });
        }
        let detail = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        return Err(format!(
            "Failed to browse Google Drive via local rclone: {}",
            scrub_client(&detail, client)
        ));
    }

    let entries = parse_rclone_lsjson_entries(&ls_out.stdout);
    Ok(DriveBrowseResult {
        current_subpath,
        vm_path,
        rclone_installed: true,
        desktop_auth_configured: true,
        exists: true,
        entries,
    })
}

/// Lists folders and files in the user's Google Drive using the saved desktop rclone login.
pub async fn browse_drive_models(
    state: &Arc<AppState>,
    subpath: Option<String>,
) -> Result<DriveBrowseResult, String> {
    let conf_path = state.active_rclone_config_path().await;
    let client = {
        let cfg = state.config.read().await;
        DriveOauthClient::from_config(&cfg)
    };
    browse_local_drive_with_program(
        std::ffi::OsStr::new("rclone"),
        &conf_path,
        subpath.as_deref(),
        client.as_ref(),
        Duration::from_secs(30),
    )
    .await
}

pub(crate) async fn inspect_local_drive_model_with_program(
    program: &std::ffi::OsStr,
    conf_path: &Path,
    service: ServiceId,
    raw_path: &str,
    client: Option<&DriveOauthClient>,
    wait: Duration,
) -> Result<super::model_validation::ModelInspectionResult, String> {
    use super::model_validation::{
        normalize_drive_model_path, recommend_gpu_from_bytes, suggest_name_from_ref,
        validate_model_files, ModelFilesValidationInput, ModelInspectionResult,
    };
    use crate::config::ModelSource;

    let (default_gpu, default_vram) = recommend_gpu_from_bytes(service, None);
    let make_invalid = |code: &str, reason: String, norm_ref: String, dp: Option<String>| {
        ModelInspectionResult {
            source: ModelSource::GoogleDrive,
            service,
            valid: false,
            normalized_ref: norm_ref.clone(),
            drive_path: dp,
            detected_format: None,
            suggested_name: suggest_name_from_ref(&norm_ref),
            recommended_gpu: default_gpu,
            estimated_vram_gb: default_vram,
            total_size_bytes: None,
            file_count: 0,
            supports_vision: false,
            requires_hf_token: false,
            rejection_code: Some(code.to_string()),
            rejection_reason: Some(reason),
            sample_files: Vec::new(),
        }
    };

    if !service.accepts_custom_models() {
        return Ok(make_invalid(
            "unsupported_service",
            crate::config::custom_model_not_allowed_message(service),
            raw_path.trim().to_string(),
            None,
        ));
    }

    let (vm_path, remote_subpath) = match normalize_drive_model_path(raw_path) {
        Ok(pair) => pair,
        Err(reason) => {
            return Ok(make_invalid(
                "invalid_drive_path",
                reason,
                raw_path.trim().to_string(),
                None,
            ));
        }
    };
    let normalized_ref = format!("drive:{remote_subpath}");

    let desktop_auth_configured = std::fs::read_to_string(conf_path)
        .ok()
        .map(|raw| rclone_conf_has_token(&raw))
        .unwrap_or(false);
    let version_ok = run_local_rclone_cmd(program, &["version"], None, Duration::from_secs(5))
        .await
        .map(|out| out.status.success())
        .unwrap_or(false);

    if !version_ok || !desktop_auth_configured {
        return Ok(make_invalid(
            "drive_not_connected",
            "Connect Google Drive in Settings -> Model access to browse and verify Drive model files."
                .to_string(),
            normalized_ref,
            Some(vm_path),
        ));
    }

    let remote_target = format!("{RCLONE_REMOTE}:{remote_subpath}");
    let ls_out = run_local_rclone_cmd(
        program,
        &["lsjson", "--recursive", "--max-depth", "3", &remote_target],
        Some(conf_path),
        wait,
    )
    .await?;

    if !ls_out.status.success() {
        let stderr = String::from_utf8_lossy(&ls_out.stderr);
        let stdout = String::from_utf8_lossy(&ls_out.stdout);
        if is_rclone_not_found_output(&stderr, &stdout) {
            return Ok(make_invalid(
                "not_found",
                format!("Google Drive path `{vm_path}` was not found."),
                normalized_ref,
                Some(vm_path),
            ));
        }
        let detail = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        return Ok(make_invalid(
            "network_error",
            format!(
                "Failed to inspect Google Drive path: {}",
                scrub_client(&detail, client)
            ),
            normalized_ref,
            Some(vm_path),
        ));
    }

    let mut files: Vec<(String, Option<u64>)> = Vec::new();
    let Ok(items) = serde_json::from_slice::<Vec<serde_json::Value>>(&ls_out.stdout) else {
        return Ok(make_invalid(
            "network_error",
            "Could not parse Google Drive file listing.".to_string(),
            normalized_ref,
            Some(vm_path),
        ));
    };

    for item in &items {
        let is_dir = item.get("IsDir").and_then(|v| v.as_bool()).unwrap_or(false);
        if is_dir {
            continue;
        }
        let rel_path = item
            .get("Path")
            .and_then(|v| v.as_str())
            .or_else(|| item.get("Name").and_then(|v| v.as_str()))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(rel_path) = rel_path else {
            continue;
        };
        let size = item
            .get("Size")
            .and_then(|v| v.as_i64())
            .and_then(|n| if n >= 0 { Some(n as u64) } else { None });
        files.push((rel_path.to_string(), size));
    }

    // If the user selected a single `.onnx` Piper file on Drive, check for its sibling
    // `<filename>.json` in the parent directory so single-file Piper voices validate cleanly.
    if service == ServiceId::TtsTr
        && files.len() == 1
        && files[0].0.to_ascii_lowercase().ends_with(".onnx")
    {
        let sibling_subpath = format!("{remote_subpath}.json");
        let sibling_target = format!("{RCLONE_REMOTE}:{sibling_subpath}");
        if let Ok(sib_out) =
            run_local_rclone_cmd(program, &["lsjson", &sibling_target], Some(conf_path), wait).await
        {
            if sib_out.status.success() {
                if let Ok(sib_items) =
                    serde_json::from_slice::<Vec<serde_json::Value>>(&sib_out.stdout)
                {
                    if let Some(first) = sib_items.first() {
                        let is_dir = first
                            .get("IsDir")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        if !is_dir {
                            let sz = first
                                .get("Size")
                                .and_then(|v| v.as_i64())
                                .and_then(|n| if n >= 0 { Some(n as u64) } else { None });
                            files.push((format!("{}.json", files[0].0), sz));
                        }
                    }
                }
            }
        }
    }

    Ok(validate_model_files(ModelFilesValidationInput {
        service,
        source: ModelSource::GoogleDrive,
        normalized_ref,
        drive_path: Some(vm_path),
        files: &files,
        hf_vision_hint: false,
        requires_hf_token: false,
    }))
}

/// Inspects a user Google Drive model path via local rclone and validates safe supported formats.
pub async fn inspect_drive_model_path(
    state: &Arc<AppState>,
    service: ServiceId,
    path: &str,
) -> Result<super::model_validation::ModelInspectionResult, String> {
    let conf_path = state.active_rclone_config_path().await;
    let client = {
        let cfg = state.config.read().await;
        DriveOauthClient::from_config(&cfg)
    };
    inspect_local_drive_model_with_program(
        std::ffi::OsStr::new("rclone"),
        &conf_path,
        service,
        path,
        client.as_ref(),
        Duration::from_secs(30),
    )
    .await
}

#[cfg(all(test, unix))]
#[path = "drive_client_tests.rs"]
mod drive_client_tests;
