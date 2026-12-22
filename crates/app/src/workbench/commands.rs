//! Workbench command dispatch: maps command IDs from `commands::BUILTIN_COMMANDS`
//! to the workbench actions that implement them.
//!
//! `execute_command` tries each domain helper in turn. A helper returns `true`
//! once it owns the ID, so unknown IDs fall through to the notice fallback.
//! Pure helpers at the bottom of this file are unit-tested.

use std::path::{Path, PathBuf};

use commands::ContextMap;
use gpui::{AppContext, ClipboardItem, Context, Focusable, Window};
use syntax::extract_symbols;

use super::settings::Settings;
use super::text_input::TextInputState;
use super::{
    load_custom_themes, spawn_new_window, user_config_path, ExplorerPrompt, InputFocus, LeftPanel,
    PaletteMode, PendingRootAction, Workbench,
};
use crate::editor::EditorView;

impl Workbench {
    pub(super) fn build_context(&self, window: &Window, cx: &Context<Self>) -> ContextMap {
        let mut ctx = ContextMap::new();
        let active = self
            .focused_diff_editor(window, cx)
            .or_else(|| self.tabs.get(self.active_tab).cloned());
        let editor_focused = self.input_focus == InputFocus::Editor
            && active
                .as_ref()
                .is_some_and(|e| e.read(cx).focus_handle(cx).is_focused(window));
        let has_selection = active.as_ref().is_some_and(|e| e.read(cx).has_selection());
        let has_multi = active
            .as_ref()
            .is_some_and(|e| e.read(cx).has_multiple_selections());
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
                LeftPanel::Agents => "agents",
            },
        );
        ctx
    }

    pub(super) fn execute_command(
        &mut self,
        cmd_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.notice = None;
        self.active_menu = None;
        let handled = self.execute_navigation_command(cmd_id, window, cx)
            || self.execute_view_command(cmd_id, window, cx)
            || self.execute_file_command(cmd_id, window, cx)
            || self.execute_git_command(cmd_id, window, cx)
            || self.execute_editor_command(cmd_id, window, cx)
            || self.execute_lsp_command(cmd_id, window, cx);
        if handled {
            self.notify_tutorial_command(cmd_id);
        } else {
            self.notice = Some(format!("Command: {cmd_id}"));
            cx.notify();
        }
    }

    /// Quick-pick palettes, symbol and problem jumps, and editor-tab and group navigation.
    fn execute_navigation_command(
        &mut self,
        cmd_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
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
                if let Some(editor) = self
                    .focused_diff_editor(window, cx)
                    .or_else(|| self.tabs.get(self.active_tab).cloned())
                {
                    let v = editor.read(cx);
                    self.symbol_items = extract_symbols(&v.buffer_text(), v.language());
                } else {
                    self.symbol_items.clear();
                }
                self.open_palette(PaletteMode::GoToSymbol, window, cx);
            }
            "workbench.actions.view.problems" => {
                self.problem_items = self.collect_problems();
                self.open_palette(PaletteMode::Problems, window, cx);
            }
            "workbench.action.selectKeymap" => {
                self.open_palette(PaletteMode::KeymapPreset, window, cx);
            }
            "workbench.action.selectLanguage" => {
                self.open_palette(PaletteMode::LanguagePicker, window, cx);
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
            "workbench.action.nextEditor" => {
                if let Some(next) = cycle_tab_index(self.active_tab, self.tabs.len(), true) {
                    self.switch_tab(next, window, cx);
                }
            }
            "workbench.action.previousEditor" => {
                if let Some(prev) = cycle_tab_index(self.active_tab, self.tabs.len(), false) {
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
            _ => return false,
        }
        true
    }

    /// Layout, sidebar, zoom, terminal, zen mode, theme, and update commands.
    fn execute_view_command(
        &mut self,
        cmd_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match cmd_id {
            "workbench.action.zoomIn" => {
                self.set_editor_zoom(step_font_scale(self.editor_font_scale, 0.1), cx)
            }
            "workbench.action.zoomOut" => {
                self.set_editor_zoom(step_font_scale(self.editor_font_scale, -0.1), cx)
            }
            "workbench.action.zoomReset" => self.set_editor_zoom(1.0, cx),
            "workbench.action.toggleSidebarVisibility" => {
                let open = !self.is_explorer_side_open();
                self.set_explorer_side_open(open, cx);
                cx.notify();
            }
            "workbench.action.toggleAuxiliaryBar" => {
                self.toggle_git_side(window, cx);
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
            "workbench.action.terminal.launch" => {
                self.launch_terminal_flow(window, cx);
            }
            "workbench.action.terminal.switch" => {
                self.open_palette(PaletteMode::SwitchTerminal, window, cx);
            }
            "workbench.action.workspace.switch" => {
                self.open_palette(PaletteMode::SwitchWorkspace, window, cx);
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
            "workbench.view.agents" => {
                self.toggle_agents_panel(window, cx);
            }
            "agents.launch" => {
                self.launch_agent_flow(window, cx);
            }
            "workbench.action.startTutorial" => {
                self.open_tutorial(cx);
            }
            "agents.toggleRemoteWeb" => {
                self.toggle_agent_web(cx);
            }
            "workbench.view.scm" => {
                self.open_git_side(window, cx);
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
                    let font_family = self.ui_font_family.clone();
                    let split = cx.new(|cx| {
                        let mut e = EditorView::new(path, window, cx);
                        e.font_scale = scale;
                        e.font_family = font_family;
                        e
                    });
                    let fh = split.read(cx).focus_handle(cx);
                    self.split_editor = Some(split);
                    self.input_focus = InputFocus::Editor;
                    window.focus(&fh, cx);
                }
                cx.notify();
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
            "workbench.action.selectTheme" => {
                self.open_palette(PaletteMode::ThemePicker, window, cx);
            }
            "workbench.action.selectUiStyle" => {
                self.open_ui_style_picker(cx);
            }
            "workbench.action.selectFont" => {
                self.open_font_picker(cx);
            }
            "workbench.action.importVsixTheme" => {
                self.left_open = true;
                self.left_panel = LeftPanel::Explorer;
                self.explorer_prompt = Some(ExplorerPrompt::ImportTheme {
                    value: TextInputState::new(),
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
            "workbench.action.checkForUpdates" => {
                self.check_for_updates(true, cx);
            }
            "workbench.action.installUpdate" => {
                self.trigger_update(window, cx);
            }
            _ => return false,
        }
        true
    }

    /// Applies `scale` to every open editor, then reports the resulting zoom level.
    fn set_editor_zoom(&mut self, scale: f32, cx: &mut Context<Self>) {
        self.editor_font_scale = scale;
        for editor in self.tabs.clone() {
            editor.update(cx, |e, cx| e.set_font_scale(self.editor_font_scale, cx));
        }
        self.notice = Some(zoom_notice(self.editor_font_scale));
        cx.notify();
    }

    /// Explorer, file, workspace-folder, and editor-tab lifecycle commands.
    fn execute_file_command(
        &mut self,
        cmd_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match cmd_id {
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
            "explorer.newFile" => {
                if self.file_tree.as_ref().is_some_and(|t| t.roots().len() > 1) {
                    self.prompt_project_root(PendingRootAction::CreateFile, window, cx);
                } else if let Some(parent) = self.explorer_target_dir() {
                    self.start_explorer_prompt(
                        ExplorerPrompt::NewFile {
                            parent,
                            value: TextInputState::new(),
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
                            value: TextInputState::new(),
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
                self.invalidate_quick_open_index(cx);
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
                self.palette_selected = 0;
                self.refresh_folder_matches(cx);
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
                self.palette_selected = 0;
                self.refresh_folder_matches(cx);
                cx.notify();
            }
            "workbench.action.addRootFolder" => {
                self.open_palette(PaletteMode::AddFolder, window, cx);
                self.palette_selected = 0;
                self.refresh_folder_matches(cx);
                cx.notify();
            }
            "workbench.action.connectWsl" => {
                self.wsl_distros.clear();
                self.wsl_distros_loading = true;
                self.wsl_distros_error = None;
                self.open_palette(PaletteMode::WslDistro, window, cx);
                let gen = self.workspace_gen;
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { workspace::wsl::list_wsl_distros() })
                        .await;
                    let _ = this.update(cx, |wb, cx| {
                        if wb.workspace_gen != gen
                            || !wb.palette_open
                            || wb.palette_mode != PaletteMode::WslDistro
                        {
                            return;
                        }
                        wb.wsl_distros_loading = false;
                        match result {
                            Ok(distros) => {
                                if distros.is_empty() {
                                    wb.wsl_distros_error = Some(
                                        "No WSL distributions installed. Run `wsl --install` first."
                                            .to_string(),
                                    );
                                } else {
                                    wb.wsl_distros = distros;
                                }
                            }
                            Err(err) => {
                                wb.wsl_distros_error = Some(err);
                            }
                        }
                        wb.palette_selected = 0;
                        cx.notify();
                    });
                })
                .detach();
            }
            "workbench.action.files.save" => {
                if self.diff_open {
                    self.save_diff_editor(window, cx);
                    return true;
                }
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
                        self.palette_query.set_text(path.display().to_string());
                    } else if let Some(root) = self
                        .workspace_dir()
                        .map(Path::to_path_buf)
                        .or_else(|| std::env::var("HOME").ok().map(PathBuf::from))
                    {
                        self.palette_query.set_text(format!(
                            "{}{}",
                            root.display(),
                            std::path::MAIN_SEPARATOR
                        ));
                    }
                    self.palette_selected = 0;
                    self.refresh_folder_matches(cx);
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
            _ => return false,
        }
        true
    }

    /// Source-control commands: refresh, staging, commit, branches, file history, and remote operations.
    fn execute_git_command(
        &mut self,
        cmd_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match cmd_id {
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
            "git.checkout" => {
                if let Some(state) = self.git_repos.get(self.active_git_repo) {
                    let repo = state.repo.clone();
                    let gen = self.workspace_gen;
                    self.branch_items.clear();
                    self.open_palette(PaletteMode::GitBranch, window, cx);
                    cx.spawn(async move |this, cx| {
                        let branches = cx
                            .background_executor()
                            .spawn(async move { repo.branches() })
                            .await;
                        let _ = this.update(cx, |wb, cx| {
                            if wb.workspace_gen != gen
                                || !wb.palette_open
                                || wb.palette_mode != PaletteMode::GitBranch
                            {
                                return;
                            }
                            wb.branch_items = branches;
                            cx.notify();
                        });
                    })
                    .detach();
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
                    return true;
                };
                let Some(repo_idx) = self.git_repo_index_for_path(&path) else {
                    self.notice = Some("Active file is not inside a Git repository".to_string());
                    cx.notify();
                    return true;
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
            "git.openGraph" => {
                self.open_git_graph(window, cx);
            }
            "git.fetch" | "git.pull" | "git.push" | "git.stash" | "git.stashPop" => {
                self.run_git_remote_op(cmd_id, cx);
            }
            _ => return false,
        }
        true
    }

    /// Find/replace and text-editing commands that act on the active editor.
    fn execute_editor_command(
        &mut self,
        cmd_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match cmd_id {
            "workbench.action.editor.changeEOL" => {
                if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
                    let next = editor.update(cx, |e, cx| e.toggle_line_ending(window, cx));
                    self.notice = Some(format!("Converted line endings to {next}"));
                    self.sync_title(window, cx);
                    cx.notify();
                }
            }
            // Phase 8: In-file Find / Replace
            "actions.find" => {
                self.open_find_bar(false, window, cx);
            }
            "editor.action.startFindReplaceAction" => {
                self.open_find_bar(true, window, cx);
            }
            "editor.action.nextMatchFindAction" => {
                self.with_active_editor(window, cx, |e, w, cx| e.find_step(false, w, cx));
            }
            "editor.action.previousMatchFindAction" => {
                self.with_active_editor(window, cx, |e, w, cx| e.find_step(true, w, cx));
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
            _ => return false,
        }
        true
    }

    /// LSP and ESLint commands; the LSP actions themselves live in `lsp.rs`.
    fn execute_lsp_command(
        &mut self,
        cmd_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match cmd_id {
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
            // Phase 7: LSP Go to Definition & Completion
            "editor.action.revealDefinition" => self.goto_definition_at_cursor(window, cx),
            "editor.action.showHover" => self.hover_at_cursor(cx),
            "editor.action.formatDocument" => self.format_active_document(window, cx),
            "editor.action.toggleFormatOnSave" => {
                self.settings.format_on_save = !self.settings.format_on_save;
                if let Some(path) = user_config_path("settings.json") {
                    Settings::persist_format_on_save(&path, self.settings.format_on_save);
                }
                self.notice = Some(if self.settings.format_on_save {
                    "Format on Save: On".to_string()
                } else {
                    "Format on Save: Off".to_string()
                });
                cx.notify();
            }
            "editor.action.goToReferences" => self.find_references_at_cursor(window, cx),
            "editor.action.rename" => {
                if let Some(editor) = self.tabs.get(self.active_tab) {
                    let (_, current) = editor.read(cx).word_prefix_at_cursor();
                    self.open_palette(PaletteMode::RenameSymbol, window, cx);
                    self.palette_query.set_text(current);
                    cx.notify();
                }
            }
            "editor.action.triggerSuggest" => self.trigger_suggest_at_cursor(cx),
            _ => return false,
        }
        true
    }
}

/// Steps the editor font scale and clamps it to the supported zoom range.
fn step_font_scale(scale: f32, step: f32) -> f32 {
    (scale + step).clamp(0.6, 2.2)
}

/// Status notice for the current editor zoom level.
fn zoom_notice(scale: f32) -> String {
    format!("Zoom: {}%", (scale * 100.0).round() as i32)
}

/// Index of the neighbouring editor tab, wrapping at both ends; `None` when there are no tabs.
fn cycle_tab_index(active: usize, len: usize, forward: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(if forward {
        (active + 1) % len
    } else if active == 0 {
        len - 1
    } else {
        active - 1
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use commands::{CommandRegistry, BUILTIN_COMMANDS};

    use super::super::{menu_entries, MenuEntry, MenuId};
    use super::{cycle_tab_index, step_font_scale, zoom_notice};

    #[test]
    fn every_menu_command_is_registered() {
        let registry = CommandRegistry::with_builtins();
        for id in MenuId::ALL {
            for entry in menu_entries(id) {
                if let MenuEntry::Item { command, .. } = entry {
                    assert!(
                        registry.contains(command),
                        "menu command `{command}` is missing from the builtin registry"
                    );
                }
            }
        }
    }

    #[test]
    fn builtin_command_ids_are_unique() {
        // `CommandRegistry::register` silently overwrites duplicates, so check the source list.
        let mut seen = HashSet::new();
        for meta in BUILTIN_COMMANDS {
            assert!(
                seen.insert(meta.id),
                "duplicate builtin command id `{}`",
                meta.id
            );
        }
    }

    #[test]
    fn editor_zoom_steps_clamp_to_supported_range() {
        assert!((step_font_scale(1.0, 0.1) - 1.1).abs() < 1e-5);
        assert_eq!(step_font_scale(0.6, -0.1), 0.6);
        assert_eq!(step_font_scale(2.2, 0.1), 2.2);
    }

    #[test]
    fn zoom_notice_rounds_to_whole_percent() {
        assert_eq!(zoom_notice(1.0), "Zoom: 100%");
        assert_eq!(zoom_notice(step_font_scale(1.0, 0.1)), "Zoom: 110%");
        assert_eq!(zoom_notice(0.6), "Zoom: 60%");
    }

    #[test]
    fn tab_cycling_wraps_in_both_directions() {
        assert_eq!(cycle_tab_index(0, 3, true), Some(1));
        assert_eq!(cycle_tab_index(2, 3, true), Some(0));
        assert_eq!(cycle_tab_index(0, 3, false), Some(2));
        assert_eq!(cycle_tab_index(1, 3, false), Some(0));
        assert_eq!(cycle_tab_index(0, 1, true), Some(0));
        assert_eq!(cycle_tab_index(0, 0, true), None);
    }
}
