# fastIde — Plan: lightweight VSCode-like code editor in Rust (from scratch)

## Goal

A **native, lightweight** desktop code editor written in Rust that **looks like VSCode**, with language intelligence via **LSP**.

"Lightweight" here means: no Electron, no Node.js, no webview — a single native binary that renders directly with the GPU.

## Layout (fixed for v1)

```
┌────┬──────────────┬─────────────────────────────────┬────────────────┐
│ AB │ EXPLORER     │ [tab.rs] [main.rs] [Cargo.toml] │ SOURCE CONTROL │
│    │ ▾ src        │                                 │ Message...     │
│ 📁 │   main.rs    │   1  fn main() {                │ ▾ Changes (3)  │
│ 🔍 │   lib.rs     │   2      println!("hi");        │   M main.rs    │
│ ⎇  │ ▸ assets     │   3  }                          │   A lib.rs     │
│    │   Cargo.toml │            EDITOR               │   D old.rs     │
│    │              ├─────────────────────────────────┤ ▾ Staged (1)   │
│    │              │ TERMINAL                        │   M Cargo.toml │
│    │              │ $ cargo run                     │                │
├────┴──────────────┴─────────────────────────────────┴────────────────┤
│ ⎇ main  ⟳  ✖ 0 ⚠ 2              Ln 2, Col 5  UTF-8  LF  Rust        │
└──────────────────────────────────────────────────────────────────────┘
```

| Zone | Content |
|---|---|
| Activity bar (far left) | Explorer, Search, Source Control icons (Codicons) |
| Left sidebar | Explorer: folders & files tree |
| Center top | Editor with tabs and splits |
| Center bottom | Integrated terminal (spans only the editor column, like VSCode "panel alignment: center") |
| Right sidebar | Git changes: commit box, Changes / Staged lists, inline diff on click |
| Status bar | Branch, diagnostics count, cursor position, encoding, EOL, language |

All panels are resizable and toggleable (`Ctrl+B` left, `` Ctrl+` `` terminal, `Ctrl+Alt+B` right), using VSCode's default Dark+ colors.

## Scope decisions

| Topic | Decision |
|---|---|
| Frontend | **Native GUI** (not TUI): the only way to get close to VSCode's look |
| Language support | LSP (rust-analyzer, typescript-language-server, pyright, gopls…) |
| VSCode extensions | No extension host. Reuse *declarative* contributions only: themes, snippets, grammars, icon themes, `language-configuration.json` |
| Plugins | Later (WASM or TypeScript-in-sandbox like Fresh) |
| Platforms | Linux first, then macOS / Windows |

## Keybindings (VSCode-compatible, Fresh-style keymaps)

Same approach as Fresh: **named keymap presets** plus user overrides, with **`vscode` as the default preset**.

| Layer (later wins) | Source |
|---|---|
| 1. Preset | Built-in keymap: `vscode` (default), later `emacs`, `macos` |
| 2. User overrides | `keybindings.json` in **VSCode's exact format** |

```jsonc
// ~/.config/fastide/keybindings.json — same schema as VSCode
[
  { "key": "ctrl+shift+d", "command": "editor.action.copyLinesDownAction", "when": "editorTextFocus" },
  { "key": "ctrl+k ctrl+s", "command": "workbench.action.openGlobalKeybindings" },
  { "key": "ctrl+p", "command": "-workbench.action.quickOpen" } // "-" removes a binding
]
```

Requirements:
- **VSCode command IDs** (`workbench.action.quickOpen`, `editor.action.addSelectionToNextFindMatch`…), so a user's existing VSCode `keybindings.json` can be imported as-is (unknown commands are reported, not fatal).
- **Chords** (`Ctrl+K Ctrl+C`), with a status bar hint while a chord is pending.
- **`when` clauses** with context keys: `editorTextFocus`, `terminalFocus`, `sideBarFocus`, `scmFocus`, `editorHasSelection`, `inQuickOpen`… (small expression parser: `&&`, `||`, `!`, `==`).
- **Terminal focus**: keys go to the shell, except a skip list (like VSCode's `commandsToSkipShell`: `Ctrl+P`, `Ctrl+Shift+P`, `` Ctrl+` ``…).
- **Per-platform defaults**: `Ctrl` on Linux/Windows, `Cmd` on macOS.
- **Keymap switcher** in the command palette ("Select Keybinding Map") and conflict detection.
- Keybinding editor UI (`Ctrl+K Ctrl+S`): phase 10.

Core VSCode shortcuts required in the MVP:

| Shortcut | Action |
|---|---|
| `Ctrl+P` / `Ctrl+Shift+P` | Quick open / command palette |
| `Ctrl+B` / `Ctrl+Alt+B` / `` Ctrl+` `` | Toggle explorer / Git panel / terminal |
| `Ctrl+Shift+E` / `Ctrl+Shift+G` | Focus explorer / source control |
| `Ctrl+D` / `Ctrl+Alt+↑↓` / `Alt+Click` | Multi-cursor |
| `Alt+↑↓` / `Shift+Alt+↑↓` | Move / copy line |
| `Ctrl+/` / `Ctrl+Shift+K` | Toggle comment / delete line |
| `Ctrl+F` / `Ctrl+H` / `Ctrl+Shift+F` | Find / replace / global search |
| `F12` / `F2` / `Ctrl+.` / `Ctrl+Space` | Go to definition / rename / quick fix / completion |
| `Ctrl+Tab` / `Ctrl+W` / `Ctrl+\` | Switch tab / close tab / split editor |
| `Ctrl+G` / `Ctrl+Shift+O` | Go to line / go to symbol |

### Non-goals (v1)
Extension host, Remote/SSH, notebooks, web version, Live Share, debugger.

## Lightweight budget (targets, measured in CI from phase 2)

| Metric | Target |
|---|---|
| Cold start to usable window | < 300 ms |
| Idle RAM (one small project open) | < 150 MB |
| Open 1 GB file | < 1 s, without loading it fully into RAM |
| Typing latency | < 16 ms (one frame at 60 Hz) |
| Binary | single executable, no runtime dependencies |

Rules to stay light: lazy-start everything (LSP servers, terminal, Git scan) only when needed; no background indexing by default; virtualized lists (explorer, Git changes) so only visible rows are rendered.

## Stack

| Concern | Choice | Why |
|---|---|---|
| UI | **GPUI** + `gpui-component` | Built for editors (Zed); GPU rendering; `gpui-component` already ships dock panels, tree view, tabs, resizable splits |
| Text buffer | **Own piece tree** with lazy file loading | Same idea as VSCode internally and Fresh: huge files without loading everything. Fallback: `ropey` if it slows us down |
| Syntax | `tree-sitter` | Incremental highlighting, folding, brackets |
| LSP | `lsp-types` + `tokio` | JSON-RPC over stdio |
| Terminal | `alacritty_terminal` + `portable-pty` | Proven VT emulation, rendered with GPUI |
| Git | `gix` (gitoxide) | Pure Rust; status, diff, stage, commit |
| Quick open | `nucleo` | Fast fuzzy matching |
| Global search | `ignore` + `grep-searcher` | ripgrep's engine (same as VSCode) |
| File watching | `notify` | Keeps explorer & Git panel in sync |
| Config | `serde` + JSONC | `settings.json` / `keybindings.json` like VSCode |
| Assets | Dark+ theme JSON, Codicons, JetBrains Mono | VSCode look out of the box |

## Architecture

Hexagonal: the core knows **nothing** about GPUI. The UI is an adapter, so the core stays testable and the UI framework stays replaceable (even a TUI later).

```mermaid
flowchart TD
    UI["app (GPUI workbench: explorer, editor, terminal, git panel)"] --> CMD["commands (registry, keybindings, palette)"]
    UI --> THEME["theme"]
    CMD --> CORE["text-core (piece tree, cursors, undo)"]
    CMD --> WS["workspace (file tree, watcher, search)"]
    CMD --> GIT["git (status, diff, stage, commit)"]
    CMD --> TERM["terminal (pty + VT)"]
    CMD --> LSP["lsp-client"]
    CMD --> SYN["syntax (tree-sitter)"]
    CMD --> CFG["config"]
    UI --> KEY["keymap (presets, keybindings.json, when)"]
    KEY --> CMD
    EXT["vscode-compat"] --> THEME
    EXT --> SYN
```

```
fastIde/
├── Cargo.toml              # [workspace]
├── crates/
│   ├── text-core/          # Piece tree, multi-cursor, edits, undo/redo (pure)
│   ├── syntax/             # tree-sitter
│   ├── theme/              # VSCode theme JSON → resolved colors
│   ├── config/             # settings / keybindings (JSONC)
│   ├── commands/           # Command registry (VSCode IDs), context keys
│   ├── keymap/             # Presets, keybindings.json, chords, `when` parser, resolver
│   ├── workspace/          # File tree model, watcher, quick open, search
│   ├── git/                # Status, hunks, stage/unstage, commit
│   ├── terminal/           # PTY + VT state (no rendering)
│   ├── lsp-client/         # Server lifecycle + protocol
│   ├── vscode-compat/      # Declarative VSCode contributions
│   └── app/                # GPUI binary: the only crate that depends on GPUI
└── assets/                 # Dark+ theme, Codicons, fonts
```

## Roadmap (each phase ends with something runnable)

| # | Phase | Definition of done |
|---|---|---|
| 0 | **Setup** | Rust toolchain, Cargo workspace, clippy/rustfmt, CI, perf benchmark harness |
| 1 | **Text core** | Piece tree with lazy loading, cursors & multi-cursor, selections, undo/redo grouping, motions. Fully unit tested, no UI |
| 2 | **Editor view** | Window opens/edits/saves a file: monospace text, gutter, scrolling, cursor, mouse selection, clipboard, IME basics |
| 3 | **Workbench shell + keymap** | The layout above with real resizable docks, activity bar, tabs, status bar, command palette, Dark+ colors. `keymap` crate: `vscode` preset, user `keybindings.json`, chords, `when` clauses |
| 4 | **Explorer** | Folder tree (virtualized), open/create/rename/delete, file watcher, file icons |
| 5 | **Terminal panel** | Bottom-center terminal, multiple tabs, shell detection, resize |
| 6 | **Git panel** | Right sidebar: Changes / Staged lists, stage/unstage, commit, inline diff view, gutter decorations, branch in status bar |
| 7 | **Syntax + LSP** | tree-sitter highlighting (Rust, TS/JS, Python, JSON, Markdown), diagnostics, completion, hover, go to definition, rename, format |
| 8 | **Search** | Ctrl+P quick open, find/replace in file, global search (Ctrl+Shift+F) |
| 9 | **VSCode compat** | Load themes, snippets, icon themes, language configs from VSCode extensions |
| 10 | **Later** | Plugins, debugger (DAP), settings UI, session restore |

**MVP = phases 0–7**: your exact layout working, with a real editor, terminal, Git and LSP.

## Risks

> [!WARNING]
> - **GPUI API churn**: pin an exact version; only `app/` depends on it.
> - **Text rendering & IME on Linux** (Wayland vs X11): test in phase 2, not later.
> - **Own piece tree** is the hardest pure-logic piece: TDD + property tests (`proptest`) against a naive `String` model.
> - **Scope creep**: don't start phase N+1 until phase N is usable daily.

## Working conventions

- TDD for all pure crates; property tests for `text-core`; table tests for `keymap` (`when` parser, chord resolution, override/removal order).
- Small PRs per phase; conventional commits.
- Perf budget checked in CI: a regression fails the build.
