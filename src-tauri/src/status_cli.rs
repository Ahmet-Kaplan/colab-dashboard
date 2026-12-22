//! Terminal status command (MON-5).
//!
//! `colab-dashboard status [--json] [--exit-code]` and `colab-dashboard watch` print the same
//! numbers as the dashboard's attention panel without opening the GUI. Everything is read from
//! local files (config, usage history, session history, job logs) plus one optional `colab
//! sessions` call; the config is never written and secrets never reach the output.

use crate::accounts::ColabAccountContext;
use crate::config::AppConfig;
use crate::history;
use crate::insights::{self, InsightsInput, MachineInput, Thresholds};
use crate::jobs::{self, SessionPresence};
use crate::usage_history::UsageSample;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const EXIT_OK: i32 = 0;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_ATTENTION: i32 = 3;

/// Everything the CLI reads from its surroundings, injectable for tests.
type SessionsFn = Arc<dyn Fn() -> Result<Vec<StatusSession>, String> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Env {
    pub config_dir: PathBuf,
    pub now: DateTime<Utc>,
    /// Lists the machines assigned on the account; `None` means "do not contact Colab".
    pub list_sessions: Option<SessionsFn>,
    pub stdout_is_tty: bool,
    pub no_color: bool,
    pub sleep: Arc<dyn Fn(f64) + Send + Sync>,
}

impl Env {
    pub(crate) fn production() -> Self {
        Self {
            config_dir: AppConfig::app_config_dir(),
            now: Utc::now(),
            list_sessions: Some(Arc::new(fetch_sessions)),
            stdout_is_tty: std::io::stdout().is_terminal(),
            no_color: std::env::var_os("NO_COLOR").is_some(),
            sleep: Arc::new(|secs| std::thread::sleep(std::time::Duration::from_secs_f64(secs))),
        }
    }
}

/// One machine line from `colab sessions`, flattened for the status report.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusSession {
    pub name: Option<String>,
    pub endpoint: Option<String>,
    pub hardware: Option<String>,
}

fn fetch_sessions() -> Result<Vec<StatusSession>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("failed to start runtime: {e}"))?;
    rt.block_on(async {
        let auth = active_account_context(&AppConfig::app_config_dir());
        let live = crate::colab::cli::list_sessions_for_context(auth.as_ref()).await?;
        Ok(live
            .into_iter()
            .map(|s| StatusSession {
                name: if s.name.trim().is_empty() || s.name == "?" {
                    None
                } else {
                    Some(s.name)
                },
                endpoint: s.endpoint,
                hardware: s.hardware,
            })
            .collect())
    })
}

/// Returns the subcommand arguments when `args` starts with `status` or `watch`.
pub fn dispatch_args(args: &[String]) -> Option<Vec<String>> {
    match args.first().map(String::as_str) {
        Some("status") | Some("watch") => Some(args.to_vec()),
        _ => None,
    }
}

pub fn run(args: Vec<String>) -> i32 {
    run_with_env(args, Env::production())
}

const HELP: &str = "\
Usage: colab-dashboard status [--json] [--exit-code] [--no-color] [--no-api]
       colab-dashboard watch [--refresh SECONDS] [--no-color] [--no-api]

Prints compute units, runway, spend, machines, jobs and the items that need attention.
Reads local files plus one `colab sessions` call; never changes the configuration.

Options:
  --json            Print one JSON object (schema 1) and exit
  --exit-code       Exit with status 3 when anything needs attention (status only)
  --no-color        Print without colour
  --no-api          Do not contact Colab; show local files only
  --refresh SECS    Seconds between redraws for watch (default 5, minimum 1)
  -h, --help        Show this help

Exit status: 0 ok, 2 usage error, 3 attention needed (with --exit-code).";

#[derive(Debug, Default, Clone)]
struct Args {
    command: String,
    json: bool,
    exit_code: bool,
    no_color: bool,
    no_api: bool,
    refresh: f64,
    help: bool,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let Some(command) = args.first().cloned() else {
        return Err("missing command (status or watch)".to_string());
    };
    let mut parsed = Args {
        command,
        refresh: 5.0,
        ..Default::default()
    };
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => parsed.help = true,
            "--json" => parsed.json = true,
            "--exit-code" => parsed.exit_code = true,
            "--no-color" => parsed.no_color = true,
            "--no-api" => parsed.no_api = true,
            "--refresh" => {
                let Some(value) = args.get(i + 1) else {
                    return Err("--refresh needs a number of seconds".to_string());
                };
                let secs: f64 = value
                    .parse()
                    .map_err(|_| "--refresh needs a number of seconds".to_string())?;
                if !(secs.is_finite() && secs >= 1.0) {
                    return Err("--refresh must be at least 1 second".to_string());
                }
                parsed.refresh = secs;
                i += 1;
            }
            other => return Err(format!("unknown option `{other}`")),
        }
        i += 1;
    }
    if parsed.command == "watch" && parsed.json {
        return Err("--json is only supported for status".to_string());
    }
    if parsed.command == "watch" && parsed.exit_code {
        return Err("--exit-code is only supported for status".to_string());
    }
    Ok(parsed)
}

/// Loads `config.json` read-only: missing or unparseable files fall back to defaults without
/// creating, renaming or writing anything.
pub(crate) fn load_config_read_only(config_dir: &Path) -> AppConfig {
    let mut cfg = std::fs::read_to_string(config_dir.join("config.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<AppConfig>(&raw).ok())
        .unwrap_or_default();
    cfg.normalize();
    cfg
}

/// The active account's CLI context from `accounts.json` in the app config folder, if any.
pub(crate) fn active_account_context(config_dir: &Path) -> Option<ColabAccountContext> {
    let raw = std::fs::read_to_string(config_dir.join("accounts.json")).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let id = parsed.get("active_account_id")?.as_str()?.to_string();
    let dir = config_dir.join("accounts").join(&id);
    Some(ColabAccountContext {
        authorized_user_path: dir.join("authorized_user.json"),
        sessions_path: dir.join("sessions.json"),
        account_id: id,
    })
}

fn load_usage_samples(config_dir: &Path, account_id: Option<&str>) -> Vec<UsageSample> {
    let key = crate::usage_history::account_key(account_id);
    let path = config_dir.join("usage_history").join(format!("{key}.jsonl"));
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut samples: Vec<UsageSample> = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<UsageSample>(l).ok())
        .collect();
    samples.sort_by_key(|s| s.ts);
    samples
}

#[derive(Debug, Clone, Serialize)]
struct ColabStatus {
    enabled: bool,
    ok: bool,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct ComputeUnits {
    balance: Option<f64>,
    rate_per_hour: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct StatusMachine {
    name: Option<String>,
    endpoint: Option<String>,
    hardware: Option<String>,
    uptime_s: Option<f64>,
    idle_s: Option<f64>,
    rate_per_hour: Option<f64>,
    rate_estimated: bool,
    cost_cu: Option<f64>,
    idle_cost_cu: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct StatusReport {
    schema: u32,
    generated_at: String,
    source: &'static str,
    colab: ColabStatus,
    compute_units: ComputeUnits,
    runway: crate::insights::Runway,
    spend: crate::insights::SpendSummary,
    machines: Vec<StatusMachine>,
    jobs: Vec<crate::jobs::JobInfo>,
    runs: crate::history::RunCounts,
    machine_hours_7d: BTreeMap<String, f64>,
    attention: Vec<crate::insights::AttentionItem>,
    thresholds: Thresholds,
    /// User-configured external endpoints (CDX-5); never contains API keys.
    external: Vec<StatusExternal>,
}

#[derive(Debug, Clone, Serialize)]
struct StatusExternal {
    id: String,
    name: String,
    kind: &'static str,
    base_url: String,
    model_id: Option<String>,
    enabled: bool,
}

fn build_report(env: &Env, args: &Args) -> StatusReport {
    let cfg = load_config_read_only(&env.config_dir);
    let thresholds = Thresholds {
        idle_minutes: cfg.idle_alert_minutes,
        stall_minutes: cfg.stall_alert_minutes,
        runway_hours: cfg.runway_alert_hours,
    };
    let ctx = active_account_context(&env.config_dir);
    let account_id = ctx.as_ref().map(|c| c.account_id.clone());

    let listed = if args.no_api {
        None
    } else {
        env.list_sessions.as_ref()
    };
    let (sessions, colab) = match listed {
        None => (
            Vec::new(),
            ColabStatus {
                enabled: false,
                ok: false,
                error: None,
            },
        ),
        Some(list_sessions) => match list_sessions() {
            Ok(list) => (
                list,
                ColabStatus {
                    enabled: true,
                    ok: true,
                    error: None,
                },
            ),
            Err(err) => (
                Vec::new(),
                ColabStatus {
                    enabled: true,
                    ok: false,
                    error: Some(err),
                },
            ),
        },
    };

    let history_dirs = vec![history::history_dir_for(ctx.as_ref())];
    let timelines = history::load_timelines(&history_dirs);
    let samples = load_usage_samples(&env.config_dir, account_id.as_deref());
    let latest = samples.last();
    let balance = latest.and_then(|s| s.balance_cu);
    let current_rate = latest.and_then(|s| s.rate_per_hour);

    let machines_input: Vec<MachineInput> = sessions
        .iter()
        .map(|s| MachineInput {
            id: s
                .endpoint
                .clone()
                .or_else(|| s.name.clone())
                .unwrap_or_else(|| "unknown".to_string()),
            endpoint: s.endpoint.clone(),
            name: s.name.clone(),
            hardware: s.hardware.clone(),
            first_seen_at: env.now,
            can_stop: s.name.is_some(),
            unmanaged: s.name.is_none(),
            idle_s: None,
        })
        .collect();
    let presences: Vec<SessionPresence> = sessions
        .iter()
        .filter_map(|s| {
            s.name.clone().map(|name| SessionPresence {
                name,
                active: true,
            })
        })
        .collect();
    let job_list = jobs::build_jobs(
        &[],
        &cfg.job_log_dirs,
        &presences,
        env.now,
        thresholds.stall_minutes as f64,
    );
    let insights = insights::compute_insights(
        InsightsInput {
            machines: machines_input,
            timelines,
            samples,
            balance,
            current_rate,
            jobs: job_list,
            thresholds,
            account_label: None,
        },
        env.now,
    );

    let mut machines = Vec::new();
    for session in &sessions {
        let id = session
            .endpoint
            .clone()
            .or_else(|| session.name.clone())
            .unwrap_or_else(|| "unknown".to_string());
        let insight = insights.machines.get(&id);
        machines.push(StatusMachine {
            name: session.name.clone(),
            endpoint: session.endpoint.clone(),
            hardware: session.hardware.clone(),
            uptime_s: insight.and_then(|i| i.uptime_s),
            idle_s: insight.and_then(|i| i.idle_s),
            rate_per_hour: insight.and_then(|i| i.rate_per_hour),
            rate_estimated: insight.is_some_and(|i| i.rate_estimated),
            cost_cu: insight.and_then(|i| i.cost_cu),
            idle_cost_cu: insight.and_then(|i| i.idle_cost_cu),
        });
    }

    StatusReport {
        schema: insights::INSIGHTS_SCHEMA,
        generated_at: env.now.to_rfc3339(),
        source: "direct",
        colab,
        compute_units: ComputeUnits {
            balance,
            rate_per_hour: current_rate,
        },
        runway: insights.runway,
        spend: insights.spend,
        machines,
        jobs: insights.jobs,
        runs: insights.runs,
        machine_hours_7d: insights.machine_hours_7d,
        attention: insights.attention,
        thresholds: insights.thresholds,
        external: cfg
            .external_endpoints
            .iter()
            .map(|e| StatusExternal {
                id: e.id.clone(),
                name: e.name.clone(),
                kind: e.kind.as_str(),
                base_url: e.base_url.clone(),
                model_id: e.model_id.clone(),
                enabled: e.enabled,
            })
            .collect(),
    }
}

fn money(value: Option<f64>, digits: usize) -> String {
    match value {
        Some(v) => format!("{v:.digits$}"),
        None => "—".to_string(),
    }
}

fn format_human(report: &StatusReport, color: bool) -> String {
    let bold = if color { "\x1b[1m" } else { "" };
    let reset = if color { "\x1b[0m" } else { "" };
    let red = if color { "\x1b[31m" } else { "" };
    let yellow = if color { "\x1b[33m" } else { "" };
    let mut out = String::new();
    let _ = writeln!(out, "Compute units  {}", money(report.compute_units.balance, 2));
    let _ = writeln!(out, "Usage          {}/h", money(report.compute_units.rate_per_hour, 2));
    let runway = match report.runway.hours {
        Some(hours) => format!("{:.1} h", hours),
        None => "—".to_string(),
    };
    let _ = writeln!(out, "Runway         {runway}");
    let _ = writeln!(
        out,
        "Spent          {} today · {} in 7 days · {} in 30 days",
        money(report.spend.today, 2),
        money(report.spend.week, 2),
        money(report.spend.month, 2)
    );
    let _ = writeln!(out);

    let _ = writeln!(
        out,
        "{bold}{:<20} {:<9} {:<12} {:<9} {:<9} {:<18}{reset}",
        "MACHINE", "STATUS", "HARDWARE", "UPTIME", "IDLE", "RATE"
    );
    if report.machines.is_empty() {
        let _ = writeln!(out, "(no machines assigned)");
    }
    for machine in &report.machines {
        let name = machine
            .name
            .clone()
            .or_else(|| machine.endpoint.clone())
            .unwrap_or_else(|| "?".to_string());
        let status = if machine.name.is_none() { "unmanaged" } else { "assigned" };
        let rate = match machine.rate_per_hour {
            Some(rate) if machine.rate_estimated => format!("≈{rate:.2}/h estimated"),
            Some(rate) => format!("{rate:.2}/h"),
            None => "—".to_string(),
        };
        let _ = writeln!(
            out,
            "{:<20} {:<9} {:<12} {:<9} {:<9} {:<18}",
            short(&name, 20),
            status,
            short(machine.hardware.as_deref().unwrap_or("—"), 12),
            machine
                .uptime_s
                .map(insights::human_duration)
                .unwrap_or_else(|| "—".to_string()),
            machine
                .idle_s
                .map(insights::human_duration)
                .unwrap_or_else(|| "—".to_string()),
            rate
        );
    }

    let _ = writeln!(out);
    let _ = writeln!(out, "{bold}JOBS{reset}");
    if report.jobs.is_empty() {
        let _ = writeln!(out, "(no job logs found)");
    }
    for job in &report.jobs {
        let progress = job
            .progress
            .map(|p| format!("{:.0}%", p * 100.0))
            .unwrap_or_else(|| "—".to_string());
        let eta = job
            .eta_s
            .map(|s| format!("ETA {}", insights::human_duration(s)))
            .unwrap_or_default();
        let state = serde_json::to_value(job.state)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        let metrics: Vec<String> = job
            .metrics
            .iter()
            .map(|m| format!("{} {}", m.name, m.value))
            .collect();
        let _ = writeln!(
            out,
            "{:<24} {:<8} {:<8} {} {} {}",
            short(&job.name, 24),
            state,
            progress,
            eta,
            metrics.join(" "),
            job.session
                .as_ref()
                .map(|s| format!("· on {s}"))
                .unwrap_or_default()
        );
        if let Some(error) = &job.last_error {
            if job.state == jobs::JobState::Failed {
                let _ = writeln!(out, "    error: {}", short(error, 120));
            }
        }
    }
    let _ = writeln!(
        out,
        "\nRuns: {} ok, {} failed in 24 h; {} ok, {} failed in 7 days",
        report.runs.day.ok, report.runs.day.failed, report.runs.week.ok, report.runs.week.failed
    );
    let hours: Vec<String> = report
        .machine_hours_7d
        .iter()
        .map(|(hw, h)| format!("{hw} {h:.1}"))
        .collect();
    if !hours.is_empty() {
        let _ = writeln!(out, "Machine hours (7 days): {}", hours.join(", "));
    }
    let _ = writeln!(out);
    if report.attention.is_empty() {
        let _ = writeln!(out, "Nothing needs attention.");
    } else {
        let _ = writeln!(out, "{bold}ATTENTION{reset}");
        for item in &report.attention {
            let (color_code, label) = match item.severity {
                insights::Severity::Critical => (red, "CRITICAL"),
                insights::Severity::Warning => (yellow, "WARNING"),
            };
            let _ = writeln!(
                out,
                "{color_code}[{label}]{reset} {} — {}",
                item.subject, item.message
            );
            if let Some(command) = &item.command {
                let _ = writeln!(out, "    run: {command}");
            }
        }
    }
    let _ = writeln!(out, "\nGenerated {}", report.generated_at);
    out
}

fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}…")
}

pub(crate) fn run_with_env(args: Vec<String>, env: Env) -> i32 {
    let parsed = match parse_args(&args) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("error: {err}\n\n{HELP}");
            return EXIT_USAGE;
        }
    };
    if parsed.help {
        println!("{HELP}");
        return EXIT_OK;
    }
    let color = !parsed.no_color && !env.no_color && env.stdout_is_tty;

    if parsed.command == "watch" {
        if !env.stdout_is_tty {
            eprintln!("error: watch needs a terminal");
            return EXIT_USAGE;
        }
        loop {
            let report = build_report(&env, &parsed);
            print!("\x1b[2J\x1b[H{}", format_human(&report, color));
            let _ = std::io::stdout().flush();
            (env.sleep)(parsed.refresh);
        }
    }

    let report = build_report(&env, &parsed);
    let needs_attention = !report.attention.is_empty();
    if parsed.json {
        match serde_json::to_string_pretty(&report) {
            Ok(json) => println!("{json}"),
            Err(err) => {
                eprintln!("error: could not serialize the report: {err}");
                return EXIT_USAGE;
            }
        }
    } else {
        print!("{}", format_human(&report, color));
    }
    if parsed.exit_code && needs_attention {
        EXIT_ATTENTION
    } else {
        EXIT_OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn env_with(dir: PathBuf, sessions: Result<Vec<StatusSession>, String>) -> Env {
        Env {
            config_dir: dir,
            now: Utc.timestamp_opt(1_700_000_000, 0).unwrap(),
            list_sessions: Some(Arc::new(move || sessions.clone())),
            stdout_is_tty: false,
            no_color: true,
            sleep: Arc::new(|_| {}),
        }
    }

    #[test]
    fn dispatches_only_status_and_watch() {
        assert!(dispatch_args(&["status".to_string()]).is_some());
        assert!(dispatch_args(&["watch".to_string()]).is_some());
        assert!(dispatch_args(&["--mcp".to_string()]).is_none());
        assert!(dispatch_args(&["blender".to_string()]).is_none());
    }

    #[test]
    fn parse_args_rejects_bad_options() {
        assert!(parse_args(&["status".to_string(), "--bogus".to_string()]).is_err());
        assert!(parse_args(&["watch".to_string(), "--json".to_string()]).is_err());
        assert!(parse_args(&["watch".to_string(), "--refresh".to_string(), "0".to_string()]).is_err());
        assert!(parse_args(&["status".to_string(), "--refresh".to_string(), "5".to_string()]).is_ok());
    }

    #[test]
    fn read_only_config_loading_never_creates_a_file() {
        let dir = std::env::temp_dir().join(format!("cd-status-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = load_config_read_only(&dir);
        assert_eq!(cfg.idle_alert_minutes, 30);
        assert!(!dir.join("config.json").exists());
        std::fs::write(dir.join("config.json"), "{ not json").unwrap();
        let cfg = load_config_read_only(&dir);
        assert_eq!(cfg.stall_alert_minutes, 15);
        assert!(dir.join("config.json").exists(), "a broken config is left untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn report_json_has_the_documented_schema_fields() {
        let dir = std::env::temp_dir().join(format!("cd-status-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = env_with(
            dir.clone(),
            Ok(vec![StatusSession {
                name: None,
                endpoint: Some("ep-orphan".to_string()),
                hardware: Some("T4".to_string()),
            }]),
        );
        let args = parse_args(&["status".to_string()]).unwrap();
        let report = build_report(&env, &args);
        let value = serde_json::to_value(&report).unwrap();
        assert_eq!(value["schema"], 1);
        assert_eq!(value["source"], "direct");
        assert_eq!(value["colab"]["ok"], serde_json::json!(true));
        assert!(value["compute_units"].is_object());
        assert!(value["runway"].is_object());
        assert!(value["spend"].is_object());
        assert_eq!(value["machines"].as_array().unwrap().len(), 1);
        assert!(value["attention"].as_array().unwrap().iter().any(|a| a["kind"] == "orphan"));
        assert!(value["thresholds"]["idle_minutes"].is_number());

        let human = format_human(&report, false);
        assert!(human.contains("ep-orphan"));
        assert!(human.contains("ATTENTION"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exit_code_reflects_attention_and_no_api_skips_colab() {
        let dir = std::env::temp_dir().join(format!("cd-status-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let env = env_with(dir.clone(), Ok(Vec::new()));
        assert_eq!(
            run_with_env(
                vec!["status".to_string(), "--json".to_string(), "--no-api".to_string()],
                env.clone()
            ),
            EXIT_OK
        );

        let env_attention = env_with(
            dir.clone(),
            Ok(vec![StatusSession {
                name: None,
                endpoint: Some("ep-orphan".to_string()),
                hardware: None,
            }]),
        );
        assert_eq!(
            run_with_env(
                vec!["status".to_string(), "--json".to_string(), "--exit-code".to_string()],
                env_attention
            ),
            EXIT_ATTENTION
        );

        let failing = env_with(dir.clone(), Err("auth required".to_string()));
        let args = parse_args(&["status".to_string()]).unwrap();
        let report = build_report(&failing, &args);
        assert!(!report.colab.ok);
        assert_eq!(report.colab.error.as_deref(), Some("auth required"));
        assert!(report.machines.is_empty());

        let usage = run_with_env(vec!["status".to_string(), "--bogus".to_string()], env);
        assert_eq!(usage, EXIT_USAGE);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn usage_samples_are_read_from_the_account_history_file() {
        let dir = std::env::temp_dir().join(format!("cd-status-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("usage_history")).unwrap();
        let line = r#"{"ts":"2026-01-01T10:00:00Z","balance_cu":100.0,"rate_per_hour":2.0,"active_assignments":1}"#;
        std::fs::write(dir.join("usage_history").join("default.jsonl"), line).unwrap();
        let samples = load_usage_samples(&dir, None);
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].balance_cu, Some(100.0));
        assert!(samples[0].rate_per_hour.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
