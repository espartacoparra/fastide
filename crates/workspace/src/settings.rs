//! Layered JSONC settings (`~/.config/fastide/settings.json` + `<workspace>/.fastide/settings.json`).

use std::path::Path;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub font_size: f32,
    /// `"editor.fontFamily"`; `None` keeps the platform default monospace font.
    pub font_family: Option<String>,
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub word_wrap: bool,
    pub trim_trailing_whitespace: bool,
    pub format_on_save: bool,
    pub color_theme: String,
    pub color_theme_configured: bool,
    pub ui_style: String,
    pub error_lens_enabled: bool,
    pub agent_web_port: u16,
    pub agent_web_bind_lan: bool,
    pub show_welcome_tutorial: bool,
    pub tutorial_language: String,
    pub ui_language: String,
}

/// Default switchable UI style id (`"workbench.uiStyle"`).
pub const DEFAULT_UI_STYLE: &str = "layered-atelier";

impl Default for Settings {
    fn default() -> Self {
        Self {
            font_size: 14.0,
            font_family: None,
            tab_size: 4,
            insert_spaces: true,
            word_wrap: true,
            trim_trailing_whitespace: false,
            format_on_save: false,
            color_theme: "Dark+".to_string(),
            color_theme_configured: false,
            ui_style: DEFAULT_UI_STYLE.to_string(),
            error_lens_enabled: true,
            agent_web_port: 7842,
            agent_web_bind_lan: true,
            show_welcome_tutorial: true,
            tutorial_language: "en".to_string(),
            ui_language: "en".to_string(),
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
        if let Some(v) = obj.get("editor.fontFamily").and_then(Value::as_str) {
            let trimmed = v.trim();
            self.font_family = (!trimmed.is_empty()).then(|| trimmed.to_string());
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
        if let Some(v) = obj.get("workbench.uiStyle").and_then(Value::as_str) {
            self.ui_style = v.to_string();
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
        if let Some(v) = obj
            .get("workbench.showWelcomeTutorial")
            .and_then(Value::as_bool)
        {
            self.show_welcome_tutorial = v;
        }
        if let Some(v) = obj
            .get("workbench.tutorialLanguage")
            .and_then(Value::as_str)
        {
            let trimmed = v.trim();
            if trimmed.eq_ignore_ascii_case("es") {
                self.tutorial_language = "es".to_string();
            } else if trimmed.eq_ignore_ascii_case("en") {
                self.tutorial_language = "en".to_string();
            }
        }
        if let Some(v) = obj.get("workbench.language").and_then(Value::as_str) {
            let trimmed = v.trim();
            if trimmed.eq_ignore_ascii_case("es") {
                self.ui_language = "es".to_string();
                self.tutorial_language = "es".to_string();
            } else if trimmed.eq_ignore_ascii_case("en") {
                self.ui_language = "en".to_string();
                self.tutorial_language = "en".to_string();
            }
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

    /// Updates `"workbench.uiStyle"` in `settings.json`, mirroring
    /// [`Settings::persist_color_theme`]. An existing key is replaced in place
    /// (comments kept); when absent the file is re-serialized, as for the theme.
    pub fn persist_ui_style(path: &Path, style_id: &str) -> std::io::Result<()> {
        let raw = std::fs::read_to_string(path)?;
        let escaped = serde_json::to_string(style_id).unwrap_or_else(|_| format!("\"{style_id}\""));
        let updated = if let Some(replaced) =
            replace_json_string_field(&raw, "workbench.uiStyle", &escaped)
        {
            replaced
        } else {
            let mut val = serde_json::from_str::<Value>(&strip_jsonc(&raw))
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
            let obj = val.as_object_mut().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "settings root is not an object",
                )
            })?;
            obj.insert(
                "workbench.uiStyle".to_string(),
                Value::String(style_id.to_string()),
            );
            serde_json::to_string_pretty(&val)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?
        };
        std::fs::write(path, updated)
    }

    /// Updates `"editor.fontFamily"` in `settings.json`, mirroring
    /// [`Settings::persist_ui_style`]: an existing key is replaced in place (comments
    /// kept), otherwise the key is inserted; a missing file is an error.
    pub fn persist_font_family(path: &Path, font_family: &str) -> std::io::Result<()> {
        let raw = std::fs::read_to_string(path)?;
        let escaped = serde_json::to_string(font_family).unwrap_or_else(|_| format!("\"{font_family}\""));
        let updated = if let Some(replaced) =
            replace_json_string_field(&raw, "editor.fontFamily", &escaped)
        {
            replaced
        } else {
            let mut val = serde_json::from_str::<Value>(&strip_jsonc(&raw))
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
            let obj = val.as_object_mut().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "settings root is not an object",
                )
            })?;
            obj.insert(
                "editor.fontFamily".to_string(),
                Value::String(font_family.to_string()),
            );
            serde_json::to_string_pretty(&val)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?
        };
        std::fs::write(path, updated)
    }

    /// Updates `"editor.formatOnSave"` in `settings.json`, creating the file from
    /// the default template if it does not yet exist.
    pub fn persist_format_on_save(path: &Path, enabled: bool) {
        Self::persist_bool_setting(path, "editor.formatOnSave", enabled);
    }

    /// Updates `"workbench.showWelcomeTutorial"` in `settings.json`, creating the
    /// file from the default template if it does not yet exist.
    pub fn persist_show_welcome_tutorial(path: &Path, show: bool) {
        Self::persist_bool_setting(path, "workbench.showWelcomeTutorial", show);
    }

    /// Updates `"workbench.tutorialLanguage"` in `settings.json`, creating the
    /// file from the default template if it does not yet exist.
    pub fn persist_tutorial_language(path: &Path, lang: &str) {
        Self::persist_language_key(path, "workbench.tutorialLanguage", lang);
    }

    /// Updates `"workbench.language"` (and keeps `"workbench.tutorialLanguage"` in sync)
    /// in `settings.json`, creating the file from the default template if it does not yet exist.
    pub fn persist_ui_language(path: &Path, lang: &str) {
        let normalized = if lang.trim().eq_ignore_ascii_case("es") {
            "es"
        } else {
            "en"
        };
        let raw =
            std::fs::read_to_string(path).unwrap_or_else(|_| Self::default_template().to_string());
        let Ok(mut val) = serde_json::from_str::<Value>(&strip_jsonc(&raw)) else {
            return;
        };
        let Some(obj) = val.as_object_mut() else {
            return;
        };
        obj.insert(
            "workbench.language".to_string(),
            Value::String(normalized.to_string()),
        );
        obj.insert(
            "workbench.tutorialLanguage".to_string(),
            Value::String(normalized.to_string()),
        );
        if let Ok(pretty) = serde_json::to_string_pretty(&val) {
            let _ = crate::write_text_atomic(path, &format!("{pretty}\n"));
        }
    }

    fn persist_language_key(path: &Path, key: &str, lang: &str) {
        let normalized = if lang.trim().eq_ignore_ascii_case("es") {
            "es"
        } else {
            "en"
        };
        let raw =
            std::fs::read_to_string(path).unwrap_or_else(|_| Self::default_template().to_string());
        let Ok(mut val) = serde_json::from_str::<Value>(&strip_jsonc(&raw)) else {
            return;
        };
        let Some(obj) = val.as_object_mut() else {
            return;
        };
        obj.insert(key.to_string(), Value::String(normalized.to_string()));
        if let Ok(pretty) = serde_json::to_string_pretty(&val) {
            let _ = crate::write_text_atomic(path, &format!("{pretty}\n"));
        }
    }

    fn persist_bool_setting(path: &Path, key: &str, enabled: bool) {
        let raw =
            std::fs::read_to_string(path).unwrap_or_else(|_| Self::default_template().to_string());
        let Ok(mut val) = serde_json::from_str::<Value>(&strip_jsonc(&raw)) else {
            return;
        };
        let Some(obj) = val.as_object_mut() else {
            return;
        };
        obj.insert(key.to_string(), Value::Bool(enabled));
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
    fn persist_ui_style_replaces_or_inserts_value() {
        let path = std::env::temp_dir().join(format!(
            "fastide-settings-ui-style-test-{}.json",
            std::process::id()
        ));
        // Insert path: key absent.
        std::fs::write(&path, r#"{ "editor.fontSize": 15 }"#).unwrap();
        Settings::persist_ui_style(&path, "cyberpunk-netrunner").unwrap();
        let inserted = std::fs::read_to_string(&path).unwrap();
        let mut reloaded = Settings::default();
        reloaded.apply_jsonc(&inserted).unwrap();
        assert_eq!(reloaded.ui_style, "cyberpunk-netrunner");
        assert_eq!(reloaded.font_size, 15.0);

        // Replace path: key present, value updated in place.
        Settings::persist_ui_style(&path, "evangelion-nerv").unwrap();
        let replaced = std::fs::read_to_string(&path).unwrap();
        let mut reloaded = Settings::default();
        reloaded.apply_jsonc(&replaced).unwrap();
        assert_eq!(reloaded.ui_style, "evangelion-nerv");
        assert_eq!(replaced.matches("workbench.uiStyle").count(), 1);

        // Missing file is reported as an error, not silently created.
        let _ = std::fs::remove_file(&path);
        assert!(Settings::persist_ui_style(&path, "quiet-focus").is_err());
    }

    #[test]
    fn ui_style_defaults_when_absent_and_round_trips_custom_value() {
        let mut s = Settings::default();
        assert_eq!(s.ui_style, "layered-atelier");

        // Existing settings.json without the key keeps the default.
        s.apply_jsonc(r#"{ "editor.fontSize": 15 }"#).unwrap();
        assert_eq!(s.ui_style, "layered-atelier");

        // A custom value is read back verbatim.
        s.apply_jsonc(r#"{ "workbench.uiStyle": "classic-vscode", }"#)
            .unwrap();
        assert_eq!(s.ui_style, "classic-vscode");

        // A later file without the key does not clobber the applied value.
        s.apply_jsonc(r#"{ "editor.tabSize": 2 }"#).unwrap();
        assert_eq!(s.ui_style, "classic-vscode");

        // Wrong-typed values are ignored, keeping the previous value.
        s.apply_jsonc(r#"{ "workbench.uiStyle": 3 }"#).unwrap();
        assert_eq!(s.ui_style, "classic-vscode");
    }

    #[test]
    fn persist_font_family_replaces_or_inserts_value() {
        let path = std::env::temp_dir().join(format!(
            "fastide-settings-font-family-test-{}.json",
            std::process::id()
        ));
        // Insert path: key absent, other settings and defaults survive.
        std::fs::write(&path, r#"{ "editor.fontSize": 15 }"#).unwrap();
        Settings::persist_font_family(&path, "JetBrains Mono").unwrap();
        let inserted = std::fs::read_to_string(&path).unwrap();
        let mut reloaded = Settings::default();
        reloaded.apply_jsonc(&inserted).unwrap();
        assert_eq!(reloaded.font_family.as_deref(), Some("JetBrains Mono"));
        assert_eq!(reloaded.font_size, 15.0);

        // Replace path: key present, value updated in place, single occurrence.
        Settings::persist_font_family(&path, "Fira Code").unwrap();
        let replaced = std::fs::read_to_string(&path).unwrap();
        let mut reloaded = Settings::default();
        reloaded.apply_jsonc(&replaced).unwrap();
        assert_eq!(reloaded.font_family.as_deref(), Some("Fira Code"));
        assert_eq!(replaced.matches("editor.fontFamily").count(), 1);

        // Missing file is reported as an error, not silently created.
        let _ = std::fs::remove_file(&path);
        assert!(Settings::persist_font_family(&path, "Hack").is_err());
        assert!(!path.exists());
    }

    #[test]
    fn font_family_defaults_to_none_and_empty_means_system_default() {
        let mut s = Settings::default();
        assert_eq!(s.font_family, None);

        s.apply_jsonc(r#"{ "editor.fontFamily": "Cascadia Code", }"#)
            .unwrap();
        assert_eq!(s.font_family.as_deref(), Some("Cascadia Code"));

        // Empty or wrong-typed values fall back to the platform default (None) / keep previous.
        s.apply_jsonc(r#"{ "editor.fontFamily": "   " }"#).unwrap();
        assert_eq!(s.font_family, None);
        s.apply_jsonc(r#"{ "editor.fontFamily": "Hack" }"#).unwrap();
        s.apply_jsonc(r#"{ "editor.fontFamily": 7 }"#).unwrap();
        assert_eq!(s.font_family.as_deref(), Some("Hack"));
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

    #[test]
    fn tutorial_settings_default_parse_and_persist_roundtrip() {
        let mut s = Settings::default();
        assert!(s.show_welcome_tutorial);
        assert_eq!(s.tutorial_language, "en");

        s.apply_jsonc(
            r#"{
                "workbench.showWelcomeTutorial": false,
                "workbench.tutorialLanguage": "ES",
            }"#,
        )
        .unwrap();
        assert!(!s.show_welcome_tutorial);
        assert_eq!(s.tutorial_language, "es");

        // Invalid language or non-bool values leave existing settings untouched.
        s.apply_jsonc(
            r#"{
                "workbench.showWelcomeTutorial": "no",
                "workbench.tutorialLanguage": "fr",
            }"#,
        )
        .unwrap();
        assert!(!s.show_welcome_tutorial);
        assert_eq!(s.tutorial_language, "es");

        let path = std::env::temp_dir().join(format!(
            "fastide-settings-tutorial-test-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        Settings::persist_show_welcome_tutorial(&path, false);
        Settings::persist_tutorial_language(&path, "es");

        let mut reloaded = Settings::default();
        reloaded.apply_file(&path).unwrap();
        assert!(!reloaded.show_welcome_tutorial);
        assert_eq!(reloaded.tutorial_language, "es");

        Settings::persist_show_welcome_tutorial(&path, true);
        let mut reloaded2 = Settings::default();
        reloaded2.apply_file(&path).unwrap();
        assert!(reloaded2.show_welcome_tutorial);
        assert_eq!(reloaded2.tutorial_language, "es");

        let _ = std::fs::remove_file(&path);
    }
}
