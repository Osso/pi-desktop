#[gpui_kit::test]
fn a_question_click_requires_an_open_inbox_and_a_listed_question(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    let question = |revision, review: &str| json!({"type":"question_updated", "revision":revision, "question":{"questionId":"q", "sessionId":"other", "state":"pending", "review":review, "questions":[{"question":"Which build?"}]}});
    let row = |cx: &mut gpui_kit::TestAppContext| {
        draw(cx, window);
        gpui_kit::VisualTestContext::from_window(window, cx)
            .debug_bounds("inbox-question-0-q")
            .expect("listed question")
            .center()
    };
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.receive(0, question(10, "none"));
        chat.view = super::View::Inbox { open: None };
        cx.notify();
    });
    let at = row(cx);
    click_before_repaint(cx, window, &chat, at, |chat, cx| chat.toggle_settings(cx));
    chat.read_with(cx, |chat, _| {
        assert!(
            matches!(chat.view, super::View::Settings),
            "stale row reopened the inbox"
        )
    });
    chat.update(cx, |chat, cx| {
        chat.view = super::View::Inbox { open: None };
        cx.notify();
    });
    let at = row(cx);
    click_before_repaint(cx, window, &chat, at, |chat, cx| {
        chat.hosts.receive(0, question(11, "supervisor"));
        cx.notify();
    });
    chat.read_with(cx, |chat, _| assert_eq!(chat.inbox_open(), None));
    chat.update(cx, |chat, cx| {
        chat.hosts.receive(0, question(12, "none"));
        cx.notify();
    });
    let at = row(cx);
    gpui_kit::VisualTestContext::from_window(window, cx).simulate_click(at, Default::default());
    chat.read_with(cx, |chat, _| assert_eq!(chat.inbox_open(), Some((0, "q"))));
}

#[gpui_kit::test]
fn an_inbox_refresh_cannot_redirect_a_click_to_a_different_question(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    let update = |id: &str, revision: usize, time: &str| json!({"type":"question_updated", "revision":revision, "question":{"questionId":id, "sessionId":"other", "createdAt":time, "state":"pending", "review":"none", "questions":[{"question":id}]}});
    chat.update(cx, |chat, cx| {
        chat.hosts
            .receive(0, update("original", 10, "2026-12-01T10:01:00Z"));
        chat.view = super::View::Inbox { open: None };
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let at = visual
        .debug_bounds("inbox-question-0-original")
        .expect("original row")
        .center();
    visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
    chat.update(&mut visual, |chat, cx| {
        chat.hosts
            .receive(0, update("replacement", 11, "2026-12-01T10:00:00Z"));
        cx.notify();
    });
    draw(&mut visual, window);
    assert!(
        visual
            .debug_bounds("inbox-question-0-replacement")
            .unwrap()
            .contains(&at)
    );
    visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
    chat.read_with(&visual, |chat, _| assert_eq!(chat.inbox_open(), None));
    visual.simulate_click(at, Default::default());
    chat.read_with(&visual, |chat, _| {
        assert_eq!(chat.inbox_open(), Some((0, "replacement")))
    });
}

#[gpui_kit::test]
fn a_question_returned_to_supervisor_review_closes_only_in_the_inbox(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;

    let (window, chat) = open_chat(cx);
    let update = |revision: u64, review: &str| {
        json!({
            "type": "question_updated", "revision": revision,
            "question": {"questionId":"s1:q", "sessionId":"s1", "state":"pending",
                         "review":review, "questions":[{"question":"Which build?"}]}
        })
    };
    chat.update(cx, |chat, cx| {
        chat.hosts.receive(0, update(10, "none"));
        chat.open_next_question(cx);
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("question-text-0").is_some());
    visual.simulate_keystrokes("a");
    chat.update(&mut visual, |chat, cx| {
        chat.hosts.receive(0, update(11, "supervisor"));
        chat.hosts.take_outbox(0);
        cx.notify();
    });
    draw(&mut visual, window);
    assert!(visual.debug_bounds("inbox-question-0-s1:q").is_none());
    assert!(visual.debug_bounds("question-text-0").is_none());
    visual.simulate_keystrokes("ctrl-enter");
    chat.update(&mut visual, |chat, _| {
        assert!(chat.hosts.take_outbox(0).is_empty());
    });
    visual.simulate_keystrokes("escape");
    draw(&mut visual, window);
    assert!(visual.debug_bounds("question-text-0").is_some());
}

fn build_machine_question(host: &str, created: u64) -> serde_json::Value {
    serde_json::json!({
        "type":"question_updated", "hostId":host, "revision":10,
        "question":{"questionId":"s1:q", "sessionId":"s1", "state":"pending",
                    "review":"none", "createdAt":created, "questions":[{"question":host}]}
    })
}

#[gpui_kit::test]
fn dismissing_a_question_on_one_machine_keeps_the_other_machines_form_open(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::AppContext as _;

    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        for (host, created) in [("laptop", 100), ("agent-server", 200)] {
            chat.hosts.receive(0, build_machine_question(host, created));
        }
        chat.open_next_question(cx);
    });
    let question = |cx: &gpui_kit::TestAppContext| {
        chat.read_with(cx, |chat, _| {
            chat.questions
                .as_ref()
                .map(|p| p.form.request.questions[0].question.clone())
        })
    };
    draw(cx, window);
    assert_eq!(question(cx).as_deref(), Some("laptop"));
    // Invoke the Inbox form's Close action. Escape in the Inbox navigates back.
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| chat.finish_questions(false, window, cx));
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "escape"); // Return to the hub session.
    draw(cx, window);
    assert_eq!(question(cx).as_deref(), Some("agent-server"));
    chat.read_with(cx, |chat, _| assert_eq!(chat.hosts.inbox_count(), 2));
}

#[gpui_kit::test]
fn closing_a_secrets_broker_approval_denies_it_and_other_questions_stay_open(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::AppContext as _;
    use serde_json::json;

    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear(); // Inspect commands queued for the hub.
        chat.hosts.receive(
            0,
            json!({"type":"machine_updated","machine":{"hostId":"aso","status":"online"}}),
        );
    });
    let close = |cx: &mut gpui_kit::TestAppContext, call: &str| {
        chat.update(cx, |chat, cx| {
            chat.hosts.receive(0, json!({
                "type":"question_updated", "hostId":"aso", "revision":10,
                "question":{"questionId":format!("s1:{call}"), "sessionId":"s1", "toolCallId":call,
                            "state":"pending", "review":"none",
                            "questions":[{"question":"Unlock?","options":[{"label":"Deny"}]}]}
            }));
            chat.hosts.take_outbox(0);
            chat.open_next_question(cx);
        });
        draw(cx, window);
        if call == "approval-7" {
            let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
            assert!(visual.debug_bounds("question-choice-0-0").is_some());
            assert!(visual.debug_bounds("quick-restriction-0").is_none());
            assert!(visual.debug_bounds("quick-decide-0").is_none());
        }
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| chat.finish_questions(false, window, cx));
        })
        .unwrap();
        chat.update(cx, |chat, _| {
            let frames = chat.hosts.take_outbox(0);
            frames
                .into_iter()
                .filter(|f| f["type"] == "answer_question")
                .collect::<Vec<_>>()
        })
    };
    let approval = close(cx, "approval-7");
    assert_eq!(approval.len(), 1);
    assert_eq!(
        (
            &approval[0]["questionId"],
            &approval[0]["hostId"],
            &approval[0]["cancelled"]
        ),
        (&json!("s1:approval-7"), &json!("aso"), &json!(true))
    );
    assert!(approval[0].get("answers").is_none());
    assert!(
        close(cx, "call_1").is_empty(),
        "an ordinary question stays open at its machine"
    );
}

#[gpui_kit::test]
fn a_rooted_spoke_approval_shows_on_the_root_and_answers_its_storage_host(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::AppContext as _;
    use serde_json::json;

    const QUESTION: &str = "worker:approval-7";
    for (close, authsudo) in [(false, false), (true, false), (false, true), (true, true)] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts.list[0].sessions[0].name = Some("Doorbell".into());
            chat.hosts.receive(0,json!({"type":"machine_updated","machine":{"hostId":"aso","status":"online"}}));
            chat.hosts.receive(0, json!({
                "type":"question_updated", "hostId":"aso", "revision":10,
                "question":{"questionId":QUESTION, "sessionId":"worker", "toolCallId":"approval-7",
                            "rootRef":"agent-server/s1", "state":"pending", "review":"none", "authsudo":authsudo,
                            "questions":[{"question":"Unlock?", "options":[{"label":"Allow once"}, {"label":"Deny"}]}]}
            }));
            chat.hosts.take_outbox(0);
            cx.notify();
        });
        draw(cx, window);
        chat.read_with(cx, |chat, _| {
            let inbox = chat.hosts.inbox();
            assert_eq!(inbox.len(), 1);
            let storage = inbox[0].host;
            assert_eq!(chat.hosts.list[storage].host_id, "aso");
            assert_eq!(
                chat.inbox_source(storage, QUESTION),
                "From agent-server · Doorbell"
            );
            let panel = chat.questions.as_ref().expect("automatic form");
            assert_eq!(
                (panel.inbox, panel.form.request.id.as_str()),
                (Some(storage), QUESTION)
            );
        });
        if close {
            cx.update_window(window, |_, window, cx| {
                chat.update(cx, |chat, cx| chat.finish_questions(false, window, cx));
            })
            .unwrap();
        } else {
            let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
            let deny = visual
                .debug_bounds("question-choice-0-1")
                .expect("Deny option")
                .center();
            visual.simulate_click(deny, Default::default());
            visual.simulate_keystrokes("ctrl-enter");
        }
        chat.update(cx, |chat, _| {
            let frames = chat.hosts.take_outbox(0);
            let answers: Vec<_> = frames
                .iter()
                .filter(|f| f["type"] == "answer_question")
                .collect();
            assert_eq!(answers.len(), 1, "{frames:?}");
            let answer = answers[0];
            assert_eq!(answer["hostId"], "aso");
            assert_eq!(answer["questionId"], QUESTION);
            if close {
                assert_eq!(answer["cancelled"], true);
                assert!(answer.get("answers").is_none());
            } else {
                assert_eq!(answer["answers"], json!({"Unlock?":"Deny"}));
                assert!(answer.get("cancelled").is_none());
            }
        });
    }
}

#[gpui_kit::test]
fn an_offline_question_keeps_its_draft_until_the_user_retries(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;

    let (window, chat) = open_chat(cx);
    let machine =
        |status| json!({"type":"machine_updated","machine":{"hostId":"laptop","status":status}});
    chat.update(cx, |chat, cx| {
        chat.links.clear(); // Inspect commands queued for the hub.
        chat.hosts.receive(0, machine("online"));
        chat.hosts.receive(0, json!({"type":"question_updated","hostId":"laptop","revision":10,
            "question":{"questionId":"q","sessionId":"build","state":"pending","review":"none","questions":[{"question":"Target?"}]}}));
        chat.open_next_question(cx);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "l i n u");
    chat.update(cx, |chat, cx| {
        chat.hosts.receive(0, machine("offline"));
        chat.hosts.take_outbox(0);
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-enter");
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        assert!(
            chat.inbox_open().is_some(),
            "a rejected submission must keep the form open"
        );
        assert!(chat.hosts.take_outbox(0).is_empty());
        chat.hosts.receive(0, machine("online"));
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "x ctrl-enter");
    chat.update(cx, |chat, _| {
        let frames = chat.hosts.take_outbox(0);
        let answers: Vec<_> = frames
            .iter()
            .filter(|f| f["type"] == "answer_question")
            .collect();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0]["questionId"], "q");
        assert_eq!(answers[0]["hostId"], "laptop");
        assert_eq!(answers[0]["answers"], json!({"Target?":"linux"}));
        assert!(chat.inbox_open().is_none());
    });
}

fn build_walk_question(host: &str, created: u64, revision: u64, state: &str) -> serde_json::Value {
    serde_json::json!({
        "type":"question_updated", "hostId":host, "revision":revision,
        "question":{"questionId":"q", "sessionId":"s1", "createdAt":created,
            "state":state, "questions":[{"question":"Build target?"}]}
    })
}

#[gpui_kit::test]
fn ctrl_i_walks_the_inbox_and_wraps(cx: &mut gpui_kit::TestAppContext) {
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.open_next_question(cx);
        assert!(chat.inbox_open().is_none());
        chat.hosts
            .receive(0, build_walk_question("agent-server", 200, 10, "pending"));
        chat.hosts
            .receive(0, build_walk_question("laptop", 100, 10, "pending"));
        for expected in ["laptop", "agent-server", "laptop"] {
            chat.open_next_question(cx);
            let (host, id) = chat.inbox_open().unwrap();
            assert_eq!(
                (chat.hosts.list[host].host_id.as_str(), id),
                (expected, "q")
            );
        }
        chat.hosts
            .receive(0, build_walk_question("laptop", 100, 11, "answered"));
        chat.open_next_question(cx);
        let (host, id) = chat.inbox_open().unwrap();
        assert_eq!(
            (chat.hosts.list[host].host_id.as_str(), id),
            ("agent-server", "q")
        );
    });
}

/// A running server session; `turn` is `(busy, since)`.
fn listed(
    id: &str,
    turn: Option<(bool, &str)>,
    extra: serde_json::Value,
) -> crate::server::SessionSummary {
    let mut summary = serde_json::json!({"sessionId": id, "name": id, "cwd": "/p",
        "status": "running", "owner": "server", "attachment": "rpc",
        "runtimeInstanceId": if id == "s1" { "r1".to_owned() } else { format!("r-{id}") }});
    if let Some((busy, since)) = turn {
        summary["turn"] = serde_json::json!({"busy": busy, "since": since});
    }
    for (key, value) in extra.as_object().into_iter().flatten() {
        summary[key] = value.clone();
    }
    crate::server::SessionSummary::from_value(&summary).unwrap()
}

#[gpui_kit::test]
fn early_child_updates_drive_idle_status_before_the_full_list(cx: &mut gpui_kit::TestAppContext) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, _| {
        let idle = Some((false, "2026-12-13T07:00:00Z"));
        let summary = json!({"agents":[{"id":"old","lifecycle":"running"}]});
        chat.hosts.list[0].sessions = vec![listed("s1", idle, summary)];
        assert!(!chat.agents.is_loaded());
        assert!(chat.idle_sessions().is_empty());
        chat.agents
            .update(&json!({"id":"other","lifecycle":"completed"}));
        assert!(chat.idle_sessions().is_empty());
        chat.agents
            .update(&json!({"id":"old","lifecycle":"completed"}));
        assert_eq!(chat.inbox_badge_count(), 1);
        chat.agents
            .update(&json!({"id":"new","lifecycle":"running"}));
        assert!(chat.idle_sessions().is_empty());
        chat.agents.load(&[]);
        assert_eq!(chat.inbox_badge_count(), 1);
    });
}

#[gpui_kit::test]
fn working_children_keep_idle_main_out_of_inbox(cx: &mut gpui_kit::TestAppContext) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, _| {
        let idle = Some((false,"2026-12-13T07:00:00Z"));
        let child = json!({"id":"quarry-gap","agentType":"implement","lifecycle":"running","activity":"pyrun_eval"});
        let job = json!({"id":"pyrun","parentId":"quarry-gap","agentType":"background","lifecycle":"running"});
        chat.hosts.list[0].sessions = vec![listed("s1",idle,json!({})), listed("world-of-osso",idle,json!({"agents":[child,job]}))];
        assert_eq!(chat.inbox_badge_count(),1);
        assert_eq!(chat.idle_sessions()[0].session_id,"s1");
        chat.agents.load(&[child,job.clone()]);
        assert_eq!(chat.inbox_badge_count(),0);
        assert!(chat.attached_turn().unwrap().busy);
        chat.agents.load(&[job]);
        assert!(chat.idle_sessions().is_empty());
        chat.agents.load(&[json!({"id":"pyrun","lifecycle":"completed"}),json!({"id":"quarry-gap","lifecycle":"waiting_for_input"})]);
        assert_eq!(chat.inbox_badge_count(),1);
        assert!(!chat.session.main.is_running());
    });
}

/// User request 2026-12-28: a session that waits for its Supervisor is not idle.
#[gpui_kit::test]
fn a_supervisor_wait_keeps_a_session_out_of_the_inbox_until_it_ends(
    cx: &mut gpui_kit::TestAppContext,
) {
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.agents.load(&[]);
        // `s1` is the open session, `s2` is known from its summary only.
        let mut show = |turn: serde_json::Value, active: bool| {
            let row = |id| listed(id, None, json!({"turn": turn, "goalActive": active}));
            chat.hosts.list[0].sessions = vec![row("s1"), row("s2")];
            let idle = chat.idle_sessions().into_iter();
            let ids: Vec<_> = idle.map(|item| item.session_id).collect();
            assert_eq!(chat.inbox_badge_count(), ids.len());
            ids
        };
        let ended = "2026-12-28T07:00:00Z";
        let waiting = json!({"busy": false, "since": ended, "supervisorWait": true});
        assert!(show(waiting, false).is_empty());
        let wait_over = json!({"busy": false, "since": ended});
        assert!(show(wait_over.clone(), true).is_empty());
        assert_eq!(show(wait_over, false), ["s1", "s2"]);
    });
}

fn open_inbox(chat: &mut super::ChatView, cx: &mut gpui_kit::Context<super::ChatView>) {
    chat.links.clear();
    chat.view = super::View::Inbox { open: None };
    cx.notify();
}

fn build_assistant_reply(text: &str) -> serde_json::Value {
    serde_json::json!({"type":"message_end", "message":{"role":"assistant", "content":[{"type":"text", "text":text}]}})
}

#[gpui_kit::test]
fn an_idle_session_takes_a_prompt_in_the_inbox_and_returns_to_the_list(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions = vec![listed(
            "s1",
            Some((false, "2026-11-28T10:00:00Z")),
            json!({}),
        )];
        for text in ["First reply", "Build passed"] {
            chat.apply_rpc(build_assistant_reply(text), cx);
        }
        open_inbox(chat, cx);
    });
    let last = chat.read_with(cx, |chat, _| chat.shown().rows().len() - 1);
    let (last_text, earlier_text) = (
        format!("message-text-{last}").leak() as &'static str,
        format!("message-text-{}", last - 1).leak() as &'static str,
    );
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds(last_text).is_none());
    let row = visual
        .debug_bounds("inbox-session-0-s1")
        .expect("idle row")
        .center();
    visual.simulate_click(row, Default::default());
    assert!(
        visual.debug_bounds(last_text).is_some(),
        "the panel shows the last reply"
    );
    assert!(visual.debug_bounds(earlier_text).is_none());
    visual.simulate_keystrokes("h i enter");
    chat.update(&mut visual, |chat, _| {
        let frames = chat.hosts.take_outbox(0);
        let prompts: Vec<_> = frames
            .iter()
            .filter(|f| f["type"] == "session_rpc" && f["command"]["type"] == "prompt")
            .collect();
        assert_eq!(prompts.len(), 1, "{frames:?}");
        assert_eq!(prompts[0]["sessionId"], "s1");
        assert_eq!(prompts[0]["command"]["message"], "hi");
        assert!(matches!(chat.view, super::View::Inbox { open: None }));
    });
}

#[gpui_kit::test]
fn keyboard_inbox_opens_only_the_selected_question_or_idle_session(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].sessions.push(listed(
            "s2",
            Some((false, "2026-11-28T10:00:00Z")),
            json!({}),
        ));
        let mut question = build_walk_question("agent-server", 200, 10, "pending");
        question["question"]["sessionId"] = json!("other");
        chat.hosts.receive(0, question);
        chat.hosts.take_outbox(0);
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.update(|window, cx| {
        chat.read(cx)
            .input
            .clone()
            .update(cx, |input, cx| input.focus(window, cx));
    });
    draw(&mut visual, window);
    visual.simulate_keystrokes("h i alt-i");
    draw(&mut visual, window);
    assert!(visual.debug_bounds("inbox-question-0-q").is_some());
    visual.simulate_keystrokes("down up");
    chat.update(&mut visual, |chat, cx| {
        assert_eq!(chat.input.read(cx).value().to_string(), "hi");
        assert!(chat.inbox_list_only());
        assert!(chat.hosts.take_outbox(0).is_empty());
    });
    visual.simulate_keystrokes("enter");
    chat.read_with(&visual, |chat, _| {
        assert_eq!(chat.inbox_open(), Some((0, "q")))
    });
    draw(&mut visual, window);
    visual.simulate_keystrokes("escape");
    draw(&mut visual, window);
    visual.simulate_keystrokes("down enter");
    chat.update(&mut visual, |chat, _| {
        assert_eq!(
            chat.inbox_entry(),
            Some(&super::InboxOpen::Session(0, "s2".into()))
        );
        let frames = chat.hosts.take_outbox(0);
        assert!(
            frames
                .iter()
                .any(|f| f["type"] == "attach_session" && f["sessionId"] == "s2"),
            "{frames:?}"
        );
        assert!(
            frames.iter().all(|f| matches!(
                f["type"].as_str(),
                Some("attach_session" | "detach_session")
            )),
            "{frames:?}"
        );
        assert_eq!(chat.hosts.inbox_count(), 1);
    });
}

#[gpui_kit::test]
fn enter_opens_the_selected_question_after_a_click_on_the_sidebar_row(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{click, draw, open_chat};
    use gpui_kit::AppContext as _;
    let (window, chat) = open_chat(cx);
    cx.update(crate::app::picker::bind_keys);
    chat.update(cx, |chat, cx| {
        chat.hosts
            .receive(0, build_walk_question("agent-server", 200, 10, "pending"));
        cx.notify();
    });
    cx.update_window(window, |_, window, cx| {
        let input = chat.read(cx).input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    })
    .unwrap();
    click(cx, window, "sidebar-inbox");
    draw(cx, window);
    cx.simulate_keystrokes(window, "enter");
    chat.read_with(cx, |chat, _| assert_eq!(chat.inbox_open(), Some((0, "q"))));
}

#[gpui_kit::test]
fn the_inbox_badge_and_ctrl_i_take_questions_then_sessions_idle_longest(
    cx: &mut gpui_kit::TestAppContext,
) {
    use super::InboxOpen;
    use serde_json::json;
    let (_, chat) = crate::app::tests::open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0].sessions = vec![
            listed("s1", Some((false, "2026-11-28T10:05:00Z")), json!({})),
            listed("s2", Some((false, "2026-11-28T10:00:00Z")), json!({})),
            listed("busy", Some((true, "2026-11-28T09:00:00Z")), json!({})),
            listed("sup", Some((false, "2026-11-28T09:00:00Z")), json!({"supervisor": true})),
            listed("tui", Some((false, "2026-11-28T09:00:00Z")), json!({"owner": "external"})),
            listed("old", None, json!({})),
        ];
        chat.hosts.receive(0, json!({"type":"question_updated", "hostId":"agent-server", "revision":10,
            "question":{"questionId":"q", "sessionId":"s1", "state":"pending", "questions":[{"question":"Target?"}]}}));
        assert_eq!(chat.inbox_badge_count(), 2);
        assert_eq!(
            chat.idle_sessions()
                .iter()
                .map(|item| item.session_id.as_str())
                .collect::<Vec<_>>(),
            ["s2"]
        );
        let mut seen = Vec::new();
        for _ in 0..3 {
            chat.open_next_question(cx);
            seen.push(chat.inbox_entry().cloned().unwrap());
        }
        assert_eq!(
            seen,
            [
                InboxOpen::Question(0, "q".into()),
                InboxOpen::Session(0, "s2".into()),
                InboxOpen::Question(0, "q".into()),
            ]
        );
        let attaches: Vec<_> = chat
            .hosts
            .take_outbox(0)
            .into_iter()
            .filter(|f| f["type"] == "attach_session")
            .map(|f| f["sessionId"].clone())
            .collect();
        assert_eq!(attaches, [json!("s2")]);
        chat.hosts.receive(0, json!({"type":"question_updated", "hostId":"agent-server", "revision":11,
            "question":{"questionId":"q", "sessionId":"s1", "state":"answered", "questions":[{"question":"Target?"}]}}));
        assert_eq!(chat.inbox_badge_count(), 2);
        assert_eq!(
            chat.idle_sessions()
                .iter()
                .map(|item| item.session_id.as_str())
                .collect::<Vec<_>>(),
            ["s2", "s1"]
        );
        let mut restored = Vec::new();
        for _ in 0..3 {
            chat.open_next_question(cx);
            restored.push(chat.inbox_entry().cloned().unwrap());
        }
        assert_eq!(
            restored,
            [
                InboxOpen::Session(0, "s2".into()),
                InboxOpen::Session(0, "s1".into()),
                InboxOpen::Session(0, "s2".into()),
            ]
        );
        let attaches: Vec<_> = chat
            .hosts
            .take_outbox(0)
            .into_iter()
            .filter(|f| f["type"] == "attach_session")
            .map(|f| f["sessionId"].clone())
            .collect();
        assert_eq!(attaches, [json!("s1"), json!("s2")]);
    });
}

#[gpui_kit::test]
fn an_idle_rows_stop_ends_only_that_worker_without_opening_it(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions = vec![
            listed("s1", Some((false, "2026-11-28T10:00:00Z")), json!({})),
            listed("s2", Some((false, "2026-11-28T10:05:00Z")), json!({})),
        ];
        open_inbox(chat, cx);
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let stop = visual
        .debug_bounds("inbox-stop-0-s2")
        .expect("stop button")
        .center();
    visual.simulate_click(stop, Default::default());
    chat.update(&mut visual, |chat, _| {
        let stops: Vec<_> = chat
            .hosts
            .take_outbox(0)
            .into_iter()
            .filter(|f| f["type"] == "stop_session" || f["type"] == "attach_session")
            .collect();
        assert_eq!(stops.len(), 1, "{stops:?}");
        assert_eq!(stops[0]["type"], "stop_session");
        assert_eq!(stops[0]["sessionId"], "s2");
        assert_eq!(stops[0]["runtimeInstanceId"], "r-s2");
        assert!(matches!(chat.view, super::View::Inbox { open: None }));
    });
}

#[gpui_kit::test]
fn an_idle_row_unloads_its_session_once_and_shows_a_refusal(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::component::WindowExt as _;
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0].sessions = vec![
            listed("s1", Some((false, "2026-11-28T10:00:00Z")), json!({})),
            listed("s2", Some((false, "2026-11-28T10:05:00Z")), json!({})),
        ];
        open_inbox(chat, cx);
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    for _ in 0..2 {
        let unload = visual
            .debug_bounds("inbox-unload-0-s2")
            .expect("unload button")
            .center();
        visual.simulate_click(unload, Default::default());
        visual.run_until_parked();
    }
    chat.update(&mut visual, |chat, cx| {
        let sent = chat.hosts.take_outbox(0);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0]["type"], "unload_session");
        assert_eq!(sent[0]["sessionId"], "s2");
        assert!(chat.hosts.is_unloading(0, "s2"));
        assert_eq!(chat.idle_sessions().len(), 2, "neither click dismissed it");
        assert!(matches!(chat.view, super::View::Inbox { open: None }));
        let refused = json!({"type": "response", "id": sent[0]["id"],
            "command": "unload_session", "success": false,
            "error": {"code": "busy", "message": "active_goal"}});
        for event in chat.hosts.receive(0, refused) {
            chat.on_hub_event(0, event, cx);
        }
        cx.notify();
    });
    visual.run_until_parked();
    visual.update(|window, cx| assert_eq!(window.notifications(cx).len(), 1));
}

#[gpui_kit::test]
fn a_held_click_on_a_session_that_started_working_does_not_open_it(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{click_before_repaint, draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions = vec![
            listed("s1", Some((false, "2026-11-28T10:00:00Z")), json!({})),
            listed("s2", Some((false, "2026-11-28T10:05:00Z")), json!({})),
        ];
        open_inbox(chat, cx);
    });
    draw(cx, window);
    let row = gpui_kit::VisualTestContext::from_window(window, cx)
        .debug_bounds("inbox-session-0-s2")
        .expect("idle row")
        .center();
    click_before_repaint(cx, window, &chat, row, |chat, _| {
        chat.hosts.list[0].sessions[1] =
            listed("s2", Some((true, "2026-11-28T10:06:00Z")), json!({}));
    });
    chat.read_with(cx, |chat, _| {
        assert!(chat.inbox_entry().is_none());
        assert_eq!(chat.session.selected.as_ref().unwrap().session_id, "s1");
    });
}

#[gpui_kit::test]
fn an_opened_idle_session_whose_worker_ended_closes_its_panel(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions = vec![listed(
            "s1",
            Some((false, "2026-11-28T10:00:00Z")),
            json!({}),
        )];
        open_inbox(chat, cx);
        chat.open_next_question(cx);
        assert!(chat.inbox_session().is_some());
    });
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        let ended = json!({"sessionId": "s1", "cwd": "/p", "status": "ended"});
        chat.hosts.list[0].sessions =
            vec![crate::server::SessionSummary::from_value(&ended).unwrap()];
        cx.notify();
    });
    draw(cx, window);
    chat.read_with(cx, |chat, _| {
        assert!(matches!(chat.view, super::View::Inbox { open: None }));
    });
}

#[gpui_kit::test]
fn a_shell_command_from_an_idle_panel_shows_its_output_in_the_transcript(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions = vec![listed(
            "s1",
            Some((false, "2026-11-28T10:00:00Z")),
            json!({}),
        )];
        open_inbox(chat, cx);
        chat.open_next_question(cx);
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    visual.simulate_keystrokes("! e c h o space h i enter");
    chat.update(&mut visual, |chat, _| {
        let frames = chat.hosts.take_outbox(0);
        let bash: Vec<_> = frames
            .iter()
            .filter(|f| f["type"] == "session_rpc" && f["command"]["type"] == "bash")
            .collect();
        assert_eq!(bash.len(), 1, "{frames:?}");
        assert_eq!(bash[0]["sessionId"], "s1");
        assert_eq!(bash[0]["command"]["command"], "echo hi");
        assert!(matches!(chat.view, super::View::Transcript));
    });
}

fn build_idle_session_attach_reply(id: &serde_json::Value) -> serde_json::Value {
    let message =
        serde_json::json!({"role":"assistant", "content":[{"type":"text", "text":"Deployed."}]});
    let snapshot = serde_json::json!({"get_messages":{"messages":[message]}});
    crate::app::tests::build_attach_reply(id, "r-s2", snapshot)
}

#[gpui_kit::test]
fn an_idle_session_opened_from_the_inbox_attaches_and_takes_the_prompt(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    let attach = chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions = vec![
            listed("s1", Some((true, "2026-11-28T10:00:00Z")), json!({})),
            listed("s2", Some((false, "2026-11-28T10:05:00Z")), json!({})),
        ];
        // s1 is open here; its own running turn keeps it out of the inbox.
        chat.session.main.set_running(true);
        open_inbox(chat, cx);
        chat.open_next_question(cx);
        assert_eq!(chat.session.selected.as_ref().unwrap().session_id, "s2");
        chat.hosts
            .take_outbox(0)
            .into_iter()
            .find(|f| f["type"] == "attach_session" && f["sessionId"] == "s2")
            .expect("s2 attach")
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(
        visual.debug_bounds("message-text-0").is_none(),
        "still loading"
    );
    chat.update(&mut visual, |chat, cx| {
        let reply = build_idle_session_attach_reply(&attach["id"]);
        for event in chat.hosts.receive(0, reply) {
            chat.on_hub_event(0, event, cx);
        }
        cx.notify();
    });
    draw(&mut visual, window);
    assert!(
        visual.debug_bounds("message-text-0").is_some(),
        "the panel shows s2's reply"
    );
    visual.simulate_keystrokes("o k enter");
    chat.update(&mut visual, |chat, _| {
        let prompts: Vec<_> = chat
            .hosts
            .take_outbox(0)
            .into_iter()
            .filter(|f| f["type"] == "session_rpc" && f["command"]["type"] == "prompt")
            .collect();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0]["sessionId"], "s2");
        assert_eq!(prompts[0]["command"]["message"], "ok");
        assert!(matches!(chat.view, super::View::Inbox { open: None }));
    });
}

#[gpui_kit::test]
fn always_ignore_hides_only_the_idle_row_across_turns(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::MouseButton;
    use gpui_kit::test::TestQueryExt as _;
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions = vec![
            listed("s1", Some((false, "2026-11-28T10:00:00Z")), json!({})),
            listed("s2", Some((false, "2026-11-28T10:05:00Z")), json!({})),
        ];
        open_inbox(chat, cx);
        assert_eq!(chat.inbox_badge_count(), 2);
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let row = visual
        .debug_bounds("inbox-session-0-s2")
        .expect("idle row")
        .center();
    visual.simulate_mouse_down(row, MouseButton::Right, Default::default());
    visual.simulate_mouse_up(row, MouseButton::Right, Default::default());
    draw(&mut visual, window);
    let at = visual.update(|window, _| window.find_by_label("Always ignore").bounds().center());
    visual.simulate_click(at, Default::default());
    chat.update(&mut visual, |chat, cx| {
        assert_eq!(chat.inbox_badge_count(), 1);
        assert!(chat.hosts.take_outbox(0).is_empty());
        chat.hosts.receive(
            0,
            json!({"type":"question_updated", "revision":10,
            "question":{"questionId":"q", "sessionId":"s2", "state":"pending",
            "review":"none", "questions":[{"question":"Which build?"}]}}),
        );
        assert_eq!(chat.inbox_badge_count(), 2);
        chat.hosts.list[0].sessions[1] =
            listed("s2", Some((true, "2026-11-28T10:06:00Z")), json!({}));
        assert_eq!(chat.inbox_badge_count(), 2);
        chat.hosts.list[0].sessions[1] =
            listed("s2", Some((false, "2026-11-28T10:07:00Z")), json!({}));
        assert_eq!(chat.inbox_badge_count(), 2);
        chat.open_next_question(cx);
        assert_eq!(chat.inbox_open(), Some((0, "q")));
        chat.open_next_question(cx);
        assert!(chat.is_open(0, "s1"));
        chat.open_next_question(cx);
        assert_eq!(chat.inbox_open(), Some((0, "q")));
    });
}

/// 2026-12-11 (user-approved): a dismissed idle session leaves the inbox and
/// its badge until it works and goes idle again; it is not stopped or opened.
#[gpui_kit::test]
fn a_dismissed_idle_session_returns_after_its_next_turn(cx: &mut gpui_kit::TestAppContext) {
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions = vec![
            listed("s1", Some((false, "2026-11-28T10:00:00Z")), json!({})),
            listed("s2", Some((false, "2026-11-28T10:05:00Z")), json!({})),
        ];
        open_inbox(chat, cx);
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let dismiss = visual
        .debug_bounds("inbox-dismiss-0-s2")
        .expect("dismiss button")
        .center();
    visual.simulate_click(dismiss, Default::default());
    chat.update(&mut visual, |chat, _| {
        let sent: Vec<_> = chat.hosts.take_outbox(0);
        assert!(
            sent.iter()
                .all(|f| f["type"] != "stop_session" && f["type"] != "attach_session"),
            "{sent:?}"
        );
        let listed_ids: Vec<_> = chat
            .idle_sessions()
            .into_iter()
            .map(|s| s.session_id)
            .collect();
        assert_eq!(listed_ids, ["s1"]);
        assert_eq!(chat.inbox_badge_count(), 1);
    });
    draw(&mut visual, window);
    assert!(
        visual.debug_bounds("inbox-session-0-s2").is_none(),
        "the row is gone"
    );
    chat.update(&mut visual, |chat, _| {
        // A whole turn within the second of the dismissed one.
        chat.hosts.list[0].sessions[1] =
            listed("s2", Some((true, "2026-11-28T10:05:00.400Z")), json!({}));
        assert_eq!(chat.inbox_badge_count(), 1);
        chat.hosts.list[0].sessions[1] =
            listed("s2", Some((false, "2026-11-28T10:05:00.800Z")), json!({}));
        assert_eq!(
            chat.inbox_badge_count(),
            2,
            "idle again after its next turn"
        );
    });
}

#[gpui_kit::test]
fn a_password_prompt_row_opens_its_session_and_ctrl_i_goes_on_from_there(
    cx: &mut gpui_kit::TestAppContext,
) {
    use super::{InboxOpen, View};
    use crate::app::tests::{draw, open_chat};
    use serde_json::json;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0].sessions = vec![
            listed("s1", Some((true, "2026-12-24T10:00:00Z")), json!({})),
            listed("s2", Some((true, "2026-12-24T10:00:00Z")), json!({})),
        ];
        chat.hosts.list[0].secret_prompts = crate::server::SecretPrompt::from_value(&json!({
            "sessionId": "s2", "dialogId": "d1", "title": "Grid passphrase",
            "createdAt": "2026-12-24T10:00:00Z"}))
        .into_iter()
        .collect();
        chat.hosts.receive(0, json!({"type":"question_updated", "revision":10,
            "question":{"questionId":"q", "sessionId":"s1", "state":"pending", "questions":[{"question":"Target?"}]}}));
        assert_eq!(chat.inbox_badge_count(), 2);
        chat.view = View::Inbox { open: None };
        cx.notify();
    });
    draw(cx, window);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    let at = cx
        .debug_bounds("inbox-secret-0-s2-d1")
        .expect("password prompt row")
        .center();
    cx.simulate_click(at, Default::default());
    chat.update(&mut cx, |chat, cx| {
        assert!(matches!(chat.view, View::Transcript));
        assert!(chat.is_open(0, "s2"));
        chat.open_next_question(cx);
        assert_eq!(
            chat.inbox_entry(),
            Some(&InboxOpen::Question(0, "q".into()))
        );
        chat.open_next_question(cx);
        assert!(matches!(chat.view, View::Transcript), "wraps to the prompt");
        let sent = chat.hosts.take_outbox(0);
        assert!(
            sent.iter()
                .any(|f| f["type"] == "attach_session" && f["sessionId"] == "s2")
        );
        assert!(sent.iter().all(|f| f["type"] != "answer_question"));
    });
}

#[gpui_kit::test]
fn an_unlisted_sessions_broker_row_opens_without_attaching_and_clears_on_exit(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::tests::{apply_frame, click, draw, open_chat};
    use gpui_kit::{AppContext as _, ClipboardItem, VisualTestContext};
    use serde_json::json;

    const DIALOG: &str = "broker-secret-test";
    const ROW: &str = "inbox-secret-0-broker-worker-broker-secret-test";
    const DRAFT: &str = "Keep this draft";
    const SECRET: &str = "dummy Ω phrase";

    enum Exit {
        Enter,
        Cancel,
        Timeout,
    }

    for exit in [Exit::Enter, Exit::Cancel, Exit::Timeout] {
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.input
                    .update(cx, |input, cx| input.set_value(DRAFT, window, cx));
                open_inbox(chat, cx);
                chat.hosts.take_outbox(0);
            });
        })
        .unwrap();
        apply_frame(
            &chat,
            cx,
            json!({
                "type": "secret_prompts_updated", "revision": 10,
                "secretPrompts": [{
                    "sessionId": "broker-worker", "dialogId": DIALOG, "hostId": "agent-server",
                    "rootRef": "agent-server/s1", "createdAt": "2026-12-30T13:00:00Z",
                    "broker": {"hostId": "aso", "command": "secrets-broker-admin recover",
                               "purpose": "Dummy purpose"}
                }]
            }),
        );
        chat.read_with(cx, |chat, _| assert!(chat.broker.is_none()));
        click(cx, window, ROW);
        draw(cx, window);
        assert!(
            VisualTestContext::from_window(window, cx)
                .debug_bounds("broker-root")
                .is_some(),
            "the listed root is linked even though the worker is unlisted"
        );
        let field = chat.update(cx, |chat, cx| {
            assert!(chat.is_open(0, "s1"));
            assert!(chat.session.dialog.is_none());
            assert!(
                chat.hosts.take_outbox(0).is_empty(),
                "opening sent a command"
            );
            let field = &chat
                .broker
                .as_ref()
                .expect("independent broker panel")
                .input;
            assert!(field.read(cx).presentation().is_masked());
            field.clone()
        });

        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(SECRET.into())));
        cx.simulate_keystrokes(window, "secondary-v");
        draw(cx, window);
        chat.update(cx, |chat, cx| {
            assert_eq!(field.read(cx).value(), SECRET);
            assert!(field.read(cx).presentation().is_masked());
            assert!(!field.read(cx).is_copyable());
            assert_eq!(chat.input.read(cx).value(), DRAFT);
            assert!(chat.hosts.take_outbox(0).is_empty(), "paste sent a command");
        });

        match exit {
            Exit::Enter => cx.simulate_keystrokes(window, "enter"),
            Exit::Cancel => click(cx, window, "broker-cancel"),
            Exit::Timeout => apply_frame(
                &chat,
                cx,
                json!({"type": "secret_prompts_updated", "revision": 11, "secretPrompts": []}),
            ),
        }
        draw(cx, window);
        let frames = chat.update(cx, |chat, cx| {
            assert!(chat.broker.is_none());
            assert!(matches!(chat.view, super::View::Inbox { open: None }));
            assert!(chat.is_open(0, "s1"));
            assert_eq!(field.read(cx).value(), "");
            assert_eq!(chat.input.read(cx).value(), DRAFT);
            chat.hosts.take_outbox(0)
        });
        if matches!(exit, Exit::Timeout) {
            assert!(frames.is_empty(), "timeout sent a command");
            assert!(
                VisualTestContext::from_window(window, cx)
                    .debug_bounds(ROW)
                    .is_none()
            );
            continue;
        }
        assert_eq!(frames.len(), 1);
        let answer = &frames[0];
        assert_eq!(answer["type"], "answer_secret_prompt");
        assert_eq!(answer["hostId"], "agent-server");
        assert_eq!(answer["dialogId"], DIALOG);
        if matches!(exit, Exit::Enter) {
            assert_eq!(answer["value"], SECRET);
            assert!(answer.get("cancelled").is_none());
        } else {
            assert_eq!(answer["cancelled"], true);
            assert!(answer.get("value").is_none());
        }
    }
}
