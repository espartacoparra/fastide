mod app;
mod editor;
mod layout;
mod memory;
mod session;
mod text_input;
mod theme_ext;
mod ui;

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use crate::app::TuiApp;

fn restore_terminal() {
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(
        stdout,
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste
    );
}

fn main() -> io::Result<()> {
    memory::configure_allocator();

    let raw_args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let cli_paths: Vec<PathBuf> = raw_args.iter().map(PathBuf::from).collect();
    let mut app = TuiApp::new(cli_paths);

    // Ensure raw mode & alternate screen are always restored on panic.
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let result = run_loop(&mut terminal, &mut app);
    restore_terminal();

    // Apply a confirmed self-update only after the alternate screen is gone.
    if let Some(info) = app.take_pending_update() {
        if let Err(err) = git::updater::run_tui_update(&info, &raw_args) {
            eprintln!("Update failed: {err}");
        }
    }
    result
}

fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut TuiApp,
) -> io::Result<()> {
    const TICK_RATE: Duration = Duration::from_millis(30);
    let mut tick_count: u64 = 0;
    let mut last_tick = Instant::now();

    loop {
        if app.dirty_ui {
            terminal.draw(|frame| ui::draw(frame, app))?;
            app.dirty_ui = false;
        }
        if app.should_quit {
            break;
        }

        let timeout = TICK_RATE.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)? {
            // Drain a bounded burst of queued events before redrawing so fast
            // scroll/mouse streams never starve ticks or cause lag.
            let mut processed = 0usize;
            loop {
                match event::read()? {
                    Event::Key(key) => app.handle_key(key),
                    Event::Mouse(mouse) => app.handle_mouse(mouse),
                    Event::Resize(_, _) => {
                        app.dirty_ui = true;
                    }
                    Event::Paste(text) => app.handle_paste(&text),
                    _ => {}
                }
                processed += 1;
                if app.should_quit || processed >= 32 || !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }

        if last_tick.elapsed() >= TICK_RATE {
            tick_count = tick_count.wrapping_add(1);
            app.tick(tick_count);
            last_tick = Instant::now();
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;

    #[test]
    fn renders_workbench_at_wide_and_narrow_sizes() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        if let Some(ed) = app.active_editor_mut() {
            ed.insert_text("fn main() {\n    println!(\"hello fastide\");\n}\n");
        }

        for (w, h) in [(120, 40), (80, 24), (40, 12)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
        }
    }

    #[test]
    fn palette_find_and_tabs_work_end_to_end() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        // Type into editor
        app.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        assert_eq!(app.active_editor().unwrap().buffer.text(), "hi");

        // Open new tab (Ctrl+N) and switch back
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_tab, 1);

        // Open Command Palette (F1) and close with Esc
        app.handle_key(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE));
        assert_eq!(app.focus, app::FocusPane::Palette);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.focus, app::FocusPane::Editor);
    }

    #[test]
    fn theme_and_workspace_persist_across_reopen() {
        let base =
            std::env::temp_dir().join(format!("fastide-tui-e2e-persist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws_a = base.join("ws-a");
        let ws_b = base.join("ws-b");
        std::fs::create_dir_all(&ws_a).unwrap();
        std::fs::create_dir_all(&ws_b).unwrap();
        let session_file = base.join("tui-session.conf");

        // 1. Launch on ws_a, select Tokyo Night theme, switch to ws_b via Open Folder, then quit.
        let mut app = TuiApp::new_with_session_path(vec![ws_a.clone()], Some(session_file.clone()));
        app.execute_command("view.theme");
        for ch in "Tokyo Night".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.theme.name, "Tokyo Night");

        app.execute_command("workspace.openFolder");
        for ch in ws_b.to_string_lossy().chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            app.workspace_dir().map(std::path::Path::to_path_buf),
            Some(ws_b.canonicalize().unwrap())
        );

        app.execute_command("app.quit");
        assert!(app.should_quit);
        drop(app);

        let expected_cwd = std::env::current_dir()
            .ok()
            .map(|p| p.canonicalize().unwrap_or(p));

        // 2. Reopen with no CLI paths: should open in current working directory and restore Tokyo Night.
        let reopened = TuiApp::new_with_session_path(Vec::new(), Some(session_file.clone()));
        assert_eq!(reopened.theme.name, "Tokyo Night");
        assert_eq!(
            reopened.workspace_dir().map(std::path::Path::to_path_buf),
            expected_cwd
        );

        // 3. Reopen with explicit CLI path ws_a: CLI wins over cwd.
        let cli_override =
            TuiApp::new_with_session_path(vec![ws_a.clone()], Some(session_file.clone()));
        assert_eq!(
            cli_override
                .workspace_dir()
                .map(std::path::Path::to_path_buf),
            Some(ws_a.canonicalize().unwrap())
        );
        drop(cli_override);

        let reopened_after_cli = TuiApp::new_with_session_path(Vec::new(), Some(session_file));
        assert_eq!(
            reopened_after_cli
                .workspace_dir()
                .map(std::path::Path::to_path_buf),
            expected_cwd
        );
        assert_eq!(reopened_after_cli.theme.name, "Tokyo Night");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn layout_config_modal_persists_and_renders_all_presets() {
        let base =
            std::env::temp_dir().join(format!("fastide-tui-e2e-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let session_file = base.join("tui-session.conf");

        let mut app = TuiApp::new_with_session_path(vec![base.clone()], Some(session_file.clone()));

        // Render every selectable preset at wide and narrow sizes without panicking.
        for preset in layout::TuiLayoutPreset::SELECTABLE {
            app.apply_layout_preset(preset);
            for (w, h) in [(120, 40), (80, 24), (40, 12)] {
                let backend = TestBackend::new(w, h);
                let mut terminal = Terminal::new(backend).unwrap();
                terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
            }
        }

        // Open Customize Layout modal via Alt+L and customize explorer/git/tab bar.
        app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::ALT));
        assert_eq!(app.focus, app::FocusPane::Palette);
        assert_eq!(app.palette_mode, app::PaletteMode::LayoutConfig);

        // Render modal itself
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();

        // Row 0 (Preset): currently Minimal -> Right cycles to Classic (Explorer Left, Git Right)
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.layout.preset, layout::TuiLayoutPreset::Classic);

        // Row 1 (Explorer Position): Left -> Right
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.layout.explorer, layout::PanelPosition::Right);
        assert_eq!(app.layout.preset, layout::TuiLayoutPreset::Custom);

        // Row 2 (Git Position): Right -> Hidden -> Left
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.layout.git, layout::PanelPosition::Left);

        // Row 3 (Left Sidebar Width): 28 -> 30
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.layout.left_width, 30);

        // Row 4 (Right Sidebar Width): 28 -> 32
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.layout.right_width, 32);

        // Row 5 (Terminal Position): Bottom -> Right
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(
            app.layout.terminal_position,
            layout::TerminalPosition::Right
        );

        // Row 6 (Terminal Size): 40 -> 42 cols
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.layout.terminal_width, 42);

        // Row 7 (Tab Bar): Shown -> Hidden
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert!(!app.layout.show_tab_bar);

        // Close modal with Esc
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.focus, app::FocusPane::Editor);

        // Verify Git renders on Left and Explorer renders on Right of the editor.
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
        assert!(app.layout_rects.git_sidebar.width > 0);
        assert!(app.layout_rects.git_sidebar.x < app.layout_rects.editor.x);
        assert!(app.layout_rects.sidebar.x > app.layout_rects.editor.x);
        assert_eq!(app.layout_rects.tab_bar.height, 0);

        // Reopen with same session file and confirm layout restored.
        drop(app);
        let reopened = TuiApp::new_with_session_path(Vec::new(), Some(session_file));
        assert_eq!(reopened.layout.explorer, layout::PanelPosition::Right);
        assert_eq!(reopened.layout.git, layout::PanelPosition::Left);
        assert_eq!(reopened.layout.left_width, 30);
        assert_eq!(reopened.layout.right_width, 32);
        assert_eq!(
            reopened.layout.terminal_position,
            layout::TerminalPosition::Right
        );
        assert_eq!(reopened.layout.terminal_width, 42);
        assert!(!reopened.layout.show_tab_bar);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn layout_preset_picker_live_previews_and_reverts_on_escape() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        assert_eq!(app.layout.preset, layout::TuiLayoutPreset::Classic);

        // Open Select Layout Preset picker via Alt+P
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::ALT));
        assert_eq!(app.focus, app::FocusPane::Palette);
        assert_eq!(app.palette_mode, app::PaletteMode::LayoutPicker);

        // Move down from Classic -> VS Code (live preview)
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.layout.preset, layout::TuiLayoutPreset::VsCode);
        assert_eq!(app.layout.git, layout::PanelPosition::Hidden);

        // Esc reverts back to Classic
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.focus, app::FocusPane::Editor);
        assert_eq!(app.layout.preset, layout::TuiLayoutPreset::Classic);
        assert_eq!(app.layout.git, layout::PanelPosition::Right);

        // Re-open, select Right-Handed, and confirm with Enter
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::ALT));
        for ch in "Right-Handed".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.focus, app::FocusPane::Editor);
        assert_eq!(app.layout.preset, layout::TuiLayoutPreset::RightHand);
        assert_eq!(app.layout.git, layout::PanelPosition::Left);
        assert_eq!(app.layout.explorer, layout::PanelPosition::Right);
    }

    #[test]
    fn theme_picker_live_previews_and_reverts_on_escape() {
        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        let original = app.theme.name.clone();

        // Open Theme Picker via Alt+T
        app.handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::ALT));
        assert_eq!(app.focus, app::FocusPane::Palette);
        assert_eq!(app.palette_mode, app::PaletteMode::ThemePicker);

        // Move down -> live previews a different theme
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_ne!(app.theme.name, original);

        // Esc reverts to original theme
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.focus, app::FocusPane::Editor);
        assert_eq!(app.theme.name, original);
    }

    #[test]
    fn mouse_move_does_not_dirty_ui_and_git_sidebar_escape_returns_to_editor() {
        use crossterm::event::{MouseEvent, MouseEventKind};

        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.dirty_ui = false;

        // Pure mouse hover must NOT trigger a redraw.
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: 10,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.dirty_ui);

        // Focus Git sidebar via Alt+G, then Esc returns cleanly to Editor.
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::ALT));
        assert_eq!(app.focus, app::FocusPane::Sidebar);
        assert_eq!(app.sidebar_tab, app::SidebarTab::Git);

        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.focus, app::FocusPane::Editor);

        // F6 cycles panes cleanly without getting trapped.
        app.handle_key(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE));
        assert_eq!(app.focus, app::FocusPane::Sidebar);

        // Paste routes cleanly to GitCommitInput and Editor.
        app.focus = app::FocusPane::GitCommitInput;
        app.handle_paste("feat: async git\n");
        assert_eq!(app.git_commit_msg, "feat: async git ");

        app.focus = app::FocusPane::Editor;
        app.handle_paste("hello");
        assert_eq!(app.active_editor().unwrap().buffer.text(), "hello");
    }

    #[test]
    fn side_by_side_diff_and_git_file_dir_rows_render_cleanly() {
        let base =
            std::env::temp_dir().join(format!("fastide-tui-diff-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let _ = git::GitRepo::init(&base).unwrap();

        let mut app = TuiApp::new_with_session_path(vec![base.clone()], None);
        app.git_status.branch = "main".to_string();
        app.git_status.unstaged.push(git::GitEntry {
            path: "crates/tui/src/app.rs".to_string(),
            code: 'M',
            orig_path: None,
        });
        let raw_diff = "\
@@ -1,3 +1,3 @@
 fn main() {
-    println!(\"old\");
+    println!(\"new\");
 }
";
        app.diff_view = Some(app::DiffView {
            title: "app.rs (Working Tree)".to_string(),
            file_name: "app.rs".to_string(),
            staged: false,
            rows: git::side_by_side_diff(raw_diff),
            scroll: 0,
        });

        // Wide render: side-by-side headers ("Original — app.rs" and "Modified — app.rs")
        let backend = TestBackend::new(140, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let all_text: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(all_text.contains("Original — app.rs"));
        assert!(
            all_text.contains("Modified (Working Tree) — app.rs")
                || all_text.contains("Modified — app.rs")
        );
        assert!(all_text.contains("app.rs"));
        assert!(all_text.contains("crates/tui/src"));

        // Narrow render fallback must not panic
        let narrow_backend = TestBackend::new(40, 12);
        let mut narrow_term = Terminal::new(narrow_backend).unwrap();
        narrow_term.draw(|f| ui::draw(f, &mut app)).unwrap();

        // q closes diff view cleanly
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(app.diff_view.is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mouse_drag_resizes_and_moves_panels_and_persists_to_session() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let base =
            std::env::temp_dir().join(format!("fastide-tui-mouse-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let session_file = base.join("tui-session.conf");

        let mut app = TuiApp::new_with_session_path(vec![base.clone()], Some(session_file.clone()));
        let backend = TestBackend::new(120, 36);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();

        // 1. Resize left sidebar by dragging its divider from col 28 -> col 36
        let left_rule = app.layout_rects.left_resize;
        assert_eq!(left_rule.width, 1);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: left_rule.x,
            row: left_rule.y + 2,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 36,
            row: left_rule.y + 2,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: 36,
            row: left_rule.y + 2,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.layout.left_width, 36);

        // 2. Resize right sidebar by dragging its divider to col 96 (120 - 97 = 23 cols)
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
        let right_rule = app.layout_rects.right_resize;
        assert_eq!(right_rule.width, 1);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: right_rule.x,
            row: right_rule.y + 2,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 96,
            row: right_rule.y + 2,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: 96,
            row: right_rule.y + 2,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.layout.right_width, 23);

        // 3. Drag Git header from Right side over to Left half -> moves Git to Left
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
        let git_hdr = app.layout_rects.git_sidebar;
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: git_hdr.x + 2,
            row: git_hdr.y,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 10,
            row: git_hdr.y + 1,
            modifiers: KeyModifiers::NONE,
        });
        // Render while dragging to verify drag indicator does not panic
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: 10,
            row: git_hdr.y + 1,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.layout.git, layout::PanelPosition::Left);

        // 4. Reopen with same session file and confirm widths + position persisted!
        drop(app);
        let reopened = TuiApp::new_with_session_path(Vec::new(), Some(session_file));
        assert_eq!(reopened.layout.left_width, 36);
        assert_eq!(reopened.layout.right_width, 23);
        assert_eq!(reopened.layout.git, layout::PanelPosition::Left);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn terminal_body_forwards_mouse_clicks_to_sgr_pty_app() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        // Spawn a lightweight shell that enables SGR 1006 mouse mode and echoes
        // back any received mouse escape sequence visibly via `cat -v`.
        let session = terminal::TerminalSession::spawn_program(
            "/bin/sh",
            &[
                "-c",
                "stty -echo raw; printf '\\033[?1000h\\033[?1006hREADY\\n'; head -c 10 | od -An -tx1",
            ],
            None,
            10,
            60,
        )
        .expect("spawn test pty");

        // Wait briefly for READY + mouse mode to activate.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut ready = false;
        while std::time::Instant::now() < deadline {
            let screen = session.screen(false);
            let txt: String = screen
                .rows
                .iter()
                .flat_map(|r| r.iter().map(|s| s.text.as_str()))
                .collect();
            if txt.contains("READY") {
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(ready, "test PTY should print READY");

        app.terminal = Some(session);
        app.terminal_open = true;
        let backend = TestBackend::new(120, 36);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();

        let term_rect = app.layout_rects.terminal;
        assert!(term_rect.height >= 4);

        // Clicking inside terminal body (row = y + 1 + 2, col = x + 5) must forward SGR Down+Up
        // and must NOT start a panel-move drag.
        let click_col = term_rect.x + 5;
        let click_row = term_rect.y + 3;
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: click_col,
            row: click_row,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.mouse_drag.is_none());
        assert_eq!(app.focus, app::FocusPane::Terminal);

        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: click_col,
            row: click_row,
            modifiers: KeyModifiers::NONE,
        });

        // Wait for `od` to dump the forwarded `\x1b[<0;6;3M` sequence (1b 5b 3c ...).
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut saw_sgr = false;
        while std::time::Instant::now() < deadline {
            if let Some(t) = &app.terminal {
                let screen = t.screen(false);
                let txt: String = screen
                    .rows
                    .iter()
                    .flat_map(|r| r.iter().map(|s| s.text.as_str()))
                    .collect();
                if txt.contains("1b 5b 3c") {
                    saw_sgr = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            saw_sgr,
            "expected forwarded SGR mouse bytes (1b 5b 3c) in PTY"
        );
    }

    #[test]
    fn git_polling_live_gutter_markers_and_git_menu_work_end_to_end() {
        use std::process::Command;

        let base = std::env::temp_dir().join(format!(
            "fastide-tui-git-live-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("demo.rs");
        std::fs::write(&file, "fn main() {\n    println!(\"v1\");\n}\n").unwrap();

        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(&base)
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        git(&["add", "demo.rs"]);
        git(&["commit", "-m", "initial"]);

        let mut app = TuiApp::new_with_session_path(vec![base.clone(), file.clone()], None);
        // Wait for initial async git status refresh.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            app.tick(1);
            if !app.git_status.branch.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(app.active_editor().unwrap().git_markers.is_empty());

        // 1. Edit the file in memory WITHOUT saving: gutter markers must appear IMMEDIATELY
        // on the keystroke (even if baseline wasn't loaded yet, e.g. nested repo / pre-discovery).
        app.tabs[app.active_tab].git_baseline = None;
        app.focus = app::FocusPane::Editor;
        app.handle_key(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE));
        assert!(app.active_editor().unwrap().is_dirty());
        assert!(
            !app.active_editor().unwrap().git_markers.is_empty(),
            "expected live gutter diff markers immediately on keystroke before saving"
        );

        // 2. Modify on disk + `git add` outside the watcher (simulating terminal `.git/` op):
        // periodic tick(66) must refresh git_status automatically.
        app.watcher = None;
        std::fs::write(&file, "fn main() {\n    println!(\"v2\");\n}\n").unwrap();
        git(&["add", "demo.rs"]);
        app.tick(66);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut saw_staged = false;
        while std::time::Instant::now() < deadline {
            app.tick(1);
            if app.git_status.staged.iter().any(|e| e.path == "demo.rs") {
                saw_staged = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(
            saw_staged,
            "periodic git polling should pick up staged demo.rs"
        );

        // 3. Open Git options menu via `m` from Git sidebar and verify file + repo actions.
        app.sidebar_open = true;
        app.sidebar_tab = app::SidebarTab::Git;
        app.focus = app::FocusPane::Sidebar;
        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert_eq!(app.focus, app::FocusPane::Palette);
        assert_eq!(app.palette_mode, app::PaletteMode::GitMenu);
        let items = app.filtered_palette_items();
        assert!(items.iter().any(|(l, _)| l.contains("Unstage: demo.rs")));
        assert!(items.iter().any(|(l, _)| l == "Switch Branch..."));
        assert!(items.iter().any(|(l, _)| l == "Stage All Changes"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mouse_drag_selection_scrollbar_and_segment_jump_work() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

        let mut app = TuiApp::new_with_session_path(Vec::new(), None);
        app.sidebar_open = false;
        app.terminal_open = false;
        app.focus = app::FocusPane::Editor;

        let mut content = String::new();
        for i in 0..20 {
            if i == 5 || i == 12 {
                content.push('\n');
            } else {
                content.push_str(&format!("line_{i:02}_abcdef\n"));
            }
        }
        app.active_editor_mut().unwrap().insert_text(&content);
        app.active_editor_mut().unwrap().goto_line_col(0, 0);

        // Render once so layout_rects.editor is populated and scrollbar is drawn.
        let backend = TestBackend::new(60, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
        let buf_str: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(
            buf_str.contains('█') && buf_str.contains('│'),
            "expected editor vertical scrollbar thumb and track"
        );

        // Mouse drag selection across line 0.
        let ed_rect = app.layout_rects.editor;
        let gutter_w = app.editor_gutter_width();
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: ed_rect.x + gutter_w,
            row: ed_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: ed_rect.x + gutter_w + 7,
            row: ed_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: ed_rect.x + gutter_w + 7,
            row: ed_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.active_editor().unwrap().selected_text(), "line_00");

        // Ctrl+Down jumps to the next blank-line segment boundary (line 5), then line 12.
        app.active_editor_mut().unwrap().goto_line_col(0, 0);
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::CONTROL));
        assert_eq!(app.active_editor().unwrap().cursor_line_col().0, 5);
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::CONTROL));
        assert_eq!(app.active_editor().unwrap().cursor_line_col().0, 12);
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL));
        assert_eq!(app.active_editor().unwrap().cursor_line_col().0, 6);
    }

    #[test]
    fn quick_open_shows_filename_before_directory_path() {
        let base = std::env::temp_dir().join(format!(
            "fastide-tui-quick-open-display-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let nested_dir = base.join("crates").join("tui").join("src");
        std::fs::create_dir_all(&nested_dir).unwrap();
        std::fs::write(base.join("Cargo.toml"), "[workspace]\n").unwrap();
        std::fs::write(nested_dir.join("session.rs"), "pub fn init() {}\n").unwrap();

        let mut app = TuiApp::new_with_session_path(vec![base.clone()], None);
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
        assert_eq!(app.focus, app::FocusPane::Palette);
        assert_eq!(app.palette_mode, app::PaletteMode::QuickOpen);

        for ch in "session".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }

        let items = app.filtered_palette_items();
        assert_eq!(
            items,
            vec![("session.rs".to_string(), "crates/tui/src".to_string())]
        );

        // Render on a normal terminal and verify filename appears before directory path.
        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
        let buf = terminal.backend().buffer();
        let rendered: String = (0..24)
            .map(|y| {
                (0..100)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("session.rs  crates/tui/src"),
            "expected filename followed by directory path in Quick Open, got:\n{rendered}"
        );

        // Render on a narrow terminal: filename must stay intact even if path truncates.
        let narrow_backend = TestBackend::new(40, 16);
        let mut narrow_terminal = Terminal::new(narrow_backend).unwrap();
        narrow_terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
        let nbuf = narrow_terminal.backend().buffer();
        let narrow_rendered: String = (0..16)
            .map(|y| {
                (0..40)
                    .map(|x| nbuf[(x, y)].symbol())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            narrow_rendered.contains("session.rs"),
            "expected filename to remain intact on narrow terminal, got:\n{narrow_rendered}"
        );

        // Root-level file has no directory suffix.
        for _ in 0.."session".len() {
            app.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        }
        for ch in "Cargo".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(
            app.filtered_palette_items(),
            vec![("Cargo.toml".to_string(), String::new())]
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
