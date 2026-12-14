use crate::gateway::{
    current_request_id, ensure_service_ready, log_not_ready, mark_upstream_error, render_error,
    scope_request_id, with_request_id,
};
use crate::config::ServiceId;
use crate::state::AppState;
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use futures_util::stream::{self, StreamExt};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

pub async fn list_models(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    // Blender builds are not chat models (managed through /blender/v1).
    let catalog: Vec<_> = state
        .get_catalog()
        .await
        .into_iter()
        .filter(|m| m.service != ServiceId::Blender)
        .collect();
    let first_id = catalog.first().map(|m| Value::String(m.id.clone())).unwrap_or(Value::Null);
    let last_id = catalog.last().map(|m| Value::String(m.id.clone())).unwrap_or(Value::Null);

    let data: Vec<Value> = catalog
        .into_iter()
        .map(|m| {
            json!({
                "id": m.id,
                "type": "model",
                "display_name": m.name,
                "created_at": "2026-01-01T00:00:00Z",
            })
        })
        .collect();

    Json(json!({
        "data": data,
        "has_more": false,
        "first_id": first_id,
        "last_id": last_id,
    }))
}

pub async fn count_tokens(body: Bytes) -> Response {
    let req: Value = match serde_json::from_slice::<Value>(&body) {
        Ok(v) if v.is_object() => v,
        Ok(_) => {
            return render_error(
                true,
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                "Request body must be a JSON object.",
            );
        }
        Err(e) => {
            return render_error(
                true,
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                &format!("Invalid JSON body: {e}"),
            );
        }
    };

    let input_tokens = estimate_input_tokens(&req);
    (StatusCode::OK, Json(json!({ "input_tokens": input_tokens }))).into_response()
}

pub async fn messages(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let req: Value = match serde_json::from_slice::<Value>(&body) {
        Ok(v) if v.is_object() => v,
        Ok(_) => {
            return render_error(
                true,
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                "Request body must be a JSON object.",
            );
        }
        Err(e) => {
            return render_error(
                true,
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                &format!("Invalid JSON body: {e}"),
            );
        }
    };

    let default_model = {
        let cfg = state.config.read().await;
        cfg.services
            .get(&ServiceId::QwenVl)
            .map(|s| s.selected_model_id.clone())
            .unwrap_or_else(|| "qwen38-27b".to_string())
    };

    let (openai_req, req_model, is_stream) =
        match translate_anthropic_request(&req, &default_model) {
            Ok(res) => res,
            Err(err_msg) => {
                return render_error(true, StatusCode::BAD_REQUEST, "invalid_request_error", &err_msg);
            }
        };

    let estimated_input_tokens = estimate_input_tokens(&req);

    // Only requests that pass validation and actually reach the VM count as activity
    // for the idle-timeout watchdog.
    let guard = state.begin_request(ServiceId::QwenVl);
    let resp = forward_messages(state, openai_req, req_model, is_stream, estimated_input_tokens).await;
    crate::gateway::hold_until_body_done(resp, guard)
}

async fn forward_messages(
    state: Arc<AppState>,
    openai_req: Value,
    req_model: String,
    is_stream: bool,
    estimated_input_tokens: u64,
) -> Response {

    let (initial_status, auto_wake) = {
        let services = state.services.read().await;
        let status = services
            .get(&ServiceId::QwenVl)
            .map(|r| r.status)
            .unwrap_or(crate::state::ServiceStatus::Sleeping);
        let auto_wake = state.config.read().await.auto_wake;
        (status, auto_wake)
    };

    if is_stream && initial_status != crate::state::ServiceStatus::Running && auto_wake {
        let upstream_body = match serde_json::to_vec(&openai_req) {
            Ok(bytes) => Bytes::from(bytes),
            Err(e) => {
                return render_error(
                    true,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "api_error",
                    &format!("Failed to serialize translated request: {e}"),
                );
            }
        };
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(32);
        let wake_state = Arc::clone(&state);
        tokio::spawn(scope_request_id(current_request_id(), async move {
            let wake_fut = ensure_service_ready(&wake_state, ServiceId::QwenVl);
            tokio::pin!(wake_fut);
            let mut interval = tokio::time::interval(crate::SSE_WAKE_KEEPALIVE_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let _ = tx.send(Ok(Bytes::from_static(b": waking\n\n"))).await;
            let local_port = loop {
                tokio::select! {
                    res = &mut wake_fut => {
                        match res {
                            Ok(port) => break port,
                            Err(err) => {
                                log_not_ready(ServiceId::QwenVl, &err);
                                let payload = json!({
                                    "type": "error",
                                    "error": {
                                        "type": "api_error",
                                        "message": err.message,
                                    }
                                });
                                let frame = format!("event: error\ndata: {payload}\n\n");
                                let _ = tx.send(Ok(Bytes::from(frame))).await;
                                return;
                            }
                        }
                    }
                    _ = interval.tick() => {
                        if tx.send(Ok(Bytes::from_static(b": waking\n\n"))).await.is_err() {
                            return;
                        }
                    }
                }
            };

            let url = format!("http://127.0.0.1:{local_port}/v1/chat/completions");
            let timeout_secs = crate::env_check::upstream_timeout_secs();
            let req_builder = with_request_id(
                wake_state
                    .http_client
                    .post(&url)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(upstream_body),
            );
            let send_res = tokio::time::timeout(
                std::time::Duration::from_secs(timeout_secs),
                req_builder.send(),
            )
            .await;
            let upstream_resp = match send_res {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => {
                    let err_msg = format!(
                        "Upstream worker `{}` unreachable at {url}: {e}",
                        ServiceId::QwenVl
                    );
                    mark_upstream_error(&wake_state, ServiceId::QwenVl, err_msg.clone()).await;
                    let payload = json!({"type": "error", "error": {"type": "api_error", "message": err_msg}});
                    let _ = tx
                        .send(Ok(Bytes::from(format!("event: error\ndata: {payload}\n\n"))))
                        .await;
                    return;
                }
                Err(_) => {
                    let err_msg =
                        format!("Upstream streaming headers timed out after {timeout_secs}s");
                    mark_upstream_error(&wake_state, ServiceId::QwenVl, err_msg.clone()).await;
                    let payload = json!({"type": "error", "error": {"type": "api_error", "message": err_msg}});
                    let _ = tx
                        .send(Ok(Bytes::from(format!("event: error\ndata: {payload}\n\n"))))
                        .await;
                    return;
                }
            };

            wake_state.touch_activity(ServiceId::QwenVl).await;
            let mut sse_stream = Box::pin(translate_openai_sse_stream(
                upstream_resp.bytes_stream(),
                req_model,
                estimated_input_tokens,
            ));
            while let Some(item) = sse_stream.next().await {
                if tx.send(item).await.is_err() {
                    return;
                }
            }
        }));

        let stream = stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        });
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from_stream(stream))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let local_port = match ensure_service_ready(&state, ServiceId::QwenVl).await {
        Ok(port) => port,
        Err(err) => {
            log_not_ready(ServiceId::QwenVl, &err);
            return render_error(true, err.status, err.code, &err.message);
        }
    };

    let upstream_body = match serde_json::to_vec(&openai_req) {
        Ok(bytes) => Bytes::from(bytes),
        Err(e) => {
            return render_error(
                true,
                StatusCode::INTERNAL_SERVER_ERROR,
                "api_error",
                &format!("Failed to serialize translated request: {e}"),
            );
        }
    };

    let url = format!("http://127.0.0.1:{local_port}/v1/chat/completions");
    let mut req_builder = with_request_id(
        state
            .http_client
            .post(&url)
            .header(header::CONTENT_TYPE, "application/json")
            .body(upstream_body),
    );

    let timeout_secs = crate::env_check::upstream_timeout_secs();
    if !is_stream {
        req_builder = req_builder.timeout(std::time::Duration::from_secs(timeout_secs));
    }

    let send_res = if is_stream {
        match tokio::time::timeout(std::time::Duration::from_secs(timeout_secs), req_builder.send())
            .await
        {
            Ok(res) => res.map_err(|e| (e.is_timeout(), e.to_string())),
            Err(_) => Err((
                true,
                format!("Upstream streaming headers timed out after {timeout_secs}s"),
            )),
        }
    } else {
        req_builder
            .send()
            .await
            .map_err(|e| (e.is_timeout(), e.to_string()))
    };

    let upstream_resp = match send_res {
        Ok(r) => r,
        Err((is_timeout, err_text)) => {
            let err_msg =
                format!("Upstream worker `{}` unreachable at {url}: {err_text}", ServiceId::QwenVl);
            mark_upstream_error(&state, ServiceId::QwenVl, err_msg.clone()).await;
            let status = if is_timeout {
                StatusCode::GATEWAY_TIMEOUT
            } else {
                StatusCode::BAD_GATEWAY
            };
            let code = if is_timeout {
                "upstream_timeout"
            } else {
                "upstream_unreachable"
            };
            return render_error(true, status, code, &err_msg);
        }
    };

    state.touch_activity(ServiceId::QwenVl).await;

    let upstream_status = StatusCode::from_u16(upstream_resp.status().as_u16())
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);

    if !upstream_status.is_success() {
        let raw_err = upstream_resp.text().await.unwrap_or_default();
        let extracted_msg = serde_json::from_str::<Value>(&raw_err)
            .ok()
            .and_then(|v| {
                v.pointer("/error/message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if raw_err.trim().is_empty() {
                    format!("Upstream returned HTTP {upstream_status}")
                } else {
                    raw_err
                }
            });
        return render_error(true, upstream_status, "upstream_error", &extracted_msg);
    }

    if !is_stream {
        let openai_bytes = match upstream_resp.bytes().await {
            Ok(b) => b,
            Err(e) => {
                return render_error(
                    true,
                    StatusCode::BAD_GATEWAY,
                    "upstream_error",
                    &format!("Failed to read upstream response: {e}"),
                );
            }
        };
        let openai_json: Value = match serde_json::from_slice(&openai_bytes) {
            Ok(v) => v,
            Err(e) => {
                return render_error(
                    true,
                    StatusCode::BAD_GATEWAY,
                    "upstream_error",
                    &format!("Upstream returned invalid JSON: {e}"),
                );
            }
        };
        let translated = translate_openai_response(&openai_json, &req_model, estimated_input_tokens);
        return (StatusCode::OK, Json(translated)).into_response();
    }

    let sse_stream = translate_openai_sse_stream(
        upstream_resp.bytes_stream(),
        req_model,
        estimated_input_tokens,
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(sse_stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn count_chars_in_value(val: &Value) -> usize {
    match val {
        Value::Null => 0,
        Value::Bool(b) => if *b { 4 } else { 5 },
        Value::Number(n) => n.to_string().len(),
        Value::String(s) => s.chars().count(),
        Value::Array(arr) => arr.iter().map(count_chars_in_value).sum(),
        Value::Object(map) => map
            .iter()
            .filter(|(k, _)| k.as_str() != "cache_control")
            .map(|(k, v)| k.chars().count() + count_chars_in_value(v))
            .sum(),
    }
}

pub fn estimate_input_tokens(req: &Value) -> u64 {
    let mut total_chars = 0usize;
    if let Some(sys) = req.get("system") {
        total_chars += count_chars_in_value(sys);
    }
    if let Some(msgs) = req.get("messages") {
        total_chars += count_chars_in_value(msgs);
    }
    if let Some(tools) = req.get("tools") {
        total_chars += count_chars_in_value(tools);
    }
    if total_chars == 0 {
        0
    } else {
        ((total_chars as f64 / 3.5).ceil() as u64).max(1)
    }
}

fn extract_text_from_system(sys: &Value) -> Result<Option<String>, String> {
    match sys {
        Value::Null => Ok(None),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(s.clone()))
            }
        }
        Value::Array(blocks) => {
            let mut parts = Vec::new();
            for block in blocks {
                let Some(obj) = block.as_object() else {
                    return Err("system content blocks must be JSON objects.".to_string());
                };
                if obj.get("type").and_then(Value::as_str) == Some("text") {
                    if let Some(txt) = obj.get("text").and_then(Value::as_str) {
                        if !txt.trim().is_empty() {
                            parts.push(txt.to_string());
                        }
                    }
                }
            }
            if parts.is_empty() {
                Ok(None)
            } else {
                Ok(Some(parts.join("\n\n")))
            }
        }
        _ => Err("system must be a string or an array of text blocks.".to_string()),
    }
}

fn extract_tool_result_content(raw: Option<&Value>) -> String {
    let Some(val) = raw else {
        return String::new();
    };
    match val {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(arr) => {
            let mut texts = Vec::new();
            for item in arr {
                if let Some(obj) = item.as_object() {
                    if obj.get("type").and_then(Value::as_str) == Some("text") {
                        if let Some(t) = obj.get("text").and_then(Value::as_str) {
                            texts.push(t.to_string());
                        }
                    } else if let Some(t) = obj.get("text").and_then(Value::as_str) {
                        texts.push(t.to_string());
                    } else {
                        texts.push(item.to_string());
                    }
                } else if let Some(s) = item.as_str() {
                    texts.push(s.to_string());
                } else {
                    texts.push(item.to_string());
                }
            }
            texts.join("\n")
        }
        other => other.to_string(),
    }
}

pub fn translate_anthropic_request(
    req: &Value,
    default_model: &str,
) -> Result<(Value, String, bool), String> {
    let obj = req
        .as_object()
        .ok_or_else(|| "Request body must be a JSON object.".to_string())?;

    let max_tokens = obj
        .get("max_tokens")
        .and_then(Value::as_u64)
        .filter(|&n| n >= 1)
        .ok_or_else(|| "max_tokens is required and must be a positive integer.".to_string())?;

    let raw_messages = obj
        .get("messages")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
        .ok_or_else(|| "messages is required and must be a non-empty array.".to_string())?;

    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_model)
        .to_string();

    let is_stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);

    let mut openai_messages: Vec<Value> = Vec::new();

    if let Some(sys) = obj.get("system") {
        if let Some(sys_text) = extract_text_from_system(sys)? {
            openai_messages.push(json!({
                "role": "system",
                "content": sys_text,
            }));
        }
    }

    for (idx, msg) in raw_messages.iter().enumerate() {
        let msg_obj = msg
            .as_object()
            .ok_or_else(|| format!("messages[{idx}] must be a JSON object."))?;
        let role = msg_obj
            .get("role")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("messages[{idx}].role must be a string."))?;

        if role != "user" && role != "assistant" {
            return Err(format!(
                "messages[{idx}].role '{role}' is invalid; expected 'user' or 'assistant'."
            ));
        }

        let content_val = msg_obj.get("content").unwrap_or(&Value::Null);
        match (role, content_val) {
            ("assistant", Value::String(s)) => {
                openai_messages.push(json!({
                    "role": "assistant",
                    "content": s,
                }));
            }
            ("assistant", Value::Null) => {
                openai_messages.push(json!({
                    "role": "assistant",
                    "content": "",
                }));
            }
            ("assistant", Value::Array(blocks)) => {
                let mut text_parts: Vec<String> = Vec::new();
                let mut tool_calls: Vec<Value> = Vec::new();
                for block in blocks {
                    let Some(b) = block.as_object() else {
                        return Err(format!("messages[{idx}].content blocks must be objects."));
                    };
                    match b.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(txt) = b.get("text").and_then(Value::as_str) {
                                text_parts.push(txt.to_string());
                            }
                        }
                        Some("tool_use") => {
                            let tc_id = b
                                .get("id")
                                .and_then(Value::as_str)
                                .filter(|s| !s.trim().is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| {
                                    format!("toolu_{}", uuid::Uuid::new_v4().simple())
                                });
                            let name = b
                                .get("name")
                                .and_then(Value::as_str)
                                .filter(|s| !s.trim().is_empty())
                                .ok_or_else(|| {
                                    format!("messages[{idx}] tool_use block requires 'name'.")
                                })?;
                            let input_val = b.get("input").cloned().unwrap_or_else(|| json!({}));
                            let args_str =
                                serde_json::to_string(&input_val).unwrap_or_else(|_| "{}".to_string());
                            tool_calls.push(json!({
                                "id": tc_id,
                                "type": "function",
                                "function": {
                                    "name": name,
                                    "arguments": args_str,
                                }
                            }));
                        }
                        Some("thinking") | Some("redacted_thinking") => {
                            // Strip Claude thinking blocks when forwarding to OpenAI worker
                        }
                        _ => {}
                    }
                }
                let mut out_msg = Map::new();
                out_msg.insert("role".to_string(), Value::String("assistant".to_string()));
                out_msg.insert("content".to_string(), Value::String(text_parts.join("\n")));
                if !tool_calls.is_empty() {
                    out_msg.insert("tool_calls".to_string(), Value::Array(tool_calls));
                }
                openai_messages.push(Value::Object(out_msg));
            }
            ("user", Value::String(s)) => {
                openai_messages.push(json!({
                    "role": "user",
                    "content": s,
                }));
            }
            ("user", Value::Null) => {
                openai_messages.push(json!({
                    "role": "user",
                    "content": "",
                }));
            }
            ("user", Value::Array(blocks)) => {
                let mut content_blocks: Vec<Value> = Vec::new();
                let mut text_only_parts: Vec<String> = Vec::new();
                let mut has_image = false;

                for block in blocks {
                    let Some(b) = block.as_object() else {
                        return Err(format!("messages[{idx}].content blocks must be objects."));
                    };
                    match b.get("type").and_then(Value::as_str) {
                        Some("tool_result") => {
                            let tool_use_id = b
                                .get("tool_use_id")
                                .and_then(Value::as_str)
                                .filter(|s| !s.trim().is_empty())
                                .ok_or_else(|| {
                                    format!("messages[{idx}] tool_result block requires 'tool_use_id'.")
                                })?;
                            let content_str = extract_tool_result_content(b.get("content"));
                            openai_messages.push(json!({
                                "role": "tool",
                                "tool_call_id": tool_use_id,
                                "content": content_str,
                            }));
                        }
                        Some("text") => {
                            if let Some(txt) = b.get("text").and_then(Value::as_str) {
                                text_only_parts.push(txt.to_string());
                                content_blocks.push(json!({
                                    "type": "text",
                                    "text": txt,
                                }));
                            }
                        }
                        Some("image") => {
                            let source = b
                                .get("source")
                                .and_then(Value::as_object)
                                .ok_or_else(|| {
                                    format!("messages[{idx}] image block requires 'source' object.")
                                })?;
                            let src_type = source
                                .get("type")
                                .and_then(Value::as_str)
                                .unwrap_or("base64");
                            let url = if src_type == "base64" {
                                let media_type = source
                                    .get("media_type")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.trim().is_empty())
                                    .ok_or_else(|| {
                                        format!("messages[{idx}] base64 image requires 'media_type'.")
                                    })?;
                                let data = source
                                    .get("data")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.trim().is_empty())
                                    .ok_or_else(|| {
                                        format!("messages[{idx}] base64 image requires 'data'.")
                                    })?;
                                format!("data:{media_type};base64,{data}")
                            } else if src_type == "url" {
                                source
                                    .get("url")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.trim().is_empty())
                                    .ok_or_else(|| {
                                        format!("messages[{idx}] url image requires 'url'.")
                                    })?
                                    .to_string()
                            } else {
                                return Err(format!(
                                    "messages[{idx}] unsupported image source type '{src_type}'."
                                ));
                            };
                            has_image = true;
                            content_blocks.push(json!({
                                "type": "image_url",
                                "image_url": { "url": url },
                            }));
                        }
                        _ => {}
                    }
                }

                if has_image {
                    openai_messages.push(json!({
                        "role": "user",
                        "content": content_blocks,
                    }));
                } else if !content_blocks.is_empty() {
                    openai_messages.push(json!({
                        "role": "user",
                        "content": text_only_parts.join("\n"),
                    }));
                }
            }
            (_, _) => {
                return Err(format!(
                    "messages[{idx}].content must be a string or an array of content blocks."
                ));
            }
        }
    }

    let mut out = Map::new();
    out.insert("model".to_string(), Value::String(model.clone()));
    out.insert("messages".to_string(), Value::Array(openai_messages));
    out.insert("max_tokens".to_string(), json!(max_tokens));
    out.insert("stream".to_string(), Value::Bool(is_stream));

    if is_stream {
        out.insert("stream_options".to_string(), json!({ "include_usage": true }));
    }
    if let Some(temp) = obj.get("temperature").and_then(Value::as_f64) {
        out.insert("temperature".to_string(), json!(temp));
    }
    if let Some(top_p) = obj.get("top_p").and_then(Value::as_f64) {
        out.insert("top_p".to_string(), json!(top_p));
    }
    if let Some(stop_seqs) = obj.get("stop_sequences").and_then(Value::as_array) {
        let stops: Vec<Value> = stop_seqs
            .iter()
            .filter_map(|v| v.as_str().map(|s| Value::String(s.to_string())))
            .collect();
        if !stops.is_empty() {
            out.insert("stop".to_string(), Value::Array(stops));
        }
    }
    if let Some(tools) = obj.get("tools").and_then(Value::as_array) {
        if !tools.is_empty() {
            let mut oai_tools = Vec::with_capacity(tools.len());
            for (i, t) in tools.iter().enumerate() {
                let Some(t_obj) = t.as_object() else {
                    return Err(format!("tools[{i}] must be a JSON object."));
                };
                let name = t_obj
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| format!("tools[{i}].name is required."))?;
                let mut fn_obj = Map::new();
                fn_obj.insert("name".to_string(), Value::String(name.to_string()));
                if let Some(desc) = t_obj.get("description").and_then(Value::as_str) {
                    fn_obj.insert("description".to_string(), Value::String(desc.to_string()));
                }
                let params = t_obj
                    .get("input_schema")
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                fn_obj.insert("parameters".to_string(), params);
                oai_tools.push(json!({
                    "type": "function",
                    "function": Value::Object(fn_obj),
                }));
            }
            out.insert("tools".to_string(), Value::Array(oai_tools));
        }
    }
    if let Some(tc) = obj.get("tool_choice") {
        if let Some(tc_obj) = tc.as_object() {
            match tc_obj.get("type").and_then(Value::as_str) {
                Some("auto") => {
                    out.insert("tool_choice".to_string(), Value::String("auto".to_string()));
                }
                Some("any") => {
                    out.insert(
                        "tool_choice".to_string(),
                        Value::String("required".to_string()),
                    );
                }
                Some("none") => {
                    out.insert("tool_choice".to_string(), Value::String("none".to_string()));
                }
                Some("tool") => {
                    if let Some(name) = tc_obj.get("name").and_then(Value::as_str) {
                        out.insert(
                            "tool_choice".to_string(),
                            json!({
                                "type": "function",
                                "function": { "name": name }
                            }),
                        );
                    }
                }
                _ => {}
            }
        }
    }

    // Explicitly stripped Anthropic-only fields: metadata, cache_control, thinking, top_k, service_tier
    Ok((Value::Object(out), model, is_stream))
}

fn parse_tool_input_object(args_str: &str) -> Value {
    let trimmed = args_str.trim();
    if trimmed.is_empty() {
        return json!({});
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::Object(map)) => Value::Object(map),
        Ok(other) => json!({ "value": other }),
        Err(_) => json!({ "raw": trimmed }),
    }
}

pub fn translate_openai_response(
    openai_json: &Value,
    fallback_model: &str,
    estimated_input_tokens: u64,
) -> Value {
    let msg_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
    let model = openai_json
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or(fallback_model);

    let choice = openai_json.pointer("/choices/0");
    let message = choice.and_then(|c| c.get("message"));

    let mut content: Vec<Value> = Vec::new();
    if let Some(text) = message
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
    {
        if !text.is_empty() {
            content.push(json!({
                "type": "text",
                "text": text,
            }));
        }
    }

    let mut has_tool_use = false;
    if let Some(tool_calls) = message
        .and_then(|m| m.get("tool_calls"))
        .and_then(Value::as_array)
    {
        for tc in tool_calls {
            let id = tc
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("toolu_{}", uuid::Uuid::new_v4().simple()));
            let name = tc
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let args_str = tc
                .pointer("/function/arguments")
                .and_then(Value::as_str)
                .unwrap_or("{}");
            let input = parse_tool_input_object(args_str);
            has_tool_use = true;
            content.push(json!({
                "type": "tool_use",
                "id": id,
                "name": name,
                "input": input,
            }));
        }
    }

    if content.is_empty() {
        content.push(json!({
            "type": "text",
            "text": "",
        }));
    }

    let finish_reason = choice
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str);

    let stop_reason = match finish_reason {
        Some("tool_calls") => "tool_use",
        Some("length") => "max_tokens",
        _ if has_tool_use => "tool_use",
        _ => "end_turn",
    };

    let input_tokens = openai_json
        .pointer("/usage/prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(estimated_input_tokens)
        .max(1);
    let output_tokens = openai_json
        .pointer("/usage/completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .max(1);

    json!({
        "id": msg_id,
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": content,
        "stop_reason": stop_reason,
        "stop_sequence": Value::Null,
        "usage": {
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
        }
    })
}

#[derive(Default)]
struct PendingToolCall {
    id: Option<String>,
    name: String,
    arguments: String,
}

struct SseTranslatorState<S> {
    upstream: S,
    upstream_done: bool,
    line_buf: Vec<u8>,
    out_queue: VecDeque<Bytes>,
    msg_id: String,
    model: String,
    started: bool,
    finished: bool,
    next_block_index: usize,
    open_text_block: Option<usize>,
    active_tool_block: Option<(usize, usize)>, // (openai_tool_index, anthropic_block_index)
    pending_tools: BTreeMap<usize, PendingToolCall>,
    any_block_opened: bool,
    saw_tool_call: bool,
    stop_reason: Option<String>,
    input_tokens: u64,
    output_tokens: u64,
}

fn sse_frame(event_name: &str, payload: &Value) -> Bytes {
    let serialized = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    Bytes::from(format!("event: {event_name}\ndata: {serialized}\n\n"))
}

impl<S> SseTranslatorState<S> {
    fn ensure_started(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        let payload = json!({
            "type": "message_start",
            "message": {
                "id": self.msg_id,
                "type": "message",
                "role": "assistant",
                "content": [],
                "model": self.model,
                "stop_reason": Value::Null,
                "stop_sequence": Value::Null,
                "usage": {
                    "input_tokens": self.input_tokens.max(1),
                    "output_tokens": 0,
                }
            }
        });
        self.out_queue.push_back(sse_frame("message_start", &payload));
    }

    fn flush_tool_blocks(&mut self) {
        if let Some((_, idx)) = self.active_tool_block.take() {
            self.out_queue.push_back(sse_frame(
                "content_block_stop",
                &json!({ "type": "content_block_stop", "index": idx }),
            ));
        }
        let pending = std::mem::take(&mut self.pending_tools);
        for (_, tc) in pending {
            let idx = self.next_block_index;
            self.next_block_index += 1;
            self.any_block_opened = true;
            self.saw_tool_call = true;
            let tc_id = tc
                .id
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("toolu_{}", uuid::Uuid::new_v4().simple()));
            self.out_queue.push_back(sse_frame(
                "content_block_start",
                &json!({
                    "type": "content_block_start",
                    "index": idx,
                    "content_block": {
                        "type": "tool_use",
                        "id": tc_id,
                        "name": tc.name,
                        "input": {}
                    }
                }),
            ));
            if !tc.arguments.is_empty() {
                self.out_queue.push_back(sse_frame(
                    "content_block_delta",
                    &json!({
                        "type": "content_block_delta",
                        "index": idx,
                        "delta": {
                            "type": "input_json_delta",
                            "partial_json": tc.arguments
                        }
                    }),
                ));
            }
            self.out_queue.push_back(sse_frame(
                "content_block_stop",
                &json!({ "type": "content_block_stop", "index": idx }),
            ));
        }
    }

    fn close_open_blocks(&mut self) {
        if let Some(idx) = self.open_text_block.take() {
            self.out_queue.push_back(sse_frame(
                "content_block_stop",
                &json!({ "type": "content_block_stop", "index": idx }),
            ));
        }
        self.flush_tool_blocks();
    }

    fn finish_stream(&mut self) {
        if self.finished {
            return;
        }
        self.ensure_started();
        self.close_open_blocks();
        if !self.any_block_opened {
            let idx = self.next_block_index;
            self.next_block_index += 1;
            self.any_block_opened = true;
            self.out_queue.push_back(sse_frame(
                "content_block_start",
                &json!({
                    "type": "content_block_start",
                    "index": idx,
                    "content_block": { "type": "text", "text": "" }
                }),
            ));
            self.out_queue.push_back(sse_frame(
                "content_block_stop",
                &json!({ "type": "content_block_stop", "index": idx }),
            ));
        }
        let final_stop_reason = if self.saw_tool_call
            && self.stop_reason.as_deref() != Some("max_tokens")
        {
            "tool_use".to_string()
        } else {
            self.stop_reason
                .clone()
                .unwrap_or_else(|| "end_turn".to_string())
        };
        self.out_queue.push_back(sse_frame(
            "message_delta",
            &json!({
                "type": "message_delta",
                "delta": {
                    "stop_reason": final_stop_reason,
                    "stop_sequence": Value::Null,
                },
                "usage": {
                    "output_tokens": self.output_tokens.max(1),
                }
            }),
        ));
        self.out_queue
            .push_back(sse_frame("message_stop", &json!({ "type": "message_stop" })));
        self.finished = true;
    }

    fn process_line(&mut self, raw_line: &[u8]) {
        if self.finished {
            return;
        }
        let line = String::from_utf8_lossy(raw_line);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            return;
        }
        let Some(rest) = trimmed.strip_prefix("data:") else {
            return;
        };
        let payload_str = rest.trim();
        if payload_str.is_empty() {
            return;
        }
        if payload_str == "[DONE]" {
            self.finish_stream();
            return;
        }

        let Ok(chunk) = serde_json::from_str::<Value>(payload_str) else {
            return;
        };

        self.ensure_started();

        if let Some(m) = chunk.get("model").and_then(Value::as_str) {
            if !m.is_empty() {
                self.model = m.to_string();
            }
        }
        if let Some(comp_tok) = chunk.pointer("/usage/completion_tokens").and_then(Value::as_u64) {
            self.output_tokens = comp_tok;
        }
        if let Some(prompt_tok) = chunk.pointer("/usage/prompt_tokens").and_then(Value::as_u64) {
            self.input_tokens = prompt_tok;
        }

        let choice = chunk.pointer("/choices/0");
        let finish_reason = choice
            .and_then(|c| c.get("finish_reason"))
            .and_then(Value::as_str);

        if chunk.get("error").is_some_and(|v| !v.is_null()) || finish_reason == Some("error") {
            self.close_open_blocks();
            let err_obj = chunk.get("error").filter(|v| v.is_object());
            let err_type = err_obj
                .and_then(|e| e.get("type"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(|t| match t {
                    "server_error" | "internal_error" => "api_error",
                    "invalid_request_error" => "invalid_request_error",
                    "rate_limit_error" => "rate_limit_error",
                    "overloaded_error" => "overloaded_error",
                    other => other,
                })
                .unwrap_or("api_error");
            let err_msg = err_obj
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| chunk.get("error").and_then(Value::as_str))
                .unwrap_or("Upstream stream failed during generation.");
            let err_payload = json!({
                "type": "error",
                "error": {
                    "type": err_type,
                    "message": err_msg,
                }
            });
            self.out_queue.push_back(sse_frame("error", &err_payload));
            self.finished = true;
            return;
        }

        let Some(choice) = choice else {
            return;
        };

        if let Some(fr) = finish_reason {
            match fr {
                "tool_calls" | "tool_use" => self.stop_reason = Some("tool_use".to_string()),
                "length" => self.stop_reason = Some("max_tokens".to_string()),
                "stop" if self.stop_reason.is_none() => {
                    self.stop_reason = Some("end_turn".to_string());
                }
                _ => {}
            }
        }

        let Some(delta) = choice.get("delta") else {
            return;
        };

        if let Some(text) = delta.get("content").and_then(Value::as_str) {
            if !text.is_empty() {
                if self.active_tool_block.is_some() || !self.pending_tools.is_empty() {
                    self.flush_tool_blocks();
                }
                let block_idx = match self.open_text_block {
                    Some(idx) => idx,
                    None => {
                        let idx = self.next_block_index;
                        self.next_block_index += 1;
                        self.open_text_block = Some(idx);
                        self.any_block_opened = true;
                        self.out_queue.push_back(sse_frame(
                            "content_block_start",
                            &json!({
                                "type": "content_block_start",
                                "index": idx,
                                "content_block": { "type": "text", "text": "" }
                            }),
                        ));
                        idx
                    }
                };
                self.out_queue.push_back(sse_frame(
                    "content_block_delta",
                    &json!({
                        "type": "content_block_delta",
                        "index": block_idx,
                        "delta": { "type": "text_delta", "text": text }
                    }),
                ));
                self.output_tokens += 1;
            }
        }

        if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for tc in tool_calls {
                let tc_idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                if let Some(text_idx) = self.open_text_block.take() {
                    self.out_queue.push_back(sse_frame(
                        "content_block_stop",
                        &json!({ "type": "content_block_stop", "index": text_idx }),
                    ));
                }
                match self.active_tool_block {
                    Some((cur_tc_idx, cur_block_idx)) if cur_tc_idx == tc_idx => {
                        if let Some(args) = tc.pointer("/function/arguments").and_then(Value::as_str)
                        {
                            if !args.is_empty() {
                                self.out_queue.push_back(sse_frame(
                                    "content_block_delta",
                                    &json!({
                                        "type": "content_block_delta",
                                        "index": cur_block_idx,
                                        "delta": {
                                            "type": "input_json_delta",
                                            "partial_json": args
                                        }
                                    }),
                                ));
                                self.output_tokens += 1;
                            }
                        }
                    }
                    Some((_, _)) => {
                        self.saw_tool_call = true;
                        let entry = self.pending_tools.entry(tc_idx).or_default();
                        if let Some(id) = tc
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                        {
                            if entry.id.is_none() {
                                entry.id = Some(id.to_string());
                            }
                        }
                        if let Some(name) = tc
                            .pointer("/function/name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            if entry.name.is_empty() {
                                entry.name = name.to_string();
                            }
                        }
                        if let Some(args) = tc.pointer("/function/arguments").and_then(Value::as_str)
                        {
                            if !args.is_empty() {
                                entry.arguments.push_str(args);
                                self.output_tokens += 1;
                            }
                        }
                    }
                    None => {
                        let idx = self.next_block_index;
                        self.next_block_index += 1;
                        let tc_id = tc
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("toolu_{}", uuid::Uuid::new_v4().simple()));
                        let tc_name = tc
                            .pointer("/function/name")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        self.active_tool_block = Some((tc_idx, idx));
                        self.any_block_opened = true;
                        self.saw_tool_call = true;
                        self.out_queue.push_back(sse_frame(
                            "content_block_start",
                            &json!({
                                "type": "content_block_start",
                                "index": idx,
                                "content_block": {
                                    "type": "tool_use",
                                    "id": tc_id,
                                    "name": tc_name,
                                    "input": {}
                                }
                            }),
                        ));
                        if let Some(args) = tc.pointer("/function/arguments").and_then(Value::as_str)
                        {
                            if !args.is_empty() {
                                self.out_queue.push_back(sse_frame(
                                    "content_block_delta",
                                    &json!({
                                        "type": "content_block_delta",
                                        "index": idx,
                                        "delta": {
                                            "type": "input_json_delta",
                                            "partial_json": args
                                        }
                                    }),
                                ));
                                self.output_tokens += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    fn drain_complete_lines(&mut self) {
        while let Some(pos) = self.line_buf.iter().position(|&b| b == b'\n') {
            let mut line: Vec<u8> = self.line_buf.drain(..=pos).collect();
            while line.last().is_some_and(|&b| b == b'\n' || b == b'\r') {
                line.pop();
            }
            self.process_line(&line);
        }
    }
}

pub fn translate_openai_sse_stream<S, E>(
    upstream: S,
    model: String,
    estimated_input_tokens: u64,
) -> impl futures_util::Stream<Item = Result<Bytes, std::io::Error>> + Send
where
    S: futures_util::Stream<Item = Result<Bytes, E>> + Unpin + Send,
    E: std::fmt::Display + Send,
{
    let mut init_state = SseTranslatorState {
        upstream,
        upstream_done: false,
        line_buf: Vec::new(),
        out_queue: VecDeque::new(),
        msg_id: format!("msg_{}", uuid::Uuid::new_v4().simple()),
        model,
        started: false,
        finished: false,
        next_block_index: 0,
        open_text_block: None,
        active_tool_block: None,
        pending_tools: BTreeMap::new(),
        any_block_opened: false,
        saw_tool_call: false,
        stop_reason: None,
        input_tokens: estimated_input_tokens.max(1),
        output_tokens: 0,
    };
    init_state.ensure_started();

    stream::unfold(init_state, |mut st| async move {
        loop {
            if let Some(frame) = st.out_queue.pop_front() {
                return Some((Ok(frame), st));
            }
            if st.finished && st.upstream_done {
                return None;
            }
            if st.upstream_done {
                if !st.line_buf.is_empty() {
                    let rem = std::mem::take(&mut st.line_buf);
                    st.process_line(&rem);
                }
                st.finish_stream();
                if let Some(frame) = st.out_queue.pop_front() {
                    return Some((Ok(frame), st));
                }
                return None;
            }

            match st.upstream.next().await {
                Some(Ok(chunk)) => {
                    if !st.finished {
                        st.line_buf.extend_from_slice(&chunk);
                        st.drain_complete_lines();
                    }
                }
                Some(Err(err)) => {
                    st.upstream_done = true;
                    let err_payload = json!({
                        "type": "error",
                        "error": {
                            "type": "api_error",
                            "message": format!("Upstream stream interrupted: {err}")
                        }
                    });
                    st.out_queue.push_back(sse_frame("error", &err_payload));
                    st.finished = true;
                }
                None => {
                    st.upstream_done = true;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sse_translator_emits_error_and_omits_end_turn_on_midstream_worker_error() {
        let chunks: Vec<Result<Bytes, std::io::Error>> = vec![
            Ok(Bytes::from(
                "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Partial \"},\"finish_reason\":null}]}\n\n",
            )),
            Ok(Bytes::from(
                "data: {\"id\":\"c1\",\"error\":{\"message\":\"CUDA out of memory\",\"type\":\"server_error\"},\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"error\"}]}\n\n",
            )),
            Ok(Bytes::from("data: [DONE]\n\n")),
        ];

        let stream = translate_openai_sse_stream(
            futures_util::stream::iter(chunks),
            "huihui-qwen38-27b-abliterated".to_string(),
            12,
        );
        let collected: Vec<Bytes> = stream
            .map(|r| r.expect("stream frame"))
            .collect()
            .await;
        let sse_text = String::from_utf8(collected.concat()).expect("valid utf8 sse");

        assert!(sse_text.contains("event: message_start"));
        assert!(sse_text.contains("event: content_block_start"));
        assert!(sse_text.contains("\"text\":\"Partial \""));
        assert!(sse_text.contains("event: content_block_stop"));
        assert!(sse_text.contains("event: error"));
        assert!(sse_text.contains("\"type\":\"api_error\""));
        assert!(sse_text.contains("CUDA out of memory"));
        assert!(!sse_text.contains("end_turn"));
        assert!(!sse_text.contains("event: message_stop"));
    }

    #[tokio::test]
    async fn sse_translator_handles_finish_reason_error_without_error_object_or_done() {
        let chunks: Vec<Result<Bytes, std::io::Error>> = vec![Ok(Bytes::from(
            "data: {\"id\":\"c2\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"error\"}]}\n\n",
        ))];

        let stream = translate_openai_sse_stream(
            futures_util::stream::iter(chunks),
            "huihui-qwen38-27b-abliterated".to_string(),
            8,
        );
        let collected: Vec<Bytes> = stream
            .map(|r| r.expect("stream frame"))
            .collect()
            .await;
        let sse_text = String::from_utf8(collected.concat()).expect("valid utf8 sse");

        assert!(sse_text.contains("event: error"));
        assert!(sse_text.contains("Upstream stream failed during generation."));
        assert!(!sse_text.contains("end_turn"));
        assert!(!sse_text.contains("event: message_stop"));
    }
}
