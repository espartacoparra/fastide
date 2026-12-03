//! Integrated terminal panel: PTY tabs, ANSI-colored screen, scrollback, input.

use gpui::{
    div, px, rgb, Context, CursorStyle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, ScrollDelta, ScrollEvent, SharedString, Styled, TextRun, Window,
};
use terminal::{TermSpan, TerminalSession};

use super::{InputFocus, Workbench, ACTIVITY_BAR_WIDTH};
use crate::editor::EditorView;
use crate::icons;
use crate::theme::hsla;

pub(super) const TERM_FONT_PX: f32 = 13.0;
pub(super) const TERM_LINE_PX: f32 = 18.0;
const TERM_HEADER_PX: f32 = 32.0;
const TERM_PADDING_PX: f32 = 8.0;
const RESIZE_HANDLE_PX: f32 = 4.0;

impl Workbench {
    pub(super) fn workspace_dir(&self) -> Option<&std::path::Path> {
        self.file_tree.as_ref().map(workspace::FileTree::root)
    }

    /// Measures the monospace advance of the terminal font.
    fn terminal_char_width(window: &mut Window) -> f32 {
        let text: SharedString = "0000000000".into();
        let run = TextRun {
            len: text.len(),
            font: EditorView::mono_font(),
            color: rgb(0xffffff).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let width = window
            .text_system()
            .shape_line(text, px(TERM_FONT_PX), &[run], None)
            .width();
        (f32::from(width) / 10.0).max(4.0)
    }

    /// Grid (rows, cols) that fits the terminal panel at its current size.
    pub(super) fn terminal_grid(&self, window: &mut Window) -> (u16, u16) {
        let char_w = Self::terminal_char_width(window);
        let viewport = window.viewport_size();
        let mut center_w = f32::from(viewport.width) - ACTIVITY_BAR_WIDTH;
        if self.left_open {
            center_w -= self.left_width + RESIZE_HANDLE_PX;
        }
        if self.right_open {
            center_w -= self.right_width + RESIZE_HANDLE_PX;
        }
        let cols = ((center_w - TERM_PADDING_PX * 2.0) / char_w)
            .floor()
            .max(20.0) as u16;
        let body_h = self.terminal_height - TERM_HEADER_PX - TERM_PADDING_PX * 2.0;
        let rows = (body_h / TERM_LINE_PX).floor().max(4.0) as u16;
        (rows, cols)
    }

    /// Keeps every PTY in sync with the visible panel size.
    pub(super) fn sync_terminal_sizes(&mut self, window: &mut Window) {
        if !self.terminal_open || self.terminals.is_empty() {
            return;
        }
        let (rows, cols) = self.terminal_grid(window);
        for term in &mut self.terminals {
            term.resize(rows, cols);
        }
    }

    pub(super) fn spawn_terminal_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (rows, cols) = self.terminal_grid(window);
        match TerminalSession::spawn(self.workspace_dir(), rows, cols) {
            Ok(session) => {
                self.terminals.push(session);
                self.active_terminal = self.terminals.len() - 1;
                self.terminal_error = None;
            }
            Err(err) => {
                self.terminal_error = Some(err);
            }
        }
        self.terminal_open = true;
        self.focus_terminal(window, cx);
    }

    pub(super) fn focus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input_focus = InputFocus::Terminal;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn show_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminals.is_empty() {
            self.spawn_terminal_tab(window, cx);
        } else {
            self.terminal_open = true;
            self.focus_terminal(window, cx);
        }
    }

    pub(super) fn hide_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_open = false;
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    pub(super) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_open {
            self.hide_terminal(window, cx);
        } else {
            self.show_terminal(window, cx);
        }
    }

    pub(super) fn kill_terminal(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if idx >= self.terminals.len() {
            return;
        }
        self.terminals.remove(idx);
        if self.terminals.is_empty() {
            self.active_terminal = 0;
            self.hide_terminal(window, cx);
        } else {
            self.active_terminal = self.active_terminal.min(self.terminals.len() - 1);
            cx.notify();
        }
    }

    /// Drops shells that exited (`exit`, Ctrl+D) so the panel behaves like VSCode.
    pub(super) fn reap_exited_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(idx) = self.terminals.iter().position(|t| !t.is_alive()) {
            self.kill_terminal(idx, window, cx);
        }
    }

    pub(super) fn handle_terminal_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(term) = self.terminals.get_mut(self.active_terminal) else {
            return;
        };
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();

        // Scrollback navigation.
        if mods.shift && matches!(key, "pageup" | "pagedown") {
            let page = term.size().0.saturating_sub(1) as isize;
            term.scroll_by(if key == "pageup" { page } else { -page });
            cx.notify();
            return;
        }

        // Paste (Ctrl+Shift+V).
        if mods.control && mods.shift && key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                let payload = if term.bracketed_paste() {
                    format!("\x1b[200~{text}\x1b[201~")
                } else {
                    text.replace("\r\n", "\r").replace('\n', "\r")
                };
                let _ = term.write_input(payload.as_bytes());
                cx.notify();
            }
            return;
        }

        let app_cursor = term.application_cursor();
        let arrow = |letter: char| -> Vec<u8> {
            let modifier = 1
                + usize::from(mods.shift)
                + 2 * usize::from(mods.alt)
                + 4 * usize::from(mods.control);
            if modifier > 1 {
                format!("\x1b[1;{modifier}{letter}").into_bytes()
            } else if app_cursor {
                format!("\x1bO{letter}").into_bytes()
            } else {
                format!("\x1b[{letter}").into_bytes()
            }
        };

        let mut bytes: Option<Vec<u8>> = match key {
            "enter" => Some(b"\r".to_vec()),
            "backspace" => Some(if mods.control { vec![0x08] } else { vec![0x7f] }),
            "tab" => Some(if mods.shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            }),
            "escape" => Some(b"\x1b".to_vec()),
            "up" => Some(arrow('A')),
            "down" => Some(arrow('B')),
            "right" => Some(arrow('C')),
            "left" => Some(arrow('D')),
            "home" => Some(if app_cursor {
                b"\x1bOH".to_vec()
            } else {
                b"\x1b[H".to_vec()
            }),
            "end" => Some(if app_cursor {
                b"\x1bOF".to_vec()
            } else {
                b"\x1b[F".to_vec()
            }),
            "delete" => Some(b"\x1b[3~".to_vec()),
            "insert" => Some(b"\x1b[2~".to_vec()),
            "pageup" => Some(b"\x1b[5~".to_vec()),
            "pagedown" => Some(b"\x1b[6~".to_vec()),
            "space" if mods.control => Some(vec![0]),
            k if mods.control && k.chars().count() == 1 => {
                let c = k.chars().next().unwrap_or(' ');
                match c {
                    'a'..='z' => Some(vec![c as u8 - b'a' + 1]),
                    '[' => Some(vec![0x1b]),
                    '\\' => Some(vec![0x1c]),
                    ']' => Some(vec![0x1d]),
                    '/' => Some(vec![0x1f]),
                    _ => None,
                }
            }
            _ => event
                .keystroke
                .key_char
                .as_ref()
                .filter(|s| !s.chars().all(char::is_control))
                .map(|s| s.as_bytes().to_vec()),
        };

        // Alt acts as Meta: prefix with ESC.
        if mods.alt && !mods.control {
            if let Some(b) = bytes.as_mut() {
                if !b.starts_with(b"\x1b") {
                    b.insert(0, 0x1b);
                }
            }
        }

        if let Some(data) = bytes {
            let _ = term.write_input(&data);
            cx.notify();
        }
    }

    fn on_terminal_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let lines = match event.delta {
            ScrollDelta::Lines(l) => (l.y * 3.0).round() as isize,
            ScrollDelta::Pixels(p) => (f32::from(p.y) / TERM_LINE_PX).round() as isize,
        };
        if let Some(term) = self.terminals.get_mut(self.active_terminal) {
            term.scroll_by(lines);
            cx.notify();
        }
    }

    fn render_term_row(spans: &[TermSpan], default_fg: gpui::Hsla) -> gpui::Div {
        let mut row = div()
            .h(px(TERM_LINE_PX))
            .flex()
            .flex_row()
            .flex_shrink_0()
            .whitespace_nowrap();
        if spans.is_empty() {
            return row.child(" ");
        }
        for span in spans {
            let mut cell = div()
                .flex_shrink_0()
                .text_color(span.fg.map(|c| rgb(c).into()).unwrap_or(default_fg));
            if let Some(bg) = span.bg {
                cell = cell.bg(rgb(bg));
            }
            if span.bold {
                cell = cell.font_weight(FontWeight::BOLD);
            }
            if span.underline {
                cell = cell.underline();
            }
            row = row.child(cell.child(span.text.clone()));
        }
        row
    }

    pub(super) fn render_terminal_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let focused = self.input_focus == InputFocus::Terminal;

        let mut tabs = div().flex().items_center().gap(px(2.0));
        for (idx, term) in self.terminals.iter().enumerate() {
            let active = idx == self.active_terminal;
            tabs = tabs.child(
                div()
                    .id(("term-tab", idx))
                    .h(px(22.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor(CursorStyle::PointingHand)
                    .text_size(px(12.0))
                    .bg(if active {
                        hsla(t.current_line_bg)
                    } else {
                        hsla(t.panel_bg)
                    })
                    .text_color(if active {
                        hsla(t.tab_active_fg)
                    } else {
                        hsla(t.muted_fg)
                    })
                    .hover(|s| s.bg(hsla(t.current_line_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| {
                            this.active_terminal = idx;
                            this.focus_terminal(w, cx);
                        }),
                    )
                    .child(format!("{} {}", term.title(), idx + 1))
                    .child(
                        div()
                            .id(("term-tab-close", idx))
                            .px(px(3.0))
                            .text_color(hsla(t.muted_fg))
                            .hover(|s| s.text_color(hsla(t.tab_active_fg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, w, cx| {
                                    cx.stop_propagation();
                                    this.kill_terminal(idx, w, cx);
                                }),
                            )
                            .child("×"),
                    ),
            );
        }

        let header_button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(22.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .cursor(CursorStyle::PointingHand)
                .text_color(hsla(t.sidebar_fg))
                .hover(|s| s.bg(hsla(t.current_line_bg)))
                .child(icons::icon(label, 14.0))
        };

        let mut body = div()
            .id("terminal-screen")
            .flex_1()
            .w_full()
            .p(px(TERM_PADDING_PX))
            .overflow_hidden()
            .flex()
            .flex_col()
            .font_family("monospace")
            .text_size(px(TERM_FONT_PX))
            .text_color(hsla(t.editor_fg))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _w, cx| this.on_terminal_scroll(e, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, w, cx| this.focus_terminal(w, cx)),
            );

        let default_fg = hsla(t.editor_fg);
        if let Some(term) = self.terminals.get(self.active_terminal) {
            let screen = term.screen(focused);
            for row in &screen.rows {
                body = body.child(Self::render_term_row(row, default_fg));
            }
        } else if let Some(err) = &self.terminal_error {
            body = body
                .child(
                    div()
                        .text_color(rgb(0xf48771))
                        .child(format!("Could not start the terminal: {err}")),
                )
                .child(div().text_color(hsla(t.muted_fg)).child(
                    "Check that $SHELL points to an installed shell, then press + to retry.",
                ));
        } else {
            body = body.child(
                div()
                    .text_color(hsla(t.muted_fg))
                    .child("No terminal running. Press + to open one."),
            );
        }

        div()
            .id("terminal-panel")
            .h(px(self.terminal_height))
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(hsla(t.panel_bg))
            .child(
                div()
                    .h(px(TERM_HEADER_PX))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(hsla(t.panel_border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(11.0))
                                    .text_color(if focused {
                                        hsla(t.tab_active_fg)
                                    } else {
                                        hsla(t.sidebar_header_fg)
                                    })
                                    .child(icons::icon(icons::TERMINAL, 12.0))
                                    .child("TERMINAL"),
                            )
                            .child(tabs),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(header_button("terminal-new", icons::ADD).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, w, cx| this.spawn_terminal_tab(w, cx)),
                            ))
                            .child(header_button("terminal-hide", icons::CLOSE).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, w, cx| this.hide_terminal(w, cx)),
                            )),
                    ),
            )
            .child(body)
    }
}
