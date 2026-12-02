mod editor;
mod editor_element;
mod theme;

use std::path::PathBuf;

use gpui::{prelude::*, px, size, App, Application, Bounds, WindowBounds, WindowOptions};

use crate::editor::{bind_keys, EditorView};

fn main() {
    let file_path = std::env::args_os().nth(1).map(PathBuf::from);

    Application::with_platform(gpui_platform::current_platform(false)).run(move |cx: &mut App| {
        bind_keys(cx);

        let bounds = Bounds::centered(None, size(px(1000.0), px(700.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };

        cx.open_window(options, move |window, cx| {
            let path = file_path.clone();
            cx.new(|cx| EditorView::new(path, window, cx))
        })
        .expect("failed to open fastIde window");

        cx.activate(true);
    });
}
