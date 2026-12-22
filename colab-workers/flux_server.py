#!/usr/bin/env python3
"""OpenAI-compatible FastAPI worker for image generation (Krea 2, Qwen-Image 2.1, FLUX, MOSS, Z-Image, Chroma) on Google Colab.

Endpoints:
  - GET  /health
  - GET  /v1/models
  - POST /v1/images/generations  (returns b64_json, safety checker disabled, optional LoRA)

Environment / CLI configuration:
  - MODEL_REPO / --model     Hugging Face repo ID (default: unsloth/Krea-2-Turbo)
  - LORA_REPO  / --lora      Optional Hugging Face LoRA repo (disabled by default)
  - HF_HOME    / --cache-dir Optional Google Drive or local Hugging Face cache directory
  - HF_TOKEN                 Required only for gated Hugging Face repos
  - QUANTIZE   / --quantize  auto | 4bit | none (default: auto)
  - HOST       / --host      Bind host (default: 127.0.0.1)
  - PORT       / --port      Bind port (default: 8002)
"""

from __future__ import annotations

import argparse
import base64
import inspect
import io
import json
import logging
import math
import os
import shutil
import subprocess
import sys
import threading
import time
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
    try:
        import cache_staging

        cache_staging.enable_safe_hf_transfer()
    except ImportError:
        pass
    return hub_cache


_EARLY_CACHE_DIR = _parse_early_cache_dir()
if _EARLY_CACHE_DIR:
    configure_cache_dirs(_EARLY_CACHE_DIR)

import torch
import uvicorn
from diffusers import (
    BitsAndBytesConfig as DiffusersBitsAndBytesConfig,
    FluxPipeline,
    FluxTransformer2DModel,
)
try:
    from diffusers import DiffusionPipeline
except ImportError:
    DiffusionPipeline = None  # type: ignore[assignment,misc]
try:
    from diffusers import QwenImage21Pipeline, QwenImage21Transformer2DModel
except ImportError:
    QwenImage21Pipeline = None  # type: ignore[assignment,misc]
    QwenImage21Transformer2DModel = None  # type: ignore[assignment,misc]

from fastapi import FastAPI, Request
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import JSONResponse, StreamingResponse
from huggingface_hub import snapshot_download
from PIL import Image
from pydantic import BaseModel, Field
from transformers import BitsAndBytesConfig as TransformersBitsAndBytesConfig, T5EncoderModel

QWEN_IMAGE_21_BASE_REPO = "Qwen/Qwen-Image-2.1"
QWEN_IMAGE_21_OMNI_SUBFOLDER_BF16 = "qwen-image-2.1-step90000-BF16"
QWEN_IMAGE_21_OMNI_SUBFOLDER_FP8 = "qwen-image-2.1-step90000-FP8-torchao"
QWEN_IMAGE_21_OMNI_SUBFOLDER_NF4 = "qwen-image-2.1-step90000-NF4-bnb"
MAX_REFERENCE_IMAGES = 4
MAX_REFERENCE_IMAGE_BYTES = 10 * 1024 * 1024  # 10 MB per image


def _is_krea2_repo(model_repo: str) -> bool:
    lower = (model_repo or "").lower()
    return "krea-2" in lower or "krea_2" in lower or "krea2" in lower


def _is_qwen_image_21_omni_repo(model_repo: str) -> bool:
    lower = (model_repo or "").lower()
    return "qwen-image-2.1" in lower and "omni" in lower


def _is_flux_pipeline_dir(target_dir: str) -> bool:
    index_path = os.path.join(target_dir, "model_index.json")
    if not os.path.isfile(index_path):
        return False
    try:
        with open(index_path, "r", encoding="utf-8") as fh:
            meta = json.load(fh)
        return isinstance(meta, dict) and meta.get("_class_name") == "FluxPipeline"
    except Exception:
        return False

try:
    from tqdm.auto import tqdm as _BaseTqdm
except ImportError:
    _BaseTqdm = None  # type: ignore[assignment,misc]

logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s [flux_server] %(levelname)s %(message)s",
)
logger = logging.getLogger("flux_server")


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
                    desc = str(getattr(self, "desc", "") or "flux weights").strip()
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


def _ensure_ready_response(rt: Any) -> Optional[JSONResponse]:
    with rt._progress_lock:
        loaded = rt.loaded
        error = rt.error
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


class ImageGenerationRequest(BaseModel):
    prompt: str
    negative_prompt: Optional[str] = None
    model: Optional[str] = None
    n: int = Field(default=1, ge=1, le=4)
    size: str = Field(default="1024x1024")
    steps: Optional[int] = Field(default=None, ge=1, le=100)
    guidance_scale: Optional[float] = Field(default=None, ge=0.0, le=20.0)
    seed: Optional[int] = None
    lora_repo: Optional[str] = None
    lora_scale: float = Field(default=0.8, ge=0.0, le=2.0)
    reference_images: Optional[List[str]] = None
    response_format: str = Field(default="b64_json")


def decode_reference_images(raw_items: Optional[List[str]]) -> List[Image.Image]:
    if not raw_items:
        return []
    if len(raw_items) > MAX_REFERENCE_IMAGES:
        raise ValueError(
            f"Too many reference images ({len(raw_items)}). Maximum allowed is {MAX_REFERENCE_IMAGES}."
        )
    decoded: List[Image.Image] = []
    for idx, item in enumerate(raw_items, start=1):
        payload = (item or "").strip()
        if not payload:
            continue
        if payload.startswith("data:") and "," in payload:
            payload = payload.split(",", 1)[1]
        try:
            raw_bytes = base64.b64decode(payload, validate=True)
        except Exception as exc:
            raise ValueError(f"Reference image #{idx} is not valid base64 data.") from exc
        if len(raw_bytes) > MAX_REFERENCE_IMAGE_BYTES:
            limit_mb = MAX_REFERENCE_IMAGE_BYTES // (1024 * 1024)
            raise ValueError(
                f"Reference image #{idx} exceeds the {limit_mb} MB file size limit."
            )
        try:
            img = Image.open(io.BytesIO(raw_bytes)).convert("RGB")
        except Exception as exc:
            raise ValueError(f"Reference image #{idx} could not be decoded as an image.") from exc
        decoded.append(img)
    return decoded


def parse_size(size: str) -> Tuple[int, int]:
    try:
        w_str, h_str = size.lower().split("x", 1)
        width = max(256, min(2048, (int(w_str) // 16) * 16))
        height = max(256, min(2048, (int(h_str) // 16) * 16))
        return width, height
    except Exception as exc:
        raise ValueError(f"Invalid size '{size}'. Expected WxH such as '1024x1024'.") from exc


class FluxRuntime:
    def __init__(
        self,
        model_repo: str,
        quantize: str = "auto",
        default_lora: Optional[str] = None,
        cache_dir: Optional[str] = None,
    ) -> None:
        self.model_repo = model_repo
        self.quantize = quantize
        raw_lora = default_lora if default_lora is not None else os.environ.get("LORA_REPO", "")
        cleaned_lora = raw_lora.strip()
        if cleaned_lora.lower() == "none":
            self.default_lora: Optional[str] = None
        elif cleaned_lora:
            self.default_lora = cleaned_lora
        else:
            self.default_lora = None
        self.cache_dir = (cache_dir or "").strip() or None
        self.active_lora: Optional[str] = None
        self.pipe: Any = None
        self.device: str = "cuda" if torch.cuda.is_available() else "cpu"
        self.vram_gb: float = self._detect_vram_gb()
        self.loaded: bool = False
        self.stage: str = "starting"
        self.percent: float = 0.0
        self.detail: str = f"Starting {model_repo}"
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
            "service": "flux",
            "model": self.model_repo,
            "loaded": loaded,
            "stage": stage,
            "percent": percent,
            "detail": detail,
            "error": error,
            "device": self.device,
            "active_lora": self.active_lora,
            "safety_checker": False,
            "vram_gb": self.vram_gb,
            "resources": collect_system_resources(),
        }

    def _safe_load(self) -> None:
        try:
            self.load()
        except Exception as exc:
            logger.exception("Background FLUX load failed")
            with self._progress_lock:
                self.loaded = False
                self.error = str(exc)
            self._set_progress("error", None, str(exc), error=str(exc), emit_log=False)

    def start_background_load(self) -> threading.Thread:
        thread = threading.Thread(target=self._safe_load, daemon=True)
        thread.start()
        return thread

    @staticmethod
    def _detect_vram_gb() -> float:
        if not torch.cuda.is_available():
            return 0.0
        props = torch.cuda.get_device_properties(0)
        return round(props.total_memory / (1024**3), 2)

    def _is_schnell(self) -> bool:
        return "schnell" in self.model_repo.lower()

    def _is_flux1(self) -> bool:
        lower = self.model_repo.lower()
        return (
            "flux.1" in lower
            or "flux-1" in lower
            or ("flux" in lower and "merged" in lower)
        )

    def _is_prequantized(self) -> bool:
        lower = self.model_repo.lower()
        return "bnb-4bit" in lower or "nf4" in lower

    def _select_qwen_image_21_omni_subfolder(self) -> str:
        if self.quantize == "4bit":
            return QWEN_IMAGE_21_OMNI_SUBFOLDER_NF4
        if self.quantize == "none":
            return QWEN_IMAGE_21_OMNI_SUBFOLDER_BF16
        if torch.cuda.is_available() and 0.0 < self.vram_gb < 20.0:
            return QWEN_IMAGE_21_OMNI_SUBFOLDER_NF4
        if torch.cuda.is_available() and 20.0 <= self.vram_gb < 36.0:
            return QWEN_IMAGE_21_OMNI_SUBFOLDER_FP8
        return QWEN_IMAGE_21_OMNI_SUBFOLDER_BF16

    def _default_steps_and_guidance(self) -> Tuple[int, float]:
        lower = self.model_repo.lower()
        if "krea-2-turbo" in lower or "krea_2_turbo" in lower or "z-image-turbo" in lower:
            return 8, 0.0
        if "flux.2-klein" in lower or "flux-2-klein" in lower or "schnell" in lower:
            return 4, 0.0
        if "qwen-image-2.1" in lower or "qwen_image_2.1" in lower or "qwen-image-21" in lower:
            return 35, 5.0
        if "flux" in lower and "merged" in lower:
            return 28, 3.5
        if "moss-image" in lower or ("krea" in lower and "raw" in lower):
            return 28, 4.5
        if "chroma" in lower or "qwen-image" in lower:
            return 28, 4.0
        return 24, 3.5

    def _select_offload_strategy(self) -> str:
        if not torch.cuda.is_available():
            return "cpu"
        if self.vram_gb <= 18.0:
            return "model_cpu_offload"
        lower = self.model_repo.lower()
        if ("flux.2-dev" in lower or "flux-2-dev" in lower) and self.vram_gb < 28.0:
            return "model_cpu_offload"
        if not self._is_prequantized() and not (self.quantize == "4bit" and self._is_flux1()) and self.vram_gb < 48.0:
            return "model_cpu_offload"
        return "cuda"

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

                eff, backing = cache_staging.resolve_effective_cache_dir(raw)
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

    def load(self) -> None:
        with self._lock:
            with self._progress_lock:
                if self.loaded:
                    return
                self.error = None
            token = os.environ.get("HF_TOKEN") or None
            hub_cache = self._resolve_hub_cache_dir()
            dtype = (
                torch.bfloat16
                if torch.cuda.is_available() and torch.cuda.is_bf16_supported()
                else torch.float16
                if torch.cuda.is_available()
                else torch.float32
            )
            logger.info(
                "Loading FLUX model %s (device=%s, vram=%.2fGB, quantize=%s, cache_dir=%s)",
                self.model_repo,
                self.device,
                self.vram_gb,
                self.quantize,
                hub_cache,
            )

            try:
                import cache_staging as _cs
            except ImportError:
                _cs = None

            is_drive_model = (
                _cs.is_drive_model_request(self.model_repo)
                if _cs is not None
                else (
                    (os.environ.get("MODEL_SOURCE") or "").strip().lower() == "google_drive"
                    or bool((os.environ.get("MODEL_DRIVE_PATH") or "").strip())
                    or self.model_repo.startswith("drive:")
                    or self.model_repo.startswith("/content/drive/MyDrive/")
                )
            )
            is_custom_model = (
                _cs.is_custom_model_request()
                if _cs is not None
                else (os.environ.get("MODEL_IS_CUSTOM") or "").strip().lower() in ("1", "true", "yes")
            )
            strict_safe = is_drive_model or is_custom_model

            try:
                backing_drive = getattr(self, "_backing_drive_dir", None)
                eff_root = self.cache_dir or os.environ.get("HF_HOME")
                dl_kwargs: Dict[str, Any] = {"repo_id": self.model_repo, "token": token}

                is_qwen_omni = False
                base_local_dir = base_dl_kwargs = None
                if is_drive_model:
                    if _cs is None:
                        raise RuntimeError("Safe model validator (cache_staging) is required for Google Drive models.")
                    self._set_progress("loading_model", 5.0, f"Verifying Drive model: {self.model_repo}")
                    local_dir = _cs.resolve_safe_drive_model_path(self.model_repo)
                    _cs.validate_safe_model_path(local_dir, "flux", strict_no_unsafe_weights=True)
                    self._set_progress("downloading", 100.0, self.model_repo)
                else:
                    self._set_progress("downloading", 0.0, self.model_repo)
                    is_qwen_omni = _is_qwen_image_21_omni_repo(self.model_repo)
                    omni_subfolder = (
                        self._select_qwen_image_21_omni_subfolder() if is_qwen_omni else None
                    )
                    backing_drive = getattr(self, "_backing_drive_dir", None)
                    eff_root = self.cache_dir or os.environ.get("HF_HOME")
                    staged_hit = False
                    base_staged_hit = False
                    if backing_drive and eff_root:
                        try:
                            import cache_staging

                            staged_hit = cache_staging.stage_from_drive_if_valid(
                                self.model_repo, eff_root, backing_drive
                            )
                            if is_qwen_omni:
                                base_staged_hit = cache_staging.stage_from_drive_if_valid(
                                    QWEN_IMAGE_21_BASE_REPO, eff_root, backing_drive
                                )
                            if self.default_lora:
                                cache_staging.stage_from_drive_if_valid(
                                    self.default_lora, eff_root, backing_drive
                                )
                        except ImportError:
                            pass

                    dl_kwargs: Dict[str, Any] = {"repo_id": self.model_repo, "token": token}
                    if hub_cache is not None:
                        dl_kwargs["cache_dir"] = hub_cache
                    if staged_hit:
                        dl_kwargs["local_files_only"] = True
                    if is_qwen_omni and omni_subfolder:
                        dl_kwargs["allow_patterns"] = [f"{omni_subfolder}/*"]
                    elif _is_krea2_repo(self.model_repo):
                        dl_kwargs["ignore_patterns"] = ["turbo.safetensors", "raw.safetensors", "*.gguf"]
                    if is_custom_model:
                        if _cs is None:
                            raise RuntimeError("Safe model validator is required for custom models.")
                        dl_kwargs["allow_patterns"] = _cs.custom_hf_allow_patterns("flux")
                        dl_kwargs["ignore_patterns"] = list(dl_kwargs.get("ignore_patterns", [])) + list(_cs.CUSTOM_HF_IGNORE_PATTERNS)
                    tqdm_cls = _make_colab_tqdm(
                        lambda pct, desc: self._set_progress("downloading", pct, desc)
                    )
                    if tqdm_cls is not None:
                        dl_kwargs["tqdm_class"] = tqdm_cls
                    base_dl_kwargs: Optional[Dict[str, Any]] = None
                    if is_qwen_omni:
                        base_dl_kwargs = {
                            "repo_id": QWEN_IMAGE_21_BASE_REPO,
                            "token": token,
                            "ignore_patterns": ["transformer/*", "assets/*"],
                        }
                        if hub_cache is not None:
                            base_dl_kwargs["cache_dir"] = hub_cache
                        if base_staged_hit:
                            base_dl_kwargs["local_files_only"] = True
                        if tqdm_cls is not None:
                            base_dl_kwargs["tqdm_class"] = tqdm_cls
                    watcher_stop = None
                    if hub_cache and os.environ.get("HF_HUB_ENABLE_HF_TRANSFER") == "1":
                        try:
                            import cache_staging

                            watcher_stop = cache_staging.start_dir_progress_watcher(
                                hub_cache,
                                None,
                                lambda pct, desc: self._set_progress("downloading", pct, desc),
                                label=self.model_repo,
                            )
                        except ImportError:
                            pass
                    base_local_dir: Optional[str] = None
                    try:
                        try:
                            local_dir = snapshot_download(**dl_kwargs)
                        except Exception:
                            if dl_kwargs.pop("local_files_only", None):
                                local_dir = snapshot_download(**dl_kwargs)
                            else:
                                raise
                        if base_dl_kwargs is not None:
                            self._set_progress("downloading", 50.0, QWEN_IMAGE_21_BASE_REPO)
                            try:
                                base_local_dir = snapshot_download(**base_dl_kwargs)
                            except Exception:
                                if base_dl_kwargs.pop("local_files_only", None):
                                    base_local_dir = snapshot_download(**base_dl_kwargs)
                                else:
                                    raise
                    finally:
                        if watcher_stop is not None:
                            watcher_stop.set()
                    self._set_progress("downloading", 100.0, self.model_repo)

                    if is_custom_model:
                        _cs.validate_safe_model_path(local_dir, "flux", strict_no_unsafe_weights=False)
                    self._set_progress("downloading", 100.0, self.model_repo)

                self._set_progress("loading_model", 15.0, self.model_repo)
                is_flux1 = self._is_flux1() or _is_flux_pipeline_dir(local_dir)
                use_4bit = (
                    not is_qwen_omni
                    and not self._is_prequantized()
                    and is_flux1
                    and torch.cuda.is_available()
                    and (self.quantize == "4bit" or (self.quantize == "auto" and self.vram_gb < 28.0))
                )

                def _load_pipeline_from_dir(target_dir: str, target_base_dir: Optional[str] = None) -> Any:
                    eff_token = None if is_drive_model else token
                    if is_qwen_omni:
                        if QwenImage21Transformer2DModel is None:
                            raise RuntimeError(
                                "QwenImage21Transformer2DModel requires diffusers>=0.43.0"
                            )
                        pipe_cls_omni = (
                            QwenImage21Pipeline
                            if QwenImage21Pipeline is not None
                            else DiffusionPipeline
                        )
                        if pipe_cls_omni is None:
                            raise RuntimeError(
                                "QwenImage21Pipeline requires diffusers>=0.43.0"
                            )
                        logger.info(
                            "Loading Qwen-Image 2.1 Omni transformer (%s) with base %s",
                            omni_subfolder,
                            QWEN_IMAGE_21_BASE_REPO,
                        )
                        self._set_progress("loading_model", 35.0, f"transformer ({omni_subfolder})")
                        t_kwargs_omni: Dict[str, Any] = {
                            "subfolder": omni_subfolder,
                            "torch_dtype": dtype,
                            "token": token,
                        }
                        if hub_cache is not None:
                            t_kwargs_omni["cache_dir"] = hub_cache
                        transformer = QwenImage21Transformer2DModel.from_pretrained(
                            target_dir, **t_kwargs_omni
                        )
                        self._set_progress(
                            "loading_model",
                            75.0,
                            f"{getattr(pipe_cls_omni, '__name__', 'QwenImage21Pipeline')} ({QWEN_IMAGE_21_BASE_REPO})",
                        )
                        pipe_kwargs_omni: Dict[str, Any] = {
                            "transformer": transformer,
                            "torch_dtype": dtype,
                            "token": token,
                        }
                        if hub_cache is not None:
                            pipe_kwargs_omni["cache_dir"] = hub_cache
                        return pipe_cls_omni.from_pretrained(
                            target_base_dir or QWEN_IMAGE_21_BASE_REPO, **pipe_kwargs_omni
                        )

                    if use_4bit:
                        logger.info("Applying on-the-fly 4-bit NF4 quantization to FLUX.1 transformer & T5 encoder")
                        t_quant = DiffusersBitsAndBytesConfig(
                            load_in_4bit=True,
                            bnb_4bit_quant_type="nf4",
                            bnb_4bit_compute_dtype=dtype,
                        )
                        te_quant = TransformersBitsAndBytesConfig(
                            load_in_4bit=True,
                            bnb_4bit_quant_type="nf4",
                            bnb_4bit_compute_dtype=dtype,
                        )
                        self._set_progress("loading_model", 35.0, "transformer (NF4)")
                        t_kwargs: Dict[str, Any] = {
                            "subfolder": "transformer",
                            "quantization_config": t_quant,
                            "torch_dtype": dtype,
                            "token": eff_token,
                        }
                        if strict_safe:
                            t_kwargs["use_safetensors"] = True
                        if is_drive_model:
                            t_kwargs["local_files_only"] = True
                        elif hub_cache is not None:
                            t_kwargs["cache_dir"] = hub_cache
                        transformer = FluxTransformer2DModel.from_pretrained(target_dir, **t_kwargs)
                        self._set_progress("loading_model", 65.0, "text_encoder_2 (NF4)")
                        te_kwargs: Dict[str, Any] = {
                            "subfolder": "text_encoder_2",
                            "quantization_config": te_quant,
                            "torch_dtype": dtype,
                            "token": eff_token,
                        }
                        if strict_safe:
                            te_kwargs["use_safetensors"] = True
                            te_kwargs["trust_remote_code"] = False
                        if is_drive_model:
                            te_kwargs["local_files_only"] = True
                        elif hub_cache is not None:
                            te_kwargs["cache_dir"] = hub_cache
                        text_encoder_2 = T5EncoderModel.from_pretrained(target_dir, **te_kwargs)
                        self._set_progress("loading_model", 85.0, "FluxPipeline")
                        pipe_kwargs_4bit: Dict[str, Any] = {
                            "transformer": transformer,
                            "text_encoder_2": text_encoder_2,
                            "torch_dtype": dtype,
                            "token": eff_token,
                        }
                        if strict_safe:
                            pipe_kwargs_4bit["use_safetensors"] = True
                            pipe_kwargs_4bit["trust_remote_code"] = False
                        if is_drive_model:
                            pipe_kwargs_4bit["local_files_only"] = True
                        elif hub_cache is not None:
                            pipe_kwargs_4bit["cache_dir"] = hub_cache
                        return FluxPipeline.from_pretrained(target_dir, **pipe_kwargs_4bit)

                    pipe_cls = (
                        FluxPipeline
                        if is_flux1 or DiffusionPipeline is None
                        else DiffusionPipeline
                    )
                    self._set_progress(
                        "loading_model",
                        45.0,
                        f"{getattr(pipe_cls, '__name__', 'Pipeline')} ({self.model_repo})",
                    )
                    pipe_kwargs: Dict[str, Any] = {"torch_dtype": dtype, "token": eff_token}
                    if strict_safe:
                        pipe_kwargs["use_safetensors"] = True
                        pipe_kwargs["trust_remote_code"] = False
                    if is_drive_model:
                        pipe_kwargs["local_files_only"] = True
                    elif hub_cache is not None:
                        pipe_kwargs["cache_dir"] = hub_cache
                    if not strict_safe and "moss-image" in self.model_repo.lower():
                        pipe_kwargs["custom_pipeline"] = "pipeline_moss_image"
                        pipe_kwargs["trust_remote_code"] = True
                    return pipe_cls.from_pretrained(target_dir, **pipe_kwargs)

                try:
                    self.pipe = _load_pipeline_from_dir(local_dir, base_local_dir)
                except Exception as load_exc:
                    err_lower = str(load_exc).lower()
                    corrupted = any(
                        needle in err_lower
                        for needle in (
                            "unable to load weights from checkpoint",
                            "safetensorerror",
                            "deserializing header",
                            "unexpected eof",
                            "truncated",
                        )
                    )
                    if not corrupted or is_drive_model:
                        raise
                    logger.warning(
                        "Corrupted cached checkpoint detected (%s); purging %s and forcing clean re-download",
                        load_exc,
                        local_dir,
                    )
                    self._set_progress("downloading", 0.0, f"Re-downloading corrupted cache: {self.model_repo}")
                    try:
                        shutil.rmtree(local_dir, ignore_errors=True)
                    except Exception:
                        pass
                    dl_kwargs["force_download"] = True
                    local_dir = snapshot_download(**dl_kwargs)
                    if is_custom_model and _cs is not None:
                        _cs.validate_safe_model_path(local_dir, "flux", strict_no_unsafe_weights=False)
                    if base_dl_kwargs is not None:
                        if base_local_dir:
                            try:
                                shutil.rmtree(base_local_dir, ignore_errors=True)
                            except Exception:
                                pass
                        base_dl_kwargs["force_download"] = True
                        base_local_dir = snapshot_download(**base_dl_kwargs)
                    self._set_progress("downloading", 100.0, self.model_repo)
                    self.pipe = _load_pipeline_from_dir(local_dir, base_local_dir)

                # Ensure safety checker is completely disabled
                if hasattr(self.pipe, "safety_checker"):
                    self.pipe.safety_checker = None
                if hasattr(self.pipe, "requires_safety_checker"):
                    self.pipe.requires_safety_checker = False

                strategy = self._select_offload_strategy()
                if strategy == "model_cpu_offload":
                    logger.info(
                        "Enabling CPU offload for FLUX on %.2fGB VRAM (prequantized=%s, use_4bit=%s)",
                        self.vram_gb,
                        self._is_prequantized(),
                        use_4bit,
                    )
                    try:
                        self.pipe.enable_model_cpu_offload()
                    except Exception as offload_exc:
                        logger.warning(
                            "enable_model_cpu_offload failed (%s); falling back to sequential CPU offload",
                            offload_exc,
                        )
                        if hasattr(self.pipe, "enable_sequential_cpu_offload"):
                            self.pipe.enable_sequential_cpu_offload()
                        else:
                            raise
                elif strategy == "cuda":
                    self.pipe.to("cuda")

                if hasattr(self.pipe, "enable_vae_slicing"):
                    self.pipe.enable_vae_slicing()

                if self.default_lora:
                    self._set_progress("loading_model", 95.0, f"LoRA: {self.default_lora}")
                    self._apply_lora_unlocked(self.default_lora)

                with self._progress_lock:
                    self.loaded = True
                backing_drive = getattr(self, "_backing_drive_dir", None)
                eff_root = self.cache_dir or os.environ.get("HF_HOME")
                if not is_drive_model and backing_drive and eff_root and _cs is not None:
                    _cs.sync_to_drive_async(self.model_repo, eff_root, backing_drive)
                    if is_qwen_omni:
                        _cs.sync_to_drive_async(QWEN_IMAGE_21_BASE_REPO, eff_root, backing_drive)
                self._set_progress("loading_model", 100.0, self.model_repo)
                self._set_progress("ready", 100.0, self.model_repo)
                logger.info("FLUX pipeline ready (safety_checker=disabled, strategy=%s)", strategy)
            except Exception as exc:
                with self._progress_lock:
                    self.loaded = False
                self._set_progress("error", None, str(exc), error=str(exc))
                raise

    @staticmethod
    def _accepts_kwarg(fn: Any, arg_name: str) -> bool:
        try:
            params = inspect.signature(fn).parameters
        except (TypeError, ValueError):
            return False
        if arg_name in params:
            return True
        return any(p.kind == inspect.Parameter.VAR_KEYWORD for p in params.values())

    def _apply_lora_unlocked(self, lora_repo: Optional[str]) -> None:
        if lora_repo == self.active_lora:
            return
        if self.active_lora is not None:
            logger.info("Unloading LoRA: %s", self.active_lora)
            if hasattr(self.pipe, "unload_lora_weights"):
                self.pipe.unload_lora_weights()
            self.active_lora = None
        if lora_repo:
            token = os.environ.get("HF_TOKEN") or None
            hub_cache = self._resolve_hub_cache_dir()
            logger.info("Loading LoRA weights: %s", lora_repo)
            lora_kwargs: Dict[str, Any] = {"token": token}
            if hub_cache is not None:
                lora_kwargs["cache_dir"] = hub_cache
            if self._accepts_kwarg(self.pipe.load_lora_weights, "adapter_name"):
                lora_kwargs["adapter_name"] = "default"
            self.pipe.load_lora_weights(lora_repo, **lora_kwargs)
            self.active_lora = lora_repo
            backing_drive = getattr(self, "_backing_drive_dir", None)
            eff_root = self.cache_dir or os.environ.get("HF_HOME")
            if backing_drive and eff_root:
                try:
                    import cache_staging

                    cache_staging.sync_to_drive_async(lora_repo, eff_root, backing_drive)
                except ImportError:
                    pass

    def generate(self, req: ImageGenerationRequest) -> Dict[str, Any]:
        if not self.loaded:
            self.load()
        width, height = parse_size(req.size)
        default_steps, default_guidance = self._default_steps_and_guidance()
        steps = req.steps if req.steps is not None else default_steps
        guidance = req.guidance_scale if req.guidance_scale is not None else default_guidance
        if req.lora_repo is not None:
            req_lora = req.lora_repo.strip()
            target_lora = None if (not req_lora or req_lora.lower() == "none") else req_lora
        else:
            target_lora = self.default_lora

        with self._lock:
            self._apply_lora_unlocked(target_lora)

            generator: Optional[torch.Generator] = None
            if req.seed is not None:
                gen_device = "cuda" if torch.cuda.is_available() else "cpu"
                generator = torch.Generator(device=gen_device).manual_seed(req.seed)

            call_kwargs: Dict[str, Any] = {
                "prompt": req.prompt,
                "width": width,
                "height": height,
                "num_inference_steps": steps,
                "num_images_per_prompt": req.n,
                "generator": generator,
            }

            try:
                sig_params = inspect.signature(self.pipe).parameters
            except (TypeError, ValueError):
                sig_params = {}
            has_var_kw = any(
                p.kind == inspect.Parameter.VAR_KEYWORD for p in sig_params.values()
            )

            use_true_cfg = "true_cfg_scale" in sig_params and "guidance_scale" not in sig_params
            if use_true_cfg:
                call_kwargs["true_cfg_scale"] = guidance
            elif not sig_params or "guidance_scale" in sig_params or has_var_kw:
                call_kwargs["guidance_scale"] = guidance

            if "use_kv_cache" in sig_params:
                call_kwargs["use_kv_cache"] = True

            if req.negative_prompt and req.negative_prompt.strip():
                if "negative_prompt" in sig_params or has_var_kw:
                    call_kwargs["negative_prompt"] = req.negative_prompt.strip()
            elif use_true_cfg and guidance > 1.0 and ("negative_prompt" in sig_params or has_var_kw):
                # QwenImage21Pipeline disables true CFG when negative_prompt is None/empty.
                call_kwargs["negative_prompt"] = " "

            ref_images = decode_reference_images(req.reference_images)
            if ref_images:
                if "image" in sig_params or has_var_kw:
                    if use_true_cfg and "output_resolution" in sig_params:
                        call_kwargs["image"] = ref_images
                        call_kwargs["output_resolution"] = max(width, height)
                    else:
                        call_kwargs["image"] = ref_images if len(ref_images) > 1 else ref_images[0]
                else:
                    raise ValueError(
                        f"Model '{self.model_repo}' pipeline does not support reference images."
                    )

            if self.active_lora:
                set_adapters_fn = getattr(self.pipe, "set_adapters", None)
                if callable(set_adapters_fn):
                    set_adapters_fn(["default"], adapter_weights=[req.lora_scale])
                elif "attention_kwargs" in sig_params:
                    call_kwargs["attention_kwargs"] = {"scale": req.lora_scale}
                elif "joint_attention_kwargs" in sig_params:
                    call_kwargs["joint_attention_kwargs"] = {"scale": req.lora_scale}
                elif has_var_kw:
                    call_kwargs["attention_kwargs"] = {"scale": req.lora_scale}

            try:
                # Use torch.no_grad() instead of torch.inference_mode() because diffusers/PEFT
                # LoRA & offload hooks may touch requires_grad on tensors created during forward.
                with torch.no_grad():
                    result = self.pipe(**call_kwargs)
            except Exception:
                if torch.cuda.is_available():
                    torch.cuda.empty_cache()
                raise

        data: List[Dict[str, Any]] = []
        for img in result.images:
            buf = io.BytesIO()
            img.save(buf, format="PNG")
            encoded = base64.b64encode(buf.getvalue()).decode("ascii")
            data.append({"b64_json": encoded, "revised_prompt": req.prompt})

        return {"created": int(time.time()), "data": data}


runtime: Optional[FluxRuntime] = None

app = FastAPI(title="Colab Dashboard — Image Generation Worker", version="1.0.0")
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
    assert runtime is not None
    return runtime.get_health()


@app.get("/v1/models")
def list_models() -> Dict[str, Any]:
    assert runtime is not None
    return {
        "object": "list",
        "data": [
            {
                "id": runtime.model_repo,
                "object": "model",
                "created": int(time.time()),
                "owned_by": "colab-dashboard",
            }
        ],
    }


@app.post("/v1/images/generations")
def generate_images(req: ImageGenerationRequest) -> Any:
    assert runtime is not None
    not_ready = _ensure_ready_response(runtime)
    if not_ready is not None:
        return not_ready
    try:
        return runtime.generate(req)
    except ValueError as exc:
        return _error_json(400, str(exc), "invalid_request_error")
    except Exception as exc:
        logger.exception("FLUX generation error")
        return _error_json(500, str(exc), "server_error")


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="OpenAI-compatible Image Generation Colab worker")
    parser.add_argument(
        "--model",
        default=os.environ.get("MODEL_REPO", "unsloth/Krea-2-Turbo"),
    )
    parser.add_argument("--lora", default=os.environ.get("LORA_REPO", ""))
    parser.add_argument("--quantize", default=os.environ.get("QUANTIZE", "auto"))
    parser.add_argument("--cache-dir", default=os.environ.get("HF_HOME", ""))
    parser.add_argument("--host", default=os.environ.get("HOST", "127.0.0.1"))
    parser.add_argument("--port", type=int, default=int(os.environ.get("PORT", "8002")))
    parser.add_argument("--lazy", action="store_true", help="Defer model load until first request")
    return parser.parse_args()


def main() -> None:
    global runtime
    args = parse_args()
    if args.cache_dir:
        configure_cache_dirs(args.cache_dir)
        logger.info("Using HF_HOME cache directory: %s", args.cache_dir)

    runtime = FluxRuntime(
        model_repo=args.model,
        quantize=args.quantize,
        default_lora=args.lora or None,
        cache_dir=args.cache_dir or None,
    )
    if not args.lazy:
        runtime.start_background_load()

    uvicorn.run(app, host=args.host, port=args.port, log_level="info")


if __name__ == "__main__":
    main()
