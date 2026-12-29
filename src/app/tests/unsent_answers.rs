//! Answers the user typed but the server does not have yet.
use super::*;
use crate::app::View;

fn list_question(chat: &mut ChatView, revision: u64, session: &str) {
    let question = json!({"questionId":format!("{session}:q"), "sessionId":session, "toolCallId":"call-1",
        "createdAt":revision, "state":"pending", "review":"none",
        "questions":[{"question":"Notes?", "multiSelect":true, "options":[{"label":"Apple"}]}]});
    chat.hosts.receive(
        0,
        json!({"type":"question_updated", "revision":revision, "question":question}),
    );
}

/// Two Inbox questions, "build" open with an option, text and a picture.
fn answer_first_of_two(
    cx: &mut TestAppContext,
) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<ChatView>) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        list_question(chat, 10, "build");
        list_question(chat, 11, "release");
        chat.open_next_question(cx);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "1 d r a f t");
    super::questions::put_answer_image_on_clipboard(cx);
    cx.simulate_keystrokes(window, "secondary-v");
    assert_eq!(shown(&chat, cx), typed("build:q"));
    (window, chat)
}

type Shown = Option<(String, bool, String, usize)>;

fn typed(id: &str) -> Shown {
    Some((id.into(), true, "draft".into(), 1))
}

fn blank(id: &str) -> Shown {
    Some((id.into(), false, String::new(), 0))
}

fn shown(chat: &gpui_kit::Entity<ChatView>, cx: &TestAppContext) -> Shown {
    chat.read_with(cx, |chat, cx| {
        let panel = chat.questions.as_ref()?;
        Some((
            panel.form.request.id.clone(),
            panel.form.is_selected(0, "Apple"),
            panel.inputs[0].read(cx).value().to_string(),
            panel.images[0].len(),
        ))
    })
}

fn open_next(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    chat: &gpui_kit::Entity<ChatView>,
) {
    chat.update(cx, |chat, cx| chat.open_next_question(cx));
    draw(cx, window);
}

#[gpui_kit::test]
fn cycling_the_inbox_keeps_each_questions_answer(cx: &mut TestAppContext) {
    let (window, chat) = answer_first_of_two(cx);
    open_next(cx, window, &chat);
    assert_eq!(shown(&chat, cx), blank("release:q"));
    open_next(cx, window, &chat);
    assert_eq!(shown(&chat, cx), typed("build:q"));
}

#[gpui_kit::test]
fn closing_an_inbox_form_keeps_its_answer(cx: &mut TestAppContext) {
    let (window, chat) = answer_first_of_two(cx);
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        assert!(chat.hosts.take_outbox(0).is_empty());
        chat.view = View::Transcript;
        cx.notify();
    });
    draw(cx, window);
    open_next(cx, window, &chat);
    assert_eq!(shown(&chat, cx), typed("build:q"));
}

/// Answer the frames Desktop sends once its link is back.
fn reconnect(chat: &mut ChatView, questions: &Value, cx: &mut gpui_kit::Context<ChatView>) {
    chat.hosts.connected(0);
    let mut listed = false;
    for _ in 0..4 {
        for frame in chat.hosts.take_outbox(0) {
            let command = frame["type"].as_str().unwrap();
            let data = match command {
                "hello" => json!({"version": 1, "hostId": "agent-server"}),
                "list_machines" => {
                    json!({"machines": [{"hostId": "agent-server", "status": "online"}]})
                }
                "list_device_requests" => json!({"requests": []}),
                "list_questions" => questions.clone(),
                _ => continue,
            };
            listed |= command == "list_questions";
            for event in chat.hosts.receive(0, ok(&frame["id"], command, data)) {
                chat.on_hub_event(0, event, cx);
            }
        }
    }
    assert!(listed, "Desktop reads the questions again");
}

/// Answer "build", lose the link before any reply, reconnect, and let the
/// server list `open` as the questions still pending.
fn lose_link_with_answer(
    cx: &mut TestAppContext,
    open: &[&str],
) -> (
    gpui_kit::AnyWindowHandle,
    gpui_kit::Entity<ChatView>,
    Vec<String>,
) {
    let (window, chat) = answer_first_of_two(cx);
    cx.simulate_keystrokes(window, "ctrl-enter");
    let questions: Vec<_> = open
        .iter()
        .map(|session| {
            json!({"questionId":format!("{session}:q"), "sessionId":session, "toolCallId":"call-1",
            "createdAt":10, "state":"pending", "review":"none",
            "questions":[{"question":"Notes?", "multiSelect":true, "options":[{"label":"Apple"}]}]})
        })
        .collect();
    let errors = chat.update(cx, |chat, cx| {
        assert!(chat.questions.is_none(), "the answer was sent");
        chat.links.push(crate::app::hosts::Link::default());
        chat.connection_lost(0, "link lost".into(), cx);
        reconnect(chat, &json!({"questions":questions, "revision":20}), cx);
        chat.view = View::Transcript;
        cx.notify();
        chat.session_action_errors.clone()
    });
    draw(cx, window);
    (window, chat, errors)
}

#[gpui_kit::test]
fn an_answer_lost_with_the_link_returns_to_its_form(cx: &mut TestAppContext) {
    let (window, chat, errors) = lose_link_with_answer(cx, &["build", "release"]);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("“Notes?” did not arrive"), "{errors:?}");
    open_next(cx, window, &chat);
    assert_eq!(shown(&chat, cx), typed("build:q"));
}

#[gpui_kit::test]
fn an_answer_that_arrived_before_the_link_loss_is_not_reported(cx: &mut TestAppContext) {
    let (window, chat, errors) = lose_link_with_answer(cx, &["release"]);
    assert!(errors.is_empty(), "{errors:?}");
    open_next(cx, window, &chat);
    assert_eq!(shown(&chat, cx), blank("release:q"));
}

/// The link is already down when the user answers a live question.
#[gpui_kit::test]
fn a_live_question_answered_offline_keeps_its_form(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.apply_rpc(
            json!({"type":"extension_ui_request", "method":"questions", "id":"q", "toolCallId":"call-1",
            "questions":[{"question":"Notes?", "multiSelect":true, "options":[{"label":"Apple"}]}]}),
            cx,
        );
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "1 d r a f t");
    chat.update(cx, |chat, cx| {
        chat.links.push(crate::app::hosts::Link::default());
        chat.connection_lost(0, "link lost".into(), cx);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-enter");
    draw(cx, window);
    assert_eq!(
        shown(&chat, cx),
        Some(("q".into(), true, "draft".into(), 0))
    );
    chat.read_with(cx, |chat, _| assert!(chat.sent_answers.is_empty()));
}

/// Two accounts can list the same machine; each has its own link to it.
#[gpui_kit::test]
fn a_machine_offline_for_one_account_loses_no_answer_of_another(cx: &mut TestAppContext) {
    let (window, chat) = answer_first_of_two(cx);
    cx.simulate_keystrokes(window, "ctrl-enter");
    let errors = chat.update(cx, |chat, cx| {
        let other = chat.hosts.add_account("allison@agent-server");
        let machine = chat.hosts.list[0].host_id.clone();
        let row = chat.hosts.host_index(other, &machine);
        assert_ne!(row, 0);
        let offline = crate::server::HostEvent::Offline { attached: None };
        chat.on_hub_event(other, crate::server::Event::Host(row, offline), cx);
        chat.return_lost_answers(0);
        chat.session_action_errors.clone()
    });
    assert!(errors.is_empty(), "{errors:?}");
}
