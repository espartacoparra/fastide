//! Declarative VSCode extension contribution loader (no JS extension host):
//! - Color themes (`Theme::from_vscode_json`)
//! - Snippets (`*.code-snippets` / `<lang>.json`) with tab-stop expansion
//! - `language-configuration.json` (comments, auto-closing pairs, brackets)
//! - File icon themes

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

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

const MAX_THEME_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_EXTENSION_DIRS: usize = 512;

#[derive(Debug, Deserialize)]
struct ExtensionManifest {
    #[serde(default)]
    contributes: ExtensionContributes,
}

#[derive(Debug, Default, Deserialize)]
struct ExtensionContributes {
    #[serde(default)]
    themes: Vec<ThemeContribution>,
}

#[derive(Debug, Deserialize)]
struct ThemeContribution {
    #[serde(default)]
    label: Option<String>,
    path: String,
}

fn read_bounded_string(reader: impl Read, max_bytes: usize) -> Result<String, String> {
    let mut buf = Vec::new();
    reader
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read theme data: {e}"))?;
    if buf.len() > max_bytes {
        return Err(format!("theme file exceeds {max_bytes} bytes"));
    }
    String::from_utf8(buf).map_err(|e| format!("invalid UTF-8 in theme file: {e}"))
}

fn parse_contributed_theme(json_str: &str, label: Option<&str>) -> Result<Theme, String> {
    let mut theme = Theme::from_vscode_json(json_str)?;
    let has_explicit_name = serde_json::from_str::<serde_json::Value>(json_str)
        .ok()
        .and_then(|v| {
            v.get("name")
                .and_then(serde_json::Value::as_str)
                .map(|s| !s.trim().is_empty())
        })
        .unwrap_or(false);
    if !has_explicit_name {
        if let Some(lbl) = label.map(str::trim).filter(|s| !s.is_empty()) {
            theme.name = lbl.to_string();
        }
    }
    Ok(theme)
}

/// Discovers and parses all `*.json` VSCode color themes inside `dir`.
pub fn discover_themes_in_dir(dir: &Path) -> Vec<Theme> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = rd
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            if ft.is_symlink() || !ft.is_file() {
                return None;
            }
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("json") {
                Some(p)
            } else {
                None
            }
        })
        .collect();
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.len() > MAX_THEME_FILE_BYTES as u64 {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let fallback_label = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(ToString::to_string);
        if let Ok(theme) = parse_contributed_theme(&raw, fallback_label.as_deref()) {
            out.push(theme);
        }
    }
    out
}

/// Discovers declarative color themes from an installed VSCode extensions
/// directory (`<extensions_dir>/*/package.json`), without executing any JS.
pub fn discover_vscode_extension_themes(extensions_dir: &Path) -> Vec<Theme> {
    let Ok(rd) = std::fs::read_dir(extensions_dir) else {
        return Vec::new();
    };
    let mut ext_dirs: Vec<PathBuf> = rd
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            if ft.is_dir() && !ft.is_symlink() {
                Some(e.path())
            } else {
                None
            }
        })
        .take(MAX_EXTENSION_DIRS)
        .collect();
    ext_dirs.sort();

    let mut out = Vec::new();
    for ext_dir in ext_dirs {
        let Ok(canon_ext) = ext_dir.canonicalize() else {
            continue;
        };
        let pkg_path = canon_ext.join("package.json");
        let Ok(pkg_raw) = std::fs::read_to_string(&pkg_path) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<ExtensionManifest>(&pkg_raw) else {
            continue;
        };
        for contrib in manifest.contributes.themes {
            let candidate = canon_ext.join(contrib.path.trim_start_matches("./"));
            let Ok(canon_theme) = candidate.canonicalize() else {
                continue;
            };
            if !canon_theme.starts_with(&canon_ext) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&canon_theme) else {
                continue;
            };
            if meta.len() > MAX_THEME_FILE_BYTES as u64 {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&canon_theme) else {
                continue;
            };
            if let Ok(theme) = parse_contributed_theme(&raw, contrib.label.as_deref()) {
                out.push(theme);
            }
        }
    }
    out
}

fn sanitize_theme_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ' ') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim().trim_matches('.');
    if trimmed.is_empty() {
        "custom-theme".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Imports color themes from a VSCode `.vsix` (ZIP) package into `dest_themes_dir`,
/// validating paths against Zip-Slip and verifying each theme JSON parses cleanly.
pub fn import_vsix_themes(vsix_path: &Path, dest_themes_dir: &Path) -> Result<Vec<String>, String> {
    let file = std::fs::File::open(vsix_path).map_err(|e| format!("failed to open .vsix: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("invalid .vsix archive: {e}"))?;

    let mut manifest_opt: Option<(String, ExtensionManifest)> = None;
    for manifest_name in ["extension/package.json", "package.json"] {
        if let Ok(entry) = archive.by_name(manifest_name) {
            if let Ok(raw) = read_bounded_string(entry, MAX_THEME_FILE_BYTES) {
                if let Ok(parsed) = serde_json::from_str::<ExtensionManifest>(&raw) {
                    let prefix = if manifest_name.starts_with("extension/") {
                        "extension/".to_string()
                    } else {
                        String::new()
                    };
                    manifest_opt = Some((prefix, parsed));
                    break;
                }
            }
        }
    }

    let mut targets: Vec<(String, Option<String>)> = Vec::new();
    if let Some((prefix, manifest)) = manifest_opt {
        for contrib in manifest.contributes.themes {
            let rel = contrib
                .path
                .trim_start_matches("./")
                .trim_start_matches('/');
            targets.push((format!("{prefix}{rel}"), contrib.label));
        }
    } else {
        for i in 0..archive.len() {
            let Ok(entry) = archive.by_index(i) else {
                continue;
            };
            let Some(enclosed) = entry.enclosed_name() else {
                continue;
            };
            let s = enclosed.to_string_lossy().replace('\\', "/");
            if s.ends_with(".json") && s.contains("themes/") {
                targets.push((s, None));
            }
        }
    }

    if targets.is_empty() {
        return Err("no VSCode color themes found in .vsix package".to_string());
    }

    std::fs::create_dir_all(dest_themes_dir)
        .map_err(|e| format!("failed to create themes dir: {e}"))?;

    let mut imported = Vec::new();
    for (entry_path, label) in targets {
        let entry = archive
            .by_name(&entry_path)
            .map_err(|e| format!("missing theme entry '{entry_path}': {e}"))?;
        if entry.enclosed_name().is_none() {
            return Err(format!("unsafe path in .vsix archive: '{entry_path}'"));
        }
        let raw = read_bounded_string(entry, MAX_THEME_FILE_BYTES)?;
        let theme = parse_contributed_theme(&raw, label.as_deref())?;
        let file_stem = sanitize_theme_filename(&theme.name);
        let dest_path = dest_themes_dir.join(format!("{file_stem}.json"));
        let mut to_write = raw;
        if let Some(lbl) = label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&to_write) {
                if val
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                {
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert(
                            "name".to_string(),
                            serde_json::Value::String(lbl.to_string()),
                        );
                        if let Ok(serialized) = serde_json::to_string_pretty(&val) {
                            to_write = serialized;
                        }
                    }
                }
            }
        }
        std::fs::write(&dest_path, to_write)
            .map_err(|e| format!("failed to write theme '{}': {e}", dest_path.display()))?;
        imported.push(theme.name);
    }

    Ok(imported)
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

    #[test]
    fn discovers_extension_themes_and_imports_vsix_safely() {
        use std::io::Write;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("fastide-vsix-test-{nanos}"));
        let ext_dir = root.join("exts").join("sample.theme");
        std::fs::create_dir_all(ext_dir.join("themes")).unwrap();
        std::fs::write(
            ext_dir.join("package.json"),
            r#"{ "contributes": { "themes": [{ "label": "Sample Midnight", "path": "./themes/midnight.json" }] } }"#,
        )
        .unwrap();
        std::fs::write(
            ext_dir.join("themes/midnight.json"),
            r##"{ "colors": { "editor.background": "#010203" } }"##,
        )
        .unwrap();

        let ext_themes = discover_vscode_extension_themes(&root.join("exts"));
        assert_eq!(ext_themes.len(), 1);
        assert_eq!(ext_themes[0].name, "Sample Midnight");
        assert_eq!(ext_themes[0].editor_bg, theme::Rgb(0x010203));

        // Build a .vsix (ZIP) and test import
        let vsix_path = root.join("sample.vsix");
        let dest_dir = root.join("installed-themes");
        {
            let f = std::fs::File::create(&vsix_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("extension/package.json", opts).unwrap();
            zw.write_all(
                br#"{ "contributes": { "themes": [{ "label": "VSIX Ocean", "path": "./themes/ocean.json" }] } }"#,
            )
            .unwrap();
            zw.start_file("extension/themes/ocean.json", opts).unwrap();
            zw.write_all(br##"{ "colors": { "editor.background": "#0b1520" } }"##)
                .unwrap();
            zw.finish().unwrap();
        }

        let imported = import_vsix_themes(&vsix_path, &dest_dir).unwrap();
        assert_eq!(imported, vec!["VSIX Ocean"]);
        let loaded = discover_themes_in_dir(&dest_dir);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "VSIX Ocean");
        assert_eq!(loaded[0].editor_bg, theme::Rgb(0x0b1520));

        let _ = std::fs::remove_dir_all(&root);
    }
}
