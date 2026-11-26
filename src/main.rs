mod app;
mod pi;
mod transcript;

use gpui_kit::*;

fn main() {
    env_logger::init();
    // Arguments pass through to `pi --mode rpc` (e.g. `--continue`, `--session <id>`).
    let pi_args: Vec<String> = std::env::args().skip(1).collect();
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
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
            cx.new(|cx| app::ChatView::new(pi_args, window, cx))
        }) {
            eprintln!("pi-desktop: open window: {err:#}");
            std::process::exit(1);
        }
    });
}
