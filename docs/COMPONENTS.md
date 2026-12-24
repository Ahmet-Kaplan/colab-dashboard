# Settings components

The hierarchy below describes the existing React components and the controls they compose. Paths are relative to [ui/src/components](../ui/src/components).

| Level | Element | Responsibility |
| --- | --- | --- |
| Template | [SettingsPage](../ui/src/components/SettingsPage.tsx) | Owns page navigation, the shared configuration draft and the save handler used by both the header and Review. |
| Organism | [DriveCacheSection](../ui/src/components/settings/DriveCacheSection.tsx) | Presents Google Drive, Hugging Face and Review steps. Shows cache configuration, VM mount status and desktop login separately. Users can connect, cancel a pending desktop sign-in or disconnect regardless of the cache toggle. It links to Drive Cache when caching is enabled. |
| Template | [DriveCachePage](../ui/src/components/DriveCachePage.tsx) | Shows storage usage, repository search, sorting, status filters and file details. Owns refresh and confirmation for moving a repository’s cache to Drive trash. |
| Organisms | [AccountsSection](../ui/src/components/settings/AccountsSection.tsx), [ModelsSection](../ui/src/components/settings/ModelsSection.tsx), [UpdatesSection](../ui/src/components/settings/UpdatesSection.tsx) | Manage Colab accounts and application updates; `ModelsSection` provides a neutral Settings shortcut card linking directly to the dedicated [ModelsPage](../ui/src/components/ModelsPage.tsx). |
| Template | [ModelsPage](../ui/src/components/ModelsPage.tsx) | Dedicated `1100px` Models page with underline service tabs (`Chat`, `Image`, `TTS`), one flat model list per service, source filters (`All`, `Hugging Face`, `Google Drive`), optional TTS language filter, contextual Drive/HF access prompts (no always-on credentials strip), context-preselected add wizard (static safe-format inspection + optional single language for custom VITS/Piper), and editing from the model row. |
| Molecules | Page tab list, step navigation, OAuth disclosure, credential fields, authorization actions | Identify the active panel, expose optional controls and let users reveal individual secrets. |
| Atoms | Buttons, inputs, switch, status badge | Use the shared [theme](../ui/src/styles/theme.css), accessible names and localized labels. |

[DriveAuthBanner](../ui/src/components/DriveAuthBanner.tsx) shows pending runtime authorization outside Settings. Both surfaces use the [shared Drive state](STATES.md).

## Service status and error presentation

| Level | Element | Responsibility |
| --- | --- | --- |
| Organism | [ServiceCard](../ui/src/components/ServiceCard.tsx) | Displays service status badge, model/machine controls, boot progress (only while `starting`), and structured `role="alert"` error feedback via `presentServiceError`. |
| Organism | [WakeStatusCard](../ui/src/components/WakeStatusCard.tsx) | Displays sleeping/booting/error state in playgrounds (`Chat`, `Image`, `TTS`) using the same error presentation contract. |
| Organism | [TtsPlayground](../ui/src/components/TtsPlayground.tsx) | Language-first TTS Studio paired with a shared pure language-grouping helper in [ttsLanguages](../ui/src/lib/ttsLanguages.ts) (keyed by stable MMS/Piper catalog IDs to separate single-language and per-language-weight checkpoints from multilingual engines and unknown custom languages), engine/language voice presets, reference-audio cloning inputs, explicit model-selection gating on incompatible language switches, client-side validation, and localized TR/EN clip history. |
| Molecule | Service error box (`.service-error-box`) | Pairs an alert icon, concise localized message, conditional next-step hint, and tailored actions (direct jump to Settings → Model access → Hugging Face, canonical `https://huggingface.co/<owner>/<repo>` link, account settings, or capacity GPU fallbacks). |
| Organism | [TtsPlayground](../ui/src/components/TtsPlayground.tsx) | Synthesizes speech clips and probes backend `AudioPlaybackCapabilities`; mounts HTML `<audio>` only when `webview_audio_supported` is `true`, and otherwise falls back to native Play/Stop controls (or Download-only) with a concise `gst-plugins-good` status notice. |

## Machines page components

| Level | Element | Responsibility |
| --- | --- | --- |
| Template | [MachinesPage](../ui/src/components/MachinesPage.tsx) | Lists machines across accounts, owns the `DarkSelect` account filter, active-account stop permissions, read-only markers and credit history refresh on account switch. |
| Organism | `MachineCard` (inside MachinesPage) | Shows origin/account badges, live load meters, uptime and either Stop (active account) or the read-only marker (other accounts). |
| Atom | [DarkSelect](../ui/src/components/DarkSelect.tsx) | Account filter options with per-account machine count badges (`All accounts` shows the total). |

## Jobs and monitoring components

- **`JobsPage`** (`ui/src/components/JobsPage.tsx`): job rows with state badge, progress bar, ETA/speed, metric chips and last error; detail pane with log, error line highlighting, "Jump to last error" and SVG metric charts; sessions history; persistent job ledger with retry.
- **`AttentionPanel`** (`ui/src/components/AttentionPanel.tsx`): dashboard card listing attention items (critical first) with kind label, message, copyable command and a link to Jobs or Machines.
- **`CommandPalette`** (`ui/src/components/CommandPalette.tsx`): modal search over pages, machines and jobs.
- **`AlertsSection`** (`ui/src/components/settings/AlertsSection.tsx`): threshold NumberFields, job folder list editor and backup export/restore.
- **`ApiKeysSection`** (`ui/src/components/settings/ApiKeysSection.tsx`): backend status line, per-service key toggle, masked legacy and service key rows (fingerprint, created, last used), rotate/revoke buttons and the one-time new-key readout with copy action.
- **`MetricChart`** (inside JobsPage): dependency-free SVG polyline for one metric series.
- **`ExternalEndpointsSection`** (`ui/src/components/settings/ExternalEndpointsSection.tsx`): Settings → Models card for external OpenAI-compatible/ComfyUI endpoints; list rows with kind/enabled/key badges, derived router model, health result, check/open/edit/toggle/clear-key/delete actions and an add/edit form.
- **`FilesPage`** (`ui/src/components/FilesPage.tsx`, lazy view): two-pane file center — source pane (Local/Drive/VM tabs, path loader, search, selectable/draggable entries) and target pane (VM/Local/Drive tabs, VM service/root/preset directory, local directory, Drive folder, drop zone, transfer action) — plus a bottom transfer queue card with status, progress, cancel and retry. Helper logic lives in `ui/src/lib/fileTransfer.ts`.

## Browser Web UI (CDX-3b)

| Level | Element | Responsibility |
| --- | --- | --- |
| Page | [ui/webui/index.html](../ui/webui/index.html) | Dependency-free embedded HTML/CSS/JS page served at `/ui`; fragment-key auth, Chat/Image/Speech tabs, model/voice selectors, streaming transcript, image/audio results. |
| Atom | [webui.rs](../src-tauri/src/webui.rs) | Embeds the page (`include_str!`) and attaches CSP, no-referrer, no-store, nosniff and frame-deny headers. |
- **`VideoPage`** (`ui/src/components/VideoPage.tsx`, lazy view): Video Studio form (model, prompt, duration, fps, size, steps, seed), Generate/Cancel actions, job status/progress card with frame alignment, video player and download link; API client in `ui/src/api/video.ts`.
- **`ConnectorSection`** (`ui/src/components/settings/ConnectorSection.tsx`): Settings card for backend selection, connector URL/client/sub/JWKS fields, write-only ID token actions, notebook export and connection verification.
