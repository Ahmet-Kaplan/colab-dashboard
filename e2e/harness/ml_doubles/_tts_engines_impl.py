"""Minimal Chatterbox, F5-TTS, Piper, Kokoro, and Qwen3-TTS doubles for tts_turkish_server.py."""

from __future__ import annotations

import wave
from typing import Any, Iterator, List, Tuple

import numpy as np
import torch
from _common import maybe_load_delay, record_ml_event


class ChatterboxMultilingualTTS:
    def __init__(self) -> None:
        self.sr = 24000

    @classmethod
    def from_pretrained(cls, device: str = "cpu") -> "ChatterboxMultilingualTTS":  # noqa: ARG003
        record_ml_event("chatterbox_from_pretrained")
        maybe_load_delay()
        return cls()

    def generate(self, text: str, **kwargs: Any) -> torch.FakeTensor:  # noqa: ARG002
        t = np.linspace(0, 0.25, 6000, dtype=np.float32)
        return torch.FakeTensor(0.2 * np.sin(2 * np.pi * 440.0 * t))


class F5TTS:
    def __init__(self, **kwargs: Any) -> None:  # noqa: ARG002
        record_ml_event("f5_tts_init")
        maybe_load_delay()

    def infer(self, **kwargs: Any) -> Tuple[np.ndarray, int, None]:  # noqa: ARG002
        record_ml_event("f5_tts_infer")
        t = np.linspace(0, 0.25, 6000, dtype=np.float32)
        return 0.2 * np.sin(2 * np.pi * 520.0 * t), 24000, None


class PiperVoice:
    @classmethod
    def load(cls, onnx_path: str) -> "PiperVoice":  # noqa: ARG003
        record_ml_event("piper_load")
        maybe_load_delay()
        return cls()

    def synthesize(self, text: str, wf: wave.Wave_write) -> None:  # noqa: ARG002
        t = np.linspace(0, 0.2, 4410, dtype=np.float32)
        pcm = (0.2 * np.sin(2 * np.pi * 380.0 * t) * 32767.0).astype(np.int16)
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(22050)
        wf.writeframes(pcm.tobytes())


class KModel:
    def __init__(self, repo_id: str = "hexgrad/Kokoro-82M", **kwargs: Any) -> None:  # noqa: ARG002
        self.repo_id = repo_id
        record_ml_event("kokoro_model_init")
        maybe_load_delay()

    def to(self, device: str) -> "KModel":  # noqa: ARG002
        return self

    def eval(self) -> "KModel":
        return self


class KPipeline:
    def __init__(
        self,
        lang_code: str = "a",
        repo_id: str = "hexgrad/Kokoro-82M",
        model: Any = None,
        **kwargs: Any,  # noqa: ARG002
    ) -> None:
        self.lang_code = lang_code
        self.repo_id = repo_id
        self.model = model
        record_ml_event("kokoro_pipeline_init")

    def __call__(
        self,
        text: str,
        voice: str = "af_heart",  # noqa: ARG002
        speed: float = 1.0,  # noqa: ARG002
        **kwargs: Any,  # noqa: ARG002
    ) -> Iterator[Tuple[str, str, torch.FakeTensor]]:
        record_ml_event("kokoro_generate")
        t = np.linspace(0, 0.25, 6000, dtype=np.float32)
        yield (text, text, torch.FakeTensor(0.2 * np.sin(2 * np.pi * 480.0 * t)))


class Qwen3TTSModel:
    @classmethod
    def from_pretrained(cls, model_path: str, **kwargs: Any) -> "Qwen3TTSModel":  # noqa: ARG003
        record_ml_event("qwen3_tts_from_pretrained")
        maybe_load_delay()
        return cls()

    def generate_custom_voice(
        self,
        text: str,  # noqa: ARG002
        language: str = "English",  # noqa: ARG002
        speaker: str = "Ryan",  # noqa: ARG002
        **kwargs: Any,  # noqa: ARG002
    ) -> Tuple[List[np.ndarray], int]:
        record_ml_event("qwen3_tts_generate")
        t = np.linspace(0, 0.25, 6000, dtype=np.float32)
        return [0.2 * np.sin(2 * np.pi * 460.0 * t)], 24000
