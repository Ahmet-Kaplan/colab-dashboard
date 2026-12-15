"""Tier 1: Feature coverage tests for F8 (Model Catalog Upgrade) & F10 (Spotlight Tour & SHA)."""

from __future__ import annotations

import base64
import json
import re
import subprocess
import time
from pathlib import Path
from typing import Any, Callable, Dict, List

import httpx
import pytest

from harness.ui_bridge import default_ui_dashboard_state


def _click_settings_nav(page: Any) -> None:
    nav = page.locator("nav button.nav-item")
    by_text = nav.filter(has_text=re.compile(r"Settings|Ayarlar", re.I))
    (by_text.first if by_text.count() >= 1 else nav.last).click()


# ===========================================================================
# F8: Reddit Model Research & models_catalog.json Upgrade (5 tests)
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m4
@pytest.mark.f8
def test_t1_f8_01_catalog_schema_has_a100_h100_quality_defaults_and_l4_t4_alternatives(
    repo_root: Path,
) -> None:
    """T1-F8-01: models_catalog.json exposes upgraded A100/H100 quality-first defaults alongside L4/T4 tiers."""
    catalog = json.loads((repo_root / "colab-workers" / "models_catalog.json").read_text(encoding="utf-8"))
    assert isinstance(catalog, list) and len(catalog) >= 10

    qwen_entries = [e for e in catalog if e.get("service") == "qwen_vl"]
    flux_entries = [e for e in catalog if e.get("service") == "flux"]
    tts_entries = [e for e in catalog if e.get("service") == "tts_tr"]
    assert qwen_entries and flux_entries and tts_entries

    qwen_gpus = {e.get("recommended_gpu") for e in qwen_entries}
    flux_gpus = {e.get("recommended_gpu") for e in flux_entries}
    assert qwen_gpus & {"A100", "H100"}, f"qwen_vl missing A100/H100 entry: {qwen_gpus}"
    assert qwen_gpus & {"T4", "L4"}, f"qwen_vl missing L4/T4 alternative: {qwen_gpus}"
    assert flux_gpus & {"A100", "H100"}, f"flux missing A100/H100 entry: {flux_gpus}"
    assert flux_gpus & {"T4", "L4"}, f"flux missing L4/T4 alternative: {flux_gpus}"

    # Verify upgraded R4 quality-first defaults are present in catalog
    repos = {e.get("hf_repo") for e in catalog}
    assert "Qwen/Qwen3.8-27B" in repos, (
        f"Upgraded qwen_vl A100/H100 default missing from models_catalog.json: {repos}"
    )
    assert "diffusers/FLUX.2-dev-bnb-4bit" in repos, (
        f"Upgraded flux A100/H100 default missing from models_catalog.json: {repos}"
    )


@pytest.mark.tier1
@pytest.mark.m4
@pytest.mark.f8
def test_t1_f8_02_default_config_and_gateway_v1_models_expose_upgraded_defaults(
    repo_root: Path,
    start_dashboard: Callable[..., Any],
) -> None:
    """T1-F8-02: Default dashboard config and GET /openai/v1/models expose upgraded catalog models."""
    catalog = json.loads((repo_root / "colab-workers" / "models_catalog.json").read_text(encoding="utf-8"))
    expected_ids = {e["id"] for e in catalog}

    dash = start_dashboard()
    r = httpx.get(f"{dash.openai_base}/models", timeout=5.0)
    assert r.status_code == 200
    exposed_ids = {m["id"] for m in r.json()["data"]}
    assert exposed_ids.issubset(expected_ids | {"qwen25-vl-7b", "flux-1-dev-bnb-4bit", "coqui-xtts-v2-tr"})
    assert len(exposed_ids) >= 3

    st = dash.read_resource_json("colab://status")
    cat_repos = {e["hf_repo"] for e in st.get("catalog", [])}
    assert "Qwen/Qwen3.8-27B" in cat_repos
    assert "diffusers/FLUX.2-dev-bnb-4bit" in cat_repos


@pytest.mark.tier1
@pytest.mark.m4
@pytest.mark.f8
def test_t1_f8_03_qwen_vl_worker_loads_and_serves_upgraded_chat_vision_models(
    start_worker: Callable[..., Any],
) -> None:
    """T1-F8-03: qwen_vl_server.py loads upgraded Qwen3.8-27B and Gemma/Qwen3-VL alternatives cleanly."""
    for repo in (
        "Qwen/Qwen3.8-27B",
        "Qwen/Qwen3-VL-8B-Instruct",
        "google/gemma-4-12B-it",
    ):
        wp = start_worker("qwen_vl", model=repo)
        r = httpx.post(
            f"{wp.base_url}/v1/chat/completions",
            json={"model": repo, "messages": [{"role": "user", "content": "Health and inference check"}]},
            timeout=10.0,
        )
        assert r.status_code == 200, f"Worker failed for model {repo}: {r.status_code} {r.text}"
        assert len(r.json()["choices"][0]["message"]["content"]) > 0
        wp.stop()


@pytest.mark.tier1
@pytest.mark.m4
@pytest.mark.f8
def test_t1_f8_04_flux_worker_loads_and_serves_upgraded_image_models(
    start_worker: Callable[..., Any],
) -> None:
    """T1-F8-04: flux_server.py loads upgraded FLUX.2-dev-bnb-4bit and L4/T4 alternatives and returns valid PNG."""
    for repo in (
        "diffusers/FLUX.2-dev-bnb-4bit",
        "black-forest-labs/FLUX.2-klein-4B",
        "Tongyi-MAI/Z-Image-Turbo",
    ):
        wp = start_worker("flux", model=repo, env_overrides={"E2E_ML_VRAM_GB": "40.0"})
        r = httpx.post(
            f"{wp.base_url}/v1/images/generations",
            json={"prompt": "Studio portrait cube", "size": "512x512", "steps": 4, "response_format": "b64_json"},
            timeout=10.0,
        )
        assert r.status_code == 200, f"FLUX worker failed for {repo}: {r.status_code} {r.text}"
        png = base64.b64decode(r.json()["data"][0]["b64_json"])
        assert png.startswith(b"\x89PNG\r\n\x1a\n")
        wp.stop()


@pytest.mark.tier1
@pytest.mark.m4
@pytest.mark.f8
def test_t1_f8_05_ui_service_card_renders_gpu_tiers_and_upgraded_defaults(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F8-05: UI ServiceCards render all 4 GPU tier options (T4/L4/A100/H100) and upgraded R4 catalog models."""
    ui = start_ui()
    assert ui.page is not None
    grid = ui.page.locator("[data-tour='services-grid']")

    # Open GPU DarkSelect dropdown on the first ServiceCard and assert all 4 GPU tiers exist
    gpu_trigger = grid.locator("button.dark-select-trigger[aria-label='GPU']").first
    assert gpu_trigger.count() == 1
    gpu_trigger.click()
    menu = ui.page.locator(".dark-select-menu").first
    menu.wait_for(timeout=2000)
    gpu_menu_txt = menu.inner_text()
    for tier in ("T4", "L4", "A100", "H100"):
        assert tier in gpu_menu_txt, f"GPU tier {tier} missing from DarkSelect menu: {gpu_menu_txt}"
    ui.page.keyboard.press("Escape")

    # Verify upgraded R4 catalog repos are present in catalog and surfaced in model DarkSelect
    catalog = ui.state["catalog"]
    repos = {m.get("hf_repo") for m in catalog}
    assert "Qwen/Qwen3.8-27B" in repos, (
        f"Upgraded qwen_vl A100/H100 default missing from UI catalog: {repos}"
    )
    assert "diffusers/FLUX.2-dev-bnb-4bit" in repos, (
        f"Upgraded flux A100/H100 default missing from UI catalog: {repos}"
    )

    qwen_up = next(m for m in catalog if m.get("hf_repo") == "Qwen/Qwen3.8-27B")
    model_trigger = grid.locator("button.dark-select-trigger[aria-label='Model']").first
    model_trigger.click()
    model_menu = ui.page.locator(".dark-select-menu").first
    model_menu.wait_for(timeout=2000)
    model_menu_txt = model_menu.inner_text()
    assert qwen_up["name"] in model_menu_txt or "Qwen3.8" in model_menu_txt, (
        f"Upgraded model {qwen_up['name']} missing from model DarkSelect: {model_menu_txt}"
    )


# ===========================================================================
# F10: Spotlight Tutorial Update & SHA Verification (5 tests)
# ===========================================================================


@pytest.mark.tier1
@pytest.mark.m5
@pytest.mark.f10
def test_t1_f10_01_tour_sha_script_check_passes(repo_root: Path) -> None:
    """T1-F10-01: `node scripts/compute-tour-sha.mjs --check` exits 0 with valid TUTORIAL_SHA."""
    ui_dir = repo_root / "ui"
    res = subprocess.run(
        ["node", "scripts/compute-tour-sha.mjs", "--check"],
        cwd=str(ui_dir),
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert res.returncode == 0, f"compute-tour-sha.mjs --check failed:\n{res.stdout}\n{res.stderr}"
    assert "TUTORIAL_SHA ok" in res.stdout


@pytest.mark.tier1
@pytest.mark.m5
@pytest.mark.f10
def test_t1_f10_02_tour_steps_has_all_7_sections_bilingual_and_covers_drive_and_routers(
    repo_root: Path,
) -> None:
    """T1-F10-02: tourSteps.ts defines all 7 sections in TR/EN and covers Drive, dual routers, F13 resources, and F14 selectable shutdown."""
    src = (repo_root / "ui" / "src" / "tour" / "tourSteps.ts").read_text(encoding="utf-8")
    for section in ("dashboard", "chat", "flux", "tts", "mcp", "logs", "settings"):
        assert re.search(rf"\b{section}\s*:", src), f"Missing tour section '{section}' in tourSteps.ts"
    assert "tr:" in src and "en:" in src
    assert re.search(r"Drive", src, re.I), "Spotlight tourSteps.ts must cover Google Drive setup/cache"
    assert re.search(r"Anthropic|Claude", src, re.I) and re.search(r"OpenAI|Codex", src, re.I), (
        "Spotlight tourSteps.ts must cover both OpenAI/Codex and Anthropic/Claude Code routers"
    )
    assert re.search(r"VRAM|CPU|RAM|disk|kaynak|resource|hardware|donanım", src, re.I), (
        "Spotlight tourSteps.ts must cover F13 live VM hardware/resources"
    )
    assert "Terminates every active Colab session" not in src and "tek seferde kapatır" not in src, (
        "Spotlight tourSteps.ts must replace legacy single-click emergency kill-all copy with F14 selectable shutdown"
    )
    assert re.search(r"seç|select|onay|confirm|durdur|shutdown|stop", src, re.I), (
        "Spotlight tourSteps.ts must cover F14 selectable VM shutdown & confirmation"
    )


@pytest.mark.tier1
@pytest.mark.m5
@pytest.mark.f10
def test_t1_f10_03_tour_targets_exist_in_rendered_ui_dom(
    repo_root: Path,
    start_ui: Callable[..., Any],
) -> None:
    """T1-F10-03: Every data-tour target declared in tourSteps.ts exists in its corresponding rendered UI page."""
    src = (repo_root / "ui" / "src" / "tour" / "tourSteps.ts").read_text(encoding="utf-8")
    targets = re.findall(r"target:\s*'([^']+)'", src)
    assert len(targets) >= 14

    ui = start_ui()
    assert ui.page is not None

    found_targets: set[str] = set()
    nav_count = ui.page.locator("nav button.nav-item").count()
    for i in range(nav_count):
        ui.page.locator("nav button.nav-item").nth(i).click()
        time.sleep(0.15)
        for el in ui.page.locator("[data-tour]").all():
            val = el.get_attribute("data-tour")
            if val:
                found_targets.add(val)

    missing = [t for t in targets if t not in found_targets]
    assert missing == [], f"Tour targets missing from rendered UI DOM: {missing}"


@pytest.mark.tier1
@pytest.mark.m5
@pytest.mark.f10
def test_t1_f10_04_tutorial_sha_mismatch_resets_completed_sections_and_syncs(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F10-04: Stale tutorial_sha triggers sync_tutorial_sha, resetting completed_tour_sections and syncing SHA."""
    state = default_ui_dashboard_state()
    state["config"]["tutorial_sha"] = "stale0000000000"
    state["config"]["tutorial_completed"] = True
    state["config"]["completed_tour_sections"] = ["dashboard", "chat"]

    ui = start_ui(initial_state=state)
    assert ui.page is not None
    time.sleep(0.3)

    sync_calls = [c for c in ui.ipc_calls if c["cmd"] == "sync_tutorial_sha"]
    assert sync_calls, "Expected startup sync_tutorial_sha IPC call when SHA mismatches"
    assert ui.state["config"]["tutorial_sha"] != "stale0000000000"
    assert ui.state["config"]["completed_tour_sections"] == []


@pytest.mark.tier1
@pytest.mark.m5
@pytest.mark.f10
def test_t1_f10_05_tour_replay_and_reset_all_tours_flow_in_ui(
    start_ui: Callable[..., Any],
) -> None:
    """T1-F10-05: Settings Reset All Tours action resets tour state cleanly."""
    ui = start_ui()
    assert ui.page is not None
    _click_settings_nav(ui.page)

    reset_btn = ui.page.locator("button").filter(
        has_text=re.compile(r"reset.*tour|replay.*tour|turu sıfırla|turları sıfırla|turlari sifirla", re.I)
    )
    assert reset_btn.count() >= 1, "SettingsPage missing Reset All Tours button"
    reset_btn.first.click()
    time.sleep(0.2)

    assert any(c["cmd"] in ("reset_tutorials", "reset_all_tours", "save_config") for c in ui.ipc_calls)
    assert ui.state["config"]["completed_tour_sections"] == []
    assert ui.state["config"]["tutorial_completed"] is False
