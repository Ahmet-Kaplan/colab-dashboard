//! Application secrets storage (CDX-3).
//!
//! The app's own secrets (`api_key`, `hf_token`, `drive_client_secret` and the per-service API
//! keys `svc_key:<service>`) live in the OS keychain when it is available. When it is not
//! (headless Linux, locked keychain, tests), a private 0600 `secrets.json` next to `config.json`
//! is used instead, so existing installs keep working and the user is told which backend is
//! active. Secret values are never written to `config.json`.
//!
//! Account/session files read by `google-colab-cli` and the Blender worker key file stay where
//! they are; only the app's own secrets move here.

use crate::config::{AppConfig, ServiceId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub const SECRETS_FILE: &str = "secrets.json";
pub const SECRETS_META_FILE: &str = "secrets_meta.json";
pub const FIELD_API_KEY: &str = "api_key";
pub const FIELD_HF_TOKEN: &str = "hf_token";
pub const FIELD_DRIVE_CLIENT_SECRET: &str = "drive_client_secret";
/// Environment override: `file`, `keyring` or `auto` (default).
pub const BACKEND_ENV: &str = "COLAB_DASHBOARD_SECRETS_BACKEND";

const KEYRING_SERVICE: &str = "colab-dashboard";
const PROBE_KEY: &str = "__probe__";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretsBackend {
    Keyring,
    File,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SecretsStatus {
    pub backend: SecretsBackend,
    pub keyring_available: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiKeyInfo {
    pub configured: bool,
    pub masked: Option<String>,
    pub fingerprint: Option<String>,
    pub created_at: Option<i64>,
    pub last_used_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApiKeysStatus {
    pub backend: SecretsBackend,
    pub keyring_available: bool,
    pub service_keys_enabled: bool,
    pub legacy: ApiKeyInfo,
    /// `service_id -> info` for the non-blender services.
    pub services: BTreeMap<String, ApiKeyInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RotatedApiKey {
    /// Full key, returned exactly once; only the masked form is kept for status.
    pub key: String,
    pub service: Option<String>,
    pub info: ApiKeyInfo,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SecretMeta {
    #[serde(default)]
    pub created_at: Option<i64>,
    #[serde(default)]
    pub last_used_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackendMode {
    Auto,
    Keyring,
    File,
}

/// Store for the app's own secrets. `dir` is the app config directory (`config.json` lives
/// there); the file fallback and the metadata file are siblings of `config.json`.
#[derive(Clone, Debug)]
pub struct SecretsStore {
    dir: PathBuf,
    mode: BackendMode,
}

impl SecretsStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            dir,
            mode: mode_from_env(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Explicit backend choice (used by tests to force the file fallback).
    pub fn with_file_backend(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            mode: BackendMode::File,
        }
    }

    pub fn status(&self) -> SecretsStatus {
        let backend = self.backend();
        SecretsStatus {
            backend,
            keyring_available: matches!(backend, SecretsBackend::Keyring),
        }
    }

    fn backend(&self) -> SecretsBackend {
        match self.mode {
            BackendMode::File => SecretsBackend::File,
            BackendMode::Keyring => SecretsBackend::Keyring,
            BackendMode::Auto => {
                if keyring_probe() {
                    SecretsBackend::Keyring
                } else {
                    SecretsBackend::File
                }
            }
        }
    }

    pub fn get(&self, key: &str) -> Result<Option<String>, String> {
        match self.backend() {
            SecretsBackend::Keyring => keyring_get(key),
            SecretsBackend::File => Ok(self.read_file()?.remove(key)),
        }
    }

    pub fn set(&self, key: &str, value: &str) -> Result<(), String> {
        match self.backend() {
            SecretsBackend::Keyring => keyring_set(key, value),
            SecretsBackend::File => {
                let mut map = self.read_file()?;
                map.insert(key.to_string(), value.to_string());
                self.write_file(&map)
            }
        }
    }

    pub fn remove(&self, key: &str) -> Result<(), String> {
        match self.backend() {
            SecretsBackend::Keyring => keyring_remove(key),
            SecretsBackend::File => {
                let mut map = self.read_file()?;
                if map.remove(key).is_some() {
                    self.write_file(&map)?;
                }
                Ok(())
            }
        }
    }

    fn file_path(&self) -> PathBuf {
        self.dir.join(SECRETS_FILE)
    }

    fn read_file(&self) -> Result<BTreeMap<String, String>, String> {
        let path = self.file_path();
        match std::fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str::<BTreeMap<String, String>>(&raw).map_err(|e| {
                tracing::warn!(error = %e, "secrets.file_corrupt");
                format!("Failed to parse `{}`: {e}", path.display())
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(format!("Failed to read `{}`: {e}", path.display())),
        }
    }

    fn write_file(&self, map: &BTreeMap<String, String>) -> Result<(), String> {
        let json = serde_json::to_string_pretty(map)
            .map_err(|e| format!("Failed to serialize secrets: {e}"))?;
        crate::config::write_file_atomic(&self.file_path(), json.as_bytes())
    }

    // ---- metadata (created / last used timestamps; never contains secret values) ----

    fn meta_path(&self) -> PathBuf {
        self.dir.join(SECRETS_META_FILE)
    }

    pub fn meta(&self, key: &str) -> SecretMeta {
        self.read_meta().remove(key).unwrap_or_default()
    }

    pub fn read_meta(&self) -> BTreeMap<String, SecretMeta> {
        match std::fs::read_to_string(self.meta_path()) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => BTreeMap::new(),
        }
    }

    pub fn set_created_at(&self, key: &str, ts: i64) -> Result<(), String> {
        let mut map = self.read_meta();
        let entry = map.entry(key.to_string()).or_default();
        entry.created_at = Some(ts);
        entry.last_used_at = None;
        self.write_meta(&map)
    }

    pub fn remove_meta(&self, key: &str) -> Result<(), String> {
        let mut map = self.read_meta();
        if map.remove(key).is_some() {
            self.write_meta(&map)?;
        }
        Ok(())
    }

    pub fn set_last_used_at(&self, key: &str, ts: i64) -> Result<(), String> {
        let mut map = self.read_meta();
        let entry = map.entry(key.to_string()).or_default();
        entry.last_used_at = Some(ts);
        self.write_meta(&map)
    }

    fn write_meta(&self, map: &BTreeMap<String, SecretMeta>) -> Result<(), String> {
        let json = serde_json::to_string_pretty(map)
            .map_err(|e| format!("Failed to serialize secret metadata: {e}"))?;
        crate::config::write_file_atomic(&self.meta_path(), json.as_bytes())
    }

    /// Loads all per-service keys that are currently stored (non-blender services only).
    pub fn service_keys(&self) -> HashMap<ServiceId, String> {
        let mut out = HashMap::new();
        for svc in ServiceId::all() {
            if svc == ServiceId::Blender {
                continue;
            }
            if let Ok(Some(key)) = self.get(&service_key_ref(svc)) {
                if !key.trim().is_empty() {
                    out.insert(svc, key);
                }
            }
        }
        out
    }

    /// Reads the three app secrets from the store into `cfg`. Legacy plaintext values already in
    /// `cfg` are kept (they are migrated on the next save); only missing fields are filled.
    pub fn hydrate_config(&self, cfg: &mut AppConfig) {
        if cfg.api_key.is_none() {
            cfg.api_key = self.get(FIELD_API_KEY).ok().flatten();
        }
        if cfg.hf_token.is_none() {
            cfg.hf_token = self.get(FIELD_HF_TOKEN).ok().flatten();
        }
        if cfg.drive_client_secret.is_none() {
            cfg.drive_client_secret = self.get(FIELD_DRIVE_CLIENT_SECRET).ok().flatten();
        }
    }

    /// Mirrors `cfg`'s secret fields into the store: present values are written, removed values
    /// are deleted from the store so clearing a key in the UI actually disables it.
    pub fn sync_config_secrets(&self, cfg: &AppConfig) -> Result<(), String> {
        for (field, value) in [
            (FIELD_API_KEY, cfg.api_key.as_deref()),
            (FIELD_HF_TOKEN, cfg.hf_token.as_deref()),
            (FIELD_DRIVE_CLIENT_SECRET, cfg.drive_client_secret.as_deref()),
        ] {
            match value.map(str::trim).filter(|v| !v.is_empty()) {
                Some(v) => self.set(field, v)?,
                None => self.remove(field)?,
            }
        }
        Ok(())
    }
}

fn mode_from_env() -> BackendMode {
    // Unit tests must never touch the developer's real keychain: they use the file fallback
    // inside their temporary directories.
    if cfg!(test) {
        return BackendMode::File;
    }
    match std::env::var(BACKEND_ENV).ok().as_deref() {
        Some("file") => BackendMode::File,
        Some("keyring") => BackendMode::Keyring,
        _ => BackendMode::Auto,
    }
}

pub fn service_key_ref(service: ServiceId) -> String {
    format!("svc_key:{}", service.as_str())
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn keyring_entry(key: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, key).map_err(|e| format!("Keychain unavailable: {e}"))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn keyring_entry(_key: &str) -> Result<keyring::Entry, String> {
    Err("Keychain unavailable on this platform".to_string())
}

fn keyring_probe() -> bool {
    match keyring_entry(PROBE_KEY) {
        Ok(entry) => match entry.get_password() {
            Ok(_) | Err(keyring::Error::NoEntry) => true,
            Err(_) => false,
        },
        Err(_) => false,
    }
}

fn keyring_get(key: &str) -> Result<Option<String>, String> {
    let entry = keyring_entry(key)?;
    match entry.get_password() {
        Ok(v) => Ok(Some(v)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("Keychain read failed: {e}")),
    }
}

fn keyring_set(key: &str, value: &str) -> Result<(), String> {
    let entry = keyring_entry(key)?;
    entry
        .set_password(value)
        .map_err(|e| format!("Keychain write failed: {e}"))
}

fn keyring_remove(key: &str) -> Result<(), String> {
    let entry = keyring_entry(key)?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("Keychain delete failed: {e}")),
    }
}

pub fn new_secret_key() -> String {
    AppConfig::generate_local_api_key()
}

/// Masked display (`sk-col…1234`); the fingerprint is a SHA-256 prefix for comparison.
pub fn mask_secret(value: &str) -> String {
    let v = value.trim();
    let chars: Vec<char> = v.chars().collect();
    if chars.len() <= 10 {
        return "…".to_string();
    }
    let prefix: String = chars[..6].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}…{suffix}")
}

pub fn fingerprint(value: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(value.trim().as_bytes());
    digest.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

pub fn key_info_for(value: Option<&str>, meta: SecretMeta, last_used_at: Option<i64>) -> ApiKeyInfo {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => ApiKeyInfo {
            configured: true,
            masked: Some(mask_secret(v)),
            fingerprint: Some(fingerprint(v)),
            created_at: meta.created_at,
            last_used_at: last_used_at.or(meta.last_used_at),
        },
        None => ApiKeyInfo {
            configured: false,
            masked: None,
            fingerprint: None,
            created_at: None,
            last_used_at: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cd-secrets-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn file_fallback_roundtrips_and_writes_private_file() {
        let dir = temp_dir("roundtrip");
        let store = SecretsStore::with_file_backend(&dir);
        assert_eq!(store.get("api_key").unwrap(), None);
        store.set("api_key", "sk-colab-test").unwrap();
        assert_eq!(store.get("api_key").unwrap().as_deref(), Some("sk-colab-test"));
        assert_eq!(store.status().backend, SecretsBackend::File);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join(SECRETS_FILE)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        store.remove("api_key").unwrap();
        assert_eq!(store.get("api_key").unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn service_keys_are_kept_under_svc_refs_and_blender_is_excluded() {
        let dir = temp_dir("svckeys");
        let store = SecretsStore::with_file_backend(&dir);
        store.set(&service_key_ref(ServiceId::QwenVl), "sk-colab-qwen").unwrap();
        store.set(&service_key_ref(ServiceId::Blender), "sk-colab-blender").unwrap();
        let keys = store.service_keys();
        assert_eq!(keys.get(&ServiceId::QwenVl).map(String::as_str), Some("sk-colab-qwen"));
        assert!(!keys.contains_key(&ServiceId::Blender));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_strips_secrets_from_config_and_hydrate_restores_them() {
        let dir = temp_dir("sync");
        let store = SecretsStore::with_file_backend(&dir);
        let cfg = AppConfig {
            api_key: Some("sk-colab-router".to_string()),
            hf_token: Some("hf_secret_value".to_string()),
            drive_client_secret: Some("GOCSPX-drive".to_string()),
            ..Default::default()
        };
        store.sync_config_secrets(&cfg).unwrap();

        let mut cleared = AppConfig::default();
        store.hydrate_config(&mut cleared);
        assert_eq!(cleared.api_key.as_deref(), Some("sk-colab-router"));
        assert_eq!(cleared.hf_token.as_deref(), Some("hf_secret_value"));
        assert_eq!(cleared.drive_client_secret.as_deref(), Some("GOCSPX-drive"));

        // Clearing a field in memory removes the stored secret instead of resurrecting it.
        cleared.api_key = None;
        store.sync_config_secrets(&cleared).unwrap();
        let mut again = AppConfig::default();
        store.hydrate_config(&mut again);
        assert_eq!(again.api_key, None);
        assert_eq!(again.hf_token.as_deref(), Some("hf_secret_value"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mask_and_fingerprint_never_expose_the_whole_secret() {
        let key = "sk-colab-1234567890abcdef";
        let masked = mask_secret(key);
        assert_eq!(masked, "sk-col…cdef");
        assert!(!masked.contains("1234567890"));
        let fp = fingerprint(key);
        assert_eq!(fp.len(), 12);
        assert_eq!(fp, fingerprint(key));
        assert_ne!(fp, fingerprint("sk-colab-other"));
    }
}
