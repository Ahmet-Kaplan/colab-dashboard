"""Mocked shell tests for run.sh startup splash, rebuild progress phases,
X11/Wayland readiness detection, fast-focus, and lock contention.

Nothing here launches the real Colab Dashboard app, pops up real GUI windows,
or inspects the developer's real processes.
"""

from __future__ import annotations

import ast
import fcntl
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parent.parent.parent
RUN_SH = REPO / "run.sh"
GUI_PIDS = REPO / "scripts" / "gui-pids.sh"

pytestmark = pytest.mark.skipif(not sys.platform.startswith("linux"), reason="Linux launcher")


def _setup_repo(tmp_path: Path) -> Path:
    root = tmp_path / "repo"
    (root / "scripts").mkdir(parents=True)
    (root / "src-tauri" / "target" / "release").mkdir(parents=True)
    (root / "ui" / "dist").mkdir(parents=True)
    (root / "ui" / "dist" / "index.html").write_text("<html></html>\n")
    shutil.copy(RUN_SH, root / "run.sh")
    shutil.copy(GUI_PIDS, root / "scripts" / "gui-pids.sh")
    (root / "run.sh").chmod(0o755)
    (root / "scripts" / "gui-pids.sh").chmod(0o755)
    prune = root / "scripts" / "prune-target.sh"
    prune.write_text("#!/bin/sh\nexit 0\n")
    prune.chmod(0o755)
    return root


def _make_mock_splash(tmp_path: Path) -> tuple[str, Path]:
    log_file = tmp_path / "splash.log"
    script = tmp_path / "mock_splash.sh"
    script.write_text(
        f"""#!/usr/bin/env bash
touch '{log_file}'
while IFS= read -r line; do
  printf '%s\\n' "$line" >> '{log_file}'
  if [[ "$line" == "QUIT" ]]; then
    exit 0
  fi
done
"""
    )
    script.chmod(0o755)
    return str(script), log_file


def _base_env(tmp_path: Path, splash_cmd: str | None = None) -> dict[str, str]:
    env = dict(os.environ)
    env["COLAB_DASHBOARD_CANDIDATE_PIDS"] = ""
    env.pop("COLAB_DASHBOARD_PROC_ROOT", None)
    env.pop("COLAB_DASHBOARD_NO_SPLASH", None)
    env.pop("COLAB_DASHBOARD_READY_PROBE_CMD", None)
    env.pop("COLAB_DASHBOARD_SINGLE_INSTANCE_SOCKET", None)
    env["COLAB_DASHBOARD_SPLASH_TIMEOUT"] = "5"
    env["COLAB_DASHBOARD_WAYLAND_SETTLE_SEC"] = "0.05"
    if splash_cmd is not None:
        env["COLAB_DASHBOARD_SPLASH_BACKEND"] = "mock"
        env["COLAB_DASHBOARD_SPLASH_CMD"] = splash_cmd
    else:
        env.pop("COLAB_DASHBOARD_SPLASH_BACKEND", None)
        env.pop("COLAB_DASHBOARD_SPLASH_CMD", None)
    return env


def _start_unix_listener(sock_path: Path) -> tuple[socket.socket, list[bytes], threading.Thread]:
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(str(sock_path))
    srv.listen(4)
    srv.settimeout(5.0)
    received: list[bytes] = []

    def _accept() -> None:
        try:
            conn, _ = srv.accept()
            with conn:
                received.append(conn.recv(64))
        except OSError:
            pass

    t = threading.Thread(target=_accept, daemon=True)
    t.start()
    return srv, received, t


def _fake_running_gui(proc_root: Path, pid: int, exe_target: Path) -> None:
    d = proc_root / str(pid)
    d.mkdir(parents=True, exist_ok=True)
    (d / "cmdline").write_bytes(str(exe_target).encode() + b"\0")
    exe_link = d / "exe"
    if exe_link.exists() or exe_link.is_symlink():
        exe_link.unlink()
    exe_link.symlink_to(exe_target)


def test_fast_focus_existing_up_to_date_via_socket_skips_splash(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    launched = tmp_path / "launched"
    bin_path.write_text(f"#!/bin/sh\necho launched > '{launched}'\n")
    bin_path.chmod(0o755)

    proc_root = tmp_path / "proc"
    _fake_running_gui(proc_root, 4242, bin_path)

    sock_path = tmp_path / "cd-test.sock"
    srv, received, thread = _start_unix_listener(sock_path)
    splash_cmd, splash_log = _make_mock_splash(tmp_path)
    try:
        env = _base_env(tmp_path, splash_cmd)
        env["COLAB_DASHBOARD_PROC_ROOT"] = str(proc_root)
        env["COLAB_DASHBOARD_CANDIDATE_PIDS"] = "4242"
        env["COLAB_DASHBOARD_SINGLE_INSTANCE_SOCKET"] = str(sock_path)

        res = subprocess.run(
            ["bash", str(root / "run.sh"), "--no-build"],
            env=env,
            capture_output=True,
            text=True,
            timeout=15,
        )
        thread.join(timeout=3.0)
        assert res.returncode == 0, res.stderr
        assert "focusing existing window" in res.stdout
        assert received == [b"SHOW\n"]
        assert not launched.exists(), "fast-focus via socket should not exec binary"
        assert not splash_log.exists(), "fast-focus must not show splash"
    finally:
        srv.close()


def test_fast_focus_falls_back_to_binary_when_socket_missing_without_splash(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    launched = tmp_path / "launched"
    bin_path.write_text(f"#!/bin/sh\necho fallback > '{launched}'\n")
    bin_path.chmod(0o755)

    proc_root = tmp_path / "proc"
    _fake_running_gui(proc_root, 4243, bin_path)

    splash_cmd, splash_log = _make_mock_splash(tmp_path)
    env = _base_env(tmp_path, splash_cmd)
    env["COLAB_DASHBOARD_PROC_ROOT"] = str(proc_root)
    env["COLAB_DASHBOARD_CANDIDATE_PIDS"] = "4243"
    env["COLAB_DASHBOARD_SINGLE_INSTANCE_SOCKET"] = str(tmp_path / "missing.sock")

    res = subprocess.run(
        ["bash", str(root / "run.sh"), "--no-build"],
        env=env,
        capture_output=True,
        text=True,
        timeout=15,
    )
    assert res.returncode == 0, res.stderr
    assert launched.read_text().strip() == "fallback"
    assert not splash_log.exists(), "fast-focus fallback must not show splash"


def test_cold_start_shows_splash_and_closes_when_ready_probe_succeeds(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    pid_file = tmp_path / "app.pid"
    ready_file = tmp_path / "app.ready"
    bin_path.write_text(
        f"""#!/usr/bin/env bash
echo $$ > '{pid_file}'
sleep 0.2
touch '{ready_file}'
sleep 30
"""
    )
    bin_path.chmod(0o755)

    splash_cmd, splash_log = _make_mock_splash(tmp_path)
    env = _base_env(tmp_path, splash_cmd)
    env["COLAB_DASHBOARD_READY_PROBE_CMD"] = f"test -f '{ready_file}'"

    try:
        res = subprocess.run(
            ["bash", str(root / "run.sh"), "--no-build"],
            env=env,
            capture_output=True,
            text=True,
            timeout=15,
        )
        assert res.returncode == 0, res.stderr
        lines = splash_log.read_text().splitlines()
        assert "PULSE" in lines
        assert "STATUS:Starting Colab Dashboard..." in lines
        assert "PROGRESS:100" in lines
        assert "QUIT" in lines
        app_pid = int(pid_file.read_text().strip())
        # App stays running after splash closes.
        os.kill(app_pid, 0)
    finally:
        if pid_file.exists():
            try:
                os.kill(int(pid_file.read_text().strip()), 9)
            except ProcessLookupError:
                pass


def test_x11_readiness_via_xprop_closes_splash(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    pid_file = tmp_path / "app.pid"
    ready_file = tmp_path / "x11.ready"
    bin_path.write_text(
        f"""#!/usr/bin/env bash
echo $$ > '{pid_file}'
sleep 0.15
touch '{ready_file}'
sleep 30
"""
    )
    bin_path.chmod(0o755)

    fake_bin = tmp_path / "fakebin"
    fake_bin.mkdir()
    xprop = fake_bin / "xprop"
    xprop.write_text(
        f"""#!/usr/bin/env bash
if [[ "$1" == "-root" ]]; then
  if [[ -f '{ready_file}' ]]; then
    echo "_NET_CLIENT_LIST(WINDOW): window id # 0x0400001"
  else
    echo "_NET_CLIENT_LIST(WINDOW): window id # "
  fi
elif [[ "$1" == "-id" && "$2" == "0x0400001" ]]; then
  pid="$(cat '{pid_file}' 2>/dev/null || echo 0)"
  echo "_NET_WM_PID(CARDINAL) = $pid"
fi
"""
    )
    xprop.chmod(0o755)

    splash_cmd, splash_log = _make_mock_splash(tmp_path)
    env = _base_env(tmp_path, splash_cmd)
    env["DISPLAY"] = ":99"
    env.pop("WAYLAND_DISPLAY", None)
    # Put fake xprop first and avoid system xdotool/wmctrl taking precedence.
    env["PATH"] = f"{fake_bin}:/usr/bin:/bin"

    try:
        res = subprocess.run(
            ["bash", str(root / "run.sh"), "--no-build"],
            env=env,
            capture_output=True,
            text=True,
            timeout=15,
        )
        assert res.returncode == 0, res.stderr
        lines = splash_log.read_text().splitlines()
        assert "PROGRESS:100" in lines
        assert "QUIT" in lines
    finally:
        if pid_file.exists():
            try:
                os.kill(int(pid_file.read_text().strip()), 9)
            except ProcessLookupError:
                pass


def test_wayland_readiness_via_socket_and_webkit_child_closes_splash(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    pid_file = tmp_path / "app.pid"
    proc_root = tmp_path / "proc"
    sock_path = tmp_path / "cd-wayland.sock"

    bin_path.write_text(
        f"""#!/usr/bin/env bash
echo $$ > '{pid_file}'
mkdir -p '{proc_root}/'$$'/task/1' '{proc_root}/99999'
echo '99999' > '{proc_root}/'$$'/task/1/children'
echo 'WebKitWebProces' > '{proc_root}/99999/comm'
sleep 30
"""
    )
    bin_path.chmod(0o755)

    srv, _received, _thread = _start_unix_listener(sock_path)
    splash_cmd, splash_log = _make_mock_splash(tmp_path)
    env = _base_env(tmp_path, splash_cmd)
    env.pop("DISPLAY", None)
    env["WAYLAND_DISPLAY"] = "wayland-0"
    env["COLAB_DASHBOARD_PROC_ROOT"] = str(proc_root)
    env["COLAB_DASHBOARD_SINGLE_INSTANCE_SOCKET"] = str(sock_path)

    try:
        res = subprocess.run(
            ["bash", str(root / "run.sh"), "--no-build"],
            env=env,
            capture_output=True,
            text=True,
            timeout=15,
        )
        assert res.returncode == 0, res.stderr
        lines = splash_log.read_text().splitlines()
        assert "PROGRESS:100" in lines
        assert "QUIT" in lines
    finally:
        srv.close()
        if pid_file.exists():
            try:
                os.kill(int(pid_file.read_text().strip()), 9)
            except ProcessLookupError:
                pass


def test_app_startup_failure_closes_splash_and_propagates_exit_code(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    bin_path.write_text("#!/bin/sh\nsleep 0.1\nexit 42\n")
    bin_path.chmod(0o755)

    splash_cmd, splash_log = _make_mock_splash(tmp_path)
    env = _base_env(tmp_path, splash_cmd)

    res = subprocess.run(
        ["bash", str(root / "run.sh"), "--no-build"],
        env=env,
        capture_output=True,
        text=True,
        timeout=15,
    )
    assert res.returncode == 42
    assert "exited with status 42" in res.stderr
    lines = splash_log.read_text().splitlines()
    assert "QUIT" in lines


def test_rebuild_streams_progress_phases_and_closes_on_ready(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    pid_file = tmp_path / "app.pid"
    ready_file = tmp_path / "app.ready"
    bin_path.write_text(
        f"""#!/usr/bin/env bash
echo $$ > '{pid_file}'
touch '{ready_file}'
sleep 30
"""
    )
    bin_path.chmod(0o755)

    setup_sh = root / "scripts" / "setup.sh"
    setup_sh.write_text(
        """#!/usr/bin/env bash
echo "[ok] Linux Tauri v2 system libraries detected."
echo "[setup] Installing UI dependencies with bun..."
echo "[setup] Building frontend (ui/dist)..."
echo "[ok] Frontend built at ui/dist"
echo "[setup] Building release binary with embedded UI..."
echo "   Compiling colab-dashboard v0.4.0" >&2
echo "   Compiling tauri-app v0.4.0" >&2
echo "    Finished release [optimized] target(s)" >&2
echo "[ok] Release binary ready"
"""
    )
    setup_sh.chmod(0o755)

    splash_cmd, splash_log = _make_mock_splash(tmp_path)
    env = _base_env(tmp_path, splash_cmd)
    env["COLAB_DASHBOARD_READY_PROBE_CMD"] = f"test -f '{ready_file}'"

    try:
        res = subprocess.run(
            ["bash", str(root / "run.sh"), "--rebuild"],
            env=env,
            capture_output=True,
            text=True,
            timeout=15,
        )
        assert res.returncode == 0, res.stderr
        lines = splash_log.read_text().splitlines()
        progress_vals = [int(l.split(":", 1)[1]) for l in lines if l.startswith("PROGRESS:")]
        assert progress_vals == sorted(progress_vals), f"progress must be monotonic: {progress_vals}"
        assert progress_vals[0] == 10
        assert 25 in progress_vals
        assert 40 in progress_vals
        assert 55 in progress_vals
        assert 88 in progress_vals
        assert 95 in progress_vals
        assert progress_vals[-1] == 100
        assert "STATUS:Installing UI dependencies..." in lines
        assert "STATUS:Building frontend..." in lines
        assert "STATUS:Compiling desktop app..." in lines
        assert "STATUS:Starting Colab Dashboard..." in lines
        assert "QUIT" in lines
        assert (root / "src-tauri" / "target" / "release" / ".build-fingerprint").is_file()
    finally:
        if pid_file.exists():
            try:
                os.kill(int(pid_file.read_text().strip()), 9)
            except ProcessLookupError:
                pass


def test_rebuild_failure_closes_splash_and_does_not_launch_app(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    launched = tmp_path / "launched"
    bin_path.write_text(f"#!/bin/sh\necho launched > '{launched}'\n")
    bin_path.chmod(0o755)

    setup_sh = root / "scripts" / "setup.sh"
    setup_sh.write_text(
        """#!/usr/bin/env bash
echo "[setup] Building frontend (ui/dist)..."
echo "boom" >&2
exit 1
"""
    )
    setup_sh.chmod(0o755)

    splash_cmd, splash_log = _make_mock_splash(tmp_path)
    env = _base_env(tmp_path, splash_cmd)

    res = subprocess.run(
        ["bash", str(root / "run.sh"), "--rebuild"],
        env=env,
        capture_output=True,
        text=True,
        timeout=15,
    )
    assert res.returncode == 1
    assert "Build failed" in res.stderr
    assert not launched.exists()
    lines = splash_log.read_text().splitlines()
    assert "STATUS:Building frontend..." in lines
    assert "QUIT" in lines


def test_lock_contention_shows_waiting_splash_then_fast_focuses(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    launched = tmp_path / "launched"
    bin_path.write_text(f"#!/bin/sh\necho launched > '{launched}'\n")
    bin_path.chmod(0o755)

    proc_root = tmp_path / "proc"
    sock_path = tmp_path / "cd-lock.sock"
    srv, received, thread = _start_unix_listener(sock_path)

    lock_file = root / "src-tauri" / "target" / ".run.lock"
    lock_file.parent.mkdir(parents=True, exist_ok=True)
    lock_fd = open(lock_file, "w")
    fcntl.flock(lock_fd.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)

    splash_cmd, splash_log = _make_mock_splash(tmp_path)
    env = _base_env(tmp_path, splash_cmd)
    env["COLAB_DASHBOARD_PROC_ROOT"] = str(proc_root)
    env["COLAB_DASHBOARD_CANDIDATE_PIDS"] = "5151"
    env["COLAB_DASHBOARD_SINGLE_INSTANCE_SOCKET"] = str(sock_path)

    proc = subprocess.Popen(
        ["bash", str(root / "run.sh"), "--no-build"],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        # Wait until the second launcher shows the waiting splash.
        deadline = time.monotonic() + 5.0
        while time.monotonic() < deadline:
            if splash_log.exists() and "Waiting for another launch" in splash_log.read_text():
                break
            time.sleep(0.05)
        assert splash_log.exists()
        assert "STATUS:Waiting for another launch to finish..." in splash_log.read_text().splitlines()

        # Simulate the first launcher finishing and having started the up-to-date GUI.
        _fake_running_gui(proc_root, 5151, bin_path)
        fcntl.flock(lock_fd.fileno(), fcntl.LOCK_UN)
        lock_fd.close()

        stdout, stderr = proc.communicate(timeout=15)
        thread.join(timeout=3.0)
        assert proc.returncode == 0, stderr
        assert "focusing existing window" in stdout
        assert received == [b"SHOW\n"]
        assert not launched.exists()
        assert "QUIT" in splash_log.read_text().splitlines()
    finally:
        srv.close()
        if not lock_fd.closed:
            lock_fd.close()
        if proc.poll() is None:
            proc.kill()
            proc.wait(5)


def test_no_splash_flag_and_headless_skip_splash(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    marker = tmp_path / "started"
    bin_path.write_text(f"#!/bin/sh\necho ok > '{marker}'\n")
    bin_path.chmod(0o755)

    splash_cmd, splash_log = _make_mock_splash(tmp_path)
    env = _base_env(tmp_path, splash_cmd)
    res = subprocess.run(
        ["bash", str(root / "run.sh"), "--no-build", "--no-splash"],
        env=env,
        capture_output=True,
        text=True,
        timeout=15,
    )
    assert res.returncode == 0, res.stderr
    assert marker.read_text().strip() == "ok"
    assert not splash_log.exists()

    # Headless (neither DISPLAY nor WAYLAND_DISPLAY, no mock override) also skips splash cleanly.
    marker.unlink()
    headless_env = _base_env(tmp_path)
    headless_env.pop("DISPLAY", None)
    headless_env.pop("WAYLAND_DISPLAY", None)
    res_headless = subprocess.run(
        ["bash", str(root / "run.sh"), "--no-build"],
        env=headless_env,
        capture_output=True,
        text=True,
        timeout=15,
    )
    assert res_headless.returncode == 0, res_headless.stderr
    assert marker.read_text().strip() == "ok"


def test_embedded_gtk_splash_python_is_valid_syntax() -> None:
    text = RUN_SH.read_text()
    match = re.search(r"<<'PYEOF' &\n(.*?)\nPYEOF", text, re.S)
    assert match is not None, "embedded GTK3 splash heredoc missing from run.sh"
    script = match.group(1)
    ast.parse(script)
    # If GTK3 bindings exist, run the actual imports in a fresh interpreter.
    # Importing Gdk first otherwise silently selects GDK4 on mixed GTK3/4 desktops.
    probe = subprocess.run(["python3", "-c", "import gi; gi.require_version('Gtk', '3.0')"])
    if probe.returncode == 0:
        subprocess.run(["python3", "-c", script.split("fifo_path =", 1)[0]], check=True)


def test_zenity_and_kdialog_fallback_backends(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    ready_file = tmp_path / "ready"
    ready_file.write_text("1")
    bin_path.write_text("#!/bin/sh\nsleep 0.15\nexit 0\n")
    bin_path.chmod(0o755)

    fake_bin = tmp_path / "fakebin"
    fake_bin.mkdir()
    zenity_log = tmp_path / "zenity.log"
    zenity = fake_bin / "zenity"
    zenity.write_text(
        f"""#!/usr/bin/env bash
printf 'ARGS:%s\\n' "$*" >> '{zenity_log}'
cat >> '{zenity_log}'
"""
    )
    zenity.chmod(0o755)

    env = _base_env(tmp_path)
    env["DISPLAY"] = ":99"
    env["PATH"] = f"{fake_bin}:{os.environ['PATH']}"
    env["COLAB_DASHBOARD_SPLASH_BACKEND"] = "zenity"
    env["COLAB_DASHBOARD_READY_PROBE_CMD"] = f"test -f '{ready_file}'"

    res = subprocess.run(
        ["bash", str(root / "run.sh"), "--no-build"],
        env=env,
        capture_output=True,
        text=True,
        timeout=15,
    )
    assert res.returncode == 0, res.stderr
    ztext = zenity_log.read_text()
    assert "--progress" in ztext
    assert "100" in ztext

    # Now test kdialog + qdbus6 fallback.
    kdialog_log = tmp_path / "kdialog.log"
    kdialog = fake_bin / "kdialog"
    kdialog.write_text("#!/usr/bin/env bash\necho 'org.kde.kdialog-999 /ProgressDialog'\n")
    kdialog.chmod(0o755)
    qdbus6 = fake_bin / "qdbus6"
    qdbus6.write_text(f"#!/usr/bin/env bash\nprintf '%s\\n' \"$*\" >> '{kdialog_log}'\n")
    qdbus6.chmod(0o755)

    env["COLAB_DASHBOARD_SPLASH_BACKEND"] = "kdialog"
    res2 = subprocess.run(
        ["bash", str(root / "run.sh"), "--no-build"],
        env=env,
        capture_output=True,
        text=True,
        timeout=15,
    )
    assert res2.returncode == 0, res2.stderr
    ktext = kdialog_log.read_text()
    assert "org.kde.kdialog-999 /ProgressDialog close" in ktext


def test_timeout_closes_splash_without_killing_app(tmp_path: Path) -> None:
    root = _setup_repo(tmp_path)
    bin_path = root / "src-tauri" / "target" / "release" / "colab-dashboard"
    pid_file = tmp_path / "app.pid"
    bin_path.write_text(f"#!/usr/bin/env bash\necho $$ > '{pid_file}'\nsleep 30\n")
    bin_path.chmod(0o755)

    splash_cmd, splash_log = _make_mock_splash(tmp_path)
    env = _base_env(tmp_path, splash_cmd)
    env["COLAB_DASHBOARD_SPLASH_TIMEOUT"] = "1"
    env["COLAB_DASHBOARD_READY_PROBE_CMD"] = "false"

    try:
        res = subprocess.run(
            ["bash", str(root / "run.sh"), "--no-build"],
            env=env,
            capture_output=True,
            text=True,
            timeout=15,
        )
        assert res.returncode == 0, res.stderr
        assert "QUIT" in splash_log.read_text().splitlines()
        app_pid = int(pid_file.read_text().strip())
        os.kill(app_pid, 0)
    finally:
        if pid_file.exists():
            try:
                os.kill(int(pid_file.read_text().strip()), 9)
            except ProcessLookupError:
                pass
