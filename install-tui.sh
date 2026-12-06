#!/usr/bin/env bash
set -euo pipefail

# fastide-tui installer for Linux
# Usage:
#   ./install-tui.sh              # Build release binary and install to ~/.local/bin
#   ./install-tui.sh --debug      # Build debug binary (faster compile) and install
#   ./install-tui.sh --skip-build # Install already-built binary without recompiling
#   PREFIX=/usr/local ./install-tui.sh

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"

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
            echo "Usage: ./install-tui.sh [--release | --debug] [--skip-build]"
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
    echo "==> Building fastide-tui ($PROFILE)..."
    if [ "$PROFILE" = "release" ]; then
        cargo build --release -p fastide-tui
    else
        cargo build -p fastide-tui
    fi
fi

SRC_BIN="$SCRIPT_DIR/target/$PROFILE/fastide-tui"
if [ ! -f "$SRC_BIN" ]; then
    echo "Error: compiled binary not found at $SRC_BIN" >&2
    exit 1
fi

echo "==> Installing binary to $BIN_DIR/fastide-tui..."
mkdir -p "$BIN_DIR"
rm -f "$BIN_DIR/fastide-tui"
install -m 755 "$SRC_BIN" "$BIN_DIR/fastide-tui"

echo ""
echo "fastide-tui installed successfully!"
echo "  Binary: $BIN_DIR/fastide-tui"

case ":$PATH:" in
    *":$BIN_DIR:"*)
        echo ""
        echo "Run 'fastide-tui' from any terminal."
        ;;
    *)
        echo ""
        echo "Note: $BIN_DIR is not currently in your PATH."
        echo "Add it to your shell config (e.g. fish_add_path $BIN_DIR or export PATH=\"$BIN_DIR:\$PATH\")."
        ;;
esac
