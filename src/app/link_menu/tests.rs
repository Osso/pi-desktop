//! Right-click on a link copies its address.

use crate::app::ChatView;
use crate::app::tests::{draw, open_chat};
use gpui_kit::test::TestQueryExt as _;
use gpui_kit::{
    AnyWindowHandle, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, point, px,
};
use serde_json::{Value, json};

fn show_messages(
    cx: &mut TestAppContext,
    messages: &[Value],
) -> (AnyWindowHandle, Entity<ChatView>) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        for message in messages {
            chat.apply_rpc(json!({"type": "message_end", "message": message}), cx);
        }
        cx.notify();
    });
    draw(cx, window);
    (window, chat)
}

fn message(role: &str, text: &str) -> Value {
    json!({"role": role, "timestamp": 1_798_000_000_000_i64,
        "content": [{"type": "text", "text": text}]})
}

fn text_start(visual: &mut VisualTestContext, selector: &'static str) -> Point<Pixels> {
    let bounds = visual.debug_bounds(selector).expect("message text");
    point(bounds.left() + px(24.), bounds.center().y)
}

fn right_click(visual: &mut VisualTestContext, at: Point<Pixels>) {
    visual.simulate_mouse_move(at, None, Modifiers::default());
    visual.run_until_parked();
    visual.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    visual.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    visual.run_until_parked();
}

fn has_item(visual: &mut VisualTestContext, label: &str) -> bool {
    visual.update(|window, _| !window.find_all_by_label(label).is_empty())
}

fn choose_copy_link(visual: &mut VisualTestContext) -> Option<String> {
    let item = visual.update(|window, _| window.find_by_label("Copy link").bounds().center());
    visual.simulate_click(item, Modifiers::default());
    visual.run_until_parked();
    visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

#[gpui_kit::test]
fn a_right_click_on_a_link_copies_its_address_and_does_not_open_it(cx: &mut TestAppContext) {
    let reply = message(
        "assistant",
        "[the documentation](https://example.com/a?b=1&c=2)",
    );
    let (window, _chat) = show_messages(cx, &[reply]);
    let mut visual = VisualTestContext::from_window(window, cx);
    let link = text_start(&mut visual, "message-text-0");
    right_click(&mut visual, link);
    assert_eq!(
        choose_copy_link(&mut visual).as_deref(),
        Some("https://example.com/a?b=1&c=2")
    );
    assert_eq!(cx.opened_url(), None);
}

#[gpui_kit::test]
fn a_right_click_on_plain_text_opens_no_link_menu(cx: &mut TestAppContext) {
    let (window, _chat) = show_messages(cx, &[message("assistant", "no address in this text")]);
    let mut visual = VisualTestContext::from_window(window, cx);
    let text = text_start(&mut visual, "message-text-0");
    right_click(&mut visual, text);
    assert!(!has_item(&mut visual, "Copy link"));
}

#[gpui_kit::test]
fn a_link_in_the_users_message_adds_copy_link_to_the_rollback_menu(cx: &mut TestAppContext) {
    let (window, _chat) = show_messages(
        cx,
        &[message(
            "user",
            "[the documentation](https://example.com/u)",
        )],
    );
    let mut visual = VisualTestContext::from_window(window, cx);
    let link = text_start(&mut visual, "user-text-0");
    right_click(&mut visual, link);
    assert!(has_item(&mut visual, "Roll back to this message"));
    assert_eq!(
        choose_copy_link(&mut visual).as_deref(),
        Some("https://example.com/u")
    );
}

#[gpui_kit::test]
fn the_pointer_can_jump_from_a_lower_link_to_an_upper_one(cx: &mut TestAppContext) {
    let (window, _chat) = show_messages(
        cx,
        &[
            message("assistant", "[the upper address](https://example.com/up)"),
            message("assistant", "[the lower address](https://example.com/down)"),
        ],
    );
    let mut visual = VisualTestContext::from_window(window, cx);
    let upper = text_start(&mut visual, "message-text-0");
    let lower = text_start(&mut visual, "message-text-1");
    visual.simulate_mouse_move(lower, None, Modifiers::default());
    visual.run_until_parked();
    right_click(&mut visual, upper);
    assert_eq!(
        choose_copy_link(&mut visual).as_deref(),
        Some("https://example.com/up")
    );
}
