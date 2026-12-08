//! Lightweight session persistence for `fastide-tui`
//! (`~/.config/fastide/tui-session.conf`).
//! Stores the last selected workspace and color theme independently from the
//! GUI app without adding any external serialization dependency.

use std::path::{Path, PathBuf};

use theme::Theme;

use crate::layout::{PanelPosition, TerminalPosition, TuiLayoutConfig, TuiLayoutPreset};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TuiSessionState {
    pub workspace: Option<PathBuf>,
    pub color_theme: Option<String>,
    pub layout: TuiLayoutConfig,
}

impl TuiSessionState {
    pub fn encode(&self) -> String {
        let mut out = String::new();
        if let Some(ws) = &self.workspace {
            out.push_str(&format!("workspace={}\n", ws.display()));
        }
        if let Some(theme) = &self.color_theme {
            if !theme.is_empty() {
                out.push_str(&format!("color_theme={theme}\n"));
            }
        }
        out.push_str(&format!("layout_preset={}\n", self.layout.preset.as_str()));
        out.push_str(&format!(
            "explorer_position={}\n",
            self.layout.explorer.as_str()
        ));
        out.push_str(&format!("git_position={}\n", self.layout.git.as_str()));
        out.push_str(&format!("left_width={}\n", self.layout.left_width));
        out.push_str(&format!("right_width={}\n", self.layout.right_width));
        out.push_str(&format!(
            "terminal_position={}\n",
            self.layout.terminal_position.as_str()
        ));
        out.push_str(&format!(
            "terminal_height={}\n",
            self.layout.terminal_height
        ));
        out.push_str(&format!("terminal_width={}\n", self.layout.terminal_width));
        out.push_str(&format!(
            "show_tab_bar={}\n",
            if self.layout.show_tab_bar { 1 } else { 0 }
        ));
        out.push_str(&format!(
            "show_status_bar={}\n",
            if self.layout.show_status_bar { 1 } else { 0 }
        ));
        out
    }

    pub fn decode(raw: &str) -> Self {
        let mut state = Self::default();
        for line in raw.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            match k.trim() {
                "workspace" => state.workspace = Some(PathBuf::from(v)),
                "color_theme" => state.color_theme = Some(v.to_string()),
                "layout_preset" => {
                    if let Some(preset) = TuiLayoutPreset::parse(v) {
                        state.layout.preset = preset;
                    }
                }
                "explorer_position" | "sidebar_position" => {
                    if let Some(pos) = PanelPosition::parse(v) {
                        state.layout.explorer = pos;
                    }
                }
                "git_position" => {
                    if let Some(pos) = PanelPosition::parse(v) {
                        state.layout.git = pos;
                    }
                }
                "left_width" => {
                    if let Ok(w) = v.parse::<u16>() {
                        state.layout.left_width = w;
                    }
                }
                "right_width" => {
                    if let Ok(w) = v.parse::<u16>() {
                        state.layout.right_width = w;
                    }
                }
                "sidebar_width" => {
                    if let Ok(w) = v.parse::<u16>() {
                        state.layout.left_width = w;
                        state.layout.right_width = w;
                    }
                }
                "terminal_position" => {
                    if let Some(pos) = TerminalPosition::parse(v) {
                        state.layout.terminal_position = pos;
                    }
                }
                "terminal_height" => {
                    if let Ok(h) = v.parse::<u16>() {
                        state.layout.terminal_height = h;
                    }
                }
                "terminal_width" => {
                    if let Ok(w) = v.parse::<u16>() {
                        state.layout.terminal_width = w;
                    }
                }
                "show_tab_bar" => state.layout.show_tab_bar = v != "0" && v != "false",
                "show_status_bar" => state.layout.show_status_bar = v != "0" && v != "false",
                _ => {}
            }
        }
        state.layout = state.layout.clamped();
        state
    }

    pub fn load_from(path: &Path) -> Option<Self> {
        let raw = std::fs::read_to_string(path).ok()?;
        Some(Self::decode(&raw))
    }

    pub fn save_to(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let encoded = self.encode();
        let tmp = path.with_extension(format!("conf.tmp.{}", std::process::id()));
        if std::fs::write(&tmp, &encoded).is_ok() {
            if std::fs::rename(&tmp, path).is_err() {
                let _ = std::fs::remove_file(&tmp);
                let _ = std::fs::write(path, encoded);
            }
        } else {
            let _ = std::fs::write(path, encoded);
        }
    }
}

pub fn tui_session_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("fastide").join("tui-session.conf"));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Some(
            PathBuf::from(home)
                .join(".config")
                .join("fastide")
                .join("tui-session.conf"),
        );
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Some(
            PathBuf::from(appdata)
                .join("fastide")
                .join("tui-session.conf"),
        );
    }
    std::env::var_os("USERPROFILE").map(|home| {
        PathBuf::from(home)
            .join(".config")
            .join("fastide")
            .join("tui-session.conf")
    })
}

fn canonicalize_dir(path: PathBuf) -> PathBuf {
    path.canonicalize().unwrap_or(path)
}

/// Resolves the initial workspace root and file tabs on TUI startup.
///
/// Explicit CLI paths take priority. When launched with no CLI paths, `cwd`
/// (the directory where `fastide-tui` is executed) is used if available;
/// otherwise the last saved session workspace is restored if it still exists
/// on disk.
pub fn resolve_startup_paths(
    cli_paths: Vec<PathBuf>,
    saved_workspace: Option<&Path>,
    cwd: Option<PathBuf>,
) -> (Option<PathBuf>, Vec<PathBuf>) {
    let mut root_dir: Option<PathBuf> = None;
    let mut initial_files: Vec<PathBuf> = Vec::new();

    for p in cli_paths {
        if p.is_dir() {
            if root_dir.is_none() {
                root_dir = Some(canonicalize_dir(p));
            }
        } else {
            let abs = if p.is_absolute() {
                p
            } else if let Some(dir) = &cwd {
                dir.join(&p)
            } else {
                p
            };
            if root_dir.is_none() {
                if let Some(parent) = abs.parent() {
                    if parent.is_dir() {
                        root_dir = Some(canonicalize_dir(parent.to_path_buf()));
                    }
                }
            }
            initial_files.push(abs);
        }
    }

    if root_dir.is_none() {
        root_dir = cwd.filter(|p| p.is_dir()).map(canonicalize_dir);
        if root_dir.is_none() && initial_files.is_empty() {
            if let Some(ws) = saved_workspace.filter(|p| p.is_dir()) {
                root_dir = Some(canonicalize_dir(ws.to_path_buf()));
            }
        }
    }

    (root_dir, initial_files)
}

/// Resolves the startup color theme from saved session state, falling back to
/// Dark+ when unset or unknown.
pub fn resolve_startup_theme(saved_theme: Option<&str>) -> Theme {
    saved_theme
        .and_then(Theme::find_by_name)
        .unwrap_or_else(Theme::dark_plus)
}

/// Expands a user-entered folder path (`~`, relative to `base_dir`, or absolute).
pub fn expand_user_path(raw: &str, base_dir: Option<&Path>) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home_path = PathBuf::from(home);
        if trimmed == "~" {
            return home_path;
        }
        if let Some(rest) = trimmed
            .strip_prefix("~/")
            .or_else(|| trimmed.strip_prefix("~\\"))
        {
            return home_path.join(rest);
        }
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        path
    } else if let Some(base) = base_dir {
        base.join(path)
    } else {
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_roundtrip_preserves_workspace_theme_and_layout() {
        let state = TuiSessionState {
            workspace: Some(PathBuf::from("/tmp/my-project")),
            color_theme: Some("Tokyo Night".to_string()),
            layout: TuiLayoutConfig {
                preset: TuiLayoutPreset::Custom,
                explorer: PanelPosition::Right,
                git: PanelPosition::Left,
                left_width: 24,
                right_width: 34,
                terminal_position: TerminalPosition::Right,
                terminal_height: 14,
                terminal_width: 48,
                show_tab_bar: false,
                show_status_bar: true,
            },
        };
        let encoded = state.encode();
        let decoded = TuiSessionState::decode(&encoded);
        assert_eq!(decoded, state);
    }

    #[test]
    fn session_decode_is_backward_compatible_without_layout_keys() {
        let legacy = "workspace=/tmp/old-project\ncolor_theme=Dracula\n";
        let decoded = TuiSessionState::decode(legacy);
        assert_eq!(decoded.workspace, Some(PathBuf::from("/tmp/old-project")));
        assert_eq!(decoded.color_theme.as_deref(), Some("Dracula"));
        assert_eq!(decoded.layout, TuiLayoutConfig::default());
    }

    #[test]
    fn session_save_and_load_roundtrip_on_disk() {
        let base =
            std::env::temp_dir().join(format!("fastide-tui-session-disk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let path = base.join("nested").join("tui-session.conf");

        let state = TuiSessionState {
            workspace: Some(PathBuf::from("/tmp/project-a")),
            color_theme: Some("Dracula".to_string()),
            layout: TuiLayoutConfig::from_preset(TuiLayoutPreset::RightHand),
        };
        state.save_to(&path);

        let loaded = TuiSessionState::load_from(&path).expect("saved session should load");
        assert_eq!(loaded, state);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn startup_prefers_cwd_over_saved_workspace_when_no_cli_paths() {
        let base =
            std::env::temp_dir().join(format!("fastide-tui-ws-restore-{}", std::process::id()));
        let saved = base.join("saved-ws");
        let cwd = base.join("cwd-ws");
        let cli_dir = base.join("cli-ws");
        std::fs::create_dir_all(&saved).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&cli_dir).unwrap();

        // With no CLI paths, cwd wins over saved workspace.
        let (root, files) =
            resolve_startup_paths(Vec::new(), Some(saved.as_path()), Some(cwd.clone()));
        assert_eq!(root, Some(canonicalize_dir(cwd.clone())));
        assert!(files.is_empty());

        // Explicit CLI dir overrides both cwd and saved workspace.
        let (root_cli, _) = resolve_startup_paths(
            vec![cli_dir.clone()],
            Some(saved.as_path()),
            Some(cwd.clone()),
        );
        assert_eq!(root_cli, Some(canonicalize_dir(cli_dir)));

        // When cwd is unavailable, fall back to saved workspace if it exists.
        let (root_fallback, _) = resolve_startup_paths(Vec::new(), Some(saved.as_path()), None);
        assert_eq!(root_fallback, Some(canonicalize_dir(saved)));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn startup_restores_every_builtin_theme_and_falls_back_on_unknown() {
        for builtin in Theme::all_builtin() {
            let restored = resolve_startup_theme(Some(&builtin.name));
            assert_eq!(restored.name, builtin.name);
        }
        let fallback = resolve_startup_theme(Some("Nonexistent Theme"));
        assert_eq!(fallback.name, Theme::dark_plus().name);
        let default_theme = resolve_startup_theme(None);
        assert_eq!(default_theme.name, Theme::dark_plus().name);
    }
}
