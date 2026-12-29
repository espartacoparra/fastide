use std::collections::HashMap;
use std::ops::Range;
use std::panic::Location;

use git::GutterMark;
use gpui::{
    fill, point, px, rgb, size, App, Bounds, ContentMask, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId,
    LayoutId, Pixels, Point, ShapedLine, SharedString, Style, TextAlign, TextRun, UnderlineStyle,
    Window,
};
use lsp_client::{Diagnostic, DiagnosticSeverity};
use syntax::{advance_line_state, highlight_line_with_state, matching_bracket, Language, LineState};

use crate::editor::{DiffLineKind, EditorView};
use crate::theme::hsla;

pub const FONT_SIZE_PX: f32 = 14.0;
pub const LINE_HEIGHT_PX: f32 = 21.0;
pub const GUTTER_PAD_LEFT_PX: f32 = 12.0;
pub const GUTTER_PAD_RIGHT_PX: f32 = 14.0;
pub const TEXT_PAD_LEFT_PX: f32 = 10.0;
pub const TOP_PADDING_PX: f32 = 6.0;
pub const VERTICAL_SCROLLBAR_WIDTH_PX: f32 = 12.0;
pub const MINIMAP_WIDTH_PX: f32 = 76.0;
pub const MINIMAP_MIN_EDITOR_WIDTH_PX: f32 = 340.0;
const MINIMAP_LINE_STEP_PX: f32 = 2.0;
pub const HORIZONTAL_SCROLLBAR_HEIGHT_PX: f32 = 8.0;
pub const MIN_HORIZONTAL_THUMB_WIDTH_PX: f32 = 36.0;
const CARET_WIDTH_PX: f32 = 2.0;

#[derive(Clone, Copy)]
struct MinimapLine {
    line_idx: usize,
    indent: u16,
    len: u16,
    is_comment: bool,
}

#[derive(Clone)]
pub struct VisibleLine {
    pub line_index: usize,
    pub byte_range: Range<usize>,
    pub shaped: ShapedLine,
    pub origin_y: Pixels,
}

#[derive(Clone)]
pub struct EditorLayout {
    pub bounds: Bounds<Pixels>,
    pub gutter_width: Pixels,
    pub right_strip_width: Pixels,
    pub text_origin_x: Pixels,
    pub line_height: Pixels,
    pub total_lines: usize,
    pub content_width: Pixels,
    pub visible_lines: Vec<VisibleLine>,
}

impl EditorLayout {
    pub fn byte_offset_for_point(&self, pos: Point<Pixels>, buf_len: usize) -> usize {
        if self.visible_lines.is_empty() {
            return 0;
        }
        let local_y = pos.y - self.bounds.origin.y - px(TOP_PADDING_PX);
        let row = if local_y < px(0.0) {
            0
        } else {
            let line = self
                .visible_lines
                .iter()
                .position(|l| pos.y < l.origin_y + self.line_height);
            line.unwrap_or(self.visible_lines.len() - 1)
        };
        let vline = &self.visible_lines[row];
        let x = (pos.x - self.text_origin_x).max(px(0.0));
        let in_line = vline.shaped.closest_index_for_x(x);
        (vline.byte_range.start + in_line).min(buf_len)
    }

    pub fn caret_bounds_for_offset(&self, byte_offset: usize) -> Option<Bounds<Pixels>> {
        for vline in &self.visible_lines {
            if byte_offset >= vline.byte_range.start && byte_offset <= vline.byte_range.end {
                let rel = byte_offset - vline.byte_range.start;
                let x = self.text_origin_x + vline.shaped.x_for_index(rel);
                return Some(Bounds::new(
                    point(x, vline.origin_y),
                    size(px(CARET_WIDTH_PX), self.line_height),
                ));
            }
        }
        None
    }
}

pub struct EditorElement {
    editor: Entity<EditorView>,
}

impl EditorElement {
    pub fn new(editor: Entity<EditorView>) -> Self {
        Self { editor }
    }
}

pub struct PrepaintState {
    hitbox: Hitbox,
    layout: EditorLayout,
    gutter_lines: Vec<(usize, ShapedLine, Pixels)>,
    primary_line: usize,
    selections: Vec<Range<usize>>,
    find_matches: Vec<Range<usize>>,
    word_matches: Vec<Range<usize>>,
    bracket_matches: Vec<Range<usize>>,
    carets: Vec<usize>,
    git_markers: HashMap<usize, GutterMark>,
    diag_lines: HashMap<usize, DiagnosticSeverity>,
    diag_inline: HashMap<usize, (DiagnosticSeverity, ShapedLine)>,
    blame_inline: Option<(usize, ShapedLine)>,
    error_lens_enabled: bool,
    minimap_lines: Vec<MinimapLine>,
    minimap_start_line: usize,
    scroll_y: Pixels,
    scroll_x: Pixels,
    is_focused: bool,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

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
        cx: &mut App,
    ) -> Self::PrepaintState {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);

        let (
            font_family,
            font_scale,
            word_wrap,
            total_lines,
            scroll_y,
            scroll_x,
            primary_line,
            selections,
            find_matches,
            word_matches,
            bracket_matches,
            carets,
            marked_range,
            language,
            git_markers,
            diag_lines,
            inline_diags,
            blame_text,
            error_lens_enabled,
            is_focused,
            raw_lines,
        ) = {
            let view = self.editor.read(cx);
            let font_family = view.font_family.clone();
            let font_scale = view.font_scale;
            let word_wrap = view.word_wrap;
            let line_h_px = LINE_HEIGHT_PX * font_scale;
            let total_lines = view.buffer.line_count();
            let scroll_y = view.clamped_scroll_y(bounds.size.height);
            let scroll_x = view.scroll_x.max(px(0.0));
            let first_line = ((f32::from(scroll_y) / line_h_px).floor().max(0.0) as usize)
                .min(total_lines.saturating_sub(1));
            let visible_count = ((f32::from(bounds.size.height) / line_h_px).ceil() as usize) + 2;
            let raw_lines = view.buffer.lines_in_range(first_line, visible_count);
            let primary = view.selections.primary();
            let primary_line = view.buffer.line_index(primary.head);
            let selections: Vec<Range<usize>> = view
                .selections
                .as_slice()
                .iter()
                .filter(|s| !s.is_empty())
                .map(|s| s.range())
                .collect();
            let find_matches = view.find_matches.clone();

            // Matching bracket pair & current-word occurrence highlights (capped to 250KB).
            let mut bracket_matches = Vec::new();
            let mut word_matches = Vec::new();
            if view.buffer.len() <= 250_000 {
                let text = view.buffer.text();
                let bytes = text.as_bytes();
                let head = primary.head.min(bytes.len());
                let probe = if head < bytes.len()
                    && matches!(bytes[head], b'(' | b')' | b'[' | b']' | b'{' | b'}')
                {
                    Some(head)
                } else if head > 0
                    && matches!(bytes[head - 1], b'(' | b')' | b'[' | b']' | b'{' | b'}')
                {
                    Some(head - 1)
                } else {
                    None
                };
                if let Some(pos) = probe {
                    if let Some(other) = matching_bracket(&text, pos) {
                        bracket_matches.push(pos..pos + 1);
                        bracket_matches.push(other..other + 1);
                    }
                }

                // Current-word occurrence highlight (VSCode editor.occurrencesHighlight)
                if find_matches.is_empty() && selections.is_empty() && !bytes.is_empty() {
                    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
                    let wpos = if head < bytes.len() && is_word(bytes[head]) {
                        Some(head)
                    } else if head > 0 && is_word(bytes[head - 1]) {
                        Some(head - 1)
                    } else {
                        None
                    };
                    if let Some(wp) = wpos {
                        let mut ws = wp;
                        while ws > 0 && is_word(bytes[ws - 1]) {
                            ws -= 1;
                        }
                        let mut we = wp + 1;
                        while we < bytes.len() && is_word(bytes[we]) {
                            we += 1;
                        }
                        if we - ws >= 2 && !bytes[ws].is_ascii_digit() {
                            let word = &text[ws..we];
                            let mut pos = 0;
                            while let Some(rel) = text[pos..].find(word) {
                                let s = pos + rel;
                                let e = s + word.len();
                                let left_ok = s == 0 || !is_word(bytes[s - 1]);
                                let right_ok = e == bytes.len() || !is_word(bytes[e]);
                                if left_ok && right_ok {
                                    word_matches.push(s..e);
                                    if word_matches.len() >= 100 {
                                        break;
                                    }
                                }
                                pos = e;
                            }
                            if word_matches.len() < 2 {
                                word_matches.clear();
                            }
                        }
                    }
                }
            }

            let carets: Vec<usize> = view.selections.as_slice().iter().map(|s| s.head).collect();
            let marked_range = view.marked_range.clone();
            let language = view.language;
            let git_markers = view.git_markers.clone();
            let error_lens_enabled = view.error_lens_enabled;
            let mut diag_lines: HashMap<usize, DiagnosticSeverity> = HashMap::new();
            for d in &view.diagnostics {
                let entry = diag_lines.entry(d.line).or_insert(d.severity);
                if severity_rank(d.severity) < severity_rank(*entry) {
                    *entry = d.severity;
                }
            }
            let inline_diags = if error_lens_enabled {
                select_inline_diagnostics(&view.diagnostics)
            } else {
                HashMap::new()
            };
            let blame_text = if !inline_diags.contains_key(&primary_line) {
                view.blame_lines.get(&primary_line).map(|b| {
                    let now_secs = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    b.format_inline(now_secs)
                })
            } else {
                None
            };
            let is_focused = view.focus_handle.is_focused(window);
            (
                font_family,
                font_scale,
                word_wrap,
                total_lines,
                scroll_y,
                scroll_x,
                primary_line,
                selections,
                find_matches,
                word_matches,
                bracket_matches,
                carets,
                marked_range,
                language,
                git_markers,
                diag_lines,
                inline_diags,
                blame_text,
                error_lens_enabled,
                is_focused,
                raw_lines,
            )
        };

        let font = EditorView::mono_font_for(font_family.as_deref());
        let line_height = px(LINE_HEIGHT_PX * font_scale);
        let font_size = px(FONT_SIZE_PX * font_scale);

        let theme = self.editor.read(cx).theme.clone();

        // Measure max line number width for dynamic gutter sizing.
        let digits = total_lines.max(1).ilog10() as usize + 1;
        let sample_digits: SharedString = "9".repeat(digits.max(3)).into();
        let sample_run = TextRun {
            len: sample_digits.len(),
            font: font.clone(),
            color: hsla(theme.line_number),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let digits_width = window
            .text_system()
            .shape_line(sample_digits, font_size, &[sample_run], None)
            .width();
        let gutter_width = px(GUTTER_PAD_LEFT_PX) + digits_width + px(GUTTER_PAD_RIGHT_PX);
        let show_minimap = f32::from(bounds.size.width) >= MINIMAP_MIN_EDITOR_WIDTH_PX
            && self.editor.read(cx).diff_line_kinds.is_empty();
        let right_strip_width = if show_minimap {
            px(MINIMAP_WIDTH_PX)
        } else {
            px(VERTICAL_SCROLLBAR_WIDTH_PX)
        };
        let effective_scroll_x = if word_wrap { px(0.0) } else { scroll_x };
        let digits_count = digits.max(3) as f32;
        let char_width = (f32::from(digits_width) / digits_count).max(4.0);
        let available_text_width = (f32::from(bounds.size.width)
            - f32::from(gutter_width)
            - f32::from(right_strip_width)
            - TEXT_PAD_LEFT_PX
            - 4.0)
            .max(char_width * 4.0);
        let max_cols = (available_text_width / char_width).floor().max(4.0) as usize;
        let text_origin_x =
            bounds.origin.x + gutter_width + px(TEXT_PAD_LEFT_PX) - effective_scroll_x;

        let mut visible_lines = Vec::with_capacity(raw_lines.len());
        let mut gutter_lines = Vec::with_capacity(raw_lines.len());
        let mut content_width = px(0.0);
        let mut diag_inline: HashMap<usize, (DiagnosticSeverity, ShapedLine)> = HashMap::new();
        let inline_font_size = px(FONT_SIZE_PX * font_scale * 0.90);
        let blame_inline = blame_text.map(|msg| {
            let text_str: SharedString = format!("  {msg}").into();
            let mut color = hsla(theme.muted_fg);
            color.a = 0.58;
            let run = TextRun {
                len: text_str.len(),
                font: font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window
                .text_system()
                .shape_line(text_str, inline_font_size, &[run], None);
            (primary_line, shaped)
        });
        let max_y = bounds.origin.y + bounds.size.height + line_height;
        let first_line_idx = raw_lines.first().map(|(idx, _, _)| *idx).unwrap_or(0);
        let mut cur_y =
            bounds.origin.y + px(TOP_PADDING_PX) + line_height * (first_line_idx as f32) - scroll_y;

        let is_light = {
            let v = theme.editor_bg.0;
            let r = (v >> 16) & 0xff;
            let g = (v >> 8) & 0xff;
            let b = v & 0xff;
            (r * 299 + g * 587 + b * 114) / 1000 > 128
        };
        let mut line_state = LineState::default();
        if first_line_idx > 0
            && matches!(
                language,
                Language::Vue
                    | Language::Php
                    | Language::Html
                    | Language::Css
                    | Language::Rust
                    | Language::TypeScript
                    | Language::TypeScriptReact
                    | Language::JavaScript
                    | Language::JavaScriptReact
                    | Language::Go
            )
        {
            let scan_start = first_line_idx.saturating_sub(400);
            let editor = self.editor.read(cx);
            for prev_idx in scan_start..first_line_idx {
                if let Some(prev_text) = editor.buffer.line_text(prev_idx) {
                    let trimmed = prev_text.trim_end_matches(&['\r', '\n'][..]);
                    line_state = advance_line_state(trimmed, language, line_state);
                }
            }
        }

        for (line_idx, byte_range, text) in raw_lines {
            if cur_y > max_y {
                break;
            }

            let diag_sev = diag_lines.get(&line_idx).copied();
            let (runs, next_state) = build_line_runs(
                &text,
                &byte_range,
                language,
                line_state,
                &theme.name,
                is_light,
                marked_range.as_ref(),
                diag_sev,
                &font,
                hsla(theme.ime_underline),
            );
            line_state = next_state;

            let num_str: SharedString = (line_idx + 1).to_string().into();
            let num_color = if line_idx == primary_line {
                hsla(theme.line_number_active)
            } else {
                hsla(theme.line_number)
            };
            let num_run = TextRun {
                len: num_str.len(),
                font: font.clone(),
                color: num_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped_num = window
                .text_system()
                .shape_line(num_str, font_size, &[num_run], None);

            let chunks = if word_wrap {
                wrap_line_ranges(&text, max_cols)
            } else {
                std::iter::once(0..text.len()).collect()
            };
            for (chunk_idx, chunk) in chunks.into_iter().enumerate() {
                if cur_y > max_y {
                    break;
                }
                let chunk_runs = slice_runs(&runs, chunk.clone());
                let chunk_text = SharedString::from(text[chunk.clone()].to_string());
                let shaped =
                    window
                        .text_system()
                        .shape_line(chunk_text, font_size, &chunk_runs, None);
                content_width = content_width.max(
                    shaped.width() + px(TEXT_PAD_LEFT_PX + 16.0),
                );

                visible_lines.push(VisibleLine {
                    line_index: line_idx,
                    byte_range: (byte_range.start + chunk.start)..(byte_range.start + chunk.end),
                    shaped,
                    origin_y: cur_y,
                });
                if chunk_idx == 0 {
                    gutter_lines.push((line_idx, shaped_num.clone(), cur_y));
                    if let Some((sev, msg)) = inline_diags.get(&line_idx) {
                        let text_str: SharedString = format!("  {msg}").into();
                        let run = TextRun {
                            len: text_str.len(),
                            font: font.clone(),
                            color: error_lens_fg(*sev),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let shaped_inline = window.text_system().shape_line(
                            text_str,
                            inline_font_size,
                            &[run],
                            None,
                        );
                        diag_inline.insert(line_idx, (*sev, shaped_inline));
                    }
                }
                cur_y += line_height;
            }
        }

        // Sample zoomed-out code bars for the minimap (bounded to viewport height / 2px).
        let (minimap_start_line, minimap_lines) = if show_minimap && total_lines > 0 {
            let max_rows = ((f32::from(bounds.size.height) - 8.0) / MINIMAP_LINE_STEP_PX)
                .floor()
                .max(1.0) as usize;
            let content_h = TOP_PADDING_PX * 2.0 + f32::from(line_height) * (total_lines as f32);
            let max_scroll = (content_h - f32::from(bounds.size.height)).max(1.0);
            let scroll_frac = (f32::from(scroll_y) / max_scroll).clamp(0.0, 1.0);
            let start_line = if total_lines > max_rows {
                ((total_lines - max_rows) as f32 * scroll_frac).round() as usize
            } else {
                0
            };
            let end_line = (start_line + max_rows).min(total_lines);
            let editor = self.editor.read(cx);
            let mut rows = Vec::with_capacity(end_line - start_line);
            for li in start_line..end_line {
                if let Some(text) = editor.buffer.line_text(li) {
                    let line = text.trim_end_matches(&['\r', '\n'][..]);
                    let trimmed = line.trim_start();
                    if !trimmed.is_empty() {
                        let indent: usize = line[..line.len() - trimmed.len()]
                            .chars()
                            .map(|c| if c == '\t' { 4 } else { 1 })
                            .sum();
                        let len = trimmed.chars().count();
                        let is_comment = trimmed.starts_with("//")
                            || trimmed.starts_with('#')
                            || trimmed.starts_with("/*")
                            || trimmed.starts_with('*')
                            || trimmed.starts_with("<!--");
                        rows.push(MinimapLine {
                            line_idx: li,
                            indent: indent.min(u16::MAX as usize) as u16,
                            len: len.min(u16::MAX as usize) as u16,
                            is_comment,
                        });
                    }
                }
            }
            (start_line, rows)
        } else {
            (0, Vec::new())
        };

        let layout = EditorLayout {
            bounds,
            gutter_width,
            right_strip_width,
            text_origin_x,
            line_height,
            total_lines,
            content_width,
            visible_lines,
        };

        PrepaintState {
            hitbox,
            layout,
            gutter_lines,
            primary_line,
            selections,
            find_matches,
            word_matches,
            bracket_matches,
            carets,
            git_markers,
            diag_lines,
            diag_inline,
            blame_inline,
            error_lens_enabled,
            minimap_lines,
            minimap_start_line,
            scroll_y,
            scroll_x,
            is_focused,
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
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        window.set_cursor_style(CursorStyle::IBeam, &prepaint.hitbox);

        let layout_snapshot = prepaint.layout.clone();
        let clamped_scroll_y = prepaint.scroll_y;
        self.editor.update(cx, |view, _| {
            view.last_layout = Some(layout_snapshot);
            if !view.scroll_animating
                && (f32::from(view.scroll_y) - f32::from(clamped_scroll_y)).abs() > 0.5
            {
                view.scroll_y = clamped_scroll_y;
                view.scroll_target_y = clamped_scroll_y;
            }
        });

        let (theme, diff_line_kinds) = {
            let view = self.editor.read(cx);
            (view.theme.clone(), view.diff_line_kinds.clone())
        };
        let layout = &prepaint.layout;
        let line_height = layout.line_height;
        let gutter_width = layout.gutter_width;
        let right_strip_width = layout.right_strip_width;

        window.paint_quad(fill(bounds, hsla(theme.editor_bg)));

        let text_area_bounds = Bounds::new(
            point(bounds.origin.x + gutter_width, bounds.origin.y),
            size(
                (bounds.size.width - gutter_width - right_strip_width).max(px(0.0)),
                bounds.size.height,
            ),
        );

        window.with_content_mask(
            Some(ContentMask {
                bounds: text_area_bounds,
            }),
            |window| {
                // Diff line backgrounds and current line highlight
                for vline in &layout.visible_lines {
                    if let Some(kind) = diff_line_kinds.get(&vline.line_index) {
                        let row_bounds = Bounds::new(
                            point(text_area_bounds.origin.x, vline.origin_y),
                            size(text_area_bounds.size.width, line_height),
                        );
                        let diff_bg = match kind {
                            DiffLineKind::Added => gpui::Hsla::from(rgb(0x234a2e)).opacity(0.45),
                            DiffLineKind::Removed => gpui::Hsla::from(rgb(0x5c2327)).opacity(0.45),
                        };
                        window.paint_quad(fill(row_bounds, diff_bg));
                    } else if vline.line_index == prepaint.primary_line {
                        let row_bounds = Bounds::new(
                            point(text_area_bounds.origin.x, vline.origin_y),
                            size(text_area_bounds.size.width, line_height),
                        );
                        window.paint_quad(fill(row_bounds, hsla(theme.current_line_bg)));
                    }
                    if prepaint.error_lens_enabled {
                        if let Some(sev) = prepaint.diag_lines.get(&vline.line_index) {
                            let row_bounds = Bounds::new(
                                point(text_area_bounds.origin.x, vline.origin_y),
                                size(text_area_bounds.size.width, line_height),
                            );
                            window.paint_quad(fill(row_bounds, error_lens_row_bg(*sev)));
                        }
                    }
                }

                // Current-word occurrence highlights
                let word_bg: gpui::Hsla = rgb(0x2d333b).into();
                for wm in &prepaint.word_matches {
                    paint_range_highlight(wm, layout, line_height, word_bg, window);
                }

                // Matching bracket highlights
                let bracket_bg: gpui::Hsla = rgb(0x3a4a5e).into();
                for bm in &prepaint.bracket_matches {
                    paint_range_highlight(bm, layout, line_height, bracket_bg, window);
                }

                // In-file find match highlights
                let find_bg: gpui::Hsla = rgb(0x515c6a).into();
                for m in &prepaint.find_matches {
                    paint_range_highlight(m, layout, line_height, find_bg, window);
                }

                // Selection highlights
                for sel in &prepaint.selections {
                    paint_range_highlight(
                        sel,
                        layout,
                        line_height,
                        hsla(theme.selection_bg),
                        window,
                    );
                }

                // Visible lines text (syntax highlighted)
                for (idx, vline) in layout.visible_lines.iter().enumerate() {
                    let _ = vline.shaped.paint(
                        point(layout.text_origin_x, vline.origin_y),
                        line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                    let is_last_chunk = layout
                        .visible_lines
                        .get(idx + 1)
                        .is_none_or(|next| next.line_index != vline.line_index);
                    if is_last_chunk {
                        let inline_x = layout.text_origin_x + vline.shaped.width() + px(16.0);
                        let right_limit = text_area_bounds.origin.x + text_area_bounds.size.width;
                        if prepaint.error_lens_enabled {
                            if let Some((_, shaped_inline)) =
                                prepaint.diag_inline.get(&vline.line_index)
                            {
                                if inline_x + px(24.0) < right_limit {
                                    let _ = shaped_inline.paint(
                                        point(inline_x, vline.origin_y),
                                        line_height,
                                        TextAlign::Left,
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                            } else if let Some((blame_line, shaped_blame)) = &prepaint.blame_inline
                            {
                                if *blame_line == vline.line_index
                                    && inline_x + px(32.0) < right_limit
                                {
                                    let _ = shaped_blame.paint(
                                        point(inline_x + px(8.0), vline.origin_y),
                                        line_height,
                                        TextAlign::Left,
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                            }
                        } else if let Some((blame_line, shaped_blame)) = &prepaint.blame_inline {
                            if *blame_line == vline.line_index && inline_x + px(32.0) < right_limit
                            {
                                let _ = shaped_blame.paint(
                                    point(inline_x + px(8.0), vline.origin_y),
                                    line_height,
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            }
                        }
                    }
                }

                // Carets
                if prepaint.is_focused {
                    for &caret_offset in &prepaint.carets {
                        if let Some(caret_bounds) = layout.caret_bounds_for_offset(caret_offset) {
                            window.paint_quad(fill(caret_bounds, hsla(theme.cursor)));
                        }
                    }
                }
            },
        );

        // Gutter background, border, Git diff markers, and line numbers
        let gutter_bounds = Bounds::new(bounds.origin, size(gutter_width, bounds.size.height));
        window.with_content_mask(
            Some(ContentMask {
                bounds: gutter_bounds,
            }),
            |window| {
                window.paint_quad(fill(gutter_bounds, hsla(theme.gutter_bg)));
                let border_bounds = Bounds::new(
                    point(bounds.origin.x + gutter_width - px(1.0), bounds.origin.y),
                    size(px(1.0), bounds.size.height),
                );
                window.paint_quad(fill(border_bounds, hsla(theme.gutter_border)));

                let right_edge = bounds.origin.x + gutter_width - px(GUTTER_PAD_RIGHT_PX);
                for (line_idx, shaped_num, origin_y) in &prepaint.gutter_lines {
                    if let Some(mark) = prepaint.git_markers.get(line_idx) {
                        let color: gpui::Hsla = match mark {
                            GutterMark::Added => rgb(0x587c0c).into(),
                            GutterMark::Modified => rgb(0x0c7d9d).into(),
                            GutterMark::Deleted => rgb(0x94151b).into(),
                        };
                        let bar = Bounds::new(
                            point(bounds.origin.x + gutter_width - px(4.0), *origin_y),
                            size(px(3.0), line_height),
                        );
                        window.paint_quad(fill(bar, color));
                    }

                    if let Some(sev) = prepaint.diag_lines.get(line_idx) {
                        let dot_color: gpui::Hsla = match sev {
                            DiagnosticSeverity::Error => rgb(0xf48771).into(),
                            DiagnosticSeverity::Warning => rgb(0xcca700).into(),
                            DiagnosticSeverity::Info | DiagnosticSeverity::Hint => {
                                rgb(0x75beff).into()
                            }
                        };
                        let dot = Bounds::new(
                            point(
                                bounds.origin.x + px(4.0),
                                *origin_y + (line_height - px(6.0)) * 0.5,
                            ),
                            size(px(6.0), px(6.0)),
                        );
                        window.paint_quad(fill(dot, dot_color));
                    }

                    let x = right_edge - shaped_num.width();
                    let _ = shaped_num.paint(
                        point(x, *origin_y),
                        line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            },
        );

        // Right-hand minimap (zoom-out code + Git change markers) & clickable vertical scrollbar
        let strip_x = bounds.origin.x + bounds.size.width - right_strip_width;
        let strip_bounds = Bounds::new(
            point(strip_x, bounds.origin.y),
            size(right_strip_width, bounds.size.height),
        );
        let is_minimap = f32::from(right_strip_width) > VERTICAL_SCROLLBAR_WIDTH_PX + 1.0;

        if is_minimap {
            window.paint_quad(fill(strip_bounds, hsla(theme.sidebar_bg).opacity(0.45)));
            window.paint_quad(fill(
                Bounds::new(
                    point(strip_x, bounds.origin.y),
                    size(px(1.0), bounds.size.height),
                ),
                hsla(theme.panel_border).opacity(0.65),
            ));

            // Paint zoomed-out code bars inside the minimap.
            let code_x = f32::from(strip_x) + 8.0;
            let max_bar_w = (f32::from(right_strip_width) - 12.0).max(8.0);
            let fg_code = hsla(theme.editor_fg).opacity(0.28);
            let fg_comment = hsla(theme.muted_fg).opacity(0.20);
            for row in &prepaint.minimap_lines {
                let rel = row.line_idx.saturating_sub(prepaint.minimap_start_line);
                let y = bounds.origin.y + px(4.0 + rel as f32 * MINIMAP_LINE_STEP_PX);
                if y + px(1.5) > bounds.origin.y + bounds.size.height {
                    break;
                }
                let indent_px = (row.indent as f32 * 0.55).min(max_bar_w * 0.65);
                let bar_w = (row.len as f32 * 0.55)
                    .max(2.0)
                    .min((max_bar_w - indent_px).max(2.0));
                let bar = Bounds::new(
                    point(px(code_x + indent_px), y),
                    size(px(bar_w), px(1.4)),
                );
                window.paint_quad(fill(bar, if row.is_comment { fg_comment } else { fg_code }));
            }
        }

        // Paint whole-file Git change ticks along the left edge of the minimap / scrollbar.
        if !prepaint.git_markers.is_empty() && layout.total_lines > 0 && bounds.size.height > px(0.0) {
            let total_f = layout.total_lines as f32;
            let track_h = f32::from(bounds.size.height);
            let marker_w = if is_minimap { px(4.0) } else { px(3.0) };
            let marker_x = strip_x + px(2.0);
            for (&line_idx, &mark) in &prepaint.git_markers {
                let y_frac = (line_idx as f32 / total_f).clamp(0.0, 1.0);
                let y = bounds.origin.y + px((y_frac * track_h).min((track_h - 3.0).max(0.0)));
                let color = match mark {
                    GutterMark::Added => gpui::Hsla::from(rgb(0x587c0c)),
                    GutterMark::Modified => gpui::Hsla::from(rgb(0x0c7d9d)),
                    GutterMark::Deleted => gpui::Hsla::from(rgb(0x94151b)),
                };
                window.paint_quad(fill(
                    Bounds::new(point(marker_x, y), size(marker_w, px(3.0))),
                    color.opacity(0.9),
                ));
            }
        }

        // Paint primary cursor indicator tick on the minimap.
        if is_minimap && layout.total_lines > 0 && bounds.size.height > px(0.0) {
            let y_frac = (prepaint.primary_line as f32 / layout.total_lines as f32).clamp(0.0, 1.0);
            let y = bounds.origin.y
                + px((y_frac * f32::from(bounds.size.height))
                    .min((f32::from(bounds.size.height) - 2.0).max(0.0)));
            window.paint_quad(fill(
                Bounds::new(point(strip_x + px(1.0), y), size(right_strip_width - px(1.0), px(2.0))),
                hsla(theme.tab_active_top_border).opacity(0.75),
            ));
        }

        // Vertical scrollbar / minimap viewport slider thumb
        let content_height = px(TOP_PADDING_PX * 2.0) + line_height * (layout.total_lines as f32);
        if content_height > bounds.size.height && bounds.size.height > px(0.0) {
            let ratio = f32::from(bounds.size.height) / f32::from(content_height);
            let thumb_height = (bounds.size.height * ratio).max(px(28.0));
            let max_scroll = f32::from(content_height - bounds.size.height).max(1.0);
            let scroll_frac = (f32::from(prepaint.scroll_y) / max_scroll).clamp(0.0, 1.0);
            let track_travel = f32::from(bounds.size.height - thumb_height).max(0.0);
            let thumb_y = bounds.origin.y + px(track_travel * scroll_frac);
            let thumb_bounds = Bounds::new(
                point(strip_x, thumb_y),
                size(right_strip_width, thumb_height),
            );
            let thumb_color = if is_minimap {
                hsla(theme.scrollbar_thumb).opacity(0.28)
            } else {
                hsla(theme.scrollbar_thumb)
            };
            window.paint_quad(fill(thumb_bounds, thumb_color));
        }

        // Horizontal scrollbar track and thumb (non-wrapped long lines).
        let viewport_width = (bounds.size.width - gutter_width - right_strip_width).max(px(0.0));
        let total_content_width = layout.content_width.max(viewport_width);
        if total_content_width > viewport_width + px(1.0)
            && viewport_width > px(0.0)
            && bounds.size.height > px(HORIZONTAL_SCROLLBAR_HEIGHT_PX)
        {
            let track_height = px(HORIZONTAL_SCROLLBAR_HEIGHT_PX);
            let track_x = bounds.origin.x + gutter_width;
            let track_y = bounds.origin.y + bounds.size.height - track_height;
            let track = Bounds::new(point(track_x, track_y), size(viewport_width, track_height));
            let track_color = hsla(theme.scrollbar_thumb).opacity(0.22);
            window.paint_quad(fill(track, track_color));
            let thumb_width = (viewport_width * (viewport_width / total_content_width))
                .max(px(MIN_HORIZONTAL_THUMB_WIDTH_PX))
                .min(viewport_width);
            let max_scroll = (total_content_width - viewport_width).max(px(1.0));
            let scroll_frac = (prepaint.scroll_x / max_scroll).clamp(0.0, 1.0);
            let thumb_x = track_x + (viewport_width - thumb_width) * scroll_frac;
            let thumb = Bounds::new(point(thumb_x, track_y), size(thumb_width, track_height));
            window.paint_quad(fill(thumb, hsla(theme.scrollbar_thumb)));
        }

        let _ = &prepaint.diag_lines;
    }
}

fn paint_range_highlight(
    range: &Range<usize>,
    layout: &EditorLayout,
    line_height: Pixels,
    color: gpui::Hsla,
    window: &mut Window,
) {
    for vline in &layout.visible_lines {
        let line_start = vline.byte_range.start;
        let line_end = vline.byte_range.end;
        if range.end < line_start || range.start > line_end {
            continue;
        }
        let s = range.start.max(line_start) - line_start;
        let e = range.end.min(line_end) - line_start;
        let x0 = layout.text_origin_x + vline.shaped.x_for_index(s);
        let mut x1 = layout.text_origin_x + vline.shaped.x_for_index(e);
        if range.end > line_end {
            x1 += px(8.0);
        }
        if x1 > x0 {
            let rect = Bounds::new(point(x0, vline.origin_y), size(x1 - x0, line_height));
            window.paint_quad(fill(rect, color));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_line_runs(
    text: &str,
    byte_range: &Range<usize>,
    language: Language,
    state: LineState,
    theme_name: &str,
    is_light: bool,
    marked_range: Option<&Range<usize>>,
    diag_severity: Option<DiagnosticSeverity>,
    font: &gpui::Font,
    ime_underline_color: gpui::Hsla,
) -> (Vec<TextRun>, LineState) {
    if text.is_empty() {
        return (Vec::new(), state);
    }

    let (spans, next_state) = highlight_line_with_state(text, language, state);
    let diag_underline = diag_severity.map(|sev| UnderlineStyle {
        thickness: px(1.0),
        color: Some(match sev {
            DiagnosticSeverity::Error => rgb(0xf44747).into(),
            DiagnosticSeverity::Warning => rgb(0xcca700).into(),
            _ => rgb(0x3794ff).into(),
        }),
        wavy: true,
    });

    let marked_rel = marked_range.and_then(|m| {
        if m.end <= byte_range.start || m.start >= byte_range.end {
            None
        } else {
            Some(
                (m.start.max(byte_range.start) - byte_range.start)
                    ..(m.end.min(byte_range.end) - byte_range.start),
            )
        }
    });

    let mut runs = Vec::with_capacity(spans.len());
    for span in spans {
        let color_rgb = span.kind.color_for_theme(theme_name, is_light);
        let color: gpui::Hsla = rgb(color_rgb).into();
        let is_marked = marked_rel
            .as_ref()
            .is_some_and(|m| span.range.start < m.end && span.range.end > m.start);
        let underline = if is_marked {
            Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(ime_underline_color),
                wavy: false,
            })
        } else {
            diag_underline
        };
        runs.push(TextRun {
            len: span.range.len(),
            font: font.clone(),
            color,
            background_color: None,
            underline,
            strikethrough: None,
        });
    }
    (runs, next_state)
}

/// Splits a single logical line into byte ranges (UTF-8 safe) that each fit
/// within `max_cols` characters. Prefers breaking after whitespace when one
/// occurs in the second half of the row; otherwise hard-wraps mid-word so narrow
/// viewports still keep every character visible.
fn wrap_line_ranges(text: &str, max_cols: usize) -> Vec<Range<usize>> {
    let max_cols = max_cols.max(1);
    if text.is_empty() {
        return std::iter::once(0..0).collect();
    }

    let mut out = Vec::new();
    let mut start = 0usize;
    while start < text.len() {
        let rest = &text[start..];
        let mut cols = 0usize;
        let mut split_at: Option<usize> = None;
        let mut last_ws_after: Option<usize> = None;

        for (rel_idx, ch) in rest.char_indices() {
            if cols == max_cols {
                split_at = Some(match last_ws_after {
                    Some(ws) if ws > 0 => start + ws,
                    _ => start + rel_idx,
                });
                break;
            }
            cols += 1;
            if ch.is_whitespace() && cols >= max_cols / 2 {
                last_ws_after = Some(rel_idx + ch.len_utf8());
            }
        }

        match split_at {
            Some(end) if end > start => {
                out.push(start..end);
                start = end;
            }
            _ => {
                out.push(start..text.len());
                break;
            }
        }
    }
    out
}

/// Extracts the sub-slice of syntax-highlighted `TextRun`s overlapping `range`.
fn slice_runs(runs: &[TextRun], range: Range<usize>) -> Vec<TextRun> {
    if range.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut pos = 0usize;
    for run in runs {
        let run_end = pos + run.len;
        let overlap_start = pos.max(range.start);
        let overlap_end = run_end.min(range.end);
        if overlap_end > overlap_start {
            let mut sliced = run.clone();
            sliced.len = overlap_end - overlap_start;
            out.push(sliced);
        }
        pos = run_end;
        if pos >= range.end {
            break;
        }
    }
    out
}

fn severity_rank(sev: DiagnosticSeverity) -> u8 {
    match sev {
        DiagnosticSeverity::Error => 0,
        DiagnosticSeverity::Warning => 1,
        DiagnosticSeverity::Info => 2,
        DiagnosticSeverity::Hint => 3,
    }
}

fn error_lens_fg(sev: DiagnosticSeverity) -> gpui::Hsla {
    match sev {
        DiagnosticSeverity::Error => gpui::hsla(0.02, 0.85, 0.72, 0.92),
        DiagnosticSeverity::Warning => gpui::hsla(0.12, 0.85, 0.58, 0.90),
        DiagnosticSeverity::Info | DiagnosticSeverity::Hint => gpui::hsla(0.57, 0.80, 0.70, 0.85),
    }
}

fn error_lens_row_bg(sev: DiagnosticSeverity) -> gpui::Hsla {
    match sev {
        DiagnosticSeverity::Error => gpui::hsla(0.0, 0.80, 0.50, 0.09),
        DiagnosticSeverity::Warning => gpui::hsla(0.12, 0.85, 0.50, 0.07),
        DiagnosticSeverity::Info | DiagnosticSeverity::Hint => gpui::hsla(0.57, 0.80, 0.55, 0.05),
    }
}

pub(crate) fn select_inline_diagnostics(
    diags: &[Diagnostic],
) -> HashMap<usize, (DiagnosticSeverity, String)> {
    let mut out: HashMap<usize, (DiagnosticSeverity, String)> = HashMap::new();
    for d in diags {
        let first_line = d.message.lines().next().unwrap_or("").trim();
        if first_line.is_empty() {
            continue;
        }
        let msg = if first_line.chars().count() > 120 {
            let truncated: String = first_line.chars().take(117).collect();
            format!("{truncated}...")
        } else {
            first_line.to_string()
        };
        match out.get_mut(&d.line) {
            Some((existing_sev, existing_msg)) => {
                if severity_rank(d.severity) < severity_rank(*existing_sev) {
                    *existing_sev = d.severity;
                    *existing_msg = msg;
                }
            }
            None => {
                out.insert(d.line, (d.severity, msg));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_line_keeps_short_and_empty_lines_single_row() {
        assert_eq!(wrap_line_ranges("", 20), vec![0..0]);
        assert_eq!(wrap_line_ranges("hello world", 20), vec![0..11]);
    }

    #[test]
    fn wrap_line_breaks_on_whitespace_and_hard_wraps_long_tokens() {
        let text = "alpha beta gamma delta";
        let ranges = wrap_line_ranges(text, 12);
        let pieces: Vec<&str> = ranges.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(pieces, vec!["alpha beta ", "gamma delta"]);

        let long_word = "abcdefghijklmnopqrstuvwxyz";
        let hard = wrap_line_ranges(long_word, 8);
        let hard_pieces: Vec<&str> = hard.iter().map(|r| &long_word[r.clone()]).collect();
        assert_eq!(hard_pieces, vec!["abcdefgh", "ijklmnop", "qrstuvwx", "yz"]);
    }

    #[test]
    fn wrap_line_handles_utf8_multibyte_chars() {
        let text = "áéíóúñüç";
        let ranges = wrap_line_ranges(text, 3);
        let pieces: Vec<&str> = ranges.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(pieces, vec!["áéí", "óúñ", "üç"]);
    }

    #[test]
    fn select_inline_diagnostics_picks_highest_severity_and_truncates() {
        let long_msg = "x".repeat(150);
        let diags = vec![
            Diagnostic {
                line: 2,
                start_col: 0,
                end_col: 1,
                severity: DiagnosticSeverity::Warning,
                message: "unused var".to_string(),
            },
            Diagnostic {
                line: 2,
                start_col: 0,
                end_col: 1,
                severity: DiagnosticSeverity::Error,
                message: "type mismatch\ndetails".to_string(),
            },
            Diagnostic {
                line: 5,
                start_col: 0,
                end_col: 1,
                severity: DiagnosticSeverity::Info,
                message: long_msg,
            },
        ];
        let selected = select_inline_diagnostics(&diags);
        assert_eq!(
            selected.get(&2),
            Some(&(DiagnosticSeverity::Error, "type mismatch".to_string()))
        );
        let (_, msg5) = selected.get(&5).unwrap();
        assert_eq!(msg5.chars().count(), 120);
        assert!(msg5.ends_with("..."));
    }
}
