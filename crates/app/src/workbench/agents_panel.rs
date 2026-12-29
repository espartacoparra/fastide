//! Native agents sidebar: workspaces, quick-launch harness chips, the agent list, and the
//! agent tab strip. Every agent is a `terminal::TerminalSession` PTY tracked by
//! `workspace::AgentManagerState`; no external process manager is involved.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agent_web::{
    screen_to_web, AgentWebServer, EditorSaveOutcome, WebAgent, WebCommand, WebConfig,
    WebEditorContent, WebEditorTab, WebSnapshot, WebWorkspace,
};
use gpui::{
    div, px, ClipboardItem, Context, CursorStyle, Div, Entity, Hsla, InteractiveElement,
    MouseButton, ParentElement, Stateful, StatefulInteractiveElement, Styled, Window,
};
use terminal::TerminalSession;
use workspace::{
    classify_agent_status, AgentHarness, AgentManagerState, AgentSessionMeta, AgentStatus,
    AgentStatusCounts,
};

use super::text_input::TextInputState;
use super::{
    ExplorerPrompt, LeftPanel, PaletteMode, PendingAgentLaunch, Workbench, TABS_BAR_HEIGHT,
};
use crate::editor::EditorView;
use crate::icons;
use crate::theme::{hsla, UiTokens};

/// Maximum characters shown for a working directory or workspace name in the sidebar.
const AGENT_DETAIL_CHARS: usize = 38;
/// Trailing screen lines handed to the status classifier (its prompt scan window).
const STATUS_SCAN_LINES: usize = 4;
/// Maximum bytes of an open editor's text served to remote web clients.
const WEB_EDITOR_CONTENT_MAX_BYTES: usize = 512 * 1024;
/// First synthetic web workspace id; open Workbench roots get `base + index`.
const WEB_ROOT_WORKSPACE_ID_BASE: u64 = 1_000_000;

/// Display name of a workspace root: its folder name, or the full path for filesystem roots.
pub(super) fn workspace_display_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string())
}

/// Drops the slot of terminal `removed`, shifting every later slot down by one to mirror
/// `Vec::remove`. Returns the agent that owned the removed slot, if any; its entry is unlinked.
pub(super) fn shift_agent_terminals_after_removal(
    slots: &mut HashMap<u64, usize>,
    removed: usize,
) -> Option<u64> {
    let owner = slots
        .iter()
        .find(|(_, slot)| **slot == removed)
        .map(|(id, _)| *id);
    if let Some(id) = owner {
        slots.remove(&id);
    }
    for slot in slots.values_mut() {
        if *slot > removed {
            *slot -= 1;
        }
    }
    owner
}

/// Status summary for the sidebar and status bar, e.g. `Agents: 2 working · 1 blocked`.
/// Lists only non-zero buckets, most urgent first. Empty when there are no agents.
pub(super) fn agent_status_summary(counts: AgentStatusCounts) -> String {
    if counts.total == 0 {
        return String::new();
    }
    let parts: Vec<String> = [
        (counts.working, "working"),
        (counts.blocked, "blocked"),
        (counts.failed, "failed"),
        (counts.idle, "idle"),
        (counts.done, "done"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, label)| format!("{count} {label}"))
    .collect();
    if parts.is_empty() {
        return String::new();
    }
    format!("Agents: {}", parts.join(" · "))
}

/// Dot color per status: accent while working, green when done, amber blocked, red failed,
/// muted when idle.
pub(super) fn status_color(status: AgentStatus, tokens: &UiTokens) -> Hsla {
    match status {
        AgentStatus::Working => tokens.accent,
        AgentStatus::Done => tokens.success,
        AgentStatus::Blocked => tokens.warning,
        AgentStatus::Failed => tokens.danger,
        AgentStatus::Idle => tokens.fg_muted,
    }
}

/// Glyph beside an agent name: a dot for live states, a Codicon check for done, a Codicon
/// error mark for failed.
pub(super) fn status_glyph(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Done => icons::CHECK,
        AgentStatus::Failed => icons::ERROR,
        _ => "●",
    }
}

/// Status mark of `size` px: a Codicon for done and failed, a text dot for live states.
pub(super) fn status_mark(status: AgentStatus, size: f32, tokens: &UiTokens) -> Div {
    let color = status_color(status, tokens);
    match status {
        AgentStatus::Done | AgentStatus::Failed => {
            icons::icon(status_glyph(status), size).text_color(color)
        }
        _ => div()
            .text_size(px(size))
            .text_color(color)
            .child(status_glyph(status)),
    }
}

/// Shortens `text` to at most `max_chars` characters, keeping both ends and
/// replacing the middle with `…`.
pub(super) fn truncate_middle(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    match max_chars {
        0 => String::new(),
        1 => "…".to_owned(),
        _ => {
            let keep = max_chars - 1;
            let tail = keep / 2;
            let head = keep - tail;
            let head_text: String = text.chars().take(head).collect();
            let tail_text: String = text.chars().skip(text.chars().count() - tail).collect();
            format!("{head_text}…{tail_text}")
        }
    }
}

/// Terminal slots the terminal tab bar lists, in slot order. With an active workspace: the slots
/// bound to that workspace's agents. Without one: the standalone terminals no agent owns.
pub(super) fn terminal_tab_slots(
    agent_terminals: &HashMap<u64, usize>,
    agents: &[AgentSessionMeta],
    active_workspace: Option<u64>,
    terminal_count: usize,
) -> Vec<usize> {
    let owner_workspace = |slot: usize| -> Option<u64> {
        let agent_id = agent_terminals
            .iter()
            .find(|(_, bound)| **bound == slot)
            .map(|(id, _)| *id)?;
        agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .map(|agent| agent.workspace_id)
    };
    (0..terminal_count)
        .filter(|&slot| match active_workspace {
            Some(workspace_id) => owner_workspace(slot) == Some(workspace_id),
            None => !agent_terminals.values().any(|bound| *bound == slot),
        })
        .collect()
}

/// Order of the sidebar agent list: every running agent in stable creation order,
/// regardless of which workspace or agent is currently selected. Plain Terminal (`Shell`)
/// sessions are excluded: the Agents section lists only sessions that actually run an agent.
pub(super) fn agent_list_order(
    agents: &[AgentSessionMeta],
    _active_workspace: Option<u64>,
) -> Vec<&AgentSessionMeta> {
    agents
        .iter()
        .filter(|agent| !agent.harness.is_shell())
        .collect()
}

/// Name `AgentManagerState::add_agent` gives a new `base` agent in `workspace_id`: `base` when
/// free there, otherwise the first free `base #n` with n >= 2.
pub(super) fn default_agent_name(
    agents: &[AgentSessionMeta],
    workspace_id: u64,
    base: &str,
) -> String {
    let taken = |name: &str| {
        agents
            .iter()
            .any(|a| a.workspace_id == workspace_id && a.name == name)
    };
    if !taken(base) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base} #{n}"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| base.to_owned())
}

/// Trimmed name typed by the user, or `None` when nothing is left.
pub(super) fn validated_display_name(input: &str) -> Option<String> {
    let trimmed = input.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Renames workspace `id` to the trimmed `input`. Returns the stored name, or the reason it was
/// rejected.
pub(super) fn rename_agent_workspace_to(
    manager: &mut AgentManagerState,
    id: u64,
    input: &str,
) -> Result<String, &'static str> {
    let name = validated_display_name(input).ok_or("Workspace name cannot be empty")?;
    if manager.rename_workspace(id, name.clone()) {
        Ok(name)
    } else {
        Err("Workspace no longer exists")
    }
}

/// Renames agent `id` to the trimmed `input`. Returns the stored name, or the reason it was
/// rejected.
pub(super) fn rename_agent_to(
    manager: &mut AgentManagerState,
    id: u64,
    input: &str,
) -> Result<String, &'static str> {
    let name = validated_display_name(input).ok_or("Agent name cannot be empty")?;
    if manager.rename_agent(id, name.clone()) {
        Ok(name)
    } else {
        Err("Agent no longer exists")
    }
}

/// Makes `dir` an agent workspace named after its folder. A workspace already bound to `dir` is
/// reused and selected, never duplicated. Returns `true` when a new workspace was created.
pub(super) fn add_agent_workspace_for_dir(manager: &mut AgentManagerState, dir: PathBuf) -> bool {
    let existed = manager.workspaces().iter().any(|ws| ws.cwd == dir);
    let name = workspace_display_name(&dir);
    manager.ensure_workspace(name, dir);
    !existed
}

impl Workbench {
    /// Shows the Agents sidebar and closes any open diff/graph overlay so the
    /// Agents view is immediately visible in the center area.
    pub(super) fn show_agents_panel(&mut self, cx: &mut Context<Self>) {
        if self.diff_open {
            self.close_git_diff();
        }
        if self.git_graph_open {
            self.close_git_graph();
        }
        self.left_panel = LeftPanel::Agents;
        self.terminal_layout.set(None);
        self.set_explorer_side_open(true, cx);
        cx.notify();
    }

    /// Workspace that the next agent launches into, with its folder.
    fn active_agent_workspace(&self) -> Option<(u64, PathBuf)> {
        self.agent_manager
            .active_workspace()
            .map(|ws| (ws.id, ws.cwd.clone()))
    }

    /// `+ Workspace`: opens the folder browser to choose the folder of a new agent workspace,
    /// seeded with the active workspace's folder or the current project folder.
    pub(super) fn open_new_agent_workspace_palette(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let seed = self
            .agent_manager
            .active_workspace()
            .map(|ws| ws.cwd.clone())
            .or_else(|| self.workspace_dir().map(Path::to_path_buf));
        self.open_palette(PaletteMode::NewAgentWorkspace, window, cx);
        if let Some(dir) = seed {
            self.palette_query
                .set_text(format!("{}{}", dir.display(), std::path::MAIN_SEPARATOR));
            self.refresh_folder_matches(cx);
        }
    }

    /// Folder confirmed in the `NewAgentWorkspace` palette: makes it the active agent workspace
    /// and shows the Agents sidebar.
    pub(super) fn create_agent_workspace(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let label = workspace_display_name(&dir);
        let created = add_agent_workspace_for_dir(&mut self.agent_manager, dir);
        self.set_explorer_side_open(true, cx);
        self.left_panel = LeftPanel::Agents;
        self.notice = Some(if created {
            format!("Created agent workspace {label}")
        } else {
            format!("Agent workspace {label} already exists")
        });
        self.save_session(cx);
        cx.notify();
    }

    /// Edit button on a workspace row: shows the inline rename prompt in that row.
    pub(super) fn start_agent_workspace_rename(
        &mut self,
        workspace_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .agent_manager
            .workspaces()
            .iter()
            .find(|ws| ws.id == workspace_id)
            .map(|ws| ws.name.clone())
        else {
            return;
        };
        let mut value = TextInputState::from_text(name);
        value.select_all();
        self.palette_open = false;
        self.explorer_prompt = Some(ExplorerPrompt::RenameAgentWorkspace {
            workspace_id,
            value,
        });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Enter in the rename prompt: stores the new name or reports why it was rejected.
    pub(super) fn finish_agent_workspace_rename(
        &mut self,
        workspace_id: u64,
        input: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.notice = Some(
            match rename_agent_workspace_to(&mut self.agent_manager, workspace_id, input) {
                Ok(name) => format!("Renamed workspace to {name}"),
                Err(message) => message.to_owned(),
            },
        );
        self.save_session(cx);
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    /// Live terminal slot bound to `agent_id`, if its PTY is still open.
    fn live_agent_slot(&self, agent_id: u64) -> Option<usize> {
        self.agent_terminals
            .get(&agent_id)
            .copied()
            .filter(|slot| *slot < self.terminals.len())
    }

    /// Selects a workspace. Its selected agent's terminal becomes the active tab when it is live.
    pub(super) fn select_agent_workspace(&mut self, workspace_id: u64, cx: &mut Context<Self>) {
        if self.agent_manager.select_workspace(workspace_id) {
            if let Some(slot) = self
                .agent_manager
                .active_agent_id()
                .and_then(|agent_id| self.live_agent_slot(agent_id))
            {
                self.active_terminal = slot;
            }
            self.save_session(cx);
        }
        cx.notify();
    }

    /// `×` on a workspace: closes it and kills every agent terminal that belongs to it.
    pub(super) fn close_agent_workspace(
        &mut self,
        workspace_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent_ids = self.agent_manager.remove_workspace(workspace_id);
        let mut slots: Vec<usize> = agent_ids
            .iter()
            .filter_map(|id| self.agent_terminals.get(id).copied())
            .collect();
        slots.sort_unstable();
        slots.dedup();
        // Highest slot first so earlier indices stay valid while terminals are removed.
        for slot in slots.into_iter().rev() {
            self.kill_terminal(slot, window, cx);
        }
        self.notice = Some("Closed agent workspace".to_owned());
        self.save_session(cx);
        cx.notify();
    }

    /// Spawns `harness` (or the user's shell) in `cwd`, bound to `agent_id`. A live slot already
    /// bound to this agent is replaced in place (restart); otherwise a new tab is appended.
    /// Returns the slot, or `None` after recording the failure in `notice`.
    fn spawn_agent_session(
        &mut self,
        agent_id: u64,
        harness: AgentHarness,
        cwd: &Path,
        window: &mut Window,
    ) -> Option<usize> {
        let (rows, cols) = self.terminal_grid(window);
        let spawned = match harness.program() {
            Some(program) => {
                TerminalSession::spawn_program(program, harness.args(), Some(cwd), rows, cols)
            }
            None => TerminalSession::spawn(Some(cwd), rows, cols),
        };
        let session = match spawned {
            Ok(session) => session,
            Err(err) => {
                self.notice = Some(format!("Could not start {}: {err}", harness.label()));
                self.terminal_error = Some(err);
                return None;
            }
        };
        let live_slot = self
            .agent_terminals
            .get(&agent_id)
            .copied()
            .filter(|slot| *slot < self.terminals.len());
        let slot = match live_slot {
            Some(slot) => {
                // Assigning drops the previous session, which kills its child process.
                self.terminals[slot] = session;
                slot
            }
            None => {
                self.terminals.push(session);
                self.terminals.len() - 1
            }
        };
        self.agent_terminals.insert(agent_id, slot);
        self.active_terminal = slot;
        self.terminal_error = None;
        self.terminal_open = true;
        Some(slot)
    }

    /// Spawns a plain shell terminal bound to the agent workspace that owns `dir`, so it
    /// shares the same terminal list as that workspace's agents. Returns `false` when no
    /// workspace matches `dir` (callers then fall back to a standalone terminal).
    pub(super) fn spawn_workspace_shell_terminal(
        &mut self,
        dir: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let target = dir
            .map(Path::to_path_buf)
            .or_else(|| self.workspace_dir().map(Path::to_path_buf));
        let Some(target) = target else {
            return false;
        };
        let Some(workspace_id) = self
            .agent_manager
            .workspaces()
            .iter()
            .filter(|ws| target == ws.cwd || target.starts_with(&ws.cwd))
            .max_by_key(|ws| ws.cwd.as_os_str().len())
            .map(|ws| ws.id)
        else {
            return false;
        };
        let cwd = target;
        let agent_id = self
            .agent_manager
            .add_agent(workspace_id, AgentHarness::Shell, cwd.clone());
        if agent_id == 0 {
            return false;
        }
        let Some(slot) = self.spawn_agent_session(agent_id, AgentHarness::Shell, &cwd, window) else {
            self.agent_manager.remove_agent(agent_id);
            return false;
        };
        self.active_terminal = slot;
        self.save_session(cx);
        true
    }

    /// Focuses an open terminal tab and brings the terminal area forward.
    pub(super) fn focus_terminal_slot(&mut self, slot: usize, window: &mut Window, cx: &mut Context<Self>) {
        if slot >= self.terminals.len() {
            return;
        }
        self.left_maximized = false;
        self.right_maximized = false;
        self.terminal_maximized = true;
        self.active_terminal = slot;
        self.terminal_open = true;
        self.focus_terminal(window, cx);
        self.sync_terminal_sizes(window);
        cx.notify();
    }

    /// Current name of agent `agent_id`.
    fn agent_name(&self, agent_id: u64) -> Option<String> {
        self.agent_manager
            .agents()
            .iter()
            .find(|agent| agent.id == agent_id)
            .map(|agent| agent.name.clone())
    }

    /// Stores `input` as the name of agent `agent_id` when it is non-blank and differs from the
    /// current name. Returns `true` when the name changed.
    fn apply_typed_agent_name(&mut self, agent_id: u64, input: &str) -> bool {
        let Some(name) = validated_display_name(input) else {
            return false;
        };
        if self.agent_name(agent_id).as_deref() == Some(name.as_str()) {
            return false;
        }
        self.agent_manager.rename_agent(agent_id, name)
    }

    /// Opens the inline naming prompt for a new `harness` terminal or agent in the active
    /// workspace, pre-filled with the name it would get. Enter starts it; Escape cancels.
    pub(super) fn begin_agent_launch(
        &mut self,
        harness: AgentHarness,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((workspace_id, cwd)) = self.active_agent_workspace() else {
            self.notice = Some("Open a folder to launch agents".to_owned());
            cx.notify();
            return;
        };
        let default_name =
            default_agent_name(self.agent_manager.agents(), workspace_id, harness.label());
        let mut value = TextInputState::from_text(default_name);
        value.select_all();
        self.palette_open = false;
        self.explorer_prompt = Some(ExplorerPrompt::NameNewAgent {
            pending: PendingAgentLaunch {
                workspace_id,
                harness,
                cwd,
            },
            value,
        });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Enter in the naming prompt: registers the agent in its workspace, applies the typed name
    /// (blank keeps the default), then spawns its PTY in a new tab and focuses it.
    pub(super) fn finish_agent_launch(
        &mut self,
        pending: PendingAgentLaunch,
        input: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let PendingAgentLaunch {
            workspace_id,
            harness,
            cwd,
        } = pending;
        let agent_id = self
            .agent_manager
            .add_agent(workspace_id, harness, cwd.clone());
        if agent_id == 0 {
            self.notice = Some("Agent workspace no longer exists".to_owned());
            cx.notify();
            return;
        }
        self.apply_typed_agent_name(agent_id, input);
        let Some(slot) = self.spawn_agent_session(agent_id, harness, &cwd, window) else {
            self.agent_manager.remove_agent(agent_id);
            cx.notify();
            return;
        };
        let name = self.agent_name(agent_id).unwrap_or_else(|| harness.label().to_owned());
        self.notice = Some(format!("Launched {name}"));
        self.save_session(cx);
        self.focus_terminal_slot(slot, window, cx);
    }

    /// Pencil button on an agent row: opens the inline rename prompt in that row.
    pub(super) fn start_agent_rename(
        &mut self,
        agent_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self.agent_name(agent_id) else {
            return;
        };
        let mut value = TextInputState::from_text(name);
        value.select_all();
        self.palette_open = false;
        self.explorer_prompt = Some(ExplorerPrompt::RenameAgent { agent_id, value });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Enter in the rename prompt: stores the new name or reports why it was rejected.
    pub(super) fn finish_agent_rename(
        &mut self,
        agent_id: u64,
        input: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.notice = Some(match rename_agent_to(&mut self.agent_manager, agent_id, input) {
            Ok(name) => format!("Renamed agent to {name}"),
            Err(message) => message.to_owned(),
        });
        self.save_session(cx);
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    /// Restart button on an agent row: opens the inline prompt pre-filled with the current name.
    pub(super) fn start_agent_restart(
        &mut self,
        agent_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self.agent_name(agent_id) else {
            return;
        };
        let mut value = TextInputState::from_text(name);
        value.select_all();
        self.palette_open = false;
        self.explorer_prompt = Some(ExplorerPrompt::RestartAgent { agent_id, value });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Enter in the restart prompt: applies a changed name, then restarts the agent.
    pub(super) fn finish_agent_restart(
        &mut self,
        agent_id: u64,
        input: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.apply_typed_agent_name(agent_id, input) {
            self.save_session(cx);
        }
        self.restart_agent(agent_id, window, cx);
    }

    /// Restart button: re-spawns the same harness in the same tab, keeping the agent id.
    pub(super) fn restart_agent(&mut self, agent_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(meta) = self
            .agent_manager
            .agents()
            .iter()
            .find(|agent| agent.id == agent_id)
            .cloned()
        else {
            return;
        };
        let Some(slot) = self.spawn_agent_session(agent_id, meta.harness, &meta.cwd, window) else {
            cx.notify();
            return;
        };
        self.agent_manager.update_status(agent_id, AgentStatus::Idle);
        self.agent_manager.select_agent(agent_id);
        self.notice = Some(format!("Restarted {}", meta.name));
        self.save_session(cx);
        self.focus_terminal_slot(slot, window, cx);
    }

    /// Row click / agent tab: selects the agent and shows its terminal.
    pub(super) fn focus_agent(&mut self, agent_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.agent_manager.select_agent(agent_id);
        if let Some(ws) = self.agent_manager.active_workspace() {
            if let Some(pos) = self
                .agent_manager
                .workspace_agents(ws.id)
                .iter()
                .position(|a| a.id == agent_id)
            {
                // Offset by 1 for the leading workspace label chip in `agent-tabs-strip`.
                self.agent_tabs_scroll.scroll_to_item(pos + 1);
            }
        }
        self.save_session(cx);
        match self.agent_terminals.get(&agent_id).copied() {
            Some(slot) if slot < self.terminals.len() => {
                self.focus_terminal_slot(slot, window, cx);
            }
            _ => {
                self.notice = Some("Agent has no live terminal; press Restart".to_owned());
                cx.notify();
            }
        }
    }

    /// Close button: kills the agent's PTY and removes the agent.
    pub(super) fn close_agent(&mut self, agent_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(slot) = self.agent_terminals.get(&agent_id).copied() {
            self.kill_terminal(slot, window, cx);
        }
        self.agent_manager.remove_agent(agent_id);
        self.save_session(cx);
        cx.notify();
    }

    /// Starts a PTY for every restored agent off the UI thread, then attaches each one on the UI
    /// thread. Sessions are discarded if the workspace changed while they were starting.
    pub(super) fn restore_agent_sessions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let specs: Vec<(u64, AgentHarness, PathBuf)> = self
            .agent_manager
            .agents()
            .iter()
            .map(|agent| (agent.id, agent.harness, agent.cwd.clone()))
            .collect();
        if specs.is_empty() {
            return;
        }
        let (rows, cols) = self.terminal_grid(window);
        let generation = self.workspace_gen;
        cx.spawn(async move |this, cx| {
            let spawned = cx
                .background_executor()
                .spawn(async move {
                    specs
                        .into_iter()
                        .map(|(agent_id, harness, cwd)| {
                            let session = match harness.program() {
                                Some(program) => TerminalSession::spawn_program(
                                    program,
                                    harness.args(),
                                    Some(cwd.as_path()),
                                    rows,
                                    cols,
                                ),
                                None => TerminalSession::spawn(Some(cwd.as_path()), rows, cols),
                            };
                            (agent_id, harness, session)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |wb, cx| {
                wb.attach_restored_agent_sessions(generation, spawned, cx);
            });
        })
        .detach();
    }

    /// Binds sessions started by [`Self::restore_agent_sessions`] to their agents. Agents that were
    /// closed or restarted in the meantime keep their current terminal, and their new session is dropped.
    fn attach_restored_agent_sessions(
        &mut self,
        generation: u64,
        spawned: Vec<(u64, AgentHarness, Result<TerminalSession, String>)>,
        cx: &mut Context<Self>,
    ) {
        if self.workspace_gen != generation {
            return;
        }
        for (agent_id, harness, result) in spawned {
            let still_restorable = self.agent_manager.agents().iter().any(|a| a.id == agent_id)
                && self.live_agent_slot(agent_id).is_none();
            if !still_restorable {
                continue;
            }
            match result {
                Ok(session) => {
                    self.terminals.push(session);
                    self.agent_terminals
                        .insert(agent_id, self.terminals.len() - 1);
                }
                Err(err) => {
                    self.notice = Some(format!("Could not restore {}: {err}", harness.label()));
                }
            }
        }
        if let Some(slot) = self
            .agent_manager
            .active_agent_id()
            .and_then(|agent_id| self.live_agent_slot(agent_id))
        {
            self.active_terminal = slot;
        }
        if !self.terminals.is_empty() && self.is_in_agents_view() {
            self.terminal_open = true;
        }
        self.terminal_layout.set(None);
        cx.notify();
    }

    /// `N blocked →`: focuses the next agent waiting on a prompt.
    pub(super) fn jump_to_blocked_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.agent_manager.next_blocked_agent() {
            Some(agent_id) => self.focus_agent(agent_id, window, cx),
            None => {
                self.notice = Some("No agents are waiting for input".to_owned());
                cx.notify();
            }
        }
    }

    fn agent_id_for_slot(&self, slot: usize) -> Option<u64> {
        self.agent_terminals
            .iter()
            .find(|(_, bound)| **bound == slot)
            .map(|(id, _)| *id)
    }

    /// Reads one agent's terminal and stores its classified status. Returns `true` only when
    /// the stored status changed.
    fn observe_agent_status(&mut self, agent_id: u64, slot: usize) -> bool {
        let Some(term) = self.terminals.get(slot) else {
            return false;
        };
        let lines = term.recent_non_empty_lines(STATUS_SCAN_LINES);
        let status = classify_agent_status(
            term.is_alive(),
            term.exit_code(),
            term.ms_since_last_output(),
            &lines,
        );
        let current = self
            .agent_manager
            .agents()
            .iter()
            .find(|agent| agent.id == agent_id)
            .map(|agent| agent.status);
        match current {
            Some(previous) if previous != status => {
                self.agent_manager.update_status(agent_id, status);
                true
            }
            _ => false,
        }
    }

    /// Polling tick: refreshes every live agent's status from its PTY. Returns `true` only when
    /// at least one status changed, so the UI repaints only on real transitions.
    pub(super) fn sync_agent_statuses(&mut self) -> bool {
        let bindings: Vec<(u64, usize)> = self
            .agent_terminals
            .iter()
            .map(|(id, slot)| (*id, *slot))
            .collect();
        let mut changed = false;
        for (agent_id, slot) in bindings {
            changed |= self.observe_agent_status(agent_id, slot);
        }
        changed
    }

    /// Captures the final status of the agent bound to `slot` before its exited terminal is
    /// dropped, so `Done`/`Failed` stays visible in the list.
    pub(super) fn record_agent_status_at(&mut self, slot: usize) {
        if let Some(agent_id) = self.agent_id_for_slot(slot) {
            self.observe_agent_status(agent_id, slot);
        }
    }

    /// Status-bar item: live summary, clickable to jump to the next blocked agent or open the
    /// Agents panel. `None` when there are no agents.
    pub(super) fn render_agents_status_item(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let counts = self.agent_manager.counts();
        if counts.total == 0 {
            return None;
        }
        let t = &self.theme;
        let color = if counts.blocked > 0 {
            status_color(AgentStatus::Blocked, &self.ui_tokens())
        } else {
            hsla(t.status_bar_fg)
        };
        Some(
            div()
                .id("status-agents")
                .flex_shrink_0()
                .cursor(CursorStyle::PointingHand)
                .text_color(color)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, w, cx| {
                        if counts.blocked > 0 {
                            this.jump_to_blocked_agent(w, cx);
                        } else {
                            this.show_agents_panel(cx);
                        }
                    }),
                )
                .child(agent_status_summary(counts)),
        )
    }

    /// Top tab strip in Agents mode: one pill per agent of the active workspace.
    pub(super) fn render_agent_tabs_bar(&self, cx: &Context<Self>) -> Div {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let active_ws = self.agent_manager.active_workspace();
        let ws_label = active_ws
            .map(|ws| truncate_middle(&ws.name, 24))
            .unwrap_or_else(|| "Agents".to_owned());
        let agents: Vec<&AgentSessionMeta> = active_ws
            .map(|ws| self.agent_manager.workspace_agents(ws.id))
            .unwrap_or_default();
        let active_agent = self.agent_manager.active_agent_id();

        let mut strip = div()
            .id("agent-tabs-strip")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .overflow_x_scroll()
            .track_scroll(&self.agent_tabs_scroll)
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _w, cx| {
                let delta = event.delta.pixel_delta(px(20.0));
                let step = if f32::from(delta.x).abs() > 0.1 {
                    f32::from(delta.x)
                } else {
                    f32::from(delta.y)
                };
                super::scroll_strip_x(&this.agent_tabs_scroll, step);
                cx.notify();
            }))
            .child(
                div()
                    .h_full()
                    .flex_shrink_0()
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .bg(tokens.chrome_bg)
                    .border_r_1()
                    .border_color(tokens.border_subtle)
                    .text_size(px(11.0))
                    .text_color(tokens.fg_primary)
                    .child(ws_label),
            );

        if agents.is_empty() {
            strip = strip.child(
                div()
                    .px(px(12.0))
                    .text_size(px(12.0))
                    .text_color(tokens.fg_muted)
                    .child("No agents in this workspace. Launch one from the sidebar."),
            );
        }

        for (idx, agent) in agents.iter().enumerate() {
            let is_active = active_agent == Some(agent.id);
            let agent_id = agent.id;
            let close_id = agent.id;
            let look = super::tab_look(
                metrics.tab_style,
                is_active,
                &tokens,
                metrics.control_radius,
            );
            let mut tab = super::tab_chrome(
                div()
                    .id(("agent-tab", idx))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor(CursorStyle::PointingHand)
                    .text_size(px(if metrics.mono_chrome { 11.5 } else { 12.0 }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| this.focus_agent(agent_id, w, cx)),
                    ),
                look,
                metrics.tab_bar_height,
            );
            if let Some(c) = look.top_accent {
                tab = tab.child(super::tab_edge_line(c, true));
            }
            if let Some(c) = look.bottom_accent {
                tab = tab.child(super::tab_edge_line(c, false));
            }
            tab = tab
                .child(status_mark(agent.status, 10.0, &tokens))
                .child(agent.name.clone())
                .child(
                    div()
                        .px(px(4.0))
                        .rounded(px(metrics.control_radius))
                        .bg(tokens.input_bg)
                        .text_size(px(10.5))
                        .text_color(tokens.fg_primary)
                        .child(agent.harness.short_badge()),
                )
                .child(
                    div()
                        .id(("agent-tab-close", idx))
                        .px(px(3.0))
                        .text_size(px(11.0))
                        .text_color(tokens.fg_muted)
                        .hover(|s| s.text_color(tokens.fg_primary))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, w, cx| {
                                cx.stop_propagation();
                                this.close_agent(close_id, w, cx);
                            }),
                        )
                        .child(icons::icon(icons::CLOSE, 11.0)),
                );
            strip = strip.child(tab);
        }

        let mut bar = div()
            .h(px(TABS_BAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .bg(tokens.chrome_bg)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .overflow_hidden()
            .child(strip);

        if agents.len() > 1 {
            bar = bar
                .child(
                    div()
                        .id("agent-tabs-scroll-left")
                        .h_full()
                        .flex_shrink_0()
                        .px(px(6.0))
                        .flex()
                        .items_center()
                        .cursor(CursorStyle::PointingHand)
                        .border_l_1()
                        .border_color(tokens.border_subtle)
                        .text_color(tokens.fg_secondary)
                        .hover(move |s| s.text_color(tokens.fg_primary))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, _w, cx| {
                                super::scroll_strip_x(&this.agent_tabs_scroll, 180.0);
                                cx.notify();
                            }),
                        )
                        .child(icons::icon(icons::CHEVRON_LEFT, 11.0)),
                )
                .child(
                    div()
                        .id("agent-tabs-scroll-right")
                        .h_full()
                        .flex_shrink_0()
                        .px(px(6.0))
                        .flex()
                        .items_center()
                        .cursor(CursorStyle::PointingHand)
                        .text_color(tokens.fg_secondary)
                        .hover(move |s| s.text_color(tokens.fg_primary))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, _w, cx| {
                                super::scroll_strip_x(&this.agent_tabs_scroll, -180.0);
                                cx.notify();
                            }),
                        )
                        .child(icons::icon(icons::CHEVRON_RIGHT, 11.0)),
                );
        }

        bar.child(
            div()
                .id("agent-tab-new")
                .h_full()
                .flex_shrink_0()
                .px(px(10.0))
                .flex()
                .items_center()
                .cursor(CursorStyle::PointingHand)
                .border_l_1()
                .border_color(tokens.border_subtle)
                .text_color(tokens.fg_secondary)
                .hover(|s| s.bg(tokens.hover_bg).text_color(tokens.fg_primary))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, w, cx| {
                        this.begin_agent_launch(AgentHarness::Shell, w, cx)
                    }),
                )
                .child(icons::icon(icons::ADD, 12.0)),
        )
    }

    /// Left sidebar for `LeftPanel::Agents`: header, workspaces, quick launch, blocked jump,
    /// status line, and the agent list of the active workspace.
    pub(super) fn render_agents_sidebar(&self, cx: &Context<Self>) -> Div {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let counts = self.agent_manager.counts();
        let max_icon = if self.left_maximized {
            icons::SCREEN_NORMAL
        } else {
            icons::SCREEN_FULL
        };

        let header = div()
            .h(px(metrics.header_height))
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .border_b_1()
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(tokens.fg_muted)
                    .child("AGENTS"),
            )
            .child(
                div()
                    .id("agents-maximize")
                    .w(px(22.0))
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::PointingHand)
                    .text_size(px(12.0))
                    .text_color(tokens.fg_secondary)
                    .hover(|s| s.bg(tokens.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, _w, cx| {
                            this.left_maximized = !this.left_maximized;
                            if this.left_maximized {
                                this.right_maximized = false;
                            }
                            cx.notify();
                        }),
                    )
                    .child(icons::icon(max_icon, 12.0)),
            );

        let status_text = if counts.total == 0 {
            "No agents yet · launch one below".to_owned()
        } else {
            agent_status_summary(counts)
        };
        let status_row = div()
            .px(px(12.0))
            .py(px(6.0))
            .flex_shrink_0()
            .text_size(px(11.0))
            .text_color(tokens.fg_muted)
            .child(status_text);

        let mut section = div()
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .bg(tokens.chrome_bg)
            .text_color(tokens.fg_secondary)
            .overflow_hidden()
            .child(header)
            .child(self.render_remote_web_card(cx))
            .child(self.render_agent_workspaces(cx))
            .child(self.render_quick_launch(cx));
        if counts.blocked > 0 {
            section = section.child(self.render_blocked_jump(counts.blocked, cx));
        }
        section.child(status_row).child(self.render_agent_list(cx))
    }

    /// Toggleable Remote Web module card at the top of the Agents sidebar.
    fn render_remote_web_card(&self, cx: &Context<Self>) -> Div {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let running = self.agent_web.is_some();

        let toggle_pill = div()
            .id("agent-web-toggle")
            .px(px(8.0))
            .py(px(2.0))
            .rounded(px(metrics.control_radius))
            .cursor(CursorStyle::PointingHand)
            .text_size(px(10.0))
            .bg(if running {
                tokens.success
            } else {
                tokens.input_bg
            })
            .text_color(if running {
                tokens.canvas_bg
            } else {
                tokens.fg_muted
            })
            .hover(|s| s.opacity(0.9))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.toggle_agent_web(cx)),
            )
            .child(if running { "ON" } else { "OFF" });

        let mut header_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(if running {
                                tokens.success
                            } else {
                                tokens.fg_muted
                            })
                            .child("●"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.fg_muted)
                            .child("REMOTE WEB"),
                    ),
            );

        if let Some(server) = &self.agent_web {
            let clients = server.client_count();
            header_row = header_row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(tokens.fg_muted)
                            .child(format!("{clients} online")),
                    )
                    .child(toggle_pill),
            );
        } else {
            header_row = header_row.child(toggle_pill);
        }

        let mut card = div()
            .px(px(12.0))
            .py(px(8.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .border_b_1()
            .border_color(tokens.border_subtle)
            .child(header_row);

        if let Some(server) = &self.agent_web {
            let lan_url = server.lan_url();
            let auth_url = server.auth_url();
            let pin = server.pin().to_owned();
            let pin_copy = pin.clone();

            card = card
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(11.0))
                                .text_color(tokens.fg_primary)
                                .child(truncate_middle(&lan_url, 28)),
                        )
                        .child(
                            div()
                                .id("agent-web-copy-url")
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(metrics.control_radius))
                                .cursor(CursorStyle::PointingHand)
                                .bg(tokens.input_bg)
                                .text_size(px(10.0))
                                .text_color(tokens.fg_primary)
                                .hover(|s| s.bg(tokens.hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _e, _w, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            auth_url.clone(),
                                        ));
                                        this.notice =
                                            Some("Copied direct Remote Web link".to_owned());
                                        cx.notify();
                                    }),
                                )
                                .child("Copy Link"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(tokens.fg_muted)
                                .child(format!("PIN: {pin}")),
                        )
                        .child(
                            div()
                                .id("agent-web-copy-pin")
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(metrics.control_radius))
                                .cursor(CursorStyle::PointingHand)
                                .bg(tokens.input_bg)
                                .text_size(px(10.0))
                                .text_color(tokens.fg_primary)
                                .hover(|s| s.bg(tokens.hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _e, _w, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            pin_copy.clone(),
                                        ));
                                        this.notice = Some("Copied Remote Web PIN".to_owned());
                                        cx.notify();
                                    }),
                                )
                                .child("Copy PIN"),
                        ),
                );
        } else if let Some(err) = &self.agent_web_error {
            card = card.child(
                div()
                    .text_size(px(10.0))
                    .text_color(tokens.danger)
                    .child(truncate_middle(err, 42)),
            );
        }

        card
    }

    pub(super) fn toggle_agent_web(&mut self, cx: &mut Context<Self>) {
        if let Some(mut server) = self.agent_web.take() {
            server.stop();
            self.agent_web_error = None;
            self.agent_web_last_clients = 0;
            self.notice = Some("Remote Web server stopped".to_owned());
            cx.notify();
            return;
        }

        let config = WebConfig {
            port: self.settings.agent_web_port,
            bind_lan: self.settings.agent_web_bind_lan,
        };
        match AgentWebServer::start(config) {
            Ok(server) => {
                let url = server.lan_url();
                self.push_agent_web_state(&server, cx);
                self.agent_web = Some(server);
                self.agent_web_error = None;
                self.agent_web_dirty = false;
                self.agent_web_last_push = Instant::now();
                self.agent_web_last_clients = 0;
                self.notice = Some(format!("Remote Web listening on {url}"));
            }
            Err(err) => {
                self.agent_web_error = Some(err.clone());
                self.notice = Some(err);
            }
        }
        cx.notify();
    }

    /// Drains remote web commands on the UI thread and pushes throttled snapshots while active.
    pub(super) fn poll_agent_web(
        &mut self,
        state_changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(commands) = self.agent_web.as_ref().map(AgentWebServer::drain_commands) else {
            return false;
        };

        let mut ui_changed = false;
        let mut command_ran = false;

        for cmd in commands {
            command_ran = true;
            match cmd {
                WebCommand::SendInput { agent_id, bytes } => {
                    if let Some(slot) = self.live_agent_slot(agent_id) {
                        if let Some(term) = self.terminals.get_mut(slot) {
                            let _ = term.write_input(&bytes);
                            ui_changed = true;
                        }
                    }
                }
                WebCommand::FocusAgent { agent_id } => {
                    self.focus_agent(agent_id, window, cx);
                    ui_changed = true;
                }
                WebCommand::SelectWorkspace { workspace_id } => {
                    self.select_agent_workspace(workspace_id, cx);
                    ui_changed = true;
                }
                WebCommand::RestartAgent { agent_id } => {
                    self.restart_agent(agent_id, window, cx);
                    ui_changed = true;
                }
                WebCommand::CloseAgent { agent_id } => {
                    self.close_agent(agent_id, window, cx);
                    ui_changed = true;
                }
                WebCommand::LaunchAgent {
                    workspace_id,
                    harness,
                    name,
                } => {
                    if let Some(cwd) = self
                        .agent_manager
                        .workspaces()
                        .iter()
                        .find(|ws| ws.id == workspace_id)
                        .map(|ws| ws.cwd.clone())
                    {
                        let agent_id = self.agent_manager.add_agent(
                            workspace_id,
                            harness,
                            cwd.clone(),
                        );
                        if agent_id != 0 {
                            if let Some(custom_name) = name {
                                let _ = self.agent_manager.rename_agent(agent_id, &custom_name);
                            }
                            if let Some(slot) =
                                self.spawn_agent_session(agent_id, harness, &cwd, window)
                            {
                                self.focus_terminal_slot(slot, window, cx);
                            }
                            self.save_session(cx);
                            ui_changed = true;
                        }
                    }
                }
                WebCommand::ScrollAgent { agent_id, delta } => {
                    if let Some(slot) = self.live_agent_slot(agent_id) {
                        if let Some(term) = self.terminals.get_mut(slot) {
                            term.scroll_by(delta);
                            ui_changed = true;
                        }
                    }
                }
                WebCommand::FocusEditor { editor_id } => {
                    if let Some(idx) = self
                        .tabs
                        .iter()
                        .position(|tab| tab.entity_id().as_u64() == editor_id)
                    {
                        self.active_tab = idx;
                        if self.diff_open {
                            self.close_git_diff();
                        }
                        if self.git_graph_open {
                            self.close_git_graph();
                        }
                        self.focus_active_editor(window, cx);
                        ui_changed = true;
                    }
                }
                WebCommand::SaveEditor {
                    request_id,
                    editor_id,
                    content,
                    base_version,
                    force,
                    save_to_disk,
                } => {
                    let outcome = match self
                        .tabs
                        .iter()
                        .find(|tab| tab.entity_id().as_u64() == editor_id)
                        .cloned()
                    {
                        None => EditorSaveOutcome::NotFound,
                        Some(editor) => editor.update(cx, |view, cx| {
                            if view.is_read_only() {
                                return EditorSaveOutcome::ReadOnly;
                            }
                            let current = view.edit_version();
                            if !force && current != base_version {
                                return EditorSaveOutcome::Conflict {
                                    current_version: current,
                                };
                            }
                            view.replace_document_text(&content, false, cx);
                            if save_to_disk {
                                view.save_file(window, cx);
                                if let Some(msg) = view.status_message().filter(|m| {
                                    m.starts_with("Save failed") || m.starts_with("No file path")
                                }) {
                                    return EditorSaveOutcome::Error(msg.to_owned());
                                }
                            }
                            EditorSaveOutcome::Saved {
                                content_version: view.edit_version(),
                                dirty: view.is_dirty(),
                                line_count: view.line_count(),
                            }
                        }),
                    };
                    if let Some(server) = &self.agent_web {
                        server.resolve_editor_save(request_id, outcome);
                    }
                    ui_changed = true;
                }
                WebCommand::NotifyFileSaved { path } => {
                    let saved = PathBuf::from(&path);
                    let mut clean_matches: Vec<Entity<EditorView>> = Vec::new();
                    for tab in &self.tabs {
                        let view = tab.read(cx);
                        if !view.is_dirty()
                            && view
                                .file_path()
                                .is_some_and(|p| same_file_path(p, &saved))
                        {
                            clean_matches.push(tab.clone());
                        }
                    }
                    for tab in clean_matches {
                        tab.update(cx, |view, cx| {
                            view.reload_from_disk_if_clean(cx);
                        });
                    }
                    self.refresh_git_for_path(&saved, cx);
                    ui_changed = true;
                }
                WebCommand::NotifyGitChanged { repo_root } => {
                    self.refresh_git_for_path(Path::new(&repo_root), cx);
                    ui_changed = true;
                }
            }
        }

        let editor_fp = self.web_editor_fingerprint(cx);
        if editor_fp != self.agent_web_editor_fingerprint {
            self.agent_web_editor_fingerprint = editor_fp;
            self.agent_web_dirty = true;
        }

        if state_changed || command_ran {
            self.agent_web_dirty = true;
        }

        if let Some(server) = &self.agent_web {
            let clients = server.client_count();
            if clients != self.agent_web_last_clients {
                self.agent_web_last_clients = clients;
                ui_changed = true;
            }
            if self.agent_web_dirty
                && (command_ran
                    || self.agent_web_last_push.elapsed() >= Duration::from_millis(80))
            {
                self.push_agent_web_state(server, cx);
                self.agent_web_dirty = false;
                self.agent_web_last_push = Instant::now();
            }
        }

        ui_changed
    }

    /// Fast fingerprint of open editor tabs (entity id, edit version, dirty flag, cursor,
    /// active tab, and workspace roots count) so typing in fastIde triggers live remote pushes.
    fn web_editor_fingerprint(&self, cx: &Context<Self>) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut h = DefaultHasher::new();
        self.active_tab.hash(&mut h);
        self.tabs.len().hash(&mut h);
        for tab in &self.tabs {
            tab.entity_id().as_u64().hash(&mut h);
            let view = tab.read(cx);
            view.edit_version().hash(&mut h);
            view.is_dirty().hash(&mut h);
            view.cursor_line_col().hash(&mut h);
        }
        h.finish()
    }

    /// Publishes the workspace/agent snapshot plus open editor tabs and their live contents.
    fn push_agent_web_state(&self, server: &AgentWebServer, cx: &Context<Self>) {
        let (editors, active_editor_id, contents) = self.collect_web_editor_state(cx);
        let roots = self.workspace_roots();
        let snapshot = build_agent_web_snapshot(
            &self.agent_manager,
            &self.agent_terminals,
            &self.terminals,
            editors,
            active_editor_id,
            &roots,
        );
        server.update_snapshot(snapshot);
        server.update_editor_contents(contents);
    }

    /// Reads metadata and capped text of every open editor tab for the remote web server.
    /// Returns tab metadata, the active tab's id, and full content keyed by tab id.
    pub(super) fn collect_web_editor_state(
        &self,
        cx: &Context<Self>,
    ) -> (
        Vec<WebEditorTab>,
        Option<u64>,
        HashMap<u64, WebEditorContent>,
    ) {
        let roots = self.workspace_roots();
        let mut metas = Vec::with_capacity(self.tabs.len());
        let mut contents = HashMap::with_capacity(self.tabs.len());
        for tab in &self.tabs {
            let view = tab.read(cx);
            let id = tab.entity_id().as_u64();
            let title = view.title();
            let path = view.file_path().map(|p| p.display().to_string());
            let relative_path = view
                .file_path()
                .and_then(|p| web_relative_path(p, &roots));
            let dirty = view.is_dirty();
            let read_only = view.is_read_only();
            let language = view.language_label().to_owned();
            let line_count = view.line_count();
            let (cursor_line, cursor_col) = view.cursor_line_col();
            let content_version = view.edit_version();
            let (content, truncated) =
                truncate_to_char_boundary(view.buffer_text(), WEB_EDITOR_CONTENT_MAX_BYTES);

            metas.push(WebEditorTab {
                id,
                title: title.clone(),
                path: path.clone(),
                relative_path,
                dirty,
                read_only,
                language: language.clone(),
                line_count,
                cursor_line,
                cursor_col,
                content_version,
            });
            contents.insert(
                id,
                WebEditorContent {
                    id,
                    title,
                    path,
                    dirty,
                    read_only,
                    language,
                    line_count,
                    cursor_line,
                    cursor_col,
                    content_version,
                    content,
                    truncated,
                },
            );
        }
        let active = self
            .tabs
            .get(self.active_tab)
            .map(|tab| tab.entity_id().as_u64());
        (metas, active, contents)
    }

    /// Workspaces section: one row per workspace (click to switch, edit to rename, `×` to close
    /// and kill its agents).
    fn render_agent_workspaces(&self, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let active = self.agent_manager.active_workspace_id();
        let workspaces = self.agent_manager.workspaces();

        let mut section = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .px(px(12.0))
                    .pt(px(6.0))
                    .pb(px(3.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(tokens.fg_muted)
                            .child(format!("WORKSPACES ({})", workspaces.len())),
                    )
                    .child(
                        div()
                            .id("agent-ws-add")
                            .px(px(4.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor(CursorStyle::PointingHand)
                            .text_size(px(11.0))
                            .text_color(tokens.fg_secondary)
                            .hover(|s| s.bg(tokens.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, w, cx| {
                                    this.open_new_agent_workspace_palette(w, cx)
                                }),
                            )
                            .child(icons::icon(icons::ADD, 12.0))
                            .child("Workspace"),
                    ),
            );

        if workspaces.is_empty() {
            section = section.child(
                div()
                    .px(px(12.0))
                    .pb(px(6.0))
                    .text_size(px(11.0))
                    .text_color(tokens.fg_muted)
                    .child("Open a folder to create a workspace."),
            );
        }

        for (idx, ws) in workspaces.iter().enumerate() {
            let ws_id = ws.id;
            let close_id = ws.id;
            let selected = active == Some(ws.id);
            let agent_count = self.agent_manager.workspace_agents(ws.id).len();
            let rename_id = ws.id;
            // Inline rename prompt replaces the name while it targets this workspace.
            let renaming = match &self.explorer_prompt {
                Some(ExplorerPrompt::RenameAgentWorkspace { workspace_id, value })
                    if *workspace_id == ws.id =>
                {
                    Some(value)
                }
                _ => None,
            };
            section = section.child(
                div()
                    .id(("agent-ws-row", idx))
                    .mx(px(6.0))
                    .mb(px(3.0))
                    .px(px(8.0))
                    .py(px(5.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .rounded(px(metrics.control_radius))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .cursor(CursorStyle::PointingHand)
                    .bg(if selected {
                        tokens.selected_bg
                    } else {
                        tokens.surface_elevated
                    })
                    .hover(|s| s.bg(tokens.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| this.select_agent_workspace(ws_id, cx)),
                    )
                    .child(match renaming {
                        Some(value) => div().flex_1().min_w_0().text_size(px(12.0)).child(
                            value.render_inline(
                                true,
                                "",
                                tokens.fg_primary,
                                tokens.fg_muted,
                                hsla(t.selection_bg),
                                tokens.fg_primary,
                            ),
                        ),
                        None => div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(12.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                tokens.fg_primary
                            })
                            .child(truncate_middle(&ws.name, AGENT_DETAIL_CHARS)),
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(tokens.fg_muted)
                                    .child(format!("{agent_count} agents")),
                            )
                            .child(
                                div()
                                    .id(("agent-ws-rename", idx))
                                    .px(px(2.0))
                                    .text_color(tokens.fg_muted)
                                    .hover(|s| s.text_color(tokens.fg_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _e, w, cx| {
                                            cx.stop_propagation();
                                            this.start_agent_workspace_rename(rename_id, w, cx);
                                        }),
                                    )
                                    .child(icons::icon(icons::EDIT, 11.0)),
                            )
                            .child(
                                div()
                                    .id(("agent-ws-close", idx))
                                    .px(px(2.0))
                                    .text_color(tokens.fg_muted)
                                    .hover(|s| s.text_color(tokens.fg_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _e, w, cx| {
                                            cx.stop_propagation();
                                            this.close_agent_workspace(close_id, w, cx);
                                        }),
                                    )
                                    .child(icons::icon(icons::CLOSE, 11.0)),
                            ),
                    ),
            );
        }
        section
    }

    /// Quick Launch: a prominent `+ Terminal` chip first, then one chip per agent harness.
    /// Every chip opens inside the active workspace, which the caption names.
    fn render_quick_launch(&self, cx: &Context<Self>) -> Div {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let caption = match self.agent_manager.active_workspace() {
            Some(ws) => format!("New in {}", truncate_middle(&ws.name, AGENT_DETAIL_CHARS)),
            None => "Add a workspace to open terminals and agents".to_owned(),
        };
        let mut chips = div().flex().flex_row().flex_wrap().gap(px(6.0));
        let terminal_first = AgentHarness::ALL
            .iter()
            .copied()
            .filter(|harness| harness.is_shell())
            .chain(
                AgentHarness::ALL
                    .iter()
                    .copied()
                    .filter(|harness| !harness.is_shell()),
            );
        for (idx, harness) in terminal_first.enumerate() {
            let primary = harness.is_shell();
            chips = chips.child(
                div()
                    .id(("agent-launch", idx))
                    .px(px(8.0))
                    .py(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .rounded(px(metrics.control_radius))
                    .cursor(CursorStyle::PointingHand)
                    .bg(if primary {
                        tokens.accent
                    } else {
                        tokens.input_bg
                    })
                    .border_1()
                    .border_color(if primary {
                        tokens.accent
                    } else {
                        tokens.border_subtle
                    })
                    .text_size(px(11.0))
                    .text_color(if primary {
                        tokens.accent_fg
                    } else {
                        tokens.fg_primary
                    })
                    .hover(move |s| {
                        if primary {
                            s.border_color(tokens.accent_fg)
                        } else {
                            s.bg(tokens.hover_bg)
                        }
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| this.begin_agent_launch(harness, w, cx)),
                    )
                    .child(icons::icon(icons::ADD, 11.0))
                    .child(harness.label()),
            );
        }

        div()
            .px(px(10.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .flex_shrink_0()
            .border_b_1()
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(tokens.fg_muted)
                    .child(caption),
            )
            .child(chips)
    }

    /// Highlighted `N blocked →` button shown while any agent waits on a prompt.
    fn render_blocked_jump(&self, blocked: usize, cx: &Context<Self>) -> Stateful<Div> {
        let tokens = self.ui_tokens();
        let amber = status_color(AgentStatus::Blocked, &tokens);
        div()
            .id("agent-blocked-jump")
            .mx(px(10.0))
            .my(px(4.0))
            .px(px(8.0))
            .py(px(5.0))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .cursor(CursorStyle::PointingHand)
            .bg(tokens.input_bg)
            .border_1()
            .border_color(amber)
            .text_size(px(11.0))
            .text_color(amber)
            .hover(|s| s.bg(tokens.hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, w, cx| this.jump_to_blocked_agent(w, cx)),
            )
            .child(format!("{blocked} blocked →"))
    }

    /// Inline name editor for `agent_id` while its rename or restart prompt is open.
    fn agent_name_prompt(&self, agent_id: u64) -> Option<&TextInputState> {
        match &self.explorer_prompt {
            Some(ExplorerPrompt::RenameAgent { agent_id: id, value })
            | Some(ExplorerPrompt::RestartAgent { agent_id: id, value })
                if *id == agent_id =>
            {
                Some(value)
            }
            _ => None,
        }
    }

    /// Agent list of every workspace in stable creation order.
    fn render_agent_list(&self, cx: &Context<Self>) -> Stateful<Div> {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let agents = agent_list_order(
            self.agent_manager.agents(),
            self.agent_manager.active_workspace_id(),
        );

        let mut list = div()
            .id("agents-list")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .child(
                div()
                    .px(px(12.0))
                    .pt(px(8.0))
                    .pb(px(3.0))
                    .text_size(px(10.0))
                    .text_color(tokens.fg_muted)
                    .child(format!("AGENTS ({})", agents.len())),
            );
        if agents.is_empty() {
            list = list.child(
                div()
                    .mx(px(10.0))
                    .my(px(8.0))
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(metrics.control_radius))
                    .bg(tokens.surface_elevated)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .child(icons::icon(icons::AGENTS, 22.0).text_color(tokens.fg_muted))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(tokens.fg_primary)
                            .child("No agents yet"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.fg_muted)
                            .text_center()
                            .child("Pick a harness above, or start a shell in this workspace."),
                    )
                    .child(
                        div()
                            .id("agent-empty-launch")
                            .mt(px(4.0))
                            .h(px(26.0))
                            .px(px(12.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .rounded(px(metrics.control_radius))
                            .cursor(CursorStyle::PointingHand)
                            .bg(tokens.accent)
                            .border_1()
                            .border_color(tokens.accent)
                            .text_color(tokens.accent_fg)
                            .text_size(px(11.0))
                            .hover(|s| s.border_color(tokens.accent_fg))
                            .child(icons::icon(icons::ADD, 11.0))
                            .child(format!("New {}", AgentHarness::Shell.label()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, w, cx| {
                                    this.begin_agent_launch(AgentHarness::Shell, w, cx)
                                }),
                            ),
                    ),
            );
        }
        for (idx, agent) in agents.into_iter().enumerate() {
            let workspace_name = self
                .agent_manager
                .workspaces()
                .iter()
                .find(|ws| ws.id == agent.workspace_id)
                .map(|ws| ws.name.clone())
                .unwrap_or_else(|| "?".to_owned());
            list = list.child(self.render_agent_row(idx, agent, &workspace_name, cx));
        }
        list
    }

    /// One agent: status dot, workspace and harness badges, name, status label, cwd, and
    /// rename / Restart / Close buttons. Clicking the row focuses the agent, switching to its
    /// workspace first when needed.
    fn render_agent_row(
        &self,
        idx: usize,
        agent: &AgentSessionMeta,
        workspace_name: &str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.theme;
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let selected = self.agent_manager.active_agent_id() == Some(agent.id);
        let color = status_color(agent.status, &tokens);
        let agent_id = agent.id;
        let rename_id = agent.id;
        let restart_id = agent.id;
        let close_id = agent.id;

        let name_slot = match self.agent_name_prompt(agent.id) {
            Some(value) => div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                )
                .child(value.render_inline(
                    true,
                    "",
                    tokens.fg_primary,
                    tokens.fg_muted,
                    hsla(t.selection_bg),
                    tokens.fg_primary,
                )),
            None => div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_size(px(12.0))
                .text_color(if selected {
                    tokens.selected_fg
                } else {
                    tokens.fg_primary
                })
                .child(agent.name.clone()),
        };

        div()
            .id(("agent-row", idx))
            .mx(px(4.0))
            .my(px(1.0))
            .px(px(10.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .flex_shrink_0()
            .rounded(px(metrics.control_radius))
            .cursor(CursorStyle::PointingHand)
            .bg(if selected {
                tokens.selected_bg
            } else {
                tokens.chrome_bg
            })
            .border_b_1()
            .border_color(tokens.border_subtle)
            .hover(|s| s.bg(tokens.hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| this.focus_agent(agent_id, w, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(status_mark(agent.status, 11.0, &tokens))
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(4.0))
                            .bg(tokens.input_bg)
                            .text_size(px(10.5))
                            .text_color(tokens.fg_muted)
                            .child(truncate_middle(workspace_name, 14)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(4.0))
                            .bg(tokens.input_bg)
                            .text_size(px(10.5))
                            .text_color(tokens.fg_primary)
                            .child(agent.harness.short_badge()),
                    )
                    .child(name_slot)
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.0))
                            .text_color(color)
                            .child(agent.status.label()),
                    ),
            )
            .child(
                div()
                    .pl(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(10.0))
                            .text_color(tokens.fg_muted)
                            .child(truncate_middle(
                                &agent.cwd.display().to_string(),
                                AGENT_DETAIL_CHARS,
                            )),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id(("agent-rename", idx))
                                    .px(px(3.0))
                                    .cursor(CursorStyle::PointingHand)
                                    .text_color(tokens.fg_secondary)
                                    .hover(|s| s.text_color(tokens.fg_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _e, w, cx| {
                                            cx.stop_propagation();
                                            this.start_agent_rename(rename_id, w, cx);
                                        }),
                                    )
                                    .child(icons::icon(icons::EDIT, 11.0)),
                            )
                            .child(
                                div()
                                    .id(("agent-restart", idx))
                                    .px(px(3.0))
                                    .cursor(CursorStyle::PointingHand)
                                    .text_color(tokens.fg_secondary)
                                    .hover(|s| s.text_color(tokens.fg_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _e, w, cx| {
                                            cx.stop_propagation();
                                            this.start_agent_restart(restart_id, w, cx);
                                        }),
                                    )
                                    .child(icons::icon(icons::REFRESH, 11.0)),
                            )
                            .child(
                                div()
                                    .id(("agent-close", idx))
                                    .px(px(3.0))
                                    .cursor(CursorStyle::PointingHand)
                                    .text_color(tokens.fg_secondary)
                                    .hover(|s| s.text_color(tokens.fg_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _e, w, cx| {
                                            cx.stop_propagation();
                                            this.close_agent(close_id, w, cx);
                                        }),
                                    )
                                    .child(icons::icon(icons::CLOSE, 11.0)),
                            ),
                    ),
            )
    }
}

fn agent_status_key(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Idle => "idle",
        AgentStatus::Working => "working",
        AgentStatus::Blocked => "blocked",
        AgentStatus::Done => "done",
        AgentStatus::Failed => "failed",
    }
}

/// Returns `text` cut to at most `max_bytes` on a UTF-8 boundary, and whether it was cut.
fn truncate_to_char_boundary(mut text: String, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    (text, true)
}

/// `/`-separated path of `path` relative to the deepest workspace root containing it.
fn web_relative_path(path: &Path, roots: &[PathBuf]) -> Option<String> {
    roots
        .iter()
        .filter_map(|root| path.strip_prefix(root).ok().map(|rel| (root, rel)))
        .max_by_key(|(root, _)| root.components().count())
        .map(|(_, rel)| {
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
}

/// Whether two paths name the same file, comparing canonical forms when both resolve.
fn same_file_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn build_agent_web_snapshot(
    manager: &AgentManagerState,
    agent_terminals: &HashMap<u64, usize>,
    terminals: &[terminal::TerminalSession],
    editors: Vec<WebEditorTab>,
    active_editor_id: Option<u64>,
    extra_roots: &[PathBuf],
) -> WebSnapshot {
    let mut workspaces: Vec<WebWorkspace> = manager
        .workspaces()
        .iter()
        .map(|ws| WebWorkspace {
            id: ws.id,
            name: ws.name.clone(),
            cwd: ws.cwd.display().to_string(),
            active_agent_id: ws.active_agent_id,
        })
        .collect();
    // Open Workbench roots without an agent workspace stay reachable for file/git browsing.
    for (idx, root) in extra_roots.iter().enumerate() {
        if manager.workspaces().iter().any(|ws| ws.cwd == *root) {
            continue;
        }
        workspaces.push(WebWorkspace {
            id: WEB_ROOT_WORKSPACE_ID_BASE + idx as u64,
            name: workspace_display_name(root),
            cwd: root.display().to_string(),
            active_agent_id: None,
        });
    }

    let agents = manager
        .agents()
        .iter()
        .map(|agent| {
            let term = agent_terminals
                .get(&agent.id)
                .and_then(|&slot| terminals.get(slot));
            let (alive, screen) = match term {
                Some(t) => (t.is_alive(), Some(screen_to_web(&t.screen(false), t.size()))),
                None => (false, None),
            };
            WebAgent {
                id: agent.id,
                workspace_id: agent.workspace_id,
                name: agent.name.clone(),
                harness_key: agent.harness.as_key().to_owned(),
                harness_label: agent.harness.label().to_owned(),
                harness_badge: agent.harness.short_badge().to_owned(),
                cwd: agent.cwd.display().to_string(),
                status_key: agent_status_key(agent.status).to_owned(),
                status_label: agent.status.label().to_owned(),
                needs_attention: agent.status.needs_attention(),
                alive,
                screen,
            }
        })
        .collect();

    WebSnapshot {
        revision: 0,
        active_workspace_id: manager.active_workspace_id(),
        active_agent_id: manager.active_agent().map(|a| a.id),
        active_editor_id,
        workspaces,
        agents,
        editors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_an_agent_terminal_unlinks_its_agent_and_shifts_later_slots() {
        let mut slots = HashMap::from([(10, 0), (11, 1), (12, 3)]);
        assert_eq!(shift_agent_terminals_after_removal(&mut slots, 1), Some(11));
        assert_eq!(slots, HashMap::from([(10, 0), (12, 2)]));
    }

    #[test]
    fn removing_a_plain_terminal_only_shifts_later_agent_slots() {
        let mut slots = HashMap::from([(10, 0), (12, 3)]);
        assert_eq!(shift_agent_terminals_after_removal(&mut slots, 1), None);
        assert_eq!(slots, HashMap::from([(10, 0), (12, 2)]));
    }

    #[test]
    fn removing_the_first_terminal_shifts_every_remaining_agent() {
        let mut slots = HashMap::from([(10, 0), (11, 1), (12, 2)]);
        assert_eq!(shift_agent_terminals_after_removal(&mut slots, 0), Some(10));
        assert_eq!(slots, HashMap::from([(11, 0), (12, 1)]));
    }

    #[test]
    fn status_summary_lists_non_zero_buckets_most_urgent_first() {
        let counts = AgentStatusCounts {
            working: 2,
            blocked: 1,
            total: 3,
            ..Default::default()
        };
        assert_eq!(agent_status_summary(counts), "Agents: 2 working · 1 blocked");

        let counts = AgentStatusCounts {
            idle: 1,
            done: 2,
            failed: 1,
            total: 4,
            ..Default::default()
        };
        assert_eq!(
            agent_status_summary(counts),
            "Agents: 1 failed · 1 idle · 2 done"
        );
    }

    #[test]
    fn status_summary_is_empty_without_agents() {
        assert_eq!(agent_status_summary(AgentStatusCounts::default()), "");
    }

    #[test]
    fn status_glyphs_mark_done_with_check_and_failed_with_cross() {
        assert_eq!(status_glyph(AgentStatus::Done), icons::CHECK);
        assert_eq!(status_glyph(AgentStatus::Failed), icons::ERROR);
        assert_eq!(status_glyph(AgentStatus::Working), "●");
        assert_eq!(status_glyph(AgentStatus::Blocked), "●");
    }

    #[test]
    fn workspace_name_is_the_folder_name() {
        assert_eq!(
            workspace_display_name(Path::new("/home/dev/fastide")),
            "fastide"
        );
    }

    fn agent(id: u64, workspace_id: u64) -> AgentSessionMeta {
        AgentSessionMeta {
            id,
            workspace_id,
            name: format!("agent {id}"),
            harness: AgentHarness::Pi,
            cwd: PathBuf::from("/proj"),
            status: AgentStatus::Idle,
        }
    }

    #[test]
    fn terminal_tabs_show_only_the_active_workspace_agents() {
        // Slots 1 and 3 belong to workspace 1's agents, slot 2 to workspace 2's, 0 and 4 are standalone.
        let agents = vec![agent(10, 1), agent(11, 1), agent(20, 2)];
        let slots = HashMap::from([(10, 1), (20, 2), (11, 3)]);
        assert_eq!(terminal_tab_slots(&slots, &agents, Some(1), 5), vec![1, 3]);
        assert_eq!(terminal_tab_slots(&slots, &agents, Some(2), 5), vec![2]);
        // A workspace with no agents lists no terminals, not even the standalone ones.
        assert!(terminal_tab_slots(&slots, &agents, Some(9), 5).is_empty());
    }

    #[test]
    fn terminal_tabs_without_an_active_workspace_show_standalone_terminals() {
        let agents = vec![agent(10, 1)];
        let slots = HashMap::from([(10, 1)]);
        assert_eq!(terminal_tab_slots(&slots, &agents, None, 3), vec![0, 2]);
    }

    #[test]
    fn terminal_tabs_skip_slots_past_the_end_of_the_terminal_list() {
        let agents = vec![agent(10, 1)];
        let stale = HashMap::from([(10, 5)]);
        assert!(terminal_tab_slots(&stale, &agents, Some(1), 2).is_empty());
    }

    #[test]
    fn agent_list_keeps_stable_order_across_workspaces() {
        let mut manager = AgentManagerState::new();
        let api = manager.create_workspace("api", PathBuf::from("/proj/api"));
        let front = manager.create_workspace("frontend", PathBuf::from("/proj/frontend"));
        let pi_api = manager.add_agent(api, AgentHarness::Pi, PathBuf::from("/proj/api"));
        let claude_front =
            manager.add_agent(front, AgentHarness::Claude, PathBuf::from("/proj/frontend"));
        let codex_api = manager.add_agent(api, AgentHarness::Codex, PathBuf::from("/proj/api"));
        // A plain Terminal in the same workspace never shows up in the Agents list.
        let _terminal = manager.add_agent(api, AgentHarness::Shell, PathBuf::from("/proj/api"));

        let ids = |order: Vec<&AgentSessionMeta>| order.iter().map(|a| a.id).collect::<Vec<_>>();
        // Switching workspaces or agents never reorders the list; creation order is preserved.
        assert_eq!(
            ids(agent_list_order(manager.agents(), Some(api))),
            vec![pi_api, claude_front, codex_api]
        );
        assert_eq!(
            ids(agent_list_order(manager.agents(), Some(front))),
            vec![pi_api, claude_front, codex_api]
        );
        assert_eq!(
            ids(agent_list_order(manager.agents(), None)),
            vec![pi_api, claude_front, codex_api]
        );
        // Plain Terminals are never listed as agents, in any selection state.
        assert!(agent_list_order(manager.agents(), Some(api))
            .iter()
            .all(|a| !a.harness.is_shell()));
    }

    #[test]
    fn default_agent_name_matches_what_add_agent_assigns() {
        let mut manager = AgentManagerState::new();
        let api = manager.create_workspace("api", PathBuf::from("/proj/api"));
        let front = manager.create_workspace("frontend", PathBuf::from("/proj/frontend"));
        assert_eq!(default_agent_name(manager.agents(), api, "Pi"), "Pi");
        let first = manager.add_agent(api, AgentHarness::Pi, PathBuf::from("/proj/api"));
        assert_eq!(manager.agents()[0].id, first);
        assert_eq!(manager.agents()[0].name, "Pi");
        // The next Pi in the same workspace is numbered; other workspaces start again at "Pi".
        assert_eq!(default_agent_name(manager.agents(), api, "Pi"), "Pi #2");
        assert_eq!(default_agent_name(manager.agents(), front, "Pi"), "Pi");
        manager.add_agent(api, AgentHarness::Pi, PathBuf::from("/proj/api"));
        assert_eq!(manager.agents()[1].name, "Pi #2");
        assert_eq!(default_agent_name(manager.agents(), api, "Pi"), "Pi #3");
    }

    #[test]
    fn renaming_an_agent_stores_the_trimmed_name_and_keeps_it_on_rejected_input() {
        let mut manager = AgentManagerState::new();
        let api = manager.create_workspace("api", PathBuf::from("/proj/api"));
        let id = manager.add_agent(api, AgentHarness::Pi, PathBuf::from("/proj/api"));
        assert_eq!(
            rename_agent_to(&mut manager, id, "  Backend fixer  "),
            Ok("Backend fixer".to_owned())
        );
        assert_eq!(manager.agents()[0].name, "Backend fixer");
        assert_eq!(
            rename_agent_to(&mut manager, id, "   "),
            Err("Agent name cannot be empty")
        );
        assert_eq!(manager.agents()[0].name, "Backend fixer");
        assert_eq!(
            rename_agent_to(&mut manager, 999, "Other"),
            Err("Agent no longer exists")
        );
        assert_eq!(manager.agents()[0].name, "Backend fixer");
    }

    #[test]
    fn workspace_names_are_trimmed_and_blank_names_are_rejected() {
        assert_eq!(
            validated_display_name("  backend  "),
            Some("backend".to_owned())
        );
        assert_eq!(validated_display_name("   "), None);
        assert_eq!(validated_display_name(""), None);
    }

    #[test]
    fn renaming_stores_the_trimmed_name_and_keeps_it_on_rejected_input() {
        let mut manager = AgentManagerState::new();
        let id = manager.create_workspace("api", PathBuf::from("/proj/api"));
        assert_eq!(
            rename_agent_workspace_to(&mut manager, id, "  Backend  "),
            Ok("Backend".to_owned())
        );
        assert_eq!(manager.workspaces()[0].name, "Backend");
        assert_eq!(
            rename_agent_workspace_to(&mut manager, id, "   "),
            Err("Workspace name cannot be empty")
        );
        assert_eq!(manager.workspaces()[0].name, "Backend");
        assert_eq!(
            rename_agent_workspace_to(&mut manager, 999, "Other"),
            Err("Workspace no longer exists")
        );
    }

    #[test]
    fn choosing_a_folder_creates_one_workspace_named_after_it() {
        let mut manager = AgentManagerState::new();
        assert!(add_agent_workspace_for_dir(
            &mut manager,
            PathBuf::from("/proj/api")
        ));
        assert_eq!(manager.workspaces().len(), 1);
        assert_eq!(manager.workspaces()[0].name, "api");
        assert_eq!(
            manager.active_workspace_id(),
            Some(manager.workspaces()[0].id)
        );
        // Choosing the same folder again reuses its workspace instead of duplicating it.
        assert!(!add_agent_workspace_for_dir(
            &mut manager,
            PathBuf::from("/proj/api")
        ));
        assert_eq!(manager.workspaces().len(), 1);
    }

    #[test]
    fn truncate_middle_keeps_both_ends_within_limit() {
        assert_eq!(truncate_middle("short", 10), "short");
        assert_eq!(truncate_middle("abcdefghij", 5), "ab…ij");
        assert_eq!(truncate_middle("áéíóúñ", 4), "áé…ñ");
    }

    #[test]
    fn build_agent_web_snapshot_maps_workspaces_and_agents() {
        let mut manager = AgentManagerState::new();
        let ws_id = manager.create_workspace("api", PathBuf::from("/proj/api"));
        let agent_id = manager.add_agent(ws_id, AgentHarness::Pi, PathBuf::from("/proj/api"));
        manager.update_status(agent_id, AgentStatus::Blocked);

        let snap = build_agent_web_snapshot(&manager, &HashMap::new(), &[], Vec::new(), None, &[]);
        assert_eq!(snap.active_workspace_id, Some(ws_id));
        assert_eq!(snap.active_agent_id, Some(agent_id));
        assert_eq!(snap.workspaces.len(), 1);
        assert_eq!(snap.workspaces[0].name, "api");
        assert_eq!(snap.agents.len(), 1);
        assert_eq!(snap.agents[0].id, agent_id);
        assert_eq!(snap.agents[0].harness_key, "pi");
        assert_eq!(snap.agents[0].harness_badge, "PI");
        assert_eq!(snap.agents[0].status_key, "blocked");
        assert!(snap.agents[0].needs_attention);
        assert!(!snap.agents[0].alive);
        assert!(snap.agents[0].screen.is_none());
    }

    #[test]
    fn build_agent_web_snapshot_adds_open_roots_and_editors_without_duplicates() {
        let mut manager = AgentManagerState::new();
        manager.create_workspace("api", PathBuf::from("/proj/api"));
        let roots = [PathBuf::from("/proj/api"), PathBuf::from("/proj/web")];
        let editor = WebEditorTab {
            id: 7,
            title: "lib.rs".to_owned(),
            path: Some("/proj/web/src/lib.rs".to_owned()),
            relative_path: Some("src/lib.rs".to_owned()),
            dirty: true,
            read_only: false,
            language: "Rust".to_owned(),
            line_count: 3,
            cursor_line: 2,
            cursor_col: 4,
            content_version: 9,
        };

        let snap = build_agent_web_snapshot(
            &manager,
            &HashMap::new(),
            &[],
            vec![editor.clone()],
            Some(7),
            &roots,
        );

        // The `/proj/api` root is already an agent workspace; only `/proj/web` is added.
        assert_eq!(snap.workspaces.len(), 2);
        assert_eq!(snap.workspaces[1].id, WEB_ROOT_WORKSPACE_ID_BASE + 1);
        assert_eq!(snap.workspaces[1].name, "web");
        assert_eq!(snap.workspaces[1].cwd, "/proj/web");
        assert_eq!(snap.editors, vec![editor]);
        assert_eq!(snap.active_editor_id, Some(7));
    }

    #[test]
    fn web_relative_path_uses_deepest_matching_root() {
        let roots = [PathBuf::from("/proj"), PathBuf::from("/proj/web")];
        assert_eq!(
            web_relative_path(Path::new("/proj/web/src/a.ts"), &roots).as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(web_relative_path(Path::new("/other/a.ts"), &roots), None);
    }

    #[test]
    fn truncate_to_char_boundary_never_splits_a_utf8_sequence() {
        assert_eq!(
            truncate_to_char_boundary("abc".to_owned(), 10),
            ("abc".to_owned(), false)
        );
        // "é" is two bytes; cutting at byte 1 must back off to byte 0.
        assert_eq!(
            truncate_to_char_boundary("éa".to_owned(), 1),
            (String::new(), true)
        );
        assert_eq!(
            truncate_to_char_boundary("aé".to_owned(), 2),
            ("a".to_owned(), true)
        );
    }
}
