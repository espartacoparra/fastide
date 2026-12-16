//! Codicon glyph constants and a small render helper.
//!
//! The glyphs come from the bundled `assets/codicon.ttf` (the official VS Code
//! icon font), registered with GPUI at startup. Keeping the code points in one
//! place avoids scattering magic strings across the UI code.

// The codicon set is a complete glyph catalog; not every glyph is used yet.
#![allow(dead_code)]

use gpui::{div, px, Div, ParentElement, Styled};

pub const FILES: &str = "\u{eaf0}";
pub const SEARCH: &str = "\u{ea6d}";
pub const SOURCE_CONTROL: &str = "\u{ea68}";
pub const AGENTS: &str = "\u{ec20}";
pub const SETTINGS_GEAR: &str = "\u{eb51}";
pub const CHEVRON_RIGHT: &str = "\u{eab6}";
pub const CHEVRON_DOWN: &str = "\u{eab4}";
pub const CHEVRON_LEFT: &str = "\u{eab5}";
pub const CHEVRON_UP: &str = "\u{eab7}";
pub const SCREEN_FULL: &str = "\u{eb4c}";
pub const SCREEN_NORMAL: &str = "\u{eb4d}";
pub const GIT_BRANCH: &str = "\u{ea68}";
pub const CHECK: &str = "\u{eab2}";
pub const ERROR: &str = "\u{ea87}";
pub const SPARKLE: &str = "\u{ec10}";
pub const SYMBOL_COLOR: &str = "\u{eb5c}";
pub const LAYOUT: &str = "\u{ebeb}";
pub const CLOSE: &str = "\u{ea76}";
pub const ADD: &str = "\u{ea60}";
pub const REMOVE: &str = "\u{eb3b}";
pub const REFRESH: &str = "\u{eb37}";
pub const DISCARD: &str = "\u{eae2}";
pub const TERMINAL: &str = "\u{ea85}";
pub const NEW_FILE: &str = "\u{ea7f}";
pub const NEW_FOLDER: &str = "\u{ea80}";
pub const EDIT: &str = "\u{ea73}";
pub const TRASH: &str = "\u{ea81}";
pub const GO_TO_FILE: &str = "\u{ea94}";
pub const WARNING: &str = "\u{ea6c}";
pub const CLOUD_DOWNLOAD: &str = "\u{eac2}";
pub const CHROME_CLOSE: &str = "\u{eab8}";
pub const CHROME_MAXIMIZE: &str = "\u{eab9}";
pub const CHROME_MINIMIZE: &str = "\u{eaba}";
pub const CHROME_RESTORE: &str = "\u{eabb}";

/// Renders a codicon glyph as a `Div` so callers can keep chaining styles
/// (color, padding, hover) on the result.
pub fn icon(glyph: &'static str, size: f32) -> Div {
    div()
        .font_family("codicon")
        .text_size(px(size))
        .child(glyph)
}
