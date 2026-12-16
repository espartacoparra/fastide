//! Lightweight session persistence (`~/.config/fastide/session.conf`).
//! Stores open tabs, active tab, panel visibility/sizes, and editor zoom
//! without adding any external serialization dependency.

use std::path::{Path, PathBuf};

use workspace::SavedAgentState;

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
    /// Open agent workspaces, terminals, and agents (`agent_*` keys).
    pub agent_state: SavedAgentState,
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
            agent_state: SavedAgentState::default(),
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
        out.push_str(&format!(
            "layout_centered_editor={}\n",
            self.layout.centered_editor
        ));
        out.push_str(&format!(
            "layout_floating_status_pill={}\n",
            self.layout.floating_status_pill
        ));
        out.push_str(&format!(
            "layout_floating_split_dock={}\n",
            self.layout.floating_split_dock
        ));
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
        self.agent_state.encode_lines(&mut out);
        out
    }

    pub fn decode(raw: &str) -> Self {
        let mut state = Self::default();
        for line in raw.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            // Agent values use tabs as field separators and may start with an empty field,
            // so they are handed to `decode_line` untrimmed.
            let raw_v = v;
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
                "layout_centered_editor" => {
                    if let Ok(b) = v.parse() {
                        state.layout.centered_editor = b;
                    }
                }
                "layout_floating_status_pill" => {
                    if let Ok(b) = v.parse() {
                        state.layout.floating_status_pill = b;
                    }
                }
                "layout_floating_split_dock" => {
                    if let Ok(b) = v.parse() {
                        state.layout.floating_split_dock = b;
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
                other => {
                    state.agent_state.decode_line(other, raw_v);
                }
            }
        }
        state
    }

    pub fn load_from(path: &Path) -> Option<Self> {
        let raw = std::fs::read_to_string(path).ok()?;
        Some(Self::decode(&raw))
    }

    pub fn save_to(&self, path: &Path) {
        let _ = workspace::write_text_atomic(path, &self.encode());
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
                terminal: TerminalSlot::Top,
                activity_bar: true,
                status_bar: false,
                centered_editor: true,
                floating_status_pill: true,
                floating_split_dock: true,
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
            agent_state: SavedAgentState::default(),
        };
        let encoded = orig.encode();
        let decoded = SessionState::decode(&encoded);
        assert_eq!(decoded, orig);
    }

    #[test]
    fn session_roundtrip_preserves_agent_state() {
        let agent_state = workspace::SavedAgentState {
            workspaces: vec![
                workspace::SavedAgentWorkspace {
                    name: "Frontend".to_string(),
                    cwd: PathBuf::from("/home/dev/front"),
                },
                workspace::SavedAgentWorkspace {
                    name: "Backend".to_string(),
                    cwd: PathBuf::from("/home/dev/back"),
                },
            ],
            sessions: vec![
                workspace::SavedAgentSession {
                    workspace_index: 0,
                    harness: workspace::AgentHarness::Pi,
                    name: "Pi".to_string(),
                    cwd: PathBuf::from("/home/dev/front"),
                },
                workspace::SavedAgentSession {
                    workspace_index: 1,
                    harness: workspace::AgentHarness::Shell,
                    name: "Terminal".to_string(),
                    cwd: PathBuf::from("/home/dev/back/sub"),
                },
            ],
            active_workspace: Some(1),
            active_sessions: vec![(0, 0), (1, 1)],
            dismissed_roots: vec![PathBuf::from("/home/dev/closed")],
        };
        let orig = SessionState {
            // Decoding a layout marks it Custom, so start from that preset to compare equal.
            layout: LayoutConfig {
                preset: LayoutPreset::Custom,
                ..LayoutConfig::default()
            },
            agent_state,
            ..SessionState::default()
        };
        let encoded = orig.encode();
        assert!(encoded.contains("agent_session="));
        let decoded = SessionState::decode(&encoded);
        assert_eq!(decoded, orig);
    }

    #[test]
    fn agent_workspace_with_empty_name_keeps_its_row() {
        // An empty name is encoded as `agent_workspace=\t<cwd>`. The leading tab is part
        // of the format, so decoding must not trim it away and drop the workspace.
        let raw = "agent_workspace=\t/home/dev/unnamed\n";
        let decoded = SessionState::decode(raw);
        assert_eq!(decoded.agent_state.workspaces.len(), 1);
        assert_eq!(decoded.agent_state.workspaces[0].name, "workspace");
        assert_eq!(
            decoded.agent_state.workspaces[0].cwd,
            PathBuf::from("/home/dev/unnamed")
        );
    }

    #[test]
    fn old_session_without_agent_keys_decodes_with_empty_agent_state() {
        let old = "workspace=/home/dev/project\nactive_tab=0\nleft_open=true\ntab=/home/dev/project/src/main.rs\n";
        let decoded = SessionState::decode(old);
        assert!(decoded.agent_state.is_empty());
        assert_eq!(decoded.workspace, Some(PathBuf::from("/home/dev/project")));
        assert_eq!(decoded.tabs, vec![PathBuf::from("/home/dev/project/src/main.rs")]);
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
