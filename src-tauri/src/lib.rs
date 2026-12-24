pub mod accounts;
pub mod anthropic;
pub mod api;
pub mod audio_playback;
pub mod backup;
pub mod blender_cli;
pub mod blender_gateway;
pub mod chats;
pub mod colab;
pub mod commands;
pub mod config;
pub mod diagnostics;
pub mod images;
pub mod machines;
pub mod mcp;
pub mod notifications;
pub mod process;
pub mod secrets;
pub mod skills;
pub mod state;
pub mod status_cli;
pub mod tray;
pub mod env_check;
pub mod errors;
pub mod files;
pub mod gateway;
pub mod history;
pub mod insights;
pub mod job_ledger;
pub mod jobs;
pub mod updater;
pub mod usage_history;
pub mod video;
pub mod watchdog;
pub mod webui;

#[cfg(test)]
pub(crate) mod test_support;

use crate::config::AppConfig;
use crate::state::AppState;
use std::sync::{Arc, OnceLock};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, WindowEvent};

static EXIT_CLEANUP_STATE: OnceLock<Arc<AppState>> = OnceLock::new();
/// Interval of `: waking` SSE comments sent to API clients while a stopped service cold-boots,
/// so HTTP clients and proxies do not time out the idle connection.
pub(crate) const SSE_WAKE_KEEPALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);

const APP_ICON_PNG_512: &[u8] = include_bytes!("../icons/icon.png");
#[cfg(target_os = "linux")]
const APP_ICON_PNG_256: &[u8] = include_bytes!("../icons/128x128@2x.png");
const APP_ICON_PNG_128: &[u8] = include_bytes!("../icons/128x128.png");
#[cfg(target_os = "linux")]
const APP_ICON_PNG_32: &[u8] = include_bytes!("../icons/32x32.png");

#[cfg(target_os = "linux")]
fn compute_desktop_integration_stamp(exec_cmd: &str, icon_value: &str) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(b"colab-desktop-v1:");
    hasher.update(exec_cmd.as_bytes());
    hasher.update(b":");
    hasher.update(icon_value.as_bytes());
    for bytes in [
        APP_ICON_PNG_512,
        APP_ICON_PNG_256,
        APP_ICON_PNG_128,
        APP_ICON_PNG_32,
    ] {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(target_os = "linux")]
fn ensure_linux_desktop_integration_in(
    data_dir: &std::path::Path,
    exec_cmd: &str,
) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let hicolor_dir = data_dir.join("icons").join("hicolor");
    let apps_dir = data_dir.join("applications");
    let icon_512_path = hicolor_dir
        .join("512x512")
        .join("apps")
        .join("colab-dashboard.png");
    let icon_value = icon_512_path.to_string_lossy().to_string();
    let primary_path = apps_dir.join("colab-dashboard.desktop");
    let alias_path = apps_dir.join("io.github.colab-dashboard.desktop");
    let stamp_dir = data_dir.join("colab-dashboard");
    let stamp_path = stamp_dir.join(".desktop-integration.sha256");

    let expected_stamp = compute_desktop_integration_stamp(exec_cmd, &icon_value);
    if std::fs::read_to_string(&stamp_path).ok().as_deref() == Some(expected_stamp.as_str())
        && primary_path.is_file()
        && alias_path.is_file()
        && icon_512_path.is_file()
    {
        return None;
    }

    let mut changed = false;
    let icon_targets: &[(&str, &[u8])] = &[
        ("512x512", APP_ICON_PNG_512),
        ("256x256", APP_ICON_PNG_256),
        ("128x128", APP_ICON_PNG_128),
        ("32x32", APP_ICON_PNG_32),
    ];
    for (size, bytes) in icon_targets {
        let dir = hicolor_dir.join(size).join("apps");
        if std::fs::create_dir_all(&dir).is_ok() {
            for filename in ["colab-dashboard.png", "io.github.colab-dashboard.png"] {
                let path = dir.join(filename);
                let needs_write = std::fs::read(&path)
                    .map(|existing| existing != *bytes)
                    .unwrap_or(true);
                if needs_write && std::fs::write(&path, bytes).is_ok() {
                    changed = true;
                }
            }
        }
    }

    if std::fs::create_dir_all(&apps_dir).is_ok() {
        let primary_desktop = format!(
            "[Desktop Entry]\nType=Application\nName=Colab Dashboard\nComment=GPU AI orchestrator for Google Colab\nExec=\"{exec_cmd}\"\nIcon={icon_value}\nTerminal=false\nCategories=Development;Utility;\nStartupWMClass=colab-dashboard\n"
        );
        if std::fs::read_to_string(&primary_path).ok().as_deref() != Some(&primary_desktop)
            && std::fs::write(&primary_path, primary_desktop).is_ok()
        {
            changed = true;
        }

        // Hidden Wayland app_id alias for Tauri bundle identifier matching
        let alias_desktop = format!(
            "[Desktop Entry]\nType=Application\nName=Colab Dashboard\nExec=\"{exec_cmd}\"\nIcon={icon_value}\nTerminal=false\nNoDisplay=true\nStartupWMClass=io.github.colab-dashboard\n"
        );
        if std::fs::read_to_string(&alias_path).ok().as_deref() != Some(&alias_desktop)
            && std::fs::write(&alias_path, alias_desktop).is_ok()
        {
            changed = true;
        }
    }

    if std::fs::create_dir_all(&stamp_dir).is_ok() {
        let _ = std::fs::write(&stamp_path, &expected_stamp);
    }

    if changed {
        Some((hicolor_dir, apps_dir))
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn refresh_linux_desktop_caches(hicolor_dir: &std::path::Path, apps_dir: &std::path::Path) {
    let _ = std::process::Command::new("gtk-update-icon-cache")
        .args(["-f", "-t"])
        .arg(hicolor_dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let _ = std::process::Command::new("update-desktop-database")
        .arg(apps_dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let sycoca_ok = std::process::Command::new("kbuildsycoca6")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !sycoca_ok {
        let _ = std::process::Command::new("kbuildsycoca5")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// Installs user-local hicolor icons and `.desktop` entries on Linux so Wayland/KDE/GNOME
/// taskbars, titlebars, Alt+Tab, and `notify-send` notifications display the real app icon
/// even when launched from a local binary or AppImage.
#[cfg(target_os = "linux")]
fn ensure_linux_desktop_integration() {
    let Some(data_dir) = dirs::data_dir() else {
        return;
    };
    let exec_cmd = std::env::var("APPIMAGE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .map(|p| p.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| "colab-dashboard".to_string());

    if let Some((hicolor_dir, apps_dir)) = ensure_linux_desktop_integration_in(&data_dir, &exec_cmd) {
        std::thread::spawn(move || refresh_linux_desktop_caches(&hicolor_dir, &apps_dir));
    }
}

fn validate_external_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty.".to_string());
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|e| format!("Invalid URL: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed.to_string()),
        other => Err(format!("Unsupported URL scheme `{other}`; only http and https are allowed.")),
    }
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), errors::CommandError> {
    let valid_url = validate_external_url(&url)?;
    #[cfg(target_os = "linux")]
    {
        let mut open = std::process::Command::new("xdg-open");
        process::scrub_appimage_env_std(&mut open);
        open.arg(&valid_url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to open browser via xdg-open: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&valid_url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to open browser via open: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &valid_url])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to open browser via start: {e}"))?;
        return Ok(());
    }
    // Only reachable on platforms other than Linux/macOS/Windows, where every branch above returns.
    #[allow(unreachable_code)]
    Err("Unsupported operating system for opening external URLs.".into())
}

#[tauri::command]
fn open_main_dashboard(app: tauri::AppHandle, tab: Option<String>) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    if let Some(target_tab) = tab {
        let _ = app.emit_to("main", "navigate-tab", target_tab);
    }
}

#[cfg(unix)]
fn single_instance_socket_path_for(
    runtime_base: &std::path::Path,
    config_dir: Option<&std::path::Path>,
    home_dir: Option<&std::path::Path>,
) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};

    let scope = config_dir
        .or(home_dir)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "default".to_string());
    let digest = Sha256::digest(scope.as_bytes());
    let suffix: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    // Keep socket filename compact inside runtime_dir/temp_dir so Unix SUN_LEN (108 bytes) is never exceeded.
    runtime_base.join(format!("cd-{suffix}.sock"))
}

#[cfg(unix)]
fn single_instance_socket_path() -> std::path::PathBuf {
    let base = dirs::runtime_dir().unwrap_or_else(std::env::temp_dir);
    single_instance_socket_path_for(
        &base,
        dirs::config_dir().as_deref(),
        dirs::home_dir().as_deref(),
    )
}

/// Ensures only one desktop instance runs at a time (preventing duplicate system tray icons).
/// If another instance is already running, asks it to show/focus its window and returns `None`.
#[cfg(unix)]
fn acquire_single_instance() -> Option<std::os::unix::net::UnixListener> {
    use std::io::Write;
    use std::os::unix::net::{UnixListener, UnixStream};

    let sock_path = single_instance_socket_path();
    if let Ok(mut stream) = UnixStream::connect(&sock_path) {
        let _ = stream.write_all(b"SHOW\n");
        let _ = stream.flush();
        return None;
    }
    let _ = std::fs::remove_file(&sock_path);
    if let Some(parent) = sock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match UnixListener::bind(&sock_path) {
        Ok(listener) => {
            let _ = listener.set_nonblocking(true);
            Some(listener)
        }
        Err(_) => None,
    }
}

extern "C" fn atexit_kill_child_groups() {
    if let Some(state) = EXIT_CLEANUP_STATE.get() {
        state.kill_all_child_groups_sync();
    }
    #[cfg(unix)]
    {
        let _ = std::fs::remove_file(single_instance_socket_path());
    }
}

fn init_tracing() {
    let mut bad_rust_log = None;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|e| {
        if std::env::var_os("RUST_LOG").is_some() {
            bad_rust_log = Some(e.to_string());
        }
        "colab_dashboard_lib=info".into()
    });
    let json_format = std::env::var("COLAB_DASHBOARD_LOG_FORMAT")
        .map(|v| v.trim().eq_ignore_ascii_case("json"))
        .unwrap_or(false);
    if json_format {
        let _ = tracing_subscriber::fmt()
            .json()
            .with_env_filter(filter)
            .with_current_span(false)
            .try_init();
    } else {
        let _ = tracing_subscriber::fmt()
            .compact()
            .with_env_filter(filter)
            .try_init();
    }
    if let Some(e) = bad_rust_log {
        tracing::warn!("config.env_invalid: RUST_LOG could not be parsed ({e}); using colab_dashboard_lib=info");
    }
}

pub fn run() {
    #[cfg(unix)]
    let single_instance_listener = match acquire_single_instance() {
        Some(listener) => Some(listener),
        None => {
            // Another instance is already running and has been signaled to focus its window.
            return;
        }
    };

    #[cfg(target_os = "linux")]
    ensure_linux_desktop_integration();

    init_tracing();
    env_check::warn_on_bad_environment();

    let cfg = AppConfig::load();
    // Separate from config.json so config commands, diagnostics and downgrade salvage never
    // see it. On failure the Blender gateway stays closed (empty key) instead of aborting.
    let blender_api_key = match config::ensure_blender_api_key(&AppConfig::app_config_dir()) {
        Ok(key) => key,
        Err(e) => {
            tracing::error!(error = %e, "blender_api_key.unavailable: Blender gateway disabled");
            String::new()
        }
    };
    let accounts_store = accounts::AccountsStore::load_from_default_dir();
    let app_state =
        AppState::new_with_accounts_and_blender_key(cfg, accounts_store, blender_api_key);
    let _ = EXIT_CLEANUP_STATE.set(Arc::clone(&app_state));
    #[cfg(unix)]
    unsafe {
        extern "C" {
            fn atexit(cb: extern "C" fn()) -> std::os::raw::c_int;
            fn signal(
                sig: std::os::raw::c_int,
                handler: extern "C" fn(std::os::raw::c_int),
            ) -> usize;
        }
        const SIGINT: std::os::raw::c_int = 2;
        const SIGTERM: std::os::raw::c_int = 15;
        atexit(atexit_kill_child_groups);
        signal(SIGTERM, process::signal_safe_term_child_groups);
        signal(SIGINT, process::signal_safe_term_child_groups);
    }

    let state_for_setup = Arc::clone(&app_state);
    let state_for_window = Arc::clone(&app_state);
    let state_for_exit = Arc::clone(&app_state);

    tauri::Builder::default()
        .manage(app_state)
        .setup(move |app| {
            // Attach AppHandle to AppState for live Tauri event emission, then spawn background tasks
            let handle = app.handle().clone();

            #[cfg(unix)]
            if let Some(std_listener) = single_instance_listener {
                let focus_handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    if let Ok(listener) = tokio::net::UnixListener::from_std(std_listener) {
                        while let Ok((mut stream, _)) = listener.accept().await {
                            use tokio::io::AsyncReadExt;
                            let mut buf = [0u8; 32];
                            let _ = stream.read(&mut buf).await;
                            if let Some(win) = focus_handle.get_webview_window("main") {
                                let _ = win.show();
                                let _ = win.unminimize();
                                let _ = win.set_focus();
                            }
                        }
                    }
                });
            }

            let init_state = Arc::clone(&state_for_setup);
            tauri::async_runtime::spawn(async move {
                #[cfg(unix)]
                {
                    let sig_state = Arc::clone(&init_state);
                    let sig_handle = handle.clone();
                    tokio::spawn(async move {
                        use tokio::signal::unix::{signal, SignalKind};
                        let mut sigterm = signal(SignalKind::terminate()).ok();
                        let mut sigint = signal(SignalKind::interrupt()).ok();
                        tokio::select! {
                            _ = async {
                                if let Some(ref mut s) = sigterm {
                                    let _ = s.recv().await;
                                } else {
                                    std::future::pending::<()>().await;
                                }
                            } => {}
                            _ = async {
                                if let Some(ref mut s) = sigint {
                                    let _ = s.recv().await;
                                } else {
                                    std::future::pending::<()>().await;
                                }
                            } => {}
                        }
                        let cleanup_state = Arc::clone(&sig_state);
                        let _ = tokio::task::spawn_blocking(move || {
                            cleanup_state.kill_all_child_groups_sync();
                        })
                        .await;
                        sig_handle.exit(0);
                        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                        std::process::exit(0);
                    });
                }

                init_state.set_app_handle(handle).await;
                api::spawn_api_server(Arc::clone(&init_state));
                watchdog::spawn_watchdog(Arc::clone(&init_state));
                notifications::spawn_attention_monitor(Arc::clone(&init_state));
                let _ = init_state.job_ledger.recover_interrupted().await;

                // Auto-load CU balance on startup (and auto-import active CLI account if accounts list is empty)
                let startup_usage_state = Arc::clone(&init_state);
                tokio::spawn(async move {
                    let mut has_accounts = !startup_usage_state.list_account_summaries().await.is_empty();
                    if !has_accounts {
                        if let Ok(imported) = accounts::import_cli_account(&startup_usage_state).await {
                            startup_usage_state
                                .push_log(
                                    None,
                                    state::LogLevel::Info,
                                    format!("Auto-imported active CLI account: {}", imported.email),
                                )
                                .await;
                            has_accounts = true;
                        }
                    }
                    if has_accounts {
                        if let Err(e) = accounts::refresh_all_accounts_usage(&startup_usage_state).await {
                            startup_usage_state
                                .push_log(
                                    None,
                                    state::LogLevel::Debug,
                                    format!("Startup multi-account CU balance check skipped: {e}"),
                                )
                                .await;
                        }
                    } else if let Err(e) = colab::get_usage(&startup_usage_state).await {
                        startup_usage_state
                            .push_log(
                                None,
                                state::LogLevel::Debug,
                                format!("Startup CU balance check skipped: {e}"),
                            )
                            .await;
                    }
                });

                // Background GitHub Releases update check on startup (when enabled in config)
                let startup_update_state = Arc::clone(&init_state);
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    let auto_check = startup_update_state.config.read().await.auto_check_updates;
                    if auto_check {
                        if let Err(e) = updater::check_for_updates(&startup_update_state).await {
                            startup_update_state
                                .push_log(
                                    None,
                                    state::LogLevel::Debug,
                                    format!("Startup update check skipped: {e}"),
                                )
                                .await;
                        }
                    }
                });
            });

            // Build System Tray menu with live active machine count & resource summary
            let initial_summary = tray::TraySummary {
                active_count: 0,
                balance_cu: None,
                burn_rate_per_hour: None,
                machines: Vec::new(),
                turkish: state_for_setup
                    .config
                    .try_read()
                    .map(|c| c.language.trim().eq_ignore_ascii_case("tr"))
                    .unwrap_or(false),
            };
            let tray_menu = tray::build_tray_menu(app.handle(), &initial_summary)?;

            let mut tray_builder = TrayIconBuilder::with_id(tray::TRAY_ICON_ID)
                .menu(&tray_menu)
                .title("0")
                .tooltip(tray::format_tooltip(&initial_summary))
                .on_menu_event(move |app_handle, event| {
                    tray::handle_tray_menu_event(app_handle, event.id().as_ref());
                })
                .on_tray_icon_event(|tray_icon, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        tray::open_or_focus_detail_window(tray_icon.app_handle());
                    }
                });

            let window_icon = tauri::image::Image::from_bytes(APP_ICON_PNG_512)
                .ok()
                .or_else(|| app.default_window_icon().cloned());
            if let Some(ref icon) = window_icon {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.set_icon(icon.clone());
                }
            }

            let badged_tray_icon = tray::render_badged_tray_icon(APP_ICON_PNG_128, 0)
                .or(window_icon);
            if let Some(icon) = badged_tray_icon {
                tray_builder = tray_builder.icon(icon);
            }

            let _tray = tray_builder.build(app)?;
            tray::spawn_tray_sync_loop(app.handle().clone(), Arc::clone(&state_for_setup));
            Ok(())
        })
        .on_window_event(move |window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    let close_to_tray = state_for_window
                        .config
                        .try_read()
                        .map(|c| c.close_to_tray)
                        .unwrap_or(true);
                    if close_to_tray {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            open_main_dashboard,
            open_external_url,
            commands::get_dashboard_state,
            commands::get_config,
            commands::save_config,
            commands::update_config,
            commands::check_colab_setup,
            commands::refresh_usage,
            commands::start_service,
            commands::start_service_with_options,
            commands::stop_service,
            commands::stop_services,
            commands::kill_all_vms,
            commands::connect_drive,
            commands::confirm_drive_auth,
            commands::get_logs,
            commands::clear_logs,
            commands::add_custom_model,
            commands::remove_custom_model,
            commands::inspect_hf_model,
            commands::browse_drive_models,
            commands::inspect_drive_model,
            commands::complete_tutorial,
            commands::dismiss_onboarding,
            commands::test_notification,
            commands::setup_persistent_drive,
            commands::cancel_desktop_drive_auth,
            commands::clear_persistent_drive,
            commands::inspect_drive_cache,
            commands::drive_cache_inventory,
            commands::trash_drive_cache_repo,
            commands::get_catalog,
            commands::export_diagnostics,
            commands::save_diagnostics_file,
            commands::get_blender_skill_targets,
            commands::install_blender_skill,
            commands::get_cli_shim_status,
            commands::install_cli_shim,
            commands::sync_tutorial_sha,
            commands::complete_tour_section,
            commands::reset_tutorials,
            commands::list_chats,
            commands::create_chat,
            commands::save_chat,
            commands::rename_chat,
            commands::delete_chat,
            commands::list_image_history,
            commands::save_image_history,
            commands::delete_image_history,
            commands::clear_image_history,
            commands::get_mcp_activity,
            commands::clear_mcp_activity,
            commands::approve_mcp_call,
            commands::reject_mcp_call,
            commands::get_mcp_connection_info,
            commands::list_accounts,
            commands::start_add_account,
            commands::complete_add_account,
            commands::cancel_add_account,
            commands::import_cli_account,
            commands::remove_account,
            commands::switch_account,
            commands::switch_account_with_stop,
            commands::refresh_all_accounts_usage,
            commands::list_machines,
            commands::stop_machine,
            commands::start_service_on_machine,
            commands::approve_fallback_gpu,
            commands::request_machine,
            commands::cancel_machine_request,
            commands::probe_machine_load,
            commands::get_usage_history,
            commands::list_jobs,
            commands::get_job_log,
            commands::get_job_metrics,
            commands::get_insights,
            commands::list_session_history,
            commands::get_recent_activity,
            commands::export_backup,
            commands::import_backup,
            commands::list_jobs_ledger,
            commands::retry_job,
            commands::check_for_updates,
            commands::get_cached_update_status,
            commands::install_update,
            commands::get_audio_playback_capabilities,
            commands::play_audio_clip,
            commands::stop_audio_clip,
            commands::get_api_keys_status,
            commands::rotate_router_api_key,
            commands::rotate_service_api_key,
            commands::revoke_service_api_key,
            commands::set_service_api_keys_enabled,
            commands::list_external_endpoints,
            commands::upsert_external_endpoint,
            commands::delete_external_endpoint,
            commands::check_external_endpoint,
            commands::list_vm_files,
            commands::list_local_files,
            commands::list_drive_files,
            commands::start_file_transfer,
            commands::cancel_file_transfer,
            commands::get_connector_status,
            commands::export_connector_notebook,
            commands::set_connector_id_token,
            commands::verify_connector_connection,
            commands::confirm_tray_quit,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Colab Dashboard Tauri application")
        .run(move |app_handle, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                audio_playback::stop_active_playback();
                let _ = app_handle.remove_tray_by_id(tray::TRAY_ICON_ID);
                state_for_exit.kill_all_child_groups_sync();
                #[cfg(unix)]
                {
                    let _ = std::fs::remove_file(single_instance_socket_path());
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_external_url_allows_only_http_and_https() {
        assert_eq!(
            validate_external_url(" https://accounts.google.com/o/oauth2/auth?x=1 ").unwrap(),
            "https://accounts.google.com/o/oauth2/auth?x=1"
        );
        assert!(validate_external_url("http://127.0.0.1:8765/health").is_ok());
        assert!(validate_external_url("").is_err());
        assert!(validate_external_url("javascript:alert(1)").is_err());
        assert!(validate_external_url("file:///etc/passwd").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn single_instance_socket_path_isolates_distinct_config_dirs() {
        let runtime = std::path::Path::new("/run/user/1000");
        let a = single_instance_socket_path_for(
            runtime,
            Some(std::path::Path::new(concat!("/", "home/user/.config"))),
            Some(std::path::Path::new(concat!("/", "home/user"))),
        );
        let b = single_instance_socket_path_for(
            runtime,
            Some(std::path::Path::new("/tmp/e2e-sandbox-1/.config")),
            Some(std::path::Path::new("/tmp/e2e-sandbox-1")),
        );
        let a2 = single_instance_socket_path_for(
            runtime,
            Some(std::path::Path::new(concat!("/", "home/user/.config"))),
            Some(std::path::Path::new(concat!("/", "home/user"))),
        );
        assert_ne!(a, b);
        assert_eq!(a, a2);
        let long_cfg = std::path::PathBuf::from(format!("/tmp/{}", "a".repeat(180)));
        let long_sock = single_instance_socket_path_for(
            std::path::Path::new("/tmp"),
            Some(&long_cfg),
            None,
        );
        assert!(
            long_sock.to_string_lossy().len() < 100,
            "Unix socket path must stay under SUN_LEN: {}",
            long_sock.display()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_integration_stamp_skips_redundant_writes_and_invalidates_on_exec_change() {
        let tmp = std::env::temp_dir().join(format!("cd-desktop-stamp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();

        let cold = ensure_linux_desktop_integration_in(&tmp, "/usr/bin/colab-dashboard");
        assert!(cold.is_some(), "cold run should write assets and request cache refresh");

        let mut warm_us = Vec::with_capacity(5);
        for _ in 0..5 {
            let t0 = std::time::Instant::now();
            let warm = ensure_linux_desktop_integration_in(&tmp, "/usr/bin/colab-dashboard");
            warm_us.push(t0.elapsed().as_micros());
            assert!(warm.is_none(), "warm run with unchanged stamp should skip writes & cache cmds");
        }
        eprintln!("desktop_integration_warm_5_runs_us={warm_us:?}");

        let changed_exec = ensure_linux_desktop_integration_in(&tmp, "/opt/colab-dashboard");
        assert!(changed_exec.is_some(), "changed exec path should invalidate stamp and rewrite");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
