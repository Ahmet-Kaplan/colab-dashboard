use super::*;
use crate::job_ledger::{JobRecord, JobStatus};
use crate::state::{AppState, ServiceStatus};
use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State as AxumState};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

type FakeMap = HashMap<(String, String), Vec<u8>>;

#[derive(Clone, Default)]
struct FakeFs {
    files: Arc<tokio::sync::Mutex<FakeMap>>,
}

async fn fake_list(
    AxumState(fs): AxumState<FakeFs>,
    Query(q): Query<HashMap<String, String>>,
) -> Json<serde_json::Value> {
    let root = q.get("root").cloned().unwrap_or_else(|| "workspace".into());
    let prefix = q.get("prefix").cloned().unwrap_or_default();
    let files = fs.files.lock().await;
    let entries: Vec<serde_json::Value> = files
        .iter()
        .filter(|((r, p), _)| *r == root && (prefix.is_empty() || p.starts_with(&prefix)))
        .map(|((_, p), bytes)| {
            json!({"path": p, "size": bytes.len(), "mtime": 1_700_000_000i64, "type": "file"})
        })
        .collect();
    Json(json!({"files": entries, "truncated": false}))
}

async fn fake_put(
    AxumState(fs): AxumState<FakeFs>,
    AxumPath(path): AxumPath<String>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !headers.contains_key("content-length") {
        return (
            StatusCode::LENGTH_REQUIRED,
            Json(json!({"error": {"code": "length_required", "message": "Content-Length required"}})),
        )
            .into_response();
    }
    if sanitize_relative_path(&path, true).is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"code": "path_invalid", "message": "path invalid"}})),
        )
            .into_response();
    }
    if path.contains("slow") {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let root = q.get("root").cloned().unwrap_or_else(|| "workspace".into());
    fs.files.lock().await.insert((root, path.clone()), body.to_vec());
    Json(json!({"path": path, "size": body.len()})).into_response()
}

async fn fake_get(
    AxumState(fs): AxumState<FakeFs>,
    AxumPath(path): AxumPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let root = q.get("root").cloned().unwrap_or_else(|| "workspace".into());
    match fs.files.lock().await.get(&(root, path)) {
        Some(bytes) => (
            StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "application/octet-stream")],
            bytes.clone(),
        )
            .into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"code": "file_not_found", "message": "file not found"}})),
        )
            .into_response(),
    }
}

async fn start_fake_worker() -> (FakeFs, u16, tokio::task::JoinHandle<()>) {
    let fs = FakeFs::default();
    let app = Router::new()
        .route("/files", get(fake_list))
        .route("/files/*path", get(fake_get).put(fake_put))
        .with_state(fs.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (fs, port, handle)
}

async fn set_running(state: &Arc<AppState>, service: ServiceId, port: u16) {
    let mut services = state.services.write().await;
    let rt = services.get_mut(&service).unwrap();
    rt.status = ServiceStatus::Running;
    rt.tunnel_connected = true;
    rt.local_port = port;
}

async fn wait_terminal(state: &Arc<AppState>, id: &str) -> JobRecord {
    for _ in 0..400 {
        if let Some(job) = state.job_ledger.get(id).await {
            if job.status.is_terminal() {
                return job;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("transfer did not finish");
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cd-files-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn paths_and_roots_are_validated() {
    assert!(sanitize_relative_path("../escape", false).is_err());
    assert!(sanitize_relative_path("/abs", false).is_err());
    assert!(sanitize_relative_path("a/../../b", false).is_err());
    assert!(sanitize_relative_path("a\\b", false).is_err());
    assert!(sanitize_relative_path(".hidden", true).is_err());
    assert!(sanitize_relative_path(".hidden", false).is_ok());
    assert_eq!(sanitize_relative_path("inputs/model.bin", true).unwrap(), "inputs/model.bin");
    assert_eq!(validate_vm_root("outputs").unwrap(), "outputs");
    assert_eq!(validate_vm_root("").unwrap(), "workspace");
    assert!(validate_vm_root("drive").is_err());
    assert!(sanitize_file_name("a/b").is_err());
    assert!(sanitize_file_name("ok.bin").is_ok());
}

#[test]
fn local_listing_returns_files_and_directories() {
    let dir = temp_dir("local-list");
    std::fs::write(dir.join("a.txt"), b"hello").unwrap();
    std::fs::create_dir(dir.join("sub")).unwrap();
    let listed = list_local_files(dir.to_string_lossy().as_ref()).unwrap();
    let names: Vec<&str> = listed.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["a.txt", "sub"]);
    assert_eq!(listed.entries[0].size, Some(5));
    assert_eq!(listed.entries[0].kind, "file");
    assert_eq!(listed.entries[1].kind, "dir");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn upload_and_download_roundtrip_with_fake_worker() {
    let (fs, port, handle) = start_fake_worker().await;
    let state = AppState::new(crate::config::AppConfig::default());
    set_running(&state, ServiceId::QwenVl, port).await;
    let dir = temp_dir("roundtrip");
    let local = dir.join("model.bin");
    std::fs::write(&local, b"weights-123").unwrap();

    let upload = TransferRequest {
        direction: "upload".into(),
        source_kind: "local".into(),
        source_path: local.to_string_lossy().to_string(),
        target_kind: "vm".into(),
        target_path: "inputs/model.bin".into(),
        service: Some("qwen_vl".into()),
        root: Some("workspace".into()),
        name: None,
        request_key: None,
    };
    let job = spawn_transfer(&state, upload.clone()).await.unwrap();
    let done = wait_terminal(&state, &job.id).await;
    assert_eq!(done.status, JobStatus::Succeeded, "{:?}", done.error);
    assert!(done.events.iter().any(|e| e.stage == "uploading"));
    assert_eq!(
        fs.files
            .lock()
            .await
            .get(&("workspace".to_string(), "inputs/model.bin".to_string()))
            .map(|v| v.as_slice()),
        Some(b"weights-123".as_slice())
    );

    // Idempotent request_key returns the same finished job without another transfer.
    let mut again = upload;
    again.request_key = Some("upload-key-1".into());
    let first = spawn_transfer(&state, again.clone()).await.unwrap();
    wait_terminal(&state, &first.id).await;
    let second = spawn_transfer(&state, again).await.unwrap();
    assert_eq!(first.id, second.id);

    // Worker file listing uses the shared endpoint shape.
    let listed = list_vm_files(&state, ServiceId::QwenVl, "workspace", "inputs/")
        .await
        .unwrap();
    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.entries[0].path, "inputs/model.bin");
    assert_eq!(listed.entries[0].size, Some(11));

    // Download back to a local directory (file name appended).
    fs.files.lock().await.insert(
        ("outputs".to_string(), "result.txt".to_string()),
        b"answer".to_vec(),
    );
    let out_dir = dir.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let download = TransferRequest {
        direction: "download".into(),
        source_kind: "vm".into(),
        source_path: "result.txt".into(),
        target_kind: "local".into(),
        target_path: out_dir.to_string_lossy().to_string(),
        service: Some("qwen_vl".into()),
        root: Some("outputs".into()),
        name: None,
        request_key: None,
    };
    let job = spawn_transfer(&state, download).await.unwrap();
    let done = wait_terminal(&state, &job.id).await;
    assert_eq!(done.status, JobStatus::Succeeded, "{:?}", done.error);
    assert_eq!(std::fs::read(out_dir.join("result.txt")).unwrap(), b"answer");
    let leftovers: Vec<_> = std::fs::read_dir(&out_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(leftovers, vec!["result.txt"]);

    handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn transfers_enforce_64mib_path_rules_cancel_and_retry() {
    let (fs, port, handle) = start_fake_worker().await;
    let state = AppState::new(crate::config::AppConfig::default());
    let dir = temp_dir("limits");
    let local = dir.join("small.bin");
    std::fs::write(&local, b"small").unwrap();

    // Traversal / malformed requests are rejected before spawning.
    let mut bad_target = TransferRequest {
        direction: "upload".into(),
        source_kind: "local".into(),
        source_path: local.to_string_lossy().to_string(),
        target_kind: "vm".into(),
        target_path: "../escape".into(),
        service: Some("qwen_vl".into()),
        root: Some("workspace".into()),
        name: None,
        request_key: None,
    };
    assert!(spawn_transfer(&state, bad_target.clone()).await.is_err());
    bad_target.target_path = "inputs/ok.bin".into();
    bad_target.source_kind = "vm".into();
    bad_target.source_path = "../secret".into();
    assert!(spawn_transfer(&state, bad_target).await.is_err());

    // > 64 MiB local upload fails with the Drive suggestion.
    let big = dir.join("big.bin");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(MAX_WORKER_UPLOAD_BYTES + 1).unwrap();
    drop(f);
    set_running(&state, ServiceId::QwenVl, port).await;
    let big_req = TransferRequest {
        direction: "upload".into(),
        source_kind: "local".into(),
        source_path: big.to_string_lossy().to_string(),
        target_kind: "vm".into(),
        target_path: "inputs/big.bin".into(),
        service: Some("qwen_vl".into()),
        root: Some("workspace".into()),
        name: None,
        request_key: None,
    };
    let job = spawn_transfer(&state, big_req).await.unwrap();
    let done = wait_terminal(&state, &job.id).await;
    assert_eq!(done.status, JobStatus::Failed);
    assert!(done.error.unwrap_or_default().contains("64 MiB"));

    // Cancel marks the transfer cancelled and leaves no stored file.
    let slow = TransferRequest {
        direction: "upload".into(),
        source_kind: "local".into(),
        source_path: local.to_string_lossy().to_string(),
        target_kind: "vm".into(),
        target_path: "inputs/slow.bin".into(),
        service: Some("qwen_vl".into()),
        root: Some("workspace".into()),
        name: None,
        request_key: None,
    };
    let job = spawn_transfer(&state, slow).await.unwrap();
    let cancelled = cancel_transfer(&state, &job.id).await.unwrap();
    assert_eq!(cancelled.status, JobStatus::Cancelled);
    let done = wait_terminal(&state, &job.id).await;
    assert_eq!(done.status, JobStatus::Cancelled);
    assert!(!fs
        .files
        .lock()
        .await
        .contains_key(&("workspace".to_string(), "inputs/slow.bin".to_string())));

    // Failed transfer (service not running) can be retried after the worker starts.
    let state2 = AppState::new(crate::config::AppConfig::default());
    let req = TransferRequest {
        direction: "upload".into(),
        source_kind: "local".into(),
        source_path: local.to_string_lossy().to_string(),
        target_kind: "vm".into(),
        target_path: "inputs/retry.bin".into(),
        service: Some("qwen_vl".into()),
        root: Some("workspace".into()),
        name: None,
        request_key: None,
    };
    let job = spawn_transfer(&state2, req).await.unwrap();
    let failed = wait_terminal(&state2, &job.id).await;
    assert_eq!(failed.status, JobStatus::Failed);
    set_running(&state2, ServiceId::QwenVl, port).await;
    let retried = crate::commands::retry_job_inner(&state2, failed.id.clone())
        .await
        .unwrap();
    assert_eq!(retried.retry_of.as_deref(), Some(failed.id.as_str()));
    let done = wait_terminal(&state2, &retried.id).await;
    assert_eq!(done.status, JobStatus::Succeeded, "{:?}", done.error);
    assert_eq!(
        fs.files
            .lock()
            .await
            .get(&("workspace".to_string(), "inputs/retry.bin".to_string()))
            .map(|v| v.as_slice()),
        Some(b"small".as_slice())
    );

    handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
