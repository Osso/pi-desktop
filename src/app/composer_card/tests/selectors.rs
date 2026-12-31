use super::level_title;

#[gpui_kit::test]
fn sub_agent_effort_menu_sends_only_the_child_setting(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::VisualTestContext;
    use serde_json::json;
    for completed in [false, true] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents.load(&[json!({"id":"child-1", "agentType":"implement", "lifecycle":"running", "model":{"providerId":"proxy", "modelId":"astra", "thinkingLevel":"high"}})]);
        chat.select_agent(Some("child-1".into()), cx);
        chat.hosts.take_outbox(0);
    });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let trigger = visual
            .debug_bounds("composer-effort-High")
            .expect("child effort beside model");
        visual.simulate_click(trigger.center(), Default::default());
        draw(&mut visual, window);
        if completed {
            chat.update(&mut visual, |chat, _| {
            chat.agents.update(&json!({"id":"child-1", "agentType":"implement", "lifecycle":"completed", "revision":2}));
        });
        }
        visual.simulate_keystrokes("down enter");
        let sent = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
        let commands: Vec<_> = sent.iter().map(|f| &f["command"]).collect();
        if completed {
            assert!(commands.is_empty(), "finished child: {commands:?}");
            continue;
        }
        assert_eq!(commands.len(), 1, "{commands:?}");
        assert_eq!(commands[0]["type"], "call_tool");
        assert_eq!(commands[0]["toolName"], "set_agent_model");
        assert_eq!(commands[0]["params"]["agentId"], "child-1");
        assert_eq!(commands[0]["params"]["thinkingLevel"], "off");
    }
}

#[gpui_kit::test]
fn fast_selector_follows_session_status_and_preserves_the_draft(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::VisualTestContext;
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.composer.commands.load(&[json!({"name":"fast"})]);
        chat.apply_rpc(json!({"type":"response","command":"get_state","success":true,"data":{"model":{"provider":"openai-codex","id":"gpt-test","reasoning":true},"thinkingLevel":"high", "extensionStatuses":{"codex-fast":"fast ultra"}}}), cx);
    });
    draw(cx, window);
    cx.simulate_input(window, "unsent draft");
    let mut visual = VisualTestContext::from_window(window, cx);
    let fast = visual
        .debug_bounds("composer-fast-ultra")
        .expect("Ultra from the RPC snapshot");
    let effort = visual.debug_bounds("composer-effort-High").unwrap();
    assert!(fast.center().x > effort.center().x);
    visual.simulate_click(fast.center(), Default::default());
    draw(&mut visual, window);
    visual.simulate_keystrokes("down enter");
    chat.update(&mut visual, |chat, cx| {
        let frames = chat.hosts.take_outbox(0);
        assert_eq!(frames.len(), 1);
        let command = &frames[0]["command"];
        assert_eq!(command["type"], "prompt");
        assert_eq!(command["message"], "/fast off");
        assert_eq!(command["streamingBehavior"], "steer");
        assert_eq!(command["automatic"], true);
        assert_eq!(chat.input.read(cx).value(), "unsent draft");
        chat.apply_rpc(
            json!({"type":"extension_ui_request","method":"setStatus","statusKey":"codex-fast"}),
            cx,
        );
    });
    draw(&mut visual, window);
    assert!(visual.debug_bounds("composer-fast-off").is_some());
    chat.update(&mut visual, |chat, cx| {
        let owner = chat.session.selected.clone().unwrap();
        chat.select_agent(Some("helper".into()), cx);
        chat.hosts.take_outbox(0);
        chat.apply_composer_fast_mode(&owner, "ultra", cx);
        assert!(chat.hosts.take_outbox(0).is_empty());
    });
    draw(&mut visual, window);
    assert!(visual.debug_bounds("composer-fast-off").is_none());
    chat.update(&mut visual, |chat, cx| {
        chat.select_main(cx);
        chat.apply_rpc(
            json!({"type":"response", "command":"get_commands", "success":true, "data":{}}),
            cx,
        );
        cx.notify();
    });
    draw(&mut visual, window);
    assert!(
        visual.debug_bounds("composer-fast-off").is_some(),
        "a missing command list must not hide Fast"
    );
    chat.update(&mut visual, |chat, cx| {
        chat.apply_rpc(json!({"type":"response", "command":"get_commands", "success":true, "data":{"commands":[]}}), cx);
        cx.notify();
    });
    draw(&mut visual, window);
    assert!(visual.debug_bounds("composer-fast-off").is_none());
}

#[gpui_kit::test]
fn typing_goes_on_in_the_composer_after_a_toolbar_button_is_clicked(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{click, draw, open_chat};
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    cx.simulate_input(window, "winter");
    let queued = chat.read_with(cx, |chat, _| chat.composer.enter_queues);
    click(cx, window, "composer-enter-mode");
    draw(cx, window);
    cx.simulate_input(window, " garden");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.composer.enter_queues, !queued, "the click counted");
        assert_eq!(chat.input.read(cx).value(), "winter garden");
    });
}

#[test]
fn thinking_levels_read_as_titles() {
    assert_eq!(level_title("medium"), "Medium");
    assert_eq!(level_title("xhigh"), "XHigh");
    assert_eq!(level_title("off"), "No thinking");
}
