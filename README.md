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

1. **Google Drive** lets you enable the model cache, choose its folder and check the connection. If Google requests permission, open the link, grant access and confirm in the dashboard. Expand **Advanced OAuth settings** only if you need to manage a permanent login or supply your own Google client.
2. **Hugging Face** links to token creation. Skip this step for public models. For gated models, enter a read token and accept the license on the model page with the same Hugging Face account.
3. **Review** summarizes your choices without revealing secrets. Choose **Edit** to revisit either step or **Save settings** to apply your changes.

The page header also offers **Save** for quick changes. Both save actions apply pending settings across all tabs.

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
<summary>More screenshots (Settings, Idle Timeouts, Retry, Drive Cache &amp; own Google OAuth client)</summary>
<br/>
<img src="docs/screenshots/settings.png" alt="Settings" />
</details>

Screenshots show the browser preview with sample data.

---

## What It Runs

The app manages four independent Colab GPU workers over SSH tunnels:

1. **Uncensored Multimodal Chat & Vision (`qwen_vl`)** — `/openai/v1/chat/completions`, `/v1/chat/completions`, and `/anthropic/v1/messages` with SSE streaming, tool calling, and base64/URL image inputs. Defaults to the official `Qwen/Qwen3.8-27B` on A100 (uncensored fine-tunes such as `huihui-ai/Huihui-Qwen3.8-27B-abliterated` are opt-in), with Gemma-4 and Qwen3-VL options for L4/T4.
2. **Uncensored Image Generation (`flux`)** — `/openai/v1/images/generations` and `/v1/images/generations` with safety checker disabled, 4-bit NF4 support, automatic default LoRA, and per-request Hugging Face LoRA loading. Defaults to `unsloth/Krea-2-Turbo` as released on A100 (the `Quiho/Krea2_TextFusion_Refusal-Reduction_LoRA_v1.0_lora` variant is opt-in), alongside `chatrlabs/Qwen-Image-2.1-Uncensored-Omni-Quantized`, `shauray/FLUX-UNCENSORED-merged`, `unsloth/Krea-2-Raw`, `OzzyGT/Krea_2_Turbo_bnb_nf4`, `MOSS-Image-SFT`, `Z-Image-Turbo`, `FLUX.2-dev-bnb-4bit`, `Chroma1-HD`, `FLUX.2-klein-4B`, and `FLUX.1-dev-bnb-4bit`.
3. **Text to Speech (`tts_tr`)** — `/openai/v1/audio/speech` and `/v1/audio/speech` with WAV/MP3 output and zero-shot voice cloning on Chatterbox Multilingual, Coqui XTTS-v2, and F5-TTS Turkish, plus Meta MMS-TTS and Piper ONNX.
4. **Headless Blender GPU Pipeline (`blender`)** — a persistent `bpy` session on a Colab GPU, driven by the `colab-dashboard blender` / `colab-blender` CLI and an installable agent skill (Claude Code, Codex, Antigravity). Run Python, preview, render with Cycles (OPTIX/CUDA), export `glb`/`obj`/`fbx`/`stl`/`blend`, and batch-render frames to Google Drive. Defaults to Blender 5.2 LTS on L4 (T4 fallback), with 4.5 LTS as backup. It has its own API key and is not exposed through the OpenAI/Anthropic routes. See [docs/blender.md](docs/blender.md).

Worker Python dependencies are installed on the Colab VM from the per-service files in `colab-workers/requirements/` (exact `==` pins for packages Colab does not ship, version ranges for the preinstalled torch stack, which is never reinstalled).

Model weights can be cached in Google Drive via `HF_HOME` and `TTS_HOME`, and custom Hugging Face repositories can be added directly from **Settings**.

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

With Drive connected, `save drive:project/scene.blend` keeps the scene and `batch --blend drive:project/scene.blend --out drive:project/frames --frames 1-60,70` renders frames straight to Drive.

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

#### Google Drive and your own OAuth client

> **Currently off by default.** Since 2026-12-12 Colab removes a runtime within seconds after rclone
> connects to Google Drive from it, so the saved login is not used on the VM and `drive:` paths exit 7.
> `drive_rclone_on_vm: true` in `config.json` turns it back on (see `docs/backend-config.md`).

For Blender's permanent Drive login, open **Settings → Model access → Google Drive** and expand **Advanced OAuth settings**. Leave both client fields blank to use the shared client. See [Google OAuth setup](docs/blender.md#using-your-own-google-oauth-client).

### Machines & Credits
- Lists **every** Colab runtime assigned to the active account via `colab sessions`, including ones opened outside the app (browser notebooks, plain `colab new`, other devices). Each machine is tagged `Dashboard`, `CLI`, or `External`.
- **Live load sampling** (enabled by default while the page is open): every 20 s each machine is sampled via a separate, temporary Jupyter kernel (never the notebook's own kernel) for GPU utilization, VRAM, temperature, power draw, CPU %, RAM, disk, and VM uptime; the temporary kernel is shut down immediately afterward.
- **Safe remote stop:** Stop any machine after confirmation — service VMs use the standard stop path, named CLI sessions use `colab stop`, and external runtimes are unassigned via the `colab` CLI's own Python environment (supporting multi-account setups).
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
    Gateway -.->|15s Watchdog & CU Limit| CLI["google-colab-cli"]
```

---

## Verified Model Catalog (`colab-workers/models_catalog.json`)

In **Models**, choose a service, then filter by source or search by name or path.
**Add Model** starts with that service and source. Hugging Face accepts a repository
ID. Google Drive lets you browse My Drive with the configured local rclone account.
Editing a saved model opens its details. Changing the location requires a new file check.

For **Text to Speech**, filter by language to see dedicated voices first. MMS and Piper
load different weights per language. For example, selecting German resolves MMS to
`facebook/mms-tts-deu`. A multilingual engine such as XTTS uses the same weights across
languages. Set the language of an added VITS or Piper checkpoint in Details, or leave
it unspecified. Selecting a model from a filtered list carries its language into the
studio for this session.


| Service | Model ID | Hugging Face repo | Rec. GPU | VRAM | Notes |
| --- | --- | --- | --- | --- | --- |
| `qwen_vl` | `huihui-qwen38-27b-abliterated` | `huihui-ai/Huihui-Qwen3.8-27B-abliterated` | A100 | 20 GB | Quality-first abliterated 27B VLM (4-bit A100 / BF16 H100) |
| `qwen_vl` | `qwen38-27b-heretic-ara` | `trohrbaugh/Qwen3.8-27B-heretic-ara` | A100 | 20 GB | Heretic-ARA adaptive refusal-ablated 27B VLM |
| `qwen_vl` | `huihui-qwen3-vl-32b-abliterated` | `huihui-ai/Huihui-Qwen3-VL-32B-Instruct-abliterated` | A100 | 24 GB | High-capacity 32B uncensored VLM |
| `qwen_vl` | `qwen36-35b-a3b-text-abliterated` | `Bahushruth/Qwen3.6-35B-A3B-abliterated-v4` | H100 | 70 GB | Uncensored 35B MoE text-only reasoning LLM |
| `qwen_vl` | `gemma-4-12b-it-uncensored` | `TrevorJS/gemma-4-12B-it-uncensored` | L4 | 10 GB | Fast uncensored 12B multimodal Gemma 4 |
| `qwen_vl` | `huihui-qwen3-vl-8b-abliterated` | `huihui-ai/Huihui-Qwen3-VL-8B-Instruct-abliterated` | L4 | 18 GB | Balanced 8B uncensored VLM for L4/T4 |
| `qwen_vl` | `gemma-4-e4b-ultra-uncensored` | `llmfan46/gemma-4-E4B-it-ultra-uncensored-heretic` | T4 | 6 GB | Lightweight uncensored Gemma 4 E4B VLM |
| `qwen_vl` | `huihui-qwen3-vl-4b-abliterated` | `huihui-ai/Huihui-Qwen3-VL-4B-Instruct-abliterated` | T4 | 6 GB | Ultra-fast 4B uncensored VLM for T4 |
| `qwen_vl` | `qwen38-27b` *(Default)* | `Qwen/Qwen3.8-27B` | A100 | 20 GB | Official Qwen3.8 27B VLM (original alignment) |
| `qwen_vl` | `qwen3-vl-32b-instruct` | `Qwen/Qwen3-VL-32B-Instruct` | A100 | 24 GB | Official 32B VLM |
| `qwen_vl` | `qwen36-35b-a3b` | `Qwen/Qwen3.6-35B-A3B` | H100 | 70 GB | Official 35B MoE, multimodal |
| `qwen_vl` | `gemma-4-12b-it` | `google/gemma-4-12B-it` | L4 | 10 GB | Official Gemma 4 12B |
| `qwen_vl` | `qwen3-vl-8b-instruct` | `Qwen/Qwen3-VL-8B-Instruct` | L4 | 18 GB | Official 8B VLM |
| `qwen_vl` | `gemma-4-e4b-it` | `google/gemma-4-E4B-it` | T4 | 6 GB | Official Gemma 4 E4B |
| `qwen_vl` | `qwen3-vl-4b-instruct` | `Qwen/Qwen3-VL-4B-Instruct` | T4 | 6 GB | Official 4B VLM |
| `qwen_vl` | `bilge-9b-base` | `BILGEM-AI/Bilge-9B-base` | L4 | 18 GB | TÜBİTAK BİLGEM Turkish 9B **base** model (not chat-tuned; ChatML prompt). Gated: HF token + Bilge Community License |
| `qwen_vl` | `bilge-gemma3-27b-translate` | `BILGEM-AI/Bilge-gemma3-27b-translate` | A100 | 20 GB | TÜBİTAK BİLGEM TR↔EN translation (Gemma 3 27B, accepts images). Gated: HF token + Bilge and Gemma terms |
| `flux` | `krea-2-turbo-uncensored` | `unsloth/Krea-2-Turbo` | A100 | 34 GB | 8-step Krea 2 + `Quiho/Krea2_TextFusion_Refusal-Reduction_LoRA_v1.0_lora` |
| `flux` | `krea-2-turbo-bnb-4bit` | `OzzyGT/Krea_2_Turbo_bnb_nf4` | L4 | 12 GB | 4-bit NF4 Krea-2-Turbo + TextFusion refusal LoRA |
| `flux` | `moss-image-sft` | `OpenMOSS-Team/MOSS-Image-SFT` | L4 | 16 GB | Apache-2.0 native out-of-the-box uncensored model |
| `flux` | `z-image-turbo` | `Tongyi-MAI/Z-Image-Turbo` | L4 | 16 GB | Fast 8-step Apache-2.0 photorealistic generator |
| `flux` | `flux-2-dev-bnb-4bit` | `diffusers/FLUX.2-dev-bnb-4bit` | A100 | 24 GB | Pre-quantized 4-bit FLUX.2-dev (ungated) |
| `flux` | `chroma1-hd` | `lodestones/Chroma1-HD` | A100 | 28 GB | Fully uncensored Apache-2.0 FLUX-family + negative prompt |
| `flux` | `qwen-image-21-uncensored-omni` | `chatrlabs/Qwen-Image-2.1-Uncensored-Omni-Quantized` | A100 | 34 GB | Uncensored Qwen-Image 2.1 Omni merge (step 90k) + `Qwen/Qwen-Image-2.1` base; T2I & reference editing (`true_cfg_scale=5.0`, BF16 on A100/H100, auto FP8/NF4 on L4/T4) |
| `flux` | `flux-1-dev-uncensored-merged` | `shauray/FLUX-UNCENSORED-merged` | A100 | 34 GB | Full-precision 12B FLUX.1-dev with uncensored LoRA merged into transformer (MIT, ungated; auto 4-bit NF4 on <28 GB GPUs) |
| `flux` | `krea-2-raw-uncensored` | `unsloth/Krea-2-Raw` | A100 | 36 GB | Undistilled 28-step Krea 2 Raw flagship (35.7 GB BF16) + `Quiho/Krea2_TextFusion_Refusal-Reduction_LoRA_v1.0_lora` |
| `flux` | `flux-2-klein-4b` | `black-forest-labs/FLUX.2-klein-4B` | T4 | 13 GB | Lightweight 4-step FLUX.2 model |
| `flux` | `flux-1-dev-bnb-4bit` | `diffusers/FLUX.1-dev-bnb-4bit` | T4 | 12 GB | Legacy 4-bit NF4 FLUX.1-dev T4 fallback |
| `flux` | `krea-2-turbo-standard` *(Default)* | `unsloth/Krea-2-Turbo` | A100 | 34 GB | Krea 2 Turbo as released, no refusal-reduction LoRA |
| `flux` | `krea-2-turbo-bnb-4bit-standard` | `OzzyGT/Krea_2_Turbo_bnb_nf4` | L4 | 12 GB | 4-bit Krea 2 Turbo, no refusal-reduction LoRA |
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

Each chat and image entry carries an `uncensored` flag (the app shows **Uncensored** or **Official** next to the model). When an A100/H100 model has no capacity, the automatic L4 fallback keeps the flag: official models fall back to `gemma-4-12b-it` / `krea-2-turbo-bnb-4bit-standard`, uncensored ones to their uncensored counterparts, and BİLGE models never fall back to another family. Work built with BİLGE must carry the "Built with Bilge" attribution required by its license.

### Model Selection Rationale

Catalog defaults were selected using community benchmarks and ablation/censorship reports across `r/LocalLLaMA`, `r/StableDiffusion`, `r/comfyui`, and `abliterlitics.dev`:

- **Chat & Vision (`qwen_vl`)**: `huihui-ai/Huihui-Qwen3.8-27B-abliterated` (alongside `trohrbaugh/Qwen3.8-27B-heretic-ara` and `Huihui-Qwen3-VL-32B-Instruct-abliterated`) delivers substantially stronger multi-turn instruction adherence, tool-calling accuracy, and vision reasoning than older Qwen2.5-VL 7B checkpoints while maintaining low refusal rates on A100/H100 GPUs. For L4 and T4 tiers, `TrevorJS/gemma-4-12B-it-uncensored`, `huihui-ai/Huihui-Qwen3-VL-8B-Instruct-abliterated`, `llmfan46/gemma-4-E4B-it-ultra-uncensored-heretic`, and `huihui-ai/Huihui-Qwen3-VL-4B-Instruct-abliterated` preserve lightweight uncensored multimodal capability.
- **Image Generation (`flux`)**: `unsloth/Krea-2-Turbo` paired with `Quiho/Krea2_TextFusion_Refusal-Reduction_LoRA_v1.0_lora` (and `OzzyGT/Krea_2_Turbo_bnb_nf4` for L4/T4) provides 8-step photorealistic output with native `Krea2Pipeline` support in `diffusers>=0.43.0` and zero gating. For larger explicitly uncensored A100/H100 models, the catalog adds `chatrlabs/Qwen-Image-2.1-Uncensored-Omni-Quantized` (step-90k rank-128 uncensored Omni transformer paired with `Qwen/Qwen-Image-2.1` via native `QwenImage21Pipeline` + `QwenImage21Transformer2DModel`, supporting both text-to-image and reference-image editing with automatic BF16/FP8/NF4 subfolder selection), `shauray/FLUX-UNCENSORED-merged` (ungated MIT 12B full-precision `FluxPipeline` merge, 33.9 GB BF16 with automatic 4-bit NF4 on <28 GB GPUs), and `unsloth/Krea-2-Raw` (35.7 GB undistilled 28-step Krea 2 flagship paired with the TextFusion Refusal-Reduction LoRA). The catalog retains `OpenMOSS-Team/MOSS-Image-SFT`, `Tongyi-MAI/Z-Image-Turbo`, `diffusers/FLUX.2-dev-bnb-4bit`, `lodestones/Chroma1-HD`, `black-forest-labs/FLUX.2-klein-4B`, and `diffusers/FLUX.1-dev-bnb-4bit`.
- **Evaluated & Rejected Image Candidates**:
  - `MiniMaxAI/MiniMax-H3-Image`: Although open-weights (`gated=False`), its active BF16 weight footprint is ~135 GB (33.1B DiT + 66.7 GB external `MiniMaxAI/MiniMax-H3` text encoder + VAE) and `MiniMaxH3ImagePipeline` is absent from PyPI `diffusers 0.43.0`.
  - `FLUX.1-Krea-dev`: Superseded by `Krea-2-Turbo`; community testing confirms its base checkpoint is heavily sanitized and harder to fine-tune compared to Krea 2 + TextFusion Refusal-Reduction LoRA.
  - `darknight9121/FLUX.2-klein-base-9B-bucket-uncensored`: Public HF LFS metadata shows its Diffusers `transformer/` shards are byte-identical to upstream `black-forest-labs/FLUX.2-klein-base-9B` and its model card is copied verbatim without documenting any uncensored changes.
  - `kpsss34/FHDR_Uncensored`: Gated (`gated=auto`, requiring a user HF token and license acceptance) and bundles 43 GB of duplicate ComfyUI single-files alongside Diffusers weights; ungated `shauray/FLUX-UNCENSORED-merged` provides a cleaner MIT-licensed 12B `FluxPipeline` alternative.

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
```

**Windows & WSL2 note:** `google-colab-cli` targets Linux and macOS. If no native `colab` binary is on `PATH`, Colab Dashboard automatically falls back to `wsl colab` (converting Windows paths to `/mnt/<drive>/...` and forwarding SSH tunnels through WSL). Install and sign in once inside WSL2:

```powershell
wsl bash -lc "pip install google-colab-cli && colab auth login"
```

### Development Mode

```bash
cd ui && bun install && cd ..   # or: npm install
cd src-tauri && cargo tauri dev
```

Checks before committing:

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
    "model": "huihui-qwen38-27b-abliterated",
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
    "model": "huihui-qwen38-27b-abliterated",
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
    "model": "krea-2-turbo-uncensored",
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
    model="huihui-qwen38-27b-abliterated",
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
