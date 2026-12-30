mod agents;
mod app;
mod assets;
mod authsudo;
mod bench;
mod commands;
mod computer_use;
mod custom_message;
mod dialog;
mod diff;
mod email_client;
mod footer;
mod host;
mod hub;
mod local_server;
mod narration;
mod new_session;
mod picker;
mod project_icons;
mod project_links;
mod questions;
mod remote_grants;
mod server;
mod session_grants;
mod terminal_attach;
mod theme;
mod transcript;
mod tree;
mod tree_wire;
mod update;
mod workflows;
mod worklog;

use app::restart::SavedWindow;
use futures::StreamExt as _;
use gpui_kit::*;

const USAGE: &str = "usage: pi-desktop [--help | --session <machine>:<session-id>]";
const OPTIONS: &str = "options:
  --help                              Print this help and exit.
  --session <machine>:<session-id>    Open the specified session.";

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

/// Apply the saved theme, text size, highlight and brightness.
fn load_appearance(cx: &mut App) -> anyhow::Result<()> {
    use anyhow::Context as _;
    theme::apply(cx).context("theme")?;
    theme::load_text_size(cx).context("text size")?;
    theme::load_highlight(cx).context("highlight")?;
    theme::load_brightness(cx).context("brightness")
}

fn main_window_options() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("pi".into()),
            ..Default::default()
        }),
        app_id: Some("pi-desktop".into()),
        ..Default::default()
    }
}

/// Open the chat window before starting its background checks and any benchmark.
fn open_main_window(
    open: Option<(String, String)>,
    saved: Option<SavedWindow>,
    bench: Option<bench::Mode>,
    cx: &mut App,
) {
    let opening = gpui_kit::open_window(main_window_options(), cx, move |window, cx| {
        theme::observe_mode(window);
        cx.new(|cx| app::ChatView::new(open, window, cx))
    });
    cx.spawn(async move |cx| {
        let (window, view) = match opening.await {
            Ok(opened) => opened,
            Err(err) => exit_with(err.context("open window"), 1),
        };
        let started = cx.update(|cx| {
            window.update(cx, |_, window, cx| {
                if bench.is_none() {
                    view.update(cx, |chat, cx| chat.enable_restart(saved, window, cx));
                }
                start_window_services(view, bench, window, cx)
            })
        });
        if let Err(err) = started {
            log::error!("start window services: {err:#}");
        }
    })
    .detach();
}

fn start_window_services(
    view: Entity<app::ChatView>,
    bench: Option<bench::Mode>,
    window: &mut Window,
    cx: &mut App,
) {
    view.update(cx, |view, cx| {
        view.watch_local_server(local_server::ensure_running, local_server::probe, cx);
        view.start_update_checks(cx);
    });
    if let Some(mode) = bench {
        bench::start(mode, view, window, cx);
    }
}

/// Print a startup failure and stop with `code`.
fn exit_with(err: anyhow::Error, code: i32) -> ! {
    eprintln!("pi-desktop: {err:#}");
    std::process::exit(code);
}

fn open_startup_windows(open: Option<(String, String)>, bench: Option<bench::Mode>, cx: &mut App) {
    if open.is_none() && bench.is_none() {
        let saved = app::restart::saved_windows()
            .unwrap_or_else(|error| exit_with(error.context("list saved windows"), 1));
        if !saved.is_empty() {
            for window in saved {
                open_main_window(None, Some(window), None, cx);
            }
            return;
        }
    }
    open_main_window(open, None, bench, cx);
}

fn listen_for_shutdown(mut signals: async_signal::Signals, cx: &mut App) {
    cx.spawn(async move |cx| match signals.next().await {
        Some(Ok(_)) => cx.update(|cx| cx.quit()),
        Some(Err(error)) => exit_with(error.into(), 1),
        None => exit_with(anyhow::anyhow!("shutdown signal stream closed"), 1),
    })
    .detach();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["--help"] {
        println!("{USAGE}\n\n{OPTIONS}");
        return;
    }
    let open = parse_args(&args).unwrap_or_else(|usage| {
        eprintln!("{usage}");
        std::process::exit(2);
    });
    env_logger::init();
    let bench = bench::Mode::from_env().unwrap_or_else(|err| exit_with(err, 2));
    let signals =
        async_signal::Signals::new([async_signal::Signal::Term, async_signal::Signal::Hup])
            .unwrap_or_else(|error| exit_with(error.into(), 1));
    let app = gpui_kit::application().with_assets(assets::AppAssets);
    app.run(move |cx| {
        gpui_kit::init(cx);
        if let Err(err) = load_appearance(cx) {
            exit_with(err, 1);
        }
        app::picker::bind_keys(cx);
        app::new_session::bind_keys(cx);
        gpui_widgets::input::bind_keys(cx);
        app::shortcuts::load(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        open_startup_windows(open, bench, cx);
        listen_for_shutdown(signals, cx);
    });
}
