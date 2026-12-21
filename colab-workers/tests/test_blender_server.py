"""Tests for colab-workers/blender_server.py against the fake Blender (tests/blender_doubles).

The same worker code runs against real Blender in test_blender_real_cpu.py.
"""

import asyncio
import contextlib
import hashlib
import http.client
import io
import json
import os
import shutil
import signal
import stat
import subprocess
import sys
import threading
import time
import zipfile
from pathlib import Path

import pytest

import blender_harness as bh

httpx = pytest.importorskip("httpx")
pytest.importorskip("fastapi")
pytest.importorskip("uvicorn")

pytestmark = pytest.mark.timeout(180)

MOD = bh.load_worker()
HEALTH_FIELDS = (
    "status", "loaded", "stage", "percent", "detail", "error", "resources", "busy", "active_job_id", "queue_depth",
    "instance_id", "blender_version", "cycles_device", "eevee_available", "drive_mounted", "drive_sync_pending",
    "drive_sync_state", "dirty_scene", "daemon_state", "disk_free_gb", "warmup_secs", "script_sha256",
    "token_loaded", "restored_from",
)


# ------------------------------------------------------------------ fixtures
@pytest.fixture
def env(tmp_path, monkeypatch):
    e = bh.Env(tmp_path)
    monkeypatch.setenv("FAKE_BLENDER_CONTROL", str(e.control))
    yield e
    e.cleanup()


@pytest.fixture
def fake_bin(env):
    return bh.make_fake_blender(env.bin_dir)


@pytest.fixture
def make_worker(env, fake_bin):
    started = []

    def _make(start=True, **kw):
        w = bh.InProcessWorker(env, kw.pop("blender_bin", fake_bin), **kw)
        started.append(w)
        if start:
            w.start()
        return w

    yield _make
    for w in started:
        w.stop()


@pytest.fixture
def worker(make_worker):
    return make_worker()


def _fake_blend(path: Path, names=("Cube",), marker=None):
    doc = {"fake_blend": 1, "objects": [{"name": n, "type": "MESH", "location": [0, 0, 0]} for n in names], "camera": None}
    if marker:
        doc["autoexec_marker"] = str(marker)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(doc))


def _names(w):
    return w.run("exec", {"code": "import bpy\nRESULT = sorted(o.name for o in bpy.data.objects)"})["result"]["value"]


# ------------------------------------------------------------------ CLI contract (kept from the stub)
def test_cli_accepts_every_flag_the_dashboard_launch_passes():
    args = MOD.parse_args(
        [
            "--host", "127.0.0.1", "--port", "8000", "--model", "blender/5.2.5",
            "--cache-dir", "/content/drive/MyDrive/cache/hf",
            "--token-file", "/run/colab-blender/token", "--token-upload", "/run/colab-blender/token.upload",
        ]
    )
    assert args.port == 8000
    assert args.model == "blender/5.2.5"
    assert args.token_file == "/run/colab-blender/token"
    assert args.token_upload == "/run/colab-blender/token.upload"


def test_test_hooks_are_ignored_without_test_mode():
    args = MOD.parse_args([])
    hooks = {"BLENDER_BIN": "/evil/blender", "BLENDER_CONTENT_ROOT": "/tmp/x", "BLENDER_RUN_DIR": "/tmp/r", "BLENDER_DRIVE_ROOT": "/tmp/d"}
    s = MOD.Settings.from_args(args, env=hooks)
    assert s.blender_bin == "" and s.content_root == "/content" and s.run_dir == "/run/colab-blender"
    assert s.drive_root == "/content/drive/MyDrive" and not s.test_mode
    s2 = MOD.Settings.from_args(args, env={**hooks, "COLAB_BLENDER_TEST_MODE": "1"})
    assert s2.blender_bin == "/evil/blender" and s2.content_root == "/tmp/x"
    assert s2.token_file == "/tmp/r/token" and s2.token_upload == "/tmp/r/token.upload"


def test_release_table_pins_both_lts_builds():
    assert MOD.BLENDER_RELEASES["5.2.5"] == (
        "https://download.blender.org/release/Blender5.2/blender-5.2.5-linux-x64.tar.xz",
        384243164,
        "6a93f1316ea794dec3027129fbc05f48b368184be25a8f993dd0301a6020a204",
    )
    assert MOD.BLENDER_RELEASES["4.5.17"] == (
        "https://download.blender.org/release/Blender4.5/blender-4.5.17-linux-x64.tar.xz",
        377826816,
        "b7d09d1aa7c346fed1e56390e815dbf1589d47324734fbad9e2007fe75ca0b8d",
    )
    assert MOD.parse_model_version("blender/4.5.17") == "4.5.17"
    with pytest.raises(MOD.BootError):
        MOD.parse_model_version("blender/4.5.9")


# ------------------------------------------------------------------ Python 3.11 (Blender 4.5 embeds 3.11)
def _python311():
    cands = [shutil.which("python3.11")]
    uv_root = Path.home() / ".local/share/uv/python"
    if uv_root.is_dir():
        cands += [str(p) for p in sorted(uv_root.glob("cpython-3.11*/bin/python3.11"))]
    return next((c for c in cands if c and os.access(c, os.X_OK)), None)


def test_daemon_and_batch_expr_are_python_311_compatible(tmp_path):
    import ast

    sources = {"daemon.py": MOD.DAEMON_SOURCE, "expr.py": MOD.build_batch_expr({"samples": 4})}
    for name, src in sources.items():
        ast.parse(src, filename=name, feature_version=(3, 11))
    py311 = _python311()
    if py311 is None:
        pytest.skip("python3.11 not installed; ast feature_version check only")
    for name, src in sources.items():
        (tmp_path / name).write_text(src)
        subprocess.run([py311, "-m", "py_compile", str(tmp_path / name)], check=True)


# ------------------------------------------------------------------ path sandbox (S8) and frames (F7)
@pytest.mark.parametrize(
    "bad",
    ["", "/abs", "~/x", "C:x", "a//b", "a/./b", "a/../b", "..", ".", "a\\b", "a\x00b", "a\nb", "a/", "x" * 1025],
)
def test_validate_relpath_rejects(bad):
    with pytest.raises(MOD.ApiError) as ei:
        MOD.validate_relpath(bad)
    assert ei.value.code == "path_invalid"


def test_validate_relpath_write_rules():
    assert MOD.validate_relpath("a/b.blend", for_write=True) == "a/b.blend"
    assert MOD.validate_relpath(".autosave.blend") == ".autosave.blend"
    assert MOD.validate_relpath(".restore.blend", for_write=True) == ".restore.blend"
    for bad in (".hidden", "a/.b", ".x/y"):
        with pytest.raises(MOD.ApiError):
            MOD.validate_relpath(bad, for_write=True)


def test_resolve_in_root_blocks_symlink_escape(tmp_path):
    root = tmp_path / "root"
    root.mkdir()
    outside = tmp_path / "outside"
    outside.mkdir()
    (root / "link").symlink_to(outside)
    with pytest.raises(MOD.ApiError) as ei:
        MOD.resolve_in_root(str(root), "link/secret")
    assert ei.value.code == "path_forbidden"
    assert MOD.resolve_in_root(str(root), "ok/file").endswith("ok/file")


def test_drive_predicate_needs_a_mount(tmp_path):
    drive = tmp_path / "drive" / "MyDrive"
    drive.mkdir(parents=True)
    # The directory exists (e.g. pre-created) but nothing is mounted -> not mounted.
    assert MOD.is_drive_mounted(str(drive)) is False
    assert MOD.is_drive_mounted(str(drive), override=True) is True
    assert MOD.is_drive_mounted(str(tmp_path / "missing"), override=True) is False


@pytest.mark.parametrize(
    "spec,blender,frames",
    [("1-3,5", "1..3,5", [1, 2, 3, 5]), ("7", "7", [7]), ("1-60", "1..60", list(range(1, 61))), ("2-2,2", "2..2,2", [2])],
)
def test_parse_frames_converts_to_blender_syntax(spec, blender, frames):
    assert MOD.parse_frames(spec) == (blender, frames)


@pytest.mark.parametrize("bad", ["1;rm", "-1", "1..2", "1 - 2", "", " 1", "1-", "3-1", "1,,2", "a", "0-10000", "1234567", None, 5])
def test_parse_frames_rejects(bad):
    with pytest.raises(MOD.ApiError) as ei:
        MOD.parse_frames(bad)
    assert ei.value.code == "frames_invalid"


def test_parse_frames_accepts_exactly_the_limit():
    assert len(MOD.parse_frames("1-10000")[1]) == 10000


def test_png_trailer_check(tmp_path):
    import importlib

    sys.path.insert(0, str(bh.DOUBLES))
    try:
        fake_bpy = importlib.import_module("bpy")
    finally:
        sys.path.remove(str(bh.DOUBLES))
    good = tmp_path / "good.png"
    good.write_bytes(fake_bpy.png_bytes())
    cut = tmp_path / "cut.png"
    cut.write_bytes(fake_bpy.png_bytes()[:-5])
    empty = tmp_path / "empty.png"
    empty.write_bytes(b"")
    assert MOD.png_is_complete(str(good))
    assert not MOD.png_is_complete(str(cut))
    assert not MOD.png_is_complete(str(empty))
    sys.modules.pop("bpy", None)


# ------------------------------------------------------------------ download pins (S12)
class _Resp(io.BytesIO):
    def __init__(self, data, length=None):
        super().__init__(data)
        self.headers = {"Content-Length": str(len(data) if length is None else length)}


def test_size_is_checked_before_sha(tmp_path, monkeypatch):
    f = tmp_path / "a.tar.xz"
    f.write_bytes(b"x" * 10)

    def boom(*a, **k):
        raise AssertionError("sha256 must not run when the size is wrong")

    monkeypatch.setattr(MOD.hashlib, "sha256", boom)
    with pytest.raises(MOD.BootError, match="size mismatch"):
        MOD.verify_release_file(str(f), 11, "00" * 32)


def test_sha_mismatch_is_rejected(tmp_path):
    f = tmp_path / "a.tar.xz"
    f.write_bytes(b"x" * 10)
    with pytest.raises(MOD.BootError, match="SHA-256 mismatch"):
        MOD.verify_release_file(str(f), 10, "00" * 32)
    MOD.verify_release_file(str(f), 10, hashlib.sha256(b"x" * 10).hexdigest())


def test_download_rejects_wrong_length_and_overlong_body(tmp_path):
    dest = tmp_path / "dl.part"
    with pytest.raises(MOD.BootError):
        MOD.download_release("https://download.blender.org/x", 5, str(dest), opener=lambda u, t: _Resp(b"12345", length=6))
    assert not dest.exists()
    with pytest.raises(MOD.BootError):
        MOD.download_release("https://download.blender.org/x", 5, str(dest), opener=lambda u, t: _Resp(b"123456", length=5))
    assert not dest.exists()
    MOD.download_release("https://download.blender.org/x", 5, str(dest), opener=lambda u, t: _Resp(b"12345"))
    assert dest.read_bytes() == b"12345"
    assert stat.S_IMODE(dest.stat().st_mode) == 0o600


def test_download_host_and_redirects_are_pinned():
    with pytest.raises(MOD.BootError):
        MOD._default_opener("http://download.blender.org/x", 1)
    with pytest.raises(MOD.BootError):
        MOD._default_opener("https://evil.example/x", 1)
    handler = MOD._SameHostRedirect()
    with pytest.raises(MOD.BootError):
        handler.redirect_request(None, None, 302, "Found", {}, "https://mirror.example/blender.tar.xz")


def test_apt_installs_only_mapped_packages(monkeypatch):
    pkgs, unknown = MOD.apt_packages_for(["libX11.so.6", "libEGL.so.1", "libweird.so.3", "libX11.so.6"])
    assert pkgs == ["libx11-6", "libegl1"] and unknown == ["libweird.so.3"]
    with pytest.raises(MOD.BootError):
        MOD.apt_install(["libx11-6", "evil; rm -rf /"])


def test_sha_mismatch_puts_the_boot_error_in_health(make_worker, monkeypatch):
    calls = []

    def fake_download(url, size, dest, progress=None, opener=None):
        calls.append(url)
        with open(dest, "wb") as fh:
            fh.write(b"\0" * size)

    monkeypatch.setattr(MOD, "BLENDER_RELEASES", {"5.2.5": ("https://download.blender.org/x.tar.xz", 64, "00" * 32)})
    monkeypatch.setattr(MOD, "download_release", fake_download)
    w = make_worker(start=False, blender_bin="")
    w.start(wait_ready=False)
    assert bh.wait_until(lambda: w.health()["stage"] == "error", 20)
    h = w.health()
    assert h["status"] == "error" and h["loaded"] is False
    assert "SHA-256 mismatch" in h["error"]
    assert calls == ["https://download.blender.org/x.tar.xz"]
    assert not list(Path(w.settings.content_root).glob("*.part"))


def test_unsupported_version_is_a_permanent_boot_error(make_worker):
    w = make_worker(start=False, blender_bin="", model="blender/9.9.9")
    w.start(wait_ready=False)
    assert bh.wait_until(lambda: w.health()["stage"] == "error", 20)
    assert "Unsupported Blender version" in w.health()["error"]


# ------------------------------------------------------------------ health + auth (S1)
def test_health_contract_is_open_and_path_free(worker, env):
    r = httpx.get(worker.url + "/health")
    assert r.status_code == 200
    h = r.json()
    for key in HEALTH_FIELDS:
        assert key in h, key
    assert h["status"] == "ok" and h["loaded"] is True and h["stage"] == "ready" and h["error"] is None
    assert h["eevee_available"] is False and h["token_loaded"] is True
    assert h["daemon_state"] == "ready" and h["cycles_device"] == "CPU" and h["blender_version"] == "5.2.5"
    assert h["script_sha256"] == hashlib.sha256(bh.WORKER.read_bytes()).hexdigest()
    assert str(env.base) not in json.dumps(h) and bh.TOKEN not in json.dumps(h)


def test_auth_rules(worker):
    url = worker.url + "/v1/blender/scene"
    assert httpx.get(url).status_code == 401
    assert httpx.get(url, headers={"Authorization": "Bearer bwt-wrong"}).json()["error"]["code"] == "unauthorized"
    r = httpx.get(url, headers={**worker.headers, "Origin": "http://127.0.0.1:18004"})
    assert r.status_code == 403 and r.json()["error"]["code"] == "origin_forbidden"
    # No Host allowlist on the worker: the SSH tunnel and the HTTPS proxy show different hosts.
    assert httpx.get(url, headers={**worker.headers, "Host": "127.0.0.1:18004"}).status_code == 200
    assert httpx.get(url, headers={**worker.headers, "Host": "proxy.colab.example"}).status_code == 200
    # Auth runs before body parsing: an unauthenticated garbage body is 401, not 400.
    r = httpx.post(worker.url + "/v1/blender/jobs", content=b"{not json", headers={"Content-Type": "application/json"})
    assert r.status_code == 401


def test_token_missing_fails_closed_then_upload_unlocks(make_worker, env):
    w = make_worker(start=False, token=None)
    w.start(wait_ready=False)
    assert bh.wait_until(lambda: w.health()["loaded"], 30)
    r = httpx.get(w.url + "/v1/blender/scene", headers={"Authorization": "Bearer " + bh.TOKEN})
    assert r.status_code == 503 and r.json()["error"] == {"code": "token_missing", "message": r.json()["error"]["message"], "retryable": True}
    assert httpx.get(w.url + "/health").json()["token_loaded"] is False
    bh.write_token_upload(w.settings.token_upload, bh.TOKEN)
    w.token = bh.TOKEN
    assert bh.wait_until(lambda: httpx.get(w.url + "/v1/blender/scene", headers=w.headers).status_code == 200, 2)


def test_token_upload_is_moved_private_and_rotates(worker):
    s = worker.settings
    assert not os.path.exists(s.token_upload)
    assert Path(s.token_file).read_text() == bh.TOKEN
    assert stat.S_IMODE(os.stat(s.token_file).st_mode) == 0o600
    assert bh.is_private_dir(os.path.dirname(s.token_file))
    new = "bwt-" + "cd" * 32
    t0 = time.monotonic()
    bh.write_token_upload(s.token_upload, new)
    url = worker.url + "/v1/blender/scene"
    assert bh.wait_until(lambda: httpx.get(url, headers={"Authorization": "Bearer " + new}).status_code == 200, 1.0)
    assert time.monotonic() - t0 <= 1.0
    assert httpx.get(url, headers=worker.headers).status_code == 401
    assert not os.path.exists(s.token_upload)


def test_world_readable_token_upload_is_rewritten_private(tmp_path):
    # M0 check 1b: `colab upload` lands the file as root 0644; the worker must rewrite it 0600.
    run = tmp_path / "run"
    store = MOD.TokenStore(str(run / "token"), str(run / "token.upload"))
    os.makedirs(run, mode=0o700)
    up = run / "token.upload"
    up.write_text(bh.TOKEN)
    os.chmod(up, 0o644)
    store.poll()
    assert not up.exists()
    assert stat.S_IMODE(os.stat(run / "token").st_mode) == 0o600
    assert (run / "token").read_text() == bh.TOKEN
    assert store.check("Bearer " + bh.TOKEN)


def test_symlinked_token_upload_is_not_followed(worker, tmp_path):
    s = worker.settings
    evil = tmp_path / "evil-token"
    evil.write_text("bwt-" + "ee" * 32)
    os.symlink(evil, s.token_upload)
    assert bh.wait_until(lambda: not os.path.lexists(s.token_upload), 2)
    url = worker.url + "/v1/blender/scene"
    assert httpx.get(url, headers={"Authorization": "Bearer bwt-" + "ee" * 32}).status_code == 401
    assert httpx.get(url, headers=worker.headers).status_code == 200
    assert evil.exists()


def test_token_store_rejects_symlinked_token_file(tmp_path):
    real = tmp_path / "real"
    real.write_text("bwt-x")
    link = tmp_path / "token"
    link.symlink_to(real)
    store = MOD.TokenStore(str(link), str(tmp_path / "upload"))
    store.poll()
    assert store.token is None


# ------------------------------------------------------------------ request validation
def test_request_validation_uses_the_error_envelope(worker):
    with worker.client() as c:
        r = c.post("/v1/blender/jobs", json={"type": "exec", "params": {"code": "x=1"}, "timeout_secs": 999999})
        assert r.status_code == 400 and r.json()["error"]["code"] == "invalid_request"
        assert c.post("/v1/blender/jobs", json={"type": "nope"}).status_code == 400
        assert c.post("/v1/blender/jobs", json={"type": "exec", "params": "x"}).status_code == 400
        assert c.post("/v1/blender/jobs", content=b"[1]").status_code == 400
        r = c.post("/v1/blender/jobs", json={"type": "render", "params": {"engine": "eevee"}})
        assert r.status_code == 422 and r.json()["error"]["code"] == "engine_unavailable"
        r = c.post("/v1/blender/jobs", json={"type": "export", "params": {"format": "gltf"}})
        assert r.status_code == 422 and r.json()["error"]["code"] == "format_unsupported"
        r = c.post("/v1/blender/jobs", json={"type": "preview", "params": {"res": [8, 8]}})
        assert r.status_code == 400
        r = c.get("/v1/blender/nope")
        assert r.status_code == 404 and r.json()["error"]["code"] == "not_found"
        r = c.get("/v1/blender/jobs/does-not-exist")
        assert r.status_code == 404 and r.json()["error"]["code"] == "job_not_found"
        r = c.post("/v1/blender/flush", json={"timeout_secs": 999})
        assert r.status_code == 400
        r = c.post("/v1/blender/jobs", json={"type": "exec", "params": {"code": "x" * (4 * 1024 * 1024 + 1)}})
        assert r.status_code == 413 and r.json()["error"]["code"] == "payload_too_large"
        # wait_secs is clamped to 55, not rejected.
        r = c.post("/v1/blender/jobs", json={"type": "exec", "params": {"code": "RESULT=1"}, "wait_secs": 999})
        assert r.status_code == 200


def test_insufficient_storage(make_worker):
    worker = make_worker(refresh_secs=3600, disk_min_free_bytes=2048)
    worker.runtime.disk_free = 1024
    r = worker.submit("exec", {"code": "RESULT=1"})
    assert r.status_code == 507 and r.json()["error"]["code"] == "insufficient_storage"


# ------------------------------------------------------------------ queue, long-poll, idempotency
def test_long_poll_200_when_done_202_while_running(worker):
    r = worker.submit("exec", {"code": "RESULT = 41 + 1"}, wait=10)
    assert r.status_code == 200 and r.json()["status"] == "succeeded" and r.json()["result"]["value"] == 42
    r = worker.submit("exec", {"code": "import time\ntime.sleep(1.5)\nRESULT='late'"}, wait=0.2)
    assert r.status_code == 202 and r.json()["status"] in ("queued", "running")
    job_id = r.json()["job_id"]
    with worker.client() as c:
        r2 = c.get(f"/v1/blender/jobs/{job_id}", params={"wait_secs": 10})
    assert r2.status_code == 200 and r2.json()["result"]["value"] == "late"
    assert r2.json()["instance_id"] == worker.health()["instance_id"]


def test_client_request_id_is_idempotent(worker):
    body = {"code": "import bpy\nbpy.ops.mesh.primitive_cube_add()\nRESULT=len(bpy.data.objects)"}
    a = worker.submit("exec", body, wait=10, client_request_id="req-1").json()
    b = worker.submit("exec", body, wait=10, client_request_id="req-1").json()
    assert a["job_id"] == b["job_id"] and b["result"]["value"] == 4
    assert _names(worker).count("Cube.001") == 1


def test_fifo_order_and_queue_full(worker):
    first = worker.submit("exec", {"code": "import time\ntime.sleep(1.0)\nRESULT=0"}).json()
    assert bh.wait_until(lambda: worker.health()["busy"], 5)
    ids = [worker.submit("exec", {"code": f"RESULT={i}"}).json()["job_id"] for i in range(1, 17)]
    assert worker.health()["queue_depth"] == 16
    r = worker.submit("exec", {"code": "RESULT=99"})
    assert r.status_code == 429 and r.json()["error"]["code"] == "queue_full" and r.json()["error"]["retryable"] is True
    with worker.client() as c:
        jobs = [c.get(f"/v1/blender/jobs/{j}", params={"wait_secs": 30}).json() for j in [first["job_id"], *ids]]
    assert [j["result"]["value"] for j in jobs] == list(range(17))
    starts = [j["started_at"] for j in jobs]
    assert starts == sorted(starts)
    assert worker.health()["queue_depth"] == 0


def test_cancel_queued_job(worker):
    worker.submit("exec", {"code": "import time\ntime.sleep(1.0)"})
    queued = worker.submit("exec", {"code": "RESULT=1"}).json()
    with worker.client() as c:
        r = c.delete(f"/v1/blender/jobs/{queued['job_id']}")
        assert r.status_code == 200 and r.json()["status"] == "cancelled"
        assert c.delete(f"/v1/blender/jobs/{queued['job_id']}").status_code == 200


# ------------------------------------------------------------------ exec semantics
def test_exec_args_result_errors_and_health_error_stays_null(worker):
    j = worker.run("exec", {"code": "print('hello')\nRESULT = {'got': ARGS['x'] * 2}", "args": {"x": 21}})
    assert j["status"] == "succeeded" and j["result"]["value"] == {"got": 42} and "hello" in j["stdout"]
    j = worker.run("exec", {"code": "raise ValueError('boom')"})
    assert j["status"] == "failed" and j["error"]["code"] == "bpy_error" and "boom" in j["error"]["traceback"]
    j = worker.run("exec", {"code": "import sys\nsys.exit(3)"})
    assert j["status"] == "failed" and "SystemExit" in j["error"]["message"]
    j = worker.run("exec", {"code": "RESULT = object()"})
    assert j["status"] == "succeeded" and j["result"]["value"] is None and "value_error" in j["result"]
    h = worker.health()
    assert h["error"] is None and h["status"] == "ok" and h["loaded"] is True


def test_quit_blender_does_not_stop_the_daemon(worker):
    pid = worker.daemon_pid()
    j = worker.run("exec", {"code": "import bpy\nRESULT = list(bpy.ops.wm.quit_blender())"})
    assert j["status"] == "succeeded"
    assert worker.run("exec", {"code": "RESULT=1"})["result"]["value"] == 1
    assert worker.daemon_pid() == pid


def test_long_output_does_not_break_ipc(worker):
    j = worker.run("exec", {"code": "import sys\nsys.stdout.write('y' * 300000 + '\\n')\nRESULT='ok'"})
    assert j["status"] == "succeeded" and j["result"]["value"] == "ok"
    assert j["output_truncated"] is True
    assert 256 * 1024 <= len(j["stdout"]) <= 256 * 1024 + 16 * 1024 + 100
    assert worker.run("exec", {"code": "RESULT=2"})["result"]["value"] == 2


def test_daemon_stdout_and_stderr_go_to_the_log_file(worker):
    pid = worker.daemon_pid()
    log = os.path.realpath(os.path.join(worker.settings.logs_dir, "daemon.log"))
    assert bh.fd_target(pid, 1) == log and bh.fd_target(pid, 2) == log


def test_secrets_are_scrubbed_from_the_daemon_env(make_worker, monkeypatch):
    monkeypatch.setenv("HF_TOKEN", "hf_secret_value")
    monkeypatch.setenv("HUGGING_FACE_HUB_TOKEN", "hf_secret_value")
    monkeypatch.setenv("BLENDER_WORKER_TOKEN", "bwt-leak")
    w = make_worker()
    code = "import os\nRESULT={'hf': os.environ.get('HF_TOKEN'), 'hub': os.environ.get('HUGGING_FACE_HUB_TOKEN'), 'bwt': os.environ.get('BLENDER_WORKER_TOKEN'), 'xdg': os.environ.get('XDG_CACHE_HOME')}"
    v = w.run("exec", {"code": code})["result"]["value"]
    assert v == {"hf": None, "hub": None, "bwt": None, "xdg": os.path.join(w.settings.content_root, ".cache")}
    environ = bh.process_environ(w.daemon_pid())
    assert b"hf_secret_value" not in environ and b"bwt-leak" not in environ


# ------------------------------------------------------------------ timeouts, cancellation, restore
def test_exec_timeout_kills_restarts_and_restores_autosave(worker):
    assert worker.run("exec", {"code": "import bpy\nbpy.ops.mesh.primitive_cube_add()"})["status"] == "succeeded"
    pid = worker.daemon_pid()
    j = worker.run("exec", {"code": "while True:\n    pass"}, timeout_secs=1)
    assert j["status"] == "timed_out" and j["error"]["code"] == "timed_out"
    assert j["scene_restored_from"] and j["scene_restored_from"].startswith("autosave@")
    assert worker.daemon_pid() != pid and not bh.process_alive(pid)
    assert "Cube.001" in _names(worker)
    h = worker.health()
    assert h["error"] is None and h["daemon_state"] == "ready" and h["restored_from"].startswith("autosave@")


def test_render_cancel_uses_one_sigint_then_restarts(worker, env):
    env.set_control(render_secs=30)
    pid = worker.daemon_pid()
    job = worker.submit("preview", {"res": [32, 32], "samples": 1000}).json()
    with worker.client() as c:
        assert bh.wait_until(lambda: c.get(f"/v1/blender/jobs/{job['job_id']}").json()["status"] == "running", 5)
        assert bh.wait_until(lambda: c.get(f"/v1/blender/jobs/{job['job_id']}").json()["progress"].get("unit") == "sample", 5)
        r = c.delete(f"/v1/blender/jobs/{job['job_id']}")
        assert r.status_code == 202 and r.json() == {"job_id": job["job_id"], "status": "cancelling"}
        done = c.get(f"/v1/blender/jobs/{job['job_id']}", params={"wait_secs": 20}).json()
    assert done["status"] == "cancelled"
    # The interrupted daemon is tainted (a 2nd SIGINT would exit(2)) -> it was replaced.
    assert bh.wait_until(lambda: worker.daemon_pid() not in (None, pid) and worker.health()["daemon_state"] == "ready", 10)
    pid2 = worker.daemon_pid()
    # A second cancel goes to the fresh daemon and is again a clean single-SIGINT cancel.
    job2 = worker.submit("preview", {"res": [32, 32], "samples": 1000}).json()
    with worker.client() as c:
        assert bh.wait_until(lambda: c.get(f"/v1/blender/jobs/{job2['job_id']}").json()["status"] == "running", 5)
        time.sleep(0.2)
        c.delete(f"/v1/blender/jobs/{job2['job_id']}")
        done2 = c.get(f"/v1/blender/jobs/{job2['job_id']}", params={"wait_secs": 20}).json()
    assert done2["status"] == "cancelled"
    assert bh.wait_until(lambda: worker.daemon_pid() not in (None, pid2), 10)
    env.set_control()
    assert worker.run("exec", {"code": "RESULT=3"})["result"]["value"] == 3


def test_render_that_ignores_sigint_is_killed_after_the_grace(worker, env):
    env.set_control(mode="hang")
    pid = worker.daemon_pid()
    job = worker.submit("preview", {"res": [16, 16], "samples": 1}).json()
    with worker.client() as c:
        assert bh.wait_until(lambda: c.get(f"/v1/blender/jobs/{job['job_id']}").json()["status"] == "running", 5)
        # /health stays a snapshot while the daemon hangs.
        for _ in range(10):
            t0 = time.monotonic()
            assert httpx.get(worker.url + "/health").status_code == 200
            assert time.monotonic() - t0 < 0.1
        c.delete(f"/v1/blender/jobs/{job['job_id']}")
        env.set_control()
        done = c.get(f"/v1/blender/jobs/{job['job_id']}", params={"wait_secs": 30}).json()
    assert done["status"] == "cancelled"
    assert not bh.process_alive(pid)
    assert worker.run("exec", {"code": "RESULT=4"})["result"]["value"] == 4


def test_daemon_crash_fails_the_job_and_recovers(worker):
    worker.run("exec", {"code": "import bpy\nbpy.ops.mesh.primitive_cube_add()"})
    j = worker.run("exec", {"code": "import os\nos._exit(9)"})
    assert j["status"] == "failed" and j["error"]["code"] == "daemon_crashed"
    assert j["scene_restored_from"].startswith("autosave@")
    assert "Cube.001" in _names(worker)
    assert worker.health()["error"] is None


def test_crash_loop_breaker_quarantines_autosave(worker):
    worker.run("exec", {"code": "import bpy\nbpy.ops.mesh.primitive_cube_add()"})
    for _ in range(3):
        assert worker.run("exec", {"code": "import os\nos._exit(9)"})["error"]["code"] == "daemon_crashed"
    h = worker.health()
    assert h["daemon_state"] == "degraded" and h["error"] is None and h["status"] == "ok" and h["loaded"] is True
    q = Path(worker.settings.quarantine_dir)
    assert q.is_dir() and any(p.name.startswith("autosave.blend") for p in q.iterdir())
    assert not os.path.exists(worker.settings.autosave)
    assert _names(worker) == ["Camera", "Cube", "Light"]


def test_deliberate_restarts_never_trip_the_crash_loop_breaker(worker):
    worker.run("exec", {"code": "import bpy\nbpy.ops.mesh.primitive_cube_add()"})
    for _ in range(4):
        j = worker.run("exec", {"code": "while True:\n    pass"}, timeout_secs=1)
        assert j["status"] == "timed_out"
    h = worker.health()
    assert h["daemon_state"] == "ready" and "Cube.001" in _names(worker)
    assert os.path.exists(worker.settings.autosave) and not os.path.exists(worker.settings.quarantine_dir)


def test_batch_flush_syncs_drive_outputs_as_unverified(worker, env):
    _fake_blend(env.drive / "s.blend")
    j = worker.run("batch", {"blend": "drive:s.blend", "out": "drive:frames", "frames": "1-20"})
    assert j["status"] == "succeeded"
    assert all((env.drive / "frames" / f"frame_{n:04d}.png").is_file() for n in range(1, 21))
    with worker.client() as c:
        r = c.post("/v1/blender/flush", json={"timeout_secs": 5})
    assert r.status_code == 200
    assert r.json()["drive_sync_pending"] is False
    assert r.json()["drive_sync_state"] == "unverified"


def test_orphan_outputs_expire_by_mtime(make_worker):
    w = make_worker(output_retention_secs=1.0)
    orphan = Path(w.settings.outputs) / "cbp-obj-dead"
    orphan.mkdir()
    (orphan / "model.obj").write_text("o x")
    stale = Path(w.settings.outputs) / "cancelled.png"
    stale.write_bytes(b"x")
    assert bh.wait_until(lambda: not orphan.exists() and not stale.exists(), 5)


def test_boot_restore_loads_the_autosave_and_marks_dirty(make_worker, env):
    _fake_blend(env.workspace / ".autosave.blend", names=("Cube", "Restored"))
    w = make_worker()
    h = w.health()
    assert h["restored_from"] and h["restored_from"].startswith("autosave@")
    assert h["dirty_scene"] is True and h["drive_sync_state"] == "unsaved"
    assert "Restored" in _names(w)


def test_corrupt_autosave_is_quarantined_and_factory_scene_used(make_worker, env):
    (env.workspace).mkdir(parents=True, exist_ok=True)
    (env.workspace / ".autosave.blend").write_bytes(b"garbage")
    w = make_worker()
    h = w.health()
    assert h["restored_from"] is None and h["error"] is None
    assert any(Path(w.settings.quarantine_dir).iterdir())
    assert _names(w) == ["Camera", "Cube", "Light"]


def test_autosave_that_aborts_blender_on_load_is_quarantined(make_worker, env):
    _fake_blend(env.workspace / ".autosave.blend", names=("Cube",))
    env.set_control(mode="abort_on_load")
    w = make_worker()
    env.set_control()
    h = w.health()
    assert h["error"] is None and h["loaded"] is True and h["restored_from"] is None
    assert any(Path(w.settings.quarantine_dir).iterdir())


def test_autosave_and_deps_are_written_after_mutating_ops(worker):
    s = worker.settings
    assert not os.path.exists(s.autosave)
    worker.run("exec", {"code": "RESULT=1"})
    assert os.path.exists(s.autosave) and json.loads(Path(s.autosave_deps).read_text())["blend_paths"] == []
    first = os.path.getmtime(s.autosave)
    time.sleep(0.02)
    worker.run("exec", {"code": "RESULT=2"})
    assert os.path.exists(s.autosave_prev) and os.path.getmtime(s.autosave) >= first
    assert not os.path.exists(os.path.join(s.workspace, ".autosave.tmp.blend"))


# ------------------------------------------------------------------ snapshot + dirty/drive state
def test_snapshot_is_updated_synchronously_at_job_end(worker):
    r = worker.submit("exec", {"code": "RESULT=1"}, wait=10)
    assert r.json()["status"] == "succeeded"
    h = worker.health()
    assert h["dirty_scene"] is True and h["busy"] is False and h["active_job_id"] is None


def test_drive_save_flush_and_dirty_transitions(worker, env):
    worker.run("exec", {"code": "import bpy\nbpy.ops.mesh.primitive_cube_add()"})
    j = worker.run("save", {"target": "drive:proj/scene"})
    assert j["status"] == "succeeded" and j["result"]["path"] == "drive:proj/scene.blend"
    local = env.drive / "proj" / "scene.blend"
    assert local.is_file()
    h = worker.health()
    assert h["drive_sync_pending"] is True and h["drive_sync_state"] == "pending" and h["dirty_scene"] is True
    with worker.client() as c:
        r = c.post("/v1/blender/flush", json={"timeout_secs": 5})
    assert r.status_code == 200 and r.json() == {"drive_sync_pending": False, "drive_sync_state": "unverified", "dirty_scene": True}
    h = worker.health()
    assert h["dirty_scene"] is True and h["drive_sync_state"] == "unverified"
    worker.run("exec", {"code": "RESULT=1"})
    assert worker.health()["dirty_scene"] is True and worker.health()["drive_sync_state"] == "unsaved"
    # Saving to the workspace does not clean the scene (the workspace dies with the VM).
    worker.run("save", {"target": "local-copy"})
    assert worker.health()["dirty_scene"] is True


def test_drivefs_flush_is_unverified_and_keeps_the_scene_dirty(worker):
    worker.run("exec", {"code": "RESULT=1"})
    worker.run("save", {"target": "drive:a"})
    with worker.client() as c:
        r = c.post("/v1/blender/flush", json={"timeout_secs": 2})
    assert r.status_code == 200
    assert r.json() == {"drive_sync_pending": False, "drive_sync_state": "unverified", "dirty_scene": True}


def test_drive_ops_need_a_mounted_drive(make_worker, env):
    w = make_worker(drive_mounted=False)
    r = w.submit("save", {"target": "drive:x"})
    assert r.status_code == 412 and r.json()["error"]["code"] == "drive_not_mounted"
    with w.client() as c:
        r = c.get("/v1/blender/files", params={"root": "drive"})
        assert r.status_code == 412
        r = c.put("/v1/blender/files/a.txt", params={"root": "drive"}, content=b"x")
        assert r.status_code == 412
    assert w.health()["drive_mounted"] is False


def test_open_from_workspace_marks_dirty(worker, env):
    _fake_blend(env.workspace / "shots" / "a.blend", names=("Opened",))
    j = worker.run("open", {"source": "shots/a"})
    assert j["status"] == "succeeded" and _names(worker) == ["Opened"]
    assert worker.health()["dirty_scene"] is True
    j = worker.run("open", {"source": "missing"})
    assert j["status"] == "failed" and j["error"]["code"] == "file_not_found"


def test_gateway_restore_flow_put_then_open(worker, env):
    """Gateway `restore`: PUT .restore.blend (the one writable dot-name) then an `open` job."""
    doc = {"fake_blend": 1, "objects": [{"name": "Rescued", "type": "MESH", "location": [0, 0, 0]}], "camera": None}
    with worker.client() as c:
        r = c.put("/v1/blender/files/.restore.blend", params={"root": "workspace"}, content=json.dumps(doc).encode())
        assert r.status_code == 200
    j = worker.run("open", {"source": ".restore.blend"})
    assert j["status"] == "succeeded" and _names(worker) == ["Rescued"]


def test_rescue_can_read_the_autosave_and_deps(worker):
    worker.run("exec", {"code": "RESULT=1"})
    with worker.client() as c:
        r = c.get("/v1/blender/files/.autosave.blend", params={"root": "workspace"})
        assert r.status_code == 200 and r.content == Path(worker.settings.autosave).read_bytes()
        assert c.get("/v1/blender/files/.autosave.deps.json").json()["blend_paths"] == []


def test_scene_endpoint_and_stale_snapshot_while_busy(worker):
    with worker.client() as c:
        r = c.get("/v1/blender/scene")
        assert r.status_code == 200 and r.json()["stale"] is False
        assert r.json()["scene"]["objects_total"] == 3 and r.json()["scene"]["eevee_engine"] == "BLENDER_EEVEE"
        worker.submit("exec", {"code": "import time\ntime.sleep(1.0)"})
        assert bh.wait_until(lambda: worker.health()["busy"], 5)
        r = c.get("/v1/blender/scene")
        assert r.status_code == 200 and r.json()["stale"] is True and r.json()["scene"]["objects_total"] == 3


# ------------------------------------------------------------------ artifacts and exports
def test_preview_render_and_exports_produce_downloadable_artifacts(worker):
    with worker.client() as c:
        for job_type, params, suffix in (
            ("preview", {"res": [32, 32], "samples": 2}, ".png"),
            ("render", {"res": [32, 32], "samples": 2, "frame": 3}, ".png"),
            ("export", {"format": "glb"}, ".glb"),
            ("export", {"format": "fbx", "selected": True}, ".fbx"),
            ("export", {"format": "stl"}, ".stl"),
            ("export", {"format": "blend"}, ".blend"),
            ("export", {"format": "obj"}, ".obj.zip"),
        ):
            j = worker.run(job_type, params)
            assert j["status"] == "succeeded", j
            art = j["artifact"]
            assert art["path"] == f"outputs/{j['job_id']}{suffix}" and art["root"] == "workspace"
            body = c.get(f"/v1/blender/files/{art['path']}", params={"root": "workspace"})
            assert body.status_code == 200 and len(body.content) == art["size"]
            assert hashlib.sha256(body.content).hexdigest() == art["sha256"]
            same = c.get(f"/v1/blender/files/{j['job_id']}{suffix}", params={"root": "outputs"})
            assert same.content == body.content
            if suffix == ".obj.zip":
                names = zipfile.ZipFile(io.BytesIO(body.content)).namelist()
                assert names == ["model.mtl", "model.obj"]
    # Render settings and the camera are restored after a preview (preview is not a mutation).
    scene = worker.run("scene")["result"]
    assert scene["camera"] == "Camera" and scene["render"]["resolution"] == [1920, 1080]
    assert worker.health()["dirty_scene"] is False


def test_preview_adds_a_temporary_camera_when_the_scene_has_none(worker):
    worker.run("reset", {"empty": True})
    worker.run("exec", {"code": "import bpy\nbpy.ops.mesh.primitive_monkey_add()"})
    j = worker.run("preview", {"res": [16, 16], "samples": 1})
    assert j["status"] == "succeeded"
    assert _names(worker) == ["Suzanne"]
    j = worker.run("render", {"res": [16, 16], "samples": 1, "auto_camera": False})
    assert j["status"] == "failed" and "no camera" in j["error"]["message"]


def test_render_progress_events_reach_the_job(worker, env):
    env.set_control(render_secs=1.5)
    job = worker.submit("render", {"res": [16, 16], "samples": 64}).json()
    with worker.client() as c:
        assert bh.wait_until(lambda: c.get(f"/v1/blender/jobs/{job['job_id']}").json()["progress"].get("unit") == "sample", 5)
        prog = c.get(f"/v1/blender/jobs/{job['job_id']}").json()["progress"]
        assert prog["phase"] == "rendering" and prog["total"] == 64
        assert c.get(f"/v1/blender/jobs/{job['job_id']}", params={"wait_secs": 20}).json()["status"] == "succeeded"


def test_artifacts_expire(make_worker):
    w = make_worker(output_retention_secs=0.5)
    j = w.run("preview", {"res": [16, 16], "samples": 1})
    path = os.path.join(w.settings.workspace, j["artifact"]["path"])
    assert os.path.exists(path)
    assert bh.wait_until(lambda: not os.path.exists(path), 5)
    with w.client() as c:
        assert c.get(f"/v1/blender/files/{j['artifact']['path']}").status_code == 404


# ------------------------------------------------------------------ files API (S8, S10)
def test_files_put_get_ls_round_trip(worker, env):
    data = os.urandom(200_000)
    with worker.client() as c:
        r = c.put("/v1/blender/files/models/a.bin", content=data)
        assert r.status_code == 200 and r.json() == {"path": "models/a.bin", "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        assert c.get("/v1/blender/files/models/a.bin").content == data
        listing = c.get("/v1/blender/files", params={"prefix": "models"}).json()
        assert [f["path"] for f in listing["files"]] == ["models/a.bin"] and listing["truncated"] is False
        assert c.get("/v1/blender/files", params={"prefix": "models/a"}).json()["files"][0]["size"] == len(data)
        r = c.put("/v1/blender/files/tex/b.png", params={"root": "drive"}, content=b"png")
        assert r.status_code == 200 and (env.drive / "tex" / "b.png").read_bytes() == b"png"
        assert worker.health()["drive_sync_pending"] is True
        assert c.get("/v1/blender/files", params={"root": "nope"}).status_code == 400
    assert not list((env.workspace / "models").glob(".upload-*"))


def test_ls_is_capped_at_1000_entries(worker, env):
    d = env.workspace / "many"
    d.mkdir(parents=True)
    for i in range(1005):
        (d / f"f{i:04d}").write_bytes(b"")
    with worker.client() as c:
        listing = c.get("/v1/blender/files", params={"prefix": "many"}).json()
    assert len(listing["files"]) == 1000 and listing["truncated"] is True


@pytest.mark.parametrize("raw", ["..%2Fjobs", "%2e%2e/x", "a%00b", "a/../../etc/passwd", "%2Fetc%2Fpasswd", "~root"])
def test_files_traversal_is_rejected(worker, raw):
    conn = http.client.HTTPConnection("127.0.0.1", worker.port, timeout=10)
    conn.request("GET", f"/v1/blender/files/{raw}?root=workspace", headers=worker.headers)
    resp = conn.getresponse()
    body = resp.read()
    assert resp.status == 400, body
    assert json.loads(body)["error"]["code"] == "path_invalid"


def test_files_symlinks_and_fifos(worker, env, tmp_path):
    secret_dir = tmp_path / "outside-secrets"
    secret_dir.mkdir()
    (secret_dir / "secret.conf").write_text("refresh_token=secret")
    os.symlink(secret_dir, env.drive / "creds")
    os.symlink(secret_dir / "secret.conf", env.drive / "conf.txt")
    os.mkfifo(env.workspace / "pipe")
    (env.workspace / "real.txt").write_text("x")
    os.symlink(env.workspace / "real.txt", env.workspace / "inside-link")
    with worker.client() as c:
        for path in ("creds/secret.conf", "conf.txt"):
            r = c.get(f"/v1/blender/files/{path}", params={"root": "drive"})
            assert r.status_code == 403 and r.json()["error"]["code"] == "path_forbidden"
        t0 = time.monotonic()
        r = c.get("/v1/blender/files/pipe")
        assert r.status_code == 400 and r.json()["error"]["code"] == "path_invalid" and time.monotonic() - t0 < 2
        # Final-component symlinks are never followed, even inside the root.
        assert c.get("/v1/blender/files/inside-link").status_code == 403
        r = c.put("/v1/blender/files/creds/evil.txt", params={"root": "drive"}, content=b"x")
        assert r.status_code == 403
        r = c.put("/v1/blender/files/inside-link", content=b"x")
        assert r.status_code == 403
        listing = c.get("/v1/blender/files", params={"root": "drive"}).json()["files"]
        assert {f["path"]: f["type"] for f in listing}["creds"] == "symlink"
    assert (secret_dir / "secret.conf").read_text() == "refresh_token=secret"


def _raw_put(port, path, headers, body=b"", close_early=False):
    import socket

    s = socket.create_connection(("127.0.0.1", port), timeout=10)
    head = f"PUT {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n" + "".join(f"{k}: {v}\r\n" for k, v in headers.items()) + "\r\n"
    s.sendall(head.encode() + body)
    if close_early:
        s.shutdown(socket.SHUT_WR)
    data = b""
    with contextlib.suppress(OSError):
        while True:
            chunk = s.recv(65536)
            if not chunk:
                break
            data += chunk
            if b"\r\n\r\n" in data and (b"content-length: 0" in data.lower() or data.endswith(b"}")):
                break
    s.close()
    status = int(data.split(b" ", 2)[1]) if data else None
    return status, data


def test_put_limits(worker, env):
    auth = worker.headers["Authorization"]
    status, data = _raw_put(worker.port, "/v1/blender/files/big.bin", {"Authorization": auth, "Content-Length": str(64 * 1024 * 1024 + 1)})
    assert status == 413 and b"payload_too_large" in data
    status, data = _raw_put(worker.port, "/v1/blender/files/chunked.bin", {"Authorization": auth, "Transfer-Encoding": "chunked"}, b"3\r\nabc\r\n0\r\n\r\n")
    assert status == 411 and b"length_required" in data
    # Body shorter than Content-Length (client gives up): no file and no temp file left behind.
    status, _ = _raw_put(worker.port, "/v1/blender/files/short.bin", {"Authorization": auth, "Content-Length": "100"}, b"x" * 10, close_early=True)
    assert bh.wait_until(lambda: not list(env.workspace.glob(".upload-*")), 3)
    assert not (env.workspace / "short.bin").exists()
    # Body longer than Content-Length: HTTP framing ends the body at the declared length, so the
    # surplus is never written. The trailing bytes form a malformed pipelined request, which
    # uvicorn may reject with 400 before the 200 response is read; either way the stored file is
    # never longer than declared.
    status, _ = _raw_put(worker.port, "/v1/blender/files/long.bin", {"Authorization": auth, "Content-Length": "5"}, b"y" * 5000)
    assert status in (200, 400)
    if status == 200:
        assert (env.workspace / "long.bin").read_bytes() == b"y" * 5
    else:
        assert not (env.workspace / "long.bin").exists()
    assert bh.wait_until(lambda: not list(env.workspace.glob(".upload-*")), 3)
    with worker.client() as c:
        r = c.put("/v1/blender/files/.hidden", content=b"x")
        assert r.status_code == 400 and r.json()["error"]["code"] == "path_invalid"
        r = c.put("/v1/blender/files/.restore.blend", content=b"x")
        assert r.status_code == 200
        r = c.put("/v1/blender/files/.restore.blend", params={"root": "drive"}, content=b"x")
        assert r.status_code == 400


# ------------------------------------------------------------------ batch
def test_batch_argv_order_and_autoexec_flag(worker):
    rt = worker.runtime
    job = MOD.Job("batch", rt.validate_params("batch", {"blend": "a.blend", "out": "frames", "frames": "1-3,5"}), 60, None, "x")
    argv = rt.batch_argv("/w/a.blend", "/w/frames", job)
    assert argv[:3] == [rt.blender_bin, "-b", "--factory-startup"] and argv[3] == "--disable-autoexec"
    assert argv[argv.index("/w/a.blend") + 1] == "--python-expr"
    assert argv[-6:] == ["-o", "/w/frames/frame_####", "-F", "PNG", "-f", "1..3,5"]
    assert argv[argv.index("--log") + 1] == "render" and argv[argv.index("--gpu-backend") + 1] == "opengl"
    job2 = MOD.Job("batch", rt.validate_params("batch", {"blend": "a", "out": "f", "frames": "1", "trust_blend_scripts": True}), 60, None, "x")
    assert "--enable-autoexec" in rt.batch_argv("/b", "/o", job2)
    expr = argv[argv.index("--python-expr") + 1]
    assert "use_placeholder = False" in expr and "use_overwrite = False" in expr and "a.blend" not in expr


def test_batch_renders_resumes_and_validates(worker, env):
    _fake_blend(env.drive / "shots" / "scene.blend")
    out = env.drive / "shots" / "frames"
    out.mkdir(parents=True)
    import importlib

    sys.path.insert(0, str(bh.DOUBLES))
    try:
        fake_bpy = importlib.import_module("bpy")
        png = fake_bpy.png_bytes(2, 2)
    finally:
        sys.path.remove(str(bh.DOUBLES))
        sys.modules.pop("bpy", None)
    (out / "frame_0001.png").write_bytes(png)
    keep_mtime = (out / "frame_0001.png").stat().st_mtime_ns
    (out / "frame_0002.png").write_bytes(png[:-12])  # killed mid-write: no IEND
    (out / "frame_0003.png").write_bytes(b"")
    j = worker.run("batch", {"blend": "drive:shots/scene.blend", "out": "drive:shots/frames", "frames": "1-3,5", "samples": 4})
    assert j["status"] == "succeeded", j
    assert j["result"]["frames_expected"] == 4 and j["result"]["frames_written"] == 4 and j["result"]["missing"] == []
    assert j["progress"]["total"] == 4 and j["progress"]["unit"] == "frame"
    assert (out / "frame_0001.png").stat().st_mtime_ns == keep_mtime  # resumed, not re-rendered
    for n in (2, 3, 5):
        assert MOD.png_is_complete(str(out / f"frame_{n:04d}.png"))
    assert not (out / "frame_0004.png").exists()
    assert "Saved:" in j["stdout"] and "@@CBP" in j["stdout"]
    assert worker.health()["drive_sync_pending"] is True
    assert not os.path.exists(worker.settings.batch_pgid_file)


def test_batch_exit0_without_frames_is_frames_missing(worker, env):
    _fake_blend(env.workspace / "s.blend")
    env.set_control(mode="exit0_no_frames")
    j = worker.run("batch", {"blend": "s.blend", "out": "frames", "frames": "1-3"})
    assert j["status"] == "failed" and j["error"]["code"] == "frames_missing" and j["error"]["missing"] == [1, 2, 3]
    assert j["result"]["returncode"] == 0


def test_batch_crash_reports_missing_frames(worker, env):
    _fake_blend(env.workspace / "s.blend")
    env.set_control(mode="crash")
    j = worker.run("batch", {"blend": "s.blend", "out": "frames", "frames": "1-3"})
    assert j["status"] == "failed" and j["error"]["missing"] == [2, 3]


def test_batch_huge_output_is_truncated(worker, env):
    _fake_blend(env.workspace / "s.blend")
    env.set_control(mode="huge_output")
    j = worker.run("batch", {"blend": "s.blend", "out": "frames", "frames": "1"})
    assert j["status"] == "succeeded" and j["output_truncated"] is True


def test_batch_autoexec_is_opt_in(worker, env, tmp_path):
    marker = tmp_path / "autoexec-ran"
    _fake_blend(env.workspace / "s.blend", marker=marker)
    assert worker.run("batch", {"blend": "s.blend", "out": "f1", "frames": "1"})["status"] == "succeeded"
    assert not marker.exists()
    assert worker.run("batch", {"blend": "s.blend", "out": "f2", "frames": "1", "trust_blend_scripts": True})["status"] == "succeeded"
    assert marker.read_text() == "ran"


def test_batch_cancel_and_sigint_ignoring_batch(worker, env):
    _fake_blend(env.workspace / "s.blend")
    env.set_control(frame_secs=5)
    job = worker.submit("batch", {"blend": "s.blend", "out": "frames", "frames": "1-50"}).json()
    with worker.client() as c:
        assert bh.wait_until(lambda: os.path.exists(worker.settings.batch_pgid_file), 5)
        pgid = int(Path(worker.settings.batch_pgid_file).read_text())
        assert c.delete(f"/v1/blender/jobs/{job['job_id']}").status_code == 202
        done = c.get(f"/v1/blender/jobs/{job['job_id']}", params={"wait_secs": 20}).json()
    assert done["status"] == "cancelled" and not bh.process_alive(pgid)
    env.set_control(mode="hang")
    job = worker.submit("batch", {"blend": "s.blend", "out": "frames2", "frames": "1"}).json()
    with worker.client() as c:
        assert bh.wait_until(lambda: os.path.exists(worker.settings.batch_pgid_file), 5)
        pgid = int(Path(worker.settings.batch_pgid_file).read_text())
        time.sleep(0.3)
        c.delete(f"/v1/blender/jobs/{job['job_id']}")
        done = c.get(f"/v1/blender/jobs/{job['job_id']}", params={"wait_secs": 20}).json()
    assert done["status"] == "cancelled" and not bh.process_alive(pgid)


def test_batch_timeout(worker, env):
    _fake_blend(env.workspace / "s.blend")
    env.set_control(frame_secs=5)
    j = worker.run("batch", {"blend": "s.blend", "out": "frames", "frames": "1-5"}, timeout_secs=1)
    assert j["status"] == "timed_out"


def test_batch_request_validation(worker):
    r = worker.submit("batch", {"blend": "drive:a.blend", "out": "drive:o", "frames": "1;rm -rf /"})
    assert r.status_code == 400 and r.json()["error"]["code"] == "frames_invalid"
    r = worker.submit("batch", {"blend": "../a.blend", "out": "o", "frames": "1"})
    assert r.status_code == 400 and r.json()["error"]["code"] == "path_invalid"
    j = worker.run("batch", {"blend": "missing.blend", "out": "o", "frames": "1"})
    assert j["status"] == "failed" and j["error"]["code"] == "file_not_found"


def test_stale_batch_process_group_is_killed_on_start(make_worker, env):
    sleeper = subprocess.Popen(["sleep", "60"], start_new_session=True)
    try:
        (env.run_dir / "batch.pgid").write_text(str(sleeper.pid))
        make_worker()
        assert bh.wait_until(lambda: sleeper.poll() is not None, 5)
        assert not (env.run_dir / "batch.pgid").exists()
    finally:
        with contextlib.suppress(OSError):
            sleeper.kill()
        sleeper.wait()


# ------------------------------------------------------------------ socket permissions (S15)
def test_socket_dir_and_socket_modes(worker):
    s = worker.settings
    assert stat.S_IMODE(os.stat(s.socket_dir).st_mode) == 0o700
    st = os.stat(s.socket_path)
    assert stat.S_ISSOCK(st.st_mode) and stat.S_IMODE(st.st_mode) == 0o600
    assert stat.S_IMODE(os.stat(s.daemon_script).st_mode) == 0o600


# ------------------------------------------------------------------ event loop never blocks (R7)
def _assert_health_fast(worker, n=20, limit=0.5):
    for _ in range(n):
        t0 = time.monotonic()
        assert httpx.get(worker.url + "/health", timeout=5).status_code == 200
        assert time.monotonic() - t0 < limit


def _in_background(fn):
    out = {}

    def run():
        try:
            out["result"] = fn()
        except Exception as exc:  # pragma: no cover - surfaced by the assert below
            out["error"] = exc

    t = threading.Thread(target=run, daemon=True)
    t.start()
    return t, out


def test_slow_os_sync_does_not_block_health(worker, monkeypatch):
    real_sync = os.sync
    started = threading.Event()

    def slow_sync():
        started.set()
        time.sleep(5)
        real_sync()

    monkeypatch.setattr(os, "sync", slow_sync)
    t, out = _in_background(lambda: httpx.post(worker.url + "/v1/blender/flush", json={}, headers=worker.headers, timeout=30))
    assert started.wait(5)
    _assert_health_fast(worker)
    t.join(30)
    assert out["result"].status_code == 200


def test_slow_drive_flush_does_not_block_health(worker, monkeypatch):
    started = threading.Event()
    release = threading.Event()

    def slow_sync():
        started.set()
        release.wait(5)

    monkeypatch.setattr(MOD.os, "sync", slow_sync)
    worker.run("exec", {"code": "RESULT=1"})
    worker.run("save", {"target": "drive:x"})
    t, out = _in_background(lambda: httpx.post(worker.url + "/v1/blender/flush", json={"timeout_secs": 5}, headers=worker.headers, timeout=30))
    assert started.wait(5)
    _assert_health_fast(worker)
    release.set()
    t.join(30)
    assert out["result"].status_code == 200
    assert out["result"].json() == {"drive_sync_pending": False, "drive_sync_state": "unverified", "dirty_scene": True}


def test_slow_drive_scandir_does_not_block_health(worker, monkeypatch):
    real_scandir = os.scandir
    started = threading.Event()

    def slow_scandir(path="."):
        started.set()
        time.sleep(5)
        return real_scandir(path)

    monkeypatch.setattr(os, "scandir", slow_scandir)
    t, out = _in_background(lambda: httpx.get(worker.url + "/v1/blender/files", params={"root": "drive"}, headers=worker.headers, timeout=30))
    assert started.wait(5)
    _assert_health_fast(worker)
    t.join(30)
    assert out["result"].status_code == 200


# ------------------------------------------------------------------ liveness (R8)
def test_daemon_start_outside_the_worker_loop_is_an_assertion(worker):
    daemon = MOD.Daemon(worker.runtime)
    with pytest.raises(AssertionError):
        asyncio.run(daemon.start(restore=False))
    with pytest.raises(AssertionError):
        MOD._assert_event_loop_thread()


def test_daemon_outlives_the_thread_that_started_it(env, fake_bin):
    settings = MOD.Settings(
        content_root=str(env.content), run_dir=str(env.run_dir), drive_root=str(env.drive), blender_bin=fake_bin,
        test_mode=True, force_cpu=True, token_file=str(env.run_dir / "token"), token_upload=str(env.run_dir / "up"),
    )
    rt = MOD.Runtime(settings)
    result = {}

    def spawn():
        loop = asyncio.new_event_loop()
        rt._loop = loop
        rt.blender_bin = fake_bin

        async def go():
            rt._prepare_dirs()
            d = MOD.Daemon(rt)
            await d.start(restore=False)
            result["pid"] = d.pid

        loop.run_until_complete(go())
        # The thread (and its loop) end without killing the daemon.

    t = threading.Thread(target=spawn)
    t.start()
    t.join(30)
    pid = result["pid"]
    try:
        time.sleep(1.0)
        assert bh.process_alive(pid)
    finally:
        os.kill(pid, signal.SIGKILL)
        os.close(rt.liveness_w)
        os.close(rt.liveness_r)


def _children(pid):
    out = subprocess.run(["ps", "-eo", "pid=,ppid="], capture_output=True, text=True, timeout=15).stdout
    kids = []
    for line in out.splitlines():
        parts = line.split()
        if len(parts) == 2 and parts[0].isdigit() and parts[1].isdigit() and int(parts[1]) == pid:
            kids.append(int(parts[0]))
    return kids


def _cmdline(pid):
    proc = Path(f"/proc/{pid}/cmdline")
    if proc.exists():
        return proc.read_bytes()
    return subprocess.run(["ps", "-o", "command=", "-p", str(pid)], capture_output=True, timeout=15).stdout


def test_worker_sigkill_takes_daemon_and_batch_down(env, fake_bin):
    _fake_blend(env.workspace / "s.blend")
    env.set_control(frame_secs=30)
    proc, url, log = bh.start_worker_subprocess(env, fake_bin)
    try:
        assert bh.wait_until(lambda: _health_or_none(url).get("loaded"), 30)
        headers = {"Authorization": "Bearer " + bh.TOKEN}
        r = httpx.post(url + "/v1/blender/jobs", json={"type": "batch", "params": {"blend": "s.blend", "out": "f", "frames": "1-3"}}, headers=headers)
        assert r.status_code == 202
        assert bh.wait_until(lambda: len(_children(proc.pid)) >= 2, 10)
        kids = _children(proc.pid)
        os.kill(proc.pid, signal.SIGKILL)
        proc.wait(5)
        t0 = time.monotonic()
        assert bh.wait_until(lambda: not any(bh.process_alive(k) for k in kids), 2.0), [_cmdline(k) for k in kids if bh.process_alive(k)]
        assert time.monotonic() - t0 <= 2.0
    finally:
        bh.stop_subprocess(proc)
        log.close()


def _health_or_none(url):
    try:
        return httpx.get(url + "/health", timeout=2).json()
    except Exception:
        return {}


def test_subprocess_worker_boots_with_test_hooks_and_prints_progress(env, fake_bin):
    proc, url, log = bh.start_worker_subprocess(env, fake_bin, {"HF_TOKEN": "hf_secret_value"})
    try:
        assert bh.wait_until(lambda: _health_or_none(url).get("loaded"), 30)
        headers = {"Authorization": "Bearer " + bh.TOKEN}
        r = httpx.post(url + "/v1/blender/jobs", json={"type": "exec", "params": {"code": "import os\nRESULT=os.environ.get('HF_TOKEN')"}, "wait_secs": 20}, headers=headers)
        assert r.json()["result"]["value"] is None
    finally:
        bh.stop_subprocess(proc)
        log.close()
    text = (env.base / "worker.log").read_text()
    assert '[COLAB_PROGRESS] {"stage": "loading_model"' in text and '[COLAB_PROGRESS] {"stage": "ready"' in text


def test_s22_user_code_finds_no_secret_in_the_worker_process_env(env, fake_bin, monkeypatch):
    """S22: launched like the dashboard does it (no HF token in the env, the worker token only via
    the upload file), root `exec` code reading the worker's /proc/<ppid>/environ finds no secret."""
    for key in ("HF_TOKEN", "HUGGING_FACE_HUB_TOKEN", "BLENDER_WORKER_TOKEN"):
        monkeypatch.delenv(key, raising=False)
    proc, url, log = bh.start_worker_subprocess(env, fake_bin)
    try:
        assert bh.wait_until(lambda: _health_or_none(url).get("loaded"), 30)
        headers = {"Authorization": "Bearer " + bh.TOKEN}
        code = (
            "import os, subprocess\n"
            "ppid = os.getppid()\n"
            "proc = f'/proc/{ppid}/environ'\n"
            "raw = open(proc, 'rb').read() if os.path.exists(proc) else subprocess.run("
            "['ps', 'eww', '-p', str(ppid), '-o', 'command='], capture_output=True).stdout\n"
            "RESULT = {'ppid_env_bytes': len(raw), 'hf': b'HF_TOKEN' in raw or b'HUGGING_FACE' in raw, "
            "'bwt': ARGS['tok'].encode() in raw or b'bwt-' in raw}"
        )
        r = httpx.post(
            url + "/v1/blender/jobs",
            json={"type": "exec", "params": {"code": code, "args": {"tok": bh.TOKEN}}, "wait_secs": 20},
            headers=headers,
        )
        v = r.json()["result"]["value"]
        assert v["ppid_env_bytes"] > 0, v
        assert v == {"ppid_env_bytes": v["ppid_env_bytes"], "hf": False, "bwt": False}
    finally:
        bh.stop_subprocess(proc)
        log.close()


def test_bare_launch_outside_a_vm_reports_a_boot_error_without_downloading(tmp_path):
    """No test mode, no /content: uvicorn binds and /health reports the failure (no 384 MB download)."""
    if os.path.exists("/content") or os.geteuid() == 0:
        pytest.skip("only meaningful on a developer machine")
    port = bh.pick_port()
    env = {k: v for k, v in os.environ.items() if not k.startswith(("BLENDER_", "COLAB_BLENDER"))}
    log = open(tmp_path / "w.log", "w")
    proc = bh.popen_tied([sys.executable, "-B", str(bh.WORKER), "--port", str(port)], env=env, stdout=log, stderr=subprocess.STDOUT)
    try:
        assert bh.wait_until(lambda: _health_or_none(f"http://127.0.0.1:{port}").get("stage") == "error", 20)
        h = _health_or_none(f"http://127.0.0.1:{port}")
        assert h["status"] == "error" and h["loaded"] is False and h["error"]
    finally:
        bh.stop_subprocess(proc)
        log.close()


def _worker_survives_its_test_process(tmp_path, sig):
    """Starts a worker from a helper process the way the tests do, ends the helper with `sig`
    before any teardown can run, and reports whether the worker is still alive afterwards."""
    port = bh.pick_port()
    helper = (
        "import os, subprocess, sys, time\n"
        f"sys.path.insert(0, {str(bh.HERE)!r})\n"
        "import blender_harness as bh\n"
        "env = {k: v for k, v in os.environ.items() if not k.startswith(('BLENDER_', 'COLAB_BLENDER'))}\n"
        f"p = bh.popen_tied([sys.executable, '-B', str(bh.WORKER), '--port', '{port}'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n"
        "print(p.pid, flush=True)\n"
        "time.sleep(120)\n"
    )
    runner = subprocess.Popen([sys.executable, "-B", "-c", helper], stdout=subprocess.PIPE, text=True)
    worker_pid = None
    try:
        worker_pid = int(runner.stdout.readline())
        assert bh.wait_until(lambda: _health_or_none(f"http://127.0.0.1:{port}").get("stage") == "error", 20)
        runner.send_signal(sig)
        runner.wait(10)
        return not bh.wait_until(lambda: not bh.process_alive(worker_pid), 5)
    finally:
        if runner.poll() is None:
            runner.kill()
            runner.wait(10)
        if worker_pid is not None:
            with contextlib.suppress(OSError):
                os.killpg(worker_pid, signal.SIGKILL)


@pytest.mark.skipif(not sys.platform.startswith("linux"), reason="PR_SET_PDEATHSIG is Linux-only")
@pytest.mark.parametrize("sig", [signal.SIGTERM, signal.SIGKILL])
def test_subprocess_worker_dies_with_a_killed_test_process(tmp_path, sig):
    """A pytest run that is terminated (timeout, Ctrl+C in a wrapper, OOM) skips its `finally`
    blocks; the subprocess workers must not stay behind listening on their random ports."""
    if os.path.exists("/content") or os.geteuid() == 0:
        pytest.skip("only meaningful on a developer machine")
    assert not _worker_survives_its_test_process(tmp_path, sig)


def test_stop_subprocess_kills_the_group_after_the_leader_exited(tmp_path):
    """The leader exiting first (crash, SIGKILL test) must not leave its group members behind."""
    pidfile = tmp_path / "child.pid"
    script = (
        "import subprocess, sys\n"
        "c = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(120)'])\n"
        f"open({str(pidfile)!r}, 'w').write(str(c.pid))\n"
    )
    proc = bh.popen_tied([sys.executable, "-B", "-c", script])
    child = None
    try:
        proc.wait(20)
        child = int(pidfile.read_text())
        assert bh.process_alive(child)
        bh.stop_subprocess(proc)
        assert bh.wait_until(lambda: not bh.process_alive(child), 5)
    finally:
        if child is not None:
            with contextlib.suppress(OSError):
                os.kill(child, signal.SIGKILL)


def test_m0_probe_script_compiles_and_has_no_secrets():
    import ast

    src = (bh.HERE / "blender_m0_probe.py").read_text()
    ast.parse(src)
    assert "colabdash-" not in src.replace("`colabdash-`", "")
    for secret in ("hf_", "sk-colab-", "refresh_token"):
        assert secret not in src
