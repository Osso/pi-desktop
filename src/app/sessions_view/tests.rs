use super::{Group, Selection, is_folded, project_name, session_entries};
use crate::server::Status;
use crate::server::{Host, SessionSummary};
use serde_json::json;
use std::collections::HashSet;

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
        assert!(
            chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0))
                .is_empty()
        );
        if command == "rename_session" {
            cx.simulate_keystrokes(window, "ctrl-a");
            cx.simulate_input(window, "Revised name");
            cx.simulate_keystrokes(window, "enter");
        } else {
            draw(&mut visual, window);
            let confirm = visual.debug_bounds(button).expect(button).center();
            visual.simulate_click(confirm, Default::default());
        }
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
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
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert!(!sent.iter().any(|frame| frame["type"] == "rename_session"));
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
fn removal_requires_two_matching_shortcuts_while_the_session_is_ended(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    for (key, other_key, command) in [
        ("ctrl-d", "ctrl-a", "delete_session"),
        ("ctrl-a", "ctrl-d", "archive_session"),
    ] {
        let (window, chat) = open_chat(cx);
        cx.update(crate::app::picker::bind_keys);
        cx.update(super::bind_keys);
        chat.update(cx, |chat, _| {
            chat.links.clear();
            chat.hosts.list[0].sessions = host("hub", &[json!({"sessionId":"job", "cwd":"/work", "status":"running", "owner":"server", "runtimeInstanceId":"r2"})]).sessions;
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-l");
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        cx.simulate_keystrokes(window, key);
        chat.update(cx, |chat, cx| {
            assert!(chat.hosts.take_outbox(0).is_empty());
            chat.hosts.list[0].sessions = host(
                "hub",
                &[json!({"sessionId":"job", "cwd":"/work", "status":"ended"})],
            )
            .sessions;
            cx.notify();
        });
        draw(cx, window);
        // Switching to the other operation replaces the pending confirmation.
        for shortcut in [key, other_key, key] {
            cx.simulate_keystrokes(window, shortcut);
            let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
            assert!(sent.is_empty(), "unconfirmed {shortcut} sent {sent:?}");
        }
        cx.simulate_keystrokes(window, key);
        let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(sent.len(), 1);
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

#[derive(Clone, Copy, PartialEq)]
enum RestoreAction {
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
    if open {
        cx.simulate_keystrokes(window, "down enter");
    } else {
        let button = visual
            .debug_bounds("restore-session-0-second")
            .expect("second session's Restore button");
        visual.simulate_click(button.center(), Default::default());
    }
    chat.update(&mut visual, |chat, cx| {
        let frames = chat.hosts.take_outbox(0);
        assert_eq!(frames.len(), 1);
        let frame = &frames[0];
        assert_eq!(frame["type"], "unarchive_session");
        assert_eq!(frame["sessionId"], "second");
        let data = if action == RestoreAction::EnterWithEarlyUpdate {
            let update = json!({"type":"session_updated", "hostId":frame["hostId"], "revision":30, "session":second});
            for event in chat.hosts.receive(0, update) { chat.on_hub_event(0, event, cx); }
            assert!(chat.hosts.list[0].session("second").is_some());
            assert!(chat.hosts.take_outbox(0).is_empty(), "inventory alone must not resume");
            json!({})
        } else {
            json!({"session":second})
        };
        let reply = json!({"type":"response", "command":"unarchive_session", "id":frame["id"], "success":true, "data":data});
        for event in chat.hosts.receive(0, reply) { chat.on_hub_event(0, event, cx); }
        assert!(chat.hosts.list[0].session("second").is_some());
        let sent = chat.hosts.take_outbox(0);
        if open {
            assert!(chat.sessions_view().is_none());
            let starts: Vec<_> = sent.iter().filter(|frame| frame["type"] == "start_session").collect();
            assert_eq!(starts.len(), 1);
            assert_eq!(starts[0]["resumeSessionId"], "second");
            assert_eq!(starts[0]["cwd"], "/b");
        } else {
            assert!(chat.archived_shown());
            assert_eq!(chat.selected.as_ref().unwrap().session_id, "s1");
            assert!(sent.is_empty());
        }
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

#[test]
fn sessions_list_turn_detail_uses_worker_state_and_keeps_legacy_rows() {
    let running = json!({"sessionId": "idle", "status": "running", "owner": "server",
        "lastActiveAt": "1970-01-01T00:10:00Z",
        "turn": {"busy": false, "since": "1970-01-01T00:05:00Z"}});
    let legacy = json!({"sessionId": "legacy", "status": "running", "owner": "server",
        "lastActiveAt": "1970-01-01T00:10:00Z"});
    let terminal = json!({"sessionId": "terminal", "status": "running", "owner": "external",
        "lastActiveAt": "1970-01-01T00:10:00Z"});
    let hosts = [host("aso", &[running, legacy, terminal])];
    let open = super::Selected {
        host: 0,
        session_id: "idle".into(),
    };
    let entries = session_entries(&hosts, "", 600, false, None);
    assert_eq!(entries[0].detail, "idle 5m");
    assert_eq!(entries[1].detail, "now  ·  running");
    assert_eq!(entries[2].detail, "now  ·  running in a terminal");

    let entries = session_entries(&hosts, "", 600, false, Some((&open, true)));
    assert_eq!(entries[0].detail, "working");
    assert_eq!(entries[1].detail, "now  ·  running");
}

#[test]
fn groups_by_machine_then_project_newest_started_first_and_filters_by_every_word() {
    let hosts = [
        host(
            "aso",
            &[
                json!({"sessionId": "a1", "name": "Footer fix", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-11-01T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-01T00:00:00Z"}),
                json!({"sessionId": "a2", "firstMessage": "deploy the hub", "cwd": "/p/pi", "status": "running", "owner": "server", "runtimeInstanceId": "r", "sessionPath": "/s/2026-11-02T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-02T00:00:00Z"}),
                json!({"sessionId": "a3", "name": "Theme", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-11-05T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-05T00:00:00Z"}),
            ],
        ),
        host(
            "laptop",
            &[
                json!({"sessionId": "l1", "name": "Sidebar", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-11-03T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-03T00:00:00Z"}),
                json!({"sessionId": "l2", "name": "Notes", "cwd": "/p/notes", "status": "ended", "sessionPath": "/s/2026-11-04T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-04T00:00:00Z"}),
            ],
        ),
        host(
            "agent-server",
            &[
                json!({"sessionId": "s1", "name": "Relay", "cwd": "/home/osso/Repos/pi", "status": "ended", "sessionPath": "/s/2026-11-06T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-06T00:00:00Z"}),
            ],
        ),
    ];
    let now = 1_795_000_000;
    let all = session_entries(&hosts, "", now, false, None);
    let order: Vec<_> = all
        .iter()
        .map(|e| (e.machine.as_str(), e.cwd.as_str(), e.session_id.as_str()))
        .collect();
    // Machines keep their order. In aso, /p/desk (started 11-05) comes
    // before /p/pi (11-02).
    assert_eq!(
        order,
        [
            ("aso", "/p/desk", "a3"),
            ("aso", "/p/desk", "a1"),
            ("aso", "/p/pi", "a2"),
            ("laptop", "/p/notes", "l2"),
            ("laptop", "/p/desk", "l1"),
            ("agent-server", "/home/osso/Repos/pi", "s1"),
        ]
    );
    assert_eq!(all[2].host, 0);
    assert_eq!(all[2].label, "deploy the hub");
    assert!(all[2].running);
    assert!(all[2].detail.ends_with("running"));
    let desk: Vec<_> = session_entries(&hosts, "DESK laptop", now, false, None)
        .into_iter()
        .map(|e| e.session_id)
        .collect();
    assert_eq!(desk, ["l1"]);
    assert_eq!(project_name("/home/osso/Repos/pi"), "pi");
    assert_eq!(project_name("/"), "/");
}

#[test]
fn the_archived_list_has_only_archived_sessions_grouped_and_filtered_the_same_way() {
    let summary = |s: serde_json::Value| SessionSummary::from_value(&s).unwrap();
    let mut aso = host(
        "aso",
        &[
            json!({"sessionId": "a1", "name": "Footer fix", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-11-01T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-01T00:00:00Z"}),
        ],
    );
    aso.archived = vec![
        summary(
            json!({"sessionId": "x1", "name": "Old theme", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-10-01T00-00-00Z_X.jsonl", "lastActiveAt": "2026-10-01T00:00:00Z"}),
        ),
        summary(
            json!({"sessionId": "x2", "firstMessage": "relay notes", "cwd": "/p/pi", "status": "ended", "sessionPath": "/s/2026-10-03T00-00-00Z_X.jsonl", "lastActiveAt": "2026-10-03T00:00:00Z"}),
        ),
    ];
    let mut laptop = host("laptop", &[]);
    laptop.archived = vec![summary(
        json!({"sessionId": "y1", "name": "Old sidebar", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-10-05T00-00-00Z_X.jsonl", "lastActiveAt": "2026-10-05T00:00:00Z"}),
    )];
    let hosts = [aso, laptop];
    let now = 1_795_000_000;
    let archived = session_entries(&hosts, "", now, true, None);
    let order: Vec<_> = archived
        .iter()
        .map(|e| (e.machine.as_str(), e.cwd.as_str(), e.session_id.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            ("aso", "/p/pi", "x2"),
            ("aso", "/p/desk", "x1"),
            ("laptop", "/p/desk", "y1"),
        ]
    );
    assert!(
        archived
            .iter()
            .all(|e| e.detail.ends_with("archived") && !e.running)
    );
    assert_eq!(archived[0].label, "relay notes");
    let old: Vec<_> = session_entries(&hosts, "old desk", now, true, None)
        .into_iter()
        .map(|e| e.session_id)
        .collect();
    assert_eq!(old, ["x1", "y1"]);
    // Back to the active list: no archived session in it.
    let active: Vec<_> = session_entries(&hosts, "", now, false, None)
        .into_iter()
        .map(|e| e.session_id)
        .collect();
    assert_eq!(active, ["a1"]);
}

#[test]
fn filtered_project_order_uses_matching_sessions_and_preserves_ties() {
    let session = |id: &str, year: u16, name: &str, cwd: &str| {
        json!({
            "sessionId": id, "sessionPath": format!("/s/{year}-01-01T00-00-00Z_{id}.jsonl"), "name": name, "cwd": cwd
        })
    };
    let machines = [host(
        "laptop",
        &[
            session("a-new", 2026, "Other", "/a"),
            session("z-first", 2025, "Review", "/z"),
            session("a-old", 2024, "Review", "/a"),
            session("z-second", 2025, "Review", "/z"),
        ],
    )];
    let ids = |query| {
        session_entries(&machines, query, 0, false, None)
            .into_iter()
            .map(|row| row.session_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids("  "), ["a-new", "a-old", "z-first", "z-second"]);
    assert_eq!(ids("REVIEW lap"), ["z-first", "z-second", "a-old"]);
}

#[test]
fn this_computer_comes_first_then_the_hub_order() {
    let session = |id: &str| {
        json!({"sessionId": id, "name": id, "cwd": "/p", "status": "ended",
               "sessionPath": format!("/s/2026-11-01T00-00-00Z_{id}.jsonl"),
               "lastActiveAt": "2026-11-01T00:00:00Z"})
    };
    let mut hosts = [
        host("agent-server", &[session("s1")]),
        host("laptop", &[session("l1")]),
        host("aso", &[session("a1")]),
    ];
    hosts[2].local = true;
    let machines: Vec<_> = session_entries(&hosts, "", 1_795_000_000, false, None)
        .into_iter()
        .map(|e| e.machine)
        .collect();
    assert_eq!(machines, ["aso", "agent-server", "laptop"]);
}

#[test]
fn activity_does_not_reorder_the_list_and_the_selection_follows_its_session() {
    let session = |id: &str, started: &str, active: &str| {
        json!({"sessionId": id, "name": id, "cwd": "/p", "status": "ended",
               "sessionPath": format!("/s/{started}_{id}.jsonl"), "lastActiveAt": active})
    };
    let now = 1_795_000_000;
    let mut hosts = [host(
        "aso",
        &[
            session("a", "2026-11-03T00-00-00", "2026-11-03T00:00:00Z"),
            session("b", "2026-11-02T00-00-00", "2026-11-02T00:00:00Z"),
            session("c", "2026-11-01T00-00-00", "2026-11-01T00:00:00Z"),
        ],
    )];
    let ids = |hosts: &[_]| -> Vec<String> {
        session_entries(hosts, "", now, false, None)
            .into_iter()
            .map(|e| e.session_id)
            .collect()
    };
    assert_eq!(ids(&hosts), ["a", "b", "c"]);
    let entries = session_entries(&hosts, "", now, false, None);
    let mut selection = Selection::default();
    // Down to "b".
    selection.select(&entries, selection.index(&entries) + 1);
    // "c" becomes the most recently active: the order stays.
    hosts[0].sessions[2] =
        SessionSummary::from_value(&session("c", "2026-11-01T00-00-00", "2026-11-04T00:00:00Z"))
            .unwrap();
    assert_eq!(ids(&hosts), ["a", "b", "c"]);
    // A new session starts: it goes first and the selection stays on "b".
    hosts[0].sessions.push(
        SessionSummary::from_value(&session("d", "2026-11-05T00-00-00", "2026-11-05T00:00:00Z"))
            .unwrap(),
    );
    let entries = session_entries(&hosts, "", now, false, None);
    assert_eq!(ids(&hosts), ["d", "a", "b", "c"]);
    assert_eq!(entries[selection.index(&entries)].session_id, "b");
    // "b" is deleted: the selection keeps its place, clamped, and Up moves at once.
    hosts[0].sessions.retain(|s| s.session_id != "b");
    let entries = session_entries(&hosts, "", now, false, None);
    // "b" was selected as the second row: "a" is the second row now.
    assert_eq!(entries[selection.index(&entries)].session_id, "a");
    selection.select(&entries, selection.index(&entries).saturating_sub(1));
    assert_eq!(entries[selection.index(&entries)].session_id, "d");
}

#[test]
fn a_folded_machine_or_project_hides_its_sessions() {
    let session =
        |id: &str, cwd: &str| json!({"sessionId": id, "name": id, "cwd": cwd, "status": "ended"});
    let hosts = [
        host("aso", &[session("a1", "/p/desk"), session("a2", "/p/pi")]),
        host("laptop", &[session("l1", "/p/desk")]),
    ];
    let entries = session_entries(&hosts, "", 1_795_000_000, false, None);
    let shown = |folded: &HashSet<Group>| -> Vec<&str> {
        entries
            .iter()
            .filter(|e| !is_folded(folded, e))
            .map(|e| e.session_id.as_str())
            .collect()
    };
    let mut folded = HashSet::new();
    assert_eq!(shown(&folded), ["a1", "a2", "l1"]);
    // aso's /p/desk only: laptop's /p/desk stays.
    folded.insert(("aso".to_owned(), Some("/p/desk".to_owned())));
    assert_eq!(shown(&folded), ["a2", "l1"]);
    folded.insert(("laptop".to_owned(), None));
    assert_eq!(shown(&folded), ["a2"]);
    folded.clear();
    folded.insert(("aso".to_owned(), None));
    assert_eq!(shown(&folded), ["l1"]);
}

#[test]
fn an_offline_machine_starts_folded_and_a_click_unfolds_it() {
    let session = |id: &str| json!({"sessionId": id, "name": id, "cwd": "/p", "status": "ended"});
    let mut laptop = host("laptop", &[session("l1")]);
    laptop.status = Status::Offline("not linked".into());
    let hosts = [host("aso", &[session("a1")]), laptop];
    let entries = session_entries(&hosts, "", 1_795_000_000, false, None);
    let shown = |toggled: &HashSet<Group>| -> Vec<&str> {
        entries
            .iter()
            .filter(|e| !is_folded(toggled, e))
            .map(|e| e.session_id.as_str())
            .collect()
    };
    let mut toggled = HashSet::new();
    assert_eq!(shown(&toggled), ["a1"]);
    toggled.insert(("laptop".to_owned(), None));
    assert_eq!(shown(&toggled), ["a1", "l1"]);
}
