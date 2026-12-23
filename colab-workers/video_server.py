"""Asynchronous text-to-video worker for Colab Dashboard (CDX-8).

The dashboard's local router (`src-tauri/src/video.rs`) submits jobs to this worker, polls
`GET /v1/videos/{id}` and streams `GET /v1/videos/{id}/content` back to the client.

Frame alignment: the caller's requested duration decides the frame count
(`frames = round(duration_seconds * fps)`), and the real duration is `frames / fps`; both are
recorded on the job.

Modes
-----
* `COLAB_VIDEO_TEST_MODE=1` — no GPU/model needed: writes a tiny MP4-looking stub and reports
  staged progress. Used by development and the repository tests.
* Default — real generation through a diffusers text-to-video pipeline
  (`COLAB_VIDEO_MODEL` / request `model`), exported with `diffusers.utils.export_to_video`.
  **This GPU path has not been verified on a real GPU in this repository** (see docs/video.md).
"""

from __future__ import annotations

import argparse
import json
import logging
import os
import tempfile
import threading
import time
import uuid
from typing import Any, Dict, Optional

import uvicorn
from fastapi import FastAPI, Request
from fastapi.responses import FileResponse, JSONResponse

logging.basicConfig(level=logging.INFO, format="%(asctime)s [video_server] %(levelname)s %(message)s")
logger = logging.getLogger("video_server")

app = FastAPI(title="Colab Dashboard — Video Worker", version="1.0.0")

_JOBS: Dict[str, Dict[str, Any]] = {}
_CANCELS: Dict[str, threading.Event] = {}
_LOCK = threading.Lock()
_OUTPUT_DIR = tempfile.mkdtemp(prefix="colab-video-")


def _emit_progress(stage: str, percent: Optional[float] = None) -> None:
    payload: Dict[str, Any] = {"stage": stage}
    if percent is not None:
        payload["percent"] = round(max(0.0, min(100.0, float(percent))), 1)
    print(f"[COLAB_PROGRESS] {json.dumps(payload)}", flush=True)


def _error(status: int, code: str, message: str) -> JSONResponse:
    return JSONResponse(status_code=status, content={"error": {"code": code, "message": message}})


def _set_job(job_id: str, **fields: Any) -> None:
    with _LOCK:
        job = _JOBS.get(job_id)
        if job is not None:
            job.update(fields)
            job["updated_at"] = time.time()


def _generate_stub(path: str, frames: int, cancelled: threading.Event) -> None:
    steps = max(1, min(8, frames))
    for step in range(1, steps + 1):
        if cancelled.is_set():
            raise RuntimeError("cancelled")
        time.sleep(0.05)
        print(f"step {step}/{steps}", flush=True)
        _set_job(
            os.path.basename(path).replace(".mp4", ""),
            progress=round(step / steps, 3),
            stage="generating",
        )
    # Minimal ISO-BMFF-looking header; enough for the stub lifecycle tests.
    with open(path, "wb") as fh:
        fh.write(b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom")
        fh.write(b"\x00" * 64)


def _generate_real(job_id: str, model: str, prompt: str, frames: int, fps: int, width: int, height: int, steps: int, seed: Optional[int], path: str, cancelled: threading.Event) -> None:
    try:
        import torch
        from diffusers import DiffusionPipeline
        from diffusers.utils import export_to_video
    except Exception as exc:  # pragma: no cover - depends on VM packages
        raise RuntimeError(
            "Real video generation needs diffusers and torch with a text-to-video pipeline; "
            "install the video requirements or set COLAB_VIDEO_TEST_MODE=1 for the stub."
        ) from exc
    device = "cuda" if torch.cuda.is_available() else "cpu"
    dtype = torch.float16 if device == "cuda" else torch.float32
    pipe = DiffusionPipeline.from_pretrained(model, torch_dtype=dtype)
    pipe = pipe.to(device)
    generator = None
    if seed is not None:
        generator = torch.Generator(device=device).manual_seed(int(seed))
    _emit_progress("generating", 0.0)
    _set_job(job_id, stage="generating", progress=0.0)
    if cancelled.is_set():
        raise RuntimeError("cancelled")
    result = pipe(
        prompt=prompt,
        num_frames=frames,
        height=height,
        width=width,
        num_inference_steps=steps,
        generator=generator,
    )
    video_frames = result.frames[0] if hasattr(result, "frames") else result
    if cancelled.is_set():
        raise RuntimeError("cancelled")
    export_to_video(video_frames[:frames], path, fps=fps)
    _set_job(job_id, stage="saving", progress=0.95)


def _run_job(job_id: str) -> None:
    with _LOCK:
        job = dict(_JOBS.get(job_id) or {})
        cancel = _CANCELS.get(job_id)
    if not job or cancel is None:
        return
    _set_job(job_id, status="running", stage="generating", progress=0.05)
    _emit_progress("generating", 5.0)
    path = os.path.join(_OUTPUT_DIR, f"{job_id}.mp4")
    try:
        if os.environ.get("COLAB_VIDEO_TEST_MODE") == "1":
            _generate_stub(path, int(job["frames"]), cancel)
        else:
            _generate_real(
                job_id,
                job["model"],
                job["prompt"],
                int(job["frames"]),
                int(job["fps"]),
                int(job["width"]),
                int(job["height"]),
                int(job.get("steps") or 20),
                job.get("seed"),
                path,
                cancel,
            )
        if cancel.is_set():
            raise RuntimeError("cancelled")
        _set_job(job_id, status="succeeded", stage="finished", progress=1.0, path=path)
        _emit_progress("ready", 100.0)
    except Exception as exc:
        if cancel.is_set() or "cancelled" in str(exc).lower():
            _set_job(job_id, status="cancelled", stage="cancelled", error={"message": "cancelled"})
        else:
            logger.exception("video job %s failed", job_id)
            _set_job(job_id, status="failed", stage="failed", error={"message": str(exc)})
    finally:
        with _LOCK:
            _CANCELS.pop(job_id, None)


@app.get("/health")
def health() -> Dict[str, Any]:
    return {"status": "ok", "service": "video", "test_mode": os.environ.get("COLAB_VIDEO_TEST_MODE") == "1"}


@app.post("/v1/videos")
async def create_video(request: Request) -> Any:
    try:
        payload = await request.json()
    except Exception:
        return _error(400, "invalid_request", "Request body must be JSON")
    if not isinstance(payload, dict):
        return _error(400, "invalid_request", "Request body must be an object")
    prompt = str(payload.get("prompt") or "").strip()
    if not prompt:
        return _error(400, "invalid_request", "prompt is required")
    try:
        duration = float(payload.get("duration_seconds") or 4.0)
        fps = int(payload.get("fps") or 24)
        frames = int(payload.get("frames") or max(1, round(duration * fps)))
        width = int(payload.get("width") or 768)
        height = int(payload.get("height") or 512)
    except (TypeError, ValueError):
        return _error(400, "invalid_request", "invalid numeric field")
    if frames < 1 or fps < 1:
        return _error(400, "invalid_request", "invalid frame alignment")
    job_id = str(payload.get("id") or uuid.uuid4().hex)
    with _LOCK:
        if job_id in _JOBS:
            return _job_json(_JOBS[job_id])
        _JOBS[job_id] = {
            "id": job_id,
            "object": "video",
            "status": "queued",
            "stage": "queued",
            "progress": 0.0,
            "error": None,
            "model": str(payload.get("model") or "video-default"),
            "prompt": prompt,
            "duration_seconds": duration,
            "actual_duration_seconds": frames / fps,
            "fps": fps,
            "frames": frames,
            "width": width,
            "height": height,
            "steps": payload.get("steps"),
            "seed": payload.get("seed"),
            "created_at": time.time(),
            "updated_at": time.time(),
        }
        _CANCELS[job_id] = threading.Event()
    thread = threading.Thread(target=_run_job, args=(job_id,), daemon=True)
    thread.start()
    with _LOCK:
        return _job_json(_JOBS[job_id])


def _job_json(job: Dict[str, Any]) -> Dict[str, Any]:
    return {
        "id": job["id"],
        "object": "video",
        "status": job["status"],
        "stage": job["stage"],
        "progress": job.get("progress"),
        "error": job.get("error"),
        "model": job.get("model"),
        "prompt": job.get("prompt"),
        "duration_seconds": job.get("duration_seconds"),
        "actual_duration_seconds": job.get("actual_duration_seconds"),
        "fps": job.get("fps"),
        "frames": job.get("frames"),
        "width": job.get("width"),
        "height": job.get("height"),
        "created_at": job.get("created_at"),
        "updated_at": job.get("updated_at"),
    }


@app.get("/v1/videos/{job_id}")
def get_video(job_id: str) -> Any:
    with _LOCK:
        job = _JOBS.get(job_id)
        if job is None:
            return JSONResponse(status_code=404, content={"error": {"code": "video_not_found", "message": "video job not found"}})
        return _job_json(job)


@app.delete("/v1/videos/{job_id}")
def cancel_video(job_id: str) -> Any:
    with _LOCK:
        job = _JOBS.get(job_id)
        if job is None:
            return JSONResponse(status_code=404, content={"error": {"code": "video_not_found", "message": "video job not found"}})
        cancel = _CANCELS.get(job_id)
        if cancel is not None:
            cancel.set()
        if job["status"] in ("queued", "running"):
            job["status"] = "cancelled"
            job["stage"] = "cancelled"
            job["error"] = {"message": "cancelled"}
            job["updated_at"] = time.time()
        return _job_json(job)


@app.get("/v1/videos/{job_id}/content")
def video_content(job_id: str) -> Any:
    with _LOCK:
        job = _JOBS.get(job_id)
        if job is None:
            return JSONResponse(status_code=404, content={"error": {"code": "video_not_found", "message": "video job not found"}})
        if job["status"] != "succeeded":
            return _error(409, "video_not_ready", "video is not finished")
        path = job.get("path")
    if not path or not os.path.isfile(path):
        return _error(404, "file_not_found", "video file is missing")
    return FileResponse(path, media_type="video/mp4", filename=f"{job_id}.mp4")


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Async video worker for Colab Dashboard")
    parser.add_argument("--host", default=os.environ.get("HOST", "127.0.0.1"))
    parser.add_argument("--port", type=int, default=int(os.environ.get("PORT", "8010")))
    return parser.parse_args()


if __name__ == "__main__":
    args = parse_args()
    uvicorn.run(app, host=args.host, port=args.port, log_level="info")
