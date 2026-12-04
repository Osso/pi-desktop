use super::attach::{Upload, UploadState};
use crate::app::tests::{draw, open_chat};
use crate::server::SessionSummary;
use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn submit_text(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    chat: &gpui_kit::Entity<super::ChatView>,
    text: &str,
) {
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
            chat.submit(window, cx);
        });
    })
    .unwrap();
}

fn pending_is_visible(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle) -> bool {
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.debug_bounds("pending-submission").is_some()
}

#[gpui_kit::test]
fn typing_a_command_prefix_then_down_and_tab_completes_the_highlighted_command(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.commands.load(&[
            json!({"name":"report-daily"}),
            json!({"name":"report-weekly"}),
        ])
    });
    draw(cx, window);
    cx.simulate_input(window, "/");
    cx.simulate_keystrokes(window, "r e p");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "/rep")
    });
    cx.simulate_keystrokes(window, "down tab");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "/report-weekly ")
    });
}

#[gpui_kit::test]
fn submitting_slash_commands_keeps_local_arguments_and_extension_prompts(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    submit_text(cx, window, &chat, "/name\t Release  notes");
    submit_text(cx, window, &chat, "/summarize\t Release  notes");
    chat.update(cx, |chat, _| {
        let frames = chat.hosts.take_outbox(0);
        let commands: Vec<_> = frames.iter().map(|f| &f["command"]).collect();
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0]["type"], "set_session_name");
        assert_eq!(commands[0]["name"], "Release  notes");
        assert_eq!(commands[1]["type"], "prompt");
        assert_eq!(commands[1]["message"], "/summarize\t Release  notes");
    });
}

#[gpui_kit::test]
fn tab_completes_the_local_session_id_command_and_enter_copies_the_id(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    cx.simulate_input(window, "/session-i");
    cx.simulate_keystrokes(window, "tab");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "/session-id ")
    });
    cx.simulate_keystrokes(window, "enter");
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("s1"));
}

#[gpui_kit::test]
fn switching_sessions_clears_old_extension_command_suggestions(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let commands = |name| json!({"type":"response", "command":"get_commands", "success":true, "data":{"commands":[{"name":name}]}});
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let mut second = chat.hosts.list[0].sessions[0].clone();
        second.session_id = "s2".into();
        second.runtime_instance_id = Some("r2".into());
        chat.hosts.list[0].sessions.push(second);
        chat.apply_rpc(commands("project-first"), cx);
    });
    draw(cx, window);
    cx.simulate_input(window, "/project-");
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert!(
        visual
            .debug_bounds("command-suggestion-project-first")
            .is_some()
    );
    switch_session_and_render(cx, window, &chat, "s2", "r2");
    cx.simulate_input(window, "/project-");
    draw(cx, window);
    assert!(
        visual
            .debug_bounds("command-suggestion-project-first")
            .is_none()
    );
    chat.read_with(cx, |chat, _| {
        assert_eq!(
            chat.commands.complete("/session-i", 0).as_deref(),
            Some("/session-id ")
        )
    });
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(commands("project-second"), cx);
        cx.notify();
    });
    draw(cx, window);
    assert!(
        visual
            .debug_bounds("command-suggestion-project-second")
            .is_some()
    );
}

#[gpui_kit::test]
fn tab_keeps_the_highlighted_command_on_refresh_and_clamps_when_it_disappears(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    let refresh = |cx: &mut TestAppContext, names: &[&str]| {
        let commands: Vec<_> = names.iter().map(|name| json!({"name": name})).collect();
        chat.update(cx, |chat, cx| chat.apply_rpc(json!({"type": "response", "command": "get_commands", "success": true, "data": {"commands": commands}}), cx));
        draw(cx, window);
    };
    let inserted = &[
        "report-annual",
        "report-daily",
        "report-monthly",
        "report-weekly",
    ][..];
    for (keys, updated, expected) in [
        (Some("down down"), inserted, "/report-weekly "),
        (Some("down up"), inserted, "/report-daily "),
        (None, inserted, "/report-annual "),
        (
            Some("down down"),
            &["report-daily", "report-monthly"][..],
            "/report-monthly ",
        ),
    ] {
        refresh(cx, &["report-daily", "report-monthly", "report-weekly"]);
        cx.simulate_input(window, "/rep");
        if let Some(keys) = keys {
            cx.simulate_keystrokes(window, keys);
        }
        refresh(cx, updated);
        cx.simulate_keystrokes(window, "tab");
        chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), expected)
        });
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| chat.clear_submitted_draft(window, cx))
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn tab_keeps_the_highlighted_command_after_a_malformed_refresh(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"response", "command":"get_commands", "success":true,
            "data":{"commands":[{"name":"report-daily"}, {"name":"report-weekly"}]}}),
            cx,
        );
    });
    draw(cx, window);
    cx.simulate_input(window, "/rep");
    cx.simulate_keystrokes(window, "down");
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(json!({"type":"response", "command":"get_commands", "success":true,
            "data":{"commands":null}}), cx);
        assert!(chat.main.rows().iter().any(|row| matches!(row,
            crate::transcript::Row::Notice { text, error: true } if text == "get_commands returned no commands array")));
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "tab");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "/report-weekly ")
    });
}

#[gpui_kit::test]
fn selecting_an_exact_command_name_leaves_the_composer_ready_for_arguments(
    cx: &mut TestAppContext,
) {
    for click in [true, false] {
        let (window, chat) = open_chat(cx);
        draw(cx, window);
        cx.simulate_input(window, "/name");
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let row = visual
            .debug_bounds("command-suggestion-name")
            .expect("name suggestion");
        if click {
            visual.simulate_click(row.center(), Default::default());
        } else {
            visual.simulate_keystrokes("tab");
        }
        visual.simulate_keystrokes("a");
        chat.read_with(&visual, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "/name a")
        });
    }
}

#[gpui_kit::test]
fn refreshing_commands_during_a_click_cannot_insert_the_replacement(cx: &mut TestAppContext) {
    for repaint in [false, true] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| {
            chat.commands.load(&[
                json!({"name":"report-weekly"}),
                json!({"name":"report-yearly"}),
            ])
        });
        draw(cx, window);
        cx.simulate_input(window, "/rep");
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let at = visual
            .debug_bounds("command-suggestion-report-weekly")
            .unwrap()
            .center();
        visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
        chat.update(&mut visual, |chat, cx| {
            chat.apply_rpc(json!({"type":"response", "command":"get_commands", "success":true, "data":{"commands":[{"name":"report-daily"},{"name":"report-weekly"}]}}),cx);
            if repaint { cx.notify(); }
        });
        if repaint {
            draw(&mut visual, window);
        }
        visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
        chat.read_with(&visual, |chat, cx| {
            assert_eq!(
                chat.input.read(cx).value(),
                if repaint { "/rep" } else { "/report-weekly " }
            )
        });
    }
}

#[gpui_kit::test]
fn enter_sends_a_prompt_after_completing_its_final_file_token(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fixture_file(dir.path(), "report.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.hosts.list[0].sessions[0].cwd = dir.path().display().to_string();
    });
    draw(cx, window);
    submit_text(cx, window, &chat, "Review:\n  @rep");
    // Enter arrived before the search ended: nothing is sent while it runs.
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
    cx.run_until_parked();
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Review:\n  @report.txt ")
    });
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| chat.submit(window, cx))
    })
    .unwrap();
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let prompts: Vec<_> = frames
        .iter()
        .filter(|f| f["command"]["type"] == "prompt")
        .collect();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["command"]["message"], "Review:\n  @report.txt");
}

/// Tab pressed while the `@file` search runs completes the token when the
/// search ends, and sends nothing.
#[gpui_kit::test]
fn tab_during_a_running_file_search_completes_when_it_ends(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fixture_file(dir.path(), "report.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.hosts.list[0].sessions[0].cwd = dir.path().display().to_string();
        chat.hosts.take_outbox(0);
    });
    draw(cx, window);
    // Text and Tab in one update: the walk has not ended when Tab is handled.
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.input
                .update(cx, |input, cx| input.set_value("see @rep", window, cx));
            chat.complete_command(false, window, cx);
            assert_eq!(chat.input.read(cx).value(), "see @rep");
        })
    })
    .unwrap();
    cx.run_until_parked();
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "see @report.txt ")
    });
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert!(
        sent.iter().all(|f| f["command"]["type"] != "prompt"),
        "{sent:?}"
    );
}

/// Enter pressed while the `@file` search runs completes or sends only the
/// text it was pressed on.
#[gpui_kit::test]
fn a_waiting_file_completion_sends_unmatched_text_and_skips_edited_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fixture_file(dir.path(), "report.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.hosts.list[0].sessions[0].cwd = dir.path().display().to_string();
    });
    draw(cx, window);
    let prompts = |cx: &mut TestAppContext| -> Vec<Value> {
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .into_iter()
            .filter(|f| f["command"]["type"] == "prompt")
            .map(|f| f["command"]["message"].clone())
            .collect()
    };
    submit_text(cx, window, &chat, "Review @zzq");
    assert!(prompts(cx).is_empty());
    cx.run_until_parked();
    assert_eq!(prompts(cx), [json!("Review @zzq")]);

    // An edit before the token while its search runs: neither completed nor sent.
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.hosts.list[0].sessions[0].cwd = dir.path().display().to_string();
    });
    draw(cx, window);
    submit_text(cx, window, &chat, "Review @rep");
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.input.update(cx, |input, cx| {
                input.set_value("Please review @rep", window, cx)
            })
        })
    })
    .unwrap();
    cx.run_until_parked();
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Please review @rep")
    });
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .iter()
            .all(|f| f["command"]["type"] != "prompt")
    );
}

#[gpui_kit::test]
fn file_suggestions_follow_the_query_and_the_working_directory(cx: &mut TestAppContext) {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    fixture_file(first.path(), "alpha-report.txt");
    fixture_file(first.path(), "alpha-notes.txt");
    fixture_file(second.path(), "beta-report.txt");
    let (window, chat) = open_chat(cx);
    let set_cwd = |chat: &mut super::ChatView, dir: &Path| {
        chat.hosts.list[0].sessions[0].cwd = dir.display().to_string();
    };
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        set_cwd(chat, first.path());
    });
    draw(cx, window);
    cx.simulate_input(window, "see @rep");
    draw(cx, window);
    cx.run_until_parked();
    draw(cx, window);
    let shown = |cx: &mut TestAppContext, selector: &'static str| {
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        visual.debug_bounds(selector).is_some()
    };
    assert!(
        shown(cx, "file-suggestion-alpha-report.txt")
            && !shown(cx, "file-suggestion-alpha-notes.txt")
    );
    fixture_file(first.path(), "late-report.txt");
    chat.update(cx, |_, cx| cx.notify());
    draw(cx, window);
    cx.run_until_parked();
    draw(cx, window);
    assert!(!shown(cx, "file-suggestion-late-report.txt"));
    cx.simulate_input(window, "z");
    draw(cx, window);
    cx.run_until_parked();
    draw(cx, window);
    assert!(
        !shown(cx, "file-suggestion-alpha-report.txt"),
        "@repz matches nothing"
    );
    cx.simulate_keystrokes(window, "backspace");
    draw(cx, window);
    cx.run_until_parked();
    draw(cx, window);
    assert!(shown(cx, "file-suggestion-late-report.txt"));
    chat.update(cx, |chat, cx| {
        set_cwd(chat, second.path());
        cx.notify();
    });
    draw(cx, window);
    cx.run_until_parked();
    draw(cx, window);
    assert!(
        shown(cx, "file-suggestion-beta-report.txt")
            && !shown(cx, "file-suggestion-alpha-report.txt")
    );
}

#[gpui_kit::test]
fn a_remote_session_sends_the_file_token_even_when_its_cwd_exists_locally(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fixture_file(dir.path(), "report-local-only.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = false;
        chat.hosts.list[0].sessions[0].cwd = dir.path().display().to_string();
    });
    draw(cx, window);
    submit_text(cx, window, &chat, "Review @rep");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let messages: Vec<_> = frames
        .iter()
        .map(|frame| &frame["command"])
        .filter(|command| command["type"] == "prompt")
        .map(|command| command["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages, ["Review @rep"]);
}

#[gpui_kit::test]
fn typing_and_enter_are_ignored_until_the_prompt_echo(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    submit_text(cx, window, &chat, "first prompt");
    draw(cx, window);

    assert!(pending_is_visible(cx, window));
    cx.simulate_keystrokes(window, "x enter alt-enter");
    chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), ""));
    let prompt = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .into_iter()
        .find(|frame| frame["command"]["type"] == "prompt")
        .expect("main prompt sent");
    assert_eq!(prompt["command"]["message"], "first prompt");
    draw(cx, window);
    assert!(pending_is_visible(cx, window));

    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "message_start", "message": {"role": "user",
                "content": [{"type": "text", "text": "first prompt"}]}}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);

    assert!(!pending_is_visible(cx, window));
    cx.simulate_keystrokes(window, "y");
    chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), "y"));
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
}

#[gpui_kit::test]
fn an_accepted_screenshot_leaves_the_composer_without_waiting_for_transcript_delivery(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.attachments
            .push(PathBuf::from("/tmp/fixture-shot.png"));
    });
    submit_text(cx, window, &chat, "screenshot");
    draw(cx, window);
    assert!(pending_is_visible(cx, window));
    let frame = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .into_iter()
        .find(|frame| frame["command"]["type"] == "prompt")
        .expect("screenshot submitted");
    assert_eq!(
        frame["command"]["message"],
        "screenshot\n/tmp/fixture-shot.png"
    );
    cx.simulate_keystrokes(window, "x");
    chat.update(cx, |chat, cx| {
        let response = json!({"type":"response", "id":frame["id"], "command":"session_rpc", "success":true,
            "data":{"response":{"type":"response", "command":"prompt", "id":frame["command"]["id"], "success":true}}});
        for event in chat.hosts.receive(0,response) { chat.on_hub_event(0,event,cx); }
        cx.notify();
    });
    draw(cx, window);
    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), ""));
}

#[gpui_kit::test]
fn a_steer_stays_pending_until_its_queue_acknowledgement(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.main.set_running(true);
    });
    submit_text(cx, window, &chat, "steer this turn");
    draw(cx, window);

    assert!(pending_is_visible(cx, window));
    let commands = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let prompt = commands
        .iter()
        .find(|frame| frame["command"]["type"] == "prompt")
        .expect("steer prompt sent");
    assert_eq!(prompt["command"]["streamingBehavior"], "steer");
    assert_eq!(prompt["command"]["message"], "steer this turn");
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"queue_update", "steering":[], "followUp":["steer this turn"]}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    assert!(
        pending_is_visible(cx, window),
        "a follow-up cannot confirm a steer"
    );

    cx.simulate_keystrokes(window, "x");
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "queue_update", "steering": ["steer this turn"], "followUp": []}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);

    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "");
    });
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
}

#[gpui_kit::test]
fn an_automatic_detach_reply_does_not_consume_the_ctrl_b_confirmation(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update(super::picker::bind_keys);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.main.set_running(true);
    });
    submit_text(cx, window, &chat, "check progress");
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-b");
    chat.update(cx, |chat, cx| {
        let frames = chat.hosts.take_outbox(0);
        let requests: Vec<_> = frames.iter().filter(|f| f["command"]["type"] == "detach_running_tool").collect();
        assert_eq!(requests.len(), 2);
        for (request, detached) in requests.into_iter().zip([false, true]) {
            let reply = json!({"type":"response","id":request["id"],"command":"session_rpc","success":true,
                "data":{"response":{"type":"response","id":request["command"]["id"],"command":"detach_running_tool",
                                    "success":true,"data":{"detached":detached}}}});
            for event in chat.hosts.receive(0, reply) { chat.on_hub_event(0, event, cx); }
            let notices = chat.main.rows().iter().filter(|row| matches!(row, crate::transcript::Row::Notice { text, error:false } if text == "Detached tool to background job")).count();
            assert_eq!(notices, usize::from(detached));
        }
    });
}

#[gpui_kit::test]
fn ctrl_b_reports_why_the_hub_refused_to_detach_the_tool(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update(super::picker::bind_keys);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.main.set_running(true);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-b");
    chat.update(cx, |chat, cx| {
        let request = chat.hosts.take_outbox(0).into_iter().find(|f| f["command"]["type"] == "detach_running_tool").expect("Ctrl+B request");
        let reply = json!({"type":"response", "command":"session_rpc", "id":request["id"], "success":false,
            "error":{"code":"read_only", "message":"Another client controls the session"}});
        for event in chat.hosts.receive(0, reply) { chat.on_hub_event(0, event, cx); }
        assert!(chat.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:true } if text.contains("Another client controls the session (read_only)"))));
        assert!(chat.main.is_running());
    });
}

#[gpui_kit::test]
fn a_follow_up_stays_pending_until_its_queue_acknowledgement(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.main.set_running(true);
        chat.enter_queues = true;
    });
    submit_text(cx, window, &chat, "follow up after this");
    draw(cx, window);

    assert!(pending_is_visible(cx, window));
    let prompt = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .into_iter()
        .find(|frame| frame["command"]["type"] == "prompt")
        .expect("follow-up prompt sent");
    assert_eq!(prompt["command"]["streamingBehavior"], "followUp");
    assert_eq!(prompt["command"]["message"], "follow up after this");
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"queue_update", "steering":["follow up after this"], "followUp":[]}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    assert!(
        pending_is_visible(cx, window),
        "a steer cannot confirm a follow-up"
    );

    cx.simulate_keystrokes(window, "x");
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "queue_update", "steering": [],
                "followUp": ["follow up after this"]}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);

    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "");
    });
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
}

fn fixture_file(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, name).expect("write attachment fixture");
    path
}

#[gpui_kit::test]
fn attachment_delivery_keeps_the_recipient_selected_at_submit(cx: &mut TestAppContext) {
    for (from, to) in [(Some("a"), Some("b")), (Some("a"), None), (None, Some("b"))] {
        let (window, chat) = open_chat(cx);
        let file = Path::new("notes.txt");
        let owner = chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.agents.load(&[
                json!({"id":"a","lifecycle":"running"}),
                json!({"id":"b","lifecycle":"running"}),
            ]);
            chat.select_agent(from.map(str::to_owned), cx);
            simulate_upload(chat, file, UploadState::Copying("/remote/notes.txt".into()));
            chat.selected.clone()
        });
        draw(cx, window);
        submit_text(cx, window, &chat, "Review");
        draw(cx, window);
        assert!(pending_is_visible(cx, window));
        chat.update(cx, |chat, cx| chat.select_agent(to.map(str::to_owned), cx));
        draw(cx, window);
        assert!(
            !pending_is_visible(cx, window),
            "another transcript shows the pending upload"
        );
        cx.simulate_keystrokes(window, "n o t e");
        chat.update(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "note");
            let before = chat.hosts.take_outbox(0);
            assert!(
                before
                    .iter()
                    .all(|f| f["command"]["type"] == "get_agent_messages")
            );
            chat.finish_upload(owner.as_ref(), file, "/remote/notes.txt".into(), Ok(()), cx);
            let sent = chat.hosts.take_outbox(0);
            assert_eq!(sent.len(), 1);
            let command = &sent[0]["command"];
            assert_eq!(command["agentId"].as_str(), from);
            assert_eq!(
                command["type"],
                if from.is_some() {
                    "steer_agent"
                } else {
                    "prompt"
                }
            );
            assert_eq!(command["message"], "Review\n/remote/notes.txt");
        });
        draw(cx, window);
        assert!(!pending_is_visible(cx, window));
        chat.update(cx, |chat, cx| {
            chat.select_agent(from.map(str::to_owned), cx)
        });
        draw(cx, window);
        assert!(
            pending_is_visible(cx, window),
            "the recipient still awaits acknowledgement"
        );
    }
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_local_attachment_never_substitutes_a_different_filename(cx: &mut TestAppContext) {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let dir = tempfile::tempdir().unwrap();
    let selected = dir.path().join(OsStr::from_bytes(b"report-\xff.txt"));
    std::fs::write(&selected, "selected report").unwrap();
    let other = fixture_file(dir.path(), "report-�.txt");
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.attach_files(std::slice::from_ref(&selected), cx);
    });
    submit_text(cx, window, &chat, "Read this report");
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        let frames = chat.hosts.take_outbox(0);
        assert!(frames.is_empty(), "wrong file sent: {frames:?}");
        assert_eq!(chat.input.read(cx).value(), "Read this report");
        assert_eq!(chat.attachments.as_slice(), std::slice::from_ref(&selected));
        assert!(chat.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:true } if text.contains("UTF-8"))));
        chat.remove_attachment(&selected, cx);
        chat.attach_files(std::slice::from_ref(&other), cx);
    });
    cx.simulate_keystrokes(window, "enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0]["command"]["message"],
        format!("Read this report\n{}", other.to_str().unwrap())
    );
}

#[gpui_kit::test]
fn restoring_a_rejected_message_keeps_each_attachment_once(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let first = PathBuf::from("overview.txt");
    let shared = PathBuf::from("notes.txt");
    let last = PathBuf::from("appendix.txt");
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.agents
            .load(&[json!({"id":"reader", "lifecycle":"running"})]);
        chat.select_agent(Some("reader".into()), cx);
        chat.attach_files(&[first.clone(), shared.clone()], cx);
        chat.hosts.take_outbox(0);
    });
    submit_text(cx, window, &chat, "Review");
    chat.update(cx, |chat, cx| {
        let request = chat.hosts.take_outbox(0).pop().unwrap();
        assert_eq!(request["command"]["type"], "steer_agent");
        chat.select_main(cx);
        chat.attach_files(&[last.clone(), shared.clone()], cx);
        chat.apply_rpc(json!({"type":"response", "command":"steer_agent", "id":request["command"]["id"], "success":false,"error":"agent stopped"}), cx);
        assert_eq!(chat.attachments, [first, shared, last]);
    });
}

#[gpui_kit::test]
fn a_childs_acknowledgement_keeps_another_childs_upload_of_the_same_file(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let file = Path::new("notes.txt");
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents.load(&[
            json!({"id":"a","lifecycle":"running"}),
            json!({"id":"b","lifecycle":"running"}),
        ]);
        chat.select_agent(Some("a".into()), cx);
        simulate_upload(chat, file, UploadState::Copied("/remote/first.txt".into()));
        chat.hosts.take_outbox(0);
    });
    draw(cx, window);
    submit_text(cx, window, &chat, "First");
    let first = chat.update(cx, |chat, cx| {
        let frame = chat.hosts.take_outbox(0).pop().unwrap();
        assert_eq!(frame["command"]["agentId"], "a");
        chat.select_agent(Some("b".into()), cx);
        simulate_upload(
            chat,
            file,
            UploadState::Copying("/remote/second.txt".into()),
        );
        chat.hosts.take_outbox(0);
        frame
    });
    submit_text(cx, window, &chat, "Second");
    chat.update(cx, |chat, cx| {
        assert!(chat.hosts.take_outbox(0).is_empty());
        chat.apply_rpc(json!({"type":"response", "command":"steer_agent", "id":first["command"]["id"], "success":true}), cx);
        let owner = chat.selected.clone();
        chat.finish_upload(owner.as_ref(), file, "/remote/second.txt".into(), Ok(()), cx);
        let sent = chat.hosts.take_outbox(0);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["command"]["agentId"], "b");
        assert_eq!(sent[0]["command"]["message"], "Second\n/remote/second.txt");
    });
}

#[gpui_kit::test]
fn remote_child_uses_the_uploaded_image_after_the_local_file_is_removed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = fixture_file(dir.path(), "chart.png");
    let remote = "/remote/chart.png";
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents
            .load(&[json!({"id":"reader", "lifecycle":"running"})]);
        chat.select_agent(Some("reader".into()), cx);
        simulate_upload(chat, &file, UploadState::Copied(remote.into()));
        chat.hosts.take_outbox(0);
    });
    std::fs::remove_file(file).unwrap();
    draw(cx, window);
    submit_text(cx, window, &chat, "Read the chart");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1);
    let command = &frames[0]["command"];
    assert_eq!(command["type"], "steer_agent");
    assert_eq!(command["agentId"], "reader");
    assert_eq!(command["message"], "Read the chart\n/remote/chart.png");
    assert!(command.get("images").is_none());
}

/// Supply an upload at the transfer boundary without launching ssh or scp.
fn simulate_upload(chat: &mut super::ChatView, path: &Path, state: UploadState) {
    chat.attachments.push(path.to_owned());
    let host = chat.other_machine().expect("fixture machine is remote");
    chat.uploads.insert(path.to_owned(), Upload { host, state });
}

pub(super) fn switch_session_and_render(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    chat: &gpui_kit::Entity<super::ChatView>,
    session_id: &str,
    runtime: &str,
) {
    let attach = chat.update(cx, |chat, cx| {
        chat.open_session(0, session_id, cx);
        assert!(chat.loading);
        let frames = chat.hosts.take_outbox(0);
        assert!(
            frames
                .iter()
                .all(|frame| frame["command"]["type"] != "prompt")
        );
        frames
            .into_iter()
            .find(|frame| frame["type"] == "attach_session")
            .expect("session switch requested attachment")
    });
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        let response = json!({"type": "response", "id": attach["id"],
        "command": "attach_session", "success": true, "data": {
            "mode": "control", "runtimeInstanceId": runtime, "firstSequence": 0,
            "snapshot": {"get_messages": {"messages": []}}
        }});
        for event in chat.hosts.receive(0, response) {
            chat.on_hub_event(0, event, cx);
        }
        assert!(!chat.loading);
        cx.notify();
    });
    draw(cx, window);
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert!(
        frames
            .iter()
            .all(|frame| frame["command"]["type"] != "prompt")
    );
}

#[gpui_kit::test]
fn file_picker_returns_to_the_session_that_opened_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = fixture_file(dir.path(), "A-only.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.hosts.list[0].sessions.push(SessionSummary::from_value(&json!({
            "sessionId":"s2", "cwd":"/fixture", "status":"running", "owner":"server", "runtimeInstanceId":"r2"
        })).unwrap());
        chat.pick_attachments(cx);
    });
    switch_session_and_render(cx, window, &chat, "s2", "r2");
    cx.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    cx.run_until_parked();
    chat.read_with(cx, |chat, _| assert!(chat.attachments.is_empty()));
    switch_session_and_render(cx, window, &chat, "s1", "r1");
    chat.read_with(cx, |chat, _| assert_eq!(chat.attachments, [path]));
}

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

#[gpui_kit::test]
fn sending_a_recalled_prompt_ends_history_browsing(cx: &mut TestAppContext) {
    for (submit, behavior) in [("enter", "steer"), ("alt-enter", "followUp")] {
        let (window, chat) = open_chat(cx);
        cx.update(super::picker::bind_keys);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.apply_rpc(
                json!({"type":"message_start","message":{"role":"user",
                "content":[{"type":"text","text":"repeat"}]}}),
                cx,
            );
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
            chat.apply_rpc(
                json!({"type":"message_start", "message":{
            "role":"user", "content":[{"type":"text", "text":prompt}]}}),
                cx,
            )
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
        assert!(chat.attachments.is_empty());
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
        assert_eq!(chat.attachments, [copied.clone(), copying.clone()]);
        assert!(matches!(chat.upload_state(&copied), Some(UploadState::Copied(path)) if path == "/fixture/a-copy.txt"));
        assert!(matches!(chat.upload_state(&copying), Some(UploadState::Copying(_))));
        assert!(chat.upload_state(&other).is_none());
    });

    switch_session_and_render(cx, window, &chat, "s2", "r2");
    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "B draft");
        assert_eq!(chat.attachments, std::slice::from_ref(&other));
        assert!(matches!(chat.upload_state(&other), Some(UploadState::Copied(path)) if path == "/fixture/b-copy.txt"));
        assert!(chat.upload_state(&copied).is_none());
        assert!(chat.upload_state(&copying).is_none());
    });
}

#[gpui_kit::test]
fn copies_finishing_on_either_side_of_a_draft_switch_stay_with_their_files(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    let before = Path::new("before.txt");
    let after = Path::new("after.txt");
    let owner = chat.update(cx, |chat, cx| {
        chat.links.clear();
        let owner = chat.selected.clone().unwrap();
        simulate_upload(chat, before, UploadState::Copying("/uploaded/first".into()));
        simulate_upload(chat, after, UploadState::Copying("/uploaded/second".into()));
        chat.leave_session(cx);
        chat.finish_upload(Some(&owner), before, "/uploaded/first".into(), Ok(()), cx);
        owner
    });
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        chat.finish_upload(Some(&owner), after, "/uploaded/second".into(), Ok(()), cx);
        assert!(chat.attachments.is_empty());
    });
    switch_session_and_render(cx, window, &chat, "s1", "r1");
    submit_text(cx, window, &chat, "Both files");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let prompt = frames
        .iter()
        .find(|f| f["command"]["type"] == "prompt")
        .unwrap();
    assert_eq!(
        prompt["command"]["message"],
        "Both files\n/uploaded/first\n/uploaded/second"
    );
}

#[gpui_kit::test]
fn a_removed_upload_cannot_release_a_prompt_waiting_for_its_replacement(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    let file = Path::new("report.txt");
    let owner = chat.update(cx, |chat, cx| {
        chat.links.clear();
        simulate_upload(chat, file, UploadState::Copying("/old/report.txt".into()));
        chat.remove_attachment(file, cx);
        simulate_upload(chat, file, UploadState::Copying("/new/report.txt".into()));
        chat.selected.clone()
    });
    submit_text(cx, window, &chat, "Use the replacement");
    chat.update(cx, |chat, cx| {
        chat.finish_upload(owner.as_ref(), file, "/old/report.txt".into(), Ok(()), cx);
        assert!(
            !chat
                .hosts
                .take_outbox(0)
                .iter()
                .any(|f| f["command"]["type"] == "prompt")
        );
        chat.finish_upload(owner.as_ref(), file, "/new/report.txt".into(), Ok(()), cx);
        let frames = chat.hosts.take_outbox(0);
        let prompts: Vec<_> = frames
            .iter()
            .filter(|f| f["command"]["type"] == "prompt")
            .collect();
        assert_eq!(prompts.len(), 1);
        assert_eq!(
            prompts[0]["command"]["message"],
            "Use the replacement\n/new/report.txt"
        );
    });
}

#[gpui_kit::test]
fn an_unqueueable_session_start_keeps_the_first_prompt_editable(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.selected = None;
        chat.hosts.disconnected(0, "hub unreachable".into());
        cx.notify();
    });
    draw(cx, window);
    submit_text(cx, window, &chat, "keep this draft");
    draw(cx, window);
    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "keep this draft");
        assert!(chat.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:true } if text.contains("hub unreachable"))));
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

/// A completion waiting for its search belongs to the session it was typed
/// in: switching sessions drops it, and the text stays in that session's draft.
#[gpui_kit::test]
fn a_session_switch_drops_a_waiting_file_completion(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fixture_file(dir.path(), "report.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.hosts.list[0].sessions[0].cwd = dir.path().display().to_string();
        let second = json!({"sessionId": "s2", "cwd": dir.path().display().to_string(),
            "status": "running", "owner": "server", "runtimeInstanceId": "r2"});
        chat.hosts.list[0]
            .sessions
            .push(SessionSummary::from_value(&second).unwrap());
    });
    draw(cx, window);
    submit_text(cx, window, &chat, "Review @rep");
    switch_session_and_render(cx, window, &chat, "s2", "r2");
    cx.run_until_parked();
    draw(cx, window);
    chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), ""));
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert!(
        sent.iter().all(|f| f["command"]["type"] != "prompt"),
        "{sent:?}"
    );
    switch_session_and_render(cx, window, &chat, "s1", "r1");
    cx.run_until_parked();
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Review @rep")
    });
}

/// The working directory changes before a repaint: the finished search for
/// the old directory neither shows nor completes.
#[gpui_kit::test]
fn a_search_for_a_previous_directory_does_not_complete(cx: &mut TestAppContext) {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    fixture_file(first.path(), "report.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.hosts.list[0].sessions[0].cwd = first.path().display().to_string();
    });
    draw(cx, window);
    submit_text(cx, window, &chat, "Review @rep");
    chat.update(cx, |chat, _| {
        chat.hosts.list[0].sessions[0].cwd = second.path().display().to_string();
    });
    cx.run_until_parked();
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Review @rep");
        assert!(chat.file_suggestions().is_empty());
    });
}
