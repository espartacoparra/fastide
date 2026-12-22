//! Command palette and quick-pick overlay: open, close, and preview; query filtering for
//! each palette mode; folder matching for the open, add-folder, and save-as pickers;
//! key handling, selection confirmation, and rendering.

use std::path::PathBuf;

use gpui::{
    div, px, rgb, Context, CursorStyle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, StatefulInteractiveElement, Styled, Window,
};
use keymap::Preset;
use lsp_client::{server_key_for_language, CompletionItem, Diagnostic, DiagnosticSeverity};
use syntax::DocumentSymbol;
use theme::Theme;

use super::agents_panel::terminal_tab_slots;
use super::expand_folder_query;
use super::layout::{LayoutConfig, LayoutPreset};
use super::text_input::TextInputOutcome;
use super::{spawn_new_window, PaletteMode, PendingRootAction, Workbench};
use crate::editor::font::{installed_font_choices, split_font_spec, FontChoice};
use crate::icons;
use crate::theme::{hsla, UiStyle};

/// Family a font choice selects; `None` means System Default.
fn font_choice_family(choice: &FontChoice) -> Option<&'static str> {
    (!choice.family.is_empty()).then_some(choice.family)
}

impl Workbench {
    pub(super) fn invalidate_quick_open_index(&mut self, cx: &mut Context<Self>) {
        self.quick_open_index_dirty = true;
        if self.palette_open && self.palette_mode == PaletteMode::QuickOpen {
            self.refresh_quick_open_index(cx);
        }
    }

    pub(super) fn refresh_quick_open_index(&mut self, cx: &mut Context<Self>) {
        let Some(tree) = &self.file_tree else {
            self.quick_open_files.clear();
            self.quick_open_index_dirty = false;
            self.quick_open_indexing = false;
            return;
        };
        let roots = tree.roots().to_vec();
        self.quick_open_index_gen = self.quick_open_index_gen.wrapping_add(1);
        let gen = self.quick_open_index_gen;
        self.quick_open_index_dirty = false;
        self.quick_open_indexing = true;
        cx.spawn(async move |this, cx| {
            let files = cx
                .background_executor()
                .spawn(async move {
                    workspace::list_files_for_roots(&roots, workspace::QUICK_OPEN_FILE_LIMIT)
                })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.quick_open_index_gen != gen {
                    return;
                }
                wb.quick_open_files = files;
                wb.quick_open_indexing = false;
                if wb.palette_open && wb.palette_mode == PaletteMode::QuickOpen {
                    let count = wb.quick_open_matches().len();
                    if wb.palette_selected >= count {
                        wb.palette_selected = 0;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn quick_open_matches(&self) -> Vec<(String, PathBuf)> {
        let Some(tree) = &self.file_tree else {
            return Vec::new();
        };
        tree.search_files_in(&self.quick_open_files, self.palette_query.as_str(), 12)
    }

    fn filtered_branches(&self) -> Vec<&String> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
        self.branch_items
            .iter()
            .filter(|b| q.is_empty() || b.to_ascii_lowercase().contains(&q))
            .take(12)
            .collect()
    }

    fn filtered_wsl_distros(&self) -> Vec<workspace::wsl::WslDistro> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
        self.wsl_distros
            .iter()
            .filter(|d| {
                q.is_empty()
                    || d.name.to_ascii_lowercase().contains(&q)
                    || d.state.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }

    fn connect_wsl_distro(&mut self, distro: String, cx: &mut Context<Self>) {
        self.notice = Some(format!("Connecting to WSL ({distro})..."));
        self.palette_mode = PaletteMode::OpenFolder;
        self.palette_query.clear();
        self.palette_folder_matches.clear();
        self.palette_selected = 0;
        let gen = self.workspace_gen;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let home_unc = cx
                .background_executor()
                .spawn(async move { workspace::wsl::wsl_distro_home(&distro) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen {
                    return;
                }
                let mut text = home_unc.to_string_lossy().into_owned();
                if !text.ends_with('\\') && !text.ends_with('/') {
                    text.push('\\');
                }
                wb.notice = None;
                wb.palette_open = true;
                wb.palette_mode = PaletteMode::OpenFolder;
                wb.palette_query.set_text(text);
                wb.palette_selected = 0;
                wb.refresh_folder_matches(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn filtered_history(&self) -> Vec<git::CommitEntry> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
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

    pub(super) fn all_themes(&self) -> Vec<Theme> {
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

    fn filtered_ui_styles(&self) -> Vec<UiStyle> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
        UiStyle::ALL
            .iter()
            .copied()
            .filter(|s| {
                q.is_empty()
                    || s.name().to_ascii_lowercase().contains(&q)
                    || s.id().contains(&q)
                    || s.description().to_ascii_lowercase().contains(&q)
            })
            .collect()
    }

    /// Applies the picker choice. A confirmed style is persisted and the preview
    /// snapshot is dropped so `close_palette` keeps it; `None` (no match) lets
    /// `close_palette` restore the style from before the picker opened.
    fn confirm_ui_style(
        &mut self,
        chosen: Option<UiStyle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match chosen {
            Some(style) => {
                self.ui_style_before_preview = None;
                self.theme_before_preview = None;
                self.layout_before_preview = None;
                self.close_palette(window, cx);
                self.persist_ui_style(style);
                // Apply the style's paired structural layout and built-in color theme.
                self.apply_layout_preset(style.recommended_layout(), cx);
                if let Some(theme) = Theme::find_by_name(style.default_theme_name()) {
                    self.commit_theme(theme, cx);
                }
                self.notice = Some(format!(
                    "UI style: {} ({})",
                    style.name(),
                    style.recommended_layout().short_label()
                ));
                cx.notify();
            }
            None => self.close_palette(window, cx),
        }
    }

    /// Filters installed font choices by name or category.
    fn filtered_fonts(&self) -> Vec<FontChoice> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
        installed_font_choices(&self.available_font_families)
            .into_iter()
            .filter(|c| {
                q.is_empty()
                    || c.name.to_ascii_lowercase().contains(&q)
                    || c.category.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }

    /// Applies the font picker choice. `None` lets `close_palette` restore the family
    /// from before the picker opened.
    fn confirm_font(
        &mut self,
        chosen: Option<FontChoice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match chosen {
            Some(choice) => {
                self.font_before_preview = None;
                self.close_palette(window, cx);
                self.notice = Some(format!("Font: {}", choice.name));
                self.persist_font_family(choice.family);
                self.apply_font_family_to_editors(cx);
                cx.notify();
            }
            None => self.close_palette(window, cx),
        }
    }

    fn filtered_themes(&self) -> Vec<Theme> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
        self.all_themes()
            .into_iter()
            .filter(|t| q.is_empty() || t.name.to_ascii_lowercase().contains(&q))
            .collect()
    }

    pub(super) fn open_palette(
        &mut self,
        mode: PaletteMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.explorer_prompt = None;
        self.active_menu = None;
        self.palette_open = true;
        self.palette_mode = mode;
        self.palette_query.clear();
        self.palette_folder_matches.clear();
        self.palette_query_is_dir = false;
        self.palette_folder_gen = self.palette_folder_gen.wrapping_add(1);
        self.palette_selected = if mode == PaletteMode::ThemePicker {
            self.theme_before_preview = Some(self.theme.clone());
            self.layout_before_preview = None;
            self.all_themes()
                .iter()
                .position(|t| t.name == self.theme.name)
                .unwrap_or(0)
        } else if mode == PaletteMode::UiStylePicker {
            self.theme_before_preview = Some(self.theme.clone());
            self.layout_before_preview = Some((
                self.layout,
                self.left_open,
                self.right_open,
                self.terminal_open,
            ));
            self.ui_style_before_preview = Some(self.ui_style);
            UiStyle::ALL
                .iter()
                .position(|s| *s == self.ui_style)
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
        } else if mode == PaletteMode::SwitchTerminal {
            self.theme_before_preview = None;
            self.layout_before_preview = None;
            self.filtered_switch_terminals()
                .iter()
                .position(|entry| entry.is_active)
                .unwrap_or(0)
        } else if mode == PaletteMode::SwitchWorkspace {
            self.theme_before_preview = None;
            self.layout_before_preview = None;
            self.filtered_switch_workspaces()
                .iter()
                .position(|entry| entry.is_active)
                .unwrap_or(0)
        } else {
            self.theme_before_preview = None;
            self.layout_before_preview = None;
            0
        };
        self.resolver.clear();
        if mode == PaletteMode::QuickOpen
            && (self.quick_open_index_dirty || self.quick_open_files.is_empty())
            && !self.quick_open_indexing
        {
            self.refresh_quick_open_index(cx);
        }
        self.scroll_palette_to_selected();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Opens the UI style picker. Snapshots the current style so Escape or
    /// closing without confirming restores it; moving the selection previews.
    pub(crate) fn open_ui_style_picker(&mut self, cx: &mut Context<Self>) {
        self.explorer_prompt = None;
        self.active_menu = None;
        self.palette_open = true;
        self.palette_mode = PaletteMode::UiStylePicker;
        self.palette_query.clear();
        self.palette_folder_matches.clear();
        self.palette_query_is_dir = false;
        self.palette_folder_gen = self.palette_folder_gen.wrapping_add(1);
        self.theme_before_preview = Some(self.theme.clone());
        self.layout_before_preview = Some((
            self.layout,
            self.left_open,
            self.right_open,
            self.terminal_open,
        ));
        self.ui_style_before_preview = Some(self.ui_style);
        self.palette_selected = UiStyle::ALL
            .iter()
            .position(|s| *s == self.ui_style)
            .unwrap_or(0);
        self.resolver.clear();
        self.scroll_palette_to_selected();
        cx.notify();
    }

    /// Opens the live font picker. Snapshots the current family so Escape or
    /// closing without confirming restores it; moving the selection previews.
    pub(crate) fn open_font_picker(&mut self, cx: &mut Context<Self>) {
        self.explorer_prompt = None;
        self.active_menu = None;
        self.palette_open = true;
        self.palette_mode = PaletteMode::FontPicker;
        self.palette_query.clear();
        self.palette_folder_matches.clear();
        self.palette_query_is_dir = false;
        self.palette_folder_gen = self.palette_folder_gen.wrapping_add(1);
        self.theme_before_preview = None;
        self.layout_before_preview = None;
        self.ui_style_before_preview = None;
        self.font_before_preview = Some(self.ui_font_family.clone());
        let current = self.ui_font_family.as_deref();
        self.palette_selected = installed_font_choices(&self.available_font_families)
            .iter()
            .position(|c| font_choice_family(c) == current)
            .unwrap_or(0);
        self.resolver.clear();
        self.scroll_palette_to_selected();
        cx.notify();
    }

    fn palette_list_header_rows(&self) -> usize {
        match self.palette_mode {
            PaletteMode::OpenFolder
            | PaletteMode::OpenFolderNewWindow
            | PaletteMode::AddFolder
            | PaletteMode::NewAgentWorkspace => 1 + usize::from(self.palette_query_is_dir),
            PaletteMode::SaveAs => {
                1 + usize::from(
                    !self.palette_query.as_str().trim().is_empty() && !self.palette_query_is_dir,
                )
            }
            _ => 0,
        }
    }

    fn scroll_palette_to_selected(&self) {
        let child_idx = if self.palette_selected == 0 {
            0
        } else {
            self.palette_list_header_rows() + self.palette_selected
        };
        self.palette_scroll.scroll_to_item(child_idx);
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = false;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.palette_scroll.scroll_to_item(0);
        self.palette_folder_matches.clear();
        self.palette_query_is_dir = false;
        self.palette_folder_gen = self.palette_folder_gen.wrapping_add(1);
        self.symbol_items.clear();
        self.symbol_items.shrink_to_fit();
        self.problem_items.clear();
        self.problem_items.shrink_to_fit();
        self.reference_items.clear();
        self.reference_items.shrink_to_fit();
        self.branch_items.clear();
        self.branch_items.shrink_to_fit();
        self.wsl_distros.clear();
        self.wsl_distros_loading = false;
        self.wsl_distros_error = None;
        self.history_items.clear();
        self.history_items.shrink_to_fit();
        self.pending_root_action = None;
        self.move_source_path = None;
        if let Some(prev) = self.theme_before_preview.take() {
            self.apply_theme(prev, cx);
        }
        if let Some(prev) = self.ui_style_before_preview.take() {
            self.ui_style = prev;
        }
        if let Some(prev) = self.font_before_preview.take() {
            self.ui_font_family = prev;
            self.apply_font_family_to_editors(cx);
        }
        if let Some((prev_layout, left, right, term)) = self.layout_before_preview.take() {
            self.layout = prev_layout;
            self.left_open = left;
            self.right_open = right;
            self.terminal_open = term;
        }
        self.restore_previous_focus(window, cx);
        crate::memory::reclaim_memory();
        cx.notify();
    }

    fn preview_selected_theme(&mut self, cx: &mut Context<Self>) {
        if self.palette_mode == PaletteMode::ThemePicker {
            if let Some(theme) = self.filtered_themes().get(self.palette_selected).cloned() {
                self.apply_theme(theme, cx);
            }
        } else if self.palette_mode == PaletteMode::UiStylePicker {
            if let Some(style) = self
                .filtered_ui_styles()
                .get(self.palette_selected)
                .copied()
            {
                self.preview_ui_style(style, cx);
            }
        } else if self.palette_mode == PaletteMode::FontPicker {
            if let Some(choice) = self.filtered_fonts().get(self.palette_selected).copied() {
                self.ui_font_family = font_choice_family(&choice).map(str::to_string);
                self.apply_font_family_to_editors(cx);
                cx.notify();
            }
        } else if self.palette_mode == PaletteMode::LayoutPicker {
            if let Some(&preset) = LayoutPreset::SELECTABLE.get(self.palette_selected) {
                self.layout = LayoutConfig::from_preset(preset);
                self.sync_layout_visibility();
                cx.notify();
            }
        }
    }

    /// Previews a UI style together with its paired structural layout and built-in color theme.
    fn preview_ui_style(&mut self, style: UiStyle, cx: &mut Context<Self>) {
        self.ui_style = style;
        let recommended = style.recommended_layout();
        self.layout = LayoutConfig::from_preset(recommended);
        if matches!(
            self.layout.terminal,
            super::layout::TerminalSlot::Top | super::layout::TerminalSlot::Right
        ) {
            self.terminal_open = true;
        }
        self.sync_layout_visibility();
        if let Some(theme) = Theme::find_by_name(style.default_theme_name()) {
            self.apply_theme(theme, cx);
        }
        cx.notify();
    }

    fn open_folder_matches(&self) -> Vec<PathBuf> {
        self.palette_folder_matches.clone()
    }

    pub(super) fn refresh_folder_matches(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.palette_mode,
            PaletteMode::OpenFolder
                | PaletteMode::OpenFolderNewWindow
                | PaletteMode::AddFolder
                | PaletteMode::NewAgentWorkspace
                | PaletteMode::SaveAs
        ) {
            return;
        }
        self.palette_folder_gen = self.palette_folder_gen.wrapping_add(1);
        let gen = self.palette_folder_gen;
        let query = self.palette_query.as_str().to_string();
        let workspace_root = self.workspace_dir().map(|p| p.to_path_buf());
        cx.spawn(async move |this, cx| {
            let (dirs, is_dir) = cx
                .background_executor()
                .spawn(async move {
                    let is_dir = !query.trim().is_empty() && expand_folder_query(&query).is_dir();
                    let dirs = workspace::search_directories(&query, workspace_root.as_deref(), 12);
                    (dirs, is_dir)
                })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.palette_folder_gen != gen || !wb.palette_open {
                    return;
                }
                wb.palette_folder_matches = dirs;
                wb.palette_query_is_dir = is_dir;
                if wb.palette_selected >= wb.palette_folder_matches.len() {
                    wb.palette_selected = 0;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn filtered_workspace_roots(&self) -> Vec<PathBuf> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
        self.project_roots()
            .into_iter()
            .filter(|r| q.is_empty() || r.to_string_lossy().to_ascii_lowercase().contains(&q))
            .collect()
    }

    fn filtered_agent_harnesses(&self) -> Vec<workspace::AgentHarness> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
        workspace::AgentHarness::ALL
            .iter()
            .copied()
            .filter(|h| *h != workspace::AgentHarness::Shell)
            .filter(|h| {
                q.is_empty()
                    || h.label().to_ascii_lowercase().contains(&q)
                    || h.program()
                        .is_some_and(|p| p.to_ascii_lowercase().contains(&q))
            })
            .collect()
    }

    fn filtered_move_dirs(&self) -> Vec<(String, PathBuf)> {
        let Some(tree) = &self.file_tree else {
            return Vec::new();
        };
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
        tree.list_dirs(200)
            .into_iter()
            .filter(|(label, _)| q.is_empty() || label.to_ascii_lowercase().contains(&q))
            .take(12)
            .collect()
    }

    pub(super) fn handle_palette_key(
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
                self.scroll_palette_to_selected();
                self.preview_selected_theme(cx);
                cx.notify();
            }
            "down" => {
                let count = self.palette_item_count();
                if count > 0 {
                    self.palette_selected = (self.palette_selected + 1).min(count - 1);
                }
                self.scroll_palette_to_selected();
                self.preview_selected_theme(cx);
                cx.notify();
            }
            "pageup" => {
                self.palette_selected = self.palette_selected.saturating_sub(8);
                self.scroll_palette_to_selected();
                self.preview_selected_theme(cx);
                cx.notify();
            }
            "pagedown" => {
                let count = self.palette_item_count();
                if count > 0 {
                    self.palette_selected = (self.palette_selected + 8).min(count - 1);
                }
                self.scroll_palette_to_selected();
                self.preview_selected_theme(cx);
                cx.notify();
            }
            "tab"
                if matches!(
                    self.palette_mode,
                    PaletteMode::OpenFolder
                        | PaletteMode::OpenFolderNewWindow
                        | PaletteMode::AddFolder
                        | PaletteMode::NewAgentWorkspace
                        | PaletteMode::SaveAs
                ) =>
            {
                let matches = self.open_folder_matches();
                if let Some(chosen) = matches.get(self.palette_selected) {
                    self.palette_query.set_text(format!(
                        "{}{}",
                        chosen.display(),
                        std::path::MAIN_SEPARATOR
                    ));
                    self.palette_selected = 0;
                    self.refresh_folder_matches(cx);
                    cx.notify();
                }
            }
            "enter" => self.confirm_palette_selection(window, cx),
            _ => match self.palette_query.handle_key(event, cx) {
                TextInputOutcome::Changed => {
                    self.palette_selected = 0;
                    self.preview_selected_theme(cx);
                    self.refresh_folder_matches(cx);
                    cx.notify();
                }
                TextInputOutcome::Handled => cx.notify(),
                TextInputOutcome::Escape => self.close_palette(window, cx),
                TextInputOutcome::Enter | TextInputOutcome::EnterBackward => {
                    self.confirm_palette_selection(window, cx);
                }
                TextInputOutcome::Tab | TextInputOutcome::Ignored => {}
            },
        }
    }

    fn filtered_completions(&self) -> Vec<&CompletionItem> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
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
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
        self.symbol_items
            .iter()
            .filter(|s| q.is_empty() || s.name.to_ascii_lowercase().contains(&q))
            .take(12)
            .collect()
    }

    fn filtered_problems(&self) -> Vec<&(PathBuf, Diagnostic)> {
        let q = self.palette_query.as_str().trim().to_ascii_lowercase();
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

    fn filtered_switch_terminals(&self) -> Vec<SwitchTerminalEntry> {
        let standalone_titles: Vec<(usize, String)> = self
            .terminals
            .iter()
            .enumerate()
            .map(|(slot, term)| (slot, term.title().to_string()))
            .collect();
        build_switch_terminal_entries(
            &self.agent_manager,
            &self.agent_terminals,
            &standalone_titles,
            self.active_terminal,
            self.terminal_open,
            self.palette_query.as_str(),
        )
    }

    fn filtered_switch_workspaces(&self) -> Vec<SwitchWorkspaceEntry> {
        build_switch_workspace_entries(&self.agent_manager, self.palette_query.as_str())
    }

    fn activate_switched_terminal(
        &mut self,
        target: SwitchTerminalTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            SwitchTerminalTarget::Agent(agent_id) => {
                self.focus_agent(agent_id, window, cx);
            }
            SwitchTerminalTarget::StandaloneSlot(slot) => {
                if slot < self.terminals.len() {
                    self.active_terminal = slot;
                    self.terminal_open = true;
                    self.focus_terminal(window, cx);
                    cx.notify();
                }
            }
        }
    }

    fn activate_switched_workspace(
        &mut self,
        workspace_id: u64,
        was_in_terminal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_agent_workspace(workspace_id, cx);
        if let Some(agent_id) = self.agent_manager.active_agent_id() {
            let has_live_slot = self
                .agent_terminals
                .get(&agent_id)
                .copied()
                .is_some_and(|slot| slot < self.terminals.len());
            if has_live_slot && (was_in_terminal || self.terminal_open) {
                self.focus_agent(agent_id, window, cx);
            }
        }
    }

    fn palette_item_count(&self) -> usize {
        match self.palette_mode {
            PaletteMode::Commands => self
                .commands
                .search(self.palette_query.as_str())
                .len()
                .min(12),
            PaletteMode::QuickOpen => self.quick_open_matches().len(),
            PaletteMode::GoToLine | PaletteMode::RenameSymbol => 0,
            PaletteMode::GoToSymbol => self.filtered_symbols().len(),
            PaletteMode::Problems => self.filtered_problems().len(),
            PaletteMode::OpenFolder
            | PaletteMode::OpenFolderNewWindow
            | PaletteMode::AddFolder
            | PaletteMode::NewAgentWorkspace
            | PaletteMode::SaveAs => self.open_folder_matches().len(),
            PaletteMode::RemoveFolder => self.filtered_workspace_roots().len(),
            PaletteMode::PickProjectRoot => self.filtered_workspace_roots().len(),
            PaletteMode::PickAgentHarness => self.filtered_agent_harnesses().len(),
            PaletteMode::SwitchTerminal => self.filtered_switch_terminals().len(),
            PaletteMode::SwitchWorkspace => self.filtered_switch_workspaces().len(),
            PaletteMode::MoveToFolder => self.filtered_move_dirs().len(),
            PaletteMode::References => self.reference_items.len().min(12),
            PaletteMode::ThemePicker => self.filtered_themes().len(),
            PaletteMode::UiStylePicker => self.filtered_ui_styles().len(),
            PaletteMode::FontPicker => self.filtered_fonts().len(),
            PaletteMode::LayoutPicker => LayoutPreset::SELECTABLE.len() + 1,
            PaletteMode::GitBranch => self.filtered_branches().len(),
            PaletteMode::GitCreateBranch => 0,
            PaletteMode::FileHistory => self.filtered_history().len(),
            PaletteMode::KeymapPreset => 2,
            PaletteMode::LanguagePicker => 2,
            PaletteMode::WslDistro => self.filtered_wsl_distros().len(),
            PaletteMode::Completion => self.filtered_completions().len(),
        }
    }

    fn confirm_palette_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.palette_mode {
            PaletteMode::Commands => {
                let matches = self.commands.search(self.palette_query.as_str());
                let chosen = matches.get(self.palette_selected).map(|m| m.id.to_string());
                self.close_palette(window, cx);
                if let Some(cmd_id) = chosen {
                    self.execute_command(&cmd_id, window, cx);
                }
            }
            PaletteMode::QuickOpen => {
                let chosen = self
                    .quick_open_matches()
                    .get(self.palette_selected)
                    .map(|(_, path)| path.clone());
                self.close_palette(window, cx);
                if let Some(path) = chosen {
                    self.open_or_focus_file(path, window, cx);
                }
            }
            PaletteMode::GoToLine => {
                let (line, col) = parse_line_col(self.palette_query.as_str());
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
                let new_name = self.palette_query.as_str().trim().to_string();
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
            PaletteMode::OpenFolder
            | PaletteMode::OpenFolderNewWindow
            | PaletteMode::AddFolder
            | PaletteMode::NewAgentWorkspace => {
                let is_agent = self.palette_mode == PaletteMode::NewAgentWorkspace;
                let is_add = self.palette_mode == PaletteMode::AddFolder;
                let is_new_win = self.palette_mode == PaletteMode::OpenFolderNewWindow;
                let expanded = expand_folder_query(self.palette_query.as_str());
                let target = if expanded.is_dir() {
                    Some(expanded)
                } else {
                    self.open_folder_matches()
                        .get(self.palette_selected)
                        .cloned()
                };
                let typed = self.palette_query.as_str().trim().to_string();
                self.close_palette(window, cx);
                match target {
                    Some(dir) if is_agent => self.create_agent_workspace(dir, cx),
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
            PaletteMode::PickAgentHarness => {
                let chosen = self
                    .filtered_agent_harnesses()
                    .get(self.palette_selected)
                    .copied();
                self.close_palette(window, cx);
                if let Some(harness) = chosen {
                    self.begin_agent_launch(harness, window, cx);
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
                let target = expand_folder_query(self.palette_query.as_str());
                let typed = self.palette_query.as_str().trim().to_string();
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
                        self.invalidate_quick_open_index(cx);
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
            PaletteMode::UiStylePicker => {
                let chosen = self
                    .filtered_ui_styles()
                    .get(self.palette_selected)
                    .copied();
                self.confirm_ui_style(chosen, window, cx);
            }
            PaletteMode::FontPicker => {
                let chosen = self.filtered_fonts().get(self.palette_selected).copied();
                self.confirm_font(chosen, window, cx);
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
                let name = self.palette_query.as_str().trim().to_string();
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
            PaletteMode::LanguagePicker => {
                let lang = if self.palette_selected == 0 {
                    crate::i18n::UiLang::En
                } else {
                    crate::i18n::UiLang::Es
                };
                self.close_palette(window, cx);
                self.set_ui_language(lang, cx);
            }
            PaletteMode::WslDistro => {
                if let Some(distro) = self
                    .filtered_wsl_distros()
                    .get(self.palette_selected)
                    .cloned()
                {
                    self.connect_wsl_distro(distro.name, cx);
                } else {
                    self.close_palette(window, cx);
                }
            }
            PaletteMode::SwitchTerminal => {
                let target = self
                    .filtered_switch_terminals()
                    .get(self.palette_selected)
                    .map(|entry| entry.target);
                self.close_palette(window, cx);
                if let Some(target) = target {
                    self.activate_switched_terminal(target, window, cx);
                }
            }
            PaletteMode::SwitchWorkspace => {
                let was_in_terminal = self.input_focus == super::InputFocus::Terminal;
                let ws_id = self
                    .filtered_switch_workspaces()
                    .get(self.palette_selected)
                    .map(|entry| entry.workspace_id);
                self.close_palette(window, cx);
                if let Some(ws_id) = ws_id {
                    self.activate_switched_workspace(ws_id, was_in_terminal, window, cx);
                }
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

    pub(super) fn render_command_palette(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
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
            PaletteMode::NewAgentWorkspace => (
                "New Workspace → ",
                "Type folder path for the agent workspace (Tab to complete, Enter to create)...",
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
                    Some(PendingRootAction::NewTerminal) => {
                        "Select project in which to create the terminal..."
                    }
                    Some(PendingRootAction::LaunchTerminalAgent) => {
                        "Select project in which to launch the terminal..."
                    }
                    Some(PendingRootAction::LaunchAgent) => {
                        "Select workspace in which to launch the agent..."
                    }
                },
            ),
            PaletteMode::PickAgentHarness => (
                "Agent → ",
                "Select which agent to launch (Enter to name and start)...",
            ),
            PaletteMode::SwitchTerminal => (
                "Terminal / Agent → ",
                "Switch terminal or agent (Ctrl+Shift+B)...",
            ),
            PaletteMode::SwitchWorkspace => (
                "Workspace → ",
                "Switch workspace (Ctrl+Shift+W)...",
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
            PaletteMode::UiStylePicker => (
                "UI Style → ",
                "Filter UI styles (Up/Down previews, Enter to apply)...",
            ),
            PaletteMode::FontPicker => (
                "Font → ",
                "Filter fonts (Up/Down previews, Enter to apply)...",
            ),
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
            PaletteMode::KeymapPreset => (
                "",
                self.ui_lang().t(
                    "Select Keybinding Map (Enter to apply)...",
                    "Selecciona el mapa de teclado (Enter para aplicar)...",
                ),
            ),
            PaletteMode::LanguagePicker => (
                "Language → ",
                self.ui_lang().t(
                    "Select display language (English / Español)...",
                    "Selecciona el idioma de la interfaz (English / Español)...",
                ),
            ),
            PaletteMode::WslDistro => (
                "WSL → ",
                "Select a WSL distribution to connect (Enter to browse folders)...",
            ),
            PaletteMode::Completion => ("", "LSP Completions (Enter to insert)..."),
        };
        let mut list = div()
            .id("palette-list")
            .flex()
            .flex_col()
            .max_h(px(380.0))
            .overflow_y_scroll()
            .track_scroll(&self.palette_scroll);

        match self.palette_mode {
            PaletteMode::Commands => {
                let matches = self.commands.search(self.palette_query.as_str());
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
                let matches = self.quick_open_matches();
                if matches.is_empty() && self.quick_open_indexing {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .text_size(px(12.0))
                            .text_color(hsla(t.muted_fg))
                            .child("Indexing workspace files..."),
                    );
                } else {
                    for (idx, (rel, path)) in matches.into_iter().enumerate() {
                        let selected = idx == self.palette_selected;
                        let icon = workspace::icon_for_path(&path, false, false);
                        let (file_name, dir_opt) = split_quick_open_display(&rel);
                        let mut row = div()
                            .id(("palette-file", idx))
                            .px(px(12.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .cursor(CursorStyle::PointingHand)
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
                                    .flex_shrink_0()
                                    .text_size(px(10.0))
                                    .text_color(rgb(icon.color))
                                    .child(icon.badge),
                            )
                            .child(div().flex_shrink_0().child(file_name.to_string()));

                        if let Some(dir) = dir_opt {
                            row = row.child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(dir.to_string()),
                            );
                        }

                        list = list.child(row);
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(12.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
            | PaletteMode::NewAgentWorkspace
            | PaletteMode::SaveAs => {
                let verb = match self.palette_mode {
                    PaletteMode::AddFolder => "add",
                    PaletteMode::NewAgentWorkspace => "create workspace",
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
                if self.palette_mode == PaletteMode::SaveAs {
                    if !self.palette_query.as_str().trim().is_empty() && !self.palette_query_is_dir
                    {
                        list = list.child(
                            div()
                                .px(px(12.0))
                                .py(px(6.0))
                                .text_size(px(12.0))
                                .text_color(rgb(0x89d185))
                                .child(format!(
                                    "Press Enter to save as {}",
                                    self.palette_query.as_str().trim()
                                )),
                        );
                    }
                } else if self.palette_query_is_dir {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(6.0))
                            .text_size(px(12.0))
                            .text_color(rgb(0x89d185))
                            .child(format!(
                                "Press Enter to {verb} {}",
                                self.palette_query.as_str().trim()
                            )),
                    );
                }
                let matches = self.open_folder_matches();
                if matches.is_empty() && !self.palette_query_is_dir {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .text_size(px(12.0))
                            .text_color(hsla(t.muted_fg))
                            .child("No matching directories found."),
                    );
                }
                let palette_mode = self.palette_mode;
                for (idx, dir) in matches.into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let folder_name = dir
                        .file_name()
                        .and_then(|s| s.to_str())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| dir.display().to_string());
                    let parent_display = dir
                        .parent()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    let target_dir = dir.clone();
                    list = list.child(
                        div()
                            .id(("palette-folder", idx))
                            .px(px(12.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .cursor(CursorStyle::PointingHand)
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| match palette_mode {
                                    PaletteMode::SaveAs => {
                                        this.palette_query.set_text(format!(
                                            "{}{}",
                                            target_dir.display(),
                                            std::path::MAIN_SEPARATOR
                                        ));
                                        this.palette_selected = 0;
                                        this.refresh_folder_matches(cx);
                                        cx.notify();
                                    }
                                    PaletteMode::OpenFolderNewWindow => {
                                        this.close_palette(w, cx);
                                        if let Err(err) = spawn_new_window(Some(&target_dir)) {
                                            this.notice = Some(err);
                                        } else {
                                            this.notice = Some(format!(
                                                "Opened {} in new window",
                                                target_dir.display()
                                            ));
                                        }
                                        cx.notify();
                                    }
                                    PaletteMode::AddFolder => {
                                        this.close_palette(w, cx);
                                        this.add_workspace_folder(target_dir.clone(), w, cx);
                                    }
                                    PaletteMode::NewAgentWorkspace => {
                                        this.close_palette(w, cx);
                                        this.create_agent_workspace(target_dir.clone(), cx);
                                    }
                                    _ => {
                                        this.close_palette(w, cx);
                                        this.open_workspace(target_dir.clone(), w, cx);
                                    }
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .w(px(16.0))
                                            .text_size(px(12.0))
                                            .text_color(hsla(t.muted_fg))
                                            .child(icons::icon(icons::CHEVRON_RIGHT, 12.0)),
                                    )
                                    .child(folder_name),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(parent_display),
                            ),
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(12.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
                    let workspace = self
                        .agent_manager
                        .workspaces()
                        .iter()
                        .find(|ws| ws.cwd == root_path)
                        .cloned();
                    let name = workspace
                        .as_ref()
                        .map(|ws| ws.name.clone())
                        .unwrap_or_else(|| {
                            root_path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("workspace")
                                .to_string()
                        });
                    let terminal_count = workspace
                        .as_ref()
                        .map(|ws| {
                            terminal_tab_slots(
                                &self.agent_terminals,
                                self.agent_manager.agents(),
                                Some(ws.id),
                                self.terminals.len(),
                            )
                            .len()
                        })
                        .unwrap_or(0);
                    let full_str = if terminal_count > 0 {
                        format!(
                            "{} · {terminal_count} terminal{}",
                            root_path.display(),
                            if terminal_count == 1 { "" } else { "s" }
                        )
                    } else {
                        root_path.display().to_string()
                    };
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(12.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
            PaletteMode::PickAgentHarness => {
                let harnesses = self.filtered_agent_harnesses();
                if harnesses.is_empty() {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .text_size(px(12.0))
                            .text_color(hsla(t.muted_fg))
                            .child("No matching agents"),
                    );
                }
                for (idx, harness) in harnesses.into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let label = harness.label();
                    let detail = harness.program().unwrap_or("shell");
                    list = list.child(
                        div()
                            .id(("palette-agent-harness", idx))
                            .h(px(30.0))
                            .px(px(12.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor(CursorStyle::PointingHand)
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(12.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    this.close_palette(w, cx);
                                    this.begin_agent_launch(harness, w, cx);
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        crate::icons::icon(crate::icons::AGENTS, 13.0)
                                            .text_color(tokens.accent),
                                    )
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(detail),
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(12.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(12.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
            PaletteMode::UiStylePicker => {
                const MAX_VISIBLE_STYLES: usize = 10;
                let active_id = self.ui_style_before_preview.unwrap_or(self.ui_style);
                let styles = self.filtered_ui_styles();
                let start = if self.palette_selected >= MAX_VISIBLE_STYLES {
                    self.palette_selected + 1 - MAX_VISIBLE_STYLES
                } else {
                    0
                };
                for (idx, style) in styles
                    .into_iter()
                    .enumerate()
                    .skip(start)
                    .take(MAX_VISIBLE_STYLES)
                {
                    let selected = idx == self.palette_selected;
                    let is_active = style == active_id;
                    let swatches = style.swatch_colors();
                    list = list.child(
                        div()
                            .id(("palette-ui-style", idx))
                            .px(px(12.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .rounded(px(metrics.control_radius))
                            .cursor(CursorStyle::PointingHand)
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    this.confirm_ui_style(Some(style), w, cx);
                                }),
                            )
                            .child(div().flex().items_center().gap(px(3.0)).children(
                                swatches.into_iter().map(|c| {
                                    div()
                                        .w(px(12.0))
                                        .h(px(12.0))
                                        .rounded(px(3.0))
                                        .bg(c)
                                        .border_1()
                                        .border_color(tokens.border_subtle)
                                }),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(if selected {
                                                tokens.selected_fg
                                            } else {
                                                tokens.fg_primary
                                            })
                                            .child(style.name()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(if selected {
                                                tokens.selected_fg
                                            } else {
                                                tokens.fg_secondary
                                            })
                                            .child(style.description()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(if selected {
                                        tokens.selected_fg
                                    } else if is_active {
                                        tokens.accent
                                    } else {
                                        tokens.fg_secondary
                                    })
                                    .child(if is_active { "● Active" } else { "" }),
                            ),
                    );
                }
            }
            PaletteMode::FontPicker => {
                const MAX_VISIBLE_FONTS: usize = 10;
                let active_family = self
                    .font_before_preview
                    .as_ref()
                    .unwrap_or(&self.ui_font_family)
                    .clone();
                let start = if self.palette_selected >= MAX_VISIBLE_FONTS {
                    self.palette_selected + 1 - MAX_VISIBLE_FONTS
                } else {
                    0
                };
                for (idx, choice) in self
                    .filtered_fonts()
                    .into_iter()
                    .enumerate()
                    .skip(start)
                    .take(MAX_VISIBLE_FONTS)
                {
                    let selected = idx == self.palette_selected;
                    let family = font_choice_family(&choice);
                    let is_active = family == active_family.as_deref();
                    let mut name_el = div().text_size(px(13.0)).child(choice.name);
                    if let Some(spec) = family {
                        let (base_family, italic) = split_font_spec(spec);
                        if !base_family.is_empty() {
                            name_el = name_el.font_family(base_family);
                        }
                        if italic {
                            name_el = name_el.italic();
                        }
                    }
                    list = list.child(
                        div()
                            .id(("palette-font", idx))
                            .px(px(12.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .cursor(CursorStyle::PointingHand)
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                tokens.fg_primary
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    this.confirm_font(Some(choice), w, cx);
                                }),
                            )
                            .child(name_el)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .text_size(px(11.0))
                                    .child(
                                        div()
                                            .text_color(if selected {
                                                tokens.selected_fg
                                            } else {
                                                tokens.fg_secondary
                                            })
                                            .child(choice.category),
                                    )
                                    .child(
                                        div()
                                            .w(px(60.0))
                                            .text_color(if selected {
                                                tokens.selected_fg
                                            } else {
                                                tokens.accent
                                            })
                                            .child(if is_active { "● Active" } else { "" }),
                                    ),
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
                        .rounded(px(metrics.control_radius))
                        .cursor(CursorStyle::PointingHand)
                        .bg(if self.palette_selected == custom_idx {
                            tokens.selected_bg
                        } else {
                            tokens.surface_elevated
                        })
                        .hover(|s| s.bg(tokens.hover_bg))
                        .text_size(px(13.0))
                        .text_color(tokens.accent)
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(12.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
            PaletteMode::LanguagePicker => {
                let current_lang = self.ui_lang();
                let langs = [
                    (crate::i18n::UiLang::En, "English (en)"),
                    (crate::i18n::UiLang::Es, "Español (es)"),
                ];
                for (idx, (lang, label)) in langs.into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let active_mark = if current_lang == lang {
                        current_lang.t("active", "activo")
                    } else {
                        ""
                    };
                    list = list.child(
                        div()
                            .id(("palette-lang", idx))
                            .px(px(12.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor(CursorStyle::PointingHand)
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    this.close_palette(w, cx);
                                    this.set_ui_language(lang, cx);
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
            PaletteMode::WslDistro => {
                if self.wsl_distros_loading {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .text_size(px(12.0))
                            .text_color(hsla(t.muted_fg))
                            .child("Loading WSL distributions..."),
                    );
                } else if let Some(err) = &self.wsl_distros_error {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .text_size(px(12.0))
                            .text_color(hsla(t.muted_fg))
                            .child(err.clone()),
                    );
                } else {
                    let distros = self.filtered_wsl_distros();
                    if distros.is_empty() {
                        list = list.child(
                            div()
                                .px(px(12.0))
                                .py(px(8.0))
                                .text_size(px(12.0))
                                .text_color(hsla(t.muted_fg))
                                .child("No matching WSL distributions"),
                        );
                    } else {
                        for (idx, distro) in distros.into_iter().enumerate() {
                            let selected = idx == self.palette_selected;
                            let name = distro.name.clone();
                            let title = if distro.is_default {
                                format!("{} (default)", distro.name)
                            } else {
                                distro.name.clone()
                            };
                            let meta = format!("{} • WSL {}", distro.state, distro.version);
                            list = list.child(
                                div()
                                    .id(("palette-wsl", idx))
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .cursor(CursorStyle::PointingHand)
                                    .rounded(px(metrics.control_radius))
                                    .bg(if selected {
                                        tokens.selected_bg
                                    } else {
                                        tokens.surface_elevated
                                    })
                                    .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                                    .text_size(px(13.0))
                                    .text_color(if selected {
                                        tokens.selected_fg
                                    } else {
                                        hsla(t.editor_fg)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _e, _w, cx| {
                                            this.connect_wsl_distro(name.clone(), cx);
                                        }),
                                    )
                                    .child(title)
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(hsla(t.muted_fg))
                                            .child(meta),
                                    ),
                            );
                        }
                    }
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
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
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
            PaletteMode::SwitchTerminal => {
                let entries = self.filtered_switch_terminals();
                if entries.is_empty() {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(10.0))
                            .text_size(px(12.0))
                            .text_color(hsla(t.muted_fg))
                            .child("No open terminals or agents"),
                    );
                }
                for (idx, entry) in entries.into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let target = entry.target;
                    let mut meta_parts: Vec<String> = Vec::new();
                    meta_parts.push(entry.harness_label.to_string());
                    if let Some(ws) = &entry.workspace_name {
                        meta_parts.push(ws.clone());
                    }
                    if let Some(status) = entry.status_label {
                        meta_parts.push(status.to_string());
                    }
                    if entry.is_active {
                        meta_parts.push("active".to_string());
                    }
                    let detail = meta_parts.join(" · ");
                    list = list.child(
                        div()
                            .id(("palette-switch-term", idx))
                            .px(px(12.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .cursor(CursorStyle::PointingHand)
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    this.close_palette(w, cx);
                                    this.activate_switched_terminal(target, w, cx);
                                }),
                            )
                            .child(entry.name)
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(hsla(t.muted_fg))
                                    .child(detail),
                            ),
                    );
                }
            }
            PaletteMode::SwitchWorkspace => {
                let entries = self.filtered_switch_workspaces();
                if entries.is_empty() {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(10.0))
                            .text_size(px(12.0))
                            .text_color(hsla(t.muted_fg))
                            .child("No workspaces"),
                    );
                }
                for (idx, entry) in entries.into_iter().enumerate() {
                    let selected = idx == self.palette_selected;
                    let ws_id = entry.workspace_id;
                    let sessions_label = if entry.session_count == 1 {
                        "1 session".to_string()
                    } else {
                        format!("{} sessions", entry.session_count)
                    };
                    let mut detail_parts = vec![
                        sessions_label,
                        entry.cwd.to_string_lossy().into_owned(),
                    ];
                    if entry.is_active {
                        detail_parts.push("active".to_string());
                    }
                    let detail = detail_parts.join(" · ");
                    list = list.child(
                        div()
                            .id(("palette-switch-ws", idx))
                            .px(px(12.0))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .cursor(CursorStyle::PointingHand)
                            .rounded(px(metrics.control_radius))
                            .bg(if selected {
                                tokens.selected_bg
                            } else {
                                tokens.surface_elevated
                            })
                            .hover(|s| if selected { s } else { s.bg(tokens.hover_bg) })
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                hsla(t.editor_fg)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    let was_in_terminal =
                                        this.input_focus == super::InputFocus::Terminal;
                                    this.close_palette(w, cx);
                                    this.activate_switched_workspace(
                                        ws_id,
                                        was_in_terminal,
                                        w,
                                        cx,
                                    );
                                }),
                            )
                            .child(entry.name)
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

        let mut input_row = div()
            .m(px(8.0))
            .px(px(10.0))
            .py(px(6.0))
            .flex()
            .items_center()
            .rounded(px(metrics.control_radius))
            .bg(tokens.input_bg)
            .text_size(px(13.0))
            .cursor(CursorStyle::IBeam);
        if !prefix.is_empty() && !self.palette_query.is_empty() {
            input_row = input_row.child(
                div()
                    .flex_shrink_0()
                    .text_color(hsla(t.muted_fg))
                    .child(prefix),
            );
        }
        input_row = input_row.child(div().flex_1().overflow_hidden().child(
            self.palette_query.render_inline(
                true,
                placeholder,
                hsla(t.editor_fg),
                hsla(t.muted_fg),
                hsla(t.selection_bg),
                hsla(t.editor_fg),
            ),
        ));

        div()
            .id("palette-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .bg(tokens.backdrop)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, w, cx| {
                    cx.stop_propagation();
                    this.close_palette(w, cx);
                }),
            )
            .child(
                div()
                    .absolute()
                    .top(px(40.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("palette-modal")
                            .w(px(560.0))
                            .bg(tokens.surface_elevated)
                            .rounded(px(metrics.overlay_radius))
                            .border_1()
                            .border_color(tokens.border_strong)
                            .shadow(crate::theme::overlay_shadow(tokens.is_light))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_this, _e, _w, cx| {
                                    cx.stop_propagation();
                                }),
                            )
                            .child(input_row)
                            .child(list),
                    ),
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SwitchTerminalTarget {
    Agent(u64),
    StandaloneSlot(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SwitchTerminalEntry {
    target: SwitchTerminalTarget,
    name: String,
    workspace_name: Option<String>,
    harness_label: &'static str,
    status_label: Option<&'static str>,
    is_active: bool,
    is_active_workspace: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SwitchWorkspaceEntry {
    workspace_id: u64,
    name: String,
    cwd: PathBuf,
    session_count: usize,
    is_active: bool,
}

fn build_switch_terminal_entries(
    agent_manager: &workspace::AgentManagerState,
    agent_terminals: &std::collections::HashMap<u64, usize>,
    standalone_titles: &[(usize, String)],
    active_terminal: usize,
    terminal_open: bool,
    query: &str,
) -> Vec<SwitchTerminalEntry> {
    let q = query.trim().to_ascii_lowercase();
    let active_ws_id = agent_manager.active_workspace_id();
    let active_agent_id = agent_manager.active_agent_id();

    let mut entries: Vec<SwitchTerminalEntry> = Vec::new();
    for agent in agent_manager.agents() {
        let workspace_name = agent_manager
            .workspaces()
            .iter()
            .find(|ws| ws.id == agent.workspace_id)
            .map(|ws| ws.name.clone());
        let harness_label = agent.harness.label();
        let status_label = Some(match agent.status {
            workspace::AgentStatus::Working => "working",
            workspace::AgentStatus::Blocked => "blocked",
            workspace::AgentStatus::Idle => "idle",
            workspace::AgentStatus::Done => "done",
            workspace::AgentStatus::Failed => "failed",
        });
        let is_active = active_agent_id == Some(agent.id);
        let is_active_workspace = active_ws_id == Some(agent.workspace_id);
        entries.push(SwitchTerminalEntry {
            target: SwitchTerminalTarget::Agent(agent.id),
            name: agent.name.clone(),
            workspace_name,
            harness_label,
            status_label,
            is_active,
            is_active_workspace,
        });
    }

    // Active workspace's sessions come first, preserving relative order.
    entries.sort_by_key(|e| !e.is_active_workspace);

    for (slot, title) in standalone_titles {
        if agent_terminals.values().any(|&mapped| mapped == *slot) {
            continue;
        }
        let name = if title.trim().is_empty() {
            format!("Terminal #{}", slot + 1)
        } else {
            title.clone()
        };
        entries.push(SwitchTerminalEntry {
            target: SwitchTerminalTarget::StandaloneSlot(*slot),
            name,
            workspace_name: None,
            harness_label: "Terminal",
            status_label: None,
            is_active: terminal_open && active_terminal == *slot,
            is_active_workspace: false,
        });
    }

    if q.is_empty() {
        return entries;
    }

    entries
        .into_iter()
        .filter(|e| {
            e.name.to_ascii_lowercase().contains(&q)
                || e.harness_label.to_ascii_lowercase().contains(&q)
                || e.workspace_name
                    .as_deref()
                    .is_some_and(|w| w.to_ascii_lowercase().contains(&q))
                || e.status_label
                    .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
        })
        .collect()
}

fn build_switch_workspace_entries(
    agent_manager: &workspace::AgentManagerState,
    query: &str,
) -> Vec<SwitchWorkspaceEntry> {
    let q = query.trim().to_ascii_lowercase();
    let active_ws_id = agent_manager.active_workspace_id();
    agent_manager
        .workspaces()
        .iter()
        .filter(|ws| {
            q.is_empty()
                || ws.name.to_ascii_lowercase().contains(&q)
                || ws.cwd.to_string_lossy().to_ascii_lowercase().contains(&q)
        })
        .map(|ws| SwitchWorkspaceEntry {
            workspace_id: ws.id,
            name: ws.name.clone(),
            cwd: ws.cwd.clone(),
            session_count: agent_manager
                .agents()
                .iter()
                .filter(|a| a.workspace_id == ws.id)
                .count(),
            is_active: active_ws_id == Some(ws.id),
        })
        .collect()
}

/// Splits a workspace-relative path into `(file_name, Option<dir_path>)` so
/// Quick Open displays the filename first and its parent directory after.
fn split_quick_open_display(rel: &str) -> (&str, Option<&str>) {
    match rel.rfind(['/', '\\']) {
        Some(idx) => {
            let dir = &rel[..idx];
            let name = &rel[idx + 1..];
            if dir.is_empty() {
                (name, None)
            } else {
                (name, Some(dir))
            }
        }
        None => (rel, None),
    }
}

#[cfg(test)]
fn scan_folder_matches(query_str: &str) -> Vec<PathBuf> {
    workspace::search_directories(query_str, None, 12)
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

#[cfg(test)]
mod tests {
    use std::path::{Path, MAIN_SEPARATOR};

    use super::*;

    /// Fresh fixture directory under the system temp dir, unique per test name.
    fn fixture(name: &str) -> PathBuf {
        let base =
            std::env::temp_dir().join(format!("fastide-palette-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("create fixture dir");
        base
    }

    /// Folder-picker query for `fragment` inside `dir`.
    fn query(dir: &Path, fragment: &str) -> String {
        format!("{}{}{fragment}", dir.display(), MAIN_SEPARATOR)
    }

    #[test]
    fn scan_folder_matches_lists_only_directories_for_a_directory_query() {
        let base = fixture("list");
        for dir in ["alpha", "beta"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
        }
        std::fs::write(base.join("notes.txt"), "x").unwrap();

        let matches = scan_folder_matches(&query(&base, ""));
        assert_eq!(matches, vec![base.join("alpha"), base.join("beta")]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_folder_matches_filters_by_case_insensitive_prefix_and_skips_files() {
        let base = fixture("prefix");
        for dir in ["Alpha", "alpine", "beta"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
        }
        std::fs::write(base.join("alpha.txt"), "x").unwrap();

        let matches = scan_folder_matches(&query(&base, "AL"));
        assert_eq!(matches, vec![base.join("Alpha"), base.join("alpine")]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_folder_matches_truncates_to_twelve_sorted_entries() {
        let base = fixture("truncate");
        for i in 0..15 {
            std::fs::create_dir_all(base.join(format!("dir{i:02}"))).unwrap();
        }

        let names: Vec<String> = scan_folder_matches(&query(&base, "dir"))
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names.len(), 12);
        assert_eq!(names.first().map(String::as_str), Some("dir00"));
        assert_eq!(names.last().map(String::as_str), Some("dir11"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_folder_matches_returns_empty_when_parent_is_missing() {
        let base = fixture("missing");
        let matches = scan_folder_matches(&query(&base.join("no-such-parent"), "child"));
        assert!(matches.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parse_line_col_reads_line_and_optional_column() {
        assert_eq!(parse_line_col("42"), (Some(42), 1));
        assert_eq!(parse_line_col("12:4"), (Some(12), 4));
        assert_eq!(parse_line_col(":7"), (Some(7), 1));
        assert_eq!(parse_line_col(" 9:x "), (Some(9), 1));
        assert_eq!(parse_line_col("abc"), (None, 1));
    }

    #[test]
    fn split_quick_open_display_handles_unix_windows_and_root_paths() {
        assert_eq!(
            split_quick_open_display("crates/app/src/workbench/palette.rs"),
            ("palette.rs", Some("crates/app/src/workbench"))
        );
        assert_eq!(
            split_quick_open_display(r"crates\app\src\main.rs"),
            ("main.rs", Some(r"crates\app\src"))
        );
        assert_eq!(split_quick_open_display("Cargo.toml"), ("Cargo.toml", None));
    }

    #[test]
    fn switch_terminal_entries_prioritize_active_workspace_and_dedupe_agent_slots() {
        let mut mgr = workspace::AgentManagerState::new();
        let ws_a = mgr.create_workspace("alpha", PathBuf::from("/tmp/alpha"));
        let ws_b = mgr.create_workspace("beta", PathBuf::from("/tmp/beta"));
        let a1 = mgr.add_agent(ws_a, workspace::AgentHarness::Shell, PathBuf::from("/tmp/alpha"));
        mgr.rename_agent(a1, "api");
        let b1 = mgr.add_agent(ws_b, workspace::AgentHarness::Claude, PathBuf::from("/tmp/beta"));
        mgr.rename_agent(b1, "bot");
        mgr.select_workspace(ws_a);
        mgr.select_agent(a1);

        let mut agent_terminals = std::collections::HashMap::new();
        agent_terminals.insert(a1, 0);
        agent_terminals.insert(b1, 1);
        let standalone = vec![
            (0, "api".to_string()),
            (1, "bot".to_string()),
            (2, "scratch".to_string()),
        ];

        let all = build_switch_terminal_entries(&mgr, &agent_terminals, &standalone, 0, true, "");
        assert_eq!(all.len(), 3);
        // Active workspace (alpha) first, then beta, then standalone slot 2 (slots 0 & 1 deduped).
        assert_eq!(all[0].target, SwitchTerminalTarget::Agent(a1));
        assert!(all[0].is_active);
        assert_eq!(all[1].target, SwitchTerminalTarget::Agent(b1));
        assert_eq!(all[2].target, SwitchTerminalTarget::StandaloneSlot(2));
        assert_eq!(all[2].name, "scratch");

        // Filter by workspace name or harness.
        let filtered =
            build_switch_terminal_entries(&mgr, &agent_terminals, &standalone, 0, true, "claude");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].target, SwitchTerminalTarget::Agent(b1));
    }

    #[test]
    fn switch_workspace_entries_lists_and_filters_workspaces() {
        let mut mgr = workspace::AgentManagerState::new();
        let ws_a = mgr.create_workspace("alpha", PathBuf::from("/work/alpha"));
        let ws_b = mgr.create_workspace("beta", PathBuf::from("/work/beta"));
        mgr.add_agent(ws_a, workspace::AgentHarness::Shell, PathBuf::from("/work/alpha"));
        mgr.add_agent(ws_a, workspace::AgentHarness::Pi, PathBuf::from("/work/alpha"));
        mgr.select_workspace(ws_b);

        let all = build_switch_workspace_entries(&mgr, "");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].name, "alpha");
        assert_eq!(all[0].session_count, 2);
        assert!(!all[0].is_active);
        assert_eq!(all[1].name, "beta");
        assert_eq!(all[1].session_count, 0);
        assert!(all[1].is_active);

        let filtered = build_switch_workspace_entries(&mgr, "alp");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].workspace_id, ws_a);
    }
}
