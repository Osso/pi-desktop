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
#[derive(Clone)]
pub(super) enum Action {
    Open(Request, String),
    Ask(Request),
    AskTask(api::Item),
    Work(String),
    Fill,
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
                let chat = cx.weak_entity();
                let page = cx.new(|cx| {
                    Walkthrough::new(owner, request.clone(), task.clone(), notes, chat, cx)
                });
                cx.subscribe(&page, |chat, _, _: &Back, cx| chat.back_to_conversation(cx))
                    .detach();
                cx.subscribe(&page, |chat, _, msg: &Deliver, cx| {
                    chat.deliver_task_message(msg.0.clone(), msg.1.clone(), cx)
                })
                .detach();
                self.view = View::Walkthrough(page);
                cx.notify();
            }
            Action::Ask(request) => {
                self.ask_for_walkthrough(panel, owner, Ask::Request(request.clone()), cx)
            }
            Action::Work(id) => {
                let Some(session) = self.selected_session() else {
                    return;
                };
                let key = api::project_key(&session.session_id, &session.cwd);
                let Some(message) = panel.read(cx).work_message(key, id) else {
                    return;
                };
                if !self.tasks.deliveries.awaiting_work(&owner, id) {
                    self.deliver_task_message(owner, message, cx);
                }
            }
            Action::AskTask(task) => {
                let linked = panel
                    .read(cx)
                    .linked_request(&task.id)
                    .map(|r| r.id.clone());
                self.ask_for_walkthrough(panel, owner, Ask::Task(task.clone(), linked), cx)
            }
            Action::Fill => {
                let project = panel.update(cx, |p, cx| p.ask_fill(cx));
                if let Some(project) = project {
                    self.deliver_task_message(owner, Message::Fill { project }, cx);
                }
            }
        }
    }
    fn ask_for_walkthrough(
        &mut self,
        panel: Entity<Panel>,
        owner: Selected,
        ask: Ask,
        cx: &mut Context<Self>,
    ) {
        let key = ask.id().to_owned();
        if !panel.update(cx, |p, cx| {
            cx.notify();
            p.asking.insert(key.clone())
        }) {
            return;
        }
        cx.spawn(async move |chat, cx| {
            let (ask, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = ask.save();
                    (ask, result)
                })
                .await;
            let _ = chat.update(cx, |chat, cx| {
                match panel.update(cx, |p, cx| p.finish_ask(ask.id(), result, cx)) {
                    Ok(()) => chat.deliver_task_message(owner, ask.message(), cx),
                    Err(err) => chat.notice(
                        format!("Could not ask for a walkthrough: {err:#}"),
                        true,
                        cx,
                    ),
                }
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
enum Ask {
    Request(Request),
    Task(api::Item, Option<String>),
}
impl Ask {
    fn id(&self) -> &str {
        match self {
            Self::Request(r) => &r.id,
            Self::Task(t, _) => &t.id,
        }
    }
    fn save(&self) -> anyhow::Result<Option<Request>> {
        match self {
            Self::Request(r) => api::walkthrough::ask(&r.id).map(Some),
            Self::Task(_, Some(id)) => api::walkthrough::ask(id).map(Some),
            Self::Task(t, None) => api::walkthrough::ask_task(&t.id).map(|_| None),
        }
    }
    fn message(self) -> Message {
        match self {
            Self::Request(r) => Message::Ask {
                title: r.title,
                request_id: r.id,
            },
            Self::Task(t, _) => Message::AskTask {
                title: t.title,
                task_id: t.id,
            },
        }
    }
}
pub(super) enum TaskWalk {
    Ready,
    Asked,
    Missing,
}
impl TaskWalk {
    fn load(id: &str, linked: Option<bool>) -> anyhow::Result<Self> {
        if api::walkthrough::task_walkthrough_exists(id)? {
            return Ok(Self::Ready);
        }
        let asked = match linked {
            Some(value) => value,
            None => api::walkthrough::task_asked(id)?,
        };
        Ok(if asked { Self::Asked } else { Self::Missing })
    }
}
impl Panel {
    pub(super) fn work_message(&self, key: &str, id: &str) -> Option<Message> {
        let board = self.board.as_ref()?;
        if self.project_key != key || board.other_project {
            return None;
        }
        if let Some(request) = board.requests.iter().find(|r| r.id == id) {
            return (request.fulfillment != "fulfilled").then(|| Message::ContinueRequest {
                id: request.id.clone(),
                title: request.title.clone(),
                tasks: request.task_ids.clone(),
            });
        }
        let task = board
            .tasks
            .iter()
            .find(|task| task.id == id && task.status != "completed")?;
        Some(Message::RequestWork {
            id: task.id.clone(),
            title: task.title.clone(),
            details: task.description.clone(),
        })
    }
    fn linked_request(&self, id: &str) -> Option<&Request> {
        self.board
            .as_ref()?
            .requests
            .iter()
            .find(|r| r.task_ids.iter().any(|t| t == id))
    }
    pub(super) fn refresh_task_walk(&mut self, cx: &mut Context<Self>) {
        self.task_lookup = None;
        let Some(id) = self.expanded.clone().filter(|_| self.implementation) else {
            return;
        };
        let linked = self.linked_request(&id).map(|r| r.walkthrough_asked);
        self.task_lookup = Some(cx.spawn(async move |panel, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { TaskWalk::load(&id, linked) })
                .await;
            let _ = panel.update(cx, |p, cx| {
                p.task_walk = Some(result.map_err(|e| format!("{e:#}")));
                cx.notify();
            });
        }));
    }
    pub(super) fn ask_fill(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let board = self.board.as_ref()?;
        if self.fill_requests.contains_key(&board.project) {
            return None;
        }
        self.fill_requests
            .insert(board.project.clone(), board.requests.clone());
        cx.notify();
        Some(board.project.clone())
    }
    fn finish_ask(
        &mut self,
        id: &str,
        result: anyhow::Result<Option<Request>>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.asking.remove(id);
        cx.notify();
        let saved = result?;
        if self.implementation && self.expanded.as_deref() == Some(id) {
            self.task_lookup = None;
            self.task_walk = Some(Ok(TaskWalk::Asked));
        }
        let Some(saved) = saved else { return Ok(()) };
        if let Some(row) = self
            .board
            .iter_mut()
            .flat_map(|b| &mut b.requests)
            .find(|r| r.id == saved.id)
        {
            row.walkthrough_asked = saved.walkthrough_asked;
            self.start(self.project_key.clone(), cx);
        }
        Ok(())
    }
}
pub(super) fn note_input(window: &mut Window, cx: &mut App) -> Entity<TextareaState> {
    cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(2, 6)
            .placeholder("What should change?")
    })
}
