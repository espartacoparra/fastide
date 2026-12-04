//! Core TUI application state and keyboard/mouse event dispatcher.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use git::{GitEntry, GitRepo, GitStatus};
use lsp_client::{
    server_candidates_for_language, server_key_for_language, Diagnostic, LspClient,
};
use ratatui::layout::Rect;
use syntax::{extract_symbols, DocumentSymbol};
use terminal::TerminalSession;
use text_core::Motion;
use theme::Theme;
use workspace::{FileTree, SearchMatch, WorkspaceWatcher};

use crate::editor::TuiEditor;
use crate::memory;

const MAX_CLOSED_TABS: usize = 50;
const MAX_LSP_SYNC_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPane {
    Editor,
    Sidebar,
    Terminal,
    FindInput,
    ReplaceInput,
    SearchInput,
    GitCommitInput,
    Palette,
    ExplorerPrompt,
    ConfirmClose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Explorer,
    Search,
    Git,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteMode {
    Commands,
    QuickOpen,
    GoToLine,
    GoToSymbol,
    Problems,
    ThemePicker,
    SaveAs,
}

#[derive(Debug, Clone)]
pub enum ExplorerPromptKind {
    NewFile { parent: PathBuf },
    NewFolder { parent: PathBuf },
    Rename { target: PathBuf },
}

#[derive(Debug, Clone)]
pub struct ExplorerPrompt {
    pub kind: ExplorerPromptKind,
    pub value: String,
}

#[derive(Debug, Clone)]
pub enum ConfirmAction {
    CloseTab(usize),
    Quit,
}

#[derive(Debug, Clone)]
pub struct DiffView {
    pub title: String,
    pub lines: Vec<String>,
    pub scroll: usize,
}

/// Cached layout rectangles from the most recent render pass, used for mouse hit-testing.
#[derive(Debug, Clone, Copy, Default)]
pub struct LayoutRects {
    pub tab_bar: Rect,
    pub sidebar: Rect,
    pub editor: Rect,
    pub terminal: Rect,
}

#[derive(Debug, Clone, Copy)]
pub struct CommandEntry {
    pub id: &'static str,
    pub label: &'static str,
    pub shortcut: &'static str,
}

pub const COMMANDS: &[CommandEntry] = &[
    CommandEntry { id: "file.new", label: "File: New Untitled File", shortcut: "Ctrl+N" },
    CommandEntry { id: "file.save", label: "File: Save", shortcut: "Ctrl+S" },
    CommandEntry { id: "file.saveAs", label: "File: Save As...", shortcut: "" },
    CommandEntry { id: "file.close", label: "File: Close Tab", shortcut: "Ctrl+W" },
    CommandEntry { id: "file.reopen", label: "File: Reopen Closed Tab", shortcut: "" },
    CommandEntry { id: "view.explorer", label: "View: Toggle Sidebar / Explorer", shortcut: "Ctrl+B" },
    CommandEntry { id: "view.search", label: "View: Global Search", shortcut: "Alt+S" },
    CommandEntry { id: "view.git", label: "View: Source Control (Git)", shortcut: "Alt+G" },
    CommandEntry { id: "view.terminal", label: "View: Toggle Integrated Terminal", shortcut: "F4" },
    CommandEntry { id: "view.theme", label: "Preferences: Color Theme", shortcut: "" },
    CommandEntry { id: "edit.find", label: "Edit: Find in File", shortcut: "Ctrl+F" },
    CommandEntry { id: "edit.replace", label: "Edit: Find and Replace", shortcut: "Ctrl+H" },
    CommandEntry { id: "go.file", label: "Go to File (Quick Open)", shortcut: "Ctrl+P" },
    CommandEntry { id: "go.line", label: "Go to Line...", shortcut: "Ctrl+G" },
    CommandEntry { id: "go.symbol", label: "Go to Symbol in Editor", shortcut: "Alt+O" },
    CommandEntry { id: "go.problems", label: "View: Problems (Diagnostics)", shortcut: "" },
    CommandEntry { id: "lsp.definition", label: "LSP: Go to Definition", shortcut: "F12" },
    CommandEntry { id: "lsp.hover", label: "LSP: Show Hover Info", shortcut: "F2" },
    CommandEntry { id: "git.refresh", label: "Git: Refresh Status", shortcut: "" },
    CommandEntry { id: "git.stageAll", label: "Git: Stage All Changes", shortcut: "" },
    CommandEntry { id: "app.quit", label: "Quit FastIDE TUI", shortcut: "Ctrl+Q" },
];

pub struct TuiApp {
    pub should_quit: bool,
    pub dirty_ui: bool,
    pub theme: Theme,
    pub focus: FocusPane,
    pub layout_rects: LayoutRects,

    // Tabs & editors
    pub tabs: Vec<TuiEditor>,
    pub active_tab: usize,
    pub closed_tabs: Vec<PathBuf>,
    pub clipboard: String,

    // Sidebar
    pub sidebar_open: bool,
    pub sidebar_tab: SidebarTab,
    pub sidebar_width: u16,
    pub file_tree: Option<FileTree>,
    pub watcher: Option<WorkspaceWatcher>,
    pub explorer_selected: usize,
    pub explorer_scroll: usize,
    pub explorer_prompt: Option<ExplorerPrompt>,

    // Global search
    pub search_query: String,
    pub search_results: Vec<SearchMatch>,
    pub search_selected: usize,

    // Git
    pub git_repo: Option<GitRepo>,
    pub git_status: GitStatus,
    pub git_selected: usize,
    pub git_commit_msg: String,
    pub diff_view: Option<DiffView>,

    // In-file Find / Replace
    pub find_open: bool,
    pub find_with_replace: bool,
    pub find_query: String,
    pub replace_query: String,

    // Integrated terminal
    pub terminal_open: bool,
    pub terminal_height: u16,
    pub terminal: Option<TerminalSession>,

    // Command palette & modals
    pub palette_mode: PaletteMode,
    pub palette_query: String,
    pub palette_selected: usize,
    pub palette_files: Vec<PathBuf>,
    pub palette_symbols: Vec<DocumentSymbol>,
    pub palette_problems: Vec<(PathBuf, Diagnostic)>,
    pub confirm_action: Option<ConfirmAction>,

    // LSP
    pub lsp_clients: HashMap<String, LspClient>,
    pub last_lsp_synced_version: u64,

    // Status bar notice / hover popup
    pub notice: Option<String>,
    pub hover_popup: Option<String>,
}

impl TuiApp {
    pub fn new(cli_paths: Vec<PathBuf>) -> Self {
        let mut root_dir: Option<PathBuf> = None;
        let mut initial_files: Vec<PathBuf> = Vec::new();

        for p in cli_paths {
            if p.is_dir() {
                if root_dir.is_none() {
                    root_dir = Some(p.canonicalize().unwrap_or(p));
                }
            } else {
                let abs = if p.is_absolute() {
                    p
                } else {
                    std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p)
                };
                if root_dir.is_none() {
                    if let Some(parent) = abs.parent() {
                        if parent.is_dir() {
                            root_dir = Some(parent.canonicalize().unwrap_or_else(|_| parent.to_path_buf()));
                        }
                    }
                }
                initial_files.push(abs);
            }
        }

        if root_dir.is_none() {
            root_dir = std::env::current_dir().ok();
        }

        let file_tree = root_dir.as_deref().and_then(|r| FileTree::open(r).ok());
        let watcher = root_dir.as_deref().and_then(|r| WorkspaceWatcher::watch(r).ok());
        let git_repo = root_dir.as_deref().and_then(GitRepo::discover);
        let git_status = git_repo.as_ref().map(GitRepo::status).unwrap_or_default();

        let mut tabs: Vec<TuiEditor> = initial_files
            .into_iter()
            .map(|p| TuiEditor::open(Some(p)))
            .collect();
        if tabs.is_empty() {
            tabs.push(TuiEditor::open(None));
        }

        let mut app = Self {
            should_quit: false,
            dirty_ui: true,
            theme: Theme::dark_plus(),
            focus: FocusPane::Editor,
            layout_rects: LayoutRects::default(),
            tabs,
            active_tab: 0,
            closed_tabs: Vec::new(),
            clipboard: String::new(),
            sidebar_open: file_tree.is_some(),
            sidebar_tab: SidebarTab::Explorer,
            sidebar_width: 28,
            file_tree,
            watcher,
            explorer_selected: 0,
            explorer_scroll: 0,
            explorer_prompt: None,
            search_query: String::new(),
            search_results: Vec::new(),
            search_selected: 0,
            git_repo,
            git_status,
            git_selected: 0,
            git_commit_msg: String::new(),
            diff_view: None,
            find_open: false,
            find_with_replace: false,
            find_query: String::new(),
            replace_query: String::new(),
            terminal_open: false,
            terminal_height: 12,
            terminal: None,
            palette_mode: PaletteMode::Commands,
            palette_query: String::new(),
            palette_selected: 0,
            palette_files: Vec::new(),
            palette_symbols: Vec::new(),
            palette_problems: Vec::new(),
            confirm_action: None,
            lsp_clients: HashMap::new(),
            last_lsp_synced_version: 0,
            notice: None,
            hover_popup: None,
        };

        app.refresh_active_decorations();
        app
    }

    pub fn workspace_dir(&self) -> Option<&Path> {
        self.file_tree.as_ref().map(FileTree::root)
    }

    pub fn active_editor(&self) -> Option<&TuiEditor> {
        self.tabs.get(self.active_tab)
    }

    pub fn active_editor_mut(&mut self) -> Option<&mut TuiEditor> {
        self.tabs.get_mut(self.active_tab)
    }

    /// Periodic background tick called from the event loop (~30ms).
    /// Returns `true` if UI state changed and needs a redraw.
    pub fn tick(&mut self, tick_count: u64) -> bool {
        let mut changed = false;

        // Reap exited terminal and poll PTY output only when visible.
        if let Some(term) = &self.terminal {
            if !term.is_alive() {
                self.terminal = None;
                self.terminal_open = false;
                if self.focus == FocusPane::Terminal {
                    self.focus = FocusPane::Editor;
                }
                memory::reclaim_memory();
                changed = true;
            } else if self.terminal_open && term.take_dirty() {
                changed = true;
            }
        }

        // Every ~300ms (10 ticks): sync LSP edits, diagnostics, and fs watcher.
        if tick_count.is_multiple_of(10) {
            if self.sync_active_lsp_changes() {
                changed = true;
            }
            if self.poll_lsp_diagnostics() {
                changed = true;
            }
            if let Some(watcher) = &self.watcher {
                if watcher.take_dirty_paths().is_some() {
                    if let Some(tree) = &mut self.file_tree {
                        tree.refresh();
                    }
                    self.refresh_git_status();
                    changed = true;
                }
            }
        }

        // Every ~60s (2000 ticks): reclaim idle heap pages.
        if tick_count.is_multiple_of(2_000) {
            memory::reclaim_memory();
        }

        if changed {
            self.dirty_ui = true;
        }
        changed
    }

    pub fn sync_terminal_size(&mut self) {
        if !self.terminal_open {
            return;
        }
        let rect = self.layout_rects.terminal;
        let rows = rect.height.saturating_sub(1).max(2);
        let cols = rect.width.max(10);
        if let Some(term) = &mut self.terminal {
            if term.size() != (rows, cols) {
                term.resize(rows, cols);
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        self.dirty_ui = true;
        self.hover_popup = None;

        // Modal overlays intercept first.
        match self.focus {
            FocusPane::ConfirmClose => {
                self.handle_confirm_key(key);
                return;
            }
            FocusPane::Palette => {
                self.handle_palette_key(key);
                return;
            }
            FocusPane::ExplorerPrompt => {
                self.handle_explorer_prompt_key(key);
                return;
            }
            FocusPane::Terminal => {
                if self.handle_terminal_key(key) {
                    return;
                }
            }
            _ => {}
        }

        // Global shortcuts (work from Editor, Sidebar, Find, Search, Git).
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        match (ctrl, shift, alt, key.code) {
            (true, false, false, KeyCode::Char('q')) => {
                self.request_quit();
                return;
            }
            (false, false, false, KeyCode::F(1)) | (true, true, false, KeyCode::Char('P')) => {
                self.open_palette(PaletteMode::Commands);
                return;
            }
            (true, false, false, KeyCode::Char('p')) => {
                self.open_palette(PaletteMode::QuickOpen);
                return;
            }
            (true, false, false, KeyCode::Char('g')) => {
                self.open_palette(PaletteMode::GoToLine);
                return;
            }
            (false, false, true, KeyCode::Char('o')) => {
                self.open_palette(PaletteMode::GoToSymbol);
                return;
            }
            (true, false, false, KeyCode::Char('b')) => {
                self.toggle_sidebar();
                return;
            }
            (false, false, true, KeyCode::Char('s')) => {
                self.sidebar_open = true;
                self.sidebar_tab = SidebarTab::Search;
                self.focus = FocusPane::SearchInput;
                return;
            }
            (false, false, true, KeyCode::Char('g')) => {
                self.sidebar_open = true;
                self.sidebar_tab = SidebarTab::Git;
                self.refresh_git_status();
                self.focus = FocusPane::Sidebar;
                return;
            }
            (false, false, false, KeyCode::F(4)) | (true, false, false, KeyCode::Char('`')) => {
                self.toggle_terminal();
                return;
            }
            (true, false, false, KeyCode::Char('n')) => {
                self.open_new_untitled();
                return;
            }
            (true, false, false, KeyCode::Char('s')) => {
                self.save_active_tab();
                return;
            }
            (true, false, false, KeyCode::Char('w')) => {
                if self.diff_view.is_some() {
                    self.close_diff();
                } else {
                    self.request_close_tab(self.active_tab);
                }
                return;
            }
            (true, false, false, KeyCode::Char('f')) => {
                self.open_find(false);
                return;
            }
            (true, false, false, KeyCode::Char('h')) => {
                self.open_find(true);
                return;
            }
            (false, false, true, KeyCode::Left) => {
                if self.tabs.len() > 1 {
                    let prev = if self.active_tab == 0 {
                        self.tabs.len() - 1
                    } else {
                        self.active_tab - 1
                    };
                    self.switch_tab(prev);
                }
                return;
            }
            (false, false, true, KeyCode::Right) => {
                if self.tabs.len() > 1 {
                    let next = (self.active_tab + 1) % self.tabs.len();
                    self.switch_tab(next);
                }
                return;
            }
            (false, false, true, KeyCode::Char(c @ '1'..='9')) => {
                let idx = (c as usize) - ('1' as usize);
                if idx < self.tabs.len() {
                    self.switch_tab(idx);
                }
                return;
            }
            (false, false, false, KeyCode::F(12)) => {
                self.lsp_goto_definition();
                return;
            }
            (false, false, false, KeyCode::F(2)) => {
                self.lsp_hover();
                return;
            }
            _ => {}
        }

        // Dispatch to active focus pane.
        match self.focus {
            FocusPane::Editor => self.handle_editor_key(key),
            FocusPane::Sidebar => self.handle_sidebar_key(key),
            FocusPane::FindInput | FocusPane::ReplaceInput => self.handle_find_key(key),
            FocusPane::SearchInput => self.handle_search_input_key(key),
            FocusPane::GitCommitInput => self.handle_git_commit_key(key),
            FocusPane::Terminal
            | FocusPane::Palette
            | FocusPane::ExplorerPrompt
            | FocusPane::ConfirmClose => {}
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        self.dirty_ui = true;
        let col = mouse.column;
        let row = mouse.row;
        let rects = self.layout_rects;

        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self.focus == FocusPane::Palette || self.focus == FocusPane::ConfirmClose {
                    return;
                }
                if contains(rects.tab_bar, col, row) {
                    self.handle_tab_bar_click(col);
                } else if self.sidebar_open && contains(rects.sidebar, col, row) {
                    self.focus = FocusPane::Sidebar;
                    let rel_row = row.saturating_sub(rects.sidebar.y);
                    if rel_row == 0 {
                        // Cycle sidebar tab on header click.
                        self.sidebar_tab = match self.sidebar_tab {
                            SidebarTab::Explorer => SidebarTab::Search,
                            SidebarTab::Search => SidebarTab::Git,
                            SidebarTab::Git => SidebarTab::Explorer,
                        };
                        if self.sidebar_tab == SidebarTab::Git {
                            self.refresh_git_status();
                        }
                    } else {
                        self.handle_sidebar_row_click(rel_row.saturating_sub(1) as usize);
                    }
                } else if self.terminal_open && contains(rects.terminal, col, row) {
                    self.focus = FocusPane::Terminal;
                } else if contains(rects.editor, col, row) {
                    self.focus = FocusPane::Editor;
                    if self.diff_view.is_none() {
                        let gutter_w = self.editor_gutter_width();
                        let rel_y = row.saturating_sub(rects.editor.y) as usize;
                        let rel_x = col
                            .saturating_sub(rects.editor.x)
                            .saturating_sub(gutter_w) as usize;
                        let extend = mouse.modifiers.contains(KeyModifiers::SHIFT);
                        if let Some(ed) = self.active_editor_mut() {
                            let line = ed.scroll_y + rel_y;
                            let target_col = ed.scroll_x + rel_x;
                            ed.click_at(line, target_col, extend);
                        }
                    }
                }
            }
            MouseEventKind::ScrollUp => {
                if self.sidebar_open && contains(rects.sidebar, col, row) {
                    self.explorer_scroll = self.explorer_scroll.saturating_sub(3);
                } else if self.terminal_open && contains(rects.terminal, col, row) {
                    if let Some(term) = &mut self.terminal {
                        term.scroll_by(3);
                    }
                } else if let Some(diff) = &mut self.diff_view {
                    diff.scroll = diff.scroll.saturating_sub(3);
                } else if let Some(ed) = self.active_editor_mut() {
                    ed.scroll_y = ed.scroll_y.saturating_sub(3);
                }
            }
            MouseEventKind::ScrollDown => {
                if self.sidebar_open && contains(rects.sidebar, col, row) {
                    self.explorer_scroll = self.explorer_scroll.saturating_add(3);
                } else if self.terminal_open && contains(rects.terminal, col, row) {
                    if let Some(term) = &mut self.terminal {
                        term.scroll_by(-3);
                    }
                } else if let Some(diff) = &mut self.diff_view {
                    let max_scroll = diff.lines.len().saturating_sub(1);
                    diff.scroll = (diff.scroll + 3).min(max_scroll);
                } else if let Some(ed) = self.active_editor_mut() {
                    let max_scroll = ed.buffer.line_count().saturating_sub(1);
                    ed.scroll_y = (ed.scroll_y + 3).min(max_scroll);
                }
            }
            _ => {}
        }
    }

    pub fn editor_gutter_width(&self) -> u16 {
        let lines = self
            .active_editor()
            .map(|e| e.buffer.line_count())
            .unwrap_or(1);
        let digits = lines.max(1).ilog10() as u16 + 1;
        // 1 diag + digits + 1 space + 1 git bar + 1 space
        digits.max(3) + 4
    }

    fn handle_tab_bar_click(&mut self, col: u16) {
        let mut x = self.layout_rects.tab_bar.x;
        for (i, tab) in self.tabs.iter().enumerate() {
            let label = format!(
                " {}{} ",
                if tab.is_dirty() { "● " } else { "" },
                tab.title()
            );
            let w = label.chars().count() as u16 + 1;
            if col >= x && col < x + w {
                self.diff_view = None;
                self.switch_tab(i);
                self.focus = FocusPane::Editor;
                return;
            }
            x = x.saturating_add(w);
        }
    }

    fn handle_sidebar_row_click(&mut self, rel_idx: usize) {
        match self.sidebar_tab {
            SidebarTab::Explorer => {
                let idx = self.explorer_scroll + rel_idx;
                let row = self
                    .file_tree
                    .as_ref()
                    .and_then(|t| t.visible_rows().get(idx).cloned());
                if let Some(r) = row {
                    self.explorer_selected = idx;
                    if r.is_dir {
                        if let Some(tree) = &mut self.file_tree {
                            tree.toggle_dir(&r.path);
                        }
                    } else {
                        self.open_or_focus_file(r.path);
                    }
                }
            }
            SidebarTab::Search => {
                // Row 0 is search input box, results start at row 1.
                if rel_idx == 0 {
                    self.focus = FocusPane::SearchInput;
                } else if let Some(m) = self.search_results.get(rel_idx - 1).cloned() {
                    self.search_selected = rel_idx - 1;
                    self.open_or_focus_file(m.path);
                    if let Some(ed) = self.active_editor_mut() {
                        ed.goto_line_col(m.line.saturating_sub(1), m.col);
                    }
                    self.focus = FocusPane::Editor;
                }
            }
            SidebarTab::Git => {
                self.git_selected = rel_idx;
                self.open_selected_git_diff();
            }
        }
    }

    // ────────────────────────── Editor Keys ──────────────────────────

    fn handle_editor_key(&mut self, key: KeyEvent) {
        if self.diff_view.is_some() {
            match key.code {
                KeyCode::Esc => self.close_diff(),
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(d) = &mut self.diff_view {
                        d.scroll = d.scroll.saturating_sub(1);
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(d) = &mut self.diff_view {
                        d.scroll = (d.scroll + 1).min(d.lines.len().saturating_sub(1));
                    }
                }
                KeyCode::PageUp => {
                    if let Some(d) = &mut self.diff_view {
                        d.scroll = d.scroll.saturating_sub(20);
                    }
                }
                KeyCode::PageDown => {
                    if let Some(d) = &mut self.diff_view {
                        d.scroll = (d.scroll + 20).min(d.lines.len().saturating_sub(1));
                    }
                }
                _ => {}
            }
            return;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        if ctrl && !alt {
            match key.code {
                KeyCode::Char('z') => {
                    if let Some(ed) = self.active_editor_mut() {
                        ed.undo();
                    }
                    return;
                }
                KeyCode::Char('y') => {
                    if let Some(ed) = self.active_editor_mut() {
                        ed.redo();
                    }
                    return;
                }
                KeyCode::Char('a') => {
                    if let Some(ed) = self.active_editor_mut() {
                        ed.select_all();
                    }
                    return;
                }
                KeyCode::Char('c') => {
                    if let Some(ed) = self.active_editor() {
                        let sel = ed.selected_text();
                        if !sel.is_empty() {
                            self.clipboard = sel;
                            self.notice = Some("Copied selection".to_string());
                        }
                    }
                    return;
                }
                KeyCode::Char('x') => {
                    let sel = self
                        .active_editor()
                        .map(TuiEditor::selected_text)
                        .unwrap_or_default();
                    if !sel.is_empty() {
                        self.clipboard = sel;
                        if let Some(ed) = self.active_editor_mut() {
                            ed.backspace();
                        }
                        self.notice = Some("Cut selection".to_string());
                    }
                    return;
                }
                KeyCode::Char('v') => {
                    if !self.clipboard.is_empty() {
                        let text = self.clipboard.clone();
                        if let Some(ed) = self.active_editor_mut() {
                            ed.insert_text(&text);
                        }
                    }
                    return;
                }
                KeyCode::Left => {
                    if let Some(ed) = self.active_editor_mut() {
                        ed.move_cursor(Motion::WordLeft, shift);
                    }
                    self.ensure_active_cursor_visible();
                    return;
                }
                KeyCode::Right => {
                    if let Some(ed) = self.active_editor_mut() {
                        ed.move_cursor(Motion::WordRight, shift);
                    }
                    self.ensure_active_cursor_visible();
                    return;
                }
                KeyCode::Home => {
                    if let Some(ed) = self.active_editor_mut() {
                        ed.move_cursor(Motion::DocStart, shift);
                    }
                    self.ensure_active_cursor_visible();
                    return;
                }
                KeyCode::End => {
                    if let Some(ed) = self.active_editor_mut() {
                        ed.move_cursor(Motion::DocEnd, shift);
                    }
                    self.ensure_active_cursor_visible();
                    return;
                }
                _ => {}
            }
        }

        let vp_rows = self.layout_rects.editor.height.max(1) as isize;
        match key.code {
            KeyCode::Esc => {
                if self.find_open {
                    self.close_find();
                } else {
                    self.notice = None;
                }
            }
            KeyCode::Left => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.move_cursor(Motion::Left, shift);
                }
            }
            KeyCode::Right => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.move_cursor(Motion::Right, shift);
                }
            }
            KeyCode::Up => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.move_cursor(Motion::Up, shift);
                }
            }
            KeyCode::Down => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.move_cursor(Motion::Down, shift);
                }
            }
            KeyCode::Home => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.move_cursor(Motion::LineStart, shift);
                }
            }
            KeyCode::End => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.move_cursor(Motion::LineEnd, shift);
                }
            }
            KeyCode::PageUp => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.page_move(-vp_rows, shift);
                }
            }
            KeyCode::PageDown => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.page_move(vp_rows, shift);
                }
            }
            KeyCode::Enter => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.insert_newline();
                }
            }
            KeyCode::Tab => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.insert_tab();
                }
            }
            KeyCode::Backspace => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.backspace();
                }
            }
            KeyCode::Delete => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.delete();
                }
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                let mut buf = [0u8; 4];
                let s = c.encode_utf8(&mut buf);
                if let Some(ed) = self.active_editor_mut() {
                    ed.insert_text(s);
                }
            }
            _ => {}
        }
        self.ensure_active_cursor_visible();
    }

    pub fn ensure_active_cursor_visible(&mut self) {
        let gutter_w = self.editor_gutter_width();
        let rows = self.layout_rects.editor.height.max(1) as usize;
        let cols = self
            .layout_rects
            .editor
            .width
            .saturating_sub(gutter_w)
            .max(1) as usize;
        if let Some(ed) = self.active_editor_mut() {
            ed.ensure_cursor_visible(rows, cols);
        }
    }

    // ────────────────────────── Sidebar Keys ──────────────────────────

    fn handle_sidebar_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.focus = FocusPane::Editor;
                return;
            }
            KeyCode::Tab => {
                self.sidebar_tab = match self.sidebar_tab {
                    SidebarTab::Explorer => SidebarTab::Search,
                    SidebarTab::Search => SidebarTab::Git,
                    SidebarTab::Git => SidebarTab::Explorer,
                };
                if self.sidebar_tab == SidebarTab::Git {
                    self.refresh_git_status();
                }
                return;
            }
            _ => {}
        }

        match self.sidebar_tab {
            SidebarTab::Explorer => self.handle_explorer_key(key),
            SidebarTab::Search => self.handle_search_results_key(key),
            SidebarTab::Git => self.handle_git_sidebar_key(key),
        }
    }

    fn handle_explorer_key(&mut self, key: KeyEvent) {
        let row_count = self
            .file_tree
            .as_ref()
            .map(|t| t.visible_rows().len())
            .unwrap_or(0);

        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.explorer_selected = self.explorer_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if row_count > 0 {
                    self.explorer_selected = (self.explorer_selected + 1).min(row_count - 1);
                }
            }
            KeyCode::Enter | KeyCode::Right | KeyCode::Char(' ') => {
                let row = self
                    .file_tree
                    .as_ref()
                    .and_then(|t| t.visible_rows().get(self.explorer_selected).cloned());
                if let Some(r) = row {
                    if r.is_dir {
                        if let Some(tree) = &mut self.file_tree {
                            tree.toggle_dir(&r.path);
                        }
                    } else {
                        self.open_or_focus_file(r.path);
                        self.focus = FocusPane::Editor;
                    }
                }
            }
            KeyCode::Left => {
                let row = self
                    .file_tree
                    .as_ref()
                    .and_then(|t| t.visible_rows().get(self.explorer_selected).cloned());
                if let Some(r) = row {
                    if r.is_dir && r.expanded {
                        if let Some(tree) = &mut self.file_tree {
                            tree.toggle_dir(&r.path);
                        }
                    }
                }
            }
            KeyCode::Char('a') => {
                if let Some(parent) = self.explorer_target_dir() {
                    self.explorer_prompt = Some(ExplorerPrompt {
                        kind: ExplorerPromptKind::NewFile { parent },
                        value: String::new(),
                    });
                    self.focus = FocusPane::ExplorerPrompt;
                }
            }
            KeyCode::Char('A') => {
                if let Some(parent) = self.explorer_target_dir() {
                    self.explorer_prompt = Some(ExplorerPrompt {
                        kind: ExplorerPromptKind::NewFolder { parent },
                        value: String::new(),
                    });
                    self.focus = FocusPane::ExplorerPrompt;
                }
            }
            KeyCode::Char('r') => {
                let target = self
                    .file_tree
                    .as_ref()
                    .and_then(|t| t.visible_rows().get(self.explorer_selected))
                    .map(|r| (r.path.clone(), r.name.clone()));
                if let Some((target, name)) = target {
                    self.explorer_prompt = Some(ExplorerPrompt {
                        kind: ExplorerPromptKind::Rename { target },
                        value: name,
                    });
                    self.focus = FocusPane::ExplorerPrompt;
                }
            }
            KeyCode::Char('d') => {
                let target = self
                    .file_tree
                    .as_ref()
                    .and_then(|t| t.visible_rows().get(self.explorer_selected))
                    .map(|r| r.path.clone());
                if let (Some(target), Some(tree)) = (target, &mut self.file_tree) {
                    match tree.delete(&target) {
                        Ok(()) => self.notice = Some(format!("Deleted {}", target.display())),
                        Err(e) => self.notice = Some(format!("Delete failed: {e}")),
                    }
                }
            }
            KeyCode::Char('R') => {
                if let Some(tree) = &mut self.file_tree {
                    tree.refresh();
                    self.notice = Some("Explorer refreshed".to_string());
                }
            }
            _ => {}
        }

        // Keep explorer selection visible.
        let vis_h = self.layout_rects.sidebar.height.saturating_sub(2).max(1) as usize;
        if self.explorer_selected < self.explorer_scroll {
            self.explorer_scroll = self.explorer_selected;
        } else if self.explorer_selected >= self.explorer_scroll + vis_h {
            self.explorer_scroll = self.explorer_selected + 1 - vis_h;
        }
    }

    fn explorer_target_dir(&self) -> Option<PathBuf> {
        let tree = self.file_tree.as_ref()?;
        if let Some(row) = tree.visible_rows().get(self.explorer_selected) {
            if row.is_dir {
                return Some(row.path.clone());
            }
            if let Some(parent) = row.path.parent() {
                return Some(parent.to_path_buf());
            }
        }
        Some(tree.root().to_path_buf())
    }

    fn handle_explorer_prompt_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.explorer_prompt = None;
                self.focus = FocusPane::Sidebar;
            }
            KeyCode::Enter => {
                if let Some(prompt) = self.explorer_prompt.take() {
                    let name = prompt.value.trim().to_string();
                    if !name.is_empty() {
                        if let Some(tree) = &mut self.file_tree {
                            let res = match prompt.kind {
                                ExplorerPromptKind::NewFile { parent } => {
                                    tree.create_file(&parent, &name).map(|p| {
                                        self.open_or_focus_file(p);
                                        "Created file".to_string()
                                    })
                                }
                                ExplorerPromptKind::NewFolder { parent } => {
                                    tree.create_dir(&parent, &name).map(|_| "Created folder".to_string())
                                }
                                ExplorerPromptKind::Rename { target } => {
                                    tree.rename(&target, &name).map(|_| "Renamed".to_string())
                                }
                            };
                            match res {
                                Ok(msg) => self.notice = Some(msg),
                                Err(e) => self.notice = Some(format!("Explorer error: {e}")),
                            }
                        }
                    }
                }
                self.focus = FocusPane::Sidebar;
            }
            KeyCode::Backspace => {
                if let Some(p) = &mut self.explorer_prompt {
                    p.value.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Some(p) = &mut self.explorer_prompt {
                    p.value.push(c);
                }
            }
            _ => {}
        }
    }

    // ────────────────────────── Global Search ──────────────────────────

    fn handle_search_input_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.focus = FocusPane::Editor,
            KeyCode::Enter | KeyCode::Down => {
                self.run_global_search();
                if !self.search_results.is_empty() {
                    self.focus = FocusPane::Sidebar;
                }
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                self.run_global_search();
            }
            KeyCode::Char(c) => {
                self.search_query.push(c);
                self.run_global_search();
            }
            _ => {}
        }
    }

    fn handle_search_results_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('/') => {
                self.focus = FocusPane::SearchInput;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.search_selected == 0 {
                    self.focus = FocusPane::SearchInput;
                } else {
                    self.search_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.search_results.is_empty() {
                    self.search_selected = (self.search_selected + 1).min(self.search_results.len() - 1);
                }
            }
            KeyCode::Enter => {
                if let Some(m) = self.search_results.get(self.search_selected).cloned() {
                    self.open_or_focus_file(m.path);
                    if let Some(ed) = self.active_editor_mut() {
                        ed.goto_line_col(m.line.saturating_sub(1), m.col);
                    }
                    self.ensure_active_cursor_visible();
                    self.focus = FocusPane::Editor;
                }
            }
            _ => {}
        }
    }

    fn run_global_search(&mut self) {
        self.search_results.clear();
        self.search_selected = 0;
        if self.search_query.trim().is_empty() {
            self.search_results.shrink_to_fit();
            return;
        }
        if let Some(tree) = &self.file_tree {
            self.search_results = tree.search_text(&self.search_query, 60);
        }
    }

    // ────────────────────────── Git Sidebar ──────────────────────────

    pub fn git_entries_flat(&self) -> Vec<(bool, &GitEntry)> {
        let mut out = Vec::with_capacity(self.git_status.staged.len() + self.git_status.unstaged.len());
        for e in &self.git_status.staged {
            out.push((true, e));
        }
        for e in &self.git_status.unstaged {
            out.push((false, e));
        }
        out
    }

    fn handle_git_sidebar_key(&mut self, key: KeyEvent) {
        let total = self.git_status.staged.len() + self.git_status.unstaged.len();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.git_selected = self.git_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if total > 0 {
                    self.git_selected = (self.git_selected + 1).min(total - 1);
                }
            }
            KeyCode::Enter => {
                self.open_selected_git_diff();
            }
            KeyCode::Char(' ') | KeyCode::Char('s') => {
                let item = self
                    .git_entries_flat()
                    .get(self.git_selected)
                    .map(|(staged, e)| (*staged, e.path.clone()));
                if let (Some((staged, path)), Some(repo)) = (item, &self.git_repo) {
                    let res = if staged {
                        repo.unstage(&path)
                    } else {
                        repo.stage(&path)
                    };
                    match res {
                        Ok(()) => self.refresh_git_status(),
                        Err(e) => self.notice = Some(format!("Git error: {e}")),
                    }
                }
            }
            KeyCode::Char('c') => {
                self.focus = FocusPane::GitCommitInput;
            }
            KeyCode::Char('r') => {
                self.refresh_git_status();
                self.notice = Some("Git status refreshed".to_string());
            }
            _ => {}
        }
    }

    fn handle_git_commit_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.focus = FocusPane::Sidebar;
            }
            KeyCode::Enter => {
                let msg = self.git_commit_msg.trim().to_string();
                if !msg.is_empty() {
                    if let Some(repo) = &self.git_repo {
                        match repo.commit(&msg, false) {
                            Ok(out) => {
                                self.git_commit_msg.clear();
                                self.diff_view = None;
                                self.refresh_git_status();
                                self.notice = Some(out.lines().next().unwrap_or("Committed").to_string());
                                memory::reclaim_memory();
                            }
                            Err(e) => self.notice = Some(format!("Commit failed: {e}")),
                        }
                    }
                }
                self.focus = FocusPane::Sidebar;
            }
            KeyCode::Backspace => {
                self.git_commit_msg.pop();
            }
            KeyCode::Char(c) => {
                self.git_commit_msg.push(c);
            }
            _ => {}
        }
    }

    fn open_selected_git_diff(&mut self) {
        let item = self
            .git_entries_flat()
            .get(self.git_selected)
            .map(|(staged, e)| (*staged, (*e).clone()));
        if let (Some((staged, entry)), Some(repo)) = (item, &self.git_repo) {
            let text = repo.diff_file(&entry, staged);
            let lines: Vec<String> = text.lines().map(ToOwned::to_owned).collect();
            self.diff_view = Some(DiffView {
                title: format!(
                    "{} ({})",
                    entry.path,
                    if staged { "staged" } else { "working tree" }
                ),
                lines,
                scroll: 0,
            });
            self.focus = FocusPane::Editor;
        }
    }

    pub fn close_diff(&mut self) {
        self.diff_view = None;
        memory::reclaim_memory();
    }

    pub fn refresh_git_status(&mut self) {
        if let Some(repo) = &self.git_repo {
            self.git_status = repo.status();
            let total = self.git_status.staged.len() + self.git_status.unstaged.len();
            if total == 0 {
                self.git_selected = 0;
            } else {
                self.git_selected = self.git_selected.min(total - 1);
            }
        }
    }

    // ────────────────────────── Find / Replace ──────────────────────────

    fn open_find(&mut self, with_replace: bool) {
        self.diff_view = None;
        self.find_open = true;
        self.find_with_replace = with_replace;
        self.focus = FocusPane::FindInput;
        if !self.find_query.is_empty() {
            let q = self.find_query.clone();
            if let Some(ed) = self.active_editor_mut() {
                ed.update_find(&q);
            }
        }
    }

    fn close_find(&mut self) {
        self.find_open = false;
        self.find_with_replace = false;
        if let Some(ed) = self.active_editor_mut() {
            ed.clear_find();
        }
        self.focus = FocusPane::Editor;
        memory::reclaim_memory();
    }

    fn handle_find_key(&mut self, key: KeyEvent) {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.close_find(),
            KeyCode::Tab if self.find_with_replace => {
                self.focus = if self.focus == FocusPane::FindInput {
                    FocusPane::ReplaceInput
                } else {
                    FocusPane::FindInput
                };
            }
            KeyCode::Enter => {
                if self.focus == FocusPane::FindInput {
                    if let Some(ed) = self.active_editor_mut() {
                        ed.find_step(shift);
                    }
                    self.ensure_active_cursor_visible();
                } else {
                    let q = self.find_query.clone();
                    let r = self.replace_query.clone();
                    if let Some(ed) = self.active_editor_mut() {
                        if ctrl {
                            let n = ed.replace_all(&q, &r);
                            self.notice = Some(format!("Replaced {n} occurrences"));
                        } else {
                            ed.replace_current(&q, &r);
                        }
                    }
                    self.ensure_active_cursor_visible();
                }
            }
            KeyCode::Backspace => {
                if self.focus == FocusPane::FindInput {
                    self.find_query.pop();
                    let q = self.find_query.clone();
                    if let Some(ed) = self.active_editor_mut() {
                        ed.update_find(&q);
                    }
                    self.ensure_active_cursor_visible();
                } else {
                    self.replace_query.pop();
                }
            }
            KeyCode::Char(c) if !ctrl => {
                if self.focus == FocusPane::FindInput {
                    self.find_query.push(c);
                    let q = self.find_query.clone();
                    if let Some(ed) = self.active_editor_mut() {
                        ed.update_find(&q);
                    }
                    self.ensure_active_cursor_visible();
                } else {
                    self.replace_query.push(c);
                }
            }
            _ => {}
        }
    }

    // ────────────────────────── Integrated Terminal ──────────────────────────

    pub fn toggle_terminal(&mut self) {
        if self.terminal_open {
            self.terminal_open = false;
            if self.focus == FocusPane::Terminal {
                self.focus = FocusPane::Editor;
            }
        } else {
            if self.terminal.is_none() {
                let cwd = self.workspace_dir().map(Path::to_path_buf);
                match TerminalSession::spawn(cwd.as_deref(), self.terminal_height.max(4), 80) {
                    Ok(term) => self.terminal = Some(term),
                    Err(e) => {
                        self.notice = Some(format!("Terminal error: {e}"));
                        return;
                    }
                }
            }
            self.terminal_open = true;
            self.focus = FocusPane::Terminal;
        }
    }

    /// Returns `true` if the key was consumed by the terminal pane.
    fn handle_terminal_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if key.code == KeyCode::F(4) || (ctrl && key.code == KeyCode::Char('`')) {
            self.toggle_terminal();
            return true;
        }
        if shift && key.code == KeyCode::PageUp {
            if let Some(t) = &mut self.terminal {
                t.scroll_by(10);
            }
            return true;
        }
        if shift && key.code == KeyCode::PageDown {
            if let Some(t) = &mut self.terminal {
                t.scroll_by(-10);
            }
            return true;
        }
        // Alt+Up jumps focus back to Editor without killing the terminal.
        if key.modifiers.contains(KeyModifiers::ALT) && key.code == KeyCode::Up {
            self.focus = FocusPane::Editor;
            return true;
        }

        let Some(term) = &mut self.terminal else {
            return false;
        };
        let bytes: Vec<u8> = match key.code {
            KeyCode::Enter => vec![b'\r'],
            KeyCode::Backspace => vec![0x7f],
            KeyCode::Tab => vec![b'\t'],
            KeyCode::Esc => vec![0x1b],
            KeyCode::Up => b"\x1b[A".to_vec(),
            KeyCode::Down => b"\x1b[B".to_vec(),
            KeyCode::Right => b"\x1b[C".to_vec(),
            KeyCode::Left => b"\x1b[D".to_vec(),
            KeyCode::Home => b"\x1b[H".to_vec(),
            KeyCode::End => b"\x1b[F".to_vec(),
            KeyCode::Delete => b"\x1b[3~".to_vec(),
            KeyCode::Char(c) if ctrl => {
                let lower = c.to_ascii_lowercase();
                if lower.is_ascii_lowercase() {
                    vec![(lower as u8) - b'a' + 1]
                } else {
                    Vec::new()
                }
            }
            KeyCode::Char(c) => {
                let mut buf = [0u8; 4];
                c.encode_utf8(&mut buf).as_bytes().to_vec()
            }
            _ => Vec::new(),
        };
        if !bytes.is_empty() {
            let _ = term.write_input(&bytes);
        }
        true
    }

    // ────────────────────────── Palette & Commands ──────────────────────────

    pub fn open_palette(&mut self, mode: PaletteMode) {
        self.palette_mode = mode;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.palette_files.clear();
        self.palette_symbols.clear();
        self.palette_problems.clear();

        match mode {
            PaletteMode::QuickOpen => {
                if let Some(tree) = &self.file_tree {
                    self.palette_files = tree
                        .search_files("", 20)
                        .into_iter()
                        .map(|(_, p)| p)
                        .collect();
                }
            }
            PaletteMode::GoToSymbol => {
                if let Some(ed) = self.active_editor() {
                    let text = ed.buffer.text();
                    self.palette_symbols = extract_symbols(&text, ed.language);
                }
            }
            PaletteMode::Problems => {
                let mut all = Vec::new();
                for client in self.lsp_clients.values() {
                    all.extend(client.all_diagnostics());
                }
                self.palette_problems = all;
            }
            _ => {}
        }
        self.focus = FocusPane::Palette;
    }

    fn close_palette(&mut self) {
        self.palette_query.clear();
        self.palette_files.clear();
        self.palette_files.shrink_to_fit();
        self.palette_symbols.clear();
        self.palette_symbols.shrink_to_fit();
        self.palette_problems.clear();
        self.palette_problems.shrink_to_fit();
        self.focus = FocusPane::Editor;
        memory::reclaim_memory();
    }

    pub fn filtered_palette_items(&self) -> Vec<(String, String)> {
        let q = self.palette_query.to_lowercase();
        match self.palette_mode {
            PaletteMode::Commands => COMMANDS
                .iter()
                .filter(|c| q.is_empty() || c.label.to_lowercase().contains(&q))
                .map(|c| (c.label.to_string(), c.shortcut.to_string()))
                .collect(),
            PaletteMode::QuickOpen => self
                .palette_files
                .iter()
                .map(|p| {
                    let rel = self
                        .file_tree
                        .as_ref()
                        .map(|t| t.relative_display(p))
                        .unwrap_or_else(|| p.display().to_string());
                    (rel, String::new())
                })
                .collect(),
            PaletteMode::GoToLine => vec![(
                format!("Jump to line: {}", self.palette_query),
                "Enter".to_string(),
            )],
            PaletteMode::SaveAs => vec![(
                format!("Save file as: {}", self.palette_query),
                "Enter".to_string(),
            )],
            PaletteMode::GoToSymbol => self
                .palette_symbols
                .iter()
                .filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q))
                .map(|s| (format!("{}  {}", s.kind, s.name), format!("Ln {}", s.line + 1)))
                .collect(),
            PaletteMode::Problems => self
                .palette_problems
                .iter()
                .filter(|(p, d)| {
                    q.is_empty()
                        || d.message.to_lowercase().contains(&q)
                        || p.to_string_lossy().to_lowercase().contains(&q)
                })
                .map(|(p, d)| {
                    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    (d.message.clone(), format!("{name}:{}", d.line + 1))
                })
                .collect(),
            PaletteMode::ThemePicker => Theme::all_builtin()
                .into_iter()
                .filter(|t| q.is_empty() || t.name.to_lowercase().contains(&q))
                .map(|t| (t.name, String::new()))
                .collect(),
        }
    }

    fn handle_palette_key(&mut self, key: KeyEvent) {
        let count = self.filtered_palette_items().len();
        match key.code {
            KeyCode::Esc => self.close_palette(),
            KeyCode::Up => {
                self.palette_selected = self.palette_selected.saturating_sub(1);
            }
            KeyCode::Down => {
                if count > 0 {
                    self.palette_selected = (self.palette_selected + 1).min(count - 1);
                }
            }
            KeyCode::Enter => self.confirm_palette(),
            KeyCode::Backspace => {
                self.palette_query.pop();
                self.palette_selected = 0;
                if self.palette_mode == PaletteMode::QuickOpen {
                    if let Some(tree) = &self.file_tree {
                        self.palette_files = tree
                            .search_files(&self.palette_query, 20)
                            .into_iter()
                            .map(|(_, p)| p)
                            .collect();
                    }
                }
            }
            KeyCode::Char(c) => {
                self.palette_query.push(c);
                self.palette_selected = 0;
                if self.palette_mode == PaletteMode::QuickOpen {
                    if let Some(tree) = &self.file_tree {
                        self.palette_files = tree
                            .search_files(&self.palette_query, 20)
                            .into_iter()
                            .map(|(_, p)| p)
                            .collect();
                    }
                }
            }
            _ => {}
        }
    }

    fn confirm_palette(&mut self) {
        let mode = self.palette_mode;
        let sel = self.palette_selected;
        let query = self.palette_query.clone();

        match mode {
            PaletteMode::Commands => {
                let q = query.to_lowercase();
                let cmd_id = COMMANDS
                    .iter()
                    .filter(|c| q.is_empty() || c.label.to_lowercase().contains(&q))
                    .nth(sel)
                    .map(|c| c.id);
                self.close_palette();
                if let Some(id) = cmd_id {
                    self.execute_command(id);
                }
            }
            PaletteMode::QuickOpen => {
                let path = self.palette_files.get(sel).cloned();
                self.close_palette();
                if let Some(p) = path {
                    self.open_or_focus_file(p);
                }
            }
            PaletteMode::GoToLine => {
                let line_num = query.trim().parse::<usize>().ok();
                self.close_palette();
                if let (Some(n), Some(ed)) = (line_num, self.active_editor_mut()) {
                    ed.goto_line_col(n.saturating_sub(1), 0);
                    self.ensure_active_cursor_visible();
                }
            }
            PaletteMode::SaveAs => {
                let raw = query.trim().to_string();
                self.close_palette();
                if !raw.is_empty() {
                    let path = PathBuf::from(&raw);
                    let target = if path.is_absolute() {
                        path
                    } else if let Some(root) = self.workspace_dir() {
                        root.join(path)
                    } else {
                        path
                    };
                    if let Some(ed) = self.active_editor_mut() {
                        match ed.save_as(target) {
                            Ok(()) => {
                                if let Some(tree) = &mut self.file_tree {
                                    tree.refresh();
                                }
                                self.refresh_active_decorations();
                            }
                            Err(e) => self.notice = Some(e),
                        }
                    }
                }
            }
            PaletteMode::GoToSymbol => {
                let q = query.to_lowercase();
                let target_line = self
                    .palette_symbols
                    .iter()
                    .filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q))
                    .nth(sel)
                    .map(|s| s.line);
                self.close_palette();
                if let (Some(line), Some(ed)) = (target_line, self.active_editor_mut()) {
                    ed.goto_line_col(line, 0);
                    self.ensure_active_cursor_visible();
                }
            }
            PaletteMode::Problems => {
                let q = query.to_lowercase();
                let target = self
                    .palette_problems
                    .iter()
                    .filter(|(p, d)| {
                        q.is_empty()
                            || d.message.to_lowercase().contains(&q)
                            || p.to_string_lossy().to_lowercase().contains(&q)
                    })
                    .nth(sel)
                    .map(|(p, d)| (p.clone(), d.line, d.start_col));
                self.close_palette();
                if let Some((path, line, col)) = target {
                    self.open_or_focus_file(path);
                    if let Some(ed) = self.active_editor_mut() {
                        ed.goto_line_col(line, col);
                    }
                    self.ensure_active_cursor_visible();
                }
            }
            PaletteMode::ThemePicker => {
                let q = query.to_lowercase();
                let chosen = Theme::all_builtin()
                    .into_iter()
                    .filter(|t| q.is_empty() || t.name.to_lowercase().contains(&q))
                    .nth(sel);
                self.close_palette();
                if let Some(theme) = chosen {
                    self.notice = Some(format!("Theme: {}", theme.name));
                    self.theme = theme;
                }
            }
        }
    }

    pub fn execute_command(&mut self, id: &str) {
        match id {
            "file.new" => self.open_new_untitled(),
            "file.save" => self.save_active_tab(),
            "file.saveAs" => self.open_palette(PaletteMode::SaveAs),
            "file.close" => self.request_close_tab(self.active_tab),
            "file.reopen" => {
                if let Some(path) = self.closed_tabs.pop() {
                    self.open_or_focus_file(path);
                }
            }
            "view.explorer" => self.toggle_sidebar(),
            "view.search" => {
                self.sidebar_open = true;
                self.sidebar_tab = SidebarTab::Search;
                self.focus = FocusPane::SearchInput;
            }
            "view.git" => {
                self.sidebar_open = true;
                self.sidebar_tab = SidebarTab::Git;
                self.refresh_git_status();
                self.focus = FocusPane::Sidebar;
            }
            "view.terminal" => self.toggle_terminal(),
            "view.theme" => self.open_palette(PaletteMode::ThemePicker),
            "edit.find" => self.open_find(false),
            "edit.replace" => self.open_find(true),
            "go.file" => self.open_palette(PaletteMode::QuickOpen),
            "go.line" => self.open_palette(PaletteMode::GoToLine),
            "go.symbol" => self.open_palette(PaletteMode::GoToSymbol),
            "go.problems" => self.open_palette(PaletteMode::Problems),
            "lsp.definition" => self.lsp_goto_definition(),
            "lsp.hover" => self.lsp_hover(),
            "git.refresh" => {
                self.refresh_git_status();
                self.notice = Some("Git status refreshed".to_string());
            }
            "git.stageAll" => {
                if let Some(repo) = &self.git_repo {
                    match repo.stage_all() {
                        Ok(()) => {
                            self.refresh_git_status();
                            self.notice = Some("Staged all changes".to_string());
                        }
                        Err(e) => self.notice = Some(format!("Stage all failed: {e}")),
                    }
                }
            }
            "app.quit" => self.request_quit(),
            _ => {}
        }
    }

    // ────────────────────────── Tabs & Confirmation ──────────────────────────

    fn toggle_sidebar(&mut self) {
        if self.sidebar_open && self.focus == FocusPane::Sidebar {
            self.sidebar_open = false;
            self.focus = FocusPane::Editor;
        } else {
            self.sidebar_open = true;
            self.focus = FocusPane::Sidebar;
        }
    }

    pub fn open_or_focus_file(&mut self, path: PathBuf) {
        self.diff_view = None;
        if let Some(idx) = self
            .tabs
            .iter()
            .position(|e| e.file_path().is_some_and(|p| p == path))
        {
            self.switch_tab(idx);
            return;
        }
        self.release_inactive_tab(self.active_tab);
        self.tabs.push(TuiEditor::open(Some(path)));
        self.active_tab = self.tabs.len() - 1;
        self.refresh_active_decorations();
    }

    pub fn open_new_untitled(&mut self) {
        self.diff_view = None;
        self.release_inactive_tab(self.active_tab);
        self.tabs.push(TuiEditor::open(None));
        self.active_tab = self.tabs.len() - 1;
    }

    pub fn switch_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        if idx != self.active_tab {
            self.release_inactive_tab(self.active_tab);
            self.active_tab = idx;
            self.refresh_active_decorations();
        }
    }

    fn release_inactive_tab(&mut self, idx: usize) {
        let clear_find = !self.find_open;
        if let Some(ed) = self.tabs.get_mut(idx) {
            ed.release_inactive_caches(clear_find);
        }
    }

    fn save_active_tab(&mut self) {
        let res = self.active_editor_mut().map(TuiEditor::save);
        match res {
            Some(Ok(path)) => {
                if let Some(ed) = self.active_editor() {
                    let lang_id = ed.language.lsp_id();
                    let server_key = server_key_for_language(lang_id);
                    if let Some(client) = self.lsp_clients.get(server_key) {
                        if ed.buffer.len() <= MAX_LSP_SYNC_BYTES {
                            client.did_change(&path, &ed.buffer.text());
                        }
                        client.did_save(&path);
                    }
                    self.notice = ed.status_message.clone();
                }
                self.refresh_git_status();
                self.refresh_active_decorations();
            }
            Some(Err(err)) => {
                if err.starts_with("No file path") {
                    self.open_palette(PaletteMode::SaveAs);
                } else {
                    self.notice = Some(err);
                }
            }
            None => {}
        }
    }

    fn request_close_tab(&mut self, idx: usize) {
        let Some(ed) = self.tabs.get(idx) else {
            return;
        };
        if ed.is_dirty() {
            self.confirm_action = Some(ConfirmAction::CloseTab(idx));
            self.focus = FocusPane::ConfirmClose;
        } else {
            self.force_close_tab(idx);
        }
    }

    fn request_quit(&mut self) {
        if self.tabs.iter().any(TuiEditor::is_dirty) {
            self.confirm_action = Some(ConfirmAction::Quit);
            self.focus = FocusPane::ConfirmClose;
        } else {
            self.should_quit = true;
        }
    }

    fn handle_confirm_key(&mut self, key: KeyEvent) {
        let Some(action) = self.confirm_action.clone() else {
            self.focus = FocusPane::Editor;
            return;
        };
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.confirm_action = None;
                self.focus = FocusPane::Editor;
                match action {
                    ConfirmAction::CloseTab(idx) => {
                        if let Some(ed) = self.tabs.get_mut(idx) {
                            let _ = ed.save();
                        }
                        self.force_close_tab(idx);
                    }
                    ConfirmAction::Quit => {
                        for ed in &mut self.tabs {
                            if ed.is_dirty() {
                                let _ = ed.save();
                            }
                        }
                        self.should_quit = true;
                    }
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.confirm_action = None;
                self.focus = FocusPane::Editor;
                match action {
                    ConfirmAction::CloseTab(idx) => self.force_close_tab(idx),
                    ConfirmAction::Quit => self.should_quit = true,
                }
            }
            KeyCode::Esc | KeyCode::Char('c') | KeyCode::Char('C') => {
                self.confirm_action = None;
                self.focus = FocusPane::Editor;
            }
            _ => {}
        }
    }

    fn force_close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let closed = self.tabs.remove(idx);
        let path = closed.file_path.clone();
        let lang_id = closed.language.lsp_id();
        if let Some(p) = path.clone() {
            self.closed_tabs.push(p);
            if self.closed_tabs.len() > MAX_CLOSED_TABS {
                let excess = self.closed_tabs.len() - MAX_CLOSED_TABS;
                self.closed_tabs.drain(..excess);
            }
        }
        self.notify_lsp_tab_closed(path, lang_id);
        if self.tabs.is_empty() {
            self.tabs.push(TuiEditor::open(None));
            self.active_tab = 0;
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        self.refresh_active_decorations();
        memory::reclaim_memory();
    }

    // ────────────────────────── LSP & Decorations ──────────────────────────

    fn refresh_active_decorations(&mut self) {
        let Some(ed) = self.tabs.get(self.active_tab) else {
            return;
        };
        let path = ed.file_path.clone();
        let lang_id = ed.language.lsp_id();
        let len = ed.buffer.len();
        let text = if len <= MAX_LSP_SYNC_BYTES {
            Some(ed.buffer.text())
        } else {
            None
        };
        self.last_lsp_synced_version = ed.edit_version;

        if let (Some(p), Some(repo)) = (&path, &self.git_repo) {
            let markers = repo.gutter_markers(p);
            if let Some(ed_mut) = self.tabs.get_mut(self.active_tab) {
                ed_mut.git_markers = markers;
            }
        }

        // Lazy-start LSP for this language if available.
        let server_key = server_key_for_language(lang_id);
        if let (Some(p), Some(root)) = (&path, self.workspace_dir().map(Path::to_path_buf)) {
            if !server_key.is_empty() && !self.lsp_clients.contains_key(server_key) {
                for (bin, args) in server_candidates_for_language(lang_id, Some(&root)) {
                    if let Ok(client) = LspClient::start(&bin, args, &root) {
                        self.lsp_clients.insert(server_key.to_string(), client);
                        break;
                    }
                }
            }
            if let (Some(client), Some(content)) = (self.lsp_clients.get(server_key), text) {
                client.did_open(p, lang_id, &content);
                let diags = client.diagnostics_for(p);
                if let Some(ed_mut) = self.tabs.get_mut(self.active_tab) {
                    ed_mut.diagnostics = diags;
                }
            }
        }
    }

    fn notify_lsp_tab_closed(&mut self, path: Option<PathBuf>, lang_id: &str) {
        let server_key = server_key_for_language(lang_id);
        if server_key.is_empty() {
            return;
        }
        if let Some(p) = path {
            let still_open = self
                .tabs
                .iter()
                .any(|e| e.file_path().is_some_and(|ep| ep == p));
            if !still_open {
                if let Some(client) = self.lsp_clients.get(server_key) {
                    client.did_close(&p);
                }
            }
        }
        let any_using = self
            .tabs
            .iter()
            .any(|e| server_key_for_language(e.language.lsp_id()) == server_key);
        if !any_using {
            self.lsp_clients.remove(server_key);
        }
    }

    fn sync_active_lsp_changes(&mut self) -> bool {
        let Some(ed) = self.tabs.get(self.active_tab) else {
            return false;
        };
        if ed.edit_version == self.last_lsp_synced_version {
            return false;
        }
        self.last_lsp_synced_version = ed.edit_version;
        let Some(path) = ed.file_path.clone() else {
            return false;
        };
        let server_key = server_key_for_language(ed.language.lsp_id());
        if let Some(client) = self.lsp_clients.get(server_key) {
            if ed.buffer.len() <= MAX_LSP_SYNC_BYTES {
                client.did_change(&path, &ed.buffer.text());
            }
        }
        false
    }

    fn poll_lsp_diagnostics(&mut self) -> bool {
        let mut any_dirty = false;
        for client in self.lsp_clients.values() {
            if client.take_diagnostics_dirty() {
                any_dirty = true;
            }
        }
        if !any_dirty {
            return false;
        }
        if let Some(ed) = self.tabs.get(self.active_tab) {
            if let Some(path) = ed.file_path.clone() {
                let server_key = server_key_for_language(ed.language.lsp_id());
                if let Some(client) = self.lsp_clients.get(server_key) {
                    let diags = client.diagnostics_for(&path);
                    if let Some(ed_mut) = self.tabs.get_mut(self.active_tab) {
                        ed_mut.diagnostics = diags;
                    }
                }
            }
        }
        true
    }

    fn lsp_goto_definition(&mut self) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let Some(path) = ed.file_path.clone() else {
            return;
        };
        let (line, col) = ed.cursor_line_col();
        let server_key = server_key_for_language(ed.language.lsp_id());
        let loc = self
            .lsp_clients
            .get(server_key)
            .and_then(|c| c.definition(&path, line, col));
        if let Some(loc) = loc {
            self.open_or_focus_file(loc.path);
            if let Some(ed) = self.active_editor_mut() {
                ed.goto_line_col(loc.line, loc.col);
            }
            self.ensure_active_cursor_visible();
        } else {
            self.notice = Some("No definition found".to_string());
        }
    }

    fn lsp_hover(&mut self) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let Some(path) = ed.file_path.clone() else {
            return;
        };
        let (line, col) = ed.cursor_line_col();
        let server_key = server_key_for_language(ed.language.lsp_id());
        let info = self
            .lsp_clients
            .get(server_key)
            .and_then(|c| c.hover(&path, line, col));
        if let Some(text) = info {
            self.hover_popup = Some(text);
        } else {
            self.notice = Some("No hover info".to_string());
        }
    }

    pub fn diagnostic_totals(&self) -> (usize, usize) {
        let mut errors = 0;
        let mut warnings = 0;
        for client in self.lsp_clients.values() {
            let (e, w) = client.total_counts();
            errors += e;
            warnings += w;
        }
        (errors, warnings)
    }
}

fn contains(rect: Rect, col: u16, row: u16) -> bool {
    col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}
