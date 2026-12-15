"""Package shim for kokoro.KModel and kokoro.KPipeline."""

from __future__ import annotations

from _tts_engines_impl import KModel, KPipeline

__all__ = ["KModel", "KPipeline"]
