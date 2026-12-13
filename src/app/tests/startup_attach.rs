use super::*;

fn startup_requests(cx: &mut TestAppContext, status: &str, sessions_first: bool) -> Vec<Value> {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.session.selected = None;
            chat.links.clear();
            chat.open_on_start = Some(("build".into(), "s2".into()));
            chat.hosts = Hosts::new("hub", "local");
            chat.hosts.connected(0);
            let hello = chat.hosts.take_outbox(0).remove(0);
            chat.hosts.receive(0, ok(&hello["id"], "hello", json!({"version":1,"hostId":"hub"})));
            let lists = chat.hosts.take_outbox(0);
            let machine = json!({"hostId":"build","status":"online"});
            let session = json!({"hostId":"build", "sessionId":"s2", "cwd":"/build", "status":status, "owner":"server", "attachment":"rpc", "runtimeInstanceId":(status == "running").then_some("r2")});
            let mut replies = [
                ok(&lists[0]["id"], "list_machines", json!({"machines":[machine]})),
                ok(&lists[1]["id"], "list_sessions", json!({"sessions":[session]})),
            ];
            if sessions_first { replies.reverse(); }
            let update = json!({"type":"machine_updated", "machine":{"hostId":"hub","status":"online"}});
            for message in [update].into_iter().chain(replies) {
                for event in chat.hosts.receive(0, message) { chat.on_hub_event(0, event, cx); }
            }
            chat.hosts.take_outbox(0)
        })
}

#[gpui_kit::test]
fn startup_session_waits_for_the_hubs_machine_list(cx: &mut TestAppContext) {
    let frames = startup_requests(cx, "running", false);
    let attach = frames
        .iter()
        .find(|f| f["type"] == "attach_session")
        .expect("attach requested at startup");
    assert_eq!(
        (&attach["hostId"], &attach["sessionId"]),
        (&json!("build"), &json!("s2"))
    );
}

#[gpui_kit::test]
fn startup_resumes_an_ended_session_listed_before_its_machine(cx: &mut TestAppContext) {
    let frames = startup_requests(cx, "ended", true);
    let resumes: Vec<_> = frames
        .iter()
        .filter(|f| f["type"] == "start_session")
        .map(|f| (&f["hostId"], &f["resumeSessionId"], &f["cwd"]))
        .collect();
    assert_eq!(resumes, [(&json!("build"), &json!("s2"), &json!("/build"))]);
}

#[gpui_kit::test]
fn local_server_setup_failure_leaves_remote_chat_usable(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.check_local_server(|| anyhow::bail!("Pi is not installed"), cx);
    });
    cx.run_until_parked();
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("local-server-error").is_some());
    visual.simulate_keystrokes("a enter");
    chat.update(&mut visual, |chat, _| {
        let frames = chat.hosts.take_outbox(0);
        assert!(frames.iter().any(
            |frame| frame["command"]["type"] == "prompt" && frame["command"]["message"] == "a"
        ));
    });
}

#[gpui_kit::test]
fn row_clicks_retry_control_after_the_controller_releases_the_session(cx: &mut TestAppContext) {
    let busy = |id: &Value| {
        json!({"type":"response", "id":id, "command":"attach_session", "success":false,
            "error":{"code":"controller_busy", "message":"another client controls it"}})
    };
    let observe_reply = |id: &Value| {
        ok(
            id,
            "attach_session",
            json!({"mode":"observe", "runtimeInstanceId":"r1", "firstSequence":0,
            "snapshot":{"get_messages":{"messages":[]}}}),
        )
    };
    let (_, chat) = open_chat(cx);
    let receive = |chat: &mut ChatView, frame: Value, cx: &mut gpui_kit::Context<ChatView>| {
        for event in chat.hosts.receive(0, frame) {
            chat.on_hub_event(0, event, cx);
        }
    };
    let attach = |chat: &mut ChatView, mode: &str| {
        let frames = chat.hosts.take_outbox(0);
        let found: Vec<_> = frames
            .iter()
            .filter(|f| f["type"] == "attach_session" && f["sessionId"] == "s1")
            .collect();
        assert_eq!(found.len(), 1, "expected one {mode} attach, got {frames:?}");
        let frame = found[0];
        assert_eq!(&frame["mode"], &json!(mode));
        frame.clone()
    };
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.leave_session(cx);
        chat.hosts.take_outbox(0);
        chat.select_session_row(0, "s1", cx);
        let first = attach(chat, "control");
        receive(chat, busy(&first["id"]), cx);
        let fallback = attach(chat, "observe");
        receive(chat, observe_reply(&fallback["id"]), cx);
        let attached = chat.hosts.list[0].attachment().expect("busy observer");
        assert!(attached.read_only && attached.controller_busy);
        chat.hosts.take_outbox(0);
        chat.select_session_row(0, "s1", cx);
        let retry = attach(chat, "control");
        assert_ne!(retry["id"], first["id"]);
        chat.select_session_row(0, "s1", cx);
        assert!(chat.hosts.take_outbox(0).is_empty());
        receive(chat, busy(&retry["id"]), cx);
        let fallback = attach(chat, "observe");
        receive(chat, observe_reply(&fallback["id"]), cx);
        let attached = chat.hosts.list[0].attachment().expect("busy observer again");
        assert!(attached.read_only && attached.controller_busy);
        chat.hosts.take_outbox(0);
        chat.select_session_row(0, "s1", cx);
        let retry = attach(chat, "control");
        receive(chat, ok(&retry["id"], "attach_session", json!({"mode":"control", "runtimeInstanceId":"r1", "firstSequence":0, "snapshot":{"get_messages":{"messages":[]}}})), cx);
        let attached = chat.hosts.list[0].attachment().expect("controller");
        assert!(!attached.read_only && !attached.controller_busy);
    });
}

#[gpui_kit::test]
fn a_control_attach_answered_observe_without_a_busy_controller_is_genuine_and_does_not_retry(
    cx: &mut TestAppContext,
) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.leave_session(cx);
        chat.hosts.take_outbox(0);
        chat.select_session_row(0, "s1", cx);
        let frames = chat.hosts.take_outbox(0);
        let [attach] = frames.as_slice() else { panic!("expected one control attach, got {frames:?}") };
        assert_eq!(&attach["mode"], &json!("control"));
        let reply = ok(&attach["id"], "attach_session", json!({"mode":"observe", "runtimeInstanceId":"r1", "firstSequence":0, "snapshot":{"get_messages":{"messages":[]}}}));
        for event in chat.hosts.receive(0, reply) {
            chat.on_hub_event(0, event, cx);
        }
        let attached = chat.hosts.list[0].attachment().expect("genuine observer");
        assert!(attached.read_only && !attached.controller_busy);
        chat.hosts.take_outbox(0);
        chat.select_session_row(0, "s1", cx);
        assert!(chat.hosts.take_outbox(0).is_empty());
        assert!(chat.hosts.list[0].attachment().is_some_and(|a| a.read_only && !a.controller_busy));
    });
}

#[gpui_kit::test]
fn ctrl_m_pending_model_request_survives_same_row_reselect_but_not_a_switch(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    cx.update(super::picker::bind_keys);
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    // Ctrl+M with nothing open: a new session starts for the model list.
    let start = chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.session.selected = None;
        chat.hosts.list[0].local = true;
        chat.hosts.take_outbox(0);
        chat.reset_session_view(cx);
        cx.notify();
        visual.simulate_keystrokes("ctrl-m");
        let frames = chat.hosts.take_outbox(0);
        let found: Vec<_> = frames
            .iter()
            .filter(|f| f["type"] == "start_session")
            .collect();
        assert_eq!(found.len(), 1, "ctrl-m started a session: {frames:?}");
        assert_eq!(
            chat.session.pending_command.as_ref().map(|c| &c["type"]),
            Some(&json!("get_available_models"))
        );
        found[0].clone()
    });
    // The started session (s1 again, now attaching) opens on its reply.
    let attach = chat.update(cx, |chat, cx| {
        let started = json!({"sessionId": "s1", "cwd": "/p", "status": "running",
            "owner": "server", "attachment": "rpc", "runtimeInstanceId": "r1"});
        let reply = ok(&start["id"], "start_session", json!({"session": started}));
        for event in chat.hosts.receive(0, reply) {
            chat.on_hub_event(0, event, cx);
        }
        assert!(chat.session.loading, "the new session is attaching");
        assert_eq!(
            chat.session.pending_command.as_ref().map(|c| &c["type"]),
            Some(&json!("get_available_models"))
        );
        let frames = chat.hosts.take_outbox(0);
        let found: Vec<_> = frames
            .iter()
            .filter(|f| f["type"] == "attach_session" && f["sessionId"] == "s1")
            .collect();
        assert_eq!(
            found.len(),
            1,
            "one attach for the started session: {frames:?}"
        );
        found[0].clone()
    });
    // Same-row re-select during the attach keeps the pending model request,
    // and its snapshot reply still sends it.
    chat.update(cx, |chat, cx| {
        chat.open_session(0, "s1", cx);
        assert_eq!(
            chat.session.pending_command.as_ref().map(|c| &c["type"]),
            Some(&json!("get_available_models"))
        );
        chat.hosts.take_outbox(0);
        let reply = ok(
            &attach["id"],
            "attach_session",
            json!({"mode": "control", "runtimeInstanceId": "r1", "firstSequence": 0,
                "snapshot": {"get_messages": {"messages": []}}}),
        );
        for event in chat.hosts.receive(0, reply) {
            chat.on_hub_event(0, event, cx);
        }
        assert!(
            chat.session.pending_command.is_none(),
            "the snapshot sent it"
        );
        let frames = chat.hosts.take_outbox(0);
        let models: Vec<_> = frames
            .iter()
            .filter(|f| f["command"]["type"] == "get_available_models")
            .collect();
        assert_eq!(
            models.len(),
            1,
            "the pending model request went out: {frames:?}"
        );
        assert_eq!(models[0]["sessionId"], "s1");
    });
    // A different selection cancels the pending request.
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.session.selected = None;
        chat.hosts.list[0].local = true;
        chat.hosts.take_outbox(0);
        chat.reset_session_view(cx);
        cx.notify();
        visual.simulate_keystrokes("ctrl-m");
        chat.hosts.take_outbox(0);
        assert_eq!(
            chat.session.pending_command.as_ref().map(|c| &c["type"]),
            Some(&json!("get_available_models"))
        );
        let other = json!({"sessionId": "s2", "cwd": "/p", "status": "running",
            "owner": "server", "attachment": "rpc", "runtimeInstanceId": "r2"});
        chat.hosts.list[0]
            .sessions
            .push(crate::server::SessionSummary::from_value(&other).unwrap());
        chat.open_session(0, "s2", cx);
        assert!(
            chat.session.pending_command.is_none(),
            "switching sessions cancels the pending model request"
        );
        let frames = chat.hosts.take_outbox(0);
        assert!(
            frames
                .iter()
                .all(|f| f["command"]["type"] != "get_available_models"),
            "no model request after the switch: {frames:?}"
        );
    });
}

#[gpui_kit::test]
fn an_ended_session_resumes_once_and_does_not_reopen_after_switching(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.links.clear();
            let ended = json!({"sessionId":"ended", "cwd":"/p", "status":"ended"});
            chat.hosts.list[0].sessions.push(crate::server::SessionSummary::from_value(&ended).unwrap());
            chat.open_session(0, "ended", cx);
            chat.open_session(0, "ended", cx);
            let frames = chat.hosts.take_outbox(0);
            let resumes: Vec<_> = frames.iter().filter(|f| f["type"] == "start_session").collect();
            assert_eq!(resumes.len(), 1);
            assert_eq!(resumes[0]["resumeSessionId"], "ended");
            chat.open_session(0, "s1", cx);
            chat.hosts.take_outbox(0);
            let running = json!({"sessionId":"ended", "cwd":"/p", "status":"running", "owner":"server", "runtimeInstanceId":"r2", "attachment":"rpc"});
            let reply = ok(&resumes[0]["id"], "start_session", json!({"session":running}));
            for event in chat.hosts.receive(0, reply) {chat.on_hub_event(0, event, cx);}
            assert!(chat.hosts.list[0].session("ended").unwrap().is_live());
            assert_eq!(chat.session.selected.as_ref().unwrap().session_id, "s1");
            assert!(chat.hosts.take_outbox(0).is_empty());
        });
}

#[gpui_kit::test]
fn selecting_a_session_twice_shares_the_attach_but_can_retry_a_failure(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.leave_session(cx);
            chat.hosts.take_outbox(0);
            chat.open_session(0, "s1", cx);
            chat.open_session(0, "s1", cx);
            let frames = chat.hosts.take_outbox(0);
            let [first] = frames.as_slice() else { panic!("expected one attach, got {frames:?}") };
            assert_eq!(first["type"], "attach_session");
            let failure = json!({"type":"response", "id":first["id"], "command":"attach_session",
                "success":false, "error":{"code":"snapshot_failed", "message":"worker unavailable"}});
            for event in chat.hosts.receive(0, failure) {
                chat.on_hub_event(0, event, cx);
            }
            assert!(!chat.session.loading);
            chat.open_session(0, "s1", cx);
            let retry = chat.hosts.take_outbox(0);
            assert!(matches!(retry.as_slice(), [frame] if frame["type"] == "attach_session" && frame["sessionId"] == "s1" && frame["id"] != first["id"]));
        });
}

#[gpui_kit::test]
fn opening_a_session_paints_snapshot_history_before_status_entries(cx: &mut TestAppContext) {
    use crate::transcript::Row;

    let (window, chat) = open_chat(cx);
    let attach = chat.update(cx, |chat, cx| {
        // With no hub links, the transport leaves commands in the outbox.
        chat.links.clear();
        chat.leave_session(cx);
        chat.open_session(0, "s1", cx);
        assert!(chat.session.loading);
        chat.hosts
            .take_outbox(0)
            .into_iter()
            .find(|frame| frame["type"] == "attach_session")
            .unwrap()
    });
    let receive = |frame, cx: &mut TestAppContext| {
        chat.update(cx, |chat, cx| {
            for event in chat.hosts.receive(0, frame) {
                chat.on_hub_event(0, event, cx);
            }
            cx.notify();
        });
    };
    let live = |sequence, event| {
        json!({"type": "session_event", "sessionId": "s1",
            "runtimeInstanceId": "r1", "sequence": sequence, "event": event})
    };
    let user = |text, timestamp| json!({"role": "user", "content": text, "timestamp": timestamp});
    let snapshot_row = |which: &str| {
        let at = if which == "first" {
            1_795_755_600_000_i64
        } else {
            1_795_755_660_000_i64
        };
        let text = format!("snapshot {which}");
        let key = crate::tree::PromptKey::from_message(&json!({"timestamp":at,"content":text}));
        Row::User(text.into(), key)
    };
    let assistant = |text| {
        json!({"role": "assistant", "timestamp": 1_795_755_720_000_i64,
            "content": [{"type": "text", "text": text}]})
    };
    receive(
        live(
            9,
            json!({"type": "message_end", "message": user("already covered", 0)}),
        ),
        cx,
    );
    receive(
        live(
            10,
            json!({"type": "message_start", "message": assistant("live partial")}),
        ),
        cx,
    );
    receive(
        ok(
            &attach["id"],
            "attach_session",
            json!({"mode": "control",
            "runtimeInstanceId": "r1", "firstSequence": 10, "snapshot": {"get_messages": {
                "messages": [user("snapshot first", 1_795_755_600_000_i64),
                             user("snapshot second", 1_795_755_660_000_i64)]
            }}}),
        ),
        cx,
    );
    draw(cx, window);
    let entries = chat.update(cx, |chat, _| {
        assert!(!chat.session.loading);
        assert_eq!(
            chat.shown().rows(),
            [
                snapshot_row("first"),
                snapshot_row("second"),
                Row::Text("live partial".into())
            ]
        );
        let sent = chat.hosts.take_outbox(0);
        let commands: Vec<_> = sent
            .iter()
            .map(|frame| frame["command"]["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            commands,
            [
                "get_entries",
                "get_agents",
                "get_state",
                "get_session_stats",
                "get_commands"
            ]
        );
        sent.into_iter()
            .find(|frame| frame["command"]["type"] == "get_entries")
            .unwrap()
    });

    let status = |id, at, message| {
        json!({"type": "custom", "customType": "supervisor-status",
            "id": id, "timestamp": at, "data": {"displayId": "wait", "message": message}})
    };
    receive(
        live(
            11,
            json!({"type": "entry_appended", "entry":
            status("e2", "2026-11-27T05:02:00.000Z", "Live status") }),
        ),
        cx,
    );
    let response = ok(
        &entries["command"]["id"],
        "get_entries",
        json!({"entries": [
            status("e1", "2026-11-27T05:00:30.000Z", "Old status")]}),
    );
    receive(
        ok(&entries["id"], "session_rpc", json!({"response": response})),
        cx,
    );
    receive(
        live(
            12,
            json!({"type": "message_end", "message": assistant("live final")}),
        ),
        cx,
    );
    draw(cx, window);
    chat.update(cx, |chat, _| {
        assert_eq!(
            chat.shown().rows(),
            [
                snapshot_row("first"),
                Row::Supervisor {
                    key: "wait".into(),
                    message: "Live status".into(),
                    review_at: None,
                },
                snapshot_row("second"),
                Row::Text("live final".into())
            ]
        );
        assert!(
            !chat
                .hosts
                .take_outbox(0)
                .iter()
                .any(|frame| frame["command"]["type"] == "get_messages")
        );
    });
}

#[gpui_kit::test]
fn attach_loads_agents_before_buffered_updates_and_refreshes_state(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    let attach = chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.leave_session(cx);
        chat.open_session(0, "s1", cx);
        chat.hosts
            .take_outbox(0)
            .into_iter()
            .find(|frame| frame["type"] == "attach_session")
            .unwrap()
    });
    let receive = |frame, cx: &mut TestAppContext| {
        chat.update(cx, |chat, cx| {
            for event in chat.hosts.receive(0, frame) {
                chat.on_hub_event(0, event, cx);
            }
        });
    };
    let agent = |id, revision, lifecycle| {
        json!({"id": id, "displayName": id,
            "agentType": "explore", "lifecycle": lifecycle, "revision": revision})
    };
    let live = |sequence, event| {
        json!({"type": "session_event", "sessionId": "s1",
            "runtimeInstanceId": "r1", "sequence": sequence, "event": event})
    };
    receive(
        live(
            5,
            json!({"type": "agent_updated", "agent": agent("covered", 1, "running")}),
        ),
        cx,
    );
    receive(
        live(
            6,
            json!({"type": "agent_updated", "agent": agent("helper", 2, "completed")}),
        ),
        cx,
    );
    receive(live(7, json!({"type": "agent_start"})), cx);
    receive(
        ok(
            &attach["id"],
            "attach_session",
            json!({"mode": "control",
            "runtimeInstanceId": "r1", "firstSequence": 6, "snapshot": {
                "get_messages": {"messages": []},
                "get_agents": {"agents": [agent("helper", 1, "running")]},
                "get_state": {"isStreaming": false, "model": {"id": "old-model"}}
            }}),
        ),
        cx,
    );
    let state = chat.update(cx, |chat, _| {
        assert!(chat.agents.is_loaded());
        assert!(chat.agents.get("helper").unwrap().is_active());
        assert!(chat.session.main.is_running());
        assert!(
            chat.session.footer.model_label().is_none(),
            "the pre-watermark state is not current"
        );
        let frames = chat.hosts.take_outbox(0);
        let commands: Vec<_> = frames
            .iter()
            .map(|frame| frame["command"]["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            commands,
            [
                "get_entries",
                "get_state",
                "get_session_stats",
                "get_commands"
            ]
        );
        frames
            .into_iter()
            .find(|frame| frame["command"]["type"] == "get_state")
            .unwrap()
    });
    cx.run_until_parked();
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(3));
    cx.run_until_parked();
    let response = ok(
        &state["command"]["id"],
        "get_state",
        json!({"isStreaming": true,
            "model": {"id": "current-model"}, "thinkingLevel": "high"}),
    );
    receive(
        ok(&state["id"], "session_rpc", json!({"response": response})),
        cx,
    );
    chat.update(cx, |chat, cx| {
        assert!(!chat.agents.get("helper").unwrap().is_active());
        assert!(chat.agents.get("covered").is_none());
        assert!(chat.session.main.is_running());
        assert_eq!(
            chat.session.footer.model_label().as_deref(),
            Some("current-model")
        );
        assert_eq!(chat.session.footer.thinking(), Some("high"));
        chat.refresh_session_metadata(cx);
        let frames = chat.hosts.take_outbox(0);
        let commands: Vec<_> = frames
            .iter()
            .map(|frame| frame["command"]["type"].as_str().unwrap())
            .collect();
        assert_eq!(commands, ["get_agents", "get_state", "get_session_stats"]);
    });
}

#[gpui_kit::test]
fn attach_requests_agents_only_when_the_snapshot_list_is_unavailable(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        for (agents, loaded) in [
            (json!({"agents": []}), true),
            (json!({"agents": null}), false),
        ] {
            chat.leave_session(cx);
            chat.open_session(0, "s1", cx);
            let attach = chat
                .hosts
                .take_outbox(0)
                .into_iter()
                .find(|frame| frame["type"] == "attach_session")
                .unwrap();
            let snapshot = json!({
                "get_messages": {"messages": []},
                "get_agents": agents
            });
            let reply = build_attach_reply(&attach["id"], "r1", snapshot);

            for event in chat.hosts.receive(0, reply) {
                chat.on_hub_event(0, event, cx);
            }

            assert_eq!(chat.agents.is_loaded(), loaded);
            assert!(chat.agents.list().is_empty());
            let frames = chat.hosts.take_outbox(0);
            let requests = frames
                .iter()
                .filter(|frame| frame["command"]["type"] == "get_agents")
                .count();
            assert_eq!(requests, usize::from(!loaded));
        }
    });
}

#[gpui_kit::test]
fn reconnect_closes_a_session_missing_from_the_new_inventory(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            let receive = |chat: &mut ChatView, frame, cx: &mut gpui_kit::Context<ChatView>| {
                for event in chat.hosts.receive(0, frame) {
                    chat.on_hub_event(0, event, cx);
                }
            };
            chat.apply_rpc(json!({"type":"message_end", "message":{"role":"user", "content":"Old transcript"}}), cx);
            chat.hosts.disconnected(0, "lost link".into());
            assert!(chat.session.selected.is_some());
            assert!(matches!(chat.shown().rows(), [crate::transcript::Row::User(text, _)] if text == "Old transcript"));
            chat.hosts.connected(0);
            let hello = chat.hosts.take_outbox(0).remove(0);
            chat.links = vec![Default::default()];
            receive(chat, ok(&hello["id"], "hello", json!({"version":1, "hostId":"agent-server"})), cx);
            chat.links.clear(); // Keep the simulated hub's requests in its outbox.
            let lists = chat.hosts.take_outbox(0);
            let request = |kind: &str| &lists.iter().find(|f| f["type"] == kind).unwrap()["id"];
            receive(chat, ok(request("list_machines"), "list_machines", json!({"machines":[{"hostId":"agent-server", "status":"online"}]})), cx);
            assert!(chat.session.selected.is_some(), "machine status alone does not remove a session");
            receive(chat, ok(request("list_sessions"), "list_sessions", json!({"sessions":[]})), cx);
            assert!(chat.hosts.list[0].sessions.is_empty());
            assert!(chat.session.selected.is_none(), "the missing session is no longer open");
            assert!(matches!(chat.shown().rows(), [crate::transcript::Row::Notice { text, .. }] if text == "The session was deleted or archived."));
        });
}

/// The report: after a hub restart the open session showed "This
/// session's worker stopped." while it ran. When its machine lists it
/// running again, the view reattaches and the banner goes.
#[gpui_kit::test]
fn a_session_listed_running_again_after_a_hub_restart_is_not_shown_stopped(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    let update = |revision: u64, runtime: Value| {
        json!({"type": "session_updated", "revision": revision, "session": {"sessionId": "s1",
                "name": null, "cwd": "/p", "status": "running", "owner": "server",
                "attachment": "rpc", "runtimeInstanceId": runtime,
                "lastActiveAt": "2026-11-28T10:00:00.000Z"}})
    };
    let receive = |message: Value, cx: &mut TestAppContext| {
        cx.update_window(window, |_, _, cx| {
            chat.update(cx, |chat, cx| {
                for event in chat.hosts.receive(0, message) {
                    chat.on_hub_event(0, event, cx);
                }
            })
        })
        .unwrap();
        draw(cx, window);
    };
    // No hub link: requests stay in the outbox, where the test reads them.
    chat.update(cx, |chat, _| chat.links.clear());
    cx.simulate_keystrokes(window, "a");
    receive(update(2, Value::Null), cx);
    assert!(chat.read_with(cx, |chat, _| chat.session.worker_stopped));
    cx.update_window(window, |_, window, cx| {
        chat.read(cx).root_focus.clone().focus(window, cx)
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "b");
    receive(update(3, json!("r2")), cx);
    chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), "a"));
    chat.update(cx, |chat, _| {
        assert!(!chat.session.worker_stopped, "the banner went");
        let sent = chat.hosts.take_outbox(0);
        assert!(
            sent.iter()
                .any(|m| m["type"] == "attach_session" && m["sessionId"] == "s1"),
            "reattached: {sent:?}"
        );
    });
}
