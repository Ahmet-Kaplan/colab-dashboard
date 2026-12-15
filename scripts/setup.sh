#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
UI_DIR="$ROOT_DIR/ui"
TAURI_DIR="$ROOT_DIR/src-tauri"

info()  { printf "\033[1;34m[setup]\033[0m %s\n" "$*"; }
warn()  { printf "\033[1;33m[warn]\033[0m  %s\n" "$*"; }
ok()    { printf "\033[1;32m[ok]\033[0m    %s\n" "$*"; }
fail()  { printf "\033[1;31m[error]\033[0m %s\n" "$*" >&2; exit 1; }

info "Colab Dashboard — Linux/macOS one-command setup"
info "Project root: $ROOT_DIR"

# 1. Check OS system dependencies on Linux (Tauri v2 / WebKit2GTK)
if [[ "$(uname -s)" == "Linux" ]]; then
  if command -v pkg-config >/dev/null 2>&1; then
    MISSING_PKGS=()
    for lib in webkit2gtk-4.1 gtk+-3.0 librsvg-2.0 openssl; do
      if ! pkg-config --exists "$lib" 2>/dev/null; then
        MISSING_PKGS+=("$lib")
      fi
    done
    if [[ ${#MISSING_PKGS[@]} -gt 0 ]]; then
      warn "Missing Linux system libraries for Tauri v2: ${MISSING_PKGS[*]}"
      cat <<'EOF'
Install them using your distro package manager, then re-run scripts/setup.sh:
  Ubuntu / Debian:
    sudo apt-get update && sudo apt-get install -y \
      libwebkit2gtk-4.1-dev build-essential curl wget file \
      libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev pkg-config \
      gstreamer1.0-plugins-base gstreamer1.0-plugins-good
  Arch Linux:
    sudo pacman -S --needed webkit2gtk-4.1 base-devel curl wget file \
      openssl appmenu-gtk-module libappindicator-gtk3 librsvg pkgconf \
      gst-plugins-base gst-plugins-good
  Fedora:
    sudo dnf install -y webkit2gtk4.1-devel openssl-devel curl wget file \
      libappindicator-gtk3-devel librsvg2-devel pkg-config gcc-c++ \
      gstreamer1-plugins-base gstreamer1-plugins-good
EOF
      fail "Please install the missing system packages above first."
    else
      ok "Linux Tauri v2 system libraries detected."
    fi
  else
    warn "pkg-config not found; skipping native library check."
  fi

  # WebKit2GTK requires GStreamer autoaudiosink + wavparse (gst-plugins-good) for in-WebView
  # <audio>; without them WebKitWebProcess aborts on <audio> mount, so the app falls back to a
  # native system player. Warn here so users can install the plugin package if desired.
  if command -v gst-inspect-1.0 >/dev/null 2>&1; then
    MISSING_GST=()
    for gst_elem in autoaudiosink wavparse; do
      if ! gst-inspect-1.0 --exists "$gst_elem" >/dev/null 2>&1; then
        MISSING_GST+=("$gst_elem")
      fi
    done
    if [[ ${#MISSING_GST[@]} -gt 0 ]]; then
      warn "Missing GStreamer audio elements for WebKit2GTK (${MISSING_GST[*]}). Built-in <audio> will use the native player fallback until gst-plugins-good is installed."
      info "  Arch: sudo pacman -S --needed gst-plugins-good | Ubuntu/Debian: sudo apt-get install -y gstreamer1.0-plugins-good | Fedora: sudo dnf install -y gstreamer1-plugins-good"
    else
      ok "Linux GStreamer audio plugins (autoaudiosink, wavparse) detected."
    fi
  fi
fi

# 2. Check / install Rust toolchain
if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
  info "Rust toolchain not found. Installing via rustup..."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
fi
ok "Rust: $(rustc --version)"

# 3. Check / install uv + google-colab-cli
if ! command -v uv >/dev/null 2>&1; then
  info "Installing uv (fast Python package/tool manager)..."
  curl -LsSf https://astral.sh/uv/install.sh | sh
  export PATH="$HOME/.local/bin:$PATH"
fi
ok "uv: $(uv --version)"

if ! command -v colab >/dev/null 2>&1; then
  info "Installing google-colab-cli via uv tool..."
  uv tool install google-colab-cli
  export PATH="$HOME/.local/bin:$PATH"
fi
if command -v colab >/dev/null 2>&1; then
  ok "colab CLI: $(colab version 2>/dev/null || echo installed)"
else
  warn "colab CLI installed to ~/.local/bin — ensure \$HOME/.local/bin is in your PATH."
fi

# 4. Check JS runtime (bun preferred, npm fallback)
if command -v bun >/dev/null 2>&1; then
  JS_PM="bun"
  ok "bun: $(bun --version)"
elif command -v npm >/dev/null 2>&1; then
  JS_PM="npm"
  ok "npm: $(npm --version)"
else
  info "Installing bun..."
  curl -fsSL https://bun.sh/install | bash
  export PATH="$HOME/.bun/bin:$PATH"
  JS_PM="bun"
  ok "bun: $(bun --version)"
fi

# 5. Install UI dependencies and build ui/dist
info "Installing UI dependencies with $JS_PM..."
cd "$UI_DIR"
if [[ "$JS_PM" == "bun" ]]; then
  bun install
  info "Building frontend (ui/dist)..."
  bun run build
else
  npm install
  info "Building frontend (ui/dist)..."
  npm run build
fi
ok "Frontend built at $UI_DIR/dist"

# 6. Build release Rust/Tauri desktop binary with embedded frontend assets (custom-protocol)
info "Building release binary with embedded UI (this may take a few minutes on the first run)..."
cd "$TAURI_DIR"
cargo build --release --features custom-protocol
ok "Release binary ready: $TAURI_DIR/target/release/colab-dashboard"

# Record source fingerprint so run.sh recognizes this fresh build without a redundant rebuild.
if command -v sha256sum >/dev/null 2>&1; then
  REV="nogit"
  DIRTY=""
  if command -v git >/dev/null 2>&1 && git -C "$ROOT_DIR" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    REV="$(git -C "$ROOT_DIR" rev-parse HEAD 2>/dev/null || echo nogit)"
    DIRTY="$(git -C "$ROOT_DIR" status --porcelain --untracked-files=all -- \
      src-tauri ui/src ui/index.html ui/package.json ui/vite.config.ts ui/tsconfig.json colab-workers 2>/dev/null \
      | sha256sum | awk '{print $1}')"
  fi
  TREE_HASH="$(find \
    "$ROOT_DIR/src-tauri/src" "$ROOT_DIR/src-tauri/icons" \
    "$ROOT_DIR/src-tauri/Cargo.toml" "$ROOT_DIR/src-tauri/Cargo.lock" \
    "$ROOT_DIR/src-tauri/tauri.conf.json" "$ROOT_DIR/src-tauri/build.rs" \
    "$ROOT_DIR/ui/src" "$ROOT_DIR/ui/index.html" "$ROOT_DIR/ui/package.json" \
    "$ROOT_DIR/ui/vite.config.ts" "$ROOT_DIR/ui/tsconfig.json" "$ROOT_DIR/colab-workers" \
    \( -name target -o -name node_modules -o -name dist -o -name __pycache__ -o -name .pytest_cache \) -prune \
    -o -type f -printf '%p %s %T@\n' 2>/dev/null | LC_ALL=C sort | sha256sum | awk '{print $1}')"
  printf '%s:%s:%s\n' "$REV" "$DIRTY" "$TREE_HASH" > "$TAURI_DIR/target/release/.build-fingerprint"
fi

echo ""
ok "Setup complete! Launch the app anytime with: ./run.sh"
info "Tip: Run 'colab usage' once in your terminal if you haven't signed into Google Colab yet."
