#!/usr/bin/env python3
"""OpenAI-compatible FastAPI multi-model multilingual TTS worker on Google Colab.

Supported verified TTS engines (dynamically switchable per request):
  1. chatterbox-multilingual-tr  (ResembleAI/chatterbox — 23 languages + voice cloning)
  2. coqui-xtts-v2-tr            (coqui/XTTS-v2 — 17 languages + voice cloning)
  3. kokoro-82m                  (hexgrad/Kokoro-82M — 7 languages/locales, 82M fast neural TTS)
  4. qwen3-tts-1.7b              (Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice — 10 languages, 9 speakers)
  5. f5-tts-v1-base              (SWivid/F5-TTS — English/Chinese flow-matching + voice cloning)
  6. f5-tts-turkish              (marduk-ra/F5-TTS-Turkish — fine-tuned Turkish + voice cloning)
  7. mms-tts-tur                 (facebook/mms-tts-* — 28 verified Meta VITS languages)
  8. piper-tr-dfki               (rhasspy/piper-voices — 29 verified ONNX neural languages)

Endpoints:
  - GET  /health
  - GET  /v1/models
  - GET  /v1/voices
  - POST /v1/audio/speech  (returns WAV or MP3 bytes, optional language and reference_audio_b64)
"""

from __future__ import annotations

import argparse
import base64
import gc
import importlib.util
import io
import json
import logging
import math
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import wave
from typing import Any, Callable, Dict, List, Optional, Tuple


def _parse_early_cache_dir(argv: Optional[List[str]] = None) -> str:
    args_list = sys.argv[1:] if argv is None else argv
    for idx, item in enumerate(args_list):
        if item == "--cache-dir" and idx + 1 < len(args_list):
            return args_list[idx + 1]
        if item.startswith("--cache-dir="):
            return item.split("=", 1)[1]
    return os.environ.get("HF_HOME", "")


def configure_cache_dirs(cache_dir: str) -> Optional[str]:
    cleaned = (cache_dir or "").strip()
    if not cleaned:
        return None
    hub_cache = os.path.join(cleaned, "hub")
    torch_cache = os.path.join(cleaned, "torch")
    xdg_cache = os.path.join(cleaned, "xdg")
    os.makedirs(cleaned, exist_ok=True)
    os.makedirs(hub_cache, exist_ok=True)
    os.makedirs(torch_cache, exist_ok=True)
    os.makedirs(xdg_cache, exist_ok=True)
    os.environ["HF_HOME"] = cleaned
    os.environ["HF_HUB_CACHE"] = hub_cache
    os.environ["HUGGINGFACE_HUB_CACHE"] = hub_cache
    os.environ["TRANSFORMERS_CACHE"] = hub_cache
    os.environ["TORCH_HOME"] = torch_cache
    os.environ["XDG_CACHE_HOME"] = xdg_cache
    tts_home = os.path.join(cleaned, "tts")
    os.environ["TTS_HOME"] = tts_home
    os.makedirs(tts_home, exist_ok=True)
    try:
        import cache_staging

        cache_staging.enable_safe_hf_transfer()
    except ImportError:
        pass
    return hub_cache


_EARLY_CACHE_DIR = _parse_early_cache_dir()
if _EARLY_CACHE_DIR:
    configure_cache_dirs(_EARLY_CACHE_DIR)

import numpy as np
import torch
import uvicorn
from fastapi import FastAPI, Request
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import JSONResponse, Response, StreamingResponse
from pydantic import BaseModel, Field

try:
    from tqdm.auto import tqdm as _BaseTqdm
except ImportError:
    _BaseTqdm = None  # type: ignore[assignment,misc]

logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s [tts_turkish_server] %(levelname)s %(message)s",
)
logger = logging.getLogger("tts_turkish_server")


def emit_progress(
    stage: str,
    percent: Optional[float] = None,
    detail: Optional[str] = None,
) -> None:
    payload: Dict[str, Any] = {"stage": stage}
    if percent is not None:
        payload["percent"] = round(max(0.0, min(100.0, float(percent))), 1)
    if detail:
        payload["detail"] = detail
    print(f"[COLAB_PROGRESS] {json.dumps(payload, ensure_ascii=False)}", file=sys.stdout, flush=True)


def _make_colab_tqdm(
    progress_cb: Optional[Callable[[float, str], None]] = None,
) -> Any:
    if _BaseTqdm is None:
        return None

    class _ColabDownloadTqdm(_BaseTqdm):  # type: ignore[misc,valid-type]
        def __init__(self, *args: Any, **kwargs: Any) -> None:
            super().__init__(*args, **kwargs)
            self._last_emit_pct: float = -10.0
            self._last_emit_ts: float = 0.0

        def update(self, n: float = 1) -> Optional[bool]:
            res = super().update(n)
            total = getattr(self, "total", None)
            if total and total > 0:
                pct = (float(self.n) / float(total)) * 100.0
                now = time.monotonic()
                if pct >= 100.0 or (pct - self._last_emit_pct >= 2.0 and now - self._last_emit_ts >= 0.4):
                    self._last_emit_pct = pct
                    self._last_emit_ts = now
                    desc = str(getattr(self, "desc", "") or "tts model").strip()
                    if progress_cb is not None:
                        progress_cb(pct, desc)
                    else:
                        emit_progress("downloading_model", pct, desc)
            return res

    return _ColabDownloadTqdm


_ColabDownloadTqdm = _make_colab_tqdm()


def _error_json(status_code: int, message: str, err_type: str) -> JSONResponse:
    return JSONResponse(
        status_code=status_code,
        content={"error": {"message": message, "type": err_type}},
    )


def _ensure_ready_response(mgr: Any) -> Optional[JSONResponse]:
    if getattr(mgr, "lazy_mode", False):
        return None
    with mgr._progress_lock:
        loaded = mgr.loaded
        error = mgr.error
    if error is not None:
        return _error_json(500, error, "server_error")
    if not loaded:
        return _error_json(503, "Model still loading...", "service_unavailable")
    return None


def collect_system_resources() -> Dict[str, Any]:
    gpu_name: Optional[str] = None
    vram_used_mb: Optional[float] = None
    vram_total_mb: Optional[float] = None

    try:
        cuda_mod = getattr(torch, "cuda", None)
        is_avail_fn = getattr(cuda_mod, "is_available", None)
        if cuda_mod is not None and callable(is_avail_fn) and is_avail_fn():
            get_name_fn = getattr(cuda_mod, "get_device_name", None)
            if callable(get_name_fn):
                try:
                    raw_name = get_name_fn(0)
                    if isinstance(raw_name, str) and raw_name.strip():
                        gpu_name = raw_name.strip()
                except Exception:
                    pass

            get_props_fn = getattr(cuda_mod, "get_device_properties", None)
            props = None
            if callable(get_props_fn):
                try:
                    props = get_props_fn(0)
                except Exception:
                    props = None

            if gpu_name is None and props is not None:
                prop_name = getattr(props, "name", None)
                if isinstance(prop_name, str) and prop_name.strip():
                    gpu_name = prop_name.strip()

            mem_info_fn = getattr(cuda_mod, "mem_get_info", None)
            if callable(mem_info_fn):
                try:
                    free_b, total_b = mem_info_fn(0)
                    if total_b and float(total_b) > 0:
                        vram_total_mb = round(float(total_b) / 1048576.0, 1)
                        vram_used_mb = round(max(0.0, float(total_b) - float(free_b)) / 1048576.0, 1)
                except Exception:
                    pass

            if (vram_total_mb is None or vram_used_mb is None) and props is not None:
                total_mem = getattr(props, "total_memory", None)
                if total_mem and float(total_mem) > 0:
                    if vram_total_mb is None:
                        vram_total_mb = round(float(total_mem) / 1048576.0, 1)
                    alloc_fn = getattr(cuda_mod, "memory_allocated", None)
                    res_fn = getattr(cuda_mod, "memory_reserved", None)
                    if callable(alloc_fn) or callable(res_fn):
                        try:
                            alloc_b = float(alloc_fn(0)) if callable(alloc_fn) else 0.0
                        except Exception:
                            alloc_b = 0.0
                        try:
                            res_b = float(res_fn(0)) if callable(res_fn) else 0.0
                        except Exception:
                            res_b = 0.0
                        if vram_used_mb is None:
                            vram_used_mb = round(max(0.0, alloc_b, res_b) / 1048576.0, 1)
    except Exception:
        pass

    if gpu_name is None or vram_total_mb is None or vram_used_mb is None:
        try:
            proc = subprocess.run(
                [
                    "nvidia-smi",
                    "--query-gpu=name,memory.used,memory.total",
                    "--format=csv,noheader,nounits",
                ],
                capture_output=True,
                text=True,
                timeout=2.0,
                check=False,
            )
            if proc.returncode == 0 and proc.stdout:
                for line in proc.stdout.splitlines():
                    cleaned = line.strip()
                    if not cleaned:
                        continue
                    parts = [p.strip() for p in cleaned.split(",")]
                    if len(parts) >= 3:
                        raw_gpu, raw_used, raw_total = parts[0], parts[1], parts[2]
                        if gpu_name is None and raw_gpu and "n/a" not in raw_gpu.lower():
                            gpu_name = raw_gpu
                        if vram_used_mb is None and raw_used and "n/a" not in raw_used.lower():
                            try:
                                val = float(raw_used)
                                if math.isfinite(val) and val >= 0.0:
                                    vram_used_mb = round(val, 1)
                            except ValueError:
                                pass
                        if vram_total_mb is None and raw_total and "n/a" not in raw_total.lower():
                            try:
                                val = float(raw_total)
                                if math.isfinite(val) and val > 0.0:
                                    vram_total_mb = round(val, 1)
                            except ValueError:
                                pass
                    break
        except Exception:
            pass

    ram_used_mb: Optional[float] = None
    ram_total_mb: Optional[float] = None
    try:
        import psutil  # type: ignore[import-not-found]

        vm = psutil.virtual_memory()
        if vm.total and vm.total > 0:
            ram_total_mb = round(float(vm.total) / 1048576.0, 1)
            ram_used_mb = round(max(0.0, float(vm.total) - float(vm.available)) / 1048576.0, 1)
    except Exception:
        pass

    if ram_total_mb is None or ram_used_mb is None:
        try:
            meminfo: Dict[str, float] = {}
            with open("/proc/meminfo", "r", encoding="utf-8") as fh:
                for line in fh:
                    if ":" not in line:
                        continue
                    key, val_part = line.split(":", 1)
                    tokens = val_part.strip().split()
                    if not tokens:
                        continue
                    try:
                        meminfo[key.strip()] = float(tokens[0])
                    except ValueError:
                        continue
            total_kb = meminfo.get("MemTotal")
            if total_kb is not None and total_kb > 0:
                if ram_total_mb is None:
                    ram_total_mb = round(total_kb / 1024.0, 1)
                avail_kb = meminfo.get("MemAvailable")
                if avail_kb is None and "MemFree" in meminfo:
                    avail_kb = (
                        meminfo["MemFree"]
                        + meminfo.get("Buffers", 0.0)
                        + meminfo.get("Cached", 0.0)
                    )
                if avail_kb is not None and ram_used_mb is None:
                    ram_used_mb = round(max(0.0, total_kb - avail_kb) / 1024.0, 1)
        except Exception:
            pass

    if ram_total_mb is None and hasattr(os, "sysconf"):
        try:
            page_size = os.sysconf("SC_PAGE_SIZE")
            phys_pages = os.sysconf("SC_PHYS_PAGES")
            if page_size > 0 and phys_pages > 0:
                total_b = float(page_size) * float(phys_pages)
                ram_total_mb = round(total_b / 1048576.0, 1)
                if ram_used_mb is None:
                    try:
                        avail_pages = os.sysconf("SC_AVPHYS_PAGES")
                        if avail_pages >= 0:
                            avail_b = float(page_size) * float(avail_pages)
                            ram_used_mb = round(max(0.0, total_b - avail_b) / 1048576.0, 1)
                    except (ValueError, OSError):
                        pass
        except (ValueError, OSError):
            pass

    disk_used_gb: Optional[float] = None
    disk_total_gb: Optional[float] = None
    try:
        disk_target = "/content" if os.path.exists("/content") else "/"
        usage = shutil.disk_usage(disk_target)
        if usage.total > 0:
            disk_total_gb = round(float(usage.total) / (1024.0 ** 3), 2)
            disk_used_gb = round(float(usage.used) / (1024.0 ** 3), 2)
    except OSError:
        pass

    raw_cpu = os.cpu_count()
    cpu_cores: Optional[int] = int(raw_cpu) if isinstance(raw_cpu, int) and raw_cpu >= 1 else None

    return {
        "gpu_name": gpu_name,
        "gpu_model": gpu_name,
        "vram_used_mb": vram_used_mb,
        "vram_total_mb": vram_total_mb,
        "vram_used_gb": round(vram_used_mb / 1024.0, 2) if vram_used_mb is not None else None,
        "vram_total_gb": round(vram_total_mb / 1024.0, 2) if vram_total_mb is not None else None,
        "ram_used_mb": ram_used_mb,
        "ram_total_mb": ram_total_mb,
        "ram_used_gb": round(ram_used_mb / 1024.0, 2) if ram_used_mb is not None else None,
        "ram_total_gb": round(ram_total_mb / 1024.0, 2) if ram_total_mb is not None else None,
        "disk_used_gb": disk_used_gb,
        "disk_total_gb": disk_total_gb,
        "cpu_cores": cpu_cores,
    }


ENGINE_PIP_PACKAGES: Dict[str, Tuple[str, Optional[str]]] = {
    "chatterbox": ("chatterbox", "chatterbox-tts"),
    "xtts_v2": ("TTS", "coqui-tts"),
    "kokoro": ("kokoro", "kokoro"),
    "qwen3_tts": ("qwen_tts", "qwen-tts"),
    "f5_tts_tr": ("f5_tts", "f5-tts"),
    "f5_tts_v1": ("f5_tts", "f5-tts"),
    "piper_tr": ("piper", "piper-tts"),
    "custom_piper": ("piper", "piper-tts"),
    "mms_tur": ("transformers", None),
}


def _ensure_engine_package(engine: str) -> None:
    spec_info = ENGINE_PIP_PACKAGES.get(engine)
    if spec_info is None:
        return
    mod_name, pkg_name = spec_info
    if pkg_name is None:
        return
    if importlib.util.find_spec(mod_name) is not None:
        return
    logger.info("Installing missing TTS engine dependency '%s' for '%s'", pkg_name, engine)
    emit_progress("installing_deps", None, f"Installing {pkg_name}...")
    proc = subprocess.run(
        [sys.executable, "-m", "pip", "install", "-q", pkg_name],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        err_text = (proc.stderr or proc.stdout or "").strip()
        raise RuntimeError(
            f"Failed to install TTS package '{pkg_name}' for engine '{engine}': {err_text}"
        )


ENGINE_ALIASES: Dict[str, str] = {
    "chatterbox-multilingual-tr": "chatterbox",
    "resembleai/chatterbox": "chatterbox",
    "chatterbox": "chatterbox",
    "coqui-xtts-v2-tr": "xtts_v2",
    "coqui/xtts-v2": "xtts_v2",
    "xtts_v2": "xtts_v2",
    "xtts-v2": "xtts_v2",
    "kokoro-82m": "kokoro",
    "hexgrad/kokoro-82m": "kokoro",
    "kokoro": "kokoro",
    "qwen3-tts-1.7b": "qwen3_tts",
    "qwen/qwen3-tts-12hz-1.7b-customvoice": "qwen3_tts",
    "qwen3-tts": "qwen3_tts",
    "qwen3_tts": "qwen3_tts",
    "f5-tts-v1-base": "f5_tts_v1",
    "swivid/f5-tts": "f5_tts_v1",
    "f5_tts_v1": "f5_tts_v1",
    "f5-tts-turkish": "f5_tts_tr",
    "marduk-ra/f5-tts-turkish": "f5_tts_tr",
    "f5_tts_tr": "f5_tts_tr",
    "mms-tts-tur": "mms_tur",
    "facebook/mms-tts-tur": "mms_tur",
    "mms_tur": "mms_tur",
    "piper-tr-dfki": "piper_tr",
    "rhasspy/piper-voices": "piper_tr",
    "piper_tr": "piper_tr",
    "tr_tr-dfki-medium": "piper_tr",
}

LANGUAGE_LABELS: Dict[str, Dict[str, str]] = {
    "tr": {"en": "Turkish", "tr": "Türkçe"},
    "en": {"en": "English", "tr": "İngilizce"},
    "en-gb": {"en": "English (UK)", "tr": "İngilizce (Birleşik Krallık)"},
    "de": {"en": "German", "tr": "Almanca"},
    "fr": {"en": "French", "tr": "Fransızca"},
    "es": {"en": "Spanish", "tr": "İspanyolca"},
    "it": {"en": "Italian", "tr": "İtalyanca"},
    "pt": {"en": "Portuguese", "tr": "Portekizce"},
    "ru": {"en": "Russian", "tr": "Rusça"},
    "ar": {"en": "Arabic", "tr": "Arapça"},
    "zh": {"en": "Chinese", "tr": "Çince"},
    "ja": {"en": "Japanese", "tr": "Japonca"},
    "ko": {"en": "Korean", "tr": "Korece"},
    "hi": {"en": "Hindi", "tr": "Hintçe"},
    "nl": {"en": "Dutch", "tr": "Felemenkçe"},
    "pl": {"en": "Polish", "tr": "Lehçe"},
    "sv": {"en": "Swedish", "tr": "İsveççe"},
    "no": {"en": "Norwegian", "tr": "Norveççe"},
    "da": {"en": "Danish", "tr": "Danca"},
    "fi": {"en": "Finnish", "tr": "Fince"},
    "cs": {"en": "Czech", "tr": "Çekçe"},
    "hu": {"en": "Hungarian", "tr": "Macarca"},
    "ro": {"en": "Romanian", "tr": "Rumence"},
    "uk": {"en": "Ukrainian", "tr": "Ukraynaca"},
    "el": {"en": "Greek", "tr": "Yunanca"},
    "he": {"en": "Hebrew", "tr": "İbranice"},
    "fa": {"en": "Persian", "tr": "Farsça"},
    "vi": {"en": "Vietnamese", "tr": "Vietnamca"},
    "id": {"en": "Indonesian", "tr": "Endonezce"},
    "th": {"en": "Thai", "tr": "Tayca"},
    "ms": {"en": "Malay", "tr": "Malayca"},
    "ca": {"en": "Catalan", "tr": "Katalanca"},
    "bg": {"en": "Bulgarian", "tr": "Bulgarca"},
    "sr": {"en": "Serbian", "tr": "Sırpça"},
    "sk": {"en": "Slovak", "tr": "Slovakça"},
    "sl": {"en": "Slovenian", "tr": "Slovence"},
    "sw": {"en": "Swahili", "tr": "Svahili"},
    "az": {"en": "Azerbaijani", "tr": "Azerice"},
}

LANGUAGE_ALIASES: Dict[str, str] = {
    "tr-tr": "tr",
    "tur": "tr",
    "turkish": "tr",
    "türkçe": "tr",
    "en-us": "en",
    "eng": "en",
    "english": "en",
    "american": "en",
    "en-uk": "en-gb",
    "british": "en-gb",
    "zh-cn": "zh",
    "zh-hans": "zh",
    "zh-sg": "zh",
    "cmn": "zh",
    "chinese": "zh",
    "mandarin": "zh",
    "de-de": "de",
    "deu": "de",
    "german": "de",
    "fr-fr": "fr",
    "fr-ca": "fr",
    "fra": "fr",
    "french": "fr",
    "es-es": "es",
    "es-mx": "es",
    "spa": "es",
    "spanish": "es",
    "it-it": "it",
    "ita": "it",
    "italian": "it",
    "pt-br": "pt",
    "pt-pt": "pt",
    "por": "pt",
    "portuguese": "pt",
    "ru-ru": "ru",
    "rus": "ru",
    "russian": "ru",
    "ar-sa": "ar",
    "ar-eg": "ar",
    "ara": "ar",
    "arabic": "ar",
    "ja-jp": "ja",
    "jpn": "ja",
    "japanese": "ja",
    "ko-kr": "ko",
    "kor": "ko",
    "korean": "ko",
    "hi-in": "hi",
    "hin": "hi",
    "hindi": "hi",
    "nl-nl": "nl",
    "nld": "nl",
    "dutch": "nl",
    "pl-pl": "pl",
    "pol": "pl",
    "polish": "pl",
    "nb": "no",
    "nn": "no",
    "no-no": "no",
    "norwegian": "no",
    "sv-se": "sv",
    "swe": "sv",
    "swedish": "sv",
    "da-dk": "da",
    "danish": "da",
    "fi-fi": "fi",
    "fin": "fi",
    "finnish": "fi",
    "cs-cz": "cs",
    "czech": "cs",
    "hu-hu": "hu",
    "hun": "hu",
    "hungarian": "hu",
    "ro-ro": "ro",
    "ron": "ro",
    "romanian": "ro",
    "uk-ua": "uk",
    "ukr": "uk",
    "ukrainian": "uk",
    "el-gr": "el",
    "ell": "el",
    "greek": "el",
    "he-il": "he",
    "heb": "he",
    "hebrew": "he",
    "fa-ir": "fa",
    "fas": "fa",
    "persian": "fa",
    "vi-vn": "vi",
    "vie": "vi",
    "vietnamese": "vi",
    "id-id": "id",
    "ind": "id",
    "indonesian": "id",
    "th-th": "th",
    "tha": "th",
    "thai": "th",
    "ms-my": "ms",
    "zlm": "ms",
    "malay": "ms",
    "ca-es": "ca",
    "cat": "ca",
    "catalan": "ca",
    "bg-bg": "bg",
    "bul": "bg",
    "bulgarian": "bg",
    "sr-rs": "sr",
    "serbian": "sr",
    "sk-sk": "sk",
    "slovak": "sk",
    "sl-si": "sl",
    "slovenian": "sl",
    "sw-ke": "sw",
    "swh": "sw",
    "swahili": "sw",
    "az-az": "az",
    "azj": "az",
    "azerbaijani": "az",
}

CHATTERBOX_LANGUAGES: List[str] = [
    "tr", "en", "ar", "da", "de", "el", "es", "fi", "fr", "he", "hi",
    "it", "ja", "ko", "ms", "nl", "no", "pl", "pt", "ru", "sv", "sw", "zh",
]

XTTS_LANGUAGES: List[str] = [
    "tr", "en", "es", "fr", "de", "it", "pt", "pl", "ru", "nl",
    "cs", "ar", "zh", "hu", "ko", "ja", "hi",
]
XTTS_API_LANG_MAP: Dict[str, str] = {"zh": "zh-cn"}

KOKORO_LANG_CONFIG: Dict[str, Dict[str, Any]] = {
    "en": {
        "lang_code": "a",
        "voices": [
            "af_heart", "af_bella", "af_nicole", "af_sarah", "af_sky", "af_nova",
            "af_aoede", "am_adam", "am_michael", "am_fenrir", "am_puck",
        ],
    },
    "en-gb": {
        "lang_code": "b",
        "voices": [
            "bf_emma", "bf_isabella", "bf_alice", "bf_lily",
            "bm_george", "bm_lewis", "bm_daniel", "bm_fable",
        ],
    },
    "es": {"lang_code": "e", "voices": ["ef_dora", "em_alex", "em_santa"]},
    "fr": {"lang_code": "f", "voices": ["ff_siwis"]},
    "hi": {"lang_code": "h", "voices": ["hf_alpha", "hf_beta", "hm_omega", "hm_psi"]},
    "it": {"lang_code": "i", "voices": ["if_sara", "im_nicola"]},
    "pt": {"lang_code": "p", "voices": ["pf_dora", "pm_alex", "pm_santa"]},
}
KOKORO_LANGUAGES: List[str] = list(KOKORO_LANG_CONFIG.keys())
KOKORO_ALL_VOICES: List[str] = [
    v for cfg in KOKORO_LANG_CONFIG.values() for v in cfg["voices"]
]

QWEN3_TTS_LANG_MAP: Dict[str, str] = {
    "en": "English",
    "zh": "Chinese",
    "de": "German",
    "es": "Spanish",
    "fr": "French",
    "it": "Italian",
    "ja": "Japanese",
    "ko": "Korean",
    "pt": "Portuguese",
    "ru": "Russian",
}
QWEN3_TTS_LANGUAGES: List[str] = list(QWEN3_TTS_LANG_MAP.keys())
QWEN3_TTS_SPEAKERS: List[str] = [
    "Ryan", "Aiden", "Vivian", "Serena", "Uncle_Fu", "Dylan", "Eric", "Ono_Anna", "Sohee",
]
QWEN3_TTS_SPEAKER_LOOKUP: Dict[str, str] = {s.lower(): s for s in QWEN3_TTS_SPEAKERS}

F5_V1_LANGUAGES: List[str] = ["en", "zh"]
F5_TR_LANGUAGES: List[str] = ["tr"]

MMS_LANG_REPOS: Dict[str, str] = {
    "tr": "facebook/mms-tts-tur",
    "en": "facebook/mms-tts-eng",
    "ar": "facebook/mms-tts-ara",
    "az": "facebook/mms-tts-azj-script_latin",
    "bg": "facebook/mms-tts-bul",
    "ca": "facebook/mms-tts-cat",
    "de": "facebook/mms-tts-deu",
    "el": "facebook/mms-tts-ell",
    "es": "facebook/mms-tts-spa",
    "fa": "facebook/mms-tts-fas",
    "fi": "facebook/mms-tts-fin",
    "fr": "facebook/mms-tts-fra",
    "he": "facebook/mms-tts-heb",
    "hi": "facebook/mms-tts-hin",
    "hu": "facebook/mms-tts-hun",
    "id": "facebook/mms-tts-ind",
    "ko": "facebook/mms-tts-kor",
    "ms": "facebook/mms-tts-zlm",
    "nl": "facebook/mms-tts-nld",
    "pl": "facebook/mms-tts-pol",
    "pt": "facebook/mms-tts-por",
    "ro": "facebook/mms-tts-ron",
    "ru": "facebook/mms-tts-rus",
    "sv": "facebook/mms-tts-swe",
    "sw": "facebook/mms-tts-swh",
    "th": "facebook/mms-tts-tha",
    "uk": "facebook/mms-tts-ukr",
    "vi": "facebook/mms-tts-vie",
}
MMS_LANGUAGES: List[str] = list(MMS_LANG_REPOS.keys())

PIPER_LANG_VOICES: Dict[str, Tuple[str, str, str]] = {
    "tr": ("tr_TR-dfki-medium", "tr/tr_TR/dfki/medium/tr_TR-dfki-medium.onnx", "tr/tr_TR/dfki/medium/tr_TR-dfki-medium.onnx.json"),
    "en": ("en_US-lessac-medium", "en/en_US/lessac/medium/en_US-lessac-medium.onnx", "en/en_US/lessac/medium/en_US-lessac-medium.onnx.json"),
    "ar": ("ar_JO-kareem-medium", "ar/ar_JO/kareem/medium/ar_JO-kareem-medium.onnx", "ar/ar_JO/kareem/medium/ar_JO-kareem-medium.onnx.json"),
    "bg": ("bg_BG-dimitar-medium", "bg/bg_BG/dimitar/medium/bg_BG-dimitar-medium.onnx", "bg/bg_BG/dimitar/medium/bg_BG-dimitar-medium.onnx.json"),
    "ca": ("ca_ES-upc_ona-medium", "ca/ca_ES/upc_ona/medium/ca_ES-upc_ona-medium.onnx", "ca/ca_ES/upc_ona/medium/ca_ES-upc_ona-medium.onnx.json"),
    "cs": ("cs_CZ-jirka-medium", "cs/cs_CZ/jirka/medium/cs_CZ-jirka-medium.onnx", "cs/cs_CZ/jirka/medium/cs_CZ-jirka-medium.onnx.json"),
    "da": ("da_DK-talesyntese-medium", "da/da_DK/talesyntese/medium/da_DK-talesyntese-medium.onnx", "da/da_DK/talesyntese/medium/da_DK-talesyntese-medium.onnx.json"),
    "de": ("de_DE-thorsten-medium", "de/de_DE/thorsten/medium/de_DE-thorsten-medium.onnx", "de/de_DE/thorsten/medium/de_DE-thorsten-medium.onnx.json"),
    "el": ("el_GR-rapunzelina-low", "el/el_GR/rapunzelina/low/el_GR-rapunzelina-low.onnx", "el/el_GR/rapunzelina/low/el_GR-rapunzelina-low.onnx.json"),
    "es": ("es_ES-davefx-medium", "es/es_ES/davefx/medium/es_ES-davefx-medium.onnx", "es/es_ES/davefx/medium/es_ES-davefx-medium.onnx.json"),
    "fa": ("fa_IR-amir-medium", "fa/fa_IR/amir/medium/fa_IR-amir-medium.onnx", "fa/fa_IR/amir/medium/fa_IR-amir-medium.onnx.json"),
    "fi": ("fi_FI-harri-medium", "fi/fi_FI/harri/medium/fi_FI-harri-medium.onnx", "fi/fi_FI/harri/medium/fi_FI-harri-medium.onnx.json"),
    "fr": ("fr_FR-siwis-medium", "fr/fr_FR/siwis/medium/fr_FR-siwis-medium.onnx", "fr/fr_FR/siwis/medium/fr_FR-siwis-medium.onnx.json"),
    "hu": ("hu_HU-anna-medium", "hu/hu_HU/anna/medium/hu_HU-anna-medium.onnx", "hu/hu_HU/anna/medium/hu_HU-anna-medium.onnx.json"),
    "it": ("it_IT-paola-medium", "it/it_IT/paola/medium/it_IT-paola-medium.onnx", "it/it_IT/paola/medium/it_IT-paola-medium.onnx.json"),
    "nl": ("nl_NL-mls-medium", "nl/nl_NL/mls/medium/nl_NL-mls-medium.onnx", "nl/nl_NL/mls/medium/nl_NL-mls-medium.onnx.json"),
    "no": ("no_NO-talesyntese-medium", "no/no_NO/talesyntese/medium/no_NO-talesyntese-medium.onnx", "no/no_NO/talesyntese/medium/no_NO-talesyntese-medium.onnx.json"),
    "pl": ("pl_PL-gosia-medium", "pl/pl_PL/gosia/medium/pl_PL-gosia-medium.onnx", "pl/pl_PL/gosia/medium/pl_PL-gosia-medium.onnx.json"),
    "pt": ("pt_BR-faber-medium", "pt/pt_BR/faber/medium/pt_BR-faber-medium.onnx", "pt/pt_BR/faber/medium/pt_BR-faber-medium.onnx.json"),
    "ro": ("ro_RO-mihai-medium", "ro/ro_RO/mihai/medium/ro_RO-mihai-medium.onnx", "ro/ro_RO/mihai/medium/ro_RO-mihai-medium.onnx.json"),
    "ru": ("ru_RU-denis-medium", "ru/ru_RU/denis/medium/ru_RU-denis-medium.onnx", "ru/ru_RU/denis/medium/ru_RU-denis-medium.onnx.json"),
    "sk": ("sk_SK-lili-medium", "sk/sk_SK/lili/medium/sk_SK-lili-medium.onnx", "sk/sk_SK/lili/medium/sk_SK-lili-medium.onnx.json"),
    "sl": ("sl_SI-artur-medium", "sl/sl_SI/artur/medium/sl_SI-artur-medium.onnx", "sl/sl_SI/artur/medium/sl_SI-artur-medium.onnx.json"),
    "sr": ("sr_RS-serbski_institut-medium", "sr/sr_RS/serbski_institut/medium/sr_RS-serbski_institut-medium.onnx", "sr/sr_RS/serbski_institut/medium/sr_RS-serbski_institut-medium.onnx.json"),
    "sv": ("sv_SE-nst-medium", "sv/sv_SE/nst/medium/sv_SE-nst-medium.onnx", "sv/sv_SE/nst/medium/sv_SE-nst-medium.onnx.json"),
    "sw": ("sw_CD-lanfrica-medium", "sw/sw_CD/lanfrica/medium/sw_CD-lanfrica-medium.onnx", "sw/sw_CD/lanfrica/medium/sw_CD-lanfrica-medium.onnx.json"),
    "uk": ("uk_UA-ukrainian_tts-medium", "uk/uk_UA/ukrainian_tts/medium/uk_UA-ukrainian_tts-medium.onnx", "uk/uk_UA/ukrainian_tts/medium/uk_UA-ukrainian_tts-medium.onnx.json"),
    "vi": ("vi_VN-vais1000-medium", "vi/vi_VN/vais1000/medium/vi_VN-vais1000-medium.onnx", "vi/vi_VN/vais1000/medium/vi_VN-vais1000-medium.onnx.json"),
    "zh": ("zh_CN-huayan-medium", "zh/zh_CN/huayan/medium/zh_CN-huayan-medium.onnx", "zh/zh_CN/huayan/medium/zh_CN-huayan-medium.onnx.json"),
}
PIPER_LANGUAGES: List[str] = list(PIPER_LANG_VOICES.keys())

CATALOG_MODELS: List[Dict[str, Any]] = [
    {
        "id": "chatterbox-multilingual-tr",
        "name": "Chatterbox Multilingual (23 Languages + Voice Clone)",
        "hf_repo": "ResembleAI/chatterbox",
        "engine": "chatterbox",
        "supports_voice_clone": True,
        "default_language": "tr",
        "supported_languages": CHATTERBOX_LANGUAGES,
        "voices": ["default"],
    },
    {
        "id": "coqui-xtts-v2-tr",
        "name": "Coqui XTTS-v2 (17 Languages + Voice Clone)",
        "hf_repo": "coqui/XTTS-v2",
        "engine": "xtts_v2",
        "supports_voice_clone": True,
        "default_language": "tr",
        "supported_languages": XTTS_LANGUAGES,
        "voices": [
            "Claribel Dervla",
            "Daisy Studious",
            "Gracie Wise",
            "Tammie Ema",
            "Alison Dietlinde",
            "Andrew Chipper",
            "Badr Odhiambo",
            "Damien Black",
        ],
    },
    {
        "id": "kokoro-82m",
        "name": "Kokoro-82M (Fast Multilingual Neural TTS)",
        "hf_repo": "hexgrad/Kokoro-82M",
        "engine": "kokoro",
        "supports_voice_clone": False,
        "default_language": "en",
        "supported_languages": KOKORO_LANGUAGES,
        "voices": KOKORO_ALL_VOICES,
        "voices_by_language": {lang: cfg["voices"] for lang, cfg in KOKORO_LANG_CONFIG.items()},
    },
    {
        "id": "qwen3-tts-1.7b",
        "name": "Qwen3-TTS 1.7B CustomVoice (10 Languages)",
        "hf_repo": "Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice",
        "engine": "qwen3_tts",
        "supports_voice_clone": False,
        "default_language": "en",
        "supported_languages": QWEN3_TTS_LANGUAGES,
        "voices": QWEN3_TTS_SPEAKERS,
    },
    {
        "id": "f5-tts-v1-base",
        "name": "F5-TTS v1 Base (EN/ZH + Voice Clone)",
        "hf_repo": "SWivid/F5-TTS",
        "engine": "f5_tts_v1",
        "supports_voice_clone": True,
        "default_language": "en",
        "supported_languages": F5_V1_LANGUAGES,
        "voices": ["default"],
    },
    {
        "id": "f5-tts-turkish",
        "name": "F5-TTS Turkish (Fine-Tuned + Voice Clone)",
        "hf_repo": "marduk-ra/F5-TTS-Turkish",
        "engine": "f5_tts_tr",
        "supports_voice_clone": True,
        "default_language": "tr",
        "supported_languages": F5_TR_LANGUAGES,
        "voices": ["default"],
    },
    {
        "id": "mms-tts-tur",
        "name": "Meta MMS-TTS (28 Languages, Fast VITS)",
        "hf_repo": "facebook/mms-tts-tur",
        "engine": "mms_tur",
        "supports_voice_clone": False,
        "default_language": "tr",
        "supported_languages": MMS_LANGUAGES,
        "voices": ["mms-tur"],
        "voices_by_language": {lang: [f"mms-{repo.split('mms-tts-', 1)[-1]}"] for lang, repo in MMS_LANG_REPOS.items()},
    },
    {
        "id": "piper-tr-dfki",
        "name": "Piper Neural ONNX (29 Languages)",
        "hf_repo": "rhasspy/piper-voices",
        "engine": "piper_tr",
        "supports_voice_clone": False,
        "default_language": "tr",
        "supported_languages": PIPER_LANGUAGES,
        "voices": [entry[0] for entry in PIPER_LANG_VOICES.values()],
        "voices_by_language": {lang: [entry[0]] for lang, entry in PIPER_LANG_VOICES.items()},
    },
]

CATALOG_BY_ENGINE: Dict[str, Dict[str, Any]] = {m["engine"]: m for m in CATALOG_MODELS}
GENERIC_VOICE_ALIASES = {"", "default", "default_tr", "alloy"}


class SpeechRequest(BaseModel):
    model: Optional[str] = None
    input: str = Field(..., min_length=1)
    voice: Optional[str] = "default"
    language: Optional[str] = None
    response_format: str = Field(default="wav")
    speed: float = Field(default=1.0, ge=0.5, le=2.0)
    reference_audio_b64: Optional[str] = None
    reference_text: Optional[str] = None


def _is_custom_tts_target(raw: str, default_model: str) -> bool:
    cleaned = (raw or "").strip()
    if not cleaned:
        return False
    if cleaned.startswith("drive:") or cleaned.startswith("/content/drive/MyDrive/"):
        return True
    env_source = (os.environ.get("MODEL_SOURCE") or "").strip().lower()
    env_custom = (os.environ.get("MODEL_IS_CUSTOM") or "").strip().lower() in ("1", "true", "yes")
    env_drive_path = (os.environ.get("MODEL_DRIVE_PATH") or "").strip()
    env_model_id = (os.environ.get("MODEL_ID") or "").strip().lower()
    is_default_match = (
        cleaned.lower() == (default_model or "").strip().lower()
        or (bool(env_model_id) and cleaned.lower() == env_model_id)
    )
    if is_default_match and (env_source == "google_drive" or bool(env_drive_path) or env_custom):
        return True
    return False


def resolve_engine(model_name: Optional[str], default_model: str) -> str:
    raw_orig = (model_name or default_model).strip()
    if _is_custom_tts_target(raw_orig, default_model):
        return "custom_model"
    raw = raw_orig.lower()
    if raw in ENGINE_ALIASES:
        return ENGINE_ALIASES[raw]
    if "kokoro" in raw:
        return "kokoro"
    if "qwen3-tts" in raw or "qwen3_tts" in raw or ("qwen" in raw and "tts" in raw):
        return "qwen3_tts"
    if "chatterbox" in raw:
        return "chatterbox"
    if "xtts" in raw:
        return "xtts_v2"
    if "f5" in raw:
        if "turk" in raw or "marduk" in raw or "_tr" in raw or "-tr" in raw:
            return "f5_tts_tr"
        if "v1" in raw or "base" in raw or "swivid" in raw:
            return "f5_tts_v1"
        return "f5_tts_tr"
    if "mms" in raw:
        return "mms_tur"
    if "piper" in raw or "dfki" in raw:
        return "piper_tr"
    supported_ids = ", ".join(m["id"] for m in CATALOG_MODELS)
    raise ValueError(f"Unknown Turkish TTS model '{model_name}'. Supported: {supported_ids}")


def resolve_language(engine: str, requested: Optional[str]) -> str:
    entry = CATALOG_BY_ENGINE.get(engine)
    if entry is None:
        raise ValueError(f"Unsupported engine: {engine}")
    supported: List[str] = entry["supported_languages"]
    default_lang: str = entry["default_language"]
    if requested is None or not requested.strip():
        return default_lang
    norm = requested.strip().lower().replace("_", "-")
    if norm in supported:
        return norm
    aliased = LANGUAGE_ALIASES.get(norm)
    if aliased and aliased in supported:
        return aliased
    # Fallback from regional tag (e.g. "en-gb" -> "en", "sv-se" -> "sv")
    base = (aliased or norm).split("-", 1)[0]
    if base in supported:
        return base
    raise ValueError(
        f"Unsupported language '{requested}' for model '{entry['id']}'. "
        f"Supported languages: {', '.join(supported)}"
    )


def float32_to_wav_bytes(audio: np.ndarray, sample_rate: int) -> bytes:
    arr = np.asarray(audio, dtype=np.float32).squeeze()
    arr = np.clip(arr, -1.0, 1.0)
    pcm16 = (arr * 32767.0).astype(np.int16)
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
        wf.writeframes(pcm16.tobytes())
    return buf.getvalue()


def wav_bytes_to_mp3(wav_bytes: bytes) -> bytes:
    proc = subprocess.run(
        ["ffmpeg", "-y", "-f", "wav", "-i", "pipe:0", "-f", "mp3", "-b:a", "192k", "pipe:1"],
        input=wav_bytes,
        capture_output=True,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"ffmpeg MP3 conversion failed: {proc.stderr.decode(errors='ignore')}")
    return proc.stdout


def decode_reference_audio(b64_data: str) -> str:
    raw = b64_data.split(",", 1)[-1] if b64_data.startswith("data:") else b64_data
    audio_bytes = base64.b64decode(raw)
    tmp = tempfile.NamedTemporaryFile(suffix=".wav", delete=False)
    tmp.write(audio_bytes)
    tmp.flush()
    tmp.close()
    return tmp.name


def _default_variant_for_engine(engine: str) -> Optional[str]:
    if engine == "mms_tur":
        return MMS_LANG_REPOS["tr"]
    if engine == "piper_tr":
        return PIPER_LANG_VOICES["tr"][0]
    return None


def _piper_spec_for_variant(variant: Optional[str]) -> Tuple[str, str, str]:
    if variant:
        for spec in PIPER_LANG_VOICES.values():
            if spec[0] == variant:
                return spec
    return PIPER_LANG_VOICES["tr"]


class TurkishTTSManager:
    def __init__(
        self,
        default_model: str,
        lazy_mode: bool = False,
        cache_dir: Optional[str] = None,
    ) -> None:
        self.default_model = default_model
        self.lazy_mode = lazy_mode
        self.cache_dir = (cache_dir or "").strip() or None
        self.active_engine: Optional[str] = None
        self.active_variant: Optional[str] = None
        self.custom_format: Optional[str] = None
        self.engine_obj: Any = None
        self.device: str = "cuda" if torch.cuda.is_available() else "cpu"
        self.loaded: bool = False
        self.stage: str = "starting"
        self.percent: float = 0.0
        self.detail: str = f"Starting {default_model}"
        self.error: Optional[str] = None
        self._lock = threading.Lock()
        self._progress_lock = threading.Lock()

    def _set_progress(
        self,
        stage: str,
        percent: Optional[float] = None,
        detail: Optional[str] = None,
        error: Optional[str] = None,
        emit_log: bool = True,
    ) -> None:
        with self._progress_lock:
            self.stage = stage
            if percent is not None:
                self.percent = round(max(0.0, min(100.0, float(percent))), 1)
            if detail is not None:
                self.detail = detail
            if error is not None:
                self.error = error
            elif stage == "ready":
                self.error = None
        if emit_log:
            log_stage = "downloading_model" if stage == "downloading" else stage
            emit_progress(log_stage, percent, detail)

    def get_health(self) -> Dict[str, Any]:
        with self._progress_lock:
            loaded = self.loaded
            error = self.error
            stage = self.stage
            percent = self.percent
            detail = self.detail
        status = "ok" if loaded else ("error" if error is not None else "loading")
        return {
            "status": status,
            "service": "tts_tr",
            "model": self.default_model,
            "loaded": loaded,
            "stage": stage,
            "percent": percent,
            "detail": detail,
            "error": error,
            "device": self.device,
            "default_model": self.default_model,
            "active_engine": self.active_engine,
            "active_variant": self.active_variant,
            "available_engines": [m["id"] for m in CATALOG_MODELS],
            "resources": collect_system_resources(),
        }

    def preload_default(self) -> None:
        engine = resolve_engine(self.default_model, self.default_model)
        with self._lock:
            self._load_engine_unlocked(engine)

    def _safe_load(self) -> None:
        try:
            self.preload_default()
        except Exception as exc:
            logger.exception("Background TTS preload failed")
            with self._progress_lock:
                self.loaded = False
                self.error = str(exc)
            self._set_progress("error", None, str(exc), error=str(exc), emit_log=False)

    def start_background_load(self) -> threading.Thread:
        thread = threading.Thread(target=self._safe_load, daemon=True)
        thread.start()
        return thread

    def _unload_current(self) -> None:
        if self.engine_obj is not None:
            logger.info("Unloading TTS engine: %s", self.active_engine)
            self.engine_obj = None
            self.active_engine = None
            self.active_variant = None
            self.custom_format = None
            with self._progress_lock:
                self.loaded = False
            gc.collect()
            if torch.cuda.is_available():
                torch.cuda.empty_cache()

    def _resolve_hub_cache_dir(self) -> Optional[str]:
        raw = (
            self.cache_dir
            or os.environ.get("COLAB_DRIVE_CACHE_ROOT")
            or os.environ.get("HF_HOME")
            or ""
        ).strip()
        if raw:
            try:
                import cache_staging

                eff, backing = cache_staging.resolve_effective_cache_dir(raw, min_free_gb=8.0)
                if backing:
                    self._backing_drive_dir = backing
                    self.cache_dir = eff
                    return configure_cache_dirs(eff or raw)
            except ImportError:
                pass
            if self.cache_dir:
                return configure_cache_dirs(self.cache_dir)
        env_hub = (
            os.environ.get("HF_HUB_CACHE")
            or os.environ.get("HUGGINGFACE_HUB_CACHE")
            or ""
        ).strip()
        if env_hub:
            os.makedirs(env_hub, exist_ok=True)
            return env_hub
        env_home = (os.environ.get("HF_HOME") or "").strip()
        if env_home:
            return configure_cache_dirs(env_home)
        return None

    def _load_engine_unlocked(self, engine: str, variant: Optional[str] = None) -> Any:
        default_variant = _default_variant_for_engine(engine)
        effective_variant = variant or default_variant
        if self.active_engine == engine and self.engine_obj is not None:
            if (
                effective_variant is None
                or self.active_variant == effective_variant
                or (self.active_variant is None and effective_variant == default_variant)
            ):
                return self.engine_obj

        self._unload_current()
        with self._progress_lock:
            self.error = None
        hub_cache = self._resolve_hub_cache_dir()
        logger.info(
            "Loading TTS engine '%s' (variant=%s) on %s (cache_dir=%s)",
            engine,
            effective_variant,
            self.device,
            hub_cache,
        )

        try:
            self._set_progress("loading_model", 5.0, f"Checking dependencies for {engine}")
            _ensure_engine_package(engine)
            self._set_progress("downloading", 0.0, engine)

            backing_drive = getattr(self, "_backing_drive_dir", None)
            eff_root = self.cache_dir or os.environ.get("HF_HOME")
            mms_repo = effective_variant if engine == "mms_tur" and effective_variant else MMS_LANG_REPOS["tr"]
            engine_repos = {
                "chatterbox": ["ResembleAI/chatterbox"],
                "kokoro": ["hexgrad/Kokoro-82M"],
                "qwen3_tts": ["Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice"],
                "f5_tts_v1": ["SWivid/F5-TTS", "charactr/vocos-mel-24khz"],
                "f5_tts_tr": ["marduk-ra/F5-TTS-Turkish", "charactr/vocos-mel-24khz"],
                "mms_tur": [mms_repo],
                "piper_tr": ["rhasspy/piper-voices"],
            }.get(engine, [])
            if backing_drive and eff_root:
                try:
                    import cache_staging

                    for r in engine_repos:
                        cache_staging.stage_from_drive_if_valid(r, eff_root, backing_drive)
                except ImportError:
                    pass

            tqdm_cls = _make_colab_tqdm(
                lambda pct, desc: self._set_progress("downloading", pct, desc)
            )

            if engine == "chatterbox":
                from huggingface_hub import snapshot_download

                dl_kwargs: Dict[str, Any] = {"repo_id": "ResembleAI/chatterbox"}
                if hub_cache is not None:
                    dl_kwargs["cache_dir"] = hub_cache
                if tqdm_cls is not None:
                    dl_kwargs["tqdm_class"] = tqdm_cls
                snapshot_download(**dl_kwargs)
                self._set_progress("downloading", 100.0, "ResembleAI/chatterbox")
                self._set_progress("loading_model", 25.0, "ResembleAI/chatterbox")

                from chatterbox.mtl_tts import ChatterboxMultilingualTTS

                try:
                    self.engine_obj = ChatterboxMultilingualTTS.from_pretrained(device=self.device)
                except Exception as cb_exc:
                    err_lower = str(cb_exc).lower()
                    if any(
                        n in err_lower
                        for n in ("safetensor", "truncated", "unexpected eof", "deserializing")
                    ):
                        dl_kwargs["force_download"] = True
                        snapshot_download(**dl_kwargs)
                        self.engine_obj = ChatterboxMultilingualTTS.from_pretrained(device=self.device)
                    else:
                        raise

            elif engine == "xtts_v2":
                os.environ.setdefault("COQUI_TOS_AGREED", "1")
                self._set_progress("downloading", 50.0, "coqui/XTTS-v2")
                self._set_progress("loading_model", 25.0, "coqui/XTTS-v2")

                from TTS.api import TTS

                self.engine_obj = TTS("tts_models/multilingual/multi-dataset/xtts_v2").to(self.device)
                self._set_progress("downloading", 100.0, "coqui/XTTS-v2")

            elif engine == "kokoro":
                from huggingface_hub import snapshot_download
                from kokoro import KModel, KPipeline

                dl_kwargs = {"repo_id": "hexgrad/Kokoro-82M"}
                if hub_cache is not None:
                    dl_kwargs["cache_dir"] = hub_cache
                if tqdm_cls is not None:
                    dl_kwargs["tqdm_class"] = tqdm_cls
                snapshot_download(**dl_kwargs)
                self._set_progress("downloading", 100.0, "hexgrad/Kokoro-82M")
                self._set_progress("loading_model", 35.0, "hexgrad/Kokoro-82M")

                kmodel = KModel(repo_id="hexgrad/Kokoro-82M").to(self.device).eval()
                default_pipe = KPipeline(
                    lang_code="a",
                    repo_id="hexgrad/Kokoro-82M",
                    model=kmodel,
                )
                self.engine_obj = {"model": kmodel, "pipelines": {"a": default_pipe}}

            elif engine == "qwen3_tts":
                from huggingface_hub import snapshot_download
                from qwen_tts import Qwen3TTSModel

                repo_id = "Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice"
                dl_kwargs = {"repo_id": repo_id}
                if hub_cache is not None:
                    dl_kwargs["cache_dir"] = hub_cache
                if tqdm_cls is not None:
                    dl_kwargs["tqdm_class"] = tqdm_cls
                local_dir = snapshot_download(**dl_kwargs)
                self._set_progress("downloading", 100.0, repo_id)
                self._set_progress("loading_model", 35.0, repo_id)

                load_kwargs: Dict[str, Any] = {}
                if self.device == "cuda":
                    load_kwargs["device_map"] = "cuda:0"
                    bf16_ok = (
                        hasattr(torch, "cuda")
                        and callable(getattr(torch.cuda, "is_bf16_supported", None))
                        and torch.cuda.is_bf16_supported()
                    )
                    load_kwargs["dtype"] = getattr(torch, "bfloat16", None) if bf16_ok else getattr(torch, "float16", None)
                else:
                    load_kwargs["device_map"] = "cpu"
                    load_kwargs["dtype"] = getattr(torch, "float32", None)
                if load_kwargs.get("dtype") is None:
                    load_kwargs.pop("dtype", None)
                self.engine_obj = Qwen3TTSModel.from_pretrained(local_dir, **load_kwargs)

            elif engine == "f5_tts_v1":
                from f5_tts.api import F5TTS
                from huggingface_hub import hf_hub_download

                hub_dl_kwargs: Dict[str, Any] = {}
                if hub_cache is not None:
                    hub_dl_kwargs["cache_dir"] = hub_cache
                self._set_progress("downloading", 15.0, "F5TTS_v1_Base/model_1250000.safetensors")
                ckpt_path = hf_hub_download(
                    repo_id="SWivid/F5-TTS",
                    filename="F5TTS_v1_Base/model_1250000.safetensors",
                    **hub_dl_kwargs,
                )
                self._set_progress("downloading", 85.0, "F5TTS_v1_Base/vocab.txt")
                vocab_path = hf_hub_download(
                    repo_id="SWivid/F5-TTS",
                    filename="F5TTS_v1_Base/vocab.txt",
                    **hub_dl_kwargs,
                )
                self._set_progress("downloading", 100.0, "SWivid/F5-TTS")
                self._set_progress("loading_model", 30.0, "SWivid/F5-TTS")
                try:
                    self.engine_obj = F5TTS(
                        model="F5TTS_v1_Base",
                        ckpt_file=ckpt_path,
                        vocab_file=vocab_path,
                        device=self.device,
                    )
                except Exception as f5_exc:
                    err_lower = str(f5_exc).lower()
                    if any(
                        n in err_lower
                        for n in ("safetensor", "truncated", "unexpected eof", "deserializing")
                    ):
                        ckpt_path = hf_hub_download(
                            repo_id="SWivid/F5-TTS",
                            filename="F5TTS_v1_Base/model_1250000.safetensors",
                            force_download=True,
                            **hub_dl_kwargs,
                        )
                        self.engine_obj = F5TTS(
                            model="F5TTS_v1_Base",
                            ckpt_file=ckpt_path,
                            vocab_file=vocab_path,
                            device=self.device,
                        )
                    else:
                        raise

            elif engine == "f5_tts_tr":
                from f5_tts.api import F5TTS
                from huggingface_hub import hf_hub_download

                hub_dl_kwargs = {}
                if hub_cache is not None:
                    hub_dl_kwargs["cache_dir"] = hub_cache
                self._set_progress("downloading", 15.0, "f5_tts_turkish_1000000.safetensors")
                ckpt_path = hf_hub_download(
                    repo_id="marduk-ra/F5-TTS-Turkish",
                    filename="f5_tts_turkish_1000000.safetensors",
                    **hub_dl_kwargs,
                )
                self._set_progress("downloading", 85.0, "vocab.txt")
                vocab_path = hf_hub_download(
                    repo_id="marduk-ra/F5-TTS-Turkish",
                    filename="vocab.txt",
                    **hub_dl_kwargs,
                )
                self._set_progress("downloading", 100.0, "marduk-ra/F5-TTS-Turkish")
                self._set_progress("loading_model", 30.0, "marduk-ra/F5-TTS-Turkish")
                try:
                    self.engine_obj = F5TTS(
                        ckpt_file=ckpt_path,
                        vocab_file=vocab_path,
                        device=self.device,
                    )
                except Exception as f5_exc:
                    err_lower = str(f5_exc).lower()
                    if any(
                        n in err_lower
                        for n in ("safetensor", "truncated", "unexpected eof", "deserializing")
                    ):
                        ckpt_path = hf_hub_download(
                            repo_id="marduk-ra/F5-TTS-Turkish",
                            filename="f5_tts_turkish_1000000.safetensors",
                            force_download=True,
                            **hub_dl_kwargs,
                        )
                        self.engine_obj = F5TTS(
                            ckpt_file=ckpt_path,
                            vocab_file=vocab_path,
                            device=self.device,
                        )
                    else:
                        raise

            elif engine == "mms_tur":
                from huggingface_hub import snapshot_download
                from transformers import AutoTokenizer, VitsModel

                dl_kwargs = {"repo_id": mms_repo}
                if hub_cache is not None:
                    dl_kwargs["cache_dir"] = hub_cache
                if tqdm_cls is not None:
                    dl_kwargs["tqdm_class"] = tqdm_cls
                local_dir = snapshot_download(**dl_kwargs)
                self._set_progress("downloading", 100.0, mms_repo)
                self._set_progress("loading_model", 35.0, mms_repo)

                pt_kwargs: Dict[str, Any] = {}
                if hub_cache is not None:
                    pt_kwargs["cache_dir"] = hub_cache
                tokenizer = AutoTokenizer.from_pretrained(local_dir, **pt_kwargs)
                model = VitsModel.from_pretrained(local_dir, **pt_kwargs).to(self.device)
                model.eval()
                self.engine_obj = (model, tokenizer)

            elif engine == "piper_tr":
                from huggingface_hub import hf_hub_download
                from piper import PiperVoice

                voice_id, onnx_rel, json_rel = _piper_spec_for_variant(effective_variant)
                hub_dl_kwargs = {}
                if hub_cache is not None:
                    hub_dl_kwargs["cache_dir"] = hub_cache
                self._set_progress("downloading", 25.0, f"{voice_id}.onnx")
                onnx_path = hf_hub_download(
                    repo_id="rhasspy/piper-voices",
                    filename=onnx_rel,
                    **hub_dl_kwargs,
                )
                self._set_progress("downloading", 85.0, f"{voice_id}.onnx.json")
                hf_hub_download(
                    repo_id="rhasspy/piper-voices",
                    filename=json_rel,
                    **hub_dl_kwargs,
                )
                self._set_progress("downloading", 100.0, voice_id)
                self._set_progress("loading_model", 40.0, voice_id)
                self.engine_obj = PiperVoice.load(onnx_path)

            elif engine == "custom_model":
                import cache_staging as _cs

                is_drive = _cs.is_drive_model_request(self.default_model)
                token = os.environ.get("HF_TOKEN") or None
                if is_drive:
                    self._set_progress("loading_model", 15.0, f"Verifying Drive model: {self.default_model}")
                    local_target = _cs.resolve_safe_drive_model_path(self.default_model)
                    fmt, resolved_target = _cs.validate_safe_model_path(
                        local_target, "tts_tr", strict_no_unsafe_weights=True
                    )
                    self._set_progress("downloading", 100.0, self.default_model)
                else:
                    from huggingface_hub import snapshot_download

                    dl_kwargs = {
                        "repo_id": self.default_model,
                        "token": token,
                        "allow_patterns": _cs.custom_hf_allow_patterns("tts_tr"),
                        "ignore_patterns": list(_cs.CUSTOM_HF_IGNORE_PATTERNS),
                    }
                    if hub_cache is not None:
                        dl_kwargs["cache_dir"] = hub_cache
                    if tqdm_cls is not None:
                        dl_kwargs["tqdm_class"] = tqdm_cls
                    local_dir = snapshot_download(**dl_kwargs)
                    fmt, resolved_target = _cs.validate_safe_model_path(
                        local_dir, "tts_tr", strict_no_unsafe_weights=False
                    )
                    self._set_progress("downloading", 100.0, self.default_model)

                self._set_progress("loading_model", 40.0, f"{fmt}: {self.default_model}")
                if fmt == "piper_onnx":
                    _ensure_engine_package("custom_piper")
                    from piper import PiperVoice

                    self.engine_obj = PiperVoice.load(resolved_target)
                    self.custom_format = "piper_onnx"
                elif fmt == "vits_safetensors":
                    from transformers import AutoTokenizer, VitsModel

                    pt_kwargs: Dict[str, Any] = {"trust_remote_code": False}
                    vits_kwargs: Dict[str, Any] = {
                        "trust_remote_code": False,
                        "use_safetensors": True,
                    }
                    if is_drive:
                        pt_kwargs["local_files_only"] = True
                        vits_kwargs["local_files_only"] = True
                    elif hub_cache is not None:
                        pt_kwargs["cache_dir"] = hub_cache
                        vits_kwargs["cache_dir"] = hub_cache
                    tokenizer = AutoTokenizer.from_pretrained(resolved_target, **pt_kwargs)
                    model = VitsModel.from_pretrained(resolved_target, **vits_kwargs).to(self.device)
                    model.eval()
                    self.engine_obj = (model, tokenizer)
                    self.custom_format = "vits_safetensors"
                else:
                    raise ValueError(f"Unsupported custom TTS format: {fmt}")

            else:
                raise ValueError(f"Unsupported engine: {engine}")

            self.active_engine = engine
            self.active_variant = effective_variant
            with self._progress_lock:
                self.loaded = True
            if backing_drive and eff_root:
                try:
                    import cache_staging

                    for r in engine_repos:
                        cache_staging.sync_to_drive_async(r, eff_root, backing_drive)
                except ImportError:
                    pass
            self._set_progress("loading_model", 100.0, engine)
            self._set_progress("ready", 100.0, engine)
            logger.info("Engine '%s' (variant=%s) loaded successfully", engine, effective_variant)
            return self.engine_obj
        except Exception as exc:
            with self._progress_lock:
                self.loaded = False
            self._set_progress("error", None, str(exc), error=str(exc))
            raise

    def synthesize(self, req: SpeechRequest) -> Tuple[bytes, str]:
        if not req.input.strip():
            raise ValueError("Input text must not be empty.")
        fmt = (req.response_format or "wav").strip().lower()
        if fmt not in ("wav", "mp3"):
            raise ValueError(
                f"Unsupported response_format '{req.response_format}'. Supported: wav, mp3"
            )

        engine = resolve_engine(req.model, self.default_model)
        # Custom VITS and Piper checkpoints determine their own language.
        language = "" if engine == "custom_model" else resolve_language(engine, req.language)

        variant: Optional[str] = None
        if engine == "mms_tur":
            variant = MMS_LANG_REPOS[language]
        elif engine == "piper_tr":
            variant = PIPER_LANG_VOICES[language][0]

        if engine == "f5_tts_tr" and not req.reference_audio_b64:
            raise ValueError(
                "F5-TTS Turkish requires 'reference_audio_b64' (3-10s Turkish reference clip) for voice cloning."
            )
        if engine == "f5_tts_v1" and not req.reference_audio_b64:
            raise ValueError(
                "F5-TTS v1 Base requires 'reference_audio_b64' (3-10s reference clip) for voice cloning."
            )

        kokoro_voice: Optional[str] = None
        if engine == "kokoro":
            cfg = KOKORO_LANG_CONFIG[language]
            valid_voices = cfg["voices"]
            raw_voice = (req.voice or "").strip()
            if raw_voice.lower() in GENERIC_VOICE_ALIASES:
                kokoro_voice = valid_voices[0]
            elif raw_voice in valid_voices:
                kokoro_voice = raw_voice
            else:
                raise ValueError(
                    f"Unsupported voice '{raw_voice}' for Kokoro-82M language '{language}'. "
                    f"Supported voices: {', '.join(valid_voices)}"
                )

        qwen3_speaker: Optional[str] = None
        if engine == "qwen3_tts":
            raw_voice = (req.voice or "").strip()
            if raw_voice.lower() in GENERIC_VOICE_ALIASES:
                qwen3_speaker = QWEN3_TTS_SPEAKERS[0]
            elif raw_voice.lower() in QWEN3_TTS_SPEAKER_LOOKUP:
                qwen3_speaker = QWEN3_TTS_SPEAKER_LOOKUP[raw_voice.lower()]
            else:
                raise ValueError(
                    f"Unsupported speaker '{raw_voice}' for Qwen3-TTS 1.7B. "
                    f"Supported speakers: {', '.join(QWEN3_TTS_SPEAKERS)}"
                )

        ref_path: Optional[str] = None
        if req.reference_audio_b64:
            ref_path = decode_reference_audio(req.reference_audio_b64)

        try:
            with self._lock:
                obj = self._load_engine_unlocked(engine, variant=variant)

                if engine == "chatterbox":
                    gen_kwargs: Dict[str, Any] = {"language_id": language}
                    if ref_path:
                        gen_kwargs["audio_prompt_path"] = ref_path
                    wav_tensor = obj.generate(req.input, **gen_kwargs)
                    wav_bytes = float32_to_wav_bytes(wav_tensor.detach().cpu().numpy(), int(obj.sr))

                elif engine == "xtts_v2":
                    xtts_lang = XTTS_API_LANG_MAP.get(language, language)
                    if ref_path:
                        wav = obj.tts(text=req.input, speaker_wav=ref_path, language=xtts_lang)
                    else:
                        speaker = (
                            req.voice
                            if req.voice and req.voice not in ("default", "default_tr", "alloy", "")
                            else "Claribel Dervla"
                        )
                        wav = obj.tts(text=req.input, speaker=speaker, language=xtts_lang)
                    wav_bytes = float32_to_wav_bytes(np.asarray(wav, dtype=np.float32), 24000)

                elif engine == "kokoro":
                    assert kokoro_voice is not None
                    lang_code = KOKORO_LANG_CONFIG[language]["lang_code"]
                    pipelines = obj["pipelines"]
                    if lang_code not in pipelines:
                        from kokoro import KPipeline

                        pipelines[lang_code] = KPipeline(
                            lang_code=lang_code,
                            repo_id="hexgrad/Kokoro-82M",
                            model=obj["model"],
                        )
                    pipe = pipelines[lang_code]
                    chunks: List[np.ndarray] = []
                    for item in pipe(req.input, voice=kokoro_voice, speed=req.speed):
                        audio_chunk = item[2] if isinstance(item, tuple) and len(item) >= 3 else item
                        if audio_chunk is None:
                            continue
                        if hasattr(audio_chunk, "detach"):
                            arr = audio_chunk.detach().cpu().numpy()
                        else:
                            arr = np.asarray(audio_chunk, dtype=np.float32)
                        if arr.size > 0:
                            chunks.append(np.asarray(arr, dtype=np.float32).reshape(-1))
                    if not chunks:
                        raise RuntimeError("Kokoro-82M returned no audio samples")
                    wav_bytes = float32_to_wav_bytes(np.concatenate(chunks), 24000)

                elif engine == "qwen3_tts":
                    assert qwen3_speaker is not None
                    qwen_lang = QWEN3_TTS_LANG_MAP[language]
                    wavs, sr = obj.generate_custom_voice(
                        text=req.input,
                        language=qwen_lang,
                        speaker=qwen3_speaker,
                    )
                    first_wav = wavs[0] if isinstance(wavs, (list, tuple)) else wavs
                    if hasattr(first_wav, "detach"):
                        first_wav = first_wav.detach().cpu().numpy()
                    wav_bytes = float32_to_wav_bytes(np.asarray(first_wav, dtype=np.float32), int(sr))

                elif engine in ("f5_tts_tr", "f5_tts_v1"):
                    assert ref_path is not None
                    wav, sr, _ = obj.infer(
                        ref_file=ref_path,
                        ref_text=req.reference_text or "",
                        gen_text=req.input,
                        speed=req.speed,
                    )
                    wav_bytes = float32_to_wav_bytes(np.asarray(wav, dtype=np.float32), int(sr))

                elif engine == "mms_tur":
                    model, tokenizer = obj
                    inputs = tokenizer(req.input, return_tensors="pt").to(self.device)
                    with torch.inference_mode():
                        waveform = model(**inputs).waveform[0].detach().cpu().numpy()
                    wav_bytes = float32_to_wav_bytes(waveform, int(model.config.sampling_rate))

                elif engine == "piper_tr":
                    buf = io.BytesIO()
                    with wave.open(buf, "wb") as wf:
                        if hasattr(obj, "synthesize_wav"):
                            obj.synthesize_wav(req.input, wf)
                        else:
                            obj.synthesize(req.input, wf)
                    wav_bytes = buf.getvalue()

                elif engine == "custom_model":
                    if self.custom_format == "piper_onnx":
                        buf = io.BytesIO()
                        with wave.open(buf, "wb") as wf:
                            if hasattr(obj, "synthesize_wav"):
                                obj.synthesize_wav(req.input, wf)
                            else:
                                obj.synthesize(req.input, wf)
                        wav_bytes = buf.getvalue()
                    elif self.custom_format == "vits_safetensors":
                        model, tokenizer = obj
                        inputs = tokenizer(req.input, return_tensors="pt").to(self.device)
                        with torch.inference_mode():
                            waveform = model(**inputs).waveform[0].detach().cpu().numpy()
                        wav_bytes = float32_to_wav_bytes(waveform, int(model.config.sampling_rate))
                    else:
                        raise ValueError(f"Unsupported custom TTS format: {self.custom_format}")

                else:
                    raise ValueError(f"Unsupported engine: {engine}")
        except Exception:
            if torch.cuda.is_available():
                torch.cuda.empty_cache()
            raise
        finally:
            if ref_path and os.path.exists(ref_path):
                try:
                    os.unlink(ref_path)
                except OSError:
                    pass

        if fmt == "mp3":
            return wav_bytes_to_mp3(wav_bytes), "audio/mpeg"
        return wav_bytes, "audio/wav"


manager: Optional[TurkishTTSManager] = None

app = FastAPI(title="Colab Dashboard — Turkish Multi-Model TTS Worker", version="1.0.0")
app.add_middleware(
    CORSMiddleware,
    allow_origins=["*"],
    allow_methods=["*"],
    allow_headers=["*"],
)


@app.middleware("http")
async def _correlated_request_log(request, call_next):
    """Logs one line per non-health request tagged with the gateway's x-request-id."""
    req_id = request.headers.get("x-request-id", "")[:64] or "-"
    started = time.monotonic()
    try:
        response = await call_next(request)
    except Exception:
        logger.exception(
            "request failed req_id=%s %s %s", req_id, request.method, request.url.path
        )
        raise
    if request.url.path != "/health":
        ms = int((time.monotonic() - started) * 1000)
        level = logging.WARNING if response.status_code >= 400 else logging.INFO
        logger.log(
            level,
            "request req_id=%s %s %s status=%d ms=%d",
            req_id,
            request.method,
            request.url.path,
            response.status_code,
            ms,
        )
    if req_id != "-":
        response.headers["x-request-id"] = req_id
    return response


# --------------------------------------------------------------------------------------------
# File center endpoints (CDX-2): list / download / streamed upload under workspace & outputs
# --------------------------------------------------------------------------------------------
import hashlib as _fc_hashlib
import stat as _fc_stat
import uuid as _fc_uuid

from fastapi import Request as _FcRequest

_FC_WORKSPACE = os.path.abspath(os.environ.get("BLENDER_CONTENT_ROOT") or os.path.join("/content", "workspace"))
_FC_OUTPUTS = os.path.join(_FC_WORKSPACE, "outputs")
_FC_MAX_PUT = 64 * 1024 * 1024
_FC_MAX_LS = 2000


def _fc_error(status: int, code: str, message: str) -> JSONResponse:
    return JSONResponse(status_code=status, content={"error": {"code": code, "message": message, "retryable": False}})


def _fc_root(root: str) -> str:
    if root == "workspace":
        return _FC_WORKSPACE
    if root == "outputs":
        return _FC_OUTPUTS
    raise ValueError("root must be workspace or outputs")


def _fc_relpath(rel: str, for_write: bool = False, allow_empty: bool = False) -> str:
    if rel == "" and allow_empty:
        return ""
    if not isinstance(rel, str) or not 1 <= len(rel.encode("utf-8", "surrogatepass")) <= 1024:
        raise ValueError("path must be 1-1024 bytes")
    if any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in rel) or "\\" in rel:
        raise ValueError("path contains forbidden characters")
    if rel.startswith("/") or rel.startswith("~") or (len(rel) >= 2 and rel[1] == ":"):
        raise ValueError("path must be relative")
    parts = rel.split("/")
    if any(part in ("", ".", "..") for part in parts):
        raise ValueError("empty, '.' and '..' segments are not allowed")
    if for_write and any(part.startswith(".") for part in parts):
        raise ValueError("names starting with '.' cannot be written")
    return rel


def _fc_resolve(root: str, rel: str) -> str:
    base = os.path.realpath(_fc_root(root))
    candidate = os.path.join(base, rel) if rel else base
    real = os.path.realpath(candidate)
    if os.path.commonpath([base, real]) != base:
        raise PermissionError("path escapes its root")
    return candidate


@app.get("/files")
async def _fc_list(request: _FcRequest) -> Any:
    root = request.query_params.get("root", "workspace")
    prefix = request.query_params.get("prefix", "")
    try:
        _fc_relpath(prefix, allow_empty=True)
        base = _fc_root(root)
    except ValueError as exc:
        return _fc_error(400, "path_invalid", str(exc))
    if not os.path.isdir(base):
        return {"files": [], "truncated": False}
    directory_rel, name_prefix = prefix, ""
    if prefix:
        candidate = _fc_resolve(root, prefix)
        if not os.path.isdir(candidate):
            directory_rel, name_prefix = os.path.dirname(prefix), os.path.basename(prefix)
    try:
        directory = _fc_resolve(root, directory_rel) if directory_rel else os.path.realpath(base)
    except PermissionError:
        return _fc_error(403, "path_forbidden", "path escapes its root")
    files = []
    truncated = False
    try:
        with os.scandir(directory) as it:
            for entry in it:
                if name_prefix and not entry.name.startswith(name_prefix):
                    continue
                if len(files) >= _FC_MAX_LS:
                    truncated = True
                    break
                try:
                    st = entry.stat(follow_symlinks=False)
                except OSError:
                    continue
                if _fc_stat.S_ISDIR(st.st_mode):
                    kind = "dir"
                elif _fc_stat.S_ISREG(st.st_mode):
                    kind = "file"
                elif _fc_stat.S_ISLNK(st.st_mode):
                    kind = "symlink"
                else:
                    kind = "other"
                rel = f"{directory_rel}/{entry.name}" if directory_rel else entry.name
                files.append({"path": rel, "size": st.st_size if kind == "file" else None, "mtime": int(st.st_mtime), "type": kind})
    except FileNotFoundError:
        return _fc_error(404, "file_not_found", "directory does not exist")
    except OSError as exc:
        return _fc_error(500, "files_list_failed", str(exc))
    files.sort(key=lambda f: f["path"])
    return {"files": files, "truncated": truncated}


@app.get("/files/{path:path}")
async def _fc_get(path: str, request: _FcRequest) -> Any:
    root = request.query_params.get("root", "workspace")
    try:
        _fc_relpath(path)
        target = _fc_resolve(root, path)
    except ValueError as exc:
        return _fc_error(400, "path_invalid", str(exc))
    except PermissionError:
        return _fc_error(403, "path_forbidden", "path escapes its root")
    try:
        flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
        fd = os.open(target, flags)
    except FileNotFoundError:
        return _fc_error(404, "file_not_found", "file does not exist")
    except OSError as exc:
        return _fc_error(400, "path_invalid", str(exc))
    try:
        st = os.fstat(fd)
        if not _fc_stat.S_ISREG(st.st_mode):
            os.close(fd)
            return _fc_error(400, "path_invalid", "not a regular file")
    except OSError:
        os.close(fd)
        raise

    async def body():
        try:
            while True:
                chunk = os.read(fd, 1024 * 1024)
                if not chunk:
                    break
                yield chunk
        finally:
            os.close(fd)

    name = os.path.basename(path).replace('"', "")
    return StreamingResponse(
        body(),
        media_type="application/octet-stream",
        headers={"Content-Length": str(st.st_size), "Content-Disposition": f'attachment; filename="{name}"'},
    )


@app.put("/files/{path:path}")
async def _fc_put(path: str, request: _FcRequest) -> Any:
    root = request.query_params.get("root", "workspace")
    raw_len = request.headers.get("content-length")
    if raw_len is None:
        return _fc_error(411, "length_required", "Content-Length is required")
    try:
        length = int(raw_len)
    except ValueError:
        return _fc_error(400, "invalid_request", "bad Content-Length")
    if length < 0 or length > _FC_MAX_PUT:
        return _fc_error(413, "payload_too_large", f"file larger than {_FC_MAX_PUT // (1024 * 1024)} MiB")
    try:
        _fc_relpath(path, for_write=True)
        target = _fc_resolve(root, path)
    except ValueError as exc:
        return _fc_error(400, "path_invalid", str(exc))
    except PermissionError:
        return _fc_error(403, "path_forbidden", "path escapes its root")
    parent = os.path.dirname(target)
    try:
        os.makedirs(parent, mode=0o755, exist_ok=True)
        if os.path.islink(target):
            return _fc_error(403, "path_forbidden", "target is a symlink")
    except OSError as exc:
        return _fc_error(500, "files_write_failed", str(exc))
    tmp = os.path.join(parent, f".upload-{_fc_uuid.uuid4().hex}.part")
    try:
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0), 0o600)
    except OSError as exc:
        return _fc_error(500, "files_write_failed", str(exc))
    h = _fc_hashlib.sha256()
    total = 0
    ok = False
    try:
        async for chunk in request.stream():
            if not chunk:
                continue
            total += len(chunk)
            if total > length or total > _FC_MAX_PUT:
                return _fc_error(413, "payload_too_large", "body is longer than Content-Length")
            h.update(chunk)
            os.write(fd, chunk)
        if total != length:
            return _fc_error(400, "invalid_request", "body is shorter than Content-Length")
        os.fsync(fd)
        ok = True
    finally:
        os.close(fd)
        if not ok:
            try:
                os.unlink(tmp)
            except OSError:
                pass
    try:
        os.replace(tmp, target)
        os.chmod(target, 0o644)
    except OSError as exc:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        return _fc_error(500, "files_write_failed", str(exc))
    return {"path": path, "size": total, "sha256": h.hexdigest()}


@app.get("/health")
def health() -> Dict[str, Any]:
    assert manager is not None
    return manager.get_health()


@app.get("/v1/models")
def list_models() -> Dict[str, Any]:
    now = int(time.time())
    data = [
        {
            "id": m["id"],
            "hf_repo": m["hf_repo"],
            "object": "model",
            "created": now,
            "owned_by": "colab-dashboard",
            "supports_voice_clone": m["supports_voice_clone"],
            "default_voice": m["voices"][0],
            "default_language": m["default_language"],
            "supported_languages": list(m["supported_languages"]),
        }
        for m in CATALOG_MODELS
    ]
    if manager is not None and _is_custom_tts_target(manager.default_model, manager.default_model):
        custom_id = (os.environ.get("MODEL_ID") or manager.default_model).strip()
        if not any(item["id"].lower() == custom_id.lower() for item in data):
            data.append(
                {
                    "id": custom_id,
                    "hf_repo": manager.default_model,
                    "object": "model",
                    "created": now,
                    "owned_by": "colab-dashboard",
                    "supports_voice_clone": False,
                }
            )
    return {
        "object": "list",
        "data": data,
    }


def _resolve_catalog_entry(model_name: Optional[str]) -> Dict[str, Any]:
    raw = (model_name or (manager.default_model if manager else "chatterbox-multilingual-tr")).strip()
    lower = raw.lower()
    for entry in CATALOG_MODELS:
        if entry["id"].lower() == lower or entry["hf_repo"].lower() == lower:
            return entry
    try:
        eng = resolve_engine(raw, raw)
        for entry in CATALOG_MODELS:
            if entry["engine"] == eng:
                return entry
    except ValueError:
        pass
    return CATALOG_MODELS[0]


@app.get("/v1/voices")
def list_voices(model: Optional[str] = None) -> Dict[str, Any]:
    target = _resolve_catalog_entry(model)
    return {
        "model_id": target["id"],
        "default_voice": target["voices"][0],
        "default_language": target["default_language"],
        "supported_languages": list(target["supported_languages"]),
        "languages": LANGUAGE_LABELS,
        "voices": [
            {
                "model_id": m["id"],
                "name": m["name"],
                "default_voice": m["voices"][0],
                "voices": list(m["voices"]),
                "default_language": m["default_language"],
                "supported_languages": list(m["supported_languages"]),
                **(
                    {"voices_by_language": m["voices_by_language"]}
                    if "voices_by_language" in m
                    else {}
                ),
                "supports_voice_clone": m["supports_voice_clone"],
            }
            for m in CATALOG_MODELS
        ],
    }


@app.post("/v1/audio/speech")
def create_speech(req: SpeechRequest) -> Response:
    assert manager is not None
    not_ready = _ensure_ready_response(manager)
    if not_ready is not None:
        return not_ready
    try:
        audio_bytes, content_type = manager.synthesize(req)
        return Response(content=audio_bytes, media_type=content_type)
    except ValueError as exc:
        return _error_json(400, str(exc), "invalid_request_error")
    except Exception as exc:
        logger.exception("Turkish TTS synthesis error")
        return _error_json(500, str(exc), "server_error")


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="OpenAI-compatible Turkish TTS Colab worker")
    parser.add_argument(
        "--model",
        default=os.environ.get("MODEL_REPO", "chatterbox-multilingual-tr"),
    )
    parser.add_argument("--cache-dir", default=os.environ.get("HF_HOME", ""))
    parser.add_argument("--host", default=os.environ.get("HOST", "127.0.0.1"))
    parser.add_argument("--port", type=int, default=int(os.environ.get("PORT", "8003")))
    parser.add_argument("--preload", action="store_true", help="Preload default engine at startup (default)")
    parser.add_argument("--lazy", action="store_true", help="Defer model load until first request")
    return parser.parse_args()


def main() -> None:
    global manager
    args = parse_args()
    if args.cache_dir:
        configure_cache_dirs(args.cache_dir)

    manager = TurkishTTSManager(
        default_model=args.model,
        lazy_mode=args.lazy,
        cache_dir=args.cache_dir or None,
    )
    if not args.lazy:
        manager.start_background_load()

    uvicorn.run(app, host=args.host, port=args.port, log_level="info")


if __name__ == "__main__":
    main()
