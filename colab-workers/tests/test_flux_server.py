import subprocess

import torch
from fastapi.testclient import TestClient

import flux_server as flux


def test_health_and_503_500_and_oom_cleanup():
    rt = flux.FluxRuntime(model_repo="diffusers/FLUX.1-dev-bnb-4bit", quantize="auto")
    flux.runtime = rt
    client = TestClient(flux.app)

    h1 = client.get("/health")
    assert h1.status_code == 200
    b1 = h1.json()
    assert b1["status"] == "loading"
    assert b1["service"] == "flux"
    assert b1["loaded"] is False
    assert b1["stage"] == "starting"

    r503 = client.post("/v1/images/generations", json={"prompt": "a cat"})
    assert r503.status_code == 503
    assert r503.json() == {
        "error": {"message": "Model still loading...", "type": "service_unavailable"}
    }

    # OOM during pipe() triggers torch.cuda.empty_cache() and returns 500 JSON error
    torch.cuda._available = True
    torch.cuda._vram_gb = 14.74
    torch.cuda.empty_cache_calls = 0

    def oom_pipe(**kwargs):
        raise RuntimeError("CUDA out of memory")

    rt.pipe = oom_pipe
    rt.loaded = True
    rt._set_progress("ready", 100.0, "ready")
    try:
        r500 = client.post("/v1/images/generations", json={"prompt": "a cat"})
        assert r500.status_code == 500
        assert r500.json()["error"]["type"] == "server_error"
        assert "CUDA out of memory" in r500.json()["error"]["message"]
        assert torch.cuda.empty_cache_calls >= 1
    finally:
        torch.cuda._available = False


def test_select_offload_strategy_and_sequential_fallback(monkeypatch):
    torch.cuda._available = True
    try:
        # T4 (14.74 GB) with prequantized FLUX.1-dev-bnb-4bit MUST enable model_cpu_offload
        rt_t4 = flux.FluxRuntime(model_repo="diffusers/FLUX.1-dev-bnb-4bit", quantize="auto")
        rt_t4.vram_gb = 14.74
        assert rt_t4._is_prequantized() is True
        assert rt_t4._select_offload_strategy() == "model_cpu_offload"

        # L4 (22.5 GB) uses direct cuda placement
        rt_l4 = flux.FluxRuntime(model_repo="diffusers/FLUX.1-dev-bnb-4bit", quantize="auto")
        rt_l4.vram_gb = 22.5
        assert rt_l4._select_offload_strategy() == "cuda"

        # Sequential offload fallback if enable_model_cpu_offload raises
        calls = {"model": 0, "seq": 0, "vae": 0}

        class FakePipe:
            safety_checker = "x"
            requires_safety_checker = True

            def enable_model_cpu_offload(self):
                calls["model"] += 1
                raise RuntimeError("accelerate hook conflict")

            def enable_sequential_cpu_offload(self):
                calls["seq"] += 1

            def enable_vae_slicing(self):
                calls["vae"] += 1

        monkeypatch.setattr(flux.FluxPipeline, "from_pretrained", lambda *a, **kw: FakePipe())
        rt_t4.load()
        assert rt_t4.loaded is True
        assert calls["model"] == 1
        assert calls["seq"] == 1
        assert calls["vae"] == 1
        assert rt_t4.pipe.safety_checker is None
        assert rt_t4.pipe.requires_safety_checker is False
    finally:
        torch.cuda._available = False


def test_health_resources_cuda_mem_get_info_nvidia_smi_and_cpu_fallback(monkeypatch):
    # 1. GPU telemetry via torch.cuda.mem_get_info + get_device_name
    torch.cuda._available = True
    monkeypatch.setattr(torch.cuda, "get_device_name", lambda idx=0: "NVIDIA A100-SXM4-40GB", raising=False)
    monkeypatch.setattr(
        torch.cuda,
        "mem_get_info",
        lambda idx=0: (int(28.0 * (1024**3)), int(40.0 * (1024**3))),
        raising=False,
    )
    try:
        rt = flux.FluxRuntime(model_repo="diffusers/FLUX.1-dev-bnb-4bit", quantize="auto")
        flux.runtime = rt
        client = TestClient(flux.app)
        res = client.get("/health").json()["resources"]
        assert res["gpu_model"] == "NVIDIA A100-SXM4-40GB"
        assert res["vram_total_mb"] == 40960.0
        assert res["vram_used_mb"] == 12288.0
        assert res["ram_total_mb"] > 0
        assert res["disk_total_gb"] > 0
        assert res["cpu_cores"] >= 1
    finally:
        torch.cuda._available = False

    # 2. CPU-only with nvidia-smi fallback returning GPU telemetry
    monkeypatch.setattr(
        flux.subprocess,
        "run",
        lambda *a, **kw: subprocess.CompletedProcess(
            a[0], 0, stdout="NVIDIA L4, 4096, 24576\n", stderr=""
        ),
    )
    res_smi = flux.collect_system_resources()
    assert res_smi["gpu_name"] == "NVIDIA L4"
    assert res_smi["vram_used_mb"] == 4096.0
    assert res_smi["vram_total_mb"] == 24576.0

    # 3. CPU-only with failing nvidia-smi still succeeds cleanly
    monkeypatch.setattr(
        flux.subprocess,
        "run",
        lambda *a, **kw: subprocess.CompletedProcess(a[0], 1, stdout="", stderr="no gpu"),
    )
    res_cpu = flux.collect_system_resources()
    assert res_cpu["gpu_name"] is None
    assert res_cpu["vram_total_mb"] is None
    assert res_cpu["ram_total_mb"] > 0
    assert res_cpu["disk_total_gb"] > 0
    assert res_cpu["cpu_cores"] >= 1


def test_krea2_default_lora_override_and_ignore_patterns(monkeypatch):
    monkeypatch.delenv("LORA_REPO", raising=False)
    rt_krea = flux.FluxRuntime(model_repo="unsloth/Krea-2-Turbo")
    assert rt_krea.default_lora == flux.DEFAULT_KREA2_REFUSAL_LORA

    rt_krea_nf4 = flux.FluxRuntime(model_repo="OzzyGT/Krea_2_Turbo_bnb_nf4")
    assert rt_krea_nf4.default_lora == flux.DEFAULT_KREA2_REFUSAL_LORA

    rt_disabled = flux.FluxRuntime(model_repo="unsloth/Krea-2-Turbo", default_lora="none")
    assert rt_disabled.default_lora is None

    monkeypatch.setenv("LORA_REPO", "uzumix/krea2_nsfw")
    rt_env = flux.FluxRuntime(model_repo="unsloth/Krea-2-Turbo")
    assert rt_env.default_lora == "uzumix/krea2_nsfw"
    monkeypatch.delenv("LORA_REPO", raising=False)

    dl_calls = []
    diff_calls = []

    class FakeKreaPipe:
        safety_checker = None
        requires_safety_checker = False

        def enable_model_cpu_offload(self):
            pass

        def enable_vae_slicing(self):
            pass

        def load_lora_weights(self, repo, **kw):
            diff_calls.append(("load_lora", repo, kw.get("adapter_name")))

    monkeypatch.setattr(
        flux,
        "snapshot_download",
        lambda **kw: dl_calls.append(kw) or "/tmp/fake-krea",
    )
    monkeypatch.setattr(
        flux.DiffusionPipeline,
        "from_pretrained",
        lambda path, **kw: diff_calls.append(("DiffusionPipeline", path, kw)) or FakeKreaPipe(),
    )

    torch.cuda._available = True
    try:
        rt_krea.vram_gb = 22.5  # <28GB, must NOT run FLUX.1 NF4 path on Krea-2
        rt_krea.load()
        assert rt_krea.loaded is True
        assert dl_calls[0]["ignore_patterns"] == ["turbo.safetensors", "raw.safetensors", "*.gguf"]
        assert diff_calls[0][0] == "DiffusionPipeline"
        assert diff_calls[1] == ("load_lora", flux.DEFAULT_KREA2_REFUSAL_LORA, "default")
    finally:
        torch.cuda._available = False


def test_offload_strategy_krea2_flux2_and_moss_custom_pipeline(monkeypatch):
    torch.cuda._available = True
    try:
        rt_krea_a100 = flux.FluxRuntime(model_repo="unsloth/Krea-2-Turbo", quantize="auto")
        rt_krea_a100.vram_gb = 40.0
        assert rt_krea_a100._select_offload_strategy() == "model_cpu_offload"

        rt_krea_h100 = flux.FluxRuntime(model_repo="unsloth/Krea-2-Turbo", quantize="auto")
        rt_krea_h100.vram_gb = 80.0
        assert rt_krea_h100._select_offload_strategy() == "cuda"

        rt_flux2_l4 = flux.FluxRuntime(model_repo="diffusers/FLUX.2-dev-bnb-4bit", quantize="auto")
        rt_flux2_l4.vram_gb = 22.5
        assert rt_flux2_l4._select_offload_strategy() == "model_cpu_offload"

        rt_flux2_a100 = flux.FluxRuntime(model_repo="diffusers/FLUX.2-dev-bnb-4bit", quantize="auto")
        rt_flux2_a100.vram_gb = 40.0
        assert rt_flux2_a100._select_offload_strategy() == "cuda"
    finally:
        torch.cuda._available = False

    seen_kwargs = []
    monkeypatch.setattr(flux, "snapshot_download", lambda **kw: "/tmp/fake-moss")
    monkeypatch.setattr(
        flux.DiffusionPipeline,
        "from_pretrained",
        lambda path, **kw: seen_kwargs.append(kw) or type("P", (), {"enable_vae_slicing": lambda self: None})(),
    )
    rt_moss = flux.FluxRuntime(model_repo="OpenMOSS-Team/MOSS-Image-SFT", quantize="none")
    rt_moss.load()
    assert seen_kwargs[-1]["custom_pipeline"] == "pipeline_moss_image"
    assert seen_kwargs[-1]["trust_remote_code"] is True


def test_default_steps_guidance_lora_scaling_and_negative_prompt():
    assert flux.FluxRuntime("unsloth/Krea-2-Turbo")._default_steps_and_guidance() == (8, 0.0)
    assert flux.FluxRuntime("Tongyi-MAI/Z-Image-Turbo")._default_steps_and_guidance() == (8, 0.0)
    assert flux.FluxRuntime("black-forest-labs/FLUX.2-klein-4B")._default_steps_and_guidance() == (4, 0.0)
    assert flux.FluxRuntime("OpenMOSS-Team/MOSS-Image-SFT")._default_steps_and_guidance() == (28, 4.5)
    assert flux.FluxRuntime("lodestones/Chroma1-HD")._default_steps_and_guidance() == (28, 4.0)
    assert flux.FluxRuntime("diffusers/FLUX.2-dev-bnb-4bit")._default_steps_and_guidance() == (24, 3.5)

    from PIL import Image

    seen_calls = []

    class FakeKreaCallPipe:
        def __call__(
            self,
            prompt,
            negative_prompt=None,
            width=1024,
            height=1024,
            num_inference_steps=8,
            guidance_scale=0.0,
            num_images_per_prompt=1,
            generator=None,
            attention_kwargs=None,
        ):
            seen_calls.append(
                {
                    "prompt": prompt,
                    "negative_prompt": negative_prompt,
                    "steps": num_inference_steps,
                    "guidance": guidance_scale,
                    "attention_kwargs": attention_kwargs,
                }
            )
            return type("Res", (), {"images": [Image.new("RGB", (8, 8))]})()

        def unload_lora_weights(self):
            seen_calls.append({"unloaded": True})

    rt = flux.FluxRuntime("unsloth/Krea-2-Turbo")
    rt.pipe = FakeKreaCallPipe()
    rt.active_lora = rt.default_lora
    rt.loaded = True

    out = rt.generate(
        flux.ImageGenerationRequest(
            prompt="studio photo",
            negative_prompt="blurry, lowres",
            lora_scale=0.65,
        )
    )
    assert len(out["data"]) == 1
    assert seen_calls[-1] == {
        "prompt": "studio photo",
        "negative_prompt": "blurry, lowres",
        "steps": 8,
        "guidance": 0.0,
        "attention_kwargs": {"scale": 0.65},
    }

    # set_adapters takes precedence when supported
    adapter_calls = []

    class FakeAdapterPipe(FakeKreaCallPipe):
        def set_adapters(self, names, adapter_weights=None):
            adapter_calls.append((names, adapter_weights))

    rt.pipe = FakeAdapterPipe()
    rt.generate(flux.ImageGenerationRequest(prompt="portrait", lora_scale=0.9))
    assert adapter_calls == [(["default"], [0.9])]
    assert seen_calls[-1]["attention_kwargs"] is None

    # lora_repo="none" unloads active LoRA
    rt.generate(flux.ImageGenerationRequest(prompt="clean", lora_repo="none"))
    assert rt.active_lora is None
    assert {"unloaded": True} in seen_calls


def test_qwen_image_21_uncensored_omni_subfolder_loading_and_true_cfg(monkeypatch):
    repo = "chatrlabs/Qwen-Image-2.1-Uncensored-Omni-Quantized"
    torch.cuda._available = True
    try:
        rt_a100 = flux.FluxRuntime(model_repo=repo, quantize="auto")
        rt_a100.vram_gb = 40.0
        assert rt_a100._select_qwen_image_21_omni_subfolder() == flux.QWEN_IMAGE_21_OMNI_SUBFOLDER_BF16
        assert rt_a100._select_offload_strategy() == "model_cpu_offload"
        assert rt_a100._default_steps_and_guidance() == (35, 5.0)

        rt_h100 = flux.FluxRuntime(model_repo=repo, quantize="auto")
        rt_h100.vram_gb = 80.0
        assert rt_h100._select_qwen_image_21_omni_subfolder() == flux.QWEN_IMAGE_21_OMNI_SUBFOLDER_BF16
        assert rt_h100._select_offload_strategy() == "cuda"

        rt_l4 = flux.FluxRuntime(model_repo=repo, quantize="auto")
        rt_l4.vram_gb = 22.5
        assert rt_l4._select_qwen_image_21_omni_subfolder() == flux.QWEN_IMAGE_21_OMNI_SUBFOLDER_FP8
        assert rt_l4._select_offload_strategy() == "model_cpu_offload"

        rt_t4 = flux.FluxRuntime(model_repo=repo, quantize="auto")
        rt_t4.vram_gb = 14.74
        assert rt_t4._select_qwen_image_21_omni_subfolder() == flux.QWEN_IMAGE_21_OMNI_SUBFOLDER_NF4
        assert rt_t4._select_offload_strategy() == "model_cpu_offload"

        rt_force_4bit = flux.FluxRuntime(model_repo=repo, quantize="4bit")
        rt_force_4bit.vram_gb = 40.0
        assert rt_force_4bit._select_qwen_image_21_omni_subfolder() == flux.QWEN_IMAGE_21_OMNI_SUBFOLDER_NF4

        rt_force_bf16 = flux.FluxRuntime(model_repo=repo, quantize="none")
        rt_force_bf16.vram_gb = 22.5
        assert rt_force_bf16._select_qwen_image_21_omni_subfolder() == flux.QWEN_IMAGE_21_OMNI_SUBFOLDER_BF16

        dl_calls = []
        load_calls = []
        offload_calls = []

        class FakeQwenImage21Pipe:
            safety_checker = "x"
            requires_safety_checker = True

            def enable_model_cpu_offload(self):
                offload_calls.append("model_cpu_offload")

            def to(self, dev):
                offload_calls.append(dev)
                return self

            def __call__(
                self,
                prompt=None,
                image=None,
                negative_prompt=None,
                true_cfg_scale=1.0,
                height=None,
                width=None,
                num_inference_steps=40,
                num_images_per_prompt=1,
                generator=None,
                output_resolution=1024,
                use_kv_cache=True,
            ):
                from PIL import Image

                load_calls.append(
                    {
                        "prompt": prompt,
                        "image": image,
                        "negative_prompt": negative_prompt,
                        "true_cfg_scale": true_cfg_scale,
                        "width": width,
                        "height": height,
                        "steps": num_inference_steps,
                        "output_resolution": output_resolution,
                        "use_kv_cache": use_kv_cache,
                    }
                )
                return type("Res", (), {"images": [Image.new("RGB", (8, 8))]})()

        def fake_dl(**kw):
            dl_calls.append(kw)
            return "/tmp/fake-omni" if kw["repo_id"] == repo else "/tmp/fake-qwen21-base"

        fake_transformer = object()
        monkeypatch.setattr(flux, "snapshot_download", fake_dl)
        monkeypatch.setattr(
            flux.QwenImage21Transformer2DModel,
            "from_pretrained",
            lambda path, **kw: load_calls.append(("transformer", path, kw)) or fake_transformer,
        )
        monkeypatch.setattr(
            flux.QwenImage21Pipeline,
            "from_pretrained",
            lambda path, **kw: load_calls.append(("pipeline", path, kw)) or FakeQwenImage21Pipe(),
        )

        rt_a100.load()
        assert rt_a100.loaded is True
        assert dl_calls[0]["repo_id"] == repo
        assert dl_calls[0]["allow_patterns"] == [f"{flux.QWEN_IMAGE_21_OMNI_SUBFOLDER_BF16}/*"]
        assert dl_calls[1]["repo_id"] == flux.QWEN_IMAGE_21_BASE_REPO
        assert dl_calls[1]["ignore_patterns"] == ["transformer/*", "assets/*"]
        assert load_calls[0][0] == "transformer"
        assert load_calls[0][1] == "/tmp/fake-omni"
        assert load_calls[0][2]["subfolder"] == flux.QWEN_IMAGE_21_OMNI_SUBFOLDER_BF16
        assert load_calls[1][0] == "pipeline"
        assert load_calls[1][1] == "/tmp/fake-qwen21-base"
        assert load_calls[1][2]["transformer"] is fake_transformer
        assert offload_calls == ["model_cpu_offload"]
        assert rt_a100.pipe.safety_checker is None
        assert rt_a100.pipe.requires_safety_checker is False

        # Text-to-image: passes true_cfg_scale=5.0, single-space negative_prompt, use_kv_cache=True
        out_t2i = rt_a100.generate(flux.ImageGenerationRequest(prompt="cinematic portrait"))
        assert len(out_t2i["data"]) == 1
        t2i_call = load_calls[-1]
        assert t2i_call["true_cfg_scale"] == 5.0
        assert t2i_call["steps"] == 35
        assert t2i_call["negative_prompt"] == " "
        assert t2i_call["use_kv_cache"] is True
        assert t2i_call["image"] is None

        # Explicit negative prompt is preserved
        rt_a100.generate(
            flux.ImageGenerationRequest(prompt="cinematic portrait", negative_prompt="blurry")
        )
        assert load_calls[-1]["negative_prompt"] == "blurry"

        # Reference image editing passes list of PIL images and output_resolution
        import base64
        import io
        from PIL import Image

        buf = io.BytesIO()
        Image.new("RGB", (16, 16), color=(10, 20, 30)).save(buf, format="PNG")
        ref_b64 = base64.b64encode(buf.getvalue()).decode("ascii")
        rt_a100.generate(
            flux.ImageGenerationRequest(
                prompt="make the sky dramatic",
                size="1280x768",
                reference_images=[ref_b64],
            )
        )
        edit_call = load_calls[-1]
        assert isinstance(edit_call["image"], list) and len(edit_call["image"]) == 1
        assert edit_call["output_resolution"] == 1280
    finally:
        torch.cuda._available = False


def test_flux_1_dev_uncensored_merged_loading_and_flux_dir_detection(tmp_path, monkeypatch):
    repo = "shauray/FLUX-UNCENSORED-merged"
    rt = flux.FluxRuntime(model_repo=repo, quantize="auto")
    assert rt._is_flux1() is True
    assert rt._is_prequantized() is False
    assert rt._default_steps_and_guidance() == (28, 3.5)

    # Also verify _is_flux_pipeline_dir detects arbitrary custom FluxPipeline repos via model_index.json
    import json

    custom_dir = tmp_path / "custom_flux"
    custom_dir.mkdir()
    (custom_dir / "model_index.json").write_text(
        json.dumps({"_class_name": "FluxPipeline"}), encoding="utf-8"
    )
    assert flux._is_flux_pipeline_dir(str(custom_dir)) is True
    assert flux._is_flux_pipeline_dir(str(tmp_path)) is False

    torch.cuda._available = True
    try:
        # On A100 (40 GB): full BF16 FluxPipeline with model_cpu_offload (no on-the-fly 4-bit)
        calls = []

        class FakeFluxPipe:
            safety_checker = None
            requires_safety_checker = False

            def enable_model_cpu_offload(self):
                calls.append("model_cpu_offload")

            def to(self, dev):
                calls.append(("to", dev))
                return self

            def enable_vae_slicing(self):
                calls.append("vae_slicing")

        monkeypatch.setattr(flux, "snapshot_download", lambda **kw: str(custom_dir))
        monkeypatch.setattr(
            flux.FluxPipeline,
            "from_pretrained",
            lambda path, **kw: calls.append(("FluxPipeline", path, kw)) or FakeFluxPipe(),
        )
        monkeypatch.setattr(
            flux.FluxTransformer2DModel,
            "from_pretrained",
            lambda path, **kw: calls.append(("FluxTransformer2DModel_4bit", path, kw)) or object(),
        )
        monkeypatch.setattr(
            flux.T5EncoderModel,
            "from_pretrained",
            lambda path, **kw: calls.append(("T5_4bit", path, kw)) or object(),
        )

        rt.vram_gb = 40.0
        rt.load()
        assert rt.loaded is True
        assert any(isinstance(c, tuple) and c[0] == "FluxPipeline" and "transformer" not in c[2] for c in calls)
        assert "model_cpu_offload" in calls

        # On H100 (80 GB): direct CUDA placement
        calls.clear()
        rt_h100 = flux.FluxRuntime(model_repo=repo, quantize="auto")
        rt_h100.vram_gb = 80.0
        rt_h100.load()
        assert ("to", "cuda") in calls

        # On L4 (22.5 GB < 28 GB): automatic on-the-fly 4-bit NF4 quantization
        calls.clear()
        rt_l4 = flux.FluxRuntime(model_repo=repo, quantize="auto")
        rt_l4.vram_gb = 22.5
        rt_l4.load()
        assert any(isinstance(c, tuple) and c[0] == "FluxTransformer2DModel_4bit" for c in calls)
        assert any(isinstance(c, tuple) and c[0] == "T5_4bit" for c in calls)
        assert "model_cpu_offload" in calls
    finally:
        torch.cuda._available = False


def test_krea2_raw_uncensored_defaults_lora_and_ignore_patterns(monkeypatch):
    monkeypatch.delenv("LORA_REPO", raising=False)
    repo = "unsloth/Krea-2-Raw"
    rt = flux.FluxRuntime(model_repo=repo, quantize="auto")
    assert rt._default_steps_and_guidance() == (28, 4.5)
    assert rt.default_lora == flux.DEFAULT_KREA2_REFUSAL_LORA

    rt_no_lora = flux.FluxRuntime(model_repo=repo, default_lora="none")
    assert rt_no_lora.default_lora is None

    dl_calls = []
    pipe_calls = []

    class FakeKreaRawPipe:
        safety_checker = None
        requires_safety_checker = False

        def enable_model_cpu_offload(self):
            pipe_calls.append("model_cpu_offload")

        def to(self, dev):
            pipe_calls.append(("to", dev))
            return self

        def enable_vae_slicing(self):
            pass

        def load_lora_weights(self, lora_repo, **kw):
            pipe_calls.append(("lora", lora_repo, kw.get("adapter_name")))

    monkeypatch.setattr(flux, "snapshot_download", lambda **kw: dl_calls.append(kw) or "/tmp/fake-krea-raw")
    monkeypatch.setattr(
        flux.DiffusionPipeline,
        "from_pretrained",
        lambda path, **kw: pipe_calls.append(("DiffusionPipeline", path)) or FakeKreaRawPipe(),
    )

    torch.cuda._available = True
    try:
        rt.vram_gb = 40.0
        rt.load()
        assert rt.loaded is True
        assert dl_calls[0]["ignore_patterns"] == ["turbo.safetensors", "raw.safetensors", "*.gguf"]
        assert ("DiffusionPipeline", "/tmp/fake-krea-raw") in pipe_calls
        assert "model_cpu_offload" in pipe_calls
        assert ("lora", flux.DEFAULT_KREA2_REFUSAL_LORA, "default") in pipe_calls

        pipe_calls.clear()
        rt_h100 = flux.FluxRuntime(model_repo=repo, quantize="auto")
        rt_h100.vram_gb = 80.0
        rt_h100.load()
        assert ("to", "cuda") in pipe_calls
    finally:
        torch.cuda._available = False


