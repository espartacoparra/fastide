//! Pure VSCode-compatible theme model (Dark+ default) with zero UI framework
//! dependencies.

use std::collections::HashMap;

use serde::Deserialize;

/// 0xRRGGBB color value resolved from a VSCode theme token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u32);

impl Rgb {
    pub fn parse_hex(s: &str) -> Option<Self> {
        let hex = s.trim().strip_prefix('#')?;
        match hex.len() {
            6 => u32::from_str_radix(hex, 16).ok().map(Self),
            8 => u32::from_str_radix(&hex[..6], 16).ok().map(Self),
            3 => {
                let r = u32::from_str_radix(&hex[0..1], 16).ok()?;
                let g = u32::from_str_radix(&hex[1..2], 16).ok()?;
                let b = u32::from_str_radix(&hex[2..3], 16).ok()?;
                Some(Self(((r * 17) << 16) | ((g * 17) << 8) | (b * 17)))
            }
            _ => None,
        }
    }
}

/// Resolved workbench + editor colors matching VSCode Dark+.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub name: String,
    // Editor
    pub editor_bg: Rgb,
    pub editor_fg: Rgb,
    pub gutter_bg: Rgb,
    pub gutter_border: Rgb,
    pub line_number: Rgb,
    pub line_number_active: Rgb,
    pub current_line_bg: Rgb,
    pub selection_bg: Rgb,
    pub cursor: Rgb,
    pub ime_underline: Rgb,
    pub scrollbar_thumb: Rgb,
    // Workbench chrome
    pub activity_bar_bg: Rgb,
    pub activity_bar_fg: Rgb,
    pub activity_bar_inactive_fg: Rgb,
    pub activity_bar_active_border: Rgb,
    pub sidebar_bg: Rgb,
    pub sidebar_fg: Rgb,
    pub sidebar_header_fg: Rgb,
    pub panel_bg: Rgb,
    pub panel_border: Rgb,
    pub tabs_bg: Rgb,
    pub tab_active_bg: Rgb,
    pub tab_active_fg: Rgb,
    pub tab_inactive_bg: Rgb,
    pub tab_inactive_fg: Rgb,
    pub tab_border: Rgb,
    pub tab_active_top_border: Rgb,
    pub status_bar_bg: Rgb,
    pub status_bar_fg: Rgb,
    pub status_bar_chord_bg: Rgb,
    pub palette_bg: Rgb,
    pub palette_border: Rgb,
    pub palette_input_bg: Rgb,
    pub palette_selected_bg: Rgb,
    pub muted_fg: Rgb,
}

impl Theme {
    /// Built-in VSCode Dark+ theme.
    pub fn dark_plus() -> Self {
        Self {
            name: "Dark+ (default dark)".to_string(),
            editor_bg: Rgb(0x1e1e1e),
            editor_fg: Rgb(0xd4d4d4),
            gutter_bg: Rgb(0x1e1e1e),
            gutter_border: Rgb(0x2b2b2b),
            line_number: Rgb(0x858585),
            line_number_active: Rgb(0xc6c6c6),
            current_line_bg: Rgb(0x2a2d2e),
            selection_bg: Rgb(0x264f78),
            cursor: Rgb(0xaeafad),
            ime_underline: Rgb(0xd4d4d4),
            scrollbar_thumb: Rgb(0x424242),
            activity_bar_bg: Rgb(0x333333),
            activity_bar_fg: Rgb(0xffffff),
            activity_bar_inactive_fg: Rgb(0x858585),
            activity_bar_active_border: Rgb(0x007acc),
            sidebar_bg: Rgb(0x252526),
            sidebar_fg: Rgb(0xcccccc),
            sidebar_header_fg: Rgb(0xbbbbbb),
            panel_bg: Rgb(0x1e1e1e),
            panel_border: Rgb(0x3c3c3c),
            tabs_bg: Rgb(0x252526),
            tab_active_bg: Rgb(0x1e1e1e),
            tab_active_fg: Rgb(0xffffff),
            tab_inactive_bg: Rgb(0x2d2d2d),
            tab_inactive_fg: Rgb(0x969696),
            tab_border: Rgb(0x252526),
            tab_active_top_border: Rgb(0x007acc),
            status_bar_bg: Rgb(0x007acc),
            status_bar_fg: Rgb(0xffffff),
            status_bar_chord_bg: Rgb(0x68217a),
            palette_bg: Rgb(0x252526),
            palette_border: Rgb(0x454545),
            palette_input_bg: Rgb(0x3c3c3c),
            palette_selected_bg: Rgb(0x04395e),
            muted_fg: Rgb(0x858585),
        }
    }

    /// Loads a VSCode color theme JSON, falling back to Dark+ for unspecified
    /// keys.
    pub fn from_vscode_json(json_str: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct RawTheme {
            #[serde(default)]
            name: Option<String>,
            #[serde(default)]
            colors: HashMap<String, String>,
        }

        let raw: RawTheme =
            serde_json::from_str(json_str).map_err(|e| format!("invalid theme json: {e}"))?;
        let mut theme = Self::dark_plus();
        if let Some(name) = raw.name {
            theme.name = name;
        }
        let pick = |key: &str| raw.colors.get(key).and_then(|s| Rgb::parse_hex(s));

        if let Some(c) = pick("editor.background") {
            theme.editor_bg = c;
            theme.gutter_bg = c;
        }
        if let Some(c) = pick("editor.foreground") {
            theme.editor_fg = c;
        }
        if let Some(c) = pick("editorLineNumber.foreground") {
            theme.line_number = c;
        }
        if let Some(c) = pick("editorLineNumber.activeForeground") {
            theme.line_number_active = c;
        }
        if let Some(c) = pick("editor.selectionBackground") {
            theme.selection_bg = c;
        }
        if let Some(c) = pick("editorCursor.foreground") {
            theme.cursor = c;
        }
        if let Some(c) = pick("activityBar.background") {
            theme.activity_bar_bg = c;
        }
        if let Some(c) = pick("sideBar.background") {
            theme.sidebar_bg = c;
        }
        if let Some(c) = pick("sideBar.foreground") {
            theme.sidebar_fg = c;
        }
        if let Some(c) = pick("statusBar.background") {
            theme.status_bar_bg = c;
        }
        if let Some(c) = pick("statusBar.foreground") {
            theme.status_bar_fg = c;
        }
        Ok(theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_overrides_vscode_theme_tokens() {
        assert_eq!(Rgb::parse_hex("#1e1e1e"), Some(Rgb(0x1e1e1e)));
        assert_eq!(Rgb::parse_hex("#fff"), Some(Rgb(0xffffff)));
        assert_eq!(Rgb::parse_hex("#264f78aa"), Some(Rgb(0x264f78)));

        let theme = Theme::from_vscode_json(
            r##"{
                "name": "Custom Dark",
                "colors": {
                    "editor.background": "#101214",
                    "statusBar.background": "#ff0055"
                }
            }"##,
        )
        .unwrap();
        assert_eq!(theme.name, "Custom Dark");
        assert_eq!(theme.editor_bg, Rgb(0x101214));
        assert_eq!(theme.status_bar_bg, Rgb(0xff0055));
        assert_eq!(theme.editor_fg, Theme::dark_plus().editor_fg);
    }
}
