//! Pure PTY + VT100 terminal session (zero UI framework dependencies).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Instant;

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

/// Detects the user's preferred interactive shell.
pub fn detect_shell() -> String {
    #[cfg(windows)]
    {
        if let Ok(pwsh) = std::env::var("PWSH") {
            if !pwsh.trim().is_empty() && Path::new(&pwsh).exists() {
                return pwsh;
            }
        }
        if let Some(paths) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&paths) {
                for name in ["pwsh.exe", "powershell.exe"] {
                    let candidate = dir.join(name);
                    if candidate.is_file() {
                        return candidate.to_string_lossy().into_owned();
                    }
                }
            }
        }
        if let Ok(comspec) = std::env::var("COMSPEC") {
            if !comspec.trim().is_empty() && Path::new(&comspec).exists() {
                return comspec;
            }
        }
        "cmd.exe".to_string()
    }
    #[cfg(not(windows))]
    {
        if let Ok(shell) = std::env::var("SHELL") {
            if !shell.trim().is_empty() && Path::new(&shell).exists() {
                return shell;
            }
        }
        for candidate in ["/bin/bash", "/usr/bin/bash", "/bin/zsh", "/bin/sh"] {
            if Path::new(candidate).exists() {
                return candidate.to_string();
            }
        }
        "sh".to_string()
    }
}

/// A run of identically styled terminal cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermSpan {
    /// 0-based starting column in the terminal grid.
    pub col: u16,
    /// Number of terminal grid cells spanned (1 per narrow char, 2 per wide char).
    pub cols: u16,
    /// True when every character in `text` is printable ASCII (fast-path batched shaping).
    pub is_ascii: bool,
    pub text: String,
    /// Foreground `0xRRGGBB`, `None` = theme default.
    pub fg: Option<u32>,
    /// Background `0xRRGGBB`, `None` = transparent.
    pub bg: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButtonCode {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseEventKind {
    Down(MouseButtonCode),
    Up(MouseButtonCode),
    Drag(MouseButtonCode),
    Move,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MouseModifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// Cell-grid text selection in absolute content coordinates (0-based `(row, col)`
/// inclusive). Row 0 is the oldest retained scrollback line, so the selection stays
/// anchored to its text while the scrollback view moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSelection {
    pub anchor: (u16, u16),
    pub head: (u16, u16),
    pub dragging: bool,
}

impl TerminalSelection {
    /// Returns `(start, end)` ordered top-to-bottom, left-to-right.
    pub fn ordered(&self) -> ((u16, u16), (u16, u16)) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

/// Extracts the text covered by `selection` from plain-text grid rows (0-based).
/// Trims trailing whitespace on each selected line and joins lines with `\n`.
pub fn extract_selection_from_rows(rows: &[String], selection: TerminalSelection) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let ((start_row, start_col), (end_row, end_col)) = selection.ordered();
    let max_row = rows.len().saturating_sub(1);
    let r0 = (start_row as usize).min(max_row);
    let r1 = (end_row as usize).min(max_row);

    let mut out = Vec::with_capacity(r1 - r0 + 1);
    for (r, row) in rows.iter().enumerate().take(r1 + 1).skip(r0) {
        let chars: Vec<char> = row.chars().collect();
        if chars.is_empty() {
            out.push(String::new());
            continue;
        }
        let c0 = if r == r0 { start_col as usize } else { 0 };
        let c1 = if r == r1 {
            (end_col as usize).min(chars.len().saturating_sub(1))
        } else {
            chars.len().saturating_sub(1)
        };
        if c0 > c1 || c0 >= chars.len() {
            out.push(String::new());
        } else {
            let slice: String = chars[c0..=c1].iter().collect();
            out.push(slice.trim_end().to_string());
        }
    }
    out.join("\n")
}

/// Computes inclusive `(start_col, end_col)` of the word (or contiguous whitespace/punctuation)
/// around `col` on a single terminal row.
pub fn word_bounds_in_row(line: &str, col: u16) -> (u16, u16) {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return (col, col);
    }
    let idx = (col as usize).min(chars.len().saturating_sub(1));
    let is_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':');
    let target_word = is_word(chars[idx]);
    let target_space = chars[idx].is_whitespace();
    let same_class = |c: char| {
        if target_word {
            is_word(c)
        } else if target_space {
            c.is_whitespace()
        } else {
            !is_word(c) && !c.is_whitespace()
        }
    };
    let mut start = idx;
    while start > 0 && same_class(chars[start - 1]) {
        start -= 1;
    }
    let mut end = idx;
    while end + 1 < chars.len() && same_class(chars[end + 1]) {
        end += 1;
    }
    (start as u16, end as u16)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TermScreen {
    pub rows: Vec<Vec<TermSpan>>,
    pub cursor: (u16, u16),
    pub scrollback: usize,
    /// Absolute content row displayed as the top visible row.
    pub viewport_top: usize,
}

/// VSCode "Dark+" integrated terminal ANSI palette.
const ANSI_16: [u32; 16] = [
    0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666,
    0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
];

fn indexed_color(idx: u8) -> u32 {
    match idx {
        0..=15 => ANSI_16[idx as usize],
        16..=231 => {
            let i = idx - 16;
            let level = |n: u8| if n == 0 { 0u32 } else { 55 + 40 * n as u32 };
            (level(i / 36) << 16) | (level((i / 6) % 6) << 8) | level(i % 6)
        }
        _ => {
            let g = 8 + 10 * (idx as u32 - 232);
            (g << 16) | (g << 8) | g
        }
    }
}

fn map_color(c: vt100::Color) -> Option<u32> {
    match c {
        vt100::Color::Default => None,
        vt100::Color::Idx(i) => Some(indexed_color(i)),
        vt100::Color::Rgb(r, g, b) => Some(((r as u32) << 16) | ((g as u32) << 8) | b as u32),
    }
}

/// Minimum PTY height enforced by both layout calculation and PTY resize.
pub const MIN_TERMINAL_ROWS: u16 = 4;
/// Minimum PTY width enforced by both layout calculation and PTY resize.
pub const MIN_TERMINAL_COLS: u16 = 20;

/// `last_output_ms` value meaning no PTY output has arrived yet.
const NO_OUTPUT_MS: u64 = u64::MAX;
/// `exit_code` value meaning the child has not been observed to exit yet.
const EXIT_UNKNOWN: i32 = i32::MIN;

enum WriterMsg {
    Bytes(Vec<u8>),
    Shutdown,
}

pub struct TerminalSession {
    title: String,
    master: Box<dyn MasterPty + Send>,
    write_tx: mpsc::SyncSender<WriterMsg>,
    child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
    parser: Arc<Mutex<vt100::Parser>>,
    dirty: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    /// Monotonic origin for `last_output_ms`.
    start_instant: Instant,
    /// Elapsed ms since `start_instant` of the last non-empty PTY read.
    last_output_ms: Arc<AtomicU64>,
    /// Child exit status, or `EXIT_UNKNOWN` while running.
    exit_code: Arc<AtomicI32>,
    rows: u16,
    cols: u16,
    scroll_offset: usize,
    selection: Option<TerminalSelection>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ScanState {
    #[default]
    Ground,
    Esc,
    Csi,
    Osc,
    OscEsc,
}

#[derive(Debug, PartialEq, Eq)]
enum TerminalQuery {
    DeviceAttributesPrimary,
    DeviceAttributesSecondary,
    DeviceStatus,
    CursorPosition,
    XtVersion,
    OscColor { code: u8, st_bel: bool },
}

impl TerminalQuery {
    fn response(&self, cursor: (u16, u16)) -> Vec<u8> {
        match *self {
            // VT220-compatible Primary Device Attributes (DA1).
            Self::DeviceAttributesPrimary => b"\x1b[?62;c".to_vec(),
            // Secondary Device Attributes (DA2).
            Self::DeviceAttributesSecondary => b"\x1b[>0;0;0c".to_vec(),
            // Device Status Report: terminal OK.
            Self::DeviceStatus => b"\x1b[0n".to_vec(),
            // Cursor Position Report (1-based row;col).
            Self::CursorPosition => format!("\x1b[{};{}R", cursor.0 + 1, cursor.1 + 1).into_bytes(),
            // Terminal version string (XTVERSION).
            Self::XtVersion => b"\x1bP>|fastide\x1b\\".to_vec(),
            // Dark+ default foreground / background colors.
            Self::OscColor { code, st_bel } => {
                let rgb = if code == 10 {
                    "rgb:cccc/cccc/cccc"
                } else {
                    "rgb:1e1e/1e1e/1e1e"
                };
                let term = if st_bel { "\x07" } else { "\x1b\\" };
                format!("\x1b]{code};{rgb}{term}").into_bytes()
            }
        }
    }
}

/// Stateful scanner for terminal capability / status queries emitted by shells
/// (e.g. fish, zsh, starship, neovim). Answering these immediately avoids
/// multi-second startup timeouts while shells wait for DA1 / CPR / OSC replies.
#[derive(Debug, Default)]
struct QueryScanner {
    state: ScanState,
    buf: Vec<u8>,
}

impl QueryScanner {
    fn feed_byte(&mut self, b: u8) -> Option<TerminalQuery> {
        match self.state {
            ScanState::Ground => {
                if b == 0x1b {
                    self.state = ScanState::Esc;
                }
                None
            }
            ScanState::Esc => {
                match b {
                    b'[' => {
                        self.buf.clear();
                        self.state = ScanState::Csi;
                    }
                    b']' => {
                        self.buf.clear();
                        self.state = ScanState::Osc;
                    }
                    0x1b => {}
                    _ => self.state = ScanState::Ground,
                }
                None
            }
            ScanState::Csi => match b {
                0x40..=0x7e => {
                    self.state = ScanState::Ground;
                    match (self.buf.as_slice(), b) {
                        (b"" | b"0", b'c') => Some(TerminalQuery::DeviceAttributesPrimary),
                        (b">" | b">0", b'c') => Some(TerminalQuery::DeviceAttributesSecondary),
                        (b"5", b'n') => Some(TerminalQuery::DeviceStatus),
                        (b"6", b'n') => Some(TerminalQuery::CursorPosition),
                        (b">" | b">0", b'q') => Some(TerminalQuery::XtVersion),
                        _ => None,
                    }
                }
                0x20..=0x3f => {
                    if self.buf.len() < 32 {
                        self.buf.push(b);
                    }
                    None
                }
                0x1b => {
                    self.state = ScanState::Esc;
                    None
                }
                _ => {
                    self.state = ScanState::Ground;
                    None
                }
            },
            ScanState::Osc => match b {
                0x07 => {
                    self.state = ScanState::Ground;
                    self.match_osc(true)
                }
                0x1b => {
                    self.state = ScanState::OscEsc;
                    None
                }
                _ => {
                    if self.buf.len() <= 64 {
                        self.buf.push(b);
                    }
                    None
                }
            },
            ScanState::OscEsc => match b {
                b'\\' => {
                    self.state = ScanState::Ground;
                    self.match_osc(false)
                }
                b'[' => {
                    self.buf.clear();
                    self.state = ScanState::Csi;
                    None
                }
                b']' => {
                    self.buf.clear();
                    self.state = ScanState::Osc;
                    None
                }
                0x1b => {
                    self.state = ScanState::Esc;
                    None
                }
                _ => {
                    self.state = ScanState::Ground;
                    None
                }
            },
        }
    }

    fn match_osc(&self, st_bel: bool) -> Option<TerminalQuery> {
        match self.buf.as_slice() {
            b"10;?" => Some(TerminalQuery::OscColor { code: 10, st_bel }),
            b"11;?" => Some(TerminalQuery::OscColor { code: 11, st_bel }),
            _ => None,
        }
    }
}

fn kill_process_tree_sync(child: &Arc<Mutex<Box<dyn Child + Send + Sync>>>) -> bool {
    let pid = child.lock().ok().and_then(|c| c.process_id());
    if let Some(pid) = pid {
        #[cfg(unix)]
        {
            // Signal the entire PTY process group (negative PID) so descendants
            // holding the slave FD (e.g. dev servers, subshells) also exit.
            let pgrp = format!("-{pid}");
            let _ = std::process::Command::new("kill")
                .args(["-TERM", &pgrp])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let mut cmd = std::process::Command::new("taskkill");
            cmd.creation_flags(CREATE_NO_WINDOW);
            let _ = cmd
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    if let Ok(mut child) = child.lock() {
        let _ = child.kill();
        matches!(child.try_wait(), Ok(Some(_)))
    } else {
        true
    }
}

fn terminate_process_tree(child: &Arc<Mutex<Box<dyn Child + Send + Sync>>>) {
    if !kill_process_tree_sync(child) {
        if let Ok(mut child) = child.lock() {
            let _ = child.wait();
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        let _ = self.write_tx.try_send(WriterMsg::Shutdown);
        // Kill synchronously so shutdown / process::exit cannot leave orphaned
        // shells or descendants; only offload blocking `wait()` when still running.
        if !kill_process_tree_sync(&self.child) {
            let child = Arc::clone(&self.child);
            if thread::Builder::new()
                .name("fastide-pty-reaper".to_string())
                .spawn(move || {
                    if let Ok(mut child) = child.lock() {
                        let _ = child.wait();
                    }
                })
                .is_err()
            {
                if let Ok(mut child) = self.child.lock() {
                    let _ = child.wait();
                }
            }
        }
    }
}

fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(NO_OUTPUT_MS - 1)
}

/// Records the child's exit status once `try_wait` reports it. Non-blocking.
fn poll_exit_code(
    child: &Mutex<Box<dyn Child + Send + Sync>>,
    exit_code: &AtomicI32,
) -> Option<i32> {
    let known = exit_code.load(Ordering::Acquire);
    if known != EXIT_UNKNOWN {
        return Some(known);
    }
    if let Ok(mut child) = child.lock() {
        if let Ok(Some(status)) = child.try_wait() {
            // Clamp so a real code can never collide with the unknown sentinel.
            let code = status.exit_code().min(i32::MAX as u32) as i32;
            exit_code.store(code, Ordering::Release);
            return Some(code);
        }
    }
    None
}

/// Resolves the shell executable, arguments, and native working directory for
/// `TerminalSession::spawn`.
///
/// When `cwd` points inside a WSL UNC share (`\\wsl.localhost\<distro>\...` or
/// `\\wsl$\<distro>\...`), launches `wsl.exe -d <distro> --cd <linux_path>`
/// instead of PowerShell/cmd and clears native `cwd` so ConPTY does not fail on
/// UNC working directories.
pub fn resolve_shell_invocation(cwd: Option<&Path>) -> (String, Vec<String>, Option<PathBuf>) {
    if let Some(dir) = cwd {
        if let Some(wsl) = workspace::WslPath::parse(dir) {
            return (
                "wsl.exe".to_string(),
                workspace::wsl_shell_args(&wsl.distro, Some(&wsl.linux_path)),
                None,
            );
        }
    }
    (detect_shell(), Vec::new(), cwd.map(Path::to_path_buf))
}

impl TerminalSession {
    /// Spawns a new interactive shell inside a native PTY.
    pub fn spawn(cwd: Option<&Path>, rows: u16, cols: u16) -> Result<Self, String> {
        let (program, args, native_cwd) = resolve_shell_invocation(cwd);
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        Self::spawn_program(&program, &arg_refs, native_cwd.as_deref(), rows, cols)
    }

    /// Spawns an interactive shell inside a specific WSL distribution.
    pub fn spawn_wsl(
        distro: &str,
        linux_cwd: Option<&str>,
        rows: u16,
        cols: u16,
    ) -> Result<Self, String> {
        let args = workspace::wsl_shell_args(distro, linux_cwd);
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        Self::spawn_program("wsl.exe", &arg_refs, None, rows, cols)
    }

    /// Spawns `program` with `args` inside a native PTY.
    pub fn spawn_program(
        program: &str,
        args: &[&str],
        cwd: Option<&Path>,
        rows: u16,
        cols: u16,
    ) -> Result<Self, String> {
        let rows = rows.max(MIN_TERMINAL_ROWS);
        let cols = cols.max(MIN_TERMINAL_COLS);
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("openpty failed: {e}"))?;

        let mut cmd = CommandBuilder::new(program);
        for a in args {
            cmd.arg(a);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "fastide");
        if let Some(dir) = cwd {
            if dir.is_dir() {
                cmd.cwd(dir);
            }
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("could not start '{program}': {e}"))?;
        let child = Arc::new(Mutex::new(child));
        drop(pair.slave);

        let mut reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(e) => {
                terminate_process_tree(&child);
                return Err(format!("pty reader failed: {e}"));
            }
        };
        let mut pty_writer = match pair.master.take_writer() {
            Ok(w) => w,
            Err(e) => {
                terminate_process_tree(&child);
                return Err(format!("pty writer failed: {e}"));
            }
        };

        let (write_tx, write_rx) = mpsc::sync_channel::<WriterMsg>(512);
        let alive = Arc::new(AtomicBool::new(true));
        let alive_writer = Arc::clone(&alive);
        thread::spawn(move || {
            while let Ok(msg) = write_rx.recv() {
                let WriterMsg::Bytes(chunk) = msg else {
                    break;
                };
                if !alive_writer.load(Ordering::Acquire) {
                    break;
                }
                if pty_writer.write_all(&chunk).is_err() || pty_writer.flush().is_err() {
                    break;
                }
            }
        });

        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 2_000)));
        let dirty = Arc::new(AtomicBool::new(true));
        let start_instant = Instant::now();
        let last_output_ms = Arc::new(AtomicU64::new(NO_OUTPUT_MS));
        let exit_code = Arc::new(AtomicI32::new(EXIT_UNKNOWN));

        let parser_bg = Arc::clone(&parser);
        let write_tx_bg = write_tx.clone();
        let dirty_bg = Arc::clone(&dirty);
        let alive_bg = Arc::clone(&alive);
        let child_bg = Arc::clone(&child);
        let exit_bg = Arc::clone(&exit_code);
        let last_output_bg = Arc::clone(&last_output_ms);

        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut scanner = QueryScanner::default();
            let mut replies: Vec<Vec<u8>> = Vec::new();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        alive_bg.store(false, Ordering::Release);
                        poll_exit_code(&child_bg, &exit_bg);
                        dirty_bg.store(true, Ordering::Release);
                        break;
                    }
                    Ok(n) => {
                        last_output_bg.store(elapsed_ms(start_instant), Ordering::Release);
                        replies.clear();
                        let mut start = 0usize;
                        for (i, &byte) in buf[..n].iter().enumerate() {
                            if let Some(query) = scanner.feed_byte(byte) {
                                let cursor = if let Ok(mut p) = parser_bg.lock() {
                                    p.process(&buf[start..=i]);
                                    p.screen().cursor_position()
                                } else {
                                    (0, 0)
                                };
                                start = i + 1;
                                replies.push(query.response(cursor));
                            }
                        }
                        if start < n {
                            if let Ok(mut p) = parser_bg.lock() {
                                p.process(&buf[start..n]);
                            }
                        }
                        if !replies.is_empty() {
                            for reply in replies.drain(..) {
                                let _ = write_tx_bg.try_send(WriterMsg::Bytes(reply));
                            }
                        }
                        dirty_bg.store(true, Ordering::Release);
                    }
                }
            }
        });

        let title = Path::new(program)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("shell")
            .to_string();

        Ok(Self {
            title,
            master: pair.master,
            write_tx,
            child,
            parser,
            dirty,
            alive,
            start_instant,
            last_output_ms,
            exit_code,
            rows,
            cols,
            scroll_offset: 0,
            selection: None,
        })
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn set_title(&mut self, title: impl Into<String>) {
        let trimmed = title.into();
        let trimmed = trimmed.trim();
        if !trimmed.is_empty() {
            self.title = trimmed.to_string();
        }
    }

    pub fn size(&self) -> (u16, u16) {
        (self.rows, self.cols)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Milliseconds since the last non-empty PTY read, or `u64::MAX` if no output
    /// has arrived yet. Uses a monotonic clock.
    pub fn ms_since_last_output(&self) -> u64 {
        let last = self.last_output_ms.load(Ordering::Acquire);
        if last == NO_OUTPUT_MS {
            return NO_OUTPUT_MS;
        }
        elapsed_ms(self.start_instant).saturating_sub(last)
    }

    /// Child exit status once it has exited, `None` while it is still running.
    pub fn exit_code(&self) -> Option<i32> {
        poll_exit_code(&self.child, &self.exit_code)
    }

    /// Up to `max_lines` non-empty, trimmed lines from the bottom of the current
    /// VT100 screen, returned top to bottom.
    pub fn recent_non_empty_lines(&self, max_lines: usize) -> Vec<String> {
        if max_lines == 0 {
            return Vec::new();
        }
        let Ok(parser) = self.parser.lock() else {
            return Vec::new();
        };
        let screen = parser.screen();
        let (_, cols) = screen.size();
        let rows: Vec<String> = screen.rows(0, cols).collect();
        let mut lines: Vec<String> = rows
            .iter()
            .rev()
            .map(|row| row.trim())
            .filter(|row| !row.is_empty())
            .take(max_lines)
            .map(str::to_string)
            .collect();
        lines.reverse();
        lines
    }

    /// Whether the app asked for application cursor keys (`ESC O A` arrows).
    pub fn application_cursor(&self) -> bool {
        self.parser
            .lock()
            .map(|p| p.screen().application_cursor())
            .unwrap_or(false)
    }

    /// Whether the app enabled bracketed paste mode.
    pub fn bracketed_paste(&self) -> bool {
        self.parser
            .lock()
            .map(|p| p.screen().bracketed_paste())
            .unwrap_or(false)
    }

    /// Whether the app switched to the alternate screen buffer (typical for TUIs).
    pub fn alternate_screen(&self) -> bool {
        self.parser
            .lock()
            .map(|p| p.screen().alternate_screen())
            .unwrap_or(false)
    }

    /// Whether the running program currently has terminal mouse tracking enabled.
    pub fn mouse_tracking_enabled(&self) -> bool {
        self.parser
            .lock()
            .map(|p| p.screen().mouse_protocol_mode() != vt100::MouseProtocolMode::None)
            .unwrap_or(false)
    }

    /// Current local text selection in the visible terminal grid, if any.
    pub fn selection(&self) -> Option<TerminalSelection> {
        self.selection
    }

    /// Sets or clears the local text selection.
    pub fn set_selection(&mut self, selection: Option<TerminalSelection>) {
        self.selection = selection;
    }

    /// Clears any local text selection.
    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// Translates a visible viewport row into an absolute content row.
    pub fn absolute_row(&self, visible_row: u16) -> u16 {
        let Ok(mut parser) = self.parser.lock() else {
            return visible_row;
        };
        let (screen_rows, _) = parser.screen().size();
        let offset = parser.screen().scrollback();
        parser.set_scrollback(usize::MAX);
        let scrollback_len = parser.screen().scrollback();
        parser.set_scrollback(offset);
        let top = scrollback_len.saturating_sub(offset);
        let max_row = scrollback_len + screen_rows as usize;
        let abs = top + visible_row as usize;
        abs.min(max_row.saturating_sub(1)) as u16
    }

    /// Extracts the plain text covered by the current local selection, if any.
    pub fn selected_text(&self) -> Option<String> {
        let sel = self.selection?;
        let Ok(mut parser) = self.parser.lock() else {
            return None;
        };
        let (screen_rows, cols) = parser.screen().size();
        let previous_offset = parser.screen().scrollback();
        parser.set_scrollback(usize::MAX);
        let scrollback_len = parser.screen().scrollback();

        let ((start_row, start_col), (end_row, end_col)) = sel.ordered();
        let max_row = (scrollback_len + screen_rows as usize).saturating_sub(1);
        let r0 = start_row as usize;
        let r1 = (end_row as usize).min(max_row);
        if r0 > r1 {
            parser.set_scrollback(previous_offset);
            return None;
        }

        let mut rows = Vec::with_capacity(r1 - r0 + 1);
        for abs in r0..=r1 {
            if abs < scrollback_len {
                parser.set_scrollback(scrollback_len - abs);
                rows.push(parser.screen().rows(0, cols).next().unwrap_or_default());
            } else {
                parser.set_scrollback(0);
                rows.push(
                    parser
                        .screen()
                        .rows(0, cols)
                        .nth(abs - scrollback_len)
                        .unwrap_or_default(),
                );
            }
        }
        parser.set_scrollback(previous_offset);

        let relative = TerminalSelection {
            anchor: (0, start_col),
            head: ((r1 - r0) as u16, end_col),
            dragging: false,
        };
        let text = extract_selection_from_rows(&rows, relative);
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// Finds inclusive `(start_col, end_col)` of the word at `(row, col)` on the visible screen.
    pub fn word_bounds_at(&self, row: u16, col: u16) -> (u16, u16) {
        let line = {
            let Ok(parser) = self.parser.lock() else {
                return (col, col);
            };
            let screen = parser.screen();
            let (_, cols) = screen.size();
            let line = screen.rows(0, cols).nth(row as usize);
            line
        };
        if let Some(line) = line {
            word_bounds_in_row(&line, col)
        } else {
            (col, col)
        }
    }

    /// Encodes a terminal mouse event at 0-based `(row, col)` if the running app
    /// requested mouse tracking for this event kind.
    pub fn encode_mouse(
        &self,
        kind: MouseEventKind,
        row: u16,
        col: u16,
        mods: MouseModifiers,
    ) -> Option<Vec<u8>> {
        let (mode, encoding) = {
            let p = self.parser.lock().ok()?;
            let s = p.screen();
            (s.mouse_protocol_mode(), s.mouse_protocol_encoding())
        };

        use vt100::{MouseProtocolEncoding, MouseProtocolMode};

        let allowed = match (mode, kind) {
            (MouseProtocolMode::None, _) => false,
            (MouseProtocolMode::Press, MouseEventKind::Down(_)) => true,
            (MouseProtocolMode::Press, _) => false,
            (MouseProtocolMode::PressRelease, MouseEventKind::Down(_) | MouseEventKind::Up(_)) => {
                true
            }
            (MouseProtocolMode::PressRelease, _) => false,
            (
                MouseProtocolMode::ButtonMotion,
                MouseEventKind::Down(_) | MouseEventKind::Up(_) | MouseEventKind::Drag(_),
            ) => true,
            (MouseProtocolMode::ButtonMotion, MouseEventKind::Move) => false,
            (MouseProtocolMode::AnyMotion, _) => true,
        };
        if !allowed {
            return None;
        }

        let button_bits = |b: MouseButtonCode| -> u8 {
            match b {
                MouseButtonCode::Left => 0,
                MouseButtonCode::Middle => 1,
                MouseButtonCode::Right => 2,
                MouseButtonCode::WheelUp => 64,
                MouseButtonCode::WheelDown => 65,
            }
        };

        let mut cb = match kind {
            MouseEventKind::Down(b) => button_bits(b),
            MouseEventKind::Up(b) => match encoding {
                MouseProtocolEncoding::Sgr => button_bits(b),
                _ => 3,
            },
            MouseEventKind::Drag(b) => button_bits(b) | 32,
            MouseEventKind::Move => 3 | 32,
        };
        if mods.shift {
            cb |= 4;
        }
        if mods.alt {
            cb |= 8;
        }
        if mods.ctrl {
            cb |= 16;
        }

        let x = col.saturating_add(1);
        let y = row.saturating_add(1);

        match encoding {
            MouseProtocolEncoding::Sgr => {
                let suffix = match kind {
                    MouseEventKind::Up(_) => 'm',
                    _ => 'M',
                };
                Some(format!("\x1b[<{cb};{x};{y}{suffix}").into_bytes())
            }
            MouseProtocolEncoding::Default | MouseProtocolEncoding::Utf8 => {
                let bx = (x.min(223) as u8).saturating_add(32);
                let by = (y.min(223) as u8).saturating_add(32);
                Some(vec![0x1b, b'[', b'M', cb.saturating_add(32), bx, by])
            }
        }
    }

    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn write_input(&mut self, bytes: &[u8]) -> Result<(), String> {
        if !self.is_alive() {
            return Err("terminal process has exited".to_string());
        }
        if self.scroll_offset != 0 {
            self.scroll_offset = 0;
            if let Ok(mut p) = self.parser.lock() {
                p.set_scrollback(0);
            }
        }
        self.write_tx
            .try_send(WriterMsg::Bytes(bytes.to_vec()))
            .map_err(|err| match err {
                mpsc::TrySendError::Full(_) => "pty input queue full".to_string(),
                mpsc::TrySendError::Disconnected(_) => "pty writer closed".to_string(),
            })
    }

    /// Scrolls the scrollback view; positive `delta` moves towards older output.
    /// The local selection uses absolute content rows, so it stays attached to its
    /// text and survives arbitrary scrolling without clamping or clearing.
    pub fn scroll_by(&mut self, delta: isize) {
        let next = (self.scroll_offset as isize + delta).max(0) as usize;
        if let Ok(mut p) = self.parser.lock() {
            p.set_scrollback(next);
            self.scroll_offset = p.screen().scrollback();
        }
        self.dirty.store(true, Ordering::Release);
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(MIN_TERMINAL_ROWS);
        let cols = cols.max(MIN_TERMINAL_COLS);
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        if let Ok(mut p) = self.parser.lock() {
            p.set_size(rows, cols);
        }
        self.dirty.store(true, Ordering::Release);
    }

    /// Plain-text visible lines (used by tests and accessibility).
    pub fn snapshot(&self) -> (Vec<String>, (u16, u16)) {
        let screen = self.screen(false);
        let lines = screen
            .rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|s| s.text.as_str())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect();
        (lines, screen.cursor)
    }

    /// Styled snapshot of the visible screen. With `show_cursor`, the cursor
    /// cell is rendered inverted.
    pub fn screen(&self, show_cursor: bool) -> TermScreen {
        let Ok(mut parser) = self.parser.lock() else {
            return TermScreen::default();
        };
        let offset = parser.screen().scrollback();
        parser.set_scrollback(usize::MAX);
        let scrollback_len = parser.screen().scrollback();
        parser.set_scrollback(offset);
        let viewport_top = scrollback_len.saturating_sub(offset);
        let screen = parser.screen();
        let (rows, cols) = screen.size();
        let cursor = screen.cursor_position();
        let draw_cursor = show_cursor && !screen.hide_cursor() && screen.scrollback() == 0;

        let mut out_rows = Vec::with_capacity(rows as usize);
        for r in 0..rows {
            let mut spans: Vec<TermSpan> = Vec::new();
            for c in 0..cols {
                let Some(cell) = screen.cell(r, c) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let cell_width: u16 = if cell.is_wide() { 2 } else { 1 };
                let is_cursor_cell = draw_cursor && r == cursor.0 && c == cursor.1;
                let has_contents = cell.has_contents();
                let mut fg = map_color(cell.fgcolor());
                let mut bg = map_color(cell.bgcolor());
                if cell.inverse() {
                    let f = fg.unwrap_or(0xcccccc);
                    let b = bg.unwrap_or(0x1e1e1e);
                    fg = Some(b);
                    bg = Some(f);
                }
                if is_cursor_cell {
                    fg = Some(0x1e1e1e);
                    bg = Some(0xcccccc);
                }
                let underline = cell.underline();
                // Skip completely blank default cells so we don't allocate or shape empty rows.
                if !has_contents && bg.is_none() && !underline {
                    continue;
                }

                let bold = cell.bold();
                let italic = cell.italic();
                if !has_contents {
                    match spans.last_mut() {
                        Some(last)
                            if last.is_ascii
                                && last.col + last.cols == c
                                && last.fg == fg
                                && last.bg == bg
                                && last.bold == bold
                                && last.italic == italic
                                && last.underline == underline =>
                        {
                            last.text.push(' ');
                            last.cols += 1;
                        }
                        _ => spans.push(TermSpan {
                            col: c,
                            cols: 1,
                            is_ascii: true,
                            text: " ".to_string(),
                            fg,
                            bg,
                            bold,
                            italic,
                            underline,
                        }),
                    }
                    continue;
                }

                let text = cell.contents();
                let is_ascii = cell_width == 1
                    && text.len() == 1
                    && text.as_bytes()[0].is_ascii()
                    && !text.as_bytes()[0].is_ascii_control();

                match spans.last_mut() {
                    Some(last)
                        if is_ascii
                            && last.is_ascii
                            && last.col + last.cols == c
                            && last.fg == fg
                            && last.bg == bg
                            && last.bold == bold
                            && last.italic == italic
                            && last.underline == underline =>
                    {
                        last.text.push_str(&text);
                        last.cols += 1;
                    }
                    _ => spans.push(TermSpan {
                        col: c,
                        cols: cell_width,
                        is_ascii,
                        text,
                        fg,
                        bg,
                        bold,
                        italic,
                        underline,
                    }),
                }
            }
            out_rows.push(spans);
        }

        TermScreen {
            rows: out_rows,
            cursor,
            scrollback: screen.scrollback(),
            viewport_top,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for(session: &TerminalSession, needle: &str) -> bool {
        for _ in 0..80 {
            let (lines, _) = session.snapshot();
            if lines.iter().any(|l| l.contains(needle)) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        false
    }

    #[test]
    fn detects_a_shell() {
        assert!(!detect_shell().is_empty());
    }

    #[test]
    fn resolves_wsl_shell_invocation_for_unc_paths() {
        let (prog, args, native_cwd) =
            resolve_shell_invocation(Some(Path::new(r"\\wsl.localhost\Ubuntu\home\dev\proj")));
        assert_eq!(prog, "wsl.exe");
        assert_eq!(args, vec!["-d", "Ubuntu", "--cd", "/home/dev/proj"]);
        assert!(native_cwd.is_none());

        let (prog2, args2, native_cwd2) =
            resolve_shell_invocation(Some(Path::new(r"\\?\UNC\wsl$\Debian\srv")));
        assert_eq!(prog2, "wsl.exe");
        assert_eq!(args2, vec!["-d", "Debian", "--cd", "/srv"]);
        assert!(native_cwd2.is_none());

        let local = Path::new("/tmp");
        let (prog3, args3, native_cwd3) = resolve_shell_invocation(Some(local));
        assert_eq!(prog3, detect_shell());
        assert!(args3.is_empty());
        assert_eq!(native_cwd3.as_deref(), Some(local));
    }

    #[test]
    fn pty_runs_command_and_updates_vt_screen() {
        let session =
            TerminalSession::spawn_program("/bin/sh", &["-c", "echo fastide-pty-ok"], None, 12, 80)
                .unwrap();
        assert!(wait_for(&session, "fastide-pty-ok"));
    }

    #[test]
    fn interactive_input_and_ansi_colors() {
        let mut session = TerminalSession::spawn_program("/bin/sh", &[], None, 12, 80).unwrap();
        session
            .write_input(b"printf '\\033[31mred\\033[0m ok\\n'\r")
            .unwrap();
        assert!(wait_for(&session, "red ok"));

        let screen = session.screen(false);
        let red_span = screen
            .rows
            .iter()
            .flatten()
            .find(|s| s.text == "red")
            .expect("span with exactly the red output");
        assert_eq!(red_span.fg, Some(0xcd3131));
    }

    fn wait_for_exit(session: &TerminalSession) -> Option<i32> {
        for _ in 0..200 {
            if let Some(code) = session.exit_code() {
                return Some(code);
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        None
    }

    #[test]
    fn running_session_has_no_output_and_no_exit_code() {
        let session =
            TerminalSession::spawn_program("/bin/sh", &["-c", "sleep 30"], None, 12, 80).unwrap();
        assert!(session.is_alive());
        assert_eq!(session.exit_code(), None);
        assert_eq!(session.ms_since_last_output(), u64::MAX);
    }

    #[test]
    fn output_updates_activity_clock_and_exit_code_reports_status() {
        let session = TerminalSession::spawn_program(
            "/bin/sh",
            &["-c", "echo fastide-activity; exit 3"],
            None,
            12,
            80,
        )
        .unwrap();
        assert_eq!(wait_for_exit(&session), Some(3));
        // The reader thread flips `alive` on EOF, which may land after the exit is seen.
        let mut alive = session.is_alive();
        for _ in 0..200 {
            if !alive {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
            alive = session.is_alive();
        }
        assert!(!alive);
        assert!(wait_for(&session, "fastide-activity"));
        assert!(session.ms_since_last_output() < 10_000);
    }

    #[test]
    fn activity_clock_grows_while_output_is_idle() {
        let session = TerminalSession::spawn_program(
            "/bin/sh",
            &["-c", "printf ping; sleep 30"],
            None,
            12,
            80,
        )
        .unwrap();
        assert!(wait_for(&session, "ping"));
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(session.ms_since_last_output() >= 100);
    }

    #[test]
    fn clean_exit_reports_zero() {
        let session =
            TerminalSession::spawn_program("/bin/sh", &["-c", "true"], None, 12, 80).unwrap();
        assert_eq!(wait_for_exit(&session), Some(0));
    }

    #[test]
    fn recent_non_empty_lines_returns_bottom_lines_in_order() {
        let session = TerminalSession::spawn_program(
            "/bin/sh",
            &["-c", "printf 'alpha\\n\\n  beta  \\n\\ngamma\\n'; sleep 30"],
            None,
            12,
            80,
        )
        .unwrap();
        assert!(wait_for(&session, "gamma"));
        assert_eq!(session.recent_non_empty_lines(2), vec!["beta", "gamma"]);
        assert_eq!(
            session.recent_non_empty_lines(10),
            vec!["alpha", "beta", "gamma"]
        );
        assert!(session.recent_non_empty_lines(0).is_empty());
    }

    #[test]
    fn spawn_reports_missing_program() {
        let err = TerminalSession::spawn_program("/definitely/not/a/shell", &[], None, 10, 40)
            .err()
            .expect("spawn must fail");
        assert!(err.contains("could not start"));
    }

    #[test]
    fn palette_covers_cube_and_grayscale() {
        assert_eq!(indexed_color(1), 0xcd3131);
        assert_eq!(indexed_color(16), 0x000000);
        assert_eq!(indexed_color(231), 0xffffff);
        assert_eq!(indexed_color(232), 0x080808);
    }

    #[test]
    fn query_scanner_detects_fish_startup_probes_across_chunks() {
        let mut scanner = QueryScanner::default();
        let probe = b"\x1b[?u\x1b[>0q\x1b]11;?\x1b\\\x1b[6n\x1b[0c\x1b]10;?\x07";
        let mut found = Vec::new();
        for &byte in probe {
            if let Some(q) = scanner.feed_byte(byte) {
                found.push(q);
            }
        }
        assert_eq!(
            found,
            vec![
                TerminalQuery::XtVersion,
                TerminalQuery::OscColor {
                    code: 11,
                    st_bel: false,
                },
                TerminalQuery::CursorPosition,
                TerminalQuery::DeviceAttributesPrimary,
                TerminalQuery::OscColor {
                    code: 10,
                    st_bel: true,
                },
            ]
        );
        assert_eq!(TerminalQuery::CursorPosition.response((2, 4)), b"\x1b[3;5R");
    }

    #[test]
    fn pty_answers_da1_query_immediately() {
        // Ask the terminal for DA1 (ESC [ 0 c) and echo back that we got a reply.
        let script = "stty raw -echo; printf '\\033[0c'; dd bs=1 count=7 2>/dev/null | grep -q '62;c' && echo DA1_OK";
        let session =
            TerminalSession::spawn_program("/bin/sh", &["-c", script], None, 12, 80).unwrap();
        assert!(wait_for(&session, "DA1_OK"));
    }

    #[test]
    fn screen_keeps_exact_grid_columns_for_box_drawing_and_sgr_mouse() {
        let mut session = TerminalSession::spawn_program("/bin/sh", &[], None, 12, 40).unwrap();
        // Enable SGR mouse tracking (1000 + 1006) and print a box-drawing line.
        session
            .write_input(b"printf '\\033[?1000h\\033[?1006h\\033[2J\\033[H\\xe2\\x94\\x8c\\xe2\\x94\\x80ok\\xe2\\x94\\x80\\xe2\\x94\\x90'\r")
            .unwrap();
        assert!(wait_for(&session, "┌─ok─┐"));

        let screen = session.screen(false);
        let row0 = &screen.rows[0];
        let ok_span = row0.iter().find(|s| s.text == "ok").expect("ok span");
        assert_eq!(ok_span.col, 2);
        assert_eq!(ok_span.cols, 2);
        assert!(ok_span.is_ascii);

        let right_corner = row0.iter().find(|s| s.text == "┐").expect("right corner");
        assert_eq!(right_corner.col, 5);
        assert_eq!(right_corner.cols, 1);
        assert!(!right_corner.is_ascii);

        let down = session.encode_mouse(
            MouseEventKind::Down(MouseButtonCode::Left),
            3,
            7,
            MouseModifiers::default(),
        );
        assert_eq!(down, Some(b"\x1b[<0;8;4M".to_vec()));

        let up = session.encode_mouse(
            MouseEventKind::Up(MouseButtonCode::Left),
            3,
            7,
            MouseModifiers::default(),
        );
        assert_eq!(up, Some(b"\x1b[<0;8;4m".to_vec()));
        assert!(session.mouse_tracking_enabled());
    }

    #[test]
    fn selection_ordering_and_text_extraction() {
        let rows = vec![
            "hello world   ".to_string(),
            "second line   ".to_string(),
            "third row     ".to_string(),
        ];

        // Forward single-line selection.
        let sel = TerminalSelection {
            anchor: (0, 6),
            head: (0, 10),
            dragging: false,
        };
        assert_eq!(extract_selection_from_rows(&rows, sel), "world");

        // Backward multi-line selection (dragged bottom-right to top-left).
        let rev = TerminalSelection {
            anchor: (2, 4),
            head: (0, 6),
            dragging: false,
        };
        assert_eq!(rev.ordered(), ((0, 6), (2, 4)));
        assert_eq!(
            extract_selection_from_rows(&rows, rev),
            "world\nsecond line\nthird"
        );
    }

    #[test]
    fn selection_survives_scrolling_and_extracts_offscreen_text() {
        let script = "for i in $(seq -w 1 40); do echo line-$i; done; sleep 30";
        let mut session =
            TerminalSession::spawn_program("/bin/sh", &["-c", script], None, 12, 80).unwrap();
        assert!(wait_for(&session, "line-40"));

        // Select "line-05" in the scrollback view (5th oldest line, 0-based row 4).
        let sel = TerminalSelection {
            anchor: (4, 0),
            head: (4, 6),
            dragging: true,
        };
        session.set_selection(Some(sel));
        assert_eq!(session.selected_text().as_deref(), Some("line-05"));

        // Scrolling far away keeps the same text selected, even fully offscreen.
        session.scroll_by(30);
        assert_eq!(session.selection(), Some(sel));
        assert_eq!(session.selected_text().as_deref(), Some("line-05"));

        session.scroll_by(-30);
        assert_eq!(session.selection(), Some(sel));
        assert_eq!(session.selected_text().as_deref(), Some("line-05"));

        // Scrollback row mapping follows the visible viewport.
        let top = session.screen(false);
        assert_eq!(top.viewport_top, session.screen(false).viewport_top);
        assert_eq!(session.absolute_row(0) as usize, top.viewport_top);
    }

    #[test]
    fn word_bounds_selects_identifiers_and_paths() {
        let line = "error: src/main.rs:42 failed";
        assert_eq!(word_bounds_in_row(line, 12), (7, 20)); // "src/main.rs:42"
        assert_eq!(word_bounds_in_row(line, 23), (22, 27)); // "failed"
    }

    #[test]
    fn resize_clamps_to_minimum_dimensions() {
        let mut session =
            TerminalSession::spawn_program("/bin/sh", &["-c", "sleep 5"], None, 1, 5).unwrap();
        assert_eq!(session.size(), (MIN_TERMINAL_ROWS, MIN_TERMINAL_COLS));
        session.resize(2, 10);
        assert_eq!(session.size(), (MIN_TERMINAL_ROWS, MIN_TERMINAL_COLS));
    }

    #[test]
    fn drop_terminates_child_process_tree() {
        let session = TerminalSession::spawn_program(
            "/bin/sh",
            &["-c", "echo READY; sleep 30 & wait"],
            None,
            12,
            80,
        )
        .unwrap();
        assert!(wait_for(&session, "READY"));
        let start = Instant::now();
        drop(session);
        // Drop must offload cleanup and return immediately without blocking UI.
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }
}
