use super::ChatView;
use super::questions_panel::step_option;
use super::{hosts, picker, questions_panel, sessions_view};
use crate::server::Hosts;
use futures::FutureExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, Render, TestAppContext, VisualTestContext,
    Window, WindowOptions,
};
use serde_json::{Value, json};

pub(super) fn ok(id: &Value, command: &str, data: Value) -> Value {
    json!({"type": "response", "id": id, "command": command, "success": true, "data": data})
}

pub(super) fn reply_to_detach(
    chat: &mut ChatView,
    request: &Value,
    detached: bool,
    cx: &mut gpui_kit::Context<ChatView>,
) {
    let envelope = json!({"type":"response", "command":"session_rpc", "id":request["id"],
        "success":true, "data":{"response":{"type":"response", "command":"detach_running_tool",
        "id":request["command"]["id"], "success":true, "data":{"detached":detached}}}});
    for event in chat.hosts.receive(0, envelope) {
        chat.on_hub_event(0, event, cx);
    }
}

pub(super) fn build_child_history_reply(id: &Value, text: &str) -> Value {
    let message = json!({"role":"assistant","content":[{"type":"text","text":text}]});
    json!({"type":"response","command":"get_agent_messages","id":id,"success":true,"data":{"messages":[message]}})
}

pub(super) fn build_attach_reply(id: &Value, runtime: &str, snapshot: Value) -> Value {
    ok(
        id,
        "attach_session",
        json!({"mode":"control", "runtimeInstanceId":runtime, "firstSequence":0, "snapshot":snapshot}),
    )
}

/// The hub agent-server online, its running session s1 attached.
fn attached_hub() -> Hosts {
    let mut hosts = Hosts::new("agent-server", "elsewhere");
    hosts.connected(0);
    let hello = hosts.take_outbox(0).remove(0);
    let hello_data = json!({"version": 1, "hostId": "agent-server"});
    hosts.receive(0, ok(&hello["id"], "hello", hello_data));
    let lists = hosts.take_outbox(0);
    let machines = json!({"machines": [{"hostId": "agent-server", "status": "online"}]});
    hosts.receive(0, ok(&lists[0]["id"], "list_machines", machines));
    let discovery = hosts.take_outbox(0).remove(0);
    hosts.receive(
        0,
        ok(
            &discovery["id"],
            "list_device_requests",
            json!({"requests": []}),
        ),
    );
    let session = json!({"sessionId": "s1", "name": null, "cwd": "/p", "status": "running",
            "owner": "server", "attachment": "rpc", "runtimeInstanceId": "r1",
            "lastActiveAt": "2026-11-28T10:00:00.000Z"});
    let sessions = json!({"sessions": [session.clone()], "revision": 1});
    hosts.receive(0, ok(&lists[1]["id"], "list_sessions", sessions));
    hosts.attach(0, "s1").unwrap();
    let attach = hosts.take_outbox(0).remove(0);
    let attached = json!({"session": session, "runtimeInstanceId": "r1", "firstSequence": 0,
            "mode": "control"});
    hosts.receive(0, ok(&attach["id"], "attach_session", attached));
    hosts.take_outbox(0);
    hosts
}

pub(super) fn open_test_window<V: Render>(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> (AnyWindowHandle, Entity<V>) {
    let opening = cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_widgets::input::bind_keys(cx);
        super::shortcuts::bind_defaults(cx);
        gpui_kit::open_window(WindowOptions::default(), cx, build)
    });
    cx.run_until_parked();
    opening
        .now_or_never()
        .expect("test window opening task finished")
        .expect("open test window")
}

/// The chat window with session s1 of [`attached_hub`] open and loaded.
pub(super) fn open_chat(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>) {
    open_test_window(cx, |window, cx| {
        cx.new(|cx| {
            let mut chat = ChatView::without_hub(None, window, cx);
            chat.hosts = attached_hub();
            chat.session.selected = Some(super::hosts::Selected {
                host: 0,
                session_id: "s1".into(),
            });
            chat
        })
    })
}

pub(super) fn draw(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
}

pub(super) fn apply_frame(chat: &Entity<ChatView>, cx: &mut TestAppContext, frame: Value) {
    chat.update(cx, |chat, cx| {
        for event in chat.hosts.receive(0, frame) {
            chat.on_hub_event(0, event, cx);
        }
        cx.notify();
    });
}

pub(super) fn click(cx: &mut TestAppContext, window: AnyWindowHandle, selector: &'static str) {
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let bounds = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    visual.simulate_click(bounds.center(), Default::default());
}

/// Press at `at` on the drawn frame, apply `change`, then release in the
/// same update: no repaint between them, as when the release arrives
/// before the next frame. (Test mode redraws a dirty window after every
/// update, so a change in a separate update never leaves a stale frame.)
pub(super) fn click_before_repaint(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    chat: &Entity<ChatView>,
    at: gpui_kit::Point<gpui_kit::Pixels>,
    change: impl FnOnce(&mut ChatView, &mut gpui_kit::Context<ChatView>),
) {
    let button = gpui_kit::MouseButton::Left;
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_mouse_down(at, button, Default::default());
    visual
        .update_window(window, |_, window, cx| {
            chat.update(cx, change);
            let up = gpui_kit::MouseUpEvent {
                position: at,
                button,
                modifiers: Default::default(),
                click_count: 1,
            };
            window.dispatch_event(gpui_kit::PlatformInput::MouseUp(up), cx);
        })
        .unwrap();
}

mod child_activity;
mod navigation;
mod project_link;
pub(super) mod questions;
mod reconnect;
mod remote_grants;
mod startup_attach;
mod submission;
mod transcript;
mod unsent_answers;
