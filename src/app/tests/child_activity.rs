//! A shown child agent's live work: its running call counts its duration,
//! and the working line says what it does while no row changes.

use super::*;
use crate::transcript::{Row, ToolStatus};

fn agent(revision: u64, lifecycle: &str, activity: Value) -> Value {
    json!({"id": "helper", "displayName": "helper", "agentType": "implement",
        "lifecycle": lifecycle, "revision": revision, "currentActivity": activity})
}

/// Answer the child's pending `get_agent_messages` with `messages`.
fn reply_history(chat: &mut ChatView, messages: Value, cx: &mut gpui_kit::Context<ChatView>) {
    let frames = chat.hosts.take_outbox(0);
    let request = frames
        .iter()
        .find(|f| f["command"]["type"] == "get_agent_messages")
        .expect("the child's history was requested");
    chat.apply_rpc(
        json!({"type": "response", "command": "get_agent_messages",
            "id": request["command"]["id"], "success": true,
            "data": {"messages": messages}}),
        cx,
    );
}

fn tool(chat: &ChatView, id: &str) -> crate::transcript::ToolRow {
    chat.shown()
        .rows()
        .iter()
        .find_map(|row| match row {
            Row::Tool(tool) if tool.id == id => Some((**tool).clone()),
            _ => None,
        })
        .expect("tool row")
}

/// The report: a sub-agent's transcript showed its last call as a grey
/// row without a duration, and nothing while the model thought between
/// calls, so a busy child looked stuck.
#[gpui_kit::test]
fn a_busy_child_shows_its_running_call_and_its_thinking(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let call = |id: &str| json!({"type": "toolCall", "id": id, "name": "pyrun_eval", "arguments": {"code": "work()"}});
    let started = "2026-12-07T18:00:00.000Z";
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents.load(&[agent(
            1,
            "running",
            json!({"phase": "tool", "startedAt": started, "toolCallId": "call-2", "toolName": "pyrun_eval"}),
        )]);
        chat.select_agent(Some("helper".into()), cx);
        reply_history(
            chat,
            json!([
                {"role": "assistant", "content": [call("call-1")]},
                {"role": "toolResult", "toolCallId": "call-1", "toolName": "pyrun_eval", "content": []},
                {"role": "assistant", "content": [call("call-2")]}
            ]),
            cx,
        );
        assert_eq!(tool(chat, "call-1").status, ToolStatus::Done);
        let running = tool(chat, "call-2");
        assert_eq!(running.status, ToolStatus::Running);
        assert_eq!(running.started_at, Some(1_796_666_400_000));
        let (label, secs) = chat.working_status().expect("the child is working");
        assert_eq!(label, "Running pyrun_eval...");
        assert!(secs > 0, "counted from the reported start");
    });
    draw(cx, window);
    let drawn = |cx: &mut TestAppContext| {
        gpui_kit::VisualTestContext::from_window(window, cx)
            .debug_bounds("working-line")
            .is_some()
    };
    assert!(drawn(cx), "the child view draws its working line");

    // The call ended; the model thinks about its result.
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(json!({"type": "agent_updated", "agent": agent(
                2,
                "running",
                json!({"phase": "thinking", "startedAt": "2026-12-07T18:00:09.000Z"}),
            )}), cx);
        chat.apply_agent_updates(cx);
        reply_history(
            chat,
            json!([
                {"role": "assistant", "content": [call("call-1")]},
                {"role": "toolResult", "toolCallId": "call-1", "toolName": "pyrun_eval", "content": []},
                {"role": "assistant", "content": [call("call-2")]},
                {"role": "toolResult", "toolCallId": "call-2", "toolName": "pyrun_eval", "content": []}
            ]),
            cx,
        );
        assert_eq!(tool(chat, "call-2").status, ToolStatus::Done);
        let (label, _) = chat.working_status().expect("the child is thinking");
        assert_eq!(label, "Thinking...");
    });
    draw(cx, window);
    assert!(drawn(cx), "and keeps it while the child thinks");

    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "agent_updated", "agent": agent(3, "completed", Value::Null)}),
            cx,
        );
        chat.apply_agent_updates(cx);
        assert_eq!(
            chat.working_status(),
            None,
            "a finished child is not working"
        );
        cx.notify();
    });
    draw(cx, window);
    assert!(!drawn(cx));
}

/// The working line belongs to the shown transcript: a busy main session
/// does not put its "Thinking..." under an idle child.
#[gpui_kit::test]
fn an_idle_child_has_no_working_line_while_the_main_session_runs(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.apply_rpc(json!({"type": "agent_start"}), cx);
        assert!(chat.working_status().is_some());
        chat.session
            .footer
            .record_reply(&json!({"type":"model_request_start"}), 1000);
        chat.session.footer.record_reply(
            &json!({"type":"message_end", "message":{"role":"assistant", "usage":{"output":85}}}),
            2000,
        );
        chat.agents.load(&[agent(1, "running", Value::Null)]);
        chat.select_agent(Some("helper".into()), cx);
        assert_eq!(chat.working_status(), None);
        assert!(chat.render_working(cx).is_none());
    });
}
