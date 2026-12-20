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
