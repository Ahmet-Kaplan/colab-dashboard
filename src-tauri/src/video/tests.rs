use super::*;
use crate::api::build_router;
use crate::config::AppConfig;
use crate::state::AppState;
use axum::extract::Path as AxumPath;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct FakeJobs {
    jobs: Arc<Mutex<HashMap<String, serde_json::Value>>>,
}

async fn fake_create(
    axum::extract::State(fake): axum::extract::State<FakeJobs>,
    axum::Extension(counters): axum::Extension<Arc<Counters>>,
    Json(payload): Json<serde_json::Value>,
) -> Json<serde_json::Value> {
    counters.posts.fetch_add(1, AtomicOrdering::Relaxed);
    let id = payload
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("missing-id")
        .to_string();
    let prompt = payload
        .get("prompt")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let job = json!({
        "id": id,
        "prompt": prompt,
        "status": "queued",
        "polls": 0,
    });
    fake.jobs.lock().unwrap().insert(id, job.clone());
    Json(job)
}

async fn fake_status(
    axum::extract::State(fake): axum::extract::State<FakeJobs>,
    AxumPath(id): AxumPath<String>,
) -> Json<serde_json::Value> {
    let mut jobs = fake.jobs.lock().unwrap();
    let Some(job) = jobs.get_mut(&id) else {
        return Json(json!({"error": {"message": "not found"}}));
    };
    let prompt = job["prompt"].as_str().unwrap_or("").to_string();
    let polls = job["polls"].as_u64().unwrap_or(0) + 1;
    job["polls"] = json!(polls);
    if prompt.contains("fail") {
        return Json(json!({
            "id": id,
            "status": "failed",
            "stage": "failed",
            "progress": 0.2,
            "error": {"message": "boom"},
        }));
    }
    if prompt.contains("stuck") {
        return Json(json!({
            "id": id,
            "status": "running",
            "stage": "generating",
            "progress": 0.5,
        }));
    }
    let (status, stage, progress) = match polls {
        0 | 1 => ("queued", "queued", 0.0),
        2 | 3 => ("running", "generating", 0.5),
        _ => ("succeeded", "finished", 1.0),
    };
    Json(json!({
        "id": id,
        "status": status,
        "stage": stage,
        "progress": progress,
    }))
}

async fn fake_delete(
    axum::extract::State(fake): axum::extract::State<FakeJobs>,
    axum::Extension(counters): axum::Extension<Arc<Counters>>,
    AxumPath(id): AxumPath<String>,
) -> Json<serde_json::Value> {
    counters.deletes.fetch_add(1, AtomicOrdering::Relaxed);
    if let Some(job) = fake.jobs.lock().unwrap().get_mut(&id) {
        job["status"] = json!("cancelled");
        job["stage"] = json!("cancelled");
        return Json(json!({"id": id, "status": "cancelled"}));
    }
    Json(json!({"error": {"message": "not found"}}))
}

async fn fake_content(AxumPath(_id): AxumPath<String>) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "video/mp4")
        .body(Body::from("FAKEMP4DATA"))
        .unwrap()
}

#[derive(Default)]
struct Counters {
    posts: AtomicUsize,
    deletes: AtomicUsize,
}

async fn start_fake_worker() -> (FakeJobs, Arc<Counters>, u16, tokio::task::JoinHandle<()>) {
    let fake = FakeJobs::default();
    let counters = Arc::new(Counters::default());
    let app = Router::new()
        .route("/v1/videos", post(fake_create))
        .route(
            "/v1/videos/:id",
            get(fake_status).delete(fake_delete),
        )
        .route("/v1/videos/:id/content", get(fake_content))
        .with_state(fake.clone())
        .layer(axum::Extension(counters.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (fake, counters, port, handle)
}

async fn start_gateway(worker: Option<String>) -> (Arc<AppState>, u16, tokio::task::JoinHandle<()>) {
    let cfg = AppConfig {
        api_key: Some("router-key-for-test".to_string()),
        auto_wake: false,
        video_worker_url: worker,
        ..Default::default()
    };
    let state = AppState::new(cfg);
    let app = build_router(Arc::clone(&state));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (state, port, handle)
}

#[tokio::test]
async fn video_job_lifecycle_frame_alignment_idempotency_and_content() {
    let (fake, counters, worker_port, worker_handle) = start_fake_worker().await;
    let (state, port, gw_handle) = start_gateway(Some(format!("http://127.0.0.1:{worker_port}"))).await;
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/openai/v1/videos");

    let payload = json!({
        "model": "video-test",
        "prompt": "sunrise over mountains",
        "duration_seconds": 2.2,
        "fps": 24,
        "width": 512,
        "height": 320
    });
    let created: Value = client
        .post(&url)
        .bearer_auth("router-key-for-test")
        .header("Idempotency-Key", "video-key-1")
        .json(&payload)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["object"], "video");
    assert_eq!(created["duration_seconds"], 2.2);
    assert_eq!(created["frames"], 53);
    let actual = created["actual_duration_seconds"].as_f64().unwrap();
    assert!((actual - 53.0 / 24.0).abs() < 1e-9, "{actual}");
    assert!("queued" == created["status"] || "running" == created["status"]);

    // Same Idempotency-Key returns the same job and does not submit twice.
    let again: Value = client
        .post(&url)
        .bearer_auth("router-key-for-test")
        .header("Idempotency-Key", "video-key-1")
        .json(&payload)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(again["id"], id);
    assert_eq!(counters.posts.load(AtomicOrdering::Relaxed), 1);

    // Poll until succeeded.
    let mut final_status = String::new();
    for _ in 0..100 {
        let status: Value = client
            .get(format!("{url}/{id}"))
            .bearer_auth("router-key-for-test")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        final_status = status["status"].as_str().unwrap_or("").to_string();
        if final_status == "succeeded" || final_status == "failed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(final_status, "succeeded");

    let content = client
        .get(format!("{url}/{id}/content"))
        .bearer_auth("router-key-for-test")
        .send()
        .await
        .unwrap();
    assert_eq!(content.status(), StatusCode::OK);
    assert!(content
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("video/mp4")));
    assert_eq!(content.bytes().await.unwrap().as_ref(), b"FAKEMP4DATA");

    let ledger_job = state.job_ledger.get(&id).await.unwrap();
    assert_eq!(ledger_job.kind, "video");
    assert!(ledger_job.events.iter().any(|e| e.stage == "queued"));
    assert!(ledger_job.events.iter().any(|e| e.stage == "submitting"));
    // Worker stored the normalized request.
    let stored = fake.jobs.lock().unwrap().get(&id).unwrap().clone();
    assert_eq!(stored["prompt"], "sunrise over mountains");

    gw_handle.abort();
    worker_handle.abort();
}

#[tokio::test]
async fn video_failure_cancel_and_validation_paths() {
    let (fake, counters, worker_port, worker_handle) = start_fake_worker().await;
    let (state, port, gw_handle) = start_gateway(Some(format!("http://127.0.0.1:{worker_port}"))).await;
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/openai/v1/videos");

    // Validation and auth.
    let unauth = client.post(&url).json(&json!({"prompt": "x"})).send().await.unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    let empty_prompt = client
        .post(&url)
        .bearer_auth("router-key-for-test")
        .json(&json!({"prompt": "   "}))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_prompt.status(), StatusCode::BAD_REQUEST);
    let bad_duration = client
        .post(&url)
        .bearer_auth("router-key-for-test")
        .json(&json!({"prompt": "x", "duration_seconds": 0.5}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_duration.status(), StatusCode::BAD_REQUEST);
    let unknown = client
        .get(format!("{url}/does-not-exist"))
        .bearer_auth("router-key-for-test")
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    let unknown_json: Value = unknown.json().await.unwrap();
    assert_eq!(unknown_json["error"]["code"], "video_not_found");

    // Worker failure is mirrored with its error message.
    let failed: Value = client
        .post(&url)
        .bearer_auth("router-key-for-test")
        .json(&json!({"prompt": "please fail"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let failed_id = failed["id"].as_str().unwrap().to_string();
    let mut failed_status = String::new();
    for _ in 0..100 {
        let status: Value = client
            .get(format!("{url}/{failed_id}"))
            .bearer_auth("router-key-for-test")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        failed_status = status["status"].as_str().unwrap_or("").to_string();
        if failed_status == "failed" {
            assert_eq!(status["error"]["message"], "boom");
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(failed_status, "failed");
    let not_ready = client
        .get(format!("{url}/{failed_id}/content"))
        .bearer_auth("router-key-for-test")
        .send()
        .await
        .unwrap();
    assert_eq!(not_ready.status(), StatusCode::CONFLICT);
    let not_ready_json: Value = not_ready.json().await.unwrap();
    assert_eq!(not_ready_json["error"]["code"], "video_not_ready");

    // Cancel a running job: DELETE cancels locally and notifies the worker.
    let slow: Value = client
        .post(&url)
        .bearer_auth("router-key-for-test")
        .json(&json!({"prompt": "stuck job"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let slow_id = slow["id"].as_str().unwrap().to_string();
    let mut running = false;
    for _ in 0..50 {
        let status: Value = client
            .get(format!("{url}/{slow_id}"))
            .bearer_auth("router-key-for-test")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if status["status"] == "running" {
            running = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(running, "stuck job never reached running");
    let cancelled: Value = client
        .delete(format!("{url}/{slow_id}"))
        .bearer_auth("router-key-for-test")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancelled["status"], "cancelled");
    assert!(counters.deletes.load(AtomicOrdering::Relaxed) >= 1);
    let after: Value = client
        .get(format!("{url}/{slow_id}"))
        .bearer_auth("router-key-for-test")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after["status"], "cancelled");
    assert!(fake.jobs.lock().unwrap().contains_key(&slow_id));
    let stored = state.job_ledger.get(&slow_id).await.unwrap();
    assert_eq!(stored.status, JobStatus::Cancelled);

    gw_handle.abort();
    worker_handle.abort();

    // Worker not configured -> 503 with a clear code.
    let (_state2, port2, gw2) = start_gateway(None).await;
    let resp = client
        .post(format!("http://127.0.0.1:{port2}/openai/v1/videos"))
        .bearer_auth("router-key-for-test")
        .json(&json!({"prompt": "x"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "video_worker_not_configured");
    gw2.abort();
}

#[tokio::test]
async fn video_worker_unreachable_fails_the_job() {
    let dead = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_port = dead.local_addr().unwrap().port();
    drop(dead);
    let (_state, port, gw) = start_gateway(Some(format!("http://127.0.0.1:{dead_port}"))).await;
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/openai/v1/videos");
    let created: Value = client
        .post(&url)
        .bearer_auth("router-key-for-test")
        .json(&json!({"prompt": "unreachable"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = created["id"].as_str().unwrap().to_string();
    let mut final_status = created["status"].as_str().unwrap_or("").to_string();
    let mut error = String::new();
    for _ in 0..100 {
        let status: Value = client
            .get(format!("{url}/{id}"))
            .bearer_auth("router-key-for-test")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        final_status = status["status"].as_str().unwrap_or("").to_string();
        if final_status == "failed" {
            error = status["error"]["message"].as_str().unwrap_or("").to_string();
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(final_status, "failed");
    assert!(error.contains("unreachable"), "{error}");
    gw.abort();
}
