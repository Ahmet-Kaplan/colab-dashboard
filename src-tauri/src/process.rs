//! OS process-group lifecycle for the child processes the app spawns (colab CLI, ssh tunnels,
//! helpers): putting children in their own process group/session, tracking their pgids so
//! shutdown and signal handlers can reap them, and killing a whole group when a child is dropped,
//! times out or exits.

use std::collections::HashSet;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use tokio::process::{Child, Command};

/// Set of child process-group ids still owned by the app, reaped on shutdown.
pub type PgidRegistry = Arc<std::sync::Mutex<HashSet<u32>>>;

/// Colon-separated search-path variables the AppImage runtime prepends AppDir entries to.
const APPIMAGE_PATH_LIST_VARS: &[&str] = &[
    "PYTHONPATH",
    "PERLLIB",
    "PERL5LIB",
    "LD_LIBRARY_PATH",
    "GI_TYPELIB_PATH",
    "XDG_DATA_DIRS",
];

/// Single-path variables the AppImage runtime points into the AppDir.
const APPIMAGE_SINGLE_PATH_VARS: &[&str] = &[
    "PYTHONHOME",
    "GIO_MODULE_DIR",
    "GSETTINGS_SCHEMA_DIR",
    "GTK_PATH",
    "GTK_EXE_PREFIX",
    "GTK_DATA_PREFIX",
    "GTK_IM_MODULE_FILE",
    "GDK_PIXBUF_MODULE_FILE",
];

fn path_is_within(path: &str, root: &str) -> bool {
    let root = root.trim_end_matches('/');
    path == root || path.starts_with(&format!("{root}/"))
}

/// Environment edits that keep an AppImage's bundled runtime out of child processes: `None`
/// removes the variable, `Some(v)` replaces it. The AppImage launcher exports `PYTHONHOME`,
/// `PYTHONPATH` and `LD_LIBRARY_PATH` (plus GTK paths) pointing into the read-only AppDir for the
/// app's own GTK/WebKit stack; inherited by the `colab` CLI (a Python program) or `ssh`
/// they make the system Python abort with "Could not find platform independent libraries" or load
/// the AppDir's libraries instead of the system ones. Outside an AppImage (`APPDIR` unset) this
/// returns nothing, and entries that do not live under `APPDIR` are always kept.
pub(crate) fn appimage_env_changes(
    get: impl Fn(&str) -> Option<String>,
) -> Vec<(&'static str, Option<String>)> {
    let Some(appdir) = get("APPDIR").filter(|v| !v.trim().is_empty()) else {
        return Vec::new();
    };
    let mut changes = Vec::new();
    for name in APPIMAGE_SINGLE_PATH_VARS {
        if get(name).is_some_and(|v| path_is_within(&v, &appdir)) {
            changes.push((*name, None));
        }
    }
    for name in APPIMAGE_PATH_LIST_VARS {
        let Some(value) = get(name) else { continue };
        let kept: Vec<&str> = value
            .split(':')
            .filter(|entry| !entry.is_empty() && !path_is_within(entry, &appdir))
            .collect();
        if kept.len() != value.split(':').filter(|e| !e.is_empty()).count() {
            changes.push((*name, if kept.is_empty() { None } else { Some(kept.join(":")) }));
        }
    }
    changes
}

fn apply_env_changes(cmd: &mut Command, changes: Vec<(&'static str, Option<String>)>) {
    for (name, value) in changes {
        match value {
            Some(v) => cmd.env(name, v),
            None => cmd.env_remove(name),
        };
    }
}

/// Strips the AppImage runtime's library/interpreter paths from a child's environment.
pub fn scrub_appimage_env(cmd: &mut Command) {
    apply_env_changes(cmd, appimage_env_changes(|k| std::env::var(k).ok()));
}

/// `std::process::Command` flavour of [`scrub_appimage_env`].
pub fn scrub_appimage_env_std(cmd: &mut std::process::Command) {
    for (name, value) in appimage_env_changes(|k| std::env::var(k).ok()) {
        match value {
            Some(v) => cmd.env(name, v),
            None => cmd.env_remove(name),
        };
    }
}

pub fn configure_process_group(cmd: &mut Command) {
    scrub_appimage_env(cmd);
    #[cfg(unix)]
    {
        cmd.process_group(0).kill_on_drop(true);
        terminate_with_parent(cmd);
    }
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP)
            .kill_on_drop(true);
    }
}

pub fn configure_detached_session(cmd: &mut Command) {
    scrub_appimage_env(cmd);
    #[cfg(unix)]
    {
        cmd.kill_on_drop(true);
        // setsid() creates a new session (pgid == pid) AND detaches /dev/tty so
        // open("/dev/tty") returns ENXIO and colab_cli falls back to piped stdin.
        // Do NOT call cmd.process_group(0) here because setpgid(0, 0) makes the
        // child a process-group leader and causes setsid() to fail with EPERM.
        unsafe {
            cmd.pre_exec(|| {
                extern "C" {
                    fn setsid() -> std::os::raw::c_int;
                }
                if setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        terminate_with_parent(cmd);
    }
    #[cfg(windows)]
    {
        configure_process_group(cmd);
    }
}

/// Asks the kernel to SIGTERM the child when the app dies, so children outlive neither a normal
/// exit nor one that skips every cleanup hook: GTK calls `_exit(1)` when the X11/Wayland
/// connection drops (logout, compositor or Xwayland crash), and a crash, SIGKILL or OOM kill run
/// no Rust code at all. Without this an orphaned `ssh -N -L` tunnel keeps the local port and the
/// Colab tunnel open after the dashboard is gone.
///
/// Linux delivers the signal when the *thread* that spawned the child exits, so this is only for
/// children spawned from long-lived threads (async runtime workers, the main thread), which is
/// where every spawn in the app happens. It covers direct children only; grandchildren in the
/// same process group still rely on the regular group teardown.
#[cfg(unix)]
fn terminate_with_parent(cmd: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        extern "C" {
            fn getpid() -> std::os::raw::c_int;
        }
        // Captured before the fork: if the app already died between fork and prctl, the child
        // was reparented and must not go on to exec.
        let parent = unsafe { getpid() };
        unsafe {
            cmd.pre_exec(move || {
                extern "C" {
                    fn prctl(option: std::os::raw::c_int, ...) -> std::os::raw::c_int;
                    fn getppid() -> std::os::raw::c_int;
                }
                const PR_SET_PDEATHSIG: std::os::raw::c_int = 1;
                const SIGTERM: std::os::raw::c_ulong = 15;
                if prctl(PR_SET_PDEATHSIG, SIGTERM) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if getppid() != parent {
                    return Err(std::io::Error::other("parent exited before exec"));
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cmd;
    }
}

const MAX_SIGNAL_PGIDS: usize = 128;
static SIGNAL_SAFE_PGIDS: [AtomicI32; MAX_SIGNAL_PGIDS] =
    [const { AtomicI32::new(0) }; MAX_SIGNAL_PGIDS];

pub fn register_signal_pgid(pid: u32) {
    let Ok(pgid) = i32::try_from(pid) else {
        return;
    };
    if pgid <= 1 {
        return;
    }
    for slot in &SIGNAL_SAFE_PGIDS {
        if slot.load(Ordering::Acquire) == pgid {
            return;
        }
    }
    for slot in &SIGNAL_SAFE_PGIDS {
        if slot
            .compare_exchange(0, pgid, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return;
        }
    }
}

pub fn unregister_signal_pgid(pid: u32) {
    let Ok(pgid) = i32::try_from(pid) else {
        return;
    };
    if pgid <= 1 {
        return;
    }
    for slot in &SIGNAL_SAFE_PGIDS {
        let _ = slot.compare_exchange(pgid, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

pub extern "C" fn signal_safe_term_child_groups(_sig: std::os::raw::c_int) {
    #[cfg(unix)]
    {
        extern "C" {
            fn kill(pid: std::os::raw::c_int, sig: std::os::raw::c_int) -> std::os::raw::c_int;
        }
        const SIGTERM: std::os::raw::c_int = 15;
        for slot in &SIGNAL_SAFE_PGIDS {
            let pgid = slot.load(Ordering::Acquire);
            if pgid > 1 {
                unsafe {
                    kill(-pgid, SIGTERM);
                }
            }
        }
    }
}

pub fn register_pgid_in_registry(registry: &PgidRegistry, pid: u32) {
    register_signal_pgid(pid);
    match registry.lock() {
        Ok(mut guard) => {
            guard.insert(pid);
        }
        Err(poisoned) => {
            poisoned.into_inner().insert(pid);
        }
    }
}

pub fn unregister_pgid_in_registry(registry: &PgidRegistry, pid: u32) {
    unregister_signal_pgid(pid);
    match registry.lock() {
        Ok(mut guard) => {
            guard.remove(&pid);
        }
        Err(poisoned) => {
            poisoned.into_inner().remove(&pid);
        }
    }
}

#[cfg(unix)]
pub(crate) fn kill_unix_pgid(pid: u32, sig: std::os::raw::c_int) -> Result<(), std::io::Error> {
    let Ok(pgid) = i32::try_from(pid) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "pid out of i32 range",
        ));
    };
    if pgid <= 1 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to signal pgid <= 1",
        ));
    }
    extern "C" {
        fn kill(pid: std::os::raw::c_int, sig: std::os::raw::c_int) -> std::os::raw::c_int;
    }
    let rc = unsafe { kill(-pgid, sig) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(unix)]
pub(crate) fn is_process_group_alive_unix(pid: u32) -> bool {
    match kill_unix_pgid(pid, 0) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
    }
}

pub fn kill_process_group_sync(pid: u32) {
    #[cfg(unix)]
    {
        const SIGKILL: std::os::raw::c_int = 9;
        let _ = kill_unix_pgid(pid, SIGKILL);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

pub async fn kill_child_group(child: &mut Child, pid: Option<u32>) {
    if let Some(p) = pid.or_else(|| child.id()) {
        #[cfg(unix)]
        {
            const SIGTERM: std::os::raw::c_int = 15;
            const SIGKILL: std::os::raw::c_int = 9;
            let _ = kill_unix_pgid(p, SIGTERM);
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            let _ = kill_unix_pgid(p, SIGKILL);
        }
        #[cfg(windows)]
        {
            kill_process_group_sync(p);
        }
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

pub struct ManagedChild {
    pub child: Child,
    pid: Option<u32>,
    pgid_registry: Option<PgidRegistry>,
}

impl ManagedChild {
    pub fn new(child: Child) -> Self {
        let pid = child.id();
        Self {
            child,
            pid,
            pgid_registry: None,
        }
    }

    pub fn new_tracked(child: Child, registry: PgidRegistry) -> Self {
        let pid = child.id();
        if let Some(p) = pid {
            register_pgid_in_registry(&registry, p);
        }
        Self {
            child,
            pid,
            pgid_registry: Some(registry),
        }
    }

    pub fn id(&self) -> Option<u32> {
        self.pid.or_else(|| self.child.id())
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        let res = self.child.try_wait()?;
        if res.is_some() {
            if let Some(p) = self.pid.take() {
                kill_process_group_sync(p);
                if let Some(reg) = &self.pgid_registry {
                    unregister_pgid_in_registry(reg, p);
                }
            }
        }
        Ok(res)
    }

    /// Forgets the process group without signalling it or touching the registry, for callers
    /// that have already killed and unregistered the group themselves (shutdown cleanup).
    pub(crate) fn disarm(&mut self) {
        self.pid = None;
    }

    pub async fn kill_group(&mut self) {
        let pid = self.pid.take().or_else(|| self.child.id());
        kill_child_group(&mut self.child, pid).await;
        if let (Some(p), Some(reg)) = (pid, &self.pgid_registry) {
            unregister_pgid_in_registry(reg, p);
        }
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.take() {
            kill_process_group_sync(pid);
            if let Some(reg) = &self.pgid_registry {
                unregister_pgid_in_registry(reg, pid);
            }
        }
    }
}


/// Kills a spawned child's process group when dropped unless [`disarm`](Self::disarm)ed, for
/// children that are awaited directly instead of being held in a [`ManagedChild`].
pub(crate) struct ProcessGroupDropGuard {
    pid: Option<u32>,
    registry: Option<PgidRegistry>,
}

impl ProcessGroupDropGuard {
    pub(crate) fn new(pid: Option<u32>) -> Self {
        Self {
            pid,
            registry: None,
        }
    }

    pub(crate) fn new_tracked(
        pid: Option<u32>,
        registry: PgidRegistry,
    ) -> Self {
        if let Some(p) = pid {
            register_pgid_in_registry(&registry, p);
        }
        Self {
            pid,
            registry: Some(registry),
        }
    }

    pub(crate) fn disarm(&mut self) {
        if let (Some(p), Some(reg)) = (self.pid.take(), self.registry.take()) {
            unregister_pgid_in_registry(&reg, p);
        } else {
            self.pid = None;
            self.registry = None;
        }
    }
}

impl Drop for ProcessGroupDropGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.take() {
            kill_process_group_sync(pid);
            if let Some(reg) = self.registry.take() {
                unregister_pgid_in_registry(&reg, pid);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn managed_child_drop_kills_process_group() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & wait"]);
        configure_process_group(&mut cmd);
        let child = cmd.spawn().unwrap();
        let pid = child.id().expect("child should have pid");
        let managed = ManagedChild::new(child);
        drop(managed);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(
            !alive,
            "dropped ManagedChild process group should not remain alive"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn disarmed_managed_child_drop_leaves_process_group_alone() {
        let (child, pid) = spawn_group_with_grandchild().await;
        let registry: PgidRegistry = Arc::new(std::sync::Mutex::new(HashSet::new()));
        let mut managed = ManagedChild::new_tracked(child, Arc::clone(&registry));
        assert!(registry.lock().unwrap().contains(&pid));
        managed.disarm();
        assert_eq!(managed.id(), Some(pid), "id falls back to the live child pid");
        drop(managed);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let alive = is_process_group_alive_unix(pid);
        kill_process_group_sync(pid);
        assert!(alive, "drop after disarm must not kill the process group");
        assert!(
            registry.lock().unwrap().contains(&pid),
            "disarm leaves registry bookkeeping to the caller"
        );
        unregister_pgid_in_registry(&registry, pid);
    }

    /// Spawns `sleep 30` with `configure` from a short-lived thread that then exits without
    /// killing or reaping it (as if the app died via `_exit`, a crash or SIGKILL), and reports
    /// whether the kernel terminated the orphan.
    #[cfg(target_os = "linux")]
    fn orphan_dies_when_spawning_thread_exits(configure: fn(&mut Command)) -> bool {
        extern "C" {
            fn waitpid(
                pid: std::os::raw::c_int,
                status: *mut std::os::raw::c_int,
                options: std::os::raw::c_int,
            ) -> std::os::raw::c_int;
        }
        const WNOHANG: std::os::raw::c_int = 1;

        let pid = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let mut cmd = Command::new("sleep");
                cmd.arg("30");
                configure(&mut cmd);
                let child = cmd.spawn().unwrap();
                let pid = child.id().unwrap();
                // Skip kill_on_drop: only the kernel may end this child.
                std::mem::forget(child);
                pid
            })
        })
        .join()
        .unwrap();

        let pid = pid as std::os::raw::c_int;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut status = 0;
        while std::time::Instant::now() < deadline {
            if unsafe { waitpid(pid, &mut status, WNOHANG) } == pid {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        kill_process_group_sync(pid as u32);
        unsafe { waitpid(pid, &mut status, 0) };
        false
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn detached_session_child_dies_with_its_parent() {
        assert!(
            orphan_dies_when_spawning_thread_exits(configure_detached_session),
            "a detached-session child (ssh tunnel, colab CLI) must not outlive the app"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn process_group_child_dies_with_its_parent() {
        assert!(
            orphan_dies_when_spawning_thread_exits(configure_process_group),
            "a process-group child must not outlive the app"
        );
    }

    /// Spawns `sh` in its own process group with a background `sleep` that outlives it, and
    /// returns once the sleep is forked.
    #[cfg(unix)]
    async fn spawn_group_with_grandchild() -> (Child, u32) {
        use tokio::io::AsyncBufReadExt;
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & echo ready; wait"])
            .stdout(std::process::Stdio::piped());
        configure_process_group(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        let pid = child.id().expect("child should have pid");
        let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).await.unwrap();
        assert_eq!(line.trim(), "ready");
        (child, pid)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn process_group_drop_guard_kills_and_unregisters_on_drop() {
        let (child, pid) = spawn_group_with_grandchild().await;
        let registry: PgidRegistry = Arc::new(std::sync::Mutex::new(HashSet::new()));
        let guard = ProcessGroupDropGuard::new_tracked(Some(pid), Arc::clone(&registry));
        assert!(registry.lock().unwrap().contains(&pid));
        drop(guard);
        // kill_on_drop only reaches `sh`; the background sleep survives unless the guard
        // killed the whole group.
        drop(child);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!is_process_group_alive_unix(pid), "dropped guard must kill the group");
        assert!(!registry.lock().unwrap().contains(&pid));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn process_group_drop_guard_disarm_unregisters_without_killing() {
        let (_child, pid) = spawn_group_with_grandchild().await;
        let registry: PgidRegistry = Arc::new(std::sync::Mutex::new(HashSet::new()));
        let mut guard = ProcessGroupDropGuard::new_tracked(Some(pid), Arc::clone(&registry));
        guard.disarm();
        assert!(!registry.lock().unwrap().contains(&pid));
        drop(guard);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let alive = is_process_group_alive_unix(pid);
        kill_process_group_sync(pid);
        assert!(alive, "disarmed guard must not kill the group");
    }

    #[test]
    fn register_signal_pgid_ignores_zero_and_one() {
        register_signal_pgid(0);
        register_signal_pgid(1);
        for slot in &SIGNAL_SAFE_PGIDS {
            let v = slot.load(Ordering::Acquire);
            assert_ne!(v, 1, "pgid 1 must never be registered in SIGNAL_SAFE_PGIDS");
        }
        unregister_signal_pgid(0);
        unregister_signal_pgid(1);
        #[cfg(unix)]
        {
            assert!(!is_process_group_alive_unix(0));
            assert!(!is_process_group_alive_unix(1));
        }
    }

    fn env_of(pairs: &[(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        let map: std::collections::HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn appimage_env_changes_is_empty_outside_an_appimage() {
        let changes = appimage_env_changes(env_of(&[
            ("PYTHONHOME", "/opt/python"),
            ("LD_LIBRARY_PATH", "/opt/lib"),
        ]));
        assert!(changes.is_empty());
    }

    #[test]
    fn appimage_env_changes_drops_appdir_paths_and_keeps_user_ones() {
        let changes = appimage_env_changes(env_of(&[
            ("APPDIR", "/tmp/.mount_colabX"),
            ("PYTHONHOME", "/tmp/.mount_colabX/usr/"),
            ("PYTHONPATH", "/tmp/.mount_colabX/usr/share/pyshared/:/opt/user-libs/pylib"),
            (
                "LD_LIBRARY_PATH",
                "/tmp/.mount_colabX/usr/lib/:/tmp/.mount_colabX/lib64/:",
            ),
            ("GTK_PATH", "/tmp/.mount_colabX//usr/lib/gtk-3.0"),
            ("GIO_MODULE_DIR", "/usr/lib/gio/modules"),
            (
                "XDG_DATA_DIRS",
                "/tmp/.mount_colabX/usr/share:/usr/share:/usr/local/share",
            ),
        ]));
        let get = |name: &str| changes.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone());
        assert_eq!(get("PYTHONHOME"), Some(None));
        assert_eq!(get("PYTHONPATH"), Some(Some("/opt/user-libs/pylib".to_string())));
        assert_eq!(get("LD_LIBRARY_PATH"), Some(None));
        assert_eq!(get("GTK_PATH"), Some(None));
        assert_eq!(get("GIO_MODULE_DIR"), None, "a system path must stay untouched");
        assert_eq!(
            get("XDG_DATA_DIRS"),
            Some(Some("/usr/share:/usr/local/share".to_string()))
        );
    }

    #[test]
    fn appimage_env_changes_does_not_match_sibling_directories() {
        let changes = appimage_env_changes(env_of(&[
            ("APPDIR", "/tmp/.mount_colab"),
            ("LD_LIBRARY_PATH", "/tmp/.mount_colab2/lib"),
        ]));
        assert!(changes.is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn scrubbed_child_does_not_inherit_appimage_python_home() {
        let mut cmd = Command::new("sh");
        cmd.env("PYTHONHOME", "/tmp/.mount_colabX/usr/")
            .env("LD_LIBRARY_PATH", "/tmp/.mount_colabX/usr/lib/:/opt/keep")
            .args(["-c", "printf '%s|%s' \"${PYTHONHOME-unset}\" \"$LD_LIBRARY_PATH\""]);
        apply_env_changes(
            &mut cmd,
            appimage_env_changes(env_of(&[
                ("APPDIR", "/tmp/.mount_colabX"),
                ("PYTHONHOME", "/tmp/.mount_colabX/usr/"),
                ("LD_LIBRARY_PATH", "/tmp/.mount_colabX/usr/lib/:/opt/keep"),
            ])),
        );
        let out = cmd.output().await.expect("sh runs");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "unset|/opt/keep");
    }
}
