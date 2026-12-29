//! A change is a message to the project, not a manual rewrite of its evidence.
use super::{
    ChatView, Panel, api,
    delivery::Message,
    presentation::{Action, note_input},
};
use crate::app::field::field;
use gpui_kit::{
    component::{
        input::{Textarea, TextareaState},
        v_flex,
    },
    *,
};
use gpui_widgets::Button;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edits {
    #[serde(rename = "evidence")]
    pub text: String,
}
pub type Editor = TextareaState;

pub(super) fn submit_key(event: &KeyDownEvent) -> bool {
    let control = Modifiers {
        control: true,
        ..Default::default()
    };
    let key = &event.keystroke;
    !event.is_held && key.key == "enter" && key.modifiers == control
}

pub(super) fn send_note_form<V: 'static>(
    note_id: &'static str,
    input: &Entity<Editor>,
    disabled: bool,
    send: Button,
    submit: impl Fn(&mut V, &mut Context<V>) + Clone + 'static,
    cx: &Context<V>,
) -> Div {
    let submit_by_key = submit.clone();
    let textarea = div()
        .id(note_id)
        .debug_selector(move || note_id.into())
        .w_full()
        .min_w_0()
        .capture_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
            if submit_key(event) {
                cx.stop_propagation();
                submit_by_key(view, cx);
            }
        }))
        .child(field(Textarea::new(input).disabled(disabled), input, cx));
    v_flex().w_full().gap_2().items_end().child(textarea).child(
        send.disabled(disabled)
            .on_click(cx.listener(move |view, _, _, cx| submit(view, cx))),
    )
}

impl Panel {
    pub(super) fn edit(
        &mut self,
        id: String,
        edits: Edits,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = note_input(window, cx);
        input.update(cx, |i, cx| i.set_value(edits.text, window, cx));
        self.editors.insert(id, input);
        cx.notify();
    }
    pub(super) fn change_button(&self, id: &str, cx: &Context<Self>) -> Button {
        let key = id.to_owned();
        Button::new("request-change")
            .debug_selector(|| "request-change".into())
            .label("Request a Change")
            .small()
            .on_click(cx.listener(move |p, _, window, cx| {
                if !p.editors.contains_key(&key) {
                    p.sent.remove(&key);
                    p.edit(
                        key.clone(),
                        Edits {
                            text: String::new(),
                        },
                        window,
                        cx,
                    );
                }
                p.editors[&key].update(cx, |input, cx| input.focus(window, cx));
            }))
    }
    pub(super) fn change_form(&self, id: &str, title: &str, cx: &Context<Self>) -> Div {
        let Some(input) = self.editors.get(id) else {
            return div().children(self.sent.get(id).map(|text| format!("Sent: {text}")));
        };
        let (key, title) = (id.to_owned(), title.to_owned());
        let send = Button::new("send-change")
            .debug_selector(|| "send-change".into())
            .label("Send");
        let form = send_note_form(
            "change-note",
            input,
            self.correction_busy(id, cx),
            send,
            move |panel, cx| panel.send_change(&key, &title, cx),
            cx,
        );
        v_flex()
            .gap_1()
            .child(form)
            .children(self.failures.get(id).cloned())
    }
    fn correction_busy(&self, id: &str, cx: &App) -> bool {
        self.sending.contains(id)
            || self
                .chat
                .as_ref()
                .and_then(WeakEntity::upgrade)
                .is_some_and(|chat| chat.read(cx).tasks.deliveries.correction_pending(id))
    }
    fn send_change(&mut self, id: &str, title: &str, cx: &mut Context<Self>) {
        if self.correction_busy(id, cx) {
            return;
        }
        let Some(input) = self.editors.get(id) else {
            return;
        };
        let text = input.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.failures
                .insert(id.into(), "Enter a change before sending.".into());
            cx.notify();
            return;
        }
        self.failures.remove(id);
        let message = Message::Correction {
            task: self.implementation,
            id: id.into(),
            title: title.into(),
            text,
        };
        cx.emit(Action::Change(message));
    }
}
impl ChatView {
    pub(super) fn send_correction(
        &mut self,
        panel: Entity<Panel>,
        message: Message,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.session.selected.clone() else {
            return;
        };
        let Message::Correction { task, id, text, .. } = &message else {
            return;
        };
        if self.tasks.deliveries.correction_pending(id) {
            return;
        }
        if !task {
            return self.deliver_task_message(owner, message, cx);
        }
        let (key, body) = (id.clone(), text.clone());
        if !panel.update(cx, |p, cx| {
            cx.notify();
            p.sending.insert(key.clone())
        }) {
            return;
        }
        cx.spawn(async move |chat, cx| {
            let id = key.clone();
            let result = cx
                .background_executor()
                .spawn(async move { api::walkthrough::comment(&id, &body) })
                .await;
            let _ = chat.update(cx, |chat, cx| {
                let ok = panel.update(cx, |p, cx| p.comment_result(key, result, cx));
                if ok {
                    chat.deliver_task_message(owner, message, cx);
                }
            });
        })
        .detach();
    }
    pub(super) fn correction_sent(&mut self, id: String, text: String, cx: &mut Context<Self>) {
        self.ensure_tasks(cx).update(cx, |p, cx| {
            p.editors.remove(&id);
            p.sent.insert(id, text);
            cx.notify();
        });
    }
}
impl Panel {
    pub(super) fn comment_result(
        &mut self,
        id: String,
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sending.remove(&id);
        cx.notify();
        if let Err(error) = result {
            self.failures
                .insert(id, format!("Could not save comment: {error:#}"));
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{ChatView, Panel, api};
    use crate::app::tests::{click, draw, open_chat};
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Entity, Keystroke, Task, TestAppContext,
        VisualTestContext,
    };

    const REQUEST_ID: &str = "req-change";

    fn open_request(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>, Entity<Panel>) {
        let (window, chat) = open_chat(cx);
        let panel = chat.update(cx, |chat, cx| {
            chat.links.clear();
            let project = chat.selected_session().unwrap().cwd.clone();
            let panel = chat.ensure_tasks(cx);
            panel.update(cx, |panel, cx| {
                panel.project_key = project.clone();
                panel.poll = Some(Task::ready(()));
                panel.loaded(
                    Ok(api::Board {
                        project,
                        requests: vec![api::Request {
                            id: REQUEST_ID.into(),
                            title: "Open the gate".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                    cx,
                );
                panel.select(false, Some(REQUEST_ID.into()), cx);
            });
            chat.tasks.open = true;
            cx.notify();
            panel
        });
        click(cx, window, "request-change");
        (window, chat, panel)
    }

    #[gpui_kit::test]
    fn request_a_change_ctrl_enter_sends_one_multiline_prompt(cx: &mut TestAppContext) {
        let (window, chat, panel) = open_request(cx);
        let mut visual = VisualTestContext::from_window(window, cx);
        draw(&mut visual, window);
        let note = visual.debug_bounds("change-note").unwrap();
        let send = visual.debug_bounds("send-change").unwrap();
        assert!(send.top() >= note.bottom());
        assert_eq!(send.right(), note.right());

        visual.simulate_keystrokes("enter ctrl-enter");
        panel.read_with(&visual, |panel, cx| {
            assert_eq!(panel.editors[REQUEST_ID].read(cx).value(), "\n");
            assert_eq!(panel.failures[REQUEST_ID], "Enter a change before sending.");
        });
        click(&mut visual, window, "send-change");
        assert!(chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0).is_empty()));

        visual.simulate_input("First line");
        visual.simulate_keystrokes("enter");
        visual.simulate_input("Second line");
        let shortcut = Keystroke::parse("ctrl-enter").unwrap();
        visual.update(|window, cx| {
            window.dispatch_keystroke(shortcut.clone(), cx);
            window.dispatch_keystroke(shortcut, cx);
        });
        click(&mut visual, window, "send-change");
        let outbox = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
        let [prompt] = outbox.as_slice() else {
            panic!("expected one prompt, got {outbox:?}")
        };
        assert_eq!(prompt["command"]["type"], "prompt");
        assert!(
            prompt["command"]["message"]
                .as_str()
                .unwrap()
                .contains("\n\n\nFirst line\nSecond line\n\nAdd his words")
        );
    }
}
