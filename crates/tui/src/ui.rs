//! Pure, zero-I/O `ratatui` renderer for FastIDE TUI.

use git::GutterMark;
use lsp_client::DiagnosticSeverity;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;
use syntax::highlight_line;

use crate::app::{
    ConfirmAction, ExplorerPromptKind, FocusPane, PaletteMode, SidebarTab, TuiApp,
};
use crate::theme_ext::{is_light_theme, rgb, rgb_u32, token_color};

pub fn draw(frame: &mut Frame, app: &mut TuiApp) {
    let area = frame.area();
    if area.width < 10 || area.height < 4 {
        return;
    }

    // Root vertical layout: [Tab bar (1)] [Workspace (fill)] [Status bar (1)]
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(2),
            Constraint::Length(1),
        ])
        .split(area);

    app.layout_rects.tab_bar = root[0];
    draw_tab_bar(frame, app, root[0]);

    // Horizontal split: optional Sidebar + 1-col rule + Main pane
    let show_sidebar = app.sidebar_open && root[1].width >= 44;
    let main_area = if show_sidebar {
        let sb_w = app.sidebar_width.min(root[1].width / 2).max(18);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(sb_w),
                Constraint::Length(1),
                Constraint::Min(10),
            ])
            .split(root[1]);
        app.layout_rects.sidebar = cols[0];
        draw_sidebar(frame, app, cols[0]);
        draw_vertical_rule(frame, app, cols[1]);
        cols[2]
    } else {
        app.layout_rects.sidebar = Rect::default();
        root[1]
    };

    // Main vertical split: optional Find bar + Editor/Diff + optional Terminal
    let find_h = if app.find_open && app.diff_view.is_none() {
        if app.find_with_replace { 2 } else { 1 }
    } else {
        0
    };
    let show_term = app.terminal_open && main_area.height >= 8;
    let term_h = if show_term {
        app.terminal_height.min(main_area.height / 2).max(4)
    } else {
        0
    };

    let main_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(find_h),
            Constraint::Min(2),
            Constraint::Length(term_h),
        ])
        .split(main_area);

    if find_h > 0 {
        draw_find_bar(frame, app, main_rows[0]);
    }

    app.layout_rects.editor = main_rows[1];
    if app.diff_view.is_some() {
        draw_diff_view(frame, app, main_rows[1]);
    } else {
        draw_editor(frame, app, main_rows[1]);
    }

    if show_term {
        app.layout_rects.terminal = main_rows[2];
        app.sync_terminal_size();
        draw_terminal(frame, app, main_rows[2]);
    } else {
        app.layout_rects.terminal = Rect::default();
    }

    draw_status_bar(frame, app, root[2]);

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

fn draw_vertical_rule(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let style = Style::default()
        .fg(rgb(app.theme.panel_border))
        .bg(rgb(app.theme.editor_bg));
    let lines: Vec<Line> = (0..area.height)
        .map(|_| Line::from(Span::styled("│", style)))
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_tab_bar(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let t = &app.theme;
    let bar_bg = rgb(t.tabs_bg);
    let mut spans: Vec<Span> = Vec::new();
    let mut used = 0usize;
    let max_w = area.width as usize;

    for (i, tab) in app.tabs.iter().enumerate() {
        let is_active = i == app.active_tab && app.diff_view.is_none();
        let dirty = if tab.is_dirty() { "● " } else { "" };
        let label = format!(" {dirty}{} ", tab.title());
        let w = label.chars().count();
        if used + w + 1 > max_w {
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
        spans.push(Span::styled("│", Style::default().fg(rgb(t.tab_border)).bg(bar_bg)));
        used += w + 1;
    }

    if let Some(diff) = &app.diff_view {
        let label = format!(" Diff: {} ", truncate_str(&diff.title, 28));
        if used + label.chars().count() <= max_w {
            spans.push(Span::styled(
                label,
                Style::default()
                    .fg(rgb(t.tab_active_fg))
                    .bg(rgb(t.tab_active_bg))
                    .add_modifier(Modifier::BOLD),
            ));
        }
    }

    let para = Paragraph::new(Line::from(spans)).style(Style::default().bg(bar_bg));
    frame.render_widget(para, area);
}

fn draw_sidebar(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let t = &app.theme;
    let bg = rgb(t.sidebar_bg);
    let fg = rgb(t.sidebar_fg);
    let muted = rgb(t.muted_fg);
    let sel_bg = rgb(t.palette_selected_bg);
    let focused = matches!(
        app.focus,
        FocusPane::Sidebar
            | FocusPane::SearchInput
            | FocusPane::GitCommitInput
            | FocusPane::ExplorerPrompt
    );

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(area);

    // Compact 1-row sidebar tab header
    let header_spans = vec![
        sidebar_tab_span(" FILES ", app.sidebar_tab == SidebarTab::Explorer, t, focused),
        Span::styled(" ", Style::default().bg(bg)),
        sidebar_tab_span(" SEARCH ", app.sidebar_tab == SidebarTab::Search, t, focused),
        Span::styled(" ", Style::default().bg(bg)),
        sidebar_tab_span(" GIT ", app.sidebar_tab == SidebarTab::Git, t, focused),
    ];
    frame.render_widget(
        Paragraph::new(Line::from(header_spans)).style(Style::default().bg(bg)),
        rows[0],
    );

    let body = rows[1];
    let w = body.width as usize;

    match app.sidebar_tab {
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
                        if row.expanded { "▾ " } else { "▸ " }
                    } else {
                        "  "
                    };
                    let raw = format!(" {indent}{glyph}{}", row.name);
                    let text = pad_or_truncate(&raw, w);
                    let style = if is_sel && focused {
                        Style::default().fg(rgb(t.tab_active_fg)).bg(sel_bg).add_modifier(Modifier::BOLD)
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
                lines.push(Line::from(Span::styled(" No folder open", Style::default().fg(muted).bg(bg))));
            }

            if let Some(prompt) = &app.explorer_prompt {
                let label = match prompt.kind {
                    ExplorerPromptKind::NewFile { .. } => "New file: ",
                    ExplorerPromptKind::NewFolder { .. } => "New dir: ",
                    ExplorerPromptKind::Rename { .. } => "Rename: ",
                };
                let text = pad_or_truncate(&format!(" {label}{}", prompt.value), w);
                lines.push(Line::from(Span::styled(
                    text,
                    Style::default()
                        .fg(rgb(t.tab_active_fg))
                        .bg(rgb(t.palette_input_bg)),
                )));
                let cx = body.x + (1 + label.len() + prompt.value.chars().count()).min(w.saturating_sub(1)) as u16;
                let cy = body.y + lines.len().saturating_sub(1) as u16;
                frame.set_cursor_position(Position::new(cx, cy));
            }

            frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), body);
        }
        SidebarTab::Search => {
            let mut lines: Vec<Line> = Vec::new();
            let input_prefix = " / ";
            let input_text = pad_or_truncate(&format!("{input_prefix}{}", app.search_query), w);
            let input_style = if app.focus == FocusPane::SearchInput {
                Style::default()
                    .fg(rgb(t.tab_active_fg))
                    .bg(rgb(t.palette_input_bg))
            } else {
                Style::default().fg(fg).bg(rgb(t.current_line_bg))
            };
            lines.push(Line::from(Span::styled(input_text, input_style)));

            if app.focus == FocusPane::SearchInput {
                let cx = body.x + (input_prefix.len() + app.search_query.chars().count()).min(w.saturating_sub(1)) as u16;
                frame.set_cursor_position(Position::new(cx, body.y));
            }

            let max_rows = body.height.saturating_sub(1) as usize;
            if app.search_results.is_empty() {
                let hint = if app.search_query.is_empty() {
                    " Type to search workspace"
                } else {
                    " No matches"
                };
                lines.push(Line::from(Span::styled(hint, Style::default().fg(muted).bg(bg))));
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
                let branch = if app.git_status.branch.is_empty() {
                    "HEAD"
                } else {
                    &app.git_status.branch
                };
                lines.push(Line::from(Span::styled(
                    pad_or_truncate(&format!(" ⎇ {branch}"), w),
                    Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
                )));

                let commit_prefix = " msg: ";
                let commit_text = pad_or_truncate(&format!("{commit_prefix}{}", app.git_commit_msg), w);
                let commit_style = if app.focus == FocusPane::GitCommitInput {
                    Style::default()
                        .fg(rgb(t.tab_active_fg))
                        .bg(rgb(t.palette_input_bg))
                } else {
                    Style::default().fg(muted).bg(rgb(t.current_line_bg))
                };
                lines.push(Line::from(Span::styled(commit_text, commit_style)));
                if app.focus == FocusPane::GitCommitInput {
                    let cx = body.x + (commit_prefix.len() + app.git_commit_msg.chars().count()).min(w.saturating_sub(1)) as u16;
                    frame.set_cursor_position(Position::new(cx, body.y + 1));
                }

                let flat = app.git_entries_flat();
                if flat.is_empty() {
                    lines.push(Line::from(Span::styled(
                        " Working tree clean",
                        Style::default().fg(muted).bg(bg),
                    )));
                } else {
                    let max_rows = body.height.saturating_sub(2) as usize;
                    for (i, (staged, entry)) in flat.iter().take(max_rows).enumerate() {
                        let is_sel = i == app.git_selected && app.focus == FocusPane::Sidebar;
                        let tag = if *staged { "S" } else { " " };
                        let raw = format!(" {tag} {} {}", entry.code, entry.path);
                        let text = pad_or_truncate(&raw, w);
                        let style = if is_sel {
                            Style::default().fg(rgb(t.tab_active_fg)).bg(sel_bg)
                        } else if *staged {
                            Style::default().fg(rgb_u32(0x73c991)).bg(bg)
                        } else {
                            Style::default().fg(fg).bg(bg)
                        };
                        lines.push(Line::from(Span::styled(text, style)));
                    }
                }
            }
            frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), body);
        }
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
        Span::styled(label, Style::default().fg(rgb(t.muted_fg)).bg(rgb(t.sidebar_bg)))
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
            app.find_query.clone(),
            Style::default().fg(fg).bg(if app.focus == FocusPane::FindInput { input_bg } else { bg }),
        ),
        Span::styled(count_str, Style::default().fg(muted).bg(bg)),
    ])];

    if app.find_with_replace && area.height >= 2 {
        let rep_prefix = " Replace: ";
        lines.push(Line::from(vec![
            Span::styled(rep_prefix, Style::default().fg(muted).bg(bg)),
            Span::styled(
                app.replace_query.clone(),
                Style::default().fg(fg).bg(if app.focus == FocusPane::ReplaceInput { input_bg } else { bg }),
            ),
            Span::styled(
                "  Tab:switch  Enter:one  Ctrl+Enter:all",
                Style::default().fg(muted).bg(bg),
            ),
        ]));
    }

    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), area);

    if app.focus == FocusPane::FindInput {
        let cx = area.x + (find_prefix.len() + app.find_query.chars().count()).min(area.width.saturating_sub(1) as usize) as u16;
        frame.set_cursor_position(Position::new(cx, area.y));
    } else if app.focus == FocusPane::ReplaceInput && area.height >= 2 {
        let cx = area.x + (10 + app.replace_query.chars().count()).min(area.width.saturating_sub(1) as usize) as u16;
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
    let code_w = area.width.saturating_sub(gutter_w) as usize;
    let vp_rows = area.height as usize;

    let sel_range = ed.selections.primary().range();
    let has_sel = !sel_range.is_empty();

    let mut lines: Vec<Line> = Vec::with_capacity(vp_rows);

    for row_idx in 0..vp_rows {
        let line_idx = ed.scroll_y + row_idx;
        if line_idx >= total_lines {
            lines.push(Line::from(vec![
                Span::styled(
                    format!(" {:>digits$}   ", "~"),
                    Style::default().fg(rgb(t.muted_fg)).bg(gutter_bg),
                ),
            ]));
            continue;
        }

        let is_cur = line_idx == cursor_line;
        let line_bg = if is_cur { cur_line_bg } else { bg };

        // Diagnostic indicator for this line
        let diag_sev = ed
            .diagnostics
            .iter()
            .filter(|d| d.line == line_idx)
            .map(|d| d.severity)
            .min_by_key(|s| match s {
                DiagnosticSeverity::Error => 0,
                DiagnosticSeverity::Warning => 1,
                DiagnosticSeverity::Info => 2,
                DiagnosticSeverity::Hint => 3,
            });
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
        spans.push(Span::styled(diag_ch, Style::default().fg(diag_color).bg(gutter_bg)));
        spans.push(Span::styled(
            format!("{:>digits$} ", line_idx + 1),
            Style::default()
                .fg(if is_cur { ln_active_fg } else { ln_fg })
                .bg(gutter_bg),
        ));
        spans.push(Span::styled(git_ch, Style::default().fg(git_color).bg(gutter_bg)));
        spans.push(Span::styled(" ", Style::default().bg(line_bg)));

        let line_start = ed.buffer.line_start_offset(line_idx).unwrap_or(0);
        let raw_line = ed.buffer.line_text(line_idx).unwrap_or_default();
        let line_text = raw_line.trim_end_matches(&['\r', '\n'][..]);
        let tokens = highlight_line(line_text, ed.language);

        // Render visible horizontal window [scroll_x .. scroll_x + code_w]
        let mut col_pos = 0usize;
        for tok in tokens {
            let slice = &line_text[tok.range.clone()];
            let fg = token_color(tok.kind, is_light);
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

        // Fill remainder of current line with cur_line_bg
        if is_cur && col_pos < ed.scroll_x + code_w {
            let pad = (ed.scroll_x + code_w) - col_pos.max(ed.scroll_x);
            if pad > 0 {
                spans.push(Span::styled(" ".repeat(pad), Style::default().bg(cur_line_bg)));
            }
        }

        lines.push(Line::from(spans));
    }

    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), area);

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

fn draw_diff_view(frame: &mut Frame, app: &TuiApp, area: Rect) {
    let t = &app.theme;
    let bg = rgb(t.editor_bg);
    let Some(diff) = &app.diff_view else {
        return;
    };
    let vp_rows = area.height as usize;
    let mut lines: Vec<Line> = Vec::with_capacity(vp_rows);
    for line in diff.lines.iter().skip(diff.scroll).take(vp_rows) {
        let style = if line.starts_with('+') && !line.starts_with("+++") {
            Style::default().fg(rgb_u32(0x73c991)).bg(rgb_u32(0x1b3324))
        } else if line.starts_with('-') && !line.starts_with("---") {
            Style::default().fg(rgb_u32(0xf14c4c)).bg(rgb_u32(0x3a1d1d))
        } else if line.starts_with("@@") {
            Style::default().fg(rgb_u32(0x569cd6)).bg(bg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(rgb(t.editor_fg)).bg(bg)
        };
        lines.push(Line::from(Span::styled(line.clone(), style)));
    }
    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), area);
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
        &format!(" TERMINAL · {title}  (Alt+Up: editor  F4: hide)"),
        rows[0].width as usize,
    );
    frame.render_widget(Paragraph::new(Line::from(Span::styled(header, hdr_style))), rows[0]);

    let body = rows[1];
    let Some(term) = &app.terminal else {
        frame.render_widget(Paragraph::new("").style(Style::default().bg(bg)), body);
        return;
    };

    let screen = term.screen(focused);
    let mut lines: Vec<Line> = Vec::with_capacity(body.height as usize);
    for row_spans in screen.rows.iter().take(body.height as usize) {
        let mut out: Vec<Span> = Vec::new();
        let mut cur_col = 0u16;
        for sp in row_spans {
            if sp.col > cur_col {
                out.push(Span::styled(
                    " ".repeat((sp.col - cur_col) as usize),
                    Style::default().bg(bg),
                ));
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
            out.push(Span::styled(sp.text.clone(), st));
            cur_col = cur_col.saturating_add(sp.cols);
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

    let left = format!("{branch}{diags}{notice}");
    let right = format!("Ln {ln}, Col {col} │ {lang} │ ^P Open ^B Tree F1 Cmds F4 Term ^Q Quit ");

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
    let w = (area.width * 7 / 10).clamp(36, 76).min(area.width.saturating_sub(2));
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
        PaletteMode::SaveAs => " Save As ",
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

    let prompt = format!(" > {}", app.palette_query);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            pad_or_truncate(&prompt, rows[0].width as usize),
            Style::default()
                .fg(rgb(t.tab_active_fg))
                .bg(rgb(t.palette_input_bg)),
        ))),
        rows[0],
    );
    let cx = rows[0].x + (3 + app.palette_query.chars().count()).min(rows[0].width.saturating_sub(1) as usize) as u16;
    frame.set_cursor_position(Position::new(cx, rows[0].y));

    let items = app.filtered_palette_items();
    let list_h = rows[1].height as usize;
    let start = app.palette_selected.saturating_sub(list_h.saturating_sub(1));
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
        let r_len = right.chars().count();
        let l_budget = iw.saturating_sub(r_len + 3);
        let l_txt = truncate_str(label, l_budget);
        let pad = iw.saturating_sub(l_txt.chars().count() + r_len + 2);
        lines.push(Line::from(vec![
            Span::styled(format!(" {l_txt}"), Style::default().fg(fg).bg(bg)),
            Span::styled(" ".repeat(pad), Style::default().bg(bg)),
            Span::styled(format!("{right} "), Style::default().fg(rgb(t.muted_fg)).bg(bg)),
        ]));
    }
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(rgb(t.palette_bg))),
        rows[1],
    );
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
    let h = (text.lines().count() as u16 + 2).clamp(3, 10).min(area.height.saturating_sub(4));
    let rect = Rect::new(
        area.x + area.width.saturating_sub(w + 2),
        area.y + 2,
        w,
        h,
    );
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

fn truncate_str(s: &str, max_chars: usize) -> String {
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
