//! Declarative VSCode extension contribution loader (no JS extension host):
//! - Color themes (`Theme::from_vscode_json`)
//! - Snippets (`*.code-snippets` / `<lang>.json`) with tab-stop expansion
//! - `language-configuration.json` (comments, auto-closing pairs, brackets)
//! - File icon themes

use std::collections::HashMap;

use serde::Deserialize;
use theme::Theme;

/// A single VSCode snippet definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    pub name: String,
    pub prefix: String,
    pub body: String,
    pub description: String,
}

impl Snippet {
    /// Expands simple VSCode tab stops (`$1`, `${1:default}`, `$0`) into plain
    /// text and returns `(expanded_text, cursor_byte_offset)`.
    pub fn expand(&self) -> (String, usize) {
        let mut out = String::with_capacity(self.body.len());
        let mut cursor_pos: Option<usize> = None;
        let bytes = self.body.as_bytes();
        let len = bytes.len();
        let mut i = 0;

        while i < len {
            if bytes[i] == b'$' && i + 1 < len {
                if bytes[i + 1] == b'{' {
                    if let Some(close) = self.body[i + 2..].find('}') {
                        let inner = &self.body[i + 2..i + 2 + close];
                        if let Some((idx, default_val)) = inner.split_once(':') {
                            if idx == "1" || idx == "0" {
                                cursor_pos.get_or_insert(out.len());
                            }
                            out.push_str(default_val);
                        } else if inner == "0" || inner == "1" {
                            cursor_pos.get_or_insert(out.len());
                        }
                        i = i + 2 + close + 1;
                        continue;
                    }
                } else if bytes[i + 1].is_ascii_digit() {
                    let digit = bytes[i + 1];
                    if digit == b'0' || digit == b'1' {
                        cursor_pos.get_or_insert(out.len());
                    }
                    i += 2;
                    continue;
                }
            }
            let ch = self.body[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }

        let pos = cursor_pos.unwrap_or(out.len());
        (out, pos)
    }
}

/// Parses a VSCode snippets JSON file into a list of [`Snippet`]s.
pub fn load_snippets_json(json_str: &str) -> Result<Vec<Snippet>, String> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StringOrVec {
        One(String),
        Many(Vec<String>),
    }

    #[derive(Deserialize)]
    struct RawSnippet {
        prefix: StringOrVec,
        body: StringOrVec,
        #[serde(default)]
        description: String,
    }

    let raw: HashMap<String, RawSnippet> =
        serde_json::from_str(json_str).map_err(|e| format!("invalid snippets json: {e}"))?;
    let mut out = Vec::with_capacity(raw.len());
    for (name, item) in raw {
        let prefix = match item.prefix {
            StringOrVec::One(s) => s,
            StringOrVec::Many(v) => v.into_iter().next().unwrap_or_default(),
        };
        let body = match item.body {
            StringOrVec::One(s) => s,
            StringOrVec::Many(v) => v.join("\n"),
        };
        out.push(Snippet {
            name,
            prefix,
            body,
            description: item.description,
        });
    }
    out.sort_by(|a, b| a.prefix.cmp(&b.prefix));
    Ok(out)
}

/// Declarative VSCode `language-configuration.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageConfiguration {
    #[serde(default)]
    pub comments: CommentRule,
    #[serde(default)]
    pub brackets: Vec<(String, String)>,
    #[serde(default)]
    pub auto_closing_pairs: Vec<AutoClosingPair>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentRule {
    pub line_comment: Option<String>,
    pub block_comment: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum AutoClosingPair {
    Tuple(String, String),
    Object { open: String, close: String },
}

impl AutoClosingPair {
    pub fn pair(&self) -> (&str, &str) {
        match self {
            Self::Tuple(o, c) => (o.as_str(), c.as_str()),
            Self::Object { open, close } => (open.as_str(), close.as_str()),
        }
    }
}

pub fn load_language_configuration(json_str: &str) -> Result<LanguageConfiguration, String> {
    serde_json::from_str(json_str).map_err(|e| format!("invalid language-configuration.json: {e}"))
}

/// Declarative VSCode file icon theme mapping.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IconTheme {
    #[serde(default)]
    pub file_extensions: HashMap<String, String>,
    #[serde(default)]
    pub file_names: HashMap<String, String>,
}

impl IconTheme {
    pub fn from_json(json_str: &str) -> Result<Self, String> {
        serde_json::from_str(json_str).map_err(|e| format!("invalid icon theme json: {e}"))
    }

    pub fn icon_id_for(&self, file_name: &str) -> Option<&str> {
        if let Some(id) = self.file_names.get(file_name) {
            return Some(id.as_str());
        }
        let (_, ext) = file_name.rsplit_once('.')?;
        self.file_extensions.get(ext).map(String::as_str)
    }
}

/// Loads a VSCode color theme JSON directly into `theme::Theme`.
pub fn load_color_theme(json_str: &str) -> Result<Theme, String> {
    Theme::from_vscode_json(json_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_and_expands_vscode_snippets() {
        let json = r#"{
            "Print": {
                "prefix": "pln",
                "body": ["println!(\"${1:msg}\");", "$0"],
                "description": "Print line"
            }
        }"#;
        let snippets = load_snippets_json(json).unwrap();
        assert_eq!(snippets.len(), 1);
        assert_eq!(snippets[0].prefix, "pln");
        let (expanded, cursor) = snippets[0].expand();
        assert_eq!(expanded, "println!(\"msg\");\n");
        assert_eq!(cursor, 10);
    }

    #[test]
    fn loads_language_configuration_and_icon_theme() {
        let cfg = load_language_configuration(
            r#"{
                "comments": { "lineComment": "//", "blockComment": ["/*", "*/"] },
                "brackets": [["{", "}"], ["(", ")"]],
                "autoClosingPairs": [{ "open": "{", "close": "}" }, ["\"", "\""]]
            }"#,
        )
        .unwrap();
        assert_eq!(cfg.comments.line_comment.as_deref(), Some("//"));
        assert_eq!(cfg.auto_closing_pairs[0].pair(), ("{", "}"));
        assert_eq!(cfg.auto_closing_pairs[1].pair(), ("\"", "\""));

        let icons = IconTheme::from_json(
            r#"{
                "fileExtensions": { "rs": "_rust" },
                "fileNames": { "Cargo.toml": "_cargo" }
            }"#,
        )
        .unwrap();
        assert_eq!(icons.icon_id_for("Cargo.toml"), Some("_cargo"));
        assert_eq!(icons.icon_id_for("main.rs"), Some("_rust"));
    }
}
