use gpui::{rgb, Hsla};

/// VSCode Dark+ palette for the Phase 2 editor view.
pub struct DarkPlus;

impl DarkPlus {
    pub fn editor_bg() -> Hsla {
        rgb(0x1e1e1e).into()
    }

    pub fn editor_fg() -> Hsla {
        rgb(0xd4d4d4).into()
    }

    pub fn gutter_bg() -> Hsla {
        rgb(0x1e1e1e).into()
    }

    pub fn gutter_border() -> Hsla {
        rgb(0x2b2b2b).into()
    }

    pub fn line_number() -> Hsla {
        rgb(0x858585).into()
    }

    pub fn line_number_active() -> Hsla {
        rgb(0xc6c6c6).into()
    }

    pub fn current_line_bg() -> Hsla {
        rgb(0x2a2d2e).into()
    }

    pub fn selection_bg() -> Hsla {
        rgb(0x264f78).into()
    }

    pub fn cursor() -> Hsla {
        rgb(0xaeafad).into()
    }

    pub fn ime_underline() -> Hsla {
        rgb(0xd4d4d4).into()
    }

    pub fn scrollbar_thumb() -> Hsla {
        rgb(0x424242).into()
    }

    pub fn status_bar_bg() -> Hsla {
        rgb(0x007acc).into()
    }

    pub fn status_bar_fg() -> Hsla {
        rgb(0xffffff).into()
    }
}
