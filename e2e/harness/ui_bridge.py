"""Local static HTTP server for ui/dist + Playwright Chromium window.__TAURI_INTERNALS__ spy/bridge."""

from __future__ import annotations

import copy
import functools
import json
import os
import re
import socket
import threading
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional

from playwright.sync_api import Browser, BrowserContext, Locator, Page, Playwright, sync_playwright

from harness.launcher import load_models_catalog, resolve_default_model_id


REPO_ROOT = Path(__file__).resolve().parents[2]
UI_DIST_DIR = REPO_ROOT / "ui" / "dist"


def _read_current_tutorial_sha() -> Optional[str]:
    sha_file = REPO_ROOT / "ui" / "src" / "tour" / "tutorialSha.ts"
    if sha_file.is_file():
        m = re.search(r"TUTORIAL_SHA\s*=\s*['\"]([^'\"]+)['\"]", sha_file.read_text(encoding="utf-8"))
        if m:
            return m.group(1)
    return None


_CURRENT_TUTORIAL_SHA = _read_current_tutorial_sha()


def apply_config_patch(config: Dict[str, Any], patch: Dict[str, Any]) -> Dict[str, Any]:
    """Mirror of the backend's update_config merge: top-level fields replace, `services` merges
    per service and per field, `null` clears a field."""
    merged = copy.deepcopy(config)
    for key, value in copy.deepcopy(patch).items():
        if key == "services" and isinstance(value, dict):
            services = merged.setdefault("services", {})
            for sid, fields in value.items():
                services[sid] = {**services.get(sid, {}), **fields}
        else:
            merged[key] = value
    return merged


def _install_nav_click_waits_for_lazy_view() -> None:
    """Pages load on demand (React.lazy), so right after a sidebar click the previous or a
    "Opening <page>..." placeholder is still on screen. Wait for the placeholder to go away
    after every sidebar nav click so tests can read the page they navigated to."""
    original_click = Locator.click

    def click(self: Locator, *args: Any, **kwargs: Any) -> Any:
        result = original_click(self, *args, **kwargs)
        if "nav button.nav-item" in str(self):
            page = self.page
            try:
                # Let React commit the click (placeholder mounts) before checking for it.
                page.evaluate("() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))")
                page.wait_for_function("() => !document.querySelector('.view-loading')", timeout=5000)
            except Exception:
                pass
        return result

    Locator.click = click  # type: ignore[method-assign]


_install_nav_click_waits_for_lazy_view()


def _pick_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


class _QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
        return


class StaticDistServer:
    """Serves the real compiled ui/dist/ over HTTP on an ephemeral localhost port."""

    def __init__(self, dist_dir: Optional[Path] = None) -> None:
        self.dist_dir = Path(dist_dir or UI_DIST_DIR).resolve()
        if not (self.dist_dir / "index.html").is_file():
            raise FileNotFoundError(f"Built UI missing at {self.dist_dir}/index.html")
        self.port = _pick_free_port()
        self._server: Optional[ThreadingHTTPServer] = None
        self._thread: Optional[threading.Thread] = None

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def start(self) -> "StaticDistServer":
        handler = functools.partial(_QuietHandler, directory=str(self.dist_dir))
        self._server = ThreadingHTTPServer(("127.0.0.1", self.port), handler)
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()
        return self

    def stop(self) -> None:
        if self._server is not None:
            self._server.shutdown()
            self._server.server_close()
            self._server = None
        if self._thread is not None:
            self._thread.join(timeout=2.0)
            self._thread = None


def _build_ui_catalog() -> List[Dict[str, Any]]:
    raw = load_models_catalog()
    if raw:
        out: List[Dict[str, Any]] = []
        for entry in raw:
            item = copy.deepcopy(entry)
            item.setdefault("is_custom", False)
            out.append(item)
        return out
    return [
        {
            "id": "qwen25-vl-7b",
            "service": "qwen_vl",
            "name": "Qwen 2.5 VL 7B",
            "hf_repo": "Qwen/Qwen2.5-VL-7B-Instruct",
            "recommended_gpu": "T4",
            "vram_gb": 15,
            "description_en": "7B Vision-Language model",
            "description_tr": "7B Gorsel-Dil modeli",
            "supports_vision": True,
            "supports_voice_clone": False,
            "default_voice": None,
            "requires_hf_token": False,
            "custom_allowed": True,
            "is_custom": False,
        },
        {
            "id": "flux-1-dev-bnb-4bit",
            "service": "flux",
            "name": "FLUX.1-dev (4-bit Ungated)",
            "hf_repo": "sayakpaul/flux.1-dev-nf4-pkg",
            "recommended_gpu": "L4",
            "vram_gb": 14,
            "description_en": "4-bit FLUX.1-dev",
            "description_tr": "4-bit FLUX.1-dev",
            "supports_vision": False,
            "supports_voice_clone": False,
            "default_voice": None,
            "requires_hf_token": False,
            "custom_allowed": True,
            "is_custom": False,
        },
        {
            "id": "coqui-xtts-v2-tr",
            "service": "tts_tr",
            "name": "Coqui XTTS-v2 (Turkish)",
            "hf_repo": "coqui/XTTS-v2",
            "recommended_gpu": "T4",
            "vram_gb": 6,
            "description_en": "Turkish TTS",
            "description_tr": "Turkce TTS",
            "supports_vision": False,
            "supports_voice_clone": True,
            "default_voice": "Claribel Dervla",
            "requires_hf_token": False,
            "custom_allowed": True,
            "is_custom": False,
        },
    ]


def default_ui_dashboard_state(api_port: int = 8765, mcp_port: int = 8766) -> Dict[str, Any]:
    """Builds a realistic baseline DashboardState matching Rust DashboardState JSON."""
    qwen_default = resolve_default_model_id("qwen_vl", "qwen25-vl-7b")
    flux_default = resolve_default_model_id("flux", "flux-1-dev-bnb-4bit")
    tts_default = resolve_default_model_id("tts_tr", "coqui-xtts-v2-tr")
    blender_default = resolve_default_model_id("blender", "blender-5.2-lts")
    return {
        "config": {
            "api_port": api_port,
            "api_key": None,
            "auto_wake": True,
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
            "mcp_port": mcp_port,
            "mcp_require_approval": False,
            "services": {
                "qwen_vl": {
                    "selected_model_id": qwen_default,
                    "gpu": "L4",
                    "high_mem": False,
                    "idle_timeout_minutes": 15,
                    "local_port": 18001,
                },
                "flux": {
                    "selected_model_id": flux_default,
                    "gpu": "L4",
                    "high_mem": False,
                    "idle_timeout_minutes": 15,
                    "local_port": 18002,
                },
                "tts_tr": {
                    "selected_model_id": tts_default,
                    "gpu": "T4",
                    "high_mem": False,
                    "idle_timeout_minutes": 15,
                    "local_port": 18003,
                },
                "blender": {
                    "selected_model_id": blender_default,
                    "gpu": "L4",
                    "high_mem": False,
                    "idle_timeout_minutes": 15,
                    "local_port": 18004,
                    "retry_gpus": ["T4"],
                    "mount_drive": None,
                },
            },
            "custom_models": [],
        },
        "services": {
            "qwen_vl": {
                "service": "qwen_vl",
                "status": "sleeping",
                "session_name": "colabdash-qwen_vl",
                "active_model_id": None,
                "local_port": 18001,
                "started_at": None,
                "last_activity_at": None,
                "error_message": None,
                "tunnel_connected": False,
                "resources": None,
                "progress": {
                    "stage": "idle",
                    "stage_index": 0,
                    "stage_total": 8,
                    "percent": None,
                    "detail": None,
                    "last_log_line": None,
                    "updated_at": None,
                },
            },
            "flux": {
                "service": "flux",
                "status": "sleeping",
                "session_name": "colabdash-flux",
                "active_model_id": None,
                "local_port": 18002,
                "started_at": None,
                "last_activity_at": None,
                "error_message": None,
                "tunnel_connected": False,
                "resources": None,
                "progress": {
                    "stage": "idle",
                    "stage_index": 0,
                    "stage_total": 8,
                    "percent": None,
                    "detail": None,
                    "last_log_line": None,
                    "updated_at": None,
                },
            },
            "tts_tr": {
                "service": "tts_tr",
                "status": "sleeping",
                "session_name": "colabdash-tts_tr",
                "active_model_id": None,
                "local_port": 18003,
                "started_at": None,
                "last_activity_at": None,
                "error_message": None,
                "tunnel_connected": False,
                "resources": None,
                "progress": {
                    "stage": "idle",
                    "stage_index": 0,
                    "stage_total": 8,
                    "percent": None,
                    "detail": None,
                    "last_log_line": None,
                    "updated_at": None,
                },
            },
            "blender": {
                "service": "blender",
                "status": "sleeping",
                "session_name": "colabdash-blender",
                "active_model_id": None,
                "local_port": 18004,
                "started_at": None,
                "last_activity_at": None,
                "error_message": None,
                "tunnel_connected": False,
                "resources": None,
                "progress": {
                    "stage": "idle",
                    "stage_index": 0,
                    "stage_total": 8,
                    "percent": None,
                    "detail": None,
                    "last_log_line": None,
                    "updated_at": None,
                },
            },
        },
        "usage": {
            "balance_cu": 100.0,
            "usage_rate_per_hour": 0.0,
            "active_assignments": 0,
            "session_cu_spent": 0.0,
            "daily_cu_spent": 0.0,
            "daily_date": "2026-11-28",
            "last_updated_at": "2026-11-28T00:00:00Z",
            "guardrail_triggered": False,
            "guardrail_reason": None,
            "raw_output": None,
        },
        "drive_status": "disabled",
        "drive_auth_url": None,
        "drive_error": None,
        "setup_status": {
            "cli_found": True,
            "cli_path": "/usr/local/bin/colab",
            "cli_version": "0.8.0",
            "authenticated": True,
            "error": None,
            "accounts_count": 0,
            "use_drive_cache": False,
            "drive_status": "disabled",
            "drive_cache_path": "/content/drive/MyDrive/colab-dashboard-cache",
            "onboarding_dismissed": True,
        },
        "catalog": _build_ui_catalog(),
        "api_base_url": f"http://127.0.0.1:{api_port}/v1",
        "openai_base_url": f"http://127.0.0.1:{api_port}/openai/v1",
        "anthropic_base_url": f"http://127.0.0.1:{api_port}/anthropic",
    }


_TAURI_BRIDGE_INIT_JS = """
(() => {
  const callbacks = new Map();
  const listeners = new Map();
  let nextCbId = 1;
  let nextEvId = 1;
  window.__E2E_IPC_CALLS__ = [];

  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener(event, eventId) {
      const list = listeners.get(event) || [];
      listeners.set(event, list.filter((entry) => entry.eventId !== eventId));
    },
  };

  window.__TAURI_INTERNALS__ = {
    transformCallback(callback, once = false) {
      const id = nextCbId++;
      callbacks.set(id, { callback, once });
      return id;
    },
    async invoke(cmd, args = {}) {
      if (cmd === 'plugin:event|listen') {
        const event = args.event;
        const handlerId = args.handler;
        const eventId = nextEvId++;
        const list = listeners.get(event) || [];
        list.push({ eventId, handlerId });
        listeners.set(event, list);
        return eventId;
      }
      if (cmd === 'plugin:event|unlisten') {
        window.__TAURI_EVENT_PLUGIN_INTERNALS__.unregisterListener(args.event, args.eventId);
        return null;
      }
      window.__E2E_IPC_CALLS__.push({ cmd, args });
      return await window.__e2ePyInvoke(cmd, args);
    },
    convertFileSrc(path) {
      return path;
    },
    metadata: {
      currentWindow: { label: 'main' },
      currentWebview: { windowLabel: 'main', label: 'main' },
    },
  };

  window.__E2E_EMIT_EVENT__ = (event, payload) => {
    const list = listeners.get(event) || [];
    for (const entry of [...list]) {
      const rec = callbacks.get(entry.handlerId);
      if (!rec) continue;
      rec.callback({ event, id: entry.eventId, payload });
      if (rec.once) {
        callbacks.delete(entry.handlerId);
      }
    }
  };
})();
"""


class UiBridgeSession:
    """Drives the real compiled ui/dist in headless Chromium with Tauri IPC spying & event injection."""

    def __init__(
        self,
        initial_state: Optional[Dict[str, Any]] = None,
        invoke_handler: Optional[Callable[[str, Dict[str, Any], Dict[str, Any]], Any]] = None,
        live_dashboard: Optional[Any] = None,
    ) -> None:
        self.live_dashboard = live_dashboard
        if initial_state is not None:
            self.state: Dict[str, Any] = copy.deepcopy(initial_state)
        elif live_dashboard is not None:
            self.state = copy.deepcopy(live_dashboard.read_resource_json("colab://status"))
            self.state.setdefault("api_base_url", f"{live_dashboard.api_base}/v1")
            self.state.setdefault("openai_base_url", live_dashboard.openai_base)
            self.state.setdefault("anthropic_base_url", live_dashboard.anthropic_base)
        else:
            self.state = copy.deepcopy(default_ui_dashboard_state())
        self.invoke_handler = invoke_handler
        self.ipc_calls: List[Dict[str, Any]] = []
        self.page_errors: List[str] = []
        self.logs: List[Dict[str, Any]] = []
        self.mcp_activity: List[Dict[str, Any]] = []
        self.chats: List[Dict[str, Any]] = []
        self._chat_seq = 0
        self.server = StaticDistServer()
        self._pw: Optional[Playwright] = None
        self._browser: Optional[Browser] = None
        self._context: Optional[BrowserContext] = None
        self.page: Optional[Page] = None

    @staticmethod
    def _resolve_chromium_executable() -> Optional[str]:
        override = os.environ.get("PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH", "").strip()
        if override and Path(override).is_file():
            return override
        cache_root = Path(
            os.environ.get("PLAYWRIGHT_BROWSERS_PATH") or (Path.home() / ".cache" / "ms-playwright")
        )
        if cache_root.is_dir():
            for pat in (
                "chromium-*/chrome-linux64/chrome",
                "chromium_headless_shell-*/chrome-headless-shell-linux64/chrome-headless-shell",
            ):
                matches = sorted(cache_root.glob(pat), reverse=True)
                for m in matches:
                    if m.is_file():
                        return str(m)
        for sys_bin in ("/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser"):
            if Path(sys_bin).is_file():
                return sys_bin
        return None

    def start(self) -> "UiBridgeSession":
        if not os.environ.get("PLAYWRIGHT_BROWSERS_PATH"):
            default_cache = Path.home() / ".cache" / "ms-playwright"
            if default_cache.is_dir():
                os.environ["PLAYWRIGHT_BROWSERS_PATH"] = str(default_cache)

        self.server.start()
        self._pw = sync_playwright().start()
        exe = self._resolve_chromium_executable()
        launch_kwargs: Dict[str, Any] = {"headless": True}
        if exe:
            launch_kwargs["executable_path"] = exe
        self._browser = self._pw.chromium.launch(**launch_kwargs)
        self._context = self._browser.new_context(viewport={"width": 1440, "height": 900})
        self._context.set_default_timeout(5000)
        self.page = self._context.new_page()
        self.page.on("pageerror", lambda err: self.page_errors.append(str(err)))

        def _py_invoke(cmd: str, args: Optional[Dict[str, Any]] = None) -> Any:
            call_args = args or {}
            self.ipc_calls.append({"cmd": cmd, "args": call_args})
            if self.invoke_handler is not None:
                handled = self.invoke_handler(cmd, call_args, self.state)
                if handled is not _UNHANDLED:
                    return handled
            return self._default_ipc(cmd, call_args)

        self.page.expose_function("__e2ePyInvoke", _py_invoke)
        self.page.add_init_script(_TAURI_BRIDGE_INIT_JS)
        self.page.goto(self.server.url, wait_until="networkidle")
        return self

    def _default_ipc(self, cmd: str, args: Dict[str, Any]) -> Any:
        if cmd == "get_dashboard_state":
            return copy.deepcopy(self.state)
        if cmd == "get_config":
            return copy.deepcopy(self.state["config"])
        if cmd in ("save_config", "update_config"):
            if cmd == "save_config":
                cfg = args.get("config", {})
            else:
                cfg = apply_config_patch(self.state.get("config", {}), args.get("patch", {}))
            self.state["config"] = copy.deepcopy(cfg)
            port = cfg.get("api_port", 8765)
            self.state["api_base_url"] = f"http://127.0.0.1:{port}/v1"
            self.state["openai_base_url"] = f"http://127.0.0.1:{port}/openai/v1"
            self.state["anthropic_base_url"] = f"http://127.0.0.1:{port}/anthropic"
            return copy.deepcopy(self.state["config"])
        if cmd == "sync_tutorial_sha":
            sha = args.get("sha")
            old_sha = self.state["config"].get("tutorial_sha")
            if old_sha != sha:
                self.state["config"]["completed_tour_sections"] = []
                self.state["config"]["tutorial_completed"] = False
                self.state["config"]["tutorial_sha"] = sha
            return copy.deepcopy(self.state["config"])
        if cmd == "dismiss_onboarding":
            dismissed = bool(args.get("dismissed", True))
            self.state["config"]["onboarding_dismissed"] = dismissed
            if isinstance(self.state.get("setup_status"), dict):
                self.state["setup_status"]["onboarding_dismissed"] = dismissed
            return copy.deepcopy(self.state["config"])
        if cmd == "complete_tutorial":
            self.state["config"]["tutorial_completed"] = True
            return copy.deepcopy(self.state["config"])
        if cmd == "complete_tour_section":
            section = args.get("section")
            sha = args.get("sha")
            secs = list(self.state["config"].get("completed_tour_sections") or [])
            if section and section not in secs:
                secs.append(section)
            self.state["config"]["completed_tour_sections"] = secs
            if sha is not None:
                self.state["config"]["tutorial_sha"] = sha
            return copy.deepcopy(self.state["config"])
        if cmd == "reset_tutorials":
            sha = args.get("sha")
            self.state["config"]["completed_tour_sections"] = []
            self.state["config"]["tutorial_completed"] = False
            if sha is not None:
                self.state["config"]["tutorial_sha"] = sha
            return copy.deepcopy(self.state["config"])
        if cmd == "check_colab_setup":
            cfg = self.state.get("config", {})
            default_setup = {
                "cli_found": True,
                "cli_path": "/usr/local/bin/colab",
                "cli_version": "0.8.0",
                "authenticated": True,
                "error": None,
                "accounts_count": len(self.state.get("accounts") or []),
                "use_drive_cache": bool(cfg.get("use_drive_cache", False)),
                "drive_status": self.state.get("drive_status", "disabled"),
                "drive_cache_path": cfg.get("drive_cache_path", "/content/drive/MyDrive/colab-dashboard-cache"),
                "onboarding_dismissed": bool(cfg.get("onboarding_dismissed", True)),
            }
            if isinstance(self.state.get("setup_status"), dict):
                merged = dict(default_setup)
                merged.update(self.state["setup_status"])
                return merged
            return default_setup
        if cmd == "connect_drive":
            cfg = self.state.get("config", {})
            cache_path = cfg.get("drive_cache_path", "/content/drive/MyDrive/colab-dashboard-cache")
            if self.state.get("drive_status") == "auth_required" and self.state.get("drive_auth_url"):
                return {
                    "drive_status": "auth_required",
                    "drive_auth_url": self.state.get("drive_auth_url"),
                    "drive_error": self.state.get("drive_error"),
                    "drive_cache_path": cache_path,
                }
            self.state["drive_status"] = "mounted"
            self.state["drive_auth_url"] = None
            self.state["drive_error"] = None
            return {
                "drive_status": "mounted",
                "drive_auth_url": None,
                "drive_error": None,
                "drive_cache_path": cache_path,
            }
        if cmd == "confirm_drive_auth":
            cfg = self.state.get("config", {})
            cache_path = cfg.get("drive_cache_path", "/content/drive/MyDrive/colab-dashboard-cache")
            self.state["drive_status"] = "mounted"
            self.state["drive_auth_url"] = None
            self.state["drive_error"] = None
            return {
                "drive_status": "mounted",
                "drive_auth_url": None,
                "drive_error": None,
                "drive_cache_path": cache_path,
            }
        if cmd == "start_service":
            svc_id = args.get("service")
            if self.live_dashboard is not None and svc_id:
                self.live_dashboard.mcp_rpc(
                    "tools/call",
                    {"name": "colab_start_service", "arguments": {"service": svc_id}},
                )
                self.state = copy.deepcopy(self.live_dashboard.read_resource_json("colab://status"))
                return copy.deepcopy(self.state)
            if svc_id in self.state.get("services", {}):
                svc = self.state["services"][svc_id]
                svc["status"] = "running"
                svc["tunnel_connected"] = True
                if svc.get("resources") is None:
                    mock_res = (self.state.get("mock_resources") or {}).get(svc_id)
                    if isinstance(mock_res, dict):
                        svc["resources"] = copy.deepcopy(mock_res)
                return copy.deepcopy(self.state)
            return None
        if cmd == "stop_service":
            svc_id = args.get("service")
            if self.live_dashboard is not None and svc_id:
                self.live_dashboard.mcp_rpc(
                    "tools/call",
                    {"name": "colab_stop_service", "arguments": {"service": svc_id}},
                )
                self.state = copy.deepcopy(self.live_dashboard.read_resource_json("colab://status"))
                return copy.deepcopy(self.state)
            if svc_id in self.state.get("services", {}):
                svc = self.state["services"][svc_id]
                svc["status"] = "sleeping"
                svc["active_model_id"] = None
                svc["started_at"] = None
                svc["last_activity_at"] = None
                svc["error_message"] = None
                svc["tunnel_connected"] = False
                svc["resources"] = None
                svc.pop("system_resources", None)
                svc.pop("vm_resources", None)
                if isinstance(svc.get("progress"), dict):
                    svc["progress"].update(
                        {
                            "stage": "idle",
                            "stage_index": 0,
                            "percent": None,
                            "detail": None,
                            "last_log_line": None,
                            "updated_at": None,
                        }
                    )
                return copy.deepcopy(self.state)
            return None
        if cmd == "stop_services":
            svc_ids = args.get("services") or args.get("service_ids") or []
            if self.live_dashboard is not None and svc_ids:
                for sid in svc_ids:
                    self.live_dashboard.mcp_rpc(
                        "tools/call",
                        {"name": "colab_stop_service", "arguments": {"service": sid}},
                    )
                self.state = copy.deepcopy(self.live_dashboard.read_resource_json("colab://status"))
                return copy.deepcopy(self.state)
            for sid in svc_ids:
                svc = self.state.get("services", {}).get(sid)
                if isinstance(svc, dict):
                    svc["status"] = "sleeping"
                    svc["active_model_id"] = None
                    svc["started_at"] = None
                    svc["last_activity_at"] = None
                    svc["error_message"] = None
                    svc["tunnel_connected"] = False
                    svc["resources"] = None
                    svc.pop("system_resources", None)
                    svc.pop("vm_resources", None)
                    if isinstance(svc.get("progress"), dict):
                        svc["progress"].update(
                            {
                                "stage": "idle",
                                "stage_index": 0,
                                "percent": None,
                                "detail": None,
                                "last_log_line": None,
                                "updated_at": None,
                            }
                        )
            return copy.deepcopy(self.state)
        if cmd == "get_logs":
            return copy.deepcopy(self.logs)
        if cmd == "get_mcp_activity":
            return copy.deepcopy(self.mcp_activity)
        if cmd == "get_catalog":
            return copy.deepcopy(self.state["catalog"])
        if cmd == "list_chats":
            return copy.deepcopy(self.chats)
        if cmd == "create_chat":
            self._chat_seq += 1
            now = "2026-11-29T00:00:00Z"
            thread = {
                "id": f"chat-{self._chat_seq}",
                "title": args.get("title") or "New Chat",
                "model_id": args.get("modelId") or args.get("model_id") or self.state["config"]["services"]["qwen_vl"]["selected_model_id"],
                "system_prompt": args.get("systemPrompt") or args.get("system_prompt") or "",
                "created_at": now,
                "updated_at": now,
                "messages": [],
            }
            self.chats.insert(0, thread)
            return copy.deepcopy(thread)
        if cmd == "save_chat":
            chat = copy.deepcopy(args.get("chat", {}))
            chat["updated_at"] = "2026-11-29T00:00:01Z"
            idx = next((i for i, c in enumerate(self.chats) if c.get("id") == chat.get("id")), -1)
            if idx >= 0:
                self.chats[idx] = chat
            else:
                self.chats.insert(0, chat)
            return copy.deepcopy(chat)
        if cmd == "rename_chat":
            cid = args.get("chatId") or args.get("chat_id")
            title = (args.get("title") or "").strip()
            for c in self.chats:
                if c.get("id") == cid:
                    if title:
                        c["title"] = title
                    c["updated_at"] = "2026-11-29T00:00:02Z"
                    return copy.deepcopy(c)
            return None
        if cmd == "delete_chat":
            cid = args.get("chatId") or args.get("chat_id")
            self.chats = [c for c in self.chats if c.get("id") != cid]
            return copy.deepcopy(self.chats)
        if cmd == "get_mcp_connection_info":
            mcp_port = self.state["config"].get("mcp_port", 8766)
            return {
                "enabled": self.state["config"].get("mcp_enabled", True),
                "require_approval": self.state["config"].get("mcp_require_approval", False),
                "port": mcp_port,
                "http_url": f"http://127.0.0.1:{mcp_port}/mcp",
                "stdio_command": "colab-dashboard",
                "stdio_args": ["--mcp"],
                "config_snippet_json": "{}",
                "tools_count": 10,
            }
        if cmd == "refresh_usage":
            return copy.deepcopy(self.state["usage"])
        if cmd == "approve_mcp_call":
            call_id = args.get("callId") or args.get("call_id")
            for rec in self.mcp_activity:
                if rec.get("id") == call_id:
                    rec["status"] = "running"
                    return copy.deepcopy(rec)
            return None
        if cmd == "reject_mcp_call":
            call_id = args.get("callId") or args.get("call_id")
            reason = args.get("reason")
            for rec in self.mcp_activity:
                if rec.get("id") == call_id:
                    rec["status"] = "rejected"
                    rec["error"] = reason or "Rejected by user"
                    return copy.deepcopy(rec)
            return None
        if cmd == "kill_all_vms":
            if self.live_dashboard is not None:
                self.live_dashboard.mcp_rpc("tools/call", {"name": "colab_kill_all", "arguments": {}})
                self.state = copy.deepcopy(self.live_dashboard.read_resource_json("colab://status"))
                return copy.deepcopy(self.state)
            for svc in self.state.get("services", {}).values():
                svc["status"] = "sleeping"
                svc["active_model_id"] = None
                svc["started_at"] = None
                svc["last_activity_at"] = None
                svc["error_message"] = None
                svc["tunnel_connected"] = False
                svc["resources"] = None
                svc.pop("system_resources", None)
                svc.pop("vm_resources", None)
                if isinstance(svc.get("progress"), dict):
                    svc["progress"].update(
                        {
                            "stage": "idle",
                            "stage_index": 0,
                            "percent": None,
                            "detail": None,
                            "last_log_line": None,
                            "updated_at": None,
                        }
                    )
            return copy.deepcopy(self.state)
        return None

    def emit_event(self, event_name: str, payload: Any) -> None:
        assert self.page is not None
        self.page.evaluate(
            "([ev, pl]) => window.__E2E_EMIT_EVENT__(ev, pl)",
            [event_name, payload],
        )

    def stop(self) -> None:
        try:
            if self._context is not None:
                try:
                    self._context.close()
                finally:
                    self._context = None
        finally:
            try:
                if self._browser is not None:
                    try:
                        self._browser.close()
                    finally:
                        self._browser = None
            finally:
                try:
                    if self._pw is not None:
                        try:
                            self._pw.stop()
                        finally:
                            self._pw = None
                finally:
                    self.server.stop()


_UNHANDLED = object()
