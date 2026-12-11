#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod editor;
mod editor_element;
mod icons;
mod memory;
mod theme;
mod updater;
mod workbench;

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::{Command, Stdio};

use gpui::{
    prelude::*, px, size, App, Application, Bounds, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowOptions,
};

use crate::editor::bind_keys;
use crate::workbench::Workbench;

fn parse_cli_args(args: impl IntoIterator<Item = OsString>) -> (bool, Vec<PathBuf>) {
    let mut foreground = false;
    let mut paths = Vec::new();
    for arg in args {
        if let Some(s) = arg.to_str() {
            if matches!(s, "--foreground" | "-f" | "--wait") {
                foreground = true;
                continue;
            }
        }
        paths.push(PathBuf::from(arg));
    }
    (foreground, paths)
}

#[cfg(unix)]
fn spawn_detached(args: &[OsString]) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .env("FASTIDE_DETACHED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    use std::os::unix::process::CommandExt;
    cmd.process_group(0);

    cmd.spawn().is_ok()
}

fn main() {
    memory::configure_allocator();

    let raw_args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (foreground, cli_paths) = parse_cli_args(raw_args.iter().cloned());

    // On Unix, behave like VS Code's `code .`: return the terminal prompt
    // immediately unless `--foreground` / `-f` / `--wait` is passed or we are
    // already the detached child process.
    // On Windows, `windows_subsystem = "windows"` already detaches from the
    // launching shell without opening a console window or double-spawning.
    #[cfg(unix)]
    if !foreground && std::env::var_os("FASTIDE_DETACHED").is_none() && spawn_detached(&raw_args) {
        return;
    }
    #[cfg(not(unix))]
    let _ = foreground;

    let app_exited = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let exited_run = app_exited.clone();

    Application::with_platform(gpui_platform::current_platform(false)).run(move |cx: &mut App| {
        // VS Code's codicon icon font, embedded in the binary so icons match the
        // shapes users already know from VS Code.
        let _ = cx.text_system().add_fonts(vec![Cow::Borrowed(
            &include_bytes!("../assets/codicon.ttf")[..],
        )]);

        bind_keys(cx);

        cx.on_window_closed(move |cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
                let exited = exited_run.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    if !exited.load(std::sync::atomic::Ordering::Acquire) {
                        std::process::exit(0);
                    }
                });
            }
        })
        .detach();

        cx.on_app_quit(|_cx| async {}).detach();

        let initial_size = initial_window_size(
            cx.primary_display()
                .map(|display| display.visible_bounds().size),
        );
        let bounds = Bounds::centered(None, initial_size, cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("fastIde".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("fastide".to_string()),
            ..Default::default()
        };

        cx.open_window(options, move |window, cx| {
            let paths = cli_paths.clone();
            cx.new(|cx| Workbench::new(paths, window, cx))
        })
        .expect("failed to open fastIde window");

        cx.activate(true);
    });

    app_exited.store(true, std::sync::atomic::Ordering::Release);

    // Ensure detached GUI process exits immediately after the platform run loop ends
    // without waiting on lingering background/X11/watcher threads.
    std::process::exit(0);
}

fn initial_window_size(display_size: Option<gpui::Size<gpui::Pixels>>) -> gpui::Size<gpui::Pixels> {
    const DEFAULT_W: f32 = 1280.0;
    const DEFAULT_H: f32 = 800.0;
    const MIN_W: f32 = 640.0;
    const MIN_H: f32 = 480.0;
    // Leave margin for window titlebar / desktop panels when visible_bounds
    // reports the full monitor size (common on Linux WMs).
    const MARGIN_W: f32 = 40.0;
    const MARGIN_H: f32 = 80.0;

    let Some(usable) = display_size else {
        return size(px(DEFAULT_W), px(DEFAULT_H));
    };
    let max_w = (f32::from(usable.width) - MARGIN_W).max(MIN_W);
    let max_h = (f32::from(usable.height) - MARGIN_H).max(MIN_H);
    size(px(DEFAULT_W.min(max_w)), px(DEFAULT_H.min(max_h)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cli_args_extracts_foreground_flag_and_paths() {
        let (fg, paths) = parse_cli_args([
            OsString::from("--foreground"),
            OsString::from("."),
            OsString::from("src/main.rs"),
        ]);
        assert!(fg);
        assert_eq!(
            paths,
            vec![PathBuf::from("."), PathBuf::from("src/main.rs")]
        );

        let (fg2, paths2) = parse_cli_args([OsString::from("README.md")]);
        assert!(!fg2);
        assert_eq!(paths2, vec![PathBuf::from("README.md")]);
    }

    #[test]
    fn initial_window_size_fits_within_small_display() {
        let full_hd = initial_window_size(Some(size(px(1920.0), px(1080.0))));
        assert_eq!(f32::from(full_hd.width), 1280.0);
        assert_eq!(f32::from(full_hd.height), 800.0);

        let laptop = initial_window_size(Some(size(px(1366.0), px(768.0))));
        assert_eq!(f32::from(laptop.width), 1280.0);
        assert_eq!(f32::from(laptop.height), 688.0);

        let scaled = initial_window_size(Some(size(px(1280.0), px(720.0))));
        assert_eq!(f32::from(scaled.width), 1240.0);
        assert_eq!(f32::from(scaled.height), 640.0);
    }
}
