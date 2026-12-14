# Architecture

Colab Dashboard is a single-instance Tauri v2 desktop application with a Rust backend (`src-tauri/src/`) and a React + TypeScript frontend (`ui/src/`).

## Settings

[SettingsPage](../ui/src/components/SettingsPage.tsx) coordinates the settings tabs and the embedded Model access wizard. Navigation stays in React. [Configuration and Drive actions](../ui/src/app/useConfigActions.ts) use the existing Tauri commands for persistence and live connection changes. See [Settings state](STATES.md) for the draft lifecycle and [components](COMPONENTS.md) for panel ownership.

## Service Startup & Preflight Boundary

Every service start path — Dashboard (`start_service`, `start_service_with_options`, `start_service_on_machine`), HTTP gateway auto-wake (`gateway.rs`), and MCP (`mcp.rs`) — converges in `colab/provisioning.rs` (`start_service_impl`):

- **`src-tauri/src/colab/hf_preflight.rs`**: Bounded, redirect-free Hugging Face access verification (`GET /api/whoami-v2` + `GET /api/models/{owner}/{name}/auth-check` against canonical `https://huggingface.co` only in production; loopback injection restricted to `#[cfg(test)]`) and remote worker HF error normalization. Runs before any VM allocation, existing-machine adoption, or billing.
- **`src-tauri/src/colab/provisioning.rs`**: Serializes starts per service (`start_locks`), subscribes to cancellation and snapshots the active account before preflight, emits `BootStage::CheckingAccess` while network preflight is pending, and preserves already-running services on preflight failure.
- **`src-tauri/src/colab/tunnel.rs`**: Handles `stop_service` cancellation. When cancelling a service in `BootStage::CheckingAccess`, signals cancellation and awaits `start_locks` without invoking `colab stop` so preexisting unrelated VMs are untouched.
- **`src-tauri/src/errors.rs` & `ui/src/i18n/errorMessages.ts`**: Shared append-only `ErrorCode` classification boundary (see [API Contract](API_CONTRACT.md)) that separates Hugging Face errors from Google Colab `AUTH_REQUIRED` and maps them to concise, localized, actionable UI feedback in `ServiceCard` and `WakeStatusCard`.
- **`src-tauri/src/commands.rs`**: Configuration persistence (`update_config` / `save_config`) clears stale recoverable service errors when the user switches models or saves a new `hf_token`, while preserving running-VM stop warnings.
