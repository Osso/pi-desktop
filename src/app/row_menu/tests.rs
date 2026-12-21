use super::{
    AfterStop, Agent, Host, RowAction, RowTarget, SessionSummary, StopStep, StopThen,
    agent_actions, session_actions, take_finished_stops,
};
use gpui_kit::component::WindowExt as _;
use serde_json::json;

fn agent(agent_type: &str, lifecycle: &str) -> Agent {
    Agent::from_summary(&json!({"id": "agent_1", "displayName": "helper",
            "agentType": agent_type, "lifecycle": lifecycle}))
    .unwrap()
}

fn summary(status: &str) -> SessionSummary {
    SessionSummary::from_value(&json!({"sessionId": "s1", "cwd": "/p", "status": status,
            "owner": "server", "runtimeInstanceId": "rt-1"}))
    .unwrap()
}

use RowAction::*;

#[gpui_kit::test]
fn sidebar_rename_submits_once_on_enter_and_sends_nothing_on_escape(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::AppContext as _;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    for key in ["escape", "enter"] {
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.run_session_action(0, "s1".into(), Rename, window, cx);
            });
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, &format!("n e w {key}"));
        cx.run_until_parked();
        draw(cx, window);
        let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        if key == "escape" {
            assert!(sent.is_empty(), "{sent:?}");
        } else {
            assert_eq!(sent.len(), 1, "{sent:?}");
            assert_eq!(sent[0]["type"], "rename_session");
            assert_eq!(sent[0]["sessionId"], "s1");
            assert_eq!(sent[0]["name"], "new");
        }
    }
}

#[gpui_kit::test]
fn f2_renames_the_open_session_from_chat(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::sessions_view::bind_keys);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    cx.simulate_keystrokes(window, "f2 n e w enter");
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["type"], "rename_session");
    assert_eq!(sent[0]["sessionId"], "s1");
    assert_eq!(sent[0]["name"], "new");
}

#[test]
fn session_menu_distinguishes_stopping_a_turn_from_stopping_a_session() {
    assert_eq!(
        session_actions(&summary("running"), true, true, true),
        [
            Rename,
            SelectModel,
            ThinkingLevel,
            StopTurn,
            StopSession,
            Restart,
            Archive,
            Delete,
            MoveTo
        ]
    );
    assert_eq!(
        session_actions(&summary("running"), true, false, false),
        [
            Rename,
            SelectModel,
            ThinkingLevel,
            StopSession,
            Unload,
            Restart,
            Archive,
            Delete,
            MoveTo
        ]
    );
}

#[gpui_kit::test]
fn project_submenu_picks_an_existing_hub_project_without_quota_fields(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::server::{ProjectQuota, ProjectQuotaList};
    use gpui_kit::AppContext as _;
    let (window, chat) = crate::app::tests::open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let target = RowTarget::Session {
                host: 0,
                session_id: "s1".into(),
            };
            assert!(chat.project_items(&target).is_empty());
            chat.hosts.list[0].quotas = ProjectQuotaList::Available(
                ["atlas", "beta"]
                    .into_iter()
                    .map(|id| ProjectQuota {
                        project_id: id.into(),
                        uid: "1001".into(),
                        disk_used_bytes: 0,
                        disk_max_bytes: None,
                        memory_current_bytes: 0,
                        memory_working_bytes: 0,
                        memory_high_bytes: None,
                        memory_max_bytes: None,
                    })
                    .collect(),
            );
            let choices = chat.project_items(&target);
            assert_eq!(
                choices
                    .iter()
                    .map(|i| i.title.as_ref())
                    .collect::<Vec<&str>>(),
                ["atlas", "beta"]
            );
            (choices[1].pick)(chat, window, cx);
            let frames = chat.hosts.take_outbox(0);
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0]["type"], "preview_project_move");
            assert_eq!(frames[0]["projectId"], "beta");
            assert_eq!(frames[0]["create"], false);
            assert!(frames[0].get("diskMaxBytes").is_none());
        })
    })
    .unwrap();
}

#[test]
fn another_session_row_offers_only_the_machine_actions() {
    assert_eq!(MoveTo.label(), "Move to machine…");
    assert_eq!(MoveProject.label(), "Move to project…");
    assert_eq!(
        session_actions(&summary("running"), false, false, false),
        [
            Rename,
            StopSession,
            Unload,
            Restart,
            Archive,
            Delete,
            MoveTo
        ]
    );
    let mut saved = summary("ended");
    saved.unloaded = true;
    assert_eq!(
        session_actions(&saved, false, false, false),
        [Rename, StopSession, Archive]
    );
    saved.loading = true;
    assert_eq!(session_actions(&saved, false, false, false), [Rename]);
    let terminal = SessionSummary::from_value(
        &json!({"sessionId":"term", "status":"running", "owner":"external"}),
    )
    .unwrap();
    assert_eq!(session_actions(&terminal, false, false, false), [Rename]);
}

#[gpui_kit::test]
fn session_menu_clicks_target_the_row_without_resuming_it(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    for (label, command) in [
        ("Unload", "unload_session"),
        ("Stop session", "stop_session"),
    ] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let mut row = summary("running");
            row.session_id = "s2".into();
            chat.hosts.list[0].sessions.push(row);
            cx.notify();
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        visual.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(1100.)));
        visual.update(|window, cx| window.right_click("session:0:s2".to_owned(), cx));
        visual.run_until_parked();
        let at = visual.update(|window, _| window.find_by_label(label).bounds().center());
        visual.simulate_click(at, Default::default());
        chat.update(cx, |chat, _| {
            let frames = chat.hosts.take_outbox(0);
            assert_eq!(frames.len(), 1, "{label}: {frames:?}");
            assert_eq!(frames[0]["type"], command);
            assert_eq!(frames[0]["sessionId"], "s2");
            assert_eq!(frames[0]["runtimeInstanceId"], "rt-1");
            assert_eq!(chat.session.selected.as_ref().unwrap().session_id, "s1");
        });
    }
}

#[gpui_kit::test]
fn an_unloading_row_says_so_and_does_not_offer_unload_again(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let mut row = summary("running");
        row.session_id = "s2".into();
        // Started last, so the row is above the displayed session's row.
        row.session_path = Some("/s/9999-01-01T00-00-00-000Z_s2.jsonl".into());
        chat.hosts.list[0].sessions.push(row);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(1100.)));
    visual.update(|window, cx| window.right_click("session:0:s2".to_owned(), cx));
    visual.run_until_parked();
    let (unload, displayed) = visual.update(|window, _| {
        let menu = window.find_by_label("Unload").bounds();
        (menu.center(), window.find("session:0:s1").bounds())
    });
    let clicked = visual.update(|window, _| window.find("session:0:s2").bounds());
    assert!(clicked.bottom() <= displayed.top());
    assert!(
        unload.y > displayed.top(),
        "the menu covers the displayed row"
    );
    visual.simulate_click(unload, Default::default());
    visual.run_until_parked();
    chat.update(&mut visual, |chat, _| {
        let sent = chat.hosts.take_outbox(0);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0]["type"], "unload_session");
        assert_eq!(sent[0]["sessionId"], "s2");
        assert_eq!(chat.session.selected.as_ref().unwrap().session_id, "s1");
        assert!(!chat.hosts.is_unloading(0, "s1"));
    });
    assert!(
        visual
            .debug_bounds("thread-detail:session:0:s2:unloading…")
            .is_some()
    );
    visual.update(|window, cx| window.right_click("session:0:s2".to_owned(), cx));
    visual.run_until_parked();
    visual.update(|window, _| {
        window.find_by_label("Stop session");
        assert!(window.try_find_by_label("Unload").is_none());
    });
}

#[gpui_kit::test]
fn an_old_session_menu_cannot_change_or_stop_the_new_session(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::{submission_tests::switch_session_and_render, tests::open_chat};
    use gpui_kit::AppContext as _;
    let (window, chat) = open_chat(cx);
    let target = RowTarget::Session {
        host: 0,
        session_id: "s1".into(),
    };
    let child = RowTarget::Agent {
        owner: super::Selected {
            host: 0,
            session_id: "s1".into(),
        },
        id: "agent_1".into(),
    };
    let snapshot = json!({"id":"agent_1", "agentType":"implement", "lifecycle":"running"});
    let (effort, child_effort) = chat.update(cx, |chat, _| {
            chat.links.clear();
            chat.agents.load(std::slice::from_ref(&snapshot));
            chat.session.footer.apply(&json!({"type":"response", "command":"get_state", "success":true, "data":{"model":{"id":"parent", "reasoning":true}, "thinkingLevel":"low"}}));
            chat.hosts.list[0].sessions.push(SessionSummary::from_value(&json!({"sessionId":"s2", "cwd":"/work", "status":"running", "owner":"server", "runtimeInstanceId":"r2"})).unwrap());
            let high = |target| chat.thinking_items(target).into_iter().find(|item| item.title == "High").unwrap();
            (high(&target), high(&child))
        });
    switch_session_and_render(cx, window, &chat, "s2", "r2");
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.session.main.set_running(true);
            chat.agents.load(&[snapshot]);
            (child_effort.pick)(chat, window, cx);
            chat.run_row_action(&child, SelectModel, window, cx);
            chat.run_row_action(&child, Close, window, cx);
            (effort.pick)(chat, window, cx);
            chat.run_row_action(&target, SelectModel, window, cx);
            chat.run_row_action(&target, StopTurn, window, cx);
            let frames = chat.hosts.take_outbox(0);
            assert!(frames.is_empty(), "commands from the old menu: {frames:?}");
        })
    })
    .unwrap();
}

#[gpui_kit::test]
fn child_row_effort_uses_that_agents_level_not_the_parent_model(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::open_chat;
    use gpui_kit::AppContext as _;
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.session.footer.apply(&json!({"type":"response", "command":"get_state", "success":true,
                "data":{"model":{"id":"parent", "reasoning":false}, "thinkingLevel":"off"}}));
            chat.agents.load(&[json!({"id":"child-2", "lifecycle":"running", "agentType":"implement", "model":{"modelId":"child-model", "thinkingLevel":"high"}})]);
            let items = chat.thinking_items(&RowTarget::Agent { owner: chat.session.selected.clone().unwrap(), id:"child-2".into() });
            let checked: Vec<_> = items.iter().filter(|item| item.checked).map(|item| item.title.as_ref()).collect();
            assert_eq!(checked, ["High"]);
            let low = items.iter().find(|item| item.title == "Low").unwrap();
            (low.pick)(chat, window, cx);
            let sent = chat.hosts.take_outbox(0);
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0]["command"]["params"], json!({"agentId":"child-2", "thinkingLevel":"low"}));
            chat.agents.update(&json!({"id":"child-2", "agentType":"implement", "lifecycle":"completed", "revision":2}));
            (low.pick)(chat, window, cx);
            assert!(chat.hosts.take_outbox(0).is_empty(), "an open submenu cannot change a finished agent");
        })).unwrap();
}

#[test]
fn a_running_sub_agent_offers_model_thinking_and_close() {
    assert_eq!(
        agent_actions(true, &agent("implement", "running")),
        [SelectModel, ThinkingLevel, Close]
    );
    assert_eq!(
        agent_actions(true, &agent("explore", "waiting_for_input")),
        [SelectModel, ThinkingLevel, Close]
    );
    assert_eq!(
        agent_actions(true, &agent("background", "running")),
        [Close]
    );
}

#[test]
fn a_finished_or_unattached_sub_agent_has_no_menu() {
    assert_eq!(agent_actions(true, &agent("implement", "completed")), []);
    assert_eq!(agent_actions(false, &agent("implement", "running")), []);
}

#[gpui_kit::test]
fn running_sidebar_archive_stops_without_confirmation_then_archives(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{apply_frame, open_chat};
    use gpui_kit::AppContext as _;
    let (window, chat) = open_chat(cx);
    let stop = cx
        .update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.run_session_action(0, "s1".into(), Archive, window, cx);
                assert!(!window.has_active_dialog(cx));
                let frames = chat.hosts.take_outbox(0);
                assert_eq!(frames.len(), 1, "{frames:?}");
                let stop = frames.into_iter().next().unwrap();
                assert_eq!(stop["type"], "stop_session");
                assert_eq!(stop["sessionId"], "s1");
                assert_eq!(stop["runtimeInstanceId"], "r1");
                stop
            })
        })
        .unwrap();
    apply_frame(
        &chat,
        cx,
        json!({"type":"session_updated", "hostId":stop["hostId"], "revision":2, "session":{"sessionId":"s1", "cwd":"/p", "status":"ended"}}),
    );
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0]["type"], "archive_session");
    assert_eq!(frames[0]["sessionId"], "s1");
}

#[gpui_kit::test]
fn running_sidebar_delete_waits_for_confirmation_before_stopping(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::AppContext as _;
    use gpui_kit::test::TestQueryExt as _;
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.run_session_action(0, "s1".into(), Delete, window, cx);
            assert!(window.has_active_dialog(cx));
            let frames = chat.hosts.take_outbox(0);
            assert!(frames.is_empty(), "{frames:?}");
        })
    })
    .unwrap();
    draw(cx, window);
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let confirm = visual.update(|window, _| window.find_by_label("Delete").bounds().center());
    visual.simulate_click(confirm, Default::default());
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0]["type"], "stop_session");
    assert_eq!(frames[0]["sessionId"], "s1");
}

/// pi removes a session with no messages when its worker stops: a Delete
/// got what it wanted, an Archive or Restart did not.
#[gpui_kit::test]
fn a_session_gone_after_its_stop_is_an_error_except_for_delete(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::open_chat;
    let (_window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        let pending = |request_id, id: &str, then| StopThen {
            host: 0,
            session_id: id.into(),
            then,
            request_id,
        };
        chat.sidebar.stopping = vec![
            pending(1, "empty-delete", AfterStop::Delete),
            pending(2, "empty-archive", AfterStop::Archive),
        ];
        chat.continue_after_stop(0, cx);
        assert!(chat.sidebar.stopping.is_empty());
        let notices: Vec<(&str, bool)> = chat
            .session.main
            .rows()
            .iter()
            .filter_map(|row| match row {
                crate::transcript::Row::Notice { text, error } => Some((text.as_str(), *error)),
                _ => None,
            })
            .collect();
        assert_eq!(
            notices,
            [(
                "empty-archive left the session list after its worker stopped: it was not archived.",
                true
            )]
        );
    });
}

#[gpui_kit::test]
fn rejected_stop_cancels_only_its_own_follow_up(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{apply_frame, open_chat};
    for retry in [false, true] {
        let (_, chat) = open_chat(cx);
        let stop = chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.stop_then(0, "s1".into(), AfterStop::Delete, cx);
            if retry {
                chat.stop_then(0, "s1".into(), AfterStop::Archive, cx);
            }
            chat.hosts.take_outbox(0).remove(0)
        });
        assert_eq!(stop["type"], "stop_session");
        apply_frame(
            &chat,
            cx,
            json!({"type":"response", "id":stop["id"], "command":"stop_session", "success":false, "error":{"code":"stale_runtime", "message":"worker changed"}}),
        );
        apply_frame(
            &chat,
            cx,
            json!({"type":"session_updated", "hostId":stop["hostId"], "revision":2, "session":{"sessionId":"s1", "cwd":"/p", "status":"ended"}}),
        );
        let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let follow_ups: Vec<_> = sent
            .iter()
            .filter_map(|frame| frame["type"].as_str())
            .filter(|kind| matches!(*kind, "archive_session" | "delete_session"))
            .collect();
        if retry {
            assert_eq!(follow_ups, ["archive_session"]);
        } else {
            assert!(follow_ups.is_empty(), "{sent:?}");
        }
    }
}

#[test]
fn a_second_stop_then_does_not_drop_the_first() {
    let session = |id: &str, status: &str| {
        SessionSummary::from_value(&json!({"sessionId": id, "cwd": "/p", "status": status,
                "owner": "server", "runtimeInstanceId": "rt-1"}))
        .unwrap()
    };
    let pending = |request_id, host, id: &str, then| StopThen {
        host,
        session_id: id.into(),
        then,
        request_id,
    };
    // Archive s1, then Delete s2 before s1's worker has stopped.
    let mut stopping = vec![
        pending(1, 0, "s1", AfterStop::Archive),
        pending(2, 0, "s2", AfterStop::Delete),
        pending(3, 1, "s9", AfterStop::Restart),
    ];
    let mut aso = Host::new("aso".into(), false);
    aso.sessions = vec![session("s1", "running"), session("s2", "running")];
    assert!(take_finished_stops(&mut stopping, 0, &aso).is_empty());
    // s1 ends first: its archive runs; s2 and the other machine's stop keep waiting.
    aso.sessions = vec![session("s1", "ended"), session("s2", "running")];
    let done = take_finished_stops(&mut stopping, 0, &aso);
    assert_eq!(done, [("s1".into(), StopStep::Ready(AfterStop::Archive))]);
    // s2 ends: its delete still runs.
    aso.sessions = vec![session("s1", "ended"), session("s2", "ended")];
    let done = take_finished_stops(&mut stopping, 0, &aso);
    assert_eq!(done, [("s2".into(), StopStep::Ready(AfterStop::Delete))]);
    let left: Vec<&str> = stopping.iter().map(|p| p.session_id.as_str()).collect();
    assert_eq!(left, ["s9"]);
}
