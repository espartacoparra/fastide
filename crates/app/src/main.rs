#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod editor;
mod editor_element;
mod i18n;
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
    parse_cli_args_with_home(args, workspace::wsl::wsl_distro_home)
}

fn parse_cli_args_with_home(
    args: impl IntoIterator<Item = OsString>,
    resolve_wsl_home: impl Fn(&str) -> PathBuf,
) -> (bool, Vec<PathBuf>) {
    let mut foreground = false;
    let mut wsl_distro: Option<String> = None;
    let mut raw_paths: Vec<OsString> = Vec::new();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if let Some(s) = arg.to_str() {
            if matches!(s, "--foreground" | "-f" | "--wait") {
                foreground = true;
                continue;
            }
            if s == "--wsl" {
                if let Some(distro) = iter.next().and_then(|v| v.into_string().ok()) {
                    let trimmed = distro.trim();
                    if !trimmed.is_empty() {
                        wsl_distro = Some(trimmed.to_string());
                    }
                }
                continue;
            }
            if let Some(distro) = s.strip_prefix("--wsl=") {
                let trimmed = distro.trim();
                if !trimmed.is_empty() {
                    wsl_distro = Some(trimmed.to_string());
                }
                continue;
            }
        }
        raw_paths.push(arg);
    }

    let mut paths = Vec::new();
    if let Some(distro) = wsl_distro {
        if raw_paths.is_empty() {
            paths.push(resolve_wsl_home(&distro));
        } else {
            for raw in raw_paths {
                let s = raw.to_string_lossy();
                if workspace::wsl::WslPath::parse_str(&s).is_some() {
                    paths.push(workspace::wsl::normalize_wsl_unc(std::path::Path::new(
                        s.as_ref(),
                    )));
                } else if s == "~" || s == "~/" {
                    paths.push(resolve_wsl_home(&distro));
                } else {
                    paths.push(workspace::wsl::linux_path_to_unc(&distro, &s));
                }
            }
        }
    } else {
        for raw in raw_paths {
            if let Some(s) = raw.to_str() {
                if let Some(rest) = s.strip_prefix("wsl://") {
                    let mut parts = rest.splitn(2, '/');
                    if let Some(distro) = parts.next().filter(|d| !d.is_empty()) {
                        let tail = parts.next().unwrap_or("");
                        if tail.is_empty() {
                            paths.push(resolve_wsl_home(distro));
                        } else {
                            let linux_path = format!("/{tail}");
                            paths.push(workspace::wsl::linux_path_to_unc(distro, &linux_path));
                        }
                        continue;
                    }
                }
            }
            paths.push(PathBuf::from(raw));
        }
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
    fn parse_cli_args_supports_wsl_flag_and_uri() {
        let fake_home = |distro: &str| {
            workspace::wsl::linux_path_to_unc(distro, "/home/dev")
        };

        let (fg, paths) = parse_cli_args_with_home(
            [
                OsString::from("--wsl"),
                OsString::from("Ubuntu"),
                OsString::from("/home/dev/project"),
            ],
            fake_home,
        );
        assert!(!fg);
        assert_eq!(
            paths,
            vec![PathBuf::from(r"\\wsl.localhost\Ubuntu\home\dev\project")]
        );

        let (_, default_home) =
            parse_cli_args_with_home([OsString::from("--wsl=Ubuntu-24.04")], fake_home);
        assert_eq!(
            default_home,
            vec![PathBuf::from(r"\\wsl.localhost\Ubuntu-24.04\home\dev")]
        );

        let (_, uri_paths) =
            parse_cli_args_with_home([OsString::from("wsl://Debian/srv/app")], fake_home);
        assert_eq!(
            uri_paths,
            vec![PathBuf::from(r"\\wsl.localhost\Debian\srv\app")]
        );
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
