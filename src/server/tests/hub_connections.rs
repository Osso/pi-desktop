use super::*;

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
    assert_eq!(
        kinds,
        [
            ("list_sessions", "aso"),
            ("list_questions", "aso"),
            ("list_device_requests", "aso")
        ]
    );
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
fn old_machine_lists_cannot_overwrite_a_reconnected_machine() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    for scope in ["sessions", "questions"] {
        hosts.receive(
            0,
            on("aso", json!({"type":"resync_required", "scope":scope})),
        );
    }
    let old = sent(&mut hosts);
    for status in ["offline", "online"] {
        hosts.receive(
            0,
            json!({"type":"machine_updated", "machine":{"hostId":"aso", "status":status}}),
        );
    }
    let fresh = sent(&mut hosts);
    // A restarted machine can have lower revisions than its previous connection.
    for (requests, revision, id) in [(&fresh, 1, "current"), (&old, 90, "obsolete")] {
        hosts.receive(
            0,
            ok(
                &requests[0]["id"],
                "list_sessions",
                json!({"revision":revision, "sessions":[session(id, "/p", Some("r1"))]}),
            ),
        );
        hosts.receive(0, ok(&requests[1]["id"], "list_questions", json!({"revision":revision, "questions":[question(id, id, "none", "2026-11-26T10:00:00Z")]})));
    }
    assert_eq!(hosts.list[machine].sessions[0].session_id, "current");
    assert_eq!(hosts.inbox()[0].question_id, "current");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"session_removed", "sessionId":"current", "revision":2}),
        ),
    );
    assert!(hosts.list[machine].sessions.is_empty());
}

#[test]
fn archive_replies_from_a_previous_machine_link_cannot_replace_current_sessions() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    let request = |hosts: &mut Hosts| {
        hosts.list_archived_sessions().unwrap();
        sent(hosts)
            .into_iter()
            .find(|frame| frame["hostId"] == "aso" && frame["type"] == "list_archived_sessions")
            .unwrap()
    };
    let old = request(&mut hosts);
    for status in ["offline", "online"] {
        hosts.receive(
            0,
            json!({"type":"machine_updated", "machine":{"hostId":"aso", "status":status}}),
        );
    }
    let fresh = request(&mut hosts);
    for (frame, id) in [(fresh, "current"), (old, "obsolete")] {
        let data = json!({"sessions":[{"sessionId":id, "status":"ended"}]});
        hosts.receive(0, ok(&frame["id"], "list_archived_sessions", data));
    }
    assert_eq!(hosts.list[machine].archived[0].session_id, "current");
}

#[test]
fn login_replies_from_a_previous_machine_link_cannot_replace_current_status() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "aso");
    hosts.list_logins(machine).unwrap();
    hosts.list_logins(machine).unwrap();
    let old = sent(&mut hosts);
    for status in ["offline", "online"] {
        hosts.receive(
            0,
            json!({"type":"machine_updated", "machine":{"hostId":"aso", "status":status}}),
        );
    }
    sent(&mut hosts);
    hosts.list_logins(machine).unwrap();
    let current = sent(&mut hosts).remove(0);
    let reply = |id: &Value, logged_in: bool| {
        ok(
            id,
            "list_logins",
            json!({"logins":[{"id":"demo", "name":"Demo", "loggedIn":logged_in}]}),
        )
    };
    hosts.receive(0, reply(&current["id"], true));
    for stale in [
        reply(&old[0]["id"], false),
        failed(&old[1]["id"], "list_logins", "machine_offline"),
    ] {
        hosts.receive(0, stale);
        assert!(
            matches!(&hosts.list[machine].logins, LoginList::Available(items) if items.len() == 1 && items[0].logged_in)
        );
    }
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
