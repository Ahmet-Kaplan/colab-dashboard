# Frontend onboarding and guidance

How first-run guidance works in the UI, and the rules to follow when changing it.

## Pieces

| Piece | File | Role |
| --- | --- | --- |
| Setup checklist | `ui/src/components/OnboardingSetupCard.tsx` | First-run card on the dashboard covering Colab CLI, Colab account and the recommended Drive cache. It shows `{done}/{total} ready`, a copy button for the CLI install command, and a "what to do next" line once everything is ready. |
| Page tours | `ui/src/tour/SpotlightTour.tsx`, `ui/src/tour/tourSteps.ts` | Short spotlight tour per page (2–4 steps), TR + EN. |
| Decision logic | `ui/src/tour/guidance.ts` (+ `guidance.test.ts`) | Pure state machine: when a tour may auto-open, what an exit persists, and step anchoring. |
| Replay entry points | Top bar `?` menu (`TopBar.tsx`), Settings → General (`SettingsPage.tsx`) | The `?` menu offers per-page replay, Setup Checklist, Reset All Tours and Turn Off All Tips. Settings shows "N of 7 page tours seen" next to Setup Check and Reset All Tours. |
| Empty states | Chat, Image, TTS, MCP audit, Logs | Each explains what will appear and the next step. Where a filter hides everything, the empty state offers a Clear filters action. |

## Lifecycle of a page tour

```
unseen --first visit--> open --Got it------------> finished   (persisted)
                          |--Skip / X / Esc-------> skipped    (persisted, toast says where to replay)
                          '--Skip all tips--------> every page completed (persisted, toast)
```

- A tour auto-opens only when `shouldAutoStartTour` allows it. The page must have a tour and
  must not be completed, already prompted this session, or covered by another open tour.
- The **dashboard** tour waits while the setup checklist is visible or the first-run setup probe
  is still running. The checklist comes first, and the tour starts after it is resolved or dismissed.
- Steps whose `data-tour` anchor is not rendered are dropped. If none render, the steps are shown
  as centered cards.

## Persistence

- Persistence uses existing backend config fields only: `completed_tour_sections` and
  `onboarding_dismissed`. There is no localStorage flag. e2e and unit fixtures assume every page
  is completed and onboarding is dismissed, and new first-run UI must not show up in that state.
- "Skip all tips" calls `complete_tour_section` for every remaining page.
- Editing `ui/src/tour/tourSteps.ts` changes `TUTORIAL_SHA` (run `bun run tour:sha`). On the next
  launch the backend clears `completed_tour_sections`, so **every existing user sees the tours
  again, including users who chose "Skip all tips"**. Change tour copy deliberately. A dedicated
  opt-out flag that survives SHA bumps would need a new backend config field.

## Checklist when changing guidance

1. Add every new string to both `tr` and `en` in `ui/src/i18n/translations.ts`. The parity test
   enforces this.
2. Keep the selectors e2e relies on: `onboarding-setup-card`, `onboarding-skip`,
   `onboarding-dismiss`, `onboarding-enable-drive`, `onboarding-drive-path`,
   `settings-setup-check-btn`, `data-tour="services-grid"`, `data-tour="topbar-vm-shutdown"`.
3. Do not add a new auto-opening tour section without updating the e2e default state
   (`completed_tour_sections` in `e2e/conftest.py` and `e2e/harness/ui_bridge.py`). Otherwise the
   modal will cover e2e clicks.
4. Run `cd ui && bun run test -- --run && bun run lint && bun run build`.

## Error text in the UI

Show backend errors through the shared error mapper in `ui/src/i18n/errorMessages.ts` rather than raw text. `invoke` rejects with a
`BackendError` (`code` + `message`, see `ui/src/api/backendError.ts`); the mapper picks a localized
string by code first, then by English message patterns, and redacts home paths and tokens. Loading
and error states should name the context and the next step. Backend error codes are documented in
[backend-config.md](backend-config.md#error-codes).
