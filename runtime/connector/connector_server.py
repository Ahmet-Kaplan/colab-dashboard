"""Colab Dashboard notebook connector agent (CDX-4).

Runs inside a Colab notebook cell (started by the generated notebook). Exposes a small FastAPI
API over HTTPS (Colab's proxy port) that the desktop app reaches instead of an SSH tunnel. The
desktop verifies the Google ID token (JWKS signature, aud, expiry, sub) before every call.

First version scope: single account, service start/stop, workspace/outputs files and logs.
"""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
import time
from pathlib import Path
from typing import Any, Dict, List, Optional

from fastapi import FastAPI, Request
from fastapi.responses import JSONResponse

APP_VERSION = "1.0.0"
CONNECTOR_SHA = os.environ.get("CONNECTOR_SHA", "dev")
WORKSPACE_ROOT = os.path.abspath(os.environ.get("BLENDER_CONTENT_ROOT") or os.path.join("/content", "workspace"))
OUTPUTS_ROOT = os.path.join(WORKSPACE_ROOT, "outputs")
WORKER_DIR = os.environ.get("CONNECTOR_WORKER_DIR", "")
CLIENT_ID = os.environ.get("CONNECTOR_CLIENT_ID", "")
MAX_PUT = 64 * 1024 * 1024

app = FastAPI(title="Colab Dashboard Notebook Connector", version=APP_VERSION)

_SERVICES: Dict[str, Dict[str, Any]] = {}
_LOGS: Dict[str, List[str]] = {}


def _error(status: int, code: str, message: str) -> JSONResponse:
    return JSONResponse(status_code=status, content={"error": {"code": code, "message": message}})


def _authorized(request: Request) -> Optional[str]:
    raw = request.headers.get("authorization", "")
    if not raw.lower().startswith("bearer "):
        return "Missing Authorization: Bearer <Google ID token>"
    token = raw[7:].strip()
    if not token:
        return "Empty bearer token"
    if CLIENT_ID:
        try:
            from google.auth.transport import requests as google_requests
            from google.oauth2 import id_token

            id_token.verify_oauth2_token(token, google_requests.Request(), CLIENT_ID)
        except Exception as exc:  # pragma: no cover - depends on Colab runtime
            return f"Invalid Google ID token: {exc}"
    return None


def _root(root: str) -> str:
    if root == "workspace":
        return WORKSPACE_ROOT
    if root == "outputs":
        return OUTPUTS_ROOT
    raise ValueError("root must be workspace or outputs")


def _relpath(rel: str, for_write: bool = False, allow_empty: bool = False) -> str:
    if rel == "" and allow_empty:
        return ""
    if not isinstance(rel, str) or not 1 <= len(rel.encode("utf-8")) <= 1024:
        raise ValueError("path must be 1-1024 bytes")
    if any(ord(c) < 0x20 or ord(c) == 0x7F for c in rel) or "\\" in rel:
        raise ValueError("path contains forbidden characters")
    if rel.startswith("/") or rel.startswith("~") or (len(rel) >= 2 and rel[1] == ":"):
        raise ValueError("path must be relative")
    parts = rel.split("/")
    if any(p in ("", ".", "..") for p in parts):
        raise ValueError("empty, '.' and '..' segments are not allowed")
    if for_write and any(p.startswith(".") for p in parts):
        raise ValueError("names starting with '.' cannot be written")
    return rel


def _resolve(root: str, rel: str) -> str:
    base = os.path.realpath(_root(root))
    candidate = os.path.join(base, rel) if rel else base
    real = os.path.realpath(candidate)
    if os.path.commonpath([base, real]) != base:
        raise PermissionError("path escapes its root")
    return candidate


@app.get("/health")
def health() -> Dict[str, Any]:
    return {
        "status": "ok",
        "service": "colab-connector",
        "version": APP_VERSION,
        "connector_sha": CONNECTOR_SHA,
    }


@app.get("/sessions")
async def sessions(request: Request) -> Any:
    err = _authorized(request)
    if err:
        return _error(401, "invalid_id_token", err)
    return {"sessions": list(_SERVICES.values())}


@app.post("/services/start")
async def start_service(request: Request) -> Any:
    err = _authorized(request)
    if err:
        return _error(401, "invalid_id_token", err)
    try:
        body = await request.json()
    except Exception:
        return _error(400, "invalid_request", "Request body must be JSON")
    service = str(body.get("service") or "").strip()
    if service not in ("qwen_vl", "flux", "tts_tr", "blender"):
        return _error(400, "invalid_request", "unknown service")
    session_name = str(body.get("session_name") or f"colabdash-{service}")
    entry: Dict[str, Any] = {
        "name": session_name,
        "service": service,
        "endpoint": None,
        "hardware": body.get("hardware"),
        "status": "running",
        "started_at": time.time(),
    }
    script = {
        "qwen_vl": "qwen_vl_server.py",
        "flux": "flux_server.py",
        "tts_tr": "tts_turkish_server.py",
        "blender": "blender_server.py",
    }[service]
    log_path = os.path.join(WORKSPACE_ROOT, ".logs", f"{service}.log")
    if WORKER_DIR and os.path.isfile(os.path.join(WORKER_DIR, script)):
        os.makedirs(os.path.dirname(log_path), exist_ok=True)
        handle = open(log_path, "a", encoding="utf-8")
        proc = subprocess.Popen(
            ["python3", "-u", os.path.join(WORKER_DIR, script)],
            stdout=handle,
            stderr=subprocess.STDOUT,
            cwd=WORKER_DIR,
        )
        entry["pid"] = proc.pid
    _SERVICES[service] = entry
    _LOGS.setdefault(service, [])
    return entry


@app.post("/services/stop")
async def stop_service(request: Request) -> Any:
    err = _authorized(request)
    if err:
        return _error(401, "invalid_id_token", err)
    try:
        body = await request.json()
    except Exception:
        return _error(400, "invalid_request", "Request body must be JSON")
    service = str(body.get("service") or "").strip()
    session_name = str(body.get("session_name") or "").strip()
    entry = _SERVICES.pop(service, None) if service else None
    if entry is None and session_name:
        for svc_key, candidate in list(_SERVICES.items()):
            if candidate.get("name") == session_name:
                service = svc_key
                entry = _SERVICES.pop(svc_key, None)
                break
    if entry is None:
        return {"stopped": False, "service": service, "session_name": session_name}
    pid = entry.get("pid")
    if pid:
        try:
            os.kill(int(pid), 15)
        except OSError:
            pass
    return {"stopped": True, "service": service}


@app.get("/files")
async def list_files(request: Request) -> Any:
    err = _authorized(request)
    if err:
        return _error(401, "invalid_id_token", err)
    root = request.query_params.get("root", "workspace")
    prefix = request.query_params.get("prefix", "")
    try:
        _relpath(prefix, allow_empty=True)
        base = _root(root)
    except ValueError as exc:
        return _error(400, "path_invalid", str(exc))
    directory = _resolve(root, prefix) if prefix else os.path.realpath(base)
    target_dir = directory if os.path.isdir(directory) else os.path.dirname(directory)
    entries: List[Dict[str, Any]] = []
    if os.path.isdir(target_dir):
        for name in sorted(os.listdir(target_dir)):
            path = os.path.join(target_dir, name)
            try:
                st = os.lstat(path)
            except OSError:
                continue
            rel = os.path.relpath(path, os.path.realpath(base)).replace(os.sep, "/")
            kind = "dir" if os.path.isdir(path) else "file"
            entries.append({"path": rel, "size": st.st_size if kind == "file" else None, "mtime": int(st.st_mtime), "type": kind})
    return {"files": entries, "truncated": False}


@app.get("/files/{path:path}")
async def get_file(path: str, request: Request) -> Any:
    err = _authorized(request)
    if err:
        return _error(401, "invalid_id_token", err)
    root = request.query_params.get("root", "workspace")
    try:
        _relpath(path)
        target = _resolve(root, path)
        with open(target, "rb") as fh:
            data = fh.read()
    except FileNotFoundError:
        return _error(404, "file_not_found", "file does not exist")
    except (ValueError, PermissionError) as exc:
        return _error(400, "path_invalid", str(exc))
    return JSONResponse(
        status_code=200,
        content={"path": path, "sha256": hashlib.sha256(data).hexdigest(), "size": len(data), "b64": __import__("base64").b64encode(data).decode("ascii")},
    )


@app.put("/files/{path:path}")
async def put_file(path: str, request: Request) -> Any:
    err = _authorized(request)
    if err:
        return _error(401, "invalid_id_token", err)
    root = request.query_params.get("root", "workspace")
    raw_len = request.headers.get("content-length")
    if raw_len is None:
        return _error(411, "length_required", "Content-Length is required")
    try:
        length = int(raw_len)
    except ValueError:
        return _error(400, "invalid_request", "bad Content-Length")
    if length < 0 or length > MAX_PUT:
        return _error(413, "payload_too_large", "file larger than 64 MiB")
    try:
        _relpath(path, for_write=True)
        target = _resolve(root, path)
    except ValueError as exc:
        return _error(400, "path_invalid", str(exc))
    except PermissionError:
        return _error(403, "path_forbidden", "path escapes its root")
    os.makedirs(os.path.dirname(target), exist_ok=True)
    tmp = target + ".part"
    data = await request.body()
    if len(data) != length:
        return _error(400, "invalid_request", "body is shorter than Content-Length")
    with open(tmp, "wb") as fh:
        fh.write(data)
    os.replace(tmp, target)
    return {"path": path, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}


@app.get("/logs")
async def logs(request: Request) -> Any:
    err = _authorized(request)
    if err:
        return _error(401, "invalid_id_token", err)
    service = request.query_params.get("service", "")
    lines = int(request.query_params.get("lines", "200"))
    log_path = os.path.join(WORKSPACE_ROOT, ".logs", f"{service}.log")
    content: List[str] = []
    if os.path.isfile(log_path):
        with open(log_path, "r", encoding="utf-8", errors="replace") as fh:
            content = fh.read().splitlines()[-max(1, min(lines, 2000)):]
    return {"service": service, "lines": content}
