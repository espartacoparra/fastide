mod editor;
mod editor_element;
mod icons;
mod theme;
mod workbench;

use std::borrow::Cow;
use std::path::PathBuf;

use gpui::{prelude::*, px, size, App, Application, Bounds, WindowBounds, WindowOptions};

use crate::editor::bind_keys;
use crate::workbench::Workbench;

fn main() {
    let cli_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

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
