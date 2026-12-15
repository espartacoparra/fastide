//! Layered JSONC settings (`~/.config/fastide/settings.json` + `<workspace>/.fastide/settings.json`).

use std::path::Path;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub font_size: f32,
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub word_wrap: bool,
    pub trim_trailing_whitespace: bool,
    pub format_on_save: bool,
    pub color_theme: String,
    pub color_theme_configured: bool,
    pub error_lens_enabled: bool,
    pub agent_web_port: u16,
    pub agent_web_bind_lan: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            font_size: 14.0,
            tab_size: 4,
            insert_spaces: true,
            word_wrap: true,
            trim_trailing_whitespace: false,
            format_on_save: false,
            color_theme: "Dark+".to_string(),
            color_theme_configured: false,
            error_lens_enabled: true,
            agent_web_port: 7842,
            agent_web_bind_lan: true,
        }
    }
}

impl Settings {
    pub fn font_scale(&self) -> f32 {
        (self.font_size / 14.0).clamp(0.6, 2.2)
    }

    pub fn load(user_path: Option<&Path>, workspace_root: Option<&Path>) -> (Self, Option<String>) {
        let mut settings = Self::default();
        let mut warning = None;

        if let Some(path) = user_path {
            if path.exists() {
                if let Err(err) = settings.apply_file(path) {
                    warning = Some(format!("settings.json: {err}"));
                }
            }
        }
        if let Some(root) = workspace_root {
            let ws_path = root.join(".fastide").join("settings.json");
            if ws_path.exists() {
                if let Err(err) = settings.apply_file(&ws_path) {
                    warning = Some(format!(".fastide/settings.json: {err}"));
                }
            }
        }

        (settings, warning)
    }

    pub fn apply_file(&mut self, path: &Path) -> Result<(), String> {
        let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        self.apply_jsonc(&raw)
    }

    pub fn apply_jsonc(&mut self, raw: &str) -> Result<(), String> {
        let stripped = strip_jsonc(raw);
        let value: Value = serde_json::from_str(&stripped).map_err(|e| e.to_string())?;
        let Some(obj) = value.as_object() else {
            return Err("expected a JSON object".to_string());
        };

        if let Some(v) = obj.get("editor.fontSize").and_then(Value::as_f64) {
            self.font_size = (v as f32).clamp(8.0, 32.0);
        }
        if let Some(v) = obj.get("editor.tabSize").and_then(Value::as_u64) {
            self.tab_size = (v as usize).clamp(1, 16);
        }
        if let Some(v) = obj.get("editor.insertSpaces").and_then(Value::as_bool) {
            self.insert_spaces = v;
        }
        if let Some(v) = obj.get("editor.wordWrap") {
            if let Some(b) = v.as_bool() {
                self.word_wrap = b;
            } else if let Some(s) = v.as_str() {
                self.word_wrap = !s.eq_ignore_ascii_case("off");
            }
        }
        if let Some(v) = obj
            .get("files.trimTrailingWhitespace")
            .and_then(Value::as_bool)
        {
            self.trim_trailing_whitespace = v;
        }
        if let Some(v) = obj.get("editor.formatOnSave").and_then(Value::as_bool) {
            self.format_on_save = v;
        }
        if let Some(v) = obj.get("workbench.colorTheme").and_then(Value::as_str) {
            self.color_theme = v.to_string();
            self.color_theme_configured = true;
        }
        if let Some(v) = obj.get("errorLens.enabled").and_then(Value::as_bool) {
            self.error_lens_enabled = v;
        }
        if let Some(v) = obj
            .get("agentWeb.port")
            .or_else(|| obj.get("agents.web.port"))
            .and_then(Value::as_u64)
        {
            if (1..=u16::MAX as u64).contains(&v) {
                self.agent_web_port = v as u16;
            }
        }
        if let Some(v) = obj
            .get("agentWeb.bindLan")
            .or_else(|| obj.get("agents.web.bind_lan"))
            .and_then(Value::as_bool)
        {
            self.agent_web_bind_lan = v;
        }

        Ok(())
    }

    /// Updates `"workbench.colorTheme"` in an existing `settings.json` file so
    /// theme changes made via the Theme Picker stay in sync with user settings.
    pub fn persist_color_theme(path: &Path, theme_name: &str) {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return;
        };
        let escaped =
            serde_json::to_string(theme_name).unwrap_or_else(|_| format!("\"{theme_name}\""));
        let updated = if let Some(replaced) =
            replace_json_string_field(&raw, "workbench.colorTheme", &escaped)
        {
            replaced
        } else if let Ok(mut val) = serde_json::from_str::<Value>(&strip_jsonc(&raw)) {
            if let Some(obj) = val.as_object_mut() {
                obj.insert(
                    "workbench.colorTheme".to_string(),
                    Value::String(theme_name.to_string()),
                );
                serde_json::to_string_pretty(&val).unwrap_or(raw)
            } else {
                return;
            }
        } else {
            return;
        };
        let _ = std::fs::write(path, updated);
    }

    /// Updates `"editor.formatOnSave"` in `settings.json`, creating the file from
    /// the default template if it does not yet exist.
    pub fn persist_format_on_save(path: &Path, enabled: bool) {
        let raw = std::fs::read_to_string(path)
            .unwrap_or_else(|_| Self::default_template().to_string());
        let Ok(mut val) = serde_json::from_str::<Value>(&strip_jsonc(&raw)) else {
            return;
        };
        let Some(obj) = val.as_object_mut() else {
            return;
        };
        obj.insert("editor.formatOnSave".to_string(), Value::Bool(enabled));
        if let Ok(pretty) = serde_json::to_string_pretty(&val) {
            let _ = crate::write_text_atomic(path, &format!("{pretty}\n"));
        }
    }

    pub fn default_template() -> &'static str {
        r#"{
  // fastIde User Settings (changes apply automatically when saved)
  "workbench.colorTheme": "Dark+",
  "editor.fontSize": 14,
  "editor.tabSize": 4,
  "editor.insertSpaces": true,
  "editor.wordWrap": "on",
  "editor.formatOnSave": false,
  "files.trimTrailingWhitespace": false
}
"#
    }
}

/// Strips `//` line comments, `/* */` block comments, and trailing commas outside
/// string literals so standard VS Code JSONC files parse with `serde_json`.
fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut no_comments = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            no_comments.push(b as char);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }

        if b == b'"' {
            in_str = true;
            no_comments.push('"');
            i += 1;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            let Some(ch) = input[i..].chars().next() else {
                break;
            };
            no_comments.push(ch);
            i += ch.len_utf8();
        }
    }

    // Remove trailing commas before `}` or `]`.
    let mut out = String::with_capacity(no_comments.len());
    let chars: Vec<char> = no_comments.chars().collect();
    let mut j = 0;
    in_str = false;
    escaped = false;
    while j < chars.len() {
        let ch = chars[j];
        if in_str {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            j += 1;
            continue;
        }
        if ch == '"' {
            in_str = true;
            out.push(ch);
            j += 1;
            continue;
        }
        if ch == ',' {
            let mut k = j + 1;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            if k < chars.len() && matches!(chars[k], '}' | ']') {
                j += 1;
                continue;
            }
        }
        out.push(ch);
        j += 1;
    }
    out
}

/// Replaces the string literal value of a top-level JSONC key while preserving
/// comments and surrounding formatting.
fn replace_json_string_field(raw: &str, key: &str, new_quoted_val: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if raw[i..].starts_with(&needle) {
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b':' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    let val_start = j;
                    j += 1;
                    let mut escaped = false;
                    while j < bytes.len() {
                        let b = bytes[j];
                        if escaped {
                            escaped = false;
                        } else if b == b'\\' {
                            escaped = true;
                        } else if b == b'"' {
                            let val_end = j + 1;
                            let mut out = String::with_capacity(raw.len() + new_quoted_val.len());
                            out.push_str(&raw[..val_start]);
                            out.push_str(new_quoted_val);
                            out.push_str(&raw[val_end..]);
                            return Some(out);
                        }
                        j += 1;
                    }
                }
            }
        }
        if bytes[i] == b'"' {
            i += 1;
            let mut escaped = false;
            while i < bytes.len() {
                let b = bytes[i];
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_jsonc_with_comments_and_trailing_commas() {
        let mut s = Settings::default();
        let raw = r#"{
            // comment
            "editor.fontSize": 16,
            "editor.tabSize": 2,
            "editor.insertSpaces": false,
            "editor.wordWrap": "off",
            /* block comment */
            "files.trimTrailingWhitespace": true,
        }"#;
        s.apply_jsonc(raw).unwrap();
        assert_eq!(s.font_size, 16.0);
        assert_eq!(s.tab_size, 2);
        assert!(!s.insert_spaces);
        assert!(!s.word_wrap);
        assert!(s.trim_trailing_whitespace);
        assert!(s.error_lens_enabled);

        s.apply_jsonc(r#"{ "errorLens.enabled": false }"#).unwrap();
        assert!(!s.error_lens_enabled);
    }

    #[test]
    fn default_template_parses_cleanly() {
        let mut s = Settings::default();
        s.apply_jsonc(Settings::default_template()).unwrap();
        assert_eq!(
            s,
            Settings {
                color_theme_configured: true,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn persist_color_theme_preserves_comments_and_updates_value() {
        let path = std::env::temp_dir().join(format!(
            "fastide-settings-theme-test-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, Settings::default_template()).unwrap();
        Settings::persist_color_theme(&path, "Tokyo Night");
        let updated = std::fs::read_to_string(&path).unwrap();
        assert!(updated.contains("// fastIde User Settings"));
        let mut reloaded = Settings::default();
        reloaded.apply_jsonc(&updated).unwrap();
        assert_eq!(reloaded.color_theme, "Tokyo Night");
        assert!(reloaded.color_theme_configured);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn persist_color_theme_inserts_field_when_absent() {
        let path = std::env::temp_dir().join(format!(
            "fastide-settings-insert-theme-test-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, r#"{ "editor.fontSize": 15 }"#).unwrap();
        Settings::persist_color_theme(&path, "Gruvbox Dark");
        let updated = std::fs::read_to_string(&path).unwrap();
        let mut reloaded = Settings::default();
        reloaded.apply_jsonc(&updated).unwrap();
        assert_eq!(reloaded.color_theme, "Gruvbox Dark");
        assert!(reloaded.color_theme_configured);
        assert_eq!(reloaded.font_size, 15.0);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn parses_agent_web_settings_and_ignores_invalid_ports() {
        let mut s = Settings::default();
        assert_eq!(s.agent_web_port, 7842);
        assert!(s.agent_web_bind_lan);

        s.apply_jsonc(
            r#"{
                "agentWeb.port": 9123,
                "agentWeb.bindLan": false,
            }"#,
        )
        .unwrap();
        assert_eq!(s.agent_web_port, 9123);
        assert!(!s.agent_web_bind_lan);

        s.apply_jsonc(
            r#"{
                "agents.web.port": 8088,
                "agents.web.bind_lan": true,
            }"#,
        )
        .unwrap();
        assert_eq!(s.agent_web_port, 8088);
        assert!(s.agent_web_bind_lan);

        // Out-of-range, zero, negative, or wrong-typed ports leave previous value intact.
        for bad in [
            r#"{ "agents.web.port": 0 }"#,
            r#"{ "agents.web.port": 70000 }"#,
            r#"{ "agents.web.port": -1 }"#,
            r#"{ "agents.web.port": "9000" }"#,
        ] {
            s.apply_jsonc(bad).unwrap();
            assert_eq!(s.agent_web_port, 8088, "bad input: {bad}");
        }
    }
}
