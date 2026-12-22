use super::*;
use crate::app::tests::{draw, open_chat};
use gpui_kit::{AppContext as _, Focusable as _, TestAppContext};
use gpui_widgets::shortcuts::{rebind, reset, reset_all};
use serde_json::json;

#[gpui_kit::test]
fn composer_dispatches_only_current_keys_and_keeps_text_input(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (window, chat) = open_chat(cx);
    cx.update(|cx| {
        load_from(&dir.path().join("shortcuts.json"), cx).unwrap();
        rebind("pick_model", "ctrl-shift-m", cx).unwrap();
        rebind("all_sessions", "ctrl-shift-l", cx).unwrap();
    });
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.take_outbox(0);
    });
    draw(cx, window);
    cx.update_window(window, |_, window, cx| {
        let input = chat.read(cx).input.read(cx).focus_handle(cx);
        input.focus(window, cx);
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
fn agent_slot_keys_survive_reload_and_reset(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shortcuts.json");
    let (window, chat) = open_chat(cx);
    cx.update(|cx| {
        load_from(&path, cx).unwrap();
        rebind("agent_1", "ctrl-alt-j", cx).unwrap();
        load_from(&path, cx).unwrap();
        assert_eq!(hint("agent_1", cx), "Ctrl+Alt+J");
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
        assert_eq!(hint("agent_1", cx), "Alt+1");
    });
}

#[gpui_kit::test]
fn a_file_with_one_key_for_each_action_is_converted_and_keeps_every_change(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shortcuts.json");
    fs::write(&path, r#"{"rename": "f3", "zoom_in": "ctrl-alt-="}"#).unwrap();
    cx.update(|cx| {
        gpui_kit::init(cx);
        load_from(&path, cx).unwrap();
        assert_eq!(hint("rename", cx), "F3");
        assert_eq!(hint("zoom_in", cx), "Ctrl+Alt+=");
        assert_eq!(hint("new_session", cx), "Ctrl+N");
    });
    let read = || serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap();
    let converted = json!({"rename": ["f3"], "zoom_in": ["ctrl-alt-="]});
    assert_eq!(read(), converted);
    cx.update(|cx| load_from(&path, cx).unwrap());
    assert_eq!(read(), converted);
}

#[gpui_kit::test]
fn an_unreadable_file_and_fixed_keys_leave_the_shortcuts_as_they_are(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shortcuts.json");
    cx.update(|cx| {
        gpui_kit::init(cx);
        fs::write(&path, "bad data").unwrap();
        assert!(load_from(&path, cx).is_err());
        assert!(rebind("pick_model", "ctrl-shift-m", cx).is_err());
        assert_eq!(hint("pick_model", cx), "Ctrl+M");
        assert_eq!(fs::read_to_string(&path).unwrap(), "bad data");
        fs::remove_file(&path).unwrap();
        load_from(&path, cx).unwrap();
        for key in ["ctrl-enter", "escape", "ctrl-v", "5"] {
            assert!(rebind("pick_model", key, cx).is_err(), "{key}");
        }
        assert!(!path.exists());
    });
}

#[gpui_kit::test]
fn a_tooltip_names_no_key_for_an_action_that_lost_its_key(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        gpui_kit::init(cx);
        load_from(&dir.path().join("shortcuts.json"), cx).unwrap();
        assert_eq!(
            with_key("Toggle diff", "toggle_diff", cx),
            "Toggle diff (Ctrl+D)"
        );
        rebind("toggle_sidebar", "ctrl-d", cx).unwrap();
        assert_eq!(with_key("Toggle diff", "toggle_diff", cx), "Toggle diff");
        assert!(list(cx).iter().all(|(key, _)| !key.is_empty()));
    });
}
