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

/// Splits a font picker specification (`"Family"`, `"Family:italic"`, or `":italic"`)
/// into its base family name and italic flag.
pub fn split_font_spec(spec: &str) -> (&str, bool) {
    let trimmed = spec.trim();
    if let Some(base) = trimmed.strip_suffix(":italic") {
        (base.trim(), true)
    } else {
        (trimmed, false)
    }
}

/// Curated cross-platform font catalog for the `workbench.action.selectFont` picker.
/// Fonts that are not installed are filtered out by [`installed_font_choices`].
pub fn font_choices() -> &'static [FontChoice] {
    const CHOICES: &[FontChoice] = &[
        FontChoice {
            name: "System Default",
            family: "",
            category: "Default",
        },
        FontChoice {
            name: "System Default Italic",
            family: ":italic",
            category: "Cursive / Italic",
        },
        // --- Monospace ---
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
            name: "Fira Mono",
            family: "Fira Mono",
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
            name: "Liberation Mono",
            family: "Liberation Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "Bitstream Vera Sans Mono",
            family: "Bitstream Vera Sans Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "Noto Sans Mono",
            family: "Noto Sans Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "Adwaita Mono",
            family: "Adwaita Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "MesloLGS Nerd Font Mono",
            family: "MesloLGS Nerd Font Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "FantasqueSansM Nerd Font Mono",
            family: "FantasqueSansM Nerd Font Mono",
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
            name: "Victor Mono",
            family: "Victor Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "Maple Mono",
            family: "Maple Mono",
            category: "Monospace",
        },
        FontChoice {
            name: "Inconsolata",
            family: "Inconsolata",
            category: "Monospace",
        },
        FontChoice {
            name: "Roboto Mono",
            family: "Roboto Mono",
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
        // --- UI Sans ---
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
        FontChoice {
            name: "Adwaita Sans",
            family: "Adwaita Sans",
            category: "UI Sans",
        },
        FontChoice {
            name: "Noto Sans",
            family: "Noto Sans",
            category: "UI Sans",
        },
        FontChoice {
            name: "DejaVu Sans",
            family: "DejaVu Sans",
            category: "UI Sans",
        },
        FontChoice {
            name: "Liberation Sans",
            family: "Liberation Sans",
            category: "UI Sans",
        },
        FontChoice {
            name: "Bitstream Vera Sans",
            family: "Bitstream Vera Sans",
            category: "UI Sans",
        },
        FontChoice {
            name: "Fira Sans",
            family: "Fira Sans",
            category: "UI Sans",
        },
        FontChoice {
            name: "Roboto",
            family: "Roboto",
            category: "UI Sans",
        },
        FontChoice {
            name: "Open Sans",
            family: "Open Sans",
            category: "UI Sans",
        },
        // --- Serif ---
        FontChoice {
            name: "Noto Serif",
            family: "Noto Serif",
            category: "Serif",
        },
        FontChoice {
            name: "Noto Serif Display",
            family: "Noto Serif Display",
            category: "Serif",
        },
        FontChoice {
            name: "DejaVu Serif",
            family: "DejaVu Serif",
            category: "Serif",
        },
        FontChoice {
            name: "Liberation Serif",
            family: "Liberation Serif",
            category: "Serif",
        },
        FontChoice {
            name: "Bitstream Vera Serif",
            family: "Bitstream Vera Serif",
            category: "Serif",
        },
        FontChoice {
            name: "Georgia",
            family: "Georgia",
            category: "Serif",
        },
        // --- Cursive / Italic ---
        FontChoice {
            name: "JetBrains Mono Italic",
            family: "JetBrains Mono:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Cascadia Code Italic",
            family: "Cascadia Code:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Fira Code Italic",
            family: "Fira Code:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Hack Italic",
            family: "Hack:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "DejaVu Sans Mono Italic",
            family: "DejaVu Sans Mono:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Liberation Mono Italic",
            family: "Liberation Mono:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Adwaita Mono Italic",
            family: "Adwaita Mono:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Noto Sans Mono Italic",
            family: "Noto Sans Mono:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "MesloLGS Nerd Font Mono Italic",
            family: "MesloLGS Nerd Font Mono:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "FantasqueSansM Nerd Font Mono Italic",
            family: "FantasqueSansM Nerd Font Mono:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Victor Mono Italic",
            family: "Victor Mono:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Noto Serif Italic",
            family: "Noto Serif:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Noto Serif Display Italic",
            family: "Noto Serif Display:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "DejaVu Serif Italic",
            family: "DejaVu Serif:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Liberation Serif Italic",
            family: "Liberation Serif:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Bitstream Vera Serif Italic",
            family: "Bitstream Vera Serif:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Cantarell Italic",
            family: "Cantarell:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Noto Sans Italic",
            family: "Noto Sans:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "DejaVu Sans Italic",
            family: "DejaVu Sans:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Liberation Sans Italic",
            family: "Liberation Sans:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Adwaita Sans Italic",
            family: "Adwaita Sans:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Inter Italic",
            family: "Inter:italic",
            category: "Cursive / Italic",
        },
        FontChoice {
            name: "Fira Sans Italic",
            family: "Fira Sans:italic",
            category: "Cursive / Italic",
        },
    ];
    CHOICES
}

/// Filters [`font_choices`] to entries whose base family is actually installed on the
/// current system (so switching fonts always produces a real visual change).
pub fn installed_font_choices(available_families: &[String]) -> Vec<FontChoice> {
    if available_families.is_empty() {
        return font_choices().to_vec();
    }
    let installed: std::collections::HashSet<String> = available_families
        .iter()
        .map(|f| f.trim().to_ascii_lowercase())
        .collect();
    font_choices()
        .iter()
        .copied()
        .filter(|choice| {
            let (base, _italic) = split_font_spec(choice.family);
            base.is_empty() || installed.contains(&base.to_ascii_lowercase())
        })
        .collect()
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
        Self::mono_font_for(None)
    }

    /// Builds the monospace editor font, preferring `override_family` when non-empty
    /// and falling back to the platform-resolved monospace family and standard fallbacks.
    pub fn mono_font_for(override_family: Option<&str>) -> Font {
        let system_mono = Self::mono_font_family();
        let (base_override, italic) = override_family
            .map(split_font_spec)
            .map(|(f, it)| ((!f.is_empty()).then_some(f), it))
            .unwrap_or((None, false));
        let primary = match base_override {
            Some(family) => SharedString::from(family.to_string()),
            None => system_mono.clone(),
        };
        let mut fallback_list = Vec::with_capacity(8);
        if base_override.is_some() {
            fallback_list.push(system_mono.to_string());
        }
        fallback_list.extend([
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
            fallbacks: Some(FontFallbacks::from_fonts(fallback_list)),
            weight: FontWeight::NORMAL,
            style: if italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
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

    #[test]
    fn installed_font_choices_filters_missing_families_and_keeps_defaults() {
        let available = vec!["Hack".to_string(), "Noto Serif".to_string()];
        let filtered = installed_font_choices(&available);
        let names: Vec<&str> = filtered.iter().map(|c| c.name).collect();
        assert!(names.contains(&"System Default"));
        assert!(names.contains(&"System Default Italic"));
        assert!(names.contains(&"Hack"));
        assert!(names.contains(&"Hack Italic"));
        assert!(names.contains(&"Noto Serif"));
        assert!(names.contains(&"Noto Serif Italic"));
        assert!(!names.contains(&"Consolas"));
        assert!(!names.contains(&"Menlo"));
    }

    #[test]
    fn split_font_spec_parses_italic_suffix() {
        assert_eq!(split_font_spec(""), ("", false));
        assert_eq!(split_font_spec(":italic"), ("", true));
        assert_eq!(split_font_spec("Hack"), ("Hack", false));
        assert_eq!(split_font_spec("Hack:italic"), ("Hack", true));
    }
}
