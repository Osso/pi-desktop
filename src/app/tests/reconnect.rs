use super::*;

#[gpui_kit::test]
fn reconnect_only_consumes_a_new_echo_of_the_interrupted_prompt(cx: &mut TestAppContext) {
    for (previous, recovered, draft) in [
        (0, 1, "another draft"),
        (0, 0, "another draft\n\na"),
        (1, 1, "another draft\n\na"),
        (1, 2, "another draft"),
    ] {
        let (window, chat) = open_chat(cx);
        let prompt = json!({"role":"user","content":"a"});
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            for _ in 0..previous {
                chat.apply_rpc(json!({"type":"message_end","message":prompt}), cx);
            }
            assert_eq!(chat.session.main.typed_prompts().count(), previous);
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "a enter");
        let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert!(sent.iter().any(|frame| frame["command"]["message"] == "a"));
        for status in ["offline", "online"] {
            let machine = json!({"hostId":"agent-server","status":status});
            apply_frame(
                &chat,
                cx,
                json!({"type":"machine_updated","machine":machine}),
            );
            draw(cx, window);
        }
        chat.update(cx, |chat, _| {
            chat.restore_to_composer("another draft".into())
        });
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let attach = frames
            .iter()
            .find(|frame| frame["type"] == "attach_session")
            .unwrap();
        let history = json!({"messages":vec![prompt;recovered]});
        let reply = json!({"mode":"control","runtimeInstanceId":"r1","firstSequence":1,"snapshot":{"get_messages":history}});
        apply_frame(&chat, cx, ok(&attach["id"], "attach_session", reply));
        draw(cx, window);
        chat.update(cx, |chat, cx| {
            assert_eq!(chat.session.main.typed_prompts().count(), recovered);
            assert!(!chat.composer_pending());
            assert_eq!(chat.input.read(cx).value(), draft);
            assert!(
                !chat
                    .hosts
                    .take_outbox(0)
                    .iter()
                    .any(|frame| frame["command"]["type"] == "prompt")
            );
        });
    }
}
