//! `@` tokens are plain text: Enter sends them as typed.

use super::*;

#[gpui_kit::test]
fn enter_sends_an_at_token_as_typed_even_when_a_local_file_matches(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fixture_file(dir.path(), "report.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.hosts.list[0].sessions[0].cwd = dir.path().display().to_string();
    });
    draw(cx, window);
    cx.simulate_input(window, "Review @rep");
    cx.simulate_keystrokes(window, "enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let messages: Vec<_> = frames
        .iter()
        .map(|frame| &frame["command"])
        .filter(|command| command["type"] == "prompt")
        .map(|command| command["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages, ["Review @rep"]);
}
