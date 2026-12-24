# API and IPC Contract

Shared wire contracts between the Rust Tauri backend (`src-tauri/src/`) and desktop UI (`ui/src/`).

## Service Boot Progress (`ServiceBootProgress` / `BootStage`)

Emitted on `service-state-changed` and returned in `DashboardState.services.<id>.progress`:

| `stage` wire value | `stage_index` | `stage_total` | Meaning |
| --- | --- | --- | --- |
| `idle` | `0` | `8` | Service is sleeping or reset. |
| `checking_access` | `0` | `0` | Pre-VM Hugging Face token and repository access verification for a gated model. `detail` carries only the canonical `owner/repo` identifier. No Colab VM is allocated or adopted yet; progress is indeterminate. |
| `provisioning_vm` | `1` | `8` | Requesting or reusing a Colab GPU runtime. |
| `mounting_drive` | `2` | `8` | Mounting and verifying Google Drive cache. |
| `uploading_worker` | `3` | `8` | Uploading worker script (and Blender worker token). |
| `installing_deps` | `4` | `8` | Installing pinned worker Python dependencies. |
| `downloading_model` | `5` | `8` | Downloading model weights from Hugging Face. |
| `loading_model` | `6` | `8` | Loading model weights onto the GPU. |
| `opening_tunnel` | `7` | `8` | Opening SSH port-forward tunnel (or HTTPS runtime proxy). |
| `health_check` | `8` | `8` | Waiting for worker `/health` readiness. |
| `ready` | `8` | `8` | Service is running and healthy. |
| `error` | previous or `0` | `8` | Startup or runtime failed; `error_message` and UI `error_code` explain why. |

## Hugging Face Error Codes (`ErrorCode`)

Appended to the stable Tauri `CommandError` (`{"code": "<SCREAMING_SNAKE_CASE>", "message": "<English text>"}`) and UI `ServiceRuntimeState.error_code` contract (see `src-tauri/src/errors.rs` and `ui/src/api/backendError.ts`):

| Wire code | Meaning |
| --- | --- |
| `HF_TOKEN_REQUIRED` | Gated model (`requires_hf_token: true`) started without a saved non-blank Hugging Face token, or remote worker hit an unauthenticated gated-repo 401. |
| `HF_TOKEN_INVALID` | Hugging Face `/api/whoami-v2` rejected the configured token (HTTP 401/403), or remote worker reported invalid HF credentials. |
| `HF_TOKEN_SCOPE_INSUFFICIENT` | The fine-grained token lacks read permission for the gated model. Hugging Face can report this during preflight or a worker download. |
| `HF_ACCESS_DENIED` | Hugging Face reports an account or license restriction, or a gated denial with no clear token permission issue. Check the account’s access request and license acceptance on the model page. |
| `HF_REPO_NOT_FOUND` | Repository does not exist or is private without token permission (HTTP 404 or non-gated 401 without a token permission error on `/auth-check` after a valid `whoami-v2`). |
| `HF_PREFLIGHT_FAILED` | Transient network, timeout, rate-limit (HTTP 429), or upstream 5xx failure while verifying Hugging Face access. |

After `/api/whoami-v2` validates the token, `/api/models/{owner}/{name}/auth-check` determines repository access. A successful check overrides any apparent gap in the token’s permissions. On HTTP 401 or 403, an explicit token permission error maps to `HF_TOKEN_SCOPE_INSUFFICIENT`. For an ambiguous 403 or gated 401, preflight also checks whether `whoami-v2` reports `canReadGatedRepos: false` with no matching repository or owner permission. An explicit license or approval requirement takes precedence over that inference.

## Google Drive

`DashboardState` and the `drive-state-changed` event (`DriveConnectionState`) expose `drive_auth_auto_detect` while `drive_status` is `auth_required`. The field is optional and nullable. The value `checking` means the backend is polling for approval. The value `manual_only` means detection is unavailable or stopped after repeated errors. In either mode, open `drive_auth_url` to grant permission in Google. The argument-free Tauri command `confirm_drive_auth` resumes the pending CLI after approval and returns `DriveConnectionState` following verification.

Desktop commands use the Google Drive API v3. Both `setup_persistent_drive()` and `clear_persistent_drive()` return `DriveConnectionState`. Setup opens browser consent for the active account and saves a separate Drive authorization locally. Clear removes the saved authorization. Both commands work independently of the `use_drive_cache` setting. `drive_persistent_configured` reports desktop authorization and `drive_client_reauth_needed` flags a client change. The VM uses its own mount and approval state.

The argument-free Tauri command `cancel_desktop_drive_auth()` returns a boolean indicating whether it cancelled a pending desktop authorization. To disconnect an existing login, use `clear_persistent_drive()`. The runtime approval flow remains independent.

The read-only Tauri command `inspect_drive_cache` takes no arguments. It uses the saved cache path and returns `DriveCacheSummary`.

| Fields | Type and meaning |
| --- | --- |
| `drive_cache_path`, `remote_subpath` | Strings for the saved VM path and its path relative to MyDrive. |
| `desktop_auth_configured`, `exists` | Booleans. Check desktop authorization before interpreting `exists` as folder availability. |
| `total_bytes`, `file_count` | Nonnegative integers for the full cache tree. |
| `drive_used_gb`, `drive_total_gb` | Nullable numbers for Drive usage and quota in GiB, when available. |
| `entries` | Top-level array of `{ name: string, is_dir: boolean, size_bytes: number or null, mod_time: string or null }`. |

### Drive cache inventory and removal

The argument-free Tauri command `drive_cache_inventory()` returns a snapshot of the active account’s saved cache folder.

```ts
type DriveCacheInventory = {
  summary: DriveCacheSummary
  scope: string
  repos: Array<{
    slug: string
    repo_id: string
    bytes: number
    status: "verified" | "partial" | "unverified" | "mismatch"
    files: Array<{ path: string, bytes: number, modified: string | null }>
    removable: boolean
  }>
}
```

The API skips shortcuts and fails on ambiguous duplicate paths or incomplete listings. Only files under `hub/models--*` contribute to repository rows. The full folder totals can include other data. Treat `scope` as opaque and use `removable` to enable the action.

| Status | Meaning |
| --- | --- |
| `verified` | The paths and byte sizes match the manifest exactly. File contents and upstream revisions are unchecked. |
| `partial` | The listing includes unfinished files. |
| `unverified` | No manifest is available. |
| `mismatch` | The manifest is invalid or differs from the listing. |

`trash_drive_cache_repo({ slug: string, scope: string })` returns `void`. Pass the selected slug and scope from the same snapshot. The backend checks the account, saved path and inventory again and requires a verified repository and no active service. Every file and its manifest must be eligible for trash in Drive. It uses Drive file IDs to move the selected cache files to trash, followed by their manifest. Empty directories can remain. Refresh after the operation to see the current contents.

## Audio Playback Capabilities & Native Fallback

Tauri IPC commands guarding Linux WebKit2GTK `<audio>` playback when `gst-plugins-good` is absent (see `src-tauri/src/audio_playback.rs` and `ui/src/api/extras.ts`):

- `get_audio_playback_capabilities()` → `AudioPlaybackCapabilities`:

| Field | Type and meaning |
| --- | --- |
| `webview_audio_supported` | Boolean. `true` on macOS/Windows, and on Linux only when GStreamer `autoaudiosink` and `wavparse` are available. The UI must not mount `<audio>` when `false`. |
| `native_playback_available` | Boolean. `true` when at least one supported local system player (`pw-play`, `paplay`, `ffplay`, `mpv`, `aplay`) is available on `PATH`. |
| `native_player` | Nullable string with the selected system player name. |
| `missing_gstreamer_elements` | Array of missing Linux GStreamer element names (e.g. `["autoaudiosink", "wavparse"]`). |

- `play_audio_clip({ audioB64, format })` → `void`: Validates `format` (`wav` | `mp3`) and base64 payload (up to 50 MiB), stops any prior active playback, writes a private temporary file, plays via the selected native player, and resolves when playback ends or is stopped.
- `stop_audio_clip()` → `void`: Stops any active native playback process and removes its temporary file.

## Image generation

Both `POST /v1/images/generations` and MCP `colab_generate_image` require a string `prompt`. Optional generation settings include `size` (default `1024x1024`), `steps`, `guidance_scale`, `seed`, `lora_repo` and `lora_scale`.

| Optional input | Interface | Behavior |
| --- | --- | --- |
| `negative_prompt` | Both | The pipeline receives the trimmed string when nonblank and supported. |
| `reference_images` | Both | Array of base64 strings or `data:<mime>;base64,...` URIs. The worker rejects references if the pipeline cannot accept images. |
| `reference_image_paths` | MCP | Array of local file paths on the dashboard host. MCP reads and encodes each file and appends it after the inline images. |

Each request can include up to four references in total, each at most 10 MiB decoded. Before waking the VM, MCP checks input types, base64 encoding, file readability, count and byte limits. The worker decodes the images and checks pipeline support.

- **HTTP** accepts `model`, `n` (1–4, default 1) and `response_format` (default `b64_json`). The worker returns `created` and a `data` array of objects containing `b64_json` and `revised_prompt`.
- **MCP** accepts optional `model_id`, `gpu` and `output_path`. It requests one PNG and returns `has_b64`, `saved_path`, `b64_json` and `replay_recipe`. With an output path, MCP writes the PNG locally and returns null for `b64_json`. Otherwise `saved_path` is null. The recipe records `negative_prompt` and `reference_image_count` and omits image bytes and paths.

## MCP transport

The main API and dedicated MCP HTTP routers each set a 64 MiB request body limit. The `colab-dashboard --mcp` stdio bridge forwards newline-delimited JSON-RPC requests concurrently. Match replies by `id` because they may arrive out of order. Closing stdin lets pending replies drain while stdout remains writable.

## Multilingual TTS (`tts_tr`)

Catalog entries (`ModelEntry`), `GET /v1/models`, and `GET /v1/voices` expose per-engine language capabilities:

| Field | Type and meaning |
| --- | --- |
| `default_language` | Nullable string canonical language code (e.g. `"tr"`, `"en"`). Defaults to `"tr"` for legacy Turkish-default models and `"en"` for English-default engines. |
| `supported_languages` | Array of canonical language codes supported by the model/engine (e.g. `["en", "en-gb", "es", "fr", "hi", "it", "pt"]` for `kokoro-82m`). Empty for non-TTS services. |
| `voices_by_language` | Optional map (returned by the worker's `GET /v1/voices`) from language code to verified preset voices for engines whose voices vary by language (`kokoro-82m`, `mms-tts-tur`, `piper-tr-dfki`). |
| `languages` | Map of canonical language code to localized `{ en, tr }` display labels returned by the worker's `GET /v1/voices`. |

`POST /v1/audio/speech` (and MCP `colab_generate_speech`) accepts an optional `language` string alongside `model`, `input`, `voice`, `response_format` (`"wav"` or `"mp3"`), `speed`, `reference_audio_b64`, and `reference_text`:

- Omitting or leaving `language` blank uses the selected model's `default_language`.
- BCP-47 tags and common aliases (e.g. `zh-CN` -> `zh`, `en-GB` -> `en-gb` on Kokoro or `en` on other engines, `pt-BR` -> `pt`) are normalized before engine dispatch.
- Passing an unsupported `language`, an invalid `response_format`, blank `input`, an incompatible speaker/voice (`kokoro-82m`, `qwen3-tts-1.7b`), or omitting `reference_audio_b64` on F5-TTS models (`f5-tts-turkish`, `f5-tts-v1-base`) returns HTTP `400` (`invalid_request_error`).

## Custom Models (Hugging Face & Google Drive)

`ModelEntry` carries optional backward-compatible fields (`#[serde(default)]`):

| Field | Type and meaning |
| --- | --- |
| `source` | `"hugging_face"` (default) or `"google_drive"`. |
| `drive_path` | Nullable VM Drive path (`/content/drive/MyDrive/<rel>`) when `source == "google_drive"`; `hf_repo` is stored normalized as `drive:<rel>`. |
| `model_format` | Nullable validated format identifier: `transformers_safetensors` (`qwen_vl`), `diffusers_safetensors` (`flux`), `vits_safetensors` or `piper_onnx` (`tts_tr`). |

`ModelInspectionResult` reports static metadata and estimated capacity separately.

| Field | Type and meaning |
| --- | --- |
| `architecture` | String or `null`. Hugging Face inspection reads `architectures[0]` or falls back to `model_type`. This declaration alone cannot establish that the worker can run the model. Drive inspection and missing declarations yield `null`. |
| `total_size_bytes` | Number or `null`. Size used for the memory estimate when available. |
| `estimated_vram_gb` | Number. Estimated VRAM requirement, with a service default when size is unknown. |
| `recommended_gpu` | `GpuType` or `null`. A null value means the estimate exceeds every supported single GPU. The wizard blocks Details and Save in that case, even when `valid` is true. |

For example, inspecting 510 GB of weights returns `recommended_gpu: null`. A stored
`ModelEntry` still requires a concrete `recommended_gpu`.

Tauri commands for the dedicated Models page:

- `inspect_hf_model({ service, repo }) -> ModelInspectionResult` checks a canonical `owner/name` via the Hugging Face API. It checks model format, vision support and gated token requirements. Helper scripts such as `encoding/encoding.py` and `inference/run.sh` are excluded from downloads. Models requiring custom code or pickle-only weights are rejected.
- `browse_drive_models({ subpath? }) -> DriveBrowseResult` lists folders and files under My Drive using desktop authorization. The result includes `current_subpath`, `vm_path`, `desktop_auth_configured`, `exists` and `entries`.
- `inspect_drive_model({ service, path }) -> ModelInspectionResult` checks a Drive folder up to three levels deep or a Piper `.onnx` file via the Drive API. A single Piper file requires a sibling `.onnx.json`. Drive still rejects executable code and unsafe pickle weights.
- `add_custom_model({ model }) -> ModelEntry[]` & `remove_custom_model({ modelId }) -> ModelEntry[]`: Validate, normalize, and persist custom models (`upsert` by `id`); removing an active custom model resets the affected service back to its default catalog model.

## System tray confirmation

The [Rust tray handler](../src-tauri/src/tray.rs) sends `tray-confirm-action` to the `main` window. The [client](../ui/src/api/client.ts) reads the `action` field (`"kill_all"` or `"quit"`) to open the corresponding [confirmation prompt](STATES.md#system-tray).

Only explicit confirmation invokes a command. Neither command takes client arguments.

| Action | Command | Result |
| --- | --- | --- |
| `kill_all` | `kill_all_vms` | Updated `DashboardState` or `CommandError` |
| `quit` | `confirm_tray_quit` | Requests app exit with code 0, no response data |

## Machines & multi-account listing

`list_machines({ refresh?: boolean })` and `probe_machine_load()` return `MachinesSnapshot`:

```ts
type MachineAccountInfo = { id: string; email: string; label: string; is_active: boolean };

type MachineInfo = {
  id: string;                 // stable: endpoint when known, otherwise session name
  account_id: string | null;  // null in legacy single-account CLI mode
  name: string | null;
  endpoint: string | null;
  hardware: string | null;
  shape: string | null;
  variant: string | null;
  origin: 'dashboard' | 'cli' | 'external';
  service: ServiceId | null;
  first_seen_at: string;
  can_stop: boolean;
  load: MachineLoad | null;
};

type MachinesSnapshot = {
  machines: MachineInfo[];    // cached machines across every configured account
  fetched_at: string | null;
  error: string | null;       // latest listing failure(s), including partial account errors
  usage: UsageSnapshot;       // active account only
  account_id: string | null;  // active account, null in legacy mode
  accounts: MachineAccountInfo[];
  request?: MachineRequestInfo | null;
};
```

- `list_machines({ refresh: true })` runs `colab sessions` with each configured account's own credentials (up to 4 concurrent calls). A failure for one account is reported in `error` without hiding other accounts' cached machines. With no configured accounts it falls back to the legacy single-account context (`account_id: null`).
- `machines-updated` carries `MachineInfo[]` for every cached account. Consumers that are scoped to the active account (Dashboard machine picker, tray summary/window, machine-request release watcher) filter `account_id === snapshot.account_id` (where `null === null` is own in legacy mode).
- `stop_machine({ machineId, accountId?: string | null })` only stops machines owned by the active account. A non-active `accountId`, or a target found under another account, is rejected as read-only; direct IPC calls cannot bypass the read-only rule. On success it refreshes listings and returns the new snapshot.
- `probe_machine_load()` samples every cached machine with a valid endpoint, grouping helper calls by owning account and authenticating each helper with that account's context. Partial helper failures mark only the failed group's machines with load errors; all-groups failure returns an error.
- Only active-account machines are offered for service deployment (`adopt_machine_for_service`) and automatic spare-machine release (`on_sessions_listed`). The credit section (`usage`, `get_usage_history`, machine request panel) stays scoped to the active account; the Machines page filter never changes those.

## Jobs, history, insights and backup (MON / CDX)

Tauri commands (all registered in `lib.rs`):

| Command | Arguments | Returns |
| --- | --- | --- |
| `list_jobs` | — | `JobInfo[]` for the active account's machines |
| `get_job_log` | `path`, `lines?` (1..=5000, default 300) | `string[]`; paths outside `job_log_dirs` fail with `JOB_PATH_NOT_ALLOWED` |
| `get_job_metrics` | `path`, `points?` (2..=1000, default 200) | `MetricSeries[]` from the last 4 MB of the log |
| `get_insights` | — | `Insights` (schema 1): `spend`, `runway`, `machines`, `idle_cost_cu`, `machine_hours_7d`, `runs`, `jobs`, `attention[]`, `thresholds` |
| `list_session_history` | `session`, `limit?` | `HistoryEvent[]`, oldest first |
| `get_recent_activity` | `limit?` | `ActivityEntry[]`, newest first |
| `list_jobs_ledger` | `status?`, `search?`, `limit?` | `JobRecord[]` newest first |
| `retry_job` | `id` | new `JobRecord` linked with `retry_of`; only unsuccessful `service_start`/`service_stop` jobs |
| `export_backup` | — | path of the written backup file |
| `import_backup` | `path` | `BackupSummary` |

`JobInfo`: `name, path, session, size, mtime, silent_s, stalled, state (failed|stalled|running|finished|quiet), progress, eta_s, speed, metrics[{name,value}], last_error`.

`Insights.attention[]`: `severity (critical|warning)`, `kind (orphan|runway|idle|stalled|failed)`, `subject`, `message`, `command`, optional `machine_id`, `session`, `path`.

`JobRecord` (ledger): `id, kind, status (queued|running|succeeded|failed|cancelled|interrupted|needs_attention), service, request, effective_params, stage, progress, error, created_at, updated_at, retry_of, request_key, events[{seq,ts,stage,message}]`.

### Terminal status report (`colab-dashboard status --json`)

`schema: 1`, `generated_at`, `source: "direct"`, `colab { enabled, ok, error }`, `compute_units { balance, rate_per_hour }`, `runway { hours, empty_at }`, `spend { today, "7d", "30d", measured_since }`, `machines[] { name, endpoint, hardware, uptime_s, idle_s, rate_per_hour, rate_estimated, cost_cu, idle_cost_cu }`, `jobs[]`, `runs { "24h": {ok,failed}, "7d": {ok,failed} }`, `machine_hours_7d`, `attention[]`, `thresholds { idle_minutes, stall_minutes, runway_hours }`. New fields may be added; existing ones are never renamed or removed. Exit codes: `0` ok, `2` usage error, `3` attention needed with `--exit-code`.

### New error codes (append-only)

`JOB_PATH_NOT_ALLOWED` (message prefix "Job log path is not inside the configured job log folders"), `BACKUP_INVALID` ("Backup file is invalid"), `EXTERNAL_ENDPOINT_INVALID` ("External endpoint is invalid", reserved for CDX-5).

## API keys (CDX-3)

Tauri commands:

| Command | Arguments | Returns |
| --- | --- | --- |
| `get_api_keys_status` | — | `ApiKeysStatus` (masked values only) |
| `rotate_router_api_key` | — | `RotatedApiKey` (full key returned once; old key 401 immediately on new requests) |
| `rotate_service_api_key` | `service`: `qwen_vl` / `flux` / `tts_tr` | `RotatedApiKey` |
| `revoke_service_api_key` | `service` | `ApiKeysStatus` |
| `set_service_api_keys_enabled` | `enabled: boolean` | `ApiKeysStatus` |

`ApiKeysStatus`: `backend` (`"keyring"` | `"file"`), `keyring_available`, `service_keys_enabled`, `legacy: ApiKeyInfo`, `services: Record<string, ApiKeyInfo>` (non-blender services).

`ApiKeyInfo`: `configured`, `masked` (prefix…suffix), `fingerprint` (SHA-256 prefix), `created_at`, `last_used_at` (Unix seconds or `null`).

`RotatedApiKey`: `key` (full value, shown once), `service` (`null` for the router key), `info: ApiKeyInfo`.

Auth rules for `/openai/v1/*`, `/v1/*`, `/anthropic/v1/*`:

- The legacy `api_key` (router key) is accepted on every protected route; clearing it disables auth as before.
- With `service_api_keys.enabled` (default true), a service key is accepted only on that service's routes: chat completions, Anthropic messages and count-tokens → `qwen_vl`; image generations → `flux`; audio speech → `tts_tr`.
- `/models`, `/voices`, `/services/status` accept the legacy key or any configured service key. `/mcp` accepts only the legacy key.
- A service key used on a different service's route returns 401 `invalid_api_key`; rotation/revocation takes effect for subsequent requests.

## External endpoints (CDX-5)

Tauri commands:

| Command | Arguments | Returns |
| --- | --- | --- |
| `list_external_endpoints` | — | `ExternalEndpointView[]` |
| `upsert_external_endpoint` | `input: ExternalEndpointInput` | `ExternalEndpointView[]` |
| `delete_external_endpoint` | `id` | `ExternalEndpointView[]` |
| `check_external_endpoint` | `id` | `ExternalEndpointHealth` |

`ExternalEndpointInput`: `id?`, `name`, `kind?` (`openai` | `comfyui`, default `openai`), `base_url` (http/https with host), `model_id?` (required for `openai`), `enabled?`, `health_check_path?`, `api_key?` (`null`/omitted keeps an existing key, `""` clears it, any other value stores it under `external:<id>` in the secrets store).

`ExternalEndpointView`: `id`, `name`, `kind`, `base_url`, `model_id`, `enabled`, `health_check_path`, `has_api_key`, `model` (`external:<id>/<model_id>` for openai, otherwise `null`).

`ExternalEndpointHealth`: `ok`, `status` (HTTP status or `null`), `message`.

Validation failures use the error prefix `External endpoint is invalid` (code `EXTERNAL_ENDPOINT_INVALID`): missing name, invalid URL scheme, duplicate name (different id), missing `model_id` for openai, invalid `health_check_path`.

Routing contract:

- `POST /openai/v1/chat/completions` / `POST /v1/chat/completions` with `model: "external:<id>/<model>"` proxies the JSON body (with `model` rewritten to `<model>`) to the endpoint and streams the upstream response. Unknown/disabled endpoint → 400 `EXTERNAL_ENDPOINT_INVALID`; unreachable → 502 `CONNECTION_REFUSED` (or `WORKER_ERROR`); timeout → 504 `TIMEOUT`.
- `GET /openai/v1/models` includes `{ id: "external:<id>/<model_id>", object: "model", owned_by: "external", service: "external", endpoint_id, endpoint_name, status: "running" }` for enabled openai endpoints that have `model_id`.
- MCP `colab_list_models` response adds `external[] { id, name, kind, base_url, model_id, enabled, has_api_key, model }` (never the key value).
- `colab-dashboard status --json` adds `external[] { id, name, kind, base_url, model_id, enabled }`.
- Default health check URLs: openai → `<base_without_v1>/…` or `<base>/models`; comfyui → `<base>/system_stats`, unless `health_check_path` is set (relative paths are appended to the base origin; absolute http(s) URLs are used as-is).

## File center (CDX-2)

Tauri commands:

| Command | Arguments | Returns |
| --- | --- | --- |
| `list_local_files` | `dir` (absolute local directory) | `FileListDto` |
| `list_drive_files` | `path?` (Drive folder path, empty = My Drive root) | `FileListDto` |
| `list_vm_files` | `service`, `root?` (`workspace` \| `outputs`), `prefix?` | `FileListDto` |
| `start_file_transfer` | `request: TransferRequest` | `JobRecord` (kind `transfer`) |
| `cancel_file_transfer` | `jobId` | `JobRecord \| null` |

`FileEntryDto`: `name`, `path`, `size` (bytes or `null`), `mtime` (ISO string | epoch), `kind` (`file` | `dir` | `symlink` | `other`). `FileListDto`: `entries[]`, `truncated`.

`TransferRequest`: `direction` (`upload` | `download`), `source_kind` (`local` | `drive` | `vm`), `source_path`, `target_kind` (`local` | `drive` | `vm`), `target_path`, optional `service` (`qwen_vl` | `flux` | `tts_tr` | `blender`), `root` (`workspace` | `outputs`), `name`, `request_key`.

Supported combinations: `upload` local→VM, upload Drive→VM, `download` VM→local, download VM→Drive, download Drive→local. VM fields require `service` (service must be `Running`) and `root` (default `workspace`). VM paths are relative to the root and validated on both sides (no `..`, no absolute paths, no backslashes or control characters; writes reject dot-prefixed segments). Worker uploads are limited to 64 MiB (larger files must go through a mounted Google Drive). `request_key` returns the existing transfer job for 24 h instead of starting another.

Transfer job in the ledger: `kind: "transfer"`, `service` (for VM transfers), `request` (sanitized `TransferRequest`), stages `preparing` → `uploading`/`downloading` → `uploading_drive` (VM→Drive) → `finished`, `progress` 0..1 when the total size is known, `error` on failure, terminal statuses `succeeded`/`failed`/`cancelled`; `retry_job(id)` restarts failed/cancelled/interrupted transfers with `retry_of` set.

Worker file endpoints (over the tunnel):
- Blender: `GET /v1/blender/files?root=&prefix=`, `GET /v1/blender/files/:path?root=`, `PUT /v1/blender/files/:path?root=` (worker bearer token required by the worker).
- Other workers: `GET /files?root=&prefix=`, `GET /files/:path?root=`, `PUT /files/:path?root=` with the same JSON shapes as Blender (`{files:[{path,size,mtime,type}],truncated}` for listings; `{path,size,sha256}` for PUT; error bodies `{error:{code,message}}`). `PUT` requires `Content-Length`, rejects missing/chunked bodies with 411, bodies over 64 MiB with 413 `payload_too_large`, and writes through a `.upload-*.part` temp file with atomic rename; symlinks and path escapes are rejected.

## Browser Web UI (CDX-3b)

- `GET /ui` and `GET /ui/` return the embedded static HTML page (`200 text/html; charset=utf-8`) with headers:
  - `Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; img-src 'self' data: blob:; media-src 'self' data: blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`
  - `Referrer-Policy: no-referrer`, `Cache-Control: no-store, max-age=0`, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`
- The page is served without authentication so it can render a key prompt; every API call it makes goes to same-origin protected endpoints and requires the `Authorization: Bearer <key>` header. Only loopback `Host` values are accepted (same `local_client_guard` as the API).
- Open as `/ui#key=<router-or-service-key>` (the key stays in the fragment and is never sent to the server in the page request). It does not use query parameters for the key and makes no external requests.
- Supported flows: `POST /openai/v1/chat/completions` (streaming SSE or JSON), `POST /openai/v1/images/generations`, `POST /openai/v1/audio/speech`, `GET /openai/v1/models`, `GET /openai/v1/voices`.
- Rotating the router or service key invalidates old `/ui#key=...` links immediately (401 `invalid_api_key`).

## Async video API (CDX-8)

All routes live under `/openai/v1` and `/v1` behind the OpenAI auth middleware (legacy router key; per-service keys do not authorize video routes).

| Method | Path | Returns |
| --- | --- | --- |
| `POST` | `/videos` | `VideoJob` JSON (initial status `queued`/`running`). Body: `prompt` (required, non-empty), optional `model`, `duration_seconds` (or `seconds`, default 4, range 1–30), `fps` (default 24, 1–60), `width`/`height` (default 768×512, 64–2048 and multiples of 8), `steps` (1–200, default 20), `seed`. `Idempotency-Key` header: same key returns the existing video job within 24 h and does not submit twice. |
| `GET` | `/videos/:id` | `VideoJob` JSON. 404 `video_not_found` for unknown/non-video ids. |
| `GET` | `/videos/:id/content` | MP4 stream (`video/mp4`); 409 `video_not_ready` unless the job succeeded. |
| `DELETE` | `/videos/:id` | Cancels a queued/running job (ledger `cancelled`, best-effort worker DELETE); terminal jobs are returned unchanged. |

`VideoJob`: `id`, `object: "video"`, `status (queued|running|succeeded|failed|cancelled|interrupted|needs_attention)`, `stage`, `progress` (0..1 or null), `error` (`{message}` or null), `model`, `prompt`, `duration_seconds` (requested), `actual_duration_seconds` (frames/fps), `fps`, `frames`, `width`, `height`, `created_at`, `updated_at`.

Frame alignment: `frames = max(1, round(duration_seconds * fps))`, `actual_duration_seconds = frames / fps`; both values are stored in the ledger request and returned.

Errors: 400 `invalid_request` for invalid JSON/prompt/duration/fps/dimensions; 401 `invalid_api_key`; 404 `video_not_found`; 409 `video_not_ready`; 502 `connection_refused`/`worker_error` when fetching content fails; 503 `video_worker_not_configured` when `config.video_worker_url` is unset. Worker-side failures become job `status: "failed"` with the worker's error message.

Worker HTTP contract: see `docs/video.md` (`POST /v1/videos`, `GET/DELETE /v1/videos/{id}`, `GET /v1/videos/{id}/content`, `GET /health`).

## Connector backend (CDX-4)

Tauri commands:

| Command | Arguments | Returns |
| --- | --- | --- |
| `get_connector_status` | — | `ConnectorStatus` |
| `export_connector_notebook` | — | `ConnectorNotebookInfo { path, sha256, connector_sha256 }` (writes `<config>/connector/colab_connector.ipynb`) |
| `set_connector_id_token` | `token` (empty clears) | `ConnectorStatus` |

`ConnectorStatus`: `backend (cli|connector)`, `runtime_url`, `notebook_url`, `client_id`, `account_sub`, `jwks_url`, `connector_sha256`, `token_configured`.

Config fields: `backend`, `connector_runtime_url`, `connector_notebook_url`, `connector_client_id`, `connector_account_sub`, `connector_jwks_url` (URLs normalized to http/https without trailing slash).

Notebook contract: nbformat 4.5 JSON with deterministic cell ids (`connector-intro`, `connector-install`, `connector-start`), `metadata.colab_dashboard_connector_sha256` equal to the SHA-256 of `connector_server.py`, and a base64-encoded copy of the source inside the install cell plus a runtime `hashlib.sha256` assertion before starting uvicorn on port 8080.

Connector HTTP contract (all except `/health` require `Authorization: Bearer <Google ID token>`; desktop verifies signature/JWKS, `iss`, `exp`, `aud == connector_client_id`, `sub == connector_account_sub` before calling):

| Method | Path | Body / response |
| --- | --- | --- |
| `GET` | `/health` | `{status:"ok", service:"colab-connector", version, connector_sha}` — desktop rejects a mismatching `connector_sha` |
| `GET` | `/sessions` | `{sessions:[{name, endpoint?, hardware?, shape?, variant?}]}` |
| `POST` | `/services/start` | `{service, session_name?}` → started session record |
| `POST` | `/services/stop` | `{service}` or `{session_name}` → `{stopped, service, session_name?}` |
| `GET` | `/files?root=workspace|outputs&prefix=` | `{files:[{path,size,mtime,type}], truncated}` |
| `GET` | `/files/:path?root=` | `{path, size, sha256, b64}` |
| `PUT` | `/files/:path?root=` | streamed body with `Content-Length` (≤ 64 MiB) → `{path,size,sha256}` |
| `GET` | `/logs?service=&lines=` | `{service, lines[]}` |

`/health` returns 200 publicly; unauthenticated protected routes return 401 `invalid_id_token`.

### Connector verification (CDX-4 follow-up)

`verify_connector_connection` takes no arguments and returns `ConnectorVerification { ok, connector_sha256, sessions[] }` after verifying the stored ID token, fetching `/health` (fingerprint must match) and `/sessions`. Errors surface before any connector request when configuration/token/claims are invalid.

### Video Studio (CDX-8 UI)

The lazy `VideoPage` sidebar view uses the existing `/openai/v1/videos` endpoints with the router API key: `POST /videos` with model/prompt/duration/fps/dimensions/steps/seed, polls `GET /videos/:id`, cancels via `DELETE /videos/:id`, and fetches `/videos/:id/content` as a blob for playback/download.
