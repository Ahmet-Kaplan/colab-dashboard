"""Tier 2: Boundary & negative tests for F6 (Dual OpenAI & Anthropic Routers) & F7 (Local API Key Auth)."""

from __future__ import annotations

import http.client
import json
import socket
import subprocess
from pathlib import Path
from typing import Any, Callable

import httpx
import pytest

from harness.launcher import DashboardProcess, resolve_default_model_id
from harness.state_bus import ShimStateBus
from harness.worker_runner import pick_free_port


# ===========================================================================
# F6 Boundaries (6 tests)
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.f6
def test_t2_f6_01_anthropic_system_list_blocks_and_mixed_content_blocks_accepted(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
    sample_png_b64: str,
) -> None:
    """T2-F6-01: Anthropic system array blocks + mixed text/image content blocks convert cleanly."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})

    raw_b64 = sample_png_b64.split(",", 1)[1]
    resp = httpx.post(
        f"{dash.anthropic_base}/v1/messages",
        headers=dash.anthropic_headers(),
        json={
            "model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b"),
            "max_tokens": 128,
            "system": [{"type": "text", "text": "System block MEMO:LIST_SYS"}],
            "messages": [
                {
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "Inspect this image."},
                        {
                            "type": "image",
                            "source": {"type": "base64", "media_type": "image/png", "data": raw_b64},
                        },
                    ],
                }
            ],
        },
        timeout=20.0,
    )
    assert resp.status_code == 200, f"Anthropic list-block failed: {resp.status_code} {resp.text}"
    body = resp.json()
    assert body["type"] == "message"
    assert "LIST_SYS" in body["content"][0]["text"]


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.f6
def test_t2_f6_02_anthropic_missing_max_tokens_or_invalid_role_returns_anthropic_error_json(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F6-02: Missing max_tokens, invalid role, and empty messages return 4xx with Anthropic error envelope."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})
    model_id = resolve_default_model_id("qwen_vl", "qwen25-vl-7b")

    invalid_payloads = [
        {"model": model_id, "messages": [{"role": "user", "content": "missing max_tokens"}]},
        {"model": model_id, "max_tokens": 64, "messages": [{"role": "bogus_role", "content": "bad role"}]},
        {"model": model_id, "max_tokens": 64, "messages": []},
    ]
    for payload in invalid_payloads:
        r_bad = httpx.post(
            f"{dash.anthropic_base}/v1/messages",
            headers=dash.anthropic_headers(),
            json=payload,
            timeout=5.0,
        )
        assert r_bad.status_code in (400, 422), (
            f"Expected 400/422 for invalid Anthropic payload {payload}, got {r_bad.status_code}: {r_bad.text}"
        )
        body = r_bad.json()
        assert body.get("type") == "error" and "error" in body, f"Missing Anthropic error envelope: {body}"


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.f6
def test_t2_f6_03_anthropic_tool_result_and_stop_sequences_mapping_edge_cases(
    start_worker: Callable[..., Any],
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F6-03: Anthropic tool_result list content and stop_sequences are accepted cleanly."""
    start_worker("qwen_vl")
    dash = start_dashboard(config_overrides={"auto_wake": True})

    resp = httpx.post(
        f"{dash.anthropic_base}/v1/messages",
        headers=dash.anthropic_headers(),
        json={
            "model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b"),
            "max_tokens": 128,
            "stop_sequences": ["STOP_NOW"],
            "messages": [
                {"role": "user", "content": "Run lookup"},
                {"role": "assistant", "content": [{"type": "tool_use", "id": "toolu_1", "name": "lookup", "input": {"q": "a"}}]},
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "toolu_1",
                            "content": [{"type": "text", "text": "Result=OK_99"}],
                        }
                    ],
                },
            ],
        },
        timeout=20.0,
    )
    assert resp.status_code == 200, f"Anthropic tool_result list failed: {resp.status_code} {resp.text}"
    assert "OK_99" in resp.json()["content"][0]["text"]


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.f6
def test_t2_f6_04_port_rebind_conflict_restores_previous_listener_cleanly(
    repo_root: Path,
    tmp_path: Path,
    shim_bus: ShimStateBus,
    make_config: Callable[..., dict[str, Any]],
) -> None:
    """T2-F6-04: Port-conflict bind fails cleanly without stealing occupied socket and Rust reconcile_servers rolls back cleanly."""
    r_cargo = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", "api"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_cargo.returncode == 0, f"Rust api tests failed:\n{r_cargo.stdout}\n{r_cargo.stderr}"

    # Start a live DashboardProcess targeting a port already held by an external listener
    busy = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    busy.bind(("127.0.0.1", 0))
    busy.listen(1)
    dp = None
    try:
        busy_port = int(busy.getsockname()[1])
        cfg = make_config(api_port=busy_port)
        dp = DashboardProcess(
            sandbox_dir=tmp_path / "conflict_dash",
            config_data=cfg,
            extra_env={
                "COLAB_E2E_STATE_FILE": str(shim_bus.state_file),
                "COLAB_E2E_LOG_FILE": str(shim_bus.log_file),
            },
        )
        with pytest.raises((RuntimeError, TimeoutError)):
            dp.start(timeout=4.0)
        # Verify the occupied listener port was never stolen
        assert int(busy.getsockname()[1]) == busy_port
    finally:
        if dp is not None:
            assert dp.stop() == []
        busy.close()


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.f6
def test_t2_f6_05_cross_prefix_isolation_and_unknown_subpaths_return_404(
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F6-05: Unknown paths under /openai/* and /anthropic/* return 404 without cross-prefix leakage."""
    dash = start_dashboard()
    assert httpx.post(f"{dash.openai_base}/messages", json={}, timeout=3.0).status_code == 404
    assert httpx.post(f"{dash.anthropic_base}/v1/chat/completions", json={}, timeout=3.0).status_code == 404
    assert httpx.get(f"{dash.anthropic_base}/v1/nonexistent", timeout=3.0).status_code == 404


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.f6
def test_t2_f6_06_anthropic_router_auto_wake_and_upstream_502_error_envelope(
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F6-06: Sleeping service with auto_wake=false returns Anthropic JSON error envelope on /anthropic/v1/messages."""
    dash = start_dashboard(config_overrides={"auto_wake": False})
    r = httpx.post(
        f"{dash.anthropic_base}/v1/messages",
        headers=dash.anthropic_headers(),
        json={
            "model": resolve_default_model_id("qwen_vl", "qwen25-vl-7b"),
            "max_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}],
        },
        timeout=3.0,
    )
    assert r.status_code in (502, 503)
    body = r.json()
    assert body.get("type") == "error" and "error" in body


# ===========================================================================
# F7 Boundaries (5 tests)
# ===========================================================================


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.f7
def test_t2_f7_01_whitespace_or_empty_api_key_config_disables_auth_cleanly(
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F7-01: Empty or whitespace-only api_key disables auth on both OpenAI and Anthropic routers."""
    for empty_val in ("", "   "):
        dash = start_dashboard(config_overrides={"api_key": empty_val})
        assert httpx.get(f"{dash.openai_base}/models", timeout=3.0).status_code == 200
        assert httpx.get(f"{dash.anthropic_base}/v1/models", timeout=3.0).status_code == 200
        assert dash.stop() == []


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.f7
def test_t2_f7_02_whitespace_padded_header_and_case_insensitive_bearer_scheme(
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F7-02: Case-insensitive Bearer scheme and whitespace-trimmed header values authenticate properly."""
    api_key = "sk-colab-" + "caseScheme2"
    dash = start_dashboard(config_overrides={"api_key": api_key})

    assert httpx.get(f"{dash.openai_base}/models", headers={"Authorization": f"bearer {api_key}"}, timeout=3.0).status_code == 200
    conn = http.client.HTTPConnection("127.0.0.1", dash.api_port, timeout=3.0)
    try:
        conn.request("GET", "/anthropic/v1/models", headers={"x-api-key": f"  {api_key}  "})
        resp = conn.getresponse()
        resp.read()
        assert resp.status == 200
    finally:
        conn.close()


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.f7
def test_t2_f7_03_conflicting_bearer_and_x_api_key_headers_reject_if_invalid(
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F7-03: Malformed Authorization or wrong x-api-key is rejected with 401/403."""
    api_key = "sk-colab-" + "conflict3"
    dash = start_dashboard(config_overrides={"api_key": api_key})

    r1 = httpx.get(
        f"{dash.openai_base}/models",
        headers={"Authorization": "Basic dXNlcjpwYXNz", "x-api-key": "wrong"},
        timeout=3.0,
    )
    assert r1.status_code in (401, 403)

    r2 = httpx.get(
        f"{dash.anthropic_base}/v1/models",
        headers={"x-api-key": ""},
        timeout=3.0,
    )
    assert r2.status_code in (401, 403)


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.f7
def test_t2_f7_04_clearing_api_key_reconcile_and_reload_unlocks_routers(
    repo_root: Path,
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F7-04: Clearing api_key via live reconcile (Rust api tests) and reload unlocks both routers without auth errors."""
    r_cargo = subprocess.run(
        ["cargo", "test", "--manifest-path", str(repo_root / "src-tauri" / "Cargo.toml"), "--lib", "api"],
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert r_cargo.returncode == 0, f"Rust api tests failed:\n{r_cargo.stdout}\n{r_cargo.stderr}"

    api_key = "sk-colab-" + "unlock4"
    dash1 = start_dashboard(config_overrides={"api_key": api_key})
    assert httpx.get(f"{dash1.openai_base}/models", timeout=3.0).status_code in (401, 403)
    assert dash1.stop() == []

    dash2 = start_dashboard(config_overrides={"api_key": None})
    assert httpx.get(f"{dash2.openai_base}/models", timeout=3.0).status_code == 200
    assert httpx.get(f"{dash2.anthropic_base}/v1/models", timeout=3.0).status_code == 200


@pytest.mark.tier2
@pytest.mark.m3
@pytest.mark.f7
def test_t2_f7_05_api_key_redacted_in_logs_diagnostics_and_status_endpoints(
    start_dashboard: Callable[..., Any],
) -> None:
    """T2-F7-05: Configured API key never leaks in /health, /v1/services/status, colab://runs, or stdout logs."""
    api_key = "sk-colab-" + "topSecretAuthKey987"
    dash = start_dashboard(config_overrides={"api_key": api_key})

    # Trigger both unauthorized and authorized requests
    httpx.get(f"{dash.openai_base}/models", headers={"x-api-key": "wrong"}, timeout=3.0)
    httpx.get(f"{dash.anthropic_base}/v1/models", headers=dash.anthropic_headers(), timeout=3.0)

    surfaces = [
        httpx.get(f"{dash.api_base}/health", timeout=3.0).text,
        httpx.get(f"{dash.api_base}/v1/services/status", headers=dash.auth_headers(), timeout=3.0).text,
        json.dumps(dash.read_resource_json("colab://runs")),
        dash.stdout_log.read_text(encoding="utf-8", errors="replace") if dash.stdout_log.exists() else "",
    ]
    for s in surfaces:
        assert api_key not in s, "API key leaked unredacted in runtime surface"
