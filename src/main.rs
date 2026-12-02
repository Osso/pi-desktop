mod agents;
mod app;
mod assets;
mod bench;
mod commands;
mod custom_message;
mod dialog;
mod diff;
mod files;
mod footer;
mod host;
mod hub;
mod local_server;
mod narration;
mod new_session;
mod picker;
mod project_icons;
mod questions;
mod remote_grants;
mod server;
mod terminal_attach;
mod theme;
mod transcript;
mod tree;
mod tree_wire;
mod update;
mod workflows;
mod worklog;

use gpui_kit::*;

const USAGE: &str = "usage: pi-desktop [--session <machine>:<session-id>]";

/// `--session <machine>:<id>`: the session to open once its machine lists it.
fn parse_args(args: &[String]) -> Result<Option<(String, String)>, String> {
    match args {
        [] => Ok(None),
        [flag, target] if flag == "--session" => match target.split_once(':') {
            Some((machine, id)) if !machine.is_empty() && !id.is_empty() => {
                Ok(Some((machine.to_owned(), id.to_owned())))
            }
            _ => Err(USAGE.to_owned()),
        },
        _ => Err(USAGE.to_owned()),
    }
}

fn main() {
    env_logger::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let open = parse_args(&args).unwrap_or_else(|usage| {
        eprintln!("{usage}");
        std::process::exit(2);
    });
    let bench = bench::Mode::from_env().unwrap_or_else(|err| {
        eprintln!("pi-desktop: {err:#}");
        std::process::exit(2);
    });
    let app = gpui_kit::application().with_assets(assets::AppAssets);
    app.run(move |cx| {
        gpui_kit::init(cx);
        if let Err(err) = theme::apply(cx) {
            eprintln!("pi-desktop: theme: {err:#}");
            std::process::exit(1);
        }
        if let Err(err) = theme::load_text_size(cx) {
            eprintln!("pi-desktop: text size: {err:#}");
            std::process::exit(1);
        }
        if let Err(err) = theme::load_highlight(cx) {
            eprintln!("pi-desktop: highlight: {err:#}");
            std::process::exit(1);
        }
        if let Err(err) = theme::load_brightness(cx) {
            eprintln!("pi-desktop: brightness: {err:#}");
            std::process::exit(1);
        }
        app::picker::bind_keys(cx);
        app::sessions_view::bind_keys(cx);
        app::new_session::bind_keys(cx);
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
            let view = cx.new(|cx| app::ChatView::new(open, window, cx));
            view.update(cx, |view, cx| {
                view.check_local_server(crate::local_server::ensure_running, cx);
                view.start_update_checks(cx);
            });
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
