use gpui::{black, point, px, rgb, BoxShadow, Hsla};
use theme::Rgb;

use crate::workbench::layout::LayoutPreset;

/// Converts a pure `theme::Rgb` token into a GPUI `Hsla` color.
pub fn hsla(color: Rgb) -> Hsla {
    rgb(color.0).into()
}

/// Minimum WCAG AA contrast for text and icon colors.
const MIN_TEXT_CONTRAST: f32 = 4.5;

/// Foreground for text or icons drawn on `bg`: pure white or pure black,
/// whichever contrasts more. The better of the two is always at least ~4.58:1
/// against any background, so this alone satisfies WCAG AA.
pub fn contrast_fg_for(bg: Rgb) -> Rgb {
    let white = Rgb(0xffffff);
    let black = Rgb(0x000000);
    if bg.contrast_ratio(white) >= bg.contrast_ratio(black) {
        white
    } else {
        black
    }
}

/// Returns `preferred` when it reaches `MIN_TEXT_CONTRAST` against every color
/// in `bgs`. Otherwise it blends toward the pole (white or black) that keeps the
/// worst-case contrast highest, stopping at the first step that passes.
fn fit_text_color(preferred: Rgb, bgs: &[Rgb]) -> Rgb {
    let worst = |c: Rgb| {
        bgs.iter()
            .map(|bg| c.contrast_ratio(*bg))
            .fold(f32::INFINITY, f32::min)
    };
    if worst(preferred) >= MIN_TEXT_CONTRAST {
        return preferred;
    }
    let white = Rgb(0xffffff);
    let black = Rgb(0x000000);
    let pole = if worst(white) >= worst(black) {
        white
    } else {
        black
    };
    (1..=20)
        .map(|step| preferred.blend(pole, step as f32 * 0.05))
        .find(|c| worst(*c) >= MIN_TEXT_CONTRAST)
        .unwrap_or(pole)
}

/// Switchable UI style families. Each one changes layout, chrome geometry and
/// token tinting while the editor syntax theme stays the user's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiStyle {
    LayeredAtelier,
    FloatingPanes,
    QuietFocus,
    FrostStudio,
    AgenticDeck,
    CommandFirst,
    TwinTower,
    ModularStudio,
    CyberpunkNetrunner,
    OrbitalFuture,
    GhostInTheShell,
    MarathonRunner,
    FalloutPipBoy,
    EvangelionNerv,
}

impl UiStyle {
    pub const ALL: &'static [UiStyle] = &[
        UiStyle::LayeredAtelier,
        UiStyle::FloatingPanes,
        UiStyle::QuietFocus,
        UiStyle::FrostStudio,
        UiStyle::AgenticDeck,
        UiStyle::CommandFirst,
        UiStyle::TwinTower,
        UiStyle::ModularStudio,
        UiStyle::CyberpunkNetrunner,
        UiStyle::OrbitalFuture,
        UiStyle::GhostInTheShell,
        UiStyle::MarathonRunner,
        UiStyle::FalloutPipBoy,
        UiStyle::EvangelionNerv,
    ];

    pub fn id(self) -> &'static str {
        match self {
            UiStyle::LayeredAtelier => "layered-atelier",
            UiStyle::FloatingPanes => "floating-panes",
            UiStyle::QuietFocus => "quiet-focus",
            UiStyle::FrostStudio => "frost-studio",
            UiStyle::AgenticDeck => "agentic-deck",
            UiStyle::CommandFirst => "command-first",
            UiStyle::TwinTower => "twin-tower",
            UiStyle::ModularStudio => "modular-studio",
            UiStyle::CyberpunkNetrunner => "cyberpunk-netrunner",
            UiStyle::OrbitalFuture => "orbital-future",
            UiStyle::GhostInTheShell => "ghost-in-the-shell",
            UiStyle::MarathonRunner => "marathon-runner",
            UiStyle::FalloutPipBoy => "fallout-pipboy",
            UiStyle::EvangelionNerv => "evangelion-nerv",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            UiStyle::LayeredAtelier => "Layered Atelier",
            UiStyle::FloatingPanes => "Floating Panes",
            UiStyle::QuietFocus => "Quiet Focus",
            UiStyle::FrostStudio => "Frost Studio",
            UiStyle::AgenticDeck => "Agentic Deck",
            UiStyle::CommandFirst => "Command-First Inverted",
            UiStyle::TwinTower => "Twin-Tower Terminal",
            UiStyle::ModularStudio => "Modular Layout Studio",
            UiStyle::CyberpunkNetrunner => "Cyberpunk Netrunner",
            UiStyle::OrbitalFuture => "Orbital Future",
            UiStyle::GhostInTheShell => "Section 9 (Ghost in the Shell)",
            UiStyle::MarathonRunner => "Marathon",
            UiStyle::FalloutPipBoy => "Fallout Pip-Boy",
            UiStyle::EvangelionNerv => "Evangelion NERV",
        }
    }

    /// Signature structural layout paired with this UI style.
    pub(crate) fn recommended_layout(self) -> LayoutPreset {
        match self {
            UiStyle::LayeredAtelier => LayoutPreset::Classic,
            UiStyle::FloatingPanes => LayoutPreset::VsCode,
            UiStyle::QuietFocus => LayoutPreset::FocusCenter,
            UiStyle::FrostStudio => LayoutPreset::VsCode,
            UiStyle::AgenticDeck => LayoutPreset::RightHand,
            UiStyle::CommandFirst => LayoutPreset::CommandFirst,
            UiStyle::TwinTower => LayoutPreset::TwinTower,
            UiStyle::ModularStudio => LayoutPreset::RightHand,
            UiStyle::CyberpunkNetrunner
            | UiStyle::OrbitalFuture
            | UiStyle::GhostInTheShell
            | UiStyle::MarathonRunner
            | UiStyle::FalloutPipBoy
            | UiStyle::EvangelionNerv => LayoutPreset::Classic,
        }
    }

    /// Built-in `theme::Theme` name paired with this style. Resolvable through
    /// `theme::Theme::find_by_name`.
    pub fn default_theme_name(self) -> &'static str {
        match self {
            UiStyle::LayeredAtelier => "Layered Atelier",
            UiStyle::FloatingPanes => "Floating Panes",
            UiStyle::QuietFocus => "Quiet Focus",
            UiStyle::FrostStudio => "Frost Studio",
            UiStyle::AgenticDeck => "Agentic Deck",
            UiStyle::CommandFirst => "Tokyo Night",
            UiStyle::TwinTower => "Catppuccin Mocha",
            UiStyle::ModularStudio => "GitHub Dark",
            UiStyle::CyberpunkNetrunner => "Cyberpunk Netrunner",
            UiStyle::OrbitalFuture => "Orbital Future",
            UiStyle::GhostInTheShell => "Section 9 (Ghost in the Shell)",
            UiStyle::MarathonRunner => "Marathon",
            UiStyle::FalloutPipBoy => "Fallout Pip-Boy",
            UiStyle::EvangelionNerv => "Evangelion NERV",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            UiStyle::LayeredAtelier => "Zed / Linear layered surfaces, hairline dividers & shadows",
            UiStyle::FloatingPanes => "Spatial bento cards on recessed canvas, segmented switcher",
            UiStyle::QuietFocus => "Centered borderless column, underline tabs & floating status pill",
            UiStyle::FrostStudio => "macOS / Raycast / Warp tinted chrome & pill tabs",
            UiStyle::AgenticDeck => "Cursor / Fleet AI-first right cockpit with floating action dock",
            UiStyle::CommandFirst => {
                "Inverted layout: left-anchored editor, top terminal ribbon & right explorer"
            }
            UiStyle::TwinTower => {
                "Full-height right terminal tower, zero left sidebar & floating split dock"
            }
            UiStyle::ModularStudio => {
                "Swiss graphite bento cards with cobalt accents & modular cockpit layout"
            }
            UiStyle::CyberpunkNetrunner => {
                "Night City angular HUD with neon yellow/pink/cyan accents"
            }
            UiStyle::OrbitalFuture => "Sci-Fi precision console with luminous borders & telemetry",
            UiStyle::GhostInTheShell => "90s tactical phosphor green/amber terminal & indexed tabs",
            UiStyle::MarathonRunner => {
                "Swiss graphic realism, hard grids & acid chartreuse signals"
            }
            UiStyle::FalloutPipBoy => "RobCo retro-CRT phosphor green with inverted selection bars",
            UiStyle::EvangelionNerv => "MAGI tactical orange/red/green HUD with hazard stripe",
        }
    }

    /// Case-insensitive lookup by id or display name. Unknown input falls back
    /// to `LayeredAtelier`.
    pub fn from_id(s: &str) -> Self {
        let needle = s.trim();
        UiStyle::ALL
            .iter()
            .copied()
            .find(|style| {
                needle.eq_ignore_ascii_case(style.id()) || needle.eq_ignore_ascii_case(style.name())
            })
            .unwrap_or(UiStyle::LayeredAtelier)
    }

    /// Three representative preview colors for the Command Palette picker.
    pub fn swatch_colors(self) -> [Hsla; 3] {
        let [a, b, c] = match self {
            UiStyle::LayeredAtelier => [0x1e1e1e, 0x2d2d30, 0x007acc],
            UiStyle::FloatingPanes => [0x0b0d12, 0x1a1e27, 0x7aa2f7],
            UiStyle::QuietFocus => [0x1a1a1a, 0x222222, 0xbbbbbb],
            UiStyle::FrostStudio => [0x2a3140, 0x3b4456, 0x8fb8ff],
            UiStyle::AgenticDeck => [0x181a1f, 0x262a33, 0xa78bfa],
            UiStyle::CommandFirst => [0x111318, 0x171a21, 0x38bdf8],
            UiStyle::TwinTower => [0x0b0f0e, 0x111816, 0x10b981],
            UiStyle::ModularStudio => [0x0e1116, 0x151a22, 0x3b82f6],
            UiStyle::CyberpunkNetrunner => [0x0d0b1a, 0xfcee09, 0xff2a6d],
            UiStyle::OrbitalFuture => [0x0b1420, 0x5ee7ff, 0xb388ff],
            UiStyle::GhostInTheShell => [0x06140b, 0x39ff7a, 0xffb000],
            UiStyle::MarathonRunner => [0x000000, 0xc6ff00, 0xf2f2f2],
            UiStyle::FalloutPipBoy => [0x03150a, 0x41ff7a, 0x0b6b2a],
            UiStyle::EvangelionNerv => [0x120a08, 0xff6a00, 0xff2d2d],
        };
        [a, b, c].map(|v| hsla(Rgb(v)))
    }

    /// Layout, geometry and feature flags for this style.
    pub fn metrics(self) -> UiMetrics {
        match self {
            UiStyle::LayeredAtelier => UiMetrics {
                show_activity_bar: true,
                ..DOCKED
            },
            UiStyle::FloatingPanes => UiMetrics {
                pane_gap: 8.0,
                outer_padding: 8.0,
                pane_radius: 11.0,
                overlay_radius: 12.0,
                tab_style: TabStyle::Capsule,
                ..DOCKED
            },
            UiStyle::QuietFocus => UiMetrics {
                control_radius: 4.0,
                overlay_radius: 8.0,
                tab_style: TabStyle::Underline,
                titlebar_height: 34.0,
                ..DOCKED
            },
            UiStyle::FrostStudio => UiMetrics {
                control_radius: 8.0,
                overlay_radius: 14.0,
                tab_style: TabStyle::Capsule,
                ..DOCKED
            },
            UiStyle::AgenticDeck => UiMetrics {
                show_floating_editor_dock: true,
                ..DOCKED
            },
            UiStyle::CommandFirst => UiMetrics {
                control_radius: 7.0,
                overlay_radius: 14.0,
                tab_style: TabStyle::TopAccent,
                ..DOCKED
            },
            UiStyle::TwinTower => UiMetrics {
                control_radius: 8.0,
                overlay_radius: 16.0,
                tab_style: TabStyle::Capsule,
                ..DOCKED
            },
            UiStyle::ModularStudio => UiMetrics {
                pane_gap: 8.0,
                outer_padding: 8.0,
                pane_radius: 10.0,
                control_radius: 8.0,
                overlay_radius: 12.0,
                tab_style: TabStyle::Capsule,
                ..DOCKED
            },
            UiStyle::CyberpunkNetrunner => UiMetrics {
                control_radius: 0.0,
                overlay_radius: 2.0,
                show_activity_bar: true,
                mono_chrome: true,
                tab_style: TabStyle::Angular,
                status_bar_height: 24.0,
                ..DOCKED
            },
            UiStyle::OrbitalFuture => UiMetrics {
                show_activity_bar: true,
                mono_chrome: true,
                pane_gap: 10.0,
                outer_padding: 10.0,
                pane_radius: 12.0,
                control_radius: 8.0,
                overlay_radius: 12.0,
                ..DOCKED
            },
            UiStyle::GhostInTheShell => UiMetrics {
                control_radius: 0.0,
                overlay_radius: 2.0,
                show_activity_bar: true,
                mono_chrome: true,
                tab_style: TabStyle::Indexed,
                status_bar_height: 24.0,
                ..DOCKED
            },
            UiStyle::MarathonRunner => UiMetrics {
                control_radius: 0.0,
                overlay_radius: 0.0,
                show_activity_bar: true,
                mono_chrome: true,
                tab_style: TabStyle::Angular,
                ..DOCKED
            },
            UiStyle::FalloutPipBoy => UiMetrics {
                control_radius: 0.0,
                overlay_radius: 2.0,
                show_activity_bar: true,
                mono_chrome: true,
                pane_gap: 6.0,
                outer_padding: 8.0,
                tab_style: TabStyle::Angular,
                status_bar_height: 24.0,
                ..DOCKED
            },
            UiStyle::EvangelionNerv => UiMetrics {
                control_radius: 0.0,
                overlay_radius: 2.0,
                show_activity_bar: true,
                show_hazard_stripe: true,
                mono_chrome: true,
                tab_style: TabStyle::Angular,
                status_bar_height: 24.0,
                ..DOCKED
            },
        }
    }
}

/// Tab strip rendering family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabStyle {
    TopAccent,
    Capsule,
    Underline,
    Angular,
    Indexed,
}

/// Per-style geometry and feature flags. Values are logical pixels.
#[derive(Debug, Clone, Copy)]
pub struct UiMetrics {
    pub pane_gap: f32,
    pub outer_padding: f32,
    pub pane_radius: f32,
    pub control_radius: f32,
    pub overlay_radius: f32,
    pub show_activity_bar: bool,
    pub show_floating_editor_dock: bool,
    pub show_hazard_stripe: bool,
    pub mono_chrome: bool,
    pub tab_style: TabStyle,
    pub titlebar_height: f32,
    pub tab_bar_height: f32,
    pub status_bar_height: f32,
    pub header_height: f32,
}

/// Docked, square-cornered baseline shared by most styles.
const DOCKED: UiMetrics = UiMetrics {
    pane_gap: 0.0,
    outer_padding: 0.0,
    pane_radius: 0.0,
    control_radius: 6.0,
    overlay_radius: 12.0,
    show_activity_bar: false,
    show_floating_editor_dock: false,
    show_hazard_stripe: false,
    mono_chrome: false,
    tab_style: TabStyle::TopAccent,
    titlebar_height: 38.0,
    tab_bar_height: 34.0,
    status_bar_height: 22.0,
    header_height: 28.0,
};

/// Resolved colors for one `UiStyle` applied on top of a `theme::Theme`.
#[derive(Debug, Clone, Copy)]
pub struct UiTokens {
    pub is_light: bool,
    pub canvas_bg: Hsla,
    pub chrome_bg: Hsla,
    pub editor_bg: Hsla,
    pub surface_elevated: Hsla,
    pub input_bg: Hsla,
    pub hover_bg: Hsla,
    pub active_bg: Hsla,
    pub selected_bg: Hsla,
    pub selected_fg: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub accent: Hsla,
    pub accent_fg: Hsla,
    pub fg_primary: Hsla,
    pub fg_secondary: Hsla,
    pub fg_muted: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub info: Hsla,
    pub backdrop: Hsla,
}

impl UiTokens {
    pub fn resolve(theme: &theme::Theme, style: UiStyle) -> Self {
        match style {
            UiStyle::LayeredAtelier
            | UiStyle::FloatingPanes
            | UiStyle::QuietFocus
            | UiStyle::FrostStudio
            | UiStyle::AgenticDeck
            | UiStyle::CommandFirst
            | UiStyle::TwinTower
            | UiStyle::ModularStudio => modern_tokens(theme, style),
            _ => signature_tokens(theme, style),
        }
    }
}

/// Modern styles: every token is derived from the active theme.
fn modern_tokens(theme: &theme::Theme, style: UiStyle) -> UiTokens {
    let is_light = theme.is_light();
    let accent_rgb = theme.accent();

    let (chrome, canvas) = match style {
        // Layered surfaces: sidebar chrome over a recessed canvas.
        UiStyle::LayeredAtelier => (theme.sidebar_bg, theme.canvas_bg()),
        // Floating cards sit on the recessed canvas; chrome matches it.
        UiStyle::FloatingPanes => (theme.canvas_bg(), theme.canvas_bg()),
        // Borderless: chrome dissolves into the editor surface.
        UiStyle::QuietFocus => (theme.editor_bg, theme.editor_bg),
        // Tinted, translucent-feeling chrome.
        UiStyle::FrostStudio => (
            theme.sidebar_bg.blend(accent_rgb, 0.06),
            theme.canvas_bg().blend(accent_rgb, 0.04),
        ),
        // AI-first: plain sidebar chrome, dock floats over the canvas.
        UiStyle::AgenticDeck => (theme.sidebar_bg, theme.canvas_bg()),
        // Command-First Inverted: crisp slate dock over deep editor canvas.
        UiStyle::CommandFirst => (theme.sidebar_bg, theme.canvas_bg()),
        // Twin-Tower: subtly tinted terminal workstation chrome.
        UiStyle::TwinTower => (
            theme.sidebar_bg.blend(accent_rgb, 0.05),
            theme.canvas_bg(),
        ),
        // Modular Studio: floating bento cards on recessed canvas.
        UiStyle::ModularStudio => (theme.canvas_bg(), theme.canvas_bg()),
        _ => (theme.sidebar_bg, theme.canvas_bg()),
    };

    let border_subtle = theme.border_subtle();
    let surface_elevated = theme.surface_elevated();
    let selected_bg = theme.palette_selected_bg;
    let accent_fg = contrast_fg_for(accent_rgb);
    let selected_fg = fit_text_color(theme.editor_fg, &[selected_bg]);
    let fg_primary = fit_text_color(theme.editor_fg, &[chrome, surface_elevated]);

    UiTokens {
        is_light,
        canvas_bg: hsla(canvas),
        chrome_bg: hsla(chrome),
        editor_bg: hsla(theme.editor_bg),
        surface_elevated: hsla(surface_elevated),
        input_bg: hsla(theme.palette_input_bg),
        hover_bg: hsla(theme.hover_bg()),
        active_bg: hsla(theme.active_bg()),
        selected_bg: hsla(selected_bg),
        selected_fg: hsla(selected_fg),
        border_subtle: hsla(border_subtle),
        border_strong: hsla(theme.panel_border),
        accent: hsla(accent_rgb),
        accent_fg: hsla(accent_fg),
        fg_primary: hsla(fg_primary),
        fg_secondary: hsla(theme.sidebar_fg),
        fg_muted: hsla(theme.muted_fg),
        success: hsla(theme.success()),
        warning: hsla(theme.warning()),
        danger: hsla(theme.danger()),
        info: hsla(theme.info()),
        backdrop: black().alpha(if is_light { 0.25 } else { 0.45 }),
    }
}

/// Signature palette for a stylized mode. Each entry is `[dark, light]` so the
/// accents stay legible on both dark and light base themes.
struct Signature {
    accent: [u32; 2],
    /// Chrome tint; blended over the sidebar color by `tint_amount`.
    tint: [u32; 2],
    tint_amount: f32,
    /// Inverted selection: accent fill with dark text.
    inverted: bool,
    /// Neutral monochrome grid borders (e.g. Marathon Swiss industrial) instead of accent-tinted lines.
    neutral_borders: bool,
}

fn signature_palette(style: UiStyle) -> Signature {
    match style {
        UiStyle::CyberpunkNetrunner => Signature {
            accent: [0xfcee09, 0x8f7a00],
            tint: [0x0d0b1a, 0xf6f1d9],
            tint_amount: 0.6,
            inverted: false,
            neutral_borders: false,
        },
        UiStyle::OrbitalFuture => Signature {
            accent: [0x5ee7ff, 0x006d8f],
            tint: [0x0b1420, 0xe6eef5],
            tint_amount: 0.5,
            inverted: false,
            neutral_borders: false,
        },
        UiStyle::GhostInTheShell => Signature {
            accent: [0x39ff7a, 0x1b7a2e],
            tint: [0x06140b, 0xe9f2e4],
            tint_amount: 0.6,
            inverted: false,
            neutral_borders: false,
        },
        UiStyle::MarathonRunner => Signature {
            accent: [0xc6ff00, 0x4d6b00],
            tint: [0x000000, 0xf2f2f2],
            tint_amount: 0.5,
            inverted: true,
            neutral_borders: true,
        },
        UiStyle::FalloutPipBoy => Signature {
            accent: [0x41ff7a, 0x0b6b2a],
            tint: [0x03150a, 0xe4efe0],
            tint_amount: 0.6,
            inverted: true,
            neutral_borders: false,
        },
        // EvangelionNerv and any non-signature fallback.
        _ => Signature {
            accent: [0xff6a00, 0xc23a00],
            tint: [0x120a08, 0xf4ece6],
            tint_amount: 0.6,
            inverted: false,
            neutral_borders: false,
        },
    }
}

/// Signature styles: tint chrome, accent and border tokens while the editor
/// background and text come from the user's theme.
fn signature_tokens(theme: &theme::Theme, style: UiStyle) -> UiTokens {
    let is_light = theme.is_light();
    let pick = |pair: [u32; 2]| Rgb(pair[usize::from(is_light)]);
    let sig = signature_palette(style);

    let tint = pick(sig.tint);
    let accent = pick(sig.accent);
    let chrome = theme.sidebar_bg.blend(tint, sig.tint_amount);
    let editor_fg = theme.editor_fg;

    let (selected_bg, selected_fg_pref) = if sig.inverted {
        (accent, tint)
    } else {
        (accent.blend(theme.editor_bg, 0.75), editor_fg)
    };

    let accent_fg = fit_text_color(if is_light { Rgb(0xffffff) } else { tint }, &[accent]);
    let surface_elevated = chrome.blend(editor_fg, 0.06);
    let selected_fg = fit_text_color(selected_fg_pref, &[selected_bg]);
    let fg_primary = fit_text_color(editor_fg, &[chrome, surface_elevated]);

    let (border_subtle, border_strong) = if sig.neutral_borders {
        (
            hsla(editor_fg.blend(tint, 0.86)),
            hsla(editor_fg.blend(tint, 0.72)),
        )
    } else {
        (
            hsla(accent.blend(tint, 0.84)),
            hsla(accent.blend(tint, 0.65)),
        )
    };

    UiTokens {
        is_light,
        canvas_bg: hsla(tint),
        chrome_bg: hsla(chrome),
        editor_bg: hsla(theme.editor_bg),
        surface_elevated: hsla(surface_elevated),
        input_bg: hsla(theme.palette_input_bg),
        hover_bg: hsla(chrome.blend(accent, 0.12)),
        active_bg: hsla(chrome.blend(accent, 0.22)),
        selected_bg: hsla(selected_bg),
        selected_fg: hsla(selected_fg),
        border_subtle,
        border_strong,
        accent: hsla(accent),
        accent_fg: hsla(accent_fg),
        fg_primary: hsla(fg_primary),
        fg_secondary: hsla(theme.sidebar_fg),
        fg_muted: hsla(theme.muted_fg),
        success: hsla(theme.success()),
        warning: hsla(theme.warning()),
        danger: hsla(theme.danger()),
        info: hsla(theme.info()),
        backdrop: black().alpha(if is_light { 0.3 } else { 0.6 }),
    }
}

/// Elevation shadow for overlays such as the palette and modals.
pub fn overlay_shadow(is_light: bool) -> Vec<BoxShadow> {
    let alpha = if is_light { 0.18 } else { 0.55 };
    vec![
        BoxShadow {
            color: black().alpha(alpha),
            offset: point(px(0.0), px(12.0)),
            blur_radius: px(32.0),
            spread_radius: px(-4.0),
            inset: false,
        },
        BoxShadow {
            color: black().alpha(alpha * 0.4),
            offset: point(px(0.0), px(2.0)),
            blur_radius: px(6.0),
            spread_radius: px(0.0),
            inset: false,
        },
    ]
}

/// Soft shadow for floating pane cards.
pub fn pane_shadow(is_light: bool) -> Vec<BoxShadow> {
    let alpha = if is_light { 0.10 } else { 0.35 };
    vec![BoxShadow {
        color: black().alpha(alpha),
        offset: point(px(0.0), px(2.0)),
        blur_radius: px(10.0),
        spread_radius: px(0.0),
        inset: false,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Rgba;

    /// Converts a GPUI color to `Rgb`, compositing translucent colors over
    /// `over` first. Channels are rounded back to 8 bits, so the values match
    /// the `Rgb` tokens that produced them.
    fn effective_rgb(color: Hsla, over: Hsla) -> Rgb {
        let fg = Rgba::from(color);
        let bg = Rgba::from(over);
        let a = fg.a.clamp(0.0, 1.0);
        let mix = |f: f32, b: f32| f * a + b * (1.0 - a);
        let ch = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u32;
        Rgb((ch(mix(fg.r, bg.r)) << 16) | (ch(mix(fg.g, bg.g)) << 8) | ch(mix(fg.b, bg.b)))
    }

    #[test]
    fn default_theme_names_match_spec_for_all_styles() {
        assert_eq!(UiStyle::ALL.len(), 14);
        let expected = [
            (UiStyle::LayeredAtelier, "Layered Atelier"),
            (UiStyle::FloatingPanes, "Floating Panes"),
            (UiStyle::QuietFocus, "Quiet Focus"),
            (UiStyle::FrostStudio, "Frost Studio"),
            (UiStyle::AgenticDeck, "Agentic Deck"),
            (UiStyle::CommandFirst, "Tokyo Night"),
            (UiStyle::TwinTower, "Catppuccin Mocha"),
            (UiStyle::ModularStudio, "GitHub Dark"),
            (UiStyle::CyberpunkNetrunner, "Cyberpunk Netrunner"),
            (UiStyle::OrbitalFuture, "Orbital Future"),
            (UiStyle::GhostInTheShell, "Section 9 (Ghost in the Shell)"),
            (UiStyle::MarathonRunner, "Marathon"),
            (UiStyle::FalloutPipBoy, "Fallout Pip-Boy"),
            (UiStyle::EvangelionNerv, "Evangelion NERV"),
        ];
        for (style, name) in expected {
            assert_eq!(style.default_theme_name(), name, "{style:?}");
        }
    }

    #[test]
    fn default_theme_names_resolve_to_builtin_themes() {
        for style in UiStyle::ALL {
            let name = style.default_theme_name();
            assert!(
                theme::Theme::find_by_name(name).is_some(),
                "{style:?}: '{name}' is not a built-in theme"
            );
        }
    }

    #[test]
    fn contrast_guarantees_hold_for_every_style_and_builtin_theme() {
        let mut checked = 0usize;
        for style in UiStyle::ALL {
            for theme in theme::Theme::all_builtin() {
                let t = UiTokens::resolve(&theme, *style);
                let label = format!("{style:?} x '{}'", theme.name);

                let ratio = accent_fg_ratio(&t);
                assert!(
                    ratio >= MIN_TEXT_CONTRAST,
                    "{label}: accent_fg vs accent = {ratio:.2}"
                );

                let selected_bg = effective_rgb(t.selected_bg, t.chrome_bg);
                let ratio = to_rgb(t.selected_fg).contrast_ratio(selected_bg);
                assert!(
                    ratio >= MIN_TEXT_CONTRAST,
                    "{label}: selected_fg vs selected_bg = {ratio:.2}"
                );

                let fg = to_rgb(t.fg_primary);
                let chrome = to_rgb(t.chrome_bg);
                let ratio = fg.contrast_ratio(chrome);
                assert!(
                    ratio >= MIN_TEXT_CONTRAST,
                    "{label}: fg_primary vs chrome_bg = {ratio:.2}"
                );
                let ratio = fg.contrast_ratio(to_rgb(t.surface_elevated));
                assert!(
                    ratio >= MIN_TEXT_CONTRAST,
                    "{label}: fg_primary vs surface_elevated = {ratio:.2}"
                );
                checked += 1;
            }
        }
        assert_eq!(
            checked,
            UiStyle::ALL.len() * theme::Theme::all_builtin().len()
        );
    }

    #[test]
    fn contrast_fg_for_reaches_aa_on_a_color_grid() {
        for r in (0..=255).step_by(17) {
            for g in (0..=255).step_by(17) {
                for b in (0..=255).step_by(17) {
                    let bg = Rgb((r << 16) | (g << 8) | b);
                    let fg = contrast_fg_for(bg);
                    assert!(
                        fg.contrast_ratio(bg) >= MIN_TEXT_CONTRAST,
                        "bg {:06x}: fg {:06x} ratio {:.2}",
                        bg.0,
                        fg.0,
                        fg.contrast_ratio(bg)
                    );
                }
            }
        }
    }

    fn to_rgb(color: Hsla) -> Rgb {
        effective_rgb(color, color)
    }

    fn accent_fg_ratio(t: &UiTokens) -> f32 {
        to_rgb(t.accent_fg).contrast_ratio(to_rgb(t.accent))
    }

    #[test]
    fn tactical_signature_styles_use_sharp_corners_and_mono_chrome() {
        let sharp_tactical = [
            UiStyle::CyberpunkNetrunner,
            UiStyle::GhostInTheShell,
            UiStyle::MarathonRunner,
            UiStyle::FalloutPipBoy,
            UiStyle::EvangelionNerv,
        ];
        for style in sharp_tactical {
            let m = style.metrics();
            assert_eq!(m.control_radius, 0.0, "{style:?} should have sharp control_radius");
            assert!(
                m.overlay_radius <= 2.0,
                "{style:?} overlay_radius should be <= 2.0, got {}",
                m.overlay_radius
            );
            assert!(m.mono_chrome, "{style:?} should enable mono_chrome");
        }
        assert!(
            UiStyle::OrbitalFuture.metrics().mono_chrome,
            "OrbitalFuture should enable mono_chrome"
        );
        assert!(
            !UiStyle::LayeredAtelier.metrics().mono_chrome,
            "LayeredAtelier should keep proportional chrome"
        );
    }

    #[test]
    fn signature_subtle_borders_stay_low_saturation_near_canvas() {
        let signature_styles = [
            UiStyle::CyberpunkNetrunner,
            UiStyle::OrbitalFuture,
            UiStyle::GhostInTheShell,
            UiStyle::MarathonRunner,
            UiStyle::FalloutPipBoy,
            UiStyle::EvangelionNerv,
        ];
        for style in signature_styles {
            let theme = theme::Theme::find_by_name(style.default_theme_name()).unwrap();
            let t = UiTokens::resolve(&theme, style);
            let canvas = Rgba::from(t.canvas_bg);
            let accent = Rgba::from(t.accent);
            let subtle = Rgba::from(t.border_subtle);
            let dist = |a: Rgba, b: Rgba| {
                (a.r - b.r).abs() + (a.g - b.g).abs() + (a.b - b.b).abs()
            };
            let accent_dist = dist(accent, canvas);
            let subtle_dist = dist(subtle, canvas);
            assert!(
                subtle_dist <= accent_dist * 0.25 + 0.02,
                "{style:?}: border_subtle too bright (subtle_dist={subtle_dist:.3}, accent_dist={accent_dist:.3})"
            );
        }
    }

    #[test]
    fn marathon_uses_neutral_borders_and_spacious_titlebar() {
        for &style in UiStyle::ALL {
            assert!(
                style.metrics().titlebar_height >= 34.0,
                "{style:?} titlebar_height should be >= 34.0 for breathing room"
            );
        }
        let theme = theme::Theme::find_by_name(UiStyle::MarathonRunner.default_theme_name()).unwrap();
        let t = UiTokens::resolve(&theme, UiStyle::MarathonRunner);
        for (label, color) in [("border_subtle", t.border_subtle), ("border_strong", t.border_strong)] {
            assert!(
                color.s <= 0.15,
                "Marathon {label} should be neutral gray, got saturation {:.2}",
                color.s
            );
        }
    }
}
