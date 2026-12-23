use crate::accounts::{
    AccountRecord, AccountsStore, CachedAccessToken, ColabAccountContext, PendingOAuthSession,
};
use crate::chats::ChatStore;
use crate::config::{load_merged_catalog, AppConfig, ModelEntry, ServiceId};
use crate::process::{kill_process_group_sync, unregister_signal_pgid, ManagedChild, PgidRegistry};
#[cfg(unix)]
use crate::process::{is_process_group_alive_unix, kill_unix_pgid};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tauri::Emitter;
use tokio::sync::{oneshot, watch, Mutex, RwLock};

pub const MAX_LOG_ENTRIES: usize = 1000;
pub const MAX_MCP_RECORDS: usize = 200;
pub const BOOT_STAGE_TOTAL: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpCallStatus {
    PendingApproval,
    Running,
    Completed,
    Rejected,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpCallRecord {
    pub id: String,
    pub timestamp: String,
    pub client_name: String,
    pub tool_name: String,
    pub target_service: Option<ServiceId>,
    pub model_id: Option<String>,
    pub gpu: Option<String>,
    pub status: McpCallStatus,
    pub arguments_preview: String,
    pub result_preview: Option<String>,
    pub error: Option<String>,
    pub duration_ms: Option<u64>,
    pub replay_recipe: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpConnectionInfo {
    pub enabled: bool,
    pub require_approval: bool,
    pub port: u16,
    pub http_url: String,
    pub stdio_command: String,
    pub stdio_args: Vec<String>,
    pub config_snippet_json: String,
    pub tools_count: usize,
}

#[derive(Default)]
pub struct ManagedHttpServers {
    pub api_port: Option<u16>,
    pub api_includes_mcp: bool,
    pub api_shutdown: Option<oneshot::Sender<()>>,
    pub api_task: Option<tokio::task::JoinHandle<()>>,
    pub mcp_port: Option<u16>,
    pub mcp_shutdown: Option<oneshot::Sender<()>>,
    pub mcp_task: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    Sleeping,
    Starting,
    Running,
    Stopping,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BootStage {
    Idle,
    CheckingAccess,
    ProvisioningVm,
    MountingDrive,
    UploadingWorker,
    InstallingDeps,
    DownloadingModel,
    LoadingModel,
    OpeningTunnel,
    HealthCheck,
    Ready,
    Error,
}

impl BootStage {
    pub fn stage_index(self) -> u8 {
        match self {
            BootStage::Idle => 0,
            BootStage::CheckingAccess => 0,
            BootStage::ProvisioningVm => 1,
            BootStage::MountingDrive => 2,
            BootStage::UploadingWorker => 3,
            BootStage::InstallingDeps => 4,
            BootStage::DownloadingModel => 5,
            BootStage::LoadingModel => 6,
            BootStage::OpeningTunnel => 7,
            BootStage::HealthCheck => 8,
            BootStage::Ready => 8,
            BootStage::Error => 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceBootProgress {
    pub stage: BootStage,
    pub stage_index: u8,
    pub stage_total: u8,
    pub percent: Option<f32>,
    pub detail: Option<String>,
    pub last_log_line: Option<String>,
    pub updated_at: Option<String>,
}

impl Default for ServiceBootProgress {
    fn default() -> Self {
        Self {
            stage: BootStage::Idle,
            stage_index: 0,
            stage_total: BOOT_STAGE_TOTAL,
            percent: None,
            detail: None,
            last_log_line: None,
            updated_at: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VmResources {
    pub gpu_name: Option<String>,
    pub gpu_model: Option<String>,
    pub vram_used_mb: Option<f64>,
    pub vram_total_mb: Option<f64>,
    pub vram_used_gb: Option<f64>,
    pub vram_total_gb: Option<f64>,
    pub ram_used_mb: Option<f64>,
    pub ram_total_mb: Option<f64>,
    pub ram_used_gb: Option<f64>,
    pub ram_total_gb: Option<f64>,
    pub disk_used_gb: Option<f64>,
    pub disk_total_gb: Option<f64>,
    pub cpu_cores: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceRuntimeState {
    pub service: ServiceId,
    pub status: ServiceStatus,
    pub session_name: String,
    pub active_model_id: Option<String>,
    #[serde(default)]
    pub fallback_from_model_id: Option<String>,
    pub local_port: u16,
    pub started_at: Option<DateTime<Utc>>,
    pub last_activity_at: Option<DateTime<Utc>>,
    pub error_message: Option<String>,
    pub tunnel_connected: bool,
    pub progress: ServiceBootProgress,
    #[serde(default)]
    pub resources: Option<VmResources>,
    /// Stable code for `error_message` (see [`crate::errors::ErrorCode`]). Only filled on
    /// payloads sent to the desktop UI ([`Self::with_error_code`]); omitted from MCP/diagnostic
    /// snapshots, which keep their existing shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<crate::errors::ErrorCode>,
    /// Blender worker details (device, Drive, dirty scene...). Like `error_code` this is only
    /// filled on desktop-UI payloads ([`Self::with_ui_extras`]); the canonical `services` map
    /// keeps it `None`, so `/health`, `/v1/services/status`, MCP and diagnostics never carry it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blender_meta: Option<BlenderRuntimeMeta>,
}

/// Blender runtime details mirrored from the worker's `/health`. The canonical copy lives in
/// [`AppState::blender_meta`]; UI payloads get a copy through [`ServiceRuntimeState::with_ui_extras`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BlenderRuntimeMeta {
    #[serde(default)]
    pub blender_version: Option<String>,
    /// `"OPTIX" | "CUDA" | "CPU"`.
    #[serde(default)]
    pub cycles_device: Option<String>,
    #[serde(default)]
    pub drive_mounted: Option<bool>,
    #[serde(default)]
    pub drive_sync_pending: Option<bool>,
    /// `"synced" | "pending" | "unverified"`.
    #[serde(default)]
    pub drive_sync_state: Option<String>,
    /// Scene changed since the last Drive save whose upload completed. `None` = unknown.
    #[serde(default)]
    pub dirty_scene: Option<bool>,
    #[serde(default)]
    pub busy: bool,
    /// `"starting" | "ready" | "restarting" | "degraded"`.
    #[serde(default)]
    pub daemon_state: Option<String>,
    /// Worker process instance; changes when the worker restarts (jobs are lost).
    #[serde(default)]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub warmup_secs: Option<f64>,
    /// `"autosave@<mtime>"` when the worker booted from the autosave.
    #[serde(default)]
    pub restored_from: Option<String>,
    #[serde(default)]
    pub last_rescue: Option<RescueInfo>,
    /// `dirty_scene` as last seen before the worker became unreachable (Error). Kept so a later
    /// stop still knows whether a rescue is needed; `None` = unknown.
    #[serde(default)]
    pub last_known_dirty: Option<bool>,
}

impl BlenderRuntimeMeta {
    /// Whether a stop must treat the scene as unsaved: the live flag, else the last known one,
    /// else `true` (unknown counts as dirty).
    pub fn assume_dirty(&self) -> bool {
        self.dirty_scene.or(self.last_known_dirty).unwrap_or(true)
    }

    /// The worker stopped answering (service went to Error): nothing can be running any more,
    /// but the dirty state is kept for the next stop/rescue decision.
    pub fn mark_unreachable(&mut self) {
        if self.dirty_scene.is_some() {
            self.last_known_dirty = self.dirty_scene;
        }
        self.busy = false;
    }
}

/// Result of the last pre-stop rescue download of the Blender autosave.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RescueInfo {
    pub at: DateTime<Utc>,
    /// Why the stop happened: `"user" | "idle" | "guardrail" | "kill_all" | "relaunch"`.
    pub reason: String,
    /// Local `<app_cache>/blender-rescue/<ts>.blend`, set only after size + SHA-256 verified.
    #[serde(default)]
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub deps_path: Option<PathBuf>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
    /// e.g. `"transport_unavailable"`, `"budget_exceeded"`.
    #[serde(default)]
    pub error: Option<String>,
}

/// Bearer token the dashboard sends to the Blender worker (`bwt-` + 64 hex chars). `Debug`
/// never prints the value; use [`WorkerToken::expose`] only where the header is built.
#[derive(Clone, PartialEq, Eq)]
pub struct WorkerToken(String);

impl WorkerToken {
    pub const PREFIX: &'static str = "bwt-";

    /// 256 bits from the OS CSPRNG.
    pub fn generate() -> Result<Self, String> {
        use ring::rand::SecureRandom;
        let mut bytes = [0u8; 32];
        ring::rand::SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| "Failed to generate a worker token".to_string())?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self(format!("{}{hex}", Self::PREFIX)))
    }

    pub fn from_string(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for WorkerToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WorkerToken(<redacted>)")
    }
}

impl ServiceRuntimeState {
    /// Copy for the desktop UI with `error_code` derived from `error_message`.
    pub fn with_error_code(mut self) -> Self {
        self.error_code = self
            .error_message
            .as_deref()
            .map(crate::errors::ErrorCode::classify);
        self
    }

    /// Copy for the desktop UI: `error_code` plus, for Blender, the worker details.
    pub fn with_ui_extras(self, blender_meta: Option<&BlenderRuntimeMeta>) -> Self {
        let mut out = self.with_error_code();
        out.blender_meta = if out.service == ServiceId::Blender {
            blender_meta.cloned()
        } else {
            None
        };
        out
    }

    /// Drops the live per-VM telemetry (GPU/RAM/disk numbers) when the VM is stopping, gone or
    /// errored. Every "VM no longer reports" transition goes through this one call so new
    /// telemetry fields cannot be forgotten at one of the many stop/error sites.
    pub fn clear_telemetry(&mut self) {
        self.resources = None;
    }

    pub fn initial(service: ServiceId, local_port: u16) -> Self {
        Self {
            service,
            status: ServiceStatus::Sleeping,
            session_name: service.session_name(),
            active_model_id: None,
            fallback_from_model_id: None,
            local_port,
            started_at: None,
            last_activity_at: None,
            error_message: None,
            tunnel_connected: false,
            progress: ServiceBootProgress::default(),
            resources: None,
            error_code: None,
            blender_meta: None,
        }
    }
}

/// Defines which calendar day the daily CU window belongs to. Production uses
/// the machine's local timezone (the window resets at local midnight); tests
/// inject a fixed UTC offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayClock {
    Local,
    FixedOffsetSecs(i32),
}

impl DayClock {
    pub fn date_of(self, t: DateTime<Utc>) -> String {
        match self {
            DayClock::Local => t.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string(),
            DayClock::FixedOffsetSecs(secs) => {
                let off = chrono::FixedOffset::east_opt(secs)
                    .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
                t.with_timezone(&off).format("%Y-%m-%d").to_string()
            }
        }
    }
}

/// Local calendar date (YYYY-MM-DD) for the current instant.
pub fn local_today() -> String {
    DayClock::Local.date_of(Utc::now())
}

/// Calendar day a persisted snapshot's daily window really belongs to.
/// Snapshots written before the local-midnight switch carry a UTC-dated
/// `daily_date`; `last_updated_at` is an absolute instant, so deriving the day
/// from it migrates them correctly. Falls back to the stored label.
fn snapshot_effective_day(snap: &UsageSnapshot, clock: DayClock) -> String {
    match snap.last_updated_at {
        Some(t) => clock.date_of(t),
        None => snap.daily_date.clone(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageSnapshot {
    pub balance_cu: Option<f64>,
    pub usage_rate_per_hour: Option<f64>,
    pub active_assignments: u32,
    pub session_cu_spent: f64,
    pub daily_cu_spent: f64,
    pub daily_date: String,
    pub last_updated_at: Option<DateTime<Utc>>,
    pub guardrail_triggered: bool,
    pub guardrail_reason: Option<String>,
    pub raw_output: Option<String>,
    #[serde(default)]
    pub last_refreshed_at: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ColabAccountSummary {
    pub id: String,
    pub email: String,
    pub label: String,
    pub added_at: String,
    pub is_active: bool,
    #[serde(default)]
    pub reauth_required: bool,
    #[serde(default)]
    pub usage: Option<UsageSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthPendingInfo {
    pub auth_url: String,
    pub state: String,
    pub redirect_uri: String,
}

impl Default for UsageSnapshot {
    fn default() -> Self {
        Self {
            balance_cu: None,
            usage_rate_per_hour: None,
            active_assignments: 0,
            session_cu_spent: 0.0,
            daily_cu_spent: 0.0,
            daily_date: local_today(),
            last_updated_at: None,
            guardrail_triggered: false,
            guardrail_reason: None,
            raw_output: None,
            last_refreshed_at: None,
            account_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColabSetupStatus {
    pub cli_found: bool,
    pub cli_path: Option<String>,
    pub cli_version: Option<String>,
    pub authenticated: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub accounts_count: usize,
    #[serde(default)]
    pub use_drive_cache: bool,
    #[serde(default)]
    pub drive_status: DriveStatus,
    #[serde(default)]
    pub drive_cache_path: String,
    #[serde(default)]
    pub onboarding_dismissed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveStatus {
    #[default]
    Disabled,
    Configured,
    Mounting,
    AuthRequired,
    Mounted,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveAuthAutoDetect {
    /// Actively polling Colab's session-specific `credentials-propagation` dry-run endpoint
    /// to detect completed Google approval without requiring a second manual click.
    Checking,
    /// Auto-detection is unavailable for the active CLI/account/session; user must click
    /// Confirm after granting access in the browser.
    ManualOnly,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriveConnectionState {
    pub drive_status: DriveStatus,
    pub drive_auth_url: Option<String>,
    pub drive_error: Option<String>,
    pub drive_cache_path: String,
    #[serde(default)]
    pub drive_account_email: Option<String>,
    #[serde(default)]
    pub drive_used_gb: Option<f64>,
    #[serde(default)]
    pub drive_total_gb: Option<f64>,
    #[serde(default)]
    pub drive_cache_used_gb: Option<f64>,
    #[serde(default)]
    pub drive_persistent_configured: bool,
    /// The saved Drive login was made with another OAuth client than the one configured now
    /// (`drive_client_id`): it keeps working until that client stops, but the configured client
    /// is only used after the login is removed and made again.
    #[serde(default)]
    pub drive_client_reauth_needed: bool,
    /// Present only while `drive_status == DriveStatus::AuthRequired`: indicates whether
    /// session-specific dry-run auto-resume is polling or has fallen back to manual confirm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive_auth_auto_detect: Option<DriveAuthAutoDetect>,
}

impl DriveConnectionState {
    pub fn from_config(config: &AppConfig) -> Self {
        Self {
            drive_status: if config.use_drive_cache {
                DriveStatus::Configured
            } else {
                DriveStatus::Disabled
            },
            drive_auth_url: None,
            drive_error: None,
            drive_cache_path: config.drive_cache_path.clone(),
            drive_account_email: None,
            drive_used_gb: None,
            drive_total_gb: None,
            drive_cache_used_gb: None,
            drive_persistent_configured: false,
            drive_client_reauth_needed: false,
            drive_auth_auto_detect: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    Debug,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub id: u64,
    pub timestamp: DateTime<Utc>,
    pub service: Option<ServiceId>,
    pub level: LogLevel,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardState {
    pub config: AppConfig,
    pub services: HashMap<ServiceId, ServiceRuntimeState>,
    pub usage: UsageSnapshot,
    pub catalog: Vec<ModelEntry>,
    pub api_base_url: String,
    pub openai_base_url: String,
    pub anthropic_base_url: String,
    pub drive_status: DriveStatus,
    pub drive_auth_url: Option<String>,
    pub drive_error: Option<String>,
    pub drive_cache_path: String,
    #[serde(default)]
    pub drive_account_email: Option<String>,
    #[serde(default)]
    pub drive_used_gb: Option<f64>,
    #[serde(default)]
    pub drive_total_gb: Option<f64>,
    #[serde(default)]
    pub drive_cache_used_gb: Option<f64>,
    #[serde(default)]
    pub drive_persistent_configured: bool,
    #[serde(default)]
    pub drive_client_reauth_needed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive_auth_auto_detect: Option<DriveAuthAutoDetect>,
    #[serde(default)]
    pub accounts: Vec<ColabAccountSummary>,
    #[serde(default)]
    pub active_account_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RuntimeMetricsSnapshot {
    pub http_requests_total: u64,
    pub http_errors_total: u64,
    pub upstream_errors_total: u64,
    pub provision_attempts_total: u64,
    pub provision_failures_total: u64,
    pub tunnel_reconnects_total: u64,
    pub oauth_completions_total: u64,
    pub oauth_failures_total: u64,
    pub critical_alerts_emitted: u64,
    pub critical_alerts_suppressed: u64,
}

#[derive(Debug, Default)]
pub struct RuntimeMetrics {
    pub http_requests_total: AtomicU64,
    pub http_errors_total: AtomicU64,
    pub upstream_errors_total: AtomicU64,
    pub provision_attempts_total: AtomicU64,
    pub provision_failures_total: AtomicU64,
    pub tunnel_reconnects_total: AtomicU64,
    pub oauth_completions_total: AtomicU64,
    pub oauth_failures_total: AtomicU64,
    pub critical_alerts_emitted: AtomicU64,
    pub critical_alerts_suppressed: AtomicU64,
}

impl RuntimeMetrics {
    pub fn snapshot(&self) -> RuntimeMetricsSnapshot {
        RuntimeMetricsSnapshot {
            http_requests_total: self.http_requests_total.load(Ordering::Relaxed),
            http_errors_total: self.http_errors_total.load(Ordering::Relaxed),
            upstream_errors_total: self.upstream_errors_total.load(Ordering::Relaxed),
            provision_attempts_total: self.provision_attempts_total.load(Ordering::Relaxed),
            provision_failures_total: self.provision_failures_total.load(Ordering::Relaxed),
            tunnel_reconnects_total: self.tunnel_reconnects_total.load(Ordering::Relaxed),
            oauth_completions_total: self.oauth_completions_total.load(Ordering::Relaxed),
            oauth_failures_total: self.oauth_failures_total.load(Ordering::Relaxed),
            critical_alerts_emitted: self.critical_alerts_emitted.load(Ordering::Relaxed),
            critical_alerts_suppressed: self.critical_alerts_suppressed.load(Ordering::Relaxed),
        }
    }
}

pub struct AppState {
    pub config: RwLock<AppConfig>,
    pub services: RwLock<HashMap<ServiceId, ServiceRuntimeState>>,
    pub usage: RwLock<UsageSnapshot>,
    pub usage_refresh_lock: Mutex<()>,
    /// Serializes config.json writes so the file on disk always reflects the newest in-memory config.
    config_save_lock: Mutex<()>,
    cli_authenticated: RwLock<Option<bool>>,
    pub drive: RwLock<DriveConnectionState>,
    pub drive_mount_lock: Arc<Mutex<()>>,
    pub drive_auth_tx: Mutex<Option<(Option<ServiceId>, oneshot::Sender<bool>)>>,
    pub logs: RwLock<VecDeque<LogEntry>>,
    pub mcp_activity: RwLock<VecDeque<McpCallRecord>>,
    pub mcp_pending_approvals: Mutex<HashMap<String, oneshot::Sender<Result<(), String>>>>,
    pub chats: Mutex<ChatStore>,
    pub images: Mutex<crate::images::ImageStore>,
    pub tunnels: Mutex<HashMap<ServiceId, ManagedChild>>,
    pub proxy_tunnels: Mutex<HashMap<ServiceId, tokio::task::JoinHandle<()>>>,
    pub child_pgids: PgidRegistry,
    shutdown_cleanup_lock: std::sync::Mutex<()>,
    pub http_servers: Mutex<ManagedHttpServers>,
    pub start_locks: HashMap<ServiceId, Arc<Mutex<()>>>,
    pub assign_lock: Mutex<()>,
    pub service_cancel_tx: HashMap<ServiceId, watch::Sender<u64>>,
    pub service_status_notify: HashMap<ServiceId, Arc<tokio::sync::Notify>>,
    pub http_client: reqwest::Client,
    pub(crate) app_handle: RwLock<Option<tauri::AppHandle>>,
    log_seq: AtomicU64,
    last_known_balance: Mutex<Option<f64>>,
    pub accounts: RwLock<AccountsStore>,
    pub usage_by_account: RwLock<HashMap<String, UsageSnapshot>>,
    last_known_balance_by_account: Mutex<HashMap<String, Option<f64>>>,
    day_clock: DayClock,
    pub pending_oauth: Mutex<Option<PendingOAuthSession>>,
    pub account_token_cache: Mutex<HashMap<String, CachedAccessToken>>,
    pub drive_token_cache: Mutex<HashMap<PathBuf, crate::colab::drive_oauth::CachedDriveToken>>,
    pub desktop_drive_setup: Mutex<()>,
    pub desktop_drive_cancel: watch::Sender<()>,
    pub drive_token_refresh_lock: Mutex<()>,
    pub switch_account_lock: Mutex<()>,
    pub usage_history: crate::usage_history::UsageHistoryStore,
    /// Persistent job ledger (CDX-1): history of service/image actions with staged events.
    pub job_ledger: crate::job_ledger::JobLedger,
    pub machines: Mutex<crate::machines::MachinesCache>,
    pub machine_probe_lock: Mutex<()>,
    /// The "request a machine" search (see `colab::machine_request`).
    pub machine_request: std::sync::Mutex<crate::colab::machine_request::MachineRequestSlot>,
    /// Fallback GPUs approved for the start in progress only (never written to the config).
    pub once_retry_gpus:
        std::sync::Mutex<HashMap<crate::config::ServiceId, Vec<crate::config::GpuType>>>,
    /// Requested machines whose release (`colab stop`) is in flight.
    pub releasing_spares: std::sync::Mutex<std::collections::HashSet<String>>,
    pub last_update_check: RwLock<Option<crate::updater::UpdateCheckResult>>,
    pub metrics: RuntimeMetrics,
    alert_cooldowns: std::sync::Mutex<HashMap<String, std::time::Instant>>,
    /// Set when the CU guardrail failed to stop every VM, so the next poll retries the kill
    /// even though the guardrail is already marked triggered.
    pub guardrail_kill_pending: std::sync::atomic::AtomicBool,
    request_activity: std::sync::Mutex<HashMap<ServiceId, RequestActivity>>,
    /// Secrets store for the app's own secrets and per-service API keys (CDX-3).
    pub secrets: crate::secrets::SecretsStore,
    /// Active per-service API keys (service -> key), loaded from the secrets store.
    pub service_api_keys: RwLock<HashMap<ServiceId, String>>,
    /// Last successful use of each API-key reference, for the Settings status.
    pub service_api_key_last_used: std::sync::Mutex<HashMap<String, i64>>,
    /// Cancellation flags for active file transfers (CDX-2), keyed by ledger job id.
    pub transfer_cancels: std::sync::Mutex<
        HashMap<String, Arc<std::sync::atomic::AtomicBool>>,
    >,
    /// Worker base URL per video job id (CDX-8) so content can be fetched after completion.
    pub video_worker_bases: std::sync::Mutex<HashMap<String, String>>,
    /// Cancellation flags for active video jobs, keyed by ledger job id.
    pub video_cancels: std::sync::Mutex<
        HashMap<String, Arc<std::sync::atomic::AtomicBool>>,
    >,
    /// Key for the `/blender/v1/*` gateway (`<app_config_dir>/blender_api_key`). Empty means
    /// the Blender gateway refuses every request (fail-closed).
    pub blender_api_key: String,
    /// Token for the current Blender worker launch; rotated on every launch/reattach.
    pub blender_worker_token: std::sync::RwLock<Option<WorkerToken>>,
    /// Canonical Blender worker details (see [`BlenderRuntimeMeta`]).
    pub blender_meta: std::sync::RwLock<Option<BlenderRuntimeMeta>>,
    /// Outcome of the last pre-stop rescue (also returned by `POST /blender/v1/stop`).
    pub blender_last_rescue: std::sync::RwLock<Option<RescueInfo>>,
    /// Number of `blender_gateway::pre_stop` runs (per state, so parallel tests do not race).
    pub pre_stop_calls: AtomicU64,
    /// Test hook: every notification payload dispatched through `send_system_notification`.
    #[cfg(test)]
    pub(crate) notification_log: std::sync::Mutex<Vec<crate::notifications::NotificationPayload>>,
}

/// Per-service count of proxied requests currently in flight and when the last one finished.
#[derive(Debug, Clone, Copy, Default)]
pub struct RequestActivity {
    pub in_flight: u32,
    pub last_finished_at: Option<DateTime<Utc>>,
}

/// RAII marker for an API/MCP request that is using a service's VM. While at least one is
/// alive the idle-timeout watchdog must not stop the VM; dropping it records the finish time
/// so the idle countdown starts when the request ends, not when it began.
pub struct InflightRequestGuard {
    state: Arc<AppState>,
    service: ServiceId,
}

impl Drop for InflightRequestGuard {
    fn drop(&mut self) {
        let mut map = self
            .state
            .request_activity
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(self.service).or_default();
        entry.in_flight = entry.in_flight.saturating_sub(1);
        entry.last_finished_at = Some(Utc::now());
    }
}

impl AppState {
    /// Applies `f` to the shared config and persists the result. Mutation, snapshot and write all
    /// happen under `config_save_lock`, so concurrent writers (UI commands, MCP tools, watchdog)
    /// cannot write an older snapshot over a newer one. If `f` or the save fails, nothing changes.
    pub async fn mutate_config<R>(
        &self,
        path: Option<&std::path::Path>,
        f: impl FnOnce(&mut AppConfig) -> Result<R, String>,
    ) -> Result<(R, AppConfig), String> {
        let _save_guard = self.config_save_lock.lock().await;
        let mut snapshot = self.config.read().await.clone();
        let out = f(&mut snapshot)?;
        // Test-only: delay older snapshots longer than newer ones so any reordering between
        // "take snapshot" and "write file" shows up as a stale file on disk.
        #[cfg(test)]
        tokio::time::sleep(std::time::Duration::from_millis(
            30u64.saturating_sub(snapshot.custom_models.len() as u64),
        ))
        .await;
        match path {
            Some(p) => snapshot.save_with_secrets_to_path(p)?,
            None => snapshot.save()?,
        }
        // Commit to memory only after the file is safely on disk, so a failed save leaves both
        // views unchanged.
        *self.config.write().await = snapshot.clone();
        Ok((out, snapshot))
    }

    pub fn new(config: AppConfig) -> Arc<Self> {
        Self::new_with_accounts(config, AccountsStore::empty())
    }

    pub fn new_with_accounts(config: AppConfig, accounts_store: AccountsStore) -> Arc<Self> {
        Self::new_with_accounts_clock(config, accounts_store, DayClock::Local)
    }

    pub fn new_with_accounts_clock(
        config: AppConfig,
        accounts_store: AccountsStore,
        day_clock: DayClock,
    ) -> Arc<Self> {
        Self::build(config, accounts_store, day_clock, String::new(), None)
    }

    /// Test constructor with an explicit secrets store directory (never touches the real
    /// keychain or the app support directory).
    #[cfg(test)]
    pub fn new_with_secrets_dir(config: AppConfig, dir: impl Into<PathBuf>) -> Arc<Self> {
        Self::build(
            config,
            AccountsStore::empty(),
            DayClock::Local,
            String::new(),
            Some(dir.into()),
        )
    }

    /// Production constructor: like [`Self::new_with_accounts`] plus the Blender gateway key
    /// from [`crate::config::ensure_blender_api_key`].
    pub fn new_with_accounts_and_blender_key(
        config: AppConfig,
        accounts_store: AccountsStore,
        blender_api_key: String,
    ) -> Arc<Self> {
        Self::build(config, accounts_store, DayClock::Local, blender_api_key, None)
    }

    /// [`Self::new`] with a Blender gateway key (tests of the Blender gateway/CLI).
    pub fn new_with_blender_key(config: AppConfig, blender_api_key: String) -> Arc<Self> {
        Self::new_with_accounts_and_blender_key(config, AccountsStore::empty(), blender_api_key)
    }

    fn build(
        config: AppConfig,
        accounts_store: AccountsStore,
        day_clock: DayClock,
        blender_api_key: String,
        secrets_dir: Option<PathBuf>,
    ) -> Arc<Self> {
        let mut services = HashMap::new();
        let mut start_locks = HashMap::new();
        let mut service_cancel_tx = HashMap::new();
        let mut service_status_notify = HashMap::new();
        for svc in ServiceId::all() {
            let port = config
                .services
                .get(&svc)
                .map(|c| c.local_port)
                .unwrap_or_else(|| svc.default_local_port());
            services.insert(svc, ServiceRuntimeState::initial(svc, port));
            start_locks.insert(svc, Arc::new(Mutex::new(())));
            let (cancel_tx, _) = watch::channel(0u64);
            service_cancel_tx.insert(svc, cancel_tx);
            service_status_notify.insert(svc, Arc::new(tokio::sync::Notify::new()));
        }

        let today = day_clock.date_of(Utc::now());
        let mut usage_by_account = HashMap::new();
        let mut last_known_balance_by_account = HashMap::new();
        for acct in &accounts_store.accounts {
            if let Some(mut snap) = acct.last_usage.clone() {
                snap.account_id = Some(acct.id.clone());
                snap.session_cu_spent = 0.0;
                if snapshot_effective_day(&snap, day_clock) != today {
                    snap.daily_date = today.clone();
                    snap.daily_cu_spent = 0.0;
                    snap.guardrail_triggered = false;
                    snap.guardrail_reason = None;
                    // The persisted balance is from an earlier day: whatever was burned since
                    // then belongs to previous days, so the first poll after this restart must
                    // establish a fresh baseline instead of booking it all as today's spend.
                } else {
                    // Same local day (also migrates legacy UTC-dated labels).
                    snap.daily_date = today.clone();
                    last_known_balance_by_account.insert(acct.id.clone(), snap.balance_cu);
                }
                usage_by_account.insert(acct.id.clone(), snap);
            }
        }

        let initial_usage = accounts_store
            .active_account_id
            .as_ref()
            .and_then(|id| {
                usage_by_account.get(id).cloned().or_else(|| {
                    Some(UsageSnapshot {
                        account_id: Some(id.clone()),
                        ..Default::default()
                    })
                })
            })
            .unwrap_or_default();

        let usage_history = crate::usage_history::UsageHistoryStore::new(
            accounts_store.root_dir().map(|r| r.join("usage_history")),
        );
        let job_ledger = crate::job_ledger::JobLedger::new(crate::job_ledger::default_ledger_root());
        let initial_drive = DriveConnectionState::from_config(&config);
        let has_explicit_secrets_dir = secrets_dir.is_some();
        let secrets = match secrets_dir {
            Some(dir) => crate::secrets::SecretsStore::new(dir),
            None => crate::secrets::SecretsStore::new(AppConfig::app_config_dir()),
        };
        // Unit tests that did not pass a temporary store must never read the developer's real
        // keychain/application-support directory.
        let service_api_keys = if cfg!(test) && !has_explicit_secrets_dir {
            HashMap::new()
        } else {
            secrets.service_keys()
        };
        let http_client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(crate::env_check::upstream_timeout_secs()))
            .pool_idle_timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("failed to build reqwest client");

        Arc::new(Self {
            secrets,
            service_api_keys: RwLock::new(service_api_keys),
            service_api_key_last_used: std::sync::Mutex::new(HashMap::new()),
            transfer_cancels: std::sync::Mutex::new(HashMap::new()),
            video_worker_bases: std::sync::Mutex::new(HashMap::new()),
            video_cancels: std::sync::Mutex::new(HashMap::new()),
            config: RwLock::new(config),
            services: RwLock::new(services),
            usage: RwLock::new(initial_usage),
            usage_refresh_lock: Mutex::new(()),
            config_save_lock: Mutex::new(()),
            cli_authenticated: RwLock::new(None),
            drive: RwLock::new(initial_drive),
            drive_mount_lock: Arc::new(Mutex::new(())),
            drive_auth_tx: Mutex::new(None),
            logs: RwLock::new(VecDeque::with_capacity(MAX_LOG_ENTRIES)),
            mcp_activity: RwLock::new(VecDeque::with_capacity(MAX_MCP_RECORDS)),
            mcp_pending_approvals: Mutex::new(HashMap::new()),
            chats: Mutex::new(ChatStore::load()),
            images: Mutex::new(crate::images::ImageStore::load()),
            tunnels: Mutex::new(HashMap::new()),
            proxy_tunnels: Mutex::new(HashMap::new()),
            child_pgids: Arc::new(std::sync::Mutex::new(HashSet::new())),
            shutdown_cleanup_lock: std::sync::Mutex::new(()),
            http_servers: Mutex::new(ManagedHttpServers::default()),
            start_locks,
            assign_lock: Mutex::new(()),
            service_cancel_tx,
            service_status_notify,
            http_client,
            app_handle: RwLock::new(None),
            log_seq: AtomicU64::new(1),
            last_known_balance: Mutex::new(None),
            accounts: RwLock::new(accounts_store),
            usage_by_account: RwLock::new(usage_by_account),
            day_clock,
            last_known_balance_by_account: Mutex::new(last_known_balance_by_account),
            pending_oauth: Mutex::new(None),
            account_token_cache: Mutex::new(HashMap::new()),
            drive_token_cache: Mutex::new(HashMap::new()),
            desktop_drive_setup: Mutex::new(()),
            desktop_drive_cancel: watch::channel(()).0,
            drive_token_refresh_lock: Mutex::new(()),
            switch_account_lock: Mutex::new(()),
            usage_history,
            job_ledger,
            machines: Mutex::new(crate::machines::MachinesCache::default()),
            machine_probe_lock: Mutex::new(()),
            machine_request: std::sync::Mutex::new(Default::default()),
            once_retry_gpus: std::sync::Mutex::new(Default::default()),
            releasing_spares: std::sync::Mutex::new(Default::default()),
            last_update_check: RwLock::new(None),
            metrics: RuntimeMetrics::default(),
            alert_cooldowns: std::sync::Mutex::new(HashMap::new()),
            guardrail_kill_pending: std::sync::atomic::AtomicBool::new(false),
            request_activity: std::sync::Mutex::new(HashMap::new()),
            blender_api_key,
            blender_worker_token: std::sync::RwLock::new(None),
            blender_meta: std::sync::RwLock::new(None),
            blender_last_rescue: std::sync::RwLock::new(None),
            pre_stop_calls: AtomicU64::new(0),
            #[cfg(test)]
            notification_log: std::sync::Mutex::new(Vec::new()),
        })
    }

    pub fn kill_all_child_groups_sync(&self) {
        let _cleanup_guard = match self.shutdown_cleanup_lock.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let mut pgids: Vec<u32> = match self.child_pgids.lock() {
            Ok(mut guard) => guard.drain().collect(),
            Err(poisoned) => poisoned.into_inner().drain().collect(),
        };
        for &pid in &pgids {
            unregister_signal_pgid(pid);
        }

        if let Ok(tunnels) = self.tunnels.try_lock() {
            for managed in tunnels.values() {
                if let Some(pid) = managed.id() {
                    if !pgids.contains(&pid) {
                        pgids.push(pid);
                    }
                }
            }
        }

        if !pgids.is_empty() {
            #[cfg(unix)]
            {
                const SIGTERM: std::os::raw::c_int = 15;
                for &pid in &pgids {
                    let _ = kill_unix_pgid(pid, SIGTERM);
                }

                for _ in 0..10 {
                    if let Ok(mut tunnels) = self.tunnels.try_lock() {
                        for managed in tunnels.values_mut() {
                            let _ = managed.child.try_wait();
                        }
                    }
                    if pgids.iter().all(|&pid| !is_process_group_alive_unix(pid)) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }

                for &pid in &pgids {
                    if is_process_group_alive_unix(pid) {
                        kill_process_group_sync(pid);
                    }
                }
            }
            #[cfg(windows)]
            {
                for &pid in &pgids {
                    kill_process_group_sync(pid);
                }
            }
        }

        if let Ok(mut tunnels) = self.tunnels.try_lock() {
            for (_, mut managed) in tunnels.drain() {
                let _ = managed.child.try_wait();
                managed.disarm();
            }
        }
        if let Ok(mut proxies) = self.proxy_tunnels.try_lock() {
            for (_, handle) in proxies.drain() {
                handle.abort();
            }
        }
    }

    pub async fn upsert_mcp_record(&self, record: McpCallRecord) {
        {
            let mut list = self.mcp_activity.write().await;
            if let Some(existing) = list.iter_mut().find(|r| r.id == record.id) {
                *existing = record.clone();
            } else {
                if list.len() >= MAX_MCP_RECORDS {
                    list.pop_front();
                }
                list.push_back(record.clone());
            }
        }
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let _ = handle.emit("mcp-activity-updated", &record);
        }
    }

    pub async fn get_mcp_activity(&self, limit: Option<usize>) -> Vec<McpCallRecord> {
        let list = self.mcp_activity.read().await;
        let mut out: Vec<McpCallRecord> = list.iter().cloned().collect();
        out.reverse(); // Most recent first
        if let Some(lim) = limit {
            out.truncate(lim);
        }
        out
    }

    pub async fn clear_mcp_activity(&self) {
        let mut list = self.mcp_activity.write().await;
        list.retain(|r| {
            r.status == McpCallStatus::PendingApproval || r.status == McpCallStatus::Running
        });
    }

    pub async fn register_mcp_approval(
        &self,
        call_id: String,
    ) -> oneshot::Receiver<Result<(), String>> {
        let (tx, rx) = oneshot::channel();
        let mut map = self.mcp_pending_approvals.lock().await;
        map.insert(call_id, tx);
        rx
    }

    pub async fn resolve_mcp_approval(
        &self,
        call_id: &str,
        approve: bool,
        reason: Option<String>,
    ) -> Result<McpCallRecord, String> {
        let tx = {
            let mut map = self.mcp_pending_approvals.lock().await;
            map.remove(call_id)
        };
        if let Some(sender) = tx {
            let decision = if approve {
                Ok(())
            } else {
                Err(reason
                    .clone()
                    .unwrap_or_else(|| crate::errors::MCP_REJECTED_BY_USER.to_string()))
            };
            let _ = sender.send(decision);
        }

        let updated = {
            let mut list = self.mcp_activity.write().await;
            let rec = list
                .iter_mut()
                .find(|r| r.id == call_id)
                .ok_or_else(|| format!("MCP call `{call_id}` not found."))?;
            // Only a call still waiting for approval can change state; a late decision must not
            // rewrite a call that already ran (or finished) as rejected.
            if rec.status == McpCallStatus::PendingApproval {
                if approve {
                    rec.status = McpCallStatus::Running;
                } else {
                    rec.status = McpCallStatus::Rejected;
                    rec.error = Some(reason.unwrap_or_else(|| crate::errors::MCP_REJECTED_BY_USER.to_string()));
                }
            }
            rec.clone()
        };

        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let _ = handle.emit("mcp-activity-updated", &updated);
        }
        Ok(updated)
    }

    pub async fn get_mcp_connection_info(&self) -> McpConnectionInfo {
        let cfg = self.config.read().await;
        let http_url = format!("http://127.0.0.1:{}/mcp", cfg.mcp_port);
        let exe_path = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "colab-dashboard".to_string());
        let snippet = serde_json::to_string_pretty(&serde_json::json!({
            "mcpServers": {
                "colab-dashboard": {
                    "command": exe_path,
                    "args": ["--mcp"]
                }
            }
        }))
        .unwrap_or_default();

        McpConnectionInfo {
            enabled: cfg.mcp_enabled,
            require_approval: cfg.mcp_require_approval,
            port: cfg.mcp_port,
            http_url,
            stdio_command: exe_path,
            stdio_args: vec!["--mcp".to_string()],
            config_snippet_json: snippet,
            tools_count: 10,
        }
    }

    pub async fn set_app_handle(&self, handle: tauri::AppHandle) {
        let mut guard = self.app_handle.write().await;
        *guard = Some(handle);
    }

    pub async fn focus_main_window(&self) {
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            use tauri::Manager;
            if let Some(win) = handle.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        }
    }

    pub fn notify_service_status_changed(&self, service: ServiceId) {
        if let Some(n) = self.service_status_notify.get(&service) {
            n.notify_waiters();
        }
    }

    pub async fn emit_service_state(&self, service: ServiceId) {
        self.notify_service_status_changed(service);
        let payload = {
            let services = self.services.read().await;
            services.get(&service).cloned()
        };
        if let (Some(rt), Some(handle)) = (payload, self.app_handle.read().await.as_ref()) {
            let _ = handle.emit("service-state-changed", self.ui_service_copy(rt));
        }
    }

    pub async fn emit_usage(&self, snapshot: &UsageSnapshot) {
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let _ = handle.emit("usage-updated", snapshot);
        }
    }

    pub async fn emit_machines(&self, machines: &[crate::machines::MachineInfo]) {
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let _ = handle.emit("machines-updated", machines);
        }
    }

    async fn record_usage_history(
        &self,
        account_id: Option<&str>,
        balance_cu: Option<f64>,
        usage_rate_per_hour: Option<f64>,
        active_assignments: u32,
    ) {
        if balance_cu.is_none() && usage_rate_per_hour.is_none() {
            return;
        }
        self.usage_history
            .record(
                account_id,
                crate::usage_history::UsageSample {
                    ts: Utc::now(),
                    balance_cu,
                    rate_per_hour: usage_rate_per_hour,
                    active_assignments,
                },
            )
            .await;
    }

    #[cfg(test)]
    pub(crate) fn sent_notifications(&self) -> Vec<crate::notifications::NotificationPayload> {
        self.notification_log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub async fn emit_notification(&self, payload: &crate::notifications::NotificationPayload) {
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let _ = handle.emit("system-notification", payload);
        }
    }

    pub async fn emit_accounts(&self, accounts: &[ColabAccountSummary]) {
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let _ = handle.emit("accounts-updated", accounts);
        }
    }

    pub async fn emit_accounts_snapshot(&self) {
        let summaries = self.list_account_summaries().await;
        self.emit_accounts(&summaries).await;
    }

    pub async fn cli_authenticated(&self) -> Option<bool> {
        *self.cli_authenticated.read().await
    }

    pub async fn set_cli_authenticated(&self, authed: Option<bool>) {
        *self.cli_authenticated.write().await = authed;
    }

    pub(crate) async fn active_account_email(&self) -> Option<String> {
        let store = self.accounts.read().await;
        let active_id = store.active_account_id.as_deref();
        store
            .accounts
            .iter()
            .find(|a| active_id == Some(a.id.as_str()))
            .or_else(|| store.accounts.first())
            .map(|a| a.email.clone())
    }

    pub async fn active_drive_credentials_path(&self) -> PathBuf {
        let store = self.accounts.read().await;
        if let Some(active_id) = store.active_account_id.as_deref() {
            if let Some(path) = store.drive_oauth_path(active_id) {
                return path;
            }
        }
        let base_dir = store
            .root_dir()
            .map(PathBuf::from)
            .unwrap_or_else(AppConfig::app_config_dir);
        base_dir.join("drive_oauth.json")
    }

    /// `(a saved Drive login exists, it was made with another OAuth client than configured)`.
    async fn persistent_drive_login(&self) -> (bool, bool) {
        let path = self.active_drive_credentials_path().await;
        let configured = self
            .config
            .read()
            .await
            .drive_client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        crate::colab::drive_oauth::persistent_drive_login_status(&path, configured.as_deref())
    }

    pub async fn get_drive_state(&self) -> DriveConnectionState {
        let email = self.active_account_email().await;
        let (persistent, reauth) = self.persistent_drive_login().await;
        let mut snap = self.drive.read().await.clone();
        snap.drive_account_email = email;
        snap.drive_persistent_configured = persistent;
        snap.drive_client_reauth_needed = reauth;
        snap
    }

    /// Desktop login changes must preserve VM mount state and any pending approval.
    pub async fn refresh_desktop_drive_login(&self) -> DriveConnectionState {
        let (connected, reauth) = self.persistent_drive_login().await;
        let snapshot = {
            let mut drive = self.drive.write().await;
            drive.drive_persistent_configured = connected;
            drive.drive_client_reauth_needed = reauth;
            drive.drive_used_gb = None;
            drive.drive_total_gb = None;
            drive.drive_cache_used_gb = None;
            drive.clone()
        };
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let _ = handle.emit("drive-state-changed", &snapshot);
        }
        snapshot
    }

    pub async fn idle_drive_status(&self) -> DriveStatus {
        if self.config.read().await.use_drive_cache {
            DriveStatus::Configured
        } else {
            DriveStatus::Disabled
        }
    }

    pub async fn reset_drive_to_idle(&self) -> DriveConnectionState {
        let target = self.idle_drive_status().await;
        self.set_drive_state(target, None, None, None).await
    }

    pub async fn set_drive_state(
        &self,
        status: DriveStatus,
        auth_url: Option<String>,
        error: Option<String>,
        cache_path: Option<String>,
    ) -> DriveConnectionState {
        let email = self.active_account_email().await;
        let (persistent, reauth) = self.persistent_drive_login().await;
        let snapshot = {
            let mut drive = self.drive.write().await;
            drive.drive_status = status;
            drive.drive_auth_url = auth_url;
            drive.drive_error = error;
            drive.drive_account_email = email;
            drive.drive_persistent_configured = persistent;
            drive.drive_client_reauth_needed = reauth;
            if status != DriveStatus::AuthRequired {
                drive.drive_auth_auto_detect = None;
            }
            if let Some(path) = cache_path {
                drive.drive_cache_path = path;
            }
            drive.clone()
        };
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let _ = handle.emit("drive-state-changed", &snapshot);
        }
        snapshot
    }

    pub async fn set_drive_auth_auto_detect(
        &self,
        mode: Option<DriveAuthAutoDetect>,
    ) -> DriveConnectionState {
        let snapshot = {
            let mut drive = self.drive.write().await;
            if drive.drive_status == DriveStatus::AuthRequired {
                drive.drive_auth_auto_detect = mode;
            } else {
                drive.drive_auth_auto_detect = None;
            }
            drive.clone()
        };
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let _ = handle.emit("drive-state-changed", &snapshot);
        }
        snapshot
    }

    pub async fn set_drive_storage(
        &self,
        used_gb: Option<f64>,
        total_gb: Option<f64>,
        cache_used_gb: Option<f64>,
    ) -> DriveConnectionState {
        let email = self.active_account_email().await;
        let snapshot = {
            let mut drive = self.drive.write().await;
            drive.drive_account_email = email;
            drive.drive_used_gb = used_gb;
            drive.drive_total_gb = total_gb;
            drive.drive_cache_used_gb = cache_used_gb;
            drive.clone()
        };
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let _ = handle.emit("drive-state-changed", &snapshot);
        }
        snapshot
    }

    pub async fn register_pending_drive_auth(
        &self,
        owner: Option<ServiceId>,
        tx: oneshot::Sender<bool>,
    ) {
        *self.drive_auth_tx.lock().await = Some((owner, tx));
    }

    pub async fn take_pending_drive_auth(&self) -> Option<oneshot::Sender<bool>> {
        self.drive_auth_tx.lock().await.take().map(|(_, tx)| tx)
    }

    pub async fn cancel_pending_drive_auth(&self) -> bool {
        if let Some((_, tx)) = self.drive_auth_tx.lock().await.take() {
            let _ = tx.send(false);
            true
        } else {
            false
        }
    }

    pub async fn cancel_pending_drive_auth_for_service(&self, service: ServiceId) -> bool {
        let mut guard = self.drive_auth_tx.lock().await;
        if matches!(guard.as_ref(), Some((Some(owner), _)) if *owner == service) {
            if let Some((_, tx)) = guard.take() {
                let _ = tx.send(false);
                return true;
            }
        }
        false
    }

    pub fn subscribe_service_cancel(&self, service: ServiceId) -> watch::Receiver<u64> {
        self.service_cancel_tx
            .get(&service)
            .expect("all ServiceId variants initialized in service_cancel_tx")
            .subscribe()
    }

    pub fn notify_service_cancel(&self, service: ServiceId) {
        if let Some(tx) = self.service_cancel_tx.get(&service) {
            tx.send_modify(|v| *v = v.wrapping_add(1));
        }
    }

    pub async fn set_boot_stage(
        &self,
        service: ServiceId,
        stage: BootStage,
        percent: Option<f32>,
        detail: Option<String>,
        last_log_line: Option<String>,
    ) {
        let updated = {
            let mut services = self.services.write().await;
            if let Some(rt) = services.get_mut(&service) {
                let stage_index = if stage == BootStage::Error {
                    rt.progress.stage_index
                } else {
                    stage.stage_index()
                };
                rt.progress.stage = stage;
                rt.progress.stage_index = stage_index;
                rt.progress.stage_total = if stage == BootStage::CheckingAccess {
                    0
                } else {
                    BOOT_STAGE_TOTAL
                };
                rt.progress.percent = percent;
                if detail.is_some() {
                    rt.progress.detail = detail;
                } else if matches!(stage, BootStage::Idle | BootStage::Ready) {
                    rt.progress.detail = None;
                }
                if let Some(line) = last_log_line {
                    rt.progress.last_log_line = Some(line);
                } else if stage == BootStage::Idle {
                    rt.progress.last_log_line = None;
                }
                rt.progress.updated_at = Some(Utc::now().to_rfc3339());
                Some(rt.clone())
            } else {
                None
            }
        };

        if let (Some(rt), Some(handle)) = (updated, self.app_handle.read().await.as_ref()) {
            let _ = handle.emit("service-state-changed", self.ui_service_copy(rt));
        }
    }

    pub async fn update_service_resources(
        &self,
        service: ServiceId,
        resources: Option<VmResources>,
    ) {
        let updated = {
            let mut services = self.services.write().await;
            if let Some(rt) = services.get_mut(&service) {
                if rt.status == ServiceStatus::Running && rt.resources != resources {
                    rt.resources = resources;
                    Some(rt.clone())
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let (Some(rt), Some(handle)) = (updated, self.app_handle.read().await.as_ref()) {
            let _ = handle.emit("service-state-changed", self.ui_service_copy(rt));
        }
    }

    pub async fn apply_parsed_progress(
        &self,
        service: ServiceId,
        stage: Option<BootStage>,
        percent: Option<f32>,
        detail: Option<String>,
        raw_line: &str,
    ) {
        let updated = {
            let mut services = self.services.write().await;
            if let Some(rt) = services.get_mut(&service) {
                if let Some(st) = stage {
                    rt.progress.stage = st;
                    if st != BootStage::Error {
                        rt.progress.stage_index = st.stage_index();
                    }
                    rt.progress.stage_total = BOOT_STAGE_TOTAL;
                }
                if let Some(pct) = percent {
                    rt.progress.percent = Some(pct.clamp(0.0, 100.0));
                }
                if detail.is_some() {
                    rt.progress.detail = detail;
                }
                if !raw_line.trim().is_empty() {
                    rt.progress.last_log_line = Some(raw_line.trim().to_string());
                }
                rt.progress.updated_at = Some(Utc::now().to_rfc3339());
                Some(rt.clone())
            } else {
                None
            }
        };

        if let (Some(rt), Some(handle)) = (updated, self.app_handle.read().await.as_ref()) {
            let _ = handle.emit("service-state-changed", self.ui_service_copy(rt));
        }
    }

    /// Redacts sensitive tokens and known emails before emitting structured tracing logs.
    pub fn redact_for_structured_log(&self, raw: &str) -> String {
        let cfg_guard = self.config.try_read().ok();
        let default_cfg = AppConfig::default();
        let cfg_ref = cfg_guard.as_deref().unwrap_or(&default_cfg);
        let emails: Vec<String> = self
            .accounts
            .try_read()
            .map(|store| store.accounts.iter().map(|a| a.email.clone()).collect())
            .unwrap_or_default();
        let mut out = crate::diagnostics::redact_sensitive_with_emails(raw, cfg_ref, &emails).0;
        // The generated Blender key is `sk-colab-…` (already caught above), but the key file can be
        // hand-edited to any value, and the worker token must never reach a log either.
        if self.blender_api_key.len() >= 8 && out.contains(&self.blender_api_key) {
            out = out.replace(&self.blender_api_key, "<REDACTED_BLENDER_API_KEY>");
        }
        if let Some(token) = self.blender_worker_token() {
            if token.expose().len() >= 8 && out.contains(token.expose()) {
                out = out.replace(token.expose(), "<REDACTED_WORKER_TOKEN>");
            }
        }
        out
    }

    /// Marks a request against `service` as in flight until the returned guard is dropped.
    pub fn begin_request(self: &Arc<Self>, service: ServiceId) -> InflightRequestGuard {
        self.request_activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(service)
            .or_default()
            .in_flight += 1;
        InflightRequestGuard {
            state: Arc::clone(self),
            service,
        }
    }

    pub fn request_activity(&self, service: ServiceId) -> RequestActivity {
        self.request_activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&service)
            .copied()
            .unwrap_or_default()
    }

    /// Returns `true` if a critical alert for `key` should be emitted now, or `false` if suppressed by `cooldown`.
    pub fn should_emit_critical_alert(&self, key: &str, cooldown: std::time::Duration) -> bool {
        let now = std::time::Instant::now();
        let mut guard = match self.alert_cooldowns.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(last) = guard.get(key) {
            if now.saturating_duration_since(*last) < cooldown {
                self.metrics
                    .critical_alerts_suppressed
                    .fetch_add(1, Ordering::Relaxed);
                return false;
            }
        }
        guard.insert(key.to_string(), now);
        self.metrics
            .critical_alerts_emitted
            .fetch_add(1, Ordering::Relaxed);
        true
    }

    pub fn emit_structured_log(
        &self,
        service: Option<ServiceId>,
        level: LogLevel,
        log_id: u64,
        raw_message: &str,
    ) {
        let svc_label = service.map(|s| s.as_str()).unwrap_or("system");
        let redacted = self.redact_for_structured_log(raw_message);
        match level {
            LogLevel::Error => {
                tracing::error!(service = svc_label, log_id, message = %redacted);
            }
            LogLevel::Warn => {
                tracing::warn!(service = svc_label, log_id, message = %redacted);
            }
            LogLevel::Info => {
                tracing::info!(service = svc_label, log_id, message = %redacted);
            }
            LogLevel::Debug => {
                tracing::debug!(service = svc_label, log_id, message = %redacted);
            }
        }
    }

    pub async fn push_log(
        &self,
        service: Option<ServiceId>,
        level: LogLevel,
        message: impl Into<String>,
    ) {
        let msg = message.into();
        let id = self.log_seq.fetch_add(1, Ordering::Relaxed);
        self.emit_structured_log(service, level, id, &msg);

        let entry = LogEntry {
            id,
            timestamp: Utc::now(),
            service,
            level,
            message: msg,
        };
        {
            let mut logs = self.logs.write().await;
            if logs.len() >= MAX_LOG_ENTRIES {
                logs.pop_front();
            }
            logs.push_back(entry.clone());
        }
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let _ = handle.emit("log-appended", &entry);
        }
    }

    pub async fn get_logs(
        &self,
        service_filter: Option<ServiceId>,
        limit: Option<usize>,
    ) -> Vec<LogEntry> {
        let logs = self.logs.read().await;
        // Walk from the newest entry and clone only what is returned, instead of cloning the
        // whole buffer and then cloning the tail a second time.
        let mut tail: Vec<LogEntry> = logs
            .iter()
            .rev()
            .filter(|entry| match service_filter {
                Some(svc) => entry.service == Some(svc),
                None => true,
            })
            .take(limit.unwrap_or(usize::MAX))
            .cloned()
            .collect();
        tail.reverse();
        tail
    }

    pub async fn clear_logs(&self, service_filter: Option<ServiceId>) {
        let mut logs = self.logs.write().await;
        match service_filter {
            None => logs.clear(),
            Some(svc) => logs.retain(|e| e.service != Some(svc)),
        }
    }

    pub async fn touch_activity(&self, service: ServiceId) {
        let mut services = self.services.write().await;
        if let Some(rt) = services.get_mut(&service) {
            rt.last_activity_at = Some(Utc::now());
        }
    }

    pub async fn record_usage_sample(
        &self,
        balance_cu: Option<f64>,
        usage_rate_per_hour: Option<f64>,
        active_assignments: u32,
        raw_output: String,
    ) -> UsageSnapshot {
        self.record_usage_sample_for_account(
            None,
            balance_cu,
            usage_rate_per_hour,
            active_assignments,
            raw_output,
        )
        .await
    }

    pub async fn record_usage_sample_for_account(
        &self,
        account_id: Option<&str>,
        balance_cu: Option<f64>,
        usage_rate_per_hour: Option<f64>,
        active_assignments: u32,
        raw_output: String,
    ) -> UsageSnapshot {
        self.record_usage_sample_at(
            account_id,
            balance_cu,
            usage_rate_per_hour,
            active_assignments,
            raw_output,
            Utc::now(),
        )
        .await
    }

    /// Same as `record_usage_sample_for_account` with an injectable clock instant.
    pub async fn record_usage_sample_at(
        &self,
        account_id: Option<&str>,
        balance_cu: Option<f64>,
        usage_rate_per_hour: Option<f64>,
        active_assignments: u32,
        raw_output: String,
        now: DateTime<Utc>,
    ) -> UsageSnapshot {
        let balance_cu = balance_cu.filter(|v| v.is_finite() && *v >= 0.0);
        let usage_rate_per_hour = usage_rate_per_hour.filter(|v| v.is_finite() && *v >= 0.0);
        let today = self.day_clock.date_of(now);

        let known_account = match account_id {
            Some(id) => self
                .accounts
                .read()
                .await
                .accounts
                .iter()
                .any(|a| a.id == id),
            None => true,
        };
        if known_account {
            self.record_usage_history(
                account_id,
                balance_cu,
                usage_rate_per_hour,
                active_assignments,
            )
            .await;
        }

        let Some(acc_id) = account_id else {
            let mut last_bal = self.last_known_balance.lock().await;
            let snapshot = {
                let mut usage = self.usage.write().await;

                if usage.daily_date != today {
                    usage.daily_date = today;
                    usage.daily_cu_spent = 0.0;
                    usage.guardrail_triggered = false;
                    usage.guardrail_reason = None;
                }

                if let (Some(prev), Some(curr)) = (*last_bal, balance_cu) {
                    if prev > curr {
                        let delta = prev - curr;
                        usage.session_cu_spent += delta;
                        usage.daily_cu_spent += delta;
                    }
                }
                if balance_cu.is_some() {
                    *last_bal = balance_cu;
                }

                usage.balance_cu = balance_cu;
                usage.usage_rate_per_hour = usage_rate_per_hour;
                usage.active_assignments = active_assignments;
                usage.last_updated_at = Some(now);
                usage.last_refreshed_at = Some(now.to_rfc3339());
                usage.raw_output = Some(raw_output);
                usage.clone()
            };

            self.emit_usage(&snapshot).await;
            return snapshot;
        };

        let exists = {
            let guard = self.accounts.read().await;
            guard.accounts.iter().any(|a| a.id == acc_id)
        };
        if !exists {
            return UsageSnapshot::default();
        }

        let snapshot = {
            let mut last_map = self.last_known_balance_by_account.lock().await;
            let prev_opt = last_map.get(acc_id).copied().flatten();
            let mut usage_map = self.usage_by_account.write().await;
            let entry = usage_map
                .entry(acc_id.to_string())
                .or_insert_with(|| UsageSnapshot {
                    account_id: Some(acc_id.to_string()),
                    ..Default::default()
                });

            if entry.daily_date != today {
                entry.daily_date = today;
                entry.daily_cu_spent = 0.0;
                entry.guardrail_triggered = false;
                entry.guardrail_reason = None;
            }

            if let (Some(prev), Some(curr)) = (prev_opt, balance_cu) {
                if prev > curr {
                    let delta = prev - curr;
                    entry.session_cu_spent += delta;
                    entry.daily_cu_spent += delta;
                }
            }
            if balance_cu.is_some() {
                last_map.insert(acc_id.to_string(), balance_cu);
            }

            entry.account_id = Some(acc_id.to_string());
            entry.balance_cu = balance_cu;
            entry.usage_rate_per_hour = usage_rate_per_hour;
            entry.active_assignments = active_assignments;
            entry.last_updated_at = Some(now);
            entry.last_refreshed_at = Some(now.to_rfc3339());
            entry.raw_output = Some(raw_output);
            entry.clone()
        };

        let is_active = {
            let mut guard = self.accounts.write().await;
            if let Some(rec) = guard.accounts.iter_mut().find(|a| a.id == acc_id) {
                rec.last_usage = Some(snapshot.clone());
            }
            let active = guard.active_account_id.as_deref() == Some(acc_id);
            if active {
                let mut usage = self.usage.write().await;
                *usage = snapshot.clone();
            }
            active
        };

        if is_active {
            self.emit_usage(&snapshot).await;
        }
        self.emit_accounts_snapshot().await;
        snapshot
    }

    pub async fn update_account_guardrail(
        &self,
        account_id: Option<&str>,
        triggered: bool,
        reason: Option<String>,
    ) -> Option<UsageSnapshot> {
        let Some(acc_id) = account_id else {
            let (changed, snap) = {
                let mut usage = self.usage.write().await;
                let changed =
                    usage.guardrail_triggered != triggered || usage.guardrail_reason != reason;
                usage.guardrail_triggered = triggered;
                usage.guardrail_reason = reason;
                (changed, usage.clone())
            };
            if changed {
                self.emit_usage(&snap).await;
            }
            return Some(snap);
        };

        let (changed, snap_opt) = {
            let mut usage_map = self.usage_by_account.write().await;
            if let Some(entry) = usage_map.get_mut(acc_id) {
                let changed =
                    entry.guardrail_triggered != triggered || entry.guardrail_reason != reason;
                entry.guardrail_triggered = triggered;
                entry.guardrail_reason = reason;
                (changed, Some(entry.clone()))
            } else {
                (false, None)
            }
        };

        let snap = snap_opt?;
        let is_active = {
            let mut guard = self.accounts.write().await;
            if let Some(rec) = guard.accounts.iter_mut().find(|a| a.id == acc_id) {
                rec.last_usage = Some(snap.clone());
            }
            let active = guard.active_account_id.as_deref() == Some(acc_id);
            if active {
                let mut usage = self.usage.write().await;
                *usage = snap.clone();
            }
            active
        };

        if is_active && changed {
            self.emit_usage(&snap).await;
        }
        if changed {
            self.emit_accounts_snapshot().await;
        }
        Some(snap)
    }

    pub async fn active_account_id(&self) -> Option<String> {
        self.accounts.read().await.active_account_id.clone()
    }

    pub async fn active_account_context(&self) -> Option<ColabAccountContext> {
        let guard = self.accounts.read().await;
        let id = guard.active_account_id.as_deref()?;
        guard.account_context(id)
    }

    /// Resolves a specific account's CLI auth context; `None` for an account id means the
    /// legacy/default CLI context (no explicit account credentials).
    pub async fn account_context_for(&self, account_id: Option<&str>) -> Option<ColabAccountContext> {
        let id = account_id?;
        let guard = self.accounts.read().await;
        guard.account_context(id)
    }

    /// Lightweight account metadata for the Machines page filter (no usage balances).
    pub async fn list_machine_accounts(&self) -> Vec<crate::machines::MachineAccount> {
        let guard = self.accounts.read().await;
        guard
            .accounts
            .iter()
            .map(|acct| crate::machines::MachineAccount {
                id: acct.id.clone(),
                email: acct.email.clone(),
                label: acct.label.clone(),
                is_active: guard.active_account_id.as_deref() == Some(acct.id.as_str()),
            })
            .collect()
    }

    pub async fn list_account_summaries(&self) -> Vec<ColabAccountSummary> {
        let guard = self.accounts.read().await;
        let usage_map = self.usage_by_account.read().await;
        guard
            .accounts
            .iter()
            .map(|acct| ColabAccountSummary {
                id: acct.id.clone(),
                email: acct.email.clone(),
                label: acct.label.clone(),
                added_at: acct.added_at.clone(),
                is_active: guard.active_account_id.as_deref() == Some(acct.id.as_str()),
                reauth_required: acct.reauth_required,
                usage: usage_map
                    .get(&acct.id)
                    .cloned()
                    .or_else(|| acct.last_usage.clone()),
            })
            .collect()
    }

    pub async fn active_service_names(&self) -> Vec<ServiceId> {
        let mut active = Vec::new();
        {
            let services = self.services.read().await;
            for svc in ServiceId::all() {
                if let Some(rt) = services.get(&svc) {
                    if matches!(
                        rt.status,
                        ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
                    ) {
                        active.push(svc);
                    }
                }
            }
        }
        {
            let tunnels = self.tunnels.lock().await;
            for svc in tunnels.keys() {
                if !active.contains(svc) {
                    active.push(*svc);
                }
            }
        }
        active
    }

    pub async fn reconcile_state_on_account_switch(&self, new_active_id: Option<String>) {
        self.cancel_pending_drive_auth().await;
        self.reset_drive_to_idle().await;
        self.set_cli_authenticated(None).await;

        let mut reset_services = Vec::new();
        {
            let mut services = self.services.write().await;
            for svc in ServiceId::all() {
                if let Some(rt) = services.get_mut(&svc) {
                    if rt.status == ServiceStatus::Error {
                        rt.status = ServiceStatus::Sleeping;
                        rt.tunnel_connected = false;
                        rt.error_message = None;
                        rt.progress = ServiceBootProgress::default();
                        rt.clear_telemetry();
                        reset_services.push(svc);
                    }
                }
            }
        }
        for svc in reset_services {
            self.emit_service_state(svc).await;
        }

        let new_usage = match new_active_id.as_deref() {
            Some(id) => {
                let map = self.usage_by_account.read().await;
                map.get(id).cloned().unwrap_or_else(|| UsageSnapshot {
                    account_id: Some(id.to_string()),
                    ..Default::default()
                })
            }
            None => {
                *self.last_known_balance.lock().await = None;
                UsageSnapshot::default()
            }
        };
        {
            let mut usage = self.usage.write().await;
            *usage = new_usage.clone();
        }
        self.emit_usage(&new_usage).await;
        self.emit_accounts_snapshot().await;
    }

    pub async fn upsert_account_record(
        &self,
        record: AccountRecord,
        set_active: bool,
    ) -> Result<ColabAccountSummary, String> {
        let (target_id, was_none_and_activated) = {
            let mut guard = self.accounts.write().await;
            let email_lower = record.email.trim().to_ascii_lowercase();
            let existing_idx = guard
                .accounts
                .iter()
                .position(|a| a.id == record.id || a.email.to_ascii_lowercase() == email_lower);

            let id = if let Some(idx) = existing_idx {
                let existing = &mut guard.accounts[idx];
                existing.email = record.email.trim().to_string();
                if !record.label.trim().is_empty() {
                    existing.label = record.label.trim().to_string();
                }
                existing.reauth_required = record.reauth_required;
                existing.id.clone()
            } else {
                guard.accounts.push(record.clone());
                record.id.clone()
            };

            let prev_active = guard.active_account_id.clone();
            if set_active || guard.active_account_id.is_none() {
                guard.active_account_id = Some(id.clone());
            }
            guard.save()?;
            let activated =
                prev_active.is_none() && guard.active_account_id.as_deref() == Some(id.as_str());
            (id, activated)
        };

        if was_none_and_activated {
            *self.last_known_balance.lock().await = None;
            let snap = {
                let map = self.usage_by_account.read().await;
                map.get(&target_id)
                    .cloned()
                    .unwrap_or_else(|| UsageSnapshot {
                        account_id: Some(target_id.clone()),
                        ..Default::default()
                    })
            };
            {
                let mut usage = self.usage.write().await;
                *usage = snap.clone();
            }
            self.emit_usage(&snap).await;
        }

        self.emit_accounts_snapshot().await;
        self.list_account_summaries()
            .await
            .into_iter()
            .find(|a| a.id == target_id)
            .ok_or_else(|| format!("Failed to retrieve upserted account `{target_id}`"))
    }

    pub async fn set_account_reauth_required(&self, account_id: &str, reauth_required: bool) {
        let changed = {
            let mut guard = self.accounts.write().await;
            if let Some(acct) = guard.accounts.iter_mut().find(|a| a.id == account_id) {
                if acct.reauth_required != reauth_required {
                    acct.reauth_required = reauth_required;
                    if guard.root_dir().is_some() {
                        let _ = guard.save();
                    }
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if changed {
            self.emit_accounts_snapshot().await;
        }
    }

    pub async fn remove_account_state(
        &self,
        account_id: &str,
    ) -> Result<(Option<String>, Option<PathBuf>), String> {
        let (was_active, active_running) = {
            let guard = self.accounts.read().await;
            if !guard.accounts.iter().any(|a| a.id == account_id) {
                return Err(crate::errors::account_not_found(account_id));
            }
            (
                guard.active_account_id.as_deref() == Some(account_id),
                self.active_service_names().await,
            )
        };

        if was_active && !active_running.is_empty() {
            let names: Vec<&str> = active_running.iter().map(|s| s.as_str()).collect();
            return Err(format!(
                "Cannot remove the active account {} ({}). Stop active services first.",
                crate::errors::SERVICES_ACTIVE_MARKER,
                names.join(", ")
            ));
        }

        let (new_active, dir_to_remove) = {
            let mut guard = self.accounts.write().await;
            let idx = guard
                .accounts
                .iter()
                .position(|a| a.id == account_id)
                .ok_or_else(|| crate::errors::account_not_found(account_id))?;
            guard.accounts.remove(idx);
            let dir = guard.account_dir(account_id);
            if was_active {
                guard.active_account_id = guard.accounts.first().map(|a| a.id.clone());
            }
            guard.save()?;
            (guard.active_account_id.clone(), dir)
        };

        {
            self.usage_by_account.write().await.remove(account_id);
            self.last_known_balance_by_account
                .lock()
                .await
                .remove(account_id);
            self.account_token_cache.lock().await.remove(account_id);
            if let Some(ref dir) = dir_to_remove {
                self.drive_token_cache
                    .lock()
                    .await
                    .remove(&dir.join("drive_oauth.json"));
            }
        }

        if was_active {
            self.reconcile_state_on_account_switch(new_active.clone())
                .await;
        } else {
            self.emit_accounts_snapshot().await;
        }
        crate::machines::forget_account(self, account_id).await;

        Ok((new_active, dir_to_remove))
    }

    pub async fn switch_active_account_state(
        &self,
        account_id: &str,
    ) -> Result<ColabAccountSummary, String> {
        let already_active = {
            let guard = self.accounts.read().await;
            if !guard.accounts.iter().any(|a| a.id == account_id) {
                return Err(crate::errors::account_not_found(account_id));
            }
            guard.active_account_id.as_deref() == Some(account_id)
        };

        if already_active {
            return self
                .list_account_summaries()
                .await
                .into_iter()
                .find(|a| a.id == account_id)
                .ok_or_else(|| crate::errors::account_not_found(account_id));
        }

        let active_running = self.active_service_names().await;
        if !active_running.is_empty() {
            let names: Vec<&str> = active_running.iter().map(|s| s.as_str()).collect();
            return Err(format!(
                "Cannot switch accounts {} ({}). Stop active services first.",
                crate::errors::SERVICES_ACTIVE_MARKER,
                names.join(", ")
            ));
        }

        {
            let mut guard = self.accounts.write().await;
            if !guard.accounts.iter().any(|a| a.id == account_id) {
                return Err(crate::errors::account_not_found(account_id));
            }
            guard.active_account_id = Some(account_id.to_string());
            guard.save()?;
        }

        self.reconcile_state_on_account_switch(Some(account_id.to_string()))
            .await;

        self.list_account_summaries()
            .await
            .into_iter()
            .find(|a| a.id == account_id)
            .ok_or_else(|| crate::errors::account_not_found(account_id))
    }

    pub async fn get_catalog(&self) -> Vec<ModelEntry> {
        let cfg = self.config.read().await;
        load_merged_catalog(&cfg.custom_models)
    }

    /// Copy of `rt` for desktop-UI payloads (`error_code`, Blender details).
    pub fn ui_service_copy(&self, rt: ServiceRuntimeState) -> ServiceRuntimeState {
        let meta = self.blender_meta_snapshot();
        rt.with_ui_extras(meta.as_ref())
    }

    pub fn blender_meta_snapshot(&self) -> Option<BlenderRuntimeMeta> {
        self.blender_meta
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Replaces the canonical Blender details (`None` clears them).
    pub fn set_blender_meta(&self, meta: Option<BlenderRuntimeMeta>) {
        *self.blender_meta.write().unwrap_or_else(|e| e.into_inner()) = meta;
    }

    /// Applies `f` to the canonical Blender details, creating them if absent.
    pub fn update_blender_meta(&self, f: impl FnOnce(&mut BlenderRuntimeMeta)) {
        let mut guard = self.blender_meta.write().unwrap_or_else(|e| e.into_inner());
        f(guard.get_or_insert_with(BlenderRuntimeMeta::default));
    }

    pub fn blender_worker_token(&self) -> Option<WorkerToken> {
        self.blender_worker_token
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_blender_worker_token(&self, token: Option<WorkerToken>) {
        *self
            .blender_worker_token
            .write()
            .unwrap_or_else(|e| e.into_inner()) = token;
    }

    pub fn blender_last_rescue(&self) -> Option<RescueInfo> {
        self.blender_last_rescue
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Stores the details from a fresh Blender `/health`, keeping the last rescue and the last
    /// known dirty flag. Returns whether anything visible changed.
    pub fn apply_blender_health(&self, fresh: BlenderRuntimeMeta) -> bool {
        let mut guard = self.blender_meta.write().unwrap_or_else(|e| e.into_inner());
        let prev = guard.clone();
        let mut next = fresh;
        if let Some(p) = prev.as_ref() {
            next.last_rescue = p.last_rescue.clone();
            next.last_known_dirty = p.last_known_dirty;
        }
        if next.dirty_scene.is_some() {
            next.last_known_dirty = next.dirty_scene;
        }
        let changed = prev.as_ref() != Some(&next);
        *guard = Some(next);
        changed
    }

    /// The Blender worker stopped answering (service went to Error): see
    /// [`BlenderRuntimeMeta::mark_unreachable`]. The details are kept, never deleted.
    pub fn mark_blender_unreachable(&self) {
        let mut guard = self.blender_meta.write().unwrap_or_else(|e| e.into_inner());
        if let Some(meta) = guard.as_mut() {
            meta.mark_unreachable();
        }
    }

    /// Records a rescue outcome in both the dedicated slot and the UI meta.
    pub fn set_blender_last_rescue(&self, rescue: Option<RescueInfo>) {
        *self
            .blender_last_rescue
            .write()
            .unwrap_or_else(|e| e.into_inner()) = rescue.clone();
        if rescue.is_some() {
            self.update_blender_meta(|m| m.last_rescue = rescue);
        }
    }

    /// [`Self::dashboard_snapshot`] for the desktop UI: services carry `error_code`.
    pub async fn ui_dashboard_snapshot(&self) -> DashboardState {
        let mut snap = self.dashboard_snapshot().await;
        snap.services = snap
            .services
            .into_iter()
            .map(|(id, rt)| (id, self.ui_service_copy(rt)))
            .collect();
        snap
    }

    pub async fn dashboard_snapshot(&self) -> DashboardState {
        let config = self.config.read().await.clone();
        let services = self.services.read().await.clone();
        let usage = self.usage.read().await.clone();
        let drive = self.get_drive_state().await;
        let catalog = load_merged_catalog(&config.custom_models);
        let api_base_url = format!("http://127.0.0.1:{}/v1", config.api_port);
        let openai_base_url = format!("http://127.0.0.1:{}/openai/v1", config.api_port);
        let anthropic_base_url = format!("http://127.0.0.1:{}/anthropic", config.api_port);
        let accounts = self.list_account_summaries().await;
        let active_account_id = self.active_account_id().await;
        DashboardState {
            config,
            services,
            usage,
            catalog,
            api_base_url,
            openai_base_url,
            anthropic_base_url,
            drive_status: drive.drive_status,
            drive_auth_url: drive.drive_auth_url,
            drive_error: drive.drive_error,
            drive_cache_path: drive.drive_cache_path,
            drive_account_email: drive.drive_account_email,
            drive_used_gb: drive.drive_used_gb,
            drive_total_gb: drive.drive_total_gb,
            drive_cache_used_gb: drive.drive_cache_used_gb,
            drive_persistent_configured: drive.drive_persistent_configured,
            drive_client_reauth_needed: drive.drive_client_reauth_needed,
            drive_auth_auto_detect: drive.drive_auth_auto_detect,
            accounts,
            active_account_id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_blender_meta() -> BlenderRuntimeMeta {
        BlenderRuntimeMeta {
            blender_version: Some("5.2.5".to_string()),
            cycles_device: Some("OPTIX".to_string()),
            drive_mounted: Some(true),
            dirty_scene: Some(true),
            busy: true,
            daemon_state: Some("ready".to_string()),
            instance_id: Some("inst-1".to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn worker_token_debug_never_prints_the_secret() {
        let token = WorkerToken::generate().unwrap();
        let raw = token.expose().to_string();
        assert!(raw.starts_with("bwt-"));
        assert_eq!(raw.len(), 4 + 64);
        assert!(raw[4..].chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(WorkerToken::generate().unwrap(), token);
        let dbg = format!("{token:?} {:?}", Some(token.clone()));
        assert!(!dbg.contains(&raw[4..]), "{dbg}");
        assert!(dbg.contains("<redacted>"));
    }

    #[test]
    fn blender_meta_unreachable_keeps_dirty_and_clears_busy() {
        let mut meta = sample_blender_meta();
        meta.mark_unreachable();
        assert!(!meta.busy);
        assert_eq!(meta.last_known_dirty, Some(true));
        assert_eq!(meta.dirty_scene, Some(true), "details are kept, not deleted");
        assert!(meta.assume_dirty());
        assert!(BlenderRuntimeMeta::default().assume_dirty(), "unknown counts as dirty");
        let clean = BlenderRuntimeMeta {
            dirty_scene: Some(false),
            ..Default::default()
        };
        assert!(!clean.assume_dirty());
    }

    #[test]
    fn structured_log_redacts_blender_key_and_worker_token_by_exact_match() {
        let state = AppState::new_with_blender_key(
            AppConfig::default(),
            "custom-blender-key-0123456789".to_string(),
        );
        let token = WorkerToken::generate().unwrap();
        state.set_blender_worker_token(Some(token.clone()));
        let out = state.redact_for_structured_log(&format!(
            "auth custom-blender-key-0123456789 upstream {}",
            token.expose()
        ));
        assert!(!out.contains("custom-blender-key-0123456789"), "{out}");
        assert!(!out.contains(&token.expose()[4..]), "{out}");
        assert!(out.contains("<REDACTED_BLENDER_API_KEY>") && out.contains("<REDACTED_WORKER_TOKEN>"));
    }

    #[test]
    fn structured_logs_never_carry_the_drive_client_secret() {
        let state = AppState::new(AppConfig {
            drive_client_secret: Some("fixture-drive-client-secret-0003".to_string()),
            ..Default::default()
        });
        let out = state.redact_for_structured_log("drive oauth said: fixture-drive-client-secret-0003");
        assert_eq!(out, "drive oauth said: <REDACTED_CLIENT_SECRET>");
    }

    #[tokio::test]
    async fn blender_state_defaults_and_constructors() {
        let state = AppState::new(AppConfig::default());
        assert!(state.blender_api_key.is_empty(), "default is fail-closed");
        assert!(state.blender_worker_token().is_none());
        assert!(state.blender_meta_snapshot().is_none());
        assert!(state.blender_last_rescue().is_none());
        assert_eq!(state.pre_stop_calls.load(Ordering::Relaxed), 0);
        assert!(state.services.read().await.contains_key(&ServiceId::Blender));
        assert!(state.start_locks.contains_key(&ServiceId::Blender));

        let keyed = AppState::new_with_blender_key(AppConfig::default(), "sk-colab-b".to_string());
        assert_eq!(keyed.blender_api_key, "sk-colab-b");

        let rescue = RescueInfo {
            at: Utc::now(),
            reason: "user".to_string(),
            path: Some(PathBuf::from("rescue.blend")),
            deps_path: None,
            size_bytes: Some(10),
            sha256: None,
            error: None,
        };
        keyed.set_blender_last_rescue(Some(rescue.clone()));
        assert_eq!(keyed.blender_last_rescue(), Some(rescue.clone()));
        assert_eq!(keyed.blender_meta_snapshot().unwrap().last_rescue, Some(rescue));
        keyed.mark_blender_unreachable();
        assert!(keyed.blender_meta_snapshot().is_some(), "meta is never deleted on Error");
    }

    /// `blender_meta` reaches the desktop UI only; every other serialization of the service
    /// map (dashboard `/health`, `/v1/services/status`, MCP, diagnostics) keeps its old shape.
    #[tokio::test]
    async fn blender_meta_only_in_ui_payloads() {
        let state = AppState::new(AppConfig::default());
        state.set_blender_meta(Some(sample_blender_meta()));
        {
            let mut services = state.services.write().await;
            let rt = services.get_mut(&ServiceId::Blender).unwrap();
            rt.status = ServiceStatus::Error;
            rt.error_message = Some(format!(
                "{}: requested A100",
                crate::errors::BLENDER_GPU_MISMATCH_PREFIX
            ));
        }

        let ui = serde_json::to_value(state.ui_dashboard_snapshot().await).unwrap();
        assert_eq!(ui["services"]["blender"]["blender_meta"]["cycles_device"], "OPTIX");
        assert_eq!(ui["services"]["blender"]["error_code"], "BLENDER_GPU_MISMATCH");
        assert!(ui["services"]["qwen_vl"].get("blender_meta").is_none());

        let plain = serde_json::to_string(&state.dashboard_snapshot().await).unwrap();
        assert!(!plain.contains("blender_meta"), "{plain}");
        let canonical = serde_json::to_string(&*state.services.read().await).unwrap();
        assert!(!canonical.contains("blender_meta"));

        let gw = crate::api::build_router(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, gw).await;
        });
        let client = reqwest::Client::new();
        for path in ["/health", "/v1/services/status", "/openai/v1/services/status"] {
            let body = client
                .get(format!("http://{addr}{path}"))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert!(body.contains("\"blender\""), "{path}: {body}");
            assert!(!body.contains("blender_meta"), "{path}: {body}");
        }
        server.abort();

        let export = crate::diagnostics::build_diagnostic_export(
            &state,
            crate::diagnostics::DiagnosticFormat::Json,
            None,
        )
        .await;
        assert!(!export.content.contains("blender_meta"));
        assert!(!export.content.contains("OPTIX"));
    }

    fn mcp_record(id: &str, status: McpCallStatus) -> McpCallRecord {
        McpCallRecord {
            id: id.to_string(),
            timestamp: "t".to_string(),
            client_name: "c".to_string(),
            tool_name: "colab_chat".to_string(),
            target_service: None,
            model_id: None,
            gpu: None,
            status,
            arguments_preview: String::new(),
            result_preview: None,
            error: None,
            duration_ms: None,
            replay_recipe: None,
        }
    }

    #[tokio::test]
    async fn late_reject_does_not_overwrite_a_running_or_completed_mcp_call() {
        let state = AppState::new(AppConfig::default());
        state
            .upsert_mcp_record(mcp_record("run", McpCallStatus::Running))
            .await;
        state
            .upsert_mcp_record(mcp_record("done", McpCallStatus::Completed))
            .await;
        state
            .upsert_mcp_record(mcp_record("pend", McpCallStatus::PendingApproval))
            .await;

        let run = state.resolve_mcp_approval("run", false, None).await.unwrap();
        assert_eq!(run.status, McpCallStatus::Running);
        assert_eq!(run.error, None);
        let done = state
            .resolve_mcp_approval("done", false, Some("late".into()))
            .await
            .unwrap();
        assert_eq!(done.status, McpCallStatus::Completed);
        assert_eq!(done.error, None);

        let pend = state
            .resolve_mcp_approval("pend", false, Some("no".into()))
            .await
            .unwrap();
        assert_eq!(pend.status, McpCallStatus::Rejected);
        assert_eq!(pend.error.as_deref(), Some("no"));
    }

    #[tokio::test]
    async fn log_ring_buffer_evicts_oldest() {
        let state = AppState::new(AppConfig::default());
        for i in 0..(MAX_LOG_ENTRIES + 25) {
            state
                .push_log(Some(ServiceId::Flux), LogLevel::Info, format!("msg {i}"))
                .await;
        }
        let logs = state.get_logs(None, None).await;
        assert_eq!(logs.len(), MAX_LOG_ENTRIES);
        assert_eq!(logs.first().unwrap().message, "msg 25");
    }

    #[tokio::test]
    async fn get_logs_returns_newest_matching_entries_oldest_first() {
        let state = AppState::new(AppConfig::default());
        for i in 0..10 {
            let svc = if i % 2 == 0 { Some(ServiceId::Flux) } else { None };
            state.push_log(svc, LogLevel::Info, format!("msg {i}")).await;
        }
        let msgs = |v: Vec<LogEntry>| v.into_iter().map(|e| e.message).collect::<Vec<_>>();

        assert_eq!(
            msgs(state.get_logs(Some(ServiceId::Flux), Some(3)).await),
            ["msg 4", "msg 6", "msg 8"]
        );
        assert_eq!(msgs(state.get_logs(None, Some(2)).await), ["msg 8", "msg 9"]);
        assert_eq!(state.get_logs(None, Some(0)).await.len(), 0);
        assert_eq!(state.get_logs(None, Some(50)).await.len(), 10);
        assert_eq!(
            msgs(state.get_logs(Some(ServiceId::Flux), None).await),
            ["msg 0", "msg 2", "msg 4", "msg 6", "msg 8"]
        );
        assert!(state.get_logs(Some(ServiceId::QwenVl), Some(5)).await.is_empty());
    }

    #[tokio::test]
    async fn usage_tracks_cu_delta_on_balance_drop() {
        let state = AppState::new(AppConfig::default());
        state
            .record_usage_sample(Some(100.0), Some(1.5), 1, "raw1".to_string())
            .await;
        let snap = state
            .record_usage_sample(Some(97.25), Some(1.5), 1, "raw2".to_string())
            .await;
        assert!((snap.session_cu_spent - 2.75).abs() < 1e-6);
        assert!((snap.daily_cu_spent - 2.75).abs() < 1e-6);
    }

    #[tokio::test]
    async fn http_client_enforces_read_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_sock, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(2))
            .read_timeout(std::time::Duration::from_millis(200))
            .build()
            .unwrap();

        let started = std::time::Instant::now();
        let res = client.get(format!("http://{addr}/health")).send().await;
        assert!(res.is_err(), "hung socket should time out");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        server.abort();
    }

    #[tokio::test]
    async fn usage_snapshot_includes_last_refreshed_at_and_account_id_backcompat() {
        let state = AppState::new(AppConfig::default());
        let snap = state
            .record_usage_sample(Some(42.0), Some(1.5), 1, "raw".to_string())
            .await;
        assert!(snap.last_updated_at.is_some());
        let refreshed = snap
            .last_refreshed_at
            .as_deref()
            .expect("last_refreshed_at should be populated");
        assert!(DateTime::parse_from_rfc3339(refreshed).is_ok());
        assert_eq!(snap.account_id, None);

        let legacy_json = r#"{
            "balance_cu": 12.5,
            "usage_rate_per_hour": 1.2,
            "active_assignments": 1,
            "session_cu_spent": 0.5,
            "daily_cu_spent": 1.5,
            "daily_date": "2026-11-28",
            "last_updated_at": null,
            "guardrail_triggered": false,
            "guardrail_reason": null,
            "raw_output": null
        }"#;
        let parsed: UsageSnapshot =
            serde_json::from_str(legacy_json).expect("legacy UsageSnapshot should deserialize");
        assert_eq!(parsed.last_refreshed_at, None);
        assert_eq!(parsed.account_id, None);
        assert_eq!(parsed.balance_cu, Some(12.5));
    }

    #[tokio::test]
    async fn drive_status_serializes_snake_case_and_snapshot_includes_drive_fields() {
        assert_eq!(
            serde_json::to_string(&DriveStatus::Disabled).unwrap(),
            r#""disabled""#
        );
        assert_eq!(
            serde_json::to_string(&DriveStatus::Configured).unwrap(),
            r#""configured""#
        );
        assert_eq!(
            serde_json::to_string(&DriveStatus::Mounting).unwrap(),
            r#""mounting""#
        );
        assert_eq!(
            serde_json::to_string(&DriveStatus::AuthRequired).unwrap(),
            r#""auth_required""#
        );
        assert_eq!(
            serde_json::to_string(&DriveStatus::Mounted).unwrap(),
            r#""mounted""#
        );
        assert_eq!(
            serde_json::to_string(&DriveStatus::Error).unwrap(),
            r#""error""#
        );

        let cfg = AppConfig {
            drive_cache_path: "/content/drive/MyDrive/custom-cache".to_string(),
            ..Default::default()
        };
        let state = AppState::new(cfg);
        state
            .set_drive_state(
                DriveStatus::AuthRequired,
                Some("https://accounts.google.com/o/oauth2/auth?x=1".to_string()),
                None,
                None,
            )
            .await;

        let dash = state.dashboard_snapshot().await;
        assert_eq!(dash.drive_status, DriveStatus::AuthRequired);
        assert_eq!(
            dash.drive_auth_url.as_deref(),
            Some("https://accounts.google.com/o/oauth2/auth?x=1")
        );
        assert_eq!(dash.drive_error, None);
        assert_eq!(dash.drive_cache_path, "/content/drive/MyDrive/custom-cache");
    }

    fn store_with_persisted_usage(
        daily_date: &str,
        balance: f64,
        daily_spent: f64,
    ) -> AccountsStore {
        let mut store = AccountsStore::empty();
        store.active_account_id = Some("acc_p".to_string());
        store.accounts.push(AccountRecord {
            id: "acc_p".to_string(),
            email: "p@example.com".to_string(),
            label: "P".to_string(),
            added_at: "2026-11-28T00:00:00Z".to_string(),
            last_usage: Some(UsageSnapshot {
                account_id: Some("acc_p".to_string()),
                balance_cu: Some(balance),
                daily_cu_spent: daily_spent,
                daily_date: daily_date.to_string(),
                ..Default::default()
            }),
            ..Default::default()
        });
        store
    }

    /// CU burned on previous days (while the app was closed) must not be booked
    /// as today's / this session's spend on the first poll after a restart,
    /// otherwise the daily/session guardrail trips and kills all VMs.
    #[tokio::test]
    async fn restart_on_new_day_does_not_book_previous_days_spend_as_today() {
        let state = AppState::new_with_accounts(
            AppConfig::default(),
            store_with_persisted_usage("2020-01-01", 500.0, 3.0),
        );
        let snap = state
            .record_usage_sample_for_account(Some("acc_p"), Some(380.0), Some(0.0), 0, "r".into())
            .await;
        assert_eq!(
            snap.daily_cu_spent, 0.0,
            "120 CU spent on earlier days counted as today"
        );
        assert_eq!(snap.session_cu_spent, 0.0);
        assert_eq!(snap.balance_cu, Some(380.0));

        // The first post-restart sample becomes the baseline for later deltas.
        let snap2 = state
            .record_usage_sample_for_account(Some("acc_p"), Some(378.5), Some(1.5), 1, "r2".into())
            .await;
        assert!((snap2.daily_cu_spent - 1.5).abs() < 1e-9);
        assert!((snap2.session_cu_spent - 1.5).abs() < 1e-9);
    }

    /// Same-day restart keeps the persisted daily total and baseline so the
    /// daily guardrail still sees CU burned earlier today.
    #[tokio::test]
    async fn restart_on_same_day_keeps_daily_total_and_baseline() {
        let today = local_today();
        let state = AppState::new_with_accounts(
            AppConfig::default(),
            store_with_persisted_usage(&today, 500.0, 3.0),
        );
        let snap = state
            .record_usage_sample_for_account(Some("acc_p"), Some(498.0), Some(0.0), 0, "r".into())
            .await;
        assert!((snap.daily_cu_spent - 5.0).abs() < 1e-9);
    }

    const UTC3: DayClock = DayClock::FixedOffsetSecs(3 * 3600);

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn day_clock_rolls_at_local_midnight_not_utc() {
        // 20:59 UTC = 23:59 local (Dec 10); 21:00 UTC = 00:00 local (Dec 11).
        assert_eq!(UTC3.date_of(at("2026-12-10T20:59:59Z")), "2026-12-10");
        assert_eq!(UTC3.date_of(at("2026-12-10T21:00:00Z")), "2026-12-11");
        // UTC midnight (03:00 local) is not a boundary.
        assert_eq!(UTC3.date_of(at("2026-12-11T00:00:00Z")), "2026-12-11");
        assert_eq!(
            DayClock::FixedOffsetSecs(0).date_of(at("2026-12-10T21:00:00Z")),
            "2026-12-10"
        );
        assert_eq!(
            DayClock::FixedOffsetSecs(-5 * 3600).date_of(at("2026-12-11T04:59:00Z")),
            "2026-12-10"
        );
    }

    #[tokio::test]
    async fn daily_spend_resets_at_local_midnight_and_not_at_utc_midnight() {
        let state = AppState::new_with_accounts_clock(
            AppConfig::default(),
            store_with_persisted_usage("2020-01-01", 100.0, 0.0),
            UTC3,
        );
        let rec = |bal: f64, t: &str| {
            let state = state.clone();
            let t = at(t);
            async move {
                state
                    .record_usage_sample_at(Some("acc_p"), Some(bal), Some(0.0), 0, "r".into(), t)
                    .await
            }
        };
        // Baseline (load reset the stale day), then spend 4 CU on local Dec 10.
        rec(100.0, "2026-12-10T10:00:00Z").await;
        let a = rec(96.0, "2026-12-10T20:59:00Z").await;
        assert_eq!(a.daily_date, "2026-12-10");
        assert!((a.daily_cu_spent - 4.0).abs() < 1e-9);
        // Crossing UTC midnight (03:00 local Dec 11) is after local midnight, so we
        // are on Dec 11 already; the window must have reset at 21:00 UTC.
        let b = rec(95.0, "2026-12-10T21:01:00Z").await;
        assert_eq!(b.daily_date, "2026-12-11");
        assert!((b.daily_cu_spent - 1.0).abs() < 1e-9);
        // Crossing UTC midnight does NOT reset again.
        let c = rec(94.0, "2026-12-11T00:30:00Z").await;
        assert_eq!(c.daily_date, "2026-12-11");
        assert!((c.daily_cu_spent - 2.0).abs() < 1e-9);
    }

    /// A snapshot persisted by the old UTC-dated build: label "2026-12-10"
    /// (UTC) but written at 22:00 UTC = 01:00 local Dec 11. Loaded at 02:00 local
    /// Dec 11 it is the same local day, so the daily total and baseline are kept
    /// and the label migrates to the local date.
    #[tokio::test]
    async fn legacy_utc_dated_snapshot_migrates_by_instant_on_load() {
        use chrono::Timelike;
        let now = Utc::now();
        // Pick an offset that puts "now" at local noon so +-10 min / -2 days are deterministic.
        let secs_utc = now.num_seconds_from_midnight() as i32;
        let mut off = 12 * 3600 - secs_utc;
        if off > 14 * 3600 {
            off -= 24 * 3600;
        } else if off < -12 * 3600 {
            off += 24 * 3600;
        }
        let clock = DayClock::FixedOffsetSecs(off);
        let today = clock.date_of(now);

        // Written 10 minutes ago with a stale legacy label: same local day, so the
        // daily total is kept and the label migrates.
        let mut store = store_with_persisted_usage("1999-12-31", 500.0, 3.0);
        store.accounts[0]
            .last_usage
            .as_mut()
            .unwrap()
            .last_updated_at = Some(now - chrono::Duration::minutes(10));
        let state = AppState::new_with_accounts_clock(AppConfig::default(), store, clock);
        let snap = state
            .usage_by_account
            .read()
            .await
            .get("acc_p")
            .cloned()
            .unwrap();
        assert_eq!(snap.daily_date, today);
        assert!((snap.daily_cu_spent - 3.0).abs() < 1e-9);

        // Written two days ago (label claims today): reset on load.
        let mut old = store_with_persisted_usage(&today, 500.0, 9.0);
        old.accounts[0].last_usage.as_mut().unwrap().last_updated_at =
            Some(now - chrono::Duration::days(2));
        let state = AppState::new_with_accounts_clock(AppConfig::default(), old, clock);
        let snap = state
            .usage_by_account
            .read()
            .await
            .get("acc_p")
            .cloned()
            .unwrap();
        assert_eq!(snap.daily_date, today);
        assert_eq!(snap.daily_cu_spent, 0.0);
    }

    #[tokio::test]
    async fn per_account_cu_delta_topup_and_guardrail_isolation() {
        let state = AppState::new(AppConfig::default());
        state
            .upsert_account_record(
                AccountRecord {
                    id: "acc_a".to_string(),
                    email: "a@example.com".to_string(),
                    label: "A".to_string(),
                    added_at: "2026-11-28T00:00:00Z".to_string(),
                    last_usage: None,
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap();
        state
            .upsert_account_record(
                AccountRecord {
                    id: "acc_b".to_string(),
                    email: "b@example.com".to_string(),
                    label: "B".to_string(),
                    added_at: "2026-11-28T00:00:00Z".to_string(),
                    last_usage: None,
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap();

        state
            .record_usage_sample_for_account(Some("acc_a"), Some(2500.0), Some(1.5), 1, "a1".into())
            .await;
        state
            .record_usage_sample_for_account(Some("acc_b"), Some(100.0), Some(0.0), 0, "b1".into())
            .await;

        // Poll B dropping 100.0 -> 98.5: delta must be 1.5, never 2401.5; active state.usage stays acc_a
        let b2 = state
            .record_usage_sample_for_account(Some("acc_b"), Some(98.5), Some(1.0), 1, "b2".into())
            .await;
        assert!((b2.session_cu_spent - 1.5).abs() < 1e-6);
        assert!((b2.daily_cu_spent - 1.5).abs() < 1e-6);
        assert_eq!(state.usage.read().await.balance_cu, Some(2500.0));

        // Top-up on B (98.5 -> 200.0) must not decrement spent
        let b3 = state
            .record_usage_sample_for_account(Some("acc_b"), Some(200.0), Some(0.0), 0, "b3".into())
            .await;
        assert!((b3.session_cu_spent - 1.5).abs() < 1e-6);

        // Guardrail on A must not affect B
        state
            .update_account_guardrail(Some("acc_a"), true, Some("Daily limit".into()))
            .await;
        assert!(state.usage.read().await.guardrail_triggered);
        assert!(
            !state
                .usage_by_account
                .read()
                .await
                .get("acc_b")
                .unwrap()
                .guardrail_triggered
        );
    }

    #[tokio::test]
    async fn dashboard_snapshot_serializes_accounts_and_active_account_id() {
        let state = AppState::new(AppConfig::default());
        let empty = state.dashboard_snapshot().await;
        assert!(empty.accounts.is_empty());
        assert_eq!(empty.active_account_id, None);

        state
            .upsert_account_record(
                AccountRecord {
                    id: "acc_1".to_string(),
                    email: "user@example.com".to_string(),
                    label: "Primary".to_string(),
                    added_at: "2026-11-28T00:00:00Z".to_string(),
                    last_usage: None,
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap();

        let snap = state.dashboard_snapshot().await;
        assert_eq!(snap.active_account_id.as_deref(), Some("acc_1"));
        assert_eq!(snap.accounts.len(), 1);
        assert!(snap.accounts[0].is_active);
        let json_val = serde_json::to_value(&snap).unwrap();
        assert_eq!(json_val["active_account_id"], "acc_1");
        assert_eq!(json_val["accounts"][0]["email"], "user@example.com");
    }

    #[tokio::test]
    async fn last_account_removal_resets_legacy_last_known_balance() {
        let state = AppState::new(AppConfig::default());

        // Legacy mode records balance 100.0
        let leg1 = state
            .record_usage_sample(Some(100.0), Some(1.0), 1, "leg1".into())
            .await;
        assert!((leg1.session_cu_spent - 0.0).abs() < 1e-6);

        // Add an account (becomes active), then remove it (returns to legacy None mode)
        state
            .upsert_account_record(
                AccountRecord {
                    id: "acc_only".to_string(),
                    email: "only@example.com".to_string(),
                    label: "Only".to_string(),
                    added_at: "2026-11-28T00:00:00Z".to_string(),
                    last_usage: None,
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap();
        let (new_active, _) = state.remove_account_state("acc_only").await.unwrap();
        assert_eq!(new_active, None);
        assert_eq!(state.active_account_id().await, None);

        // Next legacy poll at 80.0 must NOT compute a false 20.0 delta against pre-account 100.0
        let leg2 = state
            .record_usage_sample(Some(80.0), Some(0.0), 0, "leg2".into())
            .await;
        assert!(
            (leg2.session_cu_spent - 0.0).abs() < 1e-6,
            "expected 0.0 session_cu_spent after returning to legacy mode, got {}",
            leg2.session_cu_spent
        );
        assert!(
            (leg2.daily_cu_spent - 0.0).abs() < 1e-6,
            "expected 0.0 daily_cu_spent after returning to legacy mode, got {}",
            leg2.daily_cu_spent
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn kill_all_child_groups_sync_terminates_tracked_process_groups() {
        use crate::process::configure_process_group;
        use tokio::process::Command;

        let state = AppState::new(AppConfig::default());

        let mut tunnel_cmd = Command::new("sh");
        tunnel_cmd.args(["-c", "sleep 30 & wait"]);
        configure_process_group(&mut tunnel_cmd);
        let tunnel_child = tunnel_cmd.spawn().unwrap();
        let tunnel_pid = tunnel_child.id().expect("tunnel child should have pid");
        {
            let mut tunnels = state.tunnels.lock().await;
            tunnels.insert(
                ServiceId::QwenVl,
                ManagedChild::new_tracked(tunnel_child, Arc::clone(&state.child_pgids)),
            );
        }

        let mut detached_cmd = std::process::Command::new("sh");
        detached_cmd.args(["-c", "sleep 30 & wait"]);
        {
            use std::os::unix::process::CommandExt;
            detached_cmd.process_group(0);
        }
        let mut detached_child = detached_cmd.spawn().unwrap();
        let detached_pid = detached_child.id();
        crate::process::register_pgid_in_registry(&state.child_pgids, detached_pid);

        assert!(is_process_group_alive_unix(tunnel_pid));
        assert!(is_process_group_alive_unix(detached_pid));

        state.kill_all_child_groups_sync();
        let _ = detached_child.wait();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert!(
            !is_process_group_alive_unix(tunnel_pid),
            "tunnel process group should be terminated by kill_all_child_groups_sync"
        );
        assert!(
            !is_process_group_alive_unix(detached_pid),
            "detached process group should be terminated by kill_all_child_groups_sync"
        );
        assert!(state.child_pgids.lock().unwrap().is_empty());
        assert!(state.tunnels.lock().await.is_empty());
    }

    #[tokio::test]
    async fn record_usage_sample_sanitizes_non_finite_and_negative_values() {
        let state = AppState::new(AppConfig::default());
        let valid = state
            .record_usage_sample_for_account(None, Some(50.0), Some(1.5), 1, "ok".into())
            .await;
        assert_eq!(valid.balance_cu, Some(50.0));

        // Poison NaN / Infinity / negative samples must never corrupt spent counters or fields
        let poisoned = state
            .record_usage_sample_for_account(
                None,
                Some(f64::NAN),
                Some(f64::INFINITY),
                0,
                "nan".into(),
            )
            .await;
        assert_eq!(poisoned.balance_cu, None);
        assert_eq!(poisoned.usage_rate_per_hour, None);
        assert!(poisoned.session_cu_spent.is_finite());
        assert!(poisoned.daily_cu_spent.is_finite());

        let neg = state
            .record_usage_sample_for_account(None, Some(-10.0), Some(-2.0), 0, "neg".into())
            .await;
        assert_eq!(neg.balance_cu, None);
        assert_eq!(neg.usage_rate_per_hour, None);
        assert!((neg.session_cu_spent - 0.0).abs() < 1e-6);
    }

    #[tokio::test]
    async fn structured_log_redaction_and_critical_alert_rate_limit() {
        let cfg = AppConfig {
            api_key: Some("sk-colab-supersecretapikey12345".into()),
            hf_token: Some(concat!("hf_", "secretHuggingFaceToken999").into()),
            ..Default::default()
        };
        let state = AppState::new(cfg);

        let sanitized = state.redact_for_structured_log(
            concat!(
                "User bob@example.com failed with Authorization: Bearer sk-colab-supersecretapikey12345 and hf_",
                "secretHuggingFaceToken999"
            ),
        );
        assert!(!sanitized.contains("sk-colab-supersecretapikey12345"));
        assert!(!sanitized.contains(concat!("hf_", "secretHuggingFaceToken999")));
        assert!(!sanitized.contains("bob@example.com"));

        // Capture actual structured JSON tracing output from push_log with dispatch override
        #[derive(Clone, Default)]
        struct SharedBuf(Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for SharedBuf {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedBuf {
            type Writer = SharedBuf;
            fn make_writer(&'a self) -> Self::Writer {
                self.clone()
            }
        }
        let log_buf = SharedBuf::default();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_writer(log_buf.clone())
            .with_current_span(false)
            .finish();
        let dispatch = tracing::Dispatch::new(subscriber);
        tracing::dispatcher::with_default(&dispatch, || {
            state.emit_structured_log(
                Some(ServiceId::QwenVl),
                LogLevel::Warn,
                1,
                "User bob@example.com auth Bearer sk-colab-supersecretapikey12345 failed",
            );
        });
        let emitted = String::from_utf8(log_buf.0.lock().unwrap().clone()).unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(emitted.trim()).expect("tracing JSON output must parse cleanly");
        assert_eq!(parsed["level"], "WARN");
        assert_eq!(parsed["fields"]["service"], "qwen_vl");
        assert!(!emitted.contains("sk-colab-supersecretapikey12345"));
        assert!(!emitted.contains("bob@example.com"));
        eprintln!("STRUCTURED_JSON_LOG_EVIDENCE={}", emitted.trim());

        assert!(state.should_emit_critical_alert(
            "provision_fail:qwen_vl",
            std::time::Duration::from_secs(60)
        ));
        assert!(!state.should_emit_critical_alert(
            "provision_fail:qwen_vl",
            std::time::Duration::from_secs(60)
        ));
        assert!(state
            .should_emit_critical_alert("provision_fail:flux", std::time::Duration::from_secs(60)));
        let snap = state.metrics.snapshot();
        assert_eq!(snap.critical_alerts_emitted, 2);
        assert_eq!(snap.critical_alerts_suppressed, 1);
    }
}
