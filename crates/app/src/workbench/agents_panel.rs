//! Agents sidebar backed by `herdr` (with process-table fallback) and terminal integration.
//!
//! Agents are terminal-native tools (`pi`, `opencode`, `agy`, etc.), so selecting an agent
//! opens/attaches to it inside the integrated terminal (`herdr agent attach <pane_id>`),
//! and "Open Herdr" launches the full `herdr` TUI directly in the integrated terminal.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    div, px, rgb, Context, CursorStyle, Div, Hsla, InteractiveElement, KeyDownEvent, MouseButton,
    ParentElement, Stateful, StatefulInteractiveElement, Styled, Window,
};
use workspace::{
    herdr_attach_command, herdr_terminal_attach_command, AgentHarness, HerdrAgent,
    HerdrAgentStatus, HerdrSnapshot, RunningAgent,
};

use super::text_input::{TextInputOutcome, TextInputState};
use super::{LeftPanel, Workbench, TABS_BAR_HEIGHT};
use crate::icons;
use crate::theme::hsla;

/// Delay before the post-launch rescan so a newly started agent appears in the list.
const AGENT_LAUNCH_SETTLE: Duration = Duration::from_millis(1500);
/// Maximum characters shown for a working directory or command line in the sidebar.
const AGENT_DETAIL_CHARS: usize = 38;
/// Interval of the silent Herdr rescan while the Agents panel is visible.
pub(super) const AGENTS_AUTO_REFRESH_MS: u64 = 5_000;

/// Bytes written to the PTY to start a command with the platform line terminator.
pub(super) fn command_input(command: &str, windows: bool) -> String {
    let eol = if windows { "\r\n" } else { "\n" };
    format!("{command}{eol}")
}

/// Bytes written to the PTY to start a harness.
pub(super) fn launch_input(harness: AgentHarness, windows: bool) -> String {
    command_input(harness.launch_command(), windows)
}

/// Drops the slot for a closed terminal and shifts every later slot down by one,
/// mirroring `Vec::remove` on the terminal list.
pub(super) fn shift_agent_terminals_after_removal(
    slots: &mut HashMap<usize, AgentHarness>,
    removed: usize,
) {
    slots.remove(&removed);
    let shifted: Vec<(usize, AgentHarness)> = slots
        .drain()
        .map(|(idx, harness)| (if idx > removed { idx - 1 } else { idx }, harness))
        .collect();
    slots.extend(shifted);
}

/// Drops closed terminal slots from `herdr_pane_terminals` and `herdr_tui_terminal`,
/// shifting every higher slot index down by one to mirror `Vec::remove`.
pub(super) fn shift_herdr_terminals_after_removal(
    pane_slots: &mut HashMap<String, usize>,
    tui_slot: &mut Option<usize>,
    removed: usize,
) {
    pane_slots.retain(|_, slot| *slot != removed);
    for slot in pane_slots.values_mut() {
        if *slot > removed {
            *slot -= 1;
        }
    }
    if let Some(slot) = *tui_slot {
        if slot == removed {
            *tui_slot = None;
        } else if slot > removed {
            *tui_slot = Some(slot - 1);
        }
    }
}

/// Lowest live terminal slot that was launched for `harness`, if any.
pub(super) fn find_agent_terminal(
    slots: &HashMap<usize, AgentHarness>,
    harness: AgentHarness,
    terminal_count: usize,
) -> Option<usize> {
    slots
        .iter()
        .filter(|(idx, h)| **idx < terminal_count && **h == harness)
        .map(|(idx, _)| *idx)
        .min()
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

/// Working directory when reported, otherwise the command line.
pub(super) fn agent_location_text(
    cwd: Option<&Path>,
    command_line: &str,
    max_chars: usize,
) -> String {
    let text = match cwd {
        Some(cwd) => cwd.display().to_string(),
        None => command_line.to_owned(),
    };
    truncate_middle(&text, max_chars)
}

/// Color matching Herdr's lifecycle status semantics.
pub(super) fn herdr_status_color(status: HerdrAgentStatus) -> Hsla {
    match status {
        HerdrAgentStatus::Working => Hsla::from(rgb(0x4fc1ff)),
        HerdrAgentStatus::Blocked => Hsla::from(rgb(0xffb86c)),
        HerdrAgentStatus::Done => Hsla::from(rgb(0x89d185)),
        HerdrAgentStatus::Idle => Hsla::from(rgb(0x9cdcfe)),
        HerdrAgentStatus::Unknown => Hsla::from(rgb(0x858585)),
    }
}

/// Short badge text for any Herdr agent kind.
pub(super) fn herdr_kind_badge(kind: &str) -> String {
    match kind.to_ascii_lowercase().as_str() {
        "pi" => "PI".to_string(),
        "opencode" => "OC".to_string(),
        "agy" => "AGY".to_string(),
        "claude" => "CL".to_string(),
        "codex" => "CX".to_string(),
        "gemini" => "GM".to_string(),
        other => other.chars().take(3).collect::<String>().to_ascii_uppercase(),
    }
}

/// Status line shown above the agent list.
pub(super) fn herdr_list_status(loading: bool, snapshot: &HerdrSnapshot, fallback_count: usize) -> String {
    if loading {
        return "Syncing with herdr…".to_owned();
    }
    if snapshot.available {
        return match snapshot.agents.len() {
            0 => "herdr connected · 0 agents".to_owned(),
            1 => "herdr connected · 1 agent".to_owned(),
            n => format!("herdr connected · {n} agents"),
        };
    }
    let reason = snapshot.error.as_deref().unwrap_or("herdr unavailable");
    if fallback_count > 0 {
        format!("{reason} · {fallback_count} local")
    } else {
        reason.to_owned()
    }
}

/// `#<number> <label>` of the Herdr workspace that owns an agent, if it is in the snapshot.
pub(super) fn herdr_workspace_context(snapshot: &HerdrSnapshot, workspace_id: &str) -> Option<String> {
    snapshot
        .workspaces
        .iter()
        .find(|w| w.workspace_id == workspace_id)
        .map(|w| format!("#{} {}", w.number, w.label))
}

/// Title and hint for the fallback card shown when Herdr is unavailable.
/// Distinguishes a missing `herdr` binary from an inactive session and shows other errors verbatim.
pub(super) fn herdr_unavailable_card(error: Option<&str>) -> (String, String) {
    const START_HINT: &str = "Click \"Herdr\" above to start herdr inside the terminal.";
    match error {
        None => ("Herdr session not active".to_owned(), START_HINT.to_owned()),
        Some(err) if err.to_ascii_lowercase().contains("not found") => (
            "Herdr binary not found".to_owned(),
            format!("{err}. Install herdr and make sure it is on PATH."),
        ),
        Some(err) if err.to_ascii_lowercase().contains("not running") => (
            "Herdr session not active".to_owned(),
            START_HINT.to_owned(),
        ),
        Some(err) => ("Herdr unavailable".to_owned(), err.to_owned()),
    }
}

/// Locally launched terminal slots (`+ Pi`, `+ OpenCode`, `+ Agy`) that are still open, in tab order.
pub(super) fn live_local_agents(
    slots: &HashMap<usize, AgentHarness>,
    terminal_count: usize,
) -> Vec<(usize, AgentHarness)> {
    let mut live: Vec<(usize, AgentHarness)> = slots
        .iter()
        .filter(|(idx, _)| **idx < terminal_count)
        .map(|(idx, harness)| (*idx, *harness))
        .collect();
    live.sort_by_key(|(idx, _)| *idx);
    live
}

impl Workbench {
    /// Shows the Agents sidebar and refreshes the live `herdr` snapshot.
    pub(super) fn show_agents_panel(&mut self, cx: &mut Context<Self>) {
        self.left_panel = LeftPanel::Agents;
        self.left_open = true;
        self.refresh_agents(cx);
    }

    /// Queries `herdr` (and falls back to local process detection if `herdr` is unavailable)
    /// on the background executor. Generation-guarded so older scans never overwrite newer ones.
    pub(super) fn refresh_agents(&mut self, cx: &mut Context<Self>) {
        self.start_agents_scan(true, cx);
    }

    /// Periodic rescan driven by the workbench poll loop: only while the Agents panel is visible,
    /// and silent (no "Syncing" flicker) so the list simply updates in place.
    pub(super) fn poll_agents_if_visible(&mut self, cx: &mut Context<Self>) {
        if self.left_open && self.left_panel == LeftPanel::Agents {
            self.start_agents_scan(false, cx);
        }
    }

    fn start_agents_scan(&mut self, show_loading: bool, cx: &mut Context<Self>) {
        self.agents_refresh_gen = self.agents_refresh_gen.wrapping_add(1);
        let generation = self.agents_refresh_gen;
        let roots: Vec<PathBuf> = self
            .file_tree
            .as_ref()
            .map(|t| t.roots().to_vec())
            .unwrap_or_default();
        if show_loading {
            self.agents_loading = true;
            cx.notify();
        }

        cx.spawn(async move |this, cx| {
            let (snapshot, fallback) = cx
                .background_executor()
                .spawn(async move {
                    let snapshot = workspace::fetch_herdr_snapshot(&roots);
                    let fallback = if snapshot.available {
                        Vec::new()
                    } else {
                        workspace::detect_running_agents(&roots)
                    };
                    (snapshot, fallback)
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                if this.agents_refresh_gen != generation {
                    return;
                }
                this.herdr_snapshot = snapshot;
                this.running_agents = fallback;
                this.agents_loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens a fresh integrated terminal tab and executes `command` inside it.
    fn run_command_in_terminal(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let before = self.terminals.len();
        self.spawn_terminal_tab(window, cx);
        if self.terminals.len() <= before {
            return None;
        }
        let slot = self.active_terminal;
        let input = command_input(command, cfg!(windows));
        if let Some(term) = self.terminals.get_mut(slot) {
            let _ = term.write_input(input.as_bytes());
        }
        self.focus_terminal(window, cx);
        Some(slot)
    }

    /// Switches the active Herdr workspace via `herdr workspace focus <workspace_id>`
    /// and shows that workspace's tabs right below `WORKSPACES` (while keeping all running agents visible).
    pub(super) fn select_herdr_workspace(
        &mut self,
        workspace_id: String,
        label: String,
        cx: &mut Context<Self>,
    ) {
        self.selected_herdr_workspace = Some(workspace_id.clone());
        self.notice = Some(format!("Herdr workspace: {label}"));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let ws_id = workspace_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { workspace::focus_herdr_workspace(&ws_id) })
                .await;

            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.refresh_agents(cx),
                    Err(err) => {
                        this.notice = Some(err);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Focuses a Herdr tab and attaches directly to its pure terminal (`herdr terminal attach <id>`)
    /// without showing the Herdr TUI chrome.
    pub(super) fn open_herdr_tab(
        &mut self,
        tab_id: String,
        title: String,
        terminal_id: Option<String>,
        pane_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id_bg = tab_id.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { workspace::focus_herdr_tab(&id_bg) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(err) = res {
                    this.notice = Some(err);
                } else {
                    this.refresh_agents(cx);
                }
                cx.notify();
            });
        })
        .detach();

        if let Some(tid) = terminal_id {
            self.attach_herdr_terminal(tid, pane_id, title, window, cx);
        } else if let Some(pid) = pane_id {
            self.attach_herdr_agent(pid, None, title, window, cx);
        }
    }

    /// Starts the inline prompt to create a named Herdr workspace.
    pub(super) fn start_new_herdr_workspace_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.herdr_tab_prompt = None;
        self.herdr_ws_prompt = Some(TextInputState::new());
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Starts the inline prompt to create a named Herdr tab inside `workspace_id`.
    pub(super) fn start_new_herdr_tab_prompt(
        &mut self,
        workspace_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.herdr_ws_prompt = None;
        self.herdr_tab_prompt = Some((workspace_id, TextInputState::new()));
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Handles keyboard input for the inline Herdr workspace / tab creation prompts.
    pub(super) fn handle_herdr_prompt_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prompt) = self.herdr_ws_prompt.as_mut() {
            match prompt.handle_key(event, cx) {
                TextInputOutcome::Escape => {
                    self.herdr_ws_prompt = None;
                    cx.notify();
                }
                TextInputOutcome::Enter | TextInputOutcome::EnterBackward => {
                    let label = self
                        .herdr_ws_prompt
                        .take()
                        .map(|p| p.as_str().trim().to_string())
                        .filter(|s| !s.is_empty());
                    self.new_herdr_workspace(label, cx);
                }
                TextInputOutcome::Changed | TextInputOutcome::Handled => cx.notify(),
                TextInputOutcome::Tab | TextInputOutcome::Ignored => {}
            }
            return;
        }
        if let Some((_, prompt)) = self.herdr_tab_prompt.as_mut() {
            match prompt.handle_key(event, cx) {
                TextInputOutcome::Escape => {
                    self.herdr_tab_prompt = None;
                    cx.notify();
                }
                TextInputOutcome::Enter | TextInputOutcome::EnterBackward => {
                    if let Some((ws_id, p)) = self.herdr_tab_prompt.take() {
                        let label = Some(p.as_str().trim().to_string()).filter(|s| !s.is_empty());
                        self.new_herdr_tab_in_workspace(ws_id, label, cx);
                        let _ = window;
                    }
                }
                TextInputOutcome::Changed | TextInputOutcome::Handled => cx.notify(),
                TextInputOutcome::Tab | TextInputOutcome::Ignored => {}
            }
        }
    }

    /// Creates a new Herdr workspace (defaults to the current project root) and refreshes.
    pub(super) fn new_herdr_workspace(&mut self, label: Option<String>, cx: &mut Context<Self>) {
        let root = self
            .file_tree
            .as_ref()
            .and_then(|t| t.roots().first().cloned());
        self.notice = Some("Creating herdr workspace…".to_string());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    workspace::create_herdr_workspace(root.as_deref(), label.as_deref())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        this.selected_herdr_workspace = None;
                        this.notice = Some("Created herdr workspace".to_string());
                        this.refresh_agents(cx);
                    }
                    Err(err) => {
                        this.notice = Some(err);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Closes a Herdr workspace AND kills every fastIde integrated terminal attached to it.
    pub(super) fn delete_herdr_workspace(
        &mut self,
        workspace_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_herdr_workspace.as_deref() == Some(workspace_id.as_str()) {
            self.selected_herdr_workspace = None;
        }
        // Collect all fastIde terminal slots associated with tabs/agents in this workspace.
        let mut keys_to_close: Vec<String> = Vec::new();
        for tab in &self.herdr_snapshot.tabs {
            if tab.workspace_id == workspace_id {
                if let Some(tid) = &tab.terminal_id {
                    keys_to_close.push(tid.clone());
                }
                if let Some(pid) = &tab.pane_id {
                    keys_to_close.push(pid.clone());
                }
            }
        }
        for agent in &self.herdr_snapshot.agents {
            if agent.workspace_id == workspace_id {
                if let Some(tid) = &agent.terminal_id {
                    keys_to_close.push(tid.clone());
                }
                keys_to_close.push(agent.pane_id.clone());
            }
        }
        let mut slots: Vec<usize> = keys_to_close
            .iter()
            .filter_map(|k| self.herdr_pane_terminals.get(k).copied())
            .collect();
        slots.sort_unstable();
        slots.dedup();
        for slot in slots.into_iter().rev() {
            self.kill_terminal(slot, window, cx);
        }

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { workspace::close_herdr_workspace(&workspace_id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        this.notice = Some("Closed herdr workspace".to_string());
                        this.refresh_agents(cx);
                    }
                    Err(err) => {
                        this.notice = Some(err);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Closes a Herdr tab AND kills its matching fastIde integrated terminal if open.
    pub(super) fn delete_herdr_tab(
        &mut self,
        tab_id: String,
        terminal_id: Option<String>,
        pane_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let slot = terminal_id
            .as_deref()
            .and_then(|tid| self.herdr_pane_terminals.get(tid).copied())
            .or_else(|| {
                pane_id
                    .as_deref()
                    .and_then(|pid| self.herdr_pane_terminals.get(pid).copied())
            });
        if let Some(slot) = slot {
            self.kill_terminal(slot, window, cx);
        }

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { workspace::close_herdr_tab(&tab_id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        this.notice = Some("Closed herdr tab".to_string());
                        this.refresh_agents(cx);
                    }
                    Err(err) => {
                        this.notice = Some(err);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Attaches directly to any Herdr terminal (`herdr terminal attach <terminal_id>`) —
    /// showing ONLY the pure terminal (no Herdr TUI chrome) and reusing any already-open tab!
    pub(super) fn attach_herdr_terminal(
        &mut self,
        terminal_id: String,
        pane_id: Option<String>,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cmd) = herdr_terminal_attach_command(&terminal_id) else {
            self.notice = Some(format!("Invalid herdr terminal id: {terminal_id}"));
            cx.notify();
            return;
        };
        if let Some(pid) = pane_id {
            self.selected_herdr_pane = Some(pid);
        }
        self.left_maximized = false;
        self.right_maximized = false;
        self.terminal_maximized = true;

        if let Some(&slot) = self.herdr_pane_terminals.get(&terminal_id) {
            if slot < self.terminals.len() {
                self.active_terminal = slot;
                self.terminal_open = true;
                self.focus_terminal(window, cx);
                self.sync_terminal_sizes(window);
                self.notice = Some(format!("Focused {title}"));
                cx.notify();
                return;
            }
            self.herdr_pane_terminals.remove(&terminal_id);
        }

        if let Some(slot) = self.run_command_in_terminal(&cmd, window, cx) {
            self.herdr_pane_terminals.insert(terminal_id, slot);
            self.sync_terminal_sizes(window);
            self.notice = Some(format!("Attached to {title}"));
        }
        cx.notify();
    }

    /// Attaches an integrated terminal tab to a live Herdr agent (pure terminal, no Herdr chrome),
    /// reusing the existing terminal tab if this agent is already open!
    pub(super) fn attach_herdr_agent(
        &mut self,
        pane_id: String,
        terminal_id: Option<String>,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tid) = terminal_id {
            self.attach_herdr_terminal(tid, Some(pane_id), title, window, cx);
            return;
        }
        let Some(cmd) = herdr_attach_command(&pane_id) else {
            self.notice = Some(format!("Invalid herdr pane id: {pane_id}"));
            cx.notify();
            return;
        };
        self.selected_herdr_pane = Some(pane_id.clone());
        self.left_maximized = false;
        self.right_maximized = false;
        self.terminal_maximized = true;

        if let Some(&slot) = self.herdr_pane_terminals.get(&pane_id) {
            if slot < self.terminals.len() {
                self.active_terminal = slot;
                self.terminal_open = true;
                self.focus_terminal(window, cx);
                self.sync_terminal_sizes(window);
                self.notice = Some(format!("Focused {title} ({pane_id})"));
                cx.notify();
                return;
            }
            self.herdr_pane_terminals.remove(&pane_id);
        }

        if let Some(slot) = self.run_command_in_terminal(&cmd, window, cx) {
            self.herdr_pane_terminals.insert(pane_id.clone(), slot);
            self.sync_terminal_sizes(window);
            self.notice = Some(format!("Attached to {title} ({pane_id}) in terminal"));
        }
        cx.notify();
    }

    /// Starts `harness` (`pi`, `opencode`, `agy`) in a new integrated terminal tab (expanded to full height).
    pub(super) fn launch_agent(
        &mut self,
        harness: AgentHarness,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preferred_agent_harness = harness;
        self.left_maximized = false;
        self.right_maximized = false;
        self.terminal_maximized = true;
        let before = self.terminals.len();
        self.spawn_terminal_tab(window, cx);
        if self.terminals.len() > before {
            let slot = self.active_terminal;
            let cmd = launch_input(harness, cfg!(windows));
            if let Some(term) = self.terminals.get_mut(slot) {
                let _ = term.write_input(cmd.as_bytes());
            }
            self.agent_terminals.insert(slot, harness);
            self.sync_terminal_sizes(window);
            self.notice = Some(format!("Launched {} in terminal", harness.display_name()));
            self.focus_terminal(window, cx);
            self.schedule_agents_rescan(cx);
        }
        cx.notify();
    }

    /// Focuses an open integrated terminal tab and brings the terminal area forward.
    pub(super) fn focus_terminal_slot(
        &mut self,
        slot: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    /// Starts the full `herdr` TUI in a dedicated terminal tab, or focuses it if already open.
    pub(super) fn launch_herdr_tui(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(slot) = self.herdr_tui_terminal {
            if slot < self.terminals.len() {
                self.focus_terminal_slot(slot, window, cx);
                self.notice = Some("Focused herdr".to_string());
                return;
            }
            self.herdr_tui_terminal = None;
        }
        self.left_maximized = false;
        self.right_maximized = false;
        self.terminal_maximized = true;
        if let Some(slot) = self.run_command_in_terminal(workspace::herdr_launch_command(), window, cx)
        {
            self.herdr_tui_terminal = Some(slot);
            self.sync_terminal_sizes(window);
            self.notice = Some("Started herdr in terminal".to_string());
            self.schedule_agents_rescan(cx);
        }
        cx.notify();
    }

    /// `Herdr` launcher button; highlighted while the herdr TUI terminal is open.
    pub(super) fn herdr_launch_button(&self, id: &'static str, cx: &Context<Self>) -> Stateful<Div> {
        let t = &self.theme;
        let active = self
            .herdr_tui_terminal
            .is_some_and(|slot| slot < self.terminals.len());
        div()
            .id(id)
            .px(px(6.0))
            .py(px(5.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::PointingHand)
            .bg(if active {
                hsla(t.palette_selected_bg)
            } else {
                hsla(t.palette_input_bg)
            })
            .border_1()
            .border_color(if active {
                hsla(t.tab_active_top_border)
            } else {
                hsla(t.panel_border)
            })
            .text_size(px(11.0))
            .text_color(hsla(t.tab_active_fg))
            .hover(|s| s.bg(hsla(t.palette_selected_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, w, cx| this.launch_herdr_tui(w, cx)),
            )
            .child("Herdr")
    }

    fn schedule_agents_rescan(&mut self, cx: &mut Context<Self>) {
        self.refresh_agents(cx);
        let gen = self.agents_refresh_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AGENT_LAUNCH_SETTLE).await;
            let _ = this.update(cx, |this, cx| {
                if this.agents_refresh_gen == gen {
                    this.refresh_agents(cx);
                }
            });
        })
        .detach();
    }

    /// Selects a fallback local process row and focuses its terminal if one was launched from fastIde.
    pub(super) fn select_agent(
        &mut self,
        pid: u32,
        harness: AgentHarness,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_agent_pid = Some(pid);
        self.preferred_agent_harness = harness;
        if let Some(slot) = find_agent_terminal(&self.agent_terminals, harness, self.terminals.len())
        {
            self.active_terminal = slot;
            self.terminal_open = true;
            self.focus_terminal(window, cx);
            self.notice = Some(format!(
                "Focused {} terminal (PID {pid})",
                harness.display_name()
            ));
        } else {
            self.notice = Some(format!("Selected {} (PID {pid})", harness.display_name()));
        }
        cx.notify();
    }

    /// Returns the currently selected Herdr workspace ID, falling back to Herdr's focused workspace.
    pub(super) fn active_herdr_workspace_id(&self) -> Option<&str> {
        self.selected_herdr_workspace
            .as_deref()
            .or_else(|| {
                self.herdr_snapshot
                    .workspaces
                    .iter()
                    .find(|w| w.focused)
                    .map(|w| w.workspace_id.as_str())
            })
            .or_else(|| {
                self.herdr_snapshot
                    .workspaces
                    .first()
                    .map(|w| w.workspace_id.as_str())
            })
    }

    /// Creates a new tab in the selected Herdr workspace and refreshes the snapshot
    /// (without launching Herdr's own TUI chrome).
    pub(super) fn new_herdr_tab_in_workspace(
        &mut self,
        workspace_id: String,
        label: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let ws_bg = workspace_id.clone();
        self.notice = Some("Creating tab in herdr workspace…".to_string());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { workspace::create_herdr_tab(&ws_bg, label.as_deref()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        this.notice = Some("Created tab in herdr workspace".to_string());
                        this.refresh_agents(cx);
                    }
                    Err(err) => {
                        this.notice = Some(err);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Top tab bar shown in the central area while in Agents mode: renders ALL tabs of the
    /// Herdr workspace selected in the left sidebar (absorbing Herdr's tab bar into fastIde).
    pub(super) fn render_herdr_tabs_bar(&self, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let active_ws_id = self.active_herdr_workspace_id();
        let ws_label = active_ws_id
            .and_then(|id| {
                self.herdr_snapshot
                    .workspaces
                    .iter()
                    .find(|w| w.workspace_id == id)
                    .map(|w| format!("#{} {}", w.number, w.label))
            })
            .unwrap_or_else(|| "Herdr".to_string());

        let ws_tabs: Vec<&workspace::HerdrTab> = match active_ws_id {
            Some(ws_id) => self
                .herdr_snapshot
                .tabs
                .iter()
                .filter(|tab| tab.workspace_id == ws_id)
                .collect(),
            None => Vec::new(),
        };

        let mut strip = div()
            .id("herdr-tabs-strip")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .overflow_x_scroll()
            .child(
                div()
                    .h_full()
                    .flex_shrink_0()
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .bg(hsla(t.sidebar_bg))
                    .border_r_1()
                    .border_color(hsla(t.panel_border))
                    .text_size(px(11.0))
                    .text_color(hsla(t.tab_active_fg))
                    .child(ws_label),
            );

        if !self.herdr_snapshot.available {
            strip = strip.child(
                div()
                    .px(px(12.0))
                    .text_size(px(12.0))
                    .text_color(hsla(t.muted_fg))
                    .child("Herdr not active — click \"Herdr\" or a harness to start in terminal"),
            );
        } else if ws_tabs.is_empty() {
            strip = strip.child(
                div()
                    .px(px(12.0))
                    .text_size(px(12.0))
                    .text_color(hsla(t.muted_fg))
                    .child("No tabs in this workspace"),
            );
        } else {
            for (idx, tab) in ws_tabs.iter().enumerate() {
                let is_active = tab.focused
                    || (tab.pane_id.is_some() && tab.pane_id == self.selected_herdr_pane);
                let st_col = herdr_status_color(tab.agent_status);
                let tab_id = tab.tab_id.clone();
                let tab_id_close = tab.tab_id.clone();
                let tab_title = tab.title.clone();
                let term_id = tab.terminal_id.clone();
                let term_id_close = tab.terminal_id.clone();
                let pane_id = tab.pane_id.clone();
                let pane_id_close = tab.pane_id.clone();

                let mut pill = div()
                    .id(("herdr-top-tab", idx))
                    .h_full()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor(CursorStyle::PointingHand)
                    .bg(if is_active {
                        hsla(t.tab_active_bg)
                    } else {
                        hsla(t.tab_inactive_bg)
                    })
                    .text_color(if is_active {
                        hsla(t.tab_active_fg)
                    } else {
                        hsla(t.tab_inactive_fg)
                    })
                    .border_t_2()
                    .border_color(if is_active {
                        hsla(t.tab_active_top_border)
                    } else {
                        hsla(t.tab_inactive_bg)
                    })
                    .border_r_1()
                    .text_size(px(12.0))
                    .hover(|s| s.bg(hsla(t.current_line_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| {
                            this.open_herdr_tab(
                                tab_id.clone(),
                                tab_title.clone(),
                                term_id.clone(),
                                pane_id.clone(),
                                w,
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(st_col)
                            .child(tab.agent_status.icon()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(hsla(t.muted_fg))
                            .child(format!("{}.", tab.number)),
                    )
                    .child(truncate_middle(&tab.title, 26));

                if let Some(kind) = &tab.agent {
                    pill = pill.child(
                        div()
                            .px(px(4.0))
                            .bg(hsla(t.palette_input_bg))
                            .text_size(px(9.0))
                            .text_color(hsla(t.tab_active_fg))
                            .child(herdr_kind_badge(kind)),
                    );
                }
                pill = pill.child(
                    div()
                        .id(("herdr-top-tab-close", idx))
                        .px(px(3.0))
                        .text_size(px(11.0))
                        .text_color(hsla(t.muted_fg))
                        .hover(|s| s.text_color(hsla(t.tab_active_fg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, w, cx| {
                                cx.stop_propagation();
                                this.delete_herdr_tab(
                                    tab_id_close.clone(),
                                    term_id_close.clone(),
                                    pane_id_close.clone(),
                                    w,
                                    cx,
                                );
                            }),
                        )
                        .child(icons::icon(icons::CLOSE, 11.0)),
                );
                strip = strip.child(pill);
            }
        }

        let mut bar = div()
            .h(px(TABS_BAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .bg(hsla(t.tabs_bg))
            .border_b_1()
            .border_color(hsla(t.panel_border))
            .overflow_hidden()
            .child(strip);

        if let Some((_, prompt)) = &self.herdr_tab_prompt {
            bar = bar.child(
                div()
                    .w(px(200.0))
                    .mx(px(6.0))
                    .px(px(6.0))
                    .py(px(3.0))
                    .bg(hsla(t.palette_input_bg))
                    .border_1()
                    .border_color(hsla(t.tab_active_top_border))
                    .text_size(px(11.0))
                    .child(prompt.render_inline(
                        true,
                        "Tab name (Enter)…",
                        hsla(t.editor_fg),
                        hsla(t.muted_fg),
                        hsla(t.selection_bg),
                        hsla(t.tab_active_top_border),
                    )),
            );
        }

        if let Some(ws_id) = active_ws_id.map(ToString::to_string) {
            bar = bar.child(
                div()
                    .id("herdr-top-tab-new")
                    .h_full()
                    .px(px(10.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .cursor(CursorStyle::PointingHand)
                    .text_color(hsla(t.sidebar_fg))
                    .hover(|s| s.bg(hsla(t.current_line_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| {
                            this.start_new_herdr_tab_prompt(ws_id.clone(), w, cx);
                        }),
                    )
                    .child(icons::icon(icons::ADD, 14.0)),
            );
        }

        bar
    }

    /// Left sidebar view for `LeftPanel::Agents`, replicating Herdr's workspaces & agents view.
    pub(super) fn render_agents_sidebar(&self, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let max_icon = if self.left_maximized { "⤓" } else { "⤢" };

        let header = div()
            .h(px(TABS_BAR_HEIGHT))
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .border_b_1()
            .border_color(hsla(t.panel_border))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(hsla(t.sidebar_header_fg))
                    .child("AGENTS · HERDR"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("agents-refresh")
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .text_color(hsla(t.sidebar_fg))
                            .hover(|s| s.bg(hsla(t.palette_selected_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, _w, cx| this.refresh_agents(cx)),
                            )
                            .child(icons::icon(icons::REFRESH, 14.0)),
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
                            .text_color(hsla(t.sidebar_fg))
                            .hover(|s| s.bg(hsla(t.palette_selected_bg)))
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
                            .child(max_icon),
                    ),
            );

        // Quick-launch harness bar (opens inside the integrated terminal)
        let mut launchers = div()
            .px(px(10.0))
            .py(px(8.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(6.0))
            .flex_shrink_0()
            .border_b_1()
            .border_color(hsla(t.panel_border));

        launchers = launchers.child(self.herdr_launch_button("agent-launch-herdr", cx).flex_1());

        for (idx, &harness) in AgentHarness::ALL.iter().enumerate() {
            let preferred = harness == self.preferred_agent_harness;
            launchers = launchers.child(
                div()
                    .id(("agent-launch", idx))
                    .flex_1()
                    .px(px(6.0))
                    .py(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .cursor(CursorStyle::PointingHand)
                    .bg(if preferred {
                        hsla(t.palette_selected_bg)
                    } else {
                        hsla(t.palette_input_bg)
                    })
                    .border_1()
                    .border_color(if preferred {
                        hsla(t.tab_active_top_border)
                    } else {
                        hsla(t.panel_border)
                    })
                    .text_size(px(11.0))
                    .text_color(hsla(t.tab_active_fg))
                    .hover(|s| s.bg(hsla(t.palette_selected_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| this.launch_agent(harness, w, cx)),
                    )
                    .child(format!("+ {}", harness.display_name())),
            );
        }

        let status_row = div()
            .px(px(12.0))
            .py(px(6.0))
            .flex_shrink_0()
            .text_size(px(11.0))
            .text_color(hsla(t.muted_fg))
            .child(herdr_list_status(
                self.agents_loading,
                &self.herdr_snapshot,
                self.running_agents.len(),
            ));

        let mut list = div()
            .id("agents-list")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_y_scroll();

        if self.herdr_snapshot.available {
            // Replicate Herdr workspaces summary with + create and × close controls
            list = list.child(
                div()
                    .px(px(12.0))
                    .pt(px(4.0))
                    .pb(px(3.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(hsla(t.muted_fg))
                            .child(format!("WORKSPACES ({})", self.herdr_snapshot.workspaces.len())),
                    )
                    .child(
                        div()
                            .id("herdr-ws-new")
                            .px(px(4.0))
                            .cursor(CursorStyle::PointingHand)
                            .text_color(hsla(t.sidebar_fg))
                            .hover(|s| s.bg(hsla(t.palette_selected_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, w, cx| {
                                    this.start_new_herdr_workspace_prompt(w, cx)
                                }),
                            )
                            .child(icons::icon(icons::ADD, 12.0)),
                    ),
            );
            if let Some(prompt) = &self.herdr_ws_prompt {
                list = list.child(
                    div()
                        .mx(px(10.0))
                        .mb(px(4.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .bg(hsla(t.palette_input_bg))
                        .border_1()
                        .border_color(hsla(t.tab_active_top_border))
                        .text_size(px(11.0))
                        .child(prompt.render_inline(
                            true,
                            "Workspace name (Enter)…",
                            hsla(t.editor_fg),
                            hsla(t.muted_fg),
                            hsla(t.selection_bg),
                            hsla(t.tab_active_top_border),
                        )),
                );
            }
            for (ws_idx, ws) in self.herdr_snapshot.workspaces.iter().enumerate() {
                let status_col = herdr_status_color(ws.agent_status);
                let is_selected = self.selected_herdr_workspace.as_deref()
                    == Some(ws.workspace_id.as_str());
                let ws_id = ws.workspace_id.clone();
                let ws_id_close = ws.workspace_id.clone();
                let ws_label = ws.label.clone();
                list = list.child(
                    div()
                        .id(("herdr-ws-row", ws_idx))
                        .px(px(12.0))
                        .py(px(5.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .cursor(CursorStyle::PointingHand)
                        .bg(if is_selected {
                            hsla(t.palette_selected_bg)
                        } else if ws.focused {
                            hsla(t.current_line_bg)
                        } else {
                            hsla(t.sidebar_bg)
                        })
                        .hover(|s| s.bg(hsla(t.current_line_bg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, _w, cx| {
                                this.select_herdr_workspace(
                                    ws_id.clone(),
                                    ws_label.clone(),
                                    cx,
                                );
                            }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(11.0))
                                        .text_color(status_col)
                                        .child(ws.agent_status.icon()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(10.0))
                                        .text_color(hsla(t.muted_fg))
                                        .child(format!("#{}", ws.number)),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(hsla(t.tab_active_fg))
                                        .child(ws.label.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(hsla(t.muted_fg))
                                        .child(format!("{}t · {}p", ws.tab_count, ws.pane_count)),
                                )
                                .child(
                                    div()
                                        .id(("herdr-ws-close", ws_idx))
                                        .px(px(2.0))
                                        .text_color(hsla(t.muted_fg))
                                        .hover(|s| s.text_color(hsla(t.tab_active_fg)))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _e, w, cx| {
                                                cx.stop_propagation();
                                                this.delete_herdr_workspace(
                                                    ws_id_close.clone(),
                                                    w,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(icons::icon(icons::CLOSE, 11.0)),
                                ),
                        ),
                );
            }

            // Replicate Herdr live agents list — ALWAYS show ALL running agents across all workspaces!
            list = list.child(
                div()
                    .px(px(12.0))
                    .pt(px(8.0))
                    .pb(px(3.0))
                    .text_size(px(10.0))
                    .text_color(hsla(t.muted_fg))
                    .child(format!(
                        "LIVE AGENTS ({}) · ALL WORKSPACES",
                        self.herdr_snapshot.agents.len()
                    )),
            );
            if self.herdr_snapshot.agents.is_empty() {
                list = list.child(
                    div()
                        .px(px(12.0))
                        .py(px(8.0))
                        .text_size(px(11.0))
                        .text_color(hsla(t.muted_fg))
                        .child("No active agents in herdr. Click Herdr or a harness above."),
                );
            } else {
                for (idx, agent) in self.herdr_snapshot.agents.iter().enumerate() {
                    list = list.child(self.render_herdr_agent_row(idx, agent, cx));
                }
            }

            // Locally launched harnesses stay visible next to Herdr agents.
            let local = live_local_agents(&self.agent_terminals, self.terminals.len());
            if !local.is_empty() {
                list = list.child(
                    div()
                        .px(px(12.0))
                        .pt(px(8.0))
                        .pb(px(3.0))
                        .text_size(px(10.0))
                        .text_color(hsla(t.muted_fg))
                        .child(format!("LOCAL ({}) · TERMINALS", local.len())),
                );
                for (idx, (slot, harness)) in local.into_iter().enumerate() {
                    list = list.child(self.render_local_agent_row(idx, slot, harness, cx));
                }
            }
        } else {
            // Fallback when herdr is not running or not installed: show the real error detail.
            let (card_title, card_hint) =
                herdr_unavailable_card(self.herdr_snapshot.error.as_deref());
            list = list.child(
                div()
                    .mx(px(10.0))
                    .my(px(4.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .bg(hsla(t.palette_input_bg))
                    .border_1()
                    .border_color(hsla(t.panel_border))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(hsla(t.tab_active_fg))
                            .child(card_title),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(hsla(t.muted_fg))
                            .child(card_hint),
                    )
                    .child(self.herdr_launch_button("herdr-fallback-launch", cx)),
            );
            for (idx, agent) in self.running_agents.iter().enumerate() {
                list = list.child(self.render_fallback_agent_row(idx, agent, cx));
            }
        }

        div()
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .bg(hsla(t.sidebar_bg))
            .text_color(hsla(t.sidebar_fg))
            .overflow_hidden()
            .child(header)
            .child(launchers)
            .child(status_row)
            .child(list)
    }

    fn render_herdr_agent_row(
        &self,
        idx: usize,
        agent: &HerdrAgent,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.theme;
        let selected = self.selected_herdr_pane.as_deref() == Some(agent.pane_id.as_str());
        let pane_id = agent.pane_id.clone();
        let term_id = agent.terminal_id.clone();
        let title = agent.title.clone();
        let status_col = herdr_status_color(agent.status);
        let badge = herdr_kind_badge(&agent.agent);
        let detail = agent_location_text(agent.cwd.as_deref(), &agent.pane_id, AGENT_DETAIL_CHARS);
        let workspace_ctx = herdr_workspace_context(&self.herdr_snapshot, &agent.workspace_id)
            .unwrap_or_else(|| "unknown workspace".to_owned());
        let display_label = match &agent.name {
            Some(name) => format!("{name} · {}", agent.title),
            None => agent.title.clone(),
        };

        let mut top = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(status_col)
                    .child(agent.status.icon()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(4.0))
                    .py(px(1.0))
                    .bg(hsla(t.palette_input_bg))
                    .border_1()
                    .border_color(if agent.workspace_match {
                        hsla(t.tab_active_top_border)
                    } else {
                        hsla(t.panel_border)
                    })
                    .text_size(px(10.0))
                    .text_color(hsla(t.tab_active_fg))
                    .child(badge),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(px(12.0))
                    .text_color(hsla(t.tab_active_fg))
                    .child(display_label),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.0))
                    .text_color(status_col)
                    .child(agent.status.label()),
            );

        if agent.workspace_match {
            top = top.child(
                div()
                    .flex_shrink_0()
                    .px(px(4.0))
                    .bg(hsla(t.status_bar_bg))
                    .text_size(px(9.0))
                    .text_color(hsla(t.status_bar_fg))
                    .child("ws"),
            );
        }

        div()
            .id(("herdr-agent-row", idx))
            .px(px(10.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .flex_shrink_0()
            .cursor(CursorStyle::PointingHand)
            .bg(if selected {
                hsla(t.palette_selected_bg)
            } else {
                hsla(t.sidebar_bg)
            })
            .border_b_1()
            .border_color(hsla(t.panel_border))
            .hover(|s| s.bg(hsla(t.current_line_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| {
                    this.attach_herdr_agent(pane_id.clone(), term_id.clone(), title.clone(), w, cx);
                }),
            )
            .child(top)
            .child(
                div()
                    .pl(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(120.0))
                            .overflow_hidden()
                            .text_size(px(10.0))
                            .text_color(hsla(t.tab_active_fg))
                            .child(workspace_ctx),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_size(px(10.0))
                            .text_color(hsla(t.muted_fg))
                            .child(detail),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.0))
                            .text_color(hsla(t.muted_fg))
                            .child(agent.pane_id.clone()),
                    ),
            )
    }

    /// Row for a locally launched harness terminal; click focuses its integrated tab.
    fn render_local_agent_row(
        &self,
        idx: usize,
        slot: usize,
        harness: AgentHarness,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.theme;
        let selected = self.terminal_open && self.active_terminal == slot;
        let workspace_name = self
            .workspace_dir()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "local".to_owned());
        let detail = format!(
            "{} · terminal {}",
            truncate_middle(&workspace_name, AGENT_DETAIL_CHARS),
            slot + 1
        );

        div()
            .id(("local-agent-row", idx))
            .px(px(10.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .flex_shrink_0()
            .cursor(CursorStyle::PointingHand)
            .bg(if selected {
                hsla(t.palette_selected_bg)
            } else {
                hsla(t.sidebar_bg)
            })
            .border_b_1()
            .border_color(hsla(t.panel_border))
            .hover(|s| s.bg(hsla(t.current_line_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| this.focus_terminal_slot(slot, w, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(4.0))
                            .bg(hsla(t.palette_input_bg))
                            .text_size(px(10.0))
                            .text_color(hsla(t.tab_active_fg))
                            .child(harness.badge()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_size(px(12.0))
                            .text_color(hsla(t.tab_active_fg))
                            .child(harness.display_name()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.0))
                            .text_color(hsla(t.muted_fg))
                            .child("local"),
                    ),
            )
            .child(
                div()
                    .pl(px(16.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(10.0))
                    .text_color(hsla(t.muted_fg))
                    .child(detail),
            )
    }

    fn render_fallback_agent_row(
        &self,
        idx: usize,
        agent: &RunningAgent,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.theme;
        let selected = self.selected_agent_pid == Some(agent.pid);
        let pid = agent.pid;
        let harness = agent.harness;
        let detail = agent_location_text(
            agent.cwd.as_deref(),
            &agent.command_line,
            AGENT_DETAIL_CHARS,
        );

        div()
            .id(("agent-row", idx))
            .px(px(10.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .flex_shrink_0()
            .cursor(CursorStyle::PointingHand)
            .bg(if selected {
                hsla(t.palette_selected_bg)
            } else {
                hsla(t.sidebar_bg)
            })
            .border_b_1()
            .border_color(hsla(t.panel_border))
            .hover(|s| s.bg(hsla(t.current_line_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| this.select_agent(pid, harness, w, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .px(px(4.0))
                            .bg(hsla(t.palette_input_bg))
                            .text_size(px(10.0))
                            .text_color(hsla(t.tab_active_fg))
                            .child(agent.harness.badge()),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(hsla(t.tab_active_fg))
                            .child(agent.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(hsla(t.muted_fg))
                            .child(format!("PID {}", agent.pid)),
                    ),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(hsla(t.muted_fg))
                    .child(detail),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_input_terminates_with_lf_or_crlf() {
        assert_eq!(launch_input(AgentHarness::Pi, false), "pi\n");
        assert_eq!(launch_input(AgentHarness::OpenCode, true), "opencode\r\n");
        assert_eq!(launch_input(AgentHarness::Agy, false), "agy\n");
        assert_eq!(
            command_input("herdr agent attach w10:p1", false),
            "herdr agent attach w10:p1\n"
        );
    }

    #[test]
    fn removing_a_terminal_shifts_later_slots_down() {
        let mut slots = HashMap::from([
            (0, AgentHarness::Pi),
            (1, AgentHarness::OpenCode),
            (3, AgentHarness::Agy),
        ]);
        shift_agent_terminals_after_removal(&mut slots, 1);
        assert_eq!(slots.get(&0), Some(&AgentHarness::Pi));
        assert_eq!(slots.get(&1), None);
        assert_eq!(slots.get(&2), Some(&AgentHarness::Agy));
        assert_eq!(slots.len(), 2);
    }

    #[test]
    fn removing_a_terminal_shifts_herdr_slots_exactly_once() {
        let mut panes: HashMap<String, usize> = HashMap::from([
            ("p0".to_string(), 0),
            ("p1".to_string(), 1),
            ("p2".to_string(), 2),
            ("p3".to_string(), 3),
        ]);
        let mut tui = Some(4);
        shift_herdr_terminals_after_removal(&mut panes, &mut tui, 1);
        assert_eq!(panes.get("p0"), Some(&0));
        assert_eq!(panes.get("p1"), None);
        assert_eq!(panes.get("p2"), Some(&1));
        assert_eq!(panes.get("p3"), Some(&2));
        assert_eq!(panes.len(), 3);
        assert_eq!(tui, Some(3));
    }

    #[test]
    fn removing_the_herdr_tui_slot_clears_it_and_keeps_pane_slots() {
        let mut panes: HashMap<String, usize> =
            HashMap::from([("p0".to_string(), 0), ("p2".to_string(), 2)]);
        let mut tui = Some(1);
        shift_herdr_terminals_after_removal(&mut panes, &mut tui, 1);
        assert_eq!(tui, None);
        assert_eq!(panes.get("p0"), Some(&0));
        assert_eq!(panes.get("p2"), Some(&1));
    }

    #[test]
    fn herdr_workspace_context_names_owning_workspace() {
        let snap = HerdrSnapshot {
            available: true,
            workspaces: vec![workspace::HerdrWorkspace {
                workspace_id: "w10".to_string(),
                label: "api".to_string(),
                number: 2,
                agent_status: HerdrAgentStatus::Idle,
                focused: false,
                pane_count: 1,
                tab_count: 1,
            }],
            ..Default::default()
        };
        assert_eq!(herdr_workspace_context(&snap, "w10").as_deref(), Some("#2 api"));
        assert_eq!(herdr_workspace_context(&snap, "w99"), None);
    }

    #[test]
    fn herdr_unavailable_card_distinguishes_missing_binary_and_inactive_session() {
        let (title, _) = herdr_unavailable_card(Some("herdr not found in PATH"));
        assert_eq!(title, "Herdr binary not found");
        let (title, hint) = herdr_unavailable_card(Some("herdr server not running"));
        assert_eq!(title, "Herdr session not active");
        assert!(hint.contains("Herdr"));
        let (title, hint) = herdr_unavailable_card(Some("herdr failed: permission denied"));
        assert_eq!(title, "Herdr unavailable");
        assert_eq!(hint, "herdr failed: permission denied");
        let (title, _) = herdr_unavailable_card(None);
        assert_eq!(title, "Herdr session not active");
    }

    #[test]
    fn live_local_agents_lists_open_slots_in_tab_order() {
        let slots = HashMap::from([
            (3, AgentHarness::Agy),
            (0, AgentHarness::Pi),
            (7, AgentHarness::OpenCode),
        ]);
        assert_eq!(
            live_local_agents(&slots, 4),
            vec![(0, AgentHarness::Pi), (3, AgentHarness::Agy)]
        );
    }

    #[test]
    fn find_agent_terminal_picks_lowest_live_slot_for_harness() {
        let slots = HashMap::from([
            (4, AgentHarness::Pi),
            (2, AgentHarness::Pi),
            (1, AgentHarness::OpenCode),
        ]);
        assert_eq!(find_agent_terminal(&slots, AgentHarness::Pi, 5), Some(2));
        assert_eq!(find_agent_terminal(&slots, AgentHarness::Pi, 2), None);
        assert_eq!(find_agent_terminal(&slots, AgentHarness::Agy, 5), None);
    }

    #[test]
    fn truncate_middle_keeps_both_ends_within_limit() {
        assert_eq!(truncate_middle("short", 10), "short");
        assert_eq!(truncate_middle("abcdefghij", 5), "ab…ij");
        assert_eq!(truncate_middle("áéíóúñ", 4), "áé…ñ");
    }

    #[test]
    fn herdr_list_status_reflects_available_and_fallback_states() {
        let empty_snap = HerdrSnapshot::default();
        assert_eq!(
            herdr_list_status(true, &empty_snap, 0),
            "Syncing with herdr…"
        );
        let ok_snap = HerdrSnapshot {
            available: true,
            ..Default::default()
        };
        assert_eq!(
            herdr_list_status(false, &ok_snap, 0),
            "herdr connected · 0 agents"
        );
        let err_snap = HerdrSnapshot {
            available: false,
            error: Some("herdr not found".to_string()),
            ..Default::default()
        };
        assert_eq!(
            herdr_list_status(false, &err_snap, 2),
            "herdr not found · 2 local"
        );
    }

    #[test]
    fn herdr_kind_badge_maps_known_and_custom_agents() {
        assert_eq!(herdr_kind_badge("pi"), "PI");
        assert_eq!(herdr_kind_badge("opencode"), "OC");
        assert_eq!(herdr_kind_badge("agy"), "AGY");
        assert_eq!(herdr_kind_badge("claude"), "CL");
        assert_eq!(herdr_kind_badge("custom"), "CUS");
    }
}
