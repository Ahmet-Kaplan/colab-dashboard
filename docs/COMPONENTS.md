# Settings components

The hierarchy below describes the existing React components and the controls they compose. Paths are relative to [ui/src/components](../ui/src/components).

| Level | Element | Responsibility |
| --- | --- | --- |
| Template | [SettingsPage](../ui/src/components/SettingsPage.tsx) | Owns page navigation, the shared configuration draft and the save handler used by both the header and Review. |
| Organism | [DriveCacheSection](../ui/src/components/settings/DriveCacheSection.tsx) | Presents Google Drive, Hugging Face and Review steps. Combines the draft with live Drive status and account information. |
| Organisms | [AccountsSection](../ui/src/components/settings/AccountsSection.tsx), [ModelsSection](../ui/src/components/settings/ModelsSection.tsx), [UpdatesSection](../ui/src/components/settings/UpdatesSection.tsx) | Manage Colab accounts and application updates; `ModelsSection` displays saved custom model count and links directly to the dedicated [ModelsPage](../ui/src/components/ModelsPage.tsx). |
| Template | [ModelsPage](../ui/src/components/ModelsPage.tsx) | Dedicated Models page hosting the 4-step TR/EN custom-model wizard (Hugging Face & Google Drive file browser with safe-format validation), active service model selectors (Chat, Image, TTS), and custom model management list. |
| Molecules | Page tab list, step navigation, OAuth disclosure, credential fields, authorization actions | Identify the active panel, expose optional controls and let users reveal individual secrets. |
| Atoms | Buttons, inputs, switch, status badge | Use the shared [theme](../ui/src/styles/theme.css), accessible names and localized labels. |

[DriveAuthBanner](../ui/src/components/DriveAuthBanner.tsx) provides the same pending authorization outside Settings. Both surfaces use the [shared Drive state](STATES.md).

## Service status and error presentation

| Level | Element | Responsibility |
| --- | --- | --- |
| Organism | [ServiceCard](../ui/src/components/ServiceCard.tsx) | Displays service status badge, model/machine controls, boot progress (only while `starting`), and structured `role="alert"` error feedback via `presentServiceError`. |
| Organism | [WakeStatusCard](../ui/src/components/WakeStatusCard.tsx) | Displays sleeping/booting/error state in playgrounds (`Chat`, `Image`, `TTS`) using the same error presentation contract. |
| Organism | [TtsPlayground](../ui/src/components/TtsPlayground.tsx) | Pairs model selection with a per-engine `DarkSelect` language picker driven by `supported_languages`/`default_language` and [ttsLanguages](../ui/src/lib/ttsLanguages.ts), engine/language voice presets, reference-audio cloning inputs, client-side validation, and localized TR/EN clip history. |
| Molecule | Service error box (`.service-error-box`) | Pairs an alert icon, concise localized message, conditional next-step hint, and tailored actions (direct jump to Settings → Model access → Hugging Face, canonical `https://huggingface.co/<owner>/<repo>` link, account settings, or capacity GPU fallbacks). |
| Organism | [TtsPlayground](../ui/src/components/TtsPlayground.tsx) | Synthesizes speech clips and probes backend `AudioPlaybackCapabilities`; mounts HTML `<audio>` only when `webview_audio_supported` is `true`, and otherwise falls back to native Play/Stop controls (or Download-only) with a concise `gst-plugins-good` status notice. |
