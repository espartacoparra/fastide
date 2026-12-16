use gpui::{
    div, px, Context, CursorStyle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Styled, Window,
};

use crate::icons;

use super::Workbench;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CloseConfirmAction {
    Tab(usize),
    AllTabs,
    Window,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CloseConfirmChoice {
    Save,
    DontSave,
    Cancel,
}

#[derive(Debug, Clone)]
pub(super) struct CloseConfirmDialog {
    pub(super) action: CloseConfirmAction,
    pub(super) dirty_names: Vec<String>,
    pub(super) can_save_all: bool,
    pub(super) selected: usize,
}

impl CloseConfirmDialog {
    pub(super) fn new(
        action: CloseConfirmAction,
        dirty_names: Vec<String>,
        can_save_all: bool,
    ) -> Self {
        Self {
            action,
            dirty_names,
            can_save_all,
            selected: 0,
        }
    }

    pub(super) fn choices(&self) -> Vec<CloseConfirmChoice> {
        if self.can_save_all {
            vec![
                CloseConfirmChoice::Save,
                CloseConfirmChoice::DontSave,
                CloseConfirmChoice::Cancel,
            ]
        } else {
            vec![CloseConfirmChoice::DontSave, CloseConfirmChoice::Cancel]
        }
    }

    pub(super) fn selected_choice(&self) -> CloseConfirmChoice {
        let choices = self.choices();
        choices
            .get(self.selected)
            .copied()
            .unwrap_or(CloseConfirmChoice::Cancel)
    }

    pub(super) fn select_next(&mut self) {
        let len = self.choices().len();
        if len > 0 {
            self.selected = (self.selected + 1) % len;
        }
    }

    pub(super) fn select_prev(&mut self) {
        let len = self.choices().len();
        if len > 0 {
            self.selected = (self.selected + len - 1) % len;
        }
    }

    pub(super) fn headline(&self) -> String {
        if self.dirty_names.len() == 1 {
            format!(
                "Do you want to save the changes you made to {}?",
                self.dirty_names[0]
            )
        } else {
            format!(
                "Do you want to save the changes to {} unsaved files?",
                self.dirty_names.len()
            )
        }
    }

    pub(super) fn detail(&self) -> &'static str {
        if self.can_save_all {
            "Your changes will be lost if you don't save them."
        } else {
            "At least one untitled file has no path on disk yet. Closing without saving will discard your changes."
        }
    }
}

impl Workbench {
    pub(super) fn request_close_tab(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if idx >= self.tabs.len() {
            return;
        }
        let (is_dirty, title, has_path) = {
            let view = self.tabs[idx].read(cx);
            (view.is_dirty(), view.title(), view.file_path().is_some())
        };
        if !is_dirty {
            self.force_close_tab(idx, window, cx);
            return;
        }
        self.open_close_confirm(
            CloseConfirmDialog::new(CloseConfirmAction::Tab(idx), vec![title], has_path),
            window,
            cx,
        );
    }

    pub(super) fn request_close_all_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirty: Vec<(String, bool)> = self
            .tabs
            .iter()
            .filter_map(|editor| {
                let view = editor.read(cx);
                view.is_dirty()
                    .then(|| (view.title(), view.file_path().is_some()))
            })
            .collect();
        if dirty.is_empty() {
            self.force_close_all_tabs(window, cx);
            return;
        }
        let can_save_all = dirty.iter().all(|(_, has_path)| *has_path);
        let names = dirty.into_iter().map(|(name, _)| name).collect();
        self.open_close_confirm(
            CloseConfirmDialog::new(CloseConfirmAction::AllTabs, names, can_save_all),
            window,
            cx,
        );
    }

    fn prepare_for_window_close(&mut self, cx: &mut Context<Self>) {
        self.save_session(cx);
        self.terminals.clear();
        self.terminal_open = false;
        self.lsp_clients.clear();
        self.watchers.clear();
    }

    /// Called by the platform window-close hook. Returns `true` when the window
    /// may close immediately, or `false` after opening the confirmation modal.
    pub(super) fn request_close_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.allow_window_close {
            if !self.launch_pending_update_if_any(cx) {
                return false;
            }
            self.prepare_for_window_close(cx);
            if cx.windows().len() <= 1 {
                cx.quit();
            }
            return true;
        }
        let dirty: Vec<(String, bool)> = self
            .tabs
            .iter()
            .filter_map(|editor| {
                let view = editor.read(cx);
                view.is_dirty()
                    .then(|| (view.title(), view.file_path().is_some()))
            })
            .collect();
        if dirty.is_empty() {
            if !self.launch_pending_update_if_any(cx) {
                return false;
            }
            self.prepare_for_window_close(cx);
            if cx.windows().len() <= 1 {
                cx.quit();
            }
            return true;
        }
        let can_save_all = dirty.iter().all(|(_, has_path)| *has_path);
        let names = dirty.into_iter().map(|(name, _)| name).collect();
        self.open_close_confirm(
            CloseConfirmDialog::new(CloseConfirmAction::Window, names, can_save_all),
            window,
            cx,
        );
        false
    }

    fn open_close_confirm(
        &mut self,
        dialog: CloseConfirmDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_menu = None;
        self.palette_open = false;
        self.close_confirm = Some(dialog);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn handle_close_confirm_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        match key {
            "escape" => {
                self.apply_close_confirm(CloseConfirmChoice::Cancel, window, cx);
            }
            "enter" => {
                if let Some(choice) = self.close_confirm.as_ref().map(|d| d.selected_choice()) {
                    self.apply_close_confirm(choice, window, cx);
                }
            }
            "left" => {
                if let Some(dialog) = &mut self.close_confirm {
                    dialog.select_prev();
                    cx.notify();
                }
            }
            "right" => {
                if let Some(dialog) = &mut self.close_confirm {
                    dialog.select_next();
                    cx.notify();
                }
            }
            "tab" => {
                if let Some(dialog) = &mut self.close_confirm {
                    if event.keystroke.modifiers.shift {
                        dialog.select_prev();
                    } else {
                        dialog.select_next();
                    }
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    pub(super) fn apply_close_confirm(
        &mut self,
        choice: CloseConfirmChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.close_confirm.take() else {
            return;
        };

        match choice {
            CloseConfirmChoice::Cancel => {
                self.cancel_pending_update();
                self.focus_active_editor(window, cx);
                cx.notify();
            }
            CloseConfirmChoice::DontSave => match dialog.action {
                CloseConfirmAction::Tab(idx) => self.force_close_tab(idx, window, cx),
                CloseConfirmAction::AllTabs => self.force_close_all_tabs(window, cx),
                CloseConfirmAction::Window => {
                    if !self.launch_pending_update_if_any(cx) {
                        return;
                    }
                    self.allow_window_close = true;
                    self.prepare_for_window_close(cx);
                    window.remove_window();
                    if cx.windows().len() <= 1 {
                        cx.quit();
                    }
                }
            },
            CloseConfirmChoice::Save => {
                let all_saved = match dialog.action {
                    CloseConfirmAction::Tab(idx) => self.save_editor_tab(idx, window, cx),
                    CloseConfirmAction::AllTabs | CloseConfirmAction::Window => {
                        let mut ok = true;
                        for idx in 0..self.tabs.len() {
                            if self.tabs[idx].read(cx).is_dirty()
                                && !self.save_editor_tab(idx, window, cx)
                            {
                                ok = false;
                            }
                        }
                        ok
                    }
                };

                if !all_saved {
                    self.cancel_pending_update();
                    self.notice =
                        Some("Could not save changes — kept unsaved file open".to_string());
                    self.focus_active_editor(window, cx);
                    cx.notify();
                    return;
                }

                match dialog.action {
                    CloseConfirmAction::Tab(idx) => self.force_close_tab(idx, window, cx),
                    CloseConfirmAction::AllTabs => self.force_close_all_tabs(window, cx),
                    CloseConfirmAction::Window => {
                        if !self.launch_pending_update_if_any(cx) {
                            return;
                        }
                        self.allow_window_close = true;
                        self.prepare_for_window_close(cx);
                        window.remove_window();
                        if cx.windows().len() <= 1 {
                            cx.quit();
                        }
                    }
                }
            }
        }
    }

    pub(super) fn render_close_confirm_dialog(
        &self,
        dialog: &CloseConfirmDialog,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();

        let choices = dialog.choices();
        let selected_choice = dialog.selected_choice();
        let headline = dialog.headline();
        let detail = dialog.detail();

        let mut file_list = div();
        if dialog.dirty_names.len() > 1 {
            let mut list = div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(metrics.control_radius))
                .bg(tokens.input_bg)
                .border_1()
                .border_color(tokens.border_subtle)
                .text_size(px(12.0))
                .text_color(tokens.fg_primary);
            for name in dialog.dirty_names.iter().take(6) {
                list = list.child(format!("● {name}"));
            }
            if dialog.dirty_names.len() > 6 {
                list = list.child(
                    div()
                        .text_color(tokens.fg_muted)
                        .child(format!("… and {} more", dialog.dirty_names.len() - 6)),
                );
            }
            file_list = list;
        }

        let mut buttons_row = div()
            .w_full()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .pt(px(8.0));

        for choice in choices {
            let is_selected = choice == selected_choice;
            // Selected button shows a focus ring (fg_primary border); the rest
            // carry their role color on the border so roles stay distinct.
            let (id, label, bg, fg, border) = match choice {
                CloseConfirmChoice::Save => (
                    "close-confirm-save",
                    "Save",
                    tokens.accent,
                    tokens.accent_fg,
                    if is_selected {
                        tokens.fg_primary
                    } else {
                        tokens.accent
                    },
                ),
                CloseConfirmChoice::DontSave => (
                    "close-confirm-dont-save",
                    "Don't Save",
                    tokens.danger,
                    tokens.accent_fg,
                    if is_selected {
                        tokens.fg_primary
                    } else {
                        tokens.danger
                    },
                ),
                CloseConfirmChoice::Cancel => (
                    "close-confirm-cancel",
                    "Cancel",
                    if is_selected {
                        tokens.hover_bg
                    } else {
                        tokens.surface_elevated
                    },
                    tokens.fg_primary,
                    if is_selected {
                        tokens.accent
                    } else {
                        tokens.border_subtle
                    },
                ),
            };

            buttons_row = buttons_row.child(
                div()
                    .id(id)
                    .px(px(14.0))
                    .py(px(6.0))
                    .rounded(px(metrics.control_radius))
                    .cursor(CursorStyle::PointingHand)
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .text_size(px(12.0))
                    .text_color(fg)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| {
                            cx.stop_propagation();
                            this.apply_close_confirm(choice, w, cx);
                        }),
                    )
                    .child(label),
            );
        }

        div()
            .id("close-confirm-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .bg(tokens.backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, w, cx| {
                    cx.stop_propagation();
                    this.apply_close_confirm(CloseConfirmChoice::Cancel, w, cx);
                }),
            )
            .child(
                div()
                    .id("close-confirm-modal")
                    .w(px(460.0))
                    .p(px(20.0))
                    .bg(tokens.surface_elevated)
                    .rounded(px(metrics.overlay_radius))
                    .border_1()
                    .border_color(tokens.border_strong)
                    .shadow(crate::theme::overlay_shadow(tokens.is_light))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .text_color(tokens.warning)
                                    .child(icons::icon(icons::WARNING, 20.0)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(14.0))
                                    .text_color(tokens.fg_primary)
                                    .child(headline),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(tokens.fg_muted)
                            .child(detail),
                    )
                    .child(file_list)
                    .child(buttons_row),
            )
    }
}

impl Drop for Workbench {
    fn drop(&mut self) {
        self.terminals.clear();
        self.lsp_clients.clear();
        self.watchers.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_saved_file_offers_save_dont_save_cancel() {
        let mut dialog = CloseConfirmDialog::new(
            CloseConfirmAction::Tab(0),
            vec!["main.rs".to_string()],
            true,
        );
        assert_eq!(
            dialog.choices(),
            vec![
                CloseConfirmChoice::Save,
                CloseConfirmChoice::DontSave,
                CloseConfirmChoice::Cancel,
            ]
        );
        assert_eq!(dialog.selected_choice(), CloseConfirmChoice::Save);
        assert_eq!(
            dialog.headline(),
            "Do you want to save the changes you made to main.rs?"
        );

        dialog.select_next();
        assert_eq!(dialog.selected_choice(), CloseConfirmChoice::DontSave);
        dialog.select_next();
        assert_eq!(dialog.selected_choice(), CloseConfirmChoice::Cancel);
        dialog.select_next();
        assert_eq!(dialog.selected_choice(), CloseConfirmChoice::Save);

        dialog.select_prev();
        assert_eq!(dialog.selected_choice(), CloseConfirmChoice::Cancel);
    }

    #[test]
    fn untitled_file_omits_save_choice() {
        let mut dialog = CloseConfirmDialog::new(
            CloseConfirmAction::Tab(2),
            vec!["Untitled".to_string()],
            false,
        );
        assert_eq!(
            dialog.choices(),
            vec![CloseConfirmChoice::DontSave, CloseConfirmChoice::Cancel]
        );
        assert_eq!(dialog.selected_choice(), CloseConfirmChoice::DontSave);
        dialog.select_next();
        assert_eq!(dialog.selected_choice(), CloseConfirmChoice::Cancel);
    }

    #[test]
    fn multi_file_headline_counts_dirty_files() {
        let dialog = CloseConfirmDialog::new(
            CloseConfirmAction::AllTabs,
            vec!["a.rs".to_string(), "b.rs".to_string()],
            true,
        );
        assert_eq!(
            dialog.headline(),
            "Do you want to save the changes to 2 unsaved files?"
        );
    }
}
