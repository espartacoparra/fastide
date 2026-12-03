use std::path::PathBuf;
use std::time::Duration;

use commands::{CommandRegistry, ContextMap};
use gpui::{
    div, px, rgb, AppContext, Context, CursorStyle, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Render, ScrollDelta, ScrollEvent, Styled, Window,
};
use keymap::{KeyChord, Keymap, KeymapResolver, Preset, ResolveOutcome};
use theme::Theme;
use workspace::{FileTree, WorkspaceWatcher};

use crate::editor::EditorView;
use crate::theme::hsla;

const ACTIVITY_BAR_WIDTH: f32 = 48.0;
const STATUS_BAR_HEIGHT: f32 = 24.0;
const TABS_BAR_HEIGHT: f32 = 35.0;
const MIN_SIDEBAR_WIDTH: f32 = 150.0;
const MAX_SIDEBAR_WIDTH: f32 = 520.0;
const MIN_TERMINAL_HEIGHT: f32 = 90.0;
const MAX_TERMINAL_HEIGHT: f32 = 520.0;
const EXPLORER_VISIBLE_ROWS: usize = 45;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeftPanel {
    Explorer,
    Search,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResizeTarget {
    LeftSidebar,
    RightSidebar,
    Terminal,
}

#[derive(Debug, Clone, Copy)]
struct ResizeDrag {
    target: ResizeTarget,
    start_pos: f32,
    start_size: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaletteMode {
    Commands,
    QuickOpen,
    GoToLine,
    KeymapPreset,
}

#[derive(Debug, Clone)]
enum ExplorerPrompt {
    NewFile { parent: PathBuf, value: String },
    NewFolder { parent: PathBuf, value: String },
    Rename { target: PathBuf, value: String },
}

pub struct Workbench {
    theme: Theme,
    commands: CommandRegistry,
    keymap: Keymap,
    resolver: KeymapResolver,
    focus_handle: FocusHandle,
    tabs: Vec<Entity<EditorView>>,
    active_tab: usize,
    file_tree: Option<FileTree>,
    watcher: Option<WorkspaceWatcher>,
    selected_tree_path: Option<PathBuf>,
    explorer_scroll_row: usize,
    explorer_prompt: Option<ExplorerPrompt>,
    left_open: bool,
    left_panel: LeftPanel,
    left_width: f32,
    right_open: bool,
    right_width: f32,
    terminal_open: bool,
    terminal_height: f32,
    resizing: Option<ResizeDrag>,
    palette_open: bool,
    palette_mode: PaletteMode,
    palette_query: String,
    palette_selected: usize,
    notice: Option<String>,
}

impl Workbench {
    pub fn new(cli_paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme = Theme::dark_plus();
        let commands = CommandRegistry::with_builtins();
        let mut keymap = Keymap::from_preset(Preset::platform_default());
        let mut notice = None;

        if let Some(cfg_path) = user_keybindings_path() {
            match keymap.apply_file(&cfg_path) {
                Ok(report) if !report.warnings.is_empty() => {
                    notice = Some(format!(
                        "keybindings.json: {} warning(s)",
                        report.warnings.len()
                    ));
                }
                Err(err) => {
                    notice = Some(err);
                }
                _ => {}
            }
        }

        let mut workspace_root = None;
        let mut initial_files = Vec::new();
        for path in cli_paths {
            if path.is_dir() {
                if workspace_root.is_none() {
                    workspace_root = Some(path);
                }
            } else {
                initial_files.push(path);
            }
        }

        // Default to current working directory when launched with no folder arg.
        if workspace_root.is_none() {
            if let Ok(cwd) = std::env::current_dir() {
                workspace_root = Some(cwd);
            }
        }

        let (file_tree, watcher) = match workspace_root {
            Some(root) => match FileTree::open(&root) {
                Ok(tree) => {
                    let watcher = WorkspaceWatcher::watch(tree.root()).ok();
                    (Some(tree), watcher)
                }
                Err(err) => {
                    notice = Some(format!("Explorer error: {err}"));
                    (None, None)
                }
            },
            None => (None, None),
        };

        let mut tabs = Vec::new();
        if initial_files.is_empty() && file_tree.is_none() {
            tabs.push(cx.new(|cx| EditorView::new(None, window, cx)));
        } else {
            for file in initial_files {
                tabs.push(cx.new(|cx| EditorView::new(Some(file), window, cx)));
            }
        }

        let focus_handle = cx.focus_handle();
        if let Some(first) = tabs.first() {
            let editor_focus = first.read(cx).focus_handle(cx);
            window.focus(&editor_focus, cx);
        } else {
            window.focus(&focus_handle, cx);
        }

        // Background watcher poll: refreshes Explorer only when fs events arrive.
        if watcher.is_some() {
            cx.spawn(async move |this, cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let keep_going = this.update(cx, |wb, cx| {
                    let dirty = wb
                        .watcher
                        .as_ref()
                        .is_some_and(WorkspaceWatcher::take_dirty);
                    if dirty {
                        if let Some(tree) = &mut wb.file_tree {
                            tree.refresh();
                            wb.clamp_explorer_scroll();
                            cx.notify();
                        }
                    }
                });
                if keep_going.is_err() {
                    break;
                }
            })
            .detach();
        }

        let wb = Self {
            theme,
            commands,
            keymap,
            resolver: KeymapResolver::new(),
            focus_handle,
            tabs,
            active_tab: 0,
            file_tree,
            watcher,
            selected_tree_path: None,
            explorer_scroll_row: 0,
            explorer_prompt: None,
            left_open: true,
            left_panel: LeftPanel::Explorer,
            left_width: 240.0,
            right_open: true,
            right_width: 260.0,
            terminal_open: true,
            terminal_height: 170.0,
            resizing: None,
            palette_open: false,
            palette_mode: PaletteMode::Commands,
            palette_query: String::new(),
            palette_selected: 0,
            notice,
        };
        wb.sync_title(window, cx);
        wb
    }

    fn clamp_explorer_scroll(&mut self) {
        let total = self
            .file_tree
            .as_ref()
            .map(|t| t.visible_rows().len())
            .unwrap_or(0);
        let max_scroll = total.saturating_sub(1);
        self.explorer_scroll_row = self.explorer_scroll_row.min(max_scroll);
    }

    fn sync_title(&self, window: &mut Window, cx: &Context<Self>) {
        if let Some(editor) = self.tabs.get(self.active_tab) {
            let view = editor.read(cx);
            let dirty = if view.is_dirty() { "● " } else { "" };
            window.set_window_title(&format!("{dirty}{} — fastIde", view.title()));
        } else if let Some(tree) = &self.file_tree {
            window.set_window_title(&format!("{} — fastIde", tree.root_name()));
        } else {
            window.set_window_title("fastIde");
        }
    }

    fn focus_active_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.tabs.get(self.active_tab) {
            let fh = editor.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
    }

    fn open_or_focus_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(idx) = self
            .tabs
            .iter()
            .position(|e| e.read(cx).file_path().is_some_and(|p| p == &path))
        {
            self.active_tab = idx;
            self.focus_active_editor(window, cx);
            self.sync_title(window, cx);
            cx.notify();
            return;
        }
        let editor = cx.new(|cx| EditorView::new(Some(path), window, cx));
        self.tabs.push(editor);
        self.active_tab = self.tabs.len() - 1;
        self.focus_active_editor(window, cx);
        self.sync_title(window, cx);
        cx.notify();
    }

    fn open_new_untitled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.new(|cx| EditorView::new(None, window, cx));
        self.tabs.push(editor);
        self.active_tab = self.tabs.len() - 1;
        self.focus_active_editor(window, cx);
        self.sync_title(window, cx);
        cx.notify();
    }

    fn close_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.active_tab = 0;
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        self.focus_active_editor(window, cx);
        self.sync_title(window, cx);
        cx.notify();
    }

    fn switch_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx < self.tabs.len() {
            self.active_tab = idx;
            self.focus_active_editor(window, cx);
            self.sync_title(window, cx);
            cx.notify();
        }
    }

    fn open_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        self.explorer_prompt = None;
        self.palette_open = true;
        self.palette_mode = mode;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.resolver.clear();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = false;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    fn explorer_target_dir(&self) -> Option<PathBuf> {
        let tree = self.file_tree.as_ref()?;
        if let Some(sel) = &self.selected_tree_path {
            if sel.is_dir() {
                return Some(sel.clone());
            }
            if let Some(parent) = sel.parent() {
                return Some(parent.to_path_buf());
            }
        }
        Some(tree.root().to_path_buf())
    }

    fn start_explorer_prompt(
        &mut self,
        prompt: ExplorerPrompt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.left_open = true;
        self.left_panel = LeftPanel::Explorer;
        self.palette_open = false;
        self.explorer_prompt = Some(prompt);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn confirm_explorer_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.explorer_prompt.take() else {
            return;
        };
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        match prompt {
            ExplorerPrompt::NewFile { parent, value } => match tree.create_file(&parent, &value) {
                Ok(path) => {
                    self.selected_tree_path = Some(path.clone());
                    self.open_or_focus_file(path, window, cx);
                }
                Err(err) => self.notice = Some(format!("New file failed: {err}")),
            },
            ExplorerPrompt::NewFolder { parent, value } => match tree.create_dir(&parent, &value) {
                Ok(path) => {
                    tree.expand_dir(&path);
                    self.selected_tree_path = Some(path);
                }
                Err(err) => self.notice = Some(format!("New folder failed: {err}")),
            },
            ExplorerPrompt::Rename { target, value } => match tree.rename(&target, &value) {
                Ok(new_path) => {
                    self.selected_tree_path = Some(new_path);
                }
                Err(err) => self.notice = Some(format!("Rename failed: {err}")),
            },
        }
        self.clamp_explorer_scroll();
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    fn delete_selected_tree_entry(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.selected_tree_path.clone() else {
            self.notice = Some("Select a file or folder in Explorer first".to_string());
            cx.notify();
            return;
        };
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        match tree.delete(&target) {
            Ok(()) => {
                self.selected_tree_path = None;
                self.clamp_explorer_scroll();
                self.notice = Some(format!(
                    "Deleted {}",
                    target
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("item")
                ));
            }
            Err(err) => {
                self.notice = Some(format!("Delete failed: {err}"));
            }
        }
        cx.notify();
    }

    fn build_context(&self, window: &Window, cx: &Context<Self>) -> ContextMap {
        let mut ctx = ContextMap::new();
        let active = self.tabs.get(self.active_tab);
        let editor_focused = active.is_some_and(|e| e.read(cx).focus_handle(cx).is_focused(window));
        let has_selection = active.is_some_and(|e| e.read(cx).has_selection());
        let has_multi = active.is_some_and(|e| e.read(cx).has_multiple_selections());
        ctx.set_bool(
            "editorTextFocus",
            editor_focused && !self.palette_open && self.explorer_prompt.is_none(),
        );
        ctx.set_bool("editorHasSelection", has_selection);
        ctx.set_bool("editorHasMultipleSelections", has_multi);
        ctx.set_bool("inQuickOpen", self.palette_open);
        ctx.set_bool("sideBarFocus", self.left_open && !editor_focused);
        ctx.set_bool("scmFocus", self.right_open && !editor_focused);
        ctx.set_str(
            "activeView",
            match self.left_panel {
                LeftPanel::Explorer => "explorer",
                LeftPanel::Search => "search",
            },
        );
        ctx
    }

    fn execute_command(&mut self, cmd_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.notice = None;
        match cmd_id {
            "workbench.action.showCommands" => {
                self.open_palette(PaletteMode::Commands, window, cx);
            }
            "workbench.action.quickOpen" => {
                self.open_palette(PaletteMode::QuickOpen, window, cx);
            }
            "workbench.action.gotoLine" => {
                self.open_palette(PaletteMode::GoToLine, window, cx);
            }
            "workbench.action.selectKeymap" => {
                self.open_palette(PaletteMode::KeymapPreset, window, cx);
            }
            "workbench.action.openGlobalKeybindingsFile" => {
                if let Some(path) = user_keybindings_path() {
                    if !path.exists() {
                        if let Some(parent) = path.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let _ =
                            std::fs::write(&path, "// fastIde keybindings (VSCode format)\n[\n]\n");
                    }
                    self.open_or_focus_file(path, window, cx);
                }
            }
            "workbench.action.toggleSidebarVisibility" => {
                self.left_open = !self.left_open;
                cx.notify();
            }
            "workbench.action.toggleAuxiliaryBar" => {
                self.right_open = !self.right_open;
                cx.notify();
            }
            "workbench.action.terminal.toggleTerminal" => {
                self.terminal_open = !self.terminal_open;
                cx.notify();
            }
            "workbench.view.explorer" => {
                self.left_panel = LeftPanel::Explorer;
                self.left_open = true;
                cx.notify();
            }
            "workbench.view.search" => {
                self.left_panel = LeftPanel::Search;
                self.left_open = true;
                cx.notify();
            }
            "workbench.view.scm" => {
                self.right_open = true;
                cx.notify();
            }
            "explorer.newFile" => {
                if let Some(parent) = self.explorer_target_dir() {
                    self.start_explorer_prompt(
                        ExplorerPrompt::NewFile {
                            parent,
                            value: String::new(),
                        },
                        window,
                        cx,
                    );
                }
            }
            "explorer.newFolder" => {
                if let Some(parent) = self.explorer_target_dir() {
                    self.start_explorer_prompt(
                        ExplorerPrompt::NewFolder {
                            parent,
                            value: String::new(),
                        },
                        window,
                        cx,
                    );
                }
            }
            "workbench.files.action.refreshFilesExplorer" => {
                if let Some(tree) = &mut self.file_tree {
                    tree.refresh();
                    self.clamp_explorer_scroll();
                    cx.notify();
                }
            }
            "workbench.action.files.newUntitledFile" => {
                self.open_new_untitled(window, cx);
            }
            "workbench.action.files.save" => {
                if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    editor.update(cx, |e, cx| e.save_file(window, cx));
                    self.sync_title(window, cx);
                    cx.notify();
                }
            }
            "workbench.action.closeActiveEditor" => {
                let idx = self.active_tab;
                self.close_tab(idx, window, cx);
            }
            "workbench.action.nextEditor" => {
                if !self.tabs.is_empty() {
                    let next = (self.active_tab + 1) % self.tabs.len();
                    self.switch_tab(next, window, cx);
                }
            }
            "workbench.action.previousEditor" => {
                if !self.tabs.is_empty() {
                    let prev = if self.active_tab == 0 {
                        self.tabs.len() - 1
                    } else {
                        self.active_tab - 1
                    };
                    self.switch_tab(prev, window, cx);
                }
            }
            // Editor actions
            "undo" => self.with_active_editor(window, cx, |e, w, cx| e.undo_edit(w, cx)),
            "redo" => self.with_active_editor(window, cx, |e, w, cx| e.redo_edit(w, cx)),
            "editor.action.clipboardCopyAction" => {
                self.with_active_editor(window, cx, |e, w, cx| e.copy_selection(w, cx))
            }
            "editor.action.clipboardCutAction" => {
                self.with_active_editor(window, cx, |e, w, cx| e.cut_selection(w, cx))
            }
            "editor.action.clipboardPasteAction" => {
                self.with_active_editor(window, cx, |e, w, cx| e.paste_clipboard(w, cx))
            }
            "editor.action.selectAll" => {
                self.with_active_editor(window, cx, |e, w, cx| e.select_all_text(w, cx))
            }
            "editor.action.deleteLines" => {
                self.with_active_editor(window, cx, |e, w, cx| e.delete_current_line(w, cx))
            }
            "editor.action.moveLinesUpAction" => {
                self.with_active_editor(window, cx, |e, w, cx| e.move_lines(true, w, cx))
            }
            "editor.action.moveLinesDownAction" => {
                self.with_active_editor(window, cx, |e, w, cx| e.move_lines(false, w, cx))
            }
            "editor.action.copyLinesUpAction" => {
                self.with_active_editor(window, cx, |e, w, cx| e.copy_lines(true, w, cx))
            }
            "editor.action.copyLinesDownAction" => {
                self.with_active_editor(window, cx, |e, w, cx| e.copy_lines(false, w, cx))
            }
            "editor.action.commentLine" => {
                self.with_active_editor(window, cx, |e, w, cx| e.toggle_comment(w, cx))
            }
            "editor.action.insertLineAfter" => {
                self.with_active_editor(window, cx, |e, w, cx| e.insert_line_below(w, cx))
            }
            "editor.action.insertLineBefore" => {
                self.with_active_editor(window, cx, |e, w, cx| e.insert_line_above(w, cx))
            }
            "editor.action.indentLines" => {
                self.with_active_editor(window, cx, |e, w, cx| e.indent_lines(false, w, cx))
            }
            "editor.action.outdentLines" => {
                self.with_active_editor(window, cx, |e, w, cx| e.indent_lines(true, w, cx))
            }
            "expandLineSelection" => {
                self.with_active_editor(window, cx, |e, w, cx| e.expand_line_selection(w, cx))
            }
            "editor.action.addSelectionToNextFindMatch" => {
                self.with_active_editor(window, cx, |e, w, cx| e.add_next_match(w, cx))
            }
            "editor.action.insertCursorAbove" => {
                self.with_active_editor(window, cx, |e, w, cx| e.add_cursor_above(w, cx))
            }
            "editor.action.insertCursorBelow" => {
                self.with_active_editor(window, cx, |e, w, cx| e.add_cursor_below(w, cx))
            }
            "removeSecondaryCursors" => {
                self.with_active_editor(window, cx, |e, w, cx| e.collapse_cursors(w, cx))
            }
            // Upcoming phases (bound now so VSCode muscle memory gives clear feedback)
            "actions.find" | "editor.action.startFindReplaceAction" => {
                self.notice = Some("In-file Find/Replace arrives in Phase 8".to_string());
                cx.notify();
            }
            "workbench.action.splitEditor" => {
                self.notice = Some("Editor splits arrive with Phase 7/8 polish".to_string());
                cx.notify();
            }
            "workbench.action.gotoSymbol"
            | "editor.action.revealDefinition"
            | "editor.action.rename"
            | "editor.action.quickFix"
            | "editor.action.triggerSuggest" => {
                self.notice = Some("LSP language intelligence arrives in Phase 7".to_string());
                cx.notify();
            }
            other => {
                self.notice = Some(format!("Unknown command: {other}"));
                cx.notify();
            }
        }
    }

    fn with_active_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut EditorView, &mut Window, &mut Context<EditorView>),
    ) {
        if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
            editor.update(cx, |e, cx| f(e, window, cx));
            self.sync_title(window, cx);
            cx.notify();
        }
    }

    fn switch_preset(&mut self, preset: Preset, cx: &mut Context<Self>) {
        let mut km = Keymap::from_preset(preset);
        if let Some(cfg_path) = user_keybindings_path() {
            let _ = km.apply_file(&cfg_path);
        }
        self.keymap = km;
        self.resolver.clear();
        self.notice = Some(format!("Keymap switched to '{}'", preset.name()));
        cx.notify();
    }

    fn handle_explorer_prompt_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => {
                self.explorer_prompt = None;
                self.focus_active_editor(window, cx);
                cx.notify();
            }
            "enter" => {
                self.confirm_explorer_prompt(window, cx);
            }
            "backspace" => {
                if let Some(p) = &mut self.explorer_prompt {
                    prompt_value_mut(p).pop();
                    cx.notify();
                }
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                {
                    if let Some(ch) = &event.keystroke.key_char {
                        if !ch.chars().all(char::is_control) {
                            if let Some(p) = &mut self.explorer_prompt {
                                prompt_value_mut(p).push_str(ch);
                                cx.notify();
                            }
                        }
                    }
                }
            }
        }
    }

    fn handle_palette_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        match key {
            "escape" => {
                self.close_palette(window, cx);
            }
            "backspace" => {
                self.palette_query.pop();
                self.palette_selected = 0;
                cx.notify();
            }
            "up" => {
                self.palette_selected = self.palette_selected.saturating_sub(1);
                cx.notify();
            }
            "down" => {
                let count = self.palette_item_count();
                if count > 0 {
                    self.palette_selected = (self.palette_selected + 1).min(count - 1);
                }
                cx.notify();
            }
            "enter" => {
                self.confirm_palette_selection(window, cx);
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                {
                    if let Some(ch) = &event.keystroke.key_char {
                        if !ch.chars().all(char::is_control) {
                            self.palette_query.push_str(ch);
                            self.palette_selected = 0;
                            cx.notify();
                        }
                    }
                }
            }
        }
    }

    fn palette_item_count(&self) -> usize {
        match self.palette_mode {
            PaletteMode::Commands => self.commands.search(&self.palette_query).len().min(12),
            PaletteMode::QuickOpen => self
                .file_tree
                .as_ref()
                .map(|t| t.search_files(&self.palette_query, 12).len())
                .unwrap_or(0),
            PaletteMode::GoToLine => 0,
            PaletteMode::KeymapPreset => 2,
        }
    }

    fn confirm_palette_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.palette_mode {
            PaletteMode::Commands => {
                let matches = self.commands.search(&self.palette_query);
                let chosen = matches.get(self.palette_selected).map(|m| m.id.to_string());
                self.close_palette(window, cx);
                if let Some(cmd_id) = chosen {
                    self.execute_command(&cmd_id, window, cx);
                }
            }
            PaletteMode::QuickOpen => {
                let chosen = self.file_tree.as_ref().and_then(|t| {
                    t.search_files(&self.palette_query, 12)
                        .get(self.palette_selected)
                        .map(|(_, path)| path.clone())
                });
                self.close_palette(window, cx);
                if let Some(path) = chosen {
                    self.open_or_focus_file(path, window, cx);
                }
            }
            PaletteMode::GoToLine => {
                let (line, col) = parse_line_col(&self.palette_query);
                self.close_palette(window, cx);
                if let Some(line) = line {
                    self.with_active_editor(window, cx, |e, w, cx| e.goto_line(line, col, w, cx));
                }
            }
            PaletteMode::KeymapPreset => {
                let preset = if self.palette_selected == 0 {
                    Preset::Vscode
                } else {
                    Preset::Macos
                };
                self.close_palette(window, cx);
                self.switch_preset(preset, cx);
            }
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.explorer_prompt.is_some() {
            self.handle_explorer_prompt_key(event, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.palette_open {
            self.handle_palette_key(event, window, cx);
            cx.stop_propagation();
            return;
        }

        // Feed modified shortcuts, function keys, Escape (for multi-cursor collapse),
        // or pending-chord continuations into the keymap resolver.
        let mods = event.keystroke.modifiers;
        let key_lc = event.keystroke.key.to_ascii_lowercase();
        let is_function_key = key_lc.starts_with('f')
            && key_lc.len() >= 2
            && key_lc[1..].chars().all(|c| c.is_ascii_digit());
        let is_escape = key_lc == "escape";
        let should_resolve = mods.control
            || mods.alt
            || mods.platform
            || is_function_key
            || is_escape
            || !self.resolver.pending().is_empty();

        if !should_resolve {
            return;
        }

        let chord = KeyChord {
            ctrl: mods.control,
            alt: mods.alt,
            shift: mods.shift,
            meta: mods.platform,
            key: key_lc,
        };
        let ctx = self.build_context(window, cx);
        match self.resolver.resolve(&self.keymap, chord, &ctx) {
            ResolveOutcome::Matched(cmd_id) => {
                self.execute_command(&cmd_id, window, cx);
                cx.stop_propagation();
            }
            ResolveOutcome::Pending(_) => {
                cx.notify();
                cx.stop_propagation();
            }
            ResolveOutcome::NoMatch => {
                cx.notify();
            }
        }
    }

    fn on_explorer_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta_rows = match event.delta {
            ScrollDelta::Lines(lines) => -lines.y.round() as isize * 2,
            ScrollDelta::Pixels(pixels) => (-f32::from(pixels.y) / 22.0).round() as isize,
        };
        let next = (self.explorer_scroll_row as isize + delta_rows).max(0) as usize;
        self.explorer_scroll_row = next;
        self.clamp_explorer_scroll();
        cx.notify();
    }

    fn start_resize(
        &mut self,
        target: ResizeTarget,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let (start_pos, start_size) = match target {
            ResizeTarget::LeftSidebar => (f32::from(event.position.x), self.left_width),
            ResizeTarget::RightSidebar => (f32::from(event.position.x), self.right_width),
            ResizeTarget::Terminal => (f32::from(event.position.y), self.terminal_height),
        };
        self.resizing = Some(ResizeDrag {
            target,
            start_pos,
            start_size,
        });
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.resizing else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.resizing = None;
            return;
        }
        match drag.target {
            ResizeTarget::LeftSidebar => {
                let delta = f32::from(event.position.x) - drag.start_pos;
                self.left_width =
                    (drag.start_size + delta).clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
            }
            ResizeTarget::RightSidebar => {
                let delta = drag.start_pos - f32::from(event.position.x);
                self.right_width =
                    (drag.start_size + delta).clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
            }
            ResizeTarget::Terminal => {
                let delta = drag.start_pos - f32::from(event.position.y);
                self.terminal_height =
                    (drag.start_size + delta).clamp(MIN_TERMINAL_HEIGHT, MAX_TERMINAL_HEIGHT);
            }
        }
        cx.notify();
    }

    fn on_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.resizing = None;
    }

    fn render_activity_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let explorer_active = self.left_open && self.left_panel == LeftPanel::Explorer;
        let search_active = self.left_open && self.left_panel == LeftPanel::Search;
        let scm_active = self.right_open;

        div()
            .w(px(ACTIVITY_BAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(6.0))
            .bg(hsla(t.activity_bar_bg))
            .child(self.activity_button(
                "ab-explorer",
                "EX",
                explorer_active,
                cx.listener(|this, _e, _w, cx| {
                    if this.left_open && this.left_panel == LeftPanel::Explorer {
                        this.left_open = false;
                    } else {
                        this.left_panel = LeftPanel::Explorer;
                        this.left_open = true;
                    }
                    cx.notify();
                }),
            ))
            .child(self.activity_button(
                "ab-search",
                "SR",
                search_active,
                cx.listener(|this, _e, _w, cx| {
                    if this.left_open && this.left_panel == LeftPanel::Search {
                        this.left_open = false;
                    } else {
                        this.left_panel = LeftPanel::Search;
                        this.left_open = true;
                    }
                    cx.notify();
                }),
            ))
            .child(self.activity_button(
                "ab-scm",
                "GT",
                scm_active,
                cx.listener(|this, _e, _w, cx| {
                    this.right_open = !this.right_open;
                    cx.notify();
                }),
            ))
    }

    fn activity_button(
        &self,
        id: &'static str,
        label: &'static str,
        active: bool,
        on_click: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let t = &self.theme;
        div()
            .id(id)
            .w_full()
            .h(px(44.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::PointingHand)
            .border_l_2()
            .border_color(if active {
                hsla(t.activity_bar_active_border)
            } else {
                hsla(t.activity_bar_bg)
            })
            .text_size(px(12.0))
            .text_color(if active {
                hsla(t.activity_bar_fg)
            } else {
                hsla(t.activity_bar_inactive_fg)
            })
            .on_mouse_down(MouseButton::Left, on_click)
            .child(label)
    }

    fn render_left_sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let header = match self.left_panel {
            LeftPanel::Explorer => "EXPLORER",
            LeftPanel::Search => "SEARCH",
        };

        let mut content = div()
            .w(px(self.left_width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(hsla(t.sidebar_bg))
            .text_color(hsla(t.sidebar_fg))
            .overflow_hidden()
            .child(
                div()
                    .h(px(TABS_BAR_HEIGHT))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.0))
                    .text_color(hsla(t.sidebar_header_fg))
                    .child(header)
                    .child(self.render_explorer_toolbar(cx)),
            );

        match self.left_panel {
            LeftPanel::Explorer => {
                if let Some(prompt) = &self.explorer_prompt {
                    let (tag, val) = match prompt {
                        ExplorerPrompt::NewFile { value, .. } => ("New File:", value.as_str()),
                        ExplorerPrompt::NewFolder { value, .. } => ("New Folder:", value.as_str()),
                        ExplorerPrompt::Rename { value, .. } => ("Rename:", value.as_str()),
                    };
                    content = content.child(
                        div()
                            .mx(px(8.0))
                            .mb(px(6.0))
                            .px(px(8.0))
                            .py(px(4.0))
                            .bg(hsla(t.palette_input_bg))
                            .border_1()
                            .border_color(hsla(t.tab_active_top_border))
                            .text_size(px(12.0))
                            .text_color(hsla(t.editor_fg))
                            .child(format!("{tag} {val}|")),
                    );
                }

                if let Some(tree) = &self.file_tree {
                    let folder_header = tree.root_name().to_ascii_uppercase();
                    let active_file = self
                        .tabs
                        .get(self.active_tab)
                        .and_then(|e| e.read(cx).file_path().cloned());

                    content = content.child(
                        div()
                            .px(px(12.0))
                            .py(px(4.0))
                            .text_size(px(11.0))
                            .text_color(hsla(t.sidebar_header_fg))
                            .child(folder_header),
                    );

                    let rows = tree.visible_slice(self.explorer_scroll_row, EXPLORER_VISIBLE_ROWS);
                    let mut tree_list = div()
                        .id("explorer-tree")
                        .flex_1()
                        .w_full()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .on_scroll(cx.listener(Self::on_explorer_scroll));

                    for (idx, row) in rows.iter().enumerate() {
                        let is_selected = self
                            .selected_tree_path
                            .as_ref()
                            .is_some_and(|p| p == &row.path)
                            || active_file.as_ref().is_some_and(|p| p == &row.path);
                        let indent = 10.0 + (row.depth as f32) * 14.0;
                        let path = row.path.clone();
                        let is_dir = row.is_dir;
                        let badge = row.icon.badge;
                        let badge_color = rgb(row.icon.color);
                        let name = row.name.clone();

                        tree_list = tree_list.child(
                            div()
                                .id(("tree-row", self.explorer_scroll_row + idx))
                                .h(px(22.0))
                                .pl(px(indent))
                                .pr(px(8.0))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .cursor(CursorStyle::PointingHand)
                                .bg(if is_selected {
                                    hsla(t.current_line_bg)
                                } else {
                                    hsla(t.sidebar_bg)
                                })
                                .text_size(px(13.0))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _e, w, cx| {
                                        this.selected_tree_path = Some(path.clone());
                                        if is_dir {
                                            if let Some(tree) = &mut this.file_tree {
                                                tree.toggle_dir(&path);
                                                this.clamp_explorer_scroll();
                                            }
                                            cx.notify();
                                        } else {
                                            this.open_or_focus_file(path.clone(), w, cx);
                                        }
                                    }),
                                )
                                .child(
                                    div()
                                        .w(px(18.0))
                                        .flex_shrink_0()
                                        .text_size(px(10.0))
                                        .text_color(badge_color)
                                        .child(badge),
                                )
                                .child(name),
                        );
                    }
                    content = content.child(tree_list);
                }
            }
            LeftPanel::Search => {
                content = content.child(
                    div()
                        .px(px(12.0))
                        .py(px(8.0))
                        .text_size(px(12.0))
                        .text_color(hsla(t.muted_fg))
                        .child("Global search (ripgrep) arrives in Phase 8."),
                );
            }
        }

        content
    }

    fn render_explorer_toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        if self.left_panel != LeftPanel::Explorer {
            return div();
        }
        let t = &self.theme;
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(11.0))
            .text_color(hsla(t.sidebar_fg))
            .child(
                div()
                    .id("exp-new-file")
                    .cursor(CursorStyle::PointingHand)
                    .px(px(3.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.execute_command("explorer.newFile", w, cx);
                        }),
                    )
                    .child("+F"),
            )
            .child(
                div()
                    .id("exp-new-dir")
                    .cursor(CursorStyle::PointingHand)
                    .px(px(3.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.execute_command("explorer.newFolder", w, cx);
                        }),
                    )
                    .child("+D"),
            )
            .child(
                div()
                    .id("exp-rename")
                    .cursor(CursorStyle::PointingHand)
                    .px(px(3.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            if let Some(target) = this.selected_tree_path.clone() {
                                let current = target
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or_default()
                                    .to_string();
                                this.start_explorer_prompt(
                                    ExplorerPrompt::Rename {
                                        target,
                                        value: current,
                                    },
                                    w,
                                    cx,
                                );
                            }
                        }),
                    )
                    .child("Ren"),
            )
            .child(
                div()
                    .id("exp-delete")
                    .cursor(CursorStyle::PointingHand)
                    .px(px(3.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, _w, cx| this.delete_selected_tree_entry(cx)),
                    )
                    .child("Del"),
            )
            .child(
                div()
                    .id("exp-refresh")
                    .cursor(CursorStyle::PointingHand)
                    .px(px(3.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.execute_command(
                                "workbench.files.action.refreshFilesExplorer",
                                w,
                                cx,
                            );
                        }),
                    )
                    .child("↻"),
            )
    }

    fn render_right_sidebar(&self) -> impl IntoElement {
        let t = &self.theme;
        div()
            .w(px(self.right_width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(hsla(t.sidebar_bg))
            .text_color(hsla(t.sidebar_fg))
            .overflow_hidden()
            .child(
                div()
                    .h(px(TABS_BAR_HEIGHT))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .text_size(px(11.0))
                    .text_color(hsla(t.sidebar_header_fg))
                    .child("SOURCE CONTROL"),
            )
            .child(
                div()
                    .mx(px(12.0))
                    .mb(px(10.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .bg(hsla(t.palette_input_bg))
                    .text_size(px(12.0))
                    .text_color(hsla(t.muted_fg))
                    .child("Message (Ctrl+Enter to commit)"),
            )
            .child(
                div()
                    .px(px(12.0))
                    .py(px(4.0))
                    .text_size(px(11.0))
                    .text_color(hsla(t.sidebar_header_fg))
                    .child("CHANGES (0)"),
            )
            .child(
                div()
                    .px(px(12.0))
                    .py(px(4.0))
                    .text_size(px(12.0))
                    .text_color(hsla(t.muted_fg))
                    .child("Git status, diff, stage & commit arrive in Phase 6."),
            )
    }

    fn render_tabs_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let mut bar = div()
            .h(px(TABS_BAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .bg(hsla(t.tabs_bg))
            .overflow_hidden();

        for (idx, editor) in self.tabs.iter().enumerate() {
            let view = editor.read(cx);
            let active = idx == self.active_tab;
            let title = if view.is_dirty() {
                format!("● {}", view.title())
            } else {
                view.title()
            };

            bar = bar.child(
                div()
                    .id(("tab", idx))
                    .h_full()
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor(CursorStyle::PointingHand)
                    .bg(if active {
                        hsla(t.tab_active_bg)
                    } else {
                        hsla(t.tab_inactive_bg)
                    })
                    .text_color(if active {
                        hsla(t.tab_active_fg)
                    } else {
                        hsla(t.tab_inactive_fg)
                    })
                    .border_t_2()
                    .border_color(if active {
                        hsla(t.tab_active_top_border)
                    } else {
                        hsla(t.tab_inactive_bg)
                    })
                    .border_r_1()
                    .text_size(px(13.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| this.switch_tab(idx, w, cx)),
                    )
                    .child(title)
                    .child(
                        div()
                            .id(("tab-close", idx))
                            .px(px(3.0))
                            .text_size(px(12.0))
                            .text_color(hsla(t.muted_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    cx.stop_propagation();
                                    this.close_tab(idx, w, cx);
                                }),
                            )
                            .child("×"),
                    ),
            );
        }

        bar = bar.child(
            div()
                .id("tab-new")
                .h_full()
                .px(px(10.0))
                .flex()
                .items_center()
                .cursor(CursorStyle::PointingHand)
                .text_size(px(15.0))
                .text_color(hsla(t.muted_fg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, w, cx| this.open_new_untitled(w, cx)),
                )
                .child("+"),
        );

        bar
    }

    fn render_terminal_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        div()
            .h(px(self.terminal_height))
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(hsla(t.panel_bg))
            .text_color(hsla(t.editor_fg))
            .child(
                div()
                    .h(px(30.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(hsla(t.panel_border))
                    .text_size(px(11.0))
                    .text_color(hsla(t.sidebar_header_fg))
                    .child("TERMINAL")
                    .child(
                        div()
                            .id("terminal-close")
                            .cursor(CursorStyle::PointingHand)
                            .px(px(4.0))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, _w, cx| {
                                    this.terminal_open = false;
                                    cx.notify();
                                }),
                            )
                            .child("×"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .p(px(10.0))
                    .text_size(px(13.0))
                    .text_color(hsla(t.muted_fg))
                    .child("$ Integrated PTY terminal arrives in Phase 5 (toggle with Ctrl+`)"),
            )
    }

    fn render_status_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let chord_hint = self.resolver.pending_hint();
        let bg = if chord_hint.is_some() {
            hsla(t.status_bar_chord_bg)
        } else {
            hsla(t.status_bar_bg)
        };

        let left_extra = chord_hint
            .or_else(|| self.notice.clone())
            .or_else(|| {
                self.tabs
                    .get(self.active_tab)
                    .and_then(|e| e.read(cx).status_message().map(ToString::to_string))
            })
            .unwrap_or_default();

        let left_text = if left_extra.is_empty() {
            format!("⎇ main   ✖ 0  ⚠ 0   [{}]", self.keymap.preset().name())
        } else {
            format!(
                "⎇ main   ✖ 0  ⚠ 0   [{}]   {left_extra}",
                self.keymap.preset().name()
            )
        };

        let right_text = if let Some(editor) = self.tabs.get(self.active_tab) {
            let view = editor.read(cx);
            let (ln, col) = view.cursor_line_col();
            format!(
                "Ln {ln}, Col {col}   UTF-8   LF   {}",
                view.language_label()
            )
        } else {
            "UTF-8   LF".to_string()
        };

        div()
            .h(px(STATUS_BAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_between()
            .bg(bg)
            .text_color(hsla(t.status_bar_fg))
            .text_size(px(12.0))
            .child(left_text)
            .child(right_text)
    }

    fn render_command_palette(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let (prefix, placeholder) = match self.palette_mode {
            PaletteMode::Commands => ("> ", "> Type a command (Up/Down, Enter, Esc)..."),
            PaletteMode::QuickOpen => ("", "Search files by name (Ctrl+P)..."),
            PaletteMode::GoToLine => (":", ":line or :line:col (Enter to jump)..."),
            PaletteMode::KeymapPreset => ("", "Select Keybinding Map (Enter to apply)..."),
        };
        let query_display = if self.palette_query.is_empty() {
            placeholder.to_string()
        } else {
            format!("{prefix}{}", self.palette_query)
        };

        let mut list = div().flex().flex_col().max_h(px(340.0)).overflow_hidden();

        match self.palette_mode {
            PaletteMode::Commands => {
                let matches = self.commands.search(&self.palette_query);
                for (idx, meta) in matches.iter().take(12).enumerate() {
                    let selected = idx == self.palette_selected;
                    let shortcut = self
                        .keymap
                        .display_shortcut_for(meta.id)
                        .unwrap_or_default();
                    let cmd_id = meta.id;
                    list = list.child(
                        div()
                            .id(("palette-cmd", idx))
                            .px(px(12.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor(CursorStyle::PointingHand)
                            .bg(if selected {
                                hsla(t.palette_selected_bg)
                            } else {
                                hsla(t.palette_bg)
                            })
                            .text_size(px(13.0))
                            .text_color(hsla(t.editor_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    this.close_palette(w, cx);
                                    this.execute_command(cmd_id, w, cx);
                                }),
                            )
                            .child(meta.display_label())
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(shortcut),
                            ),
                    );
                }
            }
            PaletteMode::QuickOpen => {
                if let Some(tree) = &self.file_tree {
                    let matches = tree.search_files(&self.palette_query, 12);
                    for (idx, (rel, path)) in matches.into_iter().enumerate() {
                        let selected = idx == self.palette_selected;
                        let icon = workspace::icon_for_path(&path, false, false);
                        list = list.child(
                            div()
                                .id(("palette-file", idx))
                                .px(px(12.0))
                                .py(px(6.0))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .cursor(CursorStyle::PointingHand)
                                .bg(if selected {
                                    hsla(t.palette_selected_bg)
                                } else {
                                    hsla(t.palette_bg)
                                })
                                .text_size(px(13.0))
                                .text_color(hsla(t.editor_fg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _e, w, cx| {
                                        this.close_palette(w, cx);
                                        this.open_or_focus_file(path.clone(), w, cx);
                                    }),
                                )
                                .child(
                                    div()
                                        .w(px(20.0))
                                        .text_size(px(10.0))
                                        .text_color(rgb(icon.color))
                                        .child(icon.badge),
                                )
                                .child(rel),
                        );
                    }
                }
            }
            PaletteMode::GoToLine => {
                list = list.child(
                    div()
                        .px(px(12.0))
                        .py(px(8.0))
                        .text_size(px(12.0))
                        .text_color(hsla(t.muted_fg))
                        .child("Type a line number (e.g. 42 or 42:10) and press Enter."),
                );
            }
            PaletteMode::KeymapPreset => {
                let presets = [
                    (Preset::Vscode, "vscode (Linux / Windows default)"),
                    (Preset::Macos, "macos (Cmd-based shortcuts)"),
                ];
                for (idx, (preset, label)) in presets.into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let active_mark = if self.keymap.preset() == preset {
                        "active"
                    } else {
                        ""
                    };
                    list = list.child(
                        div()
                            .id(("palette-preset", idx))
                            .px(px(12.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor(CursorStyle::PointingHand)
                            .bg(if selected {
                                hsla(t.palette_selected_bg)
                            } else {
                                hsla(t.palette_bg)
                            })
                            .text_size(px(13.0))
                            .text_color(hsla(t.editor_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    this.close_palette(w, cx);
                                    this.switch_preset(preset, cx);
                                }),
                            )
                            .child(label)
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(active_mark),
                            ),
                    );
                }
            }
        }

        div()
            .absolute()
            .top(px(40.0))
            .left(px(0.0))
            .right(px(0.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(560.0))
                    .bg(hsla(t.palette_bg))
                    .border_1()
                    .border_color(hsla(t.palette_border))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .m(px(8.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .bg(hsla(t.palette_input_bg))
                            .text_size(px(13.0))
                            .text_color(if self.palette_query.is_empty() {
                                hsla(t.muted_fg)
                            } else {
                                hsla(t.editor_fg)
                            })
                            .child(query_display),
                    )
                    .child(list),
            )
    }
}

impl Focusable for Workbench {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Workbench {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;

        let mut center = div()
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(hsla(t.editor_bg))
            .child(self.render_tabs_bar(cx));

        if let Some(active_editor) = self.tabs.get(self.active_tab).cloned() {
            center = center.child(
                div()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(active_editor),
            );
        } else {
            center = center.child(
                div()
                    .flex_1()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .text_color(hsla(t.muted_fg))
                    .text_size(px(13.0))
                    .child("fastIde")
                    .child("Ctrl+P        Quick Open File")
                    .child("Ctrl+Shift+P  Command Palette")
                    .child("Ctrl+N        New Untitled File")
                    .child("Ctrl+B        Toggle Explorer")
                    .child("Ctrl+`        Toggle Terminal")
                    .child("Ctrl+Alt+B    Toggle Source Control"),
            );
        }

        if self.terminal_open {
            center = center
                .child(
                    div()
                        .id("resize-terminal")
                        .h(px(4.0))
                        .w_full()
                        .flex_shrink_0()
                        .cursor(CursorStyle::ResizeUpDown)
                        .bg(hsla(t.panel_border))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, e, _w, cx| {
                                this.start_resize(ResizeTarget::Terminal, e, cx)
                            }),
                        ),
                )
                .child(self.render_terminal_panel(cx));
        }

        let mut body = div()
            .flex_1()
            .w_full()
            .flex()
            .flex_row()
            .overflow_hidden()
            .child(self.render_activity_bar(cx));

        if self.left_open {
            body = body.child(self.render_left_sidebar(cx)).child(
                div()
                    .id("resize-left")
                    .w(px(4.0))
                    .h_full()
                    .flex_shrink_0()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .bg(hsla(t.panel_border))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e, _w, cx| {
                            this.start_resize(ResizeTarget::LeftSidebar, e, cx)
                        }),
                    ),
            );
        }

        body = body.child(center);

        if self.right_open {
            body = body
                .child(
                    div()
                        .id("resize-right")
                        .w(px(4.0))
                        .h_full()
                        .flex_shrink_0()
                        .cursor(CursorStyle::ResizeLeftRight)
                        .bg(hsla(t.panel_border))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, e, _w, cx| {
                                this.start_resize(ResizeTarget::RightSidebar, e, cx)
                            }),
                        ),
                )
                .child(self.render_right_sidebar());
        }

        let mut root = div()
            .id("workbench-root")
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(hsla(t.editor_bg))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .capture_key_down(cx.listener(Self::on_key_down))
            .child(body)
            .child(self.render_status_bar(cx));

        if self.palette_open {
            root = root.child(self.render_command_palette(cx));
        }

        root
    }
}

fn prompt_value_mut(prompt: &mut ExplorerPrompt) -> &mut String {
    match prompt {
        ExplorerPrompt::NewFile { value, .. }
        | ExplorerPrompt::NewFolder { value, .. }
        | ExplorerPrompt::Rename { value, .. } => value,
    }
}

fn parse_line_col(input: &str) -> (Option<usize>, usize) {
    let trimmed = input.trim().trim_start_matches(':');
    let mut parts = trimmed.split(':');
    let line = parts.next().and_then(|s| s.parse::<usize>().ok());
    let col = parts
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1);
    (line, col)
}

fn user_keybindings_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("fastide").join("keybindings.json"));
        }
    }
    std::env::var_os("HOME").map(PathBuf::from).map(|home| {
        home.join(".config")
            .join("fastide")
            .join("keybindings.json")
    })
}
