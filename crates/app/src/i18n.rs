//! Lightweight English / Spanish UI localization for fastIde.
//!
//! Controlled by `"workbench.language"` in `settings.json` (and switchable live
//! from the Command Palette via `Preferences: Display Language`, the File menu,
//! or the interactive tutorial's `EN | ES` toggle).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiLang {
    En,
    Es,
}

impl UiLang {
    pub fn from_code(code: &str) -> Self {
        if code.trim().eq_ignore_ascii_case("es") {
            Self::Es
        } else {
            Self::En
        }
    }

    pub fn as_code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
        }
    }

    /// Picks the English or Spanish string for the active UI language.
    #[inline]
    pub fn t(self, en: &'static str, es: &'static str) -> &'static str {
        match self {
            Self::En => en,
            Self::Es => es,
        }
    }

    /// Translates menu bar top-level labels.
    pub fn menu_bar_label(self, en: &'static str) -> &'static str {
        if self == Self::En {
            return en;
        }
        match en {
            "File" => "Archivo",
            "Edit" => "Editar",
            "Selection" => "Selección",
            "View" => "Ver",
            "Go" => "Ir",
            "Terminal" => "Terminal",
            "Help" => "Ayuda",
            other => other,
        }
    }

    /// Translates standard menu item labels into Spanish when `self == UiLang::Es`.
    pub fn menu_item_label(self, en: &'static str) -> &'static str {
        if self == Self::En {
            return en;
        }
        match en {
            "New Text File" => "Nuevo archivo de texto",
            "New Window" => "Nueva ventana",
            "Open Folder..." => "Abrir carpeta...",
            "Open Folder in New Window..." => "Abrir carpeta en nueva ventana...",
            "Connect to WSL..." => "Conectar a WSL...",
            "Add Folder to Workspace..." => "Añadir carpeta al workspace...",
            "Remove Folder from Workspace..." => "Quitar carpeta del workspace...",
            "Save" => "Guardar",
            "Save As..." => "Guardar como...",
            "Close Editor" => "Cerrar editor",
            "Preferences: Settings (JSON)" => "Preferencias: Configuración (JSON)",
            "Preferences: Color Theme" => "Preferencias: Tema de color",
            "Preferences: Display Language" => "Preferencias: Idioma de la interfaz",
            "Preferences: Keybindings" => "Preferencias: Atajos de teclado",
            "Select Keymap Preset" => "Seleccionar mapa de teclado",
            "Undo" => "Deshacer",
            "Redo" => "Rehacer",
            "Cut" => "Cortar",
            "Copy" => "Copiar",
            "Paste" => "Pegar",
            "Find" => "Buscar",
            "Replace" => "Reemplazar",
            "Find in Files" => "Buscar en archivos",
            "Toggle Line Comment" => "Alternar comentario de línea",
            "Toggle Block Comment" => "Alternar comentario de bloque",
            "Select All" => "Seleccionar todo",
            "Expand Line Selection" => "Expandir selección de línea",
            "Add Cursor Above" => "Añadir cursor arriba",
            "Add Cursor Below" => "Añadir cursor abajo",
            "Add Selection to Next Find Match" => "Añadir selección a la siguiente coincidencia",
            "Explorer" => "Explorador",
            "Search" => "Buscar",
            "Source Control" => "Control de versiones",
            "Problems" => "Problemas",
            "Agents" => "Agentes",
            "Toggle Word Wrap" => "Alternar ajuste de línea",
            "Zoom In" => "Acercar",
            "Zoom Out" => "Alejar",
            "Reset Zoom" => "Restablecer zoom",
            "Split Editor" => "Dividir editor",
            "Customize Layout..." => "Personalizar diseño...",
            "Toggle Sidebar" => "Alternar barra lateral",
            "Toggle Panel" => "Alternar panel",
            "Toggle Auxiliary Bar" => "Alternar barra auxiliar",
            "Open Next Editor" => "Siguiente editor",
            "Open Previous Editor" => "Editor anterior",
            "Go to File..." => "Ir al archivo...",
            "Go to Line/Column..." => "Ir a línea/columna...",
            "Go to Definition" => "Ir a definición",
            "Show All Commands" => "Mostrar todos los comandos",
            "New Terminal" => "Nueva terminal",
            "Launch Terminal..." => "Abrir terminal (elegir workspace)...",
            "Launch Agent..." => "Abrir agente IA...",
            "Toggle Terminal" => "Alternar terminal",
            "Clear Terminal" => "Limpiar terminal",
            "Kill Terminal" => "Cerrar terminal",
            "Start Interactive Tutorial" => "Iniciar tutorial interactivo",
            "Open Keybindings" => "Abrir atajos de teclado",
            "Check for Updates" => "Buscar actualizaciones",
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_lang_parses_codes_and_translates_menus() {
        assert_eq!(UiLang::from_code("en"), UiLang::En);
        assert_eq!(UiLang::from_code("ES"), UiLang::Es);
        assert_eq!(UiLang::from_code("unknown"), UiLang::En);

        assert_eq!(UiLang::En.menu_bar_label("File"), "File");
        assert_eq!(UiLang::Es.menu_bar_label("File"), "Archivo");
        assert_eq!(UiLang::Es.menu_bar_label("Help"), "Ayuda");
        assert_eq!(
            UiLang::Es.menu_item_label("Preferences: Display Language"),
            "Preferencias: Idioma de la interfaz"
        );
        assert_eq!(UiLang::Es.t("Save", "Guardar"), "Guardar");
        assert_eq!(UiLang::En.t("Save", "Guardar"), "Save");
    }
}
