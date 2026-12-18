# Architecture

Colab Dashboard is a single-instance Tauri v2 desktop application with a Rust backend (`src-tauri/src/`) and a React + TypeScript frontend (`ui/src/`).

## Settings

[SettingsPage](../ui/src/components/SettingsPage.tsx) coordinates the settings tabs and the embedded Model access wizard. Navigation stays in React. [Configuration and Drive actions](../ui/src/app/useConfigActions.ts) use the existing Tauri commands for persistence and live connection changes. See [Settings state](STATES.md) for the draft lifecycle and [components](COMPONENTS.md) for panel ownership.

## Drive access

[Provisioning](../src-tauri/src/colab/provisioning.rs) passes the target runtime and interactive or unattended start mode to [Drive orchestration](../src-tauri/src/colab/drive.rs). The backend serializes mount attempts and verifies the runtime before requesting authorization. For interactive CLI prompts it can poll Colab’s credentials propagation endpoint in dry-run mode for the active account and session. Detection and manual confirmation resume the same CLI process. Google controls consent.

Desktop Drive access is independent of VM provisioning and the cache toggle. The Rust modules in `src-tauri/src/colab/` divide the work as follows.

- `drive_oauth.rs` handles browser consent with PKCE and a loopback callback, caches access tokens by account and refreshes them locally. [Desktop credentials](backend-config.md#google-drive-access) stay on the host.
- `drive_api.rs` calls Google Drive API v3 for model browsing, model inspection, cache metadata and trash operations. It requests quota and folder resolution concurrently and batches sibling folders into paginated metadata queries.
- `drive_inventory.rs` compares Drive metadata with manifests from [worker cache staging](../colab-workers/cache_staging.py). React supplies a repository slug and snapshot scope for [cache removal](API_CONTRACT.md#drive-cache-inventory-and-removal). The backend resolves the target under the saved cache folder, rechecks the inventory and uses Drive file IDs to trash eligible items. Model registrations stay unchanged.

## Service Startup & Preflight Boundary

Every service start path — Dashboard (`start_service`, `start_service_with_options`, `start_service_on_machine`), HTTP gateway auto-wake (`gateway.rs`), and MCP (`mcp.rs`) — converges in `colab/provisioning.rs` (`start_service_impl`):

- **`src-tauri/src/colab/hf_preflight.rs`**: Bounded, redirect-free Hugging Face access verification (`GET /api/whoami-v2` + `GET /api/models/{owner}/{name}/auth-check` against canonical `https://huggingface.co` only in production; loopback injection restricted to `#[cfg(test)]`) and remote worker HF error normalization. Runs before any VM allocation, existing-machine adoption, or billing.
- **`src-tauri/src/colab/provisioning.rs`**: Serializes starts per service (`start_locks`), subscribes to cancellation and snapshots the active account before preflight, emits `BootStage::CheckingAccess` while network preflight is pending, and preserves already-running services on preflight failure.
- **`src-tauri/src/colab/tunnel.rs`**: Handles `stop_service` cancellation. When cancelling a service in `BootStage::CheckingAccess`, signals cancellation and awaits `start_locks` without invoking `colab stop` so preexisting unrelated VMs are untouched.
- **`src-tauri/src/errors.rs` & `ui/src/i18n/errorMessages.ts`**: Shared append-only `ErrorCode` classification boundary (see [API Contract](API_CONTRACT.md)) that separates Hugging Face errors from Google Colab `AUTH_REQUIRED` and maps them to concise, localized, actionable UI feedback in `ServiceCard` and `WakeStatusCard`.
- **`src-tauri/src/commands.rs`**: Configuration persistence (`update_config` / `save_config`) clears stale recoverable service errors when the user switches models or saves a new `hf_token`, while preserving running-VM stop warnings.

### SSH tunnel session checks

The Colab CLI can create a billable CPU-only VM when SSH targets an unknown session. [`spawn_tunnel`](../src-tauri/src/colab/tunnel.rs) uses one account snapshot for the local session store, live session lookup and SSH proxy command. With an active account, it first requires a readable, valid `sessions.json` entry for the target. A successful live lookup must also include the session. If the lookup fails, the dashboard proceeds with a warning only when it can recheck the active account's local entry. Without an explicit account store, the live lookup must succeed.

## MCP stdio bridge

[`mcp.rs`](../src-tauri/src/mcp.rs) queues up to 32 input lines and forwards up to 16 HTTP requests concurrently. A shared writer serializes complete response lines so a long generation can run alongside other calls. See [MCP transport](API_CONTRACT.md#mcp-transport) for client behavior.

## Linux WebView Audio Guard & Native Playback Fallback

- **`src-tauri/src/audio_playback.rs`**: On Linux, WebKit2GTK aborts `WebKitWebProcess` (`SIGABRT`) when an HTML `<audio>` element initializes without GStreamer `autoaudiosink` (`gst-plugins-good`). The backend probes `autoaudiosink` and `wavparse` via `gst-inspect-1.0` (falling back to GStreamer plugin directory scanning when `gst-inspect-1.0` is absent) and exposes a bounded out-of-process native player fallback (`pw-play`, `paplay`, `ffplay`, `mpv`, `aplay` for WAV; skips `aplay` for MP3) that writes private temporary files (`0600`) and cleans up both child processes and files on stop, completion, or app exit.
- **`ui/src/components/TtsPlayground.tsx`**: Queries `get_audio_playback_capabilities` before rendering synthesized clips. When `webview_audio_supported` is `false` (or the probe fails), `<audio>` is never mounted; clips play through `play_audio_clip` / `stop_audio_clip` when a native player is present and always retain the Download action.

## Custom Models & Safe Loading

The Rust backend embeds [the built-in catalog](../colab-workers/models_catalog.json). Source checkouts can extend it at runtime with an optional [local catalog](../README.md#local-catalog). The local file stays outside Git and compiled assets.

- **Dedicated UI (`ui/src/components/ModelsPage.tsx`)**: Sidebar `Models` view hosts the 4-step TR/EN wizard (Service & Source → Location & Validation → Details → Review), one model list per service, source filters and language-aware speech selection. Settings → Models (`ModelsSection.tsx`) has a shortcut linking directly to the Models page.
- **Validation boundary (`src-tauri/src/colab/model_validation.rs`, `hf_preflight.rs`, `drive_api.rs`)**: Hugging Face inspection permits unrelated helper scripts alongside supported model files. Workers download only allowlisted model data. Required custom code and pickle-only models are unsupported. Drive inspection rejects executable code and unsafe weights in the selected location. Only `transformers_safetensors` (Chat), `diffusers_safetensors` (Image), and `vits_safetensors` / `piper_onnx` (TTS) are accepted; Blender remains restricted to its pinned built-in allowlist.
- **Provisioning & worker enforcement (`provisioning.rs`, `worker.rs`, `colab-workers/`)**: Drive-sourced custom models skip HF preflight, require a verified VM Google Drive mount (even when `use_drive_cache` is off), and pass `MODEL_SOURCE`, `MODEL_DRIVE_PATH`, `MODEL_FORMAT`, and `MODEL_IS_CUSTOM=1` to the worker. `cache_staging.py` and all three inference workers (`qwen_vl_server.py`, `flux_server.py`, `tts_turkish_server.py`) enforce `trust_remote_code=False`, `use_safetensors=True`, `auto_map` / `custom_pipeline` rejection, and `local_files_only=True` for Drive paths without deleting user Drive files on load errors.

## Machines & account-scoped cache

- **`src-tauri/src/colab/cli.rs`**: `list_sessions_for_state` stays active-account scoped for services, tunnels, machine requests and the watchdog. `list_sessions_by_account` runs `colab sessions` with each configured account's own `ColabAccountContext` (bounded concurrency 4, deterministic ordering, per-account results; legacy single-account mode yields one `account_id: null` result). Callers capture the account before async CLI calls so a mid-flight account switch cannot misattribute sessions.
- **`src-tauri/src/machines.rs`**: `MachinesCache` stores a filtered flat list plus per-`(account_id, machine id)` first-seen and load maps and per-account listing errors. `ingest_sessions_for_account` replaces only that account's slice (keeping previous machines on transient errors); `ingest_listings` batches page refreshes and emits one combined `machines-updated` list. `snapshot` prunes accounts no longer configured and exposes active `account_id`, active `usage` and `accounts` metadata. `machine_request::on_sessions_listed` receives only the active account's machines.
- **`src-tauri/src/machines.rs` (probe/stop)**: live load probes group endpoints by account and run the CLI helper with each account's auth (`run_helper_with_auth`); stopping is restricted to the active account in both UI and backend. `tray.rs` filters the cached list to the active account.
- **`ui/src/components/MachinesPage.tsx`**: filters the combined machine list by account (default All accounts), displays per-account counts and read-only markers for non-active accounts, and refreshes the snapshot and account-scoped credit history immediately when `activeAccountId` changes. Dashboard `useMachinesList` and `TrayDetailView` filter to the active account.
