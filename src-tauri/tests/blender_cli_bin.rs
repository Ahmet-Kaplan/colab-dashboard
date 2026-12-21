//! Integration tests for the Blender CLI through the real binary (`colab-dashboard blender ...`
//! and `colab-blender` via argv[0]) against a scripted mock gateway.
//! Spec: S3 (dispatch before --mcp, no config writes), S4 (key only to loopback, no redirects),
//! S5 (no --api-key, key file mode) and the exit-code table.

#[path = "blender_cli_support/mock.rs"]
mod mock;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use mock::{Mock, Reply};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_colab-dashboard");

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(tag: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!(
            "colab-blender-bin-{tag}-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let root = root.with_file_name(format!(
            "{}-{}",
            root.file_name().unwrap().to_string_lossy(),
            uuid_like()
        ));
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("xdg")).unwrap();
        Sandbox { root }
    }
    fn home(&self) -> PathBuf {
        self.root.join("home")
    }
    fn xdg(&self) -> PathBuf {
        self.root.join("xdg")
    }
    /// Mirrors `dirs::config_dir()` under the sandbox environment: macOS ignores
    /// XDG_CONFIG_HOME and uses `~/Library/Application Support`.
    fn config_dir(&self) -> PathBuf {
        #[cfg(target_os = "macos")]
        {
            self.home().join("Library").join("Application Support").join("colab-dashboard")
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.xdg().join("colab-dashboard")
        }
    }
    fn cmd(&self, key: Option<&str>) -> Command {
        let mut c = Command::new(BIN);
        c.env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.xdg())
            .env("APPDATA", self.xdg())
            .stdin(Stdio::null());
        if let Some(k) = key {
            c.env("COLAB_BLENDER_API_KEY", k);
        }
        c
    }
    /// Files created anywhere under the sandbox's HOME / XDG dirs.
    fn created_files(&self) -> Vec<PathBuf> {
        fn walk(p: &Path, out: &mut Vec<PathBuf>) {
            if let Ok(rd) = std::fs::read_dir(p) {
                for e in rd.flatten() {
                    out.push(e.path());
                    walk(&e.path(), out);
                }
            }
        }
        let mut v = Vec::new();
        walk(&self.home(), &mut v);
        walk(&self.xdg(), &mut v);
        v
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    format!(
        "{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn blender(sb: &Sandbox, m: &Mock, args: &[&str]) -> Output {
    let mut c = sb.cmd(Some("test-key"));
    c.arg("blender").args(args).args(["--url", &m.url()]);
    c.output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}
fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}
fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

fn job_ok(extra: Value) -> Value {
    let mut j = json!({"job_id":"jj","instance_id":"inst","status":"succeeded"});
    j.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    j
}

// ---- S3: dispatch, order of checks -------------------------------------------------------

#[test]
fn unreachable_gateway_is_exit_5() {
    let sb = Sandbox::new("e5");
    let url = format!("http://127.0.0.1:{}", free_port());
    let o = sb
        .cmd(Some("dummy"))
        .args(["blender", "status", "--url", &url])
        .output()
        .unwrap();
    assert_eq!(code(&o), 5, "{}", err(&o));
}

#[test]
fn missing_key_is_exit_3_and_creates_no_files() {
    let sb = Sandbox::new("nokey");
    let o = sb.cmd(None).args(["blender", "status"]).output().unwrap();
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(sb.created_files().is_empty(), "{:?}", sb.created_files());
}

#[test]
fn parse_errors_win_over_everything_and_mcp_is_never_served() {
    let sb = Sandbox::new("mcp");
    let t0 = Instant::now();
    let o = sb
        .cmd(None)
        .args(["blender", "exec", "x", "--mcp"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(out(&o).is_empty(), "no JSON-RPC on stdout: {}", out(&o));
    assert!(t0.elapsed() < Duration::from_secs(2));
    assert!(sb.created_files().is_empty());
    // --mcp first behaves the same inside the Blender branch.
    let o = sb
        .cmd(None)
        .args(["blender", "--mcp", "status"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 2);
    assert!(out(&o).is_empty());
}

#[test]
fn api_key_flag_does_not_exist() {
    let sb = Sandbox::new("apikey");
    let o = sb
        .cmd(None)
        .args(["blender", "status", "--api-key", "x"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 2);
}

#[cfg(unix)]
#[test]
fn key_file_with_group_or_world_access_is_exit_3() {
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::new("kmode");
    let m = Mock::start();
    m.script(
        "GET /blender/v1/status",
        vec![Reply::Json(
            200,
            json!({"api_version":1,"status":"sleeping"}),
        )],
    );
    let kf = sb.root.join("key");
    std::fs::write(&kf, "file-key\n").unwrap();
    std::fs::set_permissions(&kf, std::fs::Permissions::from_mode(0o644)).unwrap();
    let o = sb
        .cmd(None)
        .args(["blender", "status", "--url", &m.url()])
        .args(["--api-key-file", kf.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(m.requests().is_empty());
    std::fs::set_permissions(&kf, std::fs::Permissions::from_mode(0o600)).unwrap();
    let o = sb
        .cmd(None)
        .args(["blender", "status", "--url", &m.url()])
        .args(["--api-key-file", kf.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        m.requests()[0].headers.get("authorization").unwrap(),
        "Bearer file-key"
    );
}

#[cfg(unix)]
#[test]
fn stored_key_file_is_used_on_loopback_but_never_sent_elsewhere() {
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::new("s4");
    let dir = sb.config_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let kf = dir.join("blender_api_key");
    std::fs::write(&kf, "sk-colab-stored\n").unwrap();
    std::fs::set_permissions(&kf, std::fs::Permissions::from_mode(0o600)).unwrap();
    // Port comes from the (read-only) config.json.
    let m = Mock::start();
    m.script(
        "GET /blender/v1/status",
        vec![Reply::Json(
            200,
            json!({"api_version":1,"status":"sleeping"}),
        )],
    );
    std::fs::write(
        dir.join("config.json"),
        format!("{{\"api_port\": {}}}", m.port()),
    )
    .unwrap();
    let before = std::fs::read(dir.join("config.json")).unwrap();
    let o = sb.cmd(None).args(["blender", "status"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        m.requests()[0].headers.get("authorization").unwrap(),
        "Bearer sk-colab-stored"
    );
    assert_eq!(std::fs::read(dir.join("config.json")).unwrap(), before);
    // Non-loopback URL: no request, exit 3.
    let o = sb
        .cmd(None)
        .args(["blender", "status", "--url", "http://example.invalid"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(err(&o).contains("COLAB_BLENDER_API_KEY"));
}

#[test]
fn redirects_are_not_followed() {
    let sb = Sandbox::new("redir");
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
    let o = blender(&sb, &m, &["status"]);
    assert_eq!(code(&o), 3);
    assert!(target.requests().is_empty());
}

#[cfg(unix)]
#[test]
fn colab_blender_argv0_runs_the_cli() {
    use std::os::unix::process::CommandExt;
    let sb = Sandbox::new("argv0");
    let m = Mock::start();
    m.script(
        "GET /blender/v1/status",
        vec![Reply::Json(
            200,
            json!({"api_version":1,"status":"running","gpu":"NVIDIA L4","requested_gpu":"L4",
                   "blender_meta":{"blender_version":"5.2.0","cycles_device":"OPTIX","dirty_scene":false}}),
        )],
    );
    let o = sb
        .cmd(Some("k"))
        .arg0("colab-blender")
        .args(["status", "--url", &m.url()])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let s = out(&o);
    assert!(s.contains("status: running"), "{s}");
    assert!(s.contains("gpu: NVIDIA L4 (requested L4)"), "{s}");
    assert!(s.contains("blender=5.2.0"), "{s}");
    // --json prints a single JSON document.
    let o = sb
        .cmd(Some("k"))
        .arg0("colab-blender")
        .args(["status", "--json", "--url", &m.url()])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["status"], "running");
}

// ---- happy paths -------------------------------------------------------------------------

#[test]
fn exec_prints_result_and_forwards_job_output_to_stderr() {
    let sb = Sandbox::new("exec");
    let m = Mock::start();
    m.script(
        "POST /blender/v1/jobs",
        vec![Reply::Json(
            200,
            job_ok(json!({"result":{"value":{"n":3}},"stdout":"hello\n","stderr":"warn\n"})),
        )],
    );
    let o = blender(&sb, &m, &["exec", "print('hello')"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o).trim(), r#"{"n":3}"#);
    assert!(err(&o).contains("hello") && err(&o).contains("warn"));
    assert!(err(&o).contains("job jj"));
    // Failed job: exit 1 and traceback on stderr.
    m.script(
        "POST /blender/v1/jobs",
        vec![Reply::Json(
            200,
            job_ok(json!({"status":"failed","error":{"code":"bpy_error","message":"boom","traceback":"Traceback X"}})),
        )],
    );
    let o = blender(&sb, &m, &["exec", "1/0"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("Traceback X"));
}

#[test]
fn preview_render_export_download_artifacts() {
    let sb = Sandbox::new("art");
    let m = Mock::start();
    let data = b"\x89PNG-bytes".to_vec();
    let sha = {
        use sha2::{Digest, Sha256};
        Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    m.script(
        "POST /blender/v1/jobs",
        vec![Reply::Json(
            200,
            job_ok(json!({"artifact":{"path":"outputs/jj.png","root":"workspace","size":data.len(),"sha256":sha}})),
        )],
    );
    m.script(
        "GET /blender/v1/files/outputs/jj.png",
        vec![Reply::Raw {
            status: 200,
            body: data.clone(),
            headers: vec![],
        }],
    );
    for (cmd, extra) in [
        ("preview", vec!["--res", "256x256", "--samples", "8"]),
        ("render", vec!["--frame", "3", "--engine", "cycles"]),
    ] {
        let dest = sb.root.join(format!("{cmd}.png"));
        let mut args = vec![cmd, "-o", dest.to_str().unwrap()];
        args.extend(extra);
        let o = blender(&sb, &m, &args);
        assert_eq!(code(&o), 0, "{cmd}: {}", err(&o));
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        assert!(out(&o).contains("saved"));
    }
    let bodies: Vec<Value> = m
        .requests()
        .iter()
        .filter(|r| r.method == "POST")
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    assert_eq!(bodies[0]["type"], "preview");
    assert_eq!(bodies[0]["params"]["res"], json!([256, 256]));
    assert_eq!(bodies[0]["params"]["samples"], 8);
    assert_eq!(bodies[1]["type"], "render");
    assert_eq!(bodies[1]["params"]["frame"], 3);
    let dest = sb.root.join("m.obj.zip");
    let o = blender(
        &sb,
        &m,
        &["export", "-o", dest.to_str().unwrap(), "--selected"],
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let last: Value = serde_json::from_slice(
        &m.requests()
            .iter()
            .rev()
            .find(|r| r.method == "POST")
            .unwrap()
            .body,
    )
    .unwrap();
    assert_eq!(last["params"]["format"], "obj");
    assert_eq!(last["params"]["selected"], true);
}

#[test]
fn sha_mismatch_leaves_no_target_file() {
    let sb = Sandbox::new("sha");
    let m = Mock::start();
    m.script(
        "POST /blender/v1/jobs",
        vec![Reply::Json(
            200,
            job_ok(json!({"artifact":{"path":"outputs/jj.png","size":4,"sha256":"00"}})),
        )],
    );
    m.script(
        "GET /blender/v1/files/outputs/jj.png",
        vec![Reply::Raw {
            status: 200,
            body: b"data".to_vec(),
            headers: vec![],
        }],
    );
    let dest = sb.root.join("x.png");
    let o = blender(&sb, &m, &["preview", "-o", dest.to_str().unwrap()]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(!dest.exists());
    assert!(!sb.root.join("x.png.part").exists());
}

#[test]
fn scene_reset_save_open_batch_flush_cancel_and_job() {
    let sb = Sandbox::new("misc");
    let m = Mock::start();
    m.script(
        "GET /blender/v1/scene",
        vec![Reply::Json(200, json!({"objects":[{"name":"Cube"}]}))],
    );
    m.script(
        "POST /blender/v1/jobs",
        vec![Reply::Json(200, job_ok(json!({})))],
    );
    m.script(
        "POST /blender/v1/flush",
        vec![Reply::Json(200, json!({"drive_sync_pending":false}))],
    );
    m.script(
        "DELETE /blender/v1/jobs/abc-1",
        vec![Reply::Json(
            202,
            json!({"job_id":"abc-1","status":"cancelling"}),
        )],
    );
    m.script(
        "GET /blender/v1/jobs/abc-1",
        vec![Reply::Json(200, job_ok(json!({"job_id":"abc-1"})))],
    );
    let o = blender(&sb, &m, &["scene", "--json"]);
    assert_eq!(code(&o), 0);
    assert_eq!(
        serde_json::from_slice::<Value>(&o.stdout).unwrap()["objects"][0]["name"],
        "Cube"
    );
    for args in [
        vec!["reset", "--empty"],
        vec!["save", "drive:proj/a.blend"],
        vec!["open", "a.blend"],
        vec![
            "batch",
            "--blend",
            "drive:p/a.blend",
            "--out",
            "drive:p/frames",
            "--frames",
            "1-3,7",
            "--samples",
            "16",
            "--res",
            "640x360",
            "--trust-blend-scripts",
        ],
    ] {
        let o = blender(&sb, &m, &args);
        assert_eq!(code(&o), 0, "{args:?}: {}", err(&o));
    }
    let posts: Vec<Value> = m
        .requests()
        .iter()
        .filter(|r| r.path == "/blender/v1/jobs")
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    assert_eq!(posts[0]["params"]["empty"], true);
    assert_eq!(posts[1]["params"]["target"], "drive:proj/a.blend");
    assert_eq!(posts[2]["params"]["source"], "a.blend");
    assert_eq!(posts[3]["params"]["frames"], "1-3,7");
    assert_eq!(posts[3]["params"]["trust_blend_scripts"], true);
    assert_eq!(posts[3]["params"]["res"], json!([640, 360]));
    let o = blender(&sb, &m, &["flush"]);
    assert_eq!(code(&o), 0);
    let o = blender(&sb, &m, &["cancel", "abc-1"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = blender(&sb, &m, &["job", "abc-1", "--wait", "5"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
}

#[test]
fn push_pull_ls_roundtrip_and_size_limit() {
    let sb = Sandbox::new("files");
    let m = Mock::start();
    let local = sb.root.join("tex.png");
    std::fs::write(&local, b"hello").unwrap();
    let sha = {
        use sha2::{Digest, Sha256};
        Sha256::digest(b"hello")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    m.script(
        "PUT /blender/v1/files/tex%20a.png",
        vec![Reply::Json(
            200,
            json!({"path":"tex a.png","size":5,"sha256":sha}),
        )],
    );
    m.script(
        "GET /blender/v1/files",
        vec![Reply::Json(
            200,
            json!({"files":[{"path":"tex a.png","size":5,"mtime":1.0}],"truncated":false}),
        )],
    );
    m.script(
        "GET /blender/v1/files/sub/f.bin",
        vec![Reply::Raw {
            status: 200,
            body: b"abc".to_vec(),
            headers: vec![],
        }],
    );
    let o = blender(&sb, &m, &["push", local.to_str().unwrap(), "tex a.png"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let put = m
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.body, b"hello");
    assert_eq!(put.query, "root=workspace");
    let o = blender(&sb, &m, &["ls", "tex", "--root", "outputs"]);
    assert_eq!(code(&o), 0);
    assert!(out(&o).contains("5\ttex a.png"));
    let dest = sb.root.join("got/f.bin");
    let o = blender(&sb, &m, &["pull", "sub/f.bin", dest.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
    // Over 64 MiB: usage error, with a Drive hint, nothing sent.
    let big = sb.root.join("big.bin");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(64 * 1024 * 1024 + 1).unwrap();
    let before = m.requests().len();
    let o = blender(&sb, &m, &["push", big.to_str().unwrap()]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("Drive"));
    assert_eq!(m.requests().len(), before);
}

#[test]
fn start_waits_for_running_and_prints_gpu_and_restored_from() {
    let sb = Sandbox::new("start");
    let m = Mock::start();
    m.script(
        "POST /blender/v1/start",
        vec![Reply::Json(
            202,
            json!({"api_version":1,"status":"starting","started":true}),
        )],
    );
    m.script(
        "GET /blender/v1/status",
        vec![Reply::Json(
            200,
            json!({"api_version":1,"status":"running","gpu":"Tesla T4",
                   "blender_meta":{"restored_from":"autosave","blender_version":"5.2.0","cycles_device":"CUDA"}}),
        )],
    );
    let o = blender(&sb, &m, &["start", "--gpu", "T4"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("running on Tesla T4"), "{}", out(&o));
    assert!(out(&o).contains("restored_from: autosave"));
    let o = blender(&sb, &m, &["start", "--no-wait"]);
    assert_eq!(code(&o), 0);
    assert!(out(&o).contains("start requested"));
}

#[test]
fn restore_happy_path_warns_about_external_files() {
    let sb = Sandbox::new("restore");
    let m = Mock::start();
    m.script(
        "POST /blender/v1/restore",
        vec![Reply::Json(
            200,
            job_ok(
                json!({"type":"open","restore":{"file":"20250101T000000000Z.blend",
                "deps":{"blend_paths":["/content/tex/wood.png"]}}}),
            ),
        )],
    );
    let o = blender(&sb, &m, &["restore"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("wood.png"), "{}", err(&o));
    let body: Value = serde_json::from_slice(&m.requests()[0].body).unwrap();
    assert_eq!(body, json!({"file":"latest"}));
    assert_eq!(
        m.requests()[0].headers.get("content-type").unwrap(),
        "application/json"
    );
    // No rescue file: gateway 404 rescue_not_found -> usage-class exit 2.
    m.script(
        "POST /blender/v1/restore",
        vec![Reply::Json(
            404,
            json!({"error":{"code":"rescue_not_found","message":"No rescue file found.","retryable":false}}),
        )],
    );
    let o = blender(&sb, &m, &["restore", "latest"]);
    assert_eq!(code(&o), 2);
}

#[test]
fn stop_prints_rescue_path_and_forces_in_non_tty() {
    let sb = Sandbox::new("stop");
    let m = Mock::start();
    m.script(
        "POST /blender/v1/stop",
        vec![
            Reply::Json(
                409,
                json!({"error":{"code":"dirty_scene_unsaved","message":"unsaved","retryable":false},
                       "dirty_scene":true,"drive_sync_state":"unverified"}),
            ),
            Reply::Json(
                200,
                json!({"stopped":true,"rescue_path":"/tmp/r/x.blend","rescue_error":null}),
            ),
        ],
    );
    let o = blender(&sb, &m, &["stop"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("unsaved changes"));
    assert!(err(&o).contains("/tmp/r/x.blend"));
    let reqs = m.requests();
    let b: Value = serde_json::from_slice(&reqs[1].body).unwrap();
    assert_eq!(b["force"], true);
}

// ---- 75 / 130 ----------------------------------------------------------------------------

#[test]
fn wait_exceeded_prints_job_id_on_stdout_and_exits_75() {
    let sb = Sandbox::new("w75");
    let m = Mock::start();
    let running = json!({"job_id":"job-75","instance_id":"i","status":"running"});
    m.script(
        "POST /blender/v1/jobs",
        vec![Reply::Json(202, running.clone())],
    );
    m.script(
        "GET /blender/v1/jobs/job-75",
        vec![Reply::Json(200, running)],
    );
    let o = blender(&sb, &m, &["exec", "x", "--wait", "1"]);
    assert_eq!(code(&o), 75, "{}", err(&o));
    assert_eq!(out(&o).trim(), "job-75");
    assert!(err(&o).contains("job job-75"));
}

#[cfg(unix)]
#[test]
fn sigint_deletes_the_job_and_exits_130() {
    let sb = Sandbox::new("sigint");
    let m = Mock::start();
    let running = json!({"job_id":"job-c","instance_id":"i","status":"running"});
    m.script(
        "POST /blender/v1/jobs",
        vec![Reply::Json(202, running.clone())],
    );
    m.script(
        "GET /blender/v1/jobs/job-c",
        vec![Reply::Delay(5000, Box::new(Reply::Json(200, running)))],
    );
    m.script(
        "DELETE /blender/v1/jobs/job-c",
        vec![Reply::Json(
            202,
            json!({"job_id":"job-c","status":"cancelling"}),
        )],
    );
    let mut c = sb.cmd(Some("k"));
    c.args(["blender", "exec", "x", "--url", &m.url()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = c.spawn().unwrap();
    let pid = child.id();
    let t0 = Instant::now();
    while !m.requests().iter().any(|r| r.method == "GET") {
        assert!(t0.elapsed() < Duration::from_secs(10), "poll never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    let st = Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .status()
        .unwrap();
    assert!(st.success());
    let o = child.wait_with_output().unwrap();
    assert_eq!(code(&o), 130, "{}", err(&o));
    assert!(m
        .requests()
        .iter()
        .any(|r| r.method == "DELETE" && r.path == "/blender/v1/jobs/job-c"));
    assert!(err(&o).contains("cancel"));
}

// ---- exit-code table through the binary ---------------------------------------------------

#[test]
fn exit_code_table() {
    let sb = Sandbox::new("table");
    let cases: Vec<(u16, Value, i32)> = vec![
        (
            503,
            json!({"error":{"code":"service_not_running","message":"m","retryable":true}}),
            6,
        ),
        (
            401,
            json!({"error":{"code":"unauthorized","message":"m","retryable":false}}),
            3,
        ),
        (
            412,
            json!({"error":{"code":"drive_not_mounted","message":"m","retryable":false}}),
            7,
        ),
        (
            413,
            json!({"error":{"code":"payload_too_large","message":"m","retryable":false}}),
            2,
        ),
        (
            404,
            json!({"error":{"code":"job_not_found","message":"m","retryable":false}}),
            8,
        ),
    ];
    for (status, body, want) in cases {
        let m = Mock::start();
        m.script(
            "POST /blender/v1/jobs",
            vec![Reply::Json(status, body.clone())],
        );
        let o = blender(&sb, &m, &["exec", "x"]);
        assert_eq!(code(&o), want, "{body}: {}", err(&o));
    }
    // 4 (timed_out) and api_version mismatch (3).
    let m = Mock::start();
    m.script(
        "POST /blender/v1/jobs",
        vec![Reply::Json(200, job_ok(json!({"status":"timed_out"})))],
    );
    assert_eq!(code(&blender(&sb, &m, &["exec", "x"])), 4);
    m.script(
        "GET /blender/v1/status",
        vec![Reply::Json(
            200,
            json!({"api_version":2,"status":"running"}),
        )],
    );
    let o = blender(&sb, &m, &["status"]);
    assert_eq!(code(&o), 3);
    assert!(err(&o).contains("reinstall"));
}
