//! Colab runtime backend abstraction (CDX-4).
//!
//! The existing `google-colab-cli` flow is the default `ColabBackend::Cli`; the notebook
//! connector (`ColabBackend::Connector`) talks to a FastAPI agent running inside Colab over
//! HTTPS. Existing provisioning stays on the CLI path until the connector flow is selected and
//! configured; `list_sessions_for_state` and `stop_named_session` dispatch through this trait.

use crate::config::{ColabBackendKind, ServiceId};
use crate::colab::progress::LiveSessionInfo;
use crate::state::AppState;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

pub type BackendFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'a>>;

pub trait ColabBackend: Send + Sync {
    fn kind(&self) -> ColabBackendKind;

    fn list_sessions<'a>(&'a self, state: &'a AppState) -> BackendFuture<'a, Vec<LiveSessionInfo>>;

    fn stop_session<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        session_name: &'a str,
    ) -> BackendFuture<'a, ()>;

    fn start_service<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        service: ServiceId,
    ) -> BackendFuture<'a, ()>;
}

#[derive(Debug, Default)]
pub struct CliBackend;

impl ColabBackend for CliBackend {
    fn kind(&self) -> ColabBackendKind {
        ColabBackendKind::Cli
    }

    fn list_sessions<'a>(&'a self, state: &'a AppState) -> BackendFuture<'a, Vec<LiveSessionInfo>> {
        Box::pin(async move {
            crate::colab::cli::list_sessions_for_state_cli(state).await
        })
    }

    fn stop_session<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        session_name: &'a str,
    ) -> BackendFuture<'a, ()> {
        Box::pin(async move {
            crate::colab::cli::stop_named_session_cli(state, session_name).await
        })
    }

    fn start_service<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        service: ServiceId,
    ) -> BackendFuture<'a, ()> {
        Box::pin(async move { crate::colab::start_service(state, service).await })
    }
}

/// Connector backend (CDX-4). The HTTP client and ID-token verification live in
/// `colab::connector`; the placeholder errors are replaced once the connector is configured.
pub struct ConnectorBackend {
    pub runtime_url: Option<String>,
}

impl ConnectorBackend {
    pub fn from_config(runtime_url: Option<String>) -> Self {
        Self { runtime_url }
    }

    fn unavailable(&self) -> String {
        match self.runtime_url.as_deref() {
            Some(url) => format!(
                "Connector backend at {url} is not ready; verify the connector ID token configuration."
            ),
            None => "Connector backend is not configured. Set connector_runtime_url and open the connector notebook first.".to_string(),
        }
    }
}

impl ColabBackend for ConnectorBackend {
    fn kind(&self) -> ColabBackendKind {
        ColabBackendKind::Connector
    }

    fn list_sessions<'a>(&'a self, _state: &'a AppState) -> BackendFuture<'a, Vec<LiveSessionInfo>> {
        Box::pin(async move { Err(self.unavailable()) })
    }

    fn stop_session<'a>(
        &'a self,
        _state: &'a Arc<AppState>,
        _session_name: &'a str,
    ) -> BackendFuture<'a, ()> {
        Box::pin(async move { Err(self.unavailable()) })
    }

    fn start_service<'a>(
        &'a self,
        _state: &'a Arc<AppState>,
        _service: ServiceId,
    ) -> BackendFuture<'a, ()> {
        Box::pin(async move { Err(self.unavailable()) })
    }
}

/// Returns the backend selected by `config.backend` (CLI remains the default).
pub async fn selected_backend(state: &AppState) -> Arc<dyn ColabBackend> {
    let (kind, runtime_url) = {
        let cfg = state.config.read().await;
        (cfg.backend, cfg.connector_runtime_url.clone())
    };
    match kind {
        ColabBackendKind::Cli => Arc::new(CliBackend),
        ColabBackendKind::Connector => Arc::new(ConnectorBackend::from_config(runtime_url)),
    }
}

pub async fn list_sessions_for_state(state: &AppState) -> Result<Vec<LiveSessionInfo>, String> {
    let backend = selected_backend(state).await;
    backend.list_sessions(state).await
}

pub async fn stop_named_session(
    state: &Arc<AppState>,
    session_name: &str,
) -> Result<(), String> {
    let backend = selected_backend(state).await;
    backend.stop_session(state, session_name).await
}
