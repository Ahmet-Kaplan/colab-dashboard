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
