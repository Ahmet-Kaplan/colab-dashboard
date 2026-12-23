pub mod backend;
pub mod cli;
pub mod connector;
pub mod drive;
pub mod drive_oauth;
mod drive_api;
pub mod drive_inventory;
pub mod hf_preflight;
pub mod machine_request;
pub mod model_validation;
pub mod progress;
pub mod provisioning;
pub mod tunnel;
pub mod worker;

#[cfg(test)]
mod tests;

pub use backend::{list_sessions_for_state, selected_backend, stop_named_session};
pub use cli::{
    check_setup, check_setup_for_state, list_sessions, list_sessions_by_account,
    parse_sessions_output, parse_usage_output, refresh_usage_best_effort,
    refresh_usage_internal, get_usage, resolve_colab_bin, resolve_colab_invoker,
    resolve_ssh_identity, AccountSessions, ColabInvoker, ParsedUsage,
};
pub(crate) use cli::is_usage_auth_error;
pub use drive::{
    confirm_drive_auth, connect_drive,
    verify_drive_mounted, DriveBrowseResult, DriveCacheEntry, DriveCacheSummary,
};
pub use hf_preflight::inspect_hf_model_repo;
pub use model_validation::ModelInspectionResult;
pub use drive_oauth::{setup_persistent_drive, clear_persistent_drive};
pub use drive_api::{
    browse_drive_models, ensure_folder, inspect_drive_cache, inspect_drive_model_path,
    list_file_entries, open_download, upload_local_file, DriveFileEntry,
};
pub use progress::{parse_progress_line, LiveSessionInfo, ParsedProgress};
pub(crate) use progress::{
    evaluate_worker_health, extract_vm_resources_from_health, WorkerHealthEval,
    WorkerHealthResponse,
};
pub use provisioning::{start_service, start_service_interactive, approve_fallback_gpu_once, start_service_on_machine, start_service_with_options};
pub(crate) use provisioning::refuse_gpu_change_of_running_blender;
pub(crate) use tunnel::kill_tunnel;
pub use tunnel::{
    ensure_tunnel_healthy, kill_all_vms, kill_all_vms_with_reason, stop_service,
    stop_service_with_reason, stop_services,
};
pub use worker::{
    build_remote_exec_launch_script, build_remote_launch_command, pip_packages_for_service,
};

#[cfg(target_os = "windows")]
pub(super) const SSH_NULL_HOSTS: &str = "NUL";
#[cfg(not(target_os = "windows"))]
pub(super) const SSH_NULL_HOSTS: &str = "/dev/null";

pub(super) const MAX_SSH_LAUNCH_ATTEMPTS: usize = 2;
pub(super) const MAX_TUNNEL_SPAWN_ATTEMPTS: usize = 2;

/// Whether a dead SSH tunnel may be spawned again. `attempts` counts the spawns since the last
/// healthy `/health` response (the first spawn included), so the cap applies to consecutive
/// failures and not to the whole start.
pub(super) fn tunnel_respawn_allowed(attempts: usize) -> bool {
    attempts < MAX_TUNNEL_SPAWN_ATTEMPTS
}

use tokio::process::Command;

pub const DEFAULT_SSH_LAUNCH_TIMEOUT_SECS: u64 = 120;
pub const DEFAULT_EXEC_LAUNCH_TIMEOUT_SECS: u64 = 30;

pub fn ssh_launch_timeout_secs() -> u64 {
    crate::env_check::parse_positive_u64_env(
        std::env::var("COLAB_SSH_LAUNCH_TIMEOUT_SECS").ok().as_deref(),
        DEFAULT_SSH_LAUNCH_TIMEOUT_SECS,
    )
}

pub(crate) fn apply_non_interactive_ssh_env(cmd: &mut Command, strip_display: bool) {
    cmd.env("SSH_ASKPASS_REQUIRE", "never")
        .env("SSH_ASKPASS", "")
        .env("GIT_TERMINAL_PROMPT", "0");
    if strip_display {
        cmd.env_remove("DISPLAY");
    }
}
