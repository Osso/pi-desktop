use super::{
    ChatView, Panel, Tasks,
    api::{self, Request},
    delivery::Message,
    walkthrough::{Back, Walkthrough},
};
use crate::app::{View, hosts::Selected};
use gpui_kit::{component::input::TextareaState, *};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

pub(super) type Inputs = Rc<RefCell<HashMap<(String, String), Entity<TextareaState>>>>;
pub(in crate::app) type Notes = Vec<(String, String, String)>;
pub(super) enum Action {
    Open(Request, String),
    Ask(Request),
}
impl EventEmitter<Action> for Panel {}
pub(super) struct Deliver(pub Selected, pub Message);
impl EventEmitter<Deliver> for Walkthrough {}

impl Tasks {
    pub(in crate::app) fn notes(&self, cx: &App) -> Notes {
        self.inputs
            .borrow()
            .iter()
            .map(|((task, id), input)| {
                (task.clone(), id.clone(), input.read(cx).value().to_string())
            })
            .collect()
    }
}
impl ChatView {
    pub(in crate::app) fn restore_task_notes(
        &mut self,
        notes: Notes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (task, id, value) in notes {
            let input = note_input(window, cx);
            input.update(cx, |input, cx| input.set_value(value, window, cx));
            self.tasks.inputs.borrow_mut().insert((task, id), input);
        }
    }
    pub(super) fn presentation(
        &mut self,
        panel: Entity<Panel>,
        action: &Action,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.session.selected.clone() else {
            return;
        };
        match action {
            Action::Open(request, task) => {
                let notes = self.tasks.inputs.clone();
                let page =
                    cx.new(|cx| Walkthrough::new(owner, request.clone(), task.clone(), notes, cx));
                cx.subscribe(&page, |chat, _, _: &Back, cx| chat.back_to_conversation(cx))
                    .detach();
                cx.subscribe(&page, |chat, _, msg: &Deliver, cx| {
                    chat.deliver_task_message(msg.0.clone(), msg.1.clone(), cx)
                })
                .detach();
                self.view = View::Walkthrough(page);
                cx.notify();
            }
            Action::Ask(request) => self.ask_for_walkthrough(panel, owner, request.clone(), cx),
        }
    }
    fn ask_for_walkthrough(
        &mut self,
        panel: Entity<Panel>,
        owner: Selected,
        request: Request,
        cx: &mut Context<Self>,
    ) {
        let key = request.id.clone();
        if !panel.update(cx, |p, cx| {
            cx.notify();
            p.asking.insert(key.clone())
        }) {
            return;
        }
        cx.spawn(async move |chat, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { api::walkthrough::ask(&key) })
                .await;
            let _ = chat.update(cx, |chat, cx| {
                panel.update(cx, |p, cx| {
                    p.asking.remove(&request.id);
                    cx.notify();
                });
                let saved = match result {
                    Ok(saved) => saved,
                    Err(err) => {
                        return chat.notice(
                            format!("Could not ask for a walkthrough: {err:#}"),
                            true,
                            cx,
                        );
                    }
                };
                panel.update(cx, |p, cx| p.asked(saved, cx));
                let message = Message::Ask {
                    title: request.title,
                    request_id: request.id,
                };
                chat.deliver_task_message(owner, message, cx);
            });
        })
        .detach();
    }
    pub(in crate::app) fn back_to_conversation(&mut self, cx: &mut Context<Self>) {
        self.view = View::Transcript;
        self.composer.focus_after_navigation = true;
        cx.notify();
    }
}
impl Panel {
    fn asked(&mut self, saved: Request, cx: &mut Context<Self>) {
        if let Some(row) = self
            .board
            .iter_mut()
            .flat_map(|b| &mut b.requests)
            .find(|r| r.id == saved.id)
        {
            row.walkthrough_asked = saved.walkthrough_asked;
            self.start(self.cwd.clone(), cx);
        }
    }
}
pub(super) fn note_input(window: &mut Window, cx: &mut App) -> Entity<TextareaState> {
    cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(2, 6)
            .placeholder("What should change?")
    })
}
