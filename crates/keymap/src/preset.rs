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
        // Workbench / Navigation & Panels
        ("{m}+shift+p", "workbench.action.showCommands", None),
        ("f1", "workbench.action.showCommands", None),
        ("{m}+p", "workbench.action.quickOpen", None),
        ("{m}+g", "workbench.action.gotoLine", None),
        ("{m}+shift+o", "workbench.action.gotoSymbol", None),
        (
            "{m}+b",
            "workbench.action.toggleSidebarVisibility",
            Some("!terminalFocus"),
        ),
        ("{m}+alt+b", "workbench.action.toggleAuxiliaryBar", None),
        ("ctrl+:", "workbench.action.terminal.toggleTerminal", None),
        (
            "ctrl+shift+:",
            "workbench.action.terminal.new",
            None,
        ),
        (
            "ctrl+shift+;",
            "workbench.action.terminal.new",
            None,
        ),
        (
            "ctrl+shift+.",
            "workbench.action.terminal.toggleTerminal",
            None,
        ),
        ("ctrl+`", "workbench.action.terminal.toggleTerminal", None),
        // Ctrl+T launches a terminal (workspace picker -> name modal).
        ("{m}+t", "workbench.action.terminal.launch", None),
        ("{m}+shift+t", "workbench.action.terminal.new", None),
        ("{m}+shift+b", "workbench.action.terminal.switch", None),
        ("{m}+shift+w", "workbench.action.workspace.switch", None),
        // Ctrl+J launches an agent (workspace picker -> agent picker -> name modal).
        ("ctrl+j", "agents.launch", None),
        ("ctrl+ñ", "workbench.action.terminal.toggleTerminal", None),
        ("ctrl+shift+`", "workbench.action.terminal.new", None),
        ("ctrl+shift+ñ", "workbench.action.terminal.new", None),
        ("{m}+shift+e", "workbench.view.explorer", None),
        ("{m}+shift+f", "workbench.view.search", None),
        ("{m}+shift+g", "workbench.view.scm", None),
        ("{m}+shift+l", "workbench.view.agents", None),
        ("{m}+shift+m", "workbench.actions.view.problems", None),
        ("{m}+=", "workbench.action.zoomIn", None),
        ("{m}+-", "workbench.action.zoomOut", None),
        ("{m}+0", "workbench.action.zoomReset", None),
        // Files & Tabs
        ("{m}+n", "workbench.action.files.newUntitledFile", None),
        ("{m}+s", "workbench.action.files.save", None),
        ("{m}+shift+s", "workbench.action.files.saveAs", None),
        ("{m}+alt+s", "workbench.action.files.saveAll", None),
        ("alt+z", "editor.action.toggleWordWrap", None),
        (
            "shift+alt+f",
            "editor.action.formatDocument",
            Some("editorTextFocus"),
        ),
        (
            "shift+f12",
            "editor.action.goToReferences",
            Some("editorTextFocus"),
        ),
        ("{m}+w", "workbench.action.closeActiveEditor", None),
        ("{m}+\\", "workbench.action.splitEditor", None),
        ("ctrl+tab", "workbench.action.nextEditor", None),
        ("ctrl+shift+tab", "workbench.action.previousEditor", None),
        ("{m}+pagedown", "workbench.action.nextEditor", None),
        ("{m}+pageup", "workbench.action.previousEditor", None),
        ("alt+1", "workbench.action.openEditorAtIndex1", None),
        ("alt+2", "workbench.action.openEditorAtIndex2", None),
        ("alt+3", "workbench.action.openEditorAtIndex3", None),
        ("alt+4", "workbench.action.openEditorAtIndex4", None),
        ("alt+5", "workbench.action.openEditorAtIndex5", None),
        ("alt+6", "workbench.action.openEditorAtIndex6", None),
        ("alt+7", "workbench.action.openEditorAtIndex7", None),
        ("alt+8", "workbench.action.openEditorAtIndex8", None),
        ("alt+9", "workbench.action.openEditorAtIndex9", None),
        ("{m}+1", "workbench.action.focusFirstEditorGroup", None),
        ("{m}+2", "workbench.action.focusSecondEditorGroup", None),
        // Editor — basic & clipboard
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
        // Editor — lines, comments & multi-cursor
        (
            "{m}+shift+k",
            "editor.action.deleteLines",
            Some("editorTextFocus"),
        ),
        (
            "alt+up",
            "editor.action.moveLinesUpAction",
            Some("editorTextFocus"),
        ),
        (
            "alt+down",
            "editor.action.moveLinesDownAction",
            Some("editorTextFocus"),
        ),
        (
            "shift+alt+up",
            "editor.action.copyLinesUpAction",
            Some("editorTextFocus"),
        ),
        (
            "shift+alt+down",
            "editor.action.copyLinesDownAction",
            Some("editorTextFocus"),
        ),
        (
            "{m}+/",
            "editor.action.commentLine",
            Some("editorTextFocus"),
        ),
        (
            "shift+alt+a",
            "editor.action.blockComment",
            Some("editorTextFocus"),
        ),
        (
            "{m}+shift+a",
            "editor.action.blockComment",
            Some("editorTextFocus"),
        ),
        (
            "{m}+enter",
            "editor.action.insertLineAfter",
            Some("editorTextFocus"),
        ),
        (
            "{m}+shift+enter",
            "editor.action.insertLineBefore",
            Some("editorTextFocus"),
        ),
        (
            "{m}+]",
            "editor.action.indentLines",
            Some("editorTextFocus"),
        ),
        (
            "{m}+[",
            "editor.action.outdentLines",
            Some("editorTextFocus"),
        ),
        ("{m}+l", "expandLineSelection", Some("editorTextFocus")),
        (
            "{m}+d",
            "editor.action.addSelectionToNextFindMatch",
            Some("editorTextFocus"),
        ),
        ("{m}+f2", "editor.action.changeAll", Some("editorTextFocus")),
        (
            "{m}+alt+up",
            "editor.action.insertCursorAbove",
            Some("editorTextFocus"),
        ),
        (
            "{m}+alt+down",
            "editor.action.insertCursorBelow",
            Some("editorTextFocus"),
        ),
        (
            "shift+alt+i",
            "editor.action.insertCursorAtEndOfEachLineSelected",
            Some("editorTextFocus"),
        ),
        (
            "{m}+shift+\\",
            "editor.action.jumpToBracket",
            Some("editorTextFocus"),
        ),
        ("{m}+up", "scrollLineUp", Some("editorTextFocus")),
        ("{m}+down", "scrollLineDown", Some("editorTextFocus")),
        (
            "escape",
            "removeSecondaryCursors",
            Some("editorTextFocus && editorHasMultipleSelections"),
        ),
        // Search & LSP
        ("{m}+f", "actions.find", Some("editorTextFocus")),
        (
            "{m}+h",
            "editor.action.startFindReplaceAction",
            Some("editorTextFocus"),
        ),
        (
            "f3",
            "editor.action.nextMatchFindAction",
            Some("editorTextFocus"),
        ),
        (
            "shift+f3",
            "editor.action.previousMatchFindAction",
            Some("editorTextFocus"),
        ),
        (
            "f12",
            "editor.action.revealDefinition",
            Some("editorTextFocus"),
        ),
        ("f2", "editor.action.rename", Some("editorTextFocus")),
        ("{m}+.", "editor.action.quickFix", Some("editorTextFocus")),
        (
            "ctrl+space",
            "editor.action.triggerSuggest",
            Some("editorTextFocus"),
        ),
        // Chords (VSCode classic Ctrl+K ...)
        (
            "{m}+k {m}+s",
            "workbench.action.openGlobalKeybindingsFile",
            None,
        ),
        ("{m}+k s", "workbench.action.files.saveAll", None),
        ("{m}+k w", "workbench.action.closeAllEditors", None),
        ("{m}+k {m}+w", "workbench.action.closeAllEditors", None),
        ("{m}+k {m}+o", "workbench.action.files.openFolder", None),
        ("{m}+k {m}+t", "workbench.action.selectKeymap", None),
        ("{m}+k z", "workbench.action.toggleZenMode", None),
        (
            "{m}+k {m}+i",
            "editor.action.showHover",
            Some("editorTextFocus"),
        ),
        ("{m}+k p", "copyFilePath", None),
        ("{m}+k shift+alt+c", "copyRelativeFilePath", None),
        (
            "{m}+k {m}+c",
            "editor.action.addCommentLine",
            Some("editorTextFocus"),
        ),
        (
            "{m}+k {m}+u",
            "editor.action.removeCommentLine",
            Some("editorTextFocus"),
        ),
        (
            "{m}+k {m}+x",
            "editor.action.trimTrailingWhitespace",
            Some("editorTextFocus"),
        ),
        ("{m}+k {m}+left", "workbench.action.previousEditor", None),
        ("{m}+k {m}+right", "workbench.action.nextEditor", None),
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
