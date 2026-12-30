use super::thread_rows::{agent_rows, detail_tooltip, session_trailing};
use super::{
    OpenBlock, SidebarState, needs_reveal, reveal_scroll_top, running_sessions, shortcut_numbers,
};
use crate::server::{Host, SessionSummary};
use gpui_kit::{VisualTestContext, px};
use serde_json::json;

#[test]
fn reveal_scrolls_the_least_to_show_the_whole_block() {
    let view = px(100.)..px(400.);
    // Fully visible, edges included: no scroll.
    assert_eq!(reveal_scroll_top(view.clone(), px(150.)..px(250.)), None);
    assert_eq!(reveal_scroll_top(view.clone(), px(100.)..px(400.)), None);
    // Agent rows cut off at the bottom: the block's bottom meets the viewport's.
    assert_eq!(
        reveal_scroll_top(view.clone(), px(350.)..px(462.)),
        Some(px(162.))
    );
    // Above the viewport: its top at the top.
    assert_eq!(
        reveal_scroll_top(view.clone(), px(40.)..px(124.)),
        Some(px(40.))
    );
    // Taller than the viewport: the session row at the top, from either side.
    assert_eq!(
        reveal_scroll_top(view.clone(), px(350.)..px(800.)),
        Some(px(350.))
    );
    assert_eq!(
        reveal_scroll_top(view.clone(), px(20.)..px(500.)),
        Some(px(20.))
    );
    // Taller and its row already at the top: no scroll.
    assert_eq!(reveal_scroll_top(view, px(100.)..px(700.)), None);
}

#[test]
fn reveal_only_on_a_new_selection_or_more_agents() {
    let block = |session: &str, agents| OpenBlock {
        host: 0,
        session_id: session.into(),
        agents,
    };
    let open = block("s1", 2);
    assert!(needs_reveal(None, Some(&open)));
    assert!(!needs_reveal(Some(&open), Some(&block("s1", 2))));
    assert!(needs_reveal(Some(&open), Some(&block("s1", 3))));
    assert!(!needs_reveal(Some(&open), Some(&block("s1", 1))));
    assert!(needs_reveal(Some(&open), Some(&block("s2", 0))));
    let other_host = OpenBlock {
        host: 1,
        ..block("s1", 2)
    };
    assert!(needs_reveal(Some(&open), Some(&other_host)));
    assert!(!needs_reveal(Some(&open), None));
}

#[test]
fn sidebar_session_turn_detail_keeps_the_model_and_replaces_heartbeat_age() {
    let mut summary = json!({"sessionId": "s1", "cwd": "/p", "status": "running",
            "owner": "server", "model": "proxy/claude-opus-5-5",
            "lastActiveAt": "1970-01-01T00:10:00Z"});
    let session = SessionSummary::from_value(&summary).unwrap();
    assert_eq!(
        session_trailing(
            &session,
            crate::server::session_busy(None, 0, &session),
            600
        )
        .0,
        "claude-opus-5-5 · now"
    );

    summary["turn"] = json!({"busy": false, "since": "1970-01-01T00:05:00Z"});
    let session = SessionSummary::from_value(&summary).unwrap();
    assert_eq!(
        session_trailing(
            &session,
            crate::server::session_busy(None, 0, &session),
            600
        )
        .0,
        "claude-opus-5-5 · idle 5m"
    );
    assert_eq!(
        session_trailing(&session, Some(true), 600).0,
        "claude-opus-5-5 · working"
    );
    summary["model"] = serde_json::Value::Null;
    let session = SessionSummary::from_value(&summary).unwrap();
    assert_eq!(
        session_trailing(
            &session,
            crate::server::session_busy(None, 0, &session),
            600
        )
        .0,
        "idle 5m"
    );
    summary["agents"] = json!([{"id":"quarry-gap","lifecycle":"running","agentType":"implement","activity":"pyrun_eval"}]);
    let session = SessionSummary::from_value(&summary).unwrap();
    assert_eq!(
        session_trailing(
            &session,
            crate::server::session_busy(None, 0, &session),
            600
        ),
        ("working".into(), Some(true))
    );
    assert!(!session.turn.unwrap().busy);
}

#[test]
fn the_turn_tooltip_adds_the_measured_reply_speed() {
    let mut footer = crate::footer::Footer::default();
    assert_eq!(
        detail_tooltip(false, footer.reply_speed().as_deref()),
        "The session is idle and ready for another turn"
    );
    footer.record_reply(&json!({"type": "model_request_start"}), 1_000);
    footer.record_reply(
        &json!({"type": "message_end", "message": {"role": "assistant",
            "stopReason": "stop", "usage": {"output": 170}}}),
        3_000,
    );
    assert_eq!(
        detail_tooltip(true, footer.reply_speed().as_deref()),
        "The session is working on a turn\nLast reply: 85 tok/s"
    );
}

#[test]
fn sidebar_hides_on_narrow_windows_and_keeps_each_choice() {
    let mut sidebar = SidebarState::default();
    assert!(sidebar.is_shown(px(1280.)));
    assert!(!sidebar.is_shown(px(700.)));
    sidebar.toggle(px(700.));
    sidebar.toggle(px(1280.));
    assert!(sidebar.is_shown(px(700.)));
    assert!(!sidebar.is_shown(px(1280.)));
}

#[test]
fn running_sessions_keep_start_order_whatever_their_activity() {
    let session = |id: &str, status: &str, started: &str, active: &str| {
        SessionSummary::from_value(&json!({"sessionId": id, "cwd": "/p", "owner": "external",
                "status": status, "lastActiveAt": active,
                "sessionPath": format!("/s/--p--/{started}_{id}.jsonl")}))
        .unwrap()
    };
    // Recent activity must not move a-old above a-new, or the laptop above this computer.
    let aso = vec![
        session(
            "a-old",
            "running",
            "2026-11-26T08-00-00-000Z",
            "2026-11-26T12:00:00Z",
        ),
        session(
            "a-new",
            "running",
            "2026-11-26T09-00-00-000Z",
            "2026-11-26T09:01:00Z",
        ),
        session(
            "a-ended",
            "ended",
            "2026-11-26T11-00-00-000Z",
            "2026-11-26T11:30:00Z",
        ),
    ];
    let laptop = vec![session(
        "l-new",
        "running",
        "2026-11-26T10-00-00-000Z",
        "2026-11-26T10:00:01Z",
    )];
    // The hub lists the laptop first; this computer (aso) shows first.
    let mut hosts = [
        Host::new("laptop".into(), false),
        Host::new("aso".into(), true),
    ];
    hosts[0].sessions = laptop;
    hosts[1].sessions = aso;
    // A waking session can still carry the unloaded marker.
    let unloaded = json!({"sessionId": "a-unloaded", "cwd": "/p", "owner": "external",
        "status": "ended", "unloaded": true,
        "sessionPath": "/s/--p--/2026-11-26T08-30-00-000Z_a-unloaded.jsonl"});
    let loading = json!({"sessionId": "a-loading", "cwd": "/p", "owner": "external",
        "status": "ended", "loading": true, "unloaded": true,
        "sessionPath": "/s/--p--/2026-11-26T08-20-00-000Z_a-loading.jsonl"});
    for summary in [unloaded, loading] {
        hosts[1]
            .sessions
            .push(SessionSummary::from_value(&summary).unwrap());
    }
    let running: Vec<(usize, &str)> = running_sessions(&hosts)
        .into_iter()
        .map(|(ix, s)| (ix, s.session_id.as_str()))
        .collect();
    assert_eq!(
        running,
        [(1, "a-new"), (1, "a-loading"), (1, "a-old"), (0, "l-new")]
    );
    let rows = super::numbered_machine_rows(&hosts);
    let labels = |ix: usize| {
        rows[ix]
            .iter()
            .map(|(s, n)| (s.session_id.as_str(), *n))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        labels(1),
        [
            ("a-new", Some(1)),
            ("a-loading", Some(2)),
            ("a-old", Some(3))
        ]
    );
    assert_eq!(labels(0), [("l-new", Some(4))]);
}

#[test]
fn the_supervisor_is_always_number_zero() {
    let session = |id: &str, supervisor: bool| {
        SessionSummary::from_value(&json!({"sessionId": id, "cwd": "/p", "owner": "server",
                "status": "running", "supervisor": supervisor}))
        .unwrap()
    };
    let sessions: Vec<SessionSummary> =
        (0..11).map(|n| session(&format!("s{n}"), n == 2)).collect();
    let running: Vec<(usize, &SessionSummary)> = sessions.iter().map(|s| (0, s)).collect();
    let mut hosts = [
        Host::new("agent-server".into(), false),
        Host::new("agent-server".into(), false),
    ];
    let numbers = shortcut_numbers(&running, &hosts);
    assert_eq!(numbers[0], Some(1));
    assert_eq!(numbers[1], Some(2));
    assert_eq!(numbers[2], Some(0));
    assert_eq!(numbers[3], Some(3));
    assert_eq!(numbers[9], Some(9));
    assert_eq!(numbers[10], None);
    // Another account's Supervisor is an ordinary row: Ctrl+0 is the user's own.
    hosts[1].account = 1;
    let theirs: Vec<(usize, &SessionSummary)> = vec![(1, &sessions[2]), (0, &sessions[0])];
    assert_eq!(shortcut_numbers(&theirs, &hosts), [Some(1), Some(2)]);
}

#[gpui_kit::test]
fn unloading_removes_the_sidebar_row_without_removing_the_saved_session(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    let saved = json!({"sessionId":"s2", "cwd":"/p", "owner":"external",
        "status":"running", "name":"Orchard", "sessionPath":"/sessions/s2.jsonl"});
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0]
            .sessions
            .push(SessionSummary::from_value(&saved).unwrap());
        cx.notify();
    });
    draw(cx, window);
    let label = "thread-label:session:0:s2:2  Orchard";
    assert!(
        VisualTestContext::from_window(window, cx)
            .debug_bounds(label)
            .is_some()
    );
    chat.update(cx, |chat, cx| {
        let row = chat.hosts.list[0].sessions.last_mut().unwrap();
        row.running = false;
        row.unloaded = true;
        cx.notify();
    });
    draw(cx, window);
    assert!(
        VisualTestContext::from_window(window, cx)
            .debug_bounds(label)
            .is_none()
    );
    chat.read_with(cx, |chat, _| {
        assert!(chat.hosts.list[0].sessions.last().unwrap().is_unloaded())
    });
}

#[gpui_kit::test]
fn held_agent_click_does_not_open_the_same_child_id_in_another_session(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    use gpui_kit::VisualTestContext;
    let (window, chat) = open_chat(cx);
    let child = json!({"id":"agent_1", "displayName":"worker", "lifecycle":"running"});
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let mut second = chat.hosts.list[0].sessions[0].clone();
        second.session_id = "s2".into();
        chat.hosts.list[0].sessions.push(second);
        chat.agents.load(std::slice::from_ref(&child));
        cx.notify();
    });
    draw(cx, window);
    let at = VisualTestContext::from_window(window, cx)
        .debug_bounds("live-agent:0:s1:agent_1")
        .unwrap()
        .center();
    click_before_repaint(cx, window, &chat, at, |chat, cx| {
        chat.open_session(0, "s2", cx);
        chat.agents.load(std::slice::from_ref(&child));
    });
    chat.read_with(cx, |chat, _| {
        assert!(chat.is_open(0, "s2"));
        assert!(
            chat.session.child.is_none(),
            "the stale row opened s2's agent_1"
        );
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let at = visual
        .debug_bounds("live-agent:0:s2:agent_1")
        .unwrap()
        .center();
    visual.simulate_click(at, Default::default());
    chat.read_with(&visual, |chat, _| {
        assert_eq!(chat.session.child.as_ref().unwrap().id, "agent_1")
    });
}

#[gpui_kit::test]
fn early_child_updates_replace_only_matching_summary_rows(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::VisualTestContext;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        for id in ["running", "finished", "pending"] {
            let child = json!({"id":id, "displayName":id, "lifecycle":"running"});
            chat.hosts.list[0].sessions[0]
                .agents
                .push(crate::agents::Agent::from_summary(&child).unwrap());
        }
        chat.agents
            .update(&json!({"id":"running", "lifecycle":"running"}));
        chat.agents
            .update(&json!({"id":"finished", "lifecycle":"completed"}));
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("live-agent:0:s1:running").is_some());
    assert!(visual.debug_bounds("agent:0:s1:pending").is_some());
    assert!(visual.debug_bounds("agent:0:s1:running").is_none());
    assert!(visual.debug_bounds("agent:0:s1:finished").is_none());
}

#[gpui_kit::test]
fn sidebar_groups_background_jobs_after_the_model_tree(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    let created = [
        json!({"lifecycle":"running","id":"f", "displayName":"foreman", "agentType":"foreman"}),
        json!({"lifecycle":"running","id":"job-z", "parentId":"f", "displayName":"Compile", "agentType":"background"}),
        json!({"lifecycle":"running","id":"periodic", "displayName":"background", "agentType":"implement"}),
        json!({"lifecycle":"running","id":"review", "parentId":"f", "displayName":"review"}),
        json!({"lifecycle":"running","id":"job-a", "parentId":"f", "displayName":"Archive", "agentType":"background"}),
    ];
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions[0].agents = created
            .iter()
            .map(|a| crate::agents::Agent::from_summary(a).unwrap())
            .collect();
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert_rows_in_order(
        &mut visual,
        [
            "agent:0:s1:f",
            "agent:0:s1:review",
            "agent:0:s1:periodic",
            "background-jobs:0:s1:2 background jobs",
            "agent:0:s1:job-z",
            "agent:0:s1:job-a",
        ],
    );
    let root = visual
        .debug_bounds("thread-label:agent:0:s1:f:foreman")
        .unwrap();
    let nested = visual
        .debug_bounds("thread-label:agent:0:s1:review:review")
        .unwrap();
    let job = visual
        .debug_bounds("thread-label:agent:0:s1:job-z:Compile")
        .unwrap();
    assert_eq!(job.left(), root.left());
    assert!(nested.left() > job.left());

    chat.update(cx, |chat, cx| {
        for agent in &created[..3] {
            chat.agents.update(agent);
        }
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert_rows_in_order(
        &mut visual,
        [
            "live-agent:0:s1:f",
            "agent:0:s1:review",
            "live-agent:0:s1:periodic",
            "background-jobs:0:s1:2 background jobs",
            "live-agent:0:s1:job-z",
            "agent:0:s1:job-a",
        ],
    );
    assert!(visual.debug_bounds("agent:0:s1:job-z").is_none());

    chat.update(cx, |chat, cx| {
        chat.agents.load(&created);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert_rows_in_order(
        &mut visual,
        [
            "live-agent:0:s1:f",
            "live-agent:0:s1:review",
            "live-agent:0:s1:periodic",
            "background-jobs:0:s1:2 background jobs",
            "live-agent:0:s1:job-z",
            "live-agent:0:s1:job-a",
        ],
    );
    let at = visual
        .debug_bounds("live-agent:0:s1:job-a")
        .unwrap()
        .center();
    visual.simulate_click(at, Default::default());
    chat.read_with(&visual, |chat, _| {
        assert_eq!(chat.session.child.as_ref().unwrap().id, "job-a");
    });
}

#[test]
fn agents_show_under_running_sessions_that_are_not_open() {
    let session = |id: &str, status: &str| {
        SessionSummary::from_value(&json!({"sessionId": id, "cwd": "/p", "owner": "server",
        "status": status, "runtimeInstanceId": "rt-1", "agents": [
            {"id": "agent_1", "parentId": null, "displayName": "fix-footer",
             "agentType": "implement", "lifecycle": "running", "activity": "bash: cargo test"},
            {"id": "agent_2", "parentId": "agent_1", "displayName": "Explore",
             "agentType": "explore", "lifecycle": "waiting_for_input", "activity": ""},
        ]}))
        .unwrap()
    };
    let rows = |session: &SessionSummary, live: Option<&crate::agents::Agents>| {
        agent_rows(session, live, None)
            .into_iter()
            .map(|(agent, depth)| (agent.id.clone(), agent.name.clone(), depth))
            .collect::<Vec<_>>()
    };
    let running = session("s-run", "running");
    assert_eq!(
        rows(&running, None),
        [
            ("agent_1".to_owned(), "fix-footer".to_owned(), 0),
            ("agent_2".to_owned(), "Explore".to_owned(), 1),
        ]
    );
    let mut live = crate::agents::Agents::default();
    live.update(&json!({"id":"agent_1", "lifecycle":"running"}));
    assert_eq!(
        rows(&running, Some(&live)),
        [
            ("agent_1".to_owned(), String::new(), 0),
            ("agent_2".to_owned(), "Explore".to_owned(), 1)
        ]
    );
    live.load(&[]);
    assert_eq!(rows(&running, Some(&live)), []);
    assert_eq!(rows(&session("s-ended", "ended"), None), []);
}

#[test]
fn running_shortcuts_pick_the_nth_row_or_step_with_wrap() {
    use super::running_index;
    assert_eq!(running_index(1, Some(2), 3), Some(0));
    assert_eq!(running_index(-1, Some(0), 3), Some(2));
    assert_eq!(running_index(1, None, 3), Some(0));
    assert_eq!(running_index(-1, None, 3), Some(2));
    assert_eq!(running_index(1, None, 0), None);
}

fn assert_selector(visual: &mut VisualTestContext, selector: String, shown: bool) {
    let debug = selector.clone();
    let bounds = visual.debug_bounds(selector.leak() as &'static str);
    assert_eq!(bounds.is_some(), shown, "selector {debug}: {bounds:?}");
}

fn assert_rows_in_order<const N: usize>(visual: &mut VisualTestContext, rows: [&'static str; N]) {
    let ys = rows.map(|id| {
        visual
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing row {id}"))
            .origin
            .y
    });
    assert!(
        ys.windows(2).all(|pair| pair[0] < pair[1]),
        "{rows:?} displayed out of order, y: {ys:?}"
    );
}

#[gpui_kit::test]
fn parent_rows_show_a_running_background_job_in_summary_mixed_and_live_rows(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    let parent = json!({"id":"q", "displayName":"quarry-gap", "agentType":"implement",
        "lifecycle":"running", "activity":"Contacted parent"});
    let job = json!({"id":"pyrun", "parentId":"q", "displayName":"Pyrun evaluation",
        "agentType":"background", "lifecycle":"running", "revision":1});
    let sibling = json!({"id":"other", "displayName":"other", "agentType":"implement",
        "lifecycle":"running", "activity":"Reading files"});
    let parent_live = json!({"id":"q", "displayName":"quarry-gap", "agentType":"implement",
        "lifecycle":"running", "revision":1, "lastActivity":{"description":"Contacted parent"}});
    let job_live = json!({"id":"pyrun", "parentId":"q", "displayName":"Pyrun evaluation",
        "agentType":"background", "lifecycle":"running", "revision":1});
    let sibling_live = json!({"id":"other", "displayName":"other", "agentType":"implement",
        "lifecycle":"running", "revision":1, "lastActivity":{"description":"Reading files"}});
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions[0].agents = [parent, job, sibling]
            .iter()
            .map(|agent| crate::agents::Agent::from_summary(agent).unwrap())
            .collect();
        cx.notify();
    });

    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert_selector(
        &mut visual,
        "thread-label:agent:0:s1:q:quarry-gap".into(),
        true,
    );
    assert_selector(
        &mut visual,
        "thread-detail:agent:0:s1:q:implement · Contacted parent".into(),
        false,
    );
    assert_selector(
        &mut visual,
        "thread-detail:agent:0:s1:q:running: Pyrun evaluation".into(),
        true,
    );
    assert_selector(
        &mut visual,
        "thread-detail:agent:0:s1:pyrun:running".into(),
        true,
    );
    assert_selector(
        &mut visual,
        "thread-detail:agent:0:s1:other:implement · Reading files".into(),
        true,
    );
    assert_rows_in_order(
        &mut visual,
        [
            "agent:0:s1:q",
            "agent:0:s1:other",
            "background-jobs:0:s1:1 background job",
            "agent:0:s1:pyrun",
        ],
    );

    chat.update(cx, |chat, cx| {
        chat.agents.update(&job_live);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert_selector(
        &mut visual,
        "thread-detail:agent:0:s1:q:running: Pyrun evaluation".into(),
        true,
    );
    assert_selector(
        &mut visual,
        "thread-label:live-agent:0:s1:pyrun:Pyrun evaluation".into(),
        true,
    );
    assert_rows_in_order(
        &mut visual,
        [
            "agent:0:s1:q",
            "agent:0:s1:other",
            "background-jobs:0:s1:1 background job",
            "live-agent:0:s1:pyrun",
        ],
    );

    chat.update(cx, |chat, cx| {
        chat.agents.load(&[parent_live, job_live, sibling_live]);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert_selector(
        &mut visual,
        "thread-label:live-agent:0:s1:q:quarry-gap".into(),
        true,
    );
    assert_selector(
        &mut visual,
        "thread-detail:live-agent:0:s1:q:implement · Contacted parent".into(),
        false,
    );
    assert_selector(
        &mut visual,
        "thread-detail:live-agent:0:s1:q:running: Pyrun evaluation".into(),
        true,
    );
    assert_selector(
        &mut visual,
        "thread-detail:live-agent:0:s1:other:implement · Reading files".into(),
        true,
    );
    assert_rows_in_order(
        &mut visual,
        [
            "live-agent:0:s1:q",
            "live-agent:0:s1:other",
            "background-jobs:0:s1:1 background job",
            "live-agent:0:s1:pyrun",
        ],
    );
}

#[gpui_kit::test]
fn running_background_job_stays_visible_below_a_long_parent_name(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    let job = json!({"id":"pyrun", "parentId":"q", "displayName":"Pyrun evaluation",
        "agentType":"background", "lifecycle":"running"});
    let set_parent = |chat: &mut crate::app::ChatView, name: String| {
        let parent = json!({"id":"q", "displayName":name, "agentType":"implement",
            "lifecycle":"running", "activity":"Contacted parent"});
        chat.hosts.list[0].sessions[0].agents = [parent, job.clone()]
            .iter()
            .map(|agent| crate::agents::Agent::from_summary(agent).unwrap())
            .collect();
    };
    chat.update(cx, |chat, cx| {
        set_parent(chat, "q".into());
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let short = visual
        .debug_bounds("thread-detail:agent:0:s1:q:running: Pyrun evaluation")
        .expect("short parent running status");

    let long_name = "quarry-gap-".repeat(20);
    chat.update(cx, |chat, cx| {
        set_parent(chat, long_name.clone());
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let row = visual.debug_bounds("agent:0:s1:q").expect("parent row");
    let label_selector = format!("thread-label:agent:0:s1:q:{long_name}");
    let label = visual
        .debug_bounds(label_selector.leak() as &'static str)
        .expect("long parent label");
    let long = visual
        .debug_bounds("thread-detail:agent:0:s1:q:running: Pyrun evaluation")
        .expect("long parent running status");

    assert_eq!(
        long, short,
        "the name's length does not move the second line"
    );
    assert_eq!(label.left(), long.left());
    assert!(label.bottom() <= long.top(), "the status is below the name");
    assert!(row.contains(&label.origin) && label.right() <= row.right());
    assert!(long.bottom() <= row.bottom() && long.right() <= row.right());
}

#[gpui_kit::test]
fn parent_running_background_job_ends_when_the_child_completes(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    let parent = json!({"id":"q", "displayName":"quarry-gap", "agentType":"implement",
        "lifecycle":"running", "activity":"Contacted parent"});
    let running = json!({"id":"pyrun", "parentId":"q", "displayName":"Pyrun evaluation",
        "agentType":"background", "lifecycle":"running", "revision":1,
        "createdAt":"2026-12-30T10:30:05.123Z"});
    let completed = json!({"id":"pyrun", "parentId":"q", "displayName":"Pyrun evaluation",
        "agentType":"background", "lifecycle":"completed", "revision":2});
    let set_summary = |chat: &mut crate::app::ChatView, job: &serde_json::Value| {
        chat.hosts.list[0].sessions[0].agents = [parent.clone(), job.clone()]
            .iter()
            .map(|agent| crate::agents::Agent::from_summary(agent).unwrap())
            .collect();
    };
    chat.update(cx, |chat, cx| {
        set_summary(chat, &running);
        assert!(chat.sidebar_has_job_timer());
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert_selector(
        &mut visual,
        "thread-detail:agent:0:s1:q:running: Pyrun evaluation".into(),
        true,
    );

    chat.update(cx, |chat, cx| {
        set_summary(chat, &completed);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert_selector(
        &mut visual,
        "thread-detail:agent:0:s1:q:running: Pyrun evaluation".into(),
        false,
    );
    assert_selector(
        &mut visual,
        "thread-detail:agent:0:s1:q:implement · Contacted parent".into(),
        true,
    );

    let parent_live = json!({"id":"q", "displayName":"quarry-gap", "agentType":"implement",
        "lifecycle":"running", "revision":1, "lastActivity":{"description":"Contacted parent"}});
    chat.update(cx, |chat, cx| {
        chat.agents.load(&[parent_live, running]);
        assert!(chat.sidebar_has_job_timer());
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert_selector(
        &mut visual,
        "thread-detail:live-agent:0:s1:q:running: Pyrun evaluation".into(),
        true,
    );

    chat.update(cx, |chat, cx| {
        chat.agents.update(&completed);
        assert!(!chat.sidebar_has_job_timer());
        cx.notify();
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert_selector(
        &mut visual,
        "thread-detail:live-agent:0:s1:q:running: Pyrun evaluation".into(),
        false,
    );
    assert_selector(
        &mut visual,
        "thread-detail:live-agent:0:s1:q:implement · Contacted parent".into(),
        true,
    );
    assert!(
        visual
            .debug_bounds("background-jobs:0:s1:1 background job")
            .is_none()
    );
}

#[gpui_kit::test]
fn a_session_row_tells_screen_readers_its_name_and_status(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::Role;
    let (window, chat) = open_chat(cx);
    let saved = json!({"sessionId":"s2", "cwd":"/p", "owner":"server", "status":"running",
        "attachment":"rpc", "runtimeInstanceId":"r2", "name":"Orchard", "model":"openai/gpt-5"});
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0]
            .sessions
            .push(SessionSummary::from_value(&saved).unwrap());
        cx.notify();
    });
    draw(cx, window);
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.update(|window, _| {
        let row = gpui_kit::base::test_support::find(window, &[], &"session:0:s2".into())
            .expect("the session row");
        assert_eq!(row.role(), Some(Role::ListBoxOption));
        assert_eq!(row.label(), Some("2  Orchard"));
        assert_eq!(row.selected(), Some(false));
        assert!(row.description().unwrap().starts_with("gpt-5"));
    });
}

#[gpui_kit::test]
fn the_inbox_row_stays_in_place_while_the_sidebar_scrolls(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    let (window, chat) = open_chat(cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_resize(gpui_kit::size(px(1200.), px(160.)));
    draw(cx, window);
    let inbox = visual.debug_bounds("sidebar-inbox").unwrap();
    let logins = visual.debug_bounds("sidebar-logins").unwrap();

    chat.update(cx, |chat, cx| {
        assert!(chat.sidebar.scroll.max_offset().y >= px(20.));
        chat.sidebar
            .scroll
            .set_offset(gpui_kit::point(px(0.), px(-20.)));
        cx.notify();
    });
    draw(cx, window);
    assert_eq!(visual.debug_bounds("sidebar-inbox").unwrap(), inbox);
    assert_eq!(
        visual.debug_bounds("sidebar-logins").unwrap().top(),
        logins.top() - px(20.)
    );
}

/// Next went to the same terminal session again and again.
#[gpui_kit::test]
fn next_goes_on_from_a_terminal_session(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::open_chat;
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        // Sessions of another account open no terminal here.
        let other = chat.hosts.add_account("allison@agent-server");
        let ix = chat.hosts.host_index(other, "agent-server");
        chat.hosts.list[ix].status = crate::server::Status::Online;
        let row = |id: &str, owner: &str| {
            let row = json!({"sessionId":id, "cwd":"/p", "status":"running", "owner":owner, "runtimeInstanceId":"r"});
            SessionSummary::from_value(&row).unwrap()
        };
        chat.hosts.list[ix].sessions = vec![row("last", "server"), row("terminal", "external")];
        let order: Vec<_> = super::running_sessions(&chat.hosts.list)
            .iter()
            .map(|(_, s)| s.session_id.clone())
            .collect();
        let at = order.iter().position(|id| id == "terminal").unwrap();
        let mut visited = Vec::new();
        for _ in 0..order.len() {
            chat.switch_running(super::super::sidebar::RunningTarget::Step(1), cx);
            let terminal = chat.session.stepped_to_terminal.as_ref();
            visited.push(match terminal {
                Some((_, id)) => id.clone(),
                None => chat.session.selected.as_ref().unwrap().session_id.clone(),
            });
        }
        visited.sort();
        let mut all = order.clone();
        all.sort();
        assert_eq!(visited, all, "{order:?}, terminal at {at}");
    });
}
