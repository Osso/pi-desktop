//! Per-session drafts, prompt history, and rejected submissions.

use super::*;

#[gpui_kit::test]
fn up_and_down_move_the_caret_in_a_multiline_draft_with_prompt_history(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"message_start", "message":{
        "role":"user", "content":[{"type":"text", "text":"prior prompt"}]}}),
            cx,
        )
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "up");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "prior prompt")
    });
    cx.simulate_keystrokes(window, "down a shift-enter b");
    draw(cx, window);
    cx.simulate_keystrokes(window, "up x down y");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "ax\nby")
    });
}

fn build_prompt_history_entry(prompt: &str) -> Value {
    json!({"type":"message_start", "message":{"role":"user", "content":[{"type":"text", "text":prompt}]}})
}

#[gpui_kit::test]
fn sending_a_recalled_prompt_ends_history_browsing(cx: &mut TestAppContext) {
    for (submit, behavior) in [("enter", "steer"), ("alt-enter", "followUp")] {
        let (window, chat) = open_chat(cx);
        cx.update(super::picker::bind_keys);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.apply_rpc(build_prompt_history_entry("repeat"), cx);
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "up");
        cx.simulate_keystrokes(window, submit);
        chat.update(cx, |chat, cx| {
            let command = chat
                .hosts
                .take_outbox(0)
                .into_iter()
                .find(|frame| frame["command"]["type"] == "prompt")
                .expect("submitted prompt");
            assert_eq!(command["command"]["message"], "repeat");
            assert_eq!(command["command"]["streamingBehavior"], behavior);
            chat.apply_rpc(
                json!({"type":"response", "command":"prompt",
                "id":command["command"]["id"], "success":true}),
                cx,
            );
            cx.notify();
        });
        draw(cx, window);
        assert!(!pending_is_visible(cx, window));
        cx.update_window(window, |_, window, cx| {
            chat.read(cx)
                .input
                .clone()
                .update(cx, |input, cx| input.focus(window, cx));
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, "r e p e a t");
        chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "repeat", "draft before Down")
        });
        cx.simulate_keystrokes(window, "down");
        chat.read_with(cx, |chat, cx| {
            assert_eq!(
                chat.input.read(cx).value(),
                "repeat",
                "fresh draft after {submit}"
            )
        });
    }
}

#[gpui_kit::test]
fn a_recalled_prompt_in_another_session_cannot_clear_a_matching_draft(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let prompt = "repeat";
    chat.update(cx, |chat, _| {
        chat.links.clear();
        let mut second = chat.hosts.list[0].sessions[0].clone();
        second.session_id = "s2".into();
        second.runtime_instance_id = Some("r2".into());
        chat.hosts.list[0].sessions.push(second);
    });
    let add_prompt = |cx: &mut TestAppContext| {
        chat.update(cx, |chat, cx| {
            chat.apply_rpc(build_prompt_history_entry(prompt), cx)
        });
        draw(cx, window);
    };
    let text = |cx: &mut TestAppContext| {
        chat.read_with(cx, |chat, cx| chat.input.read(cx).value().to_string())
    };
    draw(cx, window);
    cx.simulate_keystrokes(window, "r e p e a t");
    assert_eq!(text(cx), prompt);
    switch_session_and_render(cx, window, &chat, "s2", "r2");
    add_prompt(cx);
    cx.simulate_keystrokes(window, "up");
    assert_eq!(text(cx), prompt);
    switch_session_and_render(cx, window, &chat, "s1", "r1");
    add_prompt(cx);
    assert_eq!(text(cx), prompt);
    cx.simulate_keystrokes(window, "down");
    assert_eq!(
        text(cx),
        prompt,
        "Down must leave the restored draft intact"
    );
}

#[gpui_kit::test]
fn restoring_queued_text_does_not_interrupt_session_search(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update(super::picker::bind_keys);
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l");
    draw(cx, window);
    cx.simulate_keystrokes(window, "a");
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"response", "command":"clear_queue", "success":true,
            "data":{"steering":["draft"], "followUp":[]}}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "b");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.sessions_view().unwrap().filter.read(cx).value(), "ab");
        assert_eq!(chat.input.read(cx).value(), "draft");
    });
}

#[gpui_kit::test]
fn queued_text_returned_before_a_switch_stays_with_its_original_draft(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].sessions.push(SessionSummary::from_value(&json!({
            "sessionId":"s2", "cwd":"/fixture", "status":"running", "owner":"server", "runtimeInstanceId":"r2"
        })).unwrap());
    });
    draw(cx, window);
    let restore = |text: &str| {
        json!({"type":"response", "command":"clear_queue", "success":true,
        "data":{"steering":[text], "followUp":[]}})
    };
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.input
                .update(cx, |input, cx| input.set_value("A draft", window, cx));
            chat.apply_rpc(restore("A only"), cx);
            chat.apply_rpc(restore("A follow-up"), cx);
            chat.open_session(0, "s2", cx);
            chat.hosts.take_outbox(0);
        });
    })
    .unwrap();
    draw(cx, window);
    chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), ""));
    switch_session_and_render(cx, window, &chat, "s1", "r1");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(
            chat.input.read(cx).value(),
            "A only\n\nA follow-up\n\nA draft"
        )
    });
}

#[gpui_kit::test]
fn switching_sessions_restores_only_their_own_text_and_attachments(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("attachment fixture directory");
    let copied = fixture_file(dir.path(), "a-copied.txt");
    let copying = fixture_file(dir.path(), "a-copying.txt");
    let other = fixture_file(dir.path(), "b-file.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = false;
        let session = SessionSummary::from_value(&json!({"sessionId": "s2",
            "cwd": "/fixture", "status": "running", "owner": "server",
            "runtimeInstanceId": "r2"}))
        .expect("second session fixture");
        chat.hosts.list[0].sessions.push(session);
    });
    draw(cx, window);

    chat.update(cx, |chat, cx| {
        simulate_upload(
            chat,
            &copied,
            UploadState::Copied("/fixture/a-copy.txt".into()),
        );
        simulate_upload(
            chat,
            &copying,
            UploadState::Copying("/fixture/a-pending.txt".into()),
        );
        cx.notify();
    });
    submit_text(cx, window, &chat, "A prompt waiting for its files");
    draw(cx, window);
    assert!(pending_is_visible(cx, window));
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );

    switch_session_and_render(cx, window, &chat, "s2", "r2");
    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "");
        assert!(chat.composer.files.is_empty());
        assert!(chat.upload_state(&copied).is_none());
        assert!(chat.upload_state(&copying).is_none());
    });
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            simulate_upload(
                chat,
                &other,
                UploadState::Copied("/fixture/b-copy.txt".into()),
            );
            chat.input
                .update(cx, |input, cx| input.set_value("B draft", window, cx));
            cx.notify();
        });
    })
    .unwrap();
    draw(cx, window);

    switch_session_and_render(cx, window, &chat, "s1", "r1");
    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "A prompt waiting for its files");
        assert_eq!(chat.composer.files, [copied.clone(), copying.clone()]);
        assert!(matches!(chat.upload_state(&copied), Some(UploadState::Copied(path)) if path == "/fixture/a-copy.txt"));
        assert!(matches!(chat.upload_state(&copying), Some(UploadState::Copying(_))));
        assert!(chat.upload_state(&other).is_none());
    });

    switch_session_and_render(cx, window, &chat, "s2", "r2");
    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "B draft");
        assert_eq!(chat.composer.files.as_slice(), std::slice::from_ref(&other));
        assert!(matches!(chat.upload_state(&other), Some(UploadState::Copied(path)) if path == "/fixture/b-copy.txt"));
        assert!(chat.upload_state(&copied).is_none());
        assert!(chat.upload_state(&copying).is_none());
    });
}

#[gpui_kit::test]
fn a_prompt_rejected_after_switching_away_resends_with_its_copied_remote_path(
    cx: &mut TestAppContext,
) {
    check_remote_reply_after_switch(cx, false);
}

#[gpui_kit::test]
fn late_acceptance_releases_only_the_original_sessions_copy(cx: &mut TestAppContext) {
    check_remote_reply_after_switch(cx, true);
}

fn check_remote_reply_after_switch(cx: &mut TestAppContext, accepted: bool) {
    let dir = tempfile::tempdir().expect("attachment fixture directory");
    let copied = fixture_file(dir.path(), "a-copied.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = false;
        let session = SessionSummary::from_value(&json!({"sessionId": "s2",
            "cwd": "/fixture", "status": "running", "owner": "server",
            "runtimeInstanceId": "r2"}))
        .expect("second session fixture");
        chat.hosts.list[0].sessions.push(session);
    });
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        simulate_upload(
            chat,
            &copied,
            UploadState::Copied("/fixture/a-copy.txt".into()),
        );
        cx.notify();
    });
    submit_text(cx, window, &chat, "Review this file");
    draw(cx, window);
    assert!(pending_is_visible(cx, window));
    let frame = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .into_iter()
        .find(|f| f["command"]["type"] == "prompt")
        .expect("prompt sent");
    assert_eq!(
        frame["command"]["message"],
        "Review this file\n/fixture/a-copy.txt"
    );

    let original = chat.read_with(cx, |chat, _| chat.session.selected.clone().unwrap());
    switch_session_and_render(cx, window, &chat, "s2", "r2");
    assert!(!pending_is_visible(cx, window));
    chat.update(cx, |chat, cx| {
        simulate_upload(
            chat,
            &copied,
            UploadState::Copied("/fixture/b-copy.txt".into()),
        );
        let mut response = json!({"type":"response", "id":frame["command"]["id"],
            "command":"prompt", "success":accepted});
        if !accepted {
            response["error"] = json!("Agent is busy");
        }
        let reply = json!({"type":"response", "command":"session_rpc", "id":frame["id"],
            "success":true, "data":{"response":response}});
        for event in chat.hosts.receive(0, reply) {
            chat.on_hub_event(0, event, cx);
        }
        cx.notify();
    });
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "");
        assert_eq!(chat.composer.drafts.contains_key(&original), !accepted);
        assert!(matches!(chat.upload_state(&copied), Some(UploadState::Copied(path)) if path == "/fixture/b-copy.txt"));
    });

    switch_session_and_render(cx, window, &chat, "s1", "r1");
    if accepted {
        chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "");
            assert!(chat.composer.files.is_empty());
            assert!(chat.upload_state(&copied).is_none());
        });
        return;
    }
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Review this file");
        assert_eq!(chat.composer.files.as_slice(), std::slice::from_ref(&copied));
        assert!(
            matches!(chat.upload_state(&copied), Some(UploadState::Copied(path)) if path == "/fixture/a-copy.txt"),
            "the rejected prompt must keep its copied remote path"
        );
    });
    submit_text(cx, window, &chat, "Review this file");
    let resent = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .into_iter()
        .find(|f| f["command"]["type"] == "prompt")
        .expect("prompt resent after rejection");
    assert_eq!(
        resent["command"]["message"],
        "Review this file\n/fixture/a-copy.txt"
    );
}

#[gpui_kit::test]
fn an_unqueueable_session_start_keeps_the_first_prompt_editable(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.session.selected = None;
        chat.hosts.disconnected(0, "hub unreachable".into());
        cx.notify();
    });
    draw(cx, window);
    submit_text(cx, window, &chat, "keep this draft");
    draw(cx, window);
    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "keep this draft");
        assert!(chat.session.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:true } if text.contains("hub unreachable"))));
    });
}

#[gpui_kit::test]
fn a_restore_without_selection_waits_for_its_draft(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    cx.simulate_input(window, "session draft");
    chat.update(cx, |chat, cx| {
        chat.leave_session(cx);
        cx.notify();
    });
    draw(cx, window);

    chat.update(cx, |chat, cx| {
        chat.restore_to_composer("new session draft".into());
        chat.open_session(0, "s1", cx);
        cx.notify();
    });
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "session draft");
    });

    chat.update(cx, |chat, cx| {
        chat.leave_session(cx);
        cx.notify();
    });
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "new session draft");
    });
}

#[gpui_kit::test]
fn switching_during_send_keeps_the_prompt_with_its_original_session(cx: &mut TestAppContext) {
    for dispatched in [false, true] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| {
            chat.links.clear();
            let other = json!({"sessionId":"s2","status":"running","owner":"server","runtimeInstanceId":"r2"});
            chat.hosts.list[0]
                .sessions
                .push(SessionSummary::from_value(&other).unwrap());
            if !dispatched {
                chat.hosts.attach(0, "s1").unwrap();
            }
        });
        submit_text(cx, window, &chat, "only A");
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let prompts: Vec<_> = frames
            .iter()
            .filter(|f| f["command"]["type"] == "prompt")
            .collect();
        assert_eq!(prompts.len(), usize::from(dispatched));
        switch_session_and_render(cx, window, &chat, "s2", "r2");
        assert!(!pending_is_visible(cx, window));
        chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), ""));
        switch_session_and_render(cx, window, &chat, "s1", "r1");
        assert_eq!(pending_is_visible(cx, window), dispatched);
        if let Some(frame) = prompts.first() {
            assert_eq!(frame["sessionId"], "s1");
            let reply = json!({"type":"response","command":"session_rpc","id":frame["id"],"success":true,
                "data":{"response":{"type":"response","id":frame["command"]["id"],"command":"prompt","success":true}}});
            chat.update(cx, |chat, cx| {
                for event in chat.hosts.receive(0, reply) {
                    chat.on_hub_event(0, event, cx);
                }
                cx.notify();
            });
            draw(cx, window);
            assert!(!pending_is_visible(cx, window));
        }
        let expected = if dispatched { "" } else { "only A" };
        chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), expected)
        });
    }
}

#[gpui_kit::test]
fn a_rejected_async_prompt_is_editable_again(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    submit_text(cx, window, &chat, "retry this prompt");
    draw(cx, window);

    let prompt_id: Value = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .into_iter()
        .find(|frame| frame["command"]["type"] == "prompt")
        .expect("main prompt sent")["command"]["id"]
        .clone();
    cx.simulate_keystrokes(window, "x");
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "response", "id": prompt_id, "command": "prompt",
                "success": false, "error": "session rejected prompt"}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);

    assert!(!pending_is_visible(cx, window));
    cx.simulate_keystrokes(window, "y");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "retry this prompty")
    });
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
}

/// `$EDITOR` closed with nothing changed, but the text typed meanwhile was
/// reported as a conflict: the read-back text has no final newline.
#[gpui_kit::test]
fn an_unchanged_editor_file_leaves_the_text_typed_meanwhile(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            let owner = chat.session.selected.clone().unwrap();
            chat.input
                .update(cx, |input, cx| input.set_value("draft\nmore", window, cx));
            chat.apply_editor_text(owner, "draft\n", "draft".into(), window, cx);
        });
    })
    .unwrap();
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "draft\nmore");
        let kept = chat.shown().rows().iter().any(|row| {
            matches!(row, crate::transcript::Row::Notice { text, .. } if text.contains("Both texts"))
        });
        assert!(!kept, "no conflict is reported");
    });
}
