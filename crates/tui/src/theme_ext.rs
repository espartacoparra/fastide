//! Bridges `theme::Rgb` and `syntax::TokenKind` to `ratatui::style::Color`.

use ratatui::style::Color;
use syntax::TokenKind;
use theme::Rgb;

pub fn rgb(c: Rgb) -> Color {
    let v = c.0;
    Color::Rgb(
        ((v >> 16) & 0xff) as u8,
        ((v >> 8) & 0xff) as u8,
        (v & 0xff) as u8,
    )
}

pub fn rgb_u32(v: u32) -> Color {
    Color::Rgb(
        ((v >> 16) & 0xff) as u8,
        ((v >> 8) & 0xff) as u8,
        (v & 0xff) as u8,
    )
}

pub fn token_color(kind: TokenKind, is_light: bool) -> Color {
    if is_light {
        let v = match kind {
            TokenKind::Plain => 0x1e1e1e,
            TokenKind::Keyword => 0x0000ff,
            TokenKind::Type => 0x267f99,
            TokenKind::String => 0xa31515,
            TokenKind::Comment => 0x008000,
            TokenKind::Number => 0x098658,
            TokenKind::Function => 0x795e26,
            TokenKind::Attribute => 0xaf00db,
            TokenKind::Heading => 0x0000ff,
        };
        rgb_u32(v)
    } else {
        rgb_u32(kind.dark_plus_rgb())
    }
}

pub fn is_light_theme(t: &theme::Theme) -> bool {
    let v = t.editor_bg.0;
    let r = (v >> 16) & 0xff;
    let g = (v >> 8) & 0xff;
    let b = v & 0xff;
    (r * 299 + g * 587 + b * 114) / 1000 > 128
}
