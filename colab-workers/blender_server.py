#!/usr/bin/env python3
"""Headless Blender (bpy) worker for Colab Dashboard.

Runs on the Colab VM behind the dashboard's `/blender/v1/*` gateway (SSH tunnel 18004 -> :8000).

Layout:
  * FastAPI/uvicorn HTTP layer (this file). `/health` is an in-memory snapshot and never does IO;
    every other route needs the worker token (`Authorization: Bearer bwt-...`).
  * One long-lived Blender process (`blender -b --factory-startup --python _bpy_daemon.py`) that
    executes scene ops one at a time over a Unix socket (JSON lines). Its source is embedded below
    (`DAEMON_SOURCE`) so the dashboard only has to upload one file.
  * Batch renders run as separate `blender -b <file> ... -f a..b` subprocesses.
  * Jobs go through one FIFO queue (one GPU, one scene).

Command line (the dashboard launch passes all of these):
  --host --port --model blender/<version> --cache-dir --token-file --token-upload

Test hooks (only honoured when COLAB_BLENDER_TEST_MODE=1):
  BLENDER_BIN, BLENDER_CONTENT_ROOT, BLENDER_SOCK_DIR, BLENDER_DRIVE_ROOT, BLENDER_RUN_DIR,
  BLENDER_FORCE_CPU, BLENDER_TEST_DRIVE_MOUNTED, BLENDER_TEST_SKIP_WARMUP, BLENDER_TEST_TIMINGS (JSON).
"""


import argparse
import ast
import asyncio
import base64
import contextlib
import datetime as _dt
import errno
import fcntl
import hashlib
import hmac
import json
import logging
import os
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request
import uuid
from typing import Any, Awaitable, Callable, Dict, List, Optional, Sequence, Tuple

logger = logging.getLogger("blender_worker")

# Secrets the worker must never hand to Blender (S11/S22). The worker also drops them from its own
# `os.environ` at start-up; `/proc/<pid>/environ` of the worker still shows the launch environment,
# which is why the dashboard never puts them there for Blender.
SCRUBBED_ENV_KEYS = ("HF_TOKEN", "HUGGING_FACE_HUB_TOKEN", "HUGGINGFACE_HUB_TOKEN")
SCRUBBED_ENV_PREFIXES = ("BLENDER_WORKER_TOKEN",)

# --------------------------------------------------------------------------------------------
# Pinned Blender releases (S12). Size is checked first, then SHA-256, then the SAME file is extracted.
# Sources: https://download.blender.org/release/Blender5.2/blender-5.2.5.sha256 and
#          https://download.blender.org/release/Blender4.5/blender-4.5.17.sha256
# --------------------------------------------------------------------------------------------
BLENDER_DOWNLOAD_HOST = "download.blender.org"
BLENDER_RELEASES: Dict[str, Tuple[str, int, str]] = {
    "5.2.5": (
        "https://download.blender.org/release/Blender5.2/blender-5.2.5-linux-x64.tar.xz",
        384243164,
        "6a93f1316ea794dec3027129fbc05f48b368184be25a8f993dd0301a6020a204",
    ),
    "4.5.17": (
        "https://download.blender.org/release/Blender4.5/blender-4.5.17-linux-x64.tar.xz",
        377826816,
        "b7d09d1aa7c346fed1e56390e815dbf1589d47324734fbad9e2007fe75ca0b8d",
    ),
}
DEFAULT_MODEL = "blender/5.2.5"
# Live M0 (T4 VM, Ubuntu 24.04, 2026-12-11) findings applied here:
#  - All APT_MAP packages are preinstalled and `ldd blender` is clean for both releases, so apt only
#    runs when ldd/ldconfig report something missing (APT_MAP stays a fallback).
#  - 4.5.17 bundles Python 3.11.15 and ships a native sm_89 cubin (5.2.5 does not; it uses sm_86 + PTX).
#  - /run/colab-blender is writable (0700); `colab upload` creates the file 0644, so TokenStore
#    always rewrites it 0600 and unlinks the upload. /content is not a separate mount.
#  - OptiX/CUDA warm-up took <= 5 s on T4; the 300 s (900 s on A100/H100) timeouts are generous.
#  - EEVEE under Mesa llvmpipe needed 66-89 s for a 16x16 frame, so it stays unsupported.
#  - A second SIGINT kills the daemon (exit 2): one SIGINT, then restart the daemon.
#  - L4 numbers are NOT measured (the allocation was refused during M0); they stay unverified.

# Shared-library name -> Ubuntu package (F17). Only packages from this table are ever installed.
# libEGL is dlopen()ed (not visible to ldd); EEVEE is out of scope for the MVP but the package is
# installed when missing so a later EEVEE probe does not abort the process (F9).
APT_MAP: Dict[str, str] = {
    "libX11.so.6": "libx11-6",
    "libXrender.so.1": "libxrender1",
    "libXfixes.so.3": "libxfixes3",
    "libXi.so.6": "libxi6",
    "libxkbcommon.so.0": "libxkbcommon0",
    "libSM.so.6": "libsm6",
    "libICE.so.6": "libice6",
    "libXext.so.6": "libxext6",
    "libGL.so.1": "libgl1",
    "libEGL.so.1": "libegl1",
    "libXxf86vm.so.1": "libxxf86vm1",
}

# --------------------------------------------------------------------------------------------
# Limits (S10, S20)
# --------------------------------------------------------------------------------------------
MiB = 1024 * 1024
GiB = 1024 * MiB
MAX_CODE_BYTES = 4 * MiB
MAX_ARGS_BYTES = 1 * MiB
MAX_JOB_BODY_BYTES = MAX_CODE_BYTES + MAX_ARGS_BYTES + 2 * MiB
MAX_PUT_BYTES = 64 * MiB
# The gateway streams a rescued autosave back as `.restore.blend` (plan §2.6). That one name, at
# the workspace root, is the only dot-name PUT accepts and it gets a larger cap.
RESTORE_FILE_NAME = ".restore.blend"
MAX_RESTORE_PUT_BYTES = 512 * MiB
MAX_SOCKET_LINE = 32 * MiB
MAX_WAIT_SECS = 55
MAX_TIMEOUT_SECS = 7200
DEFAULT_TIMEOUT_SECS = 3600
MAX_FLUSH_TIMEOUT_SECS = 120
OUTPUT_HEAD_BYTES = 256 * 1024
OUTPUT_TAIL_BYTES = 16 * 1024
MAX_LS_ENTRIES = 1000
MAX_FRAMES = 10000
WARN_FRAMES = 5000
MAX_RELPATH_BYTES = 1024
MAX_CLIENT_REQUEST_ID = 128
MAX_JOBS_KEPT = 200
PNG_IEND = bytes.fromhex("0000000049454e44ae426082")

JOB_TYPES = ("exec", "preview", "render", "export", "scene", "reset", "save", "open", "batch")
EXPORT_FORMATS = ("glb", "obj", "fbx", "stl", "blend")
EXPORT_SUFFIX = {"glb": ".glb", "obj": ".obj.zip", "fbx": ".fbx", "stl": ".stl", "blend": ".blend"}
TERMINAL_STATUSES = ("succeeded", "failed", "cancelled", "timed_out", "lost")
# Ops that interrupt with one SIGINT (G.is_break) before falling back to SIGKILL (F11).
SIGINT_OPS = ("render", "preview", "warmup")

ERROR_HTTP_STATUS: Dict[str, int] = {
    "invalid_request": 400,
    "frames_invalid": 400,
    "path_invalid": 400,
    "unauthorized": 401,
    "path_forbidden": 403,
    "origin_forbidden": 403,
    "job_not_found": 404,
    "file_not_found": 404,
    "not_found": 404,
    "method_not_allowed": 405,
    "length_required": 411,
    "drive_not_mounted": 412,
    "payload_too_large": 413,
    "engine_unavailable": 422,
    "format_unsupported": 422,
    "queue_full": 429,
    "not_ready": 503,
    "daemon_restarting": 503,
    "token_missing": 503,
    "drive_sync_timeout": 504,
    "insufficient_storage": 507,
    "drive_io_error": 500,
    "internal_error": 500,
}
RETRYABLE_CODES = ("not_ready", "daemon_restarting", "token_missing", "queue_full", "drive_sync_timeout")


class ApiError(Exception):
    def __init__(self, code: str, message: str, status: Optional[int] = None, retryable: Optional[bool] = None):
        super().__init__(message)
        self.code = code
        self.message = message
        self.status = status or ERROR_HTTP_STATUS.get(code, 400)
        self.retryable = (code in RETRYABLE_CODES) if retryable is None else retryable

    def body(self) -> Dict[str, Any]:
        return {"error": {"code": self.code, "message": self.message, "retryable": self.retryable}}


def utc_now_iso(ts: Optional[float] = None) -> str:
    when = _dt.datetime.fromtimestamp(ts if ts is not None else time.time(), tz=_dt.timezone.utc)
    return when.isoformat().replace("+00:00", "Z")


def emit_progress(stage: str, percent: Optional[float] = None, detail: Optional[str] = None) -> None:
    payload: Dict[str, Any] = {"stage": stage}
    if percent is not None:
        payload["percent"] = round(max(0.0, min(100.0, float(percent))), 1)
    if detail:
        payload["detail"] = detail
    print(f"[COLAB_PROGRESS] {json.dumps(payload, ensure_ascii=False)}", file=sys.stdout, flush=True)


def scrub_env(env: Dict[str, str]) -> Dict[str, str]:
    out = dict(env)
    for key in list(out):
        if key in SCRUBBED_ENV_KEYS or any(key.startswith(p) for p in SCRUBBED_ENV_PREFIXES):
            del out[key]
    return out


# --------------------------------------------------------------------------------------------
# Settings
# --------------------------------------------------------------------------------------------
class Settings:
    """Paths, test hooks and timings (plain class so the module loads without sys.modules registration)."""

    _DEFAULTS: Dict[str, Any] = {
        "model": DEFAULT_MODEL,
        "content_root": "/content",
        "run_dir": "/run/colab-blender",
        "sock_dir": "",
        "drive_root": "/content/drive/MyDrive",
        "token_file": "/run/colab-blender/token",
        "token_upload": "/run/colab-blender/token.upload",
        "blender_bin": "",
        "test_mode": False,
        "force_cpu": False,
        "skip_warmup": False,
        "drive_mounted_override": None,
        # Timings (seconds); overridable in test mode through BLENDER_TEST_TIMINGS.
        "sigint_grace_secs": 15.0,
        "crash_window_secs": 120.0,
        "crash_max_restarts": 2,
        "token_poll_secs": 0.5,
        "refresh_secs": 5.0,
        "output_retention_secs": 1800.0,
        "downloaded_grace_secs": 120.0,
        "job_retention_secs": 3600.0,
        "cleanup_secs": 30.0,
        "daemon_start_timeout_secs": 600.0,
        "warmup_timeout_secs": 0.0,  # 0 = pick from the GPU (300 s, 900 s on A100/H100)
        "scene_timeout_secs": 20.0,
        "disk_min_free_bytes": 2 * GiB,
        "disk_high_water": 0.90,
        "queue_max": 16,
    }

    def __init__(self, **overrides: Any) -> None:
        for key, value in self._DEFAULTS.items():
            setattr(self, key, value)
        for key, value in overrides.items():
            if key not in self._DEFAULTS:
                raise TypeError(f"unknown setting {key}")
            setattr(self, key, value)

    @property
    def workspace(self) -> str:
        return os.path.join(self.content_root, "blender_workspace")

    @property
    def outputs(self) -> str:
        return os.path.join(self.workspace, "outputs")

    @property
    def logs_dir(self) -> str:
        return os.path.join(self.workspace, ".logs")

    @property
    def quarantine_dir(self) -> str:
        return os.path.join(self.workspace, "quarantine")

    @property
    def autosave(self) -> str:
        return os.path.join(self.workspace, ".autosave.blend")

    @property
    def autosave_prev(self) -> str:
        return os.path.join(self.workspace, ".autosave.prev.blend")

    @property
    def autosave_deps(self) -> str:
        return os.path.join(self.workspace, ".autosave.deps.json")

    @property
    def xdg_cache(self) -> str:
        return os.path.join(self.content_root, ".cache")

    @property
    def socket_dir(self) -> str:
        return self.sock_dir or self.run_dir

    @property
    def socket_path(self) -> str:
        return os.path.join(self.socket_dir, "bpy.sock")

    @property
    def batch_pgid_file(self) -> str:
        return os.path.join(self.run_dir, "batch.pgid")

    @property
    def daemon_script(self) -> str:
        return os.path.join(self.run_dir, "_bpy_daemon.py")

    @classmethod
    def from_args(cls, args: argparse.Namespace, env: Optional[Dict[str, str]] = None) -> "Settings":
        env = dict(os.environ if env is None else env)
        s = cls(model=args.model, token_file=args.token_file, token_upload=args.token_upload)
        s.test_mode = env.get("COLAB_BLENDER_TEST_MODE") == "1"
        hooks = ("BLENDER_BIN", "BLENDER_CONTENT_ROOT", "BLENDER_SOCK_DIR", "BLENDER_DRIVE_ROOT", "BLENDER_RUN_DIR")
        if not s.test_mode:
            ignored = [h for h in hooks if env.get(h)]
            if ignored:
                logger.warning("Ignoring test hooks without COLAB_BLENDER_TEST_MODE=1: %s", ", ".join(ignored))
            return s
        s.blender_bin = env.get("BLENDER_BIN", "")
        s.content_root = env.get("BLENDER_CONTENT_ROOT") or s.content_root
        s.run_dir = env.get("BLENDER_RUN_DIR") or s.run_dir
        s.sock_dir = env.get("BLENDER_SOCK_DIR", "")
        s.drive_root = env.get("BLENDER_DRIVE_ROOT") or s.drive_root
        s.force_cpu = env.get("BLENDER_FORCE_CPU") == "1"
        s.skip_warmup = env.get("BLENDER_TEST_SKIP_WARMUP") == "1"
        mounted = env.get("BLENDER_TEST_DRIVE_MOUNTED")
        if mounted in ("0", "1"):
            s.drive_mounted_override = mounted == "1"
        if env.get("BLENDER_RUN_DIR") and args.token_file == "/run/colab-blender/token":
            s.token_file = os.path.join(s.run_dir, "token")
        if env.get("BLENDER_RUN_DIR") and args.token_upload == "/run/colab-blender/token.upload":
            s.token_upload = os.path.join(s.run_dir, "token.upload")
        raw = env.get("BLENDER_TEST_TIMINGS")
        if raw:
            for key, value in json.loads(raw).items():
                if key not in cls._DEFAULTS:
                    raise ValueError(f"unknown timing override {key}")
                setattr(s, key, type(getattr(s, key))(value))
        return s


# --------------------------------------------------------------------------------------------
# Path sandbox (S8)
# --------------------------------------------------------------------------------------------
_DRIVE_LETTER = re.compile(r"^[A-Za-z]:")


def validate_relpath(rel: Any, *, for_write: bool = False, allow_empty: bool = False) -> str:
    """Validate a client-supplied relative path. Returns it unchanged or raises ApiError."""
    if not isinstance(rel, str):
        raise ApiError("path_invalid", "path must be a string")
    if rel == "" and allow_empty:
        return rel
    raw = rel.encode("utf-8", "surrogatepass")
    if not 1 <= len(raw) <= MAX_RELPATH_BYTES:
        raise ApiError("path_invalid", "path must be 1-1024 bytes")
    if any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in rel):
        raise ApiError("path_invalid", "path contains a control character")
    if "\\" in rel:
        raise ApiError("path_invalid", "backslashes are not allowed")
    if rel.startswith("/") or rel.startswith("~") or _DRIVE_LETTER.match(rel):
        raise ApiError("path_invalid", "path must be relative")
    parts = rel.split("/")
    for part in parts:
        if part in ("", ".", ".."):
            raise ApiError("path_invalid", "empty, '.' and '..' segments are not allowed")
    if for_write:
        if any(p.startswith(".") for p in parts) and rel != RESTORE_FILE_NAME:
            raise ApiError("path_invalid", "names starting with '.' cannot be written")
    return rel


def _within(root_real: str, candidate_real: str) -> bool:
    try:
        return os.path.commonpath([root_real, candidate_real]) == root_real
    except ValueError:
        return False


def resolve_in_root(root: str, rel: str) -> str:
    """Join `rel` to `root` and make sure the real path stays inside the real root (blocking IO)."""
    root_real = os.path.realpath(root)
    candidate = os.path.join(root_real, rel) if rel else root_real
    real = os.path.realpath(candidate)
    if not _within(root_real, real):
        raise ApiError("path_forbidden", "path escapes its root")
    return candidate


def is_drive_mounted(drive_root: str, override: Optional[bool] = None) -> bool:
    """F21: (ismount('/content/drive') or ismount('/content/drive/MyDrive')) and isdir(MyDrive)."""
    if override is not None:
        return override and os.path.isdir(drive_root)
    parent = os.path.dirname(drive_root.rstrip("/"))
    return (os.path.ismount(parent) or os.path.ismount(drive_root)) and os.path.isdir(drive_root)


def png_is_complete(path: str) -> bool:
    try:
        with open(path, "rb") as fh:
            fh.seek(0, os.SEEK_END)
            size = fh.tell()
            if size < len(PNG_IEND) + 8:
                return False
            fh.seek(size - len(PNG_IEND))
            return fh.read() == PNG_IEND
    except OSError:
        return False


# --------------------------------------------------------------------------------------------
# Frame specs (F7): user syntax `1-60,70` -> Blender `1..60,70`
# --------------------------------------------------------------------------------------------
_FRAME_ITEM = re.compile(r"^\d{1,6}(-\d{1,6})?$")


def parse_frames(spec: Any) -> Tuple[str, List[int]]:
    if not isinstance(spec, str) or not spec:
        raise ApiError("frames_invalid", "frames must be a non-empty string like '1-60,70'")
    items = spec.split(",")
    out_items: List[str] = []
    frames: List[int] = []
    seen = set()
    for item in items:
        if not _FRAME_ITEM.match(item):
            raise ApiError("frames_invalid", f"invalid frame item {item!r}")
        if "-" in item:
            a_s, b_s = item.split("-", 1)
            a, b = int(a_s), int(b_s)
            if a > b:
                raise ApiError("frames_invalid", f"range {item!r} is reversed")
            out_items.append(f"{a}..{b}")
            rng = range(a, b + 1)
        else:
            a = int(item)
            out_items.append(str(a))
            rng = range(a, a + 1)
        if len(seen) + len(rng) > MAX_FRAMES + len(seen & set(rng)):
            raise ApiError("frames_invalid", f"more than {MAX_FRAMES} frames")
        for n in rng:
            if n not in seen:
                seen.add(n)
                frames.append(n)
        if len(frames) > MAX_FRAMES:
            raise ApiError("frames_invalid", f"more than {MAX_FRAMES} frames")
    return ",".join(out_items), sorted(frames)


def frame_filename(n: int) -> str:
    return f"frame_{n:04d}.png"


# --------------------------------------------------------------------------------------------
# Release download / verification / extraction (S12)
# --------------------------------------------------------------------------------------------
class BootError(Exception):
    pass


def parse_model_version(model: str) -> str:
    version = (model or "").strip().split("/")[-1]
    if version not in BLENDER_RELEASES:
        raise BootError(f"Unsupported Blender version {version!r}; supported: {', '.join(BLENDER_RELEASES)}")
    return version


class _SameHostRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):  # type: ignore[override]
        new = urllib.parse.urlsplit(newurl)
        if new.scheme != "https" or new.hostname != BLENDER_DOWNLOAD_HOST:
            raise BootError(f"Refusing redirect to {new.scheme}://{new.hostname}")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def _default_opener(url: str, timeout: float):
    parts = urllib.parse.urlsplit(url)
    if parts.scheme != "https" or parts.hostname != BLENDER_DOWNLOAD_HOST:
        raise BootError(f"Refusing to download from {parts.scheme}://{parts.hostname}")
    opener = urllib.request.build_opener(_SameHostRedirect())
    return opener.open(urllib.request.Request(url), timeout=timeout)


def download_release(
    url: str,
    expected_size: int,
    dest: str,
    progress: Optional[Callable[[int, int], None]] = None,
    opener: Optional[Callable[[str, float], Any]] = None,
) -> None:
    """Stream `url` to `dest` (create_new). Aborts as soon as the size is exceeded."""
    open_fn = opener or _default_opener
    with contextlib.suppress(FileNotFoundError):
        os.unlink(dest)
    fd = os.open(dest, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0), 0o600)
    written = 0
    try:
        with os.fdopen(fd, "wb") as out, open_fn(url, 60.0) as resp:
            length = resp.headers.get("Content-Length") if hasattr(resp, "headers") else None
            if length is not None and int(length) != expected_size:
                raise BootError(f"Blender download size mismatch: server says {length}, pinned {expected_size}")
            while True:
                chunk = resp.read(1024 * 1024)
                if not chunk:
                    break
                written += len(chunk)
                if written > expected_size:
                    raise BootError("Blender download size mismatch: larger than pinned size")
                out.write(chunk)
                if progress:
                    progress(written, expected_size)
            out.flush()
            os.fsync(out.fileno())
    except BaseException:
        with contextlib.suppress(OSError):
            os.unlink(dest)
        raise


def verify_release_file(path: str, expected_size: int, expected_sha: str) -> None:
    """Size first (cheap), then SHA-256 of the same file."""
    size = os.stat(path).st_size
    if size != expected_size:
        raise BootError(f"Blender archive size mismatch: {size} != {expected_size}")
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(4 * MiB), b""):
            h.update(chunk)
    if not hmac.compare_digest(h.hexdigest(), expected_sha):
        raise BootError("Blender archive SHA-256 mismatch")


def extract_release(archive: str, final_dir: str) -> str:
    tmp_dir = final_dir + ".tmp"
    shutil.rmtree(tmp_dir, ignore_errors=True)
    os.makedirs(tmp_dir, mode=0o755)
    proc = subprocess.run(
        ["tar", "--no-same-owner", "--no-same-permissions", "--strip-components=1", "-xJf", archive, "-C", tmp_dir],
        capture_output=True,
        text=True,
        timeout=900,
        check=False,
    )
    if proc.returncode != 0:
        shutil.rmtree(tmp_dir, ignore_errors=True)
        raise BootError(f"Extracting Blender failed: {proc.stderr.strip()[:400]}")
    binary = os.path.join(tmp_dir, "blender")
    st = os.lstat(binary) if os.path.lexists(binary) else None
    if st is None or not stat.S_ISREG(st.st_mode):
        shutil.rmtree(tmp_dir, ignore_errors=True)
        raise BootError("Extracted Blender archive has no blender binary")
    shutil.rmtree(final_dir, ignore_errors=True)
    os.rename(tmp_dir, final_dir)
    return os.path.join(final_dir, "blender")


def missing_shared_libs(binary: str) -> List[str]:
    missing: List[str] = []
    try:
        proc = subprocess.run(["ldd", binary], capture_output=True, text=True, timeout=60, check=False)
        for line in proc.stdout.splitlines():
            if "=> not found" in line:
                missing.append(line.split("=>")[0].strip())
    except (OSError, subprocess.SubprocessError):
        pass
    try:
        proc = subprocess.run(["ldconfig", "-p"], capture_output=True, text=True, timeout=30, check=False)
        if proc.returncode == 0 and "libEGL.so.1" not in proc.stdout and "libEGL.so.1" not in missing:
            missing.append("libEGL.so.1")
    except (OSError, subprocess.SubprocessError):
        pass
    return missing


def apt_packages_for(missing: Sequence[str]) -> Tuple[List[str], List[str]]:
    pkgs: List[str] = []
    unknown: List[str] = []
    for lib in missing:
        pkg = APT_MAP.get(lib)
        if pkg is None:
            unknown.append(lib)
        elif pkg not in pkgs:
            pkgs.append(pkg)
    return pkgs, unknown


def apt_install(pkgs: Sequence[str]) -> None:
    for pkg in pkgs:
        if pkg not in APT_MAP.values():
            raise BootError(f"refusing to install {pkg!r}")
    if not pkgs:
        return
    if shutil.which("apt-get") is None:
        logger.warning("apt-get not available; cannot install %s", " ".join(pkgs))
        return
    env = dict(os.environ, DEBIAN_FRONTEND="noninteractive")
    cmd = ["apt-get", "install", "-y", "--no-install-recommends", *pkgs]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=600, env=env, check=False)
        if proc.returncode != 0:
            subprocess.run(["apt-get", "update"], capture_output=True, text=True, timeout=600, env=env, check=False)
            proc = subprocess.run(cmd, capture_output=True, text=True, timeout=600, env=env, check=False)
    except (OSError, subprocess.SubprocessError) as exc:
        logger.warning("apt-get install %s failed: %s", " ".join(pkgs), exc)
        return
    if proc.returncode != 0:
        # Not fatal: a missing library shows up as a daemon start failure with a clear log.
        logger.warning("apt-get install %s failed: %s", " ".join(pkgs), proc.stderr.strip()[-400:])


# --------------------------------------------------------------------------------------------
# Worker token (S1, §2.2)
# --------------------------------------------------------------------------------------------
TOKEN_MAX_BYTES = 4096


def _read_nofollow(path: str, limit: int) -> Optional[bytes]:
    try:
        fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0))
    except FileNotFoundError:
        return None
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            return None
        data = b""
        while len(data) <= limit:
            chunk = os.read(fd, limit + 1 - len(data))
            if not chunk:
                break
            data += chunk
        return data if len(data) <= limit else None
    finally:
        os.close(fd)


def _clean_token(raw: Optional[bytes]) -> Optional[str]:
    if raw is None:
        return None
    try:
        token = raw.decode("ascii").strip()
    except UnicodeDecodeError:
        return None
    if not token or any(ord(c) < 0x21 or ord(c) > 0x7E for c in token):
        return None
    return token


class TokenStore:
    """Moves the uploaded token into place and keeps the in-memory copy current (blocking IO)."""

    def __init__(self, token_file: str, token_upload: str) -> None:
        self.token_file = token_file
        self.token_upload = token_upload
        self._token: Optional[str] = None
        self._file_sig: Optional[Tuple[int, int, int]] = None
        self._lock = threading.Lock()

    @property
    def token(self) -> Optional[str]:
        return self._token

    def _ensure_dir(self, path: str) -> None:
        parent = os.path.dirname(path)
        os.makedirs(parent, mode=0o700, exist_ok=True)
        with contextlib.suppress(OSError):
            os.chmod(parent, 0o700)

    def poll(self) -> None:
        with self._lock:
            self._poll_locked()

    def _poll_locked(self) -> None:
        try:
            st = os.lstat(self.token_upload)
        except FileNotFoundError:
            st = None
        except OSError:
            st = None
        if st is not None:
            if stat.S_ISREG(st.st_mode):
                token = _clean_token(_read_nofollow(self.token_upload, TOKEN_MAX_BYTES))
                if token:
                    self._install(token)
            with contextlib.suppress(OSError):
                os.unlink(self.token_upload)
        try:
            st2 = os.lstat(self.token_file)
        except OSError:
            self._token = None
            self._file_sig = None
            return
        if not stat.S_ISREG(st2.st_mode):
            self._token = None
            self._file_sig = None
            return
        sig = (st2.st_ino, st2.st_mtime_ns, st2.st_size)
        if sig != self._file_sig:
            self._token = _clean_token(_read_nofollow(self.token_file, TOKEN_MAX_BYTES))
            self._file_sig = sig

    def _install(self, token: str) -> None:
        self._ensure_dir(self.token_file)
        tmp = self.token_file + ".tmp"
        with contextlib.suppress(FileNotFoundError):
            os.unlink(tmp)
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0), 0o600)
        try:
            os.write(fd, token.encode("ascii"))
            os.fsync(fd)
        finally:
            os.close(fd)
        os.replace(tmp, self.token_file)

    def check(self, header_value: Optional[str]) -> bool:
        token = self._token
        if not token or not header_value:
            return False
        scheme, _, value = header_value.partition(" ")
        if scheme.lower() != "bearer":
            return False
        return hmac.compare_digest(value.strip().encode("utf-8", "replace"), token.encode("ascii"))


# --------------------------------------------------------------------------------------------
# Output capture (head 256 KiB + tail 16 KiB)
# --------------------------------------------------------------------------------------------
class OutputBuffer:
    def __init__(self, head: int = OUTPUT_HEAD_BYTES, tail: int = OUTPUT_TAIL_BYTES) -> None:
        self.head_limit = head
        self.tail_limit = tail
        self.head = bytearray()
        self.tail = bytearray()
        self.truncated = False

    def feed(self, data: bytes) -> None:
        room = self.head_limit - len(self.head)
        if room > 0:
            self.head += data[:room]
            data = data[room:]
        if data:
            self.truncated = True
            self.tail += data
            if len(self.tail) > self.tail_limit:
                del self.tail[: len(self.tail) - self.tail_limit]

    def text(self) -> str:
        if not self.truncated:
            return self.head.decode("utf-8", "replace")
        return self.head.decode("utf-8", "replace") + "\n...[output truncated]...\n" + self.tail.decode("utf-8", "replace")


def sha256_file(path: str) -> Tuple[int, str]:
    h = hashlib.sha256()
    size = 0
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(4 * MiB), b""):
            h.update(chunk)
            size += len(chunk)
    return size, h.hexdigest()


def _now() -> float:
    return time.time()


def _assert_event_loop_thread(expected: Optional[asyncio.AbstractEventLoop] = None) -> asyncio.AbstractEventLoop:
    """Daemon/batch processes are only spawned from the worker's event-loop thread (R8).

    The liveness pipe (not PR_SET_PDEATHSIG, which fires when the spawning *thread* exits) ties the
    children to the worker process; spawning from any other thread or loop is a programming error.
    """
    try:
        loop = asyncio.get_running_loop()
    except RuntimeError:
        raise AssertionError("Blender subprocesses must be started from the event-loop thread") from None
    if expected is not None and loop is not expected:
        raise AssertionError("Blender subprocesses must be started from the worker's own event loop")
    return loop


# --------------------------------------------------------------------------------------------
# Jobs
# --------------------------------------------------------------------------------------------
class Job:
    def __init__(self, job_type: str, params: Dict[str, Any], timeout_secs: float, client_request_id: Optional[str], instance_id: str):
        self.job_id = str(uuid.uuid4())
        self.type = job_type
        self.params = params
        self.timeout_secs = timeout_secs
        self.client_request_id = client_request_id
        self.instance_id = instance_id
        self.status = "queued"
        self.progress: Dict[str, Any] = {"phase": "queued", "current": None, "total": None, "unit": None, "text": "Queued"}
        self.result: Dict[str, Any] = {}
        self.error: Optional[Dict[str, Any]] = None
        self.stdout = ""
        self.stderr = ""
        self.output_truncated = False
        self.artifact: Optional[Dict[str, Any]] = None
        self.scene_restored_from: Optional[str] = None
        self.created_at = _now()
        self.started_at: Optional[float] = None
        self.finished_at: Optional[float] = None
        self.done = asyncio.Event()
        self.cancel_requested = asyncio.Event()

    @property
    def finished(self) -> bool:
        return self.status in TERMINAL_STATUSES

    def to_dict(self) -> Dict[str, Any]:
        return {
            "job_id": self.job_id,
            "client_request_id": self.client_request_id,
            "instance_id": self.instance_id,
            "type": self.type,
            "status": self.status,
            "progress": dict(self.progress),
            "result": self.result,
            "error": self.error,
            "stdout": self.stdout,
            "stderr": self.stderr,
            "output_truncated": self.output_truncated,
            "artifact": self.artifact,
            "scene_restored_from": self.scene_restored_from,
            "created_at": utc_now_iso(self.created_at),
            "started_at": utc_now_iso(self.started_at) if self.started_at else None,
            "finished_at": utc_now_iso(self.finished_at) if self.finished_at else None,
        }


class DaemonDied(Exception):
    pass


# --------------------------------------------------------------------------------------------
# Daemon process manager
# --------------------------------------------------------------------------------------------
class Daemon:
    def __init__(self, rt: "Runtime") -> None:
        self.rt = rt
        self.proc: Optional[asyncio.subprocess.Process] = None
        self.reader: Optional[asyncio.StreamReader] = None
        self.writer: Optional[asyncio.StreamWriter] = None
        self.hello: Dict[str, Any] = {}
        self.sigint_sent = False
        self._log_fh: Any = None

    @property
    def pid(self) -> Optional[int]:
        return self.proc.pid if self.proc else None

    @property
    def alive(self) -> bool:
        return self.proc is not None and self.proc.returncode is None

    def argv(self, restore: bool) -> List[str]:
        s = self.rt.settings
        argv = [
            self.rt.blender_bin,
            "-b",
            "--factory-startup",
            "--gpu-backend",
            "opengl",
            "--python-exit-code",
            "1",
            "--python",
            s.daemon_script,
            "--",
            "--sock",
            s.socket_path,
            "--workspace",
            s.workspace,
            "--outputs",
            s.outputs,
            "--liveness-fd",
            str(self.rt.liveness_r),
        ]
        if restore:
            argv.append("--restore")
        if s.force_cpu:
            argv.append("--force-cpu")
        return argv

    def _open_log(self) -> Any:
        s = self.rt.settings
        os.makedirs(s.logs_dir, exist_ok=True)
        path = os.path.join(s.logs_dir, "daemon.log")
        with contextlib.suppress(OSError):
            if os.path.getsize(path) > 10 * MiB:
                os.replace(path, path + ".1")
        return open(path, "ab")

    async def start(self, restore: bool) -> Dict[str, Any]:
        _assert_event_loop_thread(self.rt._loop)
        s = self.rt.settings
        with contextlib.suppress(FileNotFoundError):
            os.unlink(s.socket_path)
        self._log_fh = self._open_log()
        env = self.rt.child_env()
        self.sigint_sent = False
        self.proc = await asyncio.create_subprocess_exec(
            *self.argv(restore),
            stdin=asyncio.subprocess.DEVNULL,
            stdout=self._log_fh,
            stderr=self._log_fh,
            pass_fds=(self.rt.liveness_r,),
            env=env,
            start_new_session=True,
        )
        deadline = time.monotonic() + s.daemon_start_timeout_secs
        while True:
            if self.proc.returncode is not None:
                raise DaemonDied(f"Blender exited during start-up (code {self.proc.returncode})")
            if time.monotonic() > deadline:
                await self.kill()
                raise DaemonDied("Blender daemon did not open its socket in time")
            if os.path.exists(s.socket_path):
                try:
                    self.reader, self.writer = await asyncio.open_unix_connection(s.socket_path, limit=MAX_SOCKET_LINE + 4096)
                    break
                except OSError:
                    pass
            await asyncio.sleep(0.05)
        line = await self._readline(deadline - time.monotonic())
        msg = json.loads(line)
        if msg.get("event") != "hello":
            raise DaemonDied("unexpected daemon greeting")
        self.hello = msg
        return msg

    async def _readline(self, timeout: Optional[float]) -> bytes:
        assert self.reader is not None
        try:
            if timeout is None:
                line = await self.reader.readline()
            else:
                line = await asyncio.wait_for(self.reader.readline(), max(0.01, timeout))
        except (asyncio.LimitOverrunError, ValueError) as exc:
            raise DaemonDied(f"daemon sent an over-long line: {exc}") from None
        except (ConnectionError, OSError) as exc:
            raise DaemonDied(str(exc)) from None
        if not line:
            raise DaemonDied("daemon connection closed")
        return line

    async def call(
        self, req_id: str, op: str, params: Dict[str, Any], deadline_ts: float, on_event: Optional[Callable[[Dict[str, Any]], None]] = None
    ) -> Dict[str, Any]:
        if not self.alive or self.writer is None:
            raise DaemonDied("daemon is not running")
        if self.sigint_sent:
            raise DaemonDied("daemon already received SIGINT; restart first")
        payload = json.dumps({"id": req_id, "op": op, "params": params, "deadline_ts": deadline_ts}) + "\n"
        try:
            self.writer.write(payload.encode("utf-8"))
            await self.writer.drain()
        except (ConnectionError, OSError) as exc:
            raise DaemonDied(str(exc)) from None
        while True:
            msg = json.loads(await self._readline(None))
            if msg.get("id") != req_id:
                continue
            if msg.get("event"):
                if on_event:
                    on_event(msg)
                continue
            return msg

    def interrupt(self) -> None:
        if self.alive and self.proc is not None:
            self.sigint_sent = True
            with contextlib.suppress(ProcessLookupError):
                os.kill(self.proc.pid, signal.SIGINT)

    async def kill(self) -> None:
        if self.writer is not None:
            with contextlib.suppress(Exception):
                self.writer.close()
        self.writer = None
        self.reader = None
        if self.proc is not None and self.proc.returncode is None:
            with contextlib.suppress(ProcessLookupError):
                os.kill(self.proc.pid, signal.SIGKILL)
            with contextlib.suppress(Exception):
                await asyncio.wait_for(self.proc.wait(), 10)
        if self._log_fh is not None:
            with contextlib.suppress(Exception):
                self._log_fh.close()
            self._log_fh = None


# --------------------------------------------------------------------------------------------
# Runtime
# --------------------------------------------------------------------------------------------
class Runtime:
    def __init__(self, settings: Settings, script_path: Optional[str] = None) -> None:
        self.settings = settings
        self.instance_id = str(uuid.uuid4())
        self.script_sha256 = self._script_sha(script_path or os.path.abspath(__file__))
        self.blender_bin = ""
        self.blender_version: Optional[str] = None
        self.token_store = TokenStore(settings.token_file, settings.token_upload)
        self.jobs: Dict[str, Job] = {}
        self.by_client_id: Dict[str, str] = {}
        self.queue: "asyncio.Queue[Job]" = asyncio.Queue()
        self.queued: List[str] = []
        self.daemon_lock = asyncio.Lock()
        self.daemon: Optional[Daemon] = None
        self.daemon_tainted = False
        self.restart_times: List[float] = []
        self.scene_gen = 0
        self.synced_gen: Optional[int] = 0
        self.pending_sync: Dict[str, Dict[str, Any]] = {}
        self.sync_unverified = False
        self.flush_lock = asyncio.Lock()
        self.last_scene: Optional[Dict[str, Any]] = None
        self.artifacts: Dict[str, Dict[str, Any]] = {}
        self.liveness_r, self.liveness_w = os.pipe()
        self._tasks: List[asyncio.Task] = []
        self._loop: Optional[asyncio.AbstractEventLoop] = None
        self._snap_lock = threading.Lock()
        self.snapshot: Dict[str, Any] = {
            "status": "loading",
            "service": "blender",
            "model": settings.model,
            "loaded": False,
            "stage": "downloading_model",
            "percent": None,
            "detail": "Starting Blender worker",
            "error": None,
            "resources": None,
            "busy": False,
            "active_job_id": None,
            "queue_depth": 0,
            "instance_id": self.instance_id,
            "blender_version": None,
            "cycles_device": None,
            "eevee_available": False,
            "drive_mounted": False,
            "drive_sync_pending": False,
            "drive_sync_state": "synced",
            "dirty_scene": False,
            "daemon_state": "starting",
            "disk_free_gb": None,
            "warmup_secs": None,
            "script_sha256": self.script_sha256,
            "token_loaded": False,
            "restored_from": None,
        }
        self._refresh_sync_fields()

    # ---------------------------------------------------------------- snapshot
    @staticmethod
    def _script_sha(path: str) -> Optional[str]:
        try:
            return sha256_file(path)[1]
        except OSError:
            return None

    def update(self, **fields: Any) -> None:
        with self._snap_lock:
            self.snapshot.update(fields)

    def health(self) -> Dict[str, Any]:
        with self._snap_lock:
            snap = dict(self.snapshot)
        snap["token_loaded"] = self.token_store.token is not None
        return snap

    def set_stage(self, stage: str, percent: Optional[float] = None, detail: Optional[str] = None) -> None:
        self.update(stage=stage, percent=percent, detail=detail)
        emit_progress(stage, percent, detail)

    def _refresh_sync_fields(self) -> None:
        dirty = self.synced_gen != self.scene_gen
        pending = bool(self.pending_sync)
        if pending:
            state = "pending"
        elif self.sync_unverified:
            state = "unverified"
        elif dirty:
            state = "unsaved"
        else:
            state = "synced"
        self.update(dirty_scene=dirty, drive_sync_pending=pending, drive_sync_state=state)

    def mark_scene_changed(self) -> None:
        self.scene_gen += 1
        self.sync_unverified = False
        self._refresh_sync_fields()

    def child_env(self) -> Dict[str, str]:
        env = scrub_env(dict(os.environ))
        env["XDG_CACHE_HOME"] = self.settings.xdg_cache
        return env

    # ---------------------------------------------------------------- lifecycle
    async def start(self) -> None:
        self._loop = asyncio.get_running_loop()
        self._tasks.append(asyncio.create_task(self._token_loop()))
        self._tasks.append(asyncio.create_task(self._boot()))

    async def stop(self) -> None:
        for task in self._tasks:
            task.cancel()
        for task in self._tasks:
            with contextlib.suppress(BaseException):
                await task
        self._tasks.clear()
        if self.daemon is not None:
            await self.daemon.kill()
        await self._kill_batch_group()

    async def _token_loop(self) -> None:
        while True:
            try:
                await asyncio.to_thread(self.token_store.poll)
            except Exception:
                logger.exception("token poll failed")
            self.update(token_loaded=self.token_store.token is not None)
            await asyncio.sleep(self.settings.token_poll_secs)

    def _prepare_dirs(self) -> None:
        s = self.settings
        for d in (s.run_dir, s.socket_dir):
            os.makedirs(d, mode=0o700, exist_ok=True)
            os.chmod(d, 0o700)
        for d in (s.workspace, s.outputs, s.logs_dir, s.xdg_cache):
            os.makedirs(d, exist_ok=True)
        fd = os.open(s.daemon_script + ".tmp", os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(DAEMON_SOURCE)
        os.replace(s.daemon_script + ".tmp", s.daemon_script)

    def _kill_stale_batch(self) -> None:
        path = self.settings.batch_pgid_file
        try:
            pgid = int(open(path, encoding="ascii").read().strip())
        except (OSError, ValueError):
            pgid = 0
        if pgid > 1:
            with contextlib.suppress(OSError):
                os.killpg(pgid, signal.SIGKILL)
                logger.warning("killed stale batch process group %d", pgid)
        with contextlib.suppress(OSError):
            os.unlink(path)

    async def _ensure_blender(self) -> str:
        s = self.settings
        if s.test_mode and s.blender_bin:
            return s.blender_bin
        version = parse_model_version(s.model)
        url, size, sha = BLENDER_RELEASES[version]
        final_dir = os.path.join(s.content_root, f"blender-{version}")
        marker = os.path.join(final_dir, ".cbp-verified")
        binary = os.path.join(final_dir, "blender")

        def _already() -> bool:
            try:
                return open(marker, encoding="ascii").read().strip() == sha and os.path.isfile(binary)
            except OSError:
                return False

        if await asyncio.to_thread(_already):
            return binary
        archive = os.path.join(s.content_root, f"blender-{version}.tar.xz.part")
        loop = asyncio.get_running_loop()
        last = [0.0]

        def _progress(done: int, total: int) -> None:
            now = time.monotonic()
            if now - last[0] >= 1.0 or done >= total:
                last[0] = now
                pct = 100.0 * done / max(1, total)
                loop.call_soon_threadsafe(self.set_stage, "downloading_model", pct, f"Downloading Blender {version}")

        self.set_stage("downloading_model", 0.0, f"Downloading Blender {version}")
        await asyncio.to_thread(download_release, url, size, archive, _progress)
        self.set_stage("downloading_model", 100.0, "Verifying Blender archive")
        try:
            await asyncio.to_thread(verify_release_file, archive, size, sha)
            self.set_stage("downloading_model", 100.0, "Extracting Blender")
            binary = await asyncio.to_thread(extract_release, archive, final_dir)
        finally:
            with contextlib.suppress(OSError):
                os.unlink(archive)

        def _mark() -> None:
            with open(marker, "w", encoding="ascii") as fh:
                fh.write(sha)

        await asyncio.to_thread(_mark)
        self.set_stage("installing_deps", None, "Checking system libraries")
        missing = await asyncio.to_thread(missing_shared_libs, binary)
        pkgs, unknown = apt_packages_for(missing)
        if unknown:
            logger.warning("libraries without an apt mapping: %s", ", ".join(unknown))
        if pkgs:
            self.set_stage("installing_deps", None, "Installing " + " ".join(pkgs))
            await asyncio.to_thread(apt_install, pkgs)
        return binary

    def _warmup_timeout(self) -> float:
        if self.settings.warmup_timeout_secs > 0:
            return self.settings.warmup_timeout_secs
        name = str((self.snapshot.get("resources") or {}).get("gpu_name") or "")
        return 900.0 if ("A100" in name or "H100" in name) else 300.0

    async def _boot(self) -> None:
        try:
            await asyncio.to_thread(self._prepare_dirs)
            await asyncio.to_thread(self._kill_stale_batch)
            self._tasks.append(asyncio.create_task(self._refresh_loop()))
            self._tasks.append(asyncio.create_task(self._cleanup_loop()))
            self.blender_bin = await self._ensure_blender()
            self.set_stage("loading_model", None, "Starting Blender")
            async with self.daemon_lock:
                await self._start_daemon(restore=True, boot=True)
                if not self.settings.skip_warmup:
                    self.set_stage("loading_model", None, "Warming up Cycles")
                    t0 = time.monotonic()
                    res = await self._daemon_simple("warmup", {}, self._warmup_timeout())
                    if res.get("ok"):
                        self.update(warmup_secs=round(time.monotonic() - t0, 2))
                    else:
                        logger.warning("warm-up render failed: %s", res.get("error"))
            self.update(status="ok", loaded=True, stage="ready", percent=100.0, detail=None)
            emit_progress("ready", 100.0)
            self._tasks.append(asyncio.create_task(self._runner()))
        except asyncio.CancelledError:
            raise
        except Exception as exc:
            msg = str(exc) or exc.__class__.__name__
            logger.exception("Blender worker boot failed")
            self.update(status="error", loaded=False, stage="error", error=msg, detail=msg)
            emit_progress("error", None, msg)

    # ---------------------------------------------------------------- daemon management
    async def _start_daemon(self, restore: bool, boot: bool = False) -> Optional[str]:
        """Start (or restart) the daemon. Returns `restored_from`. Caller holds daemon_lock."""
        attempts = 0
        while True:
            attempts += 1
            daemon = Daemon(self)
            self.daemon = daemon
            try:
                hello = await daemon.start(restore=restore)
            except (DaemonDied, OSError, ValueError) as exc:
                await daemon.kill()
                self.daemon = None
                if restore and attempts >= 2:
                    # The autosave probably crashes Blender on load (abort_on_load): set it aside.
                    await asyncio.to_thread(self._quarantine_autosave)
                    restore = False
                    self.update(daemon_state="degraded")
                    continue
                if attempts >= 3:
                    if boot:
                        raise BootError(f"Blender does not start: {exc}") from None
                    self.update(daemon_state="degraded")
                    return None
                continue
            break
        self.daemon_tainted = False
        restored = hello.get("restored_from")
        version = hello.get("blender_version")
        self.blender_version = version
        fields: Dict[str, Any] = {
            "blender_version": version,
            "cycles_device": hello.get("cycles_device"),
        }
        if self.snapshot.get("daemon_state") != "degraded":
            fields["daemon_state"] = "ready"
        if restored:
            fields["restored_from"] = restored
        self.update(**fields)
        if boot and restored:
            self.mark_scene_changed()
        return restored

    def _quarantine_autosave(self) -> None:
        s = self.settings
        os.makedirs(s.quarantine_dir, exist_ok=True)
        stamp = time.strftime("%Y%m%dT%H%M%S")
        for path in (s.autosave, s.autosave_prev, s.autosave_deps):
            if os.path.exists(path):
                with contextlib.suppress(OSError):
                    os.replace(path, os.path.join(s.quarantine_dir, f"{os.path.basename(path).lstrip('.')}.{stamp}"))

    async def _restart_daemon(self, reason: str, crashed: bool) -> Optional[str]:
        """Kill + start again with autosave restore. Caller holds daemon_lock.

        Only unexpected deaths (`crashed=True`) feed the crash-loop breaker; restarts the worker
        causes itself (cancel, timeout, SIGINT taint) never quarantine the autosave.
        """
        logger.warning("restarting Blender daemon: %s", reason)
        self.update(daemon_state="restarting")
        if self.daemon is not None:
            await self.daemon.kill()
        now = time.monotonic()
        self.restart_times = [t for t in self.restart_times if now - t < self.settings.crash_window_secs]
        if crashed:
            self.restart_times.append(now)
        restore = True
        if crashed and len(self.restart_times) > self.settings.crash_max_restarts:
            logger.error("crash loop: %d restarts in %.0fs; quarantining autosave", len(self.restart_times), self.settings.crash_window_secs)
            await asyncio.to_thread(self._quarantine_autosave)
            restore = False
            self.update(daemon_state="degraded")
            self.mark_scene_changed()
        restored = await self._start_daemon(restore=restore)
        return restored

    async def _daemon_simple(self, op: str, params: Dict[str, Any], timeout: float) -> Dict[str, Any]:
        assert self.daemon is not None
        req = str(uuid.uuid4())
        try:
            return await asyncio.wait_for(self.daemon.call(req, op, params, _now() + timeout), timeout)
        except asyncio.TimeoutError:
            self.daemon.interrupt()
            await self._restart_daemon(f"{op} timed out", crashed=False)
            return {"ok": False, "error": {"code": "timeout", "message": f"{op} timed out"}}
        except DaemonDied as exc:
            await self._restart_daemon(f"daemon died during {op}: {exc}", crashed=True)
            return {"ok": False, "error": {"code": "daemon_crashed", "message": str(exc)}}

    # ---------------------------------------------------------------- background refresh
    def _collect_slow(self) -> Dict[str, Any]:
        s = self.settings
        out: Dict[str, Any] = {}
        try:
            usage = shutil.disk_usage(s.content_root if os.path.isdir(s.content_root) else "/")
            out["disk_free_gb"] = round(usage.free / GiB, 2)
            out["_disk_free"] = usage.free
            out["_disk_used_frac"] = usage.used / usage.total if usage.total else 0.0
            out["_disk"] = (round(usage.used / GiB, 2), round(usage.total / GiB, 2))
        except OSError:
            pass
        out["drive_mounted"] = is_drive_mounted(s.drive_root, s.drive_mounted_override)
        resources: Dict[str, Any] = {"gpu_name": None, "vram_used_mb": None, "vram_total_mb": None}
        try:
            proc = subprocess.run(
                ["nvidia-smi", "--query-gpu=name,memory.used,memory.total", "--format=csv,noheader,nounits"],
                capture_output=True,
                text=True,
                timeout=2.0,
                check=False,
            )
            if proc.returncode == 0 and proc.stdout.strip():
                parts = [p.strip() for p in proc.stdout.strip().splitlines()[0].split(",")]
                if len(parts) >= 3:
                    resources["gpu_name"] = parts[0]
                    resources["gpu_model"] = parts[0]
                    with contextlib.suppress(ValueError):
                        resources["vram_used_mb"] = float(parts[1])
                        resources["vram_total_mb"] = float(parts[2])
        except (OSError, subprocess.SubprocessError):
            pass
        try:
            meminfo: Dict[str, float] = {}
            with open("/proc/meminfo", encoding="utf-8") as fh:
                for line in fh:
                    key, _, rest = line.partition(":")
                    with contextlib.suppress(ValueError, IndexError):
                        meminfo[key] = float(rest.split()[0])
            if meminfo.get("MemTotal"):
                resources["ram_total_mb"] = round(meminfo["MemTotal"] / 1024.0, 1)
                resources["ram_used_mb"] = round((meminfo["MemTotal"] - meminfo.get("MemAvailable", 0.0)) / 1024.0, 1)
        except OSError:
            pass
        if "_disk" in out:
            resources["disk_used_gb"], resources["disk_total_gb"] = out.pop("_disk")
        resources["cpu_cores"] = os.cpu_count()
        out["resources"] = resources
        return out

    async def _refresh_loop(self) -> None:
        pending: Optional["asyncio.Future[Dict[str, Any]]"] = None
        while True:
            try:
                # A hung FUSE mount must not pile up executor threads: one probe at a time.
                if pending is None or pending.done():
                    pending = asyncio.ensure_future(asyncio.to_thread(self._collect_slow))
                done, _ = await asyncio.wait({pending}, timeout=10.0)
                if pending in done:
                    fields = pending.result()
                    pending = None
                    self.disk_free = fields.pop("_disk_free", None)
                    self.disk_used_frac = fields.pop("_disk_used_frac", 0.0)
                    self.update(**fields)
                else:
                    logger.warning("system probe still running after 10s (Drive mount hung?)")
            except asyncio.CancelledError:
                raise
            except Exception:
                pending = None
                logger.debug("refresh failed", exc_info=True)
            await asyncio.sleep(self.settings.refresh_secs)

    disk_free: Optional[int] = None
    disk_used_frac: float = 0.0

    def _cleanup_once(self) -> None:
        now = _now()
        s = self.settings
        for rel, info in list(self.artifacts.items()):
            if now >= info["expires"]:
                with contextlib.suppress(OSError):
                    os.unlink(info["abs"])
                self.artifacts.pop(rel, None)
        # Orphans (cancelled/failed renders, exporter temp dirs) expire by mtime.
        known = {info["abs"] for info in self.artifacts.values()}
        with contextlib.suppress(OSError), os.scandir(s.outputs) as it:
            for entry in it:
                if entry.path in known:
                    continue
                with contextlib.suppress(OSError):
                    if now - entry.stat(follow_symlinks=False).st_mtime < s.output_retention_secs:
                        continue
                    if entry.is_dir(follow_symlinks=False):
                        shutil.rmtree(entry.path, ignore_errors=True)
                    else:
                        os.unlink(entry.path)
        if self.disk_used_frac > s.disk_high_water:
            for rel, info in sorted(self.artifacts.items(), key=lambda kv: kv[1]["created"]):
                with contextlib.suppress(OSError):
                    os.unlink(info["abs"])
                self.artifacts.pop(rel, None)
                usage = shutil.disk_usage(s.content_root if os.path.isdir(s.content_root) else "/")
                if usage.total and usage.used / usage.total <= s.disk_high_water:
                    break

    async def _cleanup_loop(self) -> None:
        while True:
            await asyncio.sleep(self.settings.cleanup_secs)
            try:
                await asyncio.to_thread(self._cleanup_once)
                now = _now()
                for job_id, job in list(self.jobs.items()):
                    if job.finished and job.finished_at and now - job.finished_at > self.settings.job_retention_secs:
                        self._forget(job_id)
            except asyncio.CancelledError:
                raise
            except Exception:
                logger.debug("cleanup failed", exc_info=True)

    def _forget(self, job_id: str) -> None:
        job = self.jobs.pop(job_id, None)
        if job and job.client_request_id:
            self.by_client_id.pop(job.client_request_id, None)

    def _trim_jobs(self) -> None:
        finished = [j for j in self.jobs.values() if j.finished]
        if len(self.jobs) <= MAX_JOBS_KEPT:
            return
        finished.sort(key=lambda j: j.finished_at or 0)
        for job in finished[: len(self.jobs) - MAX_JOBS_KEPT]:
            self._forget(job.job_id)

    # ---------------------------------------------------------------- job submission
    def drive_mounted_now(self) -> bool:
        return is_drive_mounted(self.settings.drive_root, self.settings.drive_mounted_override)

    def root_dir(self, root: str) -> str:
        s = self.settings
        if root == "workspace":
            return s.workspace
        if root == "outputs":
            return s.outputs
        if root == "drive":
            return s.drive_root
        raise ApiError("invalid_request", "root must be workspace, outputs or drive")

    def resolve_target(self, value: Any, *, for_write: bool, default_suffix: str = ".blend") -> Tuple[str, str, bool]:
        """`name` or `drive:rel` -> (abs path, display, is_drive). Blocking IO (mount + realpath)."""
        if not isinstance(value, str) or not value:
            raise ApiError("invalid_request", "a file name is required")
        is_drive = value.startswith("drive:")
        rel = value[len("drive:"):] if is_drive else value
        validate_relpath(rel, for_write=for_write)
        if default_suffix and not rel.lower().endswith(default_suffix):
            rel = rel + default_suffix
        if is_drive:
            if not self.drive_mounted_now():
                raise ApiError("drive_not_mounted", "Google Drive is not mounted on the VM")
            root = self.settings.drive_root
        else:
            root = self.settings.workspace
        if for_write:
            parent_rel = os.path.dirname(rel)
            if parent_rel:
                resolve_in_root(root, parent_rel)
                os.makedirs(os.path.join(os.path.realpath(root), parent_rel), exist_ok=True)
        path = resolve_in_root(root, rel)
        if for_write:
            if os.path.islink(path):
                raise ApiError("path_forbidden", "target is a symlink")
        else:
            try:
                st = os.stat(path)
            except FileNotFoundError:
                raise ApiError("file_not_found", f"{value} does not exist") from None
            if not stat.S_ISREG(st.st_mode):
                raise ApiError("path_invalid", f"{value} is not a regular file")
        return path, ("drive:" if is_drive else "") + rel, is_drive

    @staticmethod
    def _int_param(params: Dict[str, Any], key: str, default: Optional[int], lo: int, hi: int) -> Optional[int]:
        val = params.get(key, default)
        if val is None:
            return None
        if isinstance(val, bool) or not isinstance(val, int) or not lo <= val <= hi:
            raise ApiError("invalid_request", f"{key} must be an integer in {lo}..{hi}")
        return val

    @staticmethod
    def _res_param(params: Dict[str, Any], default: Optional[List[int]]) -> Optional[List[int]]:
        val = params.get("res", default)
        if val is None:
            return None
        if (
            not isinstance(val, (list, tuple))
            or len(val) != 2
            or any(isinstance(v, bool) or not isinstance(v, int) or not 16 <= v <= 4096 for v in val)
        ):
            raise ApiError("invalid_request", "res must be [width, height] with values 16..4096")
        return [int(val[0]), int(val[1])]

    @staticmethod
    def _bool_param(params: Dict[str, Any], key: str, default: bool) -> bool:
        val = params.get(key, default)
        if not isinstance(val, bool):
            raise ApiError("invalid_request", f"{key} must be a boolean")
        return val

    def validate_params(self, job_type: str, params: Dict[str, Any]) -> Dict[str, Any]:
        """Static validation at submit time (400/422). Returns the normalised params."""
        p: Dict[str, Any] = {}
        if job_type == "exec":
            code = params.get("code")
            if not isinstance(code, str) or not code:
                raise ApiError("invalid_request", "code must be a non-empty string")
            if len(code.encode("utf-8", "surrogatepass")) > MAX_CODE_BYTES:
                raise ApiError("payload_too_large", "code is larger than 4 MiB")
            args = params.get("args", {})
            if args is None:
                args = {}
            if not isinstance(args, dict):
                raise ApiError("invalid_request", "args must be an object")
            if len(json.dumps(args)) > MAX_ARGS_BYTES:
                raise ApiError("payload_too_large", "args is larger than 1 MiB")
            p = {"code": code, "args": args}
        elif job_type == "preview":
            p = {
                "res": self._res_param(params, [512, 512]),
                "samples": self._int_param(params, "samples", 16, 1, 4096),
                "auto_camera": self._bool_param(params, "auto_camera", True),
            }
        elif job_type == "render":
            engine = params.get("engine", "cycles")
            if not isinstance(engine, str):
                raise ApiError("invalid_request", "engine must be a string")
            if engine.lower() != "cycles":
                raise ApiError("engine_unavailable", "only the Cycles engine is available (EEVEE is not supported yet)")
            pre_code = params.get("pre_code")
            if pre_code is not None and (not isinstance(pre_code, str) or len(pre_code.encode("utf-8", "surrogatepass")) > MAX_CODE_BYTES):
                raise ApiError("invalid_request", "pre_code must be a string of at most 4 MiB")
            p = {
                "res": self._res_param(params, None),
                "samples": self._int_param(params, "samples", None, 1, 65536),
                "frame": self._int_param(params, "frame", None, -1048574, 1048574),
                "pre_code": pre_code or None,
                "auto_camera": self._bool_param(params, "auto_camera", True),
            }
        elif job_type == "export":
            fmt = params.get("format")
            if not isinstance(fmt, str):
                raise ApiError("invalid_request", "format is required")
            fmt = fmt.lower()
            if fmt not in EXPORT_FORMATS:
                raise ApiError("format_unsupported", f"format must be one of {', '.join(EXPORT_FORMATS)}")
            p = {"format": fmt, "selected": self._bool_param(params, "selected", False)}
        elif job_type == "scene":
            p = {}
        elif job_type == "reset":
            p = {"empty": self._bool_param(params, "empty", False)}
        elif job_type == "save":
            target = params.get("target")
            if not isinstance(target, str) or not target:
                raise ApiError("invalid_request", "target is required")
            rel = target[len("drive:"):] if target.startswith("drive:") else target
            validate_relpath(rel, for_write=True)
            p = {"target": target}
        elif job_type == "open":
            source = params.get("source")
            if not isinstance(source, str) or not source:
                raise ApiError("invalid_request", "source is required")
            rel = source[len("drive:"):] if source.startswith("drive:") else source
            validate_relpath(rel)
            p = {"source": source}
        elif job_type == "batch":
            spec, frames = parse_frames(params.get("frames"))
            blend = params.get("blend")
            out = params.get("out")
            for key, val in (("blend", blend), ("out", out)):
                if not isinstance(val, str) or not val:
                    raise ApiError("invalid_request", f"{key} is required")
                rel = val[len("drive:"):] if val.startswith("drive:") else val
                validate_relpath(rel, for_write=(key == "out"))
            p = {
                "blend": blend,
                "out": out,
                "frames": params.get("frames"),
                "frames_spec": spec,
                "frame_list": frames,
                "samples": self._int_param(params, "samples", None, 1, 65536),
                "res": self._res_param(params, None),
                "trust_blend_scripts": self._bool_param(params, "trust_blend_scripts", False),
            }
        else:
            raise ApiError("invalid_request", f"type must be one of {', '.join(JOB_TYPES)}")
        return p

    def submit(self, body: Dict[str, Any]) -> Tuple[Job, bool]:
        """Validate + enqueue. Returns (job, created). Runs in the event loop; no IO."""
        if self.snapshot.get("error"):
            raise ApiError("not_ready", f"Blender worker failed to start: {self.snapshot.get('error')}", retryable=False)
        if not self.snapshot.get("loaded"):
            raise ApiError("not_ready", "Blender is still starting")
        crid = body.get("client_request_id")
        if crid is not None:
            if not isinstance(crid, str) or not 1 <= len(crid) <= MAX_CLIENT_REQUEST_ID:
                raise ApiError("invalid_request", "client_request_id must be a string of 1-128 characters")
            existing = self.by_client_id.get(crid)
            if existing and existing in self.jobs:
                return self.jobs[existing], False
        job_type = body.get("type")
        if job_type not in JOB_TYPES:
            raise ApiError("invalid_request", f"type must be one of {', '.join(JOB_TYPES)}")
        params = body.get("params") or {}
        if not isinstance(params, dict):
            raise ApiError("invalid_request", "params must be an object")
        timeout = body.get("timeout_secs", DEFAULT_TIMEOUT_SECS)
        if isinstance(timeout, bool) or not isinstance(timeout, (int, float)) or not 1 <= timeout <= MAX_TIMEOUT_SECS:
            raise ApiError("invalid_request", f"timeout_secs must be 1..{MAX_TIMEOUT_SECS}")
        norm = self.validate_params(job_type, params)
        if job_type in ("save", "batch") and any(
            isinstance(v, str) and v.startswith("drive:") for v in (norm.get("target"), norm.get("blend"), norm.get("out"))
        ):
            if not self.snapshot.get("drive_mounted"):
                raise ApiError("drive_not_mounted", "Google Drive is not mounted on the VM")
        if job_type == "open" and norm["source"].startswith("drive:") and not self.snapshot.get("drive_mounted"):
            raise ApiError("drive_not_mounted", "Google Drive is not mounted on the VM")
        if self.disk_free is not None and self.disk_free < self.settings.disk_min_free_bytes:
            raise ApiError("insufficient_storage", "less than 2 GiB free on /content")
        if len(self.queued) >= self.settings.queue_max:
            raise ApiError("queue_full", f"queue already holds {len(self.queued)} jobs")
        job = Job(job_type, norm, float(timeout), crid, self.instance_id)
        self.jobs[job.job_id] = job
        if crid:
            self.by_client_id[crid] = job.job_id
        self.queued.append(job.job_id)
        self.queue.put_nowait(job)
        self.update(queue_depth=len(self.queued))
        self._trim_jobs()
        return job, True

    async def cancel(self, job: Job) -> None:
        if job.finished:
            return
        if job.status == "queued":
            with contextlib.suppress(ValueError):
                self.queued.remove(job.job_id)
            self.update(queue_depth=len(self.queued))
            self._finish(job, "cancelled", error={"code": "cancelled", "message": "cancelled before it started"})
            return
        job.status = "cancelling"
        job.cancel_requested.set()

    def _finish(self, job: Job, status: str, error: Optional[Dict[str, Any]] = None) -> None:
        job.status = status
        if error is not None:
            job.error = error
        job.finished_at = _now()
        if job.progress.get("phase") == "queued":
            job.progress = {**job.progress, "text": status}
        # Snapshot first, so a client woken by `done` already sees busy=false (R3).
        if self.snapshot.get("active_job_id") == job.job_id:
            self.update(busy=False, active_job_id=None)
        job.done.set()

    # ---------------------------------------------------------------- runner
    async def _runner(self) -> None:
        while True:
            job = await self.queue.get()
            with contextlib.suppress(ValueError):
                self.queued.remove(job.job_id)
            self.update(queue_depth=len(self.queued))
            if job.finished:
                continue
            try:
                await self._run_job(job)
            except asyncio.CancelledError:
                raise
            except Exception as exc:
                logger.exception("job %s crashed", job.job_id)
                if not job.finished:
                    self._finish(job, "failed", {"code": "internal_error", "message": str(exc)})
            finally:
                self.update(busy=False, active_job_id=None)

    def _is_mutating(self, job: Job) -> bool:
        return job.type in ("exec", "reset", "open") or (job.type == "render" and bool(job.params.get("pre_code")))

    async def _run_job(self, job: Job) -> None:
        job.status = "running"
        job.started_at = _now()
        job.progress = {"phase": "running", "current": None, "total": None, "unit": None, "text": "Running"}
        self.update(busy=True, active_job_id=job.job_id)
        if self._is_mutating(job):
            self.mark_scene_changed()
        if job.type == "batch":
            await self._run_batch(job)
            return
        async with self.daemon_lock:
            await self._run_daemon_job(job)
            if self.daemon_tainted or self.daemon is None or not self.daemon.alive:
                dead = self.daemon is None or not self.daemon.alive
                restored = await self._restart_daemon("daemon tainted by an interrupt" if not dead else "daemon gone after job", crashed=dead and not self.daemon_tainted)
                if restored:
                    self.update(restored_from=restored)

    async def _prepare_daemon_params(self, job: Job) -> Dict[str, Any]:
        p = dict(job.params)
        s = self.settings
        if job.type in ("preview", "render"):
            p["out"] = os.path.join(s.outputs, f"{job.job_id}.png")
        elif job.type == "export":
            p["out"] = os.path.join(s.outputs, f"{job.job_id}{EXPORT_SUFFIX[p['format']]}")
        elif job.type == "save":
            path, display, is_drive = await asyncio.to_thread(self.resolve_target, p["target"], for_write=True)
            p.update(path=path, display=display, is_drive=is_drive)
        elif job.type == "open":
            path, display, is_drive = await asyncio.to_thread(self.resolve_target, p["source"], for_write=False)
            p.update(path=path, display=display, is_drive=is_drive)
        return p

    def _apply_final(self, job: Job, final: Dict[str, Any]) -> None:
        job.stdout = final.get("stdout") or ""
        job.stderr = final.get("stderr") or ""
        job.output_truncated = bool(final.get("output_truncated"))
        if final.get("cycles_device"):
            self.update(cycles_device=final["cycles_device"])

    async def _run_daemon_job(self, job: Job) -> None:
        if self.daemon is None or not self.daemon.alive:
            restored = await self._restart_daemon("daemon not running", crashed=True)
            if self.daemon is None:
                self._finish(job, "failed", {"code": "daemon_unavailable", "message": "Blender daemon could not be started"})
                return
            job.scene_restored_from = restored
        try:
            params = await self._prepare_daemon_params(job)
        except ApiError as exc:
            self._finish(job, "failed", {"code": exc.code, "message": exc.message})
            return
        daemon = self.daemon
        assert daemon is not None
        deadline = _now() + job.timeout_secs

        def on_event(msg: Dict[str, Any]) -> None:
            if msg.get("event") == "progress":
                cur, total = msg.get("current"), msg.get("total")
                unit = msg.get("unit")
                text = f"{msg.get('phase', 'rendering').capitalize()}"
                if cur is not None and total:
                    text += f" {cur}/{total} {unit or ''}".rstrip()
                job.progress = {"phase": msg.get("phase") or "rendering", "current": cur, "total": total, "unit": unit, "text": text}

        call = asyncio.create_task(daemon.call(job.job_id, job.type, params, deadline, on_event))
        cancel_wait = asyncio.create_task(job.cancel_requested.wait())
        try:
            done, _ = await asyncio.wait({call, cancel_wait}, timeout=job.timeout_secs, return_when=asyncio.FIRST_COMPLETED)
        finally:
            cancel_wait.cancel()
        if call in done:
            try:
                final = call.result()
            except DaemonDied as exc:
                restored = await self._restart_daemon(f"daemon died: {exc}", crashed=True)
                job.scene_restored_from = restored
                self._finish(job, "failed", {"code": "daemon_crashed", "message": f"Blender crashed while running the job: {exc}"})
                return
            await self._complete_from_final(job, final, params)
            return
        # Cancelled or timed out.
        outcome = "cancelled" if job.cancel_requested.is_set() else "timed_out"
        message = "cancelled by request" if outcome == "cancelled" else f"timed out after {job.timeout_secs:g}s"
        if job.type in SIGINT_OPS:
            daemon.interrupt()
            self.daemon_tainted = True
            try:
                final = await asyncio.wait_for(asyncio.shield(call), self.settings.sigint_grace_secs)
                self._apply_final(job, final)
                self._finish(job, outcome, {"code": outcome, "message": message})
                return
            except (asyncio.TimeoutError, DaemonDied):
                pass
        call.cancel()
        with contextlib.suppress(BaseException):
            await call
        restored = await self._restart_daemon(f"job {outcome}", crashed=False)
        job.scene_restored_from = restored
        self._finish(job, outcome, {"code": outcome, "message": message})

    async def _complete_from_final(self, job: Job, final: Dict[str, Any], params: Dict[str, Any]) -> None:
        self._apply_final(job, final)
        if not final.get("ok"):
            err = final.get("error") or {"code": "bpy_error", "message": "unknown error"}
            self._finish(job, "failed", err)
            return
        result = final.get("result") or {}
        artifact_abs = result.pop("artifact", None)
        if artifact_abs:
            try:
                size, digest = await asyncio.to_thread(sha256_file, artifact_abs)
            except OSError as exc:
                self._finish(job, "failed", {"code": "artifact_missing", "message": str(exc)})
                return
            rel_out = os.path.relpath(artifact_abs, self.settings.outputs)
            expires = _now() + self.settings.output_retention_secs
            self.artifacts[rel_out] = {"abs": artifact_abs, "created": _now(), "expires": expires}
            job.artifact = {
                "path": f"outputs/{rel_out}",
                "root": "workspace",
                "size": size,
                "sha256": digest,
                "expires_at": utc_now_iso(expires),
            }
        if job.type == "save" and params.get("is_drive"):
            self.pending_sync[params["path"]] = {"rel": params["display"][len("drive:"):], "gen": self.scene_gen}
            self.sync_unverified = False
            self._refresh_sync_fields()
        if job.type == "scene":
            self.last_scene = result
        job.result = result
        self._finish(job, "succeeded")
        if self.snapshot.get("daemon_state") == "degraded" and self.restart_times and time.monotonic() - self.restart_times[-1] > self.settings.crash_window_secs:
            self.update(daemon_state="ready")

    # ---------------------------------------------------------------- batch
    def _batch_paths(self, job: Job) -> Tuple[str, str]:
        p = job.params
        blend, _, _ = self.resolve_target(p["blend"], for_write=False)
        out_val = p["out"]
        is_drive = out_val.startswith("drive:")
        rel = out_val[len("drive:"):] if is_drive else out_val
        validate_relpath(rel, for_write=True)
        if is_drive and not self.drive_mounted_now():
            raise ApiError("drive_not_mounted", "Google Drive is not mounted on the VM")
        root = self.settings.drive_root if is_drive else self.settings.workspace
        resolve_in_root(root, rel)
        out_dir = os.path.join(os.path.realpath(root), rel)
        os.makedirs(out_dir, exist_ok=True)
        resolve_in_root(root, rel)
        # Resume: drop frames that are empty or lack the PNG IEND trailer (killed mid-write).
        for n in p["frame_list"]:
            path = os.path.join(out_dir, frame_filename(n))
            if os.path.lexists(path):
                if os.path.islink(path) or not png_is_complete(path):
                    with contextlib.suppress(OSError):
                        os.unlink(path)
        return blend, out_dir

    def batch_argv(self, blend: str, out_dir: str, job: Job) -> List[str]:
        p = job.params
        expr_params = {
            "samples": p.get("samples"),
            "res": p.get("res"),
            "force_cpu": self.settings.force_cpu,
        }
        expr = build_batch_expr(expr_params)
        return [
            self.blender_bin,
            "-b",
            "--factory-startup",
            "--enable-autoexec" if p.get("trust_blend_scripts") else "--disable-autoexec",
            "--gpu-backend",
            "opengl",
            "--log",
            "render",
            "--python-exit-code",
            "1",
            blend,
            "--python-expr",
            expr,
            "-o",
            os.path.join(out_dir, "frame_####"),
            "-F",
            "PNG",
            "-f",
            p["frames_spec"],
        ]

    async def _run_batch(self, job: Job) -> None:
        try:
            blend, out_dir = await asyncio.to_thread(self._batch_paths, job)
        except ApiError as exc:
            self._finish(job, "failed", {"code": exc.code, "message": exc.message})
            return
        _assert_event_loop_thread(self._loop)
        expected = job.params["frame_list"]
        total = len(expected)
        env = self.child_env()
        env["CBP_LIVENESS_FD"] = str(self.liveness_r)
        proc = await asyncio.create_subprocess_exec(
            *self.batch_argv(blend, out_dir, job),
            stdin=asyncio.subprocess.DEVNULL,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.STDOUT,
            pass_fds=(self.liveness_r,),
            env=env,
            start_new_session=True,
            limit=MAX_SOCKET_LINE,
        )
        await asyncio.to_thread(self._write_pgid, proc.pid)
        buf = OutputBuffer()
        written: set = set()
        saved_count = [0]
        state = {"device": None}
        re_fra = re.compile(r"Fra:\s*(\d+)")
        re_sample = re.compile(r"Sample (\d+)/(\d+)")
        re_eevee = re.compile(r"Rendering (\d+) / (\d+) samples")
        re_saved = re.compile(r"Saved: '(.+)'")

        def on_line(line: str) -> None:
            if line.startswith("@@CBP "):
                with contextlib.suppress(ValueError):
                    msg = json.loads(line[6:])
                    if msg.get("event") == "frame_written" and isinstance(msg.get("frame"), int):
                        written.add(msg["frame"])
                    if msg.get("event") == "ready" and msg.get("device"):
                        state["device"] = msg["device"]
                return
            m = re_saved.search(line)
            if m:
                saved_count[0] += 1
            text = None
            fm = re_fra.search(line)
            sm = re_sample.search(line) or re_eevee.search(line)
            if fm or sm:
                text = (f"Frame {fm.group(1)} " if fm else "") + (f"sample {sm.group(1)}/{sm.group(2)}" if sm else "")
            done_frames = max(len(written), saved_count[0])
            job.progress = {
                "phase": "rendering",
                "current": min(done_frames, total),
                "total": total,
                "unit": "frame",
                "text": (text or f"Frame {done_frames}/{total}").strip(),
            }

        async def pump() -> None:
            assert proc.stdout is not None
            while True:
                try:
                    raw = await proc.stdout.readline()
                except (asyncio.LimitOverrunError, ValueError):
                    raw = await proc.stdout.read(65536)
                if not raw:
                    break
                buf.feed(raw)
                on_line(raw.decode("utf-8", "replace").rstrip("\n"))

        pump_task = asyncio.create_task(pump())
        wait_task = asyncio.create_task(proc.wait())
        cancel_wait = asyncio.create_task(job.cancel_requested.wait())
        try:
            done, _ = await asyncio.wait({wait_task, cancel_wait}, timeout=job.timeout_secs, return_when=asyncio.FIRST_COMPLETED)
        finally:
            cancel_wait.cancel()
        outcome: Optional[str] = None
        if wait_task not in done:
            outcome = "cancelled" if job.cancel_requested.is_set() else "timed_out"
            with contextlib.suppress(ProcessLookupError, PermissionError):
                os.killpg(proc.pid, signal.SIGINT)
            try:
                await asyncio.wait_for(asyncio.shield(wait_task), self.settings.sigint_grace_secs)
            except asyncio.TimeoutError:
                with contextlib.suppress(ProcessLookupError, PermissionError):
                    os.killpg(proc.pid, signal.SIGKILL)
                with contextlib.suppress(Exception):
                    await asyncio.wait_for(wait_task, 10)
        with contextlib.suppress(Exception):
            await asyncio.wait_for(pump_task, 10)
        # Anything left in the group (helpers) goes too.
        with contextlib.suppress(ProcessLookupError, PermissionError):
            os.killpg(proc.pid, signal.SIGKILL)
        await asyncio.to_thread(self._clear_pgid)
        job.stdout = buf.text()
        job.output_truncated = buf.truncated
        if state["device"]:
            self.update(cycles_device=state["device"])
        missing = await asyncio.to_thread(self._missing_frames, out_dir, expected)
        out_display = job.params["out"]
        job.result = {
            "out": out_display,
            "frames_expected": total,
            "frames_written": total - len(missing),
            "missing": missing[:100],
            "returncode": proc.returncode,
        }
        if out_display.startswith("drive:"):
            rel = out_display[len("drive:"):]
            for n in expected:
                if n not in missing:
                    self.pending_sync[os.path.join(out_dir, frame_filename(n))] = {
                        "rel": f"{rel}/{frame_filename(n)}",
                        "gen": None,
                    }
            self._refresh_sync_fields()
        if outcome:
            self._finish(job, outcome, {"code": outcome, "message": f"batch {outcome}"})
            return
        if proc.returncode != 0 or missing:
            msg = f"{len(missing)} of {total} frames missing or invalid" if missing else f"blender exited with {proc.returncode}"
            self._finish(job, "failed", {"code": "frames_missing" if missing else "batch_failed", "message": msg, "missing": missing[:100]})
            return
        self._finish(job, "succeeded")

    def _write_pgid(self, pid: int) -> None:
        with open(self.settings.batch_pgid_file, "w", encoding="ascii") as fh:
            fh.write(str(pid))

    def _clear_pgid(self) -> None:
        with contextlib.suppress(OSError):
            os.unlink(self.settings.batch_pgid_file)

    @staticmethod
    def _missing_frames(out_dir: str, expected: Sequence[int]) -> List[int]:
        return [n for n in expected if not png_is_complete(os.path.join(out_dir, frame_filename(n)))]

    async def _kill_batch_group(self) -> None:
        await asyncio.to_thread(self._kill_stale_batch)

    # ---------------------------------------------------------------- scene
    async def scene_snapshot(self) -> Dict[str, Any]:
        if self.daemon_lock.locked() or self.queued or self.snapshot.get("busy"):
            return {"stale": True, "scene": self.last_scene}
        async with self.daemon_lock:
            if self.daemon is None or not self.daemon.alive:
                return {"stale": True, "scene": self.last_scene}
            res = await self._daemon_simple("scene", {}, self.settings.scene_timeout_secs)
        if res.get("ok"):
            self.last_scene = res.get("result") or {}
            return {"stale": False, "scene": self.last_scene}
        return {"stale": True, "scene": self.last_scene}

    # ---------------------------------------------------------------- flush (§2.7)
    def _flush_blocking(self, items: Dict[str, Dict[str, Any]], timeout: float) -> Tuple[str, List[str]]:
        """Returns (state, verified_paths). Native Colab Drive mounts have no remote hash verification."""
        _ = (items, timeout)
        os.sync()
        return "unverified", []

    async def flush(self, timeout: float) -> Dict[str, Any]:
        async with self.flush_lock:
            items = dict(self.pending_sync)
            if not items:
                await asyncio.to_thread(os.sync)
                self._refresh_sync_fields()
                return self._sync_body()
            if not await asyncio.to_thread(self.drive_mounted_now):
                raise ApiError("drive_not_mounted", "Google Drive is not mounted on the VM")
            state, verified = await asyncio.to_thread(self._flush_blocking, items, timeout)
            gens = [items[p].get("gen") for p in verified]
            for path in verified:
                self.pending_sync.pop(path, None)
            if state == "synced":
                for gen in gens:
                    if gen is not None and gen == self.scene_gen:
                        self.synced_gen = gen
                self.sync_unverified = False
            elif state == "unverified":
                self.sync_unverified = True
                self.pending_sync.clear()
            self._refresh_sync_fields()
            if state == "timeout":
                raise ApiError("drive_sync_timeout", f"{len(items) - len(verified)} file(s) not yet uploaded to Google Drive")
            return self._sync_body()

    def _sync_body(self) -> Dict[str, Any]:
        snap = self.health()
        return {
            "drive_sync_pending": snap["drive_sync_pending"],
            "drive_sync_state": snap["drive_sync_state"],
            "dirty_scene": snap["dirty_scene"],
        }

    # ---------------------------------------------------------------- files
    def list_files(self, root: str, prefix: str) -> Dict[str, Any]:
        base = self.root_dir(root)
        if root == "drive" and not self.drive_mounted_now():
            raise ApiError("drive_not_mounted", "Google Drive is not mounted on the VM")
        if not os.path.isdir(base):
            return {"files": [], "truncated": False}
        directory_rel, name_prefix = prefix, ""
        if prefix:
            candidate = resolve_in_root(base, prefix)
            if not os.path.isdir(candidate):
                directory_rel, name_prefix = os.path.dirname(prefix), os.path.basename(prefix)
        directory = resolve_in_root(base, directory_rel) if directory_rel else os.path.realpath(base)
        files: List[Dict[str, Any]] = []
        truncated = False
        try:
            with os.scandir(directory) as it:
                for entry in it:
                    if name_prefix and not entry.name.startswith(name_prefix):
                        continue
                    if len(files) >= MAX_LS_ENTRIES:
                        truncated = True
                        break
                    try:
                        st = entry.stat(follow_symlinks=False)
                    except OSError:
                        continue
                    if stat.S_ISDIR(st.st_mode):
                        kind = "dir"
                    elif stat.S_ISREG(st.st_mode):
                        kind = "file"
                    elif stat.S_ISLNK(st.st_mode):
                        kind = "symlink"
                    else:
                        kind = "other"
                    rel = f"{directory_rel}/{entry.name}" if directory_rel else entry.name
                    files.append({"path": rel, "size": st.st_size if kind == "file" else None, "mtime": utc_now_iso(st.st_mtime), "type": kind})
        except FileNotFoundError:
            raise ApiError("file_not_found", "directory does not exist") from None
        except NotADirectoryError:
            raise ApiError("path_invalid", "not a directory") from None
        except OSError as exc:
            if exc.errno == errno.EIO:
                raise ApiError("drive_io_error", "I/O error while listing") from None
            raise
        files.sort(key=lambda f: f["path"])
        return {"files": files, "truncated": truncated}

    def open_for_read(self, root: str, rel: str) -> Tuple[int, int, str]:
        validate_relpath(rel)
        base = self.root_dir(root)
        if root == "drive" and not self.drive_mounted_now():
            raise ApiError("drive_not_mounted", "Google Drive is not mounted on the VM")
        path = resolve_in_root(base, rel)
        try:
            fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0))
        except FileNotFoundError:
            raise ApiError("file_not_found", f"{rel} does not exist") from None
        except OSError as exc:
            if exc.errno == errno.ELOOP:
                raise ApiError("path_forbidden", "symlinks are not followed") from None
            if exc.errno == errno.EIO:
                raise ApiError("drive_io_error", "I/O error") from None
            if exc.errno in (errno.EISDIR, errno.ENXIO):
                raise ApiError("path_invalid", f"{rel} is not a regular file") from None
            raise
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            os.close(fd)
            raise ApiError("path_invalid", f"{rel} is not a regular file")
        # Back to blocking reads for the stream (O_NONBLOCK only guarded against FIFOs).
        flags = fcntl.fcntl(fd, fcntl.F_GETFL)
        fcntl.fcntl(fd, fcntl.F_SETFL, flags & ~os.O_NONBLOCK)
        return fd, st.st_size, path

    def mark_downloaded(self, abs_path: str) -> None:
        for info in self.artifacts.values():
            if info["abs"] == abs_path:
                info["expires"] = min(info["expires"], _now() + self.settings.downloaded_grace_secs)

    def prepare_write(self, root: str, rel: str) -> Tuple[str, str]:
        """Validate + create parents. Returns (target_path, temp_path)."""
        validate_relpath(rel, for_write=True)
        if rel == RESTORE_FILE_NAME and root != "workspace":
            raise ApiError("path_invalid", "names starting with '.' cannot be written")
        base = self.root_dir(root)
        if root == "drive" and not self.drive_mounted_now():
            raise ApiError("drive_not_mounted", "Google Drive is not mounted on the VM")
        parent_rel = os.path.dirname(rel)
        if parent_rel:
            resolve_in_root(base, parent_rel)
        os.makedirs(os.path.join(os.path.realpath(base), parent_rel) if parent_rel else os.path.realpath(base), exist_ok=True)
        if parent_rel:
            resolve_in_root(base, parent_rel)
        target = resolve_in_root(base, rel)
        if os.path.islink(target):
            raise ApiError("path_forbidden", "target is a symlink")
        if os.path.isdir(target):
            raise ApiError("path_invalid", "target is a directory")
        tmp = os.path.join(os.path.dirname(target), f".upload-{uuid.uuid4().hex}.tmp")
        return target, tmp


# --------------------------------------------------------------------------------------------
# Batch --python-expr (fixed template; parameters only via base64 JSON, S11)
# --------------------------------------------------------------------------------------------
GPU_PREFS_SOURCE = r'''
def apply_gpu_prefs(force_cpu=False):
    """OPTIX -> CUDA -> CPU. Re-run after every factory reset / file open (F12, F13)."""
    import bpy
    kind = "NONE"
    if not force_cpu:
        try:
            addon = bpy.context.preferences.addons.get("cycles")
            p = addon.preferences if addon is not None else None
        except Exception:
            p = None
        if p is not None:
            try:
                p.refresh_devices()
            except Exception as exc:
                print("[cbp] refresh_devices failed: %r" % (exc,))
            for k in ("OPTIX", "CUDA"):
                try:
                    p.compute_device_type = k
                except TypeError:
                    continue
                except Exception as exc:
                    print("[cbp] %s unavailable: %r" % (k, exc))
                    continue
                try:
                    devices = list(p.devices)
                except Exception:
                    devices = []
                if any(d.type == k for d in devices):
                    for d in devices:
                        d.use = (d.type == k)
                    kind = k
                    break
                print("[cbp] no %s device listed (driver too old for OptiX falls back to CUDA)" % k)
            if kind == "NONE":
                try:
                    p.compute_device_type = "NONE"
                except Exception:
                    pass
    for sc in bpy.data.scenes:
        try:
            sc.cycles.device = "GPU" if kind != "NONE" else "CPU"
        except Exception:
            pass
    return "CPU" if kind == "NONE" else kind
'''

BATCH_EXPR_TEMPLATE = r'''
import base64, json, os, sys, threading
P = json.loads(base64.b64decode("@@PARAMS@@").decode("utf-8"))
def _cbp_live(fd):
    while True:
        try:
            b = os.read(fd, 1)
        except InterruptedError:
            continue
        except OSError:
            b = b""
        if not b:
            os._exit(1)
_cbp_fd = os.environ.get("CBP_LIVENESS_FD")
if _cbp_fd:
    threading.Thread(target=_cbp_live, args=(int(_cbp_fd),), daemon=True).start()
import bpy
@@GPU_PREFS@@
def _cbp_emit(obj):
    sys.stdout.write("@@CBP " + json.dumps(obj) + "\n")
    sys.stdout.flush()
_cbp_kind = apply_gpu_prefs(bool(P.get("force_cpu")))
for _sc in bpy.data.scenes:
    _r = _sc.render
    try:
        _r.engine = "CYCLES"
    except Exception:
        pass
    if P.get("samples"):
        _sc.cycles.samples = int(P["samples"])
    if P.get("res"):
        _r.resolution_x = int(P["res"][0])
        _r.resolution_y = int(P["res"][1])
        _r.resolution_percentage = 100
    _r.use_overwrite = False
    _r.use_placeholder = False
    if hasattr(_r.image_settings, "media_type"):
        try:
            _r.image_settings.media_type = "IMAGE"
        except Exception:
            pass
    _r.image_settings.file_format = "PNG"
def _cbp_write(scene, *args):
    _cbp_emit({"event": "frame_written", "frame": int(scene.frame_current)})
def _cbp_post(scene, *args):
    _cbp_emit({"event": "frame_done", "frame": int(scene.frame_current)})
bpy.app.handlers.render_write.append(_cbp_write)
bpy.app.handlers.render_post.append(_cbp_post)
_cbp_emit({"event": "ready", "device": _cbp_kind, "version": bpy.app.version_string})
'''


def build_batch_expr(params: Dict[str, Any]) -> str:
    b64 = base64.b64encode(json.dumps(params).encode("utf-8")).decode("ascii")
    return BATCH_EXPR_TEMPLATE.replace("@@GPU_PREFS@@", GPU_PREFS_SOURCE).replace("@@PARAMS@@", b64)


# --------------------------------------------------------------------------------------------
# The bpy daemon (runs inside Blender's Python: 3.13 for 5.2, 3.11 for 4.5 -> keep 3.11 syntax)
# --------------------------------------------------------------------------------------------
_DAEMON_BODY = r'''
import json, math, os, re, socket, sys, tempfile, threading, time, traceback, zipfile

def _argv_after_dashes():
    argv = sys.argv
    return argv[argv.index("--") + 1:] if "--" in argv else []

def _parse(args):
    opts = {"restore": False, "force_cpu": False}
    i = 0
    while i < len(args):
        a = args[i]
        if a in ("--sock", "--workspace", "--outputs", "--liveness-fd"):
            opts[a[2:].replace("-", "_")] = args[i + 1]
            i += 2
            continue
        if a == "--restore":
            opts["restore"] = True
        elif a == "--force-cpu":
            opts["force_cpu"] = True
        i += 1
    return opts

OPTS = _parse(_argv_after_dashes())
WORKSPACE = OPTS["workspace"]
OUTPUTS = OPTS["outputs"]
AUTOSAVE = os.path.join(WORKSPACE, ".autosave.blend")
AUTOSAVE_PREV = os.path.join(WORKSPACE, ".autosave.prev.blend")
AUTOSAVE_TMP = os.path.join(WORKSPACE, ".autosave.tmp.blend")
AUTOSAVE_DEPS = os.path.join(WORKSPACE, ".autosave.deps.json")
QUARANTINE = os.path.join(WORKSPACE, "quarantine")
HEAD = 256 * 1024
TAIL = 16 * 1024
MAX_LINE = 32 * 1024 * 1024

def _liveness(fd):
    while True:
        try:
            b = os.read(fd, 1)
        except InterruptedError:
            continue
        except OSError:
            b = b""
        if not b:
            os._exit(0)

if OPTS.get("liveness_fd"):
    threading.Thread(target=_liveness, args=(int(OPTS["liveness_fd"]),), daemon=True).start()

import bpy

try:
    import ctypes
    _LIBC = ctypes.CDLL(None)
except Exception:
    _LIBC = None

def _c_flush():
    try:
        sys.stdout.flush()
        sys.stderr.flush()
    except Exception:
        pass
    if _LIBC is not None:
        try:
            _LIBC.fflush(None)
        except Exception:
            pass

_send_lock = threading.Lock()
_conn = None
_current = {"id": None, "last": 0.0}

def send(obj):
    data = (json.dumps(obj, default=str) + "\n").encode("utf-8")
    with _send_lock:
        if _conn is not None:
            _conn.sendall(data)

CYCLES_DEVICE = "CPU"

def eevee_engine_id():
    """'BLENDER_EEVEE' in 5.x, 'BLENDER_EEVEE_NEXT' in 4.2-4.5 (F6)."""
    try:
        ids = [e.identifier for e in bpy.types.RenderSettings.bl_rna.properties["engine"].enum_items]
    except Exception:
        ids = []
    preferred = "BLENDER_EEVEE" if tuple(bpy.app.version) >= (5, 0, 0) else "BLENDER_EEVEE_NEXT"
    if preferred in ids or not ids:
        return preferred
    for cand in ("BLENDER_EEVEE", "BLENDER_EEVEE_NEXT"):
        if cand in ids:
            return cand
    return None

def _setup_gpu():
    global CYCLES_DEVICE
    CYCLES_DEVICE = apply_gpu_prefs(OPTS["force_cpu"])
    return CYCLES_DEVICE

_RE_SAMPLE = re.compile(r"Sample (\d+)/(\d+)")

def _on_stats(*args):
    rid = _current["id"]
    if rid is None or not args:
        return
    text = str(args[0])
    m = _RE_SAMPLE.search(text)
    now = time.monotonic()
    if not m or now - _current["last"] < 0.25:
        return
    _current["last"] = now
    try:
        send({"id": rid, "event": "progress", "phase": "rendering", "current": int(m.group(1)), "total": int(m.group(2)), "unit": "sample"})
    except Exception:
        pass

def _on_write(*args):
    rid = _current["id"]
    if rid is None:
        return
    try:
        send({"id": rid, "event": "progress", "phase": "saving", "current": None, "total": None, "unit": None})
    except Exception:
        pass

def _install_handlers():
    h = bpy.app.handlers
    persistent = getattr(h, "persistent", lambda f: f)
    for name, fn in (("render_stats", _on_stats), ("render_write", _on_write)):
        lst = getattr(h, name, None)
        if lst is None:
            continue
        fn = persistent(fn)
        if fn not in lst:
            lst.append(fn)

class Capture(object):
    """fd-level capture so C-level prints (render log, `Saved:`) are captured too."""
    def __enter__(self):
        _c_flush()
        self.f1 = tempfile.TemporaryFile()
        self.f2 = tempfile.TemporaryFile()
        self.s1 = os.dup(1)
        self.s2 = os.dup(2)
        os.dup2(self.f1.fileno(), 1)
        os.dup2(self.f2.fileno(), 2)
        return self
    def _read(self, f):
        f.seek(0, 2)
        size = f.tell()
        f.seek(0)
        head = f.read(HEAD)
        if size <= HEAD:
            return head.decode("utf-8", "replace"), False
        f.seek(max(HEAD, size - TAIL))
        tail = f.read()
        return head.decode("utf-8", "replace") + "\n...[output truncated]...\n" + tail.decode("utf-8", "replace"), True
    def __exit__(self, *exc):
        _c_flush()
        os.dup2(self.s1, 1)
        os.dup2(self.s2, 2)
        os.close(self.s1)
        os.close(self.s2)
        self.stdout, t1 = self._read(self.f1)
        self.stderr, t2 = self._read(self.f2)
        self.truncated = t1 or t2
        self.f1.close()
        self.f2.close()
        return False

def _fsync_path(path):
    fd = os.open(path, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)

def autosave():
    """Copy-save to .autosave.tmp -> fsync -> rotate -> os.replace. Never touches Drive."""
    for p in (AUTOSAVE_TMP,):
        try:
            os.unlink(p)
        except OSError:
            pass
    bpy.ops.wm.save_as_mainfile(filepath=AUTOSAVE_TMP, copy=True, compress=False)
    _fsync_path(AUTOSAVE_TMP)
    if os.path.exists(AUTOSAVE):
        os.replace(AUTOSAVE, AUTOSAVE_PREV)
    os.replace(AUTOSAVE_TMP, AUTOSAVE)
    try:
        deps = sorted(set(bpy.utils.blend_paths(absolute=True)))
    except Exception:
        deps = []
    # Bundled asset libraries (e.g. 5.x essentials brushes) live in the install dir: not user deps.
    install = os.path.dirname(os.path.realpath(getattr(bpy.app, "binary_path", "") or "/nonexistent/x"))
    deps = [d for d in deps if not os.path.realpath(d).startswith(install + os.sep)]
    tmp = AUTOSAVE_DEPS + ".tmp"
    with open(tmp, "w") as fh:
        json.dump({"blend_paths": deps, "saved_at": time.time()}, fh)
    os.replace(tmp, AUTOSAVE_DEPS)

def _iso(ts):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(ts))

def _quarantine(path):
    try:
        os.makedirs(QUARANTINE, exist_ok=True)
        os.replace(path, os.path.join(QUARANTINE, os.path.basename(path).lstrip(".") + "." + time.strftime("%Y%m%dT%H%M%S")))
    except OSError:
        pass

def boot_restore():
    """Load .autosave.blend (else .autosave.prev.blend). A file that fails to open is quarantined."""
    quarantined = False
    for path in (AUTOSAVE, AUTOSAVE_PREV):
        if not os.path.exists(path):
            continue
        mtime = os.path.getmtime(path)
        try:
            with Capture():
                bpy.ops.wm.open_mainfile(filepath=path, load_ui=False, use_scripts=False)
            return "autosave@" + _iso(mtime), quarantined
        except Exception as exc:
            print("[cbp] restore of %s failed: %r" % (path, exc))
            _quarantine(path)
            quarantined = True
    if quarantined:
        try:
            bpy.ops.wm.read_factory_settings(use_empty=False)
        except Exception:
            pass
    return None, quarantined

# ------------------------------------------------------------------ helpers for render
def _scene():
    return bpy.context.scene

def _world_bounds():
    pts = []
    for ob in _scene().objects:
        if ob.type not in ("MESH", "CURVE", "SURFACE", "META", "FONT", "CURVES", "POINTCLOUD", "VOLUME", "GPENCIL", "GREASEPENCIL"):
            continue
        if getattr(ob, "hide_render", False):
            continue
        m = ob.matrix_world
        for c in ob.bound_box:
            pts.append(tuple(sum(m[r][k] * c[k] for k in range(3)) + m[r][3] for r in range(3)))
    if not pts:
        return (0.0, 0.0, 0.0), 1.0
    lo = [min(p[i] for p in pts) for i in range(3)]
    hi = [max(p[i] for p in pts) for i in range(3)]
    center = tuple((lo[i] + hi[i]) / 2.0 for i in range(3))
    radius = max(1e-3, math.sqrt(sum((hi[i] - lo[i]) ** 2 for i in range(3))) / 2.0)
    return center, radius

def _add_auto_camera():
    """Temporary camera framing every renderable object. Returns objects to remove afterwards."""
    sc = _scene()
    created = []
    cam_data = bpy.data.cameras.new("cbp_auto_camera")
    cam = bpy.data.objects.new("cbp_auto_camera", cam_data)
    sc.collection.objects.link(cam)
    created.append((cam, "cameras"))
    center, radius = _world_bounds()
    fov = float(getattr(cam_data, "angle", 0.69) or 0.69)
    dist = radius / math.sin(fov / 2.0) * 1.15
    d = (1.0, -1.0, 0.75)
    n = math.sqrt(sum(v * v for v in d))
    loc = tuple(center[i] + d[i] / n * dist for i in range(3))
    dx, dy, dz = (center[0] - loc[0], center[1] - loc[1], center[2] - loc[2])
    L = math.sqrt(dx * dx + dy * dy + dz * dz) or 1.0
    rx = math.acos(max(-1.0, min(1.0, -dz / L)))
    rz = math.atan2(-dx, dy)
    cam.location = loc
    cam.rotation_euler = (rx, 0.0, rz)
    try:
        cam_data.clip_end = max(float(cam_data.clip_end), dist + radius * 4)
    except Exception:
        pass
    sc.camera = cam
    has_light = any(ob.type == "LIGHT" for ob in sc.objects)
    if not has_light:
        light_data = bpy.data.lights.new("cbp_auto_light", type="SUN")
        light = bpy.data.objects.new("cbp_auto_light", light_data)
        sc.collection.objects.link(light)
        light.rotation_euler = (0.8, 0.0, 0.6)
        created.append((light, "lights"))
    return created

def _remove_objects(objs):
    for ob, coll in objs:
        data = ob.data
        try:
            bpy.data.objects.remove(ob, do_unlink=True)
        except Exception:
            pass
        try:
            if data is not None and data.users == 0:
                getattr(bpy.data, coll).remove(data)
        except Exception:
            pass

def _render_to(out, res, samples, frame, auto_camera):
    sc = _scene()
    r = sc.render
    saved = {
        "engine": r.engine, "x": r.resolution_x, "y": r.resolution_y, "pct": r.resolution_percentage,
        "filepath": r.filepath, "fmt": r.image_settings.file_format, "samples": sc.cycles.samples,
        "camera": sc.camera, "frame": sc.frame_current,
        "media": getattr(r.image_settings, "media_type", None),
    }
    created = []
    try:
        r.engine = "CYCLES"
        sc.cycles.device = "GPU" if CYCLES_DEVICE != "CPU" else "CPU"
        if res:
            r.resolution_x, r.resolution_y = int(res[0]), int(res[1])
            r.resolution_percentage = 100
        if samples:
            sc.cycles.samples = int(samples)
        if frame is not None:
            sc.frame_set(int(frame))
        if sc.camera is None:
            if not auto_camera:
                raise RuntimeError("the scene has no camera (pass auto_camera=true)")
            created = _add_auto_camera()
        if hasattr(r.image_settings, "media_type"):
            try:
                r.image_settings.media_type = "IMAGE"
            except Exception:
                pass
        r.image_settings.file_format = "PNG"
        r.filepath = out
        ret = bpy.ops.render.render(write_still=True)
        if "CANCELLED" in ret:
            raise RuntimeError("render cancelled")
        if not os.path.isfile(out):
            raise RuntimeError("render finished but wrote no image")
    finally:
        _remove_objects(created)
        try:
            sc.camera = saved["camera"]
            r.engine = saved["engine"]
            r.resolution_x, r.resolution_y, r.resolution_percentage = saved["x"], saved["y"], saved["pct"]
            r.filepath = saved["filepath"]
            if saved["media"] is not None:
                r.image_settings.media_type = saved["media"]
            r.image_settings.file_format = saved["fmt"]
            sc.cycles.samples = saved["samples"]
            if frame is not None:
                sc.frame_set(saved["frame"])
        except Exception:
            pass
    return {"artifact": out, "cycles_device": CYCLES_DEVICE}

# ------------------------------------------------------------------ ops
class UserError(Exception):
    def __init__(self, code, message, tb=None):
        Exception.__init__(self, message)
        self.code = code
        self.message = message
        self.tb = tb

def _run_user_code(code, args, filename):
    g = {"__name__": "__cbp_exec__", "__file__": filename, "bpy": bpy, "ARGS": args, "RESULT": None}
    try:
        exec(compile(code, filename, "exec"), g)
    except BaseException as exc:
        if isinstance(exc, (SystemExit, KeyboardInterrupt)):
            raise UserError("bpy_error", "%s(%s) raised by user code" % (type(exc).__name__, exc), traceback.format_exc())
        raise UserError("bpy_error", "%s: %s" % (type(exc).__name__, exc), traceback.format_exc())
    return g.get("RESULT")

def op_exec(p, rid):
    value = _run_user_code(p["code"], p.get("args") or {}, "<exec>")
    try:
        json.dumps(value)
        return {"value": value}
    except (TypeError, ValueError):
        return {"value": None, "value_error": "RESULT is not JSON serializable", "value_repr": repr(value)[:4096]}

def op_preview(p, rid):
    return _render_to(p["out"], p.get("res") or [512, 512], p.get("samples") or 16, None, p.get("auto_camera", True))

def op_render(p, rid):
    if p.get("pre_code"):
        _run_user_code(p["pre_code"], {}, "<pre_code>")
    return _render_to(p["out"], p.get("res"), p.get("samples"), p.get("frame"), p.get("auto_camera", True))

def op_warmup(p, rid):
    sc = _scene()
    out = os.path.join(OUTPUTS, ".warmup.png")
    try:
        return _render_to(out, [64, 64], 16, None, True)
    finally:
        try:
            os.unlink(out)
        except OSError:
            pass

def op_export(p, rid):
    fmt = p["format"]
    out = p["out"]
    sel = bool(p.get("selected"))
    if fmt == "glb":
        bpy.ops.export_scene.gltf(filepath=out, export_format="GLB", use_selection=sel)
    elif fmt == "fbx":
        bpy.ops.export_scene.fbx(filepath=out, use_selection=sel)
    elif fmt == "stl":
        bpy.ops.wm.stl_export(filepath=out, export_selected_objects=sel)
    elif fmt == "blend":
        bpy.ops.wm.save_as_mainfile(filepath=out, copy=True)
    elif fmt == "obj":
        tmpdir = tempfile.mkdtemp(prefix="cbp-obj-", dir=OUTPUTS)
        try:
            bpy.ops.wm.obj_export(filepath=os.path.join(tmpdir, "model.obj"), export_selected_objects=sel)
            with zipfile.ZipFile(out + ".part", "w", zipfile.ZIP_DEFLATED) as zf:
                for name in sorted(os.listdir(tmpdir)):
                    zf.write(os.path.join(tmpdir, name), name)
            os.replace(out + ".part", out)
        finally:
            for name in os.listdir(tmpdir):
                try:
                    os.unlink(os.path.join(tmpdir, name))
                except OSError:
                    pass
            try:
                os.rmdir(tmpdir)
            except OSError:
                pass
    else:
        raise UserError("format_unsupported", "unsupported format %s" % fmt)
    if not os.path.isfile(out):
        raise UserError("export_failed", "exporter wrote no file")
    return {"artifact": out, "format": fmt}

def op_scene(p, rid):
    sc = _scene()
    objs = []
    for ob in list(sc.objects)[:2000]:
        entry = {"name": ob.name, "type": ob.type}
        try:
            entry["location"] = [round(float(v), 6) for v in ob.location]
            entry["dimensions"] = [round(float(v), 6) for v in ob.dimensions]
        except Exception:
            pass
        try:
            entry["data"] = ob.data.name if ob.data is not None else None
        except Exception:
            pass
        try:
            entry["materials"] = [s.material.name for s in ob.material_slots if s.material is not None]
        except Exception:
            pass
        objs.append(entry)
    r = sc.render
    return {
        "blender_version": bpy.app.version_string,
        "file": bpy.data.filepath or None,
        "is_dirty": bool(bpy.data.is_dirty),
        "scenes": [s.name for s in bpy.data.scenes],
        "scene": sc.name,
        "frame_start": sc.frame_start,
        "frame_end": sc.frame_end,
        "frame_current": sc.frame_current,
        "camera": sc.camera.name if sc.camera is not None else None,
        "render": {"engine": r.engine, "resolution": [r.resolution_x, r.resolution_y], "resolution_percentage": r.resolution_percentage, "samples": getattr(sc.cycles, "samples", None)},
        "cycles_device": CYCLES_DEVICE,
        "eevee_engine": eevee_engine_id(),
        "objects": objs,
        "objects_total": len(sc.objects),
        "materials": len(bpy.data.materials),
    }

def op_reset(p, rid):
    bpy.ops.wm.read_factory_settings(use_empty=bool(p.get("empty")))
    _setup_gpu()
    _install_handlers()
    return {"empty": bool(p.get("empty")), "cycles_device": CYCLES_DEVICE}

def op_save(p, rid):
    path = p["path"]
    bpy.ops.wm.save_as_mainfile(filepath=path, copy=True)
    if not os.path.isfile(path):
        raise UserError("save_failed", "save wrote no file")
    return {"path": p.get("display"), "size": os.path.getsize(path)}

def op_open(p, rid):
    bpy.ops.wm.open_mainfile(filepath=p["path"], load_ui=False, use_scripts=False)
    _setup_gpu()
    _install_handlers()
    return {"opened": p.get("display"), "cycles_device": CYCLES_DEVICE}

def op_ping(p, rid):
    return {"pong": True}

OPS = {
    "exec": op_exec, "preview": op_preview, "render": op_render, "export": op_export, "scene": op_scene,
    "reset": op_reset, "save": op_save, "open": op_open, "warmup": op_warmup, "ping": op_ping,
}
MUTATING = ("exec", "reset", "open")

def handle(req):
    rid = req.get("id")
    op = req.get("op")
    params = req.get("params") or {}
    fn = OPS.get(op)
    if fn is None:
        return {"id": rid, "ok": False, "error": {"code": "invalid_request", "message": "unknown op %r" % op}}
    _current["id"] = rid
    _current["last"] = 0.0
    out = {"id": rid}
    cap = Capture()
    try:
        with cap:
            try:
                result = fn(params, rid)
                out["ok"] = True
                out["result"] = result
            except UserError as exc:
                out["ok"] = False
                out["error"] = {"code": exc.code, "message": exc.message[:4000], "traceback": (exc.tb or "")[-16384:] or None}
            except BaseException as exc:
                out["ok"] = False
                out["error"] = {"code": "bpy_error", "message": ("%s: %s" % (type(exc).__name__, exc))[:4000], "traceback": traceback.format_exc()[-16384:]}
    finally:
        _current["id"] = None
    if op in MUTATING or (op == "render" and params.get("pre_code")):
        try:
            autosave()
        except BaseException as exc:
            print("[cbp] autosave failed: %r" % (exc,))
            out["autosave_error"] = str(exc)
    out["stdout"] = cap.stdout
    out["stderr"] = cap.stderr
    out["output_truncated"] = cap.truncated
    out["cycles_device"] = CYCLES_DEVICE
    try:
        out["is_dirty"] = bool(bpy.data.is_dirty)
    except Exception:
        out["is_dirty"] = None
    return out

def _readline(f):
    line = f.readline(MAX_LINE + 1)
    if len(line) > MAX_LINE:
        while line and not line.endswith(b"\n"):
            line = f.readline(MAX_LINE + 1)
        return b"__too_long__"
    return line

def main():
    global _conn
    os.makedirs(OUTPUTS, exist_ok=True)
    restored, quarantined = (None, False)
    if OPTS["restore"]:
        restored, quarantined = boot_restore()
    _setup_gpu()
    _install_handlers()
    sock_path = OPTS["sock"]
    try:
        os.unlink(sock_path)
    except OSError:
        pass
    old = os.umask(0o177)
    try:
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        srv.bind(sock_path)
    finally:
        os.umask(old)
    os.chmod(sock_path, 0o600)
    srv.listen(1)
    hello = {
        "event": "hello",
        "pid": os.getpid(),
        "blender_version": bpy.app.version_string.split(" ")[0],
        "python": sys.version.split(" ")[0],
        "cycles_device": CYCLES_DEVICE,
        "eevee_engine": eevee_engine_id(),
        "restored_from": restored,
        "quarantined": quarantined,
    }
    while True:
        conn, _ = srv.accept()
        _conn = conn
        f = conn.makefile("rb")
        try:
            send(hello)
            while True:
                line = _readline(f)
                if not line:
                    break
                if line == b"__too_long__":
                    send({"id": None, "ok": False, "error": {"code": "invalid_request", "message": "request line too long"}})
                    continue
                try:
                    req = json.loads(line)
                except ValueError:
                    send({"id": None, "ok": False, "error": {"code": "invalid_request", "message": "bad json"}})
                    continue
                send(handle(req))
        except (OSError, ConnectionError):
            pass
        finally:
            _conn = None
            try:
                f.close()
                conn.close()
            except OSError:
                pass

main()
'''

DAEMON_SOURCE = GPU_PREFS_SOURCE + _DAEMON_BODY


# --------------------------------------------------------------------------------------------
# HTTP layer
# --------------------------------------------------------------------------------------------
def _json_response(status: int, body: Any) -> Any:
    from fastapi.responses import JSONResponse

    return JSONResponse(status_code=status, content=body)


def _error_response(exc: ApiError) -> Any:
    return _json_response(exc.status, exc.body())


class AuthMiddleware:
    """Pure ASGI: runs before any body parsing (S1). `/health` stays open."""

    def __init__(self, app: Any, runtime: Runtime) -> None:
        self.app = app
        self.runtime = runtime

    async def __call__(self, scope: Dict[str, Any], receive: Any, send: Any) -> None:
        if scope.get("type") != "http" or scope.get("path") == "/health":
            await self.app(scope, receive, send)
            return
        headers = {}
        auth_values = []
        for k, v in scope.get("headers") or []:
            key = k.decode("latin-1").lower()
            headers[key] = v.decode("latin-1")
            if key == "authorization":
                auth_values.append(v.decode("latin-1"))
        err: Optional[ApiError] = None
        if "origin" in headers:
            err = ApiError("origin_forbidden", "browser requests are not accepted")
        elif self.runtime.token_store.token is None:
            err = ApiError("token_missing", "worker token has not been delivered yet")
        elif len(auth_values) != 1 or not self.runtime.token_store.check(auth_values[0]):
            err = ApiError("unauthorized", "missing or invalid worker token")
        if err is None:
            await self.app(scope, receive, send)
            return
        body = json.dumps(err.body()).encode("utf-8")
        await send({"type": "http.response.start", "status": err.status, "headers": [(b"content-type", b"application/json"), (b"content-length", str(len(body)).encode())]})
        await send({"type": "http.response.body", "body": body})


async def _read_json_body(request: Any, limit: int) -> Dict[str, Any]:
    length = request.headers.get("content-length")
    if length is not None:
        try:
            if int(length) > limit:
                raise ApiError("payload_too_large", "request body too large")
        except ValueError:
            raise ApiError("invalid_request", "bad Content-Length") from None
    data = bytearray()
    async for chunk in request.stream():
        data += chunk
        if len(data) > limit:
            raise ApiError("payload_too_large", "request body too large")
    if not data:
        return {}
    try:
        body = json.loads(bytes(data))
    except ValueError:
        raise ApiError("invalid_request", "body is not valid JSON") from None
    if not isinstance(body, dict):
        raise ApiError("invalid_request", "body must be a JSON object")
    return body


def _wait_param(raw: Any) -> float:
    if raw is None:
        return 0.0
    try:
        val = float(raw)
    except (TypeError, ValueError):
        raise ApiError("invalid_request", "wait_secs must be a number") from None
    if val != val or val < 0:
        raise ApiError("invalid_request", "wait_secs must be >= 0")
    return min(val, float(MAX_WAIT_SECS))


async def _wait_job(job: Job, wait: float) -> None:
    if wait > 0 and not job.finished:
        with contextlib.suppress(asyncio.TimeoutError):
            await asyncio.wait_for(asyncio.shield(job.done.wait()), wait)


def build_app(runtime: Runtime) -> Any:
    from fastapi import FastAPI, Request
    from fastapi.exceptions import RequestValidationError
    from fastapi.responses import StreamingResponse
    from starlette.exceptions import HTTPException as StarletteHTTPException

    @contextlib.asynccontextmanager
    async def lifespan(_app: Any):
        await runtime.start()
        try:
            yield
        finally:
            await runtime.stop()

    app = FastAPI(title="Colab Dashboard Blender worker", lifespan=lifespan, docs_url=None, redoc_url=None, openapi_url=None)

    @app.exception_handler(ApiError)
    async def _api_error(_req: Request, exc: ApiError) -> Any:
        return _error_response(exc)

    @app.exception_handler(RequestValidationError)
    async def _validation(_req: Request, exc: RequestValidationError) -> Any:
        return _error_response(ApiError("invalid_request", "invalid request"))

    @app.exception_handler(StarletteHTTPException)
    async def _http(_req: Request, exc: StarletteHTTPException) -> Any:
        code = {404: "not_found", 405: "method_not_allowed"}.get(exc.status_code, "invalid_request")
        return _json_response(exc.status_code, ApiError(code, str(exc.detail), status=exc.status_code).body())

    @app.exception_handler(Exception)
    async def _internal(_req: Request, exc: Exception) -> Any:
        logger.exception("unhandled error")
        return _error_response(ApiError("internal_error", "internal error"))

    @app.get("/health")
    async def health() -> Any:
        return runtime.health()

    @app.post("/v1/blender/jobs")
    async def create_job(request: Request) -> Any:
        body = await _read_json_body(request, MAX_JOB_BODY_BYTES)
        wait = _wait_param(body.get("wait_secs"))
        job, _created = runtime.submit(body)
        await _wait_job(job, wait)
        return _json_response(200 if job.finished else 202, job.to_dict())

    @app.get("/v1/blender/jobs/{job_id}")
    async def get_job(job_id: str, request: Request) -> Any:
        job = runtime.jobs.get(job_id)
        if job is None:
            raise ApiError("job_not_found", "no such job on this worker instance")
        await _wait_job(job, _wait_param(request.query_params.get("wait_secs")))
        return _json_response(200, job.to_dict())

    @app.delete("/v1/blender/jobs/{job_id}")
    async def delete_job(job_id: str) -> Any:
        job = runtime.jobs.get(job_id)
        if job is None:
            raise ApiError("job_not_found", "no such job on this worker instance")
        if job.finished:
            return _json_response(200, job.to_dict())
        await runtime.cancel(job)
        if job.finished:
            return _json_response(200, job.to_dict())
        return _json_response(202, {"job_id": job.job_id, "status": "cancelling"})

    @app.get("/v1/blender/scene")
    async def scene() -> Any:
        if not runtime.snapshot.get("loaded"):
            raise ApiError("not_ready", "Blender is still starting")
        return _json_response(200, await runtime.scene_snapshot())

    @app.post("/v1/blender/flush")
    async def flush(request: Request) -> Any:
        body = await _read_json_body(request, 64 * 1024)
        timeout = body.get("timeout_secs", 60)
        if isinstance(timeout, bool) or not isinstance(timeout, (int, float)) or not 0 <= timeout <= MAX_FLUSH_TIMEOUT_SECS:
            raise ApiError("invalid_request", f"timeout_secs must be 0..{MAX_FLUSH_TIMEOUT_SECS}")
        return _json_response(200, await runtime.flush(float(timeout)))

    @app.get("/v1/blender/files")
    async def list_files(request: Request) -> Any:
        root = request.query_params.get("root", "workspace")
        prefix = request.query_params.get("prefix", "")
        validate_relpath(prefix, allow_empty=True)
        return _json_response(200, await asyncio.to_thread(runtime.list_files, root, prefix))

    @app.get("/v1/blender/files/{path:path}")
    async def get_file(path: str, request: Request) -> Any:
        root = request.query_params.get("root", "workspace")
        fd, size, abs_path = await asyncio.to_thread(runtime.open_for_read, root, path)

        async def body():
            sent = 0
            try:
                while True:
                    chunk = await asyncio.to_thread(os.read, fd, 1024 * 1024)
                    if not chunk:
                        break
                    sent += len(chunk)
                    yield chunk
            finally:
                await asyncio.to_thread(os.close, fd)
            if sent >= size:
                runtime.mark_downloaded(abs_path)

        name = os.path.basename(path).replace('"', "")
        headers = {"Content-Length": str(size), "Content-Disposition": f'attachment; filename="{name}"'}
        return StreamingResponse(body(), media_type="application/octet-stream", headers=headers)

    @app.put("/v1/blender/files/{path:path}")
    async def put_file(path: str, request: Request) -> Any:
        root = request.query_params.get("root", "workspace")
        raw_len = request.headers.get("content-length")
        if raw_len is None:
            raise ApiError("length_required", "Content-Length is required")
        try:
            length = int(raw_len)
        except ValueError:
            raise ApiError("invalid_request", "bad Content-Length") from None
        limit = MAX_RESTORE_PUT_BYTES if path == RESTORE_FILE_NAME else MAX_PUT_BYTES
        if length < 0 or length > limit:
            raise ApiError("payload_too_large", f"file larger than {limit // MiB} MiB")
        if runtime.disk_free is not None and root != "drive" and runtime.disk_free < runtime.settings.disk_min_free_bytes + length:
            raise ApiError("insufficient_storage", "not enough free space on /content")
        target, tmp = await asyncio.to_thread(runtime.prepare_write, root, path)
        fd = await asyncio.to_thread(os.open, tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0), 0o600)
        h = hashlib.sha256()
        total = 0
        ok = False
        try:
            async for chunk in request.stream():
                if not chunk:
                    continue
                total += len(chunk)
                if total > length or total > limit:
                    raise ApiError("payload_too_large", "body is longer than Content-Length")
                h.update(chunk)
                await asyncio.to_thread(os.write, fd, chunk)
            if total != length:
                raise ApiError("invalid_request", "body is shorter than Content-Length")
            await asyncio.to_thread(os.fsync, fd)
            ok = True
        finally:

            def _cleanup() -> None:
                os.close(fd)
                if not ok:
                    with contextlib.suppress(OSError):
                        os.unlink(tmp)

            await asyncio.to_thread(_cleanup)

        def _commit() -> None:
            if os.path.islink(target):
                os.unlink(tmp)
                raise ApiError("path_forbidden", "target is a symlink")
            os.replace(tmp, target)
            os.chmod(target, 0o644)

        await asyncio.to_thread(_commit)
        if root == "drive":
            runtime.pending_sync[target] = {"rel": path, "gen": None}
            runtime._refresh_sync_fields()
        return _json_response(200, {"path": path, "size": total, "sha256": h.hexdigest()})

    return AuthMiddleware(app, runtime)


# --------------------------------------------------------------------------------------------
# CLI
# --------------------------------------------------------------------------------------------
def parse_args(argv: Optional[List[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Colab Dashboard Blender worker")
    parser.add_argument("--host", default=os.environ.get("HOST", "127.0.0.1"))
    parser.add_argument("--port", type=int, default=int(os.environ.get("PORT", "8000")))
    # `blender/<version>` from the catalog's hf_repo, e.g. `blender/5.2.5`.
    parser.add_argument("--model", default=os.environ.get("MODEL_REPO", DEFAULT_MODEL))
    # Accepted for launch compatibility; Blender gets no Drive cache env (F58).
    parser.add_argument("--cache-dir", default="")
    parser.add_argument("--token-file", default="/run/colab-blender/token")
    parser.add_argument("--token-upload", default="/run/colab-blender/token.upload")
    return parser.parse_args(argv)


def main(argv: Optional[List[str]] = None) -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    for key in list(os.environ):
        if key in SCRUBBED_ENV_KEYS or any(key.startswith(p) for p in SCRUBBED_ENV_PREFIXES):
            del os.environ[key]
    args = parse_args(argv)
    settings = Settings.from_args(args)
    runtime = Runtime(settings)
    import uvicorn

    uvicorn.run(build_app(runtime), host=args.host, port=args.port, log_level="info", access_log=False)


if __name__ == "__main__":
    main()
