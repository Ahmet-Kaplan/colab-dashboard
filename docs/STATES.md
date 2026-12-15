# Settings and Drive state

[SettingsPage](../ui/src/components/SettingsPage.tsx) starts on General and owns one configuration draft across tabs. Shortcuts can open Accounts, Updates or the Hugging Face step of Model access directly. Changing tabs or steps preserves pending edits without saving. Both the header and Review call the same save handler. It normalizes limits, ports and credentials before [useConfigActions](../ui/src/app/useConfigActions.ts) sends changed fields to `update_config` and applies the saved configuration.

[DriveCacheSection](../ui/src/components/settings/DriveCacheSection.tsx) manages the Google Drive → Hugging Face → Review flow, credential visibility and transient action feedback. Users can jump to a step directly, move back and forth, or edit an earlier step from Review. The optional OAuth client belongs to Google Drive. Review never displays secret values.

Both tab lists support Left, Right, Home and End. The API key starts masked and is hidden again on tab navigation. The wizard masks the OAuth secret and Hugging Face token when changing steps, leaving Model access or saving successfully.

When the saved configuration changes, the page merges only the fields that changed since the previous snapshot. For example, connecting Drive can update `use_drive_cache` while keeping an unsaved token in the draft.

The live connection is independent of the current step. Connecting can enable caching immediately. Confirming a browser grant resumes the pending mount. The UI displays the status reported by the backend.

| Status | Meaning |
| --- | --- |
| `disabled` | Drive caching is off. |
| `configured` | Caching is enabled. A verified mount is still pending. |
| `mounting` | A mount or verification is in progress. |
| `auth_required` | The user can open the Google link and confirm access. |
| `mounted` | The backend verified Drive on the runtime. |
| `error` | The connection failed. The user can retry. |

A saved permanent login and an active mount are separate facts. See [backend configuration](backend-config.md#permanent-drive-login-on-the-vm-drive_rclone_on_vm) for the mount policy.

## Service startup, Hugging Face preflight, and error recovery

Every service start (Dashboard, existing-machine deploy, API auto-wake, MCP) runs gated Hugging Face preflight before adopting a machine or provisioning a Colab VM. See [API Contract](API_CONTRACT.md) for the `checking_access` stage and `HF_*` error code wire contract.

- Missing or blank `hf_token` on a `requires_hf_token` model fails locally with zero remote calls or CU billing.
- While the network preflight runs for a non-running service, `status` is `starting` with `progress.stage = checking_access` (indeterminate, no `0/8` step counter); the Stop action remains enabled and cancelling (`stop_service`) or switching the active account aborts preflight immediately without invoking `colab stop` or allocating a VM.
- Already `running` services keep their state, VM, and tunnel untouched if a preflight check fails; non-running services transition cleanly to `error` with `progress.stage = error` (`stage_index = 0`) and never render stale loading progress.
- Switching `selected_model_id` or saving a non-empty `hf_token` clears stale recoverable errors back to `sleeping` (`progress.stage = idle`), while always preserving running-VM stop warnings (`VM_STOP_FAILED`, `KILL_ALL_PARTIAL`, `DUPLICATE_STOP_FAILED`).
- Clicking **Open Hugging Face settings** from a service error switches directly to Settings → Model access → **Hugging Face** and focuses the token field.

## Models page, wizard, and TTS language selection state

- [ModelsPage](../ui/src/components/ModelsPage.tsx) organizes models under service tabs (`Chat`, `Image`, `TTS`) with one flat list per service and source filters (`All`, `Hugging Face`, `Google Drive`). Opening the add wizard preselects the active service tab and active source filter; progression is gated on static safe-format inspection (`inspect_hf_model` or `inspect_drive_model`) matching the current service, source, and location (not live GPU execution).
- Editing an existing custom model opens an wizard at the Details step preserving its `id` so saving replaces it in place, with location re-validation required only if the user chooses to change the repo or Drive path. Custom TTS models (VITS/Piper) may optionally save one target language; when omitted, their language remains `unspecified` and is never guessed as Turkish.
- Saving a custom model persists via `add_custom_model` and refreshes the shared catalog; if the active-selection checkbox is checked, the service switches to the new model immediately via `update_config`. Failures keep inputs intact for retry. Removing a custom model that is currently selected on a service automatically resets that service to its default catalog model and clears its saved GPU entry.
- **TTS language & model state**: `config.services.tts_tr.selected_model_id` remains the single source of truth across Dashboard, Models, and TTS Studio. In `Models → TTS`, the language control acts as a filter; selecting a matching TTS model passes that language as a session preference to TTS Studio.
- In [TtsPlayground](../ui/src/components/TtsPlayground.tsx), changing the Language picker never silently mutates `selected_model_id` and never starts a VM. If the currently selected model supports the chosen language, it stays selected (retaining existing runtime behavior for built-in models); if it does not, the Studio model picker clears to an unselected state and disables synthesis (including Quick Launch auto-synthesis) until the user explicitly selects a compatible model.
- A shared pure helper in [ttsLanguages](../ui/src/lib/ttsLanguages.ts) classifies TTS models via stable MMS/Piper catalog IDs into single-language + per-language-weight checkpoints above shared-weight multilingual engines, with `unspecified` custom models in a separate group.
