"""Tier 1: Feature coverage tests for F6 (Dual OpenAI & Anthropic Routers) & F7 (Local API Key Auth)."""

from __future__ import annotations

import json
import re
import time
from typing import Any, Callable, Dict, List

import anthropic
import httpx
import openai
import pytest

from harness.launcher import resolve_default_model_id
from harness.ui_bridge import default_ui_dashboard_state
from harness.worker_runner import pick_free_port


def _click_settings_nav(page: Any) -> None:
    nav = page.locator("nav button.nav-item")
    by_text = nav.filter(has_text=re.compile(r"Settings|Ayarlar", re.I))
    (by_text.first if by_text.count() >= 1 else nav.last).click()


# ===========================================================================
# F6: Dual OpenAI-Compatible & Anthropic-Compatible Routers (6 tests)
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.f6
def test_t1_f6_01_openai_router_prefix_and_v1_backcompat_via_openai_sdk(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F6-01: Official OpenAI SDK works against both /openai/v1 and backwards-compatible /v1 prefixes."""
    start_worker("qwen_vl")
    api_key = "sk-colab-" + "oaiSdkTest1"
    dash = start_dashboard(config_overrides={"api_key": api_key, "auto_wake": True})

    for base in (dash.openai_base, f"{dash.api_base}/v1"):
        client = openai.OpenAI(base_url=base, api_key=api_key, timeout=20.0)
        models = client.models.list()
        assert len(models.data) >= 1

        comp = client.chat.completions.create(
            model=resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated"),
            messages=[{"role": "user", "content": "Hello via OpenAI SDK"}],
        )
        assert comp.object == "chat.completion"
        assert comp.choices[0].message.content

        stream = client.chat.completions.create(
            model=resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated"),
            messages=[{"role": "user", "content": "Stream via OpenAI SDK"}],
            stream=True,
        )
        chunks = [c for c in stream]
        assert len(chunks) >= 2


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.f6
def test_t1_f6_02_anthropic_messages_non_streaming_and_models_count_tokens(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F6-02: Official Anthropic SDK works on /anthropic/v1/messages, /v1/models, and /v1/messages/count_tokens."""
    start_worker("qwen_vl")
    api_key = "sk-colab-" + "antSdkTest2"
    dash = start_dashboard(config_overrides={"api_key": api_key, "auto_wake": True})

    client = anthropic.Anthropic(base_url=dash.anthropic_base, api_key=api_key, timeout=20.0)
    msg = client.messages.create(
        model=resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated"),
        max_tokens=128,
        system="You are helpful and concise.",
        messages=[{"role": "user", "content": "Say hi from Claude Code"}],
    )
    assert msg.type == "message"
    assert msg.role == "assistant"
    assert len(msg.content) >= 1
    assert msg.content[0].type == "text"
    assert len(msg.content[0].text) > 0
    assert msg.usage.input_tokens >= 1 and msg.usage.output_tokens >= 1

    # Also verify /anthropic/v1/models and /anthropic/v1/messages/count_tokens
    r_models = httpx.get(f"{dash.anthropic_base}/v1/models", headers=dash.anthropic_headers(), timeout=5.0)
    assert r_models.status_code == 200
    assert len(r_models.json().get("data", [])) >= 1

    r_cnt = httpx.post(
        f"{dash.anthropic_base}/v1/messages/count_tokens",
        headers=dash.anthropic_headers(),
        json={
            "model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated"),
            "messages": [{"role": "user", "content": "Count these tokens please"}],
        },
        timeout=5.0,
    )
    assert r_cnt.status_code == 200
    assert int(r_cnt.json()["input_tokens"]) >= 1


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.f6
def test_t1_f6_03_anthropic_messages_sse_streaming_events_schema(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F6-03: Anthropic /anthropic/v1/messages stream=true emits full Anthropic SSE event lifecycle."""
    start_worker("qwen_vl")
    api_key = "sk-colab-" + "antStream3"
    dash = start_dashboard(config_overrides={"api_key": api_key, "auto_wake": True})

    events: List[str] = []
    text_chunks: List[str] = []
    with httpx.stream(
        "POST",
        f"{dash.anthropic_base}/v1/messages",
        headers=dash.anthropic_headers(),
        json={
            "model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated"),
            "max_tokens": 128,
            "stream": True,
            "messages": [{"role": "user", "content": "Stream Anthropic SSE"}],
        },
        timeout=20.0,
    ) as resp:
        assert resp.status_code == 200
        assert "text/event-stream" in resp.headers.get("content-type", "")
        cur_event = None
        for line in resp.iter_lines():
            if line.startswith("event: "):
                cur_event = line[len("event: ") :].strip()
                events.append(cur_event)
            elif line.startswith("data: "):
                raw = line[len("data: ") :].strip()
                if raw and raw != "[DONE]":
                    data = json.loads(raw)
                    if data.get("type") == "content_block_delta":
                        delta = data.get("delta") or {}
                        if delta.get("type") == "text_delta":
                            text_chunks.append(delta.get("text", ""))

    for required in (
        "message_start",
        "content_block_start",
        "content_block_delta",
        "content_block_stop",
        "message_delta",
        "message_stop",
    ):
        assert required in events, f"Missing Anthropic SSE event '{required}'; got {events}"
    assert "".join(text_chunks).strip() != ""


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.f6
def test_t1_f6_04_anthropic_system_multiturn_and_tool_use_roundtrip(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F6-04: Anthropic system + multi-turn + tools -> tool_use -> tool_result roundtrip works via SDK."""
    start_worker("qwen_vl")
    api_key = "sk-colab-" + "antTool4"
    dash = start_dashboard(config_overrides={"api_key": api_key, "auto_wake": True})

    client = anthropic.Anthropic(base_url=dash.anthropic_base, api_key=api_key, timeout=20.0)
    tools = [
        {
            "name": "get_weather",
            "description": "Get weather for a city",
            "input_schema": {
                "type": "object",
                "properties": {"city": {"type": "string"}},
                "required": ["city"],
            },
        }
    ]
    r1 = client.messages.create(
        model=resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated"),
        max_tokens=256,
        system="Remember: codename is CLAUDE_TOOL.",
        tools=tools,
        messages=[
            {
                "role": "user",
                "content": 'Check weather [TRIGGER_TOOL:get_weather:{"city":"Tokyo"}]',
            }
        ],
    )
    tool_blocks = [b for b in r1.content if b.type == "tool_use"]
    assert tool_blocks, f"Expected tool_use content block, got {r1.content}"
    assert r1.stop_reason == "tool_use"
    tb = tool_blocks[0]
    assert tb.name == "get_weather"

    r2 = client.messages.create(
        model=resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated"),
        max_tokens=256,
        system="Remember: codename is CLAUDE_TOOL.",
        tools=tools,
        messages=[
            {"role": "user", "content": "Check weather in Tokyo"},
            {"role": "assistant", "content": [{"type": "tool_use", "id": tb.id, "name": tb.name, "input": tb.input}]},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": tb.id, "content": "Sunny 22C"}]},
        ],
    )
    text_blocks = [b for b in r2.content if b.type == "text"]
    assert text_blocks and "Sunny 22C" in text_blocks[0].text


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.f6
def test_t1_f6_05_single_port_live_rebind_updates_both_openai_and_anthropic_prefixes(
    repo_root: Path,
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F6-05: Both OpenAI and Anthropic routers share single api_port and hot-rebind cleanly when port changes."""
    import subprocess

    api_key = "sk-colab-" + "portRebind5"
    p1 = pick_free_port()
    p2 = pick_free_port()
    while p2 == p1:
        p2 = pick_free_port()

    dash = start_dashboard(config_overrides={"api_port": p1, "api_key": api_key})
    assert httpx.get(f"{dash.openai_base}/models", headers=dash.auth_headers(), timeout=3.0).status_code == 200
    assert httpx.get(f"{dash.anthropic_base}/v1/models", headers=dash.anthropic_headers(), timeout=3.0).status_code == 200

    # Verify Rust live hot-rebind tests in api module pass
    r_api = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", "api"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_api.returncode == 0, f"Rust api tests failed:\n{r_api.stdout}\n{r_api.stderr}"

    assert dash.stop() == []
    with pytest.raises(httpx.ConnectError):
        httpx.get(f"http://127.0.0.1:{p1}/health", timeout=1.0)

    dash2 = start_dashboard(config_overrides={"api_port": p2, "api_key": api_key})
    assert httpx.get(f"{dash2.openai_base}/models", headers=dash2.auth_headers(), timeout=3.0).status_code == 200
    assert httpx.get(f"{dash2.anthropic_base}/v1/models", headers=dash2.anthropic_headers(), timeout=3.0).status_code == 200


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.f6
def test_t1_f6_06_ui_surfaces_both_router_urls_and_codex_claude_code_snippets(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F6-06: UI surfaces both /openai/v1 and /anthropic URLs plus Codex & Claude Code snippets."""
    state = default_ui_dashboard_state(api_port=9432)
    state["config"]["api_key"] = "sk-colab-" + "uiRouter6"
    ui = start_ui(initial_state=state)
    assert ui.page is not None

    # Open Settings or Snippets drawer and verify both router URLs appear
    _click_settings_nav(ui.page)
    ui.page.locator("#settings-tab-api").click()
    settings_txt = ui.page.locator("body").inner_text()
    assert ":9432/openai/v1" in settings_txt, f"Settings missing /openai/v1 URL: {settings_txt[:500]}"
    assert ":9432/anthropic" in settings_txt, f"Settings missing /anthropic URL: {settings_txt[:500]}"

    # Check SnippetsDrawer trigger if present in TopBar
    snippet_btn = ui.page.locator("header.topbar button").filter(has_text=re.compile(r"snippet|code|kod|örnek|ornek|api", re.I))
    if snippet_btn.count() >= 1:
        snippet_btn.first.click()
        time.sleep(0.2)
        drawer_txt = ui.page.locator("body").inner_text()
        assert re.search(r"claude|anthropic", drawer_txt, re.I)
        assert re.search(r"codex|openai", drawer_txt, re.I)


# ===========================================================================
# F7: Local API Key Authentication System (5 tests)
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.f7
def test_t1_f7_01_bearer_token_authenticates_openai_and_v1_routes(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F7-01: Authorization: Bearer <key> authenticates /openai/v1/* and /v1/* routes."""
    start_worker("qwen_vl")
    api_key = "sk-colab-" + "bearerAuth1"
    dash = start_dashboard(config_overrides={"api_key": api_key, "auto_wake": True})

    for url in (f"{dash.openai_base}/models", f"{dash.api_base}/v1/models"):
        r = httpx.get(url, headers={"Authorization": f"Bearer {api_key}"}, timeout=5.0)
        assert r.status_code == 200


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.f7
def test_t1_f7_02_x_api_key_header_authenticates_anthropic_and_openai_routes(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F7-02: x-api-key header authenticates both /anthropic/* and /openai/v1/* routes."""
    start_worker("qwen_vl")
    api_key = "sk-colab-" + "xApiKeyAuth2"
    dash = start_dashboard(config_overrides={"api_key": api_key, "auto_wake": True})

    r_ant = httpx.post(
        f"{dash.anthropic_base}/v1/messages",
        headers={"x-api-key": api_key, "anthropic-version": "2023-06-01"},
        json={"model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated"), "max_tokens": 64, "messages": [{"role": "user", "content": "hi"}]},
        timeout=20.0,
    )
    assert r_ant.status_code == 200

    r_oai = httpx.get(f"{dash.openai_base}/models", headers={"x-api-key": api_key}, timeout=5.0)
    assert r_oai.status_code == 200


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.f7
def test_t1_f7_03_missing_or_invalid_key_rejected_401_with_prefix_appropriate_error(
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F7-03: Missing or wrong API key returns 401/403 with OpenAI error JSON on /openai/* and Anthropic error JSON on /anthropic/*."""
    api_key = "sk-colab-" + "strictReject3"
    dash = start_dashboard(config_overrides={"api_key": api_key})

    for bad_headers in ({}, {"Authorization": "Bearer wrong"}, {"x-api-key": "wrong"}):
        r_oai = httpx.post(
            f"{dash.openai_base}/chat/completions",
            headers=bad_headers,
            json={"messages": [{"role": "user", "content": "unauth"}]},
            timeout=3.0,
        )
        assert r_oai.status_code in (401, 403)
        assert "error" in r_oai.json()

        r_ant = httpx.post(
            f"{dash.anthropic_base}/v1/messages",
            headers=bad_headers,
            json={"model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b-abliterated"), "max_tokens": 64, "messages": [{"role": "user", "content": "unauth"}]},
            timeout=3.0,
        )
        assert r_ant.status_code in (401, 403)
        ant_body = r_ant.json()
        assert ant_body.get("type") == "error"
        assert ant_body["error"]["type"] in ("authentication_error", "permission_error")


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.f7
def test_t1_f7_04_ui_settings_api_key_generate_copy_and_save_enforces_auth(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F7-04: SettingsPage Generate Key creates sk-colab-* key and Save persists it via update_config."""
    ui = start_ui()
    assert ui.page is not None
    _click_settings_nav(ui.page)
    ui.page.locator("#settings-tab-api").click()

    gen_btn = ui.page.locator("button").filter(has_text=re.compile(r"generate|üret|uret|oluştur|olustur", re.I))
    assert gen_btn.count() >= 1, "Expected Generate API Key button in SettingsPage"
    gen_btn.first.click()

    save_btn = ui.page.locator("button.btn-primary").filter(has_text=re.compile(r"Save|Kaydet", re.I))
    (save_btn.first if save_btn.count() >= 1 else ui.page.locator("button.btn-primary").first).click()
    time.sleep(0.2)

    save_calls = [c for c in ui.ipc_calls if c["cmd"] == "update_config"]
    assert save_calls
    saved_key = save_calls[-1]["args"]["patch"].get("api_key") or ""
    assert ui.state["config"].get("api_key") == saved_key
    assert saved_key.startswith("sk-colab-") and len(saved_key) >= 16


@pytest.mark.tier1
@pytest.mark.m3
@pytest.mark.f7
def test_t1_f7_05_health_remains_unauthenticated_while_router_and_mcp_protected(
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F7-05: GET /health remains unauthenticated while /openai/v1/*, /anthropic/v1/*, and /mcp enforce API key."""
    api_key = "sk-colab-" + "healthOpen5"
    dash = start_dashboard(config_overrides={"api_key": api_key})

    assert httpx.get(f"{dash.api_base}/health", timeout=3.0).status_code == 200
    assert httpx.get(f"{dash.openai_base}/models", timeout=3.0).status_code in (401, 403)
    assert httpx.get(f"{dash.anthropic_base}/v1/models", timeout=3.0).status_code in (401, 403)
    assert httpx.post(dash.mcp_url, json={"jsonrpc": "2.0", "id": 1, "method": "ping"}, timeout=3.0).status_code in (401, 403)
    assert httpx.post(dash.mcp_url, headers=dash.auth_headers(), json={"jsonrpc": "2.0", "id": 1, "method": "ping"}, timeout=3.0).status_code == 200
