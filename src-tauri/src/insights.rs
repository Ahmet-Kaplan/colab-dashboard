//! Derived metrics and the "needs attention" list (MON-2, MON-4, MON-8).
//!
//! Everything here is a pure computation over inputs gathered elsewhere (machines, usage samples,
//! session history, job logs); the current time is always passed in, so the behaviour is unit
//! testable. Per-machine rates are estimates: Colab reports one rate for the whole account, so
//! the share of each machine is derived from the rate jump when it started and always labelled.

use crate::history::{machine_hours, run_counts, RunCounts, Timeline};
use crate::jobs::{JobInfo, JobState};
use crate::usage_history::UsageSample;
use chrono::{DateTime, Timelike, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const INSIGHTS_SCHEMA: u32 = 1;
/// A sample this close before a period still measures its first drop; an older one is ignored.
const MAX_BASELINE_GAP: f64 = 3600.0;
/// A rate change is attributed to a new machine only if the samples around its start are this
/// close.
const MAX_ATTRIBUTION_GAP: f64 = 900.0;
const FAILED_RUN_WINDOW: f64 = 3600.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Thresholds {
    pub idle_minutes: u32,
    pub stall_minutes: u32,
    pub runway_hours: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            idle_minutes: 30,
            stall_minutes: 15,
            runway_hours: 12.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpendSummary {
    pub today: Option<f64>,
    #[serde(rename = "7d")]
    pub week: Option<f64>,
    #[serde(rename = "30d")]
    pub month: Option<f64>,
    pub measured_since: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Runway {
    pub hours: Option<f64>,
    pub empty_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineInsight {
    pub uptime_s: Option<f64>,
    pub idle_s: Option<f64>,
    pub rate_per_hour: Option<f64>,
    pub rate_estimated: bool,
    pub cost_cu: Option<f64>,
    pub idle_cost_cu: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Critical,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionKind {
    Orphan,
    Runway,
    Idle,
    Stalled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttentionItem {
    pub severity: Severity,
    pub kind: AttentionKind,
    pub subject: String,
    pub message: String,
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Insights {
    pub schema: u32,
    pub generated_at: String,
    pub spend: SpendSummary,
    pub runway: Runway,
    pub machines: HashMap<String, MachineInsight>,
    pub idle_cost_cu: f64,
    pub machine_hours_7d: BTreeMap<String, f64>,
    pub runs: RunCounts,
    pub jobs: Vec<JobInfo>,
    pub attention: Vec<AttentionItem>,
    pub thresholds: Thresholds,
}

/// A machine on the account, with the observations the insights need.
#[derive(Debug, Clone, PartialEq)]
pub struct MachineInput {
    pub id: String,
    pub endpoint: Option<String>,
    pub name: Option<String>,
    pub hardware: Option<String>,
    pub first_seen_at: DateTime<Utc>,
    /// True when the machine may be stopped from the dashboard.
    pub can_stop: bool,
    /// A machine with no local CLI state (browser notebook, another computer): the CLI will not
    /// stop it on its own.
    pub unmanaged: bool,
    /// Seconds since the machine's last observed activity for machines this app runs a service on;
    /// `None` when idle time cannot be observed (external machines).
    pub idle_s: Option<f64>,
}

fn ts_f64(t: DateTime<Utc>) -> f64 {
    t.timestamp() as f64 + t.timestamp_subsec_nanos() as f64 / 1e9
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn iso(t: f64) -> Option<String> {
    DateTime::<Utc>::from_timestamp(t as i64, 0).map(|d| d.to_rfc3339())
}

/// Compute units spent since `since`: the sum of balance drops. Top-ups don't count.
/// Returns `None` when fewer than two samples cover the period.
pub fn spend_since(samples: &[UsageSample], since: f64) -> Option<f64> {
    let mut ordered: Vec<&UsageSample> = samples.iter().collect();
    ordered.sort_by_key(|s| s.ts);
    let since_dt = DateTime::<Utc>::from_timestamp(since as i64, 0)?;
    let mut window: Vec<&UsageSample> = ordered
        .iter()
        .filter(|s| s.ts >= since_dt)
        .copied()
        .collect();
    if let Some(before) = ordered.iter().rev().find(|s| s.ts < since_dt) {
        if since - ts_f64(before.ts) <= MAX_BASELINE_GAP {
            window.insert(0, before);
        }
    }
    if window.len() < 2 {
        return None;
    }
    let mut total = 0.0;
    for pair in window.windows(2) {
        if let (Some(a), Some(b)) = (pair[0].balance_cu, pair[1].balance_cu) {
            total += (a - b).max(0.0);
        }
    }
    Some(total)
}

/// Local midnight before `now`, as Unix seconds. The daily CU window resets at local midnight.
pub fn local_midnight_unix(now: DateTime<Utc>) -> f64 {
    use chrono::{Local, TimeZone};
    let local = now.with_timezone(&Local);
    let naive = local.date_naive().and_hms_opt(0, 0, 0).unwrap();
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|dt| dt.timestamp() as f64)
        .unwrap_or_else(|| ts_f64(now) - local.num_seconds_from_midnight() as f64)
}

pub fn runway(balance: Option<f64>, rate_per_hour: Option<f64>, now: DateTime<Utc>) -> Runway {
    match (balance, rate_per_hour) {
        (Some(b), Some(r)) if b >= 0.0 && r > 0.0 && r.is_finite() && b.is_finite() => {
            let hours = b / r;
            Runway {
                hours: Some((hours * 10.0).round() / 10.0),
                empty_at: iso(ts_f64(now) + hours * 3600.0),
            }
        }
        _ => Runway {
            hours: None,
            empty_at: None,
        },
    }
}

fn around<'a>(
    ordered: &'a [&'a UsageSample],
    t: DateTime<Utc>,
) -> (Option<&'a UsageSample>, Option<&'a UsageSample>) {
    let mut before = None;
    let mut after = None;
    for sample in ordered {
        if sample.ts <= t {
            before = Some(*sample);
        } else if after.is_none() {
            after = Some(*sample);
            break;
        }
    }
    (before, after)
}

/// Each machine's compute units per hour as `(rate, estimated)`, keyed by machine id.
///
/// A single machine uses the whole account rate. Otherwise a machine's rate is the jump in the
/// total rate when it started, and the last unknown machine gets what remains of the current rate.
pub fn estimate_rates(
    machines: &[MachineInput],
    timelines: &BTreeMap<String, Timeline>,
    samples: &[UsageSample],
    current_rate: Option<f64>,
) -> HashMap<String, (Option<f64>, bool)> {
    if machines.len() == 1 {
        if let Some(rate) = current_rate {
            let mut out = HashMap::new();
            out.insert(machines[0].id.clone(), (Some(rate), false));
            return out;
        }
    }

    let mut ordered: Vec<&UsageSample> = samples.iter().collect();
    ordered.sort_by_key(|s| s.ts);

    let mut groups: HashMap<(i64, i64), Vec<(String, f64)>> = HashMap::new();
    for machine in machines {
        let created = machine
            .endpoint
            .as_ref()
            .and_then(|ep| timelines.get(ep))
            .map(|tl| tl.created)
            .unwrap_or_else(|| ts_f64(machine.first_seen_at));
        let Some(start) = DateTime::<Utc>::from_timestamp(created as i64, 0) else {
            continue;
        };
        let (before, after) = around(&ordered, start);
        let (Some(before), Some(after)) = (before, after) else {
            continue;
        };
        if ts_f64(after.ts) - ts_f64(before.ts) > MAX_ATTRIBUTION_GAP {
            continue;
        }
        let (Some(rate_before), Some(rate_after)) = (before.rate_per_hour, after.rate_per_hour)
        else {
            continue;
        };
        groups
            .entry((before.ts.timestamp(), after.ts.timestamp()))
            .or_default()
            .push((machine.id.clone(), rate_after - rate_before));
    }

    let mut rates: HashMap<String, (Option<f64>, bool)> = machines
        .iter()
        .map(|m| (m.id.clone(), (None, true)))
        .collect();
    for members in groups.values() {
        if members.len() == 1 && members[0].1 > 0.0 {
            rates.insert(members[0].0.clone(), (Some(members[0].1), true));
        }
    }

    let unknown: Vec<String> = rates
        .iter()
        .filter(|(_, (rate, _))| rate.is_none())
        .map(|(id, _)| id.clone())
        .collect();
    if unknown.len() == 1 {
        if let Some(current) = current_rate {
            let known: f64 = rates.values().filter_map(|(r, _)| *r).sum();
            let rest = current - known;
            if rest > 0.0 {
                rates.insert(unknown[0].clone(), (Some(rest), true));
            }
        }
    }
    rates
}

/// Uptime, idle time, rate and the cost of both for one machine.
pub fn machine_metrics(
    machine: &MachineInput,
    timelines: &BTreeMap<String, Timeline>,
    rate: (Option<f64>, bool),
    now: DateTime<Utc>,
) -> MachineInsight {
    let now_unix = ts_f64(now);
    let created = machine
        .endpoint
        .as_ref()
        .and_then(|ep| timelines.get(ep))
        .map(|tl| tl.created);
    let uptime_s = created.map(|c| (now_unix - c).max(0.0));
    let idle_s = machine.idle_s.map(|s| s.max(0.0));
    let rate_value = rate.0;
    let cost = match (rate_value, uptime_s) {
        (Some(r), Some(u)) => Some(round3(r * u / 3600.0)),
        _ => None,
    };
    let idle_cost = match (rate_value, idle_s) {
        (Some(r), Some(i)) if i > 0.0 => Some(round3(r * i / 3600.0)),
        _ => None,
    };
    MachineInsight {
        uptime_s: uptime_s.map(|v| (v * 10.0).round() / 10.0),
        idle_s: idle_s.map(|v| (v * 10.0).round() / 10.0),
        rate_per_hour: rate_value.map(round3),
        rate_estimated: rate.1,
        cost_cu: cost,
        idle_cost_cu: idle_cost,
    }
}

/// Human durations for attention messages ("45 s", "42 min", "2 h 10 min", "3 days").
pub fn human_duration(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as i64;
    if seconds < 60 {
        return format!("{seconds} s");
    }
    if seconds < 3600 {
        return format!("{} min", seconds / 60);
    }
    if seconds < 2 * 86_400 {
        let h = seconds / 3600;
        let m = (seconds % 3600) / 60;
        return if m == 0 {
            format!("{h} h")
        } else {
            format!("{h} h {m} min")
        };
    }
    format!("{} days", seconds / 86_400)
}

fn safe_arg(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `colab stop -s NAME` when the session name is a safe argument.
pub fn stop_command(name: Option<&str>) -> Option<String> {
    let name = name?;
    safe_arg(name).then(|| format!("colab stop -s {name}"))
}

/// Builds the ordered list of items that need a look, critical ones first.
#[allow(clippy::too_many_arguments)]
pub fn compute_attention(
    machines: &[MachineInput],
    machine_insights: &HashMap<String, MachineInsight>,
    jobs: &[JobInfo],
    timelines: &BTreeMap<String, Timeline>,
    runway_info: &Runway,
    now: DateTime<Utc>,
    thresholds: &Thresholds,
    account_label: Option<&str>,
) -> Vec<AttentionItem> {
    let now_unix = ts_f64(now);
    let mut items: Vec<AttentionItem> = Vec::new();

    // Unmanaged machines: the CLI has no record of them, so nothing stops them on its own.
    for machine in machines.iter().filter(|m| m.unmanaged) {
        let label = machine
            .name
            .clone()
            .or_else(|| machine.endpoint.clone())
            .unwrap_or_else(|| machine.id.clone());
        let severity = if machine.can_stop {
            Severity::Warning
        } else {
            Severity::Critical
        };
        let message = if machine.can_stop {
            format!(
                "{label} is assigned on Colab without a colab CLI session; it keeps billing until you stop it."
            )
        } else {
            format!(
                "{label} is assigned on Colab without a colab CLI session and cannot be stopped here; release it from a machine that can."
            )
        };
        items.push(AttentionItem {
            severity,
            kind: AttentionKind::Orphan,
            subject: label,
            message,
            command: stop_command(machine.name.as_deref()),
            machine_id: Some(machine.id.clone()),
            session: machine.name.clone(),
            path: None,
        });
    }

    if let Some(hours) = runway_info.hours {
        if hours < thresholds.runway_hours {
            let who = account_label.map(|a| format!(" ({a})")).unwrap_or_default();
            items.push(AttentionItem {
                severity: Severity::Critical,
                kind: AttentionKind::Runway,
                subject: "compute units".to_string(),
                message: format!(
                    "Compute units run out in about {}{who}.",
                    human_duration(hours * 3600.0)
                ),
                command: None,
                machine_id: None,
                session: None,
                path: None,
            });
        }
    }

    for machine in machines {
        let Some(insight) = machine_insights.get(&machine.id) else {
            continue;
        };
        let Some(idle_s) = insight.idle_s else {
            continue;
        };
        if idle_s < thresholds.idle_minutes as f64 * 60.0 {
            continue;
        }
        let label = machine
            .name
            .clone()
            .or_else(|| machine.endpoint.clone())
            .unwrap_or_else(|| machine.id.clone());
        let cost = insight
            .idle_cost_cu
            .map(|c| format!(" (about {c:.2} units)"))
            .unwrap_or_default();
        items.push(AttentionItem {
            severity: Severity::Warning,
            kind: AttentionKind::Idle,
            subject: label.clone(),
            message: format!(
                "{label} has been idle for {}{cost}.",
                human_duration(idle_s)
            ),
            command: stop_command(machine.name.as_deref()),
            machine_id: Some(machine.id.clone()),
            session: machine.name.clone(),
            path: None,
        });
    }

    for job in jobs.iter().filter(|j| j.stalled) {
        items.push(AttentionItem {
            severity: Severity::Warning,
            kind: AttentionKind::Stalled,
            subject: job.name.clone(),
            message: format!(
                "{} has printed nothing for {} while {} runs.",
                job.name,
                human_duration(job.silent_s.unwrap_or(0.0)),
                job.session.clone().unwrap_or_else(|| "its machine".to_string())
            ),
            command: Some(format!("tail -n 50 {}", shell_quote(&job.path))),
            machine_id: None,
            session: job.session.clone(),
            path: Some(job.path.clone()),
        });
    }

    let mut failed_sessions: HashSet<String> = HashSet::new();
    for timeline in timelines.values() {
        let recent: Vec<f64> = timeline
            .executions
            .iter()
            .filter(|(t, failed)| *failed && now_unix - t <= FAILED_RUN_WINDOW)
            .map(|(t, _)| *t)
            .collect();
        if let Some(latest) = recent.iter().cloned().fold(None, |acc: Option<f64>, t| {
            Some(acc.map_or(t, |a| a.max(t)))
        }) {
            failed_sessions.insert(timeline.name.clone());
            let error = timeline
                .last_error
                .as_ref()
                .map(|e| format!(": {e}"))
                .unwrap_or_else(|| ".".to_string());
            items.push(AttentionItem {
                severity: Severity::Warning,
                kind: AttentionKind::Failed,
                subject: timeline.name.clone(),
                message: format!(
                    "A run in {} failed {} ago{error}",
                    timeline.name,
                    human_duration(now_unix - latest)
                ),
                command: None,
                machine_id: None,
                session: Some(timeline.name.clone()),
                path: None,
            });
        }
    }

    for job in jobs {
        if job.state != JobState::Failed {
            continue;
        }
        let Some(silent_s) = job.silent_s else {
            continue;
        };
        if silent_s > FAILED_RUN_WINDOW {
            continue;
        }
        if job
            .session
            .as_ref()
            .is_some_and(|s| failed_sessions.contains(s))
        {
            continue;
        }
        let error = job.last_error.clone().unwrap_or_else(|| "unknown error".to_string());
        items.push(AttentionItem {
            severity: Severity::Warning,
            kind: AttentionKind::Failed,
            subject: job.name.clone(),
            message: format!(
                "{} ended with an error {} ago: {error}",
                job.name,
                human_duration(silent_s)
            ),
            command: None,
            machine_id: None,
            session: job.session.clone(),
            path: Some(job.path.clone()),
        });
    }

    items.sort_by_key(|item| match item.severity {
        Severity::Critical => 0,
        Severity::Warning => 1,
    });
    items
}

fn shell_quote(path: &str) -> String {
    if path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | ':'))
    {
        path.to_string()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

/// Inputs gathered from the application state for [`compute_insights`].
pub struct InsightsInput {
    pub machines: Vec<MachineInput>,
    pub timelines: BTreeMap<String, Timeline>,
    pub samples: Vec<UsageSample>,
    pub balance: Option<f64>,
    pub current_rate: Option<f64>,
    pub jobs: Vec<JobInfo>,
    pub thresholds: Thresholds,
    pub account_label: Option<String>,
}

/// Everything the insights endpoint returns, for one moment.
pub fn compute_insights(input: InsightsInput, now: DateTime<Utc>) -> Insights {
    let now_unix = ts_f64(now);
    let live_endpoints: HashSet<String> = input
        .machines
        .iter()
        .filter_map(|m| m.endpoint.clone())
        .collect();
    let rates = estimate_rates(
        &input.machines,
        &input.timelines,
        &input.samples,
        input.current_rate,
    );
    let mut machine_insights = HashMap::new();
    for machine in &input.machines {
        let rate = rates.get(&machine.id).copied().unwrap_or((None, true));
        machine_insights.insert(
            machine.id.clone(),
            machine_metrics(machine, &input.timelines, rate, now),
        );
    }
    let idle_cost_cu: f64 = input
        .machines
        .iter()
        .filter(|m| m.idle_s.is_some())
        .filter_map(|m| machine_insights.get(&m.id).and_then(|i| i.idle_cost_cu))
        .sum();
    let runway_info = runway(input.balance, input.current_rate, now);
    let attention = compute_attention(
        &input.machines,
        &machine_insights,
        &input.jobs,
        &input.timelines,
        &runway_info,
        now,
        &input.thresholds,
        input.account_label.as_deref(),
    );
    let midnight = local_midnight_unix(now);
    let spend = SpendSummary {
        today: spend_since(&input.samples, midnight).map(round3),
        week: spend_since(&input.samples, now_unix - 7.0 * 86_400.0).map(round3),
        month: spend_since(&input.samples, now_unix - 30.0 * 86_400.0).map(round3),
        measured_since: input
            .samples
            .iter()
            .map(|s| s.ts)
            .min()
            .map(|d| d.to_rfc3339()),
    };
    let hours = machine_hours(&input.timelines, now_unix, 7.0, Some(&live_endpoints));
    let machine_hours_7d: BTreeMap<String, f64> = hours
        .into_iter()
        .map(|(k, v)| (k, (v * 10.0).round() / 10.0))
        .collect();
    Insights {
        schema: INSIGHTS_SCHEMA,
        generated_at: now.to_rfc3339(),
        spend,
        runway: runway_info,
        machines: machine_insights,
        idle_cost_cu: round3(idle_cost_cu),
        machine_hours_7d,
        runs: run_counts(&input.timelines, now_unix),
        jobs: input.jobs,
        attention,
        thresholds: input.thresholds,
    }
}

/// Gathers the inputs for the active account from the application state and computes insights.
pub async fn insights_for_state(
    state: &std::sync::Arc<crate::state::AppState>,
) -> Insights {
    let now = Utc::now();
    let (thresholds, job_dirs) = {
        let cfg = state.config.read().await;
        (
            Thresholds {
                idle_minutes: cfg.idle_alert_minutes,
                stall_minutes: cfg.stall_alert_minutes,
                runway_hours: cfg.runway_alert_hours,
            },
            cfg.job_log_dirs.clone(),
        )
    };
    let active_account = state.active_account_id().await;
    let snapshot = crate::machines::snapshot(state).await;
    let usage = snapshot.usage.clone();
    let account_label = active_account.as_ref().and_then(|id| {
        snapshot
            .accounts
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.label.clone())
    });
    let dirs = crate::history::history_dirs_for_state(state).await;
    let timelines = crate::history::load_timelines(&dirs);
    let samples = state.usage_history.samples(active_account.as_deref()).await;
    let services = state.services.read().await.clone();
    let machines: Vec<MachineInput> = snapshot
        .machines
        .iter()
        .filter(|m| m.account_id == active_account)
        .map(|m| {
            let idle_s = match m.service {
                Some(svc) => services.get(&svc).and_then(|rt| {
                    if rt.status == crate::state::ServiceStatus::Running {
                        let last = rt.last_activity_at.or(rt.started_at);
                        Some(
                            last.map(|t| (now - t).num_seconds().max(0) as f64)
                                .unwrap_or(0.0),
                        )
                    } else {
                        None
                    }
                }),
                None => None,
            };
            MachineInput {
                id: m.id.clone(),
                endpoint: m.endpoint.clone(),
                name: m.name.clone(),
                hardware: m.hardware.clone(),
                first_seen_at: m.first_seen_at,
                can_stop: m.can_stop,
                unmanaged: m.origin == crate::machines::MachineOrigin::External,
                idle_s,
            }
        })
        .collect();
    let sessions: Vec<crate::jobs::SessionPresence> = snapshot
        .machines
        .iter()
        .filter(|m| m.account_id == active_account)
        .filter_map(|m| {
            m.name.clone().map(|name| crate::jobs::SessionPresence {
                name,
                active: true,
            })
        })
        .collect();
    let jobs = crate::jobs::build_jobs(
        &[],
        &job_dirs,
        &sessions,
        now,
        thresholds.stall_minutes as f64,
    );
    compute_insights(
        InsightsInput {
            machines,
            timelines,
            samples,
            balance: usage.balance_cu,
            current_rate: usage.usage_rate_per_hour,
            jobs,
            thresholds,
            account_label,
        },
        now,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::{JobInfo, JobState};
    use chrono::TimeZone;

    fn dt(unix: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(unix, 0).unwrap()
    }

    fn sample(t: i64, balance: Option<f64>, rate: Option<f64>) -> UsageSample {
        UsageSample {
            ts: dt(t),
            balance_cu: balance,
            rate_per_hour: rate,
            active_assignments: 1,
        }
    }

    fn machine(id: &str, endpoint: &str, first_seen: i64) -> MachineInput {
        MachineInput {
            id: id.to_string(),
            endpoint: Some(endpoint.to_string()),
            name: Some(id.to_string()),
            hardware: Some("T4".to_string()),
            first_seen_at: dt(first_seen),
            can_stop: true,
            unmanaged: false,
            idle_s: None,
        }
    }

    #[test]
    fn spend_ignores_topups_and_needs_two_samples() {
        let samples = vec![
            sample(1000, Some(100.0), Some(1.0)),
            sample(4600, Some(98.0), Some(1.0)),
            sample(8200, Some(99.0), Some(1.0)), // top-up
            sample(11800, Some(96.0), Some(1.0)),
        ];
        // From t=4600: 100 -> 98 then the top-up to 99 doesn't count, and 99 -> 96 does.
        let spent = spend_since(&samples, 4600.0).unwrap();
        assert!((spent - 5.0).abs() < 1e-9, "got {spent}");
        assert_eq!(spend_since(&samples[..1], 0.0), None);
        // A baseline sample more than an hour older is not used.
        let far = vec![sample(0, Some(100.0), Some(1.0)), sample(10_000, Some(96.0), Some(1.0))];
        assert_eq!(spend_since(&far, 10_000.0), None);
    }

    #[test]
    fn runway_requires_a_positive_rate() {
        let now = dt(10_000);
        let r = runway(Some(100.0), Some(10.0), now);
        assert_eq!(r.hours, Some(10.0));
        assert_eq!(r.empty_at.as_deref(), Some(dt(10_000 + 10 * 3600).to_rfc3339().as_str()));
        assert_eq!(runway(Some(100.0), Some(0.0), now).hours, None);
        assert_eq!(runway(None, Some(5.0), now).hours, None);
    }

    #[test]
    fn single_machine_uses_the_whole_rate_without_estimation_label() {
        let machines = vec![machine("m1", "ep1", 1000)];
        let rates = estimate_rates(&machines, &BTreeMap::new(), &[], Some(2.5));
        assert_eq!(rates.get("m1"), Some(&(Some(2.5), false)));
    }

    #[test]
    fn rate_attribution_uses_the_jump_around_the_start() {
        let machines = vec![machine("m1", "ep1", 1_000), machine("m2", "ep2", 2_000)];
        let mut timelines = BTreeMap::new();
        timelines.insert(
            "ep1".to_string(),
            Timeline {
                endpoint: "ep1".into(),
                name: "m1".into(),
                accelerator: Some("T4".into()),
                created: 1_000.0,
                ended: None,
                last_activity: 1_000.0,
                executions: vec![],
                last_error: None,
            },
        );
        timelines.insert(
            "ep2".to_string(),
            Timeline {
                endpoint: "ep2".into(),
                name: "m2".into(),
                accelerator: Some("A100".into()),
                created: 2_000.0,
                ended: None,
                last_activity: 2_000.0,
                executions: vec![],
                last_error: None,
            },
        );
        let samples = vec![
            sample(940, Some(500.0), Some(0.5)),
            sample(1_060, Some(499.0), Some(1.76)),
            sample(1_940, Some(480.0), Some(1.76)),
            sample(2_060, Some(477.0), Some(13.53)),
        ];
        let rates = estimate_rates(&machines, &timelines, &samples, Some(13.53));
        let m1 = rates.get("m1").unwrap();
        let m2 = rates.get("m2").unwrap();
        assert!((m1.0.unwrap() - 1.26).abs() < 1e-9);
        assert!((m2.0.unwrap() - 11.77).abs() < 1e-9);
        assert!(m1.1 && m2.1);
    }

    #[test]
    fn rate_attribution_leaves_estimates_blank_when_ambiguous() {
        // Two machines start within the same sample step: the rise cannot be split.
        let machines = vec![machine("m1", "ep1", 1_500), machine("m2", "ep2", 1_520)];
        let samples = vec![
            sample(1_000, Some(500.0), Some(1.0)),
            sample(1_900, Some(490.0), Some(12.0)),
        ];
        let rates = estimate_rates(&machines, &BTreeMap::new(), &samples, Some(12.0));
        assert_eq!(rates.get("m1").unwrap().0, None);
        assert_eq!(rates.get("m2").unwrap().0, None);

        // Starts with no nearby samples: two unknowns cannot split the remaining rate.
        let machines = vec![machine("m1", "ep1", 5_000), machine("m2", "ep2", 5_100)];
        let rates = estimate_rates(&machines, &BTreeMap::new(), &samples, Some(12.0));
        assert_eq!(rates.get("m1").unwrap().0, None);
        assert_eq!(rates.get("m2").unwrap().0, None);
    }

    #[test]
    fn attention_orders_critical_first_and_skips_failed_twice() {
        let now = dt(10_000);
        let mut machine = machine("m1", "ep1", 1_000);
        machine.idle_s = Some(40.0 * 60.0);
        let mut insights = HashMap::new();
        insights.insert(
            "m1".to_string(),
            MachineInsight {
                uptime_s: Some(9_000.0),
                idle_s: Some(2_400.0),
                rate_per_hour: Some(2.0),
                rate_estimated: true,
                cost_cu: Some(5.0),
                idle_cost_cu: Some(1.33),
            },
        );
        let mut timelines = BTreeMap::new();
        timelines.insert(
            "ep1".to_string(),
            Timeline {
                endpoint: "ep1".into(),
                name: "m1".into(),
                accelerator: None,
                created: 1_000.0,
                ended: None,
                last_activity: 7_600.0,
                executions: vec![(9_000.0, true)],
                last_error: Some("ValueError: bad".into()),
            },
        );
        let jobs = vec![JobInfo {
            name: "m1.log".to_string(),
            path: "/tmp/m1.log".to_string(),
            session: Some("m1".to_string()),
            size: 10,
            mtime: None,
            silent_s: Some(300.0),
            stalled: false,
            state: JobState::Failed,
            progress: None,
            eta_s: None,
            speed: None,
            metrics: vec![],
            last_error: Some("ValueError: bad".into()),
        }];
        let runway_info = Runway {
            hours: Some(3.0),
            empty_at: None,
        };
        let items = compute_attention(
            &[machine],
            &insights,
            &jobs,
            &timelines,
            &runway_info,
            now,
            &Thresholds::default(),
            None,
        );
        assert_eq!(items[0].severity, Severity::Critical);
        assert_eq!(items[0].kind, AttentionKind::Runway);
        let failure_items: Vec<&AttentionItem> = items
            .iter()
            .filter(|i| i.kind == AttentionKind::Failed)
            .collect();
        assert_eq!(failure_items.len(), 1, "a run reported in history is not listed again");
        let idle = items.iter().find(|i| i.kind == AttentionKind::Idle).unwrap();
        assert_eq!(idle.command.as_deref(), Some("colab stop -s m1"));
    }

    #[test]
    fn unmanaged_machine_is_orphan_and_cannot_be_stopped_critical() {
        let now = dt(10_000);
        let mut machine = machine("browser", "ep-x", 1_000);
        machine.unmanaged = true;
        machine.can_stop = false;
        machine.name = None;
        let items = compute_attention(
            &[machine],
            &HashMap::new(),
            &[],
            &BTreeMap::new(),
            &Runway { hours: None, empty_at: None },
            now,
            &Thresholds::default(),
            None,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, AttentionKind::Orphan);
        assert_eq!(items[0].severity, Severity::Critical);
        assert_eq!(items[0].subject, "ep-x");
    }

    #[test]
    fn machine_metrics_multiply_rate_by_uptime() {
        let mut machine = machine("m1", "ep1", 1_000);
        machine.idle_s = Some(300.0);
        let mut timelines = BTreeMap::new();
        timelines.insert(
            "ep1".to_string(),
            Timeline {
                endpoint: "ep1".into(),
                name: "m1".into(),
                accelerator: None,
                created: 7_200.0, // 1 hour before now
                ended: None,
                last_activity: 9_000.0,
                executions: vec![],
                last_error: None,
            },
        );
        let insight = machine_metrics(&machine, &timelines, (Some(5.0), true), dt(10_800));
        assert_eq!(insight.uptime_s, Some(3600.0));
        assert_eq!(insight.cost_cu, Some(5.0));
        assert_eq!(insight.idle_cost_cu, Some(round3(5.0 * 300.0 / 3600.0)));
        assert!(insight.rate_estimated);
    }

    #[test]
    fn compute_insights_reports_machine_hours_and_runs() {
        let now = dt(100_000);
        let machines = vec![machine("m1", "ep1", 90_000)];
        let mut timelines = BTreeMap::new();
        timelines.insert(
            "ep1".to_string(),
            Timeline {
                endpoint: "ep1".into(),
                name: "m1".into(),
                accelerator: Some("T4".into()),
                created: 90_000.0,
                ended: None,
                last_activity: 95_000.0,
                executions: vec![(95_000.0, false), (96_000.0, true)],
                last_error: Some("ValueError: x".into()),
            },
        );
        let insights = compute_insights(
            InsightsInput {
                machines,
                timelines,
                samples: vec![
                    sample(99_000, Some(200.0), Some(1.0)),
                    sample(99_900, Some(199.0), Some(1.0)),
                ],
                balance: Some(199.0),
                current_rate: Some(1.0),
                jobs: vec![],
                thresholds: Thresholds::default(),
                account_label: None,
            },
            now,
        );
        assert_eq!(insights.schema, 1);
        assert_eq!(insights.machine_hours_7d.get("T4"), Some(&2.8));
        assert_eq!(insights.runs.day.ok, 1);
        assert_eq!(insights.runs.day.failed, 1);
        assert_eq!(insights.machines.get("m1").unwrap().rate_per_hour, Some(1.0));
        assert_eq!(insights.runway.hours, Some(199.0));
    }
}
