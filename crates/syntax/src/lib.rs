//! Fast, zero-dependency syntax highlighting (Dark+ token palette) and
//! bracket matching for Rust, TypeScript/JavaScript, Python, Go, JSON, TOML,
//! and Markdown.

use std::ops::Range;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    TypeScript,
    JavaScript,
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
            "ts" | "tsx" => Self::TypeScript,
            "js" | "jsx" | "mjs" | "cjs" => Self::JavaScript,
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
            Self::JavaScript => "javascript",
            Self::Python => "python",
            Self::Go => "go",
            Self::Json => "json",
            Self::Toml => "toml",
            Self::Markdown => "markdown",
            Self::PlainText => "plaintext",
        }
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
                | Language::JavaScript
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
                    Language::TypeScript | Language::JavaScript | Language::Go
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
        Language::TypeScript | Language::JavaScript => matches!(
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
        Language::Markdown | Language::PlainText => false,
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
        Language::TypeScript => matches!(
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
}
