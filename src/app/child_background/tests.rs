use gpui_kit::{AnyWindowHandle, Context, Entity, MouseButton, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use crate::app::{
    ChatView,
    tests::{click_before_repaint, draw, open_chat},
};
use crate::transcript::{Row, ToolStatus};

fn tool_message(id: &str) -> Value {
    json!({"role":"assistant", "content":[{
        "type":"toolCall", "id":id, "name":"bash", "arguments":{"command":"sleep 30"}
    }]})
}

fn agents(revision: u64) -> Value {
    json!({"type":"response", "command":"get_agents", "success":true, "data":{"agents":[
        {"id":"cedar", "lifecycle":"running", "revision":revision},
        {"id":"maple", "lifecycle":"running", "revision":1}
    ]}})
}

fn rpc_reply(chat: &mut ChatView, request: &Value, response: Value, cx: &mut Context<ChatView>) {
    let envelope = json!({"type":"response", "command":"session_rpc", "id":request["id"],
        "success":true, "data":{"response":response}});
    for event in chat.hosts.receive(0, envelope) {
        chat.on_hub_event(0, event, cx);
    }
    cx.notify();
}

/// The transcript reply must match the outstanding read of this child.
fn load_tool(
    chat: &mut ChatView,
    agent: &str,
    call: &str,
    advertise: bool,
    cx: &mut Context<ChatView>,
) {
    let advertised = advertise.then_some(call);
    load_child(chat, agent, call, advertised, false, cx);
}

/// A child transcript with `call`, optionally finished, and the call ID the runtime reports.
fn load_child(
    chat: &mut ChatView,
    agent: &str,
    call: &str,
    advertised: Option<&str>,
    finished: bool,
    cx: &mut Context<ChatView>,
) {
    let frames = chat.hosts.take_outbox(0);
    let request = frames
        .iter()
        .find(|frame| frame["command"]["type"] == "get_agent_messages")
        .expect("child transcript request");
    assert_eq!(request["command"]["agentId"], agent);
    let mut messages = vec![tool_message(call)];
    if finished {
        messages.push(
            json!({"role":"toolResult", "toolCallId":call, "toolName":"bash",
            "content":[{"type":"text", "text":"done"}], "isError":false}),
        );
    }
    let mut data = json!({"messages":messages});
    if let Some(advertised) = advertised {
        data["detachableToolCallId"] = json!(advertised);
    }
    rpc_reply(
        chat,
        request,
        json!({"type":"response", "command":"get_agent_messages", "id":request["command"]["id"],
            "success":true, "data":data}),
        cx,
    );
    assert!(
        chat.shown()
            .rows()
            .iter()
            .any(|row| matches!(row, Row::Tool(tool) if tool.id == call))
    );
}

fn running_child(cx: &mut TestAppContext, advertise: bool) -> (AnyWindowHandle, Entity<ChatView>) {
    let advertised = advertise.then_some("cedar-call");
    running_child_with(cx, advertised, false)
}

fn running_child_with(
    cx: &mut TestAppContext,
    advertised: Option<&str>,
    finished: bool,
) -> (AnyWindowHandle, Entity<ChatView>) {
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        chat.apply_rpc(json!({"type":"message_end", "message":tool_message("parent-call")}), cx);
        chat.apply_rpc(json!({"type":"tool_execution_start", "toolCallId":"parent-call", "toolName":"bash",
            "args":{"command":"sleep 30"}}), cx);
        assert!(chat.main.is_running());
        assert!(matches!(chat.main.rows(), [Row::Tool(tool)] if tool.id == "parent-call" && tool.status == ToolStatus::Running));
        chat.apply_rpc(agents(1), cx);
        chat.select_agent(Some("cedar".into()), cx);
        load_child(chat, "cedar", "cedar-call", advertised, finished, cx);
    });
    draw(cx, window);
    (window, chat)
}

fn click_background(cx: &mut TestAppContext, window: AnyWindowHandle) {
    let mut visual = VisualTestContext::from_window(window, cx);
    let button = visual
        .debug_bounds("background-child-tool")
        .expect("advertised child tool has a background button");
    visual.simulate_click(button.center(), Default::default());
}

fn take_detach(chat: &mut ChatView, agent: &str, call: &str) -> Value {
    let frames = chat.hosts.take_outbox(0);
    let [request] = frames.as_slice() else {
        panic!("expected only the targeted detach request, got {frames:?}");
    };
    assert_eq!(request["type"], "session_rpc");
    assert_eq!(request["sessionId"], "s1");
    assert_eq!(request["command"]["type"], "detach_agent_tool");
    assert_eq!(request["command"]["agentId"], agent);
    assert_eq!(request["command"]["toolCallId"], call);
    assert!(request["command"]["id"].is_string());
    request.clone()
}

#[gpui_kit::test]
fn child_background_button_and_ctrl_b_target_only_the_child_tool(cx: &mut TestAppContext) {
    for keyboard in [false, true] {
        let (window, chat) = running_child(cx, true);
        let parent = chat.read_with(cx, |chat, _| chat.main.rows().to_vec());
        if keyboard {
            cx.simulate_keystrokes(window, "ctrl-b");
        } else {
            click_background(cx, window);
        }
        chat.update(cx, |chat, _| {
            take_detach(chat, "cedar", "cedar-call");
            assert!(chat.main.is_running());
            assert_eq!(chat.main.rows(), parent);
        });
    }
}

#[gpui_kit::test]
fn a_held_background_click_cannot_detach_a_replacement_call(cx: &mut TestAppContext) {
    for repaint in [false, true] {
        let (window, chat) = running_child(cx, true);
        let at = VisualTestContext::from_window(window, cx)
            .debug_bounds("background-child-tool")
            .expect("first call's background button")
            .center();
        let replace = |chat: &mut ChatView, cx: &mut Context<ChatView>| {
            chat.apply_rpc(agents(2), cx);
            load_tool(chat, "cedar", "replacement-call", true, cx);
        };
        if repaint {
            let mut visual = VisualTestContext::from_window(window, cx);
            visual.simulate_mouse_down(at, MouseButton::Left, Default::default());
            chat.update(&mut visual, replace);
            draw(&mut visual, window);
            let next = visual
                .debug_bounds("background-child-tool")
                .expect("replacement call's background button");
            assert!(next.contains(&at));
            visual.simulate_mouse_up(at, MouseButton::Left, Default::default());
        } else {
            click_before_repaint(cx, window, &chat, at, replace);
        }
        chat.update(cx, |chat, _| {
            let sent = chat.hosts.take_outbox(0);
            assert!(sent.is_empty(), "stale click sent a request: {sent:?}");
        });
        draw(cx, window);
        click_background(cx, window);
        chat.update(cx, |chat, _| {
            take_detach(chat, "cedar", "replacement-call");
        });
    }
}

fn detach_response(request: &Value, success: bool) -> Value {
    let id = &request["command"]["id"];
    match success {
        true => json!({"type":"response", "command":"detach_agent_tool", "id":id,
            "success":true, "data":{"detached":true}}),
        false => json!({"type":"response", "command":"detach_agent_tool", "id":id,
            "success":false, "error":"The requested child tool already finished"}),
    }
}

/// Leave cedar for the parent, or for its sibling maple with its own running call.
fn leave_cedar(chat: &mut ChatView, sibling: bool, cx: &mut Context<ChatView>) {
    if sibling {
        chat.select_agent(Some("maple".into()), cx);
        load_tool(chat, "maple", "maple-call", true, cx);
    } else {
        chat.select_main(cx);
    }
}

/// A reply to the shown child's own request does reach its transcript.
fn detach_maple_and_see_its_notice(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    chat: &Entity<ChatView>,
) {
    draw(cx, window);
    click_background(cx, window);
    chat.update(cx, |chat, cx| {
        let request = take_detach(chat, "maple", "maple-call");
        rpc_reply(chat, &request, detach_response(&request, true), cx);
        assert!(matches!(chat.shown().rows().last(), Some(Row::Notice { text, error: false }) if text.contains("background")));
    });
}

#[gpui_kit::test]
fn late_child_detach_replies_do_not_change_parent_or_sibling_transcripts(cx: &mut TestAppContext) {
    for (sibling, success) in [(false, false), (false, true), (true, false), (true, true)] {
        let (window, chat) = running_child(cx, true);
        click_background(cx, window);
        chat.update(cx, |chat, cx| {
            let request = take_detach(chat, "cedar", "cedar-call");
            let parent = chat.main.rows().to_vec();
            leave_cedar(chat, sibling, cx);
            let shown = chat.shown().rows().to_vec();
            rpc_reply(chat, &request, detach_response(&request, success), cx);
            assert_eq!(
                chat.shown().rows(),
                shown,
                "late reply reached the shown transcript"
            );
            assert_eq!(
                chat.main.rows(),
                parent,
                "late reply reached the parent transcript"
            );
            assert!(chat.main.is_running());
        });
        if sibling {
            detach_maple_and_see_its_notice(cx, window, &chat);
        }
    }
}

/// The reported ID must name an unfinished row of the shown child transcript.
#[gpui_kit::test]
fn a_mismatched_or_finished_call_cannot_be_backgrounded(cx: &mut TestAppContext) {
    for (advertised, finished) in [("other-call", false), ("cedar-call", true)] {
        let (window, chat) = running_child_with(cx, Some(advertised), finished);
        assert!(
            VisualTestContext::from_window(window, cx)
                .debug_bounds("background-child-tool")
                .is_none()
        );
        cx.simulate_keystrokes(window, "ctrl-b");
        chat.update(cx, |chat, _| {
            let sent = chat.hosts.take_outbox(0);
            assert!(
                sent.is_empty(),
                "{advertised} finished={finished} sent {sent:?}"
            );
            assert!(chat.main.is_running());
        });
    }
}

#[gpui_kit::test]
fn a_runtime_without_detachable_tool_metadata_sends_no_detach(cx: &mut TestAppContext) {
    let (window, chat) = running_child(cx, false);
    let parent = chat.read_with(cx, |chat, _| chat.main.rows().to_vec());
    let mut visual = VisualTestContext::from_window(window, cx);
    if let Some(button) = visual.debug_bounds("background-child-tool") {
        visual.simulate_click(button.center(), Default::default());
    }
    cx.simulate_keystrokes(window, "ctrl-b");
    chat.update(cx, |chat, _| {
        let sent = chat.hosts.take_outbox(0);
        assert!(
            sent.is_empty(),
            "runtime did not advertise a detachable call: {sent:?}"
        );
        assert!(chat.main.is_running());
        assert_eq!(chat.main.rows(), parent);
    });
}
