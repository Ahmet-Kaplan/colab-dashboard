"""Tier 1: Feature coverage tests for F1 (Drive), F2 (Onboarding), and F3 (Drive Model Cache)."""

from __future__ import annotations

import json
import os
import re
import subprocess
import time
from pathlib import Path
from typing import Any, Callable, Dict, List

import httpx
import pytest

from harness.state_bus import ShimStateBus, effective_launch_command, find_worker_launch_calls
from harness.ui_bridge import _UNHANDLED, default_ui_dashboard_state


def _click_settings_nav(page: Any) -> None:
    nav = page.locator("nav button.nav-item")
    by_text = nav.filter(has_text=re.compile(r"Settings|Ayarlar", re.I))
    (by_text.first if by_text.count() >= 1 else nav.last).click()


# ===========================================================================
# F1: Restore Google Drive Connectivity & Status Persistence (5 tests)
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f1
def test_t1_f1_01_connect_drive_from_idle_or_running_persists_mounted_status(
    repo_root: Path,
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-F1-01: Connecting Google Drive from idle (all VMs sleeping) succeeds and persists mounted status."""
    shim_bus.update({"drivemount": {"mode": "success"}, "ismount_drive": False})
    dash = start_dashboard(config_overrides={"use_drive_cache": True})
    st_init = dash.read_resource_json("colab://status")
    assert st_init["services"]["qwen_vl"]["status"] == "sleeping"

    # Verify Rust connect_drive unit/integration tests permit idle connection without requiring active VM
    r_drive = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", "drive"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_drive.returncode == 0, f"Rust drive tests failed:\n{r_drive.stdout}\n{r_drive.stderr}"

    # Verify UI triggers connect_drive cleanly even when all services are sleeping
    state = default_ui_dashboard_state()
    state["config"]["use_drive_cache"] = True
    state["drive_status"] = "disabled"
    ui = start_ui(initial_state=state)
    assert ui.page is not None
    _click_settings_nav(ui.page)
    ui.page.locator("#settings-tab-access").click()
    drive_card = ui.page.locator("div.card").filter(has_text=re.compile(r"Google Drive", re.I))
    connect_btn = drive_card.locator("button").filter(
        has_text=re.compile(r"connect|bağla|bagla|mount|enable", re.I)
    )
    assert connect_btn.count() >= 1, "Expected Connect Drive button in Settings Google Drive card"
    connect_btn.first.click()
    time.sleep(0.2)
    assert any(c["cmd"] in ("connect_drive", "confirm_drive_auth") for c in ui.ipc_calls)


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f1
def test_t1_f1_02_drive_status_persists_across_service_stop_not_forced_disabled(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-F1-02: Reusing a pre-mounted Drive via MCP persists status across service stop without forcing 'disabled'."""
    start_worker("qwen_vl")
    shim_bus.update({"ismount_drive": True})
    dash = start_dashboard(
        config_overrides={"use_drive_cache": True},
        extra_env={"COLAB_WATCHDOG_TICK_SECS": "1"},
    )
    res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert res["result"].get("isError") is not True
    st_running = dash.read_resource_json("colab://status")
    assert st_running.get("drive_status") == "mounted"
    assert st_running.get("drive_auth_url") is None
    assert st_running.get("drive_error") is None
    assert not any(c.get("subcmd") == "drivemount" for c in shim_bus.read_logs()), (
        "Unattended MCP start must reuse pre-mounted Drive without calling drivemount"
    )

    stop_res = dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}})
    assert stop_res["result"].get("isError") is not True

    # Allow watchdog ticks to run with all services sleeping
    time.sleep(1.5)
    st_after = dash.read_resource_json("colab://status")
    assert st_after["services"]["qwen_vl"]["status"] == "sleeping"
    assert st_after.get("drive_status") != "disabled", (
        f"Watchdog regressed drive_status to 'disabled' on idle stop: {st_after}"
    )


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f1
def test_t1_f1_03_global_drive_connect_and_auth_from_dashboard_and_settings_ui(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F1-03: Drive connect/auth action is accessible directly from Dashboard ServiceCard/WakeStatusCard and Settings."""
    state = default_ui_dashboard_state()
    state["config"]["use_drive_cache"] = True
    state["drive_status"] = "auth_required"
    state["drive_auth_url"] = "https://accounts.google.com/o/oauth2/auth?mock=f103"
    state["drive_error"] = None
    state["services"]["qwen_vl"]["status"] = "starting"
    state["services"]["qwen_vl"]["progress"]["stage"] = "mounting_drive"

    def _handler(cmd: str, args: Dict[str, Any], st: Dict[str, Any]) -> Any:  # noqa: ARG001
        if cmd in ("connect_drive", "confirm_drive_auth"):
            st["drive_status"] = "mounted"
            st["drive_auth_url"] = None
            return {
                "drive_status": "mounted",
                "drive_auth_url": None,
                "drive_error": None,
                "drive_cache_path": st["config"]["drive_cache_path"],
            }
        return _UNHANDLED

    ui = start_ui(initial_state=state, invoke_handler=_handler)
    assert ui.page is not None

    # Dashboard view must directly expose the Drive auth confirmation button (no Settings fallback)
    dash_btn = ui.page.locator(
        "[data-testid='wake-drive-auth-box'] button, [data-testid^='service-drive-auth-'] button"
    ).filter(has_text=re.compile(r"confirm|connect|auth|onayla|bağla|bagla", re.I))
    assert dash_btn.count() >= 1, "Dashboard view must directly render Drive auth/confirm button"
    dash_btn.first.click()
    time.sleep(0.2)
    assert any(c["cmd"] in ("connect_drive", "confirm_drive_auth") for c in ui.ipc_calls)

    # Separately verify Settings Google Drive card also exposes its Drive action
    _click_settings_nav(ui.page)
    ui.page.locator("#settings-tab-access").click()
    drive_card = ui.page.locator("div.card").filter(has_text=re.compile(r"Google Drive", re.I))
    assert drive_card.count() >= 1
    settings_drive_btn = drive_card.locator("button").filter(
        has_text=re.compile(r"connect|confirm|re-verify|doğrula|dogrula|bağla|bagla", re.I)
    )
    assert settings_drive_btn.count() >= 1, "Settings Drive card must also expose Drive connect/verify button"


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f1
def test_t1_f1_04_unattended_mcp_skips_unmounted_drive_prompt_and_reuses_premounted_drive(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-F1-04: Unattended MCP never prompts or calls drivemount when unmounted, and reuses preverified mounts without drivemount."""
    start_worker("qwen_vl")
    auth_url = "https://accounts.google.com/o/oauth2/auth?mock=f104"
    shim_bus.update(
        {
            "drivemount": {"mode": "auth_required", "auth_url": auth_url, "auth_delay_s": 0.1},
            "ismount_drive": False,
        }
    )
    dash = start_dashboard(config_overrides={"use_drive_cache": True})

    # Unmounted Drive: unattended MCP must start service without prompting, calling drivemount, or passing Drive cache
    res_unmounted = dash.mcp_rpc(
        "tools/call",
        {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}},
        timeout=20.0,
    )
    assert res_unmounted["result"].get("isError") is not True
    st_unmounted = dash.read_resource_json("colab://status")
    assert st_unmounted["services"]["qwen_vl"]["status"] == "running"
    assert st_unmounted.get("drive_status") not in ("auth_required", "mounted")
    assert st_unmounted.get("drive_auth_url") is None
    calls_unmounted = shim_bus.read_logs()
    assert not any(c.get("subcmd") == "drivemount" for c in calls_unmounted), (
        "Unattended MCP start must never invoke colab drivemount when Drive is unmounted"
    )
    launches_unmounted = find_worker_launch_calls(calls_unmounted, "qwen_vl_server.py")
    assert launches_unmounted
    assert "/content/drive" not in effective_launch_command(launches_unmounted[-1])

    stop_res = dash.mcp_rpc(
        "tools/call",
        {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}},
        timeout=10.0,
    )
    assert stop_res["result"].get("isError") is not True

    # Pre-mounted Drive: unattended MCP reuses verified mount without drivemount and wires Drive cache
    shim_bus.clear_logs()
    shim_bus.update({"ismount_drive": True})
    res_mounted = dash.mcp_rpc(
        "tools/call",
        {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}},
        timeout=20.0,
    )
    assert res_mounted["result"].get("isError") is not True
    st_mounted = dash.read_resource_json("colab://status")
    assert st_mounted["services"]["qwen_vl"]["status"] == "running"
    assert st_mounted.get("drive_status") == "mounted"
    assert st_mounted.get("drive_auth_url") is None
    assert st_mounted.get("drive_error") is None
    calls_mounted = shim_bus.read_logs()
    assert not any(c.get("subcmd") == "drivemount" for c in calls_mounted), (
        "Unattended MCP start must reuse pre-mounted Drive without calling drivemount"
    )
    launches_mounted = find_worker_launch_calls(calls_mounted, "qwen_vl_server.py")
    assert launches_mounted
    cmd_mounted = effective_launch_command(launches_mounted[-1])
    assert "HF_HOME='/content/drive/" in cmd_mounted
    assert "--cache-dir '/content/drive/" in cmd_mounted


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f1
def test_t1_f1_05_drive_status_surfaces_consistently_in_dashboard_state_and_mcp(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-F1-05: Pre-mounted Drive status surfaces consistently across colab://status, colab_status MCP tool, and UI without drivemount."""
    start_worker("flux")
    shim_bus.update({"ismount_drive": True})
    dash = start_dashboard(config_overrides={"use_drive_cache": True})

    res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "flux"}})
    assert res["result"].get("isError") is not True
    assert not any(c.get("subcmd") == "drivemount" for c in shim_bus.read_logs()), (
        "Unattended MCP start must reuse pre-mounted Drive without calling drivemount"
    )

    res_state = dash.read_resource_json("colab://status")
    tool_state = dash.mcp_status(refresh_usage=False)
    assert res_state.get("drive_status") == "mounted"
    assert res_state.get("drive_error") is None
    assert res_state.get("drive_auth_url") is None
    assert tool_state.get("api_base_url") == res_state.get("api_base_url")
    assert tool_state.get("services") == res_state.get("services")
    assert tool_state.get("usage") == res_state.get("usage")

    ui = start_ui(live_dashboard=dash)
    assert ui.page is not None
    indicators = ui.page.locator("[data-testid='service-drive-indicator']")
    assert indicators.count() >= 1
    txt = " ".join(indicators.all_inner_texts())
    assert re.search(r"mounted|connected|bağlı|bagli|ready", txt, re.I), (
        f"Expected mounted Drive indicator in UI, got: {txt!r}"
    )


# ===========================================================================
# F2: Onboarding / Setup Flow with Recommended Skippable Drive Setup (5 tests)
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f2
def test_t1_f2_01_onboarding_opens_on_first_run_with_missing_drive_and_cli_check(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F2-01: First-run UI checks colab setup and shows recommended Drive onboarding when unconfigured."""
    state = default_ui_dashboard_state()
    state["config"]["onboarding_dismissed"] = False
    state["config"]["tutorial_completed"] = False
    state["config"]["use_drive_cache"] = False
    state["drive_status"] = "disabled"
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
    time.sleep(0.3)

    assert any(c["cmd"] == "check_colab_setup" for c in ui.ipc_calls), (
        f"Expected startup check_colab_setup IPC call; saw {[c['cmd'] for c in ui.ipc_calls]}"
    )
    onboarding = ui.page.locator("[data-testid='onboarding-setup-card'], [data-testid='onboarding-modal'], [data-testid='setup-wizard'], div.modal-card, div[role='dialog']").filter(
        has_text=re.compile(r"Google Drive|setup|kurulum|welcome|hoş|hos", re.I)
    )
    assert onboarding.count() >= 1, "Expected onboarding setup card/modal on first run with unconfigured Drive"


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f2
def test_t1_f2_02_onboarding_recommends_drive_setup_and_connects_when_accepted(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F2-02: Accepting recommended Drive setup in onboarding enables cache and invokes connect_drive."""
    state = default_ui_dashboard_state()
    state["config"]["onboarding_dismissed"] = False
    state["config"]["use_drive_cache"] = False
    state["drive_status"] = "disabled"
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
    time.sleep(0.3)

    # Prefer the setup card's own button: the text fallback also matches the "Connect Permanent
    # Drive" button above it, which calls setup_persistent_drive instead.
    connect_btn = ui.page.locator("[data-testid='onboarding-enable-drive']")
    if connect_btn.count() == 0:
        connect_btn = ui.page.locator("button").filter(
            has_text=re.compile(r"connect.*drive|enable.*drive|drive.*bağla|drive.*bagla|setup drive|ön-belle|cache", re.I)
        )
    assert connect_btn.count() >= 1, "Expected recommended Drive Connect/Enable action in onboarding"
    connect_btn.first.click()
    time.sleep(0.25)

    assert any(c["cmd"] in ("connect_drive", "save_config", "update_config") for c in ui.ipc_calls), (
        f"Expected connect_drive or a config save IPC when accepting Drive setup; got {[c['cmd'] for c in ui.ipc_calls]}"
    )


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f2
def test_t1_f2_03_onboarding_skip_allows_full_dashboard_and_service_usage_without_drive(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F2-03: Skipping Drive setup in onboarding unblocks dashboard and allows starting services without Drive."""
    state = default_ui_dashboard_state()
    state["config"]["onboarding_dismissed"] = False
    state["config"]["use_drive_cache"] = False
    state["drive_status"] = "disabled"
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
    time.sleep(0.3)

    skip_btn = ui.page.locator("[data-testid='onboarding-skip'], [data-testid='onboarding-dismiss']").or_(
        ui.page.locator("button").filter(
            has_text=re.compile(r"skip|later|atla|sonra|continue without", re.I)
        )
    )
    assert skip_btn.count() >= 1, "Expected skippable button in onboarding"
    skip_btn.first.click()
    time.sleep(0.25)

    # Dashboard services remain interactive and usable without Drive
    assert ui.state["config"]["use_drive_cache"] is False
    start_btn = ui.page.locator("button").filter(has_text=re.compile(r"^(Start|Başlat|Baslat)$", re.I))
    assert start_btn.count() >= 1
    start_btn.first.click()
    time.sleep(0.2)
    assert any(c["cmd"] == "start_service" for c in ui.ipc_calls)


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f2
def test_t1_f2_04_onboarding_persists_dismissal_across_reload(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F2-04: Dismissing onboarding persists flag via dismiss_onboarding/update_config and stays hidden after page reload."""
    state = default_ui_dashboard_state()
    state["config"]["onboarding_dismissed"] = False
    state["config"]["use_drive_cache"] = False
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
    time.sleep(0.3)

    skip_btn = ui.page.locator("[data-testid='onboarding-skip'], [data-testid='onboarding-dismiss']").or_(
        ui.page.locator("button").filter(
            has_text=re.compile(r"skip|later|atla|sonra|dismiss|done|kapat", re.I)
        )
    )
    assert skip_btn.count() >= 1
    skip_btn.first.click()
    time.sleep(0.25)

    save_or_dismiss = [c for c in ui.ipc_calls if c["cmd"] in ("dismiss_onboarding", "save_config", "update_config")]
    assert save_or_dismiss
    assert ui.state["config"].get("onboarding_dismissed") is True

    ui.page.reload(wait_until="networkidle")
    time.sleep(0.25)
    modal = ui.page.locator("[data-testid='onboarding-setup-card'], [data-testid='onboarding-modal'], [data-testid='setup-wizard']")
    assert modal.count() == 0


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f2
def test_t1_f2_05_onboarding_detects_missing_cli_or_unauthenticated_colab_and_guides_setup(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F2-05: Missing colab CLI or unauthenticated status surfaces actionable setup instructions in onboarding."""
    state = default_ui_dashboard_state()
    state["config"]["onboarding_dismissed"] = False
    state["setup_status"] = {
        "cli_found": False,
        "cli_version": None,
        "authenticated": False,
        "drive_configured": False,
        "drive_mounted": False,
        "setup_needed": True,
    }

    ui = start_ui(initial_state=state)
    assert ui.page is not None
    time.sleep(0.3)

    assert any(c["cmd"] == "check_colab_setup" for c in ui.ipc_calls)
    card = ui.page.locator("[data-testid='onboarding-setup-card']")
    assert card.count() == 1 and card.is_visible(), "Expected visible onboarding-setup-card"
    assert card.locator("code.onboarding-code").count() >= 1, (
        "Expected CLI install command (<code class='onboarding-code'>) inside onboarding card"
    )
    card_txt = card.inner_text()
    assert re.search(r"not found|install|kurulum|missing|eksik", card_txt, re.I), (
        f"Expected missing CLI instruction inside onboarding card; got: {card_txt}"
    )
    assert re.search(r"account|hesap|linked|bağlı|bagli", card_txt, re.I), (
        f"Expected missing auth/account guidance inside onboarding card; got: {card_txt}"
    )


# ===========================================================================
# F3: Google Drive Model Weight Caching (Cold Download -> Warm Reuse) (5 tests)
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f3
def test_t1_f3_01_cold_start_populates_drive_cache_dir_and_hf_home_env_before_imports(
    tmp_path: Path,
    start_worker: Callable[..., Any],
) -> None:
    """T1-F3-01: Cold worker launch sets HF_HOME before HF imports and writes weights sentinel to Drive cache."""
    drive_cache = tmp_path / "drive_cache"
    wp = start_worker("qwen_vl", cache_dir=str(drive_cache))
    events = wp.read_ml_events()
    dl_events = [e for e in events if e["event"] == "snapshot_download"]
    assert dl_events, f"Expected snapshot_download ML event, got {events}"
    assert dl_events[0]["hf_home"] == str(drive_cache)
    assert dl_events[0]["hf_home_set"] is True
    assert dl_events[0]["cache_hit"] is False
    sentinels = list((drive_cache / "hub").rglob(".e2e_weights_complete"))
    assert len(sentinels) >= 1


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f3
def test_t1_f3_02_warm_restart_reuses_drive_cache_without_redownload(
    tmp_path: Path,
    start_worker: Callable[..., Any],
) -> None:
    """T1-F3-02: Second session pointing to same Drive cache dir achieves cache_hit=True without redownload."""
    drive_cache = tmp_path / "persistent_drive_cache"

    wp1 = start_worker("qwen_vl", cache_dir=str(drive_cache), env_overrides={"E2E_ML_LOAD_DELAY_MS": "200"})
    dl1 = [e for e in wp1.read_ml_events() if e["event"] == "snapshot_download"]
    assert dl1 and dl1[0]["cache_hit"] is False
    wp1.stop()

    t0 = time.monotonic()
    wp2 = start_worker("qwen_vl", cache_dir=str(drive_cache), env_overrides={"E2E_ML_LOAD_DELAY_MS": "200"})
    dl2 = [e for e in wp2.read_ml_events() if e["event"] == "snapshot_download"]
    assert dl2 and dl2[0]["cache_hit"] is True, f"Expected warm cache hit on second launch: {dl2}"
    assert dl2[0]["hf_home"] == str(drive_cache)
    assert time.monotonic() - t0 < 5.0


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f3
def test_t1_f3_03_flux_worker_receives_hf_home_and_cache_dir_on_drive(
    tmp_path: Path,
    start_worker: Callable[..., Any],
) -> None:
    """T1-F3-03: FLUX worker populates Drive HF_HOME on cold start and hits cache on warm restart."""
    drive_cache = tmp_path / "flux_drive_cache"
    wp1 = start_worker("flux", cache_dir=str(drive_cache))
    ev1 = [e for e in wp1.read_ml_events() if e["event"] == "snapshot_download"]
    assert ev1 and ev1[0]["hf_home"] == str(drive_cache) and ev1[0]["cache_hit"] is False
    wp1.stop()

    wp2 = start_worker("flux", cache_dir=str(drive_cache))
    ev2 = [e for e in wp2.read_ml_events() if e["event"] == "snapshot_download"]
    assert ev2 and ev2[0]["hf_home"] == str(drive_cache) and ev2[0]["cache_hit"] is True


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f3
def test_t1_f3_04_tts_worker_receives_hf_home_tts_home_and_cache_dir_on_drive(
    tmp_path: Path,
    start_worker: Callable[..., Any],
) -> None:
    """T1-F3-04: Turkish TTS worker receives HF_HOME + TTS_HOME on Drive and serves synthesis cleanly."""
    drive_cache = tmp_path / "tts_drive_cache"
    tts_home = drive_cache / "tts"
    wp = start_worker(
        "tts_tr",
        cache_dir=str(drive_cache),
        env_overrides={"TTS_HOME": str(tts_home)},
    )
    r = httpx.post(
        f"{wp.base_url}/v1/audio/speech",
        json={"model": "coqui-xtts-v2-tr", "input": "Merhaba önbellek", "response_format": "wav"},
        timeout=10.0,
    )
    assert r.status_code == 200 and r.content[:4] == b"RIFF"
    events = wp.read_ml_events()
    assert events
    assert any(e.get("hf_home") == str(drive_cache) for e in events)
    assert any(e.get("tts_home") == str(tts_home) for e in events)


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.f3
def test_t1_f3_05_backend_launch_passes_cache_dir_and_hf_home_when_drive_mounted(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-F3-05: Real Rust backend reuses pre-mounted Drive without drivemount and exports HF_HOME and --cache-dir for qwen_vl and flux."""
    start_worker("qwen_vl")
    start_worker("flux")
    cache_path = "/content/drive/MyDrive/f3-shared-cache"
    shim_bus.update({"ismount_drive": True})
    dash = start_dashboard(config_overrides={"use_drive_cache": True, "drive_cache_path": cache_path})

    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "flux"}})["result"].get("isError") is not True
    assert dash.read_resource_json("colab://status").get("drive_status") == "mounted"

    calls = shim_bus.read_logs()
    assert not any(c.get("subcmd") == "drivemount" for c in calls), (
        "Unattended MCP start must reuse pre-mounted Drive without calling drivemount"
    )
    for script in ("qwen_vl_server.py", "flux_server.py"):
        launches = find_worker_launch_calls(calls, script)
        assert launches, f"Expected launch call for {script}"
        cmd = effective_launch_command(launches[-1])
        assert f"HF_HOME='{cache_path}/hf'" in cmd, f"Missing HF_HOME export in launch command: {cmd}"
        assert f"--cache-dir '{cache_path}/hf'" in cmd, f"Missing --cache-dir arg in launch command: {cmd}"
