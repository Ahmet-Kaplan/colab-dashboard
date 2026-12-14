//! "Request a machine": the capacity-hunting round loop without a model or a service.
//!
//! The user picks a GPU (and, optionally, fallback GPUs) and the app keeps asking Colab for it
//! until one is assigned. The machine comes up as `colabdash-machine-<id>` with nothing running
//! on it; a service can then be deployed onto it (`machines::adopt_machine_for_service`). An
//! idle machine still bills compute units and has no worker to shut it down, so one that is not
//! used within [`UNUSED_RELEASE_MINUTES`] is released again. The release is driven by the
//! session list (`on_sessions_listed`, fed by the watchdog), not by this request's task, so it
//! also covers machines left over from before an app restart or from a cancelled request.

use super::cli::{list_sessions_with_auth_and_pgids, run_colab_capture_with_auth_and_pgids};
use super::provisioning::{
    build_colab_new_args, build_gpu_provision_plan, classify_assign_error,
    format_colab_provision_error_detailed, parse_eligible_gpus_from_usage_raw, AssignErrorKind,
};
use super::{list_sessions_for_state, resolve_colab_invoker, stop_named_session};
use crate::config::GpuType;
use crate::machines::SPARE_SESSION_PREFIX;
use crate::state::{AppState, LogLevel};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

const ATTEMPT_TIMEOUT_SECS: u64 = 300;
const INTER_GPU_COOLDOWN_SECS: u64 = 3;
/// A requested machine nobody deployed to is released after this long.
pub const UNUSED_RELEASE_MINUTES: i64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineRequestStatus {
    Searching,
    Ready,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineRequestInfo {
    pub status: MachineRequestStatus,
    pub gpu: GpuType,
    pub high_mem: bool,
    pub retry_gpus: Vec<GpuType>,
    pub session_name: String,
    pub round: u32,
    /// Latest progress line or the final error.
    pub message: Option<String>,
    /// The GPU that was actually assigned (may be one of the fallbacks).
    pub provisioned_gpu: Option<GpuType>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// When the machine is released if no service was deployed to it.
    pub release_at: Option<DateTime<Utc>>,
}

#[derive(Default)]
pub struct MachineRequestSlot {
    info: Option<MachineRequestInfo>,
    cancel: Option<watch::Sender<bool>>,
}

fn slot(state: &AppState) -> std::sync::MutexGuard<'_, MachineRequestSlot> {
    state
        .machine_request
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// The current (or last finished) request.
pub fn current(state: &AppState) -> Option<MachineRequestInfo> {
    slot(state).info.clone()
}

fn update(state: &AppState, session_name: &str, f: impl FnOnce(&mut MachineRequestInfo)) {
    let mut guard = slot(state);
    if let Some(info) = guard.info.as_mut().filter(|i| i.session_name == session_name) {
        f(info);
    }
}

/// Fallback GPUs without the requested one and without duplicates, in the user's order.
pub(crate) fn normalize_retry_gpus(gpu: GpuType, retry_gpus: &[GpuType]) -> Vec<GpuType> {
    let mut out: Vec<GpuType> = Vec::new();
    for g in retry_gpus {
        if *g != gpu && !out.contains(g) {
            out.push(*g);
        }
    }
    out
}

/// Starts hunting for a machine. Only one request searches at a time.
pub async fn start(
    state: &Arc<AppState>,
    gpu: GpuType,
    high_mem: bool,
    retry_gpus: Vec<GpuType>,
) -> Result<MachineRequestInfo, String> {
    if resolve_colab_invoker().is_none() {
        return Err("google-colab-cli (`colab`) not found in PATH (or WSL2 on Windows)".to_string());
    }
    let retry_gpus = normalize_retry_gpus(gpu, &retry_gpus);
    let session_name = format!(
        "{SPARE_SESSION_PREFIX}{}",
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    );
    let info = MachineRequestInfo {
        status: MachineRequestStatus::Searching,
        gpu,
        high_mem: high_mem && gpu.supports_high_mem(),
        retry_gpus,
        session_name,
        round: 0,
        message: None,
        provisioned_gpu: None,
        started_at: Utc::now(),
        finished_at: None,
        release_at: None,
    };
    let (cancel_tx, cancel_rx) = watch::channel(false);
    {
        let mut guard = slot(state);
        if guard
            .info
            .as_ref()
            .is_some_and(|i| i.status == MachineRequestStatus::Searching)
        {
            return Err("A machine request is already running; cancel it first.".to_string());
        }
        guard.info = Some(info.clone());
        guard.cancel = Some(cancel_tx);
    }
    state
        .push_log(
            None,
            LogLevel::Info,
            format!(
                "Requesting a {gpu} machine without a model (`{}`){}...",
                info.session_name,
                if info.retry_gpus.is_empty() {
                    String::new()
                } else {
                    format!(
                        ", fallbacks: {}",
                        info.retry_gpus
                            .iter()
                            .map(|g| g.as_cli_arg())
                            .collect::<Vec<_>>()
                            .join(" / ")
                    )
                }
            ),
        )
        .await;
    let st = Arc::clone(state);
    let task_info = info.clone();
    tokio::spawn(async move { run(st, task_info, cancel_rx).await });
    Ok(info)
}

/// Cancels a searching request, or forgets a finished one. A machine that is already up is not
/// touched: stop it from the machine list.
pub async fn cancel(state: &Arc<AppState>) -> Option<MachineRequestInfo> {
    let mut guard = slot(state);
    match guard.info.as_ref().map(|i| i.status) {
        Some(MachineRequestStatus::Searching) => {
            if let Some(tx) = guard.cancel.as_ref() {
                let _ = tx.send(true);
            }
        }
        Some(_) => {
            guard.info = None;
            guard.cancel = None;
        }
        None => {}
    }
    guard.info.clone()
}

enum Outcome {
    Ready(GpuType),
    Failed(String),
    Cancelled,
}

async fn run(state: Arc<AppState>, info: MachineRequestInfo, mut cancel_rx: watch::Receiver<bool>) {
    let name = info.session_name.clone();
    let outcome = hunt(&state, &info, &mut cancel_rx).await;
    let now = Utc::now();
    match outcome {
        Outcome::Ready(gpu) => {
            let release_at = now + chrono::Duration::minutes(UNUSED_RELEASE_MINUTES);
            update(&state, &name, |i| {
                i.status = MachineRequestStatus::Ready;
                i.provisioned_gpu = Some(gpu);
                i.finished_at = Some(now);
                i.release_at = Some(release_at);
                i.message = None;
            });
            state
                .push_log(
                    None,
                    LogLevel::Info,
                    format!(
                        "Machine `{name}` is ready on {gpu} ({} GB VRAM). It bills compute units while idle; it is released in {UNUSED_RELEASE_MINUTES} min unless a service is deployed to it.",
                        gpu.vram_gb()
                    ),
                )
                .await;
            let _ = crate::machines::list_machines(&state, true).await;
        }
        Outcome::Failed(msg) => {
            update(&state, &name, |i| {
                i.status = MachineRequestStatus::Failed;
                i.finished_at = Some(now);
                i.message = Some(msg.clone());
            });
            state
                .push_log(None, LogLevel::Error, format!("Machine request failed: {msg}"))
                .await;
        }
        Outcome::Cancelled => {
            update(&state, &name, |i| {
                i.status = MachineRequestStatus::Cancelled;
                i.finished_at = Some(now);
                i.message = None;
            });
            state
                .push_log(None, LogLevel::Info, "Machine request cancelled.".to_string())
                .await;
            // `colab new` may have been assigned a VM just as it was cancelled; the assignment
            // can also show up a few seconds later. Whatever slips through both checks is
            // released by `on_sessions_listed` once it is older than the unused limit.
            for delay_secs in [0u64, 8] {
                tokio::time::sleep(Duration::from_secs(delay_secs)).await;
                let leaked = list_sessions_for_state(&state)
                    .await
                    .map(|live| live.iter().any(|s| s.name == name))
                    .unwrap_or(false);
                if leaked {
                    if let Err(e) = stop_named_session(&state, &name).await {
                        state
                            .push_log(
                                None,
                                LogLevel::Error,
                                format!("Cancelled machine request left `{name}` running: {e}. Stop it from the machine list."),
                            )
                            .await;
                    }
                    break;
                }
            }
            let _ = crate::machines::list_machines(&state, true).await;
        }
    }
}

/// Requested machines (by session name) that have been up, unused, for longer than the limit.
/// `machines` is `(session name, first seen)`; a machine a service took over no longer carries
/// the request prefix, so it never appears here.
pub(crate) fn stale_spare_machines(
    machines: &[(String, DateTime<Utc>)],
    now: DateTime<Utc>,
) -> Vec<String> {
    machines
        .iter()
        .filter(|(name, first_seen)| {
            name.starts_with(SPARE_SESSION_PREFIX)
                && now.signed_duration_since(*first_seen)
                    >= chrono::Duration::minutes(UNUSED_RELEASE_MINUTES)
        })
        .map(|(name, _)| name.clone())
        .collect()
}

/// Called with every fresh session list (watchdog, machine list refresh): forgets a finished
/// request whose machine is gone or was taken over, and releases requested machines that
/// nobody used. "First seen" restarts with the app, so a restart delays a release by at most
/// one more limit; it never cancels it.
pub async fn on_sessions_listed(state: &Arc<AppState>, machines: &[(String, DateTime<Utc>)]) {
    {
        let mut guard = slot(state);
        let gone = guard.info.as_ref().is_some_and(|i| {
            i.status == MachineRequestStatus::Ready
                && !machines.iter().any(|(name, _)| *name == i.session_name)
        });
        if gone {
            guard.info = None;
            guard.cancel = None;
        }
    }
    let searching = current(state)
        .filter(|i| i.status == MachineRequestStatus::Searching)
        .map(|i| i.session_name);
    for name in stale_spare_machines(machines, Utc::now()) {
        if searching.as_deref() == Some(name.as_str()) {
            continue;
        }
        {
            let mut releasing = state
                .releasing_spares
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !releasing.insert(name.clone()) {
                continue;
            }
        }
        let st = Arc::clone(state);
        tokio::spawn(async move {
            let (level, msg) = match stop_named_session(&st, &name).await {
                Ok(()) => (
                    LogLevel::Warn,
                    format!("Released machine `{name}`: nothing was deployed to it for {UNUSED_RELEASE_MINUTES} min."),
                ),
                Err(e) => (
                    LogLevel::Error,
                    format!("Could not release the unused machine `{name}`: {e}. It keeps billing; stop it from the machine list."),
                ),
            };
            st.push_log(None, level, msg).await;
            st.releasing_spares
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&name);
        });
    }
}

/// Sleeps for `dur`; returns `true` when the request was cancelled meanwhile.
async fn cancelled_within(cancel_rx: &mut watch::Receiver<bool>, dur: Duration) -> bool {
    if *cancel_rx.borrow() {
        return true;
    }
    tokio::select! {
        _ = tokio::time::sleep(dur) => *cancel_rx.borrow(),
        res = cancel_rx.changed() => res.is_err() || *cancel_rx.borrow(),
    }
}

async fn hunt(
    state: &Arc<AppState>,
    info: &MachineRequestInfo,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Outcome {
    let name = info.session_name.as_str();
    let auth = state.active_account_context().await;
    let occupied: Vec<GpuType> = match list_sessions_for_state(state).await {
        Ok(live) => live
            .iter()
            .filter_map(|s| s.hardware.as_deref().and_then(GpuType::from_str_loose))
            .fold(Vec::new(), |mut acc, g| {
                if !acc.contains(&g) {
                    acc.push(g);
                }
                acc
            }),
        Err(_) => Vec::new(),
    };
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
    let plan = build_gpu_provision_plan(
        info.gpu,
        info.high_mem,
        eligible.as_deref(),
        &occupied,
        &info.retry_gpus,
    );
    let (max_rounds, cooldown_secs) = {
        let cfg = state.config.read().await;
        (
            if cfg.provision_retry_rounds == 0 {
                u32::MAX
            } else {
                cfg.provision_retry_rounds.clamp(1, 500)
            },
            cfg.provision_retry_cooldown_secs.clamp(5, 300),
        )
    };
    let rounds_label = if max_rounds == u32::MAX {
        "∞".to_string()
    } else {
        max_rounds.to_string()
    };
    let mut skipped: HashSet<(GpuType, bool)> = HashSet::new();
    let mut last_err = String::new();
    let mut last_gpu = info.gpu;
    let mut last_hm = false;

    for round in 1..=max_rounds {
        for (idx, (gpu, hm)) in plan.iter().copied().enumerate() {
            if skipped.contains(&(gpu, hm)) {
                continue;
            }
            if *cancel_rx.borrow() {
                return Outcome::Cancelled;
            }
            let gpu_name = gpu.as_cli_arg();
            let shape = if hm { " High-RAM" } else { "" };
            let msg = format!(
                "Round {round}/{rounds_label}: trying {gpu_name}{shape} ({} GB VRAM)...",
                gpu.vram_gb()
            );
            update(state, name, |i| {
                i.round = round;
                i.message = Some(msg.clone());
            });
            last_gpu = gpu;
            last_hm = hm;

            let args = build_colab_new_args(name, gpu_name, hm);
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let attempt = {
                let _assign_guard = state.assign_lock.lock().await;
                if *cancel_rx.borrow() {
                    return Outcome::Cancelled;
                }
                tokio::select! {
                    res = run_colab_capture_with_auth_and_pgids(
                        &arg_refs,
                        ATTEMPT_TIMEOUT_SECS,
                        auth.as_ref(),
                        Some(Arc::clone(&state.child_pgids)),
                    ) => res,
                    _ = cancel_rx.changed() => return Outcome::Cancelled,
                }
            };
            let err = match attempt {
                Ok((true, _, _)) => return Outcome::Ready(gpu),
                Ok((false, stdout, stderr)) => {
                    if stderr.trim().is_empty() {
                        stdout.trim().to_string()
                    } else {
                        stderr.trim().to_string()
                    }
                }
                Err(e) => e,
            };
            // The CLI can fail or time out after the VM was assigned.
            if let Ok(after) =
                list_sessions_with_auth_and_pgids(auth.as_ref(), Some(Arc::clone(&state.child_pgids)))
                    .await
            {
                if let Some(sess) = after.iter().find(|s| s.name == name) {
                    let got = sess
                        .hardware
                        .as_deref()
                        .and_then(GpuType::from_str_loose)
                        .unwrap_or(gpu);
                    return Outcome::Ready(got);
                }
            }
            let has_more = plan
                .iter()
                .skip(idx + 1)
                .any(|item| !skipped.contains(item));
            let fail = || {
                Outcome::Failed(format_colab_provision_error_detailed(
                    gpu_name, hm, &err, balance_cu,
                ))
            };
            match classify_assign_error(&err, hm, balance_cu) {
                AssignErrorKind::AuthExpired => return fail(),
                AssignErrorKind::TransientCapacity => {}
                AssignErrorKind::QuotaExceeded
                    if balance_cu.is_some_and(|b| b <= 0.0) || !has_more =>
                {
                    return fail()
                }
                AssignErrorKind::Other if !has_more => return fail(),
                AssignErrorKind::RejectedShape
                | AssignErrorKind::RejectedAccelerator
                | AssignErrorKind::QuotaExceeded
                | AssignErrorKind::Other => {
                    skipped.insert((gpu, hm));
                    state
                        .push_log(
                            None,
                            LogLevel::Warn,
                            format!("Machine request: {gpu_name}{shape} was rejected by Colab; skipping it."),
                        )
                        .await;
                }
            }
            last_err = err;
            if idx + 1 < plan.len()
                && cancelled_within(cancel_rx, Duration::from_secs(INTER_GPU_COOLDOWN_SECS)).await
            {
                return Outcome::Cancelled;
            }
        }

        if plan.iter().all(|item| skipped.contains(item)) {
            break;
        }
        if round < max_rounds {
            let pool: Vec<&str> = plan
                .iter()
                .filter(|item| !skipped.contains(item))
                .map(|(g, _)| g.as_cli_arg())
                .fold(Vec::new(), |mut acc, n| {
                    if !acc.contains(&n) {
                        acc.push(n);
                    }
                    acc
                });
            let wait_msg = format!(
                "Round {round}/{rounds_label}: busy ({}); cooldown {cooldown_secs}s before round {}/{rounds_label}...",
                pool.join(" / "),
                round + 1
            );
            update(state, name, |i| i.message = Some(wait_msg.clone()));
            if cancelled_within(cancel_rx, Duration::from_secs(cooldown_secs)).await {
                return Outcome::Cancelled;
            }
        }
    }
    Outcome::Failed(format_colab_provision_error_detailed(
        last_gpu.as_cli_arg(),
        last_hm,
        &last_err,
        balance_cu,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_gpus_drop_the_requested_gpu_and_duplicates() {
        assert_eq!(
            normalize_retry_gpus(
                GpuType::A100,
                &[GpuType::H100, GpuType::A100, GpuType::L4, GpuType::H100]
            ),
            vec![GpuType::H100, GpuType::L4]
        );
        assert!(normalize_retry_gpus(GpuType::T4, &[]).is_empty());
    }

    #[test]
    fn only_old_unused_requested_machines_are_released() {
        let now = Utc::now();
        let min = |m: i64| now - chrono::Duration::minutes(m);
        let machines = vec![
            (format!("{SPARE_SESSION_PREFIX}old111"), min(UNUSED_RELEASE_MINUTES)),
            (format!("{SPARE_SESSION_PREFIX}new222"), min(UNUSED_RELEASE_MINUTES - 1)),
            // Taken over by a service (renamed), a CLI session and a browser runtime: never ours
            // to release, however old.
            ("colabdash-qwen_vl".to_string(), min(600)),
            ("ball2".to_string(), min(600)),
            ("?".to_string(), min(600)),
        ];
        assert_eq!(
            stale_spare_machines(&machines, now),
            vec![format!("{SPARE_SESSION_PREFIX}old111")]
        );
    }

    #[test]
    fn request_info_serializes_snake_case_status() {
        let info = MachineRequestInfo {
            status: MachineRequestStatus::Searching,
            gpu: GpuType::L4,
            high_mem: false,
            retry_gpus: vec![GpuType::T4],
            session_name: format!("{SPARE_SESSION_PREFIX}abc123"),
            round: 2,
            message: None,
            provisioned_gpu: None,
            started_at: Utc::now(),
            finished_at: None,
            release_at: None,
        };
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["status"], "searching");
        assert_eq!(json["gpu"], "L4");
        assert_eq!(json["retry_gpus"][0], "T4");
    }
}
