use std::ops::Range;
use std::panic::Location;

use gpui::{
    fill, point, px, size, App, Bounds, ContentMask, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId,
    LayoutId, Pixels, Point, ShapedLine, SharedString, Style, TextAlign, TextRun, UnderlineStyle,
    Window,
};

use crate::editor::EditorView;
use crate::theme::hsla;
use theme::Theme;

pub const FONT_SIZE_PX: f32 = 14.0;
pub const LINE_HEIGHT_PX: f32 = 21.0;
pub const GUTTER_PAD_LEFT_PX: f32 = 12.0;
pub const GUTTER_PAD_RIGHT_PX: f32 = 14.0;
pub const TEXT_PAD_LEFT_PX: f32 = 10.0;
pub const TOP_PADDING_PX: f32 = 6.0;
const SCROLLBAR_WIDTH_PX: f32 = 10.0;
const CARET_WIDTH_PX: f32 = 2.0;

/// One shaped visible line cached from the last frame for hit-testing and IME.
#[derive(Clone)]
pub struct VisibleLine {
    pub line_index: usize,
    pub byte_range: Range<usize>,
    pub shaped: ShapedLine,
    pub origin_y: Pixels,
}

/// Geometry captured during `prepaint` so mouse hit-testing and IME bounds
/// stay pixel-accurate with what was just painted.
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
    /// Converts a window-space `point` into a `(line_index, byte_offset)` in
    /// the document, clamped to the visible/document bounds.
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

    /// Computes a caret rectangle in window coordinates for `byte_offset`, if
    /// that offset lies on one of the currently visible lines.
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
    gutter_lines: Vec<(ShapedLine, Pixels)>,
    primary_line: usize,
    selections: Vec<Range<usize>>,
    carets: Vec<usize>,
    marked_range: Option<Range<usize>>,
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

        let line_height = px(LINE_HEIGHT_PX);
        let font_size = px(FONT_SIZE_PX);
        let font = EditorView::mono_font();

        let (
            total_lines,
            scroll_y,
            scroll_x,
            primary_line,
            selections,
            carets,
            marked_range,
            is_focused,
            raw_lines,
        ) = {
            let view = self.editor.read(cx);
            let total_lines = view.buffer.line_count();
            let scroll_y = view.clamped_scroll_y(bounds.size.height);
            let scroll_x = view.scroll_x.max(px(0.0));
            let first_line = ((f32::from(scroll_y) / LINE_HEIGHT_PX).floor().max(0.0) as usize)
                .min(total_lines.saturating_sub(1));
            let visible_count =
                ((f32::from(bounds.size.height) / LINE_HEIGHT_PX).ceil() as usize) + 2;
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
            let carets: Vec<usize> = view.selections.as_slice().iter().map(|s| s.head).collect();
            let marked_range = view.marked_range.clone();
            let is_focused = view.focus_handle.is_focused(window);
            (
                total_lines,
                scroll_y,
                scroll_x,
                primary_line,
                selections,
                carets,
                marked_range,
                is_focused,
                raw_lines,
            )
        };

        let theme = Theme::dark_plus();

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
        let text_origin_x = bounds.origin.x + gutter_width + px(TEXT_PAD_LEFT_PX) - scroll_x;

        let mut visible_lines = Vec::with_capacity(raw_lines.len());
        let mut gutter_lines = Vec::with_capacity(raw_lines.len());

        for (line_idx, byte_range, text) in raw_lines {
            let origin_y =
                bounds.origin.y + px(TOP_PADDING_PX) + line_height * (line_idx as f32) - scroll_y;

            // Build text runs (with underline on any IME marked range overlapping this line).
            let runs = build_line_runs(
                &text,
                &byte_range,
                marked_range.as_ref(),
                &font,
                hsla(theme.editor_fg),
                hsla(theme.ime_underline),
            );
            let shaped =
                window
                    .text_system()
                    .shape_line(SharedString::from(text), font_size, &runs, None);

            // Shape gutter line number.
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

            visible_lines.push(VisibleLine {
                line_index: line_idx,
                byte_range,
                shaped,
                origin_y,
            });
            gutter_lines.push((shaped_num, origin_y));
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
            carets,
            marked_range,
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

        // Save layout back to EditorView for mouse hit-testing and IME bounds queries.
        let layout_snapshot = prepaint.layout.clone();
        self.editor.update(cx, |view, _| {
            view.last_layout = Some(layout_snapshot);
        });

        let theme = Theme::dark_plus();
        let layout = &prepaint.layout;
        let line_height = layout.line_height;
        let gutter_width = layout.gutter_width;

        // 1. Background fill.
        window.paint_quad(fill(bounds, hsla(theme.editor_bg)));

        // Clip editor text area (everything right of the gutter).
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
                // 2. Current line highlight.
                for vline in &layout.visible_lines {
                    if vline.line_index == prepaint.primary_line {
                        let row_bounds = Bounds::new(
                            point(text_area_bounds.origin.x, vline.origin_y),
                            size(text_area_bounds.size.width, line_height),
                        );
                        window.paint_quad(fill(row_bounds, hsla(theme.current_line_bg)));
                        break;
                    }
                }

                // 3. Selection highlights.
                for sel in &prepaint.selections {
                    for vline in &layout.visible_lines {
                        let line_start = vline.byte_range.start;
                        let line_end = vline.byte_range.end;
                        if sel.end < line_start || sel.start > line_end {
                            continue;
                        }
                        let sel_start = sel.start.max(line_start) - line_start;
                        let sel_end = sel.end.min(line_end) - line_start;
                        let x0 = layout.text_origin_x + vline.shaped.x_for_index(sel_start);
                        let mut x1 = layout.text_origin_x + vline.shaped.x_for_index(sel_end);
                        // Show selection across the newline at end of line.
                        if sel.end > line_end {
                            x1 += px(8.0);
                        }
                        if x1 > x0 {
                            let rect =
                                Bounds::new(point(x0, vline.origin_y), size(x1 - x0, line_height));
                            window.paint_quad(fill(rect, hsla(theme.selection_bg)));
                        }
                    }
                }

                // 4. Visible lines text.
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

                // 5. Carets (when focused).
                if prepaint.is_focused {
                    for &caret_offset in &prepaint.carets {
                        if let Some(caret_bounds) = layout.caret_bounds_for_offset(caret_offset) {
                            window.paint_quad(fill(caret_bounds, hsla(theme.cursor)));
                        }
                    }
                }
            },
        );

        // 6. Gutter background, separator, and right-aligned line numbers.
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
                for (shaped_num, origin_y) in &prepaint.gutter_lines {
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

        // 7. Subtle vertical scrollbar thumb when content exceeds viewport height.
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

        let _ = &prepaint.marked_range;
    }
}

/// Splits a line into styled `TextRun`s, underlining any active IME marked
/// (preedit) range that overlaps `byte_range`.
fn build_line_runs(
    text: &str,
    byte_range: &Range<usize>,
    marked_range: Option<&Range<usize>>,
    font: &gpui::Font,
    color: gpui::Hsla,
    ime_underline_color: gpui::Hsla,
) -> Vec<TextRun> {
    if text.is_empty() {
        return Vec::new();
    }
    let Some(marked) = marked_range else {
        return vec![TextRun {
            len: text.len(),
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    };

    if marked.end <= byte_range.start || marked.start >= byte_range.end {
        return vec![TextRun {
            len: text.len(),
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    }

    let m_start = marked.start.max(byte_range.start) - byte_range.start;
    let m_end = marked.end.min(byte_range.end) - byte_range.start;
    let mut runs = Vec::with_capacity(3);
    if m_start > 0 {
        runs.push(TextRun {
            len: m_start,
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    if m_end > m_start {
        runs.push(TextRun {
            len: m_end - m_start,
            font: font.clone(),
            color,
            background_color: None,
            underline: Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(ime_underline_color),
                wavy: false,
            }),
            strikethrough: None,
        });
    }
    if m_end < text.len() {
        runs.push(TextRun {
            len: text.len() - m_end,
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    runs
}
