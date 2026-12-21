//! Stable, machine-readable error codes for errors returned to the desktop UI.
//!
//! Tauri commands reject with a [`CommandError`], serialized as
//! `{"code": "ACCOUNT_NOT_FOUND", "message": "Account `x` not found."}`. The `message` is the
//! same human-readable English text the command returned before codes existed, so anything
//! that only displays or logs the message keeps working; the UI maps `code` to a localized
//! message and falls back to the text for [`ErrorCode::Unknown`].
//!
//! Internal helpers keep returning `Result<_, String>` (those strings also feed MCP tool
//! results, the OpenAI/Anthropic gateway, logs and service status text, whose wire formats must
//! not change). Codes are attached only at the Tauri boundary by [`ErrorCode::classify`], which
//! matches the message constants and constructors defined here and used at the error origins,
//! so a reworded message breaks this module's tests instead of silently losing its code.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Stable error codes. Serialized as SCREAMING_SNAKE_CASE strings; never rename a variant's
/// wire value, only add new ones (the UI treats unknown codes as [`ErrorCode::Unknown`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    /// `colab stop` failed; the Colab VM may still be running and consuming compute units.
    VmStopFailed,
    /// Kill All VMs stopped some VMs but not all of them.
    KillAllPartial,
    /// A duplicate session could not be stopped before re-provisioning.
    DuplicateStopFailed,
    /// The update's checksum/signature is missing, so it cannot be verified.
    UpdateUnverified,
    /// The update's checksum/signature did not match, or it came from an untrusted location.
    UpdateVerificationFailed,
    /// Checking GitHub Releases for updates failed.
    UpdateCheckFailed,
    /// Downloading the update failed or was interrupted.
    UpdateDownloadFailed,
    /// The downloaded update file is empty or has the wrong size.
    UpdateFileInvalid,
    /// The release has no downloadable asset for this platform.
    UpdateNoAsset,
    /// Google credentials expired or were revoked; the account must sign in again.
    AuthRequired,
    /// The action is blocked while services are running.
    ServicesActive,
    /// The OAuth sign-in was cancelled.
    OauthCancelled,
    /// The OAuth sign-in timed out waiting for the browser.
    OauthTimeout,
    /// The service is sleeping and auto-wake is disabled.
    ServiceSleeping,
    /// The referenced Colab account does not exist.
    AccountNotFound,
    /// The machine was already stopped / unassigned.
    AlreadyStopped,
    /// Unassigning a Colab machine failed.
    StopFailed,
    /// A configured port is outside 1-65535.
    PortRange,
    /// A configured local port is already taken by another process.
    PortInUse,
    /// A remote worker returned an error.
    WorkerError,
    /// An upstream streaming response failed.
    StreamError,
    /// A connection was refused.
    ConnectionRefused,
    /// An operation timed out.
    Timeout,
    /// The local API/MCP server could not start listening (permission, address or OS error).
    BindFailed,
    /// No Google OAuth client configuration is available.
    OauthConfigMissing,
    /// The Google OAuth sign-in was denied or its callback was invalid.
    OauthFailed,
    /// No google-colab-cli sign-in exists to import.
    CliTokenMissing,
    /// A custom model is missing its id or Hugging Face repo.
    ModelInvalid,
    /// The custom model to remove does not exist.
    ModelNotFound,
    /// Installing a verified update failed (package manager, git/build, or update directory).
    UpdateInstallFailed,
    /// A source-checkout self-update was refused because the repository has local changes.
    UpdateSourceDirty,
    /// The installed version is already the latest.
    UpdateUpToDate,
    /// A Blender model outside the built-in allowlist was requested (custom Blender models are
    /// not supported).
    BlenderModelNotAllowed,
    /// A live Blender session runs on a different GPU than requested; it was left running
    /// instead of being stopped (its scene would be lost).
    BlenderGpuMismatch,
    /// A Drive path was requested but Google Drive is not mounted on the VM.
    DriveNotMounted,
    /// Installing the agent skill (SKILL.md) failed.
    SkillInstallFailed,
    /// The skill target is a symlink or otherwise managed outside the app; it was not written.
    SkillTargetManagedExternally,
    /// The installed skill was edited locally; overwriting needs explicit confirmation.
    SkillLocallyModified,
    /// Installing the command-line shortcut (CLI shim) failed.
    CliShimInstallFailed,
    /// The worker's access token could not be delivered to the Colab VM.
    WorkerTokenDeliveryFailed,
    /// A gated Hugging Face model was started without a configured Hugging Face token.
    HfTokenRequired,
    /// Hugging Face rejected the configured token (invalid, expired, or missing read scope).
    HfTokenInvalid,
    /// The configured fine-grained Hugging Face token lacks permission to read gated repositories.
    HfTokenScopeInsufficient,
    /// The Hugging Face account does not have access to the gated model (license not accepted).
    HfAccessDenied,
    /// The Hugging Face model repository was not found (or is private without access).
    HfRepoNotFound,
    /// Checking Hugging Face access failed due to a transient network, timeout, or server error.
    HfPreflightFailed,
    /// A job log path was requested that is not inside the configured job log folders.
    JobPathNotAllowed,
    /// A backup file could not be parsed or has an unsupported layout.
    BackupInvalid,
    /// An external endpoint configuration is invalid (URL, kind or model id).
    ExternalEndpointInvalid,
    /// No specific code applies; the UI shows the (sanitized) message.
    Unknown,
}

impl ErrorCode {
    /// Wire value, e.g. `"ACCOUNT_NOT_FOUND"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VmStopFailed => "VM_STOP_FAILED",
            Self::KillAllPartial => "KILL_ALL_PARTIAL",
            Self::DuplicateStopFailed => "DUPLICATE_STOP_FAILED",
            Self::UpdateUnverified => "UPDATE_UNVERIFIED",
            Self::UpdateVerificationFailed => "UPDATE_VERIFICATION_FAILED",
            Self::UpdateCheckFailed => "UPDATE_CHECK_FAILED",
            Self::UpdateDownloadFailed => "UPDATE_DOWNLOAD_FAILED",
            Self::UpdateFileInvalid => "UPDATE_FILE_INVALID",
            Self::UpdateNoAsset => "UPDATE_NO_ASSET",
            Self::AuthRequired => "AUTH_REQUIRED",
            Self::ServicesActive => "SERVICES_ACTIVE",
            Self::OauthCancelled => "OAUTH_CANCELLED",
            Self::OauthTimeout => "OAUTH_TIMEOUT",
            Self::ServiceSleeping => "SERVICE_SLEEPING",
            Self::AccountNotFound => "ACCOUNT_NOT_FOUND",
            Self::AlreadyStopped => "ALREADY_STOPPED",
            Self::StopFailed => "STOP_FAILED",
            Self::PortRange => "PORT_RANGE",
            Self::PortInUse => "PORT_IN_USE",
            Self::WorkerError => "WORKER_ERROR",
            Self::StreamError => "STREAM_ERROR",
            Self::ConnectionRefused => "CONNECTION_REFUSED",
            Self::Timeout => "TIMEOUT",
            Self::BindFailed => "BIND_FAILED",
            Self::OauthConfigMissing => "OAUTH_CONFIG_MISSING",
            Self::OauthFailed => "OAUTH_FAILED",
            Self::CliTokenMissing => "CLI_TOKEN_MISSING",
            Self::ModelInvalid => "MODEL_INVALID",
            Self::ModelNotFound => "MODEL_NOT_FOUND",
            Self::UpdateInstallFailed => "UPDATE_INSTALL_FAILED",
            Self::UpdateSourceDirty => "UPDATE_SOURCE_DIRTY",
            Self::UpdateUpToDate => "UPDATE_UP_TO_DATE",
            Self::BlenderModelNotAllowed => "BLENDER_MODEL_NOT_ALLOWED",
            Self::BlenderGpuMismatch => "BLENDER_GPU_MISMATCH",
            Self::DriveNotMounted => "DRIVE_NOT_MOUNTED",
            Self::SkillInstallFailed => "SKILL_INSTALL_FAILED",
            Self::SkillTargetManagedExternally => "SKILL_TARGET_MANAGED_EXTERNALLY",
            Self::SkillLocallyModified => "SKILL_LOCALLY_MODIFIED",
            Self::CliShimInstallFailed => "CLI_SHIM_INSTALL_FAILED",
            Self::WorkerTokenDeliveryFailed => "WORKER_TOKEN_DELIVERY_FAILED",
            Self::HfTokenRequired => "HF_TOKEN_REQUIRED",
            Self::HfTokenInvalid => "HF_TOKEN_INVALID",
            Self::HfTokenScopeInsufficient => "HF_TOKEN_SCOPE_INSUFFICIENT",
            Self::HfAccessDenied => "HF_ACCESS_DENIED",
            Self::HfRepoNotFound => "HF_REPO_NOT_FOUND",
            Self::HfPreflightFailed => "HF_PREFLIGHT_FAILED",
            Self::JobPathNotAllowed => "JOB_PATH_NOT_ALLOWED",
            Self::BackupInvalid => "BACKUP_INVALID",
            Self::ExternalEndpointInvalid => "EXTERNAL_ENDPOINT_INVALID",
            Self::Unknown => "UNKNOWN",
        }
    }

    /// Assigns a code to a backend error message.
    ///
    /// The order mirrors the UI's English fallback in `ui/src/i18n/errorMessages.ts`: stop
    /// failures first (their details can mention auth or timeouts, but the important news is
    /// that a VM may still be running), updater integrity before the generic GitHub Releases
    /// check, and the broad "timed out" match last.
    pub fn classify(message: &str) -> Self {
        let lower = message.trim().to_lowercase();
        if lower.is_empty() {
            return Self::Unknown;
        }
        let starts = |p: &str| lower.starts_with(&p.to_lowercase());
        let has = |p: &str| lower.contains(&p.to_lowercase());

        if starts(crate::colab::tunnel::STOP_FAILED_PREFIX) {
            return Self::VmStopFailed;
        }
        if starts(KILL_ALL_PARTIAL_PREFIX) {
            return Self::KillAllPartial;
        }
        if starts(DUPLICATE_STOP_FAILED_PREFIX) {
            return Self::DuplicateStopFailed;
        }
        // Messages below end in tool output, OS errors or paths that can mention "401", "timed
        // out" or "connection refused"; match their own prefix before the substring rules.
        if OAUTH_FAILED_PREFIXES.iter().any(|p| starts(p)) {
            return Self::OauthFailed;
        }
        if starts(BIND_FAILED_PREFIX) {
            return if has(PORT_IN_USE_MARKER) {
                Self::PortInUse
            } else {
                Self::BindFailed
            };
        }
        // Blender/skill/CLI-shim errors end in tool output, OS errors or paths too.
        for (prefix, code) in [
            (
                BLENDER_MODEL_NOT_ALLOWED_PREFIX,
                Self::BlenderModelNotAllowed,
            ),
            (BLENDER_GPU_MISMATCH_PREFIX, Self::BlenderGpuMismatch),
            (DRIVE_NOT_MOUNTED_PREFIX, Self::DriveNotMounted),
            (SKILL_INSTALL_FAILED_PREFIX, Self::SkillInstallFailed),
            (
                SKILL_TARGET_MANAGED_EXTERNALLY_PREFIX,
                Self::SkillTargetManagedExternally,
            ),
            (SKILL_LOCALLY_MODIFIED_PREFIX, Self::SkillLocallyModified),
            (CLI_SHIM_INSTALL_FAILED_PREFIX, Self::CliShimInstallFailed),
            (
                WORKER_TOKEN_DELIVERY_FAILED_PREFIX,
                Self::WorkerTokenDeliveryFailed,
            ),
            (HF_TOKEN_REQUIRED_PREFIX, Self::HfTokenRequired),
            (HF_TOKEN_INVALID_PREFIX, Self::HfTokenInvalid),
            (HF_TOKEN_SCOPE_PREFIX, Self::HfTokenScopeInsufficient),
            (HF_ACCESS_DENIED_PREFIX, Self::HfAccessDenied),
            (HF_REPO_NOT_FOUND_PREFIX, Self::HfRepoNotFound),
            (HF_PREFLIGHT_FAILED_PREFIX, Self::HfPreflightFailed),
        ] {
            if starts(prefix) {
                return code;
            }
        }
        if let Some(hf_code) = classify_raw_hf_error(&lower) {
            return hf_code;
        }
        if starts(OAUTH_CONFIG_MISSING_PREFIX) {
            return Self::OauthConfigMissing;
        }
        if starts(CLI_TOKEN_MISSING_PREFIX) {
            return Self::CliTokenMissing;
        }
        if starts(MODEL_INVALID_PREFIX) {
            return Self::ModelInvalid;
        }
        if starts(MODEL_NOT_FOUND_PREFIX) {
            return Self::ModelNotFound;
        }
        if starts(UPDATE_SOURCE_DIRTY_PREFIX) {
            return Self::UpdateSourceDirty;
        }
        if starts(UPDATE_UP_TO_DATE_PREFIX) {
            return Self::UpdateUpToDate;
        }
        if UPDATE_INSTALL_FAILED_PREFIXES.iter().any(|p| starts(p)) {
            return Self::UpdateInstallFailed;
        }
        if [
            "publishes no sha-256 checksum",
            "has no signed checksum file",
            "is missing the signature",
            "checksum file has no sha-256 entry",
            "malformed sha-256 entry",
            "malformed update signature",
        ]
        .iter()
        .any(|p| has(p))
        {
            return Self::UpdateUnverified;
        }
        if [
            "failed sha-256 verification",
            "checksum mismatch between",
            "signature verification failed",
            "refusing to download update from untrusted location",
            "does not carry the release version",
        ]
        .iter()
        .any(|p| has(p))
        {
            return Self::UpdateVerificationFailed;
        }
        if has("github releases") || has("github release json") {
            return Self::UpdateCheckFailed;
        }
        if starts("failed to download update")
            || starts("download interrupted")
            || starts("failed to build download client")
        {
            return Self::UpdateDownloadFailed;
        }
        if has("downloaded update file is empty") || has("downloaded file size mismatch") {
            return Self::UpdateFileInvalid;
        }
        if starts("no downloadable release asset") {
            return Self::UpdateNoAsset;
        }
        if has("invalid_grant") || has("token expired") || contains_word(&lower, "401") {
            return Self::AuthRequired;
        }
        if has(SERVICES_ACTIVE_MARKER) {
            return Self::ServicesActive;
        }
        if has("oauth") && has("cancel") {
            return Self::OauthCancelled;
        }
        if has("oauth") && has("timed out") {
            return Self::OauthTimeout;
        }
        if has("service_sleeping") || (has("sleeping") && has("auto_wake")) {
            return Self::ServiceSleeping;
        }
        if lower.starts_with("account `") && lower.trim_end_matches('.').ends_with("` not found") {
            return Self::AccountNotFound;
        }
        if has(ALREADY_STOPPED_MESSAGE) {
            return Self::AlreadyStopped;
        }
        if starts(UNASSIGN_FAILED_PREFIX)
            || starts(UNASSIGN_UNEXPECTED_PREFIX)
            || starts(UNASSIGN_REFUSED_PREFIX)
        {
            return Self::StopFailed;
        }
        if has(PORT_RANGE_MESSAGE) {
            return Self::PortRange;
        }
        if has(PORT_IN_USE_MARKER) {
            return Self::PortInUse;
        }
        if contains_word(&lower, "worker returned error") {
            return Self::WorkerError;
        }
        if has("upstream streaming error") {
            return Self::StreamError;
        }
        if has("econnrefused") || has("connection refused") {
            return Self::ConnectionRefused;
        }
        if has("timed out") || contains_timeout_word(&lower) {
            return Self::Timeout;
        }
        if starts(JOB_PATH_NOT_ALLOWED_PREFIX) {
            return Self::JobPathNotAllowed;
        }
        if starts(BACKUP_INVALID_PREFIX) {
            return Self::BackupInvalid;
        }
        if starts(EXTERNAL_ENDPOINT_INVALID_PREFIX) {
            return Self::ExternalEndpointInvalid;
        }
        Self::Unknown
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `needle` occurs in `haystack` with no ASCII alphanumeric neighbour (so `401` does not match
/// inside port `:14012`).
fn contains_word(haystack: &str, needle: &str) -> bool {
    haystack.match_indices(needle).any(|(i, _)| {
        let before = haystack[..i].chars().next_back();
        let after = haystack[i + needle.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_alphanumeric())
            && !after.is_some_and(|c| c.is_ascii_alphanumeric())
    })
}

/// `timeout` not glued to an identifier with `_` (so `idle_timeout_minutes` does not match).
fn contains_timeout_word(lower: &str) -> bool {
    lower
        .match_indices("timeout")
        .any(|(i, m)| !lower[..i].ends_with('_') && !lower[i + m.len()..].starts_with('_'))
}

/// Prefix of the error returned when Kill All VMs leaves some VMs running.
pub(crate) const KILL_ALL_PARTIAL_PREFIX: &str = "Kill All VMs could not stop every VM";
/// Prefix of the error returned when a duplicate session survives a stop before re-provisioning.
pub(crate) const DUPLICATE_STOP_FAILED_PREFIX: &str = "Could not stop existing session";
/// Marker shared by "cannot switch/remove ... while services are active" errors.
pub(crate) const SERVICES_ACTIVE_MARKER: &str = "while services are active";
/// Error returned when the machine to stop was already unassigned.
pub(crate) const ALREADY_STOPPED_MESSAGE: &str =
    "The machine is no longer assigned (already stopped).";
pub(crate) const UNASSIGN_FAILED_PREFIX: &str = "Unassign failed";
pub(crate) const UNASSIGN_UNEXPECTED_PREFIX: &str = "Unexpected unassign output";
pub(crate) const UNASSIGN_REFUSED_PREFIX: &str = "Refusing to unassign";
/// Error returned when the API/MCP port is 0.
pub(crate) const PORT_RANGE_MESSAGE: &str = "Ports must be between 1 and 65535.";
/// Inserted into listener bind errors whose OS error is `AddrInUse` (OS wording varies).
pub(crate) const PORT_IN_USE_MARKER: &str = "port is already in use";

/// Prefix of API/MCP listener bind errors (`Failed to bind API server on http://...`).
pub(crate) const BIND_FAILED_PREFIX: &str = "Failed to bind ";
/// Prefixes of OAuth sign-in errors caused by a denied consent or an invalid callback.
pub(crate) const OAUTH_FAILED_PREFIXES: &[&str] = &[
    "OAuth authorization denied",
    "OAuth authorization code or redirect URL is empty",
    "Invalid OAuth redirect URL",
    "OAuth redirect URL did not contain",
    "OAuth state mismatch",
    "OAuth loopback callback did not include",
    "OAuth completion cancelled before",
    "No OAuth account flow is currently pending",
    "Failed to bind local OAuth callback listener",
    "Failed to read OAuth callback port",
];
/// Prefix of the errors about a missing/empty OAuth client configuration.
pub(crate) const OAUTH_CONFIG_MISSING_PREFIX: &str = "OAuth client config";
/// Prefix of the error returned when there is no google-colab-cli sign-in to import.
pub(crate) const CLI_TOKEN_MISSING_PREFIX: &str = "No existing google-colab-cli OAuth token";
/// Error returned when a custom model has no id or Hugging Face repo.
pub(crate) const JOB_PATH_NOT_ALLOWED_PREFIX: &str = "Job log path is not inside the configured job log folders";
pub(crate) const BACKUP_INVALID_PREFIX: &str = "Backup file is invalid";
pub(crate) const EXTERNAL_ENDPOINT_INVALID_PREFIX: &str = "External endpoint is invalid";

pub(crate) const MODEL_INVALID_MESSAGE: &str = "Model `id` and `hf_repo` are required.";
pub(crate) const MODEL_INVALID_PREFIX: &str = "Model `id` and `hf_repo` are required";
pub(crate) const MODEL_NOT_FOUND_PREFIX: &str = "Custom model `";
/// Prefix of the error returned when a source-checkout self-update finds local changes.
pub(crate) const UPDATE_SOURCE_DIRTY_PREFIX: &str = "Local repository at ";
pub(crate) const UPDATE_UP_TO_DATE_PREFIX: &str = "Already on the latest version";
/// Prefixes of failures while installing an already verified update.
pub(crate) const UPDATE_INSTALL_FAILED_PREFIXES: &[&str] = &[
    "Package installation failed",
    "Failed launching pkexec",
    "Failed moving verified update",
    "Failed to restrict updates directory",
    "Updates directory ",
    "Refusing release asset with unsafe",
    "Refusing update target with unsafe",
    "git fetch failed",
    "git pull --ff-only failed",
    "Build failed during self-update",
];

/// Prefix of the error returned when a Blender model id/repo is not in the built-in allowlist
/// (`colab_add_model`, the add-custom-model command, and Blender start).
pub(crate) const BLENDER_MODEL_NOT_ALLOWED_PREFIX: &str = "Blender model not allowed";
/// Prefix of the error returned when a live Blender session runs on a different GPU than the
/// one requested. The session is left running (no `colab stop`).
pub(crate) const BLENDER_GPU_MISMATCH_PREFIX: &str = "Blender GPU mismatch";
/// Prefix of the error returned when a `drive:` path is used but Google Drive is not mounted on
/// the VM. Deliberately distinct from the existing `drive.rs` mount-verification messages.
pub(crate) const DRIVE_NOT_MOUNTED_PREFIX: &str = "Google Drive is not mounted";
/// Prefix of skill (SKILL.md) installation failures.
pub(crate) const SKILL_INSTALL_FAILED_PREFIX: &str = "Skill install failed";
/// Prefix of the error returned when a skill target is a symlink / managed outside the app.
pub(crate) const SKILL_TARGET_MANAGED_EXTERNALLY_PREFIX: &str =
    "Skill target is managed externally";
/// Prefix of the error returned when an installed skill was edited locally and overwriting was
/// not confirmed.
pub(crate) const SKILL_LOCALLY_MODIFIED_PREFIX: &str = "Skill was modified locally";
/// Prefix of command-line shortcut (CLI shim) installation failures.
pub(crate) const CLI_SHIM_INSTALL_FAILED_PREFIX: &str = "CLI shortcut install failed";
/// Prefix of the error returned when the worker token could not be uploaded to the VM.
pub(crate) const WORKER_TOKEN_DELIVERY_FAILED_PREFIX: &str = "Worker token delivery failed";
/// Prefix of the error returned when a gated Hugging Face model has no configured token.
pub(crate) const HF_TOKEN_REQUIRED_PREFIX: &str = "Hugging Face token required";
/// Prefix of the error returned when Hugging Face rejects the configured token.
pub(crate) const HF_TOKEN_INVALID_PREFIX: &str = "Hugging Face token is invalid";
/// Prefix of the error returned when a fine-grained Hugging Face token lacks gated repo read scope.
pub(crate) const HF_TOKEN_SCOPE_PREFIX: &str = "Hugging Face token lacks gated repository access";
/// Prefix of the error returned when the Hugging Face account lacks gated repo access.
pub(crate) const HF_ACCESS_DENIED_PREFIX: &str = "Hugging Face access denied";
/// Prefix of the error returned when the Hugging Face model repository cannot be found.
pub(crate) const HF_REPO_NOT_FOUND_PREFIX: &str = "Hugging Face model repository not found";
/// Prefix of the error returned when Hugging Face preflight hits a transient failure.
pub(crate) const HF_PREFLIGHT_FAILED_PREFIX: &str = "Hugging Face access check failed";

/// Classifies raw Hugging Face Hub errors (for example from a remote worker traceback) so a
/// Hugging Face 401 is never misclassified as Google Colab `AUTH_REQUIRED`.
fn classify_raw_hf_error(lower: &str) -> Option<ErrorCode> {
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
        return Some(ErrorCode::HfTokenInvalid);
    }
    if lower.contains("fine-grained")
        || lower.contains("finegrained")
        || lower.contains("public gated repositories")
        || lower.contains("public gated repos")
        || (lower.contains("token settings")
            && (lower.contains("gated") || lower.contains("repository") || lower.contains("permission")))
    {
        return Some(ErrorCode::HfTokenScopeInsufficient);
    }
    if lower.contains("not in the authorized list")
        || (lower.contains("gated") && contains_word(lower, "403"))
        || (lower.contains("restricted") && contains_word(lower, "403"))
    {
        return Some(ErrorCode::HfAccessDenied);
    }
    if lower.contains("gated repo")
        || lower.contains("gatedrepo")
        || lower.contains("cannot access gated")
        || (lower.contains("access to model") && lower.contains("restricted"))
    {
        if lower.contains("please log in") || lower.contains("must be authenticated") {
            return Some(ErrorCode::HfTokenRequired);
        }
        return Some(ErrorCode::HfAccessDenied);
    }
    if lower.contains("repository not found")
        || lower.contains("repositorynotfound")
        || contains_word(lower, "404")
    {
        return Some(ErrorCode::HfRepoNotFound);
    }
    if contains_word(lower, "401") {
        return Some(ErrorCode::HfTokenInvalid);
    }
    if contains_word(lower, "403") {
        return Some(ErrorCode::HfAccessDenied);
    }
    None
}

/// Default reason stored on an MCP call the user rejected without typing one.
pub(crate) const MCP_REJECTED_BY_USER: &str = "Rejected by user";
/// Prefix of the error stored on an MCP call whose approval request expired.
pub(crate) const MCP_APPROVAL_TIMEOUT_PREFIX: &str = "Approval timed out after";

/// Message for an unknown account id.
pub(crate) fn account_not_found(account_id: &str) -> String {
    format!("Account `{account_id}` not found.")
}

/// Error a Tauri command rejects with: `{"code": "...", "message": "..."}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandError {
    pub code: ErrorCode,
    pub message: String,
}

impl CommandError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CommandError {}

impl From<String> for CommandError {
    fn from(message: String) -> Self {
        Self {
            code: ErrorCode::classify(&message),
            message,
        }
    }
}

impl From<&str> for CommandError {
    fn from(message: &str) -> Self {
        Self::from(message.to_string())
    }
}

/// Result type of Tauri commands.
pub type CommandResult<T> = Result<T, CommandError>;

#[cfg(test)]
mod tests {
    use super::*;

    fn code(msg: &str) -> ErrorCode {
        ErrorCode::classify(msg)
    }

    #[test]
    fn serializes_as_code_and_message_object() {
        let err = CommandError::from(account_not_found("acc-1"));
        assert_eq!(
            serde_json::to_value(&err).unwrap(),
            serde_json::json!({"code": "ACCOUNT_NOT_FOUND", "message": "Account `acc-1` not found."})
        );
        assert_eq!(err.to_string(), "Account `acc-1` not found.");
    }

    #[test]
    fn wire_values_match_as_str_for_every_code() {
        let all = [
            ErrorCode::VmStopFailed,
            ErrorCode::KillAllPartial,
            ErrorCode::DuplicateStopFailed,
            ErrorCode::UpdateUnverified,
            ErrorCode::UpdateVerificationFailed,
            ErrorCode::UpdateCheckFailed,
            ErrorCode::UpdateDownloadFailed,
            ErrorCode::UpdateFileInvalid,
            ErrorCode::UpdateNoAsset,
            ErrorCode::AuthRequired,
            ErrorCode::ServicesActive,
            ErrorCode::OauthCancelled,
            ErrorCode::OauthTimeout,
            ErrorCode::ServiceSleeping,
            ErrorCode::AccountNotFound,
            ErrorCode::AlreadyStopped,
            ErrorCode::StopFailed,
            ErrorCode::PortRange,
            ErrorCode::PortInUse,
            ErrorCode::WorkerError,
            ErrorCode::StreamError,
            ErrorCode::ConnectionRefused,
            ErrorCode::Timeout,
            ErrorCode::BindFailed,
            ErrorCode::OauthConfigMissing,
            ErrorCode::OauthFailed,
            ErrorCode::CliTokenMissing,
            ErrorCode::ModelInvalid,
            ErrorCode::ModelNotFound,
            ErrorCode::UpdateInstallFailed,
            ErrorCode::UpdateSourceDirty,
            ErrorCode::UpdateUpToDate,
            ErrorCode::BlenderModelNotAllowed,
            ErrorCode::BlenderGpuMismatch,
            ErrorCode::DriveNotMounted,
            ErrorCode::SkillInstallFailed,
            ErrorCode::SkillTargetManagedExternally,
            ErrorCode::SkillLocallyModified,
            ErrorCode::CliShimInstallFailed,
            ErrorCode::WorkerTokenDeliveryFailed,
            ErrorCode::HfTokenRequired,
            ErrorCode::HfTokenInvalid,
            ErrorCode::HfTokenScopeInsufficient,
            ErrorCode::HfAccessDenied,
            ErrorCode::HfRepoNotFound,
            ErrorCode::HfPreflightFailed,
            ErrorCode::JobPathNotAllowed,
            ErrorCode::BackupInvalid,
            ErrorCode::ExternalEndpointInvalid,
            ErrorCode::Unknown,
        ];
        for c in all {
            assert_eq!(
                serde_json::to_value(c).unwrap(),
                serde_json::json!(c.as_str())
            );
            assert_eq!(
                serde_json::from_value::<ErrorCode>(serde_json::json!(c.as_str())).unwrap(),
                c
            );
        }

        // The UI's code list (`ui/src/api/backendError.ts`) must know every backend code.
        let ui_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/src/api/backendError.ts");
        let ui_src = std::fs::read_to_string(&ui_path).expect("read ui backendError.ts");
        let ui_list = ui_src
            .split("BACKEND_ERROR_CODES = [")
            .nth(1)
            .and_then(|rest| rest.split("] as const").next())
            .expect("BACKEND_ERROR_CODES list");
        let ui_codes: Vec<&str> = ui_list
            .split(',')
            .map(|s| s.trim().trim_matches('\''))
            .filter(|s| !s.is_empty())
            .collect();
        let rust_codes: Vec<&str> = all.iter().map(|c| c.as_str()).collect();
        assert_eq!(
            ui_codes, rust_codes,
            "keep BACKEND_ERROR_CODES in sync with ErrorCode"
        );
    }

    #[test]
    fn classifies_user_facing_command_errors() {
        use ErrorCode::*;
        let cases: &[(&str, ErrorCode)] = &[
            ("Failed to bind API server on http://127.0.0.1:18400: Permission denied (os error 13)", BindFailed),
            ("Failed to bind MCP server on http://127.0.0.1:18401: address not available", BindFailed),
            ("OAuth client configuration not found. Install google-colab-cli, set COLAB_OAUTH_CLIENT_ID", OauthConfigMissing),
            ("OAuth client config `client_id` is empty", OauthConfigMissing),
            ("OAuth authorization denied: access_denied", OauthFailed),
            ("OAuth state mismatch \u{2014} rejecting callback for security.", OauthFailed),
            ("Invalid OAuth redirect URL: relative URL without a base", OauthFailed),
            ("OAuth authorization code or redirect URL is empty.", OauthFailed),
            ("Failed to bind local OAuth callback listener: Address in use", OauthFailed),
            ("OAuth sign-in cancelled.", OauthCancelled),
            ("No existing google-colab-cli OAuth token found in keyring or ~/.config/colab-cli/token.json.", CliTokenMissing),
            (MODEL_INVALID_MESSAGE, ModelInvalid),
            ("Custom model `my-model` not found.", ModelNotFound),
            ("Local repository at /srv/app has uncommitted changes. Commit or stash changes before self-updating", UpdateSourceDirty),
            ("Already on the latest version (v1.2.3).", UpdateUpToDate),
            ("Package installation failed (exit code Some(100)). Package is saved at /tmp/x.deb", UpdateInstallFailed),
            ("Failed launching pkexec to install .deb: not found", UpdateInstallFailed),
            ("Updates directory /x is not owned by the current user", UpdateInstallFailed),
        ];
        for (msg, want) in cases {
            assert_eq!(code(msg), *want, "{msg}");
        }
    }

    #[test]
    fn tool_output_in_a_message_does_not_change_its_category() {
        use ErrorCode::*;
        // The tails mention "connection refused", "401" and "timed out", which the generic
        // substring rules map to unrelated categories.
        for msg in [
            "git fetch failed: fatal: unable to access: Connection refused",
            "git pull --ff-only failed: error 401 from remote",
            "Build failed during self-update: step timed out",
            "Package installation failed (exit code Some(1)). Package is saved at /tmp/401.deb",
        ] {
            assert_eq!(code(msg), UpdateInstallFailed, "{msg}");
        }
        assert_eq!(
            code("OAuth authorization denied: request timed out, token expired"),
            OauthFailed
        );
        assert_eq!(
            code("Failed to bind API server on http://127.0.0.1:18400: connection refused"),
            BindFailed
        );
    }

    #[test]
    fn classifies_origin_constants_and_constructors() {
        assert_eq!(
            code(&account_not_found("a@b.c")),
            ErrorCode::AccountNotFound
        );
        assert_eq!(code(ALREADY_STOPPED_MESSAGE), ErrorCode::AlreadyStopped);
        assert_eq!(code(PORT_RANGE_MESSAGE), ErrorCode::PortRange);
        assert_eq!(
            code(&format!(
                "{}: timed out after 60s; still running",
                crate::colab::tunnel::STOP_FAILED_PREFIX
            )),
            ErrorCode::VmStopFailed
        );
        assert_eq!(
            code(&format!("{KILL_ALL_PARTIAL_PREFIX}: HTTP 401")),
            ErrorCode::KillAllPartial
        );
        assert_eq!(
            code(&format!(
                "{DUPLICATE_STOP_FAILED_PREFIX} `x` (hardware T4) before reprovisioning: timed out"
            )),
            ErrorCode::DuplicateStopFailed
        );
        assert_eq!(
            code(&format!("Cannot switch accounts {SERVICES_ACTIVE_MARKER} (llm). Stop active services first.")),
            ErrorCode::ServicesActive
        );
        assert_eq!(
            code(&format!("{UNASSIGN_FAILED_PREFIX}: boom")),
            ErrorCode::StopFailed
        );
        assert_eq!(
            code(&format!("{UNASSIGN_UNEXPECTED_PREFIX}: ?")),
            ErrorCode::StopFailed
        );
        assert_eq!(
            code(&format!("{UNASSIGN_REFUSED_PREFIX} invalid endpoint `x`")),
            ErrorCode::StopFailed
        );
        assert_eq!(
            code(&format!("Failed to bind API server on http://127.0.0.1:18400: {PORT_IN_USE_MARKER} (os error 98)")),
            ErrorCode::PortInUse
        );
    }

    /// Blender pipeline prefixes (WP-0a). Each message is built from the prefix constant the
    /// error origin uses, with tails that would otherwise hit the generic substring rules.
    #[test]
    fn classifies_blender_skill_and_shim_prefixes() {
        use ErrorCode::*;
        let cases: &[(&str, ErrorCode)] = &[
            (BLENDER_MODEL_NOT_ALLOWED_PREFIX, BlenderModelNotAllowed),
            (BLENDER_GPU_MISMATCH_PREFIX, BlenderGpuMismatch),
            (DRIVE_NOT_MOUNTED_PREFIX, DriveNotMounted),
            (SKILL_INSTALL_FAILED_PREFIX, SkillInstallFailed),
            (
                SKILL_TARGET_MANAGED_EXTERNALLY_PREFIX,
                SkillTargetManagedExternally,
            ),
            (SKILL_LOCALLY_MODIFIED_PREFIX, SkillLocallyModified),
            (CLI_SHIM_INSTALL_FAILED_PREFIX, CliShimInstallFailed),
            (
                WORKER_TOKEN_DELIVERY_FAILED_PREFIX,
                WorkerTokenDeliveryFailed,
            ),
        ];
        for (prefix, want) in cases {
            for tail in [
                "",
                ": details",
                ": HTTP 401 Unauthorized",
                ": `colab upload` timed out after 60s",
                ": connection refused",
                ": worker returned error 500",
                ": Custom model `x` not found",
                " while services are active",
            ] {
                let msg = format!("{prefix}{tail}");
                assert_eq!(code(&msg), *want, "{msg}");
                // Leading whitespace and case do not matter (like the other prefixes).
                assert_eq!(code(&format!("  {}", msg.to_uppercase())), *want, "{msg}");
            }
        }
        // No new prefix is a prefix of another code's prefix (each must stay unambiguous).
        let prefixes: Vec<&str> = cases.iter().map(|(p, _)| *p).collect();
        for (i, a) in prefixes.iter().enumerate() {
            for (j, b) in prefixes.iter().enumerate() {
                if i != j {
                    assert!(
                        !b.to_lowercase().starts_with(&a.to_lowercase()),
                        "{a:?} is a prefix of {b:?}"
                    );
                }
            }
        }
        // The UI's English fallback (`formatUserError`) mirrors each prefix.
        let ui_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ui/src/i18n/errorMessages.ts");
        let ui_src = std::fs::read_to_string(&ui_path).expect("read ui errorMessages.ts");
        for prefix in &prefixes {
            let quoted = format!("'{}'", prefix.to_lowercase());
            assert!(
                ui_src.contains(&quoted),
                "errorMessages.ts PREFIX_MESSAGES is missing {quoted}"
            );
        }
        // Realistic messages as the producing packages are expected to format them.
        assert_eq!(
            code(&format!("{BLENDER_GPU_MISMATCH_PREFIX}: the live Blender session `colabdash-blender` runs on L4, but T4 was requested. It was left running; stop Blender first to switch GPUs.")),
            BlenderGpuMismatch
        );
        assert_eq!(
            code(&format!("{BLENDER_MODEL_NOT_ALLOWED_PREFIX}: `blender/9.9` is not a supported Blender version.")),
            BlenderModelNotAllowed
        );
        // The existing drive.rs mount-verification messages keep their previous (generic) code.
        assert_eq!(
            code("`colab drivemount` exited with an error and /content/drive is not mounted."),
            Unknown
        );
        assert_eq!(
            code("Google Drive verification failed: /content/drive/MyDrive is not mounted."),
            Unknown
        );
        // Similar but unrelated wording does not match.
        assert_eq!(code("Blender model `x` loaded"), Unknown);
        assert_eq!(code("Skill installed"), Unknown);
    }

    #[test]
    fn classifies_updater_families_in_priority_order() {
        // "no checksum" mentions GitHub Releases but is an integrity problem first.
        assert_eq!(
            code("Release v1 publishes no SHA-256 checksum; download it manually from GitHub Releases."),
            ErrorCode::UpdateUnverified
        );
        assert_eq!(
            code("Malformed update signature (expected 64 bytes)"),
            ErrorCode::UpdateUnverified
        );
        assert_eq!(
            code("Checksum file has no SHA-256 entry for a.AppImage"),
            ErrorCode::UpdateUnverified
        );
        assert_eq!(
            code("Update signature verification FAILED; refusing to install"),
            ErrorCode::UpdateVerificationFailed
        );
        assert_eq!(
            code("Failed to reach GitHub Releases API: dns"),
            ErrorCode::UpdateCheckFailed
        );
        assert_eq!(
            code("Failed to parse GitHub release JSON: eof"),
            ErrorCode::UpdateCheckFailed
        );
        assert_eq!(
            code("Failed to download update asset: HTTP 404"),
            ErrorCode::UpdateDownloadFailed
        );
        assert_eq!(
            code("Download interrupted: reset"),
            ErrorCode::UpdateDownloadFailed
        );
        assert_eq!(
            code("Downloaded update file is empty"),
            ErrorCode::UpdateFileInvalid
        );
        assert_eq!(
            code("No downloadable release asset for linux"),
            ErrorCode::UpdateNoAsset
        );
    }

    #[test]
    fn classifies_auth_oauth_and_generic_failures() {
        assert_eq!(
            code("OAuth error (400): invalid_grant — bad"),
            ErrorCode::AuthRequired
        );
        assert_eq!(
            code("Usage request failed: HTTP 401 Unauthorized"),
            ErrorCode::AuthRequired
        );
        assert_eq!(
            code("OAuth sign-in was cancelled."),
            ErrorCode::OauthCancelled
        );
        assert_eq!(
            code("Timed out after 300s waiting for OAuth browser callback."),
            ErrorCode::OauthTimeout
        );
        assert_eq!(
            code("service_sleeping: llm is asleep"),
            ErrorCode::ServiceSleeping
        );
        assert_eq!(
            code("Upstream streaming error: eof"),
            ErrorCode::StreamError
        );
        assert_eq!(code("Worker returned error 500"), ErrorCode::WorkerError);
        assert_eq!(
            code("connect ECONNREFUSED 127.0.0.1:1"),
            ErrorCode::ConnectionRefused
        );
        assert_eq!(
            code("`colab assign` timed out after 30s"),
            ErrorCode::Timeout
        );
        assert_eq!(code("request timeout"), ErrorCode::Timeout);
    }

    #[test]
    fn unrelated_messages_stay_unknown() {
        assert_eq!(code(""), ErrorCode::Unknown);
        assert_eq!(code("Failed to write config"), ErrorCode::Unknown);
        // Port numbers containing 401 and identifiers containing timeout are not matches.
        assert_eq!(
            code("Listener on 127.0.0.1:14012 crashed"),
            ErrorCode::Unknown
        );
        assert_eq!(code("invalid idle_timeout_minutes"), ErrorCode::Unknown);
        // An account-scoped message that merely contains "not found" elsewhere.
        assert_eq!(code("Model `x` not found in catalog"), ErrorCode::Unknown);
    }

    /// Codes assigned to errors produced by the real origin functions (not copied literals), so
    /// rewording a message at its origin without updating the classifier fails here.
    mod origins {
        use super::*;
        use crate::config::AppConfig;
        use crate::state::AppState;
        use std::sync::Arc;

        #[test]
        fn unassign_outcomes() {
            let gone =
                crate::machines::interpret_unassign_output(true, "DASH_RESULT not_found", "");
            assert_eq!(
                CommandError::from(gone.unwrap_err()).code,
                ErrorCode::AlreadyStopped
            );
            let failed = crate::machines::interpret_unassign_output(false, "", "Traceback: boom");
            assert_eq!(
                CommandError::from(failed.unwrap_err()).code,
                ErrorCode::StopFailed
            );
            let odd = crate::machines::interpret_unassign_output(true, "???", "");
            assert_eq!(
                CommandError::from(odd.unwrap_err()).code,
                ErrorCode::StopFailed
            );
        }

        #[tokio::test]
        async fn unknown_account_is_account_not_found() {
            let state = AppState::new(AppConfig::default());
            let err = state
                .remove_account_state("missing@example.com")
                .await
                .unwrap_err();
            let err = CommandError::from(err);
            assert_eq!(err.code, ErrorCode::AccountNotFound);
            assert_eq!(err.message, "Account `missing@example.com` not found.");
            let err = state
                .switch_active_account_state("missing@example.com")
                .await
                .unwrap_err();
            assert_eq!(CommandError::from(err).code, ErrorCode::AccountNotFound);
        }

        #[tokio::test]
        async fn port_zero_is_port_range() {
            let state = AppState::new(AppConfig::default());
            let err = crate::api::reconcile_servers(Arc::clone(&state), 0, 0)
                .await
                .unwrap_err();
            assert_eq!(CommandError::from(err).code, ErrorCode::PortRange);
        }

        #[tokio::test]
        async fn occupied_port_is_port_in_use() {
            let blocker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = blocker.local_addr().unwrap().port();
            let state = AppState::new(AppConfig::default());
            let err = crate::api::reconcile_servers(Arc::clone(&state), port, port)
                .await
                .unwrap_err();
            let err = CommandError::from(err);
            assert_eq!(err.code, ErrorCode::PortInUse, "{}", err.message);
            assert!(err
                .message
                .starts_with("Failed to bind API server on http://127.0.0.1:"));
            drop(blocker);
        }

        #[tokio::test]
        async fn ui_snapshots_carry_service_error_codes_but_mcp_snapshots_do_not() {
            use crate::config::ServiceId;
            let state = AppState::new(AppConfig::default());
            {
                let mut services = state.services.write().await;
                let rt = services.get_mut(&ServiceId::QwenVl).expect("qwen runtime");
                rt.error_message = Some(format!(
                    "{} `colab-qwen`: boom. It may still be running and consuming compute units; retry Stop.",
                    crate::colab::tunnel::STOP_FAILED_PREFIX
                ));
            }
            let ui = serde_json::to_value(state.ui_dashboard_snapshot().await).unwrap();
            assert_eq!(ui["services"]["qwen_vl"]["error_code"], "VM_STOP_FAILED");
            // Services without an error carry no code.
            let others = ui["services"].as_object().unwrap();
            assert!(others
                .iter()
                .filter(|(k, _)| k.as_str() != "qwen_vl")
                .all(|(_, v)| v.get("error_code").is_none()));
            // The MCP `colab://status` resource and diagnostics keep their previous shape.
            let raw = serde_json::to_value(state.dashboard_snapshot().await).unwrap();
            assert!(raw["services"]["qwen_vl"].get("error_code").is_none());
        }

        #[test]
        fn raw_hf_401_is_never_misclassified_as_google_auth_required() {
            let observed = "Remote worker `qwen_vl` failed: 401 Client Error: Unauthorized for url: https://huggingface.co/BILGEM-AI/Bilge-gemma3-27b-translate/resolve/revision/BILGE_ADDITIONAL_TERMS.txt. Cannot access gated repo. Access to model BILGEM-AI/Bilge-gemma3-27b-translate is restricted. You must have access to it and be authenticated to access it. Please log in.";
            assert_eq!(ErrorCode::classify(observed), ErrorCode::HfTokenRequired);
            assert_ne!(ErrorCode::classify(observed), ErrorCode::AuthRequired);

            assert_eq!(
                ErrorCode::classify("401 Client Error: Invalid username or password for url: https://huggingface.co/api/whoami-v2"),
                ErrorCode::HfTokenInvalid
            );
            assert_eq!(
                ErrorCode::classify("403 Client Error: Access to model BILGEM-AI/Bilge-9B-base is restricted and you are not in the authorized list. https://huggingface.co/BILGEM-AI/Bilge-9B-base"),
                ErrorCode::HfAccessDenied
            );
            assert_eq!(
                ErrorCode::classify("403 Client Error: Forbidden for url: https://huggingface.co/BILGEM-AI/Bilge-gemma3-27b-translate/resolve/main/config.json. Please enable access to public gated repositories in your fine-grained token settings to view this repository."),
                ErrorCode::HfTokenScopeInsufficient
            );
            assert_eq!(
                ErrorCode::classify("Hugging Face token lacks gated repository access for `BILGEM-AI/Bilge-gemma3-27b-translate`."),
                ErrorCode::HfTokenScopeInsufficient
            );
            assert_eq!(
                ErrorCode::classify("404 Client Error: Repository Not Found for url: https://huggingface.co/org/missing"),
                ErrorCode::HfRepoNotFound
            );
            assert_eq!(
                ErrorCode::classify("Hugging Face access check failed for `BILGEM-AI/Bilge-9B-base`: timed out"),
                ErrorCode::HfPreflightFailed
            );
            // Google Colab 401 still maps to AuthRequired.
            assert_eq!(
                ErrorCode::classify("Google Colab authentication expired (HTTP 401). Reconnect your account in Settings."),
                ErrorCode::AuthRequired
            );
        }
    }
}
