//! Prompt, steering, and follow-up acknowledgement.

use super::*;

#[gpui_kit::test]
fn typing_and_enter_are_ignored_until_the_prompt_echo(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    submit_text(cx, window, &chat, "first prompt");
    draw(cx, window);

    assert!(pending_is_visible(cx, window));
    cx.simulate_keystrokes(window, "x enter alt-enter");
    chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), ""));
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
    cx.simulate_keystrokes(window, "y");
    chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), "y"));
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
}

#[gpui_kit::test]
fn a_steer_stays_pending_until_its_queue_acknowledgement(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.session.main.set_running(true);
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
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"queue_update", "steering":[], "followUp":["steer this turn"]}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    assert!(
        pending_is_visible(cx, window),
        "a follow-up cannot confirm a steer"
    );

    cx.simulate_keystrokes(window, "x");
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
        assert_eq!(chat.input.read(cx).value(), "");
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
        chat.session.main.set_running(true);
        chat.composer.enter_queues = true;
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
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"queue_update", "steering":["follow up after this"], "followUp":[]}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    assert!(
        pending_is_visible(cx, window),
        "a steer cannot confirm a follow-up"
    );

    cx.simulate_keystrokes(window, "x");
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
        assert_eq!(chat.input.read(cx).value(), "");
    });
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
}
