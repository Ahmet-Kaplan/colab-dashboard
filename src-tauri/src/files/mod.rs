//! File center (CDX-2): local, Drive and VM worker file listing + transfer helpers.
//!
//! VM access talks to each worker's `files` endpoints over the existing loopback tunnel:
//! Blender (`/v1/blender/files` on its worker) and the three inference workers (`/files`).
//! All paths crossing the VM boundary are relative to the `workspace` or `outputs` root and
//! validated here as well as on the worker (no `..`, no absolute paths, no backslashes).

pub mod transfer;

use crate::config::ServiceId;
use crate::state::AppState;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

pub use transfer::{cancel_transfer, spawn_transfer, TransferRequest};

/// Hard limit for uploads over the worker HTTP API (per file). Larger files should go through
/// Google Drive mounted on the VM.
pub const MAX_WORKER_UPLOAD_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileEntryDto {
    pub name: String,
    pub path: String,
    pub size: Option<u64>,
    pub mtime: Option<String>,
    /// `file`, `dir`, `symlink` or `other`.
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileListDto {
    pub entries: Vec<FileEntryDto>,
    pub truncated: bool,
}

pub fn sanitize_relative_path(input: &str, for_write: bool) -> Result<String, String> {
    let rel = input.trim();
    if rel.is_empty() {
        return Err("A relative file path is required.".to_string());
    }
    if rel.len() > 1024 {
        return Err("Path is too long.".to_string());
    }
    if rel.contains('\\') || rel.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
        return Err("Path contains forbidden characters.".to_string());
    }
    if rel.starts_with('/') || rel.starts_with('~') || rel.as_bytes().get(1) == Some(&b':') {
        return Err("Path must be relative.".to_string());
    }
    let parts: Vec<&str> = rel.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return Err("Empty, '.' and '..' path segments are not allowed.".to_string());
    }
    if for_write && parts.iter().any(|p| p.starts_with('.')) {
        return Err("Names starting with '.' cannot be written.".to_string());
    }
    Ok(rel.to_string())
}

pub fn validate_vm_root(root: &str) -> Result<String, String> {
    match root {
        "" | "workspace" => Ok("workspace".to_string()),
        "outputs" => Ok("outputs".to_string()),
        other => Err(format!(
            "Unknown worker root `{other}` (expected workspace or outputs)."
        )),
    }
}

pub fn sanitize_file_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains(['/', '\\'])
        || trimmed.chars().any(|c| (c as u32) < 0x20 || c == '\x7f')
    {
        return Err("Invalid file name.".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn parse_service(value: &str) -> Result<ServiceId, String> {
    match ServiceId::from_str_loose(value) {
        Some(ServiceId::Blender) => Ok(ServiceId::Blender),
        Some(ServiceId::QwenVl | ServiceId::Flux | ServiceId::TtsTr) => {
            ServiceId::from_str_loose(value).ok_or_else(|| format!("Unknown service `{value}`."))
        }
        None => Err(format!("Unknown service `{value}`.")),
    }
}

pub fn encode_path_segments(path: &str) -> String {
    let mut out = String::new();
    for (idx, segment) in path.split('/').enumerate() {
        if idx > 0 {
            out.push('/');
        }
        for b in segment.bytes() {
            let keep = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~');
            if keep {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

pub(crate) async fn worker_port(state: &AppState, service: ServiceId) -> Result<u16, String> {
    let services = state.services.read().await;
    let rt = services
        .get(&service)
        .ok_or_else(|| format!("Service `{service}` is not configured."))?;
    if rt.status != crate::state::ServiceStatus::Running {
        return Err(format!(
            "Service `{service}` is not running; start it before browsing or transferring files."
        ));
    }
    Ok(rt.local_port)
}

/// Base URL for a worker's `files` endpoint (no trailing slash).
pub(crate) fn worker_files_base(port: u16, service: ServiceId) -> String {
    if service == ServiceId::Blender {
        format!("http://127.0.0.1:{port}/v1/blender/files")
    } else {
        format!("http://127.0.0.1:{port}/files")
    }
}

pub(crate) fn worker_request(
    state: &AppState,
    builder: reqwest::RequestBuilder,
    service: ServiceId,
) -> reqwest::RequestBuilder {
    if service == ServiceId::Blender {
        if let Some(token) = state.blender_worker_token() {
            return builder.bearer_auth(token.expose());
        }
    }
    builder
}

fn worker_error_message(body: &Value, fallback: &str) -> String {
    body.get("error")
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

pub async fn list_vm_files(
    state: &AppState,
    service: ServiceId,
    root: &str,
    prefix: &str,
) -> Result<FileListDto, String> {
    let root = validate_vm_root(root)?;
    let prefix = if prefix.trim().is_empty() {
        String::new()
    } else {
        let raw = prefix.trim();
        let had_slash = raw.ends_with('/');
        let core = sanitize_relative_path(raw.trim_end_matches('/'), false)?;
        if had_slash {
            format!("{core}/")
        } else {
            core
        }
    };
    let port = worker_port(state, service).await?;
    let url = worker_files_base(port, service);
    let req = state
        .http_client
        .get(&url)
        .query(&[("root", root.as_str()), ("prefix", prefix.as_str())])
        .timeout(Duration::from_secs(15));
    let resp = worker_request(state, req, service)
        .send()
        .await
        .map_err(|e| format!("Worker file listing failed: {e}"))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("Worker returned an invalid file listing: {e}"))?;
    if !status.is_success() {
        return Err(worker_error_message(&body, "Worker file listing failed."));
    }
    let merged_prefix = if prefix.is_empty() {
        String::new()
    } else if prefix.ends_with('/') {
        prefix.clone()
    } else {
        String::new()
    };
    let entries = body
        .get("files")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let path = item.get("path")?.as_str()?.to_string();
                    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                    let kind = item
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("file")
                        .to_string();
                    let size = item.get("size").and_then(Value::as_u64);
                    let mtime = match item.get("mtime") {
                        Some(Value::String(s)) => Some(s.clone()),
                        Some(Value::Number(n)) => n.as_i64().map(|secs| {
                            chrono::DateTime::from_timestamp(secs, 0)
                                .map(|dt| dt.to_rfc3339())
                                .unwrap_or_else(|| secs.to_string())
                        }),
                        _ => None,
                    };
                    let full_path = if merged_prefix.is_empty() || path.starts_with(&merged_prefix) {
                        path
                    } else {
                        format!("{merged_prefix}{path}")
                    };
                    Some(FileEntryDto {
                        name,
                        path: full_path,
                        size,
                        mtime,
                        kind,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(FileListDto {
        entries,
        truncated: body
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

pub fn list_local_files(dir: &str) -> Result<FileListDto, String> {
    let dir = dir.trim();
    if dir.is_empty() {
        return Err("A local directory path is required.".to_string());
    }
    let path = std::path::Path::new(dir);
    let read_dir = std::fs::read_dir(path)
        .map_err(|e| format!("Cannot read local directory `{dir}`: {e}"))?;
    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let meta = match std::fs::symlink_metadata(entry.path()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let file_type = meta.file_type();
        let kind = if file_type.is_symlink() {
            "symlink"
        } else if file_type.is_dir() {
            "dir"
        } else if file_type.is_file() {
            "file"
        } else {
            "other"
        };
        let mtime = meta.modified().ok().map(|t| {
            let dt: chrono::DateTime<chrono::Utc> = t.into();
            dt.to_rfc3339()
        });
        entries.push(FileEntryDto {
            name: name.clone(),
            path: entry.path().to_string_lossy().to_string(),
            size: if kind == "file" { Some(meta.len()) } else { None },
            mtime,
            kind: kind.to_string(),
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(FileListDto {
        entries,
        truncated: false,
    })
}

pub async fn list_drive_files_arc(
    state: &std::sync::Arc<AppState>,
    path: &str,
) -> Result<FileListDto, String> {
    let items = crate::colab::list_file_entries(state, path).await?;
    let entries = items
        .into_iter()
        .map(|item| FileEntryDto {
            name: item.name,
            path: item.path,
            size: item.size,
            mtime: item.mtime,
            kind: if item.is_dir {
                "dir".to_string()
            } else {
                "file".to_string()
            },
        })
        .collect();
    Ok(FileListDto {
        entries,
        truncated: false,
    })
}

#[cfg(test)]
mod tests;
