//! LSP and ESLint integration for the workbench: client lifecycle and document sync,
//! diagnostics, the editor-facing LSP actions (definition, hover, formatting, references,
//! completion), and the problems list.

use std::path::{Path, PathBuf};

use gpui::{Context, Entity, Window};
use lsp_client::{
    eslint_lsp_candidates, is_eslint_language, run_eslint_cli,
    server_candidates_for_language_trusted, server_key_for_language, Diagnostic, LspClient,
};

use super::{PaletteMode, Workbench, MAX_LSP_SYNC_BYTES};
use crate::editor::EditorView;

impl Workbench {
    pub(super) fn run_eslint_cli_for_editor(
        &self,
        editor: &Entity<EditorView>,
        cx: &mut Context<Self>,
    ) {
        let (path_opt, lang_id, text, len) = {
            let v = editor.read(cx);
            (
                v.file_path().cloned(),
                v.language().lsp_id(),
                v.buffer_text(),
                v.buffer_len(),
            )
        };
        let Some(path) = path_opt else {
            return;
        };
        if !is_eslint_language(lang_id) || len > MAX_LSP_SYNC_BYTES {
            return;
        }
        let root = self.workspace_dir().map(Path::to_path_buf);
        let trusted = root
            .as_deref()
            .is_some_and(|r| self.is_workspace_trusted(r));
        let gen = self.workspace_gen;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    run_eslint_cli(&path, &text, root.as_deref(), trusted)
                        .map(|diags| (path, diags))
                })
                .await;
            let (path, diags) = match result {
                Ok(pair) => pair,
                Err(err) => {
                    if err != "eslint binary not found" {
                        let _ = this.update(cx, |wb, cx| {
                            if wb.workspace_gen == gen {
                                wb.notice = Some(format!("ESLint: {err}"));
                                cx.notify();
                            }
                        });
                    }
                    return;
                }
            };
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen {
                    return;
                }
                if diags.is_empty() {
                    wb.eslint_diags.remove(&path);
                } else {
                    wb.eslint_diags.insert(path, diags);
                }
                wb.sync_active_diagnostics(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn ensure_lsp_for_editor(
        &mut self,
        editor: &Entity<EditorView>,
        cx: &mut Context<Self>,
    ) {
        let view = editor.read(cx);
        let Some(path) = view.file_path().cloned() else {
            return;
        };
        let lang_id = view.language().lsp_id();
        let server_key = server_key_for_language(lang_id);
        if server_key.is_empty() {
            return;
        }
        let root_opt = self.workspace_dir().map(Path::to_path_buf);
        let trusted = root_opt
            .as_deref()
            .is_some_and(|r| self.is_workspace_trusted(r));

        if let Some(client) = self.lsp_clients.get(server_key) {
            if view.buffer_len() <= MAX_LSP_SYNC_BYTES {
                client.did_open(&path, lang_id, &view.buffer_text());
            }
        } else if self.lsp_attempted.insert(server_key.to_string()) {
            if let Some(root) = root_opt.clone() {
                let candidates =
                    server_candidates_for_language_trusted(lang_id, Some(&root), trusted);
                if !candidates.is_empty() {
                    let gen = self.workspace_gen;
                    let key_owned = server_key.to_string();
                    let weak_editor = editor.downgrade();
                    let path_clone = path.clone();
                    cx.spawn(async move |this, cx| {
                        let started = cx
                            .background_executor()
                            .spawn(async move {
                                for (bin, args) in candidates {
                                    if let Ok(client) = LspClient::start(&bin, args, &root) {
                                        return Some(client);
                                    }
                                }
                                None
                            })
                            .await;
                        let Some(client) = started else {
                            return;
                        };
                        let _ = this.update(cx, |wb, cx| {
                            if wb.workspace_gen != gen {
                                return;
                            }
                            if let Some(ed) = weak_editor.upgrade() {
                                let v = ed.read(cx);
                                if v.buffer_len() <= MAX_LSP_SYNC_BYTES {
                                    client.did_open(&path_clone, lang_id, &v.buffer_text());
                                }
                            }
                            wb.lsp_clients.insert(key_owned, client);
                        });
                    })
                    .detach();
                }
            }
        }

        if is_eslint_language(lang_id) {
            if let Some(eslint_client) = self.lsp_clients.get("eslint") {
                if view.buffer_len() <= MAX_LSP_SYNC_BYTES {
                    eslint_client.did_open(&path, lang_id, &view.buffer_text());
                }
            } else if self.lsp_attempted.insert("eslint".to_string()) {
                if let Some(root) = root_opt {
                    let candidates = eslint_lsp_candidates(Some(&root), trusted);
                    let gen = self.workspace_gen;
                    let weak_editor = editor.downgrade();
                    let path_clone = path.clone();
                    cx.spawn(async move |this, cx| {
                        let started = cx
                            .background_executor()
                            .spawn(async move {
                                for (bin, args) in candidates {
                                    if let Ok(client) = LspClient::start(&bin, args, &root) {
                                        return Some(client);
                                    }
                                }
                                None
                            })
                            .await;
                        let _ = this.update(cx, |wb, cx| {
                            if wb.workspace_gen != gen {
                                return;
                            }
                            if let Some(client) = started {
                                if let Some(ed) = weak_editor.upgrade() {
                                    let v = ed.read(cx);
                                    if v.buffer_len() <= MAX_LSP_SYNC_BYTES {
                                        client.did_open(&path_clone, lang_id, &v.buffer_text());
                                    }
                                }
                                wb.eslint_diags.clear();
                                wb.lsp_clients.insert("eslint".to_string(), client);
                            } else if let Some(ed) = weak_editor.upgrade() {
                                wb.run_eslint_cli_for_editor(&ed, cx);
                            }
                        });
                    })
                    .detach();
                }
            } else {
                self.run_eslint_cli_for_editor(editor, cx);
            }
        }
    }

    pub(super) fn sync_active_diagnostics(&self, cx: &mut Context<Self>) {
        let Some(editor) = self.tabs.get(self.active_tab).cloned() else {
            return;
        };
        let (path_opt, lang_id) = {
            let v = editor.read(cx);
            (v.file_path().cloned(), v.language().lsp_id())
        };
        let Some(path) = path_opt else {
            return;
        };
        let server_key = server_key_for_language(lang_id);
        let mut merged = Vec::new();
        if let Some(client) = self.lsp_clients.get(server_key) {
            merged.extend(client.diagnostics_for(&path));
        }
        if is_eslint_language(lang_id) {
            if let Some(eslint_client) = self.lsp_clients.get("eslint") {
                merged.extend(eslint_client.diagnostics_for(&path));
            } else if let Some(cli_diags) = self.eslint_diags.get(&path) {
                merged.extend(cli_diags.iter().cloned());
            }
        }
        if !merged.is_empty()
            || self.lsp_clients.contains_key(server_key)
            || self.lsp_clients.contains_key("eslint")
            || !editor.read(cx).diagnostics.is_empty()
        {
            editor.update(cx, |e, cx| e.set_diagnostics(merged, cx));
        }
    }

    pub(super) fn notify_lsp_tab_closed(
        &mut self,
        path: Option<PathBuf>,
        lang_id: &str,
        cx: &Context<Self>,
    ) {
        let server_key = server_key_for_language(lang_id);
        if server_key.is_empty() {
            return;
        }
        if let Some(path) = path {
            let still_open = self
                .tabs
                .iter()
                .chain(self.split_editor.iter())
                .any(|e| e.read(cx).file_path().is_some_and(|p| p == &path));
            if !still_open {
                if let Some(client) = self.lsp_clients.get(server_key) {
                    client.did_close(&path);
                }
            }
        }
        let any_using_server = self
            .tabs
            .iter()
            .chain(self.split_editor.iter())
            .any(|e| server_key_for_language(e.read(cx).language().lsp_id()) == server_key);
        if !any_using_server {
            self.lsp_clients.remove(server_key);
            self.lsp_attempted.remove(server_key);
        }
    }

    /// Go to Definition for the symbol under the cursor (`editor.action.revealDefinition`).
    pub(super) fn goto_definition_at_cursor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
            let (path_opt, lang_id, text, (ln, col)) = {
                let v = editor.read(cx);
                (
                    v.file_path().cloned(),
                    v.language().lsp_id(),
                    v.buffer_text(),
                    v.cursor_line_col(),
                )
            };
            let server_key = server_key_for_language(lang_id);
            if let (Some(path), Some(client)) = (path_opt, self.lsp_clients.get(server_key)) {
                client.did_change(&path, &text);
                if let Some(loc) = client.definition(&path, ln - 1, col - 1) {
                    self.open_or_focus_file(loc.path, window, cx);
                    self.with_active_editor(window, cx, |e, w, cx| {
                        e.goto_line(loc.line + 1, loc.col + 1, w, cx)
                    });
                } else {
                    self.notice = Some("No definition found".to_string());
                }
            } else {
                self.notice = Some("No LSP server active for this file".to_string());
            }
            cx.notify();
        }
    }

    /// Show LSP hover text, or the diagnostic under the cursor (`editor.action.showHover`).
    pub(super) fn hover_at_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
            let (path_opt, lang_id, text, (ln, col), diag_msg) = {
                let v = editor.read(cx);
                (
                    v.file_path().cloned(),
                    v.language().lsp_id(),
                    v.buffer_text(),
                    v.cursor_line_col(),
                    v.diagnostic_at_cursor().map(|d| d.message.clone()),
                )
            };
            let server_key = server_key_for_language(lang_id);
            let hover =
                if let (Some(path), Some(client)) = (path_opt, self.lsp_clients.get(server_key)) {
                    client.did_change(&path, &text);
                    client.hover(&path, ln - 1, col - 1)
                } else {
                    None
                };
            if let Some(doc) = hover {
                editor.update(cx, |e, cx| e.show_hover(doc, cx));
            } else if let Some(msg) = diag_msg {
                editor.update(cx, |e, cx| e.show_hover(msg, cx));
            } else {
                self.notice = Some("No hover information available".to_string());
            }
            cx.notify();
        }
    }

    /// Formats `editor` asynchronously using project-local Prettier/ESLint/rustfmt/gofmt/PHP
    /// after validating syntax for the file type, with edit-version and workspace-gen guards.
    pub(super) fn format_tab_async(
        &mut self,
        editor: Entity<EditorView>,
        save_after: bool,
        cx: &mut Context<Self>,
    ) {
        let (path_opt, lang_id, text, edit_version, tab_size, insert_spaces) = {
            let v = editor.read(cx);
            (
                v.file_path().cloned(),
                v.language().lsp_id(),
                v.buffer_text(),
                v.edit_version(),
                v.tab_size,
                v.insert_spaces,
            )
        };
        let Some(path) = path_opt else {
            return;
        };
        let workspace_root = self.workspace_dir().map(Path::to_path_buf);
        let gen = self.workspace_gen;
        cx.spawn(async move |this, cx| {
            let path_bg = path.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    workspace::format_source(&path_bg, &text, workspace_root.as_deref())
                })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen {
                    return;
                }
                if editor.read(cx).edit_version() != edit_version {
                    return;
                }
                match outcome {
                    workspace::FormatOutcome::Formatted {
                        text: formatted,
                        formatter,
                    } => {
                        if editor.update(cx, |e, cx| {
                            e.replace_document_text(&formatted, save_after, cx)
                        }) {
                            wb.notice = Some(format!("Formatted with {formatter}"));
                            if save_after {
                                wb.refresh_git_for_path(&path, cx);
                            }
                        }
                    }
                    workspace::FormatOutcome::Unchanged { formatter } => {
                        if !save_after {
                            wb.notice = Some(format!("Already formatted ({formatter})"));
                        }
                    }
                    workspace::FormatOutcome::SyntaxError(err) => {
                        wb.notice = Some(format!("Format skipped (syntax): {err}"));
                    }
                    workspace::FormatOutcome::ToolError(err) => {
                        wb.notice = Some(format!("Format error: {err}"));
                    }
                    workspace::FormatOutcome::NoFormatter => {
                        let server_key = server_key_for_language(lang_id);
                        if let Some(client) = wb.lsp_clients.get(server_key) {
                            let current_text = editor.read(cx).buffer_text();
                            client.did_change(&path, &current_text);
                            let edits = client.format_document(&path, tab_size, insert_spaces);
                            if !edits.is_empty() {
                                let formatted =
                                    lsp_client::apply_text_edits(&current_text, &edits);
                                if editor.update(cx, |e, cx| {
                                    e.replace_document_text(&formatted, save_after, cx)
                                }) {
                                    wb.notice = Some("Formatted with LSP".to_string());
                                    if save_after {
                                        wb.refresh_git_for_path(&path, cx);
                                    }
                                }
                            } else if !save_after {
                                wb.notice = Some("Already formatted (LSP)".to_string());
                            }
                        } else if !save_after {
                            wb.notice = Some("No formatter active for this file".to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Format the active document via project-local formatter or LSP (`editor.action.formatDocument`).
    pub(super) fn format_active_document(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
            if editor.read(cx).file_path().is_some() {
                self.format_tab_async(editor, false, cx);
            } else {
                self.notice = Some("Save the file first to format it".to_string());
                cx.notify();
            }
        }
    }

    /// List references to the symbol under the cursor (`editor.action.goToReferences`).
    pub(super) fn find_references_at_cursor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
            let (path_opt, lang_id, text, (ln, col)) = {
                let v = editor.read(cx);
                (
                    v.file_path().cloned(),
                    v.language().lsp_id(),
                    v.buffer_text(),
                    v.cursor_line_col(),
                )
            };
            let server_key = server_key_for_language(lang_id);
            if let (Some(path), Some(client)) = (path_opt, self.lsp_clients.get(server_key)) {
                client.did_change(&path, &text);
                let refs = client.references(&path, ln - 1, col - 1);
                if !refs.is_empty() {
                    self.reference_items = refs;
                    self.open_palette(PaletteMode::References, window, cx);
                } else {
                    self.notice = Some("No references found".to_string());
                }
            } else {
                self.notice = Some("No LSP server active for this file".to_string());
            }
            cx.notify();
        }
    }

    /// Show LSP and local completions at the cursor (`editor.action.triggerSuggest`).
    pub(super) fn trigger_suggest_at_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.tabs.get(self.active_tab).cloned() {
            let (path_opt, lang_id, text, (ln, col), local_items) = {
                let v = editor.read(cx);
                let (_, prefix) = v.word_prefix_at_cursor();
                let local = v.local_completions(&prefix);
                (
                    v.file_path().cloned(),
                    v.language().lsp_id(),
                    v.buffer_text(),
                    v.cursor_line_col(),
                    local,
                )
            };
            let server_key = server_key_for_language(lang_id);
            let mut items = Vec::new();
            let mut seen = std::collections::HashSet::new();
            if let (Some(path), Some(client)) = (path_opt, self.lsp_clients.get(server_key)) {
                client.did_change(&path, &text);
                for item in client.completion(&path, ln - 1, col - 1) {
                    if seen.insert(item.label.clone()) {
                        items.push(item);
                    }
                }
            }
            for item in local_items {
                if seen.insert(item.label.clone()) {
                    items.push(item);
                }
            }
            if !items.is_empty() {
                editor.update(cx, |e, cx| e.show_inline_completions(items, cx));
            } else {
                self.notice = Some("No completions available".to_string());
                cx.notify();
            }
        }
    }

    /// Collects LSP and ESLint diagnostics for the problems palette, sorted by path, line, and column.
    pub(super) fn collect_problems(&self) -> Vec<(PathBuf, Diagnostic)> {
        let mut problems = Vec::new();
        for client in self.lsp_clients.values() {
            problems.extend(client.all_diagnostics());
        }
        for (path, diags) in &self.eslint_diags {
            for d in diags {
                problems.push((path.clone(), d.clone()));
            }
        }
        sort_problems(&mut problems);
        problems
    }
}

/// Sorts diagnostics by file path, then line, then start column.
fn sort_problems(problems: &mut [(PathBuf, Diagnostic)]) {
    problems.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.line.cmp(&b.1.line))
            .then_with(|| a.1.start_col.cmp(&b.1.start_col))
    });
}

#[cfg(test)]
mod tests {
    use lsp_client::DiagnosticSeverity;

    use super::*;

    fn problem(path: &str, line: usize, start_col: usize, message: &str) -> (PathBuf, Diagnostic) {
        (
            PathBuf::from(path),
            Diagnostic {
                line,
                start_col,
                end_col: start_col + 1,
                severity: DiagnosticSeverity::Error,
                message: message.to_string(),
            },
        )
    }

    #[test]
    fn problems_sort_by_path_then_line_then_column() {
        let mut problems = vec![
            problem("b.rs", 1, 0, "b-1-0"),
            problem("a.rs", 9, 2, "a-9-2"),
            problem("a.rs", 3, 5, "a-3-5"),
            problem("a.rs", 3, 1, "a-3-1"),
        ];
        sort_problems(&mut problems);
        let order: Vec<&str> = problems.iter().map(|(_, d)| d.message.as_str()).collect();
        assert_eq!(order, ["a-3-1", "a-3-5", "a-9-2", "b-1-0"]);
    }
}
