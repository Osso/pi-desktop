use super::timeline::Limit;
use crate::app::tests::{apply_frame, click, draw, open_chat};
use crate::app::{ChatView, View};
use crate::server::LimitUse;
use gpui_kit::{AnyWindowHandle, Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

fn requests(chat: &Entity<ChatView>, cx: &mut TestAppContext) -> Vec<Value> {
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    sent.into_iter()
        .filter(|frame| frame["type"] == "list_subscription_quotas")
        .collect()
}

fn open_page(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>, Value) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    requests(&chat, cx);
    click(cx, window, "sidebar-subscriptions");
    let [request]: [Value; 1] = requests(&chat, cx).try_into().unwrap();
    (window, chat, request)
}

fn shown(cx: &mut TestAppContext, window: AnyWindowHandle, selector: &'static str) -> bool {
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.debug_bounds(selector).is_some()
}

fn rows() -> Value {
    json!([
        {"provider": "claude", "name": "claude-0a1b2c3d-a@example.com.json", "priority": 1, "plan": "claude_team",
         "success": 1, "failed": 0, "state": "ready",
         "quota": {"weekly": {"used_percent": 44, "resets_at": "2026-12-31T16:00:00+00:00"},
                   "five_hour": {"used_percent": 100, "resets_at": null}}},
        {"provider": "codex", "name": "codex-0a1b2c3d-a@example.com-pro.json", "priority": 1, "plan": "self_serve",
         "success": 1, "failed": 0, "state": "ready",
         "quota": {"weekly": {"used_percent": 2.5, "resets_at": 1799021164}, "five_hour": null}},
        {"provider": "codex", "name": "other.json", "priority": 1, "success": 0, "failed": 0,
         "quota_error": "token expired"},
    ])
}

#[gpui_kit::test]
fn the_page_reads_from_the_hub_once_and_shows_each_login(cx: &mut TestAppContext) {
    let (window, chat, request) = open_page(cx);
    assert_eq!(request["hostId"], "agent-server");
    assert!(shown(cx, window, "subscription-usage"));
    // A read is slow: pressing Refresh again does not start a second one.
    click(cx, window, "subscriptions-refresh");
    assert!(requests(&chat, cx).is_empty());

    let reply = json!({"type": "response", "id": request["id"], "success": true, "data": rows()});
    apply_frame(&chat, cx, reply);
    assert!(shown(cx, window, "subscription-2"));
    chat.update(cx, |chat, _| {
        let hub = chat.hosts.primary_hub().unwrap();
        let (_, logins) = chat.hosts.list[hub].subscriptions.last.as_ref().unwrap();
        let [week, five_hours] = logins[0].limits.as_ref().unwrap();
        let iso = week.as_ref().unwrap().resets_at.unwrap();
        assert_eq!(iso.timestamp(), 1_798_732_800);
        let full = LimitUse {
            used_percent: 100.,
            resets_at: None,
        };
        assert_eq!(five_hours, &Some(full));
        let [week, five_hours] = logins[1].limits.as_ref().unwrap();
        let seconds = week.as_ref().unwrap().resets_at.unwrap();
        assert_eq!(seconds.timestamp(), 1_799_021_164);
        assert_eq!(five_hours, &None);
        assert_eq!(logins[2].limits, Err("token expired".into()));
        let labels: Vec<_> = logins.iter().map(super::login_label).collect();
        let label = |account: &str, detail: &str| (account.to_owned(), detail.to_owned());
        assert_eq!(labels[0], label("a@example.com", "Claude Team · 0a1b2c3d"));
        assert_eq!(
            labels[1],
            label("a@example.com-pro", "Codex · self serve · 0a1b2c3d")
        );
        assert_eq!(labels[2], label("other.json", "Codex"));
    });
}

#[gpui_kit::test]
fn a_failed_refresh_shows_its_error_and_keeps_the_last_reading(cx: &mut TestAppContext) {
    let (window, chat, request) = open_page(cx);
    let reply = json!({"type": "response", "id": request["id"], "success": true, "data": rows()});
    apply_frame(&chat, cx, reply);
    click(cx, window, "subscriptions-refresh");
    let [request]: [Value; 1] = requests(&chat, cx).try_into().unwrap();
    let error = json!({"code": "quota_unavailable", "message": "cliproxy timed out"});
    let reply = json!({"type": "response", "id": request["id"], "success": false, "error": error});
    apply_frame(&chat, cx, reply);
    assert!(shown(cx, window, "subscriptions-error"));
    assert!(shown(cx, window, "subscription-0"));
    // The page can be read again after a failure.
    click(cx, window, "subscriptions-refresh");
    assert_eq!(requests(&chat, cx).len(), 1);
}

fn timeline(chat: &Entity<ChatView>, cx: &mut TestAppContext) -> (Limit, i32) {
    chat.update(cx, |chat, _| match chat.view {
        View::Subscriptions(shown) => (shown.limit, shown.page),
        _ => panic!("the page is closed"),
    })
}

#[gpui_kit::test]
fn the_graph_turns_pages_and_changes_its_limit(cx: &mut TestAppContext) {
    let (window, chat, request) = open_page(cx);
    assert!(!shown(cx, window, "quota-windows"));
    let reply = json!({"type": "response", "id": request["id"], "success": true, "data": rows()});
    apply_frame(&chat, cx, reply);
    // A login that could not be read keeps its lane.
    assert!(shown(cx, window, "quota-lane-2"));
    click(cx, window, "timeline-next");
    click(cx, window, "timeline-next");
    assert_eq!(timeline(&chat, cx), (Limit::Week, 2));
    click(cx, window, "timeline-today");
    click(cx, window, "timeline-previous");
    assert_eq!(timeline(&chat, cx), (Limit::Week, -1));

    let mut visual = VisualTestContext::from_window(window, cx);
    let limits = visual.debug_bounds("timeline-limit").unwrap();
    let five_hours =
        limits.origin + gpui_kit::point(limits.size.width * 0.75, limits.size.height / 2.);
    visual.simulate_click(five_hours, Default::default());
    assert_eq!(timeline(&chat, cx), (Limit::FiveHours, 0));
    assert!(shown(cx, window, "quota-lane-2"));
}

#[gpui_kit::test]
fn a_text_longer_than_its_bar_moves_the_next_one(cx: &mut TestAppContext) {
    let (window, chat, request) = open_page(cx);
    let soon = chrono::Utc::now().timestamp() + 3600;
    let login = |state: &str| {
        let week = json!({"used_percent": 100, "resets_at": soon});
        json!({"provider": "claude", "name": "a.json", "state": state,
               "quota": {"weekly": week, "five_hour": null}})
    };
    let rows = [login("disabled"), login("quota blocked")];
    let reply = json!({"type": "response", "id": request["id"], "success": true, "data": rows});
    apply_frame(&chat, cx, reply);
    // The disabled login has neither a lane nor a row.
    assert!(!shown(cx, window, "quota-lane-1"));
    assert!(!shown(cx, window, "subscription-1"));

    let mut visual = VisualTestContext::from_window(window, cx);
    let mut bounds = |selector| visual.debug_bounds(selector).unwrap();
    let (current, next) = (bounds("quota-current-text-0"), bounds("quota-next-text-0"));
    // Without the text's push, the next one would start at the end of the bar.
    let track = bounds("quota-lane-0").right() - current.left();
    let shown_from = chrono::Local::now().date_naive() - chrono::Days::new(1);
    let shown_from = shown_from.and_hms_opt(0, 0, 0).unwrap();
    let shown_from = shown_from.and_local_timezone(chrono::Local).unwrap();
    let bar = track * ((soon - shown_from.timestamp()) as f32 / (14. * 86400.));
    assert!(current.size.width > bar);
    assert!(next.left() >= current.right());
}
