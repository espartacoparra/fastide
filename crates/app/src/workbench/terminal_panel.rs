//! Integrated terminal panel: PTY tabs, fixed-grid ANSI renderer, mouse & TUI input.

use std::cell::Cell;
use std::collections::HashMap;
use std::panic::Location;
use std::rc::Rc;

use gpui::{
    div, fill, point, prelude::FluentBuilder, px, rgb, size, AnyElement, App, Bounds, ContentMask,
    Context, CursorStyle, Div, Element, ElementId, FontStyle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, InteractiveElement, IntoElement, KeyDownEvent, LayoutId, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    ScrollDelta, ScrollEvent, ShapedLine, SharedString, StatefulInteractiveElement, Style, Styled,
    TextAlign, TextRun, UnderlineStyle, Window,
};
use terminal::{
    MouseButtonCode, MouseEventKind, MouseModifiers, TermScreen, TerminalSelection, TerminalSession,
};
use workspace::{AgentHarness, AgentSessionMeta, AgentStatus};

use super::agents_panel::{
    shift_agent_terminals_after_removal, status_mark, terminal_tab_slots, truncate_middle,
    workspace_display_name,
};
use super::{InputFocus, PendingRootAction, Workbench, ACTIVITY_BAR_WIDTH};
use crate::editor::EditorView;
use crate::icons;
use crate::theme::{hsla, UiStyle};

pub(super) const TERM_FONT_PX: f32 = 13.0;
pub(super) const TERM_LINE_PX: f32 = 16.0;
const TERM_FROST_MARGIN_PX: f32 = 4.0;
const TERM_FROST_BORDER_PX: f32 = 1.0;
const TERM_PADDING_PX: f32 = 8.0;
const RESIZE_HANDLE_PX: f32 = 4.0;

/// Painted pixel metrics of the active terminal viewport, used for exact mouse
/// cell mapping and automatic PTY resizing on any window or panel layout change.
#[derive(Debug, Clone, Copy)]
pub(super) struct TerminalLayout {
    pub origin_x: f32,
    pub origin_y: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    pub rows: u16,
    pub cols: u16,
}

impl TerminalLayout {
    pub fn cell_for_point(&self, pos: Point<Pixels>) -> (u16, u16) {
        let local_x = (f32::from(pos.x) - self.origin_x).max(0.0);
        let local_y = (f32::from(pos.y) - self.origin_y).max(0.0);
        let col = (local_x / self.cell_w).floor() as u16;
        let row = (local_y / self.cell_h).floor() as u16;
        (
            row.min(self.rows.saturating_sub(1)),
            col.min(self.cols.saturating_sub(1)),
        )
    }
}

struct TerminalElement {
    screen: TermScreen,
    default_fg: Hsla,
    selection: Option<TerminalSelection>,
    selection_bg: Hsla,
    layout: Rc<Cell<Option<TerminalLayout>>>,
}

struct TerminalPrepaint {
    bg_quads: Vec<(Bounds<Pixels>, Hsla)>,
    text_runs: Vec<(Point<Pixels>, ShapedLine)>,
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = TerminalPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = gpui::relative(1.0).into();
        style.size.height = gpui::relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let cell_w = self
            .layout
            .get()
            .map(|l| l.cell_w)
            .unwrap_or_else(|| Workbench::terminal_char_width(window));
        let cell_h = TERM_LINE_PX;
        let cols = (f32::from(bounds.size.width) / cell_w)
            .floor()
            .max(terminal::MIN_TERMINAL_COLS as f32) as u16;
        let rows = (f32::from(bounds.size.height) / cell_h)
            .floor()
            .max(terminal::MIN_TERMINAL_ROWS as f32) as u16;

        self.layout.set(Some(TerminalLayout {
            origin_x: f32::from(bounds.origin.x),
            origin_y: f32::from(bounds.origin.y),
            cell_w,
            cell_h,
            rows,
            cols,
        }));

        let base_font = EditorView::mono_font();
        let font_size = px(TERM_FONT_PX);
        let mut bg_quads = Vec::new();
        let mut text_runs = Vec::new();

        for (row_idx, spans) in self.screen.rows.iter().enumerate() {
            let y = bounds.origin.y + px(row_idx as f32 * cell_h);
            for span in spans {
                let x = bounds.origin.x + px(span.col as f32 * cell_w);
                if let Some(bg) = span.bg {
                    let w = px(span.cols as f32 * cell_w);
                    bg_quads.push((
                        Bounds::new(point(x, y), size(w, px(cell_h))),
                        rgb(bg).into(),
                    ));
                }

                // Skip shaping runs that are only spaces (unless underlined).
                if !span.underline && span.text.bytes().all(|b| b == b' ') {
                    continue;
                }

                let fg: Hsla = span.fg.map(|c| rgb(c).into()).unwrap_or(self.default_fg);
                let mut font = base_font.clone();
                if span.bold {
                    font.weight = FontWeight::BOLD;
                }
                if span.italic {
                    font.style = FontStyle::Italic;
                }
                let underline = span.underline.then(|| UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(fg),
                    wavy: false,
                });
                let text: SharedString = span.text.clone().into();
                let run = TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color: fg,
                    background_color: None,
                    underline,
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(text, font_size, &[run], None);

                let expected_w = span.cols as f32 * cell_w;
                if span.is_ascii
                    && span.cols > 1
                    && (f32::from(shaped.width()) - expected_w).abs() > (expected_w * 0.04).max(2.5)
                {
                    // Safety net: if a font/style ever deviates from fixed cell_w,
                    // lock each ASCII cell onto its exact grid column so the cursor
                    // and TUI borders can never drift out of alignment.
                    for (idx, ch) in span.text.chars().enumerate() {
                        if ch == ' ' && !span.underline {
                            continue;
                        }
                        let ch_text: SharedString = ch.to_string().into();
                        let ch_run = TextRun {
                            len: ch_text.len(),
                            font: font.clone(),
                            color: fg,
                            background_color: None,
                            underline,
                            strikethrough: None,
                        };
                        let ch_shaped =
                            window
                                .text_system()
                                .shape_line(ch_text, font_size, &[ch_run], None);
                        let cx = bounds.origin.x + px((span.col as usize + idx) as f32 * cell_w);
                        text_runs.push((point(cx, y), ch_shaped));
                    }
                } else {
                    text_runs.push((point(x, y), shaped));
                }
            }
        }

        if let Some(sel) = self.selection {
            let ((start_row, start_col), (end_row, end_col)) = sel.ordered();
            let top = self.screen.viewport_top as isize;
            let start_v = start_row as isize - top;
            let end_v = end_row as isize - top;
            let max_col = cols.saturating_sub(1);
            let r0 = start_v.max(0);
            let r1 = end_v.min(rows as isize - 1);
            if r0 <= r1 {
                for r in r0..=r1 {
                    let abs_row = (r + top) as u16;
                    let c0 = if abs_row == start_row {
                        start_col.min(max_col)
                    } else {
                        0
                    };
                    let c1 = if abs_row == end_row {
                        end_col.min(max_col)
                    } else {
                        max_col
                    };
                    if c0 <= c1 {
                        let x = bounds.origin.x + px(c0 as f32 * cell_w);
                        let y = bounds.origin.y + px(r as f32 * cell_h);
                        let w = px((c1 - c0 + 1) as f32 * cell_w);
                        bg_quads.push((
                            Bounds::new(point(x, y), size(w, px(cell_h))),
                            self.selection_bg,
                        ));
                    }
                }
            }
        }

        TerminalPrepaint {
            bg_quads,
            text_runs,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let line_height = px(TERM_LINE_PX);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (quad_bounds, color) in &prepaint.bg_quads {
                window.paint_quad(fill(*quad_bounds, *color));
            }
            for (origin, shaped) in &prepaint.text_runs {
                let _ = shaped.paint(*origin, line_height, TextAlign::Left, None, window, cx);
            }
        });
    }
}

fn map_mouse_button(btn: MouseButton) -> Option<MouseButtonCode> {
    match btn {
        MouseButton::Left => Some(MouseButtonCode::Left),
        MouseButton::Middle => Some(MouseButtonCode::Middle),
        MouseButton::Right => Some(MouseButtonCode::Right),
        _ => None,
    }
}

fn map_mouse_modifiers(mods: Modifiers) -> MouseModifiers {
    MouseModifiers {
        shift: mods.shift,
        alt: mods.alt,
        ctrl: mods.control,
    }
}

/// Encodes a keystroke into VT/xterm escape bytes for interactive shells and TUIs.
fn encode_terminal_key(
    key: &str,
    key_char: Option<&str>,
    mods: Modifiers,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    let key_lc = key.to_ascii_lowercase();
    let xterm_mod =
        1 + usize::from(mods.shift) + 2 * usize::from(mods.alt) + 4 * usize::from(mods.control);

    let csi_letter = |letter: char, use_ss3: bool| -> Vec<u8> {
        if xterm_mod > 1 {
            format!("\x1b[1;{xterm_mod}{letter}").into_bytes()
        } else if use_ss3 {
            format!("\x1bO{letter}").into_bytes()
        } else {
            format!("\x1b[{letter}").into_bytes()
        }
    };

    let csi_tilde = |code: u8| -> Vec<u8> {
        if xterm_mod > 1 {
            format!("\x1b[{code};{xterm_mod}~").into_bytes()
        } else {
            format!("\x1b[{code}~").into_bytes()
        }
    };

    let mut bytes: Option<Vec<u8>> = match key_lc.as_str() {
        "enter" => Some(b"\r".to_vec()),
        "backspace" => Some(if mods.control { vec![0x08] } else { vec![0x7f] }),
        "tab" => Some(if mods.shift {
            b"\x1b[Z".to_vec()
        } else {
            b"\t".to_vec()
        }),
        "escape" => Some(b"\x1b".to_vec()),
        "up" => Some(csi_letter('A', app_cursor)),
        "down" => Some(csi_letter('B', app_cursor)),
        "right" => Some(csi_letter('C', app_cursor)),
        "left" => Some(csi_letter('D', app_cursor)),
        "home" => Some(csi_letter('H', app_cursor)),
        "end" => Some(csi_letter('F', app_cursor)),
        "insert" => Some(csi_tilde(2)),
        "delete" => Some(csi_tilde(3)),
        "pageup" => Some(csi_tilde(5)),
        "pagedown" => Some(csi_tilde(6)),
        "f1" => Some(csi_letter('P', true)),
        "f2" => Some(csi_letter('Q', true)),
        "f3" => Some(csi_letter('R', true)),
        "f4" => Some(csi_letter('S', true)),
        "f5" => Some(csi_tilde(15)),
        "f6" => Some(csi_tilde(17)),
        "f7" => Some(csi_tilde(18)),
        "f8" => Some(csi_tilde(19)),
        "f9" => Some(csi_tilde(20)),
        "f10" => Some(csi_tilde(21)),
        "f11" => Some(csi_tilde(23)),
        "f12" => Some(csi_tilde(24)),
        "space" if mods.control => Some(vec![0]),
        "space" => Some(b" ".to_vec()),
        k if mods.control && k.chars().count() == 1 => {
            let c = k.chars().next().unwrap_or(' ');
            match c {
                'a'..='z' => Some(vec![c as u8 - b'a' + 1]),
                '@' | '2' => Some(vec![0x00]),
                '[' | '3' => Some(vec![0x1b]),
                '\\' | '4' => Some(vec![0x1c]),
                ']' | '5' => Some(vec![0x1d]),
                '^' | '6' => Some(vec![0x1e]),
                '_' | '/' | '-' | '7' => Some(vec![0x1f]),
                '8' => Some(vec![0x7f]),
                _ => None,
            }
        }
        k if mods.alt && !mods.control && k.chars().count() == 1 => {
            if let Some(s) = key_char.filter(|s| !s.chars().all(char::is_control)) {
                Some(s.as_bytes().to_vec())
            } else {
                let mut ch = k.chars().next().unwrap();
                if mods.shift {
                    ch = ch.to_ascii_uppercase();
                }
                Some(ch.to_string().into_bytes())
            }
        }
        _ => key_char
            .filter(|s| !s.chars().all(char::is_control))
            .map(|s| s.as_bytes().to_vec()),
    };

    // Alt acts as Meta: prefix non-ESC sequences with ESC.
    if mods.alt && !mods.control {
        if let Some(b) = bytes.as_mut() {
            if !b.starts_with(b"\x1b") {
                b.insert(0, 0x1b);
            }
        }
    }

    bytes
}

impl Workbench {
    pub(super) fn workspace_dir(&self) -> Option<&std::path::Path> {
        self.file_tree.as_ref().map(workspace::FileTree::root)
    }

    /// Measures the monospace advance of the terminal font.
    pub(super) fn terminal_char_width(window: &mut Window) -> f32 {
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
        if let Some(layout) = self.terminal_layout.get() {
            return (layout.rows, layout.cols);
        }
        let char_w = Self::terminal_char_width(window);
        let viewport = window.viewport_size();
        let in_agents_view = self.is_explorer_side_open()
            && self.left_panel == super::LeftPanel::Agents
            && !self.diff_open
            && !self.git_graph_open;
        let has_activity_bar = self.ui_metrics().show_activity_bar && self.layout.activity_bar;
        let mut center_w = f32::from(viewport.width)
            - if has_activity_bar {
                ACTIVITY_BAR_WIDTH
            } else {
                0.0
            };
        let left_has_panel = self.layout.explorer == super::layout::PanelSlot::Left
            || self.layout.git == super::layout::PanelSlot::Left;
        if self.left_open && left_has_panel {
            center_w -= self.left_width + RESIZE_HANDLE_PX;
        }
        if self.right_open {
            center_w -= self.right_width + RESIZE_HANDLE_PX;
        }
        let term_w = if !in_agents_view
            && self.layout.terminal == super::layout::TerminalSlot::Right
            && self.layout.git != super::layout::PanelSlot::Right
            && self.layout.explorer != super::layout::PanelSlot::Right
        {
            self.right_width
        } else {
            center_w
        };
        let inset = self.terminal_body_inset();
        let cols = ((term_w - TERM_PADDING_PX * 2.0 - inset * 2.0) / char_w)
            .floor()
            .max(20.0) as u16;
        let panel_h = if in_agents_view || self.terminal_maximized {
            (f32::from(viewport.height) - self.ui_metrics().titlebar_height - 24.0).max(120.0)
        } else {
            self.effective_terminal_height(window)
        };
        let body_h = panel_h - self.terminal_header_px() - TERM_PADDING_PX * 2.0 - inset * 2.0;
        let rows = (body_h / TERM_LINE_PX)
            .floor()
            .max(terminal::MIN_TERMINAL_ROWS as f32) as u16;
        (rows, cols)
    }

    pub(super) fn is_in_agents_view(&self) -> bool {
        self.is_explorer_side_open()
            && self.left_panel == super::LeftPanel::Agents
            && !self.diff_open
            && !self.git_graph_open
    }

    /// True whenever a terminal viewport is actively rendered on screen — either
    /// through the docked terminal panel (`terminal_open`) or the Agents view.
    pub(super) fn is_terminal_visible(&self) -> bool {
        (self.terminal_open || self.is_in_agents_view()) && !self.terminals.is_empty()
    }

    /// Keeps every PTY in sync with the actual painted viewport bounds.
    pub(super) fn sync_terminal_sizes_from_layout(&mut self) -> bool {
        if !self.is_terminal_visible() {
            return false;
        }
        let Some(layout) = self.terminal_layout.get() else {
            return false;
        };
        let mut resized = false;
        for term in &mut self.terminals {
            if term.size() != (layout.rows, layout.cols) {
                term.resize(layout.rows, layout.cols);
                resized = true;
            }
        }
        resized
    }

    /// Keeps every PTY in sync with the visible panel size.
    pub(super) fn sync_terminal_sizes(&mut self, window: &mut Window) {
        if !self.is_terminal_visible() {
            return;
        }
        if self.sync_terminal_sizes_from_layout() {
            return;
        }
        let (rows, cols) = self.terminal_grid(window);
        for term in &mut self.terminals {
            term.resize(rows, cols);
        }
    }

    pub(super) fn spawn_terminal_in_dir(
        &mut self,
        cwd: Option<&std::path::Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Within a project workspace, a new terminal joins the workspace's shared
        // agent/terminal tab list instead of becoming an invisible standalone slot.
        if self.spawn_workspace_shell_terminal(cwd, window, cx) {
            self.terminal_open = true;
            self.focus_terminal(window, cx);
            return;
        }
        let (rows, cols) = self.terminal_grid(window);
        match TerminalSession::spawn(cwd, rows, cols) {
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

    /// Agent workspace that owns `root` (exact match preferred, otherwise the deepest
    /// containing workspace). Used to route a chosen project to its shared terminal list.
    fn workspace_for_project(&self, root: &std::path::Path) -> Option<u64> {
        self.agent_manager
            .workspaces()
            .iter()
            .filter(|ws| root == ws.cwd || root.starts_with(&ws.cwd))
            .max_by_key(|ws| ws.cwd.as_os_str().len())
            .map(|ws| ws.id)
    }

    fn ensure_project_workspace(&mut self, root: &std::path::Path) -> u64 {
        if let Some(id) = self.workspace_for_project(root) {
            return id;
        }
        self.agent_manager
            .ensure_workspace(workspace_display_name(root), root.to_path_buf())
    }

    pub(super) fn activate_project_workspace(
        &mut self,
        root: &std::path::Path,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.ensure_project_workspace(root);
        self.select_agent_workspace(id, cx);
        id
    }

    /// Opens the terminal panel for `root`, showing its existing agents/terminals when the
    /// workspace already has live sessions, or creating a shell when it does not.
    pub(super) fn show_terminal_for_project(
        &mut self,
        root: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace_id = self.activate_project_workspace(root, cx);
        let live_slots = terminal_tab_slots(
            &self.agent_terminals,
            self.agent_manager.agents(),
            Some(workspace_id),
            self.terminals.len(),
        );
        if live_slots.is_empty() {
            self.spawn_new_terminal_in_project(root, window, cx);
            return;
        }
        let preferred = self
            .agent_manager
            .active_agent_id()
            .and_then(|agent_id| self.agent_terminals.get(&agent_id).copied())
            .filter(|slot| live_slots.contains(slot));
        self.active_terminal = preferred.unwrap_or(live_slots[0]);
        self.terminal_open = true;
        self.focus_terminal(window, cx);
        self.sync_terminal_sizes(window);
        cx.notify();
    }

    /// Opens the Quick Open–style modal to name a standalone terminal (no agent workspace).
    pub(super) fn begin_standalone_terminal_launch(
        &mut self,
        cwd: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let default_name = format!("Terminal {}", self.terminals.len() + 1);
        let mut value = super::text_input::TextInputState::from_text(default_name);
        value.select_all();
        self.palette_open = false;
        self.explorer_prompt = Some(super::ExplorerPrompt::NameNewTerminal { cwd, value });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Confirms the standalone terminal naming modal, spawning the PTY and applying the title.
    pub(super) fn finish_standalone_terminal_launch(
        &mut self,
        cwd: Option<std::path::PathBuf>,
        input: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prev_len = self.terminals.len();
        self.spawn_terminal_in_dir(cwd.as_deref(), window, cx);
        if self.terminals.len() > prev_len {
            if let Some(session) = self.terminals.get_mut(self.active_terminal) {
                let trimmed = input.trim();
                if !trimmed.is_empty() {
                    session.set_title(trimmed);
                }
            }
        }
        cx.notify();
    }

    /// Spawns a new shell terminal inside the agent workspace that owns `root`, asking the user
    /// for a name first in a Quick Open–style modal so tabs stay easy to distinguish.
    pub(super) fn spawn_new_terminal_in_project(
        &mut self,
        root: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = root.to_path_buf();
        let workspace_id = self.activate_project_workspace(root, cx);
        let has_workspace = self
            .agent_manager
            .workspaces()
            .iter()
            .any(|ws| ws.id == workspace_id);
        if has_workspace {
            self.begin_agent_launch(AgentHarness::Shell, window, cx);
            return;
        }
        self.begin_standalone_terminal_launch(Some(cwd), window, cx);
    }

    /// Quick Open–style top-centered modal for naming a new terminal or agent before launch.
    pub(super) fn render_launch_name_modal(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(prompt) = &self.explorer_prompt else {
            return div().into_any_element();
        };
        let lang = self.ui_lang();
        let (icon_glyph, title, context_badge, placeholder, value) = match prompt {
            super::ExplorerPrompt::NameNewAgent { pending, value } => {
                let is_shell = pending.harness == AgentHarness::Shell;
                let glyph = if is_shell {
                    icons::TERMINAL
                } else {
                    icons::AGENTS
                };
                let label = if is_shell {
                    lang.t("New Terminal", "Nueva Terminal").to_string()
                } else {
                    match lang {
                        crate::i18n::UiLang::En => format!("New {} Agent", pending.harness.label()),
                        crate::i18n::UiLang::Es => {
                            format!("Nuevo Agente {}", pending.harness.label())
                        }
                    }
                };
                let ctx_name = workspace_display_name(&pending.cwd);
                let ph = if is_shell {
                    lang.t(
                        "Name this terminal (e.g. build, server, tests)...",
                        "Nombre de la terminal (ej. build, servidor, tests)...",
                    )
                } else {
                    lang.t("Name this agent session...", "Nombre de la sesión del agente...")
                };
                (glyph, label, ctx_name, ph, value)
            }
            super::ExplorerPrompt::NameNewTerminal { cwd, value } => {
                let ctx_name = cwd
                    .as_deref()
                    .map(workspace_display_name)
                    .unwrap_or_else(|| lang.t("Standalone", "Independiente").to_string());
                (
                    icons::TERMINAL,
                    lang.t("New Terminal", "Nueva Terminal").to_string(),
                    ctx_name,
                    lang.t(
                        "Name this terminal (e.g. build, server, tests)...",
                        "Nombre de la terminal (ej. build, servidor, tests)...",
                    ),
                    value,
                )
            }
            _ => return div().into_any_element(),
        };

        let t = &self.theme;
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();

        div()
            .id("launch-name-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .bg(tokens.backdrop)
            .flex()
            .justify_center()
            .items_start()
            .pt(px(56.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, w, cx| {
                    cx.stop_propagation();
                    this.explorer_prompt = None;
                    this.restore_previous_focus(w, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("launch-name-modal")
                    .w(px(520.0))
                    .p(px(14.0))
                    .bg(tokens.surface_elevated)
                    .rounded(px(metrics.overlay_radius))
                    .border_1()
                    .border_color(tokens.border_strong)
                    .shadow(crate::theme::overlay_shadow(tokens.is_light))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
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
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        icons::icon(icon_glyph, 15.0).text_color(tokens.accent),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .text_color(tokens.fg_primary)
                                            .child(title),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(tokens.input_bg)
                                    .border_1()
                                    .border_color(tokens.border_subtle)
                                    .text_size(px(11.0))
                                    .text_color(tokens.fg_muted)
                                    .child(context_badge),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(4.0))
                            .bg(tokens.input_bg)
                            .border_1()
                            .border_color(tokens.accent)
                            .text_size(px(13.0))
                            .text_color(tokens.fg_primary)
                            .child(
                                div()
                                    .w_full()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .child(value.render_inline(
                                        true,
                                        placeholder,
                                        tokens.fg_primary,
                                        tokens.fg_muted,
                                        hsla(t.selection_bg),
                                        tokens.fg_primary,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(tokens.fg_muted)
                                    .child(lang.t(
                                        "Press Enter to open · Esc to cancel",
                                        "Enter para abrir · Esc para cancelar",
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("launch-name-cancel")
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(px(4.0))
                                            .bg(tokens.input_bg)
                                            .border_1()
                                            .border_color(tokens.border_subtle)
                                            .text_size(px(11.5))
                                            .text_color(tokens.fg_secondary)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(tokens.hover_bg))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _e, w, cx| {
                                                    cx.stop_propagation();
                                                    this.explorer_prompt = None;
                                                    this.focus_active_editor(w, cx);
                                                    cx.notify();
                                                }),
                                            )
                                            .child(lang.t("Cancel", "Cancelar")),
                                    )
                                    .child(
                                        div()
                                            .id("launch-name-confirm")
                                            .px(px(12.0))
                                            .py(px(4.0))
                                            .rounded(px(4.0))
                                            .bg(tokens.accent)
                                            .text_size(px(11.5))
                                            .text_color(tokens.accent_fg)
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _e, w, cx| {
                                                    cx.stop_propagation();
                                                    this.confirm_explorer_prompt(w, cx);
                                                }),
                                            )
                                            .child(lang.t("Open", "Abrir")),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// `+` in the terminal header: names and launches a shell in the chosen project's workspace.
    pub(super) fn launch_terminal_agent_in_project(
        &mut self,
        root: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_project_workspace(root, cx);
        self.begin_agent_launch(AgentHarness::Shell, window, cx);
    }

    fn prompt_or_execute_terminal_action(
        &mut self,
        action: PendingRootAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let roots = self.project_roots();
        if roots.len() > 1 {
            self.prompt_project_root(action, window, cx);
            return;
        }
        let root = roots
            .into_iter()
            .next()
            .or_else(|| self.workspace_dir().map(std::path::Path::to_path_buf));
        match root {
            Some(root) => self.execute_root_action(action, root, window, cx),
            None => match action {
                PendingRootAction::LaunchTerminalAgent
                    if self.agent_manager.active_workspace_id().is_some() =>
                {
                    self.begin_agent_launch(AgentHarness::Shell, window, cx);
                }
                PendingRootAction::OpenTerminal if !self.terminals.is_empty() => {
                    self.terminal_open = true;
                    self.focus_terminal(window, cx);
                }
                _ => self.begin_standalone_terminal_launch(None, window, cx),
            },
        }
    }

    pub(super) fn spawn_terminal_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_or_execute_terminal_action(PendingRootAction::NewTerminal, window, cx);
    }

    /// `+` in the terminal header: opens a Terminal inside the chosen agent workspace, or a plain
    /// terminal when no workspace is active.
    pub(super) fn open_terminal_from_header(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_or_execute_terminal_action(
            PendingRootAction::LaunchTerminalAgent,
            window,
            cx,
        );
    }

    pub(super) fn focus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.terminals.is_empty() {
            self.terminal_open = true;
        }
        self.input_focus = InputFocus::Terminal;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn show_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_or_execute_terminal_action(PendingRootAction::OpenTerminal, window, cx);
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

    /// Removes terminal `idx` from the tab list and keeps `agent_terminals` and
    /// `active_terminal` pointing to the same live session.
    /// Returns the agent that was bound to it, if any. Callers decide that agent's fate.
    pub(super) fn remove_terminal_slot(&mut self, idx: usize) -> Option<u64> {
        if idx >= self.terminals.len() {
            return None;
        }
        self.terminals.remove(idx);
        if idx < self.active_terminal {
            self.active_terminal -= 1;
        }
        shift_agent_terminals_after_removal(&mut self.agent_terminals, idx)
    }

    /// Closes terminal `idx` on user request. Its agent, if any, leaves the agent list too.
    pub(super) fn kill_terminal(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if idx >= self.terminals.len() {
            return;
        }
        if let Some(agent_id) = self.remove_terminal_slot(idx) {
            self.agent_manager.remove_agent(agent_id);
            self.save_session(cx);
        }
        self.finish_terminal_removal(window, cx);
    }

    /// Drops shells that exited (`exit`, Ctrl+D) so the panel behaves like VSCode.
    /// An exited agent keeps its list entry, so its final Done/Failed status stays visible.
    pub(super) fn reap_exited_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(idx) = self.terminals.iter().position(|t| !t.is_alive()) {
            self.record_agent_status_at(idx);
            self.remove_terminal_slot(idx);
            self.finish_terminal_removal(window, cx);
        }
    }

    fn finish_terminal_removal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::memory::reclaim_memory();
        if self.terminals.is_empty() {
            self.active_terminal = 0;
            self.hide_terminal(window, cx);
        } else {
            self.active_terminal = self.active_terminal.min(self.terminals.len() - 1);
            cx.notify();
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

        // Copy selected text (or visible screen fallback) on Ctrl+Shift+C.
        if mods.control && mods.shift && key.eq_ignore_ascii_case("c") {
            let text = term.selected_text().unwrap_or_else(|| {
                let (lines, _) = term.snapshot();
                lines
                    .into_iter()
                    .rev()
                    .skip_while(|l| l.is_empty())
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            if !text.is_empty() {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
            return;
        }

        // Ctrl+C copies when there is an active selection; otherwise sends SIGINT to PTY.
        if mods.control && !mods.shift && !mods.alt && key.eq_ignore_ascii_case("c") {
            if let Some(text) = term.selected_text() {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                term.clear_selection();
                cx.notify();
                return;
            }
        }

        // Paste (Ctrl+Shift+V).
        if mods.control && mods.shift && key.eq_ignore_ascii_case("v") {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                term.clear_selection();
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
        if let Some(data) =
            encode_terminal_key(key, event.keystroke.key_char.as_deref(), mods, app_cursor)
        {
            if term.selection().is_some() {
                term.clear_selection();
                cx.notify();
            }
            let _ = term.write_input(&data);
        }
    }

    fn on_terminal_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_terminal(window, cx);
        let Some(layout) = self.terminal_layout.get() else {
            return;
        };
        let Some(btn) = map_mouse_button(event.button) else {
            return;
        };
        let (row, col) = layout.cell_for_point(event.position);
        if let Some(term) = self.terminals.get_mut(self.active_terminal) {
            let local_select = btn == MouseButtonCode::Left
                && should_use_local_selection(event.modifiers.shift, term.mouse_tracking_enabled());
            if local_select {
                let abs_row = term.absolute_row(row);
                let sel = if event.click_count >= 3 {
                    TerminalSelection {
                        anchor: (abs_row, 0),
                        head: (abs_row, layout.cols.saturating_sub(1)),
                        dragging: false,
                    }
                } else if event.click_count == 2 {
                    let (start_col, end_col) = term.word_bounds_at(row, col);
                    TerminalSelection {
                        anchor: (abs_row, start_col),
                        head: (abs_row, end_col),
                        dragging: false,
                    }
                } else {
                    TerminalSelection {
                        anchor: (abs_row, col),
                        head: (abs_row, col),
                        dragging: true,
                    }
                };
                term.set_selection(Some(sel));
                cx.notify();
                return;
            }
            term.clear_selection();
            if let Some(seq) = term.encode_mouse(
                MouseEventKind::Down(btn),
                row,
                col,
                map_mouse_modifiers(event.modifiers),
            ) {
                let _ = term.write_input(&seq);
                cx.notify();
            }
        }
    }

    fn on_terminal_mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(layout) = self.terminal_layout.get() else {
            return;
        };
        let Some(btn) = map_mouse_button(event.button) else {
            return;
        };
        let (row, col) = layout.cell_for_point(event.position);
        if let Some(term) = self.terminals.get_mut(self.active_terminal) {
            if let Some(mut sel) = term.selection() {
                if sel.dragging {
                    sel.head = (term.absolute_row(row), col);
                    sel.dragging = false;
                    if sel.anchor == sel.head {
                        term.clear_selection();
                    } else {
                        term.set_selection(Some(sel));
                    }
                    cx.notify();
                    return;
                }
            }
            if let Some(seq) = term.encode_mouse(
                MouseEventKind::Up(btn),
                row,
                col,
                map_mouse_modifiers(event.modifiers),
            ) {
                let _ = term.write_input(&seq);
                cx.notify();
            }
        }
    }

    fn on_terminal_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.resizing.is_some() {
            return;
        }
        let Some(layout) = self.terminal_layout.get() else {
            return;
        };
        let (row, col) = layout.cell_for_point(event.position);
        if let Some(term) = self.terminals.get_mut(self.active_terminal) {
            if let Some(mut sel) = term.selection() {
                if sel.dragging {
                    let target = (term.absolute_row(row), col);
                    if sel.head != target {
                        sel.head = target;
                        term.set_selection(Some(sel));
                        cx.notify();
                    }
                    return;
                }
            }
            let kind = match event.pressed_button.and_then(map_mouse_button) {
                Some(btn) => MouseEventKind::Drag(btn),
                None => MouseEventKind::Move,
            };
            if let Some(seq) =
                term.encode_mouse(kind, row, col, map_mouse_modifiers(event.modifiers))
            {
                let _ = term.write_input(&seq);
                cx.notify();
            }
        }
    }

    fn on_terminal_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let lines = match event.delta {
            ScrollDelta::Lines(l) => (l.y * 3.0).round() as isize,
            ScrollDelta::Pixels(p) => (f32::from(p.y) / TERM_LINE_PX).round() as isize,
        };
        if lines == 0 {
            return;
        }
        let Some(term) = self.terminals.get_mut(self.active_terminal) else {
            return;
        };

        // If the TUI enabled mouse tracking, forward wheel events to it.
        if let Some(layout) = self.terminal_layout.get() {
            let (row, col) = layout.cell_for_point(event.position);
            let wheel = if lines > 0 {
                MouseButtonCode::WheelUp
            } else {
                MouseButtonCode::WheelDown
            };
            if let Some(seq) = term.encode_mouse(
                MouseEventKind::Down(wheel),
                row,
                col,
                map_mouse_modifiers(event.modifiers),
            ) {
                let steps = lines.unsigned_abs().clamp(1, 5);
                for _ in 0..steps {
                    let _ = term.write_input(&seq);
                }
                cx.notify();
                return;
            }
        }

        // In alternate screen without mouse mode, translate wheel to arrow keys.
        if term.alternate_screen() {
            let app_cursor = term.application_cursor();
            let seq: &[u8] = match (lines > 0, app_cursor) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            let steps = lines.unsigned_abs().clamp(1, 5);
            for _ in 0..steps {
                let _ = term.write_input(seq);
            }
            cx.notify();
            return;
        }

        term.scroll_by(lines);
        cx.notify();
    }

    pub(super) fn render_terminal_panel(
        &self,
        height: Option<f32>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        self.render_terminal_panel_inner(height, true, cx)
    }

    /// Renders ONLY the pure terminal surface without the internal `TERMINAL | bash 1 ×` header bar.
    /// Used in Agents mode so the agent tabs sit directly over the terminal.
    pub(super) fn render_terminal_body_only(&self, cx: &Context<Self>) -> impl IntoElement {
        self.render_terminal_panel_inner(None, false, cx)
    }

    /// Height of the terminal header row; follows the active UI style.
    pub(super) fn terminal_header_px(&self) -> f32 {
        self.ui_metrics().header_height
    }

    /// Space the FrostStudio card frame takes on each side of the terminal body (margin + border).
    fn terminal_body_inset(&self) -> f32 {
        if self.ui_style == UiStyle::FrostStudio {
            TERM_FROST_MARGIN_PX + TERM_FROST_BORDER_PX
        } else {
            0.0
        }
    }

    /// Centered empty state for the terminal body: glyph, title, hint, and a themed action.
    fn render_terminal_empty_state(&self, cx: &Context<Self>, error: Option<&str>) -> Div {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let (glyph, glyph_color, title, hint, action_icon, action_label) = match error {
            Some(err) => (
                icons::ERROR,
                tokens.danger,
                "Could not start the terminal".to_owned(),
                err.to_owned(),
                icons::REFRESH,
                "Try Again",
            ),
            None => (
                icons::TERMINAL,
                tokens.fg_muted,
                "No terminal running".to_owned(),
                "Open a shell to run commands here.".to_owned(),
                icons::ADD,
                "New Terminal",
            ),
        };
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(12.0))
            .child(icons::icon(glyph, 28.0).text_color(glyph_color))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(tokens.fg_primary)
                    .child(title),
            )
            .child(
                div()
                    .max_w(px(380.0))
                    .text_size(px(11.0))
                    .text_color(tokens.fg_muted)
                    .text_center()
                    .child(hint),
            )
            .child(
                div()
                    .id("terminal-empty-action")
                    .mt(px(6.0))
                    .h(px(28.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(metrics.control_radius))
                    .cursor(CursorStyle::PointingHand)
                    .bg(tokens.accent)
                    .border_1()
                    .border_color(tokens.accent)
                    .text_color(tokens.accent_fg)
                    .text_size(px(12.0))
                    .hover(|s| s.border_color(tokens.accent_fg))
                    .child(icons::icon(action_icon, 12.0))
                    .child(action_label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, w, cx| {
                            cx.stop_propagation();
                            this.open_terminal_from_header(w, cx);
                        }),
                    ),
            )
    }

    fn render_terminal_panel_inner(
        &self,
        height: Option<f32>,
        show_header: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let focused = self.input_focus == InputFocus::Terminal;

        // The tab bar lists only the active workspace's terminals and agents, labelled with its
        // name. Without an active workspace it lists the standalone terminals.
        let active_ws = self
            .agent_manager
            .active_workspace()
            .map(|ws| (ws.id, ws.name.clone()));
        let visible_slots = terminal_tab_slots(
            &self.agent_terminals,
            self.agent_manager.agents(),
            active_ws.as_ref().map(|(id, _)| *id),
            self.terminals.len(),
        );
        let visible_count = visible_slots.len();
        let workspace_badge = active_ws.map(|(_, name)| name);

        let mut tabs = div()
            .id("terminal-tabs-strip")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(2.0))
            .overflow_x_scroll()
            .track_scroll(&self.terminal_tabs_scroll)
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _w, cx| {
                let delta = event.delta.pixel_delta(px(20.0));
                let step = if f32::from(delta.x).abs() > 0.1 {
                    f32::from(delta.x)
                } else {
                    f32::from(delta.y)
                };
                super::scroll_strip_x(&this.terminal_tabs_scroll, step);
                cx.notify();
            }));
        let badge_offset = usize::from(workspace_badge.is_some());
        if let Some(name) = &workspace_badge {
            tabs = tabs.child(
                div()
                    .h(px(22.0))
                    .flex_shrink_0()
                    .px(px(6.0))
                    .mr(px(4.0))
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .rounded(px(metrics.control_radius))
                    .bg(tokens.input_bg)
                    .text_size(px(11.0))
                    .text_color(tokens.fg_primary)
                    .child(truncate_middle(name, 24)),
            );
        }
        for (pos, idx) in visible_slots.into_iter().enumerate() {
            let Some(term) = self.terminals.get(idx) else {
                continue;
            };
            let active = idx == self.active_terminal;
            let tab_item_idx = pos + badge_offset;
            let tab_label = terminal_tab_label(
                idx,
                term.title(),
                &self.agent_terminals,
                self.agent_manager.agents(),
            );
            let mut tab = div()
                .id(("term-tab", idx))
                .h(px(22.0))
                .flex_shrink_0()
                .px(px(8.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .whitespace_nowrap()
                .rounded(px(metrics.control_radius))
                .cursor(CursorStyle::PointingHand)
                .text_size(px(12.0))
                .bg(if active {
                    tokens.active_bg
                } else {
                    gpui::transparent_black()
                })
                .text_color(if active {
                    tokens.fg_primary
                } else {
                    tokens.fg_muted
                })
                .hover(|s| s.bg(tokens.hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, w, cx| {
                        this.active_terminal = idx;
                        this.terminal_tabs_scroll.scroll_to_item(tab_item_idx);
                        this.focus_terminal(w, cx);
                    }),
                );
            tab = match tab_label {
                TerminalTabLabel::Agent {
                    name,
                    badge,
                    status,
                } => tab
                    .child(status_mark(status, 10.0, &tokens))
                    .child(name)
                    .child(
                        div()
                            .px(px(4.0))
                            .rounded(px(metrics.control_radius))
                            .bg(tokens.input_bg)
                            .text_size(px(10.5))
                            .text_color(tokens.fg_primary)
                            .child(badge),
                    ),
                TerminalTabLabel::Standalone(label) => tab.child(label),
            };
            tabs = tabs.child(
                tab.child(
                    div()
                        .id(("term-tab-close", idx))
                        .px(px(3.0))
                        .text_size(px(11.0))
                        .text_color(tokens.fg_muted)
                        .hover(|s| s.text_color(tokens.fg_primary))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, w, cx| {
                                cx.stop_propagation();
                                this.kill_terminal(idx, w, cx);
                            }),
                        )
                        .child(icons::icon(icons::CLOSE, 11.0)),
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
                .rounded(px(metrics.control_radius))
                .cursor(CursorStyle::PointingHand)
                .text_color(tokens.fg_secondary)
                .hover(|s| s.bg(tokens.hover_bg))
                .child(icons::icon(label, 14.0))
        };

        let mut body = div()
            .id("terminal-screen")
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(TERM_PADDING_PX))
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _w, cx| this.on_terminal_scroll(e, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e, w, cx| this.on_terminal_mouse_down(e, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, e, w, cx| this.on_terminal_mouse_down(e, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e, w, cx| this.on_terminal_mouse_down(e, w, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e, _w, cx| this.on_terminal_mouse_up(e, cx)),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, e, _w, cx| this.on_terminal_mouse_up(e, cx)),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, e, _w, cx| this.on_terminal_mouse_up(e, cx)),
            )
            .on_mouse_move(cx.listener(|this, e, _w, cx| this.on_terminal_mouse_move(e, cx)));

        let default_fg = tokens.fg_primary;
        let selection_bg = hsla(self.theme.selection_bg);
        if let Some(term) = self.terminals.get(self.active_terminal) {
            body = body.child(TerminalElement {
                screen: term.screen(focused),
                default_fg,
                selection: term.selection(),
                selection_bg,
                layout: Rc::clone(&self.terminal_layout),
            });
        } else if let Some(err) = &self.terminal_error {
            body = body.child(self.render_terminal_empty_state(cx, Some(err.as_str())));
        } else {
            body = body.child(self.render_terminal_empty_state(cx, None));
        }

        // FrostStudio frames the terminal as an inset card, echoing Warp's block look.
        let frost_card = self.ui_style == UiStyle::FrostStudio;
        if frost_card {
            body = body
                .border_1()
                .border_color(tokens.border_subtle)
                .rounded(px(metrics.control_radius));
        }
        let frame = div()
            .id("terminal-body-frame")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .p(px(if frost_card {
                TERM_FROST_MARGIN_PX
            } else {
                0.0
            }))
            .child(body);

        let panel = div()
            .id("terminal-panel")
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(tokens.editor_bg);
        let panel = match height {
            Some(h) => panel.h(px(h)).flex_shrink_0(),
            None => panel.flex_1().h_full().min_h_0(),
        };

        let panel = if show_header {
            panel.child(
                div()
                    .h(px(metrics.header_height))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .bg(tokens.chrome_bg)
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(11.0))
                                    .text_color(if focused {
                                        tokens.fg_primary
                                    } else {
                                        tokens.fg_muted
                                    })
                                    .child(icons::icon(icons::TERMINAL, 12.0))
                                    .child("TERMINAL"),
                            )
                            .child(tabs),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .when(visible_count > 1, |row| {
                                row.child(
                                    div()
                                        .id("terminal-tabs-scroll-left")
                                        .h(px(22.0))
                                        .px(px(5.0))
                                        .flex()
                                        .items_center()
                                        .rounded(px(metrics.control_radius))
                                        .cursor(CursorStyle::PointingHand)
                                        .text_color(tokens.fg_secondary)
                                        .hover(|s| s.bg(tokens.hover_bg).text_color(tokens.fg_primary))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _e, _w, cx| {
                                                super::scroll_strip_x(
                                                    &this.terminal_tabs_scroll,
                                                    180.0,
                                                );
                                                cx.notify();
                                            }),
                                        )
                                        .child(icons::icon(icons::CHEVRON_LEFT, 11.0)),
                                )
                                .child(
                                    div()
                                        .id("terminal-tabs-scroll-right")
                                        .h(px(22.0))
                                        .px(px(5.0))
                                        .flex()
                                        .items_center()
                                        .rounded(px(metrics.control_radius))
                                        .cursor(CursorStyle::PointingHand)
                                        .text_color(tokens.fg_secondary)
                                        .hover(|s| s.bg(tokens.hover_bg).text_color(tokens.fg_primary))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _e, _w, cx| {
                                                super::scroll_strip_x(
                                                    &this.terminal_tabs_scroll,
                                                    -180.0,
                                                );
                                                cx.notify();
                                            }),
                                        )
                                        .child(icons::icon(icons::CHEVRON_RIGHT, 11.0)),
                                )
                            })
                            .child(header_button("terminal-new", icons::ADD).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, w, cx| this.open_terminal_from_header(w, cx)),
                            ))
                            .child(
                                div()
                                    .id("terminal-maximize")
                                    .h(px(22.0))
                                    .px(px(8.0))
                                    .flex()
                                    .items_center()
                                    .rounded(px(metrics.control_radius))
                                    .cursor(CursorStyle::PointingHand)
                                    .text_color(if self.terminal_maximized {
                                        tokens.fg_primary
                                    } else {
                                        tokens.fg_secondary
                                    })
                                    .hover(|s| s.bg(tokens.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _e, w, cx| {
                                            this.terminal_maximized = !this.terminal_maximized;
                                            this.sync_terminal_sizes(w);
                                            cx.notify();
                                        }),
                                    )
                                    .child(icons::icon(
                                        if self.terminal_maximized {
                                            icons::SCREEN_NORMAL
                                        } else {
                                            icons::SCREEN_FULL
                                        },
                                        12.0,
                                    )),
                            )
                            .child(header_button("terminal-hide", icons::CLOSE).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, w, cx| {
                                    this.terminal_maximized = false;
                                    this.hide_terminal(w, cx);
                                }),
                            )),
                    ),
            )
        } else {
            panel
        };

        panel.child(frame)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TerminalTabLabel {
    Agent {
        name: String,
        badge: &'static str,
        status: AgentStatus,
    },
    Standalone(String),
}

/// Resolves the tab label for terminal `slot`. If an agent owns the slot, mirrors the
/// agents tab bar (status glyph, agent name, harness badge); otherwise falls back to
/// `"{title} {slot + 1}"`.
fn terminal_tab_label(
    slot: usize,
    term_title: &str,
    agent_terminals: &HashMap<u64, usize>,
    agents: &[AgentSessionMeta],
) -> TerminalTabLabel {
    if let Some(agent) = agent_terminals
        .iter()
        .find(|(_, bound)| **bound == slot)
        .and_then(|(agent_id, _)| agents.iter().find(|agent| agent.id == *agent_id))
    {
        TerminalTabLabel::Agent {
            name: agent.name.clone(),
            badge: agent.harness.short_badge(),
            status: agent.status,
        }
    } else {
        TerminalTabLabel::Standalone(format!("{term_title} {}", slot + 1))
    }
}

/// Decides whether a left-mouse interaction should perform local text selection
/// instead of forwarding to the PTY. Local selection is used whenever the running
/// program has not enabled mouse tracking, or whenever Shift is held as an override.
fn should_use_local_selection(shift: bool, mouse_tracking_enabled: bool) -> bool {
    shift || !mouse_tracking_enabled
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn local_selection_decision_respects_mouse_tracking_and_shift_override() {
        assert!(should_use_local_selection(false, false));
        assert!(!should_use_local_selection(false, true));
        assert!(should_use_local_selection(true, true));
        assert!(should_use_local_selection(true, false));
    }

    #[test]
    fn terminal_tab_label_uses_agent_name_badge_and_status_when_owned() {
        let agents = vec![
            AgentSessionMeta {
                id: 1,
                workspace_id: 10,
                name: "Terminal #2".to_owned(),
                harness: AgentHarness::Shell,
                cwd: PathBuf::from("/proj"),
                status: AgentStatus::Working,
            },
            AgentSessionMeta {
                id: 2,
                workspace_id: 10,
                name: "Backend API".to_owned(),
                harness: AgentHarness::Claude,
                cwd: PathBuf::from("/proj"),
                status: AgentStatus::Blocked,
            },
        ];
        let slots = HashMap::from([(1, 0), (2, 3)]);

        assert_eq!(
            terminal_tab_label(0, "bash", &slots, &agents),
            TerminalTabLabel::Agent {
                name: "Terminal #2".to_owned(),
                badge: "TERM",
                status: AgentStatus::Working,
            }
        );
        assert_eq!(
            terminal_tab_label(3, "claude", &slots, &agents),
            TerminalTabLabel::Agent {
                name: "Backend API".to_owned(),
                badge: "CL",
                status: AgentStatus::Blocked,
            }
        );
    }

    #[test]
    fn terminal_tab_label_falls_back_to_title_and_index_for_standalone_slots() {
        let agents = vec![AgentSessionMeta {
            id: 1,
            workspace_id: 10,
            name: "Pi".to_owned(),
            harness: AgentHarness::Pi,
            cwd: PathBuf::from("/proj"),
            status: AgentStatus::Idle,
        }];
        let slots = HashMap::from([(1, 1)]);

        assert_eq!(
            terminal_tab_label(0, "zsh", &slots, &agents),
            TerminalTabLabel::Standalone("zsh 1".to_owned())
        );
    }

    #[test]
    fn terminal_tab_label_falls_back_when_agent_binding_is_stale() {
        let agents: Vec<AgentSessionMeta> = Vec::new();
        let slots = HashMap::from([(99, 2)]);

        assert_eq!(
            terminal_tab_label(2, "bash", &slots, &agents),
            TerminalTabLabel::Standalone("bash 3".to_owned())
        );
    }

    #[test]
    fn encodes_tui_function_alt_and_ctrl_keys() {
        let none = Modifiers::default();
        assert_eq!(
            encode_terminal_key("f1", None, none, false),
            Some(b"\x1bOP".to_vec())
        );
        assert_eq!(
            encode_terminal_key("f5", None, none, false),
            Some(b"\x1b[15~".to_vec())
        );
        assert_eq!(
            encode_terminal_key("f12", None, none, false),
            Some(b"\x1b[24~".to_vec())
        );

        let alt = Modifiers { alt: true, ..none };
        assert_eq!(
            encode_terminal_key("h", None, alt, false),
            Some(b"\x1bh".to_vec())
        );
        assert_eq!(
            encode_terminal_key("1", None, alt, false),
            Some(b"\x1b1".to_vec())
        );

        let ctrl = Modifiers {
            control: true,
            ..none
        };
        assert_eq!(
            encode_terminal_key("b", None, ctrl, false),
            Some(vec![0x02])
        );
        assert_eq!(
            encode_terminal_key("p", None, ctrl, false),
            Some(vec![0x10])
        );
        assert_eq!(
            encode_terminal_key("up", None, ctrl, false),
            Some(b"\x1b[1;5A".to_vec())
        );
    }
}
