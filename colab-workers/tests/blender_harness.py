"""Shared fixtures/helpers for the Blender worker tests (fake and real Blender)."""

from __future__ import annotations

import contextlib
import importlib.util
import json
import os
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from typing import Any, Dict, List, Optional

HERE = Path(__file__).resolve().parent
# BLENDER_WORKER_UNDER_TEST lets a reviewer run this suite against another copy (e.g. the old stub).
WORKER = Path(os.environ.get("BLENDER_WORKER_UNDER_TEST") or HERE.parent / "blender_server.py")
DOUBLES = HERE / "blender_doubles"
FAKE_BLENDER = DOUBLES / "fake_blender.py"
TOKEN = "bwt-" + "ab" * 32


def load_worker():
    """Load blender_server.py once per process under a stable module name."""
    name = "blender_server_under_test"
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, WORKER)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


def pick_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def make_fake_blender(directory: Path) -> str:
    """Executable wrapper: `blender ...` -> `<python> -B fake_blender.py ...`."""
    path = directory / "blender"
    path.write_text(f'#!/bin/sh\nexec "{sys.executable}" -B "{FAKE_BLENDER}" "$@"\n')
    path.chmod(0o755)
    return str(path)


def write_token_upload(path: str, token: str) -> None:
    os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
    fd = os.open(path + ".w", os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    os.write(fd, token.encode())
    os.close(fd)
    os.replace(path + ".w", path)


class Env:
    """Directory layout for one worker under test. The run dir is short (AF_UNIX path limit)."""

    def __init__(self, base: Path) -> None:
        self.base = base
        self.content = base / "content"
        self.drive = self.content / "drive" / "MyDrive"
        self.drive.mkdir(parents=True)
        self.run_dir = Path(tempfile.mkdtemp(prefix="bpy"))
        self.bin_dir = base / "bin"
        self.bin_dir.mkdir()
        self.control = base / "fake_control.json"
        self.control.write_text("{}")
        self.workspace = self.content / "blender_workspace"

    def set_control(self, **kw: Any) -> None:
        self.control.write_text(json.dumps(kw))

    def cleanup(self) -> None:
        shutil.rmtree(self.run_dir, ignore_errors=True)


class InProcessWorker:
    """Real uvicorn server in a thread (real event loop) around one Runtime."""

    def __init__(self, env: Env, blender_bin: str, token: Optional[str] = TOKEN, drive_mounted: Optional[bool] = True, **overrides: Any) -> None:
        self.mod = load_worker()
        self.env = env
        settings_kw: Dict[str, Any] = dict(
            content_root=str(env.content),
            run_dir=str(env.run_dir),
            drive_root=str(env.drive),
            token_file=str(env.run_dir / "token"),
            token_upload=str(env.run_dir / "token.upload"),
            blender_bin=blender_bin,
            test_mode=True,
            force_cpu=True,
            skip_warmup=True,
            drive_mounted_override=drive_mounted,
            refresh_secs=0.2,
            token_poll_secs=0.2,
            sigint_grace_secs=3.0,
            crash_window_secs=30.0,
            cleanup_secs=0.5,
            daemon_start_timeout_secs=60.0,
            # Tests must not depend on the host's free disk: a nearly full developer
            # machine would otherwise delete fresh artifacts or reject writes.
            disk_high_water=1.0,
            disk_min_free_bytes=0,
        )
        settings_kw.update(overrides)
        self.settings = self.mod.Settings(**settings_kw)
        if token:
            write_token_upload(self.settings.token_upload, token)
        self.token = token
        self.runtime = self.mod.Runtime(self.settings)
        self.port = pick_port()
        self.url = f"http://127.0.0.1:{self.port}"
        self._server = None
        self._thread: Optional[threading.Thread] = None

    @property
    def headers(self) -> Dict[str, str]:
        return {"Authorization": f"Bearer {self.token}"}

    def start(self, wait_ready: bool = True, timeout: float = 90.0) -> "InProcessWorker":
        import uvicorn

        config = uvicorn.Config(self.mod.build_app(self.runtime), host="127.0.0.1", port=self.port, log_level="warning", lifespan="on")
        self._server = uvicorn.Server(config)
        self._thread = threading.Thread(target=self._server.run, daemon=True)
        self._thread.start()
        deadline = time.monotonic() + 15
        while not self._server.started:
            if time.monotonic() > deadline or not self._thread.is_alive():
                raise RuntimeError("uvicorn did not start")
            time.sleep(0.02)
        if wait_ready:
            self.wait_ready(timeout)
        return self

    def wait_ready(self, timeout: float = 90.0) -> Dict[str, Any]:
        import httpx

        deadline = time.monotonic() + timeout
        last: Dict[str, Any] = {}
        while time.monotonic() < deadline:
            last = httpx.get(self.url + "/health", timeout=5).json()
            if last.get("error"):
                raise RuntimeError(f"worker boot failed: {last['error']}")
            if last.get("loaded") and last.get("token_loaded"):
                return last
            time.sleep(0.05)
        raise RuntimeError(f"worker not ready: {last}")

    def stop(self) -> None:
        if self._server is not None:
            self._server.should_exit = True
        if self._thread is not None:
            self._thread.join(timeout=30)

    # -------------------------------------------------------------- HTTP helpers
    def client(self):
        import httpx

        return httpx.Client(base_url=self.url, headers=self.headers, timeout=120)

    def health(self) -> Dict[str, Any]:
        import httpx

        return httpx.get(self.url + "/health", timeout=5).json()

    def submit(self, job_type: str, params: Optional[Dict[str, Any]] = None, wait: float = 0, **extra: Any):
        with self.client() as c:
            return c.post("/v1/blender/jobs", json={"type": job_type, "params": params or {}, "wait_secs": wait, **extra})

    def run(self, job_type: str, params: Optional[Dict[str, Any]] = None, timeout: float = 120, **extra: Any) -> Dict[str, Any]:
        resp = self.submit(job_type, params, wait=min(timeout, 55), **extra)
        assert resp.status_code in (200, 202), resp.text
        job = resp.json()
        deadline = time.monotonic() + timeout
        with self.client() as c:
            while job["status"] not in ("succeeded", "failed", "cancelled", "timed_out", "lost"):
                assert time.monotonic() < deadline, f"job did not finish: {job}"
                job = c.get(f"/v1/blender/jobs/{job['job_id']}", params={"wait_secs": 5}).json()
        return job

    def daemon_pid(self) -> Optional[int]:
        d = self.runtime.daemon
        return d.pid if d is not None else None


def fd_target(pid: int, fd: int) -> str:
    if os.path.isdir("/proc"):
        return os.readlink(f"/proc/{pid}/fd/{fd}")
    out = subprocess.run(
        ["lsof", "-a", "-p", str(pid), "-d", str(fd), "-Fn"],
        capture_output=True,
        text=True,
        timeout=15,
    ).stdout
    for line in out.splitlines():
        if line.startswith("n") and len(line) > 1:
            return os.path.realpath(line[1:])
    raise FileNotFoundError(f"fd {fd} of pid {pid} not found")


def process_alive(pid: int) -> bool:
    if os.path.isdir("/proc"):
        try:
            with open(f"/proc/{pid}/stat") as fh:
                return fh.read().split(")")[-1].split()[0] != "Z"
        except OSError:
            return False
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    out = subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True, text=True, timeout=15).stdout.strip()
    return bool(out) and not out.startswith("Z")


def process_environ(pid: int) -> bytes:
    """Raw environment of a process (`/proc` on Linux, `ps eww` on macOS/BSD)."""
    proc = Path(f"/proc/{pid}/environ")
    if proc.exists():
        return proc.read_bytes()
    return subprocess.run(
        ["ps", "eww", "-p", str(pid), "-o", "command="],
        capture_output=True,
        timeout=15,
    ).stdout


def wait_until(pred, timeout: float = 10.0, interval: float = 0.05) -> bool:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if pred():
            return True
        time.sleep(interval)
    return pred()


def start_worker_subprocess(env: Env, blender_bin: str, extra_env: Optional[Dict[str, str]] = None) -> tuple:
    """`python blender_server.py` exactly like the VM launch, with test hooks enabled."""
    port = pick_port()
    write_token_upload(str(env.run_dir / "token.upload"), TOKEN)
    child_env = dict(os.environ)
    child_env.update(
        COLAB_BLENDER_TEST_MODE="1",
        BLENDER_BIN=blender_bin,
        BLENDER_CONTENT_ROOT=str(env.content),
        BLENDER_RUN_DIR=str(env.run_dir),
        BLENDER_DRIVE_ROOT=str(env.drive),
        BLENDER_FORCE_CPU="1",
        BLENDER_TEST_SKIP_WARMUP="1",
        BLENDER_TEST_DRIVE_MOUNTED="1",
        FAKE_BLENDER_CONTROL=str(env.control),
        PYTHONDONTWRITEBYTECODE="1",
        BLENDER_TEST_TIMINGS=json.dumps(
            {"refresh_secs": 0.2, "token_poll_secs": 0.2, "disk_high_water": 1.0, "disk_min_free_bytes": 0}
        ),
    )
    child_env.update(extra_env or {})
    log = open(env.base / "worker.log", "w")
    proc = popen_tied(
        [sys.executable, "-B", str(WORKER), "--host", "127.0.0.1", "--port", str(port), "--model", "blender/5.2.5"],
        env=child_env,
        stdout=log,
        stderr=subprocess.STDOUT,
    )
    return proc, f"http://127.0.0.1:{port}", log


# Runs in the child before the real program: asks the kernel to SIGKILL it when the test process
# dies, then execs the program (same pid; the setting survives execve). Without it a pytest that is
# killed (timeout, SIGTERM) skips its `finally` blocks and leaves the worker listening on its port,
# because the worker runs in its own session.
_TIE_AND_EXEC = (
    "import ctypes, os, signal, sys\n"
    "parent = int(sys.argv[1])\n"
    "if sys.platform.startswith('linux'):\n"
    "    ctypes.CDLL(None, use_errno=True).prctl(1, signal.SIGKILL, 0, 0, 0)\n"  # PR_SET_PDEATHSIG
    "    if os.getppid() != parent:\n"
    "        os._exit(0)\n"
    "os.execv(sys.argv[2], sys.argv[2:])\n"
)


def popen_tied(argv: List[str], **kwargs: Any) -> subprocess.Popen:
    """`Popen(argv)` in its own session (so `stop_subprocess` can kill the whole group) that also
    dies with the calling test process, however that process ends."""
    stub = [sys.executable, "-B", "-c", _TIE_AND_EXEC, str(os.getpid()), *argv]
    return subprocess.Popen(stub, start_new_session=True, **kwargs)


def stop_subprocess(proc: subprocess.Popen) -> None:
    """Kills the process group (also when the leader already exited) and reaps the leader."""
    with contextlib.suppress(OSError):
        os.killpg(proc.pid, signal.SIGKILL)
    with contextlib.suppress(subprocess.TimeoutExpired):
        proc.wait(timeout=10)


def is_private_dir(path: str) -> bool:
    return stat.S_IMODE(os.stat(path).st_mode) == 0o700
