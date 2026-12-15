//! Native agent manager core: harness registry, status classification from PTY
//! activity, and the workspace/agent selection model. Pure data, no processes.

use std::collections::HashSet;
use std::path::PathBuf;

/// A coding-agent program or shell that can run in an agent terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AgentHarness {
    Pi,
    OpenCode,
    Agy,
    Claude,
    Codex,
    Shell,
}

impl AgentHarness {
    /// Every harness, in sidebar display order.
    pub const ALL: &'static [AgentHarness] = &[
        Self::Pi,
        Self::OpenCode,
        Self::Agy,
        Self::Claude,
        Self::Codex,
        Self::Shell,
    ];

    /// Human-readable name; also the default agent name.
    pub fn label(self) -> &'static str {
        match self {
            Self::Pi => "Pi",
            Self::OpenCode => "OpenCode",
            Self::Agy => "Agy",
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Shell => "Terminal",
        }
    }

    /// Two to four letter badge for compact UI.
    pub fn short_badge(self) -> &'static str {
        match self {
            Self::Pi => "PI",
            Self::OpenCode => "OC",
            Self::Agy => "AGY",
            Self::Claude => "CL",
            Self::Codex => "CX",
            Self::Shell => "TERM",
        }
    }

    /// Executable to launch. `None` for [`AgentHarness::Shell`], which uses the
    /// user's interactive shell (`terminal::detect_shell`).
    pub fn program(self) -> Option<&'static str> {
        match self {
            Self::Pi => Some("pi"),
            Self::OpenCode => Some("opencode"),
            Self::Agy => Some("agy"),
            Self::Claude => Some("claude"),
            Self::Codex => Some("codex"),
            Self::Shell => None,
        }
    }

    /// Arguments passed to [`AgentHarness::program`]. Currently none for any harness.
    pub fn args(self) -> &'static [&'static str] {
        &[]
    }

    /// True only for the plain interactive shell harness.
    pub fn is_shell(self) -> bool {
        matches!(self, Self::Shell)
    }

    /// Stable lowercase persistence key used in session files.
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::OpenCode => "opencode",
            Self::Agy => "agy",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Shell => "terminal",
        }
    }

    /// Parses a persisted harness key (case-insensitive).
    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "pi" => Some(Self::Pi),
            "opencode" => Some(Self::OpenCode),
            "agy" => Some(Self::Agy),
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "terminal" | "shell" => Some(Self::Shell),
            _ => None,
        }
    }
}

/// Activity state of an agent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentStatus {
    /// Output arrived within the last two seconds.
    Working,
    /// Quiet, and the screen shows an approval or input prompt.
    Blocked,
    /// Quiet with no prompt, or no output yet while running.
    Idle,
    /// Process exited with status 0 (or unknown).
    Done,
    /// Process exited with a non-zero status.
    Failed,
}

impl AgentStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::Blocked => "Blocked",
            Self::Idle => "Idle",
            Self::Done => "Done",
            Self::Failed => "Failed",
        }
    }

    pub fn short_badge(self) -> &'static str {
        match self {
            Self::Working => "WRK",
            Self::Blocked => "BLK",
            Self::Idle => "IDL",
            Self::Done => "DON",
            Self::Failed => "ERR",
        }
    }

    /// True when the user must act: waiting on a prompt, or a failed process.
    pub fn needs_attention(self) -> bool {
        matches!(self, Self::Blocked | Self::Failed)
    }
}

/// Quiet period after which a running agent is no longer considered working.
const WORKING_WINDOW_MS: u64 = 2_000;
/// Number of trailing screen lines inspected for approval prompts.
const PROMPT_SCAN_LINES: usize = 4;
/// Case-insensitive fragments that mark an interactive approval or input prompt.
const PROMPT_PATTERNS: &[&str] = &[
    "(y/n)",
    "[y/n]",
    "approve",
    "allow",
    "confirm",
    "continue?",
    "proceed?",
    "press enter",
    "permission",
    "select an option",
];

/// Derives an agent's status from process liveness, PTY output recency, and the
/// bottom of its screen.
///
/// Order: dead process first, then recent output (`Working`), then prompt detection
/// over the last four lines (`Blocked`), otherwise `Idle`.
pub fn classify_agent_status(
    alive: bool,
    exit_code: Option<i32>,
    ms_since_output: u64,
    recent_lines: &[String],
) -> AgentStatus {
    if !alive {
        return if exit_code.unwrap_or(0) == 0 {
            AgentStatus::Done
        } else {
            AgentStatus::Failed
        };
    }
    if ms_since_output < WORKING_WINDOW_MS {
        return AgentStatus::Working;
    }
    let start = recent_lines.len().saturating_sub(PROMPT_SCAN_LINES);
    let prompt = recent_lines[start..].iter().any(|line| {
        let lower = line.to_lowercase();
        PROMPT_PATTERNS.iter().any(|p| lower.contains(p))
    });
    if prompt {
        AgentStatus::Blocked
    } else {
        AgentStatus::Idle
    }
}

/// A workspace groups agents that share a project directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentWorkspace {
    pub id: u64,
    pub name: String,
    pub cwd: PathBuf,
    /// Agent selected inside this workspace, if any.
    pub active_agent_id: Option<u64>,
}

/// Metadata for one agent session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSessionMeta {
    pub id: u64,
    pub workspace_id: u64,
    pub name: String,
    pub harness: AgentHarness,
    pub cwd: PathBuf,
    pub status: AgentStatus,
}

/// Number of agents per status.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AgentStatusCounts {
    pub working: usize,
    pub blocked: usize,
    pub idle: usize,
    pub done: usize,
    pub failed: usize,
    pub total: usize,
}

/// Persisted description of one agent workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedAgentWorkspace {
    pub name: String,
    pub cwd: PathBuf,
}

/// Persisted description of one terminal or agent session inside a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedAgentSession {
    pub workspace_index: usize,
    pub harness: AgentHarness,
    pub name: String,
    pub cwd: PathBuf,
}

/// Serializable snapshot of [`AgentManagerState`] for lightweight `key=value`
/// session files (`session.conf` and `tui-session.conf`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SavedAgentState {
    pub workspaces: Vec<SavedAgentWorkspace>,
    pub sessions: Vec<SavedAgentSession>,
    pub active_workspace: Option<usize>,
    /// Pairs of `(workspace_index, session_index_in_sessions)` marking the
    /// active terminal/agent inside each workspace.
    pub active_sessions: Vec<(usize, usize)>,
    pub dismissed_roots: Vec<PathBuf>,
}

fn sanitize_field(s: &str) -> String {
    s.chars()
        .map(|c| if matches!(c, '\t' | '\r' | '\n') { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

impl SavedAgentState {
    pub fn is_empty(&self) -> bool {
        self.workspaces.is_empty()
            && self.sessions.is_empty()
            && self.dismissed_roots.is_empty()
    }

    /// Appends `agent_*` key=value lines to `out`.
    pub fn encode_lines(&self, out: &mut String) {
        for ws in &self.workspaces {
            let name = sanitize_field(&ws.name);
            let cwd = sanitize_field(&ws.cwd.display().to_string());
            if !cwd.is_empty() {
                out.push_str(&format!("agent_workspace={name}\t{cwd}\n"));
            }
        }
        for s in &self.sessions {
            let name = sanitize_field(&s.name);
            let cwd = sanitize_field(&s.cwd.display().to_string());
            if !cwd.is_empty() {
                out.push_str(&format!(
                    "agent_session={}\t{}\t{}\t{}\n",
                    s.workspace_index,
                    s.harness.as_key(),
                    name,
                    cwd
                ));
            }
        }
        if let Some(active_ws) = self.active_workspace {
            out.push_str(&format!("agent_active_ws={active_ws}\n"));
        }
        for (ws_idx, sess_idx) in &self.active_sessions {
            out.push_str(&format!("agent_active_session={ws_idx}\t{sess_idx}\n"));
        }
        for root in &self.dismissed_roots {
            let cwd = sanitize_field(&root.display().to_string());
            if !cwd.is_empty() {
                out.push_str(&format!("agent_dismissed_root={cwd}\n"));
            }
        }
    }

    /// Parses one `key=value` pair if it is an `agent_*` session key.
    /// Returns `true` when the key was recognized.
    pub fn decode_line(&mut self, key: &str, value: &str) -> bool {
        match key {
            "agent_workspace" => {
                if let Some((name, cwd)) = value.split_once('\t') {
                    let cwd = cwd.trim();
                    if !cwd.is_empty() {
                        let name = name.trim();
                        let name = if name.is_empty() { "workspace" } else { name };
                        self.workspaces.push(SavedAgentWorkspace {
                            name: name.to_string(),
                            cwd: PathBuf::from(cwd),
                        });
                    }
                }
                true
            }
            "agent_session" => {
                let mut parts = value.splitn(4, '\t');
                if let (Some(ws_s), Some(harness_s), Some(name_s), Some(cwd_s)) =
                    (parts.next(), parts.next(), parts.next(), parts.next())
                {
                    if let (Ok(workspace_index), Some(harness)) =
                        (ws_s.trim().parse::<usize>(), AgentHarness::from_key(harness_s))
                    {
                        let cwd = cwd_s.trim();
                        if !cwd.is_empty() {
                            let name = name_s.trim();
                            let name = if name.is_empty() {
                                harness.label()
                            } else {
                                name
                            };
                            self.sessions.push(SavedAgentSession {
                                workspace_index,
                                harness,
                                name: name.to_string(),
                                cwd: PathBuf::from(cwd),
                            });
                        }
                    }
                }
                true
            }
            "agent_active_ws" => {
                if let Ok(idx) = value.trim().parse::<usize>() {
                    self.active_workspace = Some(idx);
                }
                true
            }
            "agent_active_session" => {
                if let Some((ws_s, sess_s)) = value.split_once('\t') {
                    if let (Ok(ws_idx), Ok(sess_idx)) =
                        (ws_s.trim().parse::<usize>(), sess_s.trim().parse::<usize>())
                    {
                        self.active_sessions.push((ws_idx, sess_idx));
                    }
                }
                true
            }
            "agent_dismissed_root" => {
                let cwd = value.trim();
                if !cwd.is_empty() {
                    self.dismissed_roots.push(PathBuf::from(cwd));
                }
                true
            }
            _ => false,
        }
    }
}

/// Owns all workspaces and agents plus the current selection.
///
/// Ids start at 1; `0` is never a valid id. Creation order is preserved in
/// [`AgentManagerState::agents`].
#[derive(Debug, Default, Clone)]
pub struct AgentManagerState {
    workspaces: Vec<AgentWorkspace>,
    agents: Vec<AgentSessionMeta>,
    active_workspace_id: Option<u64>,
    dismissed_roots: HashSet<PathBuf>,
    last_id: u64,
}

impl AgentManagerState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn workspaces(&self) -> &[AgentWorkspace] {
        &self.workspaces
    }

    pub fn agents(&self) -> &[AgentSessionMeta] {
        &self.agents
    }

    pub fn active_workspace_id(&self) -> Option<u64> {
        self.active_workspace_id
    }

    pub fn active_workspace(&self) -> Option<&AgentWorkspace> {
        self.active_workspace_id.and_then(|id| self.workspace(id))
    }

    pub fn active_agent(&self) -> Option<&AgentSessionMeta> {
        self.active_agent_id().and_then(|id| self.agent(id))
    }

    pub fn active_agent_id(&self) -> Option<u64> {
        self.active_workspace().and_then(|ws| ws.active_agent_id)
    }

    /// Returns the workspace whose cwd equals `cwd`, creating it named `name` if
    /// missing. The result becomes the active workspace.
    pub fn ensure_workspace(&mut self, name: impl Into<String>, cwd: PathBuf) -> u64 {
        let id = match self.workspaces.iter().find(|ws| ws.cwd == cwd) {
            Some(ws) => ws.id,
            None => return self.create_workspace(name, cwd),
        };
        self.active_workspace_id = Some(id);
        id
    }

    /// Adds a workspace and makes it active.
    pub fn create_workspace(&mut self, name: impl Into<String>, cwd: PathBuf) -> u64 {
        self.dismissed_roots.remove(&cwd);
        let id = self.next_id();
        self.workspaces.push(AgentWorkspace {
            id,
            name: name.into(),
            cwd,
            active_agent_id: None,
        });
        self.active_workspace_id = Some(id);
        id
    }

    /// Creates agent workspaces for every editor root folder that does not already
    /// exist and was not explicitly closed by the user. Preserves the currently
    /// active workspace if one is already selected, otherwise selects the first
    /// newly created workspace. Returns the newly created workspace ids.
    pub fn sync_editor_roots(&mut self, roots: &[(String, PathBuf)]) -> Vec<u64> {
        let mut created = Vec::new();
        for (name, cwd) in roots {
            if self.dismissed_roots.contains(cwd)
                || self.workspaces.iter().any(|ws| ws.cwd == *cwd)
            {
                continue;
            }
            let id = self.next_id();
            self.workspaces.push(AgentWorkspace {
                id,
                name: name.clone(),
                cwd: cwd.clone(),
                active_agent_id: None,
            });
            if self.active_workspace_id.is_none() {
                self.active_workspace_id = Some(id);
            }
            created.push(id);
        }
        created
    }

    /// Renames a workspace. Blank names and unknown ids return `false`.
    pub fn rename_workspace(&mut self, id: u64, name: impl Into<String>) -> bool {
        let name = name.into();
        if name.trim().is_empty() {
            return false;
        }
        match self.workspaces.iter_mut().find(|ws| ws.id == id) {
            Some(ws) => {
                ws.name = name;
                true
            }
            None => false,
        }
    }

    /// Removes a workspace and all its agents. If it was active, the first remaining
    /// workspace becomes active (or none). Returns the removed agent ids.
    pub fn remove_workspace(&mut self, id: u64) -> Vec<u64> {
        let Some(pos) = self.workspaces.iter().position(|ws| ws.id == id) else {
            return Vec::new();
        };
        let removed_ws = self.workspaces.remove(pos);
        self.dismissed_roots.insert(removed_ws.cwd);
        let mut removed = Vec::new();
        self.agents.retain(|agent| {
            if agent.workspace_id == id {
                removed.push(agent.id);
                false
            } else {
                true
            }
        });
        if self.active_workspace_id == Some(id) {
            self.active_workspace_id = self.workspaces.first().map(|ws| ws.id);
        }
        removed
    }

    /// Makes an existing workspace active. Returns `false` for unknown ids.
    pub fn select_workspace(&mut self, id: u64) -> bool {
        if self.workspace(id).is_some() {
            self.active_workspace_id = Some(id);
            true
        } else {
            false
        }
    }

    /// Cycles the active workspace forward or backward with wrap-around.
    pub fn cycle_workspace(&mut self, delta: isize) -> Option<u64> {
        let len = self.workspaces.len();
        if len == 0 {
            return None;
        }
        let cur = self
            .active_workspace_id
            .and_then(|id| self.workspaces.iter().position(|ws| ws.id == id))
            .unwrap_or(0) as isize;
        let next_idx = (cur + delta).rem_euclid(len as isize) as usize;
        let next_id = self.workspaces[next_idx].id;
        self.active_workspace_id = Some(next_id);
        Some(next_id)
    }

    /// Adds an agent to a workspace, names it (`Pi`, then `Pi #2`, ...), and selects
    /// it together with its workspace. The agent starts `Idle`.
    ///
    /// Returns `0` and adds nothing when `workspace_id` is unknown.
    pub fn add_agent(&mut self, workspace_id: u64, harness: AgentHarness, cwd: PathBuf) -> u64 {
        if self.workspace(workspace_id).is_none() {
            return 0;
        }
        let name = self.unused_agent_name(workspace_id, harness.label());
        let id = self.next_id();
        self.agents.push(AgentSessionMeta {
            id,
            workspace_id,
            name,
            harness,
            cwd,
            status: AgentStatus::Idle,
        });
        if let Some(ws) = self.workspace_mut(workspace_id) {
            ws.active_agent_id = Some(id);
        }
        self.active_workspace_id = Some(workspace_id);
        id
    }

    /// Renames an agent or terminal. Blank names and unknown ids return `false`.
    pub fn rename_agent(&mut self, agent_id: u64, name: impl Into<String>) -> bool {
        let name = name.into();
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        match self.agents.iter_mut().find(|a| a.id == agent_id) {
            Some(agent) => {
                agent.name = trimmed.to_string();
                true
            }
            None => false,
        }
    }

    /// Removes an agent. If it was its workspace's active agent, the agent now at the
    /// same position (or the last one) becomes active.
    pub fn remove_agent(&mut self, agent_id: u64) -> bool {
        let Some(pos) = self.agents.iter().position(|a| a.id == agent_id) else {
            return false;
        };
        let workspace_id = self.agents[pos].workspace_id;
        let index_in_workspace = self.agents[..pos]
            .iter()
            .filter(|a| a.workspace_id == workspace_id)
            .count();
        self.agents.remove(pos);

        let siblings: Vec<u64> = self
            .agents
            .iter()
            .filter(|a| a.workspace_id == workspace_id)
            .map(|a| a.id)
            .collect();
        let replacement = siblings
            .get(index_in_workspace)
            .or(siblings.last())
            .copied();
        if let Some(ws) = self.workspace_mut(workspace_id) {
            if ws.active_agent_id == Some(agent_id) {
                ws.active_agent_id = replacement;
            }
        }
        true
    }

    /// Selects an agent and switches to its workspace. Returns `false` for unknown ids.
    pub fn select_agent(&mut self, agent_id: u64) -> bool {
        let Some(workspace_id) = self.agent(agent_id).map(|a| a.workspace_id) else {
            return false;
        };
        if let Some(ws) = self.workspace_mut(workspace_id) {
            ws.active_agent_id = Some(agent_id);
        }
        self.active_workspace_id = Some(workspace_id);
        true
    }

    /// Sets an agent's status. Unknown ids are ignored.
    pub fn update_status(&mut self, agent_id: u64, status: AgentStatus) {
        if let Some(agent) = self.agents.iter_mut().find(|a| a.id == agent_id) {
            agent.status = status;
        }
    }

    /// Next `Blocked` agent after the active one in creation order, wrapping around.
    /// The active agent itself is considered last, so it is returned only when it is
    /// the sole blocked agent.
    pub fn next_blocked_agent(&self) -> Option<u64> {
        let len = self.agents.len();
        if len == 0 {
            return None;
        }
        let start = self
            .active_agent_id()
            .and_then(|id| self.agents.iter().position(|a| a.id == id))
            .map_or(0, |pos| pos + 1);
        (0..len)
            .map(|offset| &self.agents[(start + offset) % len])
            .find(|a| a.status == AgentStatus::Blocked)
            .map(|a| a.id)
    }

    /// Agents belonging to `workspace_id`, in creation order.
    pub fn workspace_agents(&self, workspace_id: u64) -> Vec<&AgentSessionMeta> {
        self.agents
            .iter()
            .filter(|a| a.workspace_id == workspace_id)
            .collect()
    }

    /// Exports the current workspaces, open terminals/agents, active selection,
    /// and dismissed editor roots for session persistence.
    pub fn to_saved(&self) -> SavedAgentState {
        let workspaces: Vec<SavedAgentWorkspace> = self
            .workspaces
            .iter()
            .map(|ws| SavedAgentWorkspace {
                name: ws.name.clone(),
                cwd: ws.cwd.clone(),
            })
            .collect();
        let active_workspace = self
            .active_workspace_id
            .and_then(|id| self.workspaces.iter().position(|ws| ws.id == id));

        let mut sessions = Vec::with_capacity(self.agents.len());
        let mut agent_id_to_sess_idx = std::collections::HashMap::new();
        for agent in &self.agents {
            if let Some(ws_idx) = self
                .workspaces
                .iter()
                .position(|ws| ws.id == agent.workspace_id)
            {
                let sess_idx = sessions.len();
                agent_id_to_sess_idx.insert(agent.id, (ws_idx, sess_idx));
                sessions.push(SavedAgentSession {
                    workspace_index: ws_idx,
                    harness: agent.harness,
                    name: agent.name.clone(),
                    cwd: agent.cwd.clone(),
                });
            }
        }

        let mut active_sessions = Vec::new();
        for (ws_idx, ws) in self.workspaces.iter().enumerate() {
            if let Some(active_id) = ws.active_agent_id {
                if let Some(&(mapped_ws, sess_idx)) = agent_id_to_sess_idx.get(&active_id) {
                    if mapped_ws == ws_idx {
                        active_sessions.push((ws_idx, sess_idx));
                    }
                }
            }
        }

        let mut dismissed_roots: Vec<PathBuf> = self.dismissed_roots.iter().cloned().collect();
        dismissed_roots.sort();

        SavedAgentState {
            workspaces,
            sessions,
            active_workspace,
            active_sessions,
            dismissed_roots,
        }
    }

    /// Restores workspaces, open terminals/agents, and dismissed roots from a
    /// saved session snapshot. Workspaces whose `cwd` no longer exists on disk
    /// are skipped cleanly.
    pub fn from_saved(saved: &SavedAgentState) -> Self {
        Self::from_saved_with_check(saved, |p| p.is_dir())
    }

    fn from_saved_with_check(
        saved: &SavedAgentState,
        dir_exists: impl Fn(&std::path::Path) -> bool,
    ) -> Self {
        let mut state = Self::new();
        let mut ws_idx_to_id: Vec<Option<u64>> = Vec::with_capacity(saved.workspaces.len());
        for ws in &saved.workspaces {
            if dir_exists(&ws.cwd) {
                let id = state.next_id();
                state.workspaces.push(AgentWorkspace {
                    id,
                    name: ws.name.clone(),
                    cwd: ws.cwd.clone(),
                    active_agent_id: None,
                });
                ws_idx_to_id.push(Some(id));
            } else {
                ws_idx_to_id.push(None);
            }
        }

        let mut sess_idx_to_agent_id: Vec<Option<u64>> = Vec::with_capacity(saved.sessions.len());
        for s in &saved.sessions {
            let Some(Some(ws_id)) = ws_idx_to_id.get(s.workspace_index) else {
                sess_idx_to_agent_id.push(None);
                continue;
            };
            let cwd = if dir_exists(&s.cwd) {
                s.cwd.clone()
            } else if let Some(ws) = state.workspace(*ws_id) {
                ws.cwd.clone()
            } else {
                sess_idx_to_agent_id.push(None);
                continue;
            };
            let id = state.next_id();
            state.agents.push(AgentSessionMeta {
                id,
                workspace_id: *ws_id,
                name: s.name.clone(),
                harness: s.harness,
                cwd,
                status: AgentStatus::Idle,
            });
            if let Some(ws) = state.workspace_mut(*ws_id) {
                if ws.active_agent_id.is_none() {
                    ws.active_agent_id = Some(id);
                }
            }
            sess_idx_to_agent_id.push(Some(id));
        }

        for &(ws_idx, sess_idx) in &saved.active_sessions {
            if let (Some(Some(ws_id)), Some(Some(agent_id))) =
                (ws_idx_to_id.get(ws_idx), sess_idx_to_agent_id.get(sess_idx))
            {
                if let Some(ws) = state.workspace_mut(*ws_id) {
                    ws.active_agent_id = Some(*agent_id);
                }
            }
        }

        state.active_workspace_id = saved
            .active_workspace
            .and_then(|idx| ws_idx_to_id.get(idx).copied().flatten())
            .or_else(|| state.workspaces.first().map(|ws| ws.id));

        for root in &saved.dismissed_roots {
            state.dismissed_roots.insert(root.clone());
        }

        state
    }

    /// Counts agents per status across all workspaces.
    pub fn counts(&self) -> AgentStatusCounts {
        let mut counts = AgentStatusCounts {
            total: self.agents.len(),
            ..AgentStatusCounts::default()
        };
        for agent in &self.agents {
            match agent.status {
                AgentStatus::Working => counts.working += 1,
                AgentStatus::Blocked => counts.blocked += 1,
                AgentStatus::Idle => counts.idle += 1,
                AgentStatus::Done => counts.done += 1,
                AgentStatus::Failed => counts.failed += 1,
            }
        }
        counts
    }

    fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    fn workspace(&self, id: u64) -> Option<&AgentWorkspace> {
        self.workspaces.iter().find(|ws| ws.id == id)
    }

    fn workspace_mut(&mut self, id: u64) -> Option<&mut AgentWorkspace> {
        self.workspaces.iter_mut().find(|ws| ws.id == id)
    }

    fn agent(&self, id: u64) -> Option<&AgentSessionMeta> {
        self.agents.iter().find(|a| a.id == id)
    }

    /// `base` if no agent in the workspace uses it, otherwise `base #n` for the
    /// smallest free `n >= 2`.
    fn unused_agent_name(&self, workspace_id: u64, base: &str) -> String {
        let taken = |name: &str| {
            self.agents
                .iter()
                .any(|a| a.workspace_id == workspace_id && a.name == name)
        };
        if !taken(base) {
            return base.to_string();
        }
        (2..)
            .map(|n| format!("{base} #{n}"))
            .find(|candidate| !taken(candidate))
            .unwrap_or_else(|| base.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn cwd(path: &str) -> PathBuf {
        PathBuf::from(path)
    }

    #[test]
    fn harness_registry_is_complete_and_labelled() {
        assert_eq!(AgentHarness::ALL.len(), 6);
        assert_eq!(AgentHarness::Pi.label(), "Pi");
        assert_eq!(AgentHarness::OpenCode.label(), "OpenCode");
        assert_eq!(AgentHarness::Agy.label(), "Agy");
        assert_eq!(AgentHarness::Claude.label(), "Claude");
        assert_eq!(AgentHarness::Codex.label(), "Codex");
        assert_eq!(AgentHarness::Shell.label(), "Terminal");
        assert_eq!(AgentHarness::Pi.short_badge(), "PI");
        assert_eq!(AgentHarness::OpenCode.short_badge(), "OC");
        assert_eq!(AgentHarness::Shell.short_badge(), "TERM");
        assert_eq!(AgentHarness::Pi.program(), Some("pi"));
        assert_eq!(AgentHarness::OpenCode.program(), Some("opencode"));
        assert_eq!(AgentHarness::Claude.program(), Some("claude"));
        assert_eq!(AgentHarness::Codex.program(), Some("codex"));
        assert_eq!(AgentHarness::Agy.program(), Some("agy"));
        assert_eq!(AgentHarness::Shell.program(), None);
        for harness in AgentHarness::ALL {
            assert!(harness.args().is_empty());
            assert_eq!(harness.is_shell(), *harness == AgentHarness::Shell);
        }
    }

    #[test]
    fn cycle_workspace_wraps_forward_and_backward() {
        let mut mgr = AgentManagerState::new();
        assert_eq!(mgr.cycle_workspace(1), None);
        let a = mgr.create_workspace("a", cwd("/a"));
        let b = mgr.create_workspace("b", cwd("/b"));
        let c = mgr.create_workspace("c", cwd("/c"));
        mgr.select_workspace(a);
        assert_eq!(mgr.cycle_workspace(1), Some(b));
        assert_eq!(mgr.cycle_workspace(1), Some(c));
        assert_eq!(mgr.cycle_workspace(1), Some(a));
        assert_eq!(mgr.cycle_workspace(-1), Some(c));
    }

    #[test]
    fn sync_editor_roots_creates_all_and_respects_user_close() {
        let mut mgr = AgentManagerState::new();
        let roots = vec![
            ("alpha".to_string(), cwd("/alpha")),
            ("beta".to_string(), cwd("/beta")),
        ];
        let created = mgr.sync_editor_roots(&roots);
        assert_eq!(created.len(), 2);
        assert_eq!(mgr.workspaces().len(), 2);
        assert_eq!(mgr.active_workspace_id(), Some(created[0]));

        // User closes "beta" — re-syncing editor roots must not resurrect it.
        mgr.remove_workspace(created[1]);
        assert_eq!(mgr.workspaces().len(), 1);
        assert!(mgr.sync_editor_roots(&roots).is_empty());
        assert_eq!(mgr.workspaces().len(), 1);

        // Explicitly re-creating "beta" works and clears the dismissed state.
        let recreated = mgr.create_workspace("beta", cwd("/beta"));
        assert_eq!(mgr.workspaces().len(), 2);
        assert_eq!(mgr.active_workspace_id(), Some(recreated));
    }

    #[test]
    fn rename_agent_trims_and_rejects_blank_names() {
        let mut mgr = AgentManagerState::new();
        let ws = mgr.create_workspace("w", cwd("/w"));
        let id = mgr.add_agent(ws, AgentHarness::Pi, cwd("/w"));
        assert!(mgr.rename_agent(id, "  Backend fixer  "));
        let name = mgr
            .agents()
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.name.clone());
        assert_eq!(name.as_deref(), Some("Backend fixer"));

        assert!(!mgr.rename_agent(id, "   "));
        assert!(!mgr.rename_agent(9_999, "nope"));
        let unchanged = mgr
            .agents()
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.name.clone());
        assert_eq!(unchanged.as_deref(), Some("Backend fixer"));
    }

    #[test]
    fn saved_agent_state_roundtrips_encoding_and_skips_missing_dirs() {
        let mut mgr = AgentManagerState::new();
        let ws_a = mgr.create_workspace("Frontend", cwd("/proj/front"));
        let ws_b = mgr.create_workspace("Backend", cwd("/proj/back"));
        let ws_c = mgr.create_workspace("Closed", cwd("/proj/closed"));
        let _a1 = mgr.add_agent(ws_a, AgentHarness::Shell, cwd("/proj/front"));
        let a2 = mgr.add_agent(ws_a, AgentHarness::Pi, cwd("/proj/front"));
        let _b1 = mgr.add_agent(ws_b, AgentHarness::OpenCode, cwd("/proj/back"));
        mgr.remove_workspace(ws_c);
        mgr.select_agent(a2);

        let saved = mgr.to_saved();
        let mut encoded = String::new();
        saved.encode_lines(&mut encoded);

        let mut decoded = SavedAgentState::default();
        for line in encoded.lines() {
            let (k, v) = line.split_once('=').unwrap();
            assert!(decoded.decode_line(k, v));
        }
        assert_eq!(decoded, saved);

        // Restoring when /proj/back is gone skips Backend cleanly and preserves Frontend + dismissed_roots.
        let restored = AgentManagerState::from_saved_with_check(&decoded, |p| {
            p == std::path::Path::new("/proj/front")
        });
        assert_eq!(restored.workspaces().len(), 1);
        assert_eq!(restored.workspaces()[0].name, "Frontend");
        assert_eq!(restored.agents().len(), 2);
        assert_eq!(restored.agents()[0].harness, AgentHarness::Shell);
        assert_eq!(restored.agents()[1].harness, AgentHarness::Pi);
        assert_eq!(restored.active_agent().map(|a| a.name.as_str()), Some("Pi"));
        assert!(restored
            .to_saved()
            .dismissed_roots
            .contains(&cwd("/proj/closed")));
    }

    #[test]
    fn status_labels_and_attention() {
        assert_eq!(AgentStatus::Working.label(), "Working");
        assert_eq!(AgentStatus::Blocked.label(), "Blocked");
        assert_eq!(AgentStatus::Idle.label(), "Idle");
        assert_eq!(AgentStatus::Done.label(), "Done");
        assert_eq!(AgentStatus::Failed.label(), "Failed");
        assert!(AgentStatus::Blocked.needs_attention());
        assert!(AgentStatus::Failed.needs_attention());
        assert!(!AgentStatus::Working.needs_attention());
        assert!(!AgentStatus::Idle.needs_attention());
        assert!(!AgentStatus::Done.needs_attention());
        assert_ne!(
            AgentStatus::Working.short_badge(),
            AgentStatus::Idle.short_badge()
        );
    }

    #[test]
    fn dead_session_is_done_on_zero_or_unknown_exit() {
        assert_eq!(
            classify_agent_status(false, Some(0), 0, &[]),
            AgentStatus::Done
        );
        assert_eq!(
            classify_agent_status(false, None, 0, &[]),
            AgentStatus::Done
        );
    }

    #[test]
    fn dead_session_with_nonzero_exit_is_failed_even_with_prompt_text() {
        assert_eq!(
            classify_agent_status(false, Some(1), 0, &[]),
            AgentStatus::Failed
        );
        assert_eq!(
            classify_agent_status(false, Some(-1), 10, &lines(&["Allow? (y/n)"])),
            AgentStatus::Failed
        );
        assert_eq!(
            classify_agent_status(false, Some(0), 10, &lines(&["Allow? (y/n)"])),
            AgentStatus::Done
        );
    }

    #[test]
    fn recent_output_is_working_before_prompt_check() {
        assert_eq!(
            classify_agent_status(true, None, 0, &[]),
            AgentStatus::Working
        );
        assert_eq!(
            classify_agent_status(true, None, 1_999, &lines(&["Proceed? (y/n)"])),
            AgentStatus::Working
        );
    }

    #[test]
    fn two_second_boundary_leaves_working() {
        assert_eq!(
            classify_agent_status(true, None, 2_000, &[]),
            AgentStatus::Idle
        );
    }

    #[test]
    fn no_output_yet_is_idle_not_working() {
        assert_eq!(
            classify_agent_status(true, None, u64::MAX, &[]),
            AgentStatus::Idle
        );
    }

    #[test]
    fn every_prompt_pattern_is_blocked_case_insensitively() {
        let prompts = [
            "Overwrite file? (y/n)",
            "Run tool? [y/n]",
            "Overwrite file? [Y/N]",
            "Do you APPROVE this change",
            "Allow network access",
            "Confirm deletion",
            "Continue?",
            "Proceed?",
            "Press Enter to continue",
            "Permission required",
            "Select an option:",
        ];
        for prompt in prompts {
            assert_eq!(
                classify_agent_status(true, None, 5_000, &lines(&["ok", prompt])),
                AgentStatus::Blocked,
                "prompt {prompt:?} should block"
            );
        }
    }

    #[test]
    fn only_the_last_four_lines_are_checked_for_prompts() {
        assert_eq!(
            classify_agent_status(true, None, 5_000, &lines(&["Allow?", "b", "c", "d"])),
            AgentStatus::Blocked
        );
        assert_eq!(
            classify_agent_status(true, None, 5_000, &lines(&["Allow?", "b", "c", "d", "e"])),
            AgentStatus::Idle
        );
    }

    #[test]
    fn ordinary_quiet_output_is_idle() {
        assert_eq!(
            classify_agent_status(true, None, 9_000, &lines(&["$ ls", "README.md"])),
            AgentStatus::Idle
        );
    }

    #[test]
    fn workspace_create_select_and_ids_are_unique() {
        let mut state = AgentManagerState::new();
        assert!(state.workspaces().is_empty());
        assert_eq!(state.active_workspace_id(), None);

        let first = state.create_workspace("one", cwd("/w/one"));
        let second = state.create_workspace("two", cwd("/w/two"));
        assert!(first > 0 && second > 0 && first != second);
        assert_eq!(state.active_workspace_id(), Some(second));
        assert_eq!(state.active_workspace().unwrap().name, "two");

        assert!(state.select_workspace(first));
        assert_eq!(state.active_workspace_id(), Some(first));
        assert!(!state.select_workspace(9_999));
        assert_eq!(state.active_workspace_id(), Some(first));
    }

    #[test]
    fn ensure_workspace_reuses_existing_cwd() {
        let mut state = AgentManagerState::new();
        let id = state.ensure_workspace("alpha", cwd("/w/a"));
        let again = state.ensure_workspace("renamed", cwd("/w/a"));
        assert_eq!(id, again);
        assert_eq!(state.workspaces().len(), 1);
        assert_eq!(state.workspaces()[0].name, "alpha");

        let other = state.ensure_workspace("beta", cwd("/w/b"));
        assert_ne!(other, id);
        assert_eq!(state.workspaces().len(), 2);
        assert_eq!(state.active_workspace_id(), Some(other));
    }

    #[test]
    fn rename_workspace_rejects_unknown_and_blank_names() {
        let mut state = AgentManagerState::new();
        let id = state.create_workspace("old", cwd("/w"));
        assert!(state.rename_workspace(id, "new"));
        assert_eq!(state.workspaces()[0].name, "new");
        assert!(!state.rename_workspace(id, "   "));
        assert_eq!(state.workspaces()[0].name, "new");
        assert!(!state.rename_workspace(9_999, "x"));
    }

    #[test]
    fn remove_workspace_drops_its_agents_and_reselects() {
        let mut state = AgentManagerState::new();
        let ws1 = state.create_workspace("one", cwd("/w/one"));
        let ws2 = state.create_workspace("two", cwd("/w/two"));
        let a1 = state.add_agent(ws1, AgentHarness::Pi, cwd("/w/one"));
        let a2 = state.add_agent(ws2, AgentHarness::Shell, cwd("/w/two"));
        let a3 = state.add_agent(ws2, AgentHarness::Pi, cwd("/w/two"));
        assert_eq!(state.active_workspace_id(), Some(ws2));

        let mut removed = state.remove_workspace(ws2);
        removed.sort_unstable();
        assert_eq!(removed, vec![a2, a3]);
        assert_eq!(state.workspaces().len(), 1);
        let remaining: Vec<u64> = state.agents().iter().map(|a| a.id).collect();
        assert_eq!(remaining, vec![a1]);
        assert_eq!(state.active_workspace_id(), Some(ws1));
        assert_eq!(state.active_agent_id(), Some(a1));

        assert!(state.remove_workspace(9_999).is_empty());

        let last = state.remove_workspace(ws1);
        assert_eq!(last, vec![a1]);
        assert!(state.agents().is_empty());
        assert_eq!(state.active_workspace_id(), None);
        assert_eq!(state.active_agent_id(), None);
    }

    #[test]
    fn add_agent_selects_new_agent_and_its_workspace() {
        let mut state = AgentManagerState::new();
        let ws1 = state.create_workspace("one", cwd("/w/one"));
        let ws2 = state.create_workspace("two", cwd("/w/two"));
        let agent = state.add_agent(ws1, AgentHarness::Codex, cwd("/w/one/sub"));
        assert!(agent > 0);
        assert_eq!(state.active_workspace_id(), Some(ws1));
        assert_eq!(state.active_agent_id(), Some(agent));
        let meta = state.active_agent().unwrap();
        assert_eq!(meta.id, agent);
        assert_eq!(meta.workspace_id, ws1);
        assert_eq!(meta.name, "Codex");
        assert_eq!(meta.harness, AgentHarness::Codex);
        assert_eq!(meta.cwd, cwd("/w/one/sub"));
        assert_eq!(meta.status, AgentStatus::Idle);
        assert_ne!(ws1, ws2);
    }

    #[test]
    fn add_agent_to_unknown_workspace_adds_nothing() {
        let mut state = AgentManagerState::new();
        let ws = state.create_workspace("one", cwd("/w"));
        assert_eq!(state.add_agent(9_999, AgentHarness::Pi, cwd("/w")), 0);
        assert!(state.agents().is_empty());
        assert_eq!(state.active_workspace_id(), Some(ws));
    }

    #[test]
    fn duplicate_harness_names_are_auto_numbered_per_workspace() {
        let mut state = AgentManagerState::new();
        let ws = state.create_workspace("one", cwd("/w"));
        let other = state.create_workspace("two", cwd("/x"));
        let p1 = state.add_agent(ws, AgentHarness::Pi, cwd("/w"));
        let p2 = state.add_agent(ws, AgentHarness::Pi, cwd("/w"));
        let p3 = state.add_agent(ws, AgentHarness::Pi, cwd("/w"));
        let shell = state.add_agent(ws, AgentHarness::Shell, cwd("/w"));
        let pi_elsewhere = state.add_agent(other, AgentHarness::Pi, cwd("/x"));

        let name = |id: u64| {
            state
                .agents()
                .iter()
                .find(|a| a.id == id)
                .unwrap()
                .name
                .clone()
        };
        assert_eq!(name(p1), "Pi");
        assert_eq!(name(p2), "Pi #2");
        assert_eq!(name(p3), "Pi #3");
        assert_eq!(name(shell), "Terminal");
        assert_eq!(name(pi_elsewhere), "Pi");

        assert!(state.remove_agent(p1));
        let reused = state.add_agent(ws, AgentHarness::Pi, cwd("/w"));
        let reused_name = state
            .agents()
            .iter()
            .find(|a| a.id == reused)
            .unwrap()
            .name
            .clone();
        assert_eq!(reused_name, "Pi");
    }

    #[test]
    fn remove_active_agent_moves_selection_within_its_workspace() {
        let mut state = AgentManagerState::new();
        let ws = state.create_workspace("one", cwd("/w"));
        let a1 = state.add_agent(ws, AgentHarness::Pi, cwd("/w"));
        let a2 = state.add_agent(ws, AgentHarness::Shell, cwd("/w"));
        let a3 = state.add_agent(ws, AgentHarness::Claude, cwd("/w"));
        assert_eq!(state.active_agent_id(), Some(a3));

        assert!(state.remove_agent(a3));
        assert_eq!(state.active_agent_id(), Some(a2));
        assert!(state.remove_agent(a1));
        assert_eq!(state.active_agent_id(), Some(a2));
        assert!(state.remove_agent(a2));
        assert_eq!(state.active_agent_id(), None);
        assert_eq!(state.active_workspace_id(), Some(ws));
        assert!(!state.remove_agent(a2));
    }

    #[test]
    fn select_agent_switches_active_workspace() {
        let mut state = AgentManagerState::new();
        let ws1 = state.create_workspace("one", cwd("/w/one"));
        let a1 = state.add_agent(ws1, AgentHarness::Pi, cwd("/w/one"));
        let ws2 = state.create_workspace("two", cwd("/w/two"));
        let _b1 = state.add_agent(ws2, AgentHarness::Agy, cwd("/w/two"));
        assert_eq!(state.active_workspace_id(), Some(ws2));

        assert!(state.select_agent(a1));
        assert_eq!(state.active_workspace_id(), Some(ws1));
        assert_eq!(state.active_agent_id(), Some(a1));
        assert!(!state.select_agent(9_999));
        assert_eq!(state.active_agent_id(), Some(a1));
    }

    #[test]
    fn update_status_and_counts_tally_every_status() {
        let mut state = AgentManagerState::new();
        let ws = state.create_workspace("one", cwd("/w"));
        let ids: Vec<u64> = (0..5)
            .map(|_| state.add_agent(ws, AgentHarness::Shell, cwd("/w")))
            .collect();
        assert_eq!(
            state.counts(),
            AgentStatusCounts {
                idle: 5,
                total: 5,
                ..AgentStatusCounts::default()
            }
        );

        state.update_status(ids[0], AgentStatus::Working);
        state.update_status(ids[1], AgentStatus::Blocked);
        state.update_status(ids[2], AgentStatus::Done);
        state.update_status(ids[3], AgentStatus::Failed);
        state.update_status(9_999, AgentStatus::Working);
        assert_eq!(
            state.counts(),
            AgentStatusCounts {
                working: 1,
                blocked: 1,
                idle: 1,
                done: 1,
                failed: 1,
                total: 5,
            }
        );
    }

    #[test]
    fn next_blocked_agent_cycles_and_wraps() {
        let mut state = AgentManagerState::new();
        let ws = state.create_workspace("one", cwd("/w"));
        let a1 = state.add_agent(ws, AgentHarness::Pi, cwd("/w"));
        let a2 = state.add_agent(ws, AgentHarness::Pi, cwd("/w"));
        let a3 = state.add_agent(ws, AgentHarness::Pi, cwd("/w"));
        let a4 = state.add_agent(ws, AgentHarness::Pi, cwd("/w"));
        state.update_status(a1, AgentStatus::Blocked);
        state.update_status(a3, AgentStatus::Blocked);
        state.update_status(a4, AgentStatus::Blocked);

        state.select_agent(a1);
        assert_eq!(state.next_blocked_agent(), Some(a3));
        state.select_agent(a3);
        assert_eq!(state.next_blocked_agent(), Some(a4));
        state.select_agent(a4);
        assert_eq!(state.next_blocked_agent(), Some(a1));

        state.update_status(a1, AgentStatus::Idle);
        state.update_status(a3, AgentStatus::Idle);
        state.update_status(a4, AgentStatus::Idle);
        state.select_agent(a2);
        assert_eq!(state.next_blocked_agent(), None);

        state.update_status(a4, AgentStatus::Blocked);
        assert_eq!(state.next_blocked_agent(), Some(a4));
    }

    #[test]
    fn next_blocked_agent_crosses_workspaces_and_handles_self_only() {
        let mut state = AgentManagerState::new();
        let ws1 = state.create_workspace("one", cwd("/w/one"));
        let a1 = state.add_agent(ws1, AgentHarness::Pi, cwd("/w/one"));
        let ws2 = state.create_workspace("two", cwd("/w/two"));
        let b1 = state.add_agent(ws2, AgentHarness::Pi, cwd("/w/two"));
        state.update_status(b1, AgentStatus::Blocked);

        state.select_agent(a1);
        assert_eq!(state.next_blocked_agent(), Some(b1));

        state.update_status(b1, AgentStatus::Idle);
        state.update_status(a1, AgentStatus::Blocked);
        assert_eq!(state.next_blocked_agent(), Some(a1));

        let empty = AgentManagerState::new();
        assert_eq!(empty.next_blocked_agent(), None);
    }

    #[test]
    fn workspace_agents_filters_in_creation_order() {
        let mut state = AgentManagerState::new();
        let ws1 = state.create_workspace("one", cwd("/w/one"));
        let a1 = state.add_agent(ws1, AgentHarness::Pi, cwd("/w/one"));
        let ws2 = state.create_workspace("two", cwd("/w/two"));
        let b1 = state.add_agent(ws2, AgentHarness::Shell, cwd("/w/two"));
        let a2 = state.add_agent(ws1, AgentHarness::Shell, cwd("/w/one"));

        let ids = |v: Vec<&AgentSessionMeta>| v.iter().map(|a| a.id).collect::<Vec<_>>();
        assert_eq!(ids(state.workspace_agents(ws1)), vec![a1, a2]);
        assert_eq!(ids(state.workspace_agents(ws2)), vec![b1]);
        assert!(state.workspace_agents(9_999).is_empty());
    }
}
