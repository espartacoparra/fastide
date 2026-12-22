//! Pure command registry (VSCode command IDs) and context key store.

use std::collections::HashMap;

/// Metadata for a command exposed in the command palette and keymap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandMeta {
    pub id: &'static str,
    pub category: &'static str,
    pub title: &'static str,
}

impl CommandMeta {
    pub const fn new(id: &'static str, category: &'static str, title: &'static str) -> Self {
        Self {
            id,
            category,
            title,
        }
    }

    pub fn display_label(&self) -> String {
        if self.category.is_empty() {
            self.title.to_string()
        } else {
            format!("{}: {}", self.category, self.title)
        }
    }
}

/// Typed context key value evaluated by `when` clauses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextValue {
    Bool(bool),
    Str(String),
}

impl ContextValue {
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Str(s) => !s.is_empty(),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            Self::Bool(_) => None,
        }
    }
}

/// Runtime context keys (`editorTextFocus`, `inQuickOpen`, `sideBarFocus`, …).
#[derive(Debug, Clone, Default)]
pub struct ContextMap {
    values: HashMap<String, ContextValue>,
}

impl ContextMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_bool(&mut self, key: impl Into<String>, value: bool) {
        self.values.insert(key.into(), ContextValue::Bool(value));
    }

    pub fn set_str(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.values
            .insert(key.into(), ContextValue::Str(value.into()));
    }

    pub fn get(&self, key: &str) -> Option<&ContextValue> {
        self.values.get(key)
    }

    pub fn is_truthy(&self, key: &str) -> bool {
        self.values.get(key).is_some_and(ContextValue::is_truthy)
    }
}

/// Registry of VSCode-compatible command IDs.
#[derive(Debug, Clone, Default)]
pub struct CommandRegistry {
    list: Vec<CommandMeta>,
    by_id: HashMap<&'static str, usize>,
}

impl CommandRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers every built-in workbench and editor command for fastIde.
    pub fn with_builtins() -> Self {
        let mut reg = Self::new();
        for meta in BUILTIN_COMMANDS {
            reg.register(meta.clone());
        }
        reg
    }

    pub fn register(&mut self, meta: CommandMeta) {
        if let Some(&idx) = self.by_id.get(meta.id) {
            self.list[idx] = meta;
        } else {
            let idx = self.list.len();
            self.by_id.insert(meta.id, idx);
            self.list.push(meta);
        }
    }

    pub fn get(&self, id: &str) -> Option<&CommandMeta> {
        self.by_id.get(id).map(|&idx| &self.list[idx])
    }

    pub fn contains(&self, id: &str) -> bool {
        self.by_id.contains_key(id)
    }

    pub fn all(&self) -> &[CommandMeta] {
        &self.list
    }

    /// Filters commands by `query` (case-insensitive multi-term substring match
    /// against both display label and command ID), sorted by relevance.
    pub fn search(&self, query: &str) -> Vec<&CommandMeta> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.list.iter().collect();
        }
        let terms: Vec<String> = trimmed
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .collect();

        let mut scored: Vec<(u8, usize, &CommandMeta)> = self
            .list
            .iter()
            .enumerate()
            .filter_map(|(idx, meta)| {
                let label_lc = meta.display_label().to_lowercase();
                let id_lc = meta.id.to_lowercase();
                let all_match = terms
                    .iter()
                    .all(|t| label_lc.contains(t) || id_lc.contains(t));
                if !all_match {
                    return None;
                }
                let q_lc = trimmed.to_lowercase();
                let rank = if label_lc.starts_with(&q_lc)
                    || meta.title.to_lowercase().starts_with(&q_lc)
                {
                    0
                } else if label_lc.contains(&q_lc) {
                    1
                } else {
                    2
                };
                Some((rank, idx, meta))
            })
            .collect();

        scored.sort_by_key(|&(rank, idx, _)| (rank, idx));
        scored.into_iter().map(|(_, _, meta)| meta).collect()
    }
}

/// Built-in VSCode-compatible command IDs supported by fastIde.
pub const BUILTIN_COMMANDS: &[CommandMeta] = &[
    // Workbench / Navigation
    CommandMeta::new("workbench.action.showCommands", "View", "Show All Commands"),
    CommandMeta::new("workbench.action.quickOpen", "Go", "Go to File..."),
    CommandMeta::new("workbench.action.gotoLine", "Go", "Go to Line/Column..."),
    CommandMeta::new(
        "workbench.action.gotoSymbol",
        "Go",
        "Go to Symbol in Editor...",
    ),
    CommandMeta::new(
        "workbench.action.toggleSidebarVisibility",
        "View",
        "Toggle Primary Side Bar Visibility",
    ),
    CommandMeta::new(
        "workbench.action.toggleAuxiliaryBar",
        "View",
        "Toggle Secondary Side Bar Visibility",
    ),
    CommandMeta::new(
        "workbench.action.terminal.toggleTerminal",
        "View",
        "Toggle Terminal",
    ),
    CommandMeta::new(
        "workbench.action.togglePanel",
        "View",
        "Toggle Panel Visibility",
    ),
    CommandMeta::new(
        "workbench.action.terminal.new",
        "Terminal",
        "Create New Terminal",
    ),
    CommandMeta::new(
        "workbench.action.terminal.launch",
        "Terminal",
        "Launch Terminal (Pick Workspace)",
    ),
    CommandMeta::new(
        "workbench.action.terminal.switch",
        "Terminal",
        "Switch Terminal or Agent",
    ),
    CommandMeta::new(
        "workbench.action.workspace.switch",
        "Workspaces",
        "Switch Workspace",
    ),
    CommandMeta::new(
        "workbench.action.terminal.kill",
        "Terminal",
        "Kill the Active Terminal Instance",
    ),
    CommandMeta::new(
        "workbench.action.terminal.clear",
        "Terminal",
        "Clear Terminal",
    ),
    CommandMeta::new(
        "workbench.action.focusSecondEditorGroup",
        "View",
        "Focus Second Editor Group",
    ),
    CommandMeta::new("git.refresh", "Git", "Refresh"),
    CommandMeta::new("git.stageAll", "Git", "Stage All Changes"),
    CommandMeta::new("git.unstageAll", "Git", "Unstage All Changes"),
    CommandMeta::new("git.commit", "Git", "Commit"),
    CommandMeta::new("git.init", "Git", "Initialize Repository"),
    CommandMeta::new("workbench.view.explorer", "View", "Show Explorer"),
    CommandMeta::new("workbench.view.search", "View", "Show Search"),
    CommandMeta::new("workbench.view.scm", "View", "Show Source Control"),
    CommandMeta::new("workbench.view.agents", "View", "Show Agents"),
    CommandMeta::new("agents.launch", "Agents", "Launch Agent..."),
    CommandMeta::new(
        "agents.toggleRemoteWeb",
        "Agents",
        "Toggle Remote Web Server",
    ),
    // Explorer
    CommandMeta::new("explorer.newFile", "File", "New File in Explorer"),
    CommandMeta::new("explorer.newFolder", "File", "New Folder in Explorer"),
    CommandMeta::new(
        "workbench.files.action.refreshFilesExplorer",
        "File",
        "Refresh Explorer",
    ),
    // Files & Tabs
    CommandMeta::new(
        "workbench.action.files.newUntitledFile",
        "File",
        "New Untitled Text File",
    ),
    CommandMeta::new("workbench.action.files.openFolder", "File", "Open Folder"),
    CommandMeta::new("workbench.action.newWindow", "File", "New Window"),
    CommandMeta::new(
        "workbench.action.openFolderNewWindow",
        "File",
        "Open Folder in New Window...",
    ),
    CommandMeta::new(
        "workbench.action.connectWsl",
        "Remote",
        "Connect to WSL...",
    ),
    CommandMeta::new(
        "workbench.action.removeRootFolder",
        "Workspace",
        "Remove Folder from Workspace...",
    ),
    CommandMeta::new("workbench.action.files.save", "File", "Save"),
    CommandMeta::new("workbench.action.files.saveAs", "File", "Save As..."),
    CommandMeta::new("workbench.action.files.saveAll", "File", "Save All"),
    CommandMeta::new(
        "workbench.action.openSettingsJson",
        "Preferences",
        "Open Settings (JSON)",
    ),
    CommandMeta::new("editor.action.toggleWordWrap", "View", "Toggle Word Wrap"),
    CommandMeta::new(
        "workbench.action.editor.changeEOL",
        "File",
        "Change End of Line Sequence (LF/CRLF)",
    ),
    CommandMeta::new("editor.action.formatDocument", "Editor", "Format Document"),
    CommandMeta::new(
        "editor.action.toggleFormatOnSave",
        "Editor",
        "Toggle Format on Save",
    ),
    CommandMeta::new("editor.action.goToReferences", "Go", "Go to References"),
    CommandMeta::new("workbench.action.selectTheme", "Preferences", "Color Theme"),
    CommandMeta::new("workbench.action.selectUiStyle", "Preferences", "UI Style"),
    CommandMeta::new("workbench.action.selectFont", "Preferences", "Font Family"),
    CommandMeta::new(
        "workbench.action.importVsixTheme",
        "Preferences",
        "Import VSCode Theme (.vsix / .json)...",
    ),
    CommandMeta::new(
        "workbench.action.reloadThemes",
        "Preferences",
        "Reload Custom Themes",
    ),
    CommandMeta::new("errorLens.toggle", "View", "Toggle Error Lens"),
    CommandMeta::new("eslint.restart", "ESLint", "Restart ESLint Server"),
    CommandMeta::new("git.fileHistory", "Git", "File History"),
    CommandMeta::new("git.openGraph", "Git", "Open Git Graph"),
    CommandMeta::new(
        "workbench.action.selectLayout",
        "View",
        "Select Layout Preset...",
    ),
    CommandMeta::new(
        "workbench.action.customizeLayout",
        "View",
        "Customize Layout...",
    ),
    CommandMeta::new("git.checkout", "Git", "Checkout Branch..."),
    CommandMeta::new("git.createBranch", "Git", "Create Branch..."),
    CommandMeta::new("git.fetch", "Git", "Fetch"),
    CommandMeta::new("git.pull", "Git", "Pull"),
    CommandMeta::new("git.push", "Git", "Push"),
    CommandMeta::new("git.stash", "Git", "Stash"),
    CommandMeta::new("git.stashPop", "Git", "Pop Stash"),
    CommandMeta::new("workbench.action.closeActiveEditor", "View", "Close Editor"),
    CommandMeta::new(
        "workbench.action.closeAllEditors",
        "View",
        "Close All Editors",
    ),
    CommandMeta::new(
        "workbench.action.reopenClosedEditor",
        "View",
        "Reopen Closed Editor",
    ),
    CommandMeta::new("workbench.action.splitEditor", "View", "Split Editor"),
    CommandMeta::new("workbench.action.nextEditor", "View", "Open Next Editor"),
    CommandMeta::new(
        "workbench.action.previousEditor",
        "View",
        "Open Previous Editor",
    ),
    CommandMeta::new(
        "workbench.action.openEditorAtIndex1",
        "View",
        "Open Editor 1",
    ),
    CommandMeta::new(
        "workbench.action.openEditorAtIndex2",
        "View",
        "Open Editor 2",
    ),
    CommandMeta::new(
        "workbench.action.openEditorAtIndex3",
        "View",
        "Open Editor 3",
    ),
    CommandMeta::new(
        "workbench.action.openEditorAtIndex4",
        "View",
        "Open Editor 4",
    ),
    CommandMeta::new(
        "workbench.action.openEditorAtIndex5",
        "View",
        "Open Editor 5",
    ),
    CommandMeta::new(
        "workbench.action.openEditorAtIndex6",
        "View",
        "Open Editor 6",
    ),
    CommandMeta::new(
        "workbench.action.openEditorAtIndex7",
        "View",
        "Open Editor 7",
    ),
    CommandMeta::new(
        "workbench.action.openEditorAtIndex8",
        "View",
        "Open Editor 8",
    ),
    CommandMeta::new(
        "workbench.action.openEditorAtIndex9",
        "View",
        "Open Editor 9",
    ),
    CommandMeta::new(
        "workbench.action.focusFirstEditorGroup",
        "View",
        "Focus First Editor Group",
    ),
    CommandMeta::new("workbench.action.toggleZenMode", "View", "Toggle Zen Mode"),
    CommandMeta::new("copyFilePath", "File", "Copy Path of Active File"),
    CommandMeta::new(
        "copyRelativeFilePath",
        "File",
        "Copy Relative Path of Active File",
    ),
    CommandMeta::new(
        "workbench.action.addRootFolder",
        "File",
        "Add Folder to Workspace...",
    ),
    CommandMeta::new(
        "workbench.action.startTutorial",
        "Help",
        "Start Interactive Tutorial",
    ),
    CommandMeta::new(
        "workbench.action.checkForUpdates",
        "Help",
        "Check for Updates",
    ),
    CommandMeta::new(
        "workbench.action.installUpdate",
        "Help",
        "Update fastIde Now",
    ),
    // Editor — basic & clipboard
    CommandMeta::new("undo", "Edit", "Undo"),
    CommandMeta::new("redo", "Edit", "Redo"),
    CommandMeta::new("editor.action.clipboardCopyAction", "Edit", "Copy"),
    CommandMeta::new("editor.action.clipboardCutAction", "Edit", "Cut"),
    CommandMeta::new("editor.action.clipboardPasteAction", "Edit", "Paste"),
    CommandMeta::new("editor.action.selectAll", "Selection", "Select All"),
    // Editor — lines, comments & multi-cursor
    CommandMeta::new("editor.action.deleteLines", "Edit", "Delete Line"),
    CommandMeta::new("editor.action.moveLinesUpAction", "Edit", "Move Line Up"),
    CommandMeta::new(
        "editor.action.moveLinesDownAction",
        "Edit",
        "Move Line Down",
    ),
    CommandMeta::new("editor.action.copyLinesUpAction", "Edit", "Copy Line Up"),
    CommandMeta::new(
        "editor.action.copyLinesDownAction",
        "Edit",
        "Copy Line Down",
    ),
    CommandMeta::new("editor.action.commentLine", "Edit", "Toggle Line Comment"),
    CommandMeta::new("editor.action.addCommentLine", "Edit", "Add Line Comment"),
    CommandMeta::new(
        "editor.action.removeCommentLine",
        "Edit",
        "Remove Line Comment",
    ),
    CommandMeta::new("editor.action.blockComment", "Edit", "Toggle Block Comment"),
    CommandMeta::new("editor.action.insertLineAfter", "Edit", "Insert Line Below"),
    CommandMeta::new(
        "editor.action.insertLineBefore",
        "Edit",
        "Insert Line Above",
    ),
    CommandMeta::new("editor.action.indentLines", "Edit", "Indent Line"),
    CommandMeta::new("editor.action.outdentLines", "Edit", "Outdent Line"),
    CommandMeta::new("editor.action.joinLines", "Edit", "Join Lines"),
    CommandMeta::new(
        "editor.action.sortLinesAscending",
        "Edit",
        "Sort Lines Ascending",
    ),
    CommandMeta::new(
        "editor.action.sortLinesDescending",
        "Edit",
        "Sort Lines Descending",
    ),
    CommandMeta::new(
        "editor.action.trimTrailingWhitespace",
        "Edit",
        "Trim Trailing Whitespace",
    ),
    CommandMeta::new(
        "editor.action.transformToUppercase",
        "Transform",
        "Transform to Uppercase",
    ),
    CommandMeta::new(
        "editor.action.transformToLowercase",
        "Transform",
        "Transform to Lowercase",
    ),
    CommandMeta::new(
        "editor.action.duplicateSelection",
        "Selection",
        "Duplicate Selection",
    ),
    CommandMeta::new("expandLineSelection", "Selection", "Expand Line Selection"),
    CommandMeta::new(
        "editor.action.addSelectionToNextFindMatch",
        "Selection",
        "Add Selection To Next Find Match",
    ),
    CommandMeta::new(
        "editor.action.selectHighlights",
        "Selection",
        "Select All Occurrences of Find Match",
    ),
    CommandMeta::new("editor.action.changeAll", "Edit", "Change All Occurrences"),
    CommandMeta::new(
        "editor.action.insertCursorAbove",
        "Selection",
        "Add Cursor Above",
    ),
    CommandMeta::new(
        "editor.action.insertCursorBelow",
        "Selection",
        "Add Cursor Below",
    ),
    CommandMeta::new(
        "editor.action.insertCursorAtEndOfEachLineSelected",
        "Selection",
        "Add Cursors to Line Ends",
    ),
    CommandMeta::new(
        "removeSecondaryCursors",
        "Selection",
        "Remove Secondary Cursors",
    ),
    CommandMeta::new("editor.action.jumpToBracket", "Go", "Go to Bracket"),
    CommandMeta::new("scrollLineUp", "View", "Scroll Line Up"),
    CommandMeta::new("scrollLineDown", "View", "Scroll Line Down"),
    // Search & LSP
    CommandMeta::new("actions.find", "Edit", "Find"),
    CommandMeta::new("editor.action.startFindReplaceAction", "Edit", "Replace"),
    CommandMeta::new("editor.action.nextMatchFindAction", "Edit", "Find Next"),
    CommandMeta::new(
        "editor.action.previousMatchFindAction",
        "Edit",
        "Find Previous",
    ),
    CommandMeta::new("editor.action.revealDefinition", "Go", "Go to Definition"),
    CommandMeta::new("editor.action.showHover", "Edit", "Show Hover"),
    CommandMeta::new("editor.action.rename", "Edit", "Rename Symbol"),
    CommandMeta::new("editor.action.quickFix", "Edit", "Quick Fix..."),
    CommandMeta::new("editor.action.triggerSuggest", "Edit", "Trigger Suggest"),
    CommandMeta::new(
        "workbench.actions.view.problems",
        "View",
        "Toggle Problems Panel",
    ),
    CommandMeta::new("workbench.action.zoomIn", "View", "Zoom In"),
    CommandMeta::new("workbench.action.zoomOut", "View", "Zoom Out"),
    CommandMeta::new("workbench.action.zoomReset", "View", "Reset Zoom"),
    // Preferences
    CommandMeta::new(
        "workbench.action.selectKeymap",
        "Preferences",
        "Select Keybinding Map",
    ),
    CommandMeta::new(
        "workbench.action.selectLanguage",
        "Preferences",
        "Display Language (English / Español)",
    ),
    CommandMeta::new(
        "workbench.action.openGlobalKeybindingsFile",
        "Preferences",
        "Open Keyboard Shortcuts (JSON)",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_registered_and_searchable() {
        let reg = CommandRegistry::with_builtins();
        assert!(reg.contains("workbench.action.showCommands"));
        assert!(reg.contains("workbench.action.files.save"));
        assert!(!reg.contains("nonexistent.command"));

        let results = reg.search("toggle terminal");
        assert!(!results.is_empty());
        assert_eq!(results[0].id, "workbench.action.terminal.toggleTerminal");

        let save = reg.search("save");
        assert_eq!(save[0].id, "workbench.action.files.save");
    }

    #[test]
    fn select_ui_style_is_registered_under_preferences() {
        let reg = CommandRegistry::with_builtins();
        let meta = reg
            .get("workbench.action.selectUiStyle")
            .expect("SelectUiStyle command registered");
        assert_eq!(meta.display_label(), "Preferences: UI Style");
        assert!(reg
            .search("ui style")
            .iter()
            .any(|m| m.id == "workbench.action.selectUiStyle"));
    }

    #[test]
    fn select_font_is_registered_under_preferences() {
        let reg = CommandRegistry::with_builtins();
        let meta = reg
            .get("workbench.action.selectFont")
            .expect("SelectFont command registered");
        assert_eq!(meta.display_label(), "Preferences: Font Family");
        assert!(reg
            .search("font family")
            .iter()
            .any(|m| m.id == "workbench.action.selectFont"));
    }

    #[test]
    fn switch_terminal_and_workspace_commands_are_registered() {
        let reg = CommandRegistry::with_builtins();
        let term = reg
            .get("workbench.action.terminal.switch")
            .expect("SwitchTerminal command registered");
        assert_eq!(term.display_label(), "Terminal: Switch Terminal or Agent");
        assert!(reg
            .search("switch terminal")
            .iter()
            .any(|m| m.id == "workbench.action.terminal.switch"));

        let ws = reg
            .get("workbench.action.workspace.switch")
            .expect("SwitchWorkspace command registered");
        assert_eq!(ws.display_label(), "Workspaces: Switch Workspace");
        assert!(reg
            .search("switch workspace")
            .iter()
            .any(|m| m.id == "workbench.action.workspace.switch"));
    }

    #[test]
    fn context_map_truthiness() {
        let mut ctx = ContextMap::new();
        assert!(!ctx.is_truthy("editorTextFocus"));
        ctx.set_bool("editorTextFocus", true);
        assert!(ctx.is_truthy("editorTextFocus"));
        ctx.set_str("activeView", "explorer");
        assert!(ctx.is_truthy("activeView"));
        assert_eq!(
            ctx.get("activeView").and_then(ContextValue::as_str),
            Some("explorer")
        );
        ctx.set_str("activeView", "");
        assert!(!ctx.is_truthy("activeView"));
    }
}
