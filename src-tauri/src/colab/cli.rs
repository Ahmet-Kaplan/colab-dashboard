use super::apply_non_interactive_ssh_env;
use super::progress::{parse_progress_line, LiveSessionInfo};
use crate::accounts::ColabAccountContext;
use crate::config::ServiceId;
use crate::process::{
    configure_detached_session, kill_child_group, kill_process_group_sync, PgidRegistry,
    ProcessGroupDropGuard,
};
use crate::state::{
    AppState, ColabSetupStatus, DriveStatus, LogLevel, ServiceStatus, UsageSnapshot,
};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use futures_util::stream::{self, StreamExt};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedUsage {
    pub balance_cu: Option<f64>,
    pub usage_rate_per_hour: Option<f64>,
    pub active_assignments: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColabInvoker {
    Native(PathBuf),
    #[cfg(target_os = "windows")]
    Wsl,
}

fn quote_cli_arg(raw: &str) -> String {
    if raw.contains(char::is_whitespace) {
        format!("\"{raw}\"")
    } else {
        raw.to_string()
    }
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn merge_wslenv(existing: Option<&str>, entry: &str) -> String {
    let mut parts: Vec<String> = existing
        .unwrap_or("")
        .split(':')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let entry_key = entry.split('/').next().unwrap_or(entry);
    if !parts
        .iter()
        .any(|p| p.split('/').next().unwrap_or(p) == entry_key)
    {
        parts.push(entry.to_string());
    }
    parts.join(":")
}

impl ColabInvoker {
    pub fn build_command(&self) -> Command {
        match self {
            ColabInvoker::Native(bin) => Command::new(bin),
            #[cfg(target_os = "windows")]
            ColabInvoker::Wsl => {
                let mut cmd = Command::new("wsl");
                cmd.arg("colab");
                cmd
            }
        }
    }

    pub fn display_path(&self) -> String {
        match self {
            ColabInvoker::Native(bin) => bin.display().to_string(),
            #[cfg(target_os = "windows")]
            ColabInvoker::Wsl => "wsl colab".to_string(),
        }
    }

    pub fn apply_auth_to_command(&self, cmd: &mut Command, auth: Option<&ColabAccountContext>) {
        let Some(ctx) = auth else {
            return;
        };
        let sessions = self.format_local_path(&ctx.sessions_path);
        cmd.args(["--auth", "adc", "--config", &sessions]);
        self.apply_auth_to_ssh_command(cmd, auth);
    }

    pub fn apply_auth_to_ssh_command(&self, cmd: &mut Command, auth: Option<&ColabAccountContext>) {
        let Some(ctx) = auth else {
            return;
        };
        let creds = self.format_local_path(&ctx.authorized_user_path);
        cmd.env("GOOGLE_APPLICATION_CREDENTIALS", &creds);
        #[cfg(target_os = "windows")]
        if matches!(self, ColabInvoker::Wsl) {
            let merged = merge_wslenv(
                std::env::var("WSLENV").ok().as_deref(),
                "GOOGLE_APPLICATION_CREDENTIALS",
            );
            cmd.env("WSLENV", merged);
        }
    }

    pub fn proxy_command_for_session(&self, session_name: &str) -> String {
        self.proxy_command_for_session_with_auth(session_name, None)
    }

    pub fn proxy_command_for_session_with_auth(
        &self,
        session_name: &str,
        auth: Option<&ColabAccountContext>,
    ) -> String {
        self.proxy_command_for_tunnel(session_name, auth, None)
    }

    /// The tunnel's ProxyCommand. `identity` is passed as `--identity` so the public key the
    /// colab CLI announces is the one `ssh -i` then authenticates with; `None` leaves the CLI
    /// on its default (`~/.ssh/id_ed25519.pub`, `id_ecdsa.pub`).
    pub fn proxy_command_for_tunnel(
        &self,
        session_name: &str,
        auth: Option<&ColabAccountContext>,
        identity: Option<&std::path::Path>,
    ) -> String {
        let identity_arg = match identity {
            Some(key) => format!("--identity {} ", quote_cli_arg(&self.format_local_path(key))),
            None => String::new(),
        };
        let auth_prefix = match auth {
            Some(ctx) => {
                let sessions = quote_cli_arg(&self.format_local_path(&ctx.sessions_path));
                format!("--auth adc --config {sessions} ")
            }
            None => String::new(),
        };
        match self {
            ColabInvoker::Native(bin) => {
                let raw = bin.display().to_string();
                let quoted = quote_cli_arg(&raw);
                format!("{quoted} {auth_prefix}ssh {identity_arg}--proxy-mode -s {session_name}")
            }
            #[cfg(target_os = "windows")]
            ColabInvoker::Wsl => {
                format!("wsl colab {auth_prefix}ssh {identity_arg}--proxy-mode -s {session_name}")
            }
        }
    }

    pub fn format_local_path(&self, path: &std::path::Path) -> String {
        match self {
            ColabInvoker::Native(_) => path.display().to_string(),
            #[cfg(target_os = "windows")]
            ColabInvoker::Wsl => windows_path_to_wsl(path),
        }
    }
}

/// Resolves the first available SSH private key matching `google-colab-cli`'s default order.
pub fn resolve_ssh_identity() -> Option<PathBuf> {
    let ssh_dir = dirs::home_dir()?.join(".ssh");
    resolve_ssh_identity_in(&ssh_dir)
}

pub(crate) fn resolve_ssh_identity_in(ssh_dir: &std::path::Path) -> Option<PathBuf> {
    for name in ["id_ed25519", "id_ecdsa"] {
        let candidate = ssh_dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// The private key used for `colab ssh` and the SSH tunnel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SshIdentity {
    /// The user's own `~/.ssh/id_ed25519` / `id_ecdsa`, which the colab CLI finds by itself.
    Own(PathBuf),
    /// A key the app generated because `~/.ssh` has none; must be passed with `--identity`.
    Managed(PathBuf),
}

impl SshIdentity {
    pub(crate) fn path(&self) -> &std::path::Path {
        match self {
            SshIdentity::Own(p) | SshIdentity::Managed(p) => p,
        }
    }

    pub(crate) fn managed_path(&self) -> Option<&std::path::Path> {
        match self {
            SshIdentity::Own(_) => None,
            SshIdentity::Managed(p) => Some(p),
        }
    }
}

/// Where the app keeps its own SSH key pair. The user's `~/.ssh` is never written to.
fn managed_ssh_dir() -> PathBuf {
    // Unit tests must not create keys in the user's real config directory.
    #[cfg(test)]
    let base = std::env::temp_dir()
        .join(format!("colab-dashboard-test-{}", std::process::id()))
        .join("colab-dashboard");
    #[cfg(not(test))]
    let base = crate::config::AppConfig::app_config_dir();
    base.join("ssh")
}

/// The user's own key when `~/.ssh` has one, otherwise the app-managed key (generated on first
/// use). google-colab-cli refuses `colab ssh` without a public key, so a machine without one
/// could neither use the ssh launch fallback nor open the SSH tunnel.
pub(crate) fn ssh_identity() -> Result<SshIdentity, String> {
    if let Some(own) = resolve_ssh_identity() {
        return Ok(SshIdentity::Own(own));
    }
    ensure_managed_ssh_identity_in(&managed_ssh_dir(), "ssh-keygen").map(SshIdentity::Managed)
}

/// Returns `<dir>/id_ed25519`, generating the pair with `keygen` when it is missing.
///
/// The pair is generated in a private sibling directory and renamed into place in one step, so
/// a crash or a second process (another service start, the MCP bridge) never leaves or sees a
/// half-written pair: whoever renames first wins and everyone uses that key.
pub(crate) fn ensure_managed_ssh_identity_in(
    dir: &std::path::Path,
    keygen: &str,
) -> Result<PathBuf, String> {
    const KEY: &str = "id_ed25519";
    const PUB: &str = "id_ed25519.pub";
    let complete = |d: &std::path::Path| d.join(KEY).is_file() && d.join(PUB).is_file();
    if complete(dir) {
        return Ok(dir.join(KEY));
    }
    let parent = dir
        .parent()
        .ok_or_else(|| format!("invalid SSH key directory `{}`", dir.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
    let staging = parent.join(format!(".ssh-new-{}", uuid::Uuid::new_v4().simple()));
    {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&staging)
            .map_err(|e| format!("cannot create `{}`: {e}", staging.display()))?;
    }
    let discard = |staging: &std::path::Path| {
        let _ = std::fs::remove_dir_all(staging);
    };

    let generated = std::process::Command::new(keygen)
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "colab-dashboard", "-f"])
        .arg(staging.join(KEY))
        .stdin(Stdio::null())
        .output();
    let out = match generated {
        Ok(out) => out,
        Err(e) => {
            discard(&staging);
            return Err(format!(
                "No SSH key (id_ed25519 / id_ecdsa) in ~/.ssh and `{keygen}` could not be run \
                 to create one ({e}). Install OpenSSH, or run `ssh-keygen -t ed25519` once."
            ));
        }
    };
    if !out.status.success() || !complete(&staging) {
        discard(&staging);
        return Err(format!(
            "`{keygen}` could not create an SSH key for the app: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    // An incomplete directory can only be a leftover of manual edits; it blocks the rename.
    if dir.exists() && !complete(dir) {
        let _ = std::fs::remove_dir_all(dir);
    }
    match std::fs::rename(&staging, dir) {
        Ok(()) => Ok(dir.join(KEY)),
        Err(_) if complete(dir) => {
            // Another start created the key meanwhile: use that one.
            discard(&staging);
            Ok(dir.join(KEY))
        }
        Err(e) => {
            discard(&staging);
            Err(format!("cannot store the app's SSH key in `{}`: {e}", dir.display()))
        }
    }
}

/// `args` for the colab CLI, with `--identity <key>` placed right after a leading `ssh` when the
/// key is app-managed. With the user's own key, or for any other subcommand, `args` is returned
/// unchanged.
pub(crate) fn colab_args_with_identity<S: AsRef<str>>(
    args: &[S],
    managed_key: Option<&str>,
) -> Vec<String> {
    let mut out: Vec<String> = args.iter().map(|a| a.as_ref().to_string()).collect();
    if let Some(key) = managed_key {
        let is_ssh = out.first().map(String::as_str) == Some("ssh");
        let already = out.iter().any(|a| a == "--identity" || a == "-i");
        if is_ssh && !already {
            out.splice(1..1, ["--identity".to_string(), key.to_string()]);
        }
    }
    out
}

impl ColabInvoker {
    /// The app-managed key path as the colab CLI must see it, when `args` is a `colab ssh` call
    /// and `~/.ssh` has no key. A failure to create the key is logged; the CLI then reports its
    /// own "no SSH public key" error.
    fn managed_identity_for<S: AsRef<str>>(&self, args: &[S]) -> Option<String> {
        if args.first().map(AsRef::as_ref) != Some("ssh") {
            return None;
        }
        match ssh_identity() {
            Ok(identity) => identity.managed_path().map(|p| self.format_local_path(p)),
            Err(e) => {
                tracing::warn!("{e}");
                None
            }
        }
    }
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_path_to_wsl(path: &std::path::Path) -> String {
    let raw = path.display().to_string();
    let normalized = raw.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() >= 3 && bytes[1] == b':' && bytes[2] == b'/' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        format!("/mnt/{drive}/{}", &normalized[3..])
    } else {
        normalized
    }
}

/// Resolves the native `colab` CLI binary using PATH first, then standard user-local bin dirs.
pub fn resolve_colab_bin() -> Option<PathBuf> {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            #[cfg(windows)]
            {
                for name in ["colab.exe", "colab.cmd", "colab.bat", "colab"] {
                    let candidate = dir.join(name);
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
            #[cfg(not(windows))]
            {
                let candidate = dir.join("colab");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    if let Some(home) = dirs::home_dir() {
        let fallback = home.join(".local").join("bin").join("colab");
        if fallback.is_file() {
            return Some(fallback);
        }
        #[cfg(windows)]
        {
            let fallback_exe = home.join(".local").join("bin").join("colab.exe");
            if fallback_exe.is_file() {
                return Some(fallback_exe);
            }
        }
    }

    None
}

/// Resolves `colab` natively, or gracefully falls back to `wsl colab` on Windows when WSL2 is available.
pub fn resolve_colab_invoker() -> Option<ColabInvoker> {
    if let Some(bin) = resolve_colab_bin() {
        return Some(ColabInvoker::Native(bin));
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(path_var) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_var) {
                if dir.join("wsl.exe").is_file() {
                    return Some(ColabInvoker::Wsl);
                }
            }
        }
        if let Ok(sys_root) = std::env::var("SystemRoot") {
            let wsl = PathBuf::from(sys_root).join("System32").join("wsl.exe");
            if wsl.is_file() {
                return Some(ColabInvoker::Wsl);
            }
        }
    }

    None
}

pub(crate) async fn is_service_cancelled(state: &Arc<AppState>, service: ServiceId) -> bool {
    let services = state.services.read().await;
    matches!(
        services.get(&service).map(|s| s.status),
        Some(ServiceStatus::Stopping | ServiceStatus::Sleeping)
    )
}

pub(super) async fn wait_for_service_cancel(
    cancel_rx: &mut watch::Receiver<u64>,
    state: &Arc<AppState>,
    service: ServiceId,
) {
    loop {
        if is_service_cancelled(state, service).await {
            return;
        }
        if cancel_rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

pub(super) async fn wait_for_optional_drive_service_cancel(
    cancel_rx: &mut Option<watch::Receiver<u64>>,
    state: &Arc<AppState>,
    service: Option<ServiceId>,
    started_active: bool,
) {
    let (Some(svc), Some(rx)) = (service, cancel_rx.as_mut()) else {
        std::future::pending::<()>().await;
        return;
    };
    if started_active {
        wait_for_service_cancel(rx, state, svc).await;
    } else {
        loop {
            if rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
            if is_service_cancelled(state, svc).await {
                return;
            }
        }
    }
}

pub(super) async fn is_drive_service_cancelled(
    state: &Arc<AppState>,
    service: Option<ServiceId>,
    cancel_rx: Option<&watch::Receiver<u64>>,
    started_active: bool,
) -> bool {
    let Some(svc) = service else {
        return false;
    };
    if matches!(cancel_rx.map(|rx| rx.has_changed()), Some(Ok(true))) {
        return is_service_cancelled(state, svc).await;
    }
    if started_active {
        return is_service_cancelled(state, svc).await;
    }
    false
}

pub(super) async fn run_colab_capture_inner_with_auth_and_pgids(
    args: &[&str],
    stdin_data: Option<&[u8]>,
    timeout_secs: u64,
    mut cancel_ctx: Option<(&Arc<AppState>, ServiceId, watch::Receiver<u64>, bool)>,
    auth: Option<&ColabAccountContext>,
    pgid_registry: Option<PgidRegistry>,
) -> Result<(bool, String, String), String> {
    if let Some((st, svc, ref rx, started_active)) = cancel_ctx {
        if is_drive_service_cancelled(st, Some(svc), Some(rx), started_active).await {
            return Err("Startup cancelled by user".to_string());
        }
    }

    let invoker = resolve_colab_invoker().ok_or_else(|| {
        "google-colab-cli (`colab`) not found in PATH (or WSL2 on Windows)".to_string()
    })?;

    let mut cmd = invoker.build_command();
    configure_detached_session(&mut cmd);
    apply_non_interactive_ssh_env(&mut cmd, args.first().copied() == Some("ssh"));
    invoker.apply_auth_to_command(&mut cmd, auth);
    let managed_key = invoker.managed_identity_for(args);
    cmd.args(colab_args_with_identity(args, managed_key.as_deref()))
        .stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn `{}`: {e}", invoker.display_path()))?;
    let pid = child.id();
    let effective_pgids = pgid_registry.or_else(|| {
        cancel_ctx
            .as_ref()
            .map(|(st, _, _, _)| Arc::clone(&st.child_pgids))
    });
    let mut guard = match effective_pgids {
        Some(reg) => ProcessGroupDropGuard::new_tracked(pid, reg),
        None => ProcessGroupDropGuard::new(pid),
    };

    // Feed stdin from a task so a child that never reads it (payload larger than the pipe
    // buffer) cannot block us outside the timeout/cancel select below. Write errors such as
    // EPIPE only mean the child exited early; its exit status reports the real outcome.
    let stdin_task = match (stdin_data, child.stdin.take()) {
        (Some(bytes), Some(mut stdin)) => {
            let bytes = bytes.to_vec();
            Some(tokio::spawn(async move {
                let _ = stdin.write_all(&bytes).await;
                let _ = stdin.shutdown().await;
            }))
        }
        _ => None,
    };

    let stdout_buf = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let stderr_buf = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let stdout_task = child
        .stdout
        .take()
        .map(|out| spawn_pipe_collector(out, Arc::clone(&stdout_buf)));
    let stderr_task = child
        .stderr
        .take()
        .map(|err| spawn_pipe_collector(err, Arc::clone(&stderr_buf)));
    let abort_io = |tasks: [&Option<tokio::task::JoinHandle<()>>; 3]| {
        for t in tasks.into_iter().flatten() {
            t.abort();
        }
    };

    let deadline = tokio::time::sleep(Duration::from_secs(timeout_secs));
    tokio::pin!(deadline);

    let status = tokio::select! {
        wait_res = child.wait() => {
            match wait_res {
                Ok(s) => s,
                Err(e) => {
                    kill_child_group(&mut child, pid).await;
                    guard.disarm();
                    abort_io([&stdin_task, &stdout_task, &stderr_task]);
                    return Err(format!("Failed waiting for `{}`: {e}", invoker.display_path()));
                }
            }
        }
        _ = &mut deadline => {
            kill_child_group(&mut child, pid).await;
            guard.disarm();
            abort_io([&stdin_task, &stdout_task, &stderr_task]);
            return Err(format!(
                "`colab {}` timed out after {timeout_secs}s",
                args.join(" ")
            ));
        }
        _ = async {
            if let Some((st, svc, ref mut rx, started_active)) = cancel_ctx {
                let mut opt_rx = Some(rx.clone());
                wait_for_optional_drive_service_cancel(&mut opt_rx, st, Some(svc), started_active).await;
            } else {
                std::future::pending::<()>().await;
            }
        } => {
            kill_child_group(&mut child, pid).await;
            guard.disarm();
            abort_io([&stdin_task, &stdout_task, &stderr_task]);
            return Err("Startup cancelled by user".to_string());
        }
    };

    // Keep the drop guard armed (and the group registered) until the pipes are drained, so a
    // descendant still holding them is killed if we are cancelled during the drain.
    drain_pipes_after_exit(pid, [stdin_task, stdout_task, stderr_task]).await;
    guard.disarm();

    let stdout = String::from_utf8_lossy(&take_buf(&stdout_buf)).to_string();
    let stderr = String::from_utf8_lossy(&take_buf(&stderr_buf)).to_string();
    Ok((status.success(), stdout, stderr))
}

/// How long to keep reading a child's pipes after the child itself exited. Readers only see
/// EOF once every holder of the pipe's write end is gone; a descendant that inherited the
/// pipe (a daemonised helper, a backgrounded `sleep`) would otherwise hang the caller forever.
pub(super) const PIPE_DRAIN_GRACE: Duration = Duration::from_secs(2);

fn spawn_pipe_collector<R>(
    mut reader: R,
    sink: Arc<std::sync::Mutex<Vec<u8>>>,
) -> tokio::task::JoinHandle<()>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut chunk = [0u8; 8192];
        loop {
            match reader.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => sink
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend_from_slice(&chunk[..n]),
            }
        }
    })
}

fn take_buf(buf: &Arc<std::sync::Mutex<Vec<u8>>>) -> Vec<u8> {
    std::mem::take(&mut *buf.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Waits (bounded) for the I/O tasks of an already-exited child. If they are still running
/// after [`PIPE_DRAIN_GRACE`], kills what is left of the child's process group (each child
/// runs in its own session) so the pipes close, then gives the readers one more short window
/// before aborting them. Returns `true` when lingering descendants had to be killed.
pub(super) async fn drain_pipes_after_exit<const N: usize>(
    pid: Option<u32>,
    tasks: [Option<tokio::task::JoinHandle<()>>; N],
) -> bool {
    let mut tasks: Vec<tokio::task::JoinHandle<()>> = tasks.into_iter().flatten().collect();
    async fn join_unfinished(tasks: &mut [tokio::task::JoinHandle<()>]) {
        for t in tasks.iter_mut() {
            // A handle already awaited to completion must not be polled again.
            if !t.is_finished() {
                let _ = t.await;
            }
        }
    }
    if tokio::time::timeout(PIPE_DRAIN_GRACE, join_unfinished(&mut tasks))
        .await
        .is_ok()
    {
        return false;
    }
    if let Some(p) = pid {
        kill_process_group_sync(p);
    }
    if tokio::time::timeout(Duration::from_secs(1), join_unfinished(&mut tasks))
        .await
        .is_err()
    {
        for t in &tasks {
            t.abort();
        }
    }
    true
}

pub(super) async fn run_colab_capture_with_auth_and_pgids(
    args: &[&str],
    timeout_secs: u64,
    auth: Option<&ColabAccountContext>,
    pgids: Option<PgidRegistry>,
) -> Result<(bool, String, String), String> {
    run_colab_capture_inner_with_auth_and_pgids(args, None, timeout_secs, None, auth, pgids).await
}

pub(super) async fn run_colab_capture_with_stdin_auth_and_pgids(
    args: &[&str],
    stdin_data: &[u8],
    timeout_secs: u64,
    auth: Option<&ColabAccountContext>,
    pgids: Option<PgidRegistry>,
) -> Result<(bool, String, String), String> {
    run_colab_capture_inner_with_auth_and_pgids(
        args,
        Some(stdin_data),
        timeout_secs,
        None,
        auth,
        pgids,
    )
    .await
}

pub(super) async fn run_colab_streaming(
    state: &Arc<AppState>,
    service: ServiceId,
    args: &[String],
    timeout_secs: u64,
) -> Result<(), String> {
    run_colab_streaming_inner(state, service, args, timeout_secs, true).await
}

pub(super) async fn run_colab_streaming_inner(
    state: &Arc<AppState>,
    service: ServiceId,
    args: &[String],
    timeout_secs: u64,
    cancellable: bool,
) -> Result<(), String> {
    let mut cancel_rx = state.subscribe_service_cancel(service);
    if cancellable && is_service_cancelled(state, service).await {
        return Err("Startup cancelled by user".to_string());
    }

    let invoker = resolve_colab_invoker().ok_or_else(|| {
        "google-colab-cli (`colab`) not found in PATH (or WSL2 on Windows)".to_string()
    })?;
    let auth = state.active_account_context().await;

    // The ssh launch fallback carries `HF_TOKEN='hf_…'` inside its remote command. That command
    // line goes to the service log (shown in the UI) and into the error strings below (shown in
    // the UI and returned to API clients), so only a masked copy is ever printed. The executed
    // arguments are unchanged.
    let hf_token = state.config.read().await.hf_token.clone();
    let shown_args =
        crate::diagnostics::redact_command_secrets(&args.join(" "), hf_token.as_deref());
    let shown_args = shown_args.as_str();

    state
        .push_log(
            Some(service),
            LogLevel::Info,
            format!("$ colab {shown_args}"),
        )
        .await;

    let mut cmd = invoker.build_command();
    configure_detached_session(&mut cmd);
    apply_non_interactive_ssh_env(
        &mut cmd,
        args.first().map(String::as_str) == Some("ssh"),
    );
    invoker.apply_auth_to_command(&mut cmd, auth.as_ref());
    if args.first().map(String::as_str) == Some("new") {
        // Keep colab-cli's same-nbh retry & reconciliation (2 retries = 3 attempts at 0s/+8s/+16s)
        // which significantly improves GPU catch rate on HTTP 503 and reconciles uncertain POSTs,
        // while staying bounded and immediately cancellable via cancel_rx.
        cmd.env("COLAB_CLI_ASSIGN_RETRIES", "2");
        cmd.env("COLAB_CLI_RETRY_BACKOFF", "8");
    }
    let managed_key = invoker.managed_identity_for(args);
    let mut child = cmd
        .args(colab_args_with_identity(args, managed_key.as_deref()))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn `{}`: {e}", invoker.display_path()))?;
    let pid = child.id();
    let mut guard = ProcessGroupDropGuard::new_tracked(pid, Arc::clone(&state.child_pgids));

    let captured_output = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));

    let stdout_task = child.stdout.take().map(|out| {
        let st = Arc::clone(state);
        let cap = Arc::clone(&captured_output);
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    {
                        let mut buf = cap.lock().await;
                        if buf.len() >= 40 {
                            buf.remove(0);
                        }
                        buf.push(trimmed.to_string());
                    }
                    st.push_log(Some(service), LogLevel::Info, trimmed).await;
                    if let Some(p) = parse_progress_line(trimmed) {
                        st.apply_parsed_progress(service, p.stage, p.percent, p.detail, trimmed)
                            .await;
                    } else {
                        st.apply_parsed_progress(service, None, None, None, trimmed)
                            .await;
                    }
                }
            }
        })
    });

    let stderr_task = child.stderr.take().map(|err| {
        let st = Arc::clone(state);
        let cap = Arc::clone(&captured_output);
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    {
                        let mut buf = cap.lock().await;
                        if buf.len() >= 40 {
                            buf.remove(0);
                        }
                        buf.push(trimmed.to_string());
                    }
                    st.push_log(Some(service), LogLevel::Warn, trimmed).await;
                    if let Some(p) = parse_progress_line(trimmed) {
                        st.apply_parsed_progress(service, p.stage, p.percent, p.detail, trimmed)
                            .await;
                    }
                }
            }
        })
    });

    let deadline = tokio::time::sleep(Duration::from_secs(timeout_secs));
    tokio::pin!(deadline);

    let status = tokio::select! {
        wait_res = child.wait() => {
            match wait_res {
                Ok(s) => s,
                Err(e) => {
                    kill_child_group(&mut child, pid).await;
                    guard.disarm();
                    if let Some(t) = stdout_task {
                        t.abort();
                    }
                    if let Some(t) = stderr_task {
                        t.abort();
                    }
                    return Err(format!("Failed waiting for `colab`: {e}"));
                }
            }
        }
        _ = &mut deadline => {
            kill_child_group(&mut child, pid).await;
            guard.disarm();
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            return Err(format!(
                "`colab {shown_args}` timed out after {timeout_secs}s"
            ));
        }
        _ = wait_for_service_cancel(&mut cancel_rx, state, service), if cancellable => {
            kill_child_group(&mut child, pid).await;
            guard.disarm();
            if let Some(t) = stdout_task {
                t.abort();
            }
            if let Some(t) = stderr_task {
                t.abort();
            }
            return Err("Startup cancelled by user".to_string());
        }
    };

    if drain_pipes_after_exit(pid, [stdout_task, stderr_task]).await {
        state
            .push_log(
                Some(service),
                LogLevel::Debug,
                format!(
                    "`colab {shown_args}` exited but a descendant kept its output open; killed the leftover process group."
                ),
            )
            .await;
    }
    guard.disarm();

    if !status.success() {
        let captured = captured_output.lock().await;
        let tail: Vec<&str> = captured
            .iter()
            .rev()
            .take(8)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if tail.is_empty() {
            return Err(format!(
                "`colab {shown_args}` exited with status {status}"
            ));
        }
        return Err(format!(
            "`colab {shown_args}` exited with status {status} ({})",
            tail.join(" | ")
        ));
    }
    Ok(())
}

pub fn parse_usage_output(output: &str) -> ParsedUsage {
    let mut balance_cu = None;
    let mut usage_rate_per_hour = None;
    let mut active_assignments = 0u32;

    for raw_line in output.lines() {
        let line = raw_line.trim();
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("current balance:") {
            let rest = line.split_once(':').map(|(_, r)| r).unwrap_or("");
            balance_cu = extract_first_f64(rest);
        } else if lower.starts_with("usage rate:") {
            let rest = line.split_once(':').map(|(_, r)| r).unwrap_or("");
            usage_rate_per_hour = extract_first_f64(rest);
        } else if lower.starts_with("active assignments:") {
            let rest = line.split_once(':').map(|(_, r)| r).unwrap_or("");
            if let Some(val) = extract_first_f64(rest) {
                active_assignments = val.max(0.0).round() as u32;
            }
        }
    }

    ParsedUsage {
        balance_cu,
        usage_rate_per_hour,
        active_assignments,
    }
}

fn extract_first_f64(s: &str) -> Option<f64> {
    let mut buf = String::new();
    let mut started = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() || (ch == '.' && started) {
            buf.push(ch);
            started = true;
        } else if started {
            break;
        }
    }
    if buf.is_empty() {
        None
    } else {
        buf.parse::<f64>().ok()
    }
}

pub fn parse_sessions_output(output: &str) -> Vec<LiveSessionInfo> {
    let mut sessions = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with("[colab]")
            || line.starts_with("Session")
            || line.starts_with("NAME")
            || line.starts_with("─")
            || line.starts_with("-")
            || line.starts_with("╭")
            || line.starts_with("╰")
        {
            continue;
        }

        // Format from google-colab-cli 0.8.0:
        // [colabdash-qwen_vl] gpu-l4-s-ass1a0-1mghciw89liz1 | Hardware: L4 | Shape: Standard | Variant: GPU
        if let Some(after_open) = line.strip_prefix('[') {
            if let Some((name_part, rest)) = after_open.split_once(']') {
                let name = name_part.trim();
                // `?` = server-side assignment without local CLI state (e.g. a browser notebook).
                if !name.is_empty()
                    && name != "colab"
                    && (name == "?"
                        || name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                {
                    let mut endpoint = None;
                    let mut hardware = None;
                    let mut shape = None;
                    let mut variant = None;

                    for (idx, seg) in rest.split('|').enumerate() {
                        let s = seg.trim();
                        if idx == 0 && !s.is_empty() && !s.contains(':') {
                            endpoint = Some(s.to_string());
                        } else if let Some((k, v)) = s.split_once(':') {
                            match k.trim().to_ascii_lowercase().as_str() {
                                "hardware" => hardware = Some(v.trim().to_string()),
                                "shape" => shape = Some(v.trim().to_string()),
                                "variant" => variant = Some(v.trim().to_string()),
                                _ => {}
                            }
                        }
                    }

                    sessions.push(LiveSessionInfo {
                        name: name.to_string(),
                        endpoint,
                        hardware,
                        shape,
                        variant,
                    });
                    continue;
                }
            }
        }

        // Fallback table format: `<name> <gpu> <status>`
        let cleaned = line.trim_matches(|c| c == '│' || c == '|' || c == ' ');
        let mut tokens = cleaned.split_whitespace();
        if let Some(first_token) = tokens.next() {
            if !first_token.is_empty()
                && first_token
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                let second = tokens.next().map(str::to_string);
                sessions.push(LiveSessionInfo {
                    name: first_token.to_string(),
                    endpoint: None,
                    hardware: second,
                    shape: None,
                    variant: None,
                });
            }
        }
    }
    sessions
}

pub async fn check_setup() -> ColabSetupStatus {
    let default_cfg = crate::config::AppConfig::default();
    check_setup_with_auth(
        None,
        None,
        0,
        false,
        DriveStatus::Disabled,
        default_cfg.drive_cache_path,
        false,
    )
    .await
}

pub async fn check_setup_for_state(state: &AppState) -> ColabSetupStatus {
    let auth = state.active_account_context().await;
    let accounts_count = state.accounts.read().await.accounts.len();
    let (use_drive_cache, drive_cache_path, onboarding_dismissed) = {
        let cfg = state.config.read().await;
        (
            cfg.use_drive_cache,
            cfg.drive_cache_path.clone(),
            cfg.onboarding_dismissed,
        )
    };
    let drive_status = state.get_drive_state().await.drive_status;
    check_setup_with_auth(
        auth.as_ref(),
        Some(Arc::clone(&state.child_pgids)),
        accounts_count,
        use_drive_cache,
        drive_status,
        drive_cache_path,
        onboarding_dismissed,
    )
    .await
}

async fn check_setup_with_auth(
    auth: Option<&ColabAccountContext>,
    pgids: Option<PgidRegistry>,
    accounts_count: usize,
    use_drive_cache: bool,
    drive_status: DriveStatus,
    drive_cache_path: String,
    onboarding_dismissed: bool,
) -> ColabSetupStatus {
    let Some(invoker) = resolve_colab_invoker() else {
        return ColabSetupStatus {
            cli_found: false,
            cli_path: None,
            cli_version: None,
            authenticated: false,
            error: Some(
                "google-colab-cli (`colab`) not found in PATH. Install with `uv tool install google-colab-cli` (on Windows, install inside WSL2)."
                    .to_string(),
            ),
            accounts_count,
            use_drive_cache,
            drive_status,
            drive_cache_path,
            onboarding_dismissed,
        };
    };

    let cli_path = Some(invoker.display_path());
    let cli_version = match run_colab_capture_with_auth_and_pgids(&["version"], 8, None, pgids.clone()).await {
        Ok((true, out, _)) => Some(
            out.trim()
                .trim_start_matches("Version:")
                .trim()
                .to_string(),
        ),
        _ => None,
    };

    match run_colab_capture_with_auth_and_pgids(&["usage"], 12, auth, pgids).await {
        Ok((true, out, _)) => {
            let parsed = parse_usage_output(&out);
            let authenticated = parsed.balance_cu.is_some()
                || out.to_ascii_lowercase().contains("compute units")
                || out.to_ascii_lowercase().contains("active assignments");
            ColabSetupStatus {
                cli_found: true,
                cli_path,
                cli_version,
                authenticated,
                error: if authenticated {
                    None
                } else {
                    Some(format!("Unexpected `colab usage` output: {}", out.trim()))
                },
                accounts_count,
                use_drive_cache,
                drive_status,
                drive_cache_path,
                onboarding_dismissed,
            }
        }
        Ok((false, out, err)) => {
            let msg = if !err.trim().is_empty() {
                err.trim().to_string()
            } else {
                out.trim().to_string()
            };
            ColabSetupStatus {
                cli_found: true,
                cli_path,
                cli_version,
                authenticated: false,
                error: Some(msg),
                accounts_count,
                use_drive_cache,
                drive_status,
                drive_cache_path,
                onboarding_dismissed,
            }
        }
        Err(e) => ColabSetupStatus {
            cli_found: true,
            cli_path,
            cli_version,
            authenticated: false,
            error: Some(e),
            accounts_count,
            use_drive_cache,
            drive_status,
            drive_cache_path,
            onboarding_dismissed,
        },
    }
}

pub(crate) fn is_usage_auth_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    [
        "not logged in",
        "login",
        "authenticate",
        "unauthenticated",
        "unauthorized",
        "credentials",
        "oauth",
        "401",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

pub async fn refresh_usage_internal(state: &Arc<AppState>) -> Result<UsageSnapshot, String> {
    if let Some(ctx) = state.active_account_context().await {
        return crate::accounts::refresh_account_usage(state, &ctx.account_id).await;
    }

    let _refresh_guard = state.usage_refresh_lock.lock().await;
    let (ok, stdout, stderr) = run_colab_capture_with_auth_and_pgids(
        &["usage"],
        15,
        None,
        Some(Arc::clone(&state.child_pgids)),
    )
    .await?;
    if !ok {
        let msg = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        if is_usage_auth_error(&msg) {
            state.set_cli_authenticated(Some(false)).await;
        }
        return Err(format!("`colab usage` failed: {msg}"));
    }
    state.set_cli_authenticated(Some(true)).await;
    let parsed = parse_usage_output(&stdout);
    let snapshot = state
        .record_usage_sample(
            parsed.balance_cu,
            parsed.usage_rate_per_hour,
            parsed.active_assignments,
            stdout.trim().to_string(),
        )
        .await;
    Ok(snapshot)
}

pub async fn get_usage(state: &Arc<AppState>) -> Result<UsageSnapshot, String> {
    refresh_usage_internal(state).await
}

pub async fn refresh_usage_best_effort(state: &Arc<AppState>, context: &str) {
    if let Err(e) = refresh_usage_internal(state).await {
        state
            .push_log(
                None,
                LogLevel::Debug,
                format!("Lifecycle CU refresh ({context}) skipped: {e}"),
            )
            .await;
    }
}

pub async fn list_sessions() -> Result<Vec<LiveSessionInfo>, String> {
    list_sessions_with_auth(None).await
}

/// Per-account result of listing live sessions. `account_id` is `None` for the legacy
/// single-account (no configured account store) CLI mode.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountSessions {
    pub account_id: Option<String>,
    pub result: Result<Vec<LiveSessionInfo>, String>,
}

pub(crate) async fn list_sessions_for_state_cli(state: &AppState) -> Result<Vec<LiveSessionInfo>, String> {
    let auth = state.active_account_context().await;
    list_sessions_with_auth_and_pgids(auth.as_ref(), Some(Arc::clone(&state.child_pgids))).await
}

/// Lists live sessions for every configured account using each account's own auth context,
/// bounded to a few concurrent `colab sessions` calls. A failure for one account is returned
/// alongside the other accounts' results. With no configured accounts it falls back to the
/// legacy default CLI context (`account_id: None`).
pub async fn list_sessions_by_account(state: &AppState) -> Vec<AccountSessions> {
    struct Target {
        order: usize,
        account_id: Option<String>,
        context: Option<ColabAccountContext>,
        error: Option<String>,
    }

    let targets: Vec<Target> = {
        let guard = state.accounts.read().await;
        if guard.accounts.is_empty() {
            vec![Target {
                order: 0,
                account_id: None,
                context: None,
                error: None,
            }]
        } else {
            guard
                .accounts
                .iter()
                .enumerate()
                .map(|(order, acct)| {
                    let context = guard.account_context(&acct.id);
                    let error = if context.is_none() {
                        Some(format!(
                            "Account context unavailable for `{}`",
                            acct.id
                        ))
                    } else {
                        None
                    };
                    Target {
                        order,
                        account_id: Some(acct.id.clone()),
                        context,
                        error,
                    }
                })
                .collect()
        }
    };

    let pgids = Some(Arc::clone(&state.child_pgids));
    let mut results: Vec<(usize, AccountSessions)> = stream::iter(targets)
        .map(|target| {
            let pgids = pgids.clone();
            async move {
                let result = if let Some(err) = target.error {
                    Err(err)
                } else {
                    list_sessions_with_auth_and_pgids(target.context.as_ref(), pgids).await
                };
                (
                    target.order,
                    AccountSessions {
                        account_id: target.account_id,
                        result,
                    },
                )
            }
        })
        .buffer_unordered(4)
        .collect()
        .await;
    results.sort_by_key(|(order, _)| *order);
    results.into_iter().map(|(_, entry)| entry).collect()
}

async fn list_sessions_with_auth(
    auth: Option<&ColabAccountContext>,
) -> Result<Vec<LiveSessionInfo>, String> {
    list_sessions_with_auth_and_pgids(auth, None).await
}

/// Lists live sessions for an explicit account context (or the default CLI context for `None`).
/// Used by the terminal `status` command, which has no `AppState`.
pub async fn list_sessions_for_context(
    auth: Option<&ColabAccountContext>,
) -> Result<Vec<LiveSessionInfo>, String> {
    list_sessions_with_auth_and_pgids(auth, None).await
}

pub(super) async fn list_sessions_with_auth_and_pgids(
    auth: Option<&ColabAccountContext>,
    pgids: Option<PgidRegistry>,
) -> Result<Vec<LiveSessionInfo>, String> {
    let (ok, stdout, stderr) =
        run_colab_capture_with_auth_and_pgids(&["sessions"], 15, auth, pgids).await?;
    if !ok {
        let msg = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        return Err(format!("`colab sessions` failed: {msg}"));
    }
    Ok(parse_sessions_output(&stdout))
}

/// Stops a named `colab` session that this app does not manage as a service.
pub(crate) async fn stop_named_session_cli(state: &Arc<AppState>, session_name: &str) -> Result<(), String> {
    if session_name.is_empty()
        || !session_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("Invalid session name `{session_name}`"));
    }
    let auth = state.active_account_context().await;
    let (ok, stdout, stderr) = run_colab_capture_with_auth_and_pgids(
        &["stop", "-s", session_name],
        30,
        auth.as_ref(),
        Some(Arc::clone(&state.child_pgids)),
    )
    .await?;
    if !ok || stdout.contains("not found") {
        let msg = if !stderr.trim().is_empty() { stderr.trim() } else { stdout.trim() };
        return Err(format!("`colab stop -s {session_name}` failed: {msg}"));
    }
    refresh_usage_best_effort(state, "stop_named_session").await;
    Ok(())
}

