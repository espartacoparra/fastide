#!/usr/bin/env bash
set -euo pipefail

# fastIde installer for Linux
# Installs precompiled binaries from GitHub Releases by default (no Rust/Cargo needed).
#
# Usage:
#   ./install.sh                    # Download latest precompiled release and install to ~/.local
#   ./install.sh --version v0.1.0   # Download a specific release tag
#   ./install.sh --from-source      # Build release binary locally with Cargo and install
#   ./install.sh --debug            # Build debug binary locally with Cargo (implies --from-source)
#   ./install.sh --skip-build       # Install already-built local target binary (implies --from-source)
#   PREFIX=/usr/local ./install.sh

SCRIPT_PATH="${BASH_SOURCE[0]:-}"
SCRIPT_DIR=""
if [ -n "$SCRIPT_PATH" ] && [ -f "$SCRIPT_PATH" ]; then
    SCRIPT_DIR="$(cd "$(dirname "$SCRIPT_PATH")" && pwd)"
fi

REPO="${FASTIDE_REPO:-espartacoparra/fastide}"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
APP_DIR="$PREFIX/share/applications"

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
            echo "Usage: ./install.sh [--version <tag>] [--from-source [--release | --debug] [--skip-build]]"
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
SRC_SVG=""
SRC_PNG=""

if [ "$FROM_SOURCE" -eq 1 ]; then
    if [ -z "$SCRIPT_DIR" ] || [ ! -f "$SCRIPT_DIR/Cargo.toml" ]; then
        echo "Error: --from-source must be run from a cloned fastIde repository." >&2
        exit 1
    fi
    cd "$SCRIPT_DIR"
    if [ "$SKIP_BUILD" -eq 0 ]; then
        if ! command -v cargo >/dev/null 2>&1; then
            echo "Error: Rust/Cargo is not installed." >&2
            echo "Run './install.sh' without --from-source to install the precompiled release, or install Rust from https://rustup.rs." >&2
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
    SRC_SVG="$SCRIPT_DIR/crates/app/assets/fastide.svg"
    SRC_PNG="$SCRIPT_DIR/crates/app/assets/fastide.png"
else
    ARCH="$(uname -m)"
    case "$ARCH" in
        x86_64|amd64)
            TARGET="linux-x86_64"
            ;;
        *)
            echo "Error: no precompiled Linux binary available for architecture '$ARCH'." >&2
            echo "Clone the repository and run './install.sh --from-source' instead." >&2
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
    echo "==> Downloading fastIde (${VERSION}, ${TARGET}) from ${REPO}..."
    download_file "${BASE_URL}/${ARCHIVE}" "${TMP_DIR}/${ARCHIVE}"
    download_file "${BASE_URL}/SHA256SUMS.txt" "${TMP_DIR}/SHA256SUMS.txt"

    echo "==> Verifying SHA256 checksum..."
    verify_sha256 "${TMP_DIR}/SHA256SUMS.txt" "${TMP_DIR}/${ARCHIVE}" "${ARCHIVE}"

    echo "==> Extracting ${ARCHIVE}..."
    tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "${TMP_DIR}"

    STAGE_DIR="${TMP_DIR}/fastide-${TARGET}"
    SRC_BIN="${STAGE_DIR}/fastide"
    SRC_SVG="${STAGE_DIR}/fastide.svg"
    SRC_PNG="${STAGE_DIR}/fastide.png"
fi

if [ ! -f "$SRC_BIN" ]; then
    echo "Error: binary not found at $SRC_BIN" >&2
    exit 1
fi

echo "==> Installing binary to $BIN_DIR/fastide..."
mkdir -p "$BIN_DIR" "$APP_DIR"
rm -f "$BIN_DIR/fastide"
install -m 755 "$SRC_BIN" "$BIN_DIR/fastide"

ICON_SVG_DIR="$PREFIX/share/icons/hicolor/scalable/apps"
ICON_PNG_DIR="$PREFIX/share/icons/hicolor/256x256/apps"
mkdir -p "$ICON_SVG_DIR" "$ICON_PNG_DIR"
if [ -n "$SRC_SVG" ] && [ -f "$SRC_SVG" ]; then
    install -m 644 "$SRC_SVG" "$ICON_SVG_DIR/fastide.svg"
fi
if [ -n "$SRC_PNG" ] && [ -f "$SRC_PNG" ]; then
    install -m 644 "$SRC_PNG" "$ICON_PNG_DIR/fastide.png"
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
