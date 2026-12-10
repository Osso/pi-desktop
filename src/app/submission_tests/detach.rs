//! Tool detachment and Ctrl+B confirmation.

use super::*;

#[gpui_kit::test]
fn an_automatic_detach_reply_does_not_consume_the_ctrl_b_confirmation(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update(super::picker::bind_keys);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.session.main.set_running(true);
    });
    submit_text(cx, window, &chat, "check progress");
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-b");
    chat.update(cx, |chat, cx| {
        let frames = chat.hosts.take_outbox(0);
        let requests: Vec<_> = frames.iter().filter(|f| f["command"]["type"] == "detach_running_tool").collect();
        assert_eq!(requests.len(), 2);
        chat.select_agent(Some("helper".into()), cx);
        for (request, detached) in requests.into_iter().zip([false, true]) {
            let reply = json!({"type":"response","id":request["id"],"command":"session_rpc","success":true,
                "data":{"response":{"type":"response","id":request["command"]["id"],"command":"detach_running_tool",
                                    "success":true,"data":{"detached":detached}}}});
            for event in chat.hosts.receive(0, reply) { chat.on_hub_event(0, event, cx); }
            let notices = chat.session.main.rows().iter().filter(|row| matches!(row, crate::transcript::Row::Notice { text, error:false } if text == "Detached tool to background job")).count();
            assert_eq!(notices, usize::from(detached));
            assert!(!chat.shown().rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, .. } if text.contains("Detached tool"))));
        }
    });
}

#[gpui_kit::test]
fn ctrl_b_in_a_child_transcript_never_detaches_the_parent_tool(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update(super::picker::bind_keys);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.session.main.set_running(true);
        chat.select_agent(Some("helper".into()), cx);
        chat.hosts.take_outbox(0);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-b");
    chat.update(cx, |chat, _| {
        assert!(
            !chat
                .hosts
                .take_outbox(0)
                .iter()
                .any(|frame| frame["command"]["type"] == "detach_running_tool")
        )
    });
}

#[gpui_kit::test]
fn ctrl_b_reports_why_the_hub_refused_to_detach_the_tool(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    cx.update(super::picker::bind_keys);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.session.main.set_running(true);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-b");
    chat.update(cx, |chat, cx| {
        let request = chat.hosts.take_outbox(0).into_iter().find(|f| f["command"]["type"] == "detach_running_tool").expect("Ctrl+B request");
        let reply = json!({"type":"response", "command":"session_rpc", "id":request["id"], "success":false,
            "error":{"code":"read_only", "message":"Another client controls the session"}});
        for event in chat.hosts.receive(0, reply) { chat.on_hub_event(0, event, cx); }
        assert!(chat.session.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:true } if text.contains("Another client controls the session (read_only)"))));
        assert!(chat.session.main.is_running());
    });
}
