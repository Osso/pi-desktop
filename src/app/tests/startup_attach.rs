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
        chat.watch_local_server(
            || anyhow::bail!("Pi is not installed"),
            || anyhow::bail!("the server is not running"),
            cx,
        );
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
fn the_local_server_error_follows_the_server_without_a_restart(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.watch_local_server(
            || anyhow::bail!("not started yet"),
            || {
                anyhow::ensure!(RUNNING.load(Ordering::SeqCst), "the server is not running");
                Ok(())
            },
            cx,
        );
    });
    cx.run_until_parked();
    // Late start, stop, start again; an unchanged outage keeps its first reason.
    for (running, reason) in [
        (false, Some("not started yet")),
        (true, None),
        (false, Some("the server is not running")),
        (true, None),
    ] {
        RUNNING.store(running, Ordering::SeqCst);
        cx.background_executor
            .advance_clock(crate::app::LOCAL_SERVER_POLL);
        cx.run_until_parked();
        draw(cx, window);
        chat.update(cx, |chat, _| {
            assert_eq!(chat.local_server_error.as_deref(), reason);
        });
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        assert_eq!(
            visual.debug_bounds("local-server-error").is_some(),
            reason.is_some()
        );
    }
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
fn ctrl_m_targets_only_the_session_it_started(cx: &mut TestAppContext) {
    for (target, runtime, expected) in [("fresh", "r2", 1), ("s1", "r1", 0)] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts.list[0].local = true;
            chat.leave_session(cx);
            chat.reset_session_view(cx);
            chat.hosts.take_outbox(0);
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-m");
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let start = frames
            .iter()
            .find(|frame| frame["type"] == "start_session")
            .unwrap();
        let session = json!({"sessionId":"fresh","cwd":"/p","status":"running",
            "owner":"server","attachment":"rpc","runtimeInstanceId":"r2"});
        apply_frame(
            &chat,
            cx,
            ok(&start["id"], "start_session", json!({"session":session})),
        );
        let frames = chat.update(cx, |chat, cx| {
            chat.select_session_row(0, target, cx);
            chat.hosts.take_outbox(0)
        });
        let attach = frames
            .iter()
            .find(|frame| frame["type"] == "attach_session" && frame["sessionId"] == target)
            .unwrap();
        let snapshot = json!({"get_messages":{"messages":[]}});
        apply_frame(
            &chat,
            cx,
            build_attach_reply(&attach["id"], runtime, snapshot),
        );
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let models: Vec<_> = frames
            .iter()
            .filter(|frame| frame["command"]["type"] == "get_available_models")
            .collect();
        assert_eq!(models.len(), expected, "{target}: {frames:?}");
        assert!(models.iter().all(|frame| frame["sessionId"] == "fresh"));
    }
}

#[gpui_kit::test]
fn an_ended_session_resumes_once_and_does_not_reopen_after_switching(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.links.clear();
            let ended = json!({"sessionId":"ended", "cwd":"/p", "status":"ended", "owner":"server", "runtimeInstanceId":"old-worker"});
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
    let (entries, restarts) = chat.update(cx, |chat, _| {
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
                "get_entries",
                "get_agents",
                "get_state",
                "get_session_stats",
                "get_commands"
            ]
        );
        assert_eq!(sent[0]["command"]["customType"], "supervisor-status");
        assert_eq!(sent[1]["command"]["customType"], "server_restart");
        (sent[0].clone(), sent[1].clone())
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
    let notices = ok(
        &restarts["command"]["id"],
        "get_entries",
        json!({"entries":[{
            "type":"custom", "customType":"server_restart", "id":"restart", "timestamp":1_795_755_690_000_i64, "data":{"reason":"server"}
        }]}),
    );
    receive(
        ok(&restarts["id"], "session_rpc", json!({"response": notices})),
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
                Row::Restart("Pi server restarted this session"),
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

/// Hand `reply` of link `account` to the window, as `ChatView::receive` does.
fn deliver(
    chat: &mut ChatView,
    account: usize,
    reply: Value,
    cx: &mut gpui_kit::Context<ChatView>,
) {
    for event in chat.hosts.receive(account, reply) {
        if !matches!(event, crate::server::Event::HubOnline) {
            chat.on_hub_event(account, event, cx);
        }
    }
}

/// `--session aso:s1` while the hub does not answer.
#[gpui_kit::test]
fn startup_opens_an_own_session_without_the_hub(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    let sent = chat.update(cx, |chat, cx| {
        chat.session.selected = None;
        chat.links.clear();
        chat.open_on_start = Some(("aso".into(), "s1".into()));
        chat.hosts = Hosts::new("agent-server", "aso");
        let direct = chat.hosts.add_direct("aso");
        chat.hosts.connected(0);
        chat.hosts.connected(direct);
        let hello = chat.hosts.take_outbox(direct).remove(0);
        let data = json!({"version":1,"hostId":"aso"});
        deliver(chat, direct, ok(&hello["id"], "hello", data), cx);
        let lists = chat.hosts.take_outbox(direct);
        let list = lists.iter().find(|c| c["type"] == "list_sessions").unwrap();
        let session = json!({"sessionId":"s1", "cwd":"/app", "status":"running", "owner":"server", "attachment":"rpc", "runtimeInstanceId":"r1"});
        deliver(chat, direct, ok(&list["id"], "list_sessions", json!({"sessions":[session]})), cx);
        chat.hosts.take_outbox(direct)
    });
    let attach = sent.iter().find(|c| c["type"] == "attach_session").unwrap();
    assert_eq!(attach["sessionId"], "s1");
}
