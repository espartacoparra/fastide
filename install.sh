#!/usr/bin/env bash
set -euo pipefail

# fastIde installer for Linux
# Usage:
#   ./install.sh              # Build release binary and install to ~/.local
#   ./install.sh --debug      # Build debug binary (faster compile) and install
#   ./install.sh --skip-build # Install already-built binary without recompiling
#   PREFIX=/usr/local ./install.sh

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
APP_DIR="$PREFIX/share/applications"

PROFILE="release"
SKIP_BUILD=0

for arg in "$@"; do
    case "$arg" in
        --debug)
            PROFILE="debug"
            ;;
        --release)
            PROFILE="release"
            ;;
        --skip-build)
            SKIP_BUILD=1
            ;;
        -h|--help)
            echo "Usage: ./install.sh [--release | --debug] [--skip-build]"
            echo "Environment: PREFIX (default: \$HOME/.local)"
            exit 0
            ;;
        *)
            echo "Unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

cd "$SCRIPT_DIR"

if [ "$SKIP_BUILD" -eq 0 ]; then
    if ! command -v cargo >/dev/null 2>&1; then
        echo "Error: Rust/Cargo is not installed." >&2
        echo "Install it from https://rustup.rs and re-run this script." >&2
        exit 1
    fi
    echo "==> Building fastIde ($PROFILE)..."
    if [ "$PROFILE" = "release" ]; then
        cargo build --release -p fastide
    else
        cargo build -p fastide
    fi
fi

SRC_BIN="$SCRIPT_DIR/target/$PROFILE/fastide"
if [ ! -f "$SRC_BIN" ]; then
    echo "Error: compiled binary not found at $SRC_BIN" >&2
    exit 1
fi

echo "==> Installing binary to $BIN_DIR/fastide..."
mkdir -p "$BIN_DIR" "$APP_DIR"
rm -f "$BIN_DIR/fastide"
install -m 755 "$SRC_BIN" "$BIN_DIR/fastide"

ICON_SVG_DIR="$PREFIX/share/icons/hicolor/scalable/apps"
ICON_PNG_DIR="$PREFIX/share/icons/hicolor/256x256/apps"
mkdir -p "$ICON_SVG_DIR" "$ICON_PNG_DIR"
if [ -f "$SCRIPT_DIR/crates/app/assets/fastide.svg" ]; then
    install -m 644 "$SCRIPT_DIR/crates/app/assets/fastide.svg" "$ICON_SVG_DIR/fastide.svg"
fi
if [ -f "$SCRIPT_DIR/crates/app/assets/fastide.png" ]; then
    install -m 644 "$SCRIPT_DIR/crates/app/assets/fastide.png" "$ICON_PNG_DIR/fastide.png"
fi

echo "==> Creating desktop entry at $APP_DIR/fastide.desktop..."
cat > "$APP_DIR/fastide.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=fastIde
Comment=Fast native code editor built with Rust and GPUI
Exec=$BIN_DIR/fastide %F
Icon=fastide
Terminal=false
Categories=Development;IDE;TextEditor;
StartupWMClass=fastide
EOF

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$PREFIX/share/icons/hicolor" >/dev/null 2>&1 || true
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi

echo ""
echo "fastIde installed successfully!"
echo "  Binary:  $BIN_DIR/fastide"
echo "  Desktop: $APP_DIR/fastide.desktop"

case ":$PATH:" in
    *":$BIN_DIR:"*)
        echo ""
        echo "Run 'fastide' from any terminal or launch it from your application menu."
        ;;
    *)
        echo ""
        echo "Note: $BIN_DIR is not currently in your PATH."
        echo "Add this line to your ~/.bashrc or ~/.zshrc:"
        echo "  export PATH=\"$BIN_DIR:\$PATH\""
        ;;
esac
