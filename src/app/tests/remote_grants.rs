use super::*;

fn open_capabilities(cx: &mut gpui_kit::VisualTestContext, row: &str) {
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    cx.update(|window, cx| window.right_click(row.to_owned(), cx));
    cx.run_until_parked();
    let center = cx.update(|window, _| {
        assert!(window.try_find_by_label("Local network").is_none());
        window.find_by_label("Capabilities").bounds().center()
    });
    cx.simulate_mouse_move(center, gpui_kit::MouseButton::Left, Default::default());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn session_popup_separates_settings_actions_and_moves(cx: &mut TestAppContext) {
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts = live_grant_hosts("s1");
        chat.session.selected = None;
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(1000.)));
    visual.update(|window, cx| window.right_click("session:1:s1", cx));
    visual.run_until_parked();
    visual.update(|window, _| {
        let y = |label: &'static str| window.find_by_label(label).bounds().center().y;
        let step = y("Unload") - y("Stop session");
        assert!(step > gpui_kit::px(0.));
        assert_eq!(y("Capabilities") - y("Rename"), step);
        let keep_open = y("Keep open (set on agent-server)");
        assert_eq!(keep_open - y("Capabilities"), step);
        assert!(y("Stop session") - keep_open > step);
        assert_eq!(y("Delete") - y("Unload"), step * 3.);
        assert!(y("Move to machine…") - y("Delete") > step);
    });
}

#[gpui_kit::test]
fn session_flags_show_deployments_in_primary_row_popup(cx: &mut TestAppContext) {
    use gpui_kit::test::TestQueryExt as _;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts = live_grant_hosts("s1");
        chat.hosts.accounts[0].hub_host_id = Some("agent-server".into());
        chat.hosts.accounts[0].status = crate::server::Status::Online;
        chat.hosts.list[1].sessions[0] = crate::server::SessionSummary::from_value(&json!({
            "sessionId":"s1", "projectId":"beta", "cwd":"/tmp", "owner":"server",
            "runtimeInstanceId":"fixture", "deployEligible":true, "status":"running"
        }))
        .unwrap();
        chat.session.selected = None;
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(1000.)));
    open_capabilities(&mut visual, "session:1:s1");
    visual.update(|window, _| {
        window.find_by_label("Local network");
        window.find_by_label("Allow deployments");
        let item = window.find_by_label("Allow journal access").bounds();
        assert!(item.size.height > gpui_kit::px(0.));
        assert!(item.bottom() <= window.viewport_size().height);
    });
}

#[gpui_kit::test]
#[ignore = "requires a disposable running agent-server session and the local Pi server"]
async fn live_session_menu_grants_and_revokes_remote_execution(cx: &mut TestAppContext) {
    use crate::remote_grants::{self, Change};
    use gpui_kit::VisualTestContext;

    let session_id = std::env::var("PI_DESKTOP_LIVE_GRANT_SESSION")
        .expect("set PI_DESKTOP_LIVE_GRANT_SESSION to a disposable running agent-server session");
    assert!(
        !session_id.trim().is_empty(),
        "the session ID must not be empty"
    );
    let executor = cx.executor();
    executor.allow_parking(); // The stdio connection wakes GPUI from a real reader thread.
    let read_grant = || async {
        remote_grants::fetch_list(&executor)
            .await
            .expect("list grants on the real local Pi server")
            .change_for("agent-server", &session_id)
    };
    assert_eq!(
        read_grant().await,
        Change::Grant,
        "fixture starts without a grant"
    );

    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.hosts = live_grant_hosts(&session_id);
        chat.session.selected = None;
        cx.notify();
    });
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(800.)));

    let row = format!("session:1:{session_id}");
    // The item toggles: the first click grants, the second revokes.
    let label = "Tools and sub-agents on aso";
    for next_action in [Change::Revoke, Change::Grant] {
        click_live_grant_item(&mut cx, window, &row, label).await;
        assert_eq!(read_grant().await, next_action, "after clicking {label:?}");
        println!(
            "{label}: local grant {}",
            if next_action == Change::Revoke {
                "present"
            } else {
                "absent"
            }
        );
    }
}

fn live_grant_hosts(session_id: &str) -> Hosts {
    use crate::server::{Host, SessionSummary, Status};

    let mut hosts = Hosts::new("agent-server", "aso");
    let mut local = Host::new("aso".into(), true);
    local.status = Status::Online;
    let mut remote = Host::new("agent-server".into(), false);
    remote.status = Status::Online;
    let session = json!({"sessionId": session_id, "name": "grant-menu-e2e", "cwd": "/tmp",
            "status": "running", "owner": "server", "runtimeInstanceId": "live-fixture"});
    remote
        .sessions
        .push(SessionSummary::from_value(&session).unwrap());
    hosts.list = vec![local, remote];
    hosts
}

async fn click_live_grant_item(
    cx: &mut gpui_kit::VisualTestContext,
    window: AnyWindowHandle,
    row: &str,
    label: &str,
) {
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::{TestAppContextExt as _, TestQueryExt as _};
    use std::time::Duration;

    const UI_TIMEOUT: Duration = Duration::from_secs(12);
    open_capabilities(cx, row);
    cx.wait_for(window, UI_TIMEOUT, |window, _| {
        window.try_find_by_label(label).is_some()
    })
    .await;
    let (center, before) = cx.update(|window, cx| {
        (
            window.find_by_label(label).bounds().center(),
            window.notifications(cx),
        )
    });
    cx.simulate_click(center, Default::default());
    // The menu reports completion after the write RPC finishes. Read the
    // server separately so a failure notice cannot make the test pass.
    cx.wait_for(window, UI_TIMEOUT, |window, cx| {
        window
            .notifications(cx)
            .iter()
            .any(|notice| !before.contains(notice))
    })
    .await;
}
