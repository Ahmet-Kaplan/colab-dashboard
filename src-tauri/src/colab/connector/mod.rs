//! Notebook connector backend (CDX-4): HTTP client for the FastAPI agent running in Colab,
//! with Google ID token JWKS verification and connector fingerprint checking.

pub mod notebook;
pub mod token;

use crate::colab::progress::LiveSessionInfo;
use crate::config::{AppConfig, ServiceId};
use crate::state::AppState;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::time::Duration;

/// Secret store key holding the Google ID token used for connector requests.
pub const CONNECTOR_TOKEN_SECRET: &str = "connector_id_token";

#[derive(Clone)]
pub struct ConnectorClient {
    runtime_url: String,
    token: String,
    http: reqwest::Client,
}

impl ConnectorClient {
    /// Builds a client and verifies the stored ID token against the configured JWKS before
    /// any request is made. Missing config/token, a bad signature, wrong `aud`, expired token
    /// or wrong `sub` all fail closed with a clear error.
    pub async fn connect(state: &AppState) -> Result<Self, String> {
        let cfg = state.config.read().await.clone();
        Self::connect_with_config(&cfg, state).await
    }

    async fn connect_with_config(cfg: &AppConfig, state: &AppState) -> Result<Self, String> {
        let runtime_url = cfg
            .connector_runtime_url
            .clone()
            .ok_or_else(|| "Connector runtime URL is not configured.".to_string())?;
        let client_id = cfg
            .connector_client_id
            .as_deref()
            .ok_or_else(|| "Connector OAuth client id is not configured.".to_string())?;
        let account_sub = cfg
            .connector_account_sub
            .as_deref()
            .ok_or_else(|| "Connector linked Google account (sub) is not configured.".to_string())?;
        let jwks_url = cfg
            .connector_jwks_url
            .as_deref()
            .unwrap_or(token::DEFAULT_JWKS_URL);
        let token = state
            .secrets
            .get(CONNECTOR_TOKEN_SECRET)?
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| "Connector Google ID token is missing.".to_string())?;
        let jwks = token::fetch_jwks(&state.http_client, jwks_url).await?;
        let now = chrono::Utc::now().timestamp();
        token::verify_id_token(&token, &jwks, client_id, account_sub, now)?;
        Ok(Self {
            runtime_url: runtime_url.trim_end_matches('/').to_string(),
            token: token.trim().to_string(),
            http: state.http_client.clone(),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.runtime_url, path)
    }

    fn auth(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        builder.bearer_auth(&self.token)
    }

    async fn response_json(resp: reqwest::Response) -> Result<Value, String> {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            let message = body
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("Connector returned HTTP {}: {text}", status.as_u16()));
            return Err(message);
        }
        Ok(body)
    }

    pub async fn health(&self) -> Result<Value, String> {
        let resp = self
            .http
            .get(self.url("/health"))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Connector is unreachable: {e}"))?;
        let body = Self::response_json(resp).await?;
        let expected = notebook::connector_source_sha256();
        let actual = body.get("connector_sha").and_then(Value::as_str).unwrap_or("");
        if actual != expected {
            return Err(format!(
                "Connector version mismatch: notebook reports {actual}, expected {expected}. Re-run the generated notebook."
            ));
        }
        Ok(body)
    }

    pub async fn list_sessions(&self) -> Result<Vec<LiveSessionInfo>, String> {
        let resp = self
            .auth(self.http.get(self.url("/sessions")))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| format!("Connector sessions request failed: {e}"))?;
        let body = Self::response_json(resp).await?;
        let sessions = body
            .get("sessions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(sessions
            .into_iter()
            .filter_map(|s| {
                let name = s.get("name")?.as_str()?.to_string();
                Some(LiveSessionInfo {
                    name,
                    endpoint: s.get("endpoint").and_then(Value::as_str).map(str::to_string),
                    hardware: s.get("hardware").and_then(Value::as_str).map(str::to_string),
                    shape: s.get("shape").and_then(Value::as_str).map(str::to_string),
                    variant: s.get("variant").and_then(Value::as_str).map(str::to_string),
                })
            })
            .collect())
    }

    pub async fn start_service(
        &self,
        service: ServiceId,
        session_name: Option<&str>,
    ) -> Result<Value, String> {
        let payload = json!({
            "service": service.as_str(),
            "session_name": session_name,
        });
        let resp = self
            .auth(self.http.post(self.url("/services/start")).json(&payload))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| format!("Connector service start request failed: {e}"))?;
        Self::response_json(resp).await
    }

    pub async fn stop_service(&self, service: ServiceId) -> Result<Value, String> {
        let payload = json!({ "service": service.as_str() });
        let resp = self
            .auth(self.http.post(self.url("/services/stop")).json(&payload))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| format!("Connector service stop request failed: {e}"))?;
        Self::response_json(resp).await
    }

    pub async fn stop_session_name(&self, session_name: &str) -> Result<Value, String> {
        for svc in ServiceId::all() {
            if session_name == svc.session_name() {
                return self.stop_service(svc).await;
            }
        }
        let payload = json!({ "session_name": session_name });
        let resp = self
            .auth(self.http.post(self.url("/services/stop")).json(&payload))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| format!("Connector service stop request failed: {e}"))?;
        Self::response_json(resp).await
    }

    pub async fn list_files(&self, root: &str, prefix: &str) -> Result<Value, String> {
        let resp = self
            .auth(
                self.http
                    .get(self.url("/files"))
                    .query(&[("root", root), ("prefix", prefix)]),
            )
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| format!("Connector file listing failed: {e}"))?;
        Self::response_json(resp).await
    }

    pub async fn download_file(&self, root: &str, path: &str) -> Result<Vec<u8>, String> {
        let resp = self
            .auth(
                self.http
                    .get(self.url(&format!("/files/{}", crate::files::encode_path_segments(path))))
                    .query(&[("root", root)]),
            )
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(|e| format!("Connector file download failed: {e}"))?;
        let body = Self::response_json(resp).await?;
        let b64 = body
            .get("b64")
            .and_then(Value::as_str)
            .ok_or_else(|| "Connector file response is missing `b64`.".to_string())?;
        STANDARD
            .decode(b64)
            .map_err(|_| "Connector file payload is not valid base64.".to_string())
    }

    pub async fn upload_file(&self, root: &str, path: &str, data: Vec<u8>) -> Result<Value, String> {
        let resp = self
            .auth(
                self.http
                    .put(self.url(&format!("/files/{}", crate::files::encode_path_segments(path))))
                    .query(&[("root", root)])
                    .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                    .header(reqwest::header::CONTENT_LENGTH, data.len().to_string())
                    .body(data),
            )
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(|e| format!("Connector file upload failed: {e}"))?;
        Self::response_json(resp).await
    }

    pub async fn read_logs(&self, service: &str, lines: usize) -> Result<Vec<String>, String> {
        let resp = self
            .auth(
                self.http
                    .get(self.url("/logs"))
                    .query(&[("service", service), ("lines", &lines.clamp(1, 2000).to_string())]),
            )
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| format!("Connector logs request failed: {e}"))?;
        let body = Self::response_json(resp).await?;
        Ok(body
            .get("lines")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|l| l.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppConfig, ColabBackendKind};
    use crate::state::AppState;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::{json, Value};
    use std::sync::Arc;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../../tests/fixtures/connector_id_tokens.json"))
            .expect("connector fixture")
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("cd-connector-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn start_fake_connector(expected_token: String, connector_sha: String) -> (String, tokio::task::JoinHandle<()>) {
        let fake = Router::new()
            .route("/jwks", get(move || {
                let f = fixture();
                async move { Json(f["jwks"].clone()) }
            }))
            .route("/health", get(move || {
                let sha = connector_sha.clone();
                async move { Json(json!({"status": "ok", "service": "colab-connector", "connector_sha": sha})) }
            }))
            .route("/sessions", get(move |headers: axum::http::HeaderMap| {
                let expected = expected_token.clone();
                async move {
                    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
                    if auth != format!("Bearer {expected}") {
                        return Json(json!({"error": {"code": "invalid_id_token", "message": "bad token"}}));
                    }
                    Json(json!({"sessions": [{"name": "colabdash-qwen_vl", "endpoint": "https://connector.example", "hardware": "T4", "service": "qwen_vl"}]}))
                }
            }))
            .route("/services/start", post(|Json(body): Json<Value>| async move {
                Json(json!({"name": body.get("session_name").and_then(Value::as_str).unwrap_or("colabdash-qwen_vl"), "service": body["service"], "status": "running"}))
            }))
            .route("/services/stop", post(|Json(body): Json<Value>| async move {
                Json(json!({"stopped": true, "service": body["service"], "session_name": body.get("session_name")}))
            }))
            .route("/files", get(|| async { Json(json!({"files": [{"path": "inputs/a.txt", "size": 5, "mtime": 1, "type": "file"}], "truncated": false})) }))
            .route(
                "/files/*path",
                get(|| async { Json(json!({"path": "inputs/a.txt", "size": 5, "b64": "aGVsbG8=", "sha256": "x"})) })
                    .put(|| async { Json(json!({"path": "inputs/b.txt", "size": 5})) }),
            )
            .route("/logs", get(|| async { Json(json!({"service": "qwen_vl", "lines": ["line one", "line two"]})) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, fake).await;
        });
        (format!("http://127.0.0.1:{port}"), handle)
    }

    fn connector_config(runtime_url: String) -> AppConfig {
        AppConfig {
            backend: ColabBackendKind::Connector,
            connector_runtime_url: Some(runtime_url),
            connector_client_id: Some("client-123".to_string()),
            connector_account_sub: Some("sub-1".to_string()),
            connector_jwks_url: Some("http://jwks.invalid".to_string()),
            ..Default::default()
        }
    }

    async fn connector_state(runtime_url: String, token: &str) -> (Arc<AppState>, std::path::PathBuf) {
        let dir = temp_dir("state");
        let mut cfg = connector_config(runtime_url.clone());
        let jwks_url = format!("{runtime_url}/jwks");
        cfg.connector_jwks_url = Some(jwks_url);
        let state = AppState::new_with_secrets_dir(cfg, &dir);
        state.secrets.set(CONNECTOR_TOKEN_SECRET, token).unwrap();
        (state, dir)
    }

    #[tokio::test]
    async fn connector_client_verifies_token_and_runs_contract_operations() {
        let f = fixture();
        let valid = f["valid"].as_str().unwrap().to_string();
        let sha = notebook::connector_source_sha256();
        let (url, handle) = start_fake_connector(valid.clone(), sha.clone()).await;
        let (state, dir) = connector_state(url.clone(), &valid).await;

        let client = ConnectorClient::connect(&state).await.unwrap();
        let health = client.health().await.unwrap();
        assert_eq!(health["service"], "colab-connector");
        let sessions = client.list_sessions().await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].name, "colabdash-qwen_vl");
        assert_eq!(sessions[0].endpoint.as_deref(), Some("https://connector.example"));
        let started = client.start_service(ServiceId::QwenVl, None).await.unwrap();
        assert_eq!(started["service"], "qwen_vl");
        let stopped = client.stop_service(ServiceId::QwenVl).await.unwrap();
        assert_eq!(stopped["stopped"], true);
        let listed = client.list_files("workspace", "inputs/").await.unwrap();
        assert_eq!(listed["files"][0]["path"], "inputs/a.txt");
        assert_eq!(client.download_file("workspace", "inputs/a.txt").await.unwrap(), b"hello");
        client.upload_file("workspace", "inputs/b.txt", b"world".to_vec()).await.unwrap();
        let logs = client.read_logs("qwen_vl", 50).await.unwrap();
        assert_eq!(logs, vec!["line one", "line two"]);

        // Backend selection routes through the connector backend.
        let sessions_via_backend = crate::colab::list_sessions_for_state(&state).await.unwrap();
        assert_eq!(sessions_via_backend.len(), 1);
        crate::colab::stop_named_session(&state, "colabdash-qwen_vl").await.unwrap();

        // Connector fingerprint mismatch is rejected with a clear error.
        let sha_bad = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff".to_string();
        let (url_bad, handle_bad) = start_fake_connector(valid.clone(), sha_bad).await;
        let (state_bad, dir_bad) = connector_state(url_bad, &valid).await;
        let client_bad = ConnectorClient::connect(&state_bad).await.unwrap();
        let err = client_bad.health().await.unwrap_err();
        assert!(err.contains("Connector version mismatch"), "{err}");

        handle.abort();
        handle_bad.abort();
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir_bad);
    }

    #[tokio::test]
    async fn invalid_id_tokens_are_rejected_before_connecting() {
        let f = fixture();
        let valid = f["valid"].as_str().unwrap().to_string();
        let sha = notebook::connector_source_sha256();
        let (url, handle) = start_fake_connector(valid.clone(), sha).await;
        for (key, fragment) in [
            ("expired", "expired"),
            ("wrong_aud", "audience"),
            ("wrong_sub", "subject"),
            ("wrong_iss", "issuer"),
        ] {
            let token = f[key].as_str().unwrap().to_string();
            let (state, dir) = connector_state(url.clone(), &token).await;
            let err = match ConnectorClient::connect(&state).await {
                Ok(_) => panic!("{key} token should be rejected"),
                Err(err) => err,
            };
            assert!(err.to_lowercase().contains(fragment), "{key}: {err}");
            let _ = std::fs::remove_dir_all(&dir);
        }
        // Missing token is an explicit error too.
        let dir = temp_dir("no-token");
        let mut cfg = connector_config(url.clone());
        cfg.connector_jwks_url = Some(format!("{url}/jwks"));
        let state = AppState::new_with_secrets_dir(cfg, &dir);
        let err = match ConnectorClient::connect(&state).await {
            Ok(_) => panic!("missing token should fail"),
            Err(err) => err,
        };
        assert!(err.contains("ID token is missing"), "{err}");
        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
