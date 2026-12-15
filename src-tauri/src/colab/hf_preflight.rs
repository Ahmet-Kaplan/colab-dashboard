//! Bounded, redirect-free Hugging Face access preflight and remote worker HF error normalization.
//!
//! Gated models (`requires_hf_token: true`) are checked locally BEFORE any Colab VM allocation,
//! machine adoption, retries, or CU billing:
//! 1. Missing or blank token is rejected locally with zero network requests.
//! 2. When a token is present, we verify it against canonical `https://huggingface.co` (production
//!    never accepts an environment URL override) with `redirect::Policy::none()` so the token is
//!    never leaked to redirects and no model weights are downloaded.
//! 3. Verification uses two bounded requests:
//!    - `GET /api/whoami-v2` to verify token validity.
//!    - `GET /api/models/{owner}/{name}/auth-check` to verify repository & gated license access.

use crate::config::{ModelEntry, ServiceId};
use crate::errors::{
    HF_ACCESS_DENIED_PREFIX, HF_PREFLIGHT_FAILED_PREFIX, HF_REPO_NOT_FOUND_PREFIX,
    HF_TOKEN_INVALID_PREFIX, HF_TOKEN_REQUIRED_PREFIX, HF_TOKEN_SCOPE_PREFIX,
};
use std::time::Duration;

pub const DEFAULT_HF_API_BASE_URL: &str = "https://huggingface.co";
const PREFLIGHT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PREFLIGHT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const WHOAMI_MAX_BODY_BYTES: usize = 64 * 1024;
const AUTH_CHECK_MAX_BODY_BYTES: usize = 4 * 1024;

#[cfg(test)]
static TEST_HF_API_BASE_URL: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[cfg(test)]
pub(crate) struct TestHfBaseGuard {
    prev: Option<String>,
}

#[cfg(test)]
impl Drop for TestHfBaseGuard {
    fn drop(&mut self) {
        let mut guard = TEST_HF_API_BASE_URL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = self.prev.take();
    }
}

/// Injects a loopback Hugging Face base URL for unit/integration tests only.
#[cfg(test)]
pub(crate) fn set_test_hf_base_url(url: &str) -> TestHfBaseGuard {
    let mut guard = TEST_HF_API_BASE_URL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let prev = guard.replace(url.to_string());
    TestHfBaseGuard { prev }
}

/// Validates a canonical `owner/name` Hugging Face repository ID.
pub(crate) fn parse_hf_repo_id(repo: &str) -> Result<(&str, &str), String> {
    let trimmed = repo.trim();
    if trimmed.is_empty()
        || trimmed.contains("://")
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('\\')
    {
        return Err(format!(
            "{HF_REPO_NOT_FOUND_PREFIX}: `{trimmed}` is not a valid Hugging Face repository id."
        ));
    }
    let mut parts = trimmed.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(format!(
            "{HF_REPO_NOT_FOUND_PREFIX}: `{trimmed}` is not a valid Hugging Face repository id."
        ));
    };
    let valid_seg = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    if !valid_seg(owner) || !valid_seg(name) {
        return Err(format!(
            "{HF_REPO_NOT_FOUND_PREFIX}: `{trimmed}` is not a valid Hugging Face repository id."
        ));
    }
    Ok((owner, name))
}

/// Validates that a Hugging Face base URL is canonical `https://huggingface.co` (or loopback in tests).
#[cfg(test)]
pub(crate) fn validate_hf_base_url(raw: &str, allow_loopback: bool) -> Result<(String, bool), String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| {
        format!(
            "{HF_PREFLIGHT_FAILED_PREFIX}: configured Hugging Face endpoint is not a valid URL."
        )
    })?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(format!(
            "{HF_PREFLIGHT_FAILED_PREFIX}: refusing Hugging Face endpoint with embedded credentials."
        ));
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]" | "::1");
    let allowed = match parsed.scheme() {
        "https" => host == "huggingface.co" || (allow_loopback && is_loopback),
        "http" => allow_loopback && is_loopback,
        _ => false,
    };
    if !allowed {
        return Err(format!(
            "{HF_PREFLIGHT_FAILED_PREFIX}: refusing to send Hugging Face token to untrusted host."
        ));
    }
    Ok((trimmed.to_string(), is_loopback))
}

#[cfg(not(test))]
fn resolve_hf_base_url() -> Result<(String, bool), String> {
    // Production always talks exclusively to canonical HTTPS huggingface.co.
    Ok((DEFAULT_HF_API_BASE_URL.to_string(), false))
}

#[cfg(test)]
fn resolve_hf_base_url() -> Result<(String, bool), String> {
    let injected = TEST_HF_API_BASE_URL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    match injected {
        Some(val) if !val.trim().is_empty() => validate_hf_base_url(&val, true),
        _ => Ok((DEFAULT_HF_API_BASE_URL.to_string(), false)),
    }
}

fn build_preflight_client(is_loopback: bool) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(PREFLIGHT_CONNECT_TIMEOUT)
        .timeout(PREFLIGHT_REQUEST_TIMEOUT)
        .user_agent("colab-dashboard");
    if is_loopback {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|e| {
        format!(
            "{HF_PREFLIGHT_FAILED_PREFIX}: could not initialize HTTP client ({}).",
            e.without_url()
        )
    })
}

fn header_lower(resp: &reqwest::Response, name: &str) -> String {
    resp.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn hf_token_required_error(model_name: &str, hf_repo: &str) -> String {
    format!(
        "{HF_TOKEN_REQUIRED_PREFIX} for `{model_name}` (`{hf_repo}`). Add your token in Settings → Model access → Hugging Face and accept the model license on Hugging Face."
    )
}

fn hf_token_invalid_error(hf_repo: &str) -> String {
    format!(
        "{HF_TOKEN_INVALID_PREFIX} for `{hf_repo}`. Check or regenerate your token in Settings → Model access → Hugging Face."
    )
}

fn hf_token_scope_error(hf_repo: &str) -> String {
    format!(
        "{HF_TOKEN_SCOPE_PREFIX} for `{hf_repo}`. Enable \"Read access to contents of all public gated repos you can access\" on your fine-grained token (or use a Read token) and update it in Settings → Model access → Hugging Face."
    )
}

fn hf_access_denied_error(hf_repo: &str) -> String {
    format!(
        "{HF_ACCESS_DENIED_PREFIX} for `{hf_repo}`. Open the model page on Hugging Face and accept its license terms."
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WhoamiTokenScope {
    Classic,
    FineGrainedAllowsGatedRead,
    FineGrainedMissingGatedRead,
    Unknown,
}

async fn read_bounded_body(mut resp: reqwest::Response, max_bytes: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        let remaining = max_bytes.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        buf.extend_from_slice(&chunk[..take]);
        if buf.len() >= max_bytes {
            break;
        }
    }
    buf
}

/// Inspects `/api/whoami-v2` JSON to determine whether the token is a fine-grained token that
/// lacks both global public-gated-repo read access (`canReadGatedRepos: false`) and a matching
/// scoped read permission for `owner/name`.
fn parse_whoami_token_scope(body: &[u8], owner: &str, name: &str) -> WhoamiTokenScope {
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(body) else {
        return WhoamiTokenScope::Unknown;
    };
    let Some(access_token) = val.pointer("/auth/accessToken") else {
        return WhoamiTokenScope::Unknown;
    };
    let role = access_token
        .get("role")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let fine_grained = access_token.get("fineGrained").filter(|v| v.is_object());
    let is_fine_grained = role.eq_ignore_ascii_case("fineGrained") || fine_grained.is_some();
    if !is_fine_grained {
        return if role.eq_ignore_ascii_case("read") || role.eq_ignore_ascii_case("write") {
            WhoamiTokenScope::Classic
        } else {
            WhoamiTokenScope::Unknown
        };
    }

    let Some(fg) = fine_grained else {
        return WhoamiTokenScope::Unknown;
    };

    if fg.get("canReadGatedRepos").and_then(|v| v.as_bool()) == Some(true) {
        return WhoamiTokenScope::FineGrainedAllowsGatedRead;
    }

    let canonical_repo = format!("{owner}/{name}");
    let has_scoped_read = fg
        .get("scoped")
        .and_then(|v| v.as_array())
        .is_some_and(|entries| {
            entries.iter().any(|entry| {
                let perms_ok = entry
                    .get("permissions")
                    .and_then(|v| v.as_array())
                    .is_some_and(|perms| {
                        perms.iter().filter_map(|p| p.as_str()).any(|p| {
                            p.eq_ignore_ascii_case("repo.content.read")
                                || p.eq_ignore_ascii_case("repo.write")
                        })
                    });
                if !perms_ok {
                    return false;
                }
                let Some(entity) = entry.get("entity") else {
                    return false;
                };
                let entity_name = entity.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let entity_type = entity.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if entity_name.eq_ignore_ascii_case(&canonical_repo) {
                    return entity_type.is_empty() || entity_type.eq_ignore_ascii_case("model");
                }
                if entity_name.eq_ignore_ascii_case(owner) {
                    return entity_type.eq_ignore_ascii_case("org")
                        || entity_type.eq_ignore_ascii_case("user");
                }
                false
            })
        });

    if has_scoped_read {
        return WhoamiTokenScope::FineGrainedAllowsGatedRead;
    }

    if fg.get("canReadGatedRepos").and_then(|v| v.as_bool()) == Some(false) {
        WhoamiTokenScope::FineGrainedMissingGatedRead
    } else {
        WhoamiTokenScope::Unknown
    }
}

fn is_fine_grained_scope_text(lower: &str) -> bool {
    lower.contains("fine-grained")
        || lower.contains("finegrained")
        || lower.contains("public gated repositories")
        || lower.contains("public gated repos")
        || lower.contains("enable access to public gated")
        || (lower.contains("token settings")
            && (lower.contains("gated") || lower.contains("repository") || lower.contains("permission")))
        || lower.contains("token does not have")
        || lower.contains("insufficient permissions")
}

fn is_explicit_license_gate_text(lower: &str) -> bool {
    lower.contains("not in the authorized list")
        || lower.contains("ask for access")
        || lower.contains("request access")
        || lower.contains("accept its license")
        || lower.contains("accept the license")
        || lower.contains("awaiting")
        || lower.contains("pending approval")
}

fn hf_repo_not_found_error(hf_repo: &str) -> String {
    format!(
        "{HF_REPO_NOT_FOUND_PREFIX}: `{hf_repo}` does not exist on Hugging Face or is private without token permission."
    )
}

fn hf_preflight_transient_error(hf_repo: &str, detail: &str) -> String {
    format!("{HF_PREFLIGHT_FAILED_PREFIX} for `{hf_repo}`: {detail}")
}

/// Checks gated Hugging Face model access before any VM allocation or adoption.
/// Public models (`!requires_hf_token`) and Blender pass through untouched.
pub(crate) async fn preflight_hf_model_access(
    service: ServiceId,
    model: &ModelEntry,
    hf_token: Option<&str>,
) -> Result<(), String> {
    if service == ServiceId::Blender || !model.requires_hf_token {
        return Ok(());
    }
    let token = hf_token
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| hf_token_required_error(&model.name, &model.hf_repo))?;

    let (base_url, is_loopback) = resolve_hf_base_url()?;
    preflight_hf_model_access_with_base(&base_url, is_loopback, model, token).await
}

pub(crate) async fn preflight_hf_model_access_with_base(
    base_url: &str,
    is_loopback: bool,
    model: &ModelEntry,
    token: &str,
) -> Result<(), String> {
    let (owner, name) = parse_hf_repo_id(&model.hf_repo)?;
    let canonical_repo = format!("{owner}/{name}");
    let client = build_preflight_client(is_loopback)?;

    // Step 1: Validate the token itself via `/api/whoami-v2`.
    let whoami_url = format!("{base_url}/api/whoami-v2");
    let whoami_resp = client
        .get(&whoami_url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| {
            hf_preflight_transient_error(
                &canonical_repo,
                &format!("could not reach Hugging Face ({}). Retry shortly.", e.without_url()),
            )
        })?;
    let token_scope = match whoami_resp.status().as_u16() {
        200 => {
            let body = read_bounded_body(whoami_resp, WHOAMI_MAX_BODY_BYTES).await;
            parse_whoami_token_scope(&body, owner, name)
        }
        401 | 403 => return Err(hf_token_invalid_error(&canonical_repo)),
        429 => {
            return Err(hf_preflight_transient_error(
                &canonical_repo,
                "Hugging Face rate-limited the access check (HTTP 429). Retry shortly.",
            ))
        }
        status => {
            return Err(hf_preflight_transient_error(
                &canonical_repo,
                &format!("Hugging Face returned HTTP {status} during token verification. Retry shortly."),
            ))
        }
    };

    // Step 2: Verify repository existence and gated access via `/api/models/{owner}/{name}/auth-check`.
    // Redirects are disabled, and only HTTP 200 authorizes starting a VM.
    let auth_check_url = format!("{base_url}/api/models/{owner}/{name}/auth-check");
    let auth_resp = client
        .get(&auth_check_url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| {
            hf_preflight_transient_error(
                &canonical_repo,
                &format!("could not verify model access ({}). Retry shortly.", e.without_url()),
            )
        })?;
    let auth_status = auth_resp.status().as_u16();
    let err_code = header_lower(&auth_resp, "x-error-code");
    let err_msg = header_lower(&auth_resp, "x-error-message");
    match auth_status {
        200 => Ok(()),
        403 => {
            let body_bytes = read_bounded_body(auth_resp, AUTH_CHECK_MAX_BODY_BYTES).await;
            let body_lower = String::from_utf8_lossy(&body_bytes).to_ascii_lowercase();
            let fine_grained_denial =
                is_fine_grained_scope_text(&err_msg) || is_fine_grained_scope_text(&body_lower);
            let explicit_license_gate = is_explicit_license_gate_text(&err_msg)
                || is_explicit_license_gate_text(&body_lower);
            if fine_grained_denial
                || (token_scope == WhoamiTokenScope::FineGrainedMissingGatedRead
                    && !explicit_license_gate)
            {
                Err(hf_token_scope_error(&canonical_repo))
            } else {
                Err(hf_access_denied_error(&canonical_repo))
            }
        }
        401 => {
            let body_bytes = read_bounded_body(auth_resp, AUTH_CHECK_MAX_BODY_BYTES).await;
            let body_lower = String::from_utf8_lossy(&body_bytes).to_ascii_lowercase();
            let fine_grained_denial =
                is_fine_grained_scope_text(&err_msg) || is_fine_grained_scope_text(&body_lower);
            if fine_grained_denial {
                return Err(hf_token_scope_error(&canonical_repo));
            }
            // `whoami-v2` already verified the token, so a repo-level 401 does not prove an
            // invalid token: it indicates either gated access denial or a private/missing repo.
            if err_code.contains("gated")
                || err_msg.contains("gated")
                || err_msg.contains("restricted")
                || err_msg.contains("authorized")
                || body_lower.contains("gated")
                || body_lower.contains("restricted")
            {
                let explicit_license_gate = is_explicit_license_gate_text(&err_msg)
                    || is_explicit_license_gate_text(&body_lower);
                if token_scope == WhoamiTokenScope::FineGrainedMissingGatedRead
                    && !explicit_license_gate
                {
                    Err(hf_token_scope_error(&canonical_repo))
                } else {
                    Err(hf_access_denied_error(&canonical_repo))
                }
            } else {
                Err(hf_repo_not_found_error(&canonical_repo))
            }
        }
        404 => Err(hf_repo_not_found_error(&canonical_repo)),
        429 => Err(hf_preflight_transient_error(
            &canonical_repo,
            "Hugging Face rate-limited the model access check (HTTP 429). Retry shortly.",
        )),
        status => Err(hf_preflight_transient_error(
            &canonical_repo,
            &format!("Hugging Face returned HTTP {status} while verifying model access. Retry shortly."),
        )),
    }
}

/// Normalizes a raw remote worker error (e.g. Python `huggingface_hub` 401/403/404 traceback)
/// into a concise, safe, actionable error message matching our structured `ErrorCode` prefixes.
/// Returns `None` for non-Hugging Face errors so they keep their existing wording.
pub(crate) fn normalize_remote_worker_hf_error(
    raw: &str,
    model_name: &str,
    hf_repo: &str,
    has_hf_token: bool,
) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let mentions_hf = lower.contains("huggingface.co")
        || lower.contains("gated repo")
        || lower.contains("gatedrepo")
        || lower.contains("repositorynotfound")
        || lower.contains("hf_hub");
    if !mentions_hf {
        return None;
    }

    if lower.contains("invalid username or password")
        || lower.contains("invalid credentials")
        || lower.contains("invalid user token")
    {
        return Some(hf_token_invalid_error(hf_repo));
    }

    if has_hf_token && is_fine_grained_scope_text(&lower) {
        return Some(hf_token_scope_error(hf_repo));
    }

    if lower.contains("gated repo")
        || lower.contains("gatedrepo")
        || lower.contains("cannot access gated")
        || (lower.contains("access to model") && lower.contains("restricted"))
    {
        if !has_hf_token {
            return Some(hf_token_required_error(model_name, hf_repo));
        }
        return Some(hf_access_denied_error(hf_repo));
    }

    if lower.contains("repository not found")
        || lower.contains("repositorynotfound")
        || lower.contains("404 client error")
    {
        return Some(hf_repo_not_found_error(hf_repo));
    }

    if lower.contains("403 client error") || lower.contains("forbidden") {
        return Some(hf_access_denied_error(hf_repo));
    }

    if lower.contains("401 client error") || lower.contains("unauthorized") {
        return Some(if has_hf_token {
            hf_token_invalid_error(hf_repo)
        } else {
            hf_token_required_error(model_name, hf_repo)
        });
    }

    None
}

const MODEL_INFO_MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
const CONFIG_JSON_MAX_BODY_BYTES: usize = 512 * 1024;

fn json_value_is_non_empty(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(_) => true,
        serde_json::Value::String(s) => !s.trim().is_empty(),
        serde_json::Value::Array(a) => !a.is_empty(),
        serde_json::Value::Object(m) => !m.is_empty(),
    }
}

fn config_json_requires_custom_code(val: &serde_json::Value) -> bool {
    val.get("auto_map").is_some_and(json_value_is_non_empty)
}

fn model_index_requires_custom_code(val: &serde_json::Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    if obj.get("custom_pipeline").is_some_and(json_value_is_non_empty) {
        return true;
    }
    obj.values().any(|entry| {
        entry.as_array().is_some_and(|arr| {
            arr.iter().any(|item| {
                item.as_str()
                    .is_some_and(|s| s.to_ascii_lowercase().ends_with(".py") || s.contains('/'))
            })
        })
    })
}

async fn fetch_hf_json_file(
    client: &reqwest::Client,
    base_url: &str,
    owner: &str,
    name: &str,
    filename: &str,
    hf_token: Option<&str>,
) -> Option<serde_json::Value> {
    let url = format!("{base_url}/{owner}/{name}/raw/main/{filename}");
    let mut req = client.get(&url);
    if let Some(tok) = hf_token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.bearer_auth(tok);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = read_bounded_body(resp, CONFIG_JSON_MAX_BODY_BYTES).await;
    serde_json::from_slice::<serde_json::Value>(&body).ok()
}

/// Inspects a Hugging Face repository (`owner/name`) for custom-model compatibility and safety.
///
/// Uses the same redirect-free bounded client as gated preflight and runs `validate_model_files`
/// on the reported repository files to reject arbitrary Python code and unsafe pickle-only weights.
pub async fn inspect_hf_model_repo(
    service: ServiceId,
    repo: &str,
    hf_token: Option<&str>,
) -> Result<super::model_validation::ModelInspectionResult, String> {
    let (base_url, is_loopback) = resolve_hf_base_url()?;
    inspect_hf_model_repo_with_base(service, repo, hf_token, &base_url, is_loopback).await
}

pub(crate) async fn inspect_hf_model_repo_with_base(
    service: ServiceId,
    repo: &str,
    hf_token: Option<&str>,
    base_url: &str,
    is_loopback: bool,
) -> Result<super::model_validation::ModelInspectionResult, String> {
    use super::model_validation::{
        recommend_gpu_from_bytes, suggest_name_from_ref, validate_model_files,
        ModelFilesValidationInput, ModelInspectionResult,
    };
    use crate::config::ModelSource;

    let trimmed = repo.trim();
    let (default_gpu, default_vram) = recommend_gpu_from_bytes(service, None);
    let make_err_result = |code: &str, reason: String, needs_token: bool| ModelInspectionResult {
        source: ModelSource::HuggingFace,
        service,
        valid: false,
        normalized_ref: trimmed.to_string(),
        drive_path: None,
        detected_format: None,
        architecture: None,
        suggested_name: suggest_name_from_ref(trimmed),
        recommended_gpu: default_gpu,
        estimated_vram_gb: default_vram,
        total_size_bytes: None,
        file_count: 0,
        supports_vision: false,
        requires_hf_token: needs_token,
        rejection_code: Some(code.to_string()),
        rejection_reason: Some(reason),
        sample_files: Vec::new(),
    };

    if !service.accepts_custom_models() {
        return Ok(make_err_result(
            "unsupported_service",
            crate::config::custom_model_not_allowed_message(service),
            false,
        ));
    }

    let (owner, name) = match parse_hf_repo_id(trimmed) {
        Ok(pair) => pair,
        Err(_) => {
            return Ok(make_err_result(
                "invalid_hf_repo",
                format!("`{trimmed}` is not a valid Hugging Face repository id (`owner/model-name`)."),
                false,
            ));
        }
    };
    let canonical = format!("{owner}/{name}");
    let client = build_preflight_client(is_loopback)?;
    let url = format!("{base_url}/api/models/{owner}/{name}?blobs=true");
    let mut req = client.get(&url);
    if let Some(tok) = hf_token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.bearer_auth(tok);
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return Ok(make_err_result(
                "network_error",
                format!("Could not reach Hugging Face ({}).", e.without_url()),
                false,
            ));
        }
    };

    let status = resp.status().as_u16();
    if status == 404 {
        return Ok(make_err_result(
            "not_found",
            format!("Hugging Face repository `{canonical}` was not found."),
            false,
        ));
    }
    if status == 401 || status == 403 {
        return Ok(make_err_result(
            "hf_auth_required",
            format!("Hugging Face repository `{canonical}` requires authentication or gated access."),
            true,
        ));
    }
    if !resp.status().is_success() {
        return Ok(make_err_result(
            "network_error",
            format!("Hugging Face returned HTTP {status} for `{canonical}`."),
            false,
        ));
    }

    let body = read_bounded_body(resp, MODEL_INFO_MAX_BODY_BYTES).await;
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&body) else {
        return Ok(make_err_result(
            "network_error",
            format!("Could not parse Hugging Face metadata for `{canonical}`."),
            false,
        ));
    };

    let gated = match json.get("gated") {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::String(s)) => !s.trim().is_empty() && s.trim() != "false",
        _ => false,
    };
    let is_private = json
        .get("private")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let requires_hf_token = gated || is_private;

    let pipeline_tag = json
        .get("pipeline_tag")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let tags_vision = json
        .get("tags")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| {
            arr.iter().any(|t| {
                t.as_str().is_some_and(|s| {
                    let lower = s.to_ascii_lowercase();
                    lower.contains("image-text-to-text")
                        || lower.contains("multimodal")
                        || lower.contains("vision")
                })
            })
        });
    let hf_vision_hint = pipeline_tag == "image-text-to-text" || tags_vision;

    let mut files: Vec<(String, Option<u64>)> = Vec::new();
    if let Some(siblings) = json.get("siblings").and_then(|v| v.as_array()) {
        for sib in siblings {
            let Some(rfilename) = sib
                .get("rfilename")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let size = sib.get("size").and_then(|v| v.as_u64());
            files.push((rfilename.to_string(), size));
        }
    }

    let architecture_of = |cfg: &serde_json::Value| {
        cfg.pointer("/architectures/0").or_else(|| cfg.get("model_type"))
            .and_then(|value| value.as_str())
            .filter(|name| !name.is_empty() && name.len() <= 128)
            .map(str::to_owned)
    };
    let mut architecture = json.get("config").and_then(architecture_of);
    let mut requires_custom_code = json
        .get("config")
        .is_some_and(config_json_requires_custom_code);

    if !requires_custom_code {
        match service {
            ServiceId::QwenVl | ServiceId::TtsTr => {
                if files
                    .iter()
                    .any(|(p, _)| p.trim_start_matches('/').eq_ignore_ascii_case("config.json"))
                {
                    if let Some(cfg_json) =
                        fetch_hf_json_file(&client, base_url, owner, name, "config.json", hf_token)
                            .await
                    {
                        architecture = architecture_of(&cfg_json).or(architecture);
                        requires_custom_code = config_json_requires_custom_code(&cfg_json);
                    }
                }
            }
            ServiceId::Flux => {
                if files
                    .iter()
                    .any(|(p, _)| p.trim_start_matches('/').eq_ignore_ascii_case("model_index.json"))
                {
                    if let Some(idx_json) = fetch_hf_json_file(
                        &client,
                        base_url,
                        owner,
                        name,
                        "model_index.json",
                        hf_token,
                    )
                    .await
                    {
                        requires_custom_code = model_index_requires_custom_code(&idx_json);
                    }
                }
            }
            ServiceId::Blender => {}
        }
    }

    let mut inspection = validate_model_files(ModelFilesValidationInput {
        service,
        source: ModelSource::HuggingFace,
        normalized_ref: canonical,
        drive_path: None,
        files: &files,
        hf_vision_hint,
        requires_hf_token,
        requires_custom_code,
    });
    inspection.architecture = architecture;
    Ok(inspection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GpuType;
    use crate::errors::ErrorCode;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn gated_bilge_model() -> ModelEntry {
        ModelEntry {
            id: "bilge-gemma3-27b-translate".to_string(),
            service: ServiceId::QwenVl,
            name: "BİLGE Gemma3 27B Translate (TÜBİTAK BİLGEM)".to_string(),
            hf_repo: "BILGEM-AI/Bilge-gemma3-27b-translate".to_string(),
            source: crate::config::ModelSource::HuggingFace,
            drive_path: None,
            model_format: None,
            recommended_gpu: GpuType::A100,
            vram_gb: 20.0,
            description_en: String::new(),
            description_tr: String::new(),
            supports_vision: true,
            supports_voice_clone: false,
            supports_image_reference: false,
            max_reference_images: 0,
            default_voice: None,
            default_language: None,
            supported_languages: Vec::new(),
            default_lora: None,
            requires_hf_token: true,
            uncensored: false,
            custom_allowed: true,
            is_custom: false,
            is_default: false,
        }
    }

    async fn spawn_mock_hf(
        handler: impl Fn(String, String, String) -> String + Send + Sync + 'static,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().unwrap().port();
        let handler = Arc::new(handler);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let mut lines = req.lines();
                    let first = lines.next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("GET").to_string();
                    let path = parts.next().unwrap_or("/").to_string();
                    let auth = lines
                        .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
                        .unwrap_or("")
                        .to_string();
                    let resp = handler(method, path, auth);
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        (format!("http://127.0.0.1:{port}"), handle)
    }

    #[test]
    fn validates_hf_repo_ids_and_base_urls() {
        assert_eq!(
            parse_hf_repo_id("BILGEM-AI/Bilge-gemma3-27b-translate").unwrap(),
            ("BILGEM-AI", "Bilge-gemma3-27b-translate")
        );
        for bad in [
            "",
            "just-one",
            "a/b/c",
            "../etc/passwd",
            "org/repo?x=1",
            "org/repo#frag",
            "https://huggingface.co/org/repo",
        ] {
            assert!(parse_hf_repo_id(bad).is_err(), "should reject {bad:?}");
        }

        // Production mode (`allow_loopback = false`) only accepts canonical HTTPS huggingface.co.
        assert!(validate_hf_base_url("https://huggingface.co", false).is_ok());
        assert!(validate_hf_base_url("http://127.0.0.1:9999", false).is_err());
        assert!(validate_hf_base_url("https://evil.example.com", false).is_err());
        assert!(validate_hf_base_url("http://huggingface.co", false).is_err());
        assert!(validate_hf_base_url("https://user:pass@huggingface.co", false).is_err());
        // Test mode (`allow_loopback = true`) allows loopback doubles only.
        assert!(validate_hf_base_url("http://127.0.0.1:9999", true).is_ok());
        assert!(validate_hf_base_url("https://evil.example.com", true).is_err());
    }

    #[tokio::test]
    async fn missing_or_blank_token_rejected_locally_without_network() {
        let model = gated_bilge_model();
        for tok in [None, Some(""), Some("   \t\n ")] {
            let err = preflight_hf_model_access(ServiceId::QwenVl, &model, tok)
                .await
                .unwrap_err();
            assert_eq!(ErrorCode::classify(&err), ErrorCode::HfTokenRequired, "{err}");
            assert!(err.contains("BILGEM-AI/Bilge-gemma3-27b-translate"), "{err}");
        }
    }

    #[tokio::test]
    async fn public_model_and_blender_skip_preflight() {
        let mut public = gated_bilge_model();
        public.requires_hf_token = false;
        assert!(preflight_hf_model_access(ServiceId::QwenVl, &public, None)
            .await
            .is_ok());

        let mut blender = gated_bilge_model();
        blender.service = ServiceId::Blender;
        assert!(preflight_hf_model_access(ServiceId::Blender, &blender, None)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn preflight_ok_on_auth_check_200_and_never_follows_redirects() {
        let redirect_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&redirect_hits);
        let (base, server) = spawn_mock_hf(move |method, path, auth| {
            if path.starts_with("/redirect-target") {
                hits_clone.fetch_add(1, Ordering::SeqCst);
                return "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_string();
            }
            assert!(auth.contains("Bearer hf_valid_token"), "missing bearer auth");
            if method == "GET" && path == "/api/whoami-v2" {
                return "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}".to_string();
            }
            if method == "GET" && path == "/api/models/BILGEM-AI/Bilge-gemma3-27b-translate/auth-check" {
                return "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK".to_string();
            }
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string()
        })
        .await;

        let model = gated_bilge_model();
        let res = preflight_hf_model_access_with_base(&base, true, &model, "hf_valid_token").await;
        assert!(res.is_ok(), "{res:?}");
        assert_eq!(redirect_hits.load(Ordering::SeqCst), 0);
        server.abort();

        // A redirect on auth-check is NOT followed and does NOT authorize the VM.
        let redirect_hits2 = Arc::new(AtomicUsize::new(0));
        let hits_clone2 = Arc::clone(&redirect_hits2);
        let (base2, server2) = spawn_mock_hf(move |_, path, _| {
            if path.starts_with("/redirect-target") {
                hits_clone2.fetch_add(1, Ordering::SeqCst);
                return "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_string();
            }
            if path == "/api/whoami-v2" {
                return "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".to_string();
            }
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: /redirect-target\r\nContent-Length: 0\r\n\r\n".to_string()
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base2, true, &model, "hf_valid_token")
            .await
            .unwrap_err();
        assert_eq!(ErrorCode::classify(&err), ErrorCode::HfPreflightFailed, "{err}");
        assert_eq!(redirect_hits2.load(Ordering::SeqCst), 0, "must never follow redirects");
        server2.abort();
    }

    #[tokio::test]
    async fn preflight_distinguishes_invalid_denied_missing_repo401_and_transient() {
        let model = gated_bilge_model();

        // 1. Invalid token (whoami 401)
        let (base, srv) = spawn_mock_hf(|_, path, _| {
            if path == "/api/whoami-v2" {
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n".to_string()
            } else {
                "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n".to_string()
            }
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base, true, &model, "hf_bad")
            .await
            .unwrap_err();
        assert_eq!(ErrorCode::classify(&err), ErrorCode::HfTokenInvalid, "{err}");
        srv.abort();

        // 2. Denied / license not accepted (whoami 200, auth-check 403)
        let (base, srv) = spawn_mock_hf(|_, path, _| {
            if path == "/api/whoami-v2" {
                return "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".to_string();
            }
            "HTTP/1.1 403 Forbidden\r\nX-Error-Code: GatedRepo\r\nContent-Length: 0\r\n\r\n".to_string()
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base, true, &model, "hf_ok")
            .await
            .unwrap_err();
        assert_eq!(ErrorCode::classify(&err), ErrorCode::HfAccessDenied, "{err}");
        srv.abort();

        // 3. Successful whoami followed by generic repo 401 -> NOT HfTokenInvalid! Reports repo not found/private.
        let (base, srv) = spawn_mock_hf(|_, path, _| {
            if path == "/api/whoami-v2" {
                return "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".to_string();
            }
            "HTTP/1.1 401 Unauthorized\r\nX-Error-Message: Invalid username or password.\r\nContent-Length: 0\r\n\r\n".to_string()
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base, true, &model, "hf_ok")
            .await
            .unwrap_err();
        assert_eq!(ErrorCode::classify(&err), ErrorCode::HfRepoNotFound, "{err}");
        srv.abort();

        // 4. Missing repo (whoami 200, auth-check 404)
        let (base, srv) = spawn_mock_hf(|_, path, _| {
            if path == "/api/whoami-v2" {
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".to_string()
            } else {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string()
            }
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base, true, &model, "hf_ok")
            .await
            .unwrap_err();
        assert_eq!(ErrorCode::classify(&err), ErrorCode::HfRepoNotFound, "{err}");
        srv.abort();

        // 5. Transient 503
        let (base, srv) = spawn_mock_hf(|_, _, _| {
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n".to_string()
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base, true, &model, "hf_ok")
            .await
            .unwrap_err();
        assert_eq!(ErrorCode::classify(&err), ErrorCode::HfPreflightFailed, "{err}");
        srv.abort();
    }

    #[test]
    fn normalizes_observed_remote_worker_hf_gated_401() {
        let observed = "401 Client Error: Unauthorized for url: https://huggingface.co/BILGEM-AI/Bilge-gemma3-27b-translate/resolve/revision/BILGE_ADDITIONAL_TERMS.txt. Cannot access gated repo for url https://huggingface.co/BILGEM-AI/Bilge-gemma3-27b-translate/resolve/revision/BILGE_ADDITIONAL_TERMS.txt. Access to model BILGEM-AI/Bilge-gemma3-27b-translate is restricted. You must have access to it and be authenticated to access it. Please log in.";
        let no_tok = normalize_remote_worker_hf_error(
            observed,
            "BİLGE Gemma3 27B Translate",
            "BILGEM-AI/Bilge-gemma3-27b-translate",
            false,
        )
        .expect("normalized");
        assert_eq!(ErrorCode::classify(&no_tok), ErrorCode::HfTokenRequired);
        assert!(!no_tok.contains("BILGE_ADDITIONAL_TERMS.txt"), "{no_tok}");

        let with_tok = normalize_remote_worker_hf_error(
            observed,
            "BİLGE Gemma3 27B Translate",
            "BILGEM-AI/Bilge-gemma3-27b-translate",
            true,
        )
        .expect("normalized");
        assert_eq!(ErrorCode::classify(&with_tok), ErrorCode::HfAccessDenied);

        assert!(normalize_remote_worker_hf_error(
            "CUDA out of memory",
            "Qwen3.8",
            "Qwen/Qwen3.8-27B",
            false
        )
        .is_none());

        let fg_403 = "403 Client Error: Forbidden for url: https://huggingface.co/BILGEM-AI/Bilge-gemma3-27b-translate/resolve/main/config.json. Please enable access to public gated repositories in your fine-grained token settings to view this repository.";
        let fg_norm = normalize_remote_worker_hf_error(
            fg_403,
            "BİLGE Gemma3 27B Translate",
            "BILGEM-AI/Bilge-gemma3-27b-translate",
            true,
        )
        .expect("normalized");
        assert_eq!(
            ErrorCode::classify(&fg_norm),
            ErrorCode::HfTokenScopeInsufficient,
            "{fg_norm}"
        );
    }

    #[tokio::test]
    async fn preflight_distinguishes_fine_grained_token_scope_vs_license_gate() {
        let model = gated_bilge_model();

        // 1. Fine-grained token with canReadGatedRepos=false and explicit HF 403 fine-grained message
        //    -> HfTokenScopeInsufficient (NOT HfAccessDenied).
        let fg_no_gated_whoami = r#"{"auth":{"type":"access_token","accessToken":{"displayName":"fg","role":"fineGrained","fineGrained":{"canReadGatedRepos":false,"global":[],"scoped":[]}}}}"#;
        let fg_403_body = r#"{"error":"Please enable access to public gated repositories in your fine-grained token settings to view this repository."}"#;
        let (base, srv) = spawn_mock_hf(move |_, path, _| {
            if path == "/api/whoami-v2" {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    fg_no_gated_whoami.len(),
                    fg_no_gated_whoami
                )
            } else {
                format!(
                    "HTTP/1.1 403 Forbidden\r\nX-Error-Code: GatedRepo\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    fg_403_body.len(),
                    fg_403_body
                )
            }
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base, true, &model, "hf_fg_no_scope")
            .await
            .unwrap_err();
        assert_eq!(
            ErrorCode::classify(&err),
            ErrorCode::HfTokenScopeInsufficient,
            "{err}"
        );
        srv.abort();

        // 2. Fine-grained token with canReadGatedRepos=false and bare 403 GatedRepo (no body)
        //    -> inferred HfTokenScopeInsufficient from whoami-v2 metadata.
        let (base, srv) = spawn_mock_hf(move |_, path, _| {
            if path == "/api/whoami-v2" {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    fg_no_gated_whoami.len(),
                    fg_no_gated_whoami
                )
            } else {
                "HTTP/1.1 403 Forbidden\r\nX-Error-Code: GatedRepo\r\nContent-Length: 0\r\n\r\n"
                    .to_string()
            }
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base, true, &model, "hf_fg_bare_403")
            .await
            .unwrap_err();
        assert_eq!(
            ErrorCode::classify(&err),
            ErrorCode::HfTokenScopeInsufficient,
            "{err}"
        );
        srv.abort();

        // 3. Fine-grained token with canReadGatedRepos=false but explicit "not in the authorized list"
        //    -> HfAccessDenied (license not accepted on the account).
        let (base, srv) = spawn_mock_hf(move |_, path, _| {
            if path == "/api/whoami-v2" {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    fg_no_gated_whoami.len(),
                    fg_no_gated_whoami
                )
            } else {
                "HTTP/1.1 403 Forbidden\r\nX-Error-Code: GatedRepo\r\nX-Error-Message: Access to model BILGEM-AI/Bilge-gemma3-27b-translate is restricted and you are not in the authorized list.\r\nContent-Length: 0\r\n\r\n"
                    .to_string()
            }
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base, true, &model, "hf_fg_unaccepted")
            .await
            .unwrap_err();
        assert_eq!(ErrorCode::classify(&err), ErrorCode::HfAccessDenied, "{err}");
        srv.abort();

        // 4. Fine-grained token with canReadGatedRepos=true + 403 GatedRepo -> HfAccessDenied.
        let fg_with_gated_whoami = r#"{"auth":{"type":"access_token","accessToken":{"displayName":"fg","role":"fineGrained","fineGrained":{"canReadGatedRepos":true,"global":[],"scoped":[]}}}}"#;
        let (base, srv) = spawn_mock_hf(move |_, path, _| {
            if path == "/api/whoami-v2" {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    fg_with_gated_whoami.len(),
                    fg_with_gated_whoami
                )
            } else {
                "HTTP/1.1 403 Forbidden\r\nX-Error-Code: GatedRepo\r\nContent-Length: 0\r\n\r\n"
                    .to_string()
            }
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base, true, &model, "hf_fg_with_scope")
            .await
            .unwrap_err();
        assert_eq!(ErrorCode::classify(&err), ErrorCode::HfAccessDenied, "{err}");
        srv.abort();

        // 5. Fine-grained token with canReadGatedRepos=false but explicit scoped repo.content.read
        //    for BILGEM-AI/Bilge-gemma3-27b-translate:
        //    - auth-check 200 -> Ok(())
        //    - auth-check 403 GatedRepo -> HfAccessDenied (license gate, not token scope).
        let fg_scoped_whoami = r#"{"auth":{"type":"access_token","accessToken":{"displayName":"fg","role":"fineGrained","fineGrained":{"canReadGatedRepos":false,"global":[],"scoped":[{"entity":{"type":"model","name":"BILGEM-AI/Bilge-gemma3-27b-translate"},"permissions":["repo.content.read"]}]}}}}"#;
        let (base, srv) = spawn_mock_hf(move |_, path, _| {
            if path == "/api/whoami-v2" {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    fg_scoped_whoami.len(),
                    fg_scoped_whoami
                )
            } else {
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK".to_string()
            }
        })
        .await;
        assert!(
            preflight_hf_model_access_with_base(&base, true, &model, "hf_fg_scoped_ok")
                .await
                .is_ok()
        );
        srv.abort();

        let (base, srv) = spawn_mock_hf(move |_, path, _| {
            if path == "/api/whoami-v2" {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    fg_scoped_whoami.len(),
                    fg_scoped_whoami
                )
            } else {
                "HTTP/1.1 403 Forbidden\r\nX-Error-Code: GatedRepo\r\nContent-Length: 0\r\n\r\n"
                    .to_string()
            }
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base, true, &model, "hf_fg_scoped_403")
            .await
            .unwrap_err();
        assert_eq!(ErrorCode::classify(&err), ErrorCode::HfAccessDenied, "{err}");
        srv.abort();

        // 6. Classic Read token + 403 GatedRepo -> HfAccessDenied.
        let classic_whoami = r#"{"auth":{"type":"access_token","accessToken":{"displayName":"read","role":"read"}}}"#;
        let (base, srv) = spawn_mock_hf(move |_, path, _| {
            if path == "/api/whoami-v2" {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    classic_whoami.len(),
                    classic_whoami
                )
            } else {
                "HTTP/1.1 403 Forbidden\r\nX-Error-Code: GatedRepo\r\nContent-Length: 0\r\n\r\n"
                    .to_string()
            }
        })
        .await;
        let err = preflight_hf_model_access_with_base(&base, true, &model, "hf_classic_read")
            .await
            .unwrap_err();
        assert_eq!(ErrorCode::classify(&err), ErrorCode::HfAccessDenied, "{err}");
        srv.abort();
    }

    #[tokio::test]
    async fn inspect_hf_model_validates_safe_repos_and_blocks_code_or_pickle() {
        let ok_body = r#"{"gated":"auto","pipeline_tag":"image-text-to-text","siblings":[{"rfilename":"config.json","size":1024},{"rfilename":"model.safetensors","size":5000000000}]}"#;
        let py_body = r#"{"gated":false,"config":{"auto_map":{"AutoModelForCausalLM":"modeling_bad.BadModel"}},"siblings":[{"rfilename":"config.json","size":1024},{"rfilename":"modeling_bad.py","size":512},{"rfilename":"model.safetensors","size":1000}]}"#;
        let deepseek_helpers_body = r#"{"gated":false,"siblings":[{"rfilename":"config.json","size":2048},{"rfilename":"tokenizer.json","size":4000000},{"rfilename":"chat_template.jinja","size":4096},{"rfilename":"model-00001-of-00100.safetensors","size":510000000000},{"rfilename":"encoding/encoding.py","size":12000},{"rfilename":"inference/run.sh","size":1024}]}"#;
        let deepseek_fp8_body = r#"{"gated":false,"siblings":[{"rfilename":"config.json","size":2048},{"rfilename":"model-00001-of-00100.safetensors","size":510000000000}]}"#;
        let native_cfg = r#"{"model_type":"deepseek_v3","architectures":["DeepseekV3ForCausalLM"]}"#;
        let flux_custom_body = r#"{"gated":false,"siblings":[{"rfilename":"model_index.json","size":512},{"rfilename":"transformer/diffusion_pytorch_model.safetensors","size":1000000000}]}"#;
        let flux_custom_index = r#"{"custom_pipeline":"evil_pipeline","_class_name":"FluxPipeline"}"#;
        let raw_automap_body = r#"{"gated":false,"siblings":[{"rfilename":"config.json","size":1024},{"rfilename":"model.safetensors","size":2000000000}]}"#;
        let raw_automap_cfg = r#"{"model_type":"custom","auto_map":{"AutoConfig":"configuration_custom.CustomConfig"}}"#;

        let (base, srv) = spawn_mock_hf(move |_, path, _| {
            let json_ok = |body: &str| {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                )
            };
            if path.starts_with("/api/models/org/good-vl") {
                json_ok(ok_body)
            } else if path.starts_with("/api/models/org/bad-py") {
                json_ok(py_body)
            } else if path.starts_with("/api/models/example/DeepSeek-V4.1-Flash-1017") {
                json_ok(deepseek_helpers_body)
            } else if path.starts_with("/api/models/example/DeepSeek-V4.1-Flash-FP8") {
                json_ok(deepseek_fp8_body)
            } else if path == "/example/DeepSeek-V4.1-Flash-1017/raw/main/config.json"
                || path == "/example/DeepSeek-V4.1-Flash-FP8/raw/main/config.json"
                || path == "/org/good-vl/raw/main/config.json"
            {
                json_ok(native_cfg)
            } else if path.starts_with("/api/models/org/flux-custom-pipe") {
                json_ok(flux_custom_body)
            } else if path == "/org/flux-custom-pipe/raw/main/model_index.json" {
                json_ok(flux_custom_index)
            } else if path.starts_with("/api/models/org/raw-automap") {
                json_ok(raw_automap_body)
            } else if path == "/org/raw-automap/raw/main/config.json" {
                json_ok(raw_automap_cfg)
            } else {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string()
            }
        })
        .await;

        let good = inspect_hf_model_repo_with_base(ServiceId::QwenVl, "org/good-vl", None, &base, true)
            .await
            .unwrap();
        assert!(good.valid);
        assert_eq!(good.detected_format.as_deref(), Some("transformers_safetensors"));
        assert_eq!(good.recommended_gpu, Some(GpuType::T4));
        assert!(good.supports_vision);
        assert!(good.requires_hf_token);

        let bad = inspect_hf_model_repo_with_base(ServiceId::QwenVl, "org/bad-py", None, &base, true)
            .await
            .unwrap();
        assert!(!bad.valid);
        assert_eq!(bad.rejection_code.as_deref(), Some("arbitrary_code_blocked"));

        // Accompanying encoding/encoding.py & inference/run.sh must NOT trigger arbitrary_code_blocked;
        // ~510 GB size must yield recommended_gpu = None (too large for any single Colab GPU).
        let with_helpers = inspect_hf_model_repo_with_base(
            ServiceId::QwenVl,
            "example/DeepSeek-V4.1-Flash-1017",
            None,
            &base,
            true,
        )
        .await
        .unwrap();
        assert!(with_helpers.valid);
        assert_eq!(with_helpers.architecture.as_deref(), Some("DeepseekV3ForCausalLM"));
        assert_eq!(with_helpers.rejection_code, None);
        assert_eq!(with_helpers.detected_format.as_deref(), Some("transformers_safetensors"));
        assert_eq!(with_helpers.recommended_gpu, None);
        assert!(with_helpers.estimated_vram_gb > 96.0);

        let oversized = inspect_hf_model_repo_with_base(
            ServiceId::QwenVl,
            "example/DeepSeek-V4.1-Flash-FP8",
            None,
            &base,
            true,
        )
        .await
        .unwrap();
        assert!(oversized.valid);
        assert_eq!(oversized.recommended_gpu, None);
        assert!(oversized.estimated_vram_gb > 96.0);

        // Mandatory custom code discovered via raw/main/config.json auto_map -> blocked.
        let raw_auto = inspect_hf_model_repo_with_base(
            ServiceId::QwenVl,
            "org/raw-automap",
            None,
            &base,
            true,
        )
        .await
        .unwrap();
        assert!(!raw_auto.valid);
        assert_eq!(raw_auto.rejection_code.as_deref(), Some("arbitrary_code_blocked"));

        // Mandatory custom code discovered via raw/main/model_index.json custom_pipeline -> blocked.
        let flux_bad = inspect_hf_model_repo_with_base(
            ServiceId::Flux,
            "org/flux-custom-pipe",
            None,
            &base,
            true,
        )
        .await
        .unwrap();
        assert!(!flux_bad.valid);
        assert_eq!(flux_bad.rejection_code.as_deref(), Some("arbitrary_code_blocked"));

        let missing = inspect_hf_model_repo_with_base(ServiceId::QwenVl, "org/missing", None, &base, true)
            .await
            .unwrap();
        assert!(!missing.valid);
        assert_eq!(missing.rejection_code.as_deref(), Some("not_found"));

        srv.abort();
    }
}
