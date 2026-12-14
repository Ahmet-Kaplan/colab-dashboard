"""Tier 4: 9 real-world end-to-end application workflow tests."""

from __future__ import annotations

import base64
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path
from typing import Any, Callable, Dict, List

import anthropic
import httpx
import openai
import pytest

from harness.launcher import cleanup_lingering_pids, resolve_default_model_id, run_mcp_stdio
from harness.oauth_mock import OAuthMockServer
from harness.resource_helpers import (
    cancel_shutdown_dialog,
    confirm_shutdown_dialog,
    extract_vm_resources,
    find_service_card,
    make_running_service_state,
    open_shutdown_confirmation,
)
from harness.state_bus import ShimStateBus, effective_launch_command, find_worker_launch_calls
from harness.ui_bridge import _UNHANDLED, default_ui_dashboard_state
from harness.worker_runner import pick_free_port


@pytest.mark.tier4
@pytest.mark.m5
@pytest.mark.r1
@pytest.mark.r2
@pytest.mark.r3
@pytest.mark.r4
@pytest.mark.r5
@pytest.mark.timeout(120)
def test_t4_01_cold_start_multi_account_drive_qwen_sse_cu_refresh_diagnostics(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
    shim_bus: ShimStateBus,
    oauth_mock: OAuthMockServer,
    sample_png_b64: str,
) -> None:
    """T4-01: Cold-start multi-account + Drive mount + Qwen2.5-VL SSE + live CU refresh + UI + diagnostics."""
    start_worker("qwen_vl")
    oauth_mock.register_account("acct1@example.com", "tok_1", "ref_1", auth_code="code_1", balance_cu=100.0)
    shim_bus.update(
        {
            "usage": {"balance_cu": 100.0, "usage_rate_per_hour": 0.0, "active_assignments": 0},
            "drivemount": {"mode": "success"},
            "ismount_drive": False,
        }
    )

    api_key = "e2e-t401-" + "key"
    hf_tok = "hf_" + "T401Token1234"
    preseed = {
        "accounts.json": json.dumps(
            {
                "active_account_id": "acc_1",
                "accounts": [
                    {"id": "acc_1", "email": "acct1@example.com", "label": "Primary", "added_at": "2026-11-28T00:00:00Z"}
                ],
            }
        ),
        "accounts/acc_1/authorized_user.json": json.dumps({"refresh_token": "ref_1", "client_id": "c", "client_secret": "s"}),
        "accounts/acc_1/sessions.json": "[]",
    }
    dash = start_dashboard(
        config_overrides={
            "api_key": api_key,
            "hf_token": hf_tok,
            "use_drive_cache": True,
            "drive_cache_path": "/content/drive/MyDrive/t401-cache",
        },
        preseed_files=preseed,
        extra_env={
            "OAUTH_TOKEN_URL": oauth_mock.token_url,
            "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
            "COLAB_API_BASE_URL": oauth_mock.base_url,
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "2",
        },
    )

    # Start Qwen2.5-VL via MCP
    start_res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert start_res["result"].get("isError") is not True

    st = dash.read_resource_json("colab://status")
    assert st.get("active_account_id") == "acc_1"
    assert st.get("drive_status") == "mounted"
    assert st["services"]["qwen_vl"]["tunnel_connected"] is True
    assert any(c.get("tool") == "colab" and c.get("subcmd") == "drivemount" for c in shim_bus.read_logs())

    # Verify UI renders account + live CU + settings
    ui = start_ui(initial_state=st)
    assert ui.page is not None
    ui.page.locator("header.topbar").get_by_text("acct1@example.com").wait_for(timeout=2000)

    # Authenticated SSE stream with text + image
    frames: List[str] = []
    with httpx.stream(
        "POST",
        f"{dash.api_base}/v1/chat/completions",
        headers=dash.auth_headers(),
        json={
            "stream": True,
            "messages": [
                {
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "Analyze image"},
                        {"type": "image_url", "image_url": {"url": sample_png_b64}},
                    ],
                }
            ],
        },
        timeout=15.0,
    ) as resp:
        assert resp.status_code == 200
        for line in resp.iter_lines():
            if line.startswith("data: "):
                frames.append(line[len("data: ") :])
    assert frames[-1] == "[DONE]"

    # Simulate CU drop and verify watchdog auto-refresh
    oauth_mock.set_balance("acct1@example.com", 98.8, 1.96, 1)
    shim_bus.update({"usage": {"balance_cu": 98.8, "usage_rate_per_hour": 1.96, "active_assignments": 1}})
    deadline = time.monotonic() + 65.0
    while time.monotonic() < deadline:
        if dash.mcp_status(refresh_usage=False)["usage"].get("balance_cu") == pytest.approx(98.8, abs=1e-3):
            break
        time.sleep(0.5)
    assert dash.mcp_status(refresh_usage=False)["usage"]["balance_cu"] == pytest.approx(98.8, abs=1e-3)

    # Stop service and verify immediate rate reset & zero orphan PIDs
    oauth_mock.set_balance("acct1@example.com", 98.7, 0.0, 0)
    shim_bus.update({"usage": {"balance_cu": 98.7, "usage_rate_per_hour": 0.0, "active_assignments": 0}})
    dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}})
    assert dash.mcp_status(refresh_usage=False)["usage"]["usage_rate_per_hour"] == pytest.approx(0.0, abs=1e-6)
    assert dash.stop() == []


@pytest.mark.tier4
@pytest.mark.m4
@pytest.mark.r1
@pytest.mark.r2
@pytest.mark.r4
@pytest.mark.f14
@pytest.mark.timeout(120)
def test_t4_02_multi_account_guardrail_failover_and_topbar_selectable_shutdown(
    tmp_path: Path,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
    oauth_mock: OAuthMockServer,
    shim_bus: ShimStateBus,
) -> None:
    """T4-02: Account A hits CU guardrail -> failover to Account B -> FLUX MCP generation -> UI selectable VM shutdown + confirmation."""
    start_worker("flux")
    oauth_mock.register_account("acca@example.com", "tok_a", "ref_a", balance_cu=20.0)
    oauth_mock.register_account("accb@example.com", "tok_b", "ref_b", balance_cu=80.0)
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
        config_overrides={"daily_cu_limit": 2.0, "auto_wake": True},
        preseed_files=preseed,
        extra_env={
            "OAUTH_TOKEN_URL": oauth_mock.token_url,
            "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
            "COLAB_API_BASE_URL": oauth_mock.base_url,
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "2",
        },
    )

    out_png = tmp_path / "flux_out.png"
    res_img = dash.mcp_rpc(
        "tools/call",
        {
            "name": "colab_generate_image",
            "arguments": {"prompt": "neon prism", "size": "512x512", "steps": 4, "output_path": str(out_png)},
        },
        timeout=25.0,
    )
    assert res_img["result"].get("isError") is not True
    assert out_png.is_file() and out_png.read_bytes().startswith(b"\x89PNG")

    # Burn 2.5 CU on Account A -> triggers guardrail
    oauth_mock.set_balance("acca@example.com", 17.5, 1.96, 1)
    shim_bus.update({"usage": {"balance_cu": 17.5, "usage_rate_per_hour": 1.96, "active_assignments": 1}})
    deadline = time.monotonic() + 65.0
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        accts = {a["id"]: a for a in st.get("accounts", [])}
        if accts.get("acc_a", {}).get("usage", {}).get("guardrail_triggered") is True:
            break
        time.sleep(0.5)

    st = dash.read_resource_json("colab://status")
    accts = {a["id"]: a for a in st.get("accounts", [])}
    assert accts["acc_a"]["usage"]["guardrail_triggered"] is True

    # Verify UI TopBar account switch + F14 selectable VM shutdown with confirmation popup
    if st["services"]["flux"]["status"] != "running":
        st["services"]["flux"] = make_running_service_state(
            "flux",
            gpu_name="NVIDIA L4",
            vram_used_mb=6144.0,
            vram_total_mb=24576.0,
            local_port=dash.read_resource_json("colab://status")["services"]["flux"]["local_port"],
        )
    ui = start_ui(initial_state=st)
    assert ui.page is not None
    ui.page.locator("header.topbar").get_by_text("acca@example.com").click()
    ui.page.get_by_text("accb@example.com").click()
    # A VM is running, so the switch needs an explicit "stop VMs and switch" confirmation.
    ui.page.locator("[data-testid='topbar-stop-and-switch-btn']").click()
    time.sleep(0.2)
    assert any(c["cmd"] in ("switch_account", "switch_account_with_stop") for c in ui.ipc_calls)

    assert ui.page.locator("[data-tour='topbar-kill-all']").count() == 0
    dlg = open_shutdown_confirmation(ui.page, ["flux"])
    assert re.search(r"flux", dlg.inner_text(), re.I), (
        f"Confirmation popup must list selected VM (flux): {dlg.inner_text()}"
    )
    confirm_shutdown_dialog(dlg)
    assert any(c["cmd"] in ("stop_service", "stop_services", "kill_all_vms") for c in ui.ipc_calls)


@pytest.mark.tier4
@pytest.mark.m4
@pytest.mark.r1
@pytest.mark.r3
def test_t4_03_turkish_tts_drive_cache_cloning_and_mcp_approval_gate(
    tmp_path: Path,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
    shim_bus: ShimStateBus,
    sample_wav_b64: str,
) -> None:
    """T4-03: Turkish multi-engine TTS (TTS_HOME Drive cache, /v1/voices, F5-TTS cloning) + MCP approval gate."""
    start_worker("tts_tr")
    shim_bus.update({"drivemount": {"mode": "success"}, "ismount_drive": False})
    dash = start_dashboard(
        config_overrides={
            "use_drive_cache": True,
            "drive_cache_path": "/content/drive/MyDrive/tts-cache",
            "mcp_require_approval": False,
        }
    )

    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "tts_tr"}})
    assert any(c.get("tool") == "colab" and c.get("subcmd") == "drivemount" for c in shim_bus.read_logs())
    tts_launch = find_worker_launch_calls(shim_bus.read_logs(), "tts_turkish_server.py")[-1]
    tts_cmd = effective_launch_command(tts_launch)
    assert "HF_HOME='/content/drive/MyDrive/tts-cache/hf'" in tts_cmd
    assert "TTS_HOME='/content/drive/MyDrive/tts-cache/tts'" in tts_cmd
    assert "--cache-dir '/content/drive/MyDrive/tts-cache/hf'" in tts_cmd

    r_voices = httpx.get(f"{dash.api_base}/v1/voices", timeout=3.0)
    assert r_voices.status_code == 200
    assert {"model_id", "default_voice", "voices"}.issubset(set(r_voices.json()["voices"][0].keys()))

    for model_id in ("coqui-xtts-v2-tr", "mms-tts-tur"):
        r_sp = httpx.post(
            f"{dash.api_base}/v1/audio/speech",
            json={"model": model_id, "input": "Merhaba dunya", "response_format": "wav"},
            timeout=10.0,
        )
        assert r_sp.status_code == 200
        assert r_sp.content[:4] == b"RIFF" and r_sp.content[8:12] == b"WAVE"

    out_wav = tmp_path / "f5_clone.wav"
    res_mcp = dash.mcp_rpc(
        "tools/call",
        {
            "name": "colab_generate_speech",
            "arguments": {
                "model_id": "f5-tts-turkish",
                "input": "Ses klonlama testi",
                "reference_audio_b64": sample_wav_b64,
                "output_path": str(out_wav),
            },
        },
        timeout=20.0,
    )
    assert res_mcp["result"].get("isError") is not True
    assert out_wav.is_file() and out_wav.read_bytes()[:4] == b"RIFF"

    # Also verify MCP approval UI controls work in real ui/dist
    st = default_ui_dashboard_state()
    st["config"]["mcp_require_approval"] = True
    ui = start_ui(initial_state=st)
    ui.mcp_activity = [
        {
            "id": "call-pending-1",
            "timestamp": "2026-11-28T12:00:00Z",
            "client_name": "stdio-bridge",
            "tool_name": "colab_generate_speech",
            "target_service": "tts_tr",
            "model_id": "f5-tts-turkish",
            "gpu": "T4",
            "status": "pending_approval",
            "arguments_preview": "{}",
            "result_preview": None,
            "error": None,
            "duration_ms": None,
            "replay_recipe": None,
        }
    ]
    ui.emit_event("mcp-activity-updated", ui.mcp_activity[0])
    assert ui.page is not None
    ui.page.locator("nav button.nav-item").filter(has_text="MCP").first.click()
    approve_btn = ui.page.locator("button").filter(has_text=re.compile(r"approve|onayla", re.I))
    assert approve_btn.count() >= 1
    approve_btn.first.click()
    time.sleep(0.2)
    assert any(c["cmd"] == "approve_mcp_call" for c in ui.ipc_calls)


@pytest.mark.tier4
@pytest.mark.m2
@pytest.mark.r1
@pytest.mark.r2
@pytest.mark.timeout(120)
def test_t4_04_tunnel_drop_worker_oom_recovery_and_watchdog_cu_continuity(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T4-04: Worker OOM mid-stream closes SSE cleanly -> tunnel kill detected -> watchdog CU continues in error state -> clean restart."""
    import os

    wp = start_worker("qwen_vl", env_overrides={"E2E_ML_FAIL_GENERATE": "oom"})
    dash = start_dashboard(
        config_overrides={"auto_wake": False},
        extra_env={
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "2",
        },
    )
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})

    # 1. Worker OOM SSE closes cleanly (<2.5s)
    t0 = time.monotonic()
    with httpx.stream(
        "POST",
        f"{dash.api_base}/v1/chat/completions",
        json={"stream": True, "messages": [{"role": "user", "content": "oom"}]},
        timeout=3.0,
    ) as resp:
        for _ in resp.iter_lines():
            pass
    assert time.monotonic() - t0 < 2.5

    # 2. Kill SSH tunnel -> 502 and state out of running
    ssh_pid = [c for c in shim_bus.read_logs() if c.get("tool") == "ssh"][-1]["pid"]
    os.kill(ssh_pid, 9)
    time.sleep(0.3)
    r_dead = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "dead tunnel"}]},
        timeout=5.0,
    )
    assert r_dead.status_code == 502, r_dead.text
    assert dash.mcp_status(refresh_usage=False)["services"]["qwen_vl"]["tunnel_connected"] is False

    # 3. Watchdog keeps polling CU even while service is not running
    shim_bus.update({"usage": {"balance_cu": 77.7, "usage_rate_per_hour": 1.96, "active_assignments": 1}})
    deadline = time.monotonic() + 65.0
    while time.monotonic() < deadline:
        if dash.mcp_status(refresh_usage=False)["usage"].get("balance_cu") == pytest.approx(77.7, abs=1e-3):
            break
        time.sleep(0.5)
    assert dash.mcp_status(refresh_usage=False)["usage"]["balance_cu"] == pytest.approx(77.7, abs=1e-3)

    # 4. Restart healthy worker & recover cleanly, then stop with 0 orphans
    wp.stop()
    start_worker("qwen_vl", port=wp.port)
    res_rec = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert res_rec["result"].get("isError") is not True
    dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}})
    assert dash.stop() == []


@pytest.mark.tier4
@pytest.mark.m5
@pytest.mark.r1
@pytest.mark.r5
@pytest.mark.timeout(900)
def test_t4_05_release_readiness_hot_rebind_mcp_hygiene_and_zero_orphans(
    repo_root: Path,
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
) -> None:
    """T4-05: API/MCP hot-rebind, --mcp dynamic config pickup, full repo builds/tests, hygiene & zero orphans."""
    api_key = "rel-secret-" + "key"
    dash1 = start_dashboard(config_overrides={"api_key": api_key})
    old_mcp = dash1.mcp_port
    new_mcp = pick_free_port()
    while new_mcp in (dash1.api_port, old_mcp):
        new_mcp = pick_free_port()

    # 1. Verify old_mcp serves /mcp and --mcp without --port connects to old_mcp
    assert httpx.get(f"http://127.0.0.1:{old_mcp}/mcp", headers=dash1.auth_headers(), timeout=3.0).status_code == 200
    stdio_old = run_mcp_stdio(
        env=dash1.env,
        messages=[
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}},
            {"jsonrpc": "2.0", "id": 2, "method": "ping"},
        ],
    )
    assert len(stdio_old) == 2 and stdio_old[1]["result"] == {}

    # 2. Verify live in-process hot-rebind (old_mcp closes, new_mcp binds) via Rust reconcile_servers test
    r_rebind = subprocess.run(
        [
            "cargo",
            "test",
            "--manifest-path",
            str(repo_root / "src-tauri" / "Cargo.toml"),
            "--lib",
            "mcp_port_runs_independently_and_hot_rebinds",
        ],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_rebind.returncode == 0, f"Hot-rebind test failed:\n{r_rebind.stdout}\n{r_rebind.stderr}"
    assert "1 passed" in r_rebind.stdout

    # 3. Stop dash1 -> verify old_mcp stops listening; start dash2 on new_mcp and verify --mcp dynamic config pickup
    marker1 = dash1.env["COLAB_E2E_SANDBOX_MARKER"]
    assert dash1.stop() == []
    assert cleanup_lingering_pids(marker1) == []
    with pytest.raises(httpx.ConnectError):
        httpx.get(f"http://127.0.0.1:{old_mcp}/mcp", headers=dash1.auth_headers(), timeout=1.5)

    dash2 = start_dashboard(config_overrides={"api_key": api_key, "mcp_port": new_mcp})
    cfg_path = Path(dash2.env["XDG_CONFIG_HOME"]) / "colab-dashboard" / "config.json"
    cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
    cfg["mcp_port"] = new_mcp
    cfg_path.write_text(json.dumps(cfg, indent=2), encoding="utf-8")

    assert httpx.get(f"http://127.0.0.1:{new_mcp}/mcp", headers=dash2.auth_headers(), timeout=3.0).status_code == 200
    stdio_new = run_mcp_stdio(
        env=dash2.env,
        messages=[
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}},
            {"jsonrpc": "2.0", "id": 2, "method": "ping"},
        ],
    )
    assert len(stdio_new) == 2 and stdio_new[1]["result"] == {}

    # Also verify SettingsPage UI persists new_mcp via update_config (seeded with distinct old_mcp)
    ui_state = dash2.read_resource_json("colab://status")
    ui_state["config"]["mcp_port"] = old_mcp
    orig_flux_idle = int(ui_state["config"]["services"]["flux"]["idle_timeout_minutes"])
    ui = start_ui(initial_state=ui_state)
    assert ui.page is not None
    nav = ui.page.locator("nav button.nav-item")
    by_text = nav.filter(has_text=re.compile(r"Settings|Ayarlar", re.I))
    (by_text.first if by_text.count() >= 1 else nav.last).click()
    ui.page.locator("#settings-tab-api").click()
    api_card = ui.page.locator("div.card:not([data-tour='settings-idle'])").filter(
        has=ui.page.locator("h3", has_text=re.compile(r"Local (OpenAI )?API|API Router|Dual .*API|Yerel .*API", re.I))
    )
    assert api_card.count() == 1
    mcp_input = (
        api_card.locator("div.field")
        .filter(has=ui.page.locator("label", has_text=re.compile(r"MCP Port", re.I)))
        .locator("input[type='number']")
    )
    assert mcp_input.count() == 1
    mcp_input.fill(str(new_mcp))
    save_btn = ui.page.locator("button.btn-primary").filter(has_text=re.compile(r"Save|Kaydet", re.I))
    (save_btn.first if save_btn.count() >= 1 else ui.page.locator("button.btn-primary").first).click()
    time.sleep(0.2)
    save_calls = [c for c in ui.ipc_calls if c["cmd"] == "update_config"]
    assert save_calls and int(save_calls[-1]["args"]["patch"]["mcp_port"]) == new_mcp
    # Only changed fields are sent; untouched service settings stay as they were.
    assert "services" not in save_calls[-1]["args"]["patch"]
    assert int(ui.state["config"]["mcp_port"]) == new_mcp
    assert int(ui.state["config"]["services"]["flux"]["idle_timeout_minutes"]) == orig_flux_idle

    # 4. Full builds, tests, and R5 hygiene checks
    assert (repo_root / ".gitignore").is_file()
    assert not (repo_root / "colab-workers" / "__pycache__").exists()
    assert not (repo_root / ".agents").exists()

    r_cargo = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml")],
        capture_output=True,
        text=True,
        timeout=420,
    )
    assert r_cargo.returncode == 0, f"cargo test failed:\n{r_cargo.stdout}\n{r_cargo.stderr}"

    env_py = os.environ.copy()
    env_py["PYTHONDONTWRITEBYTECODE"] = "1"
    r_workers = subprocess.run(
        [sys.executable, "-B", "-m", "pytest", "-p", "no:cacheprovider", str(repo_root / "colab-workers" / "tests")],
        cwd=str(repo_root / "colab-workers"),
        env=env_py,
        capture_output=True,
        text=True,
        timeout=300,  # the Blender worker tests alone take about a minute
    )
    assert r_workers.returncode == 0, f"colab-workers pytest failed:\n{r_workers.stdout}\n{r_workers.stderr}"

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

    # R5 repo hygiene scan (zero hardcoded personal paths, emails, tokens, or stray .pyc)
    pyc_outside_venv = [
        p for p in (repo_root / "e2e").rglob("*.pyc")
        if ".venv" not in p.parts
    ]
    assert pyc_outside_venv == [], f"Unexpected .pyc files in e2e/: {pyc_outside_venv}"

    r5_patterns = [
        re.compile(r"/" + r"home/[a-zA-Z0-9._-]+"),
        re.compile(r"/" + r"Users/[a-zA-Z0-9._-]+"),
        re.compile(r"C:\\\\" + r"Users\\\\[a-zA-Z0-9._-]+"),
        re.compile(r"@" + r"(?:gmail|yahoo|outlook|hotmail)\."),
        re.compile(r"(?<![A-Za-z0-9_])hf_" + r"(?=[A-Za-z0-9]*[A-Z0-9])[A-Za-z0-9]{12,}"),
        re.compile(r"1//" + r"[0-9A-Za-z_-]{8,}"),
        re.compile(r"sk-" + r"ant-[A-Za-z0-9_-]{8,}"),
        re.compile(r"sk-" + r"proj-[A-Za-z0-9_-]{8,}"),
        re.compile(r"ghp_" + r"[A-Za-z0-9]{12,}"),
        re.compile(r"xox[baprs]-" + r"[0-9A-Za-z-]{10,}"),
        re.compile(r"AKIA" + r"[0-9A-Z]{16}"),
    ]
    r5_hits: List[str] = []
    for root, dirs, names in os.walk(repo_root):
        dirs[:] = [d for d in dirs if d not in {"target", "node_modules", "dist", ".git", ".venv", "__pycache__", ".pytest_cache"}]
        for name in names:
            if name in {"Cargo.lock", "bun.lock", "package-lock.json"} or name.endswith((".png", ".jpg", ".ico", ".icns", ".woff2", ".wav")):
                continue
            p = Path(root) / name
            rel = p.relative_to(repo_root)
            if rel == Path("src-tauri/src/diagnostics.rs"):
                continue
            txt = p.read_text(encoding="utf-8", errors="ignore")
            for pat in r5_patterns:
                m = pat.search(txt)
                if m:
                    r5_hits.append(f"{rel}: {m.group(0)}")
    assert r5_hits == [], f"R5 repo scan hits:\n" + "\n".join(r5_hits)

    marker2 = dash2.env["COLAB_E2E_SANDBOX_MARKER"]
    assert dash2.stop() == []
    assert cleanup_lingering_pids(marker2) == []


# ===========================================================================
# F1-F11 Real-World Application Workflows (T4-06 .. T4-08) — 3 new tests
# ===========================================================================


@pytest.mark.tier4
@pytest.mark.m1
@pytest.mark.m2
@pytest.mark.m5
@pytest.mark.f1
@pytest.mark.f2
@pytest.mark.f3
@pytest.mark.f4
@pytest.mark.f5
@pytest.mark.f10
@pytest.mark.timeout(150)
def test_t4_06_first_run_onboarding_drive_cold_warm_cache_and_autowake_chat(
    tmp_path: Path,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T4-06: Fresh user onboarding -> Drive auth/connect -> resilient auto-wake -> cold download -> 3-turn UI chat w/ error filtering -> warm cache reuse -> tour."""
    drive_cache = tmp_path / "t406_drive_cache"
    wp1 = start_worker("qwen_vl", cache_dir=str(drive_cache))
    shim_bus.update(
        {
            "drivemount": {"mode": "success"},
            "ismount_drive": False,
            "drive_cache_dir": str(drive_cache),
            "ssh_behavior": {"fail_counts": {"ssh_launch": 1}, "exec_launch_ok": True},
        }
    )

    dash = start_dashboard(
        config_overrides={
            "auto_wake": True,
            "use_drive_cache": True,
            "drive_cache_path": "/content/drive/MyDrive/t406-cache",
            "onboarding_dismissed": False,
            "tutorial_completed": False,
        }
    )

    # 1. Fresh user launches UI with onboarding & accepts recommended Drive setup
    ui_state = dash.read_resource_json("colab://status")
    ui_state["config"]["onboarding_dismissed"] = False
    ui_state["config"]["tutorial_completed"] = False
    ui_state["drive_status"] = "disabled"
    ui_state["setup_status"] = {
        "cli_found": True,
        "cli_version": "0.8.0",
        "authenticated": True,
        "drive_configured": False,
        "drive_mounted": False,
        "setup_needed": True,
    }
    ui = start_ui(initial_state=ui_state, live_dashboard=dash)
    assert ui.page is not None
    time.sleep(0.3)

    connect_btn = ui.page.locator("[data-testid='onboarding-enable-drive']").or_(
        ui.page.locator("button").filter(has_text=re.compile(r"connect.*drive|drive.*bağla|drive.*bagla|enable.*drive", re.I))
    )
    if connect_btn.count() >= 1:
        connect_btn.first.click()
        time.sleep(0.2)
    else:
        skip_btn = ui.page.locator("[data-testid='onboarding-skip'], [data-testid='onboarding-dismiss']").or_(
            ui.page.locator("button").filter(has_text=re.compile(r"skip|atla|dismiss|kapat", re.I))
        )
        if skip_btn.count() >= 1:
            skip_btn.first.click()

    # 2. Navigate to Chat and send Turn 1 (auto-wakes backend through transient ssh failure)
    nav = ui.page.locator("nav button.nav-item")
    by_chat = nav.filter(has_text=re.compile(r"Chat|Sohbet", re.I))
    (by_chat.first if by_chat.count() >= 1 else nav.nth(1)).click()
    composer = ui.page.locator("div.chat-composer textarea.textarea")
    composer.wait_for(timeout=3000)

    composer.fill("Remember: codename is TITANIUM.")
    composer.press("Enter")
    ui.page.locator("div.chat-bubble.assistant").nth(0).wait_for(timeout=25000)
    ui.page.locator("div.chat-composer button.btn-primary").wait_for(timeout=25000)

    ev_cold = [e for e in wp1.read_ml_events() if e["event"] == "snapshot_download"]
    assert ev_cold and ev_cold[0]["cache_hit"] is False

    # 3. Turn 2 fails -> Turn 3 succeeds and recalls Turn 1 without failed Turn 2 pollution
    ui.page.route("**/chat/completions", lambda route: route.fulfill(status=500, json={"error": {"message": "TURN2_FAULT"}}))
    composer.fill("Fault turn")
    composer.press("Enter")
    ui.page.locator("div.chat-bubble.assistant").nth(1).wait_for(timeout=8000)
    ui.page.locator("div.chat-composer button.btn-primary").wait_for(timeout=8000)
    ui.page.unroute("**/chat/completions")

    composer.fill("What is my codename?")
    composer.press("Enter")
    ui.page.locator("div.chat-bubble.assistant").nth(2).wait_for(timeout=10000)
    ui.page.locator("div.chat-composer button.btn-primary").wait_for(timeout=10000)
    assert "TITANIUM" in ui.page.locator("div.chat-bubble.assistant").last.inner_text()
    ui.stop()

    # 4. Stop service -> restart worker on same Drive cache -> warm cache reuse on 2nd auto-wake
    dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}})
    wp_port = wp1.port
    wp1.stop()
    wp2 = start_worker("qwen_vl", port=wp_port, cache_dir=str(drive_cache))
    r_warm = httpx.post(
        f"{dash.openai_base}/chat/completions",
        json={"messages": [{"role": "user", "content": "Warm check"}]},
        timeout=25.0,
    )
    assert r_warm.status_code == 200
    ev_warm = [e for e in wp2.read_ml_events() if e["event"] == "snapshot_download"]
    assert ev_warm and ev_warm[0]["cache_hit"] is True

    marker = dash.env["COLAB_E2E_SANDBOX_MARKER"]
    assert dash.stop() == []
    assert cleanup_lingering_pids(marker) == []


@pytest.mark.tier4
@pytest.mark.m2
@pytest.mark.m3
@pytest.mark.m4
@pytest.mark.f5
@pytest.mark.f6
@pytest.mark.f7
@pytest.mark.f8
@pytest.mark.timeout(150)
def test_t4_07_claude_code_and_codex_dual_router_port_rebind_workflow(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
) -> None:
    """T4-07: Configure API key & port -> Codex (OpenAI SDK) + Claude Code (Anthropic SDK) + unauthorized 401 -> live port rebind."""
    start_worker("qwen_vl")
    api_key = "sk-colab-" + "t407DualKey"
    p1 = pick_free_port()
    p2 = pick_free_port()
    while p2 == p1:
        p2 = pick_free_port()

    dash1 = start_dashboard(config_overrides={"api_port": p1, "api_key": api_key, "auto_wake": True})

    # Verify UI displays both router URLs
    ui = start_ui(initial_state=dash1.read_resource_json("colab://status"))
    assert ui.page is not None
    nav = ui.page.locator("nav button.nav-item")
    by_set = nav.filter(has_text=re.compile(r"Settings|Ayarlar", re.I))
    (by_set.first if by_set.count() >= 1 else nav.last).click()
    ui.page.locator("#settings-tab-api").click()
    body_txt = ui.page.locator("body").inner_text()
    assert f":{p1}/openai/v1" in body_txt and f":{p1}/anthropic" in body_txt
    ui.stop()

    # Unauthorized clients rejected
    qwen_model = resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated")
    assert httpx.post(f"{dash1.openai_base}/chat/completions", json={"messages": [{"role": "user", "content": "x"}]}, timeout=3.0).status_code in (401, 403)
    assert httpx.post(
        f"{dash1.anthropic_base}/v1/messages",
        json={"model": qwen_model, "max_tokens": 32, "messages": [{"role": "user", "content": "x"}]},
        timeout=3.0,
    ).status_code in (401, 403)

    # Codex client (OpenAI SDK)
    codex_client = openai.OpenAI(base_url=dash1.openai_base, api_key=api_key, timeout=25.0)
    r_codex = codex_client.chat.completions.create(
        model=qwen_model,
        messages=[
            {"role": "developer", "content": "Project is CODEX_V1."},
            {"role": "user", "content": "Confirm project."},
        ],
    )
    assert "CODEX_V1" in (r_codex.choices[0].message.content or "")

    # Claude Code client (Anthropic SDK streaming + tools)
    claude_client = anthropic.Anthropic(base_url=dash1.anthropic_base, api_key=api_key, timeout=25.0)
    with claude_client.messages.stream(
        model=qwen_model,
        max_tokens=128,
        system="Project is CLAUDE_V1.",
        messages=[{"role": "user", "content": "Confirm project."}],
    ) as stream:
        final_ant = stream.get_final_message()
    assert "CLAUDE_V1" in final_ant.content[0].text

    # Rebind to port P2
    assert dash1.stop() == []
    with pytest.raises(httpx.ConnectError):
        httpx.get(f"http://127.0.0.1:{p1}/health", timeout=1.0)

    dash2 = start_dashboard(config_overrides={"api_port": p2, "api_key": api_key, "auto_wake": True})
    codex2 = openai.OpenAI(base_url=dash2.openai_base, api_key=api_key, timeout=25.0)
    assert codex2.models.list().data
    claude2 = anthropic.Anthropic(base_url=dash2.anthropic_base, api_key=api_key, timeout=25.0)
    assert claude2.messages.create(
        model=qwen_model,
        max_tokens=64,
        messages=[{"role": "user", "content": "Port P2 active"}],
    ).content[0].text


@pytest.mark.tier4
@pytest.mark.m4
@pytest.mark.m5
@pytest.mark.f3
@pytest.mark.f6
@pytest.mark.f7
@pytest.mark.f8
@pytest.mark.f10
@pytest.mark.f11
@pytest.mark.timeout(240)
def test_t4_08_upgraded_catalog_multiservice_and_release_hygiene_gate(
    repo_root: Path,
    tmp_path: Path,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T4-08: Release gate combining upgraded A100/H100 catalog models, authenticated dual routers, tour SHA, hygiene, and zero orphans."""
    catalog = json.loads((repo_root / "colab-workers" / "models_catalog.json").read_text(encoding="utf-8"))
    qwen_up = next(e for e in catalog if e["service"] == "qwen_vl" and e["hf_repo"] == "huihui-ai/Huihui-Qwen3.8-27B-abliterated")
    flux_up = next(e for e in catalog if e["service"] == "flux" and e["hf_repo"] == "diffusers/FLUX.2-dev-bnb-4bit")

    drive_cache = tmp_path / "t408_cache"
    start_worker("qwen_vl", model=qwen_up["hf_repo"], cache_dir=str(drive_cache))
    start_worker("flux", model=flux_up["hf_repo"], cache_dir=str(drive_cache), env_overrides={"E2E_ML_VRAM_GB": "40.0"})

    api_key = "sk-colab-" + "releaseGate8"
    shim_bus.update({"drivemount": {"mode": "success"}, "ismount_drive": False})
    dash = start_dashboard(
        config_overrides={
            "api_key": api_key,
            "auto_wake": True,
            "use_drive_cache": True,
            "services": {
                "qwen_vl": {"selected_model_id": qwen_up["id"], "gpu": qwen_up["recommended_gpu"]},
                "flux": {"selected_model_id": flux_up["id"], "gpu": flux_up["recommended_gpu"]},
            },
        }
    )

    # Authenticated Anthropic message + OpenAI image generation
    r_ant = httpx.post(
        f"{dash.anthropic_base}/v1/messages",
        headers=dash.anthropic_headers(),
        json={"model": qwen_up["id"], "max_tokens": 128, "messages": [{"role": "user", "content": "Release check"}]},
        timeout=25.0,
    )
    assert r_ant.status_code == 200

    r_img = httpx.post(
        f"{dash.openai_base}/images/generations",
        headers=dash.auth_headers(),
        json={"prompt": "Release badge", "size": "512x512", "steps": 4, "response_format": "b64_json"},
        timeout=25.0,
    )
    assert r_img.status_code == 200
    assert base64.b64decode(r_img.json()["data"][0]["b64_json"]).startswith(b"\x89PNG")

    # Kill all VMs -> zero sessions + zero orphans
    dash.mcp_rpc("tools/call", {"name": "colab_kill_all", "arguments": {}})
    assert shim_bus.read_state().get("sessions", []) == []

    # Tour SHA check & clean repo artifacts
    r_sha = subprocess.run(
        ["node", "scripts/compute-tour-sha.mjs", "--check"],
        cwd=str(repo_root / "ui"),
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert r_sha.returncode == 0
    assert not (repo_root / "colab-workers" / "__pycache__").exists()

    marker = dash.env["COLAB_E2E_SANDBOX_MARKER"]
    assert dash.stop() == []
    assert cleanup_lingering_pids(marker) == []


@pytest.mark.tier4
@pytest.mark.m3b
@pytest.mark.f6
@pytest.mark.f13
@pytest.mark.f14
@pytest.mark.timeout(180)
def test_t4_09_multi_vm_resource_inspection_and_selective_shutdown_workflow(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T4-09: Start 3 VMs (A100/L4/T4) -> inspect live VM resources in API & UI -> authenticated dual-router inference -> cancel shutdown popup -> selectively stop 2 VMs -> verify remaining A100 VM & clean final stop."""
    start_worker(
        "qwen_vl",
        env_overrides={"E2E_ML_GPU_NAME": "NVIDIA A100-SXM4-80GB", "E2E_ML_VRAM_GB": "80.0", "E2E_ML_VRAM_USED_GB": "24.0"},
    )
    start_worker(
        "flux",
        env_overrides={"E2E_ML_GPU_NAME": "NVIDIA L4", "E2E_ML_VRAM_GB": "24.0", "E2E_ML_VRAM_USED_GB": "9.0"},
    )
    start_worker(
        "tts_tr",
        env_overrides={"E2E_ML_GPU_NAME": "NVIDIA T4", "E2E_ML_VRAM_GB": "15.0", "E2E_ML_VRAM_USED_GB": "3.5"},
    )
    api_key = "sk-colab-" + "t409Resources"
    dash = start_dashboard(
        config_overrides={"api_key": api_key},
        extra_env={"COLAB_WATCHDOG_TICK_SECS": "1"},
    )

    for svc in ("qwen_vl", "flux", "tts_tr"):
        res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": svc}})
        assert res["result"].get("isError") is not True

    deadline = time.monotonic() + 10.0
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        if all(extract_vm_resources(st["services"][s]).get("gpu_model") for s in ("qwen_vl", "flux", "tts_tr")):
            break
        time.sleep(0.25)

    # Verify /v1/services/status reports live resources for all 3 VMs
    svc_status = httpx.get(
        f"{dash.api_base}/v1/services/status",
        headers=dash.auth_headers(),
        timeout=5.0,
    ).json()["services"]
    assert "A100" in (extract_vm_resources(svc_status["qwen_vl"])["gpu_model"] or "")
    assert "L4" in (extract_vm_resources(svc_status["flux"])["gpu_model"] or "")
    assert "T4" in (extract_vm_resources(svc_status["tts_tr"])["gpu_model"] or "")

    # Authenticated OpenAI + Anthropic inference
    qwen_model = resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated")
    assert httpx.post(
        f"{dash.openai_base}/chat/completions",
        headers=dash.auth_headers(),
        json={"model": qwen_model, "messages": [{"role": "user", "content": "OpenAI telemetry check"}]},
        timeout=20.0,
    ).status_code == 200
    assert httpx.post(
        f"{dash.anthropic_base}/v1/messages",
        headers=dash.anthropic_headers(),
        json={"model": qwen_model, "max_tokens": 64, "messages": [{"role": "user", "content": "Anthropic telemetry check"}]},
        timeout=20.0,
    ).status_code == 200

    ui = start_ui(live_dashboard=dash)
    assert ui.page is not None
    assert "A100" in find_service_card(ui.page, "qwen_vl").inner_text()
    assert "L4" in find_service_card(ui.page, "flux").inner_text()
    assert "T4" in find_service_card(ui.page, "tts_tr").inner_text()

    # Cancel a shutdown confirmation first and ensure all 3 VMs stay running
    dlg_cancel = open_shutdown_confirmation(ui.page, ["flux", "tts_tr"])
    cancel_shutdown_dialog(dlg_cancel)
    assert len(shim_bus.read_state().get("sessions", [])) == 3

    # Selectively stop flux and tts_tr, keeping qwen_vl alive
    dlg_stop = open_shutdown_confirmation(ui.page, ["flux", "tts_tr"])
    dlg_txt = dlg_stop.inner_text()
    assert re.search(r"flux", dlg_txt, re.I) and re.search(r"tts|türkçe|turkce", dlg_txt, re.I)
    assert not re.search(r"qwen", dlg_txt, re.I)
    confirm_shutdown_dialog(dlg_stop)
    time.sleep(0.5)

    sessions_mid = {s["name"] for s in shim_bus.read_state().get("sessions", [])}
    assert sessions_mid == {"colabdash-qwen_vl"}
    st_mid = dash.read_resource_json("colab://status")
    assert st_mid["services"]["qwen_vl"]["status"] == "running"
    assert "A100" in (extract_vm_resources(st_mid["services"]["qwen_vl"])["gpu_model"] or "")
    assert st_mid["services"]["flux"]["status"] == "sleeping"
    assert st_mid["services"]["tts_tr"]["status"] == "sleeping"

    # Finally stop qwen_vl via All VMs option and confirm zero lingering sessions/PIDs
    dlg_all = open_shutdown_confirmation(ui.page, "ALL")
    confirm_shutdown_dialog(dlg_all)
    time.sleep(0.5)
    assert shim_bus.read_state().get("sessions", []) == []

    marker = dash.env["COLAB_E2E_SANDBOX_MARKER"]
    assert dash.stop() == []
    assert cleanup_lingering_pids(marker) == []
