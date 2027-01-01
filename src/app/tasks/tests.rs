//! `api` is never called: results come in through `Panel::loaded` and
//! `Panel::saved`, and no request here has linked tasks, which would fetch media.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::{AppContext as _, Task, TestAppContext, VisualTestContext, px, size};

use super::{Drafts, Panel, api, editor, presentation::Action};
use crate::app::tests::{click, draw, open_chat, open_test_window};

#[gpui_kit::test]
fn fill_tasks_stays_asked_until_the_projects_requests_change(cx: &mut TestAppContext) {
    let panel = cx.new(|_| Panel::default());
    panel.update(cx, |panel, cx| {
        let mut empty = api::Board {
            project: "new-project".into(),
            ..Default::default()
        };
        panel.loaded(Ok(empty.clone()), cx);
        assert_eq!(panel.ask_fill(cx).as_deref(), Some("new-project"));
        empty.tasks.push(api::Item {
            id: "lt-1".into(),
            ..Default::default()
        });
        panel.loaded(Ok(empty.clone()), cx);
        assert_eq!(panel.ask_fill(cx), None);
        panel.loaded(Ok(board()), cx);
        panel.loaded(Ok(empty.clone()), cx);
        assert_eq!(panel.ask_fill(cx), None);
        empty.requests.push(api::Request {
            id: "r1".into(),
            ..Default::default()
        });
        panel.loaded(Ok(empty), cx);
        assert_eq!(panel.ask_fill(cx).as_deref(), Some("new-project"));
    });
}

#[gpui_kit::test]
fn tracker_link_opens_another_board_until_the_panel_closes(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let panel = chat.update(cx, |chat, cx| {
        chat.open_tracker_link("req-other".into(), false, cx);
        let panel = chat.ensure_tasks(cx);
        panel.update(cx, |panel, cx| {
            panel.poll = Some(Task::ready(()));
            let mut linked = board();
            linked.project = "other".into();
            linked.requests[0].id = "req-other".into();
            panel.loaded(Ok(linked.clone()), cx);
            panel.loaded(Ok(linked), cx);
        });
        panel
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("tasks-more").is_some());
    panel.read_with(&visual, |p, _| {
        assert_eq!(p.board.as_ref().unwrap().project, "other");
        assert_eq!(p.expanded.as_deref(), Some("req-other"));
        assert!(!p.implementation);
    });
    chat.update(cx, |chat, cx| {
        assert!(chat.is_open(0, "s1"));
        chat.toggle_tasks(cx);
    });
    draw(cx, window);
    panel.read_with(cx, |p, _| {
        assert!(p.board.is_none() && p.pending_link.is_none())
    });
}

#[gpui_kit::test]
fn linked_task_names_its_project_instead_of_requesting_work_after_refresh(cx: &mut TestAppContext) {
    use api::tests::{Exchange, serve_ui};
    let (window, chat) = open_chat(cx);
    let panel = chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.take_outbox(0);
        let key = chat.selected_session().unwrap().cwd.clone();
        let panel = chat.ensure_tasks(cx);
        panel.update(cx, |p, _| {
            p.project_key = key;
            p.poll = Some(Task::ready(()));
            p.implementation = true;
            p.expanded = Some("lt-42".into());
            p.board = Some(api::Board {
                project: "other".into(),
                other_project: true,
                ..Default::default()
            });
        });
        chat.tasks.open = true;
        cx.notify();
        panel
    });
    serve_ui(vec![
        Exchange::new("GET /requests", "200 OK", b"[]"),
        Exchange::new(
            "GET /tasks?project=other",
            "200 OK",
            br#"[{"id":"lt-42","title":"Export","description":null,"status":"pending"}]"#,
        ),
    ]);
    panel.update(cx, |p, cx| {
        let refresh = p.board_load();
        p.board = Some(refresh().unwrap());
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("request-work").is_none());
    assert!(
        visual
            .debug_bounds("Open the other project to request work.")
            .is_some()
    );
    // A click dispatched from the previous frame must not send to the new session.
    panel.update(cx, |_, cx| {
        cx.emit(super::presentation::Action::Work("lt-42".into()))
    });
    chat.update(cx, |chat, _| assert!(chat.hosts.take_outbox(0).is_empty()));
}

#[gpui_kit::test]
fn expanded_rows_put_work_before_more_only_when_unfinished(cx: &mut TestAppContext) {
    for (implementation, unfinished) in [(false, true), (false, false), (true, true), (true, false)]
    {
        let mut board = board();
        board.requests[0].walkthrough_asked = true;
        if !unfinished {
            board.requests[0].fulfillment = "fulfilled".into();
        }
        board.tasks.push(api::Item {
            id: "lt-1".into(),
            title: "Build the gate".into(),
            status: if unfinished { "pending" } else { "completed" }.into(),
            ..Default::default()
        });
        let (window, _) = open_test_window(cx, move |_, cx| {
            cx.new(|_| Panel {
                board: Some(board),
                expanded: Some(if implementation { "lt-1" } else { "r1" }.into()),
                task_walk: Some(Ok(super::presentation::TaskWalk::Asked)),
                implementation,
                ..Default::default()
            })
        });
        let mut visual = VisualTestContext::from_window(window, cx);
        visual.simulate_resize(size(px(1107.), px(720.)));
        draw(&mut visual, window);
        assert!(visual.debug_bounds("walkthrough-asked").is_some());
        let more = visual.debug_bounds("tasks-more").unwrap();
        let work = visual.debug_bounds("request-work");
        if unfinished {
            let work = work.unwrap();
            assert!(work.right() < more.left());
            assert_eq!(work.center().y, more.center().y);
        } else {
            assert!(work.is_none());
        }
    }
}

#[gpui_kit::test]
fn more_opens_the_selected_walkthrough_for_a_fulfilled_request(cx: &mut TestAppContext) {
    let mut board = board();
    board.requests[0].fulfillment = "fulfilled".into();
    board.requests[0].walkthroughs = vec!["lt-first".into(), "lt-second".into()];
    let (window, panel) = open_test_window(cx, |_, cx| {
        cx.new(|_| Panel {
            board: Some(board),
            expanded: Some("r1".into()),
            ..Default::default()
        })
    });
    let opened = Rc::new(RefCell::new(None));
    let result = opened.clone();
    cx.update_window(window, |_, _, cx| {
        cx.subscribe(&panel, move |_, action: &Action, _| {
            if let Action::Open(request, task) = action {
                result.replace(Some((request.id.clone(), task.clone())));
            }
        })
        .detach();
    })
    .unwrap();
    click(cx, window, "tasks-more");
    draw(cx, window);
    cx.simulate_keystrokes(window, "down down down enter");
    assert_eq!(opened.take(), Some(("r1".into(), "lt-second".into())));
}

#[test]
fn walkthrough_links_use_the_exact_task_or_first_request_walkthrough() {
    let mut b = board();
    b.tasks.push(api::Item {
        id: "lt-a".into(),
        title: "Inspect".into(),
        ..Default::default()
    });
    assert!(b.walkthrough_action("r1").is_none());
    b.requests[0].walkthroughs = vec!["lt-b".into(), "lt-a".into()];
    assert!(
        matches!(b.walkthrough_action("r1"), Some(Action::Open(r, id)) if r.id == "r1" && id == "lt-b")
    );
    assert!(
        matches!(b.walkthrough_action("lt-a"), Some(Action::Open(r, id)) if r.title == "Inspect" && id == "lt-a")
    );
}

fn board() -> api::Board {
    api::Board {
        project: "pi-desktop".into(),
        other_project: false,
        requests: vec![api::Request {
            id: "r1".into(),
            title: "Open the gate".into(),
            fulfillment: "partial".into(),
            evidence: "Gate opens.".into(),
            ..Default::default()
        }],
        tasks: Vec::new(),
    }
}

#[gpui_kit::test]
fn add_task_keeps_failed_text_and_never_changes_another_project(cx: &mut TestAppContext) {
    let (window, panel) = open_test_window(cx, |_, cx| cx.new(|_| Panel::default()));
    cx.update_window(window, |_, window, cx| {
        panel.update(cx, |panel, cx| {
            panel.loaded(Ok(board()), cx);
            panel.begin_add(window, cx);
            let project = "pi-desktop";
            panel.submit_task(cx);
            let form = &panel.additions[project];
            assert!(!form.busy);
            form.title
                .update(cx, |i, cx| i.set_value("Open a gate", window, cx));
            form.details.update(cx, |i, cx| {
                i.set_value("First line\nSecond line", window, cx)
            });
            panel.created(project, Err(anyhow::anyhow!("tracker offline")), cx);
            let form = &panel.additions[project];
            assert_eq!(form.title.read(cx).value().to_string(), "Open a gate");
            assert_eq!(
                form.details.read(cx).value().to_string(),
                "First line\nSecond line"
            );
            assert!(form.error.as_deref().unwrap().contains("tracker offline"));
            let other = api::Board {
                project: "other".into(),
                ..Default::default()
            };
            panel.loaded(Ok(other.clone()), cx);
            panel.created(
                project,
                Ok(Some(api::Item {
                    id: "lt-1".into(),
                    title: "Open a gate".into(),
                    ..Default::default()
                })),
                cx,
            );
            assert_eq!(panel.board.as_ref(), Some(&other));
            assert!(!panel.implementation);
            assert!(!panel.additions.contains_key(project));
        })
    })
    .unwrap();
}

#[gpui_kit::test]
fn restart_checks_an_unconfirmed_add_before_allowing_another_write(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let saved = cx
        .update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.ensure_tasks(cx).update(cx, |panel, cx| {
                    panel.loaded(Ok(board()), cx);
                    panel.begin_add(window, cx);
                    let form = panel.additions.get_mut("pi-desktop").unwrap();
                    form.title
                        .update(cx, |i, cx| i.set_value("Open a gate", window, cx));
                    form.details
                        .update(cx, |i, cx| i.set_value("Second gate", window, cx));
                    form.busy = true;
                    form.known = Some(vec!["lt-old".to_string()]);
                });
                serde_json::to_string(&chat.tasks.addition_drafts(cx)).unwrap()
            })
        })
        .unwrap();
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.restore_task_additions(serde_json::from_str(&saved).unwrap(), window, cx);
            assert!(!chat.tasks.open);
            assert!(chat.task_panel(cx).is_none());
            chat.session.selected = None;
            chat.toggle_tasks(cx);
            chat.ensure_tasks(cx).update(cx, |panel, cx| {
                panel.loaded(Ok(board()), cx);
                let form = panel.current_addition().unwrap();
                assert_eq!(form.title.read(cx).value().to_string(), "Open a gate");
                assert_eq!(form.details.read(cx).value().to_string(), "Second gate");
                assert_eq!(form.known.as_ref().unwrap(), &["lt-old"]);
                assert!(!form.busy);
                assert!(form.error.as_ref().unwrap().contains("Check"));
                panel.created("pi-desktop", Ok(None), cx);
                assert!(panel.current_addition().unwrap().known.is_none());
            });
        })
    })
    .unwrap();
}

fn correction() -> editor::Edits {
    editor::Edits {
        text: "Gate opens.\nNo sound.".into(),
        attempt: None,
    }
}

#[gpui_kit::test]
fn a_failed_save_keeps_the_change(cx: &mut TestAppContext) {
    let (window, panel) = open_test_window(cx, |_, cx| cx.new(|_| Panel::default()));
    cx.update_window(window, |_, window, cx| {
        panel.update(cx, |panel, cx| {
            panel.edit("lt-1".into(), correction(), window, cx);
            assert!(!panel.change_saved("lt-1", Err(anyhow::anyhow!("server offline")), cx));
            assert_eq!(
                panel.editors["lt-1"].read(cx).value().to_string(),
                correction().text
            );
            assert_eq!(
                panel.failures["lt-1"],
                "Could not save the change: server offline"
            );
        })
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_failed_refresh_keeps_the_board_and_the_open_correction(cx: &mut TestAppContext) {
    let (window, panel) = open_test_window(cx, |_, cx| cx.new(|_| Panel::default()));
    cx.update_window(window, |_, window, cx| {
        panel.update(cx, |panel, cx| {
            panel.loaded(Ok(board()), cx);
            panel.select(false, Some("r1".into()), cx);
            panel.edit("r1".into(), correction(), window, cx);
            panel.loaded(Err(anyhow::anyhow!("server offline")), cx);
        });
    })
    .unwrap();
    draw(cx, window);

    panel.read_with(cx, |panel, cx| {
        assert_eq!(panel.board, Some(board()));
        assert_eq!(panel.expanded.as_deref(), Some("r1"));
        assert_eq!(
            panel.editors["r1"].read(cx).value().to_string(),
            correction().text
        );
        assert_eq!(panel.error.as_deref(), Some("server offline"));
    });

    panel.update(cx, |panel, cx| panel.loaded(Ok(board()), cx));
    panel.read_with(cx, |panel, _| assert_eq!(panel.error, None));
}

/// Covers what the restart snapshot stores for this panel, not the snapshot
/// file itself.
#[gpui_kit::test]
fn a_correction_survives_being_serialized_and_restored(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let saved = cx
        .update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.ensure_tasks(cx).update(cx, |panel, cx| {
                    panel.edit("r1".into(), correction(), window, cx);
                });
                serde_json::to_string(&chat.tasks.drafts(cx)).unwrap()
            })
        })
        .unwrap();

    let (window, chat) = open_chat(cx);
    let panel = cx
        .update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                let drafts: Drafts = serde_json::from_str(&saved).unwrap();
                chat.restore_task_drafts(drafts, window, cx);
                assert!(!chat.tasks.open);
                assert!(chat.task_panel(cx).is_none());
                chat.session.selected = None; // Keep the manual open on the fixture board.
                chat.toggle_tasks(cx);
                assert!(chat.tasks.open);
                chat.ensure_tasks(cx)
            })
        })
        .unwrap();
    panel.update(cx, |panel, cx| panel.loaded(Ok(board()), cx));

    panel.read_with(cx, |panel, cx| {
        assert_eq!(panel.expanded.as_deref(), Some("r1"));
        assert_eq!(
            panel.editors["r1"].read(cx).value().to_string(),
            correction().text
        );
    });
}

#[gpui_kit::test]
fn the_panel_width_is_capped_in_narrow_windows(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        let cwd = chat.selected_session().unwrap().cwd.clone();
        chat.ensure_tasks(cx).update(cx, |panel, cx| {
            panel.project_key = cwd;
            panel.poll = Some(Task::ready(()));
            panel.loaded(Ok(board()), cx);
        });
        chat.tasks.open = true;
        cx.notify();
    });

    let mut visual = VisualTestContext::from_window(window, cx);
    // 1494 physical pixels at 1.35 scale is about 1107 logical pixels.
    for (window_width, expected_width) in [(1107., 376.38), (2000., 520.)] {
        visual.simulate_resize(size(px(window_width), px(800.)));
        draw(&mut visual, window);
        let actual_width = visual
            .debug_bounds("tasks-panel")
            .expect("Tasks panel is visible")
            .size
            .width;
        assert!(
            (actual_width - px(expected_width)).abs() <= px(1.),
            "{window_width}px window: expected {expected_width}px panel, got {actual_width:?}"
        );
    }
}

#[gpui_kit::test]
fn add_task_on_empty_board_focuses_title_and_ignores_blank_submit(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let panel = chat.update(cx, |chat, cx| {
        let cwd = chat.selected_session().unwrap().cwd.clone();
        let panel = chat.ensure_tasks(cx);
        panel.update(cx, |panel, cx| {
            panel.project_key = cwd;
            panel.poll = Some(Task::ready(()));
            panel.loaded(
                Ok(api::Board {
                    project: "empty".into(),
                    ..Default::default()
                }),
                cx,
            );
        });
        chat.tasks.open = true;
        cx.notify();
        panel
    });
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_resize(size(px(1107.), px(720.)));
    crate::app::tests::click(&mut visual, window, "add-task");
    visual.simulate_keystrokes("ctrl-enter");
    visual.simulate_input("New title");
    draw(&mut visual, window);
    panel.read_with(&visual, |p, cx| {
        let form = p.current_addition().unwrap();
        assert!(!form.busy);
        assert_eq!(form.title.read(cx).value().to_string(), "New title");
    });
    let area = visual.debug_bounds("tasks-panel").unwrap();
    let submit = visual.debug_bounds("add-task-submit").unwrap();
    assert!(submit.right() <= area.right() && submit.bottom() <= area.bottom());
}

/// A counting task stands in for the poll loop, which would call `api::load`.
#[gpui_kit::test]
fn ctrl_t_toggles_tasks_and_stops_polling_without_changing_the_draft(cx: &mut TestAppContext) {
    use gpui_kit::Focusable as _;
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.read(cx)
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "x");
    let polls = Rc::new(Cell::new(0));
    let count = polls.clone();
    chat.update(cx, |chat, cx| {
        let cwd = chat.selected_session().unwrap().cwd.clone();
        chat.ensure_tasks(cx).update(cx, |panel, cx| {
            panel.project_key = cwd;
            panel.poll = Some(cx.spawn(async move |_, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs(20))
                        .await;
                    count.set(count.get() + 1);
                }
            }));
        });
    });
    cx.simulate_keystrokes(window, "ctrl-t");
    chat.read_with(cx, |chat, _| assert!(chat.tasks.open));
    let tick = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(20));
        cx.run_until_parked();
    };
    draw(cx, window);
    tick(cx);
    assert_eq!(polls.get(), 1);

    cx.simulate_keystrokes(window, "ctrl-t");
    chat.read_with(cx, |chat, cx| {
        assert!(!chat.tasks.open);
        assert_eq!(chat.input.read(cx).value().to_string(), "x");
    });
    draw(cx, window);
    tick(cx);
    assert_eq!(polls.get(), 1);
}

#[gpui_kit::test]
fn subscription_usage_closes_tasks(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    VisualTestContext::from_window(window, cx).simulate_resize(size(px(1107.), px(720.)));
    let shown = |cx: &mut TestAppContext, selector| {
        draw(cx, window);
        VisualTestContext::from_window(window, cx)
            .debug_bounds(selector)
            .is_some()
    };
    // Wait for cancellation without making a tracker request.
    let (poll, pending) = futures::channel::oneshot::channel::<()>();
    let composer_draft = "Keep this prompt";
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.input.update(cx, |input, cx| {
                input.set_value(composer_draft, window, cx);
            });
            let cwd = chat.selected_session().unwrap().cwd.clone();
            chat.ensure_tasks(cx).update(cx, |panel, cx| {
                panel.project_key = cwd;
                panel.poll = Some(cx.spawn(async move |_, _| {
                    let _ = pending.await;
                }));
                panel.loaded(Ok(board()), cx);
                panel.edit("r1".into(), correction(), window, cx);
            });
            chat.toggle_tasks(cx);
        });
    })
    .unwrap();
    assert!(shown(cx, "tasks-panel"));
    cx.run_until_parked();
    assert!(!poll.is_canceled());

    click(cx, window, "sidebar-subscriptions");
    assert!(shown(cx, "subscription-usage"));
    assert!(!shown(cx, "tasks-panel"), "Tasks must close on entry");
    cx.run_until_parked();
    assert!(poll.is_canceled(), "closing Tasks must stop its poll");

    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| window.focus(&chat.root_focus, cx));
    })
    .unwrap();
    cx.simulate_keystrokes(window, "ctrl-t");
    chat.read_with(cx, |chat, _| assert!(!chat.tasks.open));
    assert!(!shown(cx, "tasks-panel"), "Ctrl+T must not reopen Tasks");

    click(cx, window, "sidebar-subscriptions");
    assert!(!shown(cx, "tasks-panel"));
    chat.read_with(cx, |chat, cx| {
        assert!(matches!(chat.view, crate::app::View::Transcript));
        assert!(!chat.tasks.open);
        assert_eq!(chat.input.read(cx).value(), composer_draft);
        assert_eq!(chat.tasks.drafts(cx)["r1"].text, correction().text);
    });
}
