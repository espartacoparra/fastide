# Installing & Deploying fastIde

`fastIde` ships in two flavors:
- **`fastide`** — Native GPU-accelerated GUI editor (GPUI: Vulkan on Linux/WSL, DirectX 11 on Windows).
- **`fastide-tui`** — Lightweight terminal editor (no GPU/display server required).

## Common Prerequisites

- [Rust toolchain (`rustup` / `cargo`)](https://rustup.rs)
- `git`

---

## Quick Matrix

| Environment | GUI Installer | TUI Installer | Uninstall |
| --- | --- | --- | --- |
| **Arch Linux** | `./install.sh` | `./install-tui.sh` | `./uninstall.sh` / `./uninstall-tui.sh` |
| **Ubuntu / Debian** | `./install.sh` | `./install-tui.sh` | `./uninstall.sh` / `./uninstall-tui.sh` |
| **Fedora** | `./install.sh` | `./install-tui.sh` | `./uninstall.sh` / `./uninstall-tui.sh` |
| **Arch WSL (WSL2/WSLg)** | `./install-wsl.sh` | `./install-tui.sh` | `./uninstall.sh` / `./uninstall-tui.sh` |
| **Ubuntu / Debian WSL (WSL2/WSLg)** | `./install-wsl.sh` | `./install-tui.sh` | `./uninstall.sh` / `./uninstall-tui.sh` |
| **Fedora WSL (WSL2/WSLg)** | `./install-wsl.sh` | `./install-tui.sh` | `./uninstall.sh` / `./uninstall-tui.sh` |
| **Windows (native)** | `.\install.ps1` | `.\install-tui.ps1` | `.\uninstall.ps1` / `.\uninstall-tui.ps1` |

---

## Arch Linux (Native)

### 1. System dependencies (required for GUI)
```bash
sudo pacman -S --needed \
  pkgconf \
  fontconfig \
  libxkbcommon \
  libxkbcommon-x11 \
  libxcb \
  wayland \
  vulkan-icd-loader \
  ttf-dejavu \
  noto-fonts
fc-cache -f
```
*(Ensure you also have the Vulkan driver for your GPU installed, e.g. `vulkan-radeon`, `vulkan-intel`, or `nvidia-utils`.)*

### 2. Build & install
```bash
# GUI (installs to ~/.local/bin/fastide + desktop entry)
./install.sh

# TUI (installs to ~/.local/bin/fastide-tui)
./install-tui.sh
```

---

## Ubuntu / Debian (Native)

### 1. System dependencies (required for GUI)
```bash
sudo apt update && sudo apt install -y \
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
  fonts-dejavu \
  fonts-noto
fc-cache -f
```

### 2. Build & install
```bash
# GUI
./install.sh

# TUI
./install-tui.sh
```

---

## Fedora (Native)

### 1. System dependencies (required for GUI)
```bash
sudo dnf install -y \
  gcc \
  pkgconf-pkg-config \
  fontconfig-devel \
  libxkbcommon-devel \
  libxkbcommon-x11-devel \
  libxcb-devel \
  wayland-devel \
  vulkan-loader-devel \
  mesa-vulkan-drivers \
  dejavu-sans-fonts \
  dejavu-sans-mono-fonts
fc-cache -f
```

### 2. Build & install
```bash
# GUI
./install.sh

# TUI
./install-tui.sh
```

---

## WSL2 / WSLg (Arch WSL, Ubuntu/Debian WSL, Fedora WSL)

### Prerequisites on fresh Ubuntu / Debian WSL
A fresh Ubuntu/Debian WSL image does not include a C compiler/linker (`cc`), which Cargo needs to compile Rust crates (both GUI and TUI):

```bash
sudo apt update && sudo apt install -y build-essential
```

### GUI (all-in-one WSL installer)
Run the WSL installer from the repository root inside your WSL distro:

```bash
chmod +x install-wsl.sh install.sh install-tui.sh
./install-wsl.sh
```

What `./install-wsl.sh` does automatically:
1. Detects your WSL distribution via `/etc/os-release` (**Arch**, **Ubuntu/Debian**, or **Fedora**).
2. Installs build tools (`build-essential` / `base-devel` / `gcc`), all required GPUI build/runtime libraries, **GPU-accelerated Vulkan for WSL2** (`vulkan-dzn` on Arch / `mesa-vulkan-drivers` on Ubuntu/Fedora), `vulkan-tools`, and system fonts (`DejaVu` / `Noto`), then refreshes `fc-cache`.
3. Builds and installs `fastide` via `./install.sh`.
4. Wraps `~/.local/bin/fastide` so it automatically sets `WAYLAND_DISPLAY=""` on WSLg — forcing XWayland so Windows renders a native titlebar (drag, resize, minimize, maximize, close).

### TUI on WSL (no GUI dependencies needed)
```bash
./install-tui.sh
```

### WSL Installer Options
- `./install-wsl.sh --debug` — faster debug build
- `./install-wsl.sh --skip-deps` — skip distro package installation
- `./install-wsl.sh --skip-build` — install existing binary without recompiling
- `PREFIX=/usr/local ./install-wsl.sh` — install into a custom prefix

### Troubleshooting WSL
- Run `fastide -f` (foreground) to see stdout/stderr if the window does not appear.
- Check GPU detection with `vulkaninfo --summary | grep -E "deviceName|driverName"` (you should see `Microsoft Direct3D12 (...)` via `Dozen`).
- If a script fails with `/usr/bin/env: 'bash\r'`, normalize line endings with `sed -i 's/\r$//' *.sh`.

---

## Windows (Native, PowerShell)

### 1. Prerequisites
- [Rust toolchain (`rustup` / `cargo`)](https://rustup.rs)
- [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the **Desktop development with C++** (MSVC linker `link.exe`) workload.

### 2. Build & install
Run from the repository root in PowerShell:

```powershell
# GUI (installs to %LOCALAPPDATA%\Programs\fastIde + Start Menu shortcut + user PATH)
powershell -ExecutionPolicy Bypass -File .\install.ps1

# TUI (installs to %LOCALAPPDATA%\Programs\fastide-tui + user PATH)
powershell -ExecutionPolicy Bypass -File .\install-tui.ps1
```

### Windows Installer Options
- `.\install.ps1 -DebugBuild` — faster debug build
- `.\install.ps1 -SkipBuild` — install already-built binary without recompiling
- `.\install.ps1 -DesktopShortcut` — also create a Desktop shortcut
- `.\install-tui.ps1 -DebugBuild` / `-SkipBuild` — same options for TUI

---

## Linux / WSL Common Options & Uninstalling

### Options for `./install.sh` and `./install-tui.sh`
- `--debug` — faster debug build for local testing
- `--skip-build` — install an already-built binary without recompiling
- `PREFIX=/usr/local ./install.sh` — install into a custom prefix (default: `~/.local`)

### Uninstall

**Linux & WSL:**
```bash
./uninstall.sh      # removes GUI (fastide, fastide-bin, desktop entry, icons)
./uninstall-tui.sh  # removes TUI (fastide-tui)
```

**Windows (PowerShell):**
```powershell
powershell -ExecutionPolicy Bypass -File .\uninstall.ps1
powershell -ExecutionPolicy Bypass -File .\uninstall-tui.ps1
```
