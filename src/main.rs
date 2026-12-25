mod app;
mod audio;
mod dialogs;
mod dsp;
mod library;
mod playlist;
mod query;
mod state;
mod theme;
mod titlefmt;
mod track;
mod util;
mod view;
mod widgets;

use gpui::*;
use std::path::PathBuf;

fn main() {
    let paths: Vec<PathBuf> = std::env::args_os()
        .skip(1)
        .filter_map(|a| std::path::absolute(a).ok())
        .collect();
    gpui_platform::application().run(move |cx: &mut App| {
        let loaded = state::load(&state::dir());
        let bounds = match loaded.settings.window {
            Some([x, y, w, h]) if w >= 640.0 && h >= 420.0 => {
                Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
            }
            _ => Bounds::centered(None, size(px(1180.), px(760.)), cx),
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(760.), px(480.))),
            titlebar: Some(TitlebarOptions { title: Some("Undertone".into()), ..Default::default() }),
            app_id: Some("undertone".into()),
            ..Default::default()
        };
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let opened = cx.open_window(options, |window, cx| {
            cx.new(|cx| {
                let mut player = app::Player::new(window, cx, loaded);
                if !paths.is_empty() {
                    player.add_paths(paths, None, cx);
                }
                player
            })
        });
        cx.spawn(async move |cx| {
            if let Err(e) = opened.await {
                eprintln!("Cannot open a window: {e:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
}
