# Backend configuration, environment overrides, and version coexistence

All overrides are optional and have safe defaults. Invalid values never abort startup;
each one is reported once at startup as a `config.env_invalid: ...`
warning in the log (see `src-tauri/src/env_check.rs`). Secrets are never echoed.

## Environment variables

| Variable | Default | Purpose |
|---|---|---|
| `COLAB_WATCHDOG_TICK_SECS` | `15` | Watchdog tick (positive integer seconds). |
| `COLAB_USAGE_POLL_INTERVAL_SECS` | `60` | Idle CU usage poll interval. |
| `COLAB_UPSTREAM_TIMEOUT_SECS` | `300` | Read timeout for proxied worker requests. |
| `COLAB_SSH_LAUNCH_TIMEOUT_SECS` | `120` | Remote worker launch timeout. |
| `OAUTH_CALLBACK_TIMEOUT_SECS` | built-in | Wait for the browser OAuth redirect. |
| `COLAB_API_BASE_URL` | Colab API | Override Colab API base (http/https URL). Test doubles only. |
| `OAUTH_AUTH_URL`, `OAUTH_TOKEN_URL`, `OAUTH_USERINFO_URL` | Google endpoints | OAuth endpoint overrides (http/https). |
| `COLAB_OAUTH_CLIENT_ID` / `COLAB_OAUTH_CLIENT_SECRET` | none | Own OAuth client; set both. |
| `COLAB_OAUTH_CLIENT_CONFIG` | none | Path to an OAuth client JSON file. |
| `COLAB_CLI_TOKEN_PATH` | CLI default | Path of the colab CLI token file to import. |
| `COLAB_DASHBOARD_UPDATE_REPO` | project repo | `owner/repo` the updater reads releases from. |
| `COLAB_DASHBOARD_UPDATE_API_BASE` | GitHub API | Updater API base. Security: the updater downloads and installs binaries from this source, so never point it at an untrusted host. |
| `COLAB_DISABLE_NOTIFICATIONS` | off | `1/true/yes/on` disables OS notifications (case-insensitive). |
| `COLAB_DASHBOARD_LOG_FORMAT` | `compact` | `json` for structured logs. |
| `RUST_LOG` | `colab_dashboard_lib=info` | Standard tracing filter; an unparsable value is reported and the default used. |

## Error codes

Tauri commands reject with `{"code": "<SCREAMING_SNAKE_CASE>", "message": "<English text>"}`
(`src-tauri/src/errors.rs`). The `message` is the same text the command returned before codes
existed. The UI (`ui/src/api/backendError.ts`, `BackendError`) maps `code` to a TR/EN message
and shows the sanitized `message` for `UNKNOWN` or unrecognised codes.

* Codes are append-only: never rename a wire value, only add new ones. A Rust test checks that
  the UI's code list (`BACKEND_ERROR_CODES`) matches the backend enum, so add new codes to both.
* Codes are attached only at the Tauri boundary by `ErrorCode::classify`, which matches the message
  constants defined in `errors.rs`; internal helpers still return `Result<_, String>`. MCP tool
  results, the OpenAI/Anthropic gateway, logs and service status text keep their existing
  wording. Reword a message only together with its test.
* Families: VM stop (`VM_STOP_FAILED`, `KILL_ALL_PARTIAL`, `STOP_FAILED`, `ALREADY_STOPPED`),
  updater (`UPDATE_*`), auth/OAuth (`AUTH_REQUIRED`, `OAUTH_*`), Hugging Face model access
  (`HF_*`; see [API Contract](API_CONTRACT.md#hugging-face-error-codes-errorcode)), ports (`PORT_RANGE`, `PORT_IN_USE`, `BIND_FAILED`), service state
  (`SERVICE_SLEEPING`, `SERVICES_ACTIVE`), worker/network (`WORKER_ERROR`, `STREAM_ERROR`,
  `CONNECTION_REFUSED`, `TIMEOUT`), accounts (`ACCOUNT_NOT_FOUND`).
  The full list is in `ErrorCode`.

## Updater verification (releases, checksums, signing)

The in-app updater (`src-tauri/src/updater.rs`) downloads an installer from GitHub Releases and
installs it only after verifying a SHA-256 digest.

### Where the expected digest comes from

In order of preference:

1. `<asset>.sha256` release asset in `sha256sum` format: `<hex>  <asset name>`. The name is the name
   GitHub gives the asset, i.e. spaces turned into dots (`Colab Dashboard_x.AppImage` becomes
   `Colab.Dashboard_x.AppImage`). `scripts/release-checksums.sh` (and `scripts/build-windows.ps1`) write it.
2. A `SHA256SUMS` (or `SHA256SUMS.txt`) asset with one such line per installer.
3. The `digest` GitHub computes for every release asset (fallback for unsigned builds only).

If a checksum file and GitHub's digest are both present they must agree. If none is available the
update is refused (fail closed) and the UI shows the error; download the installer manually from
the Releases page.

### Signatures

`<checksum file>.sig` (for example `<asset>.sha256.sig`) is a raw 64-byte Ed25519 signature over
the checksum file. It is checked only when the app was built with `COLAB_DASHBOARD_UPDATE_PUBKEY`
(base64 of the raw 32-byte public key). Such a build requires a signed checksum file for every
update and does not accept the GitHub digest fallback.

Owner key steps:

1. `scripts/release-checksums.sh --keygen update-signing.pem` creates the private key and prints the
   public key. Keep the PEM secret (store it as the `COLAB_DASHBOARD_UPDATE_SIGNING_KEY` repository
   secret). `--pubkey update-signing.pem` prints the public key again.
2. Set the printed public key as the `COLAB_DASHBOARD_UPDATE_PUBKEY` repository variable. The release
   workflow passes it to the build; for local builds export it before `cargo build`.
3. The release workflow writes the secret to a file, runs `scripts/release-checksums.sh` with
   `COLAB_DASHBOARD_UPDATE_SIGNING_KEY` set, uploads the `.sha256` and `.sha256.sig` files, and only then
   publishes the draft release (`/releases/latest` ignores drafts, so clients never see an unsigned window).

Without signing, checksums protect against corrupted or truncated downloads (integrity) but not
against someone who can replace both the installer and its checksum on the release (authenticity).
Only signature verification with a key the attacker does not hold provides authenticity.

### Host allowlist and API base

Every request and every redirect hop must be HTTPS to `github.com`, `api.github.com` or
`*.githubusercontent.com`. `COLAB_DASHBOARD_UPDATE_API_BASE` additionally allows its own origin
(scheme, host and port); plain HTTP is accepted only for loopback hosts (test doubles). Anything else is
refused with "Refusing to download update from untrusted location".

## config.json (`<config dir>/colab-dashboard/config.json`)

Every key is optional (`#[serde(default)]`); a missing key takes its default.

### Rolling back / running an older build against a newer config

* Keys the running build does not know are preserved on save (`unknown_fields`), so
  rollback followed by roll-forward does not lose the newer version's settings.
* Values the running build cannot parse (for example a GPU type added later) no longer make the
  whole file unreadable. Parsable keys, services and custom models are kept, the rest reset to
  defaults, a verbatim copy is saved as `config.json.unreadable.<ms>` and a
  `config.salvaged_unreadable_values` warning is logged. Restore that copy when moving forward again.
* A file that is not a JSON object at all is renamed to `config.json.corrupt.<ms>` as before.

### Writes: `save_config` and `update_config`

Writes to `config.json` are serialized, so concurrent commands cannot lose each other's updates.
`save_config` replaces the whole config with the caller's copy (kept for compatibility).
`update_config` takes a JSON patch of top-level fields and applies it to the latest config:
`services` are merged per service and per field, `null` clears an optional field, unknown fields
are rejected. The Settings page saves only the fields the user changed through `update_config`,
so a stale UI copy cannot overwrite custom models added meanwhile by the MCP add-model tool or
tour progress. Non-positive CU limits are normalized to "unlimited" on load.

### CU usage window

The daily CU spend window belongs to a calendar day in the machine's **local** time zone and resets
at local midnight (it used to use the UTC date). Snapshots persisted with a UTC date are migrated on
load by deriving the day from `last_updated_at`, and CU burned on earlier days is not booked as
today's spend after a restart.

### Feature flags

Rollout flags are plain booleans in `config.json` (`auto_wake`, `fast_gpu_fallback`, `mcp_enabled`,
`mcp_require_approval`, `use_drive_cache`, `auto_check_updates`). A new flag must default to the
safe/old behaviour via `#[serde(default = ...)]`, so an old config enables nothing unexpectedly and
turning the flag off in `config.json` is the rollback.

### Google Drive access

**Desktop.** Under **Settings → Model access → Google Drive**, choose **Connect Google Drive**
and select the active Colab account in the browser. Upgrading from the previous connection
requires fresh consent. The app uses the Google Drive API v3 directly to browse My Drive, inspect
models and manage cached weights. No running VM or separate Drive utility is required.
The requested scope is `https://www.googleapis.com/auth/drive`. This grants read and write
access across Drive, including files that Colab created. The dashboard saves credentials in
`accounts/<account-id>/drive_oauth.json` under its configuration folder and never sends
them to the runtime. **Disconnect desktop Drive** removes the local login. Both connection
controls remain available with model caching disabled.

If the browser closes before consent, cancel the pending sign-in and reconnect.
If Google reports a different account, retry with the active Colab account.
For OAuth client or API access errors, check the [desktop client settings](#desktop-drive-oauth-client).
Enabling the cache alone does not authorize the desktop or mount Drive on a VM.

Save `drive_cache_path` before inspecting it. Choose a dedicated subfolder under
`/content/drive/MyDrive/`. Open **Drive Cache** in the sidebar to review
[model status and files](API_CONTRACT.md#drive-cache-inventory-and-removal).
Stop active services and refresh before moving a verified repository to Drive trash.
Trashed files can still count toward the Drive quota.

**Runtime.** Manual, API, MCP and automatic recovery starts can reuse a verified Drive mount.
A new runtime may need fresh Google approval even with a saved desktop login.
For a manual start that needs a mount, the dashboard runs `colab drivemount`.
If Google asks for access, approve in the browser within five minutes. The dashboard
resumes automatically when Colab confirms approval for the same account and runtime
through a read-only check. If the check is unavailable or repeatedly fails, choose
**Confirm Drive Authorized** after granting access. Both paths verify the mount.
Cancelling startup or reaching the timeout stops the checks.

Unattended starts never wait for a browser prompt. If no mount is available, a Hugging
Face model can start without the optional cache. A model stored on Drive requires a
verified mount even when caching is disabled. See also [Blender's mount policy](blender.md#google-drive).

### Desktop Drive OAuth client

The app defaults to the OAuth client resolved for Colab. Drive requires its own browser
consent. If that client cannot access the Drive API, or you want to use your own project,
enable the Google Drive API in [Google Cloud Console](https://console.cloud.google.com/)
and create a **Desktop app** OAuth client. Configure the consent screen for the accounts
that will use it. Enter the client ID and secret under **Advanced OAuth settings** in
the Google Drive step, save the settings and reconnect.

The optional config fields are `drive_client_id` and `drive_client_secret`. Clear both
to return to the default client. Treat `config.json` and the per-account authorization
file as private. When the saved authorization belongs to a different OAuth client,
`drive_client_reauth_needed` signals that the user should reconnect.

## Two versions at once

The desktop app is single-instance per user: the Unix socket name is derived from the config dir
only (not the version). Starting a new build while an old one runs just focuses the old window and
exits, so after an update the old process must be quit first.
Both versions share config, data, and the API/MCP ports; run them side by side only with separate
`XDG_CONFIG_HOME`/`XDG_RUNTIME_DIR` and different `api_port`/`mcp_port`.

## Worker dependencies

Colab worker VMs install their Python packages from `colab-workers/requirements/*.txt`
(`qwen_vl`, `flux`, `tts_base`, `tts_xtts`, `tts_chatterbox`, `tts_f5`, `tts_piper`), embedded in the
binary at build time (`pip_packages_for_service` in `src-tauri/src/colab/worker.rs`). Rules, also stated
at the top of each file:

* `==` pins for packages Colab does not preinstall.
* Ranges for packages Colab does preinstall, so pip keeps the VM's copy when it satisfies the range.
* `torch`, `torchvision` and `torchaudio` are never listed; Colab's CUDA builds must stay.

Known gap: the pins were validated with `pip install --dry-run` only, not on a real Colab VM.

## Child processes

SSH tunnels and CLI helpers are spawned in their own process group. On Linux each child also gets
`PR_SET_PDEATHSIG(SIGTERM)`, so a tunnel does not outlive the app when it dies without running its
cleanup (display connection lost, crash, SIGKILL, OOM kill).

## Alert thresholds and job log folders

`config.json` accepts four optional keys; missing or unusable values are normalized back to the defaults:

| Key | Default | Notes |
| --- | --- | --- |
| `idle_alert_minutes` | `30` | `0` falls back to 30 |
| `stall_alert_minutes` | `15` | `0` falls back to 15 |
| `runway_alert_hours` | `12` | non-finite/≤0 falls back to 12, capped at 8760 |
| `job_log_dirs` | `["~/colab-runs"]` | trimmed, deduplicated; an empty list falls back to the default |

## Secrets storage and per-service API keys (CDX-3)

`api_key`, `hf_token`, `drive_client_secret` and per-service keys are never written to `config.json`.

- **Backend**: the OS keychain via `keyring` (macOS Keychain, Windows Credential Manager, Linux Secret Service). If the keychain cannot be reached, the app falls back to a private atomic `secrets.json` (0600, in the app config directory next to `config.json`). Set `COLAB_DASHBOARD_SECRETS_BACKEND=file` to force the file fallback (unit tests always use it), or `keyring` to require the keychain.
- **Migration**: on startup, legacy plaintext `api_key` / `hf_token` / `drive_client_secret` in `config.json` are copied into the store and removed from the file. Loading hydrates them back into memory; a field explicitly written as `null`/empty in `config.json` is treated as cleared and is not restored from the store.
- **Per-service keys**: stored under `svc_key:<service>` for `qwen_vl`, `flux`, `tts_tr`; `config.service_api_keys.enabled` (default `true`) toggles whether they are accepted by the router. Blender keeps its own `blender_api_key` file and gateway auth.
- **Metadata**: `secrets_meta.json` stores only creation and last-used timestamps, never key values. Status IPC exposes masked prefix/suffix and a SHA-256 fingerprint only; rotation returns the new key once.
- **Not moved**: `accounts/`, `sessions.json`, `drive_oauth.json` and `blender_api_key` stay file-based because `google-colab-cli` and the Blender worker read them directly.

## External endpoints (CDX-5)

`config.json` accepts an `external_endpoints` array (missing → `[]`):

```json
{"external_endpoints": [{
  "id": "home-vllm",
  "name": "Home vLLM",
  "kind": "openai",
  "base_url": "http://192.168.1.5:8000/v1",
  "model_id": "llama-3",
  "api_key_ref": "external:home-vllm",
  "enabled": true,
  "health_check_path": null
}]}
```

- `kind` is `openai` or `comfyui` (default `openai`). `model_id` is required for openai endpoints added through the UI/IPC.
- `base_url` must be an `http://` or `https://` URL with a host; trailing slashes are stripped. An optional `/v1` suffix is kept; chat proxying appends `/chat/completions` when present, otherwise `/v1/chat/completions`.
- `api_key_ref` points into the secrets store (default `external:<id>`); the key value itself is never in `config.json`. Clearing the key removes the secret and the reference.
- `health_check_path` may be a relative path (leading `/` added) resolved against the endpoint's base origin without `/v1`, or an absolute http(s) URL. Without it, openai checks `<base>/models` and comfyui checks `<base>/system_stats`.
- `normalize()` drops entries with invalid URLs or duplicate ids; the upsert command rejects them with `EXTERNAL_ENDPOINT_INVALID` instead of silently dropping.

## File center targets (CDX-2)

`config.json` accepts `file_targets` (all keys optional; invalid values normalize back to defaults):

| Key | Default | Notes |
| --- | --- | --- |
| `inputs` | `workspace/inputs` | safe relative directory under the worker root |
| `models` | `workspace/models` | safe relative directory under the worker root |
| `outputs` | `outputs` | `outputs` root or a relative directory under it |
| `drive_folder` | empty | Drive folder path for "save to Drive"; empty = My Drive root, created if missing |

Targets are worker-relative: `workspace/...` and `outputs/...` select the worker's root, anything else is resolved under `workspace`. The desktop never sends absolute VM paths; the worker validates all paths again and keeps writes inside its roots. The remote worker workspace root is `/content/workspace` (override with `BLENDER_CONTENT_ROOT` when needed); Blender keeps its existing `blender_workspace` layout and `/v1/blender/files` routes.

## Video worker (CDX-8)

`config.json` accepts an optional `video_worker_url` (trimmed, trailing slash removed, must be an `http://` or `https://` URL; invalid or empty values normalize to `null`). When set, `/openai/v1/videos` submits jobs to that worker; when absent the API answers `503 video_worker_not_configured`. The URL is typically a loopback port forwarded to a VM running `colab-workers/video_server.py`; see `docs/video.md`.

## Connector backend (CDX-4)

`config.json` accepts:

| Key | Default | Notes |
| --- | --- | --- |
| `backend` | `cli` | `cli` uses `google-colab-cli`; `connector` uses the notebook connector |
| `connector_runtime_url` | none | Connector runtime base URL (http/https, trailing slash removed) |
| `connector_notebook_url` | none | Notebook URL kept separate from the runtime URL |
| `connector_client_id` | none | Expected Google ID token `aud` |
| `connector_account_sub` | none | Expected Google ID token `sub` |
| `connector_jwks_url` | Google certs URL | Optional JWKS override for ID token verification |

The Google ID token itself is never stored in `config.json`; it lives in the secrets store under `connector_id_token` (`set_connector_id_token`, empty token clears it). Invalid URLs normalize to `null`; missing runtime URL/client id/sub/token or a failed token verification fails closed with an explicit error before contacting the connector. In the notebook, `CONNECTOR_CLIENT_ID` optionally enables in-Colab token verification, and `CONNECTOR_WORKER_DIR` enables real worker subprocess launches for `/services/start`.
