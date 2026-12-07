use super::ChatView;
use crate::app::tests::{draw, open_chat};
use gpui_kit::{
    AnyWindowHandle, Entity, MouseButton, TestAppContext, VisualTestContext, point, px,
};
use serde_json::{Value, json};

macro_rules! fingerprint {
    () => {
        "SHA256:5tTbVrX6cyfpA6dMYlJVLS2vTO8UhkEdmiPYCu5U0PE"
    };
}
const FINGERPRINT: &str = fingerprint!();
const APPROVE: &str = concat!("approve-1-", fingerprint!());
const DENY: &str = concat!("deny-1-", fingerprint!());

fn device_event(requests: Vec<Value>) -> Value {
    json!({"type":"device_requests_updated", "hostId":"aso", "requests":requests})
}

fn apply_frame(chat: &Entity<ChatView>, cx: &mut TestAppContext, frame: Value) {
    chat.update(cx, |chat, cx| {
        for event in chat.hosts.receive(0, frame) {
            chat.on_hub_event(0, event, cx);
        }
        cx.notify();
    });
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, selector: &'static str) {
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let bounds = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    visual.simulate_click(bounds.center(), Default::default());
}

fn copy_fingerprint(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let text = visual
        .debug_bounds("device-fingerprint")
        .expect("fingerprint");
    let start = point(text.left() + px(1.), text.center().y);
    let end = point(text.right() - px(1.), text.center().y);
    visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
    visual.run_until_parked();
    visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
    visual.run_until_parked();
    visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
    visual.run_until_parked();
    assert_eq!(
        visual.update(gpui_kit::base::TextSelection::selected_text),
        FINGERPRINT,
        "fingerprint bounds: {text:?}"
    );
    visual.simulate_keystrokes("secondary-c");
    visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

#[gpui_kit::test]
fn access_requests_buttons_target_the_spoke_and_wait_for_server_updates(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    apply_frame(
        &chat,
        cx,
        json!({"type":"machine_updated", "machine":{"hostId":"aso", "status":"online"}}),
    );
    chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let request = json!({"fingerprint":FINGERPRINT, "key":"cHVibGljLWtleQ==", "device":"Pixel 9", "sourceIp":"10.8.0.12",
        "firstSeen":"2026-12-07T10:00:00Z", "lastSeen":"2026-12-07T10:02:00Z"});
    apply_frame(&chat, cx, device_event(vec![request]));
    assert_eq!(chat.read_with(cx, |chat, _| chat.access_request_count()), 1);
    click(cx, window, "sidebar-access-requests");
    assert_eq!(copy_fingerprint(cx, window).as_deref(), Some(FINGERPRINT));

    click(cx, window, APPROVE);
    click(cx, window, APPROVE);
    let [sent]: [Value; 1] = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .try_into()
        .unwrap();
    assert_eq!(
        sent,
        json!({"id":sent["id"], "type":"approve_device", "hostId":"aso", "fingerprint":FINGERPRINT})
    );
    assert_eq!(chat.read_with(cx, |chat, _| chat.access_request_count()), 1);
    apply_frame(
        &chat,
        cx,
        json!({"type":"response", "id":sent["id"], "success":false,
        "error":{"code":"not_found", "message":"Request expired"}}),
    );
    chat.read_with(cx, |chat, _| {
        let error = "Could not approve the request on aso: Request expired (not_found)";
        assert_eq!(chat.access_request_error.as_deref(), Some(error));
        assert!(chat.shown().rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:true } if text == error)));
    });

    click(cx, window, DENY);
    let [sent]: [Value; 1] = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .try_into()
        .unwrap();
    assert_eq!(
        sent,
        json!({"id":sent["id"], "type":"deny_device", "hostId":"aso", "fingerprint":FINGERPRINT})
    );
    apply_frame(
        &chat,
        cx,
        json!({"type":"response", "id":sent["id"], "success":true, "data":{}}),
    );
    assert_eq!(chat.read_with(cx, |chat, _| chat.access_request_count()), 1);
    apply_frame(&chat, cx, device_event(vec![]));
    assert_eq!(chat.read_with(cx, |chat, _| chat.access_request_count()), 0);
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds(APPROVE).is_none());
}
