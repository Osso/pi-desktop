use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;

use super::{
    ChatView, FileRead, ImageSource, LinkOrigin, STANDARD, fetch_image, is_image_ref,
    linkify_markdown, open_link,
};
use crate::app::tests::{draw, open_chat};
use base64::Engine as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Entity, TestAppContext, VisualTestContext, point, px, size,
};
use serde_json::json;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR4nGP4z8DwHwQBEPgD/U6VwW8AAAAASUVORK5CYII=";
const WINDOWS_SCREENSHOT: &str = r"C:\Users\adeia\Pictures\screenshot-2026-12-19_02-36-58.png";

#[test]
fn image_references_use_the_path_suffix_not_the_query_or_fragment() {
    for reference in [
        "https://example.com/shot.PNG?key=jpg#preview",
        "http://example.com/shot.jpg",
        "~/shot.JPEG",
        "/tmp/shot.Gif",
        "shot.webp",
        "/tmp/shot.bmp",
        "https://example.com/shot.svg",
    ] {
        assert!(is_image_ref(reference), "{reference}");
    }
    for reference in [
        "https://example.com/readme?img=shot.png",
        "https://example.png",
        "https://example.com/img.png/",
        "/tmp/shot.png.txt",
        "ftp://example.com/img.png",
    ] {
        assert!(!is_image_ref(reference), "{reference}");
    }
}

#[test]
fn linkifies_bare_paths_and_path_code_spans_without_rewriting_existing_links_or_blocks() {
    let source = "See (/tmp/a.png), ~/B.JPG, and `/tmp/has spaces.svg`.\n\n[link](/tmp/already.png) <https://host/a.gif> https://host/b.webp\n\n```sh\necho /tmp/ignore.bmp\n```\n\n    /tmp/indented.bmp\n\n`cat /tmp/ignore.png` or relative/skip.png.";
    let links = linkify_markdown(source);
    assert_eq!(
        links,
        "See ([/tmp/a.png](</tmp/a.png>)), [\\~/B.JPG](<~/B.JPG>), and [`/tmp/has spaces.svg`](</tmp/has spaces.svg>).\n\n[link](/tmp/already.png) <https://host/a.gif> https://host/b.webp\n\n```sh\necho /tmp/ignore.bmp\n```\n\n    /tmp/indented.bmp\n\n`cat /tmp/ignore.png` or relative/skip.png."
    );
}

fn markdown_links(source: &str) -> Vec<(String, String)> {
    fn collect_links(node: &markdown::mdast::Node, links: &mut Vec<(String, String)>) {
        if let markdown::mdast::Node::Link(link) = node {
            links.push((node.to_string(), link.url.clone()));
        }
        if let Some(children) = node.children() {
            for child in children {
                collect_links(child, links);
            }
        }
    }
    let tree =
        markdown::to_mdast(&linkify_markdown(source), &markdown::ParseOptions::gfm()).unwrap();
    let mut links = Vec::new();
    collect_links(&tree, &mut links);
    links
}

#[test]
fn windows_image_paths_link_in_prose_and_inline_code() {
    let spaced_path = r"C:\Users\adeia\Pictures\Review copy.png";
    let slash_path = "d:/Pictures/shot.PNG";
    let source = format!(
        "See {WINDOWS_SCREENSHOT}, `{spaced_path}` and {slash_path}. Skip `C:relative.png`."
    );
    assert_eq!(
        markdown_links(&source),
        [WINDOWS_SCREENSHOT, spaced_path, slash_path]
            .map(|path| (path.to_owned(), path.to_owned()))
    );
}

#[test]
fn pdf_paths_in_prose_and_inline_code_are_links_not_images() {
    let source = "Both copies identical (`5185…6077`): `/home/test/Downloads/report.pdf` and `/shared/Review copy.PDF`, 1 page. See also /tmp/third.pdf.\n\n```sh\ncat /tmp/skip.pdf\n```";
    let paths = [
        "/home/test/Downloads/report.pdf",
        "/shared/Review copy.PDF",
        "/tmp/third.pdf",
    ];
    assert_eq!(
        markdown_links(source),
        paths.map(|p| (p.to_owned(), p.to_owned()))
    );
    assert!(paths.iter().all(|p| !is_image_ref(p)));
}

#[test]
fn brace_patterns_link_each_expanded_file() {
    let source = "Screenshots: `/proof/{before,after}/out/01-wait.png`. Also ~/r/{a,b}.pdf and /tmp/{x}.png.";
    let expected = [
        (
            "/proof/before/out/01-wait.png",
            "/proof/before/out/01-wait.png",
        ),
        (
            "/proof/after/out/01-wait.png",
            "/proof/after/out/01-wait.png",
        ),
        ("~/r/a.pdf", "~/r/a.pdf"),
        ("~/r/b.pdf", "~/r/b.pdf"),
        ("/tmp/{x}.png", "/tmp/{x}.png"),
    ];
    assert_eq!(
        markdown_links(source),
        expected.map(|(label, url)| (label.to_owned(), url.to_owned()))
    );
    assert!(linkify_markdown(source).starts_with(
        "Screenshots: [`/proof/before/out/01-wait.png`](</proof/before/out/01-wait.png>), [`/proof/after/out/01-wait.png`](</proof/after/out/01-wait.png>)."
    ));
}

#[test]
fn sentence_endings_do_not_hide_a_later_link() {
    let prose = "First sentence. Second sentence.\nA new paragraph.\tDone.";
    assert_eq!(linkify_markdown(prose), prose);
    let mixed = format!("{prose} More at example.org.");
    assert_eq!(
        markdown_links(&mixed),
        [("example.org".into(), "https://example.org".into())]
    );
}

#[test]
fn linkifies_the_amo_title_without_linking_the_jwt_issuer() {
    let title = "AMO API key (JWT issuer, like user:12345:67) from addons.mozilla.org/developers/addon/api/key/";
    assert_eq!(
        markdown_links(title),
        vec![(
            "addons.mozilla.org/developers/addon/api/key/".into(),
            "https://addons.mozilla.org/developers/addon/api/key/".into(),
        )]
    );
}

#[test]
fn preserves_http_schemes_and_link_targets_without_trailing_punctuation() {
    let source = "(https://example.com/guide). http://example.org/help:, example.net;, \
                      (example.internal/guide?name=abc&show=all): www.example.com.";
    let expected = [
        ("https://example.com/guide", "https://example.com/guide"),
        ("http://example.org/help", "http://example.org/help"),
        ("example.net", "https://example.net"),
        (
            "example.internal/guide?name=abc&show=all",
            "https://example.internal/guide?name=abc&show=all",
        ),
        ("www.example.com", "https://www.example.com"),
    ];
    assert_eq!(
        markdown_links(source),
        expected.map(|(label, url)| (label.to_owned(), url.to_owned()))
    );
}

#[test]
fn does_not_link_filenames_versions_code_or_existing_link_labels() {
    let source = "foo.rs, chapter.md, v1.2.3, or 1.2.3/path. [example.com](http://example.net) \
                      and `example.com https://example.org`.\n\n```sh\ncurl example.com\n```";
    assert_eq!(
        markdown_links(source),
        vec![("example.com".into(), "http://example.net".into())]
    );
}

#[test]
fn a_failed_remote_read_reports_the_tool_error_instead_of_decoding_it() {
    let response = json!({"success": true, "data": {"result": {
        "isError": true, "content": [{"type": "text", "text": "Permission denied: preview"}]
    }}});
    for format in [gpui_kit::ImageFormat::Svg, gpui_kit::ImageFormat::Png] {
        let error = super::decode_read_response(&response, format).unwrap_err();
        assert_eq!(error.to_string(), "Permission denied: preview");
    }
}

#[test]
fn remote_text_svg_accepts_complete_markup_and_rejects_truncated_markup() {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
    let mut response =
        json!({"success":true,"data":{"result":{"content":[{"type":"text","text":svg}]}}});
    let format = gpui_kit::ImageFormat::Svg;
    assert_eq!(
        super::decode_read_response(&response, format).unwrap(),
        (svg.as_bytes().to_vec(), format)
    );
    response["data"]["result"]["details"] = json!({"truncation":{"truncated":true}});
    assert_eq!(
        super::decode_read_response(&response, format)
            .unwrap_err()
            .to_string(),
        "the SVG exceeds the session's read limit"
    );
}

#[test]
fn web_image_fetch_keeps_the_query_string() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!(
        "http://{}/preview.png?revision=2",
        listener.local_addr().unwrap()
    );
    let png = STANDARD.decode(PNG).unwrap();
    let body = png.clone();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = String::new();
        let mut reader = BufReader::new(&mut stream);
        reader.read_line(&mut request).unwrap();
        assert_eq!(request, "GET /preview.png?revision=2 HTTP/1.1\r\n");
        while request != "\r\n" {
            request.clear();
            assert_ne!(reader.read_line(&mut request).unwrap(), 0);
        }
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(&body).unwrap();
    });
    assert_eq!(fetch_image(url.parse().unwrap()).unwrap(), png);
    server.join().unwrap();
}

fn invoke_message_link(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    chat: &Entity<ChatView>,
    path: &str,
) {
    cx.update_window(window, |_, window, cx| {
        open_link(&chat.downgrade(), &LinkOrigin::Session, path, window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    draw(cx, window);
}

fn assert_decoded(chat: &Entity<ChatView>, cx: &mut TestAppContext) {
    chat.read_with(cx, |chat, _| {
        let image = chat
            .image_viewer
            .open
            .as_ref()
            .unwrap()
            .image
            .as_ref()
            .unwrap();
        assert_eq!(image.size(0).map(|dimension| dimension.0), size(2, 1));
        assert_eq!(
            image.as_bytes(0),
            Some([0, 0, 255, 255, 0, 255, 0, 255].as_slice())
        );
    });
}

#[gpui_kit::test]
fn clicking_a_local_pdf_preserves_the_filename_in_the_opened_url(cx: &mut TestAppContext) {
    let home = std::env::home_dir().unwrap();
    for (path, expected) in [
        ("~/report.pdf", home.join("report.pdf")),
        (
            "~//Review #1 – 50%20.PDF",
            home.join("Review #1 – 50%20.PDF"),
        ),
        ("~///docs/notes.pdf", home.join("docs/notes.pdf")),
    ] {
        assert_pdf_click_opens_path(cx, path, &expected);
    }
}

fn assert_pdf_click_opens_path(cx: &mut TestAppContext, path: &str, expected: &std::path::Path) {
    let (window, chat) = open_chat(cx);
    let content = json!({"type":"text", "text":format!("`{path}`")});
    let message = json!({"role":"assistant", "content":[content]});
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].local = true;
        chat.apply_rpc(json!({"type":"message_end", "message":message}), cx);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    click_first_text(&mut visual, "message-text-0");
    let opened =
        reqwest::Url::parse(&cx.opened_url().expect("system opener received a URL")).unwrap();
    assert_eq!(opened.fragment(), None);
    assert_eq!(opened.to_file_path().unwrap(), expected, "clicked {path}");
}

#[gpui_kit::test]
#[ignore = "requires two different test PDFs at PI_DESKTOP_TEST_PDF on this computer and agent-server"]
fn clicking_remote_pdf_over_ssh_opens_the_remote_fixture(cx: &mut TestAppContext) {
    let path = std::env::var("PI_DESKTOP_TEST_PDF").unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"%PDF-1.4\nlocal test fixture\n"
    );
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        let message =
            json!({"role":"assistant", "content":[{"type":"text","text":format!("`{path}`")}]});
        chat.apply_rpc(json!({"type":"message_end", "message":message}), cx);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    click_first_text(&mut visual, "message-text-0");
    let opened = reqwest::Url::parse(&cx.opened_url().expect("remote copy opened"))
        .unwrap()
        .to_file_path()
        .unwrap();
    assert_ne!(opened, std::path::Path::new(&path));
    assert_eq!(
        std::fs::read(&opened).unwrap(),
        b"%PDF-1.4\nremote test fixture\n"
    );
}

#[gpui_kit::test]
fn a_local_message_image_opens_and_escape_or_the_backdrop_closes_it(cx: &mut TestAppContext) {
    let home = std::env::home_dir().unwrap();
    let directory = tempfile::tempdir_in(&home).unwrap();
    let path = directory.path().join("preview.png#draft?2.PNG");
    std::fs::write(&path, STANDARD.decode(PNG).unwrap()).unwrap();
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].local = true;
        let link = format!("`~//{}`", path.strip_prefix(&home).unwrap().display());
        chat.apply_rpc(
            json!({"type": "message_end", "message": {"role": "assistant",
                "content": [{"type": "text", "text": link}]}}),
            cx,
        );
        chat.session.main.set_running(true);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    click_first_text(&mut visual, "message-text-0");
    assert_decoded(&chat, &mut visual);
    draw(&mut visual, window);
    visual.simulate_keystrokes("escape");
    chat.read_with(&visual, |chat, _| {
        assert!(!chat.image_viewer.is_open());
        assert!(chat.session.main.is_running());
    });

    draw(&mut visual, window);
    click_first_text(&mut visual, "message-text-0");
    draw(&mut visual, window);
    let center = visual.debug_bounds("image-preview").unwrap().center();
    visual.simulate_click(center, Default::default());
    assert_decoded(&chat, &mut visual);
    visual.simulate_click(point(px(4.), px(4.)), Default::default());
    assert!(!chat.read_with(&visual, |chat, _| chat.image_viewer.is_open()));
}

#[gpui_kit::test]
fn clicking_a_prompt_or_read_result_image_enlarges_it(cx: &mut TestAppContext) {
    let image = json!({"type": "image", "mimeType": "image/png", "data": PNG});
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "message_end", "message": {"role": "user", "content": [image]}}),
            cx,
        );
        let call = json!({"type": "toolCall", "id": "read-1", "name": "read",
            "arguments": {"path": "/tmp/shot.png"}});
        chat.apply_rpc(
            json!({"type": "message_end", "message": {"role": "assistant", "content": [call]}}),
            cx,
        );
        chat.apply_rpc(
            json!({"type": "tool_execution_end", "toolCallId": "read-1", "toolName": "read",
                "isError": false, "result": {"content": [image]}}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_keystrokes("ctrl-o");
    visual.run_until_parked();
    for selector in ["user-image-0", "read-result-image-0"] {
        draw(&mut visual, window);
        let center = visual.debug_bounds(selector).unwrap().center();
        visual.simulate_click(center, Default::default());
        visual.run_until_parked();
        assert_decoded(&chat, &mut visual);
        visual.simulate_keystrokes("escape");
        assert!(!chat.read_with(&visual, |chat, _| chat.image_viewer.is_open()));
    }
}

fn click_first_text(visual: &mut VisualTestContext, selector: &'static str) {
    let bounds = visual.debug_bounds(selector).unwrap();
    // Click past both the row padding and the inline-code chip's leading padding.
    let on_text = point(bounds.left() + px(16.), bounds.center().y);
    visual.simulate_click(on_text, Default::default());
    visual.run_until_parked();
}

/// `worker` runs `s2`; `s1` on `agent-server` stays the open session.
fn list_unopened_session(chat: &mut ChatView, local: bool) {
    let mut worker = crate::server::Host::new("worker".into(), local);
    worker.sessions = chat.hosts.list[0].sessions.clone();
    worker.sessions[0].session_id = "s2".into();
    worker.sessions[0].cwd = "/work".into();
    chat.hosts.list.push(worker);
}

fn click_inbox_link(
    cx: &mut TestAppContext,
    local: bool,
    link: &str,
) -> (AnyWindowHandle, Entity<ChatView>) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        list_unopened_session(chat, local);
        show_inbox_link(chat, cx, "worker", "s2", link);
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    click_first_text(&mut visual, "question-text-0");
    (window, chat)
}

#[gpui_kit::test]
fn an_inbox_pdf_opens_while_another_session_is_open(cx: &mut TestAppContext) {
    click_inbox_link(cx, true, "`/tmp/review.pdf`");
    assert_eq!(cx.opened_url().as_deref(), Some("file:///tmp/review.pdf"));
}

#[gpui_kit::test]
fn an_inbox_image_on_this_computer_opens_while_a_remote_session_is_open(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("preview.png");
    std::fs::write(&path, STANDARD.decode(PNG).unwrap()).unwrap();
    let (_, chat) = click_inbox_link(cx, true, &format!("[Review]({})", path.display()));
    assert_decoded(&chat, cx);
    chat.update(cx, |chat, _| {
        assert!(
            chat.hosts.take_outbox(0).is_empty(),
            "read by the open session"
        );
        assert_eq!(chat.session.selected.as_ref().unwrap().session_id, "s1");
    });
}

#[gpui_kit::test]
fn an_inbox_image_on_another_machine_is_read_there(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        list_unopened_session(chat, false);
        show_inbox_link(chat, cx, "worker", "s2", "[Review](/tmp/preview.png)");
        let origin = LinkOrigin::Inbox {
            host: 1,
            question_id: "s2:q1".into(),
        };
        for (path, expected) in [
            ("/tmp/it's.png", "cat < '/tmp/it'\\''s.png'"),
            ("~/shot.png", "cat < 'shot.png'"),
            ("shot.png", "cat < '/work/shot.png'"),
        ] {
            let (source, _) = chat
                .file_image_source(path, gpui_kit::ImageFormat::Png, &origin, cx)
                .unwrap();
            let ImageSource::File {
                machine,
                read: FileRead::Ssh(command),
                ..
            } = source
            else {
                panic!("{path} is not read over SSH");
            };
            let args: Vec<_> = command.get_args().collect();
            assert_eq!(args[args.len() - 2..], ["worker", expected]);
            assert_eq!(machine, "worker");
        }
        assert!(
            chat.hosts.take_outbox(0).is_empty(),
            "read by the open session"
        );
    });
}

#[gpui_kit::test]
async fn an_ssh_read_returns_the_bytes_or_the_remote_error(cx: &mut TestAppContext) {
    let read = |script: &str| {
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", script]);
        FileRead::Ssh(command).load(gpui_kit::ImageFormat::Png, cx.executor())
    };
    assert_eq!(read("printf image").await.unwrap().0, b"image");
    let error = read("printf partial; echo 'No such file' >&2; exit 1").await;
    assert_eq!(
        error.unwrap_err().to_string(),
        "No such file (exit status: 1)"
    );
}

#[gpui_kit::test]
async fn a_failed_file_read_names_the_machine(cx: &mut TestAppContext) {
    let source = ImageSource::File {
        path: "~/gone.png".into(),
        machine: "agent-server".into(),
        format: gpui_kit::ImageFormat::Png,
        read: FileRead::Local("/nonexistent/gone.png".into()),
    };
    let renderer = cx.update(|cx| cx.svg_renderer());
    let error = source.load(renderer, cx.executor()).await.unwrap_err();
    assert_eq!(
        format!("{error:#}"),
        "could not read ~/gone.png on agent-server: No such file or directory (os error 2)"
    );
}

fn show_inbox_link(
    chat: &mut ChatView,
    cx: &mut gpui_kit::Context<ChatView>,
    machine: &str,
    session: &str,
    link: &str,
) {
    let question = json!({"questionId": format!("{session}:q1"), "sessionId": session, "state": "pending",
            "questions": [{"question": link, "options": [{"label": "Done"}]}]});
    let message = json!({"type": "question_updated", "hostId": machine, "revision": 10, "question": question});
    for event in chat.hosts.receive(0, message) {
        chat.on_hub_event(0, event, cx);
    }
    chat.open_next_question(cx);
}

#[gpui_kit::test]
fn an_inbox_question_of_an_unlisted_session_reads_no_machine(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        show_inbox_link(
            chat,
            cx,
            "agent-server",
            "s2",
            "[Review the screenshot](/tmp/preview.png)",
        );
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    click_first_text(&mut visual, "question-text-0");
    assert!(!chat.read_with(&visual, |chat, _| chat.image_viewer.is_open()));
    chat.update(&mut visual, |chat, _| {
        assert!(chat.hosts.take_outbox(0).is_empty())
    });
    visual.update(|window, cx| assert_eq!(window.notifications(cx).len(), 1));
}

fn deliver_remote_read(
    cx: &mut TestAppContext,
    chat: &Entity<ChatView>,
    request: &serde_json::Value,
    result: serde_json::Value,
) {
    let reply = json!({"type":"response", "command":"call_tool", "id":request["command"]["id"],
            "success":true, "data":{"result":result}});
    let response = json!({"type":"response", "command":"session_rpc", "id":request["id"],
            "success":true, "data":{"response":reply}});
    chat.update(cx, |chat, cx| {
        for event in chat.hosts.receive(0, response) {
            chat.on_hub_event(0, event, cx);
        }
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn clicking_inline_windows_image_reads_exact_remote_path_and_decodes_png(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let content = json!({"type":"text", "text":format!("`{WINDOWS_SCREENSHOT}`")});
    let message = json!({"role":"assistant", "content":[content]});
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(json!({"type":"message_end", "message":message}), cx);
        chat.links.clear();
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    click_first_text(&mut visual, "message-text-0");

    let [request]: [serde_json::Value; 1] = chat
        .update(&mut visual, |chat, _| chat.hosts.take_outbox(0))
        .try_into()
        .expect("one remote request after clicking the screenshot");
    assert_eq!(request["type"], "session_rpc");
    assert_eq!(request["sessionId"], "s1");
    let command = &request["command"];
    assert_eq!(command["type"], "call_tool");
    assert_eq!(command["toolName"], "read");
    assert_eq!(command["params"]["path"], WINDOWS_SCREENSHOT);

    deliver_remote_read(
        &mut visual,
        &chat,
        &request,
        json!({"content":[{"type":"image", "mimeType":"image/png", "data":PNG}]}),
    );
    assert_decoded(&chat, &mut visual);
}

#[gpui_kit::test]
fn a_remote_image_preview_accepts_only_its_own_read_reply(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    invoke_message_link(cx, window, &chat, "~/first.png");
    let [first]: [serde_json::Value; 1] = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .try_into()
        .unwrap();
    invoke_message_link(cx, window, &chat, "~/remote.svg");
    let [request]: [serde_json::Value; 1] = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .try_into()
        .unwrap();
    assert_eq!(request["type"], "session_rpc");
    assert_eq!(request["sessionId"], "s1");
    let command = &request["command"];
    assert_eq!(command["toolName"], "read");
    assert_eq!(command["params"]["path"], "~/remote.svg");
    deliver_remote_read(
        cx,
        &chat,
        &first,
        json!({"isError":true,"content":[{"type":"text","text":"first.png is missing"}]}),
    );
    assert!(chat.read_with(cx, |chat, _| chat.image_viewer.is_open()));
    cx.update_window(window, |_, window, cx| {
        assert!(window.notifications(cx).is_empty())
    })
    .unwrap();
    // The second path suggests SVG, but its read returns PNG bytes and a text note.
    deliver_remote_read(
        cx,
        &chat,
        &request,
        json!({"content":[
            {"type":"text", "text":"Read image file [image/png]"},
            {"type":"image", "mimeType":"image/png", "data":PNG}
        ]}),
    );
    assert_decoded(&chat, cx);
}
