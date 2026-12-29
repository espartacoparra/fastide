//! Workbench layout presets and interactive custom layout builder.

use gpui::{
    div, px, Context, CursorStyle, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Styled,
};

use super::Workbench;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelSlot {
    Left,
    Right,
    Hidden,
}

impl PanelSlot {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            PanelSlot::Left => "left",
            PanelSlot::Right => "right",
            PanelSlot::Hidden => "hidden",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "left" => Some(PanelSlot::Left),
            "right" => Some(PanelSlot::Right),
            "hidden" => Some(PanelSlot::Hidden),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalSlot {
    Top,
    Bottom,
    Right,
    Hidden,
}

impl TerminalSlot {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            TerminalSlot::Top => "top",
            TerminalSlot::Bottom => "bottom",
            TerminalSlot::Right => "right",
            TerminalSlot::Hidden => "hidden",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "top" => Some(TerminalSlot::Top),
            "bottom" => Some(TerminalSlot::Bottom),
            "right" => Some(TerminalSlot::Right),
            "hidden" => Some(TerminalSlot::Hidden),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum LayoutPreset {
    Classic,
    VsCode,
    Focus,
    RightHand,
    Minimal,
    CommandFirst,
    TwinTower,
    FocusCenter,
    RightCockpit,
    BottomDeck,
    Custom,
}

impl LayoutPreset {
    pub(super) const SELECTABLE: [LayoutPreset; 7] = [
        LayoutPreset::Classic,
        LayoutPreset::VsCode,
        LayoutPreset::RightHand,
        LayoutPreset::CommandFirst,
        LayoutPreset::TwinTower,
        LayoutPreset::FocusCenter,
        LayoutPreset::Minimal,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            LayoutPreset::Classic => "Classic (Explorer Left · Git Right · Terminal Bottom)",
            LayoutPreset::VsCode => "VS Code (Explorer Left · Terminal Bottom)",
            LayoutPreset::RightHand => "Right-Handed (Git Left · Explorer Right · Terminal Bottom)",
            LayoutPreset::CommandFirst => {
                "Command-First Inverted (Top Terminal Ribbon · Explorer Right · Floating Pill)"
            }
            LayoutPreset::TwinTower => {
                "Twin-Tower (Full-Height Right Terminal · Floating Split Dock)"
            }
            LayoutPreset::FocusCenter => {
                "Focus Center (Centered Editor Column · Floating Status Pill)"
            }
            LayoutPreset::Minimal => "Minimal (Full-Width Editor Only · Floating Status Pill)",
            LayoutPreset::Focus => "Focus (Centered Editor Column · Floating Status Pill)",
            LayoutPreset::RightCockpit => {
                "Right-Handed (Git Left · Explorer Right · Terminal Bottom)"
            }
            LayoutPreset::BottomDeck => "VS Code (Explorer Left · Terminal Bottom)",
            LayoutPreset::Custom => "Custom",
        }
    }

    pub(super) fn short_label(self) -> &'static str {
        match self {
            LayoutPreset::Classic => "Classic",
            LayoutPreset::VsCode => "VS Code",
            LayoutPreset::Focus => "Focus Center",
            LayoutPreset::RightHand => "Right-Handed",
            LayoutPreset::Minimal => "Minimal",
            LayoutPreset::CommandFirst => "Command-First",
            LayoutPreset::TwinTower => "Twin-Tower",
            LayoutPreset::FocusCenter => "Focus Center",
            LayoutPreset::RightCockpit => "Right-Handed",
            LayoutPreset::BottomDeck => "VS Code",
            LayoutPreset::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LayoutConfig {
    pub(super) preset: LayoutPreset,
    pub(super) explorer: PanelSlot,
    pub(super) git: PanelSlot,
    pub(super) terminal: TerminalSlot,
    pub(super) activity_bar: bool,
    pub(super) status_bar: bool,
    pub(super) centered_editor: bool,
    pub(super) floating_status_pill: bool,
    pub(super) floating_split_dock: bool,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self::from_preset(LayoutPreset::Classic)
    }
}

impl LayoutConfig {
    pub(super) fn from_preset(preset: LayoutPreset) -> Self {
        match preset {
            LayoutPreset::Classic => Self {
                preset,
                explorer: PanelSlot::Left,
                git: PanelSlot::Right,
                terminal: TerminalSlot::Bottom,
                activity_bar: true,
                status_bar: true,
                centered_editor: false,
                floating_status_pill: false,
                floating_split_dock: false,
            },
            LayoutPreset::VsCode => Self {
                preset,
                explorer: PanelSlot::Left,
                git: PanelSlot::Hidden,
                terminal: TerminalSlot::Bottom,
                activity_bar: true,
                status_bar: true,
                centered_editor: false,
                floating_status_pill: false,
                floating_split_dock: false,
            },
            LayoutPreset::RightHand => Self {
                preset,
                explorer: PanelSlot::Right,
                git: PanelSlot::Left,
                terminal: TerminalSlot::Bottom,
                activity_bar: true,
                status_bar: true,
                centered_editor: false,
                floating_status_pill: false,
                floating_split_dock: false,
            },
            LayoutPreset::Minimal => Self {
                preset,
                explorer: PanelSlot::Hidden,
                git: PanelSlot::Hidden,
                terminal: TerminalSlot::Hidden,
                activity_bar: false,
                status_bar: false,
                centered_editor: false,
                floating_status_pill: true,
                floating_split_dock: false,
            },
            LayoutPreset::CommandFirst => Self {
                preset,
                explorer: PanelSlot::Right,
                git: PanelSlot::Hidden,
                terminal: TerminalSlot::Top,
                activity_bar: false,
                status_bar: false,
                centered_editor: false,
                floating_status_pill: true,
                floating_split_dock: false,
            },
            LayoutPreset::TwinTower => Self {
                preset,
                explorer: PanelSlot::Hidden,
                git: PanelSlot::Hidden,
                terminal: TerminalSlot::Right,
                activity_bar: false,
                status_bar: false,
                centered_editor: false,
                floating_status_pill: true,
                floating_split_dock: true,
            },
            LayoutPreset::FocusCenter => Self {
                preset,
                explorer: PanelSlot::Hidden,
                git: PanelSlot::Hidden,
                terminal: TerminalSlot::Hidden,
                activity_bar: false,
                status_bar: false,
                centered_editor: true,
                floating_status_pill: true,
                floating_split_dock: false,
            },
            LayoutPreset::Focus => Self::from_preset(LayoutPreset::FocusCenter),
            LayoutPreset::RightCockpit => Self::from_preset(LayoutPreset::RightHand),
            LayoutPreset::BottomDeck => Self::from_preset(LayoutPreset::VsCode),
            LayoutPreset::Custom => Self::from_preset(LayoutPreset::Classic),
        }
    }
}

impl Workbench {
    pub(super) fn apply_layout_preset(&mut self, preset: LayoutPreset, cx: &mut Context<Self>) {
        self.layout = LayoutConfig::from_preset(preset);
        if matches!(
            self.layout.terminal,
            TerminalSlot::Top | TerminalSlot::Right
        ) {
            self.terminal_open = true;
        }
        self.sync_layout_visibility();
        self.save_session(cx);
        self.notice = Some(format!("Layout: {}", preset.short_label()));
        cx.notify();
    }

    pub(super) fn sync_layout_visibility(&mut self) {
        let prev_left = self.left_open;
        let prev_right = self.right_open;
        self.left_open =
            self.layout.explorer == PanelSlot::Left || self.layout.git == PanelSlot::Left;
        self.right_open = self.layout.explorer == PanelSlot::Right
            || self.layout.git == PanelSlot::Right
            || self.layout.terminal == TerminalSlot::Right;
        if self.layout.terminal == TerminalSlot::Hidden {
            self.terminal_open = false;
        }
        // Invalidate cached terminal bounds so the next spawn or sync recomputes
        // dimensions for the new layout instead of reusing a stale narrow width.
        if prev_left != self.left_open
            || prev_right != self.right_open
            || self.layout.terminal != TerminalSlot::Bottom
        {
            self.terminal_layout.set(None);
        }
    }

    pub(super) fn render_layout_customizer_modal(&self, cx: &Context<Self>) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let cfg = self.layout;

        let pill = |id: (&'static str, usize), label: &'static str, active: bool| {
            div()
                .id(id)
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(metrics.control_radius))
                .cursor(CursorStyle::PointingHand)
                .border_1()
                .border_color(if active {
                    tokens.accent
                } else {
                    tokens.border_subtle
                })
                .bg(if active {
                    tokens.selected_bg
                } else {
                    tokens.input_bg
                })
                .hover(move |s| if active { s } else { s.bg(tokens.hover_bg) })
                .text_size(px(12.0))
                .text_color(if active {
                    tokens.selected_fg
                } else {
                    tokens.fg_secondary
                })
                .child(label)
        };

        let mut presets_row = div().flex().flex_wrap().gap(px(6.0));
        for (idx, preset) in LayoutPreset::SELECTABLE.iter().copied().enumerate() {
            presets_row = presets_row.child(
                pill(
                    ("layout-preset", idx),
                    preset.short_label(),
                    cfg.preset == preset,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        cx.stop_propagation();
                        this.apply_layout_preset(preset, cx);
                    }),
                ),
            );
        }

        let panel_row = |title: &'static str,
                         key: &'static str,
                         current: PanelSlot,
                         on_select: fn(&mut Workbench, PanelSlot)| {
            let mut row = div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .py(px(4.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(tokens.fg_primary)
                        .child(title),
                );
            let mut btns = div().flex().items_center().gap(px(6.0));
            for (idx, (slot, lbl)) in [
                (PanelSlot::Left, "Left"),
                (PanelSlot::Right, "Right"),
                (PanelSlot::Hidden, "Hidden"),
            ]
            .into_iter()
            .enumerate()
            {
                btns = btns.child(pill((key, idx), lbl, current == slot).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        cx.stop_propagation();
                        this.layout.preset = LayoutPreset::Custom;
                        on_select(this, slot);
                        this.sync_layout_visibility();
                        this.save_session(cx);
                        cx.notify();
                    }),
                ));
            }
            row = row.child(btns);
            row
        };

        let mut term_btns = div().flex().items_center().gap(px(6.0));
        for (idx, (slot, lbl)) in [
            (TerminalSlot::Top, "Top"),
            (TerminalSlot::Bottom, "Bottom"),
            (TerminalSlot::Right, "Right"),
            (TerminalSlot::Hidden, "Hidden"),
        ]
        .into_iter()
        .enumerate()
        {
            term_btns = term_btns.child(
                pill(("layout-term", idx), lbl, cfg.terminal == slot).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, w, cx| {
                        cx.stop_propagation();
                        this.layout.preset = LayoutPreset::Custom;
                        this.layout.terminal = slot;
                        if slot != TerminalSlot::Hidden {
                            if this.terminals.is_empty() {
                                this.spawn_terminal_tab(w, cx);
                            } else {
                                this.terminal_open = true;
                            }
                        }
                        this.sync_layout_visibility();
                        this.save_session(cx);
                        cx.notify();
                    }),
                ),
            );
        }

        let toggle_row = |title: &'static str,
                          key: &'static str,
                          visible: bool,
                          on_toggle: fn(&mut Workbench, bool)| {
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .py(px(4.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(tokens.fg_primary)
                        .child(title),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(pill((key, 0), "Visible", visible).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, _w, cx| {
                                cx.stop_propagation();
                                this.layout.preset = LayoutPreset::Custom;
                                on_toggle(this, true);
                                this.save_session(cx);
                                cx.notify();
                            }),
                        ))
                        .child(pill((key, 1), "Hidden", !visible).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, _w, cx| {
                                cx.stop_propagation();
                                this.layout.preset = LayoutPreset::Custom;
                                on_toggle(this, false);
                                this.save_session(cx);
                                cx.notify();
                            }),
                        )),
                )
        };

        div()
            .id("layout-modal-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .bg(tokens.backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, w, cx| {
                    cx.stop_propagation();
                    this.layout_modal_open = false;
                    this.focus_active_editor(w, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("layout-modal")
                    .w(px(500.0))
                    .p(px(20.0))
                    .bg(tokens.surface_elevated)
                    .rounded(px(metrics.overlay_radius))
                    .border_1()
                    .border_color(tokens.border_strong)
                    .shadow(crate::theme::overlay_shadow(tokens.is_light))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .text_color(tokens.fg_primary)
                                    .child("Customize Workspace Layout"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(tokens.fg_muted)
                                    .child(cfg.preset.short_label()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(tokens.fg_muted)
                                    .child("PRESETS"),
                            )
                            .child(presets_row),
                    )
                    .child(div().h(px(1.0)).w_full().bg(tokens.border_subtle))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(tokens.fg_muted)
                                    .child("ARRANGE MODULES"),
                            )
                            .child(panel_row(
                                "Explorer & Search",
                                "layout-exp",
                                cfg.explorer,
                                |wb, slot| wb.layout.explorer = slot,
                            ))
                            .child(panel_row(
                                "Source Control (Git)",
                                "layout-git",
                                cfg.git,
                                |wb, slot| wb.layout.git = slot,
                            ))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .py(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .text_color(tokens.fg_primary)
                                            .child("Terminal"),
                                    )
                                    .child(term_btns),
                            )
                            .child(toggle_row(
                                "Activity Bar",
                                "layout-ab",
                                cfg.activity_bar,
                                |wb, v| wb.layout.activity_bar = v,
                            ))
                            .child(toggle_row(
                                "Status Bar",
                                "layout-sb",
                                cfg.status_bar,
                                |wb, v| wb.layout.status_bar = v,
                            ))
                            .child(toggle_row(
                                "Centered Editor",
                                "layout-center",
                                cfg.centered_editor,
                                |wb, v| wb.layout.centered_editor = v,
                            ))
                            .child(toggle_row(
                                "Floating Status Pill",
                                "layout-pill",
                                cfg.floating_status_pill,
                                |wb, v| wb.layout.floating_status_pill = v,
                            ))
                            .child(toggle_row(
                                "Floating Split Dock",
                                "layout-dock",
                                cfg.floating_split_dock,
                                |wb, v| wb.layout.floating_split_dock = v,
                            )),
                    )
                    .child(
                        div().pt(px(6.0)).flex().justify_end().child(
                            div()
                                .id("layout-modal-done")
                                .px(px(16.0))
                                .py(px(6.0))
                                .rounded(px(metrics.control_radius))
                                .cursor(CursorStyle::PointingHand)
                                .bg(tokens.accent)
                                .text_size(px(12.0))
                                .text_color(tokens.accent_fg)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _e, w, cx| {
                                        cx.stop_propagation();
                                        this.layout_modal_open = false;
                                        this.focus_active_editor(w, cx);
                                        cx.notify();
                                    }),
                                )
                                .child("Done"),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_configure_expected_slots() {
        let classic = LayoutConfig::from_preset(LayoutPreset::Classic);
        assert_eq!(classic.explorer, PanelSlot::Left);
        assert_eq!(classic.git, PanelSlot::Right);
        assert_eq!(classic.terminal, TerminalSlot::Bottom);

        let rh = LayoutConfig::from_preset(LayoutPreset::RightHand);
        assert_eq!(rh.explorer, PanelSlot::Right);
        assert_eq!(rh.git, PanelSlot::Left);

        let minimal = LayoutConfig::from_preset(LayoutPreset::Minimal);
        assert_eq!(minimal.explorer, PanelSlot::Hidden);
        assert_eq!(minimal.git, PanelSlot::Hidden);
        assert!(!minimal.activity_bar);
        assert!(!minimal.status_bar);
        let cf = LayoutConfig::from_preset(LayoutPreset::CommandFirst);
        assert_eq!(cf.explorer, PanelSlot::Right);
        assert_eq!(cf.terminal, TerminalSlot::Top);
        assert!(cf.floating_status_pill);
        assert!(!cf.status_bar);

        let tt = LayoutConfig::from_preset(LayoutPreset::TwinTower);
        assert_eq!(tt.terminal, TerminalSlot::Right);
        assert!(tt.floating_split_dock);

        let fc = LayoutConfig::from_preset(LayoutPreset::FocusCenter);
        assert!(fc.centered_editor);
        assert!(fc.floating_status_pill);
    }

    #[test]
    fn selectable_presets_are_distinct() {
        let configs: Vec<_> = LayoutPreset::SELECTABLE
            .iter()
            .copied()
            .map(|p| {
                let c = LayoutConfig::from_preset(p);
                (
                    c.explorer,
                    c.git,
                    c.terminal,
                    c.activity_bar,
                    c.status_bar,
                    c.centered_editor,
                    c.floating_status_pill,
                    c.floating_split_dock,
                )
            })
            .collect();
        for i in 0..configs.len() {
            for j in (i + 1)..configs.len() {
                assert_ne!(
                    configs[i], configs[j],
                    "presets {:?} and {:?} produce identical layouts",
                    LayoutPreset::SELECTABLE[i],
                    LayoutPreset::SELECTABLE[j]
                );
            }
        }
    }

    #[test]
    fn slot_roundtrip_parsing() {
        for s in [PanelSlot::Left, PanelSlot::Right, PanelSlot::Hidden] {
            assert_eq!(PanelSlot::parse(s.as_str()), Some(s));
        }
        for s in [
            TerminalSlot::Top,
            TerminalSlot::Bottom,
            TerminalSlot::Right,
            TerminalSlot::Hidden,
        ] {
            assert_eq!(TerminalSlot::parse(s.as_str()), Some(s));
        }
    }
}
