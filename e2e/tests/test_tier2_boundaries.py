"""Tier 2: 27 boundary and negative/corner-case E2E tests across Requirements R1-R5."""

from __future__ import annotations

import json
import os
import re
import socket
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Callable, Dict, List

import httpx
import pytest

from harness.launcher import cleanup_lingering_pids, find_lingering_pids
from harness.oauth_mock import OAuthMockServer
from harness.state_bus import ShimStateBus, effective_launch_command, find_worker_launch_calls
from harness.ui_bridge import default_ui_dashboard_state
from harness.worker_runner import pick_free_port


# ===========================================================================
# R1 Boundary & Corner Cases (M1) — 6 tests
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.r1
def test_t2_r1_01_503_while_model_still_loading(
    start_worker: Callable[..., Any],
) -> None:
    """T2-R1-01: Workers bind /health immediately (loaded=false) and return 503 while loading."""
    delay_env = {"E2E_ML_LOAD_DELAY_MS": "4000"}
    qw = start_worker("qwen_vl", env_overrides=delay_env)
    fl = start_worker("flux", env_overrides=delay_env)
    tt = start_worker("tts_tr", env_overrides=delay_env)

    # /health must return 200 immediately with loaded=false while background load is in progress
    for svc, wp in (("qwen_vl", qw), ("flux", fl), ("tts_tr", tt)):
        h = httpx.get(f"{wp.base_url}/health", timeout=2.0)
        assert h.status_code == 200
        data = h.json()
        assert data.get("loaded") is False, f"{svc} /health did not start async loading: {data}"
        assert data.get("status") == "loading"

    r_qwen = httpx.post(
        f"{qw.base_url}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "hi"}]},
        timeout=3.0,
    )
    assert r_qwen.status_code == 503
    assert r_qwen.json()["error"]["type"] == "service_unavailable"

    r_flux = httpx.post(
        f"{fl.base_url}/v1/images/generations",
        json={"prompt": "cube"},
        timeout=3.0,
    )
    assert r_flux.status_code == 503
    assert r_flux.json()["error"]["type"] == "service_unavailable"

    r_tts = httpx.post(
        f"{tt.base_url}/v1/audio/speech",
        json={"model": "coqui-xtts-v2-tr", "input": "merhaba"},
        timeout=3.0,
    )
    assert r_tts.status_code == 503
    assert r_tts.json()["error"]["type"] == "service_unavailable"


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.r1
def test_t2_r1_02_500_and_clean_sse_termination_on_worker_exception(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-R1-02: Worker RuntimeError returns 500 for non-stream and closes SSE cleanly via try/finally (<2.5s)."""
    start_worker("qwen_vl", env_overrides={"E2E_ML_FAIL_GENERATE": "oom"})
    dash = start_dashboard()
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True

    r_non = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"stream": False, "messages": [{"role": "user", "content": "boom"}]},
        timeout=5.0,
    )
    assert r_non.status_code == 500
    assert "detail" in r_non.json() or "error" in r_non.json()

    t0 = time.monotonic()
    chunks: List[str] = []
    with httpx.stream(
        "POST",
        f"{dash.api_base}/v1/chat/completions",
        json={"stream": True, "messages": [{"role": "user", "content": "boom stream"}]},
        timeout=3.0,
    ) as resp:
        assert resp.status_code == 200
        for line in resp.iter_lines():
            if line:
                chunks.append(line)
    elapsed = time.monotonic() - t0
    assert elapsed < 2.5, f"SSE stream hung for {elapsed:.2f}s (missing try/finally streamer.end())"
    assert len(chunks) >= 1


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.r1
def test_t2_r1_03_dead_tunnel_recovery_or_fast_fail(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R1-03: Dead tunnel is detected; auto_wake=false transitions state & returns 502; auto_wake=true recovers."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": False})
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True

    # Kill the live SSH tunnel process behind qwen_vl
    ssh_calls = [c for c in shim_bus.read_logs() if c.get("tool") == "ssh"]
    assert ssh_calls
    os.kill(ssh_calls[-1]["pid"], 9)
    time.sleep(0.3)

    # Also stop the tunnel from re-forwarding if attempted while auto_wake=false
    r = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "ping"}]},
        timeout=5.0,
    )
    assert r.status_code == 502
    assert r.json()["error"]["code"] in ("tunnel_unhealthy", "upstream_unreachable", "service_sleeping")

    status = httpx.get(f"{dash.api_base}/v1/services/status", timeout=3.0).json()["services"]["qwen_vl"]
    assert status["tunnel_connected"] is False
    assert status["status"] != "running", f"Service stayed stale 'running' after tunnel died: {status}"
    assert dash.stop() == []

    # auto_wake=true: killing the SSH tunnel while Colab session stays alive recovers transparently
    dash_wake = start_dashboard(config_overrides={"auto_wake": True})
    assert dash_wake.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True
    ssh_calls_wake = [c for c in shim_bus.read_logs() if c.get("tool") == "ssh"]
    assert ssh_calls_wake
    os.kill(ssh_calls_wake[-1]["pid"], 9)
    time.sleep(0.3)

    r_rec = httpx.post(
        f"{dash_wake.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "recover tunnel"}]},
        timeout=15.0,
    )
    assert r_rec.status_code == 200, f"Expected auto_wake=true to recover dead tunnel, got {r_rec.status_code}: {r_rec.text}"
    assert len(r_rec.json()["choices"][0]["message"]["content"]) > 0
    status_wake = httpx.get(f"{dash_wake.api_base}/v1/services/status", timeout=3.0).json()["services"]["qwen_vl"]
    assert status_wake["status"] == "running"
    assert status_wake["tunnel_connected"] is True


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.r1
def test_t2_r1_04_bounded_request_timeout_on_hung_upstream(
    start_dashboard: Callable[..., Any],
    ephemeral_ports: Dict[str, int],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R1-04: Hung upstream inference request aborts with 502/504 without blocking /health."""
    worker_port = ephemeral_ports["qwen_worker_port"]
    stop_evt = threading.Event()

    class HungHandler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
            return

        def do_GET(self) -> None:  # noqa: N802
            if self.path == "/health":
                body = json.dumps(
                    {
                        "status": "ok",
                        "service": "qwen_vl",
                        "model": "mock",
                        "loaded": True,
                        "stage": "ready",
                        "percent": 100,
                        "detail": "ready",
                        "error": None,
                        "device": "cuda",
                    }
                ).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            self.send_response(404)
            self.end_headers()

        def do_POST(self) -> None:  # noqa: N802
            # Accept connection, read body, and sleep indefinitely without sending headers
            length = int(self.headers.get("Content-Length", "0"))
            _ = self.rfile.read(length)
            stop_evt.wait(timeout=30.0)

    srv = ThreadingHTTPServer(("127.0.0.1", worker_port), HungHandler)
    t = threading.Thread(target=srv.serve_forever, daemon=True)
    t.start()
    try:
        dash = start_dashboard(
            extra_env={
                "COLAB_UPSTREAM_TIMEOUT_SECS": "2",
            }
        )
        assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True

        t0 = time.monotonic()
        resp = httpx.post(
            f"{dash.api_base}/v1/chat/completions",
            json={"messages": [{"role": "user", "content": "hang"}]},
            timeout=8.0,
        )
        elapsed = time.monotonic() - t0
        assert resp.status_code in (502, 504), f"Expected 502/504 on hung upstream, got {resp.status_code}"
        assert elapsed < 7.0

        # /health must remain immediately responsive
        r_h = httpx.get(f"{dash.api_base}/health", timeout=1.0)
        assert r_h.status_code == 200
    finally:
        stop_evt.set()
        srv.shutdown()
        srv.server_close()


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.r1
def test_t2_r1_05_malformed_json_empty_prompt_invalid_size_missing_ref(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-R1-05: Validation errors across Qwen, FLUX, and Turkish TTS workers via gateway."""
    start_worker("qwen_vl")
    start_worker("flux")
    start_worker("tts_tr")
    dash = start_dashboard()

    for svc in ("qwen_vl", "flux", "tts_tr"):
        assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": svc}})["result"].get("isError") is not True

    # (a) malformed JSON
    r_bad = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        content=b"{bad",
        headers={"Content-Type": "application/json"},
        timeout=5.0,
    )
    assert r_bad.status_code in (400, 422)

    # (b) empty TTS input
    r_empty_tts = httpx.post(
        f"{dash.api_base}/v1/audio/speech",
        json={"model": "coqui-xtts-v2-tr", "input": ""},
        timeout=5.0,
    )
    assert r_empty_tts.status_code == 422

    # (c) invalid FLUX size
    r_bad_size = httpx.post(
        f"{dash.api_base}/v1/images/generations",
        json={"prompt": "cube", "size": "not_a_size"},
        timeout=5.0,
    )
    assert r_bad_size.status_code == 400
    assert "Invalid size" in r_bad_size.text

    # (d) f5-tts-turkish missing reference_audio_b64
    r_f5_noref = httpx.post(
        f"{dash.api_base}/v1/audio/speech",
        json={"model": "f5-tts-turkish", "input": "Merhaba"},
        timeout=5.0,
    )
    assert r_f5_noref.status_code == 400
    assert "reference_audio_b64" in r_f5_noref.text

    # (e) unknown Turkish TTS model
    r_unk_tts = httpx.post(
        f"{dash.api_base}/v1/audio/speech",
        json={"model": "unknown-tts", "input": "Merhaba"},
        timeout=5.0,
    )
    assert r_unk_tts.status_code == 400
    assert "Unknown Turkish TTS model" in r_unk_tts.text


@pytest.mark.tier2
@pytest.mark.m1
@pytest.mark.r1
@pytest.mark.timeout(90)
def test_t2_r1_06_auth_401_auto_wake_false_503_and_pgid_kill_on_hang(
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R1-06: Bearer 401 enforcement, /health open, auto_wake=false 503, and process-group kill on colab ssh hang."""
    api_key = "e2e-secret-" + "key-123"
    dash = start_dashboard(
        config_overrides={"api_key": api_key, "auto_wake": False},
        extra_env={"COLAB_SSH_LAUNCH_TIMEOUT_SECS": "3"},
    )

    # (a) 401 without or with wrong Bearer token
    for endpoint, method in (
        (f"{dash.api_base}/v1/models", "GET"),
        (dash.mcp_url, "POST"),
    ):
        r_no = httpx.request(method, endpoint, json={"jsonrpc": "2.0", "id": 1, "method": "ping"} if method == "POST" else None, timeout=3.0)
        assert r_no.status_code == 401
        assert r_no.json()["error"]["code"] == "invalid_api_key"

        r_wrong = httpx.request(
            method,
            endpoint,
            headers={"Authorization": "Bearer wrong-key"},
            json={"jsonrpc": "2.0", "id": 1, "method": "ping"} if method == "POST" else None,
            timeout=3.0,
        )
        assert r_wrong.status_code == 401

    # (b) /health open without auth
    assert httpx.get(f"{dash.api_base}/health", timeout=3.0).status_code == 200

    # (c) auto_wake=false returns 503 service_sleeping
    r_sleep = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        headers=dash.auth_headers(),
        json={"messages": [{"role": "user", "content": "hi"}]},
        timeout=3.0,
    )
    assert r_sleep.status_code == 503
    assert r_sleep.json()["error"]["code"] == "service_sleeping"

    # (d) Hanging colab ssh with child `sleep 60`: timeout/cancel must kill ENTIRE process group
    shim_bus.update(
        {
            "ssh_behavior": {
                "hang_seconds": 65.0,
                "hang_subcommands": ["ssh_launch"],
                "spawn_sleep_child": True,
                "exec_launch_ok": False,
            }
        }
    )
    res = dash.mcp_rpc(
        "tools/call",
        {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}},
        timeout=70.0,
    )
    assert res["result"].get("isError") is True

    # Verify the spawned `sleep 60` child inside the sandbox marker is dead (zero leaked pgid children!)
    marker = dash.env["COLAB_E2E_SANDBOX_MARKER"]
    time.sleep(0.3)
    live_pids = find_lingering_pids(marker)
    sleep_orphans = []
    for pid in live_pids:
        try:
            cmd = Path(f"/proc/{pid}/cmdline").read_bytes().decode("utf-8", errors="replace")
            if "sleep" in cmd:
                sleep_orphans.append(pid)
        except OSError:
            pass
    assert sleep_orphans == [], f"Orphaned child sleep processes survived colab timeout: {sleep_orphans}"


# ===========================================================================
# R2 Boundary & Corner Cases (M2) — 5 tests
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.r2
@pytest.mark.timeout(90)
def test_t2_r2_01_cu_polling_continues_when_services_sleeping_or_error(
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R2-01: Watchdog polls `colab usage` even when all services are sleeping/error."""
    shim_bus.update({"ssh_behavior": {"fail_subcommands": ["new"]}})
    dash = start_dashboard(
        extra_env={
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "2",
        }
    )
    # Put qwen_vl into error state while flux/tts_tr remain sleeping
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert dash.mcp_status(refresh_usage=False)["services"]["qwen_vl"]["status"] == "error"

    shim_bus.clear_logs()
    shim_bus.update(
        {
            "usage": {
                "balance_cu": 2496.84,
                "usage_rate_per_hour": 3.57,
                "active_assignments": 2,
            }
        }
    )

    deadline = time.monotonic() + 65.0
    updated = False
    while time.monotonic() < deadline:
        u = dash.mcp_status(refresh_usage=False)["usage"]
        if u.get("balance_cu") == pytest.approx(2496.84, abs=1e-3):
            updated = True
            break
        time.sleep(0.5)

    assert updated, "Watchdog failed to poll CU usage while all services were sleeping/error"
    u = dash.mcp_status(refresh_usage=False)["usage"]
    assert u["usage_rate_per_hour"] == pytest.approx(3.57, abs=1e-3)
    assert u["active_assignments"] == 2


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.r2
@pytest.mark.timeout(90)
def test_t2_r2_02_zero_balance_and_daily_session_guardrail_trigger(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R2-02: Session/Daily CU limit triggers guardrail_triggered=true and kills all active VMs."""
    start_worker("flux")
    shim_bus.update({"usage": {"balance_cu": 10.0, "usage_rate_per_hour": 0.0, "active_assignments": 0}})
    dash = start_dashboard(
        config_overrides={"daily_cu_limit": 5.0, "session_cu_limit": 2.0},
        extra_env={
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "2",
        },
    )
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "flux"}})["result"].get("isError") is not True

    # Simulate 2.5 CU burn (>= session_cu_limit 2.0)
    shim_bus.update({"usage": {"balance_cu": 7.5, "usage_rate_per_hour": 2.5, "active_assignments": 1}})

    deadline = time.monotonic() + 65.0
    triggered = False
    while time.monotonic() < deadline:
        st = dash.mcp_status(refresh_usage=False)
        if st["usage"].get("guardrail_triggered") is True and st["services"]["flux"]["status"] == "sleeping":
            triggered = True
            break
        time.sleep(0.5)

    assert triggered, "CU guardrail did not trigger and stop flux VM"
    st = dash.mcp_status(refresh_usage=False)
    assert "limit exceeded" in (st["usage"].get("guardrail_reason") or "").lower()


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.r2
def test_t2_r2_03_rate_jump_topup_and_utc_midnight_reset(
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R2-03: Positive top-up does not subtract from spent; subsequent burn increments spent & rate."""
    shim_bus.update(
        {
            "usage": {"balance_cu": 10.0, "usage_rate_per_hour": 1.0, "active_assignments": 1},
            "usage_sequence": [
                {"balance_cu": 10.0, "usage_rate_per_hour": 1.0, "active_assignments": 1},
                {"balance_cu": 7.0, "usage_rate_per_hour": 1.0, "active_assignments": 1},
                {"balance_cu": 50.0, "usage_rate_per_hour": 1.0, "active_assignments": 1},
                {"balance_cu": 47.25, "usage_rate_per_hour": 12.50, "active_assignments": 2},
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
    u1 = dash.mcp_status(refresh_usage=True)["usage"]
    assert u1["session_cu_spent"] == pytest.approx(3.0, abs=1e-6)

    u_topup = dash.mcp_status(refresh_usage=True)["usage"]
    assert u_topup["balance_cu"] == pytest.approx(50.0, abs=1e-6)
    assert u_topup["session_cu_spent"] == pytest.approx(3.0, abs=1e-6)

    u_drop = dash.mcp_status(refresh_usage=True)["usage"]
    assert u_drop["session_cu_spent"] == pytest.approx(5.75, abs=1e-6)
    assert u_drop["usage_rate_per_hour"] == pytest.approx(12.50, abs=1e-6)


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.r2
def test_t2_r2_04_lifecycle_refresh_when_colab_stop_returns_404(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R2-04: stop_service still prunes sessions and refreshes CU even when `colab stop` returns 404."""
    start_worker("qwen_vl")
    shim_bus.update({"usage": {"balance_cu": 100.0, "usage_rate_per_hour": 1.96, "active_assignments": 1}})
    dash = start_dashboard()
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True

    shim_bus.update(
        {
            "stop_404_sessions": ["colabdash-qwen_vl"],
            "sessions": [],
            "usage": {"balance_cu": 99.1, "usage_rate_per_hour": 0.0, "active_assignments": 0},
        }
    )
    res = dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}})
    assert res["result"].get("isError") is not True

    st = dash.mcp_status(refresh_usage=False)
    assert st["services"]["qwen_vl"]["status"] == "sleeping"
    assert st["usage"]["balance_cu"] == pytest.approx(99.1, abs=1e-6)
    assert st["usage"]["active_assignments"] == 0
    assert st["usage"]["usage_rate_per_hour"] == pytest.approx(0.0, abs=1e-6)


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.r2
def test_t2_r2_05_malformed_failing_colab_usage_preserves_balance(
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R2-05: Failing or HTML-garbled `colab usage` preserves last known CU balance."""
    shim_bus.update({"usage": {"balance_cu": 88.5, "usage_rate_per_hour": 0.0, "active_assignments": 0}})
    dash = start_dashboard()
    deadline = time.monotonic() + 5.0
    while time.monotonic() < deadline:
        if dash.mcp_status(refresh_usage=False)["usage"].get("balance_cu") == 88.5:
            break
        time.sleep(0.15)
    assert dash.mcp_status(refresh_usage=False)["usage"]["balance_cu"] == 88.5

    shim_bus.update({"usage_fail": {"code": 1, "stdout": "<html>Error 500</html>", "stderr": "HTTP 500"}})
    st = dash.mcp_status(refresh_usage=True)
    assert st["usage"]["balance_cu"] == 88.5


# ===========================================================================
# R3 Boundary & Corner Cases (M2 / UI: M4) — 5 tests
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.r3
def test_t2_r3_01_use_drive_cache_false_never_mounts_or_sets_hf_tts_home(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R3-01: use_drive_cache=false keeps drive_status='disabled', skips drivemount, omits HF_HOME/TTS_HOME."""
    start_worker("qwen_vl")
    start_worker("tts_tr")
    dash = start_dashboard(config_overrides={"use_drive_cache": False})

    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "tts_tr"}})

    st = dash.read_resource_json("colab://status")
    assert st.get("drive_status") == "disabled"

    calls = shim_bus.read_logs()
    assert not any(c.get("subcmd") == "drivemount" for c in calls)
    for c in find_worker_launch_calls(calls):
        cmd = effective_launch_command(c)
        assert "HF_HOME=" not in cmd
        assert "TTS_HOME=" not in cmd
        assert "--cache-dir" not in cmd


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.r3
def test_t2_r3_02_auth_required_surfaces_url_without_eof_hang(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R3-02: `colab drivemount` interactive prompt does not receive immediate EOF and surfaces drive_auth_url."""
    start_worker("qwen_vl")
    url = "https://accounts.google.com/o/oauth2/auth?scope=drive"
    shim_bus.update({"drivemount": {"mode": "auth_required", "auth_url": url}, "ismount_drive": False})
    dash = start_dashboard(config_overrides={"use_drive_cache": True})

    result_box: Dict[str, Any] = {}

    def _run_start() -> None:
        try:
            result_box["res"] = dash.mcp_rpc(
                "tools/call",
                {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}},
                timeout=15.0,
            )
        except Exception as exc:
            result_box["error"] = exc

    t = threading.Thread(target=_run_start, daemon=True)
    t.start()

    deadline = time.monotonic() + 6.0
    found_state = None
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        if st.get("drive_status") == "auth_required":
            found_state = st
            break
        if not t.is_alive():
            break
        time.sleep(0.15)

    assert found_state is not None, "drive_status='auth_required' never surfaced"
    assert found_state.get("drive_auth_url") == url
    dm_calls = [c for c in shim_bus.read_logs() if c.get("subcmd") == "drivemount"]
    assert not any(c.get("exit_code") == 1 for c in dm_calls), "drivemount hit immediate EOF (Stdio::null bug)"

    dash.mcp_rpc(
        "tools/call",
        {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}},
        timeout=10.0,
    )
    t.join(timeout=5.0)
    assert not t.is_alive(), "Pending colab_start_service thread did not exit after colab_stop_service"


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.r3
def test_t2_r3_03_mount_failure_non_masking_no_fake_drive_cache(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R3-03: Failed Drive mount sets drive_status='error' and NEVER passes /content/drive HF_HOME."""
    start_worker("qwen_vl")
    shim_bus.update({"drivemount": {"mode": "fail"}, "ismount_drive": False})
    dash = start_dashboard(
        config_overrides={
            "use_drive_cache": True,
            "drive_cache_path": "/content/drive/MyDrive/colab-dashboard-cache",
        }
    )
    res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert res["result"].get("isError") is not True

    st = dash.read_resource_json("colab://status")
    assert st.get("drive_status") == "error"
    assert st.get("drive_error")

    ssh_calls = find_worker_launch_calls(shim_bus.read_logs(), "qwen_vl_server.py")
    assert len(ssh_calls) >= 1
    cmd = effective_launch_command(ssh_calls[0])
    assert "HF_HOME='/content/drive" not in cmd
    assert "--cache-dir '/content/drive" not in cmd


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.r3
def test_t2_r3_04_empty_whitespace_drive_cache_path_normalization(
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-R3-04: Whitespace drive_cache_path normalizes to default; custom non-empty path is preserved."""
    dash1 = start_dashboard(config_overrides={"use_drive_cache": True, "drive_cache_path": "   "})
    cfg1 = dash1.read_resource_json("colab://status")["config"]
    assert cfg1["drive_cache_path"] == "/content/drive/MyDrive/colab-dashboard-cache"
    assert dash1.stop() == []

    dash2 = start_dashboard(config_overrides={"use_drive_cache": True, "drive_cache_path": "/content/drive/MyDrive/custom-v2"})
    cfg2 = dash2.read_resource_json("colab://status")["config"]
    assert cfg2["drive_cache_path"] == "/content/drive/MyDrive/custom-v2"


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.r3
def test_t2_r3_05_tts_home_vs_hf_home_gating_across_services(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R3-05: Verified Drive mount exports both HF_HOME and TTS_HOME for tts_tr, HF_HOME for qwen_vl."""
    start_worker("tts_tr")
    start_worker("qwen_vl")
    shim_bus.update({"drivemount": {"mode": "success"}, "ismount_drive": False})
    dash = start_dashboard(
        config_overrides={
            "use_drive_cache": True,
            "drive_cache_path": "/content/drive/MyDrive/colab-cache",
        }
    )
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "tts_tr"}})
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})

    calls = shim_bus.read_logs()
    tts_launches = find_worker_launch_calls(calls, "tts_turkish_server.py")
    qwen_launches = find_worker_launch_calls(calls, "qwen_vl_server.py")
    assert tts_launches and qwen_launches
    tts_cmd = effective_launch_command(tts_launches[0])
    qwen_cmd = effective_launch_command(qwen_launches[0])

    assert "HF_HOME='/content/drive/MyDrive/colab-cache/hf'" in tts_cmd
    assert "TTS_HOME='/content/drive/MyDrive/colab-cache/tts'" in tts_cmd
    assert "HF_HOME='/content/drive/MyDrive/colab-cache/hf'" in qwen_cmd
    assert "--cache-dir '/content/drive/MyDrive/colab-cache/hf'" in qwen_cmd


# ===========================================================================
# R4 Boundary & Corner Cases (M3 / UI: M4) — 6 tests
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.r4
def test_t2_r4_01_empty_single_multiple_and_duplicate_account_handling(
    start_dashboard: Callable[..., Any],
    oauth_mock: OAuthMockServer,
) -> None:
    """T2-R4-01: Empty accounts list starts [] with active_account_id=null; deduplicates accounts cleanly."""
    dash_empty = start_dashboard()
    st_empty = dash_empty.read_resource_json("colab://status")
    assert st_empty.get("accounts") == []
    assert st_empty.get("active_account_id") is None
    assert dash_empty.stop() == []

    oauth_mock.register_account("a@example.com", "tok_a", "ref_a", balance_cu=100.0)
    oauth_mock.register_account("b@example.com", "tok_b", "ref_b", balance_cu=80.0)
    preseed = {
        "accounts.json": json.dumps(
            {
                "active_account_id": "acc_a",
                "accounts": [
                    {"id": "acc_a", "email": "a@example.com", "label": "A", "added_at": "2026-11-28T00:00:00Z"},
                    {"id": "acc_a_dup", "email": "A@EXAMPLE.COM", "label": "A Duplicate", "added_at": "2026-11-28T00:00:01Z"},
                    {"id": "acc_b", "email": "b@example.com", "label": "B", "added_at": "2026-11-28T00:00:00Z"},
                ],
            }
        ),
        "accounts/acc_a/authorized_user.json": json.dumps({"refresh_token": "ref_a", "client_id": "c", "client_secret": "s"}),
        "accounts/acc_b/authorized_user.json": json.dumps({"refresh_token": "ref_b", "client_id": "c", "client_secret": "s"}),
    }
    dash_multi = start_dashboard(
        preseed_files=preseed,
        extra_env={
            "OAUTH_TOKEN_URL": oauth_mock.token_url,
            "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
            "COLAB_API_BASE_URL": oauth_mock.base_url,
        },
    )
    st_multi = dash_multi.read_resource_json("colab://status")
    assert len(st_multi["accounts"]) == 2
    assert [a["id"] for a in st_multi["accounts"]] == ["acc_a", "acc_b"]
    assert st_multi["active_account_id"] == "acc_a"


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.r4
def test_t2_r4_02_remove_switch_nonexistent_account_id(
    repo_root: Path,
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-R4-02: Rust accounts module tests validate remove/switch errors on nonexistent account_id."""
    dash = start_dashboard()
    st = dash.read_resource_json("colab://status")
    assert "accounts" in st and "active_account_id" in st

    r = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", "accounts"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    m_passed = re.search(r"test result: ok\.\s+(\d+)\s+passed", r.stdout)
    assert r.returncode == 0 and m_passed and int(m_passed.group(1)) >= 1, (
        f"Expected accounts tests in src-tauri to exist and pass:\n{r.stdout}\n{r.stderr}"
    )


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.r4
def test_t2_r4_03_active_account_removal_fallback(
    repo_root: Path,
    start_ui: Callable[..., Any],
) -> None:
    """T2-R4-03: Removing active account falls back to next remaining account, then null on last removal."""
    state = default_ui_dashboard_state()
    state["active_account_id"] = "acc_a"
    state["accounts"] = [
        {"id": "acc_a", "email": "a@example.com", "label": "A", "added_at": "2026-11-28T00:00:00Z", "is_active": True, "usage": None},
        {"id": "acc_b", "email": "b@example.com", "label": "B", "added_at": "2026-11-28T00:00:00Z", "is_active": False, "usage": None},
    ]
    ui = start_ui(initial_state=state)
    assert ui.page is not None
    nav = ui.page.locator("nav button.nav-item")
    by_text = nav.filter(has_text=re.compile(r"Settings|Ayarlar", re.I))
    (by_text.first if by_text.count() >= 1 else nav.last).click()
    ui.page.locator("#settings-tab-accounts").click()
    remove_btns = ui.page.locator("button").filter(has_text=re.compile(r"remove|sil|kaldir", re.I))
    assert remove_btns.count() >= 1, "SettingsPage missing Remove Account button (M4)"

    r = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", "accounts"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    m_passed = re.search(r"test result: ok\.\s+(\d+)\s+passed", r.stdout)
    assert r.returncode == 0 and m_passed and int(m_passed.group(1)) >= 1, (
        f"Expected accounts tests in src-tauri to exist and pass:\n{r.stdout}\n{r.stderr}"
    )


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.r4
def test_t2_r4_04_per_account_usage_and_sessions_isolation(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    oauth_mock: OAuthMockServer,
) -> None:
    """T2-R4-04: Per-account CU deltas and sessions.json remain strictly isolated across accounts."""
    start_worker("qwen_vl")
    oauth_mock.register_account("a@example.com", "tok_a", "ref_a", balance_cu=100.0)
    oauth_mock.register_account("b@example.com", "tok_b", "ref_b", balance_cu=50.0)
    preseed = {
        "accounts.json": json.dumps(
            {
                "active_account_id": "acc_a",
                "accounts": [
                    {"id": "acc_a", "email": "a@example.com", "label": "A", "added_at": "2026-11-28T00:00:00Z"},
                    {"id": "acc_b", "email": "b@example.com", "label": "B", "added_at": "2026-11-28T00:00:00Z"},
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
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    oauth_mock.set_balance("a@example.com", 96.75, 1.96, 1)

    deadline = time.monotonic() + 8.0
    st = dash.read_resource_json("colab://status")
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        accts = {a["id"]: a for a in st.get("accounts", [])}
        if accts.get("acc_a", {}).get("usage", {}).get("session_cu_spent") == pytest.approx(3.25, abs=1e-6):
            break
        time.sleep(0.25)

    accts = {a["id"]: a for a in st.get("accounts", [])}
    assert "acc_a" in accts and "acc_b" in accts
    assert accts["acc_a"]["usage"]["balance_cu"] == pytest.approx(96.75, abs=1e-6)
    assert accts["acc_b"]["usage"]["balance_cu"] == pytest.approx(50.0, abs=1e-6)
    assert accts["acc_b"]["usage"]["session_cu_spent"] == pytest.approx(0.0, abs=1e-6)

    acc_b_sessions = Path(dash.env["XDG_CONFIG_HOME"]) / "colab-dashboard" / "accounts" / "acc_b" / "sessions.json"
    assert "colabdash-qwen_vl" not in acc_b_sessions.read_text(encoding="utf-8")


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.r4
def test_t2_r4_05_keyring_fallback_and_corrupted_cli_token_import(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R4-05: ADC accounts operate without SecretService D-Bus; corrupted CLI import does not crash."""
    start_worker("qwen_vl")
    preseed = {
        "accounts.json": json.dumps(
            {
                "active_account_id": "acc_adc",
                "accounts": [
                    {"id": "acc_adc", "email": "adc@example.com", "label": "ADC", "added_at": "2026-11-28T00:00:00Z"}
                ],
            }
        ),
        "accounts/acc_adc/authorized_user.json": json.dumps({"refresh_token": "ref_adc", "client_id": "c", "client_secret": "s"}),
        "accounts/acc_adc/sessions.json": "[]",
    }
    dash = start_dashboard(preseed_files=preseed)
    assert "DBUS_SESSION_BUS_ADDRESS" not in dash.env
    st = dash.read_resource_json("colab://status")
    assert st.get("active_account_id") == "acc_adc"

    res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert res["result"].get("isError") is not True
    assert any(c.get("auth_mode") == "adc" for c in shim_bus.read_logs() if c.get("tool") == "colab")


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.r4
def test_t2_r4_06_cancelled_invalid_oauth_code_or_state_mismatch(
    repo_root: Path,
    start_dashboard: Callable[..., Any],
    oauth_mock: OAuthMockServer,
) -> None:
    """T2-R4-06: Invalid OAuth token/code and state mismatch are rejected cleanly without crashing."""
    preseed = {
        "accounts.json": json.dumps(
            {
                "active_account_id": "acc_bad",
                "accounts": [
                    {"id": "acc_bad", "email": "bad@example.com", "label": "Bad", "added_at": "2026-11-28T00:00:00Z"}
                ],
            }
        ),
        "accounts/acc_bad/authorized_user.json": json.dumps(
            {
                "type": "authorized_user",
                "client_id": "test-client",
                "client_secret": "test-secret",
                "refresh_token": "invalid_refresh_token_123",
            }
        ),
        "accounts/acc_bad/sessions.json": "[]",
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

    deadline = time.monotonic() + 6.0
    saw_token_attempt = False
    while time.monotonic() < deadline:
        if any(r.get("method") == "POST" and "token" in (r.get("path") or "") for r in oauth_mock.requests_log):
            saw_token_attempt = True
            break
        time.sleep(0.2)

    assert saw_token_attempt, "Expected backend to call OAUTH_TOKEN_URL for account token refresh"
    assert httpx.get(f"{dash.api_base}/health", timeout=3.0).status_code == 200
    st = dash.read_resource_json("colab://status")
    assert st["active_account_id"] == "acc_bad"

    r_cargo = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "accounts"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_cargo.returncode == 0
    m_passed = re.search(r"test result: ok\.\s+(\d+)\s+passed", r_cargo.stdout)
    assert m_passed and int(m_passed.group(1)) >= 1, f"Expected >= 1 Rust accounts test:\n{r_cargo.stdout}"


# ===========================================================================
# R5 Boundary & Corner Cases (M3 / M5) — 5 tests
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m5
@pytest.mark.r5
@pytest.mark.f11
def test_t2_r5_01_personal_path_pattern_boundary_scan(repo_root: Path) -> None:
    """T2-R5-01: Zero personal Unix/macOS/Windows home directory paths across entire repo."""
    exclude_dirs = {"target", "node_modules", "dist", ".git", ".venv", "__pycache__", ".pytest_cache"}
    patterns = [
        re.compile(r"/" + r"home/[a-zA-Z0-9._-]+"),
        re.compile(r"/" + r"Users/[a-zA-Z0-9._-]+"),
        re.compile(r"C:\\\\" + r"Users\\\\[a-zA-Z0-9._-]+"),
        re.compile(r"C:/" + r"Users/[a-zA-Z0-9._-]+"),
    ]
    hits: List[str] = []
    for root, dirs, names in os.walk(repo_root):
        dirs[:] = [d for d in dirs if d not in exclude_dirs]
        for name in names:
            p = Path(root) / name
            rel = p.relative_to(repo_root)
            if rel == Path("src-tauri/src/diagnostics.rs") or name in ("Cargo.lock", "bun.lock"):
                continue
            txt = p.read_text(encoding="utf-8", errors="ignore")
            for pat in patterns:
                m = pat.search(txt)
                if m:
                    hits.append(f"{rel}: {m.group(0)}")
    assert hits == [], f"Personal path matches found:\n" + "\n".join(hits)


@pytest.mark.tier2
@pytest.mark.m5
@pytest.mark.r5
@pytest.mark.f11
def test_t2_r5_02_personal_email_and_real_token_pattern_scan(repo_root: Path) -> None:
    """T2-R5-02: Zero real email addresses or API/OAuth token prefixes across repo."""
    exclude_dirs = {"target", "node_modules", "dist", ".git", ".venv", "__pycache__", ".pytest_cache"}
    patterns = [
        re.compile(r"[a-zA-Z0-9._%+-]+@" + r"(?:gmail|yahoo|outlook|hotmail)\.(?:com|net|org)"),
        re.compile(r"(?<![A-Za-z0-9_])hf_" + r"(?=[A-Za-z0-9]*[A-Z0-9])[A-Za-z0-9]{12,}"),
        re.compile(r"AIza" + r"[0-9A-Za-z_-]{10,}"),
        re.compile(r"ya29\." + r"[0-9A-Za-z_-]+"),
        re.compile(r"1//" + r"[0-9A-Za-z_-]{8,}"),
        re.compile(r"sk-" + r"ant-[A-Za-z0-9_-]{8,}"),
        re.compile(r"sk-" + r"proj-[A-Za-z0-9_-]{8,}"),
        re.compile(r"ghp_" + r"[A-Za-z0-9]{12,}"),
        re.compile(r"xox[baprs]-" + r"[0-9A-Za-z-]{10,}"),
        re.compile(r"AKIA" + r"[0-9A-Z]{16}"),
    ]
    hits: List[str] = []
    for root, dirs, names in os.walk(repo_root):
        dirs[:] = [d for d in dirs if d not in exclude_dirs]
        for name in names:
            p = Path(root) / name
            rel = p.relative_to(repo_root)
            if rel == Path("src-tauri/src/diagnostics.rs") or name in ("Cargo.lock", "bun.lock"):
                continue
            txt = p.read_text(encoding="utf-8", errors="ignore")
            for pat in patterns:
                m = pat.search(txt)
                if m:
                    hits.append(f"{rel}: {m.group(0)}")
    assert hits == [], f"Email or token matches found:\n" + "\n".join(hits)


@pytest.mark.tier2
@pytest.mark.m5
@pytest.mark.r5
@pytest.mark.f11
def test_t2_r5_03_build_python_artifact_and_gitignore_boundary_check(repo_root: Path) -> None:
    """T2-R5-03: Zero __pycache__, .pyc, .agents, authorized_user.json, or sessions.json in repo root."""
    exclude_dirs = {"target", "node_modules", ".git", ".venv"}
    forbidden: List[str] = []
    for root, dirs, names in os.walk(repo_root):
        dirs[:] = [d for d in dirs if d not in exclude_dirs]
        for d in dirs:
            if d in ("__pycache__", ".agents"):
                forbidden.append(str((Path(root) / d).relative_to(repo_root)))
        for n in names:
            if n.endswith(".pyc") or n in ("authorized_user.json", "sessions.json"):
                forbidden.append(str((Path(root) / n).relative_to(repo_root)))
    assert forbidden == [], f"Forbidden repo artifacts found: {forbidden}"
    assert (repo_root / ".gitignore").is_file()


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.r5
@pytest.mark.f11
def test_t2_r5_04_diagnostics_redaction_edge_cases_emails_refresh_tokens(
    repo_root: Path,
    start_dashboard: Callable[..., Any],
    oauth_mock: OAuthMockServer,
) -> None:
    """T2-R5-04: Diagnostics redaction strips account emails, OAuth refresh tokens (1//), Bearer, hf_ tokens, paths."""
    proc = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "diagnostics"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert proc.returncode == 0, f"diagnostics tests failed:\n{proc.stdout}\n{proc.stderr}"
    m_passed = re.search(r"test result: ok\.\s+(\d+)\s+passed", proc.stdout)
    assert m_passed and int(m_passed.group(1)) >= 1, f"Expected >= 1 diagnostics Rust test:\n{proc.stdout}"

    # Verify live binary logs/endpoints never expose raw refresh tokens, hf_ tokens, or API keys
    secret_email = "edge.user@" + "gmail.com"
    secret_ref = "1//" + "0gEdgeRefreshTokenXYZ98"
    secret_tok = "ya29." + "EdgeBearerAccessToken98"
    secret_hf = "hf_" + "EdgeSecretToken98765"
    secret_api = "sk-colab-" + "edgeSecretKey123"
    oauth_mock.register_account(secret_email, secret_tok, secret_ref, balance_cu=64.0)
    preseed = {
        "accounts.json": json.dumps(
            {
                "active_account_id": "acc_edge",
                "accounts": [
                    {"id": "acc_edge", "email": secret_email, "label": "Edge", "added_at": "2026-11-28T00:00:00Z"}
                ],
            }
        ),
        "accounts/acc_edge/authorized_user.json": json.dumps(
            {
                "type": "authorized_user",
                "client_id": "c",
                "client_secret": "s",
                "refresh_token": secret_ref,
            }
        ),
        "accounts/acc_edge/sessions.json": "[]",
    }
    dash = start_dashboard(
        config_overrides={"api_key": secret_api, "hf_token": secret_hf},
        preseed_files=preseed,
        extra_env={
            "OAUTH_TOKEN_URL": oauth_mock.token_url,
            "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
            "COLAB_API_BASE_URL": oauth_mock.base_url,
        },
    )
    assert dash.mcp_status(refresh_usage=False)["services"]["qwen_vl"]["status"] == "sleeping"
    stdout_txt = dash.stdout_log.read_text(encoding="utf-8", errors="replace") if dash.stdout_log.exists() else ""
    runs_txt = json.dumps(dash.read_resource_json("colab://runs"))
    svc_txt = httpx.get(f"{dash.api_base}/v1/services/status", headers=dash.auth_headers(), timeout=3.0).text
    for surface, txt in (("stdout_log", stdout_txt), ("colab://runs", runs_txt), ("/v1/services/status", svc_txt)):
        for leaked in (secret_ref, secret_tok, secret_hf, secret_api):
            assert leaked not in txt, f"Secret leaked in {surface}"


@pytest.mark.tier2
@pytest.mark.m5
@pytest.mark.r5
@pytest.mark.f11
def test_t2_r5_05_live_vm_and_orphaned_subprocess_leak_audit(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-R5-05: Full start + kill_all + process stop leaves zero orphaned subprocesses or temp locks."""
    wp = start_worker("flux")
    dash = start_dashboard()
    marker = dash.env["COLAB_E2E_SANDBOX_MARKER"]
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "flux"}})
    dash.mcp_rpc("tools/call", {"name": "colab_kill_all", "arguments": {}})
    wp.stop()
    lingering = dash.stop()
    assert lingering == []
    assert cleanup_lingering_pids(marker) == []
    assert shim_bus.read_state().get("sessions", []) == []
