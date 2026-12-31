use super::{
    ChatView, Panel,
    api::{self, Board, Item, Request},
    presentation::Action,
};
use gpui_kit::*;

#[derive(Clone)]
pub(super) struct Target {
    pub id: String,
    pub walkthrough: bool,
}

impl ChatView {
    pub(in crate::app) fn open_tracker_link(
        &mut self,
        id: String,
        walkthrough: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.selected_session() else {
            self.notice("Select a session to open Tasks".into(), true, cx);
            return;
        };
        let key = api::project_key(&session.session_id, &session.cwd).to_owned();
        self.diff.open = false;
        self.tasks.open = true;
        self.ensure_tasks(cx).update(cx, |panel, cx| {
            panel.project_key = key;
            panel.follow_link(Target { id, walkthrough }, cx);
        });
        cx.notify();
    }
}

impl Panel {
    pub(super) fn follow_link(&mut self, target: Target, cx: &mut Context<Self>) {
        self.board = None;
        self.error = None;
        self.select(false, None, cx);
        self.pending_link = Some(target);
        self.start(self.project_key.clone(), cx);
    }

    pub(super) fn show_target(&mut self, target: Target, cx: &mut Context<Self>) {
        self.select(target.id.starts_with("lt-"), Some(target.id.clone()), cx);
        if !target.walkthrough {
            return;
        }
        let Some(board) = &self.board else { return };
        if let Some(action) = board.walkthrough_action(&target.id) {
            cx.emit(action);
        } else {
            self.error = Some(format!("No walkthrough for {}", target.id));
        }
    }
}

impl Board {
    pub(super) fn walkthrough_action(&self, id: &str) -> Option<Action> {
        if let Some(task) = self.tasks.iter().find(|t| t.id == id) {
            return Some(Action::Open(task.walkthrough_request(), task.id.clone()));
        }
        let request = self.requests.iter().find(|r| r.id == id)?;
        Some(Action::Open(
            request.clone(),
            request.walkthroughs.first()?.clone(),
        ))
    }
}

impl Item {
    pub(super) fn walkthrough_request(&self) -> Request {
        Request {
            id: self.id.clone(),
            title: self.title.clone(),
            description: self.description.clone(),
            walkthroughs: vec![self.id.clone()],
            ..Default::default()
        }
    }
}
