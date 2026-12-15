//! `colab-dashboard blender <cmd>` / `colab-blender` command-line client for the
//! `/blender/v1/*` gateway.
//!
//! It never starts Tauri, never takes the single-instance lock and never writes the app
//! config (it only reads `config.json` for `api_port`); it builds its own Tokio runtime.
//!
//! Order of checks (binding): argument parsing (2) -> URL resolution -> key resolution (3)
//! -> connection (5) -> HTTP answer. Exit codes:
//! 0 ok, 1 job failed, 2 usage, 3 auth/config, 4 server-side timeout, 5 gateway unreachable,
//! 6 service not ready, 7 Drive missing / Drive IO, 8 VM or job lost, 75 still running,
//! 130 cancelled with Ctrl+C.

use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;

pub const EXIT_OK: i32 = 0;
pub const EXIT_JOB_FAILED: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_AUTH: i32 = 3;
pub const EXIT_TIMED_OUT: i32 = 4;
pub const EXIT_UNREACHABLE: i32 = 5;
pub const EXIT_NOT_READY: i32 = 6;
pub const EXIT_DRIVE: i32 = 7;
pub const EXIT_LOST: i32 = 8;
pub const EXIT_STILL_RUNNING: i32 = 75;
pub const EXIT_CANCELLED: i32 = 130;

/// Gateway API major version this CLI understands (`/status.api_version`).
const SUPPORTED_API_VERSION: u64 = 1;
const DEFAULT_PORT: u16 = 8765;
const KEY_ENV: &str = "COLAB_BLENDER_API_KEY";
const URL_ENV: &str = "COLAB_DASHBOARD_URL";
const MAX_PUSH_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CODE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ARGS_BYTES: usize = 1024 * 1024;
const MAX_FRAMES: usize = 10_000;
const WARN_FRAMES: usize = 5_000;

// ---------------------------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------------------------

/// `Some(rest)` when this process must run the Blender CLI: `argv[0]` (or `ARGV0`, set by
/// AppImage) is `colab-blender[.exe]`, or the first argument is `blender`. `rest` are the
/// arguments after the command name.
pub fn dispatch_args(
    argv0: Option<&str>,
    argv0_env: Option<&str>,
    args: &[String],
) -> Option<Vec<String>> {
    fn is_shim(p: &str) -> bool {
        let base = p.rsplit(['/', '\\']).next().unwrap_or(p);
        base.eq_ignore_ascii_case("colab-blender") || base.eq_ignore_ascii_case("colab-blender.exe")
    }
    if argv0.is_some_and(is_shim) || argv0_env.is_some_and(is_shim) {
        return Some(args.to_vec());
    }
    if args.first().map(String::as_str) == Some("blender") {
        return Some(args[1..].to_vec());
    }
    None
}

/// On Windows release builds the process has no console (`windows_subsystem = "windows"`).
/// Attach to the parent's only when standard output is not already a valid handle.
#[cfg(windows)]
pub fn attach_parent_console() {
    extern "system" {
        fn AttachConsole(pid: u32) -> i32;
        fn GetStdHandle(n: u32) -> isize;
    }
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // SAFETY: plain Win32 calls with value arguments.
    unsafe {
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        if h == 0 || h == -1 {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(windows))]
pub fn attach_parent_console() {}

/// Runs the CLI with the arguments after the command name and returns the process exit code.
pub fn run(args: Vec<String>) -> i32 {
    run_with_env(args, Env::production())
}

type ConfirmFn = Arc<dyn Fn(&str) -> bool + Send + Sync>;
type StdinFn = Arc<dyn Fn() -> std::io::Result<String> + Send + Sync>;
type GetenvFn = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Everything the CLI reads from its surroundings, injectable for tests.
#[derive(Clone)]
pub(crate) struct Env {
    pub getenv: GetenvFn,
    /// The app config directory (`config.json`, `blender_api_key`).
    pub config_dir: PathBuf,
    pub stdin_is_tty: bool,
    /// Asks a yes/no question on the terminal (only used when `stdin_is_tty`).
    pub confirm: ConfirmFn,
    pub read_stdin: StdinFn,
    /// Notified on Ctrl+C.
    pub cancel: Arc<Notify>,
    /// Install the real Ctrl+C handler (off in tests).
    pub install_ctrl_c: bool,
    pub timing: Timing,
}

#[derive(Clone)]
pub(crate) struct Timing {
    pub post_wait_secs: u64,
    pub poll_wait_secs: u64,
    pub stop_timeout: Duration,
    pub start_poll: Duration,
    pub min_poll_gap: Duration,
    pub connect_timeout: Duration,
    pub cancel_timeout: Duration,
    pub request_slack: u64,
    pub default_job_wait: u64,
    pub default_start_wait: u64,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            post_wait_secs: 55,
            poll_wait_secs: 25,
            stop_timeout: Duration::from_secs(260),
            start_poll: Duration::from_secs(2),
            min_poll_gap: Duration::from_millis(250),
            connect_timeout: Duration::from_secs(5),
            cancel_timeout: Duration::from_secs(5),
            request_slack: 30,
            default_job_wait: 100,
            default_start_wait: 1200,
        }
    }
}

impl Env {
    fn production() -> Env {
        Env {
            getenv: Arc::new(|k| std::env::var(k).ok()),
            config_dir: crate::config::AppConfig::app_config_dir(),
            stdin_is_tty: std::io::stdin().is_terminal(),
            confirm: Arc::new(|q| {
                eprint!("{q} [y/N] ");
                let _ = std::io::stderr().flush();
                let mut line = String::new();
                if std::io::stdin().read_line(&mut line).is_err() {
                    return false;
                }
                matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
            }),
            read_stdin: Arc::new(|| {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s)?;
                Ok(s)
            }),
            cancel: Arc::new(Notify::new()),
            install_ctrl_c: true,
            timing: Timing::default(),
        }
    }
}

pub(crate) fn run_with_env(args: Vec<String>, env: Env) -> i32 {
    // 1. Argument parsing (usage errors are always exit 2).
    let parsed = match parse_args(&args) {
        Ok(Parsed::Help(cmd)) => {
            match cmd.as_deref().and_then(command_help) {
                Some(text) => println!("{text}"),
                None => println!("{}", usage()),
            }
            return EXIT_OK;
        }
        Ok(Parsed::Version) => {
            println!("colab-blender {}", env!("CARGO_PKG_VERSION"));
            return EXIT_OK;
        }
        Ok(Parsed::Run(p)) => p,
        Err(f) => return report(&f),
    };
    // 2./3. URL and key resolution (no network yet).
    let conn = match resolve_connection(&parsed, &env) {
        Ok(c) => c,
        Err(f) => return report(&f),
    };
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("colab-blender: cannot start the async runtime: {e}");
            return EXIT_JOB_FAILED;
        }
    };
    let code = rt.block_on(main_async(parsed, conn, env));
    // A blocking confirm/stdin read must not keep the process alive after Ctrl+C.
    rt.shutdown_background();
    code
}

fn report(f: &Fail) -> i32 {
    if !f.msg.is_empty() {
        eprintln!("colab-blender: {}", f.msg);
    }
    f.code
}

async fn main_async(parsed: Run, conn: Connection, env: Env) -> i32 {
    let http = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(env.timing.connect_timeout)
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("colab-blender: cannot build the HTTP client: {e}");
            return EXIT_JOB_FAILED;
        }
    };
    let ctx = Arc::new(Ctx {
        http,
        base: conn.base,
        key: conn.key,
        verbose: parsed.verbose,
        json: parsed.json,
        env: env.clone(),
        active_job: Mutex::new(None),
        pending_submit: Mutex::new(None),
    });
    if env.install_ctrl_c {
        let cancel = env.cancel.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                cancel.notify_one();
                // A second Ctrl+C while we are cancelling quits immediately.
                if tokio::signal::ctrl_c().await.is_ok() {
                    std::process::exit(EXIT_CANCELLED);
                }
            }
        });
    }
    let work = execute(ctx.clone(), parsed);
    tokio::select! {
        r = work => match r {
            Ok(code) => code,
            Err(f) => report(&f),
        },
        _ = env.cancel.notified() => {
            let mut id = ctx.active_job.lock().ok().and_then(|g| g.clone());
            if id.is_none() {
                id = ctx.resolve_pending_submit().await;
            }
            if let Some(id) = id {
                let _ = ctx.cancel_job(&id).await;
            }
            eprintln!("colab-blender: cancel requested");
            EXIT_CANCELLED
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
pub(crate) struct Fail {
    pub code: i32,
    pub msg: String,
}

type Res<T> = Result<T, Fail>;

fn fail<T>(code: i32, msg: impl Into<String>) -> Res<T> {
    Err(Fail {
        code,
        msg: msg.into(),
    })
}

fn usage_err<T>(msg: impl Into<String>) -> Res<T> {
    fail(EXIT_USAGE, msg)
}

fn exit_for_http(status: u16, code: &str) -> i32 {
    match code {
        "unauthorized" | "host_forbidden" | "origin_forbidden" | "gateway_disabled" => EXIT_AUTH,
        "service_not_running"
        | "service_starting"
        | "token_missing"
        | "not_ready"
        | "daemon_restarting"
        | "queue_full"
        | "service_stopping"
        | "start_failed"
        | "upstream_unreachable"
        | "upstream_timeout" => EXIT_NOT_READY,
        "job_not_found" => EXIT_LOST,
        "drive_not_mounted" | "drive_io_error" | "drive_sync_timeout" => EXIT_DRIVE,
        "invalid_request" | "path_invalid" | "frames_invalid" | "payload_too_large"
        | "engine_unavailable" | "format_unsupported" | "path_forbidden" | "file_not_found"
        | "rescue_not_found" => EXIT_USAGE,
        _ => match status {
            400 | 404 | 411 | 413 | 422 => EXIT_USAGE,
            401 | 403 => EXIT_AUTH,
            412 => EXIT_DRIVE,
            429 | 503 => EXIT_NOT_READY,
            _ => EXIT_JOB_FAILED,
        },
    }
}

/// A 502/504 the gateway sent because it could not reach the worker (not a worker answer
/// such as `504 drive_sync_timeout` that it merely relayed).
fn is_worker_unreachable(status: u16, body: &[u8]) -> bool {
    if status != 502 && status != 504 {
        return false;
    }
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    match v
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
    {
        None => true,
        Some(code) => matches!(code, "upstream_unreachable" | "upstream_timeout"),
    }
}

/// The gateway's own 503 for a service that is no longer running (not a worker 503 such as
/// `queue_full` or `daemon_restarting` that it relayed: then the worker is still there).
fn is_service_down(status: u16, body: &[u8]) -> bool {
    if status != 503 {
        return false;
    }
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    matches!(
        v.get("error")
            .and_then(|e| e.get("code"))
            .and_then(Value::as_str),
        Some("service_not_running" | "service_stopping")
    )
}

/// Turns a non-2xx gateway answer into a [`Fail`] (exit code per the table).
fn http_fail(status: u16, body: &[u8]) -> Fail {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let err = v.get("error");
    let code = err
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let message = err
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            String::from_utf8_lossy(&body[..body.len().min(300)])
                .trim()
                .to_string()
        });
    let mut msg = if code.is_empty() {
        format!("HTTP {status}: {message}")
    } else {
        format!("{code} (HTTP {status}): {message}")
    };
    let exit = exit_for_http(status, code);
    if let Some(hint) = next_step_for(code) {
        if !msg.ends_with('.') {
            msg.push('.');
        }
        msg.push(' ');
        msg.push_str(hint);
    }
    Fail { code: exit, msg }
}

/// What to do about a gateway or worker error code, in one sentence. `None` when the message
/// already says it or nothing useful can be added.
fn next_step_for(code: &str) -> Option<&'static str> {
    Some(match code {
        "unauthorized" => {
            "The Blender API key was rejected; set COLAB_BLENDER_API_KEY or restart Colab Dashboard to regenerate the key file."
        }
        "service_not_running" => "Run `colab-blender start` first.",
        "service_starting" | "not_ready" | "token_missing" => {
            "Blender is still starting; `colab-blender start` waits until it is ready."
        }
        "service_stopping" => {
            "The VM is being stopped; wait for `colab-blender status` to show sleeping, then run `colab-blender start`."
        }
        "daemon_restarting" => {
            "Blender is restarting on the VM; retry in a few seconds and check `colab-blender scene`."
        }
        "queue_full" => {
            "Another job is still running; wait for it, or cancel it with `colab-blender cancel <id>`."
        }
        "upstream_unreachable" | "upstream_timeout" => {
            "The VM did not answer; check `colab-blender status`. If it stays unreachable, run `colab-blender start` and then `colab-blender restore latest`."
        }
        "job_not_found" => {
            "The VM or its worker was replaced, so the job is gone; run `colab-blender start`, check `colab-blender scene`, and `colab-blender restore latest` if the scene is missing."
        }
        "drive_not_mounted" => {
            "Start Blender interactively in Colab Dashboard and approve the Drive mount, or use a workspace path instead of `drive:`."
        }
        "drive_io_error" | "drive_sync_timeout" => {
            "The file may not be on Google Drive yet; run `colab-blender flush` and retry, or keep a copy with `export` and `pull`."
        }
        "rescue_not_found" => {
            "Rescue copies are written by `colab-blender stop` (and automatic stops) when the scene has unsaved changes; `colab-blender status` shows the last one."
        }
        "payload_too_large" => "Uploads are limited to 64 MiB; put larger files on Google Drive.",
        "gateway_disabled" => "Enable the local API in Colab Dashboard settings.",
        _ => return None,
    })
}

/// What to do after a start that was refused or failed, keyed on the app's error code.
/// `requested_gpu` is the `--gpu` value of this invocation, if any.
fn start_next_step(error_code: Option<&str>, requested_gpu: Option<&str>) -> String {
    match error_code {
        Some("BLENDER_GPU_MISMATCH") => {
            let gpu = requested_gpu.unwrap_or("<GPU>");
            format!(
                "Nothing was changed: Blender keeps running on its current GPU.\n\
                 \x20 Keep this GPU:   colab-blender start        (without --gpu)\n\
                 \x20 Switch to {gpu}:  colab-blender stop         (saves a rescue copy of unsaved work)\n\
                 \x20                  colab-blender start --gpu {gpu}\n\
                 \x20                  colab-blender restore latest"
            )
        }
        Some("BLENDER_MODEL_NOT_ALLOWED") => {
            "Pick one of the built-in Blender builds on the Blender card in Colab Dashboard, then run `colab-blender start` again.".to_string()
        }
        Some("DRIVE_NOT_MOUNTED") => {
            "Start Blender interactively in Colab Dashboard and approve the Drive mount or set services.blender.mount_drive to false, then run `colab-blender start` again.".to_string()
        }
        Some("WORKER_TOKEN_DELIVERY_FAILED") => {
            "The access token did not reach the VM; run `colab-blender start` again.".to_string()
        }
        Some("AUTH_REQUIRED") => {
            "Reconnect your Google account in Colab Dashboard (Settings > Accounts), then run `colab-blender start` again.".to_string()
        }
        _ => {
            "See the Logs page in Colab Dashboard for the cause. `colab-blender status` shows whether a VM is still running; do not rerun `start` in a loop.".to_string()
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Argument parsing
// ---------------------------------------------------------------------------------------------

/// Widest line of any help text, so it reads unwrapped in an 80-column terminal.
#[cfg(test)]
const HELP_WIDTH: usize = 80;

fn usage() -> String {
    "Usage: colab-blender <command> [options]\n\
     \x20      colab-blender <command> --help     details for one command\n\
     \n\
     Lifecycle:\n\
     \x20 status                 service state, GPU, Blender version, Drive, dirty scene\n\
     \x20 start [--gpu G] [--no-wait]     boot the VM or re-attach to a live one\n\
     \x20 stop [--force]         flush Drive, rescue an unsaved scene, stop the VM\n\
     \x20 restore [latest|NAME]  upload a local rescue copy and open it\n\
     \n\
     Scene:\n\
     \x20 exec (CODE | --file P | -) [--args JSON]    run Python in the session\n\
     \x20 scene                  objects, materials, camera, frame range\n\
     \x20 reset [--empty]        back to the default (or an empty) scene\n\
     \x20 save NAME|drive:REL    save the .blend (workspace or Google Drive)\n\
     \x20 open NAME|drive:REL    open a .blend\n\
     \n\
     Output:\n\
     \x20 preview -o OUT.png [--res WxH] [--samples N]\n\
     \x20 render -o OUT.png [--res WxH] [--samples N] [--frame N] [--pre-file P]\n\
     \x20 export -o OUT.(glb|obj.zip|fbx|stl|blend) [--selected]\n\
     \x20 batch --blend drive:B --out drive:DIR --frames 1-60,70 [--samples N]\n\
     \x20       [--res WxH] [--trust-blend-scripts]\n\
     \n\
     Files and jobs:\n\
     \x20 push LOCAL [REMOTE]    upload a file (64 MiB limit)\n\
     \x20 pull REMOTE LOCAL      download a file\n\
     \x20 ls [PREFIX] [--root workspace|outputs|drive]\n\
     \x20 job ID [-o OUT] [--wait N]    follow a job      cancel ID    cancel a job\n\
     \x20 flush                  request a Google Drive sync\n\
     \n\
     Global options:\n\
     \x20 --json            one JSON document on stdout\n\
     \x20 --wait SECS       how long to follow a job or a start before exit 75\n\
     \x20 --timeout SECS    server-side limit for the job (then exit 4)\n\
     \x20 --url URL         gateway address (default: the app on 127.0.0.1)\n\
     \x20 --api-key-file F  key file with mode 0600\n\
     \x20 --verbose         show the HTTP requests (the key is never printed)\n\
     \x20 --version         print the version\n\
     \n\
     The key comes from COLAB_BLENDER_API_KEY, --api-key-file or the app's own key\n\
     file; there is no --api-key flag. Progress and job output go to stderr.\n\
     \n\
     Exit codes:\n\
     \x20  0 ok                    1 job failed            2 usage error\n\
     \x20  3 auth or config        4 server-side timeout   5 app not reachable\n\
     \x20  6 service not ready     7 Drive missing or I/O  8 VM or job lost\n\
     \x20 75 still running (reconnect with `job ID`)     130 cancelled (Ctrl+C)"
        .to_string()
}

/// Help for one command: its syntax and what a first-time user (or an agent) needs to know.
fn command_help(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "status" => {
            "Usage: colab-blender status [--json]\n\
             \n\
             Shows the service state (sleeping, starting, running, error), the GPU,\n\
             the Blender version and render device, whether Google Drive is mounted\n\
             and whether the scene has unsaved changes. Never starts the VM."
        }
        "start" => {
            "Usage: colab-blender start [--gpu T4|L4|A100|H100|G4] [--no-wait] [--wait SECS]\n\
             \n\
             Boots the Blender VM, or re-attaches to one that is still running, and\n\
             waits until it is ready (default up to 20 minutes; exit 75 after that).\n\
             Without --gpu the configured GPU is used (L4, falling back to T4).\n\
             \x20 --no-wait   return at once; poll with `colab-blender status`\n\
             \n\
             A running session cannot change its GPU: `start --gpu X` is refused\n\
             (exit 6, BLENDER_GPU_MISMATCH) and the session is left as it is. To\n\
             switch, run `stop`, then `start --gpu X`, then `restore latest`."
        }
        "stop" => {
            "Usage: colab-blender stop [--force]\n\
             \n\
             Flushes Google Drive, downloads a rescue copy of a scene with unsaved\n\
             changes, then stops the VM (it bills compute units until stopped).\n\
             With unsaved changes a terminal asks first; a script warns and goes on.\n\
             \x20 --force   do not ask (the rescue copy is still taken)\n\
             Can take about 4 minutes. Exit 75: still stopping, check `status`."
        }
        "restore" => {
            "Usage: colab-blender restore [latest|NAME]\n\
             \n\
             Uploads a local rescue copy (written by `stop` or an automatic stop)\n\
             and opens it in the running session. Default: the newest copy."
        }
        "exec" => {
            "Usage: colab-blender exec (CODE | --file PATH | -) [--args JSON]\n\
             \n\
             Runs Python in the persistent Blender session (`bpy` is imported).\n\
             `-` reads the code from stdin. --args JSON is available as ARGS; assign\n\
             RESULT to return a JSON value on stdout. print() output and tracebacks\n\
             go to stderr. A script error is exit 1."
        }
        "preview" => {
            "Usage: colab-blender preview -o OUT.png [--res WxH] [--samples N]\n\
             \n\
             Fast low-sample Cycles render of the current frame, saved to OUT.png."
        }
        "render" => {
            "Usage: colab-blender render -o OUT.png [--res WxH] [--samples N]\n\
             \x20                           [--frame N] [--pre-file PATH] [--engine cycles]\n\
             \n\
             Full Cycles render of one frame, saved to OUT.png. --pre-file runs a\n\
             Python file in the session first. Cycles is the only engine."
        }
        "export" => {
            "Usage: colab-blender export -o OUT.(glb|obj.zip|fbx|stl|blend) [--selected]\n\
             \n\
             Exports the scene (or the selection) in the format of the file name."
        }
        "scene" => {
            "Usage: colab-blender scene [--json]\n\
             \n\
             Lists objects, materials, the camera and the frame range."
        }
        "reset" => {
            "Usage: colab-blender reset [--empty]\n\
             \n\
             Replaces the scene with Blender's default scene, or with an empty one.\n\
             Unsaved changes are lost."
        }
        "save" => {
            "Usage: colab-blender save NAME|drive:REL\n\
             \n\
             Saves the scene as a .blend in the VM workspace, or on Google Drive\n\
             with a `drive:` path. Check Drive before stopping the VM."
        }
        "open" => {
            "Usage: colab-blender open NAME|drive:REL\n\
             \n\
             Opens a .blend from the VM workspace or from Google Drive."
        }
        "push" => {
            "Usage: colab-blender push LOCAL [REMOTE]\n\
             \n\
             Uploads a local file to the VM workspace (64 MiB limit; use Google\n\
             Drive for larger assets). The workspace is lost when the VM stops;\n\
             REMOTE takes no `drive:` prefix."
        }
        "pull" => {
            "Usage: colab-blender pull REMOTE LOCAL [--root workspace|outputs|drive]\n\
             \n\
             Downloads a file from the VM and verifies its checksum. REMOTE is a\n\
             path inside the root (default: workspace); with --root drive it is\n\
             relative to MyDrive and takes no `drive:` prefix."
        }
        "ls" => {
            "Usage: colab-blender ls [PREFIX] [--root workspace|outputs|drive] [--json]\n\
             \n\
             Lists files on the VM (default root: workspace). With --root drive\n\
             PREFIX is relative to MyDrive and takes no `drive:` prefix."
        }
        "batch" => {
            "Usage: colab-blender batch --blend drive:FILE.blend --out drive:DIR\n\
             \x20                          --frames 1-60,70 [--samples N] [--res WxH]\n\
             \x20                          [--trust-blend-scripts]\n\
             \n\
             Renders frames of a .blend on Google Drive straight into a Drive folder\n\
             (frame_####.png). Rerun the same command to resume. Frames are written\n\
             as 1-60,70 (not 1..60); at most 10000 per job. Scripts embedded in the\n\
             .blend run only with --trust-blend-scripts."
        }
        "job" => {
            "Usage: colab-blender job ID [-o OUT] [--wait SECS]\n\
             \n\
             Follows a job to its end (for example after exit 75) and saves its\n\
             output to OUT."
        }
        "cancel" => {
            "Usage: colab-blender cancel ID\n\
             \n\
             Cancels a queued or running job."
        }
        "flush" => {
            "Usage: colab-blender flush\n\
             \n\
             Requests a filesystem sync. Check Drive to confirm the upload."
        }
        _ => return None,
    })
}

#[allow(clippy::large_enum_variant)]
enum Parsed {
    /// `--help`, or `<command> --help` / `help <command>` for one command.
    Help(Option<String>),
    Version,
    Run(Run),
}

#[derive(Debug, Default)]
pub(crate) struct Run {
    cmd: String,
    pos: Vec<String>,
    vals: HashMap<String, String>,
    bools: HashSet<String>,
    url: Option<String>,
    key_file: Option<String>,
    json: bool,
    verbose: bool,
    wait: Option<u64>,
    timeout: Option<u64>,
}

struct CmdSpec {
    values: &'static [&'static str],
    bools: &'static [&'static str],
    min_pos: usize,
    max_pos: usize,
}

fn cmd_spec(cmd: &str) -> Option<CmdSpec> {
    let sp = |values, bools, min_pos, max_pos| {
        Some(CmdSpec {
            values,
            bools,
            min_pos,
            max_pos,
        })
    };
    match cmd {
        "status" => sp(&[], &[], 0, 0),
        "start" => sp(&["gpu"], &["no-wait"], 0, 0),
        "stop" => sp(&[], &["force"], 0, 0),
        "restore" => sp(&[], &[], 0, 1),
        "exec" => sp(&["file", "args"], &[], 0, 1),
        "preview" => sp(&["o", "res", "samples"], &[], 0, 0),
        "render" => sp(
            &["o", "res", "samples", "frame", "pre-file", "engine"],
            &[],
            0,
            0,
        ),
        "export" => sp(&["o"], &["selected"], 0, 0),
        "scene" => sp(&[], &[], 0, 0),
        "reset" => sp(&[], &["empty"], 0, 0),
        "save" | "open" => sp(&[], &[], 1, 1),
        "push" => sp(&[], &[], 1, 2),
        "pull" => sp(&["root"], &[], 2, 2),
        "ls" => sp(&["root"], &[], 0, 1),
        "batch" => sp(
            &["blend", "out", "frames", "samples", "res"],
            &["trust-blend-scripts"],
            0,
            0,
        ),
        "job" => sp(&["o"], &[], 1, 1),
        "cancel" => sp(&[], &[], 1, 1),
        "flush" => sp(&[], &[], 0, 0),
        _ => None,
    }
}

fn parse_u64_flag(name: &str, v: &str) -> Res<u64> {
    v.trim()
        .parse::<u64>()
        .or_else(|_| usage_err(format!("--{name} needs a non-negative integer, got `{v}`")))
}

fn parse_args(args: &[String]) -> Res<Parsed> {
    let mut it = args.iter();
    let mut run = Run::default();
    let mut cmd: Option<String> = None;
    let mut spec: Option<CmdSpec> = None;
    let mut after_dd = false;

    while let Some(arg) = it.next() {
        if !after_dd && arg == "--" {
            after_dd = true;
            continue;
        }
        let is_flag = !after_dd && arg.len() > 1 && arg.starts_with('-');
        if !is_flag {
            if cmd.is_none() {
                if arg == "help" {
                    // `help <command>` is the same as `<command> --help`.
                    let topic = it.next().filter(|t| cmd_spec(t).is_some()).cloned();
                    return Ok(Parsed::Help(topic));
                }
                if arg == "version" {
                    return Ok(Parsed::Version);
                }
                spec = cmd_spec(arg);
                if spec.is_none() {
                    return usage_err(format!(
                        "unknown command `{arg}`; run `colab-blender --help` for the list"
                    ));
                }
                cmd = Some(arg.clone());
            } else {
                run.pos.push(arg.clone());
            }
            continue;
        }
        let stripped = arg.trim_start_matches('-');
        let (name, inline) = match stripped.split_once('=') {
            Some((n, v)) => (n.to_string(), Some(v.to_string())),
            None => (stripped.to_string(), None),
        };
        if !arg.starts_with("--") && name != "o" && name != "h" {
            return usage_err(format!("unknown option `{arg}`"));
        }
        let mut take_value = |label: &str| -> Res<String> {
            if let Some(v) = &inline {
                return Ok(v.clone());
            }
            match it.next() {
                Some(v) => Ok(v.clone()),
                None => usage_err(format!("option `{label}` needs a value")),
            }
        };
        match name.as_str() {
            "h" | "help" => return Ok(Parsed::Help(cmd)),
            "version" if cmd.is_none() => return Ok(Parsed::Version),
            "json" => run.json = true,
            "verbose" => run.verbose = true,
            "url" => run.url = Some(take_value("--url")?),
            "api-key-file" => run.key_file = Some(take_value("--api-key-file")?),
            "wait" => run.wait = Some(parse_u64_flag("wait", &take_value("--wait")?)?),
            "timeout" => run.timeout = Some(parse_u64_flag("timeout", &take_value("--timeout")?)?),
            other => {
                let Some(sp) = spec.as_ref() else {
                    return usage_err(format!("unknown option `{arg}` (put the command first)"));
                };
                if sp.values.contains(&other) {
                    let v = take_value(arg)?;
                    run.vals.insert(other.to_string(), v);
                } else if sp.bools.contains(&other) {
                    if inline.is_some() {
                        return usage_err(format!("option `{arg}` takes no value"));
                    }
                    run.bools.insert(other.to_string());
                } else {
                    return usage_err(format!(
                        "unknown option `{arg}` for `{}`",
                        cmd.as_deref().unwrap_or("")
                    ));
                }
            }
        }
    }
    let (Some(cmd), Some(sp)) = (cmd, spec) else {
        return usage_err(format!("missing command\n\n{}", usage()));
    };
    if run.pos.len() < sp.min_pos || run.pos.len() > sp.max_pos {
        return usage_err(format!(
            "`{cmd}` takes {} argument(s), got {}",
            if sp.min_pos == sp.max_pos {
                sp.min_pos.to_string()
            } else {
                format!("{}..{}", sp.min_pos, sp.max_pos)
            },
            run.pos.len()
        ));
    }
    run.cmd = cmd;
    // Cheap static validation so mistakes exit 2 before any network use.
    validate_run(&run)?;
    Ok(Parsed::Run(run))
}

fn validate_run(run: &Run) -> Res<()> {
    if let Some(g) = run.vals.get("gpu") {
        parse_gpu(g)?;
    }
    if let Some(r) = run.vals.get("res") {
        parse_res(r)?;
    }
    if let Some(r) = run.vals.get("root") {
        check_root(r)?;
    }
    if let Some(t) = run.timeout {
        if !(1..=7200).contains(&t) {
            return usage_err("--timeout must be 1..7200 seconds");
        }
    }
    match run.cmd.as_str() {
        "exec" => {
            let has_code = !run.pos.is_empty();
            let has_file = run.vals.contains_key("file");
            if has_code == has_file {
                return usage_err("exec needs exactly one of <code>, --file <path> or `-`");
            }
            if let Some(a) = run.vals.get("args") {
                parse_exec_args(a)?;
            }
        }
        "preview" => {
            require_out(run)?;
            check_samples(run, 4096)?;
        }
        "render" => {
            require_out(run)?;
            check_samples(run, 65536)?;
            if let Some(f) = run.vals.get("frame") {
                f.trim()
                    .parse::<i64>()
                    .or_else(|_| usage_err("--frame must be an integer"))?;
            }
        }
        "export" => {
            let out = require_out(run)?;
            export_format(&out)?;
        }
        "batch" => {
            for k in ["blend", "out", "frames"] {
                if !run.vals.contains_key(k) {
                    return usage_err(format!("batch needs --{k}"));
                }
            }
            let frames = validate_frames(&run.vals["frames"])?;
            if frames > WARN_FRAMES {
                eprintln!(
                    "colab-blender: warning: {frames} frames in one batch; above {WARN_FRAMES} the Drive folder gets slow, consider splitting into several output folders"
                );
            }
            check_samples(run, 65536)?;
        }
        "job" | "cancel" => {
            let id = &run.pos[0];
            if id.is_empty()
                || id.len() > 128
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return usage_err("invalid job id");
            }
        }
        "restore" => {
            if let Some(f) = run.pos.first() {
                if f != "latest" && !valid_rescue_name(f) {
                    return usage_err("invalid rescue file name");
                }
            }
        }
        "save" | "open" => {
            check_remote_path(
                run.pos[0].strip_prefix("drive:").unwrap_or(&run.pos[0]),
                false,
            )?;
        }
        "push" => {
            let remote = push_remote(run)?;
            if run.pos.len() > 1 && remote.starts_with("drive:") {
                return usage_err(
                    "push uploads into the VM workspace only, so REMOTE takes no `drive:` prefix. For a .blend: push it, `colab-blender open NAME` (this replaces the current scene), then `colab-blender save drive:REL`. Put other large or lasting files on Google Drive from your own machine",
                );
            }
            check_remote_path(&remote, true)?;
        }
        "pull" => {
            refuse_drive_prefix("pull", &run.pos[0])?;
            check_remote_path(&run.pos[0], false)?;
        }
        "ls" => {
            if let Some(p) = run.pos.first() {
                refuse_drive_prefix("ls", p)?;
                if p.contains('\0') || p.starts_with('/') || p.split('/').any(|s| s == "..") {
                    return usage_err("invalid ls prefix");
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn require_out(run: &Run) -> Res<String> {
    match run.vals.get("o") {
        Some(o) if !o.is_empty() => Ok(o.clone()),
        _ => usage_err(format!("{} needs -o <output file>", run.cmd)),
    }
}

fn check_samples(run: &Run, max: u64) -> Res<()> {
    if let Some(s) = run.vals.get("samples") {
        match s.trim().parse::<u64>() {
            Ok(n) if (1..=max).contains(&n) => {}
            _ => return usage_err(format!("--samples must be an integer 1..{max}")),
        }
    }
    Ok(())
}

fn parse_gpu(g: &str) -> Res<String> {
    let up = g.trim().to_ascii_uppercase();
    if matches!(up.as_str(), "T4" | "L4" | "A100" | "H100" | "G4") {
        Ok(up)
    } else {
        usage_err("--gpu must be one of T4, L4, A100, H100, G4")
    }
}

fn parse_res(r: &str) -> Res<[u32; 2]> {
    let lower = r.trim().to_ascii_lowercase();
    let parsed = lower
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)));
    match parsed {
        Some((w, h)) if (16..=4096).contains(&w) && (16..=4096).contains(&h) => Ok([w, h]),
        _ => usage_err("--res must look like 1920x1080 (16..4096 each)"),
    }
}

fn check_root(r: &str) -> Res<()> {
    if matches!(r, "workspace" | "outputs" | "drive") {
        Ok(())
    } else {
        usage_err("--root must be workspace, outputs or drive")
    }
}

/// Validates a `--frames` spec (`1-60,70`) and returns the number of frames.
fn validate_frames(spec: &str) -> Res<usize> {
    if spec.is_empty() {
        return usage_err("--frames must not be empty");
    }
    let digits = |s: &str| !s.is_empty() && s.len() <= 7 && s.bytes().all(|b| b.is_ascii_digit());
    let mut count = 0usize;
    for item in spec.split(',') {
        let (a, b) = match item.split_once('-') {
            Some((a, b)) if digits(a) && digits(b) => (a, b),
            None if digits(item) => (item, item),
            _ => {
                return usage_err(format!(
                    "invalid --frames item `{item}`; use numbers and ranges like 1-60,70"
                ))
            }
        };
        let (a, b) = (a.parse::<u64>().unwrap_or(0), b.parse::<u64>().unwrap_or(0));
        if a > b {
            return usage_err(format!("range `{item}` is reversed"));
        }
        count += (b - a + 1) as usize;
        if count > MAX_FRAMES {
            return usage_err(format!("more than {MAX_FRAMES} frames; split the batch"));
        }
    }
    Ok(count)
}

fn export_format(out: &str) -> Res<&'static str> {
    let lower = out.to_ascii_lowercase();
    for (suffix, fmt) in [
        (".obj.zip", "obj"),
        (".glb", "glb"),
        (".fbx", "fbx"),
        (".stl", "stl"),
        (".blend", "blend"),
    ] {
        if lower.ends_with(suffix) {
            return Ok(fmt);
        }
    }
    usage_err("export -o must end in .glb, .obj.zip, .fbx, .stl or .blend (.gltf is not supported)")
}

fn parse_exec_args(a: &str) -> Res<Value> {
    if a.len() > MAX_ARGS_BYTES {
        return usage_err("--args is larger than 1 MiB");
    }
    match serde_json::from_str::<Value>(a) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => usage_err("--args must be a JSON object"),
    }
}

fn valid_rescue_name(name: &str) -> bool {
    name.len() <= 128
        && name.ends_with(".blend")
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

fn check_remote_path(p: &str, for_write: bool) -> Res<()> {
    if p.is_empty() || p.len() > 1024 {
        return usage_err("path must be 1..1024 bytes");
    }
    if p.starts_with('/') || p.starts_with('~') || p.contains('\\') {
        return usage_err("path must be relative (no leading `/` or `~`, no backslash)");
    }
    for seg in p.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return usage_err("path must not contain empty, `.` or `..` segments");
        }
        if seg.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return usage_err("path must not contain control characters");
        }
        if for_write && seg.starts_with('.') {
            return usage_err("uploaded names must not start with `.`");
        }
    }
    Ok(())
}

/// `pull` and `ls` name a Drive file with `--root drive` and a path relative to MyDrive.
fn refuse_drive_prefix(cmd: &str, path: &str) -> Res<()> {
    match path.strip_prefix("drive:") {
        Some(rel) => usage_err(format!(
            "{cmd} takes no `drive:` prefix; use `colab-blender {cmd} {} --root drive` (the path is relative to MyDrive)",
            if rel.is_empty() && cmd == "ls" { "[PREFIX]" } else { rel }
        )),
        None => Ok(()),
    }
}

fn push_remote(run: &Run) -> Res<String> {
    if let Some(r) = run.pos.get(1) {
        return Ok(r.clone());
    }
    match Path::new(&run.pos[0]).file_name().and_then(|n| n.to_str()) {
        Some(n) => Ok(n.to_string()),
        None => usage_err("cannot derive a remote name; pass one"),
    }
}

// ---------------------------------------------------------------------------------------------
// Connection and key resolution
// ---------------------------------------------------------------------------------------------

struct Connection {
    base: String,
    key: String,
}

fn is_loopback_http(url: &reqwest::Url) -> bool {
    if url.scheme() != "http" {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    if host == "localhost" {
        return true;
    }
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return ip.is_loopback();
    }
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<Ipv6Addr>()
        .is_ok_and(|ip| ip.is_loopback())
}

fn resolve_url(run: &Run, env: &Env) -> Res<reqwest::Url> {
    let explicit = run
        .url
        .clone()
        .or_else(|| (env.getenv)(URL_ENV).filter(|s| !s.trim().is_empty()));
    let raw = match explicit {
        Some(u) => u,
        None => {
            // Read-only look at config.json for api_port; never written, never quarantined.
            let port = std::fs::read(env.config_dir.join("config.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .and_then(|v| v.get("api_port").and_then(Value::as_u64))
                .filter(|p| (1..=65535).contains(p))
                .map_or(DEFAULT_PORT, |p| p as u16);
            format!("http://127.0.0.1:{port}")
        }
    };
    let url = match reqwest::Url::parse(raw.trim()) {
        Ok(u) => u,
        Err(e) => return usage_err(format!("invalid URL `{raw}`: {e}")),
    };
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return usage_err("the URL must be http:// or https://");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return usage_err("the URL must not contain credentials");
    }
    Ok(url)
}

#[cfg(unix)]
fn check_key_file_mode(path: &Path) -> Res<()> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(m) if m.permissions().mode() & 0o077 != 0 => fail(
            EXIT_AUTH,
            format!(
                "key file {} is accessible by group/others (mode {:o}); run chmod 600",
                path.display(),
                m.permissions().mode() & 0o777
            ),
        ),
        Ok(_) => Ok(()),
        Err(e) => fail(
            EXIT_AUTH,
            format!("cannot read key file {}: {e}", path.display()),
        ),
    }
}

#[cfg(not(unix))]
fn check_key_file_mode(_path: &Path) -> Res<()> {
    Ok(())
}

fn read_key_file(path: &Path) -> Res<String> {
    check_key_file_mode(path)?;
    match std::fs::read_to_string(path) {
        Ok(s) if !s.trim().is_empty() => Ok(s.trim().to_string()),
        Ok(_) => fail(EXIT_AUTH, format!("key file {} is empty", path.display())),
        Err(e) => fail(
            EXIT_AUTH,
            format!("cannot read key file {}: {e}", path.display()),
        ),
    }
}

fn resolve_connection(run: &Run, env: &Env) -> Res<Connection> {
    let url = resolve_url(run, env)?;
    // Key: env, then --api-key-file, then the app's key file (loopback http only).
    let key = if let Some(k) = (env.getenv)(KEY_ENV).filter(|k| !k.trim().is_empty()) {
        k.trim().to_string()
    } else if let Some(p) = &run.key_file {
        read_key_file(Path::new(p))?
    } else if !is_loopback_http(&url) {
        return fail(
            EXIT_AUTH,
            format!(
                "refusing to send the stored key file to non-loopback URL {}; pass the key with {KEY_ENV}",
                redact_url(&url)
            ),
        );
    } else {
        let path = env.config_dir.join(crate::config::BLENDER_API_KEY_FILE);
        if !path.exists() {
            return fail(
                EXIT_AUTH,
                format!(
                    "no Blender API key: set {KEY_ENV} or launch Colab Dashboard once to create {}",
                    path.display()
                ),
            );
        }
        read_key_file(&path)?
    };
    let mut base = url.to_string();
    while base.ends_with('/') {
        base.pop();
    }
    Ok(Connection { base, key })
}

fn redact_url(u: &reqwest::Url) -> String {
    format!(
        "{}://{}{}",
        u.scheme(),
        u.host_str().unwrap_or(""),
        u.port().map(|p| format!(":{p}")).unwrap_or_default()
    )
}

// ---------------------------------------------------------------------------------------------
// HTTP layer
// ---------------------------------------------------------------------------------------------

struct Ctx {
    http: reqwest::Client,
    base: String,
    key: String,
    verbose: bool,
    json: bool,
    env: Env,
    active_job: Mutex<Option<String>>,
    /// Body of a `POST /jobs` whose answer (and so the job id) has not arrived yet. Ctrl+C
    /// re-sends it with `wait_secs: 0`: the worker de-duplicates on `client_request_id`, so the
    /// answer names the job to cancel.
    pending_submit: Mutex<Option<Value>>,
}

struct Resp {
    status: u16,
    body: bytes::Bytes,
}

impl Resp {
    fn json(&self) -> Res<Value> {
        serde_json::from_slice(&self.body).or_else(|_| {
            fail(
                EXIT_JOB_FAILED,
                format!(
                    "gateway answered HTTP {} with a body that is not JSON",
                    self.status
                ),
            )
        })
    }
}

fn enc_seg(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn enc_path(p: &str) -> String {
    p.split('/').map(enc_seg).collect::<Vec<_>>().join("/")
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

impl Ctx {
    fn url(&self, path: &str) -> String {
        format!("{}/blender/v1{path}", self.base)
    }

    fn transport_fail(&self, e: &reqwest::Error) -> Fail {
        let why = if e.is_timeout() {
            "timed out"
        } else if e.is_connect() {
            "connection refused or failed"
        } else {
            "request failed"
        };
        Fail {
            code: EXIT_UNREACHABLE,
            msg: format!(
                "cannot reach the Colab Dashboard gateway at {} ({why}). Start the Colab Dashboard app; if it listens elsewhere, set COLAB_DASHBOARD_URL or pass --url",
                self.base
            ),
        }
    }

    fn builder(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let url = self.url(path);
        if self.verbose {
            eprintln!("> {method} {url}");
            eprintln!("> Authorization: Bearer ***");
        }
        self.http
            .request(method, url)
            .header("Authorization", format!("Bearer {}", self.key))
    }

    /// Sends a request and reads the whole body. 3xx is never followed and counts as an error.
    async fn send(&self, rb: reqwest::RequestBuilder) -> Res<Resp> {
        let resp = rb.send().await.map_err(|e| self.transport_fail(&e))?;
        let status = resp.status().as_u16();
        let body = resp.bytes().await.map_err(|e| self.transport_fail(&e))?;
        if self.verbose {
            eprintln!("< HTTP {status} ({} bytes)", body.len());
        }
        if (300..400).contains(&status) {
            return fail(
                EXIT_AUTH,
                format!(
                    "the gateway answered with a redirect (HTTP {status}); redirects are not followed"
                ),
            );
        }
        Ok(Resp { status, body })
    }

    async fn ok(&self, rb: reqwest::RequestBuilder) -> Res<Resp> {
        let r = self.send(rb).await?;
        if (200..300).contains(&r.status) {
            Ok(r)
        } else {
            Err(http_fail(r.status, &r.body))
        }
    }

    fn get(&self, path: &str, timeout: Duration) -> reqwest::RequestBuilder {
        self.builder(reqwest::Method::GET, path).timeout(timeout)
    }

    fn post(&self, path: &str, body: &Value, timeout: Duration) -> reqwest::RequestBuilder {
        self.builder(reqwest::Method::POST, path)
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .timeout(timeout)
    }

    fn delete_job_request(&self, id: &str, timeout: Duration) -> reqwest::RequestBuilder {
        self.builder(reqwest::Method::DELETE, &format!("/jobs/{}", enc_seg(id)))
            .timeout(timeout)
    }

    async fn cancel_job(&self, id: &str) -> Res<()> {
        let rb = self.delete_job_request(id, self.env.timing.cancel_timeout);
        self.send(rb).await.map(|_| ())
    }

    /// Finds the job of an in-flight `POST /jobs` (Ctrl+C before its answer arrived) by
    /// re-sending the same body with `wait_secs: 0`.
    async fn resolve_pending_submit(&self) -> Option<String> {
        let mut body = self.pending_submit.lock().ok().and_then(|g| g.clone())?;
        body["wait_secs"] = json!(0);
        let rb = self.post("/jobs", &body, self.env.timing.cancel_timeout);
        let r = self.send(rb).await.ok()?;
        if !(200..300).contains(&r.status) {
            return None;
        }
        let v = r.json().ok()?;
        s(&v, "job_id").map(str::to_string)
    }

    fn set_pending_submit(&self, body: Option<Value>) {
        if let Ok(mut g) = self.pending_submit.lock() {
            *g = body;
        }
    }

    fn set_active(&self, id: Option<String>) {
        if let Ok(mut g) = self.active_job.lock() {
            *g = id;
        }
    }

    fn print_json(&self, v: &Value) {
        println!("{}", serde_json::to_string(v).unwrap_or_default());
    }
}

// ---------------------------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------------------------

async fn execute(ctx: Arc<Ctx>, run: Run) -> Res<i32> {
    match run.cmd.as_str() {
        "status" => cmd_status(&ctx).await,
        "start" => cmd_start(&ctx, &run).await,
        "stop" => cmd_stop(&ctx, &run).await,
        "restore" => cmd_restore(&ctx, &run).await,
        "scene" => cmd_scene(&ctx).await,
        "push" => cmd_push(&ctx, &run).await,
        "pull" => cmd_pull(&ctx, &run).await,
        "ls" => cmd_ls(&ctx, &run).await,
        "flush" => cmd_flush(&ctx).await,
        "cancel" => cmd_cancel(&ctx, &run).await,
        "job" => cmd_job(&ctx, &run).await,
        _ => cmd_submit_job(&ctx, &run).await,
    }
}

fn check_api_version(v: &Value) -> Res<()> {
    match v.get("api_version").and_then(Value::as_u64) {
        Some(n) if n != SUPPORTED_API_VERSION => fail(
            EXIT_AUTH,
            format!(
                "the gateway speaks API version {n} but this CLI supports {SUPPORTED_API_VERSION}; reinstall the CLI shortcut and skill from Colab Dashboard"
            ),
        ),
        _ => Ok(()),
    }
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn print_status_text(v: &Value) {
    println!("status: {}", s(v, "status").unwrap_or("unknown"));
    if let Some(st) = s(v, "boot_stage") {
        println!("boot_stage: {st}");
    }
    if let Some(p) = v.get("progress") {
        let pct = p.get("percent").and_then(Value::as_f64);
        let detail = s(p, "detail").unwrap_or("");
        if pct.is_some() || !detail.is_empty() {
            println!(
                "progress: {}{}{}",
                pct.map(|x| format!("{x:.0}% ")).unwrap_or_default(),
                s(p, "stage").unwrap_or(""),
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(" - {detail}")
                }
            );
        }
    }
    if let Some(g) = s(v, "gpu") {
        let req = s(v, "requested_gpu")
            .map(|r| format!(" (requested {r})"))
            .unwrap_or_default();
        println!("gpu: {g}{req}");
    }
    if let Some(m) = s(v, "model") {
        println!("model: {m}");
    }
    if let Some(meta) = v.get("blender_meta").filter(|m| m.is_object()) {
        let mut parts = Vec::new();
        for (label, key) in [
            ("blender", "blender_version"),
            ("device", "cycles_device"),
            ("sync", "drive_sync_state"),
            ("daemon", "daemon_state"),
            ("restored_from", "restored_from"),
        ] {
            if let Some(x) = s(meta, key) {
                parts.push(format!("{label}={x}"));
            }
        }
        for (label, key) in [
            ("drive_mounted", "drive_mounted"),
            ("dirty", "dirty_scene"),
            ("busy", "busy"),
        ] {
            if let Some(x) = meta.get(key).and_then(Value::as_bool) {
                parts.push(format!("{label}={x}"));
            }
        }
        if !parts.is_empty() {
            println!("blender_meta: {}", parts.join(" "));
        }
    }
    if let Some(e) = s(v, "error_message") {
        let code = s(v, "error_code")
            .map(|c| format!(" [{c}]"))
            .unwrap_or_default();
        println!("error: {e}{code}");
    }
    if let Some(p) = v
        .get("last_rescue")
        .and_then(|r| r.get("path"))
        .and_then(Value::as_str)
    {
        println!("last_rescue: {p}");
    }
}

async fn fetch_status(ctx: &Ctx) -> Res<Value> {
    let r = ctx.ok(ctx.get("/status", Duration::from_secs(15))).await?;
    let v = r.json()?;
    check_api_version(&v)?;
    Ok(v)
}

async fn cmd_status(ctx: &Ctx) -> Res<i32> {
    let v = fetch_status(ctx).await?;
    if ctx.json {
        ctx.print_json(&v);
    } else {
        print_status_text(&v);
    }
    Ok(EXIT_OK)
}

/// Columns of the terminal on stderr, or `None` when stderr is not a terminal (pipes, agents,
/// log files: lines are then never shortened).
#[cfg(unix)]
fn stderr_columns() -> Option<usize> {
    if !std::io::stderr().is_terminal() {
        return None;
    }
    // SAFETY: TIOCGWINSZ only writes a `winsize` into the struct we pass.
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::ioctl(libc::STDERR_FILENO, libc::TIOCGWINSZ, &mut ws) };
    (rc == 0 && ws.ws_col > 0).then_some(ws.ws_col as usize)
}

#[cfg(not(unix))]
fn stderr_columns() -> Option<usize> {
    None
}

/// Shortens a progress line to `columns - 1` characters (with `…`) so it never wraps in a
/// narrow terminal; a wrapped line per boot stage or frame makes the output unreadable.
/// `None` (not a terminal) leaves the line as it is.
fn fit_line(line: &str, columns: Option<usize>) -> String {
    let Some(cols) = columns else {
        return line.to_string();
    };
    let max = cols.saturating_sub(1).max(20);
    if line.chars().count() <= max {
        return line.to_string();
    }
    let mut out: String = line.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Prints one progress line on stderr, fitted to the terminal.
fn print_progress(line: &str) {
    eprintln!("{}", fit_line(line, stderr_columns()));
}

fn stage_line(v: &Value) -> String {
    let stage = s(v, "boot_stage")
        .or_else(|| v.get("progress").and_then(|p| s(p, "stage")))
        .unwrap_or("");
    let p = v.get("progress");
    let pct = p
        .and_then(|p| p.get("percent"))
        .and_then(Value::as_f64)
        .map(|x| format!(" {x:.0}%"))
        .unwrap_or_default();
    let detail = p
        .and_then(|p| s(p, "detail"))
        .filter(|d| !d.is_empty())
        .map(|d| format!(" - {d}"))
        .unwrap_or_default();
    format!("{} {stage}{pct}{detail}", s(v, "status").unwrap_or("?"))
}

fn print_ready(ctx: &Ctx, v: &Value) {
    if ctx.json {
        ctx.print_json(v);
        return;
    }
    let gpu = s(v, "gpu").unwrap_or("unknown GPU");
    println!("running on {gpu}");
    if let Some(r) = v
        .get("blender_meta")
        .and_then(|m| s(m, "restored_from"))
        .filter(|r| !r.is_empty())
    {
        println!("restored_from: {r}");
    }
    if let Some(m) = v.get("blender_meta") {
        if let Some(ver) = s(m, "blender_version") {
            println!(
                "blender: {ver} ({})",
                s(m, "cycles_device").unwrap_or("device unknown")
            );
        }
    }
}

/// A non-2xx `POST /start`. A start refused before it began (409 `start_failed`, e.g. a GPU
/// mismatch) reads like one that failed during boot: `start failed: <message> [<CODE>]`, exit 6.
fn start_refusal(status: u16, body: &[u8], requested_gpu: Option<&str>) -> Fail {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let err = v.get("error");
    if status == 409 && err.and_then(|e| s(e, "code")) == Some("start_failed") {
        let mut flat = json!({"error_code": v.get("error_code").cloned().unwrap_or(Value::Null)});
        if let Some(m) = err.and_then(|e| s(e, "message")) {
            flat["error_message"] = json!(m);
        }
        return start_failure(&flat, requested_gpu);
    }
    http_fail(status, body)
}

/// `start failed: <message> [<CODE>]` on the first line (what scripts and agents match on),
/// followed by what to do next.
fn start_failure(v: &Value, requested_gpu: Option<&str>) -> Fail {
    let msg = s(v, "error_message").unwrap_or("the service stopped");
    let error_code = s(v, "error_code");
    let code = error_code.map(|c| format!(" [{c}]")).unwrap_or_default();
    Fail {
        code: EXIT_NOT_READY,
        msg: format!(
            "start failed: {msg}{code}\n{}",
            start_next_step(error_code, requested_gpu)
        ),
    }
}

async fn cmd_start(ctx: &Ctx, run: &Run) -> Res<i32> {
    let mut body = Map::new();
    let mut requested_gpu: Option<String> = None;
    if let Some(g) = run.vals.get("gpu") {
        let gpu = parse_gpu(g)?;
        body.insert("gpu".into(), json!(gpu));
        requested_gpu = Some(gpu);
    }
    let requested_gpu = requested_gpu.as_deref();
    let r = ctx
        .send(ctx.post("/start", &Value::Object(body), Duration::from_secs(30)))
        .await?;
    if !(200..300).contains(&r.status) {
        return Err(start_refusal(r.status, &r.body, requested_gpu));
    }
    let first = r.json()?;
    check_api_version(&first)?;
    let status = s(&first, "status").unwrap_or("");
    if status == "error" {
        return Err(start_failure(&first, requested_gpu));
    }
    if status == "running" {
        print_ready(ctx, &first);
        return Ok(EXIT_OK);
    }
    if run.bools.contains("no-wait") {
        if ctx.json {
            ctx.print_json(&first);
        } else {
            println!("start requested ({status}); poll with `status`");
        }
        return Ok(EXIT_OK);
    }
    let budget = Duration::from_secs(run.wait.unwrap_or(ctx.env.timing.default_start_wait));
    let started = Instant::now();
    let mut last_line = String::new();
    let mut cur = first;
    loop {
        let line = stage_line(&cur);
        if line != last_line {
            print_progress(&line);
            last_line = line;
        }
        match s(&cur, "status").unwrap_or("") {
            "running" => {
                print_ready(ctx, &cur);
                return Ok(EXIT_OK);
            }
            "error" | "sleeping" | "stopping" => {
                return Err(start_failure(&cur, requested_gpu))
            }
            _ => {}
        }
        if started.elapsed() >= budget {
            return fail(
                EXIT_STILL_RUNNING,
                "the service is still starting; it keeps booting in the background. Check with `colab-blender status`, or run `colab-blender start` again to keep waiting",
            );
        }
        tokio::time::sleep(ctx.env.timing.start_poll).await;
        cur = fetch_status(ctx).await?;
    }
}

fn print_rescue(v: &Value) {
    if let Some(p) = s(v, "rescue_path").filter(|p| !p.is_empty()) {
        eprintln!("rescue copy saved: {p}");
    }
    if let Some(e) = s(v, "rescue_error").filter(|e| !e.is_empty()) {
        eprintln!("warning: rescue copy failed: {e}");
    }
}

async fn cmd_stop(ctx: &Ctx, run: &Run) -> Res<i32> {
    let mut force = run.bools.contains("force");
    let timeout = ctx.env.timing.stop_timeout;
    let mut attempts = 0;
    loop {
        attempts += 1;
        let rb = ctx.post("/stop", &json!({ "force": force }), timeout);
        let resp = match ctx.send(rb).await {
            Ok(r) => r,
            Err(f) if f.code == EXIT_UNREACHABLE && f.msg.contains("timed out") => {
                return fail(
                    EXIT_STILL_RUNNING,
                    "stop is still running; check with `colab-blender status`",
                );
            }
            Err(f) => return Err(f),
        };
        let v: Value = resp.json().unwrap_or(Value::Null);
        let code = v
            .get("error")
            .and_then(|e| s(e, "code"))
            .unwrap_or("")
            .to_string();
        if resp.status == 409 && code == "dirty_scene_unsaved" && !force && attempts < 3 {
            eprintln!(
                "warning: the Blender scene has unsaved changes (drive_sync_state={})",
                s(&v, "drive_sync_state").unwrap_or("unknown")
            );
            if ctx.env.stdin_is_tty {
                let confirm = ctx.env.confirm.clone();
                let yes = tokio::task::spawn_blocking(move || {
                    confirm("Stop anyway? A rescue copy is saved locally.")
                })
                .await
                .unwrap_or(false);
                if !yes {
                    return fail(EXIT_JOB_FAILED, "stop aborted; the VM keeps running");
                }
            } else {
                eprintln!(
                    "warning: non-interactive shell: stopping with --force (a rescue copy is saved first)"
                );
            }
            force = true;
            continue;
        }
        if !(200..300).contains(&resp.status) {
            // A failed stop may still carry rescue info.
            print_rescue(&v);
            let mut f = http_fail(resp.status, &resp.body);
            if code == "stop_failed" {
                f.code = EXIT_JOB_FAILED;
            }
            return Err(f);
        }
        print_rescue(&v);
        if ctx.json {
            ctx.print_json(&v);
        } else {
            println!("stopped");
        }
        return Ok(EXIT_OK);
    }
}

fn print_deps_warning(restore: &Value) {
    let Some(deps) = restore.get("deps").filter(|d| !d.is_null()) else {
        return;
    };
    let paths: Vec<&str> = deps
        .get("blend_paths")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !paths.is_empty() {
        eprintln!(
            "warning: the restored scene referenced {} external file(s); re-upload any that are missing:",
            paths.len()
        );
        for p in paths.iter().take(20) {
            eprintln!("  {p}");
        }
    }
}

async fn cmd_restore(ctx: &Ctx, run: &Run) -> Res<i32> {
    let file = run.pos.first().map_or("latest", String::as_str);
    let r = ctx
        .ok(ctx.post(
            "/restore",
            &json!({ "file": file }),
            Duration::from_secs(700),
        ))
        .await?;
    let job = r.json()?;
    if let Some(res) = job.get("restore") {
        if let Some(f) = s(res, "file") {
            eprintln!("restoring {f}");
        }
        print_deps_warning(res);
    }
    let wait = run.wait.unwrap_or(ctx.env.timing.default_job_wait);
    drive_job_to_end(ctx, job, wait, None).await
}

async fn cmd_scene(ctx: &Ctx) -> Res<i32> {
    let r = ctx.ok(ctx.get("/scene", Duration::from_secs(45))).await?;
    let v = r.json()?;
    if v.get("stale").and_then(Value::as_bool) == Some(true) {
        eprintln!("note: Blender is busy; this is the last scene snapshot (stale)");
    }
    if ctx.json {
        ctx.print_json(&v);
    } else {
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    }
    Ok(EXIT_OK)
}

async fn cmd_flush(ctx: &Ctx) -> Res<i32> {
    let r = ctx
        .ok(ctx.post(
            "/flush",
            &json!({ "timeout_secs": 120 }),
            Duration::from_secs(135),
        ))
        .await?;
    let v = r.json().unwrap_or(Value::Null);
    if ctx.json {
        ctx.print_json(&v);
    } else {
        println!("flushed");
    }
    Ok(EXIT_OK)
}

async fn cmd_cancel(ctx: &Ctx, run: &Run) -> Res<i32> {
    let id = &run.pos[0];
    let r = ctx
        .ok(ctx.delete_job_request(id, Duration::from_secs(15)))
        .await?;
    let v = r.json().unwrap_or(Value::Null);
    if ctx.json {
        ctx.print_json(&v);
    } else {
        println!(
            "job {id}: {}",
            s(&v, "status").unwrap_or("cancel requested")
        );
    }
    Ok(EXIT_OK)
}

async fn cmd_ls(ctx: &Ctx, run: &Run) -> Res<i32> {
    let root = run.vals.get("root").map_or("workspace", String::as_str);
    let prefix = run.pos.first().cloned().unwrap_or_default();
    let rb = ctx
        .get("/files", Duration::from_secs(30))
        .query(&[("prefix", prefix.as_str()), ("root", root)]);
    let v = ctx.ok(rb).await?.json()?;
    if ctx.json {
        ctx.print_json(&v);
        return Ok(EXIT_OK);
    }
    if let Some(files) = v.get("files").and_then(Value::as_array) {
        for f in files {
            println!(
                "{}\t{}",
                f.get("size").and_then(Value::as_u64).unwrap_or(0),
                s(f, "path").unwrap_or("")
            );
        }
    }
    if v.get("truncated").and_then(Value::as_bool) == Some(true) {
        eprintln!("note: listing truncated at 1000 entries; use a longer prefix");
    }
    Ok(EXIT_OK)
}

async fn cmd_push(ctx: &Ctx, run: &Run) -> Res<i32> {
    let local = Path::new(&run.pos[0]);
    let remote = push_remote(run)?;
    let meta = match std::fs::metadata(local) {
        Ok(m) if m.is_file() => m,
        _ => return usage_err(format!("{} is not a readable file", local.display())),
    };
    if meta.len() > MAX_PUSH_BYTES {
        return usage_err(format!(
            "{} is {} MiB; uploads are limited to 64 MiB. Put large files on Drive and use `open drive:<path>` instead",
            local.display(),
            meta.len() / (1024 * 1024)
        ));
    }
    let data = match std::fs::read(local) {
        Ok(d) => d,
        Err(e) => return usage_err(format!("cannot read {}: {e}", local.display())),
    };
    let local_sha = hex(&Sha256::digest(&data));
    let timeout = Duration::from_secs(120 + data.len() as u64 / (256 * 1024));
    let rb = ctx
        .builder(
            reqwest::Method::PUT,
            &format!("/files/{}", enc_path(&remote)),
        )
        .query(&[("root", "workspace")])
        .header("Content-Type", "application/octet-stream")
        .body(data)
        .timeout(timeout);
    let v = ctx.ok(rb).await?.json()?;
    if let Some(sha) = s(&v, "sha256") {
        if !sha.eq_ignore_ascii_case(&local_sha) {
            return fail(
                EXIT_JOB_FAILED,
                "upload verification failed: the VM reports a different sha256",
            );
        }
    }
    if ctx.json {
        ctx.print_json(&v);
    } else {
        println!("uploaded {remote} ({} bytes)", meta.len());
    }
    Ok(EXIT_OK)
}

async fn cmd_pull(ctx: &Ctx, run: &Run) -> Res<i32> {
    let root = run.vals.get("root").map_or("workspace", String::as_str);
    let remote = &run.pos[0];
    let dest = PathBuf::from(&run.pos[1]);
    let (size, sha) = download(
        ctx,
        &format!("/files/{}", enc_path(remote)),
        root,
        &dest,
        None,
        None,
    )
    .await?;
    if ctx.json {
        ctx.print_json(&json!({"path": dest, "size": size, "sha256": sha}));
    } else {
        println!("saved {} ({size} bytes)", dest.display());
    }
    Ok(EXIT_OK)
}

/// Streams `GET path?root=` to `<dest>.part`, verifies size (and sha256 when known), then
/// renames. Nothing is left at `dest` on any failure.
async fn download(
    ctx: &Ctx,
    path: &str,
    root: &str,
    dest: &Path,
    expect_size: Option<u64>,
    expect_sha: Option<&str>,
) -> Res<(u64, String)> {
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return usage_err(format!("cannot create {}: {e}", parent.display()));
        }
    }
    let mut part_name = dest.as_os_str().to_os_string();
    part_name.push(".part");
    let part = PathBuf::from(part_name);
    let rb = ctx
        .builder(reqwest::Method::GET, path)
        .query(&[("root", root)]);
    let resp = rb.send().await.map_err(|e| ctx.transport_fail(&e))?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let body = resp.bytes().await.unwrap_or_default();
        return Err(if (300..400).contains(&status) {
            Fail {
                code: EXIT_AUTH,
                msg: format!("unexpected redirect (HTTP {status}); not followed"),
            }
        } else {
            http_fail(status, &body)
        });
    }
    let declared = resp.content_length();
    let mut file = match tokio::fs::File::create(&part).await {
        Ok(f) => f,
        Err(e) => return usage_err(format!("cannot write {}: {e}", part.display())),
    };
    let cleanup = |part: &Path| {
        let _ = std::fs::remove_file(part);
    };
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut stream = resp.bytes_stream();
    loop {
        match tokio::time::timeout(Duration::from_secs(60), stream.next()).await {
            Err(_) => {
                cleanup(&part);
                return fail(EXIT_UNREACHABLE, "download stalled (no data for 60 s)");
            }
            Ok(None) => break,
            Ok(Some(Err(e))) => {
                cleanup(&part);
                return Err(ctx.transport_fail(&e));
            }
            Ok(Some(Ok(chunk))) => {
                hasher.update(&chunk);
                total += chunk.len() as u64;
                if let Err(e) = file.write_all(&chunk).await {
                    cleanup(&part);
                    return fail(
                        EXIT_JOB_FAILED,
                        format!("cannot write {}: {e}", part.display()),
                    );
                }
            }
        }
    }
    if let Err(e) = file.flush().await {
        cleanup(&part);
        return fail(
            EXIT_JOB_FAILED,
            format!("cannot write {}: {e}", part.display()),
        );
    }
    drop(file);
    let digest = hex(&hasher.finalize());
    let bad_len = declared.is_some_and(|d| d != total);
    let bad_size = expect_size.is_some_and(|d| d != total);
    let bad_sha = expect_sha.is_some_and(|d| !d.eq_ignore_ascii_case(&digest));
    if bad_len || bad_size || bad_sha {
        cleanup(&part);
        return fail(
            EXIT_JOB_FAILED,
            format!(
                "download verification failed ({}); {} was not created",
                if bad_sha {
                    "sha256 mismatch"
                } else {
                    "size mismatch"
                },
                dest.display()
            ),
        );
    }
    if let Err(e) = std::fs::rename(&part, dest) {
        cleanup(&part);
        return fail(
            EXIT_JOB_FAILED,
            format!("cannot move the download to {}: {e}", dest.display()),
        );
    }
    Ok((total, digest))
}

// ---------------------------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------------------------

struct JobSpec {
    kind: &'static str,
    params: Value,
    /// Local path for the artifact (preview/render/export).
    out: Option<PathBuf>,
}

fn read_text_file(path: &str, what: &str) -> Res<String> {
    let meta = std::fs::metadata(path)
        .or_else(|e| usage_err(format!("cannot read {what} {path}: {e}")))?;
    if meta.len() as usize > MAX_CODE_BYTES {
        return usage_err(format!("{what} {path} is larger than 4 MiB"));
    }
    std::fs::read_to_string(path).or_else(|e| usage_err(format!("cannot read {what} {path}: {e}")))
}

fn build_job(ctx: &Ctx, run: &Run) -> Res<JobSpec> {
    let v = &run.vals;
    let mut params = Map::new();
    if let Some(r) = v.get("res") {
        params.insert("res".into(), json!(parse_res(r)?));
    }
    if let Some(n) = v.get("samples") {
        params.insert(
            "samples".into(),
            json!(n.trim().parse::<u64>().unwrap_or(0)),
        );
    }
    let mut out = None;
    let kind = match run.cmd.as_str() {
        "exec" => {
            let code = if let Some(f) = v.get("file") {
                read_text_file(f, "script")?
            } else if run.pos[0] == "-" {
                let text = (ctx.env.read_stdin)()
                    .or_else(|e| usage_err(format!("cannot read stdin: {e}")))?;
                if text.len() > MAX_CODE_BYTES {
                    return usage_err("script is larger than 4 MiB");
                }
                text
            } else {
                run.pos[0].clone()
            };
            if code.trim().is_empty() {
                return usage_err("the script is empty");
            }
            params.insert("code".into(), json!(code));
            if let Some(a) = v.get("args") {
                params.insert("args".into(), parse_exec_args(a)?);
            }
            "exec"
        }
        "preview" => {
            out = Some(PathBuf::from(require_out(run)?));
            "preview"
        }
        "render" => {
            out = Some(PathBuf::from(require_out(run)?));
            if let Some(f) = v.get("frame") {
                params.insert("frame".into(), json!(f.trim().parse::<i64>().unwrap_or(0)));
            }
            if let Some(p) = v.get("pre-file") {
                params.insert("pre_code".into(), json!(read_text_file(p, "pre-file")?));
            }
            params.insert(
                "engine".into(),
                json!(v.get("engine").map_or("cycles", String::as_str)),
            );
            "render"
        }
        "export" => {
            let o = require_out(run)?;
            params.insert("format".into(), json!(export_format(&o)?));
            if run.bools.contains("selected") {
                params.insert("selected".into(), json!(true));
            }
            out = Some(PathBuf::from(o));
            "export"
        }
        "reset" => {
            if run.bools.contains("empty") {
                params.insert("empty".into(), json!(true));
            }
            "reset"
        }
        "save" => {
            params.insert("target".into(), json!(run.pos[0]));
            "save"
        }
        "open" => {
            params.insert("source".into(), json!(run.pos[0]));
            "open"
        }
        "batch" => {
            params.insert("blend".into(), json!(v["blend"]));
            params.insert("out".into(), json!(v["out"]));
            params.insert("frames".into(), json!(v["frames"]));
            if run.bools.contains("trust-blend-scripts") {
                params.insert("trust_blend_scripts".into(), json!(true));
            }
            "batch"
        }
        other => return usage_err(format!("unhandled command `{other}`")),
    };
    Ok(JobSpec {
        kind,
        params: Value::Object(params),
        out,
    })
}

async fn cmd_submit_job(ctx: &Ctx, run: &Run) -> Res<i32> {
    let spec = build_job(ctx, run)?;
    let wait = run.wait.unwrap_or(ctx.env.timing.default_job_wait);
    let t = &ctx.env.timing;
    let post_wait = t.post_wait_secs.min(wait);
    let mut body = json!({
        "type": spec.kind,
        "params": spec.params,
        "wait_secs": post_wait,
        // One id per invocation; retries reuse it so the worker de-duplicates.
        "client_request_id": uuid::Uuid::new_v4().to_string(),
    });
    if let Some(secs) = run.timeout {
        body["timeout_secs"] = json!(secs);
    }
    let timeout = Duration::from_secs(post_wait + t.request_slack);
    ctx.set_pending_submit(Some(body.clone()));
    let mut tries = 0;
    // A 502/504 means the gateway lost the worker, possibly after the job was accepted (the VM
    // went away during the first long-poll). Re-send (the worker de-duplicates on
    // `client_request_id`); if the worker stays gone the job is lost (exit 8), as when
    // following it with `GET /jobs`.
    let mut saw_gateway_error = false;
    let resp = loop {
        tries += 1;
        let r = match ctx.send(ctx.post("/jobs", &body, timeout)).await {
            Ok(r) => r,
            Err(f) if f.code == EXIT_UNREACHABLE && f.msg.contains("timed out") && tries < 3 => {
                continue
            }
            Err(f) => {
                ctx.set_pending_submit(None);
                return Err(f);
            }
        };
        let gateway_error = is_worker_unreachable(r.status, &r.body);
        if gateway_error && tries < 4 {
            saw_gateway_error = true;
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        if gateway_error || (saw_gateway_error && is_service_down(r.status, &r.body)) {
            ctx.set_pending_submit(None);
            let f = http_fail(r.status, &r.body);
            return fail(
                EXIT_LOST,
                format!(
                    "{}; the Blender VM became unreachable while the job was submitted, so it \
                     may be lost (check `status`; then `start` and `restore latest` if needed)",
                    f.msg
                ),
            );
        }
        break r;
    };
    if !(200..300).contains(&resp.status) {
        ctx.set_pending_submit(None);
        return Err(http_fail(resp.status, &resp.body));
    }
    let job = resp.json()?;
    drive_job_to_end(ctx, job, wait, spec.out.as_deref()).await
}

async fn cmd_job(ctx: &Ctx, run: &Run) -> Res<i32> {
    let id = &run.pos[0];
    let wait = run.wait.unwrap_or(ctx.env.timing.default_job_wait);
    let first = poll_job(ctx, id, 0).await?;
    let out = run.vals.get("o").map(PathBuf::from);
    drive_job_to_end(ctx, first, wait, out.as_deref()).await
}

fn is_terminal(status: &str) -> bool {
    matches!(
        status,
        "succeeded" | "failed" | "cancelled" | "timed_out" | "lost"
    )
}

/// `GET /jobs/:id?wait_secs=N` with a few retries on a flaky tunnel.
async fn poll_job(ctx: &Ctx, id: &str, wait_secs: u64) -> Res<Value> {
    let t = &ctx.env.timing;
    let timeout = Duration::from_secs(wait_secs + t.request_slack);
    let path = format!("/jobs/{}", enc_seg(id));
    let mut tries = 0;
    loop {
        tries += 1;
        let rb = ctx
            .get(&path, timeout)
            .query(&[("wait_secs", wait_secs.to_string())]);
        let r = ctx.send(rb).await?;
        if (200..300).contains(&r.status) {
            return r.json();
        }
        let f = http_fail(r.status, &r.body);
        let transient = r.status == 502 || r.status == 504;
        if transient && tries < 4 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        if r.status == 404 {
            return fail(
                EXIT_LOST,
                format!("job {id} not found (the VM was replaced or the job expired)"),
            );
        }
        if transient {
            return fail(EXIT_LOST, format!("{}; the job may be lost", f.msg));
        }
        return Err(f);
    }
}

fn progress_text(job: &Value) -> Option<String> {
    let p = job.get("progress")?;
    if let Some(t) = s(p, "text").filter(|t| !t.is_empty()) {
        return Some(t.to_string());
    }
    let phase = s(p, "phase")?;
    match (
        p.get("current").and_then(Value::as_u64),
        p.get("total").and_then(Value::as_u64),
    ) {
        (Some(c), Some(t)) => Some(format!("{phase} {c}/{t}")),
        _ => Some(phase.to_string()),
    }
}

/// Follows a job (long-poll) until it ends, the `wait` budget runs out (exit 75) or it is
/// lost (exit 8), then reports it.
async fn drive_job_to_end(ctx: &Ctx, first: Value, wait: u64, out: Option<&Path>) -> Res<i32> {
    let id = match s(&first, "job_id") {
        Some(i) => i.to_string(),
        None => return fail(EXIT_JOB_FAILED, "the gateway answered without a job_id"),
    };
    eprintln!("job {id}");
    ctx.set_active(Some(id.clone()));
    ctx.set_pending_submit(None);
    let instance = s(&first, "instance_id").map(str::to_string);
    let started = Instant::now();
    let budget = Duration::from_secs(wait);
    let mut job = first;
    let mut last_progress = String::new();
    let outcome = loop {
        if let Some(p) = progress_text(&job) {
            if p != last_progress {
                print_progress(&p);
                last_progress = p;
            }
        }
        let status = s(&job, "status").unwrap_or("").to_string();
        if is_terminal(&status) {
            break Ok(job);
        }
        let elapsed = started.elapsed();
        if elapsed >= budget {
            // Machine-readable on stdout so a caller can reconnect.
            println!("{id}");
            eprintln!("job {id} is still {status}; reconnect with `colab-blender job {id}`");
            ctx.set_active(None);
            return Ok(EXIT_STILL_RUNNING);
        }
        let remaining = (budget - elapsed).as_secs().max(1);
        let w = ctx.env.timing.poll_wait_secs.min(remaining);
        let t0 = Instant::now();
        let next = match poll_job(ctx, &id, w).await {
            Ok(v) => v,
            Err(f) => break Err(f),
        };
        if let (Some(a), Some(b)) = (instance.as_deref(), s(&next, "instance_id")) {
            if a != b {
                break fail(
                    EXIT_LOST,
                    format!("the VM instance changed ({a} -> {b}); job {id} is lost"),
                );
            }
        }
        job = next;
        let min_gap = ctx.env.timing.min_poll_gap;
        if t0.elapsed() < min_gap && !is_terminal(s(&job, "status").unwrap_or("")) {
            tokio::time::sleep(min_gap).await;
        }
    };
    ctx.set_active(None);
    finish_job(ctx, outcome?, out).await
}

fn job_error_exit(code: &str) -> i32 {
    match code {
        "drive_not_mounted" | "drive_io_error" | "drive_sync_timeout" => EXIT_DRIVE,
        "lost" | "daemon_restarting" => EXIT_LOST,
        "engine_unavailable" | "format_unsupported" | "frames_invalid" | "invalid_request" => {
            EXIT_USAGE
        }
        _ => EXIT_JOB_FAILED,
    }
}

async fn finish_job(ctx: &Ctx, mut job: Value, out: Option<&Path>) -> Res<i32> {
    let status = s(&job, "status").unwrap_or("").to_string();
    // The job's own stdout/stderr go to our stderr, verbatim.
    for key in ["stdout", "stderr"] {
        if let Some(t) = s(&job, key).filter(|t| !t.is_empty()) {
            eprint!("{t}");
            if !t.ends_with('\n') {
                eprintln!();
            }
        }
    }
    if job.get("output_truncated").and_then(Value::as_bool) == Some(true) {
        eprintln!("note: job output was truncated");
    }
    let code = match status.as_str() {
        "succeeded" => EXIT_OK,
        "timed_out" => {
            eprintln!(
                "colab-blender: the job hit its server-side timeout; raise it with --timeout SECS or split the work"
            );
            EXIT_TIMED_OUT
        }
        "lost" => {
            eprintln!(
                "colab-blender: the job was lost (the VM or Blender restarted). Run `colab-blender start`, check `colab-blender scene`, then rerun the job"
            );
            EXIT_LOST
        }
        "cancelled" => {
            eprintln!("colab-blender: the job was cancelled");
            EXIT_JOB_FAILED
        }
        _ => {
            let e = job.get("error");
            let ecode = e.and_then(|e| s(e, "code")).unwrap_or("failed");
            let msg = e.and_then(|e| s(e, "message")).unwrap_or("");
            eprintln!("colab-blender: job failed: {ecode}: {msg}");
            if let Some(tb) = e.and_then(|e| s(e, "traceback")).filter(|t| !t.is_empty()) {
                eprintln!("{tb}");
            }
            job_error_exit(ecode)
        }
    };
    if code != EXIT_OK {
        if ctx.json {
            ctx.print_json(&job);
        }
        return Ok(code);
    }
    if let Some(art) = job.get("artifact").filter(|a| a.is_object()).cloned() {
        if let (Some(dest), Some(path)) = (out, s(&art, "path")) {
            let root = s(&art, "root").unwrap_or("workspace");
            let (size, sha) = download(
                ctx,
                &format!("/files/{}", enc_path(path)),
                root,
                dest,
                art.get("size").and_then(Value::as_u64),
                s(&art, "sha256"),
            )
            .await?;
            job["saved_to"] = json!(dest);
            if !ctx.json {
                println!("saved {} ({size} bytes, sha256 {sha})", dest.display());
            }
        } else if !ctx.json {
            if let Some(p) = s(&art, "path") {
                println!("artifact: {p} (fetch with: colab-blender pull {p} <local>)");
            }
        }
    } else if !ctx.json {
        print_result(&job);
    }
    if ctx.json {
        ctx.print_json(&job);
    }
    Ok(EXIT_OK)
}

fn print_result(job: &Value) {
    let Some(res) = job.get("result").filter(|r| !r.is_null()) else {
        return;
    };
    let shown = res.get("value").unwrap_or(res);
    match shown {
        Value::String(t) => println!("{t}"),
        Value::Null => {}
        Value::Object(m) if m.is_empty() => {}
        other => println!("{}", serde_json::to_string(other).unwrap_or_default()),
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
#[path = "../tests/blender_cli_support/mock.rs"]
mod mock;

#[cfg(test)]
mod tests {
    use super::*;
    use mock::{Mock, Reply};

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "colab-blender-cli-{tag}-{}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct TestEnv {
        env: Env,
        cancel: Arc<Notify>,
        _dir: TempDir,
    }

    fn test_env(tag: &str, vars: &[(&str, &str)], tty: bool, yes: bool) -> TestEnv {
        let dir = TempDir::new(tag);
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let cancel = Arc::new(Notify::new());
        let env = Env {
            getenv: Arc::new(move |k| map.get(k).cloned()),
            config_dir: dir.0.clone(),
            stdin_is_tty: tty,
            confirm: Arc::new(move |_| yes),
            read_stdin: Arc::new(|| Ok("print('from stdin')".to_string())),
            cancel: cancel.clone(),
            install_ctrl_c: false,
            timing: Timing {
                post_wait_secs: 55,
                poll_wait_secs: 25,
                stop_timeout: Duration::from_millis(400),
                start_poll: Duration::from_millis(10),
                min_poll_gap: Duration::from_millis(10),
                connect_timeout: Duration::from_secs(2),
                cancel_timeout: Duration::from_secs(2),
                request_slack: 30,
                default_job_wait: 100,
                default_start_wait: 20,
            },
        };
        TestEnv {
            env,
            cancel,
            _dir: dir,
        }
    }

    fn parsed_run(args: &[&str]) -> Run {
        match parse_args(&argv(args)).ok().unwrap() {
            Parsed::Run(r) => r,
            Parsed::Help(_) | Parsed::Version => unreachable!(),
        }
    }

    fn running_job(id: &str) -> Value {
        json!({"job_id": id, "instance_id": "i-1", "type": "exec", "status": "running"})
    }

    fn run_cli(t: &TestEnv, m: &Mock, args: &[&str]) -> i32 {
        let mut a = argv(args);
        a.push("--url".into());
        a.push(m.url());
        run_with_env(a, t.env.clone())
    }

    #[test]
    fn dispatch_detects_shim_and_subcommand() {
        let a = argv(&["status"]);
        assert_eq!(
            dispatch_args(Some("/usr/bin/colab-blender"), None, &a),
            Some(a.clone())
        );
        assert_eq!(
            dispatch_args(Some("C:\\x\\colab-blender.exe"), None, &a),
            Some(a.clone())
        );
        assert_eq!(
            dispatch_args(Some("colab-dashboard"), Some("/tmp/x/COLAB-BLENDER"), &a),
            Some(a.clone())
        );
        assert_eq!(
            dispatch_args(Some("colab-dashboard"), None, &argv(&["blender", "status"])),
            Some(a)
        );
        assert_eq!(
            dispatch_args(Some("colab-dashboard"), None, &argv(&["--mcp"])),
            None
        );
        assert_eq!(dispatch_args(Some("colab-dashboard"), None, &[]), None);
    }

    #[test]
    fn parser_rejects_bad_usage() {
        for bad in [
            argv(&[]),
            argv(&["nope"]),
            argv(&["status", "--mcp"]),
            argv(&["status", "--api-key", "x"]),
            argv(&["exec", "x", "--mcp"]),
            argv(&[
                "batch",
                "--blend",
                "drive:a.blend",
                "--out",
                "drive:o",
                "--frames",
                "1-",
            ]),
            argv(&["start", "--gpu", "V100"]),
            argv(&["preview"]),
            argv(&["export", "-o", "m.gltf"]),
            argv(&["exec"]),
            argv(&["exec", "a", "--file", "b"]),
            argv(&["render", "-o", "a.png", "--res", "10x10"]),
            argv(&["push", "a", ".hidden"]),
            argv(&["pull", "../x", "y"]),
            argv(&["job", "a/b"]),
            argv(&["status", "--wait", "x"]),
            argv(&["restore", "../../etc/passwd"]),
        ] {
            let e = parse_args(&bad).err();
            assert_eq!(e.map(|f| f.code), Some(EXIT_USAGE), "{bad:?}");
        }
        assert!(parse_args(&argv(&["export", "-o", "m.obj.zip", "--selected"])).is_ok());
        assert!(parse_args(&argv(&["--json", "status", "--url=http://127.0.0.1:1"])).is_ok());
    }

    /// `push`, `pull` and `ls` take plain paths under a `--root`; a `drive:` prefix there would be a
    /// literal folder name (push would report success for a file that never reaches Drive).
    #[test]
    fn file_commands_refuse_a_drive_prefix_and_say_what_to_use() {
        for (bad, hint) in [
            (argv(&["push", "a.blend", "drive:p/a.blend"]), "save drive:"),
            (argv(&["pull", "drive:p/a.png", "a.png"]), "--root drive"),
            (argv(&["ls", "drive:p"]), "--root drive"),
            (argv(&["ls", "drive:p", "--root", "drive"]), "--root drive"),
        ] {
            let f = parse_args(&bad)
                .err()
                .unwrap_or_else(|| panic!("{bad:?} was accepted"));
            assert_eq!(f.code, EXIT_USAGE, "{bad:?}");
            assert!(f.msg.contains(hint), "{bad:?}: {}", f.msg);
        }
        assert!(parse_args(&argv(&["pull", "p/a.png", "a.png", "--root", "drive"])).is_ok());
        assert!(parse_args(&argv(&["ls", "p", "--root", "drive"])).is_ok());
        assert!(parse_args(&argv(&["push", "a.blend", "p/a.blend"])).is_ok());
        // A file that is merely named like the prefix word is still a plain path.
        assert!(parse_args(&argv(&["pull", "drive/a.png", "a.png"])).is_ok());
    }

    #[test]
    fn frames_spec_validation() {
        assert_eq!(validate_frames("1-60,70").unwrap(), 61);
        for bad in ["1;rm", "-1", "1..2", "1 - 2", "", "1-", "5-3", "1-10001"] {
            assert!(validate_frames(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn key_precedence_and_loopback_rule() {
        let t = test_env("key", &[], false, false);
        let key_path = t.env.config_dir.join(crate::config::BLENDER_API_KEY_FILE);
        // No key anywhere -> 3.
        let e = resolve_connection(&parsed_run(&["status"]), &t.env)
            .err()
            .unwrap();
        assert_eq!(e.code, EXIT_AUTH);
        // File key on a loopback URL works; non-loopback never reads the file.
        std::fs::write(&key_path, "file-key\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let c = resolve_connection(
            &parsed_run(&["status", "--url", "http://localhost:9"]),
            &t.env,
        )
        .ok()
        .unwrap();
        assert_eq!(c.key, "file-key");
        assert_eq!(c.base, "http://localhost:9");
        for url in ["http://example.invalid", "https://127.0.0.1:9"] {
            let e = resolve_connection(&parsed_run(&["status", "--url", url]), &t.env)
                .err()
                .unwrap();
            assert_eq!(e.code, EXIT_AUTH, "{url}");
        }
        // Env wins and may go to any URL.
        let t2 = test_env("key2", &[(KEY_ENV, "env-key")], false, false);
        let c = resolve_connection(
            &parsed_run(&["status", "--url", "http://example.invalid"]),
            &t2.env,
        )
        .ok()
        .unwrap();
        assert_eq!(c.key, "env-key");
        let c = resolve_connection(
            &parsed_run(&["status", "--api-key-file", key_path.to_str().unwrap()]),
            &t2.env,
        )
        .ok()
        .unwrap();
        assert_eq!(c.key, "env-key");
    }

    #[cfg(unix)]
    #[test]
    fn key_file_with_loose_mode_is_rejected() {
        use std::os::unix::fs::PermissionsExt;
        let t = test_env("mode", &[], false, false);
        let p = t.env.config_dir.join("k");
        std::fs::write(&p, "k").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let run = parsed_run(&["status", "--api-key-file", p.to_str().unwrap()]);
        assert_eq!(
            resolve_connection(&run, &t.env).err().unwrap().code,
            EXIT_AUTH
        );
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(resolve_connection(&run, &t.env).is_ok());
    }

    #[test]
    fn port_comes_from_config_json_read_only() {
        let t = test_env("port", &[(KEY_ENV, "k")], false, false);
        std::fs::write(
            t.env.config_dir.join("config.json"),
            r#"{"api_port": 9123}"#,
        )
        .unwrap();
        let run = parsed_run(&["status"]);
        assert_eq!(
            resolve_connection(&run, &t.env).ok().unwrap().base,
            "http://127.0.0.1:9123"
        );
        std::fs::write(t.env.config_dir.join("config.json"), "not json").unwrap();
        assert_eq!(
            resolve_connection(&run, &t.env).ok().unwrap().base,
            "http://127.0.0.1:8765"
        );
        // Garbage config is left untouched (no quarantine file, nothing created).
        let names: Vec<_> = std::fs::read_dir(&t.env.config_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1);
    }

    #[test]
    fn exec_happy_path_sends_json_content_type_and_bearer() {
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![Reply::Json(
                200,
                json!({"job_id":"j1","instance_id":"i-1","status":"succeeded","result":{"value":"hi"},"stdout":"out\n"}),
            )],
        );
        let t = test_env("exec", &[(KEY_ENV, "secret-key")], false, false);
        assert_eq!(
            run_cli(&t, &m, &["exec", "print(1)", "--args", r#"{"a":1}"#]),
            0
        );
        let recs = m.requests();
        let r = &recs[0];
        assert_eq!(r.headers.get("authorization").unwrap(), "Bearer secret-key");
        assert_eq!(r.headers.get("content-type").unwrap(), "application/json");
        let b: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(b["type"], "exec");
        assert_eq!(b["params"]["code"], "print(1)");
        assert_eq!(b["params"]["args"]["a"], 1);
        assert_eq!(b["wait_secs"], 55);
        assert!(b["client_request_id"].as_str().unwrap().len() >= 32);
    }

    #[test]
    fn exec_dash_reads_the_injected_stdin() {
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![Reply::Json(
                200,
                json!({"job_id":"j1","instance_id":"i","status":"succeeded"}),
            )],
        );
        let t = test_env("stdin", &[(KEY_ENV, "k")], false, false);
        assert_eq!(run_cli(&t, &m, &["exec", "-"]), 0);
        let b: Value = serde_json::from_slice(&m.requests()[0].body).unwrap();
        assert_eq!(b["params"]["code"], "print('from stdin')");
    }

    #[test]
    fn wait_exceeded_exits_75() {
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![Reply::Json(202, running_job("j9"))],
        );
        m.script(
            "GET /blender/v1/jobs/j9",
            vec![Reply::Json(200, running_job("j9"))],
        );
        let t = test_env("w75", &[(KEY_ENV, "k")], false, false);
        assert_eq!(
            run_cli(&t, &m, &["exec", "x", "--wait", "1"]),
            EXIT_STILL_RUNNING
        );
        assert!(m.requests().iter().any(|r| r.method == "GET"));
    }

    #[test]
    fn instance_change_or_404_is_exit_8() {
        let t = test_env("i8", &[(KEY_ENV, "k")], false, false);
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![Reply::Json(202, running_job("j"))],
        );
        m.script(
            "GET /blender/v1/jobs/j",
            vec![Reply::Json(
                200,
                json!({"job_id":"j","instance_id":"i-2","status":"running"}),
            )],
        );
        assert_eq!(run_cli(&t, &m, &["exec", "x"]), EXIT_LOST);

        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![Reply::Json(202, running_job("j"))],
        );
        m.script(
            "GET /blender/v1/jobs/j",
            vec![Reply::Json(
                404,
                json!({"error":{"code":"job_not_found","message":"x","retryable":false}}),
            )],
        );
        assert_eq!(run_cli(&t, &m, &["exec", "x"]), EXIT_LOST);
    }

    fn upstream_unreachable() -> Value {
        json!({"error":{"code":"upstream_unreachable","message":"The Blender worker is unreachable.","retryable":true}})
    }

    #[test]
    fn vm_lost_during_the_first_long_poll_is_exit_8() {
        // Live WP-F step 8: the VM was stopped while `POST /jobs` was still long-polling, so the
        // gateway answered 502 (and keeps answering 502 until the watchdog notices).
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![Reply::Json(502, upstream_unreachable())],
        );
        let t = test_env("post502", &[(KEY_ENV, "k")], false, false);
        assert_eq!(run_cli(&t, &m, &["render", "-o", "x.png"]), EXIT_LOST);
        let posts: Vec<Value> = m
            .requests()
            .iter()
            .filter(|r| r.method == "POST")
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        assert!(
            posts.len() > 1,
            "a 502 is retried before giving up: {posts:?}"
        );
        assert!(posts
            .iter()
            .all(|p| p["client_request_id"] == posts[0]["client_request_id"]));

        // Once the watchdog has noticed, the retry sees 503 service_not_running: still lost.
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![
                Reply::Json(502, upstream_unreachable()),
                Reply::Json(
                    503,
                    json!({"error":{"code":"service_not_running","message":"x","retryable":true}}),
                ),
            ],
        );
        assert_eq!(run_cli(&t, &m, &["exec", "x"]), EXIT_LOST);
    }

    #[test]
    fn a_transient_502_on_submit_is_retried_with_the_same_request_id() {
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![
                Reply::Json(502, upstream_unreachable()),
                Reply::Json(
                    200,
                    json!({"job_id":"j2","instance_id":"i-1","status":"succeeded","result":{"value":1}}),
                ),
            ],
        );
        let t = test_env("post502ok", &[(KEY_ENV, "k")], false, false);
        assert_eq!(run_cli(&t, &m, &["exec", "x"]), EXIT_OK);
        let posts: Vec<Value> = m
            .requests()
            .iter()
            .filter(|r| r.method == "POST")
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0]["client_request_id"], posts[1]["client_request_id"]);
    }

    #[test]
    fn a_relayed_worker_503_after_a_502_is_not_a_lost_vm() {
        // The worker answered (busy), so it is still there: not ready (6), not lost (8).
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![
                Reply::Json(502, upstream_unreachable()),
                Reply::Json(
                    503,
                    json!({"error":{"code":"queue_full","message":"x","retryable":true}}),
                ),
            ],
        );
        let t = test_env("post502busy", &[(KEY_ENV, "k")], false, false);
        assert_eq!(run_cli(&t, &m, &["exec", "x"]), EXIT_NOT_READY);
    }

    #[test]
    fn a_503_on_the_first_submit_is_still_not_ready() {
        // Without a prior 502 nothing was lost: the service simply is not running (exit 6).
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![Reply::Json(
                503,
                json!({"error":{"code":"service_not_running","message":"x","retryable":true}}),
            )],
        );
        let t = test_env("post503", &[(KEY_ENV, "k")], false, false);
        assert_eq!(run_cli(&t, &m, &["exec", "x"]), EXIT_NOT_READY);
        assert_eq!(m.requests().len(), 1);
    }

    #[test]
    fn ctrl_c_deletes_the_active_job_and_exits_130() {
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![Reply::Json(202, running_job("jc"))],
        );
        m.script(
            "GET /blender/v1/jobs/jc",
            vec![Reply::Delay(
                2000,
                Box::new(Reply::Json(200, running_job("jc"))),
            )],
        );
        m.script(
            "DELETE /blender/v1/jobs/jc",
            vec![Reply::Json(
                202,
                json!({"job_id":"jc","status":"cancelling"}),
            )],
        );
        let t = test_env("c130", &[(KEY_ENV, "k")], false, false);
        let cancel = t.cancel.clone();
        let m2 = m.clone();
        std::thread::spawn(move || {
            // Fire once the poll is in flight.
            for _ in 0..300 {
                if m2.requests().iter().any(|r| r.method == "GET") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            cancel.notify_one();
        });
        assert_eq!(run_cli(&t, &m, &["exec", "x"]), EXIT_CANCELLED);
        assert!(m
            .requests()
            .iter()
            .any(|r| r.method == "DELETE" && r.path == "/blender/v1/jobs/jc"));
    }

    #[test]
    fn ctrl_c_during_the_first_long_poll_finds_and_cancels_the_job() {
        let m = Mock::start();
        // The first POST hangs (long-poll); the re-sent one answers at once with the same job.
        m.script(
            "POST /blender/v1/jobs",
            vec![
                Reply::Delay(10_000, Box::new(Reply::Json(202, running_job("jf")))),
                Reply::Json(202, running_job("jf")),
            ],
        );
        m.script(
            "DELETE /blender/v1/jobs/jf",
            vec![Reply::Json(
                202,
                json!({"job_id":"jf","status":"cancelling"}),
            )],
        );
        let t = test_env("c130post", &[(KEY_ENV, "k")], false, false);
        let cancel = t.cancel.clone();
        let m2 = m.clone();
        std::thread::spawn(move || {
            for _ in 0..300 {
                if m2.requests().iter().any(|r| r.method == "POST") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            cancel.notify_one();
        });
        let t0 = Instant::now();
        assert_eq!(run_cli(&t, &m, &["exec", "x"]), EXIT_CANCELLED);
        assert!(
            t0.elapsed() < Duration::from_secs(8),
            "must not wait for the long-poll"
        );
        let reqs = m.requests();
        let posts: Vec<Value> = reqs
            .iter()
            .filter(|r| r.method == "POST")
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        assert_eq!(posts.len(), 2, "{posts:?}");
        assert_eq!(posts[0]["client_request_id"], posts[1]["client_request_id"]);
        assert_eq!(posts[1]["wait_secs"], json!(0));
        assert!(reqs
            .iter()
            .any(|r| r.method == "DELETE" && r.path == "/blender/v1/jobs/jf"));
    }

    #[test]
    fn job_status_maps_to_exit_codes() {
        let t = test_env("jobcodes", &[(KEY_ENV, "k")], false, false);
        let cases = [
            (
                json!({"status":"failed","error":{"code":"bpy_error","message":"boom","traceback":"TB"}}),
                1,
            ),
            (
                json!({"status":"failed","error":{"code":"frames_missing","message":"x"}}),
                1,
            ),
            (
                json!({"status":"failed","error":{"code":"drive_io_error","message":"x"}}),
                7,
            ),
            (json!({"status":"timed_out"}), 4),
            (json!({"status":"lost"}), 8),
            (json!({"status":"cancelled"}), 1),
            (json!({"status":"succeeded"}), 0),
        ];
        for (extra, want) in cases {
            let m = Mock::start();
            let mut job = json!({"job_id":"j","instance_id":"i","type":"exec"});
            job.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            m.script("POST /blender/v1/jobs", vec![Reply::Json(200, job)]);
            assert_eq!(run_cli(&t, &m, &["exec", "x"]), want, "{extra}");
        }
    }

    #[test]
    fn http_errors_map_to_exit_codes() {
        let t = test_env("http", &[(KEY_ENV, "k")], false, false);
        let cases = [
            (400, "invalid_request", 2),
            (413, "payload_too_large", 2),
            (422, "engine_unavailable", 2),
            (401, "unauthorized", 3),
            (403, "host_forbidden", 3),
            (503, "service_not_running", 6),
            (503, "service_starting", 6),
            (412, "drive_not_mounted", 7),
            (500, "drive_io_error", 7),
            (504, "drive_sync_timeout", 7),
            (404, "job_not_found", 8),
        ];
        for (status, code, want) in cases {
            let m = Mock::start();
            m.script(
                "POST /blender/v1/jobs",
                vec![Reply::Json(
                    status,
                    json!({"error":{"code":code,"message":"m","retryable":false}}),
                )],
            );
            assert_eq!(run_cli(&t, &m, &["exec", "x"]), want, "{code}");
        }

        // A start the gateway refused before it began (409 start_failed) is exit 6, not 1.
        let m = Mock::start();
        m.script(
            "POST /blender/v1/start",
            vec![Reply::Json(
                409,
                json!({"error":{"code":"start_failed","message":"Blender model not allowed: x","retryable":false},
                       "error_code":"BLENDER_MODEL_NOT_ALLOWED"}),
            )],
        );
        assert_eq!(run_cli(&t, &m, &["start"]), EXIT_NOT_READY);
    }

    #[test]
    fn a_refused_start_prints_the_reason_and_error_code() {
        let body = json!({"error":{"code":"start_failed","message":"Blender GPU mismatch: the live session runs on T4 but L4 was requested.","retryable":false},
                          "error_code":"BLENDER_GPU_MISMATCH"});
        let f = start_refusal(409, body.to_string().as_bytes(), Some("L4"));
        assert_eq!(f.code, EXIT_NOT_READY);
        // The first line is the stable part (reason and code) ...
        assert_eq!(
            f.msg.lines().next().unwrap(),
            "start failed: Blender GPU mismatch: the live session runs on T4 but L4 was requested. [BLENDER_GPU_MISMATCH]"
        );
        // ... followed by how to proceed, with the GPU the user asked for.
        let rest: Vec<&str> = f.msg.lines().skip(1).collect();
        assert!(rest[0].contains("Nothing was changed"), "{}", f.msg);
        let steps = rest.join("\n");
        for needle in [
            "colab-blender start        (without --gpu)",
            "colab-blender stop",
            "colab-blender start --gpu L4",
            "colab-blender restore latest",
        ] {
            assert!(steps.contains(needle), "missing `{needle}` in:\n{}", f.msg);
        }
        let stop_at = steps.find("colab-blender stop").unwrap();
        let start_at = steps.find("colab-blender start --gpu L4").unwrap();
        let restore_at = steps.find("colab-blender restore latest").unwrap();
        assert!(stop_at < start_at && start_at < restore_at, "{steps}");
        assert!(f.msg.lines().all(|l| l.chars().count() <= 110), "{}", f.msg);

        // Other start failures get a next step too, never a bare message.
        for (code, needle) in [
            ("BLENDER_MODEL_NOT_ALLOWED", "built-in Blender builds"),
            ("DRIVE_NOT_MOUNTED", "approve the Drive mount"),
            ("WORKER_TOKEN_DELIVERY_FAILED", "run `colab-blender start` again"),
            ("AUTH_REQUIRED", "Reconnect your Google account"),
            ("SOMETHING_NEW", "Logs page"),
        ] {
            let f = start_failure(&json!({"error_message": "m", "error_code": code}), None);
            assert_eq!(f.code, EXIT_NOT_READY);
            assert_eq!(f.msg.lines().next().unwrap(), format!("start failed: m [{code}]"));
            assert!(f.msg.contains(needle), "{code}: {}", f.msg);
        }
        let f = start_failure(&json!({}), None);
        assert!(f.msg.starts_with("start failed: the service stopped\n"), "{}", f.msg);

        // Other refusals keep the generic mapping.
        let f = start_refusal(
            401,
            br#"{"error":{"code":"unauthorized","message":"no"}}"#,
            None,
        );
        assert_eq!(f.code, EXIT_AUTH);
    }

    #[test]
    fn help_fits_80_columns_and_covers_every_command() {
        let all = usage();
        for line in all.lines() {
            assert!(
                line.chars().count() <= HELP_WIDTH,
                "usage line is {} columns: {line}",
                line.chars().count()
            );
        }
        let commands = [
            "status", "start", "stop", "restore", "exec", "preview", "render", "export", "scene",
            "reset", "save", "open", "push", "pull", "ls", "batch", "job", "cancel", "flush",
        ];
        for cmd in commands {
            assert!(cmd_spec(cmd).is_some(), "{cmd}");
            assert!(
                all.lines().any(|l| l.trim_start().starts_with(cmd) || l.contains(&format!("  {cmd} "))),
                "`{cmd}` missing from the usage"
            );
            let help = command_help(cmd).unwrap_or_else(|| panic!("no help for `{cmd}`"));
            assert!(
                help.starts_with(&format!("Usage: colab-blender {cmd}")),
                "{help}"
            );
            for line in help.lines() {
                assert!(line.chars().count() <= HELP_WIDTH, "{cmd}: {line}");
            }
            // Every option the parser accepts for the command is documented in its help.
            let spec = cmd_spec(cmd).unwrap();
            for opt in spec.values.iter().chain(spec.bools) {
                let flag = if opt.len() == 1 {
                    format!("-{opt}")
                } else {
                    format!("--{opt}")
                };
                assert!(help.contains(&flag), "`{cmd}` help does not mention {flag}");
            }
        }
        assert_eq!(command_help("nope"), None);
        // Every exit code of the table is in the usage.
        for code in [
            EXIT_OK, EXIT_JOB_FAILED, EXIT_USAGE, EXIT_AUTH, EXIT_TIMED_OUT, EXIT_UNREACHABLE,
            EXIT_NOT_READY, EXIT_DRIVE, EXIT_LOST, EXIT_STILL_RUNNING, EXIT_CANCELLED,
        ] {
            let needle = format!("{code} ");
            assert!(
                all.lines().any(|l| l.trim_start().starts_with(&needle) || l.contains(&format!(" {needle}"))),
                "exit code {code} missing from the usage"
            );
        }
    }

    #[test]
    fn help_and_version_forms_parse() {
        let help_for = |args: &[&str]| match parse_args(&argv(args)) {
            Ok(Parsed::Help(topic)) => topic,
            _ => panic!("{args:?} is not help"),
        };
        assert_eq!(help_for(&["--help"]), None);
        assert_eq!(help_for(&["-h"]), None);
        assert_eq!(help_for(&["help"]), None);
        assert_eq!(help_for(&["help", "nope"]), None);
        assert_eq!(help_for(&["help", "render"]).as_deref(), Some("render"));
        assert_eq!(help_for(&["render", "--help"]).as_deref(), Some("render"));
        // Help wins before validation: `preview --help` must not complain about a missing -o.
        assert_eq!(help_for(&["preview", "-h"]).as_deref(), Some("preview"));
        assert_eq!(help_for(&["start", "--gpu", "T4", "--help"]).as_deref(), Some("start"));
        assert!(matches!(parse_args(&argv(&["--version"])), Ok(Parsed::Version)));
        assert!(matches!(parse_args(&argv(&["version"])), Ok(Parsed::Version)));
        // After a command `--version` is not a thing.
        assert_eq!(parse_args(&argv(&["status", "--version"])).err().unwrap().code, EXIT_USAGE);
        let e = parse_args(&argv(&["nope"])).err().unwrap();
        assert!(e.msg.contains("colab-blender --help"), "{}", e.msg);
    }

    #[test]
    fn progress_lines_fit_a_narrow_terminal_but_stay_whole_in_pipes() {
        let line = "starting mounting_drive 40% - /content/drive/MyDrive/colab-dashboard-cache/some/long/folder";
        // Not a terminal (agent, pipe, log file): never shortened.
        assert_eq!(fit_line(line, None), line);
        // Wide enough: untouched.
        assert_eq!(fit_line(line, Some(200)), line);
        // 40 columns: at most 39 characters, so the cursor never wraps, and the cut is marked.
        let cut = fit_line(line, Some(40));
        assert_eq!(cut.chars().count(), 39);
        assert!(cut.ends_with('…') && cut.starts_with("starting mounting_drive 40% - /content"), "{cut}");
        // Multi-byte text is cut on character boundaries.
        let tr = "starting provisioning_vm - Round 1/∞: trying T4 (16 GB VRAM)… ğüşiöç ĞÜŞİÖÇ";
        let cut = fit_line(tr, Some(30));
        assert_eq!(cut.chars().count(), 29);
        assert!(cut.ends_with('…'));
        // An absurdly small width still shows something useful.
        assert_eq!(fit_line(line, Some(3)).chars().count(), 20);
        assert_eq!(fit_line("short", Some(3)), "short");
    }

    #[test]
    fn gateway_errors_say_what_to_do_next() {
        let msg = |status: u16, code: &str| {
            let body = json!({"error":{"code":code,"message":"m"}});
            http_fail(status, body.to_string().as_bytes()).msg
        };
        for (status, code, needle) in [
            (503, "service_not_running", "Run `colab-blender start` first."),
            (503, "service_starting", "`colab-blender start` waits until it is ready"),
            (503, "service_stopping", "wait for `colab-blender status`"),
            (503, "daemon_restarting", "retry in a few seconds"),
            (429, "queue_full", "colab-blender cancel <id>"),
            (502, "upstream_unreachable", "colab-blender restore latest"),
            (404, "job_not_found", "the job is gone"),
            (412, "drive_not_mounted", "approve the Drive mount"),
            (504, "drive_sync_timeout", "colab-blender flush"),
            (404, "rescue_not_found", "colab-blender status"),
            (413, "payload_too_large", "64 MiB"),
            (401, "unauthorized", "COLAB_BLENDER_API_KEY"),
        ] {
            let m = msg(status, code);
            assert!(m.starts_with(&format!("{code} (HTTP {status}): m. ")), "{m}");
            assert!(m.contains(needle), "{code}: {m}");
            assert!(!m.contains(".."), "{m}");
        }
        // A message that already ends with a period is not given a second one.
        let body = json!({"error":{"code":"service_not_running","message":"Blender is sleeping."}});
        assert_eq!(
            http_fail(503, body.to_string().as_bytes()).msg,
            "service_not_running (HTTP 503): Blender is sleeping. Run `colab-blender start` first."
        );
        // Codes without a known next step are left alone.
        assert_eq!(msg(400, "frames_invalid"), "frames_invalid (HTTP 400): m");
    }

    /// A loopback TCP port that refuses connections for as long as the returned guard lives.
    #[cfg(unix)]
    fn reserved_refusing_port() -> (std::os::fd::OwnedFd, u16) {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        // SAFETY: plain socket/bind/getsockname on a fresh fd that `OwnedFd` closes; the
        // sockaddr_in is fully initialised and its size is passed along.
        unsafe {
            let raw = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
            assert!(raw >= 0, "socket() failed");
            let fd = OwnedFd::from_raw_fd(raw);
            let mut addr: libc::sockaddr_in = std::mem::zeroed();
            addr.sin_family = libc::AF_INET as libc::sa_family_t;
            addr.sin_addr.s_addr = u32::from(std::net::Ipv4Addr::LOCALHOST).to_be();
            let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            let p = &mut addr as *mut libc::sockaddr_in as *mut libc::sockaddr;
            assert_eq!(libc::bind(fd.as_raw_fd(), p, len), 0, "bind() failed");
            assert_eq!(libc::getsockname(fd.as_raw_fd(), p, &mut len), 0);
            (fd, u16::from_be(addr.sin_port))
        }
    }

    #[cfg(not(unix))]
    fn reserved_refusing_port() -> ((), u16) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        ((), l.local_addr().unwrap().port())
    }

    #[test]
    fn connect_refused_is_exit_5_and_redirect_is_not_followed() {
        let t = test_env("c5", &[(KEY_ENV, "k")], false, false);
        // A port that is bound but not listening: connects are refused, and no parallel test's
        // mock server can be handed the same port (a freed port could be, which made this test
        // reach a mock and exit 2 now and then).
        let (_reserved, port) = reserved_refusing_port();
        let code = run_with_env(
            argv(&["status", "--url", &format!("http://127.0.0.1:{port}")]),
            t.env.clone(),
        );
        assert_eq!(code, EXIT_UNREACHABLE);

        let target = Mock::start();
        target.script(
            "GET /blender/v1/status",
            vec![Reply::Json(200, json!({"status":"running"}))],
        );
        let m = Mock::start();
        m.script(
            "GET /blender/v1/status",
            vec![Reply::Raw {
                status: 302,
                body: vec![],
                headers: vec![(
                    "location".into(),
                    format!("{}/blender/v1/status", target.url()),
                )],
            }],
        );
        assert_eq!(run_cli(&t, &m, &["status"]), EXIT_AUTH);
        assert!(
            target.requests().is_empty(),
            "redirect must not be followed"
        );
    }

    #[test]
    fn api_version_mismatch_is_exit_3() {
        let m = Mock::start();
        m.script(
            "GET /blender/v1/status",
            vec![Reply::Json(
                200,
                json!({"api_version": 2, "status": "running"}),
            )],
        );
        let t = test_env("apiv", &[(KEY_ENV, "k")], false, false);
        assert_eq!(run_cli(&t, &m, &["status"]), EXIT_AUTH);
    }

    #[test]
    fn stop_non_tty_warns_and_forces_tty_asks() {
        let dirty = Reply::Json(
            409,
            json!({"error":{"code":"dirty_scene_unsaved","message":"dirty","retryable":false},
                   "dirty_scene": true, "drive_sync_state":"unverified"}),
        );
        let ok = Reply::Json(
            200,
            json!({"stopped":true,"rescue_path":"/r/x.blend","rescue_error":null}),
        );
        let stop_bodies = |m: &Mock| -> Vec<Value> {
            m.requests()
                .iter()
                .filter(|r| r.path == "/blender/v1/stop")
                .map(|r| serde_json::from_slice(&r.body).unwrap())
                .collect()
        };
        // Non-TTY: 409 -> retry with force.
        let m = Mock::start();
        m.script("POST /blender/v1/stop", vec![dirty.clone(), ok.clone()]);
        let t = test_env("stopn", &[(KEY_ENV, "k")], false, false);
        assert_eq!(run_cli(&t, &m, &["stop"]), 0);
        assert_eq!(
            stop_bodies(&m),
            vec![json!({"force":false}), json!({"force":true})]
        );
        // TTY + yes: same. TTY + no: aborted, no force call.
        let m = Mock::start();
        m.script("POST /blender/v1/stop", vec![dirty.clone(), ok.clone()]);
        let t = test_env("stopy", &[(KEY_ENV, "k")], true, true);
        assert_eq!(run_cli(&t, &m, &["stop"]), 0);
        assert_eq!(stop_bodies(&m).len(), 2);
        let m = Mock::start();
        m.script("POST /blender/v1/stop", vec![dirty, ok.clone()]);
        let t = test_env("stopno", &[(KEY_ENV, "k")], true, false);
        assert_eq!(run_cli(&t, &m, &["stop"]), EXIT_JOB_FAILED);
        assert_eq!(stop_bodies(&m).len(), 1);
        // --force sends force immediately.
        let m = Mock::start();
        m.script("POST /blender/v1/stop", vec![ok]);
        assert_eq!(run_cli(&t, &m, &["stop", "--force"]), 0);
        assert_eq!(stop_bodies(&m), vec![json!({"force":true})]);
    }

    #[test]
    fn stop_timeout_is_exit_75() {
        let m = Mock::start();
        m.script(
            "POST /blender/v1/stop",
            vec![Reply::Delay(
                3000,
                Box::new(Reply::Json(200, json!({"stopped":true}))),
            )],
        );
        let t = test_env("stop75", &[(KEY_ENV, "k")], false, false);
        assert_eq!(run_cli(&t, &m, &["stop"]), EXIT_STILL_RUNNING);
    }

    #[test]
    fn download_part_file_is_renamed_only_after_verification() {
        let body = b"PNGDATA".to_vec();
        let sha = hex(&Sha256::digest(&body));
        let job = |sha: &str| {
            json!({"job_id":"j","instance_id":"i","status":"succeeded","type":"preview",
              "artifact":{"path":"outputs/j.png","root":"workspace","size":7,"sha256":sha}})
        };
        let t = test_env("dl", &[(KEY_ENV, "k")], false, false);
        let out = t.env.config_dir.join("out.png");
        // Good sha: file appears, .part gone.
        let m = Mock::start();
        m.script("POST /blender/v1/jobs", vec![Reply::Json(200, job(&sha))]);
        m.script(
            "GET /blender/v1/files/outputs/j.png",
            vec![Reply::Raw {
                status: 200,
                body: body.clone(),
                headers: vec![],
            }],
        );
        assert_eq!(
            run_cli(&t, &m, &["preview", "-o", out.to_str().unwrap()]),
            0
        );
        assert_eq!(std::fs::read(&out).unwrap(), body);
        assert!(!t.env.config_dir.join("out.png.part").exists());
        let get = m
            .requests()
            .into_iter()
            .find(|r| r.method == "GET")
            .unwrap();
        assert_eq!(get.query, "root=workspace");
        // Bad sha: target never created, .part cleaned.
        let out2 = t.env.config_dir.join("bad.png");
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![Reply::Json(200, job(&"0".repeat(64)))],
        );
        m.script(
            "GET /blender/v1/files/outputs/j.png",
            vec![Reply::Raw {
                status: 200,
                body,
                headers: vec![],
            }],
        );
        assert_eq!(
            run_cli(&t, &m, &["preview", "-o", out2.to_str().unwrap()]),
            1
        );
        assert!(!out2.exists());
        assert!(!t.env.config_dir.join("bad.png.part").exists());
    }

    #[test]
    fn start_polls_until_running_and_failures_are_exit_6() {
        let t = test_env("start", &[(KEY_ENV, "k")], false, false);
        let m = Mock::start();
        m.script(
            "POST /blender/v1/start",
            vec![Reply::Json(
                202,
                json!({"api_version":1,"status":"starting","boot_stage":"x"}),
            )],
        );
        m.script(
            "GET /blender/v1/status",
            vec![
                Reply::Json(
                    200,
                    json!({"api_version":1,"status":"starting","boot_stage":"downloading"}),
                ),
                Reply::Json(
                    200,
                    json!({"api_version":1,"status":"running","gpu":"L4","blender_meta":{"restored_from":"autosave"}}),
                ),
            ],
        );
        assert_eq!(run_cli(&t, &m, &["start", "--gpu", "t4"]), 0);
        let b: Value = serde_json::from_slice(&m.requests()[0].body).unwrap();
        assert_eq!(b, json!({"gpu":"T4"}));

        let m = Mock::start();
        m.script(
            "POST /blender/v1/start",
            vec![Reply::Json(
                202,
                json!({"api_version":1,"status":"starting"}),
            )],
        );
        m.script(
            "GET /blender/v1/status",
            vec![Reply::Json(
                200,
                json!({"api_version":1,"status":"error","error_message":"Blender GPU mismatch: x","error_code":"BLENDER_GPU_MISMATCH"}),
            )],
        );
        assert_eq!(run_cli(&t, &m, &["start"]), EXIT_NOT_READY);
        // Never leaves starting within the budget -> 75.
        let m = Mock::start();
        m.script(
            "POST /blender/v1/start",
            vec![Reply::Json(
                202,
                json!({"api_version":1,"status":"starting"}),
            )],
        );
        m.script(
            "GET /blender/v1/status",
            vec![Reply::Json(
                200,
                json!({"api_version":1,"status":"starting"}),
            )],
        );
        assert_eq!(
            run_cli(&t, &m, &["start", "--wait", "0"]),
            EXIT_STILL_RUNNING
        );
    }
}
