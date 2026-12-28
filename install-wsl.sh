#!/usr/bin/env bash
set -euo pipefail

# fastIde installer for WSL2 / WSLg (Arch, Ubuntu/Debian, Fedora)
# Installs required GPUI runtime dependencies (fontconfig, xkbcommon, xcb,
# wayland, Vulkan D3D12/Mesa drivers, and system fonts), downloads the
# precompiled fastIde release (no Rust/Cargo required), and installs a
# WSLg-aware launcher that forces X11 (XWayland) so Windows provides native
# titlebar, drag, resize, and close controls.
#
# Usage:
#   ./install-wsl.sh                    # Install runtime deps + latest precompiled release
#   ./install-wsl.sh --version v0.1.0   # Install a specific release tag
#   ./install-wsl.sh --skip-deps        # Skip distro package installation
#   ./install-wsl.sh --from-source      # Install build deps and compile locally with Cargo
#   ./install-wsl.sh --debug            # Faster debug build (implies --from-source)
#   ./install-wsl.sh --skip-build       # Skip cargo build (implies --from-source)
#   PREFIX=/usr/local ./install-wsl.sh

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"

SKIP_DEPS=0
FROM_SOURCE=0
INSTALL_ARGS=()

while [ $# -gt 0 ]; do
    case "$1" in
        --version)
            if [ $# -lt 2 ]; then
                echo "Error: --version requires a release tag (e.g. v0.1.0)" >&2
                exit 1
            fi
            INSTALL_ARGS+=("$1" "$2")
            shift 2
            ;;
        --version=*)
            INSTALL_ARGS+=("$1")
            shift
            ;;
        --from-source|--debug|--skip-build)
            FROM_SOURCE=1
            INSTALL_ARGS+=("$1")
            shift
            ;;
        --release)
            INSTALL_ARGS+=("$1")
            shift
            ;;
        --skip-deps)
            SKIP_DEPS=1
            shift
            ;;
        -h|--help)
            echo "Usage: ./install-wsl.sh [--version <tag>] [--skip-deps] [--from-source [--release | --debug] [--skip-build]]"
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
            local pkgs=(
                curl
                tar
                fontconfig
                libxkbcommon
                libxkbcommon-x11
                libxcb
                wayland
                vulkan-icd-loader
                vulkan-dzn
                vulkan-mesa-layers
                vulkan-tools
                ttf-dejavu
                noto-fonts
            )
            if [ "$FROM_SOURCE" -eq 1 ]; then
                pkgs+=(base-devel pkgconf)
            fi
            $sudo_cmd pacman -S --needed --noconfirm "${pkgs[@]}"
            ;;
        ubuntu)
            echo "==> Installing Ubuntu/Debian WSL/GPUI dependencies via apt..."
            $sudo_cmd apt-get update
            local pkgs=(
                curl
                tar
                ca-certificates
                libfontconfig1
                libxkbcommon0
                libxkbcommon-x11-0
                libxcb1
                libxcb-shape0
                libxcb-xfixes0
                libwayland-client0
                libvulkan1
                mesa-vulkan-drivers
                vulkan-tools
                fonts-dejavu
                fonts-noto
            )
            if [ "$FROM_SOURCE" -eq 1 ]; then
                pkgs+=(
                    build-essential
                    pkg-config
                    libfontconfig1-dev
                    libxkbcommon-dev
                    libxkbcommon-x11-dev
                    libxcb1-dev
                    libxcb-shape0-dev
                    libxcb-xfixes0-dev
                    libwayland-dev
                    libvulkan-dev
                )
            fi
            $sudo_cmd apt-get install -y "${pkgs[@]}"
            ;;
        fedora)
            echo "==> Installing Fedora WSL/GPUI dependencies via dnf..."
            local pkgs=(
                curl
                tar
                fontconfig
                libxkbcommon
                libxkbcommon-x11
                libxcb
                wayland
                vulkan-loader
                mesa-vulkan-drivers
                vulkan-tools
                dejavu-sans-fonts
                dejavu-sans-mono-fonts
            )
            if [ "$FROM_SOURCE" -eq 1 ]; then
                pkgs+=(
                    gcc
                    pkgconf-pkg-config
                    fontconfig-devel
                    libxkbcommon-devel
                    libxkbcommon-x11-devel
                    libxcb-devel
                    wayland-devel
                    vulkan-loader-devel
                )
            fi
            $sudo_cmd dnf install -y "${pkgs[@]}"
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

echo "==> Running Linux install..."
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
