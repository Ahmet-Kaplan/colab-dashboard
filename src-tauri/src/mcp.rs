use crate::colab;
use crate::config::{AppConfig, GpuType, ModelEntry, ServiceId};
use crate::state::{AppState, LogLevel, McpCallRecord, McpCallStatus, ServiceStatus};
use base64::Engine;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

const PROTOCOL_LATEST: &str = "2025-03-26";
const PROTOCOL_COMPAT: &str = "2024-11-05";
const APPROVAL_TIMEOUT_SECS: u64 = 120;
/// Upstream timeout for LLM chat and image generation calls made by MCP tools.
const MCP_GENERATION_TIMEOUT: Duration = Duration::from_secs(300);
/// Upstream timeout for text-to-speech calls made by MCP tools.
const MCP_TTS_TIMEOUT: Duration = Duration::from_secs(180);
/// Matches `MAX_REFERENCE_IMAGES` in `colab-workers/flux_server.py`.
const MAX_REFERENCE_IMAGES: usize = 4;
/// Matches `MAX_REFERENCE_IMAGE_BYTES` (10 MiB decoded) in `colab-workers/flux_server.py`.
const MAX_REFERENCE_IMAGE_BYTES: usize = 10 * 1024 * 1024;
/// Bounded queue depth between stdin reader thread and Tokio runtime in `--mcp` stdio mode.
const STDIO_BRIDGE_CHANNEL_CAP: usize = 32;
/// Maximum number of concurrent in-flight HTTP forwards in `--mcp` stdio mode.
const MAX_STDIO_IN_FLIGHT: usize = 16;

#[derive(Debug, Clone, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: Option<String>,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl JsonRpcResponse {
    pub fn ok(id: Option<Value>, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Option<Value>, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }
}

fn is_billable_or_action_tool(name: &str) -> bool {
    matches!(
        name,
        "colab_start_service"
            | "colab_stop_service"
            | "colab_kill_all"
            | "colab_chat"
            | "colab_generate_image"
            | "colab_generate_speech"
            | "colab_add_model"
    )
}

pub fn mcp_tool_definitions() -> Value {
    // Generated from the Rust enums so a new service or GPU can never be missing from the schema.
    let services: Vec<&str> = ServiceId::all().iter().map(ServiceId::as_str).collect();
    let custom_model_services: Vec<&str> = ServiceId::all()
        .iter()
        .filter(|s| s.accepts_custom_models())
        .map(ServiceId::as_str)
        .collect();
    let gpus: Vec<&str> = GpuType::all().iter().map(GpuType::as_cli_arg).collect();
    let service_list = services
        .iter()
        .map(|s| format!("`{s}`"))
        .collect::<Vec<_>>()
        .join(", ");
    json!([
        {
            "name": "colab_status",
            "description": "Get live Colab service states, boot progress, active VMs, CU balance, and hourly burn rate.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "refresh_usage": { "type": "boolean", "description": "If true, runs `colab usage` before returning." }
                }
            }
        },
        {
            "name": "colab_list_models",
            "description": "List all catalog and custom Hugging Face models, optionally filtered by service.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "service": { "type": "string", "enum": services }
                }
            }
        },
        {
            "name": "colab_add_model",
            "description": "Register a custom Hugging Face model into the Colab Dashboard catalog.",
            "inputSchema": {
                "type": "object",
                "required": ["id", "service", "name", "hf_repo", "recommended_gpu"],
                "properties": {
                    "id": { "type": "string" },
                    "service": { "type": "string", "enum": custom_model_services },
                    "name": { "type": "string" },
                    "hf_repo": { "type": "string" },
                    "recommended_gpu": { "type": "string", "enum": gpus },
                    "vram_gb": { "type": "number" },
                    "supports_vision": { "type": "boolean" },
                    "supports_voice_clone": { "type": "boolean" },
                    "default_voice": { "type": "string" },
                    "default_language": { "type": "string" },
                    "supported_languages": { "type": "array", "items": { "type": "string" } },
                    "default_lora": { "type": "string" },
                    "requires_hf_token": { "type": "boolean" },
                    "uncensored": { "type": "boolean" }
                }
            }
        },
        {
            "name": "colab_start_service",
            "description": format!("Start a Colab GPU service ({service_list}) with optional dynamic model, GPU, and high-RAM overrides."),
            "inputSchema": {
                "type": "object",
                "required": ["service"],
                "properties": {
                    "service": { "type": "string", "enum": services },
                    "model_id": { "type": "string" },
                    "gpu": { "type": "string", "enum": gpus },
                    "high_mem": { "type": "boolean" }
                }
            }
        },
        {
            "name": "colab_stop_service",
            "description": "Stop a running Colab GPU service and tear down its SSH tunnel.",
            "inputSchema": {
                "type": "object",
                "required": ["service"],
                "properties": {
                    "service": { "type": "string", "enum": services }
                }
            }
        },
        {
            "name": "colab_kill_all",
            "description": "Immediately stop all active Colab VMs and tunnels.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "colab_chat",
            "description": "Run text or vision chat completion on the configured chat service (auto-wakes if sleeping) and return assistant text + replay_recipe.",
            "inputSchema": {
                "type": "object",
                "required": ["messages"],
                "properties": {
                    "model_id": { "type": "string" },
                    "gpu": { "type": "string", "enum": gpus },
                    "system_prompt": { "type": "string" },
                    "messages": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "role": { "type": "string" },
                                "content": {}
                            }
                        }
                    },
                    "images_b64": { "type": "array", "items": { "type": "string" } },
                    "temperature": { "type": "number" },
                    "max_tokens": { "type": "integer" }
                }
            }
        },
        {
            "name": "colab_generate_image",
            "description": "Generate or edit an image on Colab (FLUX / Qwen-Image / Krea, auto-wakes if sleeping), optionally passing negative_prompt and up to 4 reference images (base64/data-URI or local file paths), saving PNG to output_path, and returning metadata + replay_recipe.",
            "inputSchema": {
                "type": "object",
                "required": ["prompt"],
                "properties": {
                    "model_id": { "type": "string" },
                    "gpu": { "type": "string", "enum": gpus },
                    "prompt": { "type": "string" },
                    "negative_prompt": { "type": "string" },
                    "reference_images": {
                        "type": "array",
                        "items": { "type": "string" },
                        "maxItems": MAX_REFERENCE_IMAGES,
                        "description": "Up to 4 base64-encoded or data-URI reference images (max 10 MiB decoded each)."
                    },
                    "reference_image_paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "maxItems": MAX_REFERENCE_IMAGES,
                        "description": "Up to 4 local reference image file paths (max 10 MiB each), read and base64-encoded automatically."
                    },
                    "size": { "type": "string" },
                    "steps": { "type": "integer" },
                    "guidance_scale": { "type": "number" },
                    "seed": { "type": "integer" },
                    "lora_repo": { "type": "string" },
                    "lora_scale": { "type": "number" },
                    "output_path": { "type": "string" }
                }
            }
        },
        {
            "name": "colab_generate_speech",
            "description": "Synthesize multilingual speech on Colab (XTTS-v2, Chatterbox, Kokoro-82M, Qwen3-TTS, F5-TTS, MMS, Piper), optionally cloning from reference audio, saving to output_path, and returning path + replay_recipe.",
            "inputSchema": {
                "type": "object",
                "required": ["input"],
                "properties": {
                    "model_id": { "type": "string" },
                    "gpu": { "type": "string", "enum": gpus },
                    "input": { "type": "string" },
                    "voice": { "type": "string" },
                    "language": { "type": "string" },
                    "response_format": { "type": "string", "enum": ["wav", "mp3"] },
                    "speed": { "type": "number" },
                    "reference_audio_path": { "type": "string" },
                    "reference_audio_b64": { "type": "string" },
                    "reference_text": { "type": "string" },
                    "output_path": { "type": "string" }
                }
            }
        },
        {
            "name": "colab_list_runs",
            "description": "List recent MCP tool calls and their replay_recipe payloads for repeatable skill generation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer" }
                }
            }
        }
    ])
}

pub async fn handle_jsonrpc(
    state: Arc<AppState>,
    req: JsonRpcRequest,
    client_name: String,
) -> Option<JsonRpcResponse> {
    // Notifications have no `id` and expect no JSON-RPC response body
    if req.method == "notifications/initialized" || req.method.starts_with("notifications/") {
        return None;
    }

    let id = req.id.clone();

    match req.method.as_str() {
        "initialize" => {
            let requested = req
                .params
                .as_ref()
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL_LATEST);
            let negotiated = if requested == PROTOCOL_COMPAT {
                PROTOCOL_COMPAT
            } else {
                PROTOCOL_LATEST
            };
            Some(JsonRpcResponse::ok(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "colab-dashboard",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            ))
        }
        "ping" => Some(JsonRpcResponse::ok(id, json!({}))),
        "tools/list" => Some(JsonRpcResponse::ok(
            id,
            json!({ "tools": mcp_tool_definitions() }),
        )),
        "resources/list" => Some(JsonRpcResponse::ok(
            id,
            json!({
                "resources": [
                    {
                        "uri": "colab://status",
                        "name": "Colab Dashboard Status",
                        "mimeType": "application/json",
                        "description": "Live service runtime states, boot progress, and CU balance."
                    },
                    {
                        "uri": "colab://models",
                        "name": "Colab Model Catalog",
                        "mimeType": "application/json",
                        "description": "All verified and custom Hugging Face models."
                    },
                    {
                        "uri": "colab://runs",
                        "name": "Recent MCP Runs",
                        "mimeType": "application/json",
                        "description": "Recent audited MCP calls with replay_recipe payloads."
                    }
                ]
            }),
        )),
        "resources/read" => {
            let uri = req
                .params
                .as_ref()
                .and_then(|p| p.get("uri"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let content = match uri {
                "colab://status" => {
                    let mut snap = state.dashboard_snapshot().await;
                    // An AI client has no use for the Google OAuth client secret of the Drive
                    // login; it only needs to know that one is set.
                    if snap.config.drive_client_secret.is_some() {
                        snap.config.drive_client_secret =
                            Some("<REDACTED_CLIENT_SECRET>".to_string());
                    }
                    serde_json::to_string_pretty(&snap).unwrap_or_else(|_| "{}".to_string())
                }
                "colab://models" => serde_json::to_string_pretty(&state.get_catalog().await)
                    .unwrap_or_else(|_| "[]".to_string()),
                "colab://runs" => {
                    serde_json::to_string_pretty(&state.get_mcp_activity(Some(50)).await)
                        .unwrap_or_else(|_| "[]".to_string())
                }
                _ => {
                    return Some(JsonRpcResponse::err(
                        id,
                        -32602,
                        format!("Unknown resource URI: {uri}"),
                    ));
                }
            };
            Some(JsonRpcResponse::ok(
                id,
                json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "application/json",
                        "text": content
                    }]
                }),
            ))
        }
        "tools/call" => {
            let cfg = state.config.read().await.clone();
            if !cfg.mcp_enabled {
                return Some(JsonRpcResponse::err(
                    id,
                    -32000,
                    "MCP server is disabled in Colab Dashboard Settings.",
                ));
            }
            let params = req.params.unwrap_or_else(|| json!({}));
            let tool_name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let resp = execute_audited_tool(
                state,
                tool_name,
                args,
                client_name,
                cfg.mcp_require_approval,
            )
            .await;
            Some(JsonRpcResponse::ok(id, resp))
        }
        other => Some(JsonRpcResponse::err(
            id,
            -32601,
            format!("Method not found: {other}"),
        )),
    }
}

fn preview_json(val: &Value, max_len: usize) -> String {
    let raw = serde_json::to_string(val).unwrap_or_else(|_| "{}".to_string());
    if raw.len() > max_len {
        let mut end = max_len;
        while end > 0 && !raw.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &raw[..end])
    } else {
        raw
    }
}

fn infer_target_service(tool_name: &str, args: &Value) -> Option<ServiceId> {
    match tool_name {
        "colab_chat" => Some(ServiceId::QwenVl),
        "colab_generate_image" => Some(ServiceId::Flux),
        "colab_generate_speech" => Some(ServiceId::TtsTr),
        _ => args
            .get("service")
            .and_then(Value::as_str)
            .and_then(ServiceId::from_str_loose),
    }
}

async fn execute_audited_tool(
    state: Arc<AppState>,
    tool_name: String,
    args: Value,
    client_name: String,
    require_approval: bool,
) -> Value {
    let call_id = Uuid::new_v4().to_string();
    let started = Instant::now();
    let target_service = infer_target_service(&tool_name, &args);
    let model_id = args
        .get("model_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let gpu = args.get("gpu").and_then(Value::as_str).map(str::to_string);
    let needs_gate = require_approval && is_billable_or_action_tool(&tool_name);

    let mut record = McpCallRecord {
        id: call_id.clone(),
        timestamp: Utc::now().to_rfc3339(),
        client_name,
        tool_name: tool_name.clone(),
        target_service,
        model_id: model_id.clone(),
        gpu: gpu.clone(),
        status: if needs_gate {
            McpCallStatus::PendingApproval
        } else {
            McpCallStatus::Running
        },
        arguments_preview: preview_json(&args, 500),
        result_preview: None,
        error: None,
        duration_ms: None,
        replay_recipe: None,
    };

    state.upsert_mcp_record(record.clone()).await;

    if needs_gate {
        let rx = state.register_mcp_approval(call_id.clone()).await;
        state
            .push_log(
                target_service,
                LogLevel::Info,
                format!("MCP call `{tool_name}` waiting for user approval ({APPROVAL_TIMEOUT_SECS}s timeout)..."),
            )
            .await;

        let decision = tokio::time::timeout(Duration::from_secs(APPROVAL_TIMEOUT_SECS), rx).await;
        match decision {
            Ok(Ok(Ok(()))) => {
                record.status = McpCallStatus::Running;
                state.upsert_mcp_record(record.clone()).await;
            }
            Ok(Ok(Err(reason))) => {
                record.status = McpCallStatus::Rejected;
                record.error = Some(reason.clone());
                record.duration_ms = Some(started.elapsed().as_millis() as u64);
                state.upsert_mcp_record(record).await;
                return json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": format!("MCP call rejected by user: {reason}") }]
                });
            }
            _ => {
                let msg = format!("{} {APPROVAL_TIMEOUT_SECS}s.", crate::errors::MCP_APPROVAL_TIMEOUT_PREFIX);
                record.status = McpCallStatus::Rejected;
                record.error = Some(msg.clone());
                record.duration_ms = Some(started.elapsed().as_millis() as u64);
                state.upsert_mcp_record(record).await;
                return json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": msg }]
                });
            }
        }
    }

    let exec_res = dispatch_tool(&state, &tool_name, &args).await;
    record.duration_ms = Some(started.elapsed().as_millis() as u64);

    match exec_res {
        Ok((result_val, recipe)) => {
            record.status = McpCallStatus::Completed;
            record.result_preview = Some(preview_json(&result_val, 600));
            record.replay_recipe = recipe;
            state.upsert_mcp_record(record).await;
            let text =
                serde_json::to_string_pretty(&result_val).unwrap_or_else(|_| "{}".to_string());
            json!({
                "content": [{ "type": "text", "text": text }]
            })
        }
        Err(err) => {
            record.status = McpCallStatus::Error;
            record.error = Some(err.clone());
            state.upsert_mcp_record(record).await;
            json!({
                "isError": true,
                "content": [{ "type": "text", "text": err }]
            })
        }
    }
}

async fn ensure_service_for_mcp(
    state: &Arc<AppState>,
    service: ServiceId,
    model_id: Option<String>,
    gpu: Option<GpuType>,
) -> Result<u16, String> {
    let needs_start = {
        let services = state.services.read().await;
        match services.get(&service) {
            Some(rt) => {
                if rt.status != ServiceStatus::Running {
                    true
                } else if let Some(ref wanted) = model_id {
                    rt.active_model_id.as_deref() != Some(wanted.as_str())
                } else {
                    false
                }
            }
            None => true,
        }
    };

    if needs_start {
        colab::start_service_with_options(state, service, model_id, gpu, None).await?;
    } else {
        let port = colab::ensure_tunnel_healthy(state, service).await?;
        state.touch_activity(service).await;
        return Ok(port);
    }

    state.touch_activity(service).await;
    let port = state
        .services
        .read()
        .await
        .get(&service)
        .map(|r| r.local_port)
        .unwrap_or_else(|| service.default_local_port());
    Ok(port)
}

async fn mark_upstream_error(state: &Arc<AppState>, service: ServiceId, err_msg: String) -> String {
    crate::gateway::mark_upstream_error_signals(state, service, &err_msg);
    {
        let mut services = state.services.write().await;
        if let Some(rt) = services.get_mut(&service) {
            rt.tunnel_connected = false;
            rt.status = ServiceStatus::Error;
            rt.error_message = Some(err_msg.clone());
            rt.clear_telemetry();
        }
    }
    state.emit_service_state(service).await;
    err_msg
}

pub(crate) const BLENDER_MCP_START_NEEDS_API_KEY_MESSAGE: &str =
    "Blender cannot be started over MCP while the dashboard API key is empty. Set an API key in Settings, then retry.";

/// Validates `negative_prompt`, `reference_images` (base64/data-URI), and `reference_image_paths`
/// (local file paths) for `colab_generate_image`, enforcing the exact limits of
/// `colab-workers/flux_server.py` (at most 4 images, 10 MiB decoded each) before waking a GPU VM.
fn parse_generate_image_extras(args: &Value) -> Result<(Option<String>, Vec<String>), String> {
    let negative_prompt = match args.get("negative_prompt") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Some(_) => return Err("`negative_prompt` must be a string.".to_string()),
    };

    let mut refs: Vec<String> = Vec::new();

    if let Some(raw_refs) = args.get("reference_images") {
        if !raw_refs.is_null() {
            let arr = raw_refs
                .as_array()
                .ok_or_else(|| "`reference_images` must be an array of base64/data-URI strings.".to_string())?;
            for (idx, item) in arr.iter().enumerate() {
                let raw_str = item.as_str().ok_or_else(|| {
                    format!("`reference_images[{}]` must be a string.", idx)
                })?;
                let trimmed = raw_str.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if refs.len() >= MAX_REFERENCE_IMAGES {
                    return Err(format!(
                        "Too many reference images. Maximum allowed is {MAX_REFERENCE_IMAGES}."
                    ));
                }
                let b64_part = if let Some(rest) = trimmed.strip_prefix("data:") {
                    rest.split_once(',').map(|(_, d)| d).unwrap_or(trimmed)
                } else {
                    trimmed
                };
                // Quick upper bound before decoding to avoid allocating giant buffers.
                let max_b64_len = (MAX_REFERENCE_IMAGE_BYTES / 3 + 2) * 4;
                if b64_part.len() > max_b64_len {
                    let limit_mb = MAX_REFERENCE_IMAGE_BYTES / (1024 * 1024);
                    return Err(format!(
                        "Reference image #{} exceeds the {limit_mb} MiB file size limit.",
                        refs.len() + 1
                    ));
                }
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(b64_part)
                    .map_err(|_| {
                        format!(
                            "Reference image #{} is not valid base64 data.",
                            refs.len() + 1
                        )
                    })?;
                if decoded.is_empty() {
                    return Err(format!("Reference image #{} is empty.", refs.len() + 1));
                }
                if decoded.len() > MAX_REFERENCE_IMAGE_BYTES {
                    let limit_mb = MAX_REFERENCE_IMAGE_BYTES / (1024 * 1024);
                    return Err(format!(
                        "Reference image #{} exceeds the {limit_mb} MiB file size limit.",
                        refs.len() + 1
                    ));
                }
                refs.push(trimmed.to_string());
            }
        }
    }

    if let Some(raw_paths) = args.get("reference_image_paths") {
        if !raw_paths.is_null() {
            let arr = raw_paths.as_array().ok_or_else(|| {
                "`reference_image_paths` must be an array of file path strings.".to_string()
            })?;
            for (idx, item) in arr.iter().enumerate() {
                let path_str = item.as_str().ok_or_else(|| {
                    format!("`reference_image_paths[{}]` must be a string.", idx)
                })?;
                let trimmed = path_str.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if refs.len() >= MAX_REFERENCE_IMAGES {
                    return Err(format!(
                        "Too many reference images. Maximum allowed is {MAX_REFERENCE_IMAGES}."
                    ));
                }
                let mut options = std::fs::OpenOptions::new();
                options.read(true);
                #[cfg(unix)]
                {
                    // Opening a FIFO can block before the descriptor's metadata is available.
                    use std::os::unix::fs::OpenOptionsExt;
                    options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
                }
                let file = options.open(trimmed).map_err(|e| {
                    format!("Failed to read reference image `{trimmed}`: {e}")
                })?;
                let meta = file.metadata().map_err(|e| {
                    format!("Failed to read reference image `{trimmed}`: {e}")
                })?;
                if !meta.is_file() {
                    return Err(format!(
                        "Reference image `{trimmed}` is not a regular file."
                    ));
                }
                if meta.len() > MAX_REFERENCE_IMAGE_BYTES as u64 {
                    let limit_mb = MAX_REFERENCE_IMAGE_BYTES / (1024 * 1024);
                    return Err(format!(
                        "Reference image `{trimmed}` exceeds the {limit_mb} MiB file size limit."
                    ));
                }
                let mut bytes = Vec::with_capacity(
                    (meta.len() as usize).min(MAX_REFERENCE_IMAGE_BYTES),
                );
                std::io::Read::take(file, (MAX_REFERENCE_IMAGE_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|e| format!("Failed to read reference image `{trimmed}`: {e}"))?;
                if bytes.is_empty() {
                    return Err(format!("Reference image `{trimmed}` is empty."));
                }
                if bytes.len() > MAX_REFERENCE_IMAGE_BYTES {
                    let limit_mb = MAX_REFERENCE_IMAGE_BYTES / (1024 * 1024);
                    return Err(format!(
                        "Reference image `{trimmed}` exceeds the {limit_mb} MiB file size limit."
                    ));
                }
                refs.push(base64::engine::general_purpose::STANDARD.encode(bytes));
            }
        }
    }

    Ok((negative_prompt, refs))
}

async fn dispatch_tool(
    state: &Arc<AppState>,
    tool_name: &str,
    args: &Value,
) -> Result<(Value, Option<Value>), String> {
    match tool_name {
        "colab_status" => {
            if args
                .get("refresh_usage")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                let _ = colab::get_usage(state).await;
            }
            let snap = state.dashboard_snapshot().await;
            Ok((
                json!({
                    "api_base_url": snap.api_base_url,
                    "openai_base_url": snap.openai_base_url,
                    "anthropic_base_url": snap.anthropic_base_url,
                    "services": snap.services,
                    "usage": snap.usage,
                }),
                None,
            ))
        }
        "colab_list_models" => {
            let filter = args
                .get("service")
                .and_then(Value::as_str)
                .and_then(ServiceId::from_str_loose);
            let models: Vec<ModelEntry> = state
                .get_catalog()
                .await
                .into_iter()
                .filter(|m| filter.is_none_or(|f| m.service == f))
                .collect();
            let external: Vec<Value> = state
                .config
                .read()
                .await
                .external_endpoints
                .iter()
                .map(|e| {
                    json!({
                        "id": e.id,
                        "name": e.name,
                        "kind": e.kind.as_str(),
                        "base_url": e.base_url,
                        "model_id": e.model_id,
                        "enabled": e.enabled,
                        "has_api_key": e.api_key_ref.is_some(),
                        "model": e.model_id.as_ref().map(|m| format!("external:{}/{}", e.id, m)),
                    })
                })
                .collect();
            Ok((json!({ "models": models, "external": external }), None))
        }
        "colab_add_model" => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .ok_or("Missing required field `id`")?
                .trim()
                .to_string();
            let svc_str = args
                .get("service")
                .and_then(Value::as_str)
                .ok_or("Missing required field `service`")?;
            let service = ServiceId::from_str_loose(svc_str)
                .ok_or_else(|| format!("Invalid service: {svc_str}"))?;
            if !service.accepts_custom_models() {
                return Err(crate::config::custom_model_not_allowed_message(service));
            }
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let hf_repo = args
                .get("hf_repo")
                .and_then(Value::as_str)
                .ok_or("Missing required field `hf_repo`")?
                .trim()
                .to_string();
            let gpu_str = args
                .get("recommended_gpu")
                .and_then(Value::as_str)
                .unwrap_or("L4");
            let recommended_gpu = GpuType::from_str_loose(gpu_str).unwrap_or(GpuType::L4);

            let entry = ModelEntry {
                id: id.clone(),
                service,
                name,
                hf_repo: hf_repo.clone(),
                source: crate::config::ModelSource::HuggingFace,
                drive_path: None,
                model_format: None,
                recommended_gpu,
                vram_gb: args.get("vram_gb").and_then(Value::as_f64).unwrap_or(16.0),
                description_en: format!("Custom model {hf_repo}"),
                description_tr: format!("Özel model {hf_repo}"),
                supports_vision: args
                    .get("supports_vision")
                    .and_then(Value::as_bool)
                    .unwrap_or(service == ServiceId::QwenVl),
                supports_voice_clone: args
                    .get("supports_voice_clone")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                supports_image_reference: args
                    .get("supports_image_reference")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                max_reference_images: args
                    .get("max_reference_images")
                    .and_then(Value::as_u64)
                    .map(|n| n.min(4) as u8)
                    .unwrap_or(0),
                default_voice: args
                    .get("default_voice")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                default_language: args
                    .get("default_language")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                supported_languages: args
                    .get("supported_languages")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
                default_lora: args
                    .get("default_lora")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                requires_hf_token: args
                    .get("requires_hf_token")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                uncensored: args
                    .get("uncensored")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                custom_allowed: true,
                is_custom: true,
                is_default: false,
            };

            state
                .mutate_config(None, |cfg| {
                    cfg.upsert_custom_model(entry.clone());
                    Ok(())
                })
                .await?;
            Ok((json!({ "added": entry }), None))
        }
        "colab_start_service" => {
            let svc_str = args
                .get("service")
                .and_then(Value::as_str)
                .ok_or("Missing required field `service`")?;
            let service = ServiceId::from_str_loose(svc_str)
                .ok_or_else(|| format!("Invalid service: {svc_str}"))?;
            let model_id = args
                .get("model_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let gpu = args
                .get("gpu")
                .and_then(Value::as_str)
                .and_then(GpuType::from_str_loose);
            let high_mem = args.get("high_mem").and_then(Value::as_bool);
            if service == ServiceId::Blender && state.config.read().await.api_key.is_none() {
                // Blender jobs run arbitrary code as root next to a Drive login; never let an
                // unauthenticated MCP endpoint start that VM.
                return Err(BLENDER_MCP_START_NEEDS_API_KEY_MESSAGE.to_string());
            }

            colab::start_service_with_options(state, service, model_id.clone(), gpu, high_mem)
                .await?;
            let rt = state.services.read().await.get(&service).cloned();
            let recipe = json!({
                "tool": "colab_start_service",
                "service": service,
                "model_id": model_id,
                "gpu": gpu,
                "high_mem": high_mem
            });
            Ok((json!({ "service": rt }), Some(recipe)))
        }
        "colab_stop_service" => {
            let svc_str = args
                .get("service")
                .and_then(Value::as_str)
                .ok_or("Missing required field `service`")?;
            let service = ServiceId::from_str_loose(svc_str)
                .ok_or_else(|| format!("Invalid service: {svc_str}"))?;
            colab::stop_service(state, service).await?;
            Ok((json!({ "stopped": service }), None))
        }
        "colab_kill_all" => {
            colab::kill_all_vms(state).await?;
            Ok((json!({ "killed_all": true }), None))
        }
        "colab_chat" => {
            let model_id = args
                .get("model_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let gpu = args
                .get("gpu")
                .and_then(Value::as_str)
                .and_then(GpuType::from_str_loose);
            let port =
                ensure_service_for_mcp(state, ServiceId::QwenVl, model_id.clone(), gpu).await?;
            let _inflight = state.begin_request(ServiceId::QwenVl);

            let mut messages: Vec<Value> = Vec::new();
            if let Some(sys) = args.get("system_prompt").and_then(Value::as_str) {
                if !sys.trim().is_empty() {
                    messages.push(json!({ "role": "system", "content": sys }));
                }
            }
            if let Some(arr) = args.get("messages").and_then(Value::as_array) {
                messages.extend(arr.iter().cloned());
            }
            if let Some(imgs) = args.get("images_b64").and_then(Value::as_array) {
                if !imgs.is_empty() {
                    let mut parts: Vec<Value> = Vec::new();
                    if let Some(last) = messages.last_mut() {
                        if last.get("role").and_then(Value::as_str) == Some("user") {
                            if let Some(text) = last.get("content").and_then(Value::as_str) {
                                parts.push(json!({ "type": "text", "text": text }));
                            }
                            for img in imgs {
                                if let Some(b64) = img.as_str() {
                                    let url = if b64.starts_with("data:") {
                                        b64.to_string()
                                    } else {
                                        format!("data:image/png;base64,{b64}")
                                    };
                                    parts.push(
                                        json!({ "type": "image_url", "image_url": { "url": url } }),
                                    );
                                }
                            }
                            last["content"] = Value::Array(parts);
                        }
                    }
                }
            }

            let active_model = model_id.clone().or_else(|| {
                state
                    .services
                    .try_read()
                    .ok()
                    .and_then(|s| s.get(&ServiceId::QwenVl)?.active_model_id.clone())
            });
            let payload = json!({
                "model": active_model,
                "messages": messages,
                "temperature": args.get("temperature").and_then(Value::as_f64).unwrap_or(0.7),
                "max_tokens": args.get("max_tokens").and_then(Value::as_u64).unwrap_or(1024),
                "stream": false
            });

            let resp = match state
                .http_client
                .post(format!("http://127.0.0.1:{port}/v1/chat/completions"))
                .timeout(MCP_GENERATION_TIMEOUT)
                .json(&payload)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return Err(mark_upstream_error(
                        state,
                        ServiceId::QwenVl,
                        format!("Failed calling qwen_vl worker: {e}"),
                    )
                    .await);
                }
            };
            if !resp.status().is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(format!("qwen_vl worker returned error: {body}"));
            }
            let body: Value = resp
                .json()
                .await
                .map_err(|e| format!("Invalid JSON from qwen_vl worker: {e}"))?;
            let assistant_text = body["choices"][0]["message"]["content"]
                .as_str()
                .unwrap_or("")
                .to_string();

            let recipe = json!({
                "tool": "colab_chat",
                "service": "qwen_vl",
                "model_id": active_model,
                "gpu": gpu,
                "system_prompt": args.get("system_prompt"),
                "temperature": payload["temperature"],
                "max_tokens": payload["max_tokens"]
            });

            Ok((
                json!({
                    "text": assistant_text,
                    "model": active_model,
                    "usage": body.get("usage"),
                    "replay_recipe": recipe.clone()
                }),
                Some(recipe),
            ))
        }
        "colab_generate_image" => {
            let prompt = args
                .get("prompt")
                .and_then(Value::as_str)
                .ok_or("Missing required field `prompt`")?;
            // Validate negative_prompt and reference images BEFORE waking a Colab GPU VM.
            let (negative_prompt, reference_images) = parse_generate_image_extras(args)?;
            let reference_image_count = reference_images.len();
            let model_id = args
                .get("model_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let gpu = args
                .get("gpu")
                .and_then(Value::as_str)
                .and_then(GpuType::from_str_loose);
            let port =
                ensure_service_for_mcp(state, ServiceId::Flux, model_id.clone(), gpu).await?;
            let _inflight = state.begin_request(ServiceId::Flux);

            let mut payload = json!({
                "prompt": prompt,
                "n": 1,
                "size": args.get("size").and_then(Value::as_str).unwrap_or("1024x1024"),
                "response_format": "b64_json"
            });
            if let Some(ref neg) = negative_prompt {
                payload["negative_prompt"] = Value::String(neg.clone());
            }
            if !reference_images.is_empty() {
                payload["reference_images"] = Value::Array(
                    reference_images.into_iter().map(Value::String).collect(),
                );
            }
            for k in ["steps", "guidance_scale", "seed", "lora_repo", "lora_scale"] {
                if let Some(v) = args.get(k) {
                    if !v.is_null() {
                        payload[k] = v.clone();
                    }
                }
            }

            let resp = match state
                .http_client
                .post(format!("http://127.0.0.1:{port}/v1/images/generations"))
                .timeout(MCP_GENERATION_TIMEOUT)
                .json(&payload)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return Err(mark_upstream_error(
                        state,
                        ServiceId::Flux,
                        format!("Failed calling flux worker: {e}"),
                    )
                    .await);
                }
            };
            if !resp.status().is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(format!("flux worker returned error: {body}"));
            }
            let body: Value = resp
                .json()
                .await
                .map_err(|e| format!("Invalid JSON from flux worker: {e}"))?;

            let mut saved_path: Option<String> = None;
            if let (Some(out_path), Some(b64)) = (
                args.get("output_path").and_then(Value::as_str),
                body["data"][0]["b64_json"].as_str(),
            ) {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(b64)
                    .map_err(|e| format!("Failed to decode base64 image: {e}"))?;
                let p = std::path::PathBuf::from(out_path);
                if let Some(parent) = p.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                std::fs::write(&p, bytes)
                    .map_err(|e| format!("Failed to write PNG to `{out_path}`: {e}"))?;
                saved_path = Some(out_path.to_string());
            }

            let recipe = json!({
                "tool": "colab_generate_image",
                "service": "flux",
                "model_id": model_id,
                "gpu": gpu,
                "size": payload["size"],
                "negative_prompt": negative_prompt,
                "reference_image_count": reference_image_count,
                "steps": args.get("steps"),
                "guidance_scale": args.get("guidance_scale"),
                "seed": args.get("seed"),
                "lora_repo": args.get("lora_repo"),
                "lora_scale": args.get("lora_scale")
            });

            Ok((
                json!({
                    "saved_path": saved_path,
                    "has_b64": body["data"][0]["b64_json"].is_string(),
                    "b64_json": if saved_path.is_none() { body["data"][0]["b64_json"].clone() } else { Value::Null },
                    "replay_recipe": recipe.clone()
                }),
                Some(recipe),
            ))
        }
        "colab_generate_speech" => {
            let input = args
                .get("input")
                .and_then(Value::as_str)
                .ok_or("Missing required field `input`")?;
            let model_id = args
                .get("model_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let gpu = args
                .get("gpu")
                .and_then(Value::as_str)
                .and_then(GpuType::from_str_loose);
            let port =
                ensure_service_for_mcp(state, ServiceId::TtsTr, model_id.clone(), gpu).await?;
            let _inflight = state.begin_request(ServiceId::TtsTr);

            let response_format = args
                .get("response_format")
                .and_then(Value::as_str)
                .unwrap_or("wav");

            let ref_b64 = if let Some(b64) = args.get("reference_audio_b64").and_then(Value::as_str)
            {
                Some(b64.to_string())
            } else if let Some(ref_path) = args.get("reference_audio_path").and_then(Value::as_str)
            {
                let bytes = std::fs::read(ref_path)
                    .map_err(|e| format!("Failed to read reference audio `{ref_path}`: {e}"))?;
                Some(base64::engine::general_purpose::STANDARD.encode(bytes))
            } else {
                None
            };

            let mut payload = json!({
                "model": model_id,
                "input": input,
                "voice": args.get("voice").and_then(Value::as_str).unwrap_or("default"),
                "response_format": response_format,
                "speed": args.get("speed").and_then(Value::as_f64).unwrap_or(1.0),
            });
            if let Some(lang) = args
                .get("language")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                payload["language"] = Value::String(lang.to_string());
            }
            if let Some(rb) = ref_b64 {
                payload["reference_audio_b64"] = Value::String(rb);
            }
            if let Some(rt) = args.get("reference_text").and_then(Value::as_str) {
                payload["reference_text"] = Value::String(rt.to_string());
            }

            let resp = match state
                .http_client
                .post(format!("http://127.0.0.1:{port}/v1/audio/speech"))
                .timeout(MCP_TTS_TIMEOUT)
                .json(&payload)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    return Err(mark_upstream_error(
                        state,
                        ServiceId::TtsTr,
                        format!("Failed calling tts_tr worker: {e}"),
                    )
                    .await);
                }
            };
            if !resp.status().is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(format!("tts_tr worker returned error: {body}"));
            }
            let audio_bytes = resp
                .bytes()
                .await
                .map_err(|e| format!("Failed reading audio bytes: {e}"))?;

            let out_path = args
                .get("output_path")
                .and_then(Value::as_str)
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::temp_dir().join(format!(
                        "colab-tts-{}.{response_format}",
                        Utc::now().format("%Y%m%d-%H%M%S")
                    ))
                });
            if let Some(parent) = out_path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            std::fs::write(&out_path, &audio_bytes)
                .map_err(|e| format!("Failed writing audio to `{}`: {e}", out_path.display()))?;

            let recipe = json!({
                "tool": "colab_generate_speech",
                "service": "tts_tr",
                "model_id": model_id,
                "gpu": gpu,
                "voice": payload["voice"],
                "language": args.get("language"),
                "response_format": response_format,
                "speed": payload["speed"],
                "reference_audio_path": args.get("reference_audio_path"),
                "reference_text": args.get("reference_text")
            });

            Ok((
                json!({
                    "output_path": out_path.display().to_string(),
                    "bytes": audio_bytes.len(),
                    "format": response_format,
                    "replay_recipe": recipe.clone()
                }),
                Some(recipe),
            ))
        }
        "colab_list_runs" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .or(Some(25));
            let runs = state.get_mcp_activity(limit).await;
            Ok((json!({ "runs": runs }), None))
        }
        other => Err(format!("Unknown MCP tool: {other}")),
    }
}

/// True for `http://localhost`, `http://127.0.0.0/8` and `http://[::1]` URLs.
fn is_loopback_http_url(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else {
        return false;
    };
    if u.scheme() != "http" {
        return false;
    }
    let Some(host) = u.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Chooses the bearer key for the stdio bridge (S4). The key stored in `config.json` is only ever
/// sent to a loopback http endpoint. An explicit `--api-key` is the user's choice and may also go
/// to an https endpoint, but never in clear text to a non-loopback host.
fn bridge_key_for_endpoint(
    endpoint: &str,
    key_override: Option<&str>,
    config_key: Option<String>,
) -> Option<String> {
    let loopback = is_loopback_http_url(endpoint);
    let https = reqwest::Url::parse(endpoint).is_ok_and(|u| u.scheme() == "https");
    match key_override {
        Some(k) if loopback || https => Some(k.to_string()),
        Some(_) => None,
        None if loopback => config_key,
        None => None,
    }
}

/// Runs the newline-delimited JSON-RPC 2.0 stdio bridge (`colab-dashboard --mcp`),
/// forwarding requests to the running desktop app's `POST /mcp` endpoint.
/// Automatically tracks live `mcp_port` / `api_key` updates in `config.json` when no CLI override is set.
fn write_stdio_line<W: Write>(
    writer: &std::sync::Mutex<W>,
    broken: &AtomicBool,
    text: &str,
) -> bool {
    if broken.load(Ordering::Relaxed) {
        return false;
    }
    let mut out = writer.lock().unwrap_or_else(|e| e.into_inner());
    if writeln!(out, "{text}").is_err() || out.flush().is_err() {
        broken.store(true, Ordering::Relaxed);
        return false;
    }
    true
}

/// Core stdio-to-HTTP JSON-RPC bridge, factored for unit testing.
///
/// Forwards requests concurrently up to `MAX_STDIO_IN_FLIGHT` with bounded channel backpressure
/// so a slow `tools/call` (such as an image generation waking a sleeping GPU VM) never blocks
/// `colab_status` or other calls on the same pipe. Replies are written as single-line JSON-RPC
/// frames; broken stdout aborts in-flight tasks instead of hanging on shutdown.
async fn run_stdio_bridge_with_io<W, F>(
    client: reqwest::Client,
    mut line_rx: tokio::sync::mpsc::Receiver<String>,
    writer: Arc<std::sync::Mutex<W>>,
    resolve_target: F,
) where
    W: Write + Send + 'static,
    F: Fn() -> (String, Option<String>),
{
    let stdout_broken = Arc::new(AtomicBool::new(false));
    let concurrency = Arc::new(tokio::sync::Semaphore::new(MAX_STDIO_IN_FLIGHT));
    let mut in_flight: tokio::task::JoinSet<()> = tokio::task::JoinSet::new();

    loop {
        if stdout_broken.load(Ordering::Relaxed) {
            break;
        }
        let next_line = if in_flight.is_empty() {
            line_rx.recv().await
        } else {
            tokio::select! {
                line = line_rx.recv() => line,
                _ = in_flight.join_next() => continue,
            }
        };
        let Some(line) = next_line else {
            break;
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = JsonRpcResponse::err(None, -32700, format!("Parse error: {e}"));
                let line_out = serde_json::to_string(&err_resp).unwrap_or_default();
                if !write_stdio_line(&writer, &stdout_broken, &line_out) {
                    break;
                }
                continue;
            }
        };

        let is_notification = parsed.get("id").is_none();
        let req_id = parsed.get("id").cloned();

        let (endpoint, api_key) = resolve_target();
        let mut req_builder = client
            .post(&endpoint)
            .header("Content-Type", "application/json")
            .header("X-MCP-Client", "stdio-bridge")
            .body(trimmed.to_string());

        if let Some(ref key) = api_key {
            if !key.trim().is_empty() {
                req_builder = req_builder.bearer_auth(key.trim());
            }
        }

        let permit = match Arc::clone(&concurrency).acquire_owned().await {
            Ok(p) => p,
            Err(_) => break,
        };
        if stdout_broken.load(Ordering::Relaxed) {
            break;
        }

        let writer = Arc::clone(&writer);
        let stdout_broken = Arc::clone(&stdout_broken);
        in_flight.spawn(async move {
            let _permit = permit;
            match req_builder.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if is_notification || status.as_u16() == 202 || status.as_u16() == 204 {
                        return;
                    }
                    let text = resp.text().await.unwrap_or_default();
                    let body = text.trim();
                    if !status.is_success() {
                        // Never write raw plain-text or multi-line HTTP error pages into the
                        // NDJSON stdio stream: preserve valid JSON-RPC framing.
                        let err_msg = if body.is_empty() {
                            format!("MCP HTTP endpoint returned {status}")
                        } else {
                            let one_line = body.replace(['\r', '\n'], " ");
                            format!("MCP HTTP endpoint returned {status}: {one_line}")
                        };
                        let err_resp = JsonRpcResponse::err(req_id, -32000, err_msg);
                        let _ = write_stdio_line(
                            &writer,
                            &stdout_broken,
                            &serde_json::to_string(&err_resp).unwrap_or_default(),
                        );
                        return;
                    }
                    if body.is_empty() {
                        return;
                    }
                    // Ensure single-line JSON framing even if an upstream sent pretty JSON.
                    let single_line = if body.contains('\n') {
                        match serde_json::from_str::<Value>(body) {
                            Ok(val) => serde_json::to_string(&val).unwrap_or_else(|_| body.replace(['\r', '\n'], " ")),
                            Err(_) => {
                                let err_resp = JsonRpcResponse::err(
                                    req_id,
                                    -32000,
                                    "MCP HTTP endpoint returned invalid JSON".to_string(),
                                );
                                serde_json::to_string(&err_resp).unwrap_or_default()
                            }
                        }
                    } else {
                        body.to_string()
                    };
                    let _ = write_stdio_line(&writer, &stdout_broken, &single_line);
                }
                Err(e) => {
                    if !is_notification {
                        let err_resp = JsonRpcResponse::err(
                            req_id,
                            -32000,
                            format!(
                                "Colab Dashboard desktop app is not reachable at {endpoint} ({e}). Start `colab-dashboard` first."
                            ),
                        );
                        let _ = write_stdio_line(
                            &writer,
                            &stdout_broken,
                            &serde_json::to_string(&err_resp).unwrap_or_default(),
                        );
                    } else {
                        eprintln!("[colab-dashboard --mcp] notification forward failed: {e}");
                    }
                }
            }
        });
    }

    if stdout_broken.load(Ordering::Relaxed) {
        in_flight.abort_all();
        return;
    }

    // stdin closed: drain replies for already-forwarded requests (scripted
    // `printf ... | colab-dashboard --mcp` relies on this), unless stdout breaks.
    while in_flight.join_next().await.is_some() {
        if stdout_broken.load(Ordering::Relaxed) {
            in_flight.abort_all();
            break;
        }
    }
}

pub async fn run_stdio_bridge(
    url_override: Option<String>,
    port_override: Option<u16>,
    api_key_override: Option<String>,
) {
    let resolve_target = || -> (String, Option<String>) {
        let cfg = AppConfig::load();
        let endpoint = if let Some(ref url) = url_override {
            url.clone()
        } else if let Some(port) = port_override {
            format!("http://127.0.0.1:{port}/mcp")
        } else {
            format!("http://127.0.0.1:{}/mcp", cfg.mcp_port)
        };
        let api_key = bridge_key_for_endpoint(&endpoint, api_key_override.as_deref(), cfg.api_key);
        (endpoint, api_key)
    };

    // S4: never follow redirects (a 3xx could bounce the Authorization header to another host)
    // and never route the loopback bridge through a system proxy.
    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[colab-dashboard --mcp] failed to build HTTP client: {e}");
            return;
        }
    };

    let (line_tx, line_rx) = tokio::sync::mpsc::channel::<String>(STDIO_BRIDGE_CHANNEL_CAP);
    std::thread::spawn(move || {
        for line_res in std::io::stdin().lock().lines() {
            let Ok(line) = line_res else { break };
            if line_tx.blocking_send(line).is_err() {
                break;
            }
        }
    });
    let stdout = Arc::new(std::sync::Mutex::new(std::io::stdout()));
    run_stdio_bridge_with_io(client, line_rx, stdout, resolve_target).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_key_only_goes_to_loopback_http() {
        let cfg = || Some("cfg-key".to_string());
        let lb = "http://127.0.0.1:8001/mcp";
        assert_eq!(
            bridge_key_for_endpoint(lb, None, cfg()).as_deref(),
            Some("cfg-key")
        );
        assert_eq!(
            bridge_key_for_endpoint("http://localhost:1/mcp", None, cfg()).as_deref(),
            Some("cfg-key")
        );
        assert_eq!(
            bridge_key_for_endpoint("http://[::1]:1/mcp", None, cfg()).as_deref(),
            Some("cfg-key")
        );
        for bad in [
            "http://example.invalid/mcp",
            "http://127.0.0.1.evil.example/mcp",
            "http://localhost.evil.example/mcp",
            "http://10.0.0.5:8001/mcp",
            "https://example.invalid/mcp",
            "not a url",
        ] {
            assert_eq!(bridge_key_for_endpoint(bad, None, cfg()), None, "{bad}");
        }
        // Explicit override: loopback or https only, never clear text off-loopback.
        assert_eq!(
            bridge_key_for_endpoint(lb, Some("o"), cfg()).as_deref(),
            Some("o")
        );
        assert_eq!(
            bridge_key_for_endpoint("https://example.com/mcp", Some("o"), cfg()).as_deref(),
            Some("o")
        );
        assert_eq!(
            bridge_key_for_endpoint("http://example.com/mcp", Some("o"), cfg()),
            None
        );
    }

    #[tokio::test]
    async fn status_resource_does_not_hand_the_drive_client_secret_to_ai_clients() {
        let secret = "fixture-drive-client-secret-0002";
        let state = AppState::new(AppConfig {
            drive_client_id: Some("fixture-client-id.apps.example".to_string()),
            drive_client_secret: Some(secret.to_string()),
            ..Default::default()
        });
        let req = JsonRpcRequest {
            jsonrpc: Some("2.0".to_string()),
            id: Some(json!(1)),
            method: "resources/read".to_string(),
            params: Some(json!({ "uri": "colab://status" })),
        };
        let resp = handle_jsonrpc(Arc::clone(&state), req, "test".to_string())
            .await
            .expect("resources/read answers");
        let text = resp.result.unwrap()["contents"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(!text.contains(secret), "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["config"]["drive_client_secret"], "<REDACTED_CLIENT_SECRET>");
        assert_eq!(v["config"]["drive_client_id"], "fixture-client-id.apps.example");
        assert_eq!(v["drive_client_reauth_needed"], false);
        // The app's own copy is untouched.
        assert_eq!(
            state.config.read().await.drive_client_secret.as_deref(),
            Some(secret)
        );
        // Nothing set: the field stays null (no fake placeholder).
        let plain = AppState::new(AppConfig::default());
        let req = JsonRpcRequest {
            jsonrpc: Some("2.0".to_string()),
            id: Some(json!(2)),
            method: "resources/read".to_string(),
            params: Some(json!({ "uri": "colab://status" })),
        };
        let resp = handle_jsonrpc(plain, req, "test".to_string()).await.unwrap();
        let text = resp.result.unwrap()["contents"][0]["text"].as_str().unwrap().to_string();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert!(v["config"]["drive_client_secret"].is_null());
    }

    #[tokio::test]
    async fn mcp_initialize_and_tools_list_return_all_10_tools() {
        let state = AppState::new(AppConfig::default());

        let init_req = JsonRpcRequest {
            jsonrpc: Some("2.0".to_string()),
            id: Some(json!(1)),
            method: "initialize".to_string(),
            params: Some(json!({ "protocolVersion": "2025-03-26" })),
        };
        let init_resp = handle_jsonrpc(Arc::clone(&state), init_req, "test".to_string())
            .await
            .expect("initialize returns response");
        assert_eq!(init_resp.result.unwrap()["protocolVersion"], "2025-03-26");

        let list_req = JsonRpcRequest {
            jsonrpc: Some("2.0".to_string()),
            id: Some(json!(2)),
            method: "tools/list".to_string(),
            params: None,
        };
        let list_resp = handle_jsonrpc(Arc::clone(&state), list_req, "test".to_string())
            .await
            .expect("tools/list returns response");
        let tools = list_resp.result.unwrap()["tools"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(tools.len(), 10);

        // Call colab_status and verify audit record is saved
        let call_req = JsonRpcRequest {
            jsonrpc: Some("2.0".to_string()),
            id: Some(json!(3)),
            method: "tools/call".to_string(),
            params: Some(json!({ "name": "colab_status", "arguments": {} })),
        };
        let call_resp = handle_jsonrpc(Arc::clone(&state), call_req, "test-client".to_string())
            .await
            .expect("tools/call returns response");
        assert!(call_resp.error.is_none());
        let runs = state.get_mcp_activity(None).await;
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].tool_name, "colab_status");
        assert_eq!(runs[0].status, McpCallStatus::Completed);
    }

    #[tokio::test]
    async fn mcp_tool_detects_dead_upstream_and_proxies_mock_worker() {
        use axum::routing::{get, post};
        use axum::{Json, Router};

        let mock_worker = Router::new()
            .route(
                "/health",
                get(|| async {
                    Json(json!({
                        "status": "ok",
                        "service": "qwen_vl",
                        "model": "qwen25-vl-7b",
                        "loaded": true,
                        "stage": "ready",
                        "percent": 100.0,
                        "detail": "ready",
                        "error": null,
                        "device": "cpu"
                    }))
                }),
            )
            .route(
                "/v1/chat/completions",
                post(|| async {
                    Json(json!({
                        "id": "chatcmpl-mcp",
                        "choices": [{
                            "index": 0,
                            "message": { "role": "assistant", "content": "mcp-ok" },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 2, "completion_tokens": 2, "total_tokens": 4 }
                    }))
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_port = listener.local_addr().unwrap().port();
        let server_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_worker).await;
        });

        let cfg = AppConfig {
            auto_wake: false,
            mcp_require_approval: false,
            ..Default::default()
        };
        let state = AppState::new(cfg);
        {
            let mut services = state.services.write().await;
            let rt = services.get_mut(&ServiceId::QwenVl).unwrap();
            rt.status = ServiceStatus::Running;
            rt.tunnel_connected = true;
            rt.local_port = mock_port;
            rt.active_model_id = Some("qwen25-vl-7b".to_string());
        }

        // 1. Healthy mock worker via MCP colab_chat
        let req = JsonRpcRequest {
            jsonrpc: Some("2.0".to_string()),
            id: Some(json!(10)),
            method: "tools/call".to_string(),
            params: Some(json!({
                "name": "colab_chat",
                "arguments": {
                    "messages": [{ "role": "user", "content": "hello" }]
                }
            })),
        };
        let resp = handle_jsonrpc(Arc::clone(&state), req, "test".to_string())
            .await
            .unwrap();
        let result = resp.result.unwrap();
        assert_ne!(result.get("isError").and_then(Value::as_bool), Some(true));
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("mcp-ok"));

        // 2. Dead upstream port -> clean MCP error + ServiceStatus::Error
        server_handle.abort();
        // Unique non-ephemeral port: cannot be re-assigned to a concurrent test.
        let dead_port = crate::test_support::unique_free_port();
        {
            let mut services = state.services.write().await;
            let rt = services.get_mut(&ServiceId::QwenVl).unwrap();
            rt.status = ServiceStatus::Running;
            rt.tunnel_connected = true;
            rt.local_port = dead_port;
        }
        let err_req = JsonRpcRequest {
            jsonrpc: Some("2.0".to_string()),
            id: Some(json!(11)),
            method: "tools/call".to_string(),
            params: Some(json!({
                "name": "colab_chat",
                "arguments": {
                    "messages": [{ "role": "user", "content": "hello" }]
                }
            })),
        };
        let err_resp = handle_jsonrpc(Arc::clone(&state), err_req, "test".to_string())
            .await
            .unwrap();
        let err_result = err_resp.result.unwrap();
        assert_eq!(
            err_result.get("isError").and_then(Value::as_bool),
            Some(true)
        );
        let rt_after = state
            .services
            .read()
            .await
            .get(&ServiceId::QwenVl)
            .unwrap()
            .clone();
        assert_eq!(rt_after.status, ServiceStatus::Error);
        assert!(!rt_after.tunnel_connected);
    }

    /// An MCP tool call must keep its service marked in flight for the whole upstream request
    /// so the idle watchdog never stops the VM mid-call, and stamp the finish time afterwards.
    #[tokio::test]
    async fn mcp_chat_tool_call_is_tracked_in_flight_until_it_finishes() {
        use axum::routing::post;
        use axum::{Json, Router};

        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let (entered_h, release_h) = (Arc::clone(&entered), Arc::clone(&release));
        let mock_worker = Router::new()
            .route(
                "/health",
                axum::routing::get(|| async {
                    Json(json!({"status": "ok", "service": "qwen_vl", "loaded": true, "stage": "ready", "percent": 100.0}))
                }),
            )
            .route(
            "/v1/chat/completions",
            post(move || {
                let (entered, release) = (Arc::clone(&entered_h), Arc::clone(&release_h));
                async move {
                    entered.notify_one();
                    release.notified().await;
                    Json(json!({
                        "choices": [{"index": 0, "message": {"role": "assistant", "content": "slow-ok"}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
                    }))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_port = listener.local_addr().unwrap().port();
        let server_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_worker).await;
        });

        let state = AppState::new(AppConfig {
            auto_wake: false,
            mcp_require_approval: false,
            ..Default::default()
        });
        {
            let mut services = state.services.write().await;
            let rt = services.get_mut(&ServiceId::QwenVl).unwrap();
            rt.status = ServiceStatus::Running;
            rt.tunnel_connected = true;
            rt.local_port = mock_port;
            rt.active_model_id = Some("qwen25-vl-7b".to_string());
        }
        assert_eq!(state.request_activity(ServiceId::QwenVl).in_flight, 0);

        let req = JsonRpcRequest {
            jsonrpc: Some("2.0".to_string()),
            id: Some(json!(20)),
            method: "tools/call".to_string(),
            params: Some(json!({
                "name": "colab_chat",
                "arguments": { "messages": [{ "role": "user", "content": "hello" }] }
            })),
        };
        let call_state = Arc::clone(&state);
        let call =
            tokio::spawn(async move { handle_jsonrpc(call_state, req, "test".to_string()).await });

        tokio::time::timeout(std::time::Duration::from_secs(10), entered.notified())
            .await
            .expect("upstream request must start");
        let mid = state.request_activity(ServiceId::QwenVl);
        assert_eq!(mid.in_flight, 1, "MCP tool call must count as in flight");
        assert!(mid.last_finished_at.is_none());

        release.notify_one();
        let resp = call.await.unwrap().unwrap();
        let text = resp.result.unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(text.contains("slow-ok"));
        let after = state.request_activity(ServiceId::QwenVl);
        assert_eq!(after.in_flight, 0);
        assert!(after.last_finished_at.is_some());
        server_handle.abort();
    }

    #[test]
    fn tool_schema_enums_are_generated_from_service_and_gpu_enums() {
        let tools = mcp_tool_definitions();
        let tool = |name: &str| {
            tools
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("{name}"))
                .clone()
        };
        let all_services: Vec<Value> = ServiceId::all().iter().map(|s| json!(s.as_str())).collect();
        for name in ["colab_list_models", "colab_start_service", "colab_stop_service"] {
            assert_eq!(
                tool(name)["inputSchema"]["properties"]["service"]["enum"],
                Value::Array(all_services.clone()),
                "{name}"
            );
        }
        let add_enum = tool("colab_add_model")["inputSchema"]["properties"]["service"]["enum"].clone();
        let custom: Vec<Value> = ServiceId::all()
            .iter()
            .filter(|s| s.accepts_custom_models())
            .map(|s| json!(s.as_str()))
            .collect();
        assert_eq!(add_enum, Value::Array(custom));
        assert!(!add_enum.as_array().unwrap().contains(&json!("blender")));
        assert_eq!(add_enum.as_array().unwrap().len(), ServiceId::all().len() - 1);
        assert!(tool("colab_start_service")["description"]
            .as_str()
            .unwrap()
            .contains("`blender`"));

        let all_gpus: Vec<Value> = GpuType::all().iter().map(|g| json!(g.as_cli_arg())).collect();
        assert!(all_gpus.contains(&json!("G4")));
        let mut gpu_enums = 0;
        for t in tools.as_array().unwrap() {
            for (_, prop) in t["inputSchema"]["properties"].as_object().unwrap() {
                if prop.get("enum").is_some() && prop["enum"].as_array().unwrap().contains(&json!("T4")) {
                    assert_eq!(prop["enum"], Value::Array(all_gpus.clone()), "{}", t["name"]);
                    gpu_enums += 1;
                }
            }
        }
        assert_eq!(gpu_enums, 5);
    }

    #[tokio::test]
    async fn colab_add_model_rejects_blender_with_stable_error_code() {
        let state = AppState::new(AppConfig::default());
        for svc in ["blender", "3d"] {
            let err = dispatch_tool(
                &state,
                "colab_add_model",
                &json!({"id": "my-blender", "service": svc, "name": "x", "hf_repo": "blender/9.9.9", "recommended_gpu": "L4"}),
            )
            .await
            .unwrap_err();
            assert_eq!(
                crate::errors::ErrorCode::classify(&err),
                crate::errors::ErrorCode::BlenderModelNotAllowed,
                "{err}"
            );
        }
        assert!(state.config.read().await.custom_models.is_empty());
    }

    #[tokio::test]
    async fn colab_start_service_refuses_blender_without_api_key() {
        let state = AppState::new(AppConfig::default());
        assert!(state.config.read().await.api_key.is_none());
        let err = dispatch_tool(&state, "colab_start_service", &json!({"service": "blender"}))
            .await
            .unwrap_err();
        assert_eq!(err, BLENDER_MCP_START_NEEDS_API_KEY_MESSAGE);
        let rt = state.services.read().await[&ServiceId::Blender].clone();
        assert_eq!(rt.status, ServiceStatus::Sleeping, "nothing was started");
    }

    #[test]
    fn preview_json_truncates_safely_on_utf8_char_boundaries() {
        // Test multi-byte UTF-8 chars ('ş', 'ğ', 4-byte emoji '🚀') straddling 500 and 600 byte offsets
        for prefix_pad in ["", "a", "ab", "abc"] {
            let text_500 = format!("{prefix_pad}{}", "ş".repeat(300));
            let p500 = preview_json(&json!({ "text": text_500 }), 500);
            assert!(p500.ends_with("..."));
            assert!(p500.len() <= 503);

            let text_600 = format!("{prefix_pad}{}{}", "ğ".repeat(250), "🚀".repeat(50));
            let p600 = preview_json(&json!({ "text": text_600 }), 600);
            assert!(p600.ends_with("..."));
            assert!(p600.len() <= 603);
        }
        assert_eq!(preview_json(&json!({ "k": "ş" }), 0), "...");
    }

    #[tokio::test]
    async fn mcp_tools_call_handles_multibyte_turkish_straddling_500_and_600_bytes() {
        use axum::routing::{get, post};
        use axum::{Json, Router};

        let long_reply = format!("Yanıt: {}{}", "ğ".repeat(320), "🚀".repeat(20));
        let reply_clone = long_reply.clone();

        let mock_worker = Router::new()
            .route(
                "/health",
                get(|| async {
                    Json(json!({
                        "status": "ok",
                        "service": "qwen_vl",
                        "model": "qwen25-vl-7b",
                        "loaded": true,
                        "stage": "ready",
                        "percent": 100.0,
                        "detail": "ready",
                        "error": null,
                        "device": "cpu"
                    }))
                }),
            )
            .route(
                "/v1/chat/completions",
                post(move || {
                    let reply = reply_clone.clone();
                    async move {
                        Json(json!({
                            "id": "chatcmpl-utf8",
                            "choices": [{
                                "index": 0,
                                "message": { "role": "assistant", "content": reply },
                                "finish_reason": "stop"
                            }],
                            "usage": { "prompt_tokens": 10, "completion_tokens": 20, "total_tokens": 30 }
                        }))
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_port = listener.local_addr().unwrap().port();
        let server_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_worker).await;
        });

        let state = AppState::new(AppConfig {
            auto_wake: false,
            mcp_require_approval: false,
            ..Default::default()
        });
        {
            let mut services = state.services.write().await;
            let rt = services.get_mut(&ServiceId::QwenVl).unwrap();
            rt.status = ServiceStatus::Running;
            rt.tunnel_connected = true;
            rt.local_port = mock_port;
            rt.active_model_id = Some("qwen25-vl-7b".to_string());
        }

        // Prompt of 300x 'ş' (~600 UTF-8 bytes) crosses byte index 500 inside arguments preview
        let req = JsonRpcRequest {
            jsonrpc: Some("2.0".to_string()),
            id: Some(json!(42)),
            method: "tools/call".to_string(),
            params: Some(json!({
                "name": "colab_chat",
                "arguments": {
                    "messages": [{ "role": "user", "content": "ş".repeat(300) }]
                }
            })),
        };
        let resp = handle_jsonrpc(Arc::clone(&state), req, "test-utf8".to_string())
            .await
            .expect("handle_jsonrpc returns response without panicking");
        let result = resp.result.unwrap();
        assert_ne!(result.get("isError").and_then(Value::as_bool), Some(true));
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Yanıt:"));

        let runs = state.get_mcp_activity(None).await;
        assert_eq!(runs.len(), 1);
        assert!(runs[0].arguments_preview.ends_with("..."));
        assert!(runs[0].result_preview.as_deref().unwrap().ends_with("..."));

        server_handle.abort();
    }

    #[tokio::test]
    async fn colab_generate_image_forwards_negative_prompt_and_reference_images_and_keeps_b64_out_of_recipe() {
        use axum::{routing::post, Json, Router};
        use tokio::sync::Mutex;

        let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
        let captured_clone = Arc::clone(&captured);

        let fake_png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nmock");
        let resp_b64 = fake_png.clone();

        let app = Router::new()
            .route(
                "/health",
                axum::routing::get(|| async { Json(json!({ "status": "ok" })) }),
            )
            .route(
                "/v1/images/generations",
                post(move |Json(body): Json<Value>| {
                    let cap = Arc::clone(&captured_clone);
                    let img = resp_b64.clone();
                    async move {
                        *cap.lock().await = Some(body);
                        Json(json!({ "data": [{ "b64_json": img }] }))
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let cfg = AppConfig {
            mcp_require_approval: false,
            ..Default::default()
        };
        let state = AppState::new(cfg);
        {
            let mut services = state.services.write().await;
            let rt = services.get_mut(&ServiceId::Flux).unwrap();
            rt.status = ServiceStatus::Running;
            rt.tunnel_connected = true;
            rt.local_port = port;
        }

        let tmp_ref = std::env::temp_dir().join(format!("colab-ref-{}.png", Uuid::new_v4()));
        std::fs::write(&tmp_ref, b"file-ref-bytes").unwrap();
        let file_b64 = base64::engine::general_purpose::STANDARD.encode(b"file-ref-bytes");
        let inline_data_uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(b"inline-ref-bytes")
        );

        let req = JsonRpcRequest {
            jsonrpc: Some("2.0".to_string()),
            id: Some(json!(7)),
            method: "tools/call".to_string(),
            params: Some(json!({
                "name": "colab_generate_image",
                "arguments": {
                    "prompt": "a red fox",
                    "negative_prompt": "  blurry, low quality  ",
                    "reference_images": [inline_data_uri],
                    "reference_image_paths": [tmp_ref.to_string_lossy().to_string()]
                }
            })),
        };

        let resp = handle_jsonrpc(Arc::clone(&state), req, "test-img-refs".to_string())
            .await
            .unwrap();
        let _ = std::fs::remove_file(&tmp_ref);
        server.abort();

        let result = resp.result.unwrap();
        assert_ne!(result.get("isError").and_then(Value::as_bool), Some(true));

        let sent = captured.lock().await.clone().expect("worker received payload");
        assert_eq!(sent["negative_prompt"], "blurry, low quality");
        let sent_refs = sent["reference_images"].as_array().unwrap();
        assert_eq!(sent_refs.len(), 2);
        assert_eq!(sent_refs[0].as_str().unwrap(), inline_data_uri);
        assert_eq!(sent_refs[1].as_str().unwrap(), file_b64);

        let runs = state.get_mcp_activity(None).await;
        assert_eq!(runs.len(), 1);
        let recipe = runs[0].replay_recipe.as_ref().unwrap();
        assert_eq!(recipe["negative_prompt"], "blurry, low quality");
        assert_eq!(recipe["reference_image_count"], 2);
        let recipe_str = serde_json::to_string(recipe).unwrap();
        assert!(!recipe_str.contains(&file_b64), "raw base64 leaked into replay_recipe");
        assert!(!recipe_str.contains("inline-ref-bytes"));
    }

    #[cfg(unix)]
    #[test]
    fn reference_image_fifo_is_rejected_without_waiting_for_a_writer() {
        let path = std::env::temp_dir().join(format!("colab-ref-{}.fifo", Uuid::new_v4()));
        assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
        let args = json!({ "reference_image_paths": [&path] });
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let _ = tx.send(parse_generate_image_extras(&args));
        });
        let result = rx.recv_timeout(Duration::from_secs(3));
        // Unblock a regressed blocking open before joining the reader.
        let _rescue = result.is_err().then(|| {
            std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap()
        });
        reader.join().unwrap();
        std::fs::remove_file(path).unwrap();
        let err = result.expect("opening a FIFO blocked").unwrap_err();
        assert!(err.contains("not a regular file"), "{err}");
    }

    #[test]
    fn parse_generate_image_extras_rejects_invalid_inputs_before_vm_wake() {
        let valid_b64 = base64::engine::general_purpose::STANDARD.encode(b"img");
        // > 4 images rejected
        let err = parse_generate_image_extras(&json!({
            "reference_images": [valid_b64, valid_b64, valid_b64, valid_b64, valid_b64]
        }))
        .unwrap_err();
        assert!(err.contains("Maximum allowed is 4"), "{err}");

        // Invalid base64 rejected
        let err = parse_generate_image_extras(&json!({
            "reference_images": ["not!valid!base64!!!"]
        }))
        .unwrap_err();
        assert!(err.contains("not valid base64"), "{err}");

        // Missing file rejected
        let err = parse_generate_image_extras(&json!({
            "reference_image_paths": ["/nonexistent/path/does-not-exist.png"]
        }))
        .unwrap_err();
        assert!(err.contains("Failed to read reference image"), "{err}");

        // Non-regular file (directory) rejected before reading
        let dir_path = std::env::temp_dir().to_string_lossy().to_string();
        let err = parse_generate_image_extras(&json!({
            "reference_image_paths": [dir_path]
        }))
        .unwrap_err();
        assert!(err.contains("not a regular file"), "{err}");

        // Non-string negative_prompt rejected
        let err = parse_generate_image_extras(&json!({
            "negative_prompt": 123
        }))
        .unwrap_err();
        assert!(err.contains("negative_prompt"), "{err}");

        // Blank negative_prompt omitted cleanly
        let (neg, refs) = parse_generate_image_extras(&json!({
            "negative_prompt": "   ",
            "reference_images": ["", "  "]
        }))
        .unwrap();
        assert_eq!(neg, None);
        assert!(refs.is_empty());
    }

    #[tokio::test]
    async fn mcp_router_accepts_bodies_larger_than_2mb() {
        let state = AppState::new(AppConfig::default());
        let app = crate::api::build_mcp_router(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // 3 MiB JSON-RPC payload exceeds Axum's default 2 MiB DefaultBodyLimit.
        let big_pad = "a".repeat(3 * 1024 * 1024);
        let body = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "ping",
            "params": { "pad": big_pad }
        }))
        .unwrap();

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .post(format!("http://127.0.0.1:{port}/mcp"))
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        server.abort();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
    }

    #[tokio::test]
    async fn stdio_bridge_forwards_requests_concurrently_and_drains_on_eof() {
        use axum::{routing::post, Json, Router};

        let app = Router::new().route(
            "/mcp",
            post(|Json(body): Json<Value>| async move {
                let id = body["id"].clone();
                if id == json!(1) {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Json(json!({ "jsonrpc": "2.0", "id": id, "result": { "ok": true } }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let (tx, rx) = tokio::sync::mpsc::channel(8);
        tx.send(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#.to_string())
            .await
            .unwrap();
        tx.send(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#.to_string())
            .await
            .unwrap();
        drop(tx); // EOF right away to test drain too

        let out = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let endpoint = format!("http://127.0.0.1:{port}/mcp");
        run_stdio_bridge_with_io(client, rx, Arc::clone(&out), move || (endpoint.clone(), None))
            .await;
        server.abort();

        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2, "both requests must drain before exit: {text}");
        assert_eq!(
            lines[0]["id"],
            json!(2),
            "fast request #2 must finish before slow request #1: {text}"
        );
        assert_eq!(lines[1]["id"], json!(1));
    }

    #[tokio::test]
    async fn stdio_bridge_wraps_non_2xx_text_response_as_single_line_jsonrpc_error() {
        use axum::{http::StatusCode, routing::post, Router};

        let app = Router::new().route(
            "/mcp",
            post(|| async { (StatusCode::PAYLOAD_TOO_LARGE, "line1\nline2 too large") }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let (tx, rx) = tokio::sync::mpsc::channel(4);
        tx.send(r#"{"jsonrpc":"2.0","id":9,"method":"tools/call"}"#.to_string())
            .await
            .unwrap();
        drop(tx);

        let out = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let endpoint = format!("http://127.0.0.1:{port}/mcp");
        run_stdio_bridge_with_io(client, rx, Arc::clone(&out), move || (endpoint.clone(), None))
            .await;
        server.abort();

        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1, "response must stay single-line NDJSON: {text}");
        let parsed: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(parsed["id"], json!(9));
        assert!(parsed["error"]["message"]
            .as_str()
            .unwrap()
            .contains("413"));
    }

    #[tokio::test]
    async fn stdio_bridge_aborts_drain_on_broken_stdout() {
        use axum::{routing::post, Json, Router};

        struct BrokenWriter;
        impl Write for BrokenWriter {
            fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "broken"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "broken"))
            }
        }

        let app = Router::new().route(
            "/mcp",
            post(|Json(body): Json<Value>| async move {
                let id = body["id"].clone();
                if id == json!(1) {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
                Json(json!({ "jsonrpc": "2.0", "id": id, "result": {} }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let (tx, rx) = tokio::sync::mpsc::channel(4);
        tx.send(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#.to_string())
            .await
            .unwrap();
        tx.send(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#.to_string())
            .await
            .unwrap();
        drop(tx);

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let endpoint = format!("http://127.0.0.1:{port}/mcp");
        tokio::time::timeout(
            Duration::from_secs(3),
            run_stdio_bridge_with_io(
                client,
                rx,
                Arc::new(std::sync::Mutex::new(BrokenWriter)),
                move || (endpoint.clone(), None),
            ),
        )
        .await
        .expect("broken stdout must abort slow in-flight drain instead of hanging");
        server.abort();
    }
}
