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
use lsp_client::DiagnosticSeverity;
use syntax::{highlight_line, matching_bracket, Language};

use crate::editor::EditorView;
use crate::theme::hsla;

pub const FONT_SIZE_PX: f32 = 14.0;
pub const LINE_HEIGHT_PX: f32 = 21.0;
pub const GUTTER_PAD_LEFT_PX: f32 = 12.0;
pub const GUTTER_PAD_RIGHT_PX: f32 = 14.0;
pub const TEXT_PAD_LEFT_PX: f32 = 10.0;
pub const TOP_PADDING_PX: f32 = 6.0;
const SCROLLBAR_WIDTH_PX: f32 = 10.0;
const CARET_WIDTH_PX: f32 = 2.0;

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
    pub text_origin_x: Pixels,
    pub line_height: Pixels,
    pub total_lines: usize,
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
    scroll_y: Pixels,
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

        let font = EditorView::mono_font();

        let (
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
            is_focused,
            raw_lines,
        ) = {
            let view = self.editor.read(cx);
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
            let mut diag_lines: HashMap<usize, DiagnosticSeverity> = HashMap::new();
            for d in &view.diagnostics {
                let entry = diag_lines.entry(d.line).or_insert(d.severity);
                if d.severity == DiagnosticSeverity::Error {
                    *entry = DiagnosticSeverity::Error;
                }
            }
            let is_focused = view.focus_handle.is_focused(window);
            (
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
                is_focused,
                raw_lines,
            )
        };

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
        let effective_scroll_x = if word_wrap { px(0.0) } else { scroll_x };
        let digits_count = digits.max(3) as f32;
        let char_width = (f32::from(digits_width) / digits_count).max(4.0);
        let available_text_width =
            (f32::from(bounds.size.width) - f32::from(gutter_width) - TEXT_PAD_LEFT_PX - 12.0)
                .max(char_width * 4.0);
        let max_cols = (available_text_width / char_width).floor().max(4.0) as usize;
        let text_origin_x =
            bounds.origin.x + gutter_width + px(TEXT_PAD_LEFT_PX) - effective_scroll_x;

        let mut visible_lines = Vec::with_capacity(raw_lines.len());
        let mut gutter_lines = Vec::with_capacity(raw_lines.len());
        let max_y = bounds.origin.y + bounds.size.height + line_height;
        let first_line_idx = raw_lines.first().map(|(idx, _, _)| *idx).unwrap_or(0);
        let mut cur_y =
            bounds.origin.y + px(TOP_PADDING_PX) + line_height * (first_line_idx as f32) - scroll_y;

        for (line_idx, byte_range, text) in raw_lines {
            if cur_y > max_y {
                break;
            }

            let diag_sev = diag_lines.get(&line_idx).copied();
            let runs = build_line_runs(
                &text,
                &byte_range,
                language,
                marked_range.as_ref(),
                diag_sev,
                &font,
                hsla(theme.ime_underline),
            );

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

                visible_lines.push(VisibleLine {
                    line_index: line_idx,
                    byte_range: (byte_range.start + chunk.start)..(byte_range.start + chunk.end),
                    shaped,
                    origin_y: cur_y,
                });
                if chunk_idx == 0 {
                    gutter_lines.push((line_idx, shaped_num.clone(), cur_y));
                }
                cur_y += line_height;
            }
        }

        let layout = EditorLayout {
            bounds,
            gutter_width,
            text_origin_x,
            line_height,
            total_lines,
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
            scroll_y,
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
        self.editor.update(cx, |view, _| {
            view.last_layout = Some(layout_snapshot);
        });

        let theme = self.editor.read(cx).theme.clone();
        let layout = &prepaint.layout;
        let line_height = layout.line_height;
        let gutter_width = layout.gutter_width;

        window.paint_quad(fill(bounds, hsla(theme.editor_bg)));

        let text_area_bounds = Bounds::new(
            point(bounds.origin.x + gutter_width, bounds.origin.y),
            size(
                (bounds.size.width - gutter_width).max(px(0.0)),
                bounds.size.height,
            ),
        );

        window.with_content_mask(
            Some(ContentMask {
                bounds: text_area_bounds,
            }),
            |window| {
                // Current line highlight (covers all wrapped visual rows of the active logical line)
                for vline in &layout.visible_lines {
                    if vline.line_index == prepaint.primary_line {
                        let row_bounds = Bounds::new(
                            point(text_area_bounds.origin.x, vline.origin_y),
                            size(text_area_bounds.size.width, line_height),
                        );
                        window.paint_quad(fill(row_bounds, hsla(theme.current_line_bg)));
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
                for vline in &layout.visible_lines {
                    let _ = vline.shaped.paint(
                        point(layout.text_origin_x, vline.origin_y),
                        line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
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

        // Vertical scrollbar thumb
        let content_height = px(TOP_PADDING_PX * 2.0) + line_height * (layout.total_lines as f32);
        if content_height > bounds.size.height && bounds.size.height > px(0.0) {
            let ratio = f32::from(bounds.size.height) / f32::from(content_height);
            let thumb_height = (bounds.size.height * ratio).max(px(28.0));
            let max_scroll = f32::from(content_height - bounds.size.height).max(1.0);
            let scroll_frac = (f32::from(prepaint.scroll_y) / max_scroll).clamp(0.0, 1.0);
            let track_travel = f32::from(bounds.size.height - thumb_height).max(0.0);
            let thumb_y = bounds.origin.y + px(track_travel * scroll_frac);
            let thumb_bounds = Bounds::new(
                point(
                    bounds.origin.x + bounds.size.width - px(SCROLLBAR_WIDTH_PX),
                    thumb_y,
                ),
                size(px(SCROLLBAR_WIDTH_PX), thumb_height),
            );
            window.paint_quad(fill(thumb_bounds, hsla(theme.scrollbar_thumb)));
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

fn build_line_runs(
    text: &str,
    byte_range: &Range<usize>,
    language: Language,
    marked_range: Option<&Range<usize>>,
    diag_severity: Option<DiagnosticSeverity>,
    font: &gpui::Font,
    ime_underline_color: gpui::Hsla,
) -> Vec<TextRun> {
    if text.is_empty() {
        return Vec::new();
    }

    let spans = highlight_line(text, language);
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
        let color: gpui::Hsla = rgb(span.kind.dark_plus_rgb()).into();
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
    runs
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
}
