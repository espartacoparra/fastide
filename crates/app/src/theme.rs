use gpui::{rgb, Hsla};
use theme::Rgb;

/// Converts a pure `theme::Rgb` token into a GPUI `Hsla` color.
pub fn hsla(color: Rgb) -> Hsla {
    rgb(color.0).into()
}
