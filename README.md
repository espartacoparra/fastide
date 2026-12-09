# fastIde

A fast, native desktop code editor built with Rust and GPUI.

## Highlights

- **Fast core editing:** Piece-table + memory-mapped buffer (`text-core`), multi-cursor, soft word wrap (`Alt+Z`), LF/CRLF switching, in-file & workspace regex search/replace, and unsaved-changes close confirmation.
- **Multi-root workspaces:** Open and search across multiple project folders simultaneously with live file watching and session persistence.
- **Customizable UI:** 12 built-in themes (Dark+, Light+, High Contrast, Dracula, One Dark Pro, Tokyo Night, Catppuccin Mocha, Gruvbox Dark, Nord, Solarized Dark, Monokai Pro, GitHub Dark) with live preview, layout presets, a custom layout builder, and live-reloading `settings.json`.
- **Language intelligence (LSP):** Diagnostics, go-to-definition, floating hover popup, inline completions, references, document formatting (`Shift+Alt+F`), and workspace rename.
- **Developer tools:** Multi-repo Git panel (right-click repo actions, side-by-side diff, branches, fetch/pull/push, stash) and an integrated native PTY terminal (`Ctrl+:`).

---

## Installation

### Prerequisites

- [Rust toolchain (`rustup` / `cargo`)](https://rustup.rs)
- [Git](https://git-scm.com)

### 1. Clone the repository

First, clone this repository and move into its root directory. **All Linux and Windows installation commands below must be run from inside the cloned repository folder**:

```bash
git clone https://github.com/espartacoparra/fastide.git
cd fastide
```

### Linux

From inside the cloned `fastide` directory, run the installer:

```bash
./install.sh
```

This builds the optimized `release` binary, installs it to `~/.local/bin/fastide` (no `sudo` required), and creates a desktop entry at `~/.local/share/applications/fastide.desktop`.

Options:
- `./install.sh --debug` — faster debug build for local testing
- `./install.sh --skip-build` — install an already-built binary without recompiling
- `PREFIX=/usr/local ./install.sh` — install into a custom prefix

To uninstall (from inside the cloned `fastide` directory):

```bash
./uninstall.sh
```

### Windows (PowerShell)

From inside the cloned `fastide` directory (`cd fastide`), run the installer:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

This builds the optimized `release` binary, installs `fastide.exe` to `%LOCALAPPDATA%\Programs\fastIde`, adds it to your user `PATH`, and creates a Start Menu shortcut (no Administrator privileges required).

Options:
- `.\install.ps1 -DebugBuild` — faster debug build
- `.\install.ps1 -SkipBuild` — install an already-built binary without recompiling
- `.\install.ps1 -DesktopShortcut` — also create a Desktop shortcut

To uninstall (from inside the cloned `fastide` directory):

```powershell
powershell -ExecutionPolicy Bypass -File .\uninstall.ps1
```

---

## Updating

The installers always compile from the current source tree and overwrite the installed binary cleanly. After pulling or making changes, simply re-run `./install.sh` (Linux) or `.\install.ps1` (Windows — close `fastide` first on Windows).

---

## Essential Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+P` | Quick Open File |
| `Ctrl+Shift+P` | Command Palette |
| `Ctrl+Shift+F` | Global Search & Replace |
| `Ctrl+:` | Toggle Terminal |
| `Ctrl+B` | Toggle Primary Sidebar |
| `Ctrl+Alt+B` | Toggle Source Control |
| `Ctrl+S` / `Ctrl+Shift+S` | Save / Save As |
| `Alt+Z` | Toggle Word Wrap |
| `Shift+Alt+F` | Format Document (LSP) |
| `Shift+F12` | Go to References (LSP) |

---

## Project Docs

- [ROADMAP.md](ROADMAP.md) — Current progress and planned milestones
- [PLAN.md](PLAN.md) — Architecture and design plan
