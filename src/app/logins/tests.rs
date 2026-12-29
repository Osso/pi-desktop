use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

use crate::transcript::Row;

use super::ChatView;
use crate::app::tests::{apply_frame, click, draw, open_chat};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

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

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn authorize_url(port: u16) -> String {
    let redirect = format!("http%3A%2F%2Flocalhost%3A{port}%2Fcallback");
    format!("https://example.com/authorize?redirect_uri={redirect}&state=xyz")
}

fn start_callback_login(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    chat: &Entity<ChatView>,
    port: u16,
) {
    click(cx, window, "login-start-0-claude");
    let start = only_request(chat, cx, "start_login");
    reply(
        chat,
        cx,
        &start,
        json!({"loginId":"attempt-42","url":authorize_url(port),"instructions":"Authorize in your browser"}),
    );
}

fn http_get(port: u16, target: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        stream,
        "GET {target} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn connection_refused(port: u16) -> bool {
    for _ in 0..40 {
        match TcpStream::connect(("127.0.0.1", port)) {
            Err(_) => return true,
            Ok(_) => std::thread::sleep(Duration::from_millis(25)),
        }
    }
    false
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
fn failed_prompt_with_login_required_opens_logins(cx: &mut TestAppContext) {
    let inventory = json!({"logins":[
        {"id":"anthropic","name":"Anthropic subscription","loggedIn":false,"expires":null},
        {"id":"claude","name":"Claude subscription","loggedIn":false,"expires":null}
    ]});
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    let sent = chat.update(cx, |chat, cx| {
        chat.notice("Log in with anthropic to continue".into(), true, cx);
        chat.apply_rpc(
            json!({"type":"response", "command":"prompt", "success":false,
                "error":"Login required", "loginRequired":{"provider":"anthropic"}}),
            cx,
        );
        chat.hosts.take_outbox(0)
    });
    chat.read_with(cx, |chat, _| {
        assert!(chat.logins_shown(), "failed prompt must open Logins");
        assert_eq!(
            chat.logins.focus,
            Some((0, "anthropic".to_owned())),
            "prompt failure must select its provider on the session host"
        );
        assert!(
            chat.session.main.rows().iter().any(|row| matches!(
                row, Row::Notice { text, error: true } if text == "prompt failed: Login required"
            )),
            "the prompt error must stay in the transcript",
        );
    });
    let list = sent
        .into_iter()
        .find(|frame| frame["type"] == "list_logins")
        .expect("Logins opens with list_logins");
    assert_eq!(list["hostId"], "agent-server");
    reply(&chat, cx, &list, inventory);
    assert!(visible(cx, window, "login-focused-0-anthropic"));
    assert!(!visible(cx, window, "login-focused-0-claude"));
    assert!(visible(
        cx,
        window,
        "login-status-0-anthropic-Not logged in"
    ));
    assert!(
        visible(cx, window, "login-status-0-claude-Not logged in"),
        "non-focused row renders without the highlight"
    );
}

#[gpui_kit::test]
fn live_message_end_with_login_required_opens_logins(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.apply_rpc(
            json!({"type":"message_end",
                "message":{"role":"assistant", "stopReason":"error",
                    "errorMessage":"Login required", "content":[]},
                "loginRequired":{"provider":"openai-codex"}}),
            cx,
        );
    });
    chat.read_with(cx, |chat, _| {
        assert!(chat.logins_shown());
        assert_eq!(chat.logins.focus, Some((0, "openai-codex".to_owned())));
        assert!(chat.session.main.rows().iter().any(|row| matches!(
            row, Row::Notice { text, error: true } if text == "Login required"
        )));
    });
    assert!(visible(cx, window, "logins"));
}

#[gpui_kit::test]
fn failed_turn_frames_without_login_required_do_not_open_logins(cx: &mut TestAppContext) {
    for frame in [
        json!({"type":"message_end","message":{"role":"assistant",
            "stopReason":"error","errorMessage":"Boom","content":[]}}),
        json!({"type":"response","command":"prompt","success":false,"error":"Boom"}),
    ] {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.apply_rpc(frame, cx);
        });
        chat.read_with(cx, |chat, _| {
            assert!(!chat.logins_shown());
            assert_eq!(chat.logins.focus, None);
        });
    }
}

#[gpui_kit::test]
fn background_session_login_failure_does_not_open_logins(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let aso = json!({"type":"machine_updated","machine":{"hostId":"aso","status":"online"}});
        for event in chat.hosts.receive(0, aso) {
            chat.on_hub_event(0, event, cx);
        }
        chat.hosts.take_outbox(0);
        let frame = json!({"type":"session_event", "sessionId":"s2",
            "runtimeInstanceId":"r2", "sequence":1,
            "event":{"type":"message_end",
                "message":{"role":"assistant", "stopReason":"error",
                    "errorMessage":"Login required", "content":[]},
                "loginRequired":{"provider":"anthropic"}}});
        let mut tagged = frame;
        tagged["hostId"] = json!("aso");
        let routed: Vec<_> = chat.hosts.receive(0, tagged).into_iter().collect();
        assert!(
            routed.is_empty(),
            "background frame must not route to the open session: {routed:?}"
        );
    });
    chat.read_with(cx, |chat, _| {
        assert!(!chat.logins_shown(), "background session must not redirect");
        assert_eq!(chat.logins.focus, None);
    });
    assert!(!visible(cx, window, "logins"));
}

#[gpui_kit::test]
fn history_replay_with_login_required_does_not_open_logins(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let history = json!({"messages":[
        {"role":"assistant", "timestamp":1000, "stopReason":"error",
            "errorMessage":"Login required", "content":[],
            "loginRequired":{"provider":"anthropic"}}
    ]});
    chat.update(cx, |chat, cx| {
        let splices = chat.session.main.load_attach_history(&history);
        chat.sync_rows(splices, cx);
    });
    chat.read_with(cx, |chat, _| {
        assert!(!chat.logins_shown(), "history replay must not redirect");
        assert_eq!(chat.logins.focus, None);
        assert!(chat.session.main.rows().iter().any(|row| matches!(
            row, Row::Notice { text, error: true } if text == "Login required"
        )));
    });
    assert!(!visible(cx, window, "logins"));
}

#[gpui_kit::test]
fn child_view_login_failure_does_not_open_logins(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents
            .load(&[json!({"id":"helper", "lifecycle":"running", "agentType":"implement"})]);
        chat.select_agent(Some("helper".into()), cx);
        chat.apply_rpc(
            json!({"type":"message_end",
                "message":{"role":"assistant", "stopReason":"error",
                    "errorMessage":"Login required", "content":[]},
                "loginRequired":{"provider":"anthropic"}}),
            cx,
        );
    });
    chat.read_with(cx, |chat, _| {
        assert!(!chat.logins_shown(), "a child view must not redirect");
        assert_eq!(chat.logins.focus, None);
    });
}

#[gpui_kit::test]
fn login_callback_captures_browser_redirect(cx: &mut TestAppContext) {
    let port = free_port();
    let (window, chat) = open_page(cx);
    start_callback_login(cx, window, &chat, port);
    assert!(visible(cx, window, "login-waiting-0-claude"));
    assert!(!visible(cx, window, "login-code-0-claude"));
    let response = http_get(port, "/callback?code=abc&state=xyz");
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("Login complete"), "{response}");
    drain_login_callbacks(cx, &chat);
    let finish = only_request(&chat, cx, "finish_login");
    assert_eq!(finish["loginId"], "attempt-42");
    assert_eq!(
        finish["code"],
        format!("http://localhost:{port}/callback?code=abc&state=xyz")
    );
}

fn drain_login_callbacks(cx: &mut TestAppContext, chat: &Entity<ChatView>) {
    for _ in 0..20 {
        cx.background_executor
            .advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        let done = chat.read_with(cx, |chat, _| {
            chat.logins
                .panels
                .values()
                .all(|panel| panel.callback.is_none())
        });
        if done {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("callback was not drained");
}

#[gpui_kit::test]
fn login_callback_rejects_request_without_code(cx: &mut TestAppContext) {
    let port = free_port();
    let (window, chat) = open_page(cx);
    start_callback_login(cx, window, &chat, port);
    let response = http_get(port, "/callback");
    assert!(response.starts_with("HTTP/1.1 400"), "{response}");
    cx.run_until_parked();
    assert!(sent(&chat, cx).is_empty());
    assert!(visible(cx, window, "login-waiting-0-claude"));
}

#[gpui_kit::test]
fn login_falls_back_to_paste_when_port_is_bound(cx: &mut TestAppContext) {
    let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    let (window, chat) = open_page(cx);
    start_callback_login(cx, window, &chat, port);
    assert!(visible(cx, window, "login-code-0-claude"));
    chat.read_with(cx, |chat, _| {
        let panel = &chat.logins.panels[&(0, "claude".to_owned())];
        let error = panel.error.as_deref().unwrap();
        assert!(
            error.starts_with(&format!("Could not listen on localhost:{port}: ")),
            "{error}"
        );
        assert!(error.contains("paste the code instead"), "{error}");
    });
    drop(held);
}

#[gpui_kit::test]
fn login_cancel_closes_callback_listener(cx: &mut TestAppContext) {
    let port = free_port();
    let (window, chat) = open_page(cx);
    start_callback_login(cx, window, &chat, port);
    assert!(visible(cx, window, "login-waiting-0-claude"));
    click(cx, window, "login-cancel-0-claude");
    let cancel = only_request(&chat, cx, "cancel_login");
    assert_eq!(cancel["loginId"], "attempt-42");
    assert!(connection_refused(port));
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
    let input = chat.read_with(cx, |chat, _| {
        chat.logins.panels[&key].input.clone().unwrap()
    });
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

#[gpui_kit::test]
fn a_login_reply_after_the_page_closed_opens_no_browser(cx: &mut TestAppContext) {
    let port = free_port();
    let (window, chat) = open_page(cx);
    click(cx, window, "login-start-0-claude");
    let start = only_request(&chat, cx, "start_login");
    chat.update(cx, |chat, cx| chat.toggle_logins(cx));
    let flow = json!({"loginId":"attempt-42","url":authorize_url(port),"instructions":"Authorize"});
    reply(&chat, cx, &start, flow);
    assert_eq!(cx.opened_url(), None);
    assert!(connection_refused(port));
    // The started login waits on the page with its link.
    click(cx, window, "sidebar-logins");
    assert!(visible(cx, window, "login-code-0-claude"));
}

/// Each finished login left a task that woke the window 20 times a second.
#[gpui_kit::test]
fn a_finished_login_leaves_no_task_that_polls(cx: &mut TestAppContext) {
    let port = free_port();
    let (window, chat) = open_page(cx);
    start_callback_login(cx, window, &chat, port);
    chat.update(cx, |chat, _| {
        let key = (0, "claude".to_owned());
        assert!(chat.logins.panels[&key].callback.is_some());
        chat.logins.panels.get_mut(&key).unwrap().callback = None;
    });
    let waiting = chat.update(cx, |chat, cx| chat.poll_login_callback(0, "claude", cx));
    assert!(!waiting);
}
