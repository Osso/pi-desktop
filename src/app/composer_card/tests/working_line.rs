use super::attach_test_session;

#[gpui_kit::test]
fn compaction_is_visible_without_a_turn_and_restored_on_attach(cx: &mut gpui_kit::TestAppContext) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let label = Some("Compacting context…".to_owned());
        chat.apply_rpc(json!({"type":"compaction_start","reason":"threshold"}), cx);
        assert_eq!(chat.working_text(None), label);
        chat.reset_session_view(cx);
        assert_eq!(chat.working_text(None), None);
        chat.apply_rpc(json!({"type":"response","command":"get_state","success":true,"data":{"isCompacting":true,"isStreaming":false}}),cx);
        assert_eq!(chat.working_text(None), label);
        chat.apply_rpc(json!({"type":"compaction_end","aborted":true}), cx);
        assert_eq!(chat.working_text(None), None);
        chat.apply_rpc(json!({"type":"compaction_start","reason":"threshold","appliesBackgroundResult":true}), cx);
        assert_eq!(chat.working_text(None), None);
        let status = |text| json!({"type":"extension_ui_request","method":"setStatus","statusKey":"background-compaction","statusText":text});
        chat.apply_rpc(status("compacting"), cx);
        assert_eq!(chat.working_text(None), label);
        chat.apply_rpc(status(""), cx);
        assert_eq!(chat.working_text(None), None);
    });
}

#[gpui_kit::test]
fn turn_state_events_drive_the_working_line(cx: &mut gpui_kit::TestAppContext) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        let state = |streaming| json!({"type":"response", "command":"get_state", "success":true, "data":{"isStreaming":streaming}});
        chat.apply_rpc(state(true), cx);
        let start = chat.session.run_started.expect("mid-turn attach starts the timer");
        assert!(chat.session.main.is_running());
        assert_eq!(chat.working_status().unwrap().0, "Thinking...");
        chat.apply_rpc(json!({"type":"working_status", "message":"Waiting for Supervisor review..."}), cx);
        assert_eq!(chat.working_status().unwrap().0, "Waiting for Supervisor review...");
        chat.apply_rpc(json!({"type":"working_status"}), cx);
        assert_eq!(chat.working_status().unwrap().0, "Thinking...");
        chat.apply_rpc(state(true), cx);
        assert_eq!(chat.session.run_started, Some(start));
        chat.apply_rpc(json!({"type":"response", "command":"get_state", "success":false, "error":"unavailable"}), cx);
        assert!(chat.session.main.is_running());
        assert_eq!(chat.session.run_started, Some(start));
        chat.apply_rpc(state(false), cx);
        assert!(!chat.session.main.is_running());
        assert_eq!(chat.session.run_started, None);
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        assert!(chat.session.run_started.is_some());
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        assert_eq!(chat.session.run_started, None);
    });
}

#[gpui_kit::test]
fn switching_back_to_a_running_tool_keeps_the_whole_turn_time(cx: &mut gpui_kit::TestAppContext) {
    use crate::server::{SessionSummary, SessionTurn};
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let now = crate::app::sidebar::unix_now_ms();
        let streaming = json!({"type":"response", "command":"get_state", "success":true, "data":{"isStreaming":true}});
        chat.hosts.list[0].sessions[0].turn = Some(SessionTurn { busy: true, since_ms: now as i64 - 83_000 });
        let other = json!({"sessionId":"s2", "status":"running", "owner":"server", "runtimeInstanceId":"r2",
            "turn":{"busy":true, "since":now - 5_000}});
        chat.hosts.list[0].sessions.push(SessionSummary::from_value(&other).unwrap());
        chat.apply_rpc(streaming.clone(), cx);
        attach_test_session(chat, "s2", "r2", cx);
        chat.apply_rpc(streaming.clone(), cx);
        let other_secs = chat.working_status().unwrap().1;
        attach_test_session(chat, "s1", "r1", cx);
        let history = json!({"messages":[{"role":"assistant", "content":[
            {"type":"toolCall", "id":"eval", "name":"pyrun_eval", "arguments":{}}]}],
            "toolCallStarts":{"eval":now - 26_000}});
        let splices = chat.session.main.load_attach_history(&history);
        chat.show_loaded_history(splices, cx);
        chat.apply_rpc(streaming, cx);
        assert_eq!(chat.working_status(), Some(("Running pyrun_eval... · Turn:".into(), 83)));
        assert_eq!(other_secs, 5);
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        assert_eq!(chat.worked_status().as_deref(), Some("Worked for 1m 23s"));
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        assert_eq!(chat.working_status().unwrap().1, 0);
    });
}

#[gpui_kit::test]
fn thinking_counts_from_the_latest_tool_finish_even_after_reattach(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::server::SessionTurn;
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let now = crate::app::sidebar::unix_now_ms();
        chat.hosts.list[0].sessions[0].turn = Some(SessionTurn { busy: true, since_ms: now as i64 - 826_000 });
        let streaming = json!({"type":"response", "command":"get_state", "success":true, "data":{"isStreaming":true}});
        chat.apply_rpc(streaming.clone(), cx);
        assert_eq!(chat.working_status(), Some(("Thinking...".into(), 826)));
        let calls = json!({"role":"assistant", "content":[
            {"type":"toolCall", "id":"a", "name":"read", "arguments":{}},
            {"type":"toolCall", "id":"b", "name":"read", "arguments":{}}]});
        chat.apply_rpc(json!({"type":"message_end", "message":calls}), cx);
        for (id, age) in [("b", 24_000), ("a", 8_000)] {
            chat.apply_rpc(json!({"type":"tool_execution_end", "toolCallId":id, "finishedAt":now-age, "result":{"content":[]}}), cx);
            assert_eq!(chat.working_status(), Some(("Thinking...".into(), age / 1000)));
        }
        chat.reset_session_view(cx);
        let history = json!({"messages":[calls,
            {"role":"toolResult", "toolCallId":"a", "timestamp":now-8_000, "content":[]},
            {"role":"toolResult", "toolCallId":"b", "timestamp":now-24_000, "content":[]}]});
        let splices = chat.session.main.load_attach_history(&history);
        chat.show_loaded_history(splices, cx);
        chat.apply_rpc(streaming, cx);
        assert_eq!(chat.working_status(), Some(("Thinking...".into(), 8)));
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        assert_eq!(chat.worked_status().as_deref(), Some("Worked for 13m 46s"));
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        assert_eq!(chat.working_status(), Some(("Thinking...".into(), 0)));
    });
}

#[gpui_kit::test]
fn reply_speed_appears_beside_the_live_and_settled_timers(cx: &mut gpui_kit::TestAppContext) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        let text =
            |chat: &super::super::ChatView| chat.working_text(chat.working_status().as_ref());
        assert_eq!(text(chat).as_deref(), Some("Thinking... 0s"));
        chat.record_reply_speed(&json!({"type":"model_request_start"}), 1_000);
        let reply =
            json!({"type":"message_end", "message":{"role":"assistant", "usage":{"output":170}}});
        chat.record_reply_speed(&reply, 3_000);
        assert_eq!(text(chat).as_deref(), Some("Thinking... 0s · 85 tok/s"));
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        assert_eq!(text(chat).as_deref(), Some("Worked for 0s · 85 tok/s"));
    });
}

#[gpui_kit::test]
fn measured_speed_follows_its_session_across_switches_and_restarts(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::reply_speeds::ReplySpeeds;
    use crate::server::SessionSummary;
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reply-speeds");
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.reply_speeds = ReplySpeeds::load(path.clone());
        let other = json!({"sessionId":"s2", "status":"running", "owner":"server", "runtimeInstanceId":"r2"});
        chat.hosts.list[0]
            .sessions
            .push(SessionSummary::from_value(&other).unwrap());
        let start = json!({"type":"model_request_start"});
        let end =
            json!({"type":"message_end", "message":{"role":"assistant", "usage":{"output":170}}});
        chat.record_reply_speed(&start, 1_000);
        chat.record_reply_speed(&end, 3_000);
        chat.record_reply_speed(&start, 4_000);
        attach_test_session(chat, "s2", "r2", cx);
        chat.record_reply_speed(&end, 5_000);
        assert_eq!(chat.working_text(None), None);
        chat.record_reply_speed(&start, 6_000);
        chat.record_reply_speed(&end, 7_000);
        attach_test_session(chat, "s1", "r1", cx);
        assert_eq!(
            chat.working_text(None).as_deref(),
            Some("Last reply: 85 tok/s")
        );
    });
    let (_, reopened) = crate::app::tests::open_chat(cx);
    reopened.update(cx, |chat, cx| {
        chat.reply_speeds = ReplySpeeds::load(path);
        chat.reset_session_view(cx);
        assert_eq!(
            chat.working_text(None).as_deref(),
            Some("Last reply: 85 tok/s")
        );
        chat.hosts.list[0].host_id = "other".into();
        chat.reset_session_view(cx);
        assert_eq!(chat.working_text(None), None);
        chat.hosts.list[0].host_id = "agent-server".into();
        chat.hosts.accounts[0].hub = "other@agent-server".into();
        chat.reset_session_view(cx);
        assert_eq!(chat.working_text(None), None);
    });
}

#[gpui_kit::test]
fn the_working_line_keeps_the_turn_time_once_the_turn_settles(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::VisualTestContext;
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        let started = std::time::Instant::now() - std::time::Duration::from_secs(83);
        chat.session.run_started = Some(started);
        assert_eq!(chat.working_status().unwrap().1, 83);
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        assert_eq!(chat.working_status(), None);
        assert_eq!(chat.worked_status().as_deref(), Some("Worked for 1m 23s"));
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("working-line").is_some());
    chat.update(&mut visual, |chat, cx| {
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        assert_eq!(chat.worked_status(), None);
        assert_eq!(chat.working_status().unwrap().0, "Thinking...");
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        assert_eq!(chat.worked_status().as_deref(), Some("Worked for 0s"));
        chat.reset_session_view(cx);
        assert_eq!(chat.worked_status(), None);
    });
}
