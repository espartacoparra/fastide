//! Keystroke and chord representation normalized from VSCode key strings
//! (e.g. `"ctrl+shift+p"`, `"ctrl+k ctrl+s"`, `"ctrl+\`"`).

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
    pub key: String,
}

impl KeyChord {
    pub fn parse(spec: &str) -> Result<Self, String> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return Err("empty keystroke".to_string());
        }

        let mut chord = Self {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
            key: String::new(),
        };

        // Split on `+`, preserving a literal `+` key (e.g. `ctrl++` or `+`).
        let mut parts = Vec::new();
        let mut current = String::new();
        let mut chars = trimmed.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '+' {
                if current.is_empty() && chars.peek().is_none() {
                    current.push('+');
                } else {
                    parts.push(std::mem::take(&mut current));
                }
            } else {
                current.push(c);
            }
        }
        if !current.is_empty() {
            parts.push(current);
        }

        if parts.is_empty() {
            return Err(format!("invalid keystroke: {spec}"));
        }

        let last_idx = parts.len() - 1;
        for (i, raw) in parts.into_iter().enumerate() {
            let lower = raw.trim().to_ascii_lowercase();
            if i < last_idx {
                match lower.as_str() {
                    "ctrl" | "control" => chord.ctrl = true,
                    "alt" | "option" => chord.alt = true,
                    "shift" => chord.shift = true,
                    "cmd" | "meta" | "win" | "super" => chord.meta = true,
                    other => return Err(format!("unknown modifier '{other}' in '{spec}'")),
                }
            } else {
                chord.key = normalize_key_name(&lower);
            }
        }

        if chord.key.is_empty() {
            return Err(format!("missing key in '{spec}'"));
        }
        Ok(chord)
    }

    pub fn parse_sequence(spec: &str) -> Result<Vec<Self>, String> {
        let seq: Result<Vec<Self>, String> = spec.split_whitespace().map(Self::parse).collect();
        let seq = seq?;
        if seq.is_empty() {
            return Err("empty keybinding sequence".to_string());
        }
        Ok(seq)
    }
}

fn normalize_key_name(key: &str) -> String {
    match key {
        "esc" => "escape".to_string(),
        "return" => "enter".to_string(),
        "del" => "delete".to_string(),
        "bs" => "backspace".to_string(),
        "pgup" => "pageup".to_string(),
        "pgdn" => "pagedown".to_string(),
        "oem_3" | "backquote" => "`".to_string(),
        "oem_5" | "backslash" => "\\".to_string(),
        "oem_2" | "slash" => "/".to_string(),
        "spacebar" => "space".to_string(),
        other => other.to_string(),
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts: Vec<String> = Vec::with_capacity(5);
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.meta {
            parts.push("Cmd".to_string());
        }
        let key_display = match self.key.as_str() {
            "escape" => "Esc".to_string(),
            "enter" => "Enter".to_string(),
            "tab" => "Tab".to_string(),
            "space" => "Space".to_string(),
            "backspace" => "Backspace".to_string(),
            "delete" => "Delete".to_string(),
            "pageup" => "PageUp".to_string(),
            "pagedown" => "PageDown".to_string(),
            "home" => "Home".to_string(),
            "end" => "End".to_string(),
            "up" => "Up".to_string(),
            "down" => "Down".to_string(),
            "left" => "Left".to_string(),
            "right" => "Right".to_string(),
            k if k.len() == 1 => k.to_ascii_uppercase(),
            k => k.to_string(),
        };
        parts.push(key_display);
        write!(f, "{}", parts.join("+"))
    }
}

pub fn format_sequence(seq: &[KeyChord]) -> String {
    seq.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}
