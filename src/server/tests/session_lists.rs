use super::*;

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
    for (busy, iso, since_ms) in [
        (false, "1970-01-01T00:05:00.000Z", 300_000),
        (true, "1970-01-01T00:05:01.250Z", 301_250),
    ] {
        summary["turn"] = json!({"busy": busy, "since": iso});
        assert_eq!(
            SessionSummary::from_value(&summary).unwrap().turn,
            Some(SessionTurn { busy, since_ms })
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
fn a_summary_carries_the_managed_project_id_when_the_hub_reports_one() {
    let summary = |extra: Value| {
        let mut value = json!({"sessionId": "s1", "cwd": "/p", "status": "running",
                "owner": "server", "runtimeInstanceId": "rt-1"});
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        SessionSummary::from_value(&value).unwrap()
    };
    assert_eq!(summary(json!({})).project_id, None);
    assert_eq!(
        summary(json!({"projectId": "beta"})).project_id.as_deref(),
        Some("beta")
    );
    assert_eq!(summary(json!({"projectId": null})).project_id, None);
    assert_eq!(summary(json!({"projectId": "  "})).project_id, None);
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

/// pi removed the session already (a session with no messages goes when
/// its worker stops): a delete is done, an archive failed.
#[test]
fn delete_of_a_session_pi_already_removed_succeeds_and_archive_fails() {
    let ended = |id: &str| {
        let mut session = session(id, "/p", None);
        session["status"] = json!("ended");
        on("aso", session)
    };
    let mut hosts = hub(json!({}), vec![ended("gone-d"), ended("gone-a")], vec![]);
    let aso = ix(&hosts, "aso");
    let not_found = |id: &Value, command: &str| {
        on(
            "aso",
            json!({"type": "response", "id": id, "command": command, "success": false,
                "error": {"code": "not_found", "message": "Session is not in the session directory"}}),
        )
    };
    hosts.delete_session(aso, "gone-d").unwrap();
    let delete = sent(&mut hosts).remove(0);
    let events = hosts.receive(0, not_found(&delete["id"], "delete_session"));
    assert_eq!(events, [Event::Host(aso, HostEvent::Changed)]);
    assert!(hosts.list[aso].session("gone-d").is_none());

    hosts.archive_session(aso, "gone-a").unwrap();
    let archive = sent(&mut hosts).remove(0);
    let events = hosts.receive(0, not_found(&archive["id"], "archive_session"));
    assert_eq!(
        events,
        [Event::Host(
            aso,
            HostEvent::SessionActionFailed(
                "Could not archive the session on aso: Session is not in the session directory (not_found)"
                    .into()
            )
        )]
    );
    assert!(hosts.list[aso].session("gone-a").is_some());
}

#[test]
fn an_unload_is_sent_once_and_its_refusal_names_the_session_and_reason() {
    let mut row = session("s1", "/p", Some("rt-1"));
    row["name"] = json!("Orchard");
    let mut hosts = hub(json!({}), vec![on("aso", row)], vec![]);
    let aso = ix(&hosts, "aso");
    for (code, reason) in [
        (
            "active_goal",
            "it has an active goal. Pause or complete the goal first.",
        ),
        (
            "pending_command",
            "it has not finished an earlier command, or is already unloading. Try again shortly.",
        ),
        ("turn_busy", "turn_busy (busy)"),
    ] {
        hosts.unload_session(aso, "s1").unwrap();
        hosts.unload_session(aso, "s1").unwrap();
        let commands = sent(&mut hosts);
        assert_eq!(commands.len(), 1, "a repeated unload is not sent");
        assert!(hosts.is_unloading(aso, "s1"));
        let refused = json!({"type": "response", "id": commands[0]["id"],
            "command": "unload_session", "success": false,
            "error": {"code": "busy", "message": code}});
        let events = hosts.receive(0, on("aso", refused));
        let text = format!("Could not unload Orchard on aso: {reason}");
        assert_eq!(
            events,
            [Event::Host(aso, HostEvent::SessionActionFailed(text))]
        );
        assert!(!hosts.is_unloading(aso, "s1"));
    }
}

#[test]
fn rename_and_archive_an_unloaded_session_without_waking_it() {
    let mut saved = session("old", "/p", None);
    saved["status"] = json!("ended");
    saved["unloaded"] = json!(true);
    let mut hosts = hub(json!({}), vec![on("aso", saved.clone())], vec![]);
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
    hosts.receive(
        0,
        on("aso", json!({"type":"resync_required", "scope":"sessions"})),
    );
    let reload = sent(&mut hosts);
    assert_eq!(reload.len(), 1);
    assert_eq!(reload[0]["type"], "list_sessions");
    saved["name"] = json!("Footer fix");
    hosts.receive(
        0,
        on(
            "aso",
            ok(
                &reload[0]["id"],
                "list_sessions",
                json!({"revision":6,"sessions":[saved]}),
            ),
        ),
    );
    let row = hosts.list[aso].session("old").unwrap();
    assert!(row.is_unloaded());
    assert_eq!(row.label(), "Footer fix");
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
fn a_late_archive_refresh_keeps_other_entries_without_undoing_a_restore() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    let restored = json!({"sessionId":"restored", "status":"ended"});
    let other = json!({"sessionId":"other", "status":"ended"});
    hosts.list[machine]
        .archived
        .push(SessionSummary::from_value(&restored).unwrap());
    hosts.list_archived_sessions().unwrap();
    let refresh = sent(&mut hosts)
        .into_iter()
        .find(|f| f["hostId"] == "aso")
        .unwrap();
    hosts.unarchive_session(machine, "restored", false).unwrap();
    let restore = sent(&mut hosts).remove(0);
    hosts.receive(
        0,
        ok(
            &restore["id"],
            "unarchive_session",
            json!({"session":restored}),
        ),
    );
    hosts.receive(
        0,
        ok(
            &refresh["id"],
            "list_archived_sessions",
            json!({"sessions":[restored,other]}),
        ),
    );
    let host = &hosts.list[machine];
    assert!(host.session("restored").is_some());
    let ids: Vec<_> = host
        .archived
        .iter()
        .map(|s| s.session_id.as_str())
        .collect();
    assert_eq!(ids, ["other"]);
}

#[test]
fn a_late_session_resync_does_not_remove_a_newer_live_session() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    hosts.receive(
        0,
        on("aso", json!({"type":"resync_required", "scope":"sessions"})),
    );
    let request = sent(&mut hosts).remove(0);
    hosts.receive(0, on("aso", json!({"type":"session_updated", "revision":8, "session":session("s1", "/project", Some("r1"))})));
    attach(&mut hosts, machine, "s1", "r1");
    hosts.receive(
        0,
        ok(
            &request["id"],
            "list_sessions",
            json!({"revision":6, "sessions":[]}),
        ),
    );
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"session_removed", "revision":7, "sessionId":"s1"}),
        ),
    );
    assert!(hosts.list[machine].session("s1").is_some());
    assert!(hosts.list[machine].attachment().is_some());
}

#[test]
fn an_unnumbered_resync_does_not_reopen_older_session_events() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    let update = |revision, cwd| {
        on(
            "aso",
            json!({"type":"session_updated", "revision":revision, "session":session("s1", cwd, None)}),
        )
    };
    hosts.receive(0, update(8, "/live"));
    hosts.receive(
        0,
        on("aso", json!({"type":"resync_required", "scope":"sessions"})),
    );
    let request = sent(&mut hosts).remove(0);
    hosts.receive(
        0,
        ok(
            &request["id"],
            "list_sessions",
            json!({"sessions":[session("s1", "/snapshot", None)]}),
        ),
    );
    hosts.receive(0, update(7, "/stale"));
    assert_eq!(hosts.list[machine].session("s1").unwrap().cwd, "/snapshot");
    hosts.receive(0, update(9, "/fresh"));
    assert_eq!(hosts.list[machine].session("s1").unwrap().cwd, "/fresh");
}

#[test]
fn incomplete_session_events_do_not_hide_valid_updates_at_the_same_revision() {
    for incomplete in [
        json!({"type":"session_updated", "revision":6, "session":{"cwd":"/bad"}}),
        json!({"type":"session_removed", "revision":6}),
        json!({"type":"session_updated", "revision":6, "session":{"sessionId":"", "cwd":"/bad"}}),
        json!({"type":"session_removed", "revision":6, "sessionId":"  "}),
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
fn stop_targets_only_the_listed_server_worker() {
    let mut terminal = session("terminal", "/p", Some("external-runtime"));
    terminal["owner"] = json!("external");
    let mut stopped = session("stopped", "/p", Some("old-worker"));
    stopped["status"] = json!("ended");
    let mut hosts = hub(
        json!({}),
        vec![
            on("aso", terminal),
            on("aso", stopped),
            on("aso", session("saved", "/p", None)),
            on("aso", session("empty", "/p", Some(""))),
            on("aso", session("blank", "/p", Some(" \t"))),
            on("aso", session("live", "/p", Some("worker-2"))),
        ],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    for id in ["terminal", "saved", "stopped", "empty", "blank"] {
        assert!(
            hosts.stop_session(aso, id).is_err(),
            "stop accepted for {id}"
        );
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
fn blank_transcript_paths_do_not_merge_distinct_sessions() {
    for path in ["", "  "] {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let machine = ix(&hosts, "aso");
        for (revision, id, cwd) in [
            (1, "a", "/first"),
            (2, "b", "/second"),
            (3, "a", "/updated"),
        ] {
            let mut row = session(id, cwd, Some(id));
            row["sessionPath"] = json!(path);
            hosts.receive(
                0,
                on(
                    "aso",
                    json!({"type":"session_updated", "revision":revision, "session":row}),
                ),
            );
        }
        let host = &hosts.list[machine];
        assert_eq!(host.sessions.len(), 2);
        assert_eq!(host.session("a").unwrap().cwd, "/updated");
        assert_eq!(host.session("b").unwrap().cwd, "/second");
    }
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
                session_id: "reserved-id".into(),
                text: None,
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
            .idle_sessions(None)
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

/// The sidebar and the inbox read one decision: a session the inbox lists as
/// idle is never "working" in the sidebar, and the other way round.
#[test]
fn the_inbox_lists_exactly_the_sessions_session_busy_calls_idle() {
    let with = |id: &str, busy: bool, agents: serde_json::Value| {
        let mut value = on("aso", session(id, "/p", Some(&format!("r-{id}"))));
        value["turn"] = json!({"busy": busy, "since": "2026-11-26T10:00:00.000Z"});
        value["agents"] = agents;
        value
    };
    let working_child = json!([{"id": "a1", "lifecycle": "running"}]);
    let hosts = hub(
        json!({}),
        vec![
            with("idle", false, json!([])),
            with("busy", true, json!([])),
            with("child-working", false, working_child),
            // The summary lags: this client already saw the open turn end.
            with("open", true, json!([])),
        ],
        vec![],
    );
    let aso = hosts.list.iter().position(|h| h.host_id == "aso").unwrap();
    let attached = Some(AttachedTurn {
        host: aso,
        session_id: "open",
        busy: false,
    });
    let listed: Vec<String> = hosts
        .idle_sessions(attached)
        .into_iter()
        .map(|item| item.session_id)
        .collect();
    assert_eq!(listed, ["idle", "open"]);
    let idle: Vec<&str> = hosts.list[aso]
        .sessions
        .iter()
        .filter(|s| session_busy(attached, aso, s) == Some(false))
        .map(|s| s.session_id.as_str())
        .collect();
    assert_eq!(idle, ["idle", "open"]);
}
