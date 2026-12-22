//! File transfer jobs recorded in the CDX-1 ledger (`kind = "transfer"`).

use super::{
    encode_path_segments, sanitize_file_name, sanitize_relative_path, validate_vm_root,
    worker_files_base, worker_port, worker_request, MAX_WORKER_UPLOAD_BYTES,
};
use crate::config::ServiceId;
use crate::job_ledger::{JobRecord, JobStatus};
use crate::state::AppState;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TransferRequest {
    /// `upload` (into a VM) or `download` (out of a VM / Drive).
    pub direction: String,
    /// `local`, `vm` or `drive`.
    pub source_kind: String,
    pub source_path: String,
    /// `local`, `vm` or `drive`.
    pub target_kind: String,
    pub target_path: String,
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub request_key: Option<String>,
}

enum TransferError {
    Cancelled,
    Failed(String),
}

impl From<String> for TransferError {
    fn from(value: String) -> Self {
        TransferError::Failed(value)
    }
}

fn cancelled(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Relaxed)
}

fn ensure_not_cancelled(cancel: &AtomicBool) -> Result<(), TransferError> {
    if cancelled(cancel) {
        Err(TransferError::Cancelled)
    } else {
        Ok(())
    }
}

struct ValidatedTransfer {
    service: Option<ServiceId>,
    root: Option<String>,
    source_path: String,
    target_path: String,
    name: Option<String>,
}

fn validate_transfer(request: &TransferRequest) -> Result<ValidatedTransfer, String> {
    let direction = request.direction.trim();
    let source_kind = request.source_kind.trim();
    let target_kind = request.target_kind.trim();
    let combination = (direction, source_kind, target_kind);
    let allowed = matches!(
        combination,
        ("upload", "local", "vm")
            | ("upload", "drive", "vm")
            | ("download", "vm", "local")
            | ("download", "vm", "drive")
            | ("download", "drive", "local")
    );
    if !allowed {
        return Err(format!(
            "Unsupported transfer: {direction} from {source_kind} to {target_kind}."
        ));
    }
    let mut service = None;
    let mut root = None;
    let mut source_path = request.source_path.trim().to_string();
    let mut target_path = request.target_path.trim().to_string();
    if source_kind == "vm" || target_kind == "vm" {
        let raw_service = request
            .service
            .as_deref()
            .ok_or_else(|| "A service is required for VM transfers.".to_string())?;
        service = Some(super::parse_service(raw_service)?);
        root = Some(validate_vm_root(request.root.as_deref().unwrap_or("workspace"))?);
    }
    if source_kind == "local" && source_path.is_empty() {
        return Err("A local source path is required.".to_string());
    }
    if target_kind == "local" && target_path.is_empty() {
        return Err("A local destination path is required.".to_string());
    }
    if source_kind == "drive" {
        source_path = source_path.trim_matches('/').to_string();
        if source_path.is_empty() {
            return Err("A Drive source path is required.".to_string());
        }
    }
    if target_kind == "drive" {
        target_path = target_path.trim_matches('/').to_string();
    }
    if source_kind == "vm" {
        source_path = sanitize_relative_path(&source_path, false)?;
    }
    if target_kind == "vm" {
        target_path = sanitize_relative_path(&target_path, true)?;
    }
    let name = match request.name.as_deref() {
        Some(n) if !n.trim().is_empty() => Some(sanitize_file_name(n)?),
        _ => None,
    };
    if direction == "upload" && target_kind == "vm" && target_path.is_empty() {
        return Err("A VM destination path is required.".to_string());
    }
    Ok(ValidatedTransfer {
        service,
        root,
        source_path,
        target_path,
        name,
    })
}

fn spawn_progress(
    state: &Arc<AppState>,
    job_id: &str,
    counter: Arc<AtomicU64>,
    total: Option<u64>,
    stage: &'static str,
    verb: &'static str,
) -> tokio::task::JoinHandle<()> {
    let state = Arc::clone(state);
    let job_id = job_id.to_string();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis(500));
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let done = counter.load(Ordering::Relaxed);
            let progress = total.and_then(|t| {
                if t == 0 {
                    None
                } else {
                    Some((done as f64 / t as f64).clamp(0.0, 1.0))
                }
            });
            let message = match total {
                Some(t) => format!("{verb} {done} of {t} bytes."),
                None => format!("{verb} {done} bytes."),
            };
            state
                .job_ledger
                .stage(&job_id, stage, &message, progress)
                .await;
            if total.is_some_and(|t| done >= t && t > 0) {
                break;
            }
        }
    })
}

fn io_error(message: impl Into<String>) -> TransferError {
    TransferError::Failed(message.into())
}

async fn read_local_metadata(path: &str, for_upload: bool) -> Result<std::fs::Metadata, TransferError> {
    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|e| TransferError::Failed(format!("Cannot read local file `{path}`: {e}")))?;
    if !meta.is_file() {
        return Err(TransferError::Failed("Only regular files can be transferred.".to_string()));
    }
    if for_upload && meta.len() > MAX_WORKER_UPLOAD_BYTES {
        return Err(TransferError::Failed(
            "Files larger than 64 MiB cannot be uploaded over the worker HTTP API. Upload them to Google Drive and mount Drive on the VM instead.".to_string(),
        ));
    }
    Ok(meta)
}

async fn local_file_stream(
    path: String,
    cancel: Arc<AtomicBool>,
    counter: Arc<AtomicU64>,
) -> Result<impl futures_util::Stream<Item = Result<bytes::Bytes, std::io::Error>>, TransferError> {
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|e| TransferError::Failed(format!("Cannot open local file `{path}`: {e}")))?;
    struct St {
        file: tokio::fs::File,
        buf: Vec<u8>,
        cancel: Arc<AtomicBool>,
        counter: Arc<AtomicU64>,
    }
    let st = St {
        file,
        buf: vec![0u8; 64 * 1024],
        cancel,
        counter,
    };
    Ok(futures_util::stream::unfold(
        st,
        |mut st| async move {
            if st.cancel.load(Ordering::Relaxed) {
                return Some((
                    Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "transfer cancelled",
                    )),
                    st,
                ));
            }
            match st.file.read(&mut st.buf).await {
                Ok(0) => None,
                Ok(n) => {
                    st.counter.fetch_add(n as u64, Ordering::Relaxed);
                    Some((Ok(bytes::Bytes::copy_from_slice(&st.buf[..n])), st))
                }
                Err(e) => Some((Err(e), st)),
            }
        },
    ))
}

struct VmPutTarget<'a> {
    service: ServiceId,
    root: &'a str,
    path: &'a str,
}

async fn put_to_vm(
    state: &Arc<AppState>,
    target: VmPutTarget<'_>,
    total: u64,
    body_stream: impl futures_util::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send + 'static,
    cancel: Arc<AtomicBool>,
    handle: tokio::task::JoinHandle<()>,
) -> Result<(), TransferError> {
    let port = match worker_port(state, target.service).await {
        Ok(p) => p,
        Err(e) => {
            handle.abort();
            return Err(TransferError::Failed(e));
        }
    };
    let url = format!(
        "{}/{}",
        worker_files_base(port, target.service),
        encode_path_segments(target.path)
    );
    let builder = state
        .http_client
        .put(&url)
        .query(&[("root", target.root)])
        .header(reqwest::header::CONTENT_LENGTH, total.to_string())
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body(reqwest::Body::wrap_stream(body_stream))
        .timeout(Duration::from_secs(900));
    let sent = worker_request(state, builder, target.service).send().await;
    handle.abort();
    if cancelled(&cancel) {
        return Err(TransferError::Cancelled);
    }
    let resp = match sent {
        Ok(r) => r,
        Err(e) => {
            return Err(TransferError::Failed(format!(
                "Upload to `{}` failed: {e}",
                target.service
            )))
        }
    };
    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    let text = resp.text().await.unwrap_or_default();
    let body: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    let message = body
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("Worker rejected the upload (HTTP {status}): {text}"));
    Err(TransferError::Failed(message))
}

async fn upload_local_to_vm(
    state: &Arc<AppState>,
    job_id: &str,
    service: ServiceId,
    root: &str,
    source_path: &str,
    target_path: &str,
    cancel: Arc<AtomicBool>,
) -> Result<(), TransferError> {
    let meta = read_local_metadata(source_path, true).await?;
    let total = meta.len();
    let counter = Arc::new(AtomicU64::new(0));
    let handle = spawn_progress(state, job_id, Arc::clone(&counter), Some(total), "uploading", "Uploading");
    let stream = local_file_stream(source_path.to_string(), Arc::clone(&cancel), Arc::clone(&counter)).await?;
    put_to_vm(
        state,
        VmPutTarget {
            service,
            root,
            path: target_path,
        },
        total,
        stream,
        cancel,
        handle,
    )
    .await
}

async fn upload_drive_to_vm(
    state: &Arc<AppState>,
    job_id: &str,
    service: ServiceId,
    root: &str,
    source_path: &str,
    target_path: &str,
    cancel: Arc<AtomicBool>,
) -> Result<(), TransferError> {
    let (_, size, response) = crate::colab::open_download(state, source_path)
        .await
        .map_err(TransferError::Failed)?;
    let total = size.or_else(|| response.content_length());
    if total.is_some_and(|t| t > MAX_WORKER_UPLOAD_BYTES) {
        return Err(TransferError::Failed(
            "Files larger than 64 MiB cannot be uploaded over the worker HTTP API. Use the Drive mount on the VM instead.".to_string(),
        ));
    }
    if let Some(t) = total {
        let counter = Arc::new(AtomicU64::new(0));
        let handle = spawn_progress(state, job_id, Arc::clone(&counter), Some(t), "uploading", "Uploading");
        let cancel_stream = Arc::clone(&cancel);
        let counter_stream = Arc::clone(&counter);
        let stream = response.bytes_stream().map(move |item| {
            if cancel_stream.load(Ordering::Relaxed) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "transfer cancelled",
                ));
            }
            match item {
                Ok(chunk) => {
                    counter_stream.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                    Ok(chunk)
                }
                Err(e) => Err(std::io::Error::other(e.to_string())),
            }
        });
        return put_to_vm(
            state,
            VmPutTarget {
                service,
                root,
                path: target_path,
            },
            t,
            stream,
            cancel,
            handle,
        )
        .await;
    }
    // Unknown size: stage to a temp file so the PUT can send Content-Length.
    let tmp = temp_download_path(job_id);
    let stream = Box::pin(response.bytes_stream().map(|r| r.map_err(|e| e.to_string())));
    write_stream_to_file(stream, &tmp, None, &cancel, state, job_id, "downloading").await?;
    let res = upload_local_to_vm(
        state,
        job_id,
        service,
        root,
        tmp.to_string_lossy().as_ref(),
        target_path,
        cancel,
    )
    .await;
    let _ = tokio::fs::remove_file(&tmp).await;
    res
}

fn temp_download_path(job_id: &str) -> PathBuf {
    std::env::temp_dir().join(format!("colab-dashboard-transfer-{job_id}.part"))
}

async fn write_stream_to_file(
    mut stream: futures_util::stream::BoxStream<'static, Result<bytes::Bytes, String>>,
    target: &Path,
    total: Option<u64>,
    cancel: &Arc<AtomicBool>,
    state: &Arc<AppState>,
    job_id: &str,
    stage: &str,
) -> Result<u64, TransferError> {
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| io_error(format!("Cannot create destination directory: {e}")))?;
    }
    let part = target.with_file_name(format!(
        ".{}.part-{}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download"),
        uuid::Uuid::new_v4().simple()
    ));
    let mut file = tokio::fs::File::create(&part)
        .await
        .map_err(|e| io_error(format!("Cannot create destination file: {e}")))?;
    let mut written = 0u64;
    let mut last_report = std::time::Instant::now();
    let result: Result<(), TransferError> = async {
        while let Some(item) = stream.next().await {
            ensure_not_cancelled(cancel)?;
            let chunk = item.map_err(|e| io_error(format!("Download failed: {e}")))?;
            file.write_all(&chunk)
                .await
                .map_err(|e| io_error(format!("Cannot write destination file: {e}")))?;
            written += chunk.len() as u64;
            if last_report.elapsed() >= Duration::from_millis(500) {
                last_report = std::time::Instant::now();
                let progress = total.and_then(|t| {
                    if t == 0 {
                        None
                    } else {
                        Some((written as f64 / t as f64).clamp(0.0, 1.0))
                    }
                });
                let message = match total {
                    Some(t) => format!("Downloaded {written} of {t} bytes."),
                    None => format!("Downloaded {written} bytes."),
                };
                state
                    .job_ledger
                    .stage(job_id, stage, &message, progress)
                    .await;
            }
        }
        file.flush()
            .await
            .map_err(|e| io_error(format!("Cannot flush destination file: {e}")))?;
        file.sync_all()
            .await
            .map_err(|e| io_error(format!("Cannot sync destination file: {e}")))?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(err) = result {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(err);
    }
    if cancelled(cancel) {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(TransferError::Cancelled);
    }
    if tokio::fs::rename(&part, target).await.is_err() {
        let _ = tokio::fs::remove_file(target).await;
        if let Err(e) = tokio::fs::rename(&part, target).await {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(io_error(format!("Cannot finalize destination file: {e}")));
        }
    }
    Ok(written)
}

fn local_target_path(raw: &str, fallback_name: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("A local destination path is required.".to_string());
    }
    let as_path = PathBuf::from(trimmed);
    if trimmed.ends_with('/') || trimmed.ends_with('\\') || as_path.is_dir() {
        let name = sanitize_file_name(fallback_name)?;
        Ok(as_path.join(name))
    } else {
        if let Some(name) = as_path.file_name().and_then(|n| n.to_str()) {
            sanitize_file_name(name)?;
        }
        Ok(as_path)
    }
}

fn filename_from_rel(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

async fn download_vm_stream(
    state: &Arc<AppState>,
    service: ServiceId,
    root: &str,
    source_path: &str,
) -> Result<reqwest::Response, TransferError> {
    let port = worker_port(state, service).await?;
    let url = format!(
        "{}/{}",
        worker_files_base(port, service),
        encode_path_segments(source_path)
    );
    let builder = state
        .http_client
        .get(&url)
        .query(&[("root", root)])
        .timeout(Duration::from_secs(900));
    let resp = worker_request(state, builder, service)
        .send()
        .await
        .map_err(|e| io_error(format!("Download from `{service}` failed: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        let body: serde_json::Value = resp.json().await.unwrap_or(serde_json::Value::Null);
        let message = body
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
            .unwrap_or("Worker rejected the download.");
        return Err(io_error(message.to_string()));
    }
    Ok(resp)
}

async fn download_vm_to_local(
    state: &Arc<AppState>,
    job_id: &str,
    service: ServiceId,
    root: &str,
    source_path: &str,
    target_path: &str,
    cancel: Arc<AtomicBool>,
) -> Result<(), TransferError> {
    let response = download_vm_stream(state, service, root, source_path).await?;
    let total = response.content_length();
    let target = local_target_path(target_path, &filename_from_rel(source_path))
        .map_err(TransferError::Failed)?;
    let stream = Box::pin(response.bytes_stream().map(|r| r.map_err(|e| e.to_string())));
    write_stream_to_file(stream, &target, total, &cancel, state, job_id, "downloading")
        .await?;
    Ok(())
}

async fn download_drive_to_local(
    state: &Arc<AppState>,
    job_id: &str,
    source_path: &str,
    target_path: &str,
    cancel: Arc<AtomicBool>,
) -> Result<(), TransferError> {
    let (name, size, response) = crate::colab::open_download(state, source_path)
        .await
        .map_err(TransferError::Failed)?;
    let total = size.or_else(|| response.content_length());
    let target = local_target_path(target_path, &name).map_err(TransferError::Failed)?;
    let stream = Box::pin(response.bytes_stream().map(|r| r.map_err(|e| e.to_string())));
    write_stream_to_file(stream, &target, total, &cancel, state, job_id, "downloading")
        .await?;
    Ok(())
}

struct VmSource<'a> {
    service: ServiceId,
    root: &'a str,
    path: &'a str,
}

async fn download_vm_to_drive(
    state: &Arc<AppState>,
    job_id: &str,
    source: VmSource<'_>,
    target_folder: &str,
    explicit_name: Option<&str>,
    cancel: Arc<AtomicBool>,
) -> Result<(), TransferError> {
    let response = download_vm_stream(state, source.service, source.root, source.path).await?;
    let total = response.content_length();
    let name = match explicit_name {
        Some(n) => sanitize_file_name(n)?,
        None => sanitize_file_name(&filename_from_rel(source.path))?,
    };
    let tmp = temp_download_path(job_id);
    let stream = Box::pin(response.bytes_stream().map(|r| r.map_err(|e| e.to_string())));
    write_stream_to_file(stream, &tmp, total, &cancel, state, job_id, "downloading").await?;
    ensure_not_cancelled(&cancel)?;
    state
        .job_ledger
        .stage(job_id, "uploading_drive", &format!("Uploading {name} to Google Drive."), None)
        .await;
    let folder = if target_folder.trim().is_empty() {
        None
    } else {
        Some(target_folder.trim())
    };
    let result = crate::colab::upload_local_file(state, folder, &name, &tmp).await;
    let _ = tokio::fs::remove_file(&tmp).await;
    result.map_err(TransferError::Failed)
}

async fn run_transfer(
    state: &Arc<AppState>,
    job_id: &str,
    request: &TransferRequest,
    validated: &ValidatedTransfer,
    cancel: Arc<AtomicBool>,
) -> Result<(), TransferError> {
    state
        .job_ledger
        .stage(job_id, "preparing", "Preparing the transfer.", None)
        .await;
    ensure_not_cancelled(&cancel)?;
    let direction = request.direction.trim();
    let source_kind = request.source_kind.trim();
    let target_kind = request.target_kind.trim();
    match (direction, source_kind, target_kind) {
        ("upload", "local", "vm") => {
            let service = validated.service.ok_or_else(|| io_error("Missing service"))?;
            state
                .job_ledger
                .stage(job_id, "uploading", "Uploading to the VM.", Some(0.0))
                .await;
            upload_local_to_vm(
                state,
                job_id,
                service,
                validated.root.as_deref().unwrap_or("workspace"),
                &validated.source_path,
                &validated.target_path,
                cancel,
            )
            .await
        }
        ("upload", "drive", "vm") => {
            let service = validated.service.ok_or_else(|| io_error("Missing service"))?;
            state
                .job_ledger
                .stage(job_id, "uploading", "Uploading from Drive to the VM.", Some(0.0))
                .await;
            upload_drive_to_vm(
                state,
                job_id,
                service,
                validated.root.as_deref().unwrap_or("workspace"),
                &validated.source_path,
                &validated.target_path,
                cancel,
            )
            .await
        }
        ("download", "vm", "local") => {
            let service = validated.service.ok_or_else(|| io_error("Missing service"))?;
            state
                .job_ledger
                .stage(job_id, "downloading", "Downloading from the VM.", Some(0.0))
                .await;
            download_vm_to_local(
                state,
                job_id,
                service,
                validated.root.as_deref().unwrap_or("workspace"),
                &validated.source_path,
                &validated.target_path,
                cancel,
            )
            .await
        }
        ("download", "vm", "drive") => {
            let service = validated.service.ok_or_else(|| io_error("Missing service"))?;
            state
                .job_ledger
                .stage(job_id, "downloading", "Downloading from the VM.", Some(0.0))
                .await;
            download_vm_to_drive(
                state,
                job_id,
                VmSource {
                    service,
                    root: validated.root.as_deref().unwrap_or("workspace"),
                    path: &validated.source_path,
                },
                &validated.target_path,
                validated.name.as_deref(),
                cancel,
            )
            .await
        }
        ("download", "drive", "local") => {
            state
                .job_ledger
                .stage(job_id, "downloading", "Downloading from Drive.", Some(0.0))
                .await;
            download_drive_to_local(state, job_id, &validated.source_path, &validated.target_path, cancel)
                .await
        }
        _ => Err(io_error("Unsupported transfer.")),
    }
}

/// Starts a transfer job and spawns the work. With a `request_key`, an existing matching job is
/// returned instead of starting a second transfer.
pub async fn spawn_transfer(
    state: &Arc<AppState>,
    request: TransferRequest,
) -> Result<JobRecord, String> {
    let validated = validate_transfer(&request)?;
    if let Some(key) = request.request_key.as_deref().filter(|k| !k.trim().is_empty()) {
        if let Some(existing) = state
            .job_ledger
            .list(None, None, 1000)
            .await
            .into_iter()
            .find(|j| j.kind == "transfer" && j.request_key.as_deref() == Some(key))
        {
            return Ok(existing);
        }
    }
    let service_name = validated.service.map(|s| s.as_str().to_string());
    let request_value = serde_json::to_value(&request).unwrap_or(serde_json::Value::Null);
    let job = state
        .job_ledger
        .start("transfer", service_name.as_deref(), request_value, request.request_key.clone())
        .await;
    let cancel = Arc::new(AtomicBool::new(false));
    state
        .transfer_cancels
        .lock()
        .unwrap()
        .insert(job.id.clone(), Arc::clone(&cancel));
    let task_state = Arc::clone(state);
    let job_id = job.id.clone();
    let req = request.clone();
    tokio::spawn(async move {
        let result = run_transfer(&task_state, &job_id, &req, &validated, Arc::clone(&cancel)).await;
        match result {
            Ok(()) => {
                task_state
                    .job_ledger
                    .finish(&job_id, JobStatus::Succeeded, None)
                    .await;
            }
            Err(TransferError::Cancelled) => {
                task_state
                    .job_ledger
                    .finish(&job_id, JobStatus::Cancelled, None)
                    .await;
            }
            Err(TransferError::Failed(message)) => {
                task_state
                    .job_ledger
                    .finish(&job_id, JobStatus::Failed, Some(message))
                    .await;
            }
        }
        task_state.transfer_cancels.lock().unwrap().remove(&job_id);
    });
    Ok(job)
}

/// Requests cancellation of an active transfer job and marks it cancelled in the ledger.
pub async fn cancel_transfer(state: &Arc<AppState>, job_id: &str) -> Option<JobRecord> {
    if let Some(flag) = state.transfer_cancels.lock().unwrap().get(job_id).cloned() {
        flag.store(true, Ordering::Relaxed);
    }
    state
        .job_ledger
        .finish(job_id, JobStatus::Cancelled, None)
        .await
}
