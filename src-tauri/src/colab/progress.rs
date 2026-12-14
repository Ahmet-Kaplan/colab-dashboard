use super::worker::shell_escape_single;
use crate::config::ServiceId;
use crate::state::{BootStage, VmResources};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSessionInfo {
    pub name: String,
    pub endpoint: Option<String>,
    pub hardware: Option<String>,
    pub shape: Option<String>,
    pub variant: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedProgress {
    pub stage: Option<BootStage>,
    pub percent: Option<f32>,
    pub detail: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ColabProgressJson {
    stage: Option<String>,
    percent: Option<f32>,
    detail: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub(crate) struct WorkerHealthResourcesPayload {
    #[serde(default)]
    pub gpu_name: Option<String>,
    #[serde(default)]
    pub gpu_model: Option<String>,
    #[serde(default)]
    pub gpu: Option<serde_json::Value>,
    #[serde(default)]
    pub device_name: Option<String>,
    #[serde(default)]
    pub gpu_type: Option<String>,
    #[serde(default)]
    pub vram_used_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub vram_used_mib: Option<serde_json::Value>,
    #[serde(default)]
    pub gpu_memory_used_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub vram_used_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub vram_used_bytes: Option<serde_json::Value>,
    #[serde(default)]
    pub vram_total_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub vram_total_mib: Option<serde_json::Value>,
    #[serde(default)]
    pub gpu_memory_total_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub vram_total_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub vram_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub vram_total_bytes: Option<serde_json::Value>,
    #[serde(default)]
    pub ram_used_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub system_ram_used_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_used_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub mem_used_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub ram_used_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub system_ram_used_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_used_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub ram_used_bytes: Option<serde_json::Value>,
    #[serde(default)]
    pub ram_total_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub system_ram_total_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_total_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub mem_total_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub ram_total_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub system_ram_total_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub memory_total_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub ram_total_bytes: Option<serde_json::Value>,
    #[serde(default)]
    pub disk_used_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub storage_used_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub disk_used_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub storage_used_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub disk_used_bytes: Option<serde_json::Value>,
    #[serde(default)]
    pub disk_total_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub storage_total_gb: Option<serde_json::Value>,
    #[serde(default)]
    pub disk_total_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub storage_total_mb: Option<serde_json::Value>,
    #[serde(default)]
    pub disk_total_bytes: Option<serde_json::Value>,
    #[serde(default)]
    pub cpu_cores: Option<serde_json::Value>,
    #[serde(default)]
    pub cpu_count: Option<serde_json::Value>,
    #[serde(default)]
    pub cores: Option<serde_json::Value>,
    #[serde(default)]
    pub cpus: Option<serde_json::Value>,
    #[serde(default)]
    pub num_cpus: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, PartialEq)]
pub(crate) struct WorkerHealthResponse {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub loaded: Option<bool>,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub percent: Option<f32>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub resources: Option<WorkerHealthResourcesPayload>,
    #[serde(default)]
    pub system_resources: Option<WorkerHealthResourcesPayload>,
    #[serde(default)]
    pub vm_resources: Option<WorkerHealthResourcesPayload>,
    #[serde(default)]
    pub hardware: Option<WorkerHealthResourcesPayload>,
    #[serde(default)]
    pub telemetry: Option<WorkerHealthResourcesPayload>,
    // --- Blender worker fields (absent for the inference workers). Each one is lenient: a value
    // of the wrong type becomes `None` instead of failing the whole `/health` parse.
    #[serde(default, deserialize_with = "lenient")]
    pub busy: Option<bool>,
    #[serde(default, deserialize_with = "lenient")]
    pub active_job_id: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub queue_depth: Option<u32>,
    #[serde(default, deserialize_with = "lenient")]
    pub instance_id: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub blender_version: Option<String>,
    /// `"OPTIX" | "CUDA" | "CPU"`.
    #[serde(default, deserialize_with = "lenient")]
    pub cycles_device: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub eevee_available: Option<bool>,
    #[serde(default, deserialize_with = "lenient")]
    pub drive_mounted: Option<bool>,
    #[serde(default, deserialize_with = "lenient")]
    pub drive_sync_pending: Option<bool>,
    /// `"synced" | "pending" | "unverified"`.
    #[serde(default, deserialize_with = "lenient")]
    pub drive_sync_state: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub dirty_scene: Option<bool>,
    /// `"starting" | "ready" | "restarting" | "degraded"`.
    #[serde(default, deserialize_with = "lenient")]
    pub daemon_state: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub disk_free_gb: Option<f64>,
    #[serde(default, deserialize_with = "lenient")]
    pub warmup_secs: Option<f64>,
    /// SHA-256 of the running `blender_server.py` (reattach compares it with the embedded copy).
    #[serde(default, deserialize_with = "lenient")]
    pub script_sha256: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub token_loaded: Option<bool>,
    #[serde(default, deserialize_with = "lenient")]
    pub restored_from: Option<String>,
    #[serde(flatten)]
    pub flat_resources: WorkerHealthResourcesPayload,
}

/// `Option<T>` that tolerates a wrong JSON type (-> `None`).
fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

impl WorkerHealthResponse {
    /// Blender details from this `/health`, or `None` when the worker reports none of them
    /// (inference workers, the Blender stub).
    pub(crate) fn blender_meta(&self) -> Option<crate::state::BlenderRuntimeMeta> {
        let meta = crate::state::BlenderRuntimeMeta {
            blender_version: self.blender_version.clone(),
            cycles_device: self.cycles_device.clone(),
            drive_mounted: self.drive_mounted,
            drive_sync_pending: self.drive_sync_pending,
            drive_sync_state: self.drive_sync_state.clone(),
            dirty_scene: self.dirty_scene,
            busy: self.busy.unwrap_or(false),
            daemon_state: self.daemon_state.clone(),
            instance_id: self.instance_id.clone(),
            warmup_secs: self.warmup_secs,
            restored_from: self.restored_from.clone(),
            last_rescue: None,
            last_known_dirty: None,
        };
        if meta == crate::state::BlenderRuntimeMeta::default() && self.busy.is_none() {
            None
        } else {
            Some(meta)
        }
    }
}

fn parse_lenient_f64(val: Option<&serde_json::Value>) -> Option<f64> {
    let v = val?;
    let parsed = match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }?;
    if parsed.is_finite() && parsed >= 0.0 {
        Some(parsed)
    } else {
        None
    }
}

fn parse_lenient_u32(val: Option<&serde_json::Value>) -> Option<u32> {
    let f = parse_lenient_f64(val)?;
    if f <= u32::MAX as f64 {
        Some(f.trunc() as u32)
    } else {
        None
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn non_empty_str(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

fn pick_mb_and_gb<'a, I>(
    containers: &[&'a WorkerHealthResourcesPayload],
    extract_mb: impl Fn(&'a WorkerHealthResourcesPayload) -> I,
    extract_gb: impl Fn(&'a WorkerHealthResourcesPayload) -> Option<&'a serde_json::Value>,
    extract_bytes: impl Fn(&'a WorkerHealthResourcesPayload) -> Option<&'a serde_json::Value>,
) -> (Option<f64>, Option<f64>)
where
    I: IntoIterator<Item = Option<&'a serde_json::Value>>,
{
    let mut mb_val: Option<f64> = None;
    let mut gb_val: Option<f64> = None;
    let mut bytes_val: Option<f64> = None;

    for c in containers {
        if mb_val.is_none() {
            for candidate in extract_mb(c) {
                if let Some(v) = parse_lenient_f64(candidate) {
                    mb_val = Some(v);
                    break;
                }
            }
        }
        if gb_val.is_none() {
            if let Some(v) = parse_lenient_f64(extract_gb(c)) {
                gb_val = Some(v);
            }
        }
        if bytes_val.is_none() {
            if let Some(v) = parse_lenient_f64(extract_bytes(c)) {
                bytes_val = Some(v);
            }
        }
    }

    let final_mb = mb_val
        .or_else(|| gb_val.map(|g| round1(g * 1024.0)))
        .or_else(|| bytes_val.map(|b| round1(b / 1_048_576.0)));
    let final_gb = gb_val
        .or_else(|| mb_val.map(|m| round2(m / 1024.0)))
        .or_else(|| bytes_val.map(|b| round2(b / 1_073_741_824.0)));

    (final_mb, final_gb)
}

pub(crate) fn extract_vm_resources_from_health(
    health: &WorkerHealthResponse,
) -> Option<VmResources> {
    let mut containers: Vec<&WorkerHealthResourcesPayload> = Vec::with_capacity(6);
    if let Some(ref c) = health.resources {
        containers.push(c);
    }
    if let Some(ref c) = health.system_resources {
        containers.push(c);
    }
    if let Some(ref c) = health.vm_resources {
        containers.push(c);
    }
    if let Some(ref c) = health.hardware {
        containers.push(c);
    }
    if let Some(ref c) = health.telemetry {
        containers.push(c);
    }
    containers.push(&health.flat_resources);

    let gpu = containers.iter().find_map(|c| {
        non_empty_str(c.gpu_model.as_deref())
            .or_else(|| non_empty_str(c.gpu_name.as_deref()))
            .or_else(|| non_empty_str(c.device_name.as_deref()))
            .or_else(|| non_empty_str(c.gpu_type.as_deref()))
            .or_else(|| non_empty_str(c.gpu.as_ref().and_then(|v| v.as_str())))
    });

    let (vram_used_mb, vram_used_gb) = pick_mb_and_gb(
        &containers,
        |c| {
            [
                c.vram_used_mb.as_ref(),
                c.vram_used_mib.as_ref(),
                c.gpu_memory_used_mb.as_ref(),
            ]
        },
        |c| c.vram_used_gb.as_ref(),
        |c| c.vram_used_bytes.as_ref(),
    );

    let (mut vram_total_mb, mut vram_total_gb) = pick_mb_and_gb(
        &containers,
        |c| {
            [
                c.vram_total_mb.as_ref(),
                c.vram_total_mib.as_ref(),
                c.gpu_memory_total_mb.as_ref(),
            ]
        },
        |c| c.vram_total_gb.as_ref(),
        |c| c.vram_total_bytes.as_ref(),
    );

    // Legacy `vram_gb` fallback only if explicit total fields are absent AND `vram_gb > 0.0`
    if vram_total_mb.is_none() && vram_total_gb.is_none() {
        if let Some(legacy_gb) = containers
            .iter()
            .find_map(|c| parse_lenient_f64(c.vram_gb.as_ref()).filter(|&v| v > 0.0))
        {
            vram_total_gb = Some(round2(legacy_gb));
            vram_total_mb = Some(round1(legacy_gb * 1024.0));
        }
    }

    let (ram_used_mb, ram_used_gb) = pick_mb_and_gb(
        &containers,
        |c| {
            [
                c.ram_used_mb.as_ref(),
                c.system_ram_used_mb.as_ref(),
                c.memory_used_mb.as_ref(),
                c.mem_used_mb.as_ref(),
            ]
        },
        |c| {
            c.ram_used_gb
                .as_ref()
                .or(c.system_ram_used_gb.as_ref())
                .or(c.memory_used_gb.as_ref())
        },
        |c| c.ram_used_bytes.as_ref(),
    );

    let (ram_total_mb, ram_total_gb) = pick_mb_and_gb(
        &containers,
        |c| {
            [
                c.ram_total_mb.as_ref(),
                c.system_ram_total_mb.as_ref(),
                c.memory_total_mb.as_ref(),
                c.mem_total_mb.as_ref(),
            ]
        },
        |c| {
            c.ram_total_gb
                .as_ref()
                .or(c.system_ram_total_gb.as_ref())
                .or(c.memory_total_gb.as_ref())
        },
        |c| c.ram_total_bytes.as_ref(),
    );

    let (_, disk_used_gb) = pick_mb_and_gb(
        &containers,
        |c| [c.disk_used_mb.as_ref(), c.storage_used_mb.as_ref()],
        |c| c.disk_used_gb.as_ref().or(c.storage_used_gb.as_ref()),
        |c| c.disk_used_bytes.as_ref(),
    );

    let (_, disk_total_gb) = pick_mb_and_gb(
        &containers,
        |c| [c.disk_total_mb.as_ref(), c.storage_total_mb.as_ref()],
        |c| c.disk_total_gb.as_ref().or(c.storage_total_gb.as_ref()),
        |c| c.disk_total_bytes.as_ref(),
    );

    let cpu_cores = containers.iter().find_map(|c| {
        parse_lenient_u32(c.cpu_cores.as_ref())
            .or_else(|| parse_lenient_u32(c.cpu_count.as_ref()))
            .or_else(|| parse_lenient_u32(c.cores.as_ref()))
            .or_else(|| parse_lenient_u32(c.cpus.as_ref()))
            .or_else(|| parse_lenient_u32(c.num_cpus.as_ref()))
    });

    if gpu.is_none()
        && vram_used_mb.is_none()
        && vram_total_mb.is_none()
        && vram_used_gb.is_none()
        && vram_total_gb.is_none()
        && ram_used_mb.is_none()
        && ram_total_mb.is_none()
        && ram_used_gb.is_none()
        && ram_total_gb.is_none()
        && disk_used_gb.is_none()
        && disk_total_gb.is_none()
        && cpu_cores.is_none()
    {
        return None;
    }

    Some(VmResources {
        gpu_name: gpu.clone(),
        gpu_model: gpu,
        vram_used_mb,
        vram_total_mb,
        vram_used_gb,
        vram_total_gb,
        ram_used_mb,
        ram_total_mb,
        ram_used_gb,
        ram_total_gb,
        disk_used_gb,
        disk_total_gb,
        cpu_cores,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum WorkerHealthEval {
    Ready,
    Loading {
        stage: BootStage,
        percent: Option<f32>,
        detail: Option<String>,
    },
    Error(String),
}

pub(crate) fn evaluate_worker_health(health: &WorkerHealthResponse) -> WorkerHealthEval {
    let status_lower = health.status.trim().to_ascii_lowercase();
    let stage_lower = health
        .stage
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase());

    if status_lower == "error"
        || stage_lower.as_deref() == Some("error")
        || health
            .error
            .as_deref()
            .map(|e| !e.trim().is_empty())
            .unwrap_or(false)
    {
        let msg = health
            .error
            .clone()
            .filter(|e| !e.trim().is_empty())
            .or_else(|| health.detail.clone().filter(|d| !d.trim().is_empty()))
            .unwrap_or_else(|| "Remote worker reported error".to_string());
        return WorkerHealthEval::Error(msg);
    }

    if health.loaded == Some(true) || (health.loaded.is_none() && status_lower == "ok") {
        return WorkerHealthEval::Ready;
    }

    let mapped_stage = stage_lower
        .as_deref()
        .and_then(parse_stage_str)
        .unwrap_or(BootStage::LoadingModel);
    WorkerHealthEval::Loading {
        stage: mapped_stage,
        percent: health.percent.map(|p| p.clamp(0.0, 100.0)),
        detail: health.detail.clone(),
    }
}

pub(super) fn parse_stage_str(s: &str) -> Option<BootStage> {
    match s.trim().to_ascii_lowercase().as_str() {
        "idle" => Some(BootStage::Idle),
        "checking_access" => Some(BootStage::CheckingAccess),
        "provisioning_vm" => Some(BootStage::ProvisioningVm),
        "mounting_drive" => Some(BootStage::MountingDrive),
        "uploading_worker" => Some(BootStage::UploadingWorker),
        "installing_deps" => Some(BootStage::InstallingDeps),
        "downloading_model" | "downloading" => Some(BootStage::DownloadingModel),
        "loading_model" => Some(BootStage::LoadingModel),
        "opening_tunnel" => Some(BootStage::OpeningTunnel),
        "health_check" | "starting" => Some(BootStage::HealthCheck),
        "ready" => Some(BootStage::Ready),
        "error" => Some(BootStage::Error),
        _ => None,
    }
}

fn extract_percent(line: &str) -> Option<f32> {
    let bytes = line.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'%' && idx > 0 {
            let mut start = idx;
            while start > 0 {
                let c = bytes[start - 1];
                if c.is_ascii_digit() || c == b'.' {
                    start -= 1;
                } else {
                    break;
                }
            }
            if start < idx {
                if let Ok(val) = line[start..idx].parse::<f32>() {
                    if (0.0..=100.0).contains(&val) {
                        return Some(val);
                    }
                }
            }
        }
    }
    None
}

/// Parses `[COLAB_PROGRESS] {...}` JSON lines and fallback percentage/tqdm/pip/loading lines.
pub fn parse_progress_line(line: &str) -> Option<ParsedProgress> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(pos) = trimmed.find("[COLAB_PROGRESS]") {
        let json_part = trimmed[pos + "[COLAB_PROGRESS]".len()..].trim();
        if let Ok(parsed) = serde_json::from_str::<ColabProgressJson>(json_part) {
            return Some(ParsedProgress {
                stage: parsed.stage.as_deref().and_then(parse_stage_str),
                percent: parsed.percent.map(|p| p.clamp(0.0, 100.0)),
                detail: parsed.detail,
            });
        }
    }

    let lower = trimmed.to_ascii_lowercase();
    let pct = extract_percent(trimmed);

    if lower.contains("loading checkpoint shards") || lower.contains("loading pipeline components") || lower.contains("loading model") {
        return Some(ParsedProgress {
            stage: Some(BootStage::LoadingModel),
            percent: pct,
            detail: Some(trimmed.to_string()),
        });
    }

    if lower.contains("fetching") && lower.contains("files")
        || lower.contains("downloading") && (lower.contains("safetensors") || lower.contains("model") || pct.is_some())
        || (trimmed.contains("%|") && pct.is_some())
    {
        return Some(ParsedProgress {
            stage: Some(BootStage::DownloadingModel),
            percent: pct,
            detail: Some(trimmed.to_string()),
        });
    }

    if lower.contains("installing collected packages")
        || lower.contains("successfully installed")
        || lower.contains("collecting ")
        || lower.contains("requirement already satisfied")
    {
        return Some(ParsedProgress {
            stage: Some(BootStage::InstallingDeps),
            percent: pct,
            detail: Some(trimmed.to_string()),
        });
    }

    if let Some(p) = pct {
        return Some(ParsedProgress {
            stage: None,
            percent: Some(p),
            detail: Some(trimmed.to_string()),
        });
    }

    None
}

#[derive(Debug, Default)]
pub(crate) struct DriveAuthLineParser {
    awaiting_url: bool,
}

fn strip_ansi_csi(input: &str) -> String {
    if !input.contains('\x1b') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            i += 2;
            while i < bytes.len() {
                let b = bytes[i];
                if (0x20..=0x3F).contains(&b) {
                    i += 1;
                } else if (0x40..=0x7E).contains(&b) {
                    i += 1;
                    break;
                } else {
                    break;
                }
            }
            continue;
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn extract_http_url(line: &str) -> Option<String> {
    let idx = line.find("https://").or_else(|| line.find("http://"))?;
    let rest = &line[idx..];
    let url: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
    if url.len() > "http://".len() {
        Some(url)
    } else {
        None
    }
}

impl DriveAuthLineParser {
    pub(crate) fn feed_line(&mut self, line: &str) -> Option<String> {
        let cleaned = strip_ansi_csi(line);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            return None;
        }

        if trimmed.contains("REQUIRED: Google Drive Authorization needed")
            || trimmed.contains("Please visit:")
        {
            self.awaiting_url = true;
            if let Some(url) = extract_http_url(trimmed) {
                self.awaiting_url = false;
                return Some(url);
            }
            return None;
        }

        if self.awaiting_url {
            if let Some(url) = extract_http_url(trimmed) {
                self.awaiting_url = false;
                return Some(url);
            }
            let lower = trimmed.to_ascii_lowercase();
            if lower.contains("mounted at /content/drive")
                || lower.contains("drive already mounted")
                || lower.starts_with("[colab] error")
                || lower.starts_with("[colab] failed")
                || lower.starts_with("error:")
            {
                self.awaiting_url = false;
            }
            return None;
        }

        if trimmed.starts_with("https://accounts.google.com/") {
            return extract_http_url(trimmed);
        }

        None
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DriveCheckJson {
    pub mounted: bool,
    #[serde(default)]
    pub used_gb: Option<f64>,
    #[serde(default)]
    pub total_gb: Option<f64>,
    #[serde(default)]
    pub cache_used_gb: Option<f64>,
}

pub(crate) fn parse_drive_check_details(stdout: &str) -> Result<DriveCheckJson, String> {
    for line in stdout.lines() {
        if let Some(json_part) = line.trim().strip_prefix("__COLAB_DRIVE_CHECK__") {
            return serde_json::from_str::<DriveCheckJson>(json_part)
                .map_err(|e| format!("Failed parsing Drive mount check output: {e}"));
        }
    }
    Err("Drive mount check produced no verification marker.".to_string())
}

/// Strips both ESC-prefixed ANSI codes and bare IPython SGR fragments like `[0;32m`.
pub(crate) fn strip_ipython_ansi(raw: &str) -> String {
    let first = crate::notifications::sanitize_notification_text(raw, 2000);
    let mut out = String::with_capacity(first.len());
    let bytes = first.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            let mut j = i + 1;
            let mut has_digit = false;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b';') {
                if bytes[j].is_ascii_digit() {
                    has_digit = true;
                }
                j += 1;
            }
            if has_digit && j < bytes.len() && bytes[j] == b'm' {
                i = j + 1;
                continue;
            }
        }
        if let Some(ch) = first[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Formats noisy `colab drivemount` / IPython tracebacks into a clean single-sentence message.
pub(crate) fn format_drive_mount_error(tail: &str) -> String {
    let clean = strip_ipython_ansi(tail);
    let lower = clean.to_ascii_lowercase();
    if lower.contains("valueerror: mount failed")
        || lower.contains("drive-timeout")
        || lower.contains("raise valueerror('mount failed'")
    {
        return "Google Drive mount failed (Colab DriveFS rejected or timed out). Verify your browser's primary Google account and try again; the service starts without the Drive cache meanwhile.".to_string();
    }
    if lower.contains("credential propagation") || lower.contains("unauthorized") {
        return "Google Drive authorization was not completed in time. Complete the browser consent and try again.".to_string();
    }
    if clean.is_empty() {
        return "Google Drive did not mount at /content/drive.".to_string();
    }
    let truncated: String = clean.chars().take(220).collect();
    format!("Google Drive did not mount at /content/drive: {truncated}")
}

#[cfg(test)]
pub(crate) fn parse_drive_check_output(stdout: &str) -> Result<bool, String> {
    parse_drive_check_details(stdout).map(|d| d.mounted)
}

pub(crate) fn build_drive_cache_env_and_flag(
    service: ServiceId,
    use_drive_cache: bool,
    drive_verified_mounted: bool,
    drive_cache_path: &str,
) -> (Vec<String>, String) {
    let trimmed = drive_cache_path.trim().trim_end_matches('/');
    // Blender never gets the Drive cache (F58): Cycles reads its kernel cache from
    // `XDG_CACHE_HOME`, which would then live on the Drive FUSE mount. The worker sets its own
    // local cache dirs and uses no Hugging Face cache.
    if service == ServiceId::Blender
        || !use_drive_cache
        || !drive_verified_mounted
        || trimmed.is_empty()
    {
        return (Vec::new(), String::new());
    }

    let hf_dir = format!("{trimmed}/hf");
    let torch_dir = format!("{trimmed}/torch");
    let xdg_dir = format!("{trimmed}/xdg");
    let mut envs = vec![
        format!("COLAB_DRIVE_CACHE_ROOT={}", shell_escape_single(trimmed)),
        format!("HF_HOME={}", shell_escape_single(&hf_dir)),
        format!("TORCH_HOME={}", shell_escape_single(&torch_dir)),
        format!("XDG_CACHE_HOME={}", shell_escape_single(&xdg_dir)),
    ];
    if service == ServiceId::TtsTr {
        let tts_home = format!("{trimmed}/tts");
        envs.push(format!("TTS_HOME={}", shell_escape_single(&tts_home)));
    }
    let cache_flag = format!(" --cache-dir {}", shell_escape_single(&hf_dir));
    (envs, cache_flag)
}

