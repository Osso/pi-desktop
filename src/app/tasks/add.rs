//! Add-task drafts are kept separately for each tracker project.
use std::collections::HashMap;

use gpui_kit::{
    component::{
        ActiveTheme as _, h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        v_flex,
    },
    *,
};
use gpui_widgets::Button;
use serde::{Deserialize, Serialize};

use super::{ChatView, Panel, Tasks, editor::submit_key};
use crate::{app::field::field, theme::tokens};

const TITLE: &str = "What should be done?";
const DETAILS: &str = "Details (optional)";

pub(in crate::app) type AdditionDrafts = HashMap<String, SavedForm>;

#[derive(Default, Deserialize, Serialize)]
pub(in crate::app) struct SavedForm {
    title: String,
    details: String,
    error: Option<String>,
    known: Option<Vec<String>>,
    owner: Option<String>,
}

pub(super) struct Form {
    pub(super) title: Entity<InputState>,
    pub(super) details: Entity<TextareaState>,
    pub(super) busy: bool,
    pub(super) error: Option<String>,
    pub(super) known: Option<Vec<String>>,
    pub(super) owner: Option<String>,
}

impl Form {
    fn new(draft: SavedForm, window: &mut Window, cx: &mut Context<Panel>) -> Self {
        let title = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(draft.title, window, cx);
            input
        });
        let details = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx).auto_grow(2, 5);
            input.set_value(draft.details, window, cx);
            input
        });
        cx.subscribe(&title, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            title,
            details,
            busy: false,
            error: draft.error,
            known: draft.known,
            owner: draft.owner,
        }
    }

    fn snapshot(&self, cx: &App) -> SavedForm {
        let error = if self.busy {
            Some(
                "The result was not confirmed before restart. Select Check to look for the task."
                    .into(),
            )
        } else {
            self.error.clone()
        };
        SavedForm {
            title: self.title.read(cx).value().to_string(),
            details: self.details.read(cx).value().to_string(),
            error,
            known: self.known.clone(),
            owner: self.owner.clone(),
        }
    }

    fn locked(&self) -> bool {
        self.busy || self.known.is_some()
    }

    fn can_submit(&self, cx: &App) -> bool {
        let blank = self.title.read(cx).value().trim().is_empty();
        !self.busy && !blank
    }

    pub(super) fn focused(&self, window: &Window, cx: &App) -> bool {
        self.title.focus_handle(cx).contains_focused(window, cx)
            || self.details.focus_handle(cx).contains_focused(window, cx)
    }

    fn fields(&self, cx: &App) -> Div {
        let locked = self.locked();
        let title = Input::new(&self.title)
            .w_full()
            .aria_label(TITLE)
            .disabled(locked);
        let details = Textarea::new(&self.details)
            .w_full()
            .aria_label(DETAILS)
            .disabled(locked);
        v_flex()
            .gap_2()
            .child(
                v_flex()
                    .gap_1()
                    .child(TITLE)
                    .child(field(title, &self.title, cx)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(DETAILS)
                    .child(field(details, &self.details, cx)),
            )
    }
}

impl Panel {
    pub(super) fn current_addition(&self) -> Option<&Form> {
        let board = self.board.as_ref()?;
        self.additions.get(&board.project)
    }

    pub(super) fn begin_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(board) = &self.board else { return };
        let form = self
            .additions
            .entry(board.project.clone())
            .or_insert_with(|| Form::new(SavedForm::default(), window, cx));
        if !form.locked() {
            form.title.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn add_button(&self, cx: &Context<Self>) -> Button {
        Button::new("add-task")
            .debug_selector(|| "add-task".into())
            .label("Add Task")
            .small()
            .disabled(self.board.is_none() || self.current_addition().is_some_and(Form::locked))
            .on_click(cx.listener(|panel, _, window, cx| panel.begin_add(window, cx)))
    }

    pub(super) fn add_form(&self, cx: &Context<Self>) -> Option<Div> {
        let form = self.current_addition()?;
        let fields = form
            .fields(cx)
            .capture_key_down(cx.listener(Self::on_add_key));
        let error = form
            .error
            .clone()
            .map(|error| div().text_color(tokens::error(cx)).child(error));
        Some(
            v_flex()
                .debug_selector(|| "add-task-form".into())
                .flex_none()
                .p_3()
                .gap_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(fields)
                .children(error)
                .child(Self::add_actions(form, cx)),
        )
    }

    fn on_add_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !submit_key(event) {
            return;
        }
        cx.stop_propagation();
        if self
            .current_addition()
            .is_some_and(|form| form.can_submit(cx))
        {
            self.submit_task(cx);
        }
    }

    fn add_actions(form: &Form, cx: &Context<Self>) -> Div {
        let label = match (form.busy, form.known.is_some()) {
            (true, _) => "Working…",
            (false, true) => "Check",
            (false, false) => "Add",
        };
        let submit = Button::new("add-task-submit")
            .debug_selector(|| "add-task-submit".into())
            .label(label)
            .small()
            .primary()
            .disabled(!form.can_submit(cx))
            .on_click(cx.listener(|panel, _, _, cx| panel.submit_task(cx)));
        let cancel = Button::new("add-task-cancel")
            .label("Cancel")
            .small()
            .disabled(form.busy)
            .on_click(cx.listener(|panel, _, _, cx| panel.cancel_add(cx)));
        h_flex().justify_end().gap_2().child(cancel).child(submit)
    }

    fn cancel_add(&mut self, cx: &mut Context<Self>) {
        let Some(board) = &self.board else { return };
        if self
            .additions
            .get(&board.project)
            .is_some_and(|form| !form.busy)
        {
            self.additions.remove(&board.project);
            cx.notify();
        }
    }
}

impl Tasks {
    pub(in crate::app) fn addition_drafts(&self, cx: &App) -> AdditionDrafts {
        let Some(panel) = &self.panel else {
            return AdditionDrafts::new();
        };
        panel
            .read(cx)
            .additions
            .iter()
            .map(|(project, form)| (project.clone(), form.snapshot(cx)))
            .collect()
    }
}

impl ChatView {
    pub(in crate::app) fn restore_task_additions(
        &mut self,
        drafts: AdditionDrafts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if drafts.is_empty() {
            return;
        }
        self.tasks.open = true;
        self.ensure_tasks(cx).update(cx, |panel, cx| {
            panel.additions = drafts
                .into_iter()
                .map(|(project, draft)| (project, Form::new(draft, window, cx)))
                .collect();
            cx.notify();
        });
    }
}
