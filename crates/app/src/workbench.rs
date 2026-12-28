use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use ::commands::CommandRegistry;
use git::GitRepo;
use gpui::{
    div, img, prelude::FluentBuilder, px, rgb, AnyElement, AppContext, ClipboardItem, Context, CursorStyle, Decorations,
    Entity, FocusHandle, Focusable, Image, ImageFormat, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Render,
    ResizeEdge, ScrollDelta, ScrollEvent, StatefulInteractiveElement, Styled, Window,
    WindowControlArea,
};
use keymap::{KeyChord, Keymap, KeymapResolver, Preset, ResolveOutcome};
use lsp_client::{
    is_eslint_language, server_key_for_language, CompletionItem, Diagnostic, DiagnosticSeverity,
    LspClient,
};
use syntax::DocumentSymbol;
use terminal::TerminalSession;
use theme::Theme;
use workspace::{AgentHarness, AgentManagerState, FileTree, SearchMatch, WorkspaceWatcher};

use crate::editor::font::font_choices;
use crate::editor::{EditorEvent, EditorView};
use crate::icons;
use crate::theme::{hsla, TabStyle, UiMetrics, UiStyle, UiTokens};
use crate::updater::{self, UpdateCheckOutcome, UpdateInfo, UpdateStatus};

mod agents_panel;
mod close_confirm;
mod commands;
mod lsp;
mod palette;
mod text_input;
use text_input::{TextInputOutcome, TextInputState};
mod git_panel;
pub(crate) mod layout;
mod session;
mod settings;
mod terminal_panel;
mod tutorial;

use close_confirm::CloseConfirmDialog;
use git_panel::{GitDiffView, RepoState};
use layout::{LayoutConfig, PanelSlot, TerminalSlot};
use session::SessionState;
use settings::Settings;
use terminal_panel::TerminalLayout;
use tutorial::{TutorialLang, TutorialState};

const ACTIVITY_BAR_WIDTH: f32 = 48.0;
const RESIZE_HANDLE_SIZE: f32 = 5.0;
const TABS_BAR_HEIGHT: f32 = 35.0;
const MIN_SIDEBAR_WIDTH: f32 = 150.0;
const MAX_SIDEBAR_WIDTH: f32 = 520.0;
const MIN_TERMINAL_HEIGHT: f32 = 112.0;
const EXPLORER_VISIBLE_ROWS: usize = 45;
const MAX_LSP_SYNC_BYTES: usize = 2 * 1024 * 1024;
const MAX_CLOSED_TABS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeftPanel {
    Explorer,
    Search,
    Agents,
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
    GoToSymbol,
    RenameSymbol,
    Problems,
    OpenFolder,
    OpenFolderNewWindow,
    AddFolder,
    NewAgentWorkspace,
    RemoveFolder,
    PickProjectRoot,
    PickAgentHarness,
    SwitchTerminal,
    SwitchWorkspace,
    MoveToFolder,
    SaveAs,
    References,
    ThemePicker,
    UiStylePicker,
    FontPicker,
    LayoutPicker,
    GitBranch,
    GitCreateBranch,
    FileHistory,
    KeymapPreset,
    LanguagePicker,
    WslDistro,
    #[allow(dead_code)]
    Completion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputFocus {
    Editor,
    Terminal,
    GitCommit,
    GlobalSearch,
    GlobalReplace,
    FindQuery,
    ReplaceQuery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PendingRootAction {
    CreateFile,
    CreateFolder,
    OpenTerminal,
    NewTerminal,
    LaunchTerminalAgent,
    LaunchAgent,
}

#[derive(Debug, Clone)]
enum ExplorerPrompt {
    NewFile {
        parent: PathBuf,
        value: TextInputState,
    },
    NewFolder {
        parent: PathBuf,
        value: TextInputState,
    },
    Rename {
        target: PathBuf,
        value: TextInputState,
    },
    ImportTheme {
        value: TextInputState,
    },
    /// Inline rename of an agent workspace, started from the Agents sidebar.
    RenameAgentWorkspace {
        workspace_id: u64,
        value: TextInputState,
    },
    /// Name typed before a new terminal or agent is created in `pending.workspace_id`.
    NameNewAgent {
        pending: PendingAgentLaunch,
        value: TextInputState,
    },
    /// Name typed before a standalone terminal is spawned (no active agent workspace).
    NameNewTerminal {
        cwd: Option<PathBuf>,
        value: TextInputState,
    },
    /// Inline rename of an existing terminal or agent.
    RenameAgent {
        agent_id: u64,
        value: TextInputState,
    },
    /// Name confirmed before an existing agent restarts; pre-filled with its current name.
    RestartAgent {
        agent_id: u64,
        value: TextInputState,
    },
}

/// A terminal or agent launch waiting for its name from the inline prompt.
#[derive(Debug, Clone)]
struct PendingAgentLaunch {
    workspace_id: u64,
    harness: AgentHarness,
    cwd: PathBuf,
}

/// Top-level menu-bar entries, mirroring VS Code's classic menu layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuId {
    File,
    Edit,
    Selection,
    View,
    Go,
    Terminal,
    Help,
}

impl MenuId {
    const ALL: [MenuId; 7] = [
        MenuId::File,
        MenuId::Edit,
        MenuId::Selection,
        MenuId::View,
        MenuId::Go,
        MenuId::Terminal,
        MenuId::Help,
    ];

    fn label(self) -> &'static str {
        match self {
            MenuId::File => "File",
            MenuId::Edit => "Edit",
            MenuId::Selection => "Selection",
            MenuId::View => "View",
            MenuId::Go => "Go",
            MenuId::Terminal => "Terminal",
            MenuId::Help => "Help",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum MenuEntry {
    Item {
        label: &'static str,
        command: &'static str,
        accel: &'static str,
    },
    Separator,
}

/// Items for each menu. Every command here is already handled by
/// [`Workbench::execute_command`], so clicking a row behaves exactly like the
/// matching keybinding.
fn menu_entries(id: MenuId) -> &'static [MenuEntry] {
    match id {
        MenuId::File => &[
            MenuEntry::Item {
                label: "New Text File",
                command: "workbench.action.files.newUntitledFile",
                accel: "Ctrl+N",
            },
            MenuEntry::Item {
                label: "New Window",
                command: "workbench.action.newWindow",
                accel: "Ctrl+Shift+N",
            },
            MenuEntry::Item {
                label: "Open Folder...",
                command: "workbench.action.files.openFolder",
                accel: "Ctrl+K Ctrl+O",
            },
            MenuEntry::Item {
                label: "Open Folder in New Window...",
                command: "workbench.action.openFolderNewWindow",
                accel: "",
            },
            MenuEntry::Item {
                label: "Connect to WSL...",
                command: "workbench.action.connectWsl",
                accel: "",
            },
            MenuEntry::Item {
                label: "Add Folder to Workspace...",
                command: "workbench.action.addRootFolder",
                accel: "",
            },
            MenuEntry::Item {
                label: "Remove Folder from Workspace...",
                command: "workbench.action.removeRootFolder",
                accel: "",
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Save",
                command: "workbench.action.files.save",
                accel: "Ctrl+S",
            },
            MenuEntry::Item {
                label: "Save As...",
                command: "workbench.action.files.saveAs",
                accel: "Ctrl+Shift+S",
            },
            MenuEntry::Item {
                label: "Close Editor",
                command: "workbench.action.closeActiveEditor",
                accel: "Ctrl+W",
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Preferences: Settings (JSON)",
                command: "workbench.action.openSettingsJson",
                accel: "",
            },
            MenuEntry::Item {
                label: "Preferences: Color Theme",
                command: "workbench.action.selectTheme",
                accel: "",
            },
            MenuEntry::Item {
                label: "Preferences: Display Language",
                command: "workbench.action.selectLanguage",
                accel: "",
            },
            MenuEntry::Item {
                label: "Preferences: Keybindings",
                command: "workbench.action.openGlobalKeybindingsFile",
                accel: "",
            },
            MenuEntry::Item {
                label: "Select Keymap Preset",
                command: "workbench.action.selectKeymap",
                accel: "",
            },
        ],
        MenuId::Edit => &[
            MenuEntry::Item {
                label: "Undo",
                command: "undo",
                accel: "Ctrl+Z",
            },
            MenuEntry::Item {
                label: "Redo",
                command: "redo",
                accel: "Ctrl+Shift+Z",
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Cut",
                command: "editor.action.clipboardCutAction",
                accel: "Ctrl+X",
            },
            MenuEntry::Item {
                label: "Copy",
                command: "editor.action.clipboardCopyAction",
                accel: "Ctrl+C",
            },
            MenuEntry::Item {
                label: "Paste",
                command: "editor.action.clipboardPasteAction",
                accel: "Ctrl+V",
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Find",
                command: "actions.find",
                accel: "Ctrl+F",
            },
            MenuEntry::Item {
                label: "Replace",
                command: "editor.action.startFindReplaceAction",
                accel: "Ctrl+H",
            },
        ],
        MenuId::Selection => &[
            MenuEntry::Item {
                label: "Select All",
                command: "editor.action.selectAll",
                accel: "Ctrl+A",
            },
            MenuEntry::Item {
                label: "Expand Line Selection",
                command: "expandLineSelection",
                accel: "Ctrl+L",
            },
            MenuEntry::Item {
                label: "Add Selection to Next Find Match",
                command: "editor.action.addSelectionToNextFindMatch",
                accel: "Ctrl+D",
            },
        ],
        MenuId::View => &[
            MenuEntry::Item {
                label: "Show Explorer",
                command: "workbench.view.explorer",
                accel: "Ctrl+Shift+E",
            },
            MenuEntry::Item {
                label: "Show Search",
                command: "workbench.view.search",
                accel: "Ctrl+Shift+F",
            },
            MenuEntry::Item {
                label: "Show Source Control",
                command: "workbench.view.scm",
                accel: "Ctrl+Shift+G",
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Layout: Select Preset...",
                command: "workbench.action.selectLayout",
                accel: "",
            },
            MenuEntry::Item {
                label: "Layout: Customize...",
                command: "workbench.action.customizeLayout",
                accel: "",
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Toggle Sidebar",
                command: "workbench.action.toggleSidebarVisibility",
                accel: "Ctrl+B",
            },
            MenuEntry::Item {
                label: "Toggle Panel",
                command: "workbench.action.togglePanel",
                accel: "",
            },
            MenuEntry::Item {
                label: "Toggle Auxiliary Bar",
                command: "workbench.action.toggleAuxiliaryBar",
                accel: "Ctrl+Alt+B",
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Open Next Editor",
                command: "workbench.action.nextEditor",
                accel: "",
            },
            MenuEntry::Item {
                label: "Open Previous Editor",
                command: "workbench.action.previousEditor",
                accel: "",
            },
        ],
        MenuId::Go => &[
            MenuEntry::Item {
                label: "Go to File...",
                command: "workbench.action.quickOpen",
                accel: "Ctrl+P",
            },
            MenuEntry::Item {
                label: "Go to Line/Column...",
                command: "workbench.action.gotoLine",
                accel: "Ctrl+G",
            },
            MenuEntry::Item {
                label: "Go to Definition",
                command: "editor.action.revealDefinition",
                accel: "F12",
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Show All Commands",
                command: "workbench.action.showCommands",
                accel: "Ctrl+Shift+P",
            },
        ],
        MenuId::Terminal => &[
            MenuEntry::Item {
                label: "Launch Terminal...",
                command: "workbench.action.terminal.launch",
                accel: "Ctrl+T",
            },
            MenuEntry::Item {
                label: "New Terminal",
                command: "workbench.action.terminal.new",
                accel: "Ctrl+Shift+T",
            },
            MenuEntry::Item {
                label: "Launch Agent...",
                command: "agents.launch",
                accel: "Ctrl+J",
            },
            MenuEntry::Item {
                label: "Toggle Terminal",
                command: "workbench.action.terminal.toggleTerminal",
                accel: "Ctrl+:",
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Kill Terminal",
                command: "workbench.action.terminal.kill",
                accel: "",
            },
        ],
        MenuId::Help => &[
            MenuEntry::Item {
                label: "Start Interactive Tutorial",
                command: "workbench.action.startTutorial",
                accel: "",
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Show All Commands",
                command: "workbench.action.showCommands",
                accel: "Ctrl+Shift+P",
            },
            MenuEntry::Item {
                label: "Open Keybindings",
                command: "workbench.action.openGlobalKeybindingsFile",
                accel: "",
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: "Check for Updates",
                command: "workbench.action.checkForUpdates",
                accel: "",
            },
        ],
    }
}

pub struct Workbench {
    theme: Theme,
    theme_before_preview: Option<Theme>,
    pub(crate) ui_style: UiStyle,
    pub(crate) ui_style_before_preview: Option<UiStyle>,
    /// Live font family (`None` = System Default), applied to the workbench root.
    pub(crate) ui_font_family: Option<String>,
    /// System font family names discovered via GPUI at startup.
    pub(crate) available_font_families: Vec<String>,
    /// Family snapshot taken when the font picker opens; restored on cancel.
    pub(crate) font_before_preview: Option<Option<String>>,
    app_logo: Arc<Image>,
    settings: Settings,
    commands: CommandRegistry,
    keymap: Keymap,
    resolver: KeymapResolver,
    focus_handle: FocusHandle,
    tabs: Vec<Entity<EditorView>>,
    active_tab: usize,
    tabs_scroll: gpui::ScrollHandle,
    terminal_tabs_scroll: gpui::ScrollHandle,
    agent_tabs_scroll: gpui::ScrollHandle,
    split_editor: Option<Entity<EditorView>>,
    closed_tabs: Vec<PathBuf>,
    zen_restore: Option<(bool, bool, bool)>,
    editor_subs: HashMap<gpui::EntityId, gpui::Subscription>,
    // Phase 4: Explorer + watchers (one per workspace root)
    file_tree: Option<FileTree>,
    watchers: Vec<WorkspaceWatcher>,
    selected_tree_path: Option<PathBuf>,
    explorer_scroll_row: usize,
    explorer_prompt: Option<ExplorerPrompt>,
    explorer_context_menu: Option<(PathBuf, bool, bool, gpui::Point<gpui::Pixels>)>,
    explorer_clipboard: Option<(PathBuf, bool)>,
    editor_context_menu: Option<gpui::Point<gpui::Pixels>>,
    pending_root_action: Option<PendingRootAction>,
    move_source_path: Option<PathBuf>,
    // Phase 5: PTY terminal tabs
    terminals: Vec<TerminalSession>,
    active_terminal: usize,
    terminal_error: Option<String>,
    terminal_layout: Rc<Cell<Option<TerminalLayout>>>,
    // Phase 6: Multi-repo Git state, commit boxes, inline diff
    git_repos: Vec<RepoState>,
    active_git_repo: usize,
    git_loading: bool,
    workspace_gen: u64,
    git_diff: Option<GitDiffView>,
    git_diff_gen: u64,
    diff_open: bool,
    // Git Graph central view: commit log, selected commit's files, and the selected file's diff
    git_graph_open: bool,
    git_graph_loading: bool,
    git_graph_repo_root: Option<PathBuf>,
    git_graph_gen: u64,
    git_graph_commits: Vec<git::GitGraphCommit>,
    git_graph_selected: Option<usize>,
    git_graph_detail_gen: u64,
    git_graph_detail_loading: bool,
    git_graph_files: Vec<git::CommitFileChange>,
    git_graph_selected_file: Option<String>,
    git_graph_diff_rows: Vec<git::DiffRow>,
    git_init_feedback: Option<(String, bool)>,
    git_repo_context_menu: Option<(usize, gpui::Point<gpui::Pixels>)>,
    ignored_git_repos: HashSet<PathBuf>,
    // Native agents: workspaces and agent sessions, plus agent id -> index into `terminals`
    agent_manager: AgentManagerState,
    agent_terminals: HashMap<u64, usize>,
    // Optional toggleable LAN web bridge for viewing/interacting with agents from mobile/browser
    agent_web: Option<agent_web::AgentWebServer>,
    agent_web_error: Option<String>,
    agent_web_dirty: bool,
    agent_web_last_push: std::time::Instant,
    agent_web_last_clients: usize,
    agent_web_editor_fingerprint: u64,
    terminal_maximized: bool,
    left_maximized: bool,
    right_maximized: bool,
    // Phase 7: LSP clients by language ID
    lsp_clients: HashMap<String, LspClient>,
    lsp_attempted: HashSet<String>,
    trusted_workspaces: HashSet<PathBuf>,
    eslint_diags: HashMap<PathBuf, Vec<Diagnostic>>,
    completion_items: Vec<CompletionItem>,
    symbol_items: Vec<DocumentSymbol>,
    problem_items: Vec<(PathBuf, Diagnostic)>,
    reference_items: Vec<lsp_client::Location>,
    branch_items: Vec<String>,
    wsl_distros: Vec<workspace::wsl::WslDistro>,
    wsl_distros_loading: bool,
    wsl_distros_error: Option<String>,
    history_items: Vec<git::CommitEntry>,
    last_lsp_synced_version: u64,
    editor_font_scale: f32,
    // Phase 8: In-file Find/Replace & Global Search
    find_open: bool,
    find_with_replace: bool,
    find_case_sensitive: bool,
    find_whole_word: bool,
    find_regex: bool,
    find_query: TextInputState,
    replace_query: TextInputState,
    global_search_query: TextInputState,
    global_replace_query: TextInputState,
    global_search_regex: bool,
    global_search_results: Vec<SearchMatch>,
    // Layout & focus
    input_focus: InputFocus,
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
    palette_query: TextInputState,
    palette_selected: usize,
    palette_scroll: gpui::ScrollHandle,
    palette_folder_matches: Vec<PathBuf>,
    palette_folder_gen: u64,
    palette_query_is_dir: bool,
    quick_open_files: Vec<PathBuf>,
    quick_open_index_gen: u64,
    quick_open_index_dirty: bool,
    quick_open_indexing: bool,
    active_menu: Option<MenuId>,
    layout: LayoutConfig,
    layout_before_preview: Option<(LayoutConfig, bool, bool, bool)>,
    layout_modal_open: bool,
    tutorial: Option<TutorialState>,
    close_confirm: Option<CloseConfirmDialog>,
    allow_window_close: bool,
    update_status: UpdateStatus,
    pending_update_on_close: Option<UpdateInfo>,
    custom_themes: Vec<Theme>,
    notice: Option<String>,
}

impl Workbench {
    pub fn new(cli_paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut notice = None;

        let commands = CommandRegistry::with_builtins();
        let mut keymap = Keymap::from_preset(Preset::platform_default());
        if let Some(cfg_path) = user_config_path("keybindings.json") {
            match keymap.apply_file(&cfg_path) {
                Ok(report) if !report.warnings.is_empty() => {
                    notice = Some(format!(
                        "keybindings.json: {} warning(s)",
                        report.warnings.len()
                    ));
                }
                Err(err) => notice = Some(err),
                _ => {}
            }
        }

        let global_session = user_config_path("session.conf")
            .and_then(|p| SessionState::load_from(&p))
            .unwrap_or_default();

        let (mut workspace_roots, initial_files) = resolve_startup_paths(
            cli_paths,
            global_session.workspace.as_deref(),
            std::env::current_dir().ok(),
        );

        let workspace_root = workspace_roots.first().cloned();
        let saved_session = workspace_root
            .as_deref()
            .and_then(|ws| {
                user_config_path("session.conf")
                    .and_then(|p| p.parent().map(|d| session::workspace_session_path(d, ws)))
                    .and_then(|p| SessionState::load_from(&p))
            })
            .unwrap_or(global_session);
        let (settings, settings_warn) = Settings::load(
            user_config_path("settings.json").as_deref(),
            workspace_root.as_deref(),
        );
        if notice.is_none() {
            notice = settings_warn;
        }

        let mut custom_theme = None;
        // Phase 9: load optional VSCode theme override from ~/.config/fastide/theme.json
        if let Some(theme_path) = user_config_path("theme.json") {
            if theme_path.exists() {
                if let Ok(raw) = std::fs::read_to_string(&theme_path) {
                    match vscode_compat::load_color_theme(&raw) {
                        Ok(loaded) => custom_theme = Some(loaded),
                        Err(err) => {
                            if notice.is_none() {
                                notice = Some(err);
                            }
                        }
                    }
                }
            }
        }
        let custom_themes = load_custom_themes();
        let mut theme = resolve_startup_theme(
            &settings,
            saved_session.color_theme.as_deref(),
            custom_theme,
        );
        if theme.name == Theme::dark_plus().name {
            let wanted = if settings.color_theme_configured {
                Some(settings.color_theme.as_str())
            } else {
                saved_session.color_theme.as_deref()
            };
            if let Some(name) = wanted {
                if let Some(found) = custom_themes
                    .iter()
                    .find(|t| t.name.eq_ignore_ascii_case(name))
                {
                    theme = found.clone();
                }
            }
        }
        let same_workspace = match (
            workspace_root.as_deref(),
            saved_session.workspace.as_deref(),
        ) {
            (Some(a), Some(b)) => matches!(
                (a.canonicalize(), b.canonicalize()),
                (Ok(ca), Ok(cb)) if ca == cb
            ),
            _ => false,
        };
        if same_workspace {
            for extra in &saved_session.extra_workspaces {
                if extra.is_dir() {
                    let canonical = extra.canonicalize().unwrap_or_else(|_| extra.clone());
                    if !workspace_roots.iter().any(|r| r == &canonical) {
                        workspace_roots.push(canonical);
                    }
                }
            }
        }

        let mut file_tree = match workspace_root.as_deref() {
            Some(root) => match FileTree::open(root) {
                Ok(tree) => Some(tree),
                Err(err) => {
                    notice = Some(format!("Explorer error: {err}"));
                    None
                }
            },
            None => None,
        };
        if let Some(tree) = &mut file_tree {
            for extra in workspace_roots.iter().skip(1) {
                let _ = tree.add_root(extra);
            }
        }

        let mut tabs = Vec::new();
        let mut restored_active = 0usize;
        if initial_files.is_empty() {
            if same_workspace {
                for p in &saved_session.tabs {
                    if p.is_file() {
                        tabs.push(cx.new(|cx| {
                            let mut e = EditorView::new(Some(p.clone()), window, cx);
                            e.font_scale = saved_session.editor_font_scale;
                            e
                        }));
                    }
                }
                if !tabs.is_empty() {
                    restored_active = saved_session.active_tab.min(tabs.len() - 1);
                }
            }
            if tabs.is_empty() && file_tree.is_none() {
                tabs.push(cx.new(|cx| EditorView::new(None, window, cx)));
            }
        } else {
            for file in initial_files {
                tabs.push(cx.new(|cx| {
                    let mut e = EditorView::new(Some(file), window, cx);
                    e.font_scale = saved_session.editor_font_scale;
                    e
                }));
            }
        }

        let focus_handle = cx.focus_handle();
        if let Some(first) = tabs.first() {
            let editor_focus = first.read(cx).focus_handle(cx);
            window.focus(&editor_focus, cx);
        } else {
            window.focus(&focus_handle, cx);
        }

        // Background ticker: polls PTY dirty flag at ~125Hz (8ms) while a
        // terminal is visible, and backs off to 20Hz (50ms) when idle so we
        // don't flood the OS event loop (especially Win32's message queue).
        cx.spawn(async move |this, cx| {
            let mut sleep_ms: u64 = 50;
            let mut git_markers_ms: u64 = 0;
            let mut slow_poll_ms: u64 = 0;
            let mut reclaim_ms: u64 = 0;
            let mut update_check_ms: u64 = 0;
            let mut initial_update_checked = false;
            // Probe system monospace font in background so first paint never spawns fc-match.
            let font_changed = cx
                .background_executor()
                .spawn(async move { EditorView::resolve_mono_font_family_blocking() })
                .await;
            if font_changed {
                let _ = this.update(cx, |_, cx| cx.notify());
            }
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(sleep_ms))
                    .await;
                git_markers_ms = git_markers_ms.saturating_add(sleep_ms);
                slow_poll_ms = slow_poll_ms.saturating_add(sleep_ms);
                reclaim_ms = reclaim_ms.saturating_add(sleep_ms);
                update_check_ms = update_check_ms.saturating_add(sleep_ms);

                let run_git_markers = git_markers_ms >= 80;
                if run_git_markers {
                    git_markers_ms = 0;
                }
                let run_slow_poll = slow_poll_ms >= 320;
                if run_slow_poll {
                    slow_poll_ms = 0;
                }
                let run_reclaim = reclaim_ms >= 60_000;
                if run_reclaim {
                    reclaim_ms = 0;
                }
                let run_update_check = if !initial_update_checked {
                    if update_check_ms >= 3_000 {
                        initial_update_checked = true;
                        update_check_ms = 0;
                        true
                    } else {
                        false
                    }
                } else if update_check_ms >= 1_800_000 {
                    update_check_ms = 0;
                    true
                } else {
                    false
                };

                let next_sleep = this.update_in(cx, |wb, window, cx| {
                    wb.reap_exited_terminals(window, cx);
                    let mut changed = wb.sync_terminal_sizes_from_layout();
                    let mut term_dirty = false;
                    if wb.terminal_open || wb.agent_web.is_some() {
                        for term in &wb.terminals {
                            if term.take_dirty() {
                                term_dirty = true;
                                if wb.terminal_open {
                                    changed = true;
                                }
                            }
                        }
                    }
                    if run_reclaim {
                        crate::memory::reclaim_memory();
                    }
                    if run_update_check {
                        wb.check_for_updates(false, cx);
                    }
                    if run_git_markers {
                        if let Some(editor) = wb.tabs.get(wb.active_tab).cloned() {
                            if editor.update(cx, |e, cx| e.sync_live_git_markers(cx)) {
                                changed = true;
                            }
                        }
                        if let Some(split) = wb.split_editor.clone() {
                            if split.update(cx, |e, cx| e.sync_live_git_markers(cx)) {
                                changed = true;
                            }
                        }
                    }
                    if run_slow_poll {
                        // Agent status comes straight from PTY state; no subprocesses.
                        if wb.sync_agent_statuses() {
                            changed = true;
                        }
                        // Debounced live LSP did_change sync while typing for real-time diagnostics.
                        if let Some(editor) = wb.tabs.get(wb.active_tab).cloned() {
                            let ver = editor.read(cx).edit_version();
                            if ver != wb.last_lsp_synced_version {
                                wb.last_lsp_synced_version = ver;
                                let (path_opt, lang_id, text_opt) = {
                                    let v = editor.read(cx);
                                    let text = if v.buffer_len() <= MAX_LSP_SYNC_BYTES {
                                        Some(v.buffer_text())
                                    } else {
                                        None
                                    };
                                    (v.file_path().cloned(), v.language().lsp_id(), text)
                                };
                                let server_key = server_key_for_language(lang_id);
                                if let (Some(path), Some(text)) = (path_opt, text_opt) {
                                    if let Some(client) = wb.lsp_clients.get(server_key) {
                                        client.did_change(&path, &text);
                                    }
                                    if is_eslint_language(lang_id) {
                                        if let Some(eslint_client) = wb.lsp_clients.get("eslint") {
                                            eslint_client.did_change(&path, &text);
                                        }
                                    }
                                }
                            }
                        }
                        let mut any_overflow = false;
                        let mut dirty_paths = Vec::new();
                        for watcher in &wb.watchers {
                            if let Some(batch) = watcher.take_dirty_paths() {
                                if batch.overflow {
                                    any_overflow = true;
                                } else {
                                    dirty_paths.extend(batch.paths);
                                }
                            }
                        }
                        if any_overflow || !dirty_paths.is_empty() {
                            if let Some(tree) = &mut wb.file_tree {
                                tree.refresh();
                                wb.clamp_explorer_scroll();
                            }
                            wb.invalidate_quick_open_index(cx);
                            if any_overflow {
                                wb.refresh_git(cx);
                            } else {
                                wb.refresh_git_for_paths(&dirty_paths, cx);
                            }
                            changed = true;
                        }
                        let mut diag_changed = false;
                        for client in wb.lsp_clients.values() {
                            if client.take_diagnostics_dirty() {
                                diag_changed = true;
                            }
                        }
                        if diag_changed {
                            wb.sync_active_diagnostics(cx);
                            changed = true;
                        }
                    }
                    if wb.poll_agent_web(term_dirty || changed, window, cx) {
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                    if wb.terminal_open && !wb.terminals.is_empty() {
                        8
                    } else {
                        50
                    }
                });
                match next_sleep {
                    Ok(ms) => sleep_ms = ms,
                    Err(_) => break,
                }
            }
        })
        .detach();

        // Agent workspaces and sessions are restored only for the folder they were saved
        // with, mirroring how editor tabs are restored.
        let empty_agent_state = workspace::SavedAgentState::default();
        let saved_agent_state = if same_workspace {
            &saved_session.agent_state
        } else {
            &empty_agent_state
        };
        let mut agent_manager = AgentManagerState::from_saved(saved_agent_state);
        if let Some(tree) = &file_tree {
            let roots: Vec<(String, PathBuf)> = tree
                .roots()
                .iter()
                .map(|r| (agents_panel::workspace_display_name(r), r.clone()))
                .collect();
            agent_manager.sync_editor_roots(&roots);
        }

        let app_logo = Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/fastide.png").to_vec(),
        ));
        let mut wb = Self {
            theme,
            theme_before_preview: None,
            ui_style: UiStyle::from_id(&settings.ui_style),
            ui_style_before_preview: None,
            ui_font_family: settings.font_family.clone(),
            available_font_families: cx.text_system().all_font_names(),
            font_before_preview: None,
            app_logo,
            settings: settings.clone(),
            commands,
            keymap,
            resolver: KeymapResolver::new(),
            focus_handle,
            tabs,
            active_tab: restored_active,
            tabs_scroll: gpui::ScrollHandle::new(),
            terminal_tabs_scroll: gpui::ScrollHandle::new(),
            agent_tabs_scroll: gpui::ScrollHandle::new(),
            split_editor: None,
            closed_tabs: Vec::new(),
            zen_restore: None,
            editor_subs: HashMap::new(),
            file_tree,
            watchers: Vec::new(),
            selected_tree_path: None,
            explorer_scroll_row: 0,
            explorer_prompt: None,
            explorer_context_menu: None,
            explorer_clipboard: None,
            editor_context_menu: None,
            pending_root_action: None,
            move_source_path: None,
            terminals: Vec::new(),
            active_terminal: 0,
            terminal_error: None,
            terminal_layout: Rc::new(Cell::new(None)),
            git_repos: Vec::new(),
            active_git_repo: 0,
            git_loading: false,
            workspace_gen: 0,
            git_diff: None,
            git_diff_gen: 0,
            diff_open: false,
            git_graph_open: false,
            git_graph_loading: false,
            git_graph_repo_root: None,
            git_graph_gen: 0,
            git_graph_commits: Vec::new(),
            git_graph_selected: None,
            git_graph_detail_gen: 0,
            git_graph_detail_loading: false,
            git_graph_files: Vec::new(),
            git_graph_selected_file: None,
            git_graph_diff_rows: Vec::new(),
            git_init_feedback: None,
            git_repo_context_menu: None,
            ignored_git_repos: saved_session.ignored_git_repos.iter().cloned().collect(),
            agent_manager,
            agent_terminals: HashMap::new(),
            agent_web: None,
            agent_web_error: None,
            agent_web_dirty: false,
            agent_web_last_push: std::time::Instant::now(),
            agent_web_last_clients: 0,
            agent_web_editor_fingerprint: 0,
            terminal_maximized: false,
            left_maximized: false,
            right_maximized: false,
            lsp_clients: HashMap::new(),
            lsp_attempted: HashSet::new(),
            trusted_workspaces: load_trusted_workspaces(),
            eslint_diags: HashMap::new(),
            completion_items: Vec::new(),
            symbol_items: Vec::new(),
            problem_items: Vec::new(),
            reference_items: Vec::new(),
            branch_items: Vec::new(),
            wsl_distros: Vec::new(),
            wsl_distros_loading: false,
            wsl_distros_error: None,
            history_items: Vec::new(),
            last_lsp_synced_version: 0,
            editor_font_scale: saved_session.editor_font_scale,
            find_open: false,
            find_with_replace: false,
            find_case_sensitive: false,
            find_whole_word: false,
            find_regex: false,
            find_query: TextInputState::new(),
            replace_query: TextInputState::new(),
            global_search_query: TextInputState::new(),
            global_replace_query: TextInputState::new(),
            global_search_regex: false,
            global_search_results: Vec::new(),
            input_focus: InputFocus::Editor,
            left_open: saved_session.left_open,
            left_panel: LeftPanel::Explorer,
            left_width: saved_session.left_width,
            right_open: saved_session.right_open,
            right_width: saved_session.right_width,
            terminal_open: false, // Lazy-started on Ctrl+` (stays light at cold start!)
            terminal_height: saved_session.terminal_height,
            resizing: None,
            palette_open: false,
            palette_mode: PaletteMode::Commands,
            palette_query: TextInputState::new(),
            palette_selected: 0,
            palette_scroll: gpui::ScrollHandle::new(),
            palette_folder_matches: Vec::new(),
            palette_folder_gen: 0,
            palette_query_is_dir: false,
            quick_open_files: Vec::new(),
            quick_open_index_gen: 0,
            quick_open_index_dirty: true,
            quick_open_indexing: false,
            active_menu: None,
            layout: saved_session.layout,
            layout_before_preview: None,
            layout_modal_open: false,
            tutorial: if settings.show_welcome_tutorial {
                Some(TutorialState::new(
                    TutorialLang::from_code(&settings.tutorial_language),
                    false,
                ))
            } else {
                None
            },
            close_confirm: None,
            allow_window_close: false,
            update_status: UpdateStatus::Idle,
            pending_update_on_close: None,
            custom_themes,
            notice,
        };
        for editor in wb.tabs.clone() {
            wb.apply_settings_to_editor(&editor, cx);
            wb.subscribe_editor(&editor, cx);
        }
        let initial_roots: Vec<PathBuf> = wb
            .file_tree
            .as_ref()
            .map(|t| t.roots().to_vec())
            .unwrap_or_default();
        if let Some((first, extras)) = initial_roots.split_first() {
            wb.start_background_workspace_load(first.clone(), cx);
            for extra in extras {
                wb.start_background_extra_root_load(extra.clone(), cx);
            }
            wb.refresh_quick_open_index(cx);
        }
        wb.sync_layout_visibility();
        wb.restore_agent_sessions(window, cx);
        wb.refresh_active_editor_decorations(cx);
        wb.sync_title(window, cx);
        wb.focus_active_editor(window, cx);
        wb.save_session(cx);
        cx.observe_window_activation(window, |wb, window, cx| {
            if window.is_window_active() && !wb.focus_handle.contains_focused(window, cx) {
                wb.restore_previous_focus(window, cx);
            }
        })
        .detach();
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            entity
                .update(cx, |wb, cx| wb.request_close_window(window, cx))
                .unwrap_or(true)
        });
        wb
    }

    fn save_session(&self, cx: &Context<Self>) {
        let Some(path) = user_config_path("session.conf") else {
            return;
        };
        let extra_workspaces = self
            .file_tree
            .as_ref()
            .map(|t| {
                t.roots()
                    .iter()
                    .skip(1)
                    .map(|p| p.canonicalize().unwrap_or_else(|_| p.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let workspace = self
            .workspace_dir()
            .map(|p| p.canonicalize().unwrap_or_else(|_| p.to_path_buf()));
        let state = SessionState {
            workspace: workspace.clone(),
            extra_workspaces,
            ignored_git_repos: self.ignored_git_repos.iter().cloned().collect(),
            layout: self.layout,
            tabs: self
                .tabs
                .iter()
                .filter_map(|e| e.read(cx).file_path().cloned())
                .collect(),
            active_tab: self.active_tab,
            left_open: self.left_open,
            right_open: self.right_open,
            left_width: self.left_width,
            right_width: self.right_width,
            terminal_height: self.terminal_height,
            editor_font_scale: self.editor_font_scale,
            color_theme: Some(self.theme.name.clone()),
            agent_state: self.agent_manager.to_saved(),
        };
        state.save_to(&path);
        if let (Some(ws), Some(cfg_dir)) = (workspace.as_deref(), path.parent()) {
            state.save_to(&session::workspace_session_path(cfg_dir, ws));
        }
    }

    /// Starts non-blocking background initialization for the opened workspace:
    /// 1. Attaches the filtered filesystem watcher without blocking the UI.
    /// 2. Discovers Git repositories (root + subprojects) and streams each
    ///    repository's status as it completes.
    fn start_background_workspace_load(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.workspace_gen = self.workspace_gen.wrapping_add(1);
        let gen = self.workspace_gen;
        self.watchers.clear();
        self.git_repos.clear();
        self.active_git_repo = 0;
        self.git_loading = true;

        // Background task 1: attach filesystem watcher off the UI thread.
        let watch_root = root.clone();
        cx.spawn(async move |this, cx| {
            let watcher = cx
                .background_executor()
                .spawn(async move { WorkspaceWatcher::watch(&watch_root).ok() })
                .await;
            let _ = this.update(cx, |wb, _cx| {
                if wb.workspace_gen == gen {
                    if let Some(w) = watcher {
                        wb.watchers.push(w);
                    }
                }
            });
        })
        .detach();

        // Background task 2: discover repos and load each repo's status progressively.
        self.spawn_git_discovery(vec![root], gen, false, cx);
    }

    /// Attaches a filesystem watcher and discovers Git repositories for an
    /// additional root folder added to a multi-root workspace, appending them
    /// without clearing existing roots or repositories.
    fn start_background_extra_root_load(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let gen = self.workspace_gen;
        let watch_root = root.clone();
        cx.spawn(async move |this, cx| {
            let watcher = cx
                .background_executor()
                .spawn(async move { WorkspaceWatcher::watch(&watch_root).ok() })
                .await;
            let _ = this.update(cx, |wb, _cx| {
                if wb.workspace_gen == gen {
                    if let Some(w) = watcher {
                        wb.watchers.push(w);
                    }
                }
            });
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let scan_root = root.clone();
            let discovered = cx
                .background_executor()
                .spawn(async move { GitRepo::discover_all(&scan_root) })
                .await;

            let new_indices: Vec<(usize, GitRepo)> = this
                .update(cx, |wb, cx| {
                    if wb.workspace_gen != gen {
                        return Vec::new();
                    }
                    let mut added = Vec::new();
                    for repo in discovered {
                        if wb.ignored_git_repos.contains(repo.root()) {
                            continue;
                        }
                        let already = wb
                            .git_repos
                            .iter()
                            .any(|existing| existing.repo.root() == repo.root());
                        if !already {
                            let idx = wb.git_repos.len();
                            wb.git_repos
                                .push(RepoState::new_pending(repo.clone(), Some(&root)));
                            added.push((idx, repo));
                        }
                    }
                    if !added.is_empty() {
                        cx.notify();
                    }
                    added
                })
                .unwrap_or_default();

            for (idx, repo) in new_indices {
                let status = cx
                    .background_executor()
                    .spawn(async move { repo.status() })
                    .await;
                let _ = this.update(cx, |wb, cx| {
                    if wb.workspace_gen != gen {
                        return;
                    }
                    if let Some(slot) = wb.git_repos.get_mut(idx) {
                        slot.status = status;
                        slot.loading = false;
                    }
                    wb.refresh_active_editor_git_markers(Some(idx), cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn workspace_roots(&self) -> Vec<PathBuf> {
        self.file_tree
            .as_ref()
            .map(|tree| tree.roots().to_vec())
            .unwrap_or_default()
    }

    fn spawn_git_discovery(
        &mut self,
        roots: Vec<PathBuf>,
        gen: u64,
        preserve_existing: bool,
        cx: &mut Context<Self>,
    ) {
        self.git_loading = true;
        cx.spawn(async move |this, cx| {
            let discovered = cx
                .background_executor()
                .spawn(async move { discover_git_repos_for_roots(&roots) })
                .await;

            // Phase 1: list discovered repositories immediately in Source Control.
            let should_continue = this
                .update(cx, |wb, cx| {
                    if wb.workspace_gen != gen {
                        return false;
                    }
                    let existing = std::mem::take(&mut wb.git_repos);
                    wb.git_repos = reconcile_discovered_git_repos(
                        existing,
                        &discovered,
                        &wb.ignored_git_repos,
                        preserve_existing,
                    );
                    if wb.active_git_repo >= wb.git_repos.len() {
                        wb.active_git_repo = 0;
                    }
                    wb.git_init_feedback = None;
                    if wb.git_repos.is_empty() {
                        wb.git_loading = false;
                    }
                    cx.notify();
                    !wb.git_repos.is_empty()
                })
                .unwrap_or(false);

            if !should_continue {
                return;
            }

            // Phase 2: compute `git status` per repository on the background executor
            // and stream results into the UI one repo at a time.
            for (repo, _owner_root) in discovered {
                let repo_root = repo.root().to_path_buf();
                let status = cx
                    .background_executor()
                    .spawn(async move { repo.status() })
                    .await;
                let keep_going = this
                    .update(cx, |wb, cx| {
                        if wb.workspace_gen != gen {
                            return false;
                        }
                        if let Some(idx) =
                            wb.git_repos.iter().position(|r| r.repo.root() == repo_root)
                        {
                            wb.git_repos[idx].status = status;
                            wb.git_repos[idx].loading = false;
                            wb.reload_git_diff_for(idx, cx);
                            wb.refresh_active_editor_git_markers(Some(idx), cx);
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
            }

            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen == gen {
                    wb.git_loading = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn git_repo_index_for_path(&self, path: &Path) -> Option<usize> {
        GitRepo::find_owning_in(self.git_repos.iter().map(|r| &r.repo), path)
    }

    fn subscribe_editor(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(editor, |this, editor, _evt: &EditorEvent, cx| {
            if let Some(path) = editor.read(cx).file_path().cloned() {
                if path.file_name().and_then(|s| s.to_str()) == Some("settings.json") {
                    this.reload_settings(cx);
                }
                if let Some(repo_idx) = this.git_repo_index_for_path(&path) {
                    this.refresh_git_repo(repo_idx, cx);
                    this.update_editor_git_markers(&editor, repo_idx, &path, cx);
                }
                let lang_id = editor.read(cx).language().lsp_id();
                if is_eslint_language(lang_id) {
                    if let Some(eslint_client) = this.lsp_clients.get("eslint") {
                        eslint_client.did_save(&path);
                    } else {
                        this.run_eslint_cli_for_editor(&editor, cx);
                    }
                }
            }
            cx.notify();
        });
        self.editor_subs.insert(editor.entity_id(), sub);
    }

    fn apply_settings_to_editor(&self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let s = self.settings.clone();
        let theme = self.theme.clone();
        let font_family = self.ui_font_family.clone();
        editor.update(cx, |e, cx| {
            e.word_wrap = s.word_wrap;
            e.tab_size = s.tab_size;
            e.insert_spaces = s.insert_spaces;
            e.trim_trailing_whitespace_on_save = s.trim_trailing_whitespace;
            e.theme = theme;
            e.font_family = font_family;
            e.error_lens_enabled = s.error_lens_enabled;
            cx.notify();
        });
    }

    /// Propagates the active `ui_font_family` to every open editor, split pane, and diff editor.
    pub(super) fn apply_font_family_to_editors(&self, cx: &mut Context<Self>) {
        let family = self.ui_font_family.clone();
        for editor in &self.tabs {
            let f = family.clone();
            editor.update(cx, |e, cx| {
                e.font_family = f;
                cx.notify();
            });
        }
        if let Some(split) = &self.split_editor {
            let f = family.clone();
            split.update(cx, |e, cx| {
                e.font_family = f;
                cx.notify();
            });
        }
        if let Some(diff) = &self.git_diff {
            if let Some(left) = &diff.left_editor {
                let f = family.clone();
                left.update(cx, |e, cx| {
                    e.font_family = f;
                    cx.notify();
                });
            }
            if let Some(right) = &diff.right_editor {
                let f = family.clone();
                right.update(cx, |e, cx| {
                    e.font_family = f;
                    cx.notify();
                });
            }
        }
    }

    fn import_theme_from_input(&mut self, raw: &str, cx: &mut Context<Self>) {
        let path = expand_folder_query(raw);
        let Some(themes_dir) = user_config_path("themes") else {
            self.notice = Some("Could not determine config directory".to_string());
            return;
        };
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let imported_names = if ext == "vsix" {
            match vscode_compat::import_vsix_themes(&path, &themes_dir) {
                Ok(names) => names,
                Err(err) => {
                    self.notice = Some(err);
                    return;
                }
            }
        } else {
            let Ok(content) = std::fs::read_to_string(&path) else {
                self.notice = Some(format!("Failed to read {}", path.display()));
                return;
            };
            match vscode_compat::load_color_theme(&content) {
                Ok(theme) => {
                    if let Err(err) = std::fs::create_dir_all(&themes_dir) {
                        self.notice = Some(format!("Failed to create themes dir: {err}"));
                        return;
                    }
                    let file_name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("custom-theme.json");
                    let dest = themes_dir.join(file_name);
                    if let Err(err) = std::fs::write(&dest, &content) {
                        self.notice = Some(format!("Failed to copy theme: {err}"));
                        return;
                    }
                    vec![theme.name]
                }
                Err(err) => {
                    self.notice = Some(err);
                    return;
                }
            }
        };
        self.custom_themes = load_custom_themes();
        if let Some(first_name) = imported_names.first() {
            if let Some(theme) = self
                .all_themes()
                .into_iter()
                .find(|t| t.name.eq_ignore_ascii_case(first_name))
            {
                self.apply_theme(theme, cx);
            }
        }
        self.notice = Some(format!("Imported theme(s): {}", imported_names.join(", ")));
    }

    fn apply_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme.clone();
        for editor in self.tabs.clone() {
            let t = theme.clone();
            editor.update(cx, |e, cx| {
                e.theme = t;
                cx.notify();
            });
        }
        if let Some(split) = self.split_editor.clone() {
            let t = theme;
            split.update(cx, |e, cx| {
                e.theme = t;
                cx.notify();
            });
        }
        cx.notify();
    }

    fn commit_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        let name = theme.name.clone();
        self.settings.color_theme = name.clone();
        self.apply_theme(theme, cx);
        if let Some(path) = user_config_path("settings.json") {
            if path.exists() {
                Settings::persist_color_theme(&path, &name);
            }
        }
        self.save_session(cx);
        self.notice = Some(format!("Theme: {name}"));
        cx.notify();
    }

    /// Sets the switchable UI style and persists `"workbench.uiStyle"` to the
    /// user's `settings.json` (same path rules as `commit_theme`).
    pub(crate) fn persist_ui_style(&mut self, style: UiStyle) {
        self.ui_style = style;
        self.settings.ui_style = style.id().to_string();
        if let Some(path) = user_config_path("settings.json") {
            if path.exists() {
                if let Err(e) = Settings::persist_ui_style(&path, style.id()) {
                    self.notice = Some(format!("Could not save UI style: {e}"));
                }
            }
        }
    }

    /// Sets the live font family and persists `"editor.fontFamily"` (same path rules as
    /// `persist_ui_style`). An empty family means System Default.
    pub(crate) fn persist_font_family(&mut self, family: &str) {
        let trimmed = family.trim();
        self.settings.font_family = (!trimmed.is_empty()).then(|| trimmed.to_string());
        self.ui_font_family = self.settings.font_family.clone();
        if let Some(path) = user_config_path("settings.json") {
            if path.exists() {
                if let Err(e) = Settings::persist_font_family(&path, trimmed) {
                    self.notice = Some(format!("Could not save font family: {e}"));
                }
            }
        }
    }

    fn reload_settings(&mut self, cx: &mut Context<Self>) {
        let (loaded, warn) = Settings::load(
            user_config_path("settings.json").as_deref(),
            self.workspace_dir(),
        );
        self.settings = loaded;
        self.ui_style = UiStyle::from_id(&self.settings.ui_style);
        self.ui_font_family = self.settings.font_family.clone();
        self.theme = Theme::by_name(&self.settings.color_theme);
        self.editor_font_scale = self.settings.font_scale();
        for editor in self.tabs.clone() {
            let scale = self.editor_font_scale;
            self.apply_settings_to_editor(&editor, cx);
            editor.update(cx, |e, cx| e.set_font_scale(scale, cx));
        }
        self.notice = Some(warn.unwrap_or_else(|| "Settings reloaded".to_string()));
        self.save_session(cx);
        cx.notify();
    }

    fn run_git_remote_op(&mut self, cmd_id: &str, cx: &mut Context<Self>) {
        let Some(state) = self.git_repos.get(self.active_git_repo) else {
            self.notice = Some("No Git repository open".to_string());
            cx.notify();
            return;
        };
        let repo = state.repo.clone();
        let repo_idx = self.active_git_repo;
        let op = cmd_id.to_string();
        self.notice = Some(format!("Running {op}..."));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match op.as_str() {
                        "git.fetch" => repo.fetch(),
                        "git.pull" => repo.pull(),
                        "git.push" => repo.push(),
                        "git.stash" => repo.stash(),
                        "git.stashPop" => repo.stash_pop(),
                        _ => Err("Unknown git operation".to_string()),
                    }
                })
                .await;
            let _ = this.update(cx, |wb, cx| {
                match result {
                    Ok(msg) => {
                        wb.notice = Some(msg);
                        wb.refresh_git_repo(repo_idx, cx);
                    }
                    Err(err) => {
                        wb.notice = Some(format!("Git error: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_commit_diff_from_history(&mut self, entry: &git::CommitEntry, cx: &mut Context<Self>) {
        let Some(path) = self
            .tabs
            .get(self.active_tab)
            .and_then(|e| e.read(cx).file_path().cloned())
        else {
            return;
        };
        let Some(repo_idx) = self.git_repo_index_for_path(&path) else {
            return;
        };
        let repo = self.git_repos[repo_idx].repo.clone();
        let repo_root = repo.root().to_path_buf();
        let rel = repo
            .relative_path(&path)
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let hash = entry.hash.clone();
        let notice = format!(
            "{} — {} ({}, {})",
            entry.hash, entry.summary, entry.author, entry.relative_date
        );
        let gen = self.workspace_gen;
        self.git_diff_gen = self.git_diff_gen.wrapping_add(1);
        let diff_gen = self.git_diff_gen;
        cx.spawn(async move |this, cx| {
            let contents = cx
                .background_executor()
                .spawn(async move { repo.commit_diff_contents(&hash, &path) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen || wb.git_diff_gen != diff_gen {
                    return;
                }
                wb.notice = Some(notice);
                if !contents.unified_diff.is_empty()
                    || !contents.original.is_empty()
                    || !contents.modified.is_empty()
                {
                    wb.close_git_graph();
                    wb.leave_agents_overlay_for_diff(None);
                    wb.git_diff = Some(wb.build_git_diff_view(
                        repo_root,
                        git::GitEntry {
                            path: rel,
                            code: 'M',
                            orig_path: None,
                        },
                        false,
                        true,
                        contents,
                        true,
                        cx,
                    ));
                    wb.diff_open = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_global_search(&mut self) {
        let Some(tree) = &self.file_tree else {
            self.global_search_results.clear();
            return;
        };
        match tree.search_text_with_options(
            self.global_search_query.as_str(),
            self.global_search_regex,
            60,
        ) {
            Ok(results) => {
                self.global_search_results = results;
            }
            Err(err) => {
                self.global_search_results.clear();
                self.notice = Some(err);
            }
        }
    }

    fn run_global_replace(&mut self, cx: &mut Context<Self>) {
        let Some(tree) = &self.file_tree else {
            return;
        };
        match tree.replace_text(
            self.global_search_query.as_str(),
            self.global_replace_query.as_str(),
            self.global_search_regex,
        ) {
            Ok((files, count)) => {
                self.notice = Some(format!(
                    "Replaced {count} occurrence(s) across {files} file(s)"
                ));
                self.run_global_search();
                self.refresh_git(cx);
            }
            Err(err) => {
                self.notice = Some(err);
            }
        }
    }

    fn track_editor(&mut self, editor: Entity<EditorView>, cx: &mut Context<Self>) {
        self.apply_settings_to_editor(&editor, cx);
        self.subscribe_editor(&editor, cx);
    }

    /// Refreshes ONLY the single repository at `repo_idx` off the UI thread
    /// (and updates its open diff / active editor gutter markers if applicable),
    /// leaving all other repos untouched.
    pub(super) fn refresh_git_repo(&mut self, repo_idx: usize, cx: &mut Context<Self>) {
        let Some(state) = self.git_repos.get(repo_idx) else {
            return;
        };
        let repo = state.repo.clone();
        let repo_root = repo.root().to_path_buf();
        let gen = self.workspace_gen;
        cx.spawn(async move |this, cx| {
            let status = cx
                .background_executor()
                .spawn(async move { repo.status() })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen {
                    return;
                }
                if let Some(idx) = wb.git_repos.iter().position(|r| r.repo.root() == repo_root) {
                    wb.git_repos[idx].status = status;
                    wb.git_repos[idx].loading = false;
                    wb.reload_git_diff_for(idx, cx);
                    wb.refresh_active_editor_git_markers(Some(idx), cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Refreshes ONLY the repository that owns `path`.
    fn refresh_git_for_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(repo_idx) = self.git_repo_index_for_path(path) {
            self.refresh_git_repo(repo_idx, cx);
        }
    }

    /// Refreshes ONLY the distinct repositories affected by `paths`.
    fn refresh_git_for_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let mut affected = HashSet::new();
        for path in paths {
            if let Some(idx) = self.git_repo_index_for_path(path) {
                affected.insert(idx);
            }
        }
        for idx in affected {
            self.refresh_git_repo(idx, cx);
        }
    }

    fn refresh_git(&mut self, cx: &mut Context<Self>) {
        let count = self.git_repos.len();
        for idx in 0..count {
            self.refresh_git_repo(idx, cx);
        }
    }

    pub(super) fn rediscover_and_refresh_git(&mut self, cx: &mut Context<Self>) {
        let roots = self.workspace_roots();
        if roots.is_empty() {
            self.git_repos.clear();
            self.active_git_repo = 0;
            self.git_loading = false;
            return;
        }
        let gen = self.workspace_gen;
        self.spawn_git_discovery(roots, gen, true, cx);
    }

    fn update_editor_git_markers(
        &self,
        editor: &Entity<EditorView>,
        repo_idx: usize,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.git_repos.get(repo_idx) else {
            return;
        };
        let repo = state.repo.clone();
        let path = path.to_path_buf();
        let needs_fallback_for_size = editor.read(cx).buffer_len() > git::MAX_LIVE_DIFF_BYTES;
        let weak_editor = editor.downgrade();
        cx.spawn(async move |_this, cx| {
            let (baseline, fallback, blame) = cx
                .background_executor()
                .spawn(async move {
                    let baseline = repo.gutter_baseline(&path);
                    let fallback = if baseline.is_none() || needs_fallback_for_size {
                        Some(repo.gutter_markers(&path))
                    } else {
                        None
                    };
                    let blame = repo.blame_file(&path);
                    (baseline, fallback, blame)
                })
                .await;
            let _ = weak_editor.update(cx, |e, cx| {
                e.set_git_baseline(baseline, fallback, cx);
                e.set_blame_lines(blame, cx);
            });
        })
        .detach();
    }

    fn refresh_active_editor_git_markers(
        &mut self,
        only_repo_idx: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.tabs.get(self.active_tab).cloned() else {
            return;
        };
        let Some(path) = editor.read(cx).file_path().cloned() else {
            return;
        };
        if let Some(repo_idx) = self.git_repo_index_for_path(&path) {
            if only_repo_idx.is_none_or(|target| target == repo_idx) {
                self.update_editor_git_markers(&editor, repo_idx, &path, cx);
            }
        }
    }

    fn refresh_active_editor_decorations(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.tabs.get(self.active_tab).cloned() else {
            return;
        };
        let path_opt = editor.read(cx).file_path().cloned();
        let Some(path) = path_opt else {
            return;
        };
        if let Some(repo_idx) = self.git_repo_index_for_path(&path) {
            self.update_editor_git_markers(&editor, repo_idx, &path, cx);
        }
        self.ensure_lsp_for_editor(&editor, cx);
        self.sync_active_diagnostics(cx);
    }

    fn is_workspace_trusted(&self, root: &Path) -> bool {
        let canon = canonicalize_dir(root.to_path_buf());
        self.trusted_workspaces.contains(&canon)
    }

    fn trust_current_workspace(&mut self) {
        let Some(root) = self.workspace_dir().map(Path::to_path_buf) else {
            return;
        };
        let canon = canonicalize_dir(root);
        if self.trusted_workspaces.insert(canon) {
            save_trusted_workspaces(&self.trusted_workspaces);
        }
    }

    fn clamp_explorer_scroll(&mut self) {
        let total = self
            .file_tree
            .as_ref()
            .map(|t| t.visible_rows().len())
            .unwrap_or(0);
        self.explorer_scroll_row = self.explorer_scroll_row.min(total.saturating_sub(1));
    }

    fn sync_title(&self, window: &mut Window, cx: &Context<Self>) {
        if let Some(editor) = self.tabs.get(self.active_tab) {
            let view = editor.read(cx);
            let dirty = if view.is_dirty() { "● " } else { "" };
            let title = view.title();
            if view.file_path().is_none() {
                if let Some(tree) = &self.file_tree {
                    window.set_window_title(&format!(
                        "{dirty}{title} — {} — fastIde",
                        tree.root_name()
                    ));
                    return;
                }
            }
            window.set_window_title(&format!("{dirty}{title} — fastIde"));
        } else if let Some(tree) = &self.file_tree {
            window.set_window_title(&format!("{} — fastIde", tree.root_name()));
        } else {
            window.set_window_title("fastIde");
        }
    }

    /// Un-maximizes panels and terminal so opening a Git diff or Git Graph from
    /// the Agents view immediately reveals the center diff section.
    pub(super) fn leave_agents_overlay_for_diff(&mut self, window: Option<&mut Window>) {
        let was_maximized = self.terminal_maximized;
        self.terminal_maximized = false;
        self.left_maximized = false;
        self.right_maximized = false;
        if was_maximized {
            if let Some(w) = window {
                self.sync_terminal_sizes(w);
            }
        }
    }

    fn focused_diff_editor(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Entity<EditorView>> {
        if !self.diff_open {
            return None;
        }
        let diff = self.git_diff.as_ref()?;
        if let Some(left) = &diff.left_editor {
            if left.read(cx).focus_handle(cx).is_focused(window) {
                return Some(left.clone());
            }
        }
        diff.right_editor
            .clone()
            .or_else(|| diff.left_editor.clone())
    }

    pub(super) fn restore_previous_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.input_focus == InputFocus::Terminal && self.terminal_open {
            self.focus_terminal(window, cx);
        } else {
            self.focus_active_editor(window, cx);
        }
    }

    fn focus_active_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input_focus = InputFocus::Editor;
        if let Some(diff_ed) = self.focused_diff_editor(window, cx) {
            let fh = diff_ed.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
            return;
        }
        if !self.tabs.is_empty() {
            self.tabs_scroll.scroll_to_item(self.active_tab);
        }
        if let Some(editor) = self.tabs.get(self.active_tab) {
            let fh = editor.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
    }

    pub(super) fn close_git_diff(&mut self) {
        self.diff_open = false;
        self.git_diff = None;
        crate::memory::reclaim_memory();
    }

    fn push_closed_tab(&mut self, path: PathBuf) {
        self.closed_tabs.push(path);
        if self.closed_tabs.len() > MAX_CLOSED_TABS {
            let excess = self.closed_tabs.len() - MAX_CLOSED_TABS;
            self.closed_tabs.drain(..excess);
        }
    }

    fn release_inactive_tab_caches(&self, prev_idx: usize, cx: &mut Context<Self>) {
        if let Some(prev) = self.tabs.get(prev_idx).cloned() {
            let clear_find = !self.find_open;
            prev.update(cx, |e, _| e.release_inactive_caches(clear_find));
        }
    }

    pub(super) fn reveal_in_explorer(&mut self, path: &Path) {
        if let Some(tree) = &mut self.file_tree {
            if let Some(row_idx) = tree.reveal_path(path) {
                self.selected_tree_path = Some(path.to_path_buf());
                self.explorer_scroll_row = scroll_for_revealed_row(
                    self.explorer_scroll_row,
                    row_idx,
                    EXPLORER_VISIBLE_ROWS,
                );
            }
        }
    }

    fn open_or_focus_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let prev_tab = self.active_tab;
        if let Some(idx) = self
            .tabs
            .iter()
            .position(|e| e.read(cx).file_path().is_some_and(|p| p == &path))
        {
            if prev_tab != idx {
                self.release_inactive_tab_caches(prev_tab, cx);
            }
            self.active_tab = idx;
            self.diff_open = false;
            self.close_git_graph();
            self.reveal_in_explorer(&path);
            self.focus_active_editor(window, cx);
            self.refresh_active_editor_decorations(cx);
            self.sync_title(window, cx);
            cx.notify();
            return;
        }
        self.release_inactive_tab_caches(prev_tab, cx);
        let reveal_path = path.clone();
        let editor = cx.new(|cx| {
            let mut e = EditorView::new(Some(path), window, cx);
            e.font_scale = self.editor_font_scale;
            e.font_family = self.ui_font_family.clone();
            e
        });
        self.tabs.push(editor.clone());
        self.track_editor(editor, cx);
        self.active_tab = self.tabs.len() - 1;
        self.diff_open = false;
        self.close_git_graph();
        self.reveal_in_explorer(&reveal_path);
        self.focus_active_editor(window, cx);
        self.refresh_active_editor_decorations(cx);
        self.sync_title(window, cx);
        self.save_session(cx);
        cx.notify();
    }

    fn open_new_untitled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.release_inactive_tab_caches(self.active_tab, cx);
        let editor = cx.new(|cx| {
            let mut e = EditorView::new(None, window, cx);
            e.font_scale = self.editor_font_scale;
            e.font_family = self.ui_font_family.clone();
            e
        });
        self.tabs.push(editor.clone());
        self.track_editor(editor, cx);
        self.active_tab = self.tabs.len() - 1;
        self.diff_open = false;
        self.close_git_graph();
        self.focus_active_editor(window, cx);
        self.sync_title(window, cx);
        cx.notify();
    }

    fn close_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close_tab(idx, window, cx);
    }

    pub(super) fn force_close_tab(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if idx >= self.tabs.len() {
            return;
        }
        let (entity_id, path, lang_id) = {
            let editor = &self.tabs[idx];
            let view = editor.read(cx);
            (
                editor.entity_id(),
                view.file_path().cloned(),
                view.language().lsp_id(),
            )
        };
        if let Some(path) = path.clone() {
            self.push_closed_tab(path);
        }
        self.tabs.remove(idx);
        self.editor_subs.remove(&entity_id);
        self.notify_lsp_tab_closed(path, lang_id, cx);
        if self.tabs.is_empty() {
            self.active_tab = 0;
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        self.focus_active_editor(window, cx);
        self.refresh_active_editor_decorations(cx);
        self.sync_title(window, cx);
        self.save_session(cx);
        crate::memory::reclaim_memory();
        cx.notify();
    }

    pub(super) fn force_close_all_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let closed: Vec<(Option<PathBuf>, &'static str)> = self
            .tabs
            .iter()
            .map(|editor| {
                let view = editor.read(cx);
                (view.file_path().cloned(), view.language().lsp_id())
            })
            .collect();
        for (path, lang_id) in closed {
            if let Some(p) = path.as_ref() {
                self.push_closed_tab(p.clone());
                let server_key = server_key_for_language(lang_id);
                if let Some(client) = self.lsp_clients.get(server_key) {
                    client.did_close(p);
                }
            }
        }
        self.tabs.clear();
        self.editor_subs.clear();
        self.split_editor = None;
        self.lsp_clients.clear();
        self.lsp_attempted.clear();
        self.active_tab = 0;
        self.focus_active_editor(window, cx);
        self.sync_title(window, cx);
        self.save_session(cx);
        crate::memory::reclaim_memory();
        cx.notify();
    }

    /// Saves the editor at `idx`, notifies LSP if attached, and returns `true`
    /// if the buffer is no longer dirty after saving.
    pub(super) fn save_editor_tab(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editor) = self.tabs.get(idx).cloned() else {
            return false;
        };
        editor.update(cx, |e, cx| e.save_file(window, cx));
        if self.settings.format_on_save {
            self.format_tab_async(editor.clone(), true, cx);
        }
        let (path_opt, lang_id, text, still_dirty) = {
            let v = editor.read(cx);
            (
                v.file_path().cloned(),
                v.language().lsp_id(),
                v.buffer_text(),
                v.is_dirty(),
            )
        };
        let server_key = server_key_for_language(lang_id);
        if let (Some(path), Some(client)) = (path_opt, self.lsp_clients.get(server_key)) {
            client.did_change(&path, &text);
            client.did_save(&path);
        }
        self.sync_title(window, cx);
        !still_dirty
    }

    fn switch_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx < self.tabs.len() {
            if self.active_tab != idx {
                self.release_inactive_tab_caches(self.active_tab, cx);
            }
            self.active_tab = idx;
            self.diff_open = false;
            self.close_git_graph();
            self.focus_active_editor(window, cx);
            self.refresh_active_editor_decorations(cx);
            self.sync_title(window, cx);
            self.save_session(cx);
            cx.notify();
        }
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

    fn open_workspace(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.iter().any(|editor| editor.read(cx).is_dirty()) {
            self.notice =
                Some("Save or close unsaved files before opening another folder".to_string());
            cx.notify();
            return;
        }

        let root = workspace::wsl::normalize_wsl_unc(&root.canonicalize().unwrap_or(root));
        if !root.is_dir() {
            self.notice = Some(format!("Folder not found: {}", root.display()));
            cx.notify();
            return;
        }

        let tree = match FileTree::open(&root) {
            Ok(tree) => tree,
            Err(err) => {
                self.notice = Some(format!("Open folder failed: {err}"));
                cx.notify();
                return;
            }
        };

        // Release all resources owned by the previous workspace synchronously
        // before reclaiming memory so buffers, mmaps, LSP servers, terminals,
        // watchers, and git caches are freed immediately.
        for editor in &self.tabs {
            editor.update(cx, |e, _| e.release_all_resources());
        }
        if let Some(split) = &self.split_editor {
            split.update(cx, |e, _| e.release_all_resources());
        }
        self.tabs.clear();
        self.tabs.shrink_to_fit();
        self.editor_subs.clear();
        self.editor_subs.shrink_to_fit();
        self.split_editor = None;
        self.closed_tabs.clear();
        self.closed_tabs.shrink_to_fit();

        self.file_tree = None;
        self.watchers.clear();
        self.watchers.shrink_to_fit();
        self.git_repos.clear();
        self.git_repos.shrink_to_fit();
        self.active_git_repo = 0;
        self.git_diff = None;
        self.diff_open = false;
        self.close_git_graph();
        self.git_init_feedback = None;
        self.git_repo_context_menu = None;
        self.selected_tree_path = None;
        self.explorer_scroll_row = 0;
        self.explorer_prompt = None;

        self.terminals.clear();
        self.terminals.shrink_to_fit();
        self.active_terminal = 0;
        self.terminal_open = false;
        self.terminal_error = None;
        // Every agent terminal was just dropped, so the agent list starts over for the new folder.
        self.agent_terminals.clear();
        self.agent_manager = AgentManagerState::new();
        self.agent_manager
            .ensure_workspace(agents_panel::workspace_display_name(&root), root.clone());
        self.terminal_maximized = false;
        self.left_maximized = false;
        self.right_maximized = false;

        self.global_search_query.clear();
        self.global_replace_query.clear();
        self.global_search_results.clear();
        self.global_search_results.shrink_to_fit();
        self.find_open = false;
        self.find_query.clear();
        self.replace_query.clear();

        self.lsp_clients.clear();
        self.lsp_attempted.clear();
        self.lsp_clients.shrink_to_fit();
        self.completion_items.clear();
        self.completion_items.shrink_to_fit();
        self.symbol_items.clear();
        self.symbol_items.shrink_to_fit();
        self.problem_items.clear();
        self.problem_items.shrink_to_fit();
        self.reference_items.clear();
        self.reference_items.shrink_to_fit();
        self.branch_items.clear();
        self.branch_items.shrink_to_fit();
        self.last_lsp_synced_version = 0;

        self.file_tree = Some(tree);
        crate::memory::reclaim_memory_now();

        // Schedule a follow-up trim after GPUI flushes and drops the old
        // Entity<EditorView> allocations at the end of this update cycle.
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(60))
                .await;
            crate::memory::reclaim_memory_now();
        })
        .detach();

        self.start_background_workspace_load(root, cx);
        self.quick_open_files.clear();
        self.refresh_quick_open_index(cx);

        let editor = cx.new(|cx| {
            let mut e = EditorView::new(None, window, cx);
            e.font_scale = self.editor_font_scale;
            e.font_family = self.ui_font_family.clone();
            e
        });
        self.tabs.push(editor.clone());
        self.track_editor(editor, cx);
        self.active_tab = 0;
        self.focus_active_editor(window, cx);
        self.sync_title(window, cx);
        self.save_session(cx);
        cx.notify();
    }

    fn add_workspace_folder(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let root = workspace::wsl::normalize_wsl_unc(&root.canonicalize().unwrap_or(root));
        if !root.is_dir() {
            self.notice = Some(format!("Folder not found: {}", root.display()));
            cx.notify();
            return;
        }
        if let Some(tree) = &mut self.file_tree {
            match tree.add_root(&root) {
                Ok(true) => {
                    self.start_background_extra_root_load(root.clone(), cx);
                    self.invalidate_quick_open_index(cx);
                    self.agent_manager.sync_editor_roots(&[(
                        agents_panel::workspace_display_name(&root),
                        root.clone(),
                    )]);
                    self.left_open = true;
                    self.left_panel = LeftPanel::Explorer;
                    self.clamp_explorer_scroll();
                    self.sync_title(window, cx);
                    self.save_session(cx);
                    self.notice = Some(format!(
                        "Added folder: {}",
                        root.file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("workspace")
                    ));
                    cx.notify();
                }
                Ok(false) => {
                    self.notice = Some("Folder is already in the workspace".to_string());
                    cx.notify();
                }
                Err(err) => {
                    self.notice = Some(format!("Add folder failed: {err}"));
                    cx.notify();
                }
            }
        } else {
            self.open_workspace(root, window, cx);
        }
    }

    /// Every open project: editor workspace roots plus agent workspaces that are not
    /// already editor roots, deduplicated in display order.
    pub(super) fn project_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(tree) = &self.file_tree {
            for root in tree.roots() {
                if !roots.iter().any(|existing| existing == root) {
                    roots.push(root.clone());
                }
            }
        }
        for workspace in self.agent_manager.workspaces() {
            if !roots.iter().any(|existing| existing == &workspace.cwd) {
                roots.push(workspace.cwd.clone());
            }
        }
        roots
    }

    pub(super) fn prompt_project_root(
        &mut self,
        action: PendingRootAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_root_action = Some(action);
        self.open_palette(PaletteMode::PickProjectRoot, window, cx);
    }

    pub(super) fn execute_root_action(
        &mut self,
        action: PendingRootAction,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PendingRootAction::CreateFile => {
                self.start_explorer_prompt(
                    ExplorerPrompt::NewFile {
                        parent: root,
                        value: TextInputState::new(),
                    },
                    window,
                    cx,
                );
            }
            PendingRootAction::CreateFolder => {
                self.start_explorer_prompt(
                    ExplorerPrompt::NewFolder {
                        parent: root,
                        value: TextInputState::new(),
                    },
                    window,
                    cx,
                );
            }
            PendingRootAction::OpenTerminal => {
                self.show_terminal_for_project(&root, window, cx);
            }
            PendingRootAction::NewTerminal => {
                self.spawn_new_terminal_in_project(&root, window, cx);
            }
            PendingRootAction::LaunchTerminalAgent => {
                self.launch_terminal_agent_in_project(&root, window, cx);
            }
            PendingRootAction::LaunchAgent => {
                self.activate_project_workspace(&root, cx);
                self.open_palette(PaletteMode::PickAgentHarness, window, cx);
            }
        }
    }

    /// `Ctrl+T` / `workbench.action.terminal.launch`: asks which workspace to open in,
    /// then opens the naming modal so the user can name the new terminal.
    pub(super) fn launch_terminal_flow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_roots().is_empty() {
            self.begin_standalone_terminal_launch(None, window, cx);
            return;
        }
        self.prompt_project_root(PendingRootAction::NewTerminal, window, cx);
    }

    pub(super) fn ui_lang(&self) -> crate::i18n::UiLang {
        crate::i18n::UiLang::from_code(&self.settings.ui_language)
    }

    pub(super) fn set_ui_language(
        &mut self,
        lang: crate::i18n::UiLang,
        cx: &mut Context<Self>,
    ) {
        let code = lang.as_code();
        self.settings.ui_language = code.to_string();
        self.settings.tutorial_language = code.to_string();
        if let Some(tut) = &mut self.tutorial {
            tut.set_lang(match lang {
                crate::i18n::UiLang::En => tutorial::TutorialLang::En,
                crate::i18n::UiLang::Es => tutorial::TutorialLang::Es,
            });
        }
        if let Some(path) = user_config_path("settings.json") {
            cx.background_executor()
                .spawn(async move {
                    Settings::persist_ui_language(&path, code);
                })
                .detach();
        }
        self.notice = Some(match lang {
            crate::i18n::UiLang::En => "Display language: English".to_string(),
            crate::i18n::UiLang::Es => "Idioma de la interfaz: Español".to_string(),
        });
        cx.notify();
    }

    /// `Ctrl+J` / `agents.launch`: asks which workspace to launch in, then which agent, then its name.
    pub(super) fn launch_agent_flow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_roots().is_empty() {
            self.notice = Some("Open a folder to launch agents".to_owned());
            cx.notify();
            return;
        }
        self.prompt_project_root(PendingRootAction::LaunchAgent, window, cx);
    }

    fn update_open_tab_paths(&mut self, old_path: &Path, new_path: &Path, cx: &mut Context<Self>) {
        for editor in &self.tabs {
            editor.update(cx, |e, cx| {
                if let Some(cur) = &e.file_path {
                    if cur == old_path {
                        e.file_path = Some(new_path.to_path_buf());
                        cx.notify();
                    } else if let Ok(rel) = cur.strip_prefix(old_path) {
                        e.file_path = Some(new_path.join(rel));
                        cx.notify();
                    }
                }
            });
        }
    }

    fn copy_explorer_entry(&mut self, src: &Path, dest_dir: &Path, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        match tree.copy_entry(src, dest_dir) {
            Ok(dest) => {
                self.selected_tree_path = Some(dest.clone());
                self.clamp_explorer_scroll();
                self.refresh_git_for_paths(&[dest], cx);
                self.notice = Some("Copied successfully".to_string());
            }
            Err(err) => self.notice = Some(format!("Copy failed: {err}")),
        }
        cx.notify();
    }

    fn move_explorer_entry(
        &mut self,
        src: &Path,
        dest_dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        let old = src.to_path_buf();
        match tree.move_entry(src, dest_dir) {
            Ok(dest) => {
                self.update_open_tab_paths(&old, &dest, cx);
                self.selected_tree_path = Some(dest.clone());
                self.clamp_explorer_scroll();
                self.refresh_git_for_paths(&[old, dest], cx);
                self.sync_title(window, cx);
                self.save_session(cx);
                self.notice = Some("Moved successfully".to_string());
            }
            Err(err) => self.notice = Some(format!("Move failed: {err}")),
        }
        cx.notify();
    }

    fn delete_explorer_entry(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        let old = path.to_path_buf();
        match tree.delete(path) {
            Ok(()) => {
                if self.selected_tree_path.as_ref() == Some(&old) {
                    self.selected_tree_path = None;
                }
                self.clamp_explorer_scroll();
                self.refresh_git_for_paths(&[old], cx);
                self.sync_title(window, cx);
                self.notice = Some("Deleted".to_string());
            }
            Err(err) => self.notice = Some(format!("Delete failed: {err}")),
        }
        cx.notify();
    }

    fn render_explorer_context_menu(
        &self,
        path: PathBuf,
        is_dir: bool,
        is_root: bool,
        pos: gpui::Point<gpui::Pixels>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let menu_w = 220.0_f32;
        let left = f32::from(pos.x).max(8.0);
        let top = f32::from(pos.y).max(36.0);
        let target_dir = if is_dir {
            path.clone()
        } else {
            path.parent().unwrap_or(&path).to_path_buf()
        };
        let has_clipboard = self.explorer_clipboard.is_some();
        let multi_root = self
            .file_tree
            .as_ref()
            .is_some_and(|ft| ft.roots().len() > 1);
        let rel_path = self
            .file_tree
            .as_ref()
            .map(|ft| ft.relative_display(&path))
            .unwrap_or_else(|| path.display().to_string());

        let item = |id: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .h(px(26.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .cursor(CursorStyle::PointingHand)
                .text_size(px(12.0))
                .text_color(if danger {
                    gpui::Hsla::from(rgb(0xf48771))
                } else {
                    hsla(t.sidebar_fg)
                })
                .hover(|s| s.bg(hsla(t.palette_selected_bg)))
                .child(label)
        };
        let sep = || {
            div()
                .h(px(1.0))
                .w_full()
                .my(px(4.0))
                .bg(hsla(t.panel_border))
        };

        let mut menu = div()
            .id("explorer-ctx-menu")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(menu_w))
            .py(px(4.0))
            .flex()
            .flex_col()
            .bg(hsla(t.palette_bg))
            .border_1()
            .border_color(hsla(t.palette_border))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
            );

        if !is_dir {
            let open_p = path.clone();
            menu = menu.child(item("exp-ctx-open", "Open File", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| {
                    this.explorer_context_menu = None;
                    this.open_or_focus_file(open_p.clone(), w, cx);
                }),
            ));
        }
        let nf_dir = target_dir.clone();
        menu = menu.child(item("exp-ctx-newfile", "New File...", false).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _e, w, cx| {
                this.explorer_context_menu = None;
                this.start_explorer_prompt(
                    ExplorerPrompt::NewFile {
                        parent: nf_dir.clone(),
                        value: TextInputState::new(),
                    },
                    w,
                    cx,
                );
            }),
        ));
        let nd_dir = target_dir.clone();
        menu = menu.child(
            item("exp-ctx-newfolder", "New Folder...", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| {
                    this.explorer_context_menu = None;
                    this.start_explorer_prompt(
                        ExplorerPrompt::NewFolder {
                            parent: nd_dir.clone(),
                            value: TextInputState::new(),
                        },
                        w,
                        cx,
                    );
                }),
            ),
        );
        let term_dir = target_dir.clone();
        menu = menu.child(
            item("exp-ctx-term", "Open in Integrated Terminal", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| {
                    this.explorer_context_menu = None;
                    this.spawn_terminal_in_dir(Some(&term_dir), w, cx);
                }),
            ),
        );

        menu = menu.child(sep());

        let cp_src = path.clone();
        menu = menu.child(item("exp-ctx-copy", "Copy", false).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _e, _w, cx| {
                this.explorer_context_menu = None;
                this.explorer_clipboard = Some((cp_src.clone(), false));
                this.notice = Some("Copied to explorer clipboard".to_string());
                cx.notify();
            }),
        ));
        if !is_root {
            let cut_src = path.clone();
            menu = menu.child(item("exp-ctx-cut", "Cut (Move)", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, _w, cx| {
                    this.explorer_context_menu = None;
                    this.explorer_clipboard = Some((cut_src.clone(), true));
                    this.notice = Some("Cut to explorer clipboard (use Paste to move)".to_string());
                    cx.notify();
                }),
            ));
        }
        if has_clipboard {
            let paste_dir = target_dir.clone();
            menu = menu.child(item("exp-ctx-paste", "Paste", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| {
                    this.explorer_context_menu = None;
                    if let Some((src, is_cut)) = this.explorer_clipboard.clone() {
                        if is_cut {
                            this.explorer_clipboard = None;
                            this.move_explorer_entry(&src, &paste_dir, w, cx);
                        } else {
                            this.copy_explorer_entry(&src, &paste_dir, cx);
                        }
                    }
                }),
            ));
        }
        if !is_root {
            let mv_src = path.clone();
            menu = menu.child(item("exp-ctx-move", "Move to...", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| {
                    this.explorer_context_menu = None;
                    this.move_source_path = Some(mv_src.clone());
                    this.open_palette(PaletteMode::MoveToFolder, w, cx);
                }),
            ));
            let ren_p = path.clone();
            let ren_name = ren_p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            menu = menu.child(item("exp-ctx-rename", "Rename...", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| {
                    this.explorer_context_menu = None;
                    let mut rename_value = TextInputState::from_text(ren_name.clone());
                    rename_value.select_all();
                    this.start_explorer_prompt(
                        ExplorerPrompt::Rename {
                            target: ren_p.clone(),
                            value: rename_value,
                        },
                        w,
                        cx,
                    );
                }),
            ));
        }

        menu = menu.child(sep());
        let abs_str = path.display().to_string();
        menu = menu.child(item("exp-ctx-copy-path", "Copy Path", false).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _e, _w, cx| {
                this.explorer_context_menu = None;
                cx.write_to_clipboard(ClipboardItem::new_string(abs_str.clone()));
                this.notice = Some("Copied path to clipboard".to_string());
                cx.notify();
            }),
        ));
        menu = menu.child(
            item("exp-ctx-copy-rel", "Copy Relative Path", false).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, _w, cx| {
                    this.explorer_context_menu = None;
                    cx.write_to_clipboard(ClipboardItem::new_string(rel_path.clone()));
                    this.notice = Some("Copied relative path to clipboard".to_string());
                    cx.notify();
                }),
            ),
        );

        if !is_root {
            let del_p = path.clone();
            menu = menu
                .child(sep())
                .child(item("exp-ctx-delete", "Delete", true).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, w, cx| {
                        this.explorer_context_menu = None;
                        this.delete_explorer_entry(&del_p, w, cx);
                    }),
                ));
        } else if multi_root {
            let rm_p = path.clone();
            menu = menu.child(sep()).child(
                item("exp-ctx-rm-root", "Remove Folder from Workspace", true).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, w, cx| {
                        this.explorer_context_menu = None;
                        this.remove_workspace_folder(&rm_p, w, cx);
                    }),
                ),
            );
        }

        div()
            .id("explorer-ctx-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| {
                    this.explorer_context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _e, _w, cx| {
                    this.explorer_context_menu = None;
                    cx.notify();
                }),
            )
            .child(menu)
    }

    fn render_editor_context_menu(
        &self,
        pos: gpui::Point<gpui::Pixels>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let menu_w = 210.0_f32;
        let left = f32::from(pos.x).max(8.0);
        let top = f32::from(pos.y).max(36.0);

        let item = |id: &'static str, label: &'static str, cmd: &'static str| {
            div()
                .id(id)
                .h(px(26.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .cursor(CursorStyle::PointingHand)
                .text_size(px(12.0))
                .text_color(hsla(t.sidebar_fg))
                .hover(|s| s.bg(hsla(t.palette_selected_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, w, cx| {
                        this.editor_context_menu = None;
                        this.execute_command(cmd, w, cx);
                    }),
                )
                .child(label)
        };
        let sep = || {
            div()
                .h(px(1.0))
                .w_full()
                .my(px(4.0))
                .bg(hsla(t.panel_border))
        };

        let menu = div()
            .id("editor-ctx-menu")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(menu_w))
            .py(px(4.0))
            .flex()
            .flex_col()
            .bg(hsla(t.palette_bg))
            .border_1()
            .border_color(hsla(t.palette_border))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
            )
            .child(item(
                "ed-ctx-cut",
                "Cut",
                "editor.action.clipboardCutAction",
            ))
            .child(item(
                "ed-ctx-copy",
                "Copy",
                "editor.action.clipboardCopyAction",
            ))
            .child(item(
                "ed-ctx-paste",
                "Paste",
                "editor.action.clipboardPasteAction",
            ))
            .child(item(
                "ed-ctx-selall",
                "Select All",
                "editor.action.selectAll",
            ))
            .child(sep())
            .child(item(
                "ed-ctx-def",
                "Go to Definition",
                "editor.action.revealDefinition",
            ))
            .child(item(
                "ed-ctx-refs",
                "Go to References",
                "editor.action.goToReferences",
            ))
            .child(item(
                "ed-ctx-fmt",
                "Format Document",
                "editor.action.formatDocument",
            ))
            .child(sep())
            .child(item("ed-ctx-hist", "Git: File History", "git.fileHistory"));

        div()
            .id("editor-ctx-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| {
                    this.editor_context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _e, _w, cx| {
                    this.editor_context_menu = None;
                    cx.notify();
                }),
            )
            .child(menu)
    }

    fn remove_workspace_folder(
        &mut self,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let removed = self
            .file_tree
            .as_mut()
            .is_some_and(|tree| tree.remove_root(root));
        if !removed {
            return;
        }
        self.watchers.retain(|w| w.root() != root);
        self.watchers.shrink_to_fit();
        self.invalidate_quick_open_index(cx);
        self.git_repos.retain(|r| !r.repo.root().starts_with(root));
        self.git_repos.shrink_to_fit();
        if self.active_git_repo >= self.git_repos.len() {
            self.active_git_repo = 0;
        }
        crate::memory::reclaim_memory_now();
        self.clamp_explorer_scroll();
        self.sync_title(window, cx);
        self.save_session(cx);
        cx.notify();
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
        if let ExplorerPrompt::ImportTheme { value } = prompt {
            self.import_theme_from_input(value.as_str(), cx);
            self.focus_active_editor(window, cx);
            cx.notify();
            return;
        }
        if let ExplorerPrompt::RenameAgentWorkspace { workspace_id, value } = prompt {
            self.finish_agent_workspace_rename(workspace_id, value.as_str(), window, cx);
            return;
        }
        if let ExplorerPrompt::NameNewAgent { pending, value } = prompt {
            self.finish_agent_launch(pending, value.as_str(), window, cx);
            return;
        }
        if let ExplorerPrompt::NameNewTerminal { cwd, value } = prompt {
            self.finish_standalone_terminal_launch(cwd, value.as_str(), window, cx);
            return;
        }
        if let ExplorerPrompt::RenameAgent { agent_id, value } = prompt {
            self.finish_agent_rename(agent_id, value.as_str(), window, cx);
            return;
        }
        if let ExplorerPrompt::RestartAgent { agent_id, value } = prompt {
            self.finish_agent_restart(agent_id, value.as_str(), window, cx);
            return;
        }
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        let mut changed_paths = Vec::new();
        match prompt {
            ExplorerPrompt::NewFile { parent, value } => {
                match tree.create_file(&parent, value.as_str()) {
                    Ok(path) => {
                        changed_paths.push(path.clone());
                        self.selected_tree_path = Some(path.clone());
                        self.open_or_focus_file(path, window, cx);
                    }
                    Err(err) => self.notice = Some(format!("New file failed: {err}")),
                }
            }
            ExplorerPrompt::NewFolder { parent, value } => {
                match tree.create_dir(&parent, value.as_str()) {
                    Ok(path) => {
                        tree.expand_dir(&path);
                        changed_paths.push(path.clone());
                        self.selected_tree_path = Some(path);
                    }
                    Err(err) => self.notice = Some(format!("New folder failed: {err}")),
                }
            }
            ExplorerPrompt::Rename { target, value } => {
                match tree.rename(&target, value.as_str()) {
                    Ok(new_path) => {
                        changed_paths.push(target);
                        changed_paths.push(new_path.clone());
                        self.selected_tree_path = Some(new_path);
                    }
                    Err(err) => self.notice = Some(format!("Rename failed: {err}")),
                }
            }
            ExplorerPrompt::ImportTheme { .. }
            | ExplorerPrompt::RenameAgentWorkspace { .. }
            | ExplorerPrompt::NameNewAgent { .. }
            | ExplorerPrompt::NameNewTerminal { .. }
            | ExplorerPrompt::RenameAgent { .. }
            | ExplorerPrompt::RestartAgent { .. } => unreachable!(),
        }
        self.clamp_explorer_scroll();
        if !changed_paths.is_empty() {
            self.invalidate_quick_open_index(cx);
            self.refresh_git_for_paths(&changed_paths, cx);
        }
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
                self.refresh_git_for_path(&target, cx);
                self.notice = Some("Deleted".to_string());
            }
            Err(err) => self.notice = Some(format!("Delete failed: {err}")),
        }
        cx.notify();
    }

    pub(super) fn check_for_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(
            self.update_status,
            UpdateStatus::Checking | UpdateStatus::Updating
        ) {
            if manual {
                self.notice = Some(if matches!(self.update_status, UpdateStatus::Updating) {
                    "Update is already in progress...".to_string()
                } else {
                    "Already checking for updates...".to_string()
                });
                cx.notify();
            }
            return;
        }

        let prev_available = match &self.update_status {
            UpdateStatus::Available(info) => Some(info.clone()),
            _ => None,
        };
        self.update_status = UpdateStatus::Checking;
        if manual {
            self.notice = Some("Checking for updates...".to_string());
            cx.notify();
        }

        let build_info = updater::current_build_info();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { updater::check_for_updates(&build_info) })
                .await;

            let _ = this.update(cx, |wb, cx| {
                if matches!(wb.update_status, UpdateStatus::Updating) {
                    return;
                }
                match result {
                    Ok(UpdateCheckOutcome::Available(info)) => {
                        if manual {
                            wb.notice = Some(info.notice_message());
                        }
                        wb.update_status = UpdateStatus::Available(info);
                    }
                    Ok(UpdateCheckOutcome::UpToDate) => {
                        wb.update_status = UpdateStatus::UpToDate;
                        if manual {
                            wb.notice = Some("fastIde is up to date".to_string());
                        }
                    }
                    Err(err) => {
                        if manual {
                            wb.notice = Some(format!("Update check failed: {err}"));
                        }
                        if let Some(prev) = prev_available {
                            wb.update_status = UpdateStatus::Available(prev);
                        } else {
                            wb.update_status = UpdateStatus::Error(err);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn trigger_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.update_status.clone() {
            UpdateStatus::Available(info) => {
                if cx.windows().len() > 1 {
                    self.notice = Some("Close other fastIde windows before updating".to_string());
                    cx.notify();
                    return;
                }
                self.pending_update_on_close = Some(info);
                self.update_status = UpdateStatus::Updating;
                self.notice = Some("Closing fastIde to apply update...".to_string());
                if self.request_close_window(window, cx) {
                    window.remove_window();
                } else {
                    cx.notify();
                }
            }
            UpdateStatus::Updating => {}
            _ => {
                self.check_for_updates(true, cx);
            }
        }
    }

    pub(super) fn launch_pending_update_if_any(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(info) = self.pending_update_on_close.take() else {
            return true;
        };
        if cx.windows().len() > 1 {
            self.update_status = UpdateStatus::Available(info);
            self.notice = Some("Close other fastIde windows before updating".to_string());
            cx.notify();
            return false;
        }
        self.save_session(cx);
        match updater::launch_external_updater(&info) {
            Ok(()) => true,
            Err(err) => {
                self.update_status = UpdateStatus::Available(info);
                self.notice = Some(format!("Failed to start updater: {err}"));
                cx.notify();
                false
            }
        }
    }

    pub(super) fn cancel_pending_update(&mut self) {
        if let Some(info) = self.pending_update_on_close.take() {
            self.update_status = UpdateStatus::Available(info);
        }
    }

    fn with_active_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut EditorView, &mut Window, &mut Context<EditorView>),
    ) {
        if let Some(editor) = self.focused_diff_editor(window, cx) {
            editor.update(cx, |e, cx| f(e, window, cx));
            self.sync_title(window, cx);
            cx.notify();
            return;
        }
        if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
            editor.update(cx, |e, cx| f(e, window, cx));
            self.sync_title(window, cx);
            cx.notify();
        }
    }

    fn switch_preset(&mut self, preset: Preset, cx: &mut Context<Self>) {
        let mut km = Keymap::from_preset(preset);
        if let Some(cfg_path) = user_config_path("keybindings.json") {
            let _ = km.apply_file(&cfg_path);
        }
        self.keymap = km;
        self.resolver.clear();
        self.notice = Some(format!("Keymap switched to '{}'", preset.name()));
        cx.notify();
    }

    fn open_find_bar(&mut self, with_replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = true;
        self.find_with_replace = with_replace;
        self.input_focus = InputFocus::FindQuery;
        let cs = self.find_case_sensitive;
        let ww = self.find_whole_word;
        let re = self.find_regex;
        let q = self.find_query.as_str().to_string();
        if !q.is_empty() {
            self.with_active_editor(window, cx, |e, _w, cx| {
                e.set_find_options(cs, ww, re, &q, cx);
            });
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn close_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = false;
        self.with_active_editor(window, cx, |e, _w, cx| e.clear_find(cx));
        if let Some(diff) = &self.git_diff {
            if let Some(left) = &diff.left_editor {
                left.update(cx, |e, cx| e.clear_find(cx));
            }
            if let Some(right) = &diff.right_editor {
                right.update(cx, |e, cx| e.clear_find(cx));
            }
        }
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    fn handle_find_input_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_find = self.input_focus == InputFocus::FindQuery;
        let outcome = if is_find {
            self.find_query.handle_key(event, cx)
        } else {
            self.replace_query.handle_key(event, cx)
        };
        match outcome {
            TextInputOutcome::Escape => {
                self.close_find_bar(window, cx);
            }
            TextInputOutcome::Tab if self.find_with_replace => {
                self.input_focus = if is_find {
                    InputFocus::ReplaceQuery
                } else {
                    InputFocus::FindQuery
                };
                cx.notify();
            }
            TextInputOutcome::Enter | TextInputOutcome::EnterBackward => {
                if !is_find {
                    let q = self.find_query.as_str().to_string();
                    let r = self.replace_query.as_str().to_string();
                    self.with_active_editor(window, cx, |e, w, cx| {
                        e.replace_current(&q, &r, w, cx)
                    });
                } else {
                    let backward = outcome == TextInputOutcome::EnterBackward;
                    self.with_active_editor(window, cx, |e, w, cx| e.find_step(backward, w, cx));
                }
            }
            TextInputOutcome::Changed => {
                if is_find {
                    let q = self.find_query.as_str().to_string();
                    let cs = self.find_case_sensitive;
                    let ww = self.find_whole_word;
                    let re = self.find_regex;
                    self.with_active_editor(window, cx, |e, _w, cx| {
                        e.set_find_options(cs, ww, re, &q, cx);
                    });
                }
                cx.notify();
            }
            TextInputOutcome::Handled => {
                cx.notify();
            }
            TextInputOutcome::Tab | TextInputOutcome::Ignored => {}
        }
    }

    fn handle_explorer_prompt_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = &mut self.explorer_prompt else {
            return;
        };
        match prompt_value_mut(p).handle_key(event, cx) {
            TextInputOutcome::Escape => {
                self.explorer_prompt = None;
                self.focus_active_editor(window, cx);
                cx.notify();
            }
            TextInputOutcome::Enter | TextInputOutcome::EnterBackward => {
                self.confirm_explorer_prompt(window, cx);
            }
            TextInputOutcome::Changed | TextInputOutcome::Handled => cx.notify(),
            TextInputOutcome::Tab | TextInputOutcome::Ignored => {}
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_confirm.is_some() {
            self.handle_close_confirm_key(event, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.layout_modal_open {
            if event.keystroke.key == "escape" {
                self.layout_modal_open = false;
                self.focus_active_editor(window, cx);
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        {
            let mods = event.keystroke.modifiers;
            let key_lc = event.keystroke.key.to_ascii_lowercase();
            if (mods.control && !mods.alt && key_lc == "q")
                || (mods.alt && !mods.control && key_lc == "f4")
            {
                if self.request_close_window(window, cx) {
                    window.remove_window();
                } else {
                    cx.notify();
                }
                cx.stop_propagation();
                return;
            }
        }
        if (self.git_repo_context_menu.is_some()
            || self.explorer_context_menu.is_some()
            || self.editor_context_menu.is_some())
            && event.keystroke.key == "escape"
        {
            self.git_repo_context_menu = None;
            self.explorer_context_menu = None;
            self.editor_context_menu = None;
            cx.notify();
            cx.stop_propagation();
            return;
        }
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

        if self.active_menu.is_some() && event.keystroke.key == "escape" {
            self.active_menu = None;
            cx.notify();
            cx.stop_propagation();
            return;
        }

        // Terminal focus: workbench shortcuts (like VS Code's `commandsToSkipShell`)
        // bypass the PTY, while shell essentials (Ctrl+C/D/Z/L/R/A/E/U/W/K, Ctrl+B,
        // Ctrl+Shift+C/V, typing, arrows, Escape) go straight to the terminal.
        if self.input_focus == InputFocus::Terminal && self.terminal_open {
            let mods = event.keystroke.modifiers;
            let key_lc = event.keystroke.key.to_ascii_lowercase();
            let is_skip_shell = terminal_skips_shell(
                mods.control,
                mods.shift,
                mods.alt,
                &key_lc,
                event.keystroke.key_char.as_deref(),
            );
            if !is_skip_shell {
                self.handle_terminal_key(event, cx);
                cx.stop_propagation();
                return;
            }
        }

        // In-file Find / Replace focus
        if self.find_open
            && matches!(
                self.input_focus,
                InputFocus::FindQuery | InputFocus::ReplaceQuery
            )
        {
            self.handle_find_input_key(event, window, cx);
            cx.stop_propagation();
            return;
        }

        // Global Search input focus
        if self.left_open
            && self.left_panel == LeftPanel::Search
            && self.input_focus == InputFocus::GlobalSearch
        {
            let outcome = self.global_search_query.handle_key(event, cx);
            match outcome {
                TextInputOutcome::Escape => {
                    self.focus_active_editor(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                TextInputOutcome::Tab => {
                    self.input_focus = InputFocus::GlobalReplace;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                TextInputOutcome::Enter
                | TextInputOutcome::EnterBackward
                | TextInputOutcome::Changed => {
                    self.run_global_search();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                TextInputOutcome::Handled => {
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                TextInputOutcome::Ignored => {}
            }
        }

        // Global Replace input focus
        if self.left_open
            && self.left_panel == LeftPanel::Search
            && self.input_focus == InputFocus::GlobalReplace
        {
            let outcome = self.global_replace_query.handle_key(event, cx);
            match outcome {
                TextInputOutcome::Escape => {
                    self.focus_active_editor(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                TextInputOutcome::Tab => {
                    self.input_focus = InputFocus::GlobalSearch;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                TextInputOutcome::Enter | TextInputOutcome::EnterBackward => {
                    self.run_global_replace(cx);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                TextInputOutcome::Changed | TextInputOutcome::Handled => {
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                TextInputOutcome::Ignored => {}
            }
        }

        // Git Commit message input focus
        if self.input_focus == InputFocus::GitCommit
            && self.handle_commit_input_key(event, window, cx)
        {
            cx.stop_propagation();
            return;
        }

        // Dismiss inline completions on Escape before multi-cursor, Find bar, or diff close.
        if event.keystroke.key == "escape" {
            if let Some(editor) = self
                .focused_diff_editor(window, cx)
                .or_else(|| self.tabs.get(self.active_tab).cloned())
            {
                if editor.update(cx, |e, cx| e.dismiss_inline_completions(cx)) {
                    cx.stop_propagation();
                    return;
                }
            }
        }

        // Global keymap resolver (VSCode preset + user JSONC overrides + chords + `when`)
        let mods = event.keystroke.modifiers;
        let key_lc = event.keystroke.key.to_ascii_lowercase();
        let is_function_key = key_lc.starts_with('f')
            && key_lc.len() >= 2
            && key_lc[1..].chars().all(|c| c.is_ascii_digit());
        let is_escape = key_lc == "escape";
        let had_pending_chord = !self.resolver.pending().is_empty();
        let should_resolve = mods.control
            || mods.alt
            || mods.platform
            || is_function_key
            || is_escape
            || had_pending_chord;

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
                if is_escape && !had_pending_chord {
                    if self.find_open {
                        self.close_find_bar(window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if self.diff_open {
                        self.close_git_diff();
                        self.focus_active_editor(window, cx);
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    if self.git_graph_open {
                        self.close_git_graph();
                        self.focus_active_editor(window, cx);
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                }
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
        self.explorer_scroll_row = (self.explorer_scroll_row as isize + delta_rows).max(0) as usize;
        self.clamp_explorer_scroll();
        cx.notify();
    }

    pub(super) fn effective_terminal_height(&self, window: &Window) -> f32 {
        clamp_terminal_height(
            self.terminal_height,
            f32::from(window.viewport_size().height),
            self.chrome_height(),
        )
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.resizing else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.resizing = None;
            return;
        }
        let vp = window.viewport_size();
        let max_sidebar_w = (f32::from(vp.width) - 120.0).max(MAX_SIDEBAR_WIDTH);
        let chrome_h = self.chrome_height();
        let max_term_h = (f32::from(vp.height) - chrome_h).max(MIN_TERMINAL_HEIGHT);
        match drag.target {
            ResizeTarget::LeftSidebar => {
                let delta = f32::from(event.position.x) - drag.start_pos;
                self.left_width = (drag.start_size + delta).clamp(MIN_SIDEBAR_WIDTH, max_sidebar_w);
            }
            ResizeTarget::RightSidebar => {
                let delta = drag.start_pos - f32::from(event.position.x);
                self.right_width =
                    (drag.start_size + delta).clamp(MIN_SIDEBAR_WIDTH, max_sidebar_w);
            }
            ResizeTarget::Terminal => {
                let delta = if self.layout.terminal == TerminalSlot::Top {
                    f32::from(event.position.y) - drag.start_pos
                } else {
                    drag.start_pos - f32::from(event.position.y)
                };
                let next_h = (drag.start_size + delta).clamp(MIN_TERMINAL_HEIGHT, max_term_h);
                self.terminal_height = next_h;
                if next_h >= max_term_h - TABS_BAR_HEIGHT {
                    self.terminal_maximized = true;
                } else {
                    self.terminal_maximized = false;
                }
                self.sync_terminal_sizes(window);
            }
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, _event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.resizing.take().is_some() {
            self.save_session(cx);
        }
    }

    fn render_menu_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let look = topbar_look(self.ui_style, &tokens);
        let is_active = window.is_window_active();
        let is_maximized = window.is_maximized();
        let bar_bg = look.bg;
        let item_fg = if is_active {
            look.fg
        } else {
            tokens.fg_secondary
        };
        let title_fg = if is_active {
            hsla(t.tab_inactive_fg)
        } else {
            hsla(t.muted_fg)
        };
        let workspace = self
            .file_tree
            .as_ref()
            .map(|tree| tree.root_name().to_string())
            .unwrap_or_else(|| "fastIde".to_string());
        let title_text = self
            .tabs
            .get(self.active_tab)
            .map(|ed| {
                let v = ed.read(cx);
                let name = v
                    .file_path()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .unwrap_or("Untitled");
                if v.is_dirty() {
                    format!("● {name} — {workspace}")
                } else {
                    format!("{name} — {workspace}")
                }
            })
            .unwrap_or(workspace);

        let mut bar = div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .w_full()
            .h(px(metrics.titlebar_height))
            .flex()
            .items_center()
            .bg(bar_bg)
            .text_size(px(12.0))
            .text_color(item_fg)
            .border_b_1()
            .border_color(look.border);
        if look.border_thick {
            bar = bar.border_b_2();
        }

        let logo = || img(Arc::clone(&self.app_logo)).w(px(18.0)).h(px(18.0));
        let mut brand_inner = div().flex().items_center().gap(px(6.0));
        if look.show_logo {
            brand_inner = brand_inner.child(logo());
        }
        if !look.brand_label.is_empty() {
            brand_inner = brand_inner.child(
                div()
                    .text_size(px(11.5))
                    .text_color(look.brand_fg)
                    .child(look.brand_label),
            );
        }
        let flush_brand = look.brand_bg.is_some() && look.menu_radius == 0.0;
        let mut brand = div()
            .pl(px(if flush_brand { 0.0 } else { 12.0 }))
            .pr(px(8.0))
            .h_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |e, window, _| {
                if e.click_count >= 2 {
                    window.zoom_window();
                } else {
                    window.start_window_move();
                }
            });
        if look.traffic_dots {
            brand = brand.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .children([0xff5f57u32, 0xfebc2e, 0x28c840].map(|c| {
                        div()
                            .w(px(9.0))
                            .h(px(9.0))
                            .rounded(px(5.0))
                            .bg(rgb(c))
                    })),
            );
        }
        if let Some(bg) = look.brand_bg {
            let brand_badge = if flush_brand {
                div()
                    .h_full()
                    .px(px(14.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .bg(bg)
                    .child(brand_inner)
            } else {
                div()
                    .h(px(26.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .rounded(px(if look.menu_radius > 8.0 {
                        metrics.control_radius
                    } else {
                        look.menu_radius
                    }))
                    .bg(bg)
                    .child(brand_inner)
            };
            brand = brand.child(brand_badge);
        } else {
            brand = brand.child(brand_inner);
        }
        bar = bar.child(brand);

        for id in MenuId::ALL {
            let active = self.active_menu == Some(id);
            let mut button = div()
                .id((id.label(), usize::MAX))
                .relative()
                .h(px(26.0))
                .px(px(look.menu_pad_x))
                .mx(px(2.0))
                .rounded(px(look.menu_radius))
                .flex()
                .items_center()
                .cursor(CursorStyle::PointingHand)
                .bg(if active {
                    tokens.selected_bg
                } else {
                    bar_bg
                })
                .text_color(if active {
                    tokens.selected_fg
                } else {
                    item_fg
                })
                .hover(|s| s.bg(tokens.selected_bg).text_color(tokens.selected_fg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        this.active_menu = if this.active_menu == Some(id) {
                            None
                        } else {
                            Some(id)
                        };
                        cx.notify();
                        cx.stop_propagation();
                    }),
                )
                .child(self.ui_lang().menu_bar_label(id.label()));

            if active {
                button = button.child(self.render_menu_dropdown(id, cx));
            }
            bar = bar.child(button);
        }

        // Draggable titlebar spacer hosting the centered Command Palette trigger.
        let mut bar = bar.child(
            div()
                .id("window-titlebar-drag")
                .flex_1()
                .h_full()
                .px(px(12.0))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .window_control_area(WindowControlArea::Drag)
                .on_mouse_down(MouseButton::Left, |e, window, _| {
                    if e.click_count >= 2 {
                        window.zoom_window();
                    } else {
                        window.start_window_move();
                    }
                })
                .on_mouse_down(MouseButton::Right, |e, window, _| {
                    window.show_window_menu(e.position);
                })
                .child(
                    div()
                        .id("titlebar-command-pill")
                        .w_full()
                        .max_w(px(520.0))
                        .h(px(26.0))
                        .px(px(12.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(10.0))
                        .rounded(px(look.menu_radius.max(metrics.control_radius)))
                        .bg(look.command_bg)
                        .border_1()
                        .border_color(look.command_border)
                        .text_size(px(12.0))
                        .text_color(if is_active { look.command_fg } else { title_fg })
                        .cursor(CursorStyle::PointingHand)
                        .hover(move |s| s.border_color(tokens.border_strong))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, w, cx| {
                                cx.stop_propagation();
                                this.open_palette(PaletteMode::Commands, w, cx);
                            }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(title_text),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(metrics.control_radius.min(3.0)))
                                .bg(look.kbd_bg)
                                .border_1()
                                .border_color(tokens.border_subtle)
                                .text_size(px(10.0))
                                .text_color(tokens.fg_muted)
                                .child("Ctrl+P"),
                        ),
                ),
        );

        bar = bar.child(self.render_topbar_live_info(&look, cx));

        match &self.update_status {
            UpdateStatus::Available(info) => {
                let label = info.button_label();
                bar = bar.child(
                    div()
                        .id("menu-bar-update-btn")
                        .mr(px(8.0))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .cursor(CursorStyle::PointingHand)
                        .bg(hsla(t.status_bar_bg))
                        .text_color(hsla(t.status_bar_fg))
                        .text_size(px(11.0))
                        .hover(|s| s.bg(hsla(t.status_bar_chord_bg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, window, cx| {
                                this.active_menu = None;
                                this.trigger_update(window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(icons::icon(icons::CLOUD_DOWNLOAD, 13.0))
                        .child(label),
                );
            }
            UpdateStatus::Updating => {
                bar = bar.child(
                    div()
                        .mr(px(8.0))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .text_size(px(11.0))
                        .text_color(tokens.fg_secondary)
                        .child("Updating..."),
                );
            }
            _ => {}
        }

        bar = bar.child(self.render_titlebar_ui_style_badge(cx));

        // Modern theme-matched window controls (Minimize, Maximize/Restore, Close).
        let max_icon = if is_maximized {
            icons::CHROME_RESTORE
        } else {
            icons::CHROME_MAXIMIZE
        };
        bar = bar
            .child(
                div()
                    .id("window-btn-minimize")
                    .w(px(44.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::PointingHand)
                    .text_color(item_fg)
                    .hover(|s| s.bg(tokens.selected_bg).text_color(tokens.selected_fg))
                    .window_control_area(WindowControlArea::Min)
                    .on_mouse_down(MouseButton::Left, |_e, window, cx| {
                        window.minimize_window();
                        cx.stop_propagation();
                    })
                    .child(icons::icon(icons::CHROME_MINIMIZE, 14.0)),
            )
            .child(
                div()
                    .id("window-btn-maximize")
                    .w(px(44.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::PointingHand)
                    .text_color(item_fg)
                    .hover(|s| s.bg(tokens.selected_bg).text_color(tokens.selected_fg))
                    .window_control_area(WindowControlArea::Max)
                    .on_mouse_down(MouseButton::Left, |_e, window, cx| {
                        window.zoom_window();
                        cx.stop_propagation();
                    })
                    .child(icons::icon(max_icon, 14.0)),
            )
            .child(
                div()
                    .id("window-btn-close")
                    .w(px(44.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::PointingHand)
                    .text_color(item_fg)
                    .hover(|s| s.bg(rgb(0xe81123)).text_color(rgb(0xffffff)))
                    .window_control_area(WindowControlArea::Close)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, window, cx| {
                            if this.request_close_window(window, cx) {
                                window.remove_window();
                            } else {
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(icons::icon(icons::CHROME_CLOSE, 14.0)),
            );

        if look.cyber_stripe {
            bar = bar.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .bottom(px(0.0))
                    .w(px(220.0))
                    .h(px(2.0))
                    .flex()
                    .flex_row()
                    .child(div().flex_1().h_full().bg(tokens.accent))
                    .child(div().flex_1().h_full().bg(tokens.danger))
                    .child(div().flex_1().h_full().bg(tokens.canvas_bg)),
            );
        }
        if look.hazard_stripe {
            bar = bar.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .bottom(px(0.0))
                    .w_full()
                    .h(px(2.0))
                    .flex()
                    .flex_row()
                    .children((0..64).map(move |i| {
                        div().flex_1().h_full().bg(if i % 2 == 0 {
                            tokens.accent
                        } else {
                            tokens.canvas_bg
                        })
                    })),
            );
        }

        bar
    }

    fn attach_window_resize_handles(&self, mut root: gpui::Stateful<gpui::Div>, window: &Window) -> gpui::Stateful<gpui::Div> {
        if !matches!(window.window_decorations(), Decorations::Client { .. })
            || window.is_maximized()
        {
            return root;
        }
        const EDGE: f32 = 5.0;
        const CORNER: f32 = 10.0;
        root = root
            // Top edge
            .child(
                div()
                    .id("win-resize-top")
                    .absolute()
                    .top(px(0.0))
                    .left(px(CORNER))
                    .right(px(CORNER))
                    .h(px(EDGE))
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(MouseButton::Left, |_e, w, cx| {
                        w.start_window_resize(ResizeEdge::Top);
                        cx.stop_propagation();
                    }),
            )
            // Bottom edge
            .child(
                div()
                    .id("win-resize-bottom")
                    .absolute()
                    .bottom(px(0.0))
                    .left(px(CORNER))
                    .right(px(CORNER))
                    .h(px(EDGE))
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(MouseButton::Left, |_e, w, cx| {
                        w.start_window_resize(ResizeEdge::Bottom);
                        cx.stop_propagation();
                    }),
            )
            // Left edge
            .child(
                div()
                    .id("win-resize-left")
                    .absolute()
                    .left(px(0.0))
                    .top(px(CORNER))
                    .bottom(px(CORNER))
                    .w(px(EDGE))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_mouse_down(MouseButton::Left, |_e, w, cx| {
                        w.start_window_resize(ResizeEdge::Left);
                        cx.stop_propagation();
                    }),
            )
            // Right edge
            .child(
                div()
                    .id("win-resize-right")
                    .absolute()
                    .right(px(0.0))
                    .top(px(CORNER))
                    .bottom(px(CORNER))
                    .w(px(EDGE))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_mouse_down(MouseButton::Left, |_e, w, cx| {
                        w.start_window_resize(ResizeEdge::Right);
                        cx.stop_propagation();
                    }),
            )
            // Top-left corner
            .child(
                div()
                    .id("win-resize-tl")
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .w(px(CORNER))
                    .h(px(CORNER))
                    .cursor(CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(MouseButton::Left, |_e, w, cx| {
                        w.start_window_resize(ResizeEdge::TopLeft);
                        cx.stop_propagation();
                    }),
            )
            // Top-right corner
            .child(
                div()
                    .id("win-resize-tr")
                    .absolute()
                    .top(px(0.0))
                    .right(px(0.0))
                    .w(px(CORNER))
                    .h(px(CORNER))
                    .cursor(CursorStyle::ResizeUpRightDownLeft)
                    .on_mouse_down(MouseButton::Left, |_e, w, cx| {
                        w.start_window_resize(ResizeEdge::TopRight);
                        cx.stop_propagation();
                    }),
            )
            // Bottom-left corner
            .child(
                div()
                    .id("win-resize-bl")
                    .absolute()
                    .bottom(px(0.0))
                    .left(px(0.0))
                    .w(px(CORNER))
                    .h(px(CORNER))
                    .cursor(CursorStyle::ResizeUpRightDownLeft)
                    .on_mouse_down(MouseButton::Left, |_e, w, cx| {
                        w.start_window_resize(ResizeEdge::BottomLeft);
                        cx.stop_propagation();
                    }),
            )
            // Bottom-right corner
            .child(
                div()
                    .id("win-resize-br")
                    .absolute()
                    .bottom(px(0.0))
                    .right(px(0.0))
                    .w(px(CORNER))
                    .h(px(CORNER))
                    .cursor(CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(MouseButton::Left, |_e, w, cx| {
                        w.start_window_resize(ResizeEdge::BottomRight);
                        cx.stop_propagation();
                    }),
            );
        root
    }

    fn render_menu_dropdown(&self, id: MenuId, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let tokens = self.ui_tokens();
        let mut list = div()
            .absolute()
            .top(px(self.ui_metrics().titlebar_height))
            .left(px(0.0))
            .w(px(260.0))
            .py(px(4.0))
            .flex()
            .flex_col()
            .bg(hsla(t.palette_bg))
            .border_1()
            .border_color(hsla(t.palette_border));

        for (idx, entry) in menu_entries(id).iter().enumerate() {
            match entry {
                MenuEntry::Separator => {
                    list = list.child(
                        div()
                            .h(px(1.0))
                            .w_full()
                            .my(px(4.0))
                            .bg(hsla(t.panel_border)),
                    );
                }
                MenuEntry::Item {
                    label,
                    command,
                    accel,
                } => {
                    let command = *command;
                    list = list.child(
                        div()
                            .id((id.label(), idx))
                            .h(px(26.0))
                            .px(px(12.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(24.0))
                            .cursor(CursorStyle::PointingHand)
                            .text_color(hsla(t.sidebar_fg))
                            .hover(|s| {
                                s.bg(tokens.selected_bg)
                                    .text_color(tokens.selected_fg)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    cx.stop_propagation();
                                    this.active_menu = None;
                                    this.execute_command(command, w, cx);
                                }),
                            )
                            .child(self.ui_lang().menu_item_label(label))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(*accel),
                            ),
                    );
                }
            }
        }

        list
    }

    pub(super) fn is_explorer_side_open(&self) -> bool {
        match self.layout.explorer {
            PanelSlot::Left => self.left_open,
            PanelSlot::Right => self.right_open,
            PanelSlot::Hidden => false,
        }
    }

    fn is_git_side_open(&self) -> bool {
        match self.layout.git {
            PanelSlot::Left => self.left_open,
            PanelSlot::Right => self.right_open,
            PanelSlot::Hidden => false,
        }
    }

    pub(super) fn set_explorer_side_open(&mut self, open: bool, cx: &mut Context<Self>) {
        let prev_left = self.left_open;
        let prev_right = self.right_open;
        match self.layout.explorer {
            PanelSlot::Left => self.left_open = open,
            PanelSlot::Right => self.right_open = open,
            PanelSlot::Hidden if open => {
                self.layout.explorer = PanelSlot::Left;
                self.layout.preset = layout::LayoutPreset::Custom;
                self.left_open = true;
                self.save_session(cx);
            }
            PanelSlot::Hidden => {}
        }
        if prev_left != self.left_open || prev_right != self.right_open {
            self.terminal_layout.set(None);
        }
    }

    pub(super) fn open_git_side(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.layout.git {
            PanelSlot::Left => {
                self.left_open = true;
            }
            PanelSlot::Right => {
                self.right_open = true;
            }
            PanelSlot::Hidden => {
                self.layout.git = PanelSlot::Right;
                self.layout.preset = layout::LayoutPreset::Custom;
                self.right_open = true;
                self.save_session(cx);
            }
        }
        self.terminal_layout.set(None);
        if self.left_panel == LeftPanel::Agents && self.terminal_maximized {
            self.terminal_maximized = false;
            self.sync_terminal_sizes(w);
        }
        self.refresh_git(cx);
        cx.notify();
    }

    pub(super) fn toggle_git_side(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let now_open = match self.layout.git {
            PanelSlot::Left => {
                self.left_open = !self.left_open;
                self.left_open
            }
            PanelSlot::Right => {
                self.right_open = !self.right_open;
                self.right_open
            }
            PanelSlot::Hidden => {
                self.layout.git = PanelSlot::Right;
                self.layout.preset = layout::LayoutPreset::Custom;
                self.right_open = true;
                self.save_session(cx);
                true
            }
        };
        self.terminal_layout.set(None);
        if now_open {
            if self.left_panel == LeftPanel::Agents && self.terminal_maximized {
                self.terminal_maximized = false;
                self.sync_terminal_sizes(w);
            }
            self.refresh_git(cx);
        }
        cx.notify();
    }

    fn render_activity_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let explorer_side_open = self.is_explorer_side_open();
        let explorer_active = explorer_side_open && self.left_panel == LeftPanel::Explorer;
        let search_active = explorer_side_open && self.left_panel == LeftPanel::Search;
        let agents_active = explorer_side_open && self.left_panel == LeftPanel::Agents;
        let scm_active = self.is_git_side_open();

        div()
            .w(px(ACTIVITY_BAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(6.0))
            .bg(tokens.chrome_bg)
            .child(self.activity_button(
                "ab-explorer",
                icons::FILES,
                explorer_active,
                cx.listener(|this, _e, w, cx| this.activate_explorer_panel(w, cx)),
            ))
            .child(self.activity_button(
                "ab-search",
                icons::SEARCH,
                search_active,
                cx.listener(|this, _e, w, cx| this.activate_search_panel(w, cx)),
            ))
            .child(self.activity_button(
                "ab-agents",
                icons::AGENTS,
                agents_active,
                cx.listener(|this, _e, w, cx| this.activate_agents_panel(w, cx)),
            ))
            .child(self.activity_button(
                "ab-scm",
                icons::SOURCE_CONTROL,
                scm_active,
                cx.listener(|this, _e, w, cx| this.toggle_git_side(w, cx)),
            ))
            .child(div().flex_1())
            .child(self.activity_button(
                "ab-settings",
                icons::SETTINGS_GEAR,
                false,
                cx.listener(|this, _e, w, cx| {
                    this.execute_command("workbench.action.openSettingsJson", w, cx);
                }),
            ))
    }

    fn activity_button(
        &self,
        id: &'static str,
        glyph: &'static str,
        active: bool,
        on_click: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let inactive_bg = tokens.chrome_bg;
        let hover_bg = tokens.hover_bg;
        // Rounded icon well; the active item gets a left accent pill indicator.
        let well = div()
            .w(px(38.0))
            .h(px(36.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(metrics.control_radius))
            .bg(if active { tokens.selected_bg } else { inactive_bg })
            .text_color(if active { tokens.selected_fg } else { tokens.fg_muted })
            .hover(move |s| {
                if active {
                    s
                } else {
                    s.bg(hover_bg).text_color(tokens.fg_primary)
                }
            })
            .child(icons::icon(glyph, 22.0));
        div()
            .id(id)
            .relative()
            .w_full()
            .h(px(44.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::PointingHand)
            .on_mouse_down(MouseButton::Left, on_click)
            .child(well)
            .children(active.then(|| {
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(12.0))
                    .w(px(3.0))
                    .h(px(20.0))
                    .rounded(px(2.0))
                    .bg(tokens.accent)
            }))
    }

    fn render_left_sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let panel = self.render_left_sidebar_panel(cx);
        // Docked styles without the vertical Activity Bar keep every sidebar view reachable via a segmented switcher.
        if self.ui_metrics().show_activity_bar && self.layout.activity_bar {
            return panel;
        }
        div()
            .w_full()
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(self.ui_tokens().chrome_bg)
            .child(self.render_sidebar_segments(cx))
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(panel))
            .into_any_element()
    }

    fn render_left_sidebar_panel(&self, cx: &Context<Self>) -> AnyElement {
        if self.left_panel == LeftPanel::Agents {
            return self.render_agents_sidebar(cx).into_any_element();
        }
        let t = &self.theme;
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let header = match self.left_panel {
            LeftPanel::Explorer => "EXPLORER",
            LeftPanel::Search => "SEARCH",
            LeftPanel::Agents => "AGENTS",
        };

        let mut content = div()
            .w_full()
            .h_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(tokens.chrome_bg)
            .text_color(tokens.fg_secondary)
            .overflow_hidden()
            .child(
                div()
                    .h(px(metrics.header_height))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.0))
                    .text_color(tokens.fg_secondary)
                    .child(header)
                    .child(self.render_explorer_toolbar(cx)),
            );

        match self.left_panel {
            LeftPanel::Explorer => {
                if let Some(prompt) = &self.explorer_prompt {
                    if !matches!(
                        prompt,
                        ExplorerPrompt::NameNewAgent { .. }
                            | ExplorerPrompt::NameNewTerminal { .. }
                    ) {
                        let (tag, val) = match prompt {
                            ExplorerPrompt::NewFile { value, .. } => ("New File:", value),
                            ExplorerPrompt::NewFolder { value, .. } => ("New Folder:", value),
                            ExplorerPrompt::Rename { value, .. } => ("Rename:", value),
                            ExplorerPrompt::ImportTheme { value } => {
                                ("Theme (.vsix/.json):", value)
                            }
                            ExplorerPrompt::RenameAgentWorkspace { value, .. } => {
                                ("Workspace name:", value)
                            }
                            ExplorerPrompt::RenameAgent { value, .. }
                            | ExplorerPrompt::RestartAgent { value, .. } => ("Agent name:", value),
                            ExplorerPrompt::NameNewAgent { .. }
                            | ExplorerPrompt::NameNewTerminal { .. } => unreachable!(),
                        };
                        content = content.child(
                            div()
                                .mx(px(8.0))
                                .mb(px(6.0))
                                .px(px(8.0))
                                .py(px(4.0))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .bg(hsla(t.palette_input_bg))
                                .border_1()
                                .border_color(hsla(t.tab_active_top_border))
                                .text_size(px(12.0))
                                .text_color(hsla(t.editor_fg))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_color(hsla(t.muted_fg))
                                        .child(tag),
                                )
                                .child(div().flex_1().overflow_hidden().child(val.render_inline(
                                    true,
                                    "",
                                    hsla(t.editor_fg),
                                    hsla(t.muted_fg),
                                    hsla(t.selection_bg),
                                    hsla(t.editor_fg),
                                ))),
                        );
                    }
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
                            .text_color(tokens.fg_secondary)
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
                        let remove_path = row.path.clone();
                        let is_dir = row.is_dir;
                        let is_root = row.is_root;
                        let badge = row.icon.badge;
                        let badge_color = rgb(row.icon.color);
                        let name = row.name.clone();

                        let row_hover = tokens.hover_bg;
                        let mut row_el = div()
                            .id(("tree-row", self.explorer_scroll_row + idx))
                            .h(px(if is_root { 25.0 } else { 22.0 }))
                            .mx(px(4.0))
                            .pl(px(indent))
                            .pr(px(8.0))
                            .rounded(px(metrics.control_radius))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .cursor(CursorStyle::PointingHand)
                            .bg(if is_selected {
                                tokens.selected_bg
                            } else {
                                tokens.chrome_bg
                            })
                            .hover(move |s| {
                                if is_selected {
                                    s
                                } else {
                                    s.bg(row_hover)
                                }
                            })
                            .text_size(px(if is_root { 12.0 } else { 13.0 }))
                            .text_color(if is_selected {
                                tokens.selected_fg
                            } else if is_root {
                                tokens.fg_primary
                            } else {
                                tokens.fg_secondary
                            })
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
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener({
                                    let ctx_path = row.path.clone();
                                    move |this, e: &MouseDownEvent, _w, cx| {
                                        cx.stop_propagation();
                                        this.selected_tree_path = Some(ctx_path.clone());
                                        this.git_repo_context_menu = None;
                                        this.editor_context_menu = None;
                                        this.explorer_context_menu =
                                            Some((ctx_path.clone(), is_dir, is_root, e.position));
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(
                                div()
                                    .w(px(18.0))
                                    .flex_shrink_0()
                                    .text_size(px(10.0))
                                    .text_color(if is_selected { tokens.selected_fg } else { badge_color.into() })
                                    .child(badge),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(if is_root { name.to_uppercase() } else { name }),
                            );

                        if is_root {
                            row_el = row_el
                                .border_t_1()
                                .border_color(hsla(t.panel_border))
                                .child(
                                    div()
                                        .id(("tree-root-remove", self.explorer_scroll_row + idx))
                                        .px(px(4.0))
                                        .text_size(px(11.0))
                                        .text_color(tokens.fg_secondary)
                                        .hover(|s| s.text_color(tokens.fg_primary))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _e, w, cx| {
                                                cx.stop_propagation();
                                                this.remove_workspace_folder(&remove_path, w, cx);
                                            }),
                                        )
                                        .child("×"),
                                );
                        }

                        tree_list = tree_list.child(row_el);
                    }
                    content = content.child(tree_list);
                }
            }
            // Agents returned early above through `render_agents_sidebar`.
            LeftPanel::Agents => {}
            LeftPanel::Search => {
                let focused = self.input_focus == InputFocus::GlobalSearch;
                let rep_focused = self.input_focus == InputFocus::GlobalReplace;
                let input_display = self.global_search_query.render_inline(
                    focused,
                    "Search in workspace...",
                    hsla(t.editor_fg),
                    hsla(t.muted_fg),
                    hsla(t.selection_bg),
                    hsla(t.tab_active_top_border),
                );
                let rep_display = self.global_replace_query.render_inline(
                    rep_focused,
                    "Replace in workspace...",
                    hsla(t.editor_fg),
                    hsla(t.muted_fg),
                    hsla(t.selection_bg),
                    hsla(t.tab_active_top_border),
                );

                content = content
                    .child(
                        div()
                            .mx(px(10.0))
                            .mb(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id("global-search-input")
                                    .flex_1()
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .bg(hsla(t.palette_input_bg))
                                    .border_1()
                                    .border_color(if focused {
                                        hsla(t.tab_active_top_border)
                                    } else {
                                        hsla(t.panel_border)
                                    })
                                    .text_size(px(12.0))
                                    .text_color(if self.global_search_query.is_empty() {
                                        hsla(t.muted_fg)
                                    } else {
                                        hsla(t.editor_fg)
                                    })
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _e, w, cx| {
                                            cx.stop_propagation();
                                            this.input_focus = InputFocus::GlobalSearch;
                                            w.focus(&this.focus_handle, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child(input_display),
                            )
                            .child(
                                div()
                                    .id("global-search-regex")
                                    .px(px(6.0))
                                    .py(px(5.0))
                                    .cursor(CursorStyle::PointingHand)
                                    .border_1()
                                    .border_color(if self.global_search_regex {
                                        hsla(t.tab_active_top_border)
                                    } else {
                                        hsla(t.panel_border)
                                    })
                                    .bg(if self.global_search_regex {
                                        tokens.selected_bg
                                    } else {
                                        hsla(t.palette_input_bg)
                                    })
                                    .text_size(px(11.0))
                                    .text_color(if self.global_search_regex {
                                        tokens.selected_fg
                                    } else {
                                        hsla(t.editor_fg)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _e, _w, cx| {
                                            this.global_search_regex = !this.global_search_regex;
                                            this.run_global_search();
                                            cx.notify();
                                        }),
                                    )
                                    .child(".*"),
                            ),
                    )
                    .child(
                        div()
                            .mx(px(10.0))
                            .mb(px(8.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id("global-replace-input")
                                    .flex_1()
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .bg(hsla(t.palette_input_bg))
                                    .border_1()
                                    .border_color(if rep_focused {
                                        hsla(t.tab_active_top_border)
                                    } else {
                                        hsla(t.panel_border)
                                    })
                                    .text_size(px(12.0))
                                    .text_color(if self.global_replace_query.is_empty() {
                                        hsla(t.muted_fg)
                                    } else {
                                        hsla(t.editor_fg)
                                    })
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _e, w, cx| {
                                            cx.stop_propagation();
                                            this.input_focus = InputFocus::GlobalReplace;
                                            w.focus(&this.focus_handle, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child(rep_display),
                            )
                            .child(
                                div()
                                    .id("global-replace-all")
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .cursor(CursorStyle::PointingHand)
                                    .bg(tokens.accent)
                                    .text_size(px(11.0))
                                    .text_color(tokens.accent_fg)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _e, _w, cx| {
                                            this.run_global_replace(cx);
                                            cx.notify();
                                        }),
                                    )
                                    .child("All"),
                            ),
                    );

                content = content.child(
                    div()
                        .px(px(10.0))
                        .pb(px(4.0))
                        .text_size(px(11.0))
                        .text_color(tokens.fg_secondary)
                        .child(format!("{} result(s)", self.global_search_results.len())),
                );

                for (idx, m) in self.global_search_results.iter().take(30).enumerate() {
                    let path = m.path.clone();
                    let line = m.line;
                    let col = m.col;
                    let header_lbl = format!("{}:{}", m.rel_path, m.line);
                    let preview = m.preview.clone();
                    content = content.child(
                        div()
                            .id(("search-hit", idx))
                            .px(px(10.0))
                            .py(px(4.0))
                            .flex()
                            .flex_col()
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    this.open_or_focus_file(path.clone(), w, cx);
                                    this.with_active_editor(w, cx, |e, w, cx| {
                                        e.goto_line(line, col, w, cx)
                                    });
                                }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(0x4ec9b0))
                                    .child(header_lbl),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(hsla(t.sidebar_fg))
                                    .child(preview),
                            ),
                    );
                }
            }
        }

        content.into_any_element()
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
                    .child(icons::icon(icons::NEW_FILE, 14.0)),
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
                    .child(icons::icon(icons::NEW_FOLDER, 14.0)),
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
                                let mut value = TextInputState::from_text(current);
                                value.select_all();
                                this.start_explorer_prompt(
                                    ExplorerPrompt::Rename { target, value },
                                    w,
                                    cx,
                                );
                            }
                        }),
                    )
                    .child(icons::icon(icons::EDIT, 14.0)),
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
                    .child(icons::icon(icons::TRASH, 14.0)),
            )
            .child(
                div()
                    .id("exp-add-folder")
                    .cursor(CursorStyle::PointingHand)
                    .px(px(3.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.execute_command("workbench.action.addRootFolder", w, cx);
                        }),
                    )
                    .child(icons::icon(icons::ADD, 14.0)),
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
                    .child(icons::icon(icons::REFRESH, 14.0)),
            )
    }

    fn render_tabs_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let tab_h = metrics.tab_bar_height;
        let file_tabs: &[Entity<EditorView>] = &self.tabs;
        let mut strip = div()
            .id("tabs-strip")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .overflow_x_scroll()
            .track_scroll(&self.tabs_scroll)
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _w, cx| {
                let delta = event.delta.pixel_delta(px(20.0));
                let step = if f32::from(delta.x).abs() > 0.1 {
                    f32::from(delta.x)
                } else {
                    f32::from(delta.y)
                };
                scroll_strip_x(&this.tabs_scroll, step);
                cx.notify();
            }));

        for (idx, editor) in file_tabs.iter().enumerate() {
            let view = editor.read(cx);
            let active = idx == self.active_tab;
            let title = if view.is_dirty() {
                format!("● {}", view.title())
            } else {
                view.title()
            };
            let title = if metrics.tab_style == TabStyle::Indexed {
                format!("{:02}:: {title}", idx + 1)
            } else {
                title
            };
            let look = tab_look(metrics.tab_style, active, &tokens, metrics.control_radius);

            strip = strip.child(
                tab_chrome(div().id(("tab", idx)), look, tab_h)
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor(CursorStyle::PointingHand)
                    .text_size(px(13.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| this.switch_tab(idx, w, cx)),
                    )
                    .children(look.top_accent.map(|c| tab_edge_line(c, true)))
                    .children(look.bottom_accent.map(|c| tab_edge_line(c, false)))
                    .child(title)
                    .child(
                        div()
                            .id(("tab-close", idx))
                            .px(px(3.0))
                            .rounded(px(3.0))
                            .text_size(px(12.0))
                            .text_color(look.fg)
                            .hover(move |s| s.bg(tokens.active_bg).text_color(tokens.fg_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    cx.stop_propagation();
                                    this.close_tab(idx, w, cx);
                                }),
                            )
                            .child(icons::icon(icons::CLOSE, 11.0)),
                    ),
            );
        }

        if self.diff_open {
            if let Some(view) = &self.git_diff {
                let title = format!(
                    "{} ({})",
                    view.entry.file_name(),
                    if view.staged { "Index" } else { "Working Tree" }
                );
                let look = tab_look(metrics.tab_style, true, &tokens, metrics.control_radius);
                strip = strip.child(
                    tab_chrome(div().id("tab-diff"), look, tab_h)
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .px(px(12.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .cursor(CursorStyle::PointingHand)
                        .text_size(px(13.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, w, cx| {
                                this.diff_open = true;
                                this.focus_active_editor(w, cx);
                                cx.notify();
                            }),
                        )
                        .children(look.top_accent.map(|c| tab_edge_line(c, true)))
                        .children(look.bottom_accent.map(|c| tab_edge_line(c, false)))
                        .child(title)
                        .child(
                            div()
                                .id("tab-diff-close")
                                .px(px(3.0))
                                .rounded(px(3.0))
                                .text_size(px(12.0))
                                .text_color(look.fg)
                                .hover(move |s| s.bg(tokens.active_bg).text_color(tokens.fg_primary))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _e, w, cx| {
                                        cx.stop_propagation();
                                        this.close_git_diff();
                                        this.focus_active_editor(w, cx);
                                        cx.notify();
                                    }),
                                )
                                .child(icons::icon(icons::CLOSE, 11.0)),
                        ),
                );
            }
        }

        if self.git_graph_open {
            let look = tab_look(metrics.tab_style, true, &tokens, metrics.control_radius);
            strip = strip.child(
                tab_chrome(div().id("tab-graph"), look, tab_h)
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor(CursorStyle::PointingHand)
                    .text_size(px(13.0))
                    .children(look.top_accent.map(|c| tab_edge_line(c, true)))
                    .children(look.bottom_accent.map(|c| tab_edge_line(c, false)))
                    .child("Git Graph")
                    .child(
                        div()
                            .id("tab-graph-close")
                            .px(px(3.0))
                            .rounded(px(3.0))
                            .text_size(px(12.0))
                            .text_color(look.fg)
                            .hover(move |s| s.bg(tokens.active_bg).text_color(tokens.fg_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, w, cx| {
                                    cx.stop_propagation();
                                    this.close_git_graph();
                                    this.focus_active_editor(w, cx);
                                    cx.notify();
                                }),
                            )
                            .child(icons::icon(icons::CLOSE, 11.0)),
                    ),
            );
        }

        strip = strip.child(
            div()
                .id("tab-new")
                .h_full()
                .flex_shrink_0()
                .px(px(10.0))
                .flex()
                .items_center()
                .cursor(CursorStyle::PointingHand)
                .text_color(tokens.fg_secondary)
                .hover(move |s| s.text_color(tokens.fg_primary))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, w, cx| this.open_new_untitled(w, cx)),
                )
                .child(icons::icon(icons::ADD, 13.0)),
        );

        let mut bar = div()
            .h(px(tab_h))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .bg(tokens.chrome_bg)
            .overflow_hidden()
            .child(strip);

        if self.tabs.len() > 1 {
            bar = bar
                .child(
                    div()
                        .id("tabs-scroll-left")
                        .h_full()
                        .flex_shrink_0()
                        .px(px(6.0))
                        .flex()
                        .items_center()
                        .cursor(CursorStyle::PointingHand)
                        .border_l_1()
                        .border_color(tokens.border_subtle)
                        .text_color(tokens.fg_secondary)
                        .hover(move |s| s.text_color(tokens.fg_primary))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, _w, cx| {
                                scroll_strip_x(&this.tabs_scroll, 180.0);
                                cx.notify();
                            }),
                        )
                        .child(icons::icon(icons::CHEVRON_LEFT, 11.0)),
                )
                .child(
                    div()
                        .id("tabs-scroll-right")
                        .h_full()
                        .flex_shrink_0()
                        .px(px(6.0))
                        .flex()
                        .items_center()
                        .cursor(CursorStyle::PointingHand)
                        .text_color(tokens.fg_secondary)
                        .hover(move |s| s.text_color(tokens.fg_primary))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, _w, cx| {
                                scroll_strip_x(&this.tabs_scroll, -180.0);
                                cx.notify();
                            }),
                        )
                        .child(icons::icon(icons::CHEVRON_RIGHT, 11.0)),
                );
        }

        bar
    }

    fn render_find_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let tokens = self.ui_tokens();
        let match_count = self
            .focused_diff_editor(window, cx)
            .or_else(|| self.tabs.get(self.active_tab).cloned())
            .map(|e| e.read(cx).find_matches.len())
            .unwrap_or(0);
        let find_focused = self.input_focus == InputFocus::FindQuery;
        let rep_focused = self.input_focus == InputFocus::ReplaceQuery;

        let mut bar = div()
            .w_full()
            .px(px(12.0))
            .py(px(6.0))
            .bg(hsla(t.palette_bg))
            .border_b_1()
            .border_color(hsla(t.panel_border))
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.0))
            .child(
                div()
                    .id("find-input")
                    .w(px(220.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .bg(hsla(t.palette_input_bg))
                    .border_1()
                    .border_color(if find_focused {
                        hsla(t.tab_active_top_border)
                    } else {
                        hsla(t.panel_border)
                    })
                    .text_color(hsla(t.editor_fg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            cx.stop_propagation();
                            this.input_focus = InputFocus::FindQuery;
                            w.focus(&this.focus_handle, cx);
                            cx.notify();
                        }),
                    )
                    .child(self.find_query.render_inline(
                        find_focused,
                        "Find...",
                        hsla(t.editor_fg),
                        hsla(t.muted_fg),
                        hsla(t.selection_bg),
                        hsla(t.tab_active_top_border),
                    )),
            )
            .child(
                div()
                    .id("find-case-btn")
                    .px(px(6.0))
                    .py(px(3.0))
                    .cursor(CursorStyle::PointingHand)
                    .border_1()
                    .border_color(if self.find_case_sensitive {
                        hsla(t.tab_active_top_border)
                    } else {
                        hsla(t.panel_border)
                    })
                    .bg(if self.find_case_sensitive {
                        tokens.selected_bg
                    } else {
                        hsla(t.palette_input_bg)
                    })
                    .text_color(if self.find_case_sensitive {
                        tokens.selected_fg
                    } else {
                        hsla(t.editor_fg)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.find_case_sensitive = !this.find_case_sensitive;
                            let cs = this.find_case_sensitive;
                            let ww = this.find_whole_word;
                            let re = this.find_regex;
                            let q = this.find_query.as_str().to_string();
                            this.with_active_editor(w, cx, |e, _w, cx| {
                                e.set_find_options(cs, ww, re, &q, cx);
                            });
                            cx.notify();
                        }),
                    )
                    .child("Aa"),
            )
            .child(
                div()
                    .id("find-word-btn")
                    .px(px(6.0))
                    .py(px(3.0))
                    .cursor(CursorStyle::PointingHand)
                    .border_1()
                    .border_color(if self.find_whole_word {
                        hsla(t.tab_active_top_border)
                    } else {
                        hsla(t.panel_border)
                    })
                    .bg(if self.find_whole_word {
                        tokens.selected_bg
                    } else {
                        hsla(t.palette_input_bg)
                    })
                    .text_color(if self.find_whole_word {
                        tokens.selected_fg
                    } else {
                        hsla(t.editor_fg)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.find_whole_word = !this.find_whole_word;
                            let cs = this.find_case_sensitive;
                            let ww = this.find_whole_word;
                            let re = this.find_regex;
                            let q = this.find_query.as_str().to_string();
                            this.with_active_editor(w, cx, |e, _w, cx| {
                                e.set_find_options(cs, ww, re, &q, cx);
                            });
                            cx.notify();
                        }),
                    )
                    .child("ab"),
            )
            .child(
                div()
                    .id("find-regex-btn")
                    .px(px(6.0))
                    .py(px(3.0))
                    .cursor(CursorStyle::PointingHand)
                    .border_1()
                    .border_color(if self.find_regex {
                        hsla(t.tab_active_top_border)
                    } else {
                        hsla(t.panel_border)
                    })
                    .bg(if self.find_regex {
                        tokens.selected_bg
                    } else {
                        hsla(t.palette_input_bg)
                    })
                    .text_color(if self.find_regex {
                        tokens.selected_fg
                    } else {
                        hsla(t.editor_fg)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.find_regex = !this.find_regex;
                            let cs = this.find_case_sensitive;
                            let ww = this.find_whole_word;
                            let re = this.find_regex;
                            let q = this.find_query.as_str().to_string();
                            this.with_active_editor(w, cx, |e, _w, cx| {
                                e.set_find_options(cs, ww, re, &q, cx);
                            });
                            cx.notify();
                        }),
                    )
                    .child(".*"),
            )
            .child(
                div()
                    .text_color(hsla(t.muted_fg))
                    .child(format!("{match_count} match(es)")),
            );

        if self.find_with_replace {
            bar = bar
                .child(
                    div()
                        .id("replace-input")
                        .w(px(180.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .bg(hsla(t.palette_input_bg))
                        .border_1()
                        .border_color(if rep_focused {
                            hsla(t.tab_active_top_border)
                        } else {
                            hsla(t.panel_border)
                        })
                        .text_color(hsla(t.editor_fg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, w, cx| {
                                cx.stop_propagation();
                                this.input_focus = InputFocus::ReplaceQuery;
                                w.focus(&this.focus_handle, cx);
                                cx.notify();
                            }),
                        )
                        .child(self.replace_query.render_inline(
                            rep_focused,
                            "Replace...",
                            hsla(t.editor_fg),
                            hsla(t.muted_fg),
                            hsla(t.selection_bg),
                            hsla(t.tab_active_top_border),
                        )),
                )
                .child(
                    div()
                        .id("replace-all-btn")
                        .px(px(8.0))
                        .py(px(4.0))
                        .cursor(CursorStyle::PointingHand)
                        .bg(hsla(t.status_bar_bg))
                        .text_color(hsla(t.status_bar_fg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, w, cx| {
                                let q = this.find_query.as_str().to_string();
                                let r = this.replace_query.as_str().to_string();
                                this.with_active_editor(w, cx, |e, w, cx| {
                                    e.replace_all(&q, &r, w, cx)
                                });
                            }),
                        )
                        .child("Replace All"),
                );
        }

        bar.child(
            div()
                .id("find-close")
                .cursor(CursorStyle::PointingHand)
                .px(px(6.0))
                .text_color(hsla(t.muted_fg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, w, cx| {
                        this.close_find_bar(w, cx);
                    }),
                )
                .child("×"),
        )
    }

    fn render_status_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let hover_bg = tokens.hover_bg;
        let chord_hint = self.resolver.pending_hint();
        let bg = if chord_hint.is_some() {
            hsla(t.status_bar_chord_bg)
        } else if metrics.mono_chrome {
            tokens.chrome_bg
        } else {
            hsla(t.status_bar_bg)
        };
        let status_fg = if chord_hint.is_some() {
            hsla(t.status_bar_fg)
        } else if metrics.mono_chrome {
            tokens.fg_secondary
        } else {
            hsla(t.status_bar_fg)
        };

        let status_repo = self
            .tabs
            .get(self.active_tab)
            .and_then(|e| e.read(cx).file_path().cloned())
            .and_then(|p| self.git_repo_index_for_path(&p))
            .and_then(|idx| self.git_repos.get(idx))
            .or_else(|| self.git_repos.get(self.active_git_repo))
            .or_else(|| self.git_repos.first());

        let branch = match status_repo {
            Some(r) if !r.status.branch.is_empty() => {
                if self.git_repos.len() > 1 {
                    format!("{}: {}", r.display_name, r.status.branch)
                } else {
                    r.status.branch.clone()
                }
            }
            _ => "no-git".to_string(),
        };

        let (mut errors, mut warnings) = (0usize, 0usize);
        for client in self.lsp_clients.values() {
            let (e, w) = client.total_counts();
            errors += e;
            warnings += w;
        }

        let left_extra = chord_hint
            .or_else(|| self.notice.clone())
            .or_else(|| {
                self.tabs
                    .get(self.active_tab)
                    .and_then(|e| e.read(cx).status_message().map(ToString::to_string))
            })
            .unwrap_or_default();

        let extra_line = left_extra
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();

        let (pos_label, eol_label, wrap_label, lang_label) =
            if let Some(editor) = self.tabs.get(self.active_tab) {
                let view = editor.read(cx);
                let (ln, col) = view.cursor_line_col();
                (
                    format!("Ln {ln}, Col {col}"),
                    view.line_ending_label(),
                    if view.word_wrap { "Wrap" } else { "No Wrap" },
                    view.language_label(),
                )
            } else {
                (
                    String::new(),
                    "LF",
                    if self.settings.word_wrap {
                        "Wrap"
                    } else {
                        "No Wrap"
                    },
                    "",
                )
            };

        let mut right_bar = div().flex().items_center().gap(px(12.0));
        if let Some(agents_item) = self.render_agents_status_item(cx) {
            right_bar = right_bar.child(agents_item);
        }
        right_bar = right_bar.child(
            div()
                .id("status-ui-style")
                .px(px(6.0))
                .rounded(px(3.0))
                .cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, w, cx| {
                        w.focus(&this.focus_handle, cx);
                        this.open_ui_style_picker(cx);
                    }),
                )
                .child(self.ui_style.name()),
        );
        let font_label = self
            .ui_font_family
            .as_deref()
            .map(|family| {
                font_choices()
                    .iter()
                    .find(|c| c.family == family)
                    .map_or(family, |c| c.name)
                    .to_string()
            })
            .unwrap_or_else(|| "Font".to_string());
        right_bar = right_bar.child(
            div()
                .id("status-font")
                .px(px(6.0))
                .rounded(px(3.0))
                .cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, w, cx| {
                        w.focus(&this.focus_handle, cx);
                        this.open_font_picker(cx);
                    }),
                )
                .child(font_label),
        );
        if !pos_label.is_empty() {
            right_bar = right_bar.child(
                div()
                    .id("status-pos")
                    .cursor(CursorStyle::PointingHand)
                    .px(px(4.0))
                    .rounded(px(3.0))
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.execute_command("workbench.action.gotoLine", w, cx);
                        }),
                    )
                    .child(pos_label),
            );
        }
        right_bar = right_bar
            .child("UTF-8")
            .child(
                div()
                    .id("status-eol")
                    .cursor(CursorStyle::PointingHand)
                    .px(px(4.0))
                    .rounded(px(3.0))
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.execute_command("workbench.action.editor.changeEOL", w, cx);
                        }),
                    )
                    .child(eol_label),
            )
            .child(
                div()
                    .id("status-wrap")
                    .cursor(CursorStyle::PointingHand)
                    .px(px(4.0))
                    .rounded(px(3.0))
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.execute_command("editor.action.toggleWordWrap", w, cx);
                        }),
                    )
                    .child(wrap_label),
            );
        if !lang_label.is_empty() {
            right_bar = right_bar.child(lang_label);
        }

        let wsl_distro = self
            .workspace_dir()
            .and_then(workspace::wsl::wsl_distro_for_path);

        let mut left_group = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.0))
            .overflow_hidden();

        if let Some(distro) = wsl_distro {
            left_group = left_group.child(
                div()
                    .id("status-wsl-badge")
                    .px(px(8.0))
                    .py(px(1.0))
                    .rounded(px(3.0))
                    .bg(hsla(t.status_bar_chord_bg))
                    .text_color(hsla(t.status_bar_fg))
                    .text_size(px(11.0))
                    .flex_shrink_0()
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.execute_command("workbench.action.connectWsl", w, cx);
                        }),
                    )
                    .child(format!("WSL: {distro}")),
            );
        }

        let fg = hsla(t.status_bar_fg);
        let mut left_items = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .whitespace_nowrap()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(icons::icon(icons::GIT_BRANCH, 12.0))
                    .child(branch),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .text_color(if errors > 0 { tokens.danger } else { fg })
                    .child(icons::icon(icons::ERROR, 12.0))
                    .child(errors.to_string()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .text_color(if warnings > 0 { tokens.warning } else { fg })
                    .child(icons::icon(icons::WARNING, 12.0))
                    .child(warnings.to_string()),
            )
            .child(format!("[{}]", self.keymap.preset().name()));
        if !extra_line.is_empty() {
            left_items = left_items.child(extra_line);
        }

        left_group = left_group.child(
            div()
                .id("status-left")
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .px(px(4.0))
                .rounded(px(3.0))
                .cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, w, cx| {
                        this.execute_command("workbench.actions.view.problems", w, cx);
                    }),
                )
                .child(left_items),
        );

        div()
            .h(px(metrics.status_bar_height))
            .w_full()
            .flex_shrink_0()
            .overflow_hidden()
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .bg(bg)
            .border_t_1()
            .border_color(tokens.border_subtle)
            .text_color(status_fg)
            .text_size(px(if metrics.mono_chrome { 11.0 } else { 12.0 }))
            .child(left_group)
            .child(right_bar)
    }
}

impl Workbench {
    pub(crate) fn ui_tokens(&self) -> UiTokens {
        UiTokens::resolve(&self.theme, self.ui_style)
    }

    pub(crate) fn ui_metrics(&self) -> UiMetrics {
        self.ui_style.metrics()
    }

    /// Styles that use the bold accent/border treatment (Cyberpunk, Marathon, Pip-Boy, NERV).
    fn has_strong_chrome(&self) -> bool {
        matches!(
            self.ui_style,
            UiStyle::CyberpunkNetrunner
                | UiStyle::MarathonRunner
                | UiStyle::FalloutPipBoy
                | UiStyle::EvangelionNerv
        )
    }

    /// Thickness of the drag targets between panes. Padded styles use the pane gap so the gutter hosts the hairline.
    fn handle_thickness(&self) -> f32 {
        let m = self.ui_metrics();
        if m.outer_padding > 0.0 {
            m.pane_gap.max(RESIZE_HANDLE_SIZE)
        } else {
            RESIZE_HANDLE_SIZE
        }
    }

    /// Vertical space above and below the terminal, used to clamp its height.
    fn chrome_height(&self) -> f32 {
        let m = self.ui_metrics();
        let status = if self.layout.status_bar {
            m.status_bar_height + m.pane_gap
        } else {
            0.0
        };
        m.titlebar_height
            + m.tab_bar_height
            + status
            + m.outer_padding * 2.0
            + self.handle_thickness()
    }

    /// Wraps a pane in an elevated card on padded styles; docked styles get the child unchanged.
    fn pane_frame(&self, child: impl IntoElement, grow: bool) -> AnyElement {
        let metrics = self.ui_metrics();
        if metrics.outer_padding <= 0.0 {
            return child.into_any_element();
        }
        let tokens = self.ui_tokens();
        let border = if self.has_strong_chrome() {
            tokens.border_strong
        } else {
            tokens.border_subtle
        };
        let frame = div()
            .h_full()
            .min_h_0()
            .flex()
            .overflow_hidden()
            .border_1()
            .border_color(border);
        let frame = if grow {
            frame.flex_1().min_w_0()
        } else {
            frame.flex_shrink_0()
        };
        let frame = if metrics.pane_radius > 0.0 {
            frame
                .rounded(px(metrics.pane_radius))
                .shadow(crate::theme::pane_shadow(tokens.is_light))
        } else {
            frame
        };
        frame.child(child).into_any_element()
    }

    /// Thin top strip with alternating accent/dark segments for the NERV hazard look.
    fn render_hazard_stripe(&self) -> impl IntoElement {
        let tokens = self.ui_tokens();
        div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .w_full()
            .h(px(3.0))
            .flex()
            .flex_row()
            .children((0..48).map(move |i| {
                div()
                    .flex_1()
                    .h_full()
                    .bg(if i % 2 == 0 {
                        tokens.accent
                    } else {
                        tokens.canvas_bg
                    })
            }))
    }

    /// Compact titlebar status indicator (mode + active error alert only; full branch/agent
    /// telemetry stays in the status bar so the titlebar stays clean and spacious).
    fn render_topbar_live_info(
        &self,
        look: &TopBarLook,
        _cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();

        let mut errors = 0usize;
        for client in self.lsp_clients.values() {
            let (e, _) = client.total_counts();
            errors += e;
        }

        let mode = if tokens.is_light { "Light" } else { "Dark" };
        let themed = matches!(
            self.ui_style,
            UiStyle::CyberpunkNetrunner
                | UiStyle::GhostInTheShell
                | UiStyle::MarathonRunner
                | UiStyle::FalloutPipBoy
                | UiStyle::EvangelionNerv
                | UiStyle::OrbitalFuture
        );

        let mut items: Vec<(Option<&'static str>, String, gpui::Hsla)> = Vec::new();
        if themed {
            if errors > 0 {
                items.push((None, format!("ERR:{errors}"), tokens.danger));
            }
            let mode_text = match self.ui_style {
                UiStyle::CyberpunkNetrunner | UiStyle::GhostInTheShell => {
                    format!("MODE::{}", mode.to_ascii_uppercase())
                }
                UiStyle::MarathonRunner => mode.to_ascii_uppercase(),
                UiStyle::FalloutPipBoy => format!("CRT:{mode}"),
                UiStyle::EvangelionNerv => format!("SYNC:{}", mode.to_ascii_uppercase()),
                UiStyle::OrbitalFuture => format!("MODE·{mode}"),
                _ => mode.to_string(),
            };
            items.push((None, mode_text, tokens.fg_secondary));
        } else {
            if errors > 0 {
                items.push((Some(icons::ERROR), errors.to_string(), tokens.danger));
            }
            items.push((None, mode.to_string(), tokens.fg_secondary));
        }

        let radius = if themed {
            look.menu_radius
        } else {
            metrics.control_radius
        };
        let sep = if themed { "//" } else { "·" };
        let sep_color = tokens.fg_muted;

        let mut strip = div()
            .id("titlebar-live-info")
            .flex()
            .items_center()
            .gap(px(6.0))
            .mr(px(8.0))
            .px(px(10.0))
            .flex_shrink_0()
            .h(px(26.0))
            .rounded(px(radius.max(0.0)))
            .bg(look.command_bg)
            .border_1()
            .border_color(tokens.border_subtle)
            .overflow_hidden();

        for (idx, (icon, text, color)) in items.into_iter().enumerate() {
            if idx > 0 {
                strip = strip.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(sep_color)
                        .child(sep),
                );
            }
            let mut item = div()
                .id(("titlebar-info-item", idx))
                .flex()
                .items_center()
                .gap(px(3.0))
                .text_size(px(11.0))
                .text_color(color);
            if let Some(icon) = icon {
                item = item.child(icons::icon(icon, 11.0));
            }
            item = item.child(text);
            strip = strip.child(item);
        }

        strip
    }

    /// Clickable UI Style badge in the titlebar; opens the style picker.
    fn render_titlebar_ui_style_badge(&self, cx: &Context<Self>) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        div()
            .id("titlebar-ui-style")
            .mr(px(10.0))
            .h(px(26.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .flex_shrink_0()
            .rounded(px(metrics.control_radius))
            .border_1()
            .border_color(tokens.border_subtle)
            .text_size(px(11.0))
            .text_color(tokens.fg_secondary)
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| {
                s.bg(tokens.hover_bg)
                    .text_color(tokens.fg_primary)
                    .border_color(tokens.border_strong)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, w, cx| {
                    w.focus(&this.focus_handle, cx);
                    this.open_ui_style_picker(cx);
                }),
            )
            .child(self.ui_style.name())
    }

    /// Activates the Explorer sidebar, closing it when it is already active in Activity Bar mode.
    fn activate_explorer_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let has_activity_bar = self.ui_metrics().show_activity_bar && self.layout.activity_bar;
        if self.is_explorer_side_open() && self.left_panel == LeftPanel::Explorer {
            if has_activity_bar {
                self.set_explorer_side_open(false, cx);
            }
        } else {
            if self.left_panel == LeftPanel::Agents && self.terminal_maximized {
                self.terminal_maximized = false;
                self.sync_terminal_sizes(w);
                self.focus_active_editor(w, cx);
            }
            self.left_panel = LeftPanel::Explorer;
            self.terminal_layout.set(None);
            self.set_explorer_side_open(true, cx);
        }
        cx.notify();
    }

    /// Activates the Search sidebar and focuses its query input.
    fn activate_search_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let has_activity_bar = self.ui_metrics().show_activity_bar && self.layout.activity_bar;
        if self.is_explorer_side_open() && self.left_panel == LeftPanel::Search {
            if has_activity_bar {
                self.set_explorer_side_open(false, cx);
            } else {
                self.input_focus = InputFocus::GlobalSearch;
                w.focus(&self.focus_handle, cx);
            }
        } else {
            if self.left_panel == LeftPanel::Agents && self.terminal_maximized {
                self.terminal_maximized = false;
                self.sync_terminal_sizes(w);
            }
            self.left_panel = LeftPanel::Search;
            self.terminal_layout.set(None);
            self.set_explorer_side_open(true, cx);
            self.input_focus = InputFocus::GlobalSearch;
            w.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    /// Toggles the Agents screen open or closed (used by `Ctrl+Shift+L` / `workbench.view.agents`).
    pub(super) fn toggle_agents_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if should_hide_agents_screen(
            self.is_explorer_side_open(),
            self.left_panel,
            self.diff_open,
            self.git_graph_open,
        ) {
            self.set_explorer_side_open(false, cx);
            if self.terminal_maximized {
                self.terminal_maximized = false;
                self.sync_terminal_sizes(w);
            }
            self.focus_active_editor(w, cx);
            cx.notify();
        } else {
            if self.layout.explorer == PanelSlot::Hidden {
                self.set_explorer_side_open(true, cx);
            }
            self.show_agents_panel(cx);
        }
    }

    /// Activates the Agents sidebar, closing it when it is already active in Activity Bar mode.
    fn activate_agents_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let has_activity_bar = self.ui_metrics().show_activity_bar && self.layout.activity_bar;
        if should_hide_agents_screen(
            self.is_explorer_side_open(),
            self.left_panel,
            self.diff_open,
            self.git_graph_open,
        ) {
            if has_activity_bar {
                self.set_explorer_side_open(false, cx);
                if self.terminal_maximized {
                    self.terminal_maximized = false;
                    self.sync_terminal_sizes(w);
                    self.focus_active_editor(w, cx);
                }
            }
            cx.notify();
        } else {
            if self.layout.explorer == PanelSlot::Hidden {
                self.set_explorer_side_open(true, cx);
            }
            self.show_agents_panel(cx);
        }
    }

    /// Compact text-and-icon button shared by the sidebar switcher and the editor dock.
    fn tool_button(
        &self,
        id: &'static str,
        label: &'static str,
        glyph: &'static str,
        active: bool,
        on_click: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        div()
            .id(id)
            .h(px(metrics.header_height - 4.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .rounded(px(metrics.control_radius))
            .cursor(CursorStyle::PointingHand)
            .text_size(px(11.0))
            .bg(if active {
                tokens.selected_bg
            } else {
                tokens.chrome_bg
            })
            .text_color(if active {
                tokens.selected_fg
            } else {
                tokens.fg_secondary
            })
            .hover(move |s| {
                if active {
                    s
                } else {
                    s.bg(tokens.hover_bg).text_color(tokens.fg_primary)
                }
            })
            .on_mouse_down(MouseButton::Left, on_click)
            .child(icons::icon(glyph, 12.0))
            .child(label)
    }

    /// Horizontal Files / Search / Agents switcher for styles without the vertical Activity Bar.
    fn render_sidebar_segments(&self, cx: &Context<Self>) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let explorer_side_open = self.is_explorer_side_open();
        let explorer_active = explorer_side_open && self.left_panel == LeftPanel::Explorer;
        let search_active = explorer_side_open && self.left_panel == LeftPanel::Search;
        let agents_active = explorer_side_open
            && self.left_panel == LeftPanel::Agents
            && !self.diff_open
            && !self.git_graph_open;
        div()
            .w_full()
            .h(px(metrics.header_height + 6.0))
            .flex_shrink_0()
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .bg(tokens.chrome_bg)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .child(
                self.tool_button(
                    "seg-explorer",
                    "Files",
                    icons::FILES,
                    explorer_active,
                    cx.listener(|this, _e, w, cx| this.activate_explorer_panel(w, cx)),
                )
                .flex_1()
                .min_w_0(),
            )
            .child(
                self.tool_button(
                    "seg-search",
                    "Search",
                    icons::SEARCH,
                    search_active,
                    cx.listener(|this, _e, w, cx| this.activate_search_panel(w, cx)),
                )
                .flex_1()
                .min_w_0(),
            )
            .child(
                self.tool_button(
                    "seg-agents",
                    "Agents",
                    icons::AGENTS,
                    agents_active,
                    cx.listener(|this, _e, w, cx| this.activate_agents_panel(w, cx)),
                )
                .flex_1()
                .min_w_0(),
            )
    }

    /// Floating action dock anchored to the editor's bottom-right (AgenticDeck).
    fn render_floating_editor_dock(&self, cx: &Context<Self>) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        div()
            .absolute()
            .right(px(16.0))
            .bottom(px(12.0))
            .p(px(4.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .rounded(px(metrics.overlay_radius))
            .bg(tokens.surface_elevated)
            .border_1()
            .border_color(tokens.border_subtle)
            .shadow(crate::theme::overlay_shadow(tokens.is_light))
            .child(
                self.tool_button(
                    "dock-format",
                    "Format",
                    icons::EDIT,
                    false,
                    cx.listener(|this, _e, w, cx| {
                        this.execute_command("editor.action.formatDocument", w, cx);
                    }),
                )
                .bg(tokens.surface_elevated),
            )
            .child(
                self.tool_button(
                    "dock-terminal",
                    "Terminal",
                    icons::TERMINAL,
                    false,
                    cx.listener(|this, _e, w, cx| {
                        this.execute_command("workbench.action.terminal.toggleTerminal", w, cx);
                    }),
                )
                .bg(tokens.surface_elevated),
            )
            .child(
                self.tool_button(
                    "dock-agents",
                    "Agents",
                    icons::AGENTS,
                    false,
                    cx.listener(|this, _e, _w, cx| this.show_agents_panel(cx)),
                )
                .bg(tokens.surface_elevated),
            )
            .child(
                self.tool_button(
                    "dock-ui-style",
                    "UI Style",
                    icons::LAYOUT,
                    false,
                    cx.listener(|this, _e, w, cx| {
                        w.focus(&this.focus_handle, cx);
                        this.open_ui_style_picker(cx);
                    }),
                )
                .bg(tokens.surface_elevated),
            )
    }

    /// Compact bottom-right floating status pill used by chromeless / inverted
    /// layouts when the full-width status bar is hidden.
    fn render_floating_status_pill(&self, cx: &Context<Self>) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let active_name = self
            .tabs
            .get(self.active_tab)
            .map(|e| e.read(cx).title())
            .unwrap_or_else(|| "No file".to_string());
        div()
            .id("floating-status-pill")
            .absolute()
            .right(px(16.0))
            .bottom(px(12.0))
            .px(px(12.0))
            .py(px(5.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(999.0))
            .bg(tokens.surface_elevated)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(crate::theme::overlay_shadow(tokens.is_light))
            .text_size(px(11.0))
            .text_color(tokens.fg_secondary)
            .child(
                div()
                    .text_color(tokens.fg_primary)
                    .child(active_name),
            )
            .child(div().text_color(tokens.border_strong).child("·"))
            .child(self.layout.preset.short_label())
            .child(div().text_color(tokens.border_strong).child("·"))
            .child(
                div()
                    .id("pill-open-layout")
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(metrics.control_radius))
                    .cursor(CursorStyle::PointingHand)
                    .bg(tokens.selected_bg)
                    .text_color(tokens.selected_fg)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, _w, cx| {
                            cx.stop_propagation();
                            this.layout_modal_open = true;
                            cx.notify();
                        }),
                    )
                    .child("Layout"),
            )
            .child(
                div()
                    .id("pill-open-style")
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(metrics.control_radius))
                    .cursor(CursorStyle::PointingHand)
                    .bg(tokens.input_bg)
                    .text_color(tokens.fg_primary)
                    .hover(move |s| s.bg(tokens.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            cx.stop_propagation();
                            w.focus(&this.focus_handle, cx);
                            this.open_ui_style_picker(cx);
                        }),
                    )
                    .child("Style"),
            )
    }

    /// Floating bottom-center split & drawer dock for Twin-Tower layouts.
    fn render_floating_split_dock(&self, cx: &Context<Self>) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let presets: [(&'static str, f32); 4] = [
            ("60/40", 0.40),
            ("50/50", 0.50),
            ("Code 75%", 0.25),
            ("Term 60%", 0.60),
        ];

        let mut dock = div()
            .id("floating-split-dock")
            .px(px(6.0))
            .py(px(4.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .rounded(px(999.0))
            .bg(tokens.surface_elevated)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(crate::theme::overlay_shadow(tokens.is_light))
            .child(
                div()
                    .id("split-dock-files")
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(999.0))
                    .cursor(CursorStyle::PointingHand)
                    .text_size(px(11.5))
                    .bg(if self.left_open {
                        tokens.selected_bg
                    } else {
                        tokens.input_bg
                    })
                    .text_color(if self.is_explorer_side_open() {
                        tokens.selected_fg
                    } else {
                        tokens.fg_primary
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, _w, cx| {
                            cx.stop_propagation();
                            let open = !this.is_explorer_side_open();
                            this.set_explorer_side_open(open, cx);
                            cx.notify();
                        }),
                    )
                    .child("Files"),
            );

        for (idx, (label, right_frac)) in presets.into_iter().enumerate() {
            dock = dock.child(
                div()
                    .id(("split-dock-ratio", idx))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(999.0))
                    .cursor(CursorStyle::PointingHand)
                    .text_size(px(11.5))
                    .text_color(tokens.fg_secondary)
                    .hover(move |s| s.bg(tokens.hover_bg).text_color(tokens.fg_primary))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| {
                            cx.stop_propagation();
                            let vp_w = f32::from(w.viewport_size().width).max(640.0);
                            this.layout.terminal = TerminalSlot::Right;
                            this.terminal_open = true;
                            this.right_open = true;
                            this.right_maximized = false;
                            this.right_width = (vp_w * right_frac).clamp(220.0, vp_w - 240.0);
                            this.sync_terminal_sizes(w);
                            this.save_session(cx);
                            cx.notify();
                        }),
                    )
                    .child(label),
            );
        }

        div()
            .absolute()
            .bottom(px(12.0))
            .left(px(0.0))
            .right(px(0.0))
            .flex()
            .justify_center()
            .child(dock)
    }

    /// Empty state shown when no file is open: shortcut card plus quick actions.
    fn render_empty_state(&self, cx: &Context<Self>) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let shortcuts: [(&str, &str); 6] = [
            ("Quick Open File", "Ctrl+P"),
            ("Command Palette", "Ctrl+Shift+P"),
            ("Global Search", "Ctrl+Shift+F"),
            ("Toggle Explorer", "Ctrl+B"),
            ("Toggle Terminal", "Ctrl+:"),
            ("Toggle Source Control", "Ctrl+Alt+B"),
        ];
        let mut card = div()
            .w(px(380.0))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .rounded(px(metrics.overlay_radius))
            .bg(tokens.chrome_bg)
            .border_1()
            .border_color(tokens.border_subtle)
            .shadow(crate::theme::pane_shadow(tokens.is_light));
        for (label, keys) in shortcuts {
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .py(px(4.0))
                    .text_size(px(12.0))
                    .child(div().text_color(tokens.fg_secondary).child(label))
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(tokens.surface_elevated)
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .text_size(px(11.0))
                            .text_color(tokens.fg_primary)
                            .child(keys),
                    ),
            );
        }
        card = card.child(
            div()
                .mt(px(10.0))
                .flex()
                .gap(px(8.0))
                .child(
                    div()
                        .id("empty-open-palette")
                        .flex_1()
                        .h(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(metrics.control_radius))
                        .bg(tokens.accent)
                        .text_color(tokens.accent_fg)
                        .text_size(px(12.0))
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, w, cx| {
                                this.open_palette(PaletteMode::Commands, w, cx);
                            }),
                        )
                        .child("Open Command Palette"),
                )
                .child(
                    div()
                        .id("empty-switch-ui-style")
                        .flex_1()
                        .h(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(metrics.control_radius))
                        .border_1()
                        .border_color(tokens.border_strong)
                        .text_size(px(12.0))
                        .text_color(tokens.fg_primary)
                        .cursor(CursorStyle::PointingHand)
                        .hover(move |s| s.bg(tokens.hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, w, cx| {
                                w.focus(&this.focus_handle, cx);
                                this.open_ui_style_picker(cx);
                            }),
                        )
                        .child("Switch UI Style"),
                ),
        );
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.0))
            .text_color(tokens.fg_muted)
            .child(img(Arc::clone(&self.app_logo)).w(px(72.0)).h(px(72.0)))
            .child(
                div()
                    .text_size(px(16.0))
                    .text_color(tokens.fg_primary)
                    .child("fastIde"),
            )
            .child(card)
    }
}

/// Drag target between panes: a `thickness` hit area with a 1px hairline that turns accent on hover.
fn resize_handle(
    id: &'static str,
    vertical_bar: bool,
    tokens: &UiTokens,
    thickness: f32,
    cursor: CursorStyle,
    on_down: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let accent = tokens.accent;
    let hairline = tokens.border_subtle;
    let hit = div()
        .id(id)
        .group(id)
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .cursor(cursor)
        .on_mouse_down(MouseButton::Left, on_down);
    let (hit, line) = if vertical_bar {
        (hit.w(px(thickness)).h_full(), div().w(px(1.0)).h_full())
    } else {
        (hit.h(px(thickness)).w_full(), div().h(px(1.0)).w_full())
    };
    hit.child(line.bg(hairline).group_hover(id, move |s| s.bg(accent)))
}

/// Per-style top menu/title bar appearance. Each UI style gets a distinct
/// header treatment inspired by its design reference.
#[derive(Clone, Copy)]
struct TopBarLook {
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    border: gpui::Hsla,
    border_thick: bool,
    menu_radius: f32,
    menu_pad_x: f32,
    brand_label: &'static str,
    brand_bg: Option<gpui::Hsla>,
    brand_fg: gpui::Hsla,
    show_logo: bool,
    traffic_dots: bool,
    command_bg: gpui::Hsla,
    command_border: gpui::Hsla,
    command_fg: gpui::Hsla,
    kbd_bg: gpui::Hsla,
    cyber_stripe: bool,
    hazard_stripe: bool,
}

fn topbar_look(style: UiStyle, tokens: &UiTokens) -> TopBarLook {
    let base = TopBarLook {
        bg: tokens.chrome_bg,
        fg: tokens.fg_primary,
        border: tokens.border_subtle,
        border_thick: false,
        menu_radius: 4.0,
        menu_pad_x: 8.0,
        brand_label: "fastIde",
        brand_bg: None,
        brand_fg: tokens.fg_primary,
        show_logo: true,
        traffic_dots: false,
        command_bg: tokens.input_bg,
        command_border: tokens.border_subtle,
        command_fg: tokens.fg_secondary,
        kbd_bg: tokens.surface_elevated,
        cyber_stripe: false,
        hazard_stripe: false,
    };
    match style {
        UiStyle::LayeredAtelier => base,
        UiStyle::FloatingPanes => TopBarLook {
            bg: tokens.canvas_bg,
            border: tokens.canvas_bg,
            menu_radius: 12.0,
            brand_bg: Some(tokens.surface_elevated),
            brand_fg: tokens.fg_primary,
            command_bg: tokens.surface_elevated,
            command_border: tokens.border_subtle,
            command_fg: tokens.fg_secondary,
            ..base
        },
        UiStyle::QuietFocus => TopBarLook {
            bg: tokens.editor_bg,
            fg: tokens.fg_secondary,
            border: tokens.border_subtle,
            menu_radius: 3.0,
            brand_label: "",
            show_logo: false,
            command_bg: tokens.editor_bg,
            command_border: tokens.border_subtle,
            command_fg: tokens.fg_muted,
            kbd_bg: tokens.editor_bg,
            ..base
        },
        UiStyle::FrostStudio => TopBarLook {
            bg: tokens.chrome_bg,
            border: tokens.border_subtle,
            menu_radius: 10.0,
            brand_bg: Some(tokens.surface_elevated),
            brand_fg: tokens.fg_primary,
            traffic_dots: true,
            command_bg: tokens.surface_elevated,
            command_border: tokens.border_subtle,
            command_fg: tokens.fg_secondary,
            ..base
        },
        UiStyle::AgenticDeck => TopBarLook {
            bg: tokens.surface_elevated,
            border: tokens.border_subtle,
            menu_radius: 12.0,
            brand_bg: Some(tokens.accent),
            brand_fg: tokens.accent_fg,
            command_bg: tokens.input_bg,
            command_border: tokens.border_subtle,
            command_fg: tokens.fg_primary,
            ..base
        },
        UiStyle::CommandFirst => TopBarLook {
            bg: tokens.surface_elevated,
            border: tokens.border_subtle,
            menu_radius: 12.0,
            brand_bg: None,
            brand_fg: tokens.accent,
            command_bg: tokens.input_bg,
            command_border: tokens.border_subtle,
            command_fg: tokens.fg_primary,
            kbd_bg: tokens.surface_elevated,
            ..base
        },
        UiStyle::TwinTower => TopBarLook {
            bg: tokens.chrome_bg,
            border: tokens.border_subtle,
            menu_radius: 12.0,
            brand_bg: Some(tokens.input_bg),
            brand_fg: tokens.fg_primary,
            command_bg: tokens.input_bg,
            command_border: tokens.border_subtle,
            ..base
        },
        UiStyle::ModularStudio => TopBarLook {
            bg: tokens.surface_elevated,
            border: tokens.border_subtle,
            menu_radius: 10.0,
            brand_bg: Some(tokens.accent),
            brand_fg: tokens.accent_fg,
            brand_label: "fastIde · Studio",
            command_bg: tokens.input_bg,
            command_border: tokens.accent.alpha(0.5),
            command_fg: tokens.fg_primary,
            kbd_bg: tokens.surface_elevated,
            ..base
        },
        UiStyle::CyberpunkNetrunner => TopBarLook {
            bg: tokens.chrome_bg,
            border: tokens.border_subtle,
            menu_radius: 0.0,
            brand_label: "FASTIDE // 2077",
            brand_fg: tokens.accent,
            show_logo: false,
            command_bg: tokens.input_bg,
            command_border: tokens.border_subtle,
            command_fg: tokens.fg_secondary,
            kbd_bg: tokens.canvas_bg,
            cyber_stripe: true,
            ..base
        },
        UiStyle::OrbitalFuture => TopBarLook {
            bg: tokens.surface_elevated,
            border: tokens.border_subtle,
            menu_radius: 10.0,
            brand_bg: Some(tokens.canvas_bg),
            brand_fg: tokens.accent,
            brand_label: "fastIde · Orbital",
            command_bg: tokens.input_bg,
            command_border: tokens.border_subtle,
            command_fg: tokens.fg_primary,
            kbd_bg: tokens.canvas_bg,
            ..base
        },
        UiStyle::GhostInTheShell => TopBarLook {
            bg: tokens.chrome_bg,
            border: tokens.border_subtle,
            menu_radius: 0.0,
            brand_label: "SEC-9 // FASTIDE_NET",
            brand_fg: tokens.accent,
            show_logo: false,
            command_bg: tokens.input_bg,
            command_border: tokens.border_subtle,
            command_fg: tokens.fg_secondary,
            kbd_bg: tokens.canvas_bg,
            ..base
        },
        UiStyle::MarathonRunner => TopBarLook {
            bg: tokens.canvas_bg,
            fg: tokens.fg_primary,
            border: tokens.border_subtle,
            menu_radius: 0.0,
            menu_pad_x: 10.0,
            brand_bg: Some(tokens.accent),
            brand_fg: tokens.accent_fg,
            brand_label: "FASTIDE // RUN",
            show_logo: false,
            command_bg: tokens.chrome_bg,
            command_border: tokens.border_subtle,
            command_fg: tokens.fg_secondary,
            kbd_bg: tokens.surface_elevated,
            ..base
        },
        UiStyle::FalloutPipBoy => TopBarLook {
            bg: tokens.chrome_bg,
            border: tokens.border_subtle,
            menu_radius: 0.0,
            brand_label: "ROBCO // FASTIDE",
            brand_fg: tokens.accent,
            show_logo: false,
            command_bg: tokens.input_bg,
            command_border: tokens.border_subtle,
            command_fg: tokens.fg_secondary,
            kbd_bg: tokens.canvas_bg,
            ..base
        },
        UiStyle::EvangelionNerv => TopBarLook {
            bg: tokens.chrome_bg,
            border: tokens.border_subtle,
            menu_radius: 0.0,
            brand_bg: Some(tokens.accent),
            brand_fg: tokens.accent_fg,
            brand_label: "NERV // MAGI",
            show_logo: false,
            command_bg: tokens.input_bg,
            command_border: tokens.border_subtle,
            command_fg: tokens.fg_secondary,
            kbd_bg: tokens.canvas_bg,
            hazard_stripe: true,
            ..base
        },
    }
}

/// Per-tab colors and borders for one `TabStyle`.
#[derive(Clone, Copy)]
pub(super) struct TabLook {
    pub(super) bg: gpui::Hsla,
    pub(super) fg: gpui::Hsla,
    pub(super) hover_bg: Option<gpui::Hsla>,
    pub(super) top_accent: Option<gpui::Hsla>,
    pub(super) bottom_accent: Option<gpui::Hsla>,
    pub(super) side_border: Option<gpui::Hsla>,
    pub(super) box_border: Option<gpui::Hsla>,
    pub(super) radius: f32,
    pub(super) capsule: bool,
}

pub(super) fn tab_look(
    style: TabStyle,
    active: bool,
    tokens: &UiTokens,
    control_radius: f32,
) -> TabLook {
    let accent = tokens.accent;
    let mut look = TabLook {
        bg: if active {
            tokens.editor_bg
        } else {
            tokens.chrome_bg
        },
        fg: if active {
            tokens.fg_primary
        } else {
            tokens.fg_secondary
        },
        hover_bg: if active { None } else { Some(tokens.hover_bg) },
        top_accent: None,
        bottom_accent: None,
        side_border: None,
        box_border: None,
        radius: 0.0,
        capsule: false,
    };
    match style {
        TabStyle::TopAccent => {
            look.side_border = Some(tokens.border_subtle);
            look.top_accent = active.then_some(accent);
        }
        TabStyle::Capsule => {
            look.capsule = true;
            if active {
                look.fg = tokens.selected_fg;
            }
            look.radius = control_radius;
            look.bg = if active {
                tokens.selected_bg
            } else {
                tokens.chrome_bg
            };
            look.box_border = Some(if active {
                tokens.border_subtle
            } else {
                tokens.chrome_bg
            });
        }
        TabStyle::Underline => look.bottom_accent = active.then_some(accent),
        TabStyle::Angular => {
            look.side_border = Some(tokens.border_subtle);
            look.top_accent = active.then_some(accent);
        }
        TabStyle::Indexed => {
            look.side_border = Some(tokens.border_subtle);
            look.bottom_accent = active.then_some(accent);
        }
    }
    look
}

/// Applies the shared tab frame (colors, radius, borders, hover, height) to a tab element.
pub(super) fn tab_chrome(
    el: gpui::Stateful<gpui::Div>,
    look: TabLook,
    tab_h: f32,
) -> gpui::Stateful<gpui::Div> {
    let mut el = el.relative().bg(look.bg).text_color(look.fg);
    if let Some(hover) = look.hover_bg {
        el = el.hover(move |s| s.bg(hover));
    }
    if look.capsule {
        el = el.h(px(tab_h - 8.0)).mx(px(2.0)).rounded(px(look.radius));
    } else {
        el = el.h_full();
        if look.radius > 0.0 {
            el = el.rounded(px(look.radius));
        }
    }
    if let Some(c) = look.box_border {
        el = el.border_1().border_color(c);
    }
    if let Some(c) = look.side_border {
        el = el.border_l_1().border_r_1().border_color(c);
    }
    el
}

/// 2px accent edge drawn at the top or bottom of a tab.
pub(super) fn tab_edge_line(color: gpui::Hsla, top: bool) -> gpui::Div {
    let line = div()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .h(px(2.0))
        .bg(color);
    if top {
        line.top(px(0.0))
    } else {
        line.bottom(px(0.0))
    }
}

impl Focusable for Workbench {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.diff_open {
            if let Some(diff) = self.git_diff.as_mut() {
                if diff.needs_focus {
                    if let Some(ed) = diff
                        .right_editor
                        .clone()
                        .or_else(|| diff.left_editor.clone())
                    {
                        diff.needs_focus = false;
                        if self.input_focus == InputFocus::Editor {
                            let fh = ed.read(cx).focus_handle(cx);
                            window.focus(&fh, cx);
                        }
                    }
                }
            }
        }

        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let t = &self.theme;

        let mut center = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(tokens.editor_bg)
            .child(self.render_tabs_bar(cx));

        // Breadcrumbs bar (file path segments + active cursor diagnostic)
        if !self.diff_open && !self.git_graph_open {
            if let Some(editor) = self.tabs.get(self.active_tab) {
                let view = editor.read(cx);
                let crumbs: Vec<String> = if let Some(path) = view.file_path() {
                    let rel = self
                        .workspace_dir()
                        .and_then(|root| path.strip_prefix(root).ok())
                        .unwrap_or(path.as_path());
                    rel.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect()
                } else {
                    vec![view.title()]
                };
                let cursor_diag = view
                    .diagnostic_at_cursor()
                    .map(|d| (d.severity, d.message.clone()));
                let last_crumb = crumbs.len().saturating_sub(1);
                let mut crumb_row = div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap();
                for (i, seg) in crumbs.into_iter().enumerate() {
                    if i > 0 {
                        crumb_row = crumb_row.child(
                            icons::icon(icons::CHEVRON_RIGHT, 10.0).text_color(tokens.fg_muted),
                        );
                    }
                    crumb_row = crumb_row.child(
                        div()
                            .text_color(if i == last_crumb {
                                tokens.fg_primary
                            } else {
                                tokens.fg_muted
                            })
                            .child(seg),
                    );
                }
                center = center.child(
                    div()
                        .h(px(26.0))
                        .w_full()
                        .px(px(12.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .flex_shrink_0()
                        .bg(tokens.editor_bg)
                        .border_b_1()
                        .border_color(tokens.border_subtle)
                        .text_size(px(11.0))
                        .child(crumb_row)
                        .children(cursor_diag.map(|(sev, msg)| {
                            let color = match sev {
                                DiagnosticSeverity::Error => rgb(0xf48771),
                                DiagnosticSeverity::Warning => rgb(0xcca700),
                                _ => rgb(0x75beff),
                            };
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(color)
                                .child(msg)
                        })),
                );
            }
        }

        if self.find_open && !self.git_graph_open {
            center = center.child(self.render_find_bar(window, cx));
        }

        if self.diff_open && self.git_diff.is_some() {
            center = center.child(self.render_diff_editor(cx));
        } else if self.git_graph_open {
            center = center.child(self.render_git_graph(cx));
        } else if let Some(active_editor) = self.tabs.get(self.active_tab).cloned() {
            let mut editor_row = div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_row()
                .overflow_hidden()
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .overflow_hidden()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, _w, _cx| {
                                this.input_focus = InputFocus::Editor;
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, e: &MouseDownEvent, _w, cx| {
                                cx.stop_propagation();
                                this.input_focus = InputFocus::Editor;
                                this.git_repo_context_menu = None;
                                this.explorer_context_menu = None;
                                this.editor_context_menu = Some(e.position);
                                cx.notify();
                            }),
                        )
                        .child(active_editor),
                );

            if let Some(split) = self.split_editor.clone() {
                let split_title = split.read(cx).title();
                editor_row = editor_row
                    .child(
                        div()
                            .w(px(2.0))
                            .h_full()
                            .flex_shrink_0()
                            .bg(hsla(t.panel_border)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .h(px(24.0))
                                    .w_full()
                                    .px(px(10.0))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .flex_shrink_0()
                                    .bg(hsla(t.tabs_bg))
                                    .border_b_1()
                                    .border_color(hsla(t.panel_border))
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.tab_active_fg))
                                    .child(format!("Split · {split_title}"))
                                    .child(
                                        div()
                                            .id("split-close")
                                            .cursor(CursorStyle::PointingHand)
                                            .px(px(4.0))
                                            .text_color(hsla(t.muted_fg))
                                            .hover(|s| s.text_color(hsla(t.tab_active_fg)))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _e, w, cx| {
                                                    this.split_editor = None;
                                                    this.focus_active_editor(w, cx);
                                                    cx.notify();
                                                }),
                                            )
                                            .child("×"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .w_full()
                                    .overflow_hidden()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _e, _w, _cx| {
                                            this.input_focus = InputFocus::Editor;
                                        }),
                                    )
                                    .child(split),
                            ),
                    );
            }
            if metrics.show_floating_editor_dock {
                editor_row = editor_row.child(self.render_floating_editor_dock(cx));
            }
            if self.layout.centered_editor && self.split_editor.is_none() {
                center = center.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .justify_center()
                        .bg(tokens.canvas_bg)
                        .overflow_hidden()
                        .child(
                            div()
                                .w_full()
                                .max_w(px(920.0))
                                .h_full()
                                .flex()
                                .flex_col()
                                .bg(tokens.editor_bg)
                                .border_l_1()
                                .border_r_1()
                                .border_color(tokens.border_subtle)
                                .overflow_hidden()
                                .child(editor_row),
                        ),
                );
            } else {
                center = center.child(editor_row);
            }
        } else {
            center = center.child(self.render_empty_state(cx));
        }

        let in_agents_view = self.is_explorer_side_open()
            && self.left_panel == LeftPanel::Agents
            && !self.diff_open
            && !self.git_graph_open;

        if in_agents_view {
            center = div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .bg(hsla(t.panel_bg))
                .child(self.render_agent_tabs_bar(cx))
                .child(self.render_terminal_body_only(cx));
        } else if self.terminal_open && self.layout.terminal == TerminalSlot::Bottom {
            if self.terminal_maximized {
                center = div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(hsla(t.panel_bg))
                    .child(self.render_terminal_panel(None, cx));
            } else {
                let term_h = self.effective_terminal_height(window);
                center = center
                    .child(resize_handle(
                        "resize-terminal",
                        false,
                        &tokens,
                        self.handle_thickness(),
                        CursorStyle::ResizeUpDown,
                        cx.listener(|this, e, _w, cx| {
                            this.start_resize(ResizeTarget::Terminal, e, cx)
                        }),
                    ))
                    .child(self.render_terminal_panel(Some(term_h), cx));
            }
        }

        let mut body = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_row()
            .overflow_hidden();

        if metrics.show_activity_bar && self.layout.activity_bar {
            body = body.child(self.render_activity_bar(cx));
        }

        let left_has_panel =
            self.layout.explorer == PanelSlot::Left || self.layout.git == PanelSlot::Left;
        let hide_center = (self.left_open && left_has_panel && self.left_maximized)
            || (self.right_open && self.right_maximized);

        if self.left_open && left_has_panel && !(self.right_open && self.right_maximized) {
            let left_slot = if self.layout.git == PanelSlot::Left
                && self.layout.explorer != PanelSlot::Left
            {
                self.render_right_sidebar(cx)
            } else if self.layout.git == PanelSlot::Left && self.layout.explorer == PanelSlot::Left
            {
                let container = div()
                    .h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .child(self.render_left_sidebar(cx)),
                    )
                    .child(div().h(px(2.0)).w_full().bg(hsla(t.panel_border)))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .child(self.render_right_sidebar(cx)),
                    );
                if self.left_maximized {
                    container.flex_1().min_w_0()
                } else {
                    container.w(px(self.left_width)).flex_shrink_0()
                }
            } else {
                let container = div()
                    .h_full()
                    .overflow_hidden()
                    .child(self.render_left_sidebar(cx));
                if self.left_maximized {
                    container.flex_1().min_w_0()
                } else {
                    container.w(px(self.left_width)).flex_shrink_0()
                }
            };
            body = body.child(self.pane_frame(left_slot, false));
            if !self.left_maximized {
                body = body.child(resize_handle(
                    "resize-left",
                    true,
                    &tokens,
                    self.handle_thickness(),
                    CursorStyle::ResizeLeftRight,
                    cx.listener(|this, e, _w, cx| {
                        this.start_resize(ResizeTarget::LeftSidebar, e, cx)
                    }),
                ));
            }
        }

        if !hide_center {
            body = body.child(self.pane_frame(center, true));
        }

        if self.right_open && !(self.left_open && self.left_maximized) {
            let right_slot = if self.layout.explorer == PanelSlot::Right
                && self.layout.git == PanelSlot::Right
            {
                let container = div()
                    .h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .child(self.render_left_sidebar(cx)),
                    )
                    .child(div().h(px(2.0)).w_full().bg(hsla(t.panel_border)))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .child(self.render_right_sidebar(cx)),
                    );
                if self.right_maximized {
                    container.flex_1().min_w_0()
                } else {
                    container.w(px(self.right_width)).flex_shrink_0()
                }
            } else if self.layout.explorer == PanelSlot::Right {
                let container = div()
                    .h_full()
                    .overflow_hidden()
                    .child(self.render_left_sidebar(cx));
                if self.right_maximized {
                    container.flex_1().min_w_0()
                } else {
                    container.w(px(self.right_width)).flex_shrink_0()
                }
            } else if self.layout.terminal == TerminalSlot::Right
                && self.terminal_open
                && self.layout.git != PanelSlot::Right
            {
                let container = div()
                    .h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(self.render_terminal_panel(None, cx));
                if self.right_maximized {
                    container.flex_1().min_w_0()
                } else {
                    container.w(px(self.right_width)).flex_shrink_0()
                }
            } else {
                self.render_right_sidebar(cx)
            };
            if !self.right_maximized {
                body = body.child(resize_handle(
                    "resize-right",
                    true,
                    &tokens,
                    self.handle_thickness(),
                    CursorStyle::ResizeLeftRight,
                    cx.listener(|this, e, _w, cx| {
                        this.start_resize(ResizeTarget::RightSidebar, e, cx)
                    }),
                ));
            }
            body = body.child(self.pane_frame(right_slot, false));
        }

        // Shell below the titlebar: outer padding and pane gutters only apply to padded styles.
        let mut shell = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(tokens.canvas_bg)
            .p(px(metrics.outer_padding))
            .gap(px(metrics.pane_gap));

        // Top-docked collapsible terminal ribbon (Command-First Inverted layout).
        if !in_agents_view && self.terminal_open && self.layout.terminal == TerminalSlot::Top {
            let term_h = self.effective_terminal_height(window);
            shell = shell
                .child(self.pane_frame(self.render_terminal_panel(Some(term_h), cx), false))
                .child(resize_handle(
                    "resize-terminal-top",
                    false,
                    &tokens,
                    self.handle_thickness(),
                    CursorStyle::ResizeUpDown,
                    cx.listener(|this, e, _w, cx| {
                        this.start_resize(ResizeTarget::Terminal, e, cx)
                    }),
                ));
        }

        shell = shell.child(body);
        if self.layout.status_bar {
            shell = shell.child(self.render_status_bar(cx));
        } else if self.layout.floating_status_pill {
            shell = shell.child(self.render_floating_status_pill(cx));
        }
        if self.layout.floating_split_dock {
            shell = shell.child(self.render_floating_split_dock(cx));
        }

        let (ui_font_base, ui_font_italic) = self
            .ui_font_family
            .as_deref()
            .map(crate::editor::font::split_font_spec)
            .map(|(f, it)| ((!f.is_empty()).then(|| f.to_string()), it))
            .unwrap_or((None, false));
        let ui_font_base = ui_font_base.or_else(|| {
            metrics
                .mono_chrome
                .then(|| crate::editor::EditorView::mono_font_family().to_string())
        });
        let mut root = div()
            .id("workbench-root")
            .relative()
            .when_some(ui_font_base, |el, family| el.font_family(family))
            .when(ui_font_italic, |el| el.italic())
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(tokens.canvas_bg)
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .capture_key_down(cx.listener(Self::on_key_down))
            .child(
                div()
                    .h(px(metrics.titlebar_height))
                    .w_full()
                    .flex_shrink_0()
                    .bg(tokens.chrome_bg),
            )
            .child(shell);
        if !window.is_maximized() {
            root = root.border_1().border_color(tokens.border_subtle);
        }

        if self.active_menu.is_some() {
            root = root.child(
                div()
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .size_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, _w, cx| {
                            this.active_menu = None;
                            cx.notify();
                        }),
                    ),
            );
        }

        root = root.child(self.render_menu_bar(window, cx));
        if metrics.show_hazard_stripe {
            root = root.child(self.render_hazard_stripe());
        }
        root = self.attach_window_resize_handles(root, window);

        if let Some((repo_idx, pos)) = self.git_repo_context_menu {
            root = root.child(self.render_git_repo_context_menu(repo_idx, pos, cx));
        }

        if let Some((path, is_dir, is_root, pos)) = self.explorer_context_menu.clone() {
            root = root.child(self.render_explorer_context_menu(path, is_dir, is_root, pos, cx));
        }

        if let Some(pos) = self.editor_context_menu {
            root = root.child(self.render_editor_context_menu(pos, cx));
        }

        if self.tutorial.is_some() {
            root = root.child(self.render_tutorial_overlay(cx));
        }

        if matches!(
            self.explorer_prompt,
            Some(ExplorerPrompt::NameNewAgent { .. } | ExplorerPrompt::NameNewTerminal { .. })
        ) {
            root = root.child(self.render_launch_name_modal(cx));
        }

        if self.palette_open {
            root = root.child(self.render_command_palette(cx));
        }

        if self.layout_modal_open {
            root = root.child(self.render_layout_customizer_modal(cx));
        }

        if let Some(dialog) = &self.close_confirm {
            root = root.child(self.render_close_confirm_dialog(dialog, cx));
        }

        root
    }
}

fn prompt_value_mut(prompt: &mut ExplorerPrompt) -> &mut TextInputState {
    match prompt {
        ExplorerPrompt::NewFile { value, .. }
        | ExplorerPrompt::NewFolder { value, .. }
        | ExplorerPrompt::Rename { value, .. }
        | ExplorerPrompt::RenameAgentWorkspace { value, .. }
        | ExplorerPrompt::NameNewAgent { value, .. }
        | ExplorerPrompt::NameNewTerminal { value, .. }
        | ExplorerPrompt::RenameAgent { value, .. }
        | ExplorerPrompt::RestartAgent { value, .. }
        | ExplorerPrompt::ImportTheme { value } => value,
    }
}

fn spawn_new_window(folder: Option<&Path>) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not resolve fastide executable: {e}"))?;
    let mut cmd = std::process::Command::new(exe);
    if let Some(dir) = folder {
        cmd.arg(dir);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.env("FASTIDE_DETACHED", "1").process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open new window: {e}"))
}

fn load_trusted_workspaces() -> HashSet<PathBuf> {
    let Some(path) = user_config_path("trusted_workspaces.conf") else {
        return HashSet::new();
    };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashSet::new();
    };
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn save_trusted_workspaces(roots: &HashSet<PathBuf>) {
    let Some(path) = user_config_path("trusted_workspaces.conf") else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut lines: Vec<String> = roots
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    lines.sort();
    let _ = std::fs::write(path, lines.join("\n"));
}

fn load_custom_themes() -> Vec<Theme> {
    let mut themes = Vec::new();
    if let Some(themes_dir) = user_config_path("themes") {
        themes.extend(vscode_compat::discover_themes_in_dir(&themes_dir));
    }
    if let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    {
        let vscode_exts = home.join(".vscode").join("extensions");
        if vscode_exts.is_dir() {
            themes.extend(vscode_compat::discover_vscode_extension_themes(
                &vscode_exts,
            ));
        }
    }
    themes
}

fn expand_folder_query(query: &str) -> PathBuf {
    workspace::expand_user_path(query, None)
}

fn user_config_path(filename: &str) -> Option<PathBuf> {
    workspace::user_config_path(filename)
}

fn clamp_terminal_height(requested: f32, viewport_h: f32, chrome_h: f32) -> f32 {
    if viewport_h <= 0.0 {
        return requested.max(MIN_TERMINAL_HEIGHT);
    }
    let max_for_viewport = (viewport_h - chrome_h).max(MIN_TERMINAL_HEIGHT);
    requested.clamp(MIN_TERMINAL_HEIGHT, max_for_viewport)
}

fn resolve_startup_theme(
    settings: &Settings,
    saved_theme: Option<&str>,
    custom_theme: Option<Theme>,
) -> Theme {
    if let Some(custom) = custom_theme {
        if let Some(saved_name) = saved_theme {
            if !custom.name.eq_ignore_ascii_case(saved_name) {
                if let Some(saved) = Theme::find_by_name(saved_name) {
                    return saved;
                }
            }
        }
        return custom;
    }
    if settings.color_theme_configured {
        return Theme::by_name(&settings.color_theme);
    }
    if let Some(saved) = saved_theme.and_then(Theme::find_by_name) {
        return saved;
    }
    Theme::by_name(&settings.color_theme)
}

fn canonicalize_dir(path: PathBuf) -> PathBuf {
    workspace::canonicalize_dir(path)
}

fn scroll_for_revealed_row(current_scroll: usize, row_idx: usize, visible_rows: usize) -> usize {
    let vis = visible_rows.max(1);
    if row_idx >= current_scroll && row_idx < current_scroll.saturating_add(vis) {
        current_scroll
    } else {
        row_idx.saturating_sub(4)
    }
}

fn terminal_skips_shell(
    control: bool,
    shift: bool,
    alt: bool,
    key_lc: &str,
    key_char: Option<&str>,
) -> bool {
    let is_toggle_term = (control && !alt && matches!(key_lc, "`" | ":"))
        || (control && shift && !alt && matches!(key_lc, ":" | ";" | "."))
        || (control && !alt && key_char == Some(":"));
    let is_ctrl_shift_workbench = control && shift && !alt && !matches!(key_lc, "c" | "v");
    let is_ctrl_workbench = control
        && !shift
        && !alt
        && matches!(
            key_lc,
            "p" | "j"
                | "s"
                | "n"
                | "q"
                | ","
                | "tab"
                | "pageup"
                | "pagedown"
                | "="
                | "+"
                | "-"
                | "0"
        );
    let is_fn_workbench = !control && !alt && !shift && key_lc == "f1";
    is_toggle_term || is_ctrl_shift_workbench || is_ctrl_workbench || is_fn_workbench
}

fn resolve_startup_paths(
    cli_paths: Vec<PathBuf>,
    saved_workspace: Option<&Path>,
    cwd: Option<PathBuf>,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (roots, files) =
        workspace::resolve_startup_workspace_roots(cli_paths, saved_workspace, cwd, true, false);
    let roots = roots
        .into_iter()
        .map(|p| workspace::wsl::normalize_wsl_unc(&p))
        .collect();
    let files = files
        .into_iter()
        .map(|p| workspace::wsl::normalize_wsl_unc(&p))
        .collect();
    (roots, files)
}

fn should_hide_agents_screen(
    explorer_side_open: bool,
    left_panel: LeftPanel,
    diff_open: bool,
    git_graph_open: bool,
) -> bool {
    explorer_side_open && left_panel == LeftPanel::Agents && !diff_open && !git_graph_open
}

fn discover_git_repos_for_roots(roots: &[PathBuf]) -> Vec<(GitRepo, PathBuf)> {
    let mut seen = HashSet::new();
    let mut discovered = Vec::new();
    for root in roots {
        for repo in GitRepo::discover_all(root) {
            if seen.insert(repo.root().to_path_buf()) {
                discovered.push((repo, root.clone()));
            }
        }
    }
    discovered
}

fn reconcile_discovered_git_repos(
    existing: Vec<RepoState>,
    discovered: &[(GitRepo, PathBuf)],
    ignored: &HashSet<PathBuf>,
    preserve_existing: bool,
) -> Vec<RepoState> {
    let mut existing_by_root: HashMap<PathBuf, RepoState> = if preserve_existing {
        existing
            .into_iter()
            .map(|r| (r.repo.root().to_path_buf(), r))
            .collect()
    } else {
        HashMap::new()
    };

    let mut next = Vec::with_capacity(discovered.len());
    for (repo, owner_root) in discovered {
        let key = repo.root().to_path_buf();
        if ignored.contains(&key) {
            continue;
        }
        if let Some(mut prev) = existing_by_root.remove(&key) {
            prev.display_name = repo.display_name(Some(owner_root));
            prev.loading = true;
            prev.feedback = None;
            next.push(prev);
        } else {
            next.push(RepoState::new_pending(repo.clone(), Some(owner_root)));
        }
    }
    next
}

/// Clamps a horizontal strip scroll offset between `-max_offset_x` and `0.0`.
pub(super) fn clamp_horizontal_scroll_offset(
    current_x: f32,
    step: f32,
    max_offset_x: f32,
) -> f32 {
    let min_x = -max_offset_x.max(0.0);
    (current_x + step).clamp(min_x, 0.0)
}

/// Applies a horizontal scroll step to a `ScrollHandle`, clamping within content bounds.
pub(super) fn scroll_strip_x(handle: &gpui::ScrollHandle, step: f32) {
    let cur = handle.offset();
    let max_x = f32::from(handle.max_offset().x);
    let next_x = clamp_horizontal_scroll_offset(f32::from(cur.x), step, max_x);
    handle.set_offset(gpui::point(px(next_x), cur.y));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_restores_saved_workspace_when_no_cli_paths_given() {
        let base = std::env::temp_dir().join(format!("fastide-ws-test-{}", std::process::id()));
        let saved = base.join("saved-ws");
        let cwd = base.join("cwd-ws");
        let cli_dir = base.join("cli-ws");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&saved).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&cli_dir).unwrap();

        // No CLI paths -> restores saved workspace.
        let (roots, files) = resolve_startup_paths(Vec::new(), Some(&saved), Some(cwd.clone()));
        assert_eq!(roots, vec![saved.clone()]);
        assert!(files.is_empty());

        // Missing saved workspace -> falls back to cwd.
        let missing = base.join("deleted-ws");
        let (roots, _) = resolve_startup_paths(Vec::new(), Some(&missing), Some(cwd.clone()));
        assert_eq!(roots, vec![cwd.clone()]);

        // Explicit CLI directory overrides saved workspace.
        let (roots, _) =
            resolve_startup_paths(vec![cli_dir.clone()], Some(&saved), Some(cwd.clone()));
        assert_eq!(roots, vec![cli_dir]);

        // Explicit CLI file opens file with cwd instead of overriding with saved workspace.
        let file = cwd.join("main.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();
        let (roots, files) =
            resolve_startup_paths(vec![file.clone()], Some(&saved), Some(cwd.clone()));
        assert_eq!(roots, vec![cwd.canonicalize().unwrap()]);
        assert_eq!(files, vec![file]);

        // Relative CLI path (e.g. `.`) is canonicalized so session persistence never saves `.`.
        let (roots, _) = resolve_startup_paths(vec![PathBuf::from(".")], Some(&saved), None);
        assert_eq!(roots.len(), 1);
        assert!(roots[0].is_absolute());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn startup_theme_respects_session_and_explicit_settings() {
        let default_settings = Settings::default();
        let from_session = resolve_startup_theme(&default_settings, Some("Tokyo Night"), None);
        assert_eq!(from_session.name, "Tokyo Night");

        let mut explicit_settings = Settings::default();
        explicit_settings
            .apply_jsonc(r#"{ "workbench.colorTheme": "Nord" }"#)
            .unwrap();
        let from_settings =
            resolve_startup_theme(&explicit_settings, Some("Dark+ (default dark)"), None);
        assert_eq!(from_settings.name, "Nord");

        // Every builtin theme restores cleanly from saved session state.
        for builtin in Theme::all_builtin() {
            let restored = resolve_startup_theme(&default_settings, Some(&builtin.name), None);
            assert_eq!(restored.name, builtin.name);
        }
    }

    #[test]
    fn terminal_height_clamps_to_non_fullscreen_viewport() {
        // Large viewport preserves requested height.
        assert_eq!(clamp_terminal_height(260.0, 900.0, 97.0), 260.0);
        // Smaller non-fullscreen viewport clamps oversized terminal height so the bottom stays visible.
        let clamped = clamp_terminal_height(450.0, 520.0, 97.0);
        assert!(clamped < 450.0);
        assert!(clamped >= MIN_TERMINAL_HEIGHT);
    }

    #[test]
    fn terminal_forwards_ctrl_b_to_pty_while_keeping_workbench_shortcuts() {
        // Ctrl+B must reach terminal apps (e.g. tmux, readline) instead of toggling sidebar.
        assert!(!terminal_skips_shell(true, false, false, "b", None));
        // Existing workbench shortcuts continue to bypass the shell.
        assert!(terminal_skips_shell(true, false, false, "p", None));
        assert!(terminal_skips_shell(true, false, false, "j", None));
        assert!(terminal_skips_shell(true, false, false, ":", Some(":")));
        assert!(terminal_skips_shell(false, false, false, "f1", None));
    }

    #[test]
    fn explorer_reveal_keeps_scroll_when_row_is_already_visible() {
        // Selecting a file already in the visible window must not jump the scroll position.
        assert_eq!(scroll_for_revealed_row(10, 15, 30), 10);
        assert_eq!(scroll_for_revealed_row(10, 10, 30), 10);
        assert_eq!(scroll_for_revealed_row(10, 39, 30), 10);
        // Off-screen files still scroll into view with a small top context.
        assert_eq!(scroll_for_revealed_row(10, 5, 30), 1);
        assert_eq!(scroll_for_revealed_row(10, 50, 30), 46);
    }

    #[test]
    fn multi_root_git_reopen_preserves_repos_from_other_workspace_roots() {
        let base = std::env::temp_dir().join(format!(
            "fastide-multi-root-git-reopen-{}",
            std::process::id()
        ));
        let ws_a = base.join("ws-a");
        let ws_b = base.join("ws-b");
        let repo_a1 = ws_a.join("repo-a1");
        let repo_a2 = ws_a.join("repo-a2");
        let repo_b1 = ws_b.join("repo-b1");
        let _ = std::fs::remove_dir_all(&base);
        for repo_dir in [&repo_a1, &repo_a2, &repo_b1] {
            std::fs::create_dir_all(repo_dir.join(".git")).unwrap();
        }

        // Discovering across all workspace roots finds repos from both roots and deduplicates repeats.
        let discovered =
            discover_git_repos_for_roots(&[ws_a.clone(), ws_b.clone(), ws_b.clone()]);
        assert_eq!(discovered.len(), 3);

        let a1_root = repo_a1.canonicalize().unwrap();
        let a2_root = repo_a2.canonicalize().unwrap();
        let b1_root = repo_b1.canonicalize().unwrap();

        // Simulate repo_a2 closed (ignored), repo_a1 and repo_b1 open (with custom state on repo_a1).
        let mut ignored = HashSet::new();
        ignored.insert(a2_root.clone());
        let mut existing = reconcile_discovered_git_repos(Vec::new(), &discovered, &ignored, false);
        assert_eq!(existing.len(), 2);
        let a1_state = existing
            .iter_mut()
            .find(|r| r.repo.root() == a1_root.as_path())
            .expect("repo-a1 should be open");
        a1_state.expanded = false;

        // Reopening repo_a2 must keep repo_a1 (with its state) and repo_b1 from the other root.
        ignored.remove(&a2_root);
        let reopened = reconcile_discovered_git_repos(existing, &discovered, &ignored, true);
        let reopened_roots: HashSet<PathBuf> = reopened
            .iter()
            .map(|r| r.repo.root().to_path_buf())
            .collect();
        assert_eq!(reopened.len(), 3);
        assert!(reopened_roots.contains(&a1_root));
        assert!(reopened_roots.contains(&a2_root));
        assert!(reopened_roots.contains(&b1_root));

        let preserved_a1 = reopened
            .iter()
            .find(|r| r.repo.root() == a1_root.as_path())
            .unwrap();
        assert!(!preserved_a1.expanded);

        // Single-root discovery still preserves previous single-root behavior.
        let single_discovered = discover_git_repos_for_roots(&[ws_a.clone()]);
        assert_eq!(single_discovered.len(), 2);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ctrl_shift_l_toggles_agents_screen_visibility() {
        // When the Agents screen is currently shown, Ctrl+Shift+L hides it.
        assert!(should_hide_agents_screen(
            true,
            LeftPanel::Agents,
            false,
            false
        ));
        // Otherwise it opens/shows the Agents screen instead of hiding.
        assert!(!should_hide_agents_screen(
            false,
            LeftPanel::Agents,
            false,
            false
        ));
        assert!(!should_hide_agents_screen(
            true,
            LeftPanel::Explorer,
            false,
            false
        ));
        assert!(!should_hide_agents_screen(
            true,
            LeftPanel::Agents,
            true,
            false
        ));
        assert!(!should_hide_agents_screen(
            true,
            LeftPanel::Agents,
            false,
            true
        ));
        // Both Ctrl+Shift+T and Ctrl+Shift+L bypass the PTY so they work while a terminal is focused.
        assert!(terminal_skips_shell(true, true, false, "t", None));
        assert!(terminal_skips_shell(true, true, false, "l", None));
        // Ctrl+Shift+B (terminal/agent switcher) and Ctrl+Shift+W (workspace switcher) also bypass PTY.
        assert!(terminal_skips_shell(true, true, false, "b", None));
        assert!(terminal_skips_shell(true, true, false, "w", None));
        // Plain Ctrl+B and Ctrl+Shift+C/V still stay in the terminal PTY.
        assert!(!terminal_skips_shell(true, false, false, "b", None));
        assert!(!terminal_skips_shell(true, true, false, "c", None));
        assert!(!terminal_skips_shell(true, true, false, "v", None));
    }

    #[test]
    fn topbar_look_uses_restrained_borders_for_all_styles() {
        for &style in UiStyle::ALL {
            let theme = theme::Theme::find_by_name(style.default_theme_name()).unwrap();
            let tokens = UiTokens::resolve(&theme, style);
            let look = topbar_look(style, &tokens);
            assert!(
                !look.border_thick,
                "{style:?} topbar should use a crisp 1px border, not border_thick"
            );
            assert_ne!(
                look.command_border, tokens.accent,
                "{style:?} command_border should not use raw accent"
            );
            assert_ne!(
                look.border, tokens.accent,
                "{style:?} topbar border should not use raw accent"
            );
        }
    }

    #[test]
    fn tab_look_keeps_docked_tabs_flat_and_borders_subtle() {
        let theme = theme::Theme::find_by_name(UiStyle::GhostInTheShell.default_theme_name()).unwrap();
        let tokens = UiTokens::resolve(&theme, UiStyle::GhostInTheShell);

        let top_accent = tab_look(TabStyle::TopAccent, true, &tokens, 6.0);
        assert_eq!(top_accent.radius, 0.0, "TopAccent docked tabs should stay flat");
        assert_eq!(top_accent.side_border, Some(tokens.border_subtle));

        let angular = tab_look(TabStyle::Angular, true, &tokens, 0.0);
        assert_eq!(angular.side_border, Some(tokens.border_subtle));
        assert_eq!(angular.top_accent, Some(tokens.accent));
    }

    #[test]
    fn horizontal_scroll_offset_clamps_to_content_bounds() {
        assert_eq!(clamp_horizontal_scroll_offset(0.0, 100.0, 400.0), 0.0);
        assert_eq!(clamp_horizontal_scroll_offset(0.0, -180.0, 400.0), -180.0);
        assert_eq!(clamp_horizontal_scroll_offset(-300.0, -180.0, 400.0), -400.0);
        assert_eq!(clamp_horizontal_scroll_offset(0.0, -180.0, 0.0), 0.0);
    }
}
