use crate::app::tests::{draw, open_chat};
use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

fn submit_text(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    chat: &gpui_kit::Entity<super::ChatView>,
    text: &str,
) {
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
            chat.submit(window, cx);
        });
    })
    .unwrap();
}

fn set_draft(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    chat: &gpui_kit::Entity<super::ChatView>,
    text: &str,
) {
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        });
    })
    .unwrap();
}

fn pending_is_visible(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle) -> bool {
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.debug_bounds("pending-submission").is_some()
}

#[gpui_kit::test]
fn a_main_prompt_stays_pending_until_echo_without_replacing_the_next_draft(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    submit_text(cx, window, &chat, "first prompt");
    draw(cx, window);

    assert!(pending_is_visible(cx, window));
    set_draft(cx, window, &chat, "next draft");
    let prompt = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .into_iter()
        .find(|frame| frame["command"]["type"] == "prompt")
        .expect("main prompt sent");
    assert_eq!(prompt["command"]["message"], "first prompt");
    draw(cx, window);
    assert!(pending_is_visible(cx, window));

    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "message_start", "message": {"role": "user",
                "content": [{"type": "text", "text": "first prompt"}]}}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);

    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "next draft");
    });
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
}

#[gpui_kit::test]
fn an_accepted_screenshot_leaves_the_composer_without_waiting_for_transcript_delivery(
    cx: &mut TestAppContext,
) {
    use std::path::PathBuf;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.attachments
            .push(PathBuf::from("/tmp/fixture-shot.png"));
    });
    submit_text(cx, window, &chat, "screenshot");
    draw(cx, window);
    assert!(pending_is_visible(cx, window));
    let frame = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .into_iter()
        .find(|frame| frame["command"]["type"] == "prompt")
        .expect("screenshot submitted");
    assert_eq!(
        frame["command"]["message"],
        "screenshot\n/tmp/fixture-shot.png"
    );
    set_draft(cx, window, &chat, "next draft");
    chat.update(cx, |chat, cx| {
        let response = json!({"type":"response", "id":frame["id"], "command":"session_rpc", "success":true,
            "data":{"response":{"type":"response", "command":"prompt", "id":frame["command"]["id"], "success":true}}});
        for event in chat.hosts.receive(0,response) { chat.on_hub_event(0,event,cx); }
        cx.notify();
    });
    draw(cx, window);
    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "next draft")
    });
}

#[gpui_kit::test]
fn a_steer_stays_pending_until_its_queue_acknowledgement(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.main.set_running(true);
    });
    submit_text(cx, window, &chat, "steer this turn");
    draw(cx, window);

    assert!(pending_is_visible(cx, window));
    let commands = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let prompt = commands
        .iter()
        .find(|frame| frame["command"]["type"] == "prompt")
        .expect("steer prompt sent");
    assert_eq!(prompt["command"]["streamingBehavior"], "steer");
    assert_eq!(prompt["command"]["message"], "steer this turn");

    set_draft(cx, window, &chat, "next draft");
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "queue_update", "steering": ["steer this turn"], "followUp": []}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);

    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "next draft");
    });
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
}

#[gpui_kit::test]
fn a_follow_up_stays_pending_until_its_queue_acknowledgement(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.main.set_running(true);
        chat.enter_queues = true;
    });
    submit_text(cx, window, &chat, "follow up after this");
    draw(cx, window);

    assert!(pending_is_visible(cx, window));
    let prompt = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .into_iter()
        .find(|frame| frame["command"]["type"] == "prompt")
        .expect("follow-up prompt sent");
    assert_eq!(prompt["command"]["streamingBehavior"], "followUp");
    assert_eq!(prompt["command"]["message"], "follow up after this");

    set_draft(cx, window, &chat, "next draft");
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "queue_update", "steering": [],
                "followUp": ["follow up after this"]}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);

    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "next draft");
    });
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
}

#[gpui_kit::test]
fn a_rejected_async_prompt_is_restored_ahead_of_the_next_draft(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    submit_text(cx, window, &chat, "retry this prompt");
    draw(cx, window);

    let prompt_id: Value = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .into_iter()
        .find(|frame| frame["command"]["type"] == "prompt")
        .expect("main prompt sent")["command"]["id"]
        .clone();
    set_draft(cx, window, &chat, "next draft");
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "response", "id": prompt_id, "command": "prompt",
                "success": false, "error": "session rejected prompt"}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);

    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(
            chat.input.read(cx).value(),
            "retry this prompt\n\nnext draft"
        );
    });
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
}
