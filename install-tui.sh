#!/usr/bin/env bash
set -euo pipefail

# fastide-tui installer for Linux
# Installs precompiled binaries from GitHub Releases by default (no Rust/Cargo needed).
#
# Usage:
#   ./install-tui.sh                    # Download latest precompiled release and install to ~/.local/bin
#   ./install-tui.sh --version v0.1.0   # Download a specific release tag
#   ./install-tui.sh --from-source      # Build release binary locally with Cargo and install
#   ./install-tui.sh --debug            # Build debug binary locally (implies --from-source)
#   ./install-tui.sh --skip-build       # Install already-built local target binary (implies --from-source)
#   PREFIX=/usr/local ./install-tui.sh

SCRIPT_PATH="${BASH_SOURCE[0]:-}"
SCRIPT_DIR=""
if [ -n "$SCRIPT_PATH" ] && [ -f "$SCRIPT_PATH" ]; then
    SCRIPT_DIR="$(cd "$(dirname "$SCRIPT_PATH")" && pwd)"
fi

REPO="${FASTIDE_REPO:-espartacoparra/fastide}"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"

VERSION="latest"
FROM_SOURCE=0
PROFILE="release"
SKIP_BUILD=0

while [ $# -gt 0 ]; do
    case "$1" in
        --version)
            if [ $# -lt 2 ]; then
                echo "Error: --version requires a release tag (e.g. v0.1.0)" >&2
                exit 1
            fi
            VERSION="$2"
            shift 2
            ;;
        --version=*)
            VERSION="${1#*=}"
            shift
            ;;
        --from-source)
            FROM_SOURCE=1
            shift
            ;;
        --debug)
            FROM_SOURCE=1
            PROFILE="debug"
            shift
            ;;
        --release)
            PROFILE="release"
            shift
            ;;
        --skip-build)
            FROM_SOURCE=1
            SKIP_BUILD=1
            shift
            ;;
        -h|--help)
            echo "Usage: ./install-tui.sh [--version <tag>] [--from-source [--release | --debug] [--skip-build]]"
            echo "Environment:"
            echo "  PREFIX        Install prefix (default: \$HOME/.local)"
            echo "  FASTIDE_REPO  GitHub repository (default: espartacoparra/fastide)"
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            exit 1
            ;;
    esac
done

download_file() {
    local url="$1"
    local dest="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL "$url" -o "$dest"
    elif command -v wget >/dev/null 2>&1; then
        wget -qO "$dest" "$url"
    else
        echo "Error: neither 'curl' nor 'wget' is installed." >&2
        exit 1
    fi
}

verify_sha256() {
    local sums_file="$1"
    local archive_path="$2"
    local archive_name="$3"
    local expected actual
    expected="$(awk -v name="$archive_name" '$2 == name || $2 == ("*" name) { print tolower($1); exit }' "$sums_file")"
    if [ -z "$expected" ]; then
        echo "Error: checksum entry for $archive_name not found in SHA256SUMS.txt" >&2
        exit 1
    fi
    if command -v sha256sum >/dev/null 2>&1; then
        actual="$(sha256sum "$archive_path" | awk '{ print tolower($1) }')"
    elif command -v shasum >/dev/null 2>&1; then
        actual="$(shasum -a 256 "$archive_path" | awk '{ print tolower($1) }')"
    else
        echo "Warning: neither 'sha256sum' nor 'shasum' found; skipping checksum verification." >&2
        return 0
    fi
    if [ "$actual" != "$expected" ]; then
        echo "Error: SHA256 mismatch for $archive_name" >&2
        echo "  expected: $expected" >&2
        echo "  actual:   $actual" >&2
        exit 1
    fi
}

TMP_DIR=""
cleanup() {
    if [ -n "$TMP_DIR" ] && [ -d "$TMP_DIR" ]; then
        rm -rf "$TMP_DIR"
    fi
}
trap cleanup EXIT

SRC_BIN=""

if [ "$FROM_SOURCE" -eq 1 ]; then
    if [ -z "$SCRIPT_DIR" ] || [ ! -f "$SCRIPT_DIR/Cargo.toml" ]; then
        echo "Error: --from-source must be run from a cloned fastIde repository." >&2
        exit 1
    fi
    cd "$SCRIPT_DIR"
    if [ "$SKIP_BUILD" -eq 0 ]; then
        if ! command -v cargo >/dev/null 2>&1; then
            echo "Error: Rust/Cargo is not installed." >&2
            echo "Run './install-tui.sh' without --from-source to install the precompiled release, or install Rust from https://rustup.rs." >&2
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
else
    ARCH="$(uname -m)"
    case "$ARCH" in
        x86_64|amd64)
            TARGET="linux-x86_64"
            ;;
        *)
            echo "Error: no precompiled Linux binary available for architecture '$ARCH'." >&2
            echo "Clone the repository and run './install-tui.sh --from-source' instead." >&2
            exit 1
            ;;
    esac

    ARCHIVE="fastide-${TARGET}.tar.gz"
    if [ "$VERSION" = "latest" ]; then
        BASE_URL="https://github.com/${REPO}/releases/latest/download"
    else
        BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
    fi

    TMP_DIR="$(mktemp -d)"
    echo "==> Downloading fastide-tui (${VERSION}, ${TARGET}) from ${REPO}..."
    download_file "${BASE_URL}/${ARCHIVE}" "${TMP_DIR}/${ARCHIVE}"
    download_file "${BASE_URL}/SHA256SUMS.txt" "${TMP_DIR}/SHA256SUMS.txt"

    echo "==> Verifying SHA256 checksum..."
    verify_sha256 "${TMP_DIR}/SHA256SUMS.txt" "${TMP_DIR}/${ARCHIVE}" "${ARCHIVE}"

    echo "==> Extracting ${ARCHIVE}..."
    tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "${TMP_DIR}"

    SRC_BIN="${TMP_DIR}/fastide-${TARGET}/fastide-tui"
fi

if [ ! -f "$SRC_BIN" ]; then
    echo "Error: binary not found at $SRC_BIN" >&2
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
