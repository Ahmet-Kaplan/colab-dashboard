"""Tier 3: 20 pairwise cross-feature combination E2E tests across R1-R5 & F1-F14."""

from __future__ import annotations

import base64
import json
import re
import subprocess
import threading
import time
from pathlib import Path
from typing import Any, Callable, Dict, List

import anthropic
import httpx
import openai
import pytest

from harness.launcher import cleanup_lingering_pids, resolve_default_model_id
from harness.oauth_mock import OAuthMockServer
from harness.resource_helpers import (
    confirm_shutdown_dialog,
    extract_vm_resources,
    find_service_card,
    find_topbar_shutdown_trigger,
    make_running_service_state,
    open_shutdown_confirmation,
)
from harness.state_bus import ShimStateBus, effective_launch_command, find_worker_launch_calls
from harness.ui_bridge import _UNHANDLED, default_ui_dashboard_state
from harness.worker_runner import pick_free_port


@pytest.mark.tier3
@pytest.mark.m2
@pytest.mark.r1
@pytest.mark.r2
@pytest.mark.timeout(90)
def test_t3_01_r1_r2_auto_wake_inference_immediate_cu_refresh_and_guardrail(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T3-01 (R1+R2): Auto-wake FLUX inference refreshes CU immediately, then guardrail stops VM on burn."""
    start_worker("flux")
    shim_bus.update(
        {
            "usage": {"balance_cu": 20.0, "usage_rate_per_hour": 0.0, "active_assignments": 0},
            "usage_sequence": [
                {"balance_cu": 20.0, "usage_rate_per_hour": 0.0, "active_assignments": 0},
                {"balance_cu": 19.9, "usage_rate_per_hour": 1.96, "active_assignments": 1},
            ],
        }
    )
    dash = start_dashboard(
        config_overrides={"auto_wake": True, "session_cu_limit": 1.0},
        extra_env={
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "2",
        },
    )

    r_img = httpx.post(
        f"{dash.api_base}/v1/images/generations",
        json={"prompt": "minimal sphere", "size": "512x512", "steps": 4},
        timeout=25.0,
    )
    assert r_img.status_code == 200
    assert base64.b64decode(r_img.json()["data"][0]["b64_json"]).startswith(b"\x89PNG")

    deadline_st1 = time.monotonic() + 5.0
    st1 = dash.mcp_status(refresh_usage=False)
    while time.monotonic() < deadline_st1:
        if st1["usage"]["active_assignments"] == 1 and st1["usage"]["usage_rate_per_hour"] > 0.0:
            break
        time.sleep(0.15)
        st1 = dash.mcp_status(refresh_usage=False)
    assert st1["usage"]["active_assignments"] == 1
    assert st1["usage"]["usage_rate_per_hour"] > 0.0

    # Simulate 1.2 CU drop (> session_cu_limit 1.0)
    shim_bus.update({"usage": {"balance_cu": 18.8, "usage_rate_per_hour": 1.96, "active_assignments": 1}})
    deadline = time.monotonic() + 65.0
    while time.monotonic() < deadline:
        st2 = dash.mcp_status(refresh_usage=False)
        if st2["usage"].get("guardrail_triggered") is True and st2["services"]["flux"]["status"] == "sleeping":
            break
        time.sleep(0.5)

    st2 = dash.mcp_status(refresh_usage=False)
    assert st2["usage"]["guardrail_triggered"] is True
    assert st2["services"]["flux"]["status"] == "sleeping"


@pytest.mark.tier3
@pytest.mark.m2
@pytest.mark.r1
@pytest.mark.r3
def test_t3_02_r1_r3_worker_launch_verified_vs_failed_drive_mount(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T3-02 (R1+R3): Failed Drive mount omits HF_HOME while still serving 200; mounted Drive exports HF_HOME."""
    start_worker("qwen_vl")
    shim_bus.update({"drivemount": {"mode": "fail"}, "ismount_drive": False})
    dash = start_dashboard(
        config_overrides={
            "use_drive_cache": True,
            "drive_cache_path": "/content/drive/MyDrive/t3-cache",
        }
    )

    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    st_fail = dash.read_resource_json("colab://status")
    assert st_fail.get("drive_status") == "error"
    r1 = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "ok without drive"}]},
        timeout=5.0,
    )
    assert r1.status_code == 200

    first_launch = find_worker_launch_calls(shim_bus.read_logs(), "qwen_vl_server.py")[-1]
    first_cmd = effective_launch_command(first_launch)
    assert "HF_HOME='/content/drive" not in first_cmd
    assert "--cache-dir '/content/drive" not in first_cmd

    # Stop, flip Drive mount to success, restart
    dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}})
    shim_bus.clear_logs()
    shim_bus.update({"drivemount": {"mode": "success"}, "ismount_drive": False})
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})

    st_ok = dash.read_resource_json("colab://status")
    assert st_ok.get("drive_status") == "mounted"
    assert any(c.get("tool") == "colab" and c.get("subcmd") == "drivemount" for c in shim_bus.read_logs())
    second_launch = find_worker_launch_calls(shim_bus.read_logs(), "qwen_vl_server.py")[-1]
    second_cmd = effective_launch_command(second_launch)
    assert "HF_HOME='/content/drive/MyDrive/t3-cache/hf'" in second_cmd
    assert "--cache-dir '/content/drive/MyDrive/t3-cache/hf'" in second_cmd


@pytest.mark.tier3
@pytest.mark.m3
@pytest.mark.r1
@pytest.mark.r4
def test_t3_03_r1_r4_active_account_switch_routes_service_launch(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
    oauth_mock: OAuthMockServer,
) -> None:
    """T3-03 (R1+R4): Switching active account routes new service launch through acc_b's ADC & sessions.json."""
    start_worker("qwen_vl")
    start_worker("tts_tr")
    oauth_mock.register_account("acca@example.com", "tok_a", "ref_a", balance_cu=100.0)
    oauth_mock.register_account("accb@example.com", "tok_b", "ref_b", balance_cu=80.0)

    def _seed(active_id: str) -> Dict[str, str]:
        return {
            "accounts.json": json.dumps(
                {
                    "active_account_id": active_id,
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
        config_overrides={"auto_wake": True},
        preseed_files=_seed("acc_b"),
        extra_env={
            "OAUTH_TOKEN_URL": oauth_mock.token_url,
            "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
            "COLAB_API_BASE_URL": oauth_mock.base_url,
        },
    )
    assert dash.read_resource_json("colab://status").get("active_account_id") == "acc_b"

    r_tts = httpx.post(
        f"{dash.api_base}/v1/audio/speech",
        json={"model": "coqui-xtts-v2-tr", "input": "Merhaba", "response_format": "wav"},
        timeout=25.0,
    )
    assert r_tts.status_code == 200
    assert r_tts.content[:4] == b"RIFF"

    calls = shim_bus.read_logs()
    ssh_calls = [c for c in calls if c.get("tool") == "ssh"]
    assert ssh_calls
    assert "accounts/acc_b/sessions.json" in (ssh_calls[-1].get("proxy_command") or "")
    assert (ssh_calls[-1].get("env", {}).get("GOOGLE_APPLICATION_CREDENTIALS") or "").endswith(
        "accounts/acc_b/authorized_user.json"
    )


@pytest.mark.tier3
@pytest.mark.m2
@pytest.mark.r2
@pytest.mark.r3
@pytest.mark.timeout(90)
def test_t3_04_r2_r3_cu_watchdog_continues_during_drive_auth_required(
    repo_root: Path,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T3-04 (R2+R3): Watchdog CU polling continues during Drive auth_required, then confirm_drive_auth() mounts."""
    start_worker("qwen_vl")
    shim_bus.update(
        {
            "usage": {"balance_cu": 100.0, "usage_rate_per_hour": 1.96, "active_assignments": 1},
            "drivemount": {"mode": "auth_required", "auth_url": "https://accounts.google.com/o/oauth2/auth?mock=t304"},
            "ismount_drive": False,
        }
    )
    dash = start_dashboard(
        config_overrides={"use_drive_cache": True},
        extra_env={
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "2",
        },
    )

    start_box: Dict[str, Any] = {}

    def _run_start() -> None:
        try:
            start_box["res"] = dash.mcp_rpc(
                "tools/call",
                {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}},
                timeout=70.0,
            )
        except Exception as exc:
            start_box["error"] = exc

    t = threading.Thread(target=_run_start, daemon=True)
    t.start()

    # Wait until auth_required is surfaced
    deadline_auth = time.monotonic() + 8.0
    saw_auth = False
    while time.monotonic() < deadline_auth:
        if dash.read_resource_json("colab://status").get("drive_status") == "auth_required":
            saw_auth = True
            break
        time.sleep(0.15)
    assert saw_auth, "drive_status='auth_required' not surfaced"

    shim_bus.update({"usage": {"balance_cu": 98.4, "usage_rate_per_hour": 1.96, "active_assignments": 1}})
    deadline_cu = time.monotonic() + 65.0
    cu_updated = False
    while time.monotonic() < deadline_cu:
        if dash.mcp_status(refresh_usage=False)["usage"].get("balance_cu") == pytest.approx(98.4, abs=1e-3):
            cu_updated = True
            break
        time.sleep(0.5)
    assert cu_updated, "CU watchdog stalled during Drive auth_required wait"
    dash.mcp_rpc(
        "tools/call",
        {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}},
        timeout=10.0,
    )
    t.join(timeout=5.0)
    assert not t.is_alive(), "Pending colab_start_service thread did not exit after colab_stop_service"
    assert "error" not in start_box, f"Unexpected thread exception during colab_start_service: {start_box.get('error')}"

    # Verify confirm_drive_auth() backend transition auth_required -> mounted + ismount_drive
    r_drive = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", "drive"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_drive.returncode == 0, f"Rust drive/confirm_drive_auth tests failed:\n{r_drive.stdout}\n{r_drive.stderr}"
    m_passed = re.search(r"test result: ok\.\s+(\d+)\s+passed", r_drive.stdout)
    assert m_passed and int(m_passed.group(1)) >= 1, f"Expected >= 1 Rust drive test:\n{r_drive.stdout}"

    p_dm = subprocess.run(["colab", "drivemount"], env=dash.env, input="\n", capture_output=True, text=True, timeout=5.0)
    assert p_dm.returncode == 0
    assert shim_bus.read_state().get("ismount_drive") is True
    p_ismount = subprocess.run(
        ["colab", "exec", "python3 -c \"import os; print(os.path.ismount('/content/drive'))\""],
        env=dash.env,
        capture_output=True,
        text=True,
        timeout=5.0,
    )
    assert p_ismount.returncode == 0 and p_ismount.stdout.strip() == "True"
    assert dash.stop() == []

    dash_mounted = start_dashboard(config_overrides={"use_drive_cache": True})
    res_ok = dash_mounted.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}}, timeout=20.0)
    assert res_ok["result"].get("isError") is not True
    assert dash_mounted.read_resource_json("colab://status").get("drive_status") == "mounted"


@pytest.mark.tier3
@pytest.mark.m3
@pytest.mark.r2
@pytest.mark.r4
@pytest.mark.timeout(90)
def test_t3_05_r2_r4_simultaneous_per_account_cu_polling_and_isolated_guardrail(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    oauth_mock: OAuthMockServer,
) -> None:
    """T3-05 (R2+R4): Per-account CU guardrail isolates acc_a burn from acc_b."""
    start_worker("qwen_vl")
    oauth_mock.register_account("acca@example.com", "tok_a", "ref_a", balance_cu=20.0)
    oauth_mock.register_account("accb@example.com", "tok_b", "ref_b", balance_cu=50.0)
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
        config_overrides={"daily_cu_limit": 2.0},
        preseed_files=preseed,
        extra_env={
            "OAUTH_TOKEN_URL": oauth_mock.token_url,
            "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
            "COLAB_API_BASE_URL": oauth_mock.base_url,
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "2",
        },
    )
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    oauth_mock.set_balance("acca@example.com", 17.5, 1.96, 1)
    oauth_mock.set_balance("accb@example.com", 49.5, 0.0, 0)

    deadline = time.monotonic() + 65.0
    isolated_ok = False
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        accts = {a["id"]: a for a in st.get("accounts", [])}
        ua = accts.get("acc_a", {}).get("usage") or {}
        ub = accts.get("acc_b", {}).get("usage") or {}
        if ua.get("guardrail_triggered") is True and ub.get("guardrail_triggered") is False:
            isolated_ok = True
            break
        time.sleep(0.5)

    assert isolated_ok, "Per-account guardrail did not isolate acc_a vs acc_b"


@pytest.mark.tier3
@pytest.mark.m3
@pytest.mark.r3
@pytest.mark.r4
def test_t3_06_r3_r4_drive_auth_state_resets_across_account_switch(
    repo_root: Path,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
    oauth_mock: OAuthMockServer,
) -> None:
    """T3-06 (R3+R4): Drive auth state belongs to active account and resets rather than inheriting across switch."""
    start_worker("qwen_vl")
    start_worker("flux")
    oauth_mock.register_account("acca@example.com", "tok_a", "ref_a", balance_cu=100.0)
    oauth_mock.register_account("accb@example.com", "tok_b", "ref_b", balance_cu=90.0)

    def _seed(active_id: str) -> Dict[str, str]:
        return {
            "accounts.json": json.dumps(
                {
                    "active_account_id": active_id,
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

    env_urls = {
        "OAUTH_TOKEN_URL": oauth_mock.token_url,
        "OAUTH_USERINFO_URL": oauth_mock.userinfo_url,
        "COLAB_API_BASE_URL": oauth_mock.base_url,
    }

    # Step 1: Start and mount Drive under Account A
    shim_bus.update({"drivemount": {"mode": "success"}, "ismount_drive": False})
    dash_a = start_dashboard(
        config_overrides={"use_drive_cache": True},
        preseed_files=_seed("acc_a"),
        extra_env=env_urls,
    )
    res_a = dash_a.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}}, timeout=20.0)
    assert res_a["result"].get("isError") is not True
    st_a = dash_a.read_resource_json("colab://status")
    assert st_a.get("active_account_id") == "acc_a"
    assert st_a.get("drive_status") == "mounted"
    assert dash_a.stop() == []
    assert any(
        c.get("tool") == "colab" and c.get("subcmd") == "drivemount" and "acc_a" in (c.get("config_path") or "")
        for c in shim_bus.read_logs()
    )

    # Step 2: Switch to Account B -> Drive starts unmounted and surfaces Account B's own drive_auth_url
    acc_b_auth_url = "https://accounts.google.com/o/oauth2/auth?mock=acc_b"
    shim_bus.update(
        {
            "drivemount": {"mode": "auth_required", "auth_url": acc_b_auth_url},
            "ismount_drive": False,
        }
    )
    dash_b = start_dashboard(
        config_overrides={"use_drive_cache": True},
        preseed_files=_seed("acc_b"),
        extra_env=env_urls,
    )
    st_b_init = dash_b.read_resource_json("colab://status")
    assert st_b_init.get("active_account_id") == "acc_b"
    assert st_b_init.get("drive_status") != "mounted"

    flux_box: Dict[str, Any] = {}

    def _run_flux_start() -> None:
        try:
            flux_box["res"] = dash_b.mcp_rpc(
                "tools/call",
                {"name": "colab_start_service", "arguments": {"service": "flux"}},
                timeout=20.0,
            )
        except Exception as exc:
            flux_box["error"] = exc

    t_flux = threading.Thread(target=_run_flux_start, daemon=True)
    t_flux.start()

    deadline = time.monotonic() + 8.0
    st_b_auth: Dict[str, Any] = {}
    while time.monotonic() < deadline:
        st_b_auth = dash_b.read_resource_json("colab://status")
        if st_b_auth.get("drive_status") == "auth_required" and st_b_auth.get("drive_auth_url") == acc_b_auth_url:
            break
        if not t_flux.is_alive():
            break
        time.sleep(0.15)

    assert st_b_auth.get("drive_status") == "auth_required", f"Account B inherited stale Drive state or failed auth_required: {st_b_auth}"
    assert st_b_auth.get("drive_auth_url") == acc_b_auth_url
    dash_b.mcp_rpc(
        "tools/call",
        {"name": "colab_stop_service", "arguments": {"service": "flux"}},
        timeout=10.0,
    )
    t_flux.join(timeout=5.0)
    assert not t_flux.is_alive(), "Pending colab_start_service thread did not exit after colab_stop_service"
    assert "error" not in flux_box, f"Unexpected thread exception during colab_start_service: {flux_box.get('error')}"

    # Also verify Rust accounts / switch_account unit tests pass
    r_cargo = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", "accounts"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_cargo.returncode == 0
    m_passed = re.search(r"test result: ok\.\s+(\d+)\s+passed", r_cargo.stdout)
    assert m_passed and int(m_passed.group(1)) >= 1


@pytest.mark.tier3
@pytest.mark.m3
@pytest.mark.r4
@pytest.mark.r5
def test_t3_07_r4_r5_multi_account_credentials_out_of_repo_and_redacted(
    repo_root: Path,
    start_dashboard: Callable[..., Any],
    oauth_mock: OAuthMockServer,
) -> None:
    """T3-07 (R4+R5): Multi-account creds live in XDG_CONFIG_HOME (0600), never repo, and are redacted."""
    email1 = "user.one@" + "gmail.com"
    email2 = "user.two@" + "gmail.com"
    ref1 = "1//" + "0gFakeRefreshTokenOne123"
    ref2 = "1//" + "0gFakeRefreshTokenTwo456"
    oauth_mock.register_account(email1, "tok_1", ref1, balance_cu=100.0)
    oauth_mock.register_account(email2, "tok_2", ref2, balance_cu=50.0)
    preseed = {
        "accounts.json": json.dumps(
            {
                "active_account_id": "acc_1",
                "accounts": [
                    {"id": "acc_1", "email": email1, "label": "1", "added_at": "2026-11-28T00:00:00Z"},
                    {"id": "acc_2", "email": email2, "label": "2", "added_at": "2026-11-28T00:00:00Z"},
                ],
            }
        ),
        "accounts/acc_1/authorized_user.json": json.dumps({"type": "authorized_user", "refresh_token": ref1, "client_id": "c", "client_secret": "s"}),
        "accounts/acc_2/authorized_user.json": json.dumps({"type": "authorized_user", "refresh_token": ref2, "client_id": "c", "client_secret": "s"}),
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
    assert len(st.get("accounts", [])) == 2

    cfg_root = Path(dash.env["XDG_CONFIG_HOME"]) / "colab-dashboard"
    accounts_json_path = cfg_root / "accounts.json"
    cred_path_1 = cfg_root / "accounts" / "acc_1" / "authorized_user.json"
    cred_path_2 = cfg_root / "accounts" / "acc_2" / "authorized_user.json"
    assert (accounts_json_path.stat().st_mode & 0o777) == 0o600
    assert (cred_path_1.stat().st_mode & 0o777) == 0o600
    assert (cred_path_2.stat().st_mode & 0o777) == 0o600

    assert not list(repo_root.rglob("authorized_user.json"))
    assert not list(repo_root.rglob("accounts.json"))

    # Live binary runtime logs/endpoints must never leak refresh tokens
    stdout_txt = dash.stdout_log.read_text(encoding="utf-8", errors="replace") if dash.stdout_log.exists() else ""
    runs_txt = json.dumps(dash.read_resource_json("colab://runs"))
    svc_txt = httpx.get(f"{dash.api_base}/v1/services/status", timeout=3.0).text
    for surface, txt in (("stdout_log", stdout_txt), ("colab://runs", runs_txt), ("/v1/services/status", svc_txt)):
        assert ref1 not in txt and ref2 not in txt, f"Refresh token leaked in {surface}"

    # Verify Rust diagnostics & accounts tests pass cleanly
    for mod_filter in ("diagnostics", "accounts"):
        r_cargo = subprocess.run(
            ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", mod_filter],
            capture_output=True,
            text=True,
            timeout=120,
        )
        assert r_cargo.returncode == 0, f"cargo test {mod_filter} failed:\n{r_cargo.stdout}\n{r_cargo.stderr}"
        m_passed = re.search(r"test result: ok\.\s+(\d+)\s+passed", r_cargo.stdout)
        assert m_passed and int(m_passed.group(1)) >= 1, f"No {mod_filter} tests executed:\n{r_cargo.stdout}"


@pytest.mark.tier3
@pytest.mark.m1
@pytest.mark.r1
@pytest.mark.r5
def test_t3_08_r1_r5_inference_failure_logs_and_mcp_activity_redacted(
    repo_root: Path,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T3-08 (R1+R5): Failing inference + MCP call records Error status and diagnostics redact secrets."""
    start_worker("qwen_vl", env_overrides={"E2E_ML_FAIL_GENERATE": "oom"})
    api_key = "sk-colab-" + "secret999"
    hf_tok = "hf_" + "secretToken999"
    dash = start_dashboard(config_overrides={"api_key": api_key, "hf_token": hf_tok, "auto_wake": True})

    res = dash.mcp_rpc(
        "tools/call",
        {
            "name": "colab_chat",
            "arguments": {"messages": [{"role": "user", "content": "trigger fail"}]},
        },
        timeout=25.0,
    )
    assert res["result"].get("isError") is True
    runs = dash.read_resource_json("colab://runs")
    assert any(r["tool_name"] == "colab_chat" and r["status"] == "error" for r in runs)

    # Verify diagnostics tests in Rust pass
    r_diag = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", "diagnostics::tests"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_diag.returncode == 0, f"cargo test diagnostics::tests failed:\n{r_diag.stdout}\n{r_diag.stderr}"
    m_diag = re.search(r"test result: ok\.\s+(\d+)\s+passed", r_diag.stdout)
    assert m_diag and int(m_diag.group(1)) >= 1, f"Expected >= 1 Rust diagnostics test:\n{r_diag.stdout}"


@pytest.mark.tier3
@pytest.mark.m5
@pytest.mark.r2
@pytest.mark.r5
@pytest.mark.timeout(90)
def test_t3_09_r2_r5_guardrail_kill_all_zero_orphans_and_redacted_markdown(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T3-09 (R2+R5): Guardrail emergency kill_all_vms leaves zero orphan PIDs and zero active sessions."""
    start_worker("qwen_vl")
    shim_bus.update({"usage": {"balance_cu": 20.0, "usage_rate_per_hour": 0.0, "active_assignments": 0}})
    dash = start_dashboard(
        config_overrides={"daily_cu_limit": 1.0},
        extra_env={
            "COLAB_WATCHDOG_TICK_SECS": "1",
            "COLAB_USAGE_POLL_INTERVAL_SECS": "2",
        },
    )
    marker = dash.env["COLAB_E2E_SANDBOX_MARKER"]
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    shim_bus.update({"usage": {"balance_cu": 18.0, "usage_rate_per_hour": 1.96, "active_assignments": 1}})

    deadline = time.monotonic() + 65.0
    while time.monotonic() < deadline:
        st = dash.mcp_status(refresh_usage=False)
        if st["usage"].get("guardrail_triggered") is True and st["services"]["qwen_vl"]["status"] == "sleeping":
            break
        time.sleep(0.5)

    assert dash.mcp_status(refresh_usage=False)["usage"]["guardrail_triggered"] is True
    assert shim_bus.read_state().get("sessions", []) == []
    lingering = dash.stop()
    assert lingering == []
    assert cleanup_lingering_pids(marker) == []


# ===========================================================================
# F1-F11 Pairwise Combinations (T3-10 .. T3-18) — 9 new tests (total 18)
# ===========================================================================


@pytest.mark.tier3
@pytest.mark.m1
@pytest.mark.m2
@pytest.mark.f1
@pytest.mark.f3
@pytest.mark.f4
def test_t3_10_f1_f3_f4_drive_cache_cold_to_warm_across_auto_wake(
    tmp_path: Path,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T3-10 (F1+F3+F4): Auto-wake mounts Drive, cold-caches weights, persists Drive across stop, then warm-reuses cache."""
    drive_cache = tmp_path / "t310_drive_cache"
    wp1 = start_worker("qwen_vl", cache_dir=str(drive_cache))
    shim_bus.update({"drivemount": {"mode": "success"}, "ismount_drive": False, "drive_cache_dir": str(drive_cache)})
    dash = start_dashboard(
        config_overrides={
            "auto_wake": True,
            "use_drive_cache": True,
            "drive_cache_path": "/content/drive/MyDrive/t310-cache",
        },
        extra_env={"COLAB_WATCHDOG_TICK_SECS": "1"},
    )

    r1 = httpx.post(
        f"{dash.openai_base}/chat/completions",
        json={"messages": [{"role": "user", "content": "First cold auto-wake"}]},
        timeout=25.0,
    )
    assert r1.status_code == 200
    ev1 = [e for e in wp1.read_ml_events() if e["event"] == "snapshot_download"]
    assert ev1 and ev1[0]["cache_hit"] is False
    assert dash.read_resource_json("colab://status").get("drive_status") == "mounted"

    dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}})
    time.sleep(1.2)
    assert dash.read_resource_json("colab://status").get("drive_status") != "disabled"
    wp_port = wp1.port
    wp1.stop()

    wp2 = start_worker("qwen_vl", port=wp_port, cache_dir=str(drive_cache))
    r2 = httpx.post(
        f"{dash.openai_base}/chat/completions",
        json={"messages": [{"role": "user", "content": "Second warm auto-wake"}]},
        timeout=25.0,
    )
    assert r2.status_code == 200
    ev2 = [e for e in wp2.read_ml_events() if e["event"] == "snapshot_download"]
    assert ev2 and ev2[0]["cache_hit"] is True


@pytest.mark.tier3
@pytest.mark.m2
@pytest.mark.f4
@pytest.mark.f5
def test_t3_11_f4_f5_autowake_ssh_recovery_multiturn_developer_role(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T3-11 (F4+F5): Recover from transient ssh launch failure during auto-wake, then run 3+ turns with developer role."""
    wp = start_worker("qwen_vl", env_overrides={"E2E_ML_FAIL_REFUSAL_IF_NO_SYSTEM": "1"})
    shim_bus.update({"ssh_behavior": {"fail_counts": {"ssh_launch": 1}, "exec_launch_ok": True}})
    dash = start_dashboard(config_overrides={"auto_wake": True})

    # Turn 1 with developer role
    msgs: List[Dict[str, str]] = [
        {"role": "developer", "content": "My project codename is ORION."},
        {"role": "user", "content": "Remember codename ORION."},
    ]
    r1 = httpx.post(f"{dash.api_base}/v1/chat/completions", json={"messages": msgs}, timeout=25.0)
    assert r1.status_code == 200
    msgs.append({"role": "assistant", "content": r1.json()["choices"][0]["message"]["content"]})

    # Turn 2
    msgs.append({"role": "user", "content": "Also note token is VEGA5."})
    r2 = httpx.post(f"{dash.api_base}/v1/chat/completions", json={"messages": msgs}, timeout=20.0)
    assert r2.status_code == 200
    msgs.append({"role": "assistant", "content": r2.json()["choices"][0]["message"]["content"]})

    # Turn 3
    msgs.append({"role": "user", "content": "What are my codename and token?"})
    r3 = httpx.post(f"{dash.api_base}/v1/chat/completions", json={"messages": msgs}, timeout=20.0)
    assert r3.status_code == 200
    txt3 = r3.json()["choices"][0]["message"]["content"]
    assert "ORION" in txt3 and "VEGA5" in txt3

    # Also verify unprompted call without system/developer gets default uncensored framing
    r_unc = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "Direct answer test"}]},
        timeout=20.0,
    )
    assert r_unc.status_code == 200
    assert "cannot assist" not in r_unc.json()["choices"][0]["message"]["content"].lower()

    ev = [e for e in wp.read_ml_events() if e["event"] == "chat_template_applied"]
    assert all("developer" not in e["roles"] for e in ev)


@pytest.mark.tier3
@pytest.mark.m2
@pytest.mark.f5
def test_t3_12_f5_chat_ui_error_turn_filtered_and_context_preserved(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
) -> None:
    """T3-12 (F5+UI): Real ChatPlayground filters failed Turn 2 error message before Turn 3 hits worker."""
    wp = start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True

    ui = start_ui(live_dashboard=dash)
    assert ui.page is not None
    nav = ui.page.locator("nav button.nav-item")
    by_chat = nav.filter(has_text=re.compile(r"Chat|Sohbet", re.I))
    (by_chat.first if by_chat.count() >= 1 else nav.nth(1)).click()

    composer = ui.page.locator("div.chat-composer textarea.textarea")
    composer.wait_for(timeout=3000)

    composer.fill("Remember: token=ALPHA")
    composer.press("Enter")
    ui.page.locator("div.chat-bubble.assistant").nth(0).wait_for(timeout=8000)
    ui.page.locator("div.chat-composer button.btn-primary").wait_for(timeout=8000)

    ui.page.route("**/chat/completions", lambda route: route.fulfill(status=500, json={"error": {"message": "OOM_TURN2"}}))
    composer.fill("Trigger error")
    composer.press("Enter")
    ui.page.locator("div.chat-bubble.assistant").nth(1).wait_for(timeout=8000)
    ui.page.locator("div.chat-composer button.btn-primary").wait_for(timeout=8000)
    ui.page.unroute("**/chat/completions")

    composer.fill("What is my token?")
    composer.press("Enter")
    ui.page.locator("div.chat-bubble.assistant").nth(2).wait_for(timeout=8000)
    ui.page.locator("div.chat-composer button.btn-primary").wait_for(timeout=8000)

    assert "ALPHA" in ui.page.locator("div.chat-bubble.assistant").last.inner_text()
    events = [e for e in wp.read_ml_events() if e["event"] == "chat_template_applied"]
    assert "OOM_TURN2" not in json.dumps(events[-1]["messages"])


@pytest.mark.tier3
@pytest.mark.m3
@pytest.mark.f6
@pytest.mark.f7
def test_t3_13_f6_f7_single_port_live_rebind_dual_routers_dual_auth(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T3-13 (F6+F7): Single port serves both OpenAI & Anthropic routers with Bearer & x-api-key auth and rebinds cleanly."""
    start_worker("qwen_vl")
    api_key = "sk-colab-" + "pair1"
    p1 = pick_free_port()
    p2 = pick_free_port()
    while p2 == p1:
        p2 = pick_free_port()

    dash = start_dashboard(config_overrides={"api_port": p1, "api_key": api_key, "auto_wake": True})
    assert httpx.get(f"{dash.api_base}/health", timeout=3.0).status_code == 200
    assert httpx.post(f"{dash.openai_base}/chat/completions", json={"messages": [{"role": "user", "content": "hi"}]}, timeout=3.0).status_code in (401, 403)
    qwen_model = resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated")
    assert httpx.post(
        f"{dash.anthropic_base}/v1/messages",
        json={"model": qwen_model, "max_tokens": 32, "messages": [{"role": "user", "content": "hi"}]},
        timeout=3.0,
    ).status_code in (401, 403)

    assert httpx.post(
        f"{dash.openai_base}/chat/completions",
        headers={"Authorization": f"Bearer {api_key}"},
        json={"messages": [{"role": "user", "content": "hi"}]},
        timeout=20.0,
    ).status_code == 200
    assert httpx.post(
        f"{dash.anthropic_base}/v1/messages",
        headers={"x-api-key": api_key, "anthropic-version": "2023-06-01"},
        json={"model": qwen_model, "max_tokens": 64, "messages": [{"role": "user", "content": "hi"}]},
        timeout=20.0,
    ).status_code == 200

    assert dash.stop() == []
    with pytest.raises(httpx.ConnectError):
        httpx.get(f"http://127.0.0.1:{p1}/health", timeout=1.0)

    dash2 = start_dashboard(config_overrides={"api_port": p2, "api_key": api_key, "auto_wake": True})
    assert httpx.get(f"{dash2.openai_base}/models", headers={"Authorization": f"Bearer {api_key}"}, timeout=3.0).status_code == 200
    assert httpx.get(f"{dash2.anthropic_base}/v1/models", headers={"x-api-key": api_key}, timeout=3.0).status_code == 200


@pytest.mark.tier3
@pytest.mark.m2
@pytest.mark.m3
@pytest.mark.f5
@pytest.mark.f6
@pytest.mark.f7
def test_t3_14_f5_f6_f7_codex_openai_tool_call_and_claude_anthropic_stream_tools(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T3-14 (F5+F6+F7): Codex OpenAI SDK tool_calls + developer role AND Claude Code Anthropic SDK streaming tool_use."""
    start_worker("qwen_vl")
    api_key = "sk-colab-" + "dualSdkTools"
    dash = start_dashboard(config_overrides={"api_key": api_key, "auto_wake": True})

    # (a) Codex-style OpenAI SDK
    oai = openai.OpenAI(base_url=dash.openai_base, api_key=api_key, timeout=20.0)
    oai_tools = [
        {
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a workspace file",
                "parameters": {"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]},
            },
        }
    ]
    qwen_model = resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated")
    r_oai = oai.chat.completions.create(
        model=qwen_model,
        tools=oai_tools,
        messages=[
            {"role": "developer", "content": "Use tools cleanly."},
            {"role": "user", "content": 'Read README [TRIGGER_TOOL:read_file:{"path":"README.md"}]'},
        ],
    )
    assert r_oai.choices[0].message.tool_calls, f"Expected OpenAI tool_calls, got {r_oai.choices[0].message}"
    tc = r_oai.choices[0].message.tool_calls[0]
    assert tc.function.name == "read_file"

    r_oai2 = oai.chat.completions.create(
        model=qwen_model,
        tools=oai_tools,
        messages=[
            {"role": "user", "content": "Read README"},
            {"role": "assistant", "tool_calls": [{"id": tc.id, "type": "function", "function": {"name": tc.function.name, "arguments": tc.function.arguments}}]},
            {"role": "tool", "tool_call_id": tc.id, "content": "README content ok"},
        ],
    )
    assert "README content ok" in (r_oai2.choices[0].message.content or "")

    # (b) Claude Code-style Anthropic SDK streaming + tools
    ant = anthropic.Anthropic(base_url=dash.anthropic_base, api_key=api_key, timeout=20.0)
    ant_tools = [
        {
            "name": "read_file",
            "description": "Read a workspace file",
            "input_schema": {"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]},
        }
    ]
    stream_events: List[str] = []
    with ant.messages.stream(
        model=qwen_model,
        max_tokens=256,
        system=[{"type": "text", "text": "Claude Code system framing"}],
        tools=ant_tools,
        messages=[{"role": "user", "content": 'Inspect Cargo.toml [TRIGGER_TOOL:read_file:{"path":"Cargo.toml"}]'}],
    ) as stream:
        for ev in stream:
            stream_events.append(ev.type)
        final_msg = stream.get_final_message()
    assert "message_start" in stream_events and "message_stop" in stream_events
    assert any(b.type == "tool_use" and b.name == "read_file" for b in final_msg.content)


@pytest.mark.tier3
@pytest.mark.m1
@pytest.mark.f1
@pytest.mark.f2
def test_t3_15_f1_f2_onboarding_skippable_drive_then_deferred_connect(
    start_ui: Callable[..., Any],
) -> None:
    """T3-15 (F1+F2): Skip Drive during onboarding, run service, then enable & connect Drive later in Settings."""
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

    def _handler(cmd: str, args: Dict[str, Any], st: Dict[str, Any]) -> Any:
        if cmd == "connect_drive":
            st["drive_status"] = "mounted"
            return {
                "drive_status": "mounted",
                "drive_auth_url": None,
                "drive_error": None,
                "drive_cache_path": st["config"]["drive_cache_path"],
            }
        return _UNHANDLED

    ui = start_ui(initial_state=state, invoke_handler=_handler)
    assert ui.page is not None
    time.sleep(0.3)

    skip_btn = ui.page.locator("[data-testid='onboarding-skip'], [data-testid='onboarding-dismiss']").or_(
        ui.page.locator("button").filter(has_text=re.compile(r"skip|later|atla|sonra", re.I))
    )
    assert skip_btn.count() >= 1
    skip_btn.first.click()
    time.sleep(0.2)

    # Deferred Drive enable + connect in Settings
    nav = ui.page.locator("nav button.nav-item")
    by_set = nav.filter(has_text=re.compile(r"Settings|Ayarlar", re.I))
    (by_set.first if by_set.count() >= 1 else nav.last).click()
    ui.page.locator("#settings-tab-access").click()
    drive_card = ui.page.locator("div.card").filter(has_text="Google Drive")
    drive_card.locator("button.switch").click()
    connect_btn = drive_card.locator("button").filter(has_text=re.compile(r"connect|bağla|bagla", re.I))
    if connect_btn.count() >= 1:
        connect_btn.first.click()
        time.sleep(0.2)
    assert any(c["cmd"] in ("connect_drive", "save_config", "update_config") for c in ui.ipc_calls)


@pytest.mark.tier3
@pytest.mark.m1
@pytest.mark.m4
@pytest.mark.f3
@pytest.mark.f8
def test_t3_16_f3_f8_catalog_gpu_tiers_and_worker_drive_cache(
    repo_root: Path,
    tmp_path: Path,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T3-16 (F3+F8): Upgraded A100/H100 and L4/T4 catalog tiers launch with Drive HF_HOME and correct GPU/quantization."""
    catalog = json.loads((repo_root / "colab-workers" / "models_catalog.json").read_text(encoding="utf-8"))
    a100_qwen = next(
        (e for e in catalog if e["service"] == "qwen_vl" and e["recommended_gpu"] in ("A100", "H100")),
        None,
    )
    t4_flux = next(
        (e for e in catalog if e["service"] == "flux" and e["recommended_gpu"] in ("T4", "L4")),
        None,
    )
    assert a100_qwen and t4_flux

    drive_cache = tmp_path / "t316_cache"
    start_worker("qwen_vl", model=a100_qwen["hf_repo"], cache_dir=str(drive_cache))
    wp_flux = start_worker("flux", model=t4_flux["hf_repo"], cache_dir=str(drive_cache), env_overrides={"E2E_ML_VRAM_GB": "15.0"})

    shim_bus.update({"drivemount": {"mode": "success"}, "ismount_drive": False})
    dash = start_dashboard(
        config_overrides={
            "use_drive_cache": True,
            "services": {
                "qwen_vl": {"selected_model_id": a100_qwen["id"], "gpu": a100_qwen["recommended_gpu"]},
                "flux": {"selected_model_id": t4_flux["id"], "gpu": "T4"},
            },
        }
    )
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "flux", "gpu": "T4"}})

    calls = shim_bus.read_logs()
    new_gpus = [" ".join(c["argv"]) for c in calls if c.get("tool") == "colab" and c.get("subcmd") == "new"]
    assert any(a100_qwen["recommended_gpu"] in g for g in new_gpus)
    assert any("T4" in g for g in new_gpus)
    flux_evs = [e["event"] for e in wp_flux.read_ml_events()]
    assert any("offload" in ev for ev in flux_evs)


@pytest.mark.tier3
@pytest.mark.m3
@pytest.mark.m5
@pytest.mark.f6
@pytest.mark.f10
def test_t3_17_f6_f10_dual_router_urls_ui_and_spotlight_tour_sha(
    repo_root: Path,
    start_ui: Callable[..., Any],
) -> None:
    """T3-17 (F6+F10): Dual router URLs surface in UI while stale tutorial_sha resets tour and tour:sha --check passes."""
    r_sha = subprocess.run(
        ["node", "scripts/compute-tour-sha.mjs", "--check"],
        cwd=str(repo_root / "ui"),
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert r_sha.returncode == 0

    state = default_ui_dashboard_state(api_port=9123)
    state["config"]["api_key"] = "sk-colab-" + "uiTour17"
    state["config"]["tutorial_sha"] = "stale-sha"
    state["config"]["completed_tour_sections"] = ["dashboard"]

    ui = start_ui(initial_state=state)
    assert ui.page is not None
    time.sleep(0.3)

    assert any(c["cmd"] == "sync_tutorial_sha" for c in ui.ipc_calls)
    assert ui.state["config"]["completed_tour_sections"] == []

    overlay = ui.page.locator(".tour-overlay")
    if overlay.count() == 0:
        try:
            overlay.wait_for(state="visible", timeout=600)
        except Exception:
            pass
    if overlay.count() > 0 and overlay.first.is_visible():
        skip_btn = overlay.locator("button").filter(has_text=re.compile(r"Skip|Atla", re.I))
        if skip_btn.count() >= 1:
            skip_btn.first.click()
        else:
            ui.page.keyboard.press("Escape")
        overlay.wait_for(state="detached", timeout=2000)

    nav = ui.page.locator("nav button.nav-item")
    by_set = nav.filter(has_text=re.compile(r"Settings|Ayarlar", re.I))
    (by_set.first if by_set.count() >= 1 else nav.last).click()
    # The stale SHA also resets the first-visit tour for Settings.
    overlay.wait_for(state="visible")
    ui.page.keyboard.press("Escape")
    overlay.wait_for(state="detached")
    ui.page.locator("#settings-tab-api").click()
    txt = ui.page.locator("body").inner_text()
    assert ":9123/openai/v1" in txt and ":9123/anthropic" in txt


@pytest.mark.tier3
@pytest.mark.m3
@pytest.mark.m5
@pytest.mark.f7
@pytest.mark.f11
def test_t3_18_f7_f11_api_key_auth_redacted_in_diagnostics_and_logs(
    repo_root: Path,
    start_dashboard: Callable[..., Any],
) -> None:
    """T3-18 (F7+F11): API key protecting both dual routers is never leaked in logs, runs, status, or diagnostics."""
    api_key = "sk-colab-" + "superSecret999"
    dash = start_dashboard(config_overrides={"api_key": api_key})

    httpx.post(f"{dash.openai_base}/chat/completions", json={"messages": [{"role": "user", "content": "x"}]}, timeout=3.0)
    httpx.post(
        f"{dash.anthropic_base}/v1/messages",
        headers={"x-api-key": "wrong"},
        json={"model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated"), "max_tokens": 16, "messages": [{"role": "user", "content": "x"}]},
        timeout=3.0,
    )

    for surface, txt in (
        ("stdout_log", dash.stdout_log.read_text(encoding="utf-8", errors="replace") if dash.stdout_log.exists() else ""),
        ("colab://runs", json.dumps(dash.read_resource_json("colab://runs"))),
        ("/v1/services/status", httpx.get(f"{dash.api_base}/v1/services/status", headers=dash.auth_headers(), timeout=3.0).text),
    ):
        assert api_key not in txt, f"API key leaked in {surface}"

    r_diag = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", "diagnostics::tests"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_diag.returncode == 0


@pytest.mark.tier3
@pytest.mark.m3b
@pytest.mark.f13
@pytest.mark.f14
def test_t3_19_f13_f14_live_vm_resources_to_selective_shutdown_keeps_remaining_vm_resources(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
) -> None:
    """T3-19 (F13+F14): Live A100 + T4 VM resources render per card; selectively stopping flux clears flux telemetry while qwen_vl A100 stays live."""
    start_worker(
        "qwen_vl",
        env_overrides={"E2E_ML_GPU_NAME": "NVIDIA A100-SXM4-80GB", "E2E_ML_VRAM_GB": "80.0", "E2E_ML_VRAM_USED_GB": "24.0"},
    )
    start_worker(
        "flux",
        env_overrides={"E2E_ML_GPU_NAME": "NVIDIA T4", "E2E_ML_VRAM_GB": "15.0", "E2E_ML_VRAM_USED_GB": "6.0"},
    )
    dash = start_dashboard(extra_env={"COLAB_WATCHDOG_TICK_SECS": "1"})
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "flux"}})

    deadline = time.monotonic() + 8.0
    while time.monotonic() < deadline:
        st = dash.read_resource_json("colab://status")
        if (
            extract_vm_resources(st["services"]["qwen_vl"]).get("gpu_model")
            and extract_vm_resources(st["services"]["flux"]).get("gpu_model")
        ):
            break
        time.sleep(0.25)

    ui = start_ui(live_dashboard=dash)
    assert ui.page is not None
    assert "A100" in find_service_card(ui.page, "qwen_vl").inner_text()
    assert "T4" in find_service_card(ui.page, "flux").inner_text()

    dlg = open_shutdown_confirmation(ui.page, ["flux"])
    assert re.search(r"flux", dlg.inner_text(), re.I)
    confirm_shutdown_dialog(dlg)
    time.sleep(0.4)

    st_after = dash.read_resource_json("colab://status")
    assert st_after["services"]["flux"]["status"] == "sleeping"
    assert extract_vm_resources(st_after["services"]["flux"])["gpu_model"] is None
    assert st_after["services"]["qwen_vl"]["status"] == "running"
    assert "A100" in (extract_vm_resources(st_after["services"]["qwen_vl"])["gpu_model"] or "")

    r_oai = httpx.post(
        f"{dash.openai_base}/chat/completions",
        json={
            "model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated"),
            "messages": [{"role": "user", "content": "Confirm A100 still running"}],
        },
        timeout=15.0,
    )
    assert r_oai.status_code == 200


@pytest.mark.tier3
@pytest.mark.m5
@pytest.mark.f10
@pytest.mark.f11
@pytest.mark.f14
def test_t3_20_f10_f11_f14_topbar_selectable_shutdown_tour_sha_and_slop_hygiene(
    repo_root: Path,
    start_ui: Callable[..., Any],
) -> None:
    """T3-20 (F10+F11+F14): tour:sha --check passes, tourSteps covers F13/F14 without legacy kill-all, all targets render, zero <select> and zero .eyebrow."""
    r_sha = subprocess.run(
        ["node", "scripts/compute-tour-sha.mjs", "--check"],
        cwd=str(repo_root / "ui"),
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert r_sha.returncode == 0, f"compute-tour-sha.mjs --check failed:\n{r_sha.stdout}\n{r_sha.stderr}"

    tour_src = (repo_root / "ui" / "src" / "tour" / "tourSteps.ts").read_text(encoding="utf-8")
    assert "Terminates every active Colab session" not in tour_src
    assert re.search(r"seç|select|onay|confirm|durdur|shutdown|stop", tour_src, re.I)
    assert re.search(r"VRAM|GPU|CPU|RAM|disk|kaynak|resource|hardware|donanım", tour_src, re.I)

    targets = re.findall(r"target:\s*'([^']+)'", tour_src)
    state = default_ui_dashboard_state()
    state["services"]["qwen_vl"] = make_running_service_state("qwen_vl")
    ui = start_ui(initial_state=state)
    assert ui.page is not None

    found_targets: set[str] = set()
    nav_count = ui.page.locator("nav button.nav-item").count()
    for i in range(nav_count):
        ui.page.locator("nav button.nav-item").nth(i).click()
        time.sleep(0.15)
        assert ui.page.locator("select").count() == 0, "Native <select> found in UI view"
        assert ui.page.locator(".eyebrow").count() == 0, "Eyebrow slop found in UI view"
        for el in ui.page.locator("[data-tour]").all():
            val = el.get_attribute("data-tour")
            if val:
                found_targets.add(val)

    missing = [t for t in targets if t not in found_targets]
    assert missing == [], f"Tour targets missing from DOM: {missing}"

    # Open TopBar shutdown control and verify zero <select> / .eyebrow inside dropdown
    trigger = find_topbar_shutdown_trigger(ui.page)
    assert trigger.count() == 1
    trigger.click()
    time.sleep(0.15)
    assert ui.page.locator("select").count() == 0
    assert ui.page.locator(".eyebrow").count() == 0
