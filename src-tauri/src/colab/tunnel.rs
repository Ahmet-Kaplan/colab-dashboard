use super::cli::{
    list_sessions_for_state, refresh_usage_best_effort, resolve_colab_invoker,
    run_colab_capture_with_auth_and_pgids, run_colab_capture_with_stdin_auth_and_pgids,
    run_colab_streaming_inner, ColabInvoker,
};
use super::progress::{
    evaluate_worker_health, extract_vm_resources_from_health, WorkerHealthEval,
    WorkerHealthResponse,
};
use super::provisioning::start_service_with_options;
use super::cli::ssh_identity;
use super::{apply_non_interactive_ssh_env, SSH_NULL_HOSTS};
use crate::accounts::ColabAccountContext;
use crate::blender_gateway::PreStopReason;
use crate::config::ServiceId;
use crate::process::{configure_detached_session, ManagedChild};
use crate::state::{AppState, BootStage, LogLevel, ServiceStatus};
use serde::Deserialize;
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Mutex;

#[derive(Debug, Deserialize)]
pub(super) struct ExecWorkerCheck {
    pub(super) alive: bool,
    pub(super) offset: u64,
    #[serde(default)]
    pub(super) lines: Vec<String>,
}

pub(super) async fn check_remote_worker_via_exec(
    session_name: &str,
    svc: &str,
    offset: u64,
    auth: Option<&ColabAccountContext>,
    pgids: Option<Arc<std::sync::Mutex<HashSet<u32>>>>,
) -> Result<ExecWorkerCheck, String> {
    let script = format!(
        r#"import json, os
pidfile = "/content/logs/{svc}.pid"
logfile = "/content/logs/{svc}.log"
offset = {offset}
alive = True
if os.path.exists(pidfile):
    try:
        pid = int(open(pidfile).read().strip())
        os.kill(pid, 0)
        stat_p = f"/proc/{{pid}}/stat"
        if os.path.exists(stat_p):
            st = open(stat_p).read().split()
            if len(st) > 2 and st[2] == "Z":
                alive = False
    except Exception:
        alive = False
lines = []
if os.path.exists(logfile):
    try:
        sz = os.path.getsize(logfile)
        if offset > sz:
            offset = 0
        with open(logfile, "rb") as f:
            f.seek(offset)
            data = f.read(65536)
            offset += len(data)
        lines = data.decode("utf-8", errors="replace").splitlines()[-60:]
    except Exception:
        pass
print("__COLAB_EXEC_STATUS__" + json.dumps({{"alive": alive, "offset": offset, "lines": lines}}))
"#
    );

    let (ok, stdout, stderr) = run_colab_capture_with_stdin_auth_and_pgids(
        &["exec", "-s", session_name, "--timeout", "10"],
        script.as_bytes(),
        15,
        auth,
        pgids,
    )
    .await?;

    for line in stdout.lines() {
        if let Some(json_part) = line.trim().strip_prefix("__COLAB_EXEC_STATUS__") {
            return serde_json::from_str::<ExecWorkerCheck>(json_part)
                .map_err(|e| format!("Failed parsing colab exec worker check: {e}"));
        }
    }

    Err(format!(
        "colab exec worker check produced no status (ok={ok}): {}",
        stderr.trim()
    ))
}

/// Worker details read from the VM-local `/health` by the reattach probe (no tunnel needed).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub(super) struct BlenderProbeHealth {
    #[serde(default)]
    pub(super) script_sha256: Option<String>,
    #[serde(default)]
    pub(super) model: Option<String>,
    #[serde(default)]
    pub(super) status: Option<String>,
}

/// What `colab exec` found about a Blender worker on a live session (plan §2.7a).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub(super) struct BlenderReattachProbe {
    /// The pidfile's process is alive, not a zombie, and its cmdline runs `blender_server.py`.
    #[serde(default)]
    pub(super) alive: bool,
    /// SHA-256 of `/content/blender_server.py` on the VM.
    #[serde(default)]
    pub(super) file_sha256: Option<String>,
    /// `None` when the worker did not answer on the VM.
    #[serde(default)]
    pub(super) health: Option<BlenderProbeHealth>,
    /// `.autosave.blend` (or the previous one) exists in the workspace.
    #[serde(default)]
    pub(super) autosave: bool,
}

const BLENDER_REATTACH_MARKER: &str = "__COLAB_BLENDER_REATTACH__";
const BLENDER_TOKEN_ROTATED_MARKER: &str = "__COLAB_BLENDER_TOKEN_ROTATED__";

/// Python for the reattach probe. Contains no secret: it only reads the pidfile, `/proc`, the
/// script's hash, the worker's own `/health` on the VM and whether an autosave exists.
pub(super) fn blender_reattach_probe_script(remote_port: u16) -> String {
    format!(
        r#"import hashlib, json, os, urllib.request
out = {{"alive": False, "file_sha256": None, "health": None, "autosave": False}}
try:
    pid = int(open("/content/logs/blender.pid").read().strip())
    os.kill(pid, 0)
    st = open(f"/proc/{{pid}}/stat").read().rsplit(")", 1)[-1].split()
    cmdline = open(f"/proc/{{pid}}/cmdline", "rb").read()
    out["alive"] = bool(st) and st[0] != "Z" and b"blender_server.py" in cmdline
except Exception:
    pass
try:
    h = hashlib.sha256()
    with open("/content/blender_server.py", "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    out["file_sha256"] = h.hexdigest()
except Exception:
    pass
try:
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({{}}))
    with opener.open("http://127.0.0.1:{remote_port}/health", timeout=3) as r:
        body = json.loads(r.read().decode("utf-8", "replace"))
    out["health"] = {{k: body.get(k) for k in ("script_sha256", "model", "status")}}
except Exception:
    pass
ws = "/content/blender_workspace"
out["autosave"] = any(os.path.isfile(os.path.join(ws, n)) for n in (".autosave.blend", ".autosave.prev.blend"))
print("{BLENDER_REATTACH_MARKER}" + json.dumps(out), flush=True)
"#
    )
}

pub(super) fn parse_blender_reattach_probe(stdout: &str) -> Option<BlenderReattachProbe> {
    stdout.lines().rev().find_map(|l| {
        l.trim()
            .strip_prefix(BLENDER_REATTACH_MARKER)
            .and_then(|j| serde_json::from_str(j).ok())
    })
}

/// Why a live Blender worker cannot be reattached; `Ok` means it runs the same script and model
/// and is healthy enough to keep (it may still be booting).
pub(super) fn blender_reattach_verdict(
    probe: &BlenderReattachProbe,
    expected_sha256: &str,
    hf_repo: &str,
) -> Result<(), String> {
    if !probe.alive {
        return Err("the worker process is not running".to_string());
    }
    let Some(health) = probe.health.as_ref() else {
        return Err("the worker does not answer /health on the VM".to_string());
    };
    let same = |v: Option<&str>| v.is_some_and(|s| s.eq_ignore_ascii_case(expected_sha256));
    if !same(probe.file_sha256.as_deref()) || !same(health.script_sha256.as_deref()) {
        return Err("the worker script differs from this app's copy".to_string());
    }
    if health.model.as_deref().map(str::trim) != Some(hf_repo.trim()) {
        return Err(format!(
            "the worker runs {} instead of {hf_repo}",
            health.model.as_deref().unwrap_or("an unknown build")
        ));
    }
    if health.status.as_deref() == Some("error") {
        return Err("the worker reports a boot error".to_string());
    }
    Ok(())
}

pub(super) async fn probe_blender_worker_via_exec(
    session_name: &str,
    remote_port: u16,
    auth: Option<&ColabAccountContext>,
    pgids: Option<Arc<std::sync::Mutex<HashSet<u32>>>>,
) -> Result<BlenderReattachProbe, String> {
    let script = blender_reattach_probe_script(remote_port);
    let (ok, stdout, stderr) = run_colab_capture_with_stdin_auth_and_pgids(
        &["exec", "-s", session_name, "--timeout", "20"],
        script.as_bytes(),
        30,
        auth,
        pgids,
    )
    .await?;
    parse_blender_reattach_probe(&stdout).ok_or_else(|| {
        format!(
            "Blender reattach probe produced no status (ok={ok}): {}",
            stderr.trim()
        )
    })
}

/// Python that waits (on the VM) until the worker consumed a freshly uploaded token: the upload
/// file is gone and the worker's `/health` reports a loaded token. No secret inside.
pub(super) fn blender_token_rotation_script(remote_port: u16, upload_path: &str) -> String {
    format!(
        r#"import json, os, time, urllib.request
up = {upload}
ok = False
deadline = time.time() + 8
opener = urllib.request.build_opener(urllib.request.ProxyHandler({{}}))
while time.time() < deadline:
    if not os.path.exists(up):
        try:
            with opener.open("http://127.0.0.1:{remote_port}/health", timeout=2) as r:
                ok = bool(json.loads(r.read().decode("utf-8", "replace")).get("token_loaded"))
        except Exception:
            ok = False
        if ok:
            break
    time.sleep(0.5)
print("{BLENDER_TOKEN_ROTATED_MARKER}" + json.dumps({{"rotated": ok, "pending": os.path.exists(up)}}), flush=True)
"#,
        upload = serde_json::to_string(upload_path).unwrap_or_else(|_| "''".to_string()),
    )
}

/// Whether the reattached worker picked up the new token (plan §2.2 rotation).
pub(super) async fn confirm_blender_token_rotation_via_exec(
    session_name: &str,
    remote_port: u16,
    upload_path: &str,
    auth: Option<&ColabAccountContext>,
    pgids: Option<Arc<std::sync::Mutex<HashSet<u32>>>>,
) -> Result<bool, String> {
    let script = blender_token_rotation_script(remote_port, upload_path);
    let (_ok, stdout, stderr) = run_colab_capture_with_stdin_auth_and_pgids(
        &["exec", "-s", session_name, "--timeout", "20"],
        script.as_bytes(),
        30,
        auth,
        pgids,
    )
    .await?;
    stdout
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix(BLENDER_TOKEN_ROTATED_MARKER))
        .and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok())
        .map(|v| v.get("rotated").and_then(serde_json::Value::as_bool) == Some(true))
        .ok_or_else(|| format!("token rotation check produced no status: {}", stderr.trim()))
}

/// Error for a tunnel to a session that Colab no longer lists, or `None` while it is assigned.
pub(super) fn vm_gone_message(live: &[super::LiveSessionInfo], session_name: &str) -> Option<String> {
    if live.iter().any(|s| s.name == session_name) {
        return None;
    }
    Some(format!(
        "Colab VM `{session_name}` is no longer assigned (Colab reclaimed it or it was stopped elsewhere). \
         Not reconnecting: that would open a new CPU-only VM under the same name. Start the service again."
    ))
}

pub(super) async fn spawn_tunnel(
    state: &Arc<AppState>,
    service: ServiceId,
    invoker: &ColabInvoker,
    session_name: &str,
    local_port: u16,
    remote_port: u16,
) -> Result<Arc<Mutex<Vec<String>>>, String> {
    kill_tunnel(state, service).await;
    let auth = state.active_account_context().await;
    // `colab ssh --proxy-mode -s NAME` creates a new CPU-only runtime when NAME is unknown. A VM
    // that Colab reclaimed mid-start would so be replaced, silently, by a machine without a GPU
    // or a worker (the start then times out and the stray VM keeps billing). Never tunnel to a
    // session that is no longer assigned.
    if let Ok(live) = list_sessions_for_state(state).await {
        if let Some(msg) = vm_gone_message(&live, session_name) {
            return Err(msg);
        }
    }
    // The user's own key, or the app's key when ~/.ssh has none. The same key goes to the
    // ProxyCommand (public half, announced to Colab) and to `ssh -i` (private half).
    let identity = match ssh_identity() {
        Ok(identity) => Some(identity),
        Err(e) => {
            state.push_log(Some(service), LogLevel::Warn, e).await;
            None
        }
    };
    let proxy_cmd = invoker.proxy_command_for_tunnel(
        session_name,
        auth.as_ref(),
        identity.as_ref().and_then(|i| i.managed_path()),
    );

    state
        .push_log(
            Some(service),
            LogLevel::Info,
            format!(
                "Opening SSH tunnel 127.0.0.1:{local_port} -> {session_name}:127.0.0.1:{remote_port}"
            ),
        )
        .await;

    let mut ssh_cmd = Command::new("ssh");
    configure_detached_session(&mut ssh_cmd);
    apply_non_interactive_ssh_env(&mut ssh_cmd, true);
    invoker.apply_auth_to_ssh_command(&mut ssh_cmd, auth.as_ref());
    ssh_cmd
        .arg("-N")
        .arg("-L")
        .arg(format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}"))
        .arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("ConnectTimeout=15")
        .arg("-o")
        .arg("LogLevel=ERROR")
        .arg("-o")
        .arg("StrictHostKeyChecking=no")
        .arg("-o")
        .arg(format!("UserKnownHostsFile={SSH_NULL_HOSTS}"))
        .arg("-o")
        .arg("ServerAliveInterval=30")
        .arg("-o")
        .arg("ServerAliveCountMax=3")
        .arg("-o")
        .arg("ExitOnForwardFailure=yes")
        .arg("-o")
        .arg(format!("ProxyCommand={proxy_cmd}"));

    if let Some(identity) = &identity {
        ssh_cmd
            .arg("-i")
            .arg(identity.path())
            .arg("-o")
            .arg("IdentitiesOnly=yes");
    }

    let tunnel = ssh_cmd
        .arg("root@colab-runtime")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to start SSH port-forward tunnel: {e}"))?;

    let mut managed = ManagedChild::new_tracked(tunnel, Arc::clone(&state.child_pgids));
    let stderr_tail = Arc::new(Mutex::new(Vec::<String>::new()));
    if let Some(stderr) = managed.child.stderr.take() {
        let st = Arc::clone(state);
        let tail_ref = Arc::clone(&stderr_tail);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    {
                        let mut buf = tail_ref.lock().await;
                        if buf.len() >= 20 {
                            buf.remove(0);
                        }
                        buf.push(trimmed.to_string());
                    }
                    st.push_log(Some(service), LogLevel::Debug, format!("[ssh] {trimmed}"))
                        .await;
                }
            }
        });
    }

    {
        let mut tunnels = state.tunnels.lock().await;
        tunnels.insert(service, managed);
    }

    Ok(stderr_tail)
}

async fn load_session_proxy_info(
    state: &Arc<AppState>,
    session_name: &str,
) -> Result<(String, String), String> {
    let auth = state.active_account_context().await;
    let sessions_path = auth
        .as_ref()
        .map(|a| a.sessions_path.clone())
        .unwrap_or_else(|| {
            dirs::config_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("colab-cli")
                .join("sessions.json")
        });
    let raw = tokio::fs::read_to_string(&sessions_path)
        .await
        .map_err(|e| format!("Failed reading {}: {e}", sessions_path.display()))?;
    let parsed: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid sessions JSON: {e}"))?;
    let entry = parsed
        .as_object()
        .and_then(|m| m.get(session_name))
        .or_else(|| {
            parsed.as_array().and_then(|arr| {
                arr.iter()
                    .find(|v| v.get("name").and_then(|n| n.as_str()) == Some(session_name))
            })
        })
        .ok_or_else(|| format!("Session `{session_name}` missing from sessions store"))?;
    let url = entry
        .get("url")
        .and_then(|v| v.as_str())
        .map(|s| s.trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Session runtime proxy URL is empty".to_string())?;
    let token = entry
        .get("token")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Session runtime proxy token is empty".to_string())?;
    Ok((url, token))
}

pub(super) async fn spawn_http_proxy_tunnel_fallback(
    state: &Arc<AppState>,
    service: ServiceId,
    session_name: &str,
    local_port: u16,
    remote_port: u16,
) -> Result<(), String> {
    kill_tunnel(state, service).await;
    let (runtime_url, runtime_token) = load_session_proxy_info(state, session_name).await?;
    let upstream_base = format!("{runtime_url}/proxy/{remote_port}");
    let probe_url = format!("{upstream_base}/health");
    let probe = state
        .http_client
        .get(&probe_url)
        .header("X-Colab-Runtime-Proxy-Token", &runtime_token)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|e| format!("Colab runtime proxy unreachable: {e}"))?;
    if probe.status() == reqwest::StatusCode::UNAUTHORIZED
        || probe.status() == reqwest::StatusCode::FORBIDDEN
        || probe.status() == reqwest::StatusCode::NOT_FOUND
    {
        return Err(format!(
            "Colab runtime HTTP proxy returned HTTP {}",
            probe.status()
        ));
    }

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", local_port))
        .await
        .map_err(|e| format!("Failed binding local proxy port 127.0.0.1:{local_port}: {e}"))?;
    let client = state.http_client.clone();
    let app = axum::Router::new().fallback(axum::routing::any(
        move |req: axum::extract::Request| {
            let client = client.clone();
            let base = upstream_base.clone();
            let token = runtime_token.clone();
            async move {
                use axum::response::IntoResponse;
                use futures_util::StreamExt;
                let method = req.method().clone();
                let path_q = req
                    .uri()
                    .path_and_query()
                    .map(|p| p.as_str())
                    .unwrap_or("/");
                let target = format!("{base}{path_q}");
                let mut builder = client
                    .request(method, &target)
                    .header("X-Colab-Runtime-Proxy-Token", &token);
                for (name, val) in req.headers() {
                    if name == axum::http::header::HOST
                        || name == axum::http::header::CONNECTION
                        || name == axum::http::header::CONTENT_LENGTH
                    {
                        continue;
                    }
                    builder = builder.header(name, val);
                }
                let body_bytes = match axum::body::to_bytes(req.into_body(), 128 * 1024 * 1024).await
                {
                    Ok(b) => b,
                    Err(e) => {
                        return (axum::http::StatusCode::BAD_REQUEST, e.to_string())
                            .into_response()
                    }
                };
                if !body_bytes.is_empty() {
                    builder = builder.body(body_bytes);
                }
                match builder.send().await {
                    Ok(resp) => {
                        let status = resp.status();
                        let mut out_headers = axum::http::HeaderMap::new();
                        for (k, v) in resp.headers() {
                            if k != axum::http::header::TRANSFER_ENCODING {
                                out_headers.insert(k.clone(), v.clone());
                            }
                        }
                        let stream = resp
                            .bytes_stream()
                            .map(|res| res.map_err(std::io::Error::other));
                        (status, out_headers, axum::body::Body::from_stream(stream))
                            .into_response()
                    }
                    Err(e) => (
                        axum::http::StatusCode::BAD_GATEWAY,
                        format!("Upstream proxy error: {e}"),
                    )
                        .into_response(),
                }
            }
        },
    ));

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    state.proxy_tunnels.lock().await.insert(service, handle);
    Ok(())
}

pub(crate) async fn kill_tunnel(state: &Arc<AppState>, service: ServiceId) {
    let removed = {
        let mut tunnels = state.tunnels.lock().await;
        tunnels.remove(&service)
    };
    if let Some(mut managed) = removed {
        managed.kill_group().await;
    }
    let removed_proxy = {
        let mut proxies = state.proxy_tunnels.lock().await;
        proxies.remove(&service)
    };
    if let Some(handle) = removed_proxy {
        handle.abort();
    }
}

pub async fn ensure_tunnel_healthy(
    state: &Arc<AppState>,
    service: ServiceId,
) -> Result<u16, String> {
    let (local_port, session_name) = {
        let services = state.services.read().await;
        let rt = services.get(&service);
        (
            rt.map(|r| r.local_port)
                .unwrap_or_else(|| service.default_local_port()),
            rt.map(|r| r.session_name.clone())
                .unwrap_or_else(|| service.session_name()),
        )
    };

    // Reap exited tunnel process if tracked
    let dead_tunnel = {
        let mut tunnels = state.tunnels.lock().await;
        if let Some(managed) = tunnels.get_mut(&service) {
            matches!(managed.try_wait(), Ok(Some(_)))
        } else {
            false
        }
    };
    if dead_tunnel {
        kill_tunnel(state, service).await;
        let mut services = state.services.write().await;
        if let Some(rt) = services.get_mut(&service) {
            rt.tunnel_connected = false;
        }
    }

    // Probe local /health
    let health_url = format!("http://127.0.0.1:{local_port}/health");
    if let Ok(resp) = state
        .http_client
        .get(&health_url)
        .timeout(Duration::from_secs(3))
        .send()
        .await
    {
        if resp.status().is_success() {
            let body = resp.text().await.unwrap_or_default();
            if let Ok(health) = serde_json::from_str::<WorkerHealthResponse>(&body) {
                match evaluate_worker_health(&health) {
                    WorkerHealthEval::Ready => {
                        let resources = extract_vm_resources_from_health(&health);
                        if resources.is_some() {
                            state.update_service_resources(service, resources).await;
                        }
                        return Ok(local_port);
                    }
                    WorkerHealthEval::Loading { .. } => {
                        return Err("MODEL_LOADING: Model still loading...".to_string());
                    }
                    WorkerHealthEval::Error(err_msg) => {
                        {
                            let mut services = state.services.write().await;
                            if let Some(rt) = services.get_mut(&service) {
                                rt.status = ServiceStatus::Error;
                                rt.tunnel_connected = false;
                                rt.error_message = Some(err_msg.clone());
                                rt.clear_telemetry();
                            }
                        }
                        state.emit_service_state(service).await;
                        return Err(err_msg);
                    }
                }
            }
            return Ok(local_port);
        }
    }

    // Health probe failed
    {
        let mut services = state.services.write().await;
        if let Some(rt) = services.get_mut(&service) {
            rt.tunnel_connected = false;
        }
    }

    let auto_wake = state.config.read().await.auto_wake;
    if auto_wake {
        // Attempt lightweight tunnel-only reconnect if Colab session is still alive
        if let (Some(invoker), Ok(sessions)) =
            (resolve_colab_invoker(), list_sessions_for_state(state).await)
        {
            if sessions.iter().any(|s| s.name == session_name) {
                state
                    .metrics
                    .tunnel_reconnects_total
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let remote_port = service.remote_port();
                let mut ssh_reconnected = false;
                if spawn_tunnel(state, service, &invoker, &session_name, local_port, remote_port)
                    .await
                    .is_ok()
                {
                    for _ in 0..10 {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        let tunnel_exited = {
                            let mut tunnels = state.tunnels.lock().await;
                            match tunnels.get_mut(&service) {
                                Some(managed) => matches!(managed.try_wait(), Ok(Some(_))),
                                None => true,
                            }
                        };
                        if tunnel_exited {
                            break;
                        }
                        if let Ok(resp) = state
                            .http_client
                            .get(&health_url)
                            .timeout(Duration::from_secs(2))
                            .send()
                            .await
                        {
                            if resp.status().is_success() {
                                ssh_reconnected = true;
                                break;
                            }
                        }
                    }
                }
                if !ssh_reconnected {
                    let _ = spawn_http_proxy_tunnel_fallback(
                        state,
                        service,
                        &session_name,
                        local_port,
                        remote_port,
                    )
                    .await;
                }
                if let Ok(resp) = state
                    .http_client
                    .get(&health_url)
                    .timeout(Duration::from_secs(2))
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        let body = resp.text().await.unwrap_or_default();
                        if let Ok(health) =
                            serde_json::from_str::<WorkerHealthResponse>(&body)
                        {
                            match evaluate_worker_health(&health) {
                                WorkerHealthEval::Ready => {
                                    let resources =
                                        extract_vm_resources_from_health(&health);
                                    {
                                        let mut services = state.services.write().await;
                                        if let Some(rt) = services.get_mut(&service) {
                                            rt.status = ServiceStatus::Running;
                                            rt.tunnel_connected = true;
                                            rt.error_message = None;
                                            if resources.is_some() {
                                                rt.resources = resources;
                                            }
                                        }
                                    }
                                    state.emit_service_state(service).await;
                                    return Ok(local_port);
                                }
                                WorkerHealthEval::Loading { .. } => {
                                    return Err(
                                        "MODEL_LOADING: Model still loading...".to_string(),
                                    );
                                }
                                WorkerHealthEval::Error(err_msg) => {
                                    {
                                        let mut services = state.services.write().await;
                                        if let Some(rt) = services.get_mut(&service) {
                                            rt.status = ServiceStatus::Error;
                                            rt.tunnel_connected = false;
                                            rt.error_message = Some(err_msg.clone());
                                            rt.clear_telemetry();
                                        }
                                    }
                                    state.emit_service_state(service).await;
                                    return Err(err_msg);
                                }
                            }
                        }
                        return Ok(local_port);
                    }
                }
            }
        }

        // Fall back to full service start/re-upload/re-launch
        if let Err(err) = start_service_with_options(state, service, None, None, None).await {
            let mut services = state.services.write().await;
            if let Some(rt) = services.get_mut(&service) {
                if !matches!(rt.status, ServiceStatus::Stopping | ServiceStatus::Sleeping) {
                    rt.status = ServiceStatus::Error;
                    rt.tunnel_connected = false;
                    rt.error_message = Some(err.clone());
                }
                rt.clear_telemetry();
            }
            drop(services);
            state.emit_service_state(service).await;
            return Err(err);
        }

        let updated_port = state
            .services
            .read()
            .await
            .get(&service)
            .map(|r| r.local_port)
            .unwrap_or(local_port);
        return Ok(updated_port);
    }

    let err_msg = format!(
        "Tunnel or worker for `{service}` is unreachable on 127.0.0.1:{local_port} and auto_wake is disabled."
    );
    {
        let mut services = state.services.write().await;
        if let Some(rt) = services.get_mut(&service) {
            rt.status = ServiceStatus::Error;
            rt.tunnel_connected = false;
            rt.error_message = Some(err_msg.clone());
            rt.clear_telemetry();
        }
    }
    state.emit_service_state(service).await;
    Err(err_msg)
}

/// Prefix of the service error set when `colab stop` failed and the VM may still be running.
pub(crate) const STOP_FAILED_PREFIX: &str = "Failed to stop Colab VM";

pub async fn stop_service(state: &Arc<AppState>, service: ServiceId) -> Result<(), String> {
    stop_service_inner(state, service, true).await
}

/// [`stop_service`] with an explicit reason for the Blender pre-stop hook (idle stop, D9
/// orphan stop, ...). Public because `stop_service_inner*` is private to `colab`.
pub async fn stop_service_with_reason(
    state: &Arc<AppState>,
    service: ServiceId,
    reason: PreStopReason,
) -> Result<(), String> {
    stop_service_inner_with_reason(state, service, true, reason).await
}

pub async fn stop_services(state: &Arc<AppState>, services: Vec<ServiceId>) -> Result<(), String> {
    let mut unique: Vec<ServiceId> = Vec::new();
    for svc in services {
        if !unique.contains(&svc) {
            unique.push(svc);
        }
    }
    if unique.is_empty() {
        return Ok(());
    }

    let mut handles = Vec::with_capacity(unique.len());
    for svc in unique {
        let st = Arc::clone(state);
        handles.push((
            svc,
            tokio::spawn(async move { stop_service_inner(&st, svc, false).await }),
        ));
    }

    let mut outcomes: Vec<(ServiceId, Result<(), String>)> = Vec::with_capacity(handles.len());
    for (svc, handle) in handles {
        let res = match handle.await {
            Ok(inner) => inner,
            Err(e) => Err(format!("task failed ({e})")),
        };
        outcomes.push((svc, res));
    }

    refresh_usage_best_effort(state, "stop_services").await;
    if let Some(msg) = format_stop_failures(&outcomes) {
        return Err(msg);
    }
    Ok(())
}

pub(super) fn format_stop_failures(outcomes: &[(ServiceId, Result<(), String>)]) -> Option<String> {
    let failures: Vec<String> = outcomes
        .iter()
        .filter_map(|(svc, res)| res.as_ref().err().map(|e| format!("{svc}: {e}")))
        .collect();
    if failures.is_empty() {
        None
    } else {
        Some(format!("Failed to stop service(s): {}", failures.join("; ")))
    }
}

pub(super) async fn stop_service_inner(
    state: &Arc<AppState>,
    service: ServiceId,
    refresh_usage: bool,
) -> Result<(), String> {
    stop_service_inner_with_reason(state, service, refresh_usage, PreStopReason::User).await
}

/// Whether a stop that found the service in `prev` runs the Blender pre-stop hook (flush +
/// rescue). Running and Error both may hold an unsaved scene on a live VM; a second stop
/// (`Stopping`), a stop during boot (`Starting`) and a stop of a sleeping service do not.
pub(crate) fn runs_blender_pre_stop(service: ServiceId, prev: ServiceStatus) -> bool {
    service == ServiceId::Blender && matches!(prev, ServiceStatus::Running | ServiceStatus::Error)
}

/// Single stop path for every caller. `reason` selects the Blender pre-stop budget.
///
/// Order (plan §2.7): read `prev` and mark `Stopping` (the watchdog, idle stop and the Blender
/// proxy then leave the service alone) -> Blender pre-stop hook while the tunnel, local port
/// and worker token still exist -> tear down the tunnel -> `colab stop`.
pub(super) async fn stop_service_inner_with_reason(
    state: &Arc<AppState>,
    service: ServiceId,
    refresh_usage: bool,
    reason: PreStopReason,
) -> Result<(), String> {
    let (prev, prev_stage) = {
        let mut services = state.services.write().await;
        if let Some(rt) = services.get_mut(&service) {
            let prev = rt.status;
            let prev_stage = rt.progress.stage;
            rt.status = ServiceStatus::Stopping;
            (Some(prev), Some(prev_stage))
        } else {
            (None, None)
        }
    };
    let cancelled_during_access_check =
        prev == Some(ServiceStatus::Starting) && prev_stage == Some(BootStage::CheckingAccess);
    // Whether a VM may exist for this service; decides if a failed `colab stop` is an error.
    let had_vm = !cancelled_during_access_check && prev.is_some_and(|p| p != ServiceStatus::Sleeping);
    state.notify_service_cancel(service);
    state.emit_service_state(service).await;

    if let Some(prev) = prev.filter(|p| runs_blender_pre_stop(service, *p)) {
        crate::blender_gateway::pre_stop(state, reason, prev).await;
    }

    let any_active_while_stopping = {
        let services = state.services.read().await;
        services
            .values()
            .any(|s| matches!(s.status, ServiceStatus::Running | ServiceStatus::Starting))
    };
    if !any_active_while_stopping {
        state.cancel_pending_drive_auth().await;
    } else {
        state.cancel_pending_drive_auth_for_service(service).await;
    }

    state
        .push_log(
            Some(service),
            LogLevel::Info,
            format!("Stopping service {service} and tearing down tunnel..."),
        )
        .await;

    kill_tunnel(state, service).await;

    // Wait for any cancelled start_service_with_options call to drop start_locks before running
    // `colab stop` and resetting state to Sleeping, preventing a queued start from racing stop.
    let start_lock = state.start_locks.get(&service).cloned();
    let _start_guard = match start_lock {
        Some(ref lock) => Some(lock.lock().await),
        None => None,
    };

    // Cancelling a pending Hugging Face access check happens before any VM allocation or adoption:
    // do not issue `colab stop` (which could touch an unrelated preexisting session).
    let (stop_res, session_gone, stop_failure) = if cancelled_during_access_check {
        (Ok(()), false, None)
    } else {
        let session_name = service.session_name();
        let stop_args = vec!["stop".to_string(), "-s".to_string(), session_name];
        let stop_res = run_colab_streaming_inner(state, service, &stop_args, 30, false).await;
        // A "not found"/404 means the session is already gone, which is what we wanted.
        let session_gone = stop_res
            .as_ref()
            .err()
            .map(|e| {
                let lower = e.to_ascii_lowercase();
                lower.contains("404") || lower.contains("not found")
            })
            .unwrap_or(false);
        // Any other failure (network/backend outage, timeout, auth) leaves the VM possibly running
        // and billing. Don't report that as Sleeping/success: surface it so the user (or the
        // watchdog's reconciliation and CU guardrail) can retry.
        let stop_failure = match &stop_res {
            Err(e) if had_vm && !session_gone => Some(format!(
                "{STOP_FAILED_PREFIX} `{}`: {e}. It may still be running and consuming compute units; retry Stop.",
                service.session_name()
            )),
            _ => None,
        };
        (stop_res, session_gone, stop_failure)
    };

    {
        let mut services = state.services.write().await;
        if let Some(rt) = services.get_mut(&service) {
            rt.status = if stop_failure.is_some() {
                ServiceStatus::Error
            } else {
                ServiceStatus::Sleeping
            };
            rt.fallback_from_model_id = None;
            rt.started_at = None;
            rt.tunnel_connected = false;
            rt.error_message = stop_failure.clone();
            rt.clear_telemetry();
        }
    }
    if service == ServiceId::Blender && stop_failure.is_none() {
        // The VM is gone: its worker token is useless and its scene details are stale. The last
        // rescue stays visible (and in `blender_last_rescue`). After a failed stop the VM may
        // still run, so token and dirty state are kept for the retry's rescue.
        state.set_blender_worker_token(None);
        let last_rescue = state.blender_last_rescue();
        state.set_blender_meta(last_rescue.map(|r| crate::state::BlenderRuntimeMeta {
            last_rescue: Some(r),
            ..Default::default()
        }));
    }
    match &stop_failure {
        Some(msg) => {
            state
                .set_boot_stage(service, BootStage::Error, None, Some(msg.clone()), None)
                .await
        }
        None => {
            state
                .set_boot_stage(service, BootStage::Idle, None, None, None)
                .await
        }
    }

    let any_active_left = {
        let services = state.services.read().await;
        services
            .values()
            .any(|s| matches!(s.status, ServiceStatus::Running | ServiceStatus::Starting))
    };
    if !any_active_left {
        state.reset_drive_to_idle().await;
    }

    if let Some(msg) = stop_failure {
        state
            .push_log(Some(service), LogLevel::Error, msg.clone())
            .await;
        state.emit_service_state(service).await;
        if refresh_usage {
            refresh_usage_best_effort(state, &format!("stop_service:{service}")).await;
        }
        return Err(msg);
    }

    if let Err(e) = stop_res {
        if session_gone {
            let _ = list_sessions_for_state(state).await;
            state
                .push_log(
                    Some(service),
                    LogLevel::Info,
                    format!("Session `{}` already gone (404); pruned stale CLI state.", service.session_name()),
                )
                .await;
        } else {
            state
                .push_log(
                    Some(service),
                    LogLevel::Warn,
                    format!("`colab stop` reported: {e}"),
                )
                .await;
        }
    } else {
        state
            .push_log(
                Some(service),
                LogLevel::Info,
                format!("Service {service} stopped cleanly."),
            )
            .await;
    }

    if refresh_usage {
        refresh_usage_best_effort(state, &format!("stop_service:{service}")).await;
    }

    Ok(())
}

pub async fn kill_all_vms(state: &Arc<AppState>) -> Result<(), String> {
    kill_all_vms_with_reason(state, PreStopReason::KillAll).await
}

/// [`kill_all_vms`] with an explicit reason (the CU guardrail passes `Guardrail`).
pub async fn kill_all_vms_with_reason(
    state: &Arc<AppState>,
    reason: PreStopReason,
) -> Result<(), String> {
    state.cancel_pending_drive_auth().await;
    // A machine request still searching would be assigned a new paid VM right after this sweep.
    super::machine_request::cancel(state).await;
    state
        .push_log(
            None,
            LogLevel::Warn,
            "Kill All VMs triggered — terminating all tunnels and Colab sessions...",
        )
        .await;

    let mut handles = Vec::new();
    for svc in ServiceId::all() {
        let st = Arc::clone(state);
        handles.push((
            svc,
            tokio::spawn(
                async move { stop_service_inner_with_reason(&st, svc, false, reason).await },
            ),
        ));
    }
    let mut failures: Vec<String> = Vec::new();
    for (svc, h) in handles {
        match h.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => failures.push(format!("{svc}: {e}")),
            Err(e) => failures.push(format!("{svc}: task failed ({e})")),
        }
    }

    // Also sweep any stray colabdash-* sessions reported by `colab sessions`
    let auth = state.active_account_context().await;
    match list_sessions_for_state(state).await {
        Ok(active) => {
            for sess in active {
                if !sess.name.starts_with("colabdash-") {
                    continue;
                }
                let res = run_colab_capture_with_auth_and_pgids(
                    &["stop", "-s", &sess.name],
                    20,
                    auth.as_ref(),
                    Some(Arc::clone(&state.child_pgids)),
                )
                .await;
                let failure = match res {
                    Ok((true, stdout, _)) if !stdout.contains("not found") => None,
                    Ok((_, stdout, stderr)) => {
                        let detail = if stderr.trim().is_empty() {
                            stdout.trim().to_string()
                        } else {
                            stderr.trim().to_string()
                        };
                        let lower = detail.to_ascii_lowercase();
                        if lower.contains("not found") || lower.contains("404") {
                            None
                        } else {
                            Some(detail)
                        }
                    }
                    Err(e) => Some(e),
                };
                match failure {
                    None => {
                        state
                            .push_log(
                                None,
                                LogLevel::Info,
                                format!("Stopped stray managed session `{}`", sess.name),
                            )
                            .await
                    }
                    Some(detail) => {
                        let msg = format!("stray session `{}`: {detail}", sess.name);
                        state
                            .push_log(
                                None,
                                LogLevel::Error,
                                format!("Failed to stop {msg}"),
                            )
                            .await;
                        failures.push(msg);
                    }
                }
            }
        }
        Err(e) => {
            state
                .push_log(
                    None,
                    LogLevel::Warn,
                    format!("Kill All VMs could not list sessions to sweep stray VMs: {e}"),
                )
                .await;
        }
    }

    state.reset_drive_to_idle().await;
    refresh_usage_best_effort(state, "kill_all_vms").await;

    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{}: {}",
            crate::errors::KILL_ALL_PARTIAL_PREFIX,
            failures.join("; ")
        ))
    }
}

