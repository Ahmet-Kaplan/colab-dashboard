# Settings design

The desktop app uses the palette, spacing and type defined in [theme.css](../ui/src/styles/theme.css). Use the surface and border tokens for cards, primary text for editable values, secondary text for labels, and the accent for selection and focus. Pair status colors with text. Use IBM Plex Sans for interface text and JetBrains Mono for paths and credentials.

Use page tabs to separate General, Model access, Accounts, Models, API & MCP and Updates. Keep the selected tab visually distinct from keyboard focus. The header Save action applies to the whole draft. Keep controls reachable in narrow windows in both Turkish and English.

Within Model access, show one step at a time. Allow direct selection as well as sequential navigation. Distinguish desktop authorization for the Drive API from runtime approval. Keep the optional OAuth client behind a disclosure in the Google Drive step. Review should show whether credentials are configured without displaying their values and offer a way back to each step.

Label the cache switch, VM mount and desktop login separately. During desktop sign-in, show that the app is waiting for the browser and offer Cancel. Keep the error and next action beside the affected connection.

Use one label per field. Keep feedback near the action that needs it. Show an authorization link as an action with a readable name and provide a copy action. Mask credentials when a panel is opened.

See [the component catalog](COMPONENTS.md) for ownership and [state transitions](STATES.md) for interaction behavior.

## Service status and error feedback

- Service cards use subtle top-edge semantic accents (`emerald` running, `amber` starting/stopping, `rose` error) paired with text status badges so state is scannable without relying on color alone.
- Error boxes keep copy concise and actionable: no raw Python tracebacks, no arbitrary URL dumps, no eyebrow text, and no irrelevant GPU/retry hints on Hugging Face or account authentication errors.
- Dashboard service start failures suppress the duplicate toast only when a matching inline error is displayed on the affected card; rejections that leave the service without a matching inline error still surface a toast.

## Drive cache page

Place Drive cache near Models in the sidebar and link to it from the Google Drive step of Model access. Keep account quota and cache usage distinct. Show repository size and a text status in the list. Reveal individual file paths, sizes and modification times on demand. Keep search, sorting and status filters close to the list.

Name the repository in the trash confirmation and warn that the next start may download its weights again. Keep connection setup in Model access.

## Dedicated Models page & TTS language hierarchy

- All models (built-in and user-added) live on the dedicated sidebar view (`Models`), constrained to the same `width: min(100%, 1100px)` centered column as Settings. The sidebar `Models` item carries no custom-only count badge; **Settings → Models** remains a neutral shortcut card linking to `Models` without "Custom Hugging Face" framing.
- Use underline service tabs (`Chat`, `Image`, `TTS`) matching `.settings-tabs`, each showing one flat model list with no separate "Custom Models" heading and no redundant active-service dropdown strip. Pair the list with source filters (`All`, `Hugging Face`, `Google Drive`) and inline row actions (`Use`, plus `Edit`/`Remove` only on user-added models).
- Show the declared model architecture separately from estimated GPU capacity in the wizard. Avoid implying that inspection proves the model can run. If no single GPU can hold the estimated weights, say so and omit the GPU recommendation.
- Do not render an always-on credentials strip on `Models` (public Hugging Face models need no token). Surface Google Drive or Hugging Face access actions only when contextually relevant: an empty `Google Drive` filter when Drive is disconnected, gated Hugging Face models/errors, or wizard validation.
- The add wizard preselects service and source from the current tab/filter, fills the page column width cleanly, and validates safe formats statically (no promise of live GPU validation). Editing an existing custom model uses an editor starting at the Details step with an optional "change location" re-validation path and an optional single-language field for custom TTS (VITS/Piper) checkpoints.
- Paths, repo IDs, and matched filenames render in JetBrains Mono; validation feedback appears inline near the Validate action using semantic emerald/rose borders paired with text.
- **Audio / TTS language hierarchy**: TTS Studio presents **Language first**, and `Models → TTS` offers an optional language filter. Both screens group models in a consistent order: single-language checkpoints (`F5-TTS Turkish`, single-language custom models) and per-language-weight families (`MMS-TTS`, `Piper ONNX`) above shared-weight multilingual engines (`Chatterbox`, `XTTS-v2`, `Qwen3-TTS`, `Kokoro`), with unknown custom-model language kept in a separate trailing group and never guessed as Turkish. When a specific language is selected, per-language families display that language's resolved checkpoint/voice (e.g. `mms-deu` / `de_DE-thorsten-medium`) rather than a static `-tur` identifier.

## Machines account filter

- Put the account filter in the machines toolbar beside Live load and Refresh (use `DarkSelect`, hidden when fewer than two accounts). Options show account label/email with an active tag on the active account and a count badge; "All accounts" shows the total active machine count.
- In the All-accounts view show a muted account badge on each card so ownership is clear. Do not aggregate credits across accounts; the credit card remains active-account scoped.
- Non-active account machines are read-only: show a muted lock/label instead of a Stop button and expose the reason in the tooltip. Only the active account's cards use the destructive Stop button.

## Monitoring surfaces

- Attention items use a left border stripe (rose for critical, amber for warning) with a small uppercase badge; the panel sits above the quick-launch bar on the dashboard and shows a single green "Nothing needs attention." line when empty.
- Job state badges reuse the palette: failed/rose, stalled/amber, running/sky, finished/emerald, quiet/neutral. Estimated per-machine costs always keep the `≈` marker and the localized "estimated" label.
- The command palette is a centred modal (max 560 px) with grouped page entries and a muted hint line.

## API keys

- Keep API key management in a separate card under Settings → API and MCP, below the router endpoints and legacy key editor. Show the storage backend once at the top (keychain vs private file fallback) and never show a full existing key after its creation moment.
- Rows show the service name (or "Router API key"), masked value (`prefix…suffix`), fingerprint, created and last-used timestamps, and compact icon buttons: rotate (RefreshCw) and revoke (Trash2, disabled when no key exists).
- A rotated key appears once in a monospaced read-only field with a copy button and an explicit warning; no confirmation dialog is needed for rotation, but revoking a key removes it immediately.
- The per-service toggle sits above the rows with a one-line explanation that service keys are scoped to their own routes while the legacy router key keeps working everywhere.
- RouterPage repeats only the Rotate action for the legacy router key beside Save, so users do not have to open Settings to replace an exposed key.

## External sources

- External endpoints live in a compact card under Settings → Models titled "External sources", separate from the Colab model lists and the wizard. The hint line states that these endpoints never start a Colab VM automatically.
- Rows keep the endpoint name, kind badge, enabled/disabled badge, key presence badge, base URL in mono and the derived router model id (`external:<id>/<model>`) on one compact block; health results appear inline in emerald/rose with the HTTP status message.
- Actions are icon buttons with accessible labels (check, open in browser, edit, delete) plus text buttons for enable/disable and clearing a stored key when present. The add/edit form is inline above the list, with a write-only password field for the API key and no display of stored keys.
- Errors render as an inline alert inside the card, not a toast, so validation and connectivity failures stay next to the fields that caused them.

## Files page

- Layout: two equal-height cards side by side on wide screens (source left, target right; stacked under 960 px), with a full-width transfer queue card underneath. Each pane starts with pill tabs (Local / Drive / VM for sources; VM / Local / Drive for destinations); unsupported destination tabs stay visible but disabled.
- Path input and a small Load/Refresh button share one row; the search field sits above the scrollable entry list. Entries show a checkbox (files only), a file/folder icon, the name in mono where it is a path, and a muted size on the right; selected rows get a subtle sky tint. Dragging a file row onto the dashed target drop zone starts a transfer.
- Destination controls mirror the config: VM shows service select, preset select (Inputs/Models/Outputs/Custom) and the resolved relative directory with a muted `root · path` preview; a not-running service shows an amber hint; Local shows only the directory path; Drive shows the folder path. The transfer button sits beside a `{count} selected` label.
- Queue rows keep the basename, muted `source_kind → target_kind (service)` line, optional inline error, thin progress bar while running, semantic status pill (emerald succeeded, rose failed/cancelled, sky running/queued) and compact Cancel/Retry buttons.

## Browser Web UI

- Keep the standalone `/ui` page dependency-free and visually consistent with the dashboard's dark palette (deep navy background, slate cards, sky accent, emerald/rose status text) using only inline CSS and system fonts — no external stylesheets, fonts or scripts.
- Layout is a single centered column: header with key status ("Key loaded from fragment" / "No key") and Forget key, a key prompt card when no fragment key exists, then one card with pill tabs (Chat / Image / Speech) and the active panel. Panels keep controls in compact two/three-column rows that collapse to one column under 640 px.
- Chat transcripts append "YOU"/"ASSISTANT" labelled bubbles in a scrollable log; the image result is a bordered responsive image; speech uses the native audio control. Errors stay inline near the action that caused them, and the key input is a password field that is cleared after saving.

## Connector connection wizard (CDX-4)

- Present the connector as an optional backend choice in Settings, defaulting to the existing CLI backend. A wizard should follow three short steps: (1) generate/download the notebook (`export_connector_notebook`, show the SHA and a copy/open action), (2) run it in Colab and paste the printed runtime URL next to the separate notebook URL, (3) paste the Google ID token (stored in the secrets store, never shown again) and client id/sub, with a Verify action that checks the JWKS token, `/health` connector fingerprint and `/sessions`.
- Keep failure feedback specific: missing configuration, missing token, invalid signature, expired token, wrong audience, wrong subject, version mismatch (re-run notebook) and unreachable connector are distinct inline messages. Do not show raw tokens or JWKS internals.

## Video Studio

- The Video Studio sidebar entry sits under the studio group. Keep the form in one card with model/prompt first, then two-column rows for duration/fps, width/height and steps/seed; Generate is primary, Cancel appears only while a job is queued/running.
- The result card shows job id, status pill, frame count, actual duration (`frames/fps`), FPS, dimensions, stage and a thin progress bar; a successful job renders an inline video player plus a Download link. Errors stay inline above the form.

## Files navigation and connector card

- Files entries for directories expose an open action that navigates into the folder and updates the path input; an Up button moves to the parent. VM files add a compact Save to Drive action next to the selection checkbox.
- The connector card in Settings → API keeps the backend select first, then the ID token row with Save/Clear and configured state, then connector fields only when `connector` is selected; Export notebook and Verify sit together with inline success lines.
