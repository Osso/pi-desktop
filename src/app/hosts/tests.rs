use super::links::{HELLO_TIMEOUT, reconnect_delay};
use super::{Link, Selected, opening_on_resume, still_opening};
use std::time::Duration;

#[gpui_kit::test]
fn hub_loss_closes_an_in_flight_project_preview(cx: &mut gpui_kit::TestAppContext) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat,cx| {
        chat.links.clear();
        chat.refresh_quotas(0,cx);
        let frame = chat.hosts.take_outbox(0).remove(0);
        let project = json!({"projectId":"atlas","uid":1,"diskUsedBytes":0,"diskMaxBytes":null,
            "memoryCurrentBytes":0,"memoryWorkingBytes":0,"memoryHighBytes":null,"memoryMaxBytes":null});
        chat.hosts.receive(0,json!({"type":"response","success":true,"id":frame["id"],"data":{"projects":[project]}}));
        chat.open_project_move(0,"s1","atlas",cx);
        assert_eq!(chat.hosts.take_outbox(0)[0]["type"],"preview_project_move");
        chat.links.push(super::Link::default());
        chat.connection_lost(0,"link lost".into(),cx);
        assert!(matches!(chat.view,crate::app::View::Transcript));
    });
}

#[test]
fn a_failed_resume_stops_opening_but_an_attach_keeps_opening() {
    // A resume clears the selection and waits for its start: when the
    // start fails, "Opening the session…" must end.
    assert!(!still_opening(true, None));
    // An attach to another session in progress keeps its spinner.
    let attaching = Selected {
        host: 1,
        session_id: "s2".into(),
    };
    assert!(still_opening(true, Some(&attaching)));
    assert!(!still_opening(false, Some(&attaching)));
}

#[test]
fn moving_another_session_keeps_the_open_one_shown_even_when_its_start_fails() {
    let open = Selected {
        host: 0,
        session_id: "a".into(),
    };
    // Session a is shown; session b moves and resumes on the target.
    let loading = opening_on_resume(false, Some(&open));
    assert!(!loading, "a stays shown while b starts");
    // b's start fails: a is still shown, not a spinner.
    assert!(!still_opening(loading, Some(&open)));
    // With nothing open, the moved session shows "Opening…" until it starts.
    assert!(opening_on_resume(false, None));
}

#[gpui_kit::test]
fn opening_a_listed_child_keeps_parent_history_and_live_updates(cx: &mut gpui_kit::TestAppContext) {
    use crate::transcript::Row;
    use serde_json::json;

    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.open_session_agent(0, "s1", "helper".into(), cx);
            let message = |text| json!({"role":"assistant", "content":[{"type":"text", "text":text}]});
            let parent = json!({"messages":[message("parent note")]});
            chat.session_attached(false, &parent, json!({"agents":[{"id":"helper"}]}), cx);
            let frames = chat.hosts.take_outbox(0);
            let mut requests = frames.iter().map(|f| &f["command"]).filter(|cmd| cmd["type"] == "get_agent_messages");
            let request = requests.next().expect("the selected child needs its history");
            assert_eq!(request["agentId"], "helper");
            assert!(requests.next().is_none());
            chat.apply_rpc(json!({"type":"response", "command":"get_agent_messages", "id":request["id"], "success":true, "data":{"messages":[message("child note")]}}), cx);
            chat.apply_rpc(json!({"type":"message_end", "message":message("later parent note")}), cx);
            assert_eq!(chat.shown().rows(), [Row::Text("child note".into())]);
            chat.select_main(cx);
            assert_eq!(chat.shown().rows(), [Row::Text("parent note".into()), Row::Text("later parent note".into())]);
        });
}

use crate::app::tests::build_child_history_reply;

fn assert_reattached_parent_only(chat: &mut super::ChatView) {
    use crate::transcript::Row;
    assert!(chat.session.child.is_none());
    assert!(
        chat.session
            .main
            .rows()
            .iter()
            .any(|r| matches!(r, Row::User(text, _) if text.as_ref()=="new parent history"))
    );
    assert!(
        !chat
            .hosts
            .take_outbox(0)
            .iter()
            .any(|f| f["command"]["type"] == "get_agent_messages")
    );
}

#[gpui_kit::test]
fn reattach_refreshes_the_selected_child_only_while_listed(cx: &mut gpui_kit::TestAppContext) {
    use crate::transcript::Row;
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents.load(&[json!({"id":"cedar", "revision":1})]);
        chat.select_agent(Some("cedar".into()), cx);
        let first = chat.hosts.take_outbox(0);
        let parent = json!({"messages":[{"role":"user", "content":"new parent history"}]});
        chat.session_attached(
            false,
            &parent,
            json!({"agents":[{"id":"cedar", "revision":2}]}),
            cx,
        );
        let sent = chat.hosts.take_outbox(0);
        let mut reads = sent
            .iter()
            .map(|f| &f["command"])
            .filter(|cmd| cmd["type"] == "get_agent_messages");
        let read = reads.next().expect("refresh selected child");
        assert!(reads.next().is_none());
        assert_eq!(read["agentId"], "cedar");
        assert_ne!(read["id"], first.last().unwrap()["command"]["id"]);
        chat.apply_rpc(
            build_child_history_reply(&read["id"], "new child history"),
            cx,
        );
        assert_eq!(chat.shown().rows(), [Row::Text("new child history".into())]);
        assert!(
            chat.hosts.take_outbox(0).is_empty(),
            "the recovered revision already has its history"
        );
        chat.session_attached(false, &parent, json!({"agents":[]}), cx);
        assert_reattached_parent_only(chat);
    });
}

#[gpui_kit::test]
fn background_poll_waits_for_recovered_child_membership(cx: &mut gpui_kit::TestAppContext) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    let job = json!({"id":"job", "agentType":"background", "lifecycle":"running"});
    let reply = |id: &serde_json::Value| {
        json!({"type":"response", "command":"get_agent_messages", "id":id,
        "success":true, "data":{"messages":[],"backgroundJob":{"toolName":"bash", "output":"working"}}})
    };
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents.load(std::slice::from_ref(&job));
        chat.select_agent(Some("job".into()), cx);
        let request = chat.hosts.take_outbox(0).remove(0);
        chat.apply_rpc(reply(&request["command"]["id"]), cx);
        assert!(chat.shown().background_job_running());
        chat.session_attached(false, &json!({"messages":[]}), json!({}), cx);
        let sent = chat.hosts.take_outbox(0);
        assert!(sent.iter().any(|f| f["command"]["type"] == "get_agents"));
    });
    let tick = |cx: &mut gpui_kit::TestAppContext| {
        cx.run_until_parked();
        cx.background_executor.advance_clock(Duration::from_secs(3));
        cx.run_until_parked();
    };
    tick(cx);
    chat.update(cx, |chat, cx| {
        assert!(!chat.hosts.take_outbox(0).iter().any(|f| f["command"]["type"] == "get_agent_messages"));
        chat.apply_rpc(json!({"type":"response","command":"get_agents","success":true,"data":{"agents":[job]}}),cx);
        let sent = chat.hosts.take_outbox(0);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["command"]["agentId"], "job");
        chat.apply_rpc(reply(&sent[0]["command"]["id"]), cx);
    });
    tick(cx);
    chat.update(cx, |chat, _| {
        let sent = chat.hosts.take_outbox(0);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["command"]["type"], "get_agent_messages");
    });
}

#[gpui_kit::test]
fn a_job_can_finish_while_the_recovery_list_is_pending(cx: &mut gpui_kit::TestAppContext) {
    use crate::transcript::{Row, ToolStatus};
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents.load(&[json!({"id":"job", "agentType":"background", "lifecycle":"running"})]);
        chat.select_agent(Some("job".into()), cx);
        let request = chat.hosts.take_outbox(0).remove(0);
        chat.apply_rpc(json!({"type":"response", "command":"get_agent_messages", "id":request["command"]["id"],
            "success":true, "data":{"messages":[],"backgroundJob":{"toolName":"bash", "output":"last output"}}}), cx);
        chat.session_attached(false, &json!({"messages":[]}), json!({}), cx);
        chat.hosts.take_outbox(0);
        chat.apply_rpc(json!({"type":"agent_updated", "agent":{"id":"job", "agentType":"background", "revision":2, "lifecycle":"completed"}}), cx);
        chat.apply_agent_updates(cx);
        assert!(chat.hosts.take_outbox(0).is_empty());
        assert!(matches!(chat.shown().rows(), [Row::Tool(tool)] if tool.status == ToolStatus::Done && tool.output == "last output"));
        chat.apply_rpc(json!({"type":"response", "command":"get_agents", "success":false, "error":"timeout"}), cx);
        assert!(matches!(chat.shown().rows(), [Row::Tool(tool), Row::Notice {error: true, ..}] if tool.status == ToolStatus::Done));
        assert!(chat.hosts.take_outbox(0).is_empty());
    });
}

#[gpui_kit::test]
fn reselecting_child_during_recovery_still_loads_its_history(cx: &mut gpui_kit::TestAppContext) {
    use crate::transcript::Row;
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.select_agent(Some("cedar".into()), cx);
        chat.session_attached(false, &json!({"messages":[]}), json!({}), cx);
        chat.open_agent_transcript(Some("cedar".into()), cx);
        chat.hosts.take_outbox(0);
        chat.apply_rpc(
            json!({"type":"response", "command":"get_agents", "success":true,
                "data":{"agents":[{"id":"cedar"}]}}),
            cx,
        );
        let sent = chat.hosts.take_outbox(0);
        let reads: Vec<_> = sent
            .iter()
            .map(|frame| &frame["command"])
            .filter(|cmd| cmd["type"] == "get_agent_messages")
            .collect();
        assert_eq!(reads.len(), 1);
        assert_eq!(reads[0]["agentId"], "cedar");
        chat.apply_rpc(
            build_child_history_reply(&reads[0]["id"], "Recovered cedar page"),
            cx,
        );
        assert_eq!(
            chat.shown().rows(),
            [Row::Text("Recovered cedar page".into())]
        );
    });
}

#[gpui_kit::test]
fn a_child_update_refreshes_history_after_an_unusable_recovery_list(
    cx: &mut gpui_kit::TestAppContext,
) {
    use serde_json::json;
    for response in [
        json!({"success":false,"error":"Lookup interrupted"}),
        json!({"success":true,"data":{"agents":null}}),
    ] {
        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.select_agent(Some("cedar".into()), cx);
            chat.session_attached(false, &json!({"messages":[]}), json!({}), cx);
            chat.hosts.take_outbox(0);
            let mut reply = response;
            reply["type"] = json!("response");
            reply["command"] = json!("get_agents");
            chat.apply_rpc(reply, cx);
            assert!(chat.hosts.take_outbox(0).is_empty());
            chat.apply_rpc(
                json!({"type":"agent_updated","agent":{"id":"cedar","revision":2}}),
                cx,
            );
            chat.apply_agent_updates(cx);
            let sent = chat.hosts.take_outbox(0);
            assert_eq!(sent.len(), 1);
            let command = &sent[0]["command"];
            assert_eq!(command["type"], "get_agent_messages");
            assert_eq!(command["agentId"], "cedar");
        });
    }
}

#[gpui_kit::test]
fn reattach_orders_queued_agent_updates_before_snapshot_membership(
    cx: &mut gpui_kit::TestAppContext,
) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    let child = |id, revision, name| json!({"id":id,"revision":revision,"displayName":name,"lifecycle":"running","agentType":"implement"});
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        for agent in [
            child("gone", 1, "Old helper"),
            child("kept", 4, "Updated helper"),
        ] {
            chat.apply_rpc(json!({"type":"agent_updated","agent":agent}), cx);
        }
        chat.session_attached(
            false,
            &json!({"messages":[]}),
            json!({"agents":[child("kept",2,"Earlier name")]}),
            cx,
        );
        chat.apply_rpc(
            json!({"type":"agent_updated","agent":child("new",1,"New helper")}),
            cx,
        );
    });
    cx.run_until_parked();
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(4));
    cx.run_until_parked();
    chat.read_with(cx, |chat, _| {
        let names: Vec<_> = chat.agents.list().iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Updated helper", "New helper"]);
    });
}

#[gpui_kit::test]
fn a_fallback_list_removes_older_updates_but_accepts_later_children(
    cx: &mut gpui_kit::TestAppContext,
) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    let update = |id| json!({"type":"agent_updated", "agent":{"id":id,"revision":1}});
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.select_agent(Some("old".into()), cx);
        chat.session_attached(false, &json!({"messages":[]}), json!({}), cx);
        chat.hosts.take_outbox(0);
        chat.apply_rpc(update("old"), cx);
        chat.apply_rpc(
            json!({"type":"response", "command":"get_agents", "success":true,
                "data":{"agents":[]}}),
            cx,
        );
        chat.apply_rpc(update("new"), cx);
    });
    cx.run_until_parked();
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(4));
    cx.run_until_parked();
    chat.update(cx, |chat, _| {
        assert!(chat.session.child.is_none());
        let ids: Vec<_> = chat.agents.list().iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["new"]);
        assert!(
            !chat
                .hosts
                .take_outbox(0)
                .iter()
                .any(|frame| frame["command"]["type"] == "get_agent_messages")
        );
    });
}

#[gpui_kit::test]
fn reattach_replaces_old_queue_labels_with_snapshot_before_live_updates(
    cx: &mut gpui_kit::TestAppContext,
) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.apply_rpc(json!({"type":"queue_update","steering":["Check the index"],"followUp":["Publish the report"]}), cx);
            assert!(!chat.composer.queue.is_empty());
            let attached = |queue_update| crate::server::HostEvent::Attached {
                session_id: "s1".into(), read_only:false, dialogs: vec![], queue_update,
                history:json!({"messages":[]}), agents:json!({"agents":[]}),
            };
            chat.on_host_event(0, attached(json!({"type":"queue_update","steering":["disk warning"],"steeringSentAtMs":[1234]})), cx);
            assert_eq!(chat.composer.queue.pending().map(|(_, text, time)| (text,time)).collect::<Vec<_>>(), [("disk warning".to_owned(),Some(1234))]);
            chat.on_host_event(0, attached(serde_json::Value::Null), cx);
            assert!(chat.composer.queue.is_empty());
            let outgoing = chat.hosts.take_outbox(0);
            assert!(!outgoing.iter().any(|frame| frame["command"]["type"] == "clear_queue"));
            chat.apply_rpc(json!({"type":"queue_update","steering":[],"followUp":["Review the summary"]}), cx);
            assert!(!chat.composer.queue.is_empty());
        });
}

#[test]
fn reconnects_back_off_to_a_minute() {
    let first = reconnect_delay(0);
    assert!(first >= Duration::from_secs(2) && first <= Duration::from_millis(2500));
    let later = reconnect_delay(20);
    assert!(later >= Duration::from_secs(60) && later <= Duration::from_secs(75));
}

/// s1 is open when its worker ends; `fields` are what its summary then adds.
fn open_ended_session(
    cx: &mut gpui_kit::TestAppContext,
    fields: serde_json::Value,
) -> (
    gpui_kit::AnyWindowHandle,
    gpui_kit::Entity<crate::app::ChatView>,
) {
    use serde_json::json;
    let (window, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    let mut session = json!({"sessionId":"s1", "cwd":"/p", "status":"ended", "owner":"server"});
    let fields = fields.as_object().unwrap().clone();
    session.as_object_mut().unwrap().extend(fields);
    let update = json!({"type":"session_updated", "revision":2, "session":session});
    crate::app::tests::apply_frame(&chat, cx, update);
    crate::app::tests::draw(cx, window);
    (window, chat)
}

/// Type "go" and send it; the frame that resumes s1.
fn wake_with_message(
    cx: &mut gpui_kit::TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    chat: &gpui_kit::Entity<crate::app::ChatView>,
) -> serde_json::Value {
    cx.simulate_keystrokes(window, "g o enter");
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let resumes: Vec<_> = sent
        .into_iter()
        .filter(|frame| frame["type"] == "start_session")
        .collect();
    assert_eq!(resumes.len(), 1, "{resumes:?}");
    assert_eq!(resumes[0]["resumeSessionId"], "s1");
    resumes[0].clone()
}

#[gpui_kit::test]
fn a_message_wakes_the_open_sleeping_session_and_is_sent_once(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{apply_frame, build_attach_reply, draw, ok};
    use serde_json::json;
    let wakes = "2099-01-02T12:00:00.000Z";
    let (window, chat) =
        open_ended_session(cx, json!({"unloaded":true, "scheduledResumeAt":wakes}));
    let at = crate::server::unix_millis_of(&json!(wakes)).unwrap();
    let text = format!(
        "session-sleeping:Sleeping until {}. A message wakes it earlier. The scheduled prompt still arrives.",
        crate::picker::wake_time(at, 0)
    );
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds(text.leak()).is_some());
    let resume = wake_with_message(cx, window, &chat);
    let session = json!({"sessionId":"s1", "cwd":"/p", "status":"running", "owner":"server",
        "attachment":"rpc", "runtimeInstanceId":"r2"});
    let started = json!({"session":session});
    apply_frame(&chat, cx, ok(&resume["id"], "start_session", started));
    draw(cx, window);
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert!(!sent.iter().any(|f| f["command"]["type"] == "prompt"));
    let attach = sent.iter().find(|f| f["type"] == "attach_session").unwrap();
    let snapshot = json!({"get_messages":{"messages":[]}});
    apply_frame(&chat, cx, build_attach_reply(&attach["id"], "r2", snapshot));
    draw(cx, window);
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        let sent = chat.hosts.take_outbox(0);
        let prompts: Vec<_> = sent
            .iter()
            .filter(|f| f["command"]["type"] == "prompt")
            .collect();
        assert_eq!(prompts.len(), 1, "{sent:?}");
        assert_eq!(prompts[0]["command"]["message"], "go");
        assert_eq!(chat.input.read(cx).value(), "");
    });
}

#[gpui_kit::test]
fn a_failed_wake_keeps_the_message_and_the_sleeping_session(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{apply_frame, draw};
    use serde_json::json;
    let (window, chat) = open_ended_session(cx, json!({"unloaded":true}));
    let resume = wake_with_message(cx, window, &chat);
    draw(cx, window);
    let failed = json!({"type":"response", "id":resume["id"], "command":"start_session",
        "success":false, "error":{"code":"failed", "message":"no memory"}});
    apply_frame(&chat, cx, failed);
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert!(chat.is_open(0, "s1"));
        assert_eq!(chat.input.read(cx).value(), "go");
        assert!(chat.composer_visible() && !chat.needs_resume());
        assert!(chat.session.waking.is_none());
    });
}

#[gpui_kit::test]
fn a_stopped_worker_still_asks_to_resume(cx: &mut gpui_kit::TestAppContext) {
    let (window, chat) = open_ended_session(cx, serde_json::json!({}));
    cx.simulate_keystrokes(window, "g o enter");
    chat.update(cx, |chat, _| {
        assert!(chat.needs_resume());
        let sent = chat.hosts.take_outbox(0);
        assert!(!sent.iter().any(|f| f["type"] == "start_session"));
    });
}

/// The connection's writer has ended, and Desktop finds out while it sends a
/// prompt: the prompt stayed in "Sending" after the reconnect.
#[gpui_kit::test]
fn a_prompt_that_finds_its_link_ended_returns_to_the_composer(cx: &mut gpui_kit::TestAppContext) {
    use super::Link;
    use crate::app::tests::{draw, open_chat};
    use crate::host::HostConnection;
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    let (mut conn, _incoming) = HostConnection::spawn("test", &["true".into()]).unwrap();
    let started = std::time::Instant::now();
    while conn.send(&json!({})).is_ok() {
        assert!(started.elapsed().as_secs() < 10, "the writer never ended");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.links.push(Link {
            conn: Some(conn),
            ..Link::default()
        });
    });
    cx.simulate_input(window, "hello there");
    cx.simulate_keystrokes(window, "enter");
    chat.update(cx, |chat, _| {
        assert!(chat.composer.sending.is_empty());
        chat.resolve_interrupted_prompt(true);
    });
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "hello there");
    });
}

#[gpui_kit::test]
fn a_stopped_session_stays_shown_when_its_machine_is_offline(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::open_chat;
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.session.worker_stopped = true;
        chat.hosts.list[0].sessions[0].running = false;
        chat.hosts.list[0].status = crate::server::Status::Offline("offline".into());
        chat.resume_stopped(cx);
        assert!(chat.is_open(0, "s1"));
        assert!(chat.session.worker_stopped, "Resume is still offered");
        assert!(!chat.session.loading);
    });
}

#[gpui_kit::test]
fn announced_stop_is_quiet_until_timeout_or_hello(cx: &mut gpui_kit::TestAppContext) {
    use super::Incoming;
    use crate::app::sidebar::unix_now;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links = vec![Link::default()];
        let stopping = Incoming::Event(serde_json::json!({"type":"server_stopping"}));
        let closed = || Incoming::Closed("the connection closed".into());
        chat.receive(0, 0, vec![stopping, closed()], cx);
        assert!(!chat.hosts.list[0].is_online());
        assert!(chat.links[0].retry_at.is_some());
        let prompt = serde_json::json!({"type":"prompt", "message":"hello"});
        assert!(chat.queue_rpc(prompt, cx).is_err());
        assert!(chat.hosts.take_outbox(0).is_empty());
        assert!(chat.machine_updating(0, unix_now()));
        assert_eq!(chat.link_error(0), None);
        chat.links[0].stopping_at = Some(unix_now() - 10);
        assert!(!chat.machine_updating(0, unix_now()));
        assert_eq!(chat.link_error(0), Some("the connection closed"));
        chat.links[0].stopping_at = Some(unix_now());
        chat.hosts.connected(0);
        assert!(chat.machine_updating(0, unix_now()));
        let hello = chat.hosts.take_outbox(0).remove(0);
        let reply = serde_json::json!({"type":"response","id":hello["id"],"success":true,"data":{"hostId":"aso","version":hello["version"]}});
        chat.receive(0, 1, vec![Incoming::Event(reply)], cx);
        assert!(!chat.hub_updating(0, unix_now()));
        chat.receive(0, 1, vec![closed()], cx);
        assert_eq!(chat.link_error(0), Some("the connection closed"));
    });
}

#[gpui_kit::test]
fn direct_hello_clears_probe_failure_during_restart(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        let ix = chat.hosts.add_direct("elsewhere");
        chat.links = vec![Link::default(), Link::default()];
        chat.hosts.connected(ix);
        let hello = chat.hosts.take_outbox(ix).remove(0);
        chat.links[ix].stopping_at = Some(crate::app::sidebar::unix_now());
        chat.local_server_checked(Err(anyhow::anyhow!("connection refused")), cx);
        assert_eq!(chat.visible_local_error(), None);
        let reply = serde_json::json!({"type":"response","id":hello["id"],"success":true,
            "data":{"hostId":"elsewhere","version":hello["version"]}});
        chat.receive(ix, 0, vec![super::Incoming::Event(reply)], cx);
        assert!(chat.hosts.accounts[ix].is_online());
        assert_eq!(chat.visible_local_error(), None);
    });
}

#[gpui_kit::test]
fn announced_machine_restart_does_not_leave_a_transcript_error(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        let rows = chat.shown().rows().len();
        let frame = serde_json::json!({"type":"machine_updated", "machine":{
            "hostId":"agent-server", "status":"offline", "stoppingAt":crate::app::sidebar::unix_now_ms()}});
        for event in chat.hosts.receive(0, frame) {
            chat.on_hub_event(0, event, cx);
        }
        let now = crate::app::sidebar::unix_now();
        assert!(chat.machine_updating(0, now));
        assert!(!chat.machine_updating(0, now + 10));
        assert_eq!(chat.shown().rows().len(), rows);
    });
}

#[gpui_kit::test]
fn a_hub_that_never_answers_hello_is_tried_again(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::open_chat;
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.links
            .push(Link::new(vec!["sleep".into(), "60".into()]));
        chat.hosts.connected(0);
        chat.expect_hello(0, chat.links[0].generation, cx);
    });
    cx.background_executor.advance_clock(HELLO_TIMEOUT);
    cx.run_until_parked();
    chat.read_with(cx, |chat, _| {
        assert_eq!(chat.links[0].retries, 1);
        assert!(chat.links[0].retry_at.is_some());
    });
}

#[gpui_kit::test]
fn another_session_starts_with_every_changed_file_shown(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::open_chat;
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.diff.file = Some("src/a.rs".into());
        chat.diff.collapsed.insert("src/b.rs".into());
        chat.diff.open = true;
        chat.reset_session_view(cx);
        assert_eq!(chat.diff.file, None);
        assert!(chat.diff.collapsed.is_empty());
        assert!(chat.diff.open);
    });
}
