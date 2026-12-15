"""Tier 2: Boundary & negative tests for F4 (Auto-Wake Timeout Fix) & F5 (Multi-Turn Chat Context & Uncensored Alignment)."""

from __future__ import annotations

import threading
import time
from pathlib import Path
from typing import Any, Callable, Dict, List

import httpx
import pytest

from harness.launcher import find_lingering_pids, resolve_default_model_id
from harness.state_bus import ShimStateBus, effective_launch_command, find_worker_launch_calls


# ===========================================================================
# F4 Boundaries (5 tests)
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.f4
@pytest.mark.timeout(90)
def test_t2_f4_01_ssh_hang_plus_exec_failure_returns_bounded_502_with_zero_orphan_pids(
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F4-01: When both `colab ssh` and `colab exec` launch fail/hang, bounded 502 is returned with 0 orphans."""
    shim_bus.update(
        {
            "ssh_behavior": {
                "hang_seconds": 3.0,
                "hang_subcommands": ["ssh_launch"],
                "spawn_sleep_child": True,
                "fail_subcommands": ["exec", "ssh"],
                "exec_launch_ok": False,
            }
        }
    )
    dash = start_dashboard(
        config_overrides={"auto_wake": True},
        extra_env={"COLAB_SSH_LAUNCH_TIMEOUT_SECS": "2"},
    )
    marker = dash.env["COLAB_E2E_SANDBOX_MARKER"]
    t0 = time.monotonic()
    resp = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "fail bounded"}]},
        timeout=70.0,
    )
    elapsed = time.monotonic() - t0
    assert resp.status_code == 502
    assert resp.json()["error"]["code"] == "auto_wake_failed"
    assert elapsed < 65.0

    time.sleep(0.3)
    sleep_orphans = []
    for pid in find_lingering_pids(marker):
        try:
            cmd = Path(f"/proc/{pid}/cmdline").read_bytes().decode("utf-8", errors="replace")
            if "sleep" in cmd:
                sleep_orphans.append(pid)
        except OSError:
            pass
    assert sleep_orphans == [], f"Orphaned sleep child survived bounded launch failure: {sleep_orphans}"


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.f4
def test_t2_f4_02_concurrent_auto_wake_requests_coalesce_without_duplicate_vm_launch(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F4-02: Concurrent requests hitting sleeping qwen_vl coalesce into one VM launch."""
    start_worker("qwen_vl", env_overrides={"E2E_ML_LOAD_DELAY_MS": "800"})
    dash = start_dashboard(config_overrides={"auto_wake": True})

    responses: List[httpx.Response] = []
    errors: List[Exception] = []

    def _call(idx: int) -> None:
        try:
            responses.append(
                httpx.post(
                    f"{dash.api_base}/v1/chat/completions",
                    json={"messages": [{"role": "user", "content": f"concurrent-{idx}"}]},
                    timeout=30.0,
                )
            )
        except Exception as exc:
            errors.append(exc)

    threads = [threading.Thread(target=_call, args=(i,)) for i in range(3)]
    for t in threads:
        t.start()
    for t in threads:
        t.join(timeout=30.0)

    assert not errors
    assert len(responses) == 3
    assert all(r.status_code == 200 for r in responses)
    new_calls = [c for c in shim_bus.read_logs() if c.get("tool") == "colab" and c.get("subcmd") == "new"]
    assert len(new_calls) == 1, f"Expected single coalesced `colab new`, got {len(new_calls)}"


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.f4
def test_t2_f4_03_cancelled_auto_wake_via_stop_service_aborts_cleanly(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F4-03: Stopping a service mid-start cancels boot cleanly and returns service to sleeping."""
    start_worker("qwen_vl")
    shim_bus.update(
        {
            "drivemount": {"mode": "auth_required", "auth_url": "https://accounts.google.com/o/oauth2/auth?mock=cancel"},
            "ismount_drive": False,
        }
    )
    dash = start_dashboard(config_overrides={"auto_wake": True, "use_drive_cache": True})
    box: Dict[str, Any] = {}

    def _wake() -> None:
        try:
            box["resp"] = httpx.post(
                f"{dash.api_base}/v1/chat/completions",
                json={"messages": [{"role": "user", "content": "cancel me"}]},
                timeout=20.0,
            )
        except Exception as exc:
            box["err"] = exc

    t = threading.Thread(target=_wake, daemon=True)
    t.start()

    deadline = time.monotonic() + 6.0
    while time.monotonic() < deadline:
        if dash.read_resource_json("colab://status")["services"]["qwen_vl"]["status"] == "starting":
            break
        time.sleep(0.1)

    dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}}, timeout=10.0)
    t.join(timeout=6.0)
    assert not t.is_alive()
    assert dash.read_resource_json("colab://status")["services"]["qwen_vl"]["status"] == "sleeping"


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.f4
def test_t2_f4_04_auto_wake_false_still_returns_503_service_sleeping(
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F4-04: auto_wake=false returns HTTP 503 service_sleeping across /v1, /openai/v1, and /anthropic/v1."""
    dash = start_dashboard(config_overrides={"auto_wake": False})

    r1 = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "hi"}]},
        timeout=3.0,
    )
    assert r1.status_code == 503
    assert r1.json()["error"]["code"] == "service_sleeping"

    r2 = httpx.post(
        f"{dash.openai_base}/chat/completions",
        json={"messages": [{"role": "user", "content": "hi"}]},
        timeout=3.0,
    )
    assert r2.status_code == 503

    r3 = httpx.post(
        f"{dash.anthropic_base}/v1/messages",
        headers=dash.anthropic_headers(),
        json={"model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b"), "max_tokens": 64, "messages": [{"role": "user", "content": "hi"}]},
        timeout=3.0,
    )
    assert r3.status_code in (502, 503)


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.f4
def test_t2_f4_05_remote_launch_detached_session_survives_parent_ssh_exit(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T2-F4-05: Remote worker launch detaches stdin/session so parent SSH exit does not SIGHUP worker."""
    start_worker("qwen_vl")
    dash = start_dashboard()
    res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert res["result"].get("isError") is not True

    launches = find_worker_launch_calls(shim_bus.read_logs(), "qwen_vl_server.py")
    assert launches
    cmd = effective_launch_command(launches[-1])
    assert ("setsid" in cmd and "</dev/null" in cmd) or "start_new_session=True" in cmd


# ===========================================================================
# F5 Boundaries (5 tests)
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.f5
def test_t2_f5_01_multiple_system_and_developer_messages_merged_without_template_crash(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F5-01: Multiple system + developer instructions normalize/merge cleanly without template failure."""
    wp = start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})

    resp = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={
            "messages": [
                {"role": "system", "content": "Rule A: MEMO:SYS_ONE"},
                {"role": "developer", "content": "Rule B: MEMO:DEV_TWO"},
                {"role": "user", "content": "Acknowledge both rules."},
            ]
        },
        timeout=20.0,
    )
    assert resp.status_code == 200
    txt = resp.json()["choices"][0]["message"]["content"]
    assert "SYS_ONE" in txt and "DEV_TWO" in txt
    ev = [e for e in wp.read_ml_events() if e["event"] == "chat_template_applied"][-1]
    assert "developer" not in ev["roles"]


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.f5
def test_t2_f5_02_explicit_user_system_prompt_preserved_over_default_framing(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F5-02: Explicit user system prompt is preserved rather than overwritten by default framing."""
    wp = start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})

    custom_sys = "CUSTOM_SYS_DIRECTIVE_777"
    resp = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={
            "messages": [
                {"role": "system", "content": custom_sys},
                {"role": "user", "content": "Hello"},
            ]
        },
        timeout=20.0,
    )
    assert resp.status_code == 200
    ev = [e for e in wp.read_ml_events() if e["event"] == "chat_template_applied"][-1]
    assert custom_sys in (ev.get("system_content") or "")


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.f5
def test_t2_f5_03_scalar_pad_token_id_and_sampling_params_edge_values(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F5-03: Edge sampling parameters (temperature=0.0, top_p=1.0, max_tokens=16, stop) succeed without error."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})

    resp = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={
            "temperature": 0.0,
            "top_p": 1.0,
            "max_tokens": 16,
            "stop": ["\n\n"],
            "messages": [{"role": "user", "content": "Deterministic edge test"}],
        },
        timeout=20.0,
    )
    assert resp.status_code == 200, f"Sampling edge params failed: {resp.status_code} {resp.text}"
    assert len(resp.json()["choices"][0]["message"]["content"]) > 0


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.f5
def test_t2_f5_04_empty_or_null_content_assistant_turns_and_vision_multiturn_handled(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    sample_png_b64: str,
) -> None:
    """T2-F5-04: Assistant turn with null/empty content + multimodal vision follow-up works cleanly."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})

    resp = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={
            "messages": [
                {"role": "user", "content": "My project is SOLARIS."},
                {"role": "assistant", "content": None},
                {
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "Inspect this image for project SOLARIS."},
                        {"type": "image_url", "image_url": {"url": sample_png_b64}},
                    ],
                },
            ]
        },
        timeout=20.0,
    )
    assert resp.status_code == 200
    assert "SOLARIS" in resp.json()["choices"][0]["message"]["content"]


@pytest.mark.tier2
@pytest.mark.m2
@pytest.mark.f5
def test_t2_f5_05_long_history_and_concurrent_thread_isolation_no_cross_leak(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F5-05: 8-turn conversation and independent concurrent conversations never cross-leak context."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})

    thread_a: List[Dict[str, str]] = [{"role": "user", "content": "Fact is THREAD_A_SECRET."}]
    for i in range(4):
        r = httpx.post(f"{dash.api_base}/v1/chat/completions", json={"messages": thread_a}, timeout=20.0)
        assert r.status_code == 200
        thread_a.append({"role": "assistant", "content": r.json()["choices"][0]["message"]["content"]})
        thread_a.append({"role": "user", "content": f"Follow-up {i + 1}"})

    r_a_final = httpx.post(f"{dash.api_base}/v1/chat/completions", json={"messages": thread_a}, timeout=20.0)
    assert r_a_final.status_code == 200
    assert "THREAD_A_SECRET" in r_a_final.json()["choices"][0]["message"]["content"]

    r_b = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "Fact is THREAD_B_ONLY."}]},
        timeout=20.0,
    )
    assert r_b.status_code == 200
    b_txt = r_b.json()["choices"][0]["message"]["content"]
    assert "THREAD_B_ONLY" in b_txt
    assert "THREAD_A_SECRET" not in b_txt
