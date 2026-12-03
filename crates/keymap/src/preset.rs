//! Built-in keymap presets (`vscode` default, plus `macos` variant).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Vscode,
    Macos,
}

impl Preset {
    pub fn name(self) -> &'static str {
        match self {
            Self::Vscode => "vscode",
            Self::Macos => "macos",
        }
    }

    pub fn platform_default() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::Macos
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::Vscode
        }
    }
}

pub(crate) struct RawBinding {
    pub key: &'static str,
    pub command: &'static str,
    pub when: Option<&'static str>,
}

pub(crate) fn preset_bindings(preset: Preset) -> Vec<RawBinding> {
    let m = match preset {
        Preset::Vscode => "ctrl",
        Preset::Macos => "cmd",
    };

    // Static tuples expanded cleanly so we don't duplicate the table.
    let templates: &[(&str, &str, Option<&str>)] = &[
        // Workbench / Panels
        ("{m}+shift+p", "workbench.action.showCommands", None),
        ("f1", "workbench.action.showCommands", None),
        ("{m}+b", "workbench.action.toggleSidebarVisibility", None),
        ("{m}+alt+b", "workbench.action.toggleAuxiliaryBar", None),
        ("ctrl+`", "workbench.action.terminal.toggleTerminal", None),
        ("{m}+shift+e", "workbench.view.explorer", None),
        ("{m}+shift+f", "workbench.view.search", None),
        ("{m}+shift+g", "workbench.view.scm", None),
        // Files & Tabs
        ("{m}+n", "workbench.action.files.newUntitledFile", None),
        ("{m}+s", "workbench.action.files.save", None),
        ("{m}+w", "workbench.action.closeActiveEditor", None),
        ("ctrl+tab", "workbench.action.nextEditor", None),
        ("ctrl+shift+tab", "workbench.action.previousEditor", None),
        // Editor
        ("{m}+z", "undo", Some("editorTextFocus")),
        ("{m}+shift+z", "redo", Some("editorTextFocus")),
        ("{m}+y", "redo", Some("editorTextFocus")),
        (
            "{m}+c",
            "editor.action.clipboardCopyAction",
            Some("editorTextFocus"),
        ),
        (
            "{m}+x",
            "editor.action.clipboardCutAction",
            Some("editorTextFocus"),
        ),
        (
            "{m}+v",
            "editor.action.clipboardPasteAction",
            Some("editorTextFocus"),
        ),
        ("{m}+a", "editor.action.selectAll", Some("editorTextFocus")),
        (
            "{m}+shift+k",
            "editor.action.deleteLines",
            Some("editorTextFocus"),
        ),
        // Chords (VSCode classic)
        (
            "{m}+k {m}+s",
            "workbench.action.openGlobalKeybindingsFile",
            None,
        ),
        ("{m}+k {m}+t", "workbench.action.selectKeymap", None),
    ];

    templates
        .iter()
        .map(|&(key_tpl, command, when)| {
            // Leak only for the tiny static preset? Better: return owned strings in lib.rs.
            let _ = m;
            RawBinding {
                key: key_tpl,
                command,
                when,
            }
        })
        .collect()
}

pub(crate) fn expand_key(template: &str, preset: Preset) -> String {
    let m = match preset {
        Preset::Vscode => "ctrl",
        Preset::Macos => "cmd",
    };
    template.replace("{m}", m)
}
