use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceId {
    QwenVl,
    Flux,
    TtsTr,
    /// Headless Blender (bpy) on a GPU VM, driven through `/blender/v1/*` and the
    /// `colab-blender` CLI. Not an inference service: it is never exposed on `/v1/models`.
    Blender,
}

impl ServiceId {
    pub fn all() -> [ServiceId; 4] {
        [
            ServiceId::QwenVl,
            ServiceId::Flux,
            ServiceId::TtsTr,
            ServiceId::Blender,
        ]
    }

    /// Services whose catalog may be extended with user-supplied Hugging Face models. Blender
    /// runs only the pinned, checksum-verified builds in [`BLENDER_ALLOWED_HF_REPOS`].
    pub fn accepts_custom_models(&self) -> bool {
        !matches!(self, ServiceId::Blender)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            ServiceId::QwenVl => "qwen_vl",
            ServiceId::Flux => "flux",
            ServiceId::TtsTr => "tts_tr",
            ServiceId::Blender => "blender",
        }
    }

    pub fn session_name(&self) -> String {
        format!("colabdash-{}", self.as_str())
    }

    pub fn worker_script(&self) -> &'static str {
        match self {
            ServiceId::QwenVl => "qwen_vl_server.py",
            ServiceId::Flux => "flux_server.py",
            ServiceId::TtsTr => "tts_turkish_server.py",
            ServiceId::Blender => "blender_server.py",
        }
    }

    pub fn default_local_port(&self) -> u16 {
        match self {
            ServiceId::QwenVl => 18001,
            ServiceId::Flux => 18002,
            ServiceId::TtsTr => 18003,
            ServiceId::Blender => 18004,
        }
    }

    pub fn remote_port(&self) -> u16 {
        8000
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "qwen_vl" | "qwen-vl" | "qwen" | "chat" => Some(ServiceId::QwenVl),
            "flux" | "image" | "images" => Some(ServiceId::Flux),
            "tts_tr" | "tts-tr" | "tts" | "speech" => Some(ServiceId::TtsTr),
            "blender" | "3d" | "bpy" => Some(ServiceId::Blender),
            _ => None,
        }
    }
}

impl fmt::Display for ServiceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GpuType {
    T4,
    L4,
    A100,
    H100,
    G4,
}

impl GpuType {
    pub fn all() -> [GpuType; 5] {
        [GpuType::T4, GpuType::L4, GpuType::A100, GpuType::H100, GpuType::G4]
    }

    pub fn as_cli_arg(&self) -> &'static str {
        match self {
            GpuType::T4 => "T4",
            GpuType::L4 => "L4",
            GpuType::A100 => "A100",
            GpuType::H100 => "H100",
            GpuType::G4 => "G4",
        }
    }

    pub fn vram_gb(&self) -> u32 {
        match self {
            GpuType::T4 => 16,
            GpuType::L4 => 24,
            GpuType::A100 => 40,
            GpuType::H100 => 80,
            GpuType::G4 => 96,
        }
    }

    /// Only T4 and A100 expose distinct Standard vs High-RAM shapes on Colab's
    /// `/tun/m/assign` endpoint; L4, H100, and G4 are single-shape accelerators
    /// where `shape=hm` causes HTTP 400 Bad Request.
    pub fn supports_high_mem(&self) -> bool {
        matches!(self, GpuType::T4 | GpuType::A100)
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "T4" => Some(GpuType::T4),
            "L4" => Some(GpuType::L4),
            "A100" => Some(GpuType::A100),
            "H100" => Some(GpuType::H100),
            "G4" => Some(GpuType::G4),
            _ => None,
        }
    }

    /// Computes ordered fallback GPUs when `requested` returns HTTP 503 (capacity unavailable).
    /// Only returns GPUs whose VRAM meets `min_vram_gb` and (when known) are in `eligible_gpus`.
    /// Prefers equal-or-higher VRAM tiers first so large models never silently OOM on smaller GPUs.
    pub fn fallback_candidates(
        requested: GpuType,
        min_vram_gb: u32,
        eligible_gpus: Option<&[GpuType]>,
    ) -> Vec<GpuType> {
        let all_by_vram = [
            GpuType::T4,
            GpuType::L4,
            GpuType::A100,
            GpuType::H100,
            GpuType::G4,
        ];
        let is_eligible = |gpu: GpuType| -> bool {
            if gpu == requested {
                return false;
            }
            if gpu.vram_gb() < min_vram_gb {
                return false;
            }
            match eligible_gpus {
                Some(list) if !list.is_empty() => list.contains(&gpu),
                _ => true,
            }
        };

        // 1. Equal or higher VRAM than requested (ascending VRAM: e.g. A100 -> H100 -> G4)
        let mut candidates: Vec<GpuType> = all_by_vram
            .iter()
            .copied()
            .filter(|g| g.vram_gb() >= requested.vram_gb() && is_eligible(*g))
            .collect();

        // 2. Lower VRAM than requested that still fits `min_vram_gb` (descending VRAM: e.g. L4 -> T4)
        let mut smaller: Vec<GpuType> = all_by_vram
            .iter()
            .copied()
            .filter(|g| g.vram_gb() < requested.vram_gb() && is_eligible(*g))
            .collect();
        smaller.reverse();
        candidates.extend(smaller);
        candidates
    }
}

impl fmt::Display for GpuType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_cli_arg())
    }
}

fn default_true() -> bool {
    true
}

fn default_idle_timeout() -> u64 {
    15
}

fn default_api_port() -> u16 {
    8765
}

fn default_mcp_port() -> u16 {
    8766
}

fn default_drive_cache_path() -> String {
    "/content/drive/MyDrive/colab-dashboard-cache".to_string()
}

fn default_language() -> String {
    "tr".to_string()
}

fn default_provision_retry_rounds() -> u32 {
    0
}

fn default_provision_retry_cooldown_secs() -> u64 {
    30
}

fn default_idle_alert_minutes() -> u32 {
    30
}

fn default_stall_alert_minutes() -> u32 {
    15
}

fn default_runway_alert_hours() -> f64 {
    12.0
}

fn default_job_log_dirs() -> Vec<String> {
    vec!["~/colab-runs".to_string()]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceConfig {
    pub selected_model_id: String,
    pub gpu: GpuType,
    #[serde(default)]
    pub high_mem: bool,
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_minutes: u64,
    pub local_port: u16,
    #[serde(default)]
    pub retry_gpus: Vec<GpuType>,
    /// Blender only: controls whether Google Drive is mounted on the VM.
    /// `None` = auto (mount natively via `colab drivemount` when `use_drive_cache` is on, or
    /// reuse an existing verified mount when off), `Some(false)` = never mount,
    /// `Some(true)` = always attempt native mount via `colab drivemount` (boot continues without
    /// Drive if mounting fails or is skipped in unattended mode).
    /// Serialized as `null` on purpose (no `skip_serializing_if`): `update_config` only accepts
    /// service fields that appear in the serialized defaults.
    #[serde(default)]
    pub mount_drive: Option<bool>,
    /// The GPU the user last picked for each model (model id -> choice). Memory only: `gpu` and
    /// `high_mem` above stay what a start uses; the UI copies a remembered choice into them when
    /// that model is selected again. Always serialized (see `mount_drive`).
    #[serde(default)]
    pub model_gpus: std::collections::BTreeMap<String, ModelGpuChoice>,
}

/// A remembered GPU choice for one model (see [`ServiceConfig::model_gpus`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelGpuChoice {
    pub gpu: GpuType,
    #[serde(default)]
    pub high_mem: bool,
}

impl ServiceConfig {
    pub fn default_for(service: ServiceId) -> Self {
        match service {
            // Defaults are official (vendor-aligned) releases; uncensored fine-tunes are opt-in.
            ServiceId::QwenVl => Self {
                selected_model_id: "qwen38-27b".to_string(),
                gpu: GpuType::A100,
                high_mem: false,
                idle_timeout_minutes: default_idle_timeout(),
                local_port: service.default_local_port(),
                retry_gpus: Vec::new(),
                mount_drive: None,
                model_gpus: Default::default(),
            },
            ServiceId::Flux => Self {
                selected_model_id: "krea-2-turbo-standard".to_string(),
                gpu: GpuType::A100,
                high_mem: false,
                idle_timeout_minutes: default_idle_timeout(),
                local_port: service.default_local_port(),
                retry_gpus: Vec::new(),
                mount_drive: None,
                model_gpus: Default::default(),
            },
            ServiceId::TtsTr => Self {
                selected_model_id: "coqui-xtts-v2-tr".to_string(),
                gpu: GpuType::T4,
                high_mem: false,
                idle_timeout_minutes: default_idle_timeout(),
                local_port: service.default_local_port(),
                retry_gpus: Vec::new(),
                mount_drive: None,
                model_gpus: Default::default(),
            },
            // L4 first; only T4 as capacity fallback (never the costly A100/H100, whose PTX JIT
            // for Cycles also takes minutes). Fallbacks are opt-in: an empty list means L4 only.
            ServiceId::Blender => Self {
                selected_model_id: BLENDER_DEFAULT_MODEL_ID.to_string(),
                gpu: GpuType::L4,
                high_mem: false,
                idle_timeout_minutes: default_idle_timeout(),
                local_port: service.default_local_port(),
                retry_gpus: vec![GpuType::T4],
                mount_drive: None,
                model_gpus: Default::default(),
            },
        }
    }
}

/// Default Blender build (catalog id) for new configs.
pub const BLENDER_DEFAULT_MODEL_ID: &str = "blender-5.2-lts";

/// The only `hf_repo` values a Blender start may use (`blender/<version>`). The worker downloads
/// exactly these builds from download.blender.org with pinned size and SHA-256.
pub const BLENDER_ALLOWED_HF_REPOS: &[&str] = &["blender/5.2.5", "blender/4.5.17"];

pub fn is_allowed_blender_repo(hf_repo: &str) -> bool {
    BLENDER_ALLOWED_HF_REPOS.contains(&hf_repo.trim())
}

/// Error for registering a custom model on a service that only runs built-in builds
/// (classified as `BLENDER_MODEL_NOT_ALLOWED`).
pub fn custom_model_not_allowed_message(service: ServiceId) -> String {
    format!(
        "{}: custom models cannot be added for `{service}`; only the built-in Blender LTS builds ({}) can run.",
        crate::errors::BLENDER_MODEL_NOT_ALLOWED_PREFIX,
        BLENDER_ALLOWED_HF_REPOS.join(", ")
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModelSource {
    #[default]
    HuggingFace,
    GoogleDrive,
}

impl ModelSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            ModelSource::HuggingFace => "hugging_face",
            ModelSource::GoogleDrive => "google_drive",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    pub service: ServiceId,
    pub name: String,
    pub hf_repo: String,
    /// Where model weights are loaded from (`hugging_face` by default, or `google_drive`).
    #[serde(default)]
    pub source: ModelSource,
    /// Normalized VM Google Drive path (`/content/drive/MyDrive/...`) when `source == GoogleDrive`.
    #[serde(default)]
    pub drive_path: Option<String>,
    /// Validated weight/runtime format hint (e.g. `transformers_safetensors`,
    /// `diffusers_safetensors`, `vits_safetensors`, `piper_onnx`).
    #[serde(default)]
    pub model_format: Option<String>,
    pub recommended_gpu: GpuType,
    #[serde(default)]
    pub vram_gb: f64,
    #[serde(default)]
    pub description_en: String,
    #[serde(default)]
    pub description_tr: String,
    #[serde(default)]
    pub supports_vision: bool,
    #[serde(default)]
    pub supports_voice_clone: bool,
    #[serde(default)]
    pub supports_image_reference: bool,
    #[serde(default)]
    pub max_reference_images: u8,
    #[serde(default)]
    pub default_voice: Option<String>,
    #[serde(default)]
    pub default_language: Option<String>,
    #[serde(default)]
    pub supported_languages: Vec<String>,
    #[serde(default)]
    pub default_lora: Option<String>,
    #[serde(default)]
    pub requires_hf_token: bool,
    /// Variant flag used for model labels. Capacity fallbacks
    /// never cross this line.
    #[serde(default)]
    pub uncensored: bool,
    #[serde(default = "default_true")]
    pub custom_allowed: bool,
    #[serde(default)]
    pub is_custom: bool,
    #[serde(default)]
    pub is_default: bool,
}

impl ModelEntry {
    /// Returns true when this model's weights live on Google Drive rather than Hugging Face.
    pub fn is_drive_source(&self) -> bool {
        self.source == ModelSource::GoogleDrive
            || self
                .drive_path
                .as_deref()
                .is_some_and(|p| !p.trim().is_empty())
            || self.hf_repo.trim().starts_with("drive:")
    }

    /// Returns the normalized `/content/drive/MyDrive/...` path for a Google Drive model.
    pub fn effective_drive_path(&self) -> Option<String> {
        if let Some(p) = self
            .drive_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(p.to_string());
        }
        if let Some(rel) = self.hf_repo.trim().strip_prefix("drive:") {
            let rel = rel.trim().trim_matches('/');
            if !rel.is_empty() {
                return Some(format!("/content/drive/MyDrive/{rel}"));
            }
        }
        None
    }
}

/// Which Colab runtime backend the app uses (CDX-4). `cli` is the existing
/// `google-colab-cli` flow (default); `connector` uses the notebook connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColabBackendKind {
    Cli,
    Connector,
}

impl Default for ColabBackendKind {
    fn default() -> Self {
        Self::Cli
    }
}

impl ColabBackendKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ColabBackendKind::Cli => "cli",
            ColabBackendKind::Connector => "connector",
        }
    }
}

/// External OpenAI-compatible or ComfyUI endpoint (CDX-5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalEndpointKind {
    Openai,
    Comfyui,
}

impl ExternalEndpointKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ExternalEndpointKind::Openai => "openai",
            ExternalEndpointKind::Comfyui => "comfyui",
        }
    }
}

/// One user-configured external endpoint. The API key itself is never in config.json: only the
/// `api_key_ref` name in the secrets store is persisted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalEndpoint {
    pub id: String,
    pub name: String,
    #[serde(default = "default_external_kind")]
    pub kind: ExternalEndpointKind,
    pub base_url: String,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub api_key_ref: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub health_check_path: Option<String>,
}

fn default_external_kind() -> ExternalEndpointKind {
    ExternalEndpointKind::Openai
}

pub fn slugify_external_id(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// True when `url` is a plain http/https URL with a non-empty host.
pub fn is_valid_http_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or("");
    !authority.is_empty() && !authority.contains(char::is_whitespace)
}

fn default_file_inputs_target() -> String {
    "workspace/inputs".to_string()
}

fn default_file_models_target() -> String {
    "workspace/models".to_string()
}

fn default_file_outputs_target() -> String {
    "outputs".to_string()
}

/// Destination directory mapping for the file center (CDX-2). Paths are worker-relative
/// (`workspace/...` or `outputs/...`); `drive_folder` is a Drive folder path (empty = My Drive root).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTargetsConfig {
    #[serde(default = "default_file_inputs_target")]
    pub inputs: String,
    #[serde(default = "default_file_models_target")]
    pub models: String,
    #[serde(default = "default_file_outputs_target")]
    pub outputs: String,
    #[serde(default)]
    pub drive_folder: Option<String>,
}

impl Default for FileTargetsConfig {
    fn default() -> Self {
        Self {
            inputs: default_file_inputs_target(),
            models: default_file_models_target(),
            outputs: default_file_outputs_target(),
            drive_folder: None,
        }
    }
}

fn valid_file_target(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !value.ends_with('/')
        && !value.contains('\\')
        && !value.chars().any(|c| (c as u32) < 0x20 || c == '\x7f')
        && value.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// Persisted configuration for per-service API keys (CDX-3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServiceApiKeysConfig {
    /// When true, per-service keys are accepted on their service's inference routes.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for ServiceApiKeysConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_api_port")]
    pub api_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default = "default_true")]
    pub auto_wake: bool,
    #[serde(default = "default_true")]
    pub fast_gpu_fallback: bool,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
    #[serde(default = "default_true")]
    pub notification_sound: bool,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default = "default_provision_retry_rounds")]
    pub provision_retry_rounds: u32,
    #[serde(default = "default_provision_retry_cooldown_secs")]
    pub provision_retry_cooldown_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hf_token: Option<String>,
    #[serde(default)]
    pub use_drive_cache: bool,
    #[serde(default = "default_drive_cache_path")]
    pub drive_cache_path: String,
    /// Optional user-owned Google OAuth client for desktop Google Drive access. Used only when a
    /// new desktop Drive login is made.
    #[serde(default)]
    pub drive_client_id: Option<String>,
    /// Secret of `drive_client_id`. Never logged; redacted in diagnostics exports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive_client_secret: Option<String>,
    #[serde(default)]
    pub daily_cu_limit: Option<f64>,
    #[serde(default)]
    pub session_cu_limit: Option<f64>,
    /// A machine that has been idle at least this long is listed in "needs attention".
    #[serde(default = "default_idle_alert_minutes")]
    pub idle_alert_minutes: u32,
    /// A running job whose log has been silent at least this long is listed as stalled.
    #[serde(default = "default_stall_alert_minutes")]
    pub stall_alert_minutes: u32,
    /// Compute units that run out within this many hours raise a critical alert.
    #[serde(default = "default_runway_alert_hours")]
    pub runway_alert_hours: f64,
    /// Folders whose `.log`, `.out` and `.err` files are tracked on the Jobs page.
    #[serde(default = "default_job_log_dirs")]
    pub job_log_dirs: Vec<String>,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub tutorial_completed: bool,
    #[serde(default)]
    pub onboarding_dismissed: bool,
    #[serde(default)]
    pub tutorial_sha: Option<String>,
    #[serde(default)]
    pub completed_tour_sections: Vec<String>,
    #[serde(default = "default_true")]
    pub mcp_enabled: bool,
    #[serde(default = "default_mcp_port")]
    pub mcp_port: u16,
    #[serde(default)]
    pub mcp_require_approval: bool,
    /// User-configured external OpenAI-compatible or ComfyUI endpoints (CDX-5).
    #[serde(default)]
    pub external_endpoints: Vec<ExternalEndpoint>,
    /// File center destination directories (CDX-2).
    #[serde(default)]
    pub file_targets: FileTargetsConfig,
    /// Base URL of a running video worker (`colab-workers/video_server.py`) for the async
    /// `/openai/v1/videos` API (CDX-8). `None` disables video generation.
    #[serde(default)]
    pub video_worker_url: Option<String>,
    /// Colab runtime backend (CDX-4): existing CLI (default) or notebook connector.
    #[serde(default)]
    pub backend: ColabBackendKind,
    /// Connector runtime base URL (HTTPS/HTTP), separate from the notebook URL.
    #[serde(default)]
    pub connector_runtime_url: Option<String>,
    /// Connector notebook URL (where the generated notebook lives).
    #[serde(default)]
    pub connector_notebook_url: Option<String>,
    /// Google OAuth client id that the connector ID token `aud` must equal.
    #[serde(default)]
    pub connector_client_id: Option<String>,
    /// Google account `sub` the connector ID token must belong to.
    #[serde(default)]
    pub connector_account_sub: Option<String>,
    /// JWKS URL for ID token verification (defaults to Google's certs).
    #[serde(default)]
    pub connector_jwks_url: Option<String>,
    /// Per-service API keys (CDX-3). Values live in the OS keychain (or the 0600 fallback),
    /// never in config.json; only this toggle is persisted.
    #[serde(default)]
    pub service_api_keys: ServiceApiKeysConfig,
    #[serde(default)]
    pub services: HashMap<ServiceId, ServiceConfig>,
    #[serde(default)]
    pub custom_models: Vec<ModelEntry>,
    /// Keys this build does not know about (written by a newer version). Preserved on save so a
    /// rollback followed by a roll-forward does not silently drop the newer version's settings.
    #[serde(flatten)]
    pub unknown_fields: serde_json::Map<String, serde_json::Value>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let mut services = HashMap::new();
        for svc in ServiceId::all() {
            services.insert(svc, ServiceConfig::default_for(svc));
        }
        Self {
            api_port: default_api_port(),
            api_key: None,
            auto_wake: true,
            fast_gpu_fallback: true,
            close_to_tray: true,
            notifications_enabled: true,
            notification_sound: true,
            auto_check_updates: true,
            provision_retry_rounds: default_provision_retry_rounds(),
            provision_retry_cooldown_secs: default_provision_retry_cooldown_secs(),
            hf_token: None,
            use_drive_cache: false,
            drive_cache_path: default_drive_cache_path(),
            drive_client_id: None,
            drive_client_secret: None,
            daily_cu_limit: None,
            session_cu_limit: None,
            idle_alert_minutes: default_idle_alert_minutes(),
            stall_alert_minutes: default_stall_alert_minutes(),
            runway_alert_hours: default_runway_alert_hours(),
            job_log_dirs: default_job_log_dirs(),
            language: default_language(),
            tutorial_completed: false,
            onboarding_dismissed: false,
            tutorial_sha: None,
            completed_tour_sections: Vec::new(),
            mcp_enabled: true,
            mcp_port: default_mcp_port(),
            mcp_require_approval: false,
            external_endpoints: Vec::new(),
            file_targets: FileTargetsConfig::default(),
            video_worker_url: None,
            backend: ColabBackendKind::default(),
            connector_runtime_url: None,
            connector_notebook_url: None,
            connector_client_id: None,
            connector_account_sub: None,
            connector_jwks_url: None,
            service_api_keys: ServiceApiKeysConfig::default(),
            services,
            custom_models: Vec::new(),
            unknown_fields: serde_json::Map::new(),
        }
    }
}

/// Returns the fast L4/T4-compatible fallback model ID when an A100/H100 model hits
/// repeated HTTP 503 capacity errors under `fast_gpu_fallback`.
/// Vision capabilities are preserved for `QwenVl` (never falls back to text-only models).
pub fn fast_tier_fallback_model_id<'a>(
    service: ServiceId,
    current_model_id: &str,
    catalog: &'a [ModelEntry],
) -> Option<&'a str> {
    let current = catalog.iter().find(|m| m.service == service && m.id == current_model_id)?;
    if current.hf_repo.starts_with("BILGEM-AI/") {
        return None;
    }
    let target = match service {
        ServiceId::Flux if current.vram_gb > 24.0
            || current.hf_repo == "unsloth/Krea-2-Turbo"
            || current.id == "flux-2-dev-bnb-4bit" => "krea-2-turbo-bnb-4bit-standard",
        ServiceId::QwenVl if current.supports_vision && current.vram_gb >= 20.0 => "gemma-4-12b-it",
        _ => return None,
    };
    if !current.uncensored {
        return Some(target);
    }
    // Local variants must never silently switch to a standard model.
    catalog.iter().find(|m| {
        m.service == service && m.uncensored && m.id != current.id
            && m.recommended_gpu == GpuType::L4 && m.vram_gb < current.vram_gb
            && (!current.supports_vision || m.supports_vision)
    }).map(|m| m.id.as_str())
}

fn normalize_external_endpoints(entries: Vec<ExternalEndpoint>) -> Vec<ExternalEndpoint> {
    let mut out: Vec<ExternalEndpoint> = Vec::new();
    let mut seen_ids: Vec<String> = Vec::new();
    for mut e in entries {
        e.name = e.name.trim().to_string();
        e.base_url = e.base_url.trim().trim_end_matches('/').to_string();
        let id_source = if e.id.trim().is_empty() { &e.name } else { &e.id };
        e.id = slugify_external_id(id_source);
        if e.id.is_empty() || e.name.is_empty() || !is_valid_http_url(&e.base_url) {
            continue;
        }
        if seen_ids.iter().any(|id| id == &e.id) {
            continue;
        }
        seen_ids.push(e.id.clone());
        e.model_id = e
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string);
        e.api_key_ref = e
            .api_key_ref
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(str::to_string);
        e.health_check_path = e
            .health_check_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| if p.starts_with('/') { p.to_string() } else { format!("/{p}") });
        out.push(e);
    }
    out
}

impl AppConfig {
    /// Syncs the stored tutorial SHA. If it differs from `sha`, resets all completed tour sections.
    pub fn sync_tutorial_sha(&mut self, sha: &str) -> bool {
        if self.tutorial_sha.as_deref() != Some(sha) {
            self.completed_tour_sections.clear();
            self.tutorial_completed = false;
            self.tutorial_sha = Some(sha.to_string());
            true
        } else {
            false
        }
    }

    pub fn complete_tour_section(&mut self, section: &str, sha: &str) {
        self.tutorial_sha = Some(sha.to_string());
        if !self.completed_tour_sections.iter().any(|s| s == section) {
            self.completed_tour_sections.push(section.to_string());
        }
    }

    /// Adds `model` to `custom_models`, replacing any existing entry with the same id in place.
    pub fn upsert_custom_model(&mut self, model: ModelEntry) {
        if let Some(existing) = self.custom_models.iter_mut().find(|m| m.id == model.id) {
            *existing = model;
        } else {
            self.custom_models.push(model);
        }
    }

    pub fn reset_tutorials(&mut self, sha: &str) {
        self.completed_tour_sections.clear();
        self.tutorial_completed = false;
        self.tutorial_sha = Some(sha.to_string());
    }
    /// Ensures every core service exists (older configs gain new services with defaults), trims optional keys, and normalizes defaults.
    pub fn normalize(&mut self) {
        for svc in ServiceId::all() {
            let entry = self
                .services
                .entry(svc)
                .or_insert_with(|| ServiceConfig::default_for(svc));
            if !entry.gpu.supports_high_mem() {
                entry.high_mem = false;
            }
            let primary = entry.gpu;
            let mut deduped = Vec::with_capacity(entry.retry_gpus.len());
            for g in &entry.retry_gpus {
                if *g != primary && !deduped.contains(g) {
                    deduped.push(*g);
                }
            }
            entry.retry_gpus = deduped;
        }
        self.api_key = self
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if self.language != "tr" && self.language != "en" {
            self.language = "tr".to_string();
        }
        if self.drive_cache_path.trim().is_empty() {
            self.drive_cache_path = default_drive_cache_path();
        }
        for field in [&mut self.drive_client_id, &mut self.drive_client_secret] {
            *field = field
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        // The guardrail only enforces limits > 0; a persisted 0/negative/NaN limit means
        // "unlimited", exactly as the UI saves it (None).
        for limit in [&mut self.daily_cu_limit, &mut self.session_cu_limit] {
            if limit.is_some_and(|v| !(v.is_finite() && v > 0.0)) {
                *limit = None;
            }
        }
        // Alert thresholds and job log folders: unusable values fall back to the defaults so
        // the attention panel and the Jobs page always have a working configuration.
        if self.idle_alert_minutes == 0 {
            self.idle_alert_minutes = default_idle_alert_minutes();
        }
        if self.stall_alert_minutes == 0 {
            self.stall_alert_minutes = default_stall_alert_minutes();
        }
        if !(self.runway_alert_hours.is_finite() && self.runway_alert_hours > 0.0) {
            self.runway_alert_hours = default_runway_alert_hours();
        }
        self.runway_alert_hours = self.runway_alert_hours.min(8760.0);
        let mut dirs: Vec<String> = Vec::new();
        for dir in &self.job_log_dirs {
            let trimmed = dir.trim();
            if !trimmed.is_empty() && !dirs.iter().any(|d| d == trimmed) {
                dirs.push(trimmed.to_string());
            }
        }
        self.job_log_dirs = if dirs.is_empty() {
            default_job_log_dirs()
        } else {
            dirs
        };
        self.external_endpoints = normalize_external_endpoints(std::mem::take(&mut self.external_endpoints));
        for (value, default) in [
            (&mut self.file_targets.inputs, default_file_inputs_target()),
            (&mut self.file_targets.models, default_file_models_target()),
            (&mut self.file_targets.outputs, default_file_outputs_target()),
        ] {
            *value = value.trim().trim_end_matches('/').to_string();
            if !valid_file_target(value) {
                *value = default;
            }
        }
        self.file_targets.drive_folder = self
            .file_targets
            .drive_folder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        for field in [
            &mut self.video_worker_url,
            &mut self.connector_runtime_url,
            &mut self.connector_notebook_url,
            &mut self.connector_jwks_url,
        ] {
            *field = field
                .as_deref()
                .map(|s| s.trim().trim_end_matches('/'))
                .filter(|s| !s.is_empty() && is_valid_http_url(s))
                .map(str::to_string);
        }
        for field in [
            &mut self.connector_client_id,
            &mut self.connector_account_sub,
        ] {
            *field = field
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if self.api_port == 0 {
            self.api_port = default_api_port();
        }
        if self.mcp_port == 0 {
            self.mcp_port = default_mcp_port();
        }
    }

    pub fn generate_local_api_key() -> String {
        format!("sk-colab-{}", uuid::Uuid::new_v4().simple())
    }

    pub fn app_config_dir() -> PathBuf {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("colab-dashboard")
    }

    pub fn config_file_path() -> PathBuf {
        Self::app_config_dir().join("config.json")
    }

    pub fn load() -> Self {
        Self::load_with_migration(&Self::config_file_path())
    }

    pub(crate) fn load_with_migration(path: &Path) -> Self {
        if !path.exists() {
            let mut cfg = AppConfig {
                api_key: Some(Self::generate_local_api_key()),
                ..Default::default()
            };
            cfg.normalize();
            if let Err(e) = cfg.save_with_secrets_to_path(path) {
                tracing::warn!(error = %e, "config.first_run_save_failed");
            }
            return cfg;
        }
        let cfg = Self::load_from_path(path);
        // Migrate legacy plaintext secrets out of config.json (CDX-3).
        let legacy = std::fs::read_to_string(path)
            .ok()
            .is_some_and(|raw| raw_config_has_plaintext_secret(&raw));
        if legacy {
            if let Err(e) = cfg.save_with_secrets_to_path(path) {
                tracing::warn!(error = %e, "config.secret_migration_failed");
            }
        }
        cfg
    }

    #[cfg(test)]
    pub(crate) fn load_or_init_first_run_at(path: &Path) -> Self {
        if !path.exists() {
            let mut cfg = AppConfig {
                api_key: Some(Self::generate_local_api_key()),
                ..Default::default()
            };
            cfg.normalize();
            let _ = cfg.save_with_secrets_to_path(path);
            return cfg;
        }
        Self::load_from_path(path)
    }

    pub fn load_from_path(path: &Path) -> Self {
        let raw = std::fs::read_to_string(path).ok();
        let mut cfg = match raw.as_deref() {
            Some(raw) => match serde_json::from_str::<AppConfig>(raw) {
                Ok(parsed) => parsed,
                Err(e) => match salvage_config(path, raw) {
                    Some(salvaged) => salvaged,
                    None => {
                        quarantine_corrupt_json(path, &format!("config.json parse error: {e}"));
                        AppConfig::default()
                    }
                },
            },
            None => AppConfig::default(),
        };
        cfg.normalize();
        hydrate_config_from_sibling_secrets(&mut cfg, path, raw.as_deref());
        cfg
    }

    /// Saves using the app's secrets store: secret fields are mirrored into the OS keychain (or
    /// the 0600 fallback file) and never written to `config.json`.
    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_file_path();
        let result = self.save_with_secrets_to_path(&path);
        if let Some(parent) = path.parent() {
            tighten_private_dir(parent);
        }
        result
    }

    pub fn save_with_secrets_to_path(&self, path: &Path) -> Result<(), String> {
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let store = crate::secrets::SecretsStore::new(dir);
        store.sync_config_secrets(self)?;
        let mut redacted = self.clone();
        redacted.api_key = None;
        redacted.hf_token = None;
        redacted.drive_client_secret = None;
        redacted.save_to_path(path)
    }

    /// Raw serialization, including whatever secret fields are set. Only for tests and explicit
    /// export paths; app persistence goes through [`Self::save_with_secrets_to_path`].
    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {e}"))?;
        write_file_atomic(path, json.as_bytes())
    }
}

fn raw_config_has_plaintext_secret(raw: &str) -> bool {
    let Ok(serde_json::Value::Object(obj)) = serde_json::from_str::<serde_json::Value>(raw) else {
        return false;
    };
    ["api_key", "hf_token", "drive_client_secret"].iter().any(|key| {
        obj.get(*key)
            .and_then(|v| v.as_str())
            .is_some_and(|v| !v.trim().is_empty())
    })
}

/// Fills secret fields from the sibling secrets store. A field explicitly present as `null` or
/// an empty string in the config file means "cleared by the user" and is not restored.
fn hydrate_config_from_sibling_secrets(cfg: &mut AppConfig, path: &Path, raw: Option<&str>) {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let store = crate::secrets::SecretsStore::new(dir);
    let raw_val = raw.and_then(|r| serde_json::from_str::<serde_json::Value>(r).ok());
    let explicitly_cleared = |name: &str| -> bool {
        raw_val
            .as_ref()
            .and_then(|v| v.get(name))
            .is_some_and(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()))
    };
    if !explicitly_cleared("api_key") && cfg.api_key.is_none() {
        cfg.api_key = store
            .get("api_key")
            .ok()
            .flatten()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
    }
    if !explicitly_cleared("hf_token") && cfg.hf_token.is_none() {
        cfg.hf_token = store
            .get("hf_token")
            .ok()
            .flatten()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
    }
    if !explicitly_cleared("drive_client_secret") && cfg.drive_client_secret.is_none() {
        cfg.drive_client_secret = store
            .get("drive_client_secret")
            .ok()
            .flatten()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
    }
}

/// Crash-safe replace: write to a unique sibling temp file, fsync it, rename over `path`.
/// Readers see either the old or the new complete file; the temp file is removed on failure.
///
/// On unix the temp file is created exclusively with mode 0600 (so the final file is 0600 and a
/// previously world-readable file is replaced by a private one), and any directories created on
/// the way are 0700. The pre-existing parent directory is left untouched (it may be `/tmp`).
pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        create_private_dir_all(parent)
            .map_err(|e| format!("Failed to create data directory: {e}"))?;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("dat");
    let tmp = path.with_extension(format!("{ext}.tmp.{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut f = create_private_file(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    result.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Failed to write `{}`: {e}", path.display())
    })
}

#[cfg(unix)]
fn create_private_file(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private_file(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

/// `create_dir_all` that makes every directory it creates 0700 on unix.
fn create_private_dir_all(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Tightens an existing app data directory to 0700 (unix, owned by the current user only).
fn tighten_private_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if let Ok(meta) = std::fs::metadata(dir) {
            if meta.is_dir()
                && meta.uid() == current_uid()
                && meta.permissions().mode() & 0o077 != 0
            {
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
}

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// Rollback safety: a config written by a newer build may hold values this build cannot parse
/// (e.g. a GPU type added later). Instead of discarding the whole file, keep every key/service/
/// custom model that still parses, fall back to defaults for the rest, and keep a verbatim copy
/// of the original next to it. Returns `None` when the file is not a JSON object at all.
fn salvage_config(path: &Path, raw: &str) -> Option<AppConfig> {
    let serde_json::Value::Object(obj) = serde_json::from_str::<serde_json::Value>(raw).ok()?
    else {
        return None;
    };
    let parses = |k: &str, v: &serde_json::Value| -> bool {
        let mut m = serde_json::Map::new();
        m.insert(k.to_string(), v.clone());
        serde_json::from_value::<AppConfig>(serde_json::Value::Object(m)).is_ok()
    };
    let mut kept = serde_json::Map::new();
    let mut dropped: Vec<String> = Vec::new();
    for (k, v) in &obj {
        if parses(k, v) {
            kept.insert(k.clone(), v.clone());
            continue;
        }
        match (k.as_str(), v) {
            ("services", serde_json::Value::Object(map)) => {
                let mut ok = serde_json::Map::new();
                for (sk, sv) in map {
                    let mut probe = serde_json::Map::new();
                    probe.insert(sk.clone(), sv.clone());
                    if parses(k, &serde_json::Value::Object(probe)) {
                        ok.insert(sk.clone(), sv.clone());
                    } else {
                        dropped.push(format!("services.{sk}"));
                    }
                }
                kept.insert(k.clone(), serde_json::Value::Object(ok));
            }
            ("custom_models", serde_json::Value::Array(items)) => {
                let ok: Vec<_> = items
                    .iter()
                    .filter(|it| parses(k, &serde_json::Value::Array(vec![(*it).clone()])))
                    .cloned()
                    .collect();
                if ok.len() != items.len() {
                    dropped.push(format!("custom_models ({} entries)", items.len() - ok.len()));
                }
                kept.insert(k.clone(), serde_json::Value::Array(ok));
            }
            _ => dropped.push(k.clone()),
        }
    }
    let cfg = serde_json::from_value::<AppConfig>(serde_json::Value::Object(kept)).ok()?;
    let ts = chrono::Utc::now().timestamp_millis();
    let backup = path.with_file_name(format!(
        "{}.unreadable.{ts}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("config.json")
    ));
    let backup_ok = std::fs::write(&backup, raw).is_ok();
    tracing::warn!(
        dropped = ?dropped,
        backup_saved = backup_ok,
        "config.salvaged_unreadable_values: kept parsable settings, reset the rest to defaults"
    );
    Some(cfg)
}

pub(crate) fn quarantine_corrupt_json(path: &Path, reason: &str) {
    let ts = chrono::Utc::now().timestamp_millis();
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data.json");
    let backup = path.with_file_name(format!("{file_name}.corrupt.{ts}"));
    match std::fs::rename(path, &backup) {
        Ok(()) => {
            tracing::error!(
                file = file_name,
                backup = %backup.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                reason,
                "config.quarantined_corrupt_file"
            );
        }
        Err(e) => {
            tracing::error!(
                file = file_name,
                error = %e,
                reason,
                "config.quarantine_failed"
            );
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum CatalogFileFormat {
    Array(Vec<ModelEntry>),
    Wrapped { models: Vec<ModelEntry> },
}

/// Files from `colab-workers/` that the app reads locally or uploads to Colab VMs.
///
/// Installed bundles (deb/AppImage/NSIS/MSI) do not ship the `colab-workers/` directory, so
/// they are compiled into the binary and materialised on disk when no checkout is found.
pub(crate) const EMBEDDED_WORKER_FILES: &[(&str, &str)] = &[
    (
        "qwen_vl_server.py",
        include_str!("../../colab-workers/qwen_vl_server.py"),
    ),
    (
        "flux_server.py",
        include_str!("../../colab-workers/flux_server.py"),
    ),
    (
        "tts_turkish_server.py",
        include_str!("../../colab-workers/tts_turkish_server.py"),
    ),
    (
        "blender_server.py",
        include_str!("../../colab-workers/blender_server.py"),
    ),
    (
        "cache_staging.py",
        include_str!("../../colab-workers/cache_staging.py"),
    ),
    (
        "models_catalog.json",
        include_str!("../../colab-workers/models_catalog.json"),
    ),
];

/// Environment variable that points at a developer-supplied `colab-workers` directory.
pub(crate) const WORKERS_DIR_ENV: &str = "COLAB_DASHBOARD_WORKERS_DIR";

/// Locates the `colab-workers` directory (D12/S21).
///
/// Release builds (`custom-protocol`) only use the copy embedded in the binary, unless the
/// developer override `COLAB_DASHBOARD_WORKERS_DIR` is set. Dev builds additionally search a
/// checkout next to the working directory or executable. Every on-disk candidate must be owned by
/// the current user, not group/world writable, and hold all worker files; anything else is
/// ignored in favour of the embedded copy (these files are uploaded to VMs that hold tokens).
pub fn locate_workers_dir() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok();
    let exe = std::env::current_exe().ok();
    let override_dir = std::env::var_os(WORKERS_DIR_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    resolve_workers_dir_with(
        cwd.as_deref(),
        exe.as_deref(),
        &embedded_workers_dest(),
        override_dir.as_deref(),
        cfg!(feature = "custom-protocol"),
    )
}

#[cfg(test)]
pub(crate) fn resolve_workers_dir(
    cwd: Option<&Path>,
    exe: Option<&Path>,
    embedded_dest: &Path,
) -> Option<PathBuf> {
    resolve_workers_dir_with(cwd, exe, embedded_dest, None, false)
}

/// True when `dir` is a directory we can trust as a source of worker scripts.
fn is_trusted_workers_dir(dir: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(dir) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if meta.uid() != current_uid() || meta.permissions().mode() & 0o022 != 0 {
            return false;
        }
        // The files themselves are what gets uploaded: refuse writable-by-others scripts too.
        for (name, _) in EMBEDDED_WORKER_FILES {
            let Ok(fm) = std::fs::metadata(dir.join(name)) else {
                return false;
            };
            if !fm.is_file() || fm.uid() != current_uid() || fm.permissions().mode() & 0o022 != 0 {
                return false;
            }
        }
        true
    }
    #[cfg(not(unix))]
    {
        EMBEDDED_WORKER_FILES
            .iter()
            .all(|(name, _)| dir.join(name).is_file())
    }
}

pub(crate) fn resolve_workers_dir_with(
    cwd: Option<&Path>,
    exe: Option<&Path>,
    embedded_dest: &Path,
    override_dir: Option<&Path>,
    release: bool,
) -> Option<PathBuf> {
    if let Some(dir) = override_dir {
        if is_trusted_workers_dir(dir) {
            return Some(dir.to_path_buf());
        }
        tracing::warn!(
            "{WORKERS_DIR_ENV}={} is not a trusted worker directory (missing files, not owned by you, or group/world writable); using the embedded workers",
            dir.display()
        );
    }
    if !release {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(cwd) = cwd {
            candidates.push(cwd.join("colab-workers"));
            if let Some(parent) = cwd.parent() {
                candidates.push(parent.join("colab-workers"));
            }
        }
        if let Some(exe) = exe {
            for ancestor in exe.ancestors().take(5) {
                candidates.push(ancestor.join("colab-workers"));
            }
        }
        if let Some(found) = candidates.into_iter().find(|p| is_trusted_workers_dir(p)) {
            return Some(found);
        }
    }
    materialize_embedded_workers(embedded_dest).ok()
}

fn embedded_workers_dest() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!(
            "colab-dashboard-test-workers-{}",
            std::process::id()
        ));
    }
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("colab-dashboard")
        .join(format!("colab-workers-{}", env!("CARGO_PKG_VERSION")))
}

/// Writes the embedded worker files into `dest` (only those missing or different), each via
/// temp file + rename so concurrent service starts never observe a partial script.
pub(crate) fn materialize_embedded_workers(dest: &Path) -> std::io::Result<PathBuf> {
    create_private_dir_all(dest)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let meta = std::fs::metadata(dest)?;
        if meta.uid() != current_uid() || meta.permissions().mode() & 0o022 != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("embedded workers dir {} is not private to this user", dest.display()),
            ));
        }
    }
    for (name, content) in EMBEDDED_WORKER_FILES {
        let path = dest.join(name);
        if std::fs::read(&path).ok().as_deref() == Some(content.as_bytes()) {
            continue;
        }
        let tmp = dest.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, content)?;
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    Ok(dest.to_path_buf())
}

/// Loads the built-in catalog from `colab-workers/models_catalog.json` if present,
/// falling back to curated defaults, and appends user `custom_models`.
pub fn load_merged_catalog(custom_models: &[ModelEntry]) -> Vec<ModelEntry> {
    let mut catalog = load_base_catalog();
    // Read only at runtime. Packaged binaries have no source checkout beside target/.
    if let Some(path) = std::env::var_os("COLAB_DASHBOARD_LOCAL_CATALOG").map(PathBuf::from)
        .or_else(|| {
            let exe = std::env::current_exe().ok()?;
            let target = exe.ancestors().find(|p| p.ends_with("src-tauri/target"))?;
            Some(target.parent()?.parent()?.join("colab-workers/models_catalog.local.json"))
        })
    {
        if let Ok(raw) = std::fs::read_to_string(path) {
            match parse_catalog_json(&raw) {
                Ok(entries) => append_local_models(&mut catalog, entries),
                Err(err) => eprintln!("Invalid local model catalog: {err}"),
            }
        }
    }
    for custom in custom_models {
        let mut entry = custom.clone();
        entry.is_custom = true;
        if let Some(existing) = catalog.iter_mut().find(|m| m.id == entry.id) {
            *existing = entry;
        } else {
            catalog.push(entry);
        }
    }
    catalog
}

fn append_local_models(catalog: &mut Vec<ModelEntry>, entries: Vec<ModelEntry>) {
    for mut entry in entries {
        if entry.id.trim().is_empty() || entry.service == ServiceId::Blender
            || catalog.iter().any(|m| m.id == entry.id) {
            continue;
        }
        entry.is_default = false;
        catalog.push(entry);
    }
}

pub fn load_base_catalog() -> Vec<ModelEntry> {
    if let Some(dir) = locate_workers_dir() {
        let path = dir.join("models_catalog.json");
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(parsed) = parse_catalog_json(&raw) {
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }
    }
    fallback_catalog()
}

pub fn parse_catalog_json(raw: &str) -> Result<Vec<ModelEntry>, serde_json::Error> {
    let parsed: CatalogFileFormat = serde_json::from_str(raw)?;
    Ok(match parsed {
        CatalogFileFormat::Array(list) => list,
        CatalogFileFormat::Wrapped { models } => models,
    })
}

fn fallback_catalog() -> Vec<ModelEntry> {
    vec![
        ModelEntry {
            id: "qwen38-27b".to_string(),
            service: ServiceId::QwenVl,
            name: "Qwen3.8 27B (Official, Vision)".to_string(),
            hf_repo: "Qwen/Qwen3.8-27B".to_string(),
            source: ModelSource::HuggingFace,
            drive_path: None,
            model_format: None,
            recommended_gpu: GpuType::A100,
            vram_gb: 20.0,
            description_en: "Official Qwen3.8 27B vision-language model (4-bit on A100, BF16 on H100).".to_string(),
            description_tr: "Resmî Qwen3.8 27B görsel-dil modeli (A100'de 4-bit, H100'de BF16).".to_string(),
            supports_vision: true,
            supports_voice_clone: false,
            supports_image_reference: false,
            max_reference_images: 0,
            default_voice: None,
            default_language: None,
            supported_languages: Vec::new(),
            default_lora: None,
            requires_hf_token: false,
            uncensored: false,
            custom_allowed: true,
            is_custom: false,
            is_default: true,
        },
        ModelEntry {
            id: "krea-2-turbo-standard".to_string(),
            service: ServiceId::Flux,
            name: "Krea 2 Turbo (Standard, A100)".to_string(),
            hf_repo: "unsloth/Krea-2-Turbo".to_string(),
            source: ModelSource::HuggingFace,
            drive_path: None,
            model_format: None,
            recommended_gpu: GpuType::A100,
            vram_gb: 34.0,
            description_en: "8-step Krea 2 Turbo as released, without an adapter.".to_string(),
            description_tr: "LoRA olmadan, yayımlandığı haliyle 8 adımlı Krea 2 Turbo.".to_string(),
            supports_vision: false,
            supports_voice_clone: false,
            supports_image_reference: true,
            max_reference_images: 4,
            default_voice: None,
            default_language: None,
            supported_languages: Vec::new(),
            default_lora: Some("none".to_string()),
            requires_hf_token: false,
            uncensored: false,
            custom_allowed: true,
            is_custom: false,
            is_default: true,
        },
        ModelEntry {
            id: "flux-2-dev-bnb-4bit".to_string(),
            service: ServiceId::Flux,
            name: "FLUX.2-dev (4-bit NF4, Ungated)".to_string(),
            hf_repo: "diffusers/FLUX.2-dev-bnb-4bit".to_string(),
            source: ModelSource::HuggingFace,
            drive_path: None,
            model_format: None,
            recommended_gpu: GpuType::A100,
            vram_gb: 24.0,
            description_en: "Pre-quantized 4-bit FLUX.2-dev image generator with safety checker disabled.".to_string(),
            description_tr: "Güvenlik filtresi kapalı, 4-bit nicelenmiş FLUX.2-dev görsel üretici.".to_string(),
            supports_vision: false,
            supports_voice_clone: false,
            supports_image_reference: true,
            max_reference_images: 4,
            default_voice: None,
            default_language: None,
            supported_languages: Vec::new(),
            default_lora: None,
            requires_hf_token: false,
            uncensored: false,
            custom_allowed: true,
            is_custom: false,
            is_default: false,
        },
        ModelEntry {
            id: "coqui-xtts-v2-tr".to_string(),
            service: ServiceId::TtsTr,
            name: "Coqui XTTS-v2 (17 Languages + Voice Clone)".to_string(),
            hf_repo: "coqui/XTTS-v2".to_string(),
            source: ModelSource::HuggingFace,
            drive_path: None,
            model_format: None,
            recommended_gpu: GpuType::T4,
            vram_gb: 4.0,
            description_en: "High-quality multilingual TTS supporting 17 languages with zero-shot voice cloning.".to_string(),
            description_tr: "Türkçe dahil 17 dilde sıfır-atış ses klonlama destekli yüksek kaliteli TTS modeli.".to_string(),
            supports_vision: false,
            supports_voice_clone: true,
            supports_image_reference: false,
            max_reference_images: 0,
            default_voice: Some("Claribel Dervla".to_string()),
            default_language: Some("tr".to_string()),
            supported_languages: [
                "tr", "en", "es", "fr", "de", "it", "pt", "pl", "ru", "nl", "cs", "ar", "zh",
                "hu", "ko", "ja", "hi",
            ]
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
            default_lora: None,
            requires_hf_token: false,
            uncensored: false,
            custom_allowed: true,
            is_custom: false,
            is_default: false,
        },
        blender_fallback_entry(
            BLENDER_DEFAULT_MODEL_ID,
            "Blender 5.2 LTS",
            "blender/5.2.5",
            GpuType::L4,
            8.0,
            "Headless Blender 5.2.5 LTS with GPU Cycles (OptiX/CUDA).",
            "GPU Cycles (OptiX/CUDA) destekli başsız Blender 5.2.5 LTS.",
        ),
        blender_fallback_entry(
            "blender-4.5-lts",
            "Blender 4.5 LTS",
            "blender/4.5.17",
            GpuType::T4,
            6.0,
            "Headless Blender 4.5.17 LTS backup build with GPU Cycles.",
            "GPU Cycles destekli başsız Blender 4.5.17 LTS yedek sürümü.",
        ),
    ]
}

fn blender_fallback_entry(
    id: &str,
    name: &str,
    hf_repo: &str,
    recommended_gpu: GpuType,
    vram_gb: f64,
    description_en: &str,
    description_tr: &str,
) -> ModelEntry {
    ModelEntry {
        id: id.to_string(),
        service: ServiceId::Blender,
        name: name.to_string(),
        hf_repo: hf_repo.to_string(),
        source: ModelSource::HuggingFace,
        drive_path: None,
        model_format: None,
        recommended_gpu,
        vram_gb,
        description_en: description_en.to_string(),
        description_tr: description_tr.to_string(),
        supports_vision: false,
        supports_voice_clone: false,
        supports_image_reference: false,
        max_reference_images: 0,
        default_voice: None,
        default_language: None,
        supported_languages: Vec::new(),
        default_lora: None,
        requires_hf_token: false,
        uncensored: false,
        custom_allowed: false,
        is_custom: false,
        is_default: false,
    }
}

/// File name of the Blender gateway key inside the app config dir. Kept out of `config.json`
/// so the config commands, diagnostics export and downgrade salvage can never leak or drop it.
pub const BLENDER_API_KEY_FILE: &str = "blender_api_key";

fn is_plausible_api_key(key: &str) -> bool {
    key.len() >= 16 && key.len() <= 512 && key.chars().all(|c| c.is_ascii_graphic())
}

/// Returns the Blender gateway key stored in `<dir>/blender_api_key`, creating it on first use.
///
/// The file is written as temp file (created exclusively, mode 0600 on unix) -> fsync -> rename,
/// inside a 0700 directory. An existing valid key is returned unchanged (its mode is tightened
/// to 0600 if needed); an empty, unreadable, non-ASCII or symlinked file is replaced with a new
/// key and a warning is logged.
pub fn ensure_blender_api_key(dir: &Path) -> Result<String, String> {
    use std::io::Write;

    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Failed to create `{}`: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("Failed to restrict `{}`: {e}", dir.display()))?;
    }

    let path = dir.join(BLENDER_API_KEY_FILE);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_file() => match std::fs::read_to_string(&path) {
            Ok(raw) if is_plausible_api_key(raw.trim()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if meta.permissions().mode() & 0o077 != 0 {
                        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                            .map_err(|e| {
                                format!("Failed to restrict `{}`: {e}", path.display())
                            })?;
                    }
                }
                return Ok(raw.trim().to_string());
            }
            Ok(_) => tracing::warn!("blender_api_key.invalid_content_regenerating"),
            Err(e) => tracing::warn!(error = %e, "blender_api_key.unreadable_regenerating"),
        },
        Ok(_) => tracing::warn!("blender_api_key.not_a_regular_file_regenerating"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Failed to inspect `{}`: {e}", path.display())),
    }

    let key = AppConfig::generate_local_api_key();
    let tmp = dir.join(format!(".{BLENDER_API_KEY_FILE}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(key.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &path)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed to write `{}`: {e}", path.display()));
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    #[test]
    fn upsert_custom_model_replaces_by_id_in_place_or_appends() {
        let base = super::fallback_catalog().remove(0);
        let entry = |id: &str, repo: &str| super::ModelEntry {
            id: id.to_string(),
            hf_repo: repo.to_string(),
            ..base.clone()
        };
        let mut cfg = super::AppConfig::default();
        cfg.upsert_custom_model(entry("a", "org/a"));
        cfg.upsert_custom_model(entry("b", "org/b"));
        cfg.upsert_custom_model(entry("a", "org/a-v2"));
        let got: Vec<(&str, &str)> = cfg
            .custom_models
            .iter()
            .map(|m| (m.id.as_str(), m.hf_repo.as_str()))
            .collect();
        assert_eq!(got, [("a", "org/a-v2"), ("b", "org/b")]);
    }

    #[cfg(unix)]
    fn mode_of(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    /// S6: config.json (api_key, hf_token) is private; a legacy 0644 file is tightened on save.
    #[cfg(unix)]
    #[test]
    fn write_file_atomic_makes_private_files_and_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("cd-atomic-{}", uuid::Uuid::new_v4()));
        let path = root.join("a").join("b").join("config.json");
        write_file_atomic(&path, b"{}").unwrap();
        assert_eq!(mode_of(&path), 0o600);
        assert_eq!(mode_of(&root.join("a")), 0o700);
        assert_eq!(mode_of(&root.join("a").join("b")), 0o700);

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_file_atomic(&path, b"{\"x\":1}").unwrap();
        assert_eq!(mode_of(&path), 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"{\"x\":1}");

        // A pre-existing parent (like /tmp) is not re-permissioned.
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        write_file_atomic(&root.join("c.json"), b"1").unwrap();
        assert_eq!(mode_of(&root), 0o755);
        // No temp leftovers.
        let leftovers = std::fs::read_dir(root.join("a").join("b"))
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains(".tmp."))
            .count();
        assert_eq!(leftovers, 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn tighten_private_dir_fixes_loose_app_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("cd-tighten-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        tighten_private_dir(&root);
        assert_eq!(mode_of(&root), 0o700);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    fn write_workers(dir: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        for (name, content) in EMBEDDED_WORKER_FILES {
            std::fs::write(dir.join(name), format!("# checkout\n{content}")).unwrap();
            std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o644))
                .unwrap();
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// S21 / D12: unsafe or incomplete checkouts are ignored; release builds ignore checkouts.
    #[cfg(unix)]
    #[test]
    fn workers_dir_rejects_untrusted_candidates_and_release_uses_embedded() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("cd-workers-s21-{}", uuid::Uuid::new_v4()));
        let home = root.join("home");
        let dest = root.join("cache").join("colab-workers");
        std::fs::create_dir_all(&home).unwrap();
        let exe = root.join("usr").join("bin").join("colab-dashboard");

        // A /tmp-like ancestor holding an incomplete colab-workers dir (no blender_server.py).
        let hostile = home.join("colab-workers");
        std::fs::create_dir_all(&hostile).unwrap();
        std::fs::write(hostile.join("qwen_vl_server.py"), "evil").unwrap();
        let got = resolve_workers_dir_with(Some(&home), Some(&exe), &dest, None, false).unwrap();
        assert_eq!(got, dest, "incomplete checkout must not be selected");
        std::fs::remove_dir_all(&hostile).unwrap();

        // World/group-writable complete dir is rejected.
        write_workers(&hostile, 0o777);
        let got = resolve_workers_dir_with(Some(&home), Some(&exe), &dest, None, false).unwrap();
        assert_eq!(got, dest, "writable dir must not be selected");
        std::fs::set_permissions(&hostile, std::fs::Permissions::from_mode(0o775)).unwrap();
        let got = resolve_workers_dir_with(Some(&home), Some(&exe), &dest, None, false).unwrap();
        assert_eq!(got, dest, "group-writable dir must not be selected");

        // A world-writable script inside an otherwise fine dir is rejected as well.
        std::fs::set_permissions(&hostile, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(
            hostile.join("flux_server.py"),
            std::fs::Permissions::from_mode(0o666),
        )
        .unwrap();
        let got = resolve_workers_dir_with(Some(&home), Some(&exe), &dest, None, false).unwrap();
        assert_eq!(got, dest);
        std::fs::set_permissions(
            hostile.join("flux_server.py"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();

        // Trusted checkout wins in dev builds...
        assert_eq!(
            resolve_workers_dir_with(Some(&home), Some(&exe), &dest, None, false),
            Some(hostile.clone())
        );
        // ...but never in release builds.
        let got = resolve_workers_dir_with(Some(&home), Some(&exe), &dest, None, true).unwrap();
        assert_eq!(got, dest);

        // Developer override is honoured in both, when trusted; an untrusted one falls back.
        let ovr = root.join("override");
        write_workers(&ovr, 0o755);
        for release in [false, true] {
            assert_eq!(
                resolve_workers_dir_with(Some(&home), Some(&exe), &dest, Some(&ovr), release),
                Some(ovr.clone())
            );
        }
        std::fs::set_permissions(&ovr, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(
            resolve_workers_dir_with(Some(&home), Some(&exe), &dest, Some(&ovr), true),
            Some(dest.clone())
        );
        assert_eq!(mode_of(&dest), 0o700);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn embedded_workers_dest_must_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("cd-workers-dest-{}", uuid::Uuid::new_v4()));
        let dest = root.join("w");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(materialize_embedded_workers(&dest).is_err());
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(materialize_embedded_workers(&dest).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Installed bundles have no `colab-workers/` near the cwd or executable (e.g. launched
    /// from the desktop as /usr/bin/colab-dashboard); starting a VM must still find every
    /// worker script and the catalog instead of failing with "Could not locate".
    #[test]
    fn workers_dir_falls_back_to_embedded_copy_outside_a_checkout() {
        let root = std::env::temp_dir().join(format!("cd-workers-{}", uuid::Uuid::new_v4()));
        let home = root.join("home");
        let exe = root.join("usr").join("bin").join("colab-dashboard");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let dest = root.join("cache").join("colab-workers");

        let dir = resolve_workers_dir(Some(&home), Some(&exe), &dest)
            .expect("worker files must be available outside a repo checkout");
        let mut required: Vec<&str> = ServiceId::all().iter().map(|s| s.worker_script()).collect();
        required.extend(["cache_staging.py", "models_catalog.json"]);
        for name in required {
            let on_disk = std::fs::read_to_string(dir.join(name)).unwrap();
            let embedded = EMBEDDED_WORKER_FILES
                .iter()
                .find(|(n, _)| *n == name)
                .unwrap_or_else(|| panic!("{name} is not embedded"))
                .1;
            assert_eq!(on_disk, embedded, "{name}");
        }
        assert!(!parse_catalog_json(
            &std::fs::read_to_string(dir.join("models_catalog.json")).unwrap()
        )
        .unwrap()
        .is_empty());

        // Idempotent; a stale/corrupted copy is rewritten.
        std::fs::write(dir.join("flux_server.py"), "stale").unwrap();
        let again = resolve_workers_dir(Some(&home), Some(&exe), &dest).unwrap();
        assert_eq!(again, dir);
        assert_ne!(
            std::fs::read_to_string(dir.join("flux_server.py")).unwrap(),
            "stale"
        );

        // An empty/incomplete checkout is not trusted (S21)...
        let checkout = home.join("colab-workers");
        std::fs::create_dir_all(&checkout).unwrap();
        assert_eq!(
            resolve_workers_dir(Some(&home), Some(&exe), &dest),
            Some(dest.clone())
        );
        // ...but a real, complete checkout next to the cwd still wins in dev builds.
        for (name, content) in EMBEDDED_WORKER_FILES {
            std::fs::write(checkout.join(name), content).unwrap();
        }
        assert_eq!(
            resolve_workers_dir(Some(&home), Some(&exe), &dest),
            Some(checkout)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    use super::*;

    #[test]
    fn config_roundtrip_and_normalize() {
        let tmp = std::env::temp_dir().join("colab-dashboard-test-config.json");
        let _ = std::fs::remove_file(&tmp);

        let cfg = AppConfig {
            api_port: 9001,
            mcp_port: 9002,
            daily_cu_limit: Some(25.0),
            language: "en".to_string(),
            ..Default::default()
        };
        cfg.save_to_path(&tmp).expect("save should succeed");

        let loaded = AppConfig::load_from_path(&tmp);
        assert_eq!(loaded.api_port, 9001);
        assert_eq!(loaded.mcp_port, 9002);
        assert_eq!(loaded.daily_cu_limit, Some(25.0));
        assert_eq!(loaded.language, "en");
        assert_eq!(loaded.services.len(), 4);

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn catalog_parses_both_array_and_wrapped() {
        let array_json = r#"[{
            "id": "m1",
            "service": "qwen_vl",
            "name": "Test",
            "hf_repo": "org/model",
            "recommended_gpu": "T4",
            "vram_gb": 12
        }]"#;
        let wrapped_json = format!(r#"{{"models": {}}}"#, array_json);

        assert_eq!(parse_catalog_json(array_json).unwrap().len(), 1);
        assert_eq!(parse_catalog_json(&wrapped_json).unwrap().len(), 1);
    }

    #[test]
    fn tutorial_sha_auto_resets_when_changed() {
        let mut cfg = AppConfig::default();
        assert!(cfg.sync_tutorial_sha("sha-v1"));
        cfg.complete_tour_section("dashboard", "sha-v1");
        cfg.complete_tour_section("dashboard", "sha-v1");
        cfg.tutorial_completed = true;
        assert_eq!(cfg.completed_tour_sections, vec!["dashboard"]);

        // Same SHA keeps state intact
        assert!(!cfg.sync_tutorial_sha("sha-v1"));
        assert!(cfg.tutorial_completed);
        assert_eq!(cfg.completed_tour_sections.len(), 1);

        // New SHA resets sections & tutorial_completed
        assert!(cfg.sync_tutorial_sha("sha-v2"));
        assert!(!cfg.tutorial_completed);
        assert!(cfg.completed_tour_sections.is_empty());
        assert_eq!(cfg.tutorial_sha.as_deref(), Some("sha-v2"));
    }

    #[test]
    fn onboarding_dismissed_defaults_false_for_legacy_json_and_roundtrips() {
        let tmp = std::env::temp_dir().join(format!(
            "colab-dashboard-onboarding-test-{}.json",
            uuid::Uuid::new_v4()
        ));
        std::fs::write(&tmp, r#"{"api_port": 8765, "language": "en"}"#).unwrap();
        let legacy = AppConfig::load_from_path(&tmp);
        assert!(!legacy.onboarding_dismissed);

        let mut updated = legacy;
        updated.onboarding_dismissed = true;
        updated.save_to_path(&tmp).unwrap();

        let reloaded = AppConfig::load_from_path(&tmp);
        assert!(reloaded.onboarding_dismissed);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn generate_local_api_key_returns_sk_colab_prefixed_unique_tokens() {
        let k1 = AppConfig::generate_local_api_key();
        let k2 = AppConfig::generate_local_api_key();
        assert!(k1.starts_with("sk-colab-"));
        assert!(k2.starts_with("sk-colab-"));
        assert_eq!(k1.len(), "sk-colab-".len() + 32);
        assert_ne!(k1, k2);
    }

    #[test]
    fn normalize_turns_non_positive_cu_limits_into_unlimited() {
        let mut cfg = AppConfig {
            daily_cu_limit: Some(0.0),
            session_cu_limit: Some(-5.0),
            ..Default::default()
        };
        cfg.normalize();
        assert_eq!(cfg.daily_cu_limit, None);
        assert_eq!(cfg.session_cu_limit, None);

        let mut keep = AppConfig {
            daily_cu_limit: Some(12.5),
            session_cu_limit: Some(3.0),
            ..Default::default()
        };
        keep.normalize();
        assert_eq!(keep.daily_cu_limit, Some(12.5));
        assert_eq!(keep.session_cu_limit, Some(3.0));
    }

    #[test]
    fn normalize_trims_api_key_and_turns_empty_or_whitespace_into_none() {
        let mut cfg_empty = AppConfig {
            api_key: Some("".to_string()),
            ..Default::default()
        };
        cfg_empty.normalize();
        assert_eq!(cfg_empty.api_key, None);

        let mut cfg_spaces = AppConfig {
            api_key: Some("   \t\n  ".to_string()),
            ..Default::default()
        };
        cfg_spaces.normalize();
        assert_eq!(cfg_spaces.api_key, None);

        let mut cfg_padded = AppConfig {
            api_key: Some("  sk-colab-abc123  ".to_string()),
            ..Default::default()
        };
        cfg_padded.normalize();
        assert_eq!(cfg_padded.api_key.as_deref(), Some("sk-colab-abc123"));
    }

    #[test]
    fn first_run_generates_api_key_while_existing_config_preserves_setting() {
        let dir = std::env::temp_dir().join(format!(
            "colab-dashboard-first-run-{}",
            uuid::Uuid::new_v4()
        ));
        let path = dir.join("config.json");

        // 1. Missing file -> generates sk-colab-* key and writes file
        let first = AppConfig::load_or_init_first_run_at(&path);
        let generated = first
            .api_key
            .clone()
            .expect("first-run config should generate api_key");
        assert!(generated.starts_with("sk-colab-"));
        assert!(path.exists());

        // 2. Subsequent load reads existing file without overwriting
        let second = AppConfig::load_or_init_first_run_at(&path);
        assert_eq!(second.api_key.as_deref(), Some(generated.as_str()));

        // 3. Explicit empty/null api_key in existing file remains None (auth disabled)
        std::fs::write(&path, r#"{"api_port": 8765, "api_key": ""}"#).unwrap();
        let disabled = AppConfig::load_or_init_first_run_at(&path);
        assert_eq!(disabled.api_key, None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_service_configs_and_fallback_catalog_use_upgraded_models() {
        let qwen_cfg = ServiceConfig::default_for(ServiceId::QwenVl);
        assert_eq!(qwen_cfg.selected_model_id, "qwen38-27b");
        assert_eq!(qwen_cfg.gpu, GpuType::A100);

        let flux_cfg = ServiceConfig::default_for(ServiceId::Flux);
        assert_eq!(flux_cfg.selected_model_id, "krea-2-turbo-standard");
        assert_eq!(flux_cfg.gpu, GpuType::A100);

        let fallback = fallback_catalog();

        // No uncensored model is ever the default, in either catalog; each default selection
        // exists in both and is the entry flagged `is_default`.
        for catalog in [fallback_catalog(), parse_catalog_json(include_str!("../../colab-workers/models_catalog.json")).unwrap()] {
            assert!(catalog.iter().all(|m| !(m.uncensored && m.is_default)));
            for cfg in [&qwen_cfg, &flux_cfg] {
                let entry = catalog.iter().find(|m| m.id == cfg.selected_model_id).unwrap();
                assert!(entry.is_default && !entry.uncensored, "{}", entry.id);
            }
        }

        assert!(fallback.iter().any(|m| {
            m.id == "flux-2-dev-bnb-4bit" && m.hf_repo == "diffusers/FLUX.2-dev-bnb-4bit"
        }));
        assert!(fallback.iter().any(|m| {
            m.id == "coqui-xtts-v2-tr" && (m.vram_gb - 4.0).abs() < f64::EPSILON && !m.is_default
        }));
    }

    #[test]
    fn gpu_fallback_candidates_respect_vram_and_eligibility() {
        let all = vec![
            GpuType::H100,
            GpuType::G4,
            GpuType::A100,
            GpuType::L4,
            GpuType::T4,
        ];
        // 34GB Krea-2 on A100: only H100 (80GB) and G4 (96GB) fit; L4/T4 excluded
        assert_eq!(
            GpuType::fallback_candidates(GpuType::A100, 34, Some(&all)),
            vec![GpuType::H100, GpuType::G4]
        );
        // 20GB Qwen3.8 on A100: higher tiers first (H100, G4), then L4 (24GB); T4 (16GB) excluded
        assert_eq!(
            GpuType::fallback_candidates(GpuType::A100, 20, Some(&all)),
            vec![GpuType::H100, GpuType::G4, GpuType::L4]
        );
        // Non-Ultra tier without H100/G4: falls back to L4 for 20GB model
        let pro = vec![GpuType::A100, GpuType::L4, GpuType::T4];
        assert_eq!(
            GpuType::fallback_candidates(GpuType::A100, 20, Some(&pro)),
            vec![GpuType::L4]
        );
        assert_eq!(GpuType::from_str_loose("g4"), Some(GpuType::G4));
        assert_eq!(GpuType::G4.vram_gb(), 96);
    }

    #[test]
    fn newer_version_config_with_unknown_values_is_salvaged_not_discarded() {
        let dir = std::env::temp_dir().join(format!("cd-cfg-salvage-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        // A future build: unknown GPU type on one service, a new top-level key, user settings.
        std::fs::write(
            &p,
            r#"{"api_port":19999,"api_key":"sk-keep-me","language":"en","new_future_flag":{"a":1},
               "services":{"flux":{"selected_model_id":"x","gpu":"B200","high_mem":false,
               "idle_timeout_minutes":5,"local_port":18002,"retry_gpus":[]},
               "tts_tr":{"selected_model_id":"y","gpu":"L4","high_mem":false,
               "idle_timeout_minutes":7,"local_port":18003,"retry_gpus":[]}}}"#,
        )
        .unwrap();
        let loaded = AppConfig::load_from_path(&p);
        assert_eq!(loaded.api_port, 19999);
        assert_eq!(loaded.api_key.as_deref(), Some("sk-keep-me"));
        assert_eq!(loaded.language, "en");
        assert_eq!(loaded.services[&ServiceId::TtsTr].idle_timeout_minutes, 7);
        assert_eq!(loaded.services[&ServiceId::Flux].gpu, GpuType::A100, "bad service resets to default");
        assert!(loaded.unknown_fields.contains_key("new_future_flag"));
        let backups = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".unreadable."))
            .count();
        assert_eq!(backups, 1, "original must be kept verbatim");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_config_keys_survive_load_and_save_roundtrip() {
        let dir = std::env::temp_dir().join(format!("cd-cfg-unk-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        std::fs::write(&p, r#"{"api_port":18080,"future_setting":"on"}"#).unwrap();
        let loaded = AppConfig::load_from_path(&p);
        loaded.save_to_path(&p).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["future_setting"], "on");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_from_path_quarantines_corrupt_json_and_save_is_atomic() {
        let dir = std::env::temp_dir().join(format!("cd-cfg-corrupt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");
        std::fs::write(&cfg_path, "{not valid json!!!").unwrap();

        let loaded = AppConfig::load_from_path(&cfg_path);
        assert_eq!(loaded.api_port, AppConfig::default().api_port);

        let quarantined: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt."))
            .collect();
        assert_eq!(
            quarantined.len(),
            1,
            "corrupt config.json must be quarantined before falling back to defaults"
        );
        assert_eq!(
            std::fs::read_to_string(quarantined[0].path()).unwrap(),
            "{not valid json!!!"
        );

        loaded.save_to_path(&cfg_path).unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "atomic save must not leave .tmp files behind"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cd-{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn blender_service_id_strings_aliases_and_defaults() {
        assert_eq!(ServiceId::all().len(), 4);
        assert_eq!(ServiceId::Blender.as_str(), "blender");
        assert_eq!(ServiceId::Blender.session_name(), "colabdash-blender");
        assert_eq!(ServiceId::Blender.worker_script(), "blender_server.py");
        assert_eq!(ServiceId::Blender.default_local_port(), 18004);
        for alias in ["blender", "3d", "BPY", " 3D "] {
            assert_eq!(ServiceId::from_str_loose(alias), Some(ServiceId::Blender), "{alias}");
        }
        assert_eq!(serde_json::to_value(ServiceId::Blender).unwrap(), "blender");
        assert!(!ServiceId::Blender.accepts_custom_models());
        assert!(ServiceId::all()
            .iter()
            .filter(|s| **s != ServiceId::Blender)
            .all(ServiceId::accepts_custom_models));

        let cfg = ServiceConfig::default_for(ServiceId::Blender);
        assert_eq!(cfg.selected_model_id, "blender-5.2-lts");
        assert_eq!(cfg.gpu, GpuType::L4);
        assert_eq!(cfg.retry_gpus, vec![GpuType::T4], "no automatic A100/H100 fallback");
        assert!(!cfg.high_mem);
        assert_eq!(cfg.idle_timeout_minutes, 15);
        assert_eq!(cfg.local_port, 18004);
        assert_eq!(cfg.mount_drive, None);
        assert_eq!(
            fast_tier_fallback_model_id(ServiceId::Blender, "blender-5.2-lts", &fallback_catalog()),
            None
        );
        assert!(is_allowed_blender_repo("blender/5.2.5"));
        assert!(is_allowed_blender_repo("blender/4.5.17"));
        assert!(!is_allowed_blender_repo("blender/4.5.9"));
        assert!(!is_allowed_blender_repo("someone/blender"));
    }

    #[test]
    fn mount_drive_serializes_as_null_so_config_patches_can_reach_it() {
        let v = serde_json::to_value(ServiceConfig::default_for(ServiceId::QwenVl)).unwrap();
        assert_eq!(v.get("mount_drive"), Some(&serde_json::Value::Null));
        let legacy: ServiceConfig = serde_json::from_value(serde_json::json!({
            "selected_model_id": "x", "gpu": "L4", "local_port": 18001
        }))
        .unwrap();
        assert_eq!(legacy.mount_drive, None);
    }

    #[test]
    fn legacy_three_service_config_gains_blender_on_load() {
        let dir = temp_dir("legacy-3svc");
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"api_port":8765,"api_key":"sk-colab-legacy","services":{
                "qwen_vl":{"selected_model_id":"q","gpu":"A100","high_mem":false,"idle_timeout_minutes":5,"local_port":18001},
                "flux":{"selected_model_id":"f","gpu":"L4","high_mem":false,"idle_timeout_minutes":6,"local_port":18002},
                "tts_tr":{"selected_model_id":"t","gpu":"T4","high_mem":false,"idle_timeout_minutes":7,"local_port":18003}
            }}"#,
        )
        .unwrap();
        let loaded = AppConfig::load_from_path(&path);
        assert_eq!(loaded.services.len(), 4);
        assert_eq!(loaded.services[&ServiceId::TtsTr].idle_timeout_minutes, 7);
        let blender = &loaded.services[&ServiceId::Blender];
        let expected = ServiceConfig::default_for(ServiceId::Blender);
        assert_eq!(
            serde_json::to_value(blender).unwrap(),
            serde_json::to_value(&expected).unwrap()
        );
        assert_eq!(loaded.api_key.as_deref(), Some("sk-colab-legacy"));
        // Not quarantined or salvaged: no sibling files were written.
        let siblings: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(siblings.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capacity_fallback_keeps_censorship_and_never_leaves_bilge() {
        let shipped = parse_catalog_json(include_str!("../../colab-workers/models_catalog.json"))
            .expect("shipped catalog parses");
        let fb = |service, id: &str| fast_tier_fallback_model_id(service, id, &shipped);
        // Uncensored stays uncensored, official stays official.
        assert_eq!(fb(ServiceId::QwenVl, "qwen38-27b"), Some("gemma-4-12b-it"));
        assert_eq!(fb(ServiceId::QwenVl, "qwen3-vl-32b-instruct"), Some("gemma-4-12b-it"));
        assert_eq!(fb(ServiceId::Flux, "krea-2-turbo-standard"), Some("krea-2-turbo-bnb-4bit-standard"));
        // A BİLGE request is never swapped for another model family.
        assert_eq!(fb(ServiceId::QwenVl, "bilge-gemma3-27b-translate"), None);
        assert_eq!(fb(ServiceId::QwenVl, "bilge-9b-base"), None);
        // Every fallback target exists with the same flag and keeps vision.
        for m in shipped.iter().filter(|m| matches!(m.service, ServiceId::QwenVl | ServiceId::Flux)) {
            if let Some(target) = fb(m.service, &m.id) {
                let t = shipped.iter().find(|x| x.id == target).expect(target);
                assert_eq!(t.uncensored, m.uncensored, "{} -> {target}", m.id);
                assert!(!m.supports_vision || t.supports_vision, "{} -> {target}", m.id);
            }
        }
        // Official and BİLGE entries are not flagged; BİLGE is gated.
        for id in ["qwen38-27b", "gemma-4-12b-it", "krea-2-turbo-standard", "bilge-9b-base"] {
            assert!(!shipped.iter().find(|m| m.id == id).unwrap().uncensored, "{id}");
        }
        for m in shipped.iter().filter(|m| m.hf_repo.starts_with("BILGEM-AI/")) {
            assert!(m.requires_hf_token, "{}", m.id);
        }
    }

    #[test]
    fn local_catalog_extends_without_replacing_defaults() {
        let mut catalog = fallback_catalog();
        let mut extra = catalog[0].clone();
        let count = catalog.len();
        extra.id = "development-model".into();
        append_local_models(&mut catalog, vec![extra.clone(), extra]);
        assert_eq!(catalog.len(), count + 1);
        assert!(!catalog[count].is_default);
    }

    #[test]
    fn shipped_catalog_parses_with_blender_entries_and_is_used_instead_of_fallback() {
        let shipped = parse_catalog_json(include_str!("../../colab-workers/models_catalog.json"))
            .expect("models_catalog.json must parse; a missing `name` drops the whole file");
        assert_eq!(shipped.len(), 25);
        assert!(shipped.iter().all(|m| !m.uncensored));
        let blender: Vec<&ModelEntry> =
            shipped.iter().filter(|m| m.service == ServiceId::Blender).collect();
        assert_eq!(blender.len(), 2);
        for m in &blender {
            assert!(is_allowed_blender_repo(&m.hf_repo), "{}", m.hf_repo);
            assert!(!m.custom_allowed && !m.is_default && !m.requires_hf_token, "{}", m.id);
        }
        assert!(blender.iter().any(|m| m.id == BLENDER_DEFAULT_MODEL_ID));

        // `load_base_catalog` silently returns the small fallback when the file fails to parse.
        let base = load_base_catalog();
        assert_eq!(base.len(), shipped.len(), "fell back to the built-in catalog");

        let fallback = fallback_catalog();
        let fb_blender: Vec<&ModelEntry> =
            fallback.iter().filter(|m| m.service == ServiceId::Blender).collect();
        assert_eq!(fb_blender.len(), 2);
        assert!(fb_blender.iter().all(|m| is_allowed_blender_repo(&m.hf_repo)));
        assert!(fb_blender.iter().any(|m| m.id == BLENDER_DEFAULT_MODEL_ID));
    }

    #[test]
    fn blender_worker_script_is_embedded() {
        assert!(EMBEDDED_WORKER_FILES
            .iter()
            .any(|(n, c)| *n == "blender_server.py" && !c.is_empty()));
    }

    #[test]
    fn ensure_blender_api_key_creates_private_file_and_is_stable() {
        let dir = temp_dir("blender-key");
        let cfg_dir = dir.join("colab-dashboard");
        let key = ensure_blender_api_key(&cfg_dir).unwrap();
        assert!(key.starts_with("sk-colab-"), "{key}");
        let path = cfg_dir.join(BLENDER_API_KEY_FILE);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), key);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "key file mode {mode:o}");
            let dmode = std::fs::metadata(&cfg_dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(dmode, 0o700, "dir mode {dmode:o}");
        }
        assert_eq!(ensure_blender_api_key(&cfg_dir).unwrap(), key, "second call must reuse");
        // Trailing newline from a hand edit is tolerated.
        std::fs::write(&path, format!("{key}\n")).unwrap();
        assert_eq!(ensure_blender_api_key(&cfg_dir).unwrap(), key);
        // No temp files left behind.
        let names: Vec<String> = std::fs::read_dir(&cfg_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![BLENDER_API_KEY_FILE.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_blender_api_key_replaces_empty_or_garbage_and_tightens_mode() {
        let dir = temp_dir("blender-key-bad");
        let path = dir.join(BLENDER_API_KEY_FILE);
        for bad in ["", "   \n", "short", "has space inside the key value"] {
            std::fs::write(&path, bad).unwrap();
            let key = ensure_blender_api_key(&dir).unwrap();
            assert!(key.starts_with("sk-colab-"), "{bad:?} -> {key}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), key);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&path, "sk-colab-0123456789abcdef").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(ensure_blender_api_key(&dir).unwrap(), "sk-colab-0123456789abcdef");
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);

            // A symlink is never followed: it is replaced by a fresh private file.
            let target = dir.join("elsewhere");
            std::fs::write(&target, "sk-colab-planted-by-someone-else").unwrap();
            std::fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&target, &path).unwrap();
            let key = ensure_blender_api_key(&dir).unwrap();
            assert_ne!(key, "sk-colab-planted-by-someone-else");
            assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_file());
            assert_eq!(
                std::fs::read_to_string(&target).unwrap(),
                "sk-colab-planted-by-someone-else",
                "symlink target must not be written"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_alert_thresholds_and_job_log_dirs() {
        let mut cfg = AppConfig {
            idle_alert_minutes: 0,
            stall_alert_minutes: 0,
            runway_alert_hours: f64::NAN,
            job_log_dirs: vec![
                "  ".to_string(),
                " ~/colab-runs ".to_string(),
                "~/colab-runs".to_string(),
                "~/more-runs".to_string(),
            ],
            ..Default::default()
        };
        cfg.normalize();
        assert_eq!(cfg.idle_alert_minutes, 30);
        assert_eq!(cfg.stall_alert_minutes, 15);
        assert_eq!(cfg.runway_alert_hours, 12.0);
        assert_eq!(
            cfg.job_log_dirs,
            vec!["~/colab-runs".to_string(), "~/more-runs".to_string()]
        );

        let mut empty = AppConfig {
            job_log_dirs: Vec::new(),
            runway_alert_hours: -3.0,
            ..Default::default()
        };
        empty.normalize();
        assert_eq!(empty.job_log_dirs, vec!["~/colab-runs".to_string()]);
        assert_eq!(empty.runway_alert_hours, 12.0);
    }

    #[test]
    fn status_fields_deserialize_with_defaults_when_absent() {
        let cfg: AppConfig = serde_json::from_str("{}").expect("an empty object must parse");
        assert_eq!(cfg.idle_alert_minutes, 30);
        assert_eq!(cfg.stall_alert_minutes, 15);
        assert_eq!(cfg.runway_alert_hours, 12.0);
        assert_eq!(cfg.job_log_dirs, vec!["~/colab-runs".to_string()]);
    }

    #[test]
    fn startup_migrates_plaintext_secrets_out_of_config_json() {
        let dir = std::env::temp_dir().join(format!("cd-migrate-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"api_port":8765,"api_key":"sk-colab-legacy-startup","hf_token":"hf_startup_secret_value","drive_client_secret":"GOCSPX-startup"}"#,
        )
        .unwrap();

        let cfg = AppConfig::load_with_migration(&path);
        assert_eq!(cfg.api_key.as_deref(), Some("sk-colab-legacy-startup"));
        assert_eq!(cfg.hf_token.as_deref(), Some("hf_startup_secret_value"));
        assert_eq!(cfg.drive_client_secret.as_deref(), Some("GOCSPX-startup"));

        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("sk-colab-legacy-startup"), "{raw}");
        assert!(!raw.contains("hf_startup_secret_value"), "{raw}");
        assert!(!raw.contains("GOCSPX-startup"), "{raw}");
        let stored = std::fs::read_to_string(dir.join(crate::secrets::SECRETS_FILE)).unwrap();
        assert!(stored.contains("sk-colab-legacy-startup"));
        assert!(stored.contains("hf_startup_secret_value"));
        assert!(stored.contains("GOCSPX-startup"));

        // Hydration keeps working on later loads, including through the migration path.
        let reloaded = AppConfig::load_from_path(&path);
        assert_eq!(reloaded.api_key.as_deref(), Some("sk-colab-legacy-startup"));
        assert_eq!(reloaded.hf_token.as_deref(), Some("hf_startup_secret_value"));
        let again = AppConfig::load_with_migration(&path);
        assert_eq!(again.api_key.as_deref(), Some("sk-colab-legacy-startup"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_endpoints_normalize_slugs_urls_and_health_paths() {
        let mut cfg = AppConfig {
            external_endpoints: vec![
                super::ExternalEndpoint {
                    id: "".to_string(),
                    name: "Local vLLM".to_string(),
                    kind: super::ExternalEndpointKind::Openai,
                    base_url: "http://127.0.0.1:8000/v1/".to_string(),
                    model_id: Some("  llama-3  ".to_string()),
                    api_key_ref: Some("  ".to_string()),
                    enabled: true,
                    health_check_path: Some("health".to_string()),
                },
                super::ExternalEndpoint {
                    id: "local-vllm".to_string(),
                    name: "Duplicate".to_string(),
                    kind: super::ExternalEndpointKind::Openai,
                    base_url: "http://127.0.0.1:9000".to_string(),
                    model_id: Some("m".to_string()),
                    api_key_ref: None,
                    enabled: true,
                    health_check_path: None,
                },
                super::ExternalEndpoint {
                    id: "bad".to_string(),
                    name: "Bad".to_string(),
                    kind: super::ExternalEndpointKind::Comfyui,
                    base_url: "file:///etc/passwd".to_string(),
                    model_id: None,
                    api_key_ref: None,
                    enabled: true,
                    health_check_path: None,
                },
            ],
            ..Default::default()
        };
        cfg.normalize();
        assert_eq!(cfg.external_endpoints.len(), 1);
        let ep = &cfg.external_endpoints[0];
        assert_eq!(ep.id, "local-vllm");
        assert_eq!(ep.base_url, "http://127.0.0.1:8000/v1");
        assert_eq!(ep.model_id.as_deref(), Some("llama-3"));
        assert_eq!(ep.api_key_ref, None);
        assert_eq!(ep.health_check_path.as_deref(), Some("/health"));
    }

    #[test]
    fn file_targets_normalize_safe_relative_dirs() {
        let mut cfg = AppConfig {
            file_targets: super::FileTargetsConfig {
                inputs: "/etc".to_string(),
                models: "workspace/models/".to_string(),
                outputs: "outputs".to_string(),
                drive_folder: Some("  ".to_string()),
            },
            ..Default::default()
        };
        cfg.normalize();
        assert_eq!(cfg.file_targets.inputs, "workspace/inputs");
        assert_eq!(cfg.file_targets.models, "workspace/models");
        assert_eq!(cfg.file_targets.outputs, "outputs");
        assert_eq!(cfg.file_targets.drive_folder, None);
        cfg.file_targets.outputs = "../bad".to_string();
        cfg.file_targets.drive_folder = Some(" colab-dashboard ".to_string());
        cfg.normalize();
        assert_eq!(cfg.file_targets.outputs, "outputs");
        assert_eq!(cfg.file_targets.drive_folder.as_deref(), Some("colab-dashboard"));
    }

    #[test]
    fn backend_setting_defaults_to_cli_and_normalizes_connector_fields() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.backend, super::ColabBackendKind::Cli);
        cfg.backend = super::ColabBackendKind::Connector;
        cfg.connector_runtime_url = Some("  https://connector.example/  ".to_string());
        cfg.connector_notebook_url = Some(" https://colab.research.google.com/drive/x ".to_string());
        cfg.connector_client_id = Some(" client-123 ".to_string());
        cfg.connector_account_sub = Some(" sub-1 ".to_string());
        cfg.connector_jwks_url = Some("https://www.googleapis.com/oauth2/v3/certs".to_string());
        cfg.normalize();
        assert_eq!(cfg.backend, super::ColabBackendKind::Connector);
        assert_eq!(cfg.connector_runtime_url.as_deref(), Some("https://connector.example"));
        assert_eq!(cfg.connector_notebook_url.as_deref(), Some("https://colab.research.google.com/drive/x"));
        assert_eq!(cfg.connector_client_id.as_deref(), Some("client-123"));
        assert_eq!(cfg.connector_account_sub.as_deref(), Some("sub-1"));
        let mut bad = AppConfig {
            connector_runtime_url: Some("javascript:alert(1)".to_string()),
            ..Default::default()
        };
        bad.normalize();
        assert_eq!(bad.connector_runtime_url, None);
        assert_eq!(super::ColabBackendKind::Cli.as_str(), "cli");
        assert_eq!(super::ColabBackendKind::Connector.as_str(), "connector");
    }
}
