export const SERVICE_IDS = ['qwen_vl', 'flux', 'tts_tr', 'blender'] as const;
export type ServiceId = (typeof SERVICE_IDS)[number];

/** Services that serve the OpenAI-style inference surface (chat / image / speech). */
export const INFERENCE_SERVICE_IDS = ['qwen_vl', 'flux', 'tts_tr'] as const;
export type InferenceServiceId = (typeof INFERENCE_SERVICE_IDS)[number];

export function isInferenceService(id: ServiceId): id is InferenceServiceId {
  return (INFERENCE_SERVICE_IDS as readonly string[]).includes(id);
}

/** Set while the Blender pipeline is not yet verified on a live VM (plan D2). */
export const BLENDER_EXPERIMENTAL = false;

export type GpuType = 'T4' | 'L4' | 'A100' | 'H100' | 'G4';

export type ServiceStatus = 'sleeping' | 'starting' | 'running' | 'stopping' | 'error';

export type DriveStatus =
  | 'disabled'
  | 'configured'
  | 'mounting'
  | 'auth_required'
  | 'mounted'
  | 'error';

export type DriveAuthAutoDetect = 'checking' | 'manual_only';

export interface DriveConnectionState {
  drive_status: DriveStatus;
  drive_auth_url: string | null;
  drive_error: string | null;
  drive_cache_path: string;
  drive_account_email?: string | null;
  drive_used_gb?: number | null;
  drive_total_gb?: number | null;
  drive_cache_used_gb?: number | null;
  drive_persistent_configured?: boolean;
  /** The saved Drive login was made with another OAuth client than the configured one. */
  drive_client_reauth_needed?: boolean;
  /** Present while `drive_status === 'auth_required'`: whether dry-run auto-resume is checking or manual-only. */
  drive_auth_auto_detect?: DriveAuthAutoDetect | null;
}

export interface DriveCacheEntry {
  name: string;
  is_dir: boolean;
  size_bytes: number | null;
  mod_time: string | null;
}

export interface DriveCacheSummary {
  drive_cache_path: string;
  remote_subpath: string;
  desktop_auth_configured: boolean;
  exists: boolean;
  total_bytes: number;
  file_count: number;
  drive_used_gb: number | null;
  drive_total_gb: number | null;
  entries: DriveCacheEntry[];
}

export type DriveCacheRepoStatus = 'verified' | 'partial' | 'unverified' | 'mismatch';

export interface DriveCacheRepoFile {
  path: string;
  bytes: number;
  modified: string | null;
}

export interface DriveCacheRepoEntry {
  slug: string;
  repo_id: string;
  bytes: number;
  status: DriveCacheRepoStatus;
  files: DriveCacheRepoFile[];
  removable: boolean;
}

export interface DriveCacheInventory {
  summary: DriveCacheSummary;
  scope: string;
  repos: DriveCacheRepoEntry[];
}

export interface DriveBrowseResult {
  current_subpath: string;
  vm_path: string;
  desktop_auth_configured: boolean;
  exists: boolean;
  entries: DriveCacheEntry[];
}

export type ModelSource = 'hugging_face' | 'google_drive';

export type ModelFormat =
  | 'transformers_safetensors'
  | 'diffusers_safetensors'
  | 'vits_safetensors'
  | 'piper_onnx';

export type ModelRejectionCode =
  | 'unsupported_service'
  | 'invalid_hf_repo'
  | 'invalid_drive_path'
  | 'drive_not_connected'
  | 'not_found'
  | 'hf_auth_required'
  | 'arbitrary_code_blocked'
  | 'unsafe_weights_blocked'
  | 'unsupported_format'
  | 'network_error';

export interface ModelInspectionResult {
  source: ModelSource;
  service: ServiceId;
  valid: boolean;
  normalized_ref: string;
  drive_path: string | null;
  detected_format: ModelFormat | string | null;
  architecture?: string | null;
  suggested_name: string;
  recommended_gpu: GpuType | null;
  estimated_vram_gb: number;
  total_size_bytes: number | null;
  file_count: number;
  supports_vision: boolean;
  requires_hf_token: boolean;
  rejection_code: ModelRejectionCode | string | null;
  rejection_reason: string | null;
  sample_files: string[];
}

export type BootStage =
  | 'idle'
  | 'checking_access'
  | 'provisioning_vm'
  | 'mounting_drive'
  | 'uploading_worker'
  | 'installing_deps'
  | 'downloading_model'
  | 'loading_model'
  | 'opening_tunnel'
  | 'health_check'
  | 'ready'
  | 'error';

export interface ServiceBootProgress {
  stage: BootStage;
  stage_index: number;
  stage_total: number;
  percent: number | null;
  detail: string | null;
  last_log_line: string | null;
  updated_at: string | null;
}

export type LogLevel = 'info' | 'warn' | 'error' | 'debug';

export type LanguageCode = 'tr' | 'en';

export type DiagnosticFormat = 'log' | 'json' | 'markdown';

export type TourSectionId = 'dashboard' | 'chat' | 'flux' | 'tts' | 'mcp' | 'logs' | 'settings';

export interface ServiceConfig {
  selected_model_id: string;
  gpu: GpuType;
  high_mem: boolean;
  idle_timeout_minutes: number;
  local_port: number;
  retry_gpus?: GpuType[];
  /** Blender only: `null` = auto-mount reuses a verified Drive mount only; `true` = mount via colab drivemount (with consent if needed); `false` = skip Drive. */
  mount_drive?: boolean | null;
  /** GPU last picked for each model id; copied into `gpu` / `high_mem` when it is selected. */
  model_gpus?: Record<string, { gpu: GpuType; high_mem: boolean }>;
}

export interface ModelEntry {
  id: string;
  service: ServiceId;
  name: string;
  hf_repo: string;
  source?: ModelSource;
  drive_path?: string | null;
  model_format?: ModelFormat | string | null;
  recommended_gpu: GpuType;
  vram_gb: number;
  description_en: string;
  description_tr: string;
  supports_vision: boolean;
  supports_voice_clone: boolean;
  supports_image_reference?: boolean;
  max_reference_images?: number;
  default_voice: string | null;
  default_language?: string | null;
  supported_languages?: string[];
  default_lora?: string | null;
  requires_hf_token: boolean;
  /** Optional variant flag used for display and fallback selection. */
  uncensored?: boolean;
  custom_allowed: boolean;
  is_custom: boolean;
  is_default?: boolean;
}

export type ModelCatalogEntry = ModelEntry;

export interface AppConfig {
  api_port: number;
  api_key: string | null;
  auto_wake: boolean;
  close_to_tray: boolean;
  notifications_enabled?: boolean;
  notification_sound?: boolean;
  auto_check_updates?: boolean;
  provision_retry_rounds?: number;
  provision_retry_cooldown_secs?: number;
  fast_gpu_fallback?: boolean;
  hf_token: string | null;
  use_drive_cache: boolean;
  drive_cache_path: string;
  /** Optional custom Google OAuth desktop client for native Drive access; null = default Colab OAuth client with separate Drive consent. */
  drive_client_id?: string | null;
  drive_client_secret?: string | null;
  daily_cu_limit: number | null;
  session_cu_limit: number | null;
  idle_alert_minutes?: number;
  stall_alert_minutes?: number;
  runway_alert_hours?: number;
  job_log_dirs?: string[];
  language: LanguageCode;
  tutorial_completed: boolean;
  onboarding_dismissed?: boolean;
  tutorial_sha?: string | null;
  completed_tour_sections?: string[];
  mcp_enabled?: boolean;
  mcp_port?: number;
  mcp_require_approval?: boolean;
  service_api_keys?: ServiceApiKeysConfig;
  file_targets?: FileTargetsConfig;
  backend?: 'cli' | 'connector';
  connector_runtime_url?: string | null;
  connector_notebook_url?: string | null;
  connector_client_id?: string | null;
  connector_account_sub?: string | null;
  connector_jwks_url?: string | null;
  services: Record<ServiceId, ServiceConfig>;
  custom_models: ModelEntry[];
}

export interface VmResources {
  gpu_name?: string | null;
  gpu_model?: string | null;
  vram_used_mb?: number | null;
  vram_total_mb?: number | null;
  vram_used_gb?: number | null;
  vram_total_gb?: number | null;
  ram_used_mb?: number | null;
  ram_total_mb?: number | null;
  ram_used_gb?: number | null;
  ram_total_gb?: number | null;
  disk_used_gb?: number | null;
  disk_total_gb?: number | null;
  cpu_cores?: number | null;
}

export type BlenderCyclesDevice = 'OPTIX' | 'CUDA' | 'CPU';
export type BlenderDriveSyncState = 'synced' | 'pending' | 'unverified';

export interface BlenderRescueInfo {
  at: string;
  reason: string;
  path?: string | null;
  deps_path?: string | null;
  size_bytes?: number | null;
  sha256?: string | null;
  error?: string | null;
}

/** UI-only copy of the Blender worker's `/health` details (never present on the public API). */
export interface BlenderRuntimeMeta {
  blender_version?: string | null;
  cycles_device?: BlenderCyclesDevice | string | null;
  drive_mounted?: boolean | null;
  drive_sync_pending?: boolean | null;
  drive_sync_state?: BlenderDriveSyncState | string | null;
  dirty_scene?: boolean | null;
  busy?: boolean;
  daemon_state?: 'starting' | 'ready' | 'restarting' | 'degraded' | string | null;
  instance_id?: string | null;
  warmup_secs?: number | null;
  restored_from?: string | null;
  last_rescue?: BlenderRescueInfo | null;
  last_known_dirty?: boolean | null;
}

export type SkillTargetId = 'claude' | 'codex' | 'antigravity' | 'custom';

export type SkillTargetState =
  | 'not_installed'
  | 'up_to_date'
  | 'update_available'
  | 'locally_modified'
  | 'managed_externally'
  | 'tool_not_installed'
  | 'newer_installed'
  /** Custom target only: the folder is not an absolute, existing directory. */
  | 'invalid_path';

export interface SkillTargetStatus {
  id: SkillTargetId;
  path: string;
  state: SkillTargetState;
  installed_version?: string | null;
  bundled_version?: string | null;
  /** Codex only: an older copy under `~/.codex/skills` exists. */
  legacy_duplicate?: boolean;
  /** Another target resolves to the same folder; installing there once is enough. */
  duplicate_of?: SkillTargetId | null;
}

export interface SkillInstallResult {
  path: string;
  version: string;
  backup_path?: string | null;
}

export interface CliShimStatus {
  path: string;
  installed: boolean;
  on_path: boolean;
  command: string;
  target_exists?: boolean;
  /** App version stamped into the installed shortcut. */
  target_version?: string | null;
  /** Version of the running app. */
  app_version?: string;
  /** The shortcut should be rewritten (broken target, other executable, or an update). */
  needs_reinstall?: boolean;
  /** The shortcut works but was written by an older build of the app. */
  update_available?: boolean;
  /** A file the app did not create occupies `path`; it is never overwritten. */
  conflict?: boolean;
  /** A `colab-blender` launcher that is not the app's shortcut is on PATH (e.g. the deb's). */
  system_provided?: boolean;
}

export interface ServiceRuntimeState {
  service: ServiceId;
  status: ServiceStatus;
  session_name: string;
  active_model_id: string | null;
  fallback_from_model_id?: string | null;
  local_port: number;
  started_at: string | null;
  last_activity_at: string | null;
  error_message: string | null;
  /** Stable code for `error_message` (see `api/backendError.ts`); absent on older backends. */
  error_code?: string | null;
  /** Blender only; filled in UI copies of the state. */
  blender_meta?: BlenderRuntimeMeta | null;
  tunnel_connected: boolean;
  progress?: ServiceBootProgress;
  resources?: VmResources | null;
  system_resources?: VmResources | null;
  vm_resources?: VmResources | null;
}

export interface UsageSnapshot {
  balance_cu: number | null;
  usage_rate_per_hour: number | null;
  active_assignments: number;
  session_cu_spent: number;
  daily_cu_spent: number;
  daily_date: string;
  last_updated_at: string | null;
  guardrail_triggered: boolean;
  guardrail_reason: string | null;
  raw_output: string | null;
  last_refreshed_at?: string | null;
  account_id?: string | null;
}

export interface ColabAccountSummary {
  id: string;
  email: string;
  label: string;
  added_at: string;
  is_active: boolean;
  reauth_required?: boolean;
  usage: UsageSnapshot | null;
}

export interface OAuthPendingInfo {
  auth_url: string;
  state: string;
  redirect_uri: string;
}

export interface ColabSetupStatus {
  cli_found: boolean;
  cli_path: string | null;
  cli_version: string | null;
  authenticated: boolean;
  error: string | null;
  accounts_count?: number;
  use_drive_cache?: boolean;
  drive_status?: DriveStatus;
  drive_cache_path?: string;
  onboarding_dismissed?: boolean;
}

export interface LogEntry {
  id: number;
  timestamp: string;
  service: ServiceId | null;
  level: LogLevel;
  message: string;
}

export interface DiagnosticExport {
  filename: string;
  content: string;
  redacted_count: number;
}

export interface SavedDiagnosticFile {
  path: string;
  filename: string;
  redacted_count: number;
}

// ---------- Multi-Chat Persistence DTOs ----------
export interface ChatMessageRecord {
  id: string;
  role: 'user' | 'assistant' | 'system';
  content: string;
  reasoning?: string | null;
  images: string[];
  timestamp: string;
  error: string | null;
}

export interface ChatThread {
  id: string;
  title: string;
  model_id: string | null;
  system_prompt: string;
  temperature?: number | null;
  max_tokens?: number | null;
  created_at: string;
  updated_at: string;
  messages: ChatMessageRecord[];
}

// ---------- MCP Audit & Approval DTOs ----------
export type McpCallStatus =
  | 'pending_approval'
  | 'running'
  | 'completed'
  | 'rejected'
  | 'error';

export interface McpCallRecord {
  id: string;
  timestamp: string;
  client_name: string | null;
  tool_name: string;
  target_service: ServiceId | null;
  model_id: string | null;
  gpu: string | null;
  status: McpCallStatus;
  arguments_preview: string;
  result_preview: string | null;
  error: string | null;
  duration_ms: number | null;
  replay_recipe: unknown | null;
}

export interface McpConnectionInfo {
  enabled: boolean;
  require_approval: boolean;
  port?: number;
  http_url: string;
  stdio_command: string;
  stdio_args: string[];
  config_snippet_json: string;
  tools_count?: number;
}

export interface ImageHistoryEntry {
  id: string;
  prompt: string;
  negative_prompt?: string | null;
  model_id: string;
  size: string;
  steps: number;
  seed?: number | null;
  lora_repo?: string | null;
  created_at: string;
  data_url: string;
}

export interface SaveImageRequest {
  prompt: string;
  negative_prompt?: string | null;
  model_id: string;
  size: string;
  steps: number;
  seed?: number | null;
  lora_repo?: string | null;
  data_url: string;
}

export interface DashboardState {
  config: AppConfig;
  services: Record<ServiceId, ServiceRuntimeState>;
  usage: UsageSnapshot;
  catalog: ModelEntry[];
  api_base_url: string;
  openai_base_url?: string;
  anthropic_base_url?: string;
  drive_status: DriveStatus;
  drive_auth_url: string | null;
  drive_error: string | null;
  drive_cache_path: string;
  drive_account_email?: string | null;
  drive_used_gb?: number | null;
  drive_total_gb?: number | null;
  drive_cache_used_gb?: number | null;
  drive_persistent_configured?: boolean;
  drive_client_reauth_needed?: boolean;
  drive_auth_auto_detect?: DriveAuthAutoDetect | null;
  accounts: ColabAccountSummary[];
  active_account_id: string | null;
}

// ---------- Machines & CU history ----------
export type MachineOrigin = 'dashboard' | 'cli' | 'external';

export interface GpuLoad {
  name: string | null;
  util_pct: number | null;
  mem_used_mb: number | null;
  mem_total_mb: number | null;
  temp_c: number | null;
  power_w: number | null;
}

export interface MachineLoad {
  gpus: GpuLoad[];
  cpu_pct: number | null;
  cpu_cores: number | null;
  load_avg_1m: number | null;
  ram_used_gb: number | null;
  ram_total_gb: number | null;
  disk_used_gb: number | null;
  disk_total_gb: number | null;
  uptime_secs: number | null;
  sampled_at: string | null;
  error: string | null;
}

/** Account metadata for the Machines page filter (no usage balances). */
export interface MachineAccountInfo {
  id: string;
  email: string;
  label: string;
  is_active: boolean;
}

export interface MachineInfo {
  id: string;
  /** Owning Colab account; null in legacy single-account CLI mode. */
  account_id: string | null;
  name: string | null;
  endpoint: string | null;
  hardware: string | null;
  shape: string | null;
  variant: string | null;
  origin: MachineOrigin;
  service: ServiceId | null;
  first_seen_at: string;
  can_stop: boolean;
  load: MachineLoad | null;
}

export type MachineRequestStatus = 'searching' | 'ready' | 'failed' | 'cancelled';

/** A "request a machine" search: hunting for a GPU without a model or service. */
export interface MachineRequestInfo {
  status: MachineRequestStatus;
  gpu: GpuType;
  high_mem: boolean;
  retry_gpus: GpuType[];
  session_name: string;
  round: number;
  message: string | null;
  provisioned_gpu: GpuType | null;
  started_at: string;
  finished_at: string | null;
  /** When an unused machine is released again. */
  release_at: string | null;
}

export interface MachinesSnapshot {
  machines: MachineInfo[];
  fetched_at: string | null;
  error: string | null;
  usage: UsageSnapshot;
  /** Currently active Colab account id; null in legacy mode. */
  account_id: string | null;
  /** Configured accounts for the Machines page filter; empty in legacy mode. */
  accounts: MachineAccountInfo[];
  request?: MachineRequestInfo | null;
}

export type UsageHistoryRange = '24h' | '7d' | '30d';

export interface UsageSample {
  ts: string;
  balance_cu: number | null;
  rate_per_hour: number | null;
  active_assignments: number;
}

export interface SpendBucket {
  start: string;
  end: string;
  spent_cu: number;
  topup_cu: number;
  peak_rate_per_hour: number | null;
  max_assignments: number;
}

export interface UsageHistoryReport {
  account_key: string;
  range: UsageHistoryRange;
  from: string;
  to: string;
  samples: UsageSample[];
  buckets: SpendBucket[];
  total_spent_cu: number;
  total_topup_cu: number;
  current_balance_cu: number | null;
  current_rate_per_hour: number | null;
  peak_rate_per_hour: number | null;
  avg_spent_per_hour: number | null;
  hours_until_empty: number | null;
  tracking_since: string | null;
}

export interface UpdateCheckResult {
  current_version: string;
  latest_version: string | null;
  update_available: boolean;
  no_releases_yet: boolean;
  release_name: string | null;
  release_notes: string | null;
  release_url: string | null;
  published_at: string | null;
  asset_name: string | null;
  asset_url: string | null;
  asset_size_bytes: number | null;
  install_mode: string;
  checked_at: string;
}

export interface UpdateProgressEvent {
  stage: string;
  percent: number | null;
  downloaded_bytes: number;
  total_bytes: number | null;
  message: string;
}

export interface UpdateInstallResult {
  installed_version: string;
  install_mode: string;
  restarting: boolean;
  message: string;
  downloaded_path: string | null;
}

export interface AudioPlaybackCapabilities {
  webview_audio_supported: boolean;
  native_playback_available: boolean;
  native_player: string | null;
  missing_gstreamer_elements: string[];
}

// --- Jobs, session history, insights, backup (MON / CDX) ---

export type JobState = 'failed' | 'stalled' | 'running' | 'finished' | 'quiet';

export interface JobMetric {
  name: string;
  value: number;
}

export interface JobInfo {
  name: string;
  path: string;
  session: string | null;
  size: number;
  mtime: string | null;
  silent_s: number | null;
  stalled: boolean;
  state: JobState;
  progress: number | null;
  eta_s: number | null;
  speed: string | null;
  metrics: JobMetric[];
  last_error: string | null;
}

export interface MetricPoint {
  line: number;
  step: number | null;
  value: number;
}

export interface MetricSeries {
  name: string;
  count: number;
  points: MetricPoint[];
}

export interface HistoryEvent {
  timestamp: string | null;
  type: string | null;
  code?: string;
  output?: string;
  images?: number;
  error?: string;
  details?: Record<string, string>;
}

export interface ActivityEntry extends HistoryEvent {
  session: string;
}

export interface RunBucket {
  ok: number;
  failed: number;
}

export interface RunCounts {
  '24h': RunBucket;
  '7d': RunBucket;
}

export type Severity = 'critical' | 'warning';
export type AttentionKind = 'orphan' | 'runway' | 'idle' | 'stalled' | 'failed';

export interface AttentionItem {
  severity: Severity;
  kind: AttentionKind;
  subject: string;
  message: string;
  command: string | null;
  machine_id?: string | null;
  session?: string | null;
  path?: string | null;
}

export interface Thresholds {
  idle_minutes: number;
  stall_minutes: number;
  runway_hours: number;
}

export interface SpendSummary {
  today: number | null;
  '7d': number | null;
  '30d': number | null;
  measured_since: string | null;
}

export interface Runway {
  hours: number | null;
  empty_at: string | null;
}

export interface MachineInsight {
  uptime_s: number | null;
  idle_s: number | null;
  rate_per_hour: number | null;
  rate_estimated: boolean;
  cost_cu: number | null;
  idle_cost_cu: number | null;
}

export interface Insights {
  schema: number;
  generated_at: string;
  spend: SpendSummary;
  runway: Runway;
  machines: Record<string, MachineInsight>;
  idle_cost_cu: number;
  machine_hours_7d: Record<string, number>;
  runs: RunCounts;
  jobs: JobInfo[];
  attention: AttentionItem[];
  thresholds: Thresholds;
}

export interface BackupSummary {
  config_restored: boolean;
  usage_files: number;
  chats_restored: boolean;
  previous_config_backup: string | null;
  restored_at: string;
}

export type LedgerJobStatus =
  | 'queued'
  | 'running'
  | 'succeeded'
  | 'failed'
  | 'cancelled'
  | 'interrupted'
  | 'needs_attention';

export interface LedgerJobEvent {
  seq: number;
  ts: string;
  stage: string;
  message: string;
}

export interface LedgerJob {
  id: string;
  kind: string;
  status: LedgerJobStatus;
  service: string | null;
  request: unknown;
  effective_params: unknown;
  stage: string | null;
  progress: number | null;
  error: string | null;
  created_at: string;
  updated_at: string;
  retry_of: string | null;
  request_key: string | null;
  events: LedgerJobEvent[];
}

export interface ServiceApiKeysConfig {
  enabled: boolean;
}

export type SecretsBackend = 'keyring' | 'file';

export interface ApiKeyInfo {
  configured: boolean;
  masked: string | null;
  fingerprint: string | null;
  created_at: number | null;
  last_used_at: number | null;
}

export interface ApiKeysStatus {
  backend: SecretsBackend;
  keyring_available: boolean;
  service_keys_enabled: boolean;
  legacy: ApiKeyInfo;
  services: Record<string, ApiKeyInfo>;
}

export interface RotatedApiKey {
  key: string;
  service: string | null;
  info: ApiKeyInfo;
}

export type ExternalEndpointKind = 'openai' | 'comfyui';

export interface ExternalEndpointInput {
  id?: string | null;
  name: string;
  kind?: ExternalEndpointKind;
  base_url: string;
  model_id?: string | null;
  enabled?: boolean | null;
  health_check_path?: string | null;
  api_key?: string | null;
}

export interface ExternalEndpointView {
  id: string;
  name: string;
  kind: ExternalEndpointKind;
  base_url: string;
  model_id: string | null;
  enabled: boolean;
  health_check_path: string | null;
  has_api_key: boolean;
  model: string | null;
}

export interface ExternalEndpointHealth {
  ok: boolean;
  status: number | null;
  message: string | null;
}

export interface FileEntryDto {
  name: string;
  path: string;
  size: number | null;
  mtime: string | null;
  kind: string;
}

export interface FileListDto {
  entries: FileEntryDto[];
  truncated: boolean;
}

export interface TransferRequest {
  direction: 'upload' | 'download';
  source_kind: 'local' | 'drive' | 'vm';
  source_path: string;
  target_kind: 'local' | 'drive' | 'vm';
  target_path: string;
  service?: string | null;
  root?: string | null;
  name?: string | null;
  request_key?: string | null;
}

export interface FileTargetsConfig {
  inputs: string;
  models: string;
  outputs: string;
  drive_folder: string | null;
}

export interface ConnectorStatus {
  backend: 'cli' | 'connector';
  runtime_url: string | null;
  notebook_url: string | null;
  client_id: string | null;
  account_sub: string | null;
  jwks_url: string | null;
  connector_sha256: string;
  token_configured: boolean;
}

export interface ConnectorNotebookInfo {
  path: string;
  sha256: string;
  connector_sha256: string;
}

export interface ConnectorVerification {
  ok: boolean;
  connector_sha256: string;
  sessions: { name: string; endpoint?: string | null; hardware?: string | null }[];
}

export interface VideoJobRequest {
  model?: string | null;
  prompt: string;
  duration_seconds: number;
  fps: number;
  width: number;
  height: number;
  steps?: number;
  seed?: number | null;
}

export interface VideoJob {
  id: string;
  object: 'video';
  status: 'queued' | 'running' | 'succeeded' | 'failed' | 'cancelled' | 'interrupted' | 'needs_attention';
  stage: string | null;
  progress: number | null;
  error: { message?: string } | null;
  model: string | null;
  prompt: string | null;
  duration_seconds: number | null;
  actual_duration_seconds: number | null;
  fps: number | null;
  frames: number | null;
  width: number | null;
  height: number | null;
  created_at: string;
  updated_at: string;
}
