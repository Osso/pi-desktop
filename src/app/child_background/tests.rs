use gpui_kit::{AnyWindowHandle, Context, Entity, MouseButton, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use crate::app::{
    ChatView,
    tests::{click_before_repaint, draw, open_chat},
};
use crate::transcript::{Row, ToolStatus};

fn tool_message(ids: &[&str]) -> Value {
    let calls: Vec<Value> = ids
        .iter()
        .map(|id| json!({"type":"toolCall", "id":id, "name":"bash", "arguments":{"command":"sleep 30"}}))
        .collect();
    json!({"role":"assistant", "content":calls})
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

/// The shown child's transcript: `calls`, the first `finished` of them done,
/// and the IDs the runtime reports as detachable (`None`: an older runtime).
struct ChildHistory<'a> {
    agent: &'a str,
    calls: &'a [&'a str],
    finished: usize,
    advertised: Option<&'a [&'a str]>,
}

impl ChildHistory<'_> {
    fn data(&self) -> Value {
        let results = self.calls[..self.finished].iter().map(|call| {
            json!({"role":"toolResult", "toolCallId":call, "toolName":"bash",
                "content":[{"type":"text", "text":"done"}], "isError":false})
        });
        let messages: Vec<Value> = std::iter::once(tool_message(self.calls))
            .chain(results)
            .collect();
        let mut data = json!({"messages":messages});
        if let Some(advertised) = self.advertised {
            data["detachableToolCallIds"] = json!(advertised);
        }
        data
    }

    /// Answer the outstanding transcript read of this child.
    fn load(&self, chat: &mut ChatView, cx: &mut Context<ChatView>) {
        let frames = chat.hosts.take_outbox(0);
        let request = frames
            .iter()
            .find(|frame| frame["command"]["type"] == "get_agent_messages")
            .expect("child transcript request");
        assert_eq!(request["command"]["agentId"], self.agent);
        let response = json!({"type":"response", "command":"get_agent_messages",
            "id":request["command"]["id"], "success":true, "data":self.data()});
        rpc_reply(chat, request, response, cx);
        let shown_calls = chat
            .shown()
            .rows()
            .iter()
            .filter(|row| matches!(row, Row::Tool(_)))
            .count();
        assert_eq!(shown_calls, self.calls.len());
    }
}

fn load_tool(chat: &mut ChatView, agent: &str, call: &str, cx: &mut Context<ChatView>) {
    let calls = [call];
    let history = ChildHistory {
        agent,
        calls: &calls,
        finished: 0,
        advertised: Some(&calls),
    };
    history.load(chat, cx);
}

/// The parent runs its own tool while child cedar's history loads.
fn running_child_with(
    cx: &mut TestAppContext,
    history: &ChildHistory,
) -> (AnyWindowHandle, Entity<ChatView>) {
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        chat.apply_rpc(json!({"type":"message_end", "message":tool_message(&["parent-call"])}), cx);
        chat.apply_rpc(json!({"type":"tool_execution_start", "toolCallId":"parent-call", "toolName":"bash",
            "args":{"command":"sleep 30"}}), cx);
        assert!(chat.session.main.is_running());
        assert!(matches!(chat.session.main.rows(), [Row::Tool(tool)] if tool.id == "parent-call" && tool.status == ToolStatus::Running));
        chat.apply_rpc(agents(1), cx);
        chat.select_agent(Some("cedar".into()), cx);
        history.load(chat, cx);
    });
    draw(cx, window);
    (window, chat)
}

fn running_child(cx: &mut TestAppContext, advertise: bool) -> (AnyWindowHandle, Entity<ChatView>) {
    let calls = ["cedar-call"];
    let advertised = advertise.then_some(&calls[..]);
    running_child_with(
        cx,
        &ChildHistory {
            agent: "cedar",
            calls: &calls,
            finished: 0,
            advertised,
        },
    )
}

/// GPUI looks up debug selectors by `&'static str`; these are the calls the tests use.
fn button(call: &str) -> &'static str {
    match call {
        "cedar-call" => "background-child-tool:cedar-call",
        "maple-call" => "background-child-tool:maple-call",
        "build-call" => "background-child-tool:build-call",
        "test-call" => "background-child-tool:test-call",
        "replacement-call" => "background-child-tool:replacement-call",
        "other-call" => "background-child-tool:other-call",
        _ => panic!("no selector for {call}"),
    }
}

fn click_background(cx: &mut TestAppContext, window: AnyWindowHandle, call: &str) {
    let mut visual = VisualTestContext::from_window(window, cx);
    let bounds = visual
        .debug_bounds(button(call))
        .expect("advertised child tool has a background button");
    visual.simulate_click(bounds.center(), Default::default());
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
        let parent = chat.read_with(cx, |chat, _| chat.session.main.rows().to_vec());
        if keyboard {
            cx.simulate_keystrokes(window, "ctrl-b");
        } else {
            click_background(cx, window, "cedar-call");
        }
        chat.update(cx, |chat, _| {
            take_detach(chat, "cedar", "cedar-call");
            assert!(chat.session.main.is_running());
            assert_eq!(chat.session.main.rows(), parent);
        });
    }
}

/// Parallel tool calls: each row detaches itself; Ctrl+B takes the newest, as the TUI.
#[gpui_kit::test]
fn each_reported_parallel_call_has_its_own_background_action(cx: &mut TestAppContext) {
    let calls = ["build-call", "test-call"];
    for (action, expected) in [
        ("build", "build-call"),
        ("test", "test-call"),
        ("ctrl-b", "test-call"),
    ] {
        let history = ChildHistory {
            agent: "cedar",
            calls: &calls,
            finished: 0,
            advertised: Some(&calls),
        };
        let (window, chat) = running_child_with(cx, &history);
        match action {
            "ctrl-b" => cx.simulate_keystrokes(window, "ctrl-b"),
            _ => click_background(cx, window, expected),
        }
        chat.update(cx, |chat, _| {
            take_detach(chat, "cedar", expected);
        });
    }
}

#[gpui_kit::test]
fn a_held_background_click_cannot_detach_a_replacement_call(cx: &mut TestAppContext) {
    for repaint in [false, true] {
        let (window, chat) = running_child(cx, true);
        let at = VisualTestContext::from_window(window, cx)
            .debug_bounds(button("cedar-call"))
            .expect("first call's background button")
            .center();
        let replace = |chat: &mut ChatView, cx: &mut Context<ChatView>| {
            chat.apply_rpc(agents(2), cx);
            load_tool(chat, "cedar", "replacement-call", cx);
        };
        if repaint {
            let mut visual = VisualTestContext::from_window(window, cx);
            visual.simulate_mouse_down(at, MouseButton::Left, Default::default());
            chat.update(&mut visual, replace);
            draw(&mut visual, window);
            let next = visual
                .debug_bounds(button("replacement-call"))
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
        click_background(cx, window, "replacement-call");
        chat.update(cx, |chat, _| {
            take_detach(chat, "cedar", "replacement-call");
        });
    }
}

/// The runtime answers success without data, or an error with no fallback.
fn detach_response(request: &Value, success: bool) -> Value {
    let id = &request["command"]["id"];
    match success {
        true => json!({"type":"response", "command":"detach_agent_tool", "id":id, "success":true}),
        false => json!({"type":"response", "command":"detach_agent_tool", "id":id,
            "success":false, "error":"No active detachable call with that toolCallId"}),
    }
}

/// Leave cedar for the parent, or for its sibling maple with its own running call.
fn leave_cedar(chat: &mut ChatView, sibling: bool, cx: &mut Context<ChatView>) {
    if sibling {
        chat.select_agent(Some("maple".into()), cx);
        load_tool(chat, "maple", "maple-call", cx);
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
    click_background(cx, window, "maple-call");
    chat.update(cx, |chat, cx| {
        let request = take_detach(chat, "maple", "maple-call");
        rpc_reply(chat, &request, detach_response(&request, true), cx);
        let last = chat.shown().rows().last();
        assert!(matches!(last, Some(Row::Notice { text, error: false }) if text == "Detached child tool to background job"));
    });
}

#[gpui_kit::test]
fn late_child_detach_replies_do_not_change_parent_or_sibling_transcripts(cx: &mut TestAppContext) {
    for (sibling, success) in [(false, false), (false, true), (true, false), (true, true)] {
        let (window, chat) = running_child(cx, true);
        click_background(cx, window, "cedar-call");
        chat.update(cx, |chat, cx| {
            let request = take_detach(chat, "cedar", "cedar-call");
            let parent = chat.session.main.rows().to_vec();
            leave_cedar(chat, sibling, cx);
            let shown = chat.shown().rows().to_vec();
            rpc_reply(chat, &request, detach_response(&request, success), cx);
            assert_eq!(
                chat.shown().rows(),
                shown,
                "late reply reached the shown transcript"
            );
            assert_eq!(
                chat.session.main.rows(),
                parent,
                "late reply reached the parent transcript"
            );
            assert!(chat.session.main.is_running());
        });
        if sibling {
            detach_maple_and_see_its_notice(cx, window, &chat);
        }
    }
}

/// A refusal is shown in the child transcript and the call is no longer offered.
#[gpui_kit::test]
fn a_refused_child_detach_reports_the_runtime_error(cx: &mut TestAppContext) {
    let (window, chat) = running_child(cx, true);
    click_background(cx, window, "cedar-call");
    chat.update(cx, |chat, cx| {
        let request = take_detach(chat, "cedar", "cedar-call");
        rpc_reply(chat, &request, detach_response(&request, false), cx);
        let last = chat.shown().rows().last();
        let expected = "Could not move child tool to background: No active detachable call with that toolCallId";
        assert!(matches!(last, Some(Row::Notice { text, error: true }) if text == expected));
    });
    draw(cx, window);
    assert!(
        VisualTestContext::from_window(window, cx)
            .debug_bounds(button("cedar-call"))
            .is_none()
    );
}

/// A reported ID must name an unfinished row of the shown child transcript.
#[gpui_kit::test]
fn a_mismatched_or_finished_call_cannot_be_backgrounded(cx: &mut TestAppContext) {
    for (advertised, finished) in [("other-call", 0), ("cedar-call", 1)] {
        let calls = ["cedar-call"];
        let reported = [advertised];
        let history = ChildHistory {
            agent: "cedar",
            calls: &calls,
            finished,
            advertised: Some(&reported),
        };
        let (window, chat) = running_child_with(cx, &history);
        for call in [advertised, "cedar-call"] {
            assert!(
                VisualTestContext::from_window(window, cx)
                    .debug_bounds(button(call))
                    .is_none()
            );
        }
        cx.simulate_keystrokes(window, "ctrl-b");
        chat.update(cx, |chat, _| {
            let sent = chat.hosts.take_outbox(0);
            assert!(
                sent.is_empty(),
                "{advertised} finished={finished} sent {sent:?}"
            );
            assert!(chat.session.main.is_running());
        });
    }
}

#[gpui_kit::test]
fn a_runtime_without_detachable_tool_metadata_sends_no_detach(cx: &mut TestAppContext) {
    let (window, chat) = running_child(cx, false);
    let parent = chat.read_with(cx, |chat, _| chat.session.main.rows().to_vec());
    assert!(
        VisualTestContext::from_window(window, cx)
            .debug_bounds(button("cedar-call"))
            .is_none()
    );
    cx.simulate_keystrokes(window, "ctrl-b");
    chat.update(cx, |chat, _| {
        let sent = chat.hosts.take_outbox(0);
        assert!(
            sent.is_empty(),
            "runtime did not advertise a detachable call: {sent:?}"
        );
        assert!(chat.session.main.is_running());
        assert_eq!(chat.session.main.rows(), parent);
    });
}

/// The link ends before the reply to a detach: the child's tools could not go
/// to the background any more.
#[gpui_kit::test]
fn a_detach_whose_reply_was_lost_does_not_block_the_next_one(cx: &mut TestAppContext) {
    let (window, chat) = running_child(cx, true);
    click_background(cx, window, "cedar-call");
    chat.update(cx, |chat, cx| {
        take_detach(chat, "cedar", "cedar-call");
        assert!(chat.child_tool_target().is_none());
        chat.links.push(crate::app::hosts::Link::default());
        chat.connection_lost(0, "link lost".into(), cx);
        assert!(chat.child_tool_target().is_some());
    });
}
