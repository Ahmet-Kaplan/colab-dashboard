# Video generation worker (CDX-8)

`colab-workers/video_server.py` is an asynchronous text-to-video worker for the dashboard's
`/openai/v1/videos` API. The desktop router (`src-tauri/src/video.rs`) owns the user-facing job
ledger (`kind = "video"`), submits work to the worker, mirrors status/progress into the ledger and
streams the finished MP4 back from `/v1/videos/{id}/content`.

## Configuration

Set `config.video_worker_url` in `config.json` to the worker base URL (for example
`http://127.0.0.1:8010` behind an SSH tunnel). Leaving it unset disables the API with
`503 video_worker_not_configured`.

Run the worker on the VM:

```bash
python3 video_server.py --host 127.0.0.1 --port 8010
```

## Frame alignment

The requested duration decides the frame count:
`frames = max(1, round(duration_seconds * fps))` and the real duration is `frames / fps`.
Both `duration_seconds` (requested) and `actual_duration_seconds` (real) are recorded in the job
and returned by `GET /openai/v1/videos/{id}`.

## Modes

- **Stub/test mode**: `COLAB_VIDEO_TEST_MODE=1` produces a tiny MP4-looking stub without a GPU or
  model. Progress is printed as `[COLAB_PROGRESS]` JSON lines and `step n/m` lines. Used for
  development and smoke tests (`TestClient` / fake HTTP worker tests).
- **Real mode**: loads a diffusers text-to-video pipeline (`model` / `COLAB_VIDEO_MODEL`) and
  exports frames with `diffusers.utils.export_to_video`. This GPU path is implemented but **has
  not been verified on a real GPU in this repository**; run it separately and record the model,
  VRAM and timing before relying on it.

## Worker HTTP contract

| Method | Path | Behaviour |
| --- | --- | --- |
| `POST` | `/v1/videos` | Accepts `{id?, model, prompt, duration_seconds, actual_duration_seconds, fps, frames, width, height, steps, seed}`; returns `{id, status, stage, progress, frames, fps, actual_duration_seconds, …}` |
| `GET` | `/v1/videos/{id}` | Returns `{id, status, stage, progress, error?}` with status `queued \| running \| succeeded \| failed \| cancelled` |
| `DELETE` | `/v1/videos/{id}` | Requests cancellation and returns the job |
| `GET` | `/v1/videos/{id}/content` | Returns the MP4 (`video/mp4`) once `status == "succeeded"`, otherwise 409 |
| `GET` | `/health` | `{status: "ok", service: "video", test_mode}` |
