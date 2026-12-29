use crate::app::tests::open_chat;
use gpui_kit::{AppContext as _, TestAppContext};

#[gpui_kit::test]
fn walkthrough_notes_survive_restart_per_task_and_step(cx: &mut TestAppContext) {
    let notes = vec![
        (
            "lt-one".into(),
            "start".into(),
            "  Keep this.\nNext line.".into(),
        ),
        ("lt-two".into(), "start".into(), "Another change".into()),
    ];
    let (window, chat) = open_chat(cx);
    let mut restored = cx
        .update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.restore_task_notes(notes.clone(), window, cx);
                chat.tasks.notes(cx)
            })
        })
        .unwrap();
    restored.sort();
    assert_eq!(restored, notes);
}
