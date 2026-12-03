//! Fast, zero-dependency syntax highlighting (Dark+ token palette) and
//! bracket matching for Rust, TypeScript/JavaScript, Python, Go, JSON, TOML,
//! and Markdown.

use std::ops::Range;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    TypeScript,
    TypeScriptReact,
    JavaScript,
    JavaScriptReact,
    Html,
    Css,
    Python,
    Go,
    Json,
    Toml,
    Markdown,
    PlainText,
}

impl Language {
    pub fn from_path(path: Option<&Path>) -> Self {
        let Some(ext) = path.and_then(|p| p.extension()).and_then(|e| e.to_str()) else {
            return Self::PlainText;
        };
        match ext {
            "rs" => Self::Rust,
            "ts" | "mts" | "cts" => Self::TypeScript,
            "tsx" => Self::TypeScriptReact,
            "js" | "mjs" | "cjs" => Self::JavaScript,
            "jsx" => Self::JavaScriptReact,
            "html" | "htm" | "xml" | "svg" => Self::Html,
            "css" | "scss" | "less" => Self::Css,
            "py" => Self::Python,
            "go" => Self::Go,
            "json" | "jsonc" => Self::Json,
            "toml" => Self::Toml,
            "md" | "markdown" => Self::Markdown,
            _ => Self::PlainText,
        }
    }

    pub fn lsp_id(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::TypeScript => "typescript",
            Self::TypeScriptReact => "typescriptreact",
            Self::JavaScript => "javascript",
            Self::JavaScriptReact => "javascriptreact",
            Self::Html => "html",
            Self::Css => "css",
            Self::Python => "python",
            Self::Go => "go",
            Self::Json => "json",
            Self::Toml => "toml",
            Self::Markdown => "markdown",
            Self::PlainText => "plaintext",
        }
    }

    pub fn is_markup_or_jsx(self) -> bool {
        matches!(
            self,
            Self::Html | Self::TypeScriptReact | Self::JavaScriptReact
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Function,
    Attribute,
    Heading,
}

impl TokenKind {
    /// VSCode Dark+ foreground color (0xRRGGBB).
    pub fn dark_plus_rgb(self) -> u32 {
        match self {
            Self::Plain => 0xd4d4d4,
            Self::Keyword => 0x569cd6,
            Self::Type => 0x4ec9b0,
            Self::String => 0xce9178,
            Self::Comment => 0x6a9955,
            Self::Number => 0xb5cea8,
            Self::Function => 0xdcdcaa,
            Self::Attribute => 0xc586c0,
            Self::Heading => 0x569cd6,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

/// Highlights a single line of text into contiguous, non-overlapping UTF-8 byte
/// spans covering `0..line.len()`.
pub fn highlight_line(line: &str, lang: Language) -> Vec<HighlightSpan> {
    if line.is_empty() {
        return Vec::new();
    }
    if lang == Language::PlainText {
        return vec![HighlightSpan {
            range: 0..line.len(),
            kind: TokenKind::Plain,
        }];
    }
    if lang == Language::Markdown {
        return highlight_markdown(line);
    }
    if lang == Language::Html {
        return highlight_html(line);
    }
    if lang == Language::Css {
        return highlight_css(line);
    }

    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut spans = Vec::new();
    let mut i = 0;

    while i < len {
        // Line comments
        if matches!(
            lang,
            Language::Rust
                | Language::TypeScript
                | Language::TypeScriptReact
                | Language::JavaScript
                | Language::JavaScriptReact
                | Language::Go
                | Language::Json
        ) && bytes[i] == b'/'
            && i + 1 < len
            && bytes[i + 1] == b'/'
        {
            push_span(&mut spans, i..len, TokenKind::Comment);
            break;
        }
        if matches!(lang, Language::Python | Language::Toml) && bytes[i] == b'#' {
            push_span(&mut spans, i..len, TokenKind::Comment);
            break;
        }

        // Rust attributes / TOML section headers
        if lang == Language::Rust && bytes[i] == b'#' && i + 1 < len && bytes[i + 1] == b'[' {
            let start = i;
            while i < len && bytes[i] != b']' {
                i += 1;
            }
            if i < len {
                i += 1;
            }
            push_span(&mut spans, start..i, TokenKind::Attribute);
            continue;
        }
        if lang == Language::Toml && bytes[i] == b'[' && line[..i].trim().is_empty() {
            push_span(&mut spans, i..len, TokenKind::Heading);
            break;
        }

        // Strings ("...", '...', `...`)
        if bytes[i] == b'"'
            || (bytes[i] == b'\'' && lang != Language::Rust)
            || (bytes[i] == b'`'
                && matches!(
                    lang,
                    Language::TypeScript
                        | Language::TypeScriptReact
                        | Language::JavaScript
                        | Language::JavaScriptReact
                        | Language::Go
                ))
        {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            push_span(&mut spans, start..i, TokenKind::String);
            continue;
        }

        // Numbers
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
            }
            push_span(&mut spans, start..i, TokenKind::Number);
            continue;
        }

        // Identifiers / Keywords / Types / Functions
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            let next_non_ws = bytes[i..]
                .iter()
                .find(|&&b| !b.is_ascii_whitespace())
                .copied();
            let kind = if is_keyword(word, lang) {
                TokenKind::Keyword
            } else if is_builtin_type(word, lang)
                || word.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
            {
                TokenKind::Type
            } else if next_non_ws == Some(b'(') {
                TokenKind::Function
            } else {
                TokenKind::Plain
            };
            push_span(&mut spans, start..i, kind);
            continue;
        }

        // Advance one full UTF-8 char as Plain
        let start = i;
        let ch_len = line[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        i += ch_len;
        push_span(&mut spans, start..i, TokenKind::Plain);
    }

    spans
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
    vec![HighlightSpan {
        range: 0..line.len(),
        kind: TokenKind::Plain,
    }]
}

fn highlight_html(line: &str) -> Vec<HighlightSpan> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut spans = Vec::new();
    let mut i = 0;

    while i < len {
        // HTML comment <!-- ... -->
        if line[i..].starts_with("<!--") {
            let start = i;
            if let Some(end_rel) = line[i + 4..].find("-->") {
                i = i + 4 + end_rel + 3;
            } else {
                i = len;
            }
            push_span(&mut spans, start..i, TokenKind::Comment);
            continue;
        }
        // Tag <tag attr="val"> or </tag>
        if bytes[i] == b'<' {
            push_span(&mut spans, i..i + 1, TokenKind::Plain);
            i += 1;
            if i < len && (bytes[i] == b'/' || bytes[i] == b'!') {
                push_span(&mut spans, i..i + 1, TokenKind::Plain);
                i += 1;
            }
            let tag_start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':'))
            {
                i += 1;
            }
            push_span(&mut spans, tag_start..i, TokenKind::Keyword);

            while i < len && bytes[i] != b'>' {
                if bytes[i] == b'"' || bytes[i] == b'\'' {
                    let q = bytes[i];
                    let start = i;
                    i += 1;
                    while i < len && bytes[i] != q {
                        i += 1;
                    }
                    if i < len {
                        i += 1;
                    }
                    push_span(&mut spans, start..i, TokenKind::String);
                } else if bytes[i].is_ascii_alphabetic() || bytes[i] == b'@' || bytes[i] == b':' {
                    let start = i;
                    while i < len
                        && (bytes[i].is_ascii_alphanumeric()
                            || matches!(bytes[i], b'-' | b'_' | b':' | b'.' | b'@'))
                    {
                        i += 1;
                    }
                    push_span(&mut spans, start..i, TokenKind::Type);
                } else {
                    let start = i;
                    let ch_len = line[i..].chars().next().map(char::len_utf8).unwrap_or(1);
                    i += ch_len;
                    push_span(&mut spans, start..i, TokenKind::Plain);
                }
            }
            if i < len && bytes[i] == b'>' {
                push_span(&mut spans, i..i + 1, TokenKind::Plain);
                i += 1;
            }
            continue;
        }
        let start = i;
        let ch_len = line[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        i += ch_len;
        push_span(&mut spans, start..i, TokenKind::Plain);
    }

    spans
}

fn highlight_css(line: &str) -> Vec<HighlightSpan> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut spans = Vec::new();
    let mut i = 0;

    while i < len {
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            let start = i;
            if let Some(end_rel) = line[i + 2..].find("*/") {
                i = i + 2 + end_rel + 2;
            } else {
                i = len;
            }
            push_span(&mut spans, start..i, TokenKind::Comment);
            continue;
        }
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            push_span(&mut spans, i..len, TokenKind::Comment);
            break;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            let start = i;
            i += 1;
            while i < len && bytes[i] != q {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                i += 1;
            }
            if i < len {
                i += 1;
            }
            push_span(&mut spans, start..i, TokenKind::String);
            continue;
        }
        if bytes[i] == b'@' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
                i += 1;
            }
            push_span(&mut spans, start..i, TokenKind::Attribute);
            continue;
        }
        if bytes[i] == b'#' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_') {
                i += 1;
            }
            push_span(&mut spans, start..i, TokenKind::Number);
            continue;
        }
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'%')
            {
                i += 1;
            }
            push_span(&mut spans, start..i, TokenKind::Number);
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'-' || bytes[i] == b'_' {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
            {
                i += 1;
            }
            let next_non_ws = bytes[i..]
                .iter()
                .find(|&&b| !b.is_ascii_whitespace())
                .copied();
            let kind = if next_non_ws == Some(b':') {
                TokenKind::Type
            } else if next_non_ws == Some(b'(') {
                TokenKind::Function
            } else {
                TokenKind::Keyword
            };
            push_span(&mut spans, start..i, kind);
            continue;
        }
        let start = i;
        let ch_len = line[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        i += ch_len;
        push_span(&mut spans, start..i, TokenKind::Plain);
    }

    spans
}

fn push_span(spans: &mut Vec<HighlightSpan>, range: Range<usize>, kind: TokenKind) {
    if range.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.kind == kind && last.range.end == range.start {
            last.range.end = range.end;
            return;
        }
    }
    spans.push(HighlightSpan { range, kind });
}

fn is_keyword(w: &str, lang: Language) -> bool {
    match lang {
        Language::Rust => matches!(
            w,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "Self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "true"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
        ),
        Language::TypeScript
        | Language::TypeScriptReact
        | Language::JavaScript
        | Language::JavaScriptReact => matches!(
            w,
            "async"
                | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "export"
                | "extends"
                | "false"
                | "finally"
                | "for"
                | "from"
                | "function"
                | "if"
                | "implements"
                | "import"
                | "in"
                | "interface"
                | "let"
                | "new"
                | "null"
                | "of"
                | "private"
                | "protected"
                | "public"
                | "readonly"
                | "return"
                | "static"
                | "super"
                | "switch"
                | "this"
                | "throw"
                | "true"
                | "try"
                | "type"
                | "typeof"
                | "undefined"
                | "var"
                | "void"
                | "while"
        ),
        Language::Python => matches!(
            w,
            "and"
                | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "False"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "None"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "True"
                | "try"
                | "while"
                | "with"
                | "yield"
        ),
        Language::Go => matches!(
            w,
            "break"
                | "case"
                | "chan"
                | "const"
                | "continue"
                | "default"
                | "defer"
                | "else"
                | "fallthrough"
                | "false"
                | "for"
                | "func"
                | "go"
                | "goto"
                | "if"
                | "import"
                | "interface"
                | "map"
                | "nil"
                | "package"
                | "range"
                | "return"
                | "select"
                | "struct"
                | "switch"
                | "true"
                | "type"
                | "var"
        ),
        Language::Json => matches!(w, "true" | "false" | "null"),
        Language::Toml => matches!(w, "true" | "false"),
        Language::Markdown | Language::PlainText | Language::Html | Language::Css => false,
    }
}

fn is_builtin_type(w: &str, lang: Language) -> bool {
    match lang {
        Language::Rust => matches!(
            w,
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
        ),
        Language::TypeScript | Language::TypeScriptReact => matches!(
            w,
            "string" | "number" | "boolean" | "any" | "unknown" | "never" | "object"
        ),
        Language::Go => matches!(
            w,
            "bool"
                | "byte"
                | "error"
                | "float32"
                | "float64"
                | "int"
                | "int32"
                | "int64"
                | "rune"
                | "string"
                | "uint"
                | "uint32"
                | "uint64"
        ),
        _ => false,
    }
}

/// Finds the matching bracket byte index for the bracket at `offset` in `text`.
pub fn matching_bracket(text: &str, offset: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let b = *bytes.get(offset)?;
    let (open, close, forward) = match b {
        b'(' => (b'(', b')', true),
        b'[' => (b'[', b']', true),
        b'{' => (b'{', b'}', true),
        b')' => (b'(', b')', false),
        b']' => (b'[', b']', false),
        b'}' => (b'{', b'}', false),
        _ => return None,
    };

    let mut depth = 0usize;
    if forward {
        for (i, &c) in bytes.iter().enumerate().skip(offset) {
            if c == open {
                depth += 1;
            } else if c == close {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    } else {
        for i in (0..=offset).rev() {
            let c = bytes[i];
            if c == close {
                depth += 1;
            } else if c == open {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    }
    None
}

/// A navigable symbol inside a document (`Ctrl+Shift+O` Go to Symbol).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentSymbol {
    pub name: String,
    pub kind: &'static str,
    /// 1-based line number.
    pub line: usize,
}

fn next_ident(s: &str) -> Option<&str> {
    let trimmed = s.trim_start();
    let end = trimmed
        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$')))
        .unwrap_or(trimmed.len());
    if end == 0 {
        None
    } else {
        Some(&trimmed[..end])
    }
}

/// Extracts top-level and nested symbols from `text` for fast `Ctrl+Shift+O` navigation.
pub fn extract_symbols(text: &str, lang: Language) -> Vec<DocumentSymbol> {
    let mut out = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") || line.starts_with("/*") {
            continue;
        }
        match lang {
            Language::Rust => {
                let s = line
                    .strip_prefix("pub(super) ")
                    .or_else(|| line.strip_prefix("pub(crate) "))
                    .or_else(|| line.strip_prefix("pub "))
                    .unwrap_or(line);
                let s = s.strip_prefix("async ").unwrap_or(s);
                let s = s.strip_prefix("unsafe ").unwrap_or(s);
                for &(kw, kind) in &[
                    ("fn ", "fn"),
                    ("struct ", "struct"),
                    ("enum ", "enum"),
                    ("trait ", "trait"),
                    ("impl ", "impl"),
                    ("type ", "type"),
                    ("mod ", "mod"),
                    ("const ", "const"),
                ] {
                    if let Some(rest) = s.strip_prefix(kw) {
                        if let Some(name) = next_ident(rest) {
                            out.push(DocumentSymbol {
                                name: name.to_string(),
                                kind,
                                line: line_no,
                            });
                        }
                        break;
                    }
                }
            }
            Language::TypeScript
            | Language::TypeScriptReact
            | Language::JavaScript
            | Language::JavaScriptReact => {
                let s = line
                    .strip_prefix("export default ")
                    .or_else(|| line.strip_prefix("export "))
                    .unwrap_or(line);
                let s = s.strip_prefix("declare ").unwrap_or(s);
                let s = s.strip_prefix("async ").unwrap_or(s);
                let mut matched = false;
                for &(kw, kind) in &[
                    ("function ", "function"),
                    ("class ", "class"),
                    ("interface ", "interface"),
                    ("type ", "type"),
                    ("enum ", "enum"),
                ] {
                    if let Some(rest) = s.strip_prefix(kw) {
                        if let Some(name) = next_ident(rest) {
                            out.push(DocumentSymbol {
                                name: name.to_string(),
                                kind,
                                line: line_no,
                            });
                            matched = true;
                        }
                        break;
                    }
                }
                if !matched {
                    if let Some(rest) = s.strip_prefix("const ") {
                        if let Some(name) = next_ident(rest) {
                            let is_fn_or_component = rest.contains("=>")
                                || rest.contains("function")
                                || name.chars().next().is_some_and(char::is_uppercase);
                            if is_fn_or_component {
                                out.push(DocumentSymbol {
                                    name: name.to_string(),
                                    kind: "const",
                                    line: line_no,
                                });
                            }
                        }
                    }
                }
            }
            Language::Python => {
                let s = line.strip_prefix("async ").unwrap_or(line);
                if let Some(rest) = s.strip_prefix("def ") {
                    if let Some(name) = next_ident(rest) {
                        out.push(DocumentSymbol {
                            name: name.to_string(),
                            kind: "def",
                            line: line_no,
                        });
                    }
                } else if let Some(rest) = s.strip_prefix("class ") {
                    if let Some(name) = next_ident(rest) {
                        out.push(DocumentSymbol {
                            name: name.to_string(),
                            kind: "class",
                            line: line_no,
                        });
                    }
                }
            }
            Language::Go => {
                if let Some(rest) = line.strip_prefix("func ") {
                    let rest = if rest.starts_with('(') {
                        rest.split_once(')').map_or(rest, |(_, after)| after)
                    } else {
                        rest
                    };
                    if let Some(name) = next_ident(rest) {
                        out.push(DocumentSymbol {
                            name: name.to_string(),
                            kind: "func",
                            line: line_no,
                        });
                    }
                } else if let Some(rest) = line.strip_prefix("type ") {
                    if let Some(name) = next_ident(rest) {
                        out.push(DocumentSymbol {
                            name: name.to_string(),
                            kind: "type",
                            line: line_no,
                        });
                    }
                }
            }
            Language::Markdown => {
                if line.starts_with('#') {
                    let title = line.trim_start_matches('#').trim();
                    if !title.is_empty() {
                        out.push(DocumentSymbol {
                            name: title.to_string(),
                            kind: "heading",
                            line: line_no,
                        });
                    }
                }
            }
            Language::Html => {
                if let Some(id_pos) = line.find("id=\"") {
                    let after = &line[id_pos + 4..];
                    if let Some(end) = after.find('"') {
                        if end > 0 {
                            out.push(DocumentSymbol {
                                name: format!("#{}", &after[..end]),
                                kind: "id",
                                line: line_no,
                            });
                        }
                    }
                }
            }
            Language::Css => {
                if line.ends_with('{') && !line.starts_with("/*") {
                    let sel = line.trim_end_matches('{').trim();
                    if !sel.is_empty() {
                        out.push(DocumentSymbol {
                            name: sel.to_string(),
                            kind: "rule",
                            line: line_no,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust_line_covering_every_byte() {
        let line = r#"pub fn main() -> usize { let s = "hi"; 42 } // ok"#;
        let spans = highlight_line(line, Language::Rust);
        assert_eq!(spans.first().unwrap().range.start, 0);
        assert_eq!(spans.last().unwrap().range.end, line.len());
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Keyword && &line[s.range.clone()] == "fn"));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Function && &line[s.range.clone()] == "main"));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::String && &line[s.range.clone()] == "\"hi\""));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Number && &line[s.range.clone()] == "42"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Comment));
    }

    #[test]
    fn matches_nested_brackets() {
        let src = "fn f(a: Vec<(u8, u8)>) {}";
        assert_eq!(matching_bracket(src, 4), Some(21));
        assert_eq!(matching_bracket(src, 21), Some(4));
        assert_eq!(matching_bracket(src, 12), Some(19));
    }

    #[test]
    fn extracts_symbols_for_tsx_html_and_rust() {
        let tsx = "export interface Props {}\nexport const App = () => <div/>;\nfunction helper() {}";
        let syms = extract_symbols(tsx, Language::TypeScriptReact);
        assert_eq!(syms.len(), 3);
        assert_eq!(syms[0].name, "Props");
        assert_eq!(syms[1].name, "App");
        assert_eq!(syms[2].name, "helper");

        let html = "<div id=\"app\">\n  <button id=\"save\">Save</button>\n</div>";
        let hsyms = extract_symbols(html, Language::Html);
        assert_eq!(hsyms.len(), 2);
        assert_eq!(hsyms[0].name, "#app");
    }
}
