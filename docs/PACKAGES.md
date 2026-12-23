# Packages and Runtime Dependencies

Tracks third-party packages added for TTS workers and optional Linux runtime dependencies.

## TTS Worker Packages (Python / Colab VM)

Installed alongside `colab-workers/requirements/tts_base.txt` by `src-tauri/src/colab/worker.rs` (`pip_packages_for_service`):

| Package | Version | Source | Purpose |
| --- | --- | --- | --- |
| `kokoro` | `==0.9.4` | `colab-workers/requirements/tts_kokoro.txt` | Kokoro TTS engine (brings `misaki[en]` and `espeakng-loader`) |
| `qwen-tts` | `==0.1.1` | `colab-workers/requirements/tts_qwen3.txt` | Qwen3-TTS synthesis engine |

## Optional Linux Launcher Splash Dependencies (`run.sh`)

Used when a graphical session is active and splash is enabled (gracefully degrades to no splash):

- **Splash backends (auto-detected in order):** `python3` with PyGObject (`gi` / GTK 3.0), `zenity`, or `kdialog` paired with `qdbus6`/`qdbus`.
- **X11 window-readiness probes (optional):** `xdotool`, `wmctrl`, or `xprop` (Wayland falls back to single-instance socket + `WebKitWebProcess` detection).
- **Desktop notifications (optional):** `notify-send` for non-terminal rebuild/error alerts.

## Optional Linux Audio Playback Dependencies (`src-tauri/src/audio_playback.rs`)

Prevents WebKit2GTK `<audio>` aborts on Linux when GStreamer plugins are absent:

- **In-WebView `<audio>`:** GStreamer `gst-plugins-good` providing `autoaudiosink` (`libgstautodetect.so`) and `wavparse` (`libgstwavparse.so`), probed via `gst-inspect-1.0` (falls back to plugin directory `.so` scan).
- **Native out-of-process fallback players:** `pw-play`, `paplay`, `ffplay`, `mpv`, `aplay` (WAV order); `ffplay`, `mpv`, `pw-play`, `paplay` (MP3 order).

## Backend crates added by the monitoring features

| Crate | Used by | Purpose |
| --- | --- | --- |
| `regex` | `src-tauri/src/jobs.rs` | Job log parsing (tqdm/step progress, metric key-values, error/fatal detection) |

| `keyring` (v3, platform features) | `src-tauri/src/secrets.rs` | OS keychain storage for the app's own secrets (macOS Keychain, Windows Credential Manager, Linux Secret Service). When the keychain is unavailable the store falls back to a private 0600 `secrets.json` next to `config.json`. |

## Video worker dependencies (CDX-8)

`colab-workers/video_server.py` needs only FastAPI/uvicorn for the stub/test mode (`COLAB_VIDEO_TEST_MODE=1`). Real generation uses the VM's `diffusers`, `torch` and model weights selected via `model` / `COLAB_VIDEO_MODEL` (no new desktop package or pinned requirement file yet; the real GPU path is unverified, see `docs/video.md`).

## Portable Windows packaging tools (CDX-7)

- **`packaging/webview2-runtime.json`**: pinned Microsoft Edge WebView2 Fixed Version Runtime (x64 CAB, version, URL, size, SHA-256). The download is verified before use; bump all fields together.
- **Windows built-ins only**: `csc.exe` (.NET Framework 4) compiles `packaging/windows/PortableLauncher.cs`; `expand.exe` extracts the CAB at first launch; `Get-FileHash`/`System.Security.Cryptography.SHA256` verify payloads. No 7-Zip, WiX or admin rights required. The build script still calls `cargo build --release --features custom-protocol` so the embedded UI is always used.

## Connector dependencies (CDX-4)

No new desktop crate was added: ID token verification uses `ring` (already present for the updater), plus `base64`, `sha2`, `serde_json` and `reqwest`. The Colab connector agent uses FastAPI/uvicorn (already used by the other workers) and optionally `google-auth` for in-Colab ID token verification; the deterministic notebook generator is pure Rust.
