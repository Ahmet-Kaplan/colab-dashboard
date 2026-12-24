# Settings and Drive state

[OnboardingSetupCard](../ui/src/components/OnboardingSetupCard.tsx) follows the configured Drive cache path until the first edit. Configuration refreshes then preserve the draft, even if the user clears the field. A blank or whitespace-only submission uses the current configured path.

[SettingsPage](../ui/src/components/SettingsPage.tsx) starts on General and owns one configuration draft across tabs. Shortcuts can open Accounts, Updates or the Hugging Face step of Model access directly. Changing tabs or steps preserves pending edits without saving. Both the header and Review call the same save handler. It normalizes limits, ports and credentials before [useConfigActions](../ui/src/app/useConfigActions.ts) sends changed fields to `update_config` and applies the saved configuration.

[DriveCacheSection](../ui/src/components/settings/DriveCacheSection.tsx) manages the Google Drive → Hugging Face → Review flow, credential visibility and transient action feedback. Users can jump to a step directly, move back and forth, or edit an earlier step from Review. The optional OAuth client belongs to Google Drive. Review never displays secret values.

Both tab lists support Left, Right, Home and End. The API key starts masked and is hidden again on tab navigation. The wizard masks the OAuth secret and Hugging Face token when changing steps, leaving Model access or saving successfully.

When the saved configuration changes, the page merges only the fields that changed since the previous snapshot. For example, connecting Drive can update `use_drive_cache` while keeping an unsaved token in the draft.

The runtime connection is independent of the current step. Connecting a runtime can enable caching immediately. The settings panel and global banner share the [backend authorization state](API_CONTRACT.md#google-drive). Either automatic detection or manual confirmation resumes the pending mount. Both paths require mount verification.

| Status | Meaning |
| --- | --- |
| `disabled` | Drive caching is off. |
| `configured` | Caching is enabled. A verified mount is still pending. |
| `mounting` | A mount or verification is in progress. |
| `auth_required` | Google approval is pending. The UI shows whether automatic detection is available and keeps manual confirmation available. |
| `mounted` | The backend verified Drive on the runtime. |
| `error` | The connection failed. The user can retry. |

With `use_drive_cache` enabled, [Quick Launch](../ui/src/components/QuickLaunchBar.tsx) shows **Drive configured** for `configured` with a saved desktop login (`drive_persistent_configured`). The button still opens Drive setup. Only `mounted` with caching enabled shows **Drive Ready**, regardless of desktop login.

The Google Drive step keeps the inspection result and busy state locally. Desktop Drive can connect or disconnect with caching on or off. During browser authorization the user can cancel the wait and retry. A cancelled or failed attempt preserves any previously saved login. Reading the saved cache folder can update shared storage figures without changing the mount status. See [Drive access](backend-config.md#google-drive-access) for the mount policy.

The top bar can include assignments from other Colab sessions. The settings hint refers to services managed by this dashboard. A VM count alone does not establish whether a Drive mount is available.

## Drive cache page

The page loads an [inventory snapshot](API_CONTRACT.md#drive-cache-inventory-and-removal) on entry and refresh. When desktop authorization is missing, the page links to Google Drive setup. An empty folder is a separate state. Search, filters, sorting and file details operate on the snapshot. A partial repository can reflect an interrupted transfer, so the status gives no live progress estimate.

Confirmation applies to one eligible repository. Cancel leaves the snapshot unchanged. On confirmation, send the selected slug and snapshot scope together, block repeat submissions and refresh after success. If the backend rejects a stale selection, refresh before confirming again.

## Service startup, Hugging Face preflight, and error recovery

Every service start (Dashboard, existing-machine deploy, API auto-wake, MCP) runs gated Hugging Face preflight before adopting a machine or provisioning a Colab VM. See [API Contract](API_CONTRACT.md) for the `checking_access` stage and `HF_*` error code wire contract.

- Missing or blank `hf_token` on a `requires_hf_token` model fails locally with zero remote calls or CU billing.
- While the network preflight runs for a non-running service, `status` is `starting` with `progress.stage = checking_access` (indeterminate, no `0/8` step counter); the Stop action remains enabled and cancelling (`stop_service`) or switching the active account aborts preflight immediately without invoking `colab stop` or allocating a VM.
- Already `running` services keep their state, VM, and tunnel untouched if a preflight check fails; non-running services transition cleanly to `error` with `progress.stage = error` (`stage_index = 0`) and never render stale loading progress.
- Changing `selected_model_id` clears recoverable errors back to `sleeping` (`progress.stage = idle`). Saving a different, non-blank `hf_token` clears token errors (including `HF_TOKEN_SCOPE_INSUFFICIENT`), `HF_ACCESS_DENIED` and `HF_PREFLIGHT_FAILED`. Both actions preserve running-VM stop warnings (`VM_STOP_FAILED`, `KILL_ALL_PARTIAL`, `DUPLICATE_STOP_FAILED`).
- If you change permissions on Hugging Face and keep the same token, start the service again to recheck access.
- Clicking **Open Hugging Face settings** from a service error switches directly to Settings → Model access → **Hugging Face** and focuses the token field.

## Models page, wizard, and TTS language selection state

- [ModelsPage](../ui/src/components/ModelsPage.tsx) organizes models under service tabs (`Chat`, `Image`, `TTS`) with one flat list per service and source filters (`All`, `Hugging Face`, `Google Drive`). Opening the add wizard preselects the active service tab and active source filter. The inspection must match the current service, source and location. The wizard displays the declared architecture when available. A valid result with `recommended_gpu: null` keeps the user on Location & Validation and blocks Details and Save. See the [inspection contract](API_CONTRACT.md#custom-models-hugging-face--google-drive).
- Editing an existing custom model opens an wizard at the Details step preserving its `id` so saving replaces it in place, with location re-validation required only if the user chooses to change the repo or Drive path. Custom TTS models (VITS/Piper) may optionally save one target language; when omitted, their language remains `unspecified` and is never guessed as Turkish.
- Saving a custom model persists via `add_custom_model` and refreshes the shared catalog; if the active-selection checkbox is checked, the service switches to the new model immediately via `update_config`. Failures keep inputs intact for retry. Removing a custom model that is currently selected on a service automatically resets that service to its default catalog model and clears its saved GPU entry.
- **TTS language & model state**: `config.services.tts_tr.selected_model_id` remains the single source of truth across Dashboard, Models, and TTS Studio. In `Models → TTS`, the language control acts as a filter; selecting a matching TTS model passes that language as a session preference to TTS Studio.
- In [TtsPlayground](../ui/src/components/TtsPlayground.tsx), changing the Language picker never silently mutates `selected_model_id` and never starts a VM. If the currently selected model supports the chosen language, it stays selected (retaining existing runtime behavior for built-in models); if it does not, the Studio model picker clears to an unselected state and disables synthesis (including Quick Launch auto-synthesis) until the user explicitly selects a compatible model.
- A shared pure helper in [ttsLanguages](../ui/src/lib/ttsLanguages.ts) classifies TTS models via stable MMS/Piper catalog IDs into single-language + per-language-weight checkpoints above shared-weight multilingual engines, with `unspecified` custom models in a separate group.

## System tray

In the tray detail window, **Stop** opens an inline prompt for one VM and focuses the confirmation button. **Cancel** and Escape immediately return focus to that row’s **Stop** button. Reopening the prompt puts focus back on confirmation so Enter acts on the current prompt.

Both **Stop all VMs** and **Quit** bring the main window forward for confirmation. If the window or listener is unavailable, neither action runs. Cancelling or dismissing the prompt leaves the app, connections and VMs running.

- Confirming **Stop all VMs** starts the [shutdown sequence](../src-tauri/src/colab/tunnel.rs). The dashboard cancels pending Drive authorization and machine requests, stops its services and checks for remaining `colabdash-` sessions.
- Confirming **Quit** exits the app and closes local tunnels. In-flight requests can fail and remote VMs can keep consuming credits without local monitoring.

## Machines page account filter & read-only state

- The Machines page shows machines from every configured account in `MachinesSnapshot.machines`. The account filter defaults to **All accounts**; the heading count reflects the visible machines and each filter option shows its machine count (All = total active machines). If a selected account disappears from `snapshot.accounts`, the effective filter falls back to All.
- Credit stats, charts and the "Request a machine" panel are never filtered and stay scoped to the active account.
- Only machines whose `account_id` equals the active account (`null === null` in legacy mode) show **Stop**. Other accounts' cards are read-only with a localized read-only marker; the backend rejects non-active stops as well.
- Account switch (`activeAccountId` prop change) triggers an immediate `listMachines(true)` and reloads `get_usage_history`, clears any open stop confirmation and updates stop permissions. `usage-updated` events for a different account than the snapshot are ignored.
- Dashboard `useMachinesList` and `TrayDetailView` derive their rows from the same multi-account snapshot but filter to the active account. The tray backend does the same for its summary.

## Jobs page, attention panel, palette (MON / CDX)

- **JobsPage**: `tab` is `logs | sessions | history`; the log list polls `list_jobs` + `get_insights` every 3 s only while the tab is active and `document.visibilityState === 'visible'`. Selecting a job loads its last 300 lines and metric series; the Sessions tab loads session names from recent activity and the selected session's events; the History tab queries the ledger (filter all/failed) and a Retry button disables while `retry_job` runs.
- **AttentionPanel**: fetches `get_insights` on mount, on `refreshToken` changes and every 30 s while visible; copy feedback uses `useCopyFeedback` keyed per item.
- **CommandPalette**: opened by Ctrl/⌘+K or closed with Esc; on open it loads machines (`list_machines` without refresh) and log jobs once; ArrowUp/Down/Enter move and select; focus is trapped with `useModalFocus`. Sidebar visibility is persisted in `localStorage['colab-dashboard.sidebar-hidden']`.
- **Settings → Alerts**: draft config carries `idle_alert_minutes`, `stall_alert_minutes`, `runway_alert_hours` and `job_log_dirs`; backup actions are local state (path, status message) and do not touch the draft.

## API keys state (CDX-3)

- `ApiKeysSection` loads `ApiKeysStatus` on mount; loading is not blocking (`status === null` renders no masked rows yet). `error` holds the formatted backend error and clears on the next action.
- `busy` holds `'toggle' | 'router' | <service>` while an IPC call runs and disables the toggle/rotate/revoke buttons. Failed calls leave the previous status and draft untouched.
- The per-service toggle calls `set_service_api_keys_enabled`, stores the returned status and updates `draft.service_api_keys.enabled` so a later Settings save sends the same value.
- Rotating either the router key or a service key sets `fresh` to the returned `RotatedApiKey`; the full key is shown once in a read-only field with a copy button and the warning copy, and cleared when another key is rotated or that service is revoked. Router rotation also updates `draft.api_key` and calls `onRouterKeyRotated` (Settings saves config, RouterPage calls `onSaveConfig`) so the App config reflects the live backend key.
- `RouterPage` rotate button: `rotating` disables the button, `rotateError` surfaces failures inline, and success replaces the local key draft and shows the saved notice.

## External endpoints state (CDX-5)

- `ExternalEndpointsSection` loads `listExternalEndpoints` on mount into `endpoints`; `loading` hides the empty notice until the first load finishes; `error` holds a formatted backend error and clears on the next action.
- `form` is `null` (closed) or a `FormState`; `form.id === null` means creating a new endpoint, otherwise editing that id. Saving calls `upsertExternalEndpoint` and replaces `endpoints` with the returned list; cancel closes without changing anything.
- `busy` holds `'save'`, an endpoint id, or `'check:<id>'` while an IPC call is running and disables row and form actions. Row toggle and clear-key reuse upsert with the existing fields and `enabled: !enabled` / `api_key` set to an empty string, preserving the stored key when it is omitted.
- `health` maps endpoint id → `ExternalEndpointHealth` from `checkExternalEndpoint`; deleting an endpoint removes its health entry. Form errors (e.g. `EXTERNAL_ENDPOINT_INVALID`, duplicate name, missing model id) surface in the same alert without closing the form.

## Files page state (CDX-2)

- `FilesPage` keeps `sourceKind` (`local` | `drive` | `vm`), VM source `sourceService`/`sourceRoot`, path inputs (`localPath`, `drivePath`, `vmPrefix`), `entries`, `loading`, `error`, search text and a `selected` Set of entry paths. Changing source kind clears entries/selection/error; `load` fetches the active source and replaces entries; search filters visible entries by name without refetching.
- Target state: `targetKind` (`vm` | `local` | `drive`), `targetService`, `targetPreset` (`inputs` | `models` | `outputs` | `custom`), `targetDir` (initialized from `config.file_targets.inputs`; presets update it), `localDir` and `driveFolder` (initialized from `config.file_targets.drive_folder`). Target tabs not supported for the current source (e.g. local→local, VM→VM) are disabled.
- Selection: only `kind === 'file'` rows are checkable/draggable; dragging a row stores `dragged` and dropping it on the target pane starts the transfer immediately. `busy` disables transfer/queue actions while `start_file_transfer` calls run; `error` shows the formatted backend error (e.g. service not running, 64 MiB rule, path invalid).
- Transfer queue: `transfers` polls `list_jobs_ledger` every 1.5 s and keeps only `kind === 'transfer'`; rows derive their label from `request.source_path`, show direction/source_kind→target_kind and service, progress bar while running, inline error text, Cancel for running/queued jobs and Retry for failed/cancelled/interrupted/needs_attention jobs.

## Browser Web UI state (CDX-3b)

- The standalone page keeps all state in memory in a small IIFE (`state.key`, `state.models`, `state.abort`, `state.audioUrl`); nothing is persisted to localStorage/sessionStorage. On load the key is parsed from `location.hash` (`#key=...`); a missing key reveals the key prompt, saving a key hides it and triggers model/voice loading. "Forget key" clears the key, drops models and removes the fragment with `history.replaceState`.
- Model loading calls `/openai/v1/models` and fills per-service selects (`qwen_vl` chat, `flux` image, `tts_tr` speech), then loads `/openai/v1/voices` for the selected TTS model; failures render into the chat log or leave optional voices empty.
- Chat: `state.abort` holds the AbortController for the active request; Send disables while streaming and Stop aborts (`(stopped)` message), Clear empties the transcript. SSE `data:` lines append deltas to the current assistant bubble; JSON responses render `choices[0].message.content`.
- Image and Speech: per-action busy disabled state; errors go to inline `.status.err` nodes; generated image is shown from `b64_json` data URL or `url`, speech blob URL replaces the previous object URL and plays in the audio element.
- Tab switching toggles `active` on the tab buttons and `hidden` on the three panels; key prompt visibility is controlled by `#keyCard`.

## Video job state (CDX-8)

- Ledger job (`kind = "video"`): created `running` with stage `queued` (API maps this to `status: "queued"`), then `submitting`, then the worker-reported stages (`queued`/`generating`/`saving` with progress 0..1), ending in `succeeded`/`failed`/`cancelled`. A submit failure or five consecutive poll errors fail the job with the error message; 30 minutes without completion fails it with a timeout. `DELETE` marks the ledger cancelled immediately (terminal; the background task stops on its cancel flag and no further stage writes occur).
- Idempotency: a `POST` with an `Idempotency-Key` matching an existing video job returns that job without a second worker submission.
- Worker (Python) job states: `queued → running (generating) → succeeded | failed | cancelled`; `DELETE` sets the cancel event and returns the job in `cancelled`; content is only offered when `status == "succeeded"`.

## Connector backend state (CDX-4)

- Config `backend` selects `CliBackend` (default) or `ConnectorBackend` in `selected_backend`. Connector operations construct a `ConnectorClient` only after: required config fields present, a non-empty stored `connector_id_token`, JWKS fetched, RS256 signature valid, issuer allowed, `exp` in the future, `iat` not in the future, `aud` matching `connector_client_id` and `sub` matching `connector_account_sub`. Any failure returns an error before network access.
- Connector health/runtime state: `/health` is checked against the local `connector_sha256` (from the embedded notebook source); a mismatch stops the connection with an explicit "re-run the generated notebook" error. `/sessions` failures surface as connector errors through the backend trait; there is no partial state or caching of tokens.
- Notebook export writes a deterministic notebook and SHA; repeated calls produce identical content. `set_connector_id_token` with an empty string removes the secret; `get_connector_status` reports `token_configured` without exposing the token.

## Video Studio state (CDX-8 UI)

- `VideoPage` keeps form fields, `job`, `busy`, `error` and a blob `videoUrl` (revoked on replacement/unmount). Submit calls `createVideo`; while the job is non-terminal an interval polls `getVideo` every second, updating job/progress and fetching the content blob on `succeeded`. Cancel calls `cancelVideo` and replaces the job. Polling errors surface inline without losing the job.
- Files page adds current folder navigation: opening a directory updates the corresponding source path and reloads entries; `Up` strips the last path segment; VM file rows expose a direct Save to Drive transfer using the configured Drive folder.
