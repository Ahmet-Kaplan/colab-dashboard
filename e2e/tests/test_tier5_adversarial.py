"""Tier 5: Adversarial white-box edge-case E2E tests (M_FINAL)."""

from __future__ import annotations

import json
import os
import signal
import socket
import time
from pathlib import Path
from typing import Any, Callable, List, Optional, Tuple

import httpx
import pytest

from harness.launcher import find_lingering_pids, resolve_default_model_id


def _parse_sse_events(body_text: str) -> List[Tuple[str, dict[str, Any]]]:
    events: List[Tuple[str, dict[str, Any]]] = []
    cur_event = ""
    for line in body_text.splitlines():
        if line.startswith("event:"):
            cur_event = line.split(":", 1)[1].strip()
        elif line.startswith("data:"):
            raw = line.split(":", 1)[1].strip()
            if raw and raw != "[DONE]":
                events.append((cur_event, json.loads(raw)))
    return events


@pytest.mark.tier5
@pytest.mark.m3
@pytest.mark.f6
def test_t5_01_anthropic_stream_midstream_oom_emits_error_not_end_turn(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T5-01: Mid-stream worker OOM on /anthropic/v1/messages SSE emits Anthropic event: error and omits end_turn."""
    start_worker("qwen_vl", env_overrides={"E2E_ML_FAIL_GENERATE": "oom"})
    dash = start_dashboard(config_overrides={"auto_wake": True})

    model_id = resolve_default_model_id("qwen_vl", "qwen25-vl-7b")
    chunks: List[str] = []
    with httpx.stream(
        "POST",
        f"{dash.anthropic_base}/v1/messages",
        headers=dash.anthropic_headers(),
        json={
            "model": model_id,
            "max_tokens": 64,
            "stream": True,
            "messages": [{"role": "user", "content": "boom"}],
        },
        timeout=15.0,
    ) as resp:
        assert resp.status_code == 200
        for line in resp.iter_lines():
            if line:
                chunks.append(line)

    sse_text = "\n".join(chunks)
    events = _parse_sse_events(sse_text)
    event_names = [name for name, _ in events]

    assert "error" in event_names, f"Expected Anthropic event: error in SSE stream, got:\n{sse_text}"
    assert "message_stop" not in event_names, f"Failed stream must not emit message_stop:\n{sse_text}"
    assert "end_turn" not in sse_text, f"Failed stream must not report end_turn:\n{sse_text}"

    err_payloads = [payload for name, payload in events if name == "error"]
    assert err_payloads[0]["type"] == "error"
    assert err_payloads[0]["error"]["type"] == "api_error"
    assert "memory" in err_payloads[0]["error"]["message"].lower() or "oom" in err_payloads[0]["error"]["message"].lower()


@pytest.mark.tier5
@pytest.mark.m1
@pytest.mark.r1
def test_t5_02_mcp_multibyte_turkish_prompt_and_reply_straddling_preview_offsets(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T5-02: POST /mcp tools/call with multi-byte Turkish strings straddling 500/600 byte preview offsets does not panic."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})

    # 300x 'ş' (~600 UTF-8 bytes) crosses offset 500 in arguments_preview and 600 in echoed result_preview
    turkish_prompt = "ş" * 300
    res = dash.mcp_rpc(
        "tools/call",
        {
            "name": "colab_chat",
            "arguments": {
                "messages": [{"role": "user", "content": turkish_prompt}],
            },
        },
        timeout=20.0,
    )
    assert "result" in res
    assert res["result"].get("isError") is not True, f"MCP colab_chat failed on Turkish prompt: {res}"
    content_text = res["result"]["content"][0]["text"]
    assert "ş" in content_text

    # Confirm second odd-offset case ("a" + 280x 'ğ' + 20x '🚀') and colab_list_runs audit serialization
    res2 = dash.mcp_rpc(
        "tools/call",
        {
            "name": "colab_chat",
            "arguments": {
                "messages": [{"role": "user", "content": "a" + ("ğ" * 280) + ("🚀" * 20)}],
            },
        },
        timeout=20.0,
    )
    assert res2["result"].get("isError") is not True

    runs_res = dash.mcp_rpc("tools/call", {"name": "colab_list_runs", "arguments": {"limit": 5}})
    assert runs_res["result"].get("isError") is not True
    runs_json = json.loads(runs_res["result"]["content"][0]["text"])
    assert len(runs_json["runs"]) >= 2
    for run in runs_json["runs"]:
        if run["tool_name"] == "colab_chat":
            assert run["arguments_preview"].endswith("...")


def _argv(pid: int) -> List[str]:
    try:
        raw = Path(f"/proc/{pid}/cmdline").read_bytes()
    except OSError:
        return []
    return [a.decode("utf-8", errors="replace") for a in raw.split(b"\0") if a]


def _alive(pid: int) -> bool:
    try:
        stat = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8", errors="replace")
    except OSError:
        return False
    return ") Z " not in stat


def _display_server_pid(app_pid: int) -> Optional[int]:
    """The Xvfb that xvfb-run started next to the app (same process group)."""
    pgid = os.getpgid(app_pid)
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        argv = _argv(int(entry.name))
        try:
            if argv and Path(argv[0]).name == "Xvfb" and os.getpgid(int(entry.name)) == pgid:
                return int(entry.name)
        except OSError:
            continue
    return None


@pytest.mark.tier5
@pytest.mark.m1
@pytest.mark.r1
@pytest.mark.timeout(90)
@pytest.mark.parametrize("death", ["display_lost", "sigkill"])
def test_t5_03_abrupt_app_death_does_not_orphan_ssh_tunnel(
    death: str,
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    ephemeral_ports: dict[str, int],
) -> None:
    """T5-03: When the app dies without running its shutdown cleanup (GTK `_exit`s on a lost
    display connection; SIGKILL/crash/OOM), its ssh port-forward tunnel must die with it instead
    of holding the local port open."""
    start_worker("qwen_vl")
    dash = start_dashboard()
    res = dash.mcp_rpc("tools/call", {"name": "colab_start_service", "arguments": {"service": "qwen_vl"}})
    assert res["result"].get("isError") is not True

    marker = dash.env["COLAB_E2E_SANDBOX_MARKER"]
    tunnels = [
        p for p in find_lingering_pids(marker) if any(Path(a).name == "ssh" for a in _argv(p)[:2]) and "-N" in _argv(p)
    ]
    assert tunnels, "expected a running ssh -N tunnel after colab_start_service"
    app_pids = dash.app_pids()
    assert len(app_pids) == 1

    if death == "display_lost":
        xvfb = _display_server_pid(app_pids[0])
        if xvfb is None:
            pytest.skip("app is not running under xvfb-run")
        os.kill(xvfb, signal.SIGTERM)
    else:
        os.kill(app_pids[0], signal.SIGKILL)

    deadline = time.monotonic() + 5.0
    while _alive(app_pids[0]) and time.monotonic() < deadline:
        time.sleep(0.05)
    assert not _alive(app_pids[0]), "the app should exit once it loses its display / is killed"

    deadline = time.monotonic() + 3.0
    while any(_alive(p) for p in tunnels) and time.monotonic() < deadline:
        time.sleep(0.05)
    orphans = [p for p in tunnels if _alive(p)]
    assert orphans == [], f"ssh tunnel outlived the app: {[_argv(p) for p in orphans]}"

    # Nothing listens on the forwarded local port any more, so the next launch can bind it
    # (SO_REUSEADDR, like ssh's own listener, only skips TIME_WAIT left by closed connections).
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.bind(("127.0.0.1", ephemeral_ports["qwen_local_port"]))
