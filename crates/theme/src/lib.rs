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
        if !hex.is_ascii() {
            return None;
        }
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

    fn channels(self) -> (f32, f32, f32) {
        (
            ((self.0 >> 16) & 0xff) as f32,
            ((self.0 >> 8) & 0xff) as f32,
            (self.0 & 0xff) as f32,
        )
    }

    /// WCAG 2.x relative luminance in `0.0..=1.0`.
    pub fn relative_luminance(self) -> f32 {
        fn linear(c: f32) -> f32 {
            let s = c / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        let (r, g, b) = self.channels();
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }

    /// WCAG 2.x contrast ratio between two colors, in `1.0..=21.0`.
    pub fn contrast_ratio(self, other: Rgb) -> f32 {
        let a = self.relative_luminance();
        let b = other.relative_luminance();
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Linear per-channel mix: `t = 0.0` yields `self`, `t = 1.0` yields `other`.
    /// `t` is clamped to `0.0..=1.0`.
    pub fn blend(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let (ar, ag, ab) = self.channels();
        let (br, bg, bb) = other.channels();
        let mix = |a: f32, b: f32| (a + (b - a) * t).round() as u32;
        Rgb((mix(ar, br) << 16) | (mix(ag, bg) << 8) | mix(ab, bb))
    }
}

/// Relative luminance above which a background is treated as light; this is
/// the crossover point where black and white text have equal contrast.
const LIGHT_LUMINANCE_THRESHOLD: f32 = 0.179;

/// Pushes `color` toward black (on light `bg`) or white (on dark `bg`) until it
/// reaches `min` contrast against `bg`. Always terminates at the pole, which
/// meets AA for any background.
fn ensure_contrast(color: Rgb, bg: Rgb, min: f32) -> Rgb {
    if color.contrast_ratio(bg) >= min {
        return color;
    }
    let target = if bg.relative_luminance() > LIGHT_LUMINANCE_THRESHOLD {
        Rgb(0x000000)
    } else {
        Rgb(0xffffff)
    };
    for step in 1..=20 {
        let candidate = color.blend(target, step as f32 * 0.05);
        if candidate.contrast_ratio(bg) >= min {
            return candidate;
        }
    }
    target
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

    #[allow(clippy::too_many_arguments)]
    fn from_palette(
        name: &str,
        editor_bg: u32,
        editor_fg: u32,
        sidebar_bg: u32,
        activity_bg: u32,
        current_line_bg: u32,
        selection_bg: u32,
        border: u32,
        muted: u32,
        accent: u32,
        accent2: u32,
        status_bg: u32,
        status_fg: u32,
    ) -> Self {
        Self {
            name: name.to_string(),
            editor_bg: Rgb(editor_bg),
            editor_fg: Rgb(editor_fg),
            gutter_bg: Rgb(editor_bg),
            gutter_border: Rgb(border),
            line_number: Rgb(muted),
            line_number_active: Rgb(editor_fg),
            current_line_bg: Rgb(current_line_bg),
            selection_bg: Rgb(selection_bg),
            cursor: Rgb(accent),
            ime_underline: Rgb(accent),
            scrollbar_thumb: Rgb(border),
            activity_bar_bg: Rgb(activity_bg),
            activity_bar_fg: Rgb(editor_fg),
            activity_bar_inactive_fg: Rgb(muted),
            activity_bar_active_border: Rgb(accent),
            sidebar_bg: Rgb(sidebar_bg),
            sidebar_fg: Rgb(editor_fg),
            sidebar_header_fg: Rgb(muted),
            panel_bg: Rgb(editor_bg),
            panel_border: Rgb(border),
            tabs_bg: Rgb(sidebar_bg),
            tab_active_bg: Rgb(editor_bg),
            tab_active_fg: Rgb(editor_fg),
            tab_inactive_bg: Rgb(sidebar_bg),
            tab_inactive_fg: Rgb(muted),
            tab_border: Rgb(border),
            tab_active_top_border: Rgb(accent),
            status_bar_bg: Rgb(status_bg),
            status_bar_fg: Rgb(status_fg),
            status_bar_chord_bg: Rgb(accent2),
            palette_bg: Rgb(sidebar_bg),
            palette_border: Rgb(border),
            palette_input_bg: Rgb(editor_bg),
            palette_selected_bg: Rgb(selection_bg),
            muted_fg: Rgb(muted),
        }
    }

    pub fn synthwave_84() -> Self {
        Self::from_palette(
            "Synthwave '84",
            0x262335,
            0xffffff,
            0x241b2f,
            0x171520,
            0x34294f,
            0x463465,
            0x495495,
            0x848bbd,
            0xff7edb,
            0x36f9f6,
            0x241b2f,
            0xfede5d,
        )
    }

    pub fn cyberpunk_neon() -> Self {
        Self::from_palette(
            "Cyberpunk Neon",
            0x0b0c15,
            0xe0f2fe,
            0x07080f,
            0x05060b,
            0x16192c,
            0x2b1d42,
            0x2f2854,
            0x7c82a8,
            0xfcee09,
            0xff2a6d,
            0x120d26,
            0x05d9e8,
        )
    }

    pub fn rose_pine() -> Self {
        Self::from_palette(
            "Rose Pine",
            0x191724,
            0xe0def4,
            0x1f1d2e,
            0x191724,
            0x26233a,
            0x403d52,
            0x26233a,
            0x908caa,
            0xebbcba,
            0xc4a7e7,
            0x1f1d2e,
            0xe0def4,
        )
    }

    pub fn rose_pine_dawn() -> Self {
        Self::from_palette(
            "Rose Pine Dawn",
            0xfaf4ed,
            0x575279,
            0xfffaf3,
            0xf2e9e1,
            0xf2e9e1,
            0xdfdad9,
            0xdfdad9,
            0x797593,
            0xd7827e,
            0x907aa9,
            0xf2e9e1,
            0x575279,
        )
    }

    pub fn kanagawa() -> Self {
        Self::from_palette(
            "Kanagawa", 0x1f1f28, 0xdcd7ba, 0x16161d, 0x16161d, 0x2a2a37, 0x2d4f67, 0x363646,
            0x727169, 0x7e9cd8, 0x957fb8, 0x16161d, 0xdca561,
        )
    }

    pub fn everforest_dark() -> Self {
        Self::from_palette(
            "Everforest Dark",
            0x2d353b,
            0xd3c6aa,
            0x272e33,
            0x232a2e,
            0x343f44,
            0x425047,
            0x475258,
            0x859289,
            0xa7c080,
            0xd699b6,
            0x232a2e,
            0xa7c080,
        )
    }

    pub fn everforest_light() -> Self {
        Self::from_palette(
            "Everforest Light",
            0xfdf6e3,
            0x5c6a72,
            0xf4f0d9,
            0xefebd4,
            0xefebd4,
            0xe0dcc7,
            0xd8d3ba,
            0x939f91,
            0x8da101,
            0x35a77c,
            0xefebd4,
            0x5c6a72,
        )
    }

    pub fn ayu_dark() -> Self {
        Self::from_palette(
            "Ayu Dark", 0x0b0e14, 0xbfbdb6, 0x0d1017, 0x0a0d12, 0x131721, 0x273747, 0x1c212b,
            0x636a72, 0xe6b450, 0x59c2ff, 0x0a0d12, 0xe6b450,
        )
    }

    pub fn ayu_mirage() -> Self {
        Self::from_palette(
            "Ayu Mirage",
            0x1f2430,
            0xcbccc6,
            0x1c212b,
            0x171b24,
            0x242936,
            0x33415e,
            0x2c3342,
            0x707a8c,
            0xffcc66,
            0x5ccfe6,
            0x171b24,
            0xffcc66,
        )
    }

    pub fn ayu_light() -> Self {
        Self::from_palette(
            "Ayu Light",
            0xfafafa,
            0x5c6166,
            0xf3f4f5,
            0xededee,
            0xf0f1f2,
            0xd1e4f4,
            0xd8dce0,
            0x8a9199,
            0xf2ae49,
            0x399ee6,
            0xf3f4f5,
            0x5c6166,
        )
    }

    pub fn night_owl() -> Self {
        Self::from_palette(
            "Night Owl",
            0x011627,
            0xd6deeb,
            0x01111d,
            0x010e1a,
            0x0b2942,
            0x1d3b53,
            0x122d42,
            0x637777,
            0x7fdbca,
            0xc792ea,
            0x01111d,
            0x82aaff,
        )
    }

    pub fn palenight() -> Self {
        Self::from_palette(
            "Palenight",
            0x292d3e,
            0xa6accd,
            0x232736,
            0x1e212e,
            0x32374d,
            0x3c435e,
            0x3a3f58,
            0x676e95,
            0xc792ea,
            0x89ddff,
            0x1e212e,
            0xc792ea,
        )
    }

    pub fn cobalt2() -> Self {
        Self::from_palette(
            "Cobalt2", 0x193549, 0xffffff, 0x15232d, 0x122738, 0x1f4662, 0x0050a4, 0x234e6d,
            0x7f9bb2, 0xffc600, 0x80fcff, 0x15232d, 0xffc600,
        )
    }

    pub fn horizon_dark() -> Self {
        Self::from_palette(
            "Horizon Dark",
            0x1c1e26,
            0xd5d8da,
            0x16161c,
            0x16161c,
            0x232530,
            0x2e303e,
            0x2e303e,
            0x6c6f93,
            0xe95678,
            0xfab795,
            0x16161c,
            0xe95678,
        )
    }

    pub fn tokyo_night_storm() -> Self {
        Self::from_palette(
            "Tokyo Night Storm",
            0x24283b,
            0xc0caf5,
            0x1f2335,
            0x1b1e2e,
            0x292e42,
            0x364a82,
            0x3b4261,
            0x565f89,
            0x7aa2f7,
            0xbb9af7,
            0x1f2335,
            0x7aa2f7,
        )
    }

    pub fn tokyo_night_light() -> Self {
        let mut theme = Self::from_palette(
            "Tokyo Night Light",
            0xe1e2e7,
            0x3760bf,
            0xd5d6db,
            0xcbccd1,
            0xd0d5e3,
            0xb6bfe2,
            0xb4b5b9,
            0x6172b0,
            0x2e7de9,
            0x9854f1,
            0xd5d6db,
            0x2e7de9,
        );
        // Darker chrome text so sidebar/status/activity labels meet WCAG AA.
        theme.sidebar_fg = Rgb(0x2a4a8f);
        theme.activity_bar_fg = Rgb(0x2a4a8f);
        theme.status_bar_fg = Rgb(0x2a4a8f);
        theme
    }

    pub fn catppuccin_macchiato() -> Self {
        Self::from_palette(
            "Catppuccin Macchiato",
            0x24273a,
            0xcad3f5,
            0x1e2030,
            0x181926,
            0x363a4f,
            0x494d64,
            0x363a4f,
            0x8087a2,
            0xc6a0f6,
            0x8aadf4,
            0x181926,
            0xcad3f5,
        )
    }

    pub fn catppuccin_frappe() -> Self {
        Self::from_palette(
            "Catppuccin Frappe",
            0x303446,
            0xc6d0f5,
            0x292c3c,
            0x232634,
            0x414559,
            0x51576d,
            0x414559,
            0x838ba7,
            0xf4b8e4,
            0x8caaee,
            0x232634,
            0xc6d0f5,
        )
    }

    pub fn catppuccin_latte() -> Self {
        Self::from_palette(
            "Catppuccin Latte",
            0xeff1f5,
            0x4c4f69,
            0xe6e9ef,
            0xdce0e8,
            0xe6e9ef,
            0xbcc0cc,
            0xccd0da,
            0x6c6f85,
            0x8839ef,
            0x1e66f5,
            0xdce0e8,
            0x4c4f69,
        )
    }

    pub fn gruvbox_light() -> Self {
        Self::from_palette(
            "Gruvbox Light",
            0xfbf1c7,
            0x3c3836,
            0xf2e5bc,
            0xebdbb2,
            0xebdbb2,
            0xd5c4a1,
            0xd5c4a1,
            0x7c6f64,
            0xd65d0e,
            0x79740e,
            0xebdbb2,
            0x3c3836,
        )
    }

    pub fn solarized_light() -> Self {
        let mut theme = Self::from_palette(
            "Solarized Light",
            0xfdf6e3,
            0x586e75,
            0xeee8d5,
            0xe5dfc5,
            0xeee8d5,
            0xd3cbb7,
            0xd3cbb7,
            0x839496,
            0x268bd2,
            0x2aa198,
            0xeee8d5,
            0x586e75,
        );
        // Darker chrome text so sidebar/status/activity labels meet WCAG AA.
        theme.sidebar_fg = Rgb(0x445a61);
        theme.activity_bar_fg = Rgb(0x445a61);
        theme.status_bar_fg = Rgb(0x445a61);
        theme
    }

    pub fn github_light() -> Self {
        Self::from_palette(
            "GitHub Light",
            0xffffff,
            0x24292f,
            0xf6f8fa,
            0xf6f8fa,
            0xf6f8fa,
            0xddf4ff,
            0xd0d7de,
            0x57606a,
            0x0969da,
            0x8250df,
            0xf6f8fa,
            0x24292f,
        )
    }

    pub fn emerald_forest() -> Self {
        Self::from_palette(
            "Emerald Forest",
            0x0f1d18,
            0xdcfce7,
            0x0b1612,
            0x07100d,
            0x162b23,
            0x1f4738,
            0x1e3a2f,
            0x6ee7b7,
            0x34d399,
            0xfbbf24,
            0x07100d,
            0x34d399,
        )
    }

    pub fn crimson_ember() -> Self {
        Self::from_palette(
            "Crimson Ember",
            0x1a1114,
            0xfce7f3,
            0x140d10,
            0x0f090b,
            0x28181d,
            0x4c1d2c,
            0x3d222b,
            0xa87686,
            0xf43f5e,
            0xfb923c,
            0x140d10,
            0xfb7185,
        )
    }

    /// Layered Atelier: refined Zed/Linear dark slate with a crisp blue accent.
    pub fn layered_atelier() -> Self {
        Self::from_palette(
            "Layered Atelier",
            0x13161b,
            0xe6ebf2,
            0x161920,
            0x161920,
            0x1b1f27,
            0x263247,
            0x262b36,
            0x8b93a3,
            0x3b82f6,
            0x1d4ed8,
            0x161920,
            0xe6ebf2,
        )
    }

    /// Floating Panes: recessed obsidian canvas with an indigo accent.
    pub fn floating_panes() -> Self {
        Self::from_palette(
            "Floating Panes",
            0x11141a,
            0xdde3ee,
            0x14171f,
            0x14171f,
            0x1a1e27,
            0x2c3160,
            0x232836,
            0x7d8699,
            0x6366f1,
            0x4f46e5,
            0x14171f,
            0xdde3ee,
        )
    }

    /// Quiet Focus: calm charcoal, borderless dark with a sky accent.
    pub fn quiet_focus() -> Self {
        Self::from_palette(
            "Quiet Focus",
            0x121417,
            0xd7dbe0,
            0x16181c,
            0x16181c,
            0x1a1d21,
            0x23303d,
            0x1c1f23,
            0x80868f,
            0x38bdf8,
            0x0284c7,
            0x121417,
            0xd7dbe0,
        )
    }

    /// Frost Studio: macOS/Raycast/Warp style cool studio slate with a cyan accent.
    pub fn frost_studio() -> Self {
        Self::from_palette(
            "Frost Studio",
            0x12141a,
            0xe2e8f0,
            0x181b24,
            0x181b24,
            0x1b1f2a,
            0x1e3a52,
            0x252a36,
            0x8891a4,
            0x0ea5e9,
            0x0369a1,
            0x15171d,
            0xe2e8f0,
        )
    }

    /// Agentic Deck: Cursor/Fleet style deep obsidian with an emerald accent.
    pub fn agentic_deck() -> Self {
        Self::from_palette(
            "Agentic Deck",
            0x101218,
            0xdfe5ec,
            0x13161d,
            0x13161d,
            0x171a22,
            0x163b33,
            0x1e222b,
            0x7e8798,
            0x10b981,
            0x059669,
            0x13161d,
            0xdfe5ec,
        )
    }

    /// Cyberpunk Netrunner: Night City violet-black with hot pink and cyan neon.
    pub fn cyberpunk_netrunner() -> Self {
        let mut theme = Self::from_palette(
            "Cyberpunk Netrunner",
            0x0b0a12,
            0xf0eaff,
            0x100e18,
            0x100e18,
            0x17132a,
            0x3a1d4d,
            0x2a2140,
            0x7d6f9c,
            0xff2a6d,
            0xff2a6d,
            0x100e18,
            0xfcee0a,
        );
        theme.tab_active_top_border = Rgb(0xff2a6d);
        theme.activity_bar_active_border = Rgb(0x05d9e8);
        theme
    }

    /// Orbital Future: deep space navy with a sky accent.
    pub fn orbital_future() -> Self {
        Self::from_palette(
            "Orbital Future",
            0x0a101d,
            0xdbeaf7,
            0x0d1526,
            0x0d1526,
            0x131d33,
            0x1e3a5f,
            0x1a2740,
            0x6f87a8,
            0x38bdf8,
            0x1d4ed8,
            0x0d1526,
            0xe6f4ff,
        )
    }

    /// Section 9 (Ghost in the Shell): abyssal teal-black with phosphor green.
    pub fn section_9() -> Self {
        Self::from_palette(
            "Section 9 (Ghost in the Shell)",
            0x060e12,
            0xc8f5e0,
            0x081217,
            0x081217,
            0x0c1a20,
            0x0f3a3a,
            0x12262c,
            0x5c8a80,
            0x2ee59d,
            0xffb000,
            0x081217,
            0x2ee59d,
        )
    }

    /// Marathon: stark Swiss brutalist charcoal with acid chartreuse.
    pub fn marathon() -> Self {
        Self::from_palette(
            "Marathon", 0x0d0f12, 0xe8ebef, 0x111316, 0x111316, 0x171a1f, 0x2b3315, 0x2a2e35,
            0x8c929c, 0xccff00, 0xff3b30, 0x111316, 0xf5f7fa,
        )
    }

    /// Fallout Pip-Boy: RobCo CRT monochrome green phosphor.
    pub fn fallout_pip_boy() -> Self {
        Self::from_palette(
            "Fallout Pip-Boy",
            0x050d06,
            0x1cff64,
            0x08150a,
            0x08150a,
            0x0b1d0e,
            0x0f3d1c,
            0x0f3118,
            0x13a04a,
            0x1cff64,
            0x0f7a35,
            0x08150a,
            0x1cff64,
        )
    }

    /// Evangelion NERV: MAGI dark void with orange and red warning accents.
    pub fn evangelion_nerv() -> Self {
        let mut theme = Self::from_palette(
            "Evangelion NERV",
            0x09090c,
            0xe6e0d6,
            0x0e0d11,
            0x0e0d11,
            0x16141b,
            0x3a1a10,
            0x221f28,
            0x8f8a99,
            0xff2229,
            0x00c853,
            0x0e0d11,
            0xff7300,
        );
        theme.tab_active_top_border = Rgb(0xff2229);
        theme.activity_bar_active_border = Rgb(0xff7300);
        theme
    }

    pub fn all_builtin() -> Vec<Self> {
        vec![
            Self::dark_plus(),
            Self::light_plus(),
            Self::high_contrast(),
            Self::dracula(),
            Self::one_dark_pro(),
            Self::tokyo_night(),
            Self::tokyo_night_storm(),
            Self::tokyo_night_light(),
            Self::catppuccin_mocha(),
            Self::catppuccin_macchiato(),
            Self::catppuccin_frappe(),
            Self::catppuccin_latte(),
            Self::gruvbox_dark(),
            Self::gruvbox_light(),
            Self::nord(),
            Self::solarized_dark(),
            Self::solarized_light(),
            Self::monokai_pro(),
            Self::github_dark(),
            Self::github_light(),
            Self::rose_pine(),
            Self::rose_pine_dawn(),
            Self::kanagawa(),
            Self::everforest_dark(),
            Self::everforest_light(),
            Self::ayu_dark(),
            Self::ayu_mirage(),
            Self::ayu_light(),
            Self::night_owl(),
            Self::palenight(),
            Self::cobalt2(),
            Self::horizon_dark(),
            Self::synthwave_84(),
            Self::cyberpunk_neon(),
            Self::emerald_forest(),
            Self::crimson_ember(),
            Self::layered_atelier(),
            Self::floating_panes(),
            Self::quiet_focus(),
            Self::frost_studio(),
            Self::agentic_deck(),
            Self::cyberpunk_netrunner(),
            Self::orbital_future(),
            Self::section_9(),
            Self::marathon(),
            Self::fallout_pip_boy(),
            Self::evangelion_nerv(),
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
            "tokyo night storm" | "tokyonight storm" => Some(Self::tokyo_night_storm()),
            "tokyo night light" | "tokyonight light" => Some(Self::tokyo_night_light()),
            "catppuccin" | "catppuccin mocha" => Some(Self::catppuccin_mocha()),
            "catppuccin macchiato" => Some(Self::catppuccin_macchiato()),
            "catppuccin frappe" => Some(Self::catppuccin_frappe()),
            "catppuccin latte" => Some(Self::catppuccin_latte()),
            "gruvbox" | "gruvbox dark" => Some(Self::gruvbox_dark()),
            "gruvbox light" => Some(Self::gruvbox_light()),
            "nord" => Some(Self::nord()),
            "solarized" | "solarized dark" => Some(Self::solarized_dark()),
            "solarized light" => Some(Self::solarized_light()),
            "monokai" | "monokai pro" => Some(Self::monokai_pro()),
            "github" | "github dark" => Some(Self::github_dark()),
            "github light" => Some(Self::github_light()),
            "rose pine" | "rosé pine" => Some(Self::rose_pine()),
            "rose pine dawn" | "rosé pine dawn" => Some(Self::rose_pine_dawn()),
            "kanagawa" => Some(Self::kanagawa()),
            "everforest" | "everforest dark" => Some(Self::everforest_dark()),
            "everforest light" => Some(Self::everforest_light()),
            "ayu" | "ayu dark" => Some(Self::ayu_dark()),
            "ayu mirage" => Some(Self::ayu_mirage()),
            "ayu light" => Some(Self::ayu_light()),
            "night owl" => Some(Self::night_owl()),
            "palenight" => Some(Self::palenight()),
            "cobalt2" | "cobalt" => Some(Self::cobalt2()),
            "horizon" | "horizon dark" => Some(Self::horizon_dark()),
            "synthwave '84" | "synthwave 84" | "synthwave" => Some(Self::synthwave_84()),
            "cyberpunk neon" | "cyberpunk" => Some(Self::cyberpunk_neon()),
            "emerald forest" | "emerald" => Some(Self::emerald_forest()),
            "crimson ember" | "crimson" => Some(Self::crimson_ember()),
            "layered atelier" | "layered-atelier" => Some(Self::layered_atelier()),
            "floating panes" | "floating-panes" => Some(Self::floating_panes()),
            "quiet focus" | "quiet-focus" => Some(Self::quiet_focus()),
            "frost studio" | "frost-studio" => Some(Self::frost_studio()),
            "agentic deck" | "agentic-deck" => Some(Self::agentic_deck()),
            "cyberpunk netrunner" | "cyberpunk-netrunner" => Some(Self::cyberpunk_netrunner()),
            "orbital future" | "orbital-future" => Some(Self::orbital_future()),
            "section 9 (ghost in the shell)"
            | "ghost-in-the-shell"
            | "section 9"
            | "ghost in the shell" => Some(Self::section_9()),
            "marathon" | "marathon-runner" => Some(Self::marathon()),
            "fallout pip-boy" | "fallout-pipboy" | "pip-boy" | "fallout" => {
                Some(Self::fallout_pip_boy())
            }
            "evangelion nerv" | "evangelion-nerv" | "nerv" | "evangelion" => {
                Some(Self::evangelion_nerv())
            }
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

    /// True when the editor background is light (Light+ style themes).
    pub fn is_light(&self) -> bool {
        self.editor_bg.relative_luminance() > LIGHT_LUMINANCE_THRESHOLD
    }

    /// Accent for focus and active indicators. Uses the tab top border, then the
    /// activity bar indicator, and finally adjusts the tab border until it reaches
    /// the WCAG non-text contrast minimum (3:1) against `editor_bg`.
    pub fn accent(&self) -> Rgb {
        let bg = self.editor_bg;
        [self.tab_active_top_border, self.activity_bar_active_border]
            .into_iter()
            .find(|c| c.contrast_ratio(bg) >= 3.0)
            .unwrap_or_else(|| ensure_contrast(self.tab_active_top_border, bg, 3.0))
    }

    /// Text/icon color drawn on top of `accent()`: whichever of white or black
    /// has the higher contrast.
    pub fn accent_fg(&self) -> Rgb {
        let accent = self.accent();
        let white = Rgb(0xffffff);
        let black = Rgb(0x000000);
        if accent.contrast_ratio(white) >= accent.contrast_ratio(black) {
            white
        } else {
            black
        }
    }

    /// Recessed outer canvas behind floating panes: darker than the sidebar on
    /// dark themes, cooler and darker neutral on light themes.
    pub fn canvas_bg(&self) -> Rgb {
        if self.is_light() {
            self.sidebar_bg.blend(Rgb(0xdfe4ea), 0.5)
        } else {
            self.sidebar_bg.blend(Rgb(0x000000), 0.22)
        }
    }

    /// Elevated surface for modals, palette and cards: lighter than the sidebar
    /// on dark themes, pure white on light themes.
    pub fn surface_elevated(&self) -> Rgb {
        if self.is_light() {
            Rgb(0xffffff)
        } else {
            self.sidebar_bg.blend(Rgb(0xffffff), 0.06)
        }
    }

    /// Subtle hover fill, blended from the sidebar toward the foreground text.
    pub fn hover_bg(&self) -> Rgb {
        self.sidebar_bg.blend(self.editor_fg, 0.08)
    }

    /// Stronger pressed/active fill, blended from the sidebar toward the foreground.
    pub fn active_bg(&self) -> Rgb {
        self.sidebar_bg.blend(self.editor_fg, 0.16)
    }

    /// Soft hairline seam: halfway between the panel border and the editor background.
    pub fn border_subtle(&self) -> Rgb {
        self.panel_border.blend(self.editor_bg, 0.5)
    }

    /// Semantic success color, with AA (4.5:1) contrast against `editor_bg`.
    pub fn success(&self) -> Rgb {
        self.semantic(0x89d185, 0x1a7f37)
    }

    /// Semantic warning color, with AA (4.5:1) contrast against `editor_bg`.
    pub fn warning(&self) -> Rgb {
        self.semantic(0xe5b95c, 0x8a5a00)
    }

    /// Semantic danger color, with AA (4.5:1) contrast against `editor_bg`.
    pub fn danger(&self) -> Rgb {
        self.semantic(0xf48771, 0xc72e2e)
    }

    /// Semantic info color, with AA (4.5:1) contrast against `editor_bg`.
    pub fn info(&self) -> Rgb {
        self.semantic(0x75beff, 0x0b6bcb)
    }

    fn semantic(&self, dark_base: u32, light_base: u32) -> Rgb {
        let base = if self.is_light() {
            Rgb(light_base)
        } else {
            Rgb(dark_base)
        };
        ensure_contrast(base, self.editor_bg, 4.5)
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

    #[test]
    fn all_builtin_themes_roundtrip_by_name_and_have_unique_names() {
        let themes = Theme::all_builtin();
        assert!(themes.len() >= 30);
        let mut names = std::collections::HashSet::new();
        for t in themes {
            assert!(names.insert(t.name.clone()), "duplicate theme {}", t.name);
            assert_eq!(Theme::find_by_name(&t.name), Some(t));
        }
    }

    #[test]
    fn is_light_distinguishes_dark_plus_from_light_plus() {
        assert!(!Theme::dark_plus().is_light());
        assert!(Theme::light_plus().is_light());
    }

    #[test]
    fn blend_interpolates_and_clamps() {
        let black = Rgb(0x000000);
        let white = Rgb(0xffffff);
        assert_eq!(black.blend(white, 0.0), black);
        assert_eq!(black.blend(white, 1.0), white);
        assert_eq!(black.blend(white, 0.5), Rgb(0x808080));
        assert_eq!(black.blend(white, 2.0), white);
        assert_eq!(black.blend(white, -1.0), black);
    }

    #[test]
    fn all_builtin_themes_produce_valid_semantic_tokens() {
        const AA: f32 = 4.5;
        for theme in Theme::all_builtin() {
            let accent = theme.accent();
            let accent_fg = theme.accent_fg();
            assert!(
                accent_fg.contrast_ratio(accent) >= AA,
                "{}: accent_fg {:06x} on accent {:06x} below AA",
                theme.name,
                accent_fg.0,
                accent.0
            );
            assert!(
                accent.contrast_ratio(theme.editor_bg) >= 3.0,
                "{}: accent too low-contrast against editor_bg",
                theme.name
            );

            let _ = (
                theme.canvas_bg(),
                theme.surface_elevated(),
                theme.hover_bg(),
                theme.active_bg(),
                theme.border_subtle(),
            );
            for (label, color) in [
                ("success", theme.success()),
                ("warning", theme.warning()),
                ("danger", theme.danger()),
                ("info", theme.info()),
            ] {
                assert!(
                    color.contrast_ratio(theme.editor_bg) >= AA,
                    "{}: {label} {:06x} below AA against editor_bg",
                    theme.name,
                    color.0
                );
            }
        }
    }

    #[test]
    fn ui_style_builtin_themes_are_found_by_name_and_id() {
        let cases = [
            ("Layered Atelier", "layered-atelier"),
            ("Floating Panes", "floating-panes"),
            ("Quiet Focus", "quiet-focus"),
            ("Frost Studio", "frost-studio"),
            ("Agentic Deck", "agentic-deck"),
            ("Cyberpunk Netrunner", "cyberpunk-netrunner"),
            ("Orbital Future", "orbital-future"),
            ("Section 9 (Ghost in the Shell)", "ghost-in-the-shell"),
            ("Marathon", "marathon-runner"),
            ("Fallout Pip-Boy", "fallout-pipboy"),
            ("Evangelion NERV", "evangelion-nerv"),
        ];
        for (name, id) in cases {
            let by_name =
                Theme::find_by_name(name).unwrap_or_else(|| panic!("{name} not found by name"));
            assert_eq!(by_name.name, name);
            let by_id = Theme::find_by_name(id).unwrap_or_else(|| panic!("{id} not found by id"));
            assert_eq!(by_id.name, name);
            assert_eq!(Theme::find_by_name(&name.to_uppercase()), Some(by_name));
        }
        assert_eq!(
            Theme::find_by_name("Section 9").map(|t| t.name),
            Some("Section 9 (Ghost in the Shell)".to_string())
        );
        assert_eq!(
            Theme::find_by_name("nerv").map(|t| t.name),
            Some("Evangelion NERV".to_string())
        );
    }

    #[test]
    fn all_builtin_themes_meet_wcag_aa_for_primary_pairs() {
        const AA: f32 = 4.5;
        let mut failures = Vec::new();
        for theme in Theme::all_builtin() {
            let pairs = [
                ("editor", theme.editor_fg, theme.editor_bg),
                ("sidebar", theme.sidebar_fg, theme.sidebar_bg),
                ("status bar", theme.status_bar_fg, theme.status_bar_bg),
                ("active tab", theme.tab_active_fg, theme.tab_active_bg),
                ("activity bar", theme.activity_bar_fg, theme.activity_bar_bg),
                ("accent", theme.accent_fg(), theme.accent()),
            ];
            for (label, fg, bg) in pairs {
                let ratio = fg.contrast_ratio(bg);
                if ratio < AA {
                    failures.push(format!(
                        "{}: {label} fg {:06x} on bg {:06x} is {ratio:.2}:1",
                        theme.name, fg.0, bg.0
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "pairs below AA 4.5:1:\n{}",
            failures.join("\n")
        );
    }

    #[test]
    fn parse_hex_rejects_non_ascii_without_panicking() {
        assert_eq!(Rgb::parse_hex("#12345é6"), None);
        assert_eq!(Rgb::parse_hex("#éé"), None);
        assert_eq!(Rgb::parse_hex("#abc"), Some(Rgb(0xaabbcc)));
    }
}
