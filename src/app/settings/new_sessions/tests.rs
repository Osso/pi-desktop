use crate::app::ChatView;
use crate::app::tests::{apply_frame, draw, open_chat};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ElementId, Entity, TestAppContext, VisualTestContext,
};
use serde_json::{Value, json};

const MODEL: (&str, usize) = ("default-model", 0);
const THINKING: (&str, usize) = ("default-thinking", 0);

fn requests(chat: &Entity<ChatView>, cx: &mut TestAppContext) -> Vec<Value> {
    let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    sent.into_iter()
        .filter(|frame| {
            (frame["type"].as_str()).is_some_and(|kind| kind.ends_with("default_model"))
        })
        .collect()
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    draw(cx, window);
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    draw(cx, window);
}

fn open_page(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>, Value) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.toggle_settings(cx);
    });
    assert!(requests(&chat, cx).is_empty(), "General reads no models");
    click(cx, window, ("settings-page", 2_usize));
    let [request]: [Value; 1] = requests(&chat, cx).try_into().unwrap();
    assert_eq!(request["type"], "get_default_model");
    assert_eq!(request["hostId"], "agent-server");
    (window, chat, request)
}

fn defaults(model: &str, level: &str) -> Value {
    json!({"provider": "codex", "modelId": model, "thinkingLevel": level, "models": [
        {"provider": "codex", "id": "large", "name": "Large", "thinkingLevels": ["off", "low", "high"]},
        {"provider": "proxy", "id": "small", "name": "Small", "thinkingLevels": ["off", "low"]},
    ]})
}

fn reply(chat: &Entity<ChatView>, cx: &mut TestAppContext, request: &Value, data: Value) {
    let reply = json!({"type": "response", "id": request["id"], "success": true, "data": data});
    apply_frame(chat, cx, reply);
}

fn fail(chat: &Entity<ChatView>, cx: &mut TestAppContext, request: &Value, code: &str) {
    let error = json!({"code": code, "message": "No such model"});
    let reply = json!({"type": "response", "id": request["id"], "success": false, "error": error});
    apply_frame(chat, cx, reply);
}

fn has(cx: &mut TestAppContext, window: AnyWindowHandle, id: (&'static str, usize)) -> bool {
    draw(cx, window);
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

/// Open the menu of `button` and pick its entry `down` rows below the top.
fn pick(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    button: (&'static str, usize),
    down: usize,
) {
    click(cx, window, button);
    for _ in 0..=down {
        cx.simulate_keystrokes(window, "down");
    }
    cx.simulate_keystrokes(window, "enter");
    draw(cx, window);
}

fn error(chat: &Entity<ChatView>, cx: &mut TestAppContext) -> Option<String> {
    chat.read_with(cx, |chat, _| chat.hosts.list[0].default_model.error.clone())
}

#[gpui_kit::test]
fn picking_a_model_or_a_level_changes_only_that_default(cx: &mut TestAppContext) {
    let (window, chat, request) = open_page(cx);
    assert!(!has(cx, window, MODEL), "nothing to pick before the reply");
    reply(&chat, cx, &request, defaults("large", "high"));

    pick(cx, window, MODEL, 1);
    let [change]: [Value; 1] = requests(&chat, cx).try_into().unwrap();
    assert_eq!(
        change,
        json!({"type": "set_default_model", "id": change["id"], "hostId": "agent-server",
               "provider": "proxy", "modelId": "small"})
    );
    // One change at a time: the menus wait for the reply.
    pick(cx, window, THINKING, 0);
    assert!(requests(&chat, cx).is_empty());
    reply(&chat, cx, &change, defaults("large", "high"));

    pick(cx, window, THINKING, 1);
    let [change]: [Value; 1] = requests(&chat, cx).try_into().unwrap();
    assert_eq!(
        change,
        json!({"type": "set_default_model", "id": change["id"], "hostId": "agent-server",
               "thinkingLevel": "low"})
    );
}

#[gpui_kit::test]
fn a_refused_change_keeps_the_values_and_says_why(cx: &mut TestAppContext) {
    let (window, chat, request) = open_page(cx);
    reply(&chat, cx, &request, defaults("large", "high"));
    pick(cx, window, MODEL, 1);
    let [change]: [Value; 1] = requests(&chat, cx).try_into().unwrap();
    fail(&chat, cx, &change, "unknown_model");
    assert!(error(&chat, cx).unwrap().contains("No such model"));
    assert!(has(cx, window, MODEL));
    let mut visual = VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("default-model-error-0").is_some());
}

#[gpui_kit::test]
fn an_older_server_is_named_as_the_reason(cx: &mut TestAppContext) {
    let (window, chat, request) = open_page(cx);
    fail(&chat, cx, &request, "unknown_command");
    assert!(error(&chat, cx).unwrap().contains("too old"));
    assert!(!has(cx, window, MODEL));
}

#[gpui_kit::test]
fn defaults_that_are_not_set_can_be_set(cx: &mut TestAppContext) {
    let (window, chat, request) = open_page(cx);
    let mut data = defaults("large", "high");
    for key in ["provider", "modelId", "thinkingLevel"] {
        data[key] = Value::Null;
    }
    reply(&chat, cx, &request, data);
    pick(cx, window, THINKING, 0);
    let [change]: [Value; 1] = requests(&chat, cx).try_into().unwrap();
    assert_eq!(change["thinkingLevel"], crate::footer::THINKING_LEVELS[0]);
}
