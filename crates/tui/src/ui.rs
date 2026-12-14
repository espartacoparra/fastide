//! Pure, zero-I/O `ratatui` renderer for FastIDE TUI.

use git::updater::UpdateStatus;
use git::{DiffKind, DiffRow, GutterMark};
use lsp_client::DiagnosticSeverity;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;
use syntax::{advance_line_state, highlight_line_with_state, LineState};

use crate::app::{
    agent_strip_text, agents_list_start_row, agents_quick_chips, agents_strip_chips,
    git_graph_panes, git_graph_window_start, herdr_focused_workspace, herdr_top_bar_items,
    AgentsQuickAction, ConfirmAction, DraggablePanel, ExplorerPromptKind, FocusPane, GitGraphView,
    HerdrBarHit, MouseDrag, PaletteMode, SidebarTab, TuiApp, AGENTS_HERDR_CHIP_LABEL,
    AGENTS_HERDR_TAB_ROWS, AGENTS_LIST_START_ROW, AGENTS_REFRESH_LABEL, AGENTS_WS_CHIP_LABEL,
};
use crate::layout::{PanelPosition, TerminalPosition};
use crate::theme_ext::{is_light_theme, rgb, rgb_u32, token_color};

pub fn draw(frame: &mut Frame, app: &mut TuiApp) {
    let area = frame.area();
    if area.width < 10 || area.height < 4 {
        return;
    }

    let tab_h = if app.layout.show_tab_bar { 1 } else { 0 };
    let status_h = if app.layout.show_status_bar { 1 } else { 0 };

    // Root vertical layout: [Tab bar (0|1)] [Workspace (fill)] [Status bar (0|1)]
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(tab_h),
            Constraint::Min(2),
            Constraint::Length(status_h),
        ])
        .split(area);

    if tab_h > 0 {
        app.layout_rects.tab_bar = root[0];
        draw_tab_bar(frame, app, root[0]);
    } else {
        app.layout_rects.tab_bar = Rect::default();
        app.layout_rects.update_btn = Rect::default();
    }

    app.layout_rects.workspace_area = root[1];
    app.layout_rects.left_resize = Rect::default();
    app.layout_rects.right_resize = Rect::default();
    app.layout_rects.terminal_resize = Rect::default();

    let left_dragging = matches!(app.mouse_drag, Some(MouseDrag::ResizeLeft));
    let right_dragging = matches!(app.mouse_drag, Some(MouseDrag::ResizeRight));
    let term_dragging = matches!(
        app.mouse_drag,
        Some(MouseDrag::ResizeTerminalBottom | MouseDrag::ResizeTerminalRight)
    );

    // Horizontal split: optional Left / Right sidebars (Explorer and Git can sit on opposite sides)
    let split_panels = app.sidebar_open
        && app.layout.explorer != PanelPosition::Hidden
        && app.layout.git != PanelPosition::Hidden
        && app.layout.explorer != app.layout.git
        && root[1].width >= 72;

    let main_area = if app.sidebar_maximized && app.sidebar_open && root[1].width >= 20 {
        app.layout_rects.sidebar = root[1];
        app.layout_rects.git_sidebar = Rect::default();
        draw_sidebar_pane(frame, app, root[1], None);
        Rect::default()
    } else if split_panels {
        let max_side = root[1].width.saturating_sub(20) / 2;
        let left_w = app.layout.left_width.min(max_side).max(18);
        let right_w = app.layout.right_width.min(max_side).max(18);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(left_w),
                Constraint::Length(1),
                Constraint::Min(16),
                Constraint::Length(1),
                Constraint::Length(right_w),
            ])
            .split(root[1]);
        app.layout_rects.left_resize = cols[1];
        app.layout_rects.right_resize = cols[3];
        if app.layout.explorer == PanelPosition::Left {
            app.layout_rects.sidebar = cols[0];
            app.layout_rects.git_sidebar = cols[4];
            draw_sidebar_pane(frame, app, cols[0], Some(SidebarTab::Explorer));
            draw_vertical_rule(frame, app, cols[1], left_dragging);
            draw_vertical_rule(frame, app, cols[3], right_dragging);
            draw_sidebar_pane(frame, app, cols[4], Some(SidebarTab::Git));
        } else {
            app.layout_rects.git_sidebar = cols[0];
            app.layout_rects.sidebar = cols[4];
            draw_sidebar_pane(frame, app, cols[0], Some(SidebarTab::Git));
            draw_vertical_rule(frame, app, cols[1], left_dragging);
            draw_vertical_rule(frame, app, cols[3], right_dragging);
            draw_sidebar_pane(frame, app, cols[4], Some(SidebarTab::Explorer));
        }
        cols[2]
    } else {
        app.layout_rects.git_sidebar = Rect::default();
        let single_side = if app.layout.explorer != PanelPosition::Hidden {
            app.layout.explorer
        } else {
            app.layout.git
        };
        let show_sidebar =
            app.sidebar_open && single_side != PanelPosition::Hidden && root[1].width >= 44;
        if show_sidebar {
            match single_side {
                PanelPosition::Left => {
                    let sb_w = app.layout.left_width.min(root[1].width / 2).max(18);
                    let cols = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([
                            Constraint::Length(sb_w),
                            Constraint::Length(1),
                            Constraint::Min(10),
                        ])
                        .split(root[1]);
                    app.layout_rects.sidebar = cols[0];
                    app.layout_rects.left_resize = cols[1];
                    draw_sidebar_pane(frame, app, cols[0], None);
                    draw_vertical_rule(frame, app, cols[1], left_dragging);
                    cols[2]
                }
                PanelPosition::Right => {
                    let sb_w = app.layout.right_width.min(root[1].width / 2).max(18);
                    let cols = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([
                            Constraint::Min(10),
                            Constraint::Length(1),
                            Constraint::Length(sb_w),
                        ])
                        .split(root[1]);
                    app.layout_rects.sidebar = cols[2];
                    app.layout_rects.right_resize = cols[1];
                    draw_vertical_rule(frame, app, cols[1], right_dragging);
                    draw_sidebar_pane(frame, app, cols[2], None);
                    cols[0]
                }
                PanelPosition::Hidden => {
                    app.layout_rects.sidebar = Rect::default();
                    root[1]
                }
            }
        } else {
            app.layout_rects.sidebar = Rect::default();
            root[1]
        }
    };

    // Main split: optional Find bar + Editor/Diff + optional Terminal (Bottom or Right)
    let find_h = if app.find_open && app.diff_view.is_none() && app.git_graph_view.is_none() {
        if app.find_with_replace {
            2
        } else {
            1
        }
    } else {
        0
    };

    let term_pos = app.layout.terminal_position;
    if main_area.width == 0 || main_area.height == 0 {
        app.layout_rects.editor = Rect::default();
        app.layout_rects.terminal = Rect::default();
    } else if app.terminal_maximized && app.terminal_open {
        app.layout_rects.editor = Rect::default();
        app.layout_rects.terminal = main_area;
        app.sync_terminal_size();
        draw_terminal(frame, app, main_area);
    } else if app.terminal_open && term_pos == TerminalPosition::Right && main_area.width >= 44 {
        let term_w = app.layout.terminal_width.min(main_area.width / 2).max(20);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Min(16),
                Constraint::Length(1),
                Constraint::Length(term_w),
            ])
            .split(main_area);

        let editor_rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(find_h), Constraint::Min(2)])
            .split(cols[0]);
        if find_h > 0 {
            draw_find_bar(frame, app, editor_rows[0]);
        }
        app.layout_rects.editor = editor_rows[1];
        if app.git_graph_view.is_some() {
            draw_git_graph(frame, app, editor_rows[1]);
        } else if app.diff_view.is_some() {
            draw_diff_view(frame, app, editor_rows[1]);
        } else {
            draw_editor(frame, app, editor_rows[1]);
        }

        app.layout_rects.terminal_resize = cols[1];
        draw_vertical_rule(frame, app, cols[1], term_dragging);
        app.layout_rects.terminal = cols[2];
        app.sync_terminal_size();
        draw_terminal(frame, app, cols[2]);
    } else {
        let show_term =
            app.terminal_open && term_pos == TerminalPosition::Bottom && main_area.height >= 5;
        let term_h = if show_term {
            app.layout
                .terminal_height
                .min(main_area.height.saturating_sub(2))
                .max(4)
        } else {
            0
        };
        let term_rule_h = if show_term { 1 } else { 0 };

        let main_rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(find_h),
                Constraint::Min(2),
                Constraint::Length(term_rule_h),
                Constraint::Length(term_h),
            ])
            .split(main_area);

        if find_h > 0 {
            draw_find_bar(frame, app, main_rows[0]);
        }

        app.layout_rects.editor = main_rows[1];
        if app.git_graph_view.is_some() {
            draw_git_graph(frame, app, main_rows[1]);
        } else if app.diff_view.is_some() {
            draw_diff_view(frame, app, main_rows[1]);
        } else {
            draw_editor(frame, app, main_rows[1]);
        }

        if show_term {
            app.layout_rects.terminal_resize = main_rows[2];
            draw_horizontal_rule(frame, app, main_rows[2], term_dragging);
            app.layout_rects.terminal = main_rows[3];
            app.sync_terminal_size();
            draw_terminal(frame, app, main_rows[3]);
        } else {
            app.layout_rects.terminal = Rect::default();
        }
    }

    if status_h > 0 {
        draw_status_bar(frame, app, root[2]);
    }

    // Floating overlays
    if let Some(hover) = &app.hover_popup {
        draw_hover_popup(frame, app, hover, area);
    }
    if app.focus == FocusPane::Palette {
        draw_palette(frame, app, area);
    } else if app.focus == FocusPane::ConfirmClose {
        draw_confirm_dialog(frame, app, area);
    }
}

fn draw_vertical_rule(frame: &mut Frame, app: &TuiApp, area: Rect, active: bool) {
    let style = if active {
        Style::default()
            .fg(rgb(app.theme.tab_active_fg))
            .bg(rgb(app.theme.palette_selected_bg))
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(rgb(app.theme.panel_border))
            .bg(rgb(app.theme.editor_bg))
    };
    let ch = if active { "┃" } else { "│" };
    let lines: Vec<Line> = (0..area.height)
        .map(|_| Line::from(Span::styled(ch, style)))
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_horizontal_rule(frame: &mut Frame, app: &TuiApp, area: Rect, active: bool) {
    let style = if active {
        Style::default()
            .fg(rgb(app.theme.tab_active_fg))
            .bg(rgb(app.theme.palette_selected_bg))
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(rgb(app.theme.panel_border))
            .bg(rgb(app.theme.editor_bg))
    };
    let ch = if active { "━" } else { "─" };
    let line = Line::from(Span::styled(ch.repeat(area.width as usize), style));
    frame.render_widget(Paragraph::new(line), area);
}

fn draw_tab_bar(frame: &mut Frame, app: &mut TuiApp, area: Rect) {
    app.layout_rects.update_btn = Rect::default();
    let t = &app.theme;
    let bar_bg = rgb(t.tabs_bg);
    let mut spans: Vec<Span> = Vec::new();
    let max_w = area.width as usize;

    // Reserve space for the right-aligned update button if visible.
    let update_control = match &app.update_status {
        UpdateStatus::Available(info) => Some((format!(" ↑ {} ", info.button_label()), true)),
        UpdateStatus::Updating => Some((" Updating... ".to_string(), false)),
        _ => None,
    };
    let update_w = update_control
        .as_ref()
        .map(|(l, _)| l.chars().count())
        .unwrap_or(0);
    let avail_w = max_w.saturating_sub(update_w);

    // Compute tab widths and keep `active_tab` inside the visible window.
    let tab_widths: Vec<usize> = app
        .tabs
        .iter()
        .map(|tab| {
            let dirty = if tab.is_dirty() { 2 } else { 0 };
            2 + dirty + tab.title().chars().count() + 1
        })
        .collect();

    if !app.tabs.is_empty() {
        if app.tab_scroll >= app.tabs.len() {
            app.tab_scroll = app.tabs.len() - 1;
        }
        if app.active_tab < app.tab_scroll {
            app.tab_scroll = app.active_tab;
        }
        // Advance `tab_scroll` until `active_tab` fits inside `avail_w`.
        while app.tab_scroll < app.active_tab {
            let prefix_w = if app.tab_scroll > 0 { 2 } else { 0 };
            let span_w: usize = tab_widths[app.tab_scroll..=app.active_tab].iter().sum();
            let suffix_w = if app.active_tab + 1 < app.tabs.len() {
                2
            } else {
                0
            };
            if prefix_w + span_w + suffix_w <= avail_w {
                break;
            }
            app.tab_scroll += 1;
        }
    }

    // In Agents mode with Herdr active, show the selected Herdr workspace's tabs in the top bar;
    // leaving Agents immediately returns to open-file tabs.
    let herdr_tabs_bar = app.sidebar_open
        && app.sidebar_tab == SidebarTab::Agents
        && app.herdr_snapshot.available;
    let agents_strip = false;
    let file_tab_count = if herdr_tabs_bar { 0 } else { app.tabs.len() };

    let mut used = 0usize;
    if !agents_strip && !herdr_tabs_bar && app.tab_scroll > 0 && avail_w >= 2 {
        spans.push(Span::styled(
            "‹ ",
            Style::default()
                .fg(rgb(t.tab_active_fg))
                .bg(bar_bg)
                .add_modifier(Modifier::BOLD),
        ));
        used += 2;
    }

    let mut rendered_end = app.tab_scroll;
    for (i, tab) in app.tabs.iter().enumerate().take(file_tab_count).skip(app.tab_scroll) {
        let is_active =
            i == app.active_tab && app.diff_view.is_none() && app.git_graph_view.is_none();
        let dirty = if tab.is_dirty() { "● " } else { "" };
        let label = format!(" {dirty}{} ", tab.title());
        let w = label.chars().count();
        let reserve_right = if i + 1 < app.tabs.len() { 2 } else { 0 };
        if used + w + 1 + reserve_right > avail_w && i > app.tab_scroll {
            break;
        }
        let style = if is_active {
            Style::default()
                .fg(rgb(t.tab_active_fg))
                .bg(rgb(t.tab_active_bg))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(rgb(t.tab_inactive_fg))
                .bg(rgb(t.tab_inactive_bg))
        };
        spans.push(Span::styled(label, style));
        spans.push(Span::styled(
            "│",
            Style::default().fg(rgb(t.tab_border)).bg(bar_bg),
        ));
        used += w + 1;
        rendered_end = i + 1;
    }

    if !agents_strip && !herdr_tabs_bar && rendered_end < app.tabs.len() && used + 2 <= avail_w {
        spans.push(Span::styled(
            " ›",
            Style::default()
                .fg(rgb(t.tab_active_fg))
                .bg(bar_bg)
                .add_modifier(Modifier::BOLD),
        ));
        used += 2;
    }

    if agents_strip {
        used += push_agents_strip(&mut spans, app, avail_w.saturating_sub(used), bar_bg);
    }

    if herdr_tabs_bar {
        // Same layout as the click hit-test in `TuiApp::handle_tab_bar_click`.
        for item in herdr_top_bar_items(&app.herdr_snapshot, avail_w) {
            let style = match item.hit {
                HerdrBarHit::Workspace => Style::default()
                    .fg(rgb(t.tab_active_fg))
                    .bg(rgb(t.sidebar_bg))
                    .add_modifier(Modifier::BOLD),
                HerdrBarHit::Tab(idx) if app.herdr_snapshot.tabs[idx].focused => Style::default()
                    .fg(rgb(t.tab_active_fg))
                    .bg(rgb(t.tab_active_bg))
                    .add_modifier(Modifier::BOLD),
                HerdrBarHit::Tab(_) => Style::default()
                    .fg(rgb(t.tab_inactive_fg))
                    .bg(rgb(t.tab_inactive_bg)),
            };
            spans.push(Span::styled(item.label.clone(), style));
            if matches!(item.hit, HerdrBarHit::Tab(_)) {
                spans.push(Span::styled(
                    "│",
                    Style::default().fg(rgb(t.tab_border)).bg(bar_bg),
                ));
            }
            used = item.start + item.width;
        }
    }

    if let Some(diff) = &app.diff_view {
        let label = format!(" Diff: {} ", truncate_str(&diff.title, 28));
        if used + label.chars().count() <= avail_w {
            spans.push(Span::styled(
                label,
                Style::default()
                    .fg(rgb(t.tab_active_fg))
                    .bg(rgb(t.tab_active_bg))
                    .add_modifier(Modifier::BOLD),
            ));
        }
    }

    if app.git_graph_view.is_some() && app.diff_view.is_none() {
        let label = " Git Graph ";
        if used + label.chars().count() <= avail_w {
            spans.push(Span::styled(
                label,
                Style::default()
                    .fg(rgb(t.tab_active_fg))
                    .bg(rgb(t.tab_active_bg))
                    .add_modifier(Modifier::BOLD),
            ));
        }
    }

    // Right-aligned self-update control. Only an available update is clickable.
    if let Some((label, clickable)) = update_control {
        let used_w: usize = spans.iter().map(|s| s.content.chars().count()).sum();
        let label_w = label.chars().count();
        if used_w + label_w <= max_w {
            let pad = max_w - used_w - label_w;
            spans.push(Span::styled(" ".repeat(pad), Style::default().bg(bar_bg)));
            spans.push(Span::styled(
                label,
                Style::default()
                    .fg(rgb(t.status_bar_fg))
                    .bg(rgb(t.status_bar_bg))
                    .add_modifier(Modifier::BOLD),
            ));
            if clickable {
                app.layout_rects.update_btn = Rect::new(
                    area.x.saturating_add((used_w + pad) as u16),
                    area.y,
                    label_w as u16,
                    1,
                );
            }
        }
    }

    let para = Paragraph::new(Line::from(spans)).style(Style::default().bg(bar_bg));
    frame.render_widget(para, area);
}

/// Running-agent chips for the open-files strip. Returns the columns used.
fn push_agents_strip<'a>(
    spans: &mut Vec<Span<'a>>,
    app: &TuiApp,
    avail_w: usize,
    bar_bg: Color,
) -> usize {
    let t = &app.theme;
    if app.running_agents.is_empty() {
        let hint = if app.agents_loading {
            "Scanning agents… · [1] Pi  [2] OpenCode  [3] Agy"
        } else {
            "No running agents · [1] Pi  [2] OpenCode  [3] Agy"
        };
        let text = truncate_str(hint, avail_w);
        let width = text.chars().count();
        spans.push(Span::styled(
            text,
            Style::default().fg(rgb(t.muted_fg)).bg(bar_bg),
        ));
        return width;
    }

    let mut used = 0usize;
    for (idx, (_, width)) in agents_strip_chips(&app.running_agents, avail_w)
        .into_iter()
        .enumerate()
    {
        let style = if idx == app.agents_selected {
            Style::default()
                .fg(rgb(t.tab_active_fg))
                .bg(rgb(t.tab_active_bg))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(rgb(t.tab_inactive_fg))
                .bg(rgb(t.tab_inactive_bg))
        };
        spans.push(Span::styled(agent_strip_text(&app.running_agents[idx]), style));
        spans.push(Span::styled(
            "│",
            Style::default().fg(rgb(t.tab_border)).bg(bar_bg),
        ));
        used += width + 1;
    }
    used
}

fn draw_sidebar_pane(frame: &mut Frame, app: &TuiApp, area: Rect, forced_tab: Option<SidebarTab>) {
    let t = &app.theme;
    let bg = rgb(t.sidebar_bg);
    let fg = rgb(t.sidebar_fg);
    let muted = rgb(t.muted_fg);
    let sel_bg = rgb(t.palette_selected_bg);
    let active_tab = match forced_tab {
        Some(SidebarTab::Git) => SidebarTab::Git,
        Some(SidebarTab::Explorer) => match app.sidebar_tab {
            SidebarTab::Search => SidebarTab::Search,
            SidebarTab::Agents => SidebarTab::Agents,
            _ => SidebarTab::Explorer,
        },
        Some(SidebarTab::Search) => SidebarTab::Search,
        Some(SidebarTab::Agents) => SidebarTab::Agents,
        None => app.sidebar_tab,
    };
    let focused = matches!(
        app.focus,
        FocusPane::Sidebar
            | FocusPane::SearchInput
            | FocusPane::GitCommitInput
            | FocusPane::ExplorerPrompt
    ) && (forced_tab.is_none()
        || (active_tab == SidebarTab::Git) == (app.sidebar_tab == SidebarTab::Git));

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(area);

    // Compact 1-row sidebar tab header
    let mut header_spans = match forced_tab {
        Some(SidebarTab::Git) => vec![sidebar_tab_span(" GIT ", true, t, focused)],
        Some(SidebarTab::Explorer) => vec![
            sidebar_tab_span(" FILES ", active_tab == SidebarTab::Explorer, t, focused),
            Span::styled(" ", Style::default().bg(bg)),
            sidebar_tab_span(" SEARCH ", active_tab == SidebarTab::Search, t, focused),
            Span::styled(" ", Style::default().bg(bg)),
            sidebar_tab_span(" AGENTS ", active_tab == SidebarTab::Agents, t, focused),
        ],
        _ => vec![
            sidebar_tab_span(" FILES ", active_tab == SidebarTab::Explorer, t, focused),
            Span::styled(" ", Style::default().bg(bg)),
            sidebar_tab_span(" SEARCH ", active_tab == SidebarTab::Search, t, focused),
            Span::styled(" ", Style::default().bg(bg)),
            sidebar_tab_span(" GIT ", active_tab == SidebarTab::Git, t, focused),
            Span::styled(" ", Style::default().bg(bg)),
            sidebar_tab_span(" AGENTS ", active_tab == SidebarTab::Agents, t, focused),
        ],
    };
    if active_tab == SidebarTab::Git {
        header_spans.push(Span::styled(
            " [G] Graph",
            Style::default().fg(muted).bg(bg),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(header_spans)).style(Style::default().bg(bg)),
        rows[0],
    );

    let body = rows[1];
    let w = body.width as usize;

    match active_tab {
        SidebarTab::Explorer => {
            let mut lines: Vec<Line> = Vec::new();
            let prompt_h = if app.explorer_prompt.is_some() { 1 } else { 0 };
            let list_h = body.height.saturating_sub(prompt_h) as usize;

            if let Some(tree) = &app.file_tree {
                let slice = tree.visible_slice(app.explorer_scroll, list_h);
                for (offset, row) in slice.iter().enumerate() {
                    let abs_idx = app.explorer_scroll + offset;
                    let is_sel = abs_idx == app.explorer_selected;
                    let indent = "  ".repeat(row.depth.min(8));
                    let glyph = if row.is_dir {
                        if row.expanded {
                            "▾ "
                        } else {
                            "▸ "
                        }
                    } else {
                        "  "
                    };
                    let raw = format!(" {indent}{glyph}{}", row.name);
                    let text = pad_or_truncate(&raw, w);
                    let style = if is_sel && focused {
                        Style::default()
                            .fg(rgb(t.tab_active_fg))
                            .bg(sel_bg)
                            .add_modifier(Modifier::BOLD)
                    } else if is_sel {
                        Style::default().fg(fg).bg(rgb(t.current_line_bg))
                    } else if row.is_dir {
                        Style::default().fg(fg).bg(bg)
                    } else {
                        Style::default().fg(muted).bg(bg)
                    };
                    lines.push(Line::from(Span::styled(text, style)));
                }
            } else {
                lines.push(Line::from(Span::styled(
                    " No folder open",
                    Style::default().fg(muted).bg(bg),
                )));
            }

            if let Some(prompt) = &app.explorer_prompt {
                let label = match prompt.kind {
                    ExplorerPromptKind::NewFile { .. } => "New file: ",
                    ExplorerPromptKind::NewFolder { .. } => "New dir: ",
                    ExplorerPromptKind::Rename { .. } => "Rename: ",
                };
                let text = pad_or_truncate(&format!(" {label}{}", prompt.value.as_str()), w);
                lines.push(Line::from(Span::styled(
                    text,
                    Style::default()
                        .fg(rgb(t.tab_active_fg))
                        .bg(rgb(t.palette_input_bg)),
                )));
                let cx = body.x
                    + (1 + label.len() + prompt.value.cursor_chars()).min(w.saturating_sub(1))
                        as u16;
                let cy = body.y + lines.len().saturating_sub(1) as u16;
                frame.set_cursor_position(Position::new(cx, cy));
            }

            frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), body);
        }
        SidebarTab::Search => {
            let mut lines: Vec<Line> = Vec::new();
            let input_prefix = " / ";
            let input_text =
                pad_or_truncate(&format!("{input_prefix}{}", app.search_query.as_str()), w);
            let input_style = if app.focus == FocusPane::SearchInput {
                Style::default()
                    .fg(rgb(t.tab_active_fg))
                    .bg(rgb(t.palette_input_bg))
            } else {
                Style::default().fg(fg).bg(rgb(t.current_line_bg))
            };
            lines.push(Line::from(Span::styled(input_text, input_style)));

            if app.focus == FocusPane::SearchInput {
                let cx = body.x
                    + (input_prefix.len() + app.search_query.cursor_chars())
                        .min(w.saturating_sub(1)) as u16;
                frame.set_cursor_position(Position::new(cx, body.y));
            }

            let max_rows = body.height.saturating_sub(1) as usize;
            if app.search_results.is_empty() {
                let hint = if app.search_query.is_empty() {
                    " Type to search workspace"
                } else {
                    " No matches"
                };
                lines.push(Line::from(Span::styled(
                    hint,
                    Style::default().fg(muted).bg(bg),
                )));
            } else {
                for (i, m) in app.search_results.iter().take(max_rows).enumerate() {
                    let is_sel = i == app.search_selected && app.focus == FocusPane::Sidebar;
                    let fname = m.path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    let raw = format!(" {fname}:{} {}", m.line, m.preview.trim());
                    let text = pad_or_truncate(&raw, w);
                    let style = if is_sel {
                        Style::default().fg(rgb(t.tab_active_fg)).bg(sel_bg)
                    } else {
                        Style::default().fg(fg).bg(bg)
                    };
                    lines.push(Line::from(Span::styled(text, style)));
                }
            }
            frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), body);
        }
        SidebarTab::Git => {
            let mut lines: Vec<Line> = Vec::new();
            if app.git_repo.is_none() {
                lines.push(Line::from(Span::styled(
                    " Not a git repository",
                    Style::default().fg(muted).bg(bg),
                )));
            } else {
                let accent = rgb(t.tab_active_top_border);
                let header_bg = rgb(t.current_line_bg);
                let border_fg = rgb(t.panel_border);
                let active_fg = rgb(t.tab_active_fg);
                let branch = if app.git_status.branch.is_empty() {
                    if app.git_loading {
                        "loading..."
                    } else {
                        "HEAD"
                    }
                } else {
                    &app.git_status.branch
                };

                if app.git_repos.len() > 1 {
                    // Section header: ` REPOSITORIES (1/N)` + right-aligned `[⋯]`
                    let menu_btn = " [⋯] ";
                    let title = format!(
                        " REPOSITORIES ({}/{})",
                        app.active_git_repo + 1,
                        app.git_repos.len()
                    );
                    let budget = w.saturating_sub(menu_btn.chars().count());
                    lines.push(Line::from(vec![
                        Span::styled(
                            pad_or_truncate(&title, budget),
                            Style::default()
                                .fg(muted)
                                .bg(bg)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            menu_btn,
                            Style::default()
                                .fg(accent)
                                .bg(bg)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]));

                    // Visible repository list (click any row or press 1-9 to switch)
                    for repo_idx in app.git_visible_repo_indices() {
                        let is_active = repo_idx == app.active_git_repo;
                        let rname = app
                            .git_repos
                            .get(repo_idx)
                            .and_then(|r| r.root().file_name())
                            .and_then(|n| n.to_str())
                            .unwrap_or("repo");
                        let row_bg = if is_active { header_bg } else { bg };
                        let right_label = if is_active {
                            format!(" ⎇ {branch} ")
                        } else {
                            format!(" [{}] ", repo_idx + 1)
                        };
                        let right_w = right_label.chars().count().min(w / 2);
                        let right_txt = truncate_str(&right_label, right_w);
                        let left_prefix = if is_active { "▎▾ " } else { " ▸ " };
                        let name_budget =
                            w.saturating_sub(left_prefix.chars().count() + right_txt.chars().count());
                        let name_txt = truncate_str(rname, name_budget);
                        let pad = w.saturating_sub(
                            left_prefix.chars().count()
                                + name_txt.chars().count()
                                + right_txt.chars().count(),
                        );
                        lines.push(Line::from(vec![
                            Span::styled(
                                left_prefix,
                                Style::default()
                                    .fg(if is_active { accent } else { muted })
                                    .bg(row_bg),
                            ),
                            Span::styled(
                                name_txt,
                                Style::default()
                                    .fg(if is_active { active_fg } else { fg })
                                    .bg(row_bg)
                                    .add_modifier(if is_active {
                                        Modifier::BOLD
                                    } else {
                                        Modifier::empty()
                                    }),
                            ),
                            Span::styled(" ".repeat(pad), Style::default().bg(row_bg)),
                            Span::styled(
                                right_txt,
                                Style::default()
                                    .fg(if is_active { accent } else { muted })
                                    .bg(row_bg),
                            ),
                        ]));
                    }
                    lines.push(Line::from(Span::styled(
                        "─".repeat(w),
                        Style::default().fg(border_fg).bg(bg),
                    )));
                } else {
                    // Single repo: `▎ repo-name` + right-aligned clickable `⎇ branch`
                    let repo_name = app
                        .git_repo
                        .as_ref()
                        .and_then(|r| r.root().file_name())
                        .and_then(|n| n.to_str())
                        .unwrap_or("repo");
                    let branch_label = format!(" ⎇ {branch} ");
                    let branch_w = branch_label.chars().count().min(w / 2);
                    let branch_txt = truncate_str(&branch_label, branch_w);
                    let left_prefix = "▎ ";
                    let name_budget = w.saturating_sub(
                        left_prefix.chars().count() + branch_txt.chars().count(),
                    );
                    let name_txt = truncate_str(repo_name, name_budget);
                    let pad = w.saturating_sub(
                        left_prefix.chars().count()
                            + name_txt.chars().count()
                            + branch_txt.chars().count(),
                    );
                    lines.push(Line::from(vec![
                        Span::styled(left_prefix, Style::default().fg(accent).bg(header_bg)),
                        Span::styled(
                            name_txt,
                            Style::default()
                                .fg(active_fg)
                                .bg(header_bg)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" ".repeat(pad), Style::default().bg(header_bg)),
                        Span::styled(
                            branch_txt,
                            Style::default()
                                .fg(accent)
                                .bg(header_bg)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]));
                }

                // Interactive action toolbar: ` [✓ Commit] [↓] [↑] [↻] [⋯]`
                let commit_ready =
                    !app.git_commit_msg.trim().is_empty() && !app.git_status.staged.is_empty();
                let commit_chip_style = if commit_ready {
                    Style::default()
                        .fg(rgb(t.status_bar_fg))
                        .bg(rgb(t.status_bar_bg))
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(active_fg)
                        .bg(header_bg)
                        .add_modifier(Modifier::BOLD)
                };
                let chip_style = Style::default().fg(fg).bg(header_bg);
                let mut tb_spans = vec![
                    Span::styled(" ", Style::default().bg(bg)),
                    Span::styled("[✓ Commit]", commit_chip_style),
                ];
                let mut tb_used = 11usize;
                for chip in ["[↓]", "[↑]", "[↻]", "[⋯]"] {
                    let need = 1 + chip.chars().count();
                    if tb_used + need <= w {
                        tb_spans.push(Span::styled(" ", Style::default().bg(bg)));
                        tb_spans.push(Span::styled(chip, chip_style));
                        tb_used += need;
                    }
                }
                if tb_used < w {
                    tb_spans.push(Span::styled(
                        " ".repeat(w - tb_used),
                        Style::default().bg(bg),
                    ));
                }
                lines.push(Line::from(tb_spans));

                // Framed commit message input row
                let commit_row_idx = lines.len();
                let input_bg = rgb(t.palette_input_bg);
                let commit_focused = app.focus == FocusPane::GitCommitInput;
                let left_bar = if commit_focused { "▎ " } else { "  " };
                let (input_text, input_fg) = if commit_focused {
                    (app.git_commit_msg.as_str(), active_fg)
                } else if app.git_commit_msg.is_empty() {
                    ("Commit message (c)", muted)
                } else {
                    (app.git_commit_msg.as_str(), fg)
                };
                let input_body = pad_or_truncate(input_text, w.saturating_sub(2));
                lines.push(Line::from(vec![
                    Span::styled(
                        left_bar,
                        Style::default()
                            .fg(if commit_focused { accent } else { muted })
                            .bg(input_bg),
                    ),
                    Span::styled(input_body, Style::default().fg(input_fg).bg(input_bg)),
                ]));
                if commit_focused {
                    let cx = body.x
                        + (2 + app.git_commit_msg.chars().count()).min(w.saturating_sub(1)) as u16;
                    frame.set_cursor_position(Position::new(cx, body.y + commit_row_idx as u16));
                }

                // Hairline divider before file changes
                lines.push(Line::from(Span::styled(
                    "─".repeat(w),
                    Style::default().fg(border_fg).bg(bg),
                )));

                let display_rows = app.git_display_rows();
                let header_rows = lines.len();
                let show_hint = body.height as usize > header_rows + 1;
                let max_rows = (body.height as usize)
                    .saturating_sub(header_rows + if show_hint { 1 } else { 0 });

                if app.git_loading && display_rows.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "  Loading changes...",
                        Style::default().fg(muted).bg(bg),
                    )));
                } else if display_rows.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "  ✓ Working tree clean",
                        Style::default().fg(rgb_u32(0x73c991)).bg(bg),
                    )));
                } else {
                    for row in display_rows.iter().skip(app.git_scroll).take(max_rows) {
                        match row {
                            crate::app::GitDisplayRow::SectionHeader { title, staged } => {
                                let hdr_fg = if *staged {
                                    rgb_u32(0x73c991)
                                } else {
                                    muted
                                };
                                let action_btn = if *staged { " [-] " } else { " [+] " };
                                let btn_w = action_btn.chars().count();
                                let txt = pad_or_truncate(
                                    &format!(" ▾ {title}"),
                                    w.saturating_sub(btn_w),
                                );
                                lines.push(Line::from(vec![
                                    Span::styled(
                                        txt,
                                        Style::default()
                                            .fg(hdr_fg)
                                            .bg(bg)
                                            .add_modifier(Modifier::BOLD),
                                    ),
                                    Span::styled(
                                        action_btn,
                                        Style::default()
                                            .fg(hdr_fg)
                                            .bg(bg)
                                            .add_modifier(Modifier::BOLD),
                                    ),
                                ]));
                            }
                            crate::app::GitDisplayRow::File {
                                flat_idx,
                                staged,
                                entry,
                            } => {
                                let is_sel = *flat_idx == app.git_selected && focused;
                                let row_bg = if is_sel { sel_bg } else { bg };
                                let badge_fg = if is_sel {
                                    active_fg
                                } else {
                                    git_status_color(entry.code, *staged)
                                };
                                let name_fg = if is_sel { active_fg } else { fg };
                                let prefix = if is_sel { "▎ " } else { "  " };
                                let badge = format!(" {} ", entry.code);
                                let prefix_w = prefix.chars().count();
                                let badge_w = badge.chars().count();
                                let content_budget = w.saturating_sub(prefix_w + badge_w);

                                let fname = entry.file_name();
                                let dir = if let Some(orig) = &entry.orig_path {
                                    format!("← {orig}")
                                } else {
                                    entry.dir_name().to_string()
                                };

                                let fname_txt = truncate_str(fname, content_budget);
                                let fname_w = fname_txt.chars().count();
                                let mut spans = vec![
                                    Span::styled(
                                        prefix,
                                        Style::default()
                                            .fg(if is_sel { accent } else { muted })
                                            .bg(row_bg),
                                    ),
                                    Span::styled(fname_txt, Style::default().fg(name_fg).bg(row_bg)),
                                ];
                                let mut used = fname_w;
                                if !dir.is_empty() && used + 2 < content_budget {
                                    let dir_budget = content_budget.saturating_sub(used + 2);
                                    let dir_txt = truncate_str(&dir, dir_budget);
                                    used += 2 + dir_txt.chars().count();
                                    spans.push(Span::styled(
                                        format!("  {dir_txt}"),
                                        Style::default().fg(muted).bg(row_bg),
                                    ));
                                }
                                let pad = content_budget.saturating_sub(used);
                                if pad > 0 {
                                    spans.push(Span::styled(
                                        " ".repeat(pad),
                                        Style::default().bg(row_bg),
                                    ));
                                }
                                spans.push(Span::styled(
                                    badge,
                                    Style::default()
                                        .fg(badge_fg)
                                        .bg(row_bg)
                                        .add_modifier(Modifier::BOLD),
                                ));
                                lines.push(Line::from(spans));
                            }
                        }
                    }
                }

                if show_hint {
                    while lines.len() < body.height.saturating_sub(1) as usize {
                        lines.push(Line::from(Span::styled("", Style::default().bg(bg))));
                    }
                    let hint = if app.git_repos.len() > 1 {
                        " 1-9:repo Spc:stg a/u:all b:br"
                    } else {
                        " ↵:diff Spc:stg a/u:all b:br d:x"
                    };
                    lines.push(Line::from(Span::styled(
                        pad_or_truncate(hint, w),
                        Style::default().fg(muted).bg(header_bg),
                    )));
                }
            }
            frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), body);
        }
        SidebarTab::Agents => draw_agents_sidebar(frame, app, body, focused),
    }
}

/// Lines explaining why Herdr is unavailable, as `(text, color)`. Empty when there is no error.
/// A missing binary and an inactive server need different fixes, so they get different hints.
fn herdr_error_lines(error: Option<&str>, title: Color, muted: Color) -> Vec<(String, Color)> {
    let Some(error) = error else {
        return Vec::new();
    };
    if error.contains("not found") {
        vec![
            (" Herdr not installed".to_string(), title),
            (format!(" {error}"), muted),
            (" Install herdr, then press r".to_string(), muted),
        ]
    } else {
        vec![
            (" Herdr server inactive".to_string(), title),
            (format!(" {error}"), muted),
            (" Press h to launch Herdr".to_string(), muted),
        ]
    }
}

/// Agents sidebar body: harness launch chips, refresh and status, then the running-agent list.
fn draw_agents_sidebar(frame: &mut Frame, app: &TuiApp, body: Rect, focused: bool) {
    let t = &app.theme;
    let bg = rgb(t.sidebar_bg);
    let fg = rgb(t.sidebar_fg);
    let muted = rgb(t.muted_fg);
    let accent = rgb(t.tab_active_top_border);
    let active_fg = rgb(t.tab_active_fg);
    let sel_bg = rgb(t.palette_selected_bg);
    let row_bg = rgb(t.current_line_bg);
    let w = body.width as usize;
    let mut lines: Vec<Line> = Vec::new();

    // Row 0: harness chips; the preferred harness is highlighted.
    let mut launch_spans: Vec<Span> = Vec::new();
    let mut col = 0usize;
    for (row, start, label, action) in agents_quick_chips() {
        if row != 0 {
            continue;
        }
        if start > col {
            launch_spans.push(Span::styled(" ".repeat(start - col), Style::default().bg(bg)));
        }
        let style = match action {
            AgentsQuickAction::Launch(harness) if harness == app.preferred_agent_harness => {
                Style::default()
                    .fg(active_fg)
                    .bg(row_bg)
                    .add_modifier(Modifier::BOLD)
            }
            _ => Style::default().fg(fg).bg(bg),
        };
        launch_spans.push(Span::styled(label, style));
        col = start + label.chars().count();
    }
    if col < w {
        launch_spans.push(Span::styled(" ".repeat(w - col), Style::default().bg(bg)));
    }
    lines.push(Line::from(launch_spans));

    // Row 1: [h] Herdr, refresh chip, then the herdr/local scan status.
    let herdr_ok = app.herdr_snapshot.available;
    let total = if herdr_ok {
        app.herdr_snapshot.agents.len()
    } else {
        app.running_agents.len()
    };
    let loading_tag = if app.agents_loading { " · syncing…" } else { "" };
    let status = if herdr_ok {
        format!(" {AGENTS_HERDR_CHIP_LABEL} · {total} live{loading_tag}")
    } else {
        format!(" {AGENTS_HERDR_CHIP_LABEL} · {total} local{loading_tag}")
    };
    let refresh_w = AGENTS_REFRESH_LABEL.chars().count() + 1;
    lines.push(Line::from(vec![
        Span::styled(" ", Style::default().bg(bg)),
        Span::styled(
            AGENTS_REFRESH_LABEL,
            Style::default().fg(muted).bg(bg).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            pad_or_truncate(&status, w.saturating_sub(refresh_w)),
            Style::default().fg(fg).bg(bg),
        ),
    ]));

    // Rows from the list start on: Herdr workspace/tabs header + ALL live agents (or fallback local processes).
    // The start row comes from the same helper the mouse hit-test uses.
    let list_start = agents_list_start_row(app);
    let visible = (body.height as usize).saturating_sub(list_start).max(1);
    if herdr_ok {
        if let Some(ws) = herdr_focused_workspace(&app.herdr_snapshot) {
            let ws_tabs: Vec<&workspace::HerdrTab> = app
                .herdr_snapshot
                .tabs
                .iter()
                .filter(|tab| tab.workspace_id == ws.workspace_id)
                .collect();
            let ws_header = format!(
                " {AGENTS_WS_CHIP_LABEL} WS #{}: {} ({}t)",
                ws.number,
                ws.label,
                ws_tabs.len()
            );
            lines.push(Line::from(Span::styled(
                pad_or_truncate(&ws_header, w),
                Style::default()
                    .fg(accent)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            )));
            for tab in ws_tabs.iter().take(AGENTS_HERDR_TAB_ROWS) {
                let marker = if tab.focused { "▸" } else { " " };
                let tab_line = format!(" {marker}{}. {}", tab.number, tab.title);
                lines.push(Line::from(Span::styled(
                    pad_or_truncate(&tab_line, w),
                    Style::default()
                        .fg(if tab.focused { active_fg } else { muted })
                        .bg(bg),
                )));
            }
        }
        if app.herdr_snapshot.agents.is_empty() {
            lines.push(Line::from(Span::styled(
                " No live herdr agents",
                Style::default().fg(muted).bg(bg),
            )));
            lines.push(Line::from(Span::styled(
                " Press h for Herdr or 1-3",
                Style::default().fg(muted).bg(bg),
            )));
        } else {
            let start = app.agents_scroll.min(total.saturating_sub(visible));
            for (idx, agent) in app
                .herdr_snapshot
                .agents
                .iter()
                .enumerate()
                .skip(start)
                .take(visible)
            {
                let is_sel = idx == app.agents_selected;
                let line_bg = if is_sel && focused {
                    sel_bg
                } else if is_sel {
                    row_bg
                } else {
                    bg
                };
                let name_fg = if is_sel && focused { active_fg } else { fg };
                let st_color = match agent.status {
                    workspace::HerdrAgentStatus::Working => Color::Cyan,
                    workspace::HerdrAgentStatus::Blocked => Color::Yellow,
                    workspace::HerdrAgentStatus::Done => Color::Green,
                    workspace::HerdrAgentStatus::Idle => accent,
                    workspace::HerdrAgentStatus::Unknown => muted,
                };
                let prefix = format!(" {} [{}] ", agent.status.icon(), agent.agent);
                let label = format!("{} ", agent.title);
                let pane = format!("{} ", agent.pane_id);
                let ws_tag = if agent.workspace_match { "[ws] " } else { "" };
                let fixed_w = prefix.chars().count()
                    + label.chars().count()
                    + pane.chars().count()
                    + ws_tag.chars().count();
                let mut row_spans = vec![
                    Span::styled(
                        prefix,
                        Style::default()
                            .fg(st_color)
                            .bg(line_bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(label, Style::default().fg(name_fg).bg(line_bg)),
                    Span::styled(pane, Style::default().fg(muted).bg(line_bg)),
                ];
                if !ws_tag.is_empty() {
                    row_spans.push(Span::styled(
                        ws_tag,
                        Style::default().fg(accent).bg(line_bg),
                    ));
                }
                if fixed_w < w {
                    row_spans.push(Span::styled(
                        " ".repeat(w - fixed_w),
                        Style::default().bg(line_bg),
                    ));
                }
                lines.push(Line::from(row_spans));
            }
        }
    } else if app.running_agents.is_empty() {
        let error_lines = herdr_error_lines(app.herdr_snapshot.error.as_deref(), accent, muted);
        if !error_lines.is_empty() {
            for (text, color) in error_lines {
                lines.push(Line::from(Span::styled(
                    pad_or_truncate(&text, w),
                    Style::default().fg(color).bg(bg),
                )));
            }
        } else {
            let (first, second) = if app.agents_loading {
                (" Syncing with herdr…", "")
            } else {
                (" Herdr not active", " Press h for Herdr or 1-3")
            };
            lines.push(Line::from(Span::styled(first, Style::default().fg(muted).bg(bg))));
            if !second.is_empty() {
                lines.push(Line::from(Span::styled(second, Style::default().fg(muted).bg(bg))));
            }
        }
    } else {
        let start = app.agents_scroll.min(total.saturating_sub(visible));
        debug_assert_eq!(list_start, AGENTS_LIST_START_ROW);
        for (idx, agent) in app.running_agents.iter().enumerate().skip(start).take(visible) {
            let is_sel = idx == app.agents_selected;
            let line_bg = if is_sel && focused {
                sel_bg
            } else if is_sel {
                row_bg
            } else {
                bg
            };
            let name_fg = if is_sel && focused { active_fg } else { fg };
            let badge = format!(" [{}] ", agent.harness.badge());
            let name = format!("{} ", agent.name);
            let pid = format!("#{} ", agent.pid);
            let ws_tag = if agent.workspace_match { "[ws] " } else { "" };
            let fixed_w = badge.chars().count()
                + name.chars().count()
                + pid.chars().count()
                + ws_tag.chars().count();
            let location = agent
                .cwd
                .as_ref()
                .map(|cwd| cwd.display().to_string())
                .unwrap_or_else(|| agent.command_line.clone());
            let detail = truncate_middle(&location, w.saturating_sub(fixed_w));
            let used = fixed_w + detail.chars().count();

            let mut spans = vec![
                Span::styled(
                    badge,
                    Style::default()
                        .fg(accent)
                        .bg(line_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    name,
                    Style::default().fg(name_fg).bg(line_bg).add_modifier(if is_sel {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
                ),
                Span::styled(pid, Style::default().fg(muted).bg(line_bg)),
            ];
            if agent.workspace_match {
                spans.push(Span::styled(ws_tag, Style::default().fg(accent).bg(line_bg)));
            }
            spans.push(Span::styled(detail, Style::default().fg(muted).bg(line_bg)));
            spans.push(Span::styled(
                " ".repeat(w.saturating_sub(used)),
                Style::default().bg(line_bg),
            ));
            lines.push(Line::from(spans));
        }
    }

    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), body);
}

/// Shortens `s` to `max_chars` by eliding the middle, keeping both ends (paths read best this way).
fn truncate_middle(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    if max_chars <= 1 {
        return truncate_str(s, max_chars);
    }
    let keep = max_chars - 1;
    let tail = keep / 2;
    let head = keep - tail;
    let head_text: String = s.chars().take(head).collect();
    let tail_text: String = s.chars().skip(count - tail).collect();
    format!("{head_text}…{tail_text}")
}

fn git_status_color(code: char, staged: bool) -> ratatui::style::Color {
    if staged {
        return rgb_u32(0x73c991);
    }
    match code {
        'M' => rgb_u32(0xe2c08d),
        'A' | '?' | 'U' => rgb_u32(0x73c991),
        'D' => rgb_u32(0xf14c4c),
        'R' | 'C' => rgb_u32(0x4ec9b0),
        _ => rgb_u32(0xe2c08d),
    }
}

fn sidebar_tab_span<'a>(label: &'a str, active: bool, t: &theme::Theme, focused: bool) -> Span<'a> {
    if active {
        Span::styled(
            label,
            Style::default()
                .fg(rgb(t.tab_active_fg))
                .bg(if focused {
                    rgb(t.palette_selected_bg)
                } else {
                    rgb(t.current_line_bg)
                })
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            label,
            Style::default().fg(rgb(t.muted_fg)).bg(rgb(t.sidebar_bg)),
        )
    }
}

fn draw_find_bar(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let t = &app.theme;
    let bg = rgb(t.palette_bg);
    let input_bg = rgb(t.palette_input_bg);
    let fg = rgb(t.tab_active_fg);
    let muted = rgb(t.muted_fg);

    let (cur, total) = app
        .active_editor()
        .map(|e| {
            let tot = e.find_matches.len();
            let idx = if tot == 0 { 0 } else { e.find_index + 1 };
            (idx, tot)
        })
        .unwrap_or((0, 0));

    let find_prefix = " Find: ";
    let count_str = format!("  [{cur}/{total}]  Enter:next  Esc:close");
    let mut lines = vec![Line::from(vec![
        Span::styled(find_prefix, Style::default().fg(muted).bg(bg)),
        Span::styled(
            app.find_query.as_str().to_string(),
            Style::default()
                .fg(fg)
                .bg(if app.focus == FocusPane::FindInput {
                    input_bg
                } else {
                    bg
                }),
        ),
        Span::styled(count_str, Style::default().fg(muted).bg(bg)),
    ])];

    if app.find_with_replace && area.height >= 2 {
        let rep_prefix = " Replace: ";
        lines.push(Line::from(vec![
            Span::styled(rep_prefix, Style::default().fg(muted).bg(bg)),
            Span::styled(
                app.replace_query.as_str().to_string(),
                Style::default()
                    .fg(fg)
                    .bg(if app.focus == FocusPane::ReplaceInput {
                        input_bg
                    } else {
                        bg
                    }),
            ),
            Span::styled(
                "  Tab:switch  Enter:one  Ctrl+Enter:all",
                Style::default().fg(muted).bg(bg),
            ),
        ]));
    }

    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), area);

    if app.focus == FocusPane::FindInput {
        let cx = area.x
            + (find_prefix.len() + app.find_query.cursor_chars())
                .min(area.width.saturating_sub(1) as usize) as u16;
        frame.set_cursor_position(Position::new(cx, area.y));
    } else if app.focus == FocusPane::ReplaceInput && area.height >= 2 {
        let cx = area.x
            + (10 + app.replace_query.cursor_chars()).min(area.width.saturating_sub(1) as usize)
                as u16;
        frame.set_cursor_position(Position::new(cx, area.y + 1));
    }
}

fn draw_editor(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let t = &app.theme;
    let bg = rgb(t.editor_bg);
    let cur_line_bg = rgb(t.current_line_bg);
    let sel_bg = rgb(t.selection_bg);
    let gutter_bg = rgb(t.gutter_bg);
    let ln_fg = rgb(t.line_number);
    let ln_active_fg = rgb(t.line_number_active);
    let is_light = is_light_theme(t);

    let Some(ed) = app.active_editor() else {
        frame.render_widget(Paragraph::new("").style(Style::default().bg(bg)), area);
        return;
    };

    let (cursor_line, cursor_col) = ed.cursor_line_col();
    let total_lines = ed.buffer.line_count();
    let gutter_w = app.editor_gutter_width();
    let digits = gutter_w.saturating_sub(4) as usize;
    let vp_rows = area.height as usize;
    let has_scrollbar = total_lines > vp_rows && area.width > gutter_w.saturating_add(2);
    let code_w = area
        .width
        .saturating_sub(gutter_w)
        .saturating_sub(u16::from(has_scrollbar)) as usize;

    let sel_range = ed.selections.primary().range();
    let has_sel = !sel_range.is_empty();

    let mut lines: Vec<Line> = Vec::with_capacity(vp_rows);

    let mut line_state = LineState::default();
    if ed.scroll_y > 0 {
        let scan_start = ed.scroll_y.saturating_sub(400);
        for prev_idx in scan_start..ed.scroll_y {
            if let Some(prev_raw) = ed.buffer.line_text(prev_idx) {
                let trimmed = prev_raw.trim_end_matches(&['\r', '\n'][..]);
                line_state = advance_line_state(trimmed, ed.language, line_state);
            }
        }
    }

    for row_idx in 0..vp_rows {
        let line_idx = ed.scroll_y + row_idx;
        if line_idx >= total_lines {
            lines.push(Line::from(vec![Span::styled(
                format!(" {:>digits$}   ", "~"),
                Style::default().fg(rgb(t.muted_fg)).bg(gutter_bg),
            )]));
            continue;
        }

        let is_cur = line_idx == cursor_line;
        let line_bg = if is_cur { cur_line_bg } else { bg };

        // Diagnostic indicator for this line
        let best_diag = ed
            .diagnostics
            .iter()
            .filter(|d| d.line == line_idx)
            .min_by_key(|d| match d.severity {
                DiagnosticSeverity::Error => 0,
                DiagnosticSeverity::Warning => 1,
                DiagnosticSeverity::Info => 2,
                DiagnosticSeverity::Hint => 3,
            });
        let diag_sev = best_diag.map(|d| d.severity);
        let (diag_ch, diag_color) = match diag_sev {
            Some(DiagnosticSeverity::Error) => ("●", rgb_u32(0xf14c4c)),
            Some(DiagnosticSeverity::Warning) => ("●", rgb_u32(0xcca700)),
            Some(_) => ("●", rgb_u32(0x3794ff)),
            None => (" ", gutter_bg),
        };

        // Git gutter marker
        let (git_ch, git_color) = match ed.git_markers.get(&line_idx) {
            Some(GutterMark::Added) => ("▎", rgb_u32(0x73c991)),
            Some(GutterMark::Modified) => ("▎", rgb_u32(0x3794ff)),
            Some(GutterMark::Deleted) => ("▁", rgb_u32(0xf14c4c)),
            None => (" ", gutter_bg),
        };

        let mut spans: Vec<Span> = Vec::new();
        spans.push(Span::styled(
            diag_ch,
            Style::default().fg(diag_color).bg(gutter_bg),
        ));
        spans.push(Span::styled(
            format!("{:>digits$} ", line_idx + 1),
            Style::default()
                .fg(if is_cur { ln_active_fg } else { ln_fg })
                .bg(gutter_bg),
        ));
        spans.push(Span::styled(
            git_ch,
            Style::default().fg(git_color).bg(gutter_bg),
        ));
        spans.push(Span::styled(" ", Style::default().bg(line_bg)));

        let line_start = ed.buffer.line_start_offset(line_idx).unwrap_or(0);
        let raw_line = ed.buffer.line_text(line_idx).unwrap_or_default();
        let line_text = raw_line.trim_end_matches(&['\r', '\n'][..]);
        let (tokens, next_state) = highlight_line_with_state(line_text, ed.language, line_state);
        line_state = next_state;

        // Render visible horizontal window [scroll_x .. scroll_x + code_w]
        let mut col_pos = 0usize;
        for tok in tokens {
            let slice = &line_text[tok.range.clone()];
            let fg = token_color(tok.kind, &t.name, is_light);
            for (rel_b, ch) in slice.char_indices() {
                if col_pos >= ed.scroll_x + code_w {
                    break;
                }
                if col_pos >= ed.scroll_x {
                    let abs_b = line_start + tok.range.start + rel_b;
                    let in_sel = has_sel && abs_b >= sel_range.start && abs_b < sel_range.end;
                    let in_find = !in_sel
                        && ed
                            .find_matches
                            .iter()
                            .any(|r| abs_b >= r.start && abs_b < r.end);
                    let cell_bg = if in_sel {
                        sel_bg
                    } else if in_find {
                        rgb_u32(0x515c6a)
                    } else {
                        line_bg
                    };
                    let display = if ch == '\t' { ' ' } else { ch };
                    spans.push(Span::styled(
                        display.to_string(),
                        Style::default().fg(fg).bg(cell_bg),
                    ));
                }
                col_pos += 1;
            }
        }

        // Error Lens inline diagnostic or GitLens inline blame at end of line
        let remaining_cols = (ed.scroll_x + code_w).saturating_sub(col_pos.max(ed.scroll_x));
        let mut rendered_inline = false;
        if app.error_lens_enabled && remaining_cols > 4 {
            if let Some(d) = best_diag {
                let first_line = d.message.lines().next().unwrap_or("").trim();
                if !first_line.is_empty() {
                    let prefix = "  ";
                    let avail = remaining_cols.saturating_sub(prefix.len());
                    if avail > 2 {
                        let shown: String = if first_line.chars().count() > avail {
                            let cut: String =
                                first_line.chars().take(avail.saturating_sub(1)).collect();
                            format!("{prefix}{cut}…")
                        } else {
                            format!("{prefix}{first_line}")
                        };
                        let shown_cols = shown.chars().count();
                        spans.push(Span::styled(
                            shown,
                            Style::default().fg(diag_color).bg(line_bg),
                        ));
                        col_pos = col_pos.max(ed.scroll_x) + shown_cols;
                        rendered_inline = true;
                    }
                }
            }
        }
        if !rendered_inline && is_cur && remaining_cols > 6 {
            if let Some(blame) = ed.blame_lines.get(&line_idx) {
                let now_secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let inline = blame.format_inline(now_secs);
                let prefix = "  ";
                let avail = remaining_cols.saturating_sub(prefix.len());
                if avail > 4 {
                    let shown: String = if inline.chars().count() > avail {
                        let cut: String = inline.chars().take(avail.saturating_sub(1)).collect();
                        format!("{prefix}{cut}…")
                    } else {
                        format!("{prefix}{inline}")
                    };
                    let shown_cols = shown.chars().count();
                    spans.push(Span::styled(
                        shown,
                        Style::default().fg(rgb(t.muted_fg)).bg(line_bg),
                    ));
                    col_pos = col_pos.max(ed.scroll_x) + shown_cols;
                }
            }
        }

        // Fill remainder of current line with cur_line_bg
        if is_cur && col_pos < ed.scroll_x + code_w {
            let pad = (ed.scroll_x + code_w) - col_pos.max(ed.scroll_x);
            if pad > 0 {
                spans.push(Span::styled(
                    " ".repeat(pad),
                    Style::default().bg(cur_line_bg),
                ));
            }
        }

        lines.push(Line::from(spans));
    }

    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), area);

    // Vertical scrollbar on the rightmost column when file exceeds viewport height
    if has_scrollbar && vp_rows > 0 {
        let sb_x = area.x + area.width - 1;
        let max_scroll = total_lines.saturating_sub(vp_rows).max(1);
        let thumb_h = ((vp_rows * vp_rows) / total_lines.max(1)).clamp(1, vp_rows);
        let thumb_range = vp_rows.saturating_sub(thumb_h);
        let thumb_top = (ed.scroll_y.min(max_scroll) * thumb_range) / max_scroll;
        let track_style = Style::default().fg(rgb(t.panel_border)).bg(bg);
        let thumb_style = Style::default().fg(rgb(t.tab_active_top_border)).bg(bg);
        let buf = frame.buffer_mut();
        for row_idx in 0..vp_rows {
            let y = area.y + row_idx as u16;
            if let Some(cell) = buf.cell_mut(Position::new(sb_x, y)) {
                let is_thumb = row_idx >= thumb_top && row_idx < thumb_top + thumb_h;
                cell.set_symbol(if is_thumb { "█" } else { "│" });
                cell.set_style(if is_thumb { thumb_style } else { track_style });
            }
        }
    }

    // Place terminal cursor when editor has focus
    if app.focus == FocusPane::Editor
        && cursor_line >= ed.scroll_y
        && cursor_line < ed.scroll_y + vp_rows
        && cursor_col >= ed.scroll_x
        && cursor_col < ed.scroll_x + code_w
    {
        let cx = area.x + gutter_w + (cursor_col - ed.scroll_x) as u16;
        let cy = area.y + (cursor_line - ed.scroll_y) as u16;
        frame.set_cursor_position(Position::new(cx, cy));
    }
}

/// Colors shared by the unified diff body and the Git Graph diff pane.
#[derive(Debug, Clone, Copy)]
struct DiffColors {
    bg: Color,
    fg: Color,
    muted: Color,
    border: Color,
    del_bg: Color,
    del_fg: Color,
    add_bg: Color,
    add_fg: Color,
    hunk_bg: Color,
    hunk_fg: Color,
    empty_bg: Color,
}

fn diff_colors(app: &TuiApp) -> DiffColors {
    let t = &app.theme;
    let light = is_light_theme(t);
    let pick = |light_hex: u32, dark_hex: u32| rgb_u32(if light { light_hex } else { dark_hex });
    DiffColors {
        bg: rgb(t.editor_bg),
        fg: rgb(t.editor_fg),
        muted: rgb(t.muted_fg),
        border: rgb(t.panel_border),
        del_bg: pick(0xffeef0, 0x3a1d1d),
        del_fg: pick(0x9e1c23, 0xf8b4b4),
        add_bg: pick(0xe6ffed, 0x1b3324),
        add_fg: pick(0x165b33, 0xa7f3d0),
        hunk_bg: pick(0xddf4ff, 0x1f2d3d),
        hunk_fg: pick(0x0969da, 0x75beff),
        empty_bg: rgb(t.sidebar_bg),
    }
}

fn draw_diff_view(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let t = &app.theme;
    let Some(diff) = &app.diff_view else {
        return;
    };
    if area.height == 0 || area.width < 10 {
        return;
    }
    let colors = diff_colors(app);

    let total_w = area.width as usize;
    let side_by_side = total_w >= 48;
    let left_w = total_w.saturating_sub(1) / 2;
    let right_w = total_w.saturating_sub(1).saturating_sub(left_w);

    let header_bg = rgb(t.tabs_bg);
    let header_style = Style::default()
        .fg(rgb(t.tab_active_fg))
        .bg(header_bg)
        .add_modifier(Modifier::BOLD);

    let mut lines: Vec<Line> = Vec::with_capacity(area.height as usize);
    let right_title = if diff.staged {
        if right_w >= 32 {
            format!(" Staged (Index) — {}", diff.file_name)
        } else {
            format!(" Staged — {}", diff.file_name)
        }
    } else if right_w >= 36 {
        format!(" Modified (Working Tree) — {}", diff.file_name)
    } else {
        format!(" Modified — {}", diff.file_name)
    };
    let left_title = format!(" Original — {}", diff.file_name);

    if side_by_side {
        lines.push(Line::from(vec![
            Span::styled(pad_or_truncate(&left_title, left_w), header_style),
            Span::styled("│", Style::default().fg(colors.border).bg(header_bg)),
            Span::styled(pad_or_truncate(&right_title, right_w), header_style),
        ]));
    } else {
        lines.push(Line::from(Span::styled(
            pad_or_truncate(&format!(" Diff: {} (Esc: close)", diff.title), total_w),
            header_style,
        )));
    }

    let body_h = area.height.saturating_sub(1) as usize;
    lines.extend(diff_body_lines(
        &diff.rows,
        diff.scroll,
        body_h,
        total_w,
        &colors,
    ));
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(colors.bg)),
        area,
    );
}

/// Side-by-side rows for a diff body starting at `scroll` (unified when narrower than 48 columns).
fn diff_body_lines(
    rows: &[DiffRow],
    scroll: usize,
    height: usize,
    total_w: usize,
    colors: &DiffColors,
) -> Vec<Line<'static>> {
    let c = *colors;
    if rows.is_empty() {
        return vec![Line::from(Span::styled(
            pad_or_truncate(" No textual changes to show.", total_w),
            Style::default().fg(c.muted).bg(c.bg),
        ))];
    }

    let side_by_side = total_w >= 48;
    let left_w = total_w.saturating_sub(1) / 2;
    let right_w = total_w.saturating_sub(1).saturating_sub(left_w);
    let sep_style = Style::default().fg(c.border).bg(c.bg);
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(height.min(rows.len()));

    for row in rows.iter().skip(scroll).take(height) {
        if row.kind == DiffKind::Hunk {
            lines.push(Line::from(Span::styled(
                pad_or_truncate(&format!(" {}", row.header), total_w),
                Style::default()
                    .fg(c.hunk_fg)
                    .bg(c.hunk_bg)
                    .add_modifier(Modifier::BOLD),
            )));
            continue;
        }

        if side_by_side {
            let left_changed = row.old.is_some() && row.kind != DiffKind::Context;
            let right_changed = row.new.is_some() && row.kind != DiffKind::Context;

            let (l_txt, l_style) = match &row.old {
                Some(cell) => {
                    let clean = cell.text.replace('\t', "    ");
                    let raw = format!("{:>4} {clean}", cell.line_no);
                    let st = if left_changed {
                        Style::default().fg(c.del_fg).bg(c.del_bg)
                    } else {
                        Style::default().fg(c.fg).bg(c.bg)
                    };
                    (pad_or_truncate(&raw, left_w), st)
                }
                None => (" ".repeat(left_w), Style::default().bg(c.empty_bg)),
            };

            let (r_txt, r_style) = match &row.new {
                Some(cell) => {
                    let clean = cell.text.replace('\t', "    ");
                    let raw = format!("{:>4} {clean}", cell.line_no);
                    let st = if right_changed {
                        Style::default().fg(c.add_fg).bg(c.add_bg)
                    } else {
                        Style::default().fg(c.fg).bg(c.bg)
                    };
                    (pad_or_truncate(&raw, right_w), st)
                }
                None => (" ".repeat(right_w), Style::default().bg(c.empty_bg)),
            };

            lines.push(Line::from(vec![
                Span::styled(l_txt, l_style),
                Span::styled("│", sep_style),
                Span::styled(r_txt, r_style),
            ]));
        } else {
            // Narrow terminal fallback: unified single-column view.
            let (prefix, text, style) = match (&row.old, &row.new, row.kind) {
                (Some(old), None, _) => (
                    "-",
                    old.text.replace('\t', "    "),
                    Style::default().fg(c.del_fg).bg(c.del_bg),
                ),
                (None, Some(new), _) => (
                    "+",
                    new.text.replace('\t', "    "),
                    Style::default().fg(c.add_fg).bg(c.add_bg),
                ),
                (Some(_), Some(new), DiffKind::Context) => (
                    " ",
                    new.text.replace('\t', "    "),
                    Style::default().fg(c.fg).bg(c.bg),
                ),
                (_, Some(new), _) => (
                    "+",
                    new.text.replace('\t', "    "),
                    Style::default().fg(c.add_fg).bg(c.add_bg),
                ),
                _ => (" ", String::new(), Style::default().fg(c.fg).bg(c.bg)),
            };
            lines.push(Line::from(Span::styled(
                pad_or_truncate(&format!("{prefix}{text}"), total_w),
                style,
            )));
        }
    }
    lines
}

/// Lane colors for Git Graph commit dots, indexed by `GitGraphCommit::color_idx`.
const GIT_GRAPH_LANE_COLORS: [u32; 6] = [
    0x569cd6, 0x4ec9b0, 0xc586c0, 0xdcdcaa, 0xce9178, 0x9cdcfe,
];
/// Columns kept for the subject before ref badges are dropped.
const GIT_GRAPH_MIN_SUBJECT_W: usize = 14;
/// Width of the author and date column; narrower rows omit it.
const GIT_GRAPH_META_W: usize = 30;

/// Git Graph in the central area: commit list on top, changed files and diff below once loaded.
fn draw_git_graph(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let Some(view) = &app.git_graph_view else {
        return;
    };
    if area.height == 0 || area.width < 10 {
        return;
    }
    let t = &app.theme;
    let bg = rgb(t.editor_bg);
    let muted = rgb(t.muted_fg);
    let accent = rgb(t.tab_active_fg);
    let header_bg = rgb(t.tabs_bg);
    let sel_bg = rgb(t.palette_selected_bg);
    let focus_sel_bg = rgb(t.current_line_bg);
    let w = area.width as usize;
    let panes = git_graph_panes(area, !view.files.is_empty());

    let repo_tag = if view.repo_name.is_empty() {
        String::new()
    } else {
        format!(" [{}]", view.repo_name)
    };
    let repo_hint = if app.git_repos.len() > 1 {
        "  r repo"
    } else {
        ""
    };
    let focus_tag = if view.focus_diff { "diff" } else { "commits" };
    let header = format!(
        " Git Graph{repo_tag} · {} commits · focus: {focus_tag}  ↑↓ select  ↵ load  Tab diff  [ ] file{repo_hint}  Esc close",
        view.commits.len()
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            pad_or_truncate(&header, w),
            Style::default()
                .fg(accent)
                .bg(header_bg)
                .add_modifier(Modifier::BOLD),
        ))),
        panes.header,
    );

    let list_h = panes.list.height as usize;
    let mut list_lines: Vec<Line> = Vec::with_capacity(list_h);
    if view.commits.is_empty() {
        list_lines.push(Line::from(Span::styled(
            pad_or_truncate(" No commits to show.", w),
            Style::default().fg(muted).bg(bg),
        )));
    } else {
        let start = git_graph_window_start(view.scroll, view.commits.len(), list_h);
        for (idx, commit) in view.commits.iter().enumerate().skip(start).take(list_h) {
            let selected = idx == view.selected;
            let row_bg = match (selected, view.focus_diff) {
                (true, false) => sel_bg,
                (true, true) => focus_sel_bg,
                (false, _) => bg,
            };
            list_lines.push(git_graph_commit_line(
                commit,
                selected,
                view.loaded_commit == Some(idx),
                w,
                row_bg,
                t,
            ));
        }
    }
    frame.render_widget(
        Paragraph::new(list_lines).style(Style::default().bg(bg)),
        panes.list,
    );

    if panes.files_bar.height > 0 {
        frame.render_widget(
            Paragraph::new(git_graph_files_line(view, w, t)),
            panes.files_bar,
        );
    }

    if panes.diff.height > 0 {
        let colors = diff_colors(app);
        let max_scroll = view.diff_rows.len().saturating_sub(1);
        let lines = diff_body_lines(
            &view.diff_rows,
            view.diff_scroll.min(max_scroll),
            panes.diff.height as usize,
            w,
            &colors,
        );
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(colors.bg)),
            panes.diff,
        );
    }
}

/// One commit row: lane graph, hash, ref badges, subject, then author and date if room allows.
fn git_graph_commit_line(
    commit: &git::GitGraphCommit,
    selected: bool,
    loaded: bool,
    width: usize,
    row_bg: Color,
    t: &theme::Theme,
) -> Line<'static> {
    let muted = rgb(t.muted_fg);
    let accent = rgb(t.tab_active_fg);
    let fg = rgb(t.editor_fg);
    let lane = rgb_u32(GIT_GRAPH_LANE_COLORS[commit.color_idx % GIT_GRAPH_LANE_COLORS.len()]);
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;

    let marker = if selected { "▎" } else { " " };
    push_budgeted(
        &mut spans,
        &mut used,
        width,
        marker,
        Style::default().fg(accent).bg(row_bg),
    );
    push_budgeted(
        &mut spans,
        &mut used,
        width,
        &commit.graph_prefix,
        Style::default().fg(lane).bg(row_bg),
    );
    let hash_color = if loaded { accent } else { muted };
    let mut hash_style = Style::default().fg(hash_color).bg(row_bg);
    if loaded {
        hash_style = hash_style.add_modifier(Modifier::BOLD);
    }
    push_budgeted(
        &mut spans,
        &mut used,
        width,
        &format!("{} ", commit.short_hash),
        hash_style,
    );

    for name in &commit.refs {
        let badge = format!(" {name} ");
        if used + badge.chars().count() + GIT_GRAPH_MIN_SUBJECT_W > width {
            break;
        }
        let color = rgb_u32(git_graph_ref_color(name));
        push_budgeted(
            &mut spans,
            &mut used,
            width,
            &badge,
            Style::default()
                .fg(color)
                .bg(row_bg)
                .add_modifier(Modifier::BOLD),
        );
    }

    let room = width.saturating_sub(used);
    let meta = (room >= GIT_GRAPH_MIN_SUBJECT_W + GIT_GRAPH_META_W).then(|| {
        format!(
            "  {}  {}",
            truncate_str(&commit.author, 14),
            commit.relative_date
        )
    });
    let meta_w = meta.as_ref().map_or(0, |m| m.chars().count());
    let subject_w = width.saturating_sub(used + meta_w);
    let mut subject_style = Style::default().fg(fg).bg(row_bg);
    if selected {
        subject_style = subject_style.add_modifier(Modifier::BOLD);
    }
    spans.push(Span::styled(
        pad_or_truncate(&commit.subject, subject_w),
        subject_style,
    ));
    if let Some(meta) = meta {
        spans.push(Span::styled(meta, Style::default().fg(muted).bg(row_bg)));
    }
    Line::from(spans)
}

/// Ref badge color: tags yellow, HEAD teal, branches green.
fn git_graph_ref_color(name: &str) -> u32 {
    if name.starts_with("tag: ") {
        0xdcdcaa
    } else if name.starts_with("HEAD") {
        0x4ec9b0
    } else {
        0x73c991
    }
}

/// Changed-files bar for the loaded commit; the selected chip is highlighted and kept in view.
fn git_graph_files_line(view: &GitGraphView, width: usize, t: &theme::Theme) -> Line<'static> {
    let bg = rgb(t.tabs_bg);
    let muted = rgb(t.muted_fg);
    let accent = rgb(t.tab_active_fg);
    let sel_bg = rgb(t.palette_selected_bg);
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;

    let total = view.files.len();
    if total == 0 {
        push_budgeted(
            &mut spans,
            &mut used,
            width,
            " Press Enter on a commit to list its changed files",
            Style::default().fg(muted).bg(bg),
        );
    } else {
        let selected = view.selected_file.min(total - 1);
        let short = view
            .loaded_commit
            .and_then(|c| view.commits.get(c))
            .map_or("", |c| c.short_hash.as_str());
        let prefix = format!(" {short} · {}/{total} ", selected + 1);
        push_budgeted(
            &mut spans,
            &mut used,
            width,
            &prefix,
            Style::default()
                .fg(accent)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        );

        let chips: Vec<String> = view
            .files
            .iter()
            .map(|f| format!(" {} {} ", f.status, f.path))
            .collect();
        let widths: Vec<usize> = chips.iter().map(|c| c.chars().count()).collect();
        let start = files_bar_window_start(&widths, selected, width.saturating_sub(used));
        for (idx, chip) in chips.iter().enumerate().skip(start) {
            if used >= width {
                break;
            }
            let style = if idx == selected {
                Style::default()
                    .fg(accent)
                    .bg(sel_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                let code = view.files[idx].status.chars().next().unwrap_or('M');
                Style::default().fg(git_status_color(code, false)).bg(bg)
            };
            push_budgeted(&mut spans, &mut used, width, chip, style);
        }
    }

    if used < width {
        spans.push(Span::styled(
            " ".repeat(width - used),
            Style::default().bg(bg),
        ));
    }
    Line::from(spans)
}

/// First chip index whose run through `selected` fits in `budget` columns.
fn files_bar_window_start(widths: &[usize], selected: usize, budget: usize) -> usize {
    let mut start = 0;
    let mut needed: usize = widths.iter().take(selected + 1).sum();
    while start < selected && needed > budget {
        needed -= widths[start];
        start += 1;
    }
    start
}

/// Appends `text` clipped to the remaining columns and advances `used`.
fn push_budgeted(
    spans: &mut Vec<Span<'static>>,
    used: &mut usize,
    width: usize,
    text: &str,
    style: Style,
) {
    let remaining = width.saturating_sub(*used);
    if remaining == 0 {
        return;
    }
    let clipped = truncate_str(text, remaining);
    *used += clipped.chars().count();
    spans.push(Span::styled(clipped, style));
}

fn draw_terminal(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let t = &app.theme;
    let bg = rgb(t.panel_bg);
    let fg = rgb(t.editor_fg);
    let focused = app.focus == FocusPane::Terminal;

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(area);

    let title = app
        .terminal
        .as_ref()
        .map(|s| s.title())
        .unwrap_or("terminal");
    let hdr_style = if focused {
        Style::default()
            .fg(rgb(t.tab_active_fg))
            .bg(rgb(t.palette_selected_bg))
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(rgb(t.muted_fg)).bg(rgb(t.tabs_bg))
    };
    let header = pad_or_truncate(
        &format!(" TERMINAL · {title}  (drag/Shift+drag: copy  Ctrl+Shift+C/V  Alt+Up: editor)"),
        rows[0].width as usize,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(header, hdr_style))),
        rows[0],
    );

    let body = rows[1];
    let Some(term) = &app.terminal else {
        frame.render_widget(Paragraph::new("").style(Style::default().bg(bg)), body);
        return;
    };

    let screen = term.screen(focused);
    let sel_bounds = app
        .terminal_selection
        .filter(|(a, b)| a != b)
        .map(|(a, b)| crate::app::normalized_terminal_selection(a, b));
    let sel_style = Style::default()
        .fg(rgb(t.tab_active_fg))
        .bg(rgb(t.selection_bg));

    let mut lines: Vec<Line> = Vec::with_capacity(body.height as usize);
    for (row_idx, row_spans) in screen.rows.iter().take(body.height as usize).enumerate() {
        let r = row_idx as u16;
        let row_sel = sel_bounds.and_then(|((r0, c0), (r1, c1))| {
            if r < r0 || r > r1 {
                None
            } else {
                let start = if r == r0 { c0 } else { 0 };
                let end = if r == r1 { c1 } else { body.width.saturating_sub(1) };
                Some((start, end))
            }
        });
        let mut out: Vec<Span> = Vec::new();
        let mut cur_col = 0u16;
        let push_segment = |out: &mut Vec<Span>, start_col: u16, text: &str, base: Style| {
            let Some((s0, s1)) = row_sel else {
                out.push(Span::styled(text.to_string(), base));
                return;
            };
            let mut buf = String::new();
            let mut in_sel = false;
            let mut first = true;
            for (i, ch) in text.chars().enumerate() {
                let c = start_col.saturating_add(i as u16);
                let ch_sel = c >= s0 && c <= s1;
                if first {
                    in_sel = ch_sel;
                    first = false;
                } else if ch_sel != in_sel {
                    out.push(Span::styled(
                        std::mem::take(&mut buf),
                        if in_sel { sel_style } else { base },
                    ));
                    in_sel = ch_sel;
                }
                buf.push(ch);
            }
            if !buf.is_empty() {
                out.push(Span::styled(buf, if in_sel { sel_style } else { base }));
            }
        };

        for sp in row_spans {
            if sp.col > cur_col {
                let gap = " ".repeat((sp.col - cur_col) as usize);
                push_segment(&mut out, cur_col, &gap, Style::default().bg(bg));
                cur_col = sp.col;
            }
            let mut st = Style::default()
                .fg(sp.fg.map(rgb_u32).unwrap_or(fg))
                .bg(sp.bg.map(rgb_u32).unwrap_or(bg));
            if sp.bold {
                st = st.add_modifier(Modifier::BOLD);
            }
            if sp.italic {
                st = st.add_modifier(Modifier::ITALIC);
            }
            if sp.underline {
                st = st.add_modifier(Modifier::UNDERLINED);
            }
            push_segment(&mut out, cur_col, &sp.text, st);
            cur_col = cur_col.saturating_add(sp.cols);
        }
        if let Some((_, s1)) = row_sel {
            if cur_col <= s1 && cur_col < body.width {
                let tail_end = s1.min(body.width.saturating_sub(1));
                let tail = " ".repeat((tail_end - cur_col + 1) as usize);
                push_segment(&mut out, cur_col, &tail, Style::default().bg(bg));
            }
        }
        lines.push(Line::from(out));
    }
    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), body);

    if focused {
        let (cr, cc) = screen.cursor;
        if cr < body.height && cc < body.width {
            frame.set_cursor_position(Position::new(body.x + cc, body.y + cr));
        }
    }
}

fn draw_status_bar(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let t = &app.theme;
    let bg = rgb(t.status_bar_bg);
    let fg = rgb(t.status_bar_fg);
    let base = Style::default().fg(fg).bg(bg);

    let drag_hint = match app.mouse_drag {
        Some(MouseDrag::ResizeLeft) => {
            Some(format!(" [RESIZE LEFT: {} cols] │", app.layout.left_width))
        }
        Some(MouseDrag::ResizeRight) => Some(format!(
            " [RESIZE RIGHT: {} cols] │",
            app.layout.right_width
        )),
        Some(MouseDrag::ResizeTerminalBottom) => Some(format!(
            " [RESIZE TERM: {} rows] │",
            app.layout.terminal_height
        )),
        Some(MouseDrag::ResizeTerminalRight) => Some(format!(
            " [RESIZE TERM: {} cols] │",
            app.layout.terminal_width
        )),
        Some(MouseDrag::MovePanel {
            panel,
            cur_col,
            moved: true,
            ..
        }) => {
            let ws = app.layout_rects.workspace_area;
            let (name, target) = match panel {
                DraggablePanel::Explorer => (
                    "Explorer",
                    if cur_col < ws.x + ws.width / 2 {
                        "Left"
                    } else {
                        "Right"
                    },
                ),
                DraggablePanel::Git => (
                    "Git",
                    if cur_col < ws.x + ws.width / 2 {
                        "Left"
                    } else {
                        "Right"
                    },
                ),
                DraggablePanel::Terminal => (
                    "Terminal",
                    if cur_col >= ws.x + (ws.width * 2) / 3 {
                        "Right"
                    } else {
                        "Bottom"
                    },
                ),
            };
            Some(format!(" [DROP: Move {name} → {target}] │"))
        }
        _ => None,
    };

    let mode_tag = if let Some(hint) = drag_hint {
        hint
    } else {
        match app.focus {
            FocusPane::Editor if app.git_graph_view.is_some() => " [GRAPH] │".to_string(),
            FocusPane::Editor if app.diff_view.is_some() => " [DIFF] │".to_string(),
            FocusPane::Editor => " [EDITOR] │".to_string(),
            FocusPane::Sidebar => match app.sidebar_tab {
                SidebarTab::Explorer => " [EXPLORER] │".to_string(),
                SidebarTab::Search => " [SEARCH] │".to_string(),
                SidebarTab::Git => " [GIT] │".to_string(),
                SidebarTab::Agents => " [AGENTS] │".to_string(),
            },
            FocusPane::Terminal => " [TERM] │".to_string(),
            FocusPane::SearchInput => " [SEARCH] │".to_string(),
            FocusPane::GitCommitInput => " [GIT MSG] │".to_string(),
            FocusPane::FindInput | FocusPane::ReplaceInput => " [FIND] │".to_string(),
            FocusPane::Palette => " [PALETTE] │".to_string(),
            FocusPane::ExplorerPrompt => " [FILE] │".to_string(),
            FocusPane::ConfirmClose => " [CONFIRM] │".to_string(),
        }
    };
    let branch = if app.git_status.branch.is_empty() {
        String::new()
    } else {
        format!(" ⎇ {} │", app.git_status.branch)
    };
    let (errs, warns) = app.diagnostic_totals();
    let diags = format!(" ✗{errs} ⚠{warns} │");
    let notice = app
        .notice
        .as_deref()
        .map(|n| format!(" {n}"))
        .unwrap_or_default();

    let (ln, col, lang) = app
        .active_editor()
        .map(|e| {
            let (l, c) = e.cursor_line_col();
            (l + 1, c + 1, e.language.lsp_id())
        })
        .unwrap_or((1, 1, "plaintext"));

    let left = format!("{mode_tag}{branch}{diags}{notice}");
    let right = format!("Ln {ln}, Col {col} │ {lang} │ F6 Pane ^P Open F1 Cmds F4 Term ^Q Quit ");

    let total_w = area.width as usize;
    let right_len = right.chars().count();
    let left_budget = total_w.saturating_sub(right_len + 1);
    let left_trimmed = truncate_str(&left, left_budget);
    let pad = total_w.saturating_sub(left_trimmed.chars().count() + right_len);

    let line = Line::from(vec![
        Span::styled(left_trimmed, base),
        Span::styled(" ".repeat(pad), base),
        Span::styled(right, base),
    ]);
    frame.render_widget(Paragraph::new(line).style(base), area);
}

fn draw_palette(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let t = &app.theme;
    let w = (area.width * 7 / 10)
        .clamp(36, 76)
        .min(area.width.saturating_sub(2));
    let h = 14u16.min(area.height.saturating_sub(2));
    let rect = centered_rect(w, h, area);

    frame.render_widget(Clear, rect);
    let title = match app.palette_mode {
        PaletteMode::Commands => " Command Palette ",
        PaletteMode::QuickOpen => " Quick Open ",
        PaletteMode::GoToLine => " Go to Line ",
        PaletteMode::GoToSymbol => " Go to Symbol ",
        PaletteMode::Problems => " Problems ",
        PaletteMode::ThemePicker => " Color Theme ",
        PaletteMode::LayoutPicker => " Select Layout Preset ",
        PaletteMode::LayoutConfig => " Customize Layout ",
        PaletteMode::SaveAs => " Save As ",
        PaletteMode::OpenFolder => " Open Folder ",
        PaletteMode::AddFolder => " Add Folder to Workspace ",
        PaletteMode::GitMenu => " Git Options ",
        PaletteMode::GitBranches => " Switch Branch ",
        PaletteMode::FileHistory => " Git File History ",
    };

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(rgb(t.palette_border)))
        .style(Style::default().bg(rgb(t.palette_bg)).fg(rgb(t.editor_fg)));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);

    if app.palette_mode == PaletteMode::LayoutConfig {
        let hint = " ↑/↓ Select · ←/→ Change · Enter Next/Themes · Esc Close";
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                pad_or_truncate(hint, rows[0].width as usize),
                Style::default()
                    .fg(rgb(t.muted_fg))
                    .bg(rgb(t.palette_input_bg)),
            ))),
            rows[0],
        );
    } else {
        let prompt = format!(" > {}", app.palette_query.as_str());
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                pad_or_truncate(&prompt, rows[0].width as usize),
                Style::default()
                    .fg(rgb(t.tab_active_fg))
                    .bg(rgb(t.palette_input_bg)),
            ))),
            rows[0],
        );
        let cx = rows[0].x
            + (3 + app.palette_query.cursor_chars()).min(rows[0].width.saturating_sub(1) as usize)
                as u16;
        frame.set_cursor_position(Position::new(cx, rows[0].y));
    }

    let items = app.filtered_palette_items();
    let list_h = rows[1].height as usize;
    let start = app
        .palette_selected
        .saturating_sub(list_h.saturating_sub(1));
    let mut lines: Vec<Line> = Vec::new();
    let iw = rows[1].width as usize;

    for (idx, (label, right)) in items.iter().enumerate().skip(start).take(list_h) {
        let is_sel = idx == app.palette_selected;
        let bg = if is_sel {
            rgb(t.palette_selected_bg)
        } else {
            rgb(t.palette_bg)
        };
        let fg = if is_sel {
            rgb(t.tab_active_fg)
        } else {
            rgb(t.editor_fg)
        };
        if app.palette_mode == PaletteMode::QuickOpen {
            let base_style = Style::default().fg(fg).bg(bg);
            let match_style = Style::default()
                .fg(rgb(t.tab_active_top_border))
                .bg(bg)
                .add_modifier(Modifier::BOLD);
            let l_txt = truncate_str(label, iw.saturating_sub(2));
            let l_len = l_txt.chars().count();
            let mut spans = Vec::new();
            spans.push(Span::styled(" ", base_style));
            spans.extend(highlight_match_spans(
                &l_txt,
                app.palette_query.as_str(),
                base_style,
                match_style,
            ));
            let mut used = 1 + l_len;
            if !right.is_empty() {
                let rem = iw.saturating_sub(used + 3);
                if rem > 0 {
                    let r_txt = truncate_str(right, rem);
                    let r_len = r_txt.chars().count();
                    spans.push(Span::styled("  ", Style::default().bg(bg)));
                    spans.push(Span::styled(
                        r_txt,
                        Style::default().fg(rgb(t.muted_fg)).bg(bg),
                    ));
                    used += 2 + r_len;
                }
            }
            let pad = iw.saturating_sub(used);
            if pad > 0 {
                spans.push(Span::styled(" ".repeat(pad), Style::default().bg(bg)));
            }
            lines.push(Line::from(spans));
        } else {
            let r_len = right.chars().count();
            let l_budget = iw.saturating_sub(r_len + 3);
            let l_txt = truncate_str(label, l_budget);
            let pad = iw.saturating_sub(l_txt.chars().count() + r_len + 2);
            lines.push(Line::from(vec![
                Span::styled(format!(" {l_txt}"), Style::default().fg(fg).bg(bg)),
                Span::styled(" ".repeat(pad), Style::default().bg(bg)),
                Span::styled(
                    format!("{right} "),
                    Style::default().fg(rgb(t.muted_fg)).bg(bg),
                ),
            ]));
        }
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(rgb(t.palette_bg))),
        rows[1],
    );
}

fn highlight_match_spans(
    text: &str,
    query: &str,
    base_style: Style,
    match_style: Style,
) -> Vec<Span<'static>> {
    let q_chars: Vec<char> = query
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if q_chars.is_empty() || text.is_empty() {
        return vec![Span::styled(text.to_string(), base_style)];
    }

    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let mut matched = vec![false; chars.len()];

    // Prefer a contiguous case-insensitive substring match first.
    let mut found = false;
    if q_chars.len() <= lower.len() {
        for start in 0..=lower.len() - q_chars.len() {
            if lower[start..start + q_chars.len()] == q_chars[..] {
                for m in &mut matched[start..start + q_chars.len()] {
                    *m = true;
                }
                found = true;
                break;
            }
        }
    }

    // Fall back to a subsequence match when all query characters appear in order.
    if !found {
        let mut positions = Vec::with_capacity(q_chars.len());
        let mut qi = 0;
        for (i, ch) in lower.iter().enumerate() {
            if qi < q_chars.len() && *ch == q_chars[qi] {
                positions.push(i);
                qi += 1;
            }
        }
        if qi == q_chars.len() {
            for pos in positions {
                matched[pos] = true;
            }
        }
    }

    let mut spans = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let is_match = matched[i];
        let start = i;
        while i < chars.len() && matched[i] == is_match {
            i += 1;
        }
        let chunk: String = chars[start..i].iter().collect();
        spans.push(Span::styled(
            chunk,
            if is_match { match_style } else { base_style },
        ));
    }
    spans
}

fn draw_confirm_dialog(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let t = &app.theme;
    let w = 48u16.min(area.width.saturating_sub(2));
    let rect = centered_rect(w, 5, area);
    frame.render_widget(Clear, rect);

    let msg = match &app.confirm_action {
        Some(ConfirmAction::CloseTab(_)) => "Unsaved changes in this tab.",
        Some(ConfirmAction::Quit) => "You have unsaved changes.",
        None => "",
    };
    let block = Block::default()
        .title(" Unsaved Changes ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(rgb(t.palette_border)))
        .style(Style::default().bg(rgb(t.palette_bg)).fg(rgb(t.editor_fg)));
    let lines = vec![
        Line::from(Span::raw(format!(" {msg}"))),
        Line::from(""),
        Line::from(Span::styled(
            " [Y] Save   [N] Don't Save   [Esc] Cancel",
            Style::default()
                .fg(rgb(t.tab_active_fg))
                .add_modifier(Modifier::BOLD),
        )),
    ];
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

fn draw_hover_popup(frame: &mut Frame, app: &TuiApp, text: &str, area: Rect) {
    let t = &app.theme;
    let w = 64u16.min(area.width.saturating_sub(4));
    let h = (text.lines().count() as u16 + 2)
        .clamp(3, 10)
        .min(area.height.saturating_sub(4));
    let rect = Rect::new(area.x + area.width.saturating_sub(w + 2), area.y + 2, w, h);
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(" Hover ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(rgb(t.palette_border)))
        .style(Style::default().bg(rgb(t.palette_bg)).fg(rgb(t.editor_fg)));
    frame.render_widget(
        Paragraph::new(text).block(block).wrap(Wrap { trim: false }),
        rect,
    );
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 3;
    Rect::new(x, y, width, height)
}

pub(crate) fn truncate_str(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

fn pad_or_truncate(s: &str, width: usize) -> String {
    let truncated = truncate_str(s, width);
    let len = truncated.chars().count();
    if len < width {
        format!("{truncated}{}", " ".repeat(width - len))
    } else {
        truncated
    }
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    use super::*;
    use crate::app::{FocusPane, PaletteMode, SidebarTab, TuiApp};
    use workspace::{AgentHarness, RunningAgent};

    fn render_to_string(app: &mut TuiApp, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..height {
            for x in 0..width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn renders_wide_and_narrow_viewports_with_chrome() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        let wide = render_to_string(&mut app, 120, 36);
        assert!(wide.contains("Untitled"));
        assert!(app.layout_rects.editor.width > 0);
        assert!(app.layout_rects.editor.height > 0);

        let narrow = render_to_string(&mut app, 50, 18);
        assert!(!narrow.trim().is_empty());
        assert!(app.layout_rects.editor.width > 0);
    }

    #[test]
    fn renders_sidebar_tabs_and_palette_overlays() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.sidebar_open = true;

        for tab in [SidebarTab::Explorer, SidebarTab::Search, SidebarTab::Git] {
            app.sidebar_tab = tab;
            let frame = render_to_string(&mut app, 120, 36);
            assert!(!frame.trim().is_empty());
        }

        // VS Code canonical command ID opens the Command Palette.
        assert!(app.execute_command("workbench.action.showCommands"));
        assert_eq!(app.focus, FocusPane::Palette);
        assert_eq!(app.palette_mode, PaletteMode::Commands);
        let palette = render_to_string(&mut app, 120, 36);
        assert!(palette.contains("Command") || palette.contains("File:"));

        // ThemePicker & LayoutConfig overlays render cleanly.
        assert!(app.execute_command("workbench.action.selectTheme"));
        let theme_frame = render_to_string(&mut app, 120, 36);
        assert!(theme_frame.contains("Dark+"));

        assert!(app.execute_command("view.layout"));
        let layout_frame = render_to_string(&mut app, 120, 36);
        assert!(!layout_frame.trim().is_empty());
    }

    #[test]
    fn renders_find_replace_hover_and_error_lens() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        assert!(app.execute_command("editor.action.startFindReplaceAction"));
        assert!(app.find_open);
        assert!(app.find_with_replace);
        app.hover_popup = Some("fn demo() -> usize".to_string());
        app.error_lens_enabled = true;
        if let Some(ed) = app.active_editor_mut() {
            ed.diagnostics.push(lsp_client::Diagnostic {
                line: 0,
                start_col: 0,
                end_col: 4,
                severity: lsp_client::DiagnosticSeverity::Error,
                message: "type mismatch".to_string(),
            });
        }
        let frame = render_to_string(&mut app, 120, 36);
        assert!(frame.contains("Find") || frame.contains("Replace"));
        assert!(frame.contains("fn demo() -> usize"));
        assert!(frame.contains("type mismatch"));
    }

    fn git_test(dir: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Temp repo with `first commit` (a.txt: one) and `second commit` (a.txt: two, b.txt added).
    fn make_two_commit_repo(tag: &str) -> std::path::PathBuf {
        let base = std::env::temp_dir().join(format!(
            "fastide-tui-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        git_test(&base, &["init", "-q"]);
        git_test(&base, &["config", "user.name", "fastIde Test"]);
        git_test(&base, &["config", "user.email", "test@fastide.local"]);
        git_test(&base, &["config", "commit.gpgsign", "false"]);
        std::fs::write(base.join("a.txt"), "one\n").unwrap();
        git_test(&base, &["add", "-A"]);
        git_test(&base, &["commit", "-q", "-m", "first commit"]);
        std::fs::write(base.join("a.txt"), "two\n").unwrap();
        std::fs::write(base.join("b.txt"), "bee\n").unwrap();
        git_test(&base, &["add", "-A"]);
        git_test(&base, &["commit", "-q", "-m", "second commit"]);
        base
    }

    #[test]
    fn git_graph_renders_commit_list_and_loads_selected_commit_diffs() {
        use crossterm::event::{
            KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
        };

        let base = make_two_commit_repo("git-graph");

        let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
        let mut app = TuiApp::new_with_session_path(vec![base.clone()], None);
        app.sidebar_open = true;
        app.sidebar_tab = SidebarTab::Git;
        let sidebar = render_to_string(&mut app, 120, 30);
        assert!(sidebar.contains("[G] Graph"), "Git sidebar header must hint the shortcut");

        // `G` in the Git sidebar opens the graph in the central area.
        app.focus = FocusPane::Sidebar;
        app.handle_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        let view = app.git_graph_view.as_ref().expect("G opens the Git Graph");
        assert_eq!(view.commits.len(), 2);
        assert_eq!(view.commits[0].subject, "second commit");
        assert_eq!(app.focus, FocusPane::Editor);
        let frame = render_to_string(&mut app, 120, 30);
        assert!(frame.contains("Git Graph"));
        assert!(frame.contains("second commit"));
        assert!(frame.contains("first commit"));
        assert!(frame.contains("HEAD -> "), "HEAD decoration badge must render");
        assert!(frame.contains("[GRAPH]"));

        // Enter loads the selected commit's files and the first file's diff.
        app.handle_key(key(KeyCode::Enter));
        let view = app.git_graph_view.as_ref().unwrap();
        assert_eq!(view.loaded_commit, Some(0));
        let paths: Vec<&str> = view.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a.txt", "b.txt"]);
        assert_eq!(view.selected_file, 0);
        assert!(view
            .diff_rows
            .iter()
            .any(|r| r.old.as_ref().is_some_and(|c| c.text == "one")));
        assert!(view
            .diff_rows
            .iter()
            .any(|r| r.new.as_ref().is_some_and(|c| c.text == "two")));
        let frame = render_to_string(&mut app, 120, 30);
        assert!(frame.contains("b.txt"));
        assert!(frame.contains("two"));

        // `]` / `Left` cycle the changed files and reload the diff.
        app.handle_key(key(KeyCode::Char(']')));
        let view = app.git_graph_view.as_ref().unwrap();
        assert_eq!(view.selected_file, 1);
        assert!(view
            .diff_rows
            .iter()
            .any(|r| r.new.as_ref().is_some_and(|c| c.text == "bee")));
        app.handle_key(key(KeyCode::Left));
        assert_eq!(app.git_graph_view.as_ref().unwrap().selected_file, 0);

        // Down moves the highlight only; Enter is what loads the older commit.
        app.handle_key(key(KeyCode::Down));
        let view = app.git_graph_view.as_ref().unwrap();
        assert_eq!(view.selected, 1);
        assert_eq!(view.loaded_commit, Some(0));
        app.handle_key(key(KeyCode::Enter));
        let view = app.git_graph_view.as_ref().unwrap();
        assert_eq!(view.loaded_commit, Some(1));
        assert_eq!(view.files.len(), 1);
        assert_eq!(view.files[0].path, "a.txt");
        assert_eq!(view.files[0].status, "A");

        // Tab hands Up/Down to the diff pane.
        app.handle_key(key(KeyCode::Tab));
        assert!(app.git_graph_view.as_ref().unwrap().focus_diff);
        app.handle_key(key(KeyCode::Up));
        assert_eq!(app.git_graph_view.as_ref().unwrap().selected, 1);
        app.handle_key(key(KeyCode::Tab));
        assert!(!app.git_graph_view.as_ref().unwrap().focus_diff);

        // Clicking a commit row selects it and loads its files.
        render_to_string(&mut app, 120, 30);
        let list = crate::app::git_graph_panes(app.layout_rects.editor, true).list;
        for (row, expected) in [(list.y, 0usize), (list.y + 1, 1usize)] {
            app.handle_mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: list.x + 2,
                row,
                modifiers: KeyModifiers::NONE,
            });
            let view = app.git_graph_view.as_ref().unwrap();
            assert_eq!(view.selected, expected);
            assert_eq!(view.loaded_commit, Some(expected));
        }

        // Narrow and tiny central areas must render without panicking.
        for (w, h) in [(40u16, 12u16), (60, 8), (18, 6)] {
            render_to_string(&mut app, w, h);
        }

        // Esc closes the graph and returns to the editor.
        app.handle_key(key(KeyCode::Esc));
        assert!(app.git_graph_view.is_none());
        let frame = render_to_string(&mut app, 120, 30);
        assert!(!frame.contains("Esc close"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn git_graph_open_replaces_diff_and_wheel_scrolls_commit_list() {
        use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};

        // Opening the graph from the palette command replaces an open diff.
        let base = make_two_commit_repo("git-graph-open");
        let mut app = TuiApp::new_with_session_path(vec![base.clone()], None);
        app.diff_view = Some(crate::app::DiffView {
            title: "demo".to_string(),
            file_name: "demo.rs".to_string(),
            staged: false,
            rows: Vec::new(),
            scroll: 0,
        });
        assert!(app.execute_command("git.openGraph"));
        assert!(app.diff_view.is_none());
        assert_eq!(app.git_graph_view.as_ref().unwrap().commits.len(), 2);
        let _ = std::fs::remove_dir_all(&base);

        // Wheel scrolling over a long synthetic commit list (no repository needed).
        let commits: Vec<git::GitGraphCommit> = (0..40)
            .map(|i| git::GitGraphCommit {
                hash: format!("{i:040}"),
                short_hash: format!("{i:07}"),
                parents: Vec::new(),
                author: "Dev".to_string(),
                relative_date: "1 day ago".to_string(),
                subject: format!("commit {i}"),
                refs: Vec::new(),
                lane: 0,
                graph_prefix: "* ".to_string(),
                color_idx: 0,
            })
            .collect();
        app.diff_view = None;
        app.git_graph_view = Some(crate::app::GitGraphView {
            commits,
            ..Default::default()
        });
        render_to_string(&mut app, 100, 20);
        let list = crate::app::git_graph_panes(app.layout_rects.editor, false).list;
        let visible = list.height as usize;
        let wheel = |app: &mut TuiApp, kind: MouseEventKind| {
            app.handle_mouse(MouseEvent {
                kind,
                column: list.x + 2,
                row: list.y + 1,
                modifiers: KeyModifiers::NONE,
            });
        };

        wheel(&mut app, MouseEventKind::ScrollDown);
        assert_eq!(app.git_graph_view.as_ref().unwrap().scroll, 3);
        let frame = render_to_string(&mut app, 100, 20);
        assert!(frame.contains("commit 3"));
        assert!(!frame.contains("commit 0"));

        for _ in 0..60 {
            wheel(&mut app, MouseEventKind::ScrollDown);
        }
        assert_eq!(
            app.git_graph_view.as_ref().unwrap().scroll,
            40 - visible,
            "wheel must stop at the last full window"
        );
        wheel(&mut app, MouseEventKind::ScrollUp);
        assert_eq!(
            app.git_graph_view.as_ref().unwrap().scroll,
            37 - visible
        );
    }

    #[test]
    fn git_graph_panes_and_scroll_helpers_keep_selection_in_view() {
        use crate::app::{clamp_scroll_to_selection, git_graph_window_start};

        let area = Rect::new(0, 0, 80, 20);
        let solo = git_graph_panes(area, false);
        assert_eq!(solo.header, Rect::new(0, 0, 80, 1));
        assert_eq!(solo.list, Rect::new(0, 1, 80, 19));
        assert_eq!(solo.diff.height, 0);

        let split = git_graph_panes(area, true);
        assert_eq!(split.list, Rect::new(0, 1, 80, 7));
        assert_eq!(split.files_bar, Rect::new(0, 8, 80, 1));
        assert_eq!(split.diff, Rect::new(0, 9, 80, 11));

        assert_eq!(clamp_scroll_to_selection(0, 5, 3), 0);
        assert_eq!(clamp_scroll_to_selection(9, 0, 3), 7);
        assert_eq!(clamp_scroll_to_selection(4, 3, 3), 3);
        assert_eq!(git_graph_window_start(10, 5, 3), 2);
        assert_eq!(git_graph_window_start(1, 5, 3), 1);
    }

    #[test]
    fn pad_or_truncate_handles_utf8_and_exact_widths() {
        assert_eq!(pad_or_truncate("hi", 5), "hi   ");
        assert_eq!(pad_or_truncate("abcdef", 4).chars().count(), 4);
        assert_eq!(pad_or_truncate("áéíóú", 3).chars().count(), 3);
        assert_eq!(pad_or_truncate("abc", 0), "");
    }

    #[test]
    fn open_folder_and_add_folder_palettes_list_matching_directories_by_name() {
        let base = std::env::temp_dir().join(format!(
            "fastide-tui-folder-search-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let ws_a = base.join("alpha-ws");
        let ws_b = base.join("beta-service");
        std::fs::create_dir_all(&ws_a).unwrap();
        std::fs::create_dir_all(&ws_b).unwrap();

        let mut app = TuiApp::new_with_session_path(vec![ws_a.clone()], None);
        assert!(app.execute_command("workbench.action.addRootFolder"));
        assert_eq!(app.palette_mode, PaletteMode::AddFolder);
        for ch in "beta".chars() {
            app.handle_key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(ch),
                crossterm::event::KeyModifiers::NONE,
            ));
        }

        // Wait briefly for the background folder search to deliver results into tick().
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            app.tick(1);
            if app.palette_folders.iter().any(|p| p.ends_with("beta-service")) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.palette_folders.iter().any(|p| p.ends_with("beta-service")),
            "expected 'beta-service' in matching directories: {:?}",
            app.palette_folders
        );

        let frame = render_to_string(&mut app, 120, 36);
        assert!(frame.contains("Add Folder to Workspace"));
        assert!(frame.contains("beta-service"));

        // Pressing Enter adds the matched directory to the workspace.
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(app.file_tree.as_ref().unwrap().roots().len(), 2);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn opening_nested_file_reveals_and_selects_it_in_explorer() {
        let base = std::env::temp_dir().join(format!(
            "fastide-tui-reveal-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let deep_dir = base.join("src").join("components").join("forms");
        std::fs::create_dir_all(&deep_dir).unwrap();
        let target = deep_dir.join("LoginForm.vue");
        std::fs::write(&target, "<template><div/></template>\n").unwrap();

        let mut app = TuiApp::new_with_session_path(vec![base.clone()], None);
        // Initially `src` is collapsed, so LoginForm.vue is not in visible rows.
        assert!(!app
            .file_tree
            .as_ref()
            .unwrap()
            .visible_rows()
            .iter()
            .any(|r| r.name == "LoginForm.vue"));

        app.open_or_focus_file(target.clone());
        let rows = app.file_tree.as_ref().unwrap().visible_rows();
        let idx = rows
            .iter()
            .position(|r| r.name == "LoginForm.vue")
            .expect("LoginForm.vue should be revealed in Explorer");
        assert_eq!(app.explorer_selected, idx);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn tab_bar_scrolls_to_keep_active_tab_visible_with_many_tabs() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        for i in 1..=12 {
            app.open_or_focus_file(std::path::PathBuf::from(format!("file_{i:02}.rs")));
        }
        assert_eq!(app.active_tab, 12);
        let frame = render_to_string(&mut app, 60, 20);
        assert!(app.tab_scroll > 0, "expected tab_scroll to advance for tab 12");
        assert!(frame.contains("file_12.rs"), "active tab must be visible");
        assert!(frame.contains("‹"), "left scroll indicator must be shown");
    }

    fn running_agent(
        pid: u32,
        harness: AgentHarness,
        workspace_match: bool,
        cwd: Option<&str>,
    ) -> RunningAgent {
        RunningAgent {
            pid,
            harness,
            name: harness.launch_command().to_string(),
            command_line: format!("{} --resume", harness.launch_command()),
            cwd: cwd.map(std::path::PathBuf::from),
            workspace_match,
        }
    }

    #[test]
    fn agents_sidebar_explains_herdr_error_states() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.sidebar_open = true;
        app.sidebar_tab = SidebarTab::Agents;

        app.herdr_snapshot = workspace::HerdrSnapshot {
            available: false,
            error: Some("herdr server not running".to_string()),
            ..Default::default()
        };
        let inactive = render_to_string(&mut app, 120, 36);
        assert!(inactive.contains("Herdr server inactive"), "{inactive:?}");
        assert!(inactive.contains("herdr server not running"), "{inactive:?}");
        assert!(inactive.contains("Press h to launch Herdr"), "{inactive:?}");
        assert!(!inactive.contains("Herdr not installed"));

        app.herdr_snapshot.error = Some("herdr not found in PATH".to_string());
        let missing = render_to_string(&mut app, 120, 36);
        assert!(missing.contains("Herdr not installed"), "{missing:?}");
        assert!(missing.contains("herdr not found in PATH"), "{missing:?}");
        assert!(!missing.contains("Press h to launch Herdr"));
        // The launch chip stays visible and clickable in both error states.
        assert!(missing.contains("[h]Herdr"), "{missing:?}");
    }

    #[test]
    fn agents_sidebar_renders_herdr_and_keeps_open_file_tabs() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.sidebar_open = true;
        app.sidebar_tab = SidebarTab::Agents;

        let empty = render_to_string(&mut app, 120, 36);
        let empty_top = empty.lines().next().unwrap_or_default();
        for label in [
            "[1] Pi",
            "[2] OpenCode",
            "[3] Agy",
            "[r] Refresh",
            "Herdr not active",
        ] {
            assert!(empty.contains(label), "missing {label:?} in empty sidebar");
        }
        assert!(
            empty_top.contains("Untitled"),
            "open-file tabs must stay visible in Agents mode: {empty_top:?}"
        );

        app.herdr_snapshot = workspace::HerdrSnapshot {
            available: true,
            error: None,
            workspaces: Vec::new(),
            tabs: Vec::new(),
            agents: vec![workspace::HerdrAgent {
                pane_id: "w10:p1".to_string(),
                tab_id: "w10:t1".to_string(),
                workspace_id: "w10".to_string(),
                terminal_id: Some("term_1".to_string()),
                agent: "pi".to_string(),
                name: None,
                status: workspace::HerdrAgentStatus::Working,
                title: "fastide".to_string(),
                cwd: Some(std::path::PathBuf::from("/work/fastide")),
                focused: true,
                workspace_match: true,
            }],
        };
        let populated = render_to_string(&mut app, 120, 36);
        assert!(populated.contains("[pi]"), "herdr agent kind: {populated:?}");
        assert!(populated.contains("w10:p1"), "herdr pane id");
        assert!(populated.contains("[ws]"), "workspace badge on matching agent");

        // Full-expand sidebar and terminal render cleanly.
        app.sidebar_maximized = true;
        let max_sb = render_to_string(&mut app, 100, 30);
        assert!(max_sb.contains("w10:p1"));
        app.sidebar_maximized = false;

        let narrow = render_to_string(&mut app, 50, 18);
        assert!(!narrow.trim().is_empty());
    }

    #[test]
    fn agents_mode_keeps_git_graph_indicator_in_tab_strip() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.sidebar_open = true;
        app.sidebar_tab = SidebarTab::Agents;
        app.git_graph_view = Some(GitGraphView::default());
        let frame = render_to_string(&mut app, 120, 36);
        assert!(frame.lines().next().unwrap_or_default().contains("Git Graph"));
    }

    #[test]
    fn truncate_middle_keeps_both_ends_within_budget() {
        let shortened = truncate_middle("/home/dev/work/app", 10);
        assert_eq!(shortened.chars().count(), 10);
        assert!(shortened.starts_with("/home"));
        assert!(shortened.ends_with("/app"));
        assert_eq!(truncate_middle("short", 10), "short");
        assert_eq!(truncate_middle("anything", 0), "");
    }
}
