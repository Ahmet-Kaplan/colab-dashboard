use crate::accounts;
use crate::api;
use crate::chats::ChatThread;
use crate::colab;
use crate::config::{
    is_valid_http_url, slugify_external_id, AppConfig, ExternalEndpoint, ExternalEndpointKind,
    GpuType, ModelEntry, ModelSource, ServiceConfig, ServiceId,
};
use crate::diagnostics::{self, DiagnosticExport, DiagnosticFormat, SavedDiagnosticFile};
use crate::errors::CommandError;
use crate::secrets::{
    self, ApiKeyInfo, ApiKeysStatus, RotatedApiKey, SecretsStore,
};
use crate::state::{
    AppState, ColabAccountSummary, ColabSetupStatus, DashboardState, DriveConnectionState,
    DriveStatus, LogEntry, LogLevel, McpCallRecord, McpConnectionInfo, OAuthPendingInfo,
    ServiceRuntimeState, UsageSnapshot,
};
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub async fn get_dashboard_state(
    state: State<'_, Arc<AppState>>,
) -> Result<DashboardState, CommandError> {
    Ok(state.ui_dashboard_snapshot().await)
}

#[tauri::command]
pub async fn get_config(state: State<'_, Arc<AppState>>) -> Result<AppConfig, CommandError> {
    Ok(state.config.read().await.clone())
}

pub(crate) async fn apply_drive_config_transition(
    state: &Arc<AppState>,
    prev_use_drive: bool,
    prev_cache_path: &str,
    new_cfg: &AppConfig,
) {
    if !new_cfg.use_drive_cache {
        state.cancel_pending_drive_auth().await;
        state
            .set_drive_state(
                DriveStatus::Disabled,
                None,
                None,
                Some(new_cfg.drive_cache_path.clone()),
            )
            .await;
    } else if !prev_use_drive || new_cfg.drive_cache_path != prev_cache_path {
        let drive = state.get_drive_state().await;
        if !prev_use_drive
            || matches!(
                drive.drive_status,
                DriveStatus::Disabled | DriveStatus::Error | DriveStatus::Configured
            )
        {
            state
                .set_drive_state(
                    DriveStatus::Configured,
                    None,
                    None,
                    Some(new_cfg.drive_cache_path.clone()),
                )
                .await;
        } else {
            state
                .set_drive_state(
                    drive.drive_status,
                    drive.drive_auth_url,
                    drive.drive_error,
                    Some(new_cfg.drive_cache_path.clone()),
                )
                .await;
        }
    }
}

/// A config change applied by [`apply_config_change`]: either a full replacement (legacy
/// `save_config`) or a partial patch (`update_config`).
type ConfigChange<'a> = dyn Fn(&mut AppConfig) -> Result<(), String> + Send + Sync + 'a;

/// Shared core of `save_config` and `update_config`. `change` is applied to the latest config
/// inside [`AppState::mutate_config`], so fields it does not touch keep whatever value other
/// writers (MCP tools, tour progress, ...) stored meanwhile. Port reconciliation, the Drive state
/// transition and the runtime port sync are derived from the config the change was applied to.
pub(crate) async fn apply_config_change(
    state: &Arc<AppState>,
    change: &ConfigChange<'_>,
    save_path: Option<&std::path::Path>,
) -> Result<AppConfig, String> {
    // Dry run on a copy: validates the change and yields the target ports. Servers have to be
    // rebound before the new ports are committed, so this cannot happen inside the closure.
    let (prev_api_port, prev_mcp_port, preview) = {
        let cfg = state.config.read().await;
        let mut preview = cfg.clone();
        change(&mut preview)?;
        preview.normalize();
        (cfg.api_port, cfg.mcp_port, preview)
    };
    if preview.api_port != prev_api_port || preview.mcp_port != prev_mcp_port {
        api::reconcile_servers(Arc::clone(state), preview.api_port, preview.mcp_port).await?;
    }

    let ((prev_use_drive_cache, prev_drive_cache_path, prev_hf_token, prev_models), config) = state
        .mutate_config(save_path, |cfg| {
            let prev_models: std::collections::HashMap<ServiceId, String> = cfg
                .services
                .iter()
                .map(|(&id, s)| (id, s.selected_model_id.clone()))
                .collect();
            let prev = (
                cfg.use_drive_cache,
                cfg.drive_cache_path.clone(),
                cfg.hf_token.clone(),
                prev_models,
            );
            change(cfg)?;
            cfg.normalize();
            Ok(prev)
        })
        .await?;

    apply_drive_config_transition(state, prev_use_drive_cache, &prev_drive_cache_path, &config)
        .await;

    let hf_token_updated = config
        .hf_token
        .as_deref()
        .map(str::trim)
        .is_some_and(|t| !t.is_empty())
        && config.hf_token != prev_hf_token;

    // Sync configured local ports into runtime state and clear stale recoverable errors
    // when the user switches model or saves a Hugging Face token.
    let mut cleared_services: Vec<ServiceId> = Vec::new();
    {
        let mut services = state.services.write().await;
        for svc in ServiceId::all() {
            if let (Some(svc_cfg), Some(rt)) = (config.services.get(&svc), services.get_mut(&svc)) {
                rt.local_port = svc_cfg.local_port;
                if rt.status == crate::state::ServiceStatus::Error {
                    let err_code = rt
                        .error_message
                        .as_deref()
                        .map(crate::errors::ErrorCode::classify);
                    let warns_running_vm = matches!(
                        err_code,
                        Some(
                            crate::errors::ErrorCode::VmStopFailed
                                | crate::errors::ErrorCode::KillAllPartial
                                | crate::errors::ErrorCode::DuplicateStopFailed
                        )
                    );
                    if !warns_running_vm {
                        let model_changed = prev_models
                            .get(&svc)
                            .is_some_and(|prev_id| prev_id != &svc_cfg.selected_model_id);
                        let is_hf_error = matches!(
                            err_code,
                            Some(
                                crate::errors::ErrorCode::HfTokenRequired
                                    | crate::errors::ErrorCode::HfTokenInvalid
                                    | crate::errors::ErrorCode::HfTokenScopeInsufficient
                                    | crate::errors::ErrorCode::HfAccessDenied
                                    | crate::errors::ErrorCode::HfPreflightFailed
                            )
                        );
                        if model_changed || (hf_token_updated && is_hf_error) {
                            rt.status = crate::state::ServiceStatus::Sleeping;
                            rt.error_message = None;
                            rt.progress = crate::state::ServiceBootProgress::default();
                            cleared_services.push(svc);
                        }
                    }
                }
            }
        }
    }
    for svc in cleared_services {
        state.emit_service_state(svc).await;
        state.notify_service_status_changed(svc);
    }

    state
        .push_log(None, LogLevel::Info, "Configuration saved.")
        .await;
    Ok(config)
}

/// Replaces the whole config with the UI's copy. Kept for compatibility; the UI now saves through
/// [`update_config`], which cannot overwrite fields it did not change.
#[tauri::command]
pub async fn save_config(
    state: State<'_, Arc<AppState>>,
    config: AppConfig,
) -> Result<AppConfig, CommandError> {
    apply_config_change(
        state.inner(),
        &|cfg| {
            *cfg = config.clone();
            Ok(())
        },
        None,
    )
    .await
    .map_err(CommandError::from)
}

/// Applies a partial config patch: a JSON object holding only the top-level `AppConfig` fields
/// to change. `services` is merged per service and per field, so `{"services": {"flux":
/// {"gpu": "L4"}}}` changes only that one field. `null` clears an optional field (`api_key`,
/// `hf_token`, CU limits). Unknown fields are rejected.
#[tauri::command]
pub async fn update_config(
    state: State<'_, Arc<AppState>>,
    patch: serde_json::Map<String, serde_json::Value>,
) -> Result<AppConfig, CommandError> {
    update_config_to_path(state.inner(), &patch, None)
        .await
        .map_err(CommandError::from)
}

pub(crate) async fn update_config_to_path(
    state: &Arc<AppState>,
    patch: &serde_json::Map<String, serde_json::Value>,
    save_path: Option<&std::path::Path>,
) -> Result<AppConfig, String> {
    apply_config_change(state, &|cfg| apply_config_patch(cfg, patch), save_path).await
}

/// Merges `patch` into `cfg` (see [`update_config`] for the patch format).
pub(crate) fn apply_config_patch(
    cfg: &mut AppConfig,
    patch: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    use serde_json::Value;

    let mut current = match serde_json::to_value(&*cfg) {
        Ok(Value::Object(map)) => map,
        Ok(_) => return Err("Config did not serialize to an object.".to_string()),
        Err(e) => return Err(format!("Config serialization failed: {e}")),
    };
    // Field names this build knows; anything else would land in `unknown_fields`.
    let known_fields = match serde_json::to_value(AppConfig::default()) {
        Ok(Value::Object(map)) => map,
        _ => return Err("Config serialization failed.".to_string()),
    };
    let known_service_fields = match serde_json::to_value(ServiceConfig::default_for(
        ServiceId::QwenVl,
    )) {
        Ok(Value::Object(map)) => map,
        _ => return Err("Config serialization failed.".to_string()),
    };

    // Secret fields are omitted from the serialized default when unset (they live in the OS
    // keychain), but patches may still set or clear them.
    let secret_fields = ["api_key", "hf_token", "drive_client_secret"];

    for (key, value) in patch {
        if !known_fields.contains_key(key) && !secret_fields.contains(&key.as_str()) {
            return Err(format!("Unknown config field `{key}`."));
        }
        if key != "services" {
            current.insert(key.clone(), value.clone());
            continue;
        }
        let Value::Object(service_patches) = value else {
            return Err("Config field `services` must be an object.".to_string());
        };
        let services = current
            .entry("services")
            .or_insert_with(|| Value::Object(Default::default()));
        let Value::Object(services) = services else {
            return Err("Config field `services` must be an object.".to_string());
        };
        for (service_id, service_patch) in service_patches {
            let id: ServiceId = serde_json::from_value(Value::String(service_id.clone()))
                .map_err(|_| format!("Unknown service `{service_id}`."))?;
            let Value::Object(fields) = service_patch else {
                return Err(format!("Config for service `{service_id}` must be an object."));
            };
            let entry = services.entry(service_id.clone()).or_insert_with(|| {
                serde_json::to_value(ServiceConfig::default_for(id)).unwrap_or(Value::Null)
            });
            let Value::Object(entry) = entry else {
                return Err(format!("Config for service `{service_id}` must be an object."));
            };
            for (field, field_value) in fields {
                if !known_service_fields.contains_key(field) {
                    return Err(format!(
                        "Unknown config field `services.{service_id}.{field}`."
                    ));
                }
                entry.insert(field.clone(), field_value.clone());
            }
        }
    }

    *cfg = serde_json::from_value(Value::Object(current))
        .map_err(|e| format!("Invalid config patch: {e}"))?;
    Ok(())
}

#[tauri::command]
pub async fn check_colab_setup(
    state: State<'_, Arc<AppState>>,
) -> Result<ColabSetupStatus, CommandError> {
    Ok(colab::check_setup_for_state(state.inner()).await)
}

#[tauri::command]
pub async fn refresh_usage(state: State<'_, Arc<AppState>>) -> Result<UsageSnapshot, CommandError> {
    colab::get_usage(state.inner())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn start_service(
    state: State<'_, Arc<AppState>>,
    service: ServiceId,
) -> Result<DashboardState, CommandError> {
    colab::start_service_interactive(state.inner(), service, None, None, None).await?;
    Ok(state.ui_dashboard_snapshot().await)
}

#[tauri::command]
pub async fn start_service_with_options(
    state: State<'_, Arc<AppState>>,
    service: ServiceId,
    model_id: Option<String>,
    gpu: Option<GpuType>,
    high_mem: Option<bool>,
) -> Result<ServiceRuntimeState, CommandError> {
    colab::start_service_interactive(state.inner(), service, model_id, gpu, high_mem).await?;
    state
        .services
        .read()
        .await
        .get(&service)
        .cloned()
        .map(|rt| state.ui_service_copy(rt))
        .ok_or_else(|| format!("Missing runtime state for {service}"))
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn stop_service(
    state: State<'_, Arc<AppState>>,
    service: ServiceId,
) -> Result<DashboardState, CommandError> {
    colab::stop_service(state.inner(), service).await?;
    Ok(state.ui_dashboard_snapshot().await)
}

#[tauri::command]
pub async fn stop_services(
    state: State<'_, Arc<AppState>>,
    services: Vec<ServiceId>,
) -> Result<DashboardState, CommandError> {
    colab::stop_services(state.inner(), services).await?;
    Ok(state.ui_dashboard_snapshot().await)
}

#[tauri::command]
pub async fn kill_all_vms(state: State<'_, Arc<AppState>>) -> Result<DashboardState, CommandError> {
    crate::tray::stop_all_with_notification(state.inner()).await?;
    Ok(state.ui_dashboard_snapshot().await)
}

/// Starts `service` on an already running machine instead of requesting a new VM.
#[tauri::command]
pub async fn start_service_on_machine(
    state: State<'_, Arc<AppState>>,
    service: ServiceId,
    machine_id: String,
    model_id: Option<String>,
) -> Result<DashboardState, CommandError> {
    colab::start_service_on_machine(state.inner(), service, &machine_id, model_id).await?;
    Ok(state.ui_dashboard_snapshot().await)
}

/// Approves `gpu` as a fallback for the start in progress only (not saved).
#[tauri::command]
pub async fn approve_fallback_gpu(
    state: State<'_, Arc<AppState>>,
    service: ServiceId,
    gpu: crate::config::GpuType,
) -> Result<Vec<crate::config::GpuType>, CommandError> {
    colab::approve_fallback_gpu_once(state.inner(), service, gpu)
        .await
        .map_err(CommandError::from)
}

/// Starts requesting a machine without a model; the search runs in the background.
#[tauri::command]
pub async fn request_machine(
    state: State<'_, Arc<AppState>>,
    gpu: crate::config::GpuType,
    high_mem: Option<bool>,
    retry_gpus: Option<Vec<crate::config::GpuType>>,
) -> Result<crate::machines::MachinesSnapshot, CommandError> {
    colab::machine_request::start(
        state.inner(),
        gpu,
        high_mem.unwrap_or(false),
        retry_gpus.unwrap_or_default(),
    )
    .await
    .map_err(CommandError::from)?;
    Ok(crate::machines::snapshot(state.inner()).await)
}

/// Cancels the running machine request, or dismisses a finished one.
#[tauri::command]
pub async fn cancel_machine_request(
    state: State<'_, Arc<AppState>>,
) -> Result<crate::machines::MachinesSnapshot, CommandError> {
    colab::machine_request::cancel(state.inner()).await;
    Ok(crate::machines::snapshot(state.inner()).await)
}

#[tauri::command]
pub async fn list_machines(
    state: State<'_, Arc<AppState>>,
    refresh: Option<bool>,
) -> Result<crate::machines::MachinesSnapshot, CommandError> {
    Ok(crate::machines::list_machines(state.inner(), refresh.unwrap_or(true)).await)
}

#[tauri::command]
pub async fn stop_machine(
    state: State<'_, Arc<AppState>>,
    machine_id: String,
    account_id: Option<String>,
) -> Result<crate::machines::MachinesSnapshot, CommandError> {
    crate::machines::stop_machine(state.inner(), &machine_id, account_id)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn probe_machine_load(
    state: State<'_, Arc<AppState>>,
) -> Result<crate::machines::MachinesSnapshot, CommandError> {
    crate::machines::probe_machine_load(state.inner())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn get_usage_history(
    state: State<'_, Arc<AppState>>,
    range: crate::usage_history::UsageHistoryRange,
) -> Result<crate::usage_history::UsageHistoryReport, CommandError> {
    let account_id = state.active_account_id().await;
    Ok(state
        .usage_history
        .report(account_id.as_deref(), range, chrono::Utc::now())
        .await)
}

#[tauri::command]
pub async fn list_jobs(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<crate::jobs::JobInfo>, CommandError> {
    Ok(crate::jobs::list_jobs_for_state(state.inner()).await)
}

#[tauri::command]
pub async fn get_job_log(
    state: State<'_, Arc<AppState>>,
    path: String,
    lines: Option<usize>,
) -> Result<Vec<String>, CommandError> {
    crate::jobs::read_job_log(state.inner(), &path, lines)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn get_job_metrics(
    state: State<'_, Arc<AppState>>,
    path: String,
    points: Option<usize>,
) -> Result<Vec<crate::jobs::MetricSeries>, CommandError> {
    crate::jobs::read_job_metrics(state.inner(), &path, points)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn get_insights(
    state: State<'_, Arc<AppState>>,
) -> Result<crate::insights::Insights, CommandError> {
    Ok(crate::insights::insights_for_state(state.inner()).await)
}

#[tauri::command]
pub async fn list_session_history(
    state: State<'_, Arc<AppState>>,
    session: String,
    limit: Option<usize>,
) -> Result<Vec<crate::history::HistoryEvent>, CommandError> {
    Ok(crate::history::session_history_for_state(state.inner(), &session, limit).await)
}

#[tauri::command]
pub async fn get_recent_activity(
    state: State<'_, Arc<AppState>>,
    limit: Option<usize>,
) -> Result<Vec<crate::history::ActivityEntry>, CommandError> {
    Ok(crate::history::recent_activity_for_state(state.inner(), limit).await)
}

#[tauri::command]
pub async fn export_backup(
    state: State<'_, Arc<AppState>>,
) -> Result<String, CommandError> {
    crate::backup::export_backup_for_state(state.inner())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn import_backup(
    state: State<'_, Arc<AppState>>,
    path: String,
) -> Result<crate::backup::BackupSummary, CommandError> {
    crate::backup::import_backup_for_state(state.inner(), &path)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn list_jobs_ledger(
    state: State<'_, Arc<AppState>>,
    status: Option<String>,
    search: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<crate::job_ledger::JobRecord>, CommandError> {
    let status = status.as_deref().and_then(crate::job_ledger::JobStatus::parse);
    Ok(state
        .inner()
        .job_ledger
        .list(status, search.as_deref(), limit.unwrap_or(100))
        .await)
}

/// Re-runs the last step of a failed/interrupted service job and links the new record to it.
#[tauri::command]
pub async fn retry_job(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> Result<crate::job_ledger::JobRecord, CommandError> {
    retry_job_inner(state.inner(), id)
        .await
        .map_err(CommandError::from)
}

pub(crate) async fn retry_job_inner(
    st: &Arc<AppState>,
    id: String,
) -> Result<crate::job_ledger::JobRecord, String> {
    let old = st
        .job_ledger
        .get(&id)
        .await
        .ok_or_else(|| "Job not found".to_string())?;
    if old.status.is_terminal() && old.status == crate::job_ledger::JobStatus::Succeeded {
        return Err("A finished job does not need a retry".to_string());
    }
    if old.kind == "transfer" {
        let mut request: crate::files::TransferRequest =
            serde_json::from_value(old.request.clone())
                .map_err(|e| format!("Transfer request is invalid: {e}"))?;
        request.request_key = None;
        let job = crate::files::spawn_transfer(st, request).await?;
        return Ok(st
            .job_ledger
            .link_retry(&job.id, &id)
            .await
            .unwrap_or(job));
    }
    let service = old
        .service
        .as_deref()
        .and_then(|s| match s {
            "qwen_vl" => Some(ServiceId::QwenVl),
            "flux" => Some(ServiceId::Flux),
            "tts_tr" => Some(ServiceId::TtsTr),
            "blender" => Some(ServiceId::Blender),
            _ => None,
        })
        .ok_or_else(|| "This job has no service to retry".to_string())?;
    match old.kind.as_str() {
        "service_start" => {
            colab::start_service_interactive(st, service, None, None, None).await?;
        }
        "service_stop" => {
            colab::stop_service(st, service).await?;
        }
        other => {
            return Err(format!("Retrying `{other}` jobs is not supported from here"));
        }
    }
    let newest = st
        .job_ledger
        .list(None, None, 50)
        .await
        .into_iter()
        .find(|j| j.kind == old.kind && j.service == old.service)
        .ok_or_else(|| "The retried job did not record a new entry".to_string())?;
    let linked = st
        .job_ledger
        .link_retry(&newest.id, &id)
        .await
        .unwrap_or(newest);
    Ok(linked)
}

#[tauri::command]
pub async fn connect_drive(
    state: State<'_, Arc<AppState>>,
) -> Result<DriveConnectionState, CommandError> {
    colab::connect_drive(state.inner())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn confirm_drive_auth(
    state: State<'_, Arc<AppState>>,
) -> Result<DriveConnectionState, CommandError> {
    colab::confirm_drive_auth(state.inner())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn get_logs(
    state: State<'_, Arc<AppState>>,
    service: Option<ServiceId>,
    limit: Option<usize>,
) -> Result<Vec<LogEntry>, CommandError> {
    Ok(state.get_logs(service, limit).await)
}

#[tauri::command]
pub async fn clear_logs(
    state: State<'_, Arc<AppState>>,
    service: Option<ServiceId>,
) -> Result<(), CommandError> {
    state.clear_logs(service).await;
    Ok(())
}

/// Rejects custom models the backend could never safely run.
pub(crate) fn validate_custom_model(model: &ModelEntry) -> Result<(), String> {
    if model.id.trim().is_empty() {
        return Err(crate::errors::MODEL_INVALID_MESSAGE.to_string());
    }
    if !model.service.accepts_custom_models() {
        return Err(crate::config::custom_model_not_allowed_message(model.service));
    }
    if model.is_drive_source() {
        let raw_drive = model
            .effective_drive_path()
            .ok_or_else(|| crate::errors::MODEL_INVALID_MESSAGE.to_string())?;
        colab::model_validation::normalize_drive_model_path(&raw_drive)?;
    } else {
        if model.hf_repo.trim().is_empty() {
            return Err(crate::errors::MODEL_INVALID_MESSAGE.to_string());
        }
        colab::hf_preflight::parse_hf_repo_id(&model.hf_repo)?;
    }
    if let Some(fmt) = model
        .model_format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !colab::model_validation::is_valid_format_for_service(model.service, fmt) {
            return Err(format!(
                "Unsupported model format `{fmt}` for service `{}`.",
                model.service
            ));
        }
    }
    Ok(())
}

pub(crate) fn normalize_custom_model(model: &mut ModelEntry) -> Result<(), String> {
    validate_custom_model(model)?;
    model.id = model.id.trim().to_string();
    model.name = model.name.trim().to_string();
    if model.name.is_empty() {
        model.name = model.id.clone();
    }
    model.model_format = model
        .model_format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if model.is_drive_source() {
        let raw_drive = model
            .effective_drive_path()
            .ok_or_else(|| crate::errors::MODEL_INVALID_MESSAGE.to_string())?;
        let (vm_path, rel) = colab::model_validation::normalize_drive_model_path(&raw_drive)?;
        model.source = ModelSource::GoogleDrive;
        model.drive_path = Some(vm_path);
        model.hf_repo = format!("drive:{rel}");
        model.requires_hf_token = false;
    } else {
        model.source = ModelSource::HuggingFace;
        model.drive_path = None;
        model.hf_repo = model.hf_repo.trim().to_string();
    }
    if !model.vram_gb.is_finite() || model.vram_gb < 0.0 {
        model.vram_gb = colab::model_validation::recommend_gpu_from_bytes(model.service, None).1;
    }
    model.custom_allowed = true;
    model.is_custom = true;
    Ok(())
}

#[tauri::command]
pub async fn add_custom_model(
    state: State<'_, Arc<AppState>>,
    mut model: ModelEntry,
) -> Result<Vec<ModelEntry>, CommandError> {
    normalize_custom_model(&mut model)?;

    state
        .mutate_config(None, |cfg| {
            cfg.upsert_custom_model(model.clone());
            Ok(())
        })
        .await?;

    state
        .push_log(
            Some(model.service),
            LogLevel::Info,
            format!(
                "Added custom model `{}` ({}, source={})",
                model.id,
                model.hf_repo,
                model.source.as_str()
            ),
        )
        .await;

    Ok(state.get_catalog().await)
}

#[tauri::command]
pub async fn remove_custom_model(
    state: State<'_, Arc<AppState>>,
    model_id: String,
) -> Result<Vec<ModelEntry>, CommandError> {
    state
        .mutate_config(None, |cfg| {
            let before = cfg.custom_models.len();
            cfg.custom_models.retain(|m| m.id != model_id);
            if cfg.custom_models.len() == before {
                return Err(format!("Custom model `{model_id}` not found."));
            }
            for (svc, svc_cfg) in cfg.services.iter_mut() {
                if svc_cfg.selected_model_id == model_id {
                    svc_cfg.selected_model_id = ServiceConfig::default_for(*svc).selected_model_id;
                }
                svc_cfg.model_gpus.remove(&model_id);
            }
            Ok(())
        })
        .await?;

    state
        .push_log(
            None,
            LogLevel::Info,
            format!("Removed custom model `{model_id}`"),
        )
        .await;

    Ok(state.get_catalog().await)
}

#[tauri::command]
pub async fn inspect_hf_model(
    state: State<'_, Arc<AppState>>,
    service: ServiceId,
    repo: String,
) -> Result<colab::ModelInspectionResult, CommandError> {
    let hf_token = state.config.read().await.hf_token.clone();
    colab::inspect_hf_model_repo(service, &repo, hf_token.as_deref())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn browse_drive_models(
    state: State<'_, Arc<AppState>>,
    subpath: Option<String>,
) -> Result<colab::DriveBrowseResult, CommandError> {
    colab::browse_drive_models(state.inner(), subpath)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn inspect_drive_model(
    state: State<'_, Arc<AppState>>,
    service: ServiceId,
    path: String,
) -> Result<colab::ModelInspectionResult, CommandError> {
    colab::inspect_drive_model_path(state.inner(), service, &path)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn complete_tutorial(state: State<'_, Arc<AppState>>) -> Result<AppConfig, CommandError> {
    let ((), updated_cfg) = state
        .mutate_config(None, |cfg| {
            cfg.tutorial_completed = true;
            Ok(())
        })
        .await?;
    Ok(updated_cfg)
}

pub(crate) async fn set_onboarding_dismissed_to_path(
    state: &Arc<AppState>,
    dismissed: bool,
    save_path: Option<&std::path::Path>,
) -> Result<AppConfig, String> {
    let ((), updated_cfg) = state
        .mutate_config(save_path, |cfg| {
            cfg.onboarding_dismissed = dismissed;
            Ok(())
        })
        .await?;
    Ok(updated_cfg)
}

#[tauri::command]
pub async fn dismiss_onboarding(
    state: State<'_, Arc<AppState>>,
    dismissed: Option<bool>,
) -> Result<AppConfig, CommandError> {
    set_onboarding_dismissed_to_path(state.inner(), dismissed.unwrap_or(true), None)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn get_catalog(state: State<'_, Arc<AppState>>) -> Result<Vec<ModelEntry>, CommandError> {
    Ok(state.get_catalog().await)
}

#[tauri::command]
pub async fn export_diagnostics(
    state: State<'_, Arc<AppState>>,
    format: DiagnosticFormat,
    service: Option<ServiceId>,
) -> Result<DiagnosticExport, CommandError> {
    Ok(diagnostics::build_diagnostic_export(state.inner(), format, service).await)
}

#[tauri::command]
pub async fn save_diagnostics_file(
    state: State<'_, Arc<AppState>>,
    format: DiagnosticFormat,
    service: Option<ServiceId>,
) -> Result<SavedDiagnosticFile, CommandError> {
    let export = diagnostics::build_diagnostic_export(state.inner(), format, service).await;
    diagnostics::save_diagnostic_export(&export).map_err(CommandError::from)
}

#[tauri::command]
pub async fn sync_tutorial_sha(
    state: State<'_, Arc<AppState>>,
    sha: String,
) -> Result<AppConfig, CommandError> {
    // Only persist when the sha actually changed; otherwise just return the current config.
    {
        let cfg = state.config.read().await;
        if cfg.tutorial_sha.as_deref() == Some(sha.as_str()) {
            return Ok(cfg.clone());
        }
    }
    let (_, updated_cfg) = state
        .mutate_config(None, |cfg| Ok(cfg.sync_tutorial_sha(&sha)))
        .await?;
    Ok(updated_cfg)
}

#[tauri::command]
pub async fn complete_tour_section(
    state: State<'_, Arc<AppState>>,
    section: String,
    sha: String,
) -> Result<AppConfig, CommandError> {
    let ((), updated_cfg) = state
        .mutate_config(None, |cfg| {
            cfg.complete_tour_section(&section, &sha);
            Ok(())
        })
        .await?;
    Ok(updated_cfg)
}

#[tauri::command]
pub async fn reset_tutorials(
    state: State<'_, Arc<AppState>>,
    sha: String,
) -> Result<AppConfig, CommandError> {
    let ((), updated_cfg) = state
        .mutate_config(None, |cfg| {
            cfg.reset_tutorials(&sha);
            Ok(())
        })
        .await?;
    Ok(updated_cfg)
}

#[tauri::command]
pub async fn list_chats(state: State<'_, Arc<AppState>>) -> Result<Vec<ChatThread>, CommandError> {
    let store = state.chats.lock().await;
    Ok(store.list())
}

#[tauri::command]
pub async fn create_chat(
    state: State<'_, Arc<AppState>>,
    title: Option<String>,
    model_id: Option<String>,
    system_prompt: Option<String>,
) -> Result<ChatThread, CommandError> {
    let mut store = state.chats.lock().await;
    store
        .create(title, model_id, system_prompt)
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn save_chat(
    state: State<'_, Arc<AppState>>,
    chat: ChatThread,
) -> Result<ChatThread, CommandError> {
    let mut store = state.chats.lock().await;
    store.save(chat).map_err(CommandError::from)
}

#[tauri::command]
pub async fn rename_chat(
    state: State<'_, Arc<AppState>>,
    chat_id: String,
    title: String,
) -> Result<ChatThread, CommandError> {
    let mut store = state.chats.lock().await;
    store.rename(&chat_id, &title).map_err(CommandError::from)
}

#[tauri::command]
pub async fn delete_chat(
    state: State<'_, Arc<AppState>>,
    chat_id: String,
) -> Result<Vec<ChatThread>, CommandError> {
    let mut store = state.chats.lock().await;
    store.delete(&chat_id).map_err(CommandError::from)
}

#[tauri::command]
pub async fn list_image_history(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<crate::images::ImageHistoryEntry>, CommandError> {
    let store = state.images.lock().await;
    Ok(store.list())
}

#[tauri::command]
pub async fn save_image_history(
    state: State<'_, Arc<AppState>>,
    entry: crate::images::SaveImageRequest,
) -> Result<crate::images::ImageHistoryEntry, CommandError> {
    let mut store = state.images.lock().await;
    store.save(entry).map_err(CommandError::from)
}

#[tauri::command]
pub async fn delete_image_history(
    state: State<'_, Arc<AppState>>,
    image_id: String,
) -> Result<Vec<crate::images::ImageHistoryEntry>, CommandError> {
    let mut store = state.images.lock().await;
    store.delete(&image_id).map_err(CommandError::from)
}

#[tauri::command]
pub async fn clear_image_history(state: State<'_, Arc<AppState>>) -> Result<(), CommandError> {
    let mut store = state.images.lock().await;
    store.clear().map_err(CommandError::from)
}

#[tauri::command]
pub async fn test_notification(
    state: State<'_, Arc<AppState>>,
) -> Result<crate::notifications::NotificationPayload, CommandError> {
    crate::notifications::send_test_notification(&state)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub fn cancel_desktop_drive_auth(state: State<'_, Arc<AppState>>) -> bool {
    state.desktop_drive_cancel.send(()).is_ok()
}

#[tauri::command]
pub async fn setup_persistent_drive(
    state: State<'_, Arc<AppState>>,
) -> Result<DriveConnectionState, CommandError> {
    colab::setup_persistent_drive(&state)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn clear_persistent_drive(
    state: State<'_, Arc<AppState>>,
) -> Result<DriveConnectionState, CommandError> {
    colab::clear_persistent_drive(&state)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn inspect_drive_cache(
    state: State<'_, Arc<AppState>>,
) -> Result<colab::DriveCacheSummary, CommandError> {
    colab::inspect_drive_cache(&state)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn get_mcp_activity(
    state: State<'_, Arc<AppState>>,
    limit: Option<usize>,
) -> Result<Vec<McpCallRecord>, CommandError> {
    Ok(state.get_mcp_activity(limit).await)
}

#[tauri::command]
pub async fn clear_mcp_activity(state: State<'_, Arc<AppState>>) -> Result<(), CommandError> {
    state.clear_mcp_activity().await;
    Ok(())
}

#[tauri::command]
pub async fn approve_mcp_call(
    state: State<'_, Arc<AppState>>,
    call_id: String,
) -> Result<McpCallRecord, CommandError> {
    state
        .resolve_mcp_approval(&call_id, true, None)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn reject_mcp_call(
    state: State<'_, Arc<AppState>>,
    call_id: String,
    reason: Option<String>,
) -> Result<McpCallRecord, CommandError> {
    state
        .resolve_mcp_approval(&call_id, false, reason)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn get_mcp_connection_info(
    state: State<'_, Arc<AppState>>,
) -> Result<McpConnectionInfo, CommandError> {
    Ok(state.get_mcp_connection_info().await)
}

#[tauri::command]
pub async fn list_accounts(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ColabAccountSummary>, CommandError> {
    Ok(accounts::list_accounts(state.inner()).await)
}

#[tauri::command]
pub async fn start_add_account(
    state: State<'_, Arc<AppState>>,
) -> Result<OAuthPendingInfo, CommandError> {
    accounts::start_add_account(state.inner())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn complete_add_account(
    state: State<'_, Arc<AppState>>,
    code_or_redirect: Option<String>,
) -> Result<ColabAccountSummary, CommandError> {
    accounts::complete_add_account(state.inner(), code_or_redirect)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn cancel_add_account(state: State<'_, Arc<AppState>>) -> Result<(), CommandError> {
    accounts::cancel_add_account(state.inner()).await;
    Ok(())
}

#[tauri::command]
pub async fn import_cli_account(
    state: State<'_, Arc<AppState>>,
) -> Result<ColabAccountSummary, CommandError> {
    accounts::import_cli_account(state.inner())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn remove_account(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> Result<(), CommandError> {
    accounts::remove_account(state.inner(), account_id)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn switch_account(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> Result<(), CommandError> {
    accounts::switch_account(state.inner(), account_id)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn switch_account_with_stop(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> Result<DashboardState, CommandError> {
    colab::kill_all_vms(state.inner()).await?;
    accounts::switch_account(state.inner(), account_id).await?;
    Ok(state.ui_dashboard_snapshot().await)
}

#[tauri::command]
pub async fn refresh_all_accounts_usage(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ColabAccountSummary>, CommandError> {
    accounts::refresh_all_accounts_usage(state.inner())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn check_for_updates(
    state: State<'_, Arc<AppState>>,
) -> Result<crate::updater::UpdateCheckResult, CommandError> {
    crate::updater::check_for_updates(state.inner())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn get_cached_update_status(
    state: State<'_, Arc<AppState>>,
) -> Result<Option<crate::updater::UpdateCheckResult>, CommandError> {
    Ok(state.last_update_check.read().await.clone())
}

#[tauri::command]
pub async fn install_update(
    app_handle: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<crate::updater::UpdateInstallResult, CommandError> {
    crate::updater::install_update(state.inner(), Some(app_handle))
        .await
        .map_err(CommandError::from)
}

const SERVICE_KEY_SERVICES: [ServiceId; 3] = [ServiceId::QwenVl, ServiceId::Flux, ServiceId::TtsTr];

fn service_for_api_key(service: &str) -> Result<ServiceId, String> {
    let svc = ServiceId::from_str_loose(service)
        .ok_or_else(|| format!("Unknown service `{service}`."))?;
    if svc == ServiceId::Blender {
        return Err("Blender uses its own gateway key and is not a router service.".to_string());
    }
    Ok(svc)
}

async fn collect_api_keys_status(state: &Arc<AppState>) -> ApiKeysStatus {
    let (legacy_value, enabled) = {
        let cfg = state.config.read().await;
        (cfg.api_key.clone(), cfg.service_api_keys.enabled)
    };
    let cached = state.service_api_keys.read().await.clone();
    let last_used = state.service_api_key_last_used.lock().unwrap().clone();
    let store: SecretsStore = state.secrets.clone();
    let status = store.status();
    let mut services: std::collections::BTreeMap<String, ApiKeyInfo> =
        std::collections::BTreeMap::new();
    for svc in SERVICE_KEY_SERVICES {
        let key_ref = secrets::service_key_ref(svc);
        let value = cached.get(&svc).map(String::as_str);
        let info = secrets::key_info_for(
            value,
            store.meta(&key_ref),
            last_used.get(&key_ref).copied(),
        );
        services.insert(svc.as_str().to_string(), info);
    }
    let legacy = secrets::key_info_for(
        legacy_value.as_deref(),
        store.meta(secrets::FIELD_API_KEY),
        last_used
            .get(secrets::FIELD_API_KEY)
            .copied(),
    );
    ApiKeysStatus {
        backend: status.backend,
        keyring_available: status.keyring_available,
        service_keys_enabled: enabled,
        legacy,
        services,
    }
}

/// Masked status of the router key and the per-service API keys (CDX-3). Full keys are never
/// returned here; only rotation returns the new key once.
#[tauri::command]
pub async fn get_api_keys_status(
    state: State<'_, Arc<AppState>>,
) -> Result<ApiKeysStatus, CommandError> {
    Ok(collect_api_keys_status(state.inner()).await)
}

/// Rotates the global router API key; the previous key stops working immediately.
#[tauri::command]
pub async fn rotate_router_api_key(
    state: State<'_, Arc<AppState>>,
) -> Result<RotatedApiKey, CommandError> {
    rotate_router_api_key_to_path(state.inner(), None)
        .await
        .map_err(CommandError::from)
}

pub(crate) async fn rotate_router_api_key_to_path(
    state: &Arc<AppState>,
    save_path: Option<&std::path::Path>,
) -> Result<RotatedApiKey, String> {
    let new_key = crate::secrets::new_secret_key();
    let config_key = new_key.clone();
    apply_config_change(
        state,
        &move |cfg| {
            cfg.api_key = Some(config_key.clone());
            Ok(())
        },
        save_path,
    )
    .await?;
    let now = chrono::Utc::now().timestamp();
    let _ = state
        .secrets
        .set_created_at(crate::secrets::FIELD_API_KEY, now);
    state
        .service_api_key_last_used
        .lock()
        .unwrap()
        .remove(crate::secrets::FIELD_API_KEY);
    let info = crate::secrets::key_info_for(
        Some(&new_key),
        state.secrets.meta(crate::secrets::FIELD_API_KEY),
        None,
    );
    Ok(RotatedApiKey {
        key: new_key,
        service: None,
        info,
    })
}

/// Generates a new key for one service. Clients using the old key get 401 on that service.
#[tauri::command]
pub async fn rotate_service_api_key(
    state: State<'_, Arc<AppState>>,
    service: String,
) -> Result<RotatedApiKey, CommandError> {
    rotate_service_api_key_inner(state.inner(), &service)
        .await
        .map_err(CommandError::from)
}

pub(crate) async fn rotate_service_api_key_inner(
    state: &Arc<AppState>,
    service: &str,
) -> Result<RotatedApiKey, String> {
    let svc = service_for_api_key(service)?;
    let key = format!(
        "sk-colab-{}-{}",
        svc.as_str().replace('_', "-"),
        uuid::Uuid::new_v4().simple()
    );
    let key_ref = crate::secrets::service_key_ref(svc);
    state.secrets.set(&key_ref, &key)?;
    let now = chrono::Utc::now().timestamp();
    let _ = state.secrets.set_created_at(&key_ref, now);
    state
        .service_api_keys
        .write()
        .await
        .insert(svc, key.clone());
    state.service_api_key_last_used.lock().unwrap().remove(&key_ref);
    let info = crate::secrets::key_info_for(Some(&key), state.secrets.meta(&key_ref), None);
    Ok(RotatedApiKey {
        key,
        service: Some(svc.as_str().to_string()),
        info,
    })
}

/// Revokes one service's key. Requests with it get 401 immediately.
#[tauri::command]
pub async fn revoke_service_api_key(
    state: State<'_, Arc<AppState>>,
    service: String,
) -> Result<ApiKeysStatus, CommandError> {
    revoke_service_api_key_inner(state.inner(), &service)
        .await
        .map_err(CommandError::from)
}

pub(crate) async fn revoke_service_api_key_inner(
    state: &Arc<AppState>,
    service: &str,
) -> Result<ApiKeysStatus, String> {
    let svc = service_for_api_key(service)?;
    let key_ref = crate::secrets::service_key_ref(svc);
    state.secrets.remove(&key_ref)?;
    let _ = state.secrets.remove_meta(&key_ref);
    state.service_api_keys.write().await.remove(&svc);
    state.service_api_key_last_used.lock().unwrap().remove(&key_ref);
    Ok(collect_api_keys_status(state).await)
}

/// Enables or disables acceptance of per-service keys (the legacy router key is unaffected).
#[tauri::command]
pub async fn set_service_api_keys_enabled(
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<ApiKeysStatus, CommandError> {
    set_service_api_keys_enabled_to_path(state.inner(), enabled, None)
        .await
        .map_err(CommandError::from)
}

pub(crate) async fn set_service_api_keys_enabled_to_path(
    state: &Arc<AppState>,
    enabled: bool,
    save_path: Option<&std::path::Path>,
) -> Result<ApiKeysStatus, String> {
    apply_config_change(
        state,
        &move |cfg| {
            cfg.service_api_keys.enabled = enabled;
            Ok(())
        },
        save_path,
    )
    .await?;
    Ok(collect_api_keys_status(state).await)
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ExternalEndpointInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub kind: Option<ExternalEndpointKind>,
    pub base_url: String,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub health_check_path: Option<String>,
    /// Plain key supplied by the user; stored in the secrets store, never in config.json.
    /// `None` leaves an existing stored key untouched, `Some("")` clears it.
    #[serde(default)]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ExternalEndpointView {
    pub id: String,
    pub name: String,
    pub kind: ExternalEndpointKind,
    pub base_url: String,
    pub model_id: Option<String>,
    pub enabled: bool,
    pub health_check_path: Option<String>,
    pub has_api_key: bool,
    pub model: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ExternalEndpointHealth {
    pub ok: bool,
    pub status: Option<u16>,
    pub message: Option<String>,
}

fn invalid_external(detail: &str) -> String {
    format!("{}: {detail}", crate::errors::EXTERNAL_ENDPOINT_INVALID_PREFIX)
}

async fn external_endpoint_views(state: &Arc<AppState>) -> Vec<ExternalEndpointView> {
    let endpoints = state.config.read().await.external_endpoints.clone();
    endpoints
        .into_iter()
        .map(|e| {
            let has_api_key = e
                .api_key_ref
                .as_deref()
                .and_then(|r| state.secrets.get(r).ok().flatten())
                .is_some_and(|v| !v.trim().is_empty());
            let model = if e.kind == ExternalEndpointKind::Openai {
                e.model_id
                    .as_ref()
                    .map(|m| format!("external:{}/{}", e.id, m))
            } else {
                None
            };
            ExternalEndpointView {
                id: e.id,
                name: e.name,
                kind: e.kind,
                base_url: e.base_url,
                model_id: e.model_id,
                enabled: e.enabled,
                health_check_path: e.health_check_path,
                has_api_key,
                model,
            }
        })
        .collect()
}

#[tauri::command]
pub async fn list_external_endpoints(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ExternalEndpointView>, CommandError> {
    Ok(external_endpoint_views(state.inner()).await)
}

#[tauri::command]
pub async fn upsert_external_endpoint(
    state: State<'_, Arc<AppState>>,
    input: ExternalEndpointInput,
) -> Result<Vec<ExternalEndpointView>, CommandError> {
    upsert_external_endpoint_to_path(state.inner(), input, None)
        .await
        .map_err(CommandError::from)
}

pub(crate) async fn upsert_external_endpoint_to_path(
    state: &Arc<AppState>,
    input: ExternalEndpointInput,
    save_path: Option<&std::path::Path>,
) -> Result<Vec<ExternalEndpointView>, String> {
    let name = input.name.trim().to_string();
    let raw_url = input.base_url.trim().trim_end_matches('/').to_string();
    if name.is_empty() {
        return Err(invalid_external("name is required"));
    }
    if !is_valid_http_url(&raw_url) {
        return Err(invalid_external("base_url must be an http(s) URL with a host"));
    }
    let kind = input.kind.unwrap_or(ExternalEndpointKind::Openai);
    let model_id = input
        .model_id
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string);
    if kind == ExternalEndpointKind::Openai && model_id.is_none() {
        return Err(invalid_external("model_id is required for openai endpoints"));
    }
    let health_path = input
        .health_check_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            if p.starts_with("http://") || p.starts_with("https://") || p.starts_with('/') {
                p.to_string()
            } else {
                format!("/{p}")
            }
        });
    if let Some(path) = health_path.as_deref() {
        if path.starts_with("http://") || path.starts_with("https://") {
            if !is_valid_http_url(path) {
                return Err(invalid_external("health_check_path is not a valid URL"));
            }
        } else if path.contains(char::is_whitespace) {
            return Err(invalid_external("health_check_path must not contain whitespace"));
        }
    }
    let id = match input.id.as_deref() {
        Some(id) => slugify_external_id(id),
        None => slugify_external_id(&name),
    };
    let id = if id.is_empty() {
        return Err(invalid_external("id/name must contain letters or digits"));
    } else {
        id
    };

    let existing = state
        .config
        .read()
        .await
        .external_endpoints
        .iter()
        .find(|e| e.id == id)
        .cloned();
    if state
        .config
        .read()
        .await
        .external_endpoints
        .iter()
        .any(|e| e.id != id && e.name.eq_ignore_ascii_case(&name))
    {
        return Err(invalid_external("endpoint name must be unique"));
    }

    let key_ref = existing
        .as_ref()
        .and_then(|e| e.api_key_ref.clone())
        .unwrap_or_else(|| format!("external:{id}"));
    let mut api_key_ref = existing.as_ref().and_then(|e| e.api_key_ref.clone());
    if let Some(raw_key) = input.api_key.as_deref() {
        let trimmed = raw_key.trim();
        if trimmed.is_empty() {
            let _ = state.secrets.remove(&key_ref);
            let _ = state.secrets.remove_meta(&key_ref);
            api_key_ref = None;
        } else {
            state.secrets.set(&key_ref, trimmed)?;
            let _ = state
                .secrets
                .set_created_at(&key_ref, chrono::Utc::now().timestamp());
            api_key_ref = Some(key_ref.clone());
        }
    }

    let endpoint = ExternalEndpoint {
        id: id.clone(),
        name,
        kind,
        base_url: raw_url,
        model_id,
        api_key_ref,
        enabled: input.enabled.unwrap_or(true),
        health_check_path: health_path,
    };
    apply_config_change(
        state,
        &move |cfg| {
            if let Some(slot) = cfg.external_endpoints.iter_mut().find(|e| e.id == id) {
                *slot = endpoint.clone();
            } else {
                cfg.external_endpoints.push(endpoint.clone());
            }
            Ok(())
        },
        save_path,
    )
    .await?;
    Ok(external_endpoint_views(state).await)
}

#[tauri::command]
pub async fn delete_external_endpoint(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> Result<Vec<ExternalEndpointView>, CommandError> {
    delete_external_endpoint_to_path(state.inner(), &id, None)
        .await
        .map_err(CommandError::from)
}

pub(crate) async fn delete_external_endpoint_to_path(
    state: &Arc<AppState>,
    id: &str,
    save_path: Option<&std::path::Path>,
) -> Result<Vec<ExternalEndpointView>, String> {
    let endpoint = state
        .config
        .read()
        .await
        .external_endpoints
        .iter()
        .find(|e| e.id == id)
        .cloned();
    let Some(endpoint) = endpoint else {
        return Err(invalid_external("endpoint not found"));
    };
    let id_owned = id.to_string();
    apply_config_change(
        state,
        &move |cfg| {
            cfg.external_endpoints.retain(|e| e.id != id_owned);
            Ok(())
        },
        save_path,
    )
    .await?;
    if let Some(key_ref) = endpoint.api_key_ref.as_deref() {
        let _ = state.secrets.remove(key_ref);
        let _ = state.secrets.remove_meta(key_ref);
    }
    Ok(external_endpoint_views(state).await)
}

#[tauri::command]
pub async fn check_external_endpoint(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> Result<ExternalEndpointHealth, CommandError> {
    check_external_endpoint_inner(state.inner(), &id)
        .await
        .map_err(CommandError::from)
}

pub(crate) async fn check_external_endpoint_inner(
    state: &Arc<AppState>,
    id: &str,
) -> Result<ExternalEndpointHealth, String> {
    let endpoint = state
        .config
        .read()
        .await
        .external_endpoints
        .iter()
        .find(|e| e.id == id)
        .cloned()
        .ok_or_else(|| invalid_external("endpoint not found"))?;
    let url = api::external_health_url(&endpoint);
    let mut request = state
        .http_client
        .get(&url)
        .timeout(std::time::Duration::from_secs(5));
    let api_key = endpoint.api_key_ref
        .as_deref()
        .and_then(|r| state.secrets.get(r).ok().flatten());
    if let Some(key) = api_key.filter(|k| !k.trim().is_empty()) {
        request = request.header(reqwest::header::AUTHORIZATION, format!("Bearer {}", key.trim()));
    }
    match request.send().await {
        Ok(resp) => {
            let status = resp.status();
            Ok(ExternalEndpointHealth {
                ok: status.is_success(),
                status: Some(status.as_u16()),
                message: Some(format!("HTTP {}", status.as_u16())),
            })
        }
        Err(err) => Ok(ExternalEndpointHealth {
            ok: false,
            status: None,
            message: Some(if err.is_timeout() {
                "Request timed out".to_string()
            } else {
                "Endpoint unreachable".to_string()
            }),
        }),
    }
}

#[tauri::command]
pub async fn list_vm_files(
    state: State<'_, Arc<AppState>>,
    service: String,
    root: Option<String>,
    prefix: Option<String>,
) -> Result<crate::files::FileListDto, CommandError> {
    let svc = crate::files::parse_service(&service).map_err(CommandError::from)?;
    crate::files::list_vm_files(
        state.inner(),
        svc,
        root.as_deref().unwrap_or("workspace"),
        prefix.as_deref().unwrap_or(""),
    )
    .await
    .map_err(CommandError::from)
}

#[tauri::command]
pub fn list_local_files(dir: String) -> Result<crate::files::FileListDto, CommandError> {
    crate::files::list_local_files(&dir).map_err(CommandError::from)
}

#[tauri::command]
pub async fn list_drive_files(
    state: State<'_, Arc<AppState>>,
    path: Option<String>,
) -> Result<crate::files::FileListDto, CommandError> {
    crate::files::list_drive_files_arc(state.inner(), path.as_deref().unwrap_or(""))
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn start_file_transfer(
    state: State<'_, Arc<AppState>>,
    request: crate::files::TransferRequest,
) -> Result<crate::job_ledger::JobRecord, CommandError> {
    crate::files::spawn_transfer(state.inner(), request)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn cancel_file_transfer(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> Result<Option<crate::job_ledger::JobRecord>, CommandError> {
    Ok(crate::files::cancel_transfer(state.inner(), &job_id).await)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ConnectorStatus {
    pub backend: crate::config::ColabBackendKind,
    pub runtime_url: Option<String>,
    pub notebook_url: Option<String>,
    pub client_id: Option<String>,
    pub account_sub: Option<String>,
    pub jwks_url: Option<String>,
    pub connector_sha256: String,
    pub token_configured: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ConnectorNotebookInfo {
    pub path: String,
    pub sha256: String,
    pub connector_sha256: String,
}

fn connector_status_now(state: &Arc<AppState>, token_configured: bool) -> ConnectorStatus {
    let cfg = state
        .config
        .try_read()
        .map(|c| c.clone())
        .unwrap_or_default();
    ConnectorStatus {
        backend: cfg.backend,
        runtime_url: cfg.connector_runtime_url,
        notebook_url: cfg.connector_notebook_url,
        client_id: cfg.connector_client_id,
        account_sub: cfg.connector_account_sub,
        jwks_url: cfg
            .connector_jwks_url
            .or_else(|| Some(crate::colab::connector::token::DEFAULT_JWKS_URL.to_string())),
        connector_sha256: crate::colab::connector::notebook::connector_source_sha256(),
        token_configured,
    }
}

#[tauri::command]
pub async fn get_connector_status(
    state: State<'_, Arc<AppState>>,
) -> Result<ConnectorStatus, CommandError> {
    let st = state.inner();
    let token_configured = st
        .secrets
        .get(crate::colab::connector::CONNECTOR_TOKEN_SECRET)
        .ok()
        .flatten()
        .is_some_and(|t| !t.trim().is_empty());
    Ok(connector_status_now(st, token_configured))
}

#[tauri::command]
pub async fn export_connector_notebook(
    state: State<'_, Arc<AppState>>,
) -> Result<ConnectorNotebookInfo, CommandError> {
    let nb = crate::colab::connector::notebook::build_notebook();
    let path = crate::config::AppConfig::app_config_dir()
        .join("connector")
        .join("colab_connector.ipynb");
    let json = serde_json::to_string_pretty(&nb.notebook)
        .map_err(|e| CommandError::from(format!("Failed to serialize notebook: {e}")))?;
    crate::config::write_file_atomic(&path, json.as_bytes())
        .map_err(CommandError::from)?;
    let _ = state;
    Ok(ConnectorNotebookInfo {
        path: path.to_string_lossy().to_string(),
        sha256: nb.sha256,
        connector_sha256: crate::colab::connector::notebook::connector_source_sha256(),
    })
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ConnectorVerification {
    pub ok: bool,
    pub connector_sha256: String,
    pub sessions: Vec<crate::colab::progress::LiveSessionInfo>,
}

pub(crate) async fn verify_connector_connection_inner(
    state: &Arc<AppState>,
) -> Result<ConnectorVerification, String> {
    let client = crate::colab::connector::ConnectorClient::connect(state).await?;
    let health = client.health().await?;
    let sessions = client.list_sessions().await?;
    Ok(ConnectorVerification {
        ok: true,
        connector_sha256: health
            .get("connector_sha")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        sessions,
    })
}

#[tauri::command]
pub async fn verify_connector_connection(
    state: State<'_, Arc<AppState>>,
) -> Result<ConnectorVerification, CommandError> {
    verify_connector_connection_inner(state.inner())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn set_connector_id_token(
    state: State<'_, Arc<AppState>>,
    token: String,
) -> Result<ConnectorStatus, CommandError> {
    let st = state.inner();
    let trimmed = token.trim();
    if trimmed.is_empty() {
        st.secrets
            .remove(crate::colab::connector::CONNECTOR_TOKEN_SECRET)
            .map_err(CommandError::from)?;
        return Ok(connector_status_now(st, false));
    }
    st.secrets
        .set(crate::colab::connector::CONNECTOR_TOKEN_SECRET, trimmed)
        .map_err(CommandError::from)?;
    Ok(connector_status_now(st, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_patch_stores_the_gpu_remembered_per_model() {
        let mut cfg = AppConfig::default();
        let patch = serde_json::json!({
            "services": { "qwen_vl": { "model_gpus": {
                "qwen38-27b": { "gpu": "H100", "high_mem": false },
                "small": { "gpu": "T4", "high_mem": true }
            } } }
        });
        apply_config_patch(&mut cfg, patch.as_object().unwrap()).unwrap();
        let svc = &cfg.services[&ServiceId::QwenVl];
        assert_eq!(svc.model_gpus["qwen38-27b"].gpu, crate::config::GpuType::H100);
        assert!(svc.model_gpus["small"].high_mem);
        // Memory only: the GPU a start uses is untouched.
        assert_eq!(svc.gpu, ServiceConfig::default_for(ServiceId::QwenVl).gpu);
        // A config written before this field existed still loads.
        let mut old = serde_json::to_value(&cfg).unwrap();
        old["services"]["qwen_vl"].as_object_mut().unwrap().remove("model_gpus");
        let loaded: AppConfig = serde_json::from_value(old).unwrap();
        assert!(loaded.services[&ServiceId::QwenVl].model_gpus.is_empty());
    }

    #[tokio::test]
    async fn save_config_drive_toggle_updates_and_cancels_pending_auth() {
        let cfg = AppConfig {
            use_drive_cache: true,
            drive_cache_path: "/content/drive/MyDrive/initial".to_string(),
            ..Default::default()
        };
        let state = AppState::new(cfg.clone());

        let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
        state.register_pending_drive_auth(None, tx).await;
        state
            .set_drive_state(
                DriveStatus::AuthRequired,
                Some("https://accounts.google.com/o/oauth2/auth?x=1".to_string()),
                None,
                None,
            )
            .await;

        // Disabling Drive cache cancels pending auth and resets state to Disabled
        let mut disabled_cfg = cfg.clone();
        disabled_cfg.use_drive_cache = false;
        disabled_cfg.drive_cache_path = "/content/drive/MyDrive/updated".to_string();
        apply_drive_config_transition(&state, true, &cfg.drive_cache_path, &disabled_cfg).await;

        assert!(!rx.await.unwrap());
        let snap = state.get_drive_state().await;
        assert_eq!(snap.drive_status, DriveStatus::Disabled);
        assert_eq!(snap.drive_auth_url, None);
        assert_eq!(snap.drive_error, None);
        assert_eq!(snap.drive_cache_path, "/content/drive/MyDrive/updated");

        // Re-enabling Drive cache with a new cache path sets Configured until mounted and updates path
        let mut enabled_cfg = disabled_cfg.clone();
        enabled_cfg.use_drive_cache = true;
        enabled_cfg.drive_cache_path = "/content/drive/MyDrive/re-enabled".to_string();
        apply_drive_config_transition(&state, false, &disabled_cfg.drive_cache_path, &enabled_cfg)
            .await;
        let snap2 = state.get_drive_state().await;
        assert_eq!(snap2.drive_status, DriveStatus::Configured);
        assert_eq!(snap2.drive_cache_path, "/content/drive/MyDrive/re-enabled");

        // Error state with path change clears Error -> Configured
        state
            .set_drive_state(DriveStatus::Error, None, Some("boom".into()), None)
            .await;
        let mut recovered_cfg = enabled_cfg.clone();
        recovered_cfg.drive_cache_path = "/content/drive/MyDrive/recovered".to_string();
        apply_drive_config_transition(&state, true, &enabled_cfg.drive_cache_path, &recovered_cfg)
            .await;
        let snap_recovered = state.get_drive_state().await;
        assert_eq!(snap_recovered.drive_status, DriveStatus::Configured);
        assert_eq!(snap_recovered.drive_error, None);
        assert_eq!(
            snap_recovered.drive_cache_path,
            "/content/drive/MyDrive/recovered"
        );

        // Updating cache path while Mounted preserves Mounted status and updates path
        state
            .set_drive_state(DriveStatus::Mounted, None, None, None)
            .await;
        let mut moved_cfg = recovered_cfg.clone();
        moved_cfg.drive_cache_path = "/content/drive/MyDrive/moved".to_string();
        apply_drive_config_transition(&state, true, &recovered_cfg.drive_cache_path, &moved_cfg)
            .await;
        let snap3 = state.get_drive_state().await;
        assert_eq!(snap3.drive_status, DriveStatus::Mounted);
        assert_eq!(snap3.drive_cache_path, "/content/drive/MyDrive/moved");
    }

    #[tokio::test]
    async fn dismiss_onboarding_persists_true_and_false() {
        let tmp = std::env::temp_dir().join(format!(
            "colab-dashboard-cmd-onboarding-{}.json",
            uuid::Uuid::new_v4()
        ));
        let state = AppState::new(AppConfig::default());
        assert!(!state.config.read().await.onboarding_dismissed);

        let saved_true = set_onboarding_dismissed_to_path(&state, true, Some(&tmp))
            .await
            .unwrap();
        assert!(saved_true.onboarding_dismissed);
        assert!(AppConfig::load_from_path(&tmp).onboarding_dismissed);

        let saved_false = set_onboarding_dismissed_to_path(&state, false, Some(&tmp))
            .await
            .unwrap();
        assert!(!saved_false.onboarding_dismissed);
        assert!(!AppConfig::load_from_path(&tmp).onboarding_dismissed);

        let _ = std::fs::remove_file(&tmp);
    }

    fn temp_config_path(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "colab-dashboard-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        let path = dir.join("config.json");
        (dir, path)
    }

    fn sample_custom_model() -> ModelEntry {
        serde_json::from_value(serde_json::json!({
            "id": "mcp-added", "service": "qwen_vl", "name": "MCP model",
            "description_en": "added by the MCP add-model tool",
            "hf_repo": "org/mcp-added", "recommended_gpu": "T4"
        }))
        .unwrap()
    }

    fn patch(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        match value {
            serde_json::Value::Object(map) => map,
            _ => panic!("patch must be an object"),
        }
    }

    /// The UI holds a copy of the config, then the MCP add-model tool and tour progress change
    /// the backend's config, then the user saves an unrelated setting from the stale copy. The
    /// save must not drop what was added meanwhile.
    #[tokio::test]
    async fn settings_save_from_stale_ui_copy_keeps_fields_changed_meanwhile() {
        let (dir, path) = temp_config_path("cfg-stale-ui");
        let state = AppState::new(AppConfig::default());
        let ui_copy = state.config.read().await.clone();

        state
            .mutate_config(Some(&path), |cfg| {
                cfg.custom_models.push(sample_custom_model());
                cfg.completed_tour_sections.push("dashboard".to_string());
                cfg.tutorial_completed = true;
                Ok(())
            })
            .await
            .unwrap();

        // The settings page changes only the language, starting from its stale copy.
        let mut edited = ui_copy.clone();
        edited.language = "en".to_string();
        let ui_patch = patch(serde_json::json!({ "language": edited.language }));
        let saved = update_config_to_path(&state, &ui_patch, Some(&path))
            .await
            .unwrap();

        let on_disk = AppConfig::load_from_path(&path);
        for (label, cfg) in [
            ("returned", &saved),
            ("memory", &state.config.read().await.clone()),
            ("disk", &on_disk),
        ] {
            assert_eq!(cfg.language, "en", "{label}: patched field not applied");
            assert_eq!(
                cfg.custom_models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
                vec!["mcp-added"],
                "{label}: custom model added meanwhile was lost"
            );
            assert_eq!(cfg.completed_tour_sections, vec!["dashboard".to_string()], "{label}");
            assert!(cfg.tutorial_completed, "{label}: tour progress was lost");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_blender_models_are_rejected_with_stable_code() {
        let mut model = sample_custom_model();
        assert!(validate_custom_model(&model).is_ok());
        model.service = ServiceId::Blender;
        model.hf_repo = "blender/9.9.9".to_string();
        let err = validate_custom_model(&model).unwrap_err();
        assert_eq!(
            crate::errors::ErrorCode::classify(&err),
            crate::errors::ErrorCode::BlenderModelNotAllowed,
            "{err}"
        );
        model.service = ServiceId::QwenVl;
        model.id = "  ".to_string();
        assert_eq!(
            validate_custom_model(&model).unwrap_err(),
            crate::errors::MODEL_INVALID_MESSAGE
        );
    }

    #[test]
    fn custom_drive_model_normalization_and_format_validation() {
        let mut model = sample_custom_model();
        model.source = ModelSource::GoogleDrive;
        model.hf_repo = String::new();
        model.drive_path = Some("models/my-qwen/".to_string());
        model.model_format = Some("transformers_safetensors".to_string());
        model.requires_hf_token = true;

        normalize_custom_model(&mut model).unwrap();
        assert_eq!(model.source, ModelSource::GoogleDrive);
        assert_eq!(
            model.drive_path.as_deref(),
            Some("/content/drive/MyDrive/models/my-qwen")
        );
        assert_eq!(model.hf_repo, "drive:models/my-qwen");
        assert!(!model.requires_hf_token);
        assert!(model.is_custom);

        // Wrong format for service is rejected.
        model.model_format = Some("piper_onnx".to_string());
        assert!(validate_custom_model(&model).is_err());

        // Traversal in Drive path is rejected.
        model.model_format = Some("transformers_safetensors".to_string());
        model.drive_path = Some("/content/drive/MyDrive/models/../../etc".to_string());
        assert!(validate_custom_model(&model).is_err());
    }

    /// `mount_drive` is a new optional service field: `update_config` only accepts fields
    /// present in the serialized defaults, so it must serialize even when `None`.
    #[tokio::test]
    async fn update_config_accepts_blender_mount_drive_patch() {
        let (dir, path) = temp_config_path("cfg-patch-mount-drive");
        let key = crate::config::ensure_blender_api_key(&dir).unwrap();
        let key_file = dir.join(crate::config::BLENDER_API_KEY_FILE);
        let state = AppState::new_with_blender_key(AppConfig::default(), key.clone());
        let saved = update_config_to_path(
            &state,
            &patch(serde_json::json!({ "services": { "blender": { "mount_drive": true } } })),
            Some(&path),
        )
        .await
        .expect("mount_drive patch must be accepted");
        assert_eq!(saved.services[&ServiceId::Blender].mount_drive, Some(true));
        assert_eq!(saved.services[&ServiceId::Blender].retry_gpus, vec![GpuType::T4]);
        let saved = update_config_to_path(
            &state,
            &patch(serde_json::json!({ "services": { "blender": { "mount_drive": null } } })),
            Some(&path),
        )
        .await
        .unwrap();
        assert_eq!(saved.services[&ServiceId::Blender].mount_drive, None);
        assert_eq!(
            AppConfig::load_from_path(&path).services[&ServiceId::Blender].mount_drive,
            None
        );
        // The Blender key lives in its own file: config writes neither carry nor touch it.
        assert!(!serde_json::to_string(&saved).unwrap().contains(&key));
        assert!(!std::fs::read_to_string(&path).unwrap().contains(&key));
        assert_eq!(std::fs::read_to_string(&key_file).unwrap(), key);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Settings page saves the own Google OAuth client of the Drive login as a patch: the
    /// fields must be accepted, trimmed, stored 0600 and cleared again by `null`.
    #[tokio::test]
    async fn update_config_accepts_and_clears_the_drive_oauth_client() {
        let (dir, path) = temp_config_path("cfg-patch-drive-client");
        let state = AppState::new(AppConfig::default());
        let saved = update_config_to_path(
            &state,
            &patch(serde_json::json!({
                "drive_client_id": " fixture-client-id.apps.example ",
                "drive_client_secret": "fixture-client-secret-value\n",
            })),
            Some(&path),
        )
        .await
        .expect("drive client patch must be accepted");
        assert_eq!(saved.drive_client_id.as_deref(), Some("fixture-client-id.apps.example"));
        assert_eq!(saved.drive_client_secret.as_deref(), Some("fixture-client-secret-value"));
        let on_disk = AppConfig::load_from_path(&path);
        assert_eq!(on_disk.drive_client_secret.as_deref(), Some("fixture-client-secret-value"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "the config holds a secret");
        }
        let saved = update_config_to_path(
            &state,
            &patch(serde_json::json!({ "drive_client_id": null, "drive_client_secret": "  " })),
            Some(&path),
        )
        .await
        .unwrap();
        assert_eq!((saved.drive_client_id, saved.drive_client_secret), (None, None));
        let on_disk = AppConfig::load_from_path(&path);
        assert_eq!((on_disk.drive_client_id, on_disk.drive_client_secret), (None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn update_config_merges_services_per_field_and_clears_nulls() {
        let (dir, path) = temp_config_path("cfg-patch-fields");
        let mut initial = AppConfig {
            api_key: Some("sk-colab-old".to_string()),
            daily_cu_limit: Some(10.0),
            hf_token: Some("hf_keep".to_string()),
            ..Default::default()
        };
        initial
            .unknown_fields
            .insert("future_setting".to_string(), serde_json::json!(42));
        let state = AppState::new(initial.clone());
        // Another writer changes Flux's idle timeout after the UI loaded.
        state
            .mutate_config(Some(&path), |cfg| {
                cfg.services.get_mut(&ServiceId::Flux).unwrap().idle_timeout_minutes = 99;
                Ok(())
            })
            .await
            .unwrap();

        let saved = update_config_to_path(
            &state,
            &patch(serde_json::json!({
                "api_key": null,
                "daily_cu_limit": null,
                "services": { "flux": { "gpu": "L4" } }
            })),
            Some(&path),
        )
        .await
        .unwrap();

        assert_eq!(saved.api_key, None);
        assert_eq!(saved.daily_cu_limit, None);
        assert_eq!(saved.hf_token.as_deref(), Some("hf_keep"));
        let flux = &saved.services[&ServiceId::Flux];
        assert_eq!(flux.gpu, GpuType::L4);
        assert_eq!(flux.idle_timeout_minutes, 99, "unpatched service field was reset");
        assert_eq!(
            flux.selected_model_id,
            initial.services[&ServiceId::Flux].selected_model_id
        );
        assert_eq!(
            serde_json::to_value(&saved.services[&ServiceId::QwenVl]).unwrap(),
            serde_json::to_value(&initial.services[&ServiceId::QwenVl]).unwrap()
        );
        assert_eq!(saved.unknown_fields.get("future_setting"), Some(&serde_json::json!(42)));
        let on_disk = AppConfig::load_from_path(&path);
        assert_eq!(on_disk.api_key, None);
        assert_eq!(on_disk.services[&ServiceId::Flux].gpu, GpuType::L4);
        assert_eq!(on_disk.services[&ServiceId::Flux].idle_timeout_minutes, 99);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn legacy_full_replace_still_replaces_and_normalizes() {
        let (dir, path) = temp_config_path("cfg-legacy-replace");
        let state = AppState::new(AppConfig::default());
        let replacement = AppConfig {
            language: "en".to_string(),
            api_key: Some("  ".to_string()),
            custom_models: vec![sample_custom_model()],
            ..Default::default()
        };
        let saved = apply_config_change(
            &state,
            &|cfg| {
                *cfg = replacement.clone();
                Ok(())
            },
            Some(&path),
        )
        .await
        .unwrap();
        assert_eq!(saved.language, "en");
        assert_eq!(saved.api_key, None, "replacement was not normalized");
        assert_eq!(saved.custom_models.len(), 1);
        assert_eq!(AppConfig::load_from_path(&path).language, "en");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn update_config_applies_drive_and_runtime_port_side_effects() {
        let (dir, path) = temp_config_path("cfg-patch-side-effects");
        let state = AppState::new(AppConfig {
            use_drive_cache: true,
            ..Default::default()
        });
        let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
        state.register_pending_drive_auth(None, tx).await;
        state
            .set_drive_state(DriveStatus::AuthRequired, Some("https://x".into()), None, None)
            .await;

        update_config_to_path(
            &state,
            &patch(serde_json::json!({
                "use_drive_cache": false,
                "services": { "flux": { "local_port": 17862 } }
            })),
            Some(&path),
        )
        .await
        .unwrap();

        assert!(!rx.await.unwrap(), "pending Drive auth was not cancelled");
        assert_eq!(state.get_drive_state().await.drive_status, DriveStatus::Disabled);
        assert_eq!(
            state.services.read().await[&ServiceId::Flux].local_port,
            17862
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn update_config_rejects_invalid_patches_without_changing_anything() {
        let (dir, path) = temp_config_path("cfg-patch-invalid");
        let state = AppState::new(AppConfig::default());
        let before = state.config.read().await.clone();
        for bad in [
            serde_json::json!({ "language": "en", "not_a_setting": true }),
            serde_json::json!({ "services": { "nope": { "gpu": "L4" } } }),
            serde_json::json!({ "services": { "flux": { "gpu": "L4", "typo": 1 } } }),
            serde_json::json!({ "services": { "flux": { "gpu": "NOT_A_GPU" } } }),
            serde_json::json!({ "services": [] }),
            serde_json::json!({ "api_port": "not a number" }),
        ] {
            let err = update_config_to_path(&state, &patch(bad.clone()), Some(&path)).await;
            assert!(err.is_err(), "patch {bad} should be rejected");
        }
        assert_eq!(
            serde_json::to_value(&*state.config.read().await).unwrap(),
            serde_json::to_value(&before).unwrap()
        );
        assert!(!path.exists(), "a rejected patch must not write the config file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn update_config_normalizes_the_merged_config() {
        let (dir, path) = temp_config_path("cfg-patch-normalize");
        let state = AppState::new(AppConfig::default());
        let saved = update_config_to_path(
            &state,
            &patch(serde_json::json!({ "api_key": "   ", "language": "xx" })),
            Some(&path),
        )
        .await
        .unwrap();
        assert_eq!(saved.api_key, None);
        assert_eq!(saved.language, "tr");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn concurrent_config_mutations_never_lose_updates_on_disk() {
        let dir =
            std::env::temp_dir().join(format!("colab-dashboard-cfg-race-{}", uuid::Uuid::new_v4()));
        let path = dir.join("config.json");
        let state = AppState::new(AppConfig::default());
        let mut tasks = Vec::new();
        for i in 0..20 {
            let state = Arc::clone(&state);
            let path = path.clone();
            tasks.push(tokio::spawn(async move {
                state
                    .mutate_config(Some(&path), |cfg| {
                        let m: ModelEntry = serde_json::from_value(serde_json::json!({
                            "id": format!("m{i}"), "service": "qwen_vl", "name": "n", "description_en": "x".repeat(2000),
                            "hf_repo": format!("org/m{i}"), "recommended_gpu": "T4"
                        }))
                        .unwrap();
                        cfg.custom_models.push(m);
                        Ok(())
                    })
                    .await
                    .unwrap();
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        let mem = state.config.read().await.custom_models.len();
        let disk = AppConfig::load_from_path(&path).custom_models.len();
        assert_eq!(mem, 20);
        assert_eq!(disk, 20, "disk lost updates that memory has");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn api_key_rotation_scoping_and_status_never_persist_secret_values() {
        let (dir, path) = temp_config_path("api-keys");
        let state = AppState::new_with_secrets_dir(
            AppConfig {
                api_key: Some("sk-colab-legacy-router".to_string()),
                ..Default::default()
            },
            &dir,
        );

        let status = collect_api_keys_status(&state).await;
        assert_eq!(status.backend, crate::secrets::SecretsBackend::File);
        assert!(!status.keyring_available);
        assert!(status.service_keys_enabled);
        assert!(status.legacy.configured);
        assert_eq!(status.legacy.masked.as_deref(), Some("sk-col…uter"));
        assert_eq!(status.legacy.fingerprint.as_deref().map(str::len), Some(12));
        assert!(!status.services["qwen_vl"].configured);
        assert!(!status.services["flux"].configured);

        // Rotate one service key: cached, stored, status masked, old value replaced.
        let rotated = rotate_service_api_key_inner(&state, "flux").await.unwrap();
        assert!(rotated.key.starts_with("sk-colab-flux-"));
        assert_eq!(
            state.service_api_keys.read().await.get(&ServiceId::Flux).map(String::as_str),
            Some(rotated.key.as_str())
        );
        let status = collect_api_keys_status(&state).await;
        assert!(status.services["flux"].configured);
        let masked = status.services["flux"].masked.clone().unwrap();
        assert!(masked.contains('…') && masked.len() < rotated.key.len());
        assert_eq!(
            status.services["flux"].fingerprint,
            rotated.info.fingerprint
        );

        let rotated2 = rotate_service_api_key_inner(&state, "flux").await.unwrap();
        assert_ne!(rotated2.key, rotated.key);
        assert_eq!(
            state
                .secrets
                .get(&crate::secrets::service_key_ref(ServiceId::Flux))
                .unwrap()
                .as_deref(),
            Some(rotated2.key.as_str())
        );

        // Blender and unknown services are rejected.
        assert!(rotate_service_api_key_inner(&state, "blender").await.is_err());
        assert!(rotate_service_api_key_inner(&state, "nope").await.is_err());

        // Persisting config strips every secret from config.json and keeps the store private.
        set_service_api_keys_enabled_to_path(&state, true, Some(&path))
            .await
            .unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("sk-colab-legacy-router"), "{raw}");
        assert!(!raw.contains(&rotated2.key), "{raw}");
        assert!(raw.contains("service_api_keys"));
        let stored = std::fs::read_to_string(dir.join(crate::secrets::SECRETS_FILE)).unwrap();
        assert!(stored.contains("sk-colab-legacy-router"));
        assert!(stored.contains(&rotated2.key));

        // Router key rotation: new key persisted in the store, old key gone from config.
        let new_router = rotate_router_api_key_to_path(&state, Some(&path))
            .await
            .unwrap();
        assert_ne!(new_router.key, "sk-colab-legacy-router");
        assert!(new_router.key.starts_with("sk-colab-"));
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains(&new_router.key), "{raw}");
        assert_eq!(
            AppConfig::load_from_path(&path).api_key.as_deref(),
            Some(new_router.key.as_str())
        );

        // Revoking removes the key from the store and the in-memory cache.
        let status = revoke_service_api_key_inner(&state, "flux").await.unwrap();
        assert!(!status.services["flux"].configured);
        assert!(state
            .secrets
            .get(&crate::secrets::service_key_ref(ServiceId::Flux))
            .unwrap()
            .is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn external_endpoint_crud_keeps_api_keys_in_the_store_not_config() {
        let (dir, path) = temp_config_path("external-endpoints");
        let state = AppState::new_with_secrets_dir(
            AppConfig {
                api_key: Some("router-key-for-test".to_string()),
                ..Default::default()
            },
            &dir,
        );
        let input = ExternalEndpointInput {
            id: None,
            name: "Local vLLM".to_string(),
            kind: Some(ExternalEndpointKind::Openai),
            base_url: "http://127.0.0.1:9/v1/".to_string(),
            model_id: Some("llama-3".to_string()),
            enabled: None,
            health_check_path: None,
            api_key: Some("external-secret-key".to_string()),
        };
        let views = upsert_external_endpoint_to_path(&state, input, Some(&path))
            .await
            .unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].id, "local-vllm");
        assert_eq!(views[0].base_url, "http://127.0.0.1:9/v1");
        assert!(views[0].has_api_key);
        assert_eq!(views[0].model.as_deref(), Some("external:local-vllm/llama-3"));

        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("external-secret-key"), "{raw}");
        assert!(raw.contains("external:local-vllm"));
        let secrets_raw = std::fs::read_to_string(dir.join(crate::secrets::SECRETS_FILE)).unwrap();
        assert!(secrets_raw.contains("external-secret-key"));

        // Duplicate name under a different id, invalid URL and missing model are rejected.
        let dup = ExternalEndpointInput {
            id: Some("other".to_string()),
            name: "Local vLLM".to_string(),
            kind: Some(ExternalEndpointKind::Openai),
            base_url: "http://127.0.0.1:9/v1".to_string(),
            model_id: Some("m".to_string()),
            enabled: None,
            health_check_path: None,
            api_key: None,
        };
        assert!(upsert_external_endpoint_to_path(&state, dup, Some(&path))
            .await
            .unwrap_err()
            .starts_with(crate::errors::EXTERNAL_ENDPOINT_INVALID_PREFIX));
        let bad_url = ExternalEndpointInput {
            id: Some("bad".to_string()),
            name: "Bad".to_string(),
            kind: Some(ExternalEndpointKind::Comfyui),
            base_url: "ftp://127.0.0.1".to_string(),
            model_id: None,
            enabled: None,
            health_check_path: None,
            api_key: None,
        };
        assert!(upsert_external_endpoint_to_path(&state, bad_url, Some(&path))
            .await
            .unwrap_err()
            .starts_with(crate::errors::EXTERNAL_ENDPOINT_INVALID_PREFIX));
        let no_model = ExternalEndpointInput {
            id: Some("nomodel".to_string()),
            name: "No model".to_string(),
            kind: Some(ExternalEndpointKind::Openai),
            base_url: "http://127.0.0.1:9".to_string(),
            model_id: None,
            enabled: None,
            health_check_path: None,
            api_key: None,
        };
        assert!(upsert_external_endpoint_to_path(&state, no_model, Some(&path))
            .await
            .unwrap_err()
            .starts_with(crate::errors::EXTERNAL_ENDPOINT_INVALID_PREFIX));

        // Health check on a closed port reports failure without touching config.
        let health = check_external_endpoint_inner(&state, "local-vllm").await.unwrap();
        assert!(!health.ok);
        assert!(health.status.is_none());

        // Clearing the key removes it from the store; deleting removes the endpoint.
        let clear = ExternalEndpointInput {
            id: Some("local-vllm".to_string()),
            name: "Local vLLM".to_string(),
            kind: Some(ExternalEndpointKind::Openai),
            base_url: "http://127.0.0.1:9/v1".to_string(),
            model_id: Some("llama-3".to_string()),
            enabled: Some(true),
            health_check_path: None,
            api_key: Some("".to_string()),
        };
        let views = upsert_external_endpoint_to_path(&state, clear, Some(&path))
            .await
            .unwrap();
        assert!(!views[0].has_api_key);
        assert!(state
            .secrets
            .get("external:local-vllm")
            .unwrap()
            .is_none());

        let views = delete_external_endpoint_to_path(&state, "local-vllm", Some(&path))
            .await
            .unwrap();
        assert!(views.is_empty());
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("local-vllm"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ---- Blender skill and CLI shortcut installer (see skills.rs) ----

fn skills_roots() -> Result<crate::skills::Roots, CommandError> {
    crate::skills::Roots::from_env()
        .map_err(|e| CommandError::from(format!("{}: {e}", crate::errors::SKILL_INSTALL_FAILED_PREFIX)))
}

#[tauri::command]
pub async fn get_blender_skill_targets(
    custom_path: Option<String>,
) -> Result<Vec<crate::skills::SkillTargetStatus>, CommandError> {
    tokio::task::spawn_blocking(move || {
        let roots = skills_roots()?;
        Ok(crate::skills::skill_targets(&roots, custom_path.as_deref()))
    })
    .await
    .map_err(|e| CommandError::from(format!("{}: {e}", crate::errors::SKILL_INSTALL_FAILED_PREFIX)))?
}

#[tauri::command]
pub async fn install_blender_skill(
    target: String,
    custom_path: Option<String>,
    overwrite_modified: bool,
) -> Result<crate::skills::SkillInstallResult, CommandError> {
    tokio::task::spawn_blocking(move || {
        let roots = skills_roots()?;
        crate::skills::install_skill(&roots, &target, custom_path.as_deref(), overwrite_modified)
            .map_err(CommandError::from)
    })
    .await
    .map_err(|e| CommandError::from(format!("{}: {e}", crate::errors::SKILL_INSTALL_FAILED_PREFIX)))?
}

#[tauri::command]
pub async fn get_cli_shim_status() -> Result<crate::skills::CliShimStatus, CommandError> {
    tokio::task::spawn_blocking(move || {
        let roots = crate::skills::Roots::from_env().map_err(|e| {
            CommandError::from(format!("{}: {e}", crate::errors::CLI_SHIM_INSTALL_FAILED_PREFIX))
        })?;
        Ok(crate::skills::shim_status(&roots))
    })
    .await
    .map_err(|e| CommandError::from(format!("{}: {e}", crate::errors::CLI_SHIM_INSTALL_FAILED_PREFIX)))?
}

#[tauri::command]
pub async fn install_cli_shim() -> Result<crate::skills::CliShimStatus, CommandError> {
    tokio::task::spawn_blocking(move || {
        let roots = crate::skills::Roots::from_env().map_err(|e| {
            CommandError::from(format!("{}: {e}", crate::errors::CLI_SHIM_INSTALL_FAILED_PREFIX))
        })?;
        crate::skills::install_shim(&roots).map_err(CommandError::from)
    })
    .await
    .map_err(|e| CommandError::from(format!("{}: {e}", crate::errors::CLI_SHIM_INSTALL_FAILED_PREFIX)))?
}

// ---- Audio playback capability probe & native fallback (see audio_playback.rs) ----

#[tauri::command]
pub async fn get_audio_playback_capabilities(
) -> Result<crate::audio_playback::AudioPlaybackCapabilities, CommandError> {
    tokio::task::spawn_blocking(crate::audio_playback::detect_audio_playback_capabilities)
        .await
        .map_err(|e| CommandError::from(format!("Audio capability check failed: {e}")))
}

#[tauri::command]
pub async fn play_audio_clip(audio_b64: String, format: String) -> Result<(), CommandError> {
    crate::audio_playback::play_audio_clip(audio_b64, format)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn stop_audio_clip() -> Result<(), CommandError> {
    crate::audio_playback::stop_active_playback();
    Ok(())
}

#[tauri::command]
pub async fn drive_cache_inventory(
    state: State<'_, Arc<AppState>>,
) -> Result<colab::drive_inventory::Inventory, CommandError> {
    colab::drive_inventory::inventory(&state).await.map_err(CommandError::from)
}

#[tauri::command]
pub async fn trash_drive_cache_repo(
    state: State<'_, Arc<AppState>>,
    slug: String,
    scope: String,
) -> Result<(), CommandError> {
    colab::drive_inventory::trash(&state, &slug, &scope).await.map_err(CommandError::from)
}

#[tauri::command]
pub fn confirm_tray_quit(app: tauri::AppHandle) {
    app.exit(0);
}
