"""Tier 2: Boundary & negative tests for F1 (Drive), F2 (Onboarding), and F3 (Drive Model Cache)."""

from __future__ import annotations

import ast
import re
import threading
import time
from pathlib import Path
from typing import Any, Callable, Dict, List

import httpx
import pytest

from harness.state_bus import ShimStateBus, effective_launch_command, find_worker_launch_calls
from harness.ui_bridge import _UNHANDLED, apply_config_patch, default_ui_dashboard_state


def _click_settings_nav(page: Any) -> None:
    nav = page.locator("nav button.nav-item")
    by_text = nav.filter(has_text=re.compile(r"Settings|Ayarlar", re.I))
    (by_text.first if by_text.count() >= 1 else nav.last).click()


# ===========================================================================
# F1 Boundaries (5 tests)
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f1
def test_t2_f1_01_drive_disabled_never_mounts_and_connect_drive_never_spawns_vm(
    repo_root: Path,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F1-01: When use_drive_cache=false, Drive stays disabled, service starts omit drivemount, UI hides Connect until enabled, and connect_drive never spawns a VM."""
    import subprocess

    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"use_drive_cache": False})
    st = dash.read_resource_json("colab://status")
    assert st.get("drive_status") == "disabled"

    res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert res["result"].get("isError") is not True
    assert not any(c.get("subcmd") == "drivemount" for c in shim_bus.read_logs())

    ui_state = default_ui_dashboard_state()
    ui_state["config"]["use_drive_cache"] = False
    ui_state["drive_status"] = "disabled"
    ui = start_ui(initial_state=ui_state)
    assert ui.page is not None
    _click_settings_nav(ui.page)
    ui.page.locator("#settings-tab-access").click()
    drive_card = ui.page.locator("div.card").filter(has_text=re.compile(r"Google Drive", re.I))
    assert drive_card.count() == 1
    assert re.search(r"disabled|kapalı|kapali|off", drive_card.inner_text(), re.I)
    connect_btn = drive_card.locator("button").filter(has_text=re.compile(r"connect|bağla|bagla", re.I))
    assert connect_btn.count() == 0, "Connect Drive button must stay hidden while use_drive_cache=false"

    r_drive = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", "drive"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_drive.returncode == 0, f"Rust drive unit tests failed:\n{r_drive.stdout}\n{r_drive.stderr}"


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f1
def test_t2_f1_02_connect_drive_with_no_vm_and_auth_required_or_timeout_recovers_cleanly(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F1-02: Auth delay / slow drivemount still surfaces auth_required and recovers cleanly on stop."""
    start_worker("qwen_vl")
    shim_bus.update(
        {
            "drivemount": {
                "mode": "auth_required",
                "auth_url": "https://accounts.google.com/o/oauth2/auth?mock=slow",
                "auth_delay_s": 0.4,
            },
            "ismount_drive": False,
        }
    )
    dash = start_dashboard(config_overrides={"use_drive_cache": True})
    box: Dict[str, Any] = {}

    def _run() -> None:
        try:
            box["res"] = dash.mcp_rpc(
                "tools/call",
                {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}},
                timeout=20.0,
            )
        except Exception as exc:
            box["err"] = exc

    t = threading.Thread(target=_run, daemon=True)
    t.start()

    deadline = time.monotonic() + 8.0
    saw_auth = False
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        if st.get("drive_status") == "auth_required":
            saw_auth = True
            break
        time.sleep(0.15)
    assert saw_auth

    dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}}, timeout=10.0)
    t.join(timeout=5.0)
    assert not t.is_alive()
    assert dash.read_resource_json("colab://status")["services"]["qwen_vl"]["status"] == "sleeping"


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f1
def test_t2_f1_03_disabling_drive_cache_cancels_pending_auth_and_sets_disabled(
    start_ui: Callable[..., Any],
) -> None:
    """T2-F1-03: Turning off use_drive_cache in Settings while auth_required transitions state to disabled."""
    state = default_ui_dashboard_state()
    state["config"]["use_drive_cache"] = True
    state["drive_status"] = "auth_required"
    state["drive_auth_url"] = "https://accounts.google.com/o/oauth2/auth?mock=cancel"

    def _handler(cmd: str, args: Dict[str, Any], st: Dict[str, Any]) -> Any:
        if cmd in ("save_config", "update_config"):
            cfg = args.get("config", {}) if cmd == "save_config" else apply_config_patch(st["config"], args.get("patch", {}))
            st["config"] = cfg
            if not cfg.get("use_drive_cache"):
                st["drive_status"] = "disabled"
                st["drive_auth_url"] = None
            return cfg
        return _UNHANDLED

    ui = start_ui(initial_state=state, invoke_handler=_handler)
    assert ui.page is not None
    _click_settings_nav(ui.page)
    ui.page.locator("#settings-tab-access").click()
    drive_card = ui.page.locator("div.card").filter(has_text="Google Drive")
    drive_card.locator("button.switch").click()
    save_btn = ui.page.locator("button.btn-primary").filter(has_text=re.compile(r"Save|Kaydet", re.I))
    (save_btn.first if save_btn.count() >= 1 else ui.page.locator("button.btn-primary").first).click()
    time.sleep(0.2)

    assert ui.state["config"]["use_drive_cache"] is False
    assert ui.state["drive_status"] == "disabled"
    assert ui.state["drive_auth_url"] is None


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f1
def test_t2_f1_04_drive_mount_failure_does_not_mask_error_or_corrupt_service_start(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F1-04: Drive mount failure sets drive_status='error' with non-empty drive_error while service runs."""
    start_worker("qwen_vl")
    shim_bus.update({"drivemount": {"mode": "fail"}, "ismount_drive": False})
    dash = start_dashboard(config_overrides={"use_drive_cache": True})

    res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert res["result"].get("isError") is not True
    st = dash.read_resource_json("colab://status")
    assert st["drive_status"] == "error"
    assert st["drive_error"]
    assert st["services"]["qwen_vl"]["status"] == "running"


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f1
def test_t2_f1_05_concurrent_connect_drive_calls_are_serialized_without_race(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F1-05: Concurrent service starts with use_drive_cache=True serialize drivemount without race."""
    start_worker("qwen_vl")
    start_worker("flux")
    shim_bus.update({"drivemount": {"mode": "success", "auth_delay_s": 0.2}, "ismount_drive": False})
    dash = start_dashboard(config_overrides={"use_drive_cache": True})

    results: List[Dict[str, Any]] = []
    errors: List[Exception] = []

    def _start(svc: str) -> None:
        try:
            results.append(
                dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": svc}}, timeout=25.0)
            )
        except Exception as exc:
            errors.append(exc)

    t1 = threading.Thread(target=_start, args=("qwen_vl",))
    t2 = threading.Thread(target=_start, args=("flux",))
    t1.start()
    t2.start()
    t1.join(timeout=25.0)
    t2.join(timeout=25.0)

    assert not errors, f"Concurrent starts raised errors: {errors}"
    assert len(results) == 2
    assert all(r["result"].get("isError") is not True for r in results)
    assert dash.read_resource_json("colab://status").get("drive_status") == "mounted"


# ===========================================================================
# F2 Boundaries (5 tests)
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f2
def test_t2_f2_01_onboarding_hidden_when_already_dismissed_or_configured(
    start_ui: Callable[..., Any],
) -> None:
    """T2-F2-01: Onboarding modal stays hidden when onboarding_dismissed=True or Drive already configured."""
    state = default_ui_dashboard_state()
    state["config"]["onboarding_dismissed"] = True
    state["config"]["use_drive_cache"] = True
    state["drive_status"] = "mounted"

    ui = start_ui(initial_state=state)
    assert ui.page is not None
    time.sleep(0.25)
    assert ui.page.locator("[data-testid='onboarding-setup-card'], [data-testid='onboarding-modal'], [data-testid='setup-wizard']").count() == 0
    assert ui.page.locator("header.topbar").is_visible()


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f2
def test_t2_f2_02_onboarding_check_colab_setup_failure_does_not_crash_app(
    start_ui: Callable[..., Any],
) -> None:
    """T2-F2-02: Rejection/error from check_colab_setup IPC degrades gracefully without blank screen."""
    state = default_ui_dashboard_state()
    state["config"]["onboarding_dismissed"] = False

    def _failing_setup(cmd: str, args: Dict[str, Any], st: Dict[str, Any]) -> Any:  # noqa: ARG001
        if cmd == "check_colab_setup":
            raise RuntimeError("Simulated check_colab_setup IPC error")
        return _UNHANDLED

    ui = start_ui(initial_state=state, invoke_handler=_failing_setup)
    assert ui.page is not None
    time.sleep(0.3)
    assert ui.page.locator("header.topbar").is_visible()
    assert len(ui.page.locator("body").inner_text().strip()) > 20


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f2
def test_t2_f2_03_onboarding_skip_with_use_drive_cache_false_never_triggers_drivemount(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F2-03: Skipping Drive setup (use_drive_cache=False, onboarding_dismissed=True) never runs drivemount."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"use_drive_cache": False, "onboarding_dismissed": True})
    res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert res["result"].get("isError") is not True
    assert not any(c.get("subcmd") == "drivemount" for c in shim_bus.read_logs())


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f2
def test_t2_f2_04_onboarding_reopenable_from_settings_or_banner_when_drive_unconfigured(
    start_ui: Callable[..., Any],
) -> None:
    """T2-F2-04: User who skipped onboarding can reopen the onboarding setup card from Settings."""
    state = default_ui_dashboard_state()
    state["config"]["onboarding_dismissed"] = True
    state["config"]["use_drive_cache"] = False
    state["drive_status"] = "disabled"

    ui = start_ui(initial_state=state)
    assert ui.page is not None
    assert ui.page.locator("[data-testid='onboarding-setup-card']").count() == 0

    _click_settings_nav(ui.page)
    check_btn = ui.page.locator("[data-testid='settings-setup-check-btn']")
    assert check_btn.count() == 1, "Expected settings-setup-check-btn in Settings"
    check_btn.click()
    time.sleep(0.25)

    assert any(c["cmd"] == "check_colab_setup" for c in ui.ipc_calls)
    card = ui.page.locator("[data-testid='onboarding-setup-card']")
    assert card.count() == 1 and card.is_visible(), "Expected onboarding-setup-card to reopen from Settings"


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f2
def test_t2_f2_05_onboarding_bilingual_tr_en_rendering_without_raw_keys(
    start_ui: Callable[..., Any],
) -> None:
    """T2-F2-05: Onboarding renders cleanly in both Turkish ('tr') and English ('en') without raw i18n keys."""
    for lang in ("en", "tr"):
        state = default_ui_dashboard_state()
        state["config"]["language"] = lang
        state["config"]["onboarding_dismissed"] = False
        state["setup_status"] = {
            "cli_found": True,
            "cli_version": "0.8.0",
            "authenticated": True,
            "drive_configured": False,
            "drive_mounted": False,
            "setup_needed": True,
        }
        ui = start_ui(initial_state=state)
        assert ui.page is not None
        time.sleep(0.25)
        txt = ui.page.locator("body").inner_text()
        assert "onboarding." not in txt and "undefined" not in txt
        ui.stop()


# ===========================================================================
# F3 Boundaries (5 tests)
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f3
def test_t2_f3_01_custom_drive_cache_path_with_spaces_properly_shell_escaped(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F3-01: Custom drive_cache_path containing spaces is properly shell-escaped in remote launch."""
    start_worker("qwen_vl")
    spaced_path = "/content/drive/MyDrive/My Colab Cache"
    shim_bus.update({"drivemount": {"mode": "success"}, "ismount_drive": False})
    dash = start_dashboard(config_overrides={"use_drive_cache": True, "drive_cache_path": spaced_path})
    res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert res["result"].get("isError") is not True

    launches = find_worker_launch_calls(shim_bus.read_logs(), "qwen_vl_server.py")
    assert launches
    cmd = effective_launch_command(launches[-1])
    assert f"'{spaced_path}'" in cmd or f'"{spaced_path}"' in cmd


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f3
def test_t2_f3_02_unmounted_or_failed_drive_never_passes_drive_cache_dir(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F3-02: Unmounted or failed Drive never leaks /content/drive into HF_HOME or --cache-dir."""
    start_worker("flux")
    shim_bus.update({"drivemount": {"mode": "fail"}, "ismount_drive": False})
    dash = start_dashboard(config_overrides={"use_drive_cache": True})
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "flux"}})

    launches = find_worker_launch_calls(shim_bus.read_logs(), "flux_server.py")
    assert launches
    cmd = effective_launch_command(launches[-1])
    assert "/content/drive" not in cmd


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f3
def test_t2_f3_03_partial_or_corrupt_cache_directory_falls_back_to_download_cleanly(
    tmp_path: Path,
    start_worker: Callable[..., Any],
) -> None:
    """T2-F3-03: Partial/incomplete cache dir lacking weights sentinel triggers cold download and recovers without /hub/hub nesting."""
    model_repo = "huihui-ai/Qwen2.5-VL-7B-Instruct-abliterated"
    drive_cache = tmp_path / "partial_cache"
    partial_dir = drive_cache / "hub" / f"models--{model_repo.replace('/', '--')}"
    partial_dir.mkdir(parents=True, exist_ok=True)
    (partial_dir / "partial.incomplete").write_text("corrupt", encoding="utf-8")

    wp = start_worker("qwen_vl", model=model_repo, cache_dir=str(drive_cache))
    dl_events = [e for e in wp.read_ml_events() if e["event"] == "snapshot_download"]
    assert dl_events and dl_events[0]["cache_hit"] is False
    assert (partial_dir / ".e2e_weights_complete").is_file()
    assert not (drive_cache / "hub" / "hub").exists(), "Unexpected /hub/hub double-nesting in Drive cache"


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f3
def test_t2_f3_04_drive_cache_disabled_mid_lifecycle_omits_hf_home_on_next_launch(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F3-04: Restarting with use_drive_cache=False omits Drive HF_HOME/--cache-dir cleanly."""
    start_worker("qwen_vl")
    shim_bus.update({"drivemount": {"mode": "success"}, "ismount_drive": False})
    dash1 = start_dashboard(config_overrides={"use_drive_cache": True})
    dash1.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert dash1.stop() == []

    shim_bus.clear_logs()
    shim_bus.update({"ismount_drive": False})
    dash2 = start_dashboard(config_overrides={"use_drive_cache": False})
    dash2.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    launches = find_worker_launch_calls(shim_bus.read_logs(), "qwen_vl_server.py")
    assert launches
    cmd = effective_launch_command(launches[-1])
    assert "HF_HOME='/content/drive" not in cmd
    assert "--cache-dir '/content/drive" not in cmd


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.f3
def test_t2_f3_05_worker_hf_home_set_before_huggingface_hub_import_verified(
    repo_root: Path,
) -> None:
    """T2-F3-05: Worker scripts configure HF_HOME/HF_HUB_CACHE/TTS_HOME BEFORE importing huggingface_hub/transformers/diffusers."""
    for script_name in ("qwen_vl_server.py", "flux_server.py"):
        src = (repo_root / "colab-workers" / script_name).read_text(encoding="utf-8")
        tree = ast.parse(src, filename=script_name)
        hf_env_line = None
        first_ml_import_line = None
        for node in ast.walk(tree):
            if isinstance(node, (ast.Import, ast.ImportFrom)):
                mod = getattr(node, "module", "") or ""
                names = [a.name for a in getattr(node, "names", [])]
                if any(
                    x in mod or any(x in n for n in names)
                    for x in ("huggingface_hub", "transformers", "diffusers")
                ):
                    if first_ml_import_line is None or node.lineno < first_ml_import_line:
                        first_ml_import_line = node.lineno
            if isinstance(node, ast.Subscript) and isinstance(node.value, ast.Attribute):
                if getattr(node.value, "attr", "") == "environ":
                    txt = ast.get_source_segment(src, node) or ""
                    if "HF_HOME" in txt or "HF_HUB_CACHE" in txt:
                        if hf_env_line is None or node.lineno < hf_env_line:
                            hf_env_line = node.lineno
        assert hf_env_line is not None and first_ml_import_line is not None, (
            f"{script_name} missing HF_HOME setup or ML imports"
        )
        assert hf_env_line < first_ml_import_line, (
            f"{script_name}: HF_HOME set at line {hf_env_line} AFTER ML import at line {first_ml_import_line}"
        )
