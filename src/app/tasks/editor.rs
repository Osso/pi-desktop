//! A change is a message to the project, not a manual rewrite of its evidence.
use super::{
    ChatView, Panel, api,
    delivery::Message,
    presentation::{Action, note_input},
};
use crate::app::field::field;
use gpui_kit::{
    component::{
        h_flex,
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
        let pending = self
            .chat
            .as_ref()
            .and_then(|chat| chat.upgrade())
            .is_some_and(|chat| chat.read(cx).tasks.deliveries.correction_pending(id));
        let disabled = pending || self.sending.contains(id);
        let (key, title) = (id.to_owned(), title.to_owned());
        let send = Button::new("send-change")
            .label("Send")
            .small()
            .disabled(disabled)
            .on_click(cx.listener(move |p, _, _, cx| p.send_change(&key, &title, cx)));
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(field(
                        Textarea::new(input).disabled(disabled),
                        input,
                        cx,
                    )))
                    .child(send),
            )
            .children(self.failures.get(id).cloned())
    }
    fn send_change(&mut self, id: &str, title: &str, cx: &mut Context<Self>) {
        let text = self.editors[id].read(cx).value().to_string();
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
        let Message::Correction {
            task: true,
            ref id,
            ref text,
            ..
        } = message
        else {
            return self.deliver_task_message(owner, message, cx);
        };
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
