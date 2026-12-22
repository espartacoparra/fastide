//! Interactive bilingual (EN / ES) startup tutorial overlay.
//!
//! Renders as a non-blocking floating guide card that repositions itself so the
//! highlighted IDE area remains unobstructed, listens for live command
//! executions (shortcuts, menus, or the built-in "Try it now" button), and
//! persists the user's "Don't show again" and language preferences to
//! `settings.json` on a background thread.

use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, AnyElement, Context, Hsla,
    InteractiveElement, IntoElement, MouseButton, ParentElement, PathBuilder, Styled,
};

use super::layout::PanelSlot;
use super::settings::Settings;
use super::{user_config_path, Workbench, ACTIVITY_BAR_WIDTH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TutorialLang {
    En,
    Es,
}

impl TutorialLang {
    pub(super) fn from_code(code: &str) -> Self {
        if code.trim().eq_ignore_ascii_case("es") {
            Self::Es
        } else {
            Self::En
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TutorialTarget {
    Workspace,
    LeftSidebar,
    TopCenter,
    BottomPanel,
    RightSidebar,
    ActivityBar,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct TutorialStep {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) id: &'static str,
    pub(super) target: TutorialTarget,
    pub(super) shortcut: Option<&'static str>,
    pub(super) try_command: Option<&'static str>,
    pub(super) match_commands: &'static [&'static str],
    pub(super) badge_en: &'static str,
    pub(super) badge_es: &'static str,
    pub(super) title_en: &'static str,
    pub(super) title_es: &'static str,
    pub(super) body_en: &'static str,
    pub(super) body_es: &'static str,
    pub(super) hint_en: &'static str,
    pub(super) hint_es: &'static str,
    pub(super) try_label_en: &'static str,
    pub(super) try_label_es: &'static str,
}

impl TutorialStep {
    pub(super) fn badge(&self, lang: TutorialLang) -> &'static str {
        match lang {
            TutorialLang::En => self.badge_en,
            TutorialLang::Es => self.badge_es,
        }
    }

    pub(super) fn title(&self, lang: TutorialLang) -> &'static str {
        match lang {
            TutorialLang::En => self.title_en,
            TutorialLang::Es => self.title_es,
        }
    }

    pub(super) fn body(&self, lang: TutorialLang) -> &'static str {
        match lang {
            TutorialLang::En => self.body_en,
            TutorialLang::Es => self.body_es,
        }
    }

    pub(super) fn hint(&self, lang: TutorialLang) -> &'static str {
        match lang {
            TutorialLang::En => self.hint_en,
            TutorialLang::Es => self.hint_es,
        }
    }

    pub(super) fn try_label(&self, lang: TutorialLang) -> &'static str {
        match lang {
            TutorialLang::En => self.try_label_en,
            TutorialLang::Es => self.try_label_es,
        }
    }

    pub(super) fn matches_command(&self, cmd_id: &str) -> bool {
        self.match_commands.contains(&cmd_id)
    }
}

#[cfg(target_os = "macos")]
const MOD_KEY: &str = "Cmd";
#[cfg(not(target_os = "macos"))]
const MOD_KEY: &str = "Ctrl";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ArrowSide {
    None,
    Left,
    Right,
    Top,
    Bottom,
}

impl TutorialTarget {
    pub(super) fn arrow_side(self) -> ArrowSide {
        match self {
            Self::Workspace => ArrowSide::None,
            Self::LeftSidebar | Self::ActivityBar => ArrowSide::Left,
            Self::TopCenter => ArrowSide::Top,
            Self::BottomPanel => ArrowSide::Bottom,
            Self::RightSidebar => ArrowSide::Right,
        }
    }
}

fn render_popover_arrow(side: ArrowSide, fill: Hsla, border: Hsla) -> AnyElement {
    let (w, h) = match side {
        ArrowSide::Left | ArrowSide::Right => (12.0_f32, 24.0_f32),
        ArrowSide::Top | ArrowSide::Bottom => (24.0_f32, 12.0_f32),
        ArrowSide::None => return div().into_any_element(),
    };

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _cx| {
            let l = bounds.origin.x;
            let t = bounds.origin.y;
            let r = l + bounds.size.width;
            let b = t + bounds.size.height;
            let mx = l + bounds.size.width * 0.5;
            let my = t + bounds.size.height * 0.5;

            let (p0, tip, p1) = match side {
                ArrowSide::Left => (point(r, t + px(1.0)), point(l + px(1.0), my), point(r, b - px(1.0))),
                ArrowSide::Right => (point(l, t + px(1.0)), point(r - px(1.0), my), point(l, b - px(1.0))),
                ArrowSide::Top => (point(l + px(1.0), b), point(mx, t + px(1.0)), point(r - px(1.0), b)),
                ArrowSide::Bottom => (point(l + px(1.0), t), point(mx, b - px(1.0)), point(r - px(1.0), t)),
                ArrowSide::None => return,
            };

            let mut fill_path = PathBuilder::fill();
            fill_path.move_to(p0);
            fill_path.line_to(tip);
            fill_path.line_to(p1);
            fill_path.close();
            if let Ok(path) = fill_path.build() {
                window.paint_path(path, fill);
            }

            let mut stroke_path = PathBuilder::stroke(px(1.5));
            stroke_path.move_to(p0);
            stroke_path.line_to(tip);
            stroke_path.line_to(p1);
            if let Ok(path) = stroke_path.build() {
                window.paint_path(path, border);
            }
        },
    )
    .w(px(w))
    .h(px(h))
    .flex_shrink_0()
    .into_any_element()
}

fn format_shortcuts(template: &str) -> Vec<String> {
    template
        .split('/')
        .map(|part| part.trim().replace("{m}", MOD_KEY))
        .filter(|part| !part.is_empty())
        .collect()
}

pub(super) const TUTORIAL_STEPS: &[TutorialStep] = &[
    TutorialStep {
        id: "welcome",
        target: TutorialTarget::Workspace,
        shortcut: None,
        try_command: None,
        match_commands: &[],
        badge_en: "Getting Started",
        badge_es: "Primeros Pasos",
        title_en: "Welcome to fastIde",
        title_es: "Bienvenido a fastIde",
        body_en: "A native, keyboard-first code editor built for speed. This interactive guide stays out of your way so you can try shortcuts live — and toggling EN / ES above switches the entire IDE language too!",
        body_es: "Un editor nativo y rápido orientado al teclado. Esta guía interactiva no bloquea el IDE para que pruebes atajos en vivo — ¡y el botón EN / ES de arriba cambia el idioma de todo el IDE!",
        hint_en: "Switch EN / ES anytime above or via File → Preferences: Display Language. Reopen this tour from Help → Start Interactive Tutorial.",
        hint_es: "Cambia entre EN / ES arriba o desde Archivo → Preferencias: Idioma de la interfaz. Vuelve a abrir esta guía en Ayuda → Iniciar tutorial interactivo.",
        try_label_en: "",
        try_label_es: "",
    },
    TutorialStep {
        id: "explorer",
        target: TutorialTarget::LeftSidebar,
        shortcut: Some("{m}+B / {m}+Shift+E"),
        try_command: Some("workbench.view.explorer"),
        match_commands: &[
            "workbench.view.explorer",
            "workbench.action.toggleSidebarVisibility",
            "workbench.action.files.openFolder",
        ],
        badge_en: "Left Sidebar",
        badge_es: "Panel Izquierdo",
        title_en: "Browse Your Workspace",
        title_es: "Explora tu Proyecto",
        body_en: "Use the File Explorer on the left to open folders, navigate files, or create and rename items without leaving the keyboard.",
        body_es: "Usa el Explorador de Archivos a la izquierda para abrir carpetas, navegar archivos o crear y renombrar elementos fácilmente.",
        hint_en: "Press the shortcut or click below to focus the Explorer.",
        hint_es: "Presiona el atajo o haz clic abajo para abrir el Explorador.",
        try_label_en: "Open Explorer",
        try_label_es: "Abrir Explorador",
    },
    TutorialStep {
        id: "quick_open",
        target: TutorialTarget::TopCenter,
        shortcut: Some("{m}+P"),
        try_command: Some("workbench.action.quickOpen"),
        match_commands: &["workbench.action.quickOpen"],
        badge_en: "Fast Navigation",
        badge_es: "Navegación Rápida",
        title_en: "Jump to Any File Instantly",
        title_es: "Salta a Cualquier Archivo",
        body_en: "Quick Open fuzzy-searches every file in your workspace so you can switch context in a couple of keystrokes.",
        body_es: "Apertura Rápida busca archivos de forma difusa en todo tu proyecto para cambiar de archivo en segundos.",
        hint_en: "Try pressing the shortcut (press Esc when done) or click below.",
        hint_es: "Prueba el atajo (pulsa Esc al terminar) o haz clic abajo.",
        try_label_en: "Try Quick Open",
        try_label_es: "Probar Apertura Rápida",
    },
    TutorialStep {
        id: "command_palette",
        target: TutorialTarget::TopCenter,
        shortcut: Some("{m}+Shift+P / F1"),
        try_command: Some("workbench.action.showCommands"),
        match_commands: &[
            "workbench.action.showCommands",
            "workbench.action.selectLanguage",
        ],
        badge_en: "Command Center",
        badge_es: "Centro de Comandos",
        title_en: "Run Anything & Customize Language",
        title_es: "Paleta de Comandos e Idioma",
        body_en: "Every IDE action lives here: switch color themes, change UI style, switch Display Language (EN/ES), open settings.json, or split the editor.",
        body_es: "Todas las acciones del IDE están aquí: cambiar tema, estilo visual, idioma de la interfaz (EN/ES), abrir settings.json o dividir el editor.",
        hint_en: "Open the Command Palette to complete this step.",
        hint_es: "Abre la Paleta de Comandos para completar este paso.",
        try_label_en: "Open Command Palette",
        try_label_es: "Abrir Paleta",
    },
    TutorialStep {
        id: "minimap_and_peek",
        target: TutorialTarget::Workspace,
        shortcut: None,
        try_command: None,
        match_commands: &[],
        badge_en: "Editor Superpowers",
        badge_es: "Editor y Minimap",
        title_en: "Clickable Minimap & Inline Diff Peek",
        title_es: "Minimap Clickeable y Diff Peek en Vivo",
        body_en: "Click or drag the right-side code minimap to jump anywhere and spot Git changes at a glance. Click any colored bar in the left line gutter to peek at the previous code before a change or deletion — and revert in one click.",
        body_es: "Haz clic o arrastra el minimap lateral derecho para navegar y ver tus cambios Git al instante. Haz clic en cualquier barra de color del margen izquierdo para ver el código anterior al cambio o eliminación y revertirlo en un clic.",
        hint_en: "Tip: Press Esc or click outside to close an inline Diff Peek card.",
        hint_es: "Consejo: Pulsa Esc o haz clic fuera para cerrar la tarjeta de Diff Peek.",
        try_label_en: "",
        try_label_es: "",
    },
    TutorialStep {
        id: "terminal",
        target: TutorialTarget::BottomPanel,
        shortcut: Some("{m}+T / {m}+Shift+B / {m}+`"),
        try_command: Some("workbench.action.terminal.launch"),
        match_commands: &[
            "workbench.action.terminal.launch",
            "workbench.action.terminal.new",
            "workbench.action.terminal.switch",
            "workbench.action.terminal.toggleTerminal",
            "workbench.action.togglePanel",
        ],
        badge_en: "Bottom Panel",
        badge_es: "Panel Inferior",
        title_en: "Named Terminals per Workspace",
        title_es: "Terminales con Nombre por Workspace",
        body_en: "Press Ctrl+T to pick a workspace and name your new terminal right away, Ctrl+Shift+T for a quick new terminal, Ctrl+Shift+B to switch between open terminals and agents, or Ctrl+` to show/hide the panel.",
        body_es: "Pulsa Ctrl+T para elegir el workspace y darle nombre a tu terminal al instante, Ctrl+Shift+T para abrir una nueva terminal, Ctrl+Shift+B para cambiar entre terminales y agentes abiertos o Ctrl+` para mostrar/ocultar el panel.",
        hint_en: "Try opening a named terminal live to complete this step.",
        hint_es: "Prueba abrir una terminal con nombre para completar este paso.",
        try_label_en: "Launch Terminal (Ctrl+T)",
        try_label_es: "Abrir Terminal (Ctrl+T)",
    },
    TutorialStep {
        id: "git",
        target: TutorialTarget::RightSidebar,
        shortcut: Some("{m}+Shift+G / {m}+Alt+B"),
        try_command: Some("workbench.view.scm"),
        match_commands: &[
            "workbench.view.scm",
            "workbench.action.toggleAuxiliaryBar",
        ],
        badge_en: "Right Sidebar",
        badge_es: "Panel Derecho",
        title_en: "Source Control, Diffs & Closed Repos",
        title_es: "Git, Diffs y Repositorios Cerrados",
        body_en: "Inspect side-by-side diffs, save with Ctrl+S without losing your scroll position, jump straight to the file with Open File, and reopen any closed workspace repository from the top of Source Control.",
        body_es: "Revisa diffs lado a lado, guarda con Ctrl+S sin perder tu posición, salta al archivo con Abrir archivo y vuelve a abrir cualquier repositorio cerrado desde la parte superior del panel.",
        hint_en: "Open the Source Control sidebar to try it out.",
        hint_es: "Abre el panel de Control de Versiones para probarlo.",
        try_label_en: "Open Git Panel",
        try_label_es: "Abrir Panel Git",
    },
    TutorialStep {
        id: "agents_and_layout",
        target: TutorialTarget::ActivityBar,
        shortcut: Some("{m}+J / {m}+Shift+L / {m}+Shift+B / {m}+Shift+W"),
        try_command: Some("agents.launch"),
        match_commands: &[
            "agents.launch",
            "workbench.view.agents",
            "workbench.action.terminal.switch",
            "workbench.action.workspace.switch",
            "workbench.action.customizeLayout",
        ],
        badge_en: "Agents & Finish",
        badge_es: "Agentes y Fin",
        title_en: "AI Agents & Workspace Layout",
        title_es: "Agentes IA y Diseño del Espacio",
        body_en: "Press Ctrl+J to choose a workspace, pick your AI agent (Pi, OpenCode, Claude, Codex, Agy), and name its session. Press Ctrl+Shift+L anytime to show or hide the Agents panel, Ctrl+Shift+B to jump between open terminals and agents, and Ctrl+Shift+W to switch workspaces.",
        body_es: "Pulsa Ctrl+J para elegir el workspace, el agente IA (Pi, OpenCode, Claude, Codex, Agy) y darle nombre. Pulsa Ctrl+Shift+L para mostrar u ocultar la sección de Agentes, Ctrl+Shift+B para saltar entre terminales y agentes abiertos y Ctrl+Shift+W para cambiar de workspace.",
        hint_en: "Try launching an agent, or click Finish when you're ready to code.",
        hint_es: "Prueba abrir un agente o haz clic en Finalizar para empezar a programar.",
        try_label_en: "Launch Agent (Ctrl+J)",
        try_label_es: "Abrir Agente (Ctrl+J)",
    },
];

#[derive(Debug, Clone)]
pub(super) struct TutorialState {
    pub(super) step: usize,
    pub(super) lang: TutorialLang,
    pub(super) dont_show_again: bool,
    pub(super) completed_steps: Vec<bool>,
}

impl TutorialState {
    pub(super) fn new(lang: TutorialLang, dont_show_again: bool) -> Self {
        Self {
            step: 0,
            lang,
            dont_show_again,
            completed_steps: vec![false; TUTORIAL_STEPS.len()],
        }
    }

    pub(super) fn total(&self) -> usize {
        TUTORIAL_STEPS.len()
    }

    pub(super) fn current(&self) -> &'static TutorialStep {
        &TUTORIAL_STEPS[self.step.min(TUTORIAL_STEPS.len() - 1)]
    }

    pub(super) fn is_first(&self) -> bool {
        self.step == 0
    }

    pub(super) fn is_last(&self) -> bool {
        self.step + 1 >= TUTORIAL_STEPS.len()
    }

    pub(super) fn is_current_completed(&self) -> bool {
        self.completed_steps.get(self.step).copied().unwrap_or(false)
    }

    pub(super) fn next(&mut self) -> bool {
        if self.step + 1 < TUTORIAL_STEPS.len() {
            self.step += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn prev(&mut self) -> bool {
        if self.step > 0 {
            self.step -= 1;
            true
        } else {
            false
        }
    }

    pub(super) fn go_to(&mut self, index: usize) {
        if index < TUTORIAL_STEPS.len() {
            self.step = index;
        }
    }

    pub(super) fn set_lang(&mut self, lang: TutorialLang) {
        self.lang = lang;
    }

    /// Marks the current step completed if `cmd_id` matches its interactive target.
    pub(super) fn record_command(&mut self, cmd_id: &str) -> bool {
        if self.current().matches_command(cmd_id) {
            if let Some(slot) = self.completed_steps.get_mut(self.step) {
                if !*slot {
                    *slot = true;
                    return true;
                }
            }
        }
        false
    }
}

impl Workbench {
    pub(super) fn open_tutorial(&mut self, cx: &mut Context<Self>) {
        let lang = TutorialLang::from_code(&self.settings.tutorial_language);
        let dont_show = !self.settings.show_welcome_tutorial;
        self.tutorial = Some(TutorialState::new(lang, dont_show));
        cx.notify();
    }

    pub(super) fn close_tutorial(&mut self, finished: bool, cx: &mut Context<Self>) {
        let suppress = self
            .tutorial
            .as_ref()
            .is_some_and(|t| t.dont_show_again || finished);
        self.tutorial = None;
        if suppress && self.settings.show_welcome_tutorial {
            self.persist_tutorial_preference(false, cx);
        }
        cx.notify();
    }

    pub(super) fn notify_tutorial_command(&mut self, cmd_id: &str) {
        if let Some(tutorial) = &mut self.tutorial {
            tutorial.record_command(cmd_id);
        }
    }

    pub(super) fn persist_tutorial_preference(
        &mut self,
        show_on_startup: bool,
        cx: &mut Context<Self>,
    ) {
        self.settings.show_welcome_tutorial = show_on_startup;
        if let Some(path) = user_config_path("settings.json") {
            cx.background_executor()
                .spawn(async move {
                    Settings::persist_show_welcome_tutorial(&path, show_on_startup);
                })
                .detach();
        }
    }

    pub(super) fn render_tutorial_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(tutorial) = &self.tutorial else {
            return div().into_any_element();
        };
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let lang = tutorial.lang;
        let step = tutorial.current();
        let total = tutorial.total();
        let current_idx = tutorial.step;
        let is_completed = tutorial.is_current_completed();
        let is_first = tutorial.is_first();
        let is_last = tutorial.is_last();
        let dont_show = tutorial.dont_show_again;

        let step_counter = match lang {
            TutorialLang::En => format!("Step {} of {}", current_idx + 1, total),
            TutorialLang::Es => format!("Paso {} de {}", current_idx + 1, total),
        };
        let skip_label = match lang {
            TutorialLang::En => "Skip",
            TutorialLang::Es => "Saltar",
        };
        let back_label = match lang {
            TutorialLang::En => "Back",
            TutorialLang::Es => "Atrás",
        };
        let next_label = match (lang, is_last) {
            (TutorialLang::En, false) => "Next →",
            (TutorialLang::En, true) => "Finish",
            (TutorialLang::Es, false) => "Siguiente →",
            (TutorialLang::Es, true) => "Finalizar",
        };
        let dont_show_label = match lang {
            TutorialLang::En => "Don't show on startup",
            TutorialLang::Es => "No mostrar al inicio",
        };
        let completed_label = match lang {
            TutorialLang::En => "✓ Done! Ready for next step",
            TutorialLang::Es => "✓ ¡Listo! Puedes avanzar",
        };
        let shortcut_heading = match lang {
            TutorialLang::En => "Shortcut:",
            TutorialLang::Es => "Atajo:",
        };

        let card_width = 400.0_f32;
        let inner_width = card_width - 32.0;
        let progress_width = inner_width * ((current_idx + 1) as f32 / total as f32);

        // Step dots row
        let mut dots = div().flex().items_center().gap(px(5.0));
        for idx in 0..total {
            let dot_done = tutorial.completed_steps.get(idx).copied().unwrap_or(false);
            let is_active = idx == current_idx;
            let dot_bg = if is_active {
                tokens.accent
            } else if dot_done {
                tokens.success
            } else {
                tokens.border_strong
            };
            dots = dots.child(
                div()
                    .id(("tutorial-dot", idx))
                    .h(px(6.0))
                    .w(px(if is_active { 18.0 } else { 6.0 }))
                    .rounded(px(3.0))
                    .bg(dot_bg)
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            cx.stop_propagation();
                            if let Some(tut) = &mut this.tutorial {
                                tut.go_to(idx);
                            }
                            cx.notify();
                        }),
                    ),
            );
        }

        // Language switcher pill (EN | ES)
        let lang_switch = div()
            .flex()
            .items_center()
            .rounded(px(4.0))
            .bg(tokens.input_bg)
            .border_1()
            .border_color(tokens.border_subtle)
            .overflow_hidden()
            .child(
                div()
                    .id("tutorial-lang-en")
                    .px(px(6.0))
                    .py(px(2.0))
                    .text_size(px(10.0))
                    .cursor_pointer()
                    .when(lang == TutorialLang::En, |d| {
                        d.bg(tokens.accent).text_color(tokens.accent_fg)
                    })
                    .when(lang != TutorialLang::En, |d| {
                        d.text_color(tokens.fg_muted)
                            .hover(|s| s.bg(tokens.hover_bg).text_color(tokens.fg_primary))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, _w, cx| {
                            cx.stop_propagation();
                            this.set_ui_language(crate::i18n::UiLang::En, cx);
                        }),
                    )
                    .child("EN"),
            )
            .child(
                div()
                    .id("tutorial-lang-es")
                    .px(px(6.0))
                    .py(px(2.0))
                    .text_size(px(10.0))
                    .cursor_pointer()
                    .when(lang == TutorialLang::Es, |d| {
                        d.bg(tokens.accent).text_color(tokens.accent_fg)
                    })
                    .when(lang != TutorialLang::Es, |d| {
                        d.text_color(tokens.fg_muted)
                            .hover(|s| s.bg(tokens.hover_bg).text_color(tokens.fg_primary))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, _w, cx| {
                            cx.stop_propagation();
                            this.set_ui_language(crate::i18n::UiLang::Es, cx);
                        }),
                    )
                    .child("ES"),
            );

        // Interactive action section (when the step has a command or shortcut)
        let action_box = if step.try_command.is_some() || step.shortcut.is_some() {
            let try_cmd = step.try_command;
            let try_label = step.try_label(lang);
            let shortcut_pills = step.shortcut.map(format_shortcuts).unwrap_or_default();
            let status_text = if is_completed {
                completed_label
            } else {
                step.hint(lang)
            };
            let status_color = if is_completed {
                tokens.success
            } else {
                tokens.fg_muted
            };

            let mut shortcut_row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(tokens.fg_muted)
                        .child(shortcut_heading),
                );
            for sc in shortcut_pills {
                shortcut_row = shortcut_row.child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(tokens.surface_elevated)
                        .border_1()
                        .border_color(tokens.border_strong)
                        .text_size(px(11.0))
                        .text_color(tokens.fg_primary)
                        .child(sc),
                );
            }

            Some(
                div()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(6.0))
                    .bg(tokens.input_bg)
                    .border_1()
                    .border_color(if is_completed {
                        tokens.success
                    } else {
                        tokens.border_subtle
                    })
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .text_color(status_color)
                            .child(status_text),
                    )
                    .when(step.shortcut.is_some(), |d| d.child(shortcut_row))
                    .when_some(try_cmd, |d, cmd_id| {
                        d.child(
                            div()
                                .id("tutorial-try-action")
                                .w_full()
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(4.0))
                                .bg(if is_completed {
                                    tokens.active_bg
                                } else {
                                    tokens.selected_bg
                                })
                                .border_1()
                                .border_color(if is_completed {
                                    tokens.border_subtle
                                } else {
                                    tokens.accent
                                })
                                .text_size(px(12.0))
                                .text_color(if is_completed {
                                    tokens.fg_primary
                                } else {
                                    tokens.selected_fg
                                })
                                .cursor_pointer()
                                .hover(|s| s.bg(tokens.hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _e, w, cx| {
                                        cx.stop_propagation();
                                        this.execute_command(cmd_id, w, cx);
                                        cx.notify();
                                    }),
                                )
                                .child(try_label),
                        )
                    }),
            )
        } else {
            Some(
                div()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(6.0))
                    .bg(tokens.input_bg)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .text_size(px(11.5))
                    .text_color(tokens.fg_muted)
                    .child(step.hint(lang)),
            )
        };

        // Checkbox: "Don't show on startup"
        let dont_show_checkbox = div()
            .id("tutorial-dont-show")
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| {
                    cx.stop_propagation();
                    let next_dont_show = if let Some(tut) = &mut this.tutorial {
                        tut.dont_show_again = !tut.dont_show_again;
                        tut.dont_show_again
                    } else {
                        return;
                    };
                    this.persist_tutorial_preference(!next_dont_show, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(14.0))
                    .h(px(14.0))
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(if dont_show {
                        tokens.accent
                    } else {
                        tokens.border_strong
                    })
                    .bg(if dont_show {
                        tokens.accent
                    } else {
                        tokens.input_bg
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.0))
                    .text_color(tokens.accent_fg)
                    .child(if dont_show { "✓" } else { "" }),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(tokens.fg_secondary)
                    .child(dont_show_label),
            );

        // Card container
        let effective_arrow_side = match step.target {
            TutorialTarget::RightSidebar if self.layout.git == PanelSlot::Left => ArrowSide::Left,
            _ => step.target.arrow_side(),
        };
        let badge_glyph = match effective_arrow_side {
            ArrowSide::None => "",
            ArrowSide::Left => "← ",
            ArrowSide::Right => "→ ",
            ArrowSide::Top => "↑ ",
            ArrowSide::Bottom => "↓ ",
        };
        let badge_text = format!("{}{}", badge_glyph, step.badge(lang));
        let card = div()
            .id("tutorial-floating-card")
            .w(px(card_width))
            .bg(tokens.surface_elevated)
            .rounded(px(metrics.overlay_radius))
            .border_1()
            .border_color(tokens.accent)
            .shadow(crate::theme::overlay_shadow(tokens.is_light))
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, _e, _w, cx| {
                    cx.stop_propagation();
                }),
            )
            // Card content
            .child(
                div()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    // Inset rounded progress bar
                    .child(
                        div()
                            .h(px(4.0))
                            .w_full()
                            .rounded(px(2.0))
                            .bg(tokens.border_subtle)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(px(progress_width))
                                    .rounded(px(2.0))
                                    .bg(tokens.accent),
                            ),
                    )
                    // Header row: step counter, area badge, language toggle, close button
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .bg(tokens.selected_bg)
                                            .text_size(px(10.5))
                                            .text_color(tokens.selected_fg)
                                            .child(badge_text),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(tokens.fg_muted)
                                            .child(step_counter),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(lang_switch)
                                    .child(
                                        div()
                                            .id("tutorial-close-btn")
                                            .w(px(20.0))
                                            .h(px(20.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(12.0))
                                            .text_color(tokens.fg_muted)
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(tokens.hover_bg)
                                                    .text_color(tokens.fg_primary)
                                            })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _e, _w, cx| {
                                                    cx.stop_propagation();
                                                    this.close_tutorial(false, cx);
                                                }),
                                            )
                                            .child("×"),
                                    ),
                            ),
                    )
                    // Title
                    .child(
                        div()
                            .text_size(px(15.0))
                            .text_color(tokens.fg_primary)
                            .child(step.title(lang)),
                    )
                    // Body copy
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(tokens.fg_secondary)
                            .child(step.body(lang)),
                    )
                    // Interactive box
                    .when_some(action_box, |d, box_el| d.child(box_el))
                    // Step dots
                    .child(div().pt(px(2.0)).flex().items_center().child(dots))
                    // Divider
                    .child(div().h(px(1.0)).w_full().bg(tokens.border_subtle))
                    // Footer: Don't show checkbox + Skip / Back / Next
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(dont_show_checkbox)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("tutorial-skip-btn")
                                            .px(px(8.0))
                                            .py(px(4.0))
                                            .rounded(px(4.0))
                                            .text_size(px(11.5))
                                            .text_color(tokens.fg_muted)
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(tokens.hover_bg)
                                                    .text_color(tokens.fg_primary)
                                            })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _e, _w, cx| {
                                                    cx.stop_propagation();
                                                    this.close_tutorial(false, cx);
                                                }),
                                            )
                                            .child(skip_label),
                                    )
                                    .when(!is_first, |d| {
                                        d.child(
                                            div()
                                                .id("tutorial-back-btn")
                                                .px(px(8.0))
                                                .py(px(4.0))
                                                .rounded(px(4.0))
                                                .bg(tokens.input_bg)
                                                .border_1()
                                                .border_color(tokens.border_subtle)
                                                .text_size(px(11.5))
                                                .text_color(tokens.fg_primary)
                                                .cursor_pointer()
                                                .hover(|s| s.bg(tokens.hover_bg))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _e, _w, cx| {
                                                        cx.stop_propagation();
                                                        if let Some(tut) = &mut this.tutorial {
                                                            tut.prev();
                                                        }
                                                        cx.notify();
                                                    }),
                                                )
                                                .child(back_label),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("tutorial-next-btn")
                                            .px(px(10.0))
                                            .py(px(4.0))
                                            .rounded(px(4.0))
                                            .bg(tokens.accent)
                                            .text_size(px(11.5))
                                            .text_color(tokens.accent_fg)
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _e, _w, cx| {
                                                    cx.stop_propagation();
                                                    if is_last {
                                                        this.close_tutorial(true, cx);
                                                    } else if let Some(tut) = &mut this.tutorial {
                                                        tut.next();
                                                        cx.notify();
                                                    }
                                                }),
                                            )
                                            .child(next_label),
                                    ),
                            ),
                    ),
            );

        // Attach a directional popover arrow pointing directly at the target IDE section.
        let arrow_side = effective_arrow_side;
        let arrow = render_popover_arrow(arrow_side, tokens.surface_elevated, tokens.accent);
        let popover = match arrow_side {
            ArrowSide::Left => div()
                .flex()
                .items_start()
                .child(div().pt(px(26.0)).mr(px(-1.0)).child(arrow))
                .child(card),
            ArrowSide::Right => div()
                .flex()
                .items_start()
                .child(card)
                .child(div().pt(px(26.0)).ml(px(-1.0)).child(arrow)),
            ArrowSide::Top => div()
                .flex()
                .flex_col()
                .items_center()
                .child(div().mb(px(-1.0)).child(arrow))
                .child(card),
            ArrowSide::Bottom => div()
                .flex()
                .flex_col()
                .items_center()
                .child(card)
                .child(div().mt(px(-1.0)).child(arrow)),
            ArrowSide::None => div().child(card),
        };

        // Smart non-blocking anchor positioned right beside the target section.
        let mut anchor = div().absolute();
        match step.target {
            TutorialTarget::Workspace => {
                anchor = anchor.bottom(px(40.0)).right(px(24.0));
            }
            TutorialTarget::LeftSidebar => {
                let x = ACTIVITY_BAR_WIDTH
                    + if self.left_open {
                        self.left_width
                    } else {
                        0.0
                    }
                    + 8.0;
                anchor = anchor.top(px(84.0)).left(px(x));
            }
            TutorialTarget::TopCenter => {
                let x = ACTIVITY_BAR_WIDTH
                    + if self.left_open {
                        self.left_width
                    } else {
                        80.0
                    }
                    + 24.0;
                anchor = anchor.top(px(44.0)).left(px(x));
            }
            TutorialTarget::BottomPanel => {
                let y = if self.terminal_open {
                    self.terminal_height + 36.0
                } else {
                    34.0
                };
                anchor = anchor.bottom(px(y)).right(px(28.0));
            }
            TutorialTarget::RightSidebar => {
                if self.layout.git == PanelSlot::Left {
                    let x = ACTIVITY_BAR_WIDTH
                        + if self.left_open {
                            self.left_width
                        } else {
                            0.0
                        }
                        + 8.0;
                    anchor = anchor.top(px(100.0)).left(px(x));
                } else {
                    let x = if self.right_open {
                        self.right_width + 10.0
                    } else {
                        18.0
                    };
                    anchor = anchor.top(px(100.0)).right(px(x));
                }
            }
            TutorialTarget::ActivityBar => {
                anchor = anchor
                    .top(px(124.0))
                    .left(px(ACTIVITY_BAR_WIDTH + 8.0));
            }
        }

        anchor.child(popover).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tutorial_navigation_and_step_completion() {
        let mut state = TutorialState::new(TutorialLang::En, false);
        assert!(state.is_first());
        assert!(!state.is_last());
        assert_eq!(state.total(), TUTORIAL_STEPS.len());
        assert!(!state.prev());

        // Advance to Explorer step and verify live command matching.
        assert!(state.next());
        assert_eq!(state.current().id, "explorer");
        assert!(!state.is_current_completed());
        assert!(!state.record_command("workbench.action.quickOpen"));
        assert!(!state.is_current_completed());
        assert!(state.record_command("workbench.view.explorer"));
        assert!(state.is_current_completed());
        // Recording the same command again is idempotent (returns false).
        assert!(!state.record_command("workbench.view.explorer"));

        // Jump to last step.
        state.go_to(state.total() - 1);
        assert!(state.is_last());
        assert!(!state.next());
        assert!(state.prev());
        assert!(!state.is_last());
    }

    #[test]
    fn tutorial_language_code_parsing_and_bilingual_copy() {
        assert_eq!(TutorialLang::from_code("en"), TutorialLang::En);
        assert_eq!(TutorialLang::from_code("ES"), TutorialLang::Es);
        assert_eq!(TutorialLang::from_code("unknown"), TutorialLang::En);

        for step in TUTORIAL_STEPS {
            assert!(!step.title(TutorialLang::En).is_empty());
            assert!(!step.title(TutorialLang::Es).is_empty());
            assert!(!step.body(TutorialLang::En).is_empty());
            assert!(!step.body(TutorialLang::Es).is_empty());
            assert!(!step.badge(TutorialLang::En).is_empty());
            assert!(!step.badge(TutorialLang::Es).is_empty());
            assert!(!step.hint(TutorialLang::En).is_empty());
            assert!(!step.hint(TutorialLang::Es).is_empty());
            if step.try_command.is_some() {
                assert!(!step.try_label(TutorialLang::En).is_empty());
                assert!(!step.try_label(TutorialLang::Es).is_empty());
            }
        }
    }

    #[test]
    fn tutorial_commands_are_registered_builtins() {
        let reg = ::commands::CommandRegistry::with_builtins();
        assert!(reg.contains("workbench.action.startTutorial"));
        for step in TUTORIAL_STEPS {
            if let Some(cmd) = step.try_command {
                assert!(
                    reg.contains(cmd),
                    "tutorial step `{}` try_command `{cmd}` is not registered",
                    step.id
                );
            }
            for &cmd in step.match_commands {
                assert!(
                    reg.contains(cmd),
                    "tutorial step `{}` match_command `{cmd}` is not registered",
                    step.id
                );
            }
        }
    }

    #[test]
    fn shortcuts_split_into_individual_pills_and_targets_map_arrows() {
        let pills = format_shortcuts("{m}+Shift+P / F1");
        assert_eq!(pills.len(), 2);
        assert_eq!(pills[0], format!("{MOD_KEY}+Shift+P"));
        assert_eq!(pills[1], "F1");

        assert_eq!(TutorialTarget::Workspace.arrow_side(), ArrowSide::None);
        assert_eq!(TutorialTarget::LeftSidebar.arrow_side(), ArrowSide::Left);
        assert_eq!(TutorialTarget::TopCenter.arrow_side(), ArrowSide::Top);
        assert_eq!(TutorialTarget::BottomPanel.arrow_side(), ArrowSide::Bottom);
        assert_eq!(TutorialTarget::RightSidebar.arrow_side(), ArrowSide::Right);
        assert_eq!(TutorialTarget::ActivityBar.arrow_side(), ArrowSide::Left);
    }
}
