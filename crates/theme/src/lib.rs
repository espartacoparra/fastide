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
    /// Built-in VSCode Light+ theme.
    pub fn light_plus() -> Self {
        Self {
            name: "Light+ (default light)".to_string(),
            editor_bg: Rgb(0xffffff),
            editor_fg: Rgb(0x1e1e1e),
            gutter_bg: Rgb(0xf8f8f8),
            gutter_border: Rgb(0xe5e5e5),
            line_number: Rgb(0x6e7681),
            line_number_active: Rgb(0x0b216f),
            current_line_bg: Rgb(0xf2f4f8),
            selection_bg: Rgb(0xadd6ff),
            cursor: Rgb(0x000000),
            ime_underline: Rgb(0x1e1e1e),
            scrollbar_thumb: Rgb(0xc1c1c1),
            activity_bar_bg: Rgb(0x2c2c2c),
            activity_bar_fg: Rgb(0xffffff),
            activity_bar_inactive_fg: Rgb(0x9e9e9e),
            activity_bar_active_border: Rgb(0xffffff),
            sidebar_bg: Rgb(0xf3f3f3),
            sidebar_fg: Rgb(0x333333),
            sidebar_header_fg: Rgb(0x616161),
            panel_bg: Rgb(0xffffff),
            panel_border: Rgb(0xd4d4d4),
            tabs_bg: Rgb(0xf3f3f3),
            tab_active_bg: Rgb(0xffffff),
            tab_active_fg: Rgb(0x1e1e1e),
            tab_inactive_bg: Rgb(0xececec),
            tab_inactive_fg: Rgb(0x616161),
            tab_border: Rgb(0xd4d4d4),
            tab_active_top_border: Rgb(0x005fb8),
            status_bar_bg: Rgb(0x007acc),
            status_bar_fg: Rgb(0xffffff),
            status_bar_chord_bg: Rgb(0x68217a),
            palette_bg: Rgb(0xf3f3f3),
            palette_border: Rgb(0xc8c8c8),
            palette_input_bg: Rgb(0xffffff),
            palette_selected_bg: Rgb(0xd6ebff),
            muted_fg: Rgb(0x6e7681),
        }
    }

    /// Built-in High Contrast Dark theme.
    pub fn high_contrast() -> Self {
        Self {
            name: "High Contrast Dark".to_string(),
            editor_bg: Rgb(0x000000),
            editor_fg: Rgb(0xffffff),
            gutter_bg: Rgb(0x000000),
            gutter_border: Rgb(0x6fc3df),
            line_number: Rgb(0xaaaaaa),
            line_number_active: Rgb(0xffffff),
            current_line_bg: Rgb(0x1a1a1a),
            selection_bg: Rgb(0x264f78),
            cursor: Rgb(0xffffff),
            ime_underline: Rgb(0xffffff),
            scrollbar_thumb: Rgb(0x6fc3df),
            activity_bar_bg: Rgb(0x000000),
            activity_bar_fg: Rgb(0xffffff),
            activity_bar_inactive_fg: Rgb(0xaaaaaa),
            activity_bar_active_border: Rgb(0xf38518),
            sidebar_bg: Rgb(0x000000),
            sidebar_fg: Rgb(0xffffff),
            sidebar_header_fg: Rgb(0xf38518),
            panel_bg: Rgb(0x000000),
            panel_border: Rgb(0x6fc3df),
            tabs_bg: Rgb(0x000000),
            tab_active_bg: Rgb(0x000000),
            tab_active_fg: Rgb(0xffffff),
            tab_inactive_bg: Rgb(0x0a0a0a),
            tab_inactive_fg: Rgb(0xcccccc),
            tab_border: Rgb(0x6fc3df),
            tab_active_top_border: Rgb(0xf38518),
            status_bar_bg: Rgb(0x000000),
            status_bar_fg: Rgb(0xffffff),
            status_bar_chord_bg: Rgb(0x68217a),
            palette_bg: Rgb(0x000000),
            palette_border: Rgb(0x6fc3df),
            palette_input_bg: Rgb(0x111111),
            palette_selected_bg: Rgb(0x003366),
            muted_fg: Rgb(0xcccccc),
        }
    }

    /// Built-in Dracula theme.
    pub fn dracula() -> Self {
        Self {
            name: "Dracula".to_string(),
            editor_bg: Rgb(0x282a36),
            editor_fg: Rgb(0xf8f8f2),
            gutter_bg: Rgb(0x282a36),
            gutter_border: Rgb(0x343746),
            line_number: Rgb(0x6272a4),
            line_number_active: Rgb(0xf8f8f2),
            current_line_bg: Rgb(0x343746),
            selection_bg: Rgb(0x44475a),
            cursor: Rgb(0xf8f8f2),
            ime_underline: Rgb(0xbd93f9),
            scrollbar_thumb: Rgb(0x44475a),
            activity_bar_bg: Rgb(0x21222c),
            activity_bar_fg: Rgb(0xf8f8f2),
            activity_bar_inactive_fg: Rgb(0x6272a4),
            activity_bar_active_border: Rgb(0xff79c6),
            sidebar_bg: Rgb(0x21222c),
            sidebar_fg: Rgb(0xf8f8f2),
            sidebar_header_fg: Rgb(0xbd93f9),
            panel_bg: Rgb(0x282a36),
            panel_border: Rgb(0x191a21),
            tabs_bg: Rgb(0x21222c),
            tab_active_bg: Rgb(0x282a36),
            tab_active_fg: Rgb(0xf8f8f2),
            tab_inactive_bg: Rgb(0x21222c),
            tab_inactive_fg: Rgb(0x6272a4),
            tab_border: Rgb(0x191a21),
            tab_active_top_border: Rgb(0xff79c6),
            status_bar_bg: Rgb(0x191a21),
            status_bar_fg: Rgb(0xf8f8f2),
            status_bar_chord_bg: Rgb(0xbd93f9),
            palette_bg: Rgb(0x21222c),
            palette_border: Rgb(0x44475a),
            palette_input_bg: Rgb(0x282a36),
            palette_selected_bg: Rgb(0x44475a),
            muted_fg: Rgb(0x6272a4),
        }
    }

    /// Built-in One Dark Pro theme.
    pub fn one_dark_pro() -> Self {
        Self {
            name: "One Dark Pro".to_string(),
            editor_bg: Rgb(0x282c34),
            editor_fg: Rgb(0xabb2bf),
            gutter_bg: Rgb(0x282c34),
            gutter_border: Rgb(0x323842),
            line_number: Rgb(0x495162),
            line_number_active: Rgb(0xabb2bf),
            current_line_bg: Rgb(0x2c313c),
            selection_bg: Rgb(0x3e4451),
            cursor: Rgb(0x528bff),
            ime_underline: Rgb(0x61afef),
            scrollbar_thumb: Rgb(0x4e5666),
            activity_bar_bg: Rgb(0x21252b),
            activity_bar_fg: Rgb(0xd7dae0),
            activity_bar_inactive_fg: Rgb(0x5c6370),
            activity_bar_active_border: Rgb(0x61afef),
            sidebar_bg: Rgb(0x21252b),
            sidebar_fg: Rgb(0xabb2bf),
            sidebar_header_fg: Rgb(0x9da5b4),
            panel_bg: Rgb(0x282c34),
            panel_border: Rgb(0x181a1f),
            tabs_bg: Rgb(0x21252b),
            tab_active_bg: Rgb(0x282c34),
            tab_active_fg: Rgb(0xd7dae0),
            tab_inactive_bg: Rgb(0x21252b),
            tab_inactive_fg: Rgb(0x7f848e),
            tab_border: Rgb(0x181a1f),
            tab_active_top_border: Rgb(0x528bff),
            status_bar_bg: Rgb(0x21252b),
            status_bar_fg: Rgb(0x9da5b4),
            status_bar_chord_bg: Rgb(0xc678dd),
            palette_bg: Rgb(0x21252b),
            palette_border: Rgb(0x3e4451),
            palette_input_bg: Rgb(0x1d1f23),
            palette_selected_bg: Rgb(0x323842),
            muted_fg: Rgb(0x5c6370),
        }
    }

    /// Built-in Tokyo Night theme.
    pub fn tokyo_night() -> Self {
        Self {
            name: "Tokyo Night".to_string(),
            editor_bg: Rgb(0x1a1b26),
            editor_fg: Rgb(0xc0caf5),
            gutter_bg: Rgb(0x1a1b26),
            gutter_border: Rgb(0x24283b),
            line_number: Rgb(0x565f89),
            line_number_active: Rgb(0x7aa2f7),
            current_line_bg: Rgb(0x24283b),
            selection_bg: Rgb(0x33467c),
            cursor: Rgb(0xc0caf5),
            ime_underline: Rgb(0x7aa2f7),
            scrollbar_thumb: Rgb(0x3b4261),
            activity_bar_bg: Rgb(0x16161e),
            activity_bar_fg: Rgb(0xc0caf5),
            activity_bar_inactive_fg: Rgb(0x565f89),
            activity_bar_active_border: Rgb(0x7aa2f7),
            sidebar_bg: Rgb(0x16161e),
            sidebar_fg: Rgb(0xa9b1d6),
            sidebar_header_fg: Rgb(0x7aa2f7),
            panel_bg: Rgb(0x1a1b26),
            panel_border: Rgb(0x101014),
            tabs_bg: Rgb(0x16161e),
            tab_active_bg: Rgb(0x1a1b26),
            tab_active_fg: Rgb(0xc0caf5),
            tab_inactive_bg: Rgb(0x16161e),
            tab_inactive_fg: Rgb(0x565f89),
            tab_border: Rgb(0x101014),
            tab_active_top_border: Rgb(0x7aa2f7),
            status_bar_bg: Rgb(0x16161e),
            status_bar_fg: Rgb(0xa9b1d6),
            status_bar_chord_bg: Rgb(0xbb9af7),
            palette_bg: Rgb(0x16161e),
            palette_border: Rgb(0x292e42),
            palette_input_bg: Rgb(0x1a1b26),
            palette_selected_bg: Rgb(0x283457),
            muted_fg: Rgb(0x565f89),
        }
    }

    /// Built-in Catppuccin Mocha theme.
    pub fn catppuccin_mocha() -> Self {
        Self {
            name: "Catppuccin Mocha".to_string(),
            editor_bg: Rgb(0x1e1e2e),
            editor_fg: Rgb(0xcdd6f4),
            gutter_bg: Rgb(0x1e1e2e),
            gutter_border: Rgb(0x313244),
            line_number: Rgb(0x6c7086),
            line_number_active: Rgb(0xcba6f7),
            current_line_bg: Rgb(0x262637),
            selection_bg: Rgb(0x45475a),
            cursor: Rgb(0xf5e0dc),
            ime_underline: Rgb(0xcba6f7),
            scrollbar_thumb: Rgb(0x45475a),
            activity_bar_bg: Rgb(0x11111b),
            activity_bar_fg: Rgb(0xcdd6f4),
            activity_bar_inactive_fg: Rgb(0x6c7086),
            activity_bar_active_border: Rgb(0xcba6f7),
            sidebar_bg: Rgb(0x181825),
            sidebar_fg: Rgb(0xcdd6f4),
            sidebar_header_fg: Rgb(0xcba6f7),
            panel_bg: Rgb(0x1e1e2e),
            panel_border: Rgb(0x11111b),
            tabs_bg: Rgb(0x181825),
            tab_active_bg: Rgb(0x1e1e2e),
            tab_active_fg: Rgb(0xcdd6f4),
            tab_inactive_bg: Rgb(0x181825),
            tab_inactive_fg: Rgb(0x6c7086),
            tab_border: Rgb(0x11111b),
            tab_active_top_border: Rgb(0xcba6f7),
            status_bar_bg: Rgb(0x11111b),
            status_bar_fg: Rgb(0xcdd6f4),
            status_bar_chord_bg: Rgb(0xf38ba8),
            palette_bg: Rgb(0x181825),
            palette_border: Rgb(0x313244),
            palette_input_bg: Rgb(0x1e1e2e),
            palette_selected_bg: Rgb(0x313244),
            muted_fg: Rgb(0x6c7086),
        }
    }

    /// Built-in Gruvbox Dark theme.
    pub fn gruvbox_dark() -> Self {
        Self {
            name: "Gruvbox Dark".to_string(),
            editor_bg: Rgb(0x282828),
            editor_fg: Rgb(0xebdbb2),
            gutter_bg: Rgb(0x282828),
            gutter_border: Rgb(0x3c3836),
            line_number: Rgb(0x7c6f64),
            line_number_active: Rgb(0xfabd2f),
            current_line_bg: Rgb(0x32302f),
            selection_bg: Rgb(0x504945),
            cursor: Rgb(0xebdbb2),
            ime_underline: Rgb(0xfabd2f),
            scrollbar_thumb: Rgb(0x504945),
            activity_bar_bg: Rgb(0x1d2021),
            activity_bar_fg: Rgb(0xebdbb2),
            activity_bar_inactive_fg: Rgb(0x7c6f64),
            activity_bar_active_border: Rgb(0xfabd2f),
            sidebar_bg: Rgb(0x1d2021),
            sidebar_fg: Rgb(0xd5c4a1),
            sidebar_header_fg: Rgb(0xfabd2f),
            panel_bg: Rgb(0x282828),
            panel_border: Rgb(0x3c3836),
            tabs_bg: Rgb(0x1d2021),
            tab_active_bg: Rgb(0x282828),
            tab_active_fg: Rgb(0xebdbb2),
            tab_inactive_bg: Rgb(0x1d2021),
            tab_inactive_fg: Rgb(0x928374),
            tab_border: Rgb(0x3c3836),
            tab_active_top_border: Rgb(0xfabd2f),
            status_bar_bg: Rgb(0x1d2021),
            status_bar_fg: Rgb(0xebdbb2),
            status_bar_chord_bg: Rgb(0xd3869b),
            palette_bg: Rgb(0x1d2021),
            palette_border: Rgb(0x504945),
            palette_input_bg: Rgb(0x282828),
            palette_selected_bg: Rgb(0x3c3836),
            muted_fg: Rgb(0x928374),
        }
    }

    /// Built-in Nord theme.
    pub fn nord() -> Self {
        Self {
            name: "Nord".to_string(),
            editor_bg: Rgb(0x2e3440),
            editor_fg: Rgb(0xd8dee9),
            gutter_bg: Rgb(0x2e3440),
            gutter_border: Rgb(0x3b4252),
            line_number: Rgb(0x616e88),
            line_number_active: Rgb(0x88c0d0),
            current_line_bg: Rgb(0x3b4252),
            selection_bg: Rgb(0x434c5e),
            cursor: Rgb(0xd8dee9),
            ime_underline: Rgb(0x88c0d0),
            scrollbar_thumb: Rgb(0x4c566a),
            activity_bar_bg: Rgb(0x242933),
            activity_bar_fg: Rgb(0xd8dee9),
            activity_bar_inactive_fg: Rgb(0x616e88),
            activity_bar_active_border: Rgb(0x88c0d0),
            sidebar_bg: Rgb(0x242933),
            sidebar_fg: Rgb(0xd8dee9),
            sidebar_header_fg: Rgb(0x88c0d0),
            panel_bg: Rgb(0x2e3440),
            panel_border: Rgb(0x3b4252),
            tabs_bg: Rgb(0x242933),
            tab_active_bg: Rgb(0x2e3440),
            tab_active_fg: Rgb(0xeceff4),
            tab_inactive_bg: Rgb(0x242933),
            tab_inactive_fg: Rgb(0x616e88),
            tab_border: Rgb(0x3b4252),
            tab_active_top_border: Rgb(0x88c0d0),
            status_bar_bg: Rgb(0x242933),
            status_bar_fg: Rgb(0xd8dee9),
            status_bar_chord_bg: Rgb(0xb48ead),
            palette_bg: Rgb(0x242933),
            palette_border: Rgb(0x434c5e),
            palette_input_bg: Rgb(0x2e3440),
            palette_selected_bg: Rgb(0x434c5e),
            muted_fg: Rgb(0x616e88),
        }
    }

    /// Built-in Solarized Dark theme.
    pub fn solarized_dark() -> Self {
        Self {
            name: "Solarized Dark".to_string(),
            editor_bg: Rgb(0x002b36),
            editor_fg: Rgb(0x839496),
            gutter_bg: Rgb(0x002b36),
            gutter_border: Rgb(0x073642),
            line_number: Rgb(0x586e75),
            line_number_active: Rgb(0x93a1a1),
            current_line_bg: Rgb(0x073642),
            selection_bg: Rgb(0x0d4f60),
            cursor: Rgb(0xd30102),
            ime_underline: Rgb(0x268bd2),
            scrollbar_thumb: Rgb(0x094352),
            activity_bar_bg: Rgb(0x00212b),
            activity_bar_fg: Rgb(0x93a1a1),
            activity_bar_inactive_fg: Rgb(0x586e75),
            activity_bar_active_border: Rgb(0x268bd2),
            sidebar_bg: Rgb(0x00212b),
            sidebar_fg: Rgb(0x839496),
            sidebar_header_fg: Rgb(0x2aa198),
            panel_bg: Rgb(0x002b36),
            panel_border: Rgb(0x073642),
            tabs_bg: Rgb(0x00212b),
            tab_active_bg: Rgb(0x002b36),
            tab_active_fg: Rgb(0xeee8d5),
            tab_inactive_bg: Rgb(0x00212b),
            tab_inactive_fg: Rgb(0x586e75),
            tab_border: Rgb(0x073642),
            tab_active_top_border: Rgb(0x268bd2),
            status_bar_bg: Rgb(0x00212b),
            status_bar_fg: Rgb(0x93a1a1),
            status_bar_chord_bg: Rgb(0x6c71c4),
            palette_bg: Rgb(0x00212b),
            palette_border: Rgb(0x073642),
            palette_input_bg: Rgb(0x002b36),
            palette_selected_bg: Rgb(0x073642),
            muted_fg: Rgb(0x586e75),
        }
    }

    /// Built-in Monokai Pro theme.
    pub fn monokai_pro() -> Self {
        Self {
            name: "Monokai Pro".to_string(),
            editor_bg: Rgb(0x2d2a2e),
            editor_fg: Rgb(0xfcfcfa),
            gutter_bg: Rgb(0x2d2a2e),
            gutter_border: Rgb(0x403e41),
            line_number: Rgb(0x727072),
            line_number_active: Rgb(0xffd866),
            current_line_bg: Rgb(0x383539),
            selection_bg: Rgb(0x524f54),
            cursor: Rgb(0xfcfcfa),
            ime_underline: Rgb(0xffd866),
            scrollbar_thumb: Rgb(0x5b595c),
            activity_bar_bg: Rgb(0x221f22),
            activity_bar_fg: Rgb(0xfcfcfa),
            activity_bar_inactive_fg: Rgb(0x727072),
            activity_bar_active_border: Rgb(0xffd866),
            sidebar_bg: Rgb(0x221f22),
            sidebar_fg: Rgb(0xc1c0c0),
            sidebar_header_fg: Rgb(0xffd866),
            panel_bg: Rgb(0x2d2a2e),
            panel_border: Rgb(0x19181a),
            tabs_bg: Rgb(0x221f22),
            tab_active_bg: Rgb(0x2d2a2e),
            tab_active_fg: Rgb(0xffd866),
            tab_inactive_bg: Rgb(0x221f22),
            tab_inactive_fg: Rgb(0x727072),
            tab_border: Rgb(0x19181a),
            tab_active_top_border: Rgb(0xffd866),
            status_bar_bg: Rgb(0x221f22),
            status_bar_fg: Rgb(0xc1c0c0),
            status_bar_chord_bg: Rgb(0xab9df2),
            palette_bg: Rgb(0x221f22),
            palette_border: Rgb(0x403e41),
            palette_input_bg: Rgb(0x2d2a2e),
            palette_selected_bg: Rgb(0x403e41),
            muted_fg: Rgb(0x727072),
        }
    }

    /// Built-in GitHub Dark theme.
    pub fn github_dark() -> Self {
        Self {
            name: "GitHub Dark".to_string(),
            editor_bg: Rgb(0x0d1117),
            editor_fg: Rgb(0xc9d1d9),
            gutter_bg: Rgb(0x0d1117),
            gutter_border: Rgb(0x21262d),
            line_number: Rgb(0x6e7681),
            line_number_active: Rgb(0xc9d1d9),
            current_line_bg: Rgb(0x161b22),
            selection_bg: Rgb(0x1f6feb),
            cursor: Rgb(0x58a6ff),
            ime_underline: Rgb(0x58a6ff),
            scrollbar_thumb: Rgb(0x30363d),
            activity_bar_bg: Rgb(0x010409),
            activity_bar_fg: Rgb(0xc9d1d9),
            activity_bar_inactive_fg: Rgb(0x6e7681),
            activity_bar_active_border: Rgb(0xf78166),
            sidebar_bg: Rgb(0x010409),
            sidebar_fg: Rgb(0xc9d1d9),
            sidebar_header_fg: Rgb(0x8b949e),
            panel_bg: Rgb(0x0d1117),
            panel_border: Rgb(0x30363d),
            tabs_bg: Rgb(0x010409),
            tab_active_bg: Rgb(0x0d1117),
            tab_active_fg: Rgb(0xf0f6fc),
            tab_inactive_bg: Rgb(0x010409),
            tab_inactive_fg: Rgb(0x8b949e),
            tab_border: Rgb(0x30363d),
            tab_active_top_border: Rgb(0xf78166),
            status_bar_bg: Rgb(0x010409),
            status_bar_fg: Rgb(0x8b949e),
            status_bar_chord_bg: Rgb(0x8957e5),
            palette_bg: Rgb(0x161b22),
            palette_border: Rgb(0x30363d),
            palette_input_bg: Rgb(0x0d1117),
            palette_selected_bg: Rgb(0x21262d),
            muted_fg: Rgb(0x8b949e),
        }
    }

    pub fn all_builtin() -> Vec<Self> {
        vec![
            Self::dark_plus(),
            Self::light_plus(),
            Self::high_contrast(),
            Self::dracula(),
            Self::one_dark_pro(),
            Self::tokyo_night(),
            Self::catppuccin_mocha(),
            Self::gruvbox_dark(),
            Self::nord(),
            Self::solarized_dark(),
            Self::monokai_pro(),
            Self::github_dark(),
        ]
    }

    pub fn find_by_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "dark" | "dark+" | "dark+ (default dark)" => Some(Self::dark_plus()),
            "light" | "light+" | "light+ (default light)" => Some(Self::light_plus()),
            "hc" | "high contrast" | "high contrast dark" => Some(Self::high_contrast()),
            "dracula" => Some(Self::dracula()),
            "one dark" | "one dark pro" => Some(Self::one_dark_pro()),
            "tokyo night" | "tokyonight" => Some(Self::tokyo_night()),
            "catppuccin" | "catppuccin mocha" => Some(Self::catppuccin_mocha()),
            "gruvbox" | "gruvbox dark" => Some(Self::gruvbox_dark()),
            "nord" => Some(Self::nord()),
            "solarized" | "solarized dark" => Some(Self::solarized_dark()),
            "monokai" | "monokai pro" => Some(Self::monokai_pro()),
            "github" | "github dark" => Some(Self::github_dark()),
            _ => None,
        }
    }

    pub fn by_name(name: &str) -> Self {
        Self::find_by_name(name).unwrap_or_else(Self::dark_plus)
    }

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
