use super::{level_title, working_timer};

#[test]
fn working_timer_matches_t3_code() {
    assert_eq!(working_timer(12), "12s");
    assert_eq!(working_timer(185), "3m 5s");
    assert_eq!(working_timer(180), "3m");
    assert_eq!(working_timer(3720), "1h 2m");
    assert_eq!(working_timer(3600), "1h");
}

#[gpui_kit::test]
fn child_model_label_does_not_fall_back_to_the_main_model(cx: &mut gpui_kit::TestAppContext) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        assert_eq!(chat.toolbar_model_label(), "No model");
        chat.apply_rpc(
            json!({"type":"response", "command":"get_state", "success":true,
            "data":{"model":{"provider":"proxy", "id":"parent-model"}}}),
            cx,
        );
        chat.agents.load(&[
            json!({"id":"reviewer", "model":{"providerId":"proxy", "modelId":"child-model"}}),
            json!({"id":"job", "agentType":"background"}),
        ]);
        chat.select_agent(Some("reviewer".into()), cx);
        assert_eq!(chat.toolbar_model_label(), "proxy/child-model");
        chat.select_agent(Some("job".into()), cx);
        assert_eq!(chat.toolbar_model_label(), "No model");
        chat.select_main(cx);
        assert_eq!(chat.toolbar_model_label(), "(proxy) parent-model");
    });
}

#[gpui_kit::test]
fn removing_an_attachment_cannot_remove_a_file_that_moved_under_the_pointer(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::{MouseButton, VisualTestContext};
    use std::path::PathBuf;
    for repaint in [false, true] {
        let (window, chat) = open_chat(cx);
        draw(cx, window);
        let original = PathBuf::from("original.txt");
        let restored = PathBuf::from("restored.txt");
        chat.update(cx, |chat, cx| {
            chat.composer.files.push(original.clone());
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let at = visual.debug_bounds("remove-attachment-0").unwrap().center();
        visual.simulate_mouse_down(at, MouseButton::Left, Default::default());
        chat.update(&mut visual, |chat, cx| {
            chat.composer.files.insert(0, restored.clone());
            if repaint {
                cx.notify();
            }
        });
        if repaint {
            draw(&mut visual, window);
        }
        visual.simulate_mouse_up(at, MouseButton::Left, Default::default());
        let expected = if repaint {
            vec![restored, original]
        } else {
            vec![restored]
        };
        chat.read_with(&visual, |chat, _| assert_eq!(chat.composer.files, expected));
    }
}

#[gpui_kit::test]
fn an_attachment_remove_click_cannot_edit_a_draft_hidden_by_the_inbox(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::{
        View,
        tests::{click_before_repaint, draw, open_chat},
    };
    use gpui_kit::VisualTestContext;
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        chat.composer.files.push("report.txt".into());
        cx.notify();
    });
    draw(cx, window);
    let at = VisualTestContext::from_window(window, cx)
        .debug_bounds("remove-attachment-0")
        .unwrap()
        .center();
    click_before_repaint(cx, window, &chat, at, |chat, cx| {
        chat.view = View::Inbox { open: None };
        cx.notify();
    });
    chat.read_with(cx, |chat, _| {
        assert!(chat.inbox_shown());
        assert_eq!(
            chat.composer.files,
            [std::path::PathBuf::from("report.txt")]
        );
    });
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let chip = visual
        .debug_bounds("remove-attachment-0")
        .expect("attachment must survive the inbox visit");
    visual.simulate_click(chip.center(), Default::default());
    chat.read_with(&visual, |chat, _| assert!(chat.composer.files.is_empty()));
}

#[gpui_kit::test]
fn turn_state_events_drive_the_working_line(cx: &mut gpui_kit::TestAppContext) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        let state = |streaming| json!({"type":"response", "command":"get_state", "success":true, "data":{"isStreaming":streaming}});
        chat.apply_rpc(state(true), cx);
        let start = chat.session.run_started.expect("mid-turn attach starts the timer");
        assert!(chat.session.main.is_running());
        assert_eq!(chat.working_status().unwrap().0, "Thinking...");
        chat.apply_rpc(json!({"type":"working_status", "message":"Waiting for Supervisor review..."}), cx);
        assert_eq!(chat.working_status().unwrap().0, "Waiting for Supervisor review...");
        chat.apply_rpc(json!({"type":"working_status"}), cx);
        assert_eq!(chat.working_status().unwrap().0, "Thinking...");
        chat.apply_rpc(state(true), cx);
        assert_eq!(chat.session.run_started, Some(start));
        chat.apply_rpc(json!({"type":"response", "command":"get_state", "success":false, "error":"unavailable"}), cx);
        assert!(chat.session.main.is_running());
        assert_eq!(chat.session.run_started, Some(start));
        chat.apply_rpc(state(false), cx);
        assert!(!chat.session.main.is_running());
        assert_eq!(chat.session.run_started, None);
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        assert!(chat.session.run_started.is_some());
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        assert_eq!(chat.session.run_started, None);
    });
}

#[gpui_kit::test]
fn switching_back_to_a_running_tool_keeps_the_whole_turn_time(cx: &mut gpui_kit::TestAppContext) {
    use crate::server::{SessionSummary, SessionTurn};
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let now = crate::app::sidebar::unix_now_ms();
        let streaming = json!({"type":"response", "command":"get_state", "success":true, "data":{"isStreaming":true}});
        chat.hosts.list[0].sessions[0].turn = Some(SessionTurn { busy: true, since_ms: now as i64 - 83_000 });
        let other = json!({"sessionId":"s2", "owner":"server", "runtimeInstanceId":"r2",
            "turn":{"busy":true, "since":now - 5_000}});
        chat.hosts.list[0].sessions.push(SessionSummary::from_value(&other).unwrap());
        chat.apply_rpc(streaming.clone(), cx);
        attach_test_session(chat, "s2", "r2", cx);
        chat.apply_rpc(streaming.clone(), cx);
        let other_secs = chat.working_status().unwrap().1;
        attach_test_session(chat, "s1", "r1", cx);
        let history = json!({"messages":[{"role":"assistant", "content":[
            {"type":"toolCall", "id":"eval", "name":"pyrun_eval", "arguments":{}}]}],
            "toolCallStarts":{"eval":now - 26_000}});
        let splices = chat.session.main.load_attach_history(&history);
        chat.show_loaded_history(splices, cx);
        chat.apply_rpc(streaming, cx);
        assert_eq!(chat.working_status(), Some(("Running pyrun_eval... · Turn:".into(), 83)));
        assert_eq!(other_secs, 5);
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        assert_eq!(chat.worked_status().as_deref(), Some("Worked for 1m 23s"));
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        assert_eq!(chat.working_status().unwrap().1, 0);
    });
}

#[gpui_kit::test]
fn thinking_counts_from_the_latest_tool_finish_even_after_reattach(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::server::SessionTurn;
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let now = crate::app::sidebar::unix_now_ms();
        chat.hosts.list[0].sessions[0].turn = Some(SessionTurn { busy: true, since_ms: now as i64 - 826_000 });
        let streaming = json!({"type":"response", "command":"get_state", "success":true, "data":{"isStreaming":true}});
        chat.apply_rpc(streaming.clone(), cx);
        assert_eq!(chat.working_status(), Some(("Thinking...".into(), 826)));
        let calls = json!({"role":"assistant", "content":[
            {"type":"toolCall", "id":"a", "name":"read", "arguments":{}},
            {"type":"toolCall", "id":"b", "name":"read", "arguments":{}}]});
        chat.apply_rpc(json!({"type":"message_end", "message":calls}), cx);
        for (id, age) in [("b", 24_000), ("a", 8_000)] {
            chat.apply_rpc(json!({"type":"tool_execution_end", "toolCallId":id, "finishedAt":now-age, "result":{"content":[]}}), cx);
            assert_eq!(chat.working_status(), Some(("Thinking...".into(), age / 1000)));
        }
        chat.reset_session_view(cx);
        let history = json!({"messages":[calls,
            {"role":"toolResult", "toolCallId":"a", "timestamp":now-8_000, "content":[]},
            {"role":"toolResult", "toolCallId":"b", "timestamp":now-24_000, "content":[]}]});
        let splices = chat.session.main.load_attach_history(&history);
        chat.show_loaded_history(splices, cx);
        chat.apply_rpc(streaming, cx);
        assert_eq!(chat.working_status(), Some(("Thinking...".into(), 8)));
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        assert_eq!(chat.worked_status().as_deref(), Some("Worked for 13m 46s"));
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        assert_eq!(chat.working_status(), Some(("Thinking...".into(), 0)));
    });
}

#[gpui_kit::test]
fn the_working_line_keeps_the_turn_time_once_the_turn_settles(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::VisualTestContext;
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        let started = std::time::Instant::now() - std::time::Duration::from_secs(83);
        chat.session.run_started = Some(started);
        assert_eq!(chat.working_status().unwrap().1, 83);
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        assert_eq!(chat.working_status(), None);
        assert_eq!(chat.worked_status().as_deref(), Some("Worked for 1m 23s"));
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("working-line").is_some());
    chat.update(&mut visual, |chat, cx| {
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        assert_eq!(chat.worked_status(), None);
        assert_eq!(chat.working_status().unwrap().0, "Thinking...");
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        assert_eq!(chat.worked_status().as_deref(), Some("Worked for 0s"));
        chat.reset_session_view(cx);
        assert_eq!(chat.worked_status(), None);
    });
}

#[gpui_kit::test]
fn a_stop_click_only_aborts_the_visible_session_and_turn(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    use gpui_kit::VisualTestContext;
    use serde_json::json;
    type Change = fn(&mut super::ChatView, &mut gpui_kit::Context<super::ChatView>);
    let changes: [Option<Change>; 5] = [
        None,
        Some(|chat, cx| {
            chat.view = crate::app::View::Inbox { open: None };
            cx.notify();
        }),
        Some(|chat, cx| {
            chat.apply_rpc(json!({"type":"agent_settled"}), cx);
            chat.apply_rpc(json!({"type":"agent_start"}), cx);
        }),
        Some(|chat, cx| chat.apply_rpc(json!({"type":"agent_settled"}), cx)),
        Some(|chat, cx| {
            attach_test_session(chat, "s2", "r2", cx);
            chat.session.main.set_running(true);
        }),
    ];
    for change in changes {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let second = json!({"sessionId":"s2", "cwd":"/fixture", "status":"running", "owner":"server", "runtimeInstanceId":"r2"});
            chat.hosts.list[0].sessions.push(crate::server::SessionSummary::from_value(&second).unwrap());
            chat.apply_rpc(json!({"type":"agent_start"}), cx);
            chat.hosts.take_outbox(0);
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let at = visual
            .debug_bounds("composer-stop")
            .expect("Stop shown")
            .center();
        click_before_repaint(cx, window, &chat, at, |chat, cx| {
            if let Some(change) = change {
                change(chat, cx);
            }
        });
        let aborted = chat
            .update(cx, |chat, _| chat.hosts.take_outbox(0))
            .iter()
            .any(|frame| frame["command"]["type"] == "abort");
        assert_eq!(aborted, change.is_none());
    }
}

#[gpui_kit::test]
fn parent_queue_mode_does_not_label_or_send_child_input_as_a_follow_up(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.session.main.set_running(true);
        chat.composer.enter_queues = true;
        assert_eq!(chat.send_tooltip(), "Queue follow-up (Enter)");
        chat.agents
            .load(&[json!({"id":"reviewer", "lifecycle":"running"})]);
        chat.select_agent(Some("reviewer".into()), cx);
        chat.hosts.take_outbox(0);
        assert_eq!(chat.send_tooltip(), "Steer (Enter)");
    });
    draw(cx, window);
    cx.simulate_input(window, "Check section two");
    cx.simulate_keystrokes(window, "enter");
    chat.update(cx, |chat, _| {
        let frames = chat.hosts.take_outbox(0);
        assert_eq!(frames.len(), 1, "{frames:?}");
        let command = &frames[0]["command"];
        assert_eq!(command["type"], "steer_agent");
        assert_eq!(command["agentId"], "reviewer");
        assert_eq!(command["message"], "Check section two");
    });
}

#[gpui_kit::test]
fn a_hidden_enter_mode_button_cannot_change_the_parent_setting(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    use gpui_kit::VisualTestContext;
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    let at = VisualTestContext::from_window(window, cx)
        .debug_bounds("composer-enter-mode")
        .unwrap()
        .center();
    click_before_repaint(cx, window, &chat, at, |chat, cx| {
        chat.select_agent(Some("helper".into()), cx)
    });
    chat.read_with(cx, |chat, _| {
        assert!(
            !chat.composer.enter_queues,
            "a child view has no Enter mode button"
        )
    });
    chat.update(cx, |chat, cx| chat.select_main(cx));
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let at = visual.debug_bounds("composer-enter-mode").unwrap().center();
    visual.simulate_click(at, Default::default());
    chat.read_with(&visual, |chat, _| assert!(chat.composer.enter_queues));
}

#[gpui_kit::test]
fn context_percentage_belongs_to_the_displayed_transcript(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::VisualTestContext;
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    let badge = |cx: &mut gpui_kit::TestAppContext, expected: Option<&str>| {
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        assert_eq!(
            visual.debug_bounds("composer-context").is_some(),
            expected.is_some(),
            "rendered badge for {expected:?}"
        );
        chat.read_with(cx, |chat, _| {
            assert_eq!(chat.context_label().as_deref(), expected)
        });
    };
    let stats = |percent| {
        json!({"type":"response", "command":"get_session_stats", "success":true,
        "data":{"contextUsage":{"percent":percent,"contextWindow":100000}}})
    };
    let reply = |id, usage| {
        json!({"type":"response", "command":"get_agent_messages", "id":id, "success":true,
        "data":{"messages":[],"contextUsage":usage}})
    };
    chat.update(cx, |chat, _| chat.links.clear());
    let deliver = |cx: &mut gpui_kit::TestAppContext, event| {
        chat.update(cx, |chat, cx| {
            chat.apply_rpc(event, cx);
            // The hub receiver notifies the window after each batch of RPC events.
            cx.notify();
        });
    };
    deliver(cx, stats(71));
    badge(cx, Some("71% context"));
    let first = chat.update(cx, |chat, cx| {
        chat.agents
            .load(&[json!({"id":"one", "revision":1, "lifecycle":"running"})]);
        chat.select_agent(Some("one".into()), cx);
        chat.hosts.take_outbox(0).pop().unwrap()["command"]["id"].clone()
    });
    badge(cx, None);
    deliver(cx, reply(first.clone(), json!({"percent":12.0})));
    badge(cx, Some("12% context"));
    deliver(cx, stats(78));
    badge(cx, Some("12% context"));
    // A list refresh can report completion without a separate agent_updated event.
    let completed = json!({"type":"response", "command":"get_agents", "success":true,
        "data":{"agents":[{"id":"one", "revision":2, "lifecycle":"completed"}]}});
    deliver(cx, completed.clone());
    let refresh = chat.update(cx, |chat, _| {
        chat.hosts
            .take_outbox(0)
            .into_iter()
            .find(|frame| {
                frame["command"]["type"] == "get_agent_messages"
                    && frame["command"]["agentId"] == "one"
            })
            .expect("read the completed child's final transcript")["command"]["id"]
            .clone()
    });
    deliver(
        cx,
        json!({"id":refresh, "type":"response", "command":"get_agent_messages", "success":true,
        "data":{"messages":[]}}),
    );
    badge(cx, None);
    deliver(cx, completed);
    chat.update(cx, |chat, _| assert!(chat.hosts.take_outbox(0).is_empty()));
    let second = chat.update(cx, |chat, cx| {
        chat.select_agent(Some("two".into()), cx);
        chat.hosts.take_outbox(0).pop().unwrap()["command"]["id"].clone()
    });
    deliver(cx, reply(first, json!({"percent":33.0})));
    badge(cx, None);
    deliver(cx, reply(second, serde_json::Value::Null));
    badge(cx, None);
    chat.update(cx, |chat, cx| chat.select_main(cx));
    badge(cx, Some("78% context"));
}

#[gpui_kit::test]
fn repainting_stop_for_a_new_turn_does_not_transfer_the_held_click(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::{MouseButton, VisualTestContext};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        chat.hosts.take_outbox(0);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let at = visual
        .debug_bounds("composer-stop")
        .expect("first turn's Stop")
        .center();
    visual.simulate_mouse_down(at, MouseButton::Left, Default::default());
    chat.update(&mut visual, |chat, cx| {
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
    });
    draw(&mut visual, window);
    let next = visual
        .debug_bounds("composer-stop")
        .expect("second turn's Stop");
    assert!(next.contains(&at));
    visual.simulate_mouse_up(at, MouseButton::Left, Default::default());
    let sent = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
    assert!(
        !sent.iter().any(|frame| frame["command"]["type"] == "abort"),
        "old click aborted the new turn: {sent:?}"
    );
    visual.simulate_mouse_down(next.center(), MouseButton::Left, Default::default());
    draw(&mut visual, window);
    visual.simulate_mouse_up(next.center(), MouseButton::Left, Default::default());
    let sent = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["command"]["type"], "abort");
}

fn attach_test_session(
    chat: &mut super::ChatView,
    id: &str,
    runtime: &str,
    cx: &mut gpui_kit::Context<super::ChatView>,
) {
    chat.open_session(0, id, cx);
    let attach = chat
        .hosts
        .take_outbox(0)
        .into_iter()
        .find(|frame| frame["type"] == "attach_session")
        .expect("attach request");
    let response = serde_json::json!({"type":"response", "id":attach["id"], "command":"attach_session", "success":true,
        "data":{"mode":"control", "runtimeInstanceId":runtime, "firstSequence":0, "snapshot":{"get_messages":{"messages":[]}}}});
    for event in chat.hosts.receive(0, response) {
        chat.on_hub_event(0, event, cx);
    }
}

/// A send (Enter or the Send button) that lands after another session
/// attached but before the composer was redrawn sends nothing there; the
/// text goes back to the draft of the session it was typed in.
#[gpui_kit::test]
fn changing_agents_during_a_send_click_keeps_the_draft_until_a_fresh_click(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    use gpui_kit::VisualTestContext;
    use serde_json::json;
    for (from, to, repaint) in [
        (None, Some("b"), false),
        (Some("a"), None, false),
        (Some("a"), Some("b"), false),
        (Some("a"), Some("b"), true),
    ] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.agents.load(&[
                json!({"id":"a","lifecycle":"running"}),
                json!({"id":"b","lifecycle":"running"}),
            ]);
            chat.select_agent(from.map(str::to_owned), cx);
            chat.hosts.take_outbox(0);
        });
        draw(cx, window);
        cx.simulate_input(window, "Review my notes");
        draw(cx, window);
        let at = VisualTestContext::from_window(window, cx)
            .debug_bounds("composer-send")
            .unwrap()
            .center();
        let switch = |chat: &mut super::ChatView, cx: &mut gpui_kit::Context<super::ChatView>| {
            chat.select_agent(to.map(str::to_owned), cx);
            chat.hosts.take_outbox(0);
        };
        if repaint {
            let mut visual = VisualTestContext::from_window(window, cx);
            visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
            chat.update(&mut visual, switch);
            draw(&mut visual, window);
            visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
        } else {
            click_before_repaint(cx, window, &chat, at, switch);
        }
        chat.update(cx, |chat, cx| {
            let sent = chat.hosts.take_outbox(0);
            assert!(
                sent.is_empty(),
                "stale Send from {from:?} to {to:?}: {sent:?}"
            );
            assert_eq!(chat.input.read(cx).value(), "Review my notes");
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let at = visual.debug_bounds("composer-send").unwrap().center();
        visual.simulate_click(at, Default::default());
        let sent = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(sent.len(), 1, "{sent:?}");
        let command = &sent[0]["command"];
        assert_eq!(
            command["type"],
            if to.is_some() {
                "steer_agent"
            } else {
                "prompt"
            }
        );
        assert_eq!(command["agentId"].as_str(), to);
        assert_eq!(command["message"], "Review my notes");
    }
}

#[gpui_kit::test]
fn opening_the_inbox_during_a_send_click_preserves_the_draft(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::{
        View,
        tests::{click_before_repaint, draw, open_chat},
    };
    use gpui_kit::VisualTestContext;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.take_outbox(0);
    });
    draw(cx, window);
    cx.simulate_input(window, "Keep this draft");
    draw(cx, window);
    let at = VisualTestContext::from_window(window, cx)
        .debug_bounds("composer-send")
        .expect("Send button")
        .center();
    click_before_repaint(cx, window, &chat, at, |chat, cx| {
        chat.view = View::Inbox { open: None };
        cx.notify();
    });
    chat.update(cx, |chat, cx| {
        let sent = chat.hosts.take_outbox(0);
        assert!(sent.is_empty(), "stale Send sent {sent:?}");
        assert_eq!(chat.input.read(cx).value(), "Keep this draft");
        assert!(chat.inbox_shown());
    });
}

#[gpui_kit::test]
fn a_send_before_the_switch_is_redrawn_keeps_the_text_with_its_session(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::VisualTestContext;
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let second = json!({"sessionId":"s2", "cwd":"/fixture", "status":"running", "owner":"server", "runtimeInstanceId":"r2"});
        chat.hosts.list[0].sessions.push(crate::server::SessionSummary::from_value(&second).unwrap());
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_input(window, "for s1 only");
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    chat.update_in(&mut visual, |chat, window, cx| {
        attach_test_session(chat, "s2", "r2", cx);
        chat.hosts.take_outbox(0);
        chat.submit(window, cx);
    });
    visual.run_until_parked();
    draw(&mut visual, window);
    chat.update(&mut visual, |chat, cx| {
        let sent = chat.hosts.take_outbox(0);
        assert!(
            sent.iter().all(|f| f["command"]["type"] != "prompt"),
            "{sent:?}"
        );
        assert_eq!(chat.input.read(cx).value(), "");
        attach_test_session(chat, "s1", "r1", cx);
        cx.notify();
    });
    draw(&mut visual, window);
    chat.read_with(&visual, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "for s1 only");
    });
}

/// A prompt Pi rejects after the user opened another session goes back to
/// the draft of the session it was typed in.
#[gpui_kit::test]
fn a_prompt_rejected_after_switching_sessions_returns_to_its_draft(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::VisualTestContext;
    use serde_json::json;
    for (rejected, back_first) in [(true, false), (true, true), (false, false)] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let second = json!({"sessionId":"s2", "cwd":"/fixture", "status":"running", "owner":"server", "runtimeInstanceId":"r2"});
            chat.hosts.list[0].sessions.push(crate::server::SessionSummary::from_value(&second).unwrap());
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_input(window, "keep this text");
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let prompt = chat.update_in(&mut visual, |chat, window, cx| {
            chat.submit(window, cx);
            let sent = chat.hosts.take_outbox(0);
            let prompt = sent
                .into_iter()
                .find(|f| f["command"]["type"] == "prompt")
                .expect("prompt sent");
            attach_test_session(chat, "s2", "r2", cx);
            chat.hosts.take_outbox(0);
            prompt
        });
        if back_first {
            chat.update(&mut visual, |chat, cx| {
                attach_test_session(chat, "s1", "r1", cx)
            });
            draw(&mut visual, window);
        }
        chat.update(&mut visual, |chat, cx| {
            let response = match rejected {
                true => json!({"type":"response", "id":prompt["command"]["id"], "command":"prompt",
                    "success":false, "error":"Agent is busy"}),
                false => json!({"type":"response", "id":prompt["command"]["id"], "command":"prompt", "success":true}),
            };
            let reply = json!({"type":"response", "command":"session_rpc", "id":prompt["id"], "success":true,
                "data":{"response":response}});
            for event in chat.hosts.receive(0, reply) {
                chat.on_hub_event(0, event, cx);
            }
            cx.notify();
        });
        draw(&mut visual, window);
        if !back_first {
            chat.read_with(&visual, |chat, cx| {
                assert_eq!(
                    chat.input.read(cx).value(),
                    "",
                    "s2 shows only its own draft"
                )
            });
            chat.update(&mut visual, |chat, cx| {
                attach_test_session(chat, "s1", "r1", cx);
                cx.notify();
            });
            draw(&mut visual, window);
        }
        let expected = if rejected { "keep this text" } else { "" };
        chat.read_with(&visual, |chat, cx| {
            assert_eq!(
                chat.input.read(cx).value(),
                expected,
                "rejected={rejected} back_first={back_first}"
            )
        });
    }
}

#[gpui_kit::test]
fn a_child_missing_from_the_agent_list_cannot_show_the_parent_stop_button(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::VisualTestContext;
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.session.main.set_running(true);
        chat.agents.load(&[json!({"id":"child-1", "agentType":"implement", "lifecycle":"running"})]);
        chat.select_agent(Some("child-1".into()), cx);
        chat.apply_rpc(json!({"type":"response", "command":"get_agents", "success":true, "data":{"agents":[]}}), cx);
        chat.hosts.take_outbox(0);
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    if let Some(stop) = visual.debug_bounds("composer-stop") {
        visual.simulate_click(stop.center(), Default::default());
    }
    let frames = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
    assert!(frames.is_empty(), "child view sent {frames:?}");
    assert!(visual.debug_bounds("composer-stop").is_none());
    chat.update(&mut visual, |chat, cx| chat.select_main(cx));
    draw(&mut visual, window);
    assert!(visual.debug_bounds("composer-stop").is_some());
}

#[gpui_kit::test]
fn enter_keeps_the_draft_when_the_selected_child_can_no_longer_receive_it(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;
    for finished_list in [
        json!([]),
        json!([{"id":"helper", "agentType":"implement", "lifecycle":"completed"}]),
    ] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.agents
                .load(&[json!({"id":"helper", "lifecycle":"running", "agentType":"implement"})]);
            chat.select_agent(Some("helper".into()), cx);
            chat.hosts.take_outbox(0);
        });
        draw(cx, window);
        cx.simulate_input(window, "Check the report");
        chat.update(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "Check the report", "draft before Enter");
            chat.apply_rpc(json!({"type":"response", "command":"get_agents", "success":true, "data":{"agents":finished_list}}), cx);
        });
        cx.simulate_keystrokes(window, "enter");
        chat.update(cx, |chat, cx| {
            let sent = chat.hosts.take_outbox(0);
            assert!(sent.is_empty(), "unexpected commands: {sent:?}");
            assert_eq!(chat.input.read(cx).value(), "Check the report");
        });
    }
}

mod selectors;
