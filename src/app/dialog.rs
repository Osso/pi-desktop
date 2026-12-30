//! The extension dialog panel above the composer: `select` (tool approval,
//! `/approvals`, `/sandbox`), `confirm`, `input` and `editor`.
//!
//! Keys: ↑/↓ or 1-9 pick a `select` option, Enter answers, Esc cancels;
//! y/n answer a `confirm`; Ctrl+Enter submits an `editor`.

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::{Button, Palette, list_row};
use serde_json::Value;

use super::{ChatView, image_view::LinkOrigin, selectable_text};
use crate::dialog::{Dialog, DialogKind};

pub(super) struct DialogPanel {
    dialog: Dialog,
    broker: Option<crate::server::SecretPrompt>,
    /// Highlighted `select` option.
    selected: usize,
    focus: FocusHandle,
    text: Option<TextEntry>,
    _subscriptions: Vec<Subscription>,
}

enum TextEntry {
    Input(Entity<InputState>),
    Editor(Entity<TextareaState>),
}

impl ChatView {
    /// Give the keyboard to the open dialog (its text field, else the panel);
    /// false when none is open.
    pub(super) fn focus_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(panel) = &self.session.dialog else {
            return false;
        };
        match &panel.text {
            Some(TextEntry::Input(input)) => input.update(cx, |input, cx| input.focus(window, cx)),
            Some(TextEntry::Editor(editor)) => {
                editor.update(cx, |editor, cx| editor.focus(window, cx))
            }
            None => panel.focus.focus(window, cx),
        }
        true
    }

    fn broker_prompt(&self) -> Option<&crate::server::SecretPrompt> {
        let selected = self.session.selected.as_ref()?;
        self.hosts.list[selected.host]
            .secret_prompts
            .iter()
            .find(|prompt| {
                prompt.session_id == selected.session_id
                    && prompt.broker.is_some()
                    && !self
                        .hosts
                        .secret_answer_in_flight(selected.host, &prompt.dialog_id)
            })
    }

    fn displayed_broker(&self) -> Option<&crate::server::SecretPrompt> {
        self.session.dialog.as_ref()?.broker.as_ref()
    }

    /// Rebuild the dialog panel when the active dialog changed.
    pub(super) fn sync_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prompt) = self.broker_prompt() {
            if self.displayed_broker() != Some(prompt) {
                self.session.dialog = Some(open_broker(prompt.clone(), window, cx));
            }
            return;
        }
        let active = self.session.main.active_dialog();
        let panel = self.session.dialog.as_ref();
        if let Some(TextEntry::Input(input)) = panel
            .filter(|p| p.broker.is_some())
            .and_then(|p| p.text.as_ref())
        {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        } else if active.map(|d| &d.id) == panel.map(|p| &p.dialog.id) {
            return;
        }
        let closed = self.session.dialog.is_some();
        self.session.dialog = active.cloned().map(|dialog| open_panel(dialog, window, cx));
        if closed && self.session.dialog.is_none() && self.picker.is_none() {
            // pi dismissed the dialog: give the keyboard back to the composer.
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn finish_dialog(&mut self, response: Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &self.session.dialog else {
            return;
        };
        if self
            .session
            .main
            .active_dialog()
            .is_none_or(|active| active.id != panel.dialog.id)
        {
            cx.notify();
            return;
        }
        self.session.main.close_dialog(&panel.dialog.id);
        self.session.dialog = None;
        self.send(response, cx);
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// The answer for Enter, or for the Answer button.
    fn dialog_answer(&self, cx: &App) -> Option<Value> {
        let panel = self.session.dialog.as_ref()?;
        let dialog = &panel.dialog;
        match (&dialog.kind, &panel.text) {
            (DialogKind::Select { .. }, _) => dialog.select_response(panel.selected),
            (DialogKind::Confirm { .. }, _) => Some(dialog.confirm_response(true)),
            (_, Some(TextEntry::Input(input))) => {
                Some(dialog.text_response(&input.read(cx).value()))
            }
            (_, Some(TextEntry::Editor(editor))) => {
                Some(dialog.text_response(&editor.read(cx).value()))
            }
            _ => None,
        }
    }

    fn finish_broker(&mut self, cancel: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &self.session.dialog else {
            return;
        };
        let Some(TextEntry::Input(input)) = &panel.text else {
            return;
        };
        let Some(selected) = &self.session.selected else {
            return;
        };
        if panel.broker.as_ref() != self.broker_prompt() {
            return;
        }
        let value = (!cancel).then(|| input.read(cx).value().to_string());
        if let Err(error) = self
            .hosts
            .answer_secret_prompt(selected.host, &panel.dialog.id, value)
        {
            self.session_action_errors.push(error);
        } else {
            input.update(cx, |input, cx| input.set_value("", window, cx));
            self.session.dialog = None;
            self.flush(cx);
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn answer_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.displayed_broker().is_some() {
            self.finish_broker(false, window, cx);
        } else if let Some(response) = self.dialog_answer(cx) {
            self.finish_dialog(response, window, cx);
        }
    }

    /// Esc (see `ChatView::render`) or Cancel.
    pub(super) fn cancel_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.displayed_broker().is_some() {
            self.finish_broker(true, window, cx);
        } else if let Some(response) = self
            .session
            .dialog
            .as_ref()
            .map(|p| p.dialog.cancel_response())
        {
            self.finish_dialog(response, window, cx);
        }
    }

    fn on_dialog_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.session.dialog.as_mut() else {
            return;
        };
        let key = event.keystroke.key.as_str();
        let m = &event.keystroke.modifiers;
        let ctrl = m.control;
        // Modified keys belong to text fields and app shortcuts, except Ctrl+Enter.
        if m.alt || m.platform || m.function || (ctrl && key != "enter") {
            return;
        }
        match (&panel.dialog.kind, key) {
            (DialogKind::Editor { .. }, "enter") if ctrl => self.answer_dialog(window, cx),
            (DialogKind::Editor { .. } | DialogKind::Input { .. }, _) => return,
            (DialogKind::Select { .. }, "up") => {
                panel.selected = panel.selected.saturating_sub(1);
            }
            (DialogKind::Select { options }, "down") => {
                panel.selected = (panel.selected + 1).min(options.len().saturating_sub(1));
            }
            (DialogKind::Select { .. }, digit) if digit.len() == 1 => {
                let Some(index) = digit.parse::<usize>().ok().and_then(|n| n.checked_sub(1)) else {
                    return;
                };
                if let Some(response) = panel.dialog.select_response(index) {
                    self.finish_dialog(response, window, cx);
                }
            }
            (DialogKind::Confirm { .. }, "y") => {
                let response = panel.dialog.confirm_response(true);
                self.finish_dialog(response, window, cx);
            }
            (DialogKind::Confirm { .. }, "n") => {
                let response = panel.dialog.confirm_response(false);
                self.finish_dialog(response, window, cx);
            }
            (_, "enter") => self.answer_dialog(window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn render_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.session.dialog.as_ref()?;
        let view = cx.weak_entity();
        let dialog_text = |part, text| {
            selectable_text(
                format!("dialog-{}-{part}", panel.dialog.id),
                text,
                &view,
                &LinkOrigin::Session,
            )
        };
        let broker = panel.broker.as_ref().and_then(|p| p.broker.as_ref());
        let body = match (&panel.dialog.kind, &panel.text) {
            (DialogKind::Select { options }, _) => Self::render_dialog_options(panel, options, cx),
            (DialogKind::Confirm { message }, _) => {
                dialog_text("message", message).into_any_element()
            }
            (DialogKind::Input { secret, .. }, Some(TextEntry::Input(input))) => {
                let reveal = *secret && broker.is_none();
                super::field::field(dialog_input(input, reveal), input, cx).into_any_element()
            }
            (_, Some(TextEntry::Editor(editor))) => {
                super::field::field(Textarea::new(editor), editor, cx).into_any_element()
            }
            _ => div().into_any_element(),
        };
        let (answer, cancel) = match panel.dialog.kind {
            DialogKind::Confirm { .. } => ("Yes", "No"),
            _ if broker.is_some() => ("Send to broker", "Cancel"),
            _ => ("Answer", "Cancel"),
        };
        let confirm = matches!(panel.dialog.kind, DialogKind::Confirm { .. });
        Some(
            super::header::panel(cx)
                .id(&panel.focus)
                .track_focus(&panel.focus)
                .capture_key_down(cx.listener(Self::on_dialog_key))
                .gap_3()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .debug_selector(|| "dialog-title".into())
                        .child(dialog_text("title", &panel.dialog.title)),
                )
                .when_some(broker, |panel, broker| {
                    panel.child(
                        v_flex()
                            .gap_1()
                            .debug_selector(|| "broker-context".into())
                            .child(format!("Host: {}", broker.host_id))
                            .child(format!("Command: {}", broker.command))
                            .child(format!("Purpose: {}", broker.purpose)),
                    )
                })
                .child(body)
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("dialog-cancel")
                                .label(cancel)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    match this.session.dialog.as_ref() {
                                        Some(panel) if confirm => {
                                            let response = panel.dialog.confirm_response(false);
                                            this.finish_dialog(response, window, cx);
                                        }
                                        _ => this.cancel_dialog(window, cx),
                                    }
                                })),
                        )
                        .child(
                            Button::new("dialog-answer")
                                .label(answer)
                                .primary()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.answer_dialog(window, cx)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
    fn render_dialog_options(
        panel: &DialogPanel,
        options: &[String],
        cx: &Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        v_flex()
            .gap_1()
            .children(options.iter().enumerate().map(|(ix, option)| {
                let selected = ix == panel.selected;
                list_row(("dialog-option", ix), &palette, option.clone(), selected)
                    .debug_selector(move || format!("dialog-option-{ix}"))
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .child(option_label(ix, option))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(panel) = this.session.dialog.as_mut() {
                            panel.selected = ix;
                        }
                        this.answer_dialog(window, cx);
                    }))
            }))
            .into_any_element()
    }
}

pub(super) fn option_label(index: usize, label: &str) -> String {
    match index {
        0..9 => format!("{}  {label}", index + 1),
        _ => label.to_owned(),
    }
}

/// An `input` dialog's field; a secret one has the show/hide password button.
fn dialog_input(input: &Entity<InputState>, secret: bool) -> Input {
    Input::new(input).when(secret, |input| input.mask_toggle())
}

fn open_broker(
    prompt: crate::server::SecretPrompt,
    window: &mut Window,
    cx: &mut Context<ChatView>,
) -> DialogPanel {
    let dialog = Dialog {
        id: prompt.dialog_id.clone(),
        title: "Secrets Broker".into(),
        kind: DialogKind::Input {
            placeholder: String::new(),
            secret: true,
        },
    };
    let mut panel = open_panel(dialog, window, cx);
    panel.broker = Some(prompt);
    panel
}

fn open_panel(dialog: Dialog, window: &mut Window, cx: &mut Context<ChatView>) -> DialogPanel {
    let focus = cx.focus_handle();
    let mut subscriptions = Vec::new();
    let text = match &dialog.kind {
        DialogKind::Input {
            placeholder,
            secret,
        } => {
            let (input, subscription) = open_dialog_input(placeholder.clone(), *secret, window, cx);
            subscriptions.push(subscription);
            Some(TextEntry::Input(input))
        }
        DialogKind::Editor { prefill } => {
            let editor = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 16));
            editor.update(cx, |editor, cx| {
                editor.set_value(prefill.clone(), window, cx);
                editor.focus(window, cx);
            });
            Some(TextEntry::Editor(editor))
        }
        DialogKind::Select { .. } | DialogKind::Confirm { .. } => {
            focus.focus(window, cx);
            None
        }
    };
    DialogPanel {
        dialog,
        broker: None,
        selected: 0,
        focus,
        text,
        _subscriptions: subscriptions,
    }
}

fn open_dialog_input(
    placeholder: String,
    secret: bool,
    window: &mut Window,
    cx: &mut Context<ChatView>,
) -> (Entity<InputState>, Subscription) {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .masked(secret)
    });
    let subscription =
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.answer_dialog(window, cx);
            }
        });
    input.update(cx, |input, cx| input.focus(window, cx));
    (input, subscription)
}

#[cfg(test)]
mod tests {
    use super::TextEntry;
    use gpui_kit::component::input::InputState;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Context, Entity, Focusable as _, IntoElement,
        ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext, Window, div,
        point, px,
    };
    use serde_json::json;

    use super::dialog_input;
    use crate::app::tests::{draw, open_chat, open_test_window};

    #[test]
    fn option_labels_show_only_available_digit_shortcuts() {
        assert_eq!(super::option_label(0, "First"), "1  First");
        assert_eq!(super::option_label(8, "Ninth"), "9  Ninth");
        assert_eq!(super::option_label(9, "Tenth"), "Tenth");
    }

    /// An `input` dialog's field alone, masked as a secret one starts.
    struct Field {
        input: Entity<InputState>,
        secret: bool,
    }

    impl Render for Field {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(dialog_input(&self.input, self.secret).id("field"))
        }
    }

    fn open_field(cx: &mut TestAppContext, secret: bool) -> AnyWindowHandle {
        let (window, _) = open_test_window(cx, move |window, cx| {
            let input = cx.new(|cx| InputState::new(window, cx).masked(secret));
            cx.new(|_| Field { input, secret })
        });
        window
    }

    #[gpui_kit::test]
    fn replacing_a_select_dialog_during_a_click_does_not_answer_the_new_dialog(
        cx: &mut TestAppContext,
    ) {
        for repaint in [true, false] {
            check_dismissed_select_click(cx, repaint);
        }
    }

    fn check_dismissed_select_click(cx: &mut TestAppContext, repaint: bool) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear(); // Keep outgoing responses in the test hub.
            for (id, option) in [("color", "Blue"), ("size", "Small")] {
                chat.session.main.apply(
                    &json!({"type":"extension_ui_request", "method":"select", "id":id,
                    "title":id, "options":[option]}),
                );
            }
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let at = visual.debug_bounds("dialog-option-0").unwrap().center();
        let dismiss = |chat: &mut super::ChatView, cx: &mut Context<super::ChatView>| {
            chat.apply_rpc(json!({"type":"extension_ui_dismiss", "id":"color"}), cx);
            cx.notify();
        };
        if repaint {
            visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
            chat.update(&mut visual, dismiss);
            draw(&mut visual, window);
            assert!(
                visual
                    .debug_bounds("dialog-option-0")
                    .unwrap()
                    .contains(&at)
            );
            visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
        } else {
            crate::app::tests::click_before_repaint(cx, window, &chat, at, dismiss);
        }
        assert_select_after_dismiss(&mut visual, window, &chat, at);
    }

    fn assert_select_after_dismiss(
        visual: &mut VisualTestContext,
        window: AnyWindowHandle,
        chat: &Entity<super::ChatView>,
        at: gpui_kit::Point<gpui_kit::Pixels>,
    ) {
        chat.update(visual, |chat, _| {
            assert!(
                chat.hosts.take_outbox(0).is_empty(),
                "the old press must send no response"
            );
            assert_eq!(chat.session.main.active_dialog().unwrap().id, "size");
        });
        draw(visual, window);
        visual.simulate_click(at, Default::default());
        chat.update(visual, |chat, _| {
            let frames = chat.hosts.take_outbox(0);
            assert_eq!(frames.len(), 1);
            assert_eq!(
                frames[0]["command"],
                json!({"type":"extension_ui_response","id":"size","value":"Small"})
            );
        });
    }

    /// An editor dialog takes the keyboard by default: plain Enter inserts
    /// a newline, Ctrl+Enter answers with exactly one multiline response.
    #[gpui_kit::test]
    fn an_editor_dialog_enter_newlines_and_ctrl_enter_answers_multiline(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear(); // Keep outgoing responses in the test hub.
            chat.session.main.apply(&json!({
                "type": "extension_ui_request", "method": "editor", "id": "notes",
                "title": "Edit notes", "prefill": "",
            }));
            cx.notify();
        });
        draw(cx, window);
        cx.update_window(window, |_, window, cx| {
            let editor = match &chat.read(cx).session.dialog.as_ref().unwrap().text {
                Some(TextEntry::Editor(editor)) => editor.clone(),
                _ => panic!("expected an editor field"),
            };
            assert!(editor.read(cx).focus_handle(cx).is_focused(window));
        })
        .unwrap();
        cx.simulate_keystrokes(window, "a enter b ctrl-enter");
        chat.update(cx, |chat, _| {
            let frames = chat.hosts.take_outbox(0);
            assert_eq!(frames.len(), 1, "{frames:?}");
            assert_eq!(
                frames[0]["command"],
                json!({"type": "extension_ui_response", "id": "notes", "value": "a\nb"})
            );
            assert!(chat.session.dialog.is_none());
            assert!(chat.session.main.active_dialog().is_none());
        });
    }

    #[gpui_kit::test]
    fn broker_paste_is_masked_and_sent_only_to_the_server(cx: &mut TestAppContext) {
        for action in ["enter", "escape", "timeout"] {
            let (window, chat) = open_chat(cx);
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts.receive(0, json!({"type":"secret_prompts_updated","revision":10,
                    "secretPrompts":[{"sessionId":"s1","dialogId":"broker-secret-test","hostId":"agent-server",
                    "title":"secrets-broker-admin recover","createdAt":"2026-12-30T13:00:00.000Z",
                    "broker":{"hostId":"agent-server","command":"secrets-broker-admin recover","purpose":"Dummy purpose"}}]}));
                cx.notify();
            });
            draw(cx, window);
            let field = chat.read_with(cx, |chat, cx| {
                let panel = chat.session.dialog.as_ref().unwrap();
                let Some(TextEntry::Input(input)) = &panel.text else {
                    panic!("missing broker input")
                };
                assert!(input.read(cx).is_masked());
                input.clone()
            });
            let dummy = "dummy Ω phrase";
            cx.update(|cx| {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(dummy.into()))
            });
            cx.simulate_keystrokes(window, "secondary-v");
            draw(cx, window);
            chat.read_with(cx, |chat, cx| {
                assert_eq!(field.read(cx).value(), dummy);
                assert_eq!(chat.input.read(cx).value(), "");
            });
            if action == "timeout" {
                chat.update(cx, |chat, cx| {
                    chat.hosts.receive(
                        0,
                        json!({"type":"secret_prompts_updated","revision":11,"secretPrompts":[]}),
                    );
                    cx.notify();
                });
            } else {
                cx.simulate_keystrokes(window, action);
            }
            draw(cx, window);
            chat.update(cx, |chat, cx| {
                assert!(chat.session.dialog.is_none(), "{action}");
                assert_eq!(chat.input.read(cx).value(), "");
                let frames = chat.hosts.take_outbox(0);
                assert_eq!(field.read(cx).value(), "");
                if action == "timeout" {
                    assert!(frames.is_empty());
                    return;
                }
                assert_eq!(frames.len(), 1);
                let frame = &frames[0];
                assert_eq!(frame["type"], "answer_secret_prompt");
                assert_eq!(frame["dialogId"], "broker-secret-test");
                if action == "enter" {
                    assert_eq!(frame["value"], dummy);
                } else {
                    assert_eq!(frame["cancelled"], true);
                    assert!(frame.get("value").is_none());
                }
            });
        }
    }

    #[gpui_kit::test]
    fn a_secret_input_has_a_show_password_button(cx: &mut TestAppContext) {
        let window = open_field(cx, true);
        cx.update_window(window, |_, window, cx| {
            window.draw(cx).clear(cx);
            assert_eq!(
                window.within("field").find("toggle-mask").label(),
                Some("Show password")
            );
            window.within("field").click("toggle-mask", cx);
            assert_eq!(
                window.within("field").find("toggle-mask").label(),
                Some("Hide password")
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn secret_dialog_title_opens_the_bare_link_over_https(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.session.main.apply(&json!({"type": "extension_ui_request", "id": "amo",
                "method": "input", "secret": true, "title":
                "AMO API key (JWT issuer, like user:12345:67) from addons.mozilla.org/developers/addon/api/key/"}));
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let bounds = visual.debug_bounds("dialog-title").unwrap();
        // The long title wraps. Click the start of the URL on the first line.
        let on_link = point(
            bounds.left() + bounds.size.width * 0.62,
            bounds.top() + px(8.),
        );
        visual.simulate_click(on_link, Default::default());
        assert_eq!(
            visual.opened_url().as_deref(),
            Some("https://addons.mozilla.org/developers/addon/api/key/"),
        );
    }

    #[gpui_kit::test]
    fn a_plain_input_has_no_show_password_button(cx: &mut TestAppContext) {
        let window = open_field(cx, false);
        cx.update_window(window, |_, window, cx| {
            window.draw(cx).clear(cx);
            assert!(window.within("field").try_find("toggle-mask").is_none());
        })
        .unwrap();
    }
}
