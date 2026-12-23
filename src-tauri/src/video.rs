//! Asynchronous video generation API (CDX-8).
//!
//! `/openai/v1/videos` records a `kind = "video"` job in the CDX-1 ledger, submits the request to
//! a running `colab-workers/video_server.py` worker and mirrors the worker's status/progress into
//! the ledger. `Idempotency-Key` reuses an existing job; `DELETE` cancels.

use crate::gateway::render_error;
use crate::job_ledger::{JobRecord, JobStatus};
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DEFAULT_VIDEO_MODEL: &str = "video-default";
const DEFAULT_DURATION_SECONDS: f64 = 4.0;
const DEFAULT_FPS: u32 = 24;
const DEFAULT_WIDTH: u32 = 768;
const DEFAULT_HEIGHT: u32 = 512;
const MIN_DURATION_SECONDS: f64 = 1.0;
const MAX_DURATION_SECONDS: f64 = 30.0;
const MAX_FPS: u32 = 60;
const MIN_DIMENSION: u32 = 64;
const MAX_DIMENSION: u32 = 2048;
const MAX_WAIT_SECONDS: u64 = 30 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoRequest {
    #[serde(default)]
    pub model: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub duration_seconds: Option<f64>,
    /// Alias accepted for clients that send `seconds`.
    #[serde(default)]
    pub seconds: Option<f64>,
    #[serde(default)]
    pub fps: Option<u32>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub steps: Option<u32>,
    #[serde(default)]
    pub seed: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
struct NormalizedVideoRequest {
    model: String,
    prompt: String,
    duration_seconds: f64,
    actual_duration_seconds: f64,
    fps: u32,
    frames: u32,
    width: u32,
    height: u32,
    steps: u32,
    seed: Option<i64>,
}

fn normalize_request(req: &VideoRequest) -> Result<NormalizedVideoRequest, String> {
    let prompt = req.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err("prompt is required.".to_string());
    }
    let duration = req
        .duration_seconds
        .or(req.seconds)
        .unwrap_or(DEFAULT_DURATION_SECONDS);
    if !duration.is_finite()
        || duration < MIN_DURATION_SECONDS
        || duration > MAX_DURATION_SECONDS
    {
        return Err(format!(
            "duration_seconds must be between {MIN_DURATION_SECONDS} and {MAX_DURATION_SECONDS}."
        ));
    }
    let fps = req.fps.unwrap_or(DEFAULT_FPS);
    if fps == 0 || fps > MAX_FPS {
        return Err(format!("fps must be between 1 and {MAX_FPS}."));
    }
    // Frame alignment: requested duration decides the frame count; the real duration is
    // frames / fps and both values are recorded in the job.
    let frames = ((duration * fps as f64).round() as u32).max(1);
    let actual_duration = frames as f64 / fps as f64;
    let width = req.width.unwrap_or(DEFAULT_WIDTH);
    let height = req.height.unwrap_or(DEFAULT_HEIGHT);
    for (name, value) in [("width", width), ("height", height)] {
        if !(MIN_DIMENSION..=MAX_DIMENSION).contains(&value) || value % 8 != 0 {
            return Err(format!(
                "{name} must be between {MIN_DIMENSION} and {MAX_DIMENSION} and a multiple of 8."
            ));
        }
    }
    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(DEFAULT_VIDEO_MODEL)
        .to_string();
    Ok(NormalizedVideoRequest {
        model,
        prompt,
        duration_seconds: duration,
        actual_duration_seconds: actual_duration,
        fps,
        frames,
        width,
        height,
        steps: req.steps.unwrap_or(20).clamp(1, 200),
        seed: req.seed,
    })
}

fn worker_base(state: &AppState, job_id: Option<&str>) -> Option<String> {
    if let Some(id) = job_id {
        if let Some(base) = state.video_worker_bases.lock().unwrap().get(id).cloned() {
            return Some(base);
        }
    }
    state
        .config
        .try_read()
        .ok()
        .and_then(|cfg| cfg.video_worker_url.clone())
}

fn status_for(job: &JobRecord) -> &'static str {
    match job.status {
        JobStatus::Succeeded => "succeeded",
        JobStatus::Failed => "failed",
        JobStatus::Cancelled => "cancelled",
        JobStatus::Interrupted => "interrupted",
        JobStatus::NeedsAttention => "needs_attention",
        JobStatus::Queued => "queued",
        JobStatus::Running => {
            if job.stage.as_deref() == Some("queued") {
                "queued"
            } else {
                "running"
            }
        }
    }
}

fn video_json(job: &JobRecord) -> Value {
    let req = &job.request;
    json!({
        "id": job.id,
        "object": "video",
        "status": status_for(job),
        "stage": job.stage,
        "progress": job.progress,
        "error": job.error.as_ref().map(|e| json!({"message": e})),
        "model": req.get("model").cloned().unwrap_or(Value::Null),
        "prompt": req.get("prompt").cloned().unwrap_or(Value::Null),
        "duration_seconds": req.get("duration_seconds").cloned().unwrap_or(Value::Null),
        "actual_duration_seconds": req.get("actual_duration_seconds").cloned().unwrap_or(Value::Null),
        "fps": req.get("fps").cloned().unwrap_or(Value::Null),
        "frames": req.get("frames").cloned().unwrap_or(Value::Null),
        "width": req.get("width").cloned().unwrap_or(Value::Null),
        "height": req.get("height").cloned().unwrap_or(Value::Null),
        "created_at": job.created_at,
        "updated_at": job.updated_at,
    })
}

fn video_not_found(id: &str) -> Response {
    render_error(
        false,
        StatusCode::NOT_FOUND,
        "video_not_found",
        &format!("Video job `{id}` was not found."),
    )
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let request: VideoRequest = match serde_json::from_slice(&body) {
        Ok(req) => req,
        Err(e) => {
            return render_error(
                false,
                StatusCode::BAD_REQUEST,
                "invalid_request",
                &format!("Video request must be a JSON object: {e}"),
            )
        }
    };
    let normalized = match normalize_request(&request) {
        Ok(req) => req,
        Err(msg) => {
            return render_error(false, StatusCode::BAD_REQUEST, "invalid_request", &msg);
        }
    };
    let Some(base) = worker_base(&state, None) else {
        return render_error(
            false,
            StatusCode::SERVICE_UNAVAILABLE,
            "video_worker_not_configured",
            "Video generation is not configured. Set video_worker_url to a running video worker.",
        );
    };
    let request_key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_string);
    if let Some(key) = request_key.as_deref() {
        if let Some(existing) = state
            .job_ledger
            .list(None, None, 1000)
            .await
            .into_iter()
            .find(|j| j.kind == "video" && j.request_key.as_deref() == Some(key))
        {
            return Json(video_json(&existing)).into_response();
        }
    }
    let stored = serde_json::to_value(&normalized).unwrap_or(Value::Null);
    let job = state
        .job_ledger
        .start("video", None, stored, request_key)
        .await;
    state
        .video_worker_bases
        .lock()
        .unwrap()
        .insert(job.id.clone(), base.clone());
    let cancel = Arc::new(AtomicBool::new(false));
    state
        .video_cancels
        .lock()
        .unwrap()
        .insert(job.id.clone(), Arc::clone(&cancel));
    let queued = state
        .job_ledger
        .stage(&job.id, "queued", "Video job queued.", Some(0.0))
        .await
        .unwrap_or(job.clone());
    let task_state = Arc::clone(&state);
    let job_id = job.id.clone();
    tokio::spawn(async move {
        run_video_job(task_state, job_id, normalized, base, cancel).await;
    });
    Json(video_json(&queued)).into_response()
}

pub async fn status(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match state.job_ledger.get(&id).await {
        Some(job) if job.kind == "video" => Json(video_json(&job)).into_response(),
        _ => video_not_found(&id),
    }
}

pub async fn content(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    let Some(job) = state.job_ledger.get(&id).await.filter(|j| j.kind == "video") else {
        return video_not_found(&id);
    };
    if job.status != JobStatus::Succeeded {
        return render_error(
            false,
            StatusCode::CONFLICT,
            "video_not_ready",
            &format!("Video job `{id}` is not finished (status: {}).", status_for(&job)),
        );
    }
    let Some(base) = worker_base(&state, Some(&id)) else {
        return render_error(
            false,
            StatusCode::SERVICE_UNAVAILABLE,
            "video_worker_not_configured",
            "The video worker for this job is no longer configured.",
        );
    };
    let url = format!("{base}/v1/videos/{id}/content");
    let sent = state
        .http_client
        .get(&url)
        .timeout(Duration::from_secs(120))
        .send()
        .await;
    let resp = match sent {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            let code = r.status().as_u16();
            let text = r.text().await.unwrap_or_default();
            return render_error(
                false,
                StatusCode::BAD_GATEWAY,
                "worker_error",
                &format!("Video worker returned HTTP {code}: {text}"),
            );
        }
        Err(e) => {
            return render_error(
                false,
                StatusCode::BAD_GATEWAY,
                "connection_refused",
                &format!("Video worker is unreachable: {e}"),
            )
        }
    };
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("video/mp4")
        .to_string();
    let mut out = Response::builder()
        .status(StatusCode::OK)
        .body(Body::from_stream(resp.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
    if let Ok(value) = axum::http::HeaderValue::from_str(&content_type) {
        out.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    out
}

pub async fn cancel(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    let Some(job) = state.job_ledger.get(&id).await.filter(|j| j.kind == "video") else {
        return video_not_found(&id);
    };
    if job.status.is_terminal() {
        return Json(video_json(&job)).into_response();
    }
    if let Some(flag) = state.video_cancels.lock().unwrap().get(&id).cloned() {
        flag.store(true, Ordering::Relaxed);
    }
    if let Some(base) = worker_base(&state, Some(&id)) {
        let _ = state
            .http_client
            .delete(format!("{base}/v1/videos/{id}"))
            .timeout(Duration::from_secs(5))
            .send()
            .await;
    }
    let cancelled = state
        .job_ledger
        .finish(&id, JobStatus::Cancelled, None)
        .await
        .unwrap_or(job);
    Json(video_json(&cancelled)).into_response()
}

async fn run_video_job(
    state: Arc<AppState>,
    job_id: String,
    request: NormalizedVideoRequest,
    base: String,
    cancel: Arc<AtomicBool>,
) {
    let outcome: Result<(), (JobStatus, String)> = async {
        state
            .job_ledger
            .stage(&job_id, "submitting", "Submitting to the video worker.", Some(0.0))
            .await;
        if cancel.load(Ordering::Relaxed) {
            return Err((JobStatus::Cancelled, "cancelled".to_string()));
        }
        let payload = json!({
            "id": job_id,
            "model": request.model,
            "prompt": request.prompt,
            "duration_seconds": request.duration_seconds,
            "actual_duration_seconds": request.actual_duration_seconds,
            "fps": request.fps,
            "frames": request.frames,
            "width": request.width,
            "height": request.height,
            "steps": request.steps,
            "seed": request.seed,
        });
        let submitted = state
            .http_client
            .post(format!("{base}/v1/videos"))
            .timeout(Duration::from_secs(30))
            .json(&payload)
            .send()
            .await;
        match submitted {
            Ok(resp) if resp.status().is_success() => {}
            Ok(resp) => {
                let code = resp.status().as_u16();
                let text = resp.text().await.unwrap_or_default();
                return Err((JobStatus::Failed, format!("Video worker rejected the job (HTTP {code}): {text}")));
            }
            Err(e) => {
                return Err((JobStatus::Failed, format!("Video worker is unreachable: {e}")));
            }
        }
        let started = Instant::now();
        let mut last_stage = String::new();
        let mut last_progress: Option<f64> = None;
        let mut consecutive_errors = 0u32;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err((JobStatus::Cancelled, "cancelled".to_string()));
            }
            if started.elapsed() > Duration::from_secs(MAX_WAIT_SECONDS) {
                return Err((JobStatus::Failed, "Video generation timed out.".to_string()));
            }
            match state
                .http_client
                .get(format!("{base}/v1/videos/{job_id}"))
                .timeout(Duration::from_secs(10))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    consecutive_errors = 0;
                    let body: Value = resp.json().await.unwrap_or(Value::Null);
                    let status = body.get("status").and_then(Value::as_str).unwrap_or("running");
                    let stage = body.get("stage").and_then(Value::as_str).unwrap_or(status);
                    let progress = body.get("progress").and_then(Value::as_f64);
                    if last_stage != stage || progress != last_progress {
                        last_stage = stage.to_string();
                        last_progress = progress;
                        state
                            .job_ledger
                            .stage(
                                &job_id,
                                stage,
                                &format!("Video worker stage: {stage}."),
                                progress.map(|p| p.clamp(0.0, 1.0)),
                            )
                            .await;
                    }
                    match status {
                        "succeeded" | "completed" => return Ok(()),
                        "failed" | "error" => {
                            let message = body
                                .get("error")
                                .and_then(|e| {
                                    e.get("message")
                                        .and_then(Value::as_str)
                                        .or_else(|| e.as_str())
                                })
                                .unwrap_or("Video generation failed.")
                                .to_string();
                            return Err((JobStatus::Failed, message));
                        }
                        "cancelled" => {
                            return Err((JobStatus::Cancelled, "cancelled".to_string()));
                        }
                        _ => {}
                    }
                }
                Ok(resp) if resp.status() == StatusCode::NOT_FOUND => {
                    consecutive_errors += 1;
                }
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    let _ = resp.text().await;
                    consecutive_errors += 1;
                    if consecutive_errors >= 5 {
                        return Err((JobStatus::Failed, format!("Video worker returned HTTP {code}.")));
                    }
                }
                Err(_) => {
                    consecutive_errors += 1;
                    if consecutive_errors >= 5 {
                        return Err((JobStatus::Failed, "Video worker became unreachable.".to_string()));
                    }
                }
            }
            if consecutive_errors >= 5 {
                return Err((JobStatus::Failed, "Video worker did not report the job.".to_string()));
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    }
    .await;
    match outcome {
        Ok(()) => {
            state
                .job_ledger
                .finish(&job_id, JobStatus::Succeeded, None)
                .await;
        }
        Err((JobStatus::Cancelled, _)) => {
            state
                .job_ledger
                .finish(&job_id, JobStatus::Cancelled, None)
                .await;
        }
        Err((status, message)) => {
            state
                .job_ledger
                .finish(&job_id, status, Some(message))
                .await;
        }
    }
    state.video_cancels.lock().unwrap().remove(&job_id);
}

#[cfg(test)]
mod tests;
