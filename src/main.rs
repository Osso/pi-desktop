mod agents;
mod app;
mod bench;
mod commands;
mod dialog;
mod diff;
mod footer;
mod narration;
mod pi;
mod picker;
mod questions;
mod theme;
mod transcript;
mod tree;
mod workflows;
mod worklog;

use gpui_kit::*;

fn main() {
    env_logger::init();
    // Arguments pass through to `pi --mode rpc` (e.g. `--continue`, `--session <id>`).
    let pi_args: Vec<String> = std::env::args().skip(1).collect();
    let bench = bench::Mode::from_env().unwrap_or_else(|err| {
        eprintln!("pi-desktop: {err:#}");
        std::process::exit(2);
    });
    // Assets: the component icons (Lucide) the UI draws.
    let app = gpui_kit::application().with_assets(gpui_kit::assets::Assets);
    app.run(move |cx| {
        gpui_kit::init(cx);
        if let Err(err) = theme::apply(cx) {
            eprintln!("pi-desktop: theme: {err:#}");
            std::process::exit(1);
        }
        app::picker::bind_keys(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("pi".into()),
                ..Default::default()
            }),
            app_id: Some("pi-desktop".into()),
            ..Default::default()
        };
        if let Err(err) = gpui_kit::open_window(options, cx, |window, cx| {
            let view = cx.new(|cx| app::ChatView::new(pi_args, window, cx));
            if let Some(mode) = bench {
                bench::start(mode, view.clone(), window, cx);
            }
            view
        }) {
            eprintln!("pi-desktop: open window: {err:#}");
            std::process::exit(1);
        }
    });
}
