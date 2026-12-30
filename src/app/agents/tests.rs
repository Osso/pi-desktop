use super::{
    Agents, apply_queued_updates, clear_session_agents, close_agent_command,
    set_agent_model_command, set_agent_thinking_command, steer_agent_command, tool_result_text,
};
use crate::transcript::{Row, ToolStatus};
use serde_json::{Value, json};

fn snapshot(id: &str, revision: u64) -> serde_json::Value {
    json!({"id": id, "displayName": "helper", "agentType": "implement",
        "lifecycle": "running", "revision": revision})
}

fn background_snapshot(id: &str, revision: u64, lifecycle: &str) -> serde_json::Value {
    json!({"id": id, "displayName": "Pyrun evaluation", "agentType": "background",
        "lifecycle": lifecycle, "revision": revision})
}

fn background_reply(id: &Value, background_job: Value) -> serde_json::Value {
    json!({"type": "response", "command": "get_agent_messages", "id": id, "success": true,
        "data": {"messages": [], "backgroundJob": background_job}})
}

fn pending_read_id(chat: &mut super::ChatView) -> Value {
    chat.hosts
        .take_outbox(0)
        .into_iter()
        .find(|f| f["command"]["type"] == "get_agent_messages")
        .expect("history requested")["command"]["id"]
        .clone()
}

fn background_tool(chat: &super::ChatView) -> crate::transcript::ToolRow {
    chat.shown()
        .rows()
        .iter()
        .find_map(|row| match row {
            Row::Tool(tool) if tool.id == "background-job" => Some((**tool).clone()),
            _ => None,
        })
        .expect("background job card")
}

fn read_count(chat: &mut super::ChatView) -> usize {
    chat.hosts
        .take_outbox(0)
        .iter()
        .filter(|f| f["command"]["type"] == "get_agent_messages")
        .count()
}

#[test]
fn queued_updates_of_the_left_session_do_not_reach_the_next_one() {
    // Session A's sub-agent reports activity; the update waits for the 3 s flush.
    let mut agents = Agents::default();
    let mut queued = vec![snapshot("agent_a", 1)];
    // The user opens session B before the flush.
    clear_session_agents(&mut agents, &mut queued);
    agents.load(&[snapshot("agent_b", 1)]);
    assert!(!apply_queued_updates(&mut agents, &mut queued, None));
    let ids: Vec<&str> = agents.list().iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["agent_b"]);
}

#[test]
fn queued_updates_apply_and_report_a_change_of_the_shown_agent() {
    let mut agents = Agents::default();
    agents.load(&[snapshot("agent_1", 1), snapshot("agent_2", 1)]);
    let mut queued = vec![snapshot("agent_2", 2)];
    assert!(!apply_queued_updates(
        &mut agents,
        &mut queued,
        Some("agent_1")
    ));
    assert!(queued.is_empty());
    queued.push(snapshot("agent_1", 0));
    assert!(!apply_queued_updates(
        &mut agents,
        &mut queued,
        Some("agent_1")
    ));
    queued.push(snapshot("agent_1", 2));
    assert!(apply_queued_updates(
        &mut agents,
        &mut queued,
        Some("agent_1")
    ));
}

#[gpui_kit::test]
fn agent_shortcuts_show_the_requested_transcript_from_session_search(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.agents.load(&[snapshot("helper", 1)]);
    });
    draw(cx, window);
    for (key, target) in [("alt-1", Some("helper")), ("alt-0", None), ("alt-0", None)] {
        cx.simulate_keystrokes(window, "ctrl-l");
        draw(cx, window);
        chat.read_with(cx, |chat, _| assert!(chat.sessions_view().is_some()));
        cx.simulate_keystrokes(window, key);
        draw(cx, window);
        chat.update(cx, |chat, _| {
            assert!(
                matches!(chat.view, crate::app::View::Transcript),
                "{key} left search open"
            );
            assert_eq!(
                chat.session.child.as_ref().map(|child| child.id.as_str()),
                target
            );
            let frames = chat.hosts.take_outbox(0);
            let reads: Vec<_> = frames
                .iter()
                .filter(|f| f["command"]["type"] == "get_agent_messages")
                .map(|f| f["command"]["agentId"].as_str().unwrap())
                .collect();
            assert_eq!(reads, target.into_iter().collect::<Vec<_>>());
        });
    }
}

#[gpui_kit::test]
fn selecting_main_cancels_a_child_open_waiting_for_the_agent_list(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.refresh_session_metadata(cx);
        chat.open_session_agent(0, "s1", "helper".into(), cx);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "alt-0");
    chat.update(cx, |chat, cx| {
        let frames = chat.hosts.take_outbox(0);
        let request = frames.iter().find(|f| f["command"]["type"] == "get_agents").unwrap();
        chat.apply_rpc(json!({"id":request["command"]["id"], "type":"response", "command":"get_agents", "success":true, "data":{"agents":[snapshot("helper", 1)]}}), cx);
        assert!(chat.agents.get("helper").is_some(), "the sidebar still refreshes");
        assert!(chat.session.child.is_none(), "a late reply reopened the child after Alt+0");
        assert!(!chat.hosts.take_outbox(0).iter().any(|f| f["command"]["type"] == "get_agent_messages"));
    });
}

#[gpui_kit::test]
fn leaving_a_session_cancels_its_agent_refresh_timer(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    let tick = |cx: &mut gpui_kit::TestAppContext| {
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(super::AGENT_REFRESH / 2);
        cx.run_until_parked();
    };
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"agent_updated", "agent":snapshot("old", 1)}),
            cx,
        )
    });
    tick(cx);
    chat.update(cx, |chat, cx| {
        chat.reset_session_view(cx);
        let mut agent = snapshot("new", 1);
        agent["model"] = json!({"modelId":"child-model", "thinkingLevel":"high"});
        agent["currentActivity"] = json!({"phase":"tool", "toolName":"read", "detail":"café.md"});
        chat.apply_rpc(json!({"type":"agent_updated", "agent":agent}), cx);
    });
    tick(cx);
    chat.read_with(cx, |chat, _| {
        assert!(
            chat.agents.list().is_empty(),
            "the old deadline published the new agent"
        )
    });
    tick(cx);
    chat.read_with(cx, |chat, _| {
        assert_eq!(
            chat.agents
                .list()
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            ["new"]
        );
        let agent = chat.agents.get("new").unwrap();
        assert_eq!(agent.thinking_level.as_deref(), Some("high"));
        assert_eq!(agent.activity, "read: café.md");
    });
}

#[gpui_kit::test]
fn reopening_a_child_ignores_the_transcript_from_its_previous_visit(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let open_child = |chat: &mut super::ChatView,
                          cx: &mut gpui_kit::Context<super::ChatView>| {
            chat.select_agent(Some("helper".into()), cx);
            chat.hosts
                .take_outbox(0)
                .into_iter()
                .find(|f| f["command"]["type"] == "get_agent_messages")
                .unwrap()["command"]["id"]
                .clone()
        };
        let first = open_child(chat, cx);
        chat.select_main(cx);
        let second = open_child(chat, cx);
        for (id, text) in [(second, "current"), (first, "outdated")] {
            chat.apply_rpc(crate::app::tests::build_child_history_reply(&id, text), cx);
        }
        assert_eq!(
            chat.shown().rows(),
            [crate::transcript::Row::Text("current".into())]
        );
    });
}

fn build_recovery_reply(id: &Value) -> Value {
    let snapshot = json!({"get_messages":{"messages":[]},"get_agents":{"agents":[]}});
    json!({"type":"response","id":id,"command":"attach_session","success":true,"data":{"mode":"control","runtimeInstanceId":"r1","firstSequence":1,"snapshot":snapshot}})
}

#[gpui_kit::test]
fn leaving_a_child_suppresses_recovery_for_its_late_rejection(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let mut reads = Vec::new();
        for id in ["cedar", "maple", "cedar"] {
            chat.select_agent(Some(id.into()), cx);
            reads.push(chat.hosts.take_outbox(0).into_iter().find(|f| f["command"]["type"] == "get_agent_messages").unwrap());
        }
        let reject = |request: &serde_json::Value| json!({"type":"response","id":request["id"],"command":"session_rpc","success":false,"error":{"code":"not_attached","message":"Not attached"}});
        for old in &reads[..2] {
            assert!(chat.hosts.receive(0, reject(old)).is_empty());
            assert!(chat.hosts.take_outbox(0).is_empty());
        }
        chat.hosts.receive(0, reject(&reads[2]));
        let recovery = chat.hosts.take_outbox(0);
        assert_eq!(recovery.len(), 1);
        assert_eq!(recovery[0]["type"], "attach_session");
        chat.select_main(cx);
        let result=build_recovery_reply(&recovery[0]["id"]);
        chat.hosts.receive(0, result);
        assert!(chat.hosts.take_outbox(0).is_empty(), "the abandoned child read was retried");
    });
}

#[gpui_kit::test]
fn malformed_refreshes_preserve_the_child_list_and_transcript(cx: &mut gpui_kit::TestAppContext) {
    use crate::transcript::Row;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let list = |agents| json!({"type":"response", "command":"get_agents", "success":true, "data":agents});
        chat.apply_rpc(list(json!({"agents":[snapshot("helper", 1)]})), cx);
        chat.apply_rpc(list(json!({})), cx);
        assert!(chat.agents.get("helper").is_some());
        assert!(matches!(chat.shown().rows().last(), Some(Row::Notice { error: true, .. })));
        chat.select_agent(Some("helper".into()), cx);
        let reply = |chat: &mut super::ChatView, data, cx: &mut gpui_kit::Context<super::ChatView>| {
            let frames = chat.hosts.take_outbox(0);
            let request = frames.iter().find(|f| f["command"]["type"] == "get_agent_messages").unwrap();
            chat.apply_rpc(json!({"type":"response", "command":"get_agent_messages", "id":request["command"]["id"], "success":true, "data":data}), cx);
        };
        reply(chat, json!({"messages":[{"role":"assistant", "content":[{"type":"text", "text":"draft report"}]}]}), cx);
        assert_eq!(chat.shown().rows(), [Row::Text("draft report".into())]);
        chat.refresh_child(cx);
        reply(chat, json!({"messages":{}}), cx);
        assert!(matches!(chat.shown().rows(), [Row::Text(text), Row::Notice { error:true, .. }] if text == "draft report"));
        chat.refresh_child(cx);
        reply(chat, json!({"messages":[]}), cx);
        assert!(chat.shown().rows().is_empty());
        chat.apply_rpc(list(json!({"agents":[]})), cx);
        assert!(chat.agents.list().is_empty());
    });
}

#[gpui_kit::test]
fn list_refresh_reloads_only_a_changed_retained_child(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let mut agent = snapshot("helper", 7);
        chat.agents.load(std::slice::from_ref(&agent));
        chat.select_agent(Some("helper".into()), cx);
        let reply = |id| {
            json!({"type":"response", "command":"get_agent_messages", "id":id,
            "success":true, "data":{"messages":[]}})
        };
        let list = |agents: Value| {
            json!({"type":"response", "command":"get_agents",
            "success":true, "data":{"agents":agents}})
        };
        let id = pending_read_id(chat);
        chat.apply_rpc(reply(id), cx);
        chat.apply_rpc(list(json!([agent])), cx);
        assert_eq!(read_count(chat), 0);
        agent["currentActivity"] = json!({"phase":"thinking"});
        chat.apply_rpc(list(json!([agent])), cx);
        let id = pending_read_id(chat);
        chat.apply_rpc(reply(id), cx);
        chat.apply_rpc(list(json!([])), cx);
        assert_eq!(read_count(chat), 0);
    });
}

#[gpui_kit::test]
fn a_replayed_agent_snapshot_does_not_reload_the_open_child(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let agent = snapshot("helper", 7);
        chat.agents.load(std::slice::from_ref(&agent));
        chat.select_agent(Some("helper".into()), cx);
        let sent = chat.hosts.take_outbox(0);
        let request = sent.iter().find(|f| f["command"]["type"] == "get_agent_messages").unwrap();
        chat.apply_rpc(json!({"type":"response", "command":"get_agent_messages", "id": request["command"]["id"], "success":true, "data":{"messages":[]}}), cx);
    });
    for (revision, expected_requests) in [(7, 0), (8, 1)] {
        chat.update(cx, |chat, cx| {
            chat.apply_rpc(
                json!({"type":"agent_updated", "agent":snapshot("helper", revision)}),
                cx,
            )
        });
        cx.run_until_parked();
        cx.background_executor.advance_clock(super::AGENT_REFRESH);
        cx.run_until_parked();
        let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(
            sent.iter()
                .filter(|f| f["command"]["type"] == "get_agent_messages"
                    && f["command"]["agentId"] == "helper")
                .count(),
            expected_requests,
            "revision {revision}"
        );
    }
}

#[test]
fn text_typed_into_a_child_agent_is_sent_as_steer_agent_with_the_typed_text() {
    let typed = "I think we can just drop `pi Desktop` text";
    assert_eq!(
        steer_agent_command("agent_7", typed),
        json!({"type": "steer_agent", "agentId": "agent_7", "message": typed})
    );
}

#[test]
fn sub_agent_menu_items_call_the_tui_agent_tools() {
    let picked = json!({"type": "set_model", "provider": "openai-codex", "modelId": "gpt-5.6"});
    assert_eq!(
        set_agent_model_command("agent_7", &picked),
        json!({"type": "call_tool", "toolName": "set_agent_model",
            "params": {"agentId": "agent_7", "provider": "openai-codex", "modelId": "gpt-5.6"}})
    );
    assert_eq!(
        set_agent_thinking_command("agent_7", "high"),
        json!({"type": "call_tool", "toolName": "set_agent_model",
            "params": {"agentId": "agent_7", "thinkingLevel": "high"}})
    );
    assert_eq!(
        close_agent_command("agent_7"),
        json!({"type": "call_tool", "toolName": "close_agent", "params": {"agentId": "agent_7"}})
    );
}

#[test]
fn a_tool_result_reads_as_its_text() {
    let result = json!({"content": [{"type": "text", "text": "Cancelled helper."}]});
    assert_eq!(
        tool_result_text(&result),
        ("Cancelled helper.".to_owned(), false)
    );
    let failed =
        json!({"content": [{"type": "text", "text": "Agent not found: agent_9"}], "isError": true});
    assert_eq!(
        tool_result_text(&failed),
        ("Agent not found: agent_9".to_owned(), true)
    );
}

#[gpui_kit::test]
fn background_link_opens_the_parent_call_and_tracks_job_completion(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    let job = |revision, lifecycle, source: &str| {
        let mut job = background_snapshot("job", revision, lifecycle);
        job["parentId"] = json!("foreman");
        job["displayName"] = json!("Build release");
        job["createdAt"] = json!("2026-12-30T10:00:00.000Z");
        job["updatedAt"] = json!("2026-12-30T10:01:05.000Z");
        job[source] = json!({"toolCallId":"deploy"});
        job
    };
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let parent = json!({"id":"foreman", "displayName":"wowless-restart", "agentType":"foreman",
            "lifecycle":"running", "revision":1, "model":{"providerId":"proxy","modelId":"foreman"},
            "currentActivity":{"phase":"tool", "toolName":"wait_agent", "startedAt":"2026-12-30T10:00:00Z"}});
        chat.agents.load(&[parent, job(1, "running", "worker")]);
        chat.select_agent(Some("job".into()), cx);
        let id = pending_read_id(chat);
        chat.apply_rpc(
            background_reply(
                &id,
                json!({"toolName":"pyrun_eval", "command":"deploy()", "output":"building"}),
            ),
            cx,
        );
    });
    draw(cx, window);
    chat.read_with(cx, |chat, _| {
        assert!(chat.render_tick.is_some());
        assert!(
            super::ChatView::agent_details(chat.shown_agent().unwrap())
                .starts_with("Build release · background job · in background for ")
        );
    });
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let source = visual.debug_bounds("job-source").unwrap();
    visual.simulate_click(source.center(), Default::default());
    visual.run_until_parked();
    draw(&mut visual, window);
    assert!(
        visual
            .debug_bounds("agent-detail-wowless-restart · foreman · proxy/foreman · wait_agent")
            .is_some()
    );
    chat.update(&mut visual, |chat,cx| {
        assert_eq!(chat.shown_agent().unwrap().id,"foreman");
        let id = pending_read_id(chat);
        let mut messages = vec![];
        for call in ["deploy","other"] {
            messages.push(json!({"role":"assistant","content":[{"type":"toolCall","id":call,"name":"pyrun_eval","arguments":{"code":"deploy()"}}]}));
            messages.push(json!({"role":"toolResult","toolCallId":call,"toolName":"pyrun_eval","content":[]}));
        }
        chat.apply_rpc(json!({"type":"response","command":"get_agent_messages","id":id,"success":true,"data":{"messages":messages}}),cx);
        assert!(chat.row_display.expanded.contains("deploy"));
        assert!(!chat.row_display.expanded.contains("other"));
    });
    draw(&mut visual, window);
    assert!(
        visual
            .debug_bounds("work-meta-0-running in background")
            .is_some()
    );
    assert!(
        visual
            .debug_bounds("work-meta-1-running in background")
            .is_none()
    );
    chat.update(&mut visual, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"agent_updated","agent":job(2,"completed","result")}),
            cx,
        );
        chat.apply_agent_updates(cx);
        assert_eq!(
            chat.agents.get("job").unwrap().background_call.as_deref(),
            Some("deploy")
        );
    });
    draw(&mut visual, window);
    assert!(visual.debug_bounds("work-entry-0").is_some());
    assert!(
        visual
            .debug_bounds("work-meta-0-running in background")
            .is_none()
    );
}

#[gpui_kit::test]
fn background_link_to_main_uses_the_loaded_session_without_a_child_read(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let mut job = background_snapshot("job", 1, "running");
        job["parentId"] = json!("main");
        job["worker"] = json!({"toolCallId":"deploy"});
        chat.agents.load(&[job]);
        chat.apply_rpc(json!({"type":"message_end", "message":{"role":"assistant", "content":[
            {"type":"toolCall","id":"deploy","name":"bash","arguments":{"command":"build"}}
        ]}}),cx);
        chat.apply_rpc(json!({"type":"tool_execution_end","toolCallId":"deploy","toolName":"bash","result":{"content":[]}}),cx);
        chat.select_agent(Some("job".into()), cx);
        pending_read_id(chat);
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let source = visual.debug_bounds("job-source").unwrap();
    visual.simulate_click(source.center(), Default::default());
    visual.run_until_parked();
    draw(&mut visual, window);
    chat.update(&mut visual, |chat, _| {
        assert!(chat.session.child.is_none());
        assert_eq!(read_count(chat), 0);
        assert!(chat.row_display.expanded.contains("deploy"));
    });
    assert!(
        visual
            .debug_bounds("work-meta-0-running in background")
            .is_some()
    );
}

#[gpui_kit::test]
fn a_running_pyrun_background_job_shows_a_running_card_with_code_and_output(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents
            .load(&[background_snapshot("job-1", 1, "running")]);
        chat.select_agent(Some("job-1".into()), cx);
        let id = pending_read_id(chat);
        chat.apply_rpc(
            background_reply(
                &id,
                json!({"toolName": "pyrun_eval", "command": "print(1)", "output": "step one\n"}),
            ),
            cx,
        );
        let tool = background_tool(chat);
        assert_eq!(tool.name, "pyrun_eval");
        assert_eq!(tool.args["code"], "print(1)");
        assert_eq!(tool.output.as_str(), "step one\n");
        assert_eq!(tool.status, ToolStatus::Running);
        assert!(chat.shown().rows().iter().any(|row| matches!(
            row,
            Row::Tool(t) if t.args["code"] == "print(1)"
        )));
    });
}

#[gpui_kit::test]
fn a_later_background_reply_replaces_the_card_output(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents
            .load(&[background_snapshot("job-1", 1, "running")]);
        chat.select_agent(Some("job-1".into()), cx);
        let first = pending_read_id(chat);
        chat.apply_rpc(
            background_reply(
                &first,
                json!({"toolName": "pyrun_eval", "command": "print(1)", "output": "step one\n"}),
            ),
            cx,
        );
        assert_eq!(background_tool(chat).output.as_str(), "step one\n");
        chat.refresh_child(cx);
        let second = pending_read_id(chat);
        chat.apply_rpc(
            background_reply(
                &second,
                json!({"toolName": "pyrun_eval", "command": "print(1)", "output": "step one\nstep two\n"}),
            ),
            cx,
        );
        let tool = background_tool(chat);
        assert_eq!(tool.output.as_str(), "step one\nstep two\n");
        assert_eq!(tool.status, ToolStatus::Running);
        assert_eq!(
            chat.shown()
                .rows()
                .iter()
                .filter(|row| matches!(row, Row::Tool(t) if t.id == "background-job"))
                .count(),
            1,
            "one card, replaced in place"
        );
    });
}

#[gpui_kit::test]
fn terminal_bash_jobs_show_their_final_status_without_polling(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    for (index, (lifecycle, status)) in [
        ("completed", ToolStatus::Done),
        ("failed", ToolStatus::Error),
        ("aborted", ToolStatus::Done),
    ]
    .into_iter()
    .enumerate()
    {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let id = format!("job-{index}");
            chat.agents.load(&[background_snapshot(&id, 1, lifecycle)]);
            chat.select_agent(Some(id), cx);
            let request = pending_read_id(chat);
            chat.apply_rpc(
                background_reply(
                    &request,
                    json!({"toolName": "bash", "command": "cargo test", "output": "ok 3 passed\n"}),
                ),
                cx,
            );
            let tool = background_tool(chat);
            assert_eq!(tool.name, "bash");
            assert_eq!(tool.args["command"], "cargo test");
            assert_eq!(tool.output.as_str(), "ok 3 passed\n");
            assert_eq!(tool.status, status, "{lifecycle} must render as {status:?}");
        });
        tick_poll(cx);
        chat.update(cx, |chat, _| {
            assert_eq!(read_count(chat), 0, "no poll for the {lifecycle} job");
        });
    }
}

#[gpui_kit::test]
fn a_failed_final_read_keeps_output_but_not_a_running_job(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents.load(&[background_snapshot("job", 1, "running")]);
        chat.select_agent(Some("job".into()), cx);
        let id = pending_read_id(chat);
        chat.apply_rpc(background_reply(&id, json!({"toolName":"bash", "output":"last output"})), cx);
        chat.apply_rpc(json!({"type":"agent_updated", "agent":background_snapshot("job", 2, "failed")}), cx);
        chat.apply_agent_updates(cx);
        assert_eq!(background_tool(chat).status, ToolStatus::Error);
        let id = pending_read_id(chat);
        chat.apply_rpc(json!({"type":"response", "command":"get_agent_messages", "id":id,
            "success":false, "error":"read timed out"}), cx);
        let tool = background_tool(chat);
        assert_eq!(tool.output.as_str(), "last output");
        assert_eq!(tool.status, ToolStatus::Error);
        assert!(!chat.shown().background_job_running());
        assert!(matches!(chat.shown().rows().last(), Some(Row::Notice {error:true, text}) if text.contains("read timed out")));
    });
    tick_poll(cx);
    chat.update(cx, |chat, _| assert_eq!(read_count(chat), 0));
}

fn tick_poll(cx: &mut gpui_kit::TestAppContext) {
    cx.run_until_parked();
    cx.background_executor.advance_clock(super::AGENT_REFRESH);
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_rejected_local_read_does_not_block_the_next_refresh(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.detach(0);
        chat.select_agent(Some("helper".into()), cx);
        assert!(matches!(chat.shown().rows(), [Row::Notice { error:true, text }] if text.contains("No session is open")));
        chat.hosts.take_outbox(0);
        chat.hosts.attach(0, "s1").unwrap();
        let attach = chat.hosts.take_outbox(0).remove(0);
        chat.hosts.receive(0, build_recovery_reply(&attach["id"]));
        chat.refresh_child(cx);
        let id = pending_read_id(chat);
        chat.apply_rpc(crate::app::tests::build_child_history_reply(&id, "recovered"), cx);
        assert_eq!(chat.shown().rows(), [Row::Text("recovered".into())]);
    });
}

#[gpui_kit::test]
fn a_disconnected_poll_does_not_create_a_phantom_history_request(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents
            .load(&[background_snapshot("job", 1, "running")]);
        chat.select_agent(Some("job".into()), cx);
        let id = pending_read_id(chat);
        chat.apply_rpc(
            background_reply(&id, json!({"toolName":"bash", "output":"starting"})),
            cx,
        );
        chat.links.push(Default::default());
        chat.hosts.disconnected(0, "connection reset".into());
    });
    tick_poll(cx);
    chat.update(cx, |chat, _| {
        assert_eq!(read_count(chat), 0);
        assert!(
            chat.session
                .child
                .as_ref()
                .unwrap()
                .pending_request
                .is_none()
        );
        assert!(matches!(chat.shown().rows(), [Row::Tool(tool)] if tool.output == "starting"));
    });
}

#[gpui_kit::test]
fn returning_from_access_requests_resumes_the_visible_job_poll(cx: &mut gpui_kit::TestAppContext) {
    let (window, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents
            .load(&[background_snapshot("job", 1, "running")]);
        chat.select_agent(Some("job".into()), cx);
        let id = pending_read_id(chat);
        chat.apply_rpc(
            background_reply(&id, json!({"toolName":"bash", "output":"starting"})),
            cx,
        );
        chat.toggle_access_requests(cx);
    });
    crate::app::tests::draw(cx, window);
    tick_poll(cx);
    chat.update(cx, |chat, cx| {
        assert_eq!(read_count(chat), 0);
        chat.toggle_access_requests(cx);
    });
    crate::app::tests::draw(cx, window);
    tick_poll(cx);
    chat.update(cx, |chat, _| assert_eq!(read_count(chat), 1));
}

#[gpui_kit::test]
fn a_running_background_job_poll_sends_reads_until_it_completes(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents
            .load(&[background_snapshot("job-1", 1, "running")]);
        chat.select_agent(Some("job-1".into()), cx);
        let id = pending_read_id(chat);
        chat.apply_rpc(
            background_reply(
                &id,
                json!({"toolName": "pyrun_eval", "command": "print(1)", "output": "step one\n"}),
            ),
            cx,
        );
        assert_eq!(background_tool(chat).status, ToolStatus::Running);
    });
    for slow in [false, true] {
        tick_poll(cx);
        let id = chat.update(cx, |chat, _| pending_read_id(chat));
        if slow {
            tick_poll(cx);
        }
        chat.update(cx, |chat, cx| {
            assert_eq!(read_count(chat), 0, "no overlapping poll");
            chat.apply_rpc(
                json!({"type":"response", "command":"get_agent_messages", "id":id,
                "success":false, "error":"read timed out"}),
                cx,
            );
            assert_eq!(background_tool(chat).output.as_str(), "step one\n");
            assert!(matches!(chat.shown().rows(), [Row::Tool(_), Row::Notice { error: true, text }] if text.contains("read timed out")));
            assert_eq!(read_count(chat), 0, "no immediate retry");
        });
    }
    tick_poll(cx);
    let poll_id = chat.update(cx, |chat, _| pending_read_id(chat));
    tick_poll(cx);
    chat.update(cx, |chat, cx| {
        // A slow success also needs no catch-up read.
        chat.apply_rpc(
            background_reply(
                &poll_id,
                json!({"toolName": "pyrun_eval", "command": "print(1)", "output": "step one\nstep two\n"}),
            ),
            cx,
        );
        assert_eq!(
            background_tool(chat).output.as_str(),
            "step one\nstep two\n"
        );
        assert_eq!(read_count(chat), 0, "no catch-up after a slow success");
    });
    tick_poll(cx);
    chat.update(cx, |chat, cx| {
        // Completion during a read needs a final snapshot even if the poll fails.
        let id = pending_read_id(chat);
        chat.apply_rpc(json!({"type":"agent_updated", "agent":background_snapshot("job-1", 2, "completed")}), cx);
        chat.apply_agent_updates(cx);
        assert_eq!(read_count(chat), 0, "wait for the pending read");
        chat.apply_rpc(json!({"type":"response", "command":"get_agent_messages", "id":id,
            "success":false, "error":"read timed out"}), cx);
        let done_id = pending_read_id(chat);
        chat.apply_rpc(
            background_reply(
                &done_id,
                json!({"toolName": "pyrun_eval", "command": "print(1)", "output": "step one\nstep two\n"}),
            ),
            cx,
        );
        assert_eq!(background_tool(chat).status, ToolStatus::Done);
    });
    tick_poll(cx);
    tick_poll(cx);
    chat.update(cx, |chat, _| {
        assert_eq!(read_count(chat), 0, "poll stopped after completion");
    });
}
