#!/usr/bin/env bash
set -euo pipefail

# fastIde installer for WSL2 / WSLg (Arch, Ubuntu/Debian, Fedora)
# Installs all required GPUI build/runtime dependencies (fontconfig, xkbcommon,
# xcb, wayland, Vulkan D3D12/Mesa drivers, and system fonts), builds fastIde,
# and installs a WSLg-aware launcher that forces X11 (XWayland) so Windows
# provides native titlebar, drag, resize, and close controls.
#
# Usage:
#   ./install-wsl.sh              # Install deps, build release, and install
#   ./install-wsl.sh --debug      # Faster debug build
#   ./install-wsl.sh --skip-deps  # Skip distro package installation
#   ./install-wsl.sh --skip-build # Skip cargo build (use existing binary)
#   PREFIX=/usr/local ./install-wsl.sh

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"

SKIP_DEPS=0
INSTALL_ARGS=()

for arg in "$@"; do
    case "$arg" in
        --debug|--release|--skip-build)
            INSTALL_ARGS+=("$arg")
            ;;
        --skip-deps)
            SKIP_DEPS=1
            ;;
        -h|--help)
            echo "Usage: ./install-wsl.sh [--release | --debug] [--skip-deps] [--skip-build]"
            echo "Environment: PREFIX (default: \$HOME/.local)"
            exit 0
            ;;
        *)
            echo "Unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

detect_distro() {
    DISTRO_ID=""
    DISTRO_LIKE=""
    DISTRO_NAME="unknown"

    if [ -r /etc/os-release ]; then
        # shellcheck disable=SC1091
        . /etc/os-release
        DISTRO_ID="${ID:-}"
        DISTRO_LIKE="${ID_LIKE:-}"
        DISTRO_NAME="${PRETTY_NAME:-${NAME:-$DISTRO_ID}}"
    fi

    case " $DISTRO_ID $DISTRO_LIKE " in
        *" arch "*|*" manjaro "*|*" endeavouros "*|*" cachyos "*)
            DISTRO_FAMILY="arch"
            ;;
        *" ubuntu "*|*" debian "*|*" pop "*|*" linuxmint "*)
            DISTRO_FAMILY="ubuntu"
            ;;
        *" fedora "*|*" rhel "*|*" centos "*)
            DISTRO_FAMILY="fedora"
            ;;
        *)
            if command -v pacman >/dev/null 2>&1; then
                DISTRO_FAMILY="arch"
            elif command -v apt-get >/dev/null 2>&1; then
                DISTRO_FAMILY="ubuntu"
            elif command -v dnf >/dev/null 2>&1; then
                DISTRO_FAMILY="fedora"
            else
                DISTRO_FAMILY="unknown"
            fi
            ;;
    esac
}

install_wsl_deps() {
    detect_distro
    echo "==> Detected distribution: $DISTRO_NAME (family: $DISTRO_FAMILY)"

    local sudo_cmd=""
    if [ "$(id -u)" -ne 0 ]; then
        if command -v sudo >/dev/null 2>&1; then
            sudo_cmd="sudo"
        else
            echo "Error: root privileges or 'sudo' are required to install system packages." >&2
            exit 1
        fi
    fi

    case "$DISTRO_FAMILY" in
        arch)
            echo "==> Installing Arch Linux WSL/GPUI dependencies via pacman..."
            $sudo_cmd pacman -S --needed --noconfirm \
                base-devel \
                pkgconf \
                fontconfig \
                libxkbcommon \
                libxkbcommon-x11 \
                libxcb \
                wayland \
                vulkan-icd-loader \
                vulkan-dzn \
                vulkan-mesa-layers \
                vulkan-tools \
                ttf-dejavu \
                noto-fonts
            ;;
        ubuntu)
            echo "==> Installing Ubuntu/Debian WSL/GPUI dependencies via apt..."
            $sudo_cmd apt-get update
            $sudo_cmd apt-get install -y \
                build-essential \
                pkg-config \
                libfontconfig1-dev \
                libxkbcommon-dev \
                libxkbcommon-x11-dev \
                libxcb1-dev \
                libxcb-shape0-dev \
                libxcb-xfixes0-dev \
                libwayland-dev \
                libvulkan-dev \
                mesa-vulkan-drivers \
                vulkan-tools \
                fonts-dejavu \
                fonts-noto
            ;;
        fedora)
            echo "==> Installing Fedora WSL/GPUI dependencies via dnf..."
            $sudo_cmd dnf install -y \
                gcc \
                pkgconf-pkg-config \
                fontconfig-devel \
                libxkbcommon-devel \
                libxkbcommon-x11-devel \
                libxcb-devel \
                wayland-devel \
                vulkan-loader-devel \
                mesa-vulkan-drivers \
                vulkan-tools \
                dejavu-sans-fonts \
                dejavu-sans-mono-fonts
            ;;
        *)
            echo "Warning: unsupported distribution '$DISTRO_NAME'. Install fontconfig," >&2
            echo "libxkbcommon, libxcb, wayland, Vulkan D3D12/Mesa drivers, and DejaVu/Noto fonts manually." >&2
            ;;
    esac

    if command -v fc-cache >/dev/null 2>&1; then
        echo "==> Refreshing fontconfig cache..."
        fc-cache -f
    fi
}

if [ "$SKIP_DEPS" -eq 0 ]; then
    install_wsl_deps
fi

echo "==> Running Linux build & install..."
PREFIX="$PREFIX" bash "$SCRIPT_DIR/install.sh" "${INSTALL_ARGS[@]}"

# Wrap the installed binary so WSLg always uses X11 (XWayland) with native
# Windows titlebar / move / resize / close decorations instead of Weston's
# borderless Wayland surface.
REAL_BIN="$BIN_DIR/fastide-bin"
WRAPPER_BIN="$BIN_DIR/fastide"

echo "==> Configuring WSLg launcher wrapper at $WRAPPER_BIN..."
mv -f "$WRAPPER_BIN" "$REAL_BIN"
cat > "$WRAPPER_BIN" <<'EOF'
#!/usr/bin/env bash
if [ -n "${WSL_DISTRO_NAME:-}" ] || [ -n "${WSL_INTEROP:-}" ]; then
    export WAYLAND_DISPLAY=""
fi
exec "$(cd "$(dirname "$0")" && pwd)/fastide-bin" "$@"
EOF
chmod 755 "$WRAPPER_BIN"

echo ""
echo "fastIde (WSL) installed successfully!"
echo "  Launcher: $WRAPPER_BIN (forces X11/XWayland on WSLg for native window controls)"
echo "  Binary:   $REAL_BIN"
if command -v vulkaninfo >/dev/null 2>&1; then
    echo ""
    echo "==> Detected Vulkan devices:"
    vulkaninfo --summary 2>/dev/null | grep -E "deviceName|driverName" || true
fi
