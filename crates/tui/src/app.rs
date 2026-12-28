//! Core TUI application state and keyboard/mouse event dispatcher.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use commands::{CommandMeta, CommandRegistry, ContextMap};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use git::updater::{self, BuildInfo, UpdateCheckOutcome, UpdateInfo, UpdateStatus};
use git::{side_by_side_diff, DiffRow, GitEntry, GitRepo, GitStatus};
use keymap::{format_sequence, KeyChord, Keymap, KeymapResolver, Preset, ResolveOutcome};
use lsp_client::{server_candidates_for_language, server_key_for_language, Diagnostic, LspClient};
use ratatui::layout::Rect;
use syntax::{extract_symbols, DocumentSymbol};
use terminal::{
    MouseButtonCode, MouseEventKind as TermMouseKind, MouseModifiers as TermMouseModifiers,
    TerminalSession,
};
use text_core::Motion;
use theme::Theme;
use workspace::{
    classify_agent_status, AgentHarness, AgentManagerState, AgentSessionMeta, AgentStatus,
    FileTree, SearchMatch, Settings, WorkspaceWatcher,
};

use crate::editor::TuiEditor;
use crate::layout::{PanelPosition, TerminalPosition, TuiLayoutConfig, TuiLayoutPreset};
use crate::memory;
use crate::text_input::{TextInputOutcome, TextInputState};
use crate::session::{
    expand_user_path, resolve_startup_paths, resolve_startup_theme, tui_session_path,
    TuiSessionState,
};

const MAX_CLOSED_TABS: usize = 50;
const MAX_LSP_SYNC_BYTES: usize = 2 * 1024 * 1024;

fn split_quick_open_display(rel: &str) -> (String, String) {
    let trimmed = rel.trim_end_matches(['/', '\\']);
    match trimmed.rfind(['/', '\\']) {
        Some(idx) => (trimmed[idx + 1..].to_string(), trimmed[..idx].to_string()),
        None => (trimmed.to_string(), String::new()),
    }
}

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

pub fn normalized_terminal_selection(
    start: (u16, u16),
    end: (u16, u16),
) -> ((u16, u16), (u16, u16)) {
    if start <= end {
        (start, end)
    } else {
        (end, start)
    }
}

pub fn extract_terminal_selection(
    screen: &terminal::TermScreen,
    start: (u16, u16),
    end: (u16, u16),
) -> String {
    let ((r0, c0), (r1, c1)) = normalized_terminal_selection(start, end);
    let mut lines_out = Vec::new();
    for r in r0..=r1 {
        let Some(row_spans) = screen.rows.get(r as usize) else {
            break;
        };
        // Reconstruct sparse cell map for this row.
        let max_col = row_spans
            .iter()
            .map(|sp| sp.col.saturating_add(sp.cols))
            .max()
            .unwrap_or(0) as usize;
        let mut cells = vec![' '; max_col];
        for sp in row_spans {
            let mut c = sp.col as usize;
            for ch in sp.text.chars() {
                if c < cells.len() {
                    cells[c] = ch;
                }
                c += 1;
            }
        }
        let start_col = if r == r0 { c0 as usize } else { 0 };
        let end_col = if r == r1 {
            (c1 as usize).min(cells.len().saturating_sub(1))
        } else {
            cells.len().saturating_sub(1)
        };
        if cells.is_empty() || start_col > end_col || start_col >= cells.len() {
            lines_out.push(String::new());
        } else {
            let s: String = cells[start_col..=end_col].iter().collect();
            lines_out.push(s.trim_end().to_string());
        }
    }
    lines_out.join("\n")
}

fn scroll_for_revealed_row(current_scroll: usize, row_idx: usize, visible_rows: usize) -> usize {
    let vis = visible_rows.max(1);
    if row_idx >= current_scroll && row_idx < current_scroll.saturating_add(vis) {
        current_scroll
    } else {
        row_idx.saturating_sub(4)
    }
}

#[derive(Debug, Clone)]
pub enum GitDisplayRow {
    SectionHeader {
        title: String,
        staged: bool,
    },
    File {
        flat_idx: usize,
        staged: bool,
        entry: git::GitEntry,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Explorer,
    Search,
    Git,
    Agents,
}

/// Agents sidebar body rows: two quick-launch chip rows, the blocked jump row, then the
/// workspace list (`AGENTS_WS_FIRST_ROW`), an AGENTS header and the active workspace's agents.
pub const AGENTS_CHIP_ROWS: usize = 2;
/// Body row of the `[b] N blocked` jump indicator.
pub const AGENTS_BLOCKED_ROW: usize = 2;
/// First body row of the workspace list.
pub const AGENTS_WS_FIRST_ROW: usize = 4;
/// Workspace rows visible at once. A sliding window always contains the active workspace.
pub const AGENTS_WS_VISIBLE: usize = 4;
/// Clickable label of the new-workspace control in the WORKSPACES header.
pub const AGENTS_WS_NEW_LABEL: &str = "[w]+";
/// Visible agent rows assumed before the first render has measured the sidebar.
const AGENTS_FALLBACK_VISIBLE_ROWS: usize = 10;
/// Quick-launch chips in key order (`1`..`6`); three per row.
const AGENTS_LAUNCH_CHIPS: [(&str, AgentHarness); 6] = [
    ("[1]Pi", AgentHarness::Pi),
    ("[2]OpenCode", AgentHarness::OpenCode),
    ("[3]Agy", AgentHarness::Agy),
    ("[4]Claude", AgentHarness::Claude),
    ("[5]Codex", AgentHarness::Codex),
    ("[t]Term", AgentHarness::Shell),
];

/// Quick-launch chips as `(body row, start column, label, harness)`. Each row fits a
/// 28-column sidebar.
pub fn agents_quick_chips() -> Vec<(usize, usize, &'static str, AgentHarness)> {
    let mut chips = Vec::new();
    let mut col = 1usize;
    for (idx, (label, harness)) in AGENTS_LAUNCH_CHIPS.into_iter().enumerate() {
        if idx % 3 == 0 {
            col = 1;
        }
        chips.push((idx / 3, col, label, harness));
        col += label.chars().count() + 1;
    }
    chips
}

/// Label of the blocked jump indicator, or `None` when no agent needs attention.
pub fn agents_blocked_label(blocked: usize) -> Option<String> {
    (blocked > 0).then(|| format!("[b] {blocked} blocked"))
}

/// Glyph shown before an agent's name, colored by its status in the sidebar.
pub fn agent_status_icon(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Working => "●",
        AgentStatus::Blocked => "◆",
        AgentStatus::Idle => "○",
        AgentStatus::Done => "✓",
        AgentStatus::Failed => "✗",
    }
}

/// Rows the workspace list takes: one per workspace (at least one for the placeholder).
pub fn agents_workspace_rows(app: &TuiApp) -> usize {
    app.visible_agent_workspace_indices().len().max(1)
}

/// Text of the WORKSPACES header row. With more workspaces than fit, it also shows the
/// active position. `[w]+` is the clickable new-workspace control in both forms.
pub fn agents_ws_header(app: &TuiApp) -> String {
    let total = app.agent_manager.workspaces().len();
    if total <= AGENTS_WS_VISIBLE {
        return " WORKSPACES [w]+ [n]ame [W]x".to_string();
    }
    let active = app.agent_manager.active_workspace_id();
    let pos = app
        .agent_manager
        .workspaces()
        .iter()
        .position(|ws| Some(ws.id) == active)
        .map_or(0, |idx| idx + 1);
    format!(" WORKSPACES {pos}/{total} [w]+ [ ]")
}

/// Body row where the active workspace's agent list starts. Shared by rendering and
/// mouse/selection math so they can never drift apart.
pub fn agents_list_start_row(app: &TuiApp) -> usize {
    // Workspace rows, then the AGENTS header row.
    AGENTS_WS_FIRST_ROW + agents_workspace_rows(app) + 1
}

/// Agent index under a body row, or `None` when the row is above the list.
pub fn agents_row_to_index(app: &TuiApp, rel_idx: usize) -> Option<usize> {
    let start = agents_list_start_row(app);
    (rel_idx >= start).then(|| app.agents_scroll + (rel_idx - start))
}

/// What a click on the Agents sidebar body hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentsSidebarHit {
    Launch(AgentHarness),
    Blocked,
    /// Opens the folder picker for a new agent workspace (`[w]+`).
    NewWorkspace,
    /// Index into `AgentManagerState::workspaces()`.
    Workspace(usize),
    /// Index into `TuiApp::agent_list`.
    Agent(usize),
    None,
}

/// Resolves a body row and column (relative to the sidebar) to a sidebar control.
/// Rendering draws exactly these positions.
pub fn agents_sidebar_hit(app: &TuiApp, rel_row: usize, rel_col: usize) -> AgentsSidebarHit {
    if rel_row < AGENTS_CHIP_ROWS {
        return agents_quick_chips()
            .into_iter()
            .find_map(|(row, start, label, harness)| {
                (row == rel_row && rel_col >= start && rel_col < start + label.chars().count())
                    .then_some(AgentsSidebarHit::Launch(harness))
            })
            .unwrap_or(AgentsSidebarHit::None);
    }
    if rel_row == AGENTS_BLOCKED_ROW {
        let label = agents_blocked_label(app.agent_manager.counts().blocked);
        return match label {
            // The label is drawn with one leading space.
            Some(label) if rel_col >= 1 && rel_col < 1 + label.chars().count() => {
                AgentsSidebarHit::Blocked
            }
            _ => AgentsSidebarHit::None,
        };
    }
    if rel_row == AGENTS_WS_FIRST_ROW - 1 {
        let header = agents_ws_header(app);
        return match header.find(AGENTS_WS_NEW_LABEL) {
            Some(start)
                if rel_col >= start && rel_col < start + AGENTS_WS_NEW_LABEL.len() =>
            {
                AgentsSidebarHit::NewWorkspace
            }
            _ => AgentsSidebarHit::None,
        };
    }
    let ws_rows = agents_workspace_rows(app);
    if (AGENTS_WS_FIRST_ROW..AGENTS_WS_FIRST_ROW + ws_rows).contains(&rel_row) {
        // Rows map to the sliding window, so a click lands on that exact workspace index.
        let idx = rel_row - AGENTS_WS_FIRST_ROW;
        return match app.visible_agent_workspace_indices().get(idx) {
            Some(&ws_idx) => AgentsSidebarHit::Workspace(ws_idx),
            None => AgentsSidebarHit::None,
        };
    }
    match agents_row_to_index(app, rel_row) {
        Some(idx) if idx < app.agent_list().len() => AgentsSidebarHit::Agent(idx),
        _ => AgentsSidebarHit::None,
    }
}

/// Clickable item in the terminal header: the main `[Shell]` pane or one agent PTY.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalTabHit {
    Shell,
    Agent(u64),
    /// The `[+]` chip: opens a new Terminal in the active workspace.
    NewTerminal,
}

/// A laid-out terminal-header tab. `start` and `width` are columns from the pane's left
/// edge; `width` includes a trailing `│` separator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalTabItem {
    pub hit: TerminalTabHit,
    pub label: String,
    pub start: usize,
    pub width: usize,
    pub status: Option<AgentStatus>,
}

const TERMINAL_NEW_LABEL: &str = " [+] ";

/// Terminal-header tabs. With an active workspace: one tab per agent of that workspace only,
/// then the `[+]` chip that starts a new Terminal. Without one: `[Shell]` and the `[+]` chip.
/// Laid out in `avail_w` columns; the chip keeps its place at the end even when agent tabs
/// are dropped for width. The renderer and the click hit-test both use this list.
pub fn terminal_tab_items(app: &TuiApp, avail_w: usize) -> Vec<TerminalTabItem> {
    let mut candidates = Vec::new();
    if app.agent_manager.active_workspace_id().is_none() {
        candidates.push((TerminalTabHit::Shell, " [Shell] ".to_string(), None));
    }
    for agent in app.active_workspace_agents() {
        candidates.push((
            TerminalTabHit::Agent(agent.id),
            format!(
                " {} {} {} ",
                agent_status_icon(agent.status),
                agent.harness.short_badge(),
                agent.name
            ),
            Some(agent.status),
        ));
    }
    let chip_width = TERMINAL_NEW_LABEL.chars().count() + 1;
    let mut items = Vec::new();
    let mut used = 0usize;
    for (hit, label, status) in candidates {
        let width = label.chars().count() + 1;
        if used + width + chip_width > avail_w {
            break;
        }
        items.push(TerminalTabItem {
            hit,
            label,
            start: used,
            width,
            status,
        });
        used += width;
    }
    if used + chip_width <= avail_w {
        items.push(TerminalTabItem {
            hit: TerminalTabHit::NewTerminal,
            label: TERMINAL_NEW_LABEL.to_string(),
            start: used,
            width: chip_width,
            status: None,
        });
    }
    items
}

/// Terminal-header tab under a column relative to the pane's left edge.
pub fn terminal_tab_hit(app: &TuiApp, avail_w: usize, rel_col: usize) -> Option<TerminalTabHit> {
    terminal_tab_items(app, avail_w)
        .into_iter()
        .find(|item| rel_col >= item.start && rel_col < item.start + item.width)
        .map(|item| item.hit)
}

/// Directory name shown for an agent workspace (the full path when it has no file name).
fn agent_workspace_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.display().to_string())
}

/// Spawns the PTY for a harness: its program with arguments, or the user's shell.
fn spawn_agent_terminal(
    harness: AgentHarness,
    cwd: &Path,
    rows: u16,
    cols: u16,
) -> Result<TerminalSession, String> {
    match harness.program() {
        Some(program) => {
            TerminalSession::spawn_program(program, harness.args(), Some(cwd), rows, cols)
        }
        None => TerminalSession::spawn(Some(cwd), rows, cols),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteMode {
    Commands,
    QuickOpen,
    GoToLine,
    GoToSymbol,
    Problems,
    ThemePicker,
    LayoutPicker,
    LayoutConfig,
    SaveAs,
    OpenFolder,
    AddFolder,
    /// Folder picker that creates an agent workspace for the chosen folder.
    NewAgentWorkspace,
    GitMenu,
    GitBranches,
    FileHistory,
    SwitchTerminal,
    SwitchWorkspace,
}

#[derive(Debug, Clone)]
pub enum ExplorerPromptKind {
    NewFile { parent: PathBuf },
    NewFolder { parent: PathBuf },
    Rename { target: PathBuf },
    /// Inline rename of an agent workspace, shown in the Agents sidebar.
    RenameAgentWorkspace { workspace_id: u64 },
    /// Name prompt before a new agent starts; the agent is created on Enter.
    NameNewAgent {
        harness: AgentHarness,
        workspace_id: u64,
        cwd: PathBuf,
    },
    /// Inline rename of an agent, shown in the Agents sidebar.
    RenameAgent { agent_id: u64 },
}

#[derive(Debug, Clone)]
pub struct ExplorerPrompt {
    pub kind: ExplorerPromptKind,
    pub value: TextInputState,
}

#[derive(Debug, Clone)]
pub enum ConfirmAction {
    CloseTab(usize),
    Quit,
}

#[derive(Debug, Clone)]
pub struct DiffView {
    pub title: String,
    pub file_name: String,
    pub staged: bool,
    pub rows: Vec<DiffRow>,
    pub scroll: usize,
}

/// Maximum commits loaded into the Git Graph view.
const GIT_GRAPH_LIMIT: usize = 500;
/// Visible commit rows assumed before the first render has measured the graph area.
const GIT_GRAPH_FALLBACK_ROWS: usize = 10;

/// Central Git Graph view: commit list on top, changed files and diff below once loaded.
#[derive(Debug, Clone, Default)]
pub struct GitGraphView {
    pub repo_name: String,
    pub commits: Vec<git::GitGraphCommit>,
    /// Highlighted commit index into `commits`.
    pub selected: usize,
    /// First commit row shown in the list pane.
    pub scroll: usize,
    /// Commit whose changed files and diff are loaded (`None` until a commit is loaded).
    pub loaded_commit: Option<usize>,
    pub files: Vec<git::CommitFileChange>,
    pub selected_file: usize,
    pub diff_rows: Vec<DiffRow>,
    pub diff_scroll: usize,
    /// When true, Up/Down/PageUp/PageDown scroll the diff instead of moving the commit selection.
    pub focus_diff: bool,
}

/// Rectangles of the Git Graph panes inside the central area.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GitGraphPanes {
    pub header: Rect,
    pub list: Rect,
    pub files_bar: Rect,
    pub diff: Rect,
}

/// Splits the central area into header, commit list, files bar, and diff body.
/// The list gets the full body until a commit's files are loaded.
pub fn git_graph_panes(area: Rect, has_files: bool) -> GitGraphPanes {
    let mut panes = GitGraphPanes::default();
    if area.width == 0 || area.height == 0 {
        return panes;
    }
    let body_y = area.y.saturating_add(1);
    let body_h = area.height - 1;
    panes.header = Rect::new(area.x, area.y, area.width, 1);
    if !has_files || body_h < 6 {
        panes.list = Rect::new(area.x, body_y, area.width, body_h);
        return panes;
    }
    let list_h = ((body_h as u32 * 2 / 5) as u16).max(3);
    let diff_y = body_y.saturating_add(list_h).saturating_add(1);
    let diff_h = body_h - list_h - 1;
    panes.list = Rect::new(area.x, body_y, area.width, list_h);
    panes.files_bar = Rect::new(area.x, body_y.saturating_add(list_h), area.width, 1);
    panes.diff = Rect::new(area.x, diff_y, area.width, diff_h);
    panes
}

/// Scroll offset that keeps `selected` inside a window of `visible` rows.
pub fn clamp_scroll_to_selection(selected: usize, scroll: usize, visible: usize) -> usize {
    let visible = visible.max(1);
    if selected < scroll {
        selected
    } else if selected >= scroll.saturating_add(visible) {
        selected + 1 - visible
    } else {
        scroll
    }
}

/// First visible row for a stored scroll offset, never past the last full window.
pub fn git_graph_window_start(scroll: usize, total: usize, visible: usize) -> usize {
    scroll.min(total.saturating_sub(visible.max(1)))
}

fn offset_clamped(value: usize, delta: isize, max: usize) -> usize {
    (value as isize).saturating_add(delta).clamp(0, max as isize) as usize
}

/// Cached layout rectangles from the most recent render pass, used for mouse hit-testing.
#[derive(Debug, Clone, Copy, Default)]
pub struct LayoutRects {
    pub tab_bar: Rect,
    pub workspace_area: Rect,
    pub sidebar: Rect,
    pub git_sidebar: Rect,
    pub editor: Rect,
    pub terminal: Rect,
    pub left_resize: Rect,
    pub right_resize: Rect,
    pub terminal_resize: Rect,
    pub update_btn: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraggablePanel {
    Explorer,
    Git,
    Terminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseDrag {
    ResizeLeft,
    ResizeRight,
    ResizeTerminalBottom,
    ResizeTerminalRight,
    SelectEditor,
    ScrollEditor,
    SelectTerminal,
    MovePanel {
        panel: DraggablePanel,
        start_col: u16,
        start_row: u16,
        cur_col: u16,
        cur_row: u16,
        moved: bool,
    },
}

struct GitStatusResult {
    gen: u64,
    repo_idx: usize,
    status: GitStatus,
}

struct GitDiscoverResult {
    gen: u64,
    repos: Vec<GitRepo>,
}

enum LspAsyncEvent {
    Started {
        gen: u64,
        server_key: String,
        client: Option<Arc<LspClient>>,
    },
    Diagnostics {
        gen: u64,
        path: PathBuf,
        diagnostics: Vec<Diagnostic>,
    },
    Hover {
        gen: u64,
        path: PathBuf,
        info: Option<String>,
    },
    Definition {
        gen: u64,
        loc: Option<lsp_client::Location>,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct CommandEntry {
    pub id: &'static str,
    pub label: &'static str,
    pub shortcut: &'static str,
}

pub const COMMANDS: &[CommandEntry] = &[
    CommandEntry {
        id: "file.new",
        label: "File: New Untitled File",
        shortcut: "Ctrl+N",
    },
    CommandEntry {
        id: "file.save",
        label: "File: Save",
        shortcut: "Ctrl+S",
    },
    CommandEntry {
        id: "file.saveAs",
        label: "File: Save As...",
        shortcut: "",
    },
    CommandEntry {
        id: "file.close",
        label: "File: Close Tab",
        shortcut: "Ctrl+W",
    },
    CommandEntry {
        id: "file.reopen",
        label: "File: Reopen Closed Tab",
        shortcut: "",
    },
    CommandEntry {
        id: "workspace.openFolder",
        label: "File: Open Folder...",
        shortcut: "",
    },
    CommandEntry {
        id: "workspace.addFolder",
        label: "File: Add Folder to Workspace...",
        shortcut: "",
    },
    CommandEntry {
        id: "view.explorer",
        label: "View: Toggle Sidebar / Explorer",
        shortcut: "Ctrl+B",
    },
    CommandEntry {
        id: "view.focusExplorer",
        label: "View: Focus Explorer",
        shortcut: "Alt+E",
    },
    CommandEntry {
        id: "view.search",
        label: "View: Global Search",
        shortcut: "Alt+S",
    },
    CommandEntry {
        id: "view.git",
        label: "View: Source Control (Git)",
        shortcut: "Alt+G",
    },
    CommandEntry {
        id: "workbench.view.agents",
        label: "View: Show Agents",
        shortcut: "Alt+A",
    },
    CommandEntry {
        id: "view.cyclePane",
        label: "View: Focus Next Pane",
        shortcut: "F6",
    },
    CommandEntry {
        id: "view.terminal",
        label: "View: Toggle Integrated Terminal",
        shortcut: "F4",
    },
    CommandEntry {
        id: "workbench.action.terminal.switch",
        label: "Terminal: Switch Terminal or Agent",
        shortcut: "Ctrl+Shift+B",
    },
    CommandEntry {
        id: "workbench.action.workspace.switch",
        label: "Workspaces: Switch Workspace",
        shortcut: "Ctrl+Shift+W",
    },
    CommandEntry {
        id: "view.layoutPreset",
        label: "View: Select Layout Preset...",
        shortcut: "Alt+P",
    },
    CommandEntry {
        id: "view.layout",
        label: "View: Customize Layout...",
        shortcut: "Alt+L",
    },
    CommandEntry {
        id: "view.theme",
        label: "Preferences: Color Theme",
        shortcut: "Alt+T",
    },
    CommandEntry {
        id: "errorLens.toggle",
        label: "View: Toggle Error Lens",
        shortcut: "",
    },
    CommandEntry {
        id: "editor.action.toggleFormatOnSave",
        label: "Editor: Toggle Format on Save",
        shortcut: "",
    },
    CommandEntry {
        id: "editor.action.formatDocument",
        label: "Editor: Format Document",
        shortcut: "",
    },
    CommandEntry {
        id: "git.fileHistory",
        label: "Git: File History",
        shortcut: "",
    },
    CommandEntry {
        id: "git.openGraph",
        label: "Git: Open Graph",
        shortcut: "",
    },
    CommandEntry {
        id: "edit.find",
        label: "Edit: Find in File",
        shortcut: "Ctrl+F",
    },
    CommandEntry {
        id: "edit.replace",
        label: "Edit: Find and Replace",
        shortcut: "Ctrl+H",
    },
    CommandEntry {
        id: "edit.copy",
        label: "Edit: Copy",
        shortcut: "Ctrl+C",
    },
    CommandEntry {
        id: "edit.cut",
        label: "Edit: Cut",
        shortcut: "Ctrl+X",
    },
    CommandEntry {
        id: "edit.paste",
        label: "Edit: Paste",
        shortcut: "Ctrl+V",
    },
    CommandEntry {
        id: "edit.selectAll",
        label: "Edit: Select All",
        shortcut: "Ctrl+A",
    },
    CommandEntry {
        id: "edit.undo",
        label: "Edit: Undo",
        shortcut: "Ctrl+Z",
    },
    CommandEntry {
        id: "edit.redo",
        label: "Edit: Redo",
        shortcut: "Ctrl+Y",
    },
    CommandEntry {
        id: "editor.jumpSegmentUp",
        label: "Editor: Jump to Previous Code Segment",
        shortcut: "Ctrl+Up",
    },
    CommandEntry {
        id: "editor.jumpSegmentDown",
        label: "Editor: Jump to Next Code Segment",
        shortcut: "Ctrl+Down",
    },
    CommandEntry {
        id: "go.file",
        label: "Go to File (Quick Open)",
        shortcut: "Ctrl+P",
    },
    CommandEntry {
        id: "go.line",
        label: "Go to Line...",
        shortcut: "Ctrl+G",
    },
    CommandEntry {
        id: "go.symbol",
        label: "Go to Symbol in Editor",
        shortcut: "Alt+O",
    },
    CommandEntry {
        id: "go.problems",
        label: "View: Problems (Diagnostics)",
        shortcut: "",
    },
    CommandEntry {
        id: "lsp.definition",
        label: "LSP: Go to Definition",
        shortcut: "F12",
    },
    CommandEntry {
        id: "lsp.hover",
        label: "LSP: Show Hover Info",
        shortcut: "F2",
    },
    CommandEntry {
        id: "git.refresh",
        label: "Git: Refresh Status",
        shortcut: "",
    },
    CommandEntry {
        id: "git.stageAll",
        label: "Git: Stage All Changes",
        shortcut: "",
    },
    CommandEntry {
        id: "app.checkUpdates",
        label: "Help: Check for Updates",
        shortcut: "",
    },
    CommandEntry {
        id: "app.installUpdate",
        label: "Help: Update fastIde TUI Now",
        shortcut: "",
    },
    CommandEntry {
        id: "app.quit",
        label: "Quit FastIDE TUI",
        shortcut: "Ctrl+Q",
    },
];

pub struct TuiApp {
    pub should_quit: bool,
    pub dirty_ui: bool,
    pub theme: Theme,
    theme_before_preview: Option<Theme>,
    pub layout: TuiLayoutConfig,
    layout_before_preview: Option<(TuiLayoutConfig, bool, bool)>,
    pub focus: FocusPane,
    pub layout_rects: LayoutRects,
    pub mouse_drag: Option<MouseDrag>,

    // Tabs & editors
    pub tabs: Vec<TuiEditor>,
    pub active_tab: usize,
    pub tab_scroll: usize,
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
    pub search_query: TextInputState,
    pub search_results: Vec<SearchMatch>,
    pub search_selected: usize,

    // Git (non-blocking background refresh + multi-repo support)
    pub git_repos: Vec<GitRepo>,
    pub active_git_repo: usize,
    pub git_repo: Option<GitRepo>,
    pub git_status: GitStatus,
    pub git_loading: bool,
    pub git_selected: usize,
    pub git_scroll: usize,
    pub git_commit_msg: String,
    pub diff_view: Option<DiffView>,
    pub git_graph_view: Option<GitGraphView>,
    git_gen: u64,
    git_refresh_in_flight: bool,
    git_refresh_pending: bool,
    git_status_tx: Sender<GitStatusResult>,
    git_status_rx: Receiver<GitStatusResult>,
    git_discover_tx: Sender<GitDiscoverResult>,
    git_discover_rx: Receiver<GitDiscoverResult>,
    blame_tx: Sender<(u64, PathBuf, HashMap<usize, git::BlameLine>)>,
    blame_rx: Receiver<(u64, PathBuf, HashMap<usize, git::BlameLine>)>,
    gutter_seq: u64,
    gutter_tx: Sender<(
        u64,
        u64,
        u64,
        PathBuf,
        Option<git::GutterBaseline>,
        HashMap<usize, git::GutterMark>,
    )>,
    gutter_rx: Receiver<(
        u64,
        u64,
        u64,
        PathBuf,
        Option<git::GutterBaseline>,
        HashMap<usize, git::GutterMark>,
    )>,

    // In-file Find / Replace
    pub find_open: bool,
    pub find_with_replace: bool,
    pub find_query: TextInputState,
    pub replace_query: TextInputState,

    // Integrated terminal
    pub terminal_open: bool,
    pub terminal_maximized: bool,
    pub sidebar_maximized: bool,
    pub terminal_height: u16,
    pub terminal: Option<TerminalSession>,
    pub terminal_selection: Option<((u16, u16), (u16, u16))>,

    // Native multi-PTY agent sessions. `agent_terminals` owns one PTY per agent id;
    // `active_agent_terminal = None` shows the main shell in `terminal`.
    pub agent_manager: AgentManagerState,
    pub agent_terminals: HashMap<u64, TerminalSession>,
    pub active_agent_terminal: Option<u64>,
    /// Selected row inside the active workspace's agent list.
    pub agents_selected: usize,
    pub agents_scroll: usize,

    // Command palette & modals
    pub palette_mode: PaletteMode,
    palette_return_focus: Option<FocusPane>,
    pub palette_query: TextInputState,
    pub palette_selected: usize,
    pub palette_files: Vec<PathBuf>,
    pub palette_folders: Vec<PathBuf>,
    palette_folder_gen: u64,
    folder_search_tx: Sender<(u64, Vec<PathBuf>)>,
    folder_search_rx: Receiver<(u64, Vec<PathBuf>)>,
    format_tx: Sender<(u64, PathBuf, u64, bool, workspace::FormatOutcome)>,
    format_rx: Receiver<(u64, PathBuf, u64, bool, workspace::FormatOutcome)>,
    pub palette_symbols: Vec<DocumentSymbol>,
    pub palette_problems: Vec<(PathBuf, Diagnostic)>,
    pub palette_git_branches: Vec<String>,
    pub palette_file_history: Vec<git::CommitEntry>,
    pub confirm_action: Option<ConfirmAction>,
    pub settings: Settings,
    pub commands: CommandRegistry,
    pub keymap: Keymap,
    resolver: KeymapResolver,
    pub error_lens_enabled: bool,

    // LSP (non-blocking worker threads + negative cache)
    pub lsp_clients: HashMap<String, Arc<LspClient>>,
    pub lsp_attempted: HashSet<String>,
    pub last_lsp_synced_version: u64,
    lsp_gen: u64,
    lsp_tx: Sender<LspAsyncEvent>,
    lsp_rx: Receiver<LspAsyncEvent>,

    // Status bar notice / hover popup
    pub notice: Option<String>,
    pub hover_popup: Option<String>,

    // Self-update: background git checks and a deferred rebuild after quit
    pub update_status: UpdateStatus,
    pending_update_on_close: Option<UpdateInfo>,
    update_tx: Sender<(bool, Result<UpdateCheckOutcome, String>)>,
    update_rx: Receiver<(bool, Result<UpdateCheckOutcome, String>)>,
    update_check_in_flight: bool,
    initial_update_checked: bool,

    // Persisted session file path (injectable for isolated tests)
    session_path: Option<PathBuf>,
}

impl TuiApp {
    pub fn new(cli_paths: Vec<PathBuf>) -> Self {
        Self::new_with_session_path(cli_paths, tui_session_path())
    }

    pub fn new_with_session_path(cli_paths: Vec<PathBuf>, session_path: Option<PathBuf>) -> Self {
        let saved_session = session_path
            .as_deref()
            .and_then(TuiSessionState::load_from)
            .unwrap_or_default();

        let (root_dir, initial_files) = resolve_startup_paths(
            cli_paths,
            saved_session.workspace.as_deref(),
            std::env::current_dir().ok(),
        );
        let (settings, _settings_warning) = Settings::load(
            workspace::user_config_path("settings.json").as_deref(),
            root_dir.as_deref(),
        );
        let mut commands = CommandRegistry::with_builtins();
        for entry in COMMANDS {
            if !commands.contains(entry.id) {
                commands.register(CommandMeta::new(entry.id, "", entry.label));
            }
        }
        let mut keymap = Keymap::from_preset(Preset::platform_default());
        if let Some(cfg_path) = workspace::user_config_path("keybindings.json") {
            let _ = keymap.apply_file(&cfg_path);
        }
        let effective_theme = saved_session.color_theme.as_deref().or_else(|| {
            if settings.color_theme_configured {
                Some(settings.color_theme.as_str())
            } else {
                None
            }
        });
        let theme = resolve_startup_theme(effective_theme);
        let layout = saved_session.layout.clamped();

        // Agent workspaces, terminals, and agents persist across restarts. Restored
        // sessions are respawned below once the struct exists.
        let agent_manager = if saved_session.agent_state.is_empty() {
            AgentManagerState::new()
        } else {
            AgentManagerState::from_saved(&saved_session.agent_state)
        };

        let file_tree = root_dir.as_deref().and_then(|r| FileTree::open(r).ok());
        let watcher = root_dir
            .as_deref()
            .and_then(|r| WorkspaceWatcher::watch(r).ok());
        let git_repo = root_dir.as_deref().and_then(GitRepo::discover);
        let git_repos = git_repo.clone().into_iter().collect::<Vec<_>>();
        let (git_status_tx, git_status_rx) = mpsc::channel();
        let (git_discover_tx, git_discover_rx) = mpsc::channel();
        let (blame_tx, blame_rx) = mpsc::channel();
        let (gutter_tx, gutter_rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel();
        let (lsp_tx, lsp_rx) = mpsc::channel();
        let (folder_search_tx, folder_search_rx) = mpsc::channel();
        let (format_tx, format_rx) = mpsc::channel();

        let mut tabs: Vec<TuiEditor> = initial_files
            .into_iter()
            .map(|p| TuiEditor::open(Some(p)))
            .collect();
        if tabs.is_empty() {
            tabs.push(TuiEditor::open(None));
        }

        let sidebar_open = file_tree.is_some() && layout.has_any_sidebar();
        let sidebar_width = layout.left_width;
        let terminal_height = layout.terminal_height;

        let mut app = Self {
            should_quit: false,
            dirty_ui: true,
            theme,
            theme_before_preview: None,
            layout,
            layout_before_preview: None,
            focus: FocusPane::Editor,
            layout_rects: LayoutRects::default(),
            mouse_drag: None,
            tabs,
            active_tab: 0,
            tab_scroll: 0,
            closed_tabs: Vec::new(),
            clipboard: String::new(),
            sidebar_open,
            sidebar_tab: SidebarTab::Explorer,
            sidebar_width,
            file_tree,
            watcher,
            explorer_selected: 0,
            explorer_scroll: 0,
            explorer_prompt: None,
            search_query: TextInputState::new(),
            search_results: Vec::new(),
            search_selected: 0,
            git_repos,
            active_git_repo: 0,
            git_repo,
            git_status: GitStatus::default(),
            git_loading: false,
            git_selected: 0,
            git_scroll: 0,
            git_commit_msg: String::new(),
            diff_view: None,
            git_graph_view: None,
            git_gen: 1,
            git_refresh_in_flight: false,
            git_refresh_pending: false,
            git_status_tx,
            git_status_rx,
            git_discover_tx,
            git_discover_rx,
            blame_tx,
            blame_rx,
            gutter_seq: 0,
            gutter_tx,
            gutter_rx,
            find_open: false,
            find_with_replace: false,
            find_query: TextInputState::new(),
            replace_query: TextInputState::new(),
            terminal_open: false,
            terminal_maximized: false,
            sidebar_maximized: false,
            terminal_height,
            terminal: None,
            terminal_selection: None,
            agent_manager,
            agent_terminals: HashMap::new(),
            active_agent_terminal: None,
            agents_selected: 0,
            agents_scroll: 0,
            palette_mode: PaletteMode::Commands,
            palette_return_focus: None,
            palette_query: TextInputState::new(),
            palette_selected: 0,
            palette_files: Vec::new(),
            palette_folders: Vec::new(),
            palette_folder_gen: 0,
            folder_search_tx,
            folder_search_rx,
            format_tx,
            format_rx,
            palette_symbols: Vec::new(),
            palette_problems: Vec::new(),
            palette_git_branches: Vec::new(),
            palette_file_history: Vec::new(),
            confirm_action: None,
            error_lens_enabled: settings.error_lens_enabled,
            settings,
            commands,
            keymap,
            resolver: KeymapResolver::new(),
            lsp_clients: HashMap::new(),
            lsp_attempted: HashSet::new(),
            last_lsp_synced_version: 0,
            lsp_gen: 0,
            lsp_tx,
            lsp_rx,
            notice: None,
            hover_popup: None,
            update_status: UpdateStatus::Idle,
            pending_update_on_close: None,
            update_tx,
            update_rx,
            update_check_in_flight: false,
            initial_update_checked: false,
            session_path,
        };

        app.sync_agent_workspace();
        app.restore_agent_terminals();
        app.refresh_active_decorations();
        app.start_git_discovery(root_dir);
        app.request_git_status_refresh();
        app.save_session();
        app
    }

    pub fn save_session(&self) {
        let Some(path) = self.session_path.as_deref() else {
            return;
        };
        let state = TuiSessionState {
            workspace: self.workspace_dir().map(Path::to_path_buf),
            color_theme: Some(self.theme.name.clone()),
            layout: self.layout,
            agent_state: self.agent_manager.to_saved(),
        };
        state.save_to(path);
    }

    pub fn apply_layout_preset(&mut self, preset: TuiLayoutPreset) {
        self.layout.apply_preset(preset);
        self.sync_layout_state();
        self.save_session();
        self.notice = Some(format!("Layout: {}", preset.short_label()));
    }

    fn sync_layout_state(&mut self) {
        self.layout = self.layout.clamped();
        self.sidebar_width = self.layout.left_width;
        self.terminal_height = self.layout.terminal_height;
        if !self.layout.has_any_sidebar() {
            self.sidebar_open = false;
            if self.focus == FocusPane::Sidebar {
                self.focus = FocusPane::Editor;
            }
        } else {
            self.sidebar_open = self.file_tree.is_some();
        }
        if self.layout.terminal_position == TerminalPosition::Hidden {
            self.terminal_open = false;
            if self.focus == FocusPane::Terminal {
                self.focus = FocusPane::Editor;
            }
        }
    }

    fn cycle_theme(&mut self, delta: isize) {
        let themes = Theme::all_builtin();
        if themes.is_empty() {
            return;
        }
        let cur = themes
            .iter()
            .position(|t| t.name == self.theme.name)
            .unwrap_or(0);
        let len = themes.len() as isize;
        let next = ((cur as isize + delta).rem_euclid(len)) as usize;
        let chosen = themes[next].clone();
        self.notice = Some(format!("Theme: {}", chosen.name));
        self.theme = chosen;
        self.save_session();
    }

    pub fn open_workspace(&mut self, root: PathBuf) {
        if self.tabs.iter().any(TuiEditor::is_dirty) {
            self.notice =
                Some("Save or close unsaved files before opening another folder".to_string());
            return;
        }

        let root = root.canonicalize().unwrap_or(root);
        if !root.is_dir() {
            self.notice = Some(format!("Folder not found: {}", root.display()));
            return;
        }

        let tree = match FileTree::open(&root) {
            Ok(tree) => tree,
            Err(err) => {
                self.notice = Some(format!("Open folder failed: {err}"));
                return;
            }
        };

        self.tabs = vec![TuiEditor::open(None)];
        self.active_tab = 0;
        self.closed_tabs.clear();
        self.file_tree = Some(tree);
        self.watcher = WorkspaceWatcher::watch(&root).ok();
        self.explorer_selected = 0;
        self.explorer_scroll = 0;
        self.explorer_prompt = None;
        self.sidebar_open = true;
        self.search_query.clear();
        self.search_results.clear();
        self.search_selected = 0;
        self.git_gen = self.git_gen.wrapping_add(1);
        self.git_refresh_in_flight = false;
        self.git_refresh_pending = false;
        self.git_repo = GitRepo::discover(&root);
        self.git_repos = self.git_repo.clone().into_iter().collect();
        self.active_git_repo = 0;
        self.git_status = GitStatus::default();
        self.git_loading = false;
        self.git_selected = 0;
        self.git_scroll = 0;
        self.git_commit_msg.clear();
        self.diff_view = None;
        self.git_graph_view = None;
        self.find_open = false;
        self.find_query.clear();
        self.replace_query.clear();
        self.terminal = None;
        self.terminal_open = false;
        self.lsp_clients.clear();
        self.lsp_attempted.clear();
        self.lsp_gen = self.lsp_gen.wrapping_add(1);
        self.last_lsp_synced_version = 0;
        let (reloaded_settings, _) = Settings::load(
            workspace::user_config_path("settings.json").as_deref(),
            Some(&root),
        );
        self.error_lens_enabled = reloaded_settings.error_lens_enabled;
        self.settings = reloaded_settings;
        self.hover_popup = None;
        self.focus = FocusPane::Editor;
        self.sync_agent_workspace();
        self.refresh_active_decorations();
        self.start_git_discovery(Some(root.clone()));
        self.request_git_status_refresh();
        self.save_session();
        self.notice = Some(format!("Opened folder: {}", root.display()));
        memory::reclaim_memory();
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

        // Drain async Git repo discovery results without blocking UI.
        while let Ok(res) = self.git_discover_rx.try_recv() {
            if res.gen == self.git_gen && !res.repos.is_empty() {
                let current_root = self.git_repo.as_ref().map(|r| r.root().to_path_buf());
                self.git_repos = res.repos;
                self.active_git_repo = current_root
                    .as_deref()
                    .and_then(|cur| self.git_repos.iter().position(|r| r.root() == cur))
                    .unwrap_or(0);
                self.git_repo = self.git_repos.get(self.active_git_repo).cloned();
                self.refresh_active_git_gutter();
                self.request_git_status_refresh();
                changed = true;
            }
        }

        // Drain async LSP results (server start, diagnostics, hover, definition).
        while let Ok(ev) = self.lsp_rx.try_recv() {
            match ev {
                LspAsyncEvent::Started {
                    gen,
                    server_key,
                    client,
                } => {
                    if gen == self.lsp_gen {
                        if let Some(client) = client {
                            self.lsp_clients.insert(server_key, client);
                            changed = true;
                        }
                    }
                }
                LspAsyncEvent::Diagnostics {
                    gen,
                    path,
                    diagnostics,
                } => {
                    if gen == self.lsp_gen {
                        for ed in &mut self.tabs {
                            if ed.file_path.as_ref() == Some(&path) {
                                ed.diagnostics = diagnostics.clone();
                                changed = true;
                            }
                        }
                    }
                }
                LspAsyncEvent::Hover { gen, path, info } => {
                    if gen == self.lsp_gen {
                        let active_matches = self
                            .active_editor()
                            .and_then(|e| e.file_path.as_ref())
                            == Some(&path);
                        if active_matches {
                            if let Some(text) = info {
                                self.hover_popup = Some(text);
                            } else {
                                self.notice = Some("No hover info".to_string());
                            }
                            changed = true;
                        }
                    }
                }
                LspAsyncEvent::Definition { gen, loc } => {
                    if gen == self.lsp_gen {
                        if let Some(loc) = loc {
                            self.open_or_focus_file(loc.path);
                            if let Some(ed) = self.active_editor_mut() {
                                ed.goto_line_col(loc.line, loc.col);
                            }
                            self.ensure_active_cursor_visible();
                        } else {
                            self.notice = Some("No definition found".to_string());
                        }
                        changed = true;
                    }
                }
            }
        }

        // Drain async formatting results (Format on Save / Format Document).
        while let Ok((gen, path, expected_version, save_after, outcome)) =
            self.format_rx.try_recv()
        {
            if gen != self.git_gen {
                continue;
            }
            let Some(ed) = self
                .tabs
                .iter_mut()
                .find(|e| e.file_path.as_ref() == Some(&path))
            else {
                continue;
            };
            if ed.edit_version != expected_version {
                continue;
            }
            match outcome {
                workspace::FormatOutcome::Formatted {
                    text: formatted,
                    formatter,
                } => {
                    if ed.replace_document_text(&formatted, save_after) {
                        self.notice = Some(format!("Formatted with {formatter}"));
                        changed = true;
                    }
                }
                workspace::FormatOutcome::Unchanged { formatter } => {
                    if !save_after {
                        self.notice = Some(format!("Already formatted ({formatter})"));
                        changed = true;
                    }
                }
                workspace::FormatOutcome::SyntaxError(err) => {
                    self.notice = Some(format!("Format skipped (syntax): {err}"));
                    changed = true;
                }
                workspace::FormatOutcome::ToolError(err) => {
                    self.notice = Some(format!("Format error: {err}"));
                    changed = true;
                }
                workspace::FormatOutcome::NoFormatter => {}
            }
        }

        // Drain async folder-search results for OpenFolder / AddFolder palettes.
        while let Ok((gen, dirs)) = self.folder_search_rx.try_recv() {
            if gen == self.palette_folder_gen
                && self.focus == FocusPane::Palette
                && matches!(
                    self.palette_mode,
                    PaletteMode::OpenFolder
                        | PaletteMode::AddFolder
                        | PaletteMode::NewAgentWorkspace
                )
            {
                self.palette_folders = dirs;
                if self.palette_selected >= self.palette_folders.len() {
                    self.palette_selected = 0;
                }
                changed = true;
            }
        }

        // Drain async Git blame results without blocking UI.
        while let Ok((gen, blamed_path, blame)) = self.blame_rx.try_recv() {
            if gen == self.git_gen {
                for ed in &mut self.tabs {
                    if ed.file_path.as_ref() == Some(&blamed_path) {
                        ed.blame_lines = blame.clone();
                        changed = true;
                    }
                }
            }
        }

        // Drain async Git gutter baseline/marker results without blocking UI.
        while let Ok((gen, seq, edit_version, gutter_path, baseline, markers)) =
            self.gutter_rx.try_recv()
        {
            if gen == self.git_gen && seq == self.gutter_seq {
                for ed in &mut self.tabs {
                    if ed.file_path.as_ref() == Some(&gutter_path)
                        && ed.edit_version == edit_version
                    {
                        ed.git_baseline = baseline.clone();
                        ed.git_markers = markers.clone();
                        changed = true;
                    }
                }
            }
        }

        // Drain async Git status results without blocking UI.
        let mut git_status_changed = false;
        while let Ok(res) = self.git_status_rx.try_recv() {
            if res.gen == self.git_gen {
                self.git_refresh_in_flight = false;
                if res.repo_idx == self.active_git_repo {
                    let status_changed = self.git_status != res.status || self.git_loading;
                    if status_changed {
                        self.git_status = res.status;
                        self.git_loading = false;
                        let total = self.git_status.staged.len() + self.git_status.unstaged.len();
                        if total == 0 {
                            self.git_selected = 0;
                            self.git_scroll = 0;
                        } else {
                            self.git_selected = self.git_selected.min(total - 1);
                            self.ensure_git_selected_visible();
                        }
                        git_status_changed = true;
                        changed = true;
                    }
                }
            }
        }
        if git_status_changed {
            self.refresh_active_git_gutter();
        }
        if self.git_refresh_pending && !self.git_refresh_in_flight {
            self.git_refresh_pending = false;
            self.request_git_status_refresh();
        }

        // Drain async self-update check results without blocking UI.
        while let Ok((manual, result)) = self.update_rx.try_recv() {
            self.update_check_in_flight = false;
            self.apply_update_result(manual, result);
            changed = true;
        }

        // Silent update checks: once ~3s after startup, then every ~30 min.
        if !self.initial_update_checked && tick_count >= 100 {
            self.initial_update_checked = true;
            self.check_for_updates(false);
        } else if tick_count > 0 && tick_count.is_multiple_of(60_000) {
            self.check_for_updates(false);
        }

        // Reap an exited main shell. Agent PTYs stay so their final output and Done/Failed
        // status remain visible until closed.
        if let Some(term) = &self.terminal {
            if !term.is_alive() {
                self.terminal = None;
                self.terminal_open = false;
                if self.focus == FocusPane::Terminal && self.active_agent_terminal.is_none() {
                    self.focus = FocusPane::Editor;
                }
                memory::reclaim_memory();
                changed = true;
            }
        }
        // Repaint smoothly while the visible PTY produces output.
        if self.terminal_open && self.active_terminal().is_some_and(|term| term.take_dirty()) {
            changed = true;
        }

        // Every ~300ms (10 ticks): agent statuses (in-memory only), LSP edits, diagnostics,
        // and fs watcher.
        if tick_count.is_multiple_of(10) {
            if self.refresh_agent_statuses() {
                changed = true;
            }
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

        // Every ~2s (66 ticks): poll Git status in background to catch `.git/`
        // operations (commit, add, checkout, stash) made in the terminal.
        if tick_count.is_multiple_of(66) && self.git_repo.is_some() {
            self.request_git_status_refresh();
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
        // Every PTY shares the pane size, so switching tabs never shows a stale grid.
        for term in self
            .terminal
            .iter_mut()
            .chain(self.agent_terminals.values_mut())
        {
            if term.size() != (rows, cols) {
                term.resize(rows, cols);
            }
        }
    }

    /// The PTY shown in the terminal pane: the active agent's session, else the main shell.
    pub fn active_terminal(&self) -> Option<&TerminalSession> {
        match self
            .active_agent_terminal
            .and_then(|id| self.agent_terminals.get(&id))
        {
            Some(term) => Some(term),
            None => self.terminal.as_ref(),
        }
    }

    /// Mutable form of [`TuiApp::active_terminal`].
    pub fn active_terminal_mut(&mut self) -> Option<&mut TerminalSession> {
        if let Some(id) = self.active_agent_terminal {
            if self.agent_terminals.contains_key(&id) {
                return self.agent_terminals.get_mut(&id);
            }
        }
        self.terminal.as_mut()
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        self.dirty_ui = true;
        self.hover_popup = None;

        // Modal overlays intercept first.
        let focus = self.focus;
        match focus {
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
            FocusPane::Terminal if self.handle_terminal_key(key) => {
                return;
            }
            _ => {}
        }

        // Resolve shared keymap bindings (including user `keybindings.json` and `when` clauses).
        if let Some(chord) = crossterm_key_to_chord(key) {
            let ctx = self.context_map();
            match self.resolver.resolve(&self.keymap, chord, &ctx) {
                ResolveOutcome::Matched(cmd_id) => {
                    if self.execute_command(&cmd_id) {
                        return;
                    }
                }
                ResolveOutcome::Pending(_) => return,
                ResolveOutcome::NoMatch => {}
            }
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
            (false, false, true, KeyCode::Char('e')) => {
                self.focus_explorer();
                return;
            }
            (false, false, true, KeyCode::Char('s')) => {
                self.sidebar_open = true;
                self.sidebar_tab = SidebarTab::Search;
                self.focus = FocusPane::SearchInput;
                return;
            }
            (false, false, true, KeyCode::Char('g')) => {
                self.focus_git_sidebar();
                return;
            }
            (false, false, true, KeyCode::Char('a')) => {
                self.focus_agents_sidebar();
                return;
            }
            (false, false, true, KeyCode::Char('m')) => {
                self.toggle_maximize_active_panel();
                return;
            }
            (false, false, false, KeyCode::F(6)) => {
                self.cycle_focus_pane();
                return;
            }
            (false, false, false, KeyCode::F(4)) | (true, false, false, KeyCode::Char('`')) => {
                self.toggle_terminal();
                return;
            }
            (false, false, true, KeyCode::Char('p')) => {
                self.open_palette(PaletteMode::LayoutPicker);
                return;
            }
            (false, false, true, KeyCode::Char('l')) => {
                self.open_palette(PaletteMode::LayoutConfig);
                return;
            }
            (false, false, true, KeyCode::Char('t')) => {
                self.open_palette(PaletteMode::ThemePicker);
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
                if self.git_graph_view.is_some() {
                    self.close_git_graph();
                } else if self.diff_view.is_some() {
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
            FocusPane::Editor => {
                let before_ver = self.active_editor().map(|e| e.edit_version);
                self.handle_editor_key(key);
                if self.active_editor().map(|e| e.edit_version) != before_ver {
                    self.recompute_active_live_git_markers();
                }
            }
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
        let col = mouse.column;
        let row = mouse.row;
        let rects = self.layout_rects;

        match mouse.kind {
            MouseEventKind::Moved => return,
            MouseEventKind::Drag(btn) => {
                let Some(drag) = self.mouse_drag else {
                    if self.forward_terminal_mouse(
                        TermMouseKind::Drag(map_mouse_button(btn)),
                        col,
                        row,
                        mouse.modifiers,
                    ) {
                        self.dirty_ui = true;
                    }
                    return;
                };
                if btn != MouseButton::Left {
                    return;
                }
                self.dirty_ui = true;
                match drag {
                    MouseDrag::ResizeLeft => {
                        let new_w = col.saturating_sub(rects.workspace_area.x);
                        self.layout.set_left_width(new_w);
                        self.sidebar_width = self.layout.left_width;
                    }
                    MouseDrag::ResizeRight => {
                        let ws_right = rects
                            .workspace_area
                            .x
                            .saturating_add(rects.workspace_area.width);
                        let new_w = ws_right.saturating_sub(col.saturating_add(1));
                        self.layout.set_right_width(new_w);
                    }
                    MouseDrag::ResizeTerminalBottom => {
                        let ws_bottom = rects
                            .workspace_area
                            .y
                            .saturating_add(rects.workspace_area.height);
                        let new_h = ws_bottom.saturating_sub(row.saturating_add(1));
                        if new_h >= rects.workspace_area.height.saturating_sub(2) {
                            self.terminal_maximized = true;
                        } else {
                            self.terminal_maximized = false;
                            self.layout.terminal_height = new_h.max(4);
                            self.terminal_height = self.layout.terminal_height;
                        }
                    }
                    MouseDrag::ResizeTerminalRight => {
                        let term_right = rects.terminal.x.saturating_add(rects.terminal.width);
                        let new_w = term_right.saturating_sub(col.saturating_add(1));
                        self.layout.set_terminal_width(new_w);
                    }
                    MouseDrag::SelectEditor => {
                        if self.diff_view.is_none() && rects.editor.height > 0 {
                            let gutter_w = self.editor_gutter_width();
                            let clamped_row = row.clamp(
                                rects.editor.y,
                                rects.editor.y + rects.editor.height.saturating_sub(1),
                            );
                            let rel_y = clamped_row.saturating_sub(rects.editor.y) as usize;
                            let rel_x = col.saturating_sub(rects.editor.x).saturating_sub(gutter_w)
                                as usize;
                            if let Some(ed) = self.active_editor_mut() {
                                let line = ed.scroll_y + rel_y;
                                let target_col = ed.scroll_x + rel_x;
                                ed.click_at(line, target_col, true);
                            }
                        }
                    }
                    MouseDrag::ScrollEditor => {
                        if rects.editor.height > 0 {
                            let rel_y = row.saturating_sub(rects.editor.y) as usize;
                            let vp_rows = rects.editor.height as usize;
                            if let Some(ed) = self.active_editor_mut() {
                                let total = ed.buffer.line_count();
                                let max_scroll = total.saturating_sub(vp_rows);
                                if max_scroll > 0 && vp_rows > 1 {
                                    ed.scroll_y =
                                        (rel_y.min(vp_rows - 1) * max_scroll) / (vp_rows - 1);
                                }
                            }
                        }
                    }
                    MouseDrag::SelectTerminal => {
                        if self.terminal_open && rects.terminal.height > 1 && rects.terminal.width > 0
                        {
                            let body_top = rects.terminal.y + 1;
                            let body_bottom =
                                rects.terminal.y + rects.terminal.height.saturating_sub(1);
                            let body_right =
                                rects.terminal.x + rects.terminal.width.saturating_sub(1);
                            let term_row = row.clamp(body_top, body_bottom) - body_top;
                            let term_col = col.clamp(rects.terminal.x, body_right) - rects.terminal.x;
                            if let Some((start, _)) = self.terminal_selection {
                                self.terminal_selection = Some((start, (term_row, term_col)));
                            }
                        }
                    }
                    MouseDrag::MovePanel {
                        panel,
                        start_col,
                        start_row,
                        mut moved,
                        ..
                    } => {
                        let dist = col.abs_diff(start_col) + row.abs_diff(start_row);
                        if dist >= 3 {
                            moved = true;
                        }
                        self.mouse_drag = Some(MouseDrag::MovePanel {
                            panel,
                            start_col,
                            start_row,
                            cur_col: col,
                            cur_row: row,
                            moved,
                        });
                    }
                }
                return;
            }
            MouseEventKind::Up(btn) => {
                let Some(drag) = (if btn == MouseButton::Left {
                    self.mouse_drag.take()
                } else {
                    None
                }) else {
                    if self.forward_terminal_mouse(
                        TermMouseKind::Up(map_mouse_button(btn)),
                        col,
                        row,
                        mouse.modifiers,
                    ) {
                        self.dirty_ui = true;
                    }
                    return;
                };
                self.dirty_ui = true;
                match drag {
                    MouseDrag::ResizeLeft
                    | MouseDrag::ResizeRight
                    | MouseDrag::ResizeTerminalBottom
                    | MouseDrag::ResizeTerminalRight
                    | MouseDrag::SelectEditor
                    | MouseDrag::ScrollEditor => {
                        if !matches!(drag, MouseDrag::SelectEditor | MouseDrag::ScrollEditor) {
                            self.save_session();
                        }
                    }
                    MouseDrag::SelectTerminal => {
                        if let Some((start, end)) = self.terminal_selection {
                            if start == end {
                                self.terminal_selection = None;
                            } else {
                                self.copy_terminal_selection();
                            }
                        }
                    }
                    MouseDrag::MovePanel {
                        panel,
                        cur_col,
                        moved,
                        ..
                    } => {
                        if !moved {
                            match panel {
                                DraggablePanel::Git => {
                                    if self.git_repos.len() > 1 {
                                        self.cycle_git_repo(1);
                                    } else {
                                        self.refresh_git_status();
                                    }
                                }
                                DraggablePanel::Explorer => {
                                    self.sidebar_tab = if rects.git_sidebar.width > 0 {
                                        match self.sidebar_tab {
                                            SidebarTab::Explorer => SidebarTab::Search,
                                            SidebarTab::Search => SidebarTab::Agents,
                                            _ => SidebarTab::Explorer,
                                        }
                                    } else {
                                        match self.sidebar_tab {
                                            SidebarTab::Explorer => SidebarTab::Search,
                                            SidebarTab::Search => SidebarTab::Git,
                                            SidebarTab::Git => SidebarTab::Agents,
                                            SidebarTab::Agents => SidebarTab::Explorer,
                                        }
                                    };
                                    self.on_sidebar_tab_shown();
                                }
                                DraggablePanel::Terminal => {
                                    self.focus = FocusPane::Terminal;
                                }
                            }
                        } else {
                            let ws = rects.workspace_area;
                            match panel {
                                DraggablePanel::Explorer => {
                                    let target = if cur_col < ws.x + ws.width / 2 {
                                        PanelPosition::Left
                                    } else {
                                        PanelPosition::Right
                                    };
                                    self.layout.set_explorer_position(target);
                                    self.sync_layout_state();
                                    self.save_session();
                                    self.notice =
                                        Some(format!("Moved Explorer to {}", target.label()));
                                }
                                DraggablePanel::Git => {
                                    let target = if cur_col < ws.x + ws.width / 2 {
                                        PanelPosition::Left
                                    } else {
                                        PanelPosition::Right
                                    };
                                    self.layout.set_git_position(target);
                                    self.sync_layout_state();
                                    self.save_session();
                                    self.notice = Some(format!("Moved Git to {}", target.label()));
                                }
                                DraggablePanel::Terminal => {
                                    let target = if cur_col >= ws.x + (ws.width * 2) / 3 {
                                        TerminalPosition::Right
                                    } else {
                                        TerminalPosition::Bottom
                                    };
                                    self.layout.set_terminal_position(target);
                                    self.sync_layout_state();
                                    self.save_session();
                                    self.notice =
                                        Some(format!("Moved Terminal to {}", target.label()));
                                }
                            }
                        }
                    }
                }
                return;
            }
            _ => {}
        }

        self.dirty_ui = true;

        match mouse.kind {
            MouseEventKind::Down(btn @ (MouseButton::Middle | MouseButton::Right)) => {
                if self.focus == FocusPane::Palette || self.focus == FocusPane::ConfirmClose {
                    return;
                }
                if btn == MouseButton::Right
                    && self.sidebar_open
                    && (contains(rects.git_sidebar, col, row)
                        || (contains(rects.sidebar, col, row)
                            && self.sidebar_tab == SidebarTab::Git))
                {
                    let git_rect = if contains(rects.git_sidebar, col, row) {
                        rects.git_sidebar
                    } else {
                        rects.sidebar
                    };
                    self.focus = FocusPane::Sidebar;
                    self.sidebar_tab = SidebarTab::Git;
                    let rel_row = row.saturating_sub(git_rect.y);
                    if rel_row >= 3 {
                        let idx = self.git_scroll + (rel_row as usize - 3);
                        let total = self.git_status.staged.len() + self.git_status.unstaged.len();
                        if idx < total {
                            self.git_selected = idx;
                            self.ensure_git_selected_visible();
                        }
                    }
                    self.open_palette(PaletteMode::GitMenu);
                    return;
                }
                if self.terminal_open && contains(rects.terminal, col, row) {
                    self.focus = FocusPane::Terminal;
                    self.forward_terminal_mouse(
                        TermMouseKind::Down(map_mouse_button(btn)),
                        col,
                        row,
                        mouse.modifiers,
                    );
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if self.focus == FocusPane::Palette || self.focus == FocusPane::ConfirmClose {
                    return;
                }
                // Check resize dividers first.
                if contains(rects.left_resize, col, row) {
                    self.mouse_drag = Some(MouseDrag::ResizeLeft);
                    return;
                }
                if contains(rects.right_resize, col, row) {
                    self.mouse_drag = Some(MouseDrag::ResizeRight);
                    return;
                }
                if contains(rects.terminal_resize, col, row) {
                    self.mouse_drag = Some(match self.layout.terminal_position {
                        TerminalPosition::Right => MouseDrag::ResizeTerminalRight,
                        _ => MouseDrag::ResizeTerminalBottom,
                    });
                    return;
                }

                if contains(rects.tab_bar, col, row) {
                    self.handle_tab_bar_click(col);
                } else if self.sidebar_open && contains(rects.git_sidebar, col, row) {
                    self.focus = FocusPane::Sidebar;
                    self.sidebar_tab = SidebarTab::Git;
                    let rel_row = row.saturating_sub(rects.git_sidebar.y);
                    if rel_row == 0 {
                        self.mouse_drag = Some(MouseDrag::MovePanel {
                            panel: DraggablePanel::Git,
                            start_col: col,
                            start_row: row,
                            cur_col: col,
                            cur_row: row,
                            moved: false,
                        });
                    } else {
                        self.handle_git_row_click(
                            rel_row.saturating_sub(1) as usize,
                            col,
                            rects.git_sidebar,
                        );
                    }
                } else if self.sidebar_open && contains(rects.sidebar, col, row) {
                    self.focus = FocusPane::Sidebar;
                    let rel_row = row.saturating_sub(rects.sidebar.y);
                    if rel_row == 0 {
                        self.mouse_drag = Some(MouseDrag::MovePanel {
                            panel: DraggablePanel::Explorer,
                            start_col: col,
                            start_row: row,
                            cur_col: col,
                            cur_row: row,
                            moved: false,
                        });
                    } else {
                        if rects.git_sidebar.width > 0 && self.sidebar_tab == SidebarTab::Git {
                            self.sidebar_tab = SidebarTab::Explorer;
                        }
                        self.handle_sidebar_row_click(
                            rel_row.saturating_sub(1) as usize,
                            col,
                            rects.sidebar,
                        );
                    }
                } else if self.terminal_open && contains(rects.terminal, col, row) {
                    self.focus = FocusPane::Terminal;
                    // Header tabs switch PTYs; the rest of the header drags the panel.
                    let tab_hit = (row == rects.terminal.y)
                        .then(|| {
                            let rel_col = (col - rects.terminal.x) as usize;
                            terminal_tab_hit(self, rects.terminal.width as usize, rel_col)
                        })
                        .flatten();
                    if let Some(hit) = tab_hit {
                        self.switch_terminal_tab(hit);
                    } else if row == rects.terminal.y {
                        self.mouse_drag = Some(MouseDrag::MovePanel {
                            panel: DraggablePanel::Terminal,
                            start_col: col,
                            start_row: row,
                            cur_col: col,
                            cur_row: row,
                            moved: false,
                        });
                    } else {
                        let force_select = mouse.modifiers.contains(KeyModifiers::SHIFT);
                        let handled_by_pty = !force_select
                            && self.forward_terminal_mouse(
                                TermMouseKind::Down(MouseButtonCode::Left),
                                col,
                                row,
                                mouse.modifiers,
                            );
                        if handled_by_pty {
                            self.terminal_selection = None;
                        } else {
                            let term_row = row - (rects.terminal.y + 1);
                            let term_col = col - rects.terminal.x;
                            self.terminal_selection =
                                Some(((term_row, term_col), (term_row, term_col)));
                            self.mouse_drag = Some(MouseDrag::SelectTerminal);
                        }
                    }
                } else if contains(rects.editor, col, row) {
                    self.focus = FocusPane::Editor;
                    if self.git_graph_view.is_some() {
                        self.handle_git_graph_click(col, row);
                    } else if self.diff_view.is_none() {
                        let gutter_w = self.editor_gutter_width();
                        let vp_rows = rects.editor.height as usize;
                        let total_lines = self
                            .active_editor()
                            .map(|e| e.buffer.line_count())
                            .unwrap_or(0);
                        let has_scrollbar = total_lines > vp_rows
                            && rects.editor.width > gutter_w.saturating_add(2);
                        let scrollbar_col = rects.editor.x + rects.editor.width.saturating_sub(1);
                        if has_scrollbar && col == scrollbar_col {
                            let rel_y = row.saturating_sub(rects.editor.y) as usize;
                            if let Some(ed) = self.active_editor_mut() {
                                let max_scroll = total_lines.saturating_sub(vp_rows);
                                if max_scroll > 0 && vp_rows > 1 {
                                    ed.scroll_y =
                                        (rel_y.min(vp_rows - 1) * max_scroll) / (vp_rows - 1);
                                }
                            }
                            self.mouse_drag = Some(MouseDrag::ScrollEditor);
                        } else {
                            let rel_y = row.saturating_sub(rects.editor.y) as usize;
                            let rel_x = col.saturating_sub(rects.editor.x).saturating_sub(gutter_w)
                                as usize;
                            let extend = mouse.modifiers.contains(KeyModifiers::SHIFT);
                            if let Some(ed) = self.active_editor_mut() {
                                let line = ed.scroll_y + rel_y;
                                let target_col = ed.scroll_x + rel_x;
                                ed.click_at(line, target_col, extend);
                            }
                            self.mouse_drag = Some(MouseDrag::SelectEditor);
                        }
                    }
                }
            }
            MouseEventKind::ScrollUp => {
                if self.sidebar_open && contains(rects.git_sidebar, col, row) {
                    self.git_scroll = self.git_scroll.saturating_sub(3);
                } else if self.sidebar_open && contains(rects.sidebar, col, row) {
                    match self.sidebar_tab {
                        SidebarTab::Git => self.git_scroll = self.git_scroll.saturating_sub(3),
                        SidebarTab::Agents => {
                            self.agents_scroll = self.agents_scroll.saturating_sub(3);
                        }
                        _ => self.explorer_scroll = self.explorer_scroll.saturating_sub(3),
                    }
                } else if self.terminal_open && contains(rects.terminal, col, row) {
                    if !self.forward_terminal_mouse(
                        TermMouseKind::Down(MouseButtonCode::WheelUp),
                        col,
                        row,
                        mouse.modifiers,
                    ) {
                        if let Some(term) = self.active_terminal_mut() {
                            term.scroll_by(3);
                        }
                    }
                } else if self.git_graph_view.is_some() {
                    self.scroll_git_graph(-3, col, row);
                } else if let Some(diff) = &mut self.diff_view {
                    diff.scroll = diff.scroll.saturating_sub(3);
                } else if let Some(ed) = self.active_editor_mut() {
                    ed.scroll_y = ed.scroll_y.saturating_sub(3);
                }
            }
            MouseEventKind::ScrollDown => {
                if self.sidebar_open && contains(rects.git_sidebar, col, row) {
                    let max_scroll = self
                        .git_status
                        .staged
                        .len()
                        .saturating_add(self.git_status.unstaged.len())
                        .saturating_sub(1);
                    self.git_scroll = (self.git_scroll + 3).min(max_scroll);
                } else if self.sidebar_open && contains(rects.sidebar, col, row) {
                    if self.sidebar_tab == SidebarTab::Git {
                        let max_scroll = self
                            .git_status
                            .staged
                            .len()
                            .saturating_add(self.git_status.unstaged.len())
                            .saturating_sub(1);
                        self.git_scroll = (self.git_scroll + 3).min(max_scroll);
                    } else if self.sidebar_tab == SidebarTab::Agents {
                        let max_scroll = self.agents_item_count().saturating_sub(1);
                        self.agents_scroll = (self.agents_scroll + 3).min(max_scroll);
                    } else {
                        self.explorer_scroll = self.explorer_scroll.saturating_add(3);
                    }
                } else if self.terminal_open && contains(rects.terminal, col, row) {
                    if !self.forward_terminal_mouse(
                        TermMouseKind::Down(MouseButtonCode::WheelDown),
                        col,
                        row,
                        mouse.modifiers,
                    ) {
                        if let Some(term) = self.active_terminal_mut() {
                            term.scroll_by(-3);
                        }
                    }
                } else if self.git_graph_view.is_some() {
                    self.scroll_git_graph(3, col, row);
                } else if let Some(diff) = &mut self.diff_view {
                    let max_scroll = diff.rows.len().saturating_sub(1);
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

    fn forward_terminal_mouse(
        &mut self,
        kind: TermMouseKind,
        col: u16,
        row: u16,
        modifiers: KeyModifiers,
    ) -> bool {
        let rects = self.layout_rects;
        if !self.terminal_open || !contains(rects.terminal, col, row) || row <= rects.terminal.y {
            return false;
        }
        let term_row = row - (rects.terminal.y + 1);
        let term_col = col - rects.terminal.x;
        let mods = TermMouseModifiers {
            shift: modifiers.contains(KeyModifiers::SHIFT),
            alt: modifiers.contains(KeyModifiers::ALT),
            ctrl: modifiers.contains(KeyModifiers::CONTROL),
        };
        if let Some(term) = self.active_terminal_mut() {
            if let Some(seq) = term.encode_mouse(kind, term_row, term_col, mods) {
                let _ = term.write_input(&seq);
                return true;
            }
        }
        false
    }

    fn handle_tab_bar_click(&mut self, col: u16) {
        let btn = self.layout_rects.update_btn;
        if btn.width > 0 && col >= btn.x && col < btn.x + btn.width {
            self.trigger_update();
            return;
        }

        let mut x = self.layout_rects.tab_bar.x;
        let start = self.tab_scroll.min(self.tabs.len().saturating_sub(1));
        if start > 0 {
            if col >= x && col < x + 2 {
                self.tab_scroll = start.saturating_sub(1);
                return;
            }
            x = x.saturating_add(2);
        }
        let max_x = self.layout_rects.tab_bar.x.saturating_add(self.layout_rects.tab_bar.width);
        for (i, tab) in self.tabs.iter().enumerate().skip(start) {
            let label = format!(
                " {}{} ",
                if tab.is_dirty() { "● " } else { "" },
                tab.title()
            );
            let w = label.chars().count() as u16 + 1;
            if x.saturating_add(w) > max_x.saturating_sub(2) && i > start {
                if col >= x {
                    self.tab_scroll = (start + 1).min(self.tabs.len().saturating_sub(1));
                }
                return;
            }
            if col >= x && col < x.saturating_add(w) {
                self.diff_view = None;
                self.git_graph_view = None;
                self.switch_tab(i);
                self.focus = FocusPane::Editor;
                return;
            }
            x = x.saturating_add(w);
        }
    }

    fn handle_sidebar_row_click(&mut self, rel_idx: usize, col: u16, rect: Rect) {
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
                self.handle_git_row_click(rel_idx, col, rect);
            }
            SidebarTab::Agents => self.handle_agents_row_click(rel_idx, col, rect),
        }
    }

    pub fn select_git_repo(&mut self, idx: usize) {
        if idx >= self.git_repos.len() || idx == self.active_git_repo {
            return;
        }
        self.git_graph_view = None;
        self.active_git_repo = idx;
        self.git_repo = self.git_repos.get(idx).cloned();
        self.git_status = GitStatus::default();
        self.git_selected = 0;
        self.git_scroll = 0;
        self.git_refresh_in_flight = false;
        self.git_refresh_pending = false;
        self.request_git_status_refresh();
        if let Some(repo) = &self.git_repo {
            let name = repo
                .root()
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("repo");
            self.notice = Some(format!("Git repo: {name}"));
        }
    }

    pub fn git_visible_repo_indices(&self) -> Vec<usize> {
        let total = self.git_repos.len();
        if total <= 1 {
            return Vec::new();
        }
        const MAX_VISIBLE_REPOS: usize = 4;
        if total <= MAX_VISIBLE_REPOS {
            return (0..total).collect();
        }
        let half = MAX_VISIBLE_REPOS / 2;
        let start = self
            .active_git_repo
            .saturating_sub(half)
            .min(total - MAX_VISIBLE_REPOS);
        (start..start + MAX_VISIBLE_REPOS).collect()
    }

    /// Row indices for the Git sidebar chrome:
    /// Returns `(toolbar_row, commit_row, list_start_row)`.
    pub fn git_chrome_layout(&self) -> (usize, usize, usize) {
        let multi = self.git_repos.len() > 1;
        if multi {
            // Row 0: REPOSITORIES header
            // Rows 1..=N: visible repo rows
            // Row 1+N: divider
            // Row 2+N: action toolbar
            // Row 3+N: commit input
            // Row 4+N: divider
            // Row 5+N: file list start
            let n = self.git_visible_repo_indices().len();
            let toolbar = 2 + n;
            let commit = 3 + n;
            let list_start = 5 + n;
            (toolbar, commit, list_start)
        } else {
            // Row 0: repo + branch header
            // Row 1: action toolbar
            // Row 2: commit input
            // Row 3: divider
            // Row 4: file list start
            (1, 2, 4)
        }
    }

    fn handle_git_row_click(&mut self, rel_idx: usize, col: u16, rect: Rect) {
        let multi = self.git_repos.len() > 1;
        let rel_col = col.saturating_sub(rect.x) as usize;
        let w = rect.width as usize;
        let (toolbar_row, commit_row, list_start) = self.git_chrome_layout();

        if multi {
            let visible_repos = self.git_visible_repo_indices();
            if rel_idx == 0 {
                if rel_col >= w.saturating_sub(5) {
                    self.open_palette(PaletteMode::GitMenu);
                }
                return;
            }
            if rel_idx >= 1 && rel_idx <= visible_repos.len() {
                let repo_idx = visible_repos[rel_idx - 1];
                if repo_idx == self.active_git_repo && rel_col >= w / 2 {
                    self.open_palette(PaletteMode::GitBranches);
                } else {
                    self.select_git_repo(repo_idx);
                }
                return;
            }
        } else if rel_idx == 0 {
            if rel_col >= w / 2 {
                self.open_palette(PaletteMode::GitBranches);
            } else {
                self.refresh_git_status();
            }
            return;
        }

        if rel_idx == toolbar_row {
            // Toolbar: ` [✓ Commit] [↓] [↑] [↻] [⋯]`
            if (1..=10).contains(&rel_col) {
                let msg = self.git_commit_msg.trim().to_string();
                if msg.is_empty() {
                    self.focus = FocusPane::GitCommitInput;
                } else if let Some(repo) = &self.git_repo {
                    match repo.commit(&msg, false) {
                        Ok(out) => {
                            self.git_commit_msg.clear();
                            self.notice = Some(format!("Committed: {out}"));
                            self.refresh_git_status();
                        }
                        Err(e) => self.notice = Some(format!("Commit failed: {e}")),
                    }
                }
            } else if (12..=14).contains(&rel_col) {
                self.execute_git_menu_action("repo.pull");
            } else if (16..=18).contains(&rel_col) {
                self.execute_git_menu_action("repo.push");
            } else if (20..=22).contains(&rel_col) {
                self.refresh_git_status();
                self.notice = Some("Git status refreshed".to_string());
            } else if rel_col >= 24 {
                self.open_palette(PaletteMode::GitMenu);
            }
            return;
        }

        if rel_idx == commit_row {
            self.focus = FocusPane::GitCommitInput;
            return;
        }

        if rel_idx >= list_start {
            let visual_idx = self.git_scroll + (rel_idx - list_start);
            let rows = self.git_display_rows();
            match rows.get(visual_idx) {
                Some(GitDisplayRow::SectionHeader { staged, .. }) => {
                    if rel_col >= w.saturating_sub(4) {
                        if *staged {
                            self.execute_git_menu_action("repo.unstage_all");
                        } else {
                            self.execute_git_menu_action("repo.stage_all");
                        }
                    }
                }
                Some(GitDisplayRow::File {
                    flat_idx,
                    staged,
                    entry,
                }) => {
                    self.git_selected = *flat_idx;
                    self.ensure_git_selected_visible();
                    if rel_col >= w.saturating_sub(3) {
                        // Clicking the status badge toggles stage/unstage directly.
                        let path = entry.path.clone();
                        let was_staged = *staged;
                        if let Some(repo) = &self.git_repo {
                            let res = if was_staged {
                                repo.unstage(&path)
                            } else {
                                repo.stage(&path)
                            };
                            match res {
                                Ok(()) => self.refresh_git_status(),
                                Err(e) => self.notice = Some(format!("Git error: {e}")),
                            }
                        }
                    } else {
                        self.open_selected_git_diff();
                    }
                }
                None => {}
            }
        }
    }

    pub fn handle_paste(&mut self, text: &str) {
        self.dirty_ui = true;
        match self.focus {
            // The Git Graph hides the editor, so pasted text must not reach it.
            FocusPane::Editor if self.git_graph_view.is_some() => {}
            FocusPane::Editor => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.insert_text(text);
                }
                self.ensure_active_cursor_visible();
                self.recompute_active_live_git_markers();
            }
            FocusPane::Terminal => {
                if let Some(term) = self.active_terminal_mut() {
                    let _ = term.write_input(text.as_bytes());
                }
            }
            FocusPane::Palette => {
                if self.palette_mode != PaletteMode::LayoutConfig {
                    if self.palette_query.insert_paste(&text) {
                        self.palette_selected = 0;
                        self.refresh_palette_after_query_change();
                    }
                }
            }
            FocusPane::SearchInput => {
                if self.search_query.insert_paste(&text) {
                    self.run_global_search();
                }
            }
            FocusPane::GitCommitInput => {
                self.git_commit_msg
                    .push_str(&text.replace(['\r', '\n'], " "));
            }
            FocusPane::FindInput => {
                if self.find_query.insert_paste(&text) {
                    let q = self.find_query.as_str().to_string();
                    if let Some(ed) = self.active_editor_mut() {
                        ed.update_find(&q);
                    }
                    self.ensure_active_cursor_visible();
                }
            }
            FocusPane::ReplaceInput => {
                self.replace_query.insert_paste(&text);
            }
            FocusPane::ExplorerPrompt => {
                if let Some(prompt) = &mut self.explorer_prompt {
                    prompt.value.insert_paste(&text);
                }
            }
            _ => {}
        }
    }

    // ────────────────────────── Editor Keys ──────────────────────────

    fn handle_editor_key(&mut self, key: KeyEvent) {
        if self.git_graph_view.is_some() {
            self.handle_git_graph_key(key);
            return;
        }
        if self.diff_view.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => self.close_diff(),
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(d) = &mut self.diff_view {
                        d.scroll = d.scroll.saturating_sub(1);
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(d) = &mut self.diff_view {
                        d.scroll = (d.scroll + 1).min(d.rows.len().saturating_sub(1));
                    }
                }
                KeyCode::PageUp => {
                    if let Some(d) = &mut self.diff_view {
                        d.scroll = d.scroll.saturating_sub(20);
                    }
                }
                KeyCode::PageDown => {
                    if let Some(d) = &mut self.diff_view {
                        d.scroll = (d.scroll + 20).min(d.rows.len().saturating_sub(1));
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
                    self.copy_active_selection();
                    return;
                }
                KeyCode::Char('x') => {
                    self.cut_active_selection();
                    return;
                }
                KeyCode::Char('v') => {
                    self.paste_into_active_editor();
                    return;
                }
                KeyCode::Up => {
                    self.jump_code_segment(false, shift);
                    return;
                }
                KeyCode::Down => {
                    self.jump_code_segment(true, shift);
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
                    SidebarTab::Git => SidebarTab::Agents,
                    SidebarTab::Agents => SidebarTab::Explorer,
                };
                self.on_sidebar_tab_shown();
                return;
            }
            _ => {}
        }

        match self.sidebar_tab {
            SidebarTab::Explorer => self.handle_explorer_key(key),
            SidebarTab::Search => self.handle_search_results_key(key),
            SidebarTab::Git => self.handle_git_sidebar_key(key),
            SidebarTab::Agents => self.handle_agents_sidebar_key(key),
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
                        value: TextInputState::new(),
                    });
                    self.focus = FocusPane::ExplorerPrompt;
                }
            }
            KeyCode::Char('A') => {
                if let Some(parent) = self.explorer_target_dir() {
                    self.explorer_prompt = Some(ExplorerPrompt {
                        kind: ExplorerPromptKind::NewFolder { parent },
                        value: TextInputState::new(),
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
                        value: TextInputState::from_text(name),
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
                    let name = prompt.value.as_str().trim().to_string();
                    match prompt.kind {
                        ExplorerPromptKind::RenameAgentWorkspace { workspace_id } => {
                            if !name.is_empty() {
                                self.rename_agent_workspace(workspace_id, &name);
                            }
                        }
                        ExplorerPromptKind::NameNewAgent {
                            harness,
                            workspace_id,
                            cwd,
                        } => {
                            // Sets the focus itself: the new terminal, or the sidebar on failure.
                            self.create_agent(harness, workspace_id, cwd, &name);
                            return;
                        }
                        ExplorerPromptKind::RenameAgent { agent_id } => {
                            self.rename_agent_from_prompt(agent_id, &name);
                        }
                        kind => {
                            if !name.is_empty() {
                                if let Some(tree) = &mut self.file_tree {
                                    let res = match kind {
                                        ExplorerPromptKind::NewFile { parent } => {
                                            tree.create_file(&parent, &name).map(|p| {
                                                self.open_or_focus_file(p);
                                                "Created file".to_string()
                                            })
                                        }
                                        ExplorerPromptKind::NewFolder { parent } => tree
                                            .create_dir(&parent, &name)
                                            .map(|_| "Created folder".to_string()),
                                        ExplorerPromptKind::Rename { target } => {
                                            tree.rename(&target, &name).map(|_| "Renamed".to_string())
                                        }
                                        ExplorerPromptKind::RenameAgentWorkspace { .. }
                                        | ExplorerPromptKind::NameNewAgent { .. }
                                        | ExplorerPromptKind::RenameAgent { .. } => {
                                            unreachable!("handled by the arms above")
                                        }
                                    };
                                    match res {
                                        Ok(msg) => self.notice = Some(msg),
                                        Err(e) => {
                                            self.notice = Some(format!("Explorer error: {e}"));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                self.focus = FocusPane::Sidebar;
            }
            _ => {
                let mut copied: Option<String> = None;
                let clip_in = if (key.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V')))
                    || (key.modifiers.contains(KeyModifiers::SHIFT) && key.code == KeyCode::Insert)
                {
                    self.paste_from_clipboard()
                } else {
                    String::new()
                };
                if let Some(p) = &mut self.explorer_prompt {
                    p.value
                        .handle_key(key, || clip_in, |s| copied = Some(s.to_string()));
                }
                if let Some(text) = copied {
                    self.copy_to_clipboard(&text);
                }
            }
        }
    }

    // ────────────────────────── Global Search ──────────────────────────

    fn handle_search_input_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.focus = FocusPane::Editor;
                return;
            }
            KeyCode::Enter | KeyCode::Down => {
                self.run_global_search();
                if !self.search_results.is_empty() {
                    self.focus = FocusPane::Sidebar;
                }
                return;
            }
            _ => {}
        }
        let mut copied: Option<String> = None;
        let clip_in = if (key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V')))
            || (key.modifiers.contains(KeyModifiers::SHIFT) && key.code == KeyCode::Insert)
        {
            self.paste_from_clipboard()
        } else {
            String::new()
        };
        let outcome = self
            .search_query
            .handle_key(key, || clip_in, |s| copied = Some(s.to_string()));
        if let Some(text) = copied {
            self.copy_to_clipboard(&text);
        }
        if outcome == TextInputOutcome::Changed {
            self.run_global_search();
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
                    self.search_selected =
                        (self.search_selected + 1).min(self.search_results.len() - 1);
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
        if self.search_query.as_str().trim().is_empty() {
            self.search_results.shrink_to_fit();
            return;
        }
        if let Some(tree) = &self.file_tree {
            self.search_results = tree.search_text(self.search_query.as_str(), 60);
        }
    }

    // ────────────────────────── Git Sidebar ──────────────────────────

    pub fn git_entries_flat(&self) -> Vec<(bool, &GitEntry)> {
        let mut out =
            Vec::with_capacity(self.git_status.staged.len() + self.git_status.unstaged.len());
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
            KeyCode::Esc => {
                self.focus = FocusPane::Editor;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.git_selected = self.git_selected.saturating_sub(1);
                self.ensure_git_selected_visible();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if total > 0 {
                    self.git_selected = (self.git_selected + 1).min(total - 1);
                    self.ensure_git_selected_visible();
                }
            }
            KeyCode::Char('[') | KeyCode::Left => {
                self.cycle_git_repo(-1);
            }
            KeyCode::Char(']') | KeyCode::Right => {
                self.cycle_git_repo(1);
            }
            KeyCode::Char(d @ '1'..='9') => {
                let idx = (d as u8 - b'1') as usize;
                self.select_git_repo(idx);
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
            KeyCode::Char('a') => {
                self.execute_git_menu_action("repo.stage_all");
            }
            KeyCode::Char('u') => {
                self.execute_git_menu_action("repo.unstage_all");
            }
            KeyCode::Char('d') => {
                self.execute_git_menu_action("file.discard");
            }
            KeyCode::Char('b') => {
                self.execute_git_menu_action("repo.branches");
            }
            KeyCode::Char('p') => {
                self.execute_git_menu_action("repo.pull");
            }
            KeyCode::Char('P') => {
                self.execute_git_menu_action("repo.push");
            }
            KeyCode::Char('c') => {
                self.focus = FocusPane::GitCommitInput;
            }
            KeyCode::Char('G') => {
                self.open_git_graph();
            }
            KeyCode::Char('m') => {
                self.open_palette(PaletteMode::GitMenu);
            }
            KeyCode::Char('r') => {
                self.refresh_git_status();
                self.notice = Some("Git status refreshed".to_string());
            }
            _ => {}
        }
    }

    fn handle_git_commit_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl {
            match key.code {
                KeyCode::Char('c') | KeyCode::Char('a') => {
                    if !self.git_commit_msg.is_empty() {
                        let msg = self.git_commit_msg.clone();
                        self.copy_to_clipboard(&msg);
                    }
                    return;
                }
                KeyCode::Char('x') => {
                    if !self.git_commit_msg.is_empty() {
                        let msg = std::mem::take(&mut self.git_commit_msg);
                        self.copy_to_clipboard(&msg);
                    }
                    return;
                }
                KeyCode::Char('v') => {
                    let pasted = sanitize_single_line(&self.paste_from_clipboard());
                    if !pasted.is_empty() {
                        self.git_commit_msg.push_str(&pasted);
                    }
                    return;
                }
                KeyCode::Char('u') => {
                    self.git_commit_msg.clear();
                    return;
                }
                _ => {}
            }
        }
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
                                self.notice =
                                    Some(out.lines().next().unwrap_or("Committed").to_string());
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
            KeyCode::Char(c) if !ctrl => {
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
            let rows = side_by_side_diff(&text);
            let file_name = entry.file_name().to_string();
            self.git_graph_view = None;
            self.diff_view = Some(DiffView {
                title: format!(
                    "{} ({})",
                    file_name,
                    if staged { "Index" } else { "Working Tree" }
                ),
                file_name,
                staged,
                rows,
                scroll: 0,
            });
            self.focus = FocusPane::Editor;
        }
    }

    pub fn close_diff(&mut self) {
        self.diff_view = None;
        memory::reclaim_memory();
    }

    /// Opens the Git Graph in the central area, replacing any open diff.
    pub fn open_git_graph(&mut self) {
        let Some(repo) = self.git_repo.as_ref() else {
            self.notice = Some("Git Graph: no Git repository in this workspace".to_string());
            return;
        };
        let repo_name = repo
            .root()
            .file_name()
            .and_then(|s| s.to_str())
            .map(ToString::to_string)
            .unwrap_or_else(|| repo.root().display().to_string());
        let commits = repo.graph_log(GIT_GRAPH_LIMIT);
        self.diff_view = None;
        self.sidebar_maximized = false;
        self.terminal_maximized = false;
        self.git_graph_view = Some(GitGraphView {
            repo_name,
            commits,
            ..GitGraphView::default()
        });
        self.focus = FocusPane::Editor;
    }

    pub fn close_git_graph(&mut self) {
        self.git_graph_view = None;
        memory::reclaim_memory();
    }

    /// Selects commit `idx` and loads its changed files plus the first file's diff.
    pub fn select_git_graph_commit(&mut self, idx: usize) {
        let Some(repo) = self.git_repo.as_ref() else {
            return;
        };
        let Some(view) = self.git_graph_view.as_mut() else {
            return;
        };
        let Some(hash) = view.commits.get(idx).map(|c| c.hash.clone()) else {
            return;
        };
        let files = repo.commit_files(&hash);
        view.diff_rows = files
            .first()
            .map(|file| repo.commit_file_diff(&hash, &file.path))
            .unwrap_or_default();
        view.files = files;
        view.selected = idx;
        view.selected_file = 0;
        view.diff_scroll = 0;
        view.loaded_commit = Some(idx);
        let has_files = !view.files.is_empty();
        let short = view.commits[idx].short_hash.clone();

        // Files add a bottom pane, which shrinks the list, so measure after loading.
        let visible = self.git_graph_list_rows(has_files);
        if let Some(view) = self.git_graph_view.as_mut() {
            view.scroll = clamp_scroll_to_selection(idx, view.scroll, visible);
        }
        if !has_files {
            self.notice = Some(format!("No changed files in {short}"));
        }
    }

    /// Shows the diff of changed file `idx` in the loaded commit.
    pub fn select_git_graph_file(&mut self, idx: usize) {
        let Some(repo) = self.git_repo.as_ref() else {
            return;
        };
        let Some(view) = self.git_graph_view.as_mut() else {
            return;
        };
        let Some(hash) = view
            .loaded_commit
            .and_then(|c| view.commits.get(c))
            .map(|c| c.hash.clone())
        else {
            return;
        };
        let Some(file_path) = view.files.get(idx).map(|f| f.path.clone()) else {
            return;
        };
        view.diff_rows = repo.commit_file_diff(&hash, &file_path);
        view.selected_file = idx;
        view.diff_scroll = 0;
    }

    /// Commit rows the list pane shows for the current layout (fallback before first render).
    fn git_graph_list_rows(&self, has_files: bool) -> usize {
        let rows = git_graph_panes(self.layout_rects.editor, has_files)
            .list
            .height as usize;
        if rows == 0 {
            GIT_GRAPH_FALLBACK_ROWS
        } else {
            rows
        }
    }

    fn handle_git_graph_key(&mut self, key: KeyEvent) {
        let page = match self.git_graph_view.as_ref() {
            Some(view) => self.git_graph_list_rows(!view.files.is_empty()) as isize,
            None => return,
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.close_git_graph(),
            KeyCode::Char('r' | 'R') if self.git_repos.len() > 1 => {
                let next = (self.active_git_repo + 1) % self.git_repos.len();
                self.select_git_repo(next);
                self.open_git_graph();
            }
            KeyCode::Tab => {
                if let Some(view) = &mut self.git_graph_view {
                    view.focus_diff = !view.focus_diff;
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.step_git_graph(-1),
            KeyCode::Down | KeyCode::Char('j') => self.step_git_graph(1),
            KeyCode::PageUp => self.step_git_graph(-page),
            KeyCode::PageDown => self.step_git_graph(page),
            KeyCode::Enter => {
                if let Some(idx) = self.git_graph_view.as_ref().map(|v| v.selected) {
                    self.select_git_graph_commit(idx);
                }
            }
            KeyCode::Char('[') | KeyCode::Left => self.cycle_git_graph_file(-1),
            KeyCode::Char(']') | KeyCode::Right => self.cycle_git_graph_file(1),
            _ => {}
        }
    }

    /// Moves the commit selection, or scrolls the diff when it has focus.
    fn step_git_graph(&mut self, delta: isize) {
        let Some(view) = self.git_graph_view.as_ref() else {
            return;
        };
        let visible = self.git_graph_list_rows(!view.files.is_empty());
        let Some(view) = self.git_graph_view.as_mut() else {
            return;
        };
        if view.focus_diff {
            let max = view.diff_rows.len().saturating_sub(1);
            view.diff_scroll = offset_clamped(view.diff_scroll, delta, max);
        } else if !view.commits.is_empty() {
            let max = view.commits.len() - 1;
            let next = offset_clamped(view.selected, delta, max);
            view.selected = next;
            view.scroll = clamp_scroll_to_selection(next, view.scroll, visible);
        }
    }

    fn cycle_git_graph_file(&mut self, delta: isize) {
        let Some(view) = self.git_graph_view.as_ref() else {
            return;
        };
        let count = view.files.len();
        if count == 0 {
            return;
        }
        let next = (view.selected_file as isize + delta).rem_euclid(count as isize) as usize;
        self.select_git_graph_file(next);
    }

    fn handle_git_graph_click(&mut self, col: u16, row: u16) {
        let Some(view) = self.git_graph_view.as_ref() else {
            return;
        };
        let panes = git_graph_panes(self.layout_rects.editor, !view.files.is_empty());
        if contains(panes.list, col, row) {
            let visible = panes.list.height as usize;
            let start = git_graph_window_start(view.scroll, view.commits.len(), visible);
            let idx = start + row.saturating_sub(panes.list.y) as usize;
            if idx < view.commits.len() {
                if let Some(view) = &mut self.git_graph_view {
                    view.focus_diff = false;
                }
                self.select_git_graph_commit(idx);
            }
        } else if contains(panes.diff, col, row) {
            if let Some(view) = &mut self.git_graph_view {
                view.focus_diff = true;
            }
        }
    }

    /// Wheel over the diff pane scrolls the diff; elsewhere it scrolls the commit list.
    fn scroll_git_graph(&mut self, delta: isize, col: u16, row: u16) {
        let Some(view) = self.git_graph_view.as_ref() else {
            return;
        };
        let has_files = !view.files.is_empty();
        let panes = git_graph_panes(self.layout_rects.editor, has_files);
        let visible = self.git_graph_list_rows(has_files);
        let next_diff = offset_clamped(
            view.diff_scroll,
            delta,
            view.diff_rows.len().saturating_sub(1),
        );
        let next_list = offset_clamped(
            git_graph_window_start(view.scroll, view.commits.len(), visible),
            delta,
            view.commits.len().saturating_sub(visible),
        );
        let Some(view) = self.git_graph_view.as_mut() else {
            return;
        };
        if contains(panes.diff, col, row) {
            view.diff_scroll = next_diff;
        } else {
            view.scroll = next_list;
        }
    }

    pub fn refresh_git_status(&mut self) {
        self.request_git_status_refresh();
    }

    fn start_git_discovery(&mut self, root_dir: Option<PathBuf>) {
        let Some(root) = root_dir else {
            return;
        };
        let tx = self.git_discover_tx.clone();
        let gen = self.git_gen;
        let _ = thread::Builder::new()
            .name("tui-git-discover".to_string())
            .spawn(move || {
                let repos = GitRepo::discover_all(&root);
                let _ = tx.send(GitDiscoverResult { gen, repos });
            });
    }

    pub fn request_git_status_refresh(&mut self) {
        let Some(repo) = self.git_repo.clone() else {
            self.git_loading = false;
            return;
        };
        if self.git_refresh_in_flight {
            self.git_refresh_pending = true;
            return;
        }
        self.git_refresh_in_flight = true;
        if self.git_status.branch.is_empty()
            && self.git_status.staged.is_empty()
            && self.git_status.unstaged.is_empty()
        {
            self.git_loading = true;
        }
        let tx = self.git_status_tx.clone();
        let gen = self.git_gen;
        let repo_idx = self.active_git_repo;
        let _ = thread::Builder::new()
            .name("tui-git-status".to_string())
            .spawn(move || {
                let status = repo.status();
                let _ = tx.send(GitStatusResult {
                    gen,
                    repo_idx,
                    status,
                });
            });
    }

    pub fn cycle_git_repo(&mut self, delta: isize) {
        if self.git_repos.len() <= 1 {
            return;
        }
        let len = self.git_repos.len() as isize;
        let next = ((self.active_git_repo as isize + delta).rem_euclid(len)) as usize;
        self.git_graph_view = None;
        self.active_git_repo = next;
        self.git_repo = self.git_repos.get(next).cloned();
        self.git_status = GitStatus::default();
        self.git_selected = 0;
        self.git_scroll = 0;
        self.git_refresh_in_flight = false;
        self.git_refresh_pending = false;
        self.request_git_status_refresh();
        if let Some(repo) = &self.git_repo {
            let name = repo
                .root()
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("repo");
            self.notice = Some(format!("Git repo: {name}"));
        }
    }

    pub fn git_header_rows(&self) -> usize {
        self.git_chrome_layout().2
    }

    pub fn git_display_rows(&self) -> Vec<GitDisplayRow> {
        let mut rows = Vec::new();
        let mut flat_idx = 0usize;
        if !self.git_status.staged.is_empty() {
            rows.push(GitDisplayRow::SectionHeader {
                title: format!("STAGED ({})", self.git_status.staged.len()),
                staged: true,
            });
            for entry in &self.git_status.staged {
                rows.push(GitDisplayRow::File {
                    flat_idx,
                    staged: true,
                    entry: entry.clone(),
                });
                flat_idx += 1;
            }
        }
        if !self.git_status.unstaged.is_empty() {
            rows.push(GitDisplayRow::SectionHeader {
                title: format!("CHANGES ({})", self.git_status.unstaged.len()),
                staged: false,
            });
            for entry in &self.git_status.unstaged {
                rows.push(GitDisplayRow::File {
                    flat_idx,
                    staged: false,
                    entry: entry.clone(),
                });
                flat_idx += 1;
            }
        }
        rows
    }

    fn ensure_git_selected_visible(&mut self) {
        let git_h = if self.layout_rects.git_sidebar.height > 0 {
            self.layout_rects.git_sidebar.height
        } else {
            self.layout_rects.sidebar.height
        };
        // Header rows (2 or 3) + bottom hint (1) + tab header (1).
        let reserved = self.git_header_rows() + 2;
        let vis_h = (git_h as usize).saturating_sub(reserved).max(1);
        let rows = self.git_display_rows();
        let visual_idx = rows
            .iter()
            .position(|r| matches!(r, GitDisplayRow::File { flat_idx, .. } if *flat_idx == self.git_selected))
            .unwrap_or(0);
        if visual_idx < self.git_scroll {
            // Keep the section header immediately above the first item visible too.
            self.git_scroll = if visual_idx > 0
                && matches!(rows.get(visual_idx - 1), Some(GitDisplayRow::SectionHeader { .. }))
            {
                visual_idx - 1
            } else {
                visual_idx
            };
        } else if visual_idx >= self.git_scroll + vis_h {
            self.git_scroll = visual_idx + 1 - vis_h;
        }
    }

    fn focus_explorer(&mut self) {
        if self.layout.explorer == PanelPosition::Hidden {
            self.layout.set_explorer_position(PanelPosition::Left);
            self.save_session();
        }
        self.sidebar_open = true;
        self.sidebar_tab = SidebarTab::Explorer;
        self.focus = FocusPane::Sidebar;
    }

    fn focus_git_sidebar(&mut self) {
        if !self.layout.has_any_sidebar() {
            self.layout.set_git_position(PanelPosition::Right);
            self.save_session();
        }
        self.sidebar_open = true;
        self.sidebar_tab = SidebarTab::Git;
        self.focus = FocusPane::Sidebar;
        self.refresh_git_status();
    }

    fn cycle_focus_pane(&mut self) {
        let has_explorer = self.sidebar_open && self.layout.explorer != PanelPosition::Hidden;
        let has_git =
            self.sidebar_open && (self.layout.git != PanelPosition::Hidden || has_explorer);

        match self.focus {
            FocusPane::Editor => {
                if has_explorer {
                    self.sidebar_tab = SidebarTab::Explorer;
                    self.focus = FocusPane::Sidebar;
                } else if has_git {
                    self.sidebar_tab = SidebarTab::Git;
                    self.focus = FocusPane::Sidebar;
                    self.refresh_git_status();
                } else if self.terminal_open {
                    self.focus = FocusPane::Terminal;
                }
            }
            FocusPane::Sidebar => {
                if self.sidebar_tab != SidebarTab::Git && has_git {
                    self.sidebar_tab = SidebarTab::Git;
                    self.refresh_git_status();
                } else if self.terminal_open {
                    self.focus = FocusPane::Terminal;
                } else {
                    self.focus = FocusPane::Editor;
                }
            }
            _ => {
                self.focus = FocusPane::Editor;
            }
        }
    }

    // ────────────────────────── Find / Replace ──────────────────────────

    // ────────────────────────── Agents ──────────────────────────

    /// Toggles full-expand/maximize on the active section (terminal all the way to the top,
    /// or sidebar/Git/Agents across the full width).
    pub fn toggle_maximize_active_panel(&mut self) {
        if self.terminal_maximized {
            self.terminal_maximized = false;
            self.notice = Some("Restored terminal size".to_string());
            return;
        }
        if self.sidebar_maximized {
            self.sidebar_maximized = false;
            self.notice = Some("Restored sidebar size".to_string());
            return;
        }
        match self.focus {
            FocusPane::Terminal => {
                if self.terminal_open {
                    self.terminal_maximized = true;
                    self.notice = Some("Terminal maximized (Alt+M to restore)".to_string());
                }
            }
            FocusPane::Sidebar | FocusPane::SearchInput | FocusPane::GitCommitInput => {
                if self.sidebar_open {
                    self.sidebar_maximized = true;
                    self.notice = Some("Sidebar maximized (Alt+M to restore)".to_string());
                }
            }
            _ => {
                if self.terminal_open {
                    self.terminal_maximized = true;
                    self.notice = Some("Terminal maximized (Alt+M to restore)".to_string());
                } else if self.sidebar_open {
                    self.sidebar_maximized = true;
                    self.notice = Some("Sidebar maximized (Alt+M to restore)".to_string());
                }
            }
        }
    }

    // ────────────────────────── Native agent sessions ──────────────────────────

    /// Registers every open editor folder (or the process cwd) as an agent workspace,
    /// skipping any folder the user explicitly closed.
    fn sync_agent_workspace(&mut self) -> Option<u64> {
        let roots: Vec<(String, PathBuf)> = if let Some(tree) = &self.file_tree {
            tree.roots()
                .iter()
                .map(|r| (agent_workspace_name(r), r.clone()))
                .collect()
        } else if let Some(dir) = self.agent_dir() {
            vec![(agent_workspace_name(&dir), dir)]
        } else {
            Vec::new()
        };
        if roots.is_empty() {
            return None;
        }
        let created = self.agent_manager.sync_editor_roots(&roots);
        self.sync_active_agent_terminal();
        if !created.is_empty() {
            self.save_session();
        }
        self.agent_manager.active_workspace_id()
    }

    /// Respawns a PTY for every agent restored from the session file. An agent whose
    /// harness fails to start is dropped from the manager and reported in the notice.
    fn restore_agent_terminals(&mut self) {
        let rows = self.terminal_height.max(4);
        let agents: Vec<AgentSessionMeta> = self.agent_manager.agents().to_vec();
        let mut failed = Vec::new();
        for agent in agents {
            match spawn_agent_terminal(agent.harness, &agent.cwd, rows, 80) {
                Ok(term) => {
                    self.agent_terminals.insert(agent.id, term);
                }
                Err(err) => {
                    self.agent_manager.remove_agent(agent.id);
                    failed.push(format!("{} ({err})", agent.name));
                }
            }
        }
        self.sync_active_agent_terminal();
        if !failed.is_empty() {
            self.notice = Some(format!(
                "Could not restore {} agent session(s): {}",
                failed.len(),
                failed.join(", ")
            ));
        }
    }

    /// Folder agents run in: the open workspace, else the process cwd.
    fn agent_dir(&self) -> Option<PathBuf> {
        self.workspace_dir()
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
    }

    /// Shows the active workspace's active agent when its PTY is live, else the main shell.
    fn sync_active_agent_terminal(&mut self) {
        self.active_agent_terminal = self
            .agent_manager
            .active_agent_id()
            .filter(|id| self.agent_terminals.contains_key(id));
    }

    /// Indices of the workspaces shown in the Agents sidebar: a window of up to
    /// `AGENTS_WS_VISIBLE` that always contains the active workspace and slides with it.
    pub fn visible_agent_workspace_indices(&self) -> Vec<usize> {
        let total = self.agent_manager.workspaces().len();
        if total == 0 {
            return Vec::new();
        }
        let active = self
            .agent_manager
            .active_workspace_id()
            .and_then(|id| self.agent_manager.workspaces().iter().position(|ws| ws.id == id))
            .unwrap_or(0);
        let start = (active + 1)
            .saturating_sub(AGENTS_WS_VISIBLE)
            .min(total.saturating_sub(AGENTS_WS_VISIBLE));
        (start..(start + AGENTS_WS_VISIBLE).min(total)).collect()
    }

    /// Agents of the active workspace, in creation order.
    pub fn active_workspace_agents(&self) -> Vec<&AgentSessionMeta> {
        self.agent_manager
            .active_workspace_id()
            .map(|ws| self.agent_manager.workspace_agents(ws))
            .unwrap_or_default()
    }

    /// Every running agent across all workspaces: the active workspace's agents first, then the
    /// rest. Each group keeps creation order. Plain Terminal (`Shell`) sessions are excluded, so
    /// the Agents sidebar lists only sessions that actually run an agent.
    pub fn agent_list(&self) -> Vec<&AgentSessionMeta> {
        let active = self.agent_manager.active_workspace_id();
        let (mut list, rest): (Vec<_>, Vec<_>) = self
            .agent_manager
            .agents()
            .iter()
            .filter(|agent| !agent.harness.is_shell())
            .partition(|agent| Some(agent.workspace_id) == active);
        list.extend(rest);
        list
    }

    fn selected_agent_id(&self) -> Option<u64> {
        self.agent_list()
            .get(self.agents_selected)
            .map(|agent| agent.id)
    }

    /// Points the agent list selection at `id`, wherever its workspace is.
    fn select_agent_row(&mut self, id: u64) {
        if let Some(idx) = self.agent_list().iter().position(|agent| agent.id == id) {
            self.agents_selected = idx;
        }
        self.ensure_agents_selected_visible();
    }

    /// Re-derives every agent's status from its PTY. In memory only: no subprocesses.
    fn refresh_agent_statuses(&mut self) -> bool {
        let mut changed = false;
        for (id, term) in &self.agent_terminals {
            let status = classify_agent_status(
                term.is_alive(),
                term.exit_code(),
                term.ms_since_last_output(),
                &term.recent_non_empty_lines(4),
            );
            let current = self
                .agent_manager
                .agents()
                .iter()
                .find(|agent| agent.id == *id)
                .map(|agent| agent.status);
            if current != Some(status) {
                self.agent_manager.update_status(*id, status);
                changed = true;
            }
        }
        changed
    }

    /// Shows the terminal pane and focuses it, un-hiding it at the bottom when needed.
    fn reveal_terminal_pane(&mut self) {
        self.sidebar_maximized = false;
        if self.layout.terminal_position == TerminalPosition::Hidden {
            self.layout.set_terminal_position(TerminalPosition::Bottom);
            self.save_session();
        }
        self.terminal_open = true;
        self.focus = FocusPane::Terminal;
    }

    /// Launch key, launch chip, `[+]`: opens the name prompt for a new `harness` agent in the
    /// active agent workspace. Enter creates it (`create_agent`); Esc cancels.
    pub fn open_new_agent_prompt(&mut self, harness: AgentHarness) {
        let ws_id = match self.agent_manager.active_workspace_id() {
            Some(id) => id,
            None => match self.sync_agent_workspace() {
                Some(id) => id,
                None => {
                    self.notice = Some("No folder to run agents in".to_string());
                    return;
                }
            },
        };
        let Some(cwd) = self
            .agent_manager
            .workspaces()
            .iter()
            .find(|ws| ws.id == ws_id)
            .map(|ws| ws.cwd.clone())
        else {
            return;
        };
        let value = self.default_agent_name(ws_id, harness);
        // The prompt lives in the Agents sidebar, so make sure it is the visible tab.
        self.focus_agents_sidebar();
        self.explorer_prompt = Some(ExplorerPrompt {
            kind: ExplorerPromptKind::NameNewAgent {
                harness,
                workspace_id: ws_id,
                cwd,
            },
            value: TextInputState::from_text(value),
        });
        self.focus = FocusPane::ExplorerPrompt;
    }

    /// Default name for a new agent in `ws_id`: the harness label, numbered like `Pi #2` when
    /// the workspace already has one. Mirrors the numbering `add_agent` applies; the typed
    /// name is applied afterwards whenever it differs.
    fn default_agent_name(&self, ws_id: u64, harness: AgentHarness) -> String {
        let base = harness.label();
        let taken = |name: &str| {
            self.agent_manager
                .workspace_agents(ws_id)
                .iter()
                .any(|agent| agent.name == name)
        };
        if !taken(base) {
            return base.to_string();
        }
        (2..)
            .map(|n| format!("{base} #{n}"))
            .find(|candidate| !taken(candidate))
            .unwrap_or_else(|| base.to_string())
    }

    /// Starts a new PTY for `harness` in `ws_id` and focuses it. An empty `typed` name keeps
    /// the auto-assigned one.
    fn create_agent(&mut self, harness: AgentHarness, ws_id: u64, cwd: PathBuf, typed: &str) {
        // Spawn before registering: a failed spawn leaves no half-made agent behind.
        let term = match spawn_agent_terminal(harness, &cwd, self.terminal_height.max(4), 80) {
            Ok(term) => term,
            Err(err) => {
                self.notice = Some(format!("Failed to start {}: {err}", harness.label()));
                self.focus = FocusPane::Sidebar;
                return;
            }
        };
        let id = self.agent_manager.add_agent(ws_id, harness, cwd);
        if id == 0 {
            self.notice = Some("Agent workspace no longer exists".to_string());
            self.focus = FocusPane::Sidebar;
            return;
        }
        let typed = typed.trim();
        if !typed.is_empty() && self.agent_name(id).as_deref() != Some(typed) {
            self.agent_manager.rename_agent(id, typed);
        }
        let name = self.agent_name(id).unwrap_or_default();
        self.agent_terminals.insert(id, term);
        self.active_agent_terminal = Some(id);
        self.terminal_selection = None;
        self.select_agent_row(id);
        self.reveal_terminal_pane();
        self.save_session();
        self.notice = Some(format!("Started {name}"));
    }

    /// Current name of agent `id`, if it exists.
    fn agent_name(&self, id: u64) -> Option<String> {
        self.agent_manager
            .agents()
            .iter()
            .find(|agent| agent.id == id)
            .map(|agent| agent.name.clone())
    }

    /// Focuses an agent: selects its workspace, makes its PTY active and reveals the pane.
    pub fn focus_agent(&mut self, id: u64) {
        if !self.agent_manager.select_agent(id) {
            return;
        }
        self.select_agent_row(id);
        self.sync_active_agent_terminal();
        if self.active_agent_terminal == Some(id) {
            self.terminal_selection = None;
            self.reveal_terminal_pane();
        } else {
            self.notice = Some("Agent has no live terminal".to_string());
        }
        self.save_session();
    }

    /// Blocked jump: focuses the next agent that needs attention.
    pub fn jump_to_blocked_agent(&mut self) {
        match self.agent_manager.next_blocked_agent() {
            Some(id) => self.focus_agent(id),
            None => self.notice = Some("No blocked agents".to_string()),
        }
    }

    /// Restarts an agent: a fresh PTY for the same harness and folder, focused. The old
    /// session is dropped (which kills it) and the agent is re-added under a new id.
    pub fn restart_agent(&mut self, id: u64) {
        let Some(meta) = self
            .agent_manager
            .agents()
            .iter()
            .find(|agent| agent.id == id)
            .cloned()
        else {
            return;
        };
        // Spawn before tearing down: a failed restart keeps the old session.
        let rows = self.terminal_height.max(4);
        let term = match spawn_agent_terminal(meta.harness, &meta.cwd, rows, 80) {
            Ok(term) => term,
            Err(err) => {
                self.notice = Some(format!("Restart failed: {err}"));
                return;
            }
        };
        self.agent_terminals.remove(&id);
        self.agent_manager.remove_agent(id);
        let new_id = self
            .agent_manager
            .add_agent(meta.workspace_id, meta.harness, meta.cwd.clone());
        // Keep the user's name across the restart.
        self.agent_manager.rename_agent(new_id, meta.name.clone());
        self.agent_terminals.insert(new_id, term);
        self.active_agent_terminal = Some(new_id);
        self.terminal_selection = None;
        self.select_agent_row(new_id);
        self.reveal_terminal_pane();
        self.save_session();
        self.notice = Some(format!("Restarted {}", meta.name));
    }

    /// Closes an agent and kills its PTY (dropping the session).
    pub fn close_agent(&mut self, id: u64) {
        if !self.agent_manager.remove_agent(id) {
            return;
        }
        self.agent_terminals.remove(&id);
        if self.active_agent_terminal == Some(id) {
            self.sync_active_agent_terminal();
            self.terminal_selection = None;
        }
        self.clamp_agents_selection();
        self.save_session();
        self.notice = Some("Closed agent".to_string());
    }

    /// Makes `ws_id` the active agent workspace and shows its active agent, or the main shell.
    pub fn switch_agent_workspace(&mut self, ws_id: u64) {
        if !self.agent_manager.select_workspace(ws_id) {
            return;
        }
        self.terminal_selection = None;
        self.sync_active_agent_terminal();
        self.agents_selected = 0;
        self.agents_scroll = 0;
        self.save_session();
    }

    /// Creates an agent workspace for `dir`, named after its folder, and makes it active.
    pub fn create_agent_workspace_at(&mut self, dir: PathBuf) {
        let name = agent_workspace_name(&dir);
        self.agent_manager.create_workspace(name.clone(), dir);
        self.terminal_selection = None;
        self.sync_active_agent_terminal();
        self.agents_selected = 0;
        self.agents_scroll = 0;
        self.save_session();
        self.notice = Some(format!("Created agent workspace {name}"));
    }

    /// `w` and the `[w]+` header control: the folder picker, seeded with the active
    /// workspace's folder (or the current folder when there is none).
    pub fn open_new_agent_workspace_palette(&mut self) {
        let seed = self
            .agent_manager
            .active_workspace()
            .map(|ws| ws.cwd.clone())
            .or_else(|| self.agent_dir());
        self.open_palette(PaletteMode::NewAgentWorkspace);
        if let Some(dir) = seed {
            self.palette_query
                .set_text(format!("{}{}", dir.display(), std::path::MAIN_SEPARATOR));
            self.refresh_palette_folders();
        }
    }

    /// `[` / `]`: steps the active workspace with wrap-around and shows its active agent.
    fn cycle_agent_workspace(&mut self, delta: isize) {
        if let Some(id) = self.agent_manager.cycle_workspace(delta) {
            self.switch_agent_workspace(id);
        }
    }

    /// `n`: inline rename of the active agent workspace, pre-filled with its name.
    fn start_rename_agent_workspace(&mut self) {
        let Some(ws) = self.agent_manager.active_workspace().cloned() else {
            self.notice = Some("No agent workspace to rename; press w".to_string());
            return;
        };
        self.explorer_prompt = Some(ExplorerPrompt {
            kind: ExplorerPromptKind::RenameAgentWorkspace { workspace_id: ws.id },
            value: TextInputState::from_text(ws.name),
        });
        self.focus = FocusPane::ExplorerPrompt;
    }

    /// Applies a confirmed agent workspace rename.
    fn rename_agent_workspace(&mut self, workspace_id: u64, name: &str) {
        self.notice = Some(if self.agent_manager.rename_workspace(workspace_id, name) {
            self.save_session();
            format!("Renamed agent workspace to {name}")
        } else {
            "Agent workspace no longer exists".to_string()
        });
    }

    /// `r` / `N`: inline rename of the selected agent, pre-filled with its current name.
    fn start_rename_agent(&mut self) {
        let Some(id) = self.selected_agent_id() else {
            self.notice = Some("No agent selected".to_string());
            return;
        };
        let Some(name) = self.agent_name(id) else {
            return;
        };
        self.explorer_prompt = Some(ExplorerPrompt {
            kind: ExplorerPromptKind::RenameAgent { agent_id: id },
            value: TextInputState::from_text(name),
        });
        self.focus = FocusPane::ExplorerPrompt;
    }

    /// Applies a confirmed agent rename. A blank name is rejected and keeps the old one.
    fn rename_agent_from_prompt(&mut self, agent_id: u64, name: &str) {
        if name.is_empty() {
            self.notice = Some("Agent name cannot be empty".to_string());
            return;
        }
        self.notice = Some(if self.agent_manager.rename_agent(agent_id, name) {
            self.save_session();
            format!("Renamed agent to {name}")
        } else {
            "Agent no longer exists".to_string()
        });
    }

    /// Closes the active agent workspace and kills all of its agent PTYs.
    pub fn close_agent_workspace(&mut self) {
        let Some(ws) = self.agent_manager.active_workspace().cloned() else {
            self.notice = Some("No agent workspace to close".to_string());
            return;
        };
        let removed = self.agent_manager.remove_workspace(ws.id);
        for id in &removed {
            self.agent_terminals.remove(id);
        }
        self.terminal_selection = None;
        self.sync_active_agent_terminal();
        self.agents_selected = 0;
        self.agents_scroll = 0;
        self.save_session();
        self.notice = Some(format!(
            "Closed workspace {} ({} agents stopped)",
            ws.name,
            removed.len()
        ));
    }

    /// Terminal-header click: `Shell` shows the main shell (spawned when missing); an agent
    /// tab focuses that agent's PTY.
    pub fn switch_terminal_tab(&mut self, hit: TerminalTabHit) {
        self.terminal_selection = None;
        match hit {
            TerminalTabHit::Shell => {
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
                self.active_agent_terminal = None;
            }
            TerminalTabHit::Agent(id) => self.focus_agent(id),
            TerminalTabHit::NewTerminal => self.open_new_agent_prompt(AgentHarness::Shell),
        }
    }

    /// Shows the Agents sidebar and focuses it.
    fn focus_agents_sidebar(&mut self) {
        if !self.layout.has_any_sidebar() {
            self.layout.set_explorer_position(PanelPosition::Left);
            self.save_session();
        }
        self.sidebar_open = true;
        self.sidebar_tab = SidebarTab::Agents;
        self.focus = FocusPane::Sidebar;
    }

    /// Work to do whenever a sidebar tab becomes visible via keyboard or header click.
    fn on_sidebar_tab_shown(&mut self) {
        match self.sidebar_tab {
            SidebarTab::Git => {
                self.terminal_maximized = false;
                self.refresh_git_status();
            }
            SidebarTab::Agents => {}
            SidebarTab::Explorer | SidebarTab::Search => {
                self.terminal_maximized = false;
            }
        }
    }

    fn agents_item_count(&self) -> usize {
        self.agent_list().len()
    }

    fn handle_agents_sidebar_key(&mut self, key: KeyEvent) {
        let total = self.agents_item_count();
        match key.code {
            KeyCode::Esc => {
                self.terminal_maximized = false;
                self.focus = FocusPane::Editor;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.agents_selected = self.agents_selected.saturating_sub(1);
                self.ensure_agents_selected_visible();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if total > 0 {
                    self.agents_selected = (self.agents_selected + 1).min(total - 1);
                    self.ensure_agents_selected_visible();
                }
            }
            KeyCode::Char(c @ '1'..='6') => {
                let idx = (c as usize) - ('1' as usize);
                if let Some((_, harness)) = AGENTS_LAUNCH_CHIPS.get(idx) {
                    self.open_new_agent_prompt(*harness);
                }
            }
            KeyCode::Char('b') => self.jump_to_blocked_agent(),
            KeyCode::Char('t') => self.open_new_agent_prompt(AgentHarness::Shell),
            KeyCode::Char('[') => self.cycle_agent_workspace(-1),
            KeyCode::Char(']') => self.cycle_agent_workspace(1),
            KeyCode::Char('n') => self.start_rename_agent_workspace(),
            KeyCode::Char('r' | 'N') => self.start_rename_agent(),
            KeyCode::Char('w') => self.open_new_agent_workspace_palette(),
            KeyCode::Char('W') => self.close_agent_workspace(),
            KeyCode::Enter => {
                if let Some(id) = self.selected_agent_id() {
                    self.focus_agent(id);
                }
            }
            KeyCode::Char('R') => {
                if let Some(id) = self.selected_agent_id() {
                    self.restart_agent(id);
                }
            }
            KeyCode::Char('x') | KeyCode::Delete => {
                if let Some(id) = self.selected_agent_id() {
                    self.close_agent(id);
                }
            }
            _ => {}
        }
    }

    /// Mouse on the Agents body: `rel_idx` is the row below the sidebar's tab header.
    fn handle_agents_row_click(&mut self, rel_idx: usize, col: u16, rect: Rect) {
        let rel_col = col.saturating_sub(rect.x) as usize;
        match agents_sidebar_hit(self, rel_idx, rel_col) {
            AgentsSidebarHit::Launch(harness) => self.open_new_agent_prompt(harness),
            AgentsSidebarHit::Blocked => self.jump_to_blocked_agent(),
            AgentsSidebarHit::NewWorkspace => self.open_new_agent_workspace_palette(),
            AgentsSidebarHit::Workspace(idx) => {
                if let Some(ws_id) = self.agent_manager.workspaces().get(idx).map(|ws| ws.id) {
                    self.switch_agent_workspace(ws_id);
                }
            }
            AgentsSidebarHit::Agent(idx) => {
                self.agents_selected = idx;
                self.ensure_agents_selected_visible();
                if let Some(id) = self.selected_agent_id() {
                    self.focus_agent(id);
                }
            }
            AgentsSidebarHit::None => {}
        }
    }

    fn clamp_agents_selection(&mut self) {
        let last = self.agents_item_count().saturating_sub(1);
        self.agents_selected = self.agents_selected.min(last);
        self.ensure_agents_selected_visible();
    }

    fn ensure_agents_selected_visible(&mut self) {
        let sidebar_h = self.layout_rects.sidebar.height as usize;
        let list_start = agents_list_start_row(self);
        let visible = if sidebar_h == 0 {
            AGENTS_FALLBACK_VISIBLE_ROWS
        } else {
            // Minus the sidebar tab header and the rows above the list.
            sidebar_h.saturating_sub(1 + list_start).max(1)
        };
        self.agents_scroll =
            clamp_scroll_to_selection(self.agents_selected, self.agents_scroll, visible);
    }

    fn open_find(&mut self, with_replace: bool) {
        self.diff_view = None;
        self.git_graph_view = None;
        self.find_open = true;
        self.find_with_replace = with_replace;
        self.focus = FocusPane::FindInput;
        if !self.find_query.is_empty() {
            let q = self.find_query.as_str().to_string();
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
            KeyCode::Esc => {
                self.close_find();
                return;
            }
            KeyCode::Tab if self.find_with_replace => {
                self.focus = if self.focus == FocusPane::FindInput {
                    FocusPane::ReplaceInput
                } else {
                    FocusPane::FindInput
                };
                return;
            }
            KeyCode::Enter => {
                if self.focus == FocusPane::FindInput {
                    if let Some(ed) = self.active_editor_mut() {
                        ed.find_step(shift);
                    }
                    self.ensure_active_cursor_visible();
                } else {
                    let q = self.find_query.as_str().to_string();
                    let r = self.replace_query.as_str().to_string();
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
                return;
            }
            _ => {}
        }

        let mut copied: Option<String> = None;
        let clip_in = if (ctrl && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V')))
            || (shift && key.code == KeyCode::Insert)
        {
            self.paste_from_clipboard()
        } else {
            String::new()
        };
        let is_find = self.focus == FocusPane::FindInput;
        let outcome = if is_find {
            self.find_query
                .handle_key(key, || clip_in, |s| copied = Some(s.to_string()))
        } else {
            self.replace_query
                .handle_key(key, || clip_in, |s| copied = Some(s.to_string()))
        };
        if let Some(text) = copied {
            self.copy_to_clipboard(&text);
        }
        if outcome == TextInputOutcome::Changed && is_find {
            let q = self.find_query.as_str().to_string();
            if let Some(ed) = self.active_editor_mut() {
                ed.update_find(&q);
            }
            self.ensure_active_cursor_visible();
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
            if self.layout.terminal_position == TerminalPosition::Hidden {
                self.layout.set_terminal_position(TerminalPosition::Bottom);
                self.save_session();
            }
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
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if key.code == KeyCode::F(4) || (ctrl && key.code == KeyCode::Char('`')) {
            self.toggle_terminal();
            return true;
        }
        // Let global workbench shortcuts bypass the PTY (keeping shell essentials
        // like Ctrl+C/D/Z/L/R/A/E/U/W/K and Ctrl+B routed to the terminal).
        let is_workbench_shortcut = matches!(
            (ctrl, shift, alt, key.code),
            (false, false, false, KeyCode::F(1) | KeyCode::F(6))
                | (true, true, false, KeyCode::Char('P' | 'p' | 'B' | 'b' | 'W' | 'w'))
                | (true, false, false, KeyCode::Char('p' | 's' | 'q'))
                | (false, false, true, KeyCode::Char('e' | 'g' | 's' | 't' | 'p' | 'l' | 'o' | 'a'))
        );
        if is_workbench_shortcut {
            return false;
        }
        if shift && key.code == KeyCode::PageUp {
            self.terminal_selection = None;
            if let Some(t) = self.active_terminal_mut() {
                t.scroll_by(10);
            }
            return true;
        }
        if shift && key.code == KeyCode::PageDown {
            self.terminal_selection = None;
            if let Some(t) = self.active_terminal_mut() {
                t.scroll_by(-10);
            }
            return true;
        }
        // Alt+Up jumps focus back to Editor without killing the terminal.
        if key.modifiers.contains(KeyModifiers::ALT) && key.code == KeyCode::Up {
            self.focus = FocusPane::Editor;
            return true;
        }
        if ctrl && shift && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
            self.copy_terminal_selection();
            return true;
        }
        if ctrl
            && !shift
            && !alt
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
            && self.terminal_selection.is_some()
            && self.copy_terminal_selection()
        {
            self.terminal_selection = None;
            return true;
        }
        if !ctrl && !shift && !alt && key.code == KeyCode::Esc && self.terminal_selection.is_some() {
            self.terminal_selection = None;
            return true;
        }
        if ctrl && shift && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V')) {
            self.terminal_selection = None;
            let text = self.paste_from_clipboard();
            if !text.is_empty() {
                if let Some(term) = self.active_terminal_mut() {
                    let _ = term.write_input(text.as_bytes());
                }
            }
            return true;
        }
        self.terminal_selection = None;

        let Some(term) = self.active_terminal_mut() else {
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
        if self.focus != FocusPane::Palette {
            self.palette_return_focus = Some(self.focus);
        }
        self.palette_mode = mode;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.palette_files.clear();
        self.palette_folders.clear();
        self.palette_folder_gen = self.palette_folder_gen.wrapping_add(1);
        self.palette_symbols.clear();
        self.palette_problems.clear();
        self.palette_git_branches.clear();

        match mode {
            PaletteMode::OpenFolder | PaletteMode::AddFolder | PaletteMode::NewAgentWorkspace => {
                self.refresh_palette_folders();
            }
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
            PaletteMode::ThemePicker => {
                self.theme_before_preview = Some(self.theme.clone());
                if let Some(idx) = Theme::all_builtin()
                    .iter()
                    .position(|t| t.name == self.theme.name)
                {
                    self.palette_selected = idx;
                }
            }
            PaletteMode::LayoutPicker => {
                self.layout_before_preview =
                    Some((self.layout, self.sidebar_open, self.terminal_open));
                self.palette_selected = TuiLayoutPreset::SELECTABLE
                    .iter()
                    .position(|p| *p == self.layout.preset)
                    .unwrap_or(TuiLayoutPreset::SELECTABLE.len());
            }
            PaletteMode::GitBranches => {
                if let Some(repo) = &self.git_repo {
                    self.palette_git_branches = repo.branches();
                    if let Some(idx) = self
                        .palette_git_branches
                        .iter()
                        .position(|b| b == &self.git_status.branch)
                    {
                        self.palette_selected = idx;
                    }
                }
            }
            PaletteMode::SwitchTerminal => {
                if let Some(idx) = self
                    .filtered_switch_terminal_targets()
                    .iter()
                    .position(|(_, _, _, is_active)| *is_active)
                {
                    self.palette_selected = idx;
                }
            }
            PaletteMode::SwitchWorkspace => {
                if let Some(idx) = self
                    .filtered_switch_workspace_targets()
                    .iter()
                    .position(|(_, _, _, is_active)| *is_active)
                {
                    self.palette_selected = idx;
                }
            }
            _ => {}
        }
        self.focus = FocusPane::Palette;
    }

    fn refresh_palette_folders(&mut self) {
        self.palette_folders.clear();
        self.palette_selected = 0;
        self.palette_folder_gen = self.palette_folder_gen.wrapping_add(1);
        let gen = self.palette_folder_gen;
        let query = self.palette_query.as_str().to_string();
        let workspace_root = self.workspace_dir().map(Path::to_path_buf);
        let tx = self.folder_search_tx.clone();
        thread::spawn(move || {
            let dirs = workspace::search_directories(&query, workspace_root.as_deref(), 12);
            let _ = tx.send((gen, dirs));
        });
    }

    pub fn add_workspace_folder(&mut self, root: PathBuf) {
        let root = root.canonicalize().unwrap_or(root);
        if !root.is_dir() {
            self.notice = Some(format!("Folder not found: {}", root.display()));
            return;
        }
        if let Some(tree) = &mut self.file_tree {
            match tree.add_root(root.clone()) {
                Ok(true) => {
                    if !self.layout.has_any_sidebar() {
                        self.layout.set_explorer_position(PanelPosition::Left);
                    }
                    self.sidebar_open = true;
                    self.sidebar_tab = SidebarTab::Explorer;
                    self.sync_agent_workspace();
                    self.notice = Some(format!("Added folder: {}", root.display()));
                    self.start_git_discovery(self.workspace_dir().map(Path::to_path_buf));
                }
                Ok(false) => {
                    self.notice = Some(format!("Folder already in workspace: {}", root.display()));
                }
                Err(err) => {
                    self.notice = Some(format!("Add folder failed: {err}"));
                }
            }
        } else {
            self.open_workspace(root);
        }
    }

    fn close_palette(&mut self) {
        self.palette_folders.clear();
        self.palette_folder_gen = self.palette_folder_gen.wrapping_add(1);
        if let Some(prev) = self.theme_before_preview.take() {
            self.theme = prev;
        }
        if let Some((prev_layout, prev_sb, prev_term)) = self.layout_before_preview.take() {
            self.layout = prev_layout;
            self.sidebar_open = prev_sb;
            self.terminal_open = prev_term;
            self.sidebar_width = prev_layout.left_width;
            self.terminal_height = prev_layout.terminal_height;
        }
        self.palette_query.clear();
        self.palette_files.clear();
        self.palette_files.shrink_to_fit();
        self.palette_symbols.clear();
        self.palette_symbols.shrink_to_fit();
        self.palette_problems.clear();
        self.palette_problems.shrink_to_fit();
        self.palette_git_branches.clear();
        self.palette_git_branches.shrink_to_fit();
        self.focus = self.palette_return_focus.take().unwrap_or(FocusPane::Editor);
        memory::reclaim_memory();
    }

    fn preview_selected_palette_item(&mut self) {
        match self.palette_mode {
            PaletteMode::ThemePicker => {
                let q = self.palette_query.as_str().to_lowercase();
                if let Some(theme) = Theme::all_builtin()
                    .into_iter()
                    .filter(|t| q.is_empty() || t.name.to_lowercase().contains(&q))
                    .nth(self.palette_selected)
                {
                    self.theme = theme;
                }
            }
            PaletteMode::LayoutPicker => {
                let q = self.palette_query.as_str().to_lowercase();
                let preset = TuiLayoutPreset::SELECTABLE
                    .iter()
                    .copied()
                    .filter(|p| q.is_empty() || p.label().to_lowercase().contains(&q))
                    .nth(self.palette_selected);
                if let Some(p) = preset {
                    self.layout.apply_preset(p);
                    self.sync_layout_state();
                } else if let Some((prev_layout, prev_sb, prev_term)) = self.layout_before_preview {
                    self.layout = prev_layout;
                    self.sidebar_open = prev_sb;
                    self.terminal_open = prev_term;
                }
            }
            _ => {}
        }
    }

    fn adjust_layout_option(&mut self, row: usize, dir: i16) {
        match row {
            0 => {
                let next = if dir >= 0 {
                    self.layout.preset.next_selectable()
                } else {
                    self.layout.preset.prev_selectable()
                };
                self.apply_layout_preset(next);
            }
            1 => {
                let next = if dir >= 0 {
                    self.layout.explorer.next()
                } else {
                    self.layout.explorer.prev()
                };
                self.layout.set_explorer_position(next);
                self.sync_layout_state();
                self.save_session();
            }
            2 => {
                let next = if dir >= 0 {
                    self.layout.git.next()
                } else {
                    self.layout.git.prev()
                };
                self.layout.set_git_position(next);
                self.sync_layout_state();
                self.save_session();
            }
            3 => {
                self.layout.adjust_left_width(dir * 2);
                self.sync_layout_state();
                self.save_session();
            }
            4 => {
                self.layout.adjust_right_width(dir * 2);
                self.sync_layout_state();
                self.save_session();
            }
            5 => {
                let next = if dir >= 0 {
                    self.layout.terminal_position.next()
                } else {
                    self.layout.terminal_position.prev()
                };
                self.layout.set_terminal_position(next);
                self.sync_layout_state();
                self.save_session();
            }
            6 => {
                self.layout.adjust_terminal_size(dir * 2);
                self.sync_layout_state();
                self.save_session();
            }
            7 => {
                self.layout.toggle_tab_bar();
                self.save_session();
            }
            8 => {
                self.layout.toggle_status_bar();
                self.save_session();
            }
            9 => {
                self.cycle_theme(if dir >= 0 { 1 } else { -1 });
            }
            _ => {}
        }
    }

    pub fn context_map(&self) -> ContextMap {
        let mut ctx = ContextMap::new();
        ctx.set_bool("editorTextFocus", self.focus == FocusPane::Editor);
        ctx.set_bool("terminalFocus", self.focus == FocusPane::Terminal);
        ctx.set_bool(
            "sideBarFocus",
            matches!(
                self.focus,
                FocusPane::Sidebar | FocusPane::SearchInput | FocusPane::GitCommitInput
            ),
        );
        ctx.set_bool("inQuickOpen", self.focus == FocusPane::Palette);
        ctx.set_bool(
            "findInputFocussed",
            matches!(self.focus, FocusPane::FindInput | FocusPane::ReplaceInput),
        );
        ctx.set_bool(
            "editorHasSelection",
            self.active_editor()
                .is_some_and(|ed| !ed.selected_text().is_empty()),
        );
        let active_view = match self.sidebar_tab {
            SidebarTab::Explorer => "explorer",
            SidebarTab::Search => "search",
            SidebarTab::Git => "git",
            SidebarTab::Agents => "agents",
        };
        ctx.set_str("activeView", active_view);
        ctx
    }

    pub fn shortcut_label_for(&self, id: &str, fallback: &str) -> String {
        if let Some(binding) = self.keymap.bindings().iter().rev().find(|b| b.command == id) {
            return format_sequence(&binding.sequence);
        }
        fallback.to_string()
    }

    pub fn filtered_palette_items(&self) -> Vec<(String, String)> {
        let q = self.palette_query.as_str().to_lowercase();
        match self.palette_mode {
            PaletteMode::Commands => COMMANDS
                .iter()
                .filter_map(|c| {
                    let label = self
                        .commands
                        .get(c.id)
                        .map(|m| m.display_label())
                        .unwrap_or_else(|| c.label.to_string());
                    if q.is_empty() || label.to_lowercase().contains(&q) {
                        let shortcut = self.shortcut_label_for(c.id, c.shortcut);
                        Some((label, shortcut))
                    } else {
                        None
                    }
                })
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
                    split_quick_open_display(&rel)
                })
                .collect(),
            PaletteMode::GoToLine => vec![(
                format!("Jump to line: {}", self.palette_query.as_str()),
                "Enter".to_string(),
            )],
            PaletteMode::SaveAs => vec![(
                format!("Save file as: {}", self.palette_query.as_str()),
                "Enter".to_string(),
            )],
            PaletteMode::OpenFolder | PaletteMode::AddFolder | PaletteMode::NewAgentWorkspace => {
                if self.palette_folders.is_empty() {
                    let verb = match self.palette_mode {
                        PaletteMode::AddFolder => "Add folder",
                        PaletteMode::NewAgentWorkspace => "New agent workspace",
                        _ => "Open folder",
                    };
                    vec![(
                        format!("{verb}: {}", self.palette_query.as_str()),
                        "Enter".to_string(),
                    )]
                } else {
                    self.palette_folders
                        .iter()
                        .map(|p| {
                            let name = p
                                .file_name()
                                .and_then(|s| s.to_str())
                                .map(ToString::to_string)
                                .unwrap_or_else(|| p.display().to_string());
                            let parent = p
                                .parent()
                                .map(|d| d.display().to_string())
                                .unwrap_or_default();
                            (name, parent)
                        })
                        .collect()
                }
            }
            PaletteMode::GoToSymbol => self
                .palette_symbols
                .iter()
                .filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q))
                .map(|s| {
                    (
                        format!("{}  {}", s.kind, s.name),
                        format!("Ln {}", s.line + 1),
                    )
                })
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
            PaletteMode::ThemePicker => {
                let active_name = self
                    .theme_before_preview
                    .as_ref()
                    .map(|t| t.name.as_str())
                    .unwrap_or(self.theme.name.as_str());
                Theme::all_builtin()
                    .into_iter()
                    .filter(|t| q.is_empty() || t.name.to_lowercase().contains(&q))
                    .map(|t| {
                        let tag = if t.name == active_name {
                            "(active)".to_string()
                        } else {
                            String::new()
                        };
                        (t.name, tag)
                    })
                    .collect()
            }
            PaletteMode::LayoutPicker => {
                let active_preset = self
                    .layout_before_preview
                    .map(|(l, _, _)| l.preset)
                    .unwrap_or(self.layout.preset);
                let mut items: Vec<(String, String)> = TuiLayoutPreset::SELECTABLE
                    .iter()
                    .copied()
                    .filter(|p| q.is_empty() || p.label().to_lowercase().contains(&q))
                    .map(|p| {
                        let tag = if p == active_preset {
                            "(active)".to_string()
                        } else {
                            String::new()
                        };
                        (p.label().to_string(), tag)
                    })
                    .collect();
                if q.is_empty() || "customize layout...".contains(&q) {
                    items.push(("Customize Layout...".to_string(), "Alt+L".to_string()));
                }
                items
            }
            PaletteMode::LayoutConfig => {
                let term_size = match self.layout.terminal_position {
                    TerminalPosition::Right => format!("< {} cols >", self.layout.terminal_width),
                    TerminalPosition::Bottom | TerminalPosition::Hidden => {
                        format!("< {} rows >", self.layout.terminal_height)
                    }
                };
                vec![
                    (
                        "Layout Preset".to_string(),
                        format!("< {} >", self.layout.preset.short_label()),
                    ),
                    (
                        "Explorer Position".to_string(),
                        format!("< {} >", self.layout.explorer.label()),
                    ),
                    (
                        "Git Position".to_string(),
                        format!("< {} >", self.layout.git.label()),
                    ),
                    (
                        "Left Sidebar Width".to_string(),
                        format!("< {} cols >", self.layout.left_width),
                    ),
                    (
                        "Right Sidebar Width".to_string(),
                        format!("< {} cols >", self.layout.right_width),
                    ),
                    (
                        "Terminal Position".to_string(),
                        format!("< {} >", self.layout.terminal_position.label()),
                    ),
                    ("Terminal Size".to_string(), term_size),
                    (
                        "Tab Bar".to_string(),
                        format!(
                            "< {} >",
                            if self.layout.show_tab_bar {
                                "Shown"
                            } else {
                                "Hidden"
                            }
                        ),
                    ),
                    (
                        "Status Bar".to_string(),
                        format!(
                            "< {} >",
                            if self.layout.show_status_bar {
                                "Shown"
                            } else {
                                "Hidden"
                            }
                        ),
                    ),
                    (
                        "Color Theme".to_string(),
                        format!("< {} >", self.theme.name),
                    ),
                ]
            }
            PaletteMode::GitMenu => self
                .git_menu_actions()
                .into_iter()
                .filter(|(_, label, _)| q.is_empty() || label.to_lowercase().contains(&q))
                .map(|(_, label, hint)| (label, hint.to_string()))
                .collect(),
            PaletteMode::GitBranches => self
                .palette_git_branches
                .iter()
                .filter(|b| q.is_empty() || b.to_lowercase().contains(&q))
                .map(|b| {
                    let tag = if *b == self.git_status.branch {
                        "(current)".to_string()
                    } else {
                        String::new()
                    };
                    (b.clone(), tag)
                })
                .collect(),
            PaletteMode::FileHistory => self
                .palette_file_history
                .iter()
                .filter(|c| {
                    q.is_empty()
                        || c.summary.to_lowercase().contains(&q)
                        || c.author.to_lowercase().contains(&q)
                        || c.hash.to_lowercase().contains(&q)
                })
                .map(|c| {
                    (
                        c.summary.clone(),
                        format!("{} • {} • {}", c.hash, c.author, c.relative_date),
                    )
                })
                .collect(),
            PaletteMode::SwitchTerminal => {
                let items = self.filtered_switch_terminal_targets();
                if items.is_empty() {
                    vec![("No open terminals or agents".to_string(), String::new())]
                } else {
                    items
                        .into_iter()
                        .map(|(_, label, detail, _)| (label, detail))
                        .collect()
                }
            }
            PaletteMode::SwitchWorkspace => {
                let items = self.filtered_switch_workspace_targets();
                if items.is_empty() {
                    vec![("No workspaces".to_string(), String::new())]
                } else {
                    items
                        .into_iter()
                        .map(|(_, label, detail, _)| (label, detail))
                        .collect()
                }
            }
        }
    }

    /// Filtered list of `(Option<agent_id>, label, detail, is_active)` for `SwitchTerminal`.
    /// `None` represents the standalone main shell terminal.
    fn filtered_switch_terminal_targets(&self) -> Vec<(Option<u64>, String, String, bool)> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
        let active_ws_id = self.agent_manager.active_workspace_id();
        let mut raw: Vec<(bool, Option<u64>, String, String, bool)> = Vec::new();

        for agent in self.agent_manager.agents() {
            let ws_name = self
                .agent_manager
                .workspaces()
                .iter()
                .find(|w| w.id == agent.workspace_id)
                .map(|w| w.name.clone());
            let status = match agent.status {
                workspace::AgentStatus::Working => "working",
                workspace::AgentStatus::Blocked => "blocked",
                workspace::AgentStatus::Idle => "idle",
                workspace::AgentStatus::Done => "done",
                workspace::AgentStatus::Failed => "failed",
            };
            let is_active = self.active_agent_terminal == Some(agent.id)
                || (self.active_agent_terminal.is_none()
                    && self.agent_manager.active_agent_id() == Some(agent.id));
            let mut parts = vec![agent.harness.label().to_string()];
            if let Some(ws) = &ws_name {
                parts.push(ws.clone());
            }
            parts.push(status.to_string());
            if is_active {
                parts.push("active".to_string());
            }
            let detail = parts.join(" · ");
            let is_active_ws = active_ws_id == Some(agent.workspace_id);
            raw.push((is_active_ws, Some(agent.id), agent.name.clone(), detail, is_active));
        }

        // Prioritize sessions in the active workspace first.
        raw.sort_by_key(|(is_active_ws, _, _, _, _)| !*is_active_ws);

        if self.terminal.is_some() {
            let is_active = self.terminal_open && self.active_agent_terminal.is_none();
            let detail = if is_active {
                "Shell · active".to_string()
            } else {
                "Shell".to_string()
            };
            raw.push((false, None, "Shell".to_string(), detail, is_active));
        }

        raw.into_iter()
            .filter(|(_, _, label, detail, _)| {
                q.is_empty()
                    || label.to_ascii_lowercase().contains(&q)
                    || detail.to_ascii_lowercase().contains(&q)
            })
            .map(|(_, target, label, detail, is_active)| (target, label, detail, is_active))
            .collect()
    }

    /// Filtered list of `(workspace_id, label, detail, is_active)` for `SwitchWorkspace`.
    fn filtered_switch_workspace_targets(&self) -> Vec<(u64, String, String, bool)> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
        let active_ws_id = self.agent_manager.active_workspace_id();
        self.agent_manager
            .workspaces()
            .iter()
            .filter(|ws| {
                q.is_empty()
                    || ws.name.to_ascii_lowercase().contains(&q)
                    || ws.cwd.to_string_lossy().to_ascii_lowercase().contains(&q)
            })
            .map(|ws| {
                let count = self
                    .agent_manager
                    .agents()
                    .iter()
                    .filter(|a| a.workspace_id == ws.id)
                    .count();
                let sessions = if count == 1 {
                    "1 session".to_string()
                } else {
                    format!("{count} sessions")
                };
                let is_active = active_ws_id == Some(ws.id);
                let mut parts = vec![sessions, ws.cwd.display().to_string()];
                if is_active {
                    parts.push("active".to_string());
                }
                (ws.id, ws.name.clone(), parts.join(" · "), is_active)
            })
            .collect()
    }

    fn git_menu_actions(&self) -> Vec<(&'static str, String, &'static str)> {
        let mut actions = Vec::new();
        if let Some((staged, entry)) = self.git_entries_flat().get(self.git_selected) {
            let fname = entry.file_name().to_string();
            actions.push(("file.open", format!("Open File: {fname}"), "editor"));
            actions.push(("file.diff", format!("View Diff: {fname}"), "Enter"));
            if *staged {
                actions.push(("file.toggle_stage", format!("Unstage: {fname}"), "Space"));
            } else {
                actions.push(("file.toggle_stage", format!("Stage: {fname}"), "Space"));
            }
            actions.push((
                "file.discard",
                format!("Discard Changes: {fname}"),
                "revert",
            ));
        }
        actions.push(("repo.stage_all", "Stage All Changes".to_string(), "git add"));
        actions.push((
            "repo.unstage_all",
            "Unstage All Changes".to_string(),
            "git reset",
        ));
        actions.push(("repo.commit", "Commit Staged Changes...".to_string(), "c"));
        actions.push(("repo.branches", "Switch Branch...".to_string(), "checkout"));
        actions.push(("repo.pull", "Pull".to_string(), "git pull"));
        actions.push(("repo.push", "Push".to_string(), "git push"));
        actions.push(("repo.fetch", "Fetch".to_string(), "git fetch"));
        actions.push(("repo.stash", "Stash Changes".to_string(), "git stash"));
        actions.push(("repo.stash_pop", "Stash Pop".to_string(), "stash pop"));
        actions.push(("repo.refresh", "Refresh Git Status".to_string(), "r"));
        if self.git_repos.len() > 1 {
            actions.push(("repo.next", "Next Git Repository".to_string(), "]"));
        }
        actions
    }

    fn execute_git_menu_action(&mut self, id: &str) {
        match id {
            "file.open" => {
                let target = self.git_repo.as_ref().and_then(|repo| {
                    self.git_entries_flat()
                        .get(self.git_selected)
                        .map(|(_, e)| repo.root().join(&e.path))
                });
                if let Some(path) = target {
                    self.diff_view = None;
                    self.open_or_focus_file(path);
                    self.focus = FocusPane::Editor;
                }
            }
            "file.diff" => {
                self.open_selected_git_diff();
            }
            "file.toggle_stage" => {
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
            "file.discard" => {
                let item = self
                    .git_entries_flat()
                    .get(self.git_selected)
                    .map(|(_, e)| (*e).clone());
                if let (Some(entry), Some(repo)) = (item, self.git_repo.clone()) {
                    let abs_path = repo.root().join(&entry.path);
                    match repo.discard(&entry) {
                        Ok(()) => {
                            for ed in &mut self.tabs {
                                if ed.file_path.as_deref() == Some(abs_path.as_path())
                                    && abs_path.exists()
                                {
                                    if let Ok(buf) = text_core::Buffer::from_file(&abs_path) {
                                        ed.buffer = buf;
                                        ed.edit_version = ed.edit_version.wrapping_add(1);
                                    }
                                }
                            }
                            self.refresh_git_status();
                            self.refresh_active_git_gutter();
                            self.notice = Some(format!("Discarded {}", entry.file_name()));
                        }
                        Err(e) => self.notice = Some(format!("Discard failed: {e}")),
                    }
                }
            }
            "repo.stage_all" => {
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
            "repo.unstage_all" => {
                if let Some(repo) = &self.git_repo {
                    match repo.unstage_all() {
                        Ok(()) => {
                            self.refresh_git_status();
                            self.notice = Some("Unstaged all changes".to_string());
                        }
                        Err(e) => self.notice = Some(format!("Unstage all failed: {e}")),
                    }
                }
            }
            "repo.commit" => {
                self.sidebar_open = true;
                self.sidebar_tab = SidebarTab::Git;
                self.focus = FocusPane::GitCommitInput;
            }
            "repo.branches" => {
                self.open_palette(PaletteMode::GitBranches);
            }
            "repo.pull" => {
                if let Some(repo) = &self.git_repo {
                    match repo.pull() {
                        Ok(msg) => {
                            self.refresh_git_status();
                            self.notice = Some(format!("Pull: {msg}"));
                        }
                        Err(e) => self.notice = Some(format!("Pull failed: {e}")),
                    }
                }
            }
            "repo.push" => {
                if let Some(repo) = &self.git_repo {
                    match repo.push() {
                        Ok(msg) => {
                            self.refresh_git_status();
                            self.notice = Some(format!("Push: {msg}"));
                        }
                        Err(e) => self.notice = Some(format!("Push failed: {e}")),
                    }
                }
            }
            "repo.fetch" => {
                if let Some(repo) = &self.git_repo {
                    match repo.fetch() {
                        Ok(msg) => {
                            self.refresh_git_status();
                            self.notice = Some(format!("Fetch: {msg}"));
                        }
                        Err(e) => self.notice = Some(format!("Fetch failed: {e}")),
                    }
                }
            }
            "repo.stash" => {
                if let Some(repo) = &self.git_repo {
                    match repo.stash() {
                        Ok(msg) => {
                            self.refresh_git_status();
                            self.notice = Some(format!("Stash: {msg}"));
                        }
                        Err(e) => self.notice = Some(format!("Stash failed: {e}")),
                    }
                }
            }
            "repo.stash_pop" => {
                if let Some(repo) = &self.git_repo {
                    match repo.stash_pop() {
                        Ok(msg) => {
                            self.refresh_git_status();
                            self.notice = Some(format!("Stash pop: {msg}"));
                        }
                        Err(e) => self.notice = Some(format!("Stash pop failed: {e}")),
                    }
                }
            }
            "repo.refresh" => {
                self.refresh_git_status();
                self.notice = Some("Git status refreshed".to_string());
            }
            "repo.next" => {
                self.cycle_git_repo(1);
            }
            _ => {}
        }
    }

    fn handle_palette_key(&mut self, key: KeyEvent) {
        let count = self.filtered_palette_items().len();
        if self.palette_mode == PaletteMode::LayoutConfig {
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
                KeyCode::Left => self.adjust_layout_option(self.palette_selected, -1),
                KeyCode::Right | KeyCode::Char(' ') => {
                    self.adjust_layout_option(self.palette_selected, 1);
                }
                KeyCode::Enter => {
                    if self.palette_selected == 9 {
                        self.open_palette(PaletteMode::ThemePicker);
                    } else {
                        self.adjust_layout_option(self.palette_selected, 1);
                    }
                }
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Esc => self.close_palette(),
            KeyCode::Up => {
                self.palette_selected = self.palette_selected.saturating_sub(1);
                self.preview_selected_palette_item();
            }
            KeyCode::Down => {
                if count > 0 {
                    self.palette_selected = (self.palette_selected + 1).min(count - 1);
                }
                self.preview_selected_palette_item();
            }
            KeyCode::Tab
                if matches!(
                    self.palette_mode,
                    PaletteMode::OpenFolder | PaletteMode::AddFolder | PaletteMode::NewAgentWorkspace
                ) =>
            {
                if let Some(chosen) = self.palette_folders.get(self.palette_selected).cloned() {
                    self.palette_query
                        .set_text(format!("{}{}", chosen.display(), std::path::MAIN_SEPARATOR));
                    self.palette_selected = 0;
                    self.refresh_palette_folders();
                }
            }
            KeyCode::Enter => self.confirm_palette(),
            _ => {
                let mut copied: Option<String> = None;
                let clip_in = if (key.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V')))
                    || (key.modifiers.contains(KeyModifiers::SHIFT) && key.code == KeyCode::Insert)
                {
                    self.paste_from_clipboard()
                } else {
                    String::new()
                };
                let outcome = self.palette_query.handle_key(
                    key,
                    || clip_in,
                    |s| copied = Some(s.to_string()),
                );
                if let Some(text) = copied {
                    self.copy_to_clipboard(&text);
                }
                if outcome == TextInputOutcome::Changed {
                    self.palette_selected = 0;
                    self.refresh_palette_after_query_change();
                }
            }
        }
    }

    fn refresh_palette_after_query_change(&mut self) {
        if self.palette_mode == PaletteMode::QuickOpen {
            if let Some(tree) = &self.file_tree {
                self.palette_files = tree
                    .search_files(self.palette_query.as_str(), 20)
                    .into_iter()
                    .map(|(_, p)| p)
                    .collect();
            }
        } else if matches!(
            self.palette_mode,
            PaletteMode::OpenFolder | PaletteMode::AddFolder | PaletteMode::NewAgentWorkspace
        ) {
            self.refresh_palette_folders();
        }
        self.preview_selected_palette_item();
    }

    /// Folder a folder-picker palette confirms: the typed path, else the highlighted
    /// suggestion, else the best match for the typed text.
    fn resolve_folder_palette_target(&self, raw: &str, sel: usize) -> Option<PathBuf> {
        let expanded = if raw.is_empty() {
            None
        } else {
            let p = expand_user_path(raw, self.workspace_dir());
            p.is_dir().then_some(p)
        };
        expanded
            .or_else(|| self.palette_folders.get(sel).cloned())
            .or_else(|| {
                if raw.is_empty() {
                    None
                } else {
                    workspace::search_directories(raw, self.workspace_dir(), 1)
                        .into_iter()
                        .next()
                }
            })
    }

    fn confirm_palette(&mut self) {
        let mode = self.palette_mode;
        let sel = self.palette_selected;
        let query = self.palette_query.as_str().to_string();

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
                self.theme_before_preview = None;
                self.close_palette();
                if let Some(theme) = chosen {
                    self.notice = Some(format!("Theme: {}", theme.name));
                    self.theme = theme;
                    self.save_session();
                }
            }
            PaletteMode::LayoutPicker => {
                let q = query.to_lowercase();
                let matching: Vec<TuiLayoutPreset> = TuiLayoutPreset::SELECTABLE
                    .iter()
                    .copied()
                    .filter(|p| q.is_empty() || p.label().to_lowercase().contains(&q))
                    .collect();
                if let Some(&preset) = matching.get(sel) {
                    self.layout_before_preview = None;
                    self.close_palette();
                    self.apply_layout_preset(preset);
                } else {
                    self.close_palette();
                    self.open_palette(PaletteMode::LayoutConfig);
                }
            }
            PaletteMode::LayoutConfig => {
                self.close_palette();
            }
            PaletteMode::OpenFolder | PaletteMode::AddFolder | PaletteMode::NewAgentWorkspace => {
                let raw = query.trim().to_string();
                let target = self.resolve_folder_palette_target(&raw, sel);
                self.close_palette();
                match target {
                    Some(dir) if mode == PaletteMode::NewAgentWorkspace => {
                        self.create_agent_workspace_at(dir);
                    }
                    Some(dir) if mode == PaletteMode::AddFolder => self.add_workspace_folder(dir),
                    Some(dir) => self.open_workspace(dir),
                    None if !raw.is_empty() => {
                        self.notice = Some(format!("Folder not found: {raw}"));
                    }
                    None => {}
                }
            }
            PaletteMode::GitMenu => {
                let q = query.to_lowercase();
                let action_id = self
                    .git_menu_actions()
                    .into_iter()
                    .filter(|(_, label, _)| q.is_empty() || label.to_lowercase().contains(&q))
                    .nth(sel)
                    .map(|(id, _, _)| id);
                self.close_palette();
                if let Some(id) = action_id {
                    self.execute_git_menu_action(id);
                }
            }
            PaletteMode::GitBranches => {
                let q = query.to_lowercase();
                let branch = self
                    .palette_git_branches
                    .iter()
                    .filter(|b| q.is_empty() || b.to_lowercase().contains(&q))
                    .nth(sel)
                    .cloned();
                self.close_palette();
                if let (Some(branch), Some(repo)) = (branch, &self.git_repo) {
                    match repo.checkout_branch(&branch) {
                        Ok(msg) => {
                            self.refresh_git_status();
                            self.notice = Some(format!("Branch: {msg}"));
                        }
                        Err(e) => self.notice = Some(format!("Checkout failed: {e}")),
                    }
                }
            }
            PaletteMode::FileHistory => {
                let q = query.to_lowercase();
                let entry = self
                    .palette_file_history
                    .iter()
                    .filter(|c| {
                        q.is_empty()
                            || c.summary.to_lowercase().contains(&q)
                            || c.author.to_lowercase().contains(&q)
                            || c.hash.to_lowercase().contains(&q)
                    })
                    .nth(sel)
                    .cloned();
                self.close_palette();
                if let Some(c) = entry {
                    self.notice = Some(format!(
                        "{} — {} ({}, {})",
                        c.hash, c.summary, c.author, c.relative_date
                    ));
                }
            }
            PaletteMode::SwitchTerminal => {
                let target = self
                    .filtered_switch_terminal_targets()
                    .get(sel)
                    .map(|(target, _, _, _)| *target);
                self.close_palette();
                if let Some(target) = target {
                    match target {
                        Some(agent_id) => self.focus_agent(agent_id),
                        None => {
                            self.active_agent_terminal = None;
                            self.reveal_terminal_pane();
                        }
                    }
                }
            }
            PaletteMode::SwitchWorkspace => {
                let was_in_terminal = self.palette_return_focus == Some(FocusPane::Terminal);
                let ws_id = self
                    .filtered_switch_workspace_targets()
                    .get(sel)
                    .map(|(id, _, _, _)| *id);
                self.close_palette();
                if let Some(ws_id) = ws_id {
                    if self.agent_manager.select_workspace(ws_id) {
                        self.sync_active_agent_terminal();
                        if (was_in_terminal || self.terminal_open)
                            && self.active_agent_terminal.is_some()
                        {
                            self.reveal_terminal_pane();
                        }
                    }
                }
            }
        }
    }

    pub fn execute_command(&mut self, id: &str) -> bool {
        match id {
            "file.new" | "workbench.action.files.newUntitledFile" => self.open_new_untitled(),
            "file.save" | "workbench.action.files.save" => self.save_active_tab(),
            "file.saveAs" | "workbench.action.files.saveAs" => {
                self.open_palette(PaletteMode::SaveAs)
            }
            "file.close" | "workbench.action.closeActiveEditor" => {
                self.request_close_tab(self.active_tab)
            }
            "file.reopen" | "workbench.action.reopenClosedEditor" => {
                if let Some(path) = self.closed_tabs.pop() {
                    self.open_or_focus_file(path);
                }
            }
            "workspace.openFolder" | "workbench.action.files.openFolder" => {
                self.open_palette(PaletteMode::OpenFolder)
            }
            "workspace.addFolder" | "workbench.action.addRootFolder" => {
                self.open_palette(PaletteMode::AddFolder)
            }
            "workbench.action.showCommands" => self.open_palette(PaletteMode::Commands),
            "view.explorer" | "workbench.action.toggleSidebarVisibility" => self.toggle_sidebar(),
            "view.focusExplorer" | "workbench.view.explorer" => self.focus_explorer(),
            "view.search" | "workbench.view.search" => {
                self.sidebar_open = true;
                self.sidebar_tab = SidebarTab::Search;
                self.focus = FocusPane::SearchInput;
            }
            "view.git" | "workbench.view.scm" => self.focus_git_sidebar(),
            "workbench.view.agents" => self.focus_agents_sidebar(),
            "view.cyclePane" => self.cycle_focus_pane(),
            "view.terminal" | "workbench.action.terminal.toggleTerminal" => self.toggle_terminal(),
            "workbench.action.terminal.switch" => self.open_palette(PaletteMode::SwitchTerminal),
            "workbench.action.workspace.switch" => self.open_palette(PaletteMode::SwitchWorkspace),
            "view.layoutPreset" => self.open_palette(PaletteMode::LayoutPicker),
            "view.layout" => self.open_palette(PaletteMode::LayoutConfig),
            "view.theme" | "workbench.action.selectTheme" => {
                self.open_palette(PaletteMode::ThemePicker)
            }
            "errorLens.toggle" => {
                self.error_lens_enabled = !self.error_lens_enabled;
                self.notice = Some(if self.error_lens_enabled {
                    "Error Lens: On".to_string()
                } else {
                    "Error Lens: Off".to_string()
                });
            }
            "editor.action.toggleFormatOnSave" => {
                self.settings.format_on_save = !self.settings.format_on_save;
                if let Some(path) = workspace::user_config_path("settings.json") {
                    Settings::persist_format_on_save(&path, self.settings.format_on_save);
                }
                self.notice = Some(if self.settings.format_on_save {
                    "Format on Save: On".to_string()
                } else {
                    "Format on Save: Off".to_string()
                });
            }
            "editor.action.formatDocument" => {
                self.format_active_tab_async(false);
            }
            "git.fileHistory" => {
                let path_opt = self
                    .tabs
                    .get(self.active_tab)
                    .and_then(|e| e.file_path.clone());
                let Some(path) = path_opt else {
                    self.notice = Some("Open a file first to view its Git history".to_string());
                    return true;
                };
                let owning_repo = GitRepo::find_owning_in(&self.git_repos, &path)
                    .and_then(|i| self.git_repos.get(i))
                    .or(self.git_repo.as_ref())
                    .cloned()
                    .or_else(|| path.parent().and_then(GitRepo::discover));
                let Some(repo) = owning_repo else {
                    self.notice = Some("Active file is not inside a Git repository".to_string());
                    return true;
                };
                let history = repo.file_history(&path, 50);
                if history.is_empty() {
                    self.notice = Some("No Git commit history found for this file".to_string());
                } else {
                    self.palette_file_history = history;
                    self.open_palette(PaletteMode::FileHistory);
                }
            }
            "git.openGraph" => self.open_git_graph(),
            "edit.find" | "actions.find" => self.open_find(false),
            "edit.replace" | "editor.action.startFindReplaceAction" => self.open_find(true),
            "edit.copy" | "editor.action.clipboardCopyAction" => self.copy_active_selection(),
            "edit.cut" | "editor.action.clipboardCutAction" => self.cut_active_selection(),
            "edit.paste" | "editor.action.clipboardPasteAction" => self.paste_into_active_editor(),
            "edit.selectAll" | "editor.action.selectAll" => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.select_all();
                }
            }
            "edit.undo" | "undo" => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.undo();
                }
            }
            "edit.redo" | "redo" => {
                if let Some(ed) = self.active_editor_mut() {
                    ed.redo();
                }
            }
            "editor.jumpSegmentUp" => self.jump_code_segment(false, false),
            "editor.jumpSegmentDown" => self.jump_code_segment(true, false),
            "go.file" | "workbench.action.quickOpen" => self.open_palette(PaletteMode::QuickOpen),
            "go.line" | "workbench.action.gotoLine" => self.open_palette(PaletteMode::GoToLine),
            "go.symbol" | "workbench.action.gotoSymbol" => {
                self.open_palette(PaletteMode::GoToSymbol)
            }
            "go.problems" | "workbench.actions.view.problems" => {
                self.open_palette(PaletteMode::Problems)
            }
            "lsp.definition" | "editor.action.revealDefinition" => self.lsp_goto_definition(),
            "lsp.hover" | "editor.action.showHover" => self.lsp_hover(),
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
            "app.checkUpdates" => self.check_for_updates(true),
            "app.installUpdate" => self.trigger_update(),
            "app.quit" | "workbench.action.quit" => self.request_quit(),
            _ => return false,
        }
        true
    }

    // ────────────────────────── Tabs & Confirmation ──────────────────────────

    fn toggle_sidebar(&mut self) {
        if self.sidebar_open && self.focus == FocusPane::Sidebar {
            self.sidebar_open = false;
            self.focus = FocusPane::Editor;
        } else {
            if !self.layout.has_any_sidebar() {
                self.layout.set_explorer_position(PanelPosition::Left);
                self.save_session();
            }
            self.sidebar_open = true;
            self.focus = FocusPane::Sidebar;
        }
    }

    pub fn reveal_in_explorer(&mut self, path: &Path) {
        if let Some(tree) = &mut self.file_tree {
            if let Some(row_idx) = tree.reveal_path(path) {
                self.explorer_selected = row_idx;
                let vis_h = if self.layout_rects.sidebar.height > 2 {
                    (self.layout_rects.sidebar.height - 2) as usize
                } else {
                    24
                };
                self.explorer_scroll =
                    scroll_for_revealed_row(self.explorer_scroll, row_idx, vis_h);
            }
        }
    }

    pub fn open_or_focus_file(&mut self, path: PathBuf) {
        self.diff_view = None;
        self.git_graph_view = None;
        self.reveal_in_explorer(&path);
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
        self.git_graph_view = None;
        self.release_inactive_tab(self.active_tab);
        self.tabs.push(TuiEditor::open(None));
        self.active_tab = self.tabs.len() - 1;
    }

    pub fn switch_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.git_graph_view = None;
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

    fn format_active_tab_async(&self, save_after: bool) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let Some(path) = ed.file_path.clone() else {
            return;
        };
        let text = ed.buffer.text();
        let edit_version = ed.edit_version;
        let tab_size = ed.tab_size;
        let insert_spaces = ed.insert_spaces;
        let server_key = server_key_for_language(ed.language.lsp_id());
        let lsp_client = self.lsp_clients.get(server_key).cloned();
        let gen = self.git_gen;
        let workspace_root = self.workspace_dir().map(Path::to_path_buf);
        let tx = self.format_tx.clone();
        thread::spawn(move || {
            let mut outcome =
                workspace::format_source(&path, &text, workspace_root.as_deref());
            if matches!(outcome, workspace::FormatOutcome::NoFormatter) {
                if let Some(client) = lsp_client {
                    client.did_change(&path, &text);
                    let edits = client.format_document(&path, tab_size, insert_spaces);
                    if !edits.is_empty() {
                        let formatted = lsp_client::apply_text_edits(&text, &edits);
                        if formatted != text {
                            outcome = workspace::FormatOutcome::Formatted {
                                text: formatted,
                                formatter: "LSP",
                            };
                        } else {
                            outcome = workspace::FormatOutcome::Unchanged { formatter: "LSP" };
                        }
                    } else {
                        outcome = workspace::FormatOutcome::Unchanged { formatter: "LSP" };
                    }
                }
            }
            let _ = tx.send((gen, path, edit_version, save_after, outcome));
        });
    }

    fn save_active_tab(&mut self) {
        let res = self.active_editor_mut().map(TuiEditor::save);
        match res {
            Some(Ok(path)) => {
                if self.settings.format_on_save {
                    self.format_active_tab_async(true);
                }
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
            self.save_session();
            self.should_quit = true;
        }
    }

    /// Starts a non-blocking update check against the local fastIde repository.
    /// Silent checks are skipped while another check is still running.
    fn check_for_updates(&mut self, manual: bool) {
        if matches!(self.update_status, UpdateStatus::Updating) {
            if manual {
                self.notice = Some("Update already in progress".to_string());
            }
            return;
        }
        if !manual && self.update_check_in_flight {
            return;
        }
        let info = BuildInfo {
            repo_dir: PathBuf::from(env!("FASTIDE_REPO_DIR")),
            release_repo: env!("FASTIDE_RELEASE_REPO").to_string(),
            release_tag: env!("FASTIDE_RELEASE_TAG").to_string(),
            built_commit: env!("FASTIDE_GIT_COMMIT").to_string(),
            branch: env!("FASTIDE_GIT_BRANCH").to_string(),
            is_debug: env!("FASTIDE_BUILD_PROFILE") == "debug",
            package_name: "fastide-tui".to_string(),
            bin_name: "fastide-tui".to_string(),
        };
        self.update_check_in_flight = true;
        if manual {
            self.notice = Some("Checking for updates...".to_string());
        }
        let tx = self.update_tx.clone();
        thread::spawn(move || {
            let result = updater::check_for_updates(&info);
            let _ = tx.send((manual, result));
        });
    }

    /// Applies a known update by closing the TUI; the rebuild runs after the
    /// terminal is restored. Without a known update, runs a manual check.
    fn trigger_update(&mut self) {
        if let UpdateStatus::Available(info) = self.update_status.clone() {
            self.pending_update_on_close = Some(info);
            self.update_status = UpdateStatus::Updating;
            self.notice = Some("Closing fastIde TUI to apply update...".to_string());
            self.request_quit();
        } else {
            self.check_for_updates(true);
        }
    }

    /// Takes the confirmed update to apply once the terminal has been restored.
    pub fn take_pending_update(&mut self) -> Option<UpdateInfo> {
        self.pending_update_on_close.take()
    }

    fn apply_update_result(&mut self, manual: bool, result: Result<UpdateCheckOutcome, String>) {
        // Once an update is handed off, the app is closing; keep that state.
        if matches!(self.update_status, UpdateStatus::Updating) {
            return;
        }
        match result {
            Ok(UpdateCheckOutcome::UpToDate) => {
                self.update_status = UpdateStatus::UpToDate;
                if manual {
                    self.notice = Some("fastIde TUI is up to date".to_string());
                }
            }
            Ok(UpdateCheckOutcome::Available(info)) => {
                let newly_available = !matches!(self.update_status, UpdateStatus::Available(_));
                if manual || newly_available {
                    self.notice = Some(info.notice_message());
                }
                self.update_status = UpdateStatus::Available(info);
            }
            Err(err) => {
                // A failed check must never hide an update found earlier.
                if manual {
                    self.notice = Some(format!("Update check failed: {err}"));
                    if !matches!(self.update_status, UpdateStatus::Available(_)) {
                        self.update_status = UpdateStatus::Error(err);
                    }
                }
            }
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
                        self.save_session();
                        self.should_quit = true;
                    }
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.confirm_action = None;
                self.focus = FocusPane::Editor;
                match action {
                    ConfirmAction::CloseTab(idx) => self.force_close_tab(idx),
                    ConfirmAction::Quit => {
                        self.save_session();
                        self.should_quit = true;
                    }
                }
            }
            KeyCode::Esc | KeyCode::Char('c') | KeyCode::Char('C') => {
                self.confirm_action = None;
                self.focus = FocusPane::Editor;
                if let Some(info) = self.pending_update_on_close.take() {
                    self.update_status = UpdateStatus::Available(info);
                    self.notice = Some("Update cancelled".to_string());
                }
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

        self.refresh_active_git_gutter();

        // Lazy-start LSP for this language on a worker thread so the event loop
        // never blocks, caching failed startups in `lsp_attempted`.
        let server_key = server_key_for_language(lang_id);
        if let (Some(p), Some(root)) = (path, self.workspace_dir().map(Path::to_path_buf)) {
            if !server_key.is_empty() {
                let gen = self.lsp_gen;
                let tx = self.lsp_tx.clone();
                if let Some(client) = self.lsp_clients.get(server_key).cloned() {
                    if let Some(content) = text {
                        let lang_owned = lang_id.to_string();
                        thread::spawn(move || {
                            client.did_open(&p, &lang_owned, &content);
                            let diagnostics = client.diagnostics_for(&p);
                            let _ = tx.send(LspAsyncEvent::Diagnostics {
                                gen,
                                path: p,
                                diagnostics,
                            });
                        });
                    }
                } else if self.lsp_attempted.insert(server_key.to_string()) {
                    let server_key_owned = server_key.to_string();
                    let lang_owned = lang_id.to_string();
                    thread::spawn(move || {
                        let mut started = None;
                        for (bin, args) in server_candidates_for_language(&lang_owned, Some(&root))
                        {
                            if let Ok(client) = LspClient::start(&bin, args, &root) {
                                started = Some(Arc::new(client));
                                break;
                            }
                        }
                        if let Some(ref client) = started {
                            if let Some(ref content) = text {
                                client.did_open(&p, &lang_owned, content);
                                let diagnostics = client.diagnostics_for(&p);
                                let _ = tx.send(LspAsyncEvent::Diagnostics {
                                    gen,
                                    path: p,
                                    diagnostics,
                                });
                            }
                        }
                        let _ = tx.send(LspAsyncEvent::Started {
                            gen,
                            server_key: server_key_owned,
                            client: started,
                        });
                    });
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
        if !any_using && self.lsp_clients.remove(server_key).is_some() {
            // Only clear negative-cache entry when a previously running server was
            // intentionally stopped; failed startups remain cached until workspace change.
            self.lsp_attempted.remove(server_key);
        }
    }

    fn refresh_active_git_gutter(&mut self) {
        let Some(ed) = self.tabs.get(self.active_tab) else {
            return;
        };
        let path = ed.file_path.clone();
        let edit_version = ed.edit_version;
        let len = ed.buffer.len();
        let live_text = if len <= git::MAX_LIVE_DIFF_BYTES {
            Some(ed.buffer.text())
        } else {
            None
        };
        if let Some(p) = path {
            let owning_repo = GitRepo::find_owning_in(&self.git_repos, &p)
                .and_then(|i| self.git_repos.get(i))
                .or(self.git_repo.as_ref())
                .cloned();
            let gen = self.git_gen;
            self.gutter_seq = self.gutter_seq.wrapping_add(1);
            let seq = self.gutter_seq;
            let gutter_tx = self.gutter_tx.clone();
            let blame_tx = self.blame_tx.clone();
            thread::spawn(move || {
                let repo = owning_repo.or_else(|| p.parent().and_then(GitRepo::discover));
                let Some(repo) = repo else {
                    let _ = gutter_tx.send((gen, seq, edit_version, p, None, HashMap::new()));
                    return;
                };
                let baseline = repo.gutter_baseline(&p);
                let markers = match (&baseline, &live_text) {
                    (Some(base), Some(text)) => git::gutter_markers_from_baseline(base, text),
                    _ => repo.gutter_markers(&p),
                };
                let _ = gutter_tx.send((gen, seq, edit_version, p.clone(), baseline, markers));
                let blame = repo.blame_file(&p);
                let _ = blame_tx.send((gen, p, blame));
            });
        } else if let Some(ed_mut) = self.tabs.get_mut(self.active_tab) {
            ed_mut.git_baseline = None;
            ed_mut.git_markers.clear();
            ed_mut.blame_lines.clear();
        }
    }

    fn recompute_active_live_git_markers(&mut self) -> bool {
        let needs_baseline = self.tabs.get(self.active_tab).is_some_and(|ed| {
            ed.git_baseline.is_none()
                && ed.file_path.is_some()
                && ed.buffer.len() <= git::MAX_LIVE_DIFF_BYTES
        });
        if needs_baseline {
            let prev = self
                .tabs
                .get(self.active_tab)
                .map(|ed| ed.git_markers.clone())
                .unwrap_or_default();
            if let Some(ed) = self.tabs.get(self.active_tab) {
                if let Some(p) = ed.file_path.clone() {
                    let live_text = Some(ed.buffer.text());
                    let owning_repo = GitRepo::find_owning_in(&self.git_repos, &p)
                        .and_then(|i| self.git_repos.get(i))
                        .or(self.git_repo.as_ref())
                        .cloned();
                    if let Some(repo) = owning_repo {
                        let baseline = repo.gutter_baseline(&p);
                        let markers = match (&baseline, &live_text) {
                            (Some(base), Some(text)) => {
                                git::gutter_markers_from_baseline(base, text)
                            }
                            _ => repo.gutter_markers(&p),
                        };
                        if let Some(ed_mut) = self.tabs.get_mut(self.active_tab) {
                            ed_mut.git_baseline = baseline;
                            ed_mut.git_markers = markers;
                        }
                    }
                }
            }
            return self
                .tabs
                .get(self.active_tab)
                .is_some_and(|ed| ed.git_markers != prev);
        }
        let Some(ed) = self.tabs.get_mut(self.active_tab) else {
            return false;
        };
        if ed.buffer.len() > git::MAX_LIVE_DIFF_BYTES {
            return false;
        }
        let Some(baseline) = &ed.git_baseline else {
            return false;
        };
        let markers = git::gutter_markers_from_baseline(baseline, &ed.buffer.text());
        if markers != ed.git_markers {
            ed.git_markers = markers;
            return true;
        }
        false
    }

    fn sync_active_lsp_changes(&mut self) -> bool {
        let Some(ed) = self.tabs.get(self.active_tab) else {
            return false;
        };
        if ed.edit_version == self.last_lsp_synced_version {
            return false;
        }
        self.last_lsp_synced_version = ed.edit_version;
        let gutter_changed = self.recompute_active_live_git_markers();
        let Some(ed) = self.tabs.get(self.active_tab) else {
            return gutter_changed;
        };
        let Some(path) = ed.file_path.clone() else {
            return gutter_changed;
        };
        let server_key = server_key_for_language(ed.language.lsp_id());
        if let Some(client) = self.lsp_clients.get(server_key) {
            if ed.buffer.len() <= MAX_LSP_SYNC_BYTES {
                client.did_change(&path, &ed.buffer.text());
            }
        }
        gutter_changed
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
        let Some(client) = self.lsp_clients.get(server_key).cloned() else {
            self.notice = Some("No definition found".to_string());
            return;
        };
        let gen = self.lsp_gen;
        let tx = self.lsp_tx.clone();
        thread::spawn(move || {
            let loc = client.definition(&path, line, col);
            let _ = tx.send(LspAsyncEvent::Definition { gen, loc });
        });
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
        let Some(client) = self.lsp_clients.get(server_key).cloned() else {
            self.notice = Some("No hover info".to_string());
            return;
        };
        let gen = self.lsp_gen;
        let tx = self.lsp_tx.clone();
        thread::spawn(move || {
            let info = client.hover(&path, line, col);
            let _ = tx.send(LspAsyncEvent::Hover { gen, path, info });
        });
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

    fn copy_active_selection(&mut self) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let sel = ed.selected_text();
        if !sel.is_empty() {
            self.copy_to_clipboard(&sel);
            self.notice = Some("Copied selection".to_string());
        }
    }

    fn cut_active_selection(&mut self) {
        let sel = self
            .active_editor()
            .map(TuiEditor::selected_text)
            .unwrap_or_default();
        if !sel.is_empty() {
            self.copy_to_clipboard(&sel);
            if let Some(ed) = self.active_editor_mut() {
                ed.backspace();
            }
            self.recompute_active_live_git_markers();
            self.notice = Some("Cut selection".to_string());
        }
    }

    fn paste_into_active_editor(&mut self) {
        let text = self.paste_from_clipboard();
        if !text.is_empty() {
            if let Some(ed) = self.active_editor_mut() {
                ed.insert_text(&text);
            }
            self.ensure_active_cursor_visible();
            self.recompute_active_live_git_markers();
        }
    }

    pub fn copy_terminal_selection(&mut self) -> bool {
        let Some((start, end)) = self.terminal_selection else {
            return false;
        };
        let Some(term) = self.active_terminal() else {
            return false;
        };
        let screen = term.screen(false);
        let text = extract_terminal_selection(&screen, start, end);
        if text.is_empty() {
            return false;
        }
        let count = text.chars().count();
        self.copy_to_clipboard(&text);
        self.notice = Some(format!("Copied {count} chars from terminal"));
        true
    }

    fn copy_to_clipboard(&mut self, text: &str) {
        self.clipboard = text.to_string();
        let _ = write_system_clipboard(text);
    }

    fn paste_from_clipboard(&self) -> String {
        read_system_clipboard().unwrap_or_else(|| self.clipboard.clone())
    }

    fn jump_code_segment(&mut self, forward: bool, extend: bool) {
        let Some(ed) = self.active_editor_mut() else {
            return;
        };
        let total = ed.buffer.line_count();
        if total == 0 {
            return;
        }
        let (cur_line, _) = ed.cursor_line_col();
        let is_blank = |line: usize| -> bool {
            ed.buffer
                .line_text(line)
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
        };
        let target_line = if forward {
            let mut l = cur_line.saturating_add(1);
            while l < total && is_blank(l) {
                l += 1;
            }
            while l < total && !is_blank(l) {
                l += 1;
            }
            l.min(total - 1)
        } else {
            let mut l = cur_line;
            while l > 0 && is_blank(l - 1) {
                l -= 1;
            }
            while l > 0 && !is_blank(l - 1) {
                l -= 1;
            }
            l
        };
        let target_col = if target_line == total - 1 && forward {
            ed.buffer
                .line_text(target_line)
                .map(|s| s.trim_end_matches(&['\r', '\n'][..]).chars().count())
                .unwrap_or(0)
        } else {
            0
        };
        ed.click_at(target_line, target_col, extend);
        self.ensure_active_cursor_visible();
    }
}

fn sanitize_single_line(raw: &str) -> String {
    raw.chars()
        .filter(|&c| c != '\r' && c != '\n' && !c.is_control())
        .collect()
}

fn crossterm_key_to_chord(key: KeyEvent) -> Option<KeyChord> {
    let key_name = match key.code {
        KeyCode::Char(c) => {
            if c == ' ' {
                "space".to_string()
            } else {
                c.to_ascii_lowercase().to_string()
            }
        }
        KeyCode::F(n) => format!("f{n}"),
        KeyCode::Enter => "enter".to_string(),
        KeyCode::Esc => "escape".to_string(),
        KeyCode::Tab | KeyCode::BackTab => "tab".to_string(),
        KeyCode::Backspace => "backspace".to_string(),
        KeyCode::Delete => "delete".to_string(),
        KeyCode::Insert => "insert".to_string(),
        KeyCode::Home => "home".to_string(),
        KeyCode::End => "end".to_string(),
        KeyCode::PageUp => "pageup".to_string(),
        KeyCode::PageDown => "pagedown".to_string(),
        KeyCode::Up => "up".to_string(),
        KeyCode::Down => "down".to_string(),
        KeyCode::Left => "left".to_string(),
        KeyCode::Right => "right".to_string(),
        _ => return None,
    };
    let shift = key.modifiers.contains(KeyModifiers::SHIFT)
        || matches!(key.code, KeyCode::Char(c) if c.is_ascii_uppercase())
        || matches!(key.code, KeyCode::BackTab);
    Some(KeyChord {
        ctrl: key.modifiers.contains(KeyModifiers::CONTROL),
        alt: key.modifiers.contains(KeyModifiers::ALT),
        shift,
        meta: key.modifiers.contains(KeyModifiers::SUPER),
        key: key_name,
    })
}

fn configure_no_window(_cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        _cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

fn clipboard_write_candidates() -> Vec<(&'static str, &'static [&'static str])> {
    #[cfg(target_os = "windows")]
    {
        vec![
            ("clip", &[]),
            ("powershell", &["-NoProfile", "-Command", "Set-Clipboard"]),
        ]
    }
    #[cfg(target_os = "macos")]
    {
        vec![("pbcopy", &[])]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut candidates: Vec<(&'static str, &'static [&'static str])> = Vec::new();
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            candidates.push(("wl-copy", &[]));
        }
        candidates.push(("xclip", &["-selection", "clipboard"]));
        candidates.push(("xsel", &["--clipboard", "--input"]));
        candidates
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        Vec::new()
    }
}

fn clipboard_read_candidates() -> Vec<(&'static str, &'static [&'static str])> {
    #[cfg(target_os = "windows")]
    {
        vec![(
            "powershell",
            &["-NoProfile", "-Command", "Get-Clipboard -Raw"],
        )]
    }
    #[cfg(target_os = "macos")]
    {
        vec![("pbpaste", &[])]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut candidates: Vec<(&'static str, &'static [&'static str])> = Vec::new();
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            candidates.push(("wl-paste", &["--no-newline"]));
        }
        candidates.push(("xclip", &["-o", "-selection", "clipboard"]));
        candidates.push(("xsel", &["--clipboard", "--output"]));
        candidates
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        Vec::new()
    }
}

fn write_system_clipboard(text: &str) -> bool {
    for (prog, args) in clipboard_write_candidates() {
        let mut cmd = Command::new(prog);
        configure_no_window(&mut cmd);
        if let Ok(mut child) = cmd
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if prog != "wl-copy" {
                let _ = child.wait();
            }
            return true;
        }
    }
    false
}

fn read_system_clipboard() -> Option<String> {
    for (prog, args) in clipboard_read_candidates() {
        let mut cmd = Command::new(prog);
        configure_no_window(&mut cmd);
        if let Ok(out) = cmd
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        {
            if out.status.success() {
                if let Ok(s) = String::from_utf8(out.stdout) {
                    if !s.is_empty() {
                        return Some(s);
                    }
                }
            }
        }
    }
    None
}

fn map_mouse_button(btn: MouseButton) -> MouseButtonCode {
    match btn {
        MouseButton::Left => MouseButtonCode::Left,
        MouseButton::Middle => MouseButtonCode::Middle,
        MouseButton::Right => MouseButtonCode::Right,
    }
}

fn contains(rect: Rect, col: u16, row: u16) -> bool {
    col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

#[cfg(test)]
mod agents_tests {
    use super::*;

    fn press(app: &mut TuiApp, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn active_view(app: &TuiApp) -> Option<String> {
        app.context_map()
            .get("activeView")
            .and_then(|value| value.as_str())
            .map(str::to_owned)
    }

    /// Live shell PTY of a known size, so routing tests can tell sessions apart.
    fn shell(rows: u16, cols: u16) -> TerminalSession {
        TerminalSession::spawn(None, rows, cols).expect("spawn shell PTY")
    }

    /// App showing the Agents sidebar; its startup workspace is the active one.
    fn agents_app() -> TuiApp {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.sidebar_open = true;
        app.sidebar_tab = SidebarTab::Agents;
        app.focus = FocusPane::Sidebar;
        app
    }

    /// Adds an agent to the active workspace, optionally with a live PTY.
    fn add_agent(app: &mut TuiApp, harness: AgentHarness, with_pty: bool) -> u64 {
        let ws = app
            .agent_manager
            .active_workspace_id()
            .expect("active workspace");
        let id = app.agent_manager.add_agent(ws, harness, PathBuf::from("."));
        if with_pty {
            app.agent_terminals.insert(id, shell(6, 30));
        }
        id
    }

    #[test]
    fn restored_session_respawns_agent_terminals_and_keeps_active_selection() {
        let base =
            std::env::temp_dir().join(format!("fastide-tui-agent-restore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir_a = base.join("alpha");
        let dir_b = base.join("beta");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let session_path = base.join("tui-session.conf");

        let saved = workspace::SavedAgentState {
            workspaces: vec![
                workspace::SavedAgentWorkspace {
                    name: "alpha".to_string(),
                    cwd: dir_a.clone(),
                },
                workspace::SavedAgentWorkspace {
                    name: "beta".to_string(),
                    cwd: dir_b.clone(),
                },
            ],
            sessions: vec![
                workspace::SavedAgentSession {
                    workspace_index: 0,
                    harness: AgentHarness::Shell,
                    name: "one".to_string(),
                    cwd: dir_a.clone(),
                },
                workspace::SavedAgentSession {
                    workspace_index: 1,
                    harness: AgentHarness::Shell,
                    name: "two".to_string(),
                    cwd: dir_b.clone(),
                },
                workspace::SavedAgentSession {
                    workspace_index: 1,
                    harness: AgentHarness::Shell,
                    name: "three".to_string(),
                    cwd: dir_b.clone(),
                },
            ],
            active_workspace: Some(1),
            active_sessions: vec![(0, 0), (1, 2)],
            dismissed_roots: Vec::new(),
        };
        TuiSessionState {
            agent_state: saved,
            ..TuiSessionState::default()
        }
        .save_to(&session_path);

        let app = TuiApp::new_with_session_path(Vec::new(), Some(session_path.clone()));

        // Saved workspaces are restored with the saved active workspace kept.
        let active_ws = app
            .agent_manager
            .active_workspace()
            .expect("active workspace");
        assert_eq!(active_ws.name, "beta");
        assert_eq!(active_ws.cwd, dir_b);
        assert!(app
            .agent_manager
            .workspaces()
            .iter()
            .any(|ws| ws.name == "alpha"));

        // Every restored agent gets a live PTY, and the saved active agent is shown.
        let agents = app.agent_manager.agents().to_vec();
        let names: Vec<&str> = agents.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["one", "two", "three"]);
        for agent in &agents {
            assert!(
                app.agent_terminals.contains_key(&agent.id),
                "restored agent {} has a PTY",
                agent.name
            );
        }
        let three = agents[2].id;
        assert_eq!(app.agent_manager.active_agent_id(), Some(three));
        assert_eq!(app.active_agent_terminal, Some(three));

        // The restored layout is written back, so the next restart sees the same state.
        let reloaded = TuiSessionState::load_from(&session_path).expect("session saved");
        assert_eq!(reloaded.agent_state.sessions.len(), 3);
        assert_eq!(reloaded.agent_state.active_workspace, Some(1));

        drop(app);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn agents_view_is_reached_by_tab_cycle_alt_a_and_command() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.sidebar_open = true;
        app.sidebar_tab = SidebarTab::Git;
        app.focus = FocusPane::Sidebar;

        press(&mut app, KeyCode::Tab);
        assert_eq!(app.sidebar_tab, SidebarTab::Agents);
        assert_eq!(active_view(&app).as_deref(), Some("agents"));
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.sidebar_tab, SidebarTab::Explorer);

        app.focus = FocusPane::Editor;
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT));
        assert_eq!(app.sidebar_tab, SidebarTab::Agents);
        assert_eq!(app.focus, FocusPane::Sidebar);
        assert!(app.sidebar_open);

        app.sidebar_tab = SidebarTab::Explorer;
        app.focus = FocusPane::Editor;
        assert!(app.execute_command("workbench.view.agents"));
        assert_eq!(app.sidebar_tab, SidebarTab::Agents);
        assert!(COMMANDS
            .iter()
            .any(|c| c.id == "workbench.view.agents" && c.shortcut == "Alt+A"));
    }

    #[test]
    fn agents_keys_navigate_and_clamp_across_every_workspace() {
        let mut app = agents_app();
        let home = app.agent_manager.active_workspace_id().expect("workspace");
        let pi = add_agent(&mut app, AgentHarness::Pi, false);
        let opencode = add_agent(&mut app, AgentHarness::OpenCode, false);
        let agy = add_agent(&mut app, AgentHarness::Agy, false);
        // Another workspace becomes active; its agent still belongs to the global list.
        app.agent_manager.create_workspace("other", PathBuf::from("."));
        let codex = add_agent(&mut app, AgentHarness::Codex, false);
        assert_eq!(app.agents_item_count(), 4);
        assert_eq!(ids(&app), vec![codex, pi, opencode, agy], "active workspace first");
        app.agent_manager.select_workspace(home);
        assert_eq!(ids(&app), vec![pi, opencode, agy, codex], "home first when it is active");

        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.agents_selected, 1);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.agents_selected, 3, "selection clamps at the last agent");
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.agents_selected, 2);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.agents_selected, 0, "selection clamps at the first agent");

        press(&mut app, KeyCode::Esc);
        assert_eq!(app.focus, FocusPane::Editor);
    }

    #[test]
    fn next_blocked_agent_drives_the_b_jump_and_wraps() {
        let mut app = agents_app();
        let first = add_agent(&mut app, AgentHarness::Pi, false);
        let second = add_agent(&mut app, AgentHarness::OpenCode, false);
        let third = add_agent(&mut app, AgentHarness::Agy, false);
        app.agent_manager.update_status(first, AgentStatus::Blocked);
        app.agent_manager.update_status(third, AgentStatus::Blocked);
        assert_eq!(app.agent_manager.counts().blocked, 2);

        app.agent_manager.select_agent(second);
        press(&mut app, KeyCode::Char('b'));
        assert_eq!(app.agent_manager.active_agent_id(), Some(third));
        press(&mut app, KeyCode::Char('b'));
        assert_eq!(
            app.agent_manager.active_agent_id(),
            Some(first),
            "the jump wraps around to the first blocked agent"
        );

        app.agent_manager.update_status(first, AgentStatus::Idle);
        app.agent_manager.update_status(third, AgentStatus::Idle);
        press(&mut app, KeyCode::Char('b'));
        assert_eq!(app.agent_manager.active_agent_id(), Some(first));
        assert_eq!(app.notice.as_deref(), Some("No blocked agents"));
    }

    #[test]
    fn active_terminal_routes_to_the_selected_agent_pty() {
        let mut app = agents_app();
        app.terminal = Some(shell(5, 40));
        let id = add_agent(&mut app, AgentHarness::Pi, false);
        app.agent_terminals.insert(id, shell(7, 50));

        assert_eq!(app.active_terminal().map(|t| t.size()), Some((5, 40)));
        app.active_agent_terminal = Some(id);
        assert_eq!(app.active_terminal().map(|t| t.size()), Some((7, 50)));

        app.active_terminal_mut()
            .expect("agent PTY")
            .resize(9, 60);
        assert_eq!(app.agent_terminals[&id].size(), (9, 60));
        assert_eq!(app.terminal.as_ref().map(|t| t.size()), Some((5, 40)));

        // A stale id falls back to the main shell instead of leaving the pane empty.
        app.active_agent_terminal = Some(9_999);
        assert_eq!(app.active_terminal().map(|t| t.size()), Some((5, 40)));
    }

    #[test]
    fn main_shell_still_resizes_to_the_pane_when_no_agent_is_active() {
        // PRESERVE: the main shell pane keeps its pre-agent resize behavior.
        let mut app = agents_app();
        app.terminal = Some(shell(5, 40));
        app.terminal_open = true;
        app.layout_rects.terminal = Rect::new(0, 0, 60, 10);
        app.sync_terminal_size();
        assert_eq!(app.terminal.as_ref().map(|t| t.size()), Some((9, 60)));
    }

    #[test]
    fn focus_agent_and_terminal_tabs_switch_between_agent_ptys_and_shell() {
        let mut app = agents_app();
        app.terminal = Some(shell(5, 40));
        let first_ws = app.agent_manager.active_workspace_id().expect("workspace");
        let first = add_agent(&mut app, AgentHarness::Pi, true);
        let second_ws = app
            .agent_manager
            .create_workspace("other", PathBuf::from("."));
        let second = add_agent(&mut app, AgentHarness::Claude, true);

        app.focus_agent(first);
        assert_eq!(app.agent_manager.active_workspace_id(), Some(first_ws));
        assert_eq!(app.active_agent_terminal, Some(first));
        assert!(app.terminal_open);
        assert_eq!(app.focus, FocusPane::Terminal);

        // The `[Shell]` tab returns to the main shell.
        app.switch_terminal_tab(TerminalTabHit::Shell);
        assert_eq!(app.active_agent_terminal, None);
        assert_eq!(app.active_terminal().map(|t| t.size()), Some((5, 40)));

        // Switching workspace shows that workspace's active agent.
        app.switch_agent_workspace(second_ws);
        assert_eq!(app.active_agent_terminal, Some(second));
    }

    #[test]
    fn close_agent_and_workspace_kill_their_pty_sessions() {
        let mut app = agents_app();
        let ws = app.agent_manager.active_workspace_id().expect("workspace");
        let first = add_agent(&mut app, AgentHarness::Pi, true);
        let second = add_agent(&mut app, AgentHarness::OpenCode, true);
        app.focus_agent(first);

        app.close_agent(first);
        assert!(!app.agent_terminals.contains_key(&first));
        assert_eq!(
            app.active_agent_terminal,
            Some(second),
            "closing the active agent shows its sibling"
        );

        app.close_agent_workspace();
        assert!(app.agent_terminals.is_empty());
        assert_eq!(app.active_agent_terminal, None);
        assert!(app.agent_manager.workspaces().iter().all(|w| w.id != ws));
        assert_eq!(app.agent_manager.counts().total, 0);
    }

    #[test]
    fn restart_agent_replaces_its_pty_and_keeps_the_harness_and_name() {
        let mut app = agents_app();
        let old = add_agent(&mut app, AgentHarness::Shell, true);
        app.agent_manager.rename_agent(old, "Build");
        app.restart_agent(old);

        assert!(!app.agent_terminals.contains_key(&old));
        let agents = app.active_workspace_agents();
        assert_eq!(agents.len(), 1);
        let new = agents[0].id;
        assert_eq!(agents[0].harness, AgentHarness::Shell);
        assert_eq!(agents[0].name, "Build");
        assert_eq!(app.agent_terminals.len(), 1);
        assert!(app.agent_terminals.contains_key(&new));
        assert_eq!(app.active_agent_terminal, Some(new));
    }

    #[test]
    fn quick_launch_keys_name_then_start_native_sessions_and_focus_them() {
        let mut app = agents_app();
        press(&mut app, KeyCode::Char('6'));
        assert_eq!(app.focus, FocusPane::ExplorerPrompt, "the launch key asks for a name");
        assert!(app.active_workspace_agents().is_empty(), "nothing starts before Enter");
        assert_eq!(prompt_value(&app).as_deref(), Some("Terminal"));

        press(&mut app, KeyCode::Enter);
        let agents = app.active_workspace_agents();
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].harness, AgentHarness::Shell);
        let id = agents[0].id;
        assert!(app.agent_terminals.contains_key(&id));
        assert_eq!(app.active_agent_terminal, Some(id));
        assert!(app.terminal_open);
        assert_eq!(app.focus, FocusPane::Terminal);
        assert!(app.explorer_prompt.is_none());
    }

    #[test]
    fn live_pty_status_is_refreshed_in_memory() {
        let mut app = agents_app();
        let id = add_agent(&mut app, AgentHarness::Shell, true);
        app.refresh_agent_statuses();
        let status = app
            .agent_manager
            .agents()
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.status);
        assert!(
            !matches!(status, Some(AgentStatus::Done | AgentStatus::Failed)),
            "a live PTY is never Done or Failed: {status:?}"
        );
    }

    #[test]
    fn agents_sidebar_hits_match_drawn_controls() {
        let mut app = agents_app();
        // Row 0: `[1]Pi [2]OpenCode [3]Agy`; row 1: `[4]Claude [5]Codex [t]Term`.
        assert_eq!(agents_sidebar_hit(&app, 0, 1), AgentsSidebarHit::Launch(AgentHarness::Pi));
        assert_eq!(agents_sidebar_hit(&app, 0, 0), AgentsSidebarHit::None);
        assert_eq!(
            agents_sidebar_hit(&app, 0, 7),
            AgentsSidebarHit::Launch(AgentHarness::OpenCode)
        );
        assert_eq!(
            agents_sidebar_hit(&app, 1, 20),
            AgentsSidebarHit::Launch(AgentHarness::Shell)
        );
        assert_eq!(agents_sidebar_hit(&app, 1, 28), AgentsSidebarHit::None);

        // The blocked indicator only exists while something is blocked.
        assert_eq!(agents_sidebar_hit(&app, AGENTS_BLOCKED_ROW, 1), AgentsSidebarHit::None);
        let id = add_agent(&mut app, AgentHarness::Pi, false);
        app.agent_manager.update_status(id, AgentStatus::Blocked);
        assert_eq!(agents_sidebar_hit(&app, AGENTS_BLOCKED_ROW, 1), AgentsSidebarHit::Blocked);
        assert_eq!(agents_sidebar_hit(&app, AGENTS_BLOCKED_ROW, 0), AgentsSidebarHit::None);

        // One workspace: row 4 is it, row 5 the AGENTS header, agents start at row 6.
        assert_eq!(agents_list_start_row(&app), 6);
        assert_eq!(agents_sidebar_hit(&app, 4, 3), AgentsSidebarHit::Workspace(0));
        assert_eq!(agents_sidebar_hit(&app, 5, 3), AgentsSidebarHit::None);
        assert_eq!(agents_sidebar_hit(&app, 6, 3), AgentsSidebarHit::Agent(0));
        assert_eq!(agents_sidebar_hit(&app, 7, 3), AgentsSidebarHit::None);

        // Overflow: a sliding window of four rows; the newest (active) workspace is in it.
        for n in 0..4 {
            app.agent_manager
                .create_workspace(format!("ws{n}"), PathBuf::from("."));
        }
        assert_eq!(agents_list_start_row(&app), 9);
        assert_eq!(agents_sidebar_hit(&app, 4, 3), AgentsSidebarHit::Workspace(1));
        assert_eq!(agents_sidebar_hit(&app, 7, 3), AgentsSidebarHit::Workspace(4));
        assert_eq!(agents_sidebar_hit(&app, 8, 3), AgentsSidebarHit::None);
    }

    fn ids(app: &TuiApp) -> Vec<u64> {
        app.agent_list().iter().map(|agent| agent.id).collect()
    }

    fn tab_hits(app: &TuiApp) -> Vec<TerminalTabHit> {
        terminal_tab_items(app, 80)
            .iter()
            .map(|item| item.hit)
            .collect()
    }

    fn hits_narrow(app: &TuiApp, width: usize) -> Vec<TerminalTabHit> {
        terminal_tab_items(app, width)
            .iter()
            .map(|item| item.hit)
            .collect()
    }

    #[test]
    fn terminal_tabs_list_only_the_active_workspace_agents_then_the_chip() {
        let mut app = agents_app();
        assert_eq!(
            tab_hits(&app),
            vec![TerminalTabHit::NewTerminal],
            "no agents: only the [+] chip, no [Shell] tab"
        );

        let first = add_agent(&mut app, AgentHarness::Pi, false);
        let second = add_agent(&mut app, AgentHarness::Claude, false);
        assert_eq!(
            tab_hits(&app),
            vec![
                TerminalTabHit::Agent(first),
                TerminalTabHit::Agent(second),
                TerminalTabHit::NewTerminal,
            ]
        );
        let items = terminal_tab_items(&app, 80);
        assert_eq!(items[0].start, 0);
        assert_eq!(items[1].start, items[0].width);
        assert_eq!(
            terminal_tab_hit(&app, 80, items[1].start),
            Some(TerminalTabHit::Agent(second))
        );
        let chip = items.last().expect("[+] chip").clone();
        assert_eq!(
            terminal_tab_hit(&app, 80, chip.start),
            Some(TerminalTabHit::NewTerminal)
        );
        // Narrow header: agent tabs are dropped for width, the [+] chip stays.
        assert_eq!(
            hits_narrow(&app, items[0].width + chip.width),
            vec![TerminalTabHit::Agent(first), TerminalTabHit::NewTerminal]
        );
    }

    #[test]
    fn terminal_tabs_show_only_the_active_workspaces_agents() {
        let mut app = agents_app();
        let home = app.agent_manager.active_workspace_id().expect("workspace");
        let pi = add_agent(&mut app, AgentHarness::Pi, false);
        app.agent_manager.create_workspace("other", PathBuf::from("."));
        let claude = add_agent(&mut app, AgentHarness::Claude, false);

        assert_eq!(
            tab_hits(&app),
            vec![TerminalTabHit::Agent(claude), TerminalTabHit::NewTerminal],
            "the Pi agent of the other workspace is not a tab here"
        );
        app.switch_agent_workspace(home);
        assert_eq!(
            tab_hits(&app),
            vec![TerminalTabHit::Agent(pi), TerminalTabHit::NewTerminal]
        );
    }

    #[test]
    fn terminal_tabs_fall_back_to_the_shell_tab_without_a_workspace() {
        let mut app = agents_app();
        let ids_now: Vec<u64> = app.agent_manager.workspaces().iter().map(|ws| ws.id).collect();
        for id in ids_now {
            app.agent_manager.remove_workspace(id);
        }
        assert!(app.agent_manager.active_workspace_id().is_none());
        assert_eq!(
            tab_hits(&app),
            vec![TerminalTabHit::Shell, TerminalTabHit::NewTerminal]
        );
    }

    #[test]
    fn agent_list_puts_the_active_workspace_first_and_hit_tests_every_row() {
        let mut app = agents_app();
        let home = app.agent_manager.active_workspace_id().expect("workspace");
        let pi = add_agent(&mut app, AgentHarness::Pi, false);
        let opencode = add_agent(&mut app, AgentHarness::OpenCode, false);
        let other = app.agent_manager.create_workspace("other", PathBuf::from("."));
        let claude = add_agent(&mut app, AgentHarness::Claude, true);
        // A plain Terminal in the same workspace must never appear in the Agents list.
        let _terminal = add_agent(&mut app, AgentHarness::Shell, false);
        assert_eq!(ids(&app), vec![claude, pi, opencode]);
        app.switch_agent_workspace(home);
        assert_eq!(ids(&app), vec![pi, opencode, claude]);
        assert_eq!(app.agents_item_count(), 3);

        // Two workspace rows, so the agent list starts at row 7 and covers every agent.
        assert_eq!(agents_list_start_row(&app), 7);
        assert_eq!(agents_sidebar_hit(&app, 7, 3), AgentsSidebarHit::Agent(0));
        assert_eq!(agents_sidebar_hit(&app, 8, 3), AgentsSidebarHit::Agent(1));
        assert_eq!(agents_sidebar_hit(&app, 9, 3), AgentsSidebarHit::Agent(2));
        assert_eq!(agents_sidebar_hit(&app, 10, 3), AgentsSidebarHit::None);

        // Clicking the foreign agent switches to its workspace and shows its PTY.
        app.handle_agents_row_click(9, 3, Rect::new(0, 0, 28, 30));
        assert_eq!(app.agent_manager.active_workspace_id(), Some(other));
        assert_eq!(app.active_agent_terminal, Some(claude));
        assert_eq!(app.focus, FocusPane::Terminal);
        assert_eq!(app.agents_selected, 0, "selection follows the agent into the active list");

        // The same through the keyboard: Enter on a foreign row.
        app.switch_agent_workspace(home);
        app.focus = FocusPane::Sidebar;
        app.agents_selected = 2;
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.agent_manager.active_workspace_id(), Some(other));
        assert_eq!(app.active_agent_terminal, Some(claude));
    }

    #[test]
    fn default_agent_names_are_numbered_per_workspace() {
        let mut app = agents_app();
        let ws = app.agent_manager.active_workspace_id().expect("workspace");
        assert_eq!(app.default_agent_name(ws, AgentHarness::Pi), "Pi");
        add_agent(&mut app, AgentHarness::Pi, false);
        assert_eq!(app.default_agent_name(ws, AgentHarness::Pi), "Pi #2");
        app.agent_manager.add_agent(ws, AgentHarness::Pi, PathBuf::from("."));
        assert_eq!(app.default_agent_name(ws, AgentHarness::Pi), "Pi #3");
        assert_eq!(app.default_agent_name(ws, AgentHarness::Shell), "Terminal");
    }

    #[test]
    fn launch_keys_prefill_the_name_and_enter_creates_with_the_typed_name() {
        let mut app = agents_app();
        // Esc cancels: nothing starts.
        press(&mut app, KeyCode::Char('1'));
        assert_eq!(prompt_value(&app).as_deref(), Some("Pi"));
        press(&mut app, KeyCode::Esc);
        assert!(app.explorer_prompt.is_none());
        assert_eq!(app.focus, FocusPane::Sidebar);
        assert!(app.agent_manager.agents().is_empty());
        assert!(app.agent_terminals.is_empty());

        // A typed name replaces the default and is applied.
        press(&mut app, KeyCode::Char('t'));
        clear_prompt(&mut app);
        type_text(&mut app, "  Review  ");
        press(&mut app, KeyCode::Enter);
        let agents = app.agent_manager.agents().to_vec();
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].name, "Review", "typed name is trimmed and applied");
        assert_eq!(agents[0].harness, AgentHarness::Shell);
        assert!(app.agent_terminals.contains_key(&agents[0].id));
        assert_eq!(app.focus, FocusPane::Terminal);

        // A blank name keeps the auto-assigned default.
        back_to_sidebar(&mut app);
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(prompt_value(&app).as_deref(), Some("Terminal"));
        clear_prompt(&mut app);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.agent_manager.agents()[1].name, "Terminal");

        // The default is numbered once the workspace already has that name.
        back_to_sidebar(&mut app);
        press(&mut app, KeyCode::Char('t'));
        assert_eq!(prompt_value(&app).as_deref(), Some("Terminal #2"));
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.agent_manager.agents()[2].name, "Terminal #2");
        assert_eq!(app.agent_manager.agents().len(), 3);
    }

    #[test]
    fn r_renames_the_selected_agent_and_blank_or_escape_keep_the_name() {
        let mut app = agents_app();
        add_agent(&mut app, AgentHarness::Pi, false);
        let claude = add_agent(&mut app, AgentHarness::Claude, false);
        app.agents_selected = 1;
        let name_of = |app: &TuiApp, id: u64| {
            app.agent_manager
                .agents()
                .iter()
                .find(|a| a.id == id)
                .map(|a| a.name.clone())
        };

        press(&mut app, KeyCode::Char('r'));
        assert_eq!(app.focus, FocusPane::ExplorerPrompt);
        assert_eq!(prompt_value(&app).as_deref(), Some("Claude"), "pre-filled");
        clear_prompt(&mut app);
        type_text(&mut app, "Build");
        press(&mut app, KeyCode::Enter);
        assert_eq!(name_of(&app, claude).as_deref(), Some("Build"));
        assert_eq!(app.focus, FocusPane::Sidebar);
        assert!(app.explorer_prompt.is_none());

        // Blank is rejected.
        press(&mut app, KeyCode::Char('r'));
        clear_prompt(&mut app);
        press(&mut app, KeyCode::Enter);
        assert_eq!(name_of(&app, claude).as_deref(), Some("Build"));
        assert_eq!(app.notice.as_deref(), Some("Agent name cannot be empty"));

        // Esc cancels.
        press(&mut app, KeyCode::Char('N'));
        clear_prompt(&mut app);
        type_text(&mut app, "Nope");
        press(&mut app, KeyCode::Esc);
        assert_eq!(name_of(&app, claude).as_deref(), Some("Build"));
        assert_eq!(app.focus, FocusPane::Sidebar);

        // The first row renames the Pi agent independently.
        app.agents_selected = 0;
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(prompt_value(&app).as_deref(), Some("Pi"));
        press(&mut app, KeyCode::Esc);
    }

    #[test]
    fn renamed_agent_is_saved_to_the_session_file() {
        let path = std::env::temp_dir().join(format!(
            "fastide-tui-agent-rename-{}.conf",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut app = TuiApp::new_with_session_path(Vec::new(), Some(path.clone()));
        app.sidebar_open = true;
        app.sidebar_tab = SidebarTab::Agents;
        app.focus = FocusPane::Sidebar;
        let ws = app.agent_manager.active_workspace_id().expect("workspace");
        app.agent_manager
            .add_agent(ws, AgentHarness::Pi, PathBuf::from("."));

        press(&mut app, KeyCode::Char('r'));
        clear_prompt(&mut app);
        type_text(&mut app, "Build");
        press(&mut app, KeyCode::Enter);

        let saved = TuiSessionState::load_from(&path).expect("session file written");
        let names: Vec<&str> = saved
            .agent_state
            .sessions
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, ["Build"]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn new_agent_workspace_palette_creates_a_workspace_for_the_chosen_folder() {
        let mut app = agents_app();
        let dir = std::env::temp_dir().join(format!("fastide-agent-ws-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create test folder");
        let before = app.agent_manager.workspaces().len();

        app.open_new_agent_workspace_palette();
        assert_eq!(app.palette_mode, PaletteMode::NewAgentWorkspace);
        assert_eq!(app.focus, FocusPane::Palette);
        app.palette_query.set_text(dir.display().to_string());
        press(&mut app, KeyCode::Enter);

        let name = dir.file_name().expect("folder name").to_string_lossy().into_owned();
        let ws = app.agent_manager.active_workspace().expect("new workspace is active");
        assert_eq!(ws.cwd, dir);
        assert_eq!(ws.name, name);
        assert_eq!(app.agent_manager.workspaces().len(), before + 1);
        assert_eq!(app.agents_selected, 0);
        assert_ne!(app.focus, FocusPane::Palette);
        assert_eq!(
            app.notice.as_deref(),
            Some(format!("Created agent workspace {name}").as_str())
        );
        std::fs::remove_dir_all(&dir).expect("remove test folder");
    }

    #[test]
    fn n_renames_the_active_agent_workspace_inline() {
        let mut app = agents_app();
        let ws = app.agent_manager.create_workspace("alpha", PathBuf::from("."));
        let name_of = |app: &TuiApp| {
            app.agent_manager
                .workspaces()
                .iter()
                .find(|w| w.id == ws)
                .map(|w| w.name.clone())
        };

        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.focus, FocusPane::ExplorerPrompt);
        let prompt = app.explorer_prompt.as_ref().expect("rename prompt");
        assert!(matches!(
            prompt.kind,
            ExplorerPromptKind::RenameAgentWorkspace { workspace_id } if workspace_id == ws
        ));
        assert_eq!(prompt.value.as_str(), "alpha", "pre-filled with the name");

        // A blank name is rejected: the workspace keeps its name.
        for _ in 0..5 {
            press(&mut app, KeyCode::Backspace);
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(name_of(&app).as_deref(), Some("alpha"));
        assert_eq!(app.focus, FocusPane::Sidebar);

        press(&mut app, KeyCode::Char('n'));
        for _ in 0..5 {
            press(&mut app, KeyCode::Backspace);
        }
        for c in "beta".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(name_of(&app).as_deref(), Some("beta"));
        assert!(app.explorer_prompt.is_none());
        assert_eq!(app.focus, FocusPane::Sidebar);
    }

    #[test]
    fn brackets_cycle_workspaces_and_the_window_slides_with_the_active_one() {
        let mut app = agents_app();
        // The app starts with its own workspace; add five more for six in total.
        let mut ids: Vec<u64> = app.agent_manager.workspaces().iter().map(|ws| ws.id).collect();
        for n in 0..5 {
            ids.push(app.agent_manager.create_workspace(format!("ws{n}"), PathBuf::from(".")));
        }
        assert_eq!(ids.len(), 6);
        // Creating an agent makes its workspace active, so select ws0 again afterwards.
        let agent = app.agent_manager.add_agent(ids[1], AgentHarness::Pi, PathBuf::from("."));
        app.agent_terminals.insert(agent, shell(6, 30));
        app.agent_manager.select_workspace(ids[0]);
        assert_eq!(app.visible_agent_workspace_indices(), vec![0, 1, 2, 3]);

        for (step, &id) in ids.iter().enumerate().skip(1) {
            press(&mut app, KeyCode::Char(']'));
            assert_eq!(app.agent_manager.active_workspace_id(), Some(id));
            assert!(app.visible_agent_workspace_indices().contains(&step));
        }
        assert_eq!(app.visible_agent_workspace_indices(), vec![2, 3, 4, 5]);

        // Visible rows hit-test to their exact workspace index; the list header is below.
        let first_row = AGENTS_WS_FIRST_ROW;
        assert_eq!(agents_sidebar_hit(&app, first_row, 3), AgentsSidebarHit::Workspace(2));
        assert_eq!(agents_sidebar_hit(&app, first_row + 3, 3), AgentsSidebarHit::Workspace(5));
        assert_eq!(agents_sidebar_hit(&app, first_row + 4, 3), AgentsSidebarHit::None);

        // Clicking a visible row switches to that exact workspace.
        let rect = Rect::new(0, 0, 28, 30);
        app.handle_agents_row_click(first_row, 3, rect);
        assert_eq!(app.agent_manager.active_workspace_id(), Some(ids[2]));

        // Wrap-around in both directions.
        press(&mut app, KeyCode::Char('['));
        press(&mut app, KeyCode::Char('['));
        assert_eq!(app.agent_manager.active_workspace_id(), Some(ids[0]));
        assert_eq!(app.visible_agent_workspace_indices(), vec![0, 1, 2, 3]);
        press(&mut app, KeyCode::Char('['));
        assert_eq!(app.agent_manager.active_workspace_id(), Some(ids[5]));
        press(&mut app, KeyCode::Char(']'));
        assert_eq!(app.agent_manager.active_workspace_id(), Some(ids[0]));

        // Stepping onto ws1 shows its live agent and resets the agent selection.
        app.agents_selected = 4;
        press(&mut app, KeyCode::Char(']'));
        assert_eq!(app.agent_manager.active_workspace_id(), Some(ids[1]));
        assert_eq!(app.active_agent_terminal, Some(agent));
        assert_eq!(app.agents_selected, 0);

        // The `[w]+` header control opens the folder picker.
        let header = agents_ws_header(&app);
        let col = header.find(AGENTS_WS_NEW_LABEL).expect("[w]+ in header");
        app.handle_agents_row_click(AGENTS_WS_FIRST_ROW - 1, col as u16, rect);
        assert_eq!(app.palette_mode, PaletteMode::NewAgentWorkspace);
        assert_eq!(app.focus, FocusPane::Palette);
    }

    fn prompt_value(app: &TuiApp) -> Option<String> {
        app.explorer_prompt
            .as_ref()
            .map(|p| p.value.as_str().to_string())
    }

    fn clear_prompt(app: &mut TuiApp) {
        let len = prompt_value(app).map_or(0, |v| v.chars().count());
        for _ in 0..len {
            press(app, KeyCode::Backspace);
        }
    }

    fn type_text(app: &mut TuiApp, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    /// Focus returns to the sidebar, as it does after a launch, so the next key reaches it.
    fn back_to_sidebar(app: &mut TuiApp) {
        app.focus = FocusPane::Sidebar;
    }

    #[test]
    fn t_and_the_new_terminal_chip_open_terminals_in_the_active_workspace() {
        let mut app = agents_app();
        let ws = app.agent_manager.active_workspace_id().expect("workspace");

        press(&mut app, KeyCode::Char('t'));
        press(&mut app, KeyCode::Enter);
        let first = {
            let agents = app.active_workspace_agents();
            assert_eq!(agents.len(), 1, "`t` starts one Terminal");
            assert_eq!(agents[0].harness, AgentHarness::Shell);
            assert_eq!(agents[0].harness.label(), "Terminal");
            assert_eq!(agents[0].workspace_id, ws);
            agents[0].id
        };
        assert_eq!(app.active_agent_terminal, Some(first));
        assert!(app.agent_terminals.contains_key(&first), "the Terminal has a live PTY");
        assert_eq!(app.focus, FocusPane::Terminal);

        // The [+] chip at the end of the header asks for a name, then opens another Terminal
        // in the same workspace. From a hidden sidebar it shows the Agents sidebar.
        let chip = terminal_tab_items(&app, 80).pop().expect("[+] chip");
        assert_eq!(chip.hit, TerminalTabHit::NewTerminal);
        assert_eq!(
            terminal_tab_hit(&app, 80, chip.start),
            Some(TerminalTabHit::NewTerminal)
        );
        app.sidebar_tab = SidebarTab::Explorer;
        app.switch_terminal_tab(TerminalTabHit::NewTerminal);
        assert_eq!(app.sidebar_tab, SidebarTab::Agents);
        assert_eq!(app.focus, FocusPane::ExplorerPrompt);
        assert_eq!(prompt_value(&app).as_deref(), Some("Terminal #2"));
        press(&mut app, KeyCode::Enter);

        let agents = app.active_workspace_agents();
        assert_eq!(agents.len(), 2);
        assert!(agents
            .iter()
            .all(|a| a.harness == AgentHarness::Shell && a.workspace_id == ws));
        assert_eq!(app.active_agent_terminal, Some(agents[1].id));
    }
}

#[cfg(test)]
mod update_tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn sample_update() -> UpdateInfo {
        UpdateInfo {
            release_repo: "espartacoparra/fastide".to_string(),
            current_tag: "v0.1.0-build.1".to_string(),
            latest_tag: "v0.1.0-build.2".to_string(),
            asset_name: "fastide-linux-x86_64.tar.gz".to_string(),
            asset_url: "https://github.com/espartacoparra/fastide/releases/download/v0.1.0-build.2/fastide-linux-x86_64.tar.gz".to_string(),
            checksums_url: Some("https://github.com/espartacoparra/fastide/releases/download/v0.1.0-build.2/SHA256SUMS.txt".to_string()),
            summary: Some("Fix bug".to_string()),
            package_name: "fastide-tui".to_string(),
            bin_name: "fastide-tui".to_string(),
        }
    }

    #[test]
    fn update_button_click_hands_off_update_and_quits_without_dirty_tabs() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.layout_rects.tab_bar = Rect::new(0, 0, 80, 1);
        app.layout_rects.update_btn = Rect::new(60, 0, 16, 1);
        app.update_status = UpdateStatus::Available(sample_update());

        // A click left of the button is a normal tab click and must not start the update.
        app.handle_tab_bar_click(5);
        assert_eq!(app.update_status, UpdateStatus::Available(sample_update()));
        assert!(app.take_pending_update().is_none());

        app.handle_tab_bar_click(62);
        assert!(app.should_quit);
        assert_eq!(app.update_status, UpdateStatus::Updating);
        assert_eq!(app.take_pending_update(), Some(sample_update()));
        assert_eq!(app.take_pending_update(), None);
    }

    #[test]
    fn cancelling_quit_confirmation_restores_available_update() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(app.active_editor().unwrap().is_dirty());
        app.update_status = UpdateStatus::Available(sample_update());

        app.execute_command("app.installUpdate");
        assert_eq!(app.focus, FocusPane::ConfirmClose);
        assert!(!app.should_quit);
        assert_eq!(app.update_status, UpdateStatus::Updating);

        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusPane::Editor);
        assert_eq!(app.update_status, UpdateStatus::Available(sample_update()));
        assert!(app.take_pending_update().is_none());
        assert!(!app.should_quit);
    }

    #[test]
    fn background_failure_keeps_known_update_while_manual_results_report() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.update_status = UpdateStatus::Available(sample_update());
        assert!(app.notice.is_none());

        app.update_check_in_flight = true;
        app.update_tx
            .send((false, Err("offline".to_string())))
            .unwrap();
        app.tick(1);
        assert!(!app.update_check_in_flight);
        assert_eq!(app.update_status, UpdateStatus::Available(sample_update()));
        assert!(app.notice.is_none());

        app.update_tx
            .send((true, Err("offline".to_string())))
            .unwrap();
        app.tick(2);
        assert_eq!(app.update_status, UpdateStatus::Available(sample_update()));
        assert_eq!(app.notice.as_deref(), Some("Update check failed: offline"));

        app.update_tx
            .send((true, Ok(UpdateCheckOutcome::UpToDate)))
            .unwrap();
        app.tick(3);
        assert_eq!(app.update_status, UpdateStatus::UpToDate);
        assert_eq!(app.notice.as_deref(), Some("fastIde TUI is up to date"));
    }

    #[test]
    fn available_update_renders_right_aligned_button_with_hit_rect() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.update_status = UpdateStatus::Available(sample_update());

        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|f| crate::ui::draw(f, &mut app)).unwrap();

        let tab_bar = app.layout_rects.tab_bar;
        let btn = app.layout_rects.update_btn;
        assert_eq!(tab_bar.height, 1);
        assert_eq!(btn.y, tab_bar.y);
        assert_eq!(
            btn.x + btn.width,
            tab_bar.x + tab_bar.width,
            "update button must be right-aligned"
        );

        let buf = terminal.backend().buffer();
        let row: String = (btn.x..btn.x + btn.width)
            .map(|x| {
                let idx = btn.y as usize * buf.area.width as usize + x as usize;
                buf.content()[idx].symbol()
            })
            .collect();
        assert!(
            row.contains("Update v0.1.0-build.2"),
            "button row was {row:?}"
        );

        app.update_status = UpdateStatus::UpToDate;
        terminal.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        assert_eq!(app.layout_rects.update_btn, Rect::default());
    }

    #[test]
    fn explorer_reveal_keeps_scroll_when_row_is_already_visible() {
        assert_eq!(scroll_for_revealed_row(8, 12, 20), 8);
        assert_eq!(scroll_for_revealed_row(8, 8, 20), 8);
        assert_eq!(scroll_for_revealed_row(8, 27, 20), 8);
        assert_eq!(scroll_for_revealed_row(8, 3, 20), 0);
        assert_eq!(scroll_for_revealed_row(8, 35, 20), 31);
    }

    #[test]
    fn git_display_rows_groups_staged_and_unstaged_with_section_headers() {
        let mut app = TuiApp::new(vec![]);
        app.git_status.staged = vec![git::GitEntry {
            code: 'M',
            path: "src/main.rs".to_string(),
            orig_path: None,
        }];
        app.git_status.unstaged = vec![
            git::GitEntry {
                code: '?',
                path: "src/new.rs".to_string(),
                orig_path: None,
            },
            git::GitEntry {
                code: 'D',
                path: "src/old.rs".to_string(),
                orig_path: None,
            },
        ];
        let rows = app.git_display_rows();
        assert_eq!(rows.len(), 5);
        assert!(matches!(
            &rows[0],
            GitDisplayRow::SectionHeader { title, staged: true } if title == "STAGED (1)"
        ));
        assert!(matches!(
            &rows[1],
            GitDisplayRow::File { flat_idx: 0, staged: true, .. }
        ));
        assert!(matches!(
            &rows[2],
            GitDisplayRow::SectionHeader { title, staged: false } if title == "CHANGES (2)"
        ));
        assert!(matches!(
            &rows[3],
            GitDisplayRow::File { flat_idx: 1, staged: false, .. }
        ));
        assert!(matches!(
            &rows[4],
            GitDisplayRow::File { flat_idx: 2, staged: false, .. }
        ));
    }

    #[test]
    fn extract_terminal_selection_reads_single_and_multiline_ranges() {
        let mk_span = |col: u16, text: &str| terminal::TermSpan {
            col,
            cols: text.chars().count() as u16,
            text: text.to_string(),
            fg: None,
            bg: None,
            bold: false,
            italic: false,
            underline: false,
            is_ascii: true,
        };
        let screen = terminal::TermScreen {
            rows: vec![
                vec![mk_span(0, "hello world   ")],
                vec![mk_span(0, "second line")],
            ],
            cursor: (0, 0),
            scrollback: 0,
            viewport_top: 0,
        };
        // Forward single-line selection
        assert_eq!(extract_terminal_selection(&screen, (0, 6), (0, 10)), "world");
        // Reversed multi-line selection
        assert_eq!(
            extract_terminal_selection(&screen, (1, 5), (0, 6)),
            "world\nsecond"
        );
    }

    #[test]
    fn ctrl_shift_b_and_w_bypass_terminal_and_switch_sessions_and_workspaces() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        let ws_a = app
            .agent_manager
            .create_workspace("alpha", PathBuf::from("/tmp/alpha"));
        let ws_b = app
            .agent_manager
            .create_workspace("beta", PathBuf::from("/tmp/beta"));
        let a1 = app.agent_manager.add_agent(
            ws_a,
            workspace::AgentHarness::Shell,
            PathBuf::from("/tmp/alpha"),
        );
        app.agent_manager.rename_agent(a1, "api");
        let b1 = app.agent_manager.add_agent(
            ws_b,
            workspace::AgentHarness::Claude,
            PathBuf::from("/tmp/beta"),
        );
        app.agent_manager.rename_agent(b1, "bot");
        app.agent_manager.select_workspace(ws_a);
        app.agent_manager.select_agent(a1);
        app.terminal_open = true;
        app.focus = FocusPane::Terminal;

        // Ctrl+Shift+B bypasses PTY and opens SwitchTerminal.
        let ctrl_shift_b = KeyEvent::new(
            KeyCode::Char('B'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        app.handle_key(ctrl_shift_b);
        assert_eq!(app.focus, FocusPane::Palette);
        assert_eq!(app.palette_mode, PaletteMode::SwitchTerminal);
        assert_eq!(app.filtered_palette_items().len(), 2);

        // Escape restores Terminal focus.
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusPane::Terminal);

        // Open SwitchTerminal again, filter for "bot", confirm -> selects b1 & ws_b.
        app.handle_key(ctrl_shift_b);
        for ch in "bot".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.agent_manager.active_agent_id(), Some(b1));
        assert_eq!(app.agent_manager.active_workspace_id(), Some(ws_b));

        // Ctrl+Shift+W bypasses PTY and opens SwitchWorkspace, filtering "alpha" switches to ws_a.
        app.focus = FocusPane::Terminal;
        let ctrl_shift_w = KeyEvent::new(
            KeyCode::Char('W'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        app.handle_key(ctrl_shift_w);
        assert_eq!(app.focus, FocusPane::Palette);
        assert_eq!(app.palette_mode, PaletteMode::SwitchWorkspace);
        for ch in "alpha".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.agent_manager.active_workspace_id(), Some(ws_a));
    }
}
