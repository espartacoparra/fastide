//! Pure PTY + VT100 terminal session (zero UI framework dependencies).

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

/// Detects the user's preferred interactive shell.
pub fn detect_shell() -> String {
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

/// A run of identically styled terminal cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermSpan {
    pub text: String,
    /// Foreground `0xRRGGBB`, `None` = theme default.
    pub fg: Option<u32>,
    /// Background `0xRRGGBB`, `None` = transparent.
    pub bg: Option<u32>,
    pub bold: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TermScreen {
    pub rows: Vec<Vec<TermSpan>>,
    pub cursor: (u16, u16),
    pub scrollback: usize,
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

pub struct TerminalSession {
    title: String,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    parser: Arc<Mutex<vt100::Parser>>,
    dirty: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    rows: u16,
    cols: u16,
    scroll_offset: usize,
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

impl TerminalSession {
    /// Spawns a new interactive shell inside a native PTY.
    pub fn spawn(cwd: Option<&Path>, rows: u16, cols: u16) -> Result<Self, String> {
        let shell = detect_shell();
        Self::spawn_program(&shell, &[], cwd, rows, cols)
    }

    /// Spawns `program` with `args` inside a native PTY.
    pub fn spawn_program(
        program: &str,
        args: &[&str],
        cwd: Option<&Path>,
        rows: u16,
        cols: u16,
    ) -> Result<Self, String> {
        let rows = rows.max(4);
        let cols = cols.max(20);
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
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("pty reader failed: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("pty writer failed: {e}"))?;

        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 2_000)));
        let dirty = Arc::new(AtomicBool::new(true));
        let alive = Arc::new(AtomicBool::new(true));

        let parser_bg = Arc::clone(&parser);
        let dirty_bg = Arc::clone(&dirty);
        let alive_bg = Arc::clone(&alive);

        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        alive_bg.store(false, Ordering::Release);
                        dirty_bg.store(true, Ordering::Release);
                        break;
                    }
                    Ok(n) => {
                        if let Ok(mut p) = parser_bg.lock() {
                            p.process(&buf[..n]);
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
            writer,
            child,
            parser,
            dirty,
            alive,
            rows,
            cols,
            scroll_offset: 0,
        })
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn size(&self) -> (u16, u16) {
        (self.rows, self.cols)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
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

    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn write_input(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.scroll_offset != 0 {
            self.scroll_offset = 0;
            if let Ok(mut p) = self.parser.lock() {
                p.set_scrollback(0);
            }
        }
        self.writer
            .write_all(bytes)
            .and_then(|()| self.writer.flush())
            .map_err(|e| format!("pty write failed: {e}"))
    }

    /// Scrolls the scrollback view; positive `delta` moves towards older output.
    pub fn scroll_by(&mut self, delta: isize) {
        let next = (self.scroll_offset as isize + delta).max(0) as usize;
        if let Ok(mut p) = self.parser.lock() {
            p.set_scrollback(next);
            self.scroll_offset = p.screen().scrollback();
        }
        self.dirty.store(true, Ordering::Release);
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(4);
        let cols = cols.max(20);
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
        let Ok(parser) = self.parser.lock() else {
            return TermScreen::default();
        };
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
                let mut text = cell.contents();
                if text.is_empty() {
                    text = " ".to_string();
                }
                let mut fg = map_color(cell.fgcolor());
                let mut bg = map_color(cell.bgcolor());
                if cell.inverse() {
                    let f = fg.unwrap_or(0xcccccc);
                    let b = bg.unwrap_or(0x1e1e1e);
                    fg = Some(b);
                    bg = Some(f);
                }
                if draw_cursor && r == cursor.0 && c == cursor.1 {
                    fg = Some(0x1e1e1e);
                    bg = Some(0xcccccc);
                }
                let bold = cell.bold();
                let underline = cell.underline();

                match spans.last_mut() {
                    Some(last)
                        if last.fg == fg
                            && last.bg == bg
                            && last.bold == bold
                            && last.underline == underline =>
                    {
                        last.text.push_str(&text);
                    }
                    _ => spans.push(TermSpan {
                        text,
                        fg,
                        bg,
                        bold,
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
}
