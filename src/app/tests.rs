use super::ChatView;
use super::questions_panel::step_option;
use crate::server::Hosts;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, WindowOptions};
use serde_json::{Value, json};

fn ok(id: &Value, command: &str, data: Value) -> Value {
    json!({"type": "response", "id": id, "command": command, "success": true, "data": data})
}

fn startup_requests(cx: &mut TestAppContext, status: &str, sessions_first: bool) -> Vec<Value> {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.selected = None;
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

/// The hub agent-server online, its running session s1 attached.
fn attached_hub() -> Hosts {
    let mut hosts = Hosts::new("agent-server", "elsewhere");
    hosts.connected(0);
    let hello = hosts.take_outbox(0).remove(0);
    let hello_data = json!({"version": 1, "hostId": "agent-server"});
    hosts.receive(0, ok(&hello["id"], "hello", hello_data));
    let lists = hosts.take_outbox(0);
    let machines = json!({"machines": [{"hostId": "agent-server", "status": "online"}]});
    hosts.receive(0, ok(&lists[0]["id"], "list_machines", machines));
    let session = json!({"sessionId": "s1", "name": null, "cwd": "/p", "status": "running",
            "owner": "server", "attachment": "rpc", "runtimeInstanceId": "r1",
            "lastActiveAt": "2026-11-28T10:00:00.000Z"});
    let sessions = json!({"sessions": [session.clone()], "revision": 1});
    hosts.receive(0, ok(&lists[1]["id"], "list_sessions", sessions));
    hosts.attach(0, "s1").unwrap();
    let attach = hosts.take_outbox(0).remove(0);
    let attached = json!({"session": session, "runtimeInstanceId": "r1", "firstSequence": 0,
            "mode": "control"});
    hosts.receive(0, ok(&attach["id"], "attach_session", attached));
    hosts.take_outbox(0);
    hosts
}

/// The chat window with session s1 of [`attached_hub`] open and loaded.
pub(super) fn open_chat(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| {
                let mut chat = ChatView::without_hub(None, window, cx);
                chat.hosts = attached_hub();
                chat.selected = Some(super::hosts::Selected {
                    host: 0,
                    session_id: "s1".into(),
                });
                chat
            })
        })
        .expect("open test window")
    })
}

pub(super) fn draw(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
}

/// Press at `at` on the drawn frame, apply `change`, then release in the
/// same update: no repaint between them, as when the release arrives
/// before the next frame. (Test mode redraws a dirty window after every
/// update, so a change in a separate update never leaves a stale frame.)
pub(super) fn click_before_repaint(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    chat: &Entity<ChatView>,
    at: gpui_kit::Point<gpui_kit::Pixels>,
    change: impl FnOnce(&mut ChatView, &mut gpui_kit::Context<ChatView>),
) {
    let button = gpui_kit::MouseButton::Left;
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_mouse_down(at, button, Default::default());
    visual
        .update_window(window, |_, window, cx| {
            chat.update(cx, change);
            let up = gpui_kit::MouseUpEvent {
                position: at,
                button,
                modifiers: Default::default(),
                click_count: 1,
            };
            window.dispatch_event(gpui_kit::PlatformInput::MouseUp(up), cx);
        })
        .unwrap();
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
            assert_eq!(chat.selected.as_ref().unwrap().session_id, "s1");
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
            assert!(!chat.loading);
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
        assert!(chat.loading);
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
        assert!(!chat.loading);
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
        assert!(chat.main.is_running());
        assert!(
            chat.footer.model_label().is_none(),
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
        assert!(chat.main.is_running());
        assert_eq!(chat.footer.model_label().as_deref(), Some("current-model"));
        assert_eq!(chat.footer.thinking(), Some("high"));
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
            let reply = ok(
                &attach["id"],
                "attach_session",
                json!({"mode": "control",
                "runtimeInstanceId": "r1", "firstSequence": 0, "snapshot": {
                    "get_messages": {"messages": []}, "get_agents": agents
                }}),
            );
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

/// The report: Esc on a tool approval prompt stopped the whole turn
/// (the window's own Esc handler runs before the dialog's) and left the
/// prompt open. Esc now answers the dialog with its cancellation.
#[gpui_kit::test]
fn esc_cancels_a_dialog_shown_during_a_turn_instead_of_aborting_it(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.main.set_running(true);
        chat.main
            .apply(&json!({"type": "extension_ui_request", "id": "d1",
                "method": "select", "title": "Approve bash?", "options": ["Allow once", "Deny"]}));
    });
    draw(cx, window);
    assert!(chat.read_with(cx, |chat, _| chat.dialog.is_some()));

    cx.simulate_keystrokes(window, "escape");
    chat.read_with(cx, |chat, _| {
        assert!(chat.dialog.is_none(), "the panel closed");
        assert!(
            chat.main.active_dialog().is_none(),
            "the dialog was answered"
        );
    });
}

#[gpui_kit::test]
fn releasing_a_click_on_a_replacement_question_does_not_select_its_option(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        for id in ["first", "second"] {
            chat.main.apply(
                &json!({"type":"extension_ui_request", "method":"questions", "id":id,
                    "questions":[{"question":id,"options":[{"label":"Yes"}]}]}),
            );
        }
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let at = visual.debug_bounds("question-choice-0-0").unwrap().center();
    visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
    chat.update(&mut visual, |chat, cx| {
        chat.main.close_questions("first");
        cx.notify();
    });
    draw(&mut visual, window);
    assert!(
        visual
            .debug_bounds("question-choice-0-0")
            .unwrap()
            .contains(&at)
    );
    visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
    let selected = |visual: &gpui_kit::VisualTestContext| {
        chat.read_with(visual, |chat, _| {
            let form = &chat.questions.as_ref().unwrap().form;
            assert_eq!(form.request.id, "second");
            form.is_selected(0, "Yes")
        })
    };
    assert!(!selected(&visual));
    visual.simulate_click(at, Default::default());
    assert!(selected(&visual));
}

#[gpui_kit::test]
fn a_dismissed_questions_form_cannot_answer_cancel_or_abort_before_repaint(
    cx: &mut TestAppContext,
) {
    for key in ["ctrl-enter", "escape"] {
        check_withdrawn_question_key(cx, key);
    }
}

fn check_withdrawn_question_key(cx: &mut TestAppContext, key: &str) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.main.apply(&json!({"type":"agent_start"}));
            for id in ["first", "second"] {
                chat.main.apply(&json!({"type":"extension_ui_request", "method":"questions", "id":id, "questions":[{"question":id}]}));
            }
            cx.notify();
        });
    draw(cx, window);
    cx.simulate_input(window, "old answer");
    draw(cx, window);
    chat.update(cx, |chat, _| {
        chat.main
            .apply(&json!({"type":"extension_ui_dismiss", "id":"first"}));
    });
    cx.simulate_keystrokes(window, key);
    let sent = |cx: &mut TestAppContext| chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let frames = sent(cx);
    assert!(frames.is_empty(), "{key} sent {frames:?} after dismissal");
    chat.read_with(cx, |chat, _| {
        assert!(chat.main.is_running());
        assert_eq!(chat.main.active_questions().unwrap().id, "second");
    });
    draw(cx, window);
    cx.simulate_input(window, "new answer");
    cx.simulate_keystrokes(window, "ctrl-enter");
    let frames = sent(cx);
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0]["command"],
        json!({"type":"extension_ui_response", "id":"second", "answers":{"second":"new answer"}})
    );
}

/// The report: with an `ask_questions` form above the composer, typing
/// "run 2 tests" in the composer picked option 2 and lost the "2".
/// Digits pick options only while the form has the keyboard.
#[gpui_kit::test]
fn digits_typed_in_the_composer_stay_text_while_a_questions_form_shows(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.main
            .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "questions": [{"question": "Which?",
                "options": [{"label": "A"}, {"label": "B"}]}]}));
    });
    draw(cx, window);
    let picked = |cx: &mut TestAppContext| {
        chat.read_with(cx, |chat, _| {
            let form = &chat.questions.as_ref().unwrap().form;
            form.is_selected(0, "B")
        })
    };
    cx.update_window(window, |_, window, cx| {
        let input = chat.read(cx).input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    })
    .unwrap();
    draw(cx, window);

    cx.simulate_keystrokes(window, "2");
    let typed = chat.read_with(cx, |chat, cx| chat.input.read(cx).value().to_string());
    assert_eq!(typed, "2");
    assert!(!picked(cx));

    // In the form itself the digit picks.
    cx.update_window(window, |_, window, cx| {
        let other = chat.read(cx).questions.as_ref().unwrap().inputs[0].clone();
        other.update(cx, |input, cx| input.focus(window, cx));
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "2");
    assert!(picked(cx));
}

#[gpui_kit::test]
fn up_and_down_move_the_caret_in_a_free_text_question(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.main.apply(
            &json!({"type":"extension_ui_request", "id":"notes", "method":"questions",
                "questions":[{"question":"Release notes?"}]}),
        );
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "a shift-enter b");
    draw(cx, window);
    cx.simulate_keystrokes(window, "up x down y");
    chat.read_with(cx, |chat, cx| {
        let panel = chat.questions.as_ref().unwrap();
        assert_eq!(panel.inputs[0].read(cx).value(), "ax\nby");
    });
}

#[gpui_kit::test]
fn typing_digits_in_an_answer_does_not_pick_another_questions_option(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    for (method, options) in [("free", json!([])), ("other", json!([{"label":"Default"}]))] {
        chat.update(cx, |chat, cx| {
                chat.main.apply(&json!({"type":"extension_ui_request", "id":method, "method":"questions",
                    "questions":[{"question":"Version?", "options":options}, {"question":"Target?", "options":[{"label":"A"}, {"label":"B"}]}]}));
                cx.notify();
            });
        draw(cx, window);
        cx.simulate_keystrokes(window, "v");
        draw(cx, window);
        cx.simulate_keystrokes(window, "2");
        chat.read_with(cx, |chat, cx| {
            let panel = chat.questions.as_ref().unwrap();
            assert_eq!(panel.inputs[0].read(cx).value(), "v2", "{method}");
            assert!(!panel.form.is_selected(1, "B"));
        });
        cx.simulate_keystrokes(window, "escape");
        draw(cx, window);
    }
}

#[gpui_kit::test]
fn switching_projects_does_not_show_the_previous_git_branch_while_loading(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let project = |branch: &str| {
        let path = root.path().join(branch);
        std::fs::create_dir_all(path.join(".git")).unwrap();
        std::fs::write(
            path.join(".git/HEAD"),
            format!("ref: refs/heads/{branch}\n"),
        )
        .unwrap();
        path.display().to_string()
    };
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let host = &mut chat.hosts.list[0];
        host.local = true;
        host.sessions[0].cwd = project("first-branch");
        let mut second = host.sessions[0].clone();
        second.session_id = "s2".into();
        second.cwd = project("second-branch");
        host.sessions.push(second);
        chat.refresh_footer(cx);
        assert_eq!(chat.branch.as_deref(), Some("first-branch"));
        chat.open_session(0, "s2", cx);
        assert!(chat.loading);
        assert!(chat.branch.is_none());
        let request = chat
            .hosts
            .take_outbox(0)
            .into_iter()
            .find(|frame| frame["type"] == "attach_session")
            .unwrap();
        let response = ok(
            &request["id"],
            "attach_session",
            json!({"mode":"control", "runtimeInstanceId":"r2", "firstSequence":0,
                "snapshot":{"get_messages":{"messages":[]}}}),
        );
        for event in chat.hosts.receive(0, response) {
            chat.on_hub_event(0, event, cx);
        }
        assert_eq!(chat.branch.as_deref(), Some("second-branch"));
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
            assert!(chat.selected.is_some());
            assert!(matches!(chat.shown().rows(), [crate::transcript::Row::User(text, _)] if text == "Old transcript"));
            chat.hosts.connected(0);
            let hello = chat.hosts.take_outbox(0).remove(0);
            chat.links = vec![Default::default()];
            receive(chat, ok(&hello["id"], "hello", json!({"version":1, "hostId":"agent-server"})), cx);
            chat.links.clear(); // Keep the simulated hub's requests in its outbox.
            let lists = chat.hosts.take_outbox(0);
            let request = |kind: &str| &lists.iter().find(|f| f["type"] == kind).unwrap()["id"];
            receive(chat, ok(request("list_machines"), "list_machines", json!({"machines":[{"hostId":"agent-server", "status":"online"}]})), cx);
            assert!(chat.selected.is_some(), "machine status alone does not remove a session");
            receive(chat, ok(request("list_sessions"), "list_sessions", json!({"sessions":[]})), cx);
            assert!(chat.hosts.list[0].sessions.is_empty());
            assert!(chat.selected.is_none(), "the missing session is no longer open");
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
    assert!(chat.read_with(cx, |chat, _| chat.worker_stopped));
    cx.update_window(window, |_, window, cx| {
        chat.read(cx).root_focus.clone().focus(window, cx)
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "b");
    receive(update(3, json!("r2")), cx);
    chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), "a"));
    chat.update(cx, |chat, _| {
        assert!(!chat.worker_stopped, "the banner went");
        let sent = chat.hosts.take_outbox(0);
        assert!(
            sent.iter()
                .any(|m| m["type"] == "attach_session" && m["sessionId"] == "s1"),
            "reattached: {sent:?}"
        );
    });
}

/// A work-entry click drawn before the shown transcript shrank (here
/// another agent's, empty) names rows that are gone: it changes nothing.
#[gpui_kit::test]
fn a_row_click_drawn_for_rows_that_are_gone_is_ignored(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        for i in 0..4 {
            chat.apply_rpc(
                json!({"type": "message_end", "message": {"role": "assistant", "content": [
                        {"type": "text", "text": format!("step {i}")},
                        {"type": "toolCall", "id": format!("bash-{i}"), "name": "bash",
                            "arguments": {"command": "true"}}]}}),
                cx,
            );
        }
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let last = chat.read_with(&visual, |chat, _| chat.shown().rows().len() - 1);
    let at = visual
        .debug_bounds(Box::leak(format!("work-entry-{last}").into_boxed_str()))
        .expect("last tool row shown")
        .center();
    click_before_repaint(cx, window, &chat, at, |chat, cx| {
        chat.open_agent_transcript(Some("child-x".into()), cx)
    });
    chat.read_with(cx, |chat, _| {
        assert!(chat.shown().rows().is_empty());
        assert!(!chat.expanded.contains("bash-3"));
    });
}

#[gpui_kit::test]
fn a_read_result_image_is_visible_only_while_the_tool_is_expanded(cx: &mut TestAppContext) {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR4nGP4z8DwHwQBEPgD/U6VwW8AAAAASUVORK5CYII=";
    let directory = tempfile::tempdir().unwrap();
    let remote_path = directory.path().join("remote.png");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            assert!(!chat.hosts.list[0].local);
            assert!(!remote_path.exists());
            chat.apply_rpc(
                json!({"type": "message_end", "message": {"role": "assistant", "content": [
                    {"type": "toolCall", "id": "read-1", "name": "read", "arguments": {"path": remote_path}}
                ]}}),
                cx,
            );
            chat.apply_rpc(
                json!({"type": "tool_execution_end", "toolCallId": "read-1", "toolName": "read",
                    "isError": false, "result": {"content": [
                        {"type": "text", "text": "Read image file [image/png]"},
                        {"type": "image", "mimeType": "image/png", "data": PNG}
                    ]}}),
                cx,
            );
            cx.notify();
        });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("read-result-image-0").is_none());

    visual.simulate_keystrokes("ctrl-o");
    visual.run_until_parked();
    draw(&mut visual, window);
    let image = visual
        .debug_bounds("read-result-image-0")
        .expect("expanded Read card shows the returned image");
    assert!(image.size.width > gpui_kit::px(0.));
    assert!(image.size.height > gpui_kit::px(0.));

    visual.simulate_keystrokes("ctrl-o");
    visual.run_until_parked();
    draw(&mut visual, window);
    assert!(visual.debug_bounds("read-result-image-0").is_none());
}

#[gpui_kit::test]
fn closing_sessions_shows_a_reply_received_while_the_transcript_was_hidden(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    cx.update(super::picker::bind_keys);
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_keystrokes("ctrl-l");
    chat.update(&mut visual, |chat, cx| {
            assert!(chat.sessions_view().is_some());
            chat.apply_rpc(json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Reply while searching"}]}}), cx);
            cx.notify();
        });
    draw(&mut visual, window);
    assert!(visual.debug_bounds("message-text-0").is_none());
    visual.simulate_keystrokes("escape");
    draw(&mut visual, window);
    assert!(visual.debug_bounds("message-text-0").is_some());
    chat.read_with(&visual, |chat, _| assert!(matches!(chat.shown().rows(), [crate::transcript::Row::Text(text)] if text == "Reply while searching")));
}

/// The report: after Ctrl+L, typed text did not reach the search field
/// until it was clicked: the hidden questions form gave the keyboard
/// back to the composer. It now filters at once.
#[gpui_kit::test]
fn typing_after_ctrl_l_filters_the_sessions_list(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update(|cx| {
        super::picker::bind_keys(cx);
        super::sessions_view::bind_keys(cx);
    });
    // An open questions form: the sessions list hides it.
    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.main
            .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "toolCallId": "call-1",
                "questions": [{"question": "Which?", "options": [{"label": "A"}]}]}));
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l");
    draw(cx, window);
    cx.simulate_keystrokes(window, "z z");
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        let view = chat.sessions_view().expect("the sessions list is shown");
        assert_eq!(view.filter.read(cx).value(), "zz");
        assert_eq!(
            chat.input.read(cx).value(),
            "",
            "nothing went to the composer"
        );
    });
}

#[gpui_kit::test]
fn a_background_dialog_does_not_take_focus_from_session_search(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update(super::picker::bind_keys);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l");
    draw(cx, window);
    let request = |id: &str| json!({"type": "extension_ui_request", "id": id, "method": "input", "title": "Name?"});
    let mut deliver = |event: Value, keys: &str| {
        chat.update(cx, |chat, cx| {
            chat.main.apply(&event);
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, keys);
    };
    deliver(request("first"), "a");
    deliver(json!({"type":"extension_ui_dismiss", "id":"first"}), "b");
    deliver(request("second"), "c");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.sessions_view().unwrap().filter.read(cx).value(), "abc")
    });
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    cx.simulate_keystrokes(window, "x enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert!(
        frames
            .iter()
            .any(|f| f["command"]["id"] == "second" && f["command"]["value"] == "x"),
        "{frames:?}"
    );
}

#[gpui_kit::test]
fn clicked_prompt_ignores_superseded_failure_and_navigates_to_newer_selection(
    cx: &mut TestAppContext,
) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.links.clear();
            let session = chat.selected.clone().unwrap();
            let message = |at: u64| json!({"role":"user","timestamp":at,"content":"again"});
            let request = |chat: &mut ChatView, at, cx: &mut gpui_kit::Context<ChatView>| {
                chat.request_message_rollback(&session, &crate::tree::PromptKey::from_message(&message(at)).unwrap(), cx);
                chat.hosts.take_outbox(0).into_iter().find(|f| f["command"]["type"] == "get_tree").unwrap()["command"]["id"].clone()
            };
            let first = request(chat, 1, cx);
            let second = request(chat, 2, cx);
            let before = chat.main.rows().to_vec();
            chat.on_picker_event(&json!({"id":first,"type":"response","command":"get_tree","success":false,"error":"old response"}), cx);
            assert_eq!(chat.main.rows(),before);
            let tree = json!([{"entry":{"type":"message","id":"first","message":message(1)},"children":[{"entry":{"type":"message","id":"second","message":message(2)},"children":[]}]}]);
            chat.on_picker_event(&json!({"id":second,"type":"response","command":"get_tree","success":true,"data":{"tree":tree.to_string(),"leafId":"second","branchSummarySkipPrompt":true}}), cx);
            let out = chat.hosts.take_outbox(0);
            assert_eq!(out.len(),1);
            assert_eq!(out[0]["command"]["type"],"navigate_tree");
            assert_eq!(out[0]["command"]["entryId"],"second");
        });
}

/// The report: no way to roll a conversation back. Esc twice on an idle
/// session opens the TUI's rollback picker: only the user messages, and
/// a pick sends `navigate_tree` to that message.
#[gpui_kit::test]
fn a_double_escape_opens_the_rollback_picker_of_user_messages(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    cx.simulate_keystrokes(window, "escape escape");
    let request = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let request = request
        .iter()
        .find(|m| m["command"]["type"] == "get_tree")
        .unwrap_or_else(|| panic!("get_tree sent: {request:?}"))
        .clone();
    let user = |id: &str, text: &str, children: Value| {
        json!({"entry": {"type": "message", "id": id,
                "message": {"role": "user", "content": text}}, "children": children})
    };
    let reply = json!({"entry": {"type": "message", "id": "a1", "message": {"role": "assistant",
            "content": [{"type": "text", "text": "Done."}], "stopReason": "stop"}},
            "children": [user("u2", "now the tests", json!([]))]});
    let tree = json!([user("u1", "fix the bug", json!([reply]))]);
    let response = json!({"type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1",
            "sequence": 1, "event": {"type": "response", "id": request["command"]["id"], "command": "get_tree",
            "success": true, "data": {"tree": tree, "leafId": "u2"}}});
    let Some(crate::host::Incoming::Event(response)) =
        crate::host::decode_line(&serde_json::to_vec(&response).unwrap())
    else {
        panic!("expected a decoded tree response");
    };
    cx.update_window(window, |_, _, cx| {
        chat.update(cx, |chat, cx| {
            for event in chat.hosts.receive(0, response) {
                chat.on_hub_event(0, event, cx);
            }
        })
    })
    .unwrap();
    draw(cx, window);
    chat.read_with(cx, |chat, _| {
        assert_eq!(
            chat.picker_labels(),
            ["user: fix the bug", "user: now the tests"]
        );
    });
}

#[gpui_kit::test]
fn an_empty_inbox_does_not_display_the_sessions_question(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.main.apply(&json!({"type":"extension_ui_request", "id":"local", "method":"questions", "questions":[{"question":"Which build?"}]}));
            cx.notify();
        });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("question-text-0").is_some());
    visual.simulate_keystrokes("a");
    visual.update(|window, cx| chat.update(cx, |chat, cx| chat.toggle_inbox_view(window, cx)));
    draw(&mut visual, window);
    assert!(
        visual.debug_bounds("question-text-0").is_none(),
        "no Inbox item is selected"
    );
    visual.simulate_keystrokes("ctrl-enter");
    chat.read_with(&visual, |chat, _| {
        assert!(
            chat.main.active_questions().is_some(),
            "a hidden answer must not be submitted"
        )
    });
    visual.simulate_keystrokes("escape");
    draw(&mut visual, window);
    assert!(
        visual.debug_bounds("question-text-0").is_some(),
        "the transcript request is still pending"
    );
    visual.simulate_keystrokes("b");
    chat.read_with(&visual, |chat, cx| {
        assert_eq!(
            chat.questions.as_ref().unwrap().inputs[0].read(cx).value(),
            "ab"
        )
    });
}

/// The report: a question's text could not be copied. A drag over it
/// selects it, and Ctrl+C copies it.
#[gpui_kit::test]
fn a_question_text_can_be_selected_and_copied(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let questions = json!([{"question": "Load the extension via vivaldi://extensions?",
            "options": [{"label": "Worked", "description": "the sign-in passed"}]}]);
    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.main
            .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "toolCallId": "call-1", "questions": questions}));
    });
    draw(cx, window);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    let text = cx.debug_bounds("question-text-0").expect("question text");
    let (start, end) = (
        gpui::point(text.left() + gpui::px(1.), text.center().y),
        gpui::point(text.right() - gpui::px(1.), text.center().y),
    );
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    cx.simulate_mouse_move(end, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    cx.simulate_mouse_up(end, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    // Copy is Cmd+C on macOS, Ctrl+C elsewhere.
    cx.simulate_keystrokes("secondary-c");
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(
        copied.as_deref(),
        Some("Load the extension via vivaldi://extensions?")
    );
}

#[gpui_kit::test]
fn closing_one_listed_question_shows_the_next_without_answering_either(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.links.clear();
            for (revision, id) in [(10, "first"), (11, "second")] {
                chat.hosts.receive(0, json!({"type":"question_updated", "revision":revision, "question":{
                    "questionId":id, "sessionId":"s1", "createdAt":revision, "review":"none", "state":"pending", "questions":[{"question":id}]}}));
            }
            cx.notify();
        });
    draw(cx, window);
    let shown = |cx: &TestAppContext| {
        chat.read_with(cx, |chat, _| {
            chat.questions.as_ref().map(|p| p.form.request.id.clone())
        })
    };
    assert_eq!(shown(cx).as_deref(), Some("first"));
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    assert_eq!(shown(cx).as_deref(), Some("second"));
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    assert_eq!(shown(cx), None);
    chat.update(cx, |chat, _| {
        assert_eq!(chat.hosts.inbox_count(), 2);
        assert!(
            !chat
                .hosts
                .take_outbox(0)
                .iter()
                .any(|f| f["type"] == "answer_question")
        );
    });
}

#[gpui_kit::test]
fn cycling_between_listed_questions_does_not_copy_an_answer_to_another_session(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            for (revision, session) in [(10, "build"), (11, "release")] {
                chat.hosts.receive(0, json!({"type":"question_updated", "revision":revision, "question":{
                    "questionId":format!("{session}:q"), "sessionId":session, "toolCallId":"call-1", "createdAt":revision, "state":"pending", "review":"none", "questions":[{"question":"Notes?"}]}}));
            }
            chat.open_next_question(cx);
        });
    draw(cx, window);
    cx.simulate_keystrokes(window, "d r a f t");
    let displayed = |cx: &TestAppContext| {
        chat.read_with(cx, |chat, cx| {
            let panel = chat.questions.as_ref().unwrap();
            (
                panel.form.request.id.clone(),
                panel.inputs[0].read(cx).value().to_string(),
            )
        })
    };
    assert_eq!(displayed(cx), ("build:q".into(), "draft".into()));
    chat.update(cx, |chat, cx| chat.open_next_question(cx));
    draw(cx, window);
    assert_eq!(displayed(cx), ("release:q".into(), String::new()));
}

#[gpui_kit::test]
fn another_sessions_or_child_agents_question_cannot_inherit_a_live_draft(cx: &mut TestAppContext) {
    for (session, agent) in [("other", None), ("s1", Some("worker"))] {
        assert_inbox_question_starts_blank(cx, session, agent);
    }
}

fn assert_inbox_question_starts_blank(cx: &mut TestAppContext, session: &str, agent: Option<&str>) {
    let (window, chat) = open_chat(cx);
    let id = format!("{session}:listed");
    let questions = json!([{"question":"Notes?"}]);
    chat.update(cx, |chat, cx| {
            chat.main.apply(&json!({"type":"extension_ui_request", "id":"q", "method":"questions", "toolCallId":"call-1", "questions":questions}));
            chat.hosts.receive(0, json!({"type":"question_updated", "revision":10, "question":{
                "questionId":id, "sessionId":session, "agentId":agent, "toolCallId":"call-1", "state":"pending", "review":"escalated", "questions":questions}}));
            cx.notify();
        });
    draw(cx, window);
    cx.simulate_keystrokes(window, "x");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(
            chat.questions.as_ref().unwrap().inputs[0].read(cx).value(),
            "x"
        )
    });
    chat.update(cx, |chat, cx| chat.open_next_question(cx));
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        let panel = chat.questions.as_ref().unwrap();
        assert_eq!(panel.form.request.id, id);
        assert_eq!(panel.inputs[0].read(cx).value(), "");
    });
}

/// A reattach clears the session's questions queue; the request comes
/// back from the server's list as `s1:q1`, and the form was rebuilt,
/// dropping the typed answer. It now keeps the form and answers through
/// the server.
#[gpui_kit::test]
fn a_reattach_keeps_the_answer_typed_in_an_open_questions_form(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let questions = json!([{"question": "Which?", "options": [{"label": "A"}]}]);
    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.main
            .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "toolCallId": "call-1", "questions": questions}));
    });
    draw(cx, window);
    cx.update_window(window, |_, window, cx| {
        let other = chat.read(cx).questions.as_ref().unwrap().inputs[0].clone();
        other.update(cx, |input, cx| input.set_value("neither", window, cx));
    })
    .unwrap();

    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.main.restore_dialogs(&[]);
        chat.hosts.receive(
            0,
            json!({"type": "question_updated", "revision": 10,
                "question": {"questionId": "s1:q1", "sessionId": "s1", "agentId": null,
                "toolCallId": "call-1", "blocking": true, "createdAt": "2026-11-28T10:00:00Z",
                "state": "pending", "review": "none", "answerable": true,
                "questions": questions}}),
        );
    });
    draw(cx, window);

    chat.read_with(cx, |chat, cx| {
        let panel = chat.questions.as_ref().expect("the form stays open");
        assert_eq!(panel.inputs[0].read(cx).value(), "neither");
        assert_eq!(
            (panel.inbox, panel.form.request.id.as_str()),
            (Some(0), "s1:q1"),
            "answered through the server"
        );
    });
}

#[test]
fn a_dialog_and_its_server_listing_are_one_request() {
    use crate::questions::QuestionsRequest;
    let request = |id: &str, call: Option<&str>| QuestionsRequest {
        id: id.into(),
        questions: Vec::new(),
        tool_call_id: call.map(str::to_owned),
    };
    let same = super::questions_panel::same_request;
    assert!(same(&request("q1", None), &request("s1:q1", None)));
    assert!(same(&request("q1", Some("c")), &request("s1:x", Some("c"))));
    assert!(!same(&request("q1", None), &request("s1:q12", None)));
    assert!(!same(
        &request("q1", Some("c")),
        &request("s1:q1", Some("d"))
    ));
}

/// Type `text` in the composer of a session whose hub link just dropped
/// and press Enter.
fn submit_with_hub_down(
    cx: &mut TestAppContext,
    text: &str,
) -> (AnyWindowHandle, Entity<ChatView>) {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.hosts.disconnected(0, "ssh: connection reset".into());
            chat.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
            chat.submit(window, cx);
        })
    })
    .unwrap();
    draw(cx, window);
    (window, chat)
}

/// The report: a prompt sent while the hub was unreachable vanished
/// from the composer, and "Thinking..." ran on. The text goes back to
/// the composer, with nothing shown as sending.
#[gpui_kit::test]
fn a_prompt_the_hub_cannot_take_returns_to_the_composer(cx: &mut TestAppContext) {
    let (_, chat) = submit_with_hub_down(cx, "fix the bug");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "fix the bug");
        assert!(chat.sending.is_empty());
        assert!(chat.run_started.is_none());
    });
}

#[gpui_kit::test]
fn archive_cancels_the_open_turn_even_when_enter_queues(cx: &mut TestAppContext) {
    for enter_queues in [false, true] {
        let (window, chat) = open_chat(cx);
        draw(cx, window);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts.take_outbox(0);
                chat.main.set_running(true);
                chat.enter_queues = enter_queues;
                chat.input
                    .update(cx, |input, cx| input.set_value("/archive", window, cx));
                chat.submit(window, cx);
                let sent = chat.hosts.take_outbox(0);
                let types: Vec<_> = sent.iter().map(|frame| &frame["command"]["type"]).collect();
                assert_eq!(types, [&json!("abort"), &json!("prompt")]);
                assert_eq!(sent[1]["command"]["message"], "/archive");
                for frame in sent {
                    assert_eq!(frame["sessionId"], "s1");
                    assert_eq!(frame["runtimeInstanceId"], "r1");
                }
                assert!(chat.sending.is_empty());
            });
        })
        .unwrap();
    }
}

/// A `!command` the hub cannot take ends its card instead of running forever.
#[gpui_kit::test]
fn a_shell_command_the_hub_cannot_take_does_not_stay_running(cx: &mut TestAppContext) {
    use crate::transcript::{Row, ToolStatus};
    let (_, chat) = submit_with_hub_down(cx, "!ls");
    chat.read_with(cx, |chat, _| {
        let shell = chat
            .main
            .rows()
            .iter()
            .find_map(|row| match row {
                Row::Tool(tool) if tool.name == "bash" => Some(tool),
                _ => None,
            })
            .expect("shell card");
        assert_eq!(shell.status, ToolStatus::Error);
        let (reason, exit_code) = crate::worklog::bash_result(shell);
        assert!(reason.contains("ssh: connection reset"), "{reason}");
        assert_eq!(exit_code, None, "no process exit code was reported");
    });
}

/// Esc in the model picker during a turn closes the picker; it stopped
/// the turn and left the picker open.
#[gpui_kit::test]
fn esc_closes_a_picker_opened_during_a_turn_instead_of_aborting_it(cx: &mut TestAppContext) {
    use crate::picker::{Picker, PickerKind};
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.main.set_running(true);
        let picker = Picker::new(PickerKind::Model, Vec::new(), None);
        chat.picker = Some(super::picker::PickerState::Pending(picker));
    });
    draw(cx, window);
    draw(cx, window);
    assert!(chat.read_with(cx, |chat, _| chat.picker.is_some()));

    cx.simulate_keystrokes(window, "escape");
    assert!(chat.read_with(cx, |chat, _| chat.picker.is_none()));
}

/// A `/tree` summary still running in the session that was left made
/// Esc in the next session send `abort_branch_summary`, not `abort`.
#[gpui_kit::test]
fn esc_in_the_next_session_aborts_its_turn_after_leaving_a_summary(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.summarizing = true;
        chat.reset_session_view(cx);
        chat.main.set_running(true);
    });
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| window.focus(&chat.root_focus, cx));
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "escape");
    let sent = chat.read_with(cx, |chat, _| chat.hosts.unanswered_rpc_types());
    assert_eq!(sent, ["abort"]);
}

/// The report: a machine or project in the sessions list could not be
/// folded. A click on its header folds it, a second click unfolds it.
#[gpui_kit::test]
fn a_click_on_a_sessions_list_header_folds_and_unfolds_it(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| chat.toggle_sessions_view(window, cx));
    })
    .unwrap();
    draw(cx, window);
    let shown =
        |cx: &mut TestAppContext| chat.read_with(cx, |chat, cx| chat.filtered_entries(cx).len());
    assert_eq!(shown(cx), 1);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    for (header, after) in [
        ("project-header-agent-server-/p", 0),
        ("project-header-agent-server-/p", 1),
        ("machine-header-agent-server", 0),
    ] {
        let bounds = cx.debug_bounds(header).expect(header);
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
        assert_eq!(shown(&mut cx), after, "after a click on {header}");
        assert_eq!(
            cx.debug_bounds("session-entry-s1").is_some(),
            after == 1,
            "row visibility after clicking {header}"
        );
        assert!(
            cx.debug_bounds("session-match-count-1").is_some(),
            "folding a group does not change the search count"
        );
    }
    // The folded machine keeps its header; its project's is hidden.
    assert!(cx.debug_bounds("machine-header-agent-server").is_some());
    assert!(cx.debug_bounds("project-header-agent-server-/p").is_none());
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.focus_sessions_filter(window, cx);
        })
    });
    cx.simulate_keystrokes("z z");
    assert!(cx.debug_bounds("session-match-count-0").is_some());
}

/// Open a second running session through the actual sidebar and complete its attachment.
fn switch_to_browser(
    cx: &mut gpui_kit::VisualTestContext,
    window: AnyWindowHandle,
    chat: &Entity<ChatView>,
    dialogs: Value,
) {
    use gpui_kit::test::TestWindowExt as _;

    let session = json!({"sessionId": "s2", "name": "Browser", "cwd": "/p",
            "status": "running", "owner": "server", "attachment": "rpc",
            "runtimeInstanceId": "r2"});
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0]
            .sessions
            .push(crate::server::SessionSummary::from_value(&session).unwrap());
        cx.notify();
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(800.)));
    draw(cx, window);
    cx.simulate_keystrokes("a");
    chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), "a"));
    let center = cx.update(|window, _| window.find("session:0:s2").bounds().center());
    cx.simulate_click(center, Default::default());
    cx.run_until_parked();
    draw(cx, window);
    cx.simulate_keystrokes("x");
    let attach = chat.update(cx, |chat, cx| {
        assert!(chat.loading);
        assert_eq!(chat.selected.as_ref().unwrap().session_id, "s2");
        assert_eq!(chat.input.read(cx).value(), "", "no input while loading");
        chat.hosts
            .take_outbox(0)
            .into_iter()
            .find(|frame| frame["type"] == "attach_session")
            .unwrap()
    });
    chat.update(cx, |chat, cx| {
        let reply = ok(
            &attach["id"],
            "attach_session",
            json!({"mode": "control", "session": session,
                "runtimeInstanceId": "r2", "firstSequence": 0, "snapshot": {
                    "get_messages": {"messages": []}, "pending_dialogs": dialogs}}),
        );
        for event in chat.hosts.receive(0, reply) {
            chat.on_hub_event(0, event, cx);
        }
        cx.notify();
    });
    draw(cx, window);
    cx.run_until_parked();
    chat.read_with(cx, |chat, cx| {
        assert!(!chat.loading);
        assert!(!chat.composer_pending());
        assert_eq!(chat.input.read(cx).value(), "");
    });
}

#[gpui_kit::test]
fn external_editor_return_keeps_session_search_focused(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update(super::picker::bind_keys);
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let (editor, result) = futures::channel::oneshot::channel();
    visual.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.receive_editor_result(chat.draft_owner.clone().unwrap(), result, window, cx);
        })
    });
    visual.simulate_keystrokes("ctrl-l");
    draw(&mut visual, window);
    visual.simulate_keystrokes("a");
    editor.send(Ok("Edited draft".into())).unwrap();
    visual.run_until_parked();
    visual.simulate_keystrokes("b");
    chat.read_with(&visual, |chat, cx| {
        assert_eq!(chat.sessions_view().unwrap().filter.read(cx).value(), "ab");
        assert_eq!(chat.input.read(cx).value(), "Edited draft");
    });
    visual.simulate_keystrokes("escape");
    draw(&mut visual, window);
    visual.simulate_keystrokes("x");
    chat.read_with(&visual, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Edited draftx")
    });
}

#[gpui_kit::test]
fn editor_return_after_switch_preserves_both_session_drafts(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    let (editor, result) = futures::channel::oneshot::channel();
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            let owner = chat.draft_owner.clone().unwrap();
            chat.receive_editor_result(owner, result, window, cx);
        });
    });
    switch_to_browser(&mut cx, window, &chat, json!([]));
    cx.simulate_keystrokes("b");
    editor.send(Ok("Edited in A".into())).unwrap();
    cx.run_until_parked();
    chat.read_with(&cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), "b"));
    chat.update(&mut cx, |chat, cx| chat.open_session(0, "s1", cx));
    draw(&mut cx, window);
    chat.read_with(&cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Edited in A")
    });
}

#[gpui_kit::test]
fn sidebar_switch_restores_the_composer_keyboard(cx: &mut TestAppContext) {
    use gpui_kit::Focusable as _;
    let (window, chat) = open_chat(cx);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    switch_to_browser(&mut cx, window, &chat, json!([]));
    cx.update(|window, cx| {
        assert!(
            chat.read(cx)
                .input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        );
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("paste".into()));
    });
    cx.simulate_keystrokes("secondary-v b");
    chat.read_with(&cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "pasteb")
    });
}

#[gpui_kit::test]
fn sidebar_switch_gives_an_attached_dialog_the_keyboard(cx: &mut TestAppContext) {
    use gpui_kit::Focusable as _;
    let (window, chat) = open_chat(cx);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    switch_to_browser(
        &mut cx,
        window,
        &chat,
        json!([{
            "type": "extension_ui_request", "id": "d1", "method": "input", "title": "Answer"
        }]),
    );
    cx.update(|window, cx| {
        let chat = chat.read(cx);
        assert!(chat.dialog.is_some());
        assert!(!chat.input.read(cx).focus_handle(cx).is_focused(window));
    });
    cx.simulate_keystrokes("b enter");
    chat.read_with(&cx, |chat, cx| {
        assert!(chat.dialog.is_none());
        assert_eq!(chat.input.read(cx).value(), "");
    });
    let commands = chat.update(&mut cx, |chat, _| chat.hosts.take_outbox(0));
    assert!(
        commands
            .iter()
            .any(|frame| frame["command"]["type"] == "extension_ui_response"
                && frame["command"]["value"] == "b")
    );
}

/// The report: a click on a running session in the sessions list only
/// selected it. It now opens it, and the list closes.
#[gpui_kit::test]
fn a_click_on_a_running_session_in_the_sessions_list_opens_it(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.selected = None);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| chat.toggle_sessions_view(window, cx));
    })
    .unwrap();
    draw(cx, window);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    let bounds = cx.debug_bounds("session-entry-s1").expect("row");
    cx.simulate_click(bounds.center(), Default::default());
    cx.run_until_parked();
    chat.read_with(&cx, |chat, _| {
        assert!(chat.sessions_view().is_none(), "the list closed");
        assert_eq!(
            chat.selected.as_ref().map(|s| s.session_id.as_str()),
            Some("s1")
        );
    });
}

#[gpui_kit::test]
fn clicking_a_drawn_session_does_not_open_a_new_arrival_in_its_place(cx: &mut TestAppContext) {
    for repaint in [false, true] {
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.selected = None;
                chat.toggle_sessions_view(window, cx);
            });
        })
        .unwrap();
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let target = visual
            .debug_bounds("session-entry-s1")
            .expect("drawn session")
            .center();
        visual.simulate_mouse_down(target, gpui_kit::MouseButton::Left, Default::default());
        // The inventory has changed but the user is still looking at the previous frame.
        chat.update(&mut visual, |chat, _| {
            let sessions = &mut chat.hosts.list[0].sessions;
            let mut arriving = sessions[0].clone();
            arriving.session_id = "new-arrival".into();
            sessions.insert(0, arriving);
        });
        if repaint {
            chat.update(&mut visual, |_, cx| cx.notify());
            draw(&mut visual, window);
        }
        visual.simulate_mouse_up(target, gpui_kit::MouseButton::Left, Default::default());
        chat.read_with(&visual, |chat, _| {
            // If a different row is now under the pointer, cancel the click.
            assert_eq!(
                chat.selected.as_ref().map(|s| s.session_id.as_str()),
                (!repaint).then_some("s1")
            );
        });
    }
}

#[gpui_kit::test]
fn late_status_keeps_the_clicked_mailbox_message_expanded(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let message = |name: &str, timestamp: i64| {
        json!({"role": "user", "inputSource": "extension",
            "content": format!("From:\n- agent: main\n\nMessage:\n{name}"), "timestamp": timestamp})
    };
    chat.update(cx, |chat, cx| {
        let splices = chat.main.load_attach_history(&json!({"messages": [
            message("First", 1000), message("Second", 3000), message("Third", 4000)
        ]}));
        chat.show_loaded_history(splices, cx);
        cx.notify();
    });
    draw(cx, window);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    let second = cx.debug_bounds("incoming-1").unwrap();
    cx.simulate_click(second.center(), Default::default());
    cx.run_until_parked();
    draw(&mut cx, window);
    assert!(cx.debug_bounds("incoming-collapse-1").is_some());
    chat.update(&mut cx, |chat, cx| {
            chat.apply_rpc(json!({"type":"response", "command":"get_entries", "success":true,
                "id": format!("{}{}", super::hosts::ATTACH_STATUS_PREFIX, chat.attach_status_request),
                "data":{"entries":[{"type":"custom", "customType":"supervisor-status", "id":"s", "timestamp":2000,
                    "data":{"message":"Checking"}}]}}), cx);
            cx.notify();
        });
    draw(&mut cx, window);
    assert!(
        cx.debug_bounds("incoming-collapse-2").is_some(),
        "Second moved to row 2 but must stay expanded"
    );
    assert!(
        cx.debug_bounds("incoming-3").is_some(),
        "Third must stay collapsed"
    );
}

/// 2026-12-01: a long answer relayed from another session showed whole.
/// It now arrives collapsed to its sender and first line.
#[gpui_kit::test]
fn a_message_from_another_agent_arrives_collapsed_and_a_click_expands_it(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let envelope =
        "From:\n- agent: main\n\nMessage:\nUser answered questions:\n\n- Cloudflare can do it.";
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "message_end", "message": {"role": "user",
                    "inputSource": "extension", "content": [{"type": "text", "text": envelope}]}}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    let collapsed = cx.debug_bounds("incoming-0").expect("collapsed row");
    assert!(cx.debug_bounds("incoming-collapse-0").is_none());
    cx.simulate_click(collapsed.center(), Default::default());
    cx.run_until_parked();
    draw(&mut cx, window);
    let chevron = cx
        .debug_bounds("incoming-collapse-0")
        .expect("expanded row");
    assert!(cx.debug_bounds("incoming-0").is_none());
    cx.simulate_click(chevron.center(), Default::default());
    cx.run_until_parked();
    draw(&mut cx, window);
    assert!(cx.debug_bounds("incoming-0").is_some(), "collapsed again");
}

#[gpui_kit::test]
fn background_compaction_start_stays_in_chat_after_footer_clears(cx: &mut TestAppContext) {
    let (_window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        let start = json!({"type":"extension_ui_request", "id":"s1", "method":"setStatus",
                "statusKey":"background-compaction", "statusText":"compacting context"});
        let clear = json!({"type":"extension_ui_request", "id":"s2", "method":"setStatus",
                "statusKey":"background-compaction"});
        chat.apply_rpc(
            json!({"type":"response", "command":"get_state", "success":true,
                "data":{"extensionStatuses":{"background-compaction":"compacting context"}}}),
            cx,
        );
        chat.apply_rpc(clear.clone(), cx);
        assert!(
            chat.main.rows().is_empty(),
            "attach did not witness a start"
        );
        chat.apply_rpc(start.clone(), cx);
        chat.apply_rpc(start, cx);
        assert_eq!(
            chat.footer.status_line().as_deref(),
            Some("compacting context")
        );
        chat.apply_rpc(clear, cx);
        assert_eq!(chat.footer.status_line(), None);
        let [crate::transcript::Row::Notice { text, error: false }] = chat.shown().rows() else {
            panic!(
                "expected a single start notice, got {:?}",
                chat.shown().rows()
            );
        };
        let time = text
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix("] Background compaction started"))
            .unwrap();
        chrono::NaiveTime::parse_from_str(time, "%H:%M:%S").unwrap();
    });
}

/// Like the TUI, an extension `notify` is a transcript line that scrolls
/// away with the chat, not a card pinned above the prompt box.
#[gpui_kit::test]
fn an_extension_notification_is_a_transcript_line(cx: &mut TestAppContext) {
    let (_window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "extension_ui_request", "id": "n1", "method": "notify",
                    "message": "The Supervisor asked the user to answer: owner access",
                    "notifyType": "info"}),
            cx,
        );
        assert_eq!(
            chat.main.rows().last(),
            Some(&crate::transcript::Row::Notice {
                text: "The Supervisor asked the user to answer: owner access".into(),
                error: false
            })
        );
    });
}

#[gpui_kit::test]
#[ignore = "requires a disposable running agent-server session and the local Pi server"]
async fn live_session_menu_grants_and_revokes_remote_execution(cx: &mut TestAppContext) {
    use crate::remote_grants::{self, Change};
    use gpui_kit::VisualTestContext;

    let session_id = std::env::var("PI_DESKTOP_LIVE_GRANT_SESSION")
        .expect("set PI_DESKTOP_LIVE_GRANT_SESSION to a disposable running agent-server session");
    assert!(
        !session_id.trim().is_empty(),
        "the session ID must not be empty"
    );
    let executor = cx.executor();
    executor.allow_parking(); // The stdio connection wakes GPUI from a real reader thread.
    let read_grant = || async {
        remote_grants::fetch_list(&executor)
            .await
            .expect("list grants on the real local Pi server")
            .change_for("agent-server", &session_id)
    };
    assert_eq!(
        read_grant().await,
        Change::Grant,
        "fixture starts without a grant"
    );

    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.hosts = live_grant_hosts(&session_id);
        chat.selected = None;
        cx.notify();
    });
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(800.)));

    let row = format!("session:1:{session_id}");
    for (label, next_action) in [
        ("Allow tools and sub-agents on aso", Change::Revoke),
        ("Revoke tools and sub-agents on aso", Change::Grant),
    ] {
        click_live_grant_item(&mut cx, window, &row, label).await;
        assert_eq!(read_grant().await, next_action, "after clicking {label:?}");
        println!(
            "{label}: local grant {}",
            if next_action == Change::Revoke {
                "present"
            } else {
                "absent"
            }
        );
    }
}

fn live_grant_hosts(session_id: &str) -> Hosts {
    use crate::server::{Host, SessionSummary, Status};

    let mut hosts = Hosts::new("agent-server", "aso");
    let mut local = Host::new("aso".into(), true);
    local.status = Status::Online;
    let mut remote = Host::new("agent-server".into(), false);
    remote.status = Status::Online;
    let session = json!({"sessionId": session_id, "name": "grant-menu-e2e", "cwd": "/tmp",
            "status": "running", "owner": "server", "runtimeInstanceId": "live-fixture"});
    remote
        .sessions
        .push(SessionSummary::from_value(&session).unwrap());
    hosts.list = vec![local, remote];
    hosts
}

async fn click_live_grant_item(
    cx: &mut gpui_kit::VisualTestContext,
    window: AnyWindowHandle,
    row: &str,
    label: &str,
) {
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::{TestAppContextExt as _, TestQueryExt as _, TestWindowExt as _};
    use std::time::Duration;

    const UI_TIMEOUT: Duration = Duration::from_secs(12);
    cx.update(|window, cx| window.right_click(row.to_owned(), cx));
    cx.wait_for(window, UI_TIMEOUT, |window, _| {
        window.try_find_by_label(label).is_some()
    })
    .await;
    let (center, before) = cx.update(|window, cx| {
        (
            window.find_by_label(label).bounds().center(),
            window.notifications(cx),
        )
    });
    cx.simulate_click(center, Default::default());
    // The menu reports completion after the write RPC finishes. Read the
    // server separately so a failure notice cannot make the test pass.
    cx.wait_for(window, UI_TIMEOUT, |window, cx| {
        window
            .notifications(cx)
            .iter()
            .any(|notice| !before.contains(notice))
    })
    .await;
}

#[test]
fn a_digit_picks_in_the_highlighted_or_first_unanswered_question() {
    use super::questions_panel::numbered_option;
    let counts = [3, 2];
    assert_eq!(
        numbered_option(&counts, &[false, false], None, 2),
        Some((0, 1))
    );
    assert_eq!(
        numbered_option(&counts, &[true, false], None, 2),
        Some((1, 1))
    );
    assert_eq!(
        numbered_option(&counts, &[true, false], Some((0, 0)), 3),
        Some((0, 2))
    );
    assert_eq!(numbered_option(&counts, &[true, false], None, 3), None);
    assert_eq!(
        numbered_option(&counts, &[true, true], None, 1),
        Some((0, 0))
    );
}

#[test]
fn up_down_walk_every_question_option_and_wrap() {
    // Question 0 has two options, question 1 none (free text), question 2 one.
    let counts = [2, 0, 1];
    assert_eq!(step_option(&counts, None, true), Some((0, 0)));
    assert_eq!(step_option(&counts, None, false), Some((2, 0)));
    assert_eq!(step_option(&counts, Some((0, 0)), true), Some((0, 1)));
    assert_eq!(step_option(&counts, Some((0, 1)), true), Some((2, 0)));
    assert_eq!(step_option(&counts, Some((2, 0)), true), Some((0, 0)));
    assert_eq!(step_option(&counts, Some((0, 0)), false), Some((2, 0)));
    assert_eq!(step_option(&counts, Some((2, 0)), false), Some((0, 1)));
    assert_eq!(step_option(&counts, Some((0, 1)), false), Some((0, 0)));
    assert_eq!(step_option(&counts, Some((1, 0)), false), Some((2, 0)));
    assert_eq!(step_option(&[0], None, true), None);
}
