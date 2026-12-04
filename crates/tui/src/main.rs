mod app;
mod editor;
mod memory;
mod theme_ext;
mod ui;

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event};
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
    let _ = execute!(stdout, LeaveAlternateScreen, DisableMouseCapture);
}

fn main() -> io::Result<()> {
    memory::configure_allocator();

    let cli_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let mut app = TuiApp::new(cli_paths);

    // Ensure raw mode & alternate screen are always restored on panic.
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let result = run_loop(&mut terminal, &mut app);
    restore_terminal();
    result
}

fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut TuiApp,
) -> io::Result<()> {
    let mut tick_count: u64 = 0;

    loop {
        if app.dirty_ui {
            terminal.draw(|frame| ui::draw(frame, app))?;
            app.dirty_ui = false;
        }
        if app.should_quit {
            break;
        }

        if event::poll(Duration::from_millis(30))? {
            match event::read()? {
                Event::Key(key) => app.handle_key(key),
                Event::Mouse(mouse) => app.handle_mouse(mouse),
                Event::Resize(_, _) => {
                    app.dirty_ui = true;
                }
                Event::Paste(text) => {
                    if app.focus == app::FocusPane::Editor {
                        if let Some(ed) = app.active_editor_mut() {
                            ed.insert_text(&text);
                        }
                        app.ensure_active_cursor_visible();
                        app.dirty_ui = true;
                    }
                }
                _ => {}
            }
        } else {
            tick_count = tick_count.wrapping_add(1);
            app.tick(tick_count);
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
        let mut app = TuiApp::new(Vec::new());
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
        let mut app = TuiApp::new(Vec::new());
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
}
