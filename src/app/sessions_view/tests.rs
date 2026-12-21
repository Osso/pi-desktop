use crate::server::Status;
use crate::server::{Host, SessionSummary};
use serde_json::json;

mod grouping;

fn host(id: &str, sessions: &[serde_json::Value]) -> Host {
    let mut host = Host::new(id.to_owned(), false);
    host.status = Status::Online;
    host.sessions = sessions
        .iter()
        .map(|s| SessionSummary::from_value(s).unwrap())
        .collect();
    host
}

#[gpui_kit::test]
fn session_search_selects_a_name_prefix_before_other_hosts_and_directories(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        let mut aso = host(
            "aso",
            &[
                json!({"sessionId":"domain", "name":"Renew sakuin.org domain",
                     "cwd":"/home/osso/claude", "status":"ended"}),
            ],
        );
        aso.local = true;
        let agent_server = host(
            "agent-server",
            &[
                json!({"sessionId":"netns", "name":"netns pilot (Maintenance)",
                       "cwd":"/home/osso/file-manager/src", "status":"ended"}),
                json!({"sessionId":"maintenance", "name":"Maintenance",
                       "cwd":"/syncthing/Sync/Projects/system/maintenance", "status":"running",
                       "owner":"server", "turn":{"busy":true, "since":1}}),
            ],
        );
        chat.hosts.list = vec![aso, agent_server];
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l");
    let result_ids = |cx: &mut gpui_kit::TestAppContext| {
        chat.read_with(cx, |chat, cx| {
            chat.filtered_entries(cx)
                .into_iter()
                .map(|entry| entry.session_id)
                .collect::<Vec<_>>()
        })
    };
    let unfiltered = ["domain", "netns", "maintenance"];
    assert_eq!(result_ids(cx), unfiltered);

    cx.simulate_keystrokes(window, "m a i n");
    assert_eq!(result_ids(cx), ["maintenance", "domain", "netns"]);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.selected_entry(cx).unwrap().session_id, "maintenance");
    });

    cx.simulate_keystrokes(window, "backspace backspace backspace backspace");
    assert_eq!(result_ids(cx), unfiltered);
}

#[gpui_kit::test]
fn a_session_action_click_cannot_target_a_replacement_search_row(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    for (button, command) in [
        ("entry-rename", "rename_session"),
        ("entry-archive", "archive_session"),
        ("entry-delete", "delete_session"),
    ] {
        let (window, chat) = open_chat(cx);
        cx.update(crate::app::picker::bind_keys);
        chat.update(cx, |chat, _| chat.links.clear());
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-l");
        chat.update(cx, |chat, cx| {
            chat.hosts.list[0].sessions = host(
                "hub",
                &[
                    json!({"sessionId":"original", "name":"Original", "cwd":"/a"}),
                    json!({"sessionId":"replacement", "name":"Replacement", "cwd":"/b"}),
                ],
            )
            .sessions;
            cx.notify();
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let at = visual.debug_bounds(button).expect(button).center();
        click_before_repaint(cx, window, &chat, at, |chat, cx| {
            chat.hosts.list[0]
                .sessions
                .retain(|s| s.session_id != "original");
            cx.notify();
        });
        chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.selected_entry(cx).unwrap().session_id, "replacement");
            let view = chat.sessions_view().unwrap();
            assert!(
                view.rename.is_none() && view.armed.is_none(),
                "{button} acted on the replacement"
            );
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let at = visual.debug_bounds(button).expect(button).center();
        visual.simulate_click(at, Default::default());
        let mut frames = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
        if command != "archive_session" {
            assert!(frames.is_empty(), "{command}: {frames:?}");
            if command == "rename_session" {
                cx.simulate_keystrokes(window, "secondary-a");
                cx.simulate_input(window, "Revised name");
                cx.simulate_keystrokes(window, "enter");
            } else {
                draw(&mut visual, window);
                let confirm = visual.debug_bounds(button).expect(button).center();
                visual.simulate_click(confirm, Default::default());
            }
            frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        }
        assert_eq!(frames.len(), 1, "{command}: {frames:?}");
        let frame = &frames[0];
        assert_eq!(frame["type"], command);
        assert_eq!(frame["sessionId"], "replacement");
        if command == "rename_session" {
            assert_eq!(frame["name"], "Revised name");
        }
    }
}

#[gpui_kit::test]
fn an_enter_event_from_a_cancelled_editor_cannot_submit_a_later_rename(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    cx.update(super::bind_keys);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l ctrl-r o l d");
    let cancelled = chat.read_with(cx, |chat, _| {
        chat.sessions_view()
            .unwrap()
            .rename
            .as_ref()
            .unwrap()
            .input
            .clone()
    });
    cx.simulate_keystrokes(window, "escape ctrl-r n e w");
    cancelled.update(cx, |_, cx| {
        cx.emit(super::InputEvent::PressEnter {
            secondary: false,
            shift: false,
        })
    });
    cx.simulate_keystrokes(window, "enter");
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let names: Vec<_> = sent
        .iter()
        .filter(|f| f["type"] == "rename_session")
        .map(|f| f["name"].as_str())
        .collect();
    assert_eq!(names, [Some("new")]);
}

#[gpui_kit::test]
fn searching_away_from_a_rename_keeps_the_results_navigable(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::AppContext as _;
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    cx.update(super::bind_keys);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].sessions = host(
            "hub",
            &[
                json!({"sessionId":"original", "name":"Alpha", "cwd":"/work"}),
                json!({"sessionId":"first", "name":"Zebra one", "cwd":"/work"}),
                json!({"sessionId":"second", "name":"Zebra two", "cwd":"/work"}),
            ],
        )
        .sessions;
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l ctrl-r x");
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            assert!(chat.sessions_view().unwrap().rename.is_some());
            chat.focus_sessions_filter(window, cx);
        });
    })
    .unwrap();
    cx.simulate_keystrokes(window, "z");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.selected_entry(cx).unwrap().session_id, "first")
    });
    cx.simulate_keystrokes(window, "down");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.selected_entry(cx).unwrap().session_id, "second")
    });
    cx.simulate_keystrokes(window, "escape");
    chat.read_with(cx, |chat, _| assert!(chat.sessions_view().is_none()));
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert!(!sent.iter().any(|frame| frame["type"] == "rename_session"));
}

#[gpui_kit::test]
fn clicking_the_rename_field_keeps_keyboard_input_in_the_editor(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{click, draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    cx.update(super::bind_keys);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l ctrl-r");
    click(cx, window, "session-rename-field");
    cx.simulate_keystrokes(window, "x enter");
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        sent.iter()
            .any(|f| f["type"] == "rename_session" && f["sessionId"] == "s1" && f["name"] == "x"),
        "{sent:?}"
    );
}

#[gpui_kit::test]
fn unloaded_session_rename_shows_rejection_then_updates_the_list_on_retry(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{apply_frame, draw, open_chat};
    use gpui_kit::component::WindowExt as _;

    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    cx.update(super::bind_keys);
    let saved = json!({
        "sessionId": "disposable-saved",
        "name": "Disposable saved session",
        "cwd": "/work",
        "status": "ended",
        "owner": "server",
        "unloaded": true,
    });
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0]
            .sessions
            .push(SessionSummary::from_value(&saved).unwrap());
    });
    draw(cx, window);
    cx.simulate_keystrokes(
        window,
        "ctrl-l d i s p ctrl-r secondary-a r e n a m e d enter",
    );
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(sent.len(), 1, "{sent:?}");
    let request = &sent[0];
    assert_eq!(request["type"], "rename_session");
    assert_eq!(request["hostId"], "agent-server");
    assert_eq!(request["sessionId"], "disposable-saved");
    assert_eq!(request["name"], "renamed");
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.update(|window, cx| assert!(window.notifications(cx).is_empty()));

    apply_frame(
        &chat,
        cx,
        json!({
            "type": "response",
            "id": request["id"],
            "command": "rename_session",
            "hostId": request["hostId"],
            "success": false,
            "error": {"code": "server_error", "message": "Cannot update session name without metadata"},
        }),
    );
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        let entry = chat
            .selected_entry(cx)
            .expect("the saved session is still listed");
        assert_eq!(entry.session_id, "disposable-saved");
        assert_eq!(entry.label, "Disposable saved session");
    });
    visual.update(|window, cx| {
        assert_eq!(
            window.notifications(cx).len(),
            1,
            "rename rejection must be visible in Ctrl+L"
        );
    });

    cx.simulate_keystrokes(window, "f2 secondary-a d i s p 2 enter");
    let retry = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0]["type"], "rename_session");
    assert_eq!(retry[0]["sessionId"], "disposable-saved");
    assert_eq!(retry[0]["name"], "disp2");
    apply_frame(
        &chat,
        cx,
        json!({
            "type":"response", "id":retry[0]["id"], "command":"rename_session",
            "hostId":retry[0]["hostId"], "success":true,
            "data":{"sessionId":"disposable-saved", "name":"disp2"}
        }),
    );
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.selected_entry(cx).unwrap().label, "disp2");
        assert_eq!(chat.session.selected.as_ref().unwrap().session_id, "s1");
        assert!(
            chat.hosts.list[0]
                .session("disposable-saved")
                .unwrap()
                .is_unloaded()
        );
    });
}

#[gpui_kit::test]
fn select_all_in_the_filter_replaces_text_instead_of_archiving(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    cx.update(super::bind_keys);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].sessions = host(
            "hub",
            &[
                json!({"sessionId":"mconc", "name":"mconc", "cwd":"/work", "status":"ended"}),
                json!({"sessionId":"x", "name":"x", "cwd":"/work", "status":"ended"}),
            ],
        )
        .sessions;
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l m c o n c");
    draw(cx, window);
    cx.simulate_keystrokes(window, "secondary-a x");
    chat.read_with(cx, |chat, cx| {
        let view = chat.sessions_view().unwrap();
        assert_eq!(view.filter.read(cx).value(), "x");
        assert!(view.armed.is_none());
        let entries = chat.filtered_entries(cx);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].session_id, "x");
    });
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert!(sent.is_empty(), "Select All sent {sent:?}");
}

#[gpui_kit::test]
fn repeating_rename_keeps_the_name_being_edited(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    cx.update(super::bind_keys);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l ctrl-r");
    draw(cx, window);
    cx.simulate_keystrokes(window, "a b ctrl-r c enter");
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let names: Vec<_> = sent
        .iter()
        .filter(|f| f["type"] == "rename_session")
        .map(|f| (&f["sessionId"], &f["name"]))
        .collect();
    assert_eq!(names, [(&json!("s1"), &json!("abc"))]);
}

#[gpui_kit::test]
fn pending_session_actions_keep_their_target_when_a_new_first_row_arrives(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    for (start, finish, command) in [
        ("ctrl-r", "x enter", "rename_session"),
        ("ctrl-d", "ctrl-d", "delete_session"),
    ] {
        let (window, chat) = open_chat(cx);
        cx.update(crate::app::picker::bind_keys);
        cx.update(super::bind_keys);
        chat.update(cx, |chat, _| {
            chat.links.clear();
            chat.hosts.list[0].sessions = host(
                "hub",
                &[json!({"sessionId":"original", "cwd":"/b", "status":"ended"})],
            )
            .sessions;
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-l");
        cx.simulate_keystrokes(window, start);
        chat.update(cx, |chat, cx| {
            assert!(
                chat.hosts.take_outbox(0).is_empty(),
                "{command} sent a frame before the refresh"
            );
            chat.hosts.list[0].sessions.push(
                SessionSummary::from_value(
                    &json!({"sessionId":"new", "cwd":"/a", "status":"ended"}),
                )
                .unwrap(),
            );
            cx.notify();
        });
        draw(cx, window);
        chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.filtered_entries(cx)[0].session_id, "new");
            assert_eq!(
                chat.selected_entry(cx).unwrap().session_id,
                "original",
                "{start}"
            );
        });
        cx.simulate_keystrokes(window, finish);
        let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(sent.len(), 1, "{command}: {sent:?}");
        assert_eq!(sent[0]["type"], command);
        assert_eq!(sent[0]["sessionId"], "original");
    }
}

#[gpui_kit::test]
fn one_archive_click_shows_a_rejection_or_removes_the_ended_row(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{apply_frame, draw, open_chat};
    use gpui_kit::component::WindowExt as _;
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].sessions = host(
            "hub",
            &[json!({
                "sessionId":"pilot", "name":"netns pilot", "cwd":"/work", "status":"ended",
                "owner":"external", "projectId":"file-manager"
            })],
        )
        .sessions;
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l");
    for success in [false, true] {
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let at = visual.debug_bounds("entry-archive").unwrap().center();
        visual.simulate_click(at, Default::default());
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["type"], "archive_session");
        assert_eq!(frames[0]["sessionId"], "pilot");
        let mut reply = json!({"type":"response", "id":frames[0]["id"], "command":"archive_session", "success":success});
        if success {
            reply["data"] = json!({"sessionId":"pilot"});
        } else {
            reply["error"] = json!({"code":"archive_failed", "message":"No matching metadata"});
        }
        apply_frame(&chat, cx, reply);
        draw(cx, window);
        chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.selected_entry(cx).is_none(), success)
        });
        if !success {
            visual.update(|window, cx| assert_eq!(window.notifications(cx).len(), 1));
        }
    }
}

#[gpui_kit::test]
fn delete_requires_two_presses_while_archive_is_immediate(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    for (key, command) in [
        ("ctrl-d", "delete_session"),
        ("ctrl-shift-a", "archive_session"),
    ] {
        let (window, chat) = open_chat(cx);
        cx.update(crate::app::picker::bind_keys);
        cx.update(super::bind_keys);
        chat.update(cx, |chat, _| {
            chat.links.clear();
            chat.hosts.list[0].sessions = host(
                "hub",
                &[json!({"sessionId":"job", "cwd":"/work", "status":"running", "owner":"server", "runtimeInstanceId":"r2"})],
            )
            .sessions;
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-l");
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        // A running session is refused without arming a later removal.
        cx.simulate_keystrokes(window, key);
        chat.update(cx, |chat, cx| {
            assert!(
                chat.hosts.take_outbox(0).is_empty(),
                "{command} on running session"
            );
            assert!(chat.hosts.list[0].session("job").is_some());
            assert!(
                chat.sessions_view().unwrap().armed.is_none(),
                "{command} armed on running session"
            );
            chat.hosts.list[0].sessions = host(
                "hub",
                &[json!({"sessionId":"job", "cwd":"/work", "status":"ended"})],
            )
            .sessions;
            cx.notify();
        });
        draw(cx, window);
        if command == "delete_session" {
            cx.simulate_keystrokes(window, key);
            let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
            assert!(sent.is_empty(), "unconfirmed delete sent {sent:?}");
        }
        cx.simulate_keystrokes(window, key);
        let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(sent.len(), 1, "{command}: {sent:?}");
        assert_eq!(sent[0]["type"], command);
        assert_eq!(sent[0]["sessionId"], "job");
    }
}

#[gpui_kit::test]
fn restore_button_restores_its_row_without_opening_the_session(cx: &mut gpui_kit::TestAppContext) {
    check_archived_restore(cx, RestoreAction::Button);
}

#[gpui_kit::test]
fn enter_resumes_the_selected_archived_session_only_after_restore(
    cx: &mut gpui_kit::TestAppContext,
) {
    check_archived_restore(cx, RestoreAction::Enter);
}

#[gpui_kit::test]
fn an_inventory_update_before_the_restore_reply_does_not_resume_early(
    cx: &mut gpui_kit::TestAppContext,
) {
    check_archived_restore(cx, RestoreAction::EnterWithEarlyUpdate);
}

#[gpui_kit::test]
fn a_late_restore_does_not_open_over_a_new_selection(cx: &mut gpui_kit::TestAppContext) {
    check_archived_restore(cx, RestoreAction::EnterThenSwitch);
}

#[derive(Clone, Copy, PartialEq)]
enum RestoreAction {
    EnterThenSwitch,
    Button,
    Enter,
    EnterWithEarlyUpdate,
}

fn check_archived_restore(cx: &mut gpui_kit::TestAppContext, action: RestoreAction) {
    let open = action != RestoreAction::Button;
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    cx.update(super::bind_keys);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l ctrl-h");
    let second = json!({"sessionId":"second", "name":"Second", "cwd":"/b", "status":"ended"});
    chat.update(cx, |chat, cx| {
        let first = json!({"sessionId":"first", "name":"First", "cwd":"/a", "status":"ended"});
        chat.hosts.list[0].archived = host("hub", &[first, second.clone()]).sessions;
        chat.hosts.take_outbox(0);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    chat.read_with(&visual, |chat, cx| {
        assert_eq!(chat.selected_entry(cx).unwrap().session_id, "first")
    });
    select_archived_restore(cx, window, &mut visual, open);
    chat.update(&mut visual, |chat, cx| {
        reply_to_archived_restore(chat, cx, action, second);
        if action == RestoreAction::EnterThenSwitch {
            assert!(chat.is_open(0, "new"));
            assert!(chat.hosts.take_outbox(0).is_empty());
            assert!(
                chat.hosts.list[0]
                    .archived
                    .iter()
                    .all(|s| s.session_id != "second")
            );
        } else {
            assert_archived_restore_result(chat, open);
        }
    });
}

fn select_archived_restore(
    cx: &mut gpui_kit::TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    visual: &mut gpui_kit::VisualTestContext,
    open: bool,
) {
    if open {
        cx.simulate_keystrokes(window, "down enter");
    } else {
        let button = visual
            .debug_bounds("restore-session-0-second")
            .expect("second session's Restore button");
        visual.simulate_click(button.center(), Default::default());
    }
}

fn reply_to_archived_restore(
    chat: &mut super::ChatView,
    cx: &mut gpui_kit::Context<super::ChatView>,
    action: RestoreAction,
    second: serde_json::Value,
) {
    let frames = chat.hosts.take_outbox(0);
    assert_eq!(frames.len(), 1);
    let frame = &frames[0];
    assert_eq!(frame["type"], "unarchive_session");
    assert_eq!(frame["sessionId"], "second");
    if action == RestoreAction::EnterThenSwitch {
        let new = json!({"sessionId":"new", "cwd":"/c", "status":"running", "owner":"server", "runtimeInstanceId":"r3"});
        chat.hosts.list[0]
            .sessions
            .push(SessionSummary::from_value(&new).unwrap());
        chat.open_session(0, "new", cx);
        chat.hosts.take_outbox(0);
    }
    let data = if action == RestoreAction::EnterWithEarlyUpdate {
        let update = json!({"type":"session_updated", "hostId":frame["hostId"], "revision":30, "session":second});
        for event in chat.hosts.receive(0, update) {
            chat.on_hub_event(0, event, cx);
        }
        assert!(chat.hosts.list[0].session("second").is_some());
        assert!(
            chat.hosts.take_outbox(0).is_empty(),
            "inventory alone must not resume"
        );
        json!({})
    } else {
        json!({"session":second})
    };
    let reply = json!({"type":"response", "command":"unarchive_session", "id":frame["id"], "success":true, "data":data});
    for event in chat.hosts.receive(0, reply) {
        chat.on_hub_event(0, event, cx);
    }
    assert!(chat.hosts.list[0].session("second").is_some());
}

fn assert_archived_restore_result(chat: &mut super::ChatView, open: bool) {
    let sent = chat.hosts.take_outbox(0);
    if open {
        assert!(chat.sessions_view().is_none());
        let starts: Vec<_> = sent
            .iter()
            .filter(|frame| frame["type"] == "start_session")
            .collect();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0]["resumeSessionId"], "second");
        assert_eq!(starts[0]["cwd"], "/b");
    } else {
        assert!(chat.archived_shown());
        assert_eq!(chat.session.selected.as_ref().unwrap().session_id, "s1");
        assert!(sent.is_empty());
    }
}

#[gpui_kit::test]
fn unloaded_session_shows_its_status_and_remains_selectable_in_sessions_view(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{click, draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    let sessions = [
        json!({"sessionId":"ended", "cwd":"/p", "status":"ended"}),
        json!({"sessionId":"saved", "cwd":"/p", "status":"ended", "unloaded":true}),
    ];
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0].sessions = host("hub", &sessions).sessions;
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l");
    chat.read_with(cx, |chat, cx| {
        let selected = chat.selected_entry(cx).unwrap();
        assert_eq!(selected.session_id, "ended");
        assert!(selected.detail.ends_with("  ·  ended"));
    });
    click(cx, window, "session-entry-saved");
    chat.read_with(cx, |chat, cx| {
        let selected = chat.selected_entry(cx).unwrap();
        assert_eq!(selected.session_id, "saved");
        assert!(selected.detail.ends_with("  ·  Unloaded"));
    });
}

#[gpui_kit::test]
fn clicking_a_running_search_result_opens_that_row_not_the_highlight(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        let values = [json!({"sessionId":"ended","name":"First result","cwd":"/a"}), json!({"sessionId":"live","name":"Second result","cwd":"/z","status":"running","owner":"server","attachment":"rpc","runtimeInstanceId":"r2"})];
        chat.hosts.list[0].sessions.extend(host("hub", &values).sessions);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l r e s u l t");
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    chat.read_with(&visual, |chat, cx| {
        assert_eq!(chat.selected_entry(cx).unwrap().session_id, "ended")
    });
    let row = visual
        .debug_bounds("session-entry-live")
        .expect("running result");
    visual.simulate_click(row.center(), Default::default());
    chat.update(&mut visual, |chat, _| {
        assert!(chat.sessions_view().is_none());
        let frames = chat.hosts.take_outbox(0);
        let targets: Vec<_> = frames
            .iter()
            .filter(|f| f["type"] == "attach_session")
            .map(|f| f["sessionId"].as_str())
            .collect();
        assert_eq!(targets, [Some("live")]);
    });
}

#[gpui_kit::test]
fn archived_row_click_cannot_open_a_now_active_session(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    cx.update(super::bind_keys);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l ctrl-h");
    chat.update(cx, |chat, cx| {
        let old = json!({"sessionId":"other", "cwd":"/p", "status":"ended"});
        chat.hosts.list[0].archived = host("hub", &[old]).sessions;
        chat.hosts.take_outbox(0);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let point = visual.debug_bounds("session-entry-other").unwrap().center();
    click_before_repaint(cx, window, &chat, point, |chat, cx| {
        let live = json!({"sessionId":"other", "cwd":"/p", "status":"running", "owner":"server", "attachment":"rpc", "runtimeInstanceId":"r2"});
        chat.hosts.list[0]
            .sessions
            .extend(host("hub", &[live]).sessions);
        let view = chat.sessions_view_mut().unwrap();
        view.archived = false;
        view.reset_results();
        cx.notify();
    });
    chat.update(cx, |chat, _| {
        let sent = chat.hosts.take_outbox(0);
        assert!(sent.is_empty(), "{sent:?}");
        assert!(!chat.sessions_view().unwrap().archived);
    });
}

#[gpui_kit::test]
fn dismissed_search_rows_cannot_open_or_restore_a_session(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::View;
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    for archived in [false, true] {
        let (window, chat) = open_chat(cx);
        cx.update(crate::app::picker::bind_keys);
        cx.update(super::bind_keys);
        chat.update(cx, |chat, _| chat.links.clear());
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-l");
        if archived {
            cx.simulate_keystrokes(window, "ctrl-h");
        }
        chat.update(cx, |chat, cx| {
            let machine = &mut chat.hosts.list[0];
            if archived {
                machine.archived = host("hub", &[json!({"sessionId":"old", "cwd":"/p", "status":"ended"})]).sessions;
            } else {
                machine.sessions.extend(host("hub", &[json!({"sessionId":"live", "cwd":"/p", "status":"running", "owner":"server", "attachment":"rpc", "runtimeInstanceId":"r2"})]).sessions);
            }
            chat.hosts.take_outbox(0);
            cx.notify();
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let selector = if archived {
            "restore-session-0-old"
        } else {
            "session-entry-live"
        };
        let point = visual.debug_bounds(selector).unwrap().center();
        click_before_repaint(cx, window, &chat, point, |chat, cx| {
            chat.view = View::Settings;
            cx.notify();
        });
        chat.update(cx, |chat, _| {
            let sent = chat.hosts.take_outbox(0);
            assert!(sent.is_empty(), "{selector}: {sent:?}");
            assert!(matches!(chat.view, View::Settings));
        });
    }
}

#[gpui_kit::test]
fn dismissed_group_headers_do_not_hide_rows_on_the_next_search(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::View;
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l");
    for header in [
        "machine-header-agent-server",
        "project-header-agent-server-/p",
    ] {
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let at = visual.debug_bounds(header).unwrap().center();
        click_before_repaint(cx, window, &chat, at, |chat, cx| {
            chat.view = View::Transcript;
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-l");
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        assert!(
            visual.debug_bounds("session-entry-s1").is_some(),
            "{header} folded after dismissal"
        );
    }
}

#[gpui_kit::test]
fn session_list_page_keys_scroll_and_select_with_search_focused(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    cx.update(super::bind_keys);
    chat.update(cx, |chat, _| {
        let mut sessions = (0..150).map(|n| json!({"sessionId":format!("id-{n:03}"),"name":format!("Match {n:03}"),"cwd":"/project"})).collect::<Vec<_>>();
        // These sort before the visible project and still occupy scroll indices.
        sessions.extend((0..70).map(|n| json!({"sessionId":format!("hidden-{n}"),"name":"Match", "cwd":"/folded"})));
        let machine = chat.hosts.list[0].label.clone();
        chat.toggled_groups.insert((machine, Some("/folded".into())));
        chat.hosts.list[0].sessions = host("hub", &sessions).sessions;
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l m");
    draw(cx, window);
    let position = |cx: &mut gpui_kit::TestAppContext| {
        chat.read_with(cx, |chat, cx| {
            let view = chat.sessions_view().unwrap();
            assert_eq!(view.filter.read(cx).value(), "m");
            let entries = chat.filtered_entries(cx);
            (
                view.selected.index(&entries),
                view.scroll.offset().y,
                view.scroll.bounds().size.height,
            )
        })
    };
    let (first, top, height) = position(cx);
    assert_eq!(first, 0);
    assert!(height > gpui_kit::px(0.));
    cx.simulate_keystrokes(window, "pagedown");
    draw(cx, window);
    let (next, scrolled, _) = position(cx);
    assert!(next > 1 && next < 149, "expected a page, got row {next}");
    chat.read_with(cx, |chat, cx| {
        let view = chat.sessions_view().unwrap();
        let selected = chat.selected_entry(cx).unwrap();
        assert_eq!(selected.cwd, "/project");
        let item = chat
            .matching_entries(cx)
            .iter()
            .position(|entry| entry.key() == selected.key())
            .unwrap();
        assert!(
            (view.scroll.top_item()..=view.scroll.bottom_item()).contains(&item),
            "the selected session must be visible after paging past a folded project"
        );
    });
    assert!(
        top - scrolled >= height * 0.8,
        "expected a viewport of scroll"
    );
    cx.simulate_keystrokes(window, "pageup");
    draw(cx, window);
    assert_eq!(position(cx), (first, top, height));
}

#[gpui_kit::test]
fn changing_session_results_after_paging_returns_to_the_top(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    cx.update(super::bind_keys);
    chat.update(cx, |chat, _| {
        let machine = &mut chat.hosts.list[0];
        machine.sessions = (0..200).map(|n| SessionSummary::from_value(&json!({
            "sessionId": format!("s-{n}"), "name": if n % 2 == 0 {"Alpha"} else {"Beta"}, "cwd":"/work"
        })).unwrap()).collect();
        machine.archived = machine.sessions.clone();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-l");
    let offset = |cx: &mut gpui_kit::TestAppContext| {
        chat.read_with(cx, |chat, _| {
            chat.sessions_view().unwrap().scroll.offset().y
        })
    };
    for key in ["b", "ctrl-h"] {
        cx.simulate_keystrokes(window, "pagedown pagedown");
        draw(cx, window);
        assert!(offset(cx) < gpui_kit::px(0.));
        cx.simulate_keystrokes(window, key);
        draw(cx, window);
        chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.filtered_entries(cx).len(), 100);
            assert_eq!(chat.selected_entry(cx).unwrap().session_id, "s-1");
            assert_eq!(chat.archived_shown(), key == "ctrl-h");
        });
        assert_eq!(
            offset(cx),
            gpui_kit::px(0.),
            "old scroll position after {key}"
        );
    }
}
