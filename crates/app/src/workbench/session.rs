//! Lightweight session persistence (`~/.config/fastide/session.conf`).
//! Stores open tabs, active tab, panel visibility/sizes, and editor zoom
//! without adding any external serialization dependency.

use std::path::{Path, PathBuf};

use super::layout::{LayoutConfig, LayoutPreset, PanelSlot, TerminalSlot};

#[derive(Debug, Clone, PartialEq)]
pub(super) struct SessionState {
    pub workspace: Option<PathBuf>,
    pub extra_workspaces: Vec<PathBuf>,
    pub ignored_git_repos: Vec<PathBuf>,
    pub layout: LayoutConfig,
    pub tabs: Vec<PathBuf>,
    pub active_tab: usize,
    pub left_open: bool,
    pub right_open: bool,
    pub left_width: f32,
    pub right_width: f32,
    pub terminal_height: f32,
    pub editor_font_scale: f32,
    pub color_theme: Option<String>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            workspace: None,
            extra_workspaces: Vec::new(),
            ignored_git_repos: Vec::new(),
            layout: LayoutConfig::default(),
            tabs: Vec::new(),
            active_tab: 0,
            left_open: true,
            right_open: true,
            left_width: 240.0,
            right_width: 270.0,
            terminal_height: 190.0,
            editor_font_scale: 1.0,
            color_theme: None,
        }
    }
}

impl SessionState {
    pub fn encode(&self) -> String {
        let mut out = String::new();
        if let Some(ws) = &self.workspace {
            out.push_str(&format!("workspace={}\n", ws.display()));
        }
        for extra in &self.extra_workspaces {
            out.push_str(&format!("extra_workspace={}\n", extra.display()));
        }
        for ignored in &self.ignored_git_repos {
            out.push_str(&format!("ignored_git_repo={}\n", ignored.display()));
        }
        out.push_str(&format!(
            "layout_explorer={}\n",
            self.layout.explorer.as_str()
        ));
        out.push_str(&format!("layout_git={}\n", self.layout.git.as_str()));
        out.push_str(&format!(
            "layout_terminal={}\n",
            self.layout.terminal.as_str()
        ));
        out.push_str(&format!(
            "layout_activity_bar={}\n",
            self.layout.activity_bar
        ));
        out.push_str(&format!("layout_status_bar={}\n", self.layout.status_bar));
        out.push_str(&format!("active_tab={}\n", self.active_tab));
        out.push_str(&format!("left_open={}\n", self.left_open));
        out.push_str(&format!("right_open={}\n", self.right_open));
        out.push_str(&format!("left_width={:.1}\n", self.left_width));
        out.push_str(&format!("right_width={:.1}\n", self.right_width));
        out.push_str(&format!("terminal_height={:.1}\n", self.terminal_height));
        out.push_str(&format!(
            "editor_font_scale={:.2}\n",
            self.editor_font_scale
        ));
        if let Some(theme) = &self.color_theme {
            if !theme.is_empty() {
                out.push_str(&format!("color_theme={theme}\n"));
            }
        }
        for tab in &self.tabs {
            out.push_str(&format!("tab={}\n", tab.display()));
        }
        out
    }

    pub fn decode(raw: &str) -> Self {
        let mut state = Self::default();
        for line in raw.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "workspace" if !v.is_empty() => state.workspace = Some(PathBuf::from(v)),
                "extra_workspace" if !v.is_empty() => {
                    state.extra_workspaces.push(PathBuf::from(v));
                }
                "ignored_git_repo" if !v.is_empty() => {
                    state.ignored_git_repos.push(PathBuf::from(v));
                }
                "layout_explorer" => {
                    if let Some(slot) = PanelSlot::parse(v) {
                        state.layout.explorer = slot;
                        state.layout.preset = LayoutPreset::Custom;
                    }
                }
                "layout_git" => {
                    if let Some(slot) = PanelSlot::parse(v) {
                        state.layout.git = slot;
                        state.layout.preset = LayoutPreset::Custom;
                    }
                }
                "layout_terminal" => {
                    if let Some(slot) = TerminalSlot::parse(v) {
                        state.layout.terminal = slot;
                        state.layout.preset = LayoutPreset::Custom;
                    }
                }
                "layout_activity_bar" => {
                    if let Ok(b) = v.parse() {
                        state.layout.activity_bar = b;
                    }
                }
                "layout_status_bar" => {
                    if let Ok(b) = v.parse() {
                        state.layout.status_bar = b;
                    }
                }
                "active_tab" => {
                    if let Ok(n) = v.parse() {
                        state.active_tab = n;
                    }
                }
                "left_open" => {
                    if let Ok(b) = v.parse() {
                        state.left_open = b;
                    }
                }
                "right_open" => {
                    if let Ok(b) = v.parse() {
                        state.right_open = b;
                    }
                }
                "left_width" => {
                    if let Ok(f) = v.parse::<f32>() {
                        state.left_width = f.clamp(150.0, 520.0);
                    }
                }
                "right_width" => {
                    if let Ok(f) = v.parse::<f32>() {
                        state.right_width = f.clamp(150.0, 520.0);
                    }
                }
                "terminal_height" => {
                    if let Ok(f) = v.parse::<f32>() {
                        state.terminal_height = f.clamp(112.0, 520.0);
                    }
                }
                "editor_font_scale" => {
                    if let Ok(f) = v.parse::<f32>() {
                        state.editor_font_scale = f.clamp(0.6, 2.2);
                    }
                }
                "color_theme" if !v.is_empty() => state.color_theme = Some(v.to_string()),
                "tab" if !v.is_empty() => state.tabs.push(PathBuf::from(v)),
                _ => {}
            }
        }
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

pub(super) fn workspace_session_path(config_dir: &Path, workspace: &Path) -> PathBuf {
    let canon = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in canon.to_string_lossy().as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    config_dir
        .join("sessions")
        .join(format!("{hash:016x}.conf"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_roundtrip_preserves_tabs_and_layout() {
        let orig = SessionState {
            workspace: Some(PathBuf::from("/home/dev/project")),
            extra_workspaces: vec![PathBuf::from("/home/dev/other-project")],
            ignored_git_repos: vec![PathBuf::from("/home/dev/project/vendor")],
            layout: LayoutConfig {
                preset: LayoutPreset::Custom,
                explorer: PanelSlot::Right,
                git: PanelSlot::Left,
                terminal: TerminalSlot::Bottom,
                activity_bar: true,
                status_bar: true,
            },
            tabs: vec![
                PathBuf::from("/home/dev/project/src/main.rs"),
                PathBuf::from("/home/dev/project/Cargo.toml"),
            ],
            active_tab: 1,
            left_open: false,
            right_open: true,
            left_width: 280.0,
            right_width: 310.0,
            terminal_height: 220.0,
            editor_font_scale: 1.2,
            color_theme: Some("Tokyo Night".to_string()),
        };
        let encoded = orig.encode();
        let decoded = SessionState::decode(&encoded);
        assert_eq!(decoded, orig);
    }

    #[test]
    fn session_save_and_load_roundtrip_on_disk() {
        let base =
            std::env::temp_dir().join(format!("fastide-app-session-disk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let path = base.join("nested").join("session.conf");

        let state = SessionState {
            workspace: Some(PathBuf::from("/tmp/gui-workspace")),
            color_theme: Some("Catppuccin Mocha".to_string()),
            ..SessionState::default()
        };
        state.save_to(&path);

        let loaded = SessionState::load_from(&path).expect("saved session should load");
        assert_eq!(loaded.workspace, state.workspace);
        assert_eq!(loaded.color_theme, state.color_theme);

        let a = workspace_session_path(&base, Path::new("/tmp/proj-a"));
        let b = workspace_session_path(&base, Path::new("/tmp/proj-b"));
        assert_ne!(a, b);

        let _ = std::fs::remove_dir_all(&base);
    }
}
