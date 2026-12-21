//! Job log tracking for `colab run` style jobs (MON-1).
//!
//! Reads the tail of `.log`, `.out` and `.err` files found in the configured job log folders,
//! and derives progress, ETA, speed, the latest training metrics, the last error, and a job
//! state from them. Every parser is a pure function so the behaviour can be unit-tested without
//! files; the readers only touch files inside the configured folders (symlinks that lead out are
//! refused).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub const LOG_SUFFIXES: [&str; 3] = [".log", ".out", ".err"];
/// A log written to this recently belongs to a running job, even without a machine to match it to.
pub const ACTIVE_LOG_SECONDS: f64 = 120.0;
pub const MAX_METRICS: usize = 8;
pub const MAX_SERIES: usize = 8;
const MAX_LINE_CHARS: usize = 2_000;
/// Per-file read budget for the metrics endpoint.
pub const METRICS_READ_BYTES: u64 = 4 * 1024 * 1024;

static ANSI: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-~]").unwrap()
});
static TQDM: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(\d+)/(\d+)\s*\[(\d+(?::\d+){0,2})<(\d+(?::\d+){0,2}|\?)[^\]]*\]").unwrap()
});
static STEP: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)\bstep\s*[:=]?\s*(\d+)\s*/\s*(\d+)").unwrap()
});
static EPOCH: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)\bepoch\s*[:=]?\s*(\d+)\s*/\s*(\d+)").unwrap()
});
static SPEED: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(\d+(?:\.\d+)?)\s*(it/s|s/it)").unwrap());
static KEY_VALUE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r#"['"]?([A-Za-z][A-Za-z0-9_.]*)['"]?\s*[=:]\s*(-?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?)"#,
    )
    .unwrap()
});
static KNOWN_SPACED: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)(loss|train_loss|val_loss|eval_loss|test_loss|acc|accuracy|val_acc|val_accuracy|f1|auc|bleu|perplexity|ppl|reward|lr|learning_rate)\s+(-?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?)",
    )
    .unwrap()
});
/// A line that reports a failure: a Python exception or traceback, running out of memory, or a
/// line that starts with "error", "fatal", or "failed". Metric names such as "val_error" are
/// not failures.
static ERROR: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"Traceback \(most recent call last\)|\b[A-Z][A-Za-z_]*\w*(?:Error|Exception)\b|(?i:out of memory)|(?i:^\s*(?:error|fatal|failed)\b)",
    )
    .unwrap()
});
/// A line that ends a job: a Python exception such as "ValueError: ..." (Python prints it last),
/// a traceback header, running out of memory, the OS killing it, or the colab CLI giving up.
static FATAL: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"(?:^|\s)[A-Z][\w.]*(?:Error|Exception|Interrupt)(?::|$)|Traceback \(most recent call last\)|(?i:out of memory)|Segmentation fault|^Killed$|(?i:^\[colab\] .*\b(?:not found|failed|error)\b)",
    )
    .unwrap()
});
static COLAB_NOTE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^\[colab\] ").unwrap());

const NOT_METRICS: &[&str] = &[
    "step", "epoch", "eta", "elapsed", "it", "shard", "rows", "total", "batch", "iter", "line",
    "pid", "port", "seed",
];

/// Removes terminal escape codes (colours, cursor moves, links) from log text.
pub fn strip_ansi(text: &str) -> String {
    ANSI.replace_all(text, "").into_owned()
}

/// Expands a leading `~/` against the user's home directory.
pub fn expand_home(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from("~"));
    }
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from("~")).join(rest);
    }
    PathBuf::from(trimmed)
}

fn decode_tail(data: &[u8], cut_first_line: bool) -> Vec<String> {
    let text = strip_ansi(&String::from_utf8_lossy(data));
    let mut lines: Vec<&str> = text.split('\n').collect();
    if cut_first_line && lines.len() > 1 {
        lines.remove(0); // the first line is probably cut in half
    }
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
        .into_iter()
        .map(|line| {
            let without_cr = line.trim_end_matches('\r');
            without_cr.rsplit('\r').next().unwrap_or("").to_string()
        })
        .collect()
}

/// Last `max_lines` lines of a text file, reading at most `max_bytes` from its end.
/// Carriage returns (tqdm progress bars) collapse to their final state; ANSI codes are removed.
pub fn tail_lines(path: &Path, max_lines: usize, max_bytes: u64) -> Vec<String> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(size) = file.seek(SeekFrom::End(0)) else {
        return Vec::new();
    };
    let start = size.saturating_sub(max_bytes);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let mut lines = decode_tail(&buf, start > 0);
    if lines.len() > max_lines {
        lines = lines.split_off(lines.len() - max_lines);
    }
    lines
}

fn clock_seconds(text: &str) -> i64 {
    text.split(':').fold(0i64, |acc, part| acc * 60 + part.parse::<i64>().unwrap_or(0))
}

fn speed_display(value: &str, unit: &str) -> String {
    format!("{} {}", value.trim(), unit.trim())
}

/// Progress from the last progress line: `(fraction, eta_seconds, speed)`.
fn parse_progress(line: &str) -> Option<(f64, Option<f64>, Option<String>)> {
    if let Some(caps) = TQDM.captures(line) {
        let done: i64 = caps.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
        let total: i64 = caps.get(2).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
        if total > 0 {
            let remaining = caps.get(4).map(|m| m.as_str()).unwrap_or("?");
            let eta = if remaining == "?" {
                None
            } else {
                Some(clock_seconds(remaining) as f64)
            };
            let speed = SPEED.captures(caps.get(0).map(|m| m.as_str()).unwrap_or("")).map(|c| {
                speed_display(
                    c.get(1).map(|m| m.as_str()).unwrap_or(""),
                    c.get(2).map(|m| m.as_str()).unwrap_or(""),
                )
            });
            return Some((done as f64 / total as f64, eta, speed));
        }
    }
    for pattern in [&*STEP, &*EPOCH] {
        if let Some(caps) = pattern.captures(line) {
            let done: i64 = caps.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
            let total: i64 = caps.get(2).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
            if total > 0 {
                let mut eta = None;
                let mut speed = None;
                if let Some(c) = SPEED.captures(line) {
                    let value: f64 = c.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(0.0);
                    let unit = c.get(2).map(|m| m.as_str()).unwrap_or("");
                    speed = Some(speed_display(
                        c.get(1).map(|m| m.as_str()).unwrap_or(""),
                        unit,
                    ));
                    if value > 0.0 {
                        let left = (total - done) as f64;
                        eta = Some(if unit == "it/s" { left / value } else { left * value });
                    }
                }
                return Some((done as f64 / total as f64, eta, speed));
            }
        }
    }
    None
}

fn valid_metric_name(name: &str) -> bool {
    name.len() >= 2 && !NOT_METRICS.contains(&name.to_lowercase().as_str())
}

fn boundary_before_ok(text: &str, start: usize) -> bool {
    let Some(prev) = text[..start].chars().next_back() else {
        return true;
    };
    !(prev.is_alphanumeric() || matches!(prev, '_' | '.' | '/'))
}

fn boundary_after_ok(text: &str, end: usize) -> bool {
    let mut chars = text[end..].chars();
    match chars.next() {
        None => true,
        Some(c) => {
            if c.is_alphanumeric() || matches!(c, '%' | '/' | '.') {
                return false;
            }
            if c == ',' && chars.next().is_some_and(|d| d.is_ascii_digit()) {
                return false;
            }
            true
        }
    }
}

/// The `name=value` training numbers on one line, in the order they appear.
fn line_metrics(line: &str) -> Vec<(String, f64)> {
    if ERROR.is_match(line) {
        return Vec::new(); // "<cell line: 0>" in a traceback is not a metric
    }
    let line: String = line.chars().take(MAX_LINE_CHARS).collect();
    let mut found = Vec::new();
    for caps in KEY_VALUE.captures_iter(&line) {
        let whole = caps.get(0).unwrap();
        let name = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        if !valid_metric_name(name)
            || !boundary_before_ok(&line, whole.start())
            || !boundary_after_ok(&line, whole.end())
        {
            continue;
        }
        if let Ok(value) = caps.get(2).map(|m| m.as_str()).unwrap_or("").parse::<f64>() {
            found.push((name.to_string(), value));
        }
    }
    for caps in KNOWN_SPACED.captures_iter(&line) {
        let whole = caps.get(0).unwrap();
        let name = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        if !valid_metric_name(name)
            || !boundary_before_ok(&line, whole.start())
            || !boundary_after_ok(&line, whole.end())
        {
            continue;
        }
        if let Ok(value) = caps.get(2).map(|m| m.as_str()).unwrap_or("").parse::<f64>() {
            found.push((name.to_string(), value));
        }
    }
    found
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobMetric {
    pub name: String,
    pub value: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedLog {
    pub progress: Option<f64>,
    pub eta_s: Option<f64>,
    pub speed: Option<String>,
    pub metrics: Vec<JobMetric>,
    pub last_error: Option<String>,
    pub ended_with_error: bool,
}

/// Progress, ETA, speed, latest training numbers, and the last error from a log's last lines.
pub fn parse_log(lines: &[String]) -> ParsedLog {
    let owned: Vec<String> = lines
        .iter()
        .map(|l| l.chars().take(MAX_LINE_CHARS).collect())
        .collect();

    let mut progress = None;
    let mut eta = None;
    let mut speed = None;
    for line in owned.iter().rev() {
        if let Some((p, e, s)) = parse_progress(line) {
            progress = Some(p);
            eta = e;
            speed = s;
            break;
        }
    }

    let mut values: Vec<(String, f64)> = Vec::new();
    let recent: Vec<&String> = owned.iter().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect();
    for line in recent {
        for (key, value) in line_metrics(line) {
            values.retain(|(k, _)| k != &key);
            values.push((key, value));
        }
    }
    let metrics: Vec<JobMetric> = values
        .into_iter()
        .rev()
        .take(MAX_METRICS)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|(name, value)| JobMetric { name, value })
        .collect();

    let last_error = owned
        .iter()
        .rev()
        .find(|l| ERROR.is_match(l))
        .map(|l| l.trim().to_string());

    let mut ending: Vec<String> = owned
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string())
        .collect();
    while ending.len() > 1 {
        let last = ending.last().unwrap();
        if COLAB_NOTE.is_match(last) && !FATAL.is_match(last) {
            ending.pop();
        } else {
            break;
        }
    }
    let ended_with_error = ending.last().is_some_and(|l| FATAL.is_match(l));
    let last_error = if ended_with_error {
        ending.last().cloned()
    } else {
        last_error
    };

    ParsedLog {
        progress,
        eta_s: eta,
        speed,
        metrics,
        last_error,
        ended_with_error,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Failed,
    Stalled,
    Running,
    Finished,
    Quiet,
}

/// Decides the job state from the parsed log, the matched machine's presence, and silence time.
pub fn job_state(
    parsed: &ParsedLog,
    matched: bool,
    session_active: bool,
    stalled: bool,
    silent_s: Option<f64>,
) -> JobState {
    if parsed.ended_with_error {
        return JobState::Failed;
    }
    if stalled {
        return JobState::Stalled;
    }
    let recent = silent_s.is_some_and(|s| s < ACTIVE_LOG_SECONDS);
    let complete = parsed.progress.is_some_and(|p| p >= 1.0);
    if matched {
        if recent {
            return JobState::Running;
        }
        if complete {
            return JobState::Finished;
        }
        return if session_active { JobState::Running } else { JobState::Finished };
    }
    if recent {
        JobState::Running
    } else if complete {
        JobState::Finished
    } else {
        JobState::Quiet
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricPoint {
    pub line: usize,
    pub step: Option<i64>,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricSeries {
    pub name: String,
    pub count: usize,
    pub points: Vec<MetricPoint>,
}

/// Every training number in a log as a series over time, for charts. Series with fewer than two
/// points, or one value throughout, are left out. `loss` comes first when present.
pub fn metric_series(lines: &[String], max_points: usize) -> Vec<MetricSeries> {
    let max_points = max_points.clamp(2, 1000);
    let mut series: Vec<(String, Vec<MetricPoint>)> = Vec::new();
    for (i, raw) in lines.iter().enumerate() {
        let line: String = raw.chars().take(MAX_LINE_CHARS).collect();
        let found = line_metrics(&line);
        if found.is_empty() {
            continue;
        }
        let step = TQDM
            .captures(&line)
            .and_then(|c| c.get(1))
            .or_else(|| STEP.captures(&line).and_then(|c| c.get(1)))
            .and_then(|m| m.as_str().parse::<i64>().ok());
        for (key, value) in found {
            let entry = match series.iter_mut().find(|(name, _)| name == &key) {
                Some((_, points)) => points,
                None => {
                    series.push((key.clone(), Vec::new()));
                    &mut series.last_mut().unwrap().1
                }
            };
            entry.push(MetricPoint {
                line: i + 1,
                step,
                value,
            });
        }
    }
    let mut result: Vec<MetricSeries> = series
        .into_iter()
        .filter(|(_, points)| {
            points.len() >= 2 && points.iter().any(|p| p.value != points[0].value)
        })
        .map(|(name, mut points)| {
            let count = points.len();
            if points.len() > max_points {
                let stride = points.len() as f64 / max_points as f64;
                let mut thinned: Vec<MetricPoint> = (0..max_points - 1)
                    .map(|k| points[(k as f64 * stride) as usize].clone())
                    .collect();
                thinned.push(points.last().unwrap().clone());
                points = thinned;
            }
            MetricSeries {
                name,
                count,
                points,
            }
        })
        .collect();
    result.sort_by(|a, b| {
        (a.name.to_lowercase() != "loss")
            .cmp(&(b.name.to_lowercase() != "loss"))
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.name.cmp(&b.name))
    });
    result.truncate(MAX_SERIES);
    result
}

/// The session a log belongs to: `NAME.log`, or `NAME-anything.log`. The longest name wins.
pub fn match_session(log_name: &str, session_names: &[String]) -> Option<String> {
    let mut stem = log_name.to_string();
    for suffix in LOG_SUFFIXES {
        if let Some(stripped) = stem.strip_suffix(suffix) {
            stem = stripped.to_string();
            break;
        }
    }
    session_names
        .iter()
        .filter(|n| {
            !n.is_empty()
                && (stem == **n
                    || stem.starts_with(&format!("{n}-"))
                    || stem.starts_with(&format!("{n}_"))
                    || stem.starts_with(&format!("{n}.")))
        })
        .max_by_key(|n| n.len())
        .cloned()
}

/// The real path to read for `path`, or `None` unless it is a configured log file.
///
/// A configured file is one passed explicitly, or a `.log`/`.out`/`.err` file directly inside a
/// configured folder, judged by where symlinks lead. Callers read the returned path, so the file
/// that was checked is the file that is read.
pub fn resolve_log(path: &str, log_files: &[String], log_dirs: &[String]) -> Option<PathBuf> {
    let candidate = expand_home(path);
    let real = std::fs::canonicalize(&candidate).ok()?;
    if !real.is_file() {
        return None;
    }
    if log_files.iter().any(|f| std::fs::canonicalize(expand_home(f)).ok().as_deref() == Some(real.as_path())) {
        return Some(real);
    }
    let name = real.file_name()?.to_str()?;
    if !LOG_SUFFIXES.iter().any(|s| name.ends_with(s)) {
        return None;
    }
    let parent = real.parent()?;
    let allowed = log_dirs.iter().any(|d| {
        std::fs::canonicalize(expand_home(d))
            .ok()
            .is_some_and(|dir| dir == parent)
    });
    allowed.then_some(real)
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogEntryInfo {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub mtime: Option<std::time::SystemTime>,
}

/// Explicit log files plus `*.log`, `*.out`, `*.err` directly inside the log folders.
pub fn discover_logs(log_files: &[String], log_dirs: &[String]) -> Vec<LogEntryInfo> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for file in log_files {
        if let Some(real) = resolve_log(file, log_files, log_dirs) {
            paths.push(real);
        }
    }
    for dir in log_dirs {
        let expanded = expand_home(dir);
        let Ok(entries) = std::fs::read_dir(&expanded) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if !LOG_SUFFIXES.iter().any(|s| name_str.ends_with(s)) {
                continue;
            }
            let raw = entry.path().to_string_lossy().to_string();
            if let Some(real) = resolve_log(&raw, log_files, log_dirs) {
                paths.push(real);
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut logs = Vec::new();
    for path in paths {
        if !seen.insert(path.clone()) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        logs.push(LogEntryInfo {
            name: path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string(),
            size: meta.len(),
            mtime: meta.modified().ok(),
            path,
        });
    }
    logs.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    logs
}

/// A machine on the account that could be running a job.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionPresence {
    pub name: String,
    /// True while the machine is assigned and expected to run something.
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobInfo {
    pub name: String,
    pub path: String,
    pub session: Option<String>,
    pub size: u64,
    pub mtime: Option<String>,
    pub silent_s: Option<f64>,
    pub stalled: bool,
    pub state: JobState,
    pub progress: Option<f64>,
    pub eta_s: Option<f64>,
    pub speed: Option<String>,
    pub metrics: Vec<JobMetric>,
    pub last_error: Option<String>,
}

/// Builds the job list for the jobs page from configured log folders and machine presence.
pub fn build_jobs(
    log_files: &[String],
    log_dirs: &[String],
    sessions: &[SessionPresence],
    now: DateTime<Utc>,
    stall_minutes: f64,
) -> Vec<JobInfo> {
    let now_unix = now.timestamp() as f64;
    let names: Vec<String> = sessions.iter().map(|s| s.name.clone()).collect();
    let logs = discover_logs(log_files, log_dirs);

    let mut newest: HashMap<String, f64> = HashMap::new();
    let mut mtimes: Vec<Option<f64>> = Vec::with_capacity(logs.len());
    let mut matched: Vec<Option<String>> = Vec::with_capacity(logs.len());
    for log in &logs {
        let mtime = log
            .mtime
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64());
        let session = match_session(&log.name, &names);
        if let (Some(s), Some(m)) = (&session, mtime) {
            let entry = newest.entry(s.clone()).or_insert(m);
            if m > *entry {
                *entry = m;
            }
        }
        mtimes.push(mtime);
        matched.push(session);
    }

    let mut jobs = Vec::with_capacity(logs.len());
    for (idx, log) in logs.iter().enumerate() {
        let lines = tail_lines(&log.path, 200, 256 * 1024);
        let parsed = parse_log(&lines);
        let session = matched[idx].clone();
        let mtime = mtimes[idx];
        let silent = mtime.map(|m| (now_unix - m).max(0.0));
        let is_newest = session
            .as_ref()
            .and_then(|s| newest.get(s))
            .is_some_and(|newest_mtime| mtime.is_some_and(|m| m >= *newest_mtime));
        let presence = session
            .as_ref()
            .and_then(|s| sessions.iter().find(|p| &p.name == s));
        let run_active = is_newest && presence.is_some_and(|p| p.active);
        let stalled = session.is_some()
            && presence.is_some_and(|p| p.active)
            && is_newest
            && silent.is_some_and(|s| s > stall_minutes * 60.0)
            && !parsed.ended_with_error;
        let state = job_state(&parsed, session.is_some(), run_active, stalled, silent);
        jobs.push(JobInfo {
            name: log.name.clone(),
            path: log.path.to_string_lossy().to_string(),
            session,
            size: log.size,
            mtime: mtime.map(|s| {
                DateTime::<Utc>::from_timestamp(s as i64, 0)
                    .map(|d| d.to_rfc3339())
                    .unwrap_or_default()
            }),
            silent_s: silent,
            stalled,
            state,
            progress: parsed.progress,
            eta_s: parsed.eta_s,
            speed: parsed.speed,
            metrics: parsed.metrics,
            last_error: parsed.last_error,
        });
    }
    jobs
}

/// All lines in the last `max_bytes` of a file (ANSI stripped, CR collapsed), for metric series.
pub fn tail_text_lines(path: &Path, max_bytes: u64) -> Vec<String> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(size) = file.seek(SeekFrom::End(0)) else {
        return Vec::new();
    };
    let start = size.saturating_sub(max_bytes);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    decode_tail(&buf, start > 0)
}

/// The configured job log folders for a config snapshot.
pub fn log_dirs_of(config: &crate::config::AppConfig) -> Vec<String> {
    config.job_log_dirs.clone()
}

/// Builds the job list for the active account from the application state.
pub async fn list_jobs_for_state(state: &std::sync::Arc<crate::state::AppState>) -> Vec<JobInfo> {
    let (dirs, stall_minutes) = {
        let cfg = state.config.read().await;
        (log_dirs_of(&cfg), cfg.stall_alert_minutes as f64)
    };
    let snapshot = crate::machines::snapshot(state).await;
    let active_account = state.active_account_id().await;
    let sessions: Vec<SessionPresence> = snapshot
        .machines
        .iter()
        .filter(|m| m.account_id == active_account)
        .filter_map(|m| {
            m.name.clone().map(|name| SessionPresence {
                name,
                active: true,
            })
        })
        .collect();
    build_jobs(&[], &dirs, &sessions, Utc::now(), stall_minutes)
}

/// Resolves `path` against the configured folders, returning the real path or an error message.
pub async fn resolve_configured_log(
    state: &std::sync::Arc<crate::state::AppState>,
    path: &str,
) -> Result<PathBuf, String> {
    let dirs = {
        let cfg = state.config.read().await;
        log_dirs_of(&cfg)
    };
    resolve_log(path, &[], &dirs).ok_or_else(|| {
        format!(
            "{}: `{path}`",
            crate::errors::JOB_PATH_NOT_ALLOWED_PREFIX
        )
    })
}

/// Reads the last `lines` lines of a configured job log (1..=5000, default 300).
pub async fn read_job_log(
    state: &std::sync::Arc<crate::state::AppState>,
    path: &str,
    lines: Option<usize>,
) -> Result<Vec<String>, String> {
    let real = resolve_configured_log(state, path).await?;
    let want = lines.unwrap_or(300).clamp(1, 5000);
    let max_bytes = (want as u64).saturating_mul(512).max(256 * 1024);
    Ok(tail_lines(&real, want, max_bytes))
}

/// Reads the metric series of a configured job log from its last 4 MB.
pub async fn read_job_metrics(
    state: &std::sync::Arc<crate::state::AppState>,
    path: &str,
    points: Option<usize>,
) -> Result<Vec<MetricSeries>, String> {
    let real = resolve_configured_log(state, path).await?;
    let lines = tail_text_lines(&real, METRICS_READ_BYTES);
    Ok(metric_series(&lines, points.unwrap_or(200)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_string).collect()
    }

    #[test]
    fn strip_ansi_removes_colours_and_cursor_codes() {
        let raw = "\x1b[31mError\x1b[0m: bad and \x1b]0;title\x07 tail on 10/100 [00:30<01:10, 1.5it/s]";
        assert_eq!(strip_ansi(raw), "Error: bad and  tail on 10/100 [00:30<01:10, 1.5it/s]");
    }

    #[test]
    fn tqdm_progress_eta_and_speed() {
        let parsed = parse_log(&lines("epoch 1\n 45%|#####     | 45/100 [00:30<00:37, 1.5it/s]"));
        assert!((parsed.progress.unwrap() - 0.45).abs() < 1e-9);
        assert_eq!(parsed.eta_s, Some(37.0));
        assert_eq!(parsed.speed.as_deref(), Some("1.5 it/s"));
    }

    #[test]
    fn step_and_epoch_lines_derive_eta_from_speed() {
        let parsed = parse_log(&lines("step 900/1800 3.1it/s loss 0.6498 lr 0.0002"));
        assert!((parsed.progress.unwrap() - 0.5).abs() < 1e-9);
        let eta = parsed.eta_s.unwrap();
        assert!((eta - 900.0 / 3.1).abs() < 0.01);
        assert_eq!(parsed.speed.as_deref(), Some("3.1 it/s"));
        let metrics: HashMap<_, _> =
            parsed.metrics.iter().map(|m| (m.name.clone(), m.value)).collect();
        assert_eq!(metrics.get("loss"), Some(&0.6498));
        assert_eq!(metrics.get("lr"), Some(&0.0002));

        let epoch = parse_log(&lines("epoch 3/10"));
        assert!((epoch.progress.unwrap() - 0.3).abs() < 1e-9);
        assert_eq!(epoch.speed, None);
    }

    #[test]
    fn metrics_read_hf_quoted_json_and_known_names_but_skip_noise() {
        let parsed = parse_log(&lines(
            "{'loss': 0.41, 'accuracy': 0.87}\n{\"val_loss\": 0.35}\ndata 15.2GB 8% 8/120 44,402 http://localhost:8888\nf1 0.864",
        ));
        let names: Vec<&str> = parsed.metrics.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"loss"));
        assert!(names.contains(&"accuracy"));
        assert!(names.contains(&"val_loss"));
        assert!(names.contains(&"f1"));
        assert!(!names.contains(&"data"));
        assert!(!names.contains(&"localhost"));
    }

    #[test]
    fn metrics_keeps_latest_eight_values() {
        let mut text = String::new();
        for i in 0..12 {
            text.push_str(&format!("loss_{i}={i}\n"));
        }
        let parsed = parse_log(&lines(&text));
        assert_eq!(parsed.metrics.len(), MAX_METRICS);
        let names: Vec<&str> = parsed.metrics.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"loss_11"));
        assert!(!names.contains(&"loss_0"));
    }

    #[test]
    fn last_error_and_ending_rules() {
        // A sweep that logs a failed case and carries on did not die.
        let ok = parse_log(&lines(
            "ValueError: bad row\nepoch 1/2 loss 0.5\n100%|##########| 2/2 [00:01<00:00, 2.0it/s]",
        ));
        assert_eq!(ok.last_error.as_deref(), Some("ValueError: bad row"));
        assert!(!ok.ended_with_error);
        assert_eq!(job_state(&ok, false, false, false, Some(300.0)), JobState::Finished);

        // Closing colab notes are skipped when deciding whether the job died.
        let failed = parse_log(&lines("ValueError: shape mismatch\n[colab] Session terminated."));
        assert!(failed.ended_with_error);
        assert_eq!(failed.last_error.as_deref(), Some("ValueError: shape mismatch"));
        assert_eq!(job_state(&failed, true, true, false, Some(1.0)), JobState::Failed);

        let oom = parse_log(&lines("torch: CUDA out of memory"));
        assert!(oom.ended_with_error);
        assert_eq!(oom.last_error.as_deref(), Some("torch: CUDA out of memory"));

        let killed = parse_log(&lines("Killed"));
        assert!(killed.ended_with_error);

        let colab_note = parse_log(&lines("Traceback (most recent call last)\n[colab] Session 'train' not found."));
        assert!(colab_note.ended_with_error);
        assert_eq!(colab_note.last_error.as_deref(), Some("[colab] Session 'train' not found."));
    }

    #[test]
    fn metric_names_are_not_errors() {
        let parsed = parse_log(&lines("val_error 0.1\n100%|####| 1/1 [00:01<00:00, 1.0it/s]"));
        assert_eq!(parsed.last_error, None);
        assert!(!parsed.ended_with_error);
    }

    #[test]
    fn job_state_prefers_failure_then_stall_then_machine_presence() {
        let clean = parse_log(&lines("epoch 1/2 loss 0.5"));
        assert_eq!(job_state(&clean, true, true, false, Some(10.0)), JobState::Running);
        assert_eq!(job_state(&clean, true, true, false, Some(600.0)), JobState::Running);
        assert_eq!(job_state(&clean, true, false, false, Some(600.0)), JobState::Finished);
        assert_eq!(job_state(&clean, true, true, true, Some(900.0)), JobState::Stalled);
        assert_eq!(job_state(&clean, false, false, false, Some(30.0)), JobState::Running);
        assert_eq!(job_state(&clean, false, false, false, Some(600.0)), JobState::Quiet);
        let done = parse_log(&lines("100%|####| 10/10 [00:10<00:00, 1.0it/s]"));
        assert_eq!(job_state(&done, false, false, false, Some(600.0)), JobState::Finished);
    }

    #[test]
    fn metric_series_builds_series_and_skips_flat_or_single_points() {
        let series = metric_series(
            &lines(
                "step 1/10 loss 0.9  lr 0.001\nstep 2/10 loss 0.7  lr 0.001\nstep 3/10 loss 0.5  lr 0.001\naccuracy 0.5",
            ),
            200,
        );
        assert_eq!(series.len(), 1);
        assert_eq!(series[0].name, "loss");
        assert_eq!(series[0].count, 3);
        assert_eq!(series[0].points[1].step, Some(2));
        assert_eq!(series[0].points.last().unwrap().value, 0.5);
    }

    #[test]
    fn session_matching_uses_longest_prefix() {
        let names: Vec<String> = ["train", "train-gpu"].iter().map(|s| s.to_string()).collect();
        assert_eq!(match_session("train-gpu-run2.log", &names).as_deref(), Some("train-gpu"));
        assert_eq!(match_session("train.log", &names).as_deref(), Some("train"));
        assert_eq!(match_session("other.log", &names), None);
    }

    #[test]
    fn resolve_log_refuses_paths_outside_configured_folders() {
        let dir = std::env::temp_dir().join(format!("cd-jobs-test-{}", uuid::Uuid::new_v4()));
        let sub = dir.join("jobs");
        let outside = dir.join("secret.txt");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(&outside, b"boom").unwrap();
        let log = sub.join("train.log");
        std::fs::write(&log, b"loss=1\n").unwrap();

        let dirs = vec![sub.to_string_lossy().to_string()];
        assert_eq!(
            resolve_log(&log.to_string_lossy(), &[], &dirs),
            Some(std::fs::canonicalize(&log).unwrap())
        );
        assert_eq!(resolve_log(&outside.to_string_lossy(), &[], &dirs), None);
        // A non-log file inside the folder is not a job log either.
        let txt = sub.join("notes.txt");
        std::fs::write(&txt, b"x").unwrap();
        assert_eq!(resolve_log(&txt.to_string_lossy(), &[], &dirs), None);
        #[cfg(unix)]
        {
            let link = sub.join("escape.log");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert_eq!(resolve_log(&link.to_string_lossy(), &[], &dirs), None);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_jobs_marks_stalled_newest_log_only() {
        let dir = std::env::temp_dir().join(format!("cd-jobs-build-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("train-run1.log");
        let new = dir.join("train-run2.log");
        std::fs::write(&old, b"step 1/10 loss 2.0\n").unwrap();
        std::fs::write(&new, b"step 2/10 loss 1.5\n").unwrap();
        // Make `new` clearly older than the stall threshold and `old` older still.
        let now = Utc::now();
        let dirs = vec![dir.to_string_lossy().to_string()];
        let sessions = vec![SessionPresence {
            name: "train".to_string(),
            active: true,
        }];
        let jobs = build_jobs(&[], &dirs, &sessions, now + chrono::Duration::minutes(30), 15.0);
        let newest = jobs.iter().find(|j| j.name == "train-run2.log").unwrap();
        let older = jobs.iter().find(|j| j.name == "train-run1.log").unwrap();
        assert_eq!(newest.session.as_deref(), Some("train"));
        assert_eq!(newest.state, JobState::Stalled);
        assert!(newest.stalled);
        assert_eq!(older.state, JobState::Finished, "older log of a reused name has ended");
        assert!(!older.stalled);
        assert!(newest.silent_s.unwrap() > 0.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
