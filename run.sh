#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_PATH="$ROOT_DIR/src-tauri/target/release/colab-dashboard"
UI_DIST="$ROOT_DIR/ui/dist"
FINGERPRINT_FILE="$ROOT_DIR/src-tauri/target/release/.build-fingerprint"

export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$HOME/.bun/bin:$PATH"

REBUILD=false
NO_BUILD=false
for arg in "$@"; do
  case "$arg" in
    --rebuild) REBUILD=true ;;
    --no-build) NO_BUILD=true ;;
  esac
done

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

# One run.sh at a time. Without this, a second launch while the first is still rebuilding starts a
# second build (rewriting ui/dist under the first one) and, once done, kills the window the first
# run has just opened. The lock is taken before the rebuild decision and released before the app
# starts (fd 9 is closed for every child, so neither the build nor the app inherits it).
LOCK_FILE="$ROOT_DIR/src-tauri/target/.run.lock"
mkdir -p "$(dirname "$LOCK_FILE")"
exec 9>"$LOCK_FILE"
if ! flock -n 9; then
  echo "[run] Another run.sh is already building or launching — waiting for it to finish..."
  notify "Colab Dashboard is already starting" "Another launch is still building; the window will open when it is done."
  flock 9
fi

# Computed under the lock, so a run that waited sees the build the other run just finished.
SOURCE_FINGERPRINT="$(compute_source_fingerprint)"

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
  notify "Colab Dashboard is rebuilding" "The sources changed since the last build. The window opens when the build is done (about a minute)."
  # Low priority so a rebuild does not starve other work on this machine.
  if ! nice -n 10 "$ROOT_DIR/scripts/setup.sh" 9>&-; then
    echo "[run] Build failed; the app was not started. See the output above." >&2
    notify -u critical "Colab Dashboard build failed" "The app was not started. Details: journalctl --user -b | grep run.sh, or run ./run.sh in a terminal."
    exit 1
  fi
  mkdir -p "$(dirname "$FINGERPRINT_FILE")"
  compute_source_fingerprint > "$FINGERPRINT_FILE"
  DID_REBUILD=true
  # Drop stale copies of our own crates so target/ does not grow unbounded.
  "$ROOT_DIR/scripts/prune-target.sh" 9>&- || true
fi

# PIDs of running desktop app (GUI) instances only. The MCP stdio bridge (`--mcp`) and Blender CLI
# runs share the executable name but belong to AI clients and terminals; they are never stopped.
gui_pids() {
  "$ROOT_DIR/scripts/gui-pids.sh" 2>/dev/null || true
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
    if [[ -r "/proc/$pid/exe" ]]; then
      exe="$(readlink -f "/proc/$pid/exe" 2>/dev/null || true)"
      if [[ -n "$exe" && "$exe" != "$expected" ]]; then
        return 0
      fi
    fi
  done < <(gui_pids)
  return 1
}

if [[ "$DID_REBUILD" == "true" ]] || running_differs; then
  if gui_running; then
    echo "[run] Stopping older running Colab Dashboard instance..."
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
# Release the lock: the app must not hold it for its whole lifetime.
exec 9>&-
exec "$BIN_PATH"
