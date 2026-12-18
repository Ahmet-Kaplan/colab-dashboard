use crate::blender_gateway::PreStopReason;
use crate::colab::{self, LiveSessionInfo, WorkerHealthEval, WorkerHealthResponse};
use crate::config::ServiceId;
use crate::process::ManagedChild;
use crate::env_check::parse_positive_u64_env;
use crate::state::{
    AppState, BootStage, DriveStatus, LogLevel, ServiceRuntimeState, ServiceStatus,
    UsageSnapshot, VmResources,
};
use chrono::Utc;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

const DEFAULT_WATCHDOG_TICK_SECS: u64 = 15;
const DEFAULT_USAGE_POLL_INTERVAL_SECS: u64 = 60;
const HEALTH_FAILURE_THRESHOLD: u8 = 2;
/// Blender tolerates 4 failed probes (60 s at the default tick): long file transfers share the
/// single tunnel with `/health` and may delay it (plan R10).
const HEALTH_FAILURE_THRESHOLD_BLENDER: u8 = 4;
/// D9 (b): a Blender VM whose boot failed is stopped (with rescue) after this many minutes.
const BLENDER_FAILED_BOOT_STOP_MINUTES: u64 = 10;

fn health_failure_threshold(service: ServiceId) -> u8 {
    if service == ServiceId::Blender {
        HEALTH_FAILURE_THRESHOLD_BLENDER
    } else {
        HEALTH_FAILURE_THRESHOLD
    }
}
/// Minimum gap between repeated "CU guardrail" critical notifications.
const CU_GUARDRAIL_ALERT_COOLDOWN: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WatchdogCadenceConfig {
    pub tick_secs: u64,
    pub active_every_n_ticks: u64,
    pub idle_every_n_ticks: u64,
    pub unauth_retry_every_n_ticks: u64,
}

pub(crate) fn compute_watchdog_cadence_config(
    tick_secs: u64,
    idle_usage_interval_secs: u64,
) -> WatchdogCadenceConfig {
    let tick = tick_secs.max(1);
    let idle_secs = idle_usage_interval_secs.max(1);
    let idle_every_n_ticks = idle_secs.div_ceil(tick).max(1);
    let active_every_n_ticks = (idle_every_n_ticks / 2).max(1);
    let unauth_retry_every_n_ticks = 300u64.div_ceil(tick).max(idle_every_n_ticks);
    WatchdogCadenceConfig {
        tick_secs: tick,
        active_every_n_ticks,
        idle_every_n_ticks,
        unauth_retry_every_n_ticks,
    }
}

pub(crate) fn watchdog_cadence_config_from_env() -> WatchdogCadenceConfig {
    let tick_secs = parse_positive_u64_env(
        std::env::var("COLAB_WATCHDOG_TICK_SECS").ok().as_deref(),
        DEFAULT_WATCHDOG_TICK_SECS,
    );
    let idle_usage_secs = parse_positive_u64_env(
        std::env::var("COLAB_USAGE_POLL_INTERVAL_SECS")
            .ok()
            .as_deref(),
        DEFAULT_USAGE_POLL_INTERVAL_SECS,
    );
    compute_watchdog_cadence_config(tick_secs, idle_usage_secs)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UsagePollCadence {
    Active30s,
    Idle60s,
}

pub(crate) fn determine_usage_poll_cadence<'a, I>(
    services: I,
    active_assignments: u32,
) -> UsagePollCadence
where
    I: IntoIterator<Item = &'a ServiceRuntimeState>,
{
    if active_assignments > 0
        || services.into_iter().any(|s| {
            matches!(
                s.status,
                ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Error
            )
        })
    {
        UsagePollCadence::Active30s
    } else {
        UsagePollCadence::Idle60s
    }
}

pub(crate) fn should_poll_usage_on_tick(
    tick_count: u64,
    cadence: UsagePollCadence,
    cli_authenticated: Option<bool>,
    cfg: WatchdogCadenceConfig,
) -> bool {
    if tick_count == 0 {
        return false;
    }
    if cli_authenticated == Some(false) {
        return tick_count.is_multiple_of(cfg.unauth_retry_every_n_ticks);
    }
    let interval_ticks = match cadence {
        UsagePollCadence::Active30s => cfg.active_every_n_ticks,
        UsagePollCadence::Idle60s => cfg.idle_every_n_ticks,
    };
    tick_count.is_multiple_of(interval_ticks.max(1))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TunnelHealthVerdict {
    Healthy,
    StillLoading,
    DeadImmediate(String),
    ProbeFailed(String),
}

pub(crate) fn evaluate_tunnel_probe(
    service: ServiceId,
    child_exited: Option<String>,
    health_probe: Option<Result<WorkerHealthEval, String>>,
) -> TunnelHealthVerdict {
    if let Some(exit_desc) = child_exited {
        return TunnelHealthVerdict::DeadImmediate(format!(
            "SSH tunnel for `{service}` exited unexpectedly ({exit_desc})"
        ));
    }
    match health_probe {
        Some(Ok(WorkerHealthEval::Ready)) | None => TunnelHealthVerdict::Healthy,
        Some(Ok(WorkerHealthEval::Loading { .. })) => TunnelHealthVerdict::StillLoading,
        Some(Ok(WorkerHealthEval::Error(e))) => {
            TunnelHealthVerdict::DeadImmediate(format!("Remote worker `{service}` reported error: {e}"))
        }
        Some(Err(e)) => TunnelHealthVerdict::ProbeFailed(e),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SessionReconcileAction {
    MarkDisappeared {
        service: ServiceId,
        reason: String,
    },
    MarkOrphaned {
        service: ServiceId,
        session_name: String,
        hardware: Option<String>,
    },
    NoteErrorVmStillBurning {
        service: ServiceId,
        session_name: String,
    },
    ClearStaleErrorVmWarning {
        service: ServiceId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionReconciliationPlan {
    pub actions: Vec<SessionReconcileAction>,
    pub external_sessions: Vec<String>,
}

pub(crate) fn plan_session_reconciliation(
    services: &HashMap<ServiceId, ServiceRuntimeState>,
    live_sessions: &[LiveSessionInfo],
    starting_locked: &[ServiceId],
) -> SessionReconciliationPlan {
    let mut actions = Vec::new();
    let managed_names: Vec<String> = ServiceId::all().iter().map(|s| s.session_name()).collect();

    for svc in ServiceId::all() {
        if starting_locked.contains(&svc) {
            continue;
        }
        let Some(rt) = services.get(&svc) else {
            continue;
        };
        let sess_name = svc.session_name();
        let live = live_sessions.iter().find(|s| s.name == sess_name);

        match (rt.status, live) {
            (ServiceStatus::Stopping, _) | (ServiceStatus::Starting, _) => {}
            (ServiceStatus::Running, None) => {
                actions.push(SessionReconcileAction::MarkDisappeared {
                    service: svc,
                    reason: format!(
                        "Remote Colab session `{sess_name}` is no longer active (preempted or stopped externally)."
                    ),
                });
            }
            (ServiceStatus::Sleeping, Some(s)) => {
                actions.push(SessionReconcileAction::MarkOrphaned {
                    service: svc,
                    session_name: s.name.clone(),
                    hardware: s.hardware.clone(),
                });
            }
            (ServiceStatus::Error, Some(s)) => {
                actions.push(SessionReconcileAction::NoteErrorVmStillBurning {
                    service: svc,
                    session_name: s.name.clone(),
                });
            }
            (ServiceStatus::Error, None) => {
                let has_stale_vm_note = rt
                    .error_message
                    .as_deref()
                    .map(|m| {
                        m.contains("is still running and consuming CU")
                            || m.contains("is still running and burning CU")
                            || m.starts_with("Orphaned Colab VM")
                            || m.starts_with(colab::tunnel::STOP_FAILED_PREFIX)
                    })
                    .unwrap_or(false);
                if has_stale_vm_note {
                    actions.push(SessionReconcileAction::ClearStaleErrorVmWarning { service: svc });
                }
            }
            (ServiceStatus::Running, Some(_)) | (ServiceStatus::Sleeping, None) => {}
        }
    }

    let external_sessions = live_sessions
        .iter()
        .filter(|s| !managed_names.contains(&s.name))
        .map(|s| {
            let label = if s.name == "?" {
                format!("external {}", s.endpoint.as_deref().unwrap_or("?"))
            } else {
                s.name.clone()
            };
            format!("{} ({})", label, s.hardware.as_deref().unwrap_or("unknown"))
        })
        .collect();

    SessionReconciliationPlan {
        actions,
        external_sessions,
    }
}

pub(crate) fn evaluate_cu_guardrail(
    snapshot: &UsageSnapshot,
    daily_limit: Option<f64>,
    session_limit: Option<f64>,
) -> Option<String> {
    if let Some(limit) = daily_limit {
        if limit > 0.0 && snapshot.daily_cu_spent >= limit {
            return Some(format!(
                "Daily CU limit exceeded ({:.2} / {:.2} CU)",
                snapshot.daily_cu_spent, limit
            ));
        }
    }
    if let Some(limit) = session_limit {
        if limit > 0.0 && snapshot.session_cu_spent >= limit {
            return Some(format!(
                "Session CU limit exceeded ({:.2} / {:.2} CU)",
                snapshot.session_cu_spent, limit
            ));
        }
    }
    None
}

pub(crate) fn should_reconcile_sessions(
    has_invoker: bool,
    cli_auth_after_poll: Option<bool>,
    tick_count: u64,
    polled_this_tick: bool,
    active_assignments: u32,
    has_running_or_error_service: bool,
) -> bool {
    has_invoker
        && cli_auth_after_poll != Some(false)
        && (tick_count == 1
            || has_running_or_error_service
            || (polled_this_tick && active_assignments > 0))
}

/// A stretch of time Blender has spent in Error (D9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BlenderErrorEpisode {
    pub since: chrono::DateTime<Utc>,
    /// Error came straight out of a boot (`Starting` -> `Error`): the VM was allocated but no
    /// worker ever served, so the shorter failed-boot limit applies.
    pub after_boot: bool,
}

/// Follows Blender's status across ticks: opens an episode when it enters Error (remembering
/// whether it came from a boot), closes it on any other status.
pub(crate) fn track_blender_error_episode(
    episode: &mut Option<BlenderErrorEpisode>,
    last_status: &mut Option<ServiceStatus>,
    status: ServiceStatus,
    now: chrono::DateTime<Utc>,
) {
    if status == ServiceStatus::Error {
        if episode.is_none() {
            *episode = Some(BlenderErrorEpisode {
                since: now,
                after_boot: *last_status == Some(ServiceStatus::Starting),
            });
        }
    } else {
        *episode = None;
    }
    *last_status = Some(status);
}

/// D9: minutes after which an Error Blender whose VM is still live gets stopped (with rescue),
/// or `None` if it must not be stopped (yet). Runtime errors and orphans use the service's idle
/// timeout counted from entering Error (0 disables it, like the idle stop); a failed boot uses
/// [`BLENDER_FAILED_BOOT_STOP_MINUTES`] (or the idle timeout if that is shorter).
pub(crate) fn blender_error_stop_due(
    status: ServiceStatus,
    session_live: bool,
    episode: Option<&BlenderErrorEpisode>,
    idle_timeout_minutes: u64,
    now: chrono::DateTime<Utc>,
) -> Option<u64> {
    if status != ServiceStatus::Error || !session_live {
        return None;
    }
    let episode = episode?;
    let limit = if episode.after_boot {
        match idle_timeout_minutes {
            0 => BLENDER_FAILED_BOOT_STOP_MINUTES,
            m => m.min(BLENDER_FAILED_BOOT_STOP_MINUTES),
        }
    } else if idle_timeout_minutes == 0 {
        return None;
    } else {
        idle_timeout_minutes
    };
    ((now - episode.since).num_seconds() >= (limit as i64) * 60).then_some(limit)
}

#[derive(Default)]
struct WatchdogLoopState {
    health_fail_counts: HashMap<ServiceId, u8>,
    last_reconcile_warnings: HashMap<ServiceId, String>,
    last_external_sessions: Vec<String>,
    blender_error_episode: Option<BlenderErrorEpisode>,
    blender_last_status: Option<ServiceStatus>,
    /// Whether `colabdash-blender` was live at the last session reconciliation.
    blender_session_live: bool,
    blender_unsaved_warned: bool,
}

async fn run_watchdog_tick_with<F, Fut>(
    state: &Arc<AppState>,
    tick_count: u64,
    cadence_cfg: WatchdogCadenceConfig,
    has_invoker: bool,
    loop_state: &mut WatchdogLoopState,
    fetch_sessions: F,
) -> (bool, bool)
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Vec<LiveSessionInfo>, String>>,
{
    check_idle_timeouts(state).await;
    check_running_tunnels(state, &mut loop_state.health_fail_counts).await;
    warn_unsaved_blender_scene(state, &mut loop_state.blender_unsaved_warned).await;

    let has_accounts = !state.list_account_summaries().await.is_empty();
    let cli_auth = state.cli_authenticated().await;

    let cadence = {
        let services = state.services.read().await;
        let active_assignments = state.usage.read().await.active_assignments;
        determine_usage_poll_cadence(services.values(), active_assignments)
    };

    let polled_this_tick = (has_invoker || has_accounts)
        && should_poll_usage_on_tick(
            tick_count,
            cadence,
            if has_accounts { None } else { cli_auth },
            cadence_cfg,
        );
    let polled_snapshot = if polled_this_tick {
        check_cu_guardrails(state).await
    } else {
        None
    };

    let cli_auth_after_poll = state.cli_authenticated().await;
    let active_assignments = polled_snapshot
        .as_ref()
        .map(|u| u.active_assignments)
        .unwrap_or(0);
    let has_running_or_error_service = {
        let services = state.services.read().await;
        services
            .values()
            .any(|s| matches!(s.status, ServiceStatus::Running | ServiceStatus::Error))
    };
    let should_reconcile = should_reconcile_sessions(
        has_invoker,
        cli_auth_after_poll,
        tick_count,
        polled_this_tick,
        active_assignments,
        has_running_or_error_service,
    );

    if should_reconcile {
        // Capture the account before the async CLI call so the sessions are always cached under
        // the account whose credentials produced them, even if the active account switches while
        // `colab sessions` is in flight.
        let sessions_account_id = state.active_account_id().await;
        let live_sessions_res = fetch_sessions().await;
        if let Ok(live) = &live_sessions_res {
            let blender_session = ServiceId::Blender.session_name();
            loop_state.blender_session_live = live.iter().any(|s| s.name == blender_session);
        }
        reconcile_sessions(
            state,
            sessions_account_id,
            live_sessions_res,
            &mut loop_state.last_reconcile_warnings,
            &mut loop_state.last_external_sessions,
        )
        .await;
    }

    check_blender_error_vm(state, loop_state).await;

    (polled_this_tick, should_reconcile)
}

/// D9: stops a Blender VM that sits in Error (runtime error, orphan after an app restart, failed
/// boot) while its Colab session is still live, through the normal stop path (reason `Idle`),
/// so the pre-stop hook rescues the scene first. Other services are not auto-stopped in Error.
async fn check_blender_error_vm(state: &Arc<AppState>, loop_state: &mut WatchdogLoopState) {
    let svc = ServiceId::Blender;
    let Some(status) = state.services.read().await.get(&svc).map(|r| r.status) else {
        return;
    };
    let now = Utc::now();
    track_blender_error_episode(
        &mut loop_state.blender_error_episode,
        &mut loop_state.blender_last_status,
        status,
        now,
    );
    let idle_minutes = state
        .config
        .read()
        .await
        .services
        .get(&svc)
        .map(|c| c.idle_timeout_minutes)
        .unwrap_or(15);
    let Some(minutes) = blender_error_stop_due(
        status,
        loop_state.blender_session_live,
        loop_state.blender_error_episode.as_ref(),
        idle_minutes,
        now,
    ) else {
        return;
    };
    let start_locked = state
        .start_locks
        .get(&svc)
        .map(|l| l.try_lock().is_err())
        .unwrap_or(false);
    if start_locked {
        return;
    }
    // Fire once per episode; a failed stop lands in Error again and opens a new one.
    loop_state.blender_error_episode = None;
    state
        .push_log(
            Some(svc),
            LogLevel::Warn,
            format!(
                "Blender has been in Error for {minutes} min while its Colab VM `{}` keeps running. Stopping it (after a scene rescue) to save compute units.",
                svc.session_name()
            ),
        )
        .await;
    let st = Arc::clone(state);
    tokio::spawn(async move {
        // The rescue notification (if any) only says a scene copy was taken; this one says why
        // the VM went away, or that it could not be stopped and may still be billing.
        let stop_error = colab::stop_service_with_reason(&st, svc, PreStopReason::Idle)
            .await
            .err();
        if let Some(e) = &stop_error {
            st.push_log(
                Some(svc),
                LogLevel::Error,
                format!("Auto-stop of the Blender VM in Error failed: {e}"),
            )
            .await;
        }
        crate::notifications::send_system_notification(
            &st,
            crate::notifications::NotificationEvent::BlenderErrorVmStopped {
                minutes,
                stop_error,
            },
        )
        .await;
    });
}

/// Warns once (per transition) when a running Blender holds unsaved changes but has no Drive
/// mount: a stop then keeps only the local rescue copy.
async fn warn_unsaved_blender_scene(state: &Arc<AppState>, warned: &mut bool) {
    let running = state
        .services
        .read()
        .await
        .get(&ServiceId::Blender)
        .is_some_and(|r| r.status == ServiceStatus::Running);
    let unsaved = running
        && state
            .blender_meta_snapshot()
            .is_some_and(|m| m.dirty_scene == Some(true) && m.drive_mounted != Some(true));
    if unsaved && !*warned {
        state
            .push_log(
                Some(ServiceId::Blender),
                LogLevel::Warn,
                "The Blender scene has unsaved changes and Google Drive is not mounted. Stopping the VM keeps only a local rescue copy; save to the workspace and pull the file to keep it.",
            )
            .await;
    }
    *warned = unsaved;
}

pub fn spawn_watchdog(state: Arc<AppState>) {
    let cadence_cfg = watchdog_cadence_config_from_env();
    tokio::spawn(run_watchdog_loop(
        Arc::clone(&state),
        Duration::from_secs(cadence_cfg.tick_secs),
        move |tick_count, mut loop_state| {
            let state = Arc::clone(&state);
            async move {
                let has_invoker = colab::resolve_colab_invoker().is_some();
                let state_for_sessions = Arc::clone(&state);
                run_watchdog_tick_with(
                    &state,
                    tick_count,
                    cadence_cfg,
                    has_invoker,
                    &mut loop_state,
                    || async move { colab::list_sessions_for_state(&state_for_sessions).await },
                )
                .await;
                loop_state
            }
        },
    ));
}

/// Drives watchdog ticks forever. Each tick runs on its own task so a panic in one tick (a
/// poison input such as an unexpected CLI/worker response) is reported and the next tick still
/// runs; otherwise idle auto-stop and the CU guardrail would silently stop for the rest of the
/// session. A tick that overran the period delays the schedule instead of firing a burst.
async fn run_watchdog_loop<F, Fut>(state: Arc<AppState>, period: Duration, mut tick: F)
where
    F: FnMut(u64, WatchdogLoopState) -> Fut,
    Fut: std::future::Future<Output = WatchdogLoopState> + Send + 'static,
{
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut tick_count: u64 = 0;
    let mut loop_state = WatchdogLoopState::default();
    loop {
        interval.tick().await;
        tick_count = tick_count.wrapping_add(1);
        loop_state = match tokio::spawn(tick(tick_count, loop_state)).await {
            Ok(next) => next,
            Err(e) => {
                let detail = if e.is_panic() {
                    let payload = e.into_panic();
                    payload
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "non-string panic payload".to_string())
                } else {
                    e.to_string()
                };
                state
                    .push_log(
                        None,
                        LogLevel::Error,
                        format!("Watchdog tick #{tick_count} failed ({detail}); continuing with fresh loop state."),
                    )
                    .await;
                WatchdogLoopState::default()
            }
        };
    }
}

async fn check_running_tunnels(
    state: &Arc<AppState>,
    health_fail_counts: &mut HashMap<ServiceId, u8>,
) {
    let mut candidates: Vec<(ServiceId, u16)> = Vec::new();
    {
        let services = state.services.read().await;
        for svc in ServiceId::all() {
            let Some(rt) = services.get(&svc) else {
                continue;
            };
            let locked = state
                .start_locks
                .get(&svc)
                .map(|l| l.try_lock().is_err())
                .unwrap_or(false);
            if rt.status == ServiceStatus::Running && !locked {
                candidates.push((svc, rt.local_port));
            } else if !locked {
                health_fail_counts.remove(&svc);
            }
        }
    }

    if candidates.is_empty() {
        return;
    }

    let mut exited_map: HashMap<ServiceId, String> = HashMap::new();
    let mut to_reap: Vec<ManagedChild> = Vec::new();
    {
        let mut tunnels = state.tunnels.lock().await;
        for (svc, _) in &candidates {
            if let Some(managed) = tunnels.get_mut(svc) {
                match managed.try_wait() {
                    Ok(Some(status)) => {
                        exited_map.insert(*svc, format!("status {status}"));
                        if let Some(removed) = tunnels.remove(svc) {
                            to_reap.push(removed);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        exited_map.insert(*svc, format!("wait error: {e}"));
                        if let Some(removed) = tunnels.remove(svc) {
                            to_reap.push(removed);
                        }
                    }
                }
            }
        }
    }
    for mut child in to_reap {
        child.kill_group().await;
    }

    for (svc, local_port) in candidates {
        let child_exited = exited_map.remove(&svc);
        let mut probed_resources: Option<VmResources> = None;
        let mut probed_blender_meta = None;
        let health_probe = if child_exited.is_some() {
            None
        } else {
            let url = format!("http://127.0.0.1:{local_port}/health");
            let probe = match state
                .http_client
                .get(&url)
                .timeout(Duration::from_secs(3))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    let body = resp.text().await.unwrap_or_default();
                    if let Ok(health) = serde_json::from_str::<WorkerHealthResponse>(&body) {
                        probed_resources = colab::extract_vm_resources_from_health(&health);
                        if svc == ServiceId::Blender {
                            probed_blender_meta = health.blender_meta();
                        }
                        Ok(colab::evaluate_worker_health(&health))
                    } else {
                        Ok(WorkerHealthEval::Ready)
                    }
                }
                Ok(resp) => Err(format!("HTTP {} from /health", resp.status())),
                Err(e) => Err(e.to_string()),
            };
            Some(probe)
        };

        match evaluate_tunnel_probe(svc, child_exited, health_probe) {
            TunnelHealthVerdict::Healthy | TunnelHealthVerdict::StillLoading => {
                health_fail_counts.remove(&svc);
                let busy = probed_blender_meta.as_ref().is_some_and(|m| m.busy);
                let meta_changed = probed_blender_meta
                    .map(|meta| state.apply_blender_health(meta))
                    .unwrap_or(false);
                if busy {
                    // A running job (render, batch) is activity even without HTTP traffic.
                    state.touch_activity(svc).await;
                }
                let rt_changed = {
                    let mut services = state.services.write().await;
                    if let Some(rt) = services.get_mut(&svc) {
                        if rt.status == ServiceStatus::Running {
                            let mut updated = false;
                            if !rt.tunnel_connected {
                                rt.tunnel_connected = true;
                                updated = true;
                            }
                            if probed_resources.is_some() && rt.resources != probed_resources {
                                rt.resources = probed_resources;
                                updated = true;
                            }
                            updated
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if rt_changed || meta_changed {
                    state.emit_service_state(svc).await;
                }
            }
            TunnelHealthVerdict::DeadImmediate(reason) => {
                health_fail_counts.remove(&svc);
                colab::kill_tunnel(state, svc).await;
                mark_running_service_error(state, svc, reason).await;
            }
            TunnelHealthVerdict::ProbeFailed(err) => {
                let count = health_fail_counts.entry(svc).or_insert(0);
                *count = count.saturating_add(1);
                let threshold = health_failure_threshold(svc);
                if *count >= threshold {
                    health_fail_counts.remove(&svc);
                    colab::kill_tunnel(state, svc).await;
                    let reason = format!(
                        "Tunnel or worker `{svc}` failed {threshold} consecutive /health checks on 127.0.0.1:{local_port}: {err}"
                    );
                    mark_running_service_error(state, svc, reason).await;
                }
            }
        }
    }
}

async fn mark_running_service_error(state: &Arc<AppState>, svc: ServiceId, reason: String) {
    let start_locked = state
        .start_locks
        .get(&svc)
        .map(|l| l.try_lock().is_err())
        .unwrap_or(false);
    if start_locked {
        return;
    }

    let transitioned = {
        let mut services = state.services.write().await;
        if let Some(rt) = services.get_mut(&svc) {
            if rt.status == ServiceStatus::Running {
                rt.status = ServiceStatus::Error;
                rt.tunnel_connected = false;
                rt.error_message = Some(reason.clone());
                rt.clear_telemetry();
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if transitioned && svc == ServiceId::Blender {
        state.mark_blender_unreachable();
    }

    if transitioned {
        state
            .set_boot_stage(
                svc,
                BootStage::Error,
                None,
                Some(reason.clone()),
                Some(reason.clone()),
            )
            .await;
        state.push_log(Some(svc), LogLevel::Error, reason).await;
    }
}

pub(crate) async fn reconcile_drive_idle_if_no_active_services(state: &Arc<AppState>) {
    let any_active_now = {
        let services = state.services.read().await;
        services
            .values()
            .any(|s| matches!(s.status, ServiceStatus::Running | ServiceStatus::Starting))
    };
    if !any_active_now && state.drive_mount_lock.try_lock().is_ok() {
        let current_status = state.get_drive_state().await.drive_status;
        if matches!(
            current_status,
            DriveStatus::Mounted | DriveStatus::Mounting | DriveStatus::AuthRequired
        ) {
            state.reset_drive_to_idle().await;
        }
    }
}

async fn reconcile_sessions(
    state: &Arc<AppState>,
    sessions_account_id: Option<String>,
    live_sessions_res: Result<Vec<LiveSessionInfo>, String>,
    last_reconcile_warnings: &mut HashMap<ServiceId, String>,
    last_external_sessions: &mut Vec<String>,
) {
    let live_sessions = match live_sessions_res {
        Ok(s) => s,
        Err(e) => {
            if colab::is_usage_auth_error(&e) {
                state.set_cli_authenticated(Some(false)).await;
            }
            state
                .push_log(
                    None,
                    LogLevel::Debug,
                    format!("Watchdog session reconciliation skipped: {e}"),
                )
                .await;
            return;
        }
    };

    crate::machines::ingest_sessions_for_account(
        state,
        sessions_account_id,
        Ok(live_sessions.clone()),
    )
    .await;

    let starting_locked: Vec<ServiceId> = ServiceId::all()
        .into_iter()
        .filter(|svc| {
            state
                .start_locks
                .get(svc)
                .map(|l| l.try_lock().is_err())
                .unwrap_or(false)
        })
        .collect();
    let services_snapshot = state.services.read().await.clone();
    let plan = plan_session_reconciliation(&services_snapshot, &live_sessions, &starting_locked);

    let action_services: Vec<ServiceId> = plan
        .actions
        .iter()
        .map(|a| match a {
            SessionReconcileAction::MarkDisappeared { service, .. }
            | SessionReconcileAction::MarkOrphaned { service, .. }
            | SessionReconcileAction::NoteErrorVmStillBurning { service, .. }
            | SessionReconcileAction::ClearStaleErrorVmWarning { service } => *service,
        })
        .collect();
    last_reconcile_warnings.retain(|svc, _| action_services.contains(svc));

    for action in plan.actions {
        match action {
            SessionReconcileAction::MarkDisappeared { service, reason } => {
                colab::kill_tunnel(state, service).await;
                let start_locked = state
                    .start_locks
                    .get(&service)
                    .map(|l| l.try_lock().is_err())
                    .unwrap_or(false);
                if start_locked {
                    continue;
                }
                let transitioned = {
                    let mut services = state.services.write().await;
                    if let Some(rt) = services.get_mut(&service) {
                        if rt.status == ServiceStatus::Running {
                            rt.status = ServiceStatus::Error;
                            rt.tunnel_connected = false;
                            rt.error_message = Some(reason.clone());
                            rt.clear_telemetry();
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if transitioned && service == ServiceId::Blender {
                    state.mark_blender_unreachable();
                }
                if transitioned {
                    state
                        .set_boot_stage(
                            service,
                            BootStage::Error,
                            None,
                            Some(reason.clone()),
                            Some(reason.clone()),
                        )
                        .await;
                    state
                        .push_log(Some(service), LogLevel::Warn, reason)
                        .await;
                }
            }
            SessionReconcileAction::MarkOrphaned {
                service,
                session_name,
                hardware,
            } => {
                let start_locked = state
                    .start_locks
                    .get(&service)
                    .map(|l| l.try_lock().is_err())
                    .unwrap_or(false);
                if start_locked {
                    continue;
                }
                let hw_suffix = hardware
                    .as_deref()
                    .map(|h| format!(" ({h})"))
                    .unwrap_or_default();
                let msg = format!(
                    "Orphaned Colab VM `{session_name}`{hw_suffix} is still running and consuming CU. Start to reattach or Stop to terminate."
                );
                let transitioned = {
                    let mut services = state.services.write().await;
                    if let Some(rt) = services.get_mut(&service) {
                        if rt.status == ServiceStatus::Sleeping {
                            rt.status = ServiceStatus::Error;
                            rt.tunnel_connected = false;
                            rt.error_message = Some(msg.clone());
                            rt.clear_telemetry();
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if transitioned {
                    state
                        .set_boot_stage(
                            service,
                            BootStage::Error,
                            None,
                            Some(msg.clone()),
                            None,
                        )
                        .await;
                    if last_reconcile_warnings.get(&service) != Some(&msg) {
                        last_reconcile_warnings.insert(service, msg.clone());
                        state.push_log(Some(service), LogLevel::Warn, msg).await;
                    }
                }
            }
            SessionReconcileAction::NoteErrorVmStillBurning {
                service,
                session_name,
            } => {
                let warn_msg = format!(
                    "Service `{service}` is in Error state, but remote Colab session `{session_name}` is still running and burning CU (30s guardrail polling active)."
                );
                let updated_err = {
                    let mut services = state.services.write().await;
                    if let Some(rt) = services.get_mut(&service) {
                        if rt.status == ServiceStatus::Error {
                            let needs_note = rt
                                .error_message
                                .as_deref()
                                .map(|m| !m.contains("still running") && !m.contains("burning CU"))
                                .unwrap_or(true);
                            if needs_note {
                                let merged = match rt.error_message.take() {
                                    Some(existing) if !existing.trim().is_empty() => format!(
                                        "{existing} (Remote VM `{session_name}` is still running and consuming CU — click Stop to terminate.)"
                                    ),
                                    _ => warn_msg.clone(),
                                };
                                rt.error_message = Some(merged);
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if updated_err {
                    state.emit_service_state(service).await;
                }
                if last_reconcile_warnings.get(&service) != Some(&warn_msg) {
                    last_reconcile_warnings.insert(service, warn_msg.clone());
                    state
                        .push_log(Some(service), LogLevel::Warn, warn_msg)
                        .await;
                }
            }
            SessionReconcileAction::ClearStaleErrorVmWarning { service } => {
                let mut reset_to_sleeping = false;
                let updated = {
                    let mut services = state.services.write().await;
                    if let Some(rt) = services.get_mut(&service) {
                        if rt.status == ServiceStatus::Error {
                            if let Some(existing) = rt.error_message.clone() {
                                if existing.starts_with("Orphaned Colab VM")
                                    || existing.contains("is still running and burning CU")
                                    || existing.starts_with(colab::tunnel::STOP_FAILED_PREFIX)
                                {
                                    rt.status = ServiceStatus::Sleeping;
                                    rt.error_message = None;
                                    rt.clear_telemetry();
                                    reset_to_sleeping = true;
                                    true
                                } else if let Some(idx) = existing.find(" (Remote VM `") {
                                    let cleaned = existing[..idx].trim_end().to_string();
                                    rt.error_message = if cleaned.is_empty() {
                                        None
                                    } else {
                                        Some(cleaned)
                                    };
                                    true
                                } else {
                                    false
                                }
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if reset_to_sleeping {
                    state
                        .set_boot_stage(service, BootStage::Idle, None, None, None)
                        .await;
                }
                if updated {
                    state.emit_service_state(service).await;
                }
            }
        }
    }

    if plan.external_sessions != *last_external_sessions {
        *last_external_sessions = plan.external_sessions.clone();
        if !plan.external_sessions.is_empty() {
            state
                .push_log(
                    None,
                    LogLevel::Info,
                    format!(
                        "Active non-dashboard Colab sessions detected: {}",
                        plan.external_sessions.join(", ")
                    ),
                )
                .await;
        }
    }

    reconcile_drive_idle_if_no_active_services(state).await;
}

/// Services whose VM has been idle for at least its configured idle timeout.
pub(crate) async fn idle_services_to_stop(
    state: &Arc<AppState>,
    now: chrono::DateTime<Utc>,
) -> Vec<(ServiceId, u64)> {
    let cfg = state.config.read().await.clone();
    let mut to_stop: Vec<(ServiceId, u64)> = Vec::new();
    let services = state.services.read().await;
    for svc in ServiceId::all() {
        let Some(rt) = services.get(&svc) else {
            continue;
        };
        if rt.status != ServiceStatus::Running {
            continue;
        }
        let timeout_mins = cfg
            .services
            .get(&svc)
            .map(|c| c.idle_timeout_minutes)
            .unwrap_or(15);
        if timeout_mins == 0 {
            continue;
        }
        let activity = state.request_activity(svc);
        if activity.in_flight > 0 {
            continue;
        }
        // A Blender job running on the worker (render, batch) keeps the VM busy.
        if svc == ServiceId::Blender && state.blender_meta_snapshot().is_some_and(|m| m.busy) {
            continue;
        }
        let reference = [rt.last_activity_at, activity.last_finished_at, rt.started_at]
            .into_iter()
            .flatten()
            .max();
        if let Some(last) = reference {
            let elapsed_secs = (now - last).num_seconds();
            if elapsed_secs >= (timeout_mins as i64) * 60 {
                to_stop.push((svc, timeout_mins));
            }
        }
    }
    to_stop
}

async fn check_idle_timeouts(state: &Arc<AppState>) {
    let to_stop = idle_services_to_stop(state, Utc::now()).await;

    for (svc, mins) in to_stop {
        state
            .push_log(
                Some(svc),
                LogLevel::Warn,
                format!(
                    "Idle timeout ({mins} min) exceeded for {svc}. Auto-stopping Colab VM to save compute units."
                ),
            )
            .await;
        let st = Arc::clone(state);
        tokio::spawn(async move {
            match colab::stop_service_with_reason(&st, svc, PreStopReason::Idle).await {
                Ok(()) => {
                    crate::notifications::send_system_notification(
                        &st,
                        crate::notifications::NotificationEvent::ServiceAutoStopped {
                            service: svc,
                            idle_minutes: mins,
                        },
                    )
                    .await;
                }
                Err(e) => {
                    st.push_log(
                        Some(svc),
                        LogLevel::Error,
                        format!("Idle auto-stop of {svc} failed: {e}"),
                    )
                    .await;
                }
            }
        });
    }
}

fn guardrail_kill_retry_due(state: &AppState) -> bool {
    state
        .guardrail_kill_pending
        .load(std::sync::atomic::Ordering::SeqCst)
}

/// Runs the guardrail's Kill All and records whether it fully succeeded. A failure (backend
/// outage, CLI timeout) is reported and the kill is retried on the next usage poll, because a
/// VM that survived keeps billing even though the guardrail already counts as triggered.
async fn guardrail_kill_all(state: &Arc<AppState>) {
    match colab::kill_all_vms_with_reason(state, PreStopReason::Guardrail).await {
        Ok(()) => state
            .guardrail_kill_pending
            .store(false, std::sync::atomic::Ordering::SeqCst),
        Err(e) => {
            state
                .guardrail_kill_pending
                .store(true, std::sync::atomic::Ordering::SeqCst);
            state
                .push_log(
                    None,
                    LogLevel::Error,
                    format!("CU guardrail could not stop all VMs (will retry next poll): {e}"),
                )
                .await;
        }
    }
}

async fn check_cu_guardrails(state: &Arc<AppState>) -> Option<UsageSnapshot> {
    let has_accounts = !state.list_account_summaries().await.is_empty();
    if has_accounts {
        let summaries = match crate::accounts::refresh_all_accounts_usage(state).await {
            Ok(s) => s,
            Err(e) => {
                state
                    .push_log(
                        None,
                        LogLevel::Debug,
                        format!("Watchdog multi-account usage poll skipped: {e}"),
                    )
                    .await;
                return None;
            }
        };

        let (daily_limit, session_limit) = {
            let cfg = state.config.read().await;
            (cfg.daily_cu_limit, cfg.session_cu_limit)
        };
        let active_id = state.active_account_id().await;
        let has_managed_vm = {
            let services = state.services.read().await;
            services.values().any(|s| {
                matches!(
                    s.status,
                    ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Error
                )
            })
        };

        let mut active_snapshot: Option<UsageSnapshot> = None;
        let mut kill_reason: Option<String> = None;

        for summary in summaries {
            let Some(snap) = summary.usage else {
                continue;
            };
            let is_active = active_id.as_deref() == Some(summary.id.as_str());
            if let Some(reason) = evaluate_cu_guardrail(&snap, daily_limit, session_limit) {
                let was_triggered = snap.guardrail_triggered;
                let updated = state
                    .update_account_guardrail(Some(&summary.id), true, Some(reason.clone()))
                    .await
                    .unwrap_or(snap);
                if is_active {
                    active_snapshot = Some(updated);
                    if !was_triggered || has_managed_vm || guardrail_kill_retry_due(state) {
                        kill_reason = Some(reason);
                    }
                }
            } else if snap.guardrail_triggered {
                let cleared = state
                    .update_account_guardrail(Some(&summary.id), false, None)
                    .await
                    .unwrap_or(snap);
                if is_active {
                    state
                        .guardrail_kill_pending
                        .store(false, std::sync::atomic::Ordering::SeqCst);
                    active_snapshot = Some(cleared);
                }
            } else if is_active {
                active_snapshot = Some(snap);
            }
        }

        if let Some(reason) = kill_reason {
            if state.should_emit_critical_alert("cu_guardrail", CU_GUARDRAIL_ALERT_COOLDOWN) {
                state
                    .push_log(
                        None,
                        LogLevel::Error,
                        format!("CU GUARDRAIL ALERT: {reason}. Killing all active Colab VMs!"),
                    )
                    .await;
                crate::notifications::send_system_notification(
                    state,
                    crate::notifications::NotificationEvent::CuGuardrailTriggered {
                        reason: reason.clone(),
                    },
                )
                .await;
            }
            guardrail_kill_all(state).await;
        }

        return active_snapshot;
    }

    let snapshot = match colab::refresh_usage_internal(state).await {
        Ok(s) => s,
        Err(e) => {
            state
                .push_log(
                    None,
                    LogLevel::Debug,
                    format!("Watchdog usage poll skipped: {e}"),
                )
                .await;
            return None;
        }
    };

    let (daily_limit, session_limit) = {
        let cfg = state.config.read().await;
        (cfg.daily_cu_limit, cfg.session_cu_limit)
    };

    if let Some(reason) = evaluate_cu_guardrail(&snapshot, daily_limit, session_limit) {
        let has_managed_vm = {
            let services = state.services.read().await;
            services.values().any(|s| {
                matches!(
                    s.status,
                    ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Error
                )
            })
        };
        let (was_triggered, prev_reason, updated_usage) = {
            let mut usage = state.usage.write().await;
            let was = usage.guardrail_triggered;
            let prev = usage.guardrail_reason.clone();
            usage.guardrail_triggered = true;
            usage.guardrail_reason = Some(reason.clone());
            (was, prev, usage.clone())
        };
        if !was_triggered || prev_reason.as_deref() != Some(reason.as_str()) {
            state.emit_usage(&updated_usage).await;
        }
        if !was_triggered || has_managed_vm || guardrail_kill_retry_due(state) {
            if state.should_emit_critical_alert("cu_guardrail", CU_GUARDRAIL_ALERT_COOLDOWN) {
                state
                    .push_log(
                        None,
                        LogLevel::Error,
                        format!("CU GUARDRAIL ALERT: {reason}. Killing all active Colab VMs!"),
                    )
                    .await;
                crate::notifications::send_system_notification(
                    state,
                    crate::notifications::NotificationEvent::CuGuardrailTriggered {
                        reason: reason.clone(),
                    },
                )
                .await;
            }
            guardrail_kill_all(state).await;
        }
        return Some(updated_usage);
    } else if snapshot.guardrail_triggered {
        state
            .guardrail_kill_pending
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let cleared = {
            let mut usage = state.usage.write().await;
            usage.guardrail_triggered = false;
            usage.guardrail_reason = None;
            usage.clone()
        };
        state.emit_usage(&cleared).await;
        return Some(cleared);
    }

    Some(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    #[test]
    fn cadence_selects_30s_when_active_error_or_assignments_and_60s_when_idle() {
        let mut services = HashMap::new();
        for svc in ServiceId::all() {
            services.insert(svc, ServiceRuntimeState::initial(svc, svc.default_local_port()));
        }

        // All sleeping + 0 assignments -> Idle60s
        assert_eq!(
            determine_usage_poll_cadence(services.values(), 0),
            UsagePollCadence::Idle60s
        );

        // Sleeping + active_assignments > 0 -> Active30s
        assert_eq!(
            determine_usage_poll_cadence(services.values(), 1),
            UsagePollCadence::Active30s
        );

        // Running -> Active30s
        services.get_mut(&ServiceId::QwenVl).unwrap().status = ServiceStatus::Running;
        assert_eq!(
            determine_usage_poll_cadence(services.values(), 0),
            UsagePollCadence::Active30s
        );

        // Starting -> Active30s
        services.get_mut(&ServiceId::QwenVl).unwrap().status = ServiceStatus::Starting;
        assert_eq!(
            determine_usage_poll_cadence(services.values(), 0),
            UsagePollCadence::Active30s
        );

        // Error -> Active30s (F8 requirement: Error VMs may still be burning CU)
        services.get_mut(&ServiceId::QwenVl).unwrap().status = ServiceStatus::Error;
        assert_eq!(
            determine_usage_poll_cadence(services.values(), 0),
            UsagePollCadence::Active30s
        );

        // Stopping -> Idle60s
        services.get_mut(&ServiceId::QwenVl).unwrap().status = ServiceStatus::Stopping;
        assert_eq!(
            determine_usage_poll_cadence(services.values(), 0),
            UsagePollCadence::Idle60s
        );
    }

    #[test]
    fn should_poll_usage_respects_tick_cadence_and_auth_backoff() {
        let cfg = compute_watchdog_cadence_config(15, 60);
        assert_eq!(cfg.active_every_n_ticks, 2);
        assert_eq!(cfg.idle_every_n_ticks, 4);
        assert_eq!(cfg.unauth_retry_every_n_ticks, 20);

        assert!(!should_poll_usage_on_tick(0, UsagePollCadence::Active30s, None, cfg));
        assert!(!should_poll_usage_on_tick(1, UsagePollCadence::Active30s, None, cfg));
        assert!(should_poll_usage_on_tick(2, UsagePollCadence::Active30s, Some(true), cfg));
        assert!(should_poll_usage_on_tick(4, UsagePollCadence::Active30s, None, cfg));

        assert!(!should_poll_usage_on_tick(2, UsagePollCadence::Idle60s, None, cfg));
        assert!(should_poll_usage_on_tick(4, UsagePollCadence::Idle60s, None, cfg));
        assert!(should_poll_usage_on_tick(8, UsagePollCadence::Idle60s, Some(true), cfg));

        // Unauthenticated backoff -> every 20 ticks (5 min at 15s tick)
        assert!(!should_poll_usage_on_tick(4, UsagePollCadence::Active30s, Some(false), cfg));
        assert!(!should_poll_usage_on_tick(10, UsagePollCadence::Idle60s, Some(false), cfg));
        assert!(should_poll_usage_on_tick(20, UsagePollCadence::Idle60s, Some(false), cfg));
    }

    #[test]
    fn watchdog_env_overrides_compute_tick_and_cadence_cleanly() {
        let fast = compute_watchdog_cadence_config(1, 2);
        assert_eq!(fast.tick_secs, 1);
        assert_eq!(fast.idle_every_n_ticks, 2);
        assert_eq!(fast.active_every_n_ticks, 1);

        let min_fast = compute_watchdog_cadence_config(1, 1);
        assert_eq!(min_fast.idle_every_n_ticks, 1);
        assert_eq!(min_fast.active_every_n_ticks, 1);

        static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = ENV_LOCK.lock().unwrap();
        let prev_tick = std::env::var_os("COLAB_WATCHDOG_TICK_SECS");
        let prev_poll = std::env::var_os("COLAB_USAGE_POLL_INTERVAL_SECS");

        std::env::set_var("COLAB_WATCHDOG_TICK_SECS", "2");
        std::env::set_var("COLAB_USAGE_POLL_INTERVAL_SECS", "8");
        let parsed = watchdog_cadence_config_from_env();

        std::env::set_var("COLAB_WATCHDOG_TICK_SECS", "0");
        std::env::set_var("COLAB_USAGE_POLL_INTERVAL_SECS", "invalid");
        let fallback = watchdog_cadence_config_from_env();

        match prev_tick {
            Some(v) => std::env::set_var("COLAB_WATCHDOG_TICK_SECS", v),
            None => std::env::remove_var("COLAB_WATCHDOG_TICK_SECS"),
        }
        match prev_poll {
            Some(v) => std::env::set_var("COLAB_USAGE_POLL_INTERVAL_SECS", v),
            None => std::env::remove_var("COLAB_USAGE_POLL_INTERVAL_SECS"),
        }

        assert_eq!(parsed.tick_secs, 2);
        assert_eq!(parsed.idle_every_n_ticks, 4);
        assert_eq!(parsed.active_every_n_ticks, 2);
        assert_eq!(fallback.tick_secs, DEFAULT_WATCHDOG_TICK_SECS);
        assert_eq!(fallback.idle_every_n_ticks, 4);
        assert_eq!(fallback.active_every_n_ticks, 2);
    }

    #[test]
    fn session_reconciliation_detects_orphaned_error_burning_and_disappeared_vms() {
        let mut services = HashMap::new();
        for svc in ServiceId::all() {
            services.insert(svc, ServiceRuntimeState::initial(svc, svc.default_local_port()));
        }
        // QwenVl is Sleeping locally, but live remotely -> Orphaned
        services.get_mut(&ServiceId::QwenVl).unwrap().status = ServiceStatus::Sleeping;
        // Flux is Error locally, and live remotely -> Still burning
        services.get_mut(&ServiceId::Flux).unwrap().status = ServiceStatus::Error;
        // TtsTr is Running locally, but missing remotely -> Disappeared
        services.get_mut(&ServiceId::TtsTr).unwrap().status = ServiceStatus::Running;

        let live = vec![
            LiveSessionInfo {
                name: "colabdash-qwen_vl".to_string(),
                endpoint: None,
                hardware: Some("L4".to_string()),
                shape: None,
                variant: None,
            },
            LiveSessionInfo {
                name: "colabdash-flux".to_string(),
                endpoint: None,
                hardware: Some("L4".to_string()),
                shape: None,
                variant: None,
            },
            LiveSessionInfo {
                name: "my-manual-notebook".to_string(),
                endpoint: None,
                hardware: Some("T4".to_string()),
                shape: None,
                variant: None,
            },
        ];

        let plan = plan_session_reconciliation(&services, &live, &[]);
        assert_eq!(plan.actions.len(), 3);
        assert!(plan.actions.contains(&SessionReconcileAction::MarkOrphaned {
            service: ServiceId::QwenVl,
            session_name: "colabdash-qwen_vl".to_string(),
            hardware: Some("L4".to_string()),
        }));
        assert!(plan
            .actions
            .contains(&SessionReconcileAction::NoteErrorVmStillBurning {
                service: ServiceId::Flux,
                session_name: "colabdash-flux".to_string(),
            }));
        assert!(plan
            .actions
            .iter()
            .any(|a| matches!(a, SessionReconcileAction::MarkDisappeared { service: ServiceId::TtsTr, .. })));
        assert_eq!(plan.external_sessions, vec!["my-manual-notebook (T4)"]);

        // Starting-locked service must never be marked disappeared
        let plan_locked = plan_session_reconciliation(&services, &live, &[ServiceId::TtsTr]);
        assert!(!plan_locked
            .actions
            .iter()
            .any(|a| matches!(a, SessionReconcileAction::MarkDisappeared { service: ServiceId::TtsTr, .. })));
    }

    #[test]
    fn tunnel_probe_verdict_handles_exited_child_loading_error_and_failures() {
        assert!(matches!(
            evaluate_tunnel_probe(
                ServiceId::QwenVl,
                Some("status exit status: 1".to_string()),
                None
            ),
            TunnelHealthVerdict::DeadImmediate(_)
        ));
        assert_eq!(
            evaluate_tunnel_probe(ServiceId::QwenVl, None, Some(Ok(WorkerHealthEval::Ready))),
            TunnelHealthVerdict::Healthy
        );
        assert_eq!(
            evaluate_tunnel_probe(
                ServiceId::QwenVl,
                None,
                Some(Ok(WorkerHealthEval::Loading {
                    stage: BootStage::LoadingModel,
                    percent: Some(50.0),
                    detail: None,
                }))
            ),
            TunnelHealthVerdict::StillLoading
        );
        assert!(matches!(
            evaluate_tunnel_probe(
                ServiceId::QwenVl,
                None,
                Some(Ok(WorkerHealthEval::Error("CUDA OOM".to_string())))
            ),
            TunnelHealthVerdict::DeadImmediate(_)
        ));
        assert_eq!(
            evaluate_tunnel_probe(
                ServiceId::QwenVl,
                None,
                Some(Err("connection refused".to_string()))
            ),
            TunnelHealthVerdict::ProbeFailed("connection refused".to_string())
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn watchdog_tunnel_monitor_marks_dead_managed_child_and_dead_health_as_error() {
        use axum::{routing::get, Json, Router};
        use serde_json::json;

        let state = AppState::new(AppConfig::default());
        let mut fail_counts: HashMap<ServiceId, u8> = HashMap::new();

        // 1. Exited ManagedChild immediately marks Running service as Error + reaps tunnel
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "exit 1"]);
        crate::process::configure_process_group(&mut cmd);
        let child = cmd.spawn().unwrap();
        {
            let mut tunnels = state.tunnels.lock().await;
            tunnels.insert(ServiceId::QwenVl, ManagedChild::new(child));
        }
        {
            let mut services = state.services.write().await;
            let rt = services.get_mut(&ServiceId::QwenVl).unwrap();
            rt.status = ServiceStatus::Running;
            rt.tunnel_connected = true;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
        check_running_tunnels(&state, &mut fail_counts).await;
        {
            let services = state.services.read().await;
            let rt = services.get(&ServiceId::QwenVl).unwrap();
            assert_eq!(rt.status, ServiceStatus::Error);
            assert!(!rt.tunnel_connected);
        }
        assert!(!state.tunnels.lock().await.contains_key(&ServiceId::QwenVl));

        // 2. Mock /health transitioning from 200 ok -> closed port requires 2 consecutive failures
        let app = Router::new().route(
            "/health",
            get(|| async {
                Json(json!({"status": "ok", "loaded": true, "stage": "ready", "percent": 100.0}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        {
            let mut services = state.services.write().await;
            let rt = services.get_mut(&ServiceId::Flux).unwrap();
            rt.status = ServiceStatus::Running;
            rt.tunnel_connected = true;
            rt.local_port = port;
        }
        check_running_tunnels(&state, &mut fail_counts).await;
        assert_eq!(
            state.services.read().await.get(&ServiceId::Flux).unwrap().status,
            ServiceStatus::Running
        );

        server.abort();
        // Unique non-ephemeral port: cannot be re-assigned to a concurrent test.
        let dead_port = crate::test_support::unique_free_port();
        {
            let mut services = state.services.write().await;
            services.get_mut(&ServiceId::Flux).unwrap().local_port = dead_port;
        }

        // Failure #1 -> stays Running
        check_running_tunnels(&state, &mut fail_counts).await;
        assert_eq!(
            state.services.read().await.get(&ServiceId::Flux).unwrap().status,
            ServiceStatus::Running
        );
        assert_eq!(fail_counts.get(&ServiceId::Flux), Some(&1));

        // Failure #2 -> transitions to Error + tunnel_connected = false
        check_running_tunnels(&state, &mut fail_counts).await;
        let rt_flux = state.services.read().await.get(&ServiceId::Flux).unwrap().clone();
        assert_eq!(rt_flux.status, ServiceStatus::Error);
        assert!(!rt_flux.tunnel_connected);
        assert!(!fail_counts.contains_key(&ServiceId::Flux));
    }

    #[test]
    fn cu_guardrail_triggers_on_daily_and_session_limits() {
        let snap = UsageSnapshot {
            daily_cu_spent: 10.0,
            session_cu_spent: 4.0,
            ..Default::default()
        };

        assert_eq!(evaluate_cu_guardrail(&snap, None, None), None);
        assert_eq!(evaluate_cu_guardrail(&snap, Some(0.0), Some(0.0)), None);
        assert_eq!(evaluate_cu_guardrail(&snap, Some(15.0), Some(5.0)), None);

        let daily_hit = evaluate_cu_guardrail(&snap, Some(10.0), Some(10.0)).unwrap();
        assert!(daily_hit.contains("Daily CU limit exceeded"));

        let session_hit = evaluate_cu_guardrail(&snap, Some(20.0), Some(4.0)).unwrap();
        assert!(session_hit.contains("Session CU limit exceeded"));
    }

    /// A long request (non-stream up to the 300s upstream timeout, or an open stream of any
    /// length) must keep its VM alive: the idle timeout counts from when the last request
    /// finished, never from when it started.
    #[tokio::test]
    async fn idle_timeout_never_stops_vm_with_request_in_flight_and_counts_from_request_end() {
        let mut cfg = AppConfig::default();
        cfg.services.get_mut(&ServiceId::QwenVl).unwrap().idle_timeout_minutes = 5;
        let state = AppState::new(cfg);
        let t0 = Utc::now() - chrono::Duration::minutes(30);
        {
            let mut services = state.services.write().await;
            let rt = services.get_mut(&ServiceId::QwenVl).unwrap();
            rt.status = ServiceStatus::Running;
            rt.started_at = Some(t0);
            rt.last_activity_at = Some(t0);
        }

        let guard = state.begin_request(ServiceId::QwenVl);
        let now = Utc::now();
        assert!(
            idle_services_to_stop(&state, now).await.is_empty(),
            "VM stopped while a request was still in flight"
        );

        // Request finished just now: the 5 min idle window starts from here.
        drop(guard);
        assert!(idle_services_to_stop(&state, Utc::now()).await.is_empty());
        let later = Utc::now() + chrono::Duration::minutes(6);
        assert_eq!(
            idle_services_to_stop(&state, later).await,
            vec![(ServiceId::QwenVl, 5)]
        );
    }

    #[tokio::test]
    async fn watchdog_multi_account_polls_without_cli_and_isolates_guardrail() {
        use crate::accounts::{
            AccountRecord, AccountsStore, AuthorizedUserCredentials, ACCOUNTS_TEST_ENV_LOCK,
        };
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::IntoResponse;
        use axum::routing::{get, post};
        use axum::{Form, Json, Router};
        use serde_json::json;
        use std::sync::Mutex as StdMutex;

        let _env_guard = ACCOUNTS_TEST_ENV_LOCK.lock().await;
        let root = std::env::temp_dir().join(format!("colab-wd-multi-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();

        let bal_a = Arc::new(StdMutex::new(20.0_f64));
        let bal_b = Arc::new(StdMutex::new(50.0_f64));
        let ba_ccu = Arc::clone(&bal_a);
        let bb_ccu = Arc::clone(&bal_b);

        let app = Router::new()
            .route(
                "/token",
                post(|Form(params): Form<HashMap<String, String>>| async move {
                    let rt = params.get("refresh_token").map(String::as_str).unwrap_or("");
                    let tok = if rt == "ref_a" { "mock-wd-a" } else { "mock-wd-b" };
                    (
                        StatusCode::OK,
                        Json(json!({"access_token": tok, "expires_in": 3600, "token_type": "Bearer"})),
                    )
                        .into_response()
                }),
            )
            .route(
                "/tun/m/ccu-info",
                get(move |headers: HeaderMap| {
                    let ba = Arc::clone(&ba_ccu);
                    let bb = Arc::clone(&bb_ccu);
                    async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("");
                        let bal = if auth.contains("mock-wd-a") {
                            *ba.lock().unwrap()
                        } else {
                            *bb.lock().unwrap()
                        };
                        (
                            StatusCode::OK,
                            format!(
                                ")]}}'\n{{\"currentBalance\":{bal},\"consumptionRateHourly\":1.5,\"assignmentsCount\":1}}"
                            ),
                        )
                            .into_response()
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let tok_url = format!("{base}/token");
        let prev_tok = std::env::var_os("OAUTH_TOKEN_URL");
        let prev_api = std::env::var_os("COLAB_API_BASE_URL");
        std::env::set_var("OAUTH_TOKEN_URL", &tok_url);
        std::env::set_var("COLAB_API_BASE_URL", &base);

        let mut store = AccountsStore::load_from_dir(root.clone());
        store.accounts = vec![
            AccountRecord {
                id: "acc_a".to_string(),
                email: "a@example.com".to_string(),
                label: "A".to_string(),
                added_at: "2026-11-28T00:00:00Z".to_string(),
                last_usage: None,
                ..Default::default()
            },
            AccountRecord {
                id: "acc_b".to_string(),
                email: "b@example.com".to_string(),
                label: "B".to_string(),
                added_at: "2026-11-28T00:00:00Z".to_string(),
                last_usage: None,
                ..Default::default()
            },
        ];
        store.active_account_id = Some("acc_a".to_string());
        store.save().unwrap();
        store
            .write_authorized_user(
                "acc_a",
                &AuthorizedUserCredentials {
                    cred_type: "authorized_user".to_string(),
                    client_id: "c".to_string(),
                    client_secret: "s".to_string(),
                    refresh_token: "ref_a".to_string(),
                    token: None,
                    token_uri: None,
                    scopes: None,
                    expiry: None,
                    account: None,
                    universe_domain: None,
                },
            )
            .unwrap();
        store
            .write_authorized_user(
                "acc_b",
                &AuthorizedUserCredentials {
                    cred_type: "authorized_user".to_string(),
                    client_id: "c".to_string(),
                    client_secret: "s".to_string(),
                    refresh_token: "ref_b".to_string(),
                    token: None,
                    token_uri: None,
                    scopes: None,
                    expiry: None,
                    account: None,
                    universe_domain: None,
                },
            )
            .unwrap();

        let cfg = AppConfig {
            daily_cu_limit: Some(2.0),
            notifications_enabled: true,
            language: "en".to_string(),
            ..Default::default()
        };
        let state = AppState::new_with_accounts(cfg, store);

        // Initial poll establishes baselines 20.0 and 50.0
        let s1 = check_cu_guardrails(&state).await.unwrap();
        assert_eq!(s1.balance_cu, Some(20.0));
        assert!(!s1.guardrail_triggered);

        // Drop acc_a by 2.5 (triggers guardrail) and acc_b by 0.5 (stays untriggered)
        *bal_a.lock().unwrap() = 17.5;
        *bal_b.lock().unwrap() = 49.5;
        let s2 = check_cu_guardrails(&state).await.unwrap();
        assert!(s2.guardrail_triggered);

        let usage_map = state.usage_by_account.read().await;
        assert!(usage_map.get("acc_a").unwrap().guardrail_triggered);
        assert!(!usage_map.get("acc_b").unwrap().guardrail_triggered);
        drop(usage_map);

        // Multi-account mode must alert like single-account mode when it kills VMs.
        let sent = state.sent_notifications();
        assert_eq!(sent.len(), 1, "one guardrail notification expected: {sent:?}");
        assert_eq!(sent[0].title, "CU Guardrail Triggered");
        assert_eq!(sent[0].urgency, crate::notifications::NotificationUrgency::Critical);

        // Clearing the active account's guardrail must also clear a pending kill retry.
        state
            .guardrail_kill_pending
            .store(true, std::sync::atomic::Ordering::SeqCst);
        state.config.write().await.daily_cu_limit = None;
        let s3 = check_cu_guardrails(&state).await.unwrap();
        assert!(!s3.guardrail_triggered);
        assert!(
            !guardrail_kill_retry_due(&state),
            "cleared guardrail must reset the pending kill retry"
        );

        match prev_tok {
            Some(v) => std::env::set_var("OAUTH_TOKEN_URL", v),
            None => std::env::remove_var("OAUTH_TOKEN_URL"),
        }
        match prev_api {
            Some(v) => std::env::set_var("COLAB_API_BASE_URL", v),
            None => std::env::remove_var("COLAB_API_BASE_URL"),
        }
        server.abort();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn reconcile_drive_idle_preserves_configured_when_enabled_and_respects_lock() {
        let state_enabled = AppState::new(AppConfig {
            use_drive_cache: true,
            ..Default::default()
        });
        assert_eq!(
            state_enabled.get_drive_state().await.drive_status,
            DriveStatus::Configured
        );
        state_enabled
            .set_drive_state(DriveStatus::Mounted, None, None, None)
            .await;

        // While mount lock is held, reconcile skips resetting
        {
            let _mount_guard = state_enabled.drive_mount_lock.lock().await;
            reconcile_drive_idle_if_no_active_services(&state_enabled).await;
            assert_eq!(
                state_enabled.get_drive_state().await.drive_status,
                DriveStatus::Mounted
            );
        }

        // Once lock is released and no services are active, Mounted resets to Configured
        reconcile_drive_idle_if_no_active_services(&state_enabled).await;
        assert_eq!(
            state_enabled.get_drive_state().await.drive_status,
            DriveStatus::Configured
        );

        // When use_drive_cache is false, Mounted resets to Disabled
        let state_disabled = AppState::new(AppConfig {
            use_drive_cache: false,
            ..Default::default()
        });
        state_disabled
            .set_drive_state(DriveStatus::Mounted, None, None, None)
            .await;
        reconcile_drive_idle_if_no_active_services(&state_disabled).await;
        assert_eq!(
            state_disabled.get_drive_state().await.drive_status,
            DriveStatus::Disabled
        );
    }

    #[tokio::test]
    async fn blender_health_fills_meta_and_error_keeps_dirty_state() {
        use axum::{routing::get, Json, Router};
        use serde_json::json;

        let mock_app = Router::new().route(
            "/health",
            get(|| async {
                Json(json!({
                    "status": "ok", "loaded": true, "stage": "ready",
                    "busy": true, "dirty_scene": true, "cycles_device": "CUDA",
                    "blender_version": "5.2.5", "instance_id": "inst-1",
                    "gpu_name": "NVIDIA L4"
                }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_app).await;
        });

        let state = AppState::new(AppConfig::default());
        let rescue = crate::state::RescueInfo {
            at: chrono::Utc::now(),
            reason: "user".to_string(),
            path: None,
            deps_path: None,
            size_bytes: None,
            sha256: None,
            error: Some("transport_unavailable".to_string()),
        };
        state.set_blender_last_rescue(Some(rescue.clone()));
        {
            let mut svcs = state.services.write().await;
            let rt = svcs.get_mut(&ServiceId::Blender).unwrap();
            rt.status = ServiceStatus::Running;
            rt.tunnel_connected = true;
            rt.local_port = port;
        }

        let mut fail_counts = HashMap::new();
        check_running_tunnels(&state, &mut fail_counts).await;
        let meta = state.blender_meta_snapshot().expect("meta from /health");
        assert!(meta.busy);
        assert_eq!(meta.cycles_device.as_deref(), Some("CUDA"));
        assert_eq!(meta.last_known_dirty, Some(true));
        assert_eq!(meta.last_rescue, Some(rescue), "last rescue survives a health update");
        assert_eq!(
            state.services.read().await[&ServiceId::Blender]
                .resources
                .as_ref()
                .and_then(|r| r.gpu_name.clone())
                .as_deref(),
            Some("NVIDIA L4")
        );

        mark_running_service_error(&state, ServiceId::Blender, "tunnel died".to_string()).await;
        let meta = state.blender_meta_snapshot().expect("meta is kept on Error");
        assert!(!meta.busy);
        assert_eq!(meta.last_known_dirty, Some(true));
        assert!(meta.assume_dirty());
        assert_eq!(state.services.read().await[&ServiceId::Blender].resources, None);
        server.abort();
    }

    #[tokio::test]
    async fn check_running_tunnels_updates_resources_and_error_clears_resources() {
        use axum::{routing::get, Json, Router};
        use serde_json::json;

        let mock_app = Router::new().route(
            "/health",
            get(|| async {
                Json(json!({
                    "status": "ok",
                    "loaded": true,
                    "resources": {
                        "gpu_name": "NVIDIA H100 80GB HBM3",
                        "gpu_model": "NVIDIA H100 80GB HBM3",
                        "vram_used_mb": 24576.0,
                        "vram_total_mb": 81920.0,
                        "ram_used_mb": 32768.0,
                        "ram_total_mb": 131072.0,
                        "disk_used_gb": 50.0,
                        "disk_total_gb": 240.0,
                        "cpu_cores": 64
                    }
                }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_app).await;
        });

        let state = AppState::new(AppConfig::default());
        {
            let mut svcs = state.services.write().await;
            let rt = svcs.get_mut(&ServiceId::QwenVl).unwrap();
            rt.status = ServiceStatus::Running;
            rt.tunnel_connected = true;
            rt.local_port = port;
            rt.resources = None;
        }

        let mut fail_counts = HashMap::new();
        check_running_tunnels(&state, &mut fail_counts).await;

        {
            let svcs = state.services.read().await;
            let res = svcs[&ServiceId::QwenVl]
                .resources
                .as_ref()
                .expect("watchdog should populate resources from /health");
            assert_eq!(res.gpu_model.as_deref(), Some("NVIDIA H100 80GB HBM3"));
            assert_eq!(res.vram_total_mb, Some(81920.0));
            assert_eq!(res.cpu_cores, Some(64));
        }

        mark_running_service_error(&state, ServiceId::QwenVl, "tunnel died".to_string()).await;
        {
            let svcs = state.services.read().await;
            assert_eq!(svcs[&ServiceId::QwenVl].status, ServiceStatus::Error);
            assert_eq!(svcs[&ServiceId::QwenVl].resources, None);
        }

        server.abort();
    }

    #[test]
    fn should_reconcile_runs_for_running_or_error_service_even_without_usage_poll() {
        assert!(should_reconcile_sessions(true, None, 1, false, 0, false));
        assert!(should_reconcile_sessions(true, Some(true), 2, false, 0, true));
        assert!(!should_reconcile_sessions(true, Some(true), 2, false, 0, false));
        assert!(should_reconcile_sessions(true, Some(true), 2, true, 1, false));
        assert!(!should_reconcile_sessions(true, Some(false), 2, false, 0, true));
        assert!(!should_reconcile_sessions(false, Some(true), 1, true, 1, true));
    }

    #[tokio::test]
    async fn watchdog_tick_reconciles_disappeared_running_service_and_clears_resources_without_usage_poll() {
        use axum::{routing::get, Json, Router};
        use serde_json::json;

        let mock_app = Router::new().route(
            "/health",
            get(|| async {
                Json(json!({
                    "status": "ok",
                    "loaded": true,
                    "resources": {
                        "gpu_name": "NVIDIA A100-SXM4-80GB",
                        "gpu_model": "NVIDIA A100-SXM4-80GB",
                        "vram_used_mb": 24576.0,
                        "vram_total_mb": 81920.0,
                        "ram_used_mb": 16384.0,
                        "ram_total_mb": 85504.0,
                        "disk_used_gb": 40.0,
                        "disk_total_gb": 235.7,
                        "cpu_cores": 12
                    }
                }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_app).await;
        });

        let state = AppState::new(AppConfig::default());
        {
            let mut svcs = state.services.write().await;
            let rt = svcs.get_mut(&ServiceId::QwenVl).unwrap();
            rt.status = ServiceStatus::Running;
            rt.tunnel_connected = true;
            rt.local_port = port;
            rt.resources = Some(VmResources {
                gpu_name: Some("NVIDIA A100-SXM4-80GB".to_string()),
                gpu_model: Some("NVIDIA A100-SXM4-80GB".to_string()),
                vram_used_mb: Some(24576.0),
                vram_total_mb: Some(81920.0),
                vram_used_gb: Some(24.0),
                vram_total_gb: Some(80.0),
                ram_used_mb: Some(16384.0),
                ram_total_mb: Some(85504.0),
                ram_used_gb: Some(16.0),
                ram_total_gb: Some(83.5),
                disk_used_gb: Some(40.0),
                disk_total_gb: Some(235.7),
                cpu_cores: Some(12),
            });
        }

        let cadence_cfg = compute_watchdog_cadence_config(1, 60);
        let mut loop_state = WatchdogLoopState::default();
        let mut sessions_fetched = false;

        // Tick 2: active_every_n_ticks == 30 so polled_this_tick is false,
        // yet reconcile_sessions must still run for the Running service.
        let (polled, reconciled) = run_watchdog_tick_with(
            &state,
            2,
            cadence_cfg,
            true,
            &mut loop_state,
            || {
                sessions_fetched = true;
                async { Ok(Vec::new()) }
            },
        )
        .await;

        assert!(!polled);
        assert!(reconciled);
        assert!(sessions_fetched);

        {
            let svcs = state.services.read().await;
            let rt = &svcs[&ServiceId::QwenVl];
            assert_eq!(rt.status, ServiceStatus::Error);
            assert!(!rt.tunnel_connected);
            assert_eq!(rt.resources, None);
            assert!(rt
                .error_message
                .as_deref()
                .unwrap_or("")
                .contains("no longer active"));
        }

        server.abort();
    }

    #[test]
    fn plan_reconciliation_clears_stale_vm_burning_warning_when_session_gone() {
        let mut services = HashMap::new();
        let mut flux = ServiceRuntimeState::initial(ServiceId::Flux, 18002);
        flux.status = ServiceStatus::Error;
        flux.error_message = Some(
            "Remote worker `flux` failed: torchao mismatch (Remote VM `colabdash-flux` is still running and consuming CU — click Stop to terminate.)".to_string(),
        );
        services.insert(ServiceId::Flux, flux);
        services.insert(
            ServiceId::QwenVl,
            ServiceRuntimeState::initial(ServiceId::QwenVl, 18001),
        );
        services.insert(
            ServiceId::TtsTr,
            ServiceRuntimeState::initial(ServiceId::TtsTr, 18003),
        );

        let plan = plan_session_reconciliation(&services, &[], &[]);
        assert_eq!(
            plan.actions,
            vec![SessionReconcileAction::ClearStaleErrorVmWarning {
                service: ServiceId::Flux
            }]
        );
    }

    #[test]
    fn reconciliation_clears_stop_failure_once_session_is_gone_but_keeps_it_while_alive() {
        let mut services = AppState::new(AppConfig::default())
            .services
            .try_read()
            .unwrap()
            .clone();
        {
            let rt = services.get_mut(&ServiceId::Flux).unwrap();
            rt.status = ServiceStatus::Error;
            rt.error_message = Some(format!(
                "{} `colabdash-flux`: HTTP 503. It may still be running and consuming compute units; retry Stop.",
                colab::tunnel::STOP_FAILED_PREFIX
            ));
        }
        let gone = plan_session_reconciliation(&services, &[], &[]);
        assert!(
            gone.actions.contains(&SessionReconcileAction::ClearStaleErrorVmWarning {
                service: ServiceId::Flux
            }),
            "{:?}",
            gone.actions
        );
        let alive = plan_session_reconciliation(
            &services,
            &[LiveSessionInfo {
                name: "colabdash-flux".into(),
                endpoint: None,
                hardware: None,
                shape: None,
                variant: None,
            }],
            &[],
        );
        assert!(!alive
            .actions
            .contains(&SessionReconcileAction::ClearStaleErrorVmWarning {
                service: ServiceId::Flux
            }));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_resets_stop_failure_to_sleeping_when_session_disappeared() {
        let state = AppState::new(AppConfig::default());
        {
            let mut svcs = state.services.write().await;
            let rt = svcs.get_mut(&ServiceId::Flux).unwrap();
            rt.status = ServiceStatus::Error;
            rt.error_message = Some(format!(
                "{} `colabdash-flux`: HTTP 503.",
                colab::tunnel::STOP_FAILED_PREFIX
            ));
        }
        let mut warnings = HashMap::new();
        let mut external = Vec::new();
        reconcile_sessions(&state, None, Ok(vec![]), &mut warnings, &mut external).await;
        let svcs = state.services.read().await;
        assert_eq!(svcs[&ServiceId::Flux].status, ServiceStatus::Sleeping);
        assert_eq!(svcs[&ServiceId::Flux].error_message, None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn guardrail_kill_failure_is_logged_and_retried_on_next_poll() {
        use crate::test_support::{MockColabPathGuard, COLAB_PATH_LOCK};
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let counter = std::env::temp_dir().join(format!("colab-stops-{}", uuid::Uuid::new_v4()));
        let _mock = MockColabPathGuard::new(&format!(
            r#"#!/usr/bin/env python3
import sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "usage":
    print("Current balance: 100.0 compute units\nUsage rate: 1.0/hr\nActive assignments: 1")
elif cmd == "sessions":
    print("[colabdash-flux] gpu-l4-s-abc | Hardware: L4 | Shape: Standard | Variant: GPU")
elif cmd == "stop":
    open({counter}, "a").write("x")
    print("[colab] Error: HTTP 503 Service Unavailable", file=sys.stderr)
    sys.exit(1)
sys.exit(0)
"#,
            counter = serde_json::to_string(&counter.display().to_string()).unwrap()
        ));
        let cfg = AppConfig {
            daily_cu_limit: Some(10.0),
            notifications_enabled: false,
            ..Default::default()
        };
        let state = AppState::new(cfg);
        {
            let mut usage = state.usage.write().await;
            usage.daily_date = crate::state::local_today();
            usage.daily_cu_spent = 50.0;
        }
        let stops = || std::fs::read_to_string(&counter).map(|s| s.len()).unwrap_or(0);

        let snap = check_cu_guardrails(&state).await.expect("usage poll succeeds");
        assert!(snap.guardrail_triggered);
        let first = stops();
        assert!(first > 0, "guardrail must try to stop VMs");
        assert!(
            state.logs.read().await.iter().any(|l| l.level == LogLevel::Error
                && l.message.contains("CU guardrail could not stop")
                && l.message.contains("503")),
            "failed guardrail kill must be reported with its cause"
        );

        // Next poll: guardrail already triggered and no managed service is Running/Error, but
        // the VM it failed to stop is still billing, so the kill must be retried.
        check_cu_guardrails(&state).await.expect("usage poll succeeds");
        let second = stops();
        let _ = std::fs::remove_file(&counter);
        assert!(second > first, "failed guardrail kill must be retried (stops: {first} -> {second})");
    }

    #[tokio::test]
    async fn watchdog_loop_survives_a_panicking_tick() {
        let state = AppState::new(AppConfig::default());
        let ran = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let ran_in_tick = Arc::clone(&ran);
        let handle = tokio::spawn(run_watchdog_loop(
            Arc::clone(&state),
            Duration::from_millis(10),
            move |tick_count, loop_state| {
                let ran = Arc::clone(&ran_in_tick);
                async move {
                    if tick_count == 1 {
                        panic!("injected watchdog tick fault");
                    }
                    ran.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    loop_state
                }
            },
        ));
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while ran.load(std::sync::atomic::Ordering::SeqCst) < 3
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let alive = !handle.is_finished();
        handle.abort();
        assert!(alive, "one panicking tick must not end the watchdog (CU guardrail, idle stop)");
        assert!(ran.load(std::sync::atomic::Ordering::SeqCst) >= 3);
        assert!(
            state.logs.read().await.iter().any(|l| l.level == LogLevel::Error
                && l.message.contains("injected watchdog tick fault")),
            "the panic must be reported, not silently swallowed"
        );
    }

    // ---------------------------------------------------------------------------------------
    // Blender lifecycle (WP-L): busy keeps the VM, health threshold, D9 auto-stop in Error.
    // ---------------------------------------------------------------------------------------

    #[test]
    fn blender_error_episode_tracks_entry_and_boot_origin() {
        let t0 = Utc::now();
        let mut episode = None;
        let mut last = None;
        track_blender_error_episode(&mut episode, &mut last, ServiceStatus::Starting, t0);
        assert_eq!(episode, None);
        let t1 = t0 + chrono::Duration::seconds(15);
        track_blender_error_episode(&mut episode, &mut last, ServiceStatus::Error, t1);
        assert_eq!(
            episode,
            Some(BlenderErrorEpisode {
                since: t1,
                after_boot: true
            })
        );
        // Staying in Error keeps the original entry time.
        track_blender_error_episode(
            &mut episode,
            &mut last,
            ServiceStatus::Error,
            t1 + chrono::Duration::minutes(3),
        );
        assert_eq!(episode.unwrap().since, t1);
        // Leaving Error closes it; Running -> Error is a runtime error, not a failed boot.
        track_blender_error_episode(&mut episode, &mut last, ServiceStatus::Running, t1);
        assert_eq!(episode, None);
        track_blender_error_episode(&mut episode, &mut last, ServiceStatus::Error, t1);
        assert!(!episode.unwrap().after_boot);
    }

    #[test]
    fn blender_error_stop_due_follows_d9() {
        let now = Utc::now();
        let runtime = BlenderErrorEpisode {
            since: now - chrono::Duration::minutes(16),
            after_boot: false,
        };
        let boot = BlenderErrorEpisode {
            since: now - chrono::Duration::minutes(11),
            after_boot: true,
        };
        let fresh_boot = BlenderErrorEpisode {
            since: now - chrono::Duration::minutes(9),
            after_boot: true,
        };
        let err = ServiceStatus::Error;
        // (a) runtime error / orphan: idle timeout counted from entering Error.
        assert_eq!(
            blender_error_stop_due(err, true, Some(&runtime), 15, now),
            Some(15)
        );
        assert_eq!(
            blender_error_stop_due(err, true, Some(&runtime), 20, now),
            None
        );
        assert_eq!(
            blender_error_stop_due(err, true, Some(&runtime), 0, now),
            None,
            "0 disables"
        );
        // (b) failed boot: 10 min (or the shorter idle timeout), even with idle stop disabled.
        assert_eq!(
            blender_error_stop_due(err, true, Some(&boot), 15, now),
            Some(10)
        );
        assert_eq!(
            blender_error_stop_due(err, true, Some(&boot), 0, now),
            Some(10)
        );
        assert_eq!(
            blender_error_stop_due(err, true, Some(&fresh_boot), 5, now),
            Some(5)
        );
        assert_eq!(
            blender_error_stop_due(err, true, Some(&fresh_boot), 15, now),
            None
        );
        // Nothing to stop without a live session, outside Error, or without an episode.
        assert_eq!(
            blender_error_stop_due(err, false, Some(&runtime), 15, now),
            None
        );
        assert_eq!(
            blender_error_stop_due(ServiceStatus::Running, true, Some(&runtime), 15, now),
            None
        );
        assert_eq!(blender_error_stop_due(err, true, None, 15, now), None);
    }

    #[tokio::test]
    async fn idle_stop_skips_a_busy_blender_but_not_an_idle_one() {
        let mut cfg = AppConfig::default();
        cfg.services
            .get_mut(&ServiceId::Blender)
            .unwrap()
            .idle_timeout_minutes = 5;
        let state = AppState::new(cfg);
        let t0 = Utc::now() - chrono::Duration::minutes(30);
        {
            let mut services = state.services.write().await;
            let rt = services.get_mut(&ServiceId::Blender).unwrap();
            rt.status = ServiceStatus::Running;
            rt.started_at = Some(t0);
            rt.last_activity_at = Some(t0);
        }
        state.update_blender_meta(|m| m.busy = true);
        assert!(
            idle_services_to_stop(&state, Utc::now()).await.is_empty(),
            "a render in progress must keep the VM"
        );
        state.update_blender_meta(|m| m.busy = false);
        assert_eq!(
            idle_services_to_stop(&state, Utc::now()).await,
            vec![(ServiceId::Blender, 5)]
        );
    }

    #[tokio::test]
    async fn busy_blender_health_counts_as_activity_and_blender_tolerates_four_failed_probes() {
        use axum::{routing::get, Json, Router};
        let app = Router::new().route(
            "/health",
            get(|| async {
                Json(serde_json::json!({
                    "status": "ok", "loaded": true, "busy": true, "dirty_scene": true,
                    "drive_mounted": false, "blender_version": "5.2.5"
                }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let state = AppState::new(AppConfig::default());
        let old = Utc::now() - chrono::Duration::minutes(40);
        {
            let mut svcs = state.services.write().await;
            let rt = svcs.get_mut(&ServiceId::Blender).unwrap();
            rt.status = ServiceStatus::Running;
            rt.local_port = port;
            rt.last_activity_at = Some(old);
        }
        let mut fail_counts = HashMap::new();
        check_running_tunnels(&state, &mut fail_counts).await;
        let last = state.services.read().await[&ServiceId::Blender].last_activity_at;
        assert!(last.unwrap() > old, "busy worker must refresh activity");
        assert!(state.blender_meta_snapshot().unwrap().busy);

        let mut warned = false;
        warn_unsaved_blender_scene(&state, &mut warned).await;
        warn_unsaved_blender_scene(&state, &mut warned).await;
        let warns = state
            .logs
            .read()
            .await
            .iter()
            .filter(|l| {
                l.message
                    .contains("unsaved changes and Google Drive is not mounted")
            })
            .count();
        assert_eq!(warns, 1, "warn once per transition");
        assert!(warned);

        // The worker goes away (nothing listens on the port any more): Blender survives three
        // failed probes, the fourth marks Error.
        server.abort();
        state
            .services
            .write()
            .await
            .get_mut(&ServiceId::Blender)
            .unwrap()
            .local_port = crate::test_support::unique_free_port();
        for i in 1..=3 {
            check_running_tunnels(&state, &mut fail_counts).await;
            assert_eq!(
                state.services.read().await[&ServiceId::Blender].status,
                ServiceStatus::Running,
                "probe {i}"
            );
        }
        check_running_tunnels(&state, &mut fail_counts).await;
        let rt = state.services.read().await[&ServiceId::Blender].clone();
        assert_eq!(rt.status, ServiceStatus::Error);
        assert!(rt.error_message.unwrap().contains("failed 4 consecutive"));
        let meta = state.blender_meta_snapshot().unwrap();
        assert!(!meta.busy, "nothing runs on an unreachable worker");
        assert_eq!(meta.last_known_dirty, Some(true));
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn watchdog_stops_a_blender_vm_left_in_error_through_the_rescue_path() {
        use crate::test_support::{MockColabPathGuard, COLAB_PATH_LOCK};
        let _lock = COLAB_PATH_LOCK.lock().await;
        let mock = MockColabPathGuard::new(
            r#"#!/usr/bin/env python3
import os, sys
base = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[1:]
cmd = args[0] if args else ""
if cmd == "exec":
    sys.stdin.read()
with open(os.path.join(base, "commands.log"), "a") as f:
    f.write(" ".join(args) + "\n")
if cmd == "exec":
    sys.exit(1)
sys.exit(0)
"#,
        );
        let cfg = AppConfig {
            notifications_enabled: false,
            ..Default::default()
        };
        let state = AppState::new(cfg);
        {
            let mut svcs = state.services.write().await;
            let rt = svcs.get_mut(&ServiceId::Blender).unwrap();
            rt.status = ServiceStatus::Error;
            rt.error_message = Some("Orphaned Colab VM `colabdash-blender` (L4) ...".into());
            rt.local_port = crate::test_support::unique_free_port();
        }
        let live = vec![LiveSessionInfo {
            name: "colabdash-blender".into(),
            endpoint: Some("gpu-l4-s-abc".into()),
            hardware: Some("L4".into()),
            shape: None,
            variant: None,
        }];
        let mut loop_state = WatchdogLoopState {
            blender_error_episode: Some(BlenderErrorEpisode {
                since: Utc::now() - chrono::Duration::minutes(20),
                after_boot: false,
            }),
            blender_last_status: Some(ServiceStatus::Error),
            ..Default::default()
        };
        let cadence = compute_watchdog_cadence_config(15, 60);
        let live_for_tick = live.clone();
        run_watchdog_tick_with(&state, 1, cadence, true, &mut loop_state, || async move {
            Ok(live_for_tick)
        })
        .await;
        assert!(loop_state.blender_session_live);
        assert_eq!(
            loop_state.blender_error_episode, None,
            "fires once per episode"
        );

        timeout_until_sleeping(&state).await;
        assert_eq!(
            state
                .pre_stop_calls
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );
        assert_eq!(state.blender_last_rescue().unwrap().reason, "idle");
        let cmds = std::fs::read_to_string(mock.dir.join("commands.log")).unwrap();
        assert!(
            cmds.lines()
                .any(|l| l.starts_with("stop -s colabdash-blender")),
            "{cmds}"
        );

        // A fresh Error episode with a live session is not stopped before its time.
        let state = AppState::new(AppConfig {
            notifications_enabled: false,
            ..Default::default()
        });
        state
            .services
            .write()
            .await
            .get_mut(&ServiceId::Blender)
            .unwrap()
            .status = ServiceStatus::Error;
        let mut loop_state = WatchdogLoopState::default();
        run_watchdog_tick_with(&state, 1, cadence, true, &mut loop_state, || async move {
            Ok(live)
        })
        .await;
        assert!(loop_state.blender_error_episode.is_some());
        assert_eq!(
            state.services.read().await[&ServiceId::Blender].status,
            ServiceStatus::Error
        );
        assert_eq!(
            state
                .pre_stop_calls
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
    }

    #[cfg(unix)]
    async fn timeout_until_sleeping(state: &Arc<AppState>) {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if state.services.read().await[&ServiceId::Blender].status
                    == ServiceStatus::Sleeping
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the D9 stop must finish");
    }

    /// The watchdog's own stop calls pass their reasons to the Blender pre-stop hook.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn idle_stop_and_guardrail_kill_pass_their_reasons_to_the_blender_hook() {
        use crate::test_support::{MockColabPathGuard, COLAB_PATH_LOCK};
        let _lock = COLAB_PATH_LOCK.lock().await;
        // `exec` fails, so the tunnel-less rescue ends at once; everything else succeeds.
        let _mock = MockColabPathGuard::new(
            "#!/usr/bin/env python3\nimport sys\nif sys.argv[1:2] == ['exec']:\n    sys.stdin.read()\n    sys.exit(1)\nsys.exit(0)\n",
        );
        let running_blender = |idle: u64| async move {
            let mut cfg = AppConfig {
                notifications_enabled: false,
                ..Default::default()
            };
            cfg.services
                .get_mut(&ServiceId::Blender)
                .unwrap()
                .idle_timeout_minutes = idle;
            let state = AppState::new(cfg);
            {
                let mut svcs = state.services.write().await;
                let rt = svcs.get_mut(&ServiceId::Blender).unwrap();
                rt.status = ServiceStatus::Running;
                rt.local_port = crate::test_support::unique_free_port();
                let old = Utc::now() - chrono::Duration::minutes(30);
                rt.started_at = Some(old);
                rt.last_activity_at = Some(old);
            }
            state
        };

        let state = running_blender(5).await;
        check_idle_timeouts(&state).await;
        timeout_until_sleeping(&state).await;
        assert_eq!(state.blender_last_rescue().unwrap().reason, "idle");

        let state = running_blender(0).await;
        guardrail_kill_all(&state).await;
        assert_eq!(
            state.services.read().await[&ServiceId::Blender].status,
            ServiceStatus::Sleeping
        );
        assert_eq!(state.blender_last_rescue().unwrap().reason, "guardrail");
    }

    #[cfg(unix)]
    async fn wait_for_notification(state: &Arc<AppState>, title: &str) -> Vec<String> {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let sent = state.sent_notifications();
                if sent.iter().any(|n| n.title == title) {
                    break sent.into_iter().map(|n| n.title).collect();
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "no `{title}` notification; sent: {:?}",
                state.sent_notifications()
            )
        })
    }

    /// D9 used to stop the VM without a word of its own: the user only saw a rescue alert (or
    /// nothing) and a card that went back to Sleeping. An idle stop said nothing either.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn auto_stops_notify_with_their_own_reason() {
        use crate::test_support::{MockColabPathGuard, COLAB_PATH_LOCK};
        let _lock = COLAB_PATH_LOCK.lock().await;
        // `exec` fails (no tunnel-less rescue); `stop` fails while `fail-stop` exists.
        let mock = MockColabPathGuard::new(
            "#!/usr/bin/env python3\nimport os, sys\nbase = os.path.dirname(os.path.abspath(__file__))\nif sys.argv[1:2] == ['exec']:\n    sys.stdin.read()\n    sys.exit(1)\nif sys.argv[1:2] == ['stop'] and os.path.exists(os.path.join(base, 'fail-stop')):\n    sys.stderr.write('boom')\n    sys.exit(1)\nsys.exit(0)\n",
        );
        let blender_in_error = || async {
            let state = AppState::new(AppConfig {
                language: "en".into(),
                ..Default::default()
            });
            {
                let mut svcs = state.services.write().await;
                let rt = svcs.get_mut(&ServiceId::Blender).unwrap();
                rt.status = ServiceStatus::Error;
                rt.local_port = crate::test_support::unique_free_port();
            }
            state
        };
        let overdue = || WatchdogLoopState {
            blender_error_episode: Some(BlenderErrorEpisode {
                since: Utc::now() - chrono::Duration::minutes(20),
                after_boot: false,
            }),
            blender_last_status: Some(ServiceStatus::Error),
            blender_session_live: true,
            ..Default::default()
        };

        // 1. D9 stop succeeds: its own notification names the Error state, not idleness.
        let state = blender_in_error().await;
        check_blender_error_vm(&state, &mut overdue()).await;
        let titles = wait_for_notification(&state, "Blender 3D Auto-Stopped").await;
        let sent = state.sent_notifications();
        let own = sent
            .iter()
            .find(|n| n.title == "Blender 3D Auto-Stopped")
            .unwrap();
        assert!(own.body.contains("error state for 15 min"), "{own:?}");
        assert_eq!(own.urgency, crate::notifications::NotificationUrgency::Normal);
        assert!(
            !titles.iter().any(|t| t.contains("Could Not Be Stopped")),
            "{titles:?}"
        );
        // The failed rescue attempt keeps its own alert, worded for a stop.
        let rescue = sent
            .iter()
            .find(|n| n.title == "Blender Scene Not Rescued")
            .expect("rescue alert");
        assert!(rescue.body.contains("before the VM stopped"), "{rescue:?}");
        assert_eq!(
            state.services.read().await[&ServiceId::Blender].status,
            ServiceStatus::Sleeping
        );

        // 2. D9 stop fails: a critical alert says the VM may still be billing.
        std::fs::write(mock.dir.join("fail-stop"), "").unwrap();
        let state = blender_in_error().await;
        check_blender_error_vm(&state, &mut overdue()).await;
        wait_for_notification(&state, "Blender VM Could Not Be Stopped").await;
        let sent = state.sent_notifications();
        let failed = sent
            .iter()
            .find(|n| n.title == "Blender VM Could Not Be Stopped")
            .unwrap();
        assert_eq!(
            failed.urgency,
            crate::notifications::NotificationUrgency::Critical
        );
        assert!(failed.body.contains("may still be running"), "{failed:?}");
        assert!(
            !sent.iter().any(|n| n.title == "Blender 3D Auto-Stopped"),
            "{sent:?}"
        );
        std::fs::remove_file(mock.dir.join("fail-stop")).unwrap();

        // 3. A plain idle stop says so (the event existed but was never sent).
        let mut cfg = AppConfig {
            language: "en".into(),
            ..Default::default()
        };
        cfg.services
            .get_mut(&ServiceId::Blender)
            .unwrap()
            .idle_timeout_minutes = 5;
        let state = AppState::new(cfg);
        {
            let mut svcs = state.services.write().await;
            let rt = svcs.get_mut(&ServiceId::Blender).unwrap();
            rt.status = ServiceStatus::Running;
            rt.local_port = crate::test_support::unique_free_port();
            let old = Utc::now() - chrono::Duration::minutes(30);
            rt.started_at = Some(old);
            rt.last_activity_at = Some(old);
        }
        check_idle_timeouts(&state).await;
        wait_for_notification(&state, "Blender 3D Auto-Stopped").await;
        let sent = state.sent_notifications();
        let idle = sent
            .iter()
            .find(|n| n.title == "Blender 3D Auto-Stopped")
            .unwrap();
        assert!(idle.body.contains("after 5 min idle"), "{idle:?}");
    }
}
