//! Monospace font resolution for the editor and terminal. On Linux the installed family
//! is looked up with `fc-match` off the UI thread (`resolve_mono_font_family_blocking`);
//! everything else reads the cached result through `mono_font_family`.

use std::sync::OnceLock;

use gpui::{Font, FontFallbacks, FontFeatures, FontStyle, FontWeight, SharedString};

use super::EditorView;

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
