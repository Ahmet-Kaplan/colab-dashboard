import os
import subprocess
import sys

import pytest
from fastapi.testclient import TestClient

import tts_turkish_server as tts


def test_health_and_503_500_contracts():
    mgr = tts.TurkishTTSManager(default_model="coqui-xtts-v2-tr")
    tts.manager = mgr
    client = TestClient(tts.app)

    h1 = client.get("/health")
    assert h1.status_code == 200
    b1 = h1.json()
    assert b1["status"] == "loading"
    assert b1["service"] == "tts_tr"
    assert b1["model"] == "coqui-xtts-v2-tr"
    assert b1["loaded"] is False
    assert b1["stage"] == "starting"

    r503 = client.post("/v1/audio/speech", json={"input": "Merhaba"})
    assert r503.status_code == 503
    assert r503.json() == {
        "error": {"message": "Model still loading...", "type": "service_unavailable"}
    }

    mgr._set_progress("error", None, "boom", error="boom")
    r500 = client.post("/v1/audio/speech", json={"input": "Merhaba"})
    assert r500.status_code == 500
    assert r500.json()["error"]["type"] == "server_error"


def test_voices_endpoint_schema_matches_contract():
    mgr = tts.TurkishTTSManager(default_model="coqui-xtts-v2-tr")
    tts.manager = mgr
    client = TestClient(tts.app)

    resp = client.get("/v1/voices")
    assert resp.status_code == 200
    body = resp.json()
    assert body["model_id"] == "coqui-xtts-v2-tr"
    assert body["default_voice"] == "Claribel Dervla"
    assert isinstance(body["voices"], list)
    assert len(body["voices"]) == len(tts.CATALOG_MODELS)
    for item in body["voices"]:
        assert "model_id" in item
        assert "name" in item
        assert "default_voice" in item
        assert isinstance(item["voices"], list)


def test_xtts_speaker_mapping_accepts_default_tr():
    recorded = {}

    class FakeXTTS:
        def tts(self, **kwargs):
            recorded.update(kwargs)
            return [0.0, 0.1, -0.1]

    mgr = tts.TurkishTTSManager(default_model="coqui-xtts-v2-tr")
    mgr.active_engine = "xtts_v2"
    mgr.engine_obj = FakeXTTS()
    mgr.loaded = True
    mgr._set_progress("ready", 100.0, "ready")

    for voice in ("default", "default_tr", "alloy"):
        recorded.clear()
        wav_bytes, ctype = mgr.synthesize(
            tts.SpeechRequest(model="coqui-xtts-v2-tr", input="Merhaba", voice=voice)
        )
        assert ctype == "audio/wav"
        assert wav_bytes.startswith(b"RIFF")
        assert recorded["speaker"] == "Claribel Dervla"


def test_piper_uses_synthesize_wav():
    called = {"count": 0}

    class FakePiper:
        def synthesize_wav(self, text, wf):
            called["count"] += 1
            wf.setnchannels(1)
            wf.setsampwidth(2)
            wf.setframerate(22050)
            wf.writeframes(b"\x00\x00" * 10)

    mgr = tts.TurkishTTSManager(default_model="piper-tr-dfki")
    mgr.active_engine = "piper_tr"
    mgr.engine_obj = FakePiper()
    mgr.loaded = True
    mgr._set_progress("ready", 100.0, "ready")

    wav_bytes, ctype = mgr.synthesize(
        tts.SpeechRequest(model="piper-tr-dfki", input="Merhaba")
    )
    assert called["count"] == 1
    assert ctype == "audio/wav"
    assert wav_bytes.startswith(b"RIFF")


def test_configure_cache_dirs_sets_hf_and_tts_home(tmp_path, monkeypatch):
    monkeypatch.delenv("HF_HOME", raising=False)
    monkeypatch.delenv("TTS_HOME", raising=False)
    cache_dir = str(tmp_path / "hf_cache")
    tts.configure_cache_dirs(cache_dir)
    assert os.environ["HF_HOME"] == cache_dir
    assert os.environ["TTS_HOME"] == os.path.join(cache_dir, "tts")
    assert os.path.isdir(os.environ["TTS_HOME"])


def test_ensure_engine_package_installs_missing_and_raises_on_failure(monkeypatch):
    calls = []
    monkeypatch.setattr(tts.importlib.util, "find_spec", lambda name: None)

    def fake_run_ok(cmd, **kwargs):
        calls.append(cmd)
        return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")

    monkeypatch.setattr(tts.subprocess, "run", fake_run_ok)
    tts._ensure_engine_package("xtts_v2")
    tts._ensure_engine_package("chatterbox")
    tts._ensure_engine_package("f5_tts_tr")
    tts._ensure_engine_package("piper_tr")
    assert [c[-1] for c in calls] == [
        "coqui-tts",
        "chatterbox-tts",
        "f5-tts",
        "piper-tts",
    ]
    assert all(c[0] == sys.executable for c in calls)

    def fake_run_fail(cmd, **kwargs):
        return subprocess.CompletedProcess(cmd, 1, stdout="", stderr="pip error")

    monkeypatch.setattr(tts.subprocess, "run", fake_run_fail)
    with pytest.raises(RuntimeError, match="pip error"):
        tts._ensure_engine_package("xtts_v2")


def test_background_load_failure_surfaces_error_on_health(monkeypatch):
    mgr = tts.TurkishTTSManager(default_model="coqui-xtts-v2-tr")
    monkeypatch.setattr(tts, "_ensure_engine_package", lambda eng: (_ for _ in ()).throw(RuntimeError("install boom")))
    t = mgr.start_background_load()
    t.join(timeout=2.0)
    assert not t.is_alive()
    h = mgr.get_health()
    assert h["status"] == "error"
    assert h["loaded"] is False
    assert h["stage"] == "error"
    assert "install boom" in h["error"]


def test_health_resources_cuda_mem_get_info_nvidia_smi_and_cpu_fallback(monkeypatch):
    import torch

    # 1. GPU telemetry via torch.cuda.mem_get_info + get_device_name
    torch.cuda._available = True
    monkeypatch.setattr(torch.cuda, "get_device_name", lambda idx=0: "NVIDIA L4", raising=False)
    monkeypatch.setattr(
        torch.cuda,
        "mem_get_info",
        lambda idx=0: (int(20.0 * (1024**3)), int(24.0 * (1024**3))),
        raising=False,
    )
    try:
        mgr = tts.TurkishTTSManager(default_model="coqui-xtts-v2-tr")
        tts.manager = mgr
        client = TestClient(tts.app)
        res = client.get("/health").json()["resources"]
        assert res["gpu_name"] == "NVIDIA L4"
        assert res["gpu_model"] == "NVIDIA L4"
        assert res["vram_total_mb"] == 24576.0
        assert res["vram_used_mb"] == 4096.0
        assert res["ram_total_mb"] > 0
        assert res["disk_total_gb"] > 0
        assert res["cpu_cores"] >= 1
    finally:
        torch.cuda._available = False

    # 2. CPU-only with nvidia-smi fallback returning GPU telemetry
    monkeypatch.setattr(
        tts.subprocess,
        "run",
        lambda *a, **kw: subprocess.CompletedProcess(
            a[0], 0, stdout="Tesla T4, 1024, 15360\n", stderr=""
        ),
    )
    res_smi = tts.collect_system_resources()
    assert res_smi["gpu_model"] == "Tesla T4"
    assert res_smi["vram_used_mb"] == 1024.0
    assert res_smi["vram_total_mb"] == 15360.0

    # 3. CPU-only with failing nvidia-smi returns RAM, disk, and CPU cores
    monkeypatch.setattr(
        tts.subprocess,
        "run",
        lambda *a, **kw: subprocess.CompletedProcess(a[0], 1, stdout="", stderr="no gpu"),
    )
    res_cpu = tts.collect_system_resources()
    assert res_cpu["gpu_name"] is None
    assert res_cpu["vram_total_mb"] is None
    assert res_cpu["ram_total_mb"] > 0
    assert res_cpu["disk_total_gb"] > 0
    assert res_cpu["cpu_cores"] >= 1


def test_catalog_and_models_json_parity():
    import json
    from pathlib import Path

    catalog_path = Path(__file__).resolve().parents[1] / "models_catalog.json"
    entries = json.loads(catalog_path.read_text(encoding="utf-8"))
    json_tts = {m["id"]: m for m in entries if m["service"] == "tts_tr"}
    worker_tts = {m["id"]: m for m in tts.CATALOG_MODELS}

    assert set(json_tts.keys()) == set(worker_tts.keys())
    assert {"kokoro-82m", "qwen3-tts-1.7b", "f5-tts-v1-base"}.issubset(worker_tts.keys())
    assert len(worker_tts) >= 8
    assert json_tts["coqui-xtts-v2-tr"]["is_default"] is False
    assert json_tts["coqui-xtts-v2-tr"]["default_language"] == "tr"

    all_languages = set()
    for mid, wm in worker_tts.items():
        jm = json_tts[mid]
        assert jm["hf_repo"] == wm["hf_repo"]
        assert jm["default_language"] == wm["default_language"]
        assert jm["supported_languages"] == wm["supported_languages"]
        assert jm["supports_voice_clone"] == wm["supports_voice_clone"]
        assert jm["default_voice"] == wm["voices"][0]
        assert wm["default_language"] in wm["supported_languages"]
        all_languages.update(wm["supported_languages"])
    assert len(all_languages) >= 35


def test_models_and_voices_endpoints_expose_language_metadata():
    mgr = tts.TurkishTTSManager(default_model="kokoro-82m")
    tts.manager = mgr
    client = TestClient(tts.app)

    models_resp = client.get("/v1/models")
    assert models_resp.status_code == 200
    by_id = {m["id"]: m for m in models_resp.json()["data"]}
    assert by_id["kokoro-82m"]["default_language"] == "en"
    assert "en-gb" in by_id["kokoro-82m"]["supported_languages"]
    assert by_id["qwen3-tts-1.7b"]["default_language"] == "en"
    assert len(by_id["qwen3-tts-1.7b"]["supported_languages"]) == 10
    assert by_id["f5-tts-v1-base"]["supported_languages"] == ["en", "zh"]

    voices_resp = client.get("/v1/voices", params={"model": "kokoro-82m"})
    assert voices_resp.status_code == 200
    body = voices_resp.json()
    assert body["model_id"] == "kokoro-82m"
    assert body["default_language"] == "en"
    assert body["supported_languages"] == tts.KOKORO_LANGUAGES
    assert "tr" in body["languages"] and "en-gb" in body["languages"]
    kokoro_item = next(v for v in body["voices"] if v["model_id"] == "kokoro-82m")
    assert kokoro_item["voices_by_language"]["fr"] == ["ff_siwis"]


def test_language_resolution_aliases_and_validation():
    assert tts.resolve_language("xtts_v2", None) == "tr"
    assert tts.resolve_language("xtts_v2", "zh-CN") == "zh"
    assert tts.resolve_language("xtts_v2", "en-GB") == "en"
    assert tts.resolve_language("chatterbox", "German") == "de"
    assert tts.resolve_language("kokoro", None) == "en"
    assert tts.resolve_language("kokoro", "en-GB") == "en-gb"
    assert tts.resolve_language("kokoro", "pt-BR") == "pt"
    assert tts.resolve_language("qwen3_tts", "ja-JP") == "ja"
    assert tts.resolve_language("f5_tts_v1", "zh-Hans") == "zh"

    with pytest.raises(ValueError, match="Unsupported language"):
        tts.resolve_language("kokoro", "tr")
    with pytest.raises(ValueError, match="Unsupported language"):
        tts.resolve_language("f5_tts_tr", "en")
    with pytest.raises(ValueError, match="Unsupported language"):
        tts.resolve_language("f5_tts_v1", "tr")
    with pytest.raises(ValueError, match="Unsupported language"):
        tts.resolve_language("xtts_v2", "zz")


def test_multilingual_synthesis_chatterbox_and_xtts():
    import numpy as np

    class FakeTensor:
        def __init__(self, arr):
            self._arr = arr

        def detach(self):
            return self

        def cpu(self):
            return self

        def numpy(self):
            return self._arr

    cb_calls = []

    class FakeChatterbox:
        sr = 24000

        def generate(self, text, **kwargs):
            cb_calls.append((text, kwargs))
            return FakeTensor(np.zeros(240, dtype=np.float32))

    mgr = tts.TurkishTTSManager(default_model="chatterbox-multilingual-tr")
    mgr.active_engine = "chatterbox"
    mgr.engine_obj = FakeChatterbox()
    mgr.loaded = True
    mgr._set_progress("ready", 100.0, "ready")

    wav_bytes, ctype = mgr.synthesize(
        tts.SpeechRequest(model="chatterbox-multilingual-tr", input="こんにちは", language="ja")
    )
    assert ctype == "audio/wav" and wav_bytes.startswith(b"RIFF")
    assert cb_calls[-1][1]["language_id"] == "ja"

    xtts_calls = []

    class FakeXTTS:
        def tts(self, **kwargs):
            xtts_calls.append(kwargs)
            return [0.0, 0.1, -0.1]

    mgr.active_engine = "xtts_v2"
    mgr.engine_obj = FakeXTTS()
    wav_zh, _ = mgr.synthesize(
        tts.SpeechRequest(model="coqui-xtts-v2-tr", input="你好", language="zh")
    )
    assert wav_zh.startswith(b"RIFF")
    assert xtts_calls[-1]["language"] == "zh-cn"


def test_kokoro_multilingual_and_voice_validation(monkeypatch):
    import numpy as np

    created_pipelines = []
    calls = []

    class FakeKPipeline:
        def __init__(self, lang_code, repo_id=None, model=None):
            self.lang_code = lang_code
            self.model = model
            created_pipelines.append((lang_code, model))

        def __call__(self, text, voice="af_heart", speed=1.0):
            calls.append((self.lang_code, text, voice, speed))
            yield (text, text, np.zeros(240, dtype=np.float32))

    fake_model = object()
    import types

    monkeypatch.setitem(sys.modules, "kokoro", types.SimpleNamespace(KPipeline=FakeKPipeline))

    mgr = tts.TurkishTTSManager(default_model="kokoro-82m")
    mgr.active_engine = "kokoro"
    mgr.engine_obj = {"model": fake_model, "pipelines": {"a": FakeKPipeline("a", model=fake_model)}}
    mgr.loaded = True
    mgr._set_progress("ready", 100.0, "ready")
    tts.manager = mgr
    client = TestClient(tts.app)

    r_en = client.post("/v1/audio/speech", json={"model": "kokoro-82m", "input": "Hello"})
    assert r_en.status_code == 200
    assert calls[-1] == ("a", "Hello", "af_heart", 1.0)

    r_fr = client.post(
        "/v1/audio/speech",
        json={"model": "kokoro-82m", "input": "Bonjour", "language": "fr", "voice": "default"},
    )
    assert r_fr.status_code == 200
    assert calls[-1] == ("f", "Bonjour", "ff_siwis", 1.0)
    assert ("f", fake_model) in created_pipelines

    r_bad_voice = client.post(
        "/v1/audio/speech",
        json={"model": "kokoro-82m", "input": "Bonjour", "language": "fr", "voice": "af_heart"},
    )
    assert r_bad_voice.status_code == 400
    assert "Unsupported voice" in r_bad_voice.json()["error"]["message"]

    r_bad_lang = client.post(
        "/v1/audio/speech",
        json={"model": "kokoro-82m", "input": "Merhaba", "language": "tr"},
    )
    assert r_bad_lang.status_code == 400
    assert "Unsupported language" in r_bad_lang.json()["error"]["message"]


def test_qwen3_tts_multilingual_and_speaker_validation():
    import numpy as np

    recorded = []

    class FakeQwen3TTS:
        def generate_custom_voice(self, **kwargs):
            recorded.append(kwargs)
            return [np.zeros(240, dtype=np.float32)], 24000

    mgr = tts.TurkishTTSManager(default_model="qwen3-tts-1.7b")
    mgr.active_engine = "qwen3_tts"
    mgr.engine_obj = FakeQwen3TTS()
    mgr.loaded = True
    mgr._set_progress("ready", 100.0, "ready")
    tts.manager = mgr
    client = TestClient(tts.app)

    r_ok = client.post(
        "/v1/audio/speech",
        json={"model": "qwen3-tts-1.7b", "input": "Guten Tag", "language": "de", "voice": "vivian"},
    )
    assert r_ok.status_code == 200
    assert r_ok.content.startswith(b"RIFF")
    assert recorded[-1] == {"text": "Guten Tag", "language": "German", "speaker": "Vivian"}

    r_def = client.post(
        "/v1/audio/speech",
        json={"model": "qwen3-tts-1.7b", "input": "Hello", "voice": "default"},
    )
    assert r_def.status_code == 200
    assert recorded[-1]["speaker"] == "Ryan"
    assert recorded[-1]["language"] == "English"

    r_bad_spk = client.post(
        "/v1/audio/speech",
        json={"model": "qwen3-tts-1.7b", "input": "Hello", "voice": "unknown_speaker"},
    )
    assert r_bad_spk.status_code == 400
    assert "Unsupported speaker" in r_bad_spk.json()["error"]["message"]


def test_f5_tts_v1_base_validation_and_synthesis():
    import base64
    import numpy as np

    recorded = []

    class FakeF5:
        def infer(self, **kwargs):
            recorded.append(kwargs)
            return np.zeros(240, dtype=np.float32), 24000, None

    mgr = tts.TurkishTTSManager(default_model="f5-tts-v1-base")
    mgr.active_engine = "f5_tts_v1"
    mgr.engine_obj = FakeF5()
    mgr.loaded = True
    mgr._set_progress("ready", 100.0, "ready")
    tts.manager = mgr
    client = TestClient(tts.app)

    r_no_ref = client.post(
        "/v1/audio/speech",
        json={"model": "f5-tts-v1-base", "input": "Hello world", "language": "en"},
    )
    assert r_no_ref.status_code == 400
    assert "reference_audio_b64" in r_no_ref.json()["error"]["message"]

    ref_b64 = base64.b64encode(b"RIFF\x24\x00\x00\x00WAVEfmt ").decode()
    r_ok = client.post(
        "/v1/audio/speech",
        json={
            "model": "f5-tts-v1-base",
            "input": "Hello world",
            "language": "en",
            "reference_audio_b64": ref_b64,
            "reference_text": "sample",
        },
    )
    assert r_ok.status_code == 200
    assert r_ok.content.startswith(b"RIFF")
    assert recorded[-1]["gen_text"] == "Hello world"
    assert recorded[-1]["ref_text"] == "sample"


def test_mms_and_piper_dynamic_language_variants(monkeypatch):
    import numpy as np

    loaded_calls = []

    def fake_load(engine, variant=None):
        loaded_calls.append((engine, variant))
        if engine == "mms_tur":
            class FakeModel:
                class config:
                    sampling_rate = 16000

                def __call__(self, **kw):
                    class Out:
                        class W:
                            def detach(self):
                                return self

                            def cpu(self):
                                return self

                            def numpy(self):
                                return np.zeros(160, dtype=np.float32)

                        waveform = [W()]

                    return Out()

            class FakeTok:
                def __call__(self, text, return_tensors="pt"):
                    class Batch(dict):
                        def to(self, dev):
                            return self

                    return Batch()

            return (FakeModel(), FakeTok())

        class FakePiper:
            def synthesize_wav(self, text, wf):
                wf.setnchannels(1)
                wf.setsampwidth(2)
                wf.setframerate(22050)
                wf.writeframes(b"\x00\x00" * 10)

        return FakePiper()

    mgr = tts.TurkishTTSManager(default_model="mms-tts-tur", lazy_mode=True)
    monkeypatch.setattr(mgr, "_load_engine_unlocked", fake_load)

    wav_de, _ = mgr.synthesize(tts.SpeechRequest(model="mms-tts-tur", input="Hallo", language="de"))
    assert wav_de.startswith(b"RIFF")
    wav_en, _ = mgr.synthesize(tts.SpeechRequest(model="piper-tr-dfki", input="Hello", language="en"))
    assert wav_en.startswith(b"RIFF")
    assert loaded_calls == [
        ("mms_tur", "facebook/mms-tts-deu"),
        ("piper_tr", "en_US-lessac-medium"),
    ]


def test_response_format_and_blank_input_validation():
    mgr = tts.TurkishTTSManager(default_model="coqui-xtts-v2-tr", lazy_mode=True)
    tts.manager = mgr
    client = TestClient(tts.app)

    r_fmt = client.post(
        "/v1/audio/speech",
        json={"model": "coqui-xtts-v2-tr", "input": "Merhaba", "response_format": "ogg"},
    )
    assert r_fmt.status_code == 400
    assert "response_format" in r_fmt.json()["error"]["message"]

    r_blank = client.post(
        "/v1/audio/speech",
        json={"model": "coqui-xtts-v2-tr", "input": "   "},
    )
    assert r_blank.status_code == 400
    assert "empty" in r_blank.json()["error"]["message"].lower()


def test_ensure_engine_package_includes_new_engines(monkeypatch):
    calls = []
    monkeypatch.setattr(tts.importlib.util, "find_spec", lambda name: None)
    monkeypatch.setattr(
        tts.subprocess,
        "run",
        lambda cmd, **kw: (calls.append(cmd), subprocess.CompletedProcess(cmd, 0, "", ""))[1],
    )
    tts._ensure_engine_package("kokoro")
    tts._ensure_engine_package("qwen3_tts")
    tts._ensure_engine_package("f5_tts_v1")
    assert [c[-1] for c in calls] == ["kokoro", "qwen-tts", "f5-tts"]


