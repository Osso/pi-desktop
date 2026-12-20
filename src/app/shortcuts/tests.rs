use super::*;
use crate::app::tests::{draw, open_chat};
use gpui_kit::{AppContext as _, Focusable as _, TestAppContext};
use serde_json::json;

fn key(name: &'static str) -> Keystroke {
    Keystroke::parse(name).unwrap()
}

#[gpui_kit::test]
fn composer_dispatches_only_current_keys_and_keeps_text_input(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (window, chat) = open_chat(cx);
    cx.update(|cx| {
        load_from(dir.path().join("shortcuts.json"), cx).unwrap();
        rebind("pick_model", &key("ctrl-shift-m"), cx).unwrap();
        rebind("all_sessions", &key("ctrl-shift-l"), cx).unwrap();
    });
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.take_outbox(0);
    });
    draw(cx, window);
    cx.update_window(window, |_, window, cx| {
        chat.read(cx)
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-m ctrl-l x y backspace");
    chat.update(cx, |chat, cx| {
        assert!(chat.sessions_view().is_none());
        assert!(chat.hosts.take_outbox(0).is_empty());
        assert_eq!(chat.input.read(cx).value().to_string(), "x");
    });
    cx.simulate_keystrokes(window, "ctrl-shift-m");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["command"]["type"], "get_available_models");
    cx.simulate_keystrokes(window, "ctrl-shift-l");
    chat.read_with(cx, |chat, _| assert!(chat.sessions_view().is_some()));
    cx.update(|cx| reset("all_sessions", cx).unwrap());
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-shift-l");
    chat.read_with(cx, |chat, _| assert!(chat.sessions_view().is_some()));
    cx.simulate_keystrokes(window, "ctrl-l");
    chat.read_with(cx, |chat, _| assert!(chat.sessions_view().is_none()));
}

#[gpui_kit::test]
fn slot_keys_survive_reload_and_reset_together(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shortcuts.json");
    let (window, chat) = open_chat(cx);
    cx.update(|cx| {
        load_from(path.clone(), cx).unwrap();
        rebind("agent_1", &key("ctrl-alt-j"), cx).unwrap();
        rebind("session_1", &key("ctrl-alt-s"), cx).unwrap();
        cx.remove_global::<Runtime>();
        load_from(path.clone(), cx).unwrap();
        assert_eq!(label_for("agent_1", cx), "Ctrl+Alt+J");
        assert!(pressed(&key("ctrl-1"), cx).is_none());
        assert!(matches!(
            pressed(&key("ctrl-alt-s"), cx),
            Some(Route::Session(1))
        ));
    });
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.agents.load(&[json!({"id":"helper", "displayName":"helper", "agentType":"implement", "lifecycle":"running", "revision":1})]);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "alt-1");
    chat.read_with(cx, |chat, _| assert!(chat.session.child.is_none()));
    cx.simulate_keystrokes(window, "ctrl-alt-j");
    chat.read_with(cx, |chat, _| {
        assert_eq!(chat.session.child.as_ref().unwrap().id, "helper")
    });
    cx.update(|cx| {
        reset_all(cx).unwrap();
        assert!(list(cx).iter().all(|entry| !entry.modified));
        assert_eq!(label_for("agent_1", cx), "Alt+1");
        assert_eq!(label_for("session_1", cx), "Ctrl+1");
    });
    assert_eq!(fs::read_to_string(path).unwrap(), "{}");
}

#[gpui_kit::test]
fn rejected_keys_and_failed_writes_leave_shortcuts_unchanged(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shortcuts.json");
    cx.update(|cx| {
        gpui_kit::init(cx);
        fs::write(&path, "bad data").unwrap();
        assert!(load_from(path.clone(), cx).is_err());
        assert!(rebind("pick_model", &key("ctrl-shift-m"), cx).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "bad data");
        fs::remove_file(&path).unwrap();
        load_from(path.clone(), cx).unwrap();
        for name in [
            "ctrl-p",
            "ctrl-+",
            "alt-1",
            "x",
            "shift-x",
            "ctrl-enter",
            "secondary-v",
        ] {
            let stroke = Keystroke::parse_with_os(name, cx.platform_info().os).unwrap();
            assert!(rebind("pick_model", &stroke, cx).is_err(), "{name}");
        }
        assert!(!path.exists());
        fs::create_dir(&path).unwrap();
        assert!(rebind("pick_model", &key("ctrl-shift-m"), cx).is_err());
        assert_eq!(label_for("pick_model", cx), "Ctrl+M");
    });
}
