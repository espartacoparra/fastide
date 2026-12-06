# Agent Guidelines for fastIde

`fastIde` is a cross-platform native editor (Linux & Windows) built with Rust and GPUI. When making changes, follow these rules so Windows builds stay as fast and clean as Linux builds.

## Windows & Cross-Platform Rules

1. **GUI Subsystem & Detaching (`crates/app/src/main.rs`)**
   - Keep `#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]` in `crates/app/src/main.rs` so launching `fastide.exe` never opens a console window.
   - Keep `spawn_detached` gated to `#[cfg(unix)]`. On Windows, a GUI-subsystem binary already detaches from `cmd.exe` / PowerShell automatically without double-spawning.

2. **Suppress Console Windows on All Subprocesses (`CREATE_NO_WINDOW`)**
   - Whenever you spawn a child process with `std::process::Command` (Git, LSP servers, formatters, CLI tools, etc.), set `CREATE_NO_WINDOW` (`0x0800_0000`) on Windows:
     ```rust
     #[cfg(windows)]
     {
         use std::os::windows::process::CommandExt;
         const CREATE_NO_WINDOW: u32 = 0x0800_0000;
         cmd.creation_flags(CREATE_NO_WINDOW);
     }
     ```
   - In `crates/git/src/lib.rs`, always use the `git_command()` helper instead of `Command::new("git")`.
   - Without `CREATE_NO_WINDOW`, every subprocess in a Windows GUI app pops up a visible console window and steals focus.

3. **Never Block the GPUI UI Thread**
   - Process creation on Windows (`git.exe`, LSP servers, etc.) is orders of magnitude slower than Linux `fork`/`exec` (often 100–500 ms+ per call).
   - Never call `Command::new(...)`, `GitRepo` commands, `LspClient::start`, or heavy filesystem walks synchronously inside `on_mouse_down`, `on_key_down`, `render`, or `Workbench::new`. Always offload them to `cx.background_executor().spawn(...)` and update entities back on the UI thread.
   - Cache failed LSP startup attempts per workspace (`lsp_attempted`) so missing language servers are not re-probed on every tab switch or file open.

4. **Do Not Flood the Win32 Event Loop with High-Frequency Timers**
   - In `gpui-pre-windows`, custom foreground task messages (`WM_GPUI_TASK_DISPATCHED_ON_MAIN_THREAD`) are prioritized over system input/paint messages.
   - Keep background polling loops adaptive (e.g., `50 ms` when idle, `8 ms` only while a terminal is open and visible).

5. **Filesystem Watcher (`crates/workspace/src/watcher.rs`)**
   - On Windows (`#[cfg(windows)]`), use a single `RecursiveMode::Recursive` watch on each workspace root (filtering ignored directories like `.git`, `target`, `node_modules` in the event callback). Do **not** register thousands of `NonRecursive` watches on Windows, as each one allocates a directory handle and buffer under `ReadDirectoryChangesW`.
   - On Unix (`#[cfg(not(windows))]`), keep selective `RecursiveMode::NonRecursive` directory watching to avoid exhausting `inotify` watch limits.

6. **Paths, URIs, and Shells**
   - On Windows, `Path::canonicalize()` returns `\\?\C:\...` verbatim paths. Strip `\\?\` and normalize `\` to `/` when building `file:///` URIs (see `crates/lsp-client/src/lib.rs`) or passing paths to `git show HEAD:<path>`.
   - Keep Windows shell detection (`pwsh.exe`, `powershell.exe`, `%COMSPEC%`, `cmd.exe`) intact in `crates/terminal/src/lib.rs`.

## Workspace Conventions

- `unsafe_code = "deny"` is enforced workspace-wide in `Cargo.toml` (only `text-core::source::OriginalText::open` opts in locally).
- On Windows, build and install with `.\install.ps1` (or `cargo build --release -p fastide`).
