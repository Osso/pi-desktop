use super::*;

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
fn only_accepted_child_reads_wait_for_replies_during_attach() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    hosts.attach(machine, "s1").unwrap();
    let attach = sent(&mut hosts).remove(0);
    let read = |id: &str| json!({"type":"get_agent_messages", "id":id, "agentId":"child"});
    assert!(!hosts.attach_read(machine, read("skip")).unwrap());
    // Leaving and reopening the same child must cancel only the abandoned read.
    assert!(hosts.retry_child_read(machine, read("left")).unwrap());
    assert!(hosts.retry_child_read(machine, read("retry")).unwrap());
    hosts.leave_child_read(machine, "left");
    assert!(sent(&mut hosts).is_empty());
    hosts.receive(0, ok(&attach["id"], "attach_session", json!({
        "session":session("s1","/p",Some("r1")), "runtimeInstanceId":"r1", "mode":"control", "firstSequence":0
    })));
    assert!(hosts.attach_read(machine, read("live")).unwrap());
    let frames = sent(&mut hosts);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0]["command"], read("retry"));
    assert_eq!(frames[1]["command"], read("live"));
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
fn an_attach_without_a_worker_id_does_not_flush_waiting_commands() {
    for data in [
        json!({}),
        json!({"runtimeInstanceId":" \t"}),
        json!({"runtimeInstanceId":7}),
    ] {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let machine = ix(&hosts, "aso");
        hosts.attach(machine, "s1").unwrap();
        let request = sent(&mut hosts).remove(0);
        hosts
            .session_rpc(machine, json!({"type":"get_state"}))
            .unwrap();
        let events = hosts.receive(0, ok(&request["id"], "attach_session", data));
        assert!(hosts.list[machine].attachment().is_none());
        assert!(sent(&mut hosts).is_empty());
        assert!(
            matches!(events.as_slice(), [Event::Host(_, HostEvent::Failed(text))] if text.contains("runtimeInstanceId"))
        );
        attach(&mut hosts, machine, "s1", "r2");
        let frames = sent(&mut hosts);
        assert_eq!(inner(&frames), ["get_state"]);
        assert_eq!(frames[0]["runtimeInstanceId"], "r2");
    }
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
            queue_update: Value::Null,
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
