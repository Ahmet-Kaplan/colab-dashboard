# Blender GPU pipeline

Colab Dashboard can run a persistent, headless Blender (`bpy`) session on a Colab GPU VM and
let you or an AI coding agent drive it from the terminal. The scene lives in a long-running
Blender process on the VM; you send Python, ask for previews and renders, and export models.

- Service id: `blender` (aliases `3d`, `bpy`). Colab session name `colabdash-blender`, local tunnel port `18004`.
- Builds: Blender 5.2 LTS (default, `blender-5.2-lts`, 5.2.5) and Blender 4.5 LTS (backup, `blender-4.5-lts`, 4.5.17). Downloads are pinned by size and SHA-256.
- Default GPU: L4, falling back to T4. A100 and H100 are used only when requested (`start --gpu A100`).
- Render engine: Cycles (OPTIX, then CUDA, then CPU). EEVEE is not supported in this release.
- Operations: `exec`, `preview`, `render`, `export` (`glb`, `obj.zip`, `fbx`, `stl`, `blend`), `scene`, `reset`, `save`, `open`, `batch`, file transfer and Drive flush.

## Validation status

- Validated on a real Colab VM on 2026-12-11: Blender 5.2.5 on a **Tesla T4** with Cycles on
  **OPTIX**. The run covered start, `exec`, `preview`, `render`, `export` (`glb`, `obj.zip`),
  `save drive:` and `flush`, a 24-frame `batch` to Drive with resume, Ctrl+C cancel, `stop` with
  a rescue copy, re-attach after an app restart, `restore latest`, a 500 MB `pull`, and the
  skill and CLI shortcut installers.
- **L4 (the default GPU) has not been validated on a live VM yet**: no L4 was available during
  the run, so the app fell back to T4 as designed. A100, H100 and G4 have not been run live
  either, and neither has the Blender 4.5 LTS backup build through the full pipeline.
- The live run was on Linux. The Windows build of the CLI and the installers has not been run
  against a live VM.

## Quick start

1. Start the Colab Dashboard app and sign in to a Colab account as usual.
2. Start the service from the dashboard card, or from the CLI:

   ```bash
   colab-dashboard blender start          # or: colab-blender start
   colab-dashboard blender status --json
   ```

3. Model and preview:

   ```bash
   colab-dashboard blender reset --empty
   colab-dashboard blender exec --file model.py
   colab-dashboard blender preview -o preview.png
   colab-dashboard blender export -o model.glb
   ```

4. Stop the VM when done (it keeps billing compute units until you do):

   ```bash
   colab-dashboard blender stop
   ```

Closing the app does not stop the VM. A later `start` re-attaches to a live VM that runs the
same worker script (new worker token, same scene); otherwise the worker restarts and loads the
last autosave.

## Installing the CLI shortcut and the agent skill

From the Blender service card in the app:

- **Install CLI Shortcut** installs `colab-blender` (a tiny launcher for `colab-dashboard blender`).
  The `.deb` package already ships it as `/usr/bin/colab-blender`, so there the card offers no
  separate shortcut. On Linux it goes to `~/.local/bin/colab-blender`; on Windows to a `colab-blender.cmd` under
  the user's local programs folder. Nothing is added to PATH automatically. The launcher records
  the app version that wrote it: after an app update the card offers **Update CLI Shortcut**,
  and **Repair CLI Shortcut** when it points at an app that moved or no longer exists.
- **Install / Update Skill** installs `skills/colab-blender/SKILL.md` for Claude Code
  (`~/.claude/skills/colab-blender/`), Codex (`~/.agents/skills/colab-blender/`),
  Antigravity (`~/.gemini/config/skills/colab-blender/`) or a custom folder. For a custom
  folder enter the full path of an existing skills folder; the skill goes into `colab-blender/`
  inside it, the dialog shows the file it will write and the folder is remembered. Symlinked or
  externally managed targets are never overwritten, and locally edited copies are backed up
  before an explicit overwrite.

The skill teaches an agent the status/start/stop lifecycle, the modeling loop (reset, exec,
preview, inspect, fix), Blender 5.2 and 4.5 safe Python patterns, Drive batch recipes and the
exit codes below.

## Authentication

Blender has its own API key, separate from the OpenAI/Anthropic `api_key`, because it grants
code execution on the VM.

- The app creates `blender_api_key` (mode 0600) in its config directory on first start. It is
  not part of `config.json`, so exporting or resetting config does not touch it.
- The CLI resolves the key from, in order: `COLAB_BLENDER_API_KEY`, `--api-key-file <path>`
  (must not be group/world readable on Unix), then the app's `blender_api_key` file. The file
  key is only sent to loopback `http://127.0.0.1`, `localhost` or `[::1]` URLs.
- There is no `--api-key` flag, so the key never appears in the process list.
- The gateway routes (`/blender/v1/*`) have no CORS, reject browser requests (any `Origin`) and
  non-loopback `Host` headers, and require exactly one `Authorization: Bearer <key>`.
- Between the app and the VM a random per-launch worker token is used. It is delivered by
  file upload, never in a command line or an environment variable, and is rotated on re-attach.

Connection: the CLI uses `--url` or `COLAB_DASHBOARD_URL`; otherwise `http://127.0.0.1:<api_port>`
(default 8765) read from the app config without modifying it.

## Commands

| Command | Purpose |
| --- | --- |
| `status [--json]` | Service state, GPU, Blender version, Drive and dirty-scene flags. |
| `start [--gpu T4\|L4\|A100\|H100\|G4] [--no-wait] [--wait SECS]` | Boot (or re-attach to) the VM and wait until it is ready (up to 20 minutes by default, then exit 75). Prints the real GPU and `restored_from`. |
| `stop [--force]` | Flush Drive, rescue an unsaved scene to the local machine, then stop. With unsaved changes a terminal asks first; `--force` does not ask (the rescue copy is still taken). |
| `restore [latest\|<name>]` | Upload a local rescue copy and open it. |
| `exec (<code> \| --file p \| -) [--args json]` | Run Python in the persistent session (`-` reads stdin). `ARGS` in, `RESULT` out as JSON on stdout; `print()` output and tracebacks on stderr. |
| `preview -o out.png [--res WxH] [--samples N]` | Fast low-sample preview. |
| `render -o out.png [--res] [--samples] [--frame] [--pre-file p] [--engine cycles]` | Full render. |
| `export -o model.(glb\|obj.zip\|fbx\|stl\|blend) [--selected]` | Export the scene. |
| `scene [--json]`, `reset [--empty]`, `save <name\|drive:rel>`, `open <name\|drive:rel>` | Scene operations. |
| `push <local> [remote]` | Upload a file into the VM workspace (64 MiB limit; never to Drive). |
| `pull <remote> <local> [--root workspace\|outputs\|drive]` | Download a file and verify its checksum. |
| `ls [prefix] [--root workspace\|outputs\|drive] [--json]` | List files (default root: workspace). |
| `batch --blend drive:.. --out drive:.. --frames 1-60,70 [--samples] [--res] [--trust-blend-scripts]` | Render frames straight to Drive. |
| `job <id> [-o out] [--wait N]`, `cancel <id>` | Follow a job to its end (and save its output), or cancel it. |
| `flush` | Force and verify the Drive upload. |

Global options, valid with every command:

| Option | Meaning |
| --- | --- |
| `--json` | One JSON document on stdout. |
| `--wait SECS` | How long to follow a job (default 100 s) or a start (default 1200 s) before exit 75. The job or boot keeps running. |
| `--timeout SECS` | Server-side limit for the job; when it is reached the job ends and the CLI exits 4. |
| `--url URL` | Gateway address (default: the app on `127.0.0.1`). |
| `--api-key-file F` | Key file with mode 0600. |
| `--verbose` | Show the HTTP requests (the key is never printed). |
| `--version` | Print the version. |

The job's own stdout and stderr go to the CLI's stderr. Ctrl+C cancels the active job.

Path forms differ by command: `save`, `open` and `batch` take a workspace name or a `drive:`
path. `push`, `pull` and `ls` take a plain path inside a root; for Drive that is `--root drive`
with a path relative to MyDrive, for example `pull renders/frame_0001.png f.png --root drive`.
A `drive:` prefix on those three commands is refused (exit 2) with the right form.

`colab-blender --help` lists every command; `colab-blender <command> --help` (or
`colab-blender help <command>`) explains one. `colab-blender --version` prints the app version
the launcher runs. Progress lines (boot stages, frames) are one line each on stderr; in a
terminal they are shortened to its width, in a pipe they are never cut. Error messages end with
the next step to take.

### Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Job failed (bpy/script error, `frames_missing`), job cancelled from another client, `stop` failed (`stop_failed`) or was declined at the prompt |
| 2 | Usage error (bad argument, a remote file that does not exist; 400, 404, 413, 422) |
| 3 | Auth or config error (401/403, no key, key file with a non-loopback URL) |
| 4 | Server-side timeout (job `timed_out`, see `--timeout`) |
| 5 | Gateway unreachable (app is not running) |
| 6 | Service not ready (not running, starting, loading or job queue full; retryable), or `start failed: ...` when a start is refused or its boot fails (not retryable as is) |
| 7 | Drive missing or Drive I/O error (412, `drive_io_error`, `drive_sync_timeout`) |
| 8 | VM or job lost (`instance_id` changed, job 404, `lost`): run `start`, then `restore latest` if needed |
| 75 | Job, `start` or `stop` still running (`--wait` exceeded): reconnect with `job <id>`, or check `status` |
| 130 | Cancelled with Ctrl+C |

## Google Drive

`drive:` paths refer to `MyDrive` on the VM. Drive is mounted silently only when the app already
holds a saved rclone login for Drive (set `services.blender.mount_drive` to `false` to disable
mounting, `true` to require it). Without that login Blender still works, but `drive:` commands
return exit 7.

Since 2026-12-12 this mount is off by default: Colab removes a runtime within seconds after
rclone connects to Google Drive from it. Until `drive_rclone_on_vm` is set to `true` in
`config.json` (`docs/backend-config.md`), Blender boots without Drive and `drive:` paths exit 7.

- The whole Drive is mounted read-write. A script run with `exec` (root on the VM) can read and
  write any file there. Do not run untrusted code.
- `save drive:` is not durable until upload is verified. `flush` (also run by `stop`) compares
  checksums with rclone. When the notebook Drive client is used, sync is reported as
  `unverified` and the scene stays dirty, so `stop` always takes a rescue copy.
- `push` writes into the VM workspace, which is lost when the VM stops. To put a local `.blend`
  on Drive: `push scene.blend`, `open scene.blend` (this replaces the current scene), then
  `save drive:<path>.blend`.
- Batch renders write `frame_####.png` into the output folder and resume on rerun. Frame lists use the `1-60,70` style (not `1..60`); at most 10000 frames per job, with a warning above 5000.
- Embedded `.blend` scripts do not run unless `--trust-blend-scripts` is given.

### Using your own Google OAuth client

By default the saved Drive login is made with rclone's shared Google OAuth client. rclone is
retiring that client during 2026, and it shares one request quota among all rclone users. To be
independent of it, give the app your own client:

1. In [Google Cloud Console](https://console.cloud.google.com/) create (or pick) a project and
   enable the **Google Drive API**.
2. Configure the OAuth consent screen (user type "External" for a personal account). Publish
   the app ("In production"): while it is in "Testing", Google expires the login after 7 days,
   and only listed test users can sign in. You do not need Google's verification for your own
   use; the sign-in page shows an "unverified app" warning that you can continue past.
3. Create credentials > OAuth client ID > application type **Desktop app**.
4. Open **Settings → Model access → Google Drive** and expand **Advanced OAuth settings**. Enter the client ID and client secret, then select **Save**.
5. If replacing an existing login, select **Remove permanent authorization** in the same section.
   Then select **Connect Permanent Drive** on the dashboard. The **Google Drive** step handles
   the model cache and browser authorization.

Leaving both fields empty keeps the default (shared client). The same values can be set as
`drive_client_id` and `drive_client_secret` in the config file.

The secret is stored in the app's `config.json` and in the saved rclone login (both readable
only by your user), and, like the Drive token itself, it is copied to the Colab VM that mounts
your Drive. It is passed to rclone through the environment, not the command line, and it is
redacted from logs, diagnostics exports and the MCP `colab://status` resource.

## Stopping safely and rescue copies

Before a stop (user, idle timeout, guardrail, kill-all) the app flushes Drive and, if the scene
changed since the last verified Drive save, downloads the autosave to
`<app cache>/blender-rescue/<timestamp>.blend` (plus a `.deps.json` list of external files).
A non-interactive `stop` warns and stops after the rescue. A VM that is stuck in an error state or
orphaned is stopped automatically after the idle period, with the same rescue. Use
`restore latest` to load the newest rescue copy into a new session.

Desktop notifications (when enabled) say what happened: a rescue copy was saved or could not be
saved, an idle VM was stopped, a VM stuck in an error state was stopped (or could not be stopped
and may still be billing). When only the Blender worker is restarted on a VM that keeps running,
the rescue notification says so instead of announcing a stop.

## Limits and known constraints

- Cycles only; no EEVEE, no `gltf` (use `glb`).
- Uploads are limited to 64 MiB through the CLI; use Drive for large assets.
- A `.blend` saved with 5.2 may not open fully in 4.5.
- A100 and H100 compile Cycles kernels at first use, which can take several minutes.
- Downgrading to an older app version drops the `blender` entry from `config.json`.
- On Windows the CLI works through pipes (agents); in an interactive console the output can mix with the prompt.

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| Exit 5 | Start the Colab Dashboard app. |
| Exit 3 | Set `COLAB_BLENDER_API_KEY`, or run the app once so `blender_api_key` exists. |
| Exit 6 right after `start` | Boot is still running (first boot downloads Blender); wait and check `status`. |
| "Blender GPU mismatch" (exit 6) | A session with another GPU is still running and was left untouched. Keep it (`start` without `--gpu`), or switch: `stop` (takes a rescue copy of unsaved work), `start --gpu X`, `restore latest`. The CLI prints these steps. |
| "Google Drive is not mounted" (exit 7) | Check the [Drive mount policy](#google-drive) and the saved login in **Advanced OAuth settings** under **Settings → Model access → Google Drive**. Use `push` and `pull` for local files when Drive is unavailable. |
| Connect Drive fails with `invalid_client`, `deleted_client` or "access blocked" | The OAuth client is wrong or no longer exists. Set up [your own Google OAuth client](#using-your-own-google-oauth-client), then remove the permanent authorization and connect again. |
| Exit 8 | VM was lost or replaced: `start`, then `restore latest`. |

See also: [backend-config.md](backend-config.md) for configuration and error codes, and
`skills/colab-blender/SKILL.md` for the agent-facing guide.
