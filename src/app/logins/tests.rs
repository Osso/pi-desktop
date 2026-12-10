use super::ChatView;
use crate::app::tests::{draw, open_chat};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

fn apply_frame(chat: &Entity<ChatView>, cx: &mut TestAppContext, frame: Value) {
    chat.update(cx, |chat, cx| {
        for event in chat.hosts.receive(0, frame) {
            chat.on_hub_event(0, event, cx);
        }
        cx.notify();
    });
}

fn sent(chat: &Entity<ChatView>, cx: &mut TestAppContext) -> Vec<Value> {
    chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
}

fn only_request(chat: &Entity<ChatView>, cx: &mut TestAppContext, kind: &str) -> Value {
    let [request]: [Value; 1] = sent(chat, cx).try_into().unwrap();
    assert_eq!(request["type"], kind);
    request
}

fn reply(chat: &Entity<ChatView>, cx: &mut TestAppContext, request: &Value, data: Value) {
    apply_frame(
        chat,
        cx,
        json!({"type":"response", "id":request["id"], "success":true,"data":data}),
    );
}

fn fail(
    chat: &Entity<ChatView>,
    cx: &mut TestAppContext,
    request: &Value,
    code: &str,
    message: &str,
) {
    apply_frame(
        chat,
        cx,
        json!({"type":"response", "id":request["id"], "success":false,"error":{"code":code,"message":message}}),
    );
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, selector: &'static str) {
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let bounds = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    visual.simulate_click(bounds.center(), Default::default());
}

fn visible(cx: &mut TestAppContext, window: AnyWindowHandle, selector: &'static str) -> bool {
    draw(cx, window);
    VisualTestContext::from_window(window, cx)
        .debug_bounds(selector)
        .is_some()
}

fn inventory() -> Value {
    json!({"logins":[
        {"id":"claude","name":"Claude subscription","loggedIn":false,"expires":null},
        {"id":"codex","name":"Codex subscription","loggedIn":true,"expires":4102444800000i64},
        {"id":"expired","name":"Expired subscription","loggedIn":true,"expires":1000}
    ]})
}

fn open_page(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    click(cx, window, "sidebar-logins");
    let list = only_request(&chat, cx, "list_logins");
    reply(&chat, cx, &list, inventory());
    (window, chat)
}

#[gpui_kit::test]
fn composer_login_and_logout_open_page_without_session_rpc(cx: &mut TestAppContext) {
    for command in ["/login", "/logout"] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| chat.links.clear());
        draw(cx, window);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.input
                    .update(cx, |input, cx| input.set_value(command, window, cx));
                chat.submit(window, cx);
            })
        })
        .unwrap();
        assert!(visible(cx, window, "logins"));
        let list = only_request(&chat, cx, "list_logins");
        assert_eq!(list["hostId"], "agent-server");
        chat.read_with(cx, |chat, _| assert!(chat.session.main.rows().is_empty()));
    }
}

#[gpui_kit::test]
fn logins_status_and_unavailable_are_per_machine(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    apply_frame(
        &chat,
        cx,
        json!({"type":"machine_updated","machine":{"hostId":"aso","status":"online"}}),
    );
    sent(&chat, cx); // unrelated access request discovery
    click(cx, window, "sidebar-logins");
    let requests = sent(&chat, cx);
    assert_eq!(requests.len(), 2);
    for request in requests {
        assert_eq!(request["type"], "list_logins");
        if request["hostId"] == "agent-server" {
            reply(&chat, cx, &request, inventory());
        } else {
            assert_eq!(request["hostId"], "aso");
            fail(&chat, cx, &request, "unknown_command", "Unknown command");
        }
    }
    assert!(visible(cx, window, "login-status-0-claude-Not logged in"));
    assert!(visible(
        cx,
        window,
        "login-status-0-codex-Logged in · expires 2100-01-01 00:00 UTC"
    ));
    assert!(visible(cx, window, "login-status-0-expired-Expired"));
    assert!(visible(cx, window, "logins-unavailable-1"));
    chat.read_with(cx, |chat, _| assert!(chat.session.main.rows().is_empty()));
}

#[gpui_kit::test]
fn login_code_round_trip_preserves_input_on_rejection_and_refreshes_on_success(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_page(cx);
    click(cx, window, "login-start-0-claude");
    let start = only_request(&chat, cx, "start_login");
    assert_eq!(start["provider"], "claude");
    assert_eq!(start["hostId"], "agent-server");
    reply(
        &chat,
        cx,
        &start,
        json!({"loginId":"attempt-42","url":"https://example.com/authorize","instructions":"Authorize in your browser"}),
    );
    assert!(visible(cx, window, "login-code-0-claude"));
    let key = (0, "claude".into());
    let input = chat.read_with(cx, |chat, _| chat.login_panels[&key].input.clone().unwrap());
    cx.update_window(window, |_, window, cx| {
        input.update(cx, |input, cx| {
            input.set_value("https://example.com/redirect?code=a42", window, cx)
        });
    })
    .unwrap();
    click(cx, window, "login-submit-0-claude");
    let finish = only_request(&chat, cx, "finish_login");
    assert_eq!(finish["loginId"], "attempt-42");
    assert_eq!(finish["code"], "https://example.com/redirect?code=a42");
    fail(&chat, cx, &finish, "login_failed", "Invalid code");
    assert!(visible(
        cx,
        window,
        "login-error-0-claude-Invalid code (login_failed)"
    ));
    assert!(visible(cx, window, "login-code-0-claude"));
    input.read_with(cx, |input, _| {
        assert_eq!(input.value(), "https://example.com/redirect?code=a42")
    });
    click(cx, window, "login-submit-0-claude");
    let retry = only_request(&chat, cx, "finish_login");
    reply(
        &chat,
        cx,
        &retry,
        json!({"id":"claude","loggedIn":true,"expires":null}),
    );
    let refresh = only_request(&chat, cx, "list_logins");
    reply(
        &chat,
        cx,
        &refresh,
        json!({"logins":[{"id":"claude","name":"Claude subscription","loggedIn":true,"expires":null}]}),
    );
    assert!(visible(cx, window, "login-status-0-claude-Logged in"));
    assert!(!visible(cx, window, "login-code-0-claude"));
}

#[gpui_kit::test]
fn logout_confirmation_and_login_device_flow(cx: &mut TestAppContext) {
    let (window, chat) = open_page(cx);
    click(cx, window, "login-logout-0-codex");
    assert!(sent(&chat, cx).is_empty());
    click(cx, window, "login-cancel-logout-0-codex");
    assert!(sent(&chat, cx).is_empty());
    click(cx, window, "login-logout-0-codex");
    click(cx, window, "login-confirm-logout-0-codex");
    let logout = only_request(&chat, cx, "logout");
    assert_eq!(logout["provider"], "codex");
    reply(&chat, cx, &logout, json!({"id":"codex","loggedIn":false}));
    let refresh = only_request(&chat, cx, "list_logins");
    reply(&chat, cx, &refresh, inventory());
    click(cx, window, "login-start-0-claude");
    let start = only_request(&chat, cx, "start_login");
    reply(
        &chat,
        cx,
        &start,
        json!({"loginId":"device-1","userCode":"XYZ-ABC","verificationUri":"https://example.com/device"}),
    );
    assert!(visible(cx, window, "login-done-0-claude"));
    assert!(!visible(cx, window, "login-code-0-claude"));
    click(cx, window, "login-cancel-0-claude");
    let cancel = only_request(&chat, cx, "cancel_login");
    assert_eq!(cancel["loginId"], "device-1");
    reply(&chat, cx, &cancel, json!({}));
    let refresh = only_request(&chat, cx, "list_logins");
    reply(&chat, cx, &refresh, inventory());
    click(cx, window, "login-start-0-claude");
    let start = only_request(&chat, cx, "start_login");
    reply(
        &chat,
        cx,
        &start,
        json!({"loginId":"device-2","userCode":"XYZ-DEF","verificationUri":"https://example.com/device"}),
    );
    click(cx, window, "login-done-0-claude");
    only_request(&chat, cx, "list_logins");
}
