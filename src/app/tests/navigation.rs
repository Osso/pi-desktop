use super::*;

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
        assert_eq!(chat.session.branch.as_deref(), Some("first-branch"));
        chat.open_session(0, "s2", cx);
        assert!(chat.session.loading);
        assert!(chat.session.branch.is_none());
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
        assert_eq!(chat.session.branch.as_deref(), Some("second-branch"));
    });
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
        chat.session
            .main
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
            chat.session.main.apply(&event);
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
    for skip_prompt in [Some(false), None] {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let session = chat.session.selected.clone().unwrap();
            let message = |at: u64| json!({"role":"user","timestamp":at,"content":"again"});
            let request = |chat: &mut ChatView, at, cx: &mut gpui_kit::Context<ChatView>| {
                chat.request_message_rollback(&session, &crate::tree::PromptKey::from_message(&message(at)).unwrap(), cx);
                chat.hosts.take_outbox(0).into_iter().find(|f| f["command"]["type"] == "get_tree").unwrap()["command"]["id"].clone()
            };
            let first = request(chat, 1, cx);
            let second = request(chat, 2, cx);
            let before = chat.session.main.rows().to_vec();
            chat.on_picker_event(&json!({"id":first,"type":"response","command":"get_tree","success":false,"error":"old response"}), cx);
            assert_eq!(chat.session.main.rows(),before);
            let tree = json!([{"entry":{"type":"message","id":"first","message":message(1)},"children":[{"entry":{"type":"message","id":"second","message":message(2)},"children":[]}]}]);
            let mut data = json!({"tree":tree.to_string(),"leafId":"second"});
            if let Some(skip_prompt) = skip_prompt {
                data["branchSummarySkipPrompt"] = json!(skip_prompt);
            }
            chat.on_picker_event(&json!({"id":second,"type":"response","command":"get_tree","success":true,"data":data}), cx);
            let out = chat.hosts.take_outbox(0);
            assert_eq!(out.len(),1,"{out:?}");
            assert_eq!(out[0]["command"]["type"],"navigate_tree");
            assert_eq!(out[0]["command"]["entryId"],"second");
            assert_eq!(out[0]["command"]["summarize"],false);
        });
    }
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
    complete_browser_attachment(cx, chat, session, dialogs);
    draw(cx, window);
    cx.run_until_parked();
    chat.read_with(cx, |chat, cx| {
        assert!(!chat.session.loading);
        assert!(!chat.composer_pending());
        assert_eq!(chat.input.read(cx).value(), "");
    });
}

fn complete_browser_attachment(
    cx: &mut gpui_kit::VisualTestContext,
    chat: &Entity<ChatView>,
    session: Value,
    dialogs: Value,
) {
    let attach = chat.update(cx, |chat, cx| {
        assert!(chat.session.loading);
        assert_eq!(chat.session.selected.as_ref().unwrap().session_id, "s2");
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
            chat.receive_editor_result(
                chat.composer.draft_owner.clone().unwrap(),
                String::new(),
                result,
                window,
                cx,
            );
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
            let owner = chat.composer.draft_owner.clone().unwrap();
            chat.receive_editor_result(owner, "a".into(), result, window, cx);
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

/// `typed` while the external editor has "Plan", then the editor returns `edited`.
fn prompt_after_editor(cx: &mut TestAppContext, typed: &str, edited: &str) -> String {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    cx.simulate_input(window, "Plan");
    let (editor, result) = futures::channel::oneshot::channel();
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            let owner = chat.composer.draft_owner.clone().unwrap();
            chat.receive_editor_result(owner, "Plan".into(), result, window, cx);
        })
    })
    .unwrap();
    cx.simulate_input(window, typed);
    editor.send(Ok(edited.into())).unwrap();
    cx.run_until_parked();
    draw(cx, window);
    chat.read_with(cx, |chat, cx| chat.input.read(cx).value().to_string())
}

#[gpui_kit::test]
fn text_typed_while_the_external_editor_is_open_stays(cx: &mut TestAppContext) {
    assert_eq!(prompt_after_editor(cx, "", "Plan B"), "Plan B");
    assert_eq!(prompt_after_editor(cx, " more", "Plan"), "Plan more");
    assert_eq!(
        prompt_after_editor(cx, " more", "Plan B"),
        "Plan B\n\nPlan more"
    );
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
fn sidebar_click_in_the_open_session_keeps_the_composer_keyboard(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let (window, chat) = open_chat(cx);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    switch_to_browser(&mut cx, window, &chat, json!([]));
    chat.update(&mut cx, |chat, cx| {
        chat.apply_agent_list(
            &[
                json!({"id": "cedar", "displayName": "Cedar", "agentType": "implement",
                "lifecycle": "running"}),
            ],
            cx,
        );
        cx.notify();
    });
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("p".into()));
    for (row, text) in [
        ("session:0:s2", "p"),
        ("live-agent:0:s2:cedar", "pp"),
        ("session:0:s2", "ppp"),
    ] {
        draw(&mut cx, window);
        let center = match cx.debug_bounds(row) {
            Some(bounds) => bounds.center(),
            None => cx.update(|window, _| window.find(row).bounds().center()),
        };
        cx.simulate_click(center, Default::default());
        cx.run_until_parked();
        draw(&mut cx, window);
        cx.simulate_keystrokes("secondary-v");
        chat.read_with(&cx, |chat, cx| {
            assert_eq!(
                chat.input.read(cx).value(),
                text,
                "paste after a click on {row}"
            )
        });
    }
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
        assert!(chat.session.dialog.is_some());
        assert!(!chat.input.read(cx).focus_handle(cx).is_focused(window));
    });
    cx.simulate_keystrokes("b enter");
    chat.read_with(&cx, |chat, cx| {
        assert!(chat.session.dialog.is_none());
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

/// The report: a turn that waited for a password showed "Running grep…" and
/// grep, which had not started, with a growing timer.
#[gpui_kit::test]
fn a_secret_dialog_is_shown_after_a_reattach_and_named_in_the_working_line(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    let call =
        |id: &str, name: &str| json!({"type": "toolCall", "id": id, "name": name, "arguments": {}});
    let attached = || crate::server::HostEvent::Attached {
        session_id: "s1".into(),
        read_only: false,
        dialogs: vec![
            json!({"type": "extension_ui_request", "id": "d1", "method": "input",
            "title": "Grid passphrase\nsecond line", "secret": true}),
        ],
        history: json!({"messages": [
            {"role": "user", "timestamp": 1000, "content": "renew"},
            {"role": "assistant", "timestamp": 2000, "content": [
                call("ask", "ask_secret"), call("read", "read"), call("grep", "grep")]}
        ], "toolCallStarts": {"ask": 2000}}),
        agents: json!({"agents": []}),
    };
    let state = json!({"type": "response", "command": "get_state", "success": true,
        "data": {"isStreaming": true}});
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    for attach in ["first", "again"] {
        chat.update(&mut cx, |chat, cx| {
            chat.on_hub_event(0, crate::server::Event::Host(0, attached()), cx);
            chat.apply_rpc(state.clone(), cx);
            cx.notify();
        });
        draw(&mut cx, window);
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("dialog-title").is_some(),
            "{attach} attach shows the dialog"
        );
        chat.read_with(&cx, |chat, _| {
            assert!(chat.session.dialog.is_some());
            let dialog = chat.session.main.active_dialog().expect("dialog");
            assert!(matches!(
                dialog.kind,
                crate::dialog::DialogKind::Input { secret: true, .. }
            ));
            assert_eq!(
                chat.working_status().unwrap().0,
                "Waiting for your input: Grid passphrase · Turn:"
            );
            let grep = chat.session.main.rows().iter().find_map(|row| match row {
                crate::transcript::Row::Tool(tool) if tool.id == "grep" => Some(tool),
                _ => None,
            });
            let grep = grep.expect("grep row");
            assert_eq!(grep.status, crate::transcript::ToolStatus::Pending);
            assert_eq!(crate::worklog::elapsed_ms(grep, 9_000_000), None);
        });
    }
    chat.update(&mut cx, |chat, cx| {
        chat.apply_rpc(json!({"type": "extension_ui_dismiss", "id": "d1"}), cx);
        assert_eq!(
            chat.working_status().unwrap().0,
            "Running ask_secret... · Turn:"
        );
    });
}

/// The report: a click on a running session in the sessions list only
/// selected it. It now opens it, and the list closes.
#[gpui_kit::test]
fn a_click_on_a_running_session_in_the_sessions_list_opens_it(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.session.selected = None);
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
            chat.session
                .selected
                .as_ref()
                .map(|s| s.session_id.as_str()),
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
                chat.session.selected = None;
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
                chat.session
                    .selected
                    .as_ref()
                    .map(|s| s.session_id.as_str()),
                (!repaint).then_some("s1")
            );
        });
    }
}

/// The report: with the prompt box shown, Ctrl+L did nothing until a click
/// on the window. gpui blurs the window when the focused element is
/// released (a closed menu or panel), and with no focused element no window
/// key reached the app.
#[gpui_kit::test]
fn window_keys_work_after_the_focused_element_is_released(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update(|cx| {
        super::picker::bind_keys(cx);
        super::sessions_view::bind_keys(cx);
    });
    draw(cx, window);
    cx.update_window(window, |_, window, cx| {
        let released = cx.focus_handle();
        window.focus(&released, cx);
    })
    .unwrap();
    chat.update(cx, |_, cx| cx.notify());
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l");
    draw(cx, window);
    chat.read_with(cx, |chat, _| assert!(chat.sessions_view().is_some()));
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    cx.simulate_keystrokes(window, "h i");
    chat.read_with(cx, |chat, cx| {
        assert!(chat.sessions_view().is_none());
        assert_eq!(chat.input.read(cx).value(), "hi");
    });
}

#[gpui_kit::test]
fn page_keys_return_to_the_prompt_draft_and_workflow_cards(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        for i in 0..80 {
            chat.apply_rpc(json!({"type":"message_end", "message":{"role":"user", "content":format!("history {i}")}}), cx);
        }
        for key in ["goal", "mission"] {
            chat.apply_rpc(json!({"type":"extension_ui_request", "method":"setStatus", "statusKey":key, "statusText":format!("{key}: review")}), cx);
        }
    });
    let mut visual = VisualTestContext::from_window(window, cx);
    draw(&mut visual, window);
    visual.simulate_keystrokes("h i");
    let controls = [
        "composer-enter-mode",
        "workflow-toggle-goal",
        "workflow-toggle-mission",
    ];
    for (keys, visible) in [
        ("pageup pageup pageup", false),
        ("pagedown pagedown pagedown pagedown", true),
    ] {
        visual.simulate_keystrokes(keys);
        draw(&mut visual, window);
        let viewport = visual.debug_bounds("chat-timeline").unwrap();
        for id in controls {
            let shown = visual
                .debug_bounds(id)
                .is_some_and(|bounds| viewport.contains(&bounds.center()));
            assert_eq!(shown, visible, "{id} after {keys}");
        }
    }
    visual.simulate_keystrokes("x");
    chat.read_with(&visual, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "hix")
    });
}

/// A reply scrolled out of the drawn rows can still own the keyboard.
#[gpui_kit::test]
fn window_keys_work_after_the_focused_reply_scrolled_out_of_view(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        for i in 0..60 {
            let text = format!("reply {i}\n\nsecond line\n\nthird line");
            let content = json!([{"type":"text", "text":text}]);
            chat.apply_rpc(
                json!({"type":"message_end", "message":{"role":"assistant", "content":content}}),
                cx,
            );
        }
        cx.notify();
    });
    draw(cx, window);
    draw(cx, window);
    let last = chat.read_with(cx, |chat, _| chat.shown().rows().len() - 1);
    let reply = chat.read_with(cx, |chat, _| {
        chat.row_display.markdown[last]
            .clone()
            .expect("the last reply is drawn")
    });
    let leave_the_focused_reply = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            reply.read(cx).focus_handle().clone().focus(window, cx)
        })
        .unwrap();
        chat.update(cx, |chat, cx| {
            chat.scroller.update(cx, |scroller, cx| {
                scroller.scroll_to_item(10, cx);
            })
        });
        draw(cx, window);
        draw(cx, window);
    };
    leave_the_focused_reply(cx);
    let top = |cx: &mut TestAppContext| {
        chat.read_with(cx, |chat, cx| chat.scroller.read(cx).logical_scroll_top())
    };
    let before = top(cx);
    cx.simulate_keystrokes(window, "pageup");
    draw(cx, window);
    let after = top(cx);
    assert!(
        (after.item_ix, after.offset_in_item) < (before.item_ix, before.offset_in_item),
        "PageUp scrolled up: before {before:?}, after {after:?}"
    );
    leave_the_focused_reply(cx);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_modifiers_change(gpui_kit::Modifiers {
        platform: true,
        ..Default::default()
    });
    visual.simulate_modifiers_change(Default::default());
    chat.read_with(cx, |chat, cx| {
        assert_eq!(
            chat.input.read(cx).value(),
            "",
            "a tap of Super types nothing"
        )
    });
    leave_the_focused_reply(cx);
    cx.simulate_keystrokes(window, "ctrl-l");
    cx.run_until_parked();
    chat.read_with(cx, |chat, _| {
        assert!(chat.sessions_view().is_some(), "a shortcut runs too")
    });
}

#[gpui_kit::test]
fn the_header_icon_opens_the_page_of_the_sessions_project(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.project_links =
            crate::project_links::ProjectLinks::parse("p http://nas.lan/requests/ Your requests");
    });
    draw(cx, window);
    click(cx, window, "project-link");
    assert_eq!(cx.opened_url().as_deref(), Some("http://nas.lan/requests/"));
    chat.update(cx, |chat, cx| {
        chat.project_links = Default::default();
        cx.notify();
    });
    draw(cx, window);
    let mut cx = VisualTestContext::from_window(window, cx);
    assert!(cx.debug_bounds("project-link").is_none());
}
