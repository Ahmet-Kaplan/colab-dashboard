import io
import os
import queue
import struct
import sys
import types
from pathlib import Path

WORKERS_DIR = str(Path(__file__).resolve().parent.parent)
if WORKERS_DIR not in sys.path:
    sys.path.insert(0, WORKERS_DIR)


def _install_fake_torch() -> None:
    torch_mod = types.ModuleType("torch")

    class _NoGrad:
        def __enter__(self):
            return self

        def __exit__(self, *args):
            return False

    class _Cuda:
        _available = False
        _vram_gb = 0.0
        _bf16 = True
        empty_cache_calls = 0

        @classmethod
        def is_available(cls) -> bool:
            return cls._available

        @classmethod
        def is_bf16_supported(cls) -> bool:
            return cls._bf16

        @classmethod
        def get_device_properties(cls, idx: int):
            props = types.SimpleNamespace()
            props.total_memory = int(cls._vram_gb * (1024**3))
            return props

        @classmethod
        def empty_cache(cls) -> None:
            cls.empty_cache_calls += 1

    class Generator:
        def __init__(self, device: str = "cpu") -> None:
            self.device = device
            self.seed = 0

        def manual_seed(self, seed: int):
            self.seed = seed
            return self

    torch_mod.cuda = _Cuda
    torch_mod.bfloat16 = "bfloat16"
    torch_mod.float16 = "float16"
    torch_mod.float32 = "float32"
    torch_mod.Generator = Generator
    torch_mod.inference_mode = lambda: _NoGrad()
    torch_mod.no_grad = lambda: _NoGrad()
    sys.modules["torch"] = torch_mod


def _install_fake_transformers() -> None:
    tr_mod = types.ModuleType("transformers")

    class FakeTextIteratorStreamer:
        def __init__(self, tokenizer, skip_prompt=True, skip_special_tokens=True):
            self._queue: queue.Queue = queue.Queue()
            self._sentinel = object()

        def put(self, text: str) -> None:
            self._queue.put(text)

        def end(self) -> None:
            self._queue.put(self._sentinel)

        def __iter__(self):
            return self

        def __next__(self) -> str:
            item = self._queue.get(timeout=5.0)
            if item is self._sentinel:
                raise StopIteration
            return item

    class _Dummy:
        @classmethod
        def from_pretrained(cls, *args, **kwargs):
            return cls()

    class BitsAndBytesConfig:
        def __init__(self, **kwargs):
            self.kwargs = kwargs

    def _make_dummy(name: str):
        return type(name, (_Dummy,), {})

    tr_mod.AutoConfig = _make_dummy("AutoConfig")
    tr_mod.AutoModelForCausalLM = _make_dummy("AutoModelForCausalLM")
    tr_mod.AutoModelForMultimodalLM = _make_dummy("AutoModelForMultimodalLM")
    tr_mod.AutoModelForImageTextToText = _make_dummy("AutoModelForImageTextToText")
    tr_mod.AutoModelForVision2Seq = _make_dummy("AutoModelForVision2Seq")
    tr_mod.AutoProcessor = _make_dummy("AutoProcessor")
    tr_mod.AutoTokenizer = _make_dummy("AutoTokenizer")
    tr_mod.BitsAndBytesConfig = BitsAndBytesConfig
    tr_mod.TextIteratorStreamer = FakeTextIteratorStreamer
    tr_mod.Qwen2_5_VLForConditionalGeneration = _make_dummy("Qwen2_5_VLForConditionalGeneration")
    tr_mod.T5EncoderModel = _make_dummy("T5EncoderModel")
    tr_mod.VitsModel = _make_dummy("VitsModel")
    sys.modules["transformers"] = tr_mod


def _install_fake_diffusers() -> None:
    df_mod = types.ModuleType("diffusers")

    class BitsAndBytesConfig:
        def __init__(self, **kwargs):
            self.kwargs = kwargs

    class _Dummy:
        @classmethod
        def from_pretrained(cls, *args, **kwargs):
            return cls()

    df_mod.BitsAndBytesConfig = BitsAndBytesConfig
    df_mod.DiffusionPipeline = type("DiffusionPipeline", (_Dummy,), {})
    df_mod.FluxPipeline = type("FluxPipeline", (_Dummy,), {})
    df_mod.FluxTransformer2DModel = type("FluxTransformer2DModel", (_Dummy,), {})
    df_mod.QwenImage21Pipeline = type("QwenImage21Pipeline", (_Dummy,), {})
    df_mod.QwenImage21Transformer2DModel = type("QwenImage21Transformer2DModel", (_Dummy,), {})
    sys.modules["diffusers"] = df_mod


def _install_fake_hf_hub() -> None:
    hf_mod = types.ModuleType("huggingface_hub")
    hf_mod.snapshot_download = lambda **kwargs: "/tmp/fake-hf-dir"
    hf_mod.hf_hub_download = lambda **kwargs: "/tmp/fake-hf-file"
    sys.modules["huggingface_hub"] = hf_mod


def _install_fake_tqdm() -> None:
    tqdm_pkg = types.ModuleType("tqdm")
    tqdm_auto = types.ModuleType("tqdm.auto")

    class FakeTqdm:
        def __init__(self, *args, **kwargs):
            self.n = 0
            self.total = kwargs.get("total", 100)
            self.desc = kwargs.get("desc", "")

        def update(self, n=1):
            self.n += n
            return True

    tqdm_auto.tqdm = FakeTqdm
    tqdm_pkg.auto = tqdm_auto
    sys.modules["tqdm"] = tqdm_pkg
    sys.modules["tqdm.auto"] = tqdm_auto


def _install_pil_if_missing() -> None:
    try:
        import PIL.Image  # noqa: F401
        return
    except ImportError:
        pass

    pil_pkg = types.ModuleType("PIL")

    class UnidentifiedImageError(OSError):
        pass

    class FakeImageObj:
        def __init__(self, raw: bytes = b"") -> None:
            self.raw = raw

        def convert(self, mode: str):
            return self

        def save(self, buf: io.BytesIO, format: str = "PNG") -> None:
            buf.write(b"\x89PNG\r\n\x1a\nFAKEPNG")

    _UnidentifiedImageError = UnidentifiedImageError

    class FakeImageModule(types.ModuleType):
        Image = FakeImageObj
        UnidentifiedImageError = _UnidentifiedImageError

        @staticmethod
        def open(fp):
            data = fp.read() if hasattr(fp, "read") else bytes(fp)
            if not (data.startswith(b"\x89PNG") or data.startswith(b"\xff\xd8\xff")):
                raise _UnidentifiedImageError("cannot identify image file")
            return FakeImageObj(data)

    img_mod = FakeImageModule("PIL.Image")
    pil_pkg.Image = img_mod
    pil_pkg.UnidentifiedImageError = UnidentifiedImageError
    sys.modules["PIL"] = pil_pkg
    sys.modules["PIL.Image"] = img_mod


def _install_numpy_if_missing() -> None:
    try:
        import numpy  # noqa: F401
        return
    except ImportError:
        pass

    np_mod = types.ModuleType("numpy")

    class FakeArray:
        def __init__(self, data, dtype="float32"):
            if isinstance(data, FakeArray):
                self._data = list(data._data)
            elif isinstance(data, (list, tuple)):
                self._data = [float(x) for x in data]
            else:
                self._data = [float(data)]
            self.dtype = dtype

        def squeeze(self):
            return self

        def astype(self, dtype):
            if dtype == "int16":
                out = FakeArray(self._data, dtype="int16")
                out._int_data = [int(max(-32768, min(32767, round(x)))) for x in self._data]
                return out
            return FakeArray(self._data, dtype=dtype)

        def tobytes(self) -> bytes:
            vals = getattr(self, "_int_data", [int(x) for x in self._data])
            return struct.pack(f"<{len(vals)}h", *vals)

        def __mul__(self, other: float):
            return FakeArray([x * other for x in self._data], dtype=self.dtype)

    np_mod.ndarray = FakeArray
    np_mod.float32 = "float32"
    np_mod.int16 = "int16"
    np_mod.asarray = lambda a, dtype="float32": FakeArray(a, dtype=dtype)
    np_mod.clip = lambda a, lo, hi: FakeArray(
        [max(lo, min(hi, x)) for x in (a._data if isinstance(a, FakeArray) else a)],
        dtype="float32",
    )
    sys.modules["numpy"] = np_mod


_install_fake_torch()
_install_fake_transformers()
_install_fake_diffusers()
_install_fake_hf_hub()
_install_fake_tqdm()
_install_pil_if_missing()
_install_numpy_if_missing()
