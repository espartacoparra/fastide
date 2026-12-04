# Installing fastIde

## Prerequisites

- [Rust toolchain (rustup / cargo)](https://rustup.rs)

---

## Linux

Run the installer script from the repository root:

```bash
./install.sh
```

This compiles the optimized `release` binary, installs it to `~/.local/bin/fastide`, and registers a desktop launcher entry at `~/.local/share/applications/fastide.desktop`.

Options:
- `./install.sh --debug` — faster debug build for local testing
- `./install.sh --skip-build` — install an already-built binary without recompiling
- `PREFIX=/usr/local ./install.sh` — install into a custom prefix

To uninstall:

```bash
./uninstall.sh
```

---

## Windows (PowerShell)

Run the PowerShell installer from the repository root:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

This compiles the optimized `release` binary, installs `fastide.exe` to `%LOCALAPPDATA%\Programs\fastIde`, adds it to your user `PATH`, and creates a Start Menu shortcut (no Administrator privileges required).

Options:
- `.\install.ps1 -DebugBuild` — faster debug build
- `.\install.ps1 -SkipBuild` — install an already-built binary
- `.\install.ps1 -DesktopShortcut` — also add a Desktop shortcut

To uninstall:

```powershell
powershell -ExecutionPolicy Bypass -File .\uninstall.ps1
```
