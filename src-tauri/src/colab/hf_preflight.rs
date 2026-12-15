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
    HF_TOKEN_INVALID_PREFIX, HF_TOKEN_REQUIRED_PREFIX,
};
use std::time::Duration;

pub const DEFAULT_HF_API_BASE_URL: &str = "https://huggingface.co";
const PREFLIGHT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PREFLIGHT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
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

fn hf_access_denied_error(hf_repo: &str) -> String {
    format!(
        "{HF_ACCESS_DENIED_PREFIX} for `{hf_repo}`. Open the model page on Hugging Face and accept its license terms."
    )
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
    match whoami_resp.status().as_u16() {
        200 => {}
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
    }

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
    let err_code = header_lower(&auth_resp, "x-error-code");
    let err_msg = header_lower(&auth_resp, "x-error-message");
    match auth_resp.status().as_u16() {
        200 => Ok(()),
        403 => Err(hf_access_denied_error(&canonical_repo)),
        401 => {
            // `whoami-v2` already verified the token, so a repo-level 401 does not prove an
            // invalid token: it indicates either gated access denial or a private/missing repo.
            if err_code.contains("gated")
                || err_msg.contains("gated")
                || err_msg.contains("restricted")
                || err_msg.contains("authorized")
            {
                Err(hf_access_denied_error(&canonical_repo))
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

    Ok(validate_model_files(ModelFilesValidationInput {
        service,
        source: ModelSource::HuggingFace,
        normalized_ref: canonical,
        drive_path: None,
        files: &files,
        hf_vision_hint,
        requires_hf_token,
    }))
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
    }

    #[tokio::test]
    async fn inspect_hf_model_validates_safe_repos_and_blocks_code_or_pickle() {
        let ok_body = r#"{"gated":"auto","pipeline_tag":"image-text-to-text","siblings":[{"rfilename":"config.json","size":1024},{"rfilename":"model.safetensors","size":5000000000}]}"#;
        let py_body = r#"{"gated":false,"siblings":[{"rfilename":"config.json","size":1024},{"rfilename":"modeling_bad.py","size":512},{"rfilename":"model.safetensors","size":1000}]}"#;
        let (base, srv) = spawn_mock_hf(move |_, path, _| {
            if path.starts_with("/api/models/org/good-vl") {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    ok_body.len(),
                    ok_body
                )
            } else if path.starts_with("/api/models/org/bad-py") {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    py_body.len(),
                    py_body
                )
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
        assert!(good.supports_vision);
        assert!(good.requires_hf_token);

        let bad = inspect_hf_model_repo_with_base(ServiceId::QwenVl, "org/bad-py", None, &base, true)
            .await
            .unwrap();
        assert!(!bad.valid);
        assert_eq!(bad.rejection_code.as_deref(), Some("arbitrary_code_blocked"));

        let missing = inspect_hf_model_repo_with_base(ServiceId::QwenVl, "org/missing", None, &base, true)
            .await
            .unwrap();
        assert!(!missing.valid);
        assert_eq!(missing.rejection_code.as_deref(), Some("not_found"));

        srv.abort();
    }
}
