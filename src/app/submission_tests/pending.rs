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

/// Answer the shown child's history request with the user messages `texts`.
fn load_child_prompts(
    chat: &mut super::super::ChatView,
    texts: &[&str],
    cx: &mut gpui_kit::Context<super::super::ChatView>,
) {
    let request = chat
        .hosts
        .take_outbox(0)
        .into_iter()
        .rfind(|frame| frame["command"]["type"] == "get_agent_messages")
        .expect("the child's history was requested");
    let messages: Vec<_> = texts
        .iter()
        .map(|text| json!({"role": "user", "inputSource": "interactive", "content": text}))
        .collect();
    chat.apply_rpc(
        json!({"type": "response", "command": "get_agent_messages",
            "id": request["command"]["id"], "success": true, "data": {"messages": messages}}),
        cx,
    );
    cx.notify();
}

fn report_child(
    chat: &mut super::super::ChatView,
    revision: u64,
    lifecycle: &str,
    cx: &mut gpui_kit::Context<super::super::ChatView>,
) {
    chat.apply_rpc(
        json!({"type": "agent_updated", "agent": {"id": "helper", "lifecycle": lifecycle, "revision": revision}}),
        cx,
    );
    chat.apply_agent_updates(cx);
}

fn steer_and_accept(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    chat: &gpui_kit::Entity<super::super::ChatView>,
    text: &str,
) {
    submit_text(cx, window, chat, text);
    draw(cx, window);
    assert!(pending_is_visible(cx, window), "shown before the answer");
    chat.update(cx, |chat, cx| {
        let sent = chat.hosts.take_outbox(0).pop().expect("steer sent");
        assert_eq!(sent["command"]["type"], "steer_agent");
        chat.apply_rpc(
            json!({"type": "response", "command": "steer_agent",
                "id": sent["command"]["id"], "success": true}),
            cx,
        );
        cx.notify();
    });
}

fn open_helper(
    cx: &mut TestAppContext,
    prompts: &[&str],
) -> (
    gpui_kit::AnyWindowHandle,
    gpui_kit::Entity<super::super::ChatView>,
) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents
            .load(&[json!({"id": "helper", "lifecycle": "running", "revision": 1})]);
        chat.select_agent(Some("helper".into()), cx);
        load_child_prompts(chat, prompts, cx);
    });
    (window, chat)
}

#[gpui_kit::test]
fn a_message_to_a_child_stays_visible_until_its_transcript_has_it(cx: &mut TestAppContext) {
    let (window, chat) = open_helper(cx, &["go on"]);
    steer_and_accept(cx, window, &chat, "go on");
    steer_and_accept(cx, window, &chat, "go on");
    // The composer is free while the child has not read them.
    chat.read_with(cx, |chat, _| {
        assert!(!chat.composer_pending());
        assert_eq!(chat.pending_steers(), ["go on", "go on"]);
    });
    for (revision, prompts, left) in [
        (2, &["go on"][..], 2),
        (3, &["go on", "go on"], 1),
        (4, &["go on", "go on", "go on"], 0),
    ] {
        chat.update(cx, |chat, cx| {
            report_child(chat, revision, "steering_pending", cx);
            load_child_prompts(chat, prompts, cx);
            assert_eq!(chat.pending_steers().len(), left);
        });
        draw(cx, window);
        assert_eq!(pending_is_visible(cx, window), left > 0);
    }
}

#[gpui_kit::test]
fn a_pending_message_to_a_child_shows_only_in_that_childs_view(cx: &mut TestAppContext) {
    let (window, chat) = open_helper(cx, &[]);
    steer_and_accept(cx, window, &chat, "check the map");
    chat.update(cx, |chat, cx| chat.select_main(cx));
    draw(cx, window);
    assert!(!pending_is_visible(cx, window));
    chat.update(cx, |chat, cx| chat.select_agent(Some("helper".into()), cx));
    draw(cx, window);
    assert!(pending_is_visible(cx, window));
    chat.update(cx, |chat, cx| {
        load_child_prompts(chat, &["check the map"], cx)
    });
    draw(cx, window);
    assert!(!pending_is_visible(cx, window));
}

#[gpui_kit::test]
fn a_child_that_ends_without_reading_a_message_returns_its_text(cx: &mut TestAppContext) {
    let (window, chat) = open_helper(cx, &[]);
    steer_and_accept(cx, window, &chat, "read this");
    steer_and_accept(cx, window, &chat, "never read");
    chat.update(cx, |chat, cx| {
        report_child(chat, 2, "completed", cx);
        load_child_prompts(chat, &["read this"], cx);
        assert!(chat.session_action_errors[0].contains("ended before"));
    });
    draw(cx, window);
    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "never read");
    });
}

#[gpui_kit::test]
fn a_refused_message_to_a_child_keeps_its_text_and_reports_the_reason(cx: &mut TestAppContext) {
    let (window, chat) = open_helper(cx, &[]);
    submit_text(cx, window, &chat, "stop the build");
    chat.update(cx, |chat, cx| {
        let sent = chat.hosts.take_outbox(0).pop().expect("steer sent");
        chat.apply_rpc(
            json!({"type": "response", "command": "steer_agent", "id": sent["command"]["id"],
                "success": false, "error": "owned by foreman build"}),
            cx,
        );
        report_child(chat, 2, "running", cx);
        load_child_prompts(chat, &[], cx);
        assert_eq!(chat.session_action_errors.len(), 1);
        assert!(chat.session_action_errors[0].contains("owned by foreman build"));
    });
    draw(cx, window);
    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "stop the build");
    });
}

#[gpui_kit::test]
fn held_messages_of_the_main_session_show_as_bubbles_outside_the_child_view(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_helper(cx, &[]);
    chat.update(cx, |chat, cx| {
        chat.select_main(cx);
        chat.session.main.set_running(true);
        chat.apply_rpc(
            json!({"type": "queue_update", "steering": ["line\n".repeat(60)],
                "followUp": ["then publish"], "steeringSentAtMs": [1798750800000_i64],
                "followUpSentAtMs": [null]}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let steer = visual.debug_bounds("pending-message-0").expect("the steer");
    let follow_up = visual
        .debug_bounds("pending-message-1")
        .expect("the follow-up");
    let time = visual
        .debug_bounds("queued-time-0")
        .expect("known send time");
    assert!(time.top() >= steer.bottom() && time.bottom() <= follow_up.top());
    assert!(visual.debug_bounds("queued-time-1").is_none());
    assert!(steer.size.height > follow_up.size.height * 4.);
    assert!(steer.size.height <= gpui_kit::px(160.), "{steer:?}");

    chat.update(cx, |chat, cx| chat.select_agent(Some("helper".into()), cx));
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("pending-message-0").is_none());
}

/// The report: the message being sent was larger than the text in the prompt box.
#[gpui_kit::test]
fn a_message_being_sent_keeps_the_size_of_the_typed_text(cx: &mut TestAppContext) {
    let text = "first line\nsecond line\nthird line";
    for size in [16., 24.] {
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            gpui_kit::component::Theme::global_mut(cx).font_size = gpui_kit::px(size);
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.input
                    .update(cx, |input, cx| input.set_value(text, window, cx));
            });
        })
        .unwrap();
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let typed = visual.debug_bounds("prompt-box").expect("prompt box");
        submit_text(cx, window, &chat, text);
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let sending = visual.debug_bounds("pending-submission").expect("sending");
        assert_eq!(sending, typed, "text size {size}");
    }
}

/// The parent is shown when the child accepts an equal message: the bubble
/// was gone as soon as the child was opened again.
#[gpui_kit::test]
fn a_message_accepted_off_view_is_not_taken_for_an_older_equal_one(cx: &mut TestAppContext) {
    let (window, chat) = open_helper(cx, &["go on"]);
    submit_text(cx, window, &chat, "go on");
    chat.update(cx, |chat, cx| {
        let sent = chat.hosts.take_outbox(0).pop().expect("steer sent");
        chat.select_main(cx);
        chat.apply_rpc(
            json!({"type": "response", "command": "steer_agent",
                "id": sent["command"]["id"], "success": true}),
            cx,
        );
        chat.select_agent(Some("helper".into()), cx);
        load_child_prompts(chat, &["go on"], cx);
        assert_eq!(chat.pending_steers(), ["go on"]);
        report_child(chat, 2, "running", cx);
        load_child_prompts(chat, &["go on", "go on"], cx);
        assert!(chat.pending_steers().is_empty());
    });
}
