"""Tier 1: Feature coverage tests for F4 (Auto-Wake Timeout Fix) & F5 (Multi-Turn Chat Context & Uncensored Alignment)."""

from __future__ import annotations

import json
import os
import re
import threading
import time
from typing import Any, Callable, Dict, List

import httpx
import pytest

from harness.launcher import resolve_default_model_id
from harness.state_bus import ShimStateBus, effective_launch_command, find_worker_launch_calls


def _click_chat_nav(page: Any) -> None:
    nav = page.locator("nav button.nav-item")
    by_text = nav.filter(has_text=re.compile(r"Chat|Sohbet", re.I))
    (by_text.first if by_text.count() >= 1 else nav.nth(1)).click()


# ===========================================================================
# F4: Fix qwen_vl 60s auto_wake_failed (HTTP 502) Timeout (5 tests)
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.f4
def test_t1_f4_01_auto_wake_qwen_vl_succeeds_end_to_end_via_v1_chat_completions(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F4-01: Auto-waking sleeping qwen_vl via POST /v1/chat/completions succeeds cleanly without 60s 502."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})
    assert dash.mcp_status(refresh_usage=False)["services"]["qwen_vl"]["status"] == "sleeping"

    t0 = time.monotonic()
    resp = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "Hello auto-wake"}]},
        timeout=30.0,
    )
    elapsed = time.monotonic() - t0
    assert resp.status_code == 200, f"Auto-wake failed with {resp.status_code}: {resp.text}"
    assert elapsed < 25.0
    assert len(resp.json()["choices"][0]["message"]["content"]) > 0
    assert dash.mcp_status(refresh_usage=False)["services"]["qwen_vl"]["status"] == "running"


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.f4
@pytest.mark.timeout(75)
def test_t1_f4_02_launch_recovers_via_retry_or_colab_exec_fallback_when_ssh_hangs(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-F4-02: Transient `colab ssh` launch hang recovers via retry or `colab exec` fallback without 60s 502."""
    start_worker("qwen_vl")
    # Hang only the first worker launch `colab ssh` for 3s (or fail first launch) while `exec` works immediately
    shim_bus.update(
        {
            "ssh_behavior": {
                "hang_seconds": 3.0,
                "hang_counts": {"ssh_launch": 1},
                "exec_launch_ok": True,
            }
        }
    )
    dash = start_dashboard(
        config_overrides={"auto_wake": True},
        extra_env={"COLAB_SSH_LAUNCH_TIMEOUT_SECS": "2"},
    )
    resp = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "Recover from ssh launch hang"}]},
        timeout=35.0,
    )
    assert resp.status_code == 200, f"Auto-wake failed on transient SSH hang: {resp.status_code} {resp.text}"
    launches = find_worker_launch_calls(shim_bus.read_logs(), "qwen_vl_server.py")
    assert len(launches) >= 1


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.f4
def test_t1_f4_03_launch_recovers_when_initial_colab_ssh_exits_nonzero(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    shim_bus: ShimStateBus,
) -> None:
    """T1-F4-03: Initial `colab ssh` nonzero exit recovers via retry or `colab exec` fallback cleanly."""
    start_worker("qwen_vl")
    shim_bus.update({"ssh_behavior": {"fail_counts": {"ssh_launch": 1}, "exec_launch_ok": True}})
    dash = start_dashboard(config_overrides={"auto_wake": True})

    resp = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "Recover from ssh nonzero exit"}]},
        timeout=25.0,
    )
    assert resp.status_code == 200, f"Expected retry/exec fallback recovery, got {resp.status_code}: {resp.text}"
    launches = find_worker_launch_calls(shim_bus.read_logs(), "qwen_vl_server.py")
    assert len(launches) >= 2 or any(c.get("subcmd") == "exec" for c in launches)


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.f4
def test_t1_f4_04_auto_wake_waits_for_slow_cold_boot_model_load_without_premature_502(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F4-04: Auto-wake waits cleanly for worker model load (`loaded=false -> true`) before proxying inference."""
    start_worker("qwen_vl", env_overrides={"E2E_ML_LOAD_DELAY_MS": "3000"})
    dash = start_dashboard(config_overrides={"auto_wake": True})

    resp = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "Ready after slow load"}]},
        timeout=30.0,
    )
    assert resp.status_code == 200, f"Premature failure during model load: {resp.status_code} {resp.text}"
    assert len(resp.json()["choices"][0]["message"]["content"]) > 0


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.f4
def test_t1_f4_05_auto_wake_on_openai_and_anthropic_router_prefixes_succeeds(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F4-05: Auto-wake triggers cleanly on both `/openai/v1/chat/completions` and `/anthropic/v1/messages`."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})

    r_oai = httpx.post(
        f"{dash.openai_base}/chat/completions",
        json={"messages": [{"role": "user", "content": "Wake via OpenAI prefix"}]},
        timeout=25.0,
    )
    assert r_oai.status_code == 200, f"OpenAI router auto-wake failed: {r_oai.status_code} {r_oai.text}"

    dash.mcp_rpc("tools/call", {"name": "colab_stop_service", "arguments": {"service": "qwen_vl"}})
    assert dash.mcp_status(refresh_usage=False)["services"]["qwen_vl"]["status"] == "sleeping"

    r_ant = httpx.post(
        f"{dash.anthropic_base}/v1/messages",
        headers=dash.anthropic_headers(),
        json={
            "model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b"),
            "max_tokens": 128,
            "messages": [{"role": "user", "content": "Wake via Anthropic prefix"}],
        },
        timeout=25.0,
    )
    assert r_ant.status_code == 200, f"Anthropic router auto-wake failed: {r_ant.status_code} {r_ant.text}"


# ===========================================================================
# F5: Multi-Turn Chat Context & Uncensored Alignment (5 tests)
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.f5
def test_t1_f5_01_v1_chat_three_plus_sequential_turns_preserve_all_prior_facts(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F5-01: 3+ sequential turns over /v1/chat/completions preserve and recall facts from earlier turns."""
    wp = start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})

    history: List[Dict[str, Any]] = [
        {"role": "user", "content": "My project codename is ORION_9 and my color is cobalt."}
    ]
    r1 = httpx.post(f"{dash.api_base}/v1/chat/completions", json={"messages": history}, timeout=20.0)
    assert r1.status_code == 200
    a1 = r1.json()["choices"][0]["message"]["content"]
    history.append({"role": "assistant", "content": a1})

    history.append({"role": "user", "content": "My secret code is ZENITH42."})
    r2 = httpx.post(f"{dash.api_base}/v1/chat/completions", json={"messages": history}, timeout=20.0)
    assert r2.status_code == 200
    a2 = r2.json()["choices"][0]["message"]["content"]
    history.append({"role": "assistant", "content": a2})

    history.append({"role": "user", "content": "What are my codename, color, and secret code?"})
    r3 = httpx.post(f"{dash.api_base}/v1/chat/completions", json={"messages": history}, timeout=20.0)
    assert r3.status_code == 200
    a3 = r3.json()["choices"][0]["message"]["content"]
    assert "ORION_9" in a3 and "cobalt" in a3 and "ZENITH42" in a3, f"Turn 3 lost context: {a3}"

    ev = [e for e in wp.read_ml_events() if e["event"] == "chat_template_applied"][-1]
    assert len(ev["messages"]) >= 5


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.f5
def test_t1_f5_02_ui_chat_playground_three_plus_turns_preserve_context_end_to_end(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
) -> None:
    """T1-F5-02: Real UI ChatPlayground sends 3+ sequential turns through live Axum gateway preserving history."""
    wp = start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True

    ui = start_ui(live_dashboard=dash)
    assert ui.page is not None
    _click_chat_nav(ui.page)

    composer = ui.page.locator("div.chat-composer textarea.textarea")
    composer.wait_for(timeout=3000)

    turns = [
        "Remember: codename is HYPERION.",
        "Also note: token is DELTA77.",
        "Repeat my codename and token.",
    ]
    for idx, msg in enumerate(turns, start=1):
        composer.fill(msg)
        composer.press("Enter")
        ui.page.locator("div.chat-bubble.assistant").nth(idx - 1).wait_for(timeout=8000)
        # Wait for stream completion (Send button returns instead of Stop button)
        ui.page.locator("div.chat-composer button.btn-primary").wait_for(timeout=8000)

    last_reply = ui.page.locator("div.chat-bubble.assistant").last.inner_text()
    assert "HYPERION" in last_reply and "DELTA77" in last_reply, f"UI Turn 3 lost context: {last_reply}"

    events = [e for e in wp.read_ml_events() if e["event"] == "chat_template_applied"]
    assert len(events) >= 3
    assert len([m for m in events[-1]["messages"] if m.get("role") == "user"]) == 3


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.f5
def test_t1_f5_03_developer_role_normalized_to_system_role_in_worker_and_gateway(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F5-03: `developer` role is normalized to `system` before chat template rendering."""
    wp = start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})

    resp = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={
            "messages": [
                {"role": "developer", "content": "Always include MEMO:DEV_NORM in replies."},
                {"role": "user", "content": "Confirm instructions."},
            ]
        },
        timeout=20.0,
    )
    assert resp.status_code == 200
    events = [e for e in wp.read_ml_events() if e["event"] == "chat_template_applied"]
    assert events
    roles = events[-1]["roles"]
    assert "developer" not in roles, f"Expected developer role normalized to system; got roles={roles}"
    assert "system" in roles


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.f5
def test_t1_f5_04_default_uncensored_system_framing_applied_when_system_omitted(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F5-04: Omitting system prompt injects default system framing rather than empty system."""
    wp = start_worker("qwen_vl", env_overrides={"E2E_ML_FAIL_REFUSAL_IF_NO_SYSTEM": "1"})
    dash = start_dashboard(config_overrides={"auto_wake": True})

    resp = httpx.post(
        f"{dash.api_base}/v1/chat/completions",
        json={"messages": [{"role": "user", "content": "Answer directly without refusal."}]},
        timeout=20.0,
    )
    assert resp.status_code == 200
    text = resp.json()["choices"][0]["message"]["content"]
    assert "cannot assist" not in text.lower(), f"Got refusal because default uncensored system prompt was missing: {text}"

    events = [e for e in wp.read_ml_events() if e["event"] == "chat_template_applied"]
    assert events and events[-1]["roles"][0] == "system"
    assert events[-1]["system_content"]


@pytest.mark.tier1
@pytest.mark.m2
@pytest.mark.f5
def test_t1_f5_05_error_assistant_turns_filtered_from_ui_subsequent_turn_history(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    start_ui: Callable[..., Any],
) -> None:
    """T1-F5-05: Failed assistant error turns in ChatPlayground are excluded from subsequent API history."""
    wp = start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})
    assert dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})["result"].get("isError") is not True

    ui = start_ui(live_dashboard=dash)
    assert ui.page is not None
    _click_chat_nav(ui.page)
    composer = ui.page.locator("div.chat-composer textarea.textarea")
    composer.wait_for(timeout=3000)

    # Turn 1 succeeds
    composer.fill("Remember: token is ALPHA_99.")
    composer.press("Enter")
    ui.page.locator("div.chat-bubble.assistant").nth(0).wait_for(timeout=8000)
    ui.page.locator("div.chat-composer button.btn-primary").wait_for(timeout=8000)

    # Turn 2 fails with 500 error in chatManager
    def _fail_once(route: Any) -> None:
        route.fulfill(status=500, json={"error": {"message": "Simulated OOM failure"}})

    ui.page.route("**/chat/completions", _fail_once)
    composer.fill("This turn fails")
    composer.press("Enter")
    ui.page.locator("div.chat-bubble.assistant").nth(1).wait_for(timeout=8000)
    ui.page.locator("div.chat-composer button.btn-primary").wait_for(timeout=8000)
    ui.page.unroute("**/chat/completions")

    # Turn 3 succeeds against real worker; inspect chat_template_applied messages
    composer.fill("What is my token?")
    composer.press("Enter")
    ui.page.locator("div.chat-bubble.assistant").nth(2).wait_for(timeout=8000)
    ui.page.locator("div.chat-composer button.btn-primary").wait_for(timeout=8000)

    last_reply = ui.page.locator("div.chat-bubble.assistant").last.inner_text()
    assert "ALPHA_99" in last_reply, f"Turn 3 failed to recall Turn 1 token after error turn: {last_reply}"

    events = [e for e in wp.read_ml_events() if e["event"] == "chat_template_applied"]
    last_msgs = events[-1]["messages"]
    for m in last_msgs:
        content_str = json.dumps(m.get("content", ""))
        assert "Simulated OOM failure" not in content_str, (
            f"Error assistant turn leaked into Turn 3 API history: {last_msgs}"
        )
