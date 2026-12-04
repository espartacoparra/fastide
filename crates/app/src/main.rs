mod editor;
mod editor_element;
mod icons;
mod memory;
mod theme;
mod workbench;

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use gpui::{prelude::*, px, size, App, Application, Bounds, WindowBounds, WindowOptions};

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

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(DETACHED_PROCESS);
    }

    cmd.spawn().is_ok()
}

fn main() {
    memory::configure_allocator();

    let raw_args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (foreground, cli_paths) = parse_cli_args(raw_args.iter().cloned());

    // Behave like VS Code's `code .`: return the terminal prompt immediately
    // unless `--foreground` / `-f` / `--wait` is passed or we are already the
    // detached child process.
    if !foreground && std::env::var_os("FASTIDE_DETACHED").is_none() && spawn_detached(&raw_args) {
        return;
    }

    Application::with_platform(gpui_platform::current_platform(false)).run(move |cx: &mut App| {
        // VS Code's codicon icon font, embedded in the binary so icons match the
        // shapes users already know from VS Code.
        let _ = cx.text_system().add_fonts(vec![Cow::Borrowed(
            &include_bytes!("../assets/codicon.ttf")[..],
        )]);

        bind_keys(cx);

        let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };

        cx.open_window(options, move |window, cx| {
            let paths = cli_paths.clone();
            cx.new(|cx| Workbench::new(paths, window, cx))
        })
        .expect("failed to open fastIde window");

        cx.activate(true);
    });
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
        assert_eq!(paths, vec![PathBuf::from("."), PathBuf::from("src/main.rs")]);

        let (fg2, paths2) = parse_cli_args([OsString::from("README.md")]);
        assert!(!fg2);
        assert_eq!(paths2, vec![PathBuf::from("README.md")]);
    }
}
