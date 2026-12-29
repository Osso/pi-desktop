use super::*;
use crate::app::tests::{apply_frame, build_attach_reply, draw, open_chat};
use gpui_kit::{AppContext as _, TestAppContext};
use serde_json::json;

#[gpui_kit::test]
fn restart_windows_remain_separate_and_claimed_until_restore(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    for text in ["one", "two"] {
        let (window, chat) = open_chat(cx);
        draw(cx, window);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                if text == "two" {
                    chat.select_agent(Some("helper".into()), cx);
                }
                chat.input
                    .update(cx, |input, cx| input.set_value(text, window, cx));
                assert_eq!(chat.input.read(cx).value(), text);
                chat.save_window(root.path(), cx).unwrap();
            });
        })
        .unwrap();
    }
    let saved = read_windows(root.path()).unwrap();
    assert_eq!(saved.len(), 2);
    assert!(read_windows(root.path()).unwrap().is_empty());
    let mut texts = Vec::new();
    for source in saved {
        let path = source.dir.clone();
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.leave_session(cx);
                chat.hosts.take_outbox(0);
                chat.swap_draft(window, cx);
                assert!(chat.composer.draft_owner.is_none());
                chat.restore_window(source, window, cx).unwrap();
                assert!(path.exists());
            })
        })
        .unwrap();
        draw(cx, window);
        assert!(path.exists());
        let attach = chat.update(cx, |chat, _| chat.hosts.take_outbox(0).remove(0));
        assert_eq!(attach["type"], "attach_session");
        assert_eq!(attach["sessionId"], "s1");
        apply_frame(
            &chat,
            cx,
            build_attach_reply(
                &attach["id"],
                "r1",
                json!({
                    "get_messages":{"messages":[]},
                    "get_agents":{"agents":[{"id":"helper", "displayName":"Helper", "agentType":"implement", "lifecycle":"running"}]}
                }),
            ),
        );
        draw(cx, window);
        assert!(!path.exists());
        texts.push(chat.read_with(cx, |chat, cx| {
            let text = chat.input.read(cx).value().to_string();
            let agent = chat.session.child.as_ref().map(|child| child.id.as_str());
            assert_eq!(agent, (text == "two").then_some("helper"));
            text
        }));
    }
    texts.sort();
    assert_eq!(texts, ["one", "two"]);
}

#[gpui_kit::test]
fn restart_keeps_stopped_worker_selected_without_starting_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.save_window(root.path(), cx).unwrap();
            chat.leave_session(cx);
            chat.hosts.take_outbox(0);
            let host = &mut chat.hosts.list[0];
            host.sessions[0] = crate::server::SessionSummary::from_value(&json!({
                "sessionId":"s1", "status":"ended", "owner":"server", "cwd":"/p"
            }))
            .unwrap();
            let saved = read_windows(root.path()).unwrap().pop().unwrap();
            chat.restore_window(saved, window, cx).unwrap();
            assert!(chat.is_open(0, "s1"));
            assert!(chat.session.worker_stopped);
            assert!(chat.hosts.take_outbox(0).is_empty());
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn restart_restores_only_the_matching_answer_without_sending_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (window, chat) = open_chat(cx);
    let questions =
        json!([{"question":"Fruit?", "multiSelect":true,"options":[{"label":"Apple"}]}]);
    chat.update(cx, |chat, cx| {
        chat.session
            .main
            .apply(&json!({"type":"extension_ui_request", "method":"questions",
            "id":"q1", "toolCallId":"call1", "questions":questions}));
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "1 x");
    crate::app::tests::questions::put_answer_image_on_clipboard(cx);
    cx.simulate_keystrokes(window, "secondary-v");
    chat.update(cx, |chat, cx| chat.save_window(root.path(), cx).unwrap());
    let saved = read_windows(root.path()).unwrap().pop().unwrap();
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.restore_window(saved, window, cx).unwrap();
            chat.hosts.take_outbox(0);
        });
    })
    .unwrap();
    for (revision, call, expected) in [(10, "different", false), (11, "call1", true)] {
        chat.update(cx, |chat, cx| {
            chat.hosts.receive(0, json!({"type":"question_updated", "revision":revision,
                "question":{"questionId":format!("s1:{call}"),"createdAt":20-revision, "sessionId":"s1",
                "state":"pending","review":"none", "toolCallId":call, "questions":questions}}));
            cx.notify();
        });
        draw(cx, window);
        chat.update(cx, |chat, cx| {
            let panel = chat.questions.as_ref().unwrap();
            assert_eq!(panel.form.is_selected(0, "Apple"), expected);
            assert_eq!(
                panel.inputs[0].read(cx).value(),
                if expected { "x" } else { "" }
            );
            assert_eq!(panel.images[0].len(), usize::from(expected));
            assert!(chat.hosts.take_outbox(0).is_empty());
        });
    }
}

#[gpui_kit::test]
fn restart_skips_approval_fields(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.session
            .main
            .apply(&json!({"type":"extension_ui_request", "method":"questions",
            "id":"q1", "toolCallId":"approval-1", "questions":[{"question":"Approve?"}]}));
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "x");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(
            chat.questions.as_ref().unwrap().inputs[0].read(cx).value(),
            "x"
        );
        assert!(chat.capture_question_draft(cx).is_none());
    });
}

#[gpui_kit::test]
fn restart_preserves_unreadable_snapshot(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("window-fixture");
    fs::create_dir(&dir).unwrap();
    let file = dir.join("snapshot.json");
    fs::write(&file, b"{incomplete").unwrap();
    let saved = read_windows(root.path()).unwrap().pop().unwrap();
    let (window, chat) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            assert!(chat.restore_window(saved, window, cx).is_err());
        })
    })
    .unwrap();
    draw(cx, window);
    assert_eq!(fs::read(file).unwrap(), b"{incomplete");
}

/// Two shutdowns: "first" is answered before the first one and not opened
/// again, "second" is answered before the second one.
#[gpui_kit::test]
fn a_second_restart_keeps_the_answer_that_was_not_opened_again(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let ask = |chat: &mut ChatView, id: &str| {
        chat.hosts.receive(0, json!({"type":"question_updated", "revision":10, "question":{
            "questionId":id, "sessionId":"other", "createdAt":10, "state":"pending", "review":"none",
            "toolCallId":id, "questions":[{"question":"Notes?"}]}}));
    };
    let mut saved = None;
    for (id, text) in [
        ("first", "a"),
        ("second", "b"),
        ("first", ""),
        ("second", ""),
    ] {
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                if let Some(saved) = saved.take() {
                    chat.restore_window(saved, window, cx).unwrap();
                }
                ask(chat, id);
                chat.open_next_question(cx);
            })
        })
        .unwrap();
        draw(cx, window);
        let expected = match text {
            "" => ["a", "b"][usize::from(id == "second")],
            _ => "",
        };
        chat.read_with(cx, |chat, cx| {
            let panel = chat.questions.as_ref().unwrap();
            assert_eq!(panel.form.request.id, id);
            assert_eq!(panel.inputs[0].read(cx).value(), expected);
        });
        if !text.is_empty() {
            cx.simulate_keystrokes(window, text);
        }
        chat.update(cx, |chat, cx| chat.save_window(root.path(), cx).unwrap());
        saved = read_windows(root.path()).unwrap().pop();
    }
}

/// The account left the hub file while its window was saved: that window opens
/// empty and is not read again, and its saved state stays on disk.
#[gpui_kit::test]
fn a_saved_window_of_a_removed_account_is_set_aside(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (window, chat) = open_chat(cx);
    let messages = cx
        .update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.save_window(root.path(), cx).unwrap();
            });
            let saved = read_windows(root.path()).unwrap().pop().unwrap();
            let file = saved.dir.join("snapshot.json");
            let text = fs::read_to_string(&file).unwrap();
            fs::write(&file, text.replace("\"hub\":\"", "\"hub\":\"removed-")).unwrap();
            chat.update(cx, |chat, cx| chat.restore_or_set_aside(saved, window, cx));
            window.notifications(cx).len()
        })
        .unwrap();
    assert_eq!(messages, 1);
    assert!(read_windows(root.path()).unwrap().is_empty());
    let kept = fs::read_dir(root.path()).unwrap().next().unwrap().unwrap();
    assert!(
        kept.file_name()
            .to_string_lossy()
            .starts_with("unrestored-")
    );
    let text = fs::read_to_string(kept.path().join("snapshot.json")).unwrap();
    assert!(text.contains("removed-"), "{text}");
}

#[gpui_kit::test]
fn a_restart_keeps_a_message_its_child_has_not_read(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let steer = json!({"agent":"helper", "text":"go on", "label":"go on", "arrives_as":2});
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let mut steer: Steered = serde_json::from_value(steer.clone()).unwrap();
        steer.owner = chat.session.selected.clone();
        chat.composer.steered.push(steer);
        chat.save_window(root.path(), cx).unwrap();
    });
    let saved = read_windows(root.path()).unwrap().pop().unwrap();
    let (next, restored) = open_chat(cx);
    cx.update_window(next, |_, window, cx| {
        restored.update(cx, |chat, cx| {
            chat.links.clear();
            chat.restore_window(saved, window, cx).unwrap();
            assert_eq!(chat.composer.steered.len(), 1);
            let kept = &chat.composer.steered[0];
            assert_eq!(kept.owner, chat.session.selected);
            assert_eq!(serde_json::to_value(kept).unwrap(), steer);
            assert!(
                chat.hosts.take_outbox(0).is_empty(),
                "nothing is sent again"
            );
        })
    })
    .unwrap();
    let _ = window;
}

#[gpui_kit::test]
fn task_delivery_survives_restart_even_if_a_composer_attachment_is_missing(
    cx: &mut TestAppContext,
) {
    use crate::app::tasks::delivery::Message;

    let root = tempfile::tempdir().unwrap();
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let paste = tempfile::NamedTempFile::new_in(root.path())
            .unwrap()
            .into_temp_path();
        chat.composer.files.push(paste.to_path_buf());
        chat.composer.pasted_images.retain(paste);
        let owner = chat.session.selected.clone().unwrap();
        chat.deliver_task_message(
            owner,
            Message::Ask {
                title: "Export reports".into(),
                request_id: "req-8".into(),
            },
            cx,
        );
        assert_eq!(chat.hosts.take_outbox(0).len(), 1);
        chat.save_window(root.path(), cx).unwrap();
    });
    let saved = read_windows(root.path()).unwrap().pop().unwrap();
    let image = fs::read_dir(&saved.dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .as_encoded_bytes()
                .starts_with(b"pi-clipboard-")
        })
        .unwrap();
    fs::remove_file(image).unwrap();

    let (window, restored) = open_chat(cx);
    cx.update_window(window, |_, window, cx| {
        restored.update(cx, |chat, cx| {
            chat.links.clear();
            let error = chat.restore_window(saved, window, cx).unwrap_err();
            assert!(error.to_string().contains("open pasted image"), "{error:#}");
            let mut deliveries = chat.tasks.deliveries.snapshot();
            let (owner, payload) = deliveries.next().unwrap();
            assert_eq!(owner, chat.session.selected.as_ref().unwrap());
            assert_eq!(
                serde_json::to_value(payload).unwrap(),
                json!({
                    "message":{"Ask":{"title":"Export reports","request_id":"req-8"}},
                    "issue":"Unconfirmed"
                })
            );
            assert!(deliveries.next().is_none());
            assert!(
                chat.hosts.take_outbox(0).is_empty(),
                "nothing is sent on restart"
            );
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_restored_session_waits_until_another_page_closes(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.restart.target = chat.session.selected.clone();
            chat.leave_session(cx);
            chat.open_new_session_page(Some(0), window, cx);
        })
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_input(window, "/work/typed");
    draw(cx, window);
    chat.read_with(cx, |chat, _| {
        assert!(chat.new_session_shown(), "the page stays");
        assert!(chat.session.selected.is_none());
    });
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| chat.close_new_session_page(window, cx))
    })
    .unwrap();
    draw(cx, window);
    assert!(chat.read_with(cx, |chat, _| chat.is_open(0, "s1")));
}
