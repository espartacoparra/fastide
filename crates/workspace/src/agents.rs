//! Coding-agent harness registry and running-agent process detection.
//!
//! [`detect_running_agents`] takes a blocking snapshot of the process table and
//! must be called from a background executor, never from the UI thread:
//! - Linux reads `/proc/<pid>/cmdline` and `/proc/<pid>/cwd` directly (no subprocesses).
//! - Other Unix runs `ps -eo pid=,args=` (no working directory is reported).
//! - Windows runs a PowerShell CIM query with `CREATE_NO_WINDOW` (no working directory is reported).

use std::path::{Path, PathBuf};

use crate::config::canonicalize_dir;

/// A coding-agent CLI that fastIde can detect and launch in a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AgentHarness {
    Pi,
    OpenCode,
    Agy,
}

impl AgentHarness {
    /// Every supported harness, in sidebar display order.
    pub const ALL: &'static [AgentHarness] = &[Self::Pi, Self::OpenCode, Self::Agy];

    /// Stable machine identifier (`pi`, `opencode`, `agy`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::OpenCode => "opencode",
            Self::Agy => "agy",
        }
    }

    /// Human-readable name shown in the UI.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Pi => "Pi",
            Self::OpenCode => "OpenCode",
            Self::Agy => "Agy",
        }
    }

    /// Executable name used to launch the harness in a terminal.
    pub fn launch_command(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::OpenCode => "opencode",
            Self::Agy => "agy",
        }
    }

    /// Short badge for compact UI surfaces.
    pub fn badge(self) -> &'static str {
        match self {
            Self::Pi => "PI",
            Self::OpenCode => "OC",
            Self::Agy => "AGY",
        }
    }
}

/// A harness process found in the system process table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningAgent {
    pub pid: u32,
    pub harness: AgentHarness,
    /// Matched program or script basename without extension (e.g. `pi`).
    pub name: String,
    /// Full command line, as reported by the platform.
    pub command_line: String,
    /// Working directory when the platform exposes it (Linux only).
    pub cwd: Option<PathBuf>,
    /// True when `cwd` is inside one of the requested workspace roots.
    pub workspace_match: bool,
}

/// Raw process data before harness classification.
struct ProcessCandidate {
    pid: u32,
    /// Argument vector used for classification.
    argv: Vec<String>,
    /// Command line as shown to the user.
    command_line: String,
    cwd: Option<PathBuf>,
}

/// Extensions stripped from an executable name before matching.
const EXECUTABLE_SUFFIXES: &[&str] = &[".exe"];
/// Extensions stripped from a script operand before matching.
const SCRIPT_SUFFIXES: &[&str] = &[".exe", ".js", ".mjs", ".cjs", ".ts"];
/// Program names that run a script operand as `<runtime> [flags] <script>`.
const SCRIPT_RUNTIMES: &[&str] = &["node", "bun", "npx", "tsx", "deno"];
/// Runner subcommands that precede the actual script operand.
const RUNNER_SUBCOMMANDS: &[&str] = &["run", "x", "exec", "dlx"];

/// Classifies a command line as a harness launch, or `None` for unrelated processes.
///
/// Matches when the executable basename (optionally `.exe`) is a harness name, or when a
/// script runtime (`node`, `bun`, `npx`, `tsx`, `deno`) runs a script whose basename is one.
pub fn classify_agent_command(cmdline: &str) -> Option<AgentHarness> {
    let argv = tokenize_command_line(cmdline);
    identify_argv(&argv).map(|(harness, _)| harness)
}

/// Lists running harness processes, marking those whose working directory is inside
/// one of `workspace_roots`.
///
/// Blocking: run it on a background executor. The current process is excluded.
/// The result is sorted by `workspace_match` (matches first), then harness, then pid.
pub fn detect_running_agents(workspace_roots: &[PathBuf]) -> Vec<RunningAgent> {
    let self_pid = std::process::id();
    let roots = normalize_roots(workspace_roots);

    let mut agents: Vec<RunningAgent> = list_process_candidates()
        .into_iter()
        .filter(|candidate| candidate.pid != self_pid)
        .filter_map(|candidate| {
            let (harness, name) = identify_argv(&candidate.argv)?;
            let name = name.to_owned();
            let workspace_match = cwd_in_workspace(candidate.cwd.as_deref(), &roots);
            Some(RunningAgent {
                pid: candidate.pid,
                harness,
                name,
                command_line: candidate.command_line,
                cwd: candidate.cwd,
                workspace_match,
            })
        })
        .collect();

    sort_running_agents(&mut agents);
    agents
}

/// Matches the argument vector against the harness registry, returning the harness and
/// the matched program or script stem.
fn identify_argv(argv: &[String]) -> Option<(AgentHarness, &str)> {
    let program = argv.first()?;
    if let Some(hit) = harness_for_token(program, EXECUTABLE_SUFFIXES) {
        return Some(hit);
    }
    if !is_script_runtime(program) {
        return None;
    }

    // The script operand is the first non-flag argument, after an optional runner subcommand.
    let mut operands = argv[1..].iter().filter(|arg| !arg.starts_with('-'));
    let mut script = operands.next()?;
    if RUNNER_SUBCOMMANDS
        .iter()
        .any(|sub| sub.eq_ignore_ascii_case(script))
    {
        script = operands.next()?;
    }
    harness_for_token(script, SCRIPT_SUFFIXES)
}

fn harness_for_token<'a>(token: &'a str, suffixes: &[&str]) -> Option<(AgentHarness, &'a str)> {
    let stem = program_stem(token, suffixes);
    AgentHarness::ALL
        .iter()
        .copied()
        .find(|harness| harness.launch_command().eq_ignore_ascii_case(stem))
        .map(|harness| (harness, stem))
}

fn is_script_runtime(program: &str) -> bool {
    let stem = program_stem(program, EXECUTABLE_SUFFIXES);
    SCRIPT_RUNTIMES
        .iter()
        .any(|runtime| runtime.eq_ignore_ascii_case(stem))
}

/// Basename of a path (either separator) with the first matching suffix removed.
fn program_stem<'a>(token: &'a str, suffixes: &[&str]) -> &'a str {
    let base = token.rsplit(['/', '\\']).next().unwrap_or(token);
    suffixes
        .iter()
        .find_map(|suffix| strip_suffix_ignore_ascii_case(base, suffix))
        .unwrap_or(base)
}

fn strip_suffix_ignore_ascii_case<'a>(name: &'a str, suffix: &str) -> Option<&'a str> {
    let split = name.len().checked_sub(suffix.len())?;
    let head = name.get(..split)?;
    let tail = name.get(split..)?;
    (!head.is_empty() && tail.eq_ignore_ascii_case(suffix)).then_some(head)
}

/// Splits on whitespace. Double quotes group an argument (Windows `CommandLine` style).
fn tokenize_command_line(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut in_quotes = false;
    for ch in line.chars() {
        if in_quotes {
            if ch == '"' {
                in_quotes = false;
            } else {
                current.push(ch);
            }
        } else if ch == '"' {
            in_quotes = true;
            in_token = true;
        } else if ch.is_whitespace() {
            if in_token {
                tokens.push(std::mem::take(&mut current));
                in_token = false;
            }
        } else {
            current.push(ch);
            in_token = true;
        }
    }
    if in_token {
        tokens.push(current);
    }
    tokens
}

fn normalize_roots(workspace_roots: &[PathBuf]) -> Vec<PathBuf> {
    workspace_roots
        .iter()
        .filter(|root| !root.as_os_str().is_empty())
        .cloned()
        .map(canonicalize_dir)
        .collect()
}

fn cwd_in_workspace(cwd: Option<&Path>, roots: &[PathBuf]) -> bool {
    cwd.is_some_and(|cwd| roots.iter().any(|root| cwd.starts_with(root)))
}

/// Workspace matches first, then harness order, then pid.
fn sort_running_agents(agents: &mut [RunningAgent]) {
    agents.sort_by(|a, b| {
        b.workspace_match
            .cmp(&a.workspace_match)
            .then_with(|| a.harness.cmp(&b.harness))
            .then_with(|| a.pid.cmp(&b.pid))
    });
}

#[cfg(target_os = "linux")]
fn list_process_candidates() -> Vec<ProcessCandidate> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let proc_dir = entry.path();
            // Kernel threads have an empty cmdline and yield no argv.
            let argv = split_nul_argv(&std::fs::read(proc_dir.join("cmdline")).ok()?);
            // Read cwd only for processes that could be a harness.
            identify_argv(&argv)?;
            let cwd = std::fs::read_link(proc_dir.join("cwd")).ok();
            Some(ProcessCandidate {
                pid,
                command_line: argv.join(" "),
                argv,
                cwd,
            })
        })
        .collect()
}

/// Splits a NUL-separated `/proc/<pid>/cmdline` buffer into arguments.
#[cfg(target_os = "linux")]
fn split_nul_argv(raw: &[u8]) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    let trimmed = raw.strip_suffix(&[0u8]).unwrap_or(raw);
    trimmed
        .split(|byte| *byte == 0)
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect()
}

#[cfg(all(unix, not(target_os = "linux")))]
fn list_process_candidates() -> Vec<ProcessCandidate> {
    use std::process::Command;

    let Ok(output) = Command::new("ps").args(["-eo", "pid=,args="]).output() else {
        return Vec::new();
    };
    parse_ps_output(&String::from_utf8_lossy(&output.stdout))
        .into_iter()
        .map(|(pid, command_line)| ProcessCandidate {
            pid,
            argv: tokenize_command_line(&command_line),
            command_line,
            cwd: None,
        })
        .collect()
}

/// Parses `ps -eo pid=,args=` rows into `(pid, args)` pairs.
#[cfg(any(test, all(unix, not(target_os = "linux"))))]
fn parse_ps_output(output: &str) -> Vec<(u32, String)> {
    output
        .lines()
        .filter_map(|line| {
            let (pid, args) = line.trim_start().split_once(char::is_whitespace)?;
            let pid = pid.parse::<u32>().ok()?;
            let args = args.trim();
            (!args.is_empty()).then(|| (pid, args.to_owned()))
        })
        .collect()
}

#[cfg(windows)]
fn list_process_candidates() -> Vec<ProcessCandidate> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const QUERY: &str = "try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch { }; \
Get-CimInstance -ClassName Win32_Process | Where-Object { $_.CommandLine } | \
Select-Object ProcessId, CommandLine | ConvertTo-Json -Compress";

    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", QUERY])
        .creation_flags(CREATE_NO_WINDOW);
    let Ok(output) = command.output() else {
        return Vec::new();
    };
    parse_cim_process_json(&String::from_utf8_lossy(&output.stdout))
        .into_iter()
        .map(|(pid, command_line)| ProcessCandidate {
            pid,
            argv: tokenize_command_line(&command_line),
            command_line,
            cwd: None,
        })
        .collect()
}

/// Parses `ConvertTo-Json` output (an array, or a single object for one process) into
/// `(ProcessId, CommandLine)` pairs.
#[cfg(any(test, windows))]
fn parse_cim_process_json(output: &str) -> Vec<(u32, String)> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(output.trim()) else {
        return Vec::new();
    };
    let items: Vec<&serde_json::Value> = match &value {
        serde_json::Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    items
        .into_iter()
        .filter_map(|item| {
            let pid = u32::try_from(item.get("ProcessId")?.as_u64()?).ok()?;
            let command_line = item.get("CommandLine")?.as_str()?.trim();
            (!command_line.is_empty()).then(|| (pid, command_line.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(pid: u32, harness: AgentHarness, workspace_match: bool) -> RunningAgent {
        RunningAgent {
            pid,
            harness,
            name: harness.launch_command().to_owned(),
            command_line: harness.launch_command().to_owned(),
            cwd: None,
            workspace_match,
        }
    }

    #[test]
    fn registry_is_consistent_with_classification() {
        assert_eq!(AgentHarness::ALL.len(), 3);
        for harness in AgentHarness::ALL.iter().copied() {
            assert_eq!(harness.id(), harness.launch_command());
            assert_eq!(classify_agent_command(harness.launch_command()), Some(harness));
            assert!(!harness.display_name().is_empty());
            assert!(!harness.badge().is_empty());
        }
        assert_eq!(AgentHarness::Pi.badge(), "PI");
        assert_eq!(AgentHarness::OpenCode.badge(), "OC");
        assert_eq!(AgentHarness::Agy.badge(), "AGY");
    }

    #[test]
    fn classifies_native_harness_executables() {
        assert_eq!(classify_agent_command("pi"), Some(AgentHarness::Pi));
        assert_eq!(
            classify_agent_command("/usr/local/bin/pi --resume"),
            Some(AgentHarness::Pi)
        );
        assert_eq!(
            classify_agent_command("opencode"),
            Some(AgentHarness::OpenCode)
        );
        assert_eq!(
            classify_agent_command("/home/dev/.opencode/bin/opencode serve"),
            Some(AgentHarness::OpenCode)
        );
        assert_eq!(classify_agent_command("agy"), Some(AgentHarness::Agy));
        assert_eq!(
            classify_agent_command(r"C:\Users\dev\bin\pi.exe"),
            Some(AgentHarness::Pi)
        );
        assert_eq!(
            classify_agent_command(r"C:\tools\OpenCode.EXE --port 4096"),
            Some(AgentHarness::OpenCode)
        );
    }

    #[test]
    fn classifies_script_runtime_launches() {
        assert_eq!(
            classify_agent_command("node /home/dev/.npm-global/bin/pi"),
            Some(AgentHarness::Pi)
        );
        assert_eq!(
            classify_agent_command("npx -y opencode"),
            Some(AgentHarness::OpenCode)
        );
        assert_eq!(
            classify_agent_command("bun run /home/dev/bin/agy"),
            Some(AgentHarness::Agy)
        );
        assert_eq!(
            classify_agent_command("tsx /home/dev/src/agy.ts"),
            Some(AgentHarness::Agy)
        );
        assert_eq!(
            classify_agent_command("deno run -A /opt/opencode"),
            Some(AgentHarness::OpenCode)
        );
        assert_eq!(
            classify_agent_command(
                r#""C:\Program Files\nodejs\node.exe" "C:\Users\dev\AppData\Roaming\npm\pi""#
            ),
            Some(AgentHarness::Pi)
        );
    }

    #[test]
    fn reports_matched_name_without_extension() {
        let argv = tokenize_command_line("node /x/opencode.js");
        assert_eq!(identify_argv(&argv), Some((AgentHarness::OpenCode, "opencode")));
    }

    #[test]
    fn rejects_lookalike_and_unrelated_processes() {
        let unrelated = [
            "",
            "   ",
            "pipewire",
            "pidof pi",
            "/usr/bin/pidof opencode",
            "fastide",
            "/usr/bin/fastide --open pi",
            "python",
            "python -m pi",
            "python /srv/pi.py",
            "agyl",
            "opencodetest",
            "/usr/bin/opencodetest --run",
            "pi-coding-agent",
            "node",
            "node --version",
            "node server.js",
            "node /app/pi-utils.js",
            "bun run",
            "cat pi",
        ];
        for cmd in unrelated {
            assert_eq!(classify_agent_command(cmd), None, "command: {cmd:?}");
        }
    }

    #[test]
    fn sorts_workspace_matches_first_then_harness_then_pid() {
        let mut agents = vec![
            agent(300, AgentHarness::Agy, false),
            agent(200, AgentHarness::Pi, false),
            agent(500, AgentHarness::OpenCode, true),
            agent(100, AgentHarness::Pi, true),
            agent(150, AgentHarness::Pi, true),
        ];
        sort_running_agents(&mut agents);
        let order: Vec<u32> = agents.iter().map(|a| a.pid).collect();
        assert_eq!(order, vec![100, 150, 500, 200, 300]);
    }

    #[test]
    fn workspace_match_compares_path_components() {
        let roots = vec![PathBuf::from("/home/dev/work/app")];
        assert!(cwd_in_workspace(
            Some(Path::new("/home/dev/work/app")),
            &roots
        ));
        assert!(cwd_in_workspace(
            Some(Path::new("/home/dev/work/app/src")),
            &roots
        ));
        assert!(!cwd_in_workspace(
            Some(Path::new("/home/dev/work/app-old")),
            &roots
        ));
        assert!(!cwd_in_workspace(None, &roots));
    }

    #[test]
    fn empty_workspace_roots_are_ignored() {
        let roots = normalize_roots(&[PathBuf::new(), PathBuf::from("/home/dev/work/app")]);
        assert_eq!(roots.len(), 1);
        assert!(!cwd_in_workspace(Some(Path::new("/tmp")), &roots));
    }

    #[test]
    fn parses_ps_rows() {
        let rows = parse_ps_output(
            "  101 pi --resume\n  202 /usr/bin/pipewire\n\nx junk\n  303   \n",
        );
        assert_eq!(
            rows,
            vec![
                (101, "pi --resume".to_owned()),
                (202, "/usr/bin/pipewire".to_owned()),
            ]
        );
    }

    #[test]
    fn parses_cim_json_array_single_object_and_empty_output() {
        let array = r#"[{"ProcessId":101,"CommandLine":"node C:\\x\\pi"},{"ProcessId":202,"CommandLine":"pipewire"}]"#;
        assert_eq!(
            parse_cim_process_json(array),
            vec![(101, r"node C:\x\pi".to_owned()), (202, "pipewire".to_owned())]
        );
        let single = r#"{"ProcessId":7,"CommandLine":"opencode"}"#;
        assert_eq!(
            parse_cim_process_json(single),
            vec![(7, "opencode".to_owned())]
        );
        assert!(parse_cim_process_json("").is_empty());
    }

    #[test]
    fn detection_snapshot_excludes_self_and_empty_roots_match_nothing() {
        let agents = detect_running_agents(&[]);
        let me = std::process::id();
        assert!(agents.iter().all(|agent| agent.pid != me));
        assert!(agents.iter().all(|agent| !agent.workspace_match));
    }

    #[test]
    fn parses_herdr_workspaces_and_agents_and_validates_attach_command() {
        let ws_json = r#"{"id":"cli:workspace:list","result":{"type":"workspace_list","workspaces":[{"active_tab_id":"w10:t1","agent_status":"working","focused":true,"label":"fastide","number":2,"pane_count":2,"tab_count":2,"workspace_id":"w10"},{"active_tab_id":"w1Z:t2","agent_status":"idle","focused":false,"label":"other","number":1,"pane_count":6,"tab_count":6,"workspace_id":"w1Z"}]}}"#;
        let workspaces = parse_herdr_workspaces(ws_json).unwrap();
        assert_eq!(workspaces.len(), 2);
        assert_eq!(workspaces[0].number, 1);
        assert_eq!(workspaces[0].label, "other");
        assert_eq!(workspaces[1].number, 2);
        assert_eq!(workspaces[1].agent_status, HerdrAgentStatus::Working);

        let agents_json = r#"{"id":"cli:agent:list","result":{"agents":[{"agent":"pi","agent_status":"idle","cwd":"/home/dev/other","focused":false,"foreground_cwd":"/home/dev/other","pane_id":"w1Z:p2","tab_id":"w1Z:t2","terminal_title":"π - other","terminal_title_stripped":"π - other","workspace_id":"w1Z"},{"agent":"opencode","agent_status":"blocked","name":"reviewer","cwd":"/home/dev/fastide","focused":true,"foreground_cwd":"/home/dev/fastide/src","pane_id":"w10:p1","tab_id":"w10:t1","terminal_title":"oc","terminal_title_stripped":"oc - fastide","workspace_id":"w10"}],"type":"agent_list"}}"#;
        let roots = vec![PathBuf::from("/home/dev/fastide")];
        let agents = parse_herdr_agents(agents_json, &roots).unwrap();
        assert_eq!(agents.len(), 2);
        assert_eq!(agents[0].pane_id, "w10:p1");
        assert!(agents[0].workspace_match);
        assert_eq!(agents[0].status, HerdrAgentStatus::Blocked);
        assert_eq!(agents[0].name.as_deref(), Some("reviewer"));
        assert_eq!(agents[1].pane_id, "w1Z:p2");
        assert!(!agents[1].workspace_match);

        assert_eq!(
            herdr_attach_command("w10:p1").as_deref(),
            Some("herdr agent attach w10:p1")
        );
        assert_eq!(herdr_attach_command("w10:p1; rm -rf /"), None);
        assert_eq!(herdr_attach_command(""), None);
        assert_eq!(
            herdr_terminal_attach_command("term_6629876a72c98b").as_deref(),
            Some("herdr terminal attach term_6629876a72c98b")
        );
        assert_eq!(herdr_terminal_attach_command("term_1; whoami"), None);

        let tabs_json = r#"{"id":"cli:tab:list","result":{"tabs":[{"agent_status":"idle","focused":true,"label":"1","number":1,"pane_count":1,"tab_id":"w10:t1","workspace_id":"w10"},{"agent_status":"unknown","focused":false,"label":"2","number":2,"pane_count":1,"tab_id":"w10:t2","workspace_id":"w10"}],"type":"tab_list"}}"#;
        let panes_json = r#"{"id":"cli:pane:list","result":{"panes":[{"agent":"pi","agent_status":"idle","pane_id":"w10:p1","tab_id":"w10:t1","terminal_id":"term_abc1","terminal_title_stripped":"π - fastide","workspace_id":"w10"},{"agent_status":"unknown","pane_id":"w10:p2","tab_id":"w10:t2","terminal_id":"term_def2","terminal_title_stripped":"~/fastide - fish","workspace_id":"w10"}],"type":"pane_list"}}"#;
        let tabs = parse_herdr_tabs(tabs_json, Some(panes_json)).unwrap();
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].tab_id, "w10:t1");
        assert_eq!(tabs[0].title, "π - fastide");
        assert_eq!(tabs[0].agent.as_deref(), Some("pi"));
        assert_eq!(tabs[0].pane_id.as_deref(), Some("w10:p1"));
        assert_eq!(tabs[0].terminal_id.as_deref(), Some("term_abc1"));
        assert_eq!(tabs[1].tab_id, "w10:t2");
        assert_eq!(tabs[1].title, "~/fastide - fish");
        assert_eq!(tabs[1].agent, None);
        assert_eq!(tabs[1].terminal_id.as_deref(), Some("term_def2"));
    }

    #[test]
    fn parses_all_herdr_agent_statuses() {
        assert_eq!(HerdrAgentStatus::parse("working"), HerdrAgentStatus::Working);
        assert_eq!(HerdrAgentStatus::parse("blocked"), HerdrAgentStatus::Blocked);
        assert_eq!(HerdrAgentStatus::parse("done"), HerdrAgentStatus::Done);
        assert_eq!(HerdrAgentStatus::parse("idle"), HerdrAgentStatus::Idle);
        assert_eq!(HerdrAgentStatus::parse("other"), HerdrAgentStatus::Unknown);
    }
}

// ────────────────────────── Herdr Integration ──────────────────────────

/// Lifecycle status reported by `herdr` for an agent or workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HerdrAgentStatus {
    Working,
    Blocked,
    Done,
    Idle,
    Unknown,
}

impl HerdrAgentStatus {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "working" | "busy" | "running" => Self::Working,
            "blocked" | "attention" | "waiting" => Self::Blocked,
            "done" | "completed" => Self::Done,
            "idle" | "ready" => Self::Idle,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Idle => "idle",
            Self::Unknown => "unknown",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Working => "●",
            Self::Blocked => "!",
            Self::Done => "✓",
            Self::Idle => "○",
            Self::Unknown => "?",
        }
    }
}

/// Workspace summary returned by `herdr workspace list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HerdrWorkspace {
    pub workspace_id: String,
    pub label: String,
    pub number: usize,
    pub agent_status: HerdrAgentStatus,
    pub focused: bool,
    pub pane_count: usize,
    pub tab_count: usize,
}

/// Live agent entry returned by `herdr agent list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HerdrAgent {
    pub pane_id: String,
    pub tab_id: String,
    pub workspace_id: String,
    pub terminal_id: Option<String>,
    pub agent: String,
    pub name: Option<String>,
    pub status: HerdrAgentStatus,
    pub title: String,
    pub cwd: Option<PathBuf>,
    pub focused: bool,
    pub workspace_match: bool,
}

/// Tab summary returned by `herdr tab list` (enriched with primary pane title/agent/terminal_id from `herdr pane list`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HerdrTab {
    pub tab_id: String,
    pub workspace_id: String,
    pub number: usize,
    pub label: String,
    pub title: String,
    pub agent_status: HerdrAgentStatus,
    pub agent: Option<String>,
    pub pane_id: Option<String>,
    pub terminal_id: Option<String>,
    pub focused: bool,
    pub pane_count: usize,
}

/// Snapshot of the live `herdr` session (workspaces + tabs + agents).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HerdrSnapshot {
    pub available: bool,
    pub error: Option<String>,
    pub workspaces: Vec<HerdrWorkspace>,
    pub tabs: Vec<HerdrTab>,
    pub agents: Vec<HerdrAgent>,
}

/// Returns the bare command to launch/attach to the persistent `herdr` TUI.
pub fn herdr_launch_command() -> &'static str {
    "herdr"
}

/// Builds a safe shell command to attach directly to any Herdr terminal (agent OR shell)
/// without showing the Herdr TUI chrome.
pub fn herdr_terminal_attach_command(terminal_id: &str) -> Option<String> {
    if !is_safe_herdr_id(terminal_id) {
        return None;
    }
    Some(format!("herdr terminal attach {terminal_id}"))
}

fn is_safe_herdr_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-'))
}

/// Creates a new Herdr workspace via `herdr workspace create [--cwd PATH] [--label TEXT] --focus`.
/// Must be called from a background thread, never the UI thread.
pub fn create_herdr_workspace(cwd: Option<&Path>, label: Option<&str>) -> Result<(), String> {
    let mut cmd = herdr_command();
    cmd.args(["workspace", "create"]);
    if let Some(dir) = cwd {
        cmd.arg("--cwd").arg(dir);
    }
    if let Some(lbl) = label.filter(|s| !s.trim().is_empty()) {
        cmd.arg("--label").arg(lbl.trim());
    }
    cmd.arg("--focus");
    let out = cmd
        .output()
        .map_err(|e| format!("herdr workspace create failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            "herdr workspace create failed".to_string()
        } else {
            stderr
        })
    }
}

/// Closes a Herdr workspace via `herdr workspace close <workspace_id>`.
/// Must be called from a background thread, never the UI thread.
pub fn close_herdr_workspace(workspace_id: &str) -> Result<(), String> {
    if !is_safe_herdr_id(workspace_id) {
        return Err(format!("invalid herdr workspace id: {workspace_id}"));
    }
    let out = herdr_command()
        .args(["workspace", "close", workspace_id])
        .output()
        .map_err(|e| format!("herdr workspace close failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("herdr workspace close {workspace_id} failed")
        } else {
            stderr
        })
    }
}

/// Closes a Herdr tab via `herdr tab close <tab_id>`.
/// Must be called from a background thread, never the UI thread.
pub fn close_herdr_tab(tab_id: &str) -> Result<(), String> {
    if !is_safe_herdr_id(tab_id) {
        return Err(format!("invalid herdr tab id: {tab_id}"));
    }
    let out = herdr_command()
        .args(["tab", "close", tab_id])
        .output()
        .map_err(|e| format!("herdr tab close failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("herdr tab close {tab_id} failed")
        } else {
            stderr
        })
    }
}

/// Builds a safe shell command to attach a terminal directly to a Herdr agent pane.
pub fn herdr_attach_command(pane_id: &str) -> Option<String> {
    if pane_id.is_empty()
        || !pane_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-'))
    {
        return None;
    }
    Some(format!("herdr agent attach {pane_id}"))
}

/// Focuses a Herdr workspace via `herdr workspace focus <workspace_id>`.
/// Must be called from a background thread, never the UI thread.
pub fn focus_herdr_workspace(workspace_id: &str) -> Result<(), String> {
    if workspace_id.is_empty()
        || !workspace_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-'))
    {
        return Err(format!("invalid herdr workspace id: {workspace_id}"));
    }
    let out = herdr_command()
        .args(["workspace", "focus", workspace_id])
        .output()
        .map_err(|e| format!("herdr workspace focus failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("herdr workspace focus {workspace_id} failed")
        } else {
            stderr
        })
    }
}

/// Creates a new tab inside a Herdr workspace via `herdr tab create --workspace <id> [--label TEXT] --focus`.
/// Must be called from a background thread, never the UI thread.
pub fn create_herdr_tab(workspace_id: &str, label: Option<&str>) -> Result<(), String> {
    if !is_safe_herdr_id(workspace_id) {
        return Err(format!("invalid herdr workspace id: {workspace_id}"));
    }
    let mut cmd = herdr_command();
    cmd.args(["tab", "create", "--workspace", workspace_id]);
    if let Some(lbl) = label.filter(|s| !s.trim().is_empty()) {
        cmd.arg("--label").arg(lbl.trim());
    }
    cmd.arg("--focus");
    let out = cmd
        .output()
        .map_err(|e| format!("herdr tab create failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("herdr tab create in {workspace_id} failed")
        } else {
            stderr
        })
    }
}

/// Focuses a Herdr tab via `herdr tab focus <tab_id>`.
/// Must be called from a background thread, never the UI thread.
pub fn focus_herdr_tab(tab_id: &str) -> Result<(), String> {
    if tab_id.is_empty()
        || !tab_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-'))
    {
        return Err(format!("invalid herdr tab id: {tab_id}"));
    }
    let out = herdr_command()
        .args(["tab", "focus", tab_id])
        .output()
        .map_err(|e| format!("herdr tab focus failed: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("herdr tab focus {tab_id} failed")
        } else {
            stderr
        })
    }
}

fn herdr_command() -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new("herdr");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Parses JSON output from `herdr workspace list`.
pub fn parse_herdr_workspaces(json: &str) -> Result<Vec<HerdrWorkspace>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid herdr workspace JSON: {e}"))?;
    let arr = v
        .get("result")
        .and_then(|r| r.get("workspaces"))
        .and_then(|w| w.as_array())
        .ok_or_else(|| "missing result.workspaces".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let workspace_id = item
            .get("workspace_id")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        if workspace_id.is_empty() {
            continue;
        }
        let label = item
            .get("label")
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&workspace_id)
            .to_string();
        let number = item
            .get("number")
            .and_then(|n| n.as_u64())
            .unwrap_or(0) as usize;
        let agent_status = item
            .get("agent_status")
            .and_then(|s| s.as_str())
            .map(HerdrAgentStatus::parse)
            .unwrap_or(HerdrAgentStatus::Unknown);
        let focused = item
            .get("focused")
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        let pane_count = item
            .get("pane_count")
            .and_then(|n| n.as_u64())
            .unwrap_or(0) as usize;
        let tab_count = item
            .get("tab_count")
            .and_then(|n| n.as_u64())
            .unwrap_or(0) as usize;
        out.push(HerdrWorkspace {
            workspace_id,
            label,
            number,
            agent_status,
            focused,
            pane_count,
            tab_count,
        });
    }
    out.sort_by(|a, b| a.number.cmp(&b.number).then_with(|| a.label.cmp(&b.label)));
    Ok(out)
}

/// Parses JSON output from `herdr agent list`.
pub fn parse_herdr_agents(
    json: &str,
    workspace_roots: &[PathBuf],
) -> Result<Vec<HerdrAgent>, String> {
    let roots = normalize_roots(workspace_roots);
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid herdr agent JSON: {e}"))?;
    let arr = v
        .get("result")
        .and_then(|r| r.get("agents"))
        .and_then(|a| a.as_array())
        .ok_or_else(|| "missing result.agents".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let pane_id = item
            .get("pane_id")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        if pane_id.is_empty() {
            continue;
        }
        let tab_id = item
            .get("tab_id")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let workspace_id = item
            .get("workspace_id")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let terminal_id = item
            .get("terminal_id")
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let agent = item
            .get("agent")
            .and_then(|s| s.as_str())
            .unwrap_or("agent")
            .to_string();
        let name = item
            .get("name")
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let status = item
            .get("agent_status")
            .and_then(|s| s.as_str())
            .map(HerdrAgentStatus::parse)
            .unwrap_or(HerdrAgentStatus::Unknown);
        let title = item
            .get("terminal_title_stripped")
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                item.get("terminal_title")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(&agent)
            .to_string();
        let cwd = item
            .get("foreground_cwd")
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                item.get("cwd")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
            })
            .map(PathBuf::from);
        let focused = item
            .get("focused")
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        let workspace_match = cwd_in_workspace(cwd.as_deref(), &roots);
        out.push(HerdrAgent {
            pane_id,
            tab_id,
            workspace_id,
            terminal_id,
            agent,
            name,
            status,
            title,
            cwd,
            focused,
            workspace_match,
        });
    }
    out.sort_by(|a, b| {
        b.workspace_match
            .cmp(&a.workspace_match)
            .then_with(|| b.focused.cmp(&a.focused))
            .then_with(|| a.workspace_id.cmp(&b.workspace_id))
            .then_with(|| a.pane_id.cmp(&b.pane_id))
    });
    Ok(out)
}

/// Parses JSON output from `herdr tab list`, optionally enriched with `herdr pane list`.
pub fn parse_herdr_tabs(
    tabs_json: &str,
    panes_json: Option<&str>,
) -> Result<Vec<HerdrTab>, String> {
    let mut pane_by_tab: std::collections::HashMap<
        String,
        (String, Option<String>, Option<String>, Option<String>),
    > = std::collections::HashMap::new();
    if let Some(pj) = panes_json {
        if let Ok(pv) = serde_json::from_str::<serde_json::Value>(pj) {
            if let Some(arr) = pv
                .get("result")
                .and_then(|r| r.get("panes"))
                .and_then(|p| p.as_array())
            {
                for p in arr {
                    let Some(tab_id) = p.get("tab_id").and_then(|s| s.as_str()) else {
                        continue;
                    };
                    let title = p
                        .get("terminal_title_stripped")
                        .and_then(|s| s.as_str())
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            p.get("terminal_title")
                                .and_then(|s| s.as_str())
                                .filter(|s| !s.is_empty())
                        })
                        .unwrap_or("")
                        .to_string();
                    let agent = p
                        .get("agent")
                        .and_then(|s| s.as_str())
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                    let pane_id = p
                        .get("pane_id")
                        .and_then(|s| s.as_str())
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                    let terminal_id = p
                        .get("terminal_id")
                        .and_then(|s| s.as_str())
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                    // Prefer an agent pane or the first pane for each tab.
                    let replace = match pane_by_tab.get(tab_id) {
                        None => true,
                        Some((_, existing_agent, _, _)) => {
                            existing_agent.is_none() && agent.is_some()
                        }
                    };
                    if replace {
                        pane_by_tab
                            .insert(tab_id.to_string(), (title, agent, pane_id, terminal_id));
                    }
                }
            }
        }
    }

    let v: serde_json::Value =
        serde_json::from_str(tabs_json).map_err(|e| format!("invalid herdr tab JSON: {e}"))?;
    let arr = v
        .get("result")
        .and_then(|r| r.get("tabs"))
        .and_then(|t| t.as_array())
        .ok_or_else(|| "missing result.tabs".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let tab_id = item
            .get("tab_id")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        if tab_id.is_empty() {
            continue;
        }
        let workspace_id = item
            .get("workspace_id")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let number = item.get("number").and_then(|n| n.as_u64()).unwrap_or(0) as usize;
        let label = item
            .get("label")
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&tab_id)
            .to_string();
        let agent_status = item
            .get("agent_status")
            .and_then(|s| s.as_str())
            .map(HerdrAgentStatus::parse)
            .unwrap_or(HerdrAgentStatus::Unknown);
        let focused = item
            .get("focused")
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        let pane_count = item
            .get("pane_count")
            .and_then(|n| n.as_u64())
            .unwrap_or(1) as usize;
        let (pane_title, agent, pane_id, terminal_id) = pane_by_tab
            .get(&tab_id)
            .cloned()
            .unwrap_or_else(|| (String::new(), None, None, None));
        let title = if pane_title.is_empty() {
            label.clone()
        } else {
            pane_title
        };
        out.push(HerdrTab {
            tab_id,
            workspace_id,
            number,
            label,
            title,
            agent_status,
            agent,
            pane_id,
            terminal_id,
            focused,
            pane_count,
        });
    }
    out.sort_by(|a, b| {
        a.workspace_id
            .cmp(&b.workspace_id)
            .then_with(|| a.number.cmp(&b.number))
    });
    Ok(out)
}

/// Queries the local `herdr` CLI for live workspaces, tabs, and agents.
/// Must be called from a background thread, never the UI thread.
pub fn fetch_herdr_snapshot(workspace_roots: &[PathBuf]) -> HerdrSnapshot {
    let agents_out = match herdr_command().args(["agent", "list"]).output() {
        Ok(out) => out,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return HerdrSnapshot {
                available: false,
                error: Some("herdr not found in PATH".to_string()),
                ..Default::default()
            };
        }
        Err(err) => {
            return HerdrSnapshot {
                available: false,
                error: Some(format!("herdr failed: {err}")),
                ..Default::default()
            };
        }
    };

    if !agents_out.status.success() {
        let stderr = String::from_utf8_lossy(&agents_out.stderr).trim().to_string();
        let msg = if stderr.is_empty() {
            "herdr server not running".to_string()
        } else {
            stderr.lines().next().unwrap_or("herdr unavailable").to_string()
        };
        return HerdrSnapshot {
            available: false,
            error: Some(msg),
            ..Default::default()
        };
    }

    let agents_str = String::from_utf8_lossy(&agents_out.stdout);
    let agents = match parse_herdr_agents(&agents_str, workspace_roots) {
        Ok(list) => list,
        Err(err) => {
            return HerdrSnapshot {
                available: false,
                error: Some(err),
                ..Default::default()
            };
        }
    };

    let workspaces = match herdr_command().args(["workspace", "list"]).output() {
        Ok(out) if out.status.success() => {
            let ws_str = String::from_utf8_lossy(&out.stdout);
            parse_herdr_workspaces(&ws_str).unwrap_or_default()
        }
        _ => Vec::new(),
    };

    let panes_str = match herdr_command().args(["pane", "list"]).output() {
        Ok(out) if out.status.success() => Some(String::from_utf8_lossy(&out.stdout).into_owned()),
        _ => None,
    };
    let tabs = match herdr_command().args(["tab", "list"]).output() {
        Ok(out) if out.status.success() => {
            let tabs_str = String::from_utf8_lossy(&out.stdout);
            parse_herdr_tabs(&tabs_str, panes_str.as_deref()).unwrap_or_default()
        }
        _ => Vec::new(),
    };

    HerdrSnapshot {
        available: true,
        error: None,
        workspaces,
        tabs,
        agents,
    }
}
