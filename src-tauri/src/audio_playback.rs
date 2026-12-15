//! Runtime audio playback capability probing and native Linux fallback.
//!
//! On Linux, Tauri's WebKit2GTK WebView relies on GStreamer's `autoaudiosink` and `wavparse`
//! (both shipped in `gst-plugins-good`) when an HTML `<audio>` element initializes. When
//! `gst-plugins-good` is missing, WebKit2GTK passes a `NULL` `GstElement*` to
//! `g_signal_connect_data` and aborts `WebKitWebProcess` with `SIGABRT`.
//!
//! To prevent that WebView crash, this module probes whether GStreamer can safely instantiate
//! `autoaudiosink` and `wavparse` on Linux and exposes a safe native audio-player fallback
//! (`pw-play`, `paplay`, `ffplay`, `mpv`, `aplay`) that plays clips out-of-process without
//! mounting `<audio>` in WebKit2GTK.

use crate::process;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use tokio::sync::oneshot;

/// GStreamer elements required by WebKit2GTK to mount `<audio>` without aborting, paired with
/// the shared-library plugin filename that supplies each element when `gst-inspect-1.0` is absent.
pub const REQUIRED_GSTREAMER_ELEMENTS: &[(&str, &str)] = &[
    ("autoaudiosink", "libgstautodetect.so"),
    ("wavparse", "libgstwavparse.so"),
];

/// Maximum decoded audio clip size accepted by `play_audio_clip` (50 MiB).
pub const MAX_AUDIO_CLIP_BYTES: usize = 50 * 1024 * 1024;

const WAV_PLAYER_CANDIDATES: &[&str] = &["pw-play", "paplay", "ffplay", "mpv", "aplay"];
const MP3_PLAYER_CANDIDATES: &[&str] = &["ffplay", "mpv", "pw-play", "paplay"];

const STANDARD_GST_PLUGIN_DIRS: &[&str] = &[
    "/usr/lib/gstreamer-1.0",
    "/usr/lib64/gstreamer-1.0",
    "/usr/lib/x86_64-linux-gnu/gstreamer-1.0",
    "/usr/lib/aarch64-linux-gnu/gstreamer-1.0",
    "/usr/local/lib/gstreamer-1.0",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudioPlaybackCapabilities {
    /// True when the embedded WebView can safely mount `<audio>` elements without crashing.
    pub webview_audio_supported: bool,
    /// True when the Rust backend can play synthesized clips via a local system audio player.
    pub native_playback_available: bool,
    /// Selected native fallback player command name, if available.
    pub native_player: Option<String>,
    /// GStreamer elements missing on Linux (e.g. `["autoaudiosink", "wavparse"]`).
    pub missing_gstreamer_elements: Vec<String>,
}

struct ActivePlayback {
    id: u64,
    stop_tx: oneshot::Sender<()>,
}

static ACTIVE_PLAYBACK: OnceLock<Mutex<Option<ActivePlayback>>> = OnceLock::new();
static NEXT_PLAYBACK_ID: AtomicU64 = AtomicU64::new(1);

fn active_playback_slot() -> &'static Mutex<Option<ActivePlayback>> {
    ACTIVE_PLAYBACK.get_or_init(|| Mutex::new(None))
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Validates and normalizes the requested audio format (`"wav"` or `"mp3"`).
pub fn normalize_audio_format(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "wav" => Ok("wav"),
        "mp3" => Ok("mp3"),
        other => Err(format!(
            "Unsupported audio format `{other}`; expected `wav` or `mp3`."
        )),
    }
}

/// Decodes a base64-encoded audio clip while enforcing non-empty and maximum-size bounds.
pub fn decode_audio_payload(audio_b64: &str) -> Result<Vec<u8>, String> {
    let trimmed = audio_b64.trim();
    if trimmed.is_empty() {
        return Err("Audio clip payload is empty.".to_string());
    }
    // Base64 expands 3 bytes into 4 chars; reject oversized payloads before allocating.
    let max_b64_len = (MAX_AUDIO_CLIP_BYTES / 3 + 2) * 4;
    if trimmed.len() > max_b64_len {
        return Err(format!(
            "Audio clip exceeds the maximum supported size of {} MiB.",
            MAX_AUDIO_CLIP_BYTES / (1024 * 1024)
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .map_err(|e| format!("Invalid base64 audio payload: {e}"))?;
    if bytes.is_empty() {
        return Err("Audio clip payload is empty.".to_string());
    }
    if bytes.len() > MAX_AUDIO_CLIP_BYTES {
        return Err(format!(
            "Audio clip exceeds the maximum supported size of {} MiB.",
            MAX_AUDIO_CLIP_BYTES / (1024 * 1024)
        ));
    }
    Ok(bytes)
}

/// Picks the best available native audio player for the given normalized audio format.
pub fn select_native_player<F>(format: &str, mut command_exists: F) -> Option<&'static str>
where
    F: FnMut(&str) -> bool,
{
    let candidates = match format {
        "mp3" => MP3_PLAYER_CANDIDATES,
        _ => WAV_PLAYER_CANDIDATES,
    };
    candidates.iter().copied().find(|cmd| command_exists(cmd))
}

/// Builds non-interactive CLI arguments for a supported native audio player.
pub fn build_native_player_args(player: &str, file_path: &Path) -> Vec<OsString> {
    match player {
        "ffplay" => vec![
            OsString::from("-nodisp"),
            OsString::from("-autoexit"),
            OsString::from("-loglevel"),
            OsString::from("error"),
            file_path.as_os_str().to_os_string(),
        ],
        "mpv" => vec![
            OsString::from("--no-video"),
            OsString::from("--really-quiet"),
            file_path.as_os_str().to_os_string(),
        ],
        "aplay" => vec![OsString::from("-q"), file_path.as_os_str().to_os_string()],
        _ => vec![file_path.as_os_str().to_os_string()],
    }
}

/// Collects candidate GStreamer 1.0 plugin directories from environment overrides and standard
/// Linux library paths (used when `gst-inspect-1.0` is not installed).
pub fn collect_gst_plugin_dirs<G>(get_env: G, home_dir: Option<&Path>) -> Vec<PathBuf>
where
    G: Fn(&str) -> Option<String>,
{
    let mut dirs = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !path.as_os_str().is_empty() && !dirs.contains(&path) {
            dirs.push(path);
        }
    };

    for var in [
        "GST_PLUGIN_PATH_1_0",
        "GST_PLUGIN_PATH",
        "GST_PLUGIN_SYSTEM_PATH_1_0",
        "GST_PLUGIN_SYSTEM_PATH",
    ] {
        if let Some(raw) = get_env(var) {
            for entry in std::env::split_paths(&raw) {
                push_unique(entry);
            }
        }
    }

    if let Some(home) = home_dir {
        push_unique(
            home.join(".local")
                .join("share")
                .join("gstreamer-1.0")
                .join("plugins"),
        );
    }

    for std_dir in STANDARD_GST_PLUGIN_DIRS {
        push_unique(PathBuf::from(std_dir));
    }

    dirs
}

/// Returns true if any candidate GStreamer plugin directory contains `so_name`.
pub fn has_gst_plugin_so_in_dirs(so_name: &str, dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|dir| dir.join(so_name).is_file())
}

/// Evaluates Linux WebView audio safety and native fallback availability using injected probes.
pub fn evaluate_linux_audio_capabilities<E, P>(
    mut has_gst_element: E,
    mut has_command: P,
) -> AudioPlaybackCapabilities
where
    E: FnMut(&str) -> bool,
    P: FnMut(&str) -> bool,
{
    let mut missing = Vec::new();
    for (element, _) in REQUIRED_GSTREAMER_ELEMENTS {
        if !has_gst_element(element) {
            missing.push((*element).to_string());
        }
    }
    let native_player = select_native_player("wav", &mut has_command)
        .or_else(|| select_native_player("mp3", &mut has_command))
        .map(str::to_string);

    AudioPlaybackCapabilities {
        webview_audio_supported: missing.is_empty(),
        native_playback_available: native_player.is_some(),
        native_player,
        missing_gstreamer_elements: missing,
    }
}

fn command_exists_in_path(cmd: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(cmd);
        let Ok(meta) = std::fs::metadata(&candidate) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 == 0 {
                continue;
            }
        }
        return true;
    }
    false
}

#[cfg(target_os = "linux")]
fn gst_element_available_on_host(element: &str, so_name: &str) -> bool {
    let mut cmd = std::process::Command::new("gst-inspect-1.0");
    process::scrub_appimage_env_std(&mut cmd);
    cmd.args(["--exists", element])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    match cmd.status() {
        Ok(status) => status.success(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let dirs = collect_gst_plugin_dirs(
                |k| std::env::var(k).ok(),
                dirs::home_dir().as_deref(),
            );
            has_gst_plugin_so_in_dirs(so_name, &dirs)
        }
        Err(_) => false,
    }
}

/// Probes the current platform's WebView `<audio>` safety and native fallback availability.
pub fn detect_audio_playback_capabilities() -> AudioPlaybackCapabilities {
    #[cfg(target_os = "linux")]
    {
        evaluate_linux_audio_capabilities(
            |element| {
                let so_name = REQUIRED_GSTREAMER_ELEMENTS
                    .iter()
                    .find(|(name, _)| *name == element)
                    .map_or("", |(_, so)| *so);
                gst_element_available_on_host(element, so_name)
            },
            command_exists_in_path,
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        AudioPlaybackCapabilities {
            webview_audio_supported: true,
            native_playback_available: false,
            native_player: None,
            missing_gstreamer_elements: Vec::new(),
        }
    }
}


/// Stops any active native audio playback process cleanly.
pub fn stop_active_playback() {
    let previous = {
        let mut slot = active_playback_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slot.take()
    };
    if let Some(active) = previous {
        let _ = active.stop_tx.send(());
    }
}

fn write_private_temp_audio(bytes: &[u8], ext: &str) -> Result<TempFileGuard, String> {
    let path = std::env::temp_dir().join(format!(
        "colab-dashboard-tts-{}.{ext}",
        uuid::Uuid::new_v4()
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&path)
        .map_err(|e| format!("Failed to create temporary audio file: {e}"))?;
    if let Err(e) = file.write_all(bytes) {
        let _ = std::fs::remove_file(&path);
        return Err(format!("Failed to write temporary audio file: {e}"));
    }
    Ok(TempFileGuard(path))
}

async fn run_native_playback_command(
    mut cmd: tokio::process::Command,
    player_label: &str,
    temp_guard: TempFileGuard,
) -> Result<(), String> {
    stop_active_playback();

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start audio player `{player_label}`: {e}"))?;

    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let playback_id = NEXT_PLAYBACK_ID.fetch_add(1, Ordering::Relaxed);
    {
        let mut slot = active_playback_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = slot.replace(ActivePlayback {
            id: playback_id,
            stop_tx,
        }) {
            let _ = prev.stop_tx.send(());
        }
    }

    let result = tokio::select! {
        status = child.wait() => {
            match status {
                Ok(exit) if exit.success() => Ok(()),
                Ok(exit) => Err(format!("Audio player `{player_label}` exited with {exit}.")),
                Err(e) => Err(format!("Failed while waiting for `{player_label}`: {e}")),
            }
        }
        _ = stop_rx => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            Ok(())
        }
    };

    let mut slot = active_playback_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|cur| cur.id == playback_id) {
        *slot = None;
    }
    drop(slot);
    drop(temp_guard);

    result
}

/// Decodes and plays a synthesized audio clip via a local native system audio player.
///
/// Resolves when playback finishes naturally or is stopped via [`stop_active_playback`].
pub async fn play_audio_clip(audio_b64: String, format: String) -> Result<(), String> {
    let ext = normalize_audio_format(&format)?;
    let bytes = decode_audio_payload(&audio_b64)?;
    let player = select_native_player(ext, command_exists_in_path).ok_or_else(|| {
        format!(
            "No native audio player found for {ext} playback. Install gst-plugins-good for built-in playback, or install pw-play, paplay, ffplay, or mpv."
        )
    })?;
    let temp_guard = write_private_temp_audio(&bytes, ext)?;
    let args = build_native_player_args(player, &temp_guard.0);
    let mut cmd = tokio::process::Command::new(player);
    process::scrub_appimage_env(&mut cmd);
    cmd.args(&args);

    run_native_playback_command(cmd, player, temp_guard).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn missing_autoaudiosink_and_wavparse_disables_webview_audio_and_selects_native_player() {
        // Reproduces the exact Arch/CachyOS crash environment where gst-plugins-good is missing
        // while PipeWire/PulseAudio native players are installed.
        let caps = evaluate_linux_audio_capabilities(
            |_elem| false,
            |cmd| matches!(cmd, "pw-play" | "paplay" | "aplay" | "ffplay" | "mpv"),
        );
        assert!(!caps.webview_audio_supported);
        assert!(caps.native_playback_available);
        assert_eq!(caps.native_player.as_deref(), Some("pw-play"));
        assert_eq!(
            caps.missing_gstreamer_elements,
            vec!["autoaudiosink".to_string(), "wavparse".to_string()]
        );
    }

    #[test]
    fn missing_only_autoaudiosink_disables_webview_audio() {
        let caps = evaluate_linux_audio_capabilities(
            |elem| elem == "wavparse",
            |cmd| cmd == "mpv",
        );
        assert!(!caps.webview_audio_supported);
        assert!(caps.native_playback_available);
        assert_eq!(caps.native_player.as_deref(), Some("mpv"));
        assert_eq!(
            caps.missing_gstreamer_elements,
            vec!["autoaudiosink".to_string()]
        );
    }

    #[test]
    fn present_gstreamer_elements_enable_webview_audio() {
        let caps = evaluate_linux_audio_capabilities(
            |elem| matches!(elem, "autoaudiosink" | "wavparse"),
            |_cmd| false,
        );
        assert!(caps.webview_audio_supported);
        assert!(!caps.native_playback_available);
        assert_eq!(caps.native_player, None);
        assert!(caps.missing_gstreamer_elements.is_empty());
    }

    #[test]
    fn select_native_player_skips_aplay_for_mp3() {
        assert_eq!(
            select_native_player("wav", |cmd| cmd == "aplay"),
            Some("aplay")
        );
        assert_eq!(select_native_player("mp3", |cmd| cmd == "aplay"), None);
        assert_eq!(
            select_native_player("mp3", |cmd| matches!(cmd, "aplay" | "ffplay" | "pw-play")),
            Some("ffplay")
        );
    }

    #[test]
    fn build_native_player_args_formats_each_player_cleanly() {
        let path = Path::new("/tmp/clip.wav");
        assert_eq!(
            build_native_player_args("pw-play", path),
            vec![OsString::from("/tmp/clip.wav")]
        );
        assert_eq!(
            build_native_player_args("aplay", path),
            vec![OsString::from("-q"), OsString::from("/tmp/clip.wav")]
        );
        assert_eq!(
            build_native_player_args("ffplay", path),
            vec![
                OsString::from("-nodisp"),
                OsString::from("-autoexit"),
                OsString::from("-loglevel"),
                OsString::from("error"),
                OsString::from("/tmp/clip.wav"),
            ]
        );
        assert_eq!(
            build_native_player_args("mpv", path),
            vec![
                OsString::from("--no-video"),
                OsString::from("--really-quiet"),
                OsString::from("/tmp/clip.wav"),
            ]
        );
    }

    #[test]
    fn normalize_audio_format_accepts_wav_and_mp3_only() {
        assert_eq!(normalize_audio_format("wav").unwrap(), "wav");
        assert_eq!(normalize_audio_format(" MP3 ").unwrap(), "mp3");
        assert!(normalize_audio_format("ogg").is_err());
        assert!(normalize_audio_format("../wav").is_err());
        assert!(normalize_audio_format("").is_err());
    }

    #[test]
    fn decode_audio_payload_validates_base64_empty_and_size_limit() {
        let encoded = base64::engine::general_purpose::STANDARD.encode(b"RIFFtest");
        assert_eq!(decode_audio_payload(&encoded).unwrap(), b"RIFFtest");
        assert!(decode_audio_payload("   ").is_err());
        assert!(decode_audio_payload("not-valid-base64!!!").is_err());
    }

    #[test]
    fn gst_plugin_dir_fallback_detects_libgstautodetect_and_libgstwavparse() {
        let tmp = std::env::temp_dir().join(format!("cd-gst-dir-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let mut env_map = HashMap::new();
        env_map.insert(
            "GST_PLUGIN_PATH_1_0".to_string(),
            tmp.to_string_lossy().into_owned(),
        );
        let dirs = collect_gst_plugin_dirs(|k| env_map.get(k).cloned(), None);
        assert_eq!(dirs.first(), Some(&tmp));

        // System plugin directories follow the configured directory. The host may
        // already have gst-plugins-good installed, so test absence only in our fixture.
        let fixture = std::slice::from_ref(&tmp);
        for &(_, filename) in REQUIRED_GSTREAMER_ELEMENTS {
            assert!(!has_gst_plugin_so_in_dirs(filename, fixture));
            std::fs::write(tmp.join(filename), b"stub").unwrap();
            assert!(has_gst_plugin_so_in_dirs(filename, fixture));
            assert!(has_gst_plugin_so_in_dirs(filename, &dirs));
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn play_audio_clip_lifecycle_plays_and_cancels_cleanly_and_cleans_temp_file() {
        // 1. Successful completion removes the temp file.
        let guard_ok = write_private_temp_audio(b"RIFF", "wav").unwrap();
        let path_ok = guard_ok.0.clone();
        assert!(path_ok.is_file());
        let cmd_ok = tokio::process::Command::new("true");
        run_native_playback_command(cmd_ok, "true", guard_ok)
            .await
            .unwrap();
        assert!(!path_ok.exists(), "temp audio file should be deleted after playback");

        // 2. Stopping an active playback terminates the child cleanly and deletes the temp file.
        let guard_cancel = write_private_temp_audio(b"RIFF", "wav").unwrap();
        let path_cancel = guard_cancel.0.clone();
        let mut cmd_sleep = tokio::process::Command::new("sleep");
        cmd_sleep.arg("30");

        let handle = tokio::spawn(async move {
            run_native_playback_command(cmd_sleep, "sleep", guard_cancel).await
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while active_playback_slot().lock().unwrap().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for playback registration"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        stop_active_playback();

        let outcome = tokio::time::timeout(std::time::Duration::from_secs(3), handle)
            .await
            .expect("cancelled playback should terminate promptly")
            .unwrap();
        assert!(outcome.is_ok(), "cancelled playback should resolve Ok(()), got {outcome:?}");
        assert!(
            !path_cancel.exists(),
            "temp audio file should be deleted after stop_active_playback"
        );
    }
}
