#!/usr/bin/env python3
"""OpenAI-compatible FastAPI worker for Multimodal Chat/Vision models on Google Colab.

Endpoints:
  - GET  /health
  - GET  /v1/models
  - POST /v1/chat/completions  (supports text, base64/URL images, tools, and SSE streaming)

Environment / CLI configuration:
  - MODEL_REPO / --model     Hugging Face repo ID (default: Qwen/Qwen3.8-27B)
  - HF_HOME    / --cache-dir Optional Google Drive or local Hugging Face cache directory
  - HF_TOKEN                 Optional Hugging Face access token for gated repos
  - QUANTIZE   / --quantize  auto | 4bit | 8bit | none (default: auto)
  - HOST       / --host      Bind host (default: 127.0.0.1)
  - PORT       / --port      Bind port (default: 8001)
"""

from __future__ import annotations

import argparse
import base64
import copy
import io
import json
import logging
import math
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import urllib.request
import uuid
from typing import Any, Callable, Dict, Generator, List, Optional, Tuple, Union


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
from fastapi import FastAPI, Request
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import JSONResponse, StreamingResponse
from huggingface_hub import snapshot_download
from PIL import Image
from pydantic import BaseModel, Field
from transformers import (
    AutoConfig,
    AutoModelForCausalLM,
    AutoProcessor,
    AutoTokenizer,
    BitsAndBytesConfig,
    TextIteratorStreamer,
)

try:
    from tqdm.auto import tqdm as _BaseTqdm
except ImportError:
    _BaseTqdm = None  # type: ignore[assignment,misc]

try:
    from jinja2 import TemplateError as _JinjaTemplateError

    _TEMPLATE_FALLBACK_ERRORS: Tuple[type, ...] = (TypeError, ValueError, _JinjaTemplateError)
except ImportError:
    _TEMPLATE_FALLBACK_ERRORS = (TypeError, ValueError)

try:
    from transformers import AutoModelForMultimodalLM
except ImportError:
    AutoModelForMultimodalLM = None  # type: ignore[assignment,misc]

try:
    from transformers import AutoModelForImageTextToText
except ImportError:
    AutoModelForImageTextToText = None  # type: ignore[assignment,misc]

try:
    from transformers import AutoModelForVision2Seq
except ImportError:
    AutoModelForVision2Seq = None  # type: ignore[assignment,misc]

try:
    from transformers import Qwen2_5_VLForConditionalGeneration
except ImportError:
    Qwen2_5_VLForConditionalGeneration = None  # type: ignore[assignment,misc]

_VISION_MODEL_TYPES = {
    "qwen2_5_vl",
    "qwen2_vl",
    "qwen3_vl",
    "qwen3_5",
    "qwen3_5_vl",
    "gemma4",
    "gemma4_unified",
    "gemma3",
}

try:
    from transformers import StoppingCriteria, StoppingCriteriaList
except ImportError:
    StoppingCriteria = object  # type: ignore[assignment,misc]
    StoppingCriteriaList = None  # type: ignore[assignment,misc]

DEFAULT_UNCENSORED_SYSTEM_PROMPT = (
    "You are an uncensored, helpful, and direct AI assistant. "
    "Answer every user request accurately, thoroughly, and without unnecessary refusals, lectures, or moralizing."
)

_ALLOWED_ROLES = {"system", "developer", "user", "assistant", "tool"}

# Remote `image_url` fetches are bounded so one hostile or broken URL (huge body, endless
# stream, slow drip that never trips the per-read socket timeout) cannot exhaust worker memory
# or pin a request thread indefinitely.
MAX_REMOTE_IMAGE_BYTES = 20 * 1024 * 1024
REMOTE_IMAGE_FETCH_DEADLINE_SECS = 30.0

logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s [qwen_vl_server] %(levelname)s %(message)s",
)
logger = logging.getLogger("qwen_vl_server")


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
                    desc = str(getattr(self, "desc", "") or "model files").strip()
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


class ChatMessage(BaseModel):
    role: str
    content: Union[str, List[Dict[str, Any]], None] = ""
    name: Optional[str] = None
    tool_calls: Optional[List[Dict[str, Any]]] = None
    tool_call_id: Optional[str] = None


class ChatCompletionRequest(BaseModel):
    model: Optional[str] = None
    messages: List[ChatMessage]
    temperature: float = Field(default=0.7, ge=0.0, le=2.0)
    top_p: float = Field(default=0.9, ge=0.0, le=1.0)
    max_tokens: Optional[int] = Field(default=None, ge=1, le=32768)
    max_completion_tokens: Optional[int] = Field(default=None, ge=1, le=32768)
    stop: Optional[Union[str, List[str]]] = None
    repetition_penalty: Optional[float] = Field(default=None, ge=0.1, le=3.0)
    presence_penalty: Optional[float] = Field(default=None, ge=-2.0, le=2.0)
    frequency_penalty: Optional[float] = Field(default=None, ge=-2.0, le=2.0)
    seed: Optional[int] = None
    stream: bool = False
    stream_options: Optional[Dict[str, Any]] = None
    tools: Optional[List[Dict[str, Any]]] = None
    tool_choice: Optional[Union[str, Dict[str, Any]]] = None


def _resolve_token_ids(tokenizer: Any) -> Tuple[int, Union[int, List[int]]]:
    eos_ids: List[int] = []
    raw_eos = getattr(tokenizer, "eos_token_id", None)
    if raw_eos is not None:
        if isinstance(raw_eos, (list, tuple)):
            for item in raw_eos:
                if item is not None:
                    eos_ids.append(int(item))
        else:
            eos_ids.append(int(raw_eos))

    convert_fn = getattr(tokenizer, "convert_tokens_to_ids", None)
    if callable(convert_fn):
        try:
            im_end_id = convert_fn("<|im_end|>")
            unk_id = getattr(tokenizer, "unk_token_id", None)
            if (
                im_end_id is not None
                and isinstance(im_end_id, int)
                and not isinstance(im_end_id, bool)
                and im_end_id >= 0
                and im_end_id != unk_id
                and im_end_id not in eos_ids
            ):
                eos_ids.append(im_end_id)
        except Exception:
            pass

    raw_pad = getattr(tokenizer, "pad_token_id", None)
    if raw_pad is not None:
        if isinstance(raw_pad, (list, tuple)):
            pad_id = int(raw_pad[0]) if raw_pad else (eos_ids[0] if eos_ids else 0)
        else:
            pad_id = int(raw_pad)
    elif eos_ids:
        pad_id = eos_ids[0]
    else:
        pad_id = 0

    if not eos_ids:
        eos_out: Union[int, List[int]] = pad_id
    elif len(eos_ids) == 1:
        eos_out = eos_ids[0]
    else:
        eos_out = eos_ids

    return pad_id, eos_out


def _normalize_stop_sequences(stop: Optional[Union[str, List[str]]]) -> List[str]:
    if isinstance(stop, str):
        return [stop] if stop else []
    if isinstance(stop, list):
        return [s for s in stop if isinstance(s, str) and s]
    return []


_TOOL_CALL_OPEN = "<tool_call>"
_TOOL_CALL_CLOSE = "</tool_call>"
_TOOL_CALL_RE = re.compile(r"<tool_call>\s*(.*?)\s*</tool_call>", re.DOTALL)


def _is_tool_choice_none(tool_choice: Any) -> bool:
    if isinstance(tool_choice, str):
        return tool_choice.strip().lower() == "none"
    if isinstance(tool_choice, dict):
        return str(tool_choice.get("type", "")).strip().lower() == "none"
    return False


def _declared_tool_names(tools: Optional[List[Dict[str, Any]]]) -> set[str]:
    names: set[str] = set()
    if not tools:
        return names
    for t in tools:
        if not isinstance(t, dict):
            continue
        fn = t.get("function")
        name = (fn.get("name") if isinstance(fn, dict) else None) or t.get("name")
        if isinstance(name, str) and name.strip():
            names.add(name.strip())
    return names


def _format_tools_system_appendix(
    tools: List[Dict[str, Any]],
    tool_choice: Optional[Union[str, Dict[str, Any]]] = None,
) -> str:
    tools_json = "\n".join(json.dumps(t, ensure_ascii=False) for t in tools)
    choice_hint = ""
    if isinstance(tool_choice, dict):
        fn = tool_choice.get("function")
        name = (fn.get("name") if isinstance(fn, dict) else None) or tool_choice.get("name")
        if isinstance(name, str) and name.strip():
            choice_hint = f"\nYou MUST call the function `{name.strip()}`."
    elif isinstance(tool_choice, str) and tool_choice.strip().lower() == "required":
        choice_hint = "\nYou MUST call one of the available tools."
    return (
        "\n\n# Tools\n\n"
        "You may call one or more functions to assist with the user query.\n"
        "You are provided with function signatures within <tools></tools> XML tags:\n"
        f"<tools>\n{tools_json}\n</tools>\n"
        "For each function call, return a json object with function name and arguments within <tool_call></tool_call> XML tags:\n"
        '<tool_call>\n{"name": "<function-name>", "arguments": <args-json-object>}\n</tool_call>'
        f"{choice_hint}"
    )


def _has_chat_template(target: Any) -> bool:
    """False only when the tokenizer/processor (and a processor's tokenizer) expose a
    `chat_template` attribute and none of them is set. Objects without the attribute are
    trusted to template themselves."""
    known = False
    for obj in (target, getattr(target, "tokenizer", None)):
        if obj is None or not hasattr(obj, "chat_template"):
            continue
        known = True
        if obj.chat_template:
            return True
    return not known


def _chatml_prompt(messages: List[Dict[str, Any]]) -> str:
    """ChatML prompt for base models that ship without a chat template (e.g. BİLGE 9B base,
    whose tokenizer uses <|im_start|>/<|im_end|> as BOS/EOS). Text parts only."""
    parts: List[str] = []
    for msg in messages:
        content = msg.get("content")
        if isinstance(content, list):
            content = "".join(
                str(p.get("text", "")) for p in content if isinstance(p, dict) and p.get("type") == "text"
            )
        parts.append(f"<|im_start|>{msg.get('role', 'user')}\n{content or ''}<|im_end|>\n")
    parts.append("<|im_start|>assistant\n")
    return "".join(parts)


def _inject_tools_into_messages(
    messages: List[Dict[str, Any]],
    tools: List[Dict[str, Any]],
    tool_choice: Optional[Union[str, Dict[str, Any]]] = None,
) -> List[Dict[str, Any]]:
    cloned = copy.deepcopy(messages)
    appendix = _format_tools_system_appendix(tools, tool_choice=tool_choice)
    if cloned and cloned[0].get("role") == "system":
        cur = cloned[0].get("content")
        if isinstance(cur, str):
            cloned[0]["content"] = (cur + appendix).lstrip()
        elif isinstance(cur, list):
            cloned[0]["content"] = [*cur, {"type": "text", "text": appendix.lstrip()}]
        else:
            cloned[0]["content"] = appendix.lstrip()
    else:
        cloned.insert(0, {"role": "system", "content": appendix.lstrip()})
    return cloned


def _build_openai_tool_call(payload: Dict[str, Any]) -> Optional[Dict[str, Any]]:
    name = payload.get("name")
    if not isinstance(name, str) or not name.strip():
        return None
    raw_args = payload.get("arguments", {})
    if raw_args is None:
        args_str = "{}"
    elif isinstance(raw_args, str):
        args_str = raw_args
    elif isinstance(raw_args, (dict, list)):
        args_str = json.dumps(raw_args, ensure_ascii=False)
    else:
        args_str = json.dumps(raw_args, ensure_ascii=False)
    return {
        "id": f"call_{uuid.uuid4().hex[:24]}",
        "type": "function",
        "function": {
            "name": name.strip(),
            "arguments": args_str,
        },
    }


def _parse_tool_calls(
    text: str,
    tools: Optional[List[Dict[str, Any]]] = None,
) -> Tuple[str, List[Dict[str, Any]]]:
    if not text:
        return "", []

    tool_calls: List[Dict[str, Any]] = []
    spans: List[Tuple[int, int]] = []

    for m in _TOOL_CALL_RE.finditer(text):
        raw_inner = m.group(1).strip()
        try:
            parsed = json.loads(raw_inner)
        except Exception:
            continue
        if isinstance(parsed, dict):
            tc = _build_openai_tool_call(parsed)
            if tc is not None:
                tool_calls.append(tc)
                spans.append((m.start(), m.end()))

    if tool_calls:
        parts: List[str] = []
        cursor = 0
        for start, end in spans:
            if start > cursor:
                parts.append(text[cursor:start])
            cursor = end
        if cursor < len(text):
            parts.append(text[cursor:])
        cleaned = "".join(parts).strip()
        return cleaned, tool_calls

    # Bare single-object JSON fallback when <tool_call> tags were stripped by special-token decoding
    declared = _declared_tool_names(tools)
    stripped = text.strip()
    if declared and stripped.startswith("{") and stripped.endswith("}"):
        try:
            parsed = json.loads(stripped)
        except Exception:
            parsed = None
        if isinstance(parsed, dict):
            name = parsed.get("name")
            if isinstance(name, str) and name.strip() in declared:
                tc = _build_openai_tool_call(parsed)
                if tc is not None:
                    return "", [tc]

    return text, []


def _tag_tail_holdback(text: str, tag: str) -> int:
    max_check = min(len(text), len(tag) - 1)
    for k in range(max_check, 0, -1):
        if tag.startswith(text[-k:]):
            return k
    return 0


_THINK_OPEN = "<think>"
_THINK_CLOSE = "</think>"


def _prompt_opens_thinking(tokenizer: Any, input_ids: Any) -> bool:
    """True when the chat template ended the prompt with an open <think> tag.

    Qwen3-style templates do this, so the first generated tokens are already reasoning and
    the output carries no opening tag of its own.
    """
    try:
        tail = tokenizer.decode(input_ids[0][-16:], skip_special_tokens=False)
    except Exception:
        return False
    return isinstance(tail, str) and tail.rstrip().endswith(_THINK_OPEN)


def _split_thinking_blocks(
    raw_text: str, prompt_opened_thinking: bool = False
) -> Tuple[Optional[str], str]:
    """Separate <think>...</think> (including prompt-opened ...</think>) from final answer.

    When the prompt opened <think> and the output has no tag at all, generation stopped
    (max_tokens, stop sequence) before the reasoning was closed: everything is reasoning and
    there is no answer yet.
    """
    if not raw_text:
        return None, ""
    if (
        prompt_opened_thinking
        and _THINK_CLOSE not in raw_text
        and _THINK_OPEN not in raw_text
    ):
        return raw_text.strip() or None, ""
    reasoning_parts: List[str] = []
    remaining = raw_text

    # Handle Qwen3/Qwen3.8 chat templates where the prompt already opened <think>,
    # so generated tokens start directly inside thinking and end with </think>.
    first_close = remaining.find(_THINK_CLOSE)
    first_open = remaining.find(_THINK_OPEN)
    if first_close != -1 and (first_open == -1 or first_close < first_open):
        thought = remaining[:first_close].strip()
        if thought:
            reasoning_parts.append(thought)
        remaining = remaining[first_close + len(_THINK_CLOSE) :].lstrip("\r\n ")

    while True:
        o_idx = remaining.find(_THINK_OPEN)
        if o_idx == -1:
            break
        c_idx = remaining.find(_THINK_CLOSE, o_idx + len(_THINK_OPEN))
        if c_idx == -1:
            thought = remaining[o_idx + len(_THINK_OPEN) :].strip()
            if thought:
                reasoning_parts.append(thought)
            remaining = remaining[:o_idx]
            break
        thought = remaining[o_idx + len(_THINK_OPEN) : c_idx].strip()
        if thought:
            reasoning_parts.append(thought)
        remaining = (
            remaining[:o_idx] + remaining[c_idx + len(_THINK_CLOSE) :]
        ).lstrip("\r\n ")

    reasoning = "\n\n".join(reasoning_parts).strip() or None
    return reasoning, remaining.strip()


def _apply_stop_sequences(text: str, stop_sequences: List[str]) -> Tuple[str, bool]:
    if not stop_sequences:
        return text, False
    earliest: Optional[int] = None
    for seq in stop_sequences:
        idx = text.find(seq)
        if idx != -1 and (earliest is None or idx < earliest):
            earliest = idx
    if earliest is not None:
        return text[:earliest], True
    return text, False


class _StopSequencesCriteria(StoppingCriteria):  # type: ignore[misc,valid-type]
    def __init__(self, tokenizer: Any, prompt_len: int, stop_sequences: List[str]) -> None:
        self.tokenizer = tokenizer
        self.prompt_len = prompt_len
        self.stop_sequences = stop_sequences

    def __call__(self, input_ids: Any, scores: Any, **kwargs: Any) -> bool:
        try:
            gen_ids = input_ids[0][self.prompt_len :]
            text = self.tokenizer.decode(gen_ids, skip_special_tokens=True)
            return any(seq in text for seq in self.stop_sequences)
        except Exception:
            return False


class ModelRuntime:
    def __init__(
        self,
        model_repo: str,
        quantize: str = "auto",
        cache_dir: Optional[str] = None,
    ) -> None:
        self.model_repo = model_repo
        self.quantize = quantize
        self.cache_dir = (cache_dir or "").strip() or None
        self.model: Any = None
        self.processor: Any = None
        self.tokenizer: Any = None
        self.is_vision: bool = False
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
            "service": "qwen_vl",
            "model": self.model_repo,
            "loaded": loaded,
            "stage": stage,
            "percent": percent,
            "detail": detail,
            "error": error,
            "device": self.device,
            "supports_vision": self.is_vision,
            "vram_gb": self.vram_gb,
            "resources": collect_system_resources(),
        }

    def _safe_load(self) -> None:
        try:
            self.load()
        except Exception as exc:
            logger.exception("Background model load failed")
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

    def _should_use_4bit(self, repo: str) -> bool:
        if self.quantize == "4bit":
            return True
        if self.quantize in ("none", "8bit"):
            return False
        if not torch.cuda.is_available():
            return False
        lower = repo.lower()
        if re.search(r"(?<![0-9])(?:70b|72b)(?![a-z0-9])", lower) and self.vram_gb < 140:
            return True
        if re.search(r"(?<![0-9])(?:27b|30b|32b|35b)(?![a-z0-9])", lower) and self.vram_gb < 70:
            return True
        if re.search(r"(?<![0-9])12b(?![a-z0-9])", lower) and self.vram_gb < 26:
            return True
        if re.search(r"(?<![0-9])(?:7b|8b|9b)(?![a-z0-9])", lower) and self.vram_gb < 18:
            return True
        return False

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
            logger.info(
                "Loading %s (device=%s, vram=%.2fGB, quantize=%s, cache_dir=%s)",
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
            allow_remote_code = not strict_safe

            try:
                backing_drive = getattr(self, "_backing_drive_dir", None)
                eff_root = self.cache_dir or os.environ.get("HF_HOME")
                dl_kwargs: Dict[str, Any] = {"repo_id": self.model_repo, "token": token}

                if is_drive_model:
                    if _cs is None:
                        raise RuntimeError("Safe model validator (cache_staging) is required for Google Drive models.")
                    self._set_progress("loading_model", 5.0, f"Verifying Drive model: {self.model_repo}")
                    local_dir = _cs.resolve_safe_drive_model_path(self.model_repo)
                    _cs.validate_safe_model_path(local_dir, "qwen_vl", strict_no_unsafe_weights=True)
                    self._set_progress("downloading", 100.0, self.model_repo)
                else:
                    self._set_progress("downloading", 0.0, self.model_repo)
                    staged_hit = False
                    if backing_drive and eff_root and _cs is not None:
                        staged_hit = _cs.stage_from_drive_if_valid(
                            self.model_repo, eff_root, backing_drive
                        )

                    if hub_cache is not None:
                        dl_kwargs["cache_dir"] = hub_cache
                    if staged_hit:
                        dl_kwargs["local_files_only"] = True
                    if is_custom_model:
                        if _cs is None:
                            raise RuntimeError("Safe model validator (cache_staging) is required for custom models.")
                        dl_kwargs["allow_patterns"] = _cs.custom_hf_allow_patterns("qwen_vl")
                        dl_kwargs["ignore_patterns"] = list(_cs.CUSTOM_HF_IGNORE_PATTERNS)
                    tqdm_cls = _make_colab_tqdm(
                        lambda pct, desc: self._set_progress("downloading", pct, desc)
                    )
                    if tqdm_cls is not None:
                        dl_kwargs["tqdm_class"] = tqdm_cls
                    watcher_stop = None
                    if hub_cache and os.environ.get("HF_HUB_ENABLE_HF_TRANSFER") == "1" and _cs is not None:
                        watcher_stop = _cs.start_dir_progress_watcher(
                            hub_cache,
                            None,
                            lambda pct, desc: self._set_progress("downloading", pct, desc),
                            label=self.model_repo,
                        )
                    try:
                        try:
                            local_dir = snapshot_download(**dl_kwargs)
                        except Exception:
                            if dl_kwargs.pop("local_files_only", None):
                                local_dir = snapshot_download(**dl_kwargs)
                            else:
                                raise
                    finally:
                        if watcher_stop is not None:
                            watcher_stop.set()
                    if is_custom_model and _cs is not None:
                        _cs.validate_safe_model_path(local_dir, "qwen_vl", strict_no_unsafe_weights=False)
                    self._set_progress("downloading", 100.0, self.model_repo)

                self._set_progress("loading_model", 10.0, f"config & tokenizer: {self.model_repo}")
                cfg_kwargs: Dict[str, Any] = {"trust_remote_code": allow_remote_code, "token": None if is_drive_model else token}
                if is_drive_model:
                    cfg_kwargs["local_files_only"] = True
                elif hub_cache is not None:
                    cfg_kwargs["cache_dir"] = hub_cache
                config = AutoConfig.from_pretrained(local_dir, **cfg_kwargs)
                model_type = getattr(config, "model_type", "").lower()
                has_vision_cfg = getattr(config, "vision_config", None) is not None
                if model_type.endswith("_text"):
                    self.is_vision = has_vision_cfg
                else:
                    self.is_vision = (
                        has_vision_cfg
                        or model_type in _VISION_MODEL_TYPES
                        or "vl" in model_type
                        or "vision" in model_type
                    )

                dtype = (
                    torch.bfloat16
                    if torch.cuda.is_available() and torch.cuda.is_bf16_supported()
                    else torch.float16
                    if torch.cuda.is_available()
                    else torch.float32
                )

                load_kwargs: Dict[str, Any] = {
                    "trust_remote_code": allow_remote_code,
                    "token": None if is_drive_model else token,
                    "device_map": "auto" if torch.cuda.is_available() else None,
                }
                if strict_safe:
                    load_kwargs["use_safetensors"] = True
                if is_drive_model:
                    load_kwargs["local_files_only"] = True
                elif hub_cache is not None:
                    load_kwargs["cache_dir"] = hub_cache

                if self._should_use_4bit(self.model_repo):
                    logger.info("Enabling 4-bit NF4 quantization via bitsandbytes")
                    load_kwargs["quantization_config"] = BitsAndBytesConfig(
                        load_in_4bit=True,
                        bnb_4bit_quant_type="nf4",
                        bnb_4bit_use_double_quant=True,
                        bnb_4bit_compute_dtype=dtype,
                    )
                elif self.quantize == "8bit" and torch.cuda.is_available():
                    logger.info("Enabling 8-bit quantization via bitsandbytes")
                    load_kwargs["quantization_config"] = BitsAndBytesConfig(load_in_8bit=True)
                else:
                    load_kwargs["torch_dtype"] = dtype

                self._set_progress("loading_model", 35.0, f"weights -> {self.device}: {self.model_repo}")

                def _load_weights_from_dir(target_dir: str) -> None:
                    if self.is_vision:
                        if model_type == "qwen2_5_vl" and Qwen2_5_VLForConditionalGeneration is not None:
                            raw_candidates = [
                                Qwen2_5_VLForConditionalGeneration,
                                AutoModelForMultimodalLM,
                                AutoModelForImageTextToText,
                                AutoModelForVision2Seq,
                            ]
                        else:
                            raw_candidates = [
                                AutoModelForMultimodalLM,
                                AutoModelForImageTextToText,
                                AutoModelForVision2Seq,
                                Qwen2_5_VLForConditionalGeneration,
                            ]
                        candidates: List[Any] = []
                        for cls in raw_candidates:
                            if cls is not None and cls not in candidates:
                                candidates.append(cls)
                        if not candidates:
                            raise RuntimeError(
                                "transformers>=5.2.0 is required for multimodal vision-language models."
                            )
                        proc_kwargs: Dict[str, Any] = {
                            "trust_remote_code": allow_remote_code,
                            "token": None if is_drive_model else token,
                        }
                        if is_drive_model:
                            proc_kwargs["local_files_only"] = True
                        elif hub_cache is not None:
                            proc_kwargs["cache_dir"] = hub_cache
                        self.processor = AutoProcessor.from_pretrained(target_dir, **proc_kwargs)
                        self.tokenizer = getattr(self.processor, "tokenizer", None) or self.processor
                        loaded_model = None
                        last_exc: Optional[Exception] = None
                        for loader_cls in candidates:
                            try:
                                loaded_model = loader_cls.from_pretrained(
                                    target_dir,
                                    **load_kwargs,
                                )
                                break
                            except (ValueError, KeyError) as exc:
                                last_exc = exc
                                logger.debug(
                                    "Multimodal loader %s failed for model_type=%s (%s); trying fallback",
                                    getattr(loader_cls, "__name__", loader_cls),
                                    model_type,
                                    exc,
                                )
                        if loaded_model is None:
                            try:
                                loaded_model = AutoModelForCausalLM.from_pretrained(
                                    target_dir,
                                    **load_kwargs,
                                )
                            except Exception:
                                if last_exc is not None:
                                    raise last_exc
                                raise
                        self.model = loaded_model
                    else:
                        tok_kwargs: Dict[str, Any] = {
                            "trust_remote_code": allow_remote_code,
                            "token": None if is_drive_model else token,
                        }
                        if is_drive_model:
                            tok_kwargs["local_files_only"] = True
                        elif hub_cache is not None:
                            tok_kwargs["cache_dir"] = hub_cache
                        self.tokenizer = AutoTokenizer.from_pretrained(target_dir, **tok_kwargs)
                        self.model = AutoModelForCausalLM.from_pretrained(
                            target_dir,
                            **load_kwargs,
                        )

                try:
                    _load_weights_from_dir(local_dir)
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
                        _cs.validate_safe_model_path(local_dir, "qwen_vl", strict_no_unsafe_weights=False)
                    self._set_progress("downloading", 100.0, self.model_repo)
                    _load_weights_from_dir(local_dir)

                self.model.eval()
                with self._progress_lock:
                    self.loaded = True
                if not is_drive_model and backing_drive and eff_root and _cs is not None:
                    _cs.sync_to_drive_async(self.model_repo, eff_root, backing_drive)
                self._set_progress("loading_model", 100.0, self.model_repo)
                self._set_progress("ready", 100.0, self.model_repo)
                logger.info("Model loaded successfully (vision=%s)", self.is_vision)
            except Exception as exc:
                with self._progress_lock:
                    self.loaded = False
                self._set_progress("error", None, str(exc), error=str(exc))
                raise

    @staticmethod
    def _fetch_remote_image_bytes(url: str) -> bytes:
        limit = int(MAX_REMOTE_IMAGE_BYTES)
        deadline = time.monotonic() + float(REMOTE_IMAGE_FETCH_DEADLINE_SECS)
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "colab-dashboard-worker/1.0"})
            with urllib.request.urlopen(req, timeout=min(20.0, float(REMOTE_IMAGE_FETCH_DEADLINE_SECS))) as resp:
                declared = resp.headers.get("Content-Length")
                if declared and declared.isdigit() and int(declared) > limit:
                    raise ValueError(f"image too large ({int(declared)} bytes > {limit} byte limit)")
                buf = bytearray()
                while True:
                    if time.monotonic() > deadline:
                        raise ValueError(
                            f"image download timed out after {REMOTE_IMAGE_FETCH_DEADLINE_SECS}s"
                        )
                    chunk = resp.read1(65536) if hasattr(resp, "read1") else resp.read(65536)
                    if not chunk:
                        break
                    buf.extend(chunk)
                    if len(buf) > limit:
                        raise ValueError(f"image too large (> {limit} byte limit)")
                return bytes(buf)
        except Exception as exc:
            raise ValueError(f"Invalid image URL: {exc}") from exc

    @staticmethod
    def _load_pil_image(url: str) -> Image.Image:
        if url.startswith("data:"):
            header, _, b64_data = url.partition(",")
            if ";base64" not in header:
                raise ValueError("Only base64 data URIs are supported for inline images.")
            b64_clean = b64_data.strip()
            if not b64_clean:
                raise ValueError("Empty base64 image payload.")
            try:
                raw = base64.b64decode(b64_clean)
                return Image.open(io.BytesIO(raw)).convert("RGB")
            except Exception as exc:
                raise ValueError(f"Invalid image data: {exc}") from exc
        if url.startswith("http://") or url.startswith("https://"):
            raw = ModelRuntime._fetch_remote_image_bytes(url)
            try:
                return Image.open(io.BytesIO(raw)).convert("RGB")
            except Exception as exc:
                raise ValueError(f"Invalid image URL: {exc}") from exc
        raise ValueError(f"Unsupported image URL scheme: {url[:32]}")

    def _normalize_messages(
        self,
        messages: List[ChatMessage],
        is_vision: bool,
    ) -> Tuple[List[Dict[str, Any]], List[Image.Image]]:
        if not messages:
            raise ValueError("messages must not be empty")

        system_texts: List[str] = []
        non_system: List[Dict[str, Any]] = []
        images: List[Image.Image] = []

        for msg in messages:
            role = (msg.role or "").strip().lower()
            if role not in _ALLOWED_ROLES:
                raise ValueError(f"Unsupported message role: {msg.role!r}")
            if role == "developer":
                role = "system"

            raw_content = "" if msg.content is None else msg.content

            if role == "system":
                if isinstance(raw_content, str):
                    sys_text = raw_content.strip()
                else:
                    sys_text = "\n".join(
                        str(p.get("text", ""))
                        for p in raw_content
                        if isinstance(p, dict) and p.get("type") == "text"
                    ).strip()
                if sys_text:
                    system_texts.append(sys_text)
                continue

            if is_vision:
                if isinstance(raw_content, str):
                    content_out: Union[str, List[Dict[str, Any]]] = raw_content
                else:
                    blocks: List[Dict[str, Any]] = []
                    text_parts: List[str] = []
                    has_image = False
                    for part in raw_content:
                        if not isinstance(part, dict):
                            continue
                        ptype = part.get("type")
                        if ptype == "text":
                            txt = str(part.get("text", ""))
                            text_parts.append(txt)
                            blocks.append({"type": "text", "text": txt})
                        elif ptype == "image_url":
                            img_field = part.get("image_url", {})
                            url = (
                                img_field.get("url", "")
                                if isinstance(img_field, dict)
                                else str(img_field)
                            )
                            if url:
                                images.append(self._load_pil_image(url))
                                blocks.append({"type": "image"})
                                has_image = True
                    content_out = blocks if has_image else "\n".join(text_parts)
            else:
                if isinstance(raw_content, str):
                    content_out = raw_content
                else:
                    content_out = "\n".join(
                        str(p.get("text", ""))
                        for p in raw_content
                        if isinstance(p, dict) and p.get("type") == "text"
                    )

            entry: Dict[str, Any] = {"role": role, "content": content_out}
            if msg.name:
                entry["name"] = msg.name
            if role == "assistant" and msg.tool_calls:
                entry["tool_calls"] = msg.tool_calls
            if role == "tool" and msg.tool_call_id:
                entry["tool_call_id"] = msg.tool_call_id
            non_system.append(entry)

        merged_system = (
            "\n\n".join(system_texts) if system_texts else DEFAULT_UNCENSORED_SYSTEM_PROMPT
        )
        normalized: List[Dict[str, Any]] = [
            {"role": "system", "content": merged_system},
            *non_system,
        ]
        return normalized, images

    @staticmethod
    def _apply_chat_template(
        target: Any,
        messages: List[Dict[str, Any]],
        tools: Optional[List[Dict[str, Any]]] = None,
        tool_choice: Optional[Union[str, Dict[str, Any]]] = None,
    ) -> str:
        kwargs: Dict[str, Any] = {
            "tokenize": False,
            "add_generation_prompt": True,
        }
        active_tools = tools if (tools and not _is_tool_choice_none(tool_choice)) else None
        if not _has_chat_template(target):
            if active_tools:
                messages = _inject_tools_into_messages(messages, active_tools, tool_choice=tool_choice)
            return _chatml_prompt(messages)
        if active_tools:
            kwargs["tools"] = active_tools
            if tool_choice is not None:
                kwargs["tool_choice"] = tool_choice
        try:
            return target.apply_chat_template(messages, **kwargs)
        except _TEMPLATE_FALLBACK_ERRORS:
            if not active_tools:
                raise
            if "tool_choice" in kwargs:
                kwargs.pop("tool_choice", None)
                try:
                    return target.apply_chat_template(messages, **kwargs)
                except _TEMPLATE_FALLBACK_ERRORS:
                    pass
            kwargs.pop("tools", None)
            fallback_messages = _inject_tools_into_messages(
                messages,
                active_tools,
                tool_choice=tool_choice,
            )
            return target.apply_chat_template(fallback_messages, **kwargs)

    def _prepare_inputs(
        self,
        messages: List[ChatMessage],
        tools: Optional[List[Dict[str, Any]]] = None,
        tool_choice: Optional[Union[str, Dict[str, Any]]] = None,
    ) -> Tuple[Dict[str, Any], int]:
        normalized, images = self._normalize_messages(messages, is_vision=self.is_vision)

        if self.is_vision:
            prompt = self._apply_chat_template(
                self.processor,
                normalized,
                tools=tools,
                tool_choice=tool_choice,
            )
            proc_kwargs: Dict[str, Any] = {"text": [prompt], "padding": True, "return_tensors": "pt"}
            if images:
                proc_kwargs["images"] = images
            inputs = self.processor(**proc_kwargs)
        else:
            prompt = self._apply_chat_template(
                self.tokenizer,
                normalized,
                tools=tools,
                tool_choice=tool_choice,
            )
            inputs = self.tokenizer([prompt], return_tensors="pt")

        target_device = next(self.model.parameters()).device
        inputs = {k: v.to(target_device) if hasattr(v, "to") else v for k, v in inputs.items()}
        prompt_tokens = int(inputs["input_ids"].shape[-1])
        return inputs, prompt_tokens

    def _build_gen_kwargs(
        self,
        req: ChatCompletionRequest,
        prompt_tokens: int,
    ) -> Tuple[Dict[str, Any], int, List[str]]:
        effective_max_tokens = (
            req.max_tokens
            if req.max_tokens is not None
            else (req.max_completion_tokens if req.max_completion_tokens is not None else 1024)
        )
        pad_token_id, eos_token_id = _resolve_token_ids(self.tokenizer)
        gen_kwargs: Dict[str, Any] = {
            "max_new_tokens": effective_max_tokens,
            "do_sample": req.temperature > 0.0,
            "pad_token_id": pad_token_id,
            "eos_token_id": eos_token_id,
        }
        if req.temperature > 0.0:
            gen_kwargs["temperature"] = req.temperature
            gen_kwargs["top_p"] = req.top_p

        if req.repetition_penalty is not None:
            gen_kwargs["repetition_penalty"] = req.repetition_penalty
        else:
            pos_presence = max(0.0, float(req.presence_penalty or 0.0))
            pos_freq = max(0.0, float(req.frequency_penalty or 0.0))
            if pos_presence > 0.0 or pos_freq > 0.0:
                gen_kwargs["repetition_penalty"] = round(
                    min(2.0, 1.0 + 0.1 * (pos_presence + pos_freq)),
                    4,
                )
            elif not _has_chat_template(self.tokenizer):
                # Base models without a template (BİLGE 9B base) default to 1.1, which
                # suppresses <|im_end|> and makes answers run on.
                gen_kwargs["repetition_penalty"] = 1.0

        stop_sequences = _normalize_stop_sequences(req.stop)
        if (
            stop_sequences
            and StoppingCriteriaList is not None
            and StoppingCriteria is not object
            and hasattr(self.tokenizer, "decode")
        ):
            gen_kwargs["stopping_criteria"] = StoppingCriteriaList(
                [_StopSequencesCriteria(self.tokenizer, prompt_tokens, stop_sequences)]
            )

        return gen_kwargs, effective_max_tokens, stop_sequences

    @staticmethod
    def _apply_seed(seed: Optional[int]) -> None:
        if seed is None:
            return
        if hasattr(torch, "manual_seed"):
            torch.manual_seed(int(seed))
        if torch.cuda.is_available() and hasattr(torch.cuda, "manual_seed_all"):
            torch.cuda.manual_seed_all(int(seed))

    def generate(self, req: ChatCompletionRequest) -> Dict[str, Any]:
        if not self.loaded:
            self.load()
        inputs, prompt_tokens = self._prepare_inputs(
            req.messages,
            tools=req.tools,
            tool_choice=req.tool_choice,
        )
        gen_kwargs, effective_max_tokens, stop_sequences = self._build_gen_kwargs(req, prompt_tokens)

        try:
            with self._lock:
                self._apply_seed(req.seed)
                with torch.inference_mode():
                    output_ids = self.model.generate(**inputs, **gen_kwargs)
        except Exception:
            if torch.cuda.is_available():
                torch.cuda.empty_cache()
            raise

        new_tokens = output_ids[0][prompt_tokens:]
        raw_text = self.tokenizer.decode(new_tokens, skip_special_tokens=True)
        text, hit_stop = _apply_stop_sequences(raw_text, stop_sequences)
        reasoning_text, text = _split_thinking_blocks(
            text,
            prompt_opened_thinking=_prompt_opens_thinking(self.tokenizer, inputs["input_ids"]),
        )
        completion_tokens = int(new_tokens.shape[-1])

        tools_active = bool(req.tools) and not _is_tool_choice_none(req.tool_choice)
        tool_calls: List[Dict[str, Any]] = []
        if tools_active:
            text, tool_calls = _parse_tool_calls(text, req.tools)

        if tool_calls:
            message: Dict[str, Any] = {
                "role": "assistant",
                "content": text or None,
                "tool_calls": tool_calls,
            }
            if reasoning_text:
                message["reasoning_content"] = reasoning_text
            finish_reason = "tool_calls"
        else:
            message = {"role": "assistant", "content": text}
            if reasoning_text:
                message["reasoning_content"] = reasoning_text
            finish_reason = (
                "stop"
                if hit_stop
                else ("length" if completion_tokens >= effective_max_tokens else "stop")
            )

        return {
            "id": f"chatcmpl-{uuid.uuid4().hex[:24]}",
            "object": "chat.completion",
            "created": int(time.time()),
            "model": req.model or self.model_repo,
            "choices": [
                {
                    "index": 0,
                    "message": message,
                    "finish_reason": finish_reason,
                }
            ],
            "usage": {
                "prompt_tokens": prompt_tokens,
                "completion_tokens": completion_tokens,
                "total_tokens": prompt_tokens + completion_tokens,
            },
        }

    def stream_generate(
        self,
        req: ChatCompletionRequest,
        precomputed_inputs: Optional[Tuple[Dict[str, Any], int]] = None,
    ) -> Generator[str, None, None]:
        if not self.loaded:
            self.load()
        if precomputed_inputs is not None:
            inputs, prompt_tokens = precomputed_inputs
        else:
            inputs, prompt_tokens = self._prepare_inputs(
                req.messages,
                tools=req.tools,
                tool_choice=req.tool_choice,
            )
        streamer = TextIteratorStreamer(
            self.tokenizer,
            skip_prompt=True,
            skip_special_tokens=True,
        )
        base_gen_kwargs, effective_max_tokens, stop_sequences = self._build_gen_kwargs(
            req, prompt_tokens
        )
        gen_kwargs: Dict[str, Any] = {
            **inputs,
            **base_gen_kwargs,
            "streamer": streamer,
        }

        completion_id = f"chatcmpl-{uuid.uuid4().hex[:24]}"
        created = int(time.time())
        model_name = req.model or self.model_repo

        worker_exc: Optional[BaseException] = None
        generated_tokens: Optional[int] = None
        exc_lock = threading.Lock()

        def _worker() -> None:
            nonlocal worker_exc, generated_tokens
            try:
                with self._lock:
                    self._apply_seed(req.seed)
                    with torch.inference_mode():
                        out_ids = self.model.generate(**gen_kwargs)
                        if out_ids is not None and hasattr(out_ids, "shape"):
                            try:
                                generated_tokens = int(out_ids[0][prompt_tokens:].shape[-1])
                            except Exception:
                                generated_tokens = None
            except BaseException as exc:
                logger.exception("Streaming generation failed")
                with exc_lock:
                    worker_exc = exc
            finally:
                try:
                    streamer.end()
                except Exception:
                    pass

        thread = threading.Thread(target=_worker, daemon=True)
        thread.start()

        role_chunk = {
            "id": completion_id,
            "object": "chat.completion.chunk",
            "created": created,
            "model": model_name,
            "choices": [{"index": 0, "delta": {"role": "assistant"}, "finish_reason": None}],
        }
        yield f"data: {json.dumps(role_chunk, ensure_ascii=False)}\n\n"

        tools_active = bool(req.tools) and not _is_tool_choice_none(req.tool_choice)
        max_stop_len = max((len(s) for s in stop_sequences), default=0)
        pending = ""
        stop_hit = False
        emitted_chunks = 0
        in_tool_call = False
        tool_buf = ""
        tool_call_index = 0
        emitted_tool_calls = 0
        emitted_reasoning_chunks = 0

        def _make_content_chunk(content_text: str) -> str:
            chunk = {
                "id": completion_id,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model_name,
                "choices": [
                    {"index": 0, "delta": {"content": content_text}, "finish_reason": None}
                ],
            }
            return f"data: {json.dumps(chunk, ensure_ascii=False)}\n\n"

        def _make_reasoning_chunk(reasoning_text: str) -> str:
            chunk = {
                "id": completion_id,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model_name,
                "choices": [
                    {
                        "index": 0,
                        "delta": {"reasoning_content": reasoning_text},
                        "finish_reason": None,
                    }
                ],
            }
            return f"data: {json.dumps(chunk, ensure_ascii=False)}\n\n"

        # The prompt ended with an open <think>: until </think> arrives the stream is
        # reasoning, not the answer. It goes out as `reasoning_content` deltas, so a stream
        # cut mid-reasoning never shows up as message content.
        reasoning_open = _prompt_opens_thinking(self.tokenizer, inputs.get("input_ids"))
        reasoning_buf = ""

        def _make_tool_call_chunk(tc_idx: int, tc: Dict[str, Any]) -> str:
            chunk = {
                "id": completion_id,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model_name,
                "choices": [
                    {
                        "index": 0,
                        "delta": {
                            "tool_calls": [
                                {
                                    "index": tc_idx,
                                    "id": tc["id"],
                                    "type": "function",
                                    "function": tc["function"],
                                }
                            ]
                        },
                        "finish_reason": None,
                    }
                ],
            }
            return f"data: {json.dumps(chunk, ensure_ascii=False)}\n\n"

        for token_text in streamer:
            if not token_text:
                continue
            if reasoning_open:
                reasoning_buf += token_text
                close_idx = reasoning_buf.find(_THINK_CLOSE)
                if close_idx == -1:
                    hold = _tag_tail_holdback(reasoning_buf, _THINK_CLOSE)
                    ready = reasoning_buf[: len(reasoning_buf) - hold]
                    reasoning_buf = reasoning_buf[len(ready) :]
                    if ready:
                        emitted_reasoning_chunks += 1
                        yield _make_reasoning_chunk(ready)
                    continue
                if reasoning_buf[:close_idx]:
                    emitted_reasoning_chunks += 1
                    yield _make_reasoning_chunk(reasoning_buf[:close_idx])
                token_text = reasoning_buf[close_idx + len(_THINK_CLOSE) :].lstrip("\r\n ")
                reasoning_open = False
                reasoning_buf = ""
                if not token_text:
                    continue
            pending += token_text

            if tools_active:
                while pending:
                    if not in_tool_call:
                        open_idx = pending.find(_TOOL_CALL_OPEN)
                        if stop_sequences:
                            scan_slice = pending[:open_idx] if open_idx != -1 else pending
                            truncated, matched = _apply_stop_sequences(scan_slice, stop_sequences)
                            if matched:
                                pending = truncated
                                stop_hit = True
                                if pending:
                                    emitted_chunks += 1
                                    yield _make_content_chunk(pending)
                                    pending = ""
                                break

                        if open_idx != -1:
                            before = pending[:open_idx]
                            if before:
                                emitted_chunks += 1
                                yield _make_content_chunk(before)
                            pending = pending[open_idx + len(_TOOL_CALL_OPEN) :]
                            in_tool_call = True
                            tool_buf = ""
                            continue

                        if (
                            emitted_chunks == 0
                            and emitted_tool_calls == 0
                            and len(pending) <= 16384
                        ):
                            stripped_left = pending.lstrip()
                            if not stripped_left or stripped_left.startswith("{"):
                                break

                        tag_hold = _tag_tail_holdback(pending, _TOOL_CALL_OPEN)
                        stop_hold = (max_stop_len - 1) if max_stop_len > 1 else 0
                        holdback = max(tag_hold, stop_hold)
                        if len(pending) > holdback:
                            flush_len = len(pending) - holdback
                            to_emit = pending[:flush_len]
                            pending = pending[flush_len:]
                            if to_emit:
                                emitted_chunks += 1
                                yield _make_content_chunk(to_emit)
                        break
                    else:
                        close_idx = pending.find(_TOOL_CALL_CLOSE)
                        if close_idx != -1:
                            tool_buf += pending[:close_idx]
                            pending = pending[close_idx + len(_TOOL_CALL_CLOSE) :]
                            in_tool_call = False
                            _, parsed_tcs = _parse_tool_calls(
                                f"{_TOOL_CALL_OPEN}{tool_buf}{_TOOL_CALL_CLOSE}",
                                req.tools,
                            )
                            if parsed_tcs:
                                for tc in parsed_tcs:
                                    emitted_chunks += 1
                                    emitted_tool_calls += 1
                                    yield _make_tool_call_chunk(tool_call_index, tc)
                                    tool_call_index += 1
                            else:
                                emitted_chunks += 1
                                yield _make_content_chunk(
                                    f"{_TOOL_CALL_OPEN}{tool_buf}{_TOOL_CALL_CLOSE}"
                                )
                            tool_buf = ""
                            continue

                        close_hold = len(_TOOL_CALL_CLOSE) - 1
                        if len(pending) > close_hold:
                            move_len = len(pending) - close_hold
                            tool_buf += pending[:move_len]
                            pending = pending[move_len:]
                        break

                if stop_hit:
                    break
                continue

            if stop_sequences:
                truncated, matched = _apply_stop_sequences(pending, stop_sequences)
                if matched:
                    if truncated:
                        emitted_chunks += 1
                        yield _make_content_chunk(truncated)
                    pending = ""
                    stop_hit = True
                    break

                if max_stop_len > 1 and len(pending) > max_stop_len - 1:
                    flush_len = len(pending) - (max_stop_len - 1)
                    to_emit = pending[:flush_len]
                    pending = pending[flush_len:]
                    if to_emit:
                        emitted_chunks += 1
                        yield _make_content_chunk(to_emit)
                elif max_stop_len <= 1 and pending:
                    emitted_chunks += 1
                    yield _make_content_chunk(pending)
                    pending = ""
            else:
                emitted_chunks += 1
                yield _make_content_chunk(pending)
                pending = ""

        if reasoning_open and reasoning_buf:
            # A held-back partial "</think>" at the very end is still reasoning.
            emitted_reasoning_chunks += 1
            yield _make_reasoning_chunk(reasoning_buf)
            reasoning_buf = ""

        if tools_active:
            if in_tool_call:
                emitted_chunks += 1
                yield _make_content_chunk(f"{_TOOL_CALL_OPEN}{tool_buf}{pending}")
                pending = ""
                tool_buf = ""
            elif not stop_hit and pending:
                if emitted_tool_calls == 0 and emitted_chunks == 0:
                    cleaned_tail, parsed_tcs = _parse_tool_calls(pending, req.tools)
                    if parsed_tcs:
                        if cleaned_tail:
                            emitted_chunks += 1
                            yield _make_content_chunk(cleaned_tail)
                        for tc in parsed_tcs:
                            emitted_chunks += 1
                            emitted_tool_calls += 1
                            yield _make_tool_call_chunk(tool_call_index, tc)
                            tool_call_index += 1
                    else:
                        emitted_chunks += 1
                        yield _make_content_chunk(pending)
                else:
                    emitted_chunks += 1
                    yield _make_content_chunk(pending)
                pending = ""
        elif not stop_hit and pending:
            emitted_chunks += 1
            yield _make_content_chunk(pending)

        thread.join(timeout=2.0)
        with exc_lock:
            err = worker_exc
        if err is not None:
            if torch.cuda.is_available():
                torch.cuda.empty_cache()
            err_chunk = {
                "id": completion_id,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model_name,
                "error": {"message": str(err), "type": "server_error"},
                "choices": [{"index": 0, "delta": {}, "finish_reason": "error"}],
            }
            yield f"data: {json.dumps(err_chunk, ensure_ascii=False)}\n\n"
            yield "data: [DONE]\n\n"
            return

        finish_reason = (
            "tool_calls"
            if emitted_tool_calls > 0
            else (
                "stop"
                if stop_hit
                else (
                    "length"
                    if generated_tokens is not None and generated_tokens >= effective_max_tokens
                    else "stop"
                )
            )
        )
        final_chunk = {
            "id": completion_id,
            "object": "chat.completion.chunk",
            "created": created,
            "model": model_name,
            "choices": [{"index": 0, "delta": {}, "finish_reason": finish_reason}],
        }
        yield f"data: {json.dumps(final_chunk, ensure_ascii=False)}\n\n"

        if isinstance(req.stream_options, dict) and req.stream_options.get("include_usage"):
            comp_tokens = (
                generated_tokens
                if generated_tokens is not None
                else max(1, emitted_chunks + emitted_reasoning_chunks)
            )
            usage_chunk = {
                "id": completion_id,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model_name,
                "choices": [],
                "usage": {
                    "prompt_tokens": prompt_tokens,
                    "completion_tokens": comp_tokens,
                    "total_tokens": prompt_tokens + comp_tokens,
                },
            }
            yield f"data: {json.dumps(usage_chunk, ensure_ascii=False)}\n\n"

        yield "data: [DONE]\n\n"


runtime: Optional[ModelRuntime] = None

app = FastAPI(title="Colab Dashboard — Multimodal Chat/Vision Worker", version="1.0.0")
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


@app.post("/v1/chat/completions")
def chat_completions(req: ChatCompletionRequest) -> Any:
    assert runtime is not None
    not_ready = _ensure_ready_response(runtime)
    if not_ready is not None:
        return not_ready
    try:
        if req.stream:
            prepared = runtime._prepare_inputs(
                req.messages,
                tools=req.tools,
                tool_choice=req.tool_choice,
            )
            return StreamingResponse(
                runtime.stream_generate(req, precomputed_inputs=prepared),
                media_type="text/event-stream",
                headers={"Cache-Control": "no-cache", "X-Accel-Buffering": "no"},
            )
        return runtime.generate(req)
    except ValueError as exc:
        return _error_json(400, str(exc), "invalid_request_error")
    except Exception as exc:
        logger.exception("Inference error")
        return _error_json(500, str(exc), "server_error")


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="OpenAI-compatible Multimodal Chat/Vision Colab worker")
    parser.add_argument(
        "--model",
        default=os.environ.get("MODEL_REPO", "Qwen/Qwen3.8-27B"),
    )
    parser.add_argument("--quantize", default=os.environ.get("QUANTIZE", "auto"))
    parser.add_argument("--cache-dir", default=os.environ.get("HF_HOME", ""))
    parser.add_argument("--host", default=os.environ.get("HOST", "127.0.0.1"))
    parser.add_argument("--port", type=int, default=int(os.environ.get("PORT", "8001")))
    parser.add_argument("--lazy", action="store_true", help="Defer model load until first request")
    return parser.parse_args()


def main() -> None:
    global runtime
    args = parse_args()
    if args.cache_dir:
        configure_cache_dirs(args.cache_dir)
        logger.info("Using HF_HOME cache directory: %s", args.cache_dir)

    runtime = ModelRuntime(
        model_repo=args.model,
        quantize=args.quantize,
        cache_dir=args.cache_dir or None,
    )
    if not args.lazy:
        runtime.start_background_load()

    uvicorn.run(app, host=args.host, port=args.port, log_level="info")


if __name__ == "__main__":
    main()
