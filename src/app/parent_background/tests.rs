use gpui_kit::{AnyWindowHandle, Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use crate::app::{
    ChatView,
    tests::{click_before_repaint, draw, open_chat, reply_to_detach},
};
use crate::transcript::Row;

/// The open session starts a turn and runs the calls `(id, tool)`.
fn running(cx: &mut TestAppContext, calls: &[(&str, &str)]) -> (AnyWindowHandle, Entity<ChatView>) {
    let calls: Vec<_> = calls
        .iter()
        .map(|&(id, tool)| (id, tool, json!({})))
        .collect();
    running_with_args(cx, &calls)
}

/// [`running`] with each call's arguments.
fn running_with_args(
    cx: &mut TestAppContext,
    calls: &[(&str, &str, Value)],
) -> (AnyWindowHandle, Entity<ChatView>) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        let blocks: Vec<Value> = calls
            .iter()
            .map(|(id, tool, args)| json!({"type":"toolCall", "id":id, "name":tool, "arguments":args}))
            .collect();
        chat.apply_rpc(
            json!({"type":"message_end", "message":{"role":"assistant", "content":blocks}}),
            cx,
        );
        for (id, tool, args) in calls {
            chat.apply_rpc(
                json!({"type":"tool_execution_start", "toolCallId":id, "toolName":tool, "args":args}),
                cx,
            );
        }
        cx.notify();
    });
    draw(cx, window);
    (window, chat)
}

fn button(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    call: &str,
) -> Option<gpui_kit::Point<gpui_kit::Pixels>> {
    let selector = format!("background-tool:{call}").leak() as &'static str;
    VisualTestContext::from_window(window, cx)
        .debug_bounds(selector)
        .map(|bounds| bounds.center())
}

fn detach_requests(chat: &mut ChatView) -> Vec<Value> {
    chat.hosts
        .take_outbox(0)
        .into_iter()
        .filter(|frame| frame["command"]["type"] == "detach_running_tool")
        .collect()
}

fn notices(chat: &ChatView) -> Vec<String> {
    chat.session
        .main
        .rows()
        .iter()
        .filter_map(|row| match row {
            Row::Notice { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[gpui_kit::test]
fn background_on_the_running_pyrun_card_detaches_it(cx: &mut TestAppContext) {
    let (window, chat) = running(cx, &[("look", "read"), ("eval", "pyrun_eval")]);
    assert!(
        button(cx, window, "look").is_none(),
        "read cannot run in the background"
    );
    let at = button(cx, window, "eval").expect("Background on the Pyrun card");
    VisualTestContext::from_window(window, cx).simulate_click(at, Default::default());
    chat.update(cx, |chat, cx| {
        let requests = detach_requests(chat);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["sessionId"], "s1");
        reply_to_detach(chat, &requests[0], true, cx);
        assert_eq!(notices(chat), ["Detached tool to background job"]);
    });
}

#[gpui_kit::test]
fn two_running_detachable_calls_get_no_button_until_one_ends(cx: &mut TestAppContext) {
    let (window, chat) = running(cx, &[("one", "bash"), ("two", "pyrun_eval")]);
    assert!(button(cx, window, "one").is_none());
    assert!(button(cx, window, "two").is_none());
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"tool_execution_end", "toolCallId":"one", "toolName":"bash",
                "result":{"content":[{"type":"text", "text":"done"}]}, "isError":false}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    assert!(button(cx, window, "one").is_none());
    assert!(
        button(cx, window, "two").is_some(),
        "the one call left gets the button"
    );
}

/// 2026-12-08: a session on aso ran pyrun_eval with host="agent-server"; its card
/// offered Background, and the click said no tool could move.
#[gpui_kit::test]
fn a_call_on_another_host_gets_no_button_and_does_not_hide_a_local_one(cx: &mut TestAppContext) {
    let (window, chat) = running_with_args(
        cx,
        &[
            (
                "remote",
                "pyrun_eval",
                json!({"code":"wait()", "host":"aso"}),
            ),
            ("local", "bash", json!({"command":"sleep 60"})),
        ],
    );
    assert!(
        button(cx, window, "remote").is_none(),
        "the runtime cannot detach a call that runs on aso"
    );
    let at = button(cx, window, "local").expect("the one local call keeps Background");
    VisualTestContext::from_window(window, cx).simulate_click(at, Default::default());
    chat.update(cx, |chat, _| assert_eq!(detach_requests(chat).len(), 1));
}

#[gpui_kit::test]
fn a_call_that_names_the_session_host_keeps_its_button(cx: &mut TestAppContext) {
    let (window, _chat) = running_with_args(
        cx,
        &[(
            "eval",
            "pyrun_eval",
            json!({"code":"wait()", "host":"agent-server"}),
        )],
    );
    assert!(
        button(cx, window, "eval").is_some(),
        "agent-server is the session's own host"
    );
}

#[gpui_kit::test]
fn a_held_click_on_a_call_that_finished_sends_nothing(cx: &mut TestAppContext) {
    let (window, chat) = running(cx, &[("eval", "pyrun_eval")]);
    let at = button(cx, window, "eval").expect("Background");
    click_before_repaint(cx, window, &chat, at, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"tool_execution_end", "toolCallId":"eval", "toolName":"pyrun_eval",
                "result":{"content":[{"type":"text", "text":"done"}]}, "isError":false}),
            cx,
        );
    });
    chat.update(cx, |chat, _| assert!(detach_requests(chat).is_empty()));
}

#[gpui_kit::test]
fn a_detach_that_moved_nothing_says_so(cx: &mut TestAppContext) {
    let (window, chat) = running(cx, &[("cmd", "bash")]);
    let at = button(cx, window, "cmd").expect("Background");
    VisualTestContext::from_window(window, cx).simulate_click(at, Default::default());
    chat.update(cx, |chat, cx| {
        let requests = detach_requests(chat);
        reply_to_detach(chat, &requests[0], false, cx);
        assert_eq!(
            notices(chat),
            ["No running tool could move to the background"]
        );
    });
}

fn build_read_result(id: &str) -> Value {
    json!({"type":"tool_execution_end", "toolCallId":id, "toolName":"read",
        "result":{"content":[{"type":"text", "text":"ok"}]}, "isError":false})
}

#[gpui_kit::test]
fn a_running_call_above_a_collapsed_groups_last_entries_keeps_its_button(cx: &mut TestAppContext) {
    let later: Vec<String> = (0..6).map(|i| format!("read-{i}")).collect();
    let mut calls = vec![("cmd", "bash")];
    calls.extend(later.iter().map(|id| (id.as_str(), "read")));
    let (window, chat) = running(cx, &calls);
    chat.update(cx, |chat, cx| {
        for id in &later {
            chat.apply_rpc(build_read_result(id), cx);
        }
        cx.notify();
    });
    draw(cx, window);
    assert!(
        button(cx, window, "cmd").is_some(),
        "the running call is not collapsed away"
    );
    let mut visual = VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("work-group:SHOW 1 MORE").is_none());
    chat.update(&mut visual, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"tool_execution_end", "toolCallId":"cmd", "toolName":"bash",
            "result":{"content":[]}, "isError":false}),
            cx,
        );
        cx.notify();
    });
    draw(&mut visual, window);
    let more = visual.debug_bounds("work-group:SHOW 1 MORE").unwrap();
    visual.simulate_click(more.center(), Default::default());
    draw(&mut visual, window);
    assert!(visual.debug_bounds("work-group:SHOW LESS").is_some());
}

fn build_running_call_history(started: u64) -> Value {
    json!({
        "messages": [
            {"role":"user", "timestamp":started - 1000, "content":"wait for the build"},
            {"role":"assistant", "timestamp":started, "content":[
                {"type":"toolCall", "id":"eval", "name":"pyrun_eval", "arguments":{"code":"wait()"}}]}
        ],
        "toolCallStarts": {"eval": started}
    })
}

/// 2026-12-06: reopening a session whose pyrun call was still executing showed
/// the card without a duration or Background, until the call's result arrived.
#[gpui_kit::test]
fn a_reopened_session_resumes_its_running_call_with_duration_and_background(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    let started = crate::app::sidebar::unix_now_ms() - 65_000;
    chat.update(cx, |chat, cx| {
        let splices = chat.session.main.load_attach_history(&build_running_call_history(started));
        chat.show_loaded_history(splices, cx);
        chat.apply_rpc(
            json!({"type":"response", "command":"get_state", "success":true, "data":{"isStreaming":true}}),
            cx,
        );
        let tool = match &chat.session.main.rows()[1] {
            Row::Tool(tool) => tool.clone(),
            row => panic!("expected the pyrun card, got {row:?}"),
        };
        let meta = crate::worklog::meta(&tool, started + 65_000);
        assert_eq!(meta, [("1m 5s".to_owned(), crate::worklog::Tone::Muted)]);
        cx.notify();
    });
    draw(cx, window);
    assert!(
        button(cx, window, "eval").is_some(),
        "the resumed call can move to the background"
    );
}
