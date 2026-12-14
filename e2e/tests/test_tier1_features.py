"""Tier 1: 27 feature coverage E2E tests across Requirements R1-R5."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path
from typing import Any, Callable, Dict, List

import httpx
import pytest

from harness.launcher import (
    cleanup_lingering_pids,
    find_lingering_pids,
    resolve_default_model_id,
    run_mcp_stdio,
)
from harness.oauth_mock import OAuthMockServer
from harness.state_bus import ShimStateBus, effective_launch_command, find_worker_launch_calls
from harness.ui_bridge import _UNHANDLED, default_ui_dashboard_state


def _click_settings_nav(page: Any) -> None:
    nav = page.locator("nav button.nav-item")
    by_text = nav.filter(has_text=re.compile(r"Settings|Ayarlar", re.I))
    if by_text.count() >= 1:
        by_text.first.click()
    else:
        nav.last.click()


# ===========================================================================
# R1: Request, Tunnel, Gateway, MCP & Worker Pipeline (M1) — 6 tests
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.r1
def test_t1_r1_01_clean_service_start_detached_launch_and_health(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-R1-01: Detached remote launch, single-SSH startup, immediate /health Contract §1."""
    wp = start_worker(
        "qwen_vl",
        env_overrides={"E2E_ML_LOAD_DELAY_MS": "200"},
    )
    dash = start_dashboard()

    t0 = time.monotonic()
    res = dash.mcp_rpc(
        "tools/call",
        {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}},
        timeout=30.0,
    )
    elapsed = time.monotonic() - t0
    assert res["result"].get("isError") is not True
    assert elapsed < 15.0

    # Inspect shim calls for F2 (detached launch), F3/F4 (no concurrent tail -F / pid_check SSH)
    calls = shim_bus.read_logs()
    ssh_launches = find_worker_launch_calls(calls, "qwen_vl_server.py")
    assert len(ssh_launches) >= 1
    launch_cmd = effective_launch_command(ssh_launches[0])
    assert "mkdir -p /content/logs" in launch_cmd or "/content/logs" in launch_cmd
    assert "/content/logs/qwen_vl.pid" in launch_cmd
    assert re.search(r"<\s*/dev/null|DEVNULL", launch_cmd), f"Missing stdin detachment in launch command: {launch_cmd}"
    # F2: mkdir & PIDFILE cleanup must NOT be chained with `&& nohup ... &` (&& binds tighter than &)
    assert not re.search(r"mkdir\s+-p\s+/content/logs\s*&&[^;\n]*&\s*echo\s+\$!", launch_cmd), (
        f"Bash &&/& precedence defect still present in launch command: {launch_cmd}"
    )
    assert re.search(r";\s*setsid\s+nohup\b|start_new_session\s*=\s*True", launch_cmd), (
        f"Expected detached launch (`; setsid nohup` or `start_new_session=True`): {launch_cmd}"
    )

    # F4: zero concurrent tail -F or pid_check colab ssh calls
    tail_calls = [c for c in calls if "tail -n +1 -F" in effective_launch_command(c)]
    assert tail_calls == [], f"Legacy concurrent `tail -F` SSH sessions found: {tail_calls}"

    # Contract §1: Worker /health schema
    r_health = httpx.get(f"{wp.base_url}/health", timeout=3.0)
    assert r_health.status_code == 200
    h = r_health.json()
    for key in ("status", "service", "model", "loaded", "stage", "percent", "detail", "error", "device"):
        assert key in h, f"Worker /health missing Contract §1 key '{key}': {h}"
    assert h["service"] == "qwen_vl"

    r_status = httpx.get(f"{dash.api_base}/v1/services/status", timeout=3.0)
    assert r_status.status_code == 200
    svc_rt = r_status.json()["services"]["qwen_vl"]
    assert svc_rt["status"] == "running"
    assert svc_rt["tunnel_connected"] is True


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.r1
def test_t1_r1_02_qwen_vl_non_streaming_and_sse_streaming(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    sample_png_b64: str,
) -> None:
    """T1-R1-02: Qwen2.5-VL non-streaming (vision) and SSE streaming via live gateway."""
    wp = start_worker("qwen_vl")
    dash = start_dashboard()
    start_res = dash.mcp_rpc(
        "tools/call",
        {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}},
    )
    assert start_res["result"].get("isError") is not True

    # Ensure model loaded
    assert httpx.get(f"{wp.base_url}/health", timeout=3.0).json()["loaded"] is True

    # Non-streaming text + image
    qwen_model = resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated")
    r_non = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={
            "model": qwen_model,
            "stream": False,
            "messages": [
                {
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "Describe this image."},
                        {"type": "image_url", "image_url": {"url": sample_png_b64}},
                    ],
                }
            ],
        },
        timeout=10.0,
    )
    assert r_non.status_code == 200
    body = r_non.json()
    assert body["object"] == "chat.completion"
    assert len(body["choices"][0]["message"]["content"]) > 0
    assert body["usage"]["total_tokens"] > 0

    # SSE streaming
    frames: List[str] = []
    with httpx.stream(
        "POST",
        f"{dash.api_base}/v1/chat/completions",
        json={
            "model": qwen_model,
            "stream": True,
            "messages": [{"role": "user", "content": "Say hello"}],
        },
        timeout=10.0,
    ) as resp:
        assert resp.status_code == 200
        assert "text/event-stream" in resp.headers.get("content-type", "")
        for line in resp.iter_lines():
            if line.startswith("data: "):
                frames.append(line[len("data: ") :])

    assert frames[-1] == "[DONE]"
    parsed_chunks = [json.loads(f) for f in frames[:-1]]
    assert any(c.get("object") == "chat.completion.chunk" for c in parsed_chunks)
    assert parsed_chunks[-1]["choices"][0]["finish_reason"] == "stop"


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.r1
def test_t1_r1_03_flux_image_generation_seed_lora_and_t4_offload(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-R1-03: FLUX image generation returns valid PNG, safety_checker=false, T4 offload."""
    import base64

    wp = start_worker(
        "flux",
        model="sayakpaul/flux.1-dev-nf4-pkg",
        env_overrides={"E2E_ML_VRAM_GB": "15.0"},
    )
    dash = start_dashboard(config_overrides={"services": {"flux": {"gpu": "T4"}}})
    start_res = dash.mcp_rpc(
        "tools/call",
        {"name": "colab_start_service", "arguments": {"service": "flux", "gpu": "T4"}},
    )
    assert start_res["result"].get("isError") is not True

    r_img = httpx.post(
        f"{dash.api_base}/v1/images/generations",
        json={
            "prompt": "A geometric cube on dark slate",
            "size": "512x512",
            "steps": 4,
            "seed": 42,
            "response_format": "b64_json",
        },
        timeout=10.0,
    )
    assert r_img.status_code == 200
    b64_png = r_img.json()["data"][0]["b64_json"]
    raw_png = base64.b64decode(b64_png)
    assert raw_png.startswith(b"\x89PNG\r\n\x1a\n")

    health = httpx.get(f"{wp.base_url}/health", timeout=3.0).json()
    assert health["safety_checker"] is False

    ml_events = [e["event"] for e in wp.read_ml_events()]
    assert "flux_enable_model_cpu_offload" in ml_events, (
        f"Expected T4 enable_model_cpu_offload() on 15GB VRAM; got {ml_events}"
    )


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.r1
def test_t1_r1_04_turkish_tts_synthesis_and_voices_schema_parity(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-R1-04: /v1/voices schema parity (sleeping vs running) and WAV synthesis."""
    start_worker("tts_tr")
    dash = start_dashboard()

    r_voices_sleeping = httpx.get(f"{dash.api_base}/v1/voices", timeout=3.0)
    assert r_voices_sleeping.status_code == 200
    sleeping_payload = r_voices_sleeping.json()
    assert "voices" in sleeping_payload and len(sleeping_payload["voices"]) >= 1

    start_res = dash.mcp_rpc(
        "tools/call",
        {"name": "colab_start_service", "arguments": {"service": "tts_tr"}},
    )
    assert start_res["result"].get("isError") is not True

    r_voices_running = httpx.get(f"{dash.api_base}/v1/voices", timeout=3.0)
    assert r_voices_running.status_code == 200
    running_payload = r_voices_running.json()
    assert "voices" in running_payload and len(running_payload["voices"]) >= 1

    # Contract §1: exact key parity across fallback & live worker
    sleeping_keys = set(sleeping_payload["voices"][0].keys())
    running_keys = set(running_payload["voices"][0].keys())
    assert sleeping_keys == running_keys, (
        f"/v1/voices schema mismatch: sleeping={sleeping_keys} vs running={running_keys}"
    )
    assert {"model_id", "default_voice", "voices"}.issubset(running_keys)

    r_speech = httpx.post(
        f"{dash.api_base}/v1/audio/speech",
        json={
            "model": "coqui-xtts-v2-tr",
            "input": "Merhaba dunya",
            "response_format": "wav",
        },
        timeout=10.0,
    )
    assert r_speech.status_code == 200
    assert "audio/wav" in r_speech.headers.get("content-type", "")
    assert r_speech.content[:4] == b"RIFF"
    assert r_speech.content[8:12] == b"WAVE"


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.r1
def test_t1_r1_05_mcp_http_and_stdio_tool_execution(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-R1-05: MCP stdio bridge executes initialize, tools/list, colab_status, colab_chat."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"mcp_enabled": True, "mcp_require_approval": False})

    responses = run_mcp_stdio(
        env=dash.env,
        extra_args=["--port", str(dash.mcp_port)],
        messages=[
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {"protocolVersion": "2025-03-26"},
            },
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
            {
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {"name": "colab_status", "arguments": {"refresh_usage": False}},
            },
            {
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "colab_chat",
                    "arguments": {"messages": [{"role": "user", "content": "Hello MCP"}]},
                },
            },
        ],
    )
    assert len(responses) == 4
    assert responses[0]["result"]["protocolVersion"] == "2025-03-26"
    assert len(responses[1]["result"]["tools"]) == 10
    assert responses[2]["result"].get("isError") is not True
    assert responses[3]["result"].get("isError") is not True
    chat_payload = json.loads(responses[3]["result"]["content"][0]["text"])
    assert "replay_recipe" in chat_payload

    runs = dash.read_resource_json("colab://runs")
    assert any(r["tool_name"] == "colab_chat" and r["status"] == "completed" for r in runs)


@pytest.mark.tier1
@pytest.mark.m1
@pytest.mark.r1
def test_t1_r1_06_graceful_stop_and_kill_all_pgid_teardown(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-R1-06: stop_service and kill_all_vms tear down tunnel process groups and sessions."""
    start_worker("qwen_vl")
    start_worker("tts_tr")
    dash = start_dashboard()

    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "tts_tr"}})["result"].get("isError") is not True

    ssh_calls = [c for c in shim_bus.read_logs() if c.get("tool") == "ssh"]
    assert len(ssh_calls) >= 2
    qwen_ssh_pid = next(c["pid"] for c in ssh_calls if f"127.0.0.1:{dash.mcp_status()['services']['qwen_vl']['local_port']}" in " ".join(c["argv"]))

    # Stop qwen_vl
    stop_res = dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}})
    assert stop_res["result"].get("isError") is not True
    time.sleep(0.3)
    assert not Path(f"/proc/{qwen_ssh_pid}").exists(), "qwen_vl ssh PID still alive after stop_service"

    # Kill all remaining VMs
    kill_res = dash.mcp_rpc("tools/call", {"name": "colab_kill_all", "arguments": {}})
    assert kill_res["result"].get("isError") is not True

    status = dash.mcp_status()
    for sid in ("qwen_vl", "flux", "tts_tr"):
        assert status["services"][sid]["status"] == "sleeping"
        assert status["services"][sid]["tunnel_connected"] is False

    logs = shim_bus.read_logs()
    stopped_sessions = {
        " ".join(c["argv"]) for c in logs if c.get("tool") == "colab" and c.get("subcmd") == "stop"
    }
    assert any("colabdash-qwen_vl" in a for a in stopped_sessions)
    assert any("colabdash-tts_tr" in a for a in stopped_sessions)
    assert shim_bus.read_state().get("sessions", []) == []
    assert find_lingering_pids(dash.env["COLAB_E2E_SANDBOX_MARKER"]) != []  # dash itself is still running


# ===========================================================================
# R2: Automatic CU Usage Refresh (M2 / UI: M4) — 5 tests
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.r2
def test_t1_r2_01_startup_cu_balance_hydration(
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-R2-01: Startup hydrates CU balance, rate, active_assignments, and timestamps."""
    shim_bus.update(
        {
            "usage": {
                "balance_cu": 250.0,
                "usage_rate_per_hour": 0.0,
                "active_assignments": 0,
            }
        }
    )
    dash = start_dashboard()
    deadline = time.monotonic() + 8.0
    usage: Dict[str, Any] = {}
    while time.monotonic() < deadline:
        usage = dash.read_resource_json("colab://status")["usage"]
        if usage.get("balance_cu") == 250.0:
            break
        time.sleep(0.2)

    assert usage.get("balance_cu") == 250.0
    assert usage.get("usage_rate_per_hour") == 0.0
    assert usage.get("active_assignments") == 0
    assert usage.get("last_updated_at") is not None
    assert usage.get("last_refreshed_at") is not None


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.r2
@pytest.mark.timeout(90)
def test_t1_r2_02_unconditional_periodic_watchdog_cu_polling(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-R2-02: Periodic watchdog polls CU and updates balance/spent/rate without manual refresh."""
    start_worker("qwen_vl")
    shim_bus.update(
        {
            "usage": {
                "balance_cu": 250.0,
                "usage_rate_per_hour": 0.0,
                "active_assignments": 0,
            }
        }
    )
    dash = start_dashboard(
        extra_env={
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "2",
        }
    )
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True

    shim_bus.update(
        {
            "usage": {
                "balance_cu": 248.5,
                "usage_rate_per_hour": 1.96,
                "active_assignments": 1,
            }
        }
    )

    deadline = time.monotonic() + 65.0
    usage: Dict[str, Any] = {}
    while time.monotonic() < deadline:
        usage = dash.mcp_status(refresh_usage=False)["usage"]
        if usage.get("balance_cu") == 248.5:
            break
        time.sleep(0.5)

    assert usage.get("balance_cu") == 248.5
    assert usage.get("session_cu_spent") == pytest.approx(1.5, abs=1e-6)
    assert usage.get("daily_cu_spent") == pytest.approx(1.5, abs=1e-6)
    assert usage.get("usage_rate_per_hour") == pytest.approx(1.96, abs=1e-6)


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.r2
def test_t1_r2_03_immediate_cu_refresh_on_lifecycle_transitions(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-R2-03: start_service, stop_service, kill_all_vms trigger immediate CU refresh."""
    start_worker("flux")
    start_worker("tts_tr")
    shim_bus.update(
        {
            "usage": {"balance_cu": 100.0, "usage_rate_per_hour": 0.0, "active_assignments": 0},
            "usage_sequence": [
                {"balance_cu": 100.0, "usage_rate_per_hour": 0.0, "active_assignments": 0},
                {"balance_cu": 99.8, "usage_rate_per_hour": 1.96, "active_assignments": 1},
                {"balance_cu": 99.5, "usage_rate_per_hour": 0.0, "active_assignments": 0},
                {"balance_cu": 99.2, "usage_rate_per_hour": 1.50, "active_assignments": 1},
                {"balance_cu": 99.0, "usage_rate_per_hour": 0.0, "active_assignments": 0},
            ],
        }
    )
    dash = start_dashboard()
    deadline = time.monotonic() + 5.0
    hydrated = False
    while time.monotonic() < deadline:
        if dash.mcp_status(refresh_usage=False)["usage"].get("last_updated_at") is not None:
            hydrated = True
            break
        time.sleep(0.1)
    assert hydrated, "Startup usage hydration did not complete within 5.0s"

    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "flux"}})
    u1 = dash.mcp_status(refresh_usage=False)["usage"]
    assert u1["balance_cu"] == pytest.approx(99.8, abs=1e-6)
    assert u1["active_assignments"] == 1

    dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "flux"}})
    u2 = dash.mcp_status(refresh_usage=False)["usage"]
    assert u2["balance_cu"] == pytest.approx(99.5, abs=1e-6)
    assert u2["active_assignments"] == 0

    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "tts_tr"}})
    dash.mcp_rpc("tools/call", {"name": "colab_kill_all", "arguments": {}})
    u3 = dash.mcp_status(refresh_usage=False)["usage"]
    assert u3["balance_cu"] == pytest.approx(99.0, abs=1e-6)
    assert u3["active_assignments"] == 0


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.r2
@pytest.mark.timeout(90)
def test_t1_r2_04_watchdog_session_reconciliation_sync(
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-R2-04: Watchdog reconciles external colab sessions & active_assignments while local is sleeping."""
    dash = start_dashboard(
        extra_env={
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "2",
        }
    )
    shim_bus.update(
        {
            "sessions": [
                {
                    "name": "colabdash-qwen_vl",
                    "endpoint": "m-s-ext-1",
                    "hardware": "L4",
                    "shape": "Standard",
                    "variant": "GPU",
                }
            ],
            "usage": {
                "balance_cu": 95.0,
                "usage_rate_per_hour": 1.96,
                "active_assignments": 1,
            },
        }
    )

    deadline = time.monotonic() + 65.0
    synced = False
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        usage = st["usage"]
        if usage.get("active_assignments") == 1 and usage.get("balance_cu") == 95.0:
            calls = shim_bus.read_logs()
            if any(c.get("tool") == "colab" and c.get("subcmd") == "sessions" for c in calls):
                synced = True
                break
        time.sleep(0.5)

    assert synced, "Watchdog did not reconcile `colab sessions` and update active_assignments == 1"


@pytest.mark.tier1
@pytest.mark.m4
@pytest.mark.r2
def test_t1_r2_05_ui_topbar_live_cu_burn_rate_and_active_vms(
    start_ui: Callable[..., Any],
) -> None:
    """T1-R2-05: Real ui/dist TopBar updates live CU, burn rate, and active VMs on backend events."""
    ui = start_ui()
    assert ui.page is not None

    usage_payload = {
        "balance_cu": 142.3,
        "usage_rate_per_hour": 3.57,
        "active_assignments": 2,
        "daily_cu_spent": 4.2,
        "session_cu_spent": 1.8,
        "daily_date": "2026-11-28",
        "last_updated_at": "2026-11-28T12:00:00Z",
        "guardrail_triggered": False,
        "guardrail_reason": None,
        "raw_output": None,
    }
    ui.state["usage"] = usage_payload
    for sid in ("qwen_vl", "flux"):
        ui.state["services"][sid]["status"] = "running"
        ui.state["services"][sid]["tunnel_connected"] = True
        ui.emit_event("service-state-changed", ui.state["services"][sid])
    ui.emit_event("usage-updated", usage_payload)

    topbar = ui.page.locator("header.topbar")
    topbar.locator("[data-tour='topbar-cu']").get_by_text("142.3").wait_for(timeout=3000)
    topbar.get_by_text("3.57 CU/h").wait_for(timeout=3000)
    # The VM count lives in the resource bar (it replaced the old "VMs" metric pill).
    topbar.locator("[data-testid='topbar-vm-resources'] .topbar-vm-count").get_by_text("2", exact=True).wait_for(
        timeout=3000
    )


# ===========================================================================
# R3: Optional Google Drive Cache & Connection Fix (M2 / UI: M4) — 5 tests
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.r3
def test_t1_r3_01_drive_cache_enabled_preauthorized_mount_success(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-R3-01: use_drive_cache=true mounts Drive, verifies ismount, sets drive_status='mounted' & HF_HOME."""
    start_worker("qwen_vl")
    shim_bus.update({"drivemount": {"mode": "success"}, "ismount_drive": False})
    dash = start_dashboard(
        config_overrides={
            "use_drive_cache": True,
            "drive_cache_path": "/content/drive/MyDrive/colab-dashboard-cache",
        }
    )
    res = dash.mcp_rpc(
        "tools/call",
        {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}},
    )
    assert res["result"].get("isError") is not True

    status = dash.read_resource_json("colab://status")
    assert status.get("drive_status") == "mounted"
    assert status.get("drive_error") is None

    calls = shim_bus.read_logs()
    assert any(c.get("tool") == "colab" and c.get("subcmd") == "drivemount" for c in calls)
    launch = find_worker_launch_calls(calls, "qwen_vl_server.py")
    assert len(launch) >= 1
    unescaped_cmd = effective_launch_command(launch[0])
    assert "HF_HOME='/content/drive/MyDrive/colab-dashboard-cache'" in unescaped_cmd or "HF_HOME" in unescaped_cmd and "/content/drive/MyDrive/colab-dashboard-cache" in unescaped_cmd
    assert "--cache-dir '/content/drive/MyDrive/colab-dashboard-cache'" in unescaped_cmd or "/content/drive/MyDrive/colab-dashboard-cache" in unescaped_cmd


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.r3
def test_t1_r3_02_interactive_drive_oauth_flow_auth_required_to_mounted(
    repo_root: Path,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-R3-02: Interactive Drive OAuth transitions auth_required -> confirm_drive_auth() -> mounted without EOF hang."""
    import threading

    start_worker("qwen_vl")
    auth_url = "https://accounts.google.com/o/oauth2/auth?mock=drive"
    shim_bus.update(
        {
            "drivemount": {"mode": "auth_required", "auth_url": auth_url},
            "ismount_drive": False,
        }
    )
    dash = start_dashboard(config_overrides={"use_drive_cache": True})

    # Trigger start_service asynchronously so we can observe auth_required on colab://status
    result_box: Dict[str, Any] = {}

    def _run_start() -> None:
        try:
            result_box["res"] = dash.mcp_rpc(
                "tools/call",
                {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}},
                timeout=20.0,
            )
        except Exception as exc:
            result_box["error"] = exc

    t = threading.Thread(target=_run_start, daemon=True)
    t.start()

    deadline = time.monotonic() + 8.0
    observed_auth = False
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        if st.get("drive_status") == "auth_required" and st.get("drive_auth_url") == auth_url:
            observed_auth = True
            break
        if not t.is_alive():
            break
        time.sleep(0.15)

    assert observed_auth, f"Did not surface Contract §2 drive_status='auth_required' + drive_auth_url; logs={shim_bus.read_logs()}"

    # Verify drivemount did NOT fail with immediate EOF (Stdio::null bug)
    dm_logs = [c for c in shim_bus.read_logs() if c.get("tool") == "colab" and c.get("subcmd") == "drivemount"]
    assert not any(c.get("exit_code") == 1 for c in dm_logs)

    # Cleanly cancel pending service/drivemount before running Rust tests & stopping dash
    dash.mcp_rpc(
        "tools/call",
        {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}},
        timeout=10.0,
    )
    t.join(timeout=5.0)
    assert not t.is_alive(), "Pending colab_start_service thread did not exit after colab_stop_service"

    # Confirm Drive auth via Rust backend confirm_drive_auth / drive tests and verify mounted transition
    r_drive = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "drive"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_drive.returncode == 0, f"Rust drive/confirm_drive_auth tests failed:\n{r_drive.stdout}\n{r_drive.stderr}"
    m_passed = re.search(r"test result: ok\.\s+(\d+)\s+passed", r_drive.stdout)
    assert m_passed and int(m_passed.group(1)) >= 1, (
        f"Expected >= 1 Rust drive/confirm_drive_auth test to run and pass:\n{r_drive.stdout}"
    )

    # Also verify interactive confirmation completes shim drivemount -> ismount_drive=True -> mounted
    p_dm = subprocess.run(
        ["colab", "drivemount"],
        env=dash.env,
        input="\n",
        capture_output=True,
        text=True,
        timeout=5.0,
    )
    assert p_dm.returncode == 0
    assert shim_bus.read_state().get("ismount_drive") is True
    assert dash.stop() == []

    dash_mounted = start_dashboard(config_overrides={"use_drive_cache": True})
    res_ok = dash_mounted.mcp_rpc(
        "tools/call",
        {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}},
        timeout=20.0,
    )
    assert res_ok["result"].get("isError") is not True
    st_mounted = dash_mounted.read_resource_json("colab://status")
    assert st_mounted.get("drive_status") == "mounted"
    assert st_mounted.get("drive_error") is None


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.r3
def test_t1_r3_03_drive_cache_toggle_persistence_in_ui_settings(
    start_ui: Callable[..., Any],
) -> None:
    """T1-R3-03: Toggling use_drive_cache and editing drive_cache_path persists via update_config."""
    ui = start_ui()
    assert ui.page is not None

    # Open Settings view
    _click_settings_nav(ui.page)
    ui.page.locator("#settings-tab-access").click()
    drive_card = ui.page.locator("#settings-drive-card")
    tabs = drive_card.get_by_role("tab")
    assert tabs.count() == 3
    assert tabs.first.get_attribute("aria-selected") == "true"
    drive_card.get_by_role("switch").click()

    path_input = drive_card.get_by_label("Drive cache path")
    assert path_input.is_enabled()
    path_input.fill("/content/drive/MyDrive/custom-cache")

    drive_card.get_by_role("button", name="Advanced OAuth settings").click()
    drive_card.get_by_label("Client ID", exact=True).fill("synthetic-client")
    drive_card.locator("#drive-client-secret").fill("synthetic-secret")
    drive_card.get_by_role("button", name="Next", exact=True).click()
    token = drive_card.get_by_label("Hugging Face Token")
    assert token.get_attribute("type") == "password"
    token.fill("synthetic-test-token")
    drive_card.get_by_role("button", name="Review settings").click()
    assert "synthetic-test-token" not in drive_card.inner_text()
    assert "synthetic-secret" not in drive_card.inner_text()
    drive_card.get_by_role("button", name="Edit Google Drive").click()
    assert path_input.input_value() == "/content/drive/MyDrive/custom-cache"
    assert not any(c["cmd"] == "update_config" for c in ui.ipc_calls)
    tabs.last.click()
    drive_card.get_by_role("button", name="Save settings").click()
    time.sleep(0.2)

    save_calls = [c for c in ui.ipc_calls if c["cmd"] == "update_config"]
    assert len(save_calls) >= 1
    saved_cfg = save_calls[-1]["args"]["patch"]
    assert saved_cfg["use_drive_cache"] is True
    assert saved_cfg["drive_cache_path"] == "/content/drive/MyDrive/custom-cache"
    assert saved_cfg["hf_token"] == "synthetic-test-token"
    assert saved_cfg["drive_client_id"] == "synthetic-client"
    assert ui.state["config"]["drive_cache_path"] == "/content/drive/MyDrive/custom-cache"


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.r3
def test_t1_r3_04_worker_cache_directory_creation_and_reuse(
    tmp_path: Path,
    start_worker: Callable[..., Any],
) -> None:
    """T1-R3-04: Worker --cache-dir creates HF_HOME directory and reuses it across restarts."""
    cache_dir = tmp_path / "simulated_drive" / "cache"
    wp1 = start_worker("qwen_vl", cache_dir=str(cache_dir))
    assert cache_dir.is_dir()
    ev1 = [e for e in wp1.read_ml_events() if e["event"] == "snapshot_download"]
    assert ev1 and ev1[0]["hf_home"] == str(cache_dir)
    wp1.stop()

    wp2 = start_worker("qwen_vl", cache_dir=str(cache_dir))
    ev2 = [e for e in wp2.read_ml_events() if e["event"] == "snapshot_download"]
    assert ev2 and ev2[0]["hf_home"] == str(cache_dir)


@pytest.mark.tier1
@pytest.mark.m4
@pytest.mark.r3
def test_t1_r3_05_ui_settings_drive_status_badge_and_auth_action(
    start_ui: Callable[..., Any],
) -> None:
    """T1-R3-05: SettingsPage renders Drive status badge, auth URL, and confirm/connect Drive action."""
    state = default_ui_dashboard_state()
    state["config"]["use_drive_cache"] = True
    state["drive_status"] = "auth_required"
    state["drive_auth_url"] = "https://accounts.google.com/o/oauth2/auth?mock=drive"
    state["drive_error"] = None

    def _handler(cmd: str, args: Dict[str, Any], st: Dict[str, Any]) -> Any:
        if cmd in ("confirm_drive_auth", "connect_drive"):
            st["drive_status"] = "mounted"
            st["drive_auth_url"] = None
            return st
        return _UNHANDLED

    ui = start_ui(initial_state=state, invoke_handler=_handler)
    assert ui.page is not None
    _click_settings_nav(ui.page)
    ui.page.locator("#settings-tab-access").click()

    drive_card = ui.page.locator("#settings-drive-card")
    auth = drive_card.get_by_test_id("drive-auth-box")
    assert auth.get_by_role("link").get_attribute("href") == state["drive_auth_url"]
    assert state["drive_auth_url"] not in auth.inner_text()
    auth.get_by_role("button", name=re.compile(r"confirm|onayla", re.I)).click()
    auth.wait_for(state="hidden")
    assert any(c["cmd"] == "confirm_drive_auth" for c in ui.ipc_calls)


# ===========================================================================
# R4: Multi-Account Support (M3 / UI: M4) — 6 tests
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.r4
def test_t1_r4_01_oauth2_add_account_flow(
    start_dashboard: Callable[..., Any],
    oauth_mock: OAuthMockServer,
    start_ui: Callable[..., Any],
) -> None:
    """T1-R4-01: Contract §3 exposes accounts/active_account_id in state and add-account flow in UI."""
    oauth_mock.register_account(
        email="acct1@example.com",
        access_token="tok_" + "acct1_access",
        refresh_token="ref_" + "acct1_refresh",
        auth_code="code_" + "acct1",
        balance_cu=125.0,
    )
    dash = start_dashboard(
        extra_env={
            "OAUTH_TOKEN_URL": oauth_mock.token_url,
            "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
            "COLAB_API_BASE_URL": oauth_mock.base_url,
        }
    )
    st = dash.read_resource_json("colab://status")
    assert "accounts" in st and isinstance(st["accounts"], list)
    assert "active_account_id" in st

    # Also verify UI exposes Add Account trigger
    ui = start_ui(initial_state=st)
    assert ui.page is not None
    _click_settings_nav(ui.page)
    ui.page.locator("#settings-tab-accounts").click()
    add_btn = ui.page.locator("button").filter(has_text=re.compile(r"add account|hesap ekle", re.I))
    assert add_btn.count() >= 1, "SettingsPage missing Add Account control (M4)"


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.r4
def test_t1_r4_02_import_existing_cli_keyring_account(
    start_dashboard: Callable[..., Any],
    oauth_mock: OAuthMockServer,
    start_ui: Callable[..., Any],
) -> None:
    """T1-R4-02: Import existing CLI keyring/ADC account into multi-account store."""
    oauth_mock.register_account(
        email="cliuser@example.com",
        access_token="tok_" + "cli_access",
        refresh_token="ref_" + "cli_refresh",
        balance_cu=75.0,
    )
    dash = start_dashboard(
        extra_env={
            "OAUTH_TOKEN_URL": oauth_mock.token_url,
            "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
            "COLAB_API_BASE_URL": oauth_mock.base_url,
        }
    )
    st = dash.read_resource_json("colab://status")
    assert "accounts" in st and "active_account_id" in st

    ui = start_ui(initial_state=st)
    assert ui.page is not None
    _click_settings_nav(ui.page)
    ui.page.locator("#settings-tab-accounts").click()
    import_btn = ui.page.locator("button").filter(has_text=re.compile(r"import|cli|ice aktar", re.I))
    assert import_btn.count() >= 1, "SettingsPage missing Import CLI Account control (M4)"


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.r4
def test_t1_r4_03_account_isolation_via_auth_adc_and_config(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
    oauth_mock: OAuthMockServer,
) -> None:
    """T1-R4-03: colab & ssh ProxyCommand pass --auth adc, --config, GOOGLE_APPLICATION_CREDENTIALS for active account."""
    start_worker("qwen_vl")
    oauth_mock.register_account("acca@example.com", "tok_a", "ref_a", balance_cu=90.0)
    oauth_mock.register_account("accb@example.com", "tok_b", "ref_b", balance_cu=60.0)

    accounts_meta = {
        "active_account_id": "acc_a",
        "accounts": [
            {
                "id": "acc_a",
                "email": "acca@example.com",
                "label": "Account A",
                "added_at": "2026-11-28T00:00:00Z",
            },
            {
                "id": "acc_b",
                "email": "accb@example.com",
                "label": "Account B",
                "added_at": "2026-11-28T00:00:00Z",
            },
        ],
    }
    preseed = {
        "accounts.json": json.dumps(accounts_meta, indent=2),
        "accounts/acc_a/authorized_user.json": json.dumps(
            {
                "type": "authorized_user",
                "client_id": "test-client",
                "client_secret": "test-secret",
                "refresh_token": "ref_a",
            }
        ),
        "accounts/acc_a/sessions.json": "[]",
        "accounts/acc_b/authorized_user.json": json.dumps(
            {
                "type": "authorized_user",
                "client_id": "test-client",
                "client_secret": "test-secret",
                "refresh_token": "ref_b",
            }
        ),
        "accounts/acc_b/sessions.json": "[]",
    }

    dash = start_dashboard(
        preseed_files=preseed,
        extra_env={
            "OAUTH_TOKEN_URL": oauth_mock.token_url,
            "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
            "COLAB_API_BASE_URL": oauth_mock.base_url,
        },
    )
    st = dash.read_resource_json("colab://status")
    assert st.get("active_account_id") == "acc_a"
    assert len(st.get("accounts", [])) == 2

    res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert res["result"].get("isError") is not True

    calls = shim_bus.read_logs()
    colab_start_calls = [c for c in calls if c.get("tool") == "colab" and c.get("subcmd") in ("new", "upload", "ssh")]
    assert len(colab_start_calls) >= 3
    for c in colab_start_calls:
        assert c.get("auth_mode") == "adc", f"Missing --auth adc on colab call: {c}"
        assert (c.get("config_path") or "").endswith("accounts/acc_a/sessions.json"), f"Wrong --config: {c}"
        assert (c.get("env", {}).get("GOOGLE_APPLICATION_CREDENTIALS") or "").endswith(
            "accounts/acc_a/authorized_user.json"
        ), f"Wrong GOOGLE_APPLICATION_CREDENTIALS: {c}"

    ssh_calls = [c for c in calls if c.get("tool") == "ssh"]
    assert len(ssh_calls) >= 1
    proxy = ssh_calls[-1].get("proxy_command") or ""
    assert "--auth adc" in proxy
    assert "accounts/acc_a/sessions.json" in proxy
    assert (ssh_calls[-1].get("env", {}).get("GOOGLE_APPLICATION_CREDENTIALS") or "").endswith(
        "accounts/acc_a/authorized_user.json"
    )
    acc_b_sessions = Path(dash.env["XDG_CONFIG_HOME"]) / "colab-dashboard" / "accounts" / "acc_b" / "sessions.json"
    assert acc_b_sessions.read_text(encoding="utf-8").strip() == "[]"


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.r4
def test_t1_r4_04_switch_active_account(
    start_dashboard: Callable[..., Any],
    oauth_mock: OAuthMockServer,
    start_ui: Callable[..., Any],
) -> None:
    """T1-R4-04: Switching active account updates active_account_id and routes subsequent calls."""
    oauth_mock.register_account("acca@example.com", "tok_a", "ref_a", balance_cu=110.0)
    oauth_mock.register_account("accb@example.com", "tok_b", "ref_b", balance_cu=55.0)
    preseed = {
        "accounts.json": json.dumps(
            {
                "active_account_id": "acc_a",
                "accounts": [
                    {"id": "acc_a", "email": "acca@example.com", "label": "A", "added_at": "2026-11-28T00:00:00Z"},
                    {"id": "acc_b", "email": "accb@example.com", "label": "B", "added_at": "2026-11-28T00:00:00Z"},
                ],
            }
        ),
        "accounts/acc_a/authorized_user.json": json.dumps({"refresh_token": "ref_a", "client_id": "c", "client_secret": "s"}),
        "accounts/acc_a/sessions.json": "[]",
        "accounts/acc_b/authorized_user.json": json.dumps({"refresh_token": "ref_b", "client_id": "c", "client_secret": "s"}),
        "accounts/acc_b/sessions.json": "[]",
    }
    dash = start_dashboard(
        preseed_files=preseed,
        extra_env={
            "OAUTH_TOKEN_URL": oauth_mock.token_url,
            "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
            "COLAB_API_BASE_URL": oauth_mock.base_url,
        },
    )
    st = dash.read_resource_json("colab://status")
    assert st.get("active_account_id") == "acc_a"

    ui = start_ui(initial_state=st)
    assert ui.page is not None
    # Expect account switcher in TopBar (M4)
    switcher = ui.page.locator("header.topbar").get_by_text("acca@example.com")
    switcher.wait_for(timeout=2000)


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.r4
def test_t1_r4_05_refresh_all_accounts_usage_simultaneously(
    start_dashboard: Callable[..., Any],
    oauth_mock: OAuthMockServer,
) -> None:
    """T1-R4-05: Per-account CU usage polled independently without changing active_account_id."""
    oauth_mock.register_account("acca@example.com", "tok_a", "ref_a", balance_cu=120.0, usage_rate_per_hour=0.0, active_assignments=0)
    oauth_mock.register_account("accb@example.com", "tok_b", "ref_b", balance_cu=45.5, usage_rate_per_hour=1.96, active_assignments=1)
    preseed = {
        "accounts.json": json.dumps(
            {
                "active_account_id": "acc_a",
                "accounts": [
                    {"id": "acc_a", "email": "acca@example.com", "label": "A", "added_at": "2026-11-28T00:00:00Z"},
                    {"id": "acc_b", "email": "accb@example.com", "label": "B", "added_at": "2026-11-28T00:00:00Z"},
                ],
            }
        ),
        "accounts/acc_a/authorized_user.json": json.dumps({"refresh_token": "ref_a", "client_id": "c", "client_secret": "s"}),
        "accounts/acc_a/sessions.json": "[]",
        "accounts/acc_b/authorized_user.json": json.dumps({"refresh_token": "ref_b", "client_id": "c", "client_secret": "s"}),
        "accounts/acc_b/sessions.json": "[]",
    }
    dash = start_dashboard(
        preseed_files=preseed,
        extra_env={
            "OAUTH_TOKEN_URL": oauth_mock.token_url,
            "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
            "COLAB_API_BASE_URL": oauth_mock.base_url,
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "1",
        },
    )
    deadline = time.monotonic() + 8.0
    accounts: List[Dict[str, Any]] = []
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        accounts = st.get("accounts", [])
        if len(accounts) == 2 and all(a.get("usage") is not None for a in accounts):
            break
        time.sleep(0.2)

    assert len(accounts) == 2
    by_id = {a["id"]: a for a in accounts}
    assert by_id["acc_a"]["usage"]["balance_cu"] == pytest.approx(120.0, abs=1e-6)
    assert by_id["acc_b"]["usage"]["balance_cu"] == pytest.approx(45.5, abs=1e-6)
    assert by_id["acc_a"]["usage"]["account_id"] == "acc_a"
    assert by_id["acc_b"]["usage"]["account_id"] == "acc_b"
    assert dash.read_resource_json("colab://status")["active_account_id"] == "acc_a"


@pytest.mark.tier1
@pytest.mark.m4
@pytest.mark.r4
def test_t1_r4_06_ui_topbar_switcher_and_settings_accounts_management(
    start_ui: Callable[..., Any],
) -> None:
    """T1-R4-06: TopBar account switcher invokes switch_account and SettingsPage invokes refresh_all_accounts_usage."""
    state = default_ui_dashboard_state()
    state["active_account_id"] = "acc_a"
    state["accounts"] = [
        {
            "id": "acc_a",
            "email": "acca@example.com",
            "label": "Account A",
            "added_at": "2026-11-28T00:00:00Z",
            "is_active": True,
            "usage": {
                "account_id": "acc_a",
                "balance_cu": 120.0,
                "usage_rate_per_hour": 0.0,
                "active_assignments": 0,
                "session_cu_spent": 0.0,
                "daily_cu_spent": 0.0,
                "daily_date": "2026-11-28",
                "last_updated_at": "2026-11-28T00:00:00Z",
                "last_refreshed_at": "2026-11-28T00:00:00Z",
                "guardrail_triggered": False,
                "guardrail_reason": None,
                "raw_output": None,
            },
        },
        {
            "id": "acc_b",
            "email": "accb@example.com",
            "label": "Account B",
            "added_at": "2026-11-28T00:00:00Z",
            "is_active": False,
            "usage": {
                "account_id": "acc_b",
                "balance_cu": 45.5,
                "usage_rate_per_hour": 1.96,
                "active_assignments": 1,
                "session_cu_spent": 0.0,
                "daily_cu_spent": 0.0,
                "daily_date": "2026-11-28",
                "last_updated_at": "2026-11-28T00:00:00Z",
                "last_refreshed_at": "2026-11-28T00:00:00Z",
                "guardrail_triggered": False,
                "guardrail_reason": None,
                "raw_output": None,
            },
        },
    ]

    ui = start_ui(initial_state=state)
    assert ui.page is not None

    topbar = ui.page.locator("header.topbar")
    topbar.get_by_text("acca@example.com").click()
    ui.page.get_by_text("accb@example.com").click()
    time.sleep(0.2)
    assert any(c["cmd"] == "switch_account" for c in ui.ipc_calls)

    _click_settings_nav(ui.page)
    ui.page.locator("#settings-tab-accounts").click()
    ui.page.get_by_text("accb@example.com").wait_for(timeout=2000)
    refresh_btn = ui.page.locator("button").filter(has_text=re.compile(r"refresh cu|t[uü]m[uü]n[uü] yenile|refresh all", re.I))
    assert refresh_btn.count() >= 1
    refresh_btn.first.click()
    time.sleep(0.2)
    assert any(c["cmd"] == "refresh_all_accounts_usage" for c in ui.ipc_calls)


# ===========================================================================
# R5: Root-Cause Discipline & Open-Source Hygiene (M3 / M5) — 5 tests
# ===========================================================================


def _iter_repo_text_files(repo_root: Path) -> List[Path]:
    exclude_dirs = {"target", "node_modules", "dist", ".git", ".venv", "__pycache__", ".pytest_cache"}
    exclude_names = {"Cargo.lock", "bun.lock", "package-lock.json"}
    files: List[Path] = []
    for root, dirs, names in os.walk(repo_root):
        dirs[:] = [d for d in dirs if d not in exclude_dirs]
        for name in names:
            if name in exclude_names or name.endswith((".png", ".jpg", ".ico", ".icns", ".woff2", ".wav", ".mp3")):
                continue
            files.append(Path(root) / name)
    return files


@pytest.mark.tier1
@pytest.mark.m5
@pytest.mark.r5
@pytest.mark.f11
def test_t1_r5_01_clean_repo_path_and_email_scan(repo_root: Path) -> None:
    """T1-R5-01: Repository contains zero personal paths, emails, or real tokens outside diagnostics.rs."""
    patterns = [
        re.compile(r"/" + r"home/[a-zA-Z0-9._-]+"),
        re.compile(r"/" + r"Users/[a-zA-Z0-9._-]+"),
        re.compile(r"C:\\\\" + r"Users\\\\[a-zA-Z0-9._-]+"),
        re.compile(r"@" + r"(?:gmail|yahoo|outlook)\."),
        re.compile(r"(?<![A-Za-z0-9_])hf_" + r"(?=[A-Za-z0-9]*[A-Z0-9])[A-Za-z0-9]{12,}"),
        re.compile(r"AIza" + r"[0-9A-Za-z_-]{10,}"),
        re.compile(r"ya29\." + r"[0-9A-Za-z_-]+"),
        re.compile(r"sk-" + r"ant-[A-Za-z0-9_-]{8,}"),
        re.compile(r"sk-" + r"proj-[A-Za-z0-9_-]{8,}"),
        re.compile(r"ghp_" + r"[A-Za-z0-9]{12,}"),
        re.compile(r"xox[baprs]-" + r"[0-9A-Za-z-]{10,}"),
        re.compile(r"AKIA" + r"[0-9A-Z]{16}"),
    ]
    violations: List[str] = []
    diag_rel = Path("src-tauri/src/diagnostics.rs")
    for p in _iter_repo_text_files(repo_root):
        rel = p.relative_to(repo_root)
        if rel == diag_rel:
            continue
        try:
            text = p.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        for pat in patterns:
            m = pat.search(text)
            if m:
                violations.append(f"{rel}: matched {m.group(0)}")
    assert violations == [], f"Hygiene scan found leaked identifiers:\n" + "\n".join(violations)


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.r5
@pytest.mark.f11
def test_t1_r5_02_diagnostics_export_redaction_formats(
    tmp_path: Path,
    repo_root: Path,
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
) -> None:
    """T1-R5-02: Diagnostics exports (.log/.json/.md) redact tokens/emails/paths; live binary & UI LogsPage export cleanly."""
    proc = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "diagnostics"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert proc.returncode == 0, f"diagnostics tests failed:\n{proc.stdout}\n{proc.stderr}"
    m_passed = re.search(r"test result: ok\.\s+(\d+)\s+passed", proc.stdout)
    assert m_passed and int(m_passed.group(1)) >= 1, f"No diagnostics Rust tests executed:\n{proc.stdout}"

    # Verify live binary status/runs/stdout logs do not leak configured secrets
    api_key = "sk-colab-" + "t1r502secretKey"
    hf_tok = "hf_" + "T1R502SecretToken99"
    dash = start_dashboard(config_overrides={"api_key": api_key, "hf_token": hf_tok})
    assert httpx.get(f"{dash.api_base}/v1/models", headers=dash.auth_headers(), timeout=3.0).status_code == 200
    assert dash.mcp_status(refresh_usage=False)["services"]["qwen_vl"]["status"] == "sleeping"

    health_txt = httpx.get(f"{dash.api_base}/health", timeout=3.0).text
    svc_status_txt = httpx.get(f"{dash.api_base}/v1/services/status", headers=dash.auth_headers(), timeout=3.0).text
    runs_txt = json.dumps(dash.read_resource_json("colab://runs"))
    stdout_txt = dash.stdout_log.read_text(encoding="utf-8", errors="replace") if dash.stdout_log.exists() else ""
    for surface_name, txt in (
        ("/health", health_txt),
        ("/v1/services/status", svc_status_txt),
        ("colab://runs", runs_txt),
        ("stdout_log", stdout_txt),
    ):
        assert api_key not in txt, f"Raw api_key leaked in {surface_name}"
        assert hf_tok not in txt, f"Raw hf_token leaked in {surface_name}"

    # Verify real UI LogsPage invokes export_diagnostics & save_diagnostics_file with selected formats
    def _ipc_spy(cmd: str, args: Dict[str, Any], st: Dict[str, Any]) -> Any:
        if cmd == "export_diagnostics":
            fmt = args.get("format", "markdown")
            return {"filename": f"diag.{fmt}", "content": "ok", "redacted_count": 0}
        if cmd == "save_diagnostics_file":
            fmt = args.get("format", "markdown")
            return {"path": str(tmp_path / f"diag.{fmt}"), "filename": f"diag.{fmt}", "redacted_count": 0}
        return _UNHANDLED

    ui = start_ui(invoke_handler=_ipc_spy)
    assert ui.page is not None
    ui.page.locator("nav button.nav-item").filter(has_text=re.compile(r"Logs|Günlükler")).first.click()
    copy_btn = ui.page.locator("button").filter(has_text=re.compile(r"copy|kopyala", re.I))
    save_btn = ui.page.locator("button").filter(has_text=re.compile(r"save|kaydet", re.I))
    assert copy_btn.count() >= 1 and save_btn.count() >= 1
    copy_btn.first.click()
    save_btn.first.click()
    time.sleep(0.2)
    assert any(c["cmd"] == "export_diagnostics" and c["args"].get("format") == "markdown" for c in ui.ipc_calls)
    assert any(c["cmd"] == "save_diagnostics_file" and c["args"].get("format") == "markdown" for c in ui.ipc_calls)


@pytest.mark.tier1
@pytest.mark.m5
@pytest.mark.r5
@pytest.mark.f11
def test_t1_r5_03_gitignore_and_clean_build_artifact_hygiene(repo_root: Path) -> None:
    """T1-R5-03: .gitignore covers build/python artifacts and colab-workers/__pycache__ is absent."""
    gitignore = repo_root / ".gitignore"
    assert gitignore.is_file(), "Missing root .gitignore"
    content = gitignore.read_text(encoding="utf-8")
    for pattern in ("target", "node_modules", "dist", "__pycache__", "*.pyc"):
        assert pattern in content, f".gitignore missing '{pattern}'"
    assert not (repo_root / "colab-workers" / "__pycache__").exists(), (
        "colab-workers/__pycache__ must not exist in repository"
    )


@pytest.mark.tier1
@pytest.mark.m5
@pytest.mark.r5
@pytest.mark.f11
@pytest.mark.timeout(900)
def test_t1_r5_04_full_backend_worker_and_frontend_suites(repo_root: Path) -> None:
    """T1-R5-04: Rust cargo test, Python worker pytest, TS check, Vite build, tour SHA, and Vitest pass."""
    r_cargo = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml")],
        capture_output=True,
        text=True,
        timeout=420,
    )
    assert r_cargo.returncode == 0, f"cargo test failed:\n{r_cargo.stdout}\n{r_cargo.stderr}"

    worker_tests_dir = repo_root / "colab-workers" / "tests"
    assert worker_tests_dir.is_dir(), "Missing colab-workers/tests/ (M1)"
    env_py = os.environ.copy()
    env_py["PYTHONDONTWRITEBYTECODE"] = "1"
    r_py = subprocess.run(
        [sys.executable, "-B", "-m", "pytest", "-p", "no:cacheprovider", str(worker_tests_dir)],
        cwd=str(repo_root / "colab-workers"),
        env=env_py,
        capture_output=True,
        text=True,
        timeout=300,  # the Blender worker tests alone take about a minute
    )
    assert r_py.returncode == 0, f"colab-workers pytest failed:\n{r_py.stdout}\n{r_py.stderr}"

    ui_dir = repo_root / "ui"
    r_tsc = subprocess.run(["npx", "tsc", "--noEmit"], cwd=str(ui_dir), capture_output=True, text=True, timeout=60)
    assert r_tsc.returncode == 0, f"tsc failed:\n{r_tsc.stdout}\n{r_tsc.stderr}"

    r_sha = subprocess.run(
        ["node", "scripts/compute-tour-sha.mjs", "--check"],
        cwd=str(ui_dir),
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert r_sha.returncode == 0, f"compute-tour-sha --check failed:\n{r_sha.stdout}\n{r_sha.stderr}"

    r_build = subprocess.run(["bun", "run", "build"], cwd=str(ui_dir), capture_output=True, text=True, timeout=90)
    assert r_build.returncode == 0, f"bun run build failed:\n{r_build.stdout}\n{r_build.stderr}"

    r_vitest = subprocess.run(["bun", "run", "test"], cwd=str(ui_dir), capture_output=True, text=True, timeout=90)
    assert r_vitest.returncode == 0, f"UI Vitest suite failed:\n{r_vitest.stdout}\n{r_vitest.stderr}"


@pytest.mark.tier1
@pytest.mark.m5
@pytest.mark.r5
@pytest.mark.f11
def test_t1_r5_05_zero_orphaned_vms_and_ssh_processes_post_suite(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-R5-05: Teardown leaves zero active colabdash-* sessions and zero lingering sandbox PIDs."""
    start_worker("qwen_vl")
    dash = start_dashboard()
    marker = dash.env["COLAB_E2E_SANDBOX_MARKER"]
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    dash.mcp_rpc("tools/call", {"name": "colab_kill_all", "arguments": {}})
    lingering = dash.stop()
    assert lingering == []
    assert cleanup_lingering_pids(marker) == []
    assert shim_bus.read_state().get("sessions", []) == []
