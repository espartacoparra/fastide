//! Fast, zero-dependency syntax highlighting (rich VS Code Dark+ token palette),
//! bracket matching, symbol extraction, and syntax validation for Rust,
//! TypeScript/TSX (React/Next/Nest), JavaScript/JSX, HTML, CSS/SCSS, Vue/Nuxt,
//! PHP, Go, Python, JSON, TOML, and Markdown.

mod highlight;
mod validate;

use std::ops::Range;
use std::path::Path;

pub use highlight::{
    advance_line_state, highlight_document, highlight_line_with_state, LineState, VueSection,
};
pub use validate::validate_syntax;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    TypeScript,
    TypeScriptReact,
    JavaScript,
    JavaScriptReact,
    Html,
    Css,
    Vue,
    Php,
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
            "vue" => Self::Vue,
            "php" | "phtml" => Self::Php,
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
            Self::Vue => "vue",
            Self::Php => "php",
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
            Self::Html
                | Self::TypeScriptReact
                | Self::JavaScriptReact
                | Self::Vue
                | Self::Php
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    ControlKeyword,
    Type,
    String,
    Comment,
    Number,
    Function,
    Attribute,
    Heading,
    Variable,
    Property,
    Constant,
    Operator,
    Punctuation,
    Tag,
    TagAttribute,
    Macro,
    Lifetime,
    Namespace,
    Escape,
}

impl TokenKind {
    /// VSCode Dark+ foreground color (0xRRGGBB).
    pub fn dark_plus_rgb(self) -> u32 {
        match self {
            Self::Plain => 0xd4d4d4,
            Self::Keyword => 0x569cd6,
            Self::ControlKeyword => 0xc586c0,
            Self::Type => 0x4ec9b0,
            Self::String => 0xce9178,
            Self::Comment => 0x6a9955,
            Self::Number => 0xb5cea8,
            Self::Function => 0xdcdcaa,
            Self::Attribute => 0xc586c0,
            Self::Heading => 0x569cd6,
            Self::Variable => 0x9cdcfe,
            Self::Property => 0x9cdcfe,
            Self::Constant => 0x4fc1ff,
            Self::Operator => 0xd4d4d4,
            Self::Punctuation => 0x808080,
            Self::Tag => 0x569cd6,
            Self::TagAttribute => 0x9cdcfe,
            Self::Macro => 0xdcdcaa,
            Self::Lifetime => 0x569cd6,
            Self::Namespace => 0x4ec9b0,
            Self::Escape => 0xd7ba7d,
        }
    }

    /// VSCode Light+ foreground color (0xRRGGBB).
    pub fn light_plus_rgb(self) -> u32 {
        match self {
            Self::Plain => 0x1e1e1e,
            Self::Keyword => 0x0000ff,
            Self::ControlKeyword => 0xaf00db,
            Self::Type => 0x267f99,
            Self::String => 0xa31515,
            Self::Comment => 0x008000,
            Self::Number => 0x098658,
            Self::Function => 0x795e26,
            Self::Attribute => 0xaf00db,
            Self::Heading => 0x0000ff,
            Self::Variable => 0x001080,
            Self::Property => 0x001080,
            Self::Constant => 0x0070c1,
            Self::Operator => 0x000000,
            Self::Punctuation => 0x555555,
            Self::Tag => 0x800000,
            Self::TagAttribute => 0xe50000,
            Self::Macro => 0x795e26,
            Self::Lifetime => 0x0000ff,
            Self::Namespace => 0x267f99,
            Self::Escape => 0xee0000,
        }
    }

    /// Returns a theme-matched 0xRRGGBB foreground color for built-in themes
    /// (Tokyo Night, Monokai, Gruvbox, Dracula, Nord, Catppuccin, One Dark),
    /// falling back to VS Code Light+ or Dark+.
    pub fn color_for_theme(self, theme_name: &str, is_light: bool) -> u32 {
        let lower = theme_name.to_ascii_lowercase();
        if lower.contains("tokyo") {
            return match self {
                Self::Plain => 0xc0caf5,
                Self::Keyword => 0x9d7cd8,
                Self::ControlKeyword => 0xbb9af7,
                Self::Type | Self::Namespace => 0x2ac3de,
                Self::String => 0x9ece6a,
                Self::Comment => 0x565f89,
                Self::Number | Self::Constant => 0xff9e64,
                Self::Function | Self::Macro => 0x7aa2f7,
                Self::Attribute => 0xbb9af7,
                Self::Heading => 0x7aa2f7,
                Self::Variable => 0xc0caf5,
                Self::Property => 0x73daca,
                Self::Operator => 0x89ddff,
                Self::Punctuation => 0x89ddff,
                Self::Tag => 0xf7768e,
                Self::TagAttribute => 0x7aa2f7,
                Self::Lifetime => 0xf7768e,
                Self::Escape => 0x89ddff,
            };
        }
        if lower.contains("monokai") {
            return match self {
                Self::Plain => 0xf8f8f2,
                Self::Keyword | Self::Type => 0x66d9ef,
                Self::ControlKeyword | Self::Tag | Self::Operator => 0xf92672,
                Self::String => 0xe6db74,
                Self::Comment => 0x75715e,
                Self::Number | Self::Constant | Self::Escape => 0xae81ff,
                Self::Function | Self::Macro | Self::TagAttribute => 0xa6e22e,
                Self::Attribute | Self::Lifetime => 0xf92672,
                Self::Heading => 0xa6e22e,
                Self::Variable | Self::Property => 0xf8f8f2,
                Self::Namespace => 0x66d9ef,
                Self::Punctuation => 0x88846f,
            };
        }
        if lower.contains("gruvbox") {
            return match self {
                Self::Plain => 0xebdbb2,
                Self::Keyword | Self::ControlKeyword | Self::Tag => 0xfb4934,
                Self::Type | Self::Namespace => 0xfabd2f,
                Self::String => 0xb8bb26,
                Self::Comment => 0x928374,
                Self::Number | Self::Constant | Self::Escape => 0xd3869b,
                Self::Function | Self::Macro => 0xb8bb26,
                Self::Attribute | Self::Lifetime => 0xfe8019,
                Self::Heading => 0xb8bb26,
                Self::Variable | Self::Property | Self::TagAttribute => 0x83a598,
                Self::Operator => 0xfe8019,
                Self::Punctuation => 0xa89984,
            };
        }
        if lower.contains("dracula") {
            return match self {
                Self::Plain => 0xf8f8f2,
                Self::Keyword | Self::ControlKeyword | Self::Tag | Self::Operator => 0xff79c6,
                Self::Type | Self::Namespace => 0x8be9fd,
                Self::String => 0xf1fa8c,
                Self::Comment => 0x6272a4,
                Self::Number | Self::Constant => 0xbd93f9,
                Self::Function | Self::Macro | Self::TagAttribute => 0x50fa7b,
                Self::Attribute | Self::Lifetime => 0xffb86c,
                Self::Heading => 0xbd93f9,
                Self::Variable | Self::Property => 0xf8f8f2,
                Self::Punctuation => 0x6272a4,
                Self::Escape => 0xff79c6,
            };
        }
        if lower.contains("nord") {
            return match self {
                Self::Plain => 0xd8dee9,
                Self::Keyword | Self::ControlKeyword | Self::Tag => 0x81a1c1,
                Self::Type | Self::Namespace => 0x8fbcbb,
                Self::String => 0xa3be8c,
                Self::Comment => 0x616e88,
                Self::Number | Self::Constant => 0xb48ead,
                Self::Function | Self::Macro => 0x88c0d0,
                Self::Attribute | Self::Lifetime => 0xd08770,
                Self::Heading => 0x88c0d0,
                Self::Variable | Self::Property | Self::TagAttribute => 0xd8dee9,
                Self::Operator => 0x81a1c1,
                Self::Punctuation => 0x616e88,
                Self::Escape => 0xebcb8b,
            };
        }
        if lower.contains("catppuccin") {
            return match self {
                Self::Plain => 0xcdd6f4,
                Self::Keyword | Self::ControlKeyword => 0xcba6f7,
                Self::Type | Self::Namespace => 0xf9e2af,
                Self::String => 0xa6e3a1,
                Self::Comment => 0x6c7086,
                Self::Number | Self::Constant => 0xfab387,
                Self::Function | Self::Macro => 0x89b4fa,
                Self::Attribute | Self::Lifetime => 0xf5c2e7,
                Self::Heading => 0x89b4fa,
                Self::Variable => 0xcdd6f4,
                Self::Property | Self::TagAttribute => 0x94e2d5,
                Self::Tag => 0xf38ba8,
                Self::Operator => 0x89dceb,
                Self::Punctuation => 0x9399b2,
                Self::Escape => 0xf5c2e7,
            };
        }
        if lower.contains("one dark") {
            return match self {
                Self::Plain => 0xabb2bf,
                Self::Keyword | Self::ControlKeyword => 0xc678dd,
                Self::Type | Self::Namespace => 0xe5c07b,
                Self::String => 0x98c379,
                Self::Comment => 0x5c6370,
                Self::Number | Self::Constant | Self::TagAttribute => 0xd19a66,
                Self::Function | Self::Macro => 0x61afef,
                Self::Attribute | Self::Lifetime => 0xc678dd,
                Self::Heading => 0xe06c75,
                Self::Variable | Self::Property | Self::Tag => 0xe06c75,
                Self::Operator => 0x56b6c2,
                Self::Punctuation => 0xabb2bf,
                Self::Escape => 0x56b6c2,
            };
        }
        if is_light {
            self.light_plus_rgb()
        } else {
            self.dark_plus_rgb()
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
    highlight_line_with_state(line, lang, LineState::default()).0
}

/// Finds the matching bracket byte offset for the bracket at `offset` (or
/// immediately preceding `offset`), returning `None` if unmatched.
pub fn matching_bracket(text: &str, offset: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let idx = if offset < bytes.len() && is_bracket(bytes[offset]) {
        offset
    } else if offset > 0 && offset <= bytes.len() && is_bracket(bytes[offset - 1]) {
        offset - 1
    } else {
        return None;
    };

    let ch = bytes[idx];
    let (target, forward) = match ch {
        b'(' => (b')', true),
        b'[' => (b']', true),
        b'{' => (b'}', true),
        b')' => (b'(', false),
        b']' => (b'[', false),
        b'}' => (b'{', false),
        _ => return None,
    };

    let mut depth = 0usize;
    if forward {
        for (i, &b) in bytes.iter().enumerate().skip(idx) {
            if b == ch {
                depth += 1;
            } else if b == target {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    } else {
        for i in (0..=idx).rev() {
            let b = bytes[i];
            if b == ch {
                depth += 1;
            } else if b == target {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    }
    None
}

fn is_bracket(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}')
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
            | Language::JavaScriptReact
            | Language::Vue => {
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
            Language::Php => {
                let s = line
                    .strip_prefix("final ")
                    .or_else(|| line.strip_prefix("abstract "))
                    .unwrap_or(line);
                let s = s
                    .strip_prefix("public ")
                    .or_else(|| s.strip_prefix("protected "))
                    .or_else(|| s.strip_prefix("private "))
                    .unwrap_or(s);
                let s = s.strip_prefix("static ").unwrap_or(s);
                for &(kw, kind) in &[
                    ("function ", "function"),
                    ("class ", "class"),
                    ("interface ", "interface"),
                    ("trait ", "trait"),
                    ("enum ", "enum"),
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
            Language::Css if line.ends_with('{') && !line.starts_with("/*") => {
                let sel = line.trim_end_matches('{').trim();
                if !sel.is_empty() {
                    out.push(DocumentSymbol {
                        name: sel.to_string(),
                        kind: "rule",
                        line: line_no,
                    });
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
        let line = r#"pub fn main<'a>() -> usize { if true { println!("hi\n"); } 42 } // ok"#;
        let spans = highlight_line(line, Language::Rust);
        assert_eq!(spans.first().unwrap().range.start, 0);
        assert_eq!(spans.last().unwrap().range.end, line.len());
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Keyword && &line[s.range.clone()] == "fn"));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::ControlKeyword && &line[s.range.clone()] == "if"));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Lifetime && &line[s.range.clone()] == "'a"));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Macro && &line[s.range.clone()] == "println!"));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Escape && &line[s.range.clone()] == "\\n"));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Function && &line[s.range.clone()] == "main"));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Number && &line[s.range.clone()] == "42"));
        assert!(spans.iter().any(|s| s.kind == TokenKind::Comment));
    }

    #[test]
    fn highlights_tsx_nestjs_and_vue_sfc_with_state() {
        let tsx = r#"@Controller('users') export const App = () => <MyCard className="p-2"><div>ok</div></MyCard>;"#;
        let spans = highlight_line(tsx, Language::TypeScriptReact);
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Macro && &tsx[s.range.clone()] == "@Controller"));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Type && &tsx[s.range.clone()] == "MyCard"));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::Tag && &tsx[s.range.clone()] == "div"));
        assert!(spans
            .iter()
            .any(|s| s.kind == TokenKind::TagAttribute && &tsx[s.range.clone()] == "className"));

        let vue_lines = [
            "<template>",
            "  <button @click=\"save\" v-if=\"ready\">{{ title }}</button>",
            "</template>",
            "<script setup lang=\"ts\">",
            "const props = defineProps<{ title: string }>();",
            "</script>",
            "<style scoped>",
            ".btn { color: #ff00aa; }",
            "</style>",
        ];
        let doc = highlight_document(&vue_lines, Language::Vue);
        assert!(doc[1]
            .iter()
            .any(|s| s.kind == TokenKind::Attribute && &vue_lines[1][s.range.clone()] == "@click"));
        assert!(doc[4]
            .iter()
            .any(|s| s.kind == TokenKind::Macro && &vue_lines[4][s.range.clone()] == "defineProps"));
        assert!(doc[7]
            .iter()
            .any(|s| s.kind == TokenKind::Property && &vue_lines[7][s.range.clone()] == "color"));
    }

    #[test]
    fn highlights_php_and_go() {
        let php_lines = [
            "<div>",
            "<?php",
            "#[Route('/users')]",
            "public function index($req): string { return $this->name; }",
            "?>",
        ];
        let doc = highlight_document(&php_lines, Language::Php);
        assert!(doc[0].iter().any(|s| s.kind == TokenKind::Tag));
        assert!(doc[1].iter().any(|s| s.kind == TokenKind::Macro));
        assert!(doc[2].iter().any(|s| s.kind == TokenKind::Attribute));
        assert!(doc[3]
            .iter()
            .any(|s| s.kind == TokenKind::Variable && &php_lines[3][s.range.clone()] == "$req"));
        assert!(doc[3]
            .iter()
            .any(|s| s.kind == TokenKind::Property && &php_lines[3][s.range.clone()] == "name"));

        let go = "func main() { if x := 10; x > 0 { return } }";
        let go_spans = highlight_line(go, Language::Go);
        assert!(go_spans
            .iter()
            .any(|s| s.kind == TokenKind::Keyword && &go[s.range.clone()] == "func"));
        assert!(go_spans
            .iter()
            .any(|s| s.kind == TokenKind::ControlKeyword && &go[s.range.clone()] == "if"));
        assert!(go_spans
            .iter()
            .any(|s| s.kind == TokenKind::Operator && &go[s.range.clone()] == ":="));
    }

    #[test]
    fn validate_syntax_accepts_valid_and_rejects_broken() {
        assert!(validate_syntax(Language::Rust, "fn f<'a>(s: &'a str) { let c = 'x'; }").is_ok());
        assert!(validate_syntax(Language::Rust, "fn f() { let x = (1 + 2; }").is_err());
        assert!(validate_syntax(Language::TypeScript, "const x = `hi ${name}`;").is_ok());
        assert!(validate_syntax(Language::TypeScript, "const x = \"unclosed;").is_err());
        assert!(validate_syntax(Language::Vue, "<template><div/></template>\n<script>const a = 1;</script>").is_ok());
        assert!(validate_syntax(Language::Vue, "<script>function f() {</script>").is_err());
        assert!(validate_syntax(Language::Php, "<?php function ok() { return 1; } ?>").is_ok());
        assert!(validate_syntax(Language::Php, "<?php function bad() { ?>").is_err());
    }

    #[test]
    fn matches_nested_brackets() {
        let src = "fn f(a: Vec<(u8, u8)>) {}";
        assert_eq!(matching_bracket(src, 4), Some(21));
        assert_eq!(matching_bracket(src, 21), Some(4));
        assert_eq!(matching_bracket(src, 12), Some(19));
    }

    #[test]
    fn extracts_symbols_for_tsx_html_rust_and_php() {
        let tsx =
            "export interface Props {}\nexport const App = () => <div/>;\nfunction helper() {}";
        let syms = extract_symbols(tsx, Language::TypeScriptReact);
        assert_eq!(syms.len(), 3);
        assert_eq!(syms[0].name, "Props");
        assert_eq!(syms[1].name, "App");
        assert_eq!(syms[2].name, "helper");

        let html = "<div id=\"app\">\n  <button id=\"save\">Save</button>\n</div>";
        let hsyms = extract_symbols(html, Language::Html);
        assert_eq!(hsyms.len(), 2);
        assert_eq!(hsyms[0].name, "#app");

        let php = "class UserController {\n    public function show() {}\n}";
        let psyms = extract_symbols(php, Language::Php);
        assert_eq!(psyms.len(), 2);
        assert_eq!(psyms[0].name, "UserController");
        assert_eq!(psyms[1].name, "show");
    }
}
