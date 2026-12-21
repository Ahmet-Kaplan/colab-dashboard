//! Reads the `colab` CLI's session history (MON-3).
//!
//! The CLI records one JSONL file per session under its history folder (`session_created`,
//! `execution` with notebook outputs, `session_terminated`). This module derives per-machine
//! timelines, run success counts, machine hours per accelerator and a summarised activity feed.
//! It never reads secrets: history files only hold code, outputs and timestamps.

use crate::accounts::ColabAccountContext;
use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

pub const MAX_CODE_CHARS: usize = 2_000;
pub const MAX_OUTPUT_CHARS: usize = 4_000;

type TimelineCacheEntry = (u64, u64, HashMap<String, Timeline>);
type TimelineCache = Mutex<HashMap<PathBuf, TimelineCacheEntry>>;

static TIMELINE_CACHE: LazyLock<TimelineCache> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The `history` folder next to the account's CLI state file, or the CLI default for the
/// legacy single-account mode (`~/.config/colab-cli/history`).
pub fn history_dir_for(auth: Option<&ColabAccountContext>) -> PathBuf {
    match auth {
        Some(ctx) => ctx
            .sessions_path
            .parent()
            .map(|p| p.join("history"))
            .unwrap_or_else(|| PathBuf::from("history")),
        None => dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("colab-cli")
            .join("history"),
    }
}

fn is_session_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub endpoint: String,
    pub name: String,
    pub accelerator: Option<String>,
    /// Unix seconds.
    pub created: f64,
    pub ended: Option<f64>,
    pub last_activity: f64,
    /// `(time, failed)` for each code execution the CLI recorded.
    pub executions: Vec<(f64, bool)>,
    pub last_error: Option<String>,
}

/// Parses an ISO-8601 timestamp (with offset or naive UTC) into Unix seconds.
fn epoch(timestamp: &serde_json::Value) -> Option<f64> {
    let text = timestamp.as_str()?;
    if let Ok(dt) = DateTime::parse_from_rfc3339(text) {
        return Some(dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 / 1e9);
    }
    let trimmed = text.trim_end_matches('Z');
    for format in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, format) {
            return Some(naive.and_utc().timestamp() as f64);
        }
    }
    None
}

fn strip_ansi(text: &str) -> String {
    crate::jobs::strip_ansi(text)
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit).collect();
    let more = text.chars().count() - limit;
    format!("{kept}… [{more} more chars]")
}

/// `sys.exit()`, `sys.exit(None)` and `sys.exit(0)` end a run successfully, as the CLI treats them.
fn clean_exit(evalue: &str) -> bool {
    matches!(evalue.trim(), "" | "None" | "0")
}

fn error_text(outputs: &serde_json::Value) -> Option<String> {
    let items = outputs.as_array()?;
    for out in items {
        if out.get("output_type").and_then(|v| v.as_str()) != Some("error") {
            continue;
        }
        let ename = strip_ansi(out.get("ename").and_then(|v| v.as_str()).unwrap_or("Error"));
        let evalue = strip_ansi(out.get("evalue").and_then(|v| v.as_str()).unwrap_or(""));
        if ename == "SystemExit" && clean_exit(&evalue) {
            continue;
        }
        return Some(format!("{ename}: {evalue}"));
    }
    None
}

/// Per-endpoint timelines from one history file. A session name can be reused, so entries are
/// keyed by endpoint.
pub fn timelines_in_file(content: &str, name: &str) -> HashMap<String, Timeline> {
    let mut found: HashMap<String, Timeline> = HashMap::new();
    let mut current: Option<String> = None;
    for line in content.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(t) = epoch(event.get("timestamp").unwrap_or(&serde_json::Value::Null)) else {
            continue;
        };
        let Some(kind) = event.get("event_type").and_then(|v| v.as_str()) else {
            continue;
        };
        match kind {
            "session_created" => {
                let Some(endpoint) = event.get("endpoint").and_then(|v| v.as_str()) else {
                    continue;
                };
                let timeline = Timeline {
                    endpoint: endpoint.to_string(),
                    name: name.to_string(),
                    accelerator: event
                        .get("accelerator")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    created: t,
                    ended: None,
                    last_activity: t,
                    executions: Vec::new(),
                    last_error: None,
                };
                found.insert(endpoint.to_string(), timeline);
                current = Some(endpoint.to_string());
            }
            "execution" => {
                let Some(endpoint) = current.as_ref() else {
                    continue;
                };
                let Some(timeline) = found.get_mut(endpoint) else {
                    continue;
                };
                let error = error_text(event.get("outputs").unwrap_or(&serde_json::Value::Null));
                timeline.executions.push((t, error.is_some()));
                timeline.last_activity = timeline.last_activity.max(t);
                if let Some(err) = error {
                    timeline.last_error = Some(err);
                }
            }
            "session_terminated" => {
                let Some(endpoint) = current.as_ref() else {
                    continue;
                };
                if let Some(timeline) = found.get_mut(endpoint) {
                    timeline.ended = Some(t);
                    timeline.last_activity = timeline.last_activity.max(t);
                }
            }
            _ => {}
        }
    }
    found
}

/// Session names with a history file across the given folders, most recently written first.
pub fn history_names(dirs: &[PathBuf]) -> Vec<String> {
    let mut names: HashMap<String, std::time::SystemTime> = HashMap::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(file_name) = file_name.to_str() else {
                continue;
            };
            let Some(stem) = file_name.strip_suffix(".jsonl") else {
                continue;
            };
            if !is_session_name(stem) {
                continue;
            }
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            let slot = names.entry(stem.to_string()).or_insert(mtime);
            if mtime > *slot {
                *slot = mtime;
            }
        }
    }
    let mut result: Vec<(String, std::time::SystemTime)> = names.into_iter().collect();
    result.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    result.into_iter().map(|(name, _)| name).collect()
}

/// Endpoint -> timeline across the history folders. Unchanged files (same mtime and size) reuse
/// the cached parse, because history files only grow.
pub fn load_timelines(dirs: &[PathBuf]) -> BTreeMap<String, Timeline> {
    let mut result = BTreeMap::new();
    let mut cache = TIMELINE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(name) = file_name.strip_suffix(".jsonl") else {
                continue;
            };
            if !is_session_name(name) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let size = meta.len();
            let parsed = match cache.get(&path) {
                Some((cached_mtime, cached_size, found))
                    if *cached_mtime == mtime && *cached_size == size =>
                {
                    found.clone()
                }
                _ => {
                    let content = std::fs::read_to_string(&path).unwrap_or_default();
                    let found = timelines_in_file(&content, name);
                    cache.insert(path.clone(), (mtime, size, found.clone()));
                    found
                }
            };
            for (endpoint, timeline) in parsed {
                result.entry(endpoint).or_insert(timeline);
            }
        }
    }
    result
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunBucket {
    pub ok: u32,
    pub failed: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCounts {
    #[serde(rename = "24h")]
    pub day: RunBucket,
    #[serde(rename = "7d")]
    pub week: RunBucket,
}

/// Finished and failed code executions over the last 24 hours and 7 days.
pub fn run_counts(timelines: &BTreeMap<String, Timeline>, now: f64) -> RunCounts {
    let mut counts = RunCounts::default();
    for timeline in timelines.values() {
        for (t, failed) in &timeline.executions {
            if now - t <= 86_400.0 {
                if *failed {
                    counts.day.failed += 1;
                } else {
                    counts.day.ok += 1;
                }
            }
            if now - t <= 7.0 * 86_400.0 {
                if *failed {
                    counts.week.failed += 1;
                } else {
                    counts.week.ok += 1;
                }
            }
        }
    }
    counts
}

fn accelerator_label(accelerator: Option<&str>) -> String {
    match accelerator {
        None | Some("") | Some("NONE") => "CPU".to_string(),
        Some(other) => other.to_string(),
    }
}

/// Machine hours per accelerator over the last `days` days. A session with no end in history
/// counts until now while its machine is still live, otherwise until its last activity.
pub fn machine_hours(
    timelines: &BTreeMap<String, Timeline>,
    now: f64,
    days: f64,
    live_endpoints: Option<&HashSet<String>>,
) -> BTreeMap<String, f64> {
    let start = now - days * 86_400.0;
    let mut hours: BTreeMap<String, f64> = BTreeMap::new();
    for (endpoint, timeline) in timelines {
        let end = match timeline.ended {
            Some(end) => end,
            None => {
                let alive = live_endpoints.is_none_or(|live| live.contains(endpoint));
                if alive {
                    now
                } else {
                    timeline.last_activity
                }
            }
        };
        let overlap = end.min(now) - timeline.created.max(start);
        if overlap > 0.0 {
            let label = accelerator_label(timeline.accelerator.as_deref());
            *hours.entry(label).or_insert(0.0) += overlap / 3600.0;
        }
    }
    hours
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEvent {
    pub timestamp: Option<String>,
    #[serde(rename = "type")]
    pub event_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<BTreeMap<String, String>>,
}

/// Small, display-ready form of one history event (images are counted, not sent).
pub fn summarize_event(event: &serde_json::Value) -> HistoryEvent {
    let event_type = event.get("event_type").and_then(|v| v.as_str()).map(str::to_string);
    let timestamp = event.get("timestamp").and_then(|v| v.as_str()).map(str::to_string);
    let code = event.get("code").and_then(|v| v.as_str()).map(|c| truncate(&strip_ansi(c), MAX_CODE_CHARS));

    let mut output = None;
    let mut images = None;
    let mut error = None;
    if let Some(outputs) = event.get("outputs").and_then(|v| v.as_array()) {
        let mut text = String::new();
        let mut image_count = 0u32;
        for out in outputs {
            let Some(kind) = out.get("output_type").and_then(|v| v.as_str()) else {
                continue;
            };
            match kind {
                "stream" => {
                    if let Some(t) = out.get("text").and_then(|v| v.as_str()) {
                        text.push_str(t);
                    }
                }
                "execute_result" | "display_data" => {
                    if let Some(data) = out.get("data").and_then(|v| v.as_object()) {
                        if data.keys().any(|k| k.starts_with("image/")) {
                            image_count += 1;
                        } else if let Some(t) = data.get("text/plain").and_then(|v| v.as_str()) {
                            text.push_str(t);
                            text.push('\n');
                        }
                    }
                }
                "error" => {
                    let ename = out.get("ename").and_then(|v| v.as_str()).unwrap_or("Error");
                    let evalue = out.get("evalue").and_then(|v| v.as_str()).unwrap_or("");
                    error = Some(strip_ansi(&format!("{ename}: {evalue}")));
                }
                _ => {}
            }
        }
        output = Some(truncate(&strip_ansi(&text), MAX_OUTPUT_CHARS));
        images = Some(image_count);
    }

    let mut details = BTreeMap::new();
    if let Some(obj) = event.as_object() {
        for (key, value) in obj {
            if matches!(key.as_str(), "timestamp" | "event_type" | "code" | "outputs") {
                continue;
            }
            let text = match value {
                serde_json::Value::String(s) => Some(s.clone()),
                serde_json::Value::Bool(b) => Some(b.to_string()),
                serde_json::Value::Number(n) => Some(n.to_string()),
                _ => None,
            };
            if let Some(mut text) = text {
                if event_type.as_deref() == Some("input_reply") && key == "value" {
                    text = "(hidden)".to_string(); // may be a password typed at a getpass() prompt
                }
                details.insert(key.clone(), text);
            }
        }
    }

    HistoryEvent {
        timestamp,
        event_type,
        code,
        output,
        images,
        error,
        details: if details.is_empty() { None } else { Some(details) },
    }
}

fn valid_session(name: &str) -> bool {
    is_session_name(name)
}

/// Latest `limit` events of one session's history, oldest first, summarised.
pub fn read_history(dirs: &[PathBuf], session: &str, limit: usize) -> Vec<HistoryEvent> {
    if !valid_session(session) {
        return Vec::new();
    }
    let mut events: Vec<serde_json::Value> = Vec::new();
    for dir in dirs {
        let path = dir.join(format!("{session}.jsonl"));
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in content.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
                if value.is_object() {
                    events.push(value);
                }
            }
        }
    }
    if events.len() > limit {
        events = events.split_off(events.len() - limit);
    }
    events.iter().map(summarize_event).collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivityEntry {
    pub session: String,
    #[serde(flatten)]
    pub event: HistoryEvent,
}

/// Latest events across every session's history, newest first.
pub fn recent_activity(dirs: &[PathBuf], limit: usize) -> Vec<ActivityEntry> {
    let limit = limit.clamp(1, 200);
    let mut out: Vec<ActivityEntry> = Vec::new();
    for name in history_names(dirs) {
        for event in read_history(dirs, &name, limit) {
            out.push(ActivityEntry { session: name.clone(), event });
        }
    }
    out.sort_by(|a, b| b.event.timestamp.cmp(&a.event.timestamp));
    out.truncate(limit);
    out
}

/// Convenience: timestamps as `DateTime<Utc>` for callers that already work in chrono.
pub fn now_unix(now: DateTime<Utc>) -> f64 {
    now.timestamp() as f64 + now.timestamp_subsec_nanos() as f64 / 1e9
}

/// The history folders to read for the active account.
pub async fn history_dirs_for_state(state: &std::sync::Arc<crate::state::AppState>) -> Vec<PathBuf> {
    let auth = state.active_account_context().await;
    vec![history_dir_for(auth.as_ref())]
}

/// Latest `limit` events of one session's history for the active account.
pub async fn session_history_for_state(
    state: &std::sync::Arc<crate::state::AppState>,
    session: &str,
    limit: Option<usize>,
) -> Vec<HistoryEvent> {
    let dirs = history_dirs_for_state(state).await;
    read_history(&dirs, session, limit.unwrap_or(50).clamp(1, 500))
}

/// Latest events across every session's history for the active account.
pub async fn recent_activity_for_state(
    state: &std::sync::Arc<crate::state::AppState>,
    limit: Option<usize>,
) -> Vec<ActivityEntry> {
    let dirs = history_dirs_for_state(state).await;
    recent_activity(&dirs, limit.unwrap_or(20).clamp(1, 200))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_jsonl() -> String {
        let lines = [
            json!({"timestamp": "2026-01-01T10:00:00Z", "event_type": "session_created", "endpoint": "ep-1", "accelerator": "T4"}),
            json!({"timestamp": "2026-01-01T10:05:00Z", "event_type": "execution", "code": "print('hi')",
                   "outputs": [{"output_type": "stream", "text": "hi\n"}]}),
            json!({"timestamp": "2026-01-01T10:10:00Z", "event_type": "execution", "code": "1/0",
                   "outputs": [{"output_type": "error", "ename": "ZeroDivisionError", "evalue": "division by zero"}]}),
            json!({"timestamp": "2026-01-01T10:15:00Z", "event_type": "execution", "code": "sys.exit(0)",
                   "outputs": [{"output_type": "error", "ename": "SystemExit", "evalue": "0"}]}),
            json!({"timestamp": "2026-01-01T10:20:00Z", "event_type": "session_terminated"}),
        ];
        lines.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn timelines_track_executions_errors_and_termination() {
        let timelines = timelines_in_file(&sample_jsonl(), "train");
        assert_eq!(timelines.len(), 1);
        let tl = timelines.get("ep-1").unwrap();
        assert_eq!(tl.name, "train");
        assert_eq!(tl.accelerator.as_deref(), Some("T4"));
        // The clean SystemExit(0) counts as success.
        assert_eq!(tl.executions.iter().filter(|(_, failed)| *failed).count(), 1);
        assert_eq!(tl.executions.len(), 3);
        assert_eq!(tl.last_error.as_deref(), Some("ZeroDivisionError: division by zero"));
        assert!(tl.ended.is_some());
    }

    #[test]
    fn broken_lines_and_unknown_events_are_skipped() {
        let content = "not json\n{\"event_type\":\"other\"}\n\n{\"timestamp\":\"2026-01-01T10:00:00Z\",\"event_type\":\"session_created\",\"endpoint\":\"ep-2\"}";
        let timelines = timelines_in_file(content, "s");
        assert_eq!(timelines.len(), 1);
        assert_eq!(timelines.get("ep-2").unwrap().accelerator, None);
    }

    #[test]
    fn run_counts_and_machine_hours() {
        let now = epoch(&json!("2026-01-02T10:00:00Z")).unwrap();
        let timelines: BTreeMap<String, Timeline> = timelines_in_file(&sample_jsonl(), "train").into_iter().collect();
        let counts = run_counts(&timelines, now);
        assert_eq!(counts.day.ok, 2);
        assert_eq!(counts.day.failed, 1);
        assert_eq!(counts.week.ok, 2);
        assert_eq!(counts.week.failed, 1);

        // 20 minutes on a T4.
        let hours = machine_hours(&timelines, now, 7.0, None);
        let t4 = hours.get("T4").copied().unwrap_or(0.0);
        assert!((t4 - 20.0 / 60.0).abs() < 1e-6, "got {t4}");
        let live: HashSet<String> = HashSet::new();
        let hours_live = machine_hours(&timelines, now, 7.0, Some(&live));
        assert!((hours_live.get("T4").copied().unwrap_or(0.0) - 20.0 / 60.0).abs() < 1e-6);
    }

    #[test]
    fn missing_end_counts_until_now_only_while_live() {
        let content = json!({"timestamp": "2026-01-01T10:00:00Z", "event_type": "session_created", "endpoint": "ep-x"}).to_string();
        let timelines: BTreeMap<String, Timeline> = timelines_in_file(&content, "s").into_iter().collect();
        let now = epoch(&json!("2026-01-01T12:00:00Z")).unwrap();
        let live: HashSet<String> = HashSet::from(["ep-x".to_string()]);
        let hours = machine_hours(&timelines, now, 7.0, Some(&live));
        assert!((hours.get("CPU").copied().unwrap_or(0.0) - 2.0).abs() < 1e-6);
        let gone: HashSet<String> = HashSet::new();
        let stopped = machine_hours(&timelines, now, 7.0, Some(&gone));
        assert_eq!(stopped.get("CPU").copied().unwrap_or(0.0), 0.0);
    }

    #[test]
    fn summarize_event_truncates_and_counts_images_and_hides_input_reply() {
        let long = "x".repeat(MAX_OUTPUT_CHARS + 25);
        let event = json!({
            "timestamp": "2026-01-01T10:00:00Z",
            "event_type": "execution",
            "code": "print(1)",
            "outputs": [
                {"output_type": "stream", "text": long},
                {"output_type": "display_data", "data": {"image/png": "xxx"}}
            ]
        });
        let summary = summarize_event(&event);
        assert!(summary.output.unwrap().contains("more chars"));
        assert_eq!(summary.images, Some(1));

        let reply = json!({"event_type": "input_reply", "value": "hunter2"});
        let hidden = summarize_event(&reply);
        assert_eq!(hidden.details.unwrap().get("value").map(String::as_str), Some("(hidden)"));
    }

    #[test]
    fn history_files_are_read_from_disk_and_cached() {
        let dir = std::env::temp_dir().join(format!("cd-history-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("train.jsonl"), sample_jsonl()).unwrap();
        let dirs = vec![dir.clone()];
        assert_eq!(history_names(&dirs), vec!["train".to_string()]);
        let timelines = load_timelines(&dirs);
        assert!(timelines.contains_key("ep-1"));
        let again = load_timelines(&dirs);
        assert_eq!(timelines, again);
        let events = read_history(&dirs, "train", 50);
        assert_eq!(events.len(), 5);
        assert!(events.iter().any(|e| e.error.is_some()));
        let activity = recent_activity(&dirs, 10);
        assert_eq!(activity.len(), 5);
        assert_eq!(activity[0].session, "train");
        assert!(read_history(&dirs, "../escape", 10).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
