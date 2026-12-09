//! Inline completions: the suggestion list shown while typing, accepting a suggestion,
//! and instant local completions built from buffer words plus language keyword tables.

use gpui::{Context, Window};
use syntax::Language;

use super::EditorView;

impl EditorView {
    /// Replaces the typed identifier prefix at the cursor with `label`.
    pub fn accept_completion(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (range, _) = self.word_prefix_at_cursor();
        self.marked_range = None;
        self.inline_completions.clear();
        self.inline_selected = 0;
        self.buffer.break_undo_group();
        if self.buffer.replace(range.clone(), label).is_ok() {
            self.selections.set_cursor(range.start + label.len());
            self.edit_version = self.edit_version.wrapping_add(1);
            self.status_message = None;
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    pub fn show_inline_completions(
        &mut self,
        mut items: Vec<lsp_client::CompletionItem>,
        cx: &mut Context<Self>,
    ) {
        items.truncate(12);
        self.inline_completions = items;
        self.inline_selected = 0;
        cx.notify();
    }

    pub(super) fn refresh_inline_completions(&mut self) {
        if self.selections.len() != 1 || !self.selections.primary().is_empty() {
            self.inline_completions.clear();
            self.inline_selected = 0;
            return;
        }
        let (_, prefix) = self.word_prefix_at_cursor();
        if prefix.len() >= 2 {
            let mut items = self.local_completions(&prefix);
            items.truncate(8);
            self.inline_completions = items;
            self.inline_selected = 0;
        } else {
            self.inline_completions.clear();
            self.inline_selected = 0;
        }
    }

    /// Instant local completions combining buffer identifiers + language-specific
    /// keywords, React/TS/JS APIs, HTML tags/attributes, and CSS properties.
    pub fn local_completions(&self, prefix: &str) -> Vec<lsp_client::CompletionItem> {
        let prefix_lc = prefix.to_ascii_lowercase();
        let mut seen = std::collections::HashSet::new();
        let mut items = Vec::new();

        let mut push = |label: &str, detail: &str| {
            if label.len() <= 1 || label == prefix {
                return;
            }
            if !prefix_lc.is_empty() && !label.to_ascii_lowercase().contains(&prefix_lc) {
                return;
            }
            if seen.insert(label.to_string()) {
                items.push(lsp_client::CompletionItem {
                    label: label.to_string(),
                    detail: Some(detail.to_string()),
                });
            }
        };

        // 1. Buffer words (always relevant in any language)
        let buf_text = self.buffer.text();
        let mut word_start: Option<usize> = None;
        for (idx, ch) in buf_text.char_indices() {
            let is_word = ch.is_alphanumeric() || matches!(ch, '_' | '$');
            match (word_start, is_word) {
                (None, true) if !ch.is_ascii_digit() => word_start = Some(idx),
                (Some(s), false) => {
                    push(&buf_text[s..idx], "identifier");
                    word_start = None;
                }
                _ => {}
            }
        }
        if let Some(s) = word_start {
            push(&buf_text[s..], "identifier");
        }

        // 2. Language-specific built-ins & snippets
        match self.language {
            Language::TypeScript
            | Language::TypeScriptReact
            | Language::JavaScript
            | Language::JavaScriptReact => {
                for &(kw, det) in TS_JS_COMPLETIONS {
                    push(kw, det);
                }
                if self.language.is_markup_or_jsx() {
                    for &(tag, det) in JSX_HTML_COMPLETIONS {
                        push(tag, det);
                    }
                }
            }
            Language::Html => {
                for &(tag, det) in JSX_HTML_COMPLETIONS {
                    push(tag, det);
                }
            }
            Language::Css => {
                for &(prop, det) in CSS_COMPLETIONS {
                    push(prop, det);
                }
            }
            Language::Rust => {
                for &(kw, det) in RUST_COMPLETIONS {
                    push(kw, det);
                }
            }
            _ => {}
        }

        // Rank prefix matches ahead of substring matches.
        items.sort_by(|a, b| {
            let a_starts = a.label.to_ascii_lowercase().starts_with(&prefix_lc);
            let b_starts = b.label.to_ascii_lowercase().starts_with(&prefix_lc);
            b_starts
                .cmp(&a_starts)
                .then_with(|| a.label.len().cmp(&b.label.len()))
                .then_with(|| a.label.cmp(&b.label))
        });
        items.truncate(40);
        items
    }
}

const TS_JS_COMPLETIONS: &[(&str, &str)] = &[
    ("const", "keyword"),
    ("let", "keyword"),
    ("function", "keyword"),
    ("return", "keyword"),
    ("async", "keyword"),
    ("await", "keyword"),
    ("import", "keyword"),
    ("export", "keyword"),
    ("export default", "snippet"),
    ("interface", "typescript"),
    ("type", "typescript"),
    ("enum", "typescript"),
    ("readonly", "typescript"),
    ("console.log", "method"),
    ("console.error", "method"),
    ("console.warn", "method"),
    ("Promise", "builtin"),
    ("Array", "builtin"),
    ("Object", "builtin"),
    ("Record", "typescript"),
    ("Partial", "typescript"),
    ("Required", "typescript"),
    ("Pick", "typescript"),
    ("Omit", "typescript"),
    ("useState", "react hook"),
    ("useEffect", "react hook"),
    ("useMemo", "react hook"),
    ("useCallback", "react hook"),
    ("useRef", "react hook"),
    ("useContext", "react hook"),
    ("useReducer", "react hook"),
    ("document.querySelector", "dom"),
    ("window", "global"),
    ("fetch", "web api"),
    ("JSON.stringify", "method"),
    ("JSON.parse", "method"),
    ("setTimeout", "global"),
    ("setInterval", "global"),
    ("addEventListener", "method"),
    ("preventDefault", "method"),
    ("stopPropagation", "method"),
];

const JSX_HTML_COMPLETIONS: &[(&str, &str)] = &[
    ("div", "html tag"),
    ("span", "html tag"),
    ("section", "html tag"),
    ("main", "html tag"),
    ("header", "html tag"),
    ("footer", "html tag"),
    ("nav", "html tag"),
    ("article", "html tag"),
    ("button", "html tag"),
    ("input", "html tag"),
    ("form", "html tag"),
    ("label", "html tag"),
    ("select", "html tag"),
    ("option", "html tag"),
    ("textarea", "html tag"),
    ("table", "html tag"),
    ("thead", "html tag"),
    ("tbody", "html tag"),
    ("ul", "html tag"),
    ("ol", "html tag"),
    ("li", "html tag"),
    ("img", "html tag"),
    ("script", "html tag"),
    ("style", "html tag"),
    ("link", "html tag"),
    ("meta", "html tag"),
    ("className", "jsx prop"),
    ("onClick", "jsx event"),
    ("onChange", "jsx event"),
    ("onSubmit", "jsx event"),
    ("onKeyDown", "jsx event"),
    ("placeholder", "attribute"),
    ("disabled", "attribute"),
    ("href", "attribute"),
    ("src", "attribute"),
    ("alt", "attribute"),
    ("children", "react prop"),
];

const CSS_COMPLETIONS: &[(&str, &str)] = &[
    ("display", "css property"),
    ("flex-direction", "css property"),
    ("justify-content", "css property"),
    ("align-items", "css property"),
    ("grid-template-columns", "css property"),
    ("gap", "css property"),
    ("padding", "css property"),
    ("margin", "css property"),
    ("width", "css property"),
    ("height", "css property"),
    ("background-color", "css property"),
    ("color", "css property"),
    ("border", "css property"),
    ("border-radius", "css property"),
    ("font-size", "css property"),
    ("font-weight", "css property"),
    ("font-family", "css property"),
    ("position", "css property"),
    ("overflow", "css property"),
    ("cursor", "css property"),
    ("transition", "css property"),
    ("box-shadow", "css property"),
    ("z-index", "css property"),
];

const RUST_COMPLETIONS: &[(&str, &str)] = &[
    ("fn", "keyword"),
    ("pub", "keyword"),
    ("struct", "keyword"),
    ("enum", "keyword"),
    ("impl", "keyword"),
    ("trait", "keyword"),
    ("match", "keyword"),
    ("Option", "std"),
    ("Result", "std"),
    ("Vec", "std"),
    ("String", "std"),
    ("HashMap", "std"),
    ("println!", "macro"),
    ("format!", "macro"),
    ("unwrap_or_default", "method"),
];
