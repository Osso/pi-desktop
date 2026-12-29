use super::*;

/// The report: no way to roll a conversation back. Esc twice on an idle
/// session opens the TUI's rollback picker: only the user messages, and
/// a pick sends `navigate_tree` to that message.
#[gpui_kit::test]
fn a_double_escape_opens_the_rollback_picker_of_user_messages(cx: &mut TestAppContext) {
    for skip_prompt in [Some(false), None] {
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
        let mut data = json!({"tree": tree, "leafId": "u2"});
        if let Some(skip_prompt) = skip_prompt {
            data["branchSummarySkipPrompt"] = json!(skip_prompt);
        }
        let response = json!({"type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1",
                "sequence": 1, "event": {"type": "response", "id": request["command"]["id"], "command": "get_tree",
                "success": true, "data": data}});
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
                cx.notify();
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
        cx.simulate_keystrokes(window, "enter");
        let out = chat.update(cx, |chat, _| {
            assert!(
                chat.picker_labels().is_empty(),
                "{:?}",
                chat.picker_labels()
            );
            chat.hosts.take_outbox(0)
        });
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0]["command"]["type"], "navigate_tree");
        assert_eq!(out[0]["command"]["entryId"], "u2");
        assert_eq!(out[0]["command"]["summarize"], false);
    }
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
        assert!(chat.composer.sending.is_empty());
        assert!(chat.session.run_started.is_none());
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
                chat.session.main.set_running(true);
                chat.composer.enter_queues = enter_queues;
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
                assert!(chat.composer.sending.is_empty());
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
            .session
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
        chat.session.main.set_running(true);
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
        chat.summary.summarizing = true;
        chat.reset_session_view(cx);
        chat.session.main.set_running(true);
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

/// Esc on a page over the transcript went on to stop the turn behind it.
#[gpui_kit::test]
fn esc_closes_any_page_over_the_transcript_before_it_stops_the_turn(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.session.main.set_running(true);
            window.focus(&chat.root_focus, cx);
        });
    })
    .unwrap();
    let pages: [fn(&mut ChatView, &mut gpui_kit::Context<ChatView>); 2] =
        [ChatView::toggle_quotas, ChatView::toggle_subscriptions];
    for open_page in pages {
        chat.update(cx, |chat, cx| open_page(chat, cx));
        draw(cx, window);
        cx.simulate_keystrokes(window, "escape");
        chat.read_with(cx, |chat, _| {
            assert!(matches!(chat.view, super::super::View::Transcript));
            assert!(!chat.hosts.unanswered_rpc_types().contains(&"abort".into()));
        });
    }
    draw(cx, window);
    cx.simulate_keystrokes(window, "escape");
    chat.read_with(cx, |chat, _| {
        assert!(chat.hosts.unanswered_rpc_types().contains(&"abort".into()));
    });
}
