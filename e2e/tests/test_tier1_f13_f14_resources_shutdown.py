"""Tier 1: Feature coverage tests for F13 (Live VM System Resources) & F14 (TopBar Selectable VM Shutdown)."""

from __future__ import annotations

import os
import re
import time
from typing import Any, Callable, Dict, List

import httpx
import pytest

from harness.launcher import resolve_default_model_id
from harness.resource_helpers import (
    cancel_shutdown_dialog,
    confirm_shutdown_dialog,
    extract_vm_resources,
    find_service_card,
    find_topbar_shutdown_trigger,
    make_running_service_state,
    open_shutdown_confirmation,
)
from harness.state_bus import ShimStateBus
from harness.ui_bridge import default_ui_dashboard_state


# ===========================================================================
# F13: Live VM System Resources in UI (5 tests)
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m3b
@pytest.mark.f13
def test_t1_f13_01_workers_health_reports_live_system_resources(
    start_worker: Callable[..., Any],
) -> None:
    """T1-F13-01: All 3 workers report GPU model, VRAM used/total, System RAM used/total, Disk used/total, and CPU cores on /health."""
    env = {
        "E2E_ML_GPU_NAME": "NVIDIA L4",
        "E2E_ML_VRAM_GB": "24.0",
        "E2E_ML_VRAM_USED_GB": "8.5",
    }
    for svc in ("qwen_vl", "flux", "tts_tr"):
        wp = start_worker(svc, env_overrides=env)
        r = httpx.get(f"{wp.base_url}/health", timeout=5.0)
        assert r.status_code == 200
        res = extract_vm_resources(r.json())
        assert res["gpu_model"] and "L4" in res["gpu_model"], f"{svc} /health missing GPU model: {r.json()}"
        assert res["vram_total_mb"] == pytest.approx(24.0 * 1024.0, rel=0.05)
        assert res["vram_used_mb"] == pytest.approx(8.5 * 1024.0, rel=0.1)
        assert res["ram_used_mb"] is not None and res["ram_used_mb"] > 0
        assert res["ram_total_mb"] is not None and res["ram_total_mb"] >= res["ram_used_mb"]
        assert res["disk_used_gb"] is not None and res["disk_used_gb"] > 0
        assert res["disk_total_gb"] is not None and res["disk_total_gb"] >= res["disk_used_gb"]
        assert res["cpu_cores"] is not None and res["cpu_cores"] >= 1
        wp.stop()


@pytest.mark.tier1
@pytest.mark.m3b
@pytest.mark.f13
def test_t1_f13_02_backend_aggregates_and_exposes_vm_resources_across_status_endpoints(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F13-02: Backend exposes live VM resources for running services across /health, /v1/services/status, /openai/v1/services/status, and colab://status."""
    start_worker(
        "qwen_vl",
        env_overrides={
            "E2E_ML_GPU_NAME": "NVIDIA A100-SXM4-80GB",
            "E2E_ML_VRAM_GB": "80.0",
            "E2E_ML_VRAM_USED_GB": "22.0",
        },
    )
    dash = start_dashboard(extra_env={"COLAB_WATCHDOG_TICK_SECS": "1"})
    start_res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert start_res["result"].get("isError") is not True

    # Allow watchdog/health sync to populate resources
    deadline = time.monotonic() + 8.0
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        q_res = extract_vm_resources(st["services"]["qwen_vl"])
        if q_res.get("gpu_model") and q_res.get("vram_total_mb"):
            break
        time.sleep(0.25)

    for payload in (
        httpx.get(f"{dash.api_base}/health", timeout=5.0).json(),
        httpx.get(f"{dash.api_base}/v1/services/status", timeout=5.0).json(),
        httpx.get(f"{dash.openai_base}/services/status", timeout=5.0).json(),
        dash.read_resource_json("colab://status"),
    ):
        qwen_res = extract_vm_resources(payload["services"]["qwen_vl"])
        assert qwen_res["gpu_model"] and "A100" in qwen_res["gpu_model"], (
            f"Missing A100 GPU model in status payload: {payload['services']['qwen_vl']}"
        )
        assert qwen_res["vram_total_mb"] == pytest.approx(80.0 * 1024.0, rel=0.05)
        assert qwen_res["vram_used_mb"] == pytest.approx(22.0 * 1024.0, rel=0.15)
        assert qwen_res["ram_total_mb"] is not None and qwen_res["ram_total_mb"] > 0
        assert qwen_res["disk_total_gb"] is not None and qwen_res["disk_total_gb"] > 0
        assert qwen_res["cpu_cores"] is not None and qwen_res["cpu_cores"] >= 1

        # Sleeping services must not carry active VM telemetry
        for sleeping_sid in ("flux", "tts_tr"):
            s_res = extract_vm_resources(payload["services"][sleeping_sid])
            assert s_res["gpu_model"] is None and s_res["vram_total_mb"] is None, (
                f"Sleeping {sleeping_sid} unexpectedly retained VM resources: {payload['services'][sleeping_sid]}"
            )


@pytest.mark.tier1
@pytest.mark.m3b
@pytest.mark.f13
def test_t1_f13_03_ui_service_card_renders_gpu_vram_ram_disk_cpu_for_active_vm(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F13-03: Running ServiceCard renders GPU model, VRAM, RAM, Disk, and CPU cores; sleeping cards do not."""
    state = default_ui_dashboard_state()
    state["services"]["qwen_vl"] = make_running_service_state(
        "qwen_vl",
        gpu_name="NVIDIA A100-SXM4-80GB",
        vram_used_mb=22528.0,
        vram_total_mb=81920.0,
        ram_used_mb=16384.0,
        ram_total_mb=85504.0,
        disk_used_gb=42.5,
        disk_total_gb=235.7,
        cpu_cores=12,
    )
    ui = start_ui(initial_state=state)
    assert ui.page is not None

    qwen_txt = find_service_card(ui.page, "qwen_vl").inner_text()
    assert "A100" in qwen_txt, f"Expected GPU model in active card: {qwen_txt}"
    assert re.search(r"VRAM", qwen_txt, re.I) and re.search(
        r"22(?:\.0)?\s*(?:GB|GiB)?\s*/\s*80|22528|81920", qwen_txt, re.I
    ), f"Expected VRAM used/total in active card: {qwen_txt}"
    assert re.search(r"RAM", qwen_txt, re.I) and re.search(
        r"16(?:\.0)?\s*(?:GB|GiB)?\s*/\s*83|16384|85504", qwen_txt, re.I
    ), f"Expected RAM used/total in active card: {qwen_txt}"
    assert re.search(r"Disk|Storage|Depolama", qwen_txt, re.I) and re.search(
        r"42\.5(?:\s*(?:GB|GiB))?\s*/\s*235|42\.5|235\.7|236", qwen_txt, re.I
    ), f"Expected Disk used/total in active card: {qwen_txt}"
    assert re.search(r"CPU|vCPU|Core|Çekirdek|Cekirdek", qwen_txt, re.I) and "12" in qwen_txt, (
        f"Expected CPU cores in active card: {qwen_txt}"
    )

    flux_card = find_service_card(ui.page, "flux")
    flux_txt = flux_card.inner_text()
    assert flux_card.locator("[data-testid='service-resources-flux'], .vm-resources-box").count() == 0, (
        f"Sleeping card should not render live resource box: {flux_txt}"
    )
    # The static "GPU (24 GB) < ~34 GB VRAM" model-fit warning is advice about the selected GPU,
    # not live VM telemetry, so it is excluded from the scan.
    telemetry_txt = "\n".join(line for line in flux_txt.splitlines() if not re.search(r"<\s*~?\d+\s*GB\s+VRAM", line, re.I))
    assert not re.search(r"NVIDIA A100|VRAM|Disk|CPU|cores|çekirdek|80\.0\s*GB", telemetry_txt, re.I), (
        f"Sleeping card should not show live VM telemetry: {flux_txt}"
    )


@pytest.mark.tier1
@pytest.mark.m3b
@pytest.mark.f13
def test_t1_f13_04_multiple_running_vms_display_distinct_hardware_profiles(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
) -> None:
    """T1-F13-04: Three concurrently running VMs show distinct GPU models and VRAM capacities without cross-contamination."""
    start_worker(
        "qwen_vl",
        env_overrides={"E2E_ML_GPU_NAME": "NVIDIA A100-SXM4-80GB", "E2E_ML_VRAM_GB": "80.0", "E2E_ML_VRAM_USED_GB": "24.0"},
    )
    start_worker(
        "flux",
        env_overrides={"E2E_ML_GPU_NAME": "NVIDIA T4", "E2E_ML_VRAM_GB": "15.0", "E2E_ML_VRAM_USED_GB": "6.0"},
    )
    start_worker(
        "tts_tr",
        env_overrides={"E2E_ML_GPU_NAME": "NVIDIA L4", "E2E_ML_VRAM_GB": "24.0", "E2E_ML_VRAM_USED_GB": "4.0"},
    )
    dash = start_dashboard(extra_env={"COLAB_WATCHDOG_TICK_SECS": "1"})
    for svc in ("qwen_vl", "flux", "tts_tr"):
        res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": svc}})
        assert res["result"].get("isError") is not True

    deadline = time.monotonic() + 8.0
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        if all(extract_vm_resources(st["services"][s]).get("gpu_model") for s in ("qwen_vl", "flux", "tts_tr")):
            break
        time.sleep(0.25)

    ui = start_ui(live_dashboard=dash)
    assert ui.page is not None

    qwen_txt = find_service_card(ui.page, "qwen_vl").inner_text()
    flux_txt = find_service_card(ui.page, "flux").inner_text()
    tts_txt = find_service_card(ui.page, "tts_tr").inner_text()
    assert "A100" in qwen_txt and "80" in qwen_txt
    assert "T4" in flux_txt and "15" in flux_txt
    assert "L4" in tts_txt and "24" in tts_txt


@pytest.mark.tier1
@pytest.mark.m3b
@pytest.mark.f13
def test_t1_f13_05_stopping_vm_clears_or_hides_live_system_resources(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
) -> None:
    """T1-F13-05: Stopping a running VM clears backend resources and removes live hardware telemetry from UI."""
    start_worker(
        "qwen_vl",
        env_overrides={"E2E_ML_GPU_NAME": "NVIDIA A100-SXM4-80GB", "E2E_ML_VRAM_GB": "80.0", "E2E_ML_VRAM_USED_GB": "20.0"},
    )
    dash = start_dashboard(extra_env={"COLAB_WATCHDOG_TICK_SECS": "1"})
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})

    deadline = time.monotonic() + 8.0
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        if extract_vm_resources(st["services"]["qwen_vl"]).get("gpu_model"):
            break
        time.sleep(0.25)

    ui = start_ui(live_dashboard=dash)
    assert ui.page is not None
    assert "A100" in find_service_card(ui.page, "qwen_vl").inner_text()

    stop_btn = find_service_card(ui.page, "qwen_vl").locator("button").filter(
        has_text=re.compile(r"^(Stop|Durdur)$", re.I)
    )
    assert stop_btn.count() >= 1
    stop_btn.first.click()
    time.sleep(0.5)

    st_after = dash.read_resource_json("colab://status")
    assert st_after["services"]["qwen_vl"]["status"] == "sleeping"
    res_after = extract_vm_resources(st_after["services"]["qwen_vl"])
    assert res_after["gpu_model"] is None and res_after["vram_total_mb"] is None

    ui.emit_event("service-state-changed", st_after["services"]["qwen_vl"])
    time.sleep(0.2)
    qwen_card_after = find_service_card(ui.page, "qwen_vl")
    qwen_txt_after = qwen_card_after.inner_text()
    assert qwen_card_after.locator("[data-testid='service-resources-qwen_vl'], .vm-resources-box").count() == 0, (
        f"Stopped card should not render live resource box: {qwen_txt_after}"
    )
    assert not re.search(r"NVIDIA A100|VRAM|Disk|CPU|cores|çekirdek|80\.0\s*GB", qwen_txt_after, re.I), (
        f"Stopped card should not show live VM telemetry: {qwen_txt_after}"
    )


# ===========================================================================
# F14: TopBar Selectable VM Shutdown Control & Confirmation Popup (5 tests)
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m3b
@pytest.mark.f14
def test_t1_f14_01_standalone_kill_all_button_removed_and_zero_native_select(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F14-01: Legacy standalone Kill All button is removed from TopBar and zero native <select> elements exist."""
    for lang in ("en", "tr"):
        state = default_ui_dashboard_state()
        state["config"]["language"] = lang
        state["services"]["qwen_vl"] = make_running_service_state("qwen_vl")
        ui = start_ui(initial_state=state)
        assert ui.page is not None

        assert ui.page.locator("[data-tour='topbar-kill-all']").count() == 0, (
            "Legacy standalone [data-tour='topbar-kill-all'] button must be removed"
        )
        legacy_btn = ui.page.locator("header.topbar button").filter(
            has_text=re.compile(r"^(Kill All VMs|Tüm VM'leri Kapat)$", re.I)
        )
        assert legacy_btn.count() == 0, "Legacy standalone Kill All VMs button must be removed"

        trigger = find_topbar_shutdown_trigger(ui.page)
        assert trigger.count() == 1 and trigger.is_visible()
        trigger.click()
        time.sleep(0.15)
        assert ui.page.locator("select").count() == 0, "Custom UI must never use native <select>"
        ui.stop()


@pytest.mark.tier1
@pytest.mark.m3b
@pytest.mark.f14
def test_t1_f14_02_select_single_running_vm_shows_confirmation_and_stops_only_selected_vm(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F14-02: Selecting a single running VM shows confirmation listing only that VM and stops only it."""
    state = default_ui_dashboard_state()
    state["services"]["qwen_vl"] = make_running_service_state("qwen_vl")
    state["services"]["flux"] = make_running_service_state("flux", gpu_name="NVIDIA T4", local_port=18002)

    ui = start_ui(initial_state=state)
    assert ui.page is not None

    dlg = open_shutdown_confirmation(ui.page, ["qwen_vl"])
    dlg_txt = dlg.inner_text()
    assert re.search(r"qwen", dlg_txt, re.I), f"Confirmation popup must list selected qwen_vl: {dlg_txt}"
    assert not re.search(r"flux", dlg_txt, re.I), (
        f"Confirmation popup must NOT list unselected flux VM: {dlg_txt}"
    )

    # No stop IPC must occur before user clicks confirm
    assert not any(c["cmd"] in ("stop_service", "stop_services", "kill_all_vms") for c in ui.ipc_calls)

    confirm_shutdown_dialog(dlg)

    stop_calls = [c for c in ui.ipc_calls if c["cmd"] in ("stop_service", "stop_services")]
    assert stop_calls, f"Expected stop_service/stop_services IPC call; got {[c['cmd'] for c in ui.ipc_calls]}"
    assert not any(c["cmd"] == "kill_all_vms" for c in ui.ipc_calls), "Single-VM stop must not invoke kill_all_vms"
    assert ui.state["services"]["qwen_vl"]["status"] == "sleeping"
    assert ui.state["services"]["flux"]["status"] == "running"


@pytest.mark.tier1
@pytest.mark.m3b
@pytest.mark.f14
def test_t1_f14_03_select_all_vms_option_lists_all_running_vms_in_confirmation_and_stops_all(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F14-03: Choosing All VMs opens confirmation listing all running VMs and stops them on confirm."""
    state = default_ui_dashboard_state()
    state["services"]["qwen_vl"] = make_running_service_state("qwen_vl")
    state["services"]["flux"] = make_running_service_state("flux", gpu_name="NVIDIA T4", local_port=18002)

    ui = start_ui(initial_state=state)
    assert ui.page is not None

    dlg = open_shutdown_confirmation(ui.page, "ALL")
    dlg_txt = dlg.inner_text()
    assert re.search(r"qwen", dlg_txt, re.I) and re.search(r"flux", dlg_txt, re.I), (
        f"All-VMs confirmation popup must list both running VMs: {dlg_txt}"
    )
    assert not any(c["cmd"] in ("stop_service", "stop_services", "kill_all_vms") for c in ui.ipc_calls)

    confirm_shutdown_dialog(dlg)
    assert any(c["cmd"] in ("kill_all_vms", "stop_services", "stop_service") for c in ui.ipc_calls)
    assert ui.state["services"]["qwen_vl"]["status"] == "sleeping"
    assert ui.state["services"]["flux"]["status"] == "sleeping"


@pytest.mark.tier1
@pytest.mark.m3b
@pytest.mark.f14
def test_t1_f14_04_cancel_confirmation_popup_leaves_all_running_vms_untouched(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F14-04: Canceling the confirmation popup for single VM or All VMs emits zero stop IPC calls."""
    state = default_ui_dashboard_state()
    state["services"]["qwen_vl"] = make_running_service_state("qwen_vl")
    state["services"]["flux"] = make_running_service_state("flux", gpu_name="NVIDIA T4", local_port=18002)

    ui = start_ui(initial_state=state)
    assert ui.page is not None

    for target in (["qwen_vl"], "ALL"):
        dlg = open_shutdown_confirmation(ui.page, target)
        cancel_shutdown_dialog(dlg)
        assert not dlg.is_visible()
        assert not any(c["cmd"] in ("stop_service", "stop_services", "kill_all_vms") for c in ui.ipc_calls)
        assert ui.state["services"]["qwen_vl"]["status"] == "running"
        assert ui.state["services"]["flux"]["status"] == "running"


@pytest.mark.tier1
@pytest.mark.m3b
@pytest.mark.f14
def test_t1_f14_05_real_dashboard_selective_shutdown_terminates_only_target_session_and_tunnel(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-F14-05: Real DashboardProcess + UiBridgeSession selectively stopping flux keeps qwen_vl session, tunnel, and inference alive."""
    start_worker("qwen_vl")
    start_worker("flux")
    dash = start_dashboard()
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "flux"}})["result"].get("isError") is not True

    sessions_before = {s["name"] for s in shim_bus.read_state().get("sessions", [])}
    assert {"colabdash-qwen_vl", "colabdash-flux"}.issubset(sessions_before)

    ui = start_ui(live_dashboard=dash)
    assert ui.page is not None
    dlg = open_shutdown_confirmation(ui.page, ["flux"])
    assert re.search(r"flux", dlg.inner_text(), re.I)
    confirm_shutdown_dialog(dlg)
    time.sleep(0.5)

    sessions_after = {s["name"] for s in shim_bus.read_state().get("sessions", [])}
    assert "colabdash-qwen_vl" in sessions_after
    assert "colabdash-flux" not in sessions_after

    # Verify qwen_vl inference still works via live gateway while flux tunnel port is closed
    r_chat = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={
            "model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b"),
            "messages": [{"role": "user", "content": "Still alive after selective flux stop"}],
        },
        timeout=15.0,
    )
    assert r_chat.status_code == 200

    # Verify flux SSH tunnel process exited cleanly
    flux_port = str(dash.read_resource_json("colab://status")["services"]["flux"]["local_port"])
    ssh_flux_pids = [
        int(c["pid"])
        for c in shim_bus.read_logs()
        if c.get("tool") == "ssh" and flux_port in " ".join(c.get("argv") or [])
    ]
    assert ssh_flux_pids, f"Expected at least one SSH tunnel log entry for flux port {flux_port}"
    for pid in ssh_flux_pids:
        assert not os.path.exists(f"/proc/{pid}"), f"Stopped flux tunnel PID {pid} is still alive"
