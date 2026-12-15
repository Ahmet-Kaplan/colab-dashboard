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
| `HF_ACCESS_DENIED` | Token is valid, but the account lacks gated repository / license access (HTTP 403 or gated 401 on `/api/models/{owner}/{name}/auth-check`, or remote gated 403). |
| `HF_REPO_NOT_FOUND` | Repository does not exist or is private without token permission (HTTP 404 or non-gated 401 on `/auth-check` after a valid `whoami-v2`). |
| `HF_PREFLIGHT_FAILED` | Transient network, timeout, rate-limit (HTTP 429), or upstream 5xx failure while verifying Hugging Face access. |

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

Tauri commands for the dedicated Models page:

- `inspect_hf_model({ service, repo }) -> ModelInspectionResult`: Checks canonical `owner/name` via bounded redirect-free `https://huggingface.co/api/models/{owner}/{name}?blobs=true`, rejects arbitrary code files (`.py`, scripts, binaries) and pickle-only weights, and detects safe formats, vision support, and gated token requirements.
- `browse_drive_models({ subpath? }) -> DriveBrowseResult`: Lists user folders and files under `MyDrive` using the existing local desktop rclone login (`current_subpath`, `vm_path`, `rclone_installed`, `desktop_auth_configured`, `exists`, `entries`).
- `inspect_drive_model({ service, path }) -> ModelInspectionResult`: Inspects a Drive folder or Piper `.onnx` file via local rclone (`--recursive --max-depth 3`, plus sibling `.onnx.json` check for single `.onnx` files), enforcing the same safe-format and no-code/no-pickle validation.
- `add_custom_model({ model }) -> ModelEntry[]` & `remove_custom_model({ modelId }) -> ModelEntry[]`: Validate, normalize, and persist custom models (`upsert` by `id`); removing an active custom model resets the affected service back to its default catalog model.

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
