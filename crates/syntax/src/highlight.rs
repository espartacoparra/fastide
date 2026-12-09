//! Stateful, pure-Rust multi-language syntax highlighter with granular tokens
//! for Rust, TypeScript/TSX (React/Next/Nest), JavaScript/JSX, HTML, CSS/SCSS,
//! Vue/Nuxt SFCs, PHP, Go, Python, JSON, TOML, and Markdown.

use crate::{HighlightSpan, Language, TokenKind};

/// Active embedded section inside a Vue Single-File Component (`.vue`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VueSection {
    #[default]
    Root,
    Template,
    Script,
    Style,
}

/// Multi-line lexer state threaded from one line to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineState {
    pub in_block_comment: bool,
    pub in_html_comment: bool,
    pub in_template_string: bool,
    pub vue_section: VueSection,
    pub in_php: bool,
}

/// Fast state transition for lines above the visible viewport (avoids allocating spans
/// when only multi-line section/comment state is needed).
pub fn advance_line_state(line: &str, lang: Language, state: LineState) -> LineState {
    match lang {
        Language::PlainText | Language::Markdown => state,
        _ => highlight_line_with_state(line, lang, state).1,
    }
}

/// Highlights an entire slice of lines with stateful multi-line tracking
/// (block comments, HTML comments, template literals, Vue SFC sections, PHP tags).
pub fn highlight_document(lines: &[&str], lang: Language) -> Vec<Vec<HighlightSpan>> {
    let mut state = LineState::default();
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let (spans, next) = highlight_line_with_state(line, lang, state);
        out.push(spans);
        state = next;
    }
    out
}

/// Highlights a single line with incoming `state`, returning contiguous UTF-8
/// byte spans covering `0..line.len()` and the updated `LineState`.
pub fn highlight_line_with_state(
    line: &str,
    lang: Language,
    mut state: LineState,
) -> (Vec<HighlightSpan>, LineState) {
    if line.is_empty() {
        return (Vec::new(), state);
    }

    match lang {
        Language::PlainText => (
            vec![HighlightSpan {
                range: 0..line.len(),
                kind: TokenKind::Plain,
            }],
            state,
        ),
        Language::Markdown => (highlight_markdown(line), state),
        Language::Html => highlight_html_line(line, state, false),
        Language::Css => highlight_css_line(line, state),
        Language::Vue => highlight_vue_line(line, &mut state),
        Language::Php => highlight_php_line(line, &mut state),
        _ => highlight_code_line(line, lang, state),
    }
}

fn push_span(spans: &mut Vec<HighlightSpan>, start: usize, end: usize, kind: TokenKind) {
    if start >= end {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.kind == kind && last.range.end == start {
            last.range.end = end;
            return;
        }
    }
    spans.push(HighlightSpan {
        range: start..end,
        kind,
    });
}

fn highlight_vue_line(line: &str, state: &mut LineState) -> (Vec<HighlightSpan>, LineState) {
    let trimmed = line.trim().to_ascii_lowercase();
    if trimmed.starts_with("<template") {
        let (spans, _) = highlight_html_line(line, *state, true);
        if !trimmed.contains("</template>") {
            state.vue_section = VueSection::Template;
        }
        return (spans, *state);
    }
    if trimmed.starts_with("</template>") {
        state.vue_section = VueSection::Root;
        let (spans, _) = highlight_html_line(line, *state, true);
        return (spans, *state);
    }
    if trimmed.starts_with("<script") {
        let (spans, _) = highlight_html_line(line, *state, true);
        if !trimmed.contains("</script>") {
            state.vue_section = VueSection::Script;
        }
        return (spans, *state);
    }
    if trimmed.starts_with("</script>") {
        state.vue_section = VueSection::Root;
        state.in_block_comment = false;
        state.in_template_string = false;
        let (spans, _) = highlight_html_line(line, *state, true);
        return (spans, *state);
    }
    if trimmed.starts_with("<style") {
        let (spans, _) = highlight_html_line(line, *state, true);
        if !trimmed.contains("</style>") {
            state.vue_section = VueSection::Style;
        }
        return (spans, *state);
    }
    if trimmed.starts_with("</style>") {
        state.vue_section = VueSection::Root;
        state.in_block_comment = false;
        let (spans, _) = highlight_html_line(line, *state, true);
        return (spans, *state);
    }

    match state.vue_section {
        VueSection::Script => highlight_code_line(line, Language::TypeScript, *state),
        VueSection::Style => highlight_css_line(line, *state),
        VueSection::Template | VueSection::Root => highlight_html_line(line, *state, true),
    }
}

fn highlight_php_line(line: &str, state: &mut LineState) -> (Vec<HighlightSpan>, LineState) {
    let mut spans = Vec::new();
    let mut pos = 0usize;

    while pos < line.len() {
        if !state.in_php {
            if let Some(rel) = line[pos..].find("<?") {
                let tag_start = pos + rel;
                if tag_start > pos {
                    let (sub, next) = highlight_html_line(&line[pos..tag_start], *state, false);
                    *state = next;
                    for s in sub {
                        push_span(&mut spans, pos + s.range.start, pos + s.range.end, s.kind);
                    }
                }
                let tag_len = if line[tag_start..].starts_with("<?php") {
                    5
                } else if line[tag_start..].starts_with("<?=") {
                    3
                } else {
                    2
                };
                push_span(&mut spans, tag_start, tag_start + tag_len, TokenKind::Macro);
                state.in_php = true;
                pos = tag_start + tag_len;
            } else {
                let (sub, next) = highlight_html_line(&line[pos..], *state, false);
                *state = next;
                for s in sub {
                    push_span(&mut spans, pos + s.range.start, pos + s.range.end, s.kind);
                }
                break;
            }
        } else if let Some(rel) = line[pos..].find("?>") {
            let tag_start = pos + rel;
            if tag_start > pos {
                let (sub, next) = highlight_code_line(&line[pos..tag_start], Language::Php, *state);
                *state = next;
                for s in sub {
                    push_span(&mut spans, pos + s.range.start, pos + s.range.end, s.kind);
                }
            }
            push_span(&mut spans, tag_start, tag_start + 2, TokenKind::Macro);
            state.in_php = false;
            pos = tag_start + 2;
        } else {
            let (sub, next) = highlight_code_line(&line[pos..], Language::Php, *state);
            *state = next;
            for s in sub {
                push_span(&mut spans, pos + s.range.start, pos + s.range.end, s.kind);
            }
            break;
        }
    }

    (spans, *state)
}

fn highlight_markdown(line: &str) -> Vec<HighlightSpan> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![HighlightSpan {
            range: 0..line.len(),
            kind: TokenKind::Heading,
        }];
    }
    if trimmed.starts_with("```") {
        return vec![HighlightSpan {
            range: 0..line.len(),
            kind: TokenKind::Attribute,
        }];
    }
    if trimmed.starts_with('>') {
        return vec![HighlightSpan {
            range: 0..line.len(),
            kind: TokenKind::Comment,
        }];
    }
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'`' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::String);
        } else {
            let start = i;
            i += line[i..].chars().next().map_or(1, char::len_utf8);
            push_span(&mut spans, start, i, TokenKind::Plain);
        }
    }
    spans
}

fn highlight_html_line(
    line: &str,
    mut state: LineState,
    vue_directives: bool,
) -> (Vec<HighlightSpan>, LineState) {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;

    if state.in_html_comment {
        if let Some(end) = line.find("-->") {
            push_span(&mut spans, 0, end + 3, TokenKind::Comment);
            state.in_html_comment = false;
            i = end + 3;
        } else {
            push_span(&mut spans, 0, line.len(), TokenKind::Comment);
            return (spans, state);
        }
    }

    while i < bytes.len() {
        // HTML comment `<!-- ... -->`
        if bytes[i..].starts_with(b"<!--") {
            let start = i;
            if let Some(rel) = line[i + 4..].find("-->") {
                i = i + 4 + rel + 3;
                push_span(&mut spans, start, i, TokenKind::Comment);
            } else {
                push_span(&mut spans, start, bytes.len(), TokenKind::Comment);
                state.in_html_comment = true;
                break;
            }
            continue;
        }

        // Vue mustache interpolation `{{ ... }}`
        if vue_directives && bytes[i..].starts_with(b"{{") {
            push_span(&mut spans, i, i + 2, TokenKind::Macro);
            i += 2;
            let expr_start = i;
            if let Some(rel) = line[i..].find("}}") {
                let expr_end = i + rel;
                let (expr_spans, _) = highlight_code_line(
                    &line[expr_start..expr_end],
                    Language::TypeScript,
                    LineState::default(),
                );
                for s in expr_spans {
                    push_span(
                        &mut spans,
                        expr_start + s.range.start,
                        expr_start + s.range.end,
                        s.kind,
                    );
                }
                push_span(&mut spans, expr_end, expr_end + 2, TokenKind::Macro);
                i = expr_end + 2;
                continue;
            }
        }

        // Tag `<...>`
        if bytes[i] == b'<' {
            let start = i;
            i += 1;
            if i < bytes.len() && (bytes[i] == b'/' || bytes[i] == b'!') {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Punctuation);

            // Tag name
            let name_start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':'))
            {
                i += 1;
            }
            if i > name_start {
                let tag_name = &line[name_start..i];
                let is_component = tag_name
                    .chars()
                    .next()
                    .is_some_and(char::is_uppercase);
                push_span(
                    &mut spans,
                    name_start,
                    i,
                    if is_component {
                        TokenKind::Type
                    } else {
                        TokenKind::Tag
                    },
                );
            }

            // Inside tag: attributes, values, `>` / `/>`
            while i < bytes.len() {
                if bytes[i] == b'>' {
                    push_span(&mut spans, i, i + 1, TokenKind::Punctuation);
                    i += 1;
                    break;
                }
                if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'>' {
                    push_span(&mut spans, i, i + 2, TokenKind::Punctuation);
                    i += 2;
                    break;
                }
                if bytes[i].is_ascii_whitespace() {
                    let ws = i;
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    push_span(&mut spans, ws, i, TokenKind::Plain);
                } else if bytes[i] == b'"' || bytes[i] == b'\'' {
                    let quote = bytes[i];
                    let s_start = i;
                    i += 1;
                    while i < bytes.len() && bytes[i] != quote {
                        if bytes[i] == b'\\' && i + 1 < bytes.len() {
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    push_span(&mut spans, s_start, i, TokenKind::String);
                } else if bytes[i] == b'=' {
                    push_span(&mut spans, i, i + 1, TokenKind::Operator);
                    i += 1;
                } else {
                    let attr_start = i;
                    while i < bytes.len()
                        && !bytes[i].is_ascii_whitespace()
                        && !matches!(bytes[i], b'=' | b'>' | b'/' | b'"' | b'\'')
                    {
                        i += 1;
                    }
                    let attr = &line[attr_start..i];
                    let kind = if vue_directives
                        && (attr.starts_with("v-")
                            || attr.starts_with('@')
                            || attr.starts_with(':')
                            || attr.starts_with('#'))
                    {
                        TokenKind::Attribute
                    } else {
                        TokenKind::TagAttribute
                    };
                    push_span(&mut spans, attr_start, i, kind);
                }
            }
            continue;
        }

        let start = i;
        i += line[i..].chars().next().map_or(1, char::len_utf8);
        push_span(&mut spans, start, i, TokenKind::Plain);
    }

    (spans, state)
}

fn highlight_css_line(line: &str, mut state: LineState) -> (Vec<HighlightSpan>, LineState) {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;

    if state.in_block_comment {
        if let Some(end) = line.find("*/") {
            push_span(&mut spans, 0, end + 2, TokenKind::Comment);
            state.in_block_comment = false;
            i = end + 2;
        } else {
            push_span(&mut spans, 0, line.len(), TokenKind::Comment);
            return (spans, state);
        }
    }

    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let start = i;
            if let Some(rel) = line[i + 2..].find("*/") {
                i = i + 2 + rel + 2;
                push_span(&mut spans, start, i, TokenKind::Comment);
            } else {
                push_span(&mut spans, start, bytes.len(), TokenKind::Comment);
                state.in_block_comment = true;
                break;
            }
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            push_span(&mut spans, i, bytes.len(), TokenKind::Comment);
            break;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if i < bytes.len() {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::String);
            continue;
        }
        if bytes[i] == b'@' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_')) {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::ControlKeyword);
            continue;
        }
        if bytes[i] == b'$' || bytes[i..].starts_with(b"--") {
            let start = i;
            i += if bytes[i] == b'$' { 1 } else { 2 };
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_')) {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Variable);
            continue;
        }
        if bytes[i] == b'#' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_')) {
                i += 1;
            }
            let body = &line[start + 1..i];
            let is_hex_color = matches!(body.len(), 3 | 4 | 6 | 8)
                && body.bytes().all(|c| c.is_ascii_hexdigit());
            push_span(
                &mut spans,
                start,
                i,
                if is_hex_color {
                    TokenKind::Number
                } else {
                    TokenKind::Type
                },
            );
            continue;
        }
        if bytes[i] == b'.' && i + 1 < bytes.len() && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_')) {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Type);
            continue;
        }
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'%')) {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Number);
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_')) {
                i += 1;
            }
            let after = line[i..].trim_start();
            let kind = if after.starts_with(':') && !after.starts_with("::") {
                TokenKind::Property
            } else if after.starts_with('(') {
                TokenKind::Function
            } else {
                TokenKind::Keyword
            };
            push_span(&mut spans, start, i, kind);
            continue;
        }
        if matches!(bytes[i], b'{' | b'}' | b'(' | b')' | b'[' | b']' | b';' | b':' | b',') {
            push_span(&mut spans, i, i + 1, TokenKind::Punctuation);
            i += 1;
            continue;
        }
        let start = i;
        i += line[i..].chars().next().map_or(1, char::len_utf8);
        push_span(&mut spans, start, i, TokenKind::Plain);
    }

    (spans, state)
}

fn highlight_code_line(
    line: &str,
    lang: Language,
    mut state: LineState,
) -> (Vec<HighlightSpan>, LineState) {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;

    if state.in_block_comment {
        if let Some(end) = line.find("*/") {
            push_span(&mut spans, 0, end + 2, TokenKind::Comment);
            state.in_block_comment = false;
            i = end + 2;
        } else {
            push_span(&mut spans, 0, line.len(), TokenKind::Comment);
            return (spans, state);
        }
    }

    if state.in_template_string {
        let (next_i, closed) = scan_template_string_body(line, 0, &mut spans, lang);
        state.in_template_string = !closed;
        i = next_i;
    }

    let mut prev_was_member_op = false;

    while i < bytes.len() {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Plain);
            continue;
        }

        // Line comments
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            push_span(&mut spans, i, bytes.len(), TokenKind::Comment);
            break;
        }
        if b == b'#'
            && matches!(lang, Language::Python | Language::Toml | Language::Php)
            && !(lang == Language::Php && i + 1 < bytes.len() && bytes[i + 1] == b'[')
        {
            push_span(&mut spans, i, bytes.len(), TokenKind::Comment);
            break;
        }

        // Block comments `/* ... */`
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let start = i;
            if let Some(rel) = line[i + 2..].find("*/") {
                i = i + 2 + rel + 2;
                push_span(&mut spans, start, i, TokenKind::Comment);
            } else {
                push_span(&mut spans, start, bytes.len(), TokenKind::Comment);
                state.in_block_comment = true;
                break;
            }
            continue;
        }

        // Rust / PHP attributes `#[...]` / `#![...]`
        if b == b'#'
            && matches!(lang, Language::Rust | Language::Php)
            && ((i + 1 < bytes.len() && bytes[i + 1] == b'[')
                || (lang == Language::Rust
                    && i + 2 < bytes.len()
                    && bytes[i + 1] == b'!'
                    && bytes[i + 2] == b'['))
        {
            let start = i;
            let mut depth = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'[' {
                    depth += 1;
                } else if bytes[i] == b']' {
                    depth = depth.saturating_sub(1);
                    i += 1;
                    if depth == 0 {
                        break;
                    }
                    continue;
                }
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Attribute);
            prev_was_member_op = false;
            continue;
        }

        // Decorators `@Controller`, `@Injectable`, `@Get`, Python `@staticmethod`
        if b == b'@'
            && matches!(
                lang,
                Language::TypeScript
                    | Language::TypeScriptReact
                    | Language::JavaScript
                    | Language::JavaScriptReact
                    | Language::Python
            )
        {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.'))
            {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Macro);
            prev_was_member_op = false;
            continue;
        }

        // PHP `$variable`
        if b == b'$' && lang == Language::Php && i + 1 < bytes.len() && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let var = &line[start..i];
            let kind = if var == "$this" {
                TokenKind::Constant
            } else {
                TokenKind::Variable
            };
            push_span(&mut spans, start, i, kind);
            prev_was_member_op = false;
            continue;
        }

        // JSX / TSX tag `<div` / `</div` / `<MyComponent`
        if b == b'<'
            && matches!(lang, Language::TypeScriptReact | Language::JavaScriptReact)
            && is_jsx_tag_start(line, i)
        {
            let start = i;
            i += 1;
            if i < bytes.len() && bytes[i] == b'/' {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Punctuation);
            let name_start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b'.'))
            {
                i += 1;
            }
            if i > name_start {
                let name = &line[name_start..i];
                let is_comp = name.chars().next().is_some_and(char::is_uppercase);
                push_span(
                    &mut spans,
                    name_start,
                    i,
                    if is_comp {
                        TokenKind::Type
                    } else {
                        TokenKind::Tag
                    },
                );
            }
            prev_was_member_op = false;
            continue;
        }

        // Double-quoted strings (with escape sequence highlighting)
        if b == b'"' {
            i = scan_quoted_string(line, i, b'"', lang, &mut spans);
            prev_was_member_op = false;
            continue;
        }

        // Backtick template/raw strings
        if b == b'`'
            && matches!(
                lang,
                Language::TypeScript
                    | Language::TypeScriptReact
                    | Language::JavaScript
                    | Language::JavaScriptReact
                    | Language::Go
            )
        {
            push_span(&mut spans, i, i + 1, TokenKind::String);
            let (next_i, closed) = scan_template_string_body(line, i + 1, &mut spans, lang);
            state.in_template_string = !closed;
            i = next_i;
            prev_was_member_op = false;
            continue;
        }

        // Single-quoted strings or Rust lifetimes / char literals
        if b == b'\'' {
            if lang == Language::Rust {
                // Check char literal first: `'a'`, `'\n'`, `'\u{...}'`
                if let Some(end) = rust_char_literal_end(line, i) {
                    push_span(&mut spans, i, end, TokenKind::String);
                    i = end;
                    prev_was_member_op = false;
                    continue;
                }
                // Rust lifetime: `'a`, `'static`, `'_`
                if i + 1 < bytes.len() && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
                    let start = i;
                    i += 1;
                    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                        i += 1;
                    }
                    push_span(&mut spans, start, i, TokenKind::Lifetime);
                    prev_was_member_op = false;
                    continue;
                }
            }
            i = scan_quoted_string(line, i, b'\'', lang, &mut spans);
            prev_was_member_op = false;
            continue;
        }

        // Numbers (hex, binary, octal, float, suffix)
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.'))
            {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::Number);
            prev_was_member_op = false;
            continue;
        }

        // Identifiers, keywords, types, functions, macros, namespaces, properties, constants
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            let rest = &line[i..];

            // Rust macro invocation `name!`
            if lang == Language::Rust && rest.starts_with('!') && !rest.starts_with("!=") {
                i += 1;
                push_span(&mut spans, start, i, TokenKind::Macro);
                prev_was_member_op = false;
                continue;
            }

            let kind = classify_ident(word, rest, lang, prev_was_member_op);
            push_span(&mut spans, start, i, kind);
            prev_was_member_op = false;
            continue;
        }

        // Multi-char operators
        if let Some(op_len) = match_operator(bytes, i) {
            let is_member = &bytes[i..i + op_len] == b"->"
                && lang == Language::Php;
            push_span(&mut spans, i, i + op_len, TokenKind::Operator);
            prev_was_member_op = is_member;
            i += op_len;
            continue;
        }

        // Dot / punctuation
        if b == b'.' {
            push_span(&mut spans, i, i + 1, TokenKind::Punctuation);
            prev_was_member_op = true;
            i += 1;
            continue;
        }
        if matches!(b, b'(' | b')' | b'{' | b'}' | b'[' | b']' | b',' | b';' | b':') {
            push_span(&mut spans, i, i + 1, TokenKind::Punctuation);
            prev_was_member_op = false;
            i += 1;
            continue;
        }

        let start = i;
        i += line[i..].chars().next().map_or(1, char::len_utf8);
        push_span(&mut spans, start, i, TokenKind::Plain);
        prev_was_member_op = false;
    }

    (spans, state)
}

fn is_jsx_tag_start(line: &str, lt_pos: usize) -> bool {
    let bytes = line.as_bytes();
    let mut j = lt_pos + 1;
    if j >= bytes.len() {
        return false;
    }
    if bytes[j] == b'/' {
        j += 1;
        return j < bytes.len() && bytes[j].is_ascii_alphabetic();
    }
    if !bytes[j].is_ascii_alphabetic() {
        return false;
    }
    // Avoid mistaking `a < b` or Rust/TS generics `Vec<T>` for JSX tags:
    // if the char immediately before `<` is an identifier char, it's a generic, not JSX.
    if lt_pos > 0 && (bytes[lt_pos - 1].is_ascii_alphanumeric() || bytes[lt_pos - 1] == b'_') {
        return false;
    }
    // Look ahead past the tag name: JSX tags are followed by whitespace, `>`, `/`, or `\n`.
    while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'_' | b'-' | b'.')) {
        j += 1;
    }
    j >= bytes.len() || matches!(bytes[j], b' ' | b'\t' | b'>' | b'/')
}

fn rust_char_literal_end(line: &str, quote_pos: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    if quote_pos + 2 >= bytes.len() {
        return None;
    }
    if bytes[quote_pos + 1] == b'\\' {
        let mut j = quote_pos + 2;
        while j < bytes.len() && bytes[j] != b'\'' {
            j += 1;
        }
        return (j < bytes.len()).then_some(j + 1);
    }
    let ch = line[quote_pos + 1..].chars().next()?;
    let end = quote_pos + 1 + ch.len_utf8();
    (end < bytes.len() && bytes[end] == b'\'').then_some(end + 1)
}

fn scan_quoted_string(
    line: &str,
    start: usize,
    quote: u8,
    lang: Language,
    spans: &mut Vec<HighlightSpan>,
) -> usize {
    let bytes = line.as_bytes();
    let mut i = start + 1;
    let mut seg_start = start;

    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            push_span(spans, seg_start, i, TokenKind::String);
            let esc_start = i;
            i += 2;
            push_span(spans, esc_start, i, TokenKind::Escape);
            seg_start = i;
            continue;
        }
        if lang == Language::Php && quote == b'"' && bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() {
            push_span(spans, seg_start, i, TokenKind::String);
            let v_start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            push_span(spans, v_start, i, TokenKind::Variable);
            seg_start = i;
            continue;
        }
        if bytes[i] == quote {
            i += 1;
            // In JSON, `"key":` is a Property!
            let kind = if lang == Language::Json && line[i..].trim_start().starts_with(':') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            push_span(spans, seg_start, i, kind);
            return i;
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
    push_span(spans, seg_start, i, TokenKind::String);
    i
}

fn scan_template_string_body(
    line: &str,
    mut i: usize,
    spans: &mut Vec<HighlightSpan>,
    lang: Language,
) -> (usize, bool) {
    let bytes = line.as_bytes();
    let mut seg_start = i;
    while i < bytes.len() {
        if lang != Language::Go && bytes[i] == b'\\' && i + 1 < bytes.len() {
            push_span(spans, seg_start, i, TokenKind::String);
            let esc = i;
            i += 2;
            push_span(spans, esc, i, TokenKind::Escape);
            seg_start = i;
            continue;
        }
        if lang != Language::Go && bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            push_span(spans, seg_start, i, TokenKind::String);
            push_span(spans, i, i + 2, TokenKind::Macro);
            i += 2;
            let expr_start = i;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'{' {
                    depth += 1;
                } else if bytes[i] == b'}' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                i += 1;
            }
            let (expr_spans, _) = highlight_code_line(
                &line[expr_start..i],
                Language::TypeScript,
                LineState::default(),
            );
            for s in expr_spans {
                push_span(
                    spans,
                    expr_start + s.range.start,
                    expr_start + s.range.end,
                    s.kind,
                );
            }
            if i < bytes.len() && bytes[i] == b'}' {
                push_span(spans, i, i + 1, TokenKind::Macro);
                i += 1;
            }
            seg_start = i;
            continue;
        }
        if bytes[i] == b'`' {
            i += 1;
            push_span(spans, seg_start, i, TokenKind::String);
            return (i, true);
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
    push_span(spans, seg_start, i, TokenKind::String);
    (i, false)
}

fn match_operator(bytes: &[u8], i: usize) -> Option<usize> {
    let rem = &bytes[i..];
    for op in [
        b"===".as_slice(),
        b"!==",
        b"..=",
        b"...",
        b"=>",
        b"->",
        b"::",
        b":=",
        b"==",
        b"!=",
        b"<=",
        b">=",
        b"&&",
        b"||",
        b"??",
        b"?.",
        b"..",
        b"+=",
        b"-=",
        b"*=",
        b"/=",
    ] {
        if rem.starts_with(op) {
            return Some(op.len());
        }
    }
    if matches!(
        bytes[i],
        b'+' | b'-' | b'*' | b'/' | b'%' | b'=' | b'!' | b'&' | b'|' | b'^' | b'<' | b'>' | b'?'
    ) {
        return Some(1);
    }
    None
}

fn is_generic_fn_ahead(trimmed_rest: &str) -> bool {
    let s = trimmed_rest.strip_prefix("::").unwrap_or(trimmed_rest);
    if !s.starts_with('<') {
        return false;
    }
    let mut depth = 0usize;
    for (idx, b) in s.bytes().enumerate() {
        match b {
            b'<' => depth += 1,
            b'>' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return s[idx + 1..].trim_start().starts_with('(');
                }
            }
            b';' | b'{' | b'}' => return false,
            _ => {}
        }
    }
    false
}

fn is_upper_constant(word: &str) -> bool {
    word.len() >= 2
        && word.bytes().any(|b| b.is_ascii_uppercase())
        && word
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn classify_ident(
    word: &str,
    rest: &str,
    lang: Language,
    prev_was_member_op: bool,
) -> TokenKind {
    // 1. Control-flow keywords (magenta/purple in Dark+)
    if is_control_keyword(word, lang) {
        return TokenKind::ControlKeyword;
    }

    // 2. Declaration / storage keywords (blue in Dark+)
    if is_keyword(word, lang) {
        return TokenKind::Keyword;
    }

    // 3. Language constants (`true`, `false`, `null`, `nil`, `self`, `this`, `UPPER_SNAKE`)
    if is_builtin_constant(word, lang) || is_upper_constant(word) {
        return TokenKind::Constant;
    }

    // 4. Vue/Nuxt compiler macros in TS/JS/Vue
    if matches!(
        lang,
        Language::TypeScript | Language::JavaScript | Language::Vue
    ) && matches!(
        word,
        "defineProps"
            | "defineEmits"
            | "defineExpose"
            | "defineModel"
            | "defineSlots"
            | "defineOptions"
            | "withDefaults"
            | "definePageMeta"
            | "defineNuxtConfig"
            | "useFetch"
            | "useAsyncData"
    ) {
        return TokenKind::Macro;
    }

    // 5. Builtin primitive/standard types
    if is_builtin_type(word, lang) {
        return TokenKind::Type;
    }

    let trimmed_rest = rest.trim_start();

    // 6. Namespace qualifier (`std::`, `crate::`, PHP `App\`)
    if (lang == Language::Rust && trimmed_rest.starts_with("::"))
        || (lang == Language::Php && rest.starts_with('\\'))
    {
        return TokenKind::Namespace;
    }

    // 7. Function / method calls or generic definitions (`foo(...)`, `foo<T>(...)`, `foo::<T>(...)`)
    if trimmed_rest.starts_with('(') || is_generic_fn_ahead(trimmed_rest) {
        return TokenKind::Function;
    }

    // 8. Member property access (`.field`, `->prop`) or object key (`prop:`)
    if prev_was_member_op {
        return TokenKind::Property;
    }
    if matches!(
        lang,
        Language::TypeScript
            | Language::TypeScriptReact
            | Language::JavaScript
            | Language::JavaScriptReact
            | Language::Toml
    ) && rest.starts_with(':')
        && !rest.starts_with("::")
    {
        return TokenKind::Property;
    }

    // 9. JSX/TSX prop attribute (`className=`, `onClick=`)
    if matches!(lang, Language::TypeScriptReact | Language::JavaScriptReact)
        && rest.starts_with('=')
        && !rest.starts_with("==")
    {
        return TokenKind::TagAttribute;
    }

    // 10. PascalCase identifiers -> Type (structs, classes, interfaces, React components)
    if word.chars().next().is_some_and(char::is_uppercase)
        && word.chars().any(char::is_lowercase)
    {
        return TokenKind::Type;
    }

    TokenKind::Plain
}

fn is_control_keyword(word: &str, lang: Language) -> bool {
    match lang {
        Language::Rust => matches!(
            word,
            "if" | "else"
                | "match"
                | "for"
                | "while"
                | "loop"
                | "return"
                | "break"
                | "continue"
                | "in"
                | "await"
                | "yield"
                | "try"
        ),
        Language::TypeScript
        | Language::TypeScriptReact
        | Language::JavaScript
        | Language::JavaScriptReact
        | Language::Vue => matches!(
            word,
            "if" | "else"
                | "switch"
                | "case"
                | "default"
                | "for"
                | "while"
                | "do"
                | "return"
                | "break"
                | "continue"
                | "try"
                | "catch"
                | "finally"
                | "throw"
                | "yield"
                | "await"
                | "import"
                | "export"
                | "from"
                | "as"
        ),
        Language::Php => matches!(
            word,
            "if" | "else"
                | "elseif"
                | "endif"
                | "switch"
                | "case"
                | "default"
                | "endswitch"
                | "match"
                | "for"
                | "endfor"
                | "foreach"
                | "endforeach"
                | "while"
                | "endwhile"
                | "do"
                | "return"
                | "break"
                | "continue"
                | "try"
                | "catch"
                | "finally"
                | "throw"
                | "yield"
                | "use"
                | "namespace"
                | "require"
                | "require_once"
                | "include"
                | "include_once"
        ),
        Language::Go => matches!(
            word,
            "if" | "else"
                | "switch"
                | "case"
                | "default"
                | "select"
                | "for"
                | "range"
                | "return"
                | "break"
                | "continue"
                | "goto"
                | "fallthrough"
                | "defer"
                | "go"
                | "import"
                | "package"
        ),
        Language::Python => matches!(
            word,
            "if" | "elif"
                | "else"
                | "for"
                | "while"
                | "return"
                | "break"
                | "continue"
                | "try"
                | "except"
                | "finally"
                | "raise"
                | "with"
                | "as"
                | "yield"
                | "await"
                | "import"
                | "from"
                | "pass"
                | "match"
                | "case"
        ),
        _ => false,
    }
}

fn is_keyword(word: &str, lang: Language) -> bool {
    match lang {
        Language::Rust => matches!(
            word,
            "fn" | "let"
                | "mut"
                | "const"
                | "static"
                | "struct"
                | "enum"
                | "trait"
                | "impl"
                | "type"
                | "mod"
                | "pub"
                | "use"
                | "crate"
                | "where"
                | "as"
                | "ref"
                | "move"
                | "unsafe"
                | "extern"
                | "async"
                | "dyn"
        ),
        Language::TypeScript
        | Language::TypeScriptReact
        | Language::JavaScript
        | Language::JavaScriptReact
        | Language::Vue => matches!(
            word,
            "function"
                | "const"
                | "let"
                | "var"
                | "class"
                | "extends"
                | "implements"
                | "interface"
                | "type"
                | "enum"
                | "namespace"
                | "declare"
                | "abstract"
                | "public"
                | "private"
                | "protected"
                | "readonly"
                | "static"
                | "async"
                | "new"
                | "typeof"
                | "keyof"
                | "instanceof"
                | "in"
                | "of"
                | "void"
                | "delete"
                | "satisfies"
                | "infer"
                | "is"
        ),
        Language::Php => matches!(
            word,
            "function"
                | "fn"
                | "class"
                | "interface"
                | "trait"
                | "enum"
                | "extends"
                | "implements"
                | "abstract"
                | "final"
                | "readonly"
                | "public"
                | "protected"
                | "private"
                | "static"
                | "const"
                | "var"
                | "new"
                | "echo"
                | "print"
                | "isset"
                | "unset"
                | "empty"
                | "array"
                | "instanceof"
                | "as"
        ),
        Language::Go => matches!(
            word,
            "func"
                | "var"
                | "const"
                | "type"
                | "struct"
                | "interface"
                | "map"
                | "chan"
        ),
        Language::Python => matches!(
            word,
            "def" | "class" | "lambda" | "async" | "global" | "nonlocal" | "del" | "in" | "is" | "not" | "and" | "or"
        ),
        _ => false,
    }
}

fn is_builtin_constant(word: &str, lang: Language) -> bool {
    match lang {
        Language::Rust => matches!(
            word,
            "true" | "false" | "self" | "Self" | "super" | "None" | "Some" | "Ok" | "Err"
        ),
        Language::TypeScript
        | Language::TypeScriptReact
        | Language::JavaScript
        | Language::JavaScriptReact
        | Language::Vue => matches!(
            word,
            "true" | "false" | "null" | "undefined" | "NaN" | "Infinity" | "this" | "super"
        ),
        Language::Php => matches!(word, "true" | "false" | "null" | "TRUE" | "FALSE" | "NULL" | "self" | "parent" | "static"),
        Language::Go => matches!(word, "true" | "false" | "nil" | "iota"),
        Language::Python => matches!(word, "True" | "False" | "None" | "self" | "cls"),
        Language::Json | Language::Toml => matches!(word, "true" | "false" | "null"),
        _ => false,
    }
}

fn is_builtin_type(word: &str, lang: Language) -> bool {
    match lang {
        Language::Rust => matches!(
            word,
            "bool"
                | "char"
                | "str"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "f32"
                | "f64"
                | "String"
                | "Vec"
                | "Option"
                | "Result"
                | "Box"
                | "Arc"
                | "Rc"
                | "HashMap"
                | "HashSet"
                | "Path"
                | "PathBuf"
        ),
        Language::TypeScript
        | Language::TypeScriptReact
        | Language::JavaScript
        | Language::JavaScriptReact
        | Language::Vue => matches!(
            word,
            "string"
                | "number"
                | "boolean"
                | "any"
                | "unknown"
                | "never"
                | "object"
                | "symbol"
                | "bigint"
                | "Promise"
                | "Record"
                | "Partial"
                | "Required"
                | "Pick"
                | "Omit"
                | "Array"
                | "Map"
                | "Set"
                | "Date"
                | "Error"
                | "ReactNode"
                | "FC"
                | "Ref"
                | "ComputedRef"
        ),
        Language::Php => matches!(
            word,
            "int" | "float" | "string" | "bool" | "void" | "mixed" | "never" | "object" | "iterable" | "callable"
        ),
        Language::Go => matches!(
            word,
            "bool"
                | "string"
                | "int"
                | "int8"
                | "int16"
                | "int32"
                | "int64"
                | "uint"
                | "uint8"
                | "uint16"
                | "uint32"
                | "uint64"
                | "uintptr"
                | "byte"
                | "rune"
                | "float32"
                | "float64"
                | "complex64"
                | "complex128"
                | "error"
                | "any"
        ),
        Language::Python => matches!(
            word,
            "int" | "float" | "str" | "bool" | "list" | "dict" | "set" | "tuple" | "bytes" | "object" | "Any" | "Optional"
        ),
        _ => false,
    }
}
