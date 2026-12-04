# fastIde Roadmap: Path to a Top-Tier Code Editor

This plan is grounded in the current 11-crate workspace (`text-core`, `commands`, `keymap`, `theme`, `workspace`, `terminal`, `git`, `syntax`, `lsp-client`, `vscode-compat`, `app`).

---

## Current Baseline (What Already Works)

- **Core editing:** Piece-table + read-only `mmap` buffer (`text-core`), atomic saves, grouped undo/redo, multi-cursor, line operations, in-file find/replace (case & whole-word), workspace text search.
- **Workbench UI:** Tabs, single secondary split editor, breadcrumbs with cursor diagnostic, file tree with `notify` watcher and CRUD, multi-mode command palette/quick open, resizable sidebars, Zen mode, session persistence (`session.conf`), and unsaved-changes confirmation on close.
- **Developer tools:** Multi-repo Git panel with side-by-side diff viewer and gutter markers; native PTY terminal (`portable-pty` + `vt100`) with multiple tabs.
- **Language & customization:** Custom per-line syntax highlighter, basic LSP client (`didOpen/didChange/didSave`, go-to-definition, hover, completion, diagnostics), VS Code/macOS keymap presets with JSONC `keybindings.json`.

---

## Phase 1 — Daily-Driver Essentials (Data Safety & Zero Friction)

> These gaps are the ones users hit within the first 10 minutes of real coding.

1. **Save As & Native OS File/Folder Dialogs** *(Save As + Untitled saving implemented)*
   - *Done:* `workbench.action.files.saveAs` (`Ctrl+Shift+S`), automatic Save As for Untitled files, and `Tab` autocomplete in folder/save pickers.
   - *Remaining:* Native OS file/folder picker + **Hot Exit** (persist dirty/untitled buffers across restarts).
2. **Real `settings.json` & Settings UI** *(Layered `settings.json` with live reload implemented)*
   - *Done:* Layered `~/.config/fastide/settings.json` + `<workspace>/.fastide/settings.json` (JSONC), wired Activity Bar gear icon, live reload on save (`editor.fontSize`, `editor.tabSize`, `editor.insertSpaces`, `editor.wordWrap`, `files.trimTrailingWhitespace`).
   - *Remaining:* Dedicated graphical Settings UI view + auto-save timer + excluded-dir filters.
3. **Line Endings (LF/CRLF) & Encoding Support** *(LF/CRLF detection & switching implemented)*
   - *Done:* Real LF/CRLF detection and clickable status-bar conversion (`workbench.action.editor.changeEOL`).
   - *Remaining:* Non-UTF-8 encoding detection/reopen.
4. **Code Folding** *(Word Wrap implemented)*
   - *Current gap:* No folding ranges yet (soft word wrap without duplicate line numbers is now live in `editor_element.rs`).
   - *Target:* Fold/unfold regions (indentation-based initially, Tree-sitter/LSP-driven in Phase 2).
5. **Regex Search & Workspace Find-and-Replace** *(Implemented)*
   - *Done:* `.*` Regex toggle in both in-file Find and Workspace Search, plus Workspace Replace All (`FileTree::replace_text`).

---

## Phase 2 — True IDE-Grade Language Intelligence

1. **Tree-sitter Incremental Parsing (`crates/syntax`)**
   - *Remaining:* Migrate `crates/syntax` to incremental Tree-sitter grammars for accurate multi-line highlighting, structural code folding, and smart selection expansion (requires adding `tree-sitter` crates when online).
2. **Inline Cursor UX for LSP (`crates/app`, `crates/lsp-client`)** *(Inline Hover & Completions implemented)*
   - *Done:* Floating multi-line Hover card at cursor (`editor.action.showHover`) and inline LSP+local completion popup at cursor (`Ctrl+Space`).
   - *Remaining:* Auto-trigger characters (`.`, `::`, `/`), snippet tab-stop expansion, and Signature Help popup.
3. **Full LSP Refactoring & Actions** *(Formatting, References & Workspace Rename implemented)*
   - *Done:* `textDocument/formatting` (`Shift+Alt+F` + `editor.formatOnSave`), `textDocument/references` (`Shift+F12`), and workspace-wide `textDocument/rename` with local fallback.
   - *Remaining:* `textDocument/codeAction` (Quick Fix), workspace symbols (`Ctrl+T`), and Inlay Hints.

---

## Phase 3 — Workspace Architecture & Polish

1. **Arbitrary Split Panes & Editor Groups**
   - *Remaining:* Recursive pane layout tree with independent tab bars per group and drag-and-drop tabs.
2. **Theme System & Visual Polish** *(Built-in Dark+/Light+/High Contrast + Live Theme Picker implemented)*
   - *Done:* `Theme::light_plus()`, `Theme::high_contrast()`, live `Preferences: Color Theme` picker, and `workbench.colorTheme` in `settings.json` updating both chrome and editor canvas live.
   - *Remaining:* Map VS Code `tokenColors` and wire `vscode-compat::IconTheme`.
3. **Wire Existing Unused Capabilities** *(Auto-close pairs already active in `editor.rs`)*
   - *Remaining:* Wire `vscode-compat::load_language_configuration` and surface `Keymap::conflicts()` warnings.
4. **Minimap & Sticky Scroll**
   - *Remaining:* Optional code minimap and sticky scope headers for large files.

---

## Phase 4 — Power Developer Tools & Ecosystem

1. **Complete Git Workflow (`crates/git`)** *(Branches, Fetch/Pull/Push & Stash implemented)*
   - *Done:* `git.checkout`, `git.createBranch`, `git.fetch`, `git.pull`, `git.push`, `git.stash`, and `git.stashPop` (async off the UI thread).
   - *Remaining:* Commit history graph and inline git blame annotations.
2. **Terminal Power Features & Task Runner (`crates/terminal`)**
   - Split terminals, search in terminal scrollback, clickable `file:line:col` links in output, and `tasks.json` build/test runner.
3. **Integrated Debugger (DAP)**
   - New `crates/dap` crate implementing the Debug Adapter Protocol: gutter breakpoints, call stack, variables/watch inspection, and step controls.
4. **Extension / Plugin Architecture**
   - Declarative language/theme/snippet packs first, followed by a sandboxed WASM/WIT plugin host so third-party features never compromise fastIde's startup speed or memory footprint.

---

## Suggested Execution Order

| Priority | Milestone | Why First |
| --- | --- | --- |
| 1 | Save As + Hot Exit + `settings.json` | Eliminates data-loss edge cases and hardcoded defaults |
| 2 | Inline LSP Completion + Hover + Formatting + Quick Fix | Biggest leap in day-to-day coding productivity |
| 3 | Tree-sitter Syntax + Folding + Word Wrap | Fixes multi-line highlighting and large-file navigation |
| 4 | Regex Search & Workspace Replace + Multi-Split Panes | Completes core editor ergonomics |
| 5 | Git Branch/Sync + Tasks + DAP + Plugins | Elevates from fast editor to full IDE |
