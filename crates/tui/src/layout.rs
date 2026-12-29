//! Configurable workbench layout model and presets for `fastide-tui`,
//! matching the GUI workbench presets (`Classic`, `VS Code`, `Focus`,
//! `Right-Handed`, `Minimal`, `Custom`).

pub const MIN_SIDEBAR_WIDTH: u16 = 18;
pub const MAX_SIDEBAR_WIDTH: u16 = 60;
pub const DEFAULT_SIDEBAR_WIDTH: u16 = 28;

pub const MIN_TERMINAL_HEIGHT: u16 = 4;
pub const MAX_TERMINAL_HEIGHT: u16 = 30;
pub const DEFAULT_TERMINAL_HEIGHT: u16 = 12;

pub const MIN_TERMINAL_WIDTH: u16 = 24;
pub const MAX_TERMINAL_WIDTH: u16 = 80;
pub const DEFAULT_TERMINAL_WIDTH: u16 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelPosition {
    Left,
    Right,
    Hidden,
}

impl PanelPosition {
    pub fn as_str(self) -> &'static str {
        match self {
            PanelPosition::Left => "left",
            PanelPosition::Right => "right",
            PanelPosition::Hidden => "hidden",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "left" => Some(PanelPosition::Left),
            "right" => Some(PanelPosition::Right),
            "hidden" => Some(PanelPosition::Hidden),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PanelPosition::Left => "Left",
            PanelPosition::Right => "Right",
            PanelPosition::Hidden => "Hidden",
        }
    }

    pub fn next(self) -> Self {
        match self {
            PanelPosition::Left => PanelPosition::Right,
            PanelPosition::Right => PanelPosition::Hidden,
            PanelPosition::Hidden => PanelPosition::Left,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            PanelPosition::Left => PanelPosition::Hidden,
            PanelPosition::Right => PanelPosition::Left,
            PanelPosition::Hidden => PanelPosition::Right,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalPosition {
    Bottom,
    Right,
    Hidden,
}

impl TerminalPosition {
    pub fn as_str(self) -> &'static str {
        match self {
            TerminalPosition::Bottom => "bottom",
            TerminalPosition::Right => "right",
            TerminalPosition::Hidden => "hidden",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "bottom" => Some(TerminalPosition::Bottom),
            "right" => Some(TerminalPosition::Right),
            "hidden" => Some(TerminalPosition::Hidden),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TerminalPosition::Bottom => "Bottom",
            TerminalPosition::Right => "Right",
            TerminalPosition::Hidden => "Hidden",
        }
    }

    pub fn next(self) -> Self {
        match self {
            TerminalPosition::Bottom => TerminalPosition::Right,
            TerminalPosition::Right => TerminalPosition::Hidden,
            TerminalPosition::Hidden => TerminalPosition::Bottom,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            TerminalPosition::Bottom => TerminalPosition::Hidden,
            TerminalPosition::Right => TerminalPosition::Bottom,
            TerminalPosition::Hidden => TerminalPosition::Right,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuiLayoutPreset {
    Classic,
    VsCode,
    Focus,
    RightHand,
    Minimal,
    Custom,
}

impl TuiLayoutPreset {
    pub const SELECTABLE: [TuiLayoutPreset; 5] = [
        TuiLayoutPreset::Classic,
        TuiLayoutPreset::VsCode,
        TuiLayoutPreset::Focus,
        TuiLayoutPreset::RightHand,
        TuiLayoutPreset::Minimal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TuiLayoutPreset::Classic => "classic",
            TuiLayoutPreset::VsCode => "vscode",
            TuiLayoutPreset::Focus => "focus",
            TuiLayoutPreset::RightHand => "right_hand",
            TuiLayoutPreset::Minimal => "minimal",
            TuiLayoutPreset::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "classic" => Some(TuiLayoutPreset::Classic),
            "vscode" | "vs_code" | "vs-code" => Some(TuiLayoutPreset::VsCode),
            "focus" => Some(TuiLayoutPreset::Focus),
            "right_hand" | "right-hand" | "right" => Some(TuiLayoutPreset::RightHand),
            "minimal" => Some(TuiLayoutPreset::Minimal),
            "custom" => Some(TuiLayoutPreset::Custom),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TuiLayoutPreset::Classic => "Classic (Explorer Left · Git Right · Terminal Bottom)",
            TuiLayoutPreset::VsCode => "VS Code (Explorer Left · Terminal Bottom)",
            TuiLayoutPreset::Focus => "Focus (Explorer Left · Minimal Chrome)",
            TuiLayoutPreset::RightHand => {
                "Right-Handed (Git Left · Explorer Right · Terminal Bottom)"
            }
            TuiLayoutPreset::Minimal => "Minimal (Editor Only)",
            TuiLayoutPreset::Custom => "Custom",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            TuiLayoutPreset::Classic => "Classic",
            TuiLayoutPreset::VsCode => "VS Code",
            TuiLayoutPreset::Focus => "Focus",
            TuiLayoutPreset::RightHand => "Right-Handed",
            TuiLayoutPreset::Minimal => "Minimal",
            TuiLayoutPreset::Custom => "Custom",
        }
    }

    pub fn next_selectable(self) -> Self {
        let idx = Self::SELECTABLE.iter().position(|p| *p == self);
        match idx {
            Some(i) => Self::SELECTABLE[(i + 1) % Self::SELECTABLE.len()],
            None => Self::SELECTABLE[0],
        }
    }

    pub fn prev_selectable(self) -> Self {
        let idx = Self::SELECTABLE.iter().position(|p| *p == self);
        match idx {
            Some(0) => Self::SELECTABLE[Self::SELECTABLE.len() - 1],
            Some(i) => Self::SELECTABLE[i - 1],
            None => Self::SELECTABLE[Self::SELECTABLE.len() - 1],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TuiLayoutConfig {
    pub preset: TuiLayoutPreset,
    pub explorer: PanelPosition,
    pub git: PanelPosition,
    pub left_width: u16,
    pub right_width: u16,
    pub terminal_position: TerminalPosition,
    pub terminal_height: u16,
    pub terminal_width: u16,
    pub show_tab_bar: bool,
    pub show_status_bar: bool,
}

impl Default for TuiLayoutConfig {
    fn default() -> Self {
        Self::from_preset(TuiLayoutPreset::Classic)
    }
}

impl TuiLayoutConfig {
    pub fn from_preset(preset: TuiLayoutPreset) -> Self {
        match preset {
            TuiLayoutPreset::Classic | TuiLayoutPreset::Custom => Self {
                preset,
                explorer: PanelPosition::Left,
                git: PanelPosition::Right,
                left_width: DEFAULT_SIDEBAR_WIDTH,
                right_width: DEFAULT_SIDEBAR_WIDTH,
                terminal_position: TerminalPosition::Bottom,
                terminal_height: DEFAULT_TERMINAL_HEIGHT,
                terminal_width: DEFAULT_TERMINAL_WIDTH,
                show_tab_bar: true,
                show_status_bar: true,
            },
            TuiLayoutPreset::VsCode => Self {
                preset,
                explorer: PanelPosition::Left,
                git: PanelPosition::Hidden,
                left_width: DEFAULT_SIDEBAR_WIDTH,
                right_width: DEFAULT_SIDEBAR_WIDTH,
                terminal_position: TerminalPosition::Bottom,
                terminal_height: DEFAULT_TERMINAL_HEIGHT,
                terminal_width: DEFAULT_TERMINAL_WIDTH,
                show_tab_bar: true,
                show_status_bar: true,
            },
            TuiLayoutPreset::Focus => Self {
                preset,
                explorer: PanelPosition::Left,
                git: PanelPosition::Hidden,
                left_width: DEFAULT_SIDEBAR_WIDTH,
                right_width: DEFAULT_SIDEBAR_WIDTH,
                terminal_position: TerminalPosition::Hidden,
                terminal_height: DEFAULT_TERMINAL_HEIGHT,
                terminal_width: DEFAULT_TERMINAL_WIDTH,
                show_tab_bar: false,
                show_status_bar: true,
            },
            TuiLayoutPreset::RightHand => Self {
                preset,
                explorer: PanelPosition::Right,
                git: PanelPosition::Left,
                left_width: DEFAULT_SIDEBAR_WIDTH,
                right_width: DEFAULT_SIDEBAR_WIDTH,
                terminal_position: TerminalPosition::Bottom,
                terminal_height: DEFAULT_TERMINAL_HEIGHT,
                terminal_width: DEFAULT_TERMINAL_WIDTH,
                show_tab_bar: true,
                show_status_bar: true,
            },
            TuiLayoutPreset::Minimal => Self {
                preset,
                explorer: PanelPosition::Hidden,
                git: PanelPosition::Hidden,
                left_width: DEFAULT_SIDEBAR_WIDTH,
                right_width: DEFAULT_SIDEBAR_WIDTH,
                terminal_position: TerminalPosition::Hidden,
                terminal_height: DEFAULT_TERMINAL_HEIGHT,
                terminal_width: DEFAULT_TERMINAL_WIDTH,
                show_tab_bar: false,
                show_status_bar: false,
            },
        }
    }

    pub fn apply_preset(&mut self, preset: TuiLayoutPreset) {
        let mut next = Self::from_preset(preset);
        next.left_width = self.left_width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
        next.right_width = self.right_width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
        next.terminal_height = self
            .terminal_height
            .clamp(MIN_TERMINAL_HEIGHT, MAX_TERMINAL_HEIGHT);
        next.terminal_width = self
            .terminal_width
            .clamp(MIN_TERMINAL_WIDTH, MAX_TERMINAL_WIDTH);
        *self = next;
    }

    pub fn has_any_sidebar(&self) -> bool {
        self.explorer != PanelPosition::Hidden || self.git != PanelPosition::Hidden
    }

    pub fn set_explorer_position(&mut self, pos: PanelPosition) {
        self.explorer = pos;
        self.preset = TuiLayoutPreset::Custom;
    }

    pub fn set_git_position(&mut self, pos: PanelPosition) {
        self.git = pos;
        self.preset = TuiLayoutPreset::Custom;
    }

    pub fn set_left_width(&mut self, width: u16) {
        self.left_width = width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
    }

    pub fn set_right_width(&mut self, width: u16) {
        self.right_width = width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
    }

    pub fn adjust_left_width(&mut self, delta: i16) {
        let next = (self.left_width as i16 + delta)
            .clamp(MIN_SIDEBAR_WIDTH as i16, MAX_SIDEBAR_WIDTH as i16) as u16;
        self.left_width = next;
    }

    pub fn adjust_right_width(&mut self, delta: i16) {
        let next = (self.right_width as i16 + delta)
            .clamp(MIN_SIDEBAR_WIDTH as i16, MAX_SIDEBAR_WIDTH as i16) as u16;
        self.right_width = next;
    }

    #[allow(dead_code)]
    pub fn set_terminal_height(&mut self, height: u16) {
        self.terminal_height = height.clamp(MIN_TERMINAL_HEIGHT, MAX_TERMINAL_HEIGHT);
    }

    pub fn set_terminal_width(&mut self, width: u16) {
        self.terminal_width = width.clamp(MIN_TERMINAL_WIDTH, MAX_TERMINAL_WIDTH);
    }

    pub fn set_terminal_position(&mut self, pos: TerminalPosition) {
        self.terminal_position = pos;
        self.preset = TuiLayoutPreset::Custom;
    }

    pub fn adjust_terminal_size(&mut self, delta: i16) {
        match self.terminal_position {
            TerminalPosition::Right => {
                let next = (self.terminal_width as i16 + delta)
                    .clamp(MIN_TERMINAL_WIDTH as i16, MAX_TERMINAL_WIDTH as i16)
                    as u16;
                self.terminal_width = next;
            }
            TerminalPosition::Bottom | TerminalPosition::Hidden => {
                let next = (self.terminal_height as i16 + delta)
                    .clamp(MIN_TERMINAL_HEIGHT as i16, MAX_TERMINAL_HEIGHT as i16)
                    as u16;
                self.terminal_height = next;
            }
        }
    }

    pub fn toggle_tab_bar(&mut self) {
        self.show_tab_bar = !self.show_tab_bar;
        self.preset = TuiLayoutPreset::Custom;
    }

    pub fn toggle_status_bar(&mut self) {
        self.show_status_bar = !self.show_status_bar;
        self.preset = TuiLayoutPreset::Custom;
    }

    pub fn clamped(mut self) -> Self {
        self.left_width = self.left_width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
        self.right_width = self.right_width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
        self.terminal_height = self
            .terminal_height
            .clamp(MIN_TERMINAL_HEIGHT, MAX_TERMINAL_HEIGHT);
        self.terminal_width = self
            .terminal_width
            .clamp(MIN_TERMINAL_WIDTH, MAX_TERMINAL_WIDTH);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_match_gui_workbench_presets() {
        let classic = TuiLayoutConfig::from_preset(TuiLayoutPreset::Classic);
        assert_eq!(classic.explorer, PanelPosition::Left);
        assert_eq!(classic.git, PanelPosition::Right);
        assert_eq!(classic.terminal_position, TerminalPosition::Bottom);
        assert!(classic.show_tab_bar && classic.show_status_bar);

        let vscode = TuiLayoutConfig::from_preset(TuiLayoutPreset::VsCode);
        assert_eq!(vscode.explorer, PanelPosition::Left);
        assert_eq!(vscode.git, PanelPosition::Hidden);
        assert_eq!(vscode.terminal_position, TerminalPosition::Bottom);
        assert!(vscode.show_tab_bar && vscode.show_status_bar);

        let focus = TuiLayoutConfig::from_preset(TuiLayoutPreset::Focus);
        assert_eq!(focus.explorer, PanelPosition::Left);
        assert_eq!(focus.git, PanelPosition::Hidden);
        assert_eq!(focus.terminal_position, TerminalPosition::Hidden);
        assert!(!focus.show_tab_bar && focus.show_status_bar);

        let right = TuiLayoutConfig::from_preset(TuiLayoutPreset::RightHand);
        assert_eq!(right.explorer, PanelPosition::Right);
        assert_eq!(right.git, PanelPosition::Left);
        assert_eq!(right.terminal_position, TerminalPosition::Bottom);

        let minimal = TuiLayoutConfig::from_preset(TuiLayoutPreset::Minimal);
        assert_eq!(minimal.explorer, PanelPosition::Hidden);
        assert_eq!(minimal.git, PanelPosition::Hidden);
        assert_eq!(minimal.terminal_position, TerminalPosition::Hidden);
        assert!(!minimal.show_tab_bar && !minimal.show_status_bar);
    }

    #[test]
    fn parse_and_as_str_roundtrip_all_variants() {
        for pos in [
            PanelPosition::Left,
            PanelPosition::Right,
            PanelPosition::Hidden,
        ] {
            assert_eq!(PanelPosition::parse(pos.as_str()), Some(pos));
        }
        for pos in [
            TerminalPosition::Bottom,
            TerminalPosition::Right,
            TerminalPosition::Hidden,
        ] {
            assert_eq!(TerminalPosition::parse(pos.as_str()), Some(pos));
        }
        for preset in [
            TuiLayoutPreset::Classic,
            TuiLayoutPreset::VsCode,
            TuiLayoutPreset::Focus,
            TuiLayoutPreset::RightHand,
            TuiLayoutPreset::Minimal,
            TuiLayoutPreset::Custom,
        ] {
            assert_eq!(TuiLayoutPreset::parse(preset.as_str()), Some(preset));
        }
    }

    #[test]
    fn adjustments_clamp_bounds_independently() {
        let mut cfg = TuiLayoutConfig::default();
        cfg.adjust_left_width(-100);
        assert_eq!(cfg.left_width, MIN_SIDEBAR_WIDTH);
        assert_eq!(cfg.right_width, DEFAULT_SIDEBAR_WIDTH);

        cfg.adjust_right_width(200);
        assert_eq!(cfg.right_width, MAX_SIDEBAR_WIDTH);

        cfg.adjust_terminal_size(-100);
        assert_eq!(cfg.terminal_height, MIN_TERMINAL_HEIGHT);

        cfg.set_terminal_position(TerminalPosition::Right);
        assert_eq!(cfg.preset, TuiLayoutPreset::Custom);
        cfg.adjust_terminal_size(200);
        assert_eq!(cfg.terminal_width, MAX_TERMINAL_WIDTH);
    }
}
