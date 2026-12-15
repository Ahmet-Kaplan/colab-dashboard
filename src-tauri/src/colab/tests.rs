#[cfg(test)]
mod inner_tests {
    use super::super::*;
    use super::super::cli::*;
    use super::super::drive::*;
    use super::super::progress::*;
    use super::super::provisioning::*;
    use super::super::tunnel::*;
    use super::super::worker::*;
    use crate::accounts::ColabAccountContext;
    use crate::config::{GpuType, ServiceId};
    use crate::process::kill_child_group;
    use crate::state::{
        AppState, BootStage, DriveConnectionState, DriveStatus, ServiceStatus, VmResources,
    };
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::oneshot;
    use tokio::time::timeout;

    #[test]
    fn parses_colab_usage_output() {
        let sample = "\
Current balance: 2500.00 compute units
Usage rate: 1.96/hr
Active assignments: 2
";
        let parsed = parse_usage_output(sample);
        assert_eq!(parsed.balance_cu, Some(2500.0));
        assert_eq!(parsed.usage_rate_per_hour, Some(1.96));
        assert_eq!(parsed.active_assignments, 2);
    }

    #[test]
    fn parses_sessions_output_real_and_table_formats() {
        let empty = "[colab] No active sessions found on server.\n";
        assert!(parse_sessions_output(empty).is_empty());

        let real_v08 = "[colabdash-qwen_vl] gpu-l4-s-ass1a0-1mghciw89liz1 | Hardware: L4 | Shape: Standard | Variant: GPU\n";
        let parsed = parse_sessions_output(real_v08);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "colabdash-qwen_vl");
        assert_eq!(
            parsed[0].endpoint.as_deref(),
            Some("gpu-l4-s-ass1a0-1mghciw89liz1")
        );
        assert_eq!(parsed[0].hardware.as_deref(), Some("L4"));
        assert_eq!(parsed[0].shape.as_deref(), Some("Standard"));
        assert_eq!(parsed[0].variant.as_deref(), Some("GPU"));

        let browser = "[?] gpu-t4-s-xyz | Hardware: T4 | Shape: Standard | Variant: GPU\n";
        let parsed = parse_sessions_output(browser);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "?");
        assert_eq!(parsed[0].endpoint.as_deref(), Some("gpu-t4-s-xyz"));

        let table = "\
Session        GPU   Status
-------------  ----  -------
colabdash-flux L4    Running
colabdash-qwen_vl A100 Running
";
        let list: Vec<String> = parse_sessions_output(table)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(list, vec!["colabdash-flux", "colabdash-qwen_vl"]);
    }

    #[test]
    fn remote_launch_uses_pid_file_never_pkill_f() {
        let cmd = build_remote_launch_command(
            ServiceId::QwenVl,
            "/content/qwen_vl_server.py",
            8000,
            "Qwen/Qwen2.5-VL-7B-Instruct",
            "fastapi uvicorn",
            &["PORT=8000".to_string()],
            "",
        );
        assert!(!cmd.contains("pkill -f"), "must not self-kill via pkill -f");
        assert!(!cmd.contains("fi && nohup"), "must not chain setup with && directly into &");
        assert!(cmd.contains("</dev/null"));
        assert!(cmd.contains("/content/logs/qwen_vl.pid"));
        assert!(cmd.contains("nohup bash -c"));
        assert!(cmd.contains("disown"));
    }

    #[cfg(unix)]
    #[test]
    fn remote_launch_command_detaches_and_writes_pidfile() {
        let temp_dir = std::env::temp_dir().join(format!("colab-launch-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let pid_file = temp_dir.join("worker.pid");
        let log_file = temp_dir.join("worker.log");

        // Mirror exact build_remote_launch_command structure in temp_dir
        let cmd_str = format!(
            "{{ mkdir -p {dir} && PIDFILE={pid} && if [ -f \"$PIDFILE\" ]; then kill \"$(cat \"$PIDFILE\")\" 2>/dev/null || true; rm -f \"$PIDFILE\"; fi; }} || exit 1; setsid nohup bash -c 'sleep 3' </dev/null >{log} 2>&1 & echo $! > \"$PIDFILE\"; disown $! 2>/dev/null || true",
            dir = shell_escape_single(&temp_dir.display().to_string()),
            pid = shell_escape_single(&pid_file.display().to_string()),
            log = shell_escape_single(&log_file.display().to_string()),
        );

        let started = std::time::Instant::now();
        let out = std::process::Command::new("bash")
            .args(["-lc", &cmd_str])
            .output()
            .expect("bash should execute launch command");
        assert!(out.status.success(), "launch command failed: {:?}", out);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "launch command did not detach immediately (took {:?})",
            started.elapsed()
        );

        let pid_raw = std::fs::read_to_string(&pid_file).expect("PIDFILE should be created");
        let pid: u32 = pid_raw.trim().parse().expect("PIDFILE should contain numeric PID");
        assert!(pid > 0);
        let _ = std::process::Command::new("kill").args(["-KILL", &pid.to_string()]).status();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn resolve_ssh_identity_ignores_id_rsa() {
        let temp_dir = std::env::temp_dir().join(format!("colab-ssh-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        std::fs::write(temp_dir.join("id_rsa"), "fake-rsa").unwrap();
        assert_eq!(resolve_ssh_identity_in(&temp_dir), None);

        std::fs::write(temp_dir.join("id_ecdsa"), "fake-ecdsa").unwrap();
        assert_eq!(
            resolve_ssh_identity_in(&temp_dir),
            Some(temp_dir.join("id_ecdsa"))
        );

        std::fs::write(temp_dir.join("id_ed25519"), "fake-ed25519").unwrap();
        assert_eq!(
            resolve_ssh_identity_in(&temp_dir),
            Some(temp_dir.join("id_ed25519"))
        );
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn parses_worker_health_stages_and_errors() {
        assert_eq!(parse_stage_str("starting"), Some(BootStage::HealthCheck));
        assert_eq!(
            parse_stage_str("downloading"),
            Some(BootStage::DownloadingModel)
        );

        let loading: WorkerHealthResponse = serde_json::from_str(
            r#"{"status":"loading","loaded":false,"stage":"downloading","percent":42.5,"detail":"weights"}"#,
        )
        .unwrap();
        assert_eq!(
            evaluate_worker_health(&loading),
            WorkerHealthEval::Loading {
                stage: BootStage::DownloadingModel,
                percent: Some(42.5),
                detail: Some("weights".to_string()),
            }
        );

        let ready: WorkerHealthResponse = serde_json::from_str(
            r#"{"status":"ok","loaded":true,"stage":"ready","percent":100.0}"#,
        )
        .unwrap();
        assert_eq!(evaluate_worker_health(&ready), WorkerHealthEval::Ready);

        let err: WorkerHealthResponse = serde_json::from_str(
            r#"{"status":"error","loaded":false,"stage":"error","error":"CUDA OOM"}"#,
        )
        .unwrap();
        assert_eq!(
            evaluate_worker_health(&err),
            WorkerHealthEval::Error("CUDA OOM".to_string())
        );

        let legacy: WorkerHealthResponse = serde_json::from_str(r#"{"status":"ok"}"#).unwrap();
        assert_eq!(evaluate_worker_health(&legacy), WorkerHealthEval::Ready);
    }

    #[test]
    fn health_timeout_spares_a_worker_that_is_still_logging_and_explains_a_silent_one() {
        use std::time::Duration;
        // Dependency install still printing: keep waiting past the 300s startup deadline.
        assert!(worker_log_recently_active(Some(Duration::from_secs(5))));
        assert!(!worker_log_recently_active(Some(Duration::from_secs(121))));
        assert!(!worker_log_recently_active(None));

        let unreadable =
            health_timeout_message(ServiceId::QwenVl, 18001, 301, false, Some("exec timed out"));
        assert!(unreadable.starts_with(
            "Timed out after 301s waiting for qwen_vl worker /health on 127.0.0.1:18001"
        ));
        assert!(unreadable.contains("could not be read: exec timed out"));
        let silent = health_timeout_message(ServiceId::Flux, 18002, 300, false, None);
        assert!(silent.contains("wrote nothing to its log"));
        let stalled = health_timeout_message(ServiceId::Flux, 18002, 480, true, None);
        assert!(stalled.contains("stopped writing to its log"));
    }

    #[test]
    fn pip_packages_include_tts_engine_deps() {
        let qwen = pip_packages_for_service(
            ServiceId::QwenVl,
            "qwen38-27b",
            "Qwen/Qwen3.8-27B",
        );
        assert!(qwen.contains("'transformers>=5.2.0,<6'"));
        assert!(qwen.contains("'torchao==0.18.0'"));
        assert!(qwen.contains("huggingface_hub"));

        let flux = pip_packages_for_service(
            ServiceId::Flux,
            "krea-2-turbo-standard",
            "unsloth/Krea-2-Turbo",
        );
        assert!(flux.contains("'diffusers==0.43.0'"));
        assert!(flux.contains("'transformers>=5.2.0,<6'"));
        assert!(flux.contains("huggingface_hub"));

        let xtts = pip_packages_for_service(ServiceId::TtsTr, "coqui-xtts-v2-tr", "coqui/XTTS-v2");
        assert!(xtts.contains("coqui-tts"));
        assert!(!xtts.contains("chatterbox-tts"));

        let chatter = pip_packages_for_service(
            ServiceId::TtsTr,
            "chatterbox-multilingual-tr",
            "ResembleAI/chatterbox",
        );
        assert!(chatter.contains("chatterbox-tts"));

        let f5 = pip_packages_for_service(
            ServiceId::TtsTr,
            "f5-tts-turkish",
            "marduk-ra/F5-TTS-Turkish",
        );
        assert!(f5.contains("f5-tts"));

        let piper = pip_packages_for_service(
            ServiceId::TtsTr,
            "piper-tr-dfki",
            "rhasspy/piper-voices",
        );
        assert!(piper.contains("piper-tts"));

        let kokoro = pip_packages_for_service(
            ServiceId::TtsTr,
            "kokoro-82m",
            "hexgrad/Kokoro-82M",
        );
        assert!(kokoro.contains("kokoro==0.9.4"));
        assert!(!kokoro.contains("coqui-tts"));

        let qwen3 = pip_packages_for_service(
            ServiceId::TtsTr,
            "qwen3-tts-1.7b",
            "Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice",
        );
        assert!(qwen3.contains("qwen-tts==0.1.1"));
        assert!(!qwen3.contains("kokoro"));

        let f5_v1 = pip_packages_for_service(
            ServiceId::TtsTr,
            "f5-tts-v1-base",
            "SWivid/F5-TTS",
        );
        assert!(f5_v1.contains("f5-tts==1.2.0"));
    }

    #[test]
    fn requirements_to_pip_args_skips_comments_and_quotes_specifiers() {
        let args = requirements_to_pip_args(
            "# comment\n\nfastapi\n  'x'  \ntorchao==0.18.0\ntransformers>=5.2.0,<6\n",
        );
        assert_eq!(
            args,
            "fastapi ''\\''x'\\''' 'torchao==0.18.0' 'transformers>=5.2.0,<6'"
        );
    }

    #[test]
    fn pip_packages_are_pinned_from_requirement_files() {
        for svc in [ServiceId::QwenVl, ServiceId::Flux] {
            let pkgs = pip_packages_for_service(svc, "m", "r");
            assert!(pkgs.contains("'bitsandbytes==0.50.2'"), "{pkgs}");
            assert!(!pkgs.contains('#'), "comments must not leak: {pkgs}");
            assert!(!pkgs.contains("torch "), "torch must stay Colab's: {pkgs}");
        }
        let f5 = pip_packages_for_service(ServiceId::TtsTr, "f5-tts-turkish", "x/F5");
        assert!(f5.contains("'f5-tts==1.2.0'"), "{f5}");
        assert!(f5.contains("soundfile"));
        let mms = pip_packages_for_service(ServiceId::TtsTr, "mms-tts-tur", "facebook/mms");
        assert!(!mms.contains("=="), "mms needs no engine package: {mms}");
        let fallback = pip_packages_for_service(ServiceId::TtsTr, "unknown", "x/y");
        assert!(fallback.contains("coqui-tts==0.28.0") && fallback.contains("piper-tts==1.9.0"));
    }

    #[test]
    fn default_lora_env_propagates_to_remote_launch_command() {
        let mut env_parts = vec!["PORT=8000".to_string()];
        append_default_lora_env(&mut env_parts, None);
        append_default_lora_env(&mut env_parts, Some("   "));
        assert_eq!(env_parts.len(), 1);

        append_default_lora_env(
            &mut env_parts,
            Some("example/adapter"),
        );
        let cmd = build_remote_launch_command(
            ServiceId::Flux,
            "/content/flux_server.py",
            8000,
            "unsloth/Krea-2-Turbo",
            "diffusers",
            &env_parts,
            "",
        );
        assert!(
            cmd.contains("LORA_REPO=") && cmd.contains("example/adapter"),
            "launch command should pass LORA_REPO env: {cmd}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn process_group_cleanup_terminates_descendants() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & wait"]);
        crate::process::configure_process_group(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        let pid = child.id().expect("pid should exist");

        kill_child_group(&mut child, Some(pid)).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let still_alive = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(!still_alive, "process group should be terminated");
    }

    #[test]
    fn parses_structured_and_fallback_progress_lines() {
        let structured = r#"[COLAB_PROGRESS] {"stage":"downloading_model","percent":42.5,"detail":"model-00001-of-00004.safetensors"}"#;
        let p = parse_progress_line(structured).expect("should parse structured JSON");
        assert_eq!(p.stage, Some(BootStage::DownloadingModel));
        assert_eq!(p.percent, Some(42.5));
        assert_eq!(
            p.detail.as_deref(),
            Some("model-00001-of-00004.safetensors")
        );

        let tqdm = "Fetching 4 files:  75%|███████▌  | 3/4 [00:12<00:04,  4.00s/it]";
        let p2 = parse_progress_line(tqdm).expect("should parse tqdm");
        assert_eq!(p2.stage, Some(BootStage::DownloadingModel));
        assert_eq!(p2.percent, Some(75.0));

        let shards = "Loading checkpoint shards:  50%|█████     | 2/4 [00:05<00:05]";
        let p3 = parse_progress_line(shards).expect("should parse checkpoint shards");
        assert_eq!(p3.stage, Some(BootStage::LoadingModel));
        assert_eq!(p3.percent, Some(50.0));

        let pip = "Installing collected packages: fastapi, uvicorn";
        let p4 = parse_progress_line(pip).expect("should parse pip line");
        assert_eq!(p4.stage, Some(BootStage::InstallingDeps));
    }

    #[test]
    fn is_usage_auth_error_classifies_auth_failures_vs_transient_errors() {
        assert!(is_usage_auth_error("Not logged in; run colab login"));
        assert!(is_usage_auth_error("HTTP 401 Unauthorized"));
        assert!(is_usage_auth_error("Please authenticate with OAuth"));
        assert!(is_usage_auth_error("Missing credentials"));
        assert!(!is_usage_auth_error("timed out after 15s"));
        assert!(!is_usage_auth_error("HTTP 429 Too Many Requests"));
        assert!(!is_usage_auth_error("connection refused"));
    }

    #[test]
    fn drive_auth_url_parser_extracts_colab_cli_prompt() {
        let mut parser = DriveAuthLineParser::default();
        assert_eq!(
            parser.feed_line("[colab] REQUIRED: Google Drive Authorization needed."),
            None
        );
        assert_eq!(parser.feed_line("Please visit:"), None);
        assert_eq!(parser.feed_line(""), None);
        assert_eq!(
            parser.feed_line("https://accounts.google.com/o/oauth2/auth?client_id=test&scope=drive"),
            Some("https://accounts.google.com/o/oauth2/auth?client_id=test&scope=drive".to_string())
        );
        assert_eq!(
            parser.feed_line("[colab] Opened the authorization page in your default browser."),
            None
        );
    }

    #[test]
    fn drive_check_output_parser_handles_mounted_and_unmounted() {
        assert!(
            parse_drive_check_output("warning line\n__COLAB_DRIVE_CHECK__{\"mounted\": true}\n")
                .unwrap()
        );
        assert!(
            !parse_drive_check_output("__COLAB_DRIVE_CHECK__{\"mounted\": false}\n").unwrap()
        );
        assert!(parse_drive_check_output("random stdout without marker").is_err());
    }

    #[test]
    fn drive_cache_env_and_flag_strictly_gated_on_verified_mount() {
        // Unmounted -> never exports HF_HOME / TTS_HOME / --cache-dir even when use_drive_cache = true
        let (envs_unmounted, flag_unmounted) = build_drive_cache_env_and_flag(
            ServiceId::TtsTr,
            true,
            false,
            "/content/drive/MyDrive/colab-dashboard-cache",
        );
        assert!(envs_unmounted.is_empty());
        assert!(flag_unmounted.is_empty());

        // Disabled -> never exports
        let (envs_disabled, flag_disabled) = build_drive_cache_env_and_flag(
            ServiceId::TtsTr,
            false,
            true,
            "/content/drive/MyDrive/colab-dashboard-cache",
        );
        assert!(envs_disabled.is_empty());
        assert!(flag_disabled.is_empty());

        // Enabled AND verified mounted -> exports COLAB_DRIVE_CACHE_ROOT, HF_HOME, TORCH_HOME, XDG_CACHE_HOME, TTS_HOME (for TtsTr), and --cache-dir
        let (envs_tts, flag_tts) = build_drive_cache_env_and_flag(
            ServiceId::TtsTr,
            true,
            true,
            "/content/drive/MyDrive/colab-dashboard-cache",
        );
        assert_eq!(
            envs_tts,
            vec![
                "COLAB_DRIVE_CACHE_ROOT='/content/drive/MyDrive/colab-dashboard-cache'",
                "HF_HOME='/content/drive/MyDrive/colab-dashboard-cache/hf'",
                "TORCH_HOME='/content/drive/MyDrive/colab-dashboard-cache/torch'",
                "XDG_CACHE_HOME='/content/drive/MyDrive/colab-dashboard-cache/xdg'",
                "TTS_HOME='/content/drive/MyDrive/colab-dashboard-cache/tts'",
            ]
        );
        assert_eq!(
            flag_tts,
            " --cache-dir '/content/drive/MyDrive/colab-dashboard-cache/hf'"
        );

        let (envs_qwen, flag_qwen) = build_drive_cache_env_and_flag(
            ServiceId::QwenVl,
            true,
            true,
            "/content/drive/MyDrive/colab-dashboard-cache",
        );
        assert_eq!(
            envs_qwen,
            vec![
                "COLAB_DRIVE_CACHE_ROOT='/content/drive/MyDrive/colab-dashboard-cache'",
                "HF_HOME='/content/drive/MyDrive/colab-dashboard-cache/hf'",
                "TORCH_HOME='/content/drive/MyDrive/colab-dashboard-cache/torch'",
                "XDG_CACHE_HOME='/content/drive/MyDrive/colab-dashboard-cache/xdg'",
            ]
        );
        assert_eq!(
            flag_qwen,
            " --cache-dir '/content/drive/MyDrive/colab-dashboard-cache/hf'"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn piped_stdin_mock_drivemount_flow() {
        let state = AppState::new(crate::config::AppConfig::default());
        let py_script = r#"
import sys
try:
    with open('/dev/tty') as _:
        print('UNEXPECTED_TTY_OPEN', flush=True)
        sys.exit(2)
except OSError:
    pass
print('\n[colab] REQUIRED: Google Drive Authorization needed.\nPlease visit:\n\nhttps://accounts.google.com/o/oauth2/auth?mock=1\n', flush=True)
sys.stdout.write('Press Enter after you have granted access... ')
sys.stdout.flush()
line = sys.stdin.readline()
sys.exit(0 if line == '\n' else 3)
"#;
        let mut cmd = Command::new("python3");
        cmd.args(["-c", py_script]);

        let (ready_tx, ready_rx) = oneshot::channel::<DriveConnectionState>();
        let st = Arc::clone(&state);
        let mount_handle = tokio::spawn(async move {
            let _mount_guard = st.drive_mount_lock.lock().await;
            let mut opt_tx = Some(ready_tx);
            let res = run_drivemount_with_cmd(
                &st,
                Some(ServiceId::QwenVl),
                cmd,
                "/content/drive/MyDrive/cache",
                &mut opt_tx,
                DriveMountTimeouts {
                    pre_auth: Duration::from_secs(5),
                    auth_wait: Duration::from_secs(5),
                    post_auth: Duration::from_secs(5),
                },
            )
            .await;
            if matches!(res, Ok((true, _))) {
                st.set_drive_state(
                    DriveStatus::Mounted,
                    None,
                    None,
                    Some("/content/drive/MyDrive/cache".to_string()),
                )
                .await;
            }
            res
        });

        let auth_snap = timeout(Duration::from_secs(5), ready_rx)
            .await
            .expect("should reach AuthRequired promptly")
            .expect("ready_rx should receive snapshot");
        assert_eq!(auth_snap.drive_status, DriveStatus::AuthRequired);
        assert_eq!(
            auth_snap.drive_auth_url.as_deref(),
            Some("https://accounts.google.com/o/oauth2/auth?mock=1")
        );

        let confirmed = confirm_drive_auth(&state)
            .await
            .expect("confirm_drive_auth should succeed");
        assert_eq!(confirmed.drive_status, DriveStatus::Mounted);

        let (ok, _tail) = mount_handle.await.unwrap().unwrap();
        assert!(ok);
    }

    #[tokio::test]
    async fn connect_drive_enables_cache_and_sets_configured_without_spawning_vm_when_sleeping() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let tmp_cfg_root = std::env::temp_dir()
            .join(format!("colab-connect-drive-cfg-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_cfg_root).unwrap();
        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &tmp_cfg_root);

        let mock_colab = r#"#!/usr/bin/env python3
import sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "sessions":
    print("[colab] No active sessions found on server.")
sys.exit(0)
"#;
        let _mock_guard = MockColabPathGuard::new(mock_colab);

        let cfg = crate::config::AppConfig {
            use_drive_cache: false,
            ..Default::default()
        };
        let state = AppState::new(cfg);

        // Clicking Connect Drive when use_drive_cache == false enables and persists it,
        // sets DriveStatus::Configured when sleeping, and never spawns a VM.
        let snap1 = connect_drive(&state)
            .await
            .expect("connect_drive should enable cache and return Configured when sleeping");
        assert_eq!(snap1.drive_status, DriveStatus::Configured);
        assert!(state.config.read().await.use_drive_cache);
        let persisted = crate::config::AppConfig::load_from_path(&crate::config::AppConfig::config_file_path());
        assert!(persisted.use_drive_cache);

        // Subsequent connect_drive when already enabled & sleeping preserves Configured without error or VM spawn
        let snap2 = connect_drive(&state)
            .await
            .expect("connect_drive when sleeping should preserve Configured");
        assert_eq!(snap2.drive_status, DriveStatus::Configured);
        let services = state.services.read().await;
        assert!(services.values().all(|s| s.status == ServiceStatus::Sleeping));

        match prev_xdg {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&tmp_cfg_root);
    }

    use crate::test_support::{MockColabPathGuard, COLAB_PATH_LOCK};

    #[cfg(unix)]
    #[tokio::test]
    async fn existing_mounted_runtime_skips_prompt_and_unattended_unmounted_skips_cleanly() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let tmp = std::env::temp_dir().join(format!("colab-drive-reuse-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let flag = tmp.join("mounted.flag");
        let calls = tmp.join("calls.log");
        std::fs::write(&flag, "1").unwrap();

        let mock_colab = format!(
            r#"#!/usr/bin/env python3
import os, sys
with open({calls:?}, "a") as f:
    f.write(" ".join(sys.argv[1:]) + "\n")
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "exec":
    _ = sys.stdin.read()
    if os.path.exists({flag:?}):
        print('__COLAB_DRIVE_CHECK__{{"mounted": true, "used_gb": 4.2, "total_gb": 15.0, "cache_used_gb": 1.1}}')
    else:
        print('__COLAB_DRIVE_CHECK__{{"mounted": false}}')
    sys.exit(0)
if cmd == "drivemount":
    print("UNEXPECTED_DRIVEMOUNT", file=sys.stderr)
    sys.exit(99)
sys.exit(0)
"#,
            calls = calls.display().to_string(),
            flag = flag.display().to_string()
        );
        let _mock_guard = MockColabPathGuard::new(&mock_colab);

        let cfg = crate::config::AppConfig {
            use_drive_cache: true,
            drive_cache_path: "/content/drive/MyDrive/colab-dashboard-cache".to_string(),
            ..Default::default()
        };
        let state = AppState::new(cfg);
        state
            .services
            .write()
            .await
            .get_mut(&ServiceId::QwenVl)
            .unwrap()
            .status = ServiceStatus::Starting;

        // 1. Interactive start on already-mounted runtime: skips drivemount & prompt.
        let mounted_interactive = mount_and_verify_drive_with_cancel(
            &state,
            Some(ServiceId::QwenVl),
            "colabdash-qwen-vl",
            "/content/drive/MyDrive/colab-dashboard-cache",
            DriveMountRequest::Interactive(None),
            Some(state.subscribe_service_cancel(ServiceId::QwenVl)),
            true,
        )
        .await
        .expect("interactive pre-verified mount should succeed");
        assert!(mounted_interactive);
        let ds = state.get_drive_state().await;
        assert_eq!(ds.drive_status, DriveStatus::Mounted);
        assert_eq!(ds.drive_used_gb, Some(4.2));
        assert_eq!(ds.drive_cache_used_gb, Some(1.1));

        // 2. Unattended start on already-mounted runtime: reuses mount with zero prompts.
        let mounted_unattended = mount_and_verify_drive_with_cancel(
            &state,
            Some(ServiceId::QwenVl),
            "colabdash-qwen-vl",
            "/content/drive/MyDrive/colab-dashboard-cache",
            DriveMountRequest::Unattended,
            None,
            true,
        )
        .await
        .expect("unattended pre-verified mount should succeed");
        assert!(mounted_unattended);
        assert_eq!(state.get_drive_state().await.drive_status, DriveStatus::Mounted);

        // 3. Unattended start on UNMOUNTED runtime: skips cleanly without error or prompt.
        std::fs::remove_file(&flag).unwrap();
        let unmounted_unattended = mount_and_verify_drive_with_cancel(
            &state,
            Some(ServiceId::QwenVl),
            "colabdash-qwen-vl",
            "/content/drive/MyDrive/colab-dashboard-cache",
            DriveMountRequest::Unattended,
            None,
            true,
        )
        .await
        .expect("unattended unmounted runtime should skip Drive cleanly");
        assert!(!unmounted_unattended);
        assert_eq!(
            state.get_drive_state().await.drive_status,
            DriveStatus::Configured
        );

        let recorded = std::fs::read_to_string(&calls).unwrap();
        assert!(!recorded.contains("drivemount"), "drivemount must never have run: {recorded}");
        assert!(!recorded.contains("upload"), "no credentials or files must be uploaded: {recorded}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn drive_auth_url_parser_strips_ansi_and_survives_extra_colab_lines() {
        let mut parser = DriveAuthLineParser::default();
        assert_eq!(
            parser.feed_line("\u{1b}[1;33m[colab] REQUIRED: Google Drive Authorization needed.\u{1b}[0m"),
            None
        );
        assert_eq!(
            parser.feed_line("\u{1b}[36mhttps://accounts.google.com/o/oauth2/auth?mock=ansi\u{1b}[0m"),
            Some("https://accounts.google.com/o/oauth2/auth?mock=ansi".to_string())
        );

        // Extra [colab] informational line before a non-accounts.google.com URL
        let mut parser2 = DriveAuthLineParser::default();
        assert_eq!(
            parser2.feed_line("[colab] REQUIRED: Google Drive Authorization needed."),
            None
        );
        assert_eq!(
            parser2.feed_line("[colab] Opened the authorization page in your default browser."),
            None
        );
        assert_eq!(
            parser2.feed_line("https://oauth.example.com/consent?extra=1"),
            Some("https://oauth.example.com/consent?extra=1".to_string())
        );

        // Explicit error line resets awaiting_url
        let mut parser3 = DriveAuthLineParser::default();
        assert_eq!(parser3.feed_line("Please visit:"), None);
        assert_eq!(parser3.feed_line("[colab] Error: auth aborted"), None);
        assert_eq!(
            parser3.feed_line("https://oauth.example.com/should-ignore-after-error"),
            None
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn confirm_drive_auth_multi_thread_fast_exit_does_not_clobber_mounted_or_error() {
        for exit_ok in [true, false] {
            for _ in 0..5 {
                let state = AppState::new(crate::config::AppConfig {
                    use_drive_cache: true,
                    ..Default::default()
                });
                let exit_code = if exit_ok { 0 } else { 1 };
                let py_script = format!(
                    r#"
import sys
print('[colab] REQUIRED: Google Drive Authorization needed.\nPlease visit:\nhttps://accounts.google.com/o/oauth2/auth?mock=mt', flush=True)
sys.stdin.readline()
sys.exit({exit_code})
"#
                );
                let mut cmd = Command::new("python3");
                cmd.args(["-c", &py_script]);

                let (ready_tx, ready_rx) = oneshot::channel::<DriveConnectionState>();
                let st = Arc::clone(&state);
                let mount_handle = tokio::spawn(async move {
                    let _mount_guard = st.drive_mount_lock.lock().await;
                    st.set_drive_state(DriveStatus::Mounting, None, None, None)
                        .await;
                    let mut opt_tx = Some(ready_tx);
                    let res = run_drivemount_with_cmd(
                        &st,
                        Some(ServiceId::QwenVl),
                        cmd,
                        "/content/drive/MyDrive/cache",
                        &mut opt_tx,
                        DriveMountTimeouts {
                            pre_auth: Duration::from_secs(5),
                            auth_wait: Duration::from_secs(5),
                            post_auth: Duration::from_secs(5),
                        },
                    )
                    .await;
                    match &res {
                        Ok((true, _)) => {
                            st.set_drive_state(DriveStatus::Mounted, None, None, None)
                                .await;
                        }
                        Ok((false, _)) => {
                            st.set_drive_state(
                                DriveStatus::Error,
                                None,
                                Some("drivemount failed".to_string()),
                                None,
                            )
                            .await;
                        }
                        Err(e) => {
                            st.set_drive_state(
                                DriveStatus::Error,
                                None,
                                Some(e.clone()),
                                None,
                            )
                            .await;
                        }
                    }
                    res
                });

                let auth_snap = timeout(Duration::from_secs(5), ready_rx)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(auth_snap.drive_status, DriveStatus::AuthRequired);

                let confirm_res = confirm_drive_auth(&state).await;
                if exit_ok {
                    let confirmed = confirm_res.expect("confirm_drive_auth should succeed");
                    assert_eq!(confirmed.drive_status, DriveStatus::Mounted);
                    assert_eq!(
                        state.get_drive_state().await.drive_status,
                        DriveStatus::Mounted
                    );
                } else {
                    assert!(confirm_res.is_err());
                    assert_eq!(
                        state.get_drive_state().await.drive_status,
                        DriveStatus::Error
                    );
                }
                let _ = mount_handle.await.unwrap();
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mid_auth_drive_cache_path_update_preserved_on_mount_completion() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let state_flag = std::env::temp_dir()
            .join(format!("colab-mounted-flag-{}", uuid::Uuid::new_v4()));
        let flag_str = state_flag.display().to_string();
        let mock_colab = format!(
            r#"#!/usr/bin/env python3
import os, sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
flag = {flag_repr}
if cmd == "exec":
    mounted = os.path.exists(flag)
    print('__COLAB_DRIVE_CHECK__{{"mounted": ' + ('true' if mounted else 'false') + '}}')
    sys.exit(0)
if cmd == "drivemount":
    print('[colab] REQUIRED: Google Drive Authorization needed.\nPlease visit:\nhttps://accounts.google.com/o/oauth2/auth?mock=path', flush=True)
    sys.stdin.readline()
    with open(flag, 'w') as f:
        f.write('1')
    sys.exit(0)
sys.exit(0)
"#,
            flag_repr = serde_json::to_string(&flag_str).unwrap(),
        );
        let _mock_guard = MockColabPathGuard::new(&mock_colab);

        let cfg = crate::config::AppConfig {
            use_drive_cache: true,
            drive_cache_path: "/content/drive/MyDrive/initial-path".to_string(),
            ..Default::default()
        };
        let state = AppState::new(cfg);

        let (ready_tx, ready_rx) = oneshot::channel::<DriveConnectionState>();
        let st = Arc::clone(&state);
        let mount_handle = tokio::spawn(async move {
            mount_and_verify_drive(
                &st,
                Some(ServiceId::QwenVl),
                "colabdash-qwen_vl",
                "/content/drive/MyDrive/initial-path",
                Some(ready_tx),
            )
            .await
        });

        let auth_snap = timeout(Duration::from_secs(5), ready_rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(auth_snap.drive_status, DriveStatus::AuthRequired);

        // Simulate concurrent save_config updating drive_cache_path while auth is pending
        {
            let mut c = state.config.write().await;
            c.drive_cache_path = "/content/drive/MyDrive/updated-mid-auth".to_string();
        }
        state
            .set_drive_state(
                DriveStatus::AuthRequired,
                auth_snap.drive_auth_url.clone(),
                None,
                Some("/content/drive/MyDrive/updated-mid-auth".to_string()),
            )
            .await;

        let confirmed = confirm_drive_auth(&state)
            .await
            .expect("confirm_drive_auth should succeed");
        assert_eq!(confirmed.drive_status, DriveStatus::Mounted);
        assert_eq!(
            confirmed.drive_cache_path,
            "/content/drive/MyDrive/updated-mid-auth"
        );
        assert!(mount_handle.await.unwrap().unwrap());
        let _ = std::fs::remove_file(&state_flag);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn disable_while_mounting_keeps_disabled_across_verification() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let state_flag = std::env::temp_dir()
            .join(format!("colab-disable-flag-{}", uuid::Uuid::new_v4()));
        let flag_str = state_flag.display().to_string();
        let mock_colab = format!(
            r#"#!/usr/bin/env python3
import os, sys, time
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
flag = {flag_repr}
if cmd == "exec":
    mounted = os.path.exists(flag)
    print('__COLAB_DRIVE_CHECK__{{"mounted": ' + ('true' if mounted else 'false') + '}}')
    sys.exit(0)
if cmd == "drivemount":
    print('[colab] REQUIRED: Google Drive Authorization needed.\nPlease visit:\nhttps://accounts.google.com/o/oauth2/auth?mock=disable', flush=True)
    sys.stdin.readline()
    time.sleep(0.35)
    with open(flag, 'w') as f:
        f.write('1')
    sys.exit(0)
sys.exit(0)
"#,
            flag_repr = serde_json::to_string(&flag_str).unwrap(),
        );
        let _mock_guard = MockColabPathGuard::new(&mock_colab);

        let cfg = crate::config::AppConfig {
            use_drive_cache: true,
            drive_cache_path: "/content/drive/MyDrive/cache".to_string(),
            ..Default::default()
        };
        let state = AppState::new(cfg);

        let (ready_tx, ready_rx) = oneshot::channel::<DriveConnectionState>();
        let st = Arc::clone(&state);
        let mount_handle = tokio::spawn(async move {
            mount_and_verify_drive(
                &st,
                Some(ServiceId::QwenVl),
                "colabdash-qwen_vl",
                "/content/drive/MyDrive/cache",
                Some(ready_tx),
            )
            .await
        });

        let auth_snap = timeout(Duration::from_secs(5), ready_rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(auth_snap.drive_status, DriveStatus::AuthRequired);

        let st_confirm = Arc::clone(&state);
        let confirm_handle = tokio::spawn(async move { confirm_drive_auth(&st_confirm).await });

        // Wait briefly so drivemount enters post_auth sleep, then disable Drive cache mid-flight
        tokio::time::sleep(Duration::from_millis(80)).await;
        {
            let mut c = state.config.write().await;
            c.use_drive_cache = false;
        }
        state
            .set_drive_state(DriveStatus::Disabled, None, None, None)
            .await;

        let mount_res = mount_handle.await.unwrap().unwrap();
        assert!(!mount_res, "disabled mount must return Ok(false)");
        let confirm_snap = confirm_handle.await.unwrap().unwrap();
        assert_eq!(confirm_snap.drive_status, DriveStatus::Disabled);
        assert_eq!(
            state.get_drive_state().await.drive_status,
            DriveStatus::Disabled
        );
        let _ = std::fs::remove_file(&state_flag);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stop_service_cancels_only_target_service_pending_drive_auth() {
        use std::os::unix::fs::PermissionsExt;
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let mock_colab = r#"#!/usr/bin/env python3
import os, sys, time
log_path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "commands.log")
with open(log_path, "a") as f:
    f.write("colab " + " ".join(sys.argv[1:]) + "\n")
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "sessions":
    print("[colab] No active sessions found on server.")
    sys.exit(0)
if cmd == "new":
    sys.exit(0)
if cmd == "exec":
    print('__COLAB_DRIVE_CHECK__{"mounted": false}')
    sys.exit(0)
if cmd == "drivemount":
    print('[colab] REQUIRED: Google Drive Authorization needed.\nPlease visit:\nhttps://accounts.google.com/o/oauth2/auth?mock=flux', flush=True)
    sys.stdin.readline()
    sys.exit(0)
if cmd in ("upload", "ssh"):
    time.sleep(2.0)
    sys.exit(0)
if cmd == "stop":
    sys.exit(0)
if cmd == "usage":
    print("Current balance: 100.00 compute units\nUsage rate: 1.00/hr\nActive assignments: 1")
    sys.exit(0)
sys.exit(0)
"#;
        let mock_guard = MockColabPathGuard::new(mock_colab);
        let mock_ssh = r#"#!/usr/bin/env python3
import os, sys
log_path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "commands.log")
with open(log_path, "a") as f:
    f.write("ssh " + " ".join(sys.argv[1:]) + "\n")
sys.exit(0)
"#;
        let ssh_bin = mock_guard.dir.join("ssh");
        std::fs::write(&ssh_bin, mock_ssh).unwrap();
        std::fs::set_permissions(&ssh_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cmd_log_path = mock_guard.dir.join("commands.log");

        let cfg = crate::config::AppConfig {
            use_drive_cache: true,
            ..Default::default()
        };
        let state = AppState::new(cfg);
        {
            let mut services = state.services.write().await;
            let qwen = services.get_mut(&ServiceId::QwenVl).unwrap();
            qwen.status = ServiceStatus::Running;
            qwen.tunnel_connected = true;
        }

        let st_start = Arc::clone(&state);
        let start_handle = tokio::spawn(async move {
            start_service_interactive(&st_start, ServiceId::Flux, None, None, None).await
        });

        // Wait until Flux reaches AuthRequired while holding start_locks[Flux] & drive_mount_lock
        timeout(Duration::from_secs(5), async {
            loop {
                if state.get_drive_state().await.drive_status == DriveStatus::AuthRequired {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("Flux should reach DriveStatus::AuthRequired");

        assert!(
            state.start_locks[&ServiceId::Flux].try_lock().is_err(),
            "Flux start lock should be held while blocked in AuthRequired"
        );

        // Stopping an unrelated service does NOT cancel Flux's pending auth
        assert!(
            !state
                .cancel_pending_drive_auth_for_service(ServiceId::TtsTr)
                .await
        );
        assert_eq!(
            state.get_drive_state().await.drive_status,
            DriveStatus::AuthRequired
        );

        // Stopping Flux immediately cancels Flux's pending Drive auth and unblocks start_service(Flux)
        timeout(Duration::from_secs(5), stop_service(&state, ServiceId::Flux))
            .await
            .expect("stop_service(Flux) should not hang")
            .expect("stop_service(Flux) should succeed");

        let start_res = timeout(Duration::from_secs(1), start_handle)
            .await
            .expect("start_service(Flux) should unblock immediately after stop_service(Flux)")
            .unwrap();
        assert!(start_res.is_err());

        assert!(
            state.start_locks[&ServiceId::Flux].try_lock().is_ok(),
            "Flux start lock must be released immediately"
        );
        assert!(
            state.drive_mount_lock.try_lock().is_ok(),
            "drive_mount_lock must be released"
        );

        let services = state.services.read().await;
        assert_eq!(services[&ServiceId::Flux].status, ServiceStatus::Sleeping);
        assert_eq!(services[&ServiceId::Flux].progress.stage, BootStage::Idle);
        assert_eq!(services[&ServiceId::QwenVl].status, ServiceStatus::Running);
        drop(services);

        assert_eq!(
            state.get_drive_state().await.drive_status,
            DriveStatus::Configured
        );

        let cmd_log = std::fs::read_to_string(&cmd_log_path).unwrap_or_default();
        let _ = std::fs::remove_file(&cmd_log_path);
        let lines: Vec<&str> = cmd_log.lines().collect();
        assert!(
            lines.iter().any(|l| l.starts_with("colab drivemount -s colabdash-flux")),
            "expected colab drivemount in log, got:\n{cmd_log}"
        );
        assert!(
            lines.iter().any(|l| l.starts_with("colab stop -s colabdash-flux")),
            "expected colab stop in log, got:\n{cmd_log}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("colab upload ") && l.contains("colabdash-flux")),
            "colab upload must NOT be invoked after stop_service cancels AuthRequired:\n{cmd_log}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("colab ssh ") && l.contains("colabdash-flux")),
            "colab ssh must NOT be invoked after stop_service cancels AuthRequired:\n{cmd_log}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("ssh ") && l.contains("colabdash-flux")),
            "ssh tunnel must NOT be invoked after stop_service cancels AuthRequired:\n{cmd_log}"
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_service_during_new_with_drive_cache_aborts_before_drivemount() {
        use std::os::unix::fs::PermissionsExt;
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let mock_colab = r#"#!/usr/bin/env python3
import os, sys, time
base = os.path.dirname(os.path.abspath(__file__))
log_path = os.path.join(base, "commands.log")
with open(log_path, "a") as f:
    f.write("colab " + " ".join(sys.argv[1:]) + "\n")
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "sessions":
    print("[colab] No active sessions found on server.")
    sys.exit(0)
if cmd == "new":
    with open(os.path.join(base, "new_started"), "w") as f:
        f.write("1")
    time.sleep(3.0)
    sys.exit(0)
if cmd == "exec":
    print('__COLAB_DRIVE_CHECK__{"mounted": false}')
    sys.exit(0)
if cmd == "drivemount":
    print('[colab] REQUIRED: Google Drive Authorization needed.\nPlease visit:\nhttps://accounts.google.com/o/oauth2/auth?mock=p4', flush=True)
    sys.stdin.readline()
    sys.exit(0)
if cmd == "stop":
    sys.exit(0)
if cmd == "usage":
    print("Current balance: 100.00 compute units\nUsage rate: 1.00/hr\nActive assignments: 1")
    sys.exit(0)
sys.exit(0)
"#;
        let mock_guard = MockColabPathGuard::new(mock_colab);
        let mock_ssh = r#"#!/usr/bin/env python3
import os, sys
log_path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "commands.log")
with open(log_path, "a") as f:
    f.write("ssh " + " ".join(sys.argv[1:]) + "\n")
sys.exit(0)
"#;
        let ssh_bin = mock_guard.dir.join("ssh");
        std::fs::write(&ssh_bin, mock_ssh).unwrap();
        std::fs::set_permissions(&ssh_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let new_started_path = mock_guard.dir.join("new_started");
        let cmd_log_path = mock_guard.dir.join("commands.log");

        let cfg = crate::config::AppConfig {
            use_drive_cache: true,
            ..Default::default()
        };
        let state = AppState::new(cfg);
        {
            let mut services = state.services.write().await;
            let qwen = services.get_mut(&ServiceId::QwenVl).unwrap();
            qwen.status = ServiceStatus::Running;
            qwen.tunnel_connected = true;
        }

        let st_start = Arc::clone(&state);
        let start_handle = tokio::spawn(async move {
            start_service_interactive(&st_start, ServiceId::Flux, None, None, None).await
        });

        timeout(Duration::from_secs(5), async {
            while !new_started_path.exists() {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("colab new should start");

        timeout(Duration::from_secs(2), stop_service(&state, ServiceId::Flux))
            .await
            .expect("stop_service(Flux) should not hang")
            .expect("stop_service(Flux) should succeed");

        let start_res = timeout(Duration::from_secs(2), start_handle)
            .await
            .expect("start_service(Flux) must abort immediately during colab new")
            .unwrap();
        assert!(start_res.is_err());

        assert!(
            state.start_locks[&ServiceId::Flux].try_lock().is_ok(),
            "Flux start lock must be released"
        );
        assert!(
            state.drive_mount_lock.try_lock().is_ok(),
            "drive_mount_lock must be free"
        );

        let services = state.services.read().await;
        assert_eq!(services[&ServiceId::Flux].status, ServiceStatus::Sleeping);
        assert_eq!(services[&ServiceId::Flux].progress.stage, BootStage::Idle);
        assert_eq!(services[&ServiceId::QwenVl].status, ServiceStatus::Running);
        drop(services);

        assert_ne!(
            state.get_drive_state().await.drive_status,
            DriveStatus::AuthRequired
        );

        let cmd_log = std::fs::read_to_string(&cmd_log_path).unwrap_or_default();
        let lines: Vec<&str> = cmd_log.lines().collect();
        assert!(
            !lines.iter().any(|l| l.starts_with("colab exec ")),
            "colab exec must NOT run after stop_service during colab new:\n{cmd_log}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("colab drivemount ")),
            "colab drivemount must NOT run after stop_service during colab new:\n{cmd_log}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("colab upload ")),
            "colab upload must NOT run after stop_service during colab new:\n{cmd_log}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("colab ssh ")),
            "colab ssh must NOT run after stop_service during colab new:\n{cmd_log}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("ssh ")),
            "ssh must NOT run after stop_service during colab new:\n{cmd_log}"
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_service_during_drivemount_pre_auth_aborts_without_entering_auth_required() {
        use std::os::unix::fs::PermissionsExt;
        let _path_guard = COLAB_PATH_LOCK.lock().await;

        for (qwen_running, stop_sleep_secs) in [(true, 0.0_f64), (false, 0.8_f64)] {
            let mock_colab = format!(
                r#"#!/usr/bin/env python3
import os, sys, time
base = os.path.dirname(os.path.abspath(__file__))
log_path = os.path.join(base, "commands.log")
with open(log_path, "a") as f:
    f.write("colab " + " ".join(sys.argv[1:]) + "\n")
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "sessions":
    print("[colab] No active sessions found on server.")
    sys.exit(0)
if cmd == "new":
    sys.exit(0)
if cmd == "exec":
    print('__COLAB_DRIVE_CHECK__{{"mounted": false}}')
    sys.exit(0)
if cmd == "drivemount":
    with open(os.path.join(base, "drivemount_started"), "w") as f:
        f.write("1")
    time.sleep(0.4)
    print('[colab] REQUIRED: Google Drive Authorization needed.\nPlease visit:\nhttps://accounts.google.com/o/oauth2/auth?mock=p5', flush=True)
    sys.stdin.readline()
    sys.exit(0)
if cmd in ("upload", "ssh"):
    time.sleep(2.0)
    sys.exit(0)
if cmd == "stop":
    if {stop_sleep_secs} > 0:
        time.sleep({stop_sleep_secs})
    sys.exit(0)
if cmd == "usage":
    print("Current balance: 100.00 compute units\nUsage rate: 1.00/hr\nActive assignments: 1")
    sys.exit(0)
sys.exit(0)
"#
            );
            let mock_guard = MockColabPathGuard::new(&mock_colab);
            let mock_ssh = r#"#!/usr/bin/env python3
import os, sys
log_path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "commands.log")
with open(log_path, "a") as f:
    f.write("ssh " + " ".join(sys.argv[1:]) + "\n")
sys.exit(0)
"#;
            let ssh_bin = mock_guard.dir.join("ssh");
            std::fs::write(&ssh_bin, mock_ssh).unwrap();
            std::fs::set_permissions(&ssh_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            let dm_started_path = mock_guard.dir.join("drivemount_started");
            let cmd_log_path = mock_guard.dir.join("commands.log");

            let cfg = crate::config::AppConfig {
                use_drive_cache: true,
                ..Default::default()
            };
            let state = AppState::new(cfg);
            if qwen_running {
                let mut services = state.services.write().await;
                let qwen = services.get_mut(&ServiceId::QwenVl).unwrap();
                qwen.status = ServiceStatus::Running;
                qwen.tunnel_connected = true;
            }

            let st_start = Arc::clone(&state);
            let start_handle = tokio::spawn(async move {
                start_service_interactive(&st_start, ServiceId::Flux, None, None, None).await
            });

            timeout(Duration::from_secs(5), async {
                while !dm_started_path.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("colab drivemount should start");

            let st_stop = Arc::clone(&state);
            let stop_handle = tokio::spawn(async move {
                stop_service(&st_stop, ServiceId::Flux).await
            });

            let start_res = timeout(Duration::from_secs(2), start_handle)
                .await
                .expect("start_service(Flux) must unblock immediately during drivemount pre-auth")
                .unwrap();
            assert!(start_res.is_err());

            timeout(Duration::from_secs(3), stop_handle)
                .await
                .expect("stop_service(Flux) should finish")
                .unwrap()
                .expect("stop_service(Flux) should succeed");

            assert_ne!(
                state.get_drive_state().await.drive_status,
                DriveStatus::AuthRequired,
                "drive_status must never enter AuthRequired after stop_service (qwen_running={qwen_running})"
            );
            assert_eq!(
                state.get_drive_state().await.drive_status,
                DriveStatus::Configured
            );
            assert!(
                state.drive_auth_tx.lock().await.is_none(),
                "drive_auth_tx must remain empty"
            );
            assert!(
                state.start_locks[&ServiceId::Flux].try_lock().is_ok(),
                "Flux start lock must be released"
            );
            assert!(
                state.drive_mount_lock.try_lock().is_ok(),
                "drive_mount_lock must be released"
            );

            let services = state.services.read().await;
            assert_eq!(services[&ServiceId::Flux].status, ServiceStatus::Sleeping);
            assert_eq!(services[&ServiceId::Flux].progress.stage, BootStage::Idle);
            if qwen_running {
                assert_eq!(services[&ServiceId::QwenVl].status, ServiceStatus::Running);
            }
            drop(services);

            let cmd_log = std::fs::read_to_string(&cmd_log_path).unwrap_or_default();
            let lines: Vec<&str> = cmd_log.lines().collect();
            assert!(
                !lines.iter().any(|l| l.starts_with("colab upload ")),
                "colab upload must NOT run:\n{cmd_log}"
            );
            assert!(
                !lines.iter().any(|l| l.starts_with("colab ssh ")),
                "colab ssh must NOT run:\n{cmd_log}"
            );
            assert!(
                !lines.iter().any(|l| l.starts_with("ssh ")),
                "ssh must NOT run:\n{cmd_log}"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_service_during_upload_aborts_before_ssh_and_tunnel() {
        use std::os::unix::fs::PermissionsExt;
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let mock_colab = r#"#!/usr/bin/env python3
import os, sys, time
base = os.path.dirname(os.path.abspath(__file__))
log_path = os.path.join(base, "commands.log")
with open(log_path, "a") as f:
    f.write("colab " + " ".join(sys.argv[1:]) + "\n")
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "sessions":
    print("[colab] No active sessions found on server.")
    sys.exit(0)
if cmd == "new":
    sys.exit(0)
if cmd == "upload":
    with open(os.path.join(base, "upload_started"), "w") as f:
        f.write("1")
    time.sleep(3.0)
    sys.exit(0)
if cmd == "ssh":
    sys.exit(0)
if cmd == "stop":
    sys.exit(0)
if cmd == "usage":
    print("Current balance: 100.00 compute units\nUsage rate: 1.00/hr\nActive assignments: 1")
    sys.exit(0)
sys.exit(0)
"#;
        let mock_guard = MockColabPathGuard::new(mock_colab);
        let mock_ssh = r#"#!/usr/bin/env python3
import os, sys
log_path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "commands.log")
with open(log_path, "a") as f:
    f.write("ssh " + " ".join(sys.argv[1:]) + "\n")
sys.exit(0)
"#;
        let ssh_bin = mock_guard.dir.join("ssh");
        std::fs::write(&ssh_bin, mock_ssh).unwrap();
        std::fs::set_permissions(&ssh_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let upload_started_path = mock_guard.dir.join("upload_started");
        let cmd_log_path = mock_guard.dir.join("commands.log");

        let cfg = crate::config::AppConfig {
            use_drive_cache: true,
            ..Default::default()
        };
        let state = AppState::new(cfg);

        let st_start = Arc::clone(&state);
        let start_handle = tokio::spawn(async move {
            start_service(&st_start, ServiceId::Flux).await
        });

        timeout(Duration::from_secs(5), async {
            while !upload_started_path.exists() {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("colab upload should start");

        timeout(Duration::from_secs(2), stop_service(&state, ServiceId::Flux))
            .await
            .expect("stop_service(Flux) should not hang")
            .expect("stop_service(Flux) should succeed");

        let start_res = timeout(Duration::from_secs(2), start_handle)
            .await
            .expect("start_service(Flux) must abort immediately during colab upload")
            .unwrap();
        assert!(start_res.is_err());

        assert!(
            state.start_locks[&ServiceId::Flux].try_lock().is_ok(),
            "Flux start lock must be released"
        );

        let services = state.services.read().await;
        assert_eq!(services[&ServiceId::Flux].status, ServiceStatus::Sleeping);
        assert_eq!(services[&ServiceId::Flux].progress.stage, BootStage::Idle);
        drop(services);

        let cmd_log = std::fs::read_to_string(&cmd_log_path).unwrap_or_default();
        assert!(!cmd_log.contains("drivemount"), "unattended start must skip consent");
        let lines: Vec<&str> = cmd_log.lines().collect();
        assert!(
            lines.iter().any(|l| l.starts_with("colab upload -s colabdash-flux")),
            "expected colab upload in log:\n{cmd_log}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("colab ssh ")),
            "colab ssh must NOT run after stop_service during colab upload:\n{cmd_log}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("ssh ")),
            "ssh tunnel must NOT run after stop_service during colab upload:\n{cmd_log}"
        );
    }

    #[test]
    fn colab_cli_and_proxy_command_inject_auth_adc_and_config() {
        let invoker = ColabInvoker::Native(PathBuf::from("/usr/local/bin/colab"));
        let ctx = ColabAccountContext {
            account_id: "acc_a".to_string(),
            authorized_user_path: PathBuf::from("/opt/colab-test/accts/acc_a/authorized_user.json"),
            sessions_path: PathBuf::from("/opt/colab-test/accts/acc_a/sessions.json"),
        };

        // Without auth -> legacy ProxyCommand without --auth or --config
        assert_eq!(
            invoker.proxy_command_for_session("colabdash-qwen_vl"),
            "/usr/local/bin/colab ssh --proxy-mode -s colabdash-qwen_vl"
        );
        // With auth -> --auth adc --config <sessions.json> BEFORE `ssh`
        assert_eq!(
            invoker.proxy_command_for_session_with_auth("colabdash-qwen_vl", Some(&ctx)),
            "/usr/local/bin/colab --auth adc --config /opt/colab-test/accts/acc_a/sessions.json ssh --proxy-mode -s colabdash-qwen_vl"
        );

        // apply_auth_to_command prepends --auth adc --config BEFORE subcommand and sets env
        let mut cmd = invoker.build_command();
        invoker.apply_auth_to_command(&mut cmd, Some(&ctx));
        cmd.args(["new", "-s", "colabdash-qwen_vl"]);
        let std_cmd = cmd.as_std();
        let args: Vec<String> = std_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "--auth",
                "adc",
                "--config",
                "/opt/colab-test/accts/acc_a/sessions.json",
                "new",
                "-s",
                "colabdash-qwen_vl",
            ]
        );
        let envs: std::collections::HashMap<String, String> = std_cmd
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        assert_eq!(
            envs.get("GOOGLE_APPLICATION_CREDENTIALS").map(String::as_str),
            Some("/opt/colab-test/accts/acc_a/authorized_user.json")
        );

        // None auth adds neither args nor GOOGLE_APPLICATION_CREDENTIALS
        let mut legacy_cmd = invoker.build_command();
        invoker.apply_auth_to_command(&mut legacy_cmd, None);
        legacy_cmd.args(["usage"]);
        let legacy_args: Vec<String> = legacy_cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(legacy_args, vec!["usage"]);
        assert!(!legacy_cmd
            .as_std()
            .get_envs()
            .any(|(k, _)| k == "GOOGLE_APPLICATION_CREDENTIALS"));

        // Windows WSL path + WSLENV helpers
        assert_eq!(
            windows_path_to_wsl(std::path::Path::new(r"C:\Work\dev\accounts\acc_a\sessions.json")),
            "/mnt/c/Work/dev/accounts/acc_a/sessions.json"
        );
        assert_eq!(
            merge_wslenv(None, "GOOGLE_APPLICATION_CREDENTIALS"),
            "GOOGLE_APPLICATION_CREDENTIALS"
        );
        assert_eq!(
            merge_wslenv(
                Some("PATH/l:GOOGLE_APPLICATION_CREDENTIALS"),
                "GOOGLE_APPLICATION_CREDENTIALS"
            ),
            "PATH/l:GOOGLE_APPLICATION_CREDENTIALS"
        );
        assert_eq!(
            merge_wslenv(Some("HOME/p"), "GOOGLE_APPLICATION_CREDENTIALS"),
            "HOME/p:GOOGLE_APPLICATION_CREDENTIALS"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stop_service_and_kill_all_preserve_configured_when_drive_enabled() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let mock_colab = r#"#!/usr/bin/env python3
import sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "sessions":
    print("[colab] No active sessions found on server.")
    sys.exit(0)
if cmd == "usage":
    print("Current balance: 100.00 compute units\nUsage rate: 0.00/hr\nActive assignments: 0")
    sys.exit(0)
sys.exit(0)
"#;
        let _mock_guard = MockColabPathGuard::new(mock_colab);

        // With use_drive_cache=true, stopping last active service or kill_all_vms sets Configured
        let state_enabled = AppState::new(crate::config::AppConfig {
            use_drive_cache: true,
            ..Default::default()
        });
        assert_eq!(
            state_enabled.get_drive_state().await.drive_status,
            DriveStatus::Configured
        );
        {
            let mut svcs = state_enabled.services.write().await;
            svcs.get_mut(&ServiceId::QwenVl).unwrap().status = ServiceStatus::Running;
        }
        state_enabled
            .set_drive_state(DriveStatus::Mounted, None, None, None)
            .await;

        stop_service_inner(&state_enabled, ServiceId::QwenVl, false)
            .await
            .unwrap();
        assert_eq!(
            state_enabled.get_drive_state().await.drive_status,
            DriveStatus::Configured
        );

        state_enabled
            .set_drive_state(DriveStatus::Mounted, None, None, None)
            .await;
        kill_all_vms(&state_enabled).await.unwrap();
        assert_eq!(
            state_enabled.get_drive_state().await.drive_status,
            DriveStatus::Configured
        );

        // With use_drive_cache=false, stopping/kill_all sets Disabled
        let state_disabled = AppState::new(crate::config::AppConfig {
            use_drive_cache: false,
            ..Default::default()
        });
        state_disabled
            .set_drive_state(DriveStatus::Mounted, None, None, None)
            .await;
        kill_all_vms(&state_disabled).await.unwrap();
        assert_eq!(
            state_disabled.get_drive_state().await.drive_status,
            DriveStatus::Disabled
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn check_setup_for_state_reports_accounts_drive_and_onboarding_fields() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let mock_colab = r#"#!/usr/bin/env python3
import sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "version":
    print("Version: 0.9.1")
    sys.exit(0)
if cmd == "usage":
    print("Current balance: 50.00 compute units\nUsage rate: 0.00/hr\nActive assignments: 0")
    sys.exit(0)
sys.exit(0)
"#;
        let _mock_guard = MockColabPathGuard::new(mock_colab);

        let root = std::env::temp_dir().join(format!("colab-setup-state-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let store = crate::accounts::AccountsStore::load_from_dir(root.clone());
        let cfg = crate::config::AppConfig {
            use_drive_cache: true,
            drive_cache_path: "/content/drive/MyDrive/my-cache".to_string(),
            onboarding_dismissed: true,
            ..Default::default()
        };
        let state = AppState::new_with_accounts(cfg, store);
        state
            .upsert_account_record(
                crate::accounts::AccountRecord {
                    id: "acc_1".to_string(),
                    email: "u@example.com".to_string(),
                    label: "User".to_string(),
                    added_at: "2026-11-29T00:00:00Z".to_string(),
                    last_usage: None,
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap();

        let status = check_setup_for_state(&state).await;
        assert!(status.cli_found);
        assert_eq!(status.cli_version.as_deref(), Some("0.9.1"));
        assert_eq!(status.accounts_count, 1);
        assert!(status.use_drive_cache);
        assert_eq!(status.drive_status, DriveStatus::Configured);
        assert_eq!(status.drive_cache_path, "/content/drive/MyDrive/my-cache");
        assert!(status.onboarding_dismissed);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    struct EnvVarGuard {
        saved: Vec<(String, Option<std::ffi::OsString>)>,
    }

    #[cfg(unix)]
    impl EnvVarGuard {
        fn set(vars: &[(&str, Option<&str>)]) -> Self {
            let mut saved = Vec::with_capacity(vars.len());
            for &(k, v) in vars {
                saved.push((k.to_string(), std::env::var_os(k)));
                match v {
                    Some(val) => std::env::set_var(k, val),
                    None => std::env::remove_var(k),
                }
            }
            Self { saved }
        }
    }

    #[cfg(unix)]
    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            for (k, prev) in self.saved.drain(..) {
                match prev {
                    Some(v) => std::env::set_var(&k, v),
                    None => std::env::remove_var(&k),
                }
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_colab_streaming_detaches_tty_and_strips_askpass_env() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let _env_guard = EnvVarGuard::set(&[
            ("DISPLAY", Some(":99")),
            ("SSH_ASKPASS", Some("/usr/bin/bad-askpass")),
            ("SSH_ASKPASS_REQUIRE", Some("force")),
            ("GIT_TERMINAL_PROMPT", Some("1")),
        ]);

        let mock_colab = r#"#!/usr/bin/env python3
import os, sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd != "ssh":
    sys.exit(0)
try:
    with open('/dev/tty'):
        print('UNEXPECTED_TTY_OPEN', file=sys.stderr)
        sys.exit(2)
except OSError:
    pass
assert os.environ.get('SSH_ASKPASS_REQUIRE') == 'never', os.environ.get('SSH_ASKPASS_REQUIRE')
assert os.environ.get('SSH_ASKPASS') == '', repr(os.environ.get('SSH_ASKPASS'))
assert os.environ.get('GIT_TERMINAL_PROMPT') == '0', repr(os.environ.get('GIT_TERMINAL_PROMPT'))
assert 'DISPLAY' not in os.environ, f"DISPLAY should be stripped, got {os.environ.get('DISPLAY')}"
print('detached_ok')
sys.exit(0)
"#;
        let _mock_guard = MockColabPathGuard::new(mock_colab);

        let state = AppState::new(crate::config::AppConfig::default());
        {
            let mut svcs = state.services.write().await;
            svcs.get_mut(&ServiceId::QwenVl).unwrap().status = ServiceStatus::Starting;
        }
        let args = vec!["ssh".to_string(), "-s".to_string(), "colabdash-qwen_vl".to_string()];
        run_colab_streaming(&state, ServiceId::QwenVl, &args, 5)
            .await
            .expect("detached ssh streaming should succeed with sanitized env");
    }

    #[test]
    fn colab_args_with_identity_only_touches_ssh_with_a_managed_key() {
        let ssh = ["ssh", "-s", "sess", "--", "true"];
        assert_eq!(
            colab_args_with_identity(&ssh, Some("/k/id_ed25519")),
            ["ssh", "--identity", "/k/id_ed25519", "-s", "sess", "--", "true"]
        );
        // The user's own key: the CLI finds it itself, argv stays as it was.
        assert_eq!(colab_args_with_identity(&ssh, None), ssh);
        let exec = ["exec", "-s", "sess"];
        assert_eq!(colab_args_with_identity(&exec, Some("/k")), exec);
        let explicit = vec!["ssh".to_string(), "--identity".to_string(), "/x".to_string()];
        assert_eq!(colab_args_with_identity(&explicit, Some("/k")), explicit);
        assert!(colab_args_with_identity::<&str>(&[], Some("/k")).is_empty());
    }

    #[test]
    fn proxy_command_for_tunnel_passes_the_managed_key() {
        let invoker = ColabInvoker::Native(PathBuf::from("/usr/bin/colab"));
        assert_eq!(
            invoker.proxy_command_for_tunnel("s1", None, None),
            invoker.proxy_command_for_session("s1")
        );
        assert_eq!(
            invoker.proxy_command_for_tunnel(
                "s1",
                None,
                Some(std::path::Path::new("/cfg/colab-dashboard/ssh/id_ed25519"))
            ),
            "/usr/bin/colab ssh --identity /cfg/colab-dashboard/ssh/id_ed25519 --proxy-mode -s s1"
        );
        assert_eq!(
            invoker.proxy_command_for_tunnel("s1", None, Some(std::path::Path::new("/my cfg/k"))),
            "/usr/bin/colab ssh --identity \"/my cfg/k\" --proxy-mode -s s1"
        );
    }

    #[test]
    fn managed_ssh_identity_is_generated_once_and_reused() {
        if std::process::Command::new("ssh-keygen").arg("-?").output().is_err() {
            return; // OpenSSH is not installed on this machine.
        }
        let root = std::env::temp_dir().join(format!("colab-appkey-{}", uuid::Uuid::new_v4()));
        let dir = root.join("ssh");
        let key = ensure_managed_ssh_identity_in(&dir, "ssh-keygen").unwrap();
        assert_eq!(key, dir.join("id_ed25519"));
        assert!(dir.join("id_ed25519.pub").is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&key), 0o600);
        }
        let first = std::fs::read(&key).unwrap();
        let again = ensure_managed_ssh_identity_in(&dir, "ssh-keygen").unwrap();
        assert_eq!(std::fs::read(again).unwrap(), first, "an existing key must be reused");

        // A leftover half pair is replaced by a complete one, and no staging dir stays behind.
        std::fs::remove_file(dir.join("id_ed25519.pub")).unwrap();
        let regenerated = ensure_managed_ssh_identity_in(&dir, "ssh-keygen").unwrap();
        assert!(dir.join("id_ed25519.pub").is_file());
        assert_ne!(std::fs::read(regenerated).unwrap(), first);
        let entries: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, [std::ffi::OsString::from("ssh")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn managed_ssh_identity_reports_a_missing_keygen() {
        let root = std::env::temp_dir().join(format!("colab-appkey-{}", uuid::Uuid::new_v4()));
        let err = ensure_managed_ssh_identity_in(&root.join("ssh"), "/definitely/missing/ssh-keygen")
            .unwrap_err();
        assert!(err.contains("ssh-keygen -t ed25519"), "{err}");
        assert!(!root.join("ssh").exists());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0, "staging dir must be removed");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tunnel_respawn_budget_counts_consecutive_spawns() {
        // 1 = only the first spawn so far (also the value after every healthy response).
        assert!(tunnel_respawn_allowed(1));
        assert!(tunnel_respawn_allowed(MAX_TUNNEL_SPAWN_ATTEMPTS - 1));
        assert!(!tunnel_respawn_allowed(MAX_TUNNEL_SPAWN_ATTEMPTS));
        assert!(!tunnel_respawn_allowed(MAX_TUNNEL_SPAWN_ATTEMPTS + 1));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_colab_streaming_masks_hf_token_in_log_and_error_but_not_in_argv() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        const TOKEN: &str = "hf_AbCdEf123456789";
        // Exit 0 only when the real token arrived in argv, so a masked argv fails differently.
        let mock_colab = r#"#!/usr/bin/env python3
import sys
sys.exit(3 if "hf_AbCdEf123456789" in sys.argv[-1] else 4)
"#;
        let _mock_guard = MockColabPathGuard::new(mock_colab);

        let state = AppState::new(crate::config::AppConfig {
            hf_token: Some(TOKEN.to_string()),
            ..Default::default()
        });
        {
            let mut svcs = state.services.write().await;
            svcs.get_mut(&ServiceId::QwenVl).unwrap().status = ServiceStatus::Starting;
        }
        let env = build_worker_env_parts(
            ServiceId::QwenVl,
            "m",
            "org/model",
            8000,
            Some(TOKEN),
            None,
            Vec::new(),
        );
        let remote_cmd = build_remote_launch_command(
            ServiceId::QwenVl,
            "/content/qwen_vl_server.py",
            8000,
            "org/model",
            "fastapi",
            &env,
            "",
        );
        assert!(remote_cmd.contains(TOKEN));
        let args: Vec<String> = ["ssh", "-s", "colabdash-qwen_vl", "--", "bash", "-lc"]
            .iter()
            .map(|s| s.to_string())
            .chain([remote_cmd])
            .collect();

        let err = run_colab_streaming(&state, ServiceId::QwenVl, &args, 5)
            .await
            .expect_err("the mock exits non-zero");
        assert!(err.contains("exited with status exit status: 3"), "{err}");
        assert!(!err.contains("AbCdEf123456789"), "{err}");
        assert!(err.contains("HF_TOKEN="), "{err}");

        let logs = state.get_logs(Some(ServiceId::QwenVl), None).await;
        let launch = logs
            .iter()
            .find(|l| l.message.starts_with("$ colab ssh"))
            .expect("the command line is logged");
        assert!(launch.message.contains("<REDACTED_HF_TOKEN>"), "{}", launch.message);
        assert!(logs.iter().all(|l| !l.message.contains("AbCdEf123456789")));
    }

    #[cfg(unix)]
    #[test]
    fn remote_launch_command_closes_inherited_fds_above_2() {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        use std::os::unix::net::UnixStream;
        use std::os::unix::process::CommandExt;

        let built = build_remote_launch_command(
            ServiceId::QwenVl,
            "/content/qwen_vl_server.py",
            8000,
            "Qwen/Qwen2.5-VL-7B-Instruct",
            "fastapi",
            &["PORT=8000".to_string()],
            "",
        );
        assert!(built.contains("/proc/$$/fd"));
        assert!(built.contains("exec ${fd}>&-"));

        let temp_dir = std::env::temp_dir().join(format!("colab-fd-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let pid_file = temp_dir.join("worker.pid");
        let log_file = temp_dir.join("worker.log");

        let (mut reader, writer) = UnixStream::pair().unwrap();
        reader
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let write_fd = writer.as_raw_fd();

        let inner = format!("{REMOTE_FD_CLEANUP}; sleep 10");
        let cmd_str = format!(
            "{{ mkdir -p {dir} && PIDFILE={pid} && if [ -f \"$PIDFILE\" ]; then kill \"$(cat \"$PIDFILE\")\" 2>/dev/null || true; rm -f \"$PIDFILE\"; fi; }} || exit 1; setsid nohup bash -c {inner_escaped} </dev/null >{log} 2>&1 & echo $! > \"$PIDFILE\"; disown $! 2>/dev/null || true",
            dir = shell_escape_single(&temp_dir.display().to_string()),
            pid = shell_escape_single(&pid_file.display().to_string()),
            inner_escaped = shell_escape_single(&inner),
            log = shell_escape_single(&log_file.display().to_string()),
        );

        let mut cmd = std::process::Command::new("bash");
        cmd.args(["-lc", &cmd_str]);
        unsafe {
            cmd.pre_exec(move || {
                extern "C" {
                    fn dup2(oldfd: std::os::raw::c_int, newfd: std::os::raw::c_int) -> std::os::raw::c_int;
                }
                if dup2(write_fd, 7) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }

        let mut child = cmd.spawn().expect("bash launch should spawn");
        drop(writer);
        let status = child.wait().expect("bash launch should exit");
        assert!(status.success());

        let started = std::time::Instant::now();
        let mut buf = Vec::new();
        reader
            .read_to_end(&mut buf)
            .expect("reader should hit EOF promptly because inherited FD 7 was closed");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "EOF took too long ({:?}); inherited FD 7 leaked to background child",
            started.elapsed()
        );

        if let Ok(pid_raw) = std::fs::read_to_string(&pid_file) {
            if let Ok(pid) = pid_raw.trim().parse::<i32>() {
                let _ = std::process::Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status();
            }
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn launch_worker_retries_ssh_failure_and_recovers() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let temp_dir = std::env::temp_dir().join(format!("colab-retry-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let count_file = temp_dir.join("attempts.txt");
        let count_file_str = count_file.display().to_string();

        // Force `colab exec` to fail so the SSH fallback retry path is exercised deterministically.
        let mock_colab = format!(
            r#"#!/usr/bin/env python3
import sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "exec":
    print("exec disabled for ssh fallback test", file=sys.stderr)
    sys.exit(1)
if cmd != "ssh":
    sys.exit(0)
cf = {count_file_repr}
with open(cf, "a") as f:
    f.write(cmd + "\n")
lines = open(cf).read().splitlines()
if len(lines) == 1:
    print("Bad gateway (HTTP 502): the runtime's local sshd is unreachable.", file=sys.stderr)
    sys.exit(1)
sys.exit(0)
"#,
            count_file_repr = serde_json::to_string(&count_file_str).unwrap(),
        );
        let _mock_guard = MockColabPathGuard::new(&mock_colab);

        let state = AppState::new(crate::config::AppConfig::default());
        {
            let mut svcs = state.services.write().await;
            svcs.get_mut(&ServiceId::QwenVl).unwrap().status = ServiceStatus::Starting;
        }

        launch_remote_worker(RemoteWorkerLaunchParams {
            state: &state,
            service: ServiceId::QwenVl,
            session_name: "colabdash-qwen_vl",
            remote_script: "/content/qwen_vl_server.py",
            remote_port: 8001,
            hf_repo: "Qwen/Qwen2.5-VL-7B-Instruct",
            pip_pkgs: "fastapi",
            env_parts: &["PORT=8001".to_string()],
            cache_flag: "",
            auth: None,
        })
        .await
        .expect("second ssh fallback attempt should recover");

        let recorded = std::fs::read_to_string(&count_file).unwrap();
        assert_eq!(recorded.lines().collect::<Vec<_>>(), vec!["ssh", "ssh"]);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn launch_worker_falls_back_to_colab_exec_on_ssh_timeout_and_bounds_double_failure() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let temp_dir = std::env::temp_dir().join(format!("colab-exec-fb-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let sleep_pid_file = temp_dir.join("sleep_child.pid");
        let exec_script_file = temp_dir.join("exec_stdin.py");
        let calls_file = temp_dir.join("calls.txt");
        let exec_fail_flag = temp_dir.join("exec_fail.flag");

        let _env_guard = EnvVarGuard::set(&[("COLAB_SSH_LAUNCH_TIMEOUT_SECS", Some("1"))]);

        let mock_colab = format!(
            r#"#!/usr/bin/env python3
import os, subprocess, sys, time
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd not in ("ssh", "exec"):
    sys.exit(0)
calls_file = {calls_file_repr}
sleep_pid_file = {sleep_pid_file_repr}
exec_script_file = {exec_script_file_repr}
exec_fail_flag = {exec_fail_flag_repr}
with open(calls_file, "a") as f:
    f.write(cmd + "\n")
if cmd == "ssh":
    child = subprocess.Popen(["sleep", "15"])
    with open(sleep_pid_file, "w") as pf:
        pf.write(str(child.pid))
    time.sleep(5)
    sys.exit(0)
if cmd == "exec":
    body = sys.stdin.read()
    with open(exec_script_file, "w") as sf:
        sf.write(body)
    if os.path.exists(exec_fail_flag):
        print("exec failed", file=sys.stderr)
        sys.exit(1)
    print("__COLAB_EXEC_LAUNCH__4242")
    sys.exit(0)
sys.exit(0)
"#,
            calls_file_repr = serde_json::to_string(&calls_file.display().to_string()).unwrap(),
            sleep_pid_file_repr =
                serde_json::to_string(&sleep_pid_file.display().to_string()).unwrap(),
            exec_script_file_repr =
                serde_json::to_string(&exec_script_file.display().to_string()).unwrap(),
            exec_fail_flag_repr =
                serde_json::to_string(&exec_fail_flag.display().to_string()).unwrap(),
        );
        let _mock_guard = MockColabPathGuard::new(&mock_colab);

        let state = AppState::new(crate::config::AppConfig::default());
        {
            let mut svcs = state.services.write().await;
            svcs.get_mut(&ServiceId::QwenVl).unwrap().status = ServiceStatus::Starting;
        }

        // Case 1: Primary `colab exec` succeeds immediately without touching SSH
        let t0 = std::time::Instant::now();
        launch_remote_worker(RemoteWorkerLaunchParams {
            state: &state,
            service: ServiceId::QwenVl,
            session_name: "colabdash-qwen_vl",
            remote_script: "/content/qwen_vl_server.py",
            remote_port: 8001,
            hf_repo: "Qwen/Qwen2.5-VL-7B-Instruct",
            pip_pkgs: "fastapi",
            env_parts: &["PORT=8001".to_string()],
            cache_flag: "",
            auth: None,
        })
        .await
        .expect("primary colab exec should succeed directly");
        assert!(t0.elapsed() < Duration::from_secs(3));

        let calls = std::fs::read_to_string(&calls_file).unwrap();
        assert_eq!(calls.lines().collect::<Vec<_>>(), vec!["exec"]);
        let captured_exec = std::fs::read_to_string(&exec_script_file).unwrap();
        assert!(captured_exec.contains("start_new_session=True"));
        assert!(captured_exec.contains("qwen_vl_server.py"));

        // Case 2: Both exec fail and SSH timeout -> bounded error naming both & kills ssh descendant
        std::fs::write(&exec_fail_flag, "1").unwrap();
        let _ = std::fs::write(&calls_file, "");
        let t1 = std::time::Instant::now();
        let err = launch_remote_worker(RemoteWorkerLaunchParams {
            state: &state,
            service: ServiceId::QwenVl,
            session_name: "colabdash-qwen_vl",
            remote_script: "/content/qwen_vl_server.py",
            remote_port: 8001,
            hf_repo: "Qwen/Qwen2.5-VL-7B-Instruct",
            pip_pkgs: "fastapi",
            env_parts: &["PORT=8001".to_string()],
            cache_flag: "",
            auth: None,
        })
        .await
        .expect_err("double failure should return error");
        assert!(t1.elapsed() < Duration::from_secs(5));
        assert!(err.contains("colab exec failed: exec failed"), "unexpected err: {err}");
        assert!(err.contains("timed out after 1s"), "unexpected err: {err}");

        // Verify the timed-out ssh child's `sleep 15` descendant was killed by kill_child_group
        tokio::time::sleep(Duration::from_millis(50)).await;
        let leaked_pid: i32 = std::fs::read_to_string(&sleep_pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let still_alive = std::process::Command::new("kill")
            .args(["-0", &leaked_pid.to_string()])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(!still_alive, "timed-out ssh sleep child {leaked_pid} leaked!");

        assert!(!exec_launch_succeeded("", ""));
        assert!(!exec_launch_succeeded("ok", "Traceback (most recent call last):"));
        assert!(exec_launch_succeeded("__COLAB_EXEC_LAUNCH__99\n", ""));
        assert!(exec_launch_succeeded("ok\n", ""));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn extract_vm_resources_handles_nested_flat_partial_h100_and_legacy_vram_gb() {
        // 1. Nested worker payload
        let nested: WorkerHealthResponse = serde_json::from_str(
            r#"{
                "status": "ok",
                "loaded": true,
                "vram_gb": 24.0,
                "resources": {
                    "gpu_name": "NVIDIA L4",
                    "gpu_model": "NVIDIA L4",
                    "vram_used_mb": 8704.0,
                    "vram_total_mb": 24576.0,
                    "vram_used_gb": 8.5,
                    "vram_total_gb": 24.0,
                    "ram_used_mb": 12288.0,
                    "ram_total_mb": 54272.0,
                    "disk_used_gb": 32.5,
                    "disk_total_gb": 200.0,
                    "cpu_cores": 12
                }
            }"#,
        )
        .unwrap();
        let res_nested = extract_vm_resources_from_health(&nested).unwrap();
        assert_eq!(res_nested.gpu_model.as_deref(), Some("NVIDIA L4"));
        assert_eq!(res_nested.gpu_name.as_deref(), Some("NVIDIA L4"));
        assert_eq!(res_nested.vram_used_mb, Some(8704.0));
        assert_eq!(res_nested.vram_total_mb, Some(24576.0));
        assert_eq!(res_nested.ram_total_gb, Some(53.0));
        assert_eq!(res_nested.cpu_cores, Some(12));

        // 2. Top-level MockHealthServer partial/null/zero payload (T2-F13-02)
        let partial: WorkerHealthResponse = serde_json::from_str(
            r#"{
                "status": "ok",
                "service": "qwen_vl",
                "loaded": true,
                "gpu_name": "NVIDIA T4",
                "vram_used_mb": 0,
                "vram_total_mb": 0,
                "ram_used_mb": null,
                "disk_total_gb": 0,
                "cpu_cores": null
            }"#,
        )
        .unwrap();
        let res_partial = extract_vm_resources_from_health(&partial).unwrap();
        assert_eq!(res_partial.gpu_model.as_deref(), Some("NVIDIA T4"));
        assert_eq!(res_partial.vram_used_mb, Some(0.0));
        assert_eq!(res_partial.vram_total_mb, Some(0.0));
        assert_eq!(res_partial.ram_used_mb, None);
        assert_eq!(res_partial.disk_total_gb, Some(0.0));
        assert_eq!(res_partial.cpu_cores, None);

        // 3. Top-level H100 payload + float cpu_cores (T2-F13-03)
        let h100: WorkerHealthResponse = serde_json::from_str(
            r#"{
                "status": "ok",
                "loaded": true,
                "gpu_name": "NVIDIA H100 80GB HBM3",
                "vram_used_mb": 81715.2,
                "vram_total_mb": 81920.0,
                "vram_used_gb": 79.8,
                "vram_total_gb": 80.0,
                "ram_used_mb": 130560.0,
                "ram_total_mb": 131072.0,
                "ram_used_gb": 127.5,
                "ram_total_gb": 128.0,
                "disk_used_gb": 239.9,
                "disk_total_gb": 240.0,
                "cpu_cores": 64.0
            }"#,
        )
        .unwrap();
        let res_h100 = extract_vm_resources_from_health(&h100).unwrap();
        assert_eq!(
            res_h100.gpu_model.as_deref(),
            Some("NVIDIA H100 80GB HBM3")
        );
        assert_eq!(res_h100.vram_used_gb, Some(79.8));
        assert_eq!(res_h100.vram_total_gb, Some(80.0));
        assert_eq!(res_h100.disk_used_gb, Some(239.9));
        assert_eq!(res_h100.cpu_cores, Some(64));

        // 4. CPU worker with legacy `vram_gb: 0.0` must NOT synthesize `vram_total_mb: 0.0`
        let cpu_worker: WorkerHealthResponse = serde_json::from_str(
            r#"{
                "status": "ok",
                "loaded": true,
                "vram_gb": 0.0,
                "resources": {
                    "gpu_name": null,
                    "vram_used_mb": null,
                    "vram_total_mb": null,
                    "ram_used_mb": 4096.0,
                    "ram_total_mb": 16384.0,
                    "disk_used_gb": 10.0,
                    "disk_total_gb": 100.0,
                    "cpu_cores": 8
                }
            }"#,
        )
        .unwrap();
        let res_cpu = extract_vm_resources_from_health(&cpu_worker).unwrap();
        assert_eq!(res_cpu.gpu_model, None);
        assert_eq!(res_cpu.vram_total_mb, None);
        assert_eq!(res_cpu.vram_total_gb, None);
        assert_eq!(res_cpu.ram_total_mb, Some(16384.0));
        assert_eq!(res_cpu.cpu_cores, Some(8));

        // 5. Legacy `vram_gb > 0` fallback when explicit total fields are absent
        let legacy_gpu: WorkerHealthResponse = serde_json::from_str(
            r#"{"status":"ok","loaded":true,"vram_gb":24.0}"#,
        )
        .unwrap();
        let res_legacy = extract_vm_resources_from_health(&legacy_gpu).unwrap();
        assert_eq!(res_legacy.vram_total_gb, Some(24.0));
        assert_eq!(res_legacy.vram_total_mb, Some(24576.0));

        // 6. Bare health returns None
        let bare: WorkerHealthResponse = serde_json::from_str(r#"{"status":"ok"}"#).unwrap();
        assert_eq!(extract_vm_resources_from_health(&bare), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stop_services_stops_selected_subset_and_preserves_remaining_resources() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let _mock_guard = MockColabPathGuard::new(
            r#"#!/usr/bin/env python3
import json, sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "sessions":
    print(json.dumps([]))
elif cmd == "usage":
    print(json.dumps({"balance": 90.0, "rate": 1.0, "assignments": 1}))
sys.exit(0)
"#,
        );

        let state = AppState::new(crate::config::AppConfig::default());
        let sample_res = |gpu: &str| VmResources {
            gpu_name: Some(gpu.to_string()),
            gpu_model: Some(gpu.to_string()),
            vram_used_mb: Some(4096.0),
            vram_total_mb: Some(16384.0),
            cpu_cores: Some(8),
            ..Default::default()
        };
        {
            let mut svcs = state.services.write().await;
            for (svc, gpu) in [
                (ServiceId::QwenVl, "NVIDIA A100-SXM4-80GB"),
                (ServiceId::Flux, "NVIDIA L4"),
                (ServiceId::TtsTr, "Tesla T4"),
            ] {
                let rt = svcs.get_mut(&svc).unwrap();
                rt.status = ServiceStatus::Running;
                rt.tunnel_connected = true;
                rt.resources = Some(sample_res(gpu));
            }
        }

        // Empty list is a safe no-op
        stop_services(&state, vec![]).await.unwrap();

        // Stop subset (with duplicate entry to test dedup)
        stop_services(&state, vec![ServiceId::Flux, ServiceId::TtsTr, ServiceId::Flux])
            .await
            .unwrap();

        let svcs = state.services.read().await;
        assert_eq!(svcs[&ServiceId::Flux].status, ServiceStatus::Sleeping);
        assert_eq!(svcs[&ServiceId::Flux].resources, None);
        assert_eq!(svcs[&ServiceId::TtsTr].status, ServiceStatus::Sleeping);
        assert_eq!(svcs[&ServiceId::TtsTr].resources, None);

        assert_eq!(svcs[&ServiceId::QwenVl].status, ServiceStatus::Running);
        assert_eq!(
            svcs[&ServiceId::QwenVl]
                .resources
                .as_ref()
                .and_then(|r| r.gpu_model.as_deref()),
            Some("NVIDIA A100-SXM4-80GB")
        );
    }

    #[test]
    fn format_stop_failures_reports_all_partial_batch_errors() {
        let out = format_stop_failures(&[
            (ServiceId::QwenVl, Ok(())),
            (ServiceId::Flux, Err("timeout".into())),
            (ServiceId::TtsTr, Err("tunnel dead".into())),
        ]);
        let msg = out.expect("must report aggregated failures");
        assert!(msg.contains("flux: timeout"), "{msg}");
        assert!(msg.contains("tts_tr: tunnel dead"), "{msg}");
        assert!(!msg.contains("qwen_vl"), "{msg}");
        assert_eq!(
            format_stop_failures(&[(ServiceId::QwenVl, Ok(()))]),
            None
        );
    }

    #[test]
    fn gpu_provision_plan_skips_occupied_gpus_and_classifies_412_and_503() {
        let all = vec![
            GpuType::H100,
            GpuType::G4,
            GpuType::A100,
            GpuType::L4,
            GpuType::T4,
        ];
        // No fallback GPUs selected: the requested GPU only (High-RAM -> Standard). A start must
        // never move to a costlier accelerator such as H100 on its own.
        assert_eq!(
            build_gpu_provision_plan(GpuType::A100, true, Some(&all), &[], &[]),
            vec![(GpuType::A100, true), (GpuType::A100, false)]
        );
        // A100 held by another session and nothing else allowed: still only A100 (the round
        // loop keeps waiting and the user can approve another GPU meanwhile).
        assert_eq!(
            build_gpu_provision_plan(GpuType::A100, true, Some(&all), &[GpuType::A100], &[]),
            vec![(GpuType::A100, false)]
        );
        // A100 held by another session: go straight to the approved fallbacks, in the user's order.
        assert_eq!(
            build_gpu_provision_plan(
                GpuType::A100,
                true,
                Some(&all),
                &[GpuType::A100],
                &[GpuType::H100, GpuType::L4]
            ),
            vec![(GpuType::H100, false), (GpuType::L4, false)]
        );
        // Fallbacks are exactly the user-selected GPUs; ineligible and duplicate ones are dropped.
        assert_eq!(
            build_gpu_provision_plan(GpuType::A100, false, Some(&all), &[], &[GpuType::L4]),
            vec![(GpuType::A100, false), (GpuType::L4, false)]
        );
        assert_eq!(
            build_gpu_provision_plan(
                GpuType::A100,
                false,
                Some(&[GpuType::A100, GpuType::L4]),
                &[],
                &[GpuType::H100, GpuType::L4, GpuType::L4, GpuType::A100]
            ),
            vec![(GpuType::A100, false), (GpuType::L4, false)]
        );
        // Single-shape L4, H100, and G4 never emit high_mem=true
        assert_eq!(
            build_gpu_provision_plan(
                GpuType::L4,
                true,
                Some(&[GpuType::L4, GpuType::T4]),
                &[],
                &[GpuType::T4]
            ),
            vec![(GpuType::L4, false), (GpuType::T4, false)]
        );
        assert_eq!(
            build_gpu_provision_plan(GpuType::H100, true, Some(&[GpuType::H100, GpuType::G4]), &[], &[]),
            vec![(GpuType::H100, false)]
        );
        assert!(!build_colab_new_args("s", "H100", true).contains(&"--high-mem".to_string()));
        assert!(!build_colab_new_args("s", "G4", true).contains(&"--high-mem".to_string()));
        assert!(build_colab_new_args("s", "A100", true).contains(&"--high-mem".to_string()));

        assert!(is_retriable_assign_error("HTTP 503 Service Unavailable"));
        assert!(is_retriable_assign_error("HTTP 412 Precondition Failed"));
        assert!(is_retriable_assign_error(
            "[colab] Allocation refused (precondition failed). This can mean too many active sessions"
        ));
        assert!(is_retriable_assign_error("HTTP 502 Bad Gateway"));
        assert!(is_retriable_assign_error("`colab new` timed out after 90s"));
        assert!(!is_retriable_assign_error("HTTP 401 invalid_grant"));

        // HTTP 400 "Backend rejected accelerator" with high_mem=true -> RejectedShape, NOT QuotaExceeded
        assert_eq!(
            classify_assign_error(
                "[colab] Backend rejected accelerator 'H100'. You may not have quota or entitlement",
                true,
                Some(4892.5)
            ),
            AssignErrorKind::RejectedShape
        );
        assert_eq!(
            classify_assign_error(
                "[colab] Backend rejected accelerator 'H100'. You may not have quota or entitlement",
                false,
                Some(4892.5)
            ),
            AssignErrorKind::RejectedAccelerator
        );
        let msg = format_colab_provision_error_detailed(
            "H100",
            false,
            "[colab] Backend rejected accelerator 'H100'. You may not have quota or entitlement",
            Some(4892.5),
        );
        assert!(msg.contains("400") && msg.contains("4892.5 CU"));
        assert!(!msg.contains("Check CU balance"));
        assert!(format_colab_provision_error("A100", false, "HTTP 412").contains("412"));

        let noisy = "[0;32m---> 97[0;31m return _mount( | [0m[1;32m 272[0m [0;31mValueError[0m: mount failed";
        let cleaned = format_drive_mount_error(noisy);
        assert!(!cleaned.contains("[0;32m"));
        assert!(!cleaned.contains("[0;31m"));
        assert!(cleaned.contains("without the Drive cache"), "{cleaned}");
    }

    // ---- Fault injection: subprocess resilience (pipes, stdin, stop failures) ----

    #[cfg(unix)]
    fn pid_is_alive(pid: u32) -> bool {
        // A killed descendant is reparented to init/a subreaper and stays a zombie until that
        // process reaps it, which can take a while on a loaded machine; `kill -0` alone would
        // still count it as alive.
        #[cfg(target_os = "linux")]
        {
            match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Ok(stat) => !stat.contains(") Z "),
                Err(_) => false,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            std::process::Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        }
    }

    /// Polls until `pid` is gone (or a zombie), for at most `limit`.
    #[cfg(unix)]
    async fn pid_dies_within(pid: u32, limit: Duration) -> bool {
        let deadline = std::time::Instant::now() + limit;
        loop {
            if !pid_is_alive(pid) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Mock `colab` whose subcommands exit immediately but leave a descendant (`sleep 30`)
    /// holding the inherited stdout/stderr pipes. The descendant's PID is written to
    /// `pid_file`. Unknown subcommands exit 0 without side effects.
    #[cfg(unix)]
    fn lingering_descendant_mock(pid_file: &std::path::Path) -> String {
        format!(
            r#"#!/usr/bin/env python3
import subprocess, sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd in ("usage", "stop"):
    p = subprocess.Popen(["sleep", "30"])
    open({pid_file}, "w").write(str(p.pid))
    print("Current balance: 42.0 compute units", flush=True)
sys.exit(0)
"#,
            pid_file = serde_json::to_string(&pid_file.display().to_string()).unwrap(),
        )
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn capture_returns_promptly_when_descendant_holds_stdout_after_exit() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let pid_file = std::env::temp_dir().join(format!("colab-linger-{}", uuid::Uuid::new_v4()));
        let _mock_guard = MockColabPathGuard::new(&lingering_descendant_mock(&pid_file));

        let started = std::time::Instant::now();
        let res = timeout(
            Duration::from_secs(12),
            run_colab_capture_with_auth_and_pgids(&["usage"], 5, None, None),
        )
        .await;
        let grandchild: Option<u32> = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse().ok());
        let _ = std::fs::remove_file(&pid_file);
        let res = res.expect("capture must not hang draining pipes held by a lingering descendant");
        let (ok, stdout, _) = res.expect("exited child output must still be returned");
        assert!(ok);
        assert!(stdout.contains("Current balance: 42.0"), "stdout: {stdout}");
        assert!(started.elapsed() < Duration::from_secs(10));
        let gc = grandchild.expect("mock should record descendant pid");
        assert!(
            pid_dies_within(gc, Duration::from_secs(2)).await,
            "lingering descendant {gc} must be killed, not leaked"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streaming_returns_promptly_when_descendant_holds_stdout_after_exit() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let pid_file = std::env::temp_dir().join(format!("colab-linger-{}", uuid::Uuid::new_v4()));
        let _mock_guard = MockColabPathGuard::new(&lingering_descendant_mock(&pid_file));
        let state = AppState::new(crate::config::AppConfig::default());

        let args = vec!["stop".to_string(), "-s".to_string(), "colabdash-flux".to_string()];
        let res = timeout(
            Duration::from_secs(12),
            run_colab_streaming_inner(&state, ServiceId::Flux, &args, 5, false),
        )
        .await;
        let grandchild: Option<u32> = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse().ok());
        let _ = std::fs::remove_file(&pid_file);
        res.expect("streaming run must not hang draining pipes held by a lingering descendant")
            .expect("child exited 0");
        let gc = grandchild.expect("mock should record descendant pid");
        assert!(
            pid_dies_within(gc, Duration::from_secs(2)).await,
            "lingering descendant {gc} must be killed, not leaked"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn capture_stdin_write_is_bounded_by_timeout_when_child_never_reads() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        // Never reads stdin; a payload larger than the pipe buffer blocks the writer.
        let _mock_guard = MockColabPathGuard::new(
            "#!/usr/bin/env python3\nimport sys, time\nif len(sys.argv) > 1 and sys.argv[1] == 'exec':\n    time.sleep(30)\nsys.exit(0)\n",
        );
        let payload = vec![b'#'; 1024 * 1024];
        let started = std::time::Instant::now();
        let res = timeout(
            Duration::from_secs(12),
            run_colab_capture_with_stdin_auth_and_pgids(
                &["exec", "-s", "colabdash-flux"],
                &payload,
                2,
                None,
                None,
            ),
        )
        .await
        .expect("stdin write must be bounded by the command timeout");
        let err = res.expect_err("a child that never consumes stdin must time out");
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(8));
    }

    /// Mock `colab` whose `stop` fails with a transient backend error (not a 404/not-found),
    /// whose `sessions` lists `colabdash-flux` as still alive, and which is otherwise inert.
    #[cfg(unix)]
    const STOP_FAILS_MOCK: &str = r#"#!/usr/bin/env python3
import sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "stop":
    print("[colab] Error: HTTP 503 Service Unavailable while unassigning", file=sys.stderr)
    sys.exit(1)
if cmd == "sessions":
    print("[colabdash-flux] gpu-l4-s-abc | Hardware: L4 | Shape: Standard | Variant: GPU")
sys.exit(0)
"#;

    #[cfg(unix)]
    #[tokio::test]
    async fn stop_service_reports_failed_colab_stop_instead_of_claiming_sleeping() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let _mock_guard = MockColabPathGuard::new(STOP_FAILS_MOCK);
        let state = AppState::new(crate::config::AppConfig::default());
        {
            let mut svcs = state.services.write().await;
            let rt = svcs.get_mut(&ServiceId::Flux).unwrap();
            rt.status = ServiceStatus::Running;
            rt.tunnel_connected = true;
        }

        let err = timeout(Duration::from_secs(20), stop_service(&state, ServiceId::Flux))
            .await
            .expect("stop must not hang")
            .expect_err("a failed `colab stop` must not be reported as success");
        assert!(err.contains("503"), "cause must be preserved: {err}");

        let svcs = state.services.read().await;
        let rt = &svcs[&ServiceId::Flux];
        assert_eq!(
            rt.status,
            ServiceStatus::Error,
            "VM may still be running; it must not be shown as Sleeping"
        );
        assert!(!rt.tunnel_connected);
        let msg = rt.error_message.as_deref().unwrap_or_default();
        assert!(msg.starts_with(STOP_FAILED_PREFIX), "{msg}");
        assert!(msg.contains("503"), "{msg}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stop_services_aggregates_failed_colab_stop() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let _mock_guard = MockColabPathGuard::new(STOP_FAILS_MOCK);
        let state = AppState::new(crate::config::AppConfig::default());
        {
            let mut svcs = state.services.write().await;
            svcs.get_mut(&ServiceId::Flux).unwrap().status = ServiceStatus::Running;
        }
        let err = timeout(
            Duration::from_secs(20),
            stop_services(&state, vec![ServiceId::Flux]),
        )
        .await
        .expect("stop must not hang")
        .expect_err("partial batch failure must be surfaced");
        assert!(err.contains("flux") && err.contains("503"), "{err}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stop_failure_on_never_started_service_stays_sleeping_and_ok() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let _mock_guard = MockColabPathGuard::new(STOP_FAILS_MOCK);
        let state = AppState::new(crate::config::AppConfig::default());
        timeout(Duration::from_secs(20), stop_service(&state, ServiceId::Flux))
            .await
            .unwrap()
            .expect("no VM was tracked, so a failing stop is only a warning");
        assert_eq!(
            state.services.read().await[&ServiceId::Flux].status,
            ServiceStatus::Sleeping
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn kill_all_vms_reports_stray_session_it_could_not_stop() {
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let _mock_guard = MockColabPathGuard::new(STOP_FAILS_MOCK);
        let state = AppState::new(crate::config::AppConfig::default());

        let err = timeout(Duration::from_secs(40), kill_all_vms(&state))
            .await
            .expect("kill_all_vms must not hang")
            .expect_err("a surviving stray VM must be reported");
        assert!(err.contains("colabdash-flux"), "{err}");
        assert!(err.contains("503"), "{err}");

        let logs = state.logs.read().await;
        assert!(
            !logs
                .iter()
                .any(|l| l.message.contains("Stopped stray managed session `colabdash-flux`")),
            "must not log a stop that failed as successful"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn start_refuses_to_reprovision_when_mismatched_session_cannot_be_stopped() {
        use std::os::unix::fs::PermissionsExt;
        let _path_guard = COLAB_PATH_LOCK.lock().await;
        let mock_guard = MockColabPathGuard::new(
            r#"#!/usr/bin/env python3
import os, sys
log = os.path.join(os.path.dirname(os.path.abspath(__file__)), "commands.log")
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
open(log, "a").write(" ".join(sys.argv[1:]) + "\n")
if cmd == "sessions":
    print("[colabdash-flux] gpu-xyz-s-abc | Hardware: XYZ9000 | Shape: Standard | Variant: GPU")
elif cmd == "stop":
    print("[colab] Error: HTTP 503 Service Unavailable", file=sys.stderr)
    sys.exit(1)
elif cmd == "new":
    print("[colab] Backend rejected accelerator (mock): refusing", file=sys.stderr)
    sys.exit(1)
sys.exit(0)
"#,
        );
        // Never let the flow reach the real ssh binary.
        let ssh_bin = mock_guard.dir.join("ssh");
        std::fs::write(&ssh_bin, "#!/bin/sh\nexit 255\n").unwrap();
        std::fs::set_permissions(&ssh_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let log_path = mock_guard.dir.join("commands.log");

        let cfg = crate::config::AppConfig {
            provision_retry_rounds: 1,
            notifications_enabled: false,
            ..Default::default()
        };
        let state = AppState::new(cfg);
        let res = timeout(
            Duration::from_secs(60),
            start_service_with_options(&state, ServiceId::Flux, None, None, None),
        )
        .await
        .expect("start must not hang");
        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        let err = res.expect_err("start must fail when the old VM could not be stopped");
        assert!(
            !log.lines().any(|l| l.starts_with("new")),
            "`colab new -s colabdash-flux` would overwrite the CLI's record of the still-running VM, \
             orphaning it while it bills; commands:\n{log}"
        );
        assert!(err.contains("503"), "cause must be preserved: {err}");
    }

    #[tokio::test]
    async fn blender_start_refuses_non_allowlisted_build_before_touching_colab() {
        let mut cfg = crate::config::AppConfig::default();
        // A custom entry that overrides the built-in default id (e.g. via a full config save).
        let mut evil = crate::config::load_merged_catalog(&[])
            .into_iter()
            .find(|m| m.id == crate::config::BLENDER_DEFAULT_MODEL_ID)
            .expect("built-in Blender entry");
        evil.hf_repo = "someone/blender-fork".to_string();
        cfg.custom_models.push(evil);
        let state = AppState::new(cfg);

        let err = start_service(&state, ServiceId::Blender).await.unwrap_err();
        assert_eq!(
            crate::errors::ErrorCode::classify(&err),
            crate::errors::ErrorCode::BlenderModelNotAllowed,
            "{err}"
        );
        assert!(err.contains("someone/blender-fork"), "{err}");
        let rt = state.services.read().await[&ServiceId::Blender].clone();
        assert_eq!(rt.status, ServiceStatus::Sleeping);
        assert!(rt.error_message.is_none());

        let built_in = crate::config::load_merged_catalog(&[]);
        for m in built_in.iter().filter(|m| m.service == ServiceId::Blender) {
            assert!(check_blender_model_allowed(ServiceId::Blender, m).is_ok(), "{}", m.id);
        }
        // Other services are not affected by the Blender allowlist.
        let qwen = built_in.iter().find(|m| m.service == ServiceId::QwenVl).unwrap();
        assert!(check_blender_model_allowed(ServiceId::QwenVl, qwen).is_ok());
    }

    #[test]
    fn worker_health_parses_blender_fields_without_touching_flat_resources() {
        let body = r#"{
            "status": "ok", "loaded": true, "stage": "ready", "percent": 100,
            "busy": true, "active_job_id": "job-1", "queue_depth": 2,
            "instance_id": "inst-9", "blender_version": "5.2.5", "cycles_device": "OPTIX",
            "eevee_available": false, "drive_mounted": true, "drive_sync_pending": false,
            "drive_sync_state": "synced", "dirty_scene": false, "daemon_state": "ready",
            "disk_free_gb": 61.5, "warmup_secs": 12.25, "script_sha256": "abc",
            "token_loaded": true, "restored_from": "autosave@1700000000",
            "gpu_name": "NVIDIA L4", "vram_total_mb": 23034, "disk_total_gb": 235
        }"#;
        let h: WorkerHealthResponse = serde_json::from_str(body).unwrap();
        assert_eq!(h.busy, Some(true));
        assert_eq!(h.queue_depth, Some(2));
        assert_eq!(h.cycles_device.as_deref(), Some("OPTIX"));
        assert_eq!(h.disk_free_gb, Some(61.5));
        assert_eq!(h.token_loaded, Some(true));
        assert_eq!(h.script_sha256.as_deref(), Some("abc"));
        assert!(matches!(evaluate_worker_health(&h), WorkerHealthEval::Ready));
        // Resource keys still reach the flattened payload; Blender keys do not leak into it.
        assert_eq!(h.flat_resources.gpu_name.as_deref(), Some("NVIDIA L4"));
        let res = extract_vm_resources_from_health(&h).expect("resources");
        assert_eq!(res.gpu_name.as_deref(), Some("NVIDIA L4"));
        assert_eq!(res.disk_total_gb, Some(235.0));
        let meta = h.blender_meta().expect("blender meta");
        assert!(meta.busy);
        assert_eq!(meta.dirty_scene, Some(false));
        assert_eq!(meta.instance_id.as_deref(), Some("inst-9"));
        assert_eq!(meta.restored_from.as_deref(), Some("autosave@1700000000"));

        // Wrong types do not break the parse.
        let odd: WorkerHealthResponse = serde_json::from_str(
            r#"{"status":"ok","loaded":true,"busy":"yes","queue_depth":-1,"dirty_scene":null,"gpu_name":"T4"}"#,
        )
        .unwrap();
        assert_eq!(odd.busy, None);
        assert_eq!(odd.queue_depth, None);
        assert_eq!(odd.flat_resources.gpu_name.as_deref(), Some("T4"));

        // Inference workers and the Blender stub report no Blender details.
        let plain: WorkerHealthResponse =
            serde_json::from_str(r#"{"status":"ok","loaded":true}"#).unwrap();
        assert!(plain.blender_meta().is_none());
        let stub: WorkerHealthResponse = serde_json::from_str(
            r#"{"status":"error","loaded":false,"stage":"error","error":"blender worker not implemented"}"#,
        )
        .unwrap();
        assert!(stub.blender_meta().is_none());
        assert!(matches!(evaluate_worker_health(&stub), WorkerHealthEval::Error(_)));
    }
}

/// Blender lifecycle (WP-L): pre-stop hook wiring, worker token delivery, reattach, GPU mismatch,
/// Drive mount policy. Every test that can reach `colab` holds `COLAB_PATH_LOCK` with a mock.
#[cfg(all(test, unix))]
mod lifecycle_tests {
    use super::super::tunnel::*;
    use crate::blender_gateway::PreStopReason;
    use crate::config::ServiceId;
    use crate::state::{AppState, ServiceStatus};
    use crate::test_support::{MockColabPathGuard, COLAB_PATH_LOCK};
    use std::sync::atomic::Ordering;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::time::timeout;

    /// `colab` mock: logs every call (and the stdin of `exec`) to `commands.log`; `exec` fails
    /// (so a tunnel-less rescue ends at once with `transport_unavailable`), everything else
    /// succeeds.
    const RESCUE_EXEC_FAILS_MOCK: &str = r#"#!/usr/bin/env python3
import os, sys
base = os.path.dirname(os.path.abspath(__file__))
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
with open(os.path.join(base, "commands.log"), "a") as f:
    f.write(" ".join(sys.argv[1:]) + "\n")
if cmd == "exec":
    sys.stdin.read()
    print("[colab] Error: kernel unavailable", file=sys.stderr)
    sys.exit(1)
if cmd == "sessions":
    print("[colab] No active sessions found on server.")
sys.exit(0)
"#;

    fn blender_state() -> Arc<AppState> {
        let cfg = crate::config::AppConfig {
            notifications_enabled: false,
            ..Default::default()
        };
        AppState::new(cfg)
    }

    async fn set_blender_status(state: &Arc<AppState>, status: ServiceStatus) {
        let mut svcs = state.services.write().await;
        let rt = svcs.get_mut(&ServiceId::Blender).unwrap();
        rt.status = status;
        // Nothing listens here, so the hook's fresh /health read fails fast.
        rt.local_port = crate::test_support::unique_free_port();
    }

    fn commands(guard: &MockColabPathGuard) -> Vec<String> {
        std::fs::read_to_string(guard.dir.join("commands.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// `colab` mock listing one browser-opened L4 runtime; every call is logged.
    const ONE_EXTERNAL_L4_MOCK: &str = r#"#!/usr/bin/env python3
import os, sys
base = os.path.dirname(os.path.abspath(__file__))
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
with open(os.path.join(base, "commands.log"), "a") as f:
    f.write(" ".join(sys.argv[1:]) + "\n")
if cmd == "sessions":
    print("[?] gpu-l4-s-mock-browser | Hardware: L4 | Shape: Standard | Variant: GPU")
sys.exit(0)
"#;

    /// Deploying to a running machine must never fall back to requesting a new VM, and a failed
    /// hand-over must leave the service, its configured GPU and the machine untouched.
    #[tokio::test]
    async fn deploy_to_machine_never_requests_or_stops_a_vm_when_the_hand_over_fails() {
        use crate::config::GpuType;
        let _lock = COLAB_PATH_LOCK.lock().await;
        let mock = MockColabPathGuard::new(ONE_EXTERNAL_L4_MOCK);
        let state = blender_state();
        let gpu_before = state.config.read().await.services[&ServiceId::TtsTr].gpu;

        // The machine is gone: refused before anything is touched.
        let err = crate::colab::start_service_on_machine(&state, ServiceId::TtsTr, "ep-gone", None)
            .await
            .unwrap_err();
        assert!(err.contains("no longer active"), "{err}");

        // The machine exists but cannot be recorded (this mock is not the real CLI, so the
        // hand-over helper fails): still no `colab new`, no `colab stop`.
        let err = crate::colab::start_service_on_machine(
            &state,
            ServiceId::TtsTr,
            "gpu-l4-s-mock-browser",
            None,
        )
        .await
        .unwrap_err();
        assert!(err.contains("Could not attach to machine"), "{err}");

        // Too small for the model: refused by VRAM, again without touching the machine.
        let err = crate::colab::start_service_on_machine(
            &state,
            ServiceId::Flux,
            "gpu-l4-s-mock-browser",
            None,
        )
        .await
        .unwrap_err();
        assert!(err.contains("too small"), "{err}");

        let calls = commands(&mock);
        assert!(
            !calls.iter().any(|c| c.starts_with("new") || c.starts_with("stop")),
            "{calls:?}"
        );
        let svcs = state.services.read().await;
        assert_eq!(svcs[&ServiceId::TtsTr].status, ServiceStatus::Sleeping);
        assert_eq!(svcs[&ServiceId::Flux].status, ServiceStatus::Sleeping);
        drop(svcs);
        assert_eq!(state.config.read().await.services[&ServiceId::TtsTr].gpu, gpu_before);
        assert_ne!(gpu_before, GpuType::L4);
    }

    /// A one-time fallback approval is added to the allowed GPUs of the running start only: it
    /// is never written to the config and is refused outside a start and for Blender.
    #[tokio::test]
    async fn one_time_fallback_approval_lasts_for_the_start_in_progress_only() {
        use super::super::provisioning::configured_retry_gpus;
        use crate::config::GpuType;
        let state = blender_state();
        state.config.write().await.services.get_mut(&ServiceId::QwenVl).unwrap().retry_gpus =
            vec![GpuType::L4];
        let saved = state.config.read().await.services[&ServiceId::QwenVl].retry_gpus.clone();

        let err = crate::colab::approve_fallback_gpu_once(&state, ServiceId::QwenVl, GpuType::H100)
            .await
            .unwrap_err();
        assert!(err.contains("not starting"), "{err}");

        state.services.write().await.get_mut(&ServiceId::QwenVl).unwrap().status =
            ServiceStatus::Starting;
        state.services.write().await.get_mut(&ServiceId::Blender).unwrap().status =
            ServiceStatus::Starting;
        assert!(
            crate::colab::approve_fallback_gpu_once(&state, ServiceId::Blender, GpuType::H100)
                .await
                .is_err()
        );
        let once = crate::colab::approve_fallback_gpu_once(&state, ServiceId::QwenVl, GpuType::H100)
            .await
            .unwrap();
        assert_eq!(once, vec![GpuType::H100]);
        // Approving twice does not duplicate.
        crate::colab::approve_fallback_gpu_once(&state, ServiceId::QwenVl, GpuType::H100)
            .await
            .unwrap();

        let mut allowed = saved.clone();
        allowed.push(GpuType::H100);
        assert_eq!(configured_retry_gpus(&state, ServiceId::QwenVl).await, allowed);
        assert_eq!(configured_retry_gpus(&state, ServiceId::Flux).await, Vec::<GpuType>::new());
        assert_eq!(state.config.read().await.services[&ServiceId::QwenVl].retry_gpus, saved);
    }

    #[test]
    fn tunnel_is_refused_once_the_session_is_no_longer_assigned() {
        use crate::colab::LiveSessionInfo;
        let live = vec![LiveSessionInfo {
            name: "colabdash-flux".into(),
            endpoint: Some("ep".into()),
            hardware: Some("A100".into()),
            shape: None,
            variant: None,
        }];
        assert_eq!(vm_gone_message(&live, "colabdash-flux"), None);
        // Colab reclaimed the VM: `colab ssh` would silently create a CPU-only one instead.
        let msg = vm_gone_message(&live, "colabdash-qwen_vl").unwrap();
        assert!(msg.contains("no longer assigned") && msg.contains("CPU-only"), "{msg}");
        assert!(vm_gone_message(&[], "colabdash-qwen_vl").is_some());
    }

    #[test]
    fn only_a_self_obtained_non_blender_vm_is_requested_again_after_vanishing() {
        use crate::colab::provisioning::{vanished_vm_restart_eligible, MAX_VANISHED_VM_RESTARTS};
        assert!(vanished_vm_restart_eligible(ServiceId::QwenVl, true, false, 0));
        // Provisioning itself failed: there never was a VM to lose.
        assert!(!vanished_vm_restart_eligible(ServiceId::QwenVl, false, false, 0));
        // A machine the user picked is not replaced behind their back.
        assert!(!vanished_vm_restart_eligible(ServiceId::QwenVl, true, true, 0));
        assert!(!vanished_vm_restart_eligible(ServiceId::Blender, true, false, 0));
        assert!(!vanished_vm_restart_eligible(
            ServiceId::QwenVl,
            true,
            false,
            MAX_VANISHED_VM_RESTARTS
        ));
    }

    #[tokio::test]
    async fn stop_runs_blender_pre_stop_once_for_running_and_error_only() {
        let _lock = COLAB_PATH_LOCK.lock().await;
        let mock = MockColabPathGuard::new(RESCUE_EXEC_FAILS_MOCK);

        for (prev, expected_calls) in [
            (ServiceStatus::Running, 1),
            (ServiceStatus::Error, 1),
            (ServiceStatus::Sleeping, 0),
            (ServiceStatus::Stopping, 0),
            (ServiceStatus::Starting, 0),
        ] {
            let state = blender_state();
            set_blender_status(&state, prev).await;
            let _ = std::fs::remove_file(mock.dir.join("commands.log"));
            timeout(Duration::from_secs(30), stop_service(&state, ServiceId::Blender))
                .await
                .expect("stop must not hang")
                .expect("stop succeeds");
            assert_eq!(
                state.pre_stop_calls.load(Ordering::Relaxed),
                expected_calls,
                "prev={prev:?}"
            );
            let cmds = commands(&mock);
            let exec_idx = cmds.iter().position(|c| c.starts_with("exec "));
            let stop_idx = cmds
                .iter()
                .position(|c| c.starts_with("stop -s colabdash-blender"))
                .expect("colab stop always runs");
            if expected_calls == 1 {
                let exec_idx = exec_idx.expect("unknown dirty state -> tunnel-less rescue exec");
                assert!(exec_idx < stop_idx, "rescue must run before `colab stop`: {cmds:?}");
                let rescue = state.blender_last_rescue().expect("rescue recorded");
                assert_eq!(rescue.reason, "user");
                assert_eq!(rescue.error.as_deref(), Some("transport_unavailable"));
            } else {
                assert!(exec_idx.is_none(), "prev={prev:?}: no rescue: {cmds:?}");
                assert!(state.blender_last_rescue().is_none());
            }
            assert_eq!(
                state.services.read().await[&ServiceId::Blender].status,
                ServiceStatus::Sleeping
            );
        }

        // Other services never run the Blender hook.
        let state = blender_state();
        state
            .services
            .write()
            .await
            .get_mut(&ServiceId::Flux)
            .unwrap()
            .status = ServiceStatus::Running;
        stop_service(&state, ServiceId::Flux).await.unwrap();
        assert_eq!(state.pre_stop_calls.load(Ordering::Relaxed), 0);
        assert!(!runs_blender_pre_stop(ServiceId::Flux, ServiceStatus::Running));
    }

    #[tokio::test]
    async fn every_stop_path_passes_its_reason_to_the_pre_stop_hook() {
        let _lock = COLAB_PATH_LOCK.lock().await;
        let _mock = MockColabPathGuard::new(RESCUE_EXEC_FAILS_MOCK);

        async fn reason_of(state: &Arc<AppState>) -> String {
            assert_eq!(state.pre_stop_calls.load(Ordering::Relaxed), 1);
            state.blender_last_rescue().expect("rescue recorded").reason
        }

        let state = blender_state();
        set_blender_status(&state, ServiceStatus::Error).await;
        stop_service_with_reason(&state, ServiceId::Blender, PreStopReason::Idle)
            .await
            .unwrap();
        assert_eq!(reason_of(&state).await, "idle");

        let state = blender_state();
        set_blender_status(&state, ServiceStatus::Running).await;
        stop_services(&state, vec![ServiceId::Blender]).await.unwrap();
        assert_eq!(reason_of(&state).await, "user");

        let state = blender_state();
        set_blender_status(&state, ServiceStatus::Running).await;
        timeout(Duration::from_secs(60), kill_all_vms(&state))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reason_of(&state).await, "kill_all");

        let state = blender_state();
        set_blender_status(&state, ServiceStatus::Running).await;
        timeout(
            Duration::from_secs(60),
            kill_all_vms_with_reason(&state, PreStopReason::Guardrail),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(reason_of(&state).await, "guardrail");
        assert_eq!(PreStopReason::Guardrail.budget(), Duration::from_secs(60));
    }

    #[tokio::test]
    async fn clean_blender_stop_drops_the_worker_token_and_stale_meta_but_keeps_last_rescue() {
        let _lock = COLAB_PATH_LOCK.lock().await;
        let _mock = MockColabPathGuard::new(RESCUE_EXEC_FAILS_MOCK);
        let state = blender_state();
        set_blender_status(&state, ServiceStatus::Running).await;
        state.set_blender_worker_token(Some(crate::state::WorkerToken::generate().unwrap()));
        state.update_blender_meta(|m| {
            m.blender_version = Some("5.2.5".into());
            m.busy = true;
        });

        stop_service(&state, ServiceId::Blender).await.unwrap();

        assert!(state.blender_worker_token().is_none());
        let meta = state.blender_meta_snapshot().expect("last rescue stays visible");
        assert_eq!(meta.blender_version, None);
        assert!(!meta.busy);
        assert_eq!(meta.last_rescue, state.blender_last_rescue());
        assert!(meta.last_rescue.is_some());
    }

    #[tokio::test]
    async fn failed_blender_stop_keeps_token_and_dirty_state_for_the_retry() {
        let _lock = COLAB_PATH_LOCK.lock().await;
        let _mock = MockColabPathGuard::new(
            r#"#!/usr/bin/env python3
import sys
cmd = sys.argv[1] if len(sys.argv) > 1 else ""
if cmd == "exec":
    sys.stdin.read()
    sys.exit(1)
if cmd == "stop":
    print("[colab] Error: HTTP 503 Service Unavailable", file=sys.stderr)
    sys.exit(1)
sys.exit(0)
"#,
        );
        let state = blender_state();
        set_blender_status(&state, ServiceStatus::Running).await;
        let token = crate::state::WorkerToken::generate().unwrap();
        state.set_blender_worker_token(Some(token.clone()));
        state.update_blender_meta(|m| m.dirty_scene = Some(true));

        let err = stop_service(&state, ServiceId::Blender).await.unwrap_err();
        assert!(err.starts_with(STOP_FAILED_PREFIX), "{err}");
        assert_eq!(state.blender_worker_token(), Some(token));
        assert_eq!(state.blender_meta_snapshot().unwrap().dirty_scene, Some(true));
    }

    // ---------------------------------------------------------------------------------------
    // Worker token, launch script, Drive policy, GPU mismatch, reattach (plan §2.2, §2.7a, D1).
    // ---------------------------------------------------------------------------------------

    use super::super::progress::build_drive_cache_env_and_flag;
    use super::super::provisioning::*;
    use super::super::worker::{build_remote_exec_launch_script, build_remote_launch_command};
    use crate::config::GpuType;
    use crate::errors::ErrorCode;
    use std::path::{Path, PathBuf};

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("colab-wpl-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// AppState whose accounts store lives in `root`, never in the user's real config dir.
    fn blender_state_in(root: &Path, local_port: u16) -> Arc<AppState> {
        let mut cfg = crate::config::AppConfig {
            notifications_enabled: false,
            provision_retry_rounds: 1,
            ..Default::default()
        };
        cfg.services
            .get_mut(&ServiceId::Blender)
            .unwrap()
            .local_port = local_port;
        AppState::new_with_accounts(
            cfg,
            crate::accounts::AccountsStore::load_from_dir(root.to_path_buf()),
        )
    }

    fn staged_token_files() -> Vec<PathBuf> {
        std::fs::read_dir(worker_token_staging_dir())
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn blender_launch_carries_no_secret_and_no_drive_cache_env() {
        let drive = build_drive_cache_env_and_flag(
            ServiceId::Blender,
            true,
            true,
            "/content/drive/MyDrive/c",
        );
        assert_eq!(
            drive,
            (Vec::new(), String::new()),
            "no Drive cache for Blender (F58)"
        );

        // Lower-case only so the repo hygiene scan (hf_ + [A-Z0-9]) does not flag it.
        const DUMMY_HF_TOKEN: &str = "hf_dummytokenvalue";
        let leaked_drive_env = vec!["XDG_CACHE_HOME='/content/drive/MyDrive/c/xdg'".to_string()];
        let env = build_worker_env_parts(
            ServiceId::Blender,
            "blender-5.2-lts",
            "blender/5.2.5",
            8000,
            Some(DUMMY_HF_TOKEN),
            None,
            leaked_drive_env.clone(),
        );
        let joined = env.join(" ");
        assert!(
            !joined.contains("HF_TOKEN") && !joined.contains(DUMMY_HF_TOKEN),
            "{joined}"
        );
        assert!(!joined.contains("HUGGING_FACE_HUB_TOKEN"), "{joined}");
        assert!(!joined.contains("XDG_CACHE_HOME"), "{joined}");
        assert!(joined.contains("MODEL_REPO='blender/5.2.5'"), "{joined}");

        // Other services keep their HF token and Drive cache.
        let flux = build_worker_env_parts(
            ServiceId::Flux,
            "flux",
            "org/flux",
            8000,
            Some(DUMMY_HF_TOKEN),
            None,
            leaked_drive_env,
        )
        .join(" ");
        assert!(
            flux.contains(&format!("HF_TOKEN='{DUMMY_HF_TOKEN}'")),
            "{flux}"
        );
        assert!(flux.contains("XDG_CACHE_HOME"), "{flux}");

        let flags = blender_worker_flags();
        assert_eq!(
            flags,
            " --token-file /run/colab-blender/token --token-upload /run/colab-blender/token.upload"
        );
        let token = crate::state::WorkerToken::generate().unwrap();
        for script in [
            build_remote_exec_launch_script(
                ServiceId::Blender,
                "/content/blender_server.py",
                8000,
                "blender/5.2.5",
                "fastapi",
                &env,
                &flags,
            ),
            build_remote_launch_command(
                ServiceId::Blender,
                "/content/blender_server.py",
                8000,
                "blender/5.2.5",
                "fastapi",
                &env,
                &flags,
            ),
        ] {
            assert!(
                script.contains("--token-file /run/colab-blender/token"),
                "{script}"
            );
            assert!(!script.contains("bwt-"), "{script}");
            assert!(!script.contains(token.expose()));
            assert!(!script.contains("HF_TOKEN"), "{script}");
        }
    }

    /// `colab` mock for token delivery: `exec` answers the run-dir prep; `upload` copies the token
    /// file to `uploaded_token` (or fails when `FAIL_UPLOAD` exists in the mock dir).
    const TOKEN_MOCK: &str = r#"#!/usr/bin/env python3
import os, shutil, sys
base = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[1:]
cmd = args[0] if args else ""
stdin = sys.stdin.read() if cmd == "exec" else ""
with open(os.path.join(base, "commands.log"), "a") as f:
    f.write(" ".join(args) + "\n")
if cmd == "exec":
    with open(os.path.join(base, "exec_stdin.log"), "a") as f:
        f.write(stdin + "\n----\n")
    if os.path.exists(os.path.join(base, "FAIL_PREP")):
        sys.exit(1)
    if "__CBP_RUN_DIR_OK__" in stdin:
        print("__CBP_RUN_DIR_OK__")
    sys.exit(0)
if cmd == "upload":
    if os.path.exists(os.path.join(base, "FAIL_UPLOAD")):
        print("[colab] Error: HTTP 500 while uploading", file=sys.stderr)
        sys.exit(1)
    if args[4] == "/run/colab-blender/token.upload":
        shutil.copyfile(args[3], os.path.join(base, "uploaded_token"))
        st = os.stat(args[3])
        open(os.path.join(base, "uploaded_mode"), "w").write(oct(st.st_mode & 0o777))
sys.exit(0)
"#;

    #[tokio::test]
    async fn worker_token_goes_only_through_colab_upload_and_the_local_file_is_removed() {
        let _lock = COLAB_PATH_LOCK.lock().await;
        let mock = MockColabPathGuard::new(TOKEN_MOCK);
        let root = temp_root("token");
        let state = blender_state_in(&root, crate::test_support::unique_free_port());
        let invoker = super::super::cli::resolve_colab_invoker().expect("mock colab");

        let token = deliver_blender_worker_token(&state, "colabdash-blender", &invoker, None)
            .await
            .expect("delivery succeeds");
        assert!(token.expose().starts_with("bwt-") && token.expose().len() == 68);

        let uploaded = std::fs::read_to_string(mock.dir.join("uploaded_token")).unwrap();
        assert_eq!(
            uploaded,
            token.expose(),
            "the uploaded file holds exactly the token"
        );
        assert_eq!(
            std::fs::read_to_string(mock.dir.join("uploaded_mode")).unwrap(),
            "0o600"
        );
        let cmds = std::fs::read_to_string(mock.dir.join("commands.log")).unwrap();
        let upload: Vec<&str> = cmds.lines().filter(|l| l.starts_with("upload ")).collect();
        assert_eq!(upload.len(), 1, "{cmds}");
        assert!(
            upload[0].ends_with(" /run/colab-blender/token.upload"),
            "{cmds}"
        );
        assert!(
            !cmds.contains("bwt-"),
            "the token never reaches an argv: {cmds}"
        );
        let stdin = std::fs::read_to_string(mock.dir.join("exec_stdin.log")).unwrap();
        assert!(
            stdin.contains("/run/colab-blender") && stdin.contains("0o700"),
            "{stdin}"
        );
        assert!(
            !stdin.contains("bwt-"),
            "the token never reaches an exec body: {stdin}"
        );
        assert!(
            staged_token_files().is_empty(),
            "local token file must be gone"
        );

        // An unconfirmed run-dir prep is only a warning: the upload decides.
        std::fs::write(mock.dir.join("FAIL_PREP"), "1").unwrap();
        let second = deliver_blender_worker_token(&state, "colabdash-blender", &invoker, None)
            .await
            .expect("upload still succeeds");
        assert_ne!(second, token, "every delivery uses a fresh token");
        assert!(state
            .logs
            .read()
            .await
            .iter()
            .any(|l| l.message.contains("uploading the worker token anyway")));

        // A failed upload is a WORKER_TOKEN_DELIVERY_FAILED and still removes the local file.
        std::fs::write(mock.dir.join("FAIL_UPLOAD"), "1").unwrap();
        let err = deliver_blender_worker_token(&state, "colabdash-blender", &invoker, None)
            .await
            .unwrap_err();
        assert_eq!(
            ErrorCode::classify(&err),
            ErrorCode::WorkerTokenDeliveryFailed,
            "{err}"
        );
        assert!(err.contains("HTTP 500"), "{err}");
        assert!(!err.contains("bwt-"), "{err}");
        assert!(
            staged_token_files().is_empty(),
            "local token file must be gone"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn staged_token_file_is_private_and_exclusive() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_root("stage");
        let token = crate::state::WorkerToken::generate().unwrap();
        let staged = stage_worker_token(&dir, &token).unwrap();
        let path = staged.path.clone();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), token.expose());
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        drop(staged);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn blender_keeps_a_live_vm_on_its_gpu_or_configured_fallback_only() {
        let retry = [GpuType::T4];
        assert!(blender_live_gpu_acceptable(
            Some("L4"),
            GpuType::L4,
            &retry,
            false
        ));
        assert!(
            blender_live_gpu_acceptable(Some("T4"), GpuType::L4, &retry, false),
            "D8 fallback VM"
        );
        assert!(
            !blender_live_gpu_acceptable(Some("T4"), GpuType::L4, &retry, true),
            "explicit --gpu L4"
        );
        assert!(!blender_live_gpu_acceptable(
            Some("A100"),
            GpuType::L4,
            &retry,
            false
        ));
        assert!(!blender_live_gpu_acceptable(
            None,
            GpuType::L4,
            &retry,
            false
        ));

        let msg = blender_gpu_mismatch_message("colabdash-blender", Some("L4"), "A100");
        assert_eq!(
            ErrorCode::classify(&msg),
            ErrorCode::BlenderGpuMismatch,
            "{msg}"
        );
        assert!(
            msg.contains("left running") && msg.contains("--gpu A100"),
            "{msg}"
        );
    }

    const MISMATCH_MOCK: &str = r#"#!/usr/bin/env python3
import os, sys
base = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[1:]
cmd = args[0] if args else ""
if cmd == "exec":
    sys.stdin.read()
with open(os.path.join(base, "commands.log"), "a") as f:
    f.write(" ".join(args) + "\n")
if cmd == "sessions":
    print("[colabdash-blender] gpu-a100-s-abc | Hardware: A100 | Shape: Standard | Variant: GPU")
sys.exit(0)
"#;

    #[tokio::test]
    async fn blender_gpu_mismatch_never_stops_the_live_vm() {
        let _lock = COLAB_PATH_LOCK.lock().await;
        let mock = MockColabPathGuard::new(MISMATCH_MOCK);
        let root = temp_root("mismatch");
        let state = blender_state_in(&root, crate::test_support::unique_free_port());

        // Configured L4 (fallback T4), live VM on A100: refused, VM left alone.
        let err = timeout(
            Duration::from_secs(60),
            start_service(&state, ServiceId::Blender),
        )
        .await
        .expect("start must not hang")
        .unwrap_err();
        assert_eq!(
            ErrorCode::classify(&err),
            ErrorCode::BlenderGpuMismatch,
            "{err}"
        );
        let cmds = std::fs::read_to_string(mock.dir.join("commands.log")).unwrap();
        assert!(!cmds.lines().any(|l| l.starts_with("stop")), "{cmds}");
        assert!(!cmds.lines().any(|l| l.starts_with("new")), "{cmds}");
        let rt = state.services.read().await[&ServiceId::Blender].clone();
        assert_eq!(rt.status, ServiceStatus::Error);
        let shown = rt.error_message.clone().unwrap_or_default();
        assert_eq!(
            ErrorCode::classify(&shown),
            ErrorCode::BlenderGpuMismatch,
            "{shown}"
        );

        // A Running Blender asked for another GPU stays Running (tunnel untouched).
        std::fs::remove_file(mock.dir.join("commands.log")).unwrap();
        state
            .services
            .write()
            .await
            .get_mut(&ServiceId::Blender)
            .unwrap()
            .status = ServiceStatus::Running;
        let err =
            start_service_with_options(&state, ServiceId::Blender, None, Some(GpuType::H100), None)
                .await
                .unwrap_err();
        assert_eq!(
            ErrorCode::classify(&err),
            ErrorCode::BlenderGpuMismatch,
            "{err}"
        );
        assert_eq!(
            state.services.read().await[&ServiceId::Blender].status,
            ServiceStatus::Running
        );
        let cmds = std::fs::read_to_string(mock.dir.join("commands.log")).unwrap();
        assert!(!cmds.lines().any(|l| l.starts_with("stop")), "{cmds}");
        let _ = std::fs::remove_dir_all(root);
    }

    const NATIVE_DRIVE_MOCK: &str = r#"#!/usr/bin/env python3
import os, sys
base = os.path.dirname(os.path.abspath(__file__))
flag = os.path.join(base, "mounted.flag")
args = sys.argv[1:]
cmd = args[0] if args else ""
stdin = sys.stdin.read() if cmd == "exec" else ""
with open(os.path.join(base, "commands.log"), "a") as f:
    f.write(" ".join(args) + "\n")
if cmd == "exec" and "__COLAB_DRIVE_CHECK__" in stdin:
    mounted = os.path.exists(flag)
    print('__COLAB_DRIVE_CHECK__{"mounted": ' + ('true' if mounted else 'false') + '}')
    sys.exit(0)
if cmd == "drivemount":
    with open(flag, "w") as f:
        f.write("1")
    sys.exit(0)
sys.exit(0)
"#;

    #[tokio::test]
    async fn blender_drive_mount_matrix_uses_native_drivemount() {
        let _lock = COLAB_PATH_LOCK.lock().await;
        let mock = MockColabPathGuard::new(NATIVE_DRIVE_MOCK);
        let flag = mock.dir.join("mounted.flag");
        let cache_path = "/content/drive/MyDrive/colab-dashboard-cache";

        for already_mounted in [false, true] {
            for use_drive_cache in [false, true] {
                for interactive in [true, false] {
                    for mount_drive in [None, Some(true), Some(false)] {
                        let root = temp_root("blender-native-drive");
                        let state =
                            blender_state_in(&root, crate::test_support::unique_free_port());
                        state.services.write().await.get_mut(&ServiceId::Blender).unwrap().status = ServiceStatus::Starting;
                        state.config.write().await.use_drive_cache = use_drive_cache;
                        if already_mounted {
                            std::fs::write(&flag, "1").unwrap();
                        } else {
                            let _ = std::fs::remove_file(&flag);
                        }
                        let _ = std::fs::remove_file(mock.dir.join("commands.log"));

                        let outcome = mount_drive_for_blender(
                            &state,
                            "colabdash-blender",
                            cache_path,
                            None,
                            None,
                            mount_drive,
                            interactive,
                        )
                        .await;

                        let expected = match mount_drive {
                            Some(false) => BlenderDriveOutcome::Disabled,
                            Some(true) if already_mounted || interactive => {
                                BlenderDriveOutcome::Mounted
                            }
                            Some(true) => BlenderDriveOutcome::NotMounted { required: true },
                            None if already_mounted => BlenderDriveOutcome::Mounted,
                            None if use_drive_cache && interactive => BlenderDriveOutcome::Mounted,
                            None => BlenderDriveOutcome::NotMounted { required: false },
                        };
                        assert_eq!(
                            outcome, expected,
                            "mounted={already_mounted} cache={use_drive_cache} interactive={interactive} mount_drive={mount_drive:?}"
                        );

                        let cmds = std::fs::read_to_string(mock.dir.join("commands.log"))
                            .unwrap_or_default();
                        let ran_drivemount = cmds.lines().any(|l| l.starts_with("drivemount "));
                        let expect_drivemount = !already_mounted
                            && interactive
                            && (mount_drive == Some(true)
                                || (mount_drive.is_none() && use_drive_cache));
                        assert_eq!(
                            ran_drivemount, expect_drivemount,
                            "mounted={already_mounted} cache={use_drive_cache} interactive={interactive} mount_drive={mount_drive:?}: {cmds}"
                        );
                        if mount_drive == Some(false) {
                            assert!(cmds.is_empty(), "mount_drive=false must run nothing: {cmds}");
                        }
                        assert!(
                            !cmds.lines().any(|l| l.starts_with("upload ")),
                            "desktop credentials must never be uploaded to the VM: {cmds}"
                        );
                        let _ = std::fs::remove_dir_all(root);
                    }
                }
            }
        }
    }

    /// Fake Blender worker on the dashboard's local port (the mock `ssh` tunnel forwards nothing):
    /// healthy `/health`; other routes accept only the token the mock `colab upload` received.
    async fn spawn_fake_blender_worker(
        port: u16,
        token_file: PathBuf,
        script_sha: String,
    ) -> tokio::task::JoinHandle<()> {
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::IntoResponse;
        let health = serde_json::json!({
            "status": "ok", "loaded": true, "stage": "ready", "percent": 100,
            "model": "blender/5.2.5", "script_sha256": script_sha, "token_loaded": true,
            "busy": false, "dirty_scene": false, "blender_version": "5.2.5",
            "instance_id": "inst-1", "daemon_state": "ready"
        });
        let app = axum::Router::new()
            .route(
                "/health",
                axum::routing::get(move || {
                    let h = health.clone();
                    async move { axum::Json(h) }
                }),
            )
            .fallback(move |headers: HeaderMap| {
                let token_file = token_file.clone();
                async move {
                    let expected = std::fs::read_to_string(&token_file).unwrap_or_default();
                    let got = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    if !expected.is_empty() && got == format!("Bearer {expected}") {
                        (
                            StatusCode::NOT_FOUND,
                            r#"{"error":{"code":"job_not_found"}}"#,
                        )
                            .into_response()
                    } else {
                        (
                            StatusCode::UNAUTHORIZED,
                            r#"{"error":{"code":"unauthorized"}}"#,
                        )
                            .into_response()
                    }
                }
            });
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        })
    }

    /// `colab` mock for a live `colabdash-blender` VM on L4. `PROBE` is what the reattach probe
    /// reports; `exec` calls are logged by kind (`exec probe`, `exec launch`, ...).
    fn live_vm_mock(probe_json: &str) -> String {
        let script = r#"#!/usr/bin/env python3
import hashlib, json, os, shutil, sys
base = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[1:]
cmd = args[0] if args else ""
stdin = sys.stdin.read() if cmd == "exec" else ""
PROBE = json.loads(r'''@PROBE@''')
RESCUE = b"BLENDER-RESCUE-BYTES"
def log(line):
    with open(os.path.join(base, "commands.log"), "a") as f:
        f.write(line + "\n")
if cmd == "exec":
    kind = "other"
    if "__COLAB_BLENDER_REATTACH__" in stdin: kind = "probe"
    elif "__CBP_RUN_DIR_OK__" in stdin: kind = "token-dir"
    elif "__COLAB_BLENDER_TOKEN_ROTATED__" in stdin: kind = "token-rotation"
    elif "CBP_RESCUE" in stdin: kind = "rescue-copy"
    elif "__COLAB_EXEC_LAUNCH__" in stdin: kind = "launch"
    log("exec " + kind)
    with open(os.path.join(base, "exec_stdin.log"), "a") as f:
        f.write(stdin + "\n----\n")
    if kind == "probe": print("__COLAB_BLENDER_REATTACH__" + json.dumps(PROBE))
    elif kind == "token-dir": print("__CBP_RUN_DIR_OK__")
    elif kind == "token-rotation": print('__COLAB_BLENDER_TOKEN_ROTATED__{"rotated": true, "pending": false}')
    elif kind == "rescue-copy": print("CBP_RESCUE " + json.dumps({"size": len(RESCUE), "sha256": hashlib.sha256(RESCUE).hexdigest()}))
    elif kind == "launch": print("__COLAB_EXEC_LAUNCH__4242")
    sys.exit(0)
log(" ".join(args))
if cmd == "sessions":
    print("[colabdash-blender] gpu-l4-s-abc | Hardware: L4 | Shape: Standard | Variant: GPU")
elif cmd == "upload" and args[4] == "/run/colab-blender/token.upload":
    shutil.copyfile(args[3], os.path.join(base, "uploaded_token"))
elif cmd == "download":
    open(args[4], "wb").write(RESCUE)
sys.exit(0)
"#;
        script.replace("@PROBE@", probe_json)
    }

    fn install_sleeping_ssh(mock: &MockColabPathGuard) {
        use std::os::unix::fs::PermissionsExt;
        let ssh = mock.dir.join("ssh");
        std::fs::write(&ssh, "#!/bin/sh\nexec sleep 60\n").unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn embedded_worker_sha() -> String {
        let script = crate::config::locate_workers_dir()
            .expect("colab-workers dir")
            .join("blender_server.py");
        local_script_sha256(&script).unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn blender_start_reattaches_a_live_matching_worker_without_relaunch() {
        let _lock = COLAB_PATH_LOCK.lock().await;
        let sha = embedded_worker_sha();
        let probe = serde_json::json!({
            "alive": true, "file_sha256": sha, "autosave": true,
            "health": {"script_sha256": sha, "model": "blender/5.2.5", "status": "ok"}
        });
        let mock = MockColabPathGuard::new(&live_vm_mock(&probe.to_string()));
        install_sleeping_ssh(&mock);
        let root = temp_root("reattach");
        let port = crate::test_support::unique_free_port();
        let server = spawn_fake_blender_worker(port, mock.dir.join("uploaded_token"), sha).await;
        let state = blender_state_in(&root, port);

        timeout(
            Duration::from_secs(90),
            start_service(&state, ServiceId::Blender),
        )
        .await
        .expect("start must not hang")
        .expect("reattach succeeds");

        let cmds = std::fs::read_to_string(mock.dir.join("commands.log")).unwrap();
        let lines: Vec<&str> = cmds.lines().collect();
        assert!(lines.contains(&"exec probe"), "{cmds}");
        assert!(
            !lines
                .iter()
                .any(|l| l.starts_with("upload") && l.ends_with("/content/blender_server.py")),
            "no worker upload on reattach: {cmds}"
        );
        assert!(
            !lines.contains(&"exec launch"),
            "no launch on reattach: {cmds}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("ssh ")),
            "no colab ssh launch: {cmds}"
        );
        assert!(!lines.iter().any(|l| l.starts_with("new")), "{cmds}");
        assert!(
            !lines.contains(&"exec rescue-copy"),
            "no rescue for a kept worker: {cmds}"
        );
        let token_uploads = lines
            .iter()
            .filter(|l| l.starts_with("upload") && l.ends_with("/run/colab-blender/token.upload"))
            .count();
        assert_eq!(token_uploads, 1, "{cmds}");
        assert!(lines.contains(&"exec token-rotation"), "{cmds}");
        let uploaded = std::fs::read_to_string(mock.dir.join("uploaded_token")).unwrap();
        assert_eq!(state.blender_worker_token().unwrap().expose(), uploaded);
        assert!(!std::fs::read_to_string(mock.dir.join("exec_stdin.log"))
            .unwrap()
            .contains("bwt-"));

        let rt = state.services.read().await[&ServiceId::Blender].clone();
        assert_eq!(rt.status, ServiceStatus::Running, "{:?}", rt.error_message);
        assert_eq!(state.pre_stop_calls.load(Ordering::Relaxed), 0);
        assert!(staged_token_files().is_empty());

        super::super::tunnel::kill_tunnel(&state, ServiceId::Blender).await;
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn blender_start_rescues_then_relaunches_a_worker_with_another_script() {
        let _lock = COLAB_PATH_LOCK.lock().await;
        let sha = embedded_worker_sha();
        let stale = "0".repeat(64);
        let probe = serde_json::json!({
            "alive": true, "file_sha256": stale, "autosave": true,
            "health": {"script_sha256": stale, "model": "blender/5.2.5", "status": "ok"}
        });
        let mock = MockColabPathGuard::new(&live_vm_mock(&probe.to_string()));
        install_sleeping_ssh(&mock);
        let root = temp_root("relaunch");
        let port = crate::test_support::unique_free_port();
        let server = spawn_fake_blender_worker(port, mock.dir.join("uploaded_token"), sha).await;
        let state = blender_state_in(&root, port);

        timeout(
            Duration::from_secs(120),
            start_service(&state, ServiceId::Blender),
        )
        .await
        .expect("start must not hang")
        .expect("relaunch succeeds");

        let cmds = std::fs::read_to_string(mock.dir.join("commands.log")).unwrap();
        let lines: Vec<&str> = cmds.lines().collect();
        let pos = |pred: &dyn Fn(&str) -> bool| lines.iter().position(|l| pred(l));
        let download =
            pos(&|l| l.starts_with("download -s colabdash-blender /content/blender_rescue_"))
                .unwrap_or_else(|| panic!("rescue download expected: {cmds}"));
        let worker_upload =
            pos(&|l| l.starts_with("upload") && l.ends_with("/content/blender_server.py"))
                .unwrap_or_else(|| panic!("worker upload expected: {cmds}"));
        let launch =
            pos(&|l| l == "exec launch").unwrap_or_else(|| panic!("launch expected: {cmds}"));
        assert!(download < worker_upload && worker_upload < launch, "{cmds}");
        assert!(!lines.contains(&"exec token-rotation"), "{cmds}");

        let rescue = state
            .blender_last_rescue()
            .expect("relaunch rescue recorded");
        assert_eq!(rescue.reason, "relaunch");
        let path = rescue.path.clone().expect("rescued file");
        assert_eq!(std::fs::read(&path).unwrap(), b"BLENDER-RESCUE-BYTES");
        let _ = std::fs::remove_file(&path);
        assert_eq!(state.pre_stop_calls.load(Ordering::Relaxed), 1);

        let launch_script = std::fs::read_to_string(mock.dir.join("exec_stdin.log")).unwrap();
        assert!(launch_script.contains("--token-file /run/colab-blender/token"));
        assert!(!launch_script.contains("bwt-") && !launch_script.contains("HF_TOKEN"));
        assert_eq!(
            state.services.read().await[&ServiceId::Blender].status,
            ServiceStatus::Running
        );

        super::super::tunnel::kill_tunnel(&state, ServiceId::Blender).await;
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reattach_verdict_requires_live_worker_same_script_and_build() {
        use super::super::tunnel::{
            blender_reattach_verdict, parse_blender_reattach_probe, BlenderProbeHealth,
            BlenderReattachProbe,
        };
        let good = BlenderReattachProbe {
            alive: true,
            file_sha256: Some("ab".repeat(32)),
            health: Some(BlenderProbeHealth {
                script_sha256: Some("AB".repeat(32)),
                model: Some("blender/5.2.5".into()),
                status: Some("loading".into()),
            }),
            autosave: false,
        };
        let sha = "ab".repeat(32);
        assert!(blender_reattach_verdict(&good, &sha, "blender/5.2.5").is_ok());
        let mut p = good.clone();
        p.alive = false;
        assert!(blender_reattach_verdict(&p, &sha, "blender/5.2.5").is_err());
        let mut p = good.clone();
        p.health = None;
        assert!(blender_reattach_verdict(&p, &sha, "blender/5.2.5").is_err());
        let mut p = good.clone();
        p.health.as_mut().unwrap().script_sha256 = Some("cd".repeat(32));
        assert!(
            blender_reattach_verdict(&p, &sha, "blender/5.2.5").is_err(),
            "running code differs"
        );
        let mut p = good.clone();
        p.file_sha256 = None;
        assert!(blender_reattach_verdict(&p, &sha, "blender/5.2.5").is_err());
        assert!(
            blender_reattach_verdict(&good, &sha, "blender/4.5.17").is_err(),
            "other build"
        );
        let mut p = good.clone();
        p.health.as_mut().unwrap().status = Some("error".into());
        assert!(blender_reattach_verdict(&p, &sha, "blender/5.2.5").is_err());

        let out = format!(
            "noise\n__COLAB_BLENDER_REATTACH__{}\n",
            serde_json::json!({"alive": true, "file_sha256": sha, "health": null, "autosave": true})
        );
        let parsed = parse_blender_reattach_probe(&out).unwrap();
        assert!(parsed.alive && parsed.autosave && parsed.health.is_none());
        assert!(parse_blender_reattach_probe("nothing").is_none());

        let script = super::super::tunnel::blender_reattach_probe_script(8000);
        assert!(script.contains("blender_server.py") && script.contains("127.0.0.1:8000/health"));
        assert!(!script.contains("bwt-"));
    }

    #[tokio::test]
    async fn worker_token_check_fails_closed_on_401_and_token_missing() {
        use axum::http::StatusCode;
        use axum::response::IntoResponse;
        let port = crate::test_support::unique_free_port();
        let app = axum::Router::new().fallback(|headers: axum::http::HeaderMap| async move {
            match headers.get("authorization").and_then(|v| v.to_str().ok()) {
                Some("Bearer bwt-good") => StatusCode::NOT_FOUND.into_response(),
                Some("Bearer bwt-missing") => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    r#"{"error":{"code":"token_missing"}}"#,
                )
                    .into_response(),
                Some("Bearer bwt-busy") => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    r#"{"error":{"code":"daemon_restarting"}}"#,
                )
                    .into_response(),
                _ => StatusCode::UNAUTHORIZED.into_response(),
            }
        });
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let tok = |s: &str| crate::state::WorkerToken::from_string(s.to_string());
        verify_blender_worker_token(port, &tok("bwt-good"), 1)
            .await
            .unwrap();
        verify_blender_worker_token(port, &tok("bwt-busy"), 1)
            .await
            .unwrap();
        for bad in ["bwt-wrong", "bwt-missing"] {
            let err = verify_blender_worker_token(port, &tok(bad), 2)
                .await
                .unwrap_err();
            assert_eq!(
                ErrorCode::classify(&err),
                ErrorCode::WorkerTokenDeliveryFailed,
                "{err}"
            );
            assert!(!err.contains(bad), "{err}");
        }
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn blender_mount_drive_false_skips_drive_even_with_the_drive_cache_on() {
        let _lock = COLAB_PATH_LOCK.lock().await;
        let sha = embedded_worker_sha();
        let probe = serde_json::json!({
            "alive": false, "file_sha256": null, "health": null, "autosave": false
        });
        let mock = MockColabPathGuard::new(&live_vm_mock(&probe.to_string()));
        install_sleeping_ssh(&mock);
        let root = temp_root("d1-cache");
        let port = crate::test_support::unique_free_port();
        let server = spawn_fake_blender_worker(port, mock.dir.join("uploaded_token"), sha).await;
        let mut cfg = crate::config::AppConfig {
            notifications_enabled: false,
            provision_retry_rounds: 1,
            use_drive_cache: true,
            ..Default::default()
        };
        let blender = cfg.services.get_mut(&ServiceId::Blender).unwrap();
        blender.local_port = port;
        blender.mount_drive = Some(false);
        let state = AppState::new_with_accounts(
            cfg,
            crate::accounts::AccountsStore::load_from_dir(root.clone()),
        );

        timeout(
            Duration::from_secs(90),
            start_service(&state, ServiceId::Blender),
        )
        .await
        .expect("start must not hang")
        .expect("start succeeds");

        let cmds = std::fs::read_to_string(mock.dir.join("commands.log")).unwrap();
        assert!(!cmds.contains("drivemount"), "{cmds}");
        assert!(
            !cmds.lines().any(|l| l == "exec other"),
            "no Drive check/mount exec: {cmds}"
        );
        assert!(
            !cmds.lines().any(|l| l == "exec rescue-copy"),
            "no autosave: {cmds}"
        );
        assert!(state
            .logs
            .read()
            .await
            .iter()
            .any(|l| l.message.contains("mount_drive = false")));

        super::super::tunnel::kill_tunnel(&state, ServiceId::Blender).await;
        server.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn gated_model_without_hf_token_fails_before_vm_allocation_and_recovers_on_config_change() {
        let mut cfg = crate::config::AppConfig {
            notifications_enabled: false,
            hf_token: None,
            ..Default::default()
        };
        cfg.services.get_mut(&ServiceId::QwenVl).unwrap().selected_model_id =
            "bilge-gemma3-27b-translate".to_string();
        let state = AppState::new(cfg);

        // 1. Plain start fails before any VM allocation / provision attempt.
        let err = start_service(&state, ServiceId::QwenVl).await.unwrap_err();
        assert_eq!(
            crate::errors::ErrorCode::classify(&err),
            crate::errors::ErrorCode::HfTokenRequired
        );
        assert_eq!(
            state
                .metrics
                .provision_attempts_total
                .load(std::sync::atomic::Ordering::Relaxed),
            0,
            "must reject locally before any VM provisioning attempt"
        );
        {
            let svcs = state.services.read().await;
            let rt = svcs.get(&ServiceId::QwenVl).unwrap();
            assert_eq!(rt.status, ServiceStatus::Error);
            assert_eq!(rt.progress.stage, crate::state::BootStage::Error);
            assert_eq!(rt.progress.stage_index, 0);
            assert_eq!(
                rt.active_model_id.as_deref(),
                Some("bilge-gemma3-27b-translate")
            );
            assert_eq!(
                state.ui_service_copy(rt.clone()).error_code,
                Some(crate::errors::ErrorCode::HfTokenRequired)
            );
        }

        // 2. Deploying to an existing machine also fails BEFORE adopting or mutating GPU config.
        let orig_gpu = state
            .config
            .read()
            .await
            .services
            .get(&ServiceId::QwenVl)
            .unwrap()
            .gpu;
        let err_machine = start_service_on_machine(
            &state,
            ServiceId::QwenVl,
            "ep-existing-1",
            Some("bilge-gemma3-27b-translate".to_string()),
        )
        .await
        .unwrap_err();
        assert_eq!(
            crate::errors::ErrorCode::classify(&err_machine),
            crate::errors::ErrorCode::HfTokenRequired
        );
        assert_eq!(
            state
                .config
                .read()
                .await
                .services
                .get(&ServiceId::QwenVl)
                .unwrap()
                .gpu,
            orig_gpu
        );

        // 3. Saving a non-empty hf_token clears the stale HF error back to Sleeping.
        let tmp_cfg = std::env::temp_dir().join(format!(
            "colab-dash-hf-recover-{}.json",
            uuid::Uuid::new_v4().simple()
        ));
        let mut patch = serde_json::Map::new();
        patch.insert("hf_token".to_string(), serde_json::json!("hf_test_token_123"));
        crate::commands::update_config_to_path(&state, &patch, Some(&tmp_cfg))
            .await
            .expect("update_config succeeds");
        {
            let svcs = state.services.read().await;
            let rt = svcs.get(&ServiceId::QwenVl).unwrap();
            assert_eq!(rt.status, ServiceStatus::Sleeping);
            assert!(rt.error_message.is_none());
            assert_eq!(rt.progress.stage, crate::state::BootStage::Idle);
        }

        // 4. Switching model clears a stale HF error, but never clears a VM_STOP_FAILED warning.
        {
            let mut svcs = state.services.write().await;
            let rt = svcs.get_mut(&ServiceId::QwenVl).unwrap();
            rt.status = ServiceStatus::Error;
            rt.error_message = Some(format!(
                "{} `colabdash-qwen_vl`: boom. It may still be running and consuming compute units.",
                crate::colab::tunnel::STOP_FAILED_PREFIX
            ));
        }
        let mut model_patch = serde_json::Map::new();
        model_patch.insert(
            "services".to_string(),
            serde_json::json!({"qwen_vl": {"selected_model_id": "qwen38-27b"}}),
        );
        crate::commands::update_config_to_path(&state, &model_patch, Some(&tmp_cfg))
            .await
            .expect("update_config succeeds");
        {
            let svcs = state.services.read().await;
            let rt = svcs.get(&ServiceId::QwenVl).unwrap();
            assert_eq!(
                rt.status,
                ServiceStatus::Error,
                "must keep VM_STOP_FAILED warning visible"
            );
        }

        let _ = std::fs::remove_file(&tmp_cfg);
    }

    #[tokio::test]
    async fn gated_preflight_failure_preserves_already_running_service() {
        let state = AppState::new(crate::config::AppConfig {
            notifications_enabled: false,
            hf_token: None,
            ..Default::default()
        });
        {
            let mut svcs = state.services.write().await;
            let rt = svcs.get_mut(&ServiceId::QwenVl).unwrap();
            rt.status = ServiceStatus::Running;
            rt.active_model_id = Some("qwen38-27b".to_string());
            rt.tunnel_connected = true;
        }

        let err = start_service_with_options(
            &state,
            ServiceId::QwenVl,
            Some("bilge-gemma3-27b-translate".to_string()),
            None,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(
            crate::errors::ErrorCode::classify(&err),
            crate::errors::ErrorCode::HfTokenRequired
        );
        let svcs = state.services.read().await;
        let rt = svcs.get(&ServiceId::QwenVl).unwrap();
        assert_eq!(rt.status, ServiceStatus::Running);
        assert_eq!(rt.active_model_id.as_deref(), Some("qwen38-27b"));
        assert!(rt.tunnel_connected);
        assert!(rt.error_message.is_none());
    }

    #[tokio::test]
    async fn stop_while_hf_preflight_pending_aborts_before_vm_allocation() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        use tokio::sync::Notify;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().unwrap().port();
        let hit = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let hit_srv = Arc::clone(&hit);
        let release_srv = Arc::clone(&release);
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let hit_srv = Arc::clone(&hit_srv);
                let release_srv = Arc::clone(&release_srv);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    hit_srv.notify_one();
                    release_srv.notified().await;
                    let _ = sock
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK")
                        .await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let _hf_guard =
            super::super::hf_preflight::set_test_hf_base_url(&format!("http://127.0.0.1:{port}"));

        let mut cfg = crate::config::AppConfig {
            notifications_enabled: false,
            hf_token: Some("hf_synthetic_cancel_test".to_string()),
            ..Default::default()
        };
        cfg.services
            .get_mut(&ServiceId::QwenVl)
            .unwrap()
            .selected_model_id = "bilge-gemma3-27b-translate".to_string();
        let state = AppState::new(cfg);

        let st_start = Arc::clone(&state);
        let start_task = tokio::spawn(async move { start_service(&st_start, ServiceId::QwenVl).await });

        // Wait until the preflight request actually reaches the delayed loopback HF mock.
        timeout(Duration::from_secs(5), hit.notified())
            .await
            .expect("preflight should reach mock HF server");

        // Verify the distinct checking_access stage (no fake 0/8, repo-only detail).
        {
            let svcs = state.services.read().await;
            let rt = svcs.get(&ServiceId::QwenVl).unwrap();
            assert_eq!(rt.status, ServiceStatus::Starting);
            assert_eq!(rt.progress.stage, crate::state::BootStage::CheckingAccess);
            assert_eq!(rt.progress.stage_index, 0);
            assert_eq!(rt.progress.stage_total, 0);
            assert_eq!(
                rt.progress.detail.as_deref(),
                Some("BILGEM-AI/Bilge-gemma3-27b-translate")
            );
        }

        // Calling stop_service while checking_access is pending cancels preflight cleanly
        // without issuing `colab stop` (never touches any unrelated VM) or requesting a new VM.
        let stop_res = timeout(
            Duration::from_secs(5),
            stop_service(&state, ServiceId::QwenVl),
        )
        .await
        .expect("stop_service must finish promptly during checking_access");
        assert!(stop_res.is_ok(), "{stop_res:?}");
        release.notify_waiters();

        let err = timeout(Duration::from_secs(5), start_task)
            .await
            .expect("start_service must abort promptly on cancel")
            .expect("join")
            .unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
        assert_eq!(
            state
                .metrics
                .provision_attempts_total
                .load(std::sync::atomic::Ordering::Relaxed),
            0,
            "VM provisioning must never start after cancellation during HF preflight"
        );
        {
            let svcs = state.services.read().await;
            let rt = svcs.get(&ServiceId::QwenVl).unwrap();
            assert_eq!(rt.status, ServiceStatus::Sleeping);
            assert_eq!(rt.progress.stage, crate::state::BootStage::Idle);
            assert!(rt.error_message.is_none());
        }

        server.abort();
    }
}
