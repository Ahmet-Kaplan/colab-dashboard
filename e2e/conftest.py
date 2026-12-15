"""Shared pytest fixtures for the opaque-box colab-dashboard E2E suite."""

from __future__ import annotations

import base64
import copy
import io
import os
import re
import shutil
import sys
import wave
from pathlib import Path
from typing import Any, Callable, Dict, Iterator, List, Optional

import numpy as np
import pytest
from PIL import Image

sys.dont_write_bytecode = True
# Inherited by every subprocess the suite spawns (dashboard, workers, CLI shims, helper
# interpreters) so none of them can leave colab-workers/__pycache__ behind.
os.environ["PYTHONDONTWRITEBYTECODE"] = "1"

E2E_ROOT = Path(__file__).resolve().parent
if str(E2E_ROOT) not in sys.path:
    sys.path.insert(0, str(E2E_ROOT))

from harness.launcher import (  # noqa: E402
    DashboardProcess,
    REPO_ROOT,
    SHIMS_DIR,
    build_isolated_env,
    cleanup_lingering_pids,
    resolve_default_model_id,
)
from harness.blender_vm import BlenderVm  # noqa: E402
from harness.oauth_mock import OAuthMockServer  # noqa: E402
from harness.state_bus import ShimStateBus  # noqa: E402
from harness.ui_bridge import UiBridgeSession, default_ui_dashboard_state  # noqa: E402
from harness.worker_runner import WorkerProcess, pick_free_port  # noqa: E402


@pytest.fixture(scope="session", autouse=True)
def _no_worker_bytecode_left_behind() -> Iterator[None]:
    """Remove a colab-workers/__pycache__ created during the session (it breaks t1_r5_03 on re-runs)."""
    pycache = REPO_ROOT / "colab-workers" / "__pycache__"
    existed = pycache.exists()
    yield
    if not existed and pycache.exists():
        shutil.rmtree(pycache, ignore_errors=True)


def _read_current_tutorial_sha() -> Optional[str]:
    sha_file = REPO_ROOT / "ui" / "src" / "tour" / "tutorialSha.ts"
    if sha_file.is_file():
        m = re.search(r"TUTORIAL_SHA\s*=\s*['\"]([^'\"]+)['\"]", sha_file.read_text(encoding="utf-8"))
        if m:
            return m.group(1)
    return None


_CURRENT_TUTORIAL_SHA = _read_current_tutorial_sha()


@pytest.fixture
def repo_root() -> Path:
    return REPO_ROOT


@pytest.fixture
def shims_dir() -> Path:
    return SHIMS_DIR


@pytest.fixture
def ephemeral_ports() -> Dict[str, int]:
    ports: set[int] = set()
    names = [
        "api_port",
        "mcp_port",
        "qwen_local_port",
        "flux_local_port",
        "tts_local_port",
        "blender_local_port",
        "qwen_worker_port",
        "flux_worker_port",
        "tts_worker_port",
        "blender_worker_port",
    ]
    out: Dict[str, int] = {}
    for name in names:
        p = pick_free_port()
        while p in ports:
            p = pick_free_port()
        ports.add(p)
        out[name] = p
    return out


@pytest.fixture
def shim_bus(tmp_path: Path, ephemeral_ports: Dict[str, int]) -> ShimStateBus:
    bus = ShimStateBus(
        state_file=tmp_path / "shim_state.json",
        log_file=tmp_path / "shim_calls.jsonl",
    )
    bus.init(
        {
            "tunnels_by_local_port": {
                str(ephemeral_ports["qwen_local_port"]): {
                    "mode": "forward",
                    "target_host": "127.0.0.1",
                    "target_port": ephemeral_ports["qwen_worker_port"],
                    "drop_after_ms": 0,
                },
                str(ephemeral_ports["flux_local_port"]): {
                    "mode": "forward",
                    "target_host": "127.0.0.1",
                    "target_port": ephemeral_ports["flux_worker_port"],
                    "drop_after_ms": 0,
                },
                str(ephemeral_ports["tts_local_port"]): {
                    "mode": "forward",
                    "target_host": "127.0.0.1",
                    "target_port": ephemeral_ports["tts_worker_port"],
                    "drop_after_ms": 0,
                },
                str(ephemeral_ports["blender_local_port"]): {
                    "mode": "forward",
                    "target_host": "127.0.0.1",
                    "target_port": ephemeral_ports["blender_worker_port"],
                    "drop_after_ms": 0,
                },
            }
        }
    )
    return bus


@pytest.fixture
def make_config(ephemeral_ports: Dict[str, int]) -> Callable[..., Dict[str, Any]]:
    def _factory(**overrides: Any) -> Dict[str, Any]:
        cfg: Dict[str, Any] = {
            "api_port": ephemeral_ports["api_port"],
            "api_key": None,
            "auto_wake": False,
            "close_to_tray": True,
            "hf_token": None,
            "use_drive_cache": False,
            "drive_cache_path": "/content/drive/MyDrive/colab-dashboard-cache",
            "daily_cu_limit": None,
            "session_cu_limit": None,
            "language": "en",
            "onboarding_dismissed": True,
            "tutorial_completed": True,
            "tutorial_sha": _CURRENT_TUTORIAL_SHA,
            "completed_tour_sections": [
                "dashboard",
                "chat",
                "flux",
                "tts",
                "mcp",
                "logs",
                "settings",
            ],
            "mcp_enabled": True,
            "mcp_port": ephemeral_ports["mcp_port"],
            "mcp_require_approval": False,
            "services": {
                "qwen_vl": {
                    "selected_model_id": resolve_default_model_id("qwen_vl", "qwen25-vl-7b"),
                    "gpu": "L4",
                    "high_mem": False,
                    "idle_timeout_minutes": 15,
                    "local_port": ephemeral_ports["qwen_local_port"],
                },
                "flux": {
                    "selected_model_id": resolve_default_model_id("flux", "flux-1-dev-bnb-4bit"),
                    "gpu": "L4",
                    "high_mem": False,
                    "idle_timeout_minutes": 15,
                    "local_port": ephemeral_ports["flux_local_port"],
                },
                "tts_tr": {
                    "selected_model_id": resolve_default_model_id("tts_tr", "coqui-xtts-v2-tr"),
                    "gpu": "T4",
                    "high_mem": False,
                    "idle_timeout_minutes": 15,
                    "local_port": ephemeral_ports["tts_local_port"],
                },
                "blender": {
                    "selected_model_id": resolve_default_model_id("blender", "blender-5.2-lts"),
                    "gpu": "L4",
                    "high_mem": False,
                    "idle_timeout_minutes": 15,
                    "local_port": ephemeral_ports["blender_local_port"],
                    "retry_gpus": ["T4"],
                    "mount_drive": None,
                },
            },
            "custom_models": [],
        }
        for k, v in overrides.items():
            if k == "services" and isinstance(v, dict):
                for sk, sv in v.items():
                    cfg["services"][sk].update(sv)
            else:
                cfg[k] = copy.deepcopy(v)
        return cfg

    return _factory


@pytest.fixture
def start_worker(tmp_path: Path, ephemeral_ports: Dict[str, int]) -> Iterator[Callable[..., WorkerProcess]]:
    started: List[WorkerProcess] = []
    default_ports = {
        "qwen_vl": ephemeral_ports["qwen_worker_port"],
        "flux": ephemeral_ports["flux_worker_port"],
        "tts_tr": ephemeral_ports["tts_worker_port"],
        "blender": ephemeral_ports["blender_worker_port"],
    }

    def _start(
        service: str,
        port: Optional[int] = None,
        model: Optional[str] = None,
        cache_dir: Optional[str] = None,
        extra_args: Optional[List[str]] = None,
        env_overrides: Optional[Dict[str, str]] = None,
        wait_ready: bool = True,
        timeout: float = 15.0,
    ) -> WorkerProcess:
        wp = WorkerProcess(
            service=service,
            sandbox_dir=tmp_path / f"worker_{service}_{len(started)}",
            port=port or default_ports[service],
            model=model,
            cache_dir=cache_dir,
            extra_args=extra_args,
            env_overrides=env_overrides,
        )
        wp.start(wait_ready=wait_ready, timeout=timeout)
        started.append(wp)
        return wp

    yield _start

    for wp in reversed(started):
        wp.stop()


@pytest.fixture
def start_dashboard(
    tmp_path: Path,
    shim_bus: ShimStateBus,
    make_config: Callable[..., Dict[str, Any]],
) -> Iterator[Callable[..., DashboardProcess]]:
    started: List[DashboardProcess] = []

    def _start(
        config_overrides: Optional[Dict[str, Any]] = None,
        extra_env: Optional[Dict[str, str]] = None,
        preseed_files: Optional[Dict[str, str]] = None,
        timeout: float = 15.0,
    ) -> DashboardProcess:
        sandbox = tmp_path / f"dash_{len(started)}"
        sandbox.mkdir(parents=True, exist_ok=True)
        overrides = dict(config_overrides or {})
        active_ports = {
            p
            for prev in started
            if prev.proc is not None and prev.proc.poll() is None
            for p in (prev.api_port, prev.mcp_port)
        }
        cfg = make_config(**overrides)
        if active_ports:
            reserved = set(active_ports) | {cfg["api_port"], cfg["mcp_port"]}
            if "api_port" not in overrides and cfg["api_port"] in active_ports:
                p = pick_free_port()
                while p in reserved:
                    p = pick_free_port()
                cfg["api_port"] = p
                reserved.add(p)
            if "mcp_port" not in overrides and cfg["mcp_port"] in active_ports:
                p = pick_free_port()
                while p in reserved:
                    p = pick_free_port()
                cfg["mcp_port"] = p
                reserved.add(p)
        merged_env = {
            "COLAB_E2E_STATE_FILE": str(shim_bus.state_file),
            "COLAB_E2E_LOG_FILE": str(shim_bus.log_file),
        }
        if extra_env:
            merged_env.update(extra_env)

        dp = DashboardProcess(
            sandbox_dir=sandbox,
            config_data=cfg,
            extra_env=merged_env,
        )
        if preseed_files:
            cfg_dir = Path(dp.env["XDG_CONFIG_HOME"]) / "colab-dashboard"
            for rel, content in preseed_files.items():
                target = cfg_dir / rel
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(content, encoding="utf-8")
                if rel == "accounts.json" or rel.endswith("authorized_user.json"):
                    os.chmod(target, 0o600)

        dp.start(timeout=timeout)
        started.append(dp)
        return dp

    yield _start

    for dp in reversed(started):
        lingering = dp.stop()
        assert lingering == [], f"Lingering child PIDs after teardown: {lingering}"


@pytest.fixture
def isolated_env(tmp_path: Path, shim_bus: ShimStateBus) -> Iterator[Dict[str, str]]:
    sandbox = tmp_path / "isolated_cli"
    env = build_isolated_env(
        sandbox_dir=sandbox,
        extra_env={
            "COLAB_E2E_STATE_FILE": str(shim_bus.state_file),
            "COLAB_E2E_LOG_FILE": str(shim_bus.log_file),
        },
    )
    yield env
    lingering = cleanup_lingering_pids(env["COLAB_E2E_SANDBOX_MARKER"])
    assert lingering == [], f"Lingering PIDs in isolated_env: {lingering}"


@pytest.fixture
def oauth_mock() -> Iterator[OAuthMockServer]:
    srv = OAuthMockServer().start()
    yield srv
    srv.stop()


@pytest.fixture
def start_ui(ephemeral_ports: Dict[str, int]) -> Iterator[Callable[..., UiBridgeSession]]:
    started: List[UiBridgeSession] = []

    def _start(
        initial_state: Optional[Dict[str, Any]] = None,
        invoke_handler: Any = None,
        live_dashboard: Optional[Any] = None,
    ) -> UiBridgeSession:
        st = initial_state
        if st is None and live_dashboard is None:
            st = default_ui_dashboard_state(
                api_port=ephemeral_ports["api_port"],
                mcp_port=ephemeral_ports["mcp_port"],
            )
        sess = UiBridgeSession(
            initial_state=st,
            invoke_handler=invoke_handler,
            live_dashboard=live_dashboard,
        ).start()
        started.append(sess)
        return sess

    yield _start

    for sess in reversed(started):
        sess.stop()


@pytest.fixture
def sample_png_b64() -> str:
    img = Image.new("RGB", (16, 16), color=(120, 40, 200))
    buf = io.BytesIO()
    img.save(buf, format="PNG")
    return "data:image/png;base64," + base64.b64encode(buf.getvalue()).decode("ascii")


@pytest.fixture
def sample_wav_b64() -> str:
    t = np.linspace(0, 0.2, 3200, dtype=np.float32)
    pcm = (0.2 * np.sin(2 * np.pi * 440.0 * t) * 32767.0).astype(np.int16)
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(16000)
        wf.writeframes(pcm.tobytes())
    return base64.b64encode(buf.getvalue()).decode("ascii")


@pytest.fixture
def blender_vm(tmp_path: Path, ephemeral_ports: Dict[str, int], shim_bus: ShimStateBus) -> Iterator[BlenderVm]:
    """A simulated Blender VM (real worker + fake blender) wired to the colab shim."""
    vm = BlenderVm(tmp_path / "blender_vm", ephemeral_ports["blender_worker_port"])
    shim_bus.update({"blender_worker_port": vm.port})
    yield vm
    vm.cleanup()


@pytest.fixture
def start_blender_app(
    start_dashboard: Callable[..., DashboardProcess],
    blender_vm: BlenderVm,
) -> Callable[..., DashboardProcess]:
    """Starts the real app with the shim's remote filesystem pointed at `blender_vm`."""

    def _start(
        config_overrides: Optional[Dict[str, Any]] = None,
        extra_env: Optional[Dict[str, str]] = None,
        **kwargs: Any,
    ) -> DashboardProcess:
        overrides: Dict[str, Any] = {"services": {"blender": {"mount_drive": False}}}
        for key, value in (config_overrides or {}).items():
            if key == "services" and isinstance(value, dict):
                for sk, sv in value.items():
                    overrides["services"].setdefault(sk, {}).update(sv)
            else:
                overrides[key] = value
        env = {"E2E_REMOTE_ROOT": str(blender_vm.root)}
        env.update(extra_env or {})
        return start_dashboard(config_overrides=overrides, extra_env=env, **kwargs)

    return _start
