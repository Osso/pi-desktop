use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui_kit::{AnyWindowHandle, Entity, TestAppContext, VisualTestContext, size};
use serde_json::{Value, json};

use crate::app::ChatView;
use crate::app::tests::{apply_frame, click, draw, open_chat};

/// Two pixels wide, one high.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR4nGP4z8DwHwQBEPgD/U6VwW8AAAAASUVORK5CYII=";

fn ask(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>, Vec<Value>) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.take_outbox(0);
    });
    let questions = json!([{"question": "Which look?", "image": "/work/now", "options": [
        {"label": "A", "image": "/work/a.png"},
        {"label": "B", "image": "/work/now"},
        {"label": "C"},
    ]}]);
    let request = json!({"type": "extension_ui_request", "method": "questions", "id": "q",
        "questions": questions});
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(request, cx);
        cx.notify();
    });
    draw(cx, window);
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let reads = sent
        .into_iter()
        .filter(|frame| frame["type"] == "read_session_file");
    (window, chat, reads.collect())
}

fn reply(chat: &Entity<ChatView>, cx: &mut TestAppContext, request: &Value, result: Value) {
    let mut frame =
        json!({"type": "response", "command": "read_session_file", "id": request["id"]});
    frame
        .as_object_mut()
        .unwrap()
        .extend(result.as_object().unwrap().clone());
    apply_frame(chat, cx, frame);
    cx.run_until_parked();
}

fn drawn(cx: &mut TestAppContext, window: AnyWindowHandle, selector: &'static str) -> bool {
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.debug_bounds(selector).is_some()
}

#[gpui_kit::test]
fn pictures_come_from_the_asking_session_and_enlarge_without_picking(cx: &mut TestAppContext) {
    let (window, chat, reads) = ask(cx);
    // A path used twice is read once.
    let paths: Vec<_> = reads.iter().map(|read| read["path"].clone()).collect();
    assert_eq!(paths, ["/work/a.png", "/work/now"]);
    assert_eq!(reads[0]["sessionId"], "s1");
    assert_eq!(reads[0]["hostId"], "agent-server");
    assert!(!drawn(cx, window, "question-picture-0"));

    // The bytes tell the format: this file has no extension.
    let file = json!({"success": true, "data": {"mimeType": "image/png", "data": PNG}});
    reply(&chat, cx, &reads[1], file);
    assert!(drawn(cx, window, "question-picture-0"));
    assert!(!drawn(cx, window, "question-picture-0-0"));
    click(cx, window, "question-picture-0-1");
    cx.run_until_parked();
    assert!(drawn(cx, window, "image-preview"));
    chat.read_with(cx, |chat, _| {
        let form = &chat.questions.as_ref().unwrap().form;
        assert!(!form.is_selected(0, "B"));
    });
}

#[gpui_kit::test]
fn a_picture_that_cannot_be_read_leaves_the_question_usable(cx: &mut TestAppContext) {
    let (window, chat, reads) = ask(cx);
    let gone = json!({"success": false, "error": {"code": "read_failed", "message": "gone"}});
    reply(&chat, cx, &reads[0], gone);
    let text = STANDARD.encode("text");
    let text = json!({"success": true, "data": {"mimeType": "image/png", "data": text}});
    reply(&chat, cx, &reads[1], text);
    // Each failure shows its note in the picture's place.
    assert!(drawn(cx, window, "question-picture-0-0"));
    assert!(drawn(cx, window, "question-picture-0"));
    click(cx, window, "question-choice-0-0");
    chat.read_with(cx, |chat, _| {
        let form = &chat.questions.as_ref().unwrap().form;
        assert!(form.is_selected(0, "A"));
    });
}

#[test]
fn a_picture_is_made_smaller_but_not_larger() {
    let largest = size(320., 200.);
    assert_eq!(super::fitted(size(1600., 800.), largest), size(320., 160.));
    assert_eq!(super::fitted(size(100., 400.), largest), size(50., 200.));
    assert_eq!(super::fitted(size(20., 10.), largest), size(20., 10.));
}
