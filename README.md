# Colab Dashboard

[![Release](https://img.shields.io/github/v/release/mbilalbenli/colab-dashboard?style=flat-square)](https://github.com/mbilalbenli/colab-dashboard/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)
[![Stack](https://img.shields.io/badge/Tauri%20v2-Rust%20%7C%20Axum%20%7C%20React%2019-7c3aed?style=flat-square)](#architecture)
[![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20Windows-10b981?style=flat-square)](#pre-built-installers-github-releases)

**Turn Google Colab GPUs (`T4`, `L4`, `A100`, `H100`, `G4`) into a local OpenAI- & Anthropic-compatible AI gateway and MCP server — managed from one native desktop app.**

Colab Dashboard is an open-source desktop application built with **Tauri v2, Rust, Axum, and React** that eliminates the friction of managing remote Colab notebooks by hand. Instead of juggling browser tabs, manual SSH tunnels, and runaway Compute Unit (CU) bills, Colab Dashboard runs your GPU workers behind a single configurable local port (`:8765`) with auto-wake on incoming API requests, per-service idle shutdown, live hardware telemetry, CU spend guardrails, Google Drive model weight caching, and a built-in Model Context Protocol (MCP) server.

---

## Why Colab Dashboard?

- **Use Colab GPUs with your favorite developer tools:** Point **Claude Code** at `/anthropic` or **Codex CLI / OpenAI SDKs / Open WebUI** at `/openai/v1` (with `/v1` compatibility) on a single local port protected by optional API key authentication.
- **Zero-babysitting cost control:** Incoming requests wake sleeping GPU VMs automatically (`Auto-Wake`), while a background watchdog stops idle runtimes after your configured timeout or when daily/session CU limits are reached.
- **Full visibility across all Colab runtimes:** Monitor and stop every active VM on your Google account — including external browser notebooks and standalone CLI sessions — with live GPU/VRAM/temperature/power/RAM/disk metrics and 24h / 7d / 30d CU history charts.
- **Agent-ready out of the box:** Expose 10 built-in MCP tools over HTTP (`:8766/mcp`) or stdio (`colab-dashboard --mcp`) with live audit logs and optional manual approval mode.

---

## Model access

Open **Settings → Model access**. Choose any step directly or work through the setup in order.

1. **Google Drive** lets you enable the model cache, choose its folder and check the connection. The dashboard reuses a verified mount on the selected runtime. If Google asks for access, open the link and approve in your browser. The dashboard resumes when it detects approval. If it keeps waiting, choose **Confirm Drive Authorized** after approving.
2. **Hugging Face** links to token creation. Skip this step for ungated public models. For gated models, request access or accept the license on the model page and enter a read token from the same account. If you use a fine-grained token, grant it read access to the model or enable **Read access to contents of all public gated repos you can access** in [Hugging Face token settings](https://huggingface.co/settings/tokens).
3. **Review** summarizes your choices without revealing secrets. Choose **Edit** to revisit either step or **Save settings** to apply your changes.

The page header also offers **Save** for quick changes. Both save actions apply pending settings across all tabs.

To browse models or manage cached weights while Colab is offline, select **Connect Google Drive** in the Google Drive step. Approve access in the browser, even if you signed in with an earlier version. The desktop calls the Google Drive API directly. Open **Drive Cache** in the sidebar to check storage, inspect individual files or move a verified model cache to the trash. [Desktop sign-in and runtime approval](docs/backend-config.md#google-drive-access) are separate.

## Screenshots

### Dashboard — Active GPU Services & Live Hardware Telemetry
![Colab Dashboard — Active GPU Services](docs/screenshots/dashboard.png)

<table>
  <tr>
    <td width="50%">
      <strong>Machines &amp; Credits</strong><br/>
      <img src="docs/screenshots/machines-credits.png" alt="Machines and Credits" />
    </td>
    <td width="50%">
      <strong>Dual API Router (OpenAI &amp; Anthropic)</strong><br/>
      <img src="docs/screenshots/router.png" alt="Dual API Router" />
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Built-in MCP Server &amp; Audit Log</strong><br/>
      <img src="docs/screenshots/mcp.png" alt="MCP Server" />
    </td>
    <td width="50%">
      <strong>Multi-Thread Chat &amp; Vision Playground</strong><br/>
      <img src="docs/screenshots/chat.png" alt="Chat and Vision Playground" />
    </td>
  </tr>
</table>

<details>
<summary>Settings — Model access and Google Drive</summary>
<br/>
<img src="docs/screenshots/settings.png" alt="Model access settings with Google Drive cache and connection details" />
</details>

Screenshots show the browser preview with sample data.

---

## What It Runs

The app manages four independent Colab GPU workers over SSH tunnels:

1. **Multimodal Chat & Vision (`qwen_vl`)** — `/openai/v1/chat/completions`, `/v1/chat/completions`, and `/anthropic/v1/messages` support SSE streaming, tool calls, and base64 or URL image inputs. The default is `Qwen/Qwen3.8-27B` on A100.
2. **Image Generation (`flux`)** — `/openai/v1/images/generations` and `/v1/images/generations` support 4-bit NF4 and per-request Hugging Face LoRAs. The default is `unsloth/Krea-2-Turbo` on A100.
3. **Text to Speech (`tts_tr`)** — `/openai/v1/audio/speech` and `/v1/audio/speech` with WAV/MP3 output and zero-shot voice cloning on Chatterbox Multilingual, Coqui XTTS-v2, and F5-TTS Turkish, plus Meta MMS-TTS and Piper ONNX.
4. **Headless Blender GPU Pipeline (`blender`)** — a persistent `bpy` session on a Colab GPU, driven by the `colab-dashboard blender` / `colab-blender` CLI and an installable agent skill (Claude Code, Codex, Antigravity). Run Python, preview, render with Cycles (OPTIX/CUDA), export `glb`/`obj`/`fbx`/`stl`/`blend`, and batch-render frames to Google Drive. Defaults to Blender 5.2 LTS on L4 (T4 fallback), with 4.5 LTS as backup. It has its own API key and is not exposed through the OpenAI/Anthropic routes. See [docs/blender.md](docs/blender.md).

Worker Python dependencies are installed on the Colab VM from the per-service files in `colab-workers/requirements/` (exact `==` pins for packages Colab does not ship, version ranges for the preinstalled torch stack, which is never reinstalled).

Model weights can be cached in Google Drive via `HF_HOME` and `TTS_HOME`, and you can add Hugging Face repositories from **Models**.

---

## Key Capabilities

### Dual OpenAI & Anthropic Router, Multi-Chat, MCP & Diagnostics
- **Concurrent multi-chat** in the Chat & Vision playground saves threads to disk (`list_chats`, `create_chat`, `save_chat`, `rename_chat`, `delete_chat`) and keeps background streams running when you switch threads or views.
- **Single-port dual router** (`api_port`, default `8765`) with local API key authentication (`Authorization: Bearer <key>` or `x-api-key: <key>`), ready for Codex / OpenAI SDKs (`/openai/v1`) and Claude Code (`/anthropic`).
- **Built-in Model Context Protocol (MCP) server** exposed over a configurable HTTP port (`POST http://127.0.0.1:8766/mcp` by default, hot-rebindable live from `MCP` or `Settings`, or shared with `api_port`) and stdio (`colab-dashboard --mcp`, optional `--port <PORT>` / `--url <URL>`) with 10 tools for VM lifecycle, model management, chat/vision, image generation, Turkish TTS, and run history. The `MCP` page displays live calls, optional manual approval mode (`require_approval`), and copyable `mcp_config.json` snippets.
- **First-run guidance:** The dashboard shows a setup checklist (Colab CLI, Colab account, recommended Drive cache) with progress and a copyable CLI install command. Once setup is usable it also offers the dashboard tour. Each view (`dashboard`, `chat`, `flux`, `tts`, `mcp`, `logs`, `settings`) has a short spotlight tour that opens on first visit; completion is stored in `config.json`. Replay any tour, the setup checklist, reset all tours or turn off all tips from the `?` menu in the top bar or from **Settings** (which shows "N of 7 page tours seen"). See [docs/frontend-onboarding.md](docs/frontend-onboarding.md).
- **Stable error codes:** Tauri commands reject with `{ "code": "...", "message": "..." }`; the UI maps the code to a localized (TR/EN) message and falls back to the English text for unknown codes. OS notifications and MCP activity text are localized and redacted the same way. Codes are append-only; see [docs/backend-config.md](docs/backend-config.md#error-codes).
- **Request correlation:** Gateway requests carry an `x-request-id` (the client's value if valid, otherwise a generated `req-xxxxxxxx`) that is forwarded to the workers and appears in worker and gateway logs.
- **Redacted diagnostics export:** The `Logs & Diagnostics` page filters live worker and CLI output by service, level, or search query, and exports `.log`, `.json`, or GitHub Issue Markdown reports. Before export, `hf_token`, `api_key`, Bearer tokens, `hf_*` tokens, OAuth codes, and OS home paths are automatically redacted.

### Blender GPU Pipeline (`blender`)

<p align="center"><img src="docs/screenshots/blender.png" alt="Blender service card with GPU, render device, Blender version, Drive and scene badges (sample data)" width="398" /></p>

- **CLI:** `colab-dashboard blender <command>` (or the `colab-blender` shortcut) with `status`, `start`, `stop`, `restore`, `exec`, `preview`, `render`, `export`, `scene`, `reset`, `save`, `open`, `push`, `pull`, `ls`, `batch`, `job`, `cancel` and `flush`. `colab-blender --help` lists them; `colab-blender <command> --help` explains one.
- **Agent skill:** the Blender card's **Install / Update Skill** button installs `colab-blender` for Claude Code, Codex, Antigravity or a custom skills folder; it covers the modeling loop, Blender 5.2/4.5 safe Python and Drive batch recipes.
- **Safety:** a dedicated Blender API key (`COLAB_BLENDER_API_KEY` or a 0600 key file; never a command-line flag), CORS-free loopback-only gateway routes, a per-launch worker token, and a stop-time rescue copy of unsaved scenes. `exec` runs as root on the VM with your whole Drive mounted, so only run code you trust.
- **Validation:** run end to end on a real Colab **T4** with Cycles on OptiX (Blender 5.2.5). The default GPU, **L4, has not been validated on a live VM yet** because none was available during the run; the app fell back to T4 as designed.
- Details, every option and limit: [docs/blender.md](docs/blender.md). Changes per release: [CHANGELOG.md](CHANGELOG.md).

#### CLI quick start

The desktop app must be running and signed in to a Colab account. The CLI talks to it on `127.0.0.1` and finds the Blender key on its own.

```bash
colab-blender start                      # boot the VM (L4, falls back to T4); first boot takes a few minutes
colab-blender status --json
colab-blender reset --empty
colab-blender exec --file model.py       # Python in a persistent bpy session
colab-blender preview -o preview.png --res 768x768 --samples 32
colab-blender render -o final.png --res 1920x1080 --samples 128
colab-blender export -o model.glb        # glb, obj.zip, fbx, stl or blend
colab-blender stop                       # the VM bills compute units until you stop it
```

With Drive mounted, `save drive:project/scene.blend` writes the scene to the mount and `batch --blend drive:project/scene.blend --out drive:project/frames --frames 1-60,70` renders frames straight to Drive.

`colab-blender` is the same program as `colab-dashboard blender`. The `.deb` package installs it as `/usr/bin/colab-blender`; for the AppImage, Windows and source builds click **Install CLI Shortcut** on the Blender card (Linux: `~/.local/bin/colab-blender`, which must be on your `PATH`).

#### Agent skill

On the Blender card click **Install / Update Skill** and pick the tools: Claude Code (`~/.claude/skills/colab-blender/`), Codex (`~/.agents/skills/colab-blender/`), Antigravity (`~/.gemini/config/skills/colab-blender/`) or the full path of another skills folder. Symlinked or externally managed copies are never overwritten, and a locally edited copy is backed up before an explicit overwrite.

#### Exit codes

| Code | Meaning | Code | Meaning |
| --- | --- | --- | --- |
| 0 | Success | 6 | Service not ready, or a start was refused |
| 1 | Job failed | 7 | Drive missing or Drive I/O error |
| 2 | Usage error | 8 | VM or job lost |
| 3 | Auth or config error | 75 | Still running; reconnect with `job <id>` |
| 4 | Server-side timeout | 130 | Cancelled with Ctrl+C |
| 5 | App not reachable | | |

#### Google Drive for Blender

Check `colab-blender status --json` for `drive_mounted` before using `drive:` paths. Blender uses the [Colab runtime mount](docs/blender.md#google-drive). Desktop Drive authorization stays on your computer.

### Machines & Credits
- Lists **every** Colab runtime assigned to the active account via `colab sessions`, including ones opened outside the app (browser notebooks, plain `colab new`, other devices). Each machine is tagged `Dashboard`, `CLI`, or `External`.
- **Live load sampling** (enabled by default while the page is open): every 20 s each machine is sampled via a separate, temporary Jupyter kernel (never the notebook's own kernel) for GPU utilization, VRAM, temperature, power draw, CPU %, RAM, disk, and VM uptime; the temporary kernel is shut down immediately afterward.
- **Safe remote stop:** Stop any machine after confirmation — service VMs use the standard stop path, named CLI sessions use `colab stop`, and external runtimes are unassigned via the `colab` CLI's own Python environment (supporting multi-account setups).
- The system tray opens the dashboard for confirmation before **Stop all VMs** or **Quit**. Stopping dashboard-managed VMs interrupts running jobs. Quitting closes local connections and can leave remote VMs consuming credits. Cancel either prompt to keep working.
- **CU usage history:** Every usage refresh is thinned (≤ 1 sample / 5 min unless changed) and stored per account in `<config>/colab-dashboard/usage_history/<account>.jsonl` (35-day retention). Displays balance, current burn rate, spend in range, projected time to empty, balance line chart, per-period spend bar chart (24 h hourly, 7 d per 6 h, 30 d daily), and table view. Balance increases are counted as top-ups rather than negative spend. The daily CU window (used by `daily_cu_limit` and shown as "Daily") resets at **local midnight**, not UTC.
- Tauri commands: `list_machines`, `stop_machine`, `probe_machine_load`, `get_usage_history`; event: `machines-updated`.

---

## Architecture

```mermaid
flowchart LR
    Client["OpenAI / Anthropic Client (Codex / Claude Code / WebUI / curl)"] -->|HTTP :8765 (/openai/v1 & /anthropic)| Gateway["Colab Dashboard (Rust Tauri v2 + Axum)"]
    Agent["MCP Client (IDE / AI Agent)"] -->|HTTP :8766/mcp or stdio| Gateway
    Gateway -->|SSH Tunnel :18001| Qwen["Colab VM 1 (qwen_vl_server.py)"]
    Gateway -->|SSH Tunnel :18002| Flux["Colab VM 2 (flux_server.py)"]
    Gateway -->|SSH Tunnel :18003| TTS["Colab VM 3 (tts_turkish_server.py)"]
    Gateway -->|SSH Tunnel :18004| Blender["Colab VM 4 (blender_server.py)"]
    BlenderCLI["colab-blender CLI / agent skill"] -->|HTTP :8765 /blender/v1 + Blender key| Gateway
    Gateway -->|Desktop OAuth| Drive["Google Drive API v3"]
    Gateway -.->|15s Watchdog & CU Limit| CLI["google-colab-cli"]
```

---

## Verified Model Catalog (`colab-workers/models_catalog.json`)

In **Models**, choose a service, then filter by source or search by name or path.
**Add Model** starts with that service and source. Hugging Face accepts a repository
ID. Google Drive lets you browse My Drive with your desktop authorization.
Editing a saved model opens its details. Changing the location requires a new file check.

For Hugging Face, the wizard can accept safe weights alongside unrelated scripts. The
loader downloads only allowed model files and refuses models that need custom code.
The wizard shows the declared architecture when available. Only a live run can confirm
compatibility. For a model with 510 GB of weights, no supported single GPU fits, so the
wizard blocks progression to Details and prevents saving.

For **Text to Speech**, filter by language to see dedicated voices first. MMS and Piper
load different weights per language. For example, selecting German resolves MMS to
`facebook/mms-tts-deu`. A multilingual engine such as XTTS uses the same weights across
languages. Set the language of an added VITS or Piper checkpoint in Details, or leave
it unspecified. Selecting a model from a filtered list carries its language into the
studio for this session.


| Service | Model ID | Hugging Face repo | Rec. GPU | VRAM | Notes |
| --- | --- | --- | --- | --- | --- |
| `qwen_vl` | `qwen38-27b` *(Default)* | `Qwen/Qwen3.8-27B` | A100 | 20 GB | Official Qwen3.8 27B VLM (original alignment) |
| `qwen_vl` | `qwen3-vl-32b-instruct` | `Qwen/Qwen3-VL-32B-Instruct` | A100 | 24 GB | Official 32B VLM |
| `qwen_vl` | `qwen36-35b-a3b` | `Qwen/Qwen3.6-35B-A3B` | H100 | 70 GB | Official 35B MoE, multimodal |
| `qwen_vl` | `gemma-4-12b-it` | `google/gemma-4-12B-it` | L4 | 10 GB | Official Gemma 4 12B |
| `qwen_vl` | `qwen3-vl-8b-instruct` | `Qwen/Qwen3-VL-8B-Instruct` | L4 | 18 GB | Official 8B VLM |
| `qwen_vl` | `gemma-4-e4b-it` | `google/gemma-4-E4B-it` | T4 | 6 GB | Official Gemma 4 E4B |
| `qwen_vl` | `qwen3-vl-4b-instruct` | `Qwen/Qwen3-VL-4B-Instruct` | T4 | 6 GB | Official 4B VLM |
| `qwen_vl` | `bilge-9b-base` | `BILGEM-AI/Bilge-9B-base` | L4 | 18 GB | TÜBİTAK BİLGEM Turkish 9B **base** model (not chat-tuned; ChatML prompt). Gated: HF token + Bilge Community License |
| `qwen_vl` | `bilge-gemma3-27b-translate` | `BILGEM-AI/Bilge-gemma3-27b-translate` | A100 | 20 GB | TÜBİTAK BİLGEM TR↔EN translation (Gemma 3 27B, accepts images). Gated: HF token + Bilge and Gemma terms |
| `flux` | `z-image-turbo` | `Tongyi-MAI/Z-Image-Turbo` | L4 | 16 GB | Fast 8-step Apache-2.0 photorealistic generator |
| `flux` | `flux-2-dev-bnb-4bit` | `diffusers/FLUX.2-dev-bnb-4bit` | A100 | 24 GB | Pre-quantized 4-bit FLUX.2-dev (ungated) |
| `flux` | `flux-2-klein-4b` | `black-forest-labs/FLUX.2-klein-4B` | T4 | 13 GB | Lightweight 4-step FLUX.2 model |
| `flux` | `flux-1-dev-bnb-4bit` | `diffusers/FLUX.1-dev-bnb-4bit` | T4 | 12 GB | Legacy 4-bit NF4 FLUX.1-dev T4 fallback |
| `flux` | `krea-2-turbo-standard` *(Default)* | `unsloth/Krea-2-Turbo` | A100 | 34 GB | Krea 2 Turbo as released |
| `flux` | `krea-2-turbo-bnb-4bit-standard` | `OzzyGT/Krea_2_Turbo_bnb_nf4` | L4 | 12 GB | 4-bit Krea 2 Turbo |
| `tts_tr` | `chatterbox-multilingual-tr` | `ResembleAI/chatterbox` | T4 | 4 GB | MIT, 23 languages (`tr` default) + voice clone |
| `tts_tr` | `coqui-xtts-v2-tr` *(Default)* | `coqui/XTTS-v2` | T4 | 4 GB | 17 languages (`tr` default) + 6s reference voice clone |
| `tts_tr` | `kokoro-82m` | `hexgrad/Kokoro-82M` | T4 | 2 GB | Apache-2.0, fast 82M neural TTS (7 languages/locales: `en`, `en-gb`, `es`, `fr`, `hi`, `it`, `pt`) |
| `tts_tr` | `qwen3-tts-1.7b` | `Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice` | T4 | 6 GB | Apache-2.0, 10 languages + 9 preset speakers |
| `tts_tr` | `f5-tts-v1-base` | `SWivid/F5-TTS` | T4 | 4 GB | English & Chinese flow-matching F5-TTS + voice clone |
| `tts_tr` | `f5-tts-turkish` | `marduk-ra/F5-TTS-Turkish` | T4 | 4 GB | Turkish fine-tuned F5-TTS + voice clone |
| `tts_tr` | `mms-tts-tur` | `facebook/mms-tts-tur` | T4 | 1 GB | Meta VITS across 28 verified `facebook/mms-tts-*` languages (`tr` default) |
| `tts_tr` | `piper-tr-dfki` | `rhasspy/piper-voices` | T4 | 1 GB | ONNX neural voices across 29 languages (default: `tr_TR-dfki-medium`) |
| `blender` | `blender-5.2-lts` *(Default)* | `blender/5.2.5` (a Blender build from download.blender.org, not a Hugging Face repo) | L4 | 8 GB | Blender 5.2.5 LTS, Cycles on OptiX/CUDA |
| `blender` | `blender-4.5-lts` | `blender/4.5.17` (same) | T4 | 6 GB | Blender 4.5.17 LTS backup build |

If A100 or H100 capacity runs out, the L4 fallback for the default chat and image models uses `gemma-4-12b-it` and `krea-2-turbo-bnb-4bit-standard`, respectively. BİLGE requests stay in the BİLGE family.

> [!WARNING]
> **Before publishing a Bilge demo**, review the [model-specific terms](https://bilge.gov.tr/license). On December 14, 2026, [@uzay_eth reported](https://x.com/uzay_eth/status/2132410519105724616) that TÜBİTAK’s lawyers asked them to take down their Bilge chat demo. This report concerns one demo and does not establish a general ban.
>
> Public services and model distributions must prominently display [Built with Bilge](https://bilge.gov.tr/license) in the model card, documentation, or About page. Start derived model names with your own distinctive name or organization and avoid implying TÜBİTAK or BİLGEM endorsement. Bilge Translate also requires compliance with the [Gemma Terms of Use](https://ai.google.dev/gemma/terms).

> [!WARNING]
> **Bilge ile hazırladığınız bir demoyu yayımlamadan önce** [modele özgü koşulları](https://bilge.gov.tr/license) inceleyin. [@uzay_eth, 14 Aralık 2026’da](https://x.com/uzay_eth/status/2132410519105724616) TÜBİTAK avukatlarının kendisinden Bilge sohbet demosunu kaldırmasını istediğini bildirdi. Bu tekil bildirim, genel bir yasak olduğu anlamına gelmez.
>
> Herkese açık hizmetlerde ve model dağıtımlarında [Built with Bilge](https://bilge.gov.tr/license) ibaresine model kartında, belgelerde veya Hakkında sayfasında görünür biçimde yer verin. Türetilmiş model adlarını kendinize veya kuruluşunuza özgü bir adla başlatın. TÜBİTAK veya BİLGEM’in onayını aldığınız izlenimini vermeyin. Bilge Translate için ayrıca [Gemma Kullanım Koşulları](https://ai.google.dev/gemma/terms) geçerlidir.

### Local catalog

When running from source, you can add models to `colab-workers/models_catalog.local.json`.
Use a JSON array with the same fields as [the built-in catalog](colab-workers/models_catalog.json)
and give each model a unique ID. Git ignores this file. Its entries are loaded locally
and are never embedded in the application binary.

---

## Quickstart

### Pre-built Installers (GitHub Releases)

Download pre-built installers from [GitHub Releases](https://github.com/mbilalbenli/colab-dashboard/releases) (built automatically by [`.github/workflows/release.yml`](.github/workflows/release.yml) on `v*` tags and `workflow_dispatch`):
- **Linux:** `.AppImage` and `.deb`
- **Windows:** `.exe` (NSIS) and `.msi`

### Linux and macOS (Build from Source)

```bash
# 1. Check dependencies, install uv/google-colab-cli if missing, and build release binary
./scripts/setup.sh
colab auth login

# 2. Launch the desktop app (runs setup automatically if needed; pass --rebuild to force, --no-splash to disable the splash)
./run.sh

# Optional: build distributable .AppImage and .deb bundles
./scripts/build-linux.sh
```

`scripts/setup.sh` verifies Linux Tauri v2 system libraries (printing Ubuntu, Arch, and Fedora install commands if missing), installs Rust, `uv`, `google-colab-cli`, and `bun`/`npm` when absent, builds `ui/dist`, and compiles `src-tauri/target/release/colab-dashboard` with `--features custom-protocol`.

On Linux desktops, `./run.sh` shows a lightweight startup splash (PyGObject GTK3 when available, falling back to `zenity`, `kdialog`, or console/notifications with no mandatory dependencies) that tracks rebuild progress phases and closes automatically when the main window is ready on X11 or Wayland (or immediately on failure). When the installed build is already up to date and running, `./run.sh` skips the splash and focuses the existing window directly via the single-instance socket. Set `--no-splash` or `COLAB_DASHBOARD_NO_SPLASH=1` to disable the splash.

### Windows (Build from Source)

```powershell
# 1. Check Rust, MSVC/WebView2, Bun/npm, colab/WSL2 and build release .exe
powershell -ExecutionPolicy Bypass -File scripts\setup.ps1

# 2. Launch the desktop app (double-click run.bat or run in terminal; supports --rebuild)
run.bat

# Optional: build distributable .exe (NSIS) and .msi installers
powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1

# Optional: build a single-file portable .exe with the fixed-version WebView2 runtime embedded
powershell -ExecutionPolicy Bypass -File scripts\build-portable.ps1

# Verify first-run extraction, cache reuse and a hidden launch in an isolated data directory
powershell -ExecutionPolicy Bypass -File scripts\verify-portable.ps1
```

#### Portable Windows EXE (embedded WebView2)

`scripts\build-portable.ps1` builds the frontend, compiles the release binary with
`cargo build --release --features custom-protocol`, downloads the WebView2 Fixed Version Runtime
pinned in [`packaging/webview2-runtime.json`](packaging/webview2-runtime.json), verifies its
SHA-256 and assembles a single `.exe` (launcher + embedded app + embedded runtime CAB) under
`src-tauri\target\portable\`. The build stops immediately if the runtime hash does not match the
manifest; pass `-RuntimeCab <path>` to use a locally cached CAB (its hash is still verified).

On first launch the launcher verifies the embedded payload hashes, extracts the app and runtime
into `%LOCALAPPDATA%\colab-dashboard\webview2\<version>-<sha8>` (protected by an exclusive lock
and a `webview2.lock` marker), sets `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` to the bundled runtime
and starts the app. Later launches reuse the cache without extracting again, so the portable EXE
works offline and without administrator rights or a system-wide WebView2 install.

To bump the bundled runtime, update `version`, `url`, `size` and `sha256` in
`packaging/webview2-runtime.json` together. `scripts\verify-portable.ps1` accepts `-ExePath`,
`-SkipHiddenLaunch` and `-KeepCache`; it runs the launcher's `--portable-preflight` twice against
an isolated `LOCALAPPDATA`/`APPDATA`, asserting a miss then a cache hit with an unchanged lock
file, and optionally starts the app hidden and tears down only that process tree.

> The portable EXE could not be built or run on a non-Windows machine while developing this
> change; `verify-portable.ps1` is the manual check to run on a clean Windows machine without a
> system WebView2 runtime.

**Optional notebook connector (no WSL/CLI required):** set `backend` to `connector` and follow [docs/connector.md](docs/connector.md). First-version scope is single-account service start/stop, files and logs, with Google ID token verification on the desktop.

**Windows & WSL2 note:** `google-colab-cli` targets Linux and macOS. If no native `colab` binary is on `PATH`, Colab Dashboard automatically falls back to `wsl colab` (converting Windows paths to `/mnt/<drive>/...` and forwarding SSH tunnels through WSL). Install and sign in once inside WSL2:

```powershell
wsl bash -lc "pip install google-colab-cli && colab auth login"
```

### Development Mode

Open two terminals at the repository root. Start Vite in the first and leave it running. Tauri expects this project's UI on port `5173`.

```bash
cd ui
bun install
bun run dev
```

Open [the browser preview](http://127.0.0.1:5173) to explore the dashboard with sample data. For the desktop app, run the Tauri v2 CLI in the second terminal.

```bash
cd src-tauri
cargo tauri dev
```

If the Cargo subcommand is unavailable, run `bunx @tauri-apps/cli@2 dev` from `src-tauri`. The desktop window should show the dashboard without the browser preview badge.

If another app uses port `5173`, choose a free port in both terminals to avoid loading the wrong UI. For example, run `bun run dev --port 54173` in `ui` and `cargo tauri dev --config '{"build":{"devUrl":"http://127.0.0.1:54173"}}'` in `src-tauri`.

Run these checks from the repository root before committing.

```bash
cd src-tauri && cargo test && cargo clippy --all-targets -- -D warnings
cd ../ui && bun run test -- --run && bun run lint && bun run build   # lint = ESLint (flat config)
cd ../e2e && uv run --frozen pytest                                  # needs a release build with --features custom-protocol
cd .. && e2e/.venv/bin/python -B -m pytest -p no:cacheprovider colab-workers/tests -q   # worker tests, after the e2e venv exists
```

`src-tauri/target` grows quickly during active work because cargo keeps every past build of this project's own crates. `scripts/prune-target.sh [--dry-run]` removes the stale copies (older than `PRUNE_DAYS`, default 3, always keeping the `PRUNE_KEEP` newest, default 20) and leaves dependency builds alone.

### Configuration and environment overrides

Settings live in `<config dir>/colab-dashboard/config.json`. Optional environment overrides (watchdog tick, upstream timeouts, OAuth/update endpoints, notifications, log format) are validated at startup; an invalid value is logged once as `config.env_invalid` and the default is used. If a newer config has values an older build cannot parse, the parsable settings are kept and a verbatim copy is saved as `config.json.unreadable.<ms>`. All variables, rollback behaviour and the updater rules are in [docs/backend-config.md](docs/backend-config.md).

### Updates

The in-app updater downloads only from GitHub hosts and installs an update only after its SHA-256 checksum verifies (`<asset>.sha256` / `SHA256SUMS`, or GitHub's asset digest for unsigned builds). If no checksum is available it refuses the update and the UI says so; install manually from Releases. Builds with `COLAB_DASHBOARD_UPDATE_PUBKEY` additionally require an Ed25519-signed checksum file. Release assets get their sidecars from `scripts/release-checksums.sh`. Details: [docs/backend-config.md](docs/backend-config.md#updater-verification-releases-checksums-signing).

---

## OpenAI & Anthropic Router API Examples

Default local gateway endpoints (on configurable `api_port`, default `8765`):

- **OpenAI-compatible router** (Codex / OpenAI SDKs): `http://127.0.0.1:8765/openai/v1` (with `/v1` backwards-compatible alias)
- **Anthropic-compatible router** (Claude Code): `http://127.0.0.1:8765/anthropic` (`POST /anthropic/v1/messages`)

Include `-H "Authorization: Bearer <your-key>"` or `-H "x-api-key: <your-key>"` when local API key authentication is enabled in Settings. Service boot and model-load status is exposed at `GET http://127.0.0.1:8765/openai/v1/services/status`.

### Chat & Vision (`qwen_vl`)

```bash
curl http://127.0.0.1:8765/openai/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer <your-key>" \
  -d '{
    "model": "qwen38-27b",
    "messages": [
      {"role": "user", "content": "Introduce yourself in one sentence."}
    ],
    "stream": false
  }'
```

### Anthropic Messages API / Claude Code (`qwen_vl`)

```bash
curl http://127.0.0.1:8765/anthropic/v1/messages \
  -H "Content-Type: application/json" \
  -H "x-api-key: <your-key>" \
  -H "anthropic-version: 2023-06-01" \
  -d '{
    "model": "qwen38-27b",
    "max_tokens": 512,
    "messages": [
      {"role": "user", "content": "Explain Tauri v2 in one sentence."}
    ]
  }'
```

### Image Generation (`flux`)

```bash
curl http://127.0.0.1:8765/openai/v1/images/generations \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer <your-key>" \
  -d '{
    "model": "krea-2-turbo-standard",
    "prompt": "Night street in Istanbul with neon reflections in rain, 35mm photography",
    "size": "1024x1024",
    "steps": 8,
    "seed": 42
  }'
```

### Multilingual TTS (`tts_tr`)

```bash
curl http://127.0.0.1:8765/openai/v1/audio/speech \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer <your-key>" \
  -d '{
    "model": "chatterbox-multilingual-tr",
    "language": "tr",
    "input": "Merhaba, Colab Dashboard üzerinden çok dilli ses sentezliyorum.",
    "response_format": "wav"
  }' --output output_tr.wav
```

### Python OpenAI SDK

```python
from openai import OpenAI

client = OpenAI(base_url="http://127.0.0.1:8765/openai/v1", api_key="<your-key>")
resp = client.chat.completions.create(
    model="qwen38-27b",
    messages=[{"role": "user", "content": "Explain Tauri v2 in one sentence."}],
)
print(resp.choices[0].message.content)
```

---

## Testing (Test Impact Analysis)

To avoid re-running every Rust, frontend, worker, and E2E suite on small edits, use the Test Impact Analysis (TIA) runner (`scripts/test-tia.sh` / `scripts/tia.py`):

```bash
# Run only tests impacted by uncommitted git changes (diff vs HEAD + untracked files)
./scripts/test-tia.sh

# Preview selected commands without executing them
./scripts/test-tia.sh --dry-run

# Diff against a specific git ref or branch
./scripts/test-tia.sh --base main

# Target explicit files (works with or without a .git directory)
./scripts/test-tia.sh --files src-tauri/src/anthropic.rs ui/src/components/TopBar.tsx

# Fast inner loop skipping E2E tests (impacted E2E specs are still reported in --dry-run / --json)
./scripts/test-tia.sh --skip-e2e

# Force the full test suite or emit machine-readable JSON
./scripts/test-tia.sh --all
./scripts/test-tia.sh --dry-run --json
```

### Flags & Mapping Behavior

- `--dry-run`: Print selected commands and exit `0` without running tests.
- `--all`: Force the full test suite (`cargo test`, `colab-workers/tests`, `scripts/tests/test_tia.py`, `tsc --noEmit`, `tour:sha --check`, `vitest run`, and `e2e/tests`).
- `--base <ref>`: Compare working tree changes against `<ref>` plus untracked files.
- `--files <paths...>`: Override git discovery with explicit repository-relative paths.
- `--json`: Output structured JSON containing `mode`, `reason`, `changed_files`, `impacted_e2e_files`, and planned `commands`.
- `--skip-e2e`: Skip executing E2E `pytest` commands while keeping unit/integration checks active.
- `--no-full-suite`: Keep the selection targeted even for shared build/test infrastructure edits.
- Receipts: a command that passed is recorded with the SHA-256 of its inputs in `.tia-receipts/<scope>.json` and skipped while those inputs are unchanged (`RECEIPT HIT -> SKIP` in `--dry-run`). `--no-receipt` reruns everything selected, `--show-receipts` lists them, `--clean-receipts` deletes them, and `--scope local|remote|auto` picks the receipt file and diff base.

Mapping rules:
- **Rust (`src-tauri/src/*.rs`)**: Runs targeted `cargo test --manifest-path src-tauri/Cargo.toml -- <filters...>` (mapping `anthropic.rs` to `api::tests` and expanding transitive dependents; falls back to full `cargo test` when 5+ modules or `lib.rs`/`main.rs` change).
- **Frontend (`ui/src/**`)**: Runs `bunx tsc --noEmit`, `bunx vitest related <paths...> --run`, and `bun run tour:sha --check` when `ui/src/tour/` or `ui/scripts/compute-tour-sha.mjs` changes.
- **Blender pipeline**: `blender_gateway.rs` runs `blender_gateway::tests`, `api::tests` and `colab::tests`; `blender_cli.rs` runs `blender_cli::tests` and the `blender_cli_bin` integration test; `skills.rs` runs `skills::tests`; `colab-workers/blender_server.py` runs `test_blender_server.py` and `test_blender_real_cpu.py`.
- **Colab workers (`colab-workers/**`)**: Runs targeted `pytest` with `-B -p no:cacheprovider` (and maps `models_catalog.json` to `test_qwen_vl_server.py`, Rust `config::tests`, and catalog/hygiene E2E specs).
- **E2E (`e2e/tests/**`)**: Selects impacted Tier 1/Tier 2 feature suites for changed backend/UI/worker modules (rebuild `ui/dist` and `src-tauri` release binary before running E2E against Rust/UI changes).
- **Fallbacks**: Edits to shared build/test infrastructure (`Cargo.toml`, `ui/package.json`, `e2e/conftest.py`, `e2e/harness/**`, `e2e/shims/**`, `scripts/tia.py`) or running without `.git` (and without `--files`) fall back to the full suite; docs-only changes (`*.md` outside `e2e/`) exit `0` with no code tests. `skills/colab-blender/SKILL.md` is not a doc in this sense: it is embedded in the binary, so it runs the `skills::tests` Rust tests.

---

## License

MIT License, see [LICENSE](LICENSE). Individual Hugging Face model weights remain subject to their respective model licenses.
