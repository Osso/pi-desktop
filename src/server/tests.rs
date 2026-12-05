use super::*;
use crate::questions::QuestionsRequest;

#[test]
fn session_activity_before_the_epoch_has_the_same_date_in_both_wire_formats() {
    for at in [json!("1969-12-31T23:59:59.999Z"), json!(-1)] {
        let summary =
            SessionSummary::from_value(&json!({"sessionId": "s1", "lastActiveAt": at})).unwrap();
        assert_eq!(
            crate::picker::age(summary.last_active_seconds(), 700_000),
            "1969-12-31"
        );
    }
}

#[test]
fn session_turn_parses_busy_and_since_only_when_both_are_valid() {
    let mut summary = json!({"sessionId": "s1", "status": "running", "owner": "server"});
    assert_eq!(SessionSummary::from_value(&summary).unwrap().turn, None);
    for (busy, iso, since) in [
        (false, "1970-01-01T00:05:00.000Z", 300),
        (true, "1970-01-01T00:05:01.000Z", 301),
    ] {
        summary["turn"] = json!({"busy": busy, "since": iso});
        assert_eq!(
            SessionSummary::from_value(&summary).unwrap().turn,
            Some(SessionTurn { busy, since })
        );
    }
    for turn in [
        json!({"since": "1970-01-01T00:05:00Z"}),
        json!({"busy": false, "since": "invalid"}),
    ] {
        summary["turn"] = turn;
        assert_eq!(SessionSummary::from_value(&summary).unwrap().turn, None);
    }
}

#[test]
fn a_summary_lists_its_active_agents_and_none_without_the_field() {
    let summary = |extra: Value| {
        let mut value = json!({"sessionId": "s1", "cwd": "/p", "status": "running",
                "owner": "server", "runtimeInstanceId": "rt-1"});
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        SessionSummary::from_value(&value).unwrap()
    };
    assert_eq!(summary(json!({})).agents, []);

    let with_agents = summary(json!({"agents": [
        {"id": "agent_1", "parentId": null, "displayName": "fix-footer",
         "agentType": "implement", "lifecycle": "running", "activity": "bash: cargo test"},
        {"id": "agent_2", "parentId": "agent_1", "displayName": "Explore",
         "agentType": "explore", "lifecycle": "waiting_for_input", "activity": "thinking"},
    ]}));
    let agents: Vec<_> = with_agents
        .agents
        .iter()
        .map(|a| {
            (
                a.id.as_str(),
                a.parent_id.as_deref(),
                a.name.as_str(),
                a.agent_type.as_str(),
                a.lifecycle.as_str(),
                a.activity.as_str(),
            )
        })
        .collect();
    assert_eq!(
        agents,
        [
            (
                "agent_1",
                None,
                "fix-footer",
                "implement",
                "running",
                "bash: cargo test"
            ),
            (
                "agent_2",
                Some("agent_1"),
                "Explore",
                "explore",
                "waiting_for_input",
                "thinking"
            ),
        ]
    );
}

#[test]
fn an_unnamed_session_is_labelled_by_its_first_message() {
    let summary = |name: Value, first: Value| {
        SessionSummary::from_value(&json!({"sessionId": "0123456789", "cwd": "/p",
                "status": "ended", "owner": "external", "name": name, "firstMessage": first}))
        .unwrap()
        .label()
    };
    assert_eq!(
        summary(json!("Sidebar work"), json!("fix it")),
        "Sidebar work"
    );
    assert_eq!(
        summary(json!(null), json!("fix the sidebar\nplease")),
        "fix the sidebar"
    );
    assert_eq!(
        summary(json!(null), json!(" \r\n\t\n  Review chapter 2  \nNotes")),
        "Review chapter 2"
    );
    assert_eq!(summary(json!(null), json!(" \r\n\t")), "Session 01234567");
    assert_eq!(summary(json!(null), json!(null)), "Session 01234567");
}

#[test]
fn only_running_tui_sessions_stay_in_their_terminal() {
    let tui = |status: &str| {
        SessionSummary::from_value(&json!({"sessionId": "t1", "cwd": "/p",
                "status": status, "owner": "external", "attachment": "terminal"}))
        .unwrap()
    };
    assert!(tui("running").in_terminal());
    let ended = tui("ended");
    assert!(!ended.in_terminal());
    assert!(
        !ended.is_live(),
        "an ended TUI session is resumed, not attached"
    );
}

fn session(id: &str, cwd: &str, runtime: Option<&str>) -> Value {
    json!({"sessionId": id, "name": null, "cwd": cwd, "status": "running", "owner": "server",
            "attachment": if runtime.is_some() { "rpc" } else { "none" },
            "runtimeInstanceId": runtime, "lastActiveAt": "2026-11-26T10:00:00.000Z"})
}

fn question(id: &str, session: &str, review: &str, created: &str) -> Value {
    json!({"questionId": id, "sessionId": session, "originSessionId": session, "agentId": null,
            "toolCallId": "t", "blocking": true, "createdAt": created, "state": "pending",
            "review": review, "answerable": true,
            "questions": [{"question": format!("{id}?"), "options": [{"label": "yes"}]}]})
}

/// `value` as the hub tags it for machine `host_id`.
fn on(host_id: &str, mut value: Value) -> Value {
    value["hostId"] = json!(host_id);
    value
}

fn ok(id: &Value, command: &str, data: Value) -> Value {
    json!({"type": "response", "id": id, "command": command, "success": true, "data": data})
}

fn sent(hosts: &mut Hosts) -> Vec<Value> {
    hosts.take_outbox(0)
}

fn ix(hosts: &Hosts, host_id: &str) -> usize {
    hosts
        .list
        .iter()
        .position(|h| h.host_id == host_id)
        .unwrap()
}

/// The hub agent-server, seen from aso: hello, then the machines
/// (agent-server and aso online, travel-laptop offline) and the merged
/// `sessions` and `questions` snapshots.
fn hub(hello: Value, sessions: Vec<Value>, questions: Vec<Value>) -> Hosts {
    let mut hosts = Hosts::new("agent-server", "aso.home");
    hosts.connected(0);
    let hello_command = sent(&mut hosts).remove(0);
    assert_eq!(hello_command["type"], "hello");
    let mut data =
        json!({"version": 1, "hostId": "agent-server", "serverInstanceId": "s", "features": []});
    data.as_object_mut()
        .unwrap()
        .extend(hello.as_object().cloned().unwrap_or_default());
    assert_eq!(
        hosts.receive(0, ok(&hello_command["id"], "hello", data)),
        [Event::HubOnline, Event::Changed]
    );
    let lists = sent(&mut hosts);
    let kinds: Vec<_> = lists.iter().map(|c| c["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["list_machines", "list_sessions", "list_questions"]);
    assert!(
        lists.iter().all(|c| c.get("hostId").is_none()),
        "the hub's merged lists"
    );
    let machines = json!({"machines": [
        {"hostId": "agent-server", "status": "online", "lastSeenAt": "2026-11-26T10:00:00.000Z", "home": "/home/osso"},
        // An older pi on aso reports no home.
        {"hostId": "aso", "status": "online", "lastSeenAt": "2026-11-26T10:00:00.000Z"},
        {"hostId": "travel-laptop", "status": "offline", "lastSeenAt": "2026-11-26T09:00:00.000Z"},
    ]});
    hosts.receive(0, ok(&lists[0]["id"], "list_machines", machines));
    hosts.receive(
        0,
        ok(
            &lists[1]["id"],
            "list_sessions",
            json!({"sessions": sessions, "revision": 5}),
        ),
    );
    hosts.receive(
        0,
        ok(
            &lists[2]["id"],
            "list_questions",
            json!({"questions": questions, "revision": 3}),
        ),
    );
    hosts
}

/// Attach `session_id` on machine `host` and running `runtime`, from
/// sequence 10.
fn attach(hosts: &mut Hosts, host: usize, session_id: &str, runtime: &str) -> Vec<Event> {
    hosts.attach(host, session_id).unwrap();
    let command = sent(hosts).remove(0);
    assert_eq!(command["type"], "attach_session");
    assert_eq!(command["hostId"], json!(hosts.list[host].host_id));
    hosts.receive(
        0,
        ok(
            &command["id"],
            "attach_session",
            json!({
            "session": session(session_id, "/p", Some(runtime)),
            "runtimeInstanceId": runtime, "firstSequence": 10, "mode": "control"}),
        ),
    )
}

#[test]
fn the_hub_lists_machines_hub_first_and_merged_entries_go_to_their_machine() {
    let hosts = hub(
        json!({}),
        vec![
            // Untagged: the hub's own.
            session("s1", "/srv", Some("r1")),
            on("aso", session("s1", "/home/osso/app", Some("r9"))),
            on("travel-laptop", session("t1", "/home/osso/trip", None)),
        ],
        vec![on(
            "travel-laptop",
            question("q1", "t1", "none", "2026-11-26T09:00:00Z"),
        )],
    );
    let machines: Vec<_> = hosts
        .list
        .iter()
        .map(|h| (h.host_id.as_str(), h.status.clone(), h.local))
        .collect();
    assert_eq!(
        machines,
        [
            ("agent-server", Status::Online, false),
            ("aso", Status::Online, true),
            (
                "travel-laptop",
                Status::Offline("not linked to the hub agent-server".into()),
                false
            ),
        ]
    );
    let cwds: Vec<Vec<&str>> = hosts
        .list
        .iter()
        .map(|h| h.sessions.iter().map(|s| s.cwd.as_str()).collect())
        .collect();
    assert_eq!(
        cwds,
        [
            vec!["/srv"],
            vec!["/home/osso/app"],
            vec!["/home/osso/trip"]
        ]
    );
    assert_eq!(hosts.inbox()[0].state, InboxState::Offline);
}

#[test]
fn session_commands_carry_the_host_id_and_responses_return_by_id() {
    let mut hosts = hub(
        json!({}),
        vec![
            session("s1", "/srv", Some("r1")),
            on("aso", session("s1", "/p", Some("r1"))),
        ],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    assert_eq!(
        hosts.session_rpc(aso, json!({"type": "get_state"})),
        Err("No session is open".into())
    );
    assert_eq!(
        attach(&mut hosts, aso, "s1", "r1"),
        [
            Event::Host(aso, HostEvent::Changed),
            Event::Host(
                aso,
                HostEvent::Attached {
                    session_id: "s1".into(),
                    read_only: false,
                    dialogs: Vec::new(),
                    history: Value::Null,
                    agents: Value::Null,
                }
            )
        ]
    );
    hosts
        .session_rpc(
            aso,
            json!({"type": "get_agent_messages", "id": "agent-messages:a1", "agentId": "a1"}),
        )
        .unwrap();
    let envelope = sent(&mut hosts).remove(0);
    assert_eq!(
        (
            &envelope["type"],
            &envelope["hostId"],
            &envelope["sessionId"],
            &envelope["runtimeInstanceId"],
            &envelope["command"]["id"]
        ),
        (
            &json!("session_rpc"),
            &json!("aso"),
            &json!("s1"),
            &json!("r1"),
            &json!("agent-messages:a1")
        )
    );
    let inner = json!({"type": "response", "id": "agent-messages:a1", "command": "get_agent_messages",
            "success": true, "data": {"messages": [{"role":"assistant", "content":[{"type":"text", "text":"café\nsecond line"}]}]}});
    let events = hosts.receive(
        0,
        on(
            "aso",
            ok(&envelope["id"], "session_rpc", json!({"response": inner})),
        ),
    );
    assert_eq!(events, [Event::Host(aso, HostEvent::Rpc(inner))]);
}

#[test]
fn events_go_to_the_machine_they_are_tagged_with_and_untagged_ones_to_the_hub() {
    let mut hosts = hub(
        json!({}),
        vec![
            session("s1", "/srv", Some("r1")),
            on("aso", session("s1", "/p", Some("r1"))),
        ],
        vec![],
    );
    let (hub_ix, aso) = (ix(&hosts, "agent-server"), ix(&hosts, "aso"));
    attach(&mut hosts, aso, "s1", "r1");
    let event = json!({"type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1",
            "sequence": 10, "event": {"type": "agent_start"}});
    // The same session id and runtime on the hub is another session.
    assert!(hosts.receive(0, event.clone()).is_empty());
    assert_eq!(
        hosts.receive(0, on("aso", event)),
        [Event::Host(
            aso,
            HostEvent::Rpc(json!({"type": "agent_start"}))
        )]
    );
    let mut renamed = session("s1", "/srv", Some("r1"));
    renamed["name"] = json!("Hub work");
    hosts.receive(
        0,
        json!({"type": "session_updated", "revision": 6, "session": renamed}),
    );
    assert_eq!(hosts.list[hub_ix].sessions[0].label(), "Hub work");
    assert_eq!(hosts.list[aso].sessions[0].label(), "Session s1");
    assert!(hosts.list[aso].attachment().is_some());
}

#[test]
fn an_invalid_host_tag_cannot_remove_the_hubs_session() {
    let mut hosts = hub(
        json!({}),
        vec![
            session("s1", "/hub", None),
            on("aso", session("s1", "/local", None)),
        ],
        vec![],
    );
    let hub_ix = ix(&hosts, "agent-server");
    let aso = ix(&hosts, "aso");
    let removal = json!({"type":"session_removed", "revision":6, "sessionId":"s1"});
    for tag in [Value::Null, json!(17), json!("")] {
        let mut malformed = removal.clone();
        malformed["hostId"] = tag;
        assert!(hosts.receive(0, malformed).is_empty());
        assert!(hosts.list[hub_ix].session("s1").is_some());
        assert!(hosts.list[aso].session("s1").is_some());
    }
    hosts.receive(0, removal);
    assert!(hosts.list[hub_ix].session("s1").is_none());
    assert!(hosts.list[aso].session("s1").is_some());
}

#[test]
fn a_refused_inner_command_reports_like_an_rpc_failure() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    hosts
        .session_rpc(aso, json!({"type": "new_session"}))
        .unwrap();
    let envelope = sent(&mut hosts).remove(0);
    let inner_id = envelope["command"]["id"].clone();
    assert!(inner_id.is_string(), "commands without an id get one");
    let events = hosts.receive(0, json!({"type": "response", "id": envelope["id"], "command": "session_rpc",
            "hostId": "aso", "success": false, "error": {"code": "identity_change", "message": "use start_session"}}));
    assert_eq!(
        events,
        [Event::Host(
            aso,
            HostEvent::Rpc(
                json!({"type": "response", "id": inner_id, "command": "new_session",
                "success": false, "error": "use start_session (identity_change)"})
            )
        )]
    );
}

#[test]
fn missing_worker_reply_reports_failure_to_the_original_request() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    hosts
        .session_rpc(
            aso,
            json!({"type":"get_agent_messages", "id":"child:2", "agentId":"helper"}),
        )
        .unwrap();
    let envelope = sent(&mut hosts).remove(0);
    let events = hosts.receive(0, json!({"type":"response", "command":"session_rpc", "id":envelope["id"], "hostId":"aso", "success":true, "data":{}}));
    assert_eq!(
        events,
        [Event::Host(
            aso,
            HostEvent::Rpc(
                json!({"type":"response", "command":"get_agent_messages", "id":"child:2", "success":false, "error":"session_rpc returned no response object"})
            )
        )]
    );
}

#[test]
fn only_the_attached_generation_reaches_the_view_in_sequence() {
    let mut hosts = hub(
        json!({}),
        vec![
            on("aso", session("s1", "/p", Some("r1"))),
            on("aso", session("s2", "/p", Some("r2"))),
        ],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    let event = |session: &str, runtime: &str, sequence: u64, text: &str| {
        on(
            "aso",
            json!({"type": "session_event", "sessionId": session, "runtimeInstanceId": runtime,
                "sequence": sequence, "event": {"type": "notice", "text": text}}),
        )
    };
    let mut seen = Vec::new();
    for message in [
        event("s1", "r1", 9, "in the snapshot"),
        event("s1", "r1", 10, "first"),
        event("s2", "r2", 11, "other session"),
        event("s1", "r0", 11, "old generation"),
        event("s1", "r1", 10, "duplicate"),
        event("s1", "r1", 11, "second"),
    ] {
        seen.extend(hosts.receive(0, message));
    }
    let texts: Vec<_> = seen
        .iter()
        .map(|e| match e {
            Event::Host(_, HostEvent::Rpc(v)) => v["text"].as_str().unwrap().to_owned(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(texts, ["first", "second"]);
}

#[test]
fn an_untyped_session_event_does_not_consume_its_sequence() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    let mut frame = on(
        "aso",
        json!({
            "type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1", "sequence": 10
        }),
    );
    for payload in [Value::Null, json!({"type":42})] {
        frame["event"] = payload;
        assert!(hosts.receive(0, frame.clone()).is_empty());
    }
    let notice = json!({"type":"notice", "text":"still attached"});
    frame["event"] = notice.clone();
    assert_eq!(
        hosts.receive(0, frame),
        [Event::Host(aso, HostEvent::Rpc(notice))]
    );
}

#[test]
fn the_attach_snapshot_s_pending_dialogs_come_with_attached() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    hosts.attach(aso, "s1").unwrap();
    let request = sent(&mut hosts).remove(0);
    let dialog = json!({"type": "extension_ui_request", "id": "d1", "method": "input",
            "title": "Ask secret", "secret": true});
    let events = hosts.receive(
        0,
        ok(
            &request["id"],
            "attach_session",
            json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1",
            "firstSequence": 10, "mode": "control", "snapshot": {"pending_dialogs": [dialog]}}),
        ),
    );
    assert_eq!(
        events,
        at(
            aso,
            vec![
                HostEvent::Changed,
                HostEvent::Attached {
                    session_id: "s1".into(),
                    read_only: false,
                    dialogs: vec![dialog],
                    history: Value::Null,
                    agents: Value::Null,
                },
            ]
        )
    );
}

#[test]
fn events_before_the_attach_response_are_kept_and_a_busy_controller_falls_back_to_observe() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    hosts.attach(aso, "s1").unwrap();
    let first = sent(&mut hosts).remove(0);
    let message = json!({"type": "response", "id": first["id"], "command": "attach_session", "success": false,
            "error": {"code": "controller_busy", "message": "another client controls it"}});
    let busy = hosts.receive(0, message);
    assert!(busy.is_empty());
    let retry = sent(&mut hosts).remove(0);
    assert_eq!(
        (&retry["mode"], &retry["hostId"]),
        (&json!("observe"), &json!("aso"))
    );
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1",
            "sequence": 10, "event": {"type": "agent_start"}}),
        ),
    );
    let events = hosts.receive(
        0,
        ok(
            &retry["id"],
            "attach_session",
            json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1",
            "firstSequence": 10, "mode": "observe"}),
        ),
    );
    assert_eq!(
        events,
        at(
            aso,
            vec![
                HostEvent::Changed,
                HostEvent::Attached {
                    session_id: "s1".into(),
                    read_only: true,
                    dialogs: Vec::new(),
                    history: Value::Null,
                    agents: Value::Null,
                },
                HostEvent::Rpc(json!({"type": "agent_start"})),
            ]
        )
    );
}

#[test]
fn a_rejected_observer_request_reports_the_error_without_another_attach() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    hosts.attach(machine, "s1").unwrap();
    for mode in ["control", "observe"] {
        let frames = sent(&mut hosts);
        assert_eq!(frames.len(), 1);
        let request = &frames[0];
        assert_eq!(request["mode"], mode);
        let response = json!({"type":"response", "id":request["id"], "command":"attach_session", "success":false,
                "error":{"code":"controller_busy", "message":"session busy"}});
        let events = hosts.receive(0, response);
        if mode == "control" {
            assert!(events.is_empty());
        } else {
            assert!(
                matches!(events.as_slice(), [Event::Host(host, HostEvent::Failed(reason))] if *host == machine && reason.contains("session busy"))
            );
        }
    }
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn a_worker_that_ended_while_away_ends_the_attachment_instead_of_failing() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    hosts.attach(aso, "s1").unwrap();
    let request = sent(&mut hosts).remove(0);
    let message = json!({"type": "response", "id": request["id"], "command": "attach_session", "success": false,
            "hostId": "aso", "error": {"code": "not_running", "message": "Session is not running"}});
    let events = hosts.receive(0, message);
    assert_eq!(
        events,
        at(
            aso,
            vec![HostEvent::AttachmentEnded {
                session_id: "s1".into()
            }]
        )
    );
}

#[test]
fn delete_removes_an_ended_session_on_its_machine_and_refuses_a_running_one() {
    let mut ended = session("old", "/p", None);
    ended["status"] = json!("ended");
    let mut hosts = hub(
        json!({}),
        vec![
            on("aso", ended),
            on("aso", session("live", "/p", Some("r1"))),
        ],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    assert_eq!(
        hosts.delete_session(aso, "live"),
        Err("Stop the session before you delete it".to_owned())
    );
    hosts.delete_session(aso, "old").unwrap();
    let command = sent(&mut hosts).remove(0);
    assert_eq!(
        (&command["type"], &command["hostId"], &command["sessionId"]),
        (&json!("delete_session"), &json!("aso"), &json!("old"))
    );
    let events = hosts.receive(
        0,
        on(
            "aso",
            ok(
                &command["id"],
                "delete_session",
                json!({"sessionId": "old"}),
            ),
        ),
    );
    assert_eq!(events, [Event::Host(aso, HostEvent::Changed)]);
    assert!(hosts.list[aso].session("old").is_none());
    assert!(hosts.list[aso].session("live").is_some());
}

#[test]
fn rename_names_a_session_and_archive_removes_an_ended_one() {
    let mut ended = session("old", "/p", None);
    ended["status"] = json!("ended");
    let mut hosts = hub(json!({}), vec![on("aso", ended)], vec![]);
    let aso = ix(&hosts, "aso");
    hosts.rename_session(aso, "old", " Footer fix ").unwrap();
    let command = sent(&mut hosts).remove(0);
    assert_eq!(
        (&command["type"], &command["sessionId"], &command["name"]),
        (
            &json!("rename_session"),
            &json!("old"),
            &json!("Footer fix")
        )
    );
    hosts.receive(
        0,
        on(
            "aso",
            ok(
                &command["id"],
                "rename_session",
                json!({"sessionId": "old", "name": "Footer fix"}),
            ),
        ),
    );
    assert_eq!(
        hosts.list[aso].session("old").unwrap().name.as_deref(),
        Some("Footer fix")
    );
    hosts.archive_session(aso, "old").unwrap();
    let command = sent(&mut hosts).remove(0);
    assert_eq!(command["type"], "archive_session");
    hosts.receive(
        0,
        on(
            "aso",
            ok(
                &command["id"],
                "archive_session",
                json!({"sessionId": "old"}),
            ),
        ),
    );
    assert!(hosts.list[aso].session("old").is_none());
}

#[test]
fn archived_sessions_are_listed_per_online_machine_and_restored_into_the_list() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let (aso, laptop) = (ix(&hosts, "aso"), ix(&hosts, "travel-laptop"));
    hosts.list_archived_sessions().unwrap();
    let commands = sent(&mut hosts);
    let targets: Vec<_> = commands
        .iter()
        .map(|c| (c["type"].as_str().unwrap(), c["hostId"].as_str().unwrap()))
        .collect();
    // travel-laptop is offline: it is not asked.
    assert_eq!(
        targets,
        [
            ("list_archived_sessions", "agent-server"),
            ("list_archived_sessions", "aso")
        ]
    );
    let mut old = session("old", "/p", None);
    old["status"] = json!("ended");
    old["owner"] = json!("external");
    old["firstMessage"] = json!("fix the footer");
    let events = hosts.receive(
        0,
        on(
            "aso",
            ok(
                &commands[1]["id"],
                "list_archived_sessions",
                json!({"sessions": [old.clone()]}),
            ),
        ),
    );
    assert_eq!(events, [Event::Host(aso, HostEvent::Changed)]);
    let archived: Vec<_> = hosts.list[aso].archived.iter().map(|s| s.label()).collect();
    assert_eq!(archived, ["fix the footer"]);
    assert!(
        hosts.list[aso].session("old").is_none(),
        "not an active session"
    );

    assert!(hosts.unarchive_session(aso, "other", false).is_err());
    assert!(hosts.unarchive_session(laptop, "old", false).is_err());
    hosts.unarchive_session(aso, "old", true).unwrap();
    let command = sent(&mut hosts).remove(0);
    assert_eq!(
        command,
        json!({"type": "unarchive_session", "sessionId": "old", "id": command["id"], "hostId": "aso"})
    );
    let events = hosts.receive(
        0,
        on(
            "aso",
            ok(&command["id"], "unarchive_session", json!({"session": old})),
        ),
    );
    assert_eq!(
        events,
        [
            Event::Host(aso, HostEvent::Changed),
            Event::Host(
                aso,
                HostEvent::Unarchived {
                    session_id: "old".into(),
                    open: true
                }
            ),
        ]
    );
    assert!(hosts.list[aso].archived.is_empty());
    let restored = hosts.list[aso].session("old").unwrap();
    assert!(!restored.running && !restored.is_live());

    // A refused restore is a notice; nothing changes.
    hosts.list[aso].archived = vec![
        SessionSummary::from_value(&json!(
            {"sessionId": "gone", "cwd": "/p", "status": "ended"}))
        .unwrap(),
    ];
    hosts.unarchive_session(aso, "gone", false).unwrap();
    let command = sent(&mut hosts).remove(0);
    let refused = json!({"type": "response", "id": command["id"], "command": "unarchive_session",
            "success": false, "error": {"code": "not_found", "message": "No archived session has this ID"}});
    assert_eq!(
        hosts.receive(0, refused),
        [Event::Host(
            aso,
            HostEvent::Failed(
                "Could not restore the session on aso: No archived session has this ID (not_found)"
                    .into()
            )
        )]
    );
    assert_eq!(hosts.list[aso].archived.len(), 1);
}

#[test]
fn a_refused_start_is_a_start_failure_of_its_machine() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let aso = ix(&hosts, "aso");
    hosts.start_session(aso, "/nope", None).unwrap();
    let command = sent(&mut hosts).remove(0);
    let refused = json!({"type": "response", "id": command["id"], "command": "start_session",
            "success": false, "error": {"code": "not_found", "message": "No such directory"}});
    assert_eq!(
        hosts.receive(0, refused),
        [Event::Host(
            aso,
            HostEvent::StartFailed(
                "Could not start a session on aso: No such directory (not_found)".into()
            )
        )]
    );
}

#[test]
fn a_prompt_the_hub_lost_the_attachment_for_is_resent_after_reattaching() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    let prompt = json!({"type": "prompt", "message": "much better"});
    hosts.session_rpc(aso, prompt.clone()).unwrap();
    let rpc = sent(&mut hosts).remove(0);
    // The hub restarted and no longer has this client attached.
    let events = hosts.receive(0, json!({"type": "response", "id": rpc["id"], "command": "session_rpc",
            "success": false, "error": {"code": "not_attached", "message": "Attach to the session first"}}));
    assert!(events.is_empty(), "no failure is reported: {events:?}");
    let reattach = sent(&mut hosts).remove(0);
    assert_eq!(reattach["type"], "attach_session");
    // A command typed while it reattaches waits too.
    hosts
        .session_rpc(aso, json!({"type": "get_state"}))
        .unwrap();
    assert!(sent(&mut hosts).is_empty());
    hosts.receive(0, ok(&reattach["id"], "attach_session", json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1", "firstSequence": 0, "mode": "control"})));
    let resent = sent(&mut hosts);
    let inner: Vec<_> = resent
        .iter()
        .map(|c| (&c["type"], &c["command"]["type"], &c["command"]["message"]))
        .collect();
    assert_eq!(
        inner,
        [
            (
                &json!("session_rpc"),
                &json!("prompt"),
                &json!("much better")
            ),
            (&json!("session_rpc"), &json!("get_state"), &Value::Null),
        ]
    );
}

#[test]
fn incomplete_session_events_do_not_hide_valid_updates_at_the_same_revision() {
    for incomplete in [
        json!({"type":"session_updated", "revision":6, "session":{"cwd":"/bad"}}),
        json!({"type":"session_removed", "revision":6}),
    ] {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let aso = ix(&hosts, "aso");
        hosts.receive(0, on("aso", incomplete));
        hosts.receive(0, on("aso", json!({"type":"session_updated", "revision":6, "session":session("s1", "/project", None)})));
        assert_eq!(
            hosts.list[aso].session("s1").map(|s| s.cwd.as_str()),
            Some("/project")
        );
    }
}

#[test]
fn an_incomplete_question_does_not_hide_a_valid_question_at_the_same_revision() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"question_updated", "revision":4, "question":{"questionId":"q1"}}),
        ),
    );
    let request = question("q1", "s1", "none", "2026-11-26T10:00:00Z");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"question_updated", "revision":4, "question":request}),
        ),
    );
    let inbox = hosts.inbox();
    assert_eq!(
        inbox
            .iter()
            .map(|row| row.question_id.as_str())
            .collect::<Vec<_>>(),
        ["q1"]
    );
}

#[test]
fn stop_targets_only_the_listed_server_worker() {
    let mut terminal = session("terminal", "/p", Some("external-runtime"));
    terminal["owner"] = json!("external");
    let mut hosts = hub(
        json!({}),
        vec![
            on("aso", terminal),
            on("aso", session("saved", "/p", None)),
            on("aso", session("live", "/p", Some("worker-2"))),
        ],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    for id in ["terminal", "saved"] {
        assert!(hosts.stop_session(aso, id).is_err());
    }
    assert!(sent(&mut hosts).is_empty());
    hosts.stop_session(aso, "live").unwrap();
    let frames = sent(&mut hosts);
    let [stop] = frames.as_slice() else {
        panic!("expected one stop request: {frames:?}")
    };
    assert_eq!(stop["type"], "stop_session");
    assert_eq!(stop["hostId"], "aso");
    assert_eq!(stop["sessionId"], "live");
    assert_eq!(stop["runtimeInstanceId"], "worker-2");
}

#[test]
fn a_stopped_worker_ends_the_attachment_and_a_new_generation_reattaches() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    let updated = |revision: u64, runtime: Option<&str>| {
        on(
            "aso",
            json!({"type": "session_updated", "revision": revision, "session": session("s1", "/p", runtime)}),
        )
    };
    let resumed = hosts.receive(0, updated(6, Some("r2")));
    assert_eq!(resumed, [Event::Host(aso, HostEvent::Changed)]);
    let again = sent(&mut hosts).remove(0);
    assert_eq!(
        (&again["type"], &again["hostId"], &again["sessionId"]),
        (&json!("attach_session"), &json!("aso"), &json!("s1"))
    );
    hosts.receive(0, ok(&again["id"], "attach_session", json!({
            "session": session("s1", "/p", Some("r2")), "runtimeInstanceId": "r2", "firstSequence": 0, "mode": "control"})));
    assert_eq!(
        hosts.list[aso].attachment().unwrap().runtime_instance_id,
        "r2"
    );
    // A stale revision changes nothing.
    assert!(hosts.receive(0, updated(6, None)).is_empty());
    let ended = hosts.receive(0, updated(7, None));
    assert_eq!(
        ended,
        at(
            aso,
            vec![
                HostEvent::Changed,
                HostEvent::AttachmentEnded {
                    session_id: "s1".into()
                }
            ]
        )
    );
    assert!(hosts.list[aso].attachment().is_none());
    assert!(!hosts.list[aso].session("s1").unwrap().is_live());
}

#[test]
fn start_response_and_update_for_the_same_transcript_keep_one_sidebar_session() {
    let summary = |id| {
        let mut row = session(id, "/p", Some("runtime"));
        row["sessionPath"] = json!("/sessions/actual.jsonl");
        row
    };
    for update_first in [false, true] {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let aso = ix(&hosts, "aso");
        hosts.start_session(aso, "/p", None).unwrap();
        let start = sent(&mut hosts).remove(0);
        assert_eq!(
            (&start["type"], &start["hostId"]),
            (&json!("start_session"), &json!("aso"))
        );
        let reply = ok(
            &start["id"],
            "start_session",
            json!({"session":summary("reserved-id")}),
        );
        let update = on(
            "aso",
            json!({"type":"session_updated", "revision":1, "session":summary("actual-id")}),
        );
        let frames = if update_first {
            [update, reply]
        } else {
            [reply, update]
        };
        let events: Vec<_> = frames
            .into_iter()
            .flat_map(|frame| hosts.receive(0, frame))
            .collect();
        assert!(events.contains(&Event::Host(
            aso,
            HostEvent::Started {
                session_id: "reserved-id".into()
            }
        )));
        assert_eq!(hosts.list[aso].sessions.len(), 1);
        assert_eq!(
            hosts.list[aso].sessions[0].session_id, "reserved-id",
            "update_first={update_first}"
        );
    }
}

#[test]
fn invalid_machine_status_does_not_disconnect_an_attached_session() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    for machine in [
        json!({"hostId":"aso"}),
        json!({"hostId":"aso", "status":"unrecognized"}),
    ] {
        hosts.receive(0, json!({"type":"machine_updated", "machine":machine}));
        assert!(hosts.list[aso].is_online());
        assert_eq!(
            hosts.list[aso].attachment().map(|a| a.session_id.as_str()),
            Some("s1")
        );
    }
    hosts.session_rpc(aso, json!({"type":"get_state"})).unwrap();
    let commands = sent(&mut hosts);
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0]["runtimeInstanceId"], "r1");
}

#[test]
fn a_spoke_going_offline_keeps_its_stale_lists_and_reopens_when_it_is_back() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![
            on("aso", question("q1", "s1", "none", "2026-11-26T10:00:00Z")),
            question("q2", "h1", "none", "2026-11-26T10:01:00Z"),
        ],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    let events = hosts.receive(0, json!({"type": "machine_updated",
            "machine": {"hostId": "aso", "status": "offline", "lastSeenAt": "2026-11-26T10:30:00.000Z"}}));
    assert_eq!(
        events,
        [
            Event::Host(
                aso,
                HostEvent::Offline {
                    attached: Some("s1".into())
                }
            ),
            Event::Changed
        ]
    );
    let host = &hosts.list[aso];
    assert_eq!(host.sessions.len(), 1, "the stale list stays");
    assert!(host.attachment().is_none());
    assert_eq!(host.last_seen_at, Some(1_795_689_000));
    let states: Vec<_> = hosts
        .inbox()
        .into_iter()
        .map(|i| (i.host_id, i.state))
        .collect();
    assert_eq!(
        states,
        [
            ("aso".into(), InboxState::Offline),
            ("agent-server".into(), InboxState::Waiting)
        ]
    );
    assert_eq!(
        hosts.attach(aso, "s1"),
        Err("aso is offline: not linked to the hub agent-server".into())
    );
    assert!(sent(&mut hosts).is_empty());

    let events = hosts.receive(0, json!({"type": "machine_updated",
            "machine": {"hostId": "aso", "status": "online", "lastSeenAt": "2026-11-26T10:40:00.000Z"}}));
    assert_eq!(
        events,
        [Event::Host(aso, HostEvent::Online), Event::Changed]
    );
    let lists = sent(&mut hosts);
    let kinds: Vec<_> = lists
        .iter()
        .map(|c| (c["type"].as_str().unwrap(), c["hostId"].as_str().unwrap()))
        .collect();
    assert_eq!(kinds, [("list_sessions", "aso"), ("list_questions", "aso")]);
    hosts.receive(0, ok(
            &lists[0]["id"],
            "list_sessions",
            json!({"sessions": [session("s1", "/p", Some("r2")), session("s3", "/p", None)], "revision": 40}),
        ));
    hosts.receive(
        0,
        ok(
            &lists[1]["id"],
            "list_questions",
            json!({"questions": [], "revision": 41}),
        ),
    );
    assert_eq!(hosts.list[aso].sessions.len(), 2);
    assert_eq!(hosts.inbox().len(), 1);
}

#[test]
fn losing_the_hub_makes_every_machine_unreachable_and_keeps_their_lists() {
    let mut hosts = hub(
        json!({"questionStoreHost": "agent-server"}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![question("q1", "h1", "escalated", "2026-11-26T10:00:00Z")],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    assert_eq!(
        hosts.disconnected(0, "ssh: connection reset".into()),
        Some((aso, "s1".into()))
    );
    assert_eq!(
        hosts.accounts[0].status,
        Status::Offline("ssh: connection reset".into())
    );
    assert!(hosts.list.iter().all(|h| h.status == Status::Unknown));
    assert_eq!(hosts.list[aso].sessions.len(), 1);
    // One error, the hub's: not one per machine or question store.
    assert!(!hosts.question_store_offline());
    assert_eq!(hosts.inbox_count(), 1);
    assert_eq!(hosts.inbox()[0].state, InboxState::Offline);
    assert_eq!(
        hosts.start_session(aso, "/p", None),
        Err("The hub agent-server is unreachable: ssh: connection reset".into())
    );
    hosts.connected(0);
    let hello: Vec<_> = sent(&mut hosts)
        .into_iter()
        .map(|c| c["type"].clone())
        .collect();
    assert_eq!(hello, [json!("hello")]);
}

#[test]
fn the_inbox_merges_machines_by_host_and_question_id_and_shows_only_questions_for_the_user() {
    let mut hosts = hub(
        json!({}),
        vec![on(
            "aso",
            json!({"sessionId": "s1", "name": "Sidebar work", "cwd": "/p", "owner": "server", "runtimeInstanceId": "r1"}),
        )],
        vec![
            on("aso", question("q1", "s1", "none", "2026-11-26T10:05:00Z")),
            on(
                "aso",
                question("q2", "s1", "parent", "2026-11-26T10:00:00Z"),
            ),
            on(
                "aso",
                question("q3", "s1", "supervisor", "2026-11-26T10:00:00Z"),
            ),
            // The same question id on another machine is another question.
            question("q1", "s9abcdef0", "escalated", "2026-11-26T10:01:00Z"),
        ],
    );
    assert_eq!(hosts.inbox_count(), 2);
    let rows: Vec<_> = hosts
        .inbox()
        .into_iter()
        .map(|i| (i.host_id, i.question_id, i.session, i.state))
        .collect();
    assert_eq!(
        rows,
        [
            (
                "agent-server".into(),
                "q1".into(),
                "Session s9abcdef".into(),
                InboxState::Escalated
            ),
            (
                "aso".into(),
                "q1".into(),
                "Sidebar work".into(),
                InboxState::Waiting
            ),
        ]
    );
    // A parent-reviewed question escalated later joins the inbox; an
    // answered one leaves it.
    let escalated = question("q2", "s1", "escalated", "2026-11-26T10:00:00Z");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type": "question_updated", "revision": 4, "question": escalated}),
        ),
    );
    assert_eq!(hosts.inbox_count(), 3);
    let mut answered = question("q1", "s9abcdef0", "escalated", "2026-11-26T10:01:00Z");
    answered["state"] = json!("answered");
    hosts.receive(
        0,
        json!({"type": "question_updated", "revision": 5, "question": answered}),
    );
    assert_eq!(hosts.inbox_count(), 2);
    let ids: Vec<_> = hosts
        .inbox()
        .into_iter()
        .map(|i| (i.host_id, i.question_id))
        .collect();
    assert_eq!(
        ids,
        [("aso".into(), "q2".into()), ("aso".into(), "q1".into())]
    );
}

#[test]
fn listed_questions_decode_the_same_choices_as_live_dialogs_with_their_own_id() {
    let questions = json!([{"question":"Targets?", "header":"Build", "multiSelect":true,
            "options":[{"label":"Linux", "description":"x86"}, {"label":"Mac"}]}, {"question":"Notes?"}]);
    let listed = QuestionSummary::from_value(
        &json!({"questionId":"s1:dialog", "questions":questions, "toolCallId":"tool-7"}),
    )
    .unwrap()
    .request;
    let live = QuestionsRequest::from_event(
        &json!({"id":"dialog", "questions":questions, "toolCallId":"tool-7"}),
    )
    .unwrap();
    assert_eq!(listed.id, "s1:dialog");
    assert_eq!(live.id, "dialog");
    assert_eq!(listed.questions, live.questions);
    assert_eq!(listed.tool_call_id.as_deref(), Some("tool-7"));
}

#[test]
fn inbox_and_session_questions_keep_creation_order_within_one_second() {
    let mut later = question("a-later", "s1", "none", "");
    later["createdAt"] = json!(1002);
    let earlier = question("z-earlier", "s1", "none", "1970-01-01T00:00:01.001Z");
    let hosts = hub(
        json!({}),
        vec![],
        vec![on("aso", later), on("aso", earlier)],
    );
    let items = hosts.inbox();
    assert_eq!(
        items
            .iter()
            .map(|item| item.question_id.as_str())
            .collect::<Vec<_>>(),
        ["z-earlier", "a-later"]
    );
    assert_eq!(
        hosts
            .session_question(items[0].host, "s1", None)
            .unwrap()
            .id(),
        "z-earlier"
    );
}

#[test]
fn a_session_shows_its_own_pending_question_asked_before_the_client_attached() {
    // With a Supervisor configured, pi lists the session's dialog with
    // review "supervisor" until the Supervisor escalates it: the
    // session's own client still shows it (it showed nothing before).
    let call = |mut q: Value, tool_call_id: &str| {
        q["toolCallId"] = json!(tool_call_id);
        q
    };
    let mut child = question("q-child", "s1", "parent", "2026-11-26T09:00:00Z");
    child["agentId"] = json!("agent_1");
    let hosts = hub(
        json!({}),
        vec![on(
            "aso",
            json!({"sessionId": "s1", "name": "Android", "cwd": "/p", "owner": "server", "runtimeInstanceId": "r1"}),
        )],
        vec![
            on(
                "aso",
                call(
                    question("s1:late", "s1", "escalated", "2026-11-26T10:05:00Z"),
                    "call-late",
                ),
            ),
            on(
                "aso",
                call(
                    question("s1:first", "s1", "supervisor", "2026-11-26T10:00:00Z"),
                    "call-first",
                ),
            ),
            on("aso", child),
            on(
                "aso",
                question("q-other", "s2", "none", "2026-11-26T09:00:00Z"),
            ),
        ],
    );
    let aso = hosts.list.iter().position(|h| h.host_id == "aso").unwrap();
    assert_eq!(
        hosts.session_question(aso, "s1", None).map(|q| q.id()),
        Some("s1:first")
    );
    assert_eq!(
        hosts.session_question(aso, "s3", None).map(|q| q.id()),
        None
    );
    // The transcript's "Asking" row finds its call's question.
    assert_eq!(
        hosts
            .session_question_of_call(aso, "s1", "call-late")
            .map(|q| q.id()),
        Some("s1:late")
    );
    assert_eq!(
        hosts
            .session_question_of_call(aso, "s1", "call-gone")
            .map(|q| q.id()),
        None
    );
    // The inbox still leaves out the one the Supervisor reviews.
    assert_eq!(hosts.inbox_question(aso, "s1:first"), None);
    let inbox: Vec<_> = hosts.inbox().into_iter().map(|q| q.question_id).collect();
    assert_eq!(inbox, ["q-other", "s1:late"]);
}

#[test]
fn an_escalated_question_names_its_session_and_machine_from_another_machine() {
    let hosts = hub(
        json!({"questionStoreHost": "agent-server"}),
        vec![on(
            "aso",
            json!({"sessionId": "s1", "name": "Sidebar work", "cwd": "/p", "owner": "server", "runtimeInstanceId": "r1"}),
        )],
        // Stored on the hub (agent-server), asked by aso's session.
        vec![question("q1", "s1", "escalated", "2026-11-26T10:00:00Z")],
    );
    let item = &hosts.inbox()[0];
    assert_eq!(
        (item.host_id.as_str(), item.session.as_str()),
        ("aso", "Sidebar work")
    );
    // The answer still goes to the machine that stores the question.
    assert_eq!(hosts.list[item.host].host_id, "agent-server");
    assert_eq!(hosts.inbox_question(item.host, "q1").as_ref(), Some(item));
    let other = hosts
        .list
        .iter()
        .position(|host| host.host_id == "aso")
        .unwrap();
    assert_eq!(hosts.inbox_question(other, "q1"), None);
}

#[test]
fn escalated_questions_are_unavailable_while_the_question_store_machine_is_offline() {
    let mut hosts = hub(
        json!({"questionStoreHost": "aso"}),
        vec![],
        vec![question("q1", "s1", "escalated", "2026-11-26T10:00:00Z")],
    );
    assert_eq!(
        hosts.accounts[0].question_store_host.as_deref(),
        Some("aso")
    );
    assert_eq!(hosts.inbox()[0].state, InboxState::Escalated);
    hosts.receive(
        0,
        json!({"type": "machine_updated", "machine": {"hostId": "aso", "status": "offline"}}),
    );
    assert!(hosts.question_store_offline());
    assert_eq!(hosts.inbox()[0].state, InboxState::Unavailable);
}

#[test]
fn malformed_hub_lists_keep_cached_inventory_but_empty_arrays_clear_it() {
    let mut hosts = hub(
        json!({}),
        vec![session("s1", "/project", None)],
        vec![question("q1", "s1", "none", "2026-11-26T10:00:00Z")],
    );
    for valid in [false, true] {
        hosts.disconnected(0, "reconnecting".into());
        hosts.connected(0);
        let hello = sent(&mut hosts).remove(0);
        hosts.receive(
            0,
            ok(
                &hello["id"],
                "hello",
                json!({"version":1,"hostId":"agent-server"}),
            ),
        );
        let lists = sent(&mut hosts);
        let sessions = if valid {
            json!({"sessions":[]})
        } else {
            json!({})
        };
        let questions = if valid {
            json!({"questions":[]})
        } else {
            json!({"questions":{}})
        };
        let events = hosts.receive(0, ok(&lists[1]["id"], "list_sessions", sessions));
        hosts.receive(0, ok(&lists[2]["id"], "list_questions", questions));
        assert_eq!(hosts.list[0].session("s1").is_none(), valid);
        assert_eq!(hosts.question(0, "q1").is_none(), valid);
        assert_eq!(hosts.question_error().is_none(), valid);
        assert_eq!(events.iter().any(|e| matches!(e, Event::Failed(_))), !valid);
    }
}

#[test]
fn a_question_list_error_is_kept_for_the_inbox() {
    let mut hosts = Hosts::new("agent-server", "aso");
    hosts.connected(0);
    let hello = sent(&mut hosts).remove(0);
    hosts.receive(
        0,
        ok(
            &hello["id"],
            "hello",
            json!({"version": 1, "hostId": "agent-server"}),
        ),
    );
    let lists = sent(&mut hosts);
    let events = hosts.receive(
        0,
        json!({
            "type": "response", "id": lists[2]["id"], "command": "list_questions",
            "success": false, "error": {"code": "store_offline", "message": "store is offline"}
        }),
    );
    assert_eq!(events, [Event::Changed]);
    assert_eq!(
        hosts.accounts[0].question_error.as_deref(),
        Some("store is offline (store_offline)")
    );
}

#[test]
fn a_question_accepts_a_retry_after_rejection_but_not_while_sending() {
    let pending = question("q7", "s1", "none", "2026-11-26T10:00:00Z");
    let mut hosts = hub(
        json!({}),
        vec![],
        vec![on("aso", pending.clone()), on("agent-server", pending)],
    );
    let aso = ix(&hosts, "aso");
    let hub = ix(&hosts, "agent-server");
    let answer = |value| Map::from_iter([("q7?".to_owned(), json!(value))]);
    hosts.answer(aso, "q7", answer("first")).unwrap();
    let first = sent(&mut hosts).remove(0);
    assert!(hosts.answer(aso, "q7", answer("second")).is_err());
    assert!(
        sent(&mut hosts).is_empty(),
        "a second answer must not leave the client"
    );
    hosts.answer(hub, "q7", answer("independent")).unwrap();
    assert_eq!(
        sent(&mut hosts).len(),
        1,
        "another machine can use the same question ID"
    );
    hosts.receive(
        0,
        json!({"type":"response", "id":first["id"], "command":"answer_question", "success":false,
            "error":{"code":"invalid_answer", "message":"Choose an option"}}),
    );
    hosts.answer(aso, "q7", answer("yes")).unwrap();
    let retry = sent(&mut hosts);
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0]["answers"], json!({"q7?":"yes"}));
    assert_eq!(retry[0]["hostId"], "aso");
}

#[test]
fn an_answer_receipt_does_not_clear_a_matching_question_on_another_machine() {
    let question = question("q7", "s1", "none", "2026-11-26T10:00:00Z");
    let mut hosts = hub(
        json!({}),
        vec![],
        vec![
            on("aso", question.clone()),
            on("agent-server", question.clone()),
        ],
    );
    let first = ix(&hosts, "aso");
    let second = ix(&hosts, "agent-server");
    let mut requests = Vec::new();
    for machine in [first, second] {
        hosts
            .answer(
                machine,
                "q7",
                Map::from_iter([("q7?".into(), json!("yes"))]),
            )
            .unwrap();
        requests.extend(sent(&mut hosts));
    }
    assert_eq!(requests.len(), 2);
    let mut resolved = question;
    resolved["state"] = json!("answered");
    let events = hosts.receive(
        0,
        ok(
            &requests[0]["id"],
            "answer_question",
            json!({"question":resolved}),
        ),
    );
    assert_eq!(
        events,
        at(
            first,
            vec![
                HostEvent::Changed,
                HostEvent::Answered {
                    question_id: "q7".into(),
                    delivery: "accepted".into()
                }
            ]
        )
    );
    let inbox = hosts.inbox();
    assert_eq!(inbox.len(), 1);
    assert_eq!(
        (
            inbox[0].host,
            inbox[0].question_id.as_str(),
            &inbox[0].state
        ),
        (second, "q7", &InboxState::Sending)
    );
}

#[test]
fn answers_go_to_the_origin_machine_without_attaching() {
    let mut hosts = hub(
        json!({}),
        vec![],
        vec![on(
            "aso",
            question("q7", "s1", "none", "2026-11-26T10:00:00Z"),
        )],
    );
    let aso = ix(&hosts, "aso");
    let mut answers = Map::new();
    answers.insert("q7?".into(), json!("yes"));
    hosts.answer(aso, "q7", answers).unwrap();
    let command = sent(&mut hosts).remove(0);
    assert_eq!(
        (&command["type"], &command["hostId"], &command["answers"]),
        (
            &json!("answer_question"),
            &json!("aso"),
            &json!({"q7?": "yes"})
        )
    );
    assert!(hosts.list[aso].attachment().is_none());
    assert_eq!(hosts.inbox()[0].state, InboxState::Sending);
    let mut answered = question("q7", "s1", "none", "2026-11-26T10:00:00Z");
    answered["state"] = json!("answered");
    let events = hosts.receive(
        0,
        ok(
            &command["id"],
            "answer_question",
            json!({"question": answered, "delivery": "delivered"}),
        ),
    );
    assert_eq!(
        events[1],
        Event::Host(
            aso,
            HostEvent::Answered {
                question_id: "q7".into(),
                delivery: "delivered".into()
            }
        )
    );
    assert!(hosts.inbox().is_empty());
}

/// Account `account` says hello as `hub_id` and lists its machines and sessions.
fn link_account(hosts: &mut Hosts, account: usize, hub_id: &str, machines: Value, sessions: Value) {
    hosts.connected(account);
    let hello = hosts.take_outbox(account).remove(0);
    let data = json!({"version": 1, "hostId": hub_id, "serverInstanceId": "s", "features": []});
    hosts.receive(account, ok(&hello["id"], "hello", data));
    let lists = hosts.take_outbox(account);
    hosts.receive(
        account,
        ok(
            &lists[0]["id"],
            "list_machines",
            json!({"machines": machines}),
        ),
    );
    let sessions = json!({"sessions": sessions, "revision": 1});
    hosts.receive(account, ok(&lists[1]["id"], "list_sessions", sessions));
    hosts.receive(
        account,
        ok(&lists[2]["id"], "list_questions", json!({"questions": []})),
    );
}

#[test]
fn two_accounts_on_one_machine_keep_their_machines_sessions_and_commands_apart() {
    // From aso: the user's hub agent-server, and Allison's account on it.
    let mut hosts = Hosts::new("agent-server", "aso.home");
    let allison = hosts.add_account("allison@agent-server");
    let online =
        |id: &str| json!({"hostId": id, "status": "online", "lastSeenAt": "2026-11-30T10:00:00Z"});
    link_account(
        &mut hosts,
        0,
        "agent-server",
        json!([online("agent-server"), online("aso")]),
        json!([session("mine", "/home/osso/p", Some("r1"))]),
    );
    link_account(
        &mut hosts,
        allison,
        "agent-server",
        json!([online("agent-server")]),
        json!([session("hers", "/home/allison/p", Some("r2"))]),
    );
    let names: Vec<_> = hosts
        .list
        .iter()
        .map(|h| (h.account, h.label.as_str(), h.local))
        .collect();
    assert_eq!(
        names,
        [
            (0, "agent-server", false),
            (0, "aso", true),
            (1, "agent-server (allison)", false)
        ]
    );
    let ids: Vec<_> = hosts
        .list
        .iter()
        .map(|h| {
            h.sessions
                .iter()
                .map(|s| s.session_id.as_str())
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(ids, [vec!["mine"], vec![], vec!["hers"]]);
    // Shown: this computer, then the user's hub, then Allison's.
    assert_eq!(shown_order(&hosts.list), [1, 0, 2]);
    assert!(hosts.is_hub(0) && hosts.is_hub(2) && !hosts.is_hub(1));

    // A command for Allison's machine goes only to her hub.
    hosts.attach(2, "hers").unwrap();
    assert!(hosts.take_outbox(0).is_empty());
    let attach = hosts.take_outbox(allison).remove(0);
    assert_eq!(
        (attach["type"].as_str(), attach["hostId"].as_str()),
        (Some("attach_session"), Some("agent-server"))
    );
    // The same response id on the user's hub is not hers.
    let attached = json!({"session": session("hers", "/home/allison/p", Some("r2")),
            "runtimeInstanceId": "r2", "firstSequence": 1, "mode": "control"});
    assert!(
        hosts
            .receive(0, ok(&attach["id"], "attach_session", attached.clone()))
            .is_empty()
    );
    assert!(hosts.list[2].attachment().is_none());
    hosts.receive(allison, ok(&attach["id"], "attach_session", attached));
    assert!(hosts.list[2].attachment().is_some());

    // A new snapshot of the user's sessions (a reconnect) leaves Allison's alone.
    let machines = json!([online("agent-server"), online("aso")]);
    link_account(&mut hosts, 0, "agent-server", machines, json!([]));
    assert!(hosts.list[0].sessions.is_empty());
    assert_eq!(hosts.list[2].sessions.len(), 1);
    assert!(hosts.list[2].attachment().is_some());

    // Her hub going down leaves the user's machines online.
    hosts.disconnected(allison, "ssh: connection refused".into());
    assert!(hosts.accounts[0].is_online() && hosts.list[0].is_online());
    assert_eq!(hosts.list[2].status, Status::Unknown);
    assert_eq!(hosts.require_hub(0), Ok(()));
    assert!(
        hosts
            .attach(2, "hers")
            .unwrap_err()
            .contains("allison@agent-server")
    );
}

#[test]
fn a_machine_reported_later_is_added_after_the_others() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    hosts.receive(
        0,
        json!({"type": "machine_updated", "machine": {"hostId": "build-box", "status": "online"}}),
    );
    let ids: Vec<_> = hosts.list.iter().map(|h| h.host_id.as_str()).collect();
    assert_eq!(ids, ["agent-server", "aso", "travel-laptop", "build-box"]);
    assert!(hosts.list[3].is_online());
}

#[test]
fn each_machine_keeps_the_home_the_hub_reports_and_none_from_an_older_pi() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let aso = ix(&hosts, "aso");
    assert_eq!(hosts.list[0].home.as_deref(), Some("/home/osso"));
    assert_eq!(hosts.list[aso].home, None);
    // aso's pi is updated: its next link reports its home.
    hosts.receive(
        0,
        json!({"type": "machine_updated",
            "machine": {"hostId": "aso", "status": "online", "home": "/home/ana"}}),
    );
    assert_eq!(hosts.list[aso].home.as_deref(), Some("/home/ana"));
    hosts.receive(
        0,
        json!({"type": "machine_updated",
            "machine": {"hostId": "build-box", "status": "online", "home": "/Users/ci"}}),
    );
    let build = ix(&hosts, "build-box");
    assert_eq!(hosts.list[build].home.as_deref(), Some("/Users/ci"));
    hosts.receive(
        0,
        json!({"type": "machine_updated",
            "machine": {"hostId": "build-box", "status": "offline", "home": "/Users/ci"}}),
    );
    assert_eq!(hosts.list[build].home.as_deref(), Some("/Users/ci"));
}

#[test]
fn each_machine_keeps_its_latest_load_and_none_once_offline() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let aso = ix(&hosts, "aso");
    assert_eq!(hosts.list[aso].load, None);
    let update = |status: &str, load: Value| {
        json!({"type": "machine_updated",
                "machine": {"hostId": "aso", "status": status, "load": load}})
    };
    hosts.receive(0, update("online", json!({"cpu": 12, "memory": 41})));
    assert_eq!(
        hosts.list[aso].load,
        Some(Load {
            cpu: 12,
            memory: 41
        })
    );
    hosts.receive(0, update("online", json!({"cpu": 97, "memory": 43})));
    assert_eq!(
        hosts.list[aso].load,
        Some(Load {
            cpu: 97,
            memory: 43
        })
    );
    // Malformed: no load shown rather than a wrong one.
    hosts.receive(0, update("online", json!({"cpu": 250, "memory": 43})));
    assert_eq!(hosts.list[aso].load, None);
    hosts.receive(0, update("offline", Value::Null));
    assert_eq!(hosts.list[aso].load, None);
}

#[test]
fn list_directory_goes_to_its_machine_and_answers_with_the_subdirectories() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let aso = ix(&hosts, "aso");
    hosts.list_directory(aso, "/home/ana/").unwrap();
    let command = sent(&mut hosts).remove(0);
    assert_eq!(
        (&command["type"], &command["hostId"], &command["path"]),
        (
            &json!("list_directory"),
            &json!("aso"),
            &json!("/home/ana/")
        )
    );
    let entries = json!({"entries": [
        {"name": ".config", "dir": true},
        {"name": "Projects", "dir": true},
        {"name": "notes.txt", "dir": false},
    ]});
    assert_eq!(
        hosts.receive(0, on("aso", ok(&command["id"], "list_directory", entries))),
        [Event::Host(
            aso,
            HostEvent::Listed {
                path: "/home/ana/".into(),
                dirs: vec![".config".into(), "Projects".into()]
            }
        )]
    );

    // A path typed halfway does not exist: no subdirectories, no notice.
    hosts.list_directory(aso, "/home/ana/Pro/").unwrap();
    let command = sent(&mut hosts).remove(0);
    let missing = json!({"type": "response", "id": command["id"], "command": "list_directory",
            "success": false, "hostId": "aso", "error": {"code": "not_found", "message": "No such directory"}});
    assert_eq!(
        hosts.receive(0, missing),
        [Event::Host(
            aso,
            HostEvent::Listed {
                path: "/home/ana/Pro/".into(),
                dirs: vec![]
            }
        )]
    );

    let laptop = ix(&hosts, "travel-laptop");
    assert!(hosts.list_directory(laptop, "/").is_err(), "offline");
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn move_session_goes_to_the_sessions_machine_plans_then_moves_it_off() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("rt-1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    hosts.move_session(aso, "s1", "agent-server", true).unwrap();
    let command = sent(&mut hosts).remove(0);
    let mut frame = command.clone();
    frame.as_object_mut().unwrap().remove("id");
    assert_eq!(
        frame,
        json!({"type": "move_session", "hostId": "aso", "sessionId": "s1",
                "toHostId": "agent-server", "dryRun": true})
    );
    let plan = json!({"dryRun": true, "sessionId": "s1", "name": "Footer fix", "fromHostId": "aso",
            "toHostId": "agent-server", "cwd": "/p", "mode": "full", "bytes": 4096,
            "folder": {"action": "clone", "origin": "git@github.com:o/p.git", "branch": "main", "repoPath": "/p"}});
    let planned = SessionMove {
        session_id: "s1".into(),
        name: Some("Footer fix".into()),
        to: "agent-server".into(),
        cwd: "/p".into(),
        tail: false,
        bytes: 4096,
        folder: FolderAction::Clone {
            origin: "git@github.com:o/p.git".into(),
            branch: "main".into(),
            repo_path: "/p".into(),
        },
        folder_message: None,
        archived_on: None,
    };
    assert_eq!(
        hosts.receive(0, on("aso", ok(&command["id"], "move_session", plan))),
        [Event::Host(
            aso,
            HostEvent::MovePlanned(Box::new(planned.clone()))
        )]
    );
    assert!(
        hosts.list[aso].session("s1").is_some(),
        "a plan moves nothing"
    );

    hosts
        .move_session(aso, "s1", "agent-server", false)
        .unwrap();
    let command = sent(&mut hosts).remove(0);
    assert_eq!(command["dryRun"], false);
    let moved = json!({"sessionId": "s1", "name": "Footer fix", "fromHostId": "aso",
            "toHostId": "agent-server", "cwd": "/p", "mode": "tail", "bytes": 60_000_000,
            "folder": {"action": "existing", "message": "Uses the existing folder /p."},
            "targetSessionPath": "/home/osso/.config/pi/agent/sessions/--p--/s1.jsonl",
            "archivedOn": "aso", "archivedPath": "/home/ana/s1.jsonl.zst"});
    let events = hosts.receive(0, on("aso", ok(&command["id"], "move_session", moved)));
    let result = SessionMove {
        tail: true,
        bytes: 60_000_000,
        folder: FolderAction::Existing,
        folder_message: Some("Uses the existing folder /p.".into()),
        archived_on: Some("aso".into()),
        ..planned
    };
    assert_eq!(
        events,
        [
            Event::Host(aso, HostEvent::Moved(Box::new(result))),
            Event::Host(aso, HostEvent::Changed)
        ]
    );
    assert!(hosts.list[aso].session("s1").is_none(), "archived on aso");
}

#[test]
fn a_move_reply_without_a_plan_keeps_the_source_session_listed() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("rt-1")))],
        vec![],
    );
    let source = ix(&hosts, "aso");
    hosts
        .move_session(source, "s1", "agent-server", false)
        .unwrap();
    let command = sent(&mut hosts).remove(0);
    let events = hosts.receive(0, on("aso", ok(&command["id"], "move_session", json!({}))));
    assert_eq!(
        events,
        [Event::Host(
            source,
            HostEvent::Failed("move_session answered without a plan".into())
        )]
    );
    assert!(hosts.list[source].session("s1").is_some());
}

#[test]
fn a_refused_move_is_a_notice_naming_both_machines_and_the_reason() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("rt-1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    hosts.move_session(aso, "s1", "agent-server", true).unwrap();
    let command = sent(&mut hosts).remove(0);
    let refused = json!({"type": "response", "id": command["id"], "command": "move_session",
            "success": false, "hostId": "aso",
            "error": {"code": "not_idle", "message": "Only an idle session can move: a turn is running."}});
    assert_eq!(
            hosts.receive(0, refused),
            [Event::Host(
                aso,
                HostEvent::Failed(
                    "Could not move the session from aso to agent-server: Only an idle session can move: a turn is running. (not_idle)"
                        .into()
                )
            )]
        );
    assert!(hosts.list[aso].session("s1").is_some());
    assert!(
        hosts
            .move_session(aso, "gone", "agent-server", true)
            .is_err()
    );
    let laptop = ix(&hosts, "travel-laptop");
    assert!(
        hosts.move_session(laptop, "s1", "aso", true).is_err(),
        "offline"
    );
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn each_folder_action_reads_as_one_sentence() {
    let clone = FolderAction::Clone {
        origin: "git@github.com:o/p.git".into(),
        branch: "main".into(),
        repo_path: "/src/p".into(),
    };
    let worktree = FolderAction::Worktree {
        origin: "git@github.com:o/p.git".into(),
        branch: "feature".into(),
        repo_path: "/src/p".into(),
    };
    assert_eq!(
        [
            FolderAction::Existing,
            FolderAction::Create,
            clone,
            worktree
        ]
        .map(|action| action.describe("/src/p-wt", "aso")),
        [
            "aso has the folder /src/p-wt: the session uses it.",
            "aso has no folder /src/p-wt: it is created, empty.",
            "aso has no folder /src/p-wt: it clones git@github.com:o/p.git to /src/p and checks out main.",
            "aso has no folder /src/p-wt: it adds the worktree on branch feature to /src/p (cloned from git@github.com:o/p.git when missing).",
        ]
    );
}

#[test]
fn an_empty_hub_id_cannot_start_inventory_requests() {
    let mut hosts = Hosts::new("agent-server", "aso");
    hosts.connected(0);
    let hello = sent(&mut hosts).remove(0);
    let events = hosts.receive(
        0,
        ok(&hello["id"], "hello", json!({"version":1,"hostId":""})),
    );
    assert_eq!(events, [Event::Rejected("hello without a hostId".into())]);
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn an_empty_machine_id_does_not_create_a_sidebar_host() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    hosts.receive(
        0,
        json!({"type":"machine_updated","machine":{"hostId":"","status":"online"}}),
    );
    assert!(hosts.list.iter().all(|host| !host.host_id.is_empty()));
}

#[test]
fn an_unsupported_protocol_version_is_refused() {
    let mut hosts = Hosts::new("agent-server", "aso");
    hosts.connected(0);
    let hello = sent(&mut hosts).remove(0);
    let events = hosts.receive(
        0,
        ok(
            &hello["id"],
            "hello",
            json!({"version": 2, "hostId": "agent-server"}),
        ),
    );
    assert_eq!(
        events,
        [Event::Rejected(
            "protocol version 2 (pi-desktop speaks 1)".into()
        )]
    );
    assert!(sent(&mut hosts).is_empty(), "no lists after a refusal");
}

fn failed(id: &Value, command: &str, code: &str) -> Value {
    json!({"type": "response", "id": id, "command": command, "success": false,
            "error": {"code": code, "message": code}})
}

/// The inner commands of the `session_rpc` frames in `frames`.
fn inner(frames: &[Value]) -> Vec<&Value> {
    frames
        .iter()
        .filter(|c| c["type"] == "session_rpc")
        .map(|c| &c["command"]["type"])
        .collect()
}

#[test]
fn a_missing_session_in_a_start_reply_only_reports_failure_for_the_current_request() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    hosts
        .start_session(machine, "/previous", Some("old"))
        .unwrap();
    let previous = sent(&mut hosts).remove(0);
    hosts.start_session(machine, "/current", None).unwrap();
    let current = sent(&mut hosts).remove(0);
    let reply = |request: &Value| ok(&request["id"], "start_session", json!({}));
    assert!(hosts.receive(0, reply(&previous)).is_empty());
    assert_eq!(
        hosts.receive(0, reply(&current)),
        [Event::Host(
            machine,
            HostEvent::StartFailed("start_session answered without a session".into())
        )]
    );
    assert!(hosts.list[machine].sessions.is_empty());
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn a_failed_resume_can_retry_without_combining_other_worker_starts() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", None))],
        vec![],
    );
    let machine = ix(&hosts, "aso");
    hosts.start_session(machine, "/p", Some("s1")).unwrap();
    let first = sent(&mut hosts).remove(0);
    let events = hosts.receive(0, failed(&first["id"], "start_session", "launch_failed"));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Host(_, HostEvent::StartFailed(_))))
    );
    for target in [Some("s1"), Some("s2"), None, None] {
        hosts.start_session(machine, "/p", target).unwrap();
    }
    let frames = sent(&mut hosts);
    let targets: Vec<_> = frames
        .iter()
        .map(|f| f["resumeSessionId"].as_str())
        .collect();
    assert_eq!(targets, [Some("s1"), Some("s2"), None, None]);
}

#[test]
fn every_command_the_hub_lost_the_attachment_for_is_resent_after_one_reattach() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    hosts
        .session_rpc(aso, json!({"type": "prompt", "message": "one"}))
        .unwrap();
    hosts
        .session_rpc(aso, json!({"type": "steer", "message": "two"}))
        .unwrap();
    let in_flight = sent(&mut hosts);
    assert!(
        hosts
            .receive(
                0,
                failed(&in_flight[0]["id"], "session_rpc", "not_attached")
            )
            .is_empty()
    );
    assert!(
        hosts
            .receive(
                0,
                failed(&in_flight[1]["id"], "session_rpc", "not_attached")
            )
            .is_empty()
    );
    let reattach = sent(&mut hosts);
    let kinds: Vec<_> = reattach.iter().map(|c| &c["type"]).collect();
    assert_eq!(kinds, ["attach_session"]);
    hosts.receive(0, ok(&reattach[0]["id"], "attach_session", json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1", "firstSequence": 0, "mode": "control"})));
    let retried = sent(&mut hosts);
    assert_eq!(inner(&retried), ["prompt", "steer"]);
    for (first, retry) in in_flight.iter().zip(&retried) {
        assert_eq!(first["command"], retry["command"]);
        let events = hosts.receive(0, failed(&retry["id"], "session_rpc", "not_attached"));
        let [Event::Host(host, HostEvent::Rpc(reply))] = events.as_slice() else {
            panic!("second rejection did not reach the caller: {events:?}");
        };
        assert_eq!(*host, aso);
        assert_eq!(reply["id"], first["command"]["id"]);
        assert_eq!(reply["command"], first["command"]["type"]);
        assert_eq!(reply["success"], false);
    }
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn recovery_replaces_attach_reads_but_retries_an_explicit_read() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    attach(&mut hosts, machine, "s1", "r1");
    for kind in ["get_entries", "get_state", "get_commands"] {
        hosts.attach_read(machine, json!({"type":kind})).unwrap();
    }
    hosts
        .session_rpc(machine, json!({"type":"get_state", "id":"manual"}))
        .unwrap();
    let pending = sent(&mut hosts);
    for index in [0, 3] {
        hosts.receive(
            0,
            failed(&pending[index]["id"], "session_rpc", "not_attached"),
        );
    }
    let recovery = sent(&mut hosts);
    assert_eq!(recovery.len(), 1);
    assert_eq!(recovery[0]["type"], "attach_session");
    hosts.receive(0, ok(&recovery[0]["id"], "attach_session", json!({
            "session":session("s1","/p",Some("r1")), "runtimeInstanceId":"r1", "mode":"control", "firstSequence":0
        })));
    let replay = sent(&mut hosts);
    assert_eq!(inner(&replay), ["get_state"]);
    assert_eq!(replay[0]["command"], pending[3]["command"]);
    let stale_state =
        json!({"response":{"success":true,"command":"get_state","data":{"isStreaming":true}}});
    assert!(
        hosts
            .receive(0, ok(&pending[1]["id"], "session_rpc", stale_state))
            .is_empty()
    );
    assert!(
        hosts
            .receive(0, failed(&pending[2]["id"], "session_rpc", "not_attached"))
            .is_empty()
    );
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn late_rpc_replies_from_a_previous_visit_do_not_change_the_reopened_session() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    attach(&mut hosts, machine, "a", "r1");
    for command in ["get_state", "get_session_stats"] {
        hosts.session_rpc(machine, json!({"type":command})).unwrap();
    }
    let earlier = sent(&mut hosts);
    hosts.detach(machine);
    sent(&mut hosts);
    attach(&mut hosts, machine, "b", "r2");
    hosts.detach(machine);
    sent(&mut hosts);
    attach(&mut hosts, machine, "a", "r1");
    hosts
        .session_rpc(machine, json!({"type":"get_state"}))
        .unwrap();
    let current = sent(&mut hosts).remove(0);
    let state = |request: &Value, model: &str| {
        json!({"type":"response", "success":true,
            "command":"get_state", "id":request["command"]["id"], "data":{"model":{"id":model}}})
    };
    let current_state = state(&current, "cedar");
    assert_eq!(
        hosts.receive(
            0,
            ok(
                &current["id"],
                "session_rpc",
                json!({"response":current_state})
            )
        ),
        [Event::Host(machine, HostEvent::Rpc(current_state))]
    );
    // Late replies reach the app only as replies of a left session.
    let late_state = state(&earlier[0], "maple");
    assert_eq!(
        hosts.receive(
            0,
            ok(
                &earlier[0]["id"],
                "session_rpc",
                json!({"response":late_state.clone()})
            )
        ),
        [Event::Host(machine, HostEvent::LeftRpc(late_state))]
    );
    let events = hosts.receive(0, failed(&earlier[1]["id"], "session_rpc", "not_attached"));
    let [Event::Host(_, HostEvent::LeftRpc(rejected))] = events.as_slice() else {
        panic!("an old rejection must not reach the reopened session: {events:?}");
    };
    assert_eq!(rejected["id"], earlier[1]["command"]["id"]);
    assert_eq!(rejected["success"], false);
    assert!(
        sent(&mut hosts).is_empty(),
        "an old rejection must not reopen the attachment"
    );
}

#[test]
fn a_response_that_arrives_while_the_session_reattaches_reaches_the_app() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    hosts
        .session_rpc(aso, json!({"type": "clear_queue", "id": "q"}))
        .unwrap();
    let clear = sent(&mut hosts).remove(0);
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type": "resync_required", "scope": "session", "sessionId": "s1"}),
        ),
    );
    assert_eq!(sent(&mut hosts)[0]["type"], "attach_session");
    let restored = json!({"type": "response", "id": "q", "command": "clear_queue", "success": true,
            "data": {"steering": ["typed earlier"], "followUp": []}});
    let events = hosts.receive(
        0,
        ok(&clear["id"], "session_rpc", json!({"response": restored})),
    );
    assert_eq!(events, [Event::Host(aso, HostEvent::Rpc(restored))]);
}

#[test]
fn commands_queued_for_a_session_that_was_left_are_not_sent_when_it_reopens() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    hosts.attach(aso, "s1").unwrap();
    let first = sent(&mut hosts).remove(0);
    hosts
        .session_rpc(aso, json!({"type": "prompt", "message": "abandoned"}))
        .unwrap();
    hosts.detach(aso);
    // The first attach comes back after the user left: it is undone.
    hosts.receive(0, ok(&first["id"], "attach_session", json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1", "firstSequence": 0, "mode": "control"})));
    assert_eq!(sent(&mut hosts)[0]["type"], "detach_session");
    attach(&mut hosts, aso, "s1", "r1");
    assert_eq!(inner(&sent(&mut hosts)), Vec::<&Value>::new());
}

#[test]
fn a_late_attach_error_cannot_cancel_or_downgrade_a_reopened_session() {
    for code in ["snapshot_failed", "not_running", "controller_busy"] {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        hosts.attach(aso, "s1").unwrap();
        let old = sent(&mut hosts).remove(0);
        hosts.detach(aso);
        hosts.attach(aso, "s1").unwrap();
        let current = sent(&mut hosts).remove(0);
        let stale = hosts.receive(0, failed(&old["id"], "attach_session", code));
        assert!(stale.is_empty(), "{code}: {stale:?}");
        let snapshot = json!({"messages":[{"role":"user","content":"saved note"}]});
        let reply = ok(
            &current["id"],
            "attach_session",
            json!({"mode":"control", "firstSequence":1,
                "runtimeInstanceId":"r1", "snapshot":{"get_messages":snapshot}}),
        );
        let events = hosts.receive(0, reply);
        assert!(events.iter().any(|event| matches!(event, Event::Host(_, HostEvent::Attached {read_only:false, history, ..}) if history == &snapshot)));
        assert!(
            sent(&mut hosts).is_empty(),
            "{code}: unexpected observe or detach"
        );
    }
}

#[test]
fn a_late_success_cannot_replace_a_newer_snapshot_or_rewind_its_replay_boundary() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    hosts.attach(machine, "a").unwrap();
    let first = sent(&mut hosts).remove(0);
    hosts.detach(machine);
    attach(&mut hosts, machine, "b", "other");
    hosts.detach(machine);
    sent(&mut hosts);
    attach(&mut hosts, machine, "a", "r1"); // firstSequence: 10
    let old = json!({"mode":"control", "runtimeInstanceId":"r1", "firstSequence":5,
            "snapshot":{"get_messages":{"messages":[{"role":"user","content":"obsolete"}]}}});
    assert!(
        hosts
            .receive(0, ok(&first["id"], "attach_session", old))
            .is_empty()
    );
    assert!(
        sent(&mut hosts).is_empty(),
        "the reopened session must stay attached"
    );
    let live = |sequence| {
        on(
            "aso",
            json!({"type":"session_event", "sessionId":"a",
            "runtimeInstanceId":"r1", "sequence":sequence, "event":{"type":"agent_start"}}),
        )
    };
    assert!(hosts.receive(0, live(9)).is_empty());
    assert_eq!(
        hosts.receive(0, live(10)),
        [Event::Host(
            machine,
            HostEvent::Rpc(json!({"type":"agent_start"}))
        )]
    );
}

#[test]
fn a_session_opened_twice_before_its_attach_answers_stays_attached() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    hosts.attach(aso, "s1").unwrap();
    let first = sent(&mut hosts).remove(0);
    // A second click on the row while it opens: leave, then open again.
    hosts.detach(aso);
    hosts.attach(aso, "s1").unwrap();
    let second = sent(&mut hosts).remove(0);
    let attached = |sequence: u64| {
        json!({"session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1",
                "firstSequence": sequence, "mode": "control"})
    };
    let opened = Event::Host(
        aso,
        HostEvent::Attached {
            session_id: "s1".into(),
            read_only: false,
            dialogs: Vec::new(),
            history: Value::Null,
            agents: Value::Null,
        },
    );
    assert!(
        hosts
            .receive(0, ok(&first["id"], "attach_session", attached(5)))
            .contains(&opened)
    );
    assert!(
        hosts
            .receive(0, ok(&second["id"], "attach_session", attached(8)))
            .contains(&opened)
    );
    assert!(
        sent(&mut hosts).is_empty(),
        "no detach_session: the server has one attachment per session"
    );
    let event = |sequence: u64| {
        on(
            "aso",
            json!({"type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1",
                    "sequence": sequence, "event": {"type": "agent_start", "n": sequence}}),
        )
    };
    assert!(
        hosts.receive(0, event(7)).is_empty(),
        "in the second snapshot"
    );
    assert_eq!(hosts.receive(0, event(8)).len(), 1);
}

#[test]
fn a_command_typed_while_a_session_opens_on_a_machine_that_went_offline_waits() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    hosts.attach(aso, "s1").unwrap();
    sent(&mut hosts);
    hosts.receive(
        0,
        json!({"type": "machine_updated",
            "machine": {"hostId": "aso", "status": "offline"}}),
    );
    hosts
        .session_rpc(aso, json!({"type": "prompt", "message": "later"}))
        .unwrap();
    hosts.receive(
        0,
        json!({"type": "machine_updated",
            "machine": {"hostId": "aso", "status": "online"}}),
    );
    sent(&mut hosts);
    attach(&mut hosts, aso, "s1", "r1");
    assert_eq!(inner(&sent(&mut hosts)), ["prompt"]);
}

#[test]
fn detaching_from_an_attachment_the_server_already_dropped_is_no_failure() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("r1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    attach(&mut hosts, aso, "s1", "r1");
    hosts.detach(aso);
    let detach = sent(&mut hosts).remove(0);
    assert_eq!(detach["type"], "detach_session");
    let events = hosts.receive(0, failed(&detach["id"], "detach_session", "not_attached"));
    assert_eq!(events, []);
}

#[test]
fn idle_sessions_leave_out_machines_that_are_offline() {
    let idle = |host: &str, id: &str| {
        let mut value = on(host, session(id, "/p", Some(&format!("r-{id}"))));
        value["turn"] = json!({"busy": false, "since": "2026-11-26T10:00:00.000Z"});
        value
    };
    let mut hosts = hub(
        json!({}),
        vec![idle("aso", "on-aso"), idle("travel-laptop", "on-laptop")],
        vec![],
    );
    let listed = |hosts: &Hosts| -> Vec<String> {
        hosts
            .idle_sessions()
            .into_iter()
            .map(|item| format!("{}:{}", item.host_id, item.session_id))
            .collect()
    };
    assert_eq!(listed(&hosts), ["aso:on-aso"]);
    hosts.receive(
        0,
        json!({"type": "machine_updated", "machine": {"hostId": "aso", "status": "offline"}}),
    );
    assert_eq!(listed(&hosts), Vec::<String>::new());
}
