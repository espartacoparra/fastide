//! VSCode-compatible keymap: presets, JSONC `keybindings.json` overrides and
//! `-command` removals, chords, `when` clause evaluation, and conflict detection.

mod jsonc;
mod key;
mod preset;
mod when;

use std::collections::HashMap;
use std::path::Path;

use commands::ContextMap;
use serde::Deserialize;

pub use key::{format_sequence, KeyChord};
pub use preset::Preset;
pub use when::WhenExpr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub sequence: Vec<KeyChord>,
    pub command: String,
    pub when_raw: Option<String>,
    pub when: Option<WhenExpr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub sequence: Vec<KeyChord>,
    pub when: Option<String>,
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadReport {
    pub warnings: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct JsonBinding {
    key: String,
    command: String,
    #[serde(default)]
    when: Option<String>,
}

/// Active keymap built from a preset plus optional user overrides.
#[derive(Debug, Clone)]
pub struct Keymap {
    preset: Preset,
    bindings: Vec<Binding>,
}

impl Keymap {
    pub fn from_preset(preset: Preset) -> Self {
        let mut bindings = Vec::new();
        for raw in preset::preset_bindings(preset) {
            let expanded = preset::expand_key(raw.key, preset);
            let sequence = KeyChord::parse_sequence(&expanded)
                .expect("built-in preset keybinding must be valid");
            let when = raw
                .when
                .map(|w| WhenExpr::parse(w).expect("built-in preset `when` must be valid"));
            bindings.push(Binding {
                sequence,
                command: raw.command.to_string(),
                when_raw: raw.when.map(ToString::to_string),
                when,
            });
        }
        Self { preset, bindings }
    }

    pub fn preset(&self) -> Preset {
        self.preset
    }

    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// Applies VSCode-format JSONC overrides (later entries win; commands
    /// starting with `-` remove earlier matching bindings).
    pub fn apply_jsonc(&mut self, jsonc_str: &str) -> Result<LoadReport, String> {
        let stripped = jsonc::strip_jsonc(jsonc_str);
        if stripped.trim().is_empty() {
            return Ok(LoadReport {
                warnings: Vec::new(),
            });
        }
        let entries: Vec<JsonBinding> = serde_json::from_str(&stripped)
            .map_err(|e| format!("invalid keybindings.json: {e}"))?;

        let mut warnings = Vec::new();
        for entry in entries {
            let sequence = match KeyChord::parse_sequence(&entry.key) {
                Ok(seq) => seq,
                Err(err) => {
                    warnings.push(format!("skipping binding '{}': {err}", entry.key));
                    continue;
                }
            };
            let when_expr = match &entry.when {
                Some(raw) if !raw.trim().is_empty() => match WhenExpr::parse(raw) {
                    Ok(expr) => Some(expr),
                    Err(err) => {
                        warnings.push(format!(
                            "skipping binding '{}' ({}): {err}",
                            entry.key, entry.command
                        ));
                        continue;
                    }
                },
                _ => None,
            };

            if let Some(removed_cmd) = entry.command.strip_prefix('-') {
                // Remove earlier bindings matching command + key (and matching when if specified).
                self.bindings.retain(|b| {
                    let same_cmd = b.command == removed_cmd;
                    let same_seq = b.sequence == sequence;
                    let same_when = match &entry.when {
                        Some(w) if !w.trim().is_empty() => {
                            b.when_raw.as_deref() == Some(w.as_str())
                        }
                        _ => true,
                    };
                    !(same_cmd && same_seq && same_when)
                });
            } else {
                self.bindings.push(Binding {
                    sequence,
                    command: entry.command,
                    when_raw: entry.when.filter(|w| !w.trim().is_empty()),
                    when: when_expr,
                });
            }
        }

        Ok(LoadReport { warnings })
    }

    /// Loads user overrides from disk if the file exists (missing file is ok).
    pub fn apply_file(&mut self, path: &Path) -> Result<LoadReport, String> {
        if !path.exists() {
            return Ok(LoadReport {
                warnings: Vec::new(),
            });
        }
        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
        self.apply_jsonc(&content)
    }

    /// Returns the human-readable shortcut for the last active binding of
    /// `command_id` (e.g. `"Ctrl+Shift+P"` or `"Ctrl+K Ctrl+S"`).
    pub fn display_shortcut_for(&self, command_id: &str) -> Option<String> {
        self.bindings
            .iter()
            .rev()
            .find(|b| b.command == command_id)
            .map(|b| format_sequence(&b.sequence))
    }

    /// Detects duplicate bindings sharing the exact same key sequence and
    /// `when` clause but targeting different commands.
    pub fn conflicts(&self) -> Vec<Conflict> {
        let mut grouped: HashMap<(Vec<KeyChord>, Option<String>), Vec<String>> = HashMap::new();
        for b in &self.bindings {
            let key = (b.sequence.clone(), b.when_raw.clone());
            let cmds = grouped.entry(key).or_default();
            if !cmds.contains(&b.command) {
                cmds.push(b.command.clone());
            }
        }
        grouped
            .into_iter()
            .filter(|(_, cmds)| cmds.len() > 1)
            .map(|((sequence, when), commands)| Conflict {
                sequence,
                when,
                commands,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveOutcome {
    /// Matched a complete binding; execute this VSCode command ID.
    Matched(String),
    /// Prefix of a multi-key chord; wait for the next keystroke.
    Pending(Vec<KeyChord>),
    /// No binding matched (any pending chord was cleared).
    NoMatch,
}

/// Stateful chord resolver layered on top of a [`Keymap`].
#[derive(Debug, Clone, Default)]
pub struct KeymapResolver {
    pending: Vec<KeyChord>,
}

impl KeymapResolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pending(&self) -> &[KeyChord] {
        &self.pending
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }

    /// Status-bar hint while waiting for the second key of a chord.
    pub fn pending_hint(&self) -> Option<String> {
        if self.pending.is_empty() {
            return None;
        }
        Some(format!(
            "({}) was pressed. Waiting for second key of chord...",
            format_sequence(&self.pending)
        ))
    }

    /// Feeds one keystroke into the resolver against `keymap` and `ctx`.
    /// Later bindings in `keymap` take precedence over earlier ones.
    pub fn resolve(
        &mut self,
        keymap: &Keymap,
        chord: KeyChord,
        ctx: &ContextMap,
    ) -> ResolveOutcome {
        // Escape cancels a pending chord cleanly.
        if !self.pending.is_empty()
            && !chord.ctrl
            && !chord.alt
            && !chord.shift
            && !chord.meta
            && chord.key == "escape"
        {
            self.pending.clear();
            return ResolveOutcome::NoMatch;
        }

        self.pending.push(chord);

        let mut has_longer_prefix = false;
        let mut exact_match: Option<String> = None;

        // Iterate in reverse so later overrides win over earlier preset entries.
        for b in keymap.bindings().iter().rev() {
            if let Some(when) = &b.when {
                if !when.eval(ctx) {
                    continue;
                }
            }
            if b.sequence.len() == self.pending.len() && b.sequence == self.pending {
                if exact_match.is_none() {
                    exact_match = Some(b.command.clone());
                }
            } else if b.sequence.len() > self.pending.len()
                && b.sequence[..self.pending.len()] == self.pending[..]
            {
                has_longer_prefix = true;
            }
        }

        if let Some(cmd) = exact_match {
            self.pending.clear();
            return ResolveOutcome::Matched(cmd);
        }

        if has_longer_prefix {
            return ResolveOutcome::Pending(self.pending.clone());
        }

        self.pending.clear();
        ResolveOutcome::NoMatch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_with(bools: &[(&str, bool)], strs: &[(&str, &str)]) -> ContextMap {
        let mut ctx = ContextMap::new();
        for &(k, v) in bools {
            ctx.set_bool(k, v);
        }
        for &(k, v) in strs {
            ctx.set_str(k, v);
        }
        ctx
    }

    #[test]
    fn when_parser_table_tests() {
        let ctx = ctx_with(
            &[
                ("editorTextFocus", true),
                ("terminalFocus", false),
                ("editorHasSelection", true),
            ],
            &[("activeView", "explorer")],
        );

        let cases: &[(&str, bool)] = &[
            ("editorTextFocus", true),
            ("terminalFocus", false),
            ("!terminalFocus", true),
            ("!editorTextFocus", false),
            ("editorTextFocus && editorHasSelection", true),
            ("editorTextFocus && terminalFocus", false),
            ("terminalFocus || editorTextFocus", true),
            ("terminalFocus || !editorHasSelection", false),
            ("(terminalFocus || editorTextFocus) && !terminalFocus", true),
            ("activeView == 'explorer'", true),
            ("activeView == 'scm'", false),
            ("activeView != 'scm'", true),
            ("editorTextFocus && activeView == \"explorer\"", true),
            ("missingKey", false),
            ("!missingKey", true),
        ];

        for &(expr_str, expected) in cases {
            let expr = WhenExpr::parse(expr_str)
                .unwrap_or_else(|e| panic!("failed to parse '{expr_str}': {e}"));
            assert_eq!(
                expr.eval(&ctx),
                expected,
                "expression '{expr_str}' evaluated unexpectedly"
            );
        }
    }

    #[test]
    fn chord_resolution_table_tests() {
        let km = Keymap::from_preset(Preset::Vscode);
        let ctx = ctx_with(&[("editorTextFocus", true)], &[]);
        let mut resolver = KeymapResolver::new();

        // First half of chord `ctrl+k ctrl+s` -> Pending
        let r1 = resolver.resolve(&km, KeyChord::parse("ctrl+k").unwrap(), &ctx);
        assert!(matches!(r1, ResolveOutcome::Pending(_)));
        assert!(resolver.pending_hint().unwrap().contains("Ctrl+K"));

        // Second half -> Matched
        let r2 = resolver.resolve(&km, KeyChord::parse("ctrl+s").unwrap(), &ctx);
        assert_eq!(
            r2,
            ResolveOutcome::Matched("workbench.action.openGlobalKeybindingsFile".to_string())
        );
        assert!(resolver.pending().is_empty());

        // Pending chord cancelled by Escape
        let r3 = resolver.resolve(&km, KeyChord::parse("ctrl+k").unwrap(), &ctx);
        assert!(matches!(r3, ResolveOutcome::Pending(_)));
        let r4 = resolver.resolve(&km, KeyChord::parse("escape").unwrap(), &ctx);
        assert_eq!(r4, ResolveOutcome::NoMatch);
        assert!(resolver.pending().is_empty());
    }

    #[test]
    fn override_and_removal_order_with_jsonc() {
        let mut km = Keymap::from_preset(Preset::Vscode);
        let jsonc = r#"
        // User overrides in VSCode JSONC format
        [
          { "key": "ctrl+b", "command": "-workbench.action.toggleSidebarVisibility" },
          { "key": "ctrl+shift+d", "command": "editor.action.deleteLines", "when": "editorTextFocus" },
          /* Override Ctrl+S to a custom command */
          { "key": "ctrl+s", "command": "custom.saveAll", },
        ]
        "#;
        let report = km.apply_jsonc(jsonc).unwrap();
        assert!(report.warnings.is_empty());

        let ctx = ctx_with(&[("editorTextFocus", true)], &[]);
        let mut resolver = KeymapResolver::new();

        // Removed binding no longer fires.
        assert_eq!(
            resolver.resolve(&km, KeyChord::parse("ctrl+b").unwrap(), &ctx),
            ResolveOutcome::NoMatch
        );

        // Added binding fires when context matches, ignored when not.
        assert_eq!(
            resolver.resolve(&km, KeyChord::parse("ctrl+shift+d").unwrap(), &ctx),
            ResolveOutcome::Matched("editor.action.deleteLines".to_string())
        );
        let no_focus = ContextMap::new();
        assert_eq!(
            resolver.resolve(&km, KeyChord::parse("ctrl+shift+d").unwrap(), &no_focus),
            ResolveOutcome::NoMatch
        );

        // Later override wins over preset.
        assert_eq!(
            resolver.resolve(&km, KeyChord::parse("ctrl+s").unwrap(), &ctx),
            ResolveOutcome::Matched("custom.saveAll".to_string())
        );
    }

    #[test]
    fn detects_conflicts() {
        let mut km = Keymap::from_preset(Preset::Vscode);
        km.apply_jsonc(
            r#"[
                { "key": "ctrl+s", "command": "custom.otherSave" }
            ]"#,
        )
        .unwrap();
        let conflicts = km.conflicts();
        assert!(conflicts.iter().any(|c| {
            c.sequence == KeyChord::parse_sequence("ctrl+s").unwrap()
                && c.commands
                    .contains(&"workbench.action.files.save".to_string())
                && c.commands.contains(&"custom.otherSave".to_string())
        }));
    }

    #[test]
    fn ctrl_b_toggles_sidebar_only_when_terminal_not_focused() {
        let km = Keymap::from_preset(Preset::Vscode);
        let mut resolver = KeymapResolver::new();
        let chord = KeyChord::parse("ctrl+b").unwrap();

        let in_terminal = ctx_with(&[("terminalFocus", true)], &[]);
        assert_eq!(
            resolver.resolve(&km, chord.clone(), &in_terminal),
            ResolveOutcome::NoMatch
        );

        let outside_terminal = ctx_with(&[("terminalFocus", false)], &[]);
        assert_eq!(
            resolver.resolve(&km, chord, &outside_terminal),
            ResolveOutcome::Matched("workbench.action.toggleSidebarVisibility".to_string())
        );
    }

    #[test]
    fn ctrl_j_launches_agent_and_ctrl_shift_colon_opens_terminal() {
        let km = Keymap::from_preset(Preset::Vscode);
        let mut resolver = KeymapResolver::new();
        let ctx = ContextMap::new();

        let ctrl_j = KeyChord::parse("ctrl+j").unwrap();
        assert_eq!(
            resolver.resolve(&km, ctrl_j, &ctx),
            ResolveOutcome::Matched("agents.launch".to_string())
        );

        let ctrl_shift_colon = KeyChord::parse("ctrl+shift+:").unwrap();
        assert_eq!(
            resolver.resolve(&km, ctrl_shift_colon, &ctx),
            ResolveOutcome::Matched("workbench.action.terminal.new".to_string())
        );

        let ctrl_shift_semi = KeyChord::parse("ctrl+shift+;").unwrap();
        assert_eq!(
            resolver.resolve(&km, ctrl_shift_semi, &ctx),
            ResolveOutcome::Matched("workbench.action.terminal.new".to_string())
        );

        let ctrl_shift_l = KeyChord::parse("ctrl+shift+l").unwrap();
        assert_eq!(
            resolver.resolve(&km, ctrl_shift_l.clone(), &ctx),
            ResolveOutcome::Matched("workbench.view.agents".to_string())
        );
        let in_editor = ctx_with(&[("editorTextFocus", true)], &[]);
        assert_eq!(
            resolver.resolve(&km, ctrl_shift_l, &in_editor),
            ResolveOutcome::Matched("workbench.view.agents".to_string())
        );

        let ctrl_t = KeyChord::parse("ctrl+t").unwrap();
        assert_eq!(
            resolver.resolve(&km, ctrl_t, &ctx),
            ResolveOutcome::Matched("workbench.action.terminal.launch".to_string())
        );

        let ctrl_shift_t = KeyChord::parse("ctrl+shift+t").unwrap();
        assert_eq!(
            resolver.resolve(&km, ctrl_shift_t.clone(), &ctx),
            ResolveOutcome::Matched("workbench.action.terminal.new".to_string())
        );
        assert_eq!(
            resolver.resolve(&km, ctrl_shift_t, &in_editor),
            ResolveOutcome::Matched("workbench.action.terminal.new".to_string())
        );
    }

    #[test]
    fn ctrl_shift_b_and_w_resolve_terminal_and_workspace_switchers() {
        let km = Keymap::from_preset(Preset::Vscode);
        let mut resolver = KeymapResolver::new();
        let empty = ContextMap::new();
        let in_terminal = ctx_with(&[("terminalFocus", true)], &[]);

        for ctx in [&empty, &in_terminal] {
            let ctrl_shift_b = KeyChord::parse("ctrl+shift+b").unwrap();
            assert_eq!(
                resolver.resolve(&km, ctrl_shift_b, ctx),
                ResolveOutcome::Matched("workbench.action.terminal.switch".to_string())
            );
            let ctrl_shift_w = KeyChord::parse("ctrl+shift+w").unwrap();
            assert_eq!(
                resolver.resolve(&km, ctrl_shift_w, ctx),
                ResolveOutcome::Matched("workbench.action.workspace.switch".to_string())
            );
        }

        // Existing Ctrl+B (!terminalFocus) and Ctrl+W (closeActiveEditor) remain intact.
        assert_eq!(
            resolver.resolve(&km, KeyChord::parse("ctrl+b").unwrap(), &empty),
            ResolveOutcome::Matched("workbench.action.toggleSidebarVisibility".to_string())
        );
        assert_eq!(
            resolver.resolve(&km, KeyChord::parse("ctrl+b").unwrap(), &in_terminal),
            ResolveOutcome::NoMatch
        );
        assert_eq!(
            resolver.resolve(&km, KeyChord::parse("ctrl+w").unwrap(), &empty),
            ResolveOutcome::Matched("workbench.action.closeActiveEditor".to_string())
        );

        // macOS preset maps Cmd+Shift+B and Cmd+Shift+W.
        let mac_km = Keymap::from_preset(Preset::Macos);
        assert_eq!(
            resolver.resolve(&mac_km, KeyChord::parse("cmd+shift+b").unwrap(), &in_terminal),
            ResolveOutcome::Matched("workbench.action.terminal.switch".to_string())
        );
        assert_eq!(
            resolver.resolve(&mac_km, KeyChord::parse("cmd+shift+w").unwrap(), &in_terminal),
            ResolveOutcome::Matched("workbench.action.workspace.switch".to_string())
        );
    }
}
