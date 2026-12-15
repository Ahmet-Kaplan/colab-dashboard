#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_PATH="$ROOT_DIR/src-tauri/target/release/colab-dashboard"
UI_DIST="$ROOT_DIR/ui/dist"
export COLAB_DASHBOARD_LOCAL_CATALOG="${COLAB_DASHBOARD_LOCAL_CATALOG:-$ROOT_DIR/colab-workers/models_catalog.local.json}"
FINGERPRINT_FILE="$ROOT_DIR/src-tauri/target/release/.build-fingerprint"
PROC_ROOT="${COLAB_DASHBOARD_PROC_ROOT:-/proc}"

export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$HOME/.bun/bin:$PATH"

REBUILD=false
NO_BUILD=false
NO_SPLASH=false
for arg in "$@"; do
  case "$arg" in
    --rebuild) REBUILD=true ;;
    --no-build) NO_BUILD=true ;;
    --no-splash) NO_SPLASH=true ;;
  esac
done

if [[ "${COLAB_DASHBOARD_NO_SPLASH:-0}" == "1" || "${COLAB_DASHBOARD_SPLASH_BACKEND:-auto}" == "none" ]]; then
  NO_SPLASH=true
fi

SPLASH_TMPDIR=""
SPLASH_FIFO=""
SPLASH_PID=""
SPLASH_BACKEND=""
SPLASH_FD_OPEN=false
KDIALOG_REF=""
QDBUS_BIN=""
BUILD_PROGRESS=10

cleanup() {
  stop_splash || true
  if [[ -n "$SPLASH_TMPDIR" && -d "$SPLASH_TMPDIR" ]]; then
    rm -rf "$SPLASH_TMPDIR" 2>/dev/null || true
  fi
}
trap cleanup EXIT INT TERM

compute_source_fingerprint() {
  local rev="nogit"
  local dirty=""
  if command -v git >/dev/null 2>&1 && git -C "$ROOT_DIR" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    rev="$(git -C "$ROOT_DIR" rev-parse HEAD 2>/dev/null || echo nogit)"
    dirty="$(git -C "$ROOT_DIR" status --porcelain --untracked-files=all -- \
      src-tauri ui/src ui/index.html ui/package.json ui/vite.config.ts ui/tsconfig.json colab-workers 2>/dev/null \
      | sha256sum | awk '{print $1}')"
  fi

  local watch_paths=()
  local candidate
  for candidate in \
    "$ROOT_DIR/src-tauri/src" \
    "$ROOT_DIR/src-tauri/icons" \
    "$ROOT_DIR/src-tauri/Cargo.toml" \
    "$ROOT_DIR/src-tauri/Cargo.lock" \
    "$ROOT_DIR/src-tauri/tauri.conf.json" \
    "$ROOT_DIR/src-tauri/build.rs" \
    "$ROOT_DIR/ui/src" \
    "$ROOT_DIR/ui/index.html" \
    "$ROOT_DIR/ui/package.json" \
    "$ROOT_DIR/ui/vite.config.ts" \
    "$ROOT_DIR/ui/tsconfig.json" \
    "$ROOT_DIR/colab-workers"
  do
    if [[ -e "$candidate" ]]; then
      watch_paths+=("$candidate")
    fi
  done

  local tree_hash="empty"
  if [[ ${#watch_paths[@]} -gt 0 ]]; then
    tree_hash="$(find "${watch_paths[@]}" \
      \( -name target -o -name node_modules -o -name dist -o -name __pycache__ -o -name .pytest_cache \) -prune \
      -o -type f -printf '%p %s %T@\n' 2>/dev/null \
      | LC_ALL=C sort \
      | sha256sum | awk '{print $1}')"
  fi

  printf '%s:%s:%s\n' "$rev" "$dirty" "$tree_hash"
}

# Desktop notification, only when started without a terminal (KDE launcher, file manager, menu
# entry): there the build output goes to the journal and nothing else would tell the user why no
# window has appeared yet.
notify() {
  [[ -t 1 ]] && return 0
  command -v notify-send >/dev/null 2>&1 || return 0
  notify-send -a "Colab Dashboard" -i colab-dashboard "$@" >/dev/null 2>&1 || true
}

# PIDs of running desktop app (GUI) instances only. The MCP stdio bridge (`--mcp`) and Blender CLI
# runs share the executable name but belong to AI clients and terminals; they are never stopped.
gui_pids() {
  "$ROOT_DIR/scripts/gui-pids.sh" 8>&- 9>&- 2>/dev/null || true
}

gui_running() {
  [[ -n "$(gui_pids)" ]]
}

signal_gui() {
  local sig="$1" pid
  while IFS= read -r pid; do
    [[ -n "$pid" ]] || continue
    kill "-$sig" "$pid" 2>/dev/null || true
  done < <(gui_pids)
}

running_differs() {
  local expected
  expected="$(readlink -f "$BIN_PATH" 2>/dev/null || printf '%s' "$BIN_PATH")"
  local pid exe
  while IFS= read -r pid; do
    [[ -n "$pid" ]] || continue
    if [[ -r "$PROC_ROOT/$pid/exe" || -L "$PROC_ROOT/$pid/exe" ]]; then
      exe="$(readlink -f "$PROC_ROOT/$pid/exe" 2>/dev/null || true)"
      if [[ -n "$exe" && "$exe" != "$expected" ]]; then
        return 0
      fi
    fi
  done < <(gui_pids)
  return 1
}

# Mirrors single_instance_socket_path() in src-tauri/src/lib.rs.
single_instance_socket_path() {
  if [[ -n "${COLAB_DASHBOARD_SINGLE_INSTANCE_SOCKET:-}" ]]; then
    printf '%s\n' "$COLAB_DASHBOARD_SINGLE_INSTANCE_SOCKET"
    return 0
  fi

  local runtime_base="${TMPDIR:-/tmp}"
  if [[ -n "${XDG_RUNTIME_DIR:-}" && "${XDG_RUNTIME_DIR}" == /* ]]; then
    runtime_base="$XDG_RUNTIME_DIR"
  fi

  local scope=""
  if [[ -n "${XDG_CONFIG_HOME:-}" && "${XDG_CONFIG_HOME}" == /* ]]; then
    scope="$XDG_CONFIG_HOME"
  elif [[ -n "${HOME:-}" ]]; then
    scope="$HOME/.config"
  else
    scope="default"
  fi

  if ! command -v sha256sum >/dev/null 2>&1; then
    return 1
  fi
  local suffix
  suffix="$(printf '%s' "$scope" | sha256sum | cut -c1-12)"
  printf '%s/cd-%s.sock\n' "${runtime_base%/}" "$suffix"
}

focus_existing_via_socket() {
  local sock
  sock="$(single_instance_socket_path 2>/dev/null || true)"
  [[ -n "$sock" && -S "$sock" ]] || return 1
  command -v python3 >/dev/null 2>&1 || return 1
  python3 -c 'import socket, sys
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(0.5)
s.connect(sys.argv[1])
s.sendall(b"SHOW\n")
s.close()' "$sock" 8>&- 9>&- >/dev/null 2>&1
}

can_show_splash() {
  [[ "$NO_SPLASH" == "false" ]] || return 1
  if [[ -n "${COLAB_DASHBOARD_SPLASH_CMD:-}" ]]; then
    return 0
  fi
  [[ -n "${DISPLAY:-}" || -n "${WAYLAND_DISPLAY:-}" ]]
}

detect_splash_backend() {
  local requested="${COLAB_DASHBOARD_SPLASH_BACKEND:-auto}"
  if [[ -n "${COLAB_DASHBOARD_SPLASH_CMD:-}" || "$requested" == "mock" ]]; then
    [[ -n "${COLAB_DASHBOARD_SPLASH_CMD:-}" ]] && { printf 'mock\n'; return 0; }
    printf 'none\n'; return 0
  fi

  case "$requested" in
    gtk)
      if command -v python3 >/dev/null 2>&1 && python3 -c "import gi; gi.require_version('Gtk', '3.0'); from gi.repository import Gtk" >/dev/null 2>&1; then
        printf 'gtk\n'
      else
        printf 'none\n'
      fi
      return 0
      ;;
    zenity)
      command -v zenity >/dev/null 2>&1 && printf 'zenity\n' || printf 'none\n'
      return 0
      ;;
    kdialog)
      if command -v kdialog >/dev/null 2>&1 && { command -v qdbus6 >/dev/null 2>&1 || command -v qdbus >/dev/null 2>&1; }; then
        printf 'kdialog\n'
      else
        printf 'none\n'
      fi
      return 0
      ;;
    none)
      printf 'none\n'
      return 0
      ;;
  esac

  if command -v python3 >/dev/null 2>&1 && python3 -c "import gi; gi.require_version('Gtk', '3.0'); from gi.repository import Gtk" >/dev/null 2>&1; then
    printf 'gtk\n'
    return 0
  fi
  if command -v zenity >/dev/null 2>&1; then
    printf 'zenity\n'
    return 0
  fi
  if command -v kdialog >/dev/null 2>&1 && { command -v qdbus6 >/dev/null 2>&1 || command -v qdbus >/dev/null 2>&1; }; then
    printf 'kdialog\n'
    return 0
  fi
  printf 'none\n'
}

ensure_splash_tmpdir() {
  if [[ -z "$SPLASH_TMPDIR" ]]; then
    SPLASH_TMPDIR="$(mktemp -d "${TMPDIR:-/tmp}/colab-dashboard-run.XXXXXX")"
  fi
}

launch_gtk_splash() {
  local fifo_path="$1"
  local icon_path="$2"
  local initial_status="$3"
  local initial_mode="$4"
  python3 - "$fifo_path" "$icon_path" "$initial_status" "$initial_mode" >/dev/null 2>&1 8>&- 9>&- <<'PYEOF' &
import os
import signal
import sys

import gi
gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GdkPixbuf, GLib, Gtk

fifo_path = sys.argv[1]
icon_path = sys.argv[2] if len(sys.argv) > 2 else ""
initial_status = sys.argv[3] if len(sys.argv) > 3 else "Starting Colab Dashboard..."
initial_mode = sys.argv[4] if len(sys.argv) > 4 else "pulse"

css = b"""
window.splash-win {
  background-color: #0b0e14;
}
.splash-card {
  background-color: #141a26;
  border: 1px solid #232d42;
  border-top: 2px solid #6366f1;
}
.splash-title {
  color: #f1f5f9;
  font-size: 15px;
  font-weight: 600;
}
.splash-status {
  color: #a8b7cc;
  font-size: 12px;
}
progressbar trough {
  background-color: #0c1018;
  border: none;
  border-radius: 999px;
  min-height: 6px;
}
progressbar progress {
  background-color: #6366f1;
  border: none;
  border-radius: 999px;
  min-height: 6px;
}
"""

provider = Gtk.CssProvider()
provider.load_from_data(css)
screen = Gdk.Screen.get_default()
if screen is not None:
    Gtk.StyleContext.add_provider_for_screen(
        screen, provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
    )

win = Gtk.Window(type=Gtk.WindowType.TOPLEVEL)
win.get_style_context().add_class("splash-win")
win.set_title("Colab Dashboard")
win.set_decorated(False)
win.set_resizable(False)
win.set_position(Gtk.WindowPosition.CENTER)
win.set_type_hint(Gdk.WindowTypeHint.SPLASHSCREEN)
win.set_keep_above(True)
win.set_skip_taskbar_hint(True)
win.set_skip_pager_hint(True)
win.set_accept_focus(False)
win.set_default_size(360, -1)
win.connect("delete-event", lambda *_: Gtk.main_quit() or False)

card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
card.get_style_context().add_class("splash-card")
card.set_border_width(20)

header = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=14)
if icon_path and os.path.isfile(icon_path):
    try:
        pixbuf = GdkPixbuf.Pixbuf.new_from_file_at_scale(icon_path, 42, 42, True)
        header.pack_start(Gtk.Image.new_from_pixbuf(pixbuf), False, False, 0)
    except Exception:
        pass

text_col = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=3)
title = Gtk.Label(label="Colab Dashboard")
title.set_xalign(0.0)
title.get_style_context().add_class("splash-title")
status_label = Gtk.Label(label=initial_status)
status_label.set_xalign(0.0)
status_label.set_max_width_chars(38)
status_label.set_ellipsize(3)  # PANGO_ELLIPSIZE_END
status_label.get_style_context().add_class("splash-status")
text_col.pack_start(title, False, False, 0)
text_col.pack_start(status_label, False, False, 0)
header.pack_start(text_col, True, True, 0)

bar = Gtk.ProgressBar()
bar.set_pulse_step(0.06)

card.pack_start(header, False, False, 0)
card.pack_start(bar, False, False, 0)
win.add(card)
win.show_all()

pulsing = {"active": False}

def start_pulse():
    if pulsing["active"]:
        return
    pulsing["active"] = True
    def _tick():
        if not pulsing["active"]:
            return False
        bar.pulse()
        return True
    GLib.timeout_add(75, _tick)

if initial_mode == "pulse":
    start_pulse()
else:
    try:
        bar.set_fraction(max(0.0, min(1.0, float(initial_mode) / 100.0)))
    except ValueError:
        start_pulse()

fifo_fd = os.open(fifo_path, os.O_RDONLY | os.O_NONBLOCK)
buf = bytearray()

def handle_line(line):
    if line == "QUIT":
        Gtk.main_quit()
        return False
    if line == "PULSE":
        start_pulse()
    elif line.startswith("STATUS:"):
        status_label.set_text(line[7:])
    elif line.startswith("PROGRESS:"):
        pulsing["active"] = False
        try:
            pct = float(line[9:])
            bar.set_fraction(max(0.0, min(1.0, pct / 100.0)))
        except ValueError:
            pass
    return True

def on_fifo(_fd, condition):
    if condition & GLib.IO_IN:
        try:
            chunk = os.read(fifo_fd, 4096)
        except BlockingIOError:
            chunk = b""
        except OSError:
            Gtk.main_quit()
            return False
        if not chunk:
            Gtk.main_quit()
            return False
        buf.extend(chunk)
        while b"\n" in buf:
            idx = buf.index(b"\n")
            raw = bytes(buf[:idx])
            del buf[:idx + 1]
            if not handle_line(raw.decode("utf-8", errors="replace").strip()):
                return False
    if condition & (GLib.IO_HUP | GLib.IO_ERR):
        Gtk.main_quit()
        return False
    return True

GLib.io_add_watch(fifo_fd, GLib.IO_IN | GLib.IO_HUP | GLib.IO_ERR, on_fifo)
GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, lambda: Gtk.main_quit() or False)
GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGINT, lambda: Gtk.main_quit() or False)

try:
    Gtk.main()
finally:
    try:
        os.close(fifo_fd)
    except OSError:
        pass
PYEOF
  SPLASH_PID=$!
}

start_splash() {
  local initial_mode="${1:-pulse}"
  local initial_status="${2:-Starting Colab Dashboard...}"

  # Already running: just update it.
  if [[ -n "$SPLASH_BACKEND" && "$SPLASH_BACKEND" != "none" ]]; then
    splash_update "$initial_mode" "$initial_status"
    return 0
  fi

  can_show_splash || return 0
  SPLASH_BACKEND="$(detect_splash_backend)"
  [[ "$SPLASH_BACKEND" != "none" ]] || return 0

  ensure_splash_tmpdir
  case "$SPLASH_BACKEND" in
    gtk|zenity|mock)
      SPLASH_FIFO="$SPLASH_TMPDIR/splash.fifo"
      rm -f "$SPLASH_FIFO"
      mkfifo "$SPLASH_FIFO"
      exec 8<>"$SPLASH_FIFO"
      SPLASH_FD_OPEN=true
      ;;
  esac

  case "$SPLASH_BACKEND" in
    mock)
      bash -c "$COLAB_DASHBOARD_SPLASH_CMD" <"$SPLASH_FIFO" >/dev/null 2>&1 8>&- 9>&- &
      SPLASH_PID=$!
      splash_update "$initial_mode" "$initial_status"
      ;;
    gtk)
      local icon_path="$ROOT_DIR/src-tauri/icons/128x128.png"
      [[ -f "$icon_path" ]] || icon_path="$ROOT_DIR/src-tauri/icons/icon.png"
      launch_gtk_splash "$SPLASH_FIFO" "$icon_path" "$initial_status" "$initial_mode"
      ;;
    zenity)
      local zenity_args=(
        --progress
        --title="Colab Dashboard"
        --text="$initial_status"
        --auto-close
        --no-cancel
        --width=360
      )
      if [[ "$initial_mode" == "pulse" ]]; then
        zenity_args+=(--pulsate)
      else
        zenity_args+=(--percentage="$initial_mode")
      fi
      zenity "${zenity_args[@]}" <"$SPLASH_FIFO" >/dev/null 2>&1 8>&- 9>&- &
      SPLASH_PID=$!
      ;;
    kdialog)
      if command -v qdbus6 >/dev/null 2>&1; then
        QDBUS_BIN="qdbus6"
      else
        QDBUS_BIN="qdbus"
      fi
      KDIALOG_REF="$(kdialog --title "Colab Dashboard" --progressbar "$initial_status" 100 8>&- 9>&- 2>/dev/null || true)"
      if [[ -z "$KDIALOG_REF" ]]; then
        SPLASH_BACKEND="none"
        return 0
      fi
      if [[ "$initial_mode" =~ ^[0-9]+$ ]]; then
        # shellcheck disable=SC2086
        "$QDBUS_BIN" $KDIALOG_REF Set "" value "$initial_mode" 8>&- 9>&- >/dev/null 2>&1 || true
      fi
      ;;
  esac
}

splash_alive() {
  case "$SPLASH_BACKEND" in
    gtk|zenity|mock)
      [[ -n "$SPLASH_PID" ]] && kill -0 "$SPLASH_PID" 2>/dev/null
      ;;
    kdialog)
      [[ -n "$KDIALOG_REF" && -n "$QDBUS_BIN" ]]
      ;;
    *)
      return 1
      ;;
  esac
}

splash_update() {
  local mode="$1"
  local text="$2"
  splash_alive || return 0

  case "$SPLASH_BACKEND" in
    gtk|mock)
      if [[ "$SPLASH_FD_OPEN" == "true" ]]; then
        if [[ "$mode" == "pulse" ]]; then
          { printf 'PULSE\nSTATUS:%s\n' "$text" >&8; } 2>/dev/null || true
        else
          { printf 'PROGRESS:%s\nSTATUS:%s\n' "$mode" "$text" >&8; } 2>/dev/null || true
        fi
      fi
      ;;
    zenity)
      if [[ "$SPLASH_FD_OPEN" == "true" ]]; then
        if [[ "$mode" =~ ^[0-9]+$ ]]; then
          { printf '%s\n# %s\n' "$mode" "$text" >&8; } 2>/dev/null || true
        else
          { printf '# %s\n' "$text" >&8; } 2>/dev/null || true
        fi
      fi
      ;;
    kdialog)
      # shellcheck disable=SC2086
      "$QDBUS_BIN" $KDIALOG_REF setLabelText "$text" 9>&- >/dev/null 2>&1 || true
      if [[ "$mode" =~ ^[0-9]+$ ]]; then
        # shellcheck disable=SC2086
        "$QDBUS_BIN" $KDIALOG_REF Set "" value "$mode" 9>&- >/dev/null 2>&1 || true
      fi
      ;;
  esac
}

stop_splash() {
  case "$SPLASH_BACKEND" in
    gtk|mock|zenity)
      if [[ "$SPLASH_FD_OPEN" == "true" ]]; then
        local final=QUIT
        [[ "$SPLASH_BACKEND" != zenity ]] || final=100
        { printf '%s\n' "$final" >&8; } 2>/dev/null || true
        exec 8>&-
        SPLASH_FD_OPEN=false
      fi
      if [[ -n "$SPLASH_PID" ]]; then
        local i
        for i in 1 2 3 4 5; do
          kill -0 "$SPLASH_PID" 2>/dev/null || break
          sleep 0.05
        done
        if kill -0 "$SPLASH_PID" 2>/dev/null; then
          kill -TERM "$SPLASH_PID" 2>/dev/null || true
          sleep 0.1
          kill -KILL "$SPLASH_PID" 2>/dev/null || true
        fi
        wait "$SPLASH_PID" 2>/dev/null || true
        SPLASH_PID=""
      fi
      ;;
    kdialog)
      if [[ -n "$KDIALOG_REF" && -n "$QDBUS_BIN" ]]; then
        # shellcheck disable=SC2086
        "$QDBUS_BIN" $KDIALOG_REF close 9>&- >/dev/null 2>&1 || true
        KDIALOG_REF=""
      fi
      ;;
  esac
  SPLASH_BACKEND=""
}

handle_build_progress_line() {
  local line="$1"
  case "$line" in
    *"Checking"*|*"system libraries"*|*"Rust:"*)
      if (( BUILD_PROGRESS < 18 )); then
        BUILD_PROGRESS=18
        splash_update "$BUILD_PROGRESS" "Checking dependencies..."
      fi
      ;;
    *"Installing UI dependencies"*)
      BUILD_PROGRESS=25
      splash_update "$BUILD_PROGRESS" "Installing UI dependencies..."
      ;;
    *"Building frontend"*)
      BUILD_PROGRESS=40
      splash_update "$BUILD_PROGRESS" "Building frontend..."
      ;;
    *"Frontend built"*)
      BUILD_PROGRESS=50
      splash_update "$BUILD_PROGRESS" "Frontend ready..."
      ;;
    *"Building release binary"*)
      BUILD_PROGRESS=55
      splash_update "$BUILD_PROGRESS" "Compiling desktop app..."
      ;;
    *"Compiling "*)
      if (( BUILD_PROGRESS < 84 )); then
        BUILD_PROGRESS=$(( BUILD_PROGRESS + 2 ))
        splash_update "$BUILD_PROGRESS" "Compiling desktop app..."
      fi
      ;;
    *"Finished "*)
      BUILD_PROGRESS=86
      splash_update "$BUILD_PROGRESS" "Finalizing build..."
      ;;
    *"Release binary ready"*|*"Setup complete"*)
      BUILD_PROGRESS=88
      splash_update "$BUILD_PROGRESS" "Build complete..."
      ;;
  esac
}

has_webkit_child() {
  local app_pid="$1"
  local children_file child comm
  for children_file in "$PROC_ROOT/$app_pid"/task/*/children; do
    [[ -r "$children_file" ]] || continue
    for child in $(cat "$children_file" 2>/dev/null || true); do
      [[ "$child" =~ ^[0-9]+$ ]] || continue
      if [[ -r "$PROC_ROOT/$child/comm" ]]; then
        comm="$(cat "$PROC_ROOT/$child/comm" 2>/dev/null || true)"
        if [[ "$comm" == WebKitWebProces* ]]; then
          return 0
        fi
      fi
    done
  done
  return 1
}

x11_window_ready() {
  local app_pid="$1"
  [[ -n "${DISPLAY:-}" ]] || return 1

  if command -v xdotool >/dev/null 2>&1; then
    [[ -n "$(xdotool search --pid "$app_pid" --onlyvisible 8>&- 2>/dev/null || true)" ]] && return 0
    return 1
  fi
  if command -v wmctrl >/dev/null 2>&1; then
    wmctrl -lp 8>&- 2>/dev/null | awk -v pid="$app_pid" '$3 == pid { found=1; exit } END { exit !found }' && return 0
    return 1
  fi
  if command -v xprop >/dev/null 2>&1; then
    local list wid pid_out
    list="$(xprop -root _NET_CLIENT_LIST 8>&- 2>/dev/null || true)"
    for wid in ${list##*#}; do
      wid="${wid%,}"
      [[ "$wid" == 0x* ]] || continue
      pid_out="$(xprop -id "$wid" _NET_WM_PID 8>&- 2>/dev/null || true)"
      if [[ "$pid_out" == *"= $app_pid" ]]; then
        return 0
      fi
    done
  fi
  return 1
}

wayland_or_webview_ready() {
  local app_pid="$1"
  local sock
  sock="$(single_instance_socket_path 2>/dev/null || true)"
  [[ -n "$sock" && -S "$sock" ]] || return 1
  has_webkit_child "$app_pid"
}

is_app_window_ready() {
  local app_pid="$1"
  if [[ -n "${COLAB_DASHBOARD_READY_PROBE_CMD:-}" ]]; then
    COLAB_DASHBOARD_APP_PID="$app_pid" bash -c "$COLAB_DASHBOARD_READY_PROBE_CMD" 8>&- >/dev/null 2>&1
    return $?
  fi
  if x11_window_ready "$app_pid"; then
    return 0
  fi
  if wayland_or_webview_ready "$app_pid"; then
    local settle="${COLAB_DASHBOARD_WAYLAND_SETTLE_SEC:-0.35}"
    sleep "$settle"
    kill -0 "$app_pid" 2>/dev/null || return 1
    return 0
  fi
  return 1
}

wait_for_app_ready() {
  local app_pid="$1"
  local timeout_sec="${COLAB_DASHBOARD_SPLASH_TIMEOUT:-15}"
  local max_ticks=$(( timeout_sec * 10 ))
  (( max_ticks > 0 )) || max_ticks=10

  local tick=0 rc=0
  while (( tick < max_ticks )); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
      set +e
      wait "$app_pid"
      rc=$?
      set -e
      stop_splash
      return "$rc"
    fi

    if is_app_window_ready "$app_pid"; then
      splash_update 100 "Colab Dashboard is ready"
      stop_splash
      return 0
    fi

    sleep 0.1
    tick=$(( tick + 1 ))
  done

  # Timeout reached while process is still alive: close splash and leave the app running.
  stop_splash
  if ! kill -0 "$app_pid" 2>/dev/null; then
    set +e
    wait "$app_pid"
    rc=$?
    set -e
    return "$rc"
  fi
  return 0
}

# One run.sh at a time. Without this, a second launch while the first is still rebuilding starts a
# second build (rewriting ui/dist under the first one) and, once done, kills the window the first
# run has just opened. The lock is taken before the rebuild decision and released before the app
# starts (fd 9 is closed for every child, so neither the build nor the app inherits it).
LOCK_FILE="$ROOT_DIR/src-tauri/target/.run.lock"
mkdir -p "$(dirname "$LOCK_FILE")"
exec 9>"$LOCK_FILE"
if ! flock -n 9; then
  echo "[run] Another run.sh is already building or launching — waiting for it to finish..."
  start_splash "pulse" "Waiting for another launch to finish..."
  notify "Colab Dashboard is already starting" "Another launch is still building; the window will open when it is done."
  flock 9
fi

SOURCE_FINGERPRINT=""
if [[ "$NO_BUILD" == "false" && "$REBUILD" == "false" ]]; then
  # Computed under the lock, so a run that waited sees the build the other run just finished.
  SOURCE_FINGERPRINT="$(compute_source_fingerprint)"
fi

needs_rebuild() {
  if [[ "$REBUILD" == "true" ]]; then
    return 0
  fi
  if [[ ! -x "$BIN_PATH" || ! -f "$UI_DIST/index.html" ]]; then
    return 0
  fi
  if [[ ! -f "$FINGERPRINT_FILE" ]] || [[ "$(cat "$FINGERPRINT_FILE" 2>/dev/null || true)" != "$SOURCE_FINGERPRINT" ]]; then
    return 0
  fi
  return 1
}

DID_REBUILD=false
if [[ "$NO_BUILD" == "false" ]] && needs_rebuild; then
  echo "[run] Build is missing or out of date — rebuilding via scripts/setup.sh..."
  start_splash 10 "Checking dependencies..."
  notify "Colab Dashboard is rebuilding" "The sources changed since the last build. The window opens when the build is done (about a minute)."

  ensure_splash_tmpdir
  build_rc_file="$SPLASH_TMPDIR/build.rc"
  rm -f "$build_rc_file"
  # Low priority so a rebuild does not starve other work on this machine.
  while IFS= read -r line; do
    printf '%s\n' "$line"
    handle_build_progress_line "$line"
  done < <(
    set +e
    nice -n 10 "$ROOT_DIR/scripts/setup.sh" 8>&- 9>&- 2>&1
    printf '%s\n' "$?" > "$build_rc_file"
  )
  build_status="$(cat "$build_rc_file" 2>/dev/null || echo 1)"

  if [[ "$build_status" != "0" ]]; then
    stop_splash
    echo "[run] Build failed; the app was not started. See the output above." >&2
    notify -u critical "Colab Dashboard build failed" "The app was not started. Details: journalctl --user -b | grep run.sh, or run ./run.sh in a terminal."
    exit 1
  fi

  splash_update 88 "Finalizing build..."
  mkdir -p "$(dirname "$FINGERPRINT_FILE")"
  compute_source_fingerprint > "$FINGERPRINT_FILE"
  DID_REBUILD=true
  # Drop stale copies of our own crates so target/ does not grow unbounded.
  "$ROOT_DIR/scripts/prune-target.sh" 8>&- 9>&- || true
fi

# Fast path: when no rebuild happened and the exact same desktop binary is already running,
# focus the existing window immediately without showing a splash screen.
if [[ "$DID_REBUILD" == "false" ]] && gui_running && ! running_differs; then
  stop_splash
  echo "[run] Colab Dashboard is already running and up to date — focusing existing window..."
  exec 9>&-
  if focus_existing_via_socket; then
    exit 0
  fi
  exec "$BIN_PATH"
fi

if [[ "$DID_REBUILD" == "true" ]] || running_differs; then
  if gui_running; then
    echo "[run] Stopping older running Colab Dashboard instance..."
    if [[ "$DID_REBUILD" == "true" ]]; then
      start_splash 90 "Stopping previous instance..."
    else
      start_splash "pulse" "Stopping previous instance..."
    fi
    signal_gui TERM
    # Give it up to 10 s to shut down cleanly (tunnels, child processes) before forcing it.
    for _ in $(seq 1 20); do
      gui_running || break
      sleep 0.5
    done
    if gui_running; then
      signal_gui KILL
      sleep 0.5
    fi
  fi
fi

echo "[run] Launching Colab Dashboard..."
if [[ "$DID_REBUILD" == "true" ]]; then
  start_splash 95 "Starting Colab Dashboard..."
else
  start_splash "pulse" "Starting Colab Dashboard..."
fi

# Release the lock: the app must not hold it for its whole lifetime.
exec 9>&-

if splash_alive; then
  "$BIN_PATH" </dev/null >/dev/null 2>&1 8>&- &
  APP_PID=$!
  if wait_for_app_ready "$APP_PID"; then
    exit 0
  else
    rc=$?
    echo "[run] Colab Dashboard exited with status $rc before its window became ready." >&2
    notify -u critical "Colab Dashboard failed to start" "The application exited with status $rc before opening its window."
    exit "$rc"
  fi
fi

exec "$BIN_PATH"
