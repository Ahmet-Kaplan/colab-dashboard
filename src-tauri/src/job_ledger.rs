//! Persistent job ledger (CDX-1).
//!
//! Every long-running action the app starts (service start/stop, image generation, ...) gets a
//! record with staged events, so history survives restarts, a duplicate request key returns the
//! existing job instead of running twice, and a job that was in flight when the app exited is
//! marked `interrupted` on the next start. Records live in `<config>/jobs/ledger.json`, written
//! atomically (temp file + rename). Secret-looking values are redacted before they are stored.

use crate::config::AppConfig;
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use tokio::sync::Mutex;

pub const LEDGER_SCHEMA: u32 = 1;
const RETENTION_DAYS: i64 = 30;
const MAX_JOBS: usize = 1000;
const IDEMPOTENCY_WINDOW_HOURS: i64 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
    NeedsAttention,
}

impl JobStatus {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled
        )
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
            Self::NeedsAttention => "needs_attention",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            "needs_attention" => Self::NeedsAttention,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobEvent {
    pub seq: u64,
    pub ts: String,
    pub stage: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: String,
    pub kind: String,
    pub status: JobStatus,
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub request: Value,
    #[serde(default)]
    pub effective_params: Value,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub progress: Option<f64>,
    #[serde(default)]
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub retry_of: Option<String>,
    #[serde(default)]
    pub request_key: Option<String>,
    #[serde(default)]
    pub events: Vec<JobEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LedgerFile {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    jobs: Vec<JobRecord>,
}

#[derive(Default)]
struct LedgerState {
    loaded: bool,
    jobs: Vec<JobRecord>,
}

pub struct JobLedger {
    path: Option<PathBuf>,
    inner: Mutex<LedgerState>,
}

/// Redacts token-like values before they are written to disk.
fn redact_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact_text(text)),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    let lower = k.to_lowercase();
                    let sensitive = lower.contains("token")
                        || lower.contains("api_key")
                        || lower == "apikey"
                        || lower.contains("secret")
                        || lower.contains("password");
                    if sensitive {
                        (k.clone(), Value::String("[redacted]".to_string()))
                    } else {
                        (k.clone(), redact_value(v))
                    }
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

fn redact_text(text: &str) -> String {
    let mut out = text.to_string();
    for marker in ["sk-colab-", "hf_", "Bearer ", "ya29."] {
        while let Some(pos) = out.find(marker) {
            let rest = &out[pos + marker.len()..];
            let end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}' | ']'))
                .unwrap_or(rest.len());
            let token_end = pos + marker.len() + end;
            out.replace_range(pos..token_end, "[redacted]");
        }
    }
    if let Some(home) = dirs::home_dir() {
        let home = home.to_string_lossy().to_string();
        if !home.is_empty() && out.contains(&home) {
            out = out.replace(&home, "~");
        }
    }
    out
}

impl JobLedger {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self {
            path: root.map(|r| r.join("ledger.json")),
            inner: Mutex::new(LedgerState::default()),
        }
    }

    fn ensure_loaded(state: &mut LedgerState, path: Option<&PathBuf>) {
        if state.loaded {
            return;
        }
        state.loaded = true;
        let Some(path) = path else {
            return;
        };
        let Ok(raw) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(file) = serde_json::from_str::<LedgerFile>(&raw) else {
            return;
        };
        state.jobs = file.jobs;
        state.jobs.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    }

    fn save(state: &LedgerState, path: Option<&PathBuf>) {
        let Some(path) = path else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        let file = LedgerFile {
            schema: LEDGER_SCHEMA,
            jobs: state.jobs.clone(),
        };
        let Ok(json) = serde_json::to_string_pretty(&file) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    fn prune(state: &mut LedgerState) {
        let cutoff = Utc::now() - Duration::days(RETENTION_DAYS);
        state.jobs.retain(|job| {
            chrono::DateTime::parse_from_rfc3339(&job.updated_at)
                .map(|t| t.with_timezone(&Utc) >= cutoff)
                .unwrap_or(true)
        });
        if state.jobs.len() > MAX_JOBS {
            let excess = state.jobs.len() - MAX_JOBS;
            state.jobs.sort_by(|a, b| a.created_at.cmp(&b.created_at));
            state.jobs.drain(0..excess);
        }
    }

    /// Starts a job. With a `request_key`, a job of the same kind created within 24 hours with
    /// that key is returned instead of creating a second one.
    pub async fn start(
        &self,
        kind: &str,
        service: Option<&str>,
        request: Value,
        request_key: Option<String>,
    ) -> JobRecord {
        let mut guard = self.inner.lock().await;
        Self::ensure_loaded(&mut guard, self.path.as_ref());
        let now = Utc::now();
        if let Some(key) = request_key.as_deref() {
            let cutoff = now - Duration::hours(IDEMPOTENCY_WINDOW_HOURS);
            if let Some(existing) = guard.jobs.iter().rev().find(|job| {
                job.kind == kind
                    && job.request_key.as_deref() == Some(key)
                    && chrono::DateTime::parse_from_rfc3339(&job.created_at)
                        .map(|t| t.with_timezone(&Utc) >= cutoff)
                        .unwrap_or(false)
            }) {
                return existing.clone();
            }
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        let ts = now.to_rfc3339();
        let record = JobRecord {
            id: id.clone(),
            kind: kind.to_string(),
            status: JobStatus::Running,
            service: service.map(str::to_string),
            request: redact_value(&request),
            effective_params: Value::Object(Default::default()),
            stage: Some("started".to_string()),
            progress: None,
            error: None,
            created_at: ts.clone(),
            updated_at: ts.clone(),
            retry_of: None,
            request_key,
            events: vec![JobEvent {
                seq: 1,
                ts,
                stage: "started".to_string(),
                message: "Job started.".to_string(),
            }],
        };
        guard.jobs.push(record.clone());
        Self::prune(&mut guard);
        Self::save(&guard, self.path.as_ref());
        record
    }

    /// Appends a stage event while the job is not finished yet.
    pub async fn stage(
        &self,
        id: &str,
        stage: &str,
        message: &str,
        progress: Option<f64>,
    ) -> Option<JobRecord> {
        let mut guard = self.inner.lock().await;
        Self::ensure_loaded(&mut guard, self.path.as_ref());
        let now = Utc::now().to_rfc3339();
        let record = guard.jobs.iter_mut().find(|job| job.id == id)?;
        if record.status.is_terminal() {
            return Some(record.clone());
        }
        let seq = record.events.last().map(|e| e.seq + 1).unwrap_or(1);
        record.events.push(JobEvent {
            seq,
            ts: now.clone(),
            stage: stage.to_string(),
            message: redact_text(message),
        });
        record.stage = Some(stage.to_string());
        if progress.is_some() {
            record.progress = progress;
        }
        record.updated_at = now;
        let out = record.clone();
        Self::save(&guard, self.path.as_ref());
        Some(out)
    }

    /// Marks a job finished. Terminal jobs are never updated again.
    pub async fn finish(
        &self,
        id: &str,
        status: JobStatus,
        error: Option<String>,
    ) -> Option<JobRecord> {
        let mut guard = self.inner.lock().await;
        Self::ensure_loaded(&mut guard, self.path.as_ref());
        let now = Utc::now().to_rfc3339();
        let record = guard.jobs.iter_mut().find(|job| job.id == id)?;
        if record.status.is_terminal() {
            return Some(record.clone());
        }
        let seq = record.events.last().map(|e| e.seq + 1).unwrap_or(1);
        let (stage, message) = match status {
            JobStatus::Succeeded => ("finished", "Job finished.".to_string()),
            JobStatus::Cancelled => ("cancelled", "Job was cancelled.".to_string()),
            JobStatus::Interrupted => ("interrupted", "App stopped before the job finished.".to_string()),
            _ => (
                "failed",
                match &error {
                    Some(err) => format!("Job failed: {err}"),
                    None => "Job failed.".to_string(),
                },
            ),
        };
        record.events.push(JobEvent {
            seq,
            ts: now.clone(),
            stage: stage.to_string(),
            message: redact_text(&message),
        });
        record.status = status;
        record.stage = Some(stage.to_string());
        record.error = error.map(|e| redact_text(&e));
        record.updated_at = now;
        let out = record.clone();
        Self::save(&guard, self.path.as_ref());
        Some(out)
    }

    /// Marks jobs that were queued/running when the app stopped as `interrupted`.
    pub async fn recover_interrupted(&self) -> usize {
        let mut guard = self.inner.lock().await;
        Self::ensure_loaded(&mut guard, self.path.as_ref());
        let now = Utc::now().to_rfc3339();
        let mut count = 0;
        for record in guard.jobs.iter_mut() {
            if matches!(record.status, JobStatus::Queued | JobStatus::Running) {
                let seq = record.events.last().map(|e| e.seq + 1).unwrap_or(1);
                record.events.push(JobEvent {
                    seq,
                    ts: now.clone(),
                    stage: "interrupted".to_string(),
                    message: "App stopped before the job finished.".to_string(),
                });
                record.status = JobStatus::Interrupted;
                record.stage = Some("interrupted".to_string());
                record.updated_at = now.clone();
                count += 1;
            }
        }
        if count > 0 {
            Self::save(&guard, self.path.as_ref());
        }
        count
    }

    /// Newest first, optionally filtered by status and a text query across kind/service/stage.
    pub async fn list(
        &self,
        status: Option<JobStatus>,
        search: Option<&str>,
        limit: usize,
    ) -> Vec<JobRecord> {
        let mut guard = self.inner.lock().await;
        Self::ensure_loaded(&mut guard, self.path.as_ref());
        let q = search.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
        let mut jobs: Vec<JobRecord> = guard
            .jobs
            .iter()
            .filter(|job| status.is_none_or(|s| job.status == s))
            .filter(|job| {
                q.as_ref().is_none_or(|q| {
                    job.kind.to_lowercase().contains(q)
                        || job
                            .service
                            .as_deref()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(q)
                        || job
                            .stage
                            .as_deref()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(q)
                        || job
                            .error
                            .as_deref()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(q)
                })
            })
            .cloned()
            .collect();
        jobs.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        jobs.truncate(limit.clamp(1, 500));
        jobs
    }

    pub async fn get(&self, id: &str) -> Option<JobRecord> {
        let mut guard = self.inner.lock().await;
        Self::ensure_loaded(&mut guard, self.path.as_ref());
        guard.jobs.iter().find(|job| job.id == id).cloned()
    }

    /// Links a freshly created job to the failed job it re-runs.
    pub async fn link_retry(&self, new_id: &str, old_id: &str) -> Option<JobRecord> {
        let mut guard = self.inner.lock().await;
        Self::ensure_loaded(&mut guard, self.path.as_ref());
        let record = guard.jobs.iter_mut().find(|job| job.id == new_id)?;
        record.retry_of = Some(old_id.to_string());
        let out = record.clone();
        Self::save(&guard, self.path.as_ref());
        Some(out)
    }
}

/// The ledger root for the app config folder; in-memory under tests so the user's real ledger
/// is never read or written by test runs.
pub fn default_ledger_root() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(AppConfig::app_config_dir().join("jobs"))
}

/// Records a `service_start`/`service_stop` action around `run`; returns the action's result.
pub async fn record_service_action<T, F, Fut>(
    state: &std::sync::Arc<crate::state::AppState>,
    kind: &str,
    service: crate::config::ServiceId,
    request: Value,
    run: F,
) -> Result<T, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let job = state
        .job_ledger
        .start(kind, Some(service.as_str()), request, None)
        .await;
    state
        .job_ledger
        .stage(&job.id, "running", "Waiting for the Colab VM.", None)
        .await;
    match run().await {
        Ok(value) => {
            state
                .job_ledger
                .finish(&job.id, JobStatus::Succeeded, None)
                .await;
            Ok(value)
        }
        Err(err) => {
            state
                .job_ledger
                .finish(&job.id, JobStatus::Failed, Some(err.clone()))
                .await;
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ledger() -> JobLedger {
        JobLedger::new(None)
    }

    #[tokio::test]
    async fn start_records_an_event_and_redacts_request_secrets() {
        let ledger = ledger();
        let api = format!("sk-{}-secret", "colab");
        let note = format!("hf_{}", "abcdef123");
        let job = ledger
            .start(
                "image",
                Some("flux"),
                json!({"prompt": "a cat", "api_key": api, "note": note}),
                None,
            )
            .await;
        assert_eq!(job.status, JobStatus::Running);
        assert_eq!(job.events.len(), 1);
        let stored = serde_json::to_string(&job.request).unwrap();
        assert!(!stored.contains("abcdef123"));
        assert!(!stored.contains("-secret"));
        assert!(stored.contains("a cat"));
    }

    #[tokio::test]
    async fn request_key_makes_the_start_idempotent() {
        let ledger = ledger();
        let first = ledger
            .start("image", Some("flux"), json!({"prompt": "x"}), Some("k1".into()))
            .await;
        let second = ledger
            .start("image", Some("flux"), json!({"prompt": "x"}), Some("k1".into()))
            .await;
        assert_eq!(first.id, second.id);
        let third = ledger
            .start("image", Some("flux"), json!({"prompt": "x"}), Some("k2".into()))
            .await;
        assert_ne!(first.id, third.id);
        assert_eq!(ledger.list(None, None, 10).await.len(), 2);
    }

    #[tokio::test]
    async fn stages_append_and_terminal_jobs_never_change() {
        let ledger = ledger();
        let job = ledger.start("service_start", Some("qwen_vl"), json!({}), None).await;
        ledger.stage(&job.id, "provisioning", "Booting the VM.", Some(0.25)).await;
        let done = ledger.finish(&job.id, JobStatus::Succeeded, None).await.unwrap();
        assert_eq!(done.status, JobStatus::Succeeded);
        assert_eq!(done.events.len(), 3);
        // Late events and finishes are ignored.
        ledger.stage(&job.id, "late", "should not appear", None).await;
        ledger.finish(&job.id, JobStatus::Failed, Some("late failure".into())).await;
        let after = ledger.get(&job.id).await.unwrap();
        assert_eq!(after.status, JobStatus::Succeeded);
        assert_eq!(after.error, None);
        assert_eq!(after.events.len(), 3);
    }

    #[tokio::test]
    async fn failed_job_redacts_error_and_links_retry() {
        let ledger = ledger();
        let job = ledger.start("service_start", Some("flux"), json!({}), None).await;
        let failed = ledger
            .finish(&job.id, JobStatus::Failed, Some("auth with sk-colab-xyz failed".into()))
            .await
            .unwrap();
        assert_eq!(failed.status, JobStatus::Failed);
        assert!(!failed.error.unwrap().contains("sk-colab-xyz"));

        let retry = ledger.start("service_start", Some("flux"), json!({}), None).await;
        let linked = ledger.link_retry(&retry.id, &job.id).await.unwrap();
        assert_eq!(linked.retry_of.as_deref(), Some(job.id.as_str()));
    }

    #[tokio::test]
    async fn recover_marks_inflight_jobs_interrupted() {
        let ledger = ledger();
        let running = ledger.start("service_start", Some("tts_tr"), json!({}), None).await;
        let done_job = ledger.start("service_stop", Some("flux"), json!({}), None).await;
        ledger.finish(&done_job.id, JobStatus::Succeeded, None).await;
        let count = ledger.recover_interrupted().await;
        assert_eq!(count, 1);
        let recovered = ledger.get(&running.id).await.unwrap();
        assert_eq!(recovered.status, JobStatus::Interrupted);
        assert_eq!(
            ledger.get(&done_job.id).await.unwrap().status,
            JobStatus::Succeeded
        );
    }

    #[tokio::test]
    async fn list_filters_by_status_and_search() {
        let ledger = ledger();
        let a = ledger.start("service_start", Some("flux"), json!({}), None).await;
        ledger.finish(&a.id, JobStatus::Failed, Some("GPU capacity".into())).await;
        let b = ledger.start("service_start", Some("qwen_vl"), json!({}), None).await;
        ledger.finish(&b.id, JobStatus::Succeeded, None).await;

        assert_eq!(ledger.list(Some(JobStatus::Failed), None, 10).await.len(), 1);
        assert_eq!(ledger.list(None, Some("capacity"), 10).await.len(), 1);
        assert_eq!(ledger.list(None, Some("qwen"), 10).await.len(), 1);
        assert_eq!(ledger.list(None, None, 10).await.len(), 2);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn ledger_survives_a_reload_from_disk() {
        let dir = std::env::temp_dir().join(format!("cd-ledger-{}", uuid::Uuid::new_v4()));
        let ledger = JobLedger::new(Some(dir.clone()));
        let job = ledger.start("image", Some("flux"), json!({"prompt": "x"}), None).await;
        ledger.finish(&job.id, JobStatus::Succeeded, None).await;

        let reloaded = JobLedger::new(Some(dir.clone()));
        let listed = reloaded.list(None, None, 10).await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, job.id);
        assert_eq!(listed[0].status, JobStatus::Succeeded);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
