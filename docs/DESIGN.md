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

## Dedicated Models page

- Custom model management lives on its own sidebar view (`Models`), keeping Settings → Models as a single concise link card with saved count and navigation button.
- The 4-step add/edit wizard reuses the Settings step-header and summary layout (`.access-steps`, `.access-content`, `.access-summary`, `.access-footer`) with container-query breakpoints for narrow TR/EN windows.
- Paths, repo IDs, and matched filenames render in JetBrains Mono; validation feedback appears inline near the Validate action using semantic emerald/rose borders paired with text.
