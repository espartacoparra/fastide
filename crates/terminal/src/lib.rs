//! Pure PTY + VT100 terminal session (zero UI framework dependencies).

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};

/// Detects the user's preferred interactive shell.
pub fn detect_shell() -> String {
    if let Ok(shell) = std::env::var("SHELL") {
        if !shell.trim().is_empty() && Path::new(&shell).exists() {
            return shell;
        }
    }
    for candidate in ["/bin/bash", "/bin/zsh", "/bin/sh"] {
        if Path::new(candidate).exists() {
            return candidate.to_string();
        }
    }
    "sh".to_string()
}

pub struct TerminalSession {
    title: String,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    parser: Arc<Mutex<vt100::Parser>>,
    dirty: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    rows: u16,
    cols: u16,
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
        if let Some(dir) = cwd {
            if dir.is_dir() {
                cmd.cwd(dir);
            }
        }

        let _child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("spawn shell failed: {e}"))?;
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("pty reader failed: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("pty writer failed: {e}"))?;

        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 1_000)));
        let dirty = Arc::new(AtomicBool::new(true));
        let alive = Arc::new(AtomicBool::new(true));

        let parser_bg = Arc::clone(&parser);
        let dirty_bg = Arc::clone(&dirty);
        let alive_bg = Arc::clone(&alive);

        thread::spawn(move || {
            let mut buf = [0u8; 4096];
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
            parser,
            dirty,
            alive,
            rows,
            cols,
        })
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn write_input(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.writer
            .write_all(bytes)
            .and_then(|()| self.writer.flush())
            .map_err(|e| format!("pty write failed: {e}"))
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

    /// Returns visible screen lines plus cursor `(row, col)`.
    pub fn snapshot(&self) -> (Vec<String>, (u16, u16)) {
        let Ok(parser) = self.parser.lock() else {
            return (Vec::new(), (0, 0));
        };
        let screen = parser.screen();
        let (rows, cols) = screen.size();
        let mut lines = Vec::with_capacity(rows as usize);
        for r in 0..rows {
            let mut line = String::with_capacity(cols as usize);
            for c in 0..cols {
                if let Some(cell) = screen.cell(r, c) {
                    let s = cell.contents();
                    if s.is_empty() {
                        line.push(' ');
                    } else {
                        line.push_str(&s);
                    }
                }
            }
            lines.push(line.trim_end().to_string());
        }
        (lines, screen.cursor_position())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_a_shell() {
        assert!(!detect_shell().is_empty());
    }

    #[test]
    fn pty_runs_command_and_updates_vt_screen() {
        let session =
            TerminalSession::spawn_program("/bin/sh", &["-c", "echo fastide-pty-ok"], None, 12, 80)
                .unwrap();

        let mut saw = false;
        for _ in 0..40 {
            let (lines, _) = session.snapshot();
            if lines.iter().any(|l| l.contains("fastide-pty-ok")) {
                saw = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(saw, "expected PTY output in VT100 screen snapshot");
    }
}
