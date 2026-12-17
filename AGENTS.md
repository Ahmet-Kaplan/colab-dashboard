# AGENTS.md — Colab Dashboard

Guidance and mandatory rules for AI coding agents working in this repository.

## Critical Build & Local Deploy Rules

### Important Rules:

- Avoid unnecessary secondary labels and descriptions. Let the layout speak for itself. Avoid using `eyebrow text` components.
- Fix issues at their root cause. Reason from first principles and established best practices. Don't mask symptoms with patches or workarounds.
  - Treat reviews as evidence-based quality gates, not open-ended opportunities for improvement. Block progress only for:
  - Reproducible, task-relevant bugs demonstrated by failing tests or concrete reproduction steps.
  - P0 security vulnerabilities with a credible exploit path or critical impact, such as unauthorized access, secret exposure, or irreversible data loss.
- Evaluate findings based on evidence, severity, and actual impact rather than speculation or hypothetical edge cases.
- Fix blocking issues at their root cause and verify the fix. Record all non-blocking findings, improvements, refactoring suggestions, and speculative concerns in `GitHub Issues` with a brief rationale, then continue the original task.
- Do not enter repeated review cycles or delay completion without new, concrete evidence of a blocking issue. Prefer shipping verified, working changes over pursuing theoretical perfection.
- Use [Why Colab Dashboard?](README.md#why-colab-dashboard) for project goals. Use the current request and its [GitHub issue](https://github.com/mbilalbenli/colab-dashboard/issues), when present, for acceptance criteria. Verify the requested behavior against the relevant tests and the [checks below](#testing--verification).
- Document and maintain system architecture, DDD boundaries, Clean Architecture layers, and microservice interactions in `docs/ARCHITECTURE.md`, updating it whenever structural changes are made.
- Define and keep all API endpoints, request/response schemas, and cross-service contracts synchronized in `docs/API_CONTRACT.md` when building or modifying backend and client integrations.
- Follow and maintain UI/UX design guidelines, color palettes, typography, and layout rules in `docs/DESIGN.md` to ensure visual consistency across the web dashboard and mobile app.
- Catalog reusable UI components and the Atomic Design hierarchy (atoms, molecules, organisms, templates) in `docs/COMPONENTS.md`, updating it as components are introduced or refactored.
- Document state management flows, ViewModel contracts, store structures, and state transitions in `docs/STATES.md` to keep client and application state predictable.
- Track third-party dependencies, NuGet/npm/pub packages, and their purposes in `docs/PACKAGES.md`, recording any newly added or upgraded libraries.
- Model and maintain DDD aggregates, entities, value objects, domain events, and PostgreSQL schema relationships in `docs/DOMAIN_MODEL.md`.
- Define realistic mock datasets, producer profiles, historical transaction volumes, and demo user credentials in `docs/SEED_DATA.md` to keep charts and reports consistent.

### 1. ALWAYS Build Release Binaries with `--features custom-protocol`
- **NEVER** run bare `cargo build --release` when building the desktop binary for local execution or deployment.
- Without `--features custom-protocol`, Tauri v2 compiles in dev-URL mode and loads `build.devUrl` (`http://localhost:5173` in `src-tauri/tauri.conf.json`) instead of embedding `ui/dist`. If another unrelated local app is running on port `5173`, the Colab Dashboard window will silently display that other app.
- Always build the frontend first, then compile the Rust release binary with `custom-protocol` enabled:
  ```bash
  cd ui && bun run build
  cd ../src-tauri && cargo build --release --features custom-protocol
  ```
- Alternatively, use the repo scripts (`./scripts/setup.sh`, `./scripts/build-linux.sh`, or `./run.sh --rebuild`), which already include `--features custom-protocol` or `tauri build`.

### 2. Restarting the Local Desktop App Safely
- Colab Dashboard enforces a single running desktop instance via a Unix socket (`acquire_single_instance()` in `src-tauri/src/lib.rs`). Launching a new binary while an older instance is still running only focuses the old instance and exits.
- The same executable also runs as the MCP stdio bridge (`colab-dashboard --mcp`, started by AI clients) and as the Blender CLI (`colab-dashboard blender ...` / `colab-blender`). **Never use `pkill -x colab-dashboard` or `pkill -f`**: both also cut an AI client's MCP connection and abort a running `colab-blender` command. Stop only the desktop app with `scripts/gui-pids.sh` (it prints GUI pids only; `./run.sh` uses it too) before starting the newly built binary:
  ```bash
  scripts/gui-pids.sh | xargs -r kill -TERM
  sleep 1.5
  nohup /path/to/src-tauri/target/release/colab-dashboard >/tmp/colab-dashboard.log 2>&1 </dev/null &
  ```
- Stopping the app does not stop a running Blender VM; it keeps billing until `colab-blender stop`.

## Repository Map

- `src-tauri/` — Tauri v2 Rust backend (Colab CLI orchestration, watchdog, multi-account management, embedded OpenAI/Anthropic API server, MCP server, updater, system tray).
  - `src-tauri/src/lib.rs` — App bootstrap, single-instance lock, Linux/KDE desktop icon integration (`ensure_linux_desktop_integration`), tray setup, and Tauri command registration.
  - `src-tauri/src/tray.rs` — System tray numeric badge renderer (live active machine count), dynamic tooltip/menu, and compact `#/tray-detail` resource window.
  - `src-tauri/src/machines.rs` — Active Colab runtime discovery (`colab sessions`), external unassign helper, and live GPU/CPU/RAM/Disk probing.
  - `src-tauri/src/watchdog.rs` — Background polling for service health, CU usage, and session ingestion.
  - `src-tauri/src/blender_gateway.rs` — Blender `/blender/v1/*` gateway routes (CORS-free, key-guarded proxy to the VM worker) and the `pre_stop` flush/rescue hook. Its tests live in `blender_gateway_tests.rs` (`#[path]`-included).
  - `src-tauri/src/blender_cli.rs` — `colab-dashboard blender ...` / `colab-blender` CLI (dispatched from `main.rs` before the GUI and `--mcp`; never calls `AppConfig::load()`). Help text, exit codes and `docs/blender.md` + `skills/colab-blender/SKILL.md` must change together.
  - `src-tauri/src/skills.rs` — Agent skill (`skills/colab-blender/SKILL.md`) and CLI shortcut installer.
  - `src-tauri/packaging/colab-blender.sh` — `/usr/bin/colab-blender` launcher shipped in the `.deb` (`bundle.linux.deb.files` in `tauri.conf.json`).
- `ui/` — React + TypeScript + Vite frontend (`bun` preferred; `npm` supported).
  - `ui/src/main.tsx` — Entrypoint routing `#/tray-detail` to `TrayDetailView` and default to `App`.
  - `ui/src/components/TrayDetailView.tsx` — Compact tray resource monitor window.
  - `ui/src/components/MachinesPage.tsx` — Full machines & credit usage page.
- `colab-workers/` — Remote GPU worker servers (Qwen VL, FLUX, Turkish TTS, headless Blender in `blender_server.py`).
- `skills/` — Agent skills embedded in the binary (`skills/colab-blender/SKILL.md`, `metadata.version` bumped when the text changes).
- `docs/` — Extra documentation (`backend-config.md`, `frontend-onboarding.md`, `blender.md`).
- `scripts/` — Setup, Linux/Windows build scripts, and helper tooling (`gui-pids.sh` lists desktop-app pids only, `tia.py` / `test-tia.sh` select impacted tests, `release-checksums.sh` writes update sidecars).
- `CHANGELOG.md` — Release notes per version, in English and Turkish.
- `e2e/` — End-to-end test suite.

## Testing & Verification

Before committing or cutting a release, run the suites and verify the frontend build:
```bash
cd src-tauri && cargo test && cargo clippy --all-targets -- -D warnings
cd ../ui && bun run lint && bun run test -- --run && bun run build
cd .. && e2e/.venv/bin/python -B -m pytest -p no:cacheprovider colab-workers/tests -q
```
- Do not run `cargo fmt` over the crate: the sources are not rustfmt-clean, so it rewrites dozens of unrelated files.
- `ui/src/tour/tutorialSha.ts` must match the tour steps (`bun run tour:sha --check`); it changes whenever tour text changes.

## Linux / KDE Plasma Icon & Tray Integration

- On Linux Wayland/KDE Plasma, taskbar and Alt+Tab icons are matched via `.desktop` files and `KSycoca`.
- `ensure_linux_desktop_integration()` in `src-tauri/src/lib.rs` writes `32x32`, `128x128`, `256x256`, and `512x512` PNGs as both `colab-dashboard.png` and `io.github.colab-dashboard.png` under `~/.local/share/icons/hicolor/`, writes `colab-dashboard.desktop` and `io.github.colab-dashboard.desktop` using an absolute `Icon=` path, and refreshes `gtk-update-icon-cache`, `update-desktop-database`, and `kbuildsycoca6` before creating the GTK window.
- Keep all window/tray icons synced with `src-tauri/icons/`.

## Release Policy (Not Every Task Requires a Release)

- **Normal development, bug fixes, refactors, and documentation updates do NOT require a GitHub Release or version bump.** Commit directly to `main` and rely on `./run.sh` for local `--features custom-protocol` builds.
- Only cut a new release (`vX.Y.Z` git tag + GitHub Release) when the user explicitly requests a release or a milestone release bundle is ready.
- Never push `v*` tags automatically as part of routine coding tasks.

## Version Bump & Release Checklist

When releasing a new version `vX.Y.Z`, update the version string in all of these files:
1. `src-tauri/Cargo.toml` (`version`)
2. `src-tauri/Cargo.lock` (updated automatically by `cargo test` / `cargo build`)
3. `src-tauri/tauri.conf.json` (`version`)
4. `ui/package.json` (`version`)
5. `ui/src/api/extras.ts` (mock `current_version`, `latest_version` and `release_name` in `checkForUpdates`)
6. `ui/src/api/blender.ts` (`MOCK_APP_VERSION`)
7. `ui/src/components/settings/UpdatesSection.tsx` (fallback version display)
8. `CHANGELOG.md` (turn the "not yet tagged" heading of the entry into the release date)

Then check that nothing was missed. With the old version in the pattern (here `0.2.5`) this must print nothing:
```bash
git grep -n "0\.2\.5" -- ':!src-tauri/src/updater.rs' ':!src-tauri/src/skills.rs' ':!*.lock' ':!CHANGELOG.md' ':!AGENTS.md' ':!ui/src/App.test.tsx' ':!ui/src/components/BlenderCard.test.tsx' ':!scripts/tests'
```
The version numbers in the tests of `src-tauri/src/updater.rs` and `src-tauri/src/skills.rs`, in `ui/src/App.test.tsx`, `ui/src/components/BlenderCard.test.tsx` and in `scripts/tests/` are fixtures and stay as they are. Bump `metadata.version` in `skills/colab-blender/SKILL.md` only when the skill text changes; it is independent of the app version.
