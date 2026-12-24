use super::backend::list_sessions_for_state;
use super::cli::{
    is_service_cancelled, list_sessions_with_auth_and_pgids,
    refresh_usage_best_effort, resolve_colab_invoker, run_colab_capture_with_auth_and_pgids,
    run_colab_capture_with_stdin_auth_and_pgids, run_colab_streaming, wait_for_service_cancel,
};
use super::drive::{
    mount_and_verify_drive_for_model, mount_and_verify_drive_with_cancel,
    verify_drive_mounted_with_cancel, DriveMountRequest,
};
use super::hf_preflight::{normalize_remote_worker_hf_error, preflight_hf_model_access};
use super::model_validation::normalize_drive_model_path;
use super::progress::{
    build_drive_cache_env_and_flag, evaluate_worker_health, extract_vm_resources_from_health,
    parse_progress_line, WorkerHealthEval, WorkerHealthResponse,
};
use super::tunnel::{
    blender_reattach_verdict, check_remote_worker_via_exec,
    confirm_blender_token_rotation_via_exec, kill_tunnel, probe_blender_worker_via_exec,
    spawn_http_proxy_tunnel_fallback, spawn_tunnel,
};
use super::worker::{
    append_default_lora_env, launch_remote_worker, pip_packages_for_model, shell_escape_single,
    RemoteWorkerLaunchParams,
};
use super::{tunnel_respawn_allowed, MAX_TUNNEL_SPAWN_ATTEMPTS};
use crate::blender_gateway::PreStopReason;
use crate::config::{locate_workers_dir, GpuType, ServiceId};
use crate::state::{
    AppState, BootStage, DriveStatus, LogLevel, ServiceStatus, VmResources, WorkerToken,
};
use chrono::Utc;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

const PROVISION_INTER_GPU_COOLDOWN_SECS: u64 = 3;
const PROVISION_ATTEMPT_TIMEOUT_SECS: u64 = 300;

pub(super) fn parse_eligible_gpus_from_usage_raw(raw: &str) -> Option<Vec<GpuType>> {
    let parsed: serde_json::Value = serde_json::from_str(raw.trim()).ok()?;
    let arr = parsed.get("eligibleGpus")?.as_array()?;
    let gpus: Vec<GpuType> = arr
        .iter()
        .filter_map(|v| v.as_str().and_then(GpuType::from_str_loose))
        .collect();
    if gpus.is_empty() {
        None
    } else {
        Some(gpus)
    }
}

/// Builds the ordered list of `(GpuType, high_mem)` provisioning attempts.
/// Skips GPUs already held by another active session on the same account (Google Colab
/// returns HTTP 412 on duplicate GPU types, while allowing different GPU types in parallel).
/// Only the GPUs the user selected in `retry_gpus` are added as fallbacks. An empty list means
/// "this GPU only": a start never moves to another (possibly far more expensive) accelerator
/// on its own. The provisioning loop re-reads `retry_gpus` every round, so the user can approve
/// a fallback while the request is still waiting for capacity.
pub(super) fn build_gpu_provision_plan(
    requested: GpuType,
    high_mem: bool,
    eligible_gpus: Option<&[GpuType]>,
    occupied_gpus: &[GpuType],
    retry_gpus: &[GpuType],
) -> Vec<(GpuType, bool)> {
    let mut plan: Vec<(GpuType, bool)> = Vec::new();
    let requested_occupied = occupied_gpus.contains(&requested);

    if !requested_occupied {
        let initial_hm = high_mem && requested.supports_high_mem();
        plan.push((requested, initial_hm));
        if initial_hm {
            plan.push((requested, false));
        }
    }

    for alt in retry_gpus {
        if *alt == requested || occupied_gpus.contains(alt) {
            continue;
        }
        if let Some(elig) = eligible_gpus {
            if !elig.is_empty() && !elig.contains(alt) {
                continue;
            }
        }
        if !plan.iter().any(|(g, _)| g == alt) {
            plan.push((*alt, false));
        }
    }

    if plan.is_empty() {
        plan.push((requested, false));
    }
    plan
}

/// The fallback GPUs currently allowed for `service`: the configured ones plus those approved
/// for this start only (the user can change both mid-start).
pub(super) async fn configured_retry_gpus(state: &Arc<AppState>, service: ServiceId) -> Vec<GpuType> {
    let mut gpus = {
        let cfg = state.config.read().await;
        cfg.services
            .get(&service)
            .map(|s| s.retry_gpus.clone())
            .unwrap_or_default()
    };
    for gpu in once_retry_gpus(state, service) {
        if !gpus.contains(&gpu) {
            gpus.push(gpu);
        }
    }
    gpus
}

fn once_retry_gpus(state: &AppState, service: ServiceId) -> Vec<GpuType> {
    state
        .once_retry_gpus
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&service)
        .cloned()
        .unwrap_or_default()
}

fn clear_once_retry_gpus(state: &AppState, service: ServiceId) {
    state
        .once_retry_gpus
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&service);
}

/// Allows `gpu` as a fallback for the start of `service` that is in progress, without saving
/// it: the next start asks again. Returns the GPUs approved this way so far.
///
/// Blender is refused: its live VM is only reused when its GPU is the configured one or a
/// *saved* fallback, so a VM obtained on a one-time GPU could not be reattached later.
pub async fn approve_fallback_gpu_once(
    state: &Arc<AppState>,
    service: ServiceId,
    gpu: GpuType,
) -> Result<Vec<GpuType>, String> {
    if service == ServiceId::Blender {
        return Err("Blender keeps its VM across starts; save the fallback GPU instead.".to_string());
    }
    let starting = state
        .services
        .read()
        .await
        .get(&service)
        .is_some_and(|s| s.status == ServiceStatus::Starting);
    if !starting {
        return Err(format!("{service} is not starting; there is nothing to approve."));
    }
    let mut guard = state.once_retry_gpus.lock().unwrap_or_else(|e| e.into_inner());
    let list = guard.entry(service).or_default();
    if !list.contains(&gpu) {
        list.push(gpu);
    }
    Ok(list.clone())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AssignErrorKind {
    /// Transient capacity, duplicate-GPU precondition, gateway error, or timeout.
    TransientCapacity,
    /// Backend rejected `--high-mem` (`shape=hm`) on this accelerator (HTTP 400).
    RejectedShape,
    /// Backend rejected the accelerator itself (HTTP 400 on standard shape).
    RejectedAccelerator,
    /// Genuine quota or compute-unit limit (HTTP 403 / 0 CU / compute units).
    QuotaExceeded,
    /// OAuth token expired / revoked (HTTP 401 / invalid_grant).
    AuthExpired,
    /// Unclassified error.
    Other,
}

pub(super) fn classify_assign_error(
    raw: &str,
    high_mem: bool,
    balance_cu: Option<f64>,
) -> AssignErrorKind {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("401")
        || lower.contains("invalid_grant")
        || lower.contains("unauthorized")
        || lower.contains("token expired")
    {
        return AssignErrorKind::AuthExpired;
    }
    if lower.contains("503")
        || lower.contains("service unavailable")
        || lower.contains("502")
        || lower.contains("bad gateway")
        || lower.contains("504")
        || lower.contains("gateway timeout")
        || lower.contains("412")
        || lower.contains("precondition")
        || lower.contains("allocation refused")
        || lower.contains("too many active sessions")
        || lower.contains("capacity")
        || lower.contains("timed out")
        || lower.contains("readtimeout")
        || lower.contains("connection reset")
        || lower.contains("temporarily unavailable")
    {
        return AssignErrorKind::TransientCapacity;
    }
    if lower.contains("backend rejected accelerator")
        || lower.contains("400 bad request")
        || lower.contains("http 400")
        || lower.contains("bad request")
    {
        if high_mem {
            return AssignErrorKind::RejectedShape;
        }
        if balance_cu.is_some_and(|b| b <= 0.0) {
            return AssignErrorKind::QuotaExceeded;
        }
        return AssignErrorKind::RejectedAccelerator;
    }
    if lower.contains("403") || lower.contains("compute units") || lower.contains("quota") {
        return AssignErrorKind::QuotaExceeded;
    }
    AssignErrorKind::Other
}

#[cfg(test)]
pub(super) fn is_retriable_assign_error(raw: &str) -> bool {
    matches!(
        classify_assign_error(raw, false, None),
        AssignErrorKind::TransientCapacity
    )
}

pub(super) fn format_colab_provision_error_detailed(
    gpu: &str,
    high_mem: bool,
    raw: &str,
    balance_cu: Option<f64>,
) -> String {
    let lower = raw.to_ascii_lowercase();
    match classify_assign_error(raw, high_mem, balance_cu) {
        AssignErrorKind::AuthExpired => {
            "Google Colab authentication expired (HTTP 401). Reconnect your account in Settings."
                .to_string()
        }
        AssignErrorKind::RejectedShape => format!(
            "Google Colab rejected High-RAM mode for {gpu} (HTTP 400: this accelerator only supports a single machine shape). Disable High-RAM or retry with standard shape."
        ),
        AssignErrorKind::RejectedAccelerator => {
            if let Some(bal) = balance_cu.filter(|b| *b > 0.0) {
                format!(
                    "Google Colab rejected {gpu} (HTTP 400: accelerator unavailable or unsupported with current request options; balance: {bal:.1} CU). Try another GPU (e.g. A100 / L4 / T4)."
                )
            } else {
                format!(
                    "Google Colab rejected {gpu} (HTTP 400: accelerator not entitled or unavailable on this account). Try another GPU (e.g. A100 / L4 / T4)."
                )
            }
        }
        AssignErrorKind::QuotaExceeded => format!(
            "Google Colab quota or tier limit reached for {gpu}. Check CU balance or switch account."
        ),
        AssignErrorKind::TransientCapacity => {
            if lower.contains("412")
                || lower.contains("precondition")
                || lower.contains("allocation refused")
                || lower.contains("too many active sessions")
            {
                return format!(
                    "Google Colab refused {gpu} allocation (HTTP 412: duplicate GPU type, too many active sessions, or temporary capacity limit). Use a different GPU type or stop an existing VM."
                );
            }
            if lower.contains("502")
                || lower.contains("504")
                || lower.contains("bad gateway")
                || lower.contains("gateway timeout")
                || lower.contains("timed out")
                || lower.contains("readtimeout")
            {
                let shape = if high_mem { " (High-RAM)" } else { "" };
                return format!(
                    "Google Colab timed out or returned a transient gateway error while provisioning {gpu}{shape}. Retry shortly or switch GPU."
                );
            }
            let shape = if high_mem { " (High-RAM)" } else { "" };
            format!(
                "Google Colab has no available {gpu}{shape} capacity right now (HTTP 503). Switch GPU (e.g. A100 / H100 / G4 / L4 / T4) or retry shortly."
            )
        }
        AssignErrorKind::Other => raw.to_string(),
    }
}

#[cfg(test)]
pub(super) fn format_colab_provision_error(gpu: &str, high_mem: bool, raw: &str) -> String {
    format_colab_provision_error_detailed(gpu, high_mem, raw, None)
}

pub(super) fn build_colab_new_args(session_name: &str, gpu: &str, high_mem: bool) -> Vec<String> {
    let mut args = vec![
        "new".to_string(),
        "-s".to_string(),
        session_name.to_string(),
        "--gpu".to_string(),
        gpu.to_string(),
    ];
    let supports_high_mem = GpuType::from_str_loose(gpu)
        .map(|g| g.supports_high_mem())
        .unwrap_or_else(|| {
            !matches!(
                gpu.to_ascii_uppercase().as_str(),
                "L4" | "H100" | "G4" | "V5E1" | "V6E1"
            )
        });
    if high_mem && supports_high_mem {
        args.push("--high-mem".to_string());
    }
    args
}

/// Blender may only boot the pinned builds in [`crate::config::BLENDER_ALLOWED_HF_REPOS`]. The
/// check runs on the resolved catalog entry (after custom models are merged in), so a custom
/// entry that overrides a built-in id or arrives through a full config save is still refused.
pub(super) fn check_blender_model_allowed(
    service: ServiceId,
    model: &crate::config::ModelEntry,
) -> Result<(), String> {
    if service != ServiceId::Blender || crate::config::is_allowed_blender_repo(&model.hf_repo) {
        return Ok(());
    }
    Err(format!(
        "{}: `{}` ({}) is not a supported Blender build; allowed: {}.",
        crate::errors::BLENDER_MODEL_NOT_ALLOWED_PREFIX,
        model.id,
        model.hf_repo,
        crate::config::BLENDER_ALLOWED_HF_REPOS.join(", ")
    ))
}

/// Directory on the VM that holds the Blender worker token (plan §2.2).
pub(super) const BLENDER_RUN_DIR: &str = "/run/colab-blender";
/// Where the worker keeps the active token.
pub(super) const BLENDER_TOKEN_FILE: &str = "/run/colab-blender/token";
/// Where `colab upload` drops a new token; the worker moves it into place within ~1 s.
pub(super) const BLENDER_TOKEN_UPLOAD: &str = "/run/colab-blender/token.upload";

/// Extra worker arguments for Blender. They name files only; the token itself never appears in
/// the launch script or the ssh argv (the colab CLI logs every `exec` body, F53).
pub(super) fn blender_worker_flags() -> String {
    format!(" --token-file {BLENDER_TOKEN_FILE} --token-upload {BLENDER_TOKEN_UPLOAD}")
}

/// Environment for the remote worker launch. Blender gets no `HF_TOKEN` (S22: it uses no Hugging
/// Face download, and the launch script is stored in plain text by the colab CLI) and no Drive
/// cache variables (see [`build_drive_cache_env_and_flag`]).
pub(super) fn build_worker_env_parts(
    service: ServiceId,
    model_id: &str,
    hf_repo: &str,
    remote_port: u16,
    hf_token: Option<&str>,
    default_lora: Option<&str>,
    drive_envs: Vec<String>,
) -> Vec<String> {
    let mut env_parts = vec![
        format!("MODEL_ID={}", shell_escape_single(model_id)),
        format!("MODEL_REPO={}", shell_escape_single(hf_repo)),
        format!("HF_REPO={}", shell_escape_single(hf_repo)),
        format!("PORT={remote_port}"),
        "HOST='127.0.0.1'".to_string(),
    ];
    if service != ServiceId::Blender {
        if let Some(tok) = hf_token.map(str::trim).filter(|t| !t.is_empty()) {
            env_parts.push(format!("HF_TOKEN={}", shell_escape_single(tok)));
            env_parts.push(format!(
                "HUGGING_FACE_HUB_TOKEN={}",
                shell_escape_single(tok)
            ));
        }
        append_default_lora_env(&mut env_parts, default_lora);
        env_parts.extend(drive_envs);
    }
    env_parts
}

pub(super) fn append_custom_model_env_parts(
    env_parts: &mut Vec<String>,
    service: ServiceId,
    model: Option<&crate::config::ModelEntry>,
) {
    if service == ServiceId::Blender {
        return;
    }
    let Some(model) = model else {
        return;
    };
    env_parts.push(format!(
        "MODEL_SOURCE={}",
        shell_escape_single(model.source.as_str())
    ));
    if model.is_drive_source() {
        if let Some(drive_path) = model.effective_drive_path() {
            env_parts.push(format!(
                "MODEL_DRIVE_PATH={}",
                shell_escape_single(&drive_path)
            ));
        }
    }
    if let Some(fmt) = model
        .model_format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        env_parts.push(format!("MODEL_FORMAT={}", shell_escape_single(fmt)));
    }
    if model.is_custom {
        env_parts.push("MODEL_IS_CUSTOM='1'".to_string());
    }
}

/// Local staging directory for the token file handed to `colab upload`:
/// `<cache>/colab-dashboard/blender-token` (0700). Unit tests use a per-process temp dir.
pub(super) fn worker_token_staging_dir() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!(
            "colab-dashboard-test-blender-token-{}",
            std::process::id()
        ));
    }
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("colab-dashboard")
        .join("blender-token")
}

/// A token written to a private local file; the file is removed when this is dropped, whatever
/// the upload's outcome.
pub(super) struct StagedTokenFile {
    pub(super) path: PathBuf,
}

impl Drop for StagedTokenFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Writes `token` to `<dir>/token-<uuid>` (dir 0700, file created exclusively with mode 0600).
pub(super) fn stage_worker_token(
    dir: &Path,
    token: &WorkerToken,
) -> Result<StagedTokenFile, String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create token dir: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("cannot restrict token dir: {e}"))?;
    }
    let path = dir.join(format!("token-{}", uuid::Uuid::new_v4().simple()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&path)
        .map_err(|e| format!("cannot create token file: {e}"))?;
    let staged = StagedTokenFile { path };
    file.write_all(token.expose().as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("cannot write token file: {e}"))?;
    Ok(staged)
}

fn token_delivery_error(detail: impl std::fmt::Display) -> String {
    format!(
        "{}: {detail}",
        crate::errors::WORKER_TOKEN_DELIVERY_FAILED_PREFIX
    )
}

/// Generates a fresh worker token and delivers it with `colab upload` only (plan §2.2): a
/// secret-free `exec` prepares `/run/colab-blender` (0700), then the staged 0600 file is uploaded
/// to `token.upload` and deleted locally. Returns the token once the upload succeeded.
pub(super) async fn deliver_blender_worker_token(
    state: &Arc<AppState>,
    session_name: &str,
    invoker: &super::cli::ColabInvoker,
    auth: Option<&crate::accounts::ColabAccountContext>,
) -> Result<WorkerToken, String> {
    let token = WorkerToken::generate().map_err(token_delivery_error)?;
    let prep = format!(
        "import os\nos.makedirs('{BLENDER_RUN_DIR}', mode=0o700, exist_ok=True)\nos.chmod('{BLENDER_RUN_DIR}', 0o700)\nprint('__CBP_RUN_DIR_OK__')\n"
    );
    // Not fatal on its own (the directory may already exist, e.g. on reattach); a missing
    // directory makes the upload below fail, and that error is reported.
    let prep_detail = match run_colab_capture_with_stdin_auth_and_pgids(
        &["exec", "-s", session_name, "--timeout", "15"],
        prep.as_bytes(),
        25,
        auth,
        Some(Arc::clone(&state.child_pgids)),
    )
    .await
    {
        Ok((true, stdout, _)) if stdout.contains("__CBP_RUN_DIR_OK__") => None,
        Ok((_, stdout, stderr)) => Some(if stderr.trim().is_empty() {
            stdout.trim().to_string()
        } else {
            stderr.trim().to_string()
        }),
        Err(e) => Some(e),
    };
    if let Some(detail) = prep_detail.as_deref() {
        state
            .push_log(
                Some(ServiceId::Blender),
                LogLevel::Warn,
                format!("Could not confirm {BLENDER_RUN_DIR} on the VM ({detail}); uploading the worker token anyway."),
            )
            .await;
    }

    let staged =
        stage_worker_token(&worker_token_staging_dir(), &token).map_err(token_delivery_error)?;
    let local = invoker.format_local_path(&staged.path);
    let upload = run_colab_capture_with_auth_and_pgids(
        &["upload", "-s", session_name, &local, BLENDER_TOKEN_UPLOAD],
        30,
        auth,
        Some(Arc::clone(&state.child_pgids)),
    )
    .await;
    drop(staged);
    match upload {
        Ok((true, _, _)) => Ok(token),
        Ok((false, stdout, stderr)) => {
            let detail = if stderr.trim().is_empty() {
                stdout.trim().to_string()
            } else {
                stderr.trim().to_string()
            };
            let hint = prep_detail
                .map(|p| format!(" (preparing {BLENDER_RUN_DIR} also failed: {p})"))
                .unwrap_or_default();
            Err(token_delivery_error(format!(
                "`colab upload` failed: {detail}{hint}"
            )))
        }
        Err(e) => Err(token_delivery_error(format!("`colab upload` failed: {e}"))),
    }
}

/// Loopback client for the worker auth check: never uses a system proxy or follows redirects.
fn loopback_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_default()
    })
}

/// Confirms through the tunnel that the worker accepts `token`: an authenticated lookup of a job
/// id that cannot exist must get past the worker's auth (any answer but 401/403/503). Retries for
/// about `attempts` seconds, since the worker loads a new token within ~1 s.
pub(super) async fn verify_blender_worker_token(
    local_port: u16,
    token: &WorkerToken,
    attempts: u32,
) -> Result<(), String> {
    let url = format!("http://127.0.0.1:{local_port}/v1/blender/jobs/cbp-token-check");
    let mut last = String::from("no answer");
    for attempt in 0..attempts.max(1) {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        match loopback_client()
            .get(&url)
            .bearer_auth(token.expose())
            .timeout(Duration::from_secs(5))
            .send()
            .await
        {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if !matches!(status, 401 | 403 | 503) {
                    return Ok(());
                }
                let body = resp.text().await.unwrap_or_default();
                let code = serde_json::from_str::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|v| {
                        v.pointer("/error/code")
                            .and_then(|c| c.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
                last = format!("worker answered HTTP {status} {code}")
                    .trim()
                    .to_string();
                // 503 for another reason than a missing token is not an auth failure.
                if status == 503 && code != "token_missing" {
                    return Ok(());
                }
            }
            Err(e) => last = format!("worker unreachable: {}", e.without_url()),
        }
    }
    Err(token_delivery_error(format!(
        "the Blender worker does not accept the new token ({last}); the HTTPS proxy fallback may \
         strip the Authorization header"
    )))
}

/// How the Blender Drive mount policy turned out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BlenderDriveOutcome {
    /// `mount_drive: false`.
    Disabled,
    /// Drive is not mounted (auto with `use_drive_cache` off and no existing mount on the VM,
    /// or unattended start skipping interactive browser authorization).
    NotMounted {
        required: bool,
    },
    /// Drive is verified mounted at `/content/drive/MyDrive` (native `colab drivemount` or
    /// reused existing verified mount).
    Mounted,
    /// Native mount or mount verification failed; boot continues without Drive.
    Failed(String),
}

/// Mounts or reuses Google Drive for Blender according to `mount_drive` and `use_drive_cache`:
/// - `Some(false)`: skip Drive mount completely (even if `use_drive_cache` is on).
/// - `Some(true)`: attempt native mount via `colab drivemount` (even if `use_drive_cache` is off);
///   in unattended mode, reuses an existing verified mount or skips without browser authorization.
/// - `None` (auto): when `use_drive_cache` is on, use native mount; when `use_drive_cache` is off,
///   reuse an existing verified mount if present and otherwise skip.
///
/// Never fails the boot (caller checks cancellation separately).
pub(super) async fn mount_drive_for_blender(
    state: &Arc<AppState>,
    session_name: &str,
    drive_cache_path: &str,
    auth: Option<&crate::accounts::ColabAccountContext>,
    cancel_rx: Option<tokio::sync::watch::Receiver<u64>>,
    mount_drive: Option<bool>,
    interactive: bool,
) -> BlenderDriveOutcome {
    if mount_drive == Some(false) {
        return BlenderDriveOutcome::Disabled;
    }

    let use_drive_cache = state.config.read().await.use_drive_cache;
    let request = if interactive {
        DriveMountRequest::Interactive(None)
    } else {
        DriveMountRequest::Unattended
    };

    match mount_drive {
        Some(false) => BlenderDriveOutcome::Disabled,
        Some(true) => match mount_and_verify_drive_for_model(
            state,
            Some(ServiceId::Blender),
            session_name,
            drive_cache_path,
            request,
            cancel_rx,
            true,
        )
        .await
        {
            Ok(true) => BlenderDriveOutcome::Mounted,
            Ok(false) => BlenderDriveOutcome::NotMounted { required: true },
            Err(e) => BlenderDriveOutcome::Failed(e),
        },
        None if use_drive_cache => match mount_and_verify_drive_with_cancel(
            state,
            Some(ServiceId::Blender),
            session_name,
            drive_cache_path,
            request,
            cancel_rx,
            true,
        )
        .await
        {
            Ok(true) => BlenderDriveOutcome::Mounted,
            Ok(false) => BlenderDriveOutcome::NotMounted { required: false },
            Err(e) => BlenderDriveOutcome::Failed(e),
        },
        None => {
            let check_cancel = cancel_rx
                .as_ref()
                .map(|rx| (state, ServiceId::Blender, rx.clone(), true));
            match verify_drive_mounted_with_cancel(
                session_name,
                check_cancel,
                auth,
                Some(Arc::clone(&state.child_pgids)),
            )
            .await
            {
                Ok(true) => BlenderDriveOutcome::Mounted,
                Ok(false) => BlenderDriveOutcome::NotMounted { required: false },
                Err(e) => BlenderDriveOutcome::Failed(e),
            }
        }
    }
}

/// Whether a live Blender VM on `live_hw` may be kept for a start that asked for `desired`.
/// Without an explicit GPU request, a VM on `desired` or on one of its configured fallbacks
/// (`retry_gpus`, D8) is the VM the user meant; an explicit `--gpu` must match exactly.
pub(super) fn blender_live_gpu_acceptable(
    live_hw: Option<&str>,
    desired: GpuType,
    retry_gpus: &[GpuType],
    explicit_gpu: bool,
) -> bool {
    let Some(live) = live_hw.and_then(GpuType::from_str_loose) else {
        return false;
    };
    live == desired || (!explicit_gpu && retry_gpus.contains(&live))
}

/// Error for a start whose GPU differs from the live Blender VM's. The VM is deliberately left
/// running (its scene is not saved anywhere else), so no `colab stop` happens (F51).
pub(super) fn blender_gpu_mismatch_message(
    session_name: &str,
    live_hw: Option<&str>,
    requested: &str,
) -> String {
    format!(
        "{}: the live session `{session_name}` runs on {} but {requested} was requested. The \
         session was left running so its scene is kept; stop Blender first, then start it with \
         --gpu {requested}.",
        crate::errors::BLENDER_GPU_MISMATCH_PREFIX,
        live_hw.unwrap_or("an unknown GPU")
    )
}

/// A start that asks a Running Blender for another GPU is refused without touching the running
/// service (the error path of a start would otherwise drop its tunnel and mark it Error).
pub(crate) async fn refuse_gpu_change_of_running_blender(
    state: &Arc<AppState>,
    service: ServiceId,
    gpu_override: Option<GpuType>,
) -> Result<(), String> {
    let Some(requested) = gpu_override.filter(|_| service == ServiceId::Blender) else {
        return Ok(());
    };
    let running = state
        .services
        .read()
        .await
        .get(&service)
        .is_some_and(|r| r.status == ServiceStatus::Running);
    if !running {
        return Ok(());
    }
    let session_name = service.session_name();
    let Ok(live) = list_sessions_for_state(state).await else {
        return Ok(());
    };
    match live.iter().find(|s| s.name == session_name) {
        Some(s) if !blender_live_gpu_acceptable(s.hardware.as_deref(), requested, &[], true) => {
            Err(blender_gpu_mismatch_message(
                &session_name,
                s.hardware.as_deref(),
                requested.as_cli_arg(),
            ))
        }
        _ => Ok(()),
    }
}

async fn log_blender_drive_outcome(state: &Arc<AppState>, outcome: &BlenderDriveOutcome) {
    let svc = Some(ServiceId::Blender);
    match outcome {
        BlenderDriveOutcome::Disabled => {
            state
                .push_log(svc, LogLevel::Info, "Google Drive mount disabled for Blender (mount_drive = false).")
                .await
        }
        BlenderDriveOutcome::NotMounted { required: false } => {
            state
                .push_log(
                    svc,
                    LogLevel::Info,
                    "Google Drive not mounted for Blender (`drive:` paths will answer 412).",
                )
                .await
        }
        BlenderDriveOutcome::NotMounted { required: true } => {
            state
                .push_log(
                    svc,
                    LogLevel::Warn,
                    "Blender asks for Google Drive (mount_drive = true), but Google Drive is not mounted (continuing; `drive:` paths will answer 412).",
                )
                .await
        }
        BlenderDriveOutcome::Mounted => {
            state
                .push_log(svc, LogLevel::Info, "Google Drive mounted for Blender at /content/drive/MyDrive.")
                .await
        }
        BlenderDriveOutcome::Failed(e) => {
            state
                .push_log(
                    svc,
                    LogLevel::Warn,
                    format!("Google Drive mount for Blender failed (continuing; `drive:` paths will answer 412): {e}"),
                )
                .await
        }
    }
}

/// Plan §2.7a on a reused Blender session. Returns `true` when the running worker is kept: it
/// runs this app's script and the requested build, and it loaded a freshly uploaded token (the
/// scene and running jobs survive). Returns `false` when the worker must be (re)launched; the
/// autosave is rescued first (reason `Relaunch`) unless the probe showed there is none.
async fn blender_reattach_or_rescue(
    state: &Arc<AppState>,
    session_name: &str,
    remote_port: u16,
    hf_repo: &str,
    expected_sha256: &str,
    invoker: &super::cli::ColabInvoker,
    auth: Option<&crate::accounts::ColabAccountContext>,
) -> Result<bool, String> {
    let service = ServiceId::Blender;
    state
        .set_boot_stage(
            service,
            BootStage::UploadingWorker,
            None,
            Some("Checking the live Blender worker".to_string()),
            None,
        )
        .await;
    let probe = probe_blender_worker_via_exec(
        session_name,
        remote_port,
        auth,
        Some(Arc::clone(&state.child_pgids)),
    )
    .await;
    let verdict = match &probe {
        Ok(p) => blender_reattach_verdict(p, expected_sha256, hf_repo),
        Err(e) => Err(format!("the probe failed: {e}")),
    };
    match verdict {
        Ok(()) => {
            let token = deliver_blender_worker_token(state, session_name, invoker, auth).await?;
            state.set_blender_worker_token(Some(token));
            match confirm_blender_token_rotation_via_exec(
                session_name,
                remote_port,
                BLENDER_TOKEN_UPLOAD,
                auth,
                Some(Arc::clone(&state.child_pgids)),
            )
            .await
            {
                Ok(true) => {
                    state
                        .push_log(
                            Some(service),
                            LogLevel::Info,
                            format!(
                                "Reattached to the running Blender worker on `{session_name}`; its scene and jobs are kept."
                            ),
                        )
                        .await;
                    return Ok(true);
                }
                Ok(false) => {
                    state
                        .push_log(
                            Some(service),
                            LogLevel::Warn,
                            "The running Blender worker did not load the new token; relaunching it.",
                        )
                        .await
                }
                Err(e) => {
                    state
                        .push_log(
                            Some(service),
                            LogLevel::Warn,
                            format!("Could not confirm the Blender token rotation ({e}); relaunching the worker."),
                        )
                        .await
                }
            }
        }
        Err(reason) => {
            state
                .push_log(
                    Some(service),
                    LogLevel::Info,
                    format!(
                        "The Blender worker on `{session_name}` cannot be reattached ({reason}); relaunching it."
                    ),
                )
                .await
        }
    }

    let has_autosave = probe.as_ref().map(|p| p.autosave).unwrap_or(true);
    if has_autosave {
        state
            .set_boot_stage(
                service,
                BootStage::UploadingWorker,
                None,
                Some("Rescuing the Blender autosave before the relaunch".to_string()),
                None,
            )
            .await;
        // `Error` stands for "a live VM that may hold a scene": the real status is `Starting`,
        // for which the hook would do nothing.
        crate::blender_gateway::pre_stop(state, PreStopReason::Relaunch, ServiceStatus::Error)
            .await;
    }
    Ok(false)
}

/// SHA-256 (hex) of the worker script that a launch would upload.
pub(super) fn local_script_sha256(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

pub async fn start_service(state: &Arc<AppState>, service: ServiceId) -> Result<(), String> {
    start_service_with_options(state, service, None, None, None).await
}

pub async fn start_service_with_options(
    state: &Arc<AppState>,
    service: ServiceId,
    model_id_override: Option<String>,
    gpu_override: Option<GpuType>,
    high_mem_override: Option<bool>,
) -> Result<(), String> {
    start_service_impl(state, service, model_id_override, gpu_override, high_mem_override, None, false)
        .await
}

/// Only desktop actions can wait for the Drive confirmation banner.
pub async fn start_service_interactive(
    state: &Arc<AppState>,
    service: ServiceId,
    model: Option<String>,
    gpu: Option<GpuType>,
    high_mem: Option<bool>,
) -> Result<(), String> {
    start_service_impl(state, service, model, gpu, high_mem, None, true).await
}

/// Starts `service` on a machine that is already running (`machine_id` from the machine list)
/// instead of requesting a new VM: an idle machine requested without a model, a `colab` CLI
/// session, or a runtime opened elsewhere. The machine becomes the service's VM, so stopping
/// the service releases it.
pub async fn start_service_on_machine(
    state: &Arc<AppState>,
    service: ServiceId,
    machine_id: &str,
    model_id_override: Option<String>,
) -> Result<(), String> {
    start_service_impl(
        state,
        service,
        model_id_override,
        None,
        Some(false),
        Some(machine_id.to_string()),
        true,
    )
    .await
}

async fn start_service_impl(
    state: &Arc<AppState>,
    service: ServiceId,
    model_id_override: Option<String>,
    gpu_override: Option<GpuType>,
    high_mem_override: Option<bool>,
    machine_id: Option<String>,
    interactive: bool,
) -> Result<(), String> {
    let request = serde_json::json!({
        "service": service.as_str(),
        "model_id": model_id_override,
        "gpu": serde_json::to_value(gpu_override).unwrap_or(serde_json::Value::Null),
        "high_mem": high_mem_override,
        "machine_id": machine_id,
    });
    crate::job_ledger::record_service_action(state, "service_start", service, request, || {
        start_service_impl_inner(
            state,
            service,
            model_id_override,
            gpu_override,
            high_mem_override,
            machine_id,
            interactive,
        )
    })
    .await
}

async fn start_service_impl_inner(
    state: &Arc<AppState>,
    service: ServiceId,
    model_id_override: Option<String>,
    gpu_override: Option<GpuType>,
    high_mem_override: Option<bool>,
    machine_id: Option<String>,
    interactive: bool,
) -> Result<(), String> {
    let lock = state
        .start_locks
        .get(&service)
        .cloned()
        .ok_or_else(|| format!("Unknown service {service}"))?;
    let _guard = lock.lock().await;
    // One-time fallback approvals belong to a single start.
    clear_once_retry_gpus(state, service);

    let cfg = state.config.read().await.clone();
    let svc_cfg = cfg
        .services
        .get(&service)
        .cloned()
        .ok_or_else(|| format!("Missing service configuration for {service}"))?;

    if cfg.backend == crate::config::ColabBackendKind::Connector {
        let client = crate::colab::connector::ConnectorClient::connect(state).await?;
        client.start_service(service, None).await?;
        {
            let mut services = state.services.write().await;
            if let Some(rt) = services.get_mut(&service) {
                rt.status = crate::state::ServiceStatus::Running;
                rt.session_name = service.session_name();
                rt.active_model_id = Some(svc_cfg.selected_model_id.clone());
                rt.error_message = None;
                rt.progress = crate::state::ServiceBootProgress::default();
            }
        }
        state
            .push_log(
                Some(service),
                LogLevel::Info,
                format!("Started {service} through the notebook connector."),
            )
            .await;
        state.emit_service_state(service).await;
        state.notify_service_status_changed(service);
        return Ok(());
    }

    let desired_model_id = model_id_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&svc_cfg.selected_model_id)
        .to_string();
    let mut gpu_override = gpu_override;
    let mut desired_gpu = gpu_override.unwrap_or(svc_cfg.gpu);
    let desired_high_mem = high_mem_override.unwrap_or(svc_cfg.high_mem);

    if machine_id.is_some() {
        let busy = state.services.read().await.get(&service).is_some_and(|s| {
            matches!(
                s.status,
                ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
            )
        });
        if busy {
            return Err(format!(
                "The {service} service already has a VM; stop it before deploying to another machine."
            ));
        }
    }

    // Fast path if already running with the same model (or a valid fast-tier fallback) and healthy
    {
        let (is_candidate, local_port) = {
            let rt = state.services.read().await;
            if let Some(s) = rt.get(&service) {
                let same_model = s.active_model_id.as_deref() == Some(desired_model_id.as_str())
                    || (model_id_override.is_none()
                        && s.fallback_from_model_id.as_deref() == Some(desired_model_id.as_str()));
                (
                    s.status == ServiceStatus::Running && same_model && gpu_override.is_none(),
                    s.local_port,
                )
            } else {
                (false, svc_cfg.local_port)
            }
        };
        if is_candidate {
            let url = format!("http://127.0.0.1:{local_port}/health");
            if let Ok(resp) = state
                .http_client
                .get(&url)
                .timeout(Duration::from_secs(3))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(body) = resp.text().await {
                        if let Ok(health) = serde_json::from_str::<WorkerHealthResponse>(&body) {
                            if matches!(evaluate_worker_health(&health), WorkerHealthEval::Ready) {
                                let resources = extract_vm_resources_from_health(&health);
                                state.update_service_resources(service, resources).await;
                                return Ok(());
                            }
                        } else {
                            return Ok(());
                        }
                    }
                }
            }
        }
    }

    let catalog = state.get_catalog().await;
    let model = catalog
        .iter()
        .find(|m| m.id == desired_model_id && m.service == service)
        .or_else(|| catalog.iter().find(|m| m.hf_repo == desired_model_id && m.service == service))
        // Unknown id: never land on an uncensored model the user did not pick.
        .or_else(|| catalog.iter().find(|m| m.service == service && !m.uncensored))
        .or_else(|| catalog.iter().find(|m| m.service == service))
        .cloned()
        .ok_or_else(|| format!("No model found in catalog for service {service}"))?;
    check_blender_model_allowed(service, &model)?;
    if model.is_drive_source() {
        let raw_drive = model
            .effective_drive_path()
            .ok_or_else(|| "Google Drive model path is required.".to_string())?;
        normalize_drive_model_path(&raw_drive)?;
    }
    refuse_gpu_change_of_running_blender(state, service, gpu_override).await?;

    // Subscribe to service cancellation and snapshot active account BEFORE HF preflight so a
    // stop or account switch while preflight is pending aborts cleanly before any VM allocation.
    let mut preflight_cancel_rx = state.subscribe_service_cancel(service);
    let initial_account_id = state.active_account_context().await.map(|a| a.account_id);
    if state
        .services
        .read()
        .await
        .get(&service)
        .is_some_and(|s| s.status == ServiceStatus::Stopping)
    {
        return Err("Startup cancelled by user".to_string());
    }

    // Gated Hugging Face models: validate token & repo access BEFORE adopting an existing
    // machine, mutating config, or allocating/billing a Colab VM.
    let mut entered_checking_state = false;
    if service != ServiceId::Blender && model.requires_hf_token && !model.is_drive_source() {
        let was_running = state
            .services
            .read()
            .await
            .get(&service)
            .is_some_and(|s| s.status == ServiceStatus::Running);
        let has_token = cfg
            .hf_token
            .as_deref()
            .map(str::trim)
            .is_some_and(|t| !t.is_empty());

        // Show checking-access status while the bounded HF network check runs, without touching
        // an already running service.
        if !was_running && has_token {
            {
                let mut services = state.services.write().await;
                if let Some(rt) = services.get_mut(&service) {
                    if rt.status != ServiceStatus::Stopping {
                        rt.status = ServiceStatus::Starting;
                        rt.active_model_id = Some(model.id.clone());
                        rt.fallback_from_model_id = None;
                        rt.error_message = None;
                        rt.tunnel_connected = false;
                        rt.clear_telemetry();
                        rt.progress = crate::state::ServiceBootProgress {
                            stage: BootStage::CheckingAccess,
                            stage_index: 0,
                            stage_total: 0,
                            percent: None,
                            detail: Some(model.hf_repo.clone()),
                            last_log_line: None,
                            updated_at: Some(Utc::now().to_rfc3339()),
                        };
                        entered_checking_state = true;
                    }
                }
            }
            if entered_checking_state {
                state.emit_service_state(service).await;
                state.notify_service_status_changed(service);
            }
        }

        let preflight_outcome = tokio::select! {
            res = preflight_hf_model_access(service, &model, cfg.hf_token.as_deref()) => Some(res),
            _ = preflight_cancel_rx.changed() => None,
        };

        let account_changed =
            state.active_account_context().await.map(|a| a.account_id) != initial_account_id;
        let cancelled = preflight_outcome.is_none()
            || (entered_checking_state && is_service_cancelled(state, service).await)
            || state
                .services
                .read()
                .await
                .get(&service)
                .is_some_and(|s| s.status == ServiceStatus::Stopping);

        if cancelled || account_changed {
            if entered_checking_state && !was_running {
                let mut services = state.services.write().await;
                if let Some(rt) = services.get_mut(&service) {
                    if rt.status == ServiceStatus::Starting {
                        rt.status = ServiceStatus::Sleeping;
                    }
                    rt.error_message = None;
                    rt.progress = crate::state::ServiceBootProgress::default();
                }
            }
            if entered_checking_state && !was_running {
                state.emit_service_state(service).await;
                state.notify_service_status_changed(service);
            }
            return Err(if account_changed {
                "Startup cancelled because the active account changed".to_string()
            } else {
                "Startup cancelled by user".to_string()
            });
        }

        if let Some(Err(err)) = preflight_outcome {
            let redacted = state.redact_for_structured_log(&err);
            state
                .push_log(Some(service), LogLevel::Error, redacted.clone())
                .await;
            tracing::warn!(
                service = service.as_str(),
                model_id = %model.id,
                hf_repo = %model.hf_repo,
                error = %redacted,
                "provision.hf_preflight_failed"
            );
            let should_emit = {
                let mut services = state.services.write().await;
                if let Some(rt) = services.get_mut(&service) {
                    // Preserve an already running service and its VM/tunnel untouched.
                    if rt.status != ServiceStatus::Running && rt.status != ServiceStatus::Stopping {
                        rt.status = ServiceStatus::Error;
                        rt.active_model_id = Some(model.id.clone());
                        rt.fallback_from_model_id = None;
                        rt.error_message = Some(err.clone());
                        rt.tunnel_connected = false;
                        rt.clear_telemetry();
                        rt.progress = crate::state::ServiceBootProgress {
                            stage: BootStage::Error,
                            stage_index: 0,
                            stage_total: crate::state::BOOT_STAGE_TOTAL,
                            percent: None,
                            detail: Some(err.clone()),
                            last_log_line: None,
                            updated_at: Some(Utc::now().to_rfc3339()),
                        };
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if should_emit {
                state.emit_service_state(service).await;
                state.notify_service_status_changed(service);
            }
            return Err(err);
        }
    }

    // Deploying to a running machine: it becomes this service's session, and the start below
    // must ask for exactly its GPU (a different one would stop the machine and reprovision).
    if let Some(machine_id) = machine_id.as_deref() {
        let adopt_res = async {
            let machine_gpu = crate::machines::adopt_machine_for_service(
                state,
                service,
                machine_id,
                model.vram_gb,
            )
            .await?;
            crate::commands::apply_config_change(
                state,
                &|cfg| {
                    if let Some(svc) = cfg.services.get_mut(&service) {
                        svc.gpu = machine_gpu;
                    }
                    Ok(())
                },
                None,
            )
            .await?;
            Ok::<GpuType, String>(machine_gpu)
        }
        .await;
        match adopt_res {
            Ok(machine_gpu) => {
                gpu_override = Some(machine_gpu);
                desired_gpu = machine_gpu;
            }
            Err(err) => {
                if entered_checking_state {
                    let mut services = state.services.write().await;
                    if let Some(rt) = services.get_mut(&service) {
                        if rt.status == ServiceStatus::Starting {
                            rt.status = ServiceStatus::Sleeping;
                            rt.progress = crate::state::ServiceBootProgress::default();
                        }
                    }
                    drop(services);
                    state.emit_service_state(service).await;
                    state.notify_service_status_changed(service);
                }
                return Err(err);
            }
        }
    }

    let session_name = service.session_name();
    let local_port = svc_cfg.local_port;
    let remote_port = service.remote_port();

    {
        let mut services = state.services.write().await;
        if let Some(rt) = services.get_mut(&service) {
            rt.status = ServiceStatus::Starting;
            rt.local_port = local_port;
            rt.active_model_id = Some(model.id.clone());
            rt.fallback_from_model_id = None;
            rt.error_message = None;
            rt.tunnel_connected = false;
            rt.progress = crate::state::ServiceBootProgress::default();
            rt.clear_telemetry();
        }
    }
    state.notify_service_status_changed(service);
    let run_id = format!("run-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let provision_started = Instant::now();
    state
        .metrics
        .provision_attempts_total
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    tracing::info!(
        run_id = %run_id,
        service = service.as_str(),
        gpu = desired_gpu.as_cli_arg(),
        model_id = %model.id,
        "provision.start"
    );
    state
        .set_boot_stage(
            service,
            BootStage::ProvisioningVm,
            None,
            Some(format!("GPU: {}", desired_gpu.as_cli_arg())),
            None,
        )
        .await;

    let allow_model_fallback =
        cfg.fast_gpu_fallback && model_id_override.is_none() && gpu_override.is_none();
    let mut vm_allocated = false;
    let mut vanished_restarts = 0u8;
    let result = loop {
        let mut vm_ready = false;
        let attempt = start_service_inner(
        ServiceStartParams {
            state,
            service,
            session_name: &session_name,
            desired_gpu,
            high_mem: desired_high_mem,
            retry_gpus: &svc_cfg.retry_gpus,
            local_port,
            remote_port,
            model_id: &model.id,
            hf_repo: &model.hf_repo,
            default_lora: model.default_lora.as_deref(),
            hf_token: cfg.hf_token.as_deref(),
            use_drive_cache: cfg.use_drive_cache,
            interactive,
            drive_cache_path: &cfg.drive_cache_path,
            allow_model_fallback,
            catalog: &catalog,
            explicit_gpu: gpu_override.is_some(),
            require_existing: machine_id.is_some(),
            mount_drive: svc_cfg.mount_drive,
        },
        &mut vm_allocated,
        &mut vm_ready,
    )
    .await;
        let Err(err) = attempt else { break attempt };
        let eligible = vanished_vm_restart_eligible(
            service,
            vm_ready,
            machine_id.is_some(),
            vanished_restarts,
        );
        if !eligible
            || is_service_cancelled(state, service).await
            || !session_vanished(state, &session_name).await
        {
            break Err(if vanished_restarts > 0 {
                format!("{err} (the Colab VM also disappeared during startup {vanished_restarts} time(s) before this attempt)")
            } else {
                err
            });
        }
        vanished_restarts += 1;
        kill_tunnel(state, service).await;
        state
            .push_log(
                Some(service),
                LogLevel::Warn,
                format!(
                    "Colab VM `{session_name}` disappeared from Colab's list during startup ({err}). \
                     Requesting a new machine (retry {vanished_restarts}/{MAX_VANISHED_VM_RESTARTS})..."
                ),
            )
            .await;
        state
            .set_boot_stage(
                service,
                BootStage::ProvisioningVm,
                None,
                Some(format!("GPU: {}", desired_gpu.as_cli_arg())),
                None,
            )
            .await;
    };
    clear_once_retry_gpus(state, service);

    match result {
        Ok((captured_resources, effective_model_id, fallback_from)) => {
            let final_model_id = effective_model_id.unwrap_or_else(|| model.id.clone());
            let now = Utc::now();
            let cancelled_at_finish = {
                let mut services = state.services.write().await;
                if let Some(rt) = services.get_mut(&service) {
                    if matches!(rt.status, ServiceStatus::Stopping | ServiceStatus::Sleeping) {
                        rt.clear_telemetry();
                        true
                    } else {
                        rt.status = ServiceStatus::Running;
                        rt.active_model_id = Some(final_model_id.clone());
                        rt.fallback_from_model_id = fallback_from;
                        rt.started_at = Some(now);
                        rt.last_activity_at = Some(now);
                        rt.tunnel_connected = true;
                        rt.error_message = None;
                        rt.resources = captured_resources;
                        false
                    }
                } else {
                    false
                }
            };
            if cancelled_at_finish {
                kill_tunnel(state, service).await;
                state
                    .set_boot_stage(service, BootStage::Idle, None, None, None)
                    .await;
                state
                    .push_log(
                        Some(service),
                        LogLevel::Info,
                        format!("Startup for {service} cancelled: Startup cancelled by user"),
                    )
                    .await;
                if vm_allocated {
                    refresh_usage_best_effort(state, &format!("start_service_cancelled:{service}"))
                        .await;
                }
                return Err("Startup cancelled by user".to_string());
            }
            state
                .set_boot_stage(
                    service,
                    BootStage::Ready,
                    Some(100.0),
                    Some(final_model_id.clone()),
                    None,
                )
                .await;
            state
                .push_log(
                    Some(service),
                    LogLevel::Info,
                    format!(
                        "[{run_id}] Service {service} is RUNNING on http://127.0.0.1:{local_port} (model: {final_model_id}, {}ms)",
                        provision_started.elapsed().as_millis()
                    ),
                )
                .await;
            tracing::info!(
                run_id = %run_id,
                service = service.as_str(),
                model_id = %final_model_id,
                local_port,
                elapsed_ms = provision_started.elapsed().as_millis() as u64,
                "provision.ready"
            );
            refresh_usage_best_effort(state, &format!("start_service:{service}")).await;
            crate::notifications::send_system_notification(
                state,
                crate::notifications::NotificationEvent::ServiceReady {
                    service,
                    model_id: final_model_id,
                },
            )
            .await;
            Ok(())
        }
        Err(err) => {
            // Cleanup tunnel on failure
            kill_tunnel(state, service).await;
            let was_cancelled = {
                let mut services = state.services.write().await;
                if let Some(rt) = services.get_mut(&service) {
                    let cancelled = matches!(
                        rt.status,
                        ServiceStatus::Stopping | ServiceStatus::Sleeping
                    );
                    rt.clear_telemetry();
                    if !cancelled {
                        rt.status = ServiceStatus::Error;
                        rt.tunnel_connected = false;
                        rt.error_message = Some(err.clone());
                    }
                    cancelled
                } else {
                    false
                }
            };
            if was_cancelled {
                state
                    .set_boot_stage(service, BootStage::Idle, None, None, None)
                    .await;
                state
                    .push_log(
                        Some(service),
                        LogLevel::Info,
                        format!("Startup for {service} cancelled: {err}"),
                    )
                    .await;
            } else {
                state
                    .metrics
                    .provision_failures_total
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                state
                    .set_boot_stage(
                        service,
                        BootStage::Error,
                        None,
                        Some(err.clone()),
                        Some(err.clone()),
                    )
                    .await;
                state
                    .push_log(
                        Some(service),
                        LogLevel::Error,
                        format!(
                            "[{run_id}] Failed to start {service} after {}ms: {err}",
                            provision_started.elapsed().as_millis()
                        ),
                    )
                    .await;
                if state.should_emit_critical_alert(
                    &format!("provision_fail:{service}"),
                    Duration::from_secs(60),
                ) {
                    crate::notifications::send_system_notification(
                        state,
                        crate::notifications::NotificationEvent::ServiceFailed {
                            service,
                            reason: err.clone(),
                        },
                    )
                    .await;
                }
            }
            if vm_allocated {
                refresh_usage_best_effort(state, &format!("start_service_error:{service}")).await;
            }
            Err(err)
        }
    }
}

/// How long after its last log output a worker still counts as making progress.
const WORKER_LOG_ACTIVITY_SECS: u64 = 120;

pub(super) fn worker_log_recently_active(since_last_log: Option<Duration>) -> bool {
    since_last_log.is_some_and(|d| d < Duration::from_secs(WORKER_LOG_ACTIVITY_SECS))
}

/// Error for a worker whose `/health` never answered, with what the log check over
/// `colab exec` saw, so the cause is not lost with the VM.
pub(super) fn health_timeout_message(
    service: ServiceId,
    local_port: u16,
    elapsed_secs: u64,
    saw_worker_log: bool,
    log_check_err: Option<&str>,
) -> String {
    let detail = match (log_check_err, saw_worker_log) {
        (Some(e), _) => format!("the worker log on the VM could not be read: {e}"),
        (None, true) => format!(
            "the worker stopped writing to its log more than {WORKER_LOG_ACTIVITY_SECS}s ago; see the lines above"
        ),
        (None, false) => "the worker wrote nothing to its log".to_string(),
    };
    format!(
        "Timed out after {elapsed_secs}s waiting for {service} worker /health on 127.0.0.1:{local_port} ({detail})"
    )
}

struct ServiceStartParams<'a> {
    state: &'a Arc<AppState>,
    service: ServiceId,
    session_name: &'a str,
    desired_gpu: GpuType,
    high_mem: bool,
    retry_gpus: &'a [GpuType],
    local_port: u16,
    remote_port: u16,
    model_id: &'a str,
    hf_repo: &'a str,
    default_lora: Option<&'a str>,
    hf_token: Option<&'a str>,
    use_drive_cache: bool,
    interactive: bool,
    drive_cache_path: &'a str,
    allow_model_fallback: bool,
    catalog: &'a [crate::config::ModelEntry],
    /// The caller asked for this GPU explicitly (`--gpu`), not just the configured one.
    explicit_gpu: bool,
    /// Deploying to a machine that is already up: the session must exist and be reused. Never
    /// request a new VM, never stop the existing one, and leave its kernels alone.
    require_existing: bool,
    /// Blender's Drive mount policy (D1); ignored by the other services.
    mount_drive: Option<bool>,
}

/// How often one start asks for a new machine after its VM left Colab's list mid-start.
pub(super) const MAX_VANISHED_VM_RESTARTS: u8 = 2;

/// Whether a failed start may go back to requesting a machine, given that its VM is gone.
/// Only a VM this start obtained itself (`vm_ready`), never a machine the user picked and never
/// Blender, whose VM carries a scene the user has to decide about.
pub(super) fn vanished_vm_restart_eligible(
    service: ServiceId,
    vm_ready: bool,
    user_picked_machine: bool,
    restarts_so_far: u8,
) -> bool {
    vm_ready
        && !user_picked_machine
        && service != ServiceId::Blender
        && restarts_so_far < MAX_VANISHED_VM_RESTARTS
}

/// True when Colab's session list was read and no longer holds `session_name`. A listing that
/// failed proves nothing, so it counts as "still there".
async fn session_vanished(state: &Arc<AppState>, session_name: &str) -> bool {
    match super::backend::list_sessions_for_state(state).await {
        Ok(live) => !live.iter().any(|s| s.name == session_name),
        Err(_) => false,
    }
}

async fn start_service_inner(
    params: ServiceStartParams<'_>,
    vm_allocated: &mut bool,
    vm_ready: &mut bool,
) -> Result<(Option<VmResources>, Option<String>, Option<String>), String> {
    let ServiceStartParams {
        state,
        service,
        session_name,
        desired_gpu,
        high_mem,
        retry_gpus,
        local_port,
        remote_port,
        model_id,
        hf_repo,
        default_lora,
        hf_token,
        use_drive_cache,
        interactive,
        drive_cache_path,
        allow_model_fallback,
        catalog,
        explicit_gpu,
        require_existing,
        mount_drive,
    } = params;
    let mut active_desired_gpu = desired_gpu;
    let mut active_high_mem = high_mem;
    let mut active_model_id = model_id.to_string();
    let mut active_hf_repo = hf_repo.to_string();
    let mut active_default_lora = default_lora.map(str::to_string);
    let mut fallback_from_model_id: Option<String> = None;
    let gpu = active_desired_gpu.as_cli_arg();
    let mut cancel_rx = state.subscribe_service_cancel(service);
    if is_service_cancelled(state, service).await {
        return Err("Startup cancelled by user".to_string());
    }

    let invoker = resolve_colab_invoker().ok_or_else(|| {
        "google-colab-cli (`colab`) not found in PATH (or WSL2 on Windows)".to_string()
    })?;
    let auth = state.active_account_context().await;

    // 1. Check existing live sessions (prunes stale CLI state, reuses matching GPU session,
    // and records GPUs held by OTHER active sessions to avoid HTTP 412 same-GPU conflicts).
    let mut reuse_existing = false;
    let mut occupied_gpus: Vec<GpuType> = Vec::new();
    if let Ok(live) = list_sessions_for_state(state).await {
        for sess in &live {
            if sess.name != session_name {
                if let Some(other_gpu) = sess.hardware.as_deref().and_then(GpuType::from_str_loose)
                {
                    if !occupied_gpus.contains(&other_gpu) {
                        occupied_gpus.push(other_gpu);
                    }
                }
            }
        }
        if let Some(existing) = live.into_iter().find(|s| s.name == session_name) {
            let hw_matches = if service == ServiceId::Blender {
                blender_live_gpu_acceptable(
                    existing.hardware.as_deref(),
                    active_desired_gpu,
                    retry_gpus,
                    explicit_gpu,
                )
            } else {
                existing
                    .hardware
                    .as_deref()
                    .map(|h| h.eq_ignore_ascii_case(gpu))
                    .unwrap_or(false)
            };
            if hw_matches {
                reuse_existing = true;
                *vm_allocated = true;
                state
                    .push_log(
                        Some(service),
                        LogLevel::Info,
                        format!(
                            "Reusing active Colab session `{session_name}` (GPU: {}) instead of provisioning a duplicate VM.",
                            existing.hardware.as_deref().unwrap_or(gpu)
                        ),
                    )
                    .await;
            } else if service == ServiceId::Blender {
                // Stopping here would bypass the pre-stop rescue and lose the live scene (F51).
                let msg =
                    blender_gpu_mismatch_message(session_name, existing.hardware.as_deref(), gpu);
                state
                    .push_log(Some(service), LogLevel::Warn, msg.clone())
                    .await;
                return Err(msg);
            } else if require_existing {
                return Err(format!(
                    "Machine `{session_name}` reports hardware {:?}, not the expected {gpu}; it was left running.",
                    existing.hardware
                ));
            } else {
                state
                    .push_log(
                        Some(service),
                        LogLevel::Warn,
                        format!(
                            "Active session `{session_name}` has hardware {:?} != requested {gpu}; stopping it before reprovisioning.",
                            existing.hardware
                        ),
                    )
                    .await;
                let stop_res = run_colab_capture_with_auth_and_pgids(
                    &["stop", "-s", session_name],
                    25,
                    auth.as_ref(),
                    Some(Arc::clone(&state.child_pgids)),
                )
                .await;
                let stop_failure = match stop_res {
                    Ok((true, _, _)) => None,
                    Ok((false, stdout, stderr)) => {
                        let detail = if stderr.trim().is_empty() {
                            stdout.trim().to_string()
                        } else {
                            stderr.trim().to_string()
                        };
                        let lower = detail.to_ascii_lowercase();
                        (!lower.contains("not found") && !lower.contains("404")).then_some(detail)
                    }
                    Err(e) => Some(e),
                };
                // `colab new -s <same name>` would overwrite the CLI's local record of the VM
                // that is still assigned, orphaning it (untracked, still billing). Abort instead.
                if let Some(detail) = stop_failure {
                    return Err(format!(
                        "{} `{session_name}` (hardware {}) before reprovisioning {gpu}: {detail}. \
                         Refusing to create a duplicate VM; stop it and retry.",
                        crate::errors::DUPLICATE_STOP_FAILED_PREFIX,
                        existing.hardware.as_deref().unwrap_or("unknown")
                    ));
                }
            }
        }
    }

    if is_service_cancelled(state, service).await {
        return Err("Startup cancelled by user".to_string());
    }

    if require_existing && !reuse_existing {
        return Err(format!(
            "The machine to deploy to could not be found as `{session_name}` (it may have stopped, or the session list could not be read). No new VM was requested."
        ));
    }

    if !reuse_existing {
        if active_high_mem && !active_desired_gpu.supports_high_mem() {
            state
                .push_log(
                    Some(service),
                    LogLevel::Info,
                    format!("Skipping --high-mem for single-shape accelerator {gpu}."),
                )
                .await;
        }

        let (eligible, balance_cu) = {
            let usage = state.usage.read().await;
            (
                usage
                    .raw_output
                    .as_deref()
                    .and_then(parse_eligible_gpus_from_usage_raw),
                usage.balance_cu,
            )
        };
        // The fallback GPUs the user currently allows. Re-read from the config every round.
        let mut allowed_retry_gpus: Vec<GpuType> = retry_gpus.to_vec();
        let mut provision_plan = build_gpu_provision_plan(
            active_desired_gpu,
            active_high_mem,
            eligible.as_deref(),
            &occupied_gpus,
            &allowed_retry_gpus,
        );

        if occupied_gpus.contains(&active_desired_gpu)
            && provision_plan.first().map(|(g, _)| *g) != Some(active_desired_gpu)
        {
            let next_gpu = provision_plan
                .first()
                .map(|(g, _)| g.as_cli_arg())
                .unwrap_or(gpu);
            let skip_msg = format!(
                "Another active session already holds {gpu} (same GPU triggers HTTP 412); selecting {next_gpu} instead..."
            );
            state
                .push_log(Some(service), LogLevel::Info, skip_msg.clone())
                .await;
            state
                .set_boot_stage(
                    service,
                    BootStage::ProvisioningVm,
                    None,
                    Some(skip_msg),
                    None,
                )
                .await;
        }

        let (poll_rounds, unlimited_rounds, round_cooldown_secs) = {
            let cfg = state.config.read().await;
            let unlimited = cfg.provision_retry_rounds == 0;
            let rounds = if unlimited {
                usize::MAX
            } else {
                usize::try_from(cfg.provision_retry_rounds.clamp(1, 500)).unwrap_or(12)
            };
            (
                rounds,
                unlimited,
                cfg.provision_retry_cooldown_secs.clamp(5, 300),
            )
        };
        let rounds_label = if unlimited_rounds {
            "∞".to_string()
        } else {
            poll_rounds.to_string()
        };

        *vm_allocated = true;
        let mut provisioned = false;
        let mut last_err = String::new();
        let mut last_attempt_hm = false;
        let mut tried_labels: Vec<String> = Vec::new();
        let mut skipped_attempts: std::collections::HashSet<(GpuType, bool)> =
            std::collections::HashSet::new();

        'poll_rounds: for round in 1..=poll_rounds {
            // Fallback GPUs approved (or withdrawn) while waiting take effect from this round.
            if round > 1 {
                let latest = configured_retry_gpus(state, service).await;
                if latest != allowed_retry_gpus {
                    allowed_retry_gpus = latest;
                    provision_plan = build_gpu_provision_plan(
                        active_desired_gpu,
                        active_high_mem,
                        eligible.as_deref(),
                        &occupied_gpus,
                        &allowed_retry_gpus,
                    );
                    skipped_attempts.clear();
                    let pool: Vec<&str> = provision_plan.iter().map(|(g, _)| g.as_cli_arg()).fold(
                        Vec::new(),
                        |mut acc, name| {
                            if !acc.contains(&name) {
                                acc.push(name);
                            }
                            acc
                        },
                    );
                    state
                        .push_log(
                            Some(service),
                            LogLevel::Info,
                            format!("Fallback GPUs changed; now trying: {}.", pool.join(" / ")),
                        )
                        .await;
                }
            }
            let plan_len = provision_plan.len();
            let mut attempted_this_round = false;
            for attempt_idx in 0..plan_len {
                let (attempt_gpu, attempt_hm) = provision_plan[attempt_idx];
                if skipped_attempts.contains(&(attempt_gpu, attempt_hm)) {
                    continue;
                }
                if is_service_cancelled(state, service).await {
                    return Err("Startup cancelled by user".to_string());
                }
                attempted_this_round = true;
                let attempt_name = attempt_gpu.as_cli_arg();
                let shape_tag = if attempt_hm { " High-RAM" } else { "" };
                if !tried_labels.iter().any(|x| x == attempt_name) {
                    tried_labels.push(attempt_name.to_string());
                }
                let stage_msg = if round == 1 && attempt_gpu == active_desired_gpu {
                    format!(
                        "Round 1/{rounds_label}: provisioning {attempt_name}{shape_tag} ({} GB VRAM)...",
                        attempt_gpu.vram_gb()
                    )
                } else {
                    format!(
                        "Round {round}/{rounds_label}: trying {attempt_name}{shape_tag} ({} GB VRAM)...",
                        attempt_gpu.vram_gb()
                    )
                };
                state
                    .set_boot_stage(
                        service,
                        BootStage::ProvisioningVm,
                        None,
                        Some(stage_msg.clone()),
                        None,
                    )
                    .await;
                if round > 1
                    || attempt_gpu != active_desired_gpu
                    || (attempt_gpu == active_desired_gpu
                        && !attempt_hm
                        && active_high_mem
                        && active_desired_gpu.supports_high_mem())
                {
                    state
                        .push_log(Some(service), LogLevel::Warn, stage_msg)
                        .await;
                }

                let new_args = build_colab_new_args(session_name, attempt_name, attempt_hm);
                last_attempt_hm = attempt_hm;

                // Acquire assign_lock ONLY for this single `colab new` call (never across cooldown sleeps)
                // so parallel services like `tts_tr` are never starved during multi-round waits.
                let attempt_res = {
                    let _assign_guard = state.assign_lock.lock().await;
                    if is_service_cancelled(state, service).await {
                        return Err("Startup cancelled by user".to_string());
                    }
                    run_colab_streaming(
                        state,
                        service,
                        &new_args,
                        PROVISION_ATTEMPT_TIMEOUT_SECS,
                    )
                    .await
                };

                match attempt_res {
                    Ok(()) => {
                        provisioned = true;
                        if attempt_gpu != active_desired_gpu || round > 1 {
                            state
                                .push_log(
                                    Some(service),
                                    LogLevel::Info,
                                    format!(
                                        "Provisioned `{session_name}` on {attempt_name} ({} GB VRAM) in round {round}/{rounds_label}.",
                                        attempt_gpu.vram_gb()
                                    ),
                                )
                                .await;
                        }
                        break 'poll_rounds;
                    }
                    Err(err) => {
                        if err.contains("cancelled by user") {
                            return Err(err);
                        }
                        if let Ok(after_sessions) = list_sessions_with_auth_and_pgids(
                            auth.as_ref(),
                            Some(Arc::clone(&state.child_pgids)),
                        )
                        .await
                        {
                            if after_sessions.iter().any(|s| s.name == session_name) {
                                state
                                    .push_log(
                                        Some(service),
                                        LogLevel::Info,
                                        format!(
                                            "Session `{session_name}` appeared in `colab sessions` after CLI error/timeout; adopting provisioned VM."
                                        ),
                                    )
                                    .await;
                                provisioned = true;
                                break 'poll_rounds;
                            }
                        }
                        let err_kind = classify_assign_error(&err, attempt_hm, balance_cu);
                        last_err = err.clone();
                        let has_more_in_plan = provision_plan
                            .iter()
                            .skip(attempt_idx + 1)
                            .any(|item| !skipped_attempts.contains(item));

                        match err_kind {
                            AssignErrorKind::AuthExpired => {
                                return Err(format_colab_provision_error_detailed(
                                    attempt_name,
                                    attempt_hm,
                                    &err,
                                    balance_cu,
                                ));
                            }
                            AssignErrorKind::RejectedShape => {
                                skipped_attempts.insert((attempt_gpu, attempt_hm));
                                state
                                    .push_log(
                                        Some(service),
                                        LogLevel::Warn,
                                        format!(
                                            "{attempt_name} High-RAM rejected by Colab (HTTP 400); retrying standard shape / next GPU..."
                                        ),
                                    )
                                    .await;
                                if !has_more_in_plan {
                                    break 'poll_rounds;
                                }
                                continue;
                            }
                            AssignErrorKind::RejectedAccelerator => {
                                skipped_attempts.insert((attempt_gpu, attempt_hm));
                                if has_more_in_plan {
                                    state
                                        .push_log(
                                            Some(service),
                                            LogLevel::Warn,
                                            format!(
                                                "{attempt_name} rejected by Colab (HTTP 400); falling back to next eligible GPU..."
                                            ),
                                        )
                                        .await;
                                } else {
                                    break 'poll_rounds;
                                }
                            }
                            AssignErrorKind::QuotaExceeded => {
                                if balance_cu.is_some_and(|b| b <= 0.0) || !has_more_in_plan {
                                    return Err(format_colab_provision_error_detailed(
                                        attempt_name,
                                        attempt_hm,
                                        &err,
                                        balance_cu,
                                    ));
                                }
                                skipped_attempts.insert((attempt_gpu, attempt_hm));
                                state
                                    .push_log(
                                        Some(service),
                                        LogLevel::Warn,
                                        format!(
                                            "{attempt_name} hit tier/quota rejection; falling back to next eligible GPU..."
                                        ),
                                    )
                                    .await;
                            }
                            AssignErrorKind::TransientCapacity => {
                                state
                                    .push_log(
                                        Some(service),
                                        LogLevel::Warn,
                                        format!(
                                            "{attempt_name}{shape_tag} unavailable (transient capacity/412/timeout); continuing retry plan..."
                                        ),
                                    )
                                    .await;
                            }
                            AssignErrorKind::Other => {
                                if !has_more_in_plan {
                                    return Err(format_colab_provision_error_detailed(
                                        attempt_name,
                                        attempt_hm,
                                        &err,
                                        balance_cu,
                                    ));
                                }
                                skipped_attempts.insert((attempt_gpu, attempt_hm));
                                state
                                    .push_log(
                                        Some(service),
                                        LogLevel::Warn,
                                        format!(
                                            "{attempt_name}{shape_tag} failed unexpectedly; trying next fallback GPU..."
                                        ),
                                    )
                                    .await;
                            }
                        }

                        // Brief inter-GPU cooldown so rapid fallbacks don't burst Colab's assign endpoint.
                        if attempt_idx + 1 < plan_len {
                            tokio::select! {
                                _ = tokio::time::sleep(Duration::from_secs(PROVISION_INTER_GPU_COOLDOWN_SECS)) => {}
                                _ = cancel_rx.changed() => {
                                    if is_service_cancelled(state, service).await {
                                        return Err("Startup cancelled by user".to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Fast-tier auto-fallback after 2 rounds of 503 on high-VRAM A100/H100 models
            if !provisioned
                && round == 2
                && allow_model_fallback
                && fallback_from_model_id.is_none()
            {
                if let Some(fb_id) =
                    crate::config::fast_tier_fallback_model_id(service, &active_model_id, catalog)
                {
                    if let Some(fb_entry) =
                        catalog.iter().find(|m| m.id == fb_id && m.service == service)
                    {
                        fallback_from_model_id = Some(active_model_id.clone());
                        active_model_id = fb_entry.id.clone();
                        active_hf_repo = fb_entry.hf_repo.clone();
                        active_default_lora = fb_entry.default_lora.clone();
                        active_desired_gpu = fb_entry.recommended_gpu;
                        active_high_mem = false;
                        // The fast model runs on its own (cheaper) GPU plus whatever the user allowed.
                        provision_plan = build_gpu_provision_plan(
                            active_desired_gpu,
                            false,
                            eligible.as_deref(),
                            &occupied_gpus,
                            &allowed_retry_gpus,
                        );
                        skipped_attempts.clear();
                        tried_labels.clear();
                        {
                            let mut svcs = state.services.write().await;
                            if let Some(rt) = svcs.get_mut(&service) {
                                rt.active_model_id = Some(active_model_id.clone());
                                rt.fallback_from_model_id = fallback_from_model_id.clone();
                            }
                        }
                        state.emit_service_state(service).await;
                        state
                            .push_log(
                                Some(service),
                                LogLevel::Warn,
                                format!(
                                    "High-VRAM GPUs unavailable after 2 rounds (HTTP 503); switching to fast L4/T4 model `{}` ({})...",
                                    fb_entry.name, active_model_id
                                ),
                            )
                            .await;
                        continue 'poll_rounds;
                    }
                }
            }

            let has_retriable_candidates = provision_plan
                .iter()
                .any(|item| !skipped_attempts.contains(item));
            if !provisioned && (!attempted_this_round || !has_retriable_candidates) {
                break 'poll_rounds;
            }

            if !provisioned && round < poll_rounds {
                let active_pool: Vec<&str> = provision_plan
                    .iter()
                    .filter(|item| !skipped_attempts.contains(item))
                    .map(|(g, _)| g.as_cli_arg())
                    .collect();
                let pool_label = if active_pool.is_empty() {
                    tried_labels.join(" / ")
                } else {
                    let mut uniq = Vec::new();
                    for name in active_pool {
                        if !uniq.contains(&name) {
                            uniq.push(name);
                        }
                    }
                    uniq.join(" / ")
                };
                let wait_msg = format!(
                    "Round {round}/{rounds_label}: busy ({pool_label}); cooldown {round_cooldown_secs}s before round {}/{rounds_label}...",
                    round + 1
                );
                state
                    .push_log(Some(service), LogLevel::Warn, wait_msg.clone())
                    .await;
                state
                    .set_boot_stage(
                        service,
                        BootStage::ProvisioningVm,
                        None,
                        Some(wait_msg),
                        None,
                    )
                    .await;
                // Wake early when the user approves another GPU instead of sitting out the cooldown.
                let cooldown_end = Instant::now() + Duration::from_secs(round_cooldown_secs);
                loop {
                    let now = Instant::now();
                    if now >= cooldown_end {
                        break;
                    }
                    let step = (cooldown_end - now).min(Duration::from_secs(1));
                    tokio::select! {
                        _ = tokio::time::sleep(step) => {}
                        _ = cancel_rx.changed() => {
                            if is_service_cancelled(state, service).await {
                                return Err("Startup cancelled by user".to_string());
                            }
                        }
                    }
                    if configured_retry_gpus(state, service).await != allowed_retry_gpus {
                        break;
                    }
                }
            }
        }

        if !provisioned {
            let tried_str = if tried_labels.is_empty() {
                gpu.to_string()
            } else {
                tried_labels.join(" / ")
            };
            return Err(format_colab_provision_error_detailed(
                &tried_str,
                last_attempt_hm,
                &last_err,
                balance_cu,
            ));
        }
    }

    *vm_ready = true;

    if is_service_cancelled(state, service).await {
        return Err("Startup cancelled by user".to_string());
    }

    // The kernel pre-check pins the most recently active kernel and deletes unconnected ones.
    // On a machine the app did not create those are the user's own notebook kernels. Without a
    // recorded kernel id the CLI starts a kernel of its own on the first exec.
    if !require_existing {
        crate::machines::heal_session_kernel(state, Some(service), session_name).await;
    }

    let workers_dir = locate_workers_dir()
        .ok_or_else(|| "Could not locate `colab-workers/` directory".to_string())?;
    let local_script = workers_dir.join(service.worker_script());
    if !local_script.is_file() {
        return Err(format!(
            "Worker script not found: {}",
            local_script.display()
        ));
    }

    // 1b. Blender on a live VM: keep a worker that runs this exact script and build (plan §2.7a),
    // otherwise rescue its autosave before the relaunch replaces it.
    let mut reattached = false;
    if service == ServiceId::Blender && reuse_existing {
        let expected_sha = local_script_sha256(&local_script)?;
        reattached = blender_reattach_or_rescue(
            state,
            session_name,
            remote_port,
            &active_hf_repo,
            &expected_sha,
            &invoker,
            auth.as_ref(),
        )
        .await?;
        if is_service_cancelled(state, service).await {
            return Err("Startup cancelled by user".to_string());
        }
    }

    let active_model_entry = catalog
        .iter()
        .find(|m| m.id == active_model_id && m.service == service);
    let active_is_drive = active_model_entry.is_some_and(crate::config::ModelEntry::is_drive_source)
        || active_hf_repo.trim().starts_with("drive:");
    let active_model_format = active_model_entry.and_then(|m| m.model_format.as_deref());

    // 2. Optionally mount & verify Google Drive for Drive-sourced models or cache persistence
    let mut drive_verified_mounted = false;
    if reattached {
        // The kept worker already has whatever Drive mount it booted with.
    } else if service == ServiceId::Blender {
        if mount_drive == Some(false) {
            log_blender_drive_outcome(state, &BlenderDriveOutcome::Disabled).await;
        } else {
            if !use_drive_cache && mount_drive.is_none() {
                state
                    .set_drive_state(
                        DriveStatus::Disabled,
                        None,
                        None,
                        Some(drive_cache_path.to_string()),
                    )
                    .await;
                if is_service_cancelled(state, service).await {
                    return Err("Startup cancelled by user".to_string());
                }
            }
            let stage_detail = if mount_drive.is_none() && use_drive_cache {
                drive_cache_path.to_string()
            } else {
                "/content/drive/MyDrive".to_string()
            };
            state
                .set_boot_stage(
                    service,
                    BootStage::MountingDrive,
                    None,
                    Some(stage_detail),
                    None,
                )
                .await;
            let outcome = mount_drive_for_blender(
                state,
                session_name,
                drive_cache_path,
                auth.as_ref(),
                Some(cancel_rx.clone()),
                mount_drive,
                interactive,
            )
            .await;
            if is_service_cancelled(state, service).await {
                return Err("Startup cancelled by user".to_string());
            }
            if outcome == BlenderDriveOutcome::Mounted {
                drive_verified_mounted = true;
            }
            log_blender_drive_outcome(state, &outcome).await;
        }
    } else if active_is_drive {
        let target_display = active_model_entry
            .and_then(crate::config::ModelEntry::effective_drive_path)
            .unwrap_or_else(|| "/content/drive/MyDrive".to_string());
        state
            .set_boot_stage(
                service,
                BootStage::MountingDrive,
                None,
                Some(target_display),
                None,
            )
            .await;
        let mount_res = mount_and_verify_drive_for_model(
            state,
            Some(service),
            session_name,
            drive_cache_path,
            if interactive {
                DriveMountRequest::Interactive(None)
            } else {
                DriveMountRequest::Unattended
            },
            Some(cancel_rx.clone()),
            true,
        )
        .await;
        if is_service_cancelled(state, service).await {
            return Err("Startup cancelled by user".to_string());
        }
        match mount_res {
            Ok(true) => {
                drive_verified_mounted = true;
            }
            Ok(false) => {
                return Err(format!(
                    "{}: Google Drive must be mounted to load model `{}`.",
                    crate::errors::DRIVE_NOT_MOUNTED_PREFIX,
                    active_model_id
                ));
            }
            Err(e) => {
                return Err(format!(
                    "{}: failed to mount Google Drive for model `{}` ({e}).",
                    crate::errors::DRIVE_NOT_MOUNTED_PREFIX,
                    active_model_id
                ));
            }
        }
    } else if use_drive_cache {
        state
            .set_boot_stage(
                service,
                BootStage::MountingDrive,
                None,
                Some(drive_cache_path.to_string()),
                None,
            )
            .await;
        let mount_res = mount_and_verify_drive_with_cancel(
            state,
            Some(service),
            session_name,
            drive_cache_path,
            if interactive {
                DriveMountRequest::Interactive(None)
            } else {
                DriveMountRequest::Unattended
            },
            Some(cancel_rx.clone()),
            true,
        )
        .await;
        if is_service_cancelled(state, service).await {
            return Err("Startup cancelled by user".to_string());
        }
        match mount_res {
            Ok(mounted) => {
                drive_verified_mounted = mounted;
            }
            Err(e) => {
                state
                    .push_log(
                        Some(service),
                        LogLevel::Warn,
                        format!(
                            "Google Drive mount skipped/failed (continuing without Drive cache): {e}"
                        ),
                    )
                    .await;
            }
        }
    } else {
        state
            .set_drive_state(
                DriveStatus::Disabled,
                None,
                None,
                Some(drive_cache_path.to_string()),
            )
            .await;
        if is_service_cancelled(state, service).await {
            return Err("Startup cancelled by user".to_string());
        }
    }

    // 3. Upload worker script from colab-workers/
    let remote_script = format!("/content/{}", service.worker_script());
    if !reattached {
        state
            .set_boot_stage(
                service,
                BootStage::UploadingWorker,
                None,
                Some(service.worker_script().to_string()),
                None,
            )
            .await;
        let upload_args = vec![
            "upload".to_string(),
            "-s".to_string(),
            session_name.to_string(),
            invoker.format_local_path(&local_script),
            remote_script.clone(),
        ];
        run_colab_streaming(state, service, &upload_args, 60).await?;

        let local_staging = workers_dir.join("cache_staging.py");
        if local_staging.is_file() {
            let staging_args = vec![
                "upload".to_string(),
                "-s".to_string(),
                session_name.to_string(),
                invoker.format_local_path(&local_staging),
                "/content/cache_staging.py".to_string(),
            ];
            if let Err(e) = run_colab_streaming(state, service, &staging_args, 45).await {
                state
                    .push_log(
                        Some(service),
                        LogLevel::Warn,
                        format!("Optional cache_staging.py upload skipped: {e}"),
                    )
                    .await;
            }
        }

        if is_service_cancelled(state, service).await {
            return Err("Startup cancelled by user".to_string());
        }

        // 3b. Blender worker token: uploaded as a file before the launch, never in the script.
        if service == ServiceId::Blender {
            state
                .set_boot_stage(
                    service,
                    BootStage::UploadingWorker,
                    None,
                    Some("worker token".to_string()),
                    None,
                )
                .await;
            let token =
                deliver_blender_worker_token(state, session_name, &invoker, auth.as_ref()).await?;
            state.set_blender_worker_token(Some(token));
            if is_service_cancelled(state, service).await {
                return Err("Startup cancelled by user".to_string());
            }
        }
    }

    // 4. Install worker dependencies and launch remote FastAPI worker in background
    if !reattached {
        state
            .set_boot_stage(
                service,
                BootStage::InstallingDeps,
                None,
                Some(active_hf_repo.clone()),
                None,
            )
            .await;
        let pip_pkgs = pip_packages_for_model(
            service,
            &active_model_id,
            &active_hf_repo,
            active_model_format,
        );

        let (drive_envs, mut cache_flag) = build_drive_cache_env_and_flag(
            service,
            use_drive_cache,
            drive_verified_mounted,
            drive_cache_path,
        );
        let mut env_parts = build_worker_env_parts(
            service,
            &active_model_id,
            &active_hf_repo,
            remote_port,
            if active_is_drive { None } else { hf_token },
            active_default_lora.as_deref(),
            drive_envs,
        );
        append_custom_model_env_parts(&mut env_parts, service, active_model_entry);
        if service == ServiceId::Blender {
            cache_flag.push_str(&blender_worker_flags());
        }

        launch_remote_worker(RemoteWorkerLaunchParams {
            state,
            service,
            session_name,
            remote_script: &remote_script,
            remote_port,
            hf_repo: &active_hf_repo,
            pip_pkgs: &pip_pkgs,
            env_parts: &env_parts,
            cache_flag: &cache_flag,
            auth: auth.as_ref(),
        })
        .await?;
    }

    if is_service_cancelled(state, service).await {
        return Err("Startup cancelled by user".to_string());
    }

    // 5. Open local SSH port-forward tunnel (falling back to HTTPS runtime proxy if SSH gateway rejects)
    state
        .set_boot_stage(
            service,
            BootStage::OpeningTunnel,
            None,
            Some(format!("127.0.0.1:{local_port} -> :{remote_port}")),
            None,
        )
        .await;
    let mut tunnel_attempts: usize = 1;
    let mut using_http_proxy = false;
    let mut ssh_stderr_tail = spawn_tunnel(
        state,
        service,
        &invoker,
        session_name,
        local_port,
        remote_port,
    )
    .await?;

    if is_service_cancelled(state, service).await {
        return Err("Startup cancelled by user".to_string());
    }

    // 6. Poll local /health (and use `colab exec` over Jupyter WS only while /health is unreachable)
    state
        .set_boot_stage(
            service,
            BootStage::HealthCheck,
            None,
            Some(format!("Waiting for {active_hf_repo}")),
            None,
        )
        .await;

    let health_url = format!("http://127.0.0.1:{local_port}/health");
    let startup_deadline = Instant::now() + Duration::from_secs(300);
    let overall_deadline = Instant::now() + Duration::from_secs(1800);
    let started_at = Instant::now();
    let mut seen_health_endpoint = false;
    let mut log_offset: u64 = 0;
    let mut last_exec_check = Instant::now() - Duration::from_secs(10);
    let mut last_log_notice = Instant::now();
    let mut last_health_state: Option<(BootStage, Option<i32>, Option<String>)> = None;
    // What the worker-log check over `colab exec` last told us, for the startup timeout below.
    let mut last_worker_log_at: Option<Instant> = None;
    let mut last_log_check_err: Option<String> = None;

    loop {
        // Abort early if user stopped the service while starting
        if is_service_cancelled(state, service).await {
            return Err("Startup cancelled by user".to_string());
        }

        // Verify tunnel process hasn't died (when using SSH tunnel)
        let exited_status = if !using_http_proxy {
            let mut tunnels = state.tunnels.lock().await;
            match tunnels.get_mut(&service) {
                Some(managed) => managed.try_wait().ok().flatten(),
                None => None,
            }
        } else {
            None
        };
        if let Some(exit_status) = exited_status {
            let tail = ssh_stderr_tail.lock().await.join(" | ");
            // The Colab proxy websocket can drop at any time, also after /health already
            // answered (a long model load keeps this loop running for minutes). The worker is
            // unaffected, so reconnect instead of failing a start that is going fine.
            if tunnel_respawn_allowed(tunnel_attempts) {
                tunnel_attempts += 1;
                state
                    .push_log(
                        Some(service),
                        LogLevel::Warn,
                        if tail.is_empty() {
                            format!(
                                "SSH tunnel exited prematurely ({exit_status}); retrying ({tunnel_attempts}/{MAX_TUNNEL_SPAWN_ATTEMPTS})..."
                            )
                        } else {
                            format!(
                                "SSH tunnel exited prematurely ({exit_status}: {tail}); retrying ({tunnel_attempts}/{MAX_TUNNEL_SPAWN_ATTEMPTS})..."
                            )
                        },
                    )
                    .await;
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                    _ = wait_for_service_cancel(&mut cancel_rx, state, service) => {
                        return Err("Startup cancelled by user".to_string());
                    }
                }
                ssh_stderr_tail = spawn_tunnel(
                    state,
                    service,
                    &invoker,
                    session_name,
                    local_port,
                    remote_port,
                )
                .await?;
                continue;
            }
            if !using_http_proxy {
                match spawn_http_proxy_tunnel_fallback(
                    state,
                    service,
                    session_name,
                    local_port,
                    remote_port,
                )
                .await
                {
                    Ok(()) => {
                        using_http_proxy = true;
                        state
                            .push_log(
                                Some(service),
                                LogLevel::Warn,
                                format!(
                                    "SSH tunnel failed ({tail}); switched to Colab HTTPS runtime proxy on 127.0.0.1:{local_port}."
                                ),
                            )
                            .await;
                        continue;
                    }
                    Err(proxy_err) => {
                        let msg = if tail.is_empty() {
                            format!(
                                "SSH tunnel exited ({exit_status}); HTTPS proxy fallback failed: {proxy_err}"
                            )
                        } else {
                            format!(
                                "SSH tunnel exited ({exit_status}: {tail}); HTTPS proxy fallback failed: {proxy_err}"
                            )
                        };
                        return Err(msg);
                    }
                }
            }
            let msg = if tail.is_empty() {
                format!("SSH tunnel exited prematurely ({exit_status})")
            } else {
                format!("SSH tunnel exited prematurely ({exit_status}: {tail})")
            };
            return Err(msg);
        }

        match state
            .http_client
            .get(&health_url)
            .timeout(Duration::from_secs(3))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                seen_health_endpoint = true;
                // A tunnel that carried a health response earns a fresh reconnect budget; the
                // budget only limits consecutive failures. `overall_deadline` bounds the rest.
                tunnel_attempts = 1;
                let body_text = resp.text().await.unwrap_or_default();
                if let Ok(health) = serde_json::from_str::<WorkerHealthResponse>(&body_text) {
                    match evaluate_worker_health(&health) {
                        WorkerHealthEval::Ready => {
                            if service == ServiceId::Blender {
                                // Fail closed: a Blender worker without our token answers every
                                // gateway call with 503/401.
                                let token = state.blender_worker_token().ok_or_else(|| {
                                    token_delivery_error("no worker token was delivered")
                                })?;
                                verify_blender_worker_token(local_port, &token, 15).await?;
                            }
                            return Ok((
                                extract_vm_resources_from_health(&health),
                                Some(active_model_id),
                                fallback_from_model_id,
                            ));
                        }
                        WorkerHealthEval::Error(err_msg) => {
                            let redacted = state.redact_for_structured_log(&err_msg);
                            state
                                .push_log(
                                    Some(service),
                                    LogLevel::Error,
                                    format!("Remote worker `{service}` reported error: {redacted}"),
                                )
                                .await;
                            let has_token = hf_token.map(str::trim).is_some_and(|t| !t.is_empty());
                            let model_name = catalog
                                .iter()
                                .find(|m| m.id == active_model_id && m.service == service)
                                .map(|m| m.name.as_str())
                                .unwrap_or(active_model_id.as_str());
                            if let Some(normalized) = normalize_remote_worker_hf_error(
                                &err_msg,
                                model_name,
                                &active_hf_repo,
                                has_token,
                            ) {
                                return Err(normalized);
                            }
                            return Err(format!("Remote worker `{service}` failed: {err_msg}"));
                        }
                        WorkerHealthEval::Loading {
                            stage,
                            percent,
                            detail,
                        } => {
                            let pct_key = percent.map(|p| p.round() as i32);
                            let key = (stage, pct_key, detail.clone());
                            if last_health_state.as_ref() != Some(&key) {
                                last_health_state = Some(key);
                                state
                                    .set_boot_stage(service, stage, percent, detail.clone(), None)
                                    .await;
                                if let Some(ref d) = detail {
                                    state
                                        .push_log(
                                            Some(service),
                                            LogLevel::Info,
                                            format!(
                                                "[{:?}] {}% {}",
                                                stage,
                                                pct_key.unwrap_or(0),
                                                d
                                            ),
                                        )
                                        .await;
                                }
                            }
                        }
                    }
                } else {
                    // Legacy worker returning HTTP 200 without JSON fields
                    return Ok((None, Some(active_model_id), fallback_from_model_id));
                }
            }
            _ => {
                // A worker that is still writing its log (dependency install on a slow VM) is
                // making progress: keep waiting, `overall_deadline` bounds it. Only a silent
                // worker times out here, and the error says what the log check saw.
                if !seen_health_endpoint
                    && Instant::now() > startup_deadline
                    && !worker_log_recently_active(last_worker_log_at.map(|t| t.elapsed()))
                {
                    return Err(health_timeout_message(
                        service,
                        local_port,
                        started_at.elapsed().as_secs(),
                        last_worker_log_at.is_some(),
                        last_log_check_err.as_deref(),
                    ));
                }

                if last_exec_check.elapsed() >= Duration::from_secs(7) {
                    last_exec_check = Instant::now();
                    let check_res = check_remote_worker_via_exec(
                        session_name,
                        service.as_str(),
                        log_offset,
                        auth.as_ref(),
                        Some(Arc::clone(&state.child_pgids)),
                    )
                    .await;
                    if let Err(e) = &check_res {
                        // Logged once per distinct failure, not every 7 seconds.
                        if last_log_check_err.as_deref() != Some(e.as_str()) {
                            state
                                .push_log(
                                    Some(service),
                                    LogLevel::Warn,
                                    format!("Could not read the {service} worker log on the VM: {e}"),
                                )
                                .await;
                            last_log_check_err = Some(e.clone());
                        }
                    }
                    if let Ok(check) = check_res {
                        last_log_check_err = None;
                        if check.lines.iter().any(|l| !l.trim().is_empty()) {
                            last_worker_log_at = Some(Instant::now());
                        }
                        log_offset = check.offset;
                        for line in &check.lines {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            state.push_log(Some(service), LogLevel::Info, trimmed).await;
                            if let Some(p) = parse_progress_line(trimmed) {
                                state
                                    .apply_parsed_progress(
                                        service,
                                        p.stage,
                                        p.percent,
                                        p.detail,
                                        trimmed,
                                    )
                                    .await;
                            } else {
                                state
                                    .apply_parsed_progress(service, None, None, None, trimmed)
                                    .await;
                            }
                        }
                        if !check.alive {
                            let snippet = check.lines.join("\n").trim().to_string();
                            let has_token = hf_token.map(str::trim).is_some_and(|t| !t.is_empty());
                            let model_name = catalog
                                .iter()
                                .find(|m| m.id == active_model_id && m.service == service)
                                .map(|m| m.name.as_str())
                                .unwrap_or(active_model_id.as_str());
                            if let Some(normalized) = normalize_remote_worker_hf_error(
                                &snippet,
                                model_name,
                                &active_hf_repo,
                                has_token,
                            ) {
                                return Err(normalized);
                            }
                            let msg = if snippet.is_empty() {
                                format!(
                                    "Remote worker `{service}` exited prematurely before /health became ready."
                                )
                            } else {
                                format!("Remote worker `{service}` exited early:\n{snippet}")
                            };
                            return Err(msg);
                        }
                    }
                }
            }
        }

        if Instant::now() > overall_deadline {
            return Err(format!(
                "Timed out after 1800s waiting for {service} model load on 127.0.0.1:{local_port}"
            ));
        }

        if last_log_notice.elapsed() >= Duration::from_secs(20) {
            last_log_notice = Instant::now();
            state
                .push_log(
                    Some(service),
                    LogLevel::Info,
                    format!(
                        "Waiting for {service} worker readiness on port {local_port} ({}s elapsed)...",
                        started_at.elapsed().as_secs()
                    ),
                )
                .await;
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            _ = wait_for_service_cancel(&mut cancel_rx, state, service) => {
                return Err("Startup cancelled by user".to_string());
            }
        }
    }
}
