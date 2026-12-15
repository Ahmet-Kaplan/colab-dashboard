"""Tests for safe custom Hugging Face & Google Drive model validation and worker loading."""

from __future__ import annotations

import fnmatch
import json
import os
import sys
import types
from pathlib import Path
from unittest.mock import MagicMock, patch

import numpy as np
import pytest

WORKERS_DIR = Path(__file__).resolve().parent.parent
if str(WORKERS_DIR) not in sys.path:
    sys.path.insert(0, str(WORKERS_DIR))

import cache_staging  # noqa: E402


# ---------- Path resolution & format/safety validation ----------


def test_resolve_safe_drive_model_path_accepts_valid_and_rejects_escapes(tmp_path: Path) -> None:
    drive_root = tmp_path / "MyDrive"
    model_dir = drive_root / "models" / "my-qwen"
    model_dir.mkdir(parents=True)
    outside = tmp_path / "outside"
    outside.mkdir()
    escape_link = drive_root / "escape"
    escape_link.symlink_to(outside)

    assert cache_staging.resolve_safe_drive_model_path("drive:models/my-qwen", str(drive_root)) == str(
        model_dir.resolve()
    )
    assert cache_staging.resolve_safe_drive_model_path(
        "/content/drive/MyDrive/models/my-qwen", str(drive_root)
    ) == str(model_dir.resolve())

    with pytest.raises(ValueError, match="Invalid Google Drive model path segment"):
        cache_staging.resolve_safe_drive_model_path("drive:models/../outside", str(drive_root))

    with pytest.raises(ValueError, match="must stay inside"):
        cache_staging.resolve_safe_drive_model_path("/etc/passwd", str(drive_root))

    with pytest.raises(ValueError, match="escapes the Google Drive root"):
        cache_staging.resolve_safe_drive_model_path("drive:escape", str(drive_root))

    with pytest.raises(FileNotFoundError, match="not mounted"):
        cache_staging.resolve_safe_drive_model_path("drive:models/my-qwen", str(tmp_path / "missing"))


def test_validate_safe_model_path_chat_image_tts_formats_and_blocks_unsafe(tmp_path: Path) -> None:
    # 1. Valid Chat Transformers safetensors
    chat_dir = tmp_path / "chat_ok"
    chat_dir.mkdir()
    (chat_dir / "config.json").write_text(json.dumps({"model_type": "qwen2"}), encoding="utf-8")
    (chat_dir / "model.safetensors").write_bytes(b"safe")
    fmt, resolved = cache_staging.validate_safe_model_path(str(chat_dir), "qwen_vl")
    assert fmt == "transformers_safetensors"
    assert resolved == str(chat_dir)

    # 2. Chat with arbitrary Python code -> blocked
    chat_py = tmp_path / "chat_py"
    chat_py.mkdir()
    (chat_py / "config.json").write_text(json.dumps({"model_type": "qwen2"}), encoding="utf-8")
    (chat_py / "model.safetensors").write_bytes(b"safe")
    (chat_py / "modeling_evil.py").write_text("import os\n", encoding="utf-8")
    with pytest.raises(ValueError, match="Arbitrary code file"):
        cache_staging.validate_safe_model_path(str(chat_py), "qwen_vl")

    # 3. Chat with auto_map in config.json -> blocked
    chat_automap = tmp_path / "chat_automap"
    chat_automap.mkdir()
    (chat_automap / "config.json").write_text(
        json.dumps({"model_type": "qwen2", "auto_map": {"AutoModel": "evil.Model"}}),
        encoding="utf-8",
    )
    (chat_automap / "model.safetensors").write_bytes(b"safe")
    with pytest.raises(ValueError, match="auto_map"):
        cache_staging.validate_safe_model_path(str(chat_automap), "qwen_vl")

    # 4. Chat with unsafe pickle weights on Drive -> blocked
    chat_pickle = tmp_path / "chat_pickle"
    chat_pickle.mkdir()
    (chat_pickle / "config.json").write_text(json.dumps({"model_type": "qwen2"}), encoding="utf-8")
    (chat_pickle / "pytorch_model.bin").write_bytes(b"pickle")
    (chat_pickle / "model.safetensors").write_bytes(b"safe")
    with pytest.raises(ValueError, match="Unsafe pickle weight"):
        cache_staging.validate_safe_model_path(str(chat_pickle), "qwen_vl", strict_no_unsafe_weights=True)

    # 5. Valid Image Diffusers safetensors (nested weights)
    flux_dir = tmp_path / "flux_ok"
    (flux_dir / "transformer").mkdir(parents=True)
    (flux_dir / "model_index.json").write_text(
        json.dumps({"_class_name": "FluxPipeline", "transformer": ["diffusers", "FluxTransformer2DModel"]}),
        encoding="utf-8",
    )
    (flux_dir / "transformer" / "diffusion_pytorch_model.safetensors").write_bytes(b"safe")
    fmt, resolved = cache_staging.validate_safe_model_path(str(flux_dir), "flux")
    assert fmt == "diffusers_safetensors"
    assert resolved == str(flux_dir)

    # 6. Image with custom_pipeline -> blocked
    flux_custom = tmp_path / "flux_custom"
    flux_custom.mkdir()
    (flux_custom / "model_index.json").write_text(
        json.dumps({"custom_pipeline": "evil_pipeline"}),
        encoding="utf-8",
    )
    (flux_custom / "model.safetensors").write_bytes(b"safe")
    with pytest.raises(ValueError, match="Custom Diffusers Python pipelines"):
        cache_staging.validate_safe_model_path(str(flux_custom), "flux")

    # 7. Valid TTS Piper ONNX single file & directory
    tts_dir = tmp_path / "tts_piper"
    tts_dir.mkdir()
    onnx_file = tts_dir / "tr_TR-custom.onnx"
    onnx_file.write_bytes(b"onnx")
    (tts_dir / "tr_TR-custom.onnx.json").write_text("{}", encoding="utf-8")
    fmt, resolved = cache_staging.validate_safe_model_path(str(onnx_file), "tts_tr")
    assert fmt == "piper_onnx"
    assert resolved == str(onnx_file)
    fmt2, resolved2 = cache_staging.validate_safe_model_path(str(tts_dir), "tts_tr")
    assert fmt2 == "piper_onnx"
    assert resolved2 == str(onnx_file)

    # 8. Piper ONNX missing .onnx.json -> blocked
    orphan_onnx = tmp_path / "orphan.onnx"
    orphan_onnx.write_bytes(b"onnx")
    with pytest.raises(ValueError, match="matching config file"):
        cache_staging.validate_safe_model_path(str(orphan_onnx), "tts_tr")

    # 9. Valid TTS VITS safetensors
    vits_dir = tmp_path / "tts_vits"
    vits_dir.mkdir()
    (vits_dir / "config.json").write_text(json.dumps({"model_type": "vits"}), encoding="utf-8")
    (vits_dir / "model.safetensors").write_bytes(b"safe")
    fmt, resolved = cache_staging.validate_safe_model_path(str(vits_dir), "tts_tr")
    assert fmt == "vits_safetensors"
    assert resolved == str(vits_dir)

    # 10. Blender never allowed
    with pytest.raises(ValueError, match="not supported"):
        cache_staging.validate_safe_model_path(str(chat_dir), "blender")


# ---------- Worker loading tests (Chat, Image, TTS) ----------


def test_qwen_worker_loads_drive_model_safely_and_preserves_drive_on_error(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import qwen_vl_server

    drive_root = tmp_path / "MyDrive"
    model_dir = drive_root / "models" / "my-chat"
    model_dir.mkdir(parents=True)
    (model_dir / "config.json").write_text(json.dumps({"model_type": "llama"}), encoding="utf-8")
    (model_dir / "model.safetensors").write_bytes(b"safe")

    monkeypatch.setenv("COLAB_DRIVE_ROOT", str(drive_root))
    monkeypatch.setenv("MODEL_SOURCE", "google_drive")
    monkeypatch.setenv("MODEL_DRIVE_PATH", "/content/drive/MyDrive/models/my-chat")
    monkeypatch.setenv("MODEL_IS_CUSTOM", "1")

    fake_cfg = types.SimpleNamespace(model_type="llama", vision_config=None)
    fake_model = MagicMock()
    snap_mock = MagicMock(side_effect=AssertionError("snapshot_download must not run for Drive models"))
    auto_cfg_mock = MagicMock(return_value=fake_cfg)
    auto_tok_mock = MagicMock(return_value=MagicMock())
    auto_lm_mock = MagicMock(return_value=fake_model)

    with (
        patch.object(qwen_vl_server, "snapshot_download", snap_mock),
        patch.object(qwen_vl_server.AutoConfig, "from_pretrained", auto_cfg_mock),
        patch.object(qwen_vl_server.AutoTokenizer, "from_pretrained", auto_tok_mock),
        patch.object(qwen_vl_server.AutoModelForCausalLM, "from_pretrained", auto_lm_mock),
    ):
        rt = qwen_vl_server.ModelRuntime(model_repo="drive:models/my-chat", quantize="none")
        rt.load()

    assert rt.loaded is True
    assert snap_mock.call_count == 0
    assert auto_cfg_mock.call_args.kwargs["trust_remote_code"] is False
    assert auto_cfg_mock.call_args.kwargs["local_files_only"] is True
    assert auto_tok_mock.call_args.kwargs["trust_remote_code"] is False
    assert auto_lm_mock.call_args.kwargs["trust_remote_code"] is False
    assert auto_lm_mock.call_args.kwargs["use_safetensors"] is True
    assert auto_lm_mock.call_args.kwargs["local_files_only"] is True

    # Corrupted safetensors error on Drive must NOT delete user's Drive directory.
    corrupt_lm = MagicMock(side_effect=RuntimeError("SafetensorError: unexpected EOF"))
    with (
        patch.object(qwen_vl_server, "snapshot_download", snap_mock),
        patch.object(qwen_vl_server.AutoConfig, "from_pretrained", auto_cfg_mock),
        patch.object(qwen_vl_server.AutoTokenizer, "from_pretrained", auto_tok_mock),
        patch.object(qwen_vl_server.AutoModelForCausalLM, "from_pretrained", corrupt_lm),
    ):
        rt2 = qwen_vl_server.ModelRuntime(model_repo="drive:models/my-chat", quantize="none")
        with pytest.raises(RuntimeError, match="SafetensorError"):
            rt2.load()
    assert model_dir.is_dir()
    assert (model_dir / "model.safetensors").is_file()


def test_qwen_worker_custom_hf_enforces_safetensors_and_no_remote_code(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import qwen_vl_server

    hf_dir = tmp_path / "hf_snap"
    hf_dir.mkdir()
    (hf_dir / "config.json").write_text(json.dumps({"model_type": "llama"}), encoding="utf-8")
    (hf_dir / "model.safetensors").write_bytes(b"safe")

    monkeypatch.setenv("MODEL_SOURCE", "hugging_face")
    monkeypatch.delenv("MODEL_DRIVE_PATH", raising=False)
    monkeypatch.setenv("MODEL_IS_CUSTOM", "1")

    fake_cfg = types.SimpleNamespace(model_type="llama", vision_config=None)
    snap_mock = MagicMock(return_value=str(hf_dir))
    auto_cfg_mock = MagicMock(return_value=fake_cfg)
    auto_tok_mock = MagicMock(return_value=MagicMock())
    auto_lm_mock = MagicMock(return_value=MagicMock())

    with (
        patch.object(qwen_vl_server, "snapshot_download", snap_mock),
        patch.object(qwen_vl_server.AutoConfig, "from_pretrained", auto_cfg_mock),
        patch.object(qwen_vl_server.AutoTokenizer, "from_pretrained", auto_tok_mock),
        patch.object(qwen_vl_server.AutoModelForCausalLM, "from_pretrained", auto_lm_mock),
    ):
        rt = qwen_vl_server.ModelRuntime(model_repo="org/custom-chat", quantize="none")
        rt.load()

    assert rt.loaded is True
    allow = snap_mock.call_args.kwargs.get("allow_patterns") or []
    ignore = snap_mock.call_args.kwargs.get("ignore_patterns") or []
    assert "*.safetensors" in allow
    assert "*.json" in allow
    assert "*.jinja" in allow
    assert not any(fnmatch.fnmatch("encoding/encoding.py", p) for p in allow)
    assert not any(fnmatch.fnmatch("inference/run.sh", p) for p in allow)
    assert not any(fnmatch.fnmatch("pytorch_model.bin", p) for p in allow)
    assert "*.py" in ignore
    assert "*.sh" in ignore
    assert "*.bin" in ignore
    assert "*.pkl" in ignore
    assert auto_cfg_mock.call_args.kwargs["trust_remote_code"] is False
    assert auto_lm_mock.call_args.kwargs["trust_remote_code"] is False
    assert auto_lm_mock.call_args.kwargs["use_safetensors"] is True


def test_flux_worker_loads_drive_diffusers_safely(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import flux_server

    drive_root = tmp_path / "MyDrive"
    model_dir = drive_root / "models" / "my-flux"
    (model_dir / "transformer").mkdir(parents=True)
    (model_dir / "model_index.json").write_text(
        json.dumps({"_class_name": "FluxPipeline"}), encoding="utf-8"
    )
    (model_dir / "transformer" / "model.safetensors").write_bytes(b"safe")

    monkeypatch.setenv("COLAB_DRIVE_ROOT", str(drive_root))
    monkeypatch.setenv("MODEL_SOURCE", "google_drive")
    monkeypatch.setenv("MODEL_DRIVE_PATH", "/content/drive/MyDrive/models/my-flux")
    monkeypatch.setenv("MODEL_IS_CUSTOM", "1")

    fake_pipe = MagicMock()
    snap_mock = MagicMock(side_effect=AssertionError("snapshot_download must not run for Drive models"))
    fake_cls = MagicMock()
    fake_cls.from_pretrained.return_value = fake_pipe

    with (
        patch.object(flux_server, "snapshot_download", snap_mock),
        patch.object(flux_server, "DiffusionPipeline", fake_cls),
        patch.object(flux_server, "FluxPipeline", fake_cls),
        patch.object(flux_server.FluxRuntime, "_select_offload_strategy", return_value="cpu"),
    ):
        rt = flux_server.FluxRuntime(model_repo="drive:models/my-flux", quantize="none")
        rt.load()

    assert rt.loaded is True
    assert snap_mock.call_count == 0
    kwargs = fake_cls.from_pretrained.call_args.kwargs
    assert kwargs["use_safetensors"] is True
    assert kwargs["trust_remote_code"] is False
    assert kwargs["local_files_only"] is True
    assert "custom_pipeline" not in kwargs


def test_tts_worker_loads_drive_piper_onnx_and_vits_safetensors(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import tts_turkish_server

    drive_root = tmp_path / "MyDrive"
    voices_dir = drive_root / "voices"
    voices_dir.mkdir(parents=True)
    onnx_path = voices_dir / "tr_TR-custom.onnx"
    onnx_path.write_bytes(b"onnx")
    (voices_dir / "tr_TR-custom.onnx.json").write_text("{}", encoding="utf-8")

    monkeypatch.setenv("COLAB_DRIVE_ROOT", str(drive_root))
    monkeypatch.setenv("MODEL_SOURCE", "google_drive")
    monkeypatch.setenv("MODEL_DRIVE_PATH", "/content/drive/MyDrive/voices/tr_TR-custom.onnx")
    monkeypatch.setenv("MODEL_IS_CUSTOM", "1")
    monkeypatch.setenv("MODEL_ID", "custom-tts-tr-voice")

    assert tts_turkish_server.resolve_engine("custom-tts-tr-voice", "drive:voices/tr_TR-custom.onnx") == "custom_model"

    class FakePiperVoice:
        loaded_path: str = ""

        @classmethod
        def load(cls, path: str) -> "FakePiperVoice":
            inst = cls()
            inst.loaded_path = path
            return inst

        def synthesize_wav(self, text: str, wf: object) -> None:
            wf.setnchannels(1)  # type: ignore[attr-defined]
            wf.setsampwidth(2)  # type: ignore[attr-defined]
            wf.setframerate(22050)  # type: ignore[attr-defined]
            wf.writeframes(b"\x00\x00" * 16)  # type: ignore[attr-defined]

    fake_piper_mod = types.ModuleType("piper")
    fake_piper_mod.PiperVoice = FakePiperVoice  # type: ignore[attr-defined]

    with (
        patch.dict(sys.modules, {"piper": fake_piper_mod}),
        patch.object(tts_turkish_server, "_ensure_engine_package", lambda _eng: None),
    ):
        mgr = tts_turkish_server.TurkishTTSManager(default_model="drive:voices/tr_TR-custom.onnx")
        mgr.preload_default()
        assert mgr.loaded is True
        assert mgr.custom_format == "piper_onnx"
        assert mgr.engine_obj.loaded_path == str(onnx_path.resolve())
        wav_bytes, content_type = mgr.synthesize(
            tts_turkish_server.SpeechRequest(input="Merhaba", model="custom-tts-tr-voice")
        )
        assert content_type == "audio/wav"
        assert wav_bytes[:4] == b"RIFF"

    # VITS safetensors from Drive
    vits_dir = drive_root / "models" / "my-vits"
    vits_dir.mkdir(parents=True)
    (vits_dir / "config.json").write_text(json.dumps({"model_type": "vits"}), encoding="utf-8")
    (vits_dir / "model.safetensors").write_bytes(b"safe")

    monkeypatch.setenv("MODEL_DRIVE_PATH", "/content/drive/MyDrive/models/my-vits")
    monkeypatch.setenv("MODEL_ID", "custom-tts-vits")

    class FakeTensor:
        def detach(self) -> "FakeTensor":
            return self

        def cpu(self) -> "FakeTensor":
            return self

        def numpy(self) -> np.ndarray:
            return np.zeros((16,), dtype=np.float32)

    class FakeInputs(dict):
        def to(self, _dev: str) -> "FakeInputs":
            return self

    class FakeVitsModel:
        config = types.SimpleNamespace(sampling_rate=16000)

        def to(self, _dev: str) -> "FakeVitsModel":
            return self

        def eval(self) -> None:
            pass

        def __call__(self, **_kwargs: object) -> object:
            return types.SimpleNamespace(waveform=[FakeTensor()])

    fake_vits_from = MagicMock(return_value=FakeVitsModel())
    fake_tok_from = MagicMock(return_value=lambda _txt, return_tensors="pt": FakeInputs())
    fake_transformers = types.ModuleType("transformers")
    fake_transformers.AutoTokenizer = types.SimpleNamespace(from_pretrained=fake_tok_from)  # type: ignore[attr-defined]
    fake_transformers.VitsModel = types.SimpleNamespace(from_pretrained=fake_vits_from)  # type: ignore[attr-defined]

    with patch.dict(sys.modules, {"transformers": fake_transformers}):
        mgr2 = tts_turkish_server.TurkishTTSManager(default_model="drive:models/my-vits")
        mgr2.preload_default()
        assert mgr2.loaded is True
        assert mgr2.custom_format == "vits_safetensors"
        assert fake_vits_from.call_args.kwargs["use_safetensors"] is True
        assert fake_vits_from.call_args.kwargs["trust_remote_code"] is False
        assert fake_vits_from.call_args.kwargs["local_files_only"] is True
        assert fake_tok_from.call_args.kwargs["trust_remote_code"] is False
        wav2, ct2 = mgr2.synthesize(
            tts_turkish_server.SpeechRequest(input="Merhaba", model="custom-tts-vits")
        )
        assert ct2 == "audio/wav"
        assert wav2[:4] == b"RIFF"


def test_custom_hf_positive_allowlists_exclude_helper_scripts_and_unsafe_weights(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import flux_server
    import tts_turkish_server

    qwen_allow = cache_staging.custom_hf_allow_patterns("qwen_vl")
    for safe_path in (
        "config.json",
        "model-00001-of-00100.safetensors",
        "model.safetensors.index.json",
        "tokenizer.json",
        "chat_template.jinja",
        "merges.txt",
        "tokenizer.model",
    ):
        assert any(fnmatch.fnmatch(safe_path, pat) for pat in qwen_allow), f"expected safe {safe_path}"

    for blocked_path in (
        "encoding/encoding.py",
        "inference/run.sh",
        "modeling_custom.py",
        "pytorch_model.bin",
        "weights.pt",
        "checkpoint.ckpt",
        "data.pkl",
        "native.so",
        "model.gguf",
    ):
        assert not any(fnmatch.fnmatch(blocked_path, pat) for pat in qwen_allow), (
            f"must not allow {blocked_path}"
        )

    tts_allow = cache_staging.custom_hf_allow_patterns("tts_tr")
    assert any(fnmatch.fnmatch("voices/tr_TR-custom.onnx", pat) for pat in tts_allow)
    assert any(fnmatch.fnmatch("voices/tr_TR-custom.onnx.json", pat) for pat in tts_allow)
    assert not any(fnmatch.fnmatch("encoding/encoding.py", pat) for pat in tts_allow)
    assert not any(fnmatch.fnmatch("inference/run.sh", pat) for pat in tts_allow)

    with pytest.raises(ValueError, match="not supported"):
        cache_staging.custom_hf_allow_patterns("blender")

    # Drive directory with accompanying encoding/encoding.py or inference/run.sh is STILL blocked.
    drive_dir = tmp_path / "drive_with_scripts"
    (drive_dir / "encoding").mkdir(parents=True)
    (drive_dir / "config.json").write_text(json.dumps({"model_type": "deepseek_v3"}), encoding="utf-8")
    (drive_dir / "model.safetensors").write_bytes(b"safe")
    (drive_dir / "encoding" / "encoding.py").write_text("print('hi')\n", encoding="utf-8")
    with pytest.raises(ValueError, match="Arbitrary code file"):
        cache_staging.validate_safe_model_path(str(drive_dir), "qwen_vl", strict_no_unsafe_weights=True)

    # Flux custom HF passes positive allow_patterns and enforces use_safetensors + trust_remote_code=False.
    flux_hf_dir = tmp_path / "flux_hf"
    (flux_hf_dir / "transformer").mkdir(parents=True)
    (flux_hf_dir / "model_index.json").write_text(
        json.dumps({"_class_name": "FluxPipeline"}), encoding="utf-8"
    )
    (flux_hf_dir / "transformer" / "diffusion_pytorch_model.safetensors").write_bytes(b"safe")

    monkeypatch.setenv("MODEL_SOURCE", "hugging_face")
    monkeypatch.delenv("MODEL_DRIVE_PATH", raising=False)
    monkeypatch.setenv("MODEL_IS_CUSTOM", "1")

    flux_snap = MagicMock(return_value=str(flux_hf_dir))
    fake_cls = MagicMock()
    fake_cls.from_pretrained.return_value = MagicMock()
    with (
        patch.object(flux_server, "snapshot_download", flux_snap),
        patch.object(flux_server, "DiffusionPipeline", fake_cls),
        patch.object(flux_server, "FluxPipeline", fake_cls),
        patch.object(flux_server.FluxRuntime, "_select_offload_strategy", return_value="cpu"),
    ):
        rt = flux_server.FluxRuntime(model_repo="org/custom-flux", quantize="none")
        rt.load()

    flux_allow = flux_snap.call_args.kwargs.get("allow_patterns") or []
    assert "*.safetensors" in flux_allow
    assert "*.json" in flux_allow
    assert not any(fnmatch.fnmatch("inference/run.sh", p) for p in flux_allow)
    assert fake_cls.from_pretrained.call_args.kwargs["use_safetensors"] is True
    assert fake_cls.from_pretrained.call_args.kwargs["trust_remote_code"] is False

    # TTS custom HF passes positive allow_patterns (including *.onnx) and never downloads .py/.sh.
    tts_hf_dir = tmp_path / "tts_hf"
    tts_hf_dir.mkdir()
    (tts_hf_dir / "tr_TR-voice.onnx").write_bytes(b"onnx")
    (tts_hf_dir / "tr_TR-voice.onnx.json").write_text("{}", encoding="utf-8")

    monkeypatch.setenv("MODEL_ID", "custom-tts-hf")
    tts_snap = MagicMock(return_value=str(tts_hf_dir))
    fake_hf_hub = types.ModuleType("huggingface_hub")
    fake_hf_hub.snapshot_download = tts_snap  # type: ignore[attr-defined]
    fake_piper_mod = types.ModuleType("piper")
    fake_piper_mod.PiperVoice = types.SimpleNamespace(load=MagicMock(return_value=MagicMock()))  # type: ignore[attr-defined]

    with (
        patch.dict(sys.modules, {"huggingface_hub": fake_hf_hub, "piper": fake_piper_mod}),
        patch.object(tts_turkish_server, "_ensure_engine_package", lambda _eng: None),
    ):
        mgr = tts_turkish_server.TurkishTTSManager(default_model="org/custom-tts")
        mgr.preload_default()

    tts_dl_allow = tts_snap.call_args.kwargs.get("allow_patterns") or []
    assert "*.onnx" in tts_dl_allow
    assert "*.safetensors" in tts_dl_allow
    assert not any(fnmatch.fnmatch("encoding/encoding.py", p) for p in tts_dl_allow)
