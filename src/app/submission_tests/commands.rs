//! Command suggestions, completion, and execution.

use super::*;

#[gpui_kit::test]
fn typing_a_command_prefix_then_down_and_tab_completes_the_highlighted_command(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.composer.commands.load(&[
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
fn enter_completes_the_highlighted_extension_instead_of_running_the_exact_builtin(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.composer.commands.load(&[json!({"name":"model-info"})]);
    });
    draw(cx, window);
    cx.simulate_input(window, "/model");
    cx.simulate_keystrokes(window, "down enter");
    chat.update(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "/model-info ");
        assert!(chat.picker.is_none());
        assert!(chat.hosts.take_outbox(0).is_empty());
    });
    cx.simulate_keystrokes(window, "enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0]["command"]["type"], "prompt");
    assert_eq!(frames[0]["command"]["message"], "/model-info");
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
            chat.composer.commands.complete("/session-i", 0).as_deref(),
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
        assert!(chat.session.main.rows().iter().any(|row| matches!(row,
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
fn opening_the_inbox_during_a_suggestion_click_preserves_the_command_prefix(
    cx: &mut TestAppContext,
) {
    use crate::app::tests::click_before_repaint;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.composer
            .commands
            .load(&[json!({"name":"report-weekly"})])
    });
    draw(cx, window);
    cx.simulate_input(window, "/rep");
    draw(cx, window);
    let at = VisualTestContext::from_window(window, cx)
        .debug_bounds("command-suggestion-report-weekly")
        .unwrap()
        .center();
    click_before_repaint(cx, window, &chat, at, |chat, cx| {
        chat.view = super::View::Inbox { open: None };
        cx.notify();
    });
    chat.read_with(cx, |chat, cx| {
        assert!(chat.inbox_shown());
        assert_eq!(chat.input.read(cx).value(), "/rep");
    });
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let at = visual
        .debug_bounds("command-suggestion-report-weekly")
        .unwrap()
        .center();
    visual.simulate_click(at, Default::default());
    chat.read_with(&visual, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "/report-weekly ")
    });
}

fn build_replacement_commands_reply() -> Value {
    json!({"type":"response", "command":"get_commands", "success":true, "data":{"commands":[{"name":"report-daily"},{"name":"report-weekly"}]}})
}

#[gpui_kit::test]
fn refreshing_commands_during_a_click_cannot_insert_the_replacement(cx: &mut TestAppContext) {
    for repaint in [false, true] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| {
            chat.composer.commands.load(&[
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
            chat.apply_rpc(build_replacement_commands_reply(), cx);
            if repaint {
                cx.notify();
            }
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
