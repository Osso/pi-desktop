use super::ChatView;
use crate::server::Hosts;
use gpui_kit::{AppContext as _, TestAppContext};
use serde_json::{Value, json};

#[cfg(unix)]
#[test]
fn local_directory_listing_includes_only_folders_and_links_to_folders() {
    use std::{fs, os::unix::fs::symlink};

    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    fs::create_dir(path.join("folder")).unwrap();
    fs::write(path.join("file"), "").unwrap();
    symlink("folder", path.join("linked folder")).unwrap();
    symlink("file", path.join("linked file")).unwrap();
    symlink("missing", path.join("broken link")).unwrap();

    let mut names = super::read_subdirs(path.to_str().unwrap());
    names.sort();
    assert_eq!(names, ["folder", "linked folder"]);
}

/// Linux only: macOS file systems reject names that are not UTF-8.
#[cfg(target_os = "linux")]
#[test]
fn local_directory_listing_never_substitutes_a_different_path_for_invalid_utf8() {
    use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt};

    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    fs::create_dir(path.join(OsStr::from_bytes(b"project-\xff"))).unwrap();
    assert!(super::read_subdirs(path.to_str().unwrap()).is_empty());

    fs::create_dir(path.join("project-�")).unwrap();
    assert_eq!(super::read_subdirs(path.to_str().unwrap()), ["project-�"]);
}

#[track_caller]
fn take_only_start(chat: &gpui_kit::Entity<ChatView>, cx: &mut TestAppContext) -> Value {
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let mut starts = frames
        .into_iter()
        .filter(|frame| frame["type"] == "start_session");
    let first = starts.next().expect("no start_session request");
    assert!(starts.next().is_none(), "duplicate start_session request");
    first
}

fn ok(id: &Value, command: &str, data: Value) -> Value {
    json!({"type": "response", "id": id, "command": command, "success": true, "data": data})
}

/// The hub agent-server and this computer (aso), both online.
fn hub_with_this_computer() -> Hosts {
    let mut hosts = Hosts::new("agent-server", "aso");
    hosts.connected(0);
    let hello = hosts.take_outbox(0).remove(0);
    hosts.receive(
        0,
        ok(
            &hello["id"],
            "hello",
            json!({"version": 1, "hostId": "agent-server"}),
        ),
    );
    let lists = hosts.take_outbox(0);
    let machines = json!({"machines": [{"hostId": "agent-server", "status": "online"},
        {"hostId": "aso", "status": "online"}]});
    hosts.receive(0, ok(&lists[0]["id"], "list_machines", machines));
    hosts.take_outbox(0);
    hosts
}

#[gpui_kit::test]
fn managed_project_click_starts_once_without_a_directory(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts = hub_with_this_computer();
            chat.open_new_session_page(Some(0), window, cx);
            let list = chat.hosts.take_outbox(0).into_iter().find(|f| f["type"] == "list_project_quotas").unwrap();
            let data = json!({"projects":[{"projectId":"atlas","uid":42,"diskUsedBytes":0,"diskMaxBytes":1000000000,"memoryCurrentBytes":0,"memoryWorkingBytes":0,"memoryHighBytes":null,"memoryMaxBytes":null}]});
            chat.hosts.receive(0, ok(&list["id"], "list_project_quotas", data));
        });
    }).unwrap();
    cx.simulate_input(window, "/ordinary");
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let start = visual
        .debug_bounds("start-project-0-atlas")
        .unwrap()
        .center();
    visual.simulate_click(start, Default::default());
    visual.simulate_click(start, Default::default());
    let request = take_only_start(&chat, cx);
    assert_eq!(request["projectId"], "atlas");
    assert!(request.get("cwd").is_none());
}

#[gpui_kit::test]
fn cancel_only_closes_a_new_session_page_that_is_still_open(cx: &mut TestAppContext) {
    use crate::app::View;
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    let (window, chat) = open_chat(cx);
    let open_page = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.open_new_session_page(Some(0), window, cx)
            });
        })
        .unwrap();
        draw(cx, window);
        gpui_kit::VisualTestContext::from_window(window, cx)
            .debug_bounds("new-session-cancel")
            .expect("Cancel button")
            .center()
    };
    chat.update(cx, |chat, _| chat.links.clear());
    let cancel = open_page(cx);
    click_before_repaint(cx, window, &chat, cancel, |chat, cx| {
        chat.view = View::Settings;
        cx.notify();
    });
    chat.read_with(cx, |chat, _| {
        assert!(
            matches!(chat.view, View::Settings),
            "stale Cancel closed Settings"
        )
    });
    let cancel = open_page(cx);
    gpui_kit::VisualTestContext::from_window(window, cx).simulate_click(cancel, Default::default());
    chat.read_with(cx, |chat, _| {
        assert!(
            matches!(chat.view, View::Settings),
            "Cancel must restore the previous view"
        )
    });
}

#[gpui_kit::test]
fn new_session_shows_the_hub_error_until_reconnected(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.hosts.disconnected(0, "connection refused".into());
            chat.open_new_session_page(None, window, cx);
        })
    })
    .unwrap();
    let note = "new-session-note-The hub agent-server is unreachable: connection refused";
    let visible = |cx: &mut TestAppContext| {
        draw(cx, window);
        gpui_kit::VisualTestContext::from_window(window, cx)
            .debug_bounds(note)
            .is_some()
    };
    assert!(visible(cx), "show why no hub is available on open");
    cx.simulate_input(window, "/work");
    assert!(visible(cx), "typing does not reconnect the hub");
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.hosts.connected(0);
            let hello = chat.hosts.take_outbox(0).remove(0);
            chat.hosts.receive(
                0,
                ok(
                    &hello["id"],
                    "hello",
                    json!({"version": 1, "hostId": "agent-server"}),
                ),
            );
            chat.sync_new_session_machines(window, cx);
            cx.notify();
        })
    })
    .unwrap();
    assert!(!visible(cx), "remove the old connection error");
}

#[gpui_kit::test]
fn an_empty_reported_home_does_not_start_a_session_under_root(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts = hub_with_this_computer();
            chat.hosts.receive(
                0,
                json!({"type":"machine_updated", "machine":{
                    "hostId":"agent-server", "status":"online", "home":""
                }}),
            );
            chat.open_new_session_page(Some(0), window, cx);
        });
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "~/project");
    cx.simulate_keystrokes(window, "enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert!(
        !frames.iter().any(|f| f["type"] == "start_session"),
        "{frames:?}"
    );
    draw(cx, window);
    let note = "new-session-note-The home directory for agent-server is unknown. Type the full path, or ~ alone to start in its home.";
    assert!(
        gpui_kit::VisualTestContext::from_window(window, cx)
            .debug_bounds(note)
            .is_some()
    );
}

#[gpui_kit::test]
fn a_reported_home_lists_an_already_typed_tilde_path(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts = hub_with_this_computer();
            chat.open_new_session_page(Some(0), window, cx);
        });
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "~/Projects/");
    chat.update(cx, |chat, cx| {
        let update = json!({"type": "machine_updated", "machine": {
            "hostId":"agent-server", "status":"online", "home":"/home/ana"
        }});
        for event in chat.hosts.receive(0, update) {
            chat.on_hub_event(0, event, cx);
        }
        cx.notify();
    });
    draw(cx, window);
    cx.background_executor
        .advance_clock(super::REMOTE_LISTING_DELAY);
    cx.run_until_parked();
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let paths: Vec<_> = frames
        .iter()
        .filter(|f| f["type"] == "list_directory")
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["/home/ana/Projects/"]);
}

#[gpui_kit::test]
fn late_directory_replies_do_not_replace_the_current_machines_suggestions(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts = hub_with_this_computer();
            chat.open_new_session_page(Some(0), window, cx);
        });
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "/work/");
    chat.update(cx, |chat, cx| {
        for (host, path, child) in [
            (0, "/work/", "current"),
            (1, "/work/", "other-machine"),
            (0, "/old/", "other-path"),
        ] {
            chat.directory_listed(host, path, vec![child.to_owned()], cx);
            assert_eq!(chat.new_session_suggestions(cx).0, ["/work/current"]);
        }
    });
}

#[gpui_kit::test]
fn a_machine_going_offline_during_a_click_does_not_redirect_the_open_form(cx: &mut TestAppContext) {
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts = hub_with_this_computer();
            chat.open_new_session_page(Some(0), window, cx);
        });
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "/work/current");
    draw(cx, window);
    let at = gpui_kit::VisualTestContext::from_window(window, cx)
        .debug_bounds("new-session-machine-1")
        .expect("online machine's New session button")
        .center();
    click_before_repaint(cx, window, &chat, at, |chat, cx| {
        let update =
            json!({"type":"machine_updated", "machine":{"hostId":"aso","status":"offline"}});
        for event in chat.hosts.receive(0, update) {
            chat.on_hub_event(0, event, cx);
        }
        assert!(!chat.hosts.list[1].is_online());
    });
    cx.simulate_keystrokes(window, "enter");
    let start = take_only_start(&chat, cx);
    assert_eq!(start["hostId"], "agent-server");
    assert_eq!(start["cwd"], "/work/current");
}

#[gpui_kit::test]
fn a_remote_machine_coming_back_lists_the_current_directory(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.session.selected = None;
            chat.hosts = hub_with_this_computer();
            chat.open_new_session_page(Some(0), window, cx);
        });
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "/work/");
    let update = |cx: &mut TestAppContext, status| {
        chat.update(cx, |chat, cx| {
            let message = json!({"type":"machine_updated", "machine":{"hostId":"agent-server", "status":status}});
            for event in chat.hosts.receive(0, message) { chat.on_hub_event(0, event, cx); }
        });
        cx.background_executor
            .advance_clock(super::REMOTE_LISTING_DELAY);
        cx.run_until_parked();
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .into_iter()
            .filter(|f| f["type"] == "list_directory")
            .map(|f| f["path"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert!(update(cx, "offline").is_empty());
    assert_eq!(update(cx, "online"), ["/work/"]);
    assert!(update(cx, "online").is_empty());
}

#[gpui_kit::test]
fn revisiting_a_remote_directory_restarts_its_listing_delay(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.open_new_session_page(Some(0), window, cx);
        })
    })
    .unwrap();
    draw(cx, window);
    let listings = |cx: &mut TestAppContext| {
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .into_iter()
            .filter(|f| f["type"] == "list_directory")
            .map(|f| f["path"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let tick = |cx: &mut TestAppContext| {
        cx.background_executor
            .advance_clock(super::REMOTE_LISTING_DELAY / 2);
        cx.run_until_parked();
    };
    cx.simulate_input(window, "/work/");
    tick(cx);
    cx.simulate_input(window, "a/");
    cx.simulate_keystrokes(window, "backspace backspace");
    tick(cx);
    assert!(
        listings(cx).is_empty(),
        "the first visit must not issue a request"
    );
    tick(cx);
    assert_eq!(listings(cx), ["/work/"]);
}

#[gpui_kit::test]
fn directory_reordering_during_a_click_never_selects_the_replacement(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    for repaint in [false, true] {
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts.list[0].sessions[0].cwd = "/work/original".into();
                chat.open_new_session_page(Some(0), window, cx);
            })
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, "w o r k");
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let at = visual
            .debug_bounds("new-session-dir-/work/original")
            .unwrap()
            .center();
        visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
        chat.update(&mut visual, |chat, cx| {
            let mut other = chat.hosts.list[0].sessions[0].clone();
            other.session_id = "s2".into();
            other.cwd = "/work/new".into();
            chat.hosts.list[0].sessions.insert(0, other);
            if repaint {
                cx.notify();
            }
        });
        if repaint {
            draw(&mut visual, window);
        }
        visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
        chat.read_with(&visual, |chat, cx| {
            let path = chat.new_session_page().unwrap().path.read(cx).value();
            assert_eq!(path, if repaint { "work" } else { "/work/original" });
        });
    }
}

#[gpui_kit::test]
fn enter_starts_the_keyboard_selected_project_after_a_refresh_reorders_it(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts.list[0].sessions = ["/work/one", "/work/two"]
                .into_iter()
                .map(|cwd| {
                    crate::server::SessionSummary::from_value(&json!({"sessionId":cwd, "cwd":cwd}))
                        .unwrap()
                })
                .collect();
            chat.open_new_session_page(Some(0), window, cx);
        })
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "w o r k down");
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions.reverse();
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "enter");
    let start = take_only_start(&chat, cx);
    assert_eq!(start["cwd"], "/work/two");
}

#[gpui_kit::test]
fn picking_a_project_preserves_its_trailing_space(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let path = "/work/café ";
    let mut requested = Vec::new();
    for click in [false, true] {
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts.list[0].sessions[0].cwd = path.into();
                chat.open_new_session_page(Some(0), window, cx);
            });
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_input(window, "café");
        draw(cx, window);
        if click {
            let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
            let at = visual
                .debug_bounds("new-session-dir-/work/café ")
                .unwrap()
                .center();
            visual.simulate_click(at, Default::default());
        }
        cx.simulate_keystrokes(window, "enter");
        let start = take_only_start(&chat, cx);
        requested.push(start["cwd"].as_str().unwrap().to_owned());
    }
    assert_eq!(requested, [path, path]);
}

#[gpui_kit::test]
fn enter_uses_the_visible_project_after_suggestions_shrink(cx: &mut TestAppContext) {
    let (window, chat) = crate::app::tests::open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let host = &mut chat.hosts.list[0];
            host.sessions = ["/work/one", "/work/two", "/work/three"]
                .into_iter()
                .enumerate()
                .map(|(i, cwd)| {
                    crate::server::SessionSummary::from_value(
                        &json!({"sessionId": i.to_string(), "cwd": cwd}),
                    )
                    .unwrap()
                })
                .collect();
            chat.open_new_session_page(Some(0), window, cx);
        })
    })
    .unwrap();
    crate::app::tests::draw(cx, window);
    cx.simulate_keystrokes(window, "w o r k down down");
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions.pop();
        cx.notify();
    });
    crate::app::tests::draw(cx, window);
    cx.simulate_keystrokes(window, "enter");
    let start = take_only_start(&chat, cx);
    assert_eq!(start["cwd"], "/work/two");
}

#[gpui_kit::test]
fn down_on_the_machine_selector_does_not_select_another_project(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let sessions = &mut chat.hosts.list[0].sessions;
            sessions[0].cwd = "/work/one".into();
            let mut second = sessions[0].clone();
            second.session_id = "second".into();
            second.cwd = "/work/two".into();
            sessions.push(second);
            chat.open_new_session_page(Some(0), window, cx);
        });
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "work");
    cx.update_window(window, |_, window, cx| {
        let machines = chat.read(cx).new_session_page().unwrap().machines.clone();
        machines.update(cx, |select, cx| select.focus(window, cx));
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "down");
    cx.update_window(window, |_, window, cx| {
        let path = chat.read(cx).new_session_page().unwrap().path.clone();
        path.update(cx, |input, cx| input.focus(window, cx));
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "enter");
    let start = take_only_start(&chat, cx);
    assert_eq!(start["cwd"], "/work/one");
}

#[gpui_kit::test]
fn a_failed_start_keeps_the_directory_and_accepts_one_retry(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.open_new_session_page(Some(0), window, cx);
        })
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "/work/retry");
    cx.simulate_keystrokes(window, "enter enter");
    let first = take_only_start(&chat, cx);
    assert_eq!(first["cwd"], "/work/retry");
    draw(cx, window);
    assert!(chat.read_with(cx, |chat, _| chat.render_tick.is_some()));
    chat.update(cx, |chat, cx| {
        let reply = json!({"type":"response", "command":"start_session", "id":first["id"], "success":false, "error":{"code":"not_found","message":"No such directory"}});
        for event in chat.hosts.receive(0, reply) { chat.on_hub_event(0, event, cx); }
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("new-session-note-Could not start a session on agent-server: No such directory (not_found)").is_some());
    assert!(chat.read_with(cx, |chat, _| chat.render_tick.is_none()));
    cx.simulate_keystrokes(window, "enter");
    let retry = take_only_start(&chat, cx);
    assert_eq!(retry["cwd"], "/work/retry");
    assert_ne!(retry["id"], first["id"]);
}

#[gpui_kit::test]
fn enter_completes_a_highlighted_path_before_starting_the_session(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts.list[0].sessions[0].cwd = "/work/café".into();
            chat.open_new_session_page(Some(0), window, cx);
        })
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "/work/");
    cx.simulate_keystrokes(window, "down enter");
    chat.update(cx, |chat, cx| {
        assert_eq!(
            chat.new_session_page().unwrap().path.read(cx).value(),
            "/work/café/"
        );
        assert!(
            !chat
                .hosts
                .take_outbox(0)
                .iter()
                .any(|f| f["type"] == "start_session")
        );
    });
    cx.simulate_keystrokes(window, "enter");
    let start = take_only_start(&chat, cx);
    assert_eq!(start["cwd"], "/work/café");
}

#[gpui_kit::test]
fn typing_then_down_and_tab_completes_a_directory_without_starting_a_session(
    cx: &mut TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(super::bind_keys);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let sessions = &mut chat.hosts.list[0].sessions;
            sessions[0].cwd = "/work/first".into();
            let mut second = sessions[0].clone();
            second.session_id = "s2".into();
            second.cwd = "/work/café folder".into();
            sessions.push(second);
            chat.open_new_session_page(Some(0), window, cx);
        })
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "w o r k down tab");
    cx.simulate_keystrokes(window, "s r c");
    chat.update(cx, |chat, cx| {
        assert_eq!(
            chat.new_session_page().unwrap().path.read(cx).value(),
            "/work/café folder/src"
        );
        assert!(
            !chat
                .hosts
                .take_outbox(0)
                .iter()
                .any(|frame| frame["type"] == "start_session")
        );
    });
}

#[gpui_kit::test]
fn a_padded_directory_lists_its_children_but_enter_starts_in_that_directory(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("child project");
    std::fs::create_dir(&child).unwrap();
    let (window, chat) = crate::app::tests::open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts = hub_with_this_computer();
            chat.open_new_session_page(None, window, cx);
        });
    })
    .unwrap();
    crate::app::tests::draw(cx, window);
    cx.update(|cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(format!(
            "  {}/",
            dir.path().display()
        )))
    });
    cx.simulate_keystrokes(window, "secondary-v");
    chat.read_with(cx, |chat, cx| {
        let (found, _) = chat.new_session_suggestions(cx);
        assert_eq!(found, [child.to_str().unwrap()]);
    });
    cx.simulate_keystrokes(window, "enter");
    let start = take_only_start(&chat, cx);
    assert_eq!(start["cwd"], dir.path().to_str().unwrap());
}

#[gpui_kit::test]
fn a_new_session_starts_on_this_computer_in_its_claude_directory(cx: &mut TestAppContext) {
    let (window, chat) = crate::app::tests::open_test_window(cx, |window, cx| {
        cx.new(|cx| {
            let mut chat = ChatView::without_hub(None, window, cx);
            chat.hosts = hub_with_this_computer();
            chat
        })
    });
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.open_new_session_page(None, window, cx);
            let page = chat.new_session_page().expect("the page is shown");
            assert_eq!(chat.hosts.list[page.host.unwrap()].host_id, "aso");
            // The select shows that machine, though it is listed first and is not machine 0.
            let shown = *page.machines.read(cx).selected_value().unwrap();
            assert_eq!(chat.hosts.list[shown].host_id, "aso");
            let home = std::env::var("HOME").unwrap();
            let default = format!("{}/claude", home.trim_end_matches('/'));
            let sessions = ["/work/z", default.as_str(), "", "/work/a", "/work/z"];
            chat.hosts.list[shown]
                .sessions
                .extend(sessions.iter().enumerate().map(|(id, cwd)| {
                    crate::server::SessionSummary::from_value(
                        &json!({"sessionId": id.to_string(), "cwd": cwd}),
                    )
                    .unwrap()
                }));
            let (found, _) = chat.new_session_suggestions(cx);
            assert_eq!(found, [default.as_str(), "/work/z", "/work/a"]);
        })
    })
    .unwrap();
}

/// A long list must scroll, not squash the rows or move the buttons.
#[gpui_kit::test]
fn the_form_keeps_its_place_whatever_the_number_of_suggestions(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts.list[0].sessions = (0..40)
                .map(|ix| {
                    let cwd = format!("/work/p{ix:02}");
                    crate::server::SessionSummary::from_value(&json!({"sessionId":cwd, "cwd":cwd}))
                        .unwrap()
                })
                .collect();
            chat.open_new_session_page(Some(0), window, cx);
        })
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "/work/");
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let first = visual.debug_bounds("new-session-dir-/work/p00").unwrap();
    let cancel = visual.debug_bounds("new-session-cancel").unwrap();
    assert!(visual.debug_bounds("new-session-dir-/work/p01").is_some());
    visual.simulate_keystrokes("p 0 0");
    draw(&mut visual, window);
    let only = visual.debug_bounds("new-session-dir-/work/p00").unwrap();
    assert!(visual.debug_bounds("new-session-dir-/work/p01").is_none());
    assert_eq!(
        first.size.height, only.size.height,
        "long lists must not shrink rows"
    );
    assert_eq!(
        cancel.origin,
        visual.debug_bounds("new-session-cancel").unwrap().origin
    );
}

#[gpui_kit::test]
fn a_start_left_with_cancel_or_escape_does_not_open_its_session(cx: &mut TestAppContext) {
    use crate::app::View;
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    let start = |cx: &mut TestAppContext, cwd: &str| {
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.open_new_session_page(Some(0), window, cx);
            })
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_input(window, cwd);
        cx.simulate_keystrokes(window, "enter");
        draw(cx, window);
        take_only_start(&chat, cx)
    };
    let answer = |cx: &mut TestAppContext, request: &Value, id: &str| {
        let session = json!({"sessionId": id, "cwd": "/work", "status": "running", "owner": "server",
            "attachment": "rpc", "runtimeInstanceId": "r"});
        chat.update(cx, |chat, cx| {
            let reply = ok(&request["id"], "start_session", json!({"session": session}));
            for event in chat.hosts.receive(0, reply) {
                chat.on_hub_event(0, event, cx);
            }
            assert!(chat.hosts.list[0].session(id).is_some(), "listed");
        });
    };

    let first = start(cx, "/work/one");
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let cancel = visual.debug_bounds("new-session-cancel").unwrap().center();
    visual.simulate_click(cancel, Default::default());
    chat.read_with(cx, |chat, _| assert!(matches!(chat.view, View::Transcript)));

    // The late answer does not end the wait of a second start either.
    let second = start(cx, "/work/two");
    answer(cx, &first, "one");
    chat.read_with(cx, |chat, _| {
        assert!(chat.is_open(0, "s1"));
        assert_eq!(chat.new_session_start_host(), Some(0));
    });
    cx.simulate_keystrokes(window, "escape");
    answer(cx, &second, "two");
    chat.read_with(cx, |chat, _| {
        assert!(matches!(chat.view, View::Transcript));
        assert!(chat.is_open(0, "s1"));
    });

    let third = start(cx, "/work/three");
    answer(cx, &third, "three");
    chat.read_with(cx, |chat, _| assert!(chat.is_open(0, "three")));
}

#[gpui_kit::test]
fn a_start_left_for_the_sessions_list_does_not_replace_it(cx: &mut TestAppContext) {
    use crate::app::View;
    use crate::app::tests::{apply_frame, draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.open_new_session_page(Some(0), window, cx);
        })
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "/work/one");
    cx.simulate_keystrokes(window, "enter");
    let start = take_only_start(&chat, cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| chat.toggle_sessions_view(window, cx))
    })
    .unwrap();
    let session = json!({"sessionId": "one", "cwd": "/work", "status": "running", "owner": "server",
        "attachment": "rpc", "runtimeInstanceId": "r"});
    let reply = ok(&start["id"], "start_session", json!({"session": session}));
    apply_frame(&chat, cx, reply);
    chat.read_with(cx, |chat, _| {
        assert!(matches!(chat.view, View::Sessions(_)));
        assert!(chat.is_open(0, "s1"));
    });
}

#[gpui_kit::test]
fn a_late_model_list_leaves_the_new_session_page(cx: &mut TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.request_model_picker("", cx);
            chat.open_new_session_page(Some(0), window, cx);
        })
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "/work/typed");
    let models = json!({"models": [{"provider": "p", "id": "m", "name": "M"}]});
    chat.update(cx, |chat, cx| {
        let reply = json!({"type": "response", "command": "get_available_models",
            "success": true, "data": models});
        chat.apply_rpc(reply, cx);
        assert!(chat.picker.is_none());
        let page = chat.new_session_page().expect("the page stays");
        assert_eq!(page.path.read(cx).value(), "/work/typed");
    });
}
