//! Native desktop Drive v3 access. Never send a desktop bearer to the VM or webview.
use super::drive::{
    drive_cache_remote_subpath, DriveBrowseResult, DriveCacheEntry, DriveCacheSummary,
};
use crate::{config::ServiceId, state::AppState};
use reqwest::{Client, RequestBuilder, Response};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
    time::Duration,
};

const FOLDER: &str = "application/vnd.google-apps.folder";
const SHORTCUT: &str = "application/vnd.google-apps.shortcut";
const API: &str = "https://www.googleapis.com/drive/v3";
const INVALID: &str = "Invalid Google Drive response.";
const UNAVAILABLE: &str = "Could not reach Google Drive. Check the connection and retry.";

pub(super) struct Drive {
    client: Client,
    token: String,
    pub login: String,
    base: String,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct Item {
    pub id: String,
    pub name: String,
    mime_type: String,
    size: Option<String>,
    pub modified_time: Option<String>,
    #[serde(default)]
    parents: Vec<String>,
    pub version: Option<String>,
    #[serde(default)]
    capabilities: Capabilities,
}

#[derive(Default, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Capabilities {
    #[serde(default)]
    can_trash: bool,
}

impl Item {
    pub fn folder(&self) -> bool {
        self.mime_type == FOLDER
    }
    pub fn bytes(&self) -> Option<u64> {
        self.size.as_ref()?.parse().ok()
    }
    pub fn removable(&self) -> bool {
        self.capabilities.can_trash
            && self.bytes().is_some()
            && !self.mime_type.starts_with("application/vnd.google-apps.")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    files: Vec<Item>,
    next_page_token: Option<String>,
    #[serde(default)]
    incomplete_search: bool,
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

impl Drive {
    pub async fn connect(state: &Arc<AppState>) -> Result<Option<Self>, String> {
        let Some((token, login)) = super::drive_oauth::access_token(state).await? else {
            return Ok(None);
        };
        Ok(Some(Self {
            client: state.http_client.clone(),
            token,
            login,
            base: API.into(),
        }))
    }

    async fn send(&self, req: RequestBuilder) -> Result<Response, String> {
        let response = req
            .timeout(Duration::from_secs(35))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| UNAVAILABLE)?;
        match response.status().as_u16(){
            200..=299=>Ok(response),
            401=>Err("Reconnect Google Drive in Settings → Model access.".into()),
            403=>Err("Drive access denied. Check Drive permissions and whether the Google Drive API is enabled for this OAuth client.".into()),
            429=>Err("Google Drive rate limit reached. Please retry shortly.".into()),
            code=>Err(format!("Google Drive request failed (HTTP {code}).")),
        }
    }

    async fn list(&self, filter: &str) -> Result<Vec<Item>, String> {
        let mut items = Vec::new();
        let mut page = None;
        let mut seen = HashSet::new();
        loop {
            let query = format!("trashed = false and ({filter})");
            let mut request=self.client.get(format!("{}/files",self.base)).query(&[
                ("q",query.as_str()),("spaces","drive"),("pageSize","1000"),
                ("fields","nextPageToken,incompleteSearch,files(id,name,mimeType,parents,size,modifiedTime,version,capabilities(canTrash))")
            ]);
            if let Some(token) = page {
                request = request.query(&[("pageToken", token)]);
            }
            let data: Page = self
                .send(request)
                .await?
                .json()
                .await
                .map_err(|_| INVALID)?;
            if data.incomplete_search {
                return Err("Drive returned an incomplete listing. Refresh and retry.".into());
            }
            for item in data.files {
                if item.id.is_empty()
                    || !item
                        .id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                {
                    return Err(INVALID.into());
                }
                // A literal slash in a Drive name cannot represent a path component.
                if item.mime_type != SHORTCUT
                    && !matches!(item.name.as_str(), "" | "." | "..")
                    && !item.name.contains(['/', '\\'])
                {
                    items.push(item);
                }
            }
            let Some(next) = data.next_page_token else {
                break;
            };
            if !seen.insert(next.clone()) {
                return Err(INVALID.into());
            }
            page = Some(next);
        }
        Ok(items)
    }

    async fn resolve(&self, path: &str) -> Result<Option<Item>, String> {
        let mut current = Item {
            id: "root".into(),
            name: String::new(),
            mime_type: FOLDER.into(),
            size: None,
            modified_time: None,
            parents: vec![],
            version: None,
            capabilities: Capabilities::default(),
        };
        for segment in path.split('/').filter(|s| !s.is_empty()) {
            if !current.folder() {
                return Ok(None);
            }
            let query = format!(
                "{} in parents and name = {}",
                quote(&current.id),
                quote(segment)
            );
            let mut entries = self.list(&query).await?;
            if entries.len() > 1 {
                return Err(
                    "Multiple Google Drive items have this name. Use a unique path.".into(),
                );
            }
            let Some(item) = entries.pop() else {
                return Ok(None);
            };
            current = item;
        }
        Ok(Some(current))
    }

    // Combine sibling folder IDs in a single query per level. No per-file metadata requests.
    pub async fn walk(&self, root: &Item, depth: usize) -> Result<BTreeMap<String, Item>, String> {
        let mut all = BTreeMap::new();
        let mut parents = BTreeMap::from([(root.id.clone(), String::new())]);
        for _ in 0..depth {
            if parents.is_empty() {
                break;
            }
            let mut next = BTreeMap::new();
            let ids: Vec<_> = parents.keys().collect();
            for batch in ids.chunks(30) {
                let filter = batch
                    .iter()
                    .map(|id| format!("{} in parents", quote(id)))
                    .collect::<Vec<_>>()
                    .join(" or ");
                for item in self.list(&filter).await? {
                    let prefix = if root.id == "root" && parents.contains_key("root") {
                        ""
                    } else {
                        item.parents
                            .iter()
                            .find_map(|id| parents.get(id))
                            .ok_or(INVALID)?
                            .as_str()
                    };
                    let path = format!("{prefix}{}", item.name);
                    if item.folder() {
                        next.insert(item.id.clone(), format!("{path}/"));
                    }
                    if all.insert(path, item).is_some() {
                        return Err(
                            "Duplicate Google Drive names. Rename the duplicate before continuing."
                                .into(),
                        );
                    }
                }
            }
            parents = next;
        }
        if depth == 64 && !parents.is_empty() {
            return Err("Drive cache folder depth exceeds limit.".into());
        }
        Ok(all)
    }

    async fn quota(&self) -> Result<(Option<f64>, Option<f64>), String> {
        let req = self
            .client
            .get(format!("{}/about", self.base))
            .query(&[("fields", "storageQuota(usage,limit)")]);
        let data: serde_json::Value = self.send(req).await?.json().await.map_err(|_| INVALID)?;
        let gb = |k: &str| -> Option<f64> {
            Some(data["storageQuota"][k].as_str()?.parse::<u64>().ok()? as f64 / 1073741824.0)
        };
        Ok((gb("usage"), gb("limit").filter(|n| *n > 0.0)))
    }

    pub async fn manifest(&self, item: &Item) -> Result<Vec<u8>, String> {
        const MAX: usize = 8 * 1024 * 1024;
        if !matches!(item.bytes(),Some(n) if n>0 && n<=MAX as u64) {
            return Ok(vec![]);
        }
        let req = self
            .client
            .get(format!("{}/files/{}", self.base, item.id))
            .query(&[("alt", "media")]);
        let mut response = self.send(req).await?;
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
            if data.len() + chunk.len() > MAX {
                return Err(INVALID.into());
            }
            data.extend_from_slice(&chunk);
        }
        Ok(data)
    }

    pub async fn trash(&self, item: &Item) -> Result<(), String> {
        if !item.removable() {
            return Err("Drive file is protected.".into());
        }
        let req = self
            .client
            .patch(format!("{}/files/{}", self.base, item.id))
            .query(&[("fields", "trashed")])
            .json(&serde_json::json!({"trashed":true}));
        let response: serde_json::Value =
            self.send(req).await?.json().await.map_err(|_| INVALID)?;
        if response["trashed"] != true {
            return Err("Drive did not confirm moving the file to trash.".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct DriveFileEntry {
    pub name: String,
    pub path: String,
    pub size: Option<u64>,
    pub mtime: Option<String>,
    pub is_dir: bool,
}

const DRIVE_NOT_CONNECTED: &str = "Connect Google Drive in Settings → Model access.";

async fn connected_drive(state: &Arc<AppState>) -> Result<Drive, String> {
    Drive::connect(state).await?.ok_or_else(|| DRIVE_NOT_CONNECTED.to_string())
}

fn valid_drive_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\'])
        && !name.chars().any(|c| (c as u32) < 0x20 || c == '\x7f')
}

async fn file_entries_with(drive: &Drive, path: &str) -> Result<Vec<DriveFileEntry>, String> {
    let clean = path.trim_matches('/');
    let folder = if clean.is_empty() {
        Item {
            id: "root".into(),
            name: String::new(),
            mime_type: FOLDER.into(),
            size: None,
            modified_time: None,
            parents: vec![],
            version: None,
            capabilities: Capabilities::default(),
        }
    } else {
        drive
            .resolve(clean)
            .await?
            .ok_or_else(|| "Drive folder not found.".to_string())?
    };
    if !folder.folder() {
        return Err("Drive path is not a folder.".to_string());
    }
    let items = drive
        .list(&format!("{} in parents", quote(&folder.id)))
        .await?;
    let mut out: Vec<DriveFileEntry> = items
        .into_iter()
        .map(|item| {
            let child_path = if clean.is_empty() {
                item.name.clone()
            } else {
                format!("{clean}/{}", item.name)
            };
            DriveFileEntry {
                name: item.name.clone(),
                path: child_path,
                size: item.bytes(),
                mtime: item.modified_time.clone(),
                is_dir: item.folder(),
            }
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

async fn ensure_folder_with(drive: &Drive, path: Option<&str>) -> Result<String, String> {
    let mut parent_id = "root".to_string();
    for segment in path.unwrap_or("").split('/').filter(|s| !s.trim().is_empty()) {
        let segment = segment.trim();
        if !valid_drive_name(segment) {
            return Err("Invalid Drive folder name.".to_string());
        }
        let query = format!(
            "{} in parents and name = {} and mimeType = {}",
            quote(&parent_id),
            quote(segment),
            quote(FOLDER)
        );
        let mut found = drive.list(&query).await?;
        let id = if let Some(item) = found.pop() {
            if !item.folder() {
                return Err("Drive path segment is not a folder.".to_string());
            }
            item.id
        } else {
            let body = serde_json::json!({
                "name": segment,
                "mimeType": FOLDER,
                "parents": [parent_id],
            });
            let req = drive
                .client
                .post(format!("{}/files", drive.base))
                .query(&[("fields", "id,mimeType")])
                .json(&body);
            let created: serde_json::Value =
                drive.send(req).await?.json().await.map_err(|_| INVALID)?;
            if created.get("mimeType").and_then(|v| v.as_str()) != Some(FOLDER) {
                return Err(INVALID.into());
            }
            created
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|id| !id.is_empty())
                .ok_or_else(|| INVALID.to_string())?
                .to_string()
        };
        parent_id = id;
    }
    Ok(parent_id)
}

async fn open_download_with(
    drive: &Drive,
    path: &str,
) -> Result<(String, Option<u64>, Response), String> {
    let clean = path.trim_matches('/');
    if clean.is_empty() {
        return Err("A Drive file path is required.".to_string());
    }
    let item = drive
        .resolve(clean)
        .await?
        .ok_or_else(|| "Drive file not found.".to_string())?;
    if item.folder() {
        return Err("Drive path is a folder.".to_string());
    }
    let size = item.bytes();
    let req = drive
        .client
        .get(format!("{}/files/{}", drive.base, item.id))
        .query(&[("alt", "media")]);
    let response = drive.send(req).await?;
    Ok((item.name, size, response))
}

async fn upload_local_with(
    drive: &Drive,
    folder_path: Option<&str>,
    name: &str,
    local_path: &std::path::Path,
) -> Result<(), String> {
    use tokio::io::AsyncReadExt;

    let name = name.trim();
    if !valid_drive_name(name) {
        return Err("Invalid Drive file name.".to_string());
    }
    let metadata = tokio::fs::metadata(local_path)
        .await
        .map_err(|e| format!("Failed to inspect local file: {e}"))?;
    if !metadata.is_file() {
        return Err("Only regular files can be uploaded.".to_string());
    }
    let total_size = metadata.len();
    let folder_id = ensure_folder_with(drive, folder_path).await?;
    let boundary = format!("colab-dashboard-{}", uuid::Uuid::new_v4().simple());
    let meta = serde_json::json!({"name": name, "parents": [folder_id]}).to_string();
    let prefix = bytes::Bytes::from(format!(
        "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n"
    ));
    let suffix = bytes::Bytes::from(format!("\r\n--{boundary}--\r\n"));
    let total = prefix.len() as u64 + total_size + suffix.len() as u64;
    let file = tokio::fs::File::open(local_path)
        .await
        .map_err(|e| format!("Failed to open local file: {e}"))?;
    struct UploadState {
        prefix: Option<bytes::Bytes>,
        suffix: Option<bytes::Bytes>,
        file: tokio::fs::File,
        buf: Vec<u8>,
    }
    let st = UploadState {
        prefix: Some(prefix),
        suffix: Some(suffix),
        file,
        buf: vec![0u8; 64 * 1024],
    };
    let stream = futures_util::stream::unfold(st, |mut st| async move {
        if let Some(p) = st.prefix.take() {
            return Some((Ok::<bytes::Bytes, std::io::Error>(p), st));
        }
        match st.file.read(&mut st.buf).await {
            Ok(0) => st.suffix.take().map(|s| (Ok(s), st)),
            Ok(n) => Some((Ok(bytes::Bytes::copy_from_slice(&st.buf[..n])), st)),
            Err(e) => Some((Err(e), st)),
        }
    });
    let upload_base = drive.base.replace("/drive/v3", "/upload/drive/v3");
    let req = drive
        .client
        .post(format!("{upload_base}/files"))
        .query(&[("uploadType", "multipart"), ("fields", "id")])
        .header(reqwest::header::CONTENT_TYPE, format!("multipart/related; boundary={boundary}"))
        .header(reqwest::header::CONTENT_LENGTH, total.to_string())
        .body(reqwest::Body::wrap_stream(stream));
    let resp = req
        .timeout(Duration::from_secs(180))
        .bearer_auth(&drive.token)
        .send()
        .await
        .map_err(|_| UNAVAILABLE)?;
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        return Err(format!("Google Drive upload failed (HTTP {code})."));
    }
    Ok(())
}

pub async fn list_file_entries(
    state: &Arc<AppState>,
    path: &str,
) -> Result<Vec<DriveFileEntry>, String> {
    let drive = connected_drive(state).await?;
    file_entries_with(&drive, path).await
}

/// Resolves a Drive folder path, creating missing folders under the user's My Drive.
pub async fn ensure_folder(state: &Arc<AppState>, path: Option<&str>) -> Result<String, String> {
    let drive = connected_drive(state).await?;
    ensure_folder_with(&drive, path).await
}

/// Opens a streaming download for a Drive file. Returns the file name and the response.
pub async fn open_download(
    state: &Arc<AppState>,
    path: &str,
) -> Result<(String, Option<u64>, Response), String> {
    let drive = connected_drive(state).await?;
    open_download_with(&drive, path).await
}

/// Streams a local file to Drive as a multipart upload into `folder_path` (created if needed).
pub async fn upload_local_file(
    state: &Arc<AppState>,
    folder_path: Option<&str>,
    name: &str,
    local_path: &std::path::Path,
) -> Result<(), String> {
    let drive = connected_drive(state).await?;
    upload_local_with(&drive, folder_path, name, local_path).await
}

fn entries(items: &BTreeMap<String, Item>) -> Vec<DriveCacheEntry> {
    let mut entries: Vec<_> = items
        .iter()
        .filter(|(path, _)| !path.contains('/'))
        .map(|(_, item)| DriveCacheEntry {
            name: item.name.clone(),
            is_dir: item.folder(),
            size_bytes: item.bytes(),
            mod_time: item.modified_time.clone(),
        })
        .collect();
    entries.sort_by_key(|e| !e.is_dir);
    entries
}

pub(super) async fn snapshot(
    state: &Arc<AppState>,
    drive: Option<&Drive>,
) -> Result<(DriveCacheSummary, BTreeMap<String, Item>), String> {
    let path = state.config.read().await.drive_cache_path.clone();
    let remote_subpath = drive_cache_remote_subpath(&path)?;
    let mut summary = DriveCacheSummary {
        drive_cache_path: path,
        remote_subpath,
        desktop_auth_configured: drive.is_some(),
        exists: false,
        total_bytes: 0,
        file_count: 0,
        drive_used_gb: None,
        drive_total_gb: None,
        entries: vec![],
    };
    let mut items = BTreeMap::new();
    if let Some(api) = drive {
        let (root, quota) = tokio::join!(api.resolve(&summary.remote_subpath), api.quota());
        (summary.drive_used_gb, summary.drive_total_gb) = quota.unwrap_or_default();
        if let Some(folder) = root? {
            if !folder.folder() {
                return Err("The configured Drive cache path is not a folder.".into());
            }
            items = api.walk(&folder, 64).await?;
            summary.exists = true;
            summary.entries = entries(&items);
            for item in items.values().filter(|i| !i.folder()) {
                summary.total_bytes += item.bytes().unwrap_or(0);
                summary.file_count += 1;
            }
        }
        let gb = summary.total_bytes as f64 / 1073741824.0;
        if !Drive::connect(state)
            .await?
            .is_some_and(|current| current.login == api.login)
        {
            return Err("Drive account changed. Refresh and try again.".into());
        }
        state
            .set_drive_storage(summary.drive_used_gb, summary.drive_total_gb, Some(gb))
            .await;
    }
    Ok((summary, items))
}

pub async fn inspect_drive_cache(state: &Arc<AppState>) -> Result<DriveCacheSummary, String> {
    Ok(snapshot(state, Drive::connect(state).await?.as_ref())
        .await?
        .0)
}

pub async fn browse_drive_models(
    state: &Arc<AppState>,
    subpath: Option<String>,
) -> Result<DriveBrowseResult, String> {
    let current_subpath =
        super::model_validation::normalize_drive_browse_subpath(subpath.as_deref())?;
    let vm_path = format!("/content/drive/MyDrive/{current_subpath}")
        .trim_end_matches('/')
        .to_string();
    let drive = Drive::connect(state).await?;
    let mut result = DriveBrowseResult {
        current_subpath,
        vm_path,
        desktop_auth_configured: drive.is_some(),
        exists: false,
        entries: vec![],
    };
    if let Some(api) = drive {
        if let Some(folder) = api
            .resolve(&result.current_subpath)
            .await?
            .filter(Item::folder)
        {
            result.entries = entries(&api.walk(&folder, 1).await?);
            result.exists = true;
        }
    }
    Ok(result)
}

pub async fn inspect_drive_model_path(
    state: &Arc<AppState>,
    service: ServiceId,
    raw_path: &str,
) -> Result<super::model_validation::ModelInspectionResult, String> {
    use super::model_validation::{
        normalize_drive_model_path, recommend_gpu_from_bytes, suggest_name_from_ref,
        validate_model_files, ModelFilesValidationInput, ModelInspectionResult,
    };
    use crate::config::ModelSource;

    let (default_gpu, default_vram) = recommend_gpu_from_bytes(service, None);
    let make_invalid =
        |code: &str, reason: String, norm_ref: String, dp: Option<String>| ModelInspectionResult {
            source: ModelSource::GoogleDrive,
            service,
            valid: false,
            normalized_ref: norm_ref.clone(),
            drive_path: dp,
            detected_format: None,
            architecture: None,
            suggested_name: suggest_name_from_ref(&norm_ref),
            recommended_gpu: default_gpu,
            estimated_vram_gb: default_vram,
            total_size_bytes: None,
            file_count: 0,
            supports_vision: false,
            requires_hf_token: false,
            rejection_code: Some(code.to_string()),
            rejection_reason: Some(reason),
            sample_files: Vec::new(),
        };

    if !service.accepts_custom_models() {
        return Ok(make_invalid(
            "unsupported_service",
            crate::config::custom_model_not_allowed_message(service),
            raw_path.trim().to_string(),
            None,
        ));
    }

    let (vm_path, remote_subpath) = match normalize_drive_model_path(raw_path) {
        Ok(pair) => pair,
        Err(reason) => {
            return Ok(make_invalid(
                "invalid_drive_path",
                reason,
                raw_path.trim().to_string(),
                None,
            ));
        }
    };
    let normalized_ref = format!("drive:{remote_subpath}");

    let Some(api) = Drive::connect(state).await? else {
        return Ok(make_invalid(
            "drive_not_connected",
            "Connect Google Drive in Settings → Model access.".into(),
            normalized_ref,
            Some(vm_path),
        ));
    };
    let Some(item) = api.resolve(&remote_subpath).await? else {
        return Ok(make_invalid(
            "not_found",
            format!("Google Drive path {vm_path} was not found."),
            normalized_ref,
            Some(vm_path),
        ));
    };
    let mut files = Vec::new();
    if item.folder() {
        for (path, file) in api.walk(&item, 3).await? {
            if !file.folder() {
                files.push((path, file.bytes()));
            }
        }
    } else {
        files.push((item.name.clone(), item.bytes()));
        if service == ServiceId::TtsTr && item.name.to_ascii_lowercase().ends_with(".onnx") {
            if let Some(json) = api
                .resolve(&format!("{remote_subpath}.json"))
                .await?
                .filter(|i| !i.folder())
            {
                files.push((json.name.clone(), json.bytes()));
            }
        }
    }
    Ok(validate_model_files(ModelFilesValidationInput {
        service,
        source: ModelSource::GoogleDrive,
        normalized_ref,
        drive_path: Some(vm_path),
        files: &files,
        hf_vision_hint: false,
        requires_hf_token: false,
        requires_custom_code: false,
    }))
}

#[cfg(test)]
mod tests {
    use super::super::drive_inventory::{build, trash_selected};
    use super::*;
    use axum::{
        extract::{Path, Query, State},
        http::HeaderMap,
        routing::get,
        Json, Router,
    };
    use serde_json::{json, Value};
    use std::sync::Mutex;

    type Writes = Arc<Mutex<Vec<String>>>;
    fn file(id: &str, name: &str, parent: &str, folder: bool) -> Value {
        json!({"id":id,"name":name,"parents":[parent],"mimeType":if folder {FOLDER}else{"application/octet-stream"},"size":"3","version":"1","capabilities":{"canTrash":true}})
    }
    async fn list(
        Query(params): Query<BTreeMap<String, String>>,
        headers: HeaderMap,
    ) -> Json<Value> {
        assert_eq!(headers["authorization"], "Bearer synthetic");
        let q = &params["q"];
        assert!(q.starts_with("trashed = false"));
        let list = if q.contains("name = 'duplicate'") {
            vec![
                file("a", "duplicate", "root", true),
                file("b", "duplicate", "root", true),
            ]
        } else if q.contains("'root' in parents") {
            assert!(q.contains("name = 'Bilal\\'s cache'"));
            vec![file("cache", "Bilal's cache", "root", true)]
        } else if q.contains("'cache' in parents") {
            if !params.contains_key("pageToken") {
                return Json(
                    json!({"nextPageToken":"next","files":[file("hub","hub","cache",true)]}),
                );
            }
            assert_eq!(params["pageToken"], "next");
            vec![
                file("m", "manifests", "cache", true),
                json!({"id":"ignore","name":"external","mimeType":SHORTCUT}),
            ]
        } else if q.contains("'hub' in parents") {
            assert!(q.contains("'m' in parents"));
            vec![
                file("repo", "models--org--model", "hub", true),
                file("manifest", "models--org--model.manifest.json", "m", false),
            ]
        } else {
            assert!(q.contains("'repo' in parents"));
            vec![file("weight", "weight.safetensors", "repo", false)]
        };
        Json(json!({"files":list}))
    }

    async fn media(
        Path(id): Path<String>,
        Query(params): Query<BTreeMap<String, String>>,
    ) -> Json<Value> {
        assert_eq!(id, "manifest");
        assert_eq!(params["alt"], "media");
        Json(json!({"repo_id":"org/model","files":[{"rel":"weight.safetensors","size":3}]}))
    }
    async fn trash(
        State(log): State<Writes>,
        Path(id): Path<String>,
        Json(body): Json<Value>,
    ) -> Json<Value> {
        assert_eq!(body, json!({"trashed":true}));
        log.lock().unwrap().push(id);
        Json(body)
    }

    #[tokio::test]
    async fn paged_native_inventory_and_id_scoped_trash() {
        let log = Writes::default();
        let app = Router::new()
            .route("/files", get(list))
            .route("/files/:id", get(media).patch(trash))
            .route(
                "/about",
                get(|| async {
                    Json(json!({"storageQuota":{"usage":"1073741824","limit":"2147483648"}}))
                }),
            )
            .with_state(log.clone());
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut api = Drive {
            base: format!("http://{}", socket.local_addr().unwrap()),
            client: Client::builder().no_proxy().build().unwrap(),
            token: "synthetic".into(),
            login: "a".into(),
        };
        let task = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        assert!(api.resolve("duplicate").await.is_err());
        let root = api.resolve("Bilal's cache").await.unwrap().unwrap();
        let items = api.walk(&root, 64).await.unwrap();
        assert_eq!(entries(&items).len(), 2);
        assert_eq!(api.quota().await.unwrap(), (Some(1.), Some(2.)));
        let summary = DriveCacheSummary {
            drive_cache_path: String::new(),
            remote_subpath: "cache".into(),
            desktop_auth_configured: true,
            exists: true,
            total_bytes: 6,
            file_count: 2,
            drive_used_gb: None,
            drive_total_gb: None,
            entries: entries(&items),
        };
        let slug = "models--org--model";
        let good = build(&api, summary.clone(), &items, true).await.unwrap();
        let scope = serde_json::to_value(&good).unwrap()["scope"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(trash_selected(&api, &good, &items, "../bad", &scope)
            .await
            .is_err());
        let busy = build(&api, summary.clone(), &items, false).await.unwrap();
        assert!(trash_selected(&api, &busy, &items, slug, &scope)
            .await
            .is_err());
        api.login = "b".into();
        let switched = build(&api, summary, &items, true).await.unwrap();
        assert!(trash_selected(&api, &switched, &items, slug, &scope)
            .await
            .is_err());
        assert!(log.lock().unwrap().is_empty());
        api.login = "a".into();
        trash_selected(&api, &good, &items, slug, &scope)
            .await
            .unwrap();
        assert_eq!(*log.lock().unwrap(), ["weight", "manifest"]);
        task.abort();
    }

    #[tokio::test]
    async fn file_center_drive_helpers_list_download_folder_and_upload() {
        use axum::extract::{Path as AxPath, Query, State};
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::{IntoResponse, Response};
        use axum::routing::{get, post};
        use axum::{Json, Router};
        use std::sync::{Arc, Mutex};

        type UploadLog = Vec<(String, Vec<u8>)>;

        #[derive(Clone, Default)]
        struct FakeDrive {
            uploads: Arc<Mutex<UploadLog>>,
            created: Arc<Mutex<Vec<String>>>,
        }

        async fn list(
            State(_fake): State<FakeDrive>,
            Query(params): Query<BTreeMap<String, String>>,
        ) -> Json<serde_json::Value> {
            let q = params.get("q").cloned().unwrap_or_default();
            if q.contains("in parents") && (q.contains("folder-create") || q.contains("name = 'sub'")) {
                return Json(json!({"files": []}));
            }
            if q.contains("name = 'weights.bin'") {
                return Json(json!({"files": [{
                    "id": "file1", "name": "weights.bin", "mimeType": "application/octet-stream",
                    "size": "5", "parents": ["root"]
                }]}));
            }
            if q.contains("name = 'models'") {
                return Json(json!({"files": [{
                    "id": "fold1", "name": "models", "mimeType": "application/vnd.google-apps.folder",
                    "parents": ["root"]
                }]}));
            }
            Json(json!({"files": [
                {"id": "file1", "name": "weights.bin", "mimeType": "application/octet-stream",
                 "size": "5", "modifiedTime": "2026-01-01T00:00:00Z", "parents": ["root"]},
                {"id": "fold1", "name": "models", "mimeType": "application/vnd.google-apps.folder",
                 "parents": ["root"]}
            ]}))
        }

        async fn create_folder(
            State(fake): State<FakeDrive>,
            Json(body): Json<serde_json::Value>,
        ) -> Json<serde_json::Value> {
            let name = body["name"].as_str().unwrap_or("").to_string();
            fake.created.lock().unwrap().push(name);
            Json(json!({"id": "new-folder-id", "mimeType": "application/vnd.google-apps.folder"}))
        }

        async fn media(State(_fake): State<FakeDrive>, AxPath(_id): AxPath<String>, Query(_q): Query<BTreeMap<String, String>>) -> Response {
            (StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "application/octet-stream")], b"hello".to_vec()).into_response()
        }

        async fn upload(
            State(fake): State<FakeDrive>,
            headers: HeaderMap,
            body: axum::body::Bytes,
        ) -> Json<serde_json::Value> {
            assert_eq!(headers.get("authorization").and_then(|v| v.to_str().ok()), Some("Bearer test-token"));
            assert!(headers.get("content-length").is_some());
            fake.uploads.lock().unwrap().push(("upload".to_string(), body.to_vec()));
            Json(json!({"id": "uploaded-id"}))
        }

        let fake = FakeDrive::default();
        let app = Router::new()
            .route("/drive/v3/files", get(list).post(create_folder))
            .route("/drive/v3/files/:id", get(media))
            .route("/upload/drive/v3/files", post(upload))
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let drive = Drive {
            base: format!("http://127.0.0.1:{port}/drive/v3"),
            client: Client::builder().no_proxy().build().unwrap(),
            token: "test-token".into(),
            login: "user@example.com".into(),
        };

        let entries = file_entries_with(&drive, "").await.unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|e| e.name == "weights.bin" && e.size == Some(5)));
        assert!(entries.iter().any(|e| e.name == "models" && e.is_dir));

        let (name, size, resp) = open_download_with(&drive, "weights.bin").await.unwrap();
        assert_eq!(name, "weights.bin");
        assert_eq!(size, Some(5));
        assert_eq!(resp.bytes().await.unwrap().as_ref(), b"hello");

        let folder_id = ensure_folder_with(&drive, Some("folder-create/sub")).await.unwrap();
        assert_eq!(folder_id, "new-folder-id");
        assert_eq!(fake.created.lock().unwrap().as_slice(), ["folder-create", "sub"]);

        let tmp = std::env::temp_dir().join(format!("cd-drive-upload-{}.bin", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, b"upload-body").unwrap();
        upload_local_with(&drive, Some("folder-create"), "out.bin", &tmp).await.unwrap();
        let uploads = fake.uploads.lock().unwrap();
        assert_eq!(uploads.len(), 1);
        let body = String::from_utf8_lossy(&uploads[0].1);
        assert!(body.contains("out.bin"));
        assert!(body.contains("upload-body"));
        drop(uploads);
        let _ = std::fs::remove_file(&tmp);
        handle.abort();
    }
}
