use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use commands::{CommandRegistry, ContextMap};
use git::GitRepo;
use gpui::{
    div, img, px, rgb, AppContext, ClipboardItem, Context, CursorStyle, Entity, FocusHandle,
    Focusable, Image, ImageFormat, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Render, ScrollDelta, ScrollEvent,
    StatefulInteractiveElement, Styled, Window,
};
use keymap::{KeyChord, Keymap, KeymapResolver, Preset, ResolveOutcome};
use lsp_client::{
    eslint_lsp_candidates, is_eslint_language, run_eslint_cli,
    server_candidates_for_language_trusted, server_key_for_language, CompletionItem, Diagnostic,
    DiagnosticSeverity, LspClient,
};
use syntax::{extract_symbols, DocumentSymbol};
use terminal::TerminalSession;
use theme::Theme;
use workspace::{FileTree, SearchMatch, WorkspaceWatcher};

use crate::editor::{EditorEvent, EditorView};
use crate::icons;
use crate::theme::hsla;
use crate::updater::{self, UpdateCheckOutcome, UpdateInfo, UpdateStatus};

mod close_confirm;
mod text_input;
use text_input::{TextInputOutcome, TextInputState};
mod git_panel;
mod layout;
mod session;
mod settings;
mod terminal_panel;

use close_confirm::CloseConfirmDialog;
use git_panel::{GitDiffView, RepoState};
use layout::{LayoutConfig, LayoutPreset, PanelSlot, TerminalSlot};
use session::SessionState;
use settings::Settings;
use terminal_panel::TerminalLayout;

const ACTIVITY_BAR_WIDTH: f32 = 48.0;
const MENU_BAR_HEIGHT: f32 = 30.0;
const STATUS_BAR_HEIGHT: f32 = 24.0;
const TABS_BAR_HEIGHT: f32 = 35.0;
const MIN_SIDEBAR_WIDTH: f32 = 150.0;
const MAX_SIDEBAR_WIDTH: f32 = 520.0;
const MIN_TERMINAL_HEIGHT: f32 = 112.0;
const MAX_TERMINAL_HEIGHT: f32 = 520.0;
const EXPLORER_VISIBLE_ROWS: usize = 45;
const MAX_LSP_SYNC_BYTES: usize = 2 * 1024 * 1024;
const MAX_CLOSED_TABS: usize = 50;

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
    GoToSymbol,
    RenameSymbol,
    Problems,
    OpenFolder,
    OpenFolderNewWindow,
    AddFolder,
    RemoveFolder,
    PickProjectRoot,
    MoveToFolder,
    SaveAs,
    References,
    ThemePicker,
    LayoutPicker,
    GitBranch,
    GitCreateBranch,
    FileHistory,
    KeymapPreset,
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
}

#[derive(Debug, Clone)]
enum ExplorerPrompt {
    NewFile { parent: PathBuf, value: String },
    NewFolder { parent: PathBuf, value: String },
    Rename { target: PathBuf, value: String },
    ImportTheme { value: String },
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
                accel: "Ctrl+J",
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
                label: "New Terminal",
                command: "workbench.action.terminal.new",
                accel: "Ctrl+Shift+`",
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
    app_logo: Arc<Image>,
    settings: Settings,
    commands: CommandRegistry,
    keymap: Keymap,
    resolver: KeymapResolver,
    focus_handle: FocusHandle,
    tabs: Vec<Entity<EditorView>>,
    active_tab: usize,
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
    diff_open: bool,
    git_init_feedback: Option<(String, bool)>,
    git_repo_context_menu: Option<(usize, gpui::Point<gpui::Pixels>)>,
    ignored_git_repos: HashSet<PathBuf>,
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
    palette_query: String,
    palette_selected: usize,
    active_menu: Option<MenuId>,
    layout: LayoutConfig,
    layout_before_preview: Option<(LayoutConfig, bool, bool, bool)>,
    layout_modal_open: bool,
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
                    if wb.terminal_open {
                        for term in &wb.terminals {
                            if term.take_dirty() {
                                changed = true;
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

        let app_logo = Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/fastide.png").to_vec(),
        ));
        let mut wb = Self {
            theme,
            theme_before_preview: None,
            app_logo,
            settings: settings.clone(),
            commands,
            keymap,
            resolver: KeymapResolver::new(),
            focus_handle,
            tabs,
            active_tab: restored_active,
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
            diff_open: false,
            git_init_feedback: None,
            git_repo_context_menu: None,
            ignored_git_repos: saved_session.ignored_git_repos.iter().cloned().collect(),
            lsp_clients: HashMap::new(),
            lsp_attempted: HashSet::new(),
            trusted_workspaces: load_trusted_workspaces(),
            eslint_diags: HashMap::new(),
            completion_items: Vec::new(),
            symbol_items: Vec::new(),
            problem_items: Vec::new(),
            reference_items: Vec::new(),
            branch_items: Vec::new(),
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
            palette_query: String::new(),
            palette_selected: 0,
            active_menu: None,
            layout: saved_session.layout,
            layout_before_preview: None,
            layout_modal_open: false,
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
        }
        wb.refresh_active_editor_decorations(cx);
        wb.sync_title(window, cx);
        wb.save_session(cx);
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
        self.spawn_git_discovery(root, gen, false, cx);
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

    fn spawn_git_discovery(
        &mut self,
        root: PathBuf,
        gen: u64,
        preserve_existing: bool,
        cx: &mut Context<Self>,
    ) {
        self.git_loading = true;
        cx.spawn(async move |this, cx| {
            let scan_root = root.clone();
            let discovered = cx
                .background_executor()
                .spawn(async move { GitRepo::discover_all(&scan_root) })
                .await;

            // Phase 1: list discovered repositories immediately in Source Control.
            let should_continue = this
                .update(cx, |wb, cx| {
                    if wb.workspace_gen != gen {
                        return false;
                    }
                    let mut existing: HashMap<PathBuf, RepoState> = if preserve_existing {
                        wb.git_repos
                            .drain(..)
                            .map(|r| (r.repo.root().to_path_buf(), r))
                            .collect()
                    } else {
                        wb.git_repos.clear();
                        HashMap::new()
                    };

                    let mut next = Vec::with_capacity(discovered.len());
                    for repo in &discovered {
                        let key = repo.root().to_path_buf();
                        if wb.ignored_git_repos.contains(&key) {
                            continue;
                        }
                        if let Some(mut prev) = existing.remove(&key) {
                            prev.display_name = repo.display_name(Some(&root));
                            prev.loading = true;
                            prev.feedback = None;
                            next.push(prev);
                        } else {
                            next.push(RepoState::new_pending(repo.clone(), Some(&root)));
                        }
                    }
                    wb.git_repos = next;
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
            for repo in discovered {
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
                            wb.reload_git_diff_for(idx);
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
        editor.update(cx, |e, cx| {
            e.word_wrap = s.word_wrap;
            e.tab_size = s.tab_size;
            e.insert_spaces = s.insert_spaces;
            e.trim_trailing_whitespace_on_save = s.trim_trailing_whitespace;
            e.theme = theme;
            e.error_lens_enabled = s.error_lens_enabled;
            cx.notify();
        });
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

    fn reload_settings(&mut self, cx: &mut Context<Self>) {
        let (loaded, warn) = Settings::load(
            user_config_path("settings.json").as_deref(),
            self.workspace_dir(),
        );
        self.settings = loaded;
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

    fn filtered_branches(&self) -> Vec<&String> {
        let q = self.palette_query.trim().to_ascii_lowercase();
        self.branch_items
            .iter()
            .filter(|b| q.is_empty() || b.to_ascii_lowercase().contains(&q))
            .take(12)
            .collect()
    }

    fn filtered_history(&self) -> Vec<git::CommitEntry> {
        let q = self.palette_query.trim().to_ascii_lowercase();
        self.history_items
            .iter()
            .filter(|c| {
                q.is_empty()
                    || c.summary.to_ascii_lowercase().contains(&q)
                    || c.author.to_ascii_lowercase().contains(&q)
                    || c.hash.to_ascii_lowercase().contains(&q)
            })
            .take(12)
            .cloned()
            .collect()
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
        cx.spawn(async move |this, cx| {
            let text = cx
                .background_executor()
                .spawn(async move { repo.commit_diff(&hash, &path) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen {
                    return;
                }
                wb.notice = Some(notice);
                if !text.is_empty() {
                    wb.git_diff = Some(GitDiffView {
                        repo_root,
                        entry: git::GitEntry {
                            path: rel,
                            code: 'M',
                            orig_path: None,
                        },
                        staged: false,
                        text,
                    });
                    wb.diff_open = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn all_themes(&self) -> Vec<Theme> {
        let mut themes = Theme::all_builtin();
        for ct in &self.custom_themes {
            if let Some(existing) = themes
                .iter_mut()
                .find(|t| t.name.eq_ignore_ascii_case(&ct.name))
            {
                *existing = ct.clone();
            } else {
                themes.push(ct.clone());
            }
        }
        themes
    }

    fn filtered_themes(&self) -> Vec<Theme> {
        let q = self.palette_query.trim().to_ascii_lowercase();
        self.all_themes()
            .into_iter()
            .filter(|t| q.is_empty() || t.name.to_ascii_lowercase().contains(&q))
            .collect()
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
                    wb.reload_git_diff_for(idx);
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
        let Some(root) = self.workspace_dir().map(Path::to_path_buf) else {
            self.git_repos.clear();
            self.active_git_repo = 0;
            self.git_loading = false;
            return;
        };
        let gen = self.workspace_gen;
        self.spawn_git_discovery(root, gen, true, cx);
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

    fn run_eslint_cli_for_editor(&self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let (path_opt, lang_id, text, len) = {
            let v = editor.read(cx);
            (
                v.file_path().cloned(),
                v.language().lsp_id(),
                v.buffer_text(),
                v.buffer_len(),
            )
        };
        let Some(path) = path_opt else {
            return;
        };
        if !is_eslint_language(lang_id) || len > MAX_LSP_SYNC_BYTES {
            return;
        }
        let root = self.workspace_dir().map(Path::to_path_buf);
        let trusted = root
            .as_deref()
            .is_some_and(|r| self.is_workspace_trusted(r));
        let gen = self.workspace_gen;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    run_eslint_cli(&path, &text, root.as_deref(), trusted)
                        .map(|diags| (path, diags))
                })
                .await;
            let (path, diags) = match result {
                Ok(pair) => pair,
                Err(err) => {
                    if err != "eslint binary not found" {
                        let _ = this.update(cx, |wb, cx| {
                            if wb.workspace_gen == gen {
                                wb.notice = Some(format!("ESLint: {err}"));
                                cx.notify();
                            }
                        });
                    }
                    return;
                }
            };
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen {
                    return;
                }
                if diags.is_empty() {
                    wb.eslint_diags.remove(&path);
                } else {
                    wb.eslint_diags.insert(path, diags);
                }
                wb.sync_active_diagnostics(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn ensure_lsp_for_editor(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let view = editor.read(cx);
        let Some(path) = view.file_path().cloned() else {
            return;
        };
        let lang_id = view.language().lsp_id();
        let server_key = server_key_for_language(lang_id);
        if server_key.is_empty() {
            return;
        }
        let root_opt = self.workspace_dir().map(Path::to_path_buf);
        let trusted = root_opt
            .as_deref()
            .is_some_and(|r| self.is_workspace_trusted(r));

        if let Some(client) = self.lsp_clients.get(server_key) {
            if view.buffer_len() <= MAX_LSP_SYNC_BYTES {
                client.did_open(&path, lang_id, &view.buffer_text());
            }
        } else if self.lsp_attempted.insert(server_key.to_string()) {
            if let Some(root) = root_opt.clone() {
                let candidates =
                    server_candidates_for_language_trusted(lang_id, Some(&root), trusted);
                if !candidates.is_empty() {
                    let gen = self.workspace_gen;
                    let key_owned = server_key.to_string();
                    let weak_editor = editor.downgrade();
                    let path_clone = path.clone();
                    cx.spawn(async move |this, cx| {
                        let started = cx
                            .background_executor()
                            .spawn(async move {
                                for (bin, args) in candidates {
                                    if let Ok(client) = LspClient::start(&bin, args, &root) {
                                        return Some(client);
                                    }
                                }
                                None
                            })
                            .await;
                        let Some(client) = started else {
                            return;
                        };
                        let _ = this.update(cx, |wb, cx| {
                            if wb.workspace_gen != gen {
                                return;
                            }
                            if let Some(ed) = weak_editor.upgrade() {
                                let v = ed.read(cx);
                                if v.buffer_len() <= MAX_LSP_SYNC_BYTES {
                                    client.did_open(&path_clone, lang_id, &v.buffer_text());
                                }
                            }
                            wb.lsp_clients.insert(key_owned, client);
                        });
                    })
                    .detach();
                }
            }
        }

        if is_eslint_language(lang_id) {
            if let Some(eslint_client) = self.lsp_clients.get("eslint") {
                if view.buffer_len() <= MAX_LSP_SYNC_BYTES {
                    eslint_client.did_open(&path, lang_id, &view.buffer_text());
                }
            } else if self.lsp_attempted.insert("eslint".to_string()) {
                if let Some(root) = root_opt {
                    let candidates = eslint_lsp_candidates(Some(&root), trusted);
                    let gen = self.workspace_gen;
                    let weak_editor = editor.downgrade();
                    let path_clone = path.clone();
                    cx.spawn(async move |this, cx| {
                        let started = cx
                            .background_executor()
                            .spawn(async move {
                                for (bin, args) in candidates {
                                    if let Ok(client) = LspClient::start(&bin, args, &root) {
                                        return Some(client);
                                    }
                                }
                                None
                            })
                            .await;
                        let _ = this.update(cx, |wb, cx| {
                            if wb.workspace_gen != gen {
                                return;
                            }
                            if let Some(client) = started {
                                if let Some(ed) = weak_editor.upgrade() {
                                    let v = ed.read(cx);
                                    if v.buffer_len() <= MAX_LSP_SYNC_BYTES {
                                        client.did_open(&path_clone, lang_id, &v.buffer_text());
                                    }
                                }
                                wb.eslint_diags.clear();
                                wb.lsp_clients.insert("eslint".to_string(), client);
                            } else if let Some(ed) = weak_editor.upgrade() {
                                wb.run_eslint_cli_for_editor(&ed, cx);
                            }
                        });
                    })
                    .detach();
                }
            } else {
                self.run_eslint_cli_for_editor(editor, cx);
            }
        }
    }

    fn sync_active_diagnostics(&self, cx: &mut Context<Self>) {
        let Some(editor) = self.tabs.get(self.active_tab).cloned() else {
            return;
        };
        let (path_opt, lang_id) = {
            let v = editor.read(cx);
            (v.file_path().cloned(), v.language().lsp_id())
        };
        let Some(path) = path_opt else {
            return;
        };
        let server_key = server_key_for_language(lang_id);
        let mut merged = Vec::new();
        if let Some(client) = self.lsp_clients.get(server_key) {
            merged.extend(client.diagnostics_for(&path));
        }
        if is_eslint_language(lang_id) {
            if let Some(eslint_client) = self.lsp_clients.get("eslint") {
                merged.extend(eslint_client.diagnostics_for(&path));
            } else if let Some(cli_diags) = self.eslint_diags.get(&path) {
                merged.extend(cli_diags.iter().cloned());
            }
        }
        if !merged.is_empty()
            || self.lsp_clients.contains_key(server_key)
            || self.lsp_clients.contains_key("eslint")
            || !editor.read(cx).diagnostics.is_empty()
        {
            editor.update(cx, |e, cx| e.set_diagnostics(merged, cx));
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

    fn focus_active_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input_focus = InputFocus::Editor;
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

    fn notify_lsp_tab_closed(&mut self, path: Option<PathBuf>, lang_id: &str, cx: &Context<Self>) {
        let server_key = server_key_for_language(lang_id);
        if server_key.is_empty() {
            return;
        }
        if let Some(path) = path {
            let still_open = self
                .tabs
                .iter()
                .chain(self.split_editor.iter())
                .any(|e| e.read(cx).file_path().is_some_and(|p| p == &path));
            if !still_open {
                if let Some(client) = self.lsp_clients.get(server_key) {
                    client.did_close(&path);
                }
            }
        }
        let any_using_server = self
            .tabs
            .iter()
            .chain(self.split_editor.iter())
            .any(|e| server_key_for_language(e.read(cx).language().lsp_id()) == server_key);
        if !any_using_server {
            self.lsp_clients.remove(server_key);
            self.lsp_attempted.remove(server_key);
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
            self.focus_active_editor(window, cx);
            self.refresh_active_editor_decorations(cx);
            self.sync_title(window, cx);
            cx.notify();
            return;
        }
        self.release_inactive_tab_caches(prev_tab, cx);
        let editor = cx.new(|cx| {
            let mut e = EditorView::new(Some(path), window, cx);
            e.font_scale = self.editor_font_scale;
            e
        });
        self.tabs.push(editor.clone());
        self.track_editor(editor, cx);
        self.active_tab = self.tabs.len() - 1;
        self.diff_open = false;
        self.focus_active_editor(window, cx);
        self.refresh_active_editor_decorations(cx);
        self.sync_title(window, cx);
        self.save_session(cx);
        cx.notify();
    }

    fn open_new_untitled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.release_inactive_tab_caches(self.active_tab, cx);
        let editor = cx.new(|cx| EditorView::new(None, window, cx));
        self.tabs.push(editor.clone());
        self.track_editor(editor, cx);
        self.active_tab = self.tabs.len() - 1;
        self.diff_open = false;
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
        if self.settings.format_on_save {
            let (path_opt, lang_id, text, tab_size, insert_spaces) = {
                let v = editor.read(cx);
                (
                    v.file_path().cloned(),
                    v.language().lsp_id(),
                    v.buffer_text(),
                    v.tab_size,
                    v.insert_spaces,
                )
            };
            let server_key = server_key_for_language(lang_id);
            if let (Some(path), Some(client)) = (path_opt, self.lsp_clients.get(server_key)) {
                client.did_change(&path, &text);
                let edits = client.format_document(&path, tab_size, insert_spaces);
                editor.update(cx, |e, cx| {
                    e.apply_lsp_edits(&edits, window, cx);
                });
            }
        }
        editor.update(cx, |e, cx| e.save_file(window, cx));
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
            self.focus_active_editor(window, cx);
            self.refresh_active_editor_decorations(cx);
            self.sync_title(window, cx);
            self.save_session(cx);
            cx.notify();
        }
    }

    fn open_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        self.explorer_prompt = None;
        self.active_menu = None;
        self.palette_open = true;
        self.palette_mode = mode;
        self.palette_query.clear();
        self.palette_selected = if mode == PaletteMode::ThemePicker {
            self.theme_before_preview = Some(self.theme.clone());
            self.layout_before_preview = None;
            self.all_themes()
                .iter()
                .position(|t| t.name == self.theme.name)
                .unwrap_or(0)
        } else if mode == PaletteMode::LayoutPicker {
            self.theme_before_preview = None;
            self.layout_before_preview = Some((
                self.layout,
                self.left_open,
                self.right_open,
                self.terminal_open,
            ));
            LayoutPreset::SELECTABLE
                .iter()
                .position(|p| *p == self.layout.preset)
                .unwrap_or(0)
        } else {
            self.theme_before_preview = None;
            self.layout_before_preview = None;
            0
        };
        self.resolver.clear();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = false;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.symbol_items.clear();
        self.symbol_items.shrink_to_fit();
        self.problem_items.clear();
        self.problem_items.shrink_to_fit();
        self.reference_items.clear();
        self.reference_items.shrink_to_fit();
        self.branch_items.clear();
        self.branch_items.shrink_to_fit();
        self.history_items.clear();
        self.history_items.shrink_to_fit();
        self.pending_root_action = None;
        self.move_source_path = None;
        if let Some(prev) = self.theme_before_preview.take() {
            self.apply_theme(prev, cx);
        }
        if let Some((prev_layout, left, right, term)) = self.layout_before_preview.take() {
            self.layout = prev_layout;
            self.left_open = left;
            self.right_open = right;
            self.terminal_open = term;
        }
        self.focus_active_editor(window, cx);
        crate::memory::reclaim_memory();
        cx.notify();
    }

    fn preview_selected_theme(&mut self, cx: &mut Context<Self>) {
        if self.palette_mode == PaletteMode::ThemePicker {
            if let Some(theme) = self.filtered_themes().get(self.palette_selected).cloned() {
                self.apply_theme(theme, cx);
            }
        } else if self.palette_mode == PaletteMode::LayoutPicker {
            if let Some(&preset) = LayoutPreset::SELECTABLE.get(self.palette_selected) {
                self.layout = LayoutConfig::from_preset(preset);
                self.sync_layout_visibility();
                cx.notify();
            }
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

    fn open_folder_matches(&self) -> Vec<PathBuf> {
        let query = expand_folder_query(&self.palette_query);
        let (parent, fragment) = if query.is_dir() {
            (query, String::new())
        } else {
            let parent = query
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR.to_string()));
            let fragment = query
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.to_lowercase())
                .unwrap_or_default();
            (parent, fragment)
        };

        let Ok(read) = std::fs::read_dir(&parent) else {
            return Vec::new();
        };
        let mut dirs: Vec<PathBuf> = read
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .filter(|path| {
                if fragment.is_empty() {
                    return true;
                }
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.to_lowercase().starts_with(&fragment))
            })
            .collect();
        dirs.sort();
        dirs.truncate(12);
        dirs
    }

    fn open_workspace(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.iter().any(|editor| editor.read(cx).is_dirty()) {
            self.notice =
                Some("Save or close unsaved files before opening another folder".to_string());
            cx.notify();
            return;
        }

        let root = root.canonicalize().unwrap_or(root);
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

        let editor = cx.new(|cx| EditorView::new(None, window, cx));
        self.tabs.push(editor.clone());
        self.track_editor(editor, cx);
        self.active_tab = 0;
        self.focus_active_editor(window, cx);
        self.sync_title(window, cx);
        self.save_session(cx);
        cx.notify();
    }

    fn filtered_workspace_roots(&self) -> Vec<PathBuf> {
        let q = self.palette_query.trim().to_ascii_lowercase();
        let Some(tree) = &self.file_tree else {
            return Vec::new();
        };
        tree.roots()
            .iter()
            .filter(|r| q.is_empty() || r.to_string_lossy().to_ascii_lowercase().contains(&q))
            .cloned()
            .collect()
    }

    fn add_workspace_folder(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let root = root.canonicalize().unwrap_or(root);
        if !root.is_dir() {
            self.notice = Some(format!("Folder not found: {}", root.display()));
            cx.notify();
            return;
        }
        if let Some(tree) = &mut self.file_tree {
            match tree.add_root(&root) {
                Ok(true) => {
                    self.start_background_extra_root_load(root.clone(), cx);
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

    pub(super) fn prompt_project_root(
        &mut self,
        action: PendingRootAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_root_action = Some(action);
        self.open_palette(PaletteMode::PickProjectRoot, window, cx);
    }

    fn execute_root_action(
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
                        value: String::new(),
                    },
                    window,
                    cx,
                );
            }
            PendingRootAction::CreateFolder => {
                self.start_explorer_prompt(
                    ExplorerPrompt::NewFolder {
                        parent: root,
                        value: String::new(),
                    },
                    window,
                    cx,
                );
            }
            PendingRootAction::OpenTerminal => {
                self.spawn_terminal_in_dir(Some(&root), window, cx);
            }
        }
    }

    fn filtered_move_dirs(&self) -> Vec<(String, PathBuf)> {
        let Some(tree) = &self.file_tree else {
            return Vec::new();
        };
        let q = self.palette_query.trim().to_ascii_lowercase();
        tree.list_dirs(200)
            .into_iter()
            .filter(|(label, _)| q.is_empty() || label.to_ascii_lowercase().contains(&q))
            .take(12)
            .collect()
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
                        value: String::new(),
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
                            value: String::new(),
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
                    this.start_explorer_prompt(
                        ExplorerPrompt::Rename {
                            target: ren_p.clone(),
                            value: ren_name.clone(),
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
            self.import_theme_from_input(&value, cx);
            self.focus_active_editor(window, cx);
            cx.notify();
            return;
        }
        let Some(tree) = &mut self.file_tree else {
            return;
        };
        let mut changed_paths = Vec::new();
        match prompt {
            ExplorerPrompt::NewFile { parent, value } => match tree.create_file(&parent, &value) {
                Ok(path) => {
                    changed_paths.push(path.clone());
                    self.selected_tree_path = Some(path.clone());
                    self.open_or_focus_file(path, window, cx);
                }
                Err(err) => self.notice = Some(format!("New file failed: {err}")),
            },
            ExplorerPrompt::NewFolder { parent, value } => match tree.create_dir(&parent, &value) {
                Ok(path) => {
                    tree.expand_dir(&path);
                    changed_paths.push(path.clone());
                    self.selected_tree_path = Some(path);
                }
                Err(err) => self.notice = Some(format!("New folder failed: {err}")),
            },
            ExplorerPrompt::Rename { target, value } => match tree.rename(&target, &value) {
                Ok(new_path) => {
                    changed_paths.push(target);
                    changed_paths.push(new_path.clone());
                    self.selected_tree_path = Some(new_path);
                }
                Err(err) => self.notice = Some(format!("Rename failed: {err}")),
            },
            ExplorerPrompt::ImportTheme { .. } => unreachable!(),
        }
        self.clamp_explorer_scroll();
        if !changed_paths.is_empty() {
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

    fn build_context(&self, window: &Window, cx: &Context<Self>) -> ContextMap {
        let mut ctx = ContextMap::new();
        let active = self.tabs.get(self.active_tab);
        let editor_focused = self.input_focus == InputFocus::Editor
            && active.is_some_and(|e| e.read(cx).focus_handle(cx).is_focused(window));
        let has_selection = active.is_some_and(|e| e.read(cx).has_selection());
        let has_multi = active.is_some_and(|e| e.read(cx).has_multiple_selections());
        ctx.set_bool(
            "editorTextFocus",
            editor_focused && !self.palette_open && self.explorer_prompt.is_none(),
        );
        ctx.set_bool("terminalFocus", self.input_focus == InputFocus::Terminal);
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
        self.active_menu = None;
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
            "workbench.action.gotoSymbol" => {
                if let Some(editor) = self.tabs.get(self.active_tab) {
                    let v = editor.read(cx);
                    self.symbol_items = extract_symbols(&v.buffer_text(), v.language());
                } else {
                    self.symbol_items.clear();
                }
                self.open_palette(PaletteMode::GoToSymbol, window, cx);
            }
            "workbench.actions.view.problems" => {
                let mut problems = Vec::new();
                for client in self.lsp_clients.values() {
                    problems.extend(client.all_diagnostics());
                }
                for (path, diags) in &self.eslint_diags {
                    for d in diags {
                        problems.push((path.clone(), d.clone()));
                    }
                }
                problems.sort_by(|a, b| {
                    a.0.cmp(&b.0)
                        .then_with(|| a.1.line.cmp(&b.1.line))
                        .then_with(|| a.1.start_col.cmp(&b.1.start_col))
                });
                self.problem_items = problems;
                self.open_palette(PaletteMode::Problems, window, cx);
            }
            "workbench.action.zoomIn" => {
                self.editor_font_scale = (self.editor_font_scale + 0.1).clamp(0.6, 2.2);
                for editor in self.tabs.clone() {
                    editor.update(cx, |e, cx| e.set_font_scale(self.editor_font_scale, cx));
                }
                self.notice = Some(format!(
                    "Zoom: {}%",
                    (self.editor_font_scale * 100.0).round() as i32
                ));
                cx.notify();
            }
            "workbench.action.zoomOut" => {
                self.editor_font_scale = (self.editor_font_scale - 0.1).clamp(0.6, 2.2);
                for editor in self.tabs.clone() {
                    editor.update(cx, |e, cx| e.set_font_scale(self.editor_font_scale, cx));
                }
                self.notice = Some(format!(
                    "Zoom: {}%",
                    (self.editor_font_scale * 100.0).round() as i32
                ));
                cx.notify();
            }
            "workbench.action.zoomReset" => {
                self.editor_font_scale = 1.0;
                for editor in self.tabs.clone() {
                    editor.update(cx, |e, cx| e.set_font_scale(1.0, cx));
                }
                self.notice = Some("Zoom: 100%".to_string());
                cx.notify();
            }
            "workbench.action.selectKeymap" => {
                self.open_palette(PaletteMode::KeymapPreset, window, cx);
            }
            "workbench.action.openGlobalKeybindingsFile" => {
                if let Some(path) = user_config_path("keybindings.json") {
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
                if self.right_open {
                    self.refresh_git(cx);
                }
                cx.notify();
            }
            "workbench.action.terminal.toggleTerminal" => {
                self.toggle_terminal(window, cx);
            }
            "workbench.action.togglePanel" => {
                self.toggle_terminal(window, cx);
            }
            "workbench.action.terminal.new" => {
                self.spawn_terminal_tab(window, cx);
            }
            "workbench.action.terminal.kill" => {
                self.kill_terminal(self.active_terminal, window, cx);
            }
            "workbench.action.terminal.clear" => {
                if let Some(term) = self.terminals.get_mut(self.active_terminal) {
                    let _ = term.write_input(b"\x0c");
                    cx.notify();
                }
            }
            "git.refresh" => {
                self.rediscover_and_refresh_git(cx);
                cx.notify();
            }
            "git.stageAll" => {
                self.git_stage_all(cx);
            }
            "git.unstageAll" => {
                self.git_unstage_all(cx);
            }
            "git.commit" => {
                self.commit_git(cx);
            }
            "git.init" => {
                self.git_init(cx);
            }
            "workbench.view.explorer" => {
                self.left_panel = LeftPanel::Explorer;
                self.left_open = true;
                cx.notify();
            }
            "workbench.view.search" => {
                self.left_panel = LeftPanel::Search;
                self.left_open = true;
                self.input_focus = InputFocus::GlobalSearch;
                window.focus(&self.focus_handle, cx);
                cx.notify();
            }
            "workbench.view.scm" => {
                self.right_open = true;
                self.refresh_git(cx);
                cx.notify();
            }
            "explorer.newFile" => {
                if self.file_tree.as_ref().is_some_and(|t| t.roots().len() > 1) {
                    self.prompt_project_root(PendingRootAction::CreateFile, window, cx);
                } else if let Some(parent) = self.explorer_target_dir() {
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
                if self.file_tree.as_ref().is_some_and(|t| t.roots().len() > 1) {
                    self.prompt_project_root(PendingRootAction::CreateFolder, window, cx);
                } else if let Some(parent) = self.explorer_target_dir() {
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
                }
                self.refresh_git(cx);
                cx.notify();
            }
            "workbench.action.files.newUntitledFile" => {
                self.open_new_untitled(window, cx);
            }
            "workbench.action.newWindow" => {
                if let Err(err) = spawn_new_window(None) {
                    self.notice = Some(err);
                } else {
                    self.notice = Some("Opened new fastIde window".to_string());
                }
                cx.notify();
            }
            "workbench.action.openFolderNewWindow" => {
                self.open_palette(PaletteMode::OpenFolderNewWindow, window, cx);
                let base = self
                    .workspace_dir()
                    .and_then(|path| path.parent())
                    .map(|path| path.to_path_buf())
                    .or_else(|| std::env::var("HOME").ok().map(PathBuf::from));
                if let Some(base) = base {
                    self.palette_query = format!("{}{}", base.display(), std::path::MAIN_SEPARATOR);
                }
                self.palette_selected = 0;
                cx.notify();
            }
            "workbench.action.removeRootFolder" => {
                let roots_len = self
                    .file_tree
                    .as_ref()
                    .map(|t| t.roots().len())
                    .unwrap_or(0);
                if roots_len <= 1 {
                    self.notice =
                        Some("Cannot remove the only folder in the workspace".to_string());
                    cx.notify();
                } else {
                    self.open_palette(PaletteMode::RemoveFolder, window, cx);
                }
            }
            "workbench.action.files.openFolder" => {
                self.open_palette(PaletteMode::OpenFolder, window, cx);
                let root = self
                    .workspace_dir()
                    .map(|path| path.to_path_buf())
                    .or_else(|| std::env::var("HOME").ok().map(PathBuf::from));
                if let Some(root) = root {
                    self.palette_query = format!("{}{}", root.display(), std::path::MAIN_SEPARATOR);
                }
                self.palette_selected = 0;
                cx.notify();
            }
            "workbench.action.addRootFolder" => {
                self.open_palette(PaletteMode::AddFolder, window, cx);
                let base = self
                    .workspace_dir()
                    .and_then(|path| path.parent())
                    .map(|path| path.to_path_buf())
                    .or_else(|| std::env::var("HOME").ok().map(PathBuf::from));
                if let Some(base) = base {
                    self.palette_query = format!("{}{}", base.display(), std::path::MAIN_SEPARATOR);
                }
                self.palette_selected = 0;
                cx.notify();
            }
            "workbench.action.files.save" => {
                let idx = self.active_tab;
                let has_path = self
                    .tabs
                    .get(idx)
                    .is_some_and(|e| e.read(cx).file_path().is_some());
                if has_path {
                    self.save_editor_tab(idx, window, cx);
                    cx.notify();
                } else if self.tabs.get(idx).is_some() {
                    self.execute_command("workbench.action.files.saveAs", window, cx);
                }
            }
            "workbench.action.files.saveAs" => {
                if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    let current = editor.read(cx).file_path().cloned();
                    self.open_palette(PaletteMode::SaveAs, window, cx);
                    if let Some(path) = current {
                        self.palette_query = path.display().to_string();
                    } else if let Some(root) = self
                        .workspace_dir()
                        .map(Path::to_path_buf)
                        .or_else(|| std::env::var("HOME").ok().map(PathBuf::from))
                    {
                        self.palette_query =
                            format!("{}{}", root.display(), std::path::MAIN_SEPARATOR);
                    }
                    self.palette_selected = 0;
                    cx.notify();
                }
            }
            "workbench.action.openSettingsJson" => {
                if let Some(path) = user_config_path("settings.json") {
                    if !path.exists() {
                        if let Some(parent) = path.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let _ = std::fs::write(&path, Settings::default_template());
                    }
                    self.open_or_focus_file(path, window, cx);
                }
            }
            "eslint.restart" => {
                self.trust_current_workspace();
                self.lsp_clients.remove("eslint");
                self.lsp_attempted.remove("eslint");
                self.lsp_attempted.remove("ts_js");
                self.eslint_diags.clear();
                if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    self.ensure_lsp_for_editor(&editor, cx);
                }
                self.notice = Some("Workspace trusted & ESLint restarted".to_string());
                cx.notify();
            }
            "errorLens.toggle" => {
                self.settings.error_lens_enabled = !self.settings.error_lens_enabled;
                let enabled = self.settings.error_lens_enabled;
                for editor in self.tabs.clone() {
                    editor.update(cx, |e, cx| {
                        e.error_lens_enabled = enabled;
                        cx.notify();
                    });
                }
                if let Some(split) = &self.split_editor {
                    split.update(cx, |e, cx| {
                        e.error_lens_enabled = enabled;
                        cx.notify();
                    });
                }
                self.notice = Some(if enabled {
                    "Error Lens: On".to_string()
                } else {
                    "Error Lens: Off".to_string()
                });
                cx.notify();
            }
            "editor.action.toggleWordWrap" => {
                self.settings.word_wrap = !self.settings.word_wrap;
                let wrap = self.settings.word_wrap;
                for editor in self.tabs.clone() {
                    editor.update(cx, |e, cx| {
                        e.word_wrap = wrap;
                        cx.notify();
                    });
                }
                self.notice = Some(if wrap {
                    "Word Wrap: On".to_string()
                } else {
                    "Word Wrap: Off".to_string()
                });
                cx.notify();
            }
            "workbench.action.editor.changeEOL" => {
                if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    let next = editor.update(cx, |e, cx| e.toggle_line_ending(window, cx));
                    self.notice = Some(format!("Converted line endings to {next}"));
                    self.sync_title(window, cx);
                    cx.notify();
                }
            }
            "workbench.action.files.saveAll" => {
                for idx in 0..self.tabs.len() {
                    if self.tabs[idx].read(cx).file_path().is_some() {
                        self.save_editor_tab(idx, window, cx);
                    }
                }
                self.notice = Some("Saved all open files".to_string());
                cx.notify();
            }
            "workbench.action.closeActiveEditor" => {
                let idx = self.active_tab;
                self.close_tab(idx, window, cx);
            }
            "workbench.action.closeAllEditors" => {
                self.request_close_all_tabs(window, cx);
            }
            "workbench.action.reopenClosedEditor" => {
                if let Some(path) = self.closed_tabs.pop() {
                    self.open_or_focus_file(path, window, cx);
                }
            }
            "workbench.action.splitEditor" => {
                if self.split_editor.is_some() {
                    self.split_editor = None;
                    self.focus_active_editor(window, cx);
                } else {
                    let path = self
                        .tabs
                        .get(self.active_tab)
                        .and_then(|e| e.read(cx).file_path().cloned());
                    let scale = self.editor_font_scale;
                    let split = cx.new(|cx| {
                        let mut e = EditorView::new(path, window, cx);
                        e.font_scale = scale;
                        e
                    });
                    let fh = split.read(cx).focus_handle(cx);
                    self.split_editor = Some(split);
                    self.input_focus = InputFocus::Editor;
                    window.focus(&fh, cx);
                }
                cx.notify();
            }
            "workbench.action.focusFirstEditorGroup" => {
                self.focus_active_editor(window, cx);
                cx.notify();
            }
            "workbench.action.focusSecondEditorGroup" => {
                if let Some(split) = &self.split_editor {
                    let fh = split.read(cx).focus_handle(cx);
                    self.input_focus = InputFocus::Editor;
                    window.focus(&fh, cx);
                    cx.notify();
                }
            }
            "workbench.action.toggleZenMode" => {
                if let Some((left, right, term)) = self.zen_restore.take() {
                    self.left_open = left;
                    self.right_open = right;
                    self.terminal_open = term;
                } else {
                    self.zen_restore = Some((self.left_open, self.right_open, self.terminal_open));
                    self.left_open = false;
                    self.right_open = false;
                    self.terminal_open = false;
                }
                self.focus_active_editor(window, cx);
                cx.notify();
            }
            "copyFilePath" => {
                if let Some(path) = self
                    .tabs
                    .get(self.active_tab)
                    .and_then(|e| e.read(cx).file_path().cloned())
                {
                    let s = path.display().to_string();
                    cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
                    self.notice = Some(format!("Copied: {s}"));
                    cx.notify();
                }
            }
            "copyRelativeFilePath" => {
                if let Some(path) = self
                    .tabs
                    .get(self.active_tab)
                    .and_then(|e| e.read(cx).file_path().cloned())
                {
                    let rel = self
                        .workspace_dir()
                        .and_then(|root| path.strip_prefix(root).ok())
                        .unwrap_or(path.as_path());
                    let s = rel.display().to_string();
                    cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
                    self.notice = Some(format!("Copied: {s}"));
                    cx.notify();
                }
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
            "workbench.action.openEditorAtIndex1" => self.switch_tab(0, window, cx),
            "workbench.action.openEditorAtIndex2" => self.switch_tab(1, window, cx),
            "workbench.action.openEditorAtIndex3" => self.switch_tab(2, window, cx),
            "workbench.action.openEditorAtIndex4" => self.switch_tab(3, window, cx),
            "workbench.action.openEditorAtIndex5" => self.switch_tab(4, window, cx),
            "workbench.action.openEditorAtIndex6" => self.switch_tab(5, window, cx),
            "workbench.action.openEditorAtIndex7" => self.switch_tab(6, window, cx),
            "workbench.action.openEditorAtIndex8" => self.switch_tab(7, window, cx),
            "workbench.action.openEditorAtIndex9" => self.switch_tab(8, window, cx),
            // Phase 8: In-file Find / Replace
            "actions.find" => {
                self.find_open = true;
                self.find_with_replace = false;
                self.input_focus = InputFocus::FindQuery;
                window.focus(&self.focus_handle, cx);
                cx.notify();
            }
            "editor.action.startFindReplaceAction" => {
                self.find_open = true;
                self.find_with_replace = true;
                self.input_focus = InputFocus::FindQuery;
                window.focus(&self.focus_handle, cx);
                cx.notify();
            }
            "editor.action.nextMatchFindAction" => {
                self.with_active_editor(window, cx, |e, w, cx| e.find_step(false, w, cx));
            }
            "editor.action.previousMatchFindAction" => {
                self.with_active_editor(window, cx, |e, w, cx| e.find_step(true, w, cx));
            }
            // Phase 7: LSP Go to Definition & Completion
            "editor.action.revealDefinition" => {
                if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    let (path_opt, lang_id, text, (ln, col)) = {
                        let v = editor.read(cx);
                        (
                            v.file_path().cloned(),
                            v.language().lsp_id(),
                            v.buffer_text(),
                            v.cursor_line_col(),
                        )
                    };
                    let server_key = server_key_for_language(lang_id);
                    if let (Some(path), Some(client)) = (path_opt, self.lsp_clients.get(server_key))
                    {
                        client.did_change(&path, &text);
                        if let Some(loc) = client.definition(&path, ln - 1, col - 1) {
                            self.open_or_focus_file(loc.path, window, cx);
                            self.with_active_editor(window, cx, |e, w, cx| {
                                e.goto_line(loc.line + 1, loc.col + 1, w, cx)
                            });
                        } else {
                            self.notice = Some("No definition found".to_string());
                        }
                    } else {
                        self.notice = Some("No LSP server active for this file".to_string());
                    }
                    cx.notify();
                }
            }
            "editor.action.showHover" => {
                if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    let (path_opt, lang_id, text, (ln, col), diag_msg) = {
                        let v = editor.read(cx);
                        (
                            v.file_path().cloned(),
                            v.language().lsp_id(),
                            v.buffer_text(),
                            v.cursor_line_col(),
                            v.diagnostic_at_cursor().map(|d| d.message.clone()),
                        )
                    };
                    let server_key = server_key_for_language(lang_id);
                    let hover = if let (Some(path), Some(client)) =
                        (path_opt, self.lsp_clients.get(server_key))
                    {
                        client.did_change(&path, &text);
                        client.hover(&path, ln - 1, col - 1)
                    } else {
                        None
                    };
                    if let Some(doc) = hover {
                        editor.update(cx, |e, cx| e.show_hover(doc, cx));
                    } else if let Some(msg) = diag_msg {
                        editor.update(cx, |e, cx| e.show_hover(msg, cx));
                    } else {
                        self.notice = Some("No hover information available".to_string());
                    }
                    cx.notify();
                }
            }
            "editor.action.formatDocument" => {
                if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    let (path_opt, lang_id, text, tab_size, insert_spaces) = {
                        let v = editor.read(cx);
                        (
                            v.file_path().cloned(),
                            v.language().lsp_id(),
                            v.buffer_text(),
                            v.tab_size,
                            v.insert_spaces,
                        )
                    };
                    let server_key = server_key_for_language(lang_id);
                    if let (Some(path), Some(client)) = (path_opt, self.lsp_clients.get(server_key))
                    {
                        client.did_change(&path, &text);
                        let edits = client.format_document(&path, tab_size, insert_spaces);
                        if editor.update(cx, |e, cx| e.apply_lsp_edits(&edits, window, cx)) {
                            self.notice = Some("Formatted document".to_string());
                        } else {
                            self.notice = Some("Document already formatted".to_string());
                        }
                    } else {
                        self.notice = Some("No LSP formatter active for this file".to_string());
                    }
                    cx.notify();
                }
            }
            "editor.action.goToReferences" => {
                if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    let (path_opt, lang_id, text, (ln, col)) = {
                        let v = editor.read(cx);
                        (
                            v.file_path().cloned(),
                            v.language().lsp_id(),
                            v.buffer_text(),
                            v.cursor_line_col(),
                        )
                    };
                    let server_key = server_key_for_language(lang_id);
                    if let (Some(path), Some(client)) = (path_opt, self.lsp_clients.get(server_key))
                    {
                        client.did_change(&path, &text);
                        let refs = client.references(&path, ln - 1, col - 1);
                        if !refs.is_empty() {
                            self.reference_items = refs;
                            self.open_palette(PaletteMode::References, window, cx);
                        } else {
                            self.notice = Some("No references found".to_string());
                        }
                    } else {
                        self.notice = Some("No LSP server active for this file".to_string());
                    }
                    cx.notify();
                }
            }
            "workbench.action.selectTheme" => {
                self.open_palette(PaletteMode::ThemePicker, window, cx);
            }
            "workbench.action.importVsixTheme" => {
                self.left_open = true;
                self.left_panel = LeftPanel::Explorer;
                self.explorer_prompt = Some(ExplorerPrompt::ImportTheme {
                    value: String::new(),
                });
                cx.notify();
            }
            "workbench.action.reloadThemes" => {
                self.custom_themes = load_custom_themes();
                self.notice = Some(format!(
                    "Loaded {} custom theme(s)",
                    self.custom_themes.len()
                ));
                cx.notify();
            }
            "workbench.action.selectLayout" => {
                self.open_palette(PaletteMode::LayoutPicker, window, cx);
            }
            "workbench.action.customizeLayout" => {
                self.active_menu = None;
                self.palette_open = false;
                self.git_repo_context_menu = None;
                self.layout_modal_open = true;
                window.focus(&self.focus_handle, cx);
                cx.notify();
            }
            "git.checkout" => {
                if let Some(state) = self.git_repos.get(self.active_git_repo) {
                    self.branch_items = state.repo.branches();
                    self.open_palette(PaletteMode::GitBranch, window, cx);
                } else {
                    self.notice = Some("No Git repository open".to_string());
                    cx.notify();
                }
            }
            "git.createBranch" => {
                if self.git_repos.get(self.active_git_repo).is_some() {
                    self.open_palette(PaletteMode::GitCreateBranch, window, cx);
                } else {
                    self.notice = Some("No Git repository open".to_string());
                    cx.notify();
                }
            }
            "git.fileHistory" => {
                let path_opt = self
                    .tabs
                    .get(self.active_tab)
                    .and_then(|e| e.read(cx).file_path().cloned());
                let Some(path) = path_opt else {
                    self.notice = Some("Open a file first to view its Git history".to_string());
                    cx.notify();
                    return;
                };
                let Some(repo_idx) = self.git_repo_index_for_path(&path) else {
                    self.notice = Some("Active file is not inside a Git repository".to_string());
                    cx.notify();
                    return;
                };
                let repo = self.git_repos[repo_idx].repo.clone();
                let gen = self.workspace_gen;
                cx.spawn(async move |this, cx| {
                    let history = cx
                        .background_executor()
                        .spawn(async move { repo.file_history(&path, 50) })
                        .await;
                    let _ = this.update(cx, |wb, cx| {
                        if wb.workspace_gen != gen {
                            return;
                        }
                        if history.is_empty() {
                            wb.notice =
                                Some("No Git commit history found for this file".to_string());
                        } else {
                            wb.history_items = history;
                            wb.palette_open = true;
                            wb.palette_mode = PaletteMode::FileHistory;
                            wb.palette_query.clear();
                            wb.palette_selected = 0;
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            "git.fetch" | "git.pull" | "git.push" | "git.stash" | "git.stashPop" => {
                self.run_git_remote_op(cmd_id, cx);
            }
            "editor.action.rename" => {
                if let Some(editor) = self.tabs.get(self.active_tab) {
                    let (_, current) = editor.read(cx).word_prefix_at_cursor();
                    self.open_palette(PaletteMode::RenameSymbol, window, cx);
                    self.palette_query = current;
                    cx.notify();
                }
            }
            "editor.action.triggerSuggest" => {
                if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    let (path_opt, lang_id, text, (ln, col), local_items) = {
                        let v = editor.read(cx);
                        let (_, prefix) = v.word_prefix_at_cursor();
                        let local = v.local_completions(&prefix);
                        (
                            v.file_path().cloned(),
                            v.language().lsp_id(),
                            v.buffer_text(),
                            v.cursor_line_col(),
                            local,
                        )
                    };
                    let server_key = server_key_for_language(lang_id);
                    let mut items = Vec::new();
                    let mut seen = std::collections::HashSet::new();
                    if let (Some(path), Some(client)) = (path_opt, self.lsp_clients.get(server_key))
                    {
                        client.did_change(&path, &text);
                        for item in client.completion(&path, ln - 1, col - 1) {
                            if seen.insert(item.label.clone()) {
                                items.push(item);
                            }
                        }
                    }
                    for item in local_items {
                        if seen.insert(item.label.clone()) {
                            items.push(item);
                        }
                    }
                    if !items.is_empty() {
                        editor.update(cx, |e, cx| e.show_inline_completions(items, cx));
                    } else {
                        self.notice = Some("No completions available".to_string());
                        cx.notify();
                    }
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
            "editor.action.addCommentLine" => {
                self.with_active_editor(window, cx, |e, w, cx| e.set_line_comment(true, w, cx))
            }
            "editor.action.removeCommentLine" => {
                self.with_active_editor(window, cx, |e, w, cx| e.set_line_comment(false, w, cx))
            }
            "editor.action.blockComment" => {
                self.with_active_editor(window, cx, |e, w, cx| e.toggle_block_comment(w, cx))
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
            "editor.action.joinLines" => {
                self.with_active_editor(window, cx, |e, w, cx| e.join_lines(w, cx))
            }
            "editor.action.sortLinesAscending" => {
                self.with_active_editor(window, cx, |e, w, cx| e.sort_lines(false, w, cx))
            }
            "editor.action.sortLinesDescending" => {
                self.with_active_editor(window, cx, |e, w, cx| e.sort_lines(true, w, cx))
            }
            "editor.action.trimTrailingWhitespace" => {
                self.with_active_editor(window, cx, |e, w, cx| e.trim_trailing_whitespace(w, cx))
            }
            "editor.action.transformToUppercase" => {
                self.with_active_editor(window, cx, |e, w, cx| e.transform_case(true, w, cx))
            }
            "editor.action.transformToLowercase" => {
                self.with_active_editor(window, cx, |e, w, cx| e.transform_case(false, w, cx))
            }
            "editor.action.duplicateSelection" => {
                self.with_active_editor(window, cx, |e, w, cx| e.duplicate_selection(w, cx))
            }
            "expandLineSelection" => {
                self.with_active_editor(window, cx, |e, w, cx| e.expand_line_selection(w, cx))
            }
            "editor.action.addSelectionToNextFindMatch" => {
                self.with_active_editor(window, cx, |e, w, cx| e.add_next_match(w, cx))
            }
            "editor.action.selectHighlights" | "editor.action.changeAll" => {
                self.with_active_editor(window, cx, |e, w, cx| e.select_all_occurrences(w, cx))
            }
            "editor.action.insertCursorAbove" => {
                self.with_active_editor(window, cx, |e, w, cx| e.add_cursor_above(w, cx))
            }
            "editor.action.insertCursorBelow" => {
                self.with_active_editor(window, cx, |e, w, cx| e.add_cursor_below(w, cx))
            }
            "editor.action.insertCursorAtEndOfEachLineSelected" => {
                self.with_active_editor(window, cx, |e, w, cx| e.add_cursors_to_line_ends(w, cx))
            }
            "editor.action.jumpToBracket" => {
                self.with_active_editor(window, cx, |e, w, cx| e.jump_to_matching_bracket(w, cx))
            }
            "scrollLineUp" => {
                self.with_active_editor(window, cx, |e, _w, cx| e.scroll_lines(-1, cx))
            }
            "scrollLineDown" => {
                self.with_active_editor(window, cx, |e, _w, cx| e.scroll_lines(1, cx))
            }
            "removeSecondaryCursors" => {
                self.with_active_editor(window, cx, |e, w, cx| e.collapse_cursors(w, cx))
            }
            "workbench.action.checkForUpdates" => {
                self.check_for_updates(true, cx);
            }
            "workbench.action.installUpdate" => {
                self.trigger_update(window, cx);
            }
            other => {
                self.notice = Some(format!("Command: {other}"));
                cx.notify();
            }
        }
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
                self.find_open = false;
                if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    editor.update(cx, |e, cx| e.clear_find(cx));
                }
                self.focus_active_editor(window, cx);
                cx.notify();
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
                    if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                        editor.update(cx, |e, cx| {
                            e.update_find(&q, cx);
                        });
                    }
                }
                cx.notify();
            }
            TextInputOutcome::Handled => {
                cx.notify();
            }
            TextInputOutcome::Tab | TextInputOutcome::Ignored => {}
        }
    }

    fn handle_simple_text_input(target: &mut String, event: &KeyDownEvent) -> Option<&'static str> {
        match event.keystroke.key.as_str() {
            "escape" => Some("escape"),
            "enter" => Some("enter"),
            "backspace" => {
                target.pop();
                Some("changed")
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                {
                    if let Some(ch) = &event.keystroke.key_char {
                        if !ch.chars().all(char::is_control) {
                            target.push_str(ch);
                            return Some("changed");
                        }
                    }
                }
                None
            }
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
        match Self::handle_simple_text_input(prompt_value_mut(p), event) {
            Some("escape") => {
                self.explorer_prompt = None;
                self.focus_active_editor(window, cx);
                cx.notify();
            }
            Some("enter") => self.confirm_explorer_prompt(window, cx),
            Some("changed") => cx.notify(),
            _ => {}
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
            "escape" => self.close_palette(window, cx),
            "up" => {
                self.palette_selected = self.palette_selected.saturating_sub(1);
                self.preview_selected_theme(cx);
                cx.notify();
            }
            "down" => {
                let count = self.palette_item_count();
                if count > 0 {
                    self.palette_selected = (self.palette_selected + 1).min(count - 1);
                }
                self.preview_selected_theme(cx);
                cx.notify();
            }
            "tab"
                if matches!(
                    self.palette_mode,
                    PaletteMode::OpenFolder
                        | PaletteMode::OpenFolderNewWindow
                        | PaletteMode::AddFolder
                        | PaletteMode::SaveAs
                ) =>
            {
                let matches = self.open_folder_matches();
                if let Some(chosen) = matches.get(self.palette_selected) {
                    self.palette_query =
                        format!("{}{}", chosen.display(), std::path::MAIN_SEPARATOR);
                    self.palette_selected = 0;
                    cx.notify();
                }
            }
            "enter" => self.confirm_palette_selection(window, cx),
            _ => {
                if Self::handle_simple_text_input(&mut self.palette_query, event) == Some("changed")
                {
                    self.palette_selected = 0;
                    self.preview_selected_theme(cx);
                    cx.notify();
                }
            }
        }
    }

    fn filtered_completions(&self) -> Vec<&CompletionItem> {
        let q = self.palette_query.trim().to_ascii_lowercase();
        let mut matches: Vec<&CompletionItem> = if q.is_empty() {
            self.completion_items.iter().collect()
        } else {
            self.completion_items
                .iter()
                .filter(|c| c.label.to_ascii_lowercase().contains(&q))
                .collect()
        };
        if !q.is_empty() {
            matches.sort_by(|a, b| {
                let a_starts = a.label.to_ascii_lowercase().starts_with(&q);
                let b_starts = b.label.to_ascii_lowercase().starts_with(&q);
                b_starts.cmp(&a_starts)
            });
        }
        matches.truncate(12);
        matches
    }

    fn filtered_symbols(&self) -> Vec<&DocumentSymbol> {
        let q = self.palette_query.trim().to_ascii_lowercase();
        self.symbol_items
            .iter()
            .filter(|s| q.is_empty() || s.name.to_ascii_lowercase().contains(&q))
            .take(12)
            .collect()
    }

    fn filtered_problems(&self) -> Vec<&(PathBuf, Diagnostic)> {
        let q = self.palette_query.trim().to_ascii_lowercase();
        self.problem_items
            .iter()
            .filter(|(p, d)| {
                q.is_empty()
                    || d.message.to_ascii_lowercase().contains(&q)
                    || p.to_string_lossy().to_ascii_lowercase().contains(&q)
            })
            .take(12)
            .collect()
    }

    fn palette_item_count(&self) -> usize {
        match self.palette_mode {
            PaletteMode::Commands => self.commands.search(&self.palette_query).len().min(12),
            PaletteMode::QuickOpen => self
                .file_tree
                .as_ref()
                .map(|t| t.search_files(&self.palette_query, 12).len())
                .unwrap_or(0),
            PaletteMode::GoToLine | PaletteMode::RenameSymbol => 0,
            PaletteMode::GoToSymbol => self.filtered_symbols().len(),
            PaletteMode::Problems => self.filtered_problems().len(),
            PaletteMode::OpenFolder
            | PaletteMode::OpenFolderNewWindow
            | PaletteMode::AddFolder
            | PaletteMode::SaveAs => self.open_folder_matches().len(),
            PaletteMode::RemoveFolder => self.filtered_workspace_roots().len(),
            PaletteMode::PickProjectRoot => self.filtered_workspace_roots().len(),
            PaletteMode::MoveToFolder => self.filtered_move_dirs().len(),
            PaletteMode::References => self.reference_items.len().min(12),
            PaletteMode::ThemePicker => self.filtered_themes().len(),
            PaletteMode::LayoutPicker => LayoutPreset::SELECTABLE.len() + 1,
            PaletteMode::GitBranch => self.filtered_branches().len(),
            PaletteMode::GitCreateBranch => 0,
            PaletteMode::FileHistory => self.filtered_history().len(),
            PaletteMode::KeymapPreset => 2,
            PaletteMode::Completion => self.filtered_completions().len(),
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
            PaletteMode::GoToSymbol => {
                let target_line = self
                    .filtered_symbols()
                    .get(self.palette_selected)
                    .map(|s| s.line);
                self.close_palette(window, cx);
                if let Some(line) = target_line {
                    self.with_active_editor(window, cx, |e, w, cx| e.goto_line(line, 1, w, cx));
                }
            }
            PaletteMode::RenameSymbol => {
                let new_name = self.palette_query.trim().to_string();
                self.close_palette(window, cx);
                if !new_name.is_empty() {
                    let mut lsp_files = 0usize;
                    if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                        let (path_opt, lang_id, text, (ln, col)) = {
                            let v = editor.read(cx);
                            (
                                v.file_path().cloned(),
                                v.language().lsp_id(),
                                v.buffer_text(),
                                v.cursor_line_col(),
                            )
                        };
                        let server_key = server_key_for_language(lang_id);
                        if let (Some(path), Some(client)) =
                            (path_opt, self.lsp_clients.get(server_key))
                        {
                            client.did_change(&path, &text);
                            let workspace_edits =
                                client.rename_symbol(&path, ln - 1, col - 1, &new_name);
                            for (target_path, edits) in workspace_edits {
                                if let Some(open_tab) = self
                                    .tabs
                                    .iter()
                                    .find(|e| e.read(cx).file_path() == Some(&target_path))
                                    .cloned()
                                {
                                    if open_tab
                                        .update(cx, |e, cx| e.apply_lsp_edits(&edits, window, cx))
                                    {
                                        lsp_files += 1;
                                    }
                                } else if let Ok(raw) = std::fs::read_to_string(&target_path) {
                                    let updated = lsp_client::apply_text_edits(&raw, &edits);
                                    if updated != raw
                                        && std::fs::write(&target_path, updated.as_bytes()).is_ok()
                                    {
                                        lsp_files += 1;
                                    }
                                }
                            }
                        }
                    }
                    if lsp_files > 0 {
                        self.notice = Some(format!(
                            "Renamed symbol to '{new_name}' across {lsp_files} file(s)"
                        ));
                    } else {
                        let mut count = 0;
                        self.with_active_editor(window, cx, |e, w, cx| {
                            count = e.rename_symbol_in_buffer(&new_name, w, cx);
                        });
                        self.notice =
                            Some(format!("Renamed {count} occurrence(s) to '{new_name}'"));
                    }
                    cx.notify();
                }
            }
            PaletteMode::Problems => {
                let chosen = self
                    .filtered_problems()
                    .get(self.palette_selected)
                    .map(|(p, d)| (p.clone(), d.line + 1, d.start_col + 1));
                self.close_palette(window, cx);
                if let Some((path, line, col)) = chosen {
                    self.open_or_focus_file(path, window, cx);
                    self.with_active_editor(window, cx, |e, w, cx| e.goto_line(line, col, w, cx));
                }
            }
            PaletteMode::OpenFolder | PaletteMode::OpenFolderNewWindow | PaletteMode::AddFolder => {
                let is_add = self.palette_mode == PaletteMode::AddFolder;
                let is_new_win = self.palette_mode == PaletteMode::OpenFolderNewWindow;
                let expanded = expand_folder_query(&self.palette_query);
                let target = if expanded.is_dir() {
                    Some(expanded)
                } else {
                    self.open_folder_matches()
                        .get(self.palette_selected)
                        .cloned()
                };
                let typed = self.palette_query.trim().to_string();
                self.close_palette(window, cx);
                match target {
                    Some(dir) if is_new_win => {
                        if let Err(err) = spawn_new_window(Some(&dir)) {
                            self.notice = Some(err);
                        } else {
                            self.notice = Some(format!("Opened {} in new window", dir.display()));
                        }
                        cx.notify();
                    }
                    Some(dir) if is_add => self.add_workspace_folder(dir, window, cx),
                    Some(dir) => self.open_workspace(dir, window, cx),
                    None => {
                        self.notice = Some(format!("Folder not found: {typed}"));
                        cx.notify();
                    }
                }
            }
            PaletteMode::RemoveFolder => {
                let chosen = self
                    .filtered_workspace_roots()
                    .get(self.palette_selected)
                    .cloned();
                self.close_palette(window, cx);
                if let Some(root) = chosen {
                    self.remove_workspace_folder(&root, window, cx);
                }
            }
            PaletteMode::PickProjectRoot => {
                let chosen = self
                    .filtered_workspace_roots()
                    .get(self.palette_selected)
                    .cloned();
                let action = self.pending_root_action.take();
                self.close_palette(window, cx);
                if let (Some(root), Some(action)) = (chosen, action) {
                    self.execute_root_action(action, root, window, cx);
                }
            }
            PaletteMode::MoveToFolder => {
                let chosen = self
                    .filtered_move_dirs()
                    .get(self.palette_selected)
                    .map(|(_, p)| p.clone());
                let src = self.move_source_path.take();
                self.close_palette(window, cx);
                if let (Some(src), Some(dest_dir)) = (src, chosen) {
                    self.move_explorer_entry(&src, &dest_dir, window, cx);
                }
            }
            PaletteMode::SaveAs => {
                let target = expand_folder_query(&self.palette_query);
                let typed = self.palette_query.trim().to_string();
                self.close_palette(window, cx);
                if typed.is_empty() || target.is_dir() {
                    self.notice = Some("Enter a file path (not a directory) to save".to_string());
                    cx.notify();
                } else if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    let ok = editor.update(cx, |e, cx| e.save_file_as(target.clone(), window, cx));
                    if ok {
                        if let Some(tree) = &mut self.file_tree {
                            tree.refresh();
                            self.clamp_explorer_scroll();
                        }
                        self.refresh_active_editor_decorations(cx);
                        self.sync_title(window, cx);
                        self.save_session(cx);
                        self.notice = Some(format!("Saved as {}", target.display()));
                    }
                    cx.notify();
                }
            }
            PaletteMode::References => {
                let chosen = self.reference_items.get(self.palette_selected).cloned();
                self.close_palette(window, cx);
                if let Some(loc) = chosen {
                    self.open_or_focus_file(loc.path, window, cx);
                    self.with_active_editor(window, cx, |e, w, cx| {
                        e.goto_line(loc.line + 1, loc.col + 1, w, cx)
                    });
                }
            }
            PaletteMode::ThemePicker => {
                let chosen = self.filtered_themes().get(self.palette_selected).cloned();
                self.theme_before_preview = None;
                self.close_palette(window, cx);
                if let Some(theme) = chosen {
                    self.commit_theme(theme, cx);
                }
            }
            PaletteMode::LayoutPicker => {
                let idx = self.palette_selected;
                if let Some(&preset) = LayoutPreset::SELECTABLE.get(idx) {
                    self.layout_before_preview = None;
                    self.close_palette(window, cx);
                    self.apply_layout_preset(preset, cx);
                } else {
                    self.close_palette(window, cx);
                    self.layout_modal_open = true;
                    cx.notify();
                }
            }
            PaletteMode::GitBranch => {
                let chosen = self
                    .filtered_branches()
                    .get(self.palette_selected)
                    .map(|b| (*b).clone());
                self.close_palette(window, cx);
                if let (Some(branch), Some(state)) =
                    (chosen, self.git_repos.get(self.active_git_repo))
                {
                    let res = state.repo.checkout_branch(&branch);
                    let repo_idx = self.active_git_repo;
                    match res {
                        Ok(msg) => {
                            self.notice = Some(msg);
                            self.refresh_git_repo(repo_idx, cx);
                        }
                        Err(err) => self.notice = Some(format!("Checkout failed: {err}")),
                    }
                    cx.notify();
                }
            }
            PaletteMode::GitCreateBranch => {
                let name = self.palette_query.trim().to_string();
                self.close_palette(window, cx);
                if let Some(state) = self.git_repos.get(self.active_git_repo) {
                    let res = state.repo.create_branch(&name);
                    let repo_idx = self.active_git_repo;
                    match res {
                        Ok(msg) => {
                            self.notice = Some(msg);
                            self.refresh_git_repo(repo_idx, cx);
                        }
                        Err(err) => self.notice = Some(format!("Create branch failed: {err}")),
                    }
                    cx.notify();
                }
            }
            PaletteMode::FileHistory => {
                let entry = self.filtered_history().get(self.palette_selected).cloned();
                self.close_palette(window, cx);
                if let Some(entry) = entry {
                    self.open_commit_diff_from_history(&entry, cx);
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
            PaletteMode::Completion => {
                let chosen = self
                    .filtered_completions()
                    .get(self.palette_selected)
                    .map(|c| c.label.clone());
                self.close_palette(window, cx);
                if let Some(label) = chosen {
                    self.with_active_editor(window, cx, |e, w, cx| {
                        e.accept_completion(&label, w, cx);
                    });
                }
            }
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

        if self.diff_open && event.keystroke.key == "escape" {
            self.close_git_diff();
            self.focus_active_editor(window, cx);
            cx.notify();
            cx.stop_propagation();
            return;
        }

        if event.keystroke.key == "escape" {
            if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                if editor.update(cx, |e, cx| e.dismiss_inline_completions(cx)) {
                    cx.stop_propagation();
                    return;
                }
            }
        }

        // Terminal focus: only global terminal/palette shortcuts bypass the PTY so TUIs
        // (herdr, tmux, vim, lazygit) receive Ctrl+B, Ctrl+P, F1..F12, Alt+keys, etc.
        if self.input_focus == InputFocus::Terminal && self.terminal_open {
            let mods = event.keystroke.modifiers;
            let key_lc = event.keystroke.key.to_ascii_lowercase();
            let is_toggle_term = (mods.control
                && !mods.alt
                && matches!(key_lc.as_str(), "`" | ":"))
                || (mods.control
                    && mods.shift
                    && !mods.alt
                    && matches!(key_lc.as_str(), ":" | ";" | "."))
                || (mods.control && !mods.alt && event.keystroke.key_char.as_deref() == Some(":"));
            let is_skip_shell =
                is_toggle_term || (mods.control && mods.shift && !mods.alt && key_lc == "p");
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
        if self.input_focus == InputFocus::GlobalSearch {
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
        if self.input_focus == InputFocus::GlobalReplace {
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

        // Global keymap resolver (VSCode preset + user JSONC overrides + chords + `when`)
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
        self.explorer_scroll_row = (self.explorer_scroll_row as isize + delta_rows).max(0) as usize;
        self.clamp_explorer_scroll();
        cx.notify();
    }

    pub(super) fn effective_terminal_height(&self, window: &Window) -> f32 {
        clamp_terminal_height(
            self.terminal_height,
            f32::from(window.viewport_size().height),
            self.layout.status_bar,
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

    fn render_menu_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let workspace = self
            .file_tree
            .as_ref()
            .map(|tree| tree.root_name().to_string())
            .unwrap_or_else(|| "fastIde".to_string());

        let mut bar = div()
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .w_full()
            .h(px(MENU_BAR_HEIGHT))
            .flex()
            .items_center()
            .bg(hsla(t.activity_bar_bg))
            .text_size(px(12.0))
            .text_color(hsla(t.sidebar_fg))
            .border_b_1()
            .border_color(hsla(t.panel_border))
            .child(
                div()
                    .pl(px(8.0))
                    .pr(px(4.0))
                    .flex()
                    .items_center()
                    .child(img(Arc::clone(&self.app_logo)).w(px(18.0)).h(px(18.0))),
            );

        for id in MenuId::ALL {
            let active = self.active_menu == Some(id);
            let mut button = div()
                .id((id.label(), usize::MAX))
                .relative()
                .h_full()
                .px(px(10.0))
                .flex()
                .items_center()
                .cursor(CursorStyle::PointingHand)
                .bg(if active {
                    hsla(t.palette_selected_bg)
                } else {
                    hsla(t.activity_bar_bg)
                })
                .text_color(if active {
                    hsla(t.tab_active_fg)
                } else {
                    hsla(t.sidebar_fg)
                })
                .hover(|s| s.bg(hsla(t.palette_selected_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        this.active_menu = if this.active_menu == Some(id) {
                            None
                        } else {
                            Some(id)
                        };
                        cx.notify();
                    }),
                )
                .child(id.label());

            if active {
                button = button.child(self.render_menu_dropdown(id, cx));
            }
            bar = bar.child(button);
        }

        // Workspace name, centered in the remaining title-bar space like VS Code.
        let mut bar = bar.child(
            div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .text_size(px(12.0))
                .text_color(hsla(t.muted_fg))
                .child(workspace),
        );

        match &self.update_status {
            UpdateStatus::Available(info) => {
                let label = info.button_label();
                bar = bar.child(
                    div()
                        .id("menu-bar-update-btn")
                        .mr(px(8.0))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(3.0))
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
                        .rounded(px(3.0))
                        .text_size(px(11.0))
                        .text_color(hsla(t.muted_fg))
                        .child("Updating..."),
                );
            }
            _ => {}
        }

        bar
    }

    fn render_menu_dropdown(&self, id: MenuId, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let mut list = div()
            .absolute()
            .top(px(MENU_BAR_HEIGHT))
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
                                s.bg(hsla(t.palette_selected_bg))
                                    .text_color(hsla(t.tab_active_fg))
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    cx.stop_propagation();
                                    this.active_menu = None;
                                    this.execute_command(command, w, cx);
                                }),
                            )
                            .child(*label)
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
                icons::FILES,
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
                icons::SEARCH,
                search_active,
                cx.listener(|this, _e, w, cx| {
                    if this.left_open && this.left_panel == LeftPanel::Search {
                        this.left_open = false;
                    } else {
                        this.left_panel = LeftPanel::Search;
                        this.left_open = true;
                        this.input_focus = InputFocus::GlobalSearch;
                        w.focus(&this.focus_handle, cx);
                    }
                    cx.notify();
                }),
            ))
            .child(self.activity_button(
                "ab-scm",
                icons::SOURCE_CONTROL,
                scm_active,
                cx.listener(|this, _e, _w, cx| {
                    this.right_open = !this.right_open;
                    if this.right_open {
                        this.refresh_git(cx);
                    }
                    cx.notify();
                }),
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
        let t = &self.theme;
        div()
            .id(id)
            .w_full()
            .h(px(48.0))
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
            .text_color(if active {
                hsla(t.activity_bar_fg)
            } else {
                hsla(t.activity_bar_inactive_fg)
            })
            .hover(|s| s.text_color(hsla(t.activity_bar_fg)))
            .on_mouse_down(MouseButton::Left, on_click)
            .child(icons::icon(glyph, 24.0))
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
                        ExplorerPrompt::ImportTheme { value } => {
                            ("Theme (.vsix/.json):", value.as_str())
                        }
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
                        let remove_path = row.path.clone();
                        let is_dir = row.is_dir;
                        let is_root = row.is_root;
                        let badge = row.icon.badge;
                        let badge_color = rgb(row.icon.color);
                        let name = row.name.clone();

                        let mut row_el = div()
                            .id(("tree-row", self.explorer_scroll_row + idx))
                            .h(px(if is_root { 25.0 } else { 22.0 }))
                            .pl(px(indent))
                            .pr(px(8.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .cursor(CursorStyle::PointingHand)
                            .bg(if is_selected {
                                hsla(t.current_line_bg)
                            } else if is_root {
                                hsla(t.tabs_bg)
                            } else {
                                hsla(t.sidebar_bg)
                            })
                            .text_size(px(if is_root { 12.0 } else { 13.0 }))
                            .text_color(if is_root {
                                hsla(t.tab_active_fg)
                            } else {
                                hsla(t.sidebar_fg)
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
                                    .text_color(badge_color)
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
                                        .text_color(hsla(t.muted_fg))
                                        .hover(|s| s.text_color(hsla(t.tab_active_fg)))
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
                                        hsla(t.palette_selected_bg)
                                    } else {
                                        hsla(t.palette_input_bg)
                                    })
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.editor_fg))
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
                                    .bg(rgb(0x0e639c))
                                    .text_size(px(11.0))
                                    .text_color(rgb(0xffffff))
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
                        .text_color(hsla(t.muted_fg))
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
                            .child(icons::icon(icons::CLOSE, 12.0)),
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
                bar = bar.child(
                    div()
                        .id("tab-diff")
                        .h_full()
                        .px(px(12.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .cursor(CursorStyle::PointingHand)
                        .bg(hsla(t.tab_active_bg))
                        .text_color(hsla(t.tab_active_fg))
                        .border_t_2()
                        .border_color(hsla(t.tab_active_top_border))
                        .border_r_1()
                        .text_size(px(13.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, _w, cx| {
                                this.diff_open = true;
                                cx.notify();
                            }),
                        )
                        .child(title)
                        .child(
                            div()
                                .id("tab-diff-close")
                                .px(px(3.0))
                                .text_size(px(12.0))
                                .text_color(hsla(t.muted_fg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _e, _w, cx| {
                                        cx.stop_propagation();
                                        this.close_git_diff();
                                        cx.notify();
                                    }),
                                )
                                .child(icons::icon(icons::CLOSE, 12.0)),
                        ),
                );
            }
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

    fn render_find_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let match_count = self
            .tabs
            .get(self.active_tab)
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
                        hsla(t.palette_selected_bg)
                    } else {
                        hsla(t.palette_input_bg)
                    })
                    .text_color(hsla(t.editor_fg))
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
                        hsla(t.palette_selected_bg)
                    } else {
                        hsla(t.palette_input_bg)
                    })
                    .text_color(hsla(t.editor_fg))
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
                        hsla(t.palette_selected_bg)
                    } else {
                        hsla(t.palette_input_bg)
                    })
                    .text_color(hsla(t.editor_fg))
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
                        this.find_open = false;
                        if let Some(editor) = this.tabs.get(this.active_tab).cloned() {
                            editor.update(cx, |e, cx| e.clear_find(cx));
                        }
                        this.focus_active_editor(w, cx);
                        cx.notify();
                    }),
                )
                .child("×"),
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

        let left_text = if left_extra.is_empty() {
            format!(
                "⎇ {branch}   ✖ {errors}  ⚠ {warnings}   [{}]",
                self.keymap.preset().name()
            )
        } else {
            format!(
                "⎇ {branch}   ✖ {errors}  ⚠ {warnings}   [{}]   {left_extra}",
                self.keymap.preset().name()
            )
        };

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
        if !pos_label.is_empty() {
            right_bar = right_bar.child(
                div()
                    .id("status-pos")
                    .cursor(CursorStyle::PointingHand)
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
            .child(
                div()
                    .id("status-left")
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            this.execute_command("workbench.actions.view.problems", w, cx);
                        }),
                    )
                    .child(left_text),
            )
            .child(right_bar)
    }

    fn render_command_palette(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let (prefix, placeholder) = match self.palette_mode {
            PaletteMode::Commands => ("> ", "> Type a command (Up/Down, Enter, Esc)..."),
            PaletteMode::QuickOpen => ("", "Search files by name (Ctrl+P)..."),
            PaletteMode::GoToLine => (":", ":line or :line:col (Enter to jump)..."),
            PaletteMode::GoToSymbol => ("@ ", "@ Filter symbols in file (Ctrl+Shift+O)..."),
            PaletteMode::RenameSymbol => ("Rename → ", "Type new symbol name (Enter to rename)..."),
            PaletteMode::Problems => ("", "Filter problems / diagnostics (Ctrl+Shift+M)..."),
            PaletteMode::OpenFolder => (
                "",
                "Open folder: type path (Tab to complete, Enter to open, Esc to cancel)",
            ),
            PaletteMode::OpenFolderNewWindow => (
                "New Window → ",
                "Type folder path to open in new window (Tab to autocomplete)...",
            ),
            PaletteMode::AddFolder => (
                "",
                "Add folder to workspace: type path (Tab to complete, Enter to add, Esc to cancel)",
            ),
            PaletteMode::RemoveFolder => (
                "Remove Folder → ",
                "Select workspace folder to remove (Enter to remove)...",
            ),
            PaletteMode::PickProjectRoot => (
                "Project → ",
                match self.pending_root_action {
                    Some(PendingRootAction::CreateFile) => {
                        "Select project in which to create the new file..."
                    }
                    Some(PendingRootAction::CreateFolder) => {
                        "Select project in which to create the new folder..."
                    }
                    Some(PendingRootAction::OpenTerminal) | None => {
                        "Select project in which to open the terminal..."
                    }
                },
            ),
            PaletteMode::MoveToFolder => {
                ("Move To → ", "Filter destination folder (Enter to move)...")
            }
            PaletteMode::SaveAs => (
                "Save As → ",
                "Type destination file path (Tab to complete folder, Enter to save)...",
            ),
            PaletteMode::References => ("Refs → ", "Select a reference (Enter to jump)..."),
            PaletteMode::ThemePicker => ("Theme → ", "Filter color themes (Enter to apply)..."),
            PaletteMode::LayoutPicker => ("Layout → ", "Select a layout preset or Customize..."),
            PaletteMode::GitBranch => ("Branch → ", "Filter branches (Enter to checkout)..."),
            PaletteMode::GitCreateBranch => (
                "New Branch → ",
                "Type new branch name (Enter to create & switch)...",
            ),
            PaletteMode::FileHistory => (
                "History → ",
                "Filter file commits (commit, author, message)...",
            ),
            PaletteMode::KeymapPreset => ("", "Select Keybinding Map (Enter to apply)..."),
            PaletteMode::Completion => ("", "LSP Completions (Enter to insert)..."),
        };
        let query_display = if self.palette_query.is_empty() {
            placeholder.to_string()
        } else {
            format!("{prefix}{}", self.palette_query)
        };

        let mut list = div()
            .id("palette-list")
            .flex()
            .flex_col()
            .max_h(px(380.0))
            .overflow_y_scroll();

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
            PaletteMode::RenameSymbol => {
                list = list.child(
                    div()
                        .px(px(12.0))
                        .py(px(8.0))
                        .text_size(px(12.0))
                        .text_color(hsla(t.muted_fg))
                        .child("Press Enter to rename all matching whole-word occurrences in this file."),
                );
            }
            PaletteMode::GoToSymbol => {
                let syms = self.filtered_symbols();
                if syms.is_empty() {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .text_size(px(12.0))
                            .text_color(hsla(t.muted_fg))
                            .child("No symbols found in active file."),
                    );
                }
                for (idx, sym) in syms.into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let line = sym.line;
                    list = list.child(
                        div()
                            .id(("palette-sym", idx))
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
                                    this.with_active_editor(w, cx, |e, w, cx| {
                                        e.goto_line(line, 1, w, cx)
                                    });
                                }),
                            )
                            .child(format!("{}  {}", sym.kind, sym.name))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(format!("Ln {line}")),
                            ),
                    );
                }
            }
            PaletteMode::Problems => {
                let probs = self.filtered_problems();
                if probs.is_empty() {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .text_size(px(12.0))
                            .text_color(hsla(t.muted_fg))
                            .child("No problems detected by active LSP servers."),
                    );
                }
                for (idx, (path, diag)) in probs.into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let target_path = path.clone();
                    let line = diag.line + 1;
                    let col = diag.start_col + 1;
                    let file_name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    let badge_color = match diag.severity {
                        DiagnosticSeverity::Error => rgb(0xf48771),
                        DiagnosticSeverity::Warning => rgb(0xcca700),
                        _ => rgb(0x75beff),
                    };
                    list = list.child(
                        div()
                            .id(("palette-prob", idx))
                            .px(px(12.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .cursor(CursorStyle::PointingHand)
                            .bg(if selected {
                                hsla(t.palette_selected_bg)
                            } else {
                                hsla(t.palette_bg)
                            })
                            .text_size(px(12.0))
                            .text_color(hsla(t.editor_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    this.close_palette(w, cx);
                                    this.open_or_focus_file(target_path.clone(), w, cx);
                                    this.with_active_editor(w, cx, |e, w, cx| {
                                        e.goto_line(line, col, w, cx)
                                    });
                                }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_color(badge_color)
                                    .child(diag.message.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(format!("{file_name}:{line}")),
                            ),
                    );
                }
            }
            PaletteMode::OpenFolder
            | PaletteMode::OpenFolderNewWindow
            | PaletteMode::AddFolder
            | PaletteMode::SaveAs => {
                let verb = match self.palette_mode {
                    PaletteMode::AddFolder => "add",
                    PaletteMode::SaveAs => "save as",
                    PaletteMode::OpenFolderNewWindow => "open in new window",
                    _ => "open",
                };
                list = list.child(
                    div()
                        .px(px(12.0))
                        .py(px(6.0))
                        .text_size(px(11.0))
                        .text_color(hsla(t.muted_fg))
                        .child(format!(
                            "Press Tab to autocomplete folder, click to browse, Enter to {verb}."
                        )),
                );
                let typed = expand_folder_query(&self.palette_query);
                if self.palette_mode == PaletteMode::SaveAs {
                    if !self.palette_query.trim().is_empty() && !typed.is_dir() {
                        list = list.child(
                            div()
                                .px(px(12.0))
                                .py(px(6.0))
                                .text_size(px(12.0))
                                .text_color(rgb(0x89d185))
                                .child(format!(
                                    "Press Enter to save as {}",
                                    self.palette_query.trim()
                                )),
                        );
                    }
                } else if typed.is_dir() {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(6.0))
                            .text_size(px(12.0))
                            .text_color(rgb(0x89d185))
                            .child(format!(
                                "Press Enter to {verb} {}",
                                self.palette_query.trim()
                            )),
                    );
                }
                for (idx, dir) in self.open_folder_matches().into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let display = dir.display().to_string();
                    let browse_target = display.clone();
                    list = list.child(
                        div()
                            .id(("palette-folder", idx))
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
                                cx.listener(move |this, _e, _w, cx| {
                                    this.palette_query =
                                        format!("{}{}", browse_target, std::path::MAIN_SEPARATOR);
                                    this.palette_selected = 0;
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .w(px(16.0))
                                    .text_size(px(12.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(icons::icon(icons::CHEVRON_RIGHT, 12.0)),
                            )
                            .child(display),
                    );
                }
            }
            PaletteMode::RemoveFolder => {
                for (idx, root_path) in self.filtered_workspace_roots().into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let name = root_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("workspace")
                        .to_string();
                    let full_str = root_path.display().to_string();
                    let target = root_path.clone();
                    list = list.child(
                        div()
                            .id(("palette-rm-root", idx))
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
                            .text_size(px(12.0))
                            .text_color(hsla(t.editor_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    this.close_palette(w, cx);
                                    this.remove_workspace_folder(&target, w, cx);
                                }),
                            )
                            .child(name)
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(full_str),
                            ),
                    );
                }
            }
            PaletteMode::PickProjectRoot => {
                for (idx, root_path) in self.filtered_workspace_roots().into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let name = root_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("workspace")
                        .to_string();
                    let full_str = root_path.display().to_string();
                    let target = root_path.clone();
                    list = list.child(
                        div()
                            .id(("palette-pick-root", idx))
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
                            .text_size(px(12.0))
                            .text_color(hsla(t.editor_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    let action = this.pending_root_action.take();
                                    this.close_palette(w, cx);
                                    if let Some(act) = action {
                                        this.execute_root_action(act, target.clone(), w, cx);
                                    }
                                }),
                            )
                            .child(name)
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(full_str),
                            ),
                    );
                }
            }
            PaletteMode::MoveToFolder => {
                for (idx, (rel_label, dest_dir)) in
                    self.filtered_move_dirs().into_iter().enumerate()
                {
                    let selected = idx == self.palette_selected;
                    let target_dir = dest_dir.clone();
                    list = list.child(
                        div()
                            .id(("palette-move-dir", idx))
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
                            .text_size(px(12.0))
                            .text_color(hsla(t.editor_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    let src = this.move_source_path.take();
                                    this.close_palette(w, cx);
                                    if let Some(s) = src {
                                        this.move_explorer_entry(&s, &target_dir, w, cx);
                                    }
                                }),
                            )
                            .child(rel_label),
                    );
                }
            }
            PaletteMode::References => {
                for (idx, loc) in self.reference_items.iter().take(12).enumerate() {
                    let selected = idx == self.palette_selected;
                    let target = loc.path.clone();
                    let line = loc.line + 1;
                    let col = loc.col + 1;
                    let file_name = loc
                        .path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("file")
                        .to_string();
                    list = list.child(
                        div()
                            .id(("palette-ref", idx))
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
                            .text_size(px(12.0))
                            .text_color(hsla(t.editor_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    this.close_palette(w, cx);
                                    this.open_or_focus_file(target.clone(), w, cx);
                                    this.with_active_editor(w, cx, |e, w, cx| {
                                        e.goto_line(line, col, w, cx)
                                    });
                                }),
                            )
                            .child(file_name)
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(format!("Ln {line}, Col {col}")),
                            ),
                    );
                }
            }
            PaletteMode::ThemePicker => {
                let all_themes = self.filtered_themes();
                const MAX_VISIBLE_THEMES: usize = 10;
                let start = if self.palette_selected >= MAX_VISIBLE_THEMES {
                    self.palette_selected + 1 - MAX_VISIBLE_THEMES
                } else {
                    0
                };
                for (idx, theme_obj) in all_themes
                    .into_iter()
                    .enumerate()
                    .skip(start)
                    .take(MAX_VISIBLE_THEMES)
                {
                    let selected = idx == self.palette_selected;
                    let label = theme_obj.name.clone();
                    let swatch_bg = hsla(theme_obj.editor_bg);
                    let swatch_accent = hsla(theme_obj.tab_active_top_border);
                    list = list.child(
                        div()
                            .id(("palette-theme", idx))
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
                                    this.theme_before_preview = None;
                                    this.close_palette(w, cx);
                                    this.commit_theme(theme_obj.clone(), cx);
                                }),
                            )
                            .child(label)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .w(px(14.0))
                                            .h(px(14.0))
                                            .bg(swatch_bg)
                                            .border_1()
                                            .border_color(hsla(t.panel_border)),
                                    )
                                    .child(div().w(px(14.0)).h(px(14.0)).bg(swatch_accent)),
                            ),
                    );
                }
            }
            PaletteMode::LayoutPicker => {
                for (idx, preset) in LayoutPreset::SELECTABLE.iter().copied().enumerate() {
                    let selected = idx == self.palette_selected;
                    list = list.child(
                        div()
                            .id(("palette-layout", idx))
                            .px(px(12.0))
                            .py(px(6.0))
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
                                    this.layout_before_preview = None;
                                    this.close_palette(w, cx);
                                    this.apply_layout_preset(preset, cx);
                                }),
                            )
                            .child(preset.label()),
                    );
                }
                let custom_idx = LayoutPreset::SELECTABLE.len();
                list = list.child(
                    div()
                        .id(("palette-layout", custom_idx))
                        .px(px(12.0))
                        .py(px(6.0))
                        .cursor(CursorStyle::PointingHand)
                        .bg(if self.palette_selected == custom_idx {
                            hsla(t.palette_selected_bg)
                        } else {
                            hsla(t.palette_bg)
                        })
                        .text_size(px(13.0))
                        .text_color(rgb(0x75beff))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, w, cx| {
                                this.close_palette(w, cx);
                                this.layout_modal_open = true;
                                cx.notify();
                            }),
                        )
                        .child("⚙ Customize Layout..."),
                );
            }
            PaletteMode::GitBranch => {
                for (idx, branch) in self.filtered_branches().into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let b_name = branch.clone();
                    list = list.child(
                        div()
                            .id(("palette-branch", idx))
                            .px(px(12.0))
                            .py(px(6.0))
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
                                    if let Some(state) = this.git_repos.get(this.active_git_repo) {
                                        let res = state.repo.checkout_branch(&b_name);
                                        let repo_idx = this.active_git_repo;
                                        match res {
                                            Ok(msg) => {
                                                this.notice = Some(msg);
                                                this.refresh_git_repo(repo_idx, cx);
                                            }
                                            Err(err) => {
                                                this.notice =
                                                    Some(format!("Checkout failed: {err}"));
                                            }
                                        }
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(format!("⎇ {branch}")),
                    );
                }
            }
            PaletteMode::GitCreateBranch => {
                list = list.child(
                    div()
                        .px(px(12.0))
                        .py(px(6.0))
                        .text_size(px(12.0))
                        .text_color(hsla(t.muted_fg))
                        .child("Type a new branch name and press Enter."),
                );
            }
            PaletteMode::FileHistory => {
                for (idx, entry) in self.filtered_history().into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let summary = entry.summary.clone();
                    let meta = format!(
                        "{} • {} • {}",
                        entry.hash, entry.author, entry.relative_date
                    );
                    let entry_clone = entry.clone();
                    list = list.child(
                        div()
                            .id(("palette-history", idx))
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
                            .text_size(px(12.0))
                            .text_color(hsla(t.editor_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    let e = entry_clone.clone();
                                    this.close_palette(w, cx);
                                    this.open_commit_diff_from_history(&e, cx);
                                }),
                            )
                            .child(summary)
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(meta),
                            ),
                    );
                }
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
            PaletteMode::Completion => {
                for (idx, item) in self.filtered_completions().into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let label = item.label.clone();
                    let detail = item.detail.clone().unwrap_or_default();
                    list = list.child(
                        div()
                            .id(("palette-comp", idx))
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
                                    this.with_active_editor(w, cx, |e, w, cx| {
                                        e.accept_completion(&label, w, cx);
                                    });
                                }),
                            )
                            .child(item.label.clone())
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(detail),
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;

        let mut center = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(hsla(t.editor_bg))
            .child(self.render_tabs_bar(cx));

        // Breadcrumbs bar (file path segments + active cursor diagnostic)
        if !self.diff_open {
            if let Some(editor) = self.tabs.get(self.active_tab) {
                let view = editor.read(cx);
                let crumb = if let Some(path) = view.file_path() {
                    let rel = self
                        .workspace_dir()
                        .and_then(|root| path.strip_prefix(root).ok())
                        .unwrap_or(path.as_path());
                    rel.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join(" › ")
                } else {
                    view.title()
                };
                let cursor_diag = view
                    .diagnostic_at_cursor()
                    .map(|d| (d.severity, d.message.clone()));
                center = center.child(
                    div()
                        .h(px(22.0))
                        .w_full()
                        .px(px(12.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .flex_shrink_0()
                        .bg(hsla(t.editor_bg))
                        .border_b_1()
                        .border_color(hsla(t.panel_border))
                        .text_size(px(11.0))
                        .text_color(hsla(t.muted_fg))
                        .child(crumb)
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

        if self.find_open && !self.diff_open {
            center = center.child(self.render_find_bar(cx));
        }

        if self.diff_open && self.git_diff.is_some() {
            center = center.child(self.render_diff_editor(cx));
        } else if let Some(active_editor) = self.tabs.get(self.active_tab).cloned() {
            let mut editor_row = div()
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
            center = center.child(editor_row);
        } else {
            center = center.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .text_color(hsla(t.muted_fg))
                    .text_size(px(13.0))
                    .child(
                        div()
                            .pb(px(8.0))
                            .child(img(Arc::clone(&self.app_logo)).w(px(88.0)).h(px(88.0))),
                    )
                    .child(
                        div()
                            .text_size(px(16.0))
                            .text_color(hsla(t.tab_active_fg))
                            .pb(px(6.0))
                            .child("fastIde"),
                    )
                    .child("Ctrl+P        Quick Open File")
                    .child("Ctrl+Shift+P  Command Palette")
                    .child("Ctrl+Shift+F  Global Search")
                    .child("Ctrl+B        Toggle Explorer")
                    .child("Ctrl+:        Toggle Terminal")
                    .child("Ctrl+Alt+B    Toggle Source Control"),
            );
        }

        if self.terminal_open && self.layout.terminal == TerminalSlot::Bottom {
            let term_h = self.effective_terminal_height(window);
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
                .child(self.render_terminal_panel(Some(term_h), cx));
        }

        let mut body = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_row()
            .overflow_hidden();

        if self.layout.activity_bar {
            body = body.child(self.render_activity_bar(cx));
        }

        if self.left_open {
            let left_slot = if self.layout.git == PanelSlot::Left
                && self.layout.explorer != PanelSlot::Left
            {
                self.render_right_sidebar(cx)
            } else if self.layout.git == PanelSlot::Left && self.layout.explorer == PanelSlot::Left
            {
                div()
                    .w(px(self.left_width))
                    .h_full()
                    .flex_shrink_0()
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
                    )
            } else {
                div()
                    .w(px(self.left_width))
                    .h_full()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .child(self.render_left_sidebar(cx))
            };
            body = body.child(left_slot).child(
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
            let right_slot = if self.layout.explorer == PanelSlot::Right
                && self.layout.git != PanelSlot::Right
            {
                div()
                    .w(px(self.right_width))
                    .h_full()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .child(self.render_left_sidebar(cx))
            } else if self.layout.terminal == TerminalSlot::Right
                && self.terminal_open
                && self.layout.git != PanelSlot::Right
                && self.layout.explorer != PanelSlot::Right
            {
                div()
                    .w(px(self.right_width))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(self.render_terminal_panel(None, cx))
            } else {
                self.render_right_sidebar(cx)
            };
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
                .child(right_slot);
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
            .child(
                div()
                    .h(px(MENU_BAR_HEIGHT))
                    .w_full()
                    .flex_shrink_0()
                    .bg(hsla(t.activity_bar_bg)),
            )
            .child(body);

        if self.layout.status_bar {
            root = root.child(self.render_status_bar(cx));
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

        root = root.child(self.render_menu_bar(cx));

        if let Some((repo_idx, pos)) = self.git_repo_context_menu {
            root = root.child(self.render_git_repo_context_menu(repo_idx, pos, cx));
        }

        if let Some((path, is_dir, is_root, pos)) = self.explorer_context_menu.clone() {
            root = root.child(self.render_explorer_context_menu(path, is_dir, is_root, pos, cx));
        }

        if let Some(pos) = self.editor_context_menu {
            root = root.child(self.render_editor_context_menu(pos, cx));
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

fn prompt_value_mut(prompt: &mut ExplorerPrompt) -> &mut String {
    match prompt {
        ExplorerPrompt::NewFile { value, .. }
        | ExplorerPrompt::NewFolder { value, .. }
        | ExplorerPrompt::Rename { value, .. }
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
    let trimmed = query.trim();
    if trimmed == "~" {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home);
        }
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(trimmed)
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

fn user_config_path(filename: &str) -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("fastide").join(filename));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Some(
            PathBuf::from(home)
                .join(".config")
                .join("fastide")
                .join(filename),
        );
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Some(PathBuf::from(appdata).join("fastide").join(filename));
    }
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|home| home.join(".config").join("fastide").join(filename))
}

fn clamp_terminal_height(requested: f32, viewport_h: f32, status_bar: bool) -> f32 {
    if viewport_h <= 0.0 {
        return requested.clamp(MIN_TERMINAL_HEIGHT, MAX_TERMINAL_HEIGHT);
    }
    let chrome_h =
        MENU_BAR_HEIGHT + TABS_BAR_HEIGHT + if status_bar { STATUS_BAR_HEIGHT } else { 0.0 } + 4.0;
    let min_editor_h = 120.0;
    let max_for_viewport = (viewport_h - chrome_h - min_editor_h).max(MIN_TERMINAL_HEIGHT);
    requested.clamp(
        MIN_TERMINAL_HEIGHT,
        MAX_TERMINAL_HEIGHT.min(max_for_viewport),
    )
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
    path.canonicalize().unwrap_or(path)
}

/// Resolves the initial workspace roots and files to open on startup.
///
/// Explicit CLI directories take priority. When launched with no CLI paths,
/// the last saved session workspace is restored if it still exists on disk;
/// otherwise `cwd` is used as a fallback.
fn resolve_startup_paths(
    cli_paths: Vec<PathBuf>,
    saved_workspace: Option<&Path>,
    cwd: Option<PathBuf>,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut workspace_roots = Vec::new();
    let mut initial_files = Vec::new();
    for path in cli_paths {
        if path.is_dir() {
            let dir = canonicalize_dir(path);
            if !workspace_roots.iter().any(|existing| existing == &dir) {
                workspace_roots.push(dir);
            }
        } else {
            initial_files.push(path);
        }
    }
    if workspace_roots.is_empty() {
        if initial_files.is_empty() {
            if let Some(ws) = saved_workspace.filter(|p| p.is_dir()) {
                workspace_roots.push(canonicalize_dir(ws.to_path_buf()));
            }
        }
        if workspace_roots.is_empty() {
            if let Some(dir) = cwd {
                workspace_roots.push(canonicalize_dir(dir));
            }
        }
    }
    (workspace_roots, initial_files)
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
        assert_eq!(clamp_terminal_height(260.0, 900.0, true), 260.0);
        // Smaller non-fullscreen viewport clamps oversized terminal height so the bottom stays visible.
        let clamped = clamp_terminal_height(450.0, 520.0, true);
        assert!(clamped < 450.0);
        assert!(clamped >= MIN_TERMINAL_HEIGHT);
    }
}
