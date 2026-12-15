use super::cli::{
    is_service_cancelled, run_colab_capture_inner_with_auth_and_pgids, run_colab_streaming,
    wait_for_service_cancel,
};
use super::{
    ssh_launch_timeout_secs, DEFAULT_EXEC_LAUNCH_TIMEOUT_SECS, MAX_SSH_LAUNCH_ATTEMPTS,
};
use crate::accounts::ColabAccountContext;
use crate::config::ServiceId;
use crate::state::{AppState, LogLevel};
use std::sync::Arc;
use std::time::Duration;

pub(super) fn shell_escape_single(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(super) fn append_default_lora_env(env_parts: &mut Vec<String>, default_lora: Option<&str>) {
    if let Some(lora) = default_lora.map(str::trim).filter(|s| !s.is_empty()) {
        env_parts.push(format!("LORA_REPO={}", shell_escape_single(lora)));
    }
}

pub(super) const REMOTE_FD_CLEANUP: &str = "if [ -d /proc/$$/fd ]; then for fd in /proc/$$/fd/*; do fd=${fd##*/}; case \"$fd\" in *[!0-9]*|0|1|2|'') ;; *) eval \"exec ${fd}>&-\" 2>/dev/null || true;; esac; done; else for fd in 3 4 5 6 7 8 9; do eval \"exec ${fd}>&-\" 2>/dev/null || true; done; fi";

fn build_worker_inner_command(
    remote_script: &str,
    remote_port: u16,
    hf_repo: &str,
    pip_pkgs: &str,
    env_parts: &[String],
    cache_flag: &str,
) -> String {
    // When Google Drive cache is mounted, reuse Drive pip/uv wheelhouse cache and pin
    // Colab's preinstalled CUDA/PyTorch/numpy base stack in /tmp/colab_constraints.txt
    // so installs go cleanly to local NVMe in seconds with zero ABI conflicts or FUSE PYTHONPATH slowdowns.
    let drive_root = env_parts
        .iter()
        .find_map(|p| p.strip_prefix("COLAB_DRIVE_CACHE_ROOT="))
        .or_else(|| env_parts.iter().find_map(|p| p.strip_prefix("HF_HOME=")))
        .map(|raw| raw.trim_matches('\'').trim_end_matches('/').to_string());

    let install_cmd = if let Some(root) = drive_root {
        let pip_dir = format!("{root}/pip");
        let uv_cache_dir = format!("{root}/uv-cache");
        let uv_bin = format!("{root}/bin/uv");
        let wheel_base = format!("{root}/wheelhouse");
        let constraints_cmd = "pip freeze 2>/dev/null | grep -iE '^(torch|torchaudio|torchvision|nvidia-|triton|numpy)==' > /tmp/colab_constraints.txt || true";
        format!(
            "mkdir -p {pip_d} {uv_d} {wheel_b} && {constraints_cmd} && PY_TAG=$(python3 -c 'import sys;print(f\"cp{{sys.version_info.major}}{{sys.version_info.minor}}\")') && WHEEL_DIR={wheel_b}/\"$PY_TAG\" && mkdir -p \"$WHEEL_DIR\" && ( ( [ -x {uv_b} ] && {uv_b} pip install --system --no-break-system-packages -q --cache-dir {uv_d} -c /tmp/colab_constraints.txt --find-links \"$WHEEL_DIR\" {pip_pkgs} ) || ( PIP_CACHE_DIR={pip_d} pip install -q -c /tmp/colab_constraints.txt --find-links \"$WHEEL_DIR\" {pip_pkgs} ) || ( PIP_CACHE_DIR={pip_d} pip install -q {pip_pkgs} ) )",
            pip_d = shell_escape_single(&pip_dir),
            uv_d = shell_escape_single(&uv_cache_dir),
            wheel_b = shell_escape_single(&wheel_base),
            uv_b = shell_escape_single(&uv_bin),
        )
    } else {
        format!("pip install -q {pip_pkgs}")
    };

    format!(
        "{REMOTE_FD_CLEANUP}; {install_cmd} && exec env {envs} python3 {remote} --host 127.0.0.1 --port {remote_port} --model {model}{cache_flag}",
        envs = env_parts.join(" "),
        remote = shell_escape_single(remote_script),
        model = shell_escape_single(hf_repo),
    )
}

pub fn build_remote_launch_command(
    service: ServiceId,
    remote_script: &str,
    remote_port: u16,
    hf_repo: &str,
    pip_pkgs: &str,
    env_parts: &[String],
    cache_flag: &str,
) -> String {
    let svc = service.as_str();
    let pid_file = format!("/content/logs/{svc}.pid");
    let log_file = format!("/content/logs/{svc}.log");
    let inner = build_worker_inner_command(
        remote_script,
        remote_port,
        hf_repo,
        pip_pkgs,
        env_parts,
        cache_flag,
    );
    format!(
        "{{ mkdir -p /content/logs && PIDFILE={pid} && if [ -f \"$PIDFILE\" ]; then kill \"$(cat \"$PIDFILE\")\" 2>/dev/null || true; rm -f \"$PIDFILE\"; fi; }} || exit 1; setsid nohup bash -c {inner_escaped} </dev/null >{log} 2>&1 & echo $! > \"$PIDFILE\"; disown $! 2>/dev/null || true",
        pid = shell_escape_single(&pid_file),
        inner_escaped = shell_escape_single(&inner),
        log = shell_escape_single(&log_file),
    )
}

pub fn build_remote_exec_launch_script(
    service: ServiceId,
    remote_script: &str,
    remote_port: u16,
    hf_repo: &str,
    pip_pkgs: &str,
    env_parts: &[String],
    cache_flag: &str,
) -> String {
    let svc = service.as_str();
    let pid_file = format!("/content/logs/{svc}.pid");
    let log_file = format!("/content/logs/{svc}.log");
    let inner = build_worker_inner_command(
        remote_script,
        remote_port,
        hf_repo,
        pip_pkgs,
        env_parts,
        cache_flag,
    );
    let pid_json = serde_json::to_string(&pid_file).unwrap_or_else(|_| format!("{pid_file:?}"));
    let log_json = serde_json::to_string(&log_file).unwrap_or_else(|_| format!("{log_file:?}"));
    let cmd_json = serde_json::to_string(&inner).unwrap_or_else(|_| format!("{inner:?}"));
    format!(
        r#"import os, signal, subprocess
os.makedirs('/content/logs', exist_ok=True)
pidfile = {pid_json}
logfile = {log_json}
if os.path.exists(pidfile):
    try:
        old_pid = int(open(pidfile).read().strip())
        os.kill(old_pid, signal.SIGKILL)
    except Exception:
        pass
    try:
        os.remove(pidfile)
    except Exception:
        pass
cmd = {cmd_json}
with open(logfile, 'ab') as logf:
    proc = subprocess.Popen(
        ['bash', '-lc', cmd],
        stdin=subprocess.DEVNULL,
        stdout=logf,
        stderr=subprocess.STDOUT,
        start_new_session=True,
        close_fds=True,
    )
with open(pidfile, 'w') as pf:
    pf.write(str(proc.pid))
print('__COLAB_EXEC_LAUNCH__' + str(proc.pid))
"#
    )
}

pub(super) fn exec_launch_succeeded(stdout: &str, stderr: &str) -> bool {
    let out_trimmed = stdout.trim();
    let err_lower = stderr.to_ascii_lowercase();
    if err_lower.contains("traceback") {
        return false;
    }
    stdout.contains("__COLAB_EXEC_LAUNCH__") || out_trimmed == "ok"
}

pub(super) struct RemoteWorkerLaunchParams<'a> {
    pub state: &'a Arc<AppState>,
    pub service: ServiceId,
    pub session_name: &'a str,
    pub remote_script: &'a str,
    pub remote_port: u16,
    pub hf_repo: &'a str,
    pub pip_pkgs: &'a str,
    pub env_parts: &'a [String],
    pub cache_flag: &'a str,
    pub auth: Option<&'a ColabAccountContext>,
}

pub(super) async fn launch_remote_worker(
    params: RemoteWorkerLaunchParams<'_>,
) -> Result<(), String> {
    let RemoteWorkerLaunchParams {
        state,
        service,
        session_name,
        remote_script,
        remote_port,
        hf_repo,
        pip_pkgs,
        env_parts,
        cache_flag,
        auth,
    } = params;
    let mut cancel_rx = state.subscribe_service_cancel(service);
    if is_service_cancelled(state, service).await {
        return Err("Startup cancelled by user".to_string());
    }

    // 1. Heal/pin stale kernel_id before `colab exec` so container recycles don't leak kernels.
    crate::machines::heal_session_kernel(state, Some(service), session_name).await;

    // 2. Primary path: `colab exec` (zero SSH gateway handshake latency; avoids SSH 403/502 stalls).
    let exec_script = build_remote_exec_launch_script(
        service,
        remote_script,
        remote_port,
        hf_repo,
        pip_pkgs,
        env_parts,
        cache_flag,
    );
    let exec_res = run_colab_capture_inner_with_auth_and_pgids(
        &["exec", "-s", session_name, "--timeout", "20"],
        Some(exec_script.as_bytes()),
        DEFAULT_EXEC_LAUNCH_TIMEOUT_SECS,
        Some((state, service, cancel_rx.clone(), true)),
        auth,
        Some(Arc::clone(&state.child_pgids)),
    )
    .await;

    let last_exec_err = match exec_res {
        Ok((true, stdout, stderr)) if exec_launch_succeeded(&stdout, &stderr) => {
            return Ok(());
        }
        Ok((true, stdout, stderr)) => {
            let detail = if !stderr.trim().is_empty() {
                stderr.trim().to_string()
            } else {
                stdout.trim().to_string()
            };
            format!(
                "`colab exec` exited 0 without launch marker (__COLAB_EXEC_LAUNCH__): {detail}"
            )
        }
        Ok((false, stdout, stderr)) => {
            if !stderr.trim().is_empty() {
                stderr.trim().to_string()
            } else {
                stdout.trim().to_string()
            }
        }
        Err(exec_err) => {
            if exec_err == "Startup cancelled by user" {
                return Err(exec_err);
            }
            exec_err
        }
    };

    if is_service_cancelled(state, service).await {
        return Err("Startup cancelled by user".to_string());
    }

    state
        .push_log(
            Some(service),
            LogLevel::Warn,
            format!("`colab exec` worker launch failed ({last_exec_err}); falling back to `colab ssh`..."),
        )
        .await;

    // 2. Fallback path: `colab ssh`
    let remote_cmd = build_remote_launch_command(
        service,
        remote_script,
        remote_port,
        hf_repo,
        pip_pkgs,
        env_parts,
        cache_flag,
    );
    let launch_args = vec![
        "ssh".to_string(),
        "-s".to_string(),
        session_name.to_string(),
        "--".to_string(),
        "bash".to_string(),
        "-lc".to_string(),
        remote_cmd,
    ];
    let ssh_timeout = ssh_launch_timeout_secs();
    let mut last_ssh_err = String::new();

    for attempt in 1..=MAX_SSH_LAUNCH_ATTEMPTS {
        match run_colab_streaming(state, service, &launch_args, ssh_timeout).await {
            Ok(()) => return Ok(()),
            Err(err) => {
                if err == "Startup cancelled by user" || is_service_cancelled(state, service).await
                {
                    return Err("Startup cancelled by user".to_string());
                }
                last_ssh_err = err.clone();
                if err.contains("timed out after") {
                    break;
                }
                if attempt < MAX_SSH_LAUNCH_ATTEMPTS {
                    state
                        .push_log(
                            Some(service),
                            LogLevel::Warn,
                            format!(
                                "SSH worker launch fallback attempt {attempt}/{MAX_SSH_LAUNCH_ATTEMPTS} failed ({err}); retrying in 2s..."
                            ),
                        )
                        .await;
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                        _ = wait_for_service_cancel(&mut cancel_rx, state, service) => {
                            return Err("Startup cancelled by user".to_string());
                        }
                    }
                }
            }
        }
    }

    Err(format!(
        "colab exec failed: {last_exec_err}; ssh fallback also failed: {last_ssh_err}"
    ))
}

const REQ_QWEN_VL: &str = include_str!("../../../colab-workers/requirements/qwen_vl.txt");
const REQ_FLUX: &str = include_str!("../../../colab-workers/requirements/flux.txt");
const REQ_TTS_BASE: &str = include_str!("../../../colab-workers/requirements/tts_base.txt");
const REQ_TTS_XTTS: &str = include_str!("../../../colab-workers/requirements/tts_xtts.txt");
const REQ_TTS_CHATTERBOX: &str =
    include_str!("../../../colab-workers/requirements/tts_chatterbox.txt");
const REQ_TTS_KOKORO: &str = include_str!("../../../colab-workers/requirements/tts_kokoro.txt");
const REQ_TTS_QWEN3: &str = include_str!("../../../colab-workers/requirements/tts_qwen3.txt");
const REQ_TTS_F5: &str = include_str!("../../../colab-workers/requirements/tts_f5.txt");
const REQ_TTS_PIPER: &str = include_str!("../../../colab-workers/requirements/tts_piper.txt");
const REQ_BLENDER: &str = include_str!("../../../colab-workers/requirements/blender.txt");

/// Converts a requirements file into shell-ready `pip install` arguments. Comments and blank
/// lines are skipped; specifiers containing shell metacharacters (`>`, `<`, `=`, ...) are
/// single-quoted.
pub fn requirements_to_pip_args(contents: &str) -> String {
    contents
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            if l.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            {
                l.to_string()
            } else {
                shell_escape_single(l)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Pip arguments for a service; versions come from `colab-workers/requirements/*.txt`.
pub fn pip_packages_for_service(service: ServiceId, model_id: &str, hf_repo: &str) -> String {
    match service {
        ServiceId::QwenVl => requirements_to_pip_args(REQ_QWEN_VL),
        ServiceId::Flux => requirements_to_pip_args(REQ_FLUX),
        ServiceId::TtsTr => {
            let lower = format!("{} {}", model_id.to_ascii_lowercase(), hf_repo.to_ascii_lowercase());
            let extra: &[&str] = if lower.contains("xtts") {
                &[REQ_TTS_XTTS]
            } else if lower.contains("chatterbox") {
                &[REQ_TTS_CHATTERBOX]
            } else if lower.contains("kokoro") {
                &[REQ_TTS_KOKORO]
            } else if lower.contains("qwen3-tts")
                || lower.contains("qwen3_tts")
                || (lower.contains("qwen") && lower.contains("tts"))
            {
                &[REQ_TTS_QWEN3]
            } else if lower.contains("f5") {
                &[REQ_TTS_F5]
            } else if lower.contains("piper") || lower.contains("dfki") {
                &[REQ_TTS_PIPER]
            } else if lower.contains("mms") {
                &[]
            } else {
                &[REQ_TTS_XTTS, REQ_TTS_PIPER]
            };
            let mut out = requirements_to_pip_args(REQ_TTS_BASE);
            for e in extra {
                out.push(' ');
                out.push_str(&requirements_to_pip_args(e));
            }
            out
        }
        // Blender is a pinned download.blender.org build fetched by the worker itself; pip only
        // brings the HTTP layer.
        ServiceId::Blender => requirements_to_pip_args(REQ_BLENDER),
    }
}

/// Pip arguments for a specific catalog/custom model, honoring validated `model_format` hints
/// (e.g., `piper_onnx` needs `piper-tts`, while `vits_safetensors` only needs the base stack).
pub fn pip_packages_for_model(
    service: ServiceId,
    model_id: &str,
    hf_repo: &str,
    model_format: Option<&str>,
) -> String {
    if service == ServiceId::TtsTr {
        if let Some(fmt) = model_format.map(str::trim) {
            if fmt == super::model_validation::FORMAT_PIPER_ONNX {
                let mut out = requirements_to_pip_args(REQ_TTS_BASE);
                out.push(' ');
                out.push_str(&requirements_to_pip_args(REQ_TTS_PIPER));
                return out;
            }
            if fmt == super::model_validation::FORMAT_VITS_SAFETENSORS {
                return requirements_to_pip_args(REQ_TTS_BASE);
            }
        }
        if hf_repo.to_ascii_lowercase().ends_with(".onnx") {
            let mut out = requirements_to_pip_args(REQ_TTS_BASE);
            out.push(' ');
            out.push_str(&requirements_to_pip_args(REQ_TTS_PIPER));
            return out;
        }
    }
    pip_packages_for_service(service, model_id, hf_repo)
}

