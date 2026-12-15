# Settings design

The desktop app uses the palette, spacing and type defined in [theme.css](../ui/src/styles/theme.css). Use the surface and border tokens for cards, primary text for editable values, secondary text for labels, and the accent for selection and focus. Pair status colors with text. Use IBM Plex Sans for interface text and JetBrains Mono for paths and credentials.

Use page tabs to separate General, Model access, Accounts, Models, API & MCP and Updates. Keep the selected tab visually distinct from keyboard focus. The header Save action applies to the whole draft. Keep controls reachable in narrow windows in both Turkish and English.

Within Model access, show one step at a time. Allow direct selection as well as sequential navigation. Keep the optional OAuth client behind a disclosure in the Google Drive step. Review should show whether credentials are configured without displaying their values and offer a way back to each step.

Use one label per field. Keep feedback near the action that needs it. Show an authorization link as an action with a readable name and provide a copy action. Mask credentials when a panel is opened.

See [the component catalog](COMPONENTS.md) for ownership and [state transitions](STATES.md) for interaction behavior.

## Service status and error feedback

- Service cards use subtle top-edge semantic accents (`emerald` running, `amber` starting/stopping, `rose` error) paired with text status badges so state is scannable without relying on color alone.
- Error boxes keep copy concise and actionable: no raw Python tracebacks, no arbitrary URL dumps, no eyebrow text, and no irrelevant GPU/retry hints on Hugging Face or account authentication errors.
- Dashboard service start failures suppress the duplicate toast only when a matching inline error is displayed on the affected card; rejections that leave the service without a matching inline error still surface a toast.

## Dedicated Models page & TTS language hierarchy

- All models (built-in and user-added) live on the dedicated sidebar view (`Models`), constrained to the same `width: min(100%, 1100px)` centered column as Settings. The sidebar `Models` item carries no custom-only count badge; **Settings → Models** remains a neutral shortcut card linking to `Models` without "Custom Hugging Face" framing.
- Use underline service tabs (`Chat`, `Image`, `TTS`) matching `.settings-tabs`, each showing one flat model list with no separate "Custom Models" heading and no redundant active-service dropdown strip. Pair the list with source filters (`All`, `Hugging Face`, `Google Drive`) and inline row actions (`Use`, plus `Edit`/`Remove` only on user-added models).
- Do not render an always-on credentials strip on `Models` (public Hugging Face models need no token). Surface Google Drive or Hugging Face access actions only when contextually relevant: an empty `Google Drive` filter when Drive is disconnected, gated Hugging Face models/errors, or wizard validation.
- The add wizard preselects service and source from the current tab/filter, fills the page column width cleanly, and validates safe formats statically (no promise of live GPU validation). Editing an existing custom model uses an editor starting at the Details step with an optional "change location" re-validation path and an optional single-language field for custom TTS (VITS/Piper) checkpoints.
- Paths, repo IDs, and matched filenames render in JetBrains Mono; validation feedback appears inline near the Validate action using semantic emerald/rose borders paired with text.
- **Audio / TTS language hierarchy**: TTS Studio presents **Language first**, and `Models → TTS` offers an optional language filter. Both screens group models in a consistent order: single-language checkpoints (`F5-TTS Turkish`, single-language custom models) and per-language-weight families (`MMS-TTS`, `Piper ONNX`) above shared-weight multilingual engines (`Chatterbox`, `XTTS-v2`, `Qwen3-TTS`, `Kokoro`), with unknown custom-model language kept in a separate trailing group and never guessed as Turkish. When a specific language is selected, per-language families display that language's resolved checkpoint/voice (e.g. `mms-deu` / `de_DE-thorsten-medium`) rather than a static `-tur` identifier.
