use super::*;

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
                    queue_update: Value::Null,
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
        event("s1", "r1", u64::MAX, "last"),
        event("s1", "r1", u64::MAX, "duplicate last"),
        event("s1", "r1", 0, "stale"),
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
    assert_eq!(texts, ["first", "second", "last"]);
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
    let queue =
        json!({"type":"queue_update", "steering":["disk warning"], "steeringSentAtMs":[1234]});
    let dialog = json!({"type": "extension_ui_request", "id": "d1", "method": "input",
            "title": "Ask secret", "secret": true});
    let events = hosts.receive(
        0,
        ok(
            &request["id"],
            "attach_session",
            json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1",
            "firstSequence": 10, "mode": "control", "snapshot": {"pending_dialogs": [dialog], "queueUpdate": queue}}),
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
                    queue_update: queue,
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
                    queue_update: Value::Null,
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
    let mut stopped = updated(7, Some("r2"));
    stopped["session"]["status"] = json!("ended");
    let ended = hosts.receive(0, stopped);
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

fn desktop_alert(kind: DesktopAlert, session_id: &str, event_id: &str) -> HostEvent {
    HostEvent::DesktopAlert {
        kind,
        session_id: session_id.into(),
        event_id: event_id.into(),
    }
}

fn ask(id: &str, session_id: &str, review: &str) -> Value {
    question(id, session_id, review, "2026-12-20T10:00:00Z")
}

fn question_update(revision: u64, question: Value) -> Value {
    json!({"type": "question_updated", "revision": revision, "question": question})
}

#[test]
fn desktop_alert_question_fires_only_when_it_becomes_visible() {
    let mut hosts = hub(
        json!({}),
        vec![],
        vec![ask("already-visible", "worker", "none")],
    );
    let remote = ix(&hosts, "agent-server");
    let changed = Event::Host(remote, HostEvent::Changed);
    let updates = [
        (1, ask("already-visible", "worker", "none")),
        (2, ask("reviewed", "worker", "parent")),
    ];
    for (revision, question) in updates {
        assert_eq!(
            hosts.receive(0, question_update(revision, question)),
            [changed.clone()]
        );
    }

    let escalated = ask("reviewed", "worker", "escalated");
    let alert = desktop_alert(DesktopAlert::Question, "worker", "reviewed");
    assert_eq!(
        hosts.receive(0, question_update(3, escalated.clone())),
        [changed.clone(), Event::Host(remote, alert)]
    );
    assert!(
        hosts
            .receive(0, question_update(3, escalated.clone()))
            .is_empty()
    );
    assert_eq!(hosts.receive(0, question_update(4, escalated)), [changed]);

    let direct = ask("direct", "worker", "none");
    assert_eq!(
        hosts.receive(0, question_update(5, direct)),
        at(
            remote,
            vec![
                HostEvent::Changed,
                desktop_alert(DesktopAlert::Question, "worker", "direct")
            ]
        )
    );
}

#[test]
fn desktop_alert_question_covers_approvals_but_not_native_local_questions() {
    let mut managed = session("managed", "/managed", Some("managed-runtime"));
    managed["projectId"] = json!("alpha");
    let mut hosts = hub(
        json!({}),
        vec![
            on("aso", managed),
            on("aso", session("ordinary", "/p", Some("ordinary-runtime"))),
        ],
        vec![],
    );
    let remote = ix(&hosts, "agent-server");
    let local = ix(&hosts, "aso");

    let mut authsudo = ask("auth", "worker", "none");
    authsudo["authsudo"] = json!(true);
    let mut approval = ask("broker", "worker", "none");
    approval["toolCallId"] = json!("approval-123");
    for (revision, id, question) in [(1, "auth", authsudo), (2, "broker", approval)] {
        assert_eq!(
            hosts.receive(0, question_update(revision, question.clone())),
            at(
                remote,
                vec![
                    HostEvent::Changed,
                    desktop_alert(DesktopAlert::Question, "worker", id)
                ]
            )
        );
        // The worker of an ordinary local session does not announce these.
        let mut on_this_computer = question;
        on_this_computer["sessionId"] = json!("ordinary");
        assert_eq!(
            hosts.receive(0, on("aso", question_update(revision, on_this_computer))),
            at(
                local,
                vec![
                    HostEvent::Changed,
                    desktop_alert(DesktopAlert::Question, "ordinary", id)
                ]
            )
        );
    }
    let mut resolved = ask("auth", "worker", "none");
    resolved["state"] = json!("answered");
    assert_eq!(
        hosts.receive(0, question_update(3, resolved)),
        [Event::Host(remote, HostEvent::Changed)]
    );

    let ordinary = question_update(3, ask("local", "ordinary", "none"));
    assert_eq!(
        hosts.receive(0, on("aso", ordinary)),
        [Event::Host(local, HostEvent::Changed)]
    );
    let project_question = question_update(4, ask("project", "managed", "none"));
    assert_eq!(
        hosts.receive(0, on("aso", project_question)),
        at(
            local,
            vec![
                HostEvent::Changed,
                desktop_alert(DesktopAlert::Question, "managed", "project")
            ]
        )
    );
}

fn worker_turn(busy: bool, since: Value, outcome: Option<&str>) -> Value {
    let mut row = session("worker", "/p", Some("runtime"));
    row["turn"] = json!({"busy": busy, "since": since});
    if let Some(outcome) = outcome {
        row["turn"]["outcome"] = json!(outcome);
    }
    row
}

fn session_update(revision: u64, session: Value) -> Value {
    json!({"type": "session_updated", "revision": revision, "session": session})
}

#[test]
fn desktop_alert_turn_fires_once_per_settlement_with_its_timestamp() {
    let busy = worker_turn(true, json!(1000), None);
    let mut hosts = hub(json!({}), vec![busy], vec![]);
    let remote = ix(&hosts, "agent-server");
    let changed = Event::Host(remote, HostEvent::Changed);
    let complete = worker_turn(false, json!(2000), Some("completed"));
    assert_eq!(
        hosts.receive(0, session_update(1, complete.clone())),
        at(
            remote,
            vec![
                HostEvent::Changed,
                desktop_alert(DesktopAlert::Completed, "worker", "2000")
            ]
        )
    );
    assert_eq!(
        hosts.receive(0, session_update(2, complete.clone())),
        [changed.clone()]
    );

    let busy = worker_turn(true, json!(3000), None);
    assert_eq!(hosts.receive(0, session_update(3, busy)), [changed]);
    assert!(hosts.receive(0, session_update(1, complete)).is_empty());
    let settled_at = "2026-12-20T10:00:02.320Z";
    let failed = worker_turn(false, json!(settled_at), Some("error"));
    assert_eq!(
        hosts.receive(0, session_update(4, failed)),
        at(
            remote,
            vec![
                HostEvent::Changed,
                desktop_alert(DesktopAlert::Error, "worker", settled_at)
            ]
        )
    );
}

#[test]
fn desktop_alert_turn_ignores_missing_and_aborted_outcomes() {
    let busy = worker_turn(true, json!(1000), None);
    for outcome in [None, Some("aborted"), Some("error-like")] {
        let mut hosts = hub(json!({}), vec![busy.clone()], vec![]);
        let remote = ix(&hosts, "agent-server");
        let idle = worker_turn(false, json!(2000), outcome);
        assert_eq!(
            hosts.receive(0, session_update(1, idle)),
            [Event::Host(remote, HostEvent::Changed)],
            "outcome={outcome:?}"
        );
    }
}

#[test]
fn desktop_alert_turn_requires_the_same_live_user_worker() {
    for (field, value) in [
        ("owner", json!("external")),
        ("supervisor", json!(true)),
        ("runtimeInstanceId", json!("replacement")),
    ] {
        let mut busy = worker_turn(true, json!(1000), None);
        if field != "runtimeInstanceId" {
            busy[field] = value.clone();
        }
        let mut hosts = hub(json!({}), vec![busy], vec![]);
        let remote = ix(&hosts, "agent-server");
        let mut idle = worker_turn(false, json!(2000), Some("error"));
        idle[field] = value;
        assert_eq!(
            hosts.receive(0, session_update(1, idle)),
            [Event::Host(remote, HostEvent::Changed)],
            "field={field}"
        );
    }
}

#[test]
fn desktop_alert_turn_ignores_snapshots_and_cached_busy_state_after_a_link_loss() {
    let belongs_to = |row| on("aso", row);
    let busy = worker_turn(true, json!(1000), None);
    let mut hosts = hub(json!({}), vec![belongs_to(busy)], vec![]);
    let local = ix(&hosts, "aso");
    let changed = Event::Host(local, HostEvent::Changed);
    let machine =
        |status| json!({"type": "machine_updated", "machine": {"hostId": "aso", "status": status}});
    hosts.receive(0, machine("offline"));
    hosts.receive(0, machine("online"));
    let requests = sent(&mut hosts);
    let listing = requests
        .iter()
        .find(|r| r["type"] == "list_sessions")
        .unwrap();

    let idle = worker_turn(false, json!(2000), Some("completed"));
    assert_eq!(
        hosts.receive(0, belongs_to(session_update(1, idle))),
        [changed.clone()]
    );

    let busy = worker_turn(true, json!(3000), None);
    hosts.receive(0, belongs_to(session_update(2, busy)));
    let idle = worker_turn(false, json!(4000), Some("completed"));
    let snapshot = ok(
        &listing["id"],
        "list_sessions",
        json!({"revision": 3, "sessions": [idle]}),
    );
    assert_eq!(hosts.receive(0, snapshot), [changed]);

    let busy = worker_turn(true, json!(5000), None);
    hosts.receive(0, belongs_to(session_update(4, busy)));
    let idle = worker_turn(false, json!(6000), Some("completed"));
    assert_eq!(
        hosts.receive(0, belongs_to(session_update(5, idle))),
        at(
            local,
            vec![
                HostEvent::Changed,
                desktop_alert(DesktopAlert::Completed, "worker", "6000")
            ]
        )
    );
}
