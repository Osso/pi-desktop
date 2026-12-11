use super::{
    AfterStop, Agent, Change, ComputerUseTarget, Host, Hosts, Instant, RemoteExecutionTarget,
    RowAction, RowTarget, SessionSummary, StopStep, StopThen, after_stop_step, agent_actions,
    session_actions, take_finished_stops,
};
use serde_json::json;
use std::fs;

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

#[test]
fn the_open_session_row_offers_stop_only_while_its_turn_runs() {
    assert_eq!(
        session_actions(true, true, true),
        [
            Rename,
            SelectModel,
            ThinkingLevel,
            Stop,
            Restart,
            MoveTo,
            Archive,
            Delete
        ]
    );
    assert_eq!(
        session_actions(true, false, true),
        [
            Rename,
            SelectModel,
            ThinkingLevel,
            Restart,
            MoveTo,
            Archive,
            Delete
        ]
    );
}

#[test]
fn another_session_row_offers_only_the_machine_actions() {
    assert_eq!(
        session_actions(false, false, true),
        [Rename, Restart, MoveTo, Archive, Delete]
    );
    // A terminal session has no server worker to stop, restart or move.
    assert_eq!(session_actions(false, false, false), [Rename]);
}

#[test]
fn the_remote_execution_item_requires_local_policy_and_an_own_remote_main_session() {
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("settings.json");
    let mut hosts = Hosts::new("agent-server", "aso");
    let mut foreign = Host::new("agent-server".into(), false);
    foreign.account = hosts.add_account("allison@agent-server");
    hosts.list = vec![
        Host::new("aso".into(), true),
        Host::new("agent-server".into(), false),
        foreign,
    ];
    let session = |host| RowTarget::Session {
        host,
        session_id: "s1".into(),
    };
    let item_for =
        |target| RemoteExecutionTarget::read_for_row(&hosts, &target, dir.path()).unwrap();
    assert!(item_for(session(1)).is_none());
    for implicit_or_enabled in [r#"{}"#, r#"{"server":{"allowRemoteExecution":true}}"#] {
        fs::write(&settings, implicit_or_enabled).unwrap();
        assert!(item_for(session(1)).is_none());
    }
    fs::write(&settings, r#"{"server":{"allowRemoteExecution":false}}"#).unwrap();
    let target = item_for(session(1)).unwrap();
    assert_eq!(
        target.label(Change::Grant),
        "Allow tools and sub-agents on aso"
    );
    assert_eq!(
        target.label(Change::Revoke),
        "Revoke tools and sub-agents on aso"
    );
    assert!(item_for(session(0)).is_none());
    assert!(item_for(session(2)).is_none());
    assert!(
        item_for(RowTarget::Agent {
            owner: super::Selected {
                host: 0,
                session_id: "s1".into()
            },
            id: "agent_1".into()
        })
        .is_none()
    );
    fs::write(&settings, r#"{"server":{"allowRemoteExecution":true}}"#).unwrap();
    assert!(item_for(session(1)).is_none());
}

/// 2026-12-11 (user-approved): computer use is off by default and switched
/// from the row menu of a main session on this computer only; the label
/// follows the machine's `computerUse`.
#[test]
fn computer_use_is_offered_on_this_computers_main_sessions_only() {
    let mut hosts = Hosts::new("agent-server", "aso");
    let mut local = Host::new("aso".into(), true);
    let mut allowed = summary("running");
    allowed.session_id = "s2".into();
    allowed.computer_use = true;
    local.sessions = vec![summary("running"), allowed];
    let mut remote = Host::new("agent-server".into(), false);
    remote.sessions = vec![summary("running")];
    hosts.list = vec![local, remote];
    let session = |host, id: &str| RowTarget::Session {
        host,
        session_id: id.into(),
    };
    let label_for = |target| {
        ComputerUseTarget::read_for_row(&hosts, &target)
            .map(|target| ComputerUseTarget::label(target.enabled))
    };
    assert_eq!(label_for(session(0, "s1")), Some("Allow computer use"));
    assert_eq!(label_for(session(0, "s2")), Some("Disable computer use"));
    assert_eq!(label_for(session(1, "s1")), None);
    let agent_row = RowTarget::Agent {
        owner: super::Selected {
            host: 0,
            session_id: "s1".into(),
        },
        id: "agent_1".into(),
    };
    assert_eq!(label_for(agent_row), None);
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
            chat.hosts.list[0].sessions.push(SessionSummary::from_value(&json!({"sessionId":"s2", "cwd":"/work", "owner":"server", "runtimeInstanceId":"r2"})).unwrap());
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
            chat.run_row_action(&target, Stop, window, cx);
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

#[test]
fn archive_waits_for_the_stopped_worker_then_runs() {
    let running = summary("running");
    let ended = summary("ended");
    let steps = [Some(&running), Some(&running), Some(&ended)]
        .map(|session| after_stop_step(AfterStop::Archive, session));
    assert_eq!(
        steps,
        [
            StopStep::Waiting,
            StopStep::Waiting,
            StopStep::Ready(AfterStop::Archive)
        ]
    );
    assert_eq!(
        after_stop_step(AfterStop::Delete, None),
        StopStep::Gone(AfterStop::Delete)
    );
}

/// pi removes a session with no messages when its worker stops: a Delete
/// got what it wanted, an Archive or Restart did not.
#[gpui_kit::test]
fn a_session_gone_after_its_stop_is_an_error_except_for_delete(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::open_chat;
    let (_window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        let pending = |id: &str, then| StopThen {
            host: 0,
            session_id: id.into(),
            then,
            started: Instant::now(),
        };
        chat.sidebar.stopping = vec![
            pending("empty-delete", AfterStop::Delete),
            pending("empty-archive", AfterStop::Archive),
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

#[test]
fn a_second_stop_then_does_not_drop_the_first() {
    let session = |id: &str, status: &str| {
        SessionSummary::from_value(&json!({"sessionId": id, "cwd": "/p", "status": status,
                "owner": "server", "runtimeInstanceId": "rt-1"}))
        .unwrap()
    };
    let pending = |host, id: &str, then| StopThen {
        host,
        session_id: id.into(),
        then,
        started: Instant::now(),
    };
    // Archive s1, then Delete s2 before s1's worker has stopped.
    let mut stopping = vec![
        pending(0, "s1", AfterStop::Archive),
        pending(0, "s2", AfterStop::Delete),
        pending(1, "s9", AfterStop::Restart),
    ];
    let mut aso = Host::new("aso".into(), false);
    aso.sessions = vec![session("s1", "running"), session("s2", "running")];
    assert!(take_finished_stops(&mut stopping, 0, &aso).is_empty());
    // s1 ends first: its archive runs; s2 and the other machine's stop keep waiting.
    aso.sessions = vec![session("s1", "ended"), session("s2", "running")];
    let done: Vec<(String, StopStep)> = take_finished_stops(&mut stopping, 0, &aso)
        .into_iter()
        .map(|(p, step)| (p.session_id, step))
        .collect();
    assert_eq!(done, [("s1".into(), StopStep::Ready(AfterStop::Archive))]);
    // s2 ends: its delete still runs.
    aso.sessions = vec![session("s1", "ended"), session("s2", "ended")];
    let done: Vec<(String, StopStep)> = take_finished_stops(&mut stopping, 0, &aso)
        .into_iter()
        .map(|(p, step)| (p.session_id, step))
        .collect();
    assert_eq!(done, [("s2".into(), StopStep::Ready(AfterStop::Delete))]);
    let left: Vec<&str> = stopping.iter().map(|p| p.session_id.as_str()).collect();
    assert_eq!(left, ["s9"]);
}
