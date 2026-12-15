use super::{default_authorized_user_type, DEFAULT_OAUTH_TOKEN_URL};
use crate::config::AppConfig;
use crate::state::{AppState, ColabAccountSummary, LogLevel, UsageSnapshot};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;


#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountRecord {
    pub id: String,
    pub email: String,
    pub label: String,
    pub added_at: String,
    #[serde(default)]
    pub reauth_required: bool,
    #[serde(default)]
    pub last_usage: Option<UsageSnapshot>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountsFile {
    #[serde(default)]
    pub active_account_id: Option<String>,
    #[serde(default)]
    pub accounts: Vec<AccountRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthorizedUserCredentials {
    #[serde(rename = "type", default = "default_authorized_user_type")]
    pub cred_type: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    pub refresh_token: String,
    #[serde(default, alias = "access_token", skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe_domain: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColabAccountContext {
    pub account_id: String,
    pub authorized_user_path: PathBuf,
    pub sessions_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct CachedAccessToken {
    pub access_token: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct AccountsStore {
    root_dir: Option<PathBuf>,
    pub active_account_id: Option<String>,
    pub accounts: Vec<AccountRecord>,
}

impl AccountsStore {
    pub fn empty() -> Self {
        Self {
            root_dir: None,
            active_account_id: None,
            accounts: Vec::new(),
        }
    }

    pub fn load_from_default_dir() -> Self {
        Self::load_from_dir(AppConfig::app_config_dir())
    }

    pub fn load_from_dir(root: PathBuf) -> Self {
        let accounts_path = root.join("accounts.json");
        let _ = ensure_private_dir_if_exists(&root);
        let _ = ensure_private_dir_if_exists(&root.join("accounts"));

        let mut parsed = if accounts_path.is_file() {
            let _ = enforce_private_file_perms(&accounts_path);
            match std::fs::read_to_string(&accounts_path) {
                Ok(raw) => match serde_json::from_str::<AccountsFile>(&raw) {
                    Ok(v) => v,
                    Err(e) => {
                        crate::config::quarantine_corrupt_json(
                            &accounts_path,
                            &format!("accounts.json parse error: {e}"),
                        );
                        AccountsFile::default()
                    }
                },
                Err(_) => AccountsFile::default(),
            }
        } else {
            AccountsFile::default()
        };

        // Deduplicate by ID and case-insensitive email
        let mut seen_ids = HashSet::new();
        let mut seen_emails = HashSet::new();
        let mut deduped = Vec::with_capacity(parsed.accounts.len());
        for mut acct in parsed.accounts.drain(..) {
            acct.id = acct.id.trim().to_string();
            acct.email = acct.email.trim().to_string();
            if acct.id.is_empty() || acct.email.is_empty() {
                continue;
            }
            let email_key = acct.email.to_ascii_lowercase();
            if !seen_ids.insert(acct.id.clone()) || !seen_emails.insert(email_key) {
                continue;
            }
            if acct.label.trim().is_empty() {
                acct.label = acct.email.clone();
            }
            let acct_dir = root.join("accounts").join(&acct.id);
            let _ = ensure_private_dir_if_exists(&acct_dir);
            let _ = enforce_private_file_perms(&acct_dir.join("authorized_user.json"));
            let _ = enforce_private_file_perms(&acct_dir.join("sessions.json"));
            let _ = enforce_private_file_perms(&acct_dir.join("drive_oauth.json"));
            deduped.push(acct);
        }

        let active = parsed
            .active_account_id
            .filter(|id| deduped.iter().any(|a| &a.id == id))
            .or_else(|| deduped.first().map(|a| a.id.clone()));

        Self {
            root_dir: Some(root),
            active_account_id: active,
            accounts: deduped,
        }
    }

    pub fn root_dir(&self) -> Option<&Path> {
        self.root_dir.as_deref()
    }

    pub fn account_dir(&self, account_id: &str) -> Option<PathBuf> {
        self.root_dir
            .as_ref()
            .map(|r| r.join("accounts").join(account_id))
    }

    pub fn authorized_user_path(&self, account_id: &str) -> Option<PathBuf> {
        self.account_dir(account_id)
            .map(|d| d.join("authorized_user.json"))
    }

    pub fn sessions_path(&self, account_id: &str) -> Option<PathBuf> {
        self.account_dir(account_id).map(|d| d.join("sessions.json"))
    }

    pub fn drive_oauth_path(&self, account_id: &str) -> Option<PathBuf> {
        self.account_dir(account_id)
            .map(|d| d.join("drive_oauth.json"))
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(root) = &self.root_dir else {
            return Ok(());
        };
        ensure_private_dir(root)?;
        let file = AccountsFile {
            active_account_id: self.active_account_id.clone(),
            accounts: self.accounts.clone(),
        };
        let json = serde_json::to_string_pretty(&file)
            .map_err(|e| format!("Failed to serialize accounts registry: {e}"))?;
        write_private_file(&root.join("accounts.json"), json.as_bytes())
    }

    pub fn write_authorized_user(
        &self,
        account_id: &str,
        creds: &AuthorizedUserCredentials,
    ) -> Result<PathBuf, String> {
        let Some(root) = &self.root_dir else {
            return Err("In-memory test account store has no root directory".to_string());
        };
        ensure_private_dir(root)?;
        ensure_private_dir(&root.join("accounts"))?;
        let acct_dir = root.join("accounts").join(account_id);
        ensure_private_dir(&acct_dir)?;

        let mut normalized = creds.clone();
        normalized.cred_type = default_authorized_user_type();
        if normalized.token_uri.as_deref().unwrap_or("").trim().is_empty() {
            normalized.token_uri = Some(DEFAULT_OAUTH_TOKEN_URL.to_string());
        }

        let path = acct_dir.join("authorized_user.json");
        let json = serde_json::to_string_pretty(&normalized)
            .map_err(|e| format!("Failed to serialize authorized_user.json: {e}"))?;
        write_private_file(&path, json.as_bytes())?;
        Ok(path)
    }

    pub fn read_authorized_user(&self, account_id: &str) -> Result<AuthorizedUserCredentials, String> {
        let path = self
            .authorized_user_path(account_id)
            .ok_or_else(|| "Account store has no disk directory".to_string())?;
        let raw = std::fs::read_to_string(&path).map_err(|e| {
            format!(
                "Failed to read credentials for account `{account_id}` at {}: {e}",
                path.display()
            )
        })?;
        let mut creds = serde_json::from_str::<AuthorizedUserCredentials>(&raw).map_err(|e| {
            format!(
                "Failed to parse credentials for account `{account_id}`: {e}"
            )
        })?;
        if creds.refresh_token.trim().is_empty() {
            return Err(format!(
                "Credentials for account `{account_id}` are missing refresh_token"
            ));
        }
        if creds.cred_type.trim().is_empty() {
            creds.cred_type = default_authorized_user_type();
        }
        Ok(creds)
    }

    pub fn ensure_sessions_file(&self, account_id: &str) -> Result<PathBuf, String> {
        let Some(root) = &self.root_dir else {
            return Err("Account store has no disk directory".to_string());
        };
        ensure_private_dir(root)?;
        ensure_private_dir(&root.join("accounts"))?;
        let acct_dir = root.join("accounts").join(account_id);
        ensure_private_dir(&acct_dir)?;
        let path = acct_dir.join("sessions.json");
        if !path.exists() {
            write_private_file(&path, b"{}")?;
        } else {
            let _ = enforce_private_file_perms(&path);
        }
        Ok(path)
    }

    pub fn account_context(&self, account_id: &str) -> Option<ColabAccountContext> {
        if !self.accounts.iter().any(|a| a.id == account_id) {
            return None;
        }
        let auth_path = self.authorized_user_path(account_id)?;
        let sessions_path = self
            .ensure_sessions_file(account_id)
            .ok()
            .or_else(|| self.sessions_path(account_id))?;
        Some(ColabAccountContext {
            account_id: account_id.to_string(),
            authorized_user_path: auth_path,
            sessions_path,
        })
    }
}

pub(crate) fn ensure_private_dir(path: &Path) -> Result<(), String> {
    if !path.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(path)
                .map_err(|e| format!("Failed to create directory {}: {e}", path.display()))?;
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(path)
                .map_err(|e| format!("Failed to create directory {}: {e}", path.display()))?;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("Failed to set 0700 on {}: {e}", path.display()))?;
    }
    Ok(())
}

fn ensure_private_dir_if_exists(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("Failed to set 0700 on {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

pub(crate) fn write_private_file(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4()));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("Failed to open {} for writing: {e}", tmp.display()))?;
        file.write_all(data)
            .and_then(|_| file.sync_all())
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("Failed to write {}: {e}", tmp.display())
            })?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Failed to set 0600 on {}: {e}", tmp.display())
        })?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Failed to commit {}: {e}", path.display())
        })?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp, data).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Failed to write {}: {e}", tmp.display())
        })?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Failed to commit {}: {e}", path.display())
        })?;
    }
    Ok(())
}

pub(crate) fn enforce_private_file_perms(path: &Path) -> Result<(), String> {
    if path.is_file() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("Failed to set 0600 on {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

pub async fn list_accounts(state: &Arc<AppState>) -> Vec<ColabAccountSummary> {
    state.list_account_summaries().await
}

pub async fn remove_account(state: &Arc<AppState>, account_id: String) -> Result<(), String> {
    let _switch_guard = state.switch_account_lock.lock().await;
    let (_new_active, dir_to_remove) = state.remove_account_state(&account_id).await?;
    if let Some(dir) = dir_to_remove {
        if dir.exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    state
        .push_log(
            None,
            LogLevel::Info,
            format!("Removed Colab account `{account_id}`"),
        )
        .await;
    Ok(())
}

pub async fn switch_account(state: &Arc<AppState>, account_id: String) -> Result<(), String> {
    let _switch_guard = state.switch_account_lock.lock().await;
    // A machine request searches on the account it was started for; do not let it land a VM on
    // an account the dashboard no longer shows.
    crate::colab::machine_request::cancel(state).await;
    let summary = state.switch_active_account_state(&account_id).await?;
    state
        .push_log(
            None,
            LogLevel::Info,
            format!("Switched active Colab account to `{}`", summary.id),
        )
        .await;
    Ok(())
}

