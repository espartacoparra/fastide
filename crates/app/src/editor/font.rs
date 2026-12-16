//! Monospace font resolution for the editor and terminal. On Linux the installed family
//! is looked up with `fc-match` off the UI thread (`resolve_mono_font_family_blocking`);
//! everything else reads the cached result through `mono_font_family`.

use std::sync::OnceLock;

use gpui::{Font, FontFallbacks, FontFeatures, FontStyle, FontWeight, SharedString};

use super::EditorView;

/// One entry in the curated font picker. `family` is the exact family name passed to
/// GPUI; an empty `family` means "System Default" (the platform monospace font).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontChoice {
    pub name: &'static str,
    pub family: &'static str,
    pub category: &'static str,
}

/// Curated cross-platform font catalog for the `workbench.action.selectFont` picker.
/// Fonts that are not installed simply fall back through `EditorView::mono_font`.
#[allow(dead_code)] // Consumed by the SelectFont picker wiring.
pub fn font_choices() -> &'static [FontChoice] {
    const CHOICES: &[FontChoice] = &[
        FontChoice {
            name: "System Default",
            family: "",
            category: "Default",
        },
        FontChoice {
            name: "JetBrains Mono",
            family: "JetBrains Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "Cascadia Code",
            family: "Cascadia Code",
            category: "Monospace",
        },
        FontChoice {
            name: "Fira Code",
            family: "Fira Code",
            category: "Monospace",
        },
        FontChoice {
            name: "Source Code Pro",
            family: "Source Code Pro",
            category: "Monospace",
        },
        FontChoice {
            name: "IBM Plex Mono",
            family: "IBM Plex Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "DejaVu Sans Mono",
            family: "DejaVu Sans Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "Ubuntu Mono",
            family: "Ubuntu Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "Hack",
            family: "Hack",
            category: "Monospace",
        },
        FontChoice {
            name: "Iosevka",
            family: "Iosevka",
            category: "Monospace",
        },
        FontChoice {
            name: "Consolas",
            family: "Consolas",
            category: "Monospace",
        },
        FontChoice {
            name: "Menlo",
            family: "Menlo",
            category: "Monospace",
        },
        FontChoice {
            name: "SF Mono",
            family: "SF Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "Inter",
            family: "Inter",
            category: "UI Sans",
        },
        FontChoice {
            name: "Segoe UI",
            family: "Segoe UI",
            category: "UI Sans",
        },
        FontChoice {
            name: "Ubuntu",
            family: "Ubuntu",
            category: "UI Sans",
        },
        FontChoice {
            name: "Cantarell",
            family: "Cantarell",
            category: "UI Sans",
        },
    ];
    CHOICES
}

impl EditorView {
    /// Platform default monospace font family used immediately without spawning
    /// any subprocess on the UI thread.
    fn default_mono_font_family() -> SharedString {
        #[cfg(target_os = "macos")]
        {
            SharedString::from("Menlo")
        }
        #[cfg(target_os = "windows")]
        {
            SharedString::from("Consolas")
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            SharedString::from("DejaVu Sans Mono")
        }
    }

    fn resolved_mono_font_cell() -> &'static OnceLock<SharedString> {
        static FAMILY: OnceLock<SharedString> = OnceLock::new();
        &FAMILY
    }

    /// Resolves the installed monospace font family on a background thread
    /// (Linux `fc-match`). Returns `true` if a non-default family was resolved
    /// so the caller can trigger a UI repaint.
    pub fn resolve_mono_font_family_blocking() -> bool {
        let cell = Self::resolved_mono_font_cell();
        if cell.get().is_some() {
            return false;
        }
        let default_family = Self::default_mono_font_family();
        #[cfg(target_os = "linux")]
        let resolved = {
            let mut found = None;
            if let Ok(out) = std::process::Command::new("fc-match")
                .args(["-f", "%{family}", "monospace"])
                .output()
            {
                if out.status.success() {
                    let raw = String::from_utf8_lossy(&out.stdout);
                    if let Some(first) = raw
                        .split(',')
                        .next()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        found = Some(SharedString::from(first.to_string()));
                    }
                }
            }
            found.unwrap_or_else(|| default_family.clone())
        };
        #[cfg(not(target_os = "linux"))]
        let resolved = default_family.clone();

        let changed = resolved != default_family;
        let _ = cell.set(resolved);
        changed
    }

    /// Resolves a real installed monospace font family name without blocking
    /// the UI thread.
    ///
    /// GPUI's `CosmicTextSystem` looks up font faces by exact family name, so the CSS
    /// generic `"monospace"` fails to match and silently falls back to a proportional UI
    /// font — which breaks terminal column/cursor alignment and TUI box-drawing.
    pub fn mono_font_family() -> SharedString {
        Self::resolved_mono_font_cell()
            .get()
            .cloned()
            .unwrap_or_else(Self::default_mono_font_family)
    }

    pub fn mono_font() -> Font {
        let primary = Self::mono_font_family();
        let fallbacks = FontFallbacks::from_fonts(vec![
            "MesloLGS Nerd Font Mono".to_string(),
            "JetBrains Mono".to_string(),
            "Noto Sans Mono".to_string(),
            "DejaVu Sans Mono".to_string(),
            "Liberation Mono".to_string(),
            "PowerlineSymbols".to_string(),
            "Noto Color Emoji".to_string(),
        ]);
        Font {
            family: primary,
            features: FontFeatures::default(),
            fallbacks: Some(fallbacks),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_catalog_starts_with_system_default_and_has_unique_names() {
        let choices = font_choices();
        assert_eq!(choices[0].name, "System Default");
        assert_eq!(choices[0].family, "");
        assert_eq!(choices[0].category, "Default");
        for (i, a) in choices.iter().enumerate() {
            for b in &choices[i + 1..] {
                assert_ne!(a.name, b.name);
            }
            if a.family.is_empty() {
                assert_eq!(a.name, "System Default");
            }
        }
    }

    #[test]
    fn font_catalog_includes_curated_monospace_and_ui_fonts() {
        let names: Vec<&str> = font_choices().iter().map(|c| c.name).collect();
        for expected in [
            "JetBrains Mono",
            "Cascadia Code",
            "Fira Code",
            "Source Code Pro",
            "IBM Plex Mono",
            "DejaVu Sans Mono",
            "Ubuntu Mono",
            "Hack",
            "Iosevka",
            "Consolas",
            "Menlo",
            "SF Mono",
            "Inter",
            "Segoe UI",
            "Ubuntu",
            "Cantarell",
        ] {
            assert!(names.contains(&expected), "missing {expected}");
        }
        let mono = font_choices()
            .iter()
            .find(|c| c.name == "Fira Code")
            .unwrap();
        assert_eq!(mono.family, "Fira Code");
        assert_eq!(mono.category, "Monospace");
        let ui = font_choices().iter().find(|c| c.name == "Inter").unwrap();
        assert_eq!(ui.category, "UI Sans");
    }
}
