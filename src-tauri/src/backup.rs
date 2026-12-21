//! Backup and restore of user data without secrets (CDX-6).
//!
//! A backup is one JSON file holding the user's settings (with every secret field removed),
//! the per-account usage history and the chat store. Account credentials (`accounts/`,
//! `authorized_user.json`, `sessions.json`) and API keys are never included; restoring merges
//! settings over the current ones so the current secrets stay in place.

use crate::errors::BACKUP_INVALID_PREFIX;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const BACKUP_SCHEMA: u32 = 1;
/// Settings keys that must never be written to or restored from a backup.
const SECRET_CONFIG_KEYS: [&str; 4] = [
    "api_key",
    "hf_token",
    "drive_client_secret",
    "drive_client_id",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupBundle {
    pub schema: u32,
    pub app_version: String,
    pub exported_at: String,
    /// Settings with every secret field removed.
    pub config: serde_json::Value,
    /// Raw JSONL lines of each account's usage history keyed by file stem.
    pub usage_history: BTreeMap<String, Vec<String>>,
    /// The chat store (`chats.json`), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chats: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupSummary {
    pub config_restored: bool,
    pub usage_files: usize,
    pub chats_restored: bool,
    /// File the previous `config.json` was copied to before restoring.
    pub previous_config_backup: Option<String>,
    pub restored_at: String,
}

fn invalid(detail: &str) -> String {
    format!("{BACKUP_INVALID_PREFIX}: {detail}")
}

fn strip_secrets(config: &mut serde_json::Value) {
    if let Some(obj) = config.as_object_mut() {
        for key in SECRET_CONFIG_KEYS {
            obj.remove(key);
        }
    }
}

/// Reads the user's data from `config_dir` into a backup bundle. Secrets are stripped.
pub fn export_bundle(config_dir: &Path, now: DateTime<Utc>) -> Result<BackupBundle, String> {
    let mut config: serde_json::Value = std::fs::read_to_string(config_dir.join("config.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if !config.is_object() {
        config = serde_json::json!({});
    }
    strip_secrets(&mut config);

    let mut usage_history = BTreeMap::new();
    if let Ok(entries) = std::fs::read_dir(config_dir.join("usage_history")) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_stem().and_then(|n| n.to_str()) else {
                continue;
            };
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let lines: Vec<String> = raw
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(str::to_string)
                .collect();
            usage_history.insert(name.to_string(), lines);
        }
    }

    let chats = std::fs::read_to_string(config_dir.join("chats.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .filter(|v| v.is_array() || v.is_object());

    Ok(BackupBundle {
        schema: BACKUP_SCHEMA,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        exported_at: now.to_rfc3339(),
        config,
        usage_history,
        chats,
    })
}

/// Merges backup settings over the current config, keeping the current secret fields.
fn merge_config(current: &mut serde_json::Value, backup: &serde_json::Value) {
    let Some(backup_obj) = backup.as_object() else {
        return;
    };
    if !current.is_object() {
        *current = serde_json::json!({});
    }
    let current_obj = current.as_object_mut().unwrap();
    for (key, value) in backup_obj {
        if SECRET_CONFIG_KEYS.contains(&key.as_str()) {
            continue;
        }
        current_obj.insert(key.clone(), value.clone());
    }
}

fn safe_stem(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// Restores a backup into `config_dir`. The current `config.json` is copied aside first.
pub fn restore_bundle(
    config_dir: &Path,
    bundle: &BackupBundle,
    now: DateTime<Utc>,
) -> Result<BackupSummary, String> {
    if bundle.schema != BACKUP_SCHEMA {
        return Err(invalid(&format!(
            "unsupported schema {} (expected {BACKUP_SCHEMA})",
            bundle.schema
        )));
    }
    if !bundle.config.is_object() {
        return Err(invalid("config is not an object"));
    }
    std::fs::create_dir_all(config_dir).map_err(|e| format!("could not create config folder: {e}"))?;

    let config_path = config_dir.join("config.json");
    let mut previous_backup = None;
    let mut current: serde_json::Value = std::fs::read_to_string(&config_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if config_path.exists() {
        let backup_path = config_dir.join(format!(
            "config.json.backup-{}",
            now.timestamp_millis()
        ));
        if std::fs::copy(&config_path, &backup_path).is_ok() {
            previous_backup = Some(backup_path.to_string_lossy().to_string());
        }
    }
    merge_config(&mut current, &bundle.config);
    let pretty = serde_json::to_string_pretty(&current)
        .map_err(|e| format!("could not serialize settings: {e}"))?;
    std::fs::write(&config_path, pretty).map_err(|e| format!("could not write settings: {e}"))?;

    let usage_dir = config_dir.join("usage_history");
    let mut usage_files = 0usize;
    if !bundle.usage_history.is_empty() {
        std::fs::create_dir_all(&usage_dir)
            .map_err(|e| format!("could not create usage history folder: {e}"))?;
    }
    for (stem, lines) in &bundle.usage_history {
        if !safe_stem(stem) {
            return Err(invalid(&format!("usage history name `{stem}` is not allowed")));
        }
        let path = usage_dir.join(format!("{stem}.jsonl"));
        let tmp = path.with_extension("jsonl.tmp");
        let content = lines.join("\n") + "\n";
        std::fs::write(&tmp, content)
            .map_err(|e| format!("could not write usage history: {e}"))?;
        std::fs::rename(&tmp, &path)
            .map_err(|e| format!("could not replace usage history: {e}"))?;
        usage_files += 1;
    }

    let mut chats_restored = false;
    if let Some(chats) = &bundle.chats {
        if chats.is_array() {
            let path = config_dir.join("chats.json");
            let tmp = config_dir.join("chats.json.tmp");
            let pretty = serde_json::to_string_pretty(chats)
                .map_err(|e| format!("could not serialize chats: {e}"))?;
            std::fs::write(&tmp, pretty)
                .map_err(|e| format!("could not write chats: {e}"))?;
            std::fs::rename(&tmp, &path)
                .map_err(|e| format!("could not replace chats: {e}"))?;
            chats_restored = true;
        } else {
            return Err(invalid("chats is not an array"));
        }
    }

    Ok(BackupSummary {
        config_restored: true,
        usage_files,
        chats_restored,
        previous_config_backup: previous_backup,
        restored_at: now.to_rfc3339(),
    })
}

pub fn write_bundle_file(path: &Path, bundle: &BackupBundle) -> Result<(), String> {
    let json = serde_json::to_string_pretty(bundle)
        .map_err(|e| format!("could not serialize backup: {e}"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("could not create folder: {e}"))?;
    }
    std::fs::write(path, json).map_err(|e| format!("could not write backup: {e}"))
}

pub fn read_bundle_file(path: &Path) -> Result<BackupBundle, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| invalid(&format!("cannot read file: {e}")))?;
    let bundle: BackupBundle = serde_json::from_str(&raw).map_err(|e| invalid(&e.to_string()))?;
    if bundle.schema != BACKUP_SCHEMA {
        return Err(invalid(&format!(
            "unsupported schema {} (expected {BACKUP_SCHEMA})",
            bundle.schema
        )));
    }
    Ok(bundle)
}

fn default_backup_path(config_dir: &Path, now: DateTime<Utc>) -> PathBuf {
    let stamp = now.format("%Y%m%d-%H%M%S");
    config_dir.join(format!("backups/colab-dashboard-backup-{stamp}.json"))
}

/// Exports a backup to the default location under the config folder.
pub async fn export_backup_for_state(
    _state: &std::sync::Arc<crate::state::AppState>,
) -> Result<String, String> {
    let config_dir = crate::config::AppConfig::app_config_dir();
    export_backup_to_dir(&config_dir, Utc::now())
}

/// Exports a backup into `<config_dir>/backups/` and returns the file path.
pub fn export_backup_to_dir(config_dir: &Path, now: DateTime<Utc>) -> Result<String, String> {
    let bundle = export_bundle(config_dir, now)?;
    let path = default_backup_path(config_dir, now);
    write_bundle_file(&path, &bundle)?;
    Ok(path.to_string_lossy().to_string())
}

/// Restores a backup file into the app config folder and reloads the settings in memory.
pub async fn import_backup_for_state(
    state: &std::sync::Arc<crate::state::AppState>,
    path: &str,
) -> Result<BackupSummary, String> {
    let bundle = read_bundle_file(&PathBuf::from(path))?;
    let config_dir = crate::config::AppConfig::app_config_dir();
    let summary = restore_bundle(&config_dir, &bundle, Utc::now())?;
    // Reload settings so the UI sees the restored values right away.
    let restored = crate::config::AppConfig::load_from_path(&config_dir.join("config.json"));
    crate::commands::apply_config_change(state, &|cfg| {
        *cfg = restored.clone();
        Ok(())
    }, None)
    .await?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.timestamp_opt(1_700_000_000, 0).unwrap()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cd-backup-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn export_strips_secrets_and_restore_keeps_current_secrets() {
        let dir = temp_dir("secrets");
        let api = format!("sk-{}", "test-secret");
        let hf = format!("hf_{}", "test-secret");
        let drive = format!("drive-{}", "test-secret");
        std::fs::write(
            dir.join("config.json"),
            serde_json::json!({
                "api_key": api,
                "hf_token": hf,
                "drive_client_secret": drive,
                "language": "en",
                "idle_alert_minutes": 45
            })
            .to_string(),
        )
        .unwrap();
        let bundle = export_bundle(&dir, now()).unwrap();
        let text = serde_json::to_string(&bundle).unwrap();
        assert!(!text.contains("test-secret"));
        assert_eq!(bundle.config["language"], "en");

        // A changed setting and a new secret: restore keeps the new secret.
        let current_api = format!("sk-{}", "current-secret");
        let current_hf = format!("hf_{}", "current-secret");
        std::fs::write(
            dir.join("config.json"),
            serde_json::json!({
                "api_key": current_api,
                "hf_token": current_hf,
                "language": "tr"
            })
            .to_string(),
        )
        .unwrap();
        let summary = restore_bundle(&dir, &bundle, now()).unwrap();
        assert!(summary.config_restored);
        assert!(summary.previous_config_backup.is_some());
        let restored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(restored["language"], "en");
        assert_eq!(restored["idle_alert_minutes"], 45);
        assert_eq!(restored["api_key"], format!("sk-{}", "current-secret"));
        assert_eq!(restored["hf_token"], format!("hf_{}", "current-secret"));
        assert!(restored.get("drive_client_secret").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn usage_history_and_chats_round_trip() {
        let dir = temp_dir("roundtrip");
        std::fs::create_dir_all(dir.join("usage_history")).unwrap();
        std::fs::write(
            dir.join("usage_history/default.jsonl"),
            "{\"ts\":\"2026-01-01T10:00:00Z\",\"balance_cu\":10.0,\"rate_per_hour\":1.0,\"active_assignments\":1}\n",
        )
        .unwrap();
        std::fs::write(dir.join("chats.json"), r#"[{"id":"c1","title":"hi","messages":[]}]"#).unwrap();

        let bundle = export_bundle(&dir, now()).unwrap();
        assert_eq!(bundle.usage_history.len(), 1);
        assert!(bundle.chats.is_some());

        let target = temp_dir("target");
        let summary = restore_bundle(&target, &bundle, now()).unwrap();
        assert_eq!(summary.usage_files, 1);
        assert!(summary.chats_restored);
        assert!(target.join("usage_history/default.jsonl").exists());
        assert!(target.join("chats.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&target);
    }

    #[test]
    fn invalid_backups_are_refused() {
        let dir = temp_dir("invalid");
        let bad = PathBuf::from("/nonexistent/backup.json");
        assert!(read_bundle_file(&bad).unwrap_err().starts_with(BACKUP_INVALID_PREFIX));

        let bundle = BackupBundle {
            schema: 99,
            app_version: "0".into(),
            exported_at: now().to_rfc3339(),
            config: serde_json::json!({}),
            usage_history: BTreeMap::new(),
            chats: None,
        };
        let err = restore_bundle(&dir, &bundle, now()).unwrap_err();
        assert!(err.starts_with(BACKUP_INVALID_PREFIX));
        assert!(!dir.join("config.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsafe_usage_history_names_are_rejected() {
        let dir = temp_dir("unsafe");
        let mut usage_history = BTreeMap::new();
        usage_history.insert("../evil".to_string(), vec!["x".to_string()]);
        let bundle = BackupBundle {
            schema: BACKUP_SCHEMA,
            app_version: "0".into(),
            exported_at: now().to_rfc3339(),
            config: serde_json::json!({}),
            usage_history,
            chats: None,
        };
        assert!(restore_bundle(&dir, &bundle, now()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
