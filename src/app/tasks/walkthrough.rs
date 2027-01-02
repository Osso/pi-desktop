//! A request's interactive presentation. The board keeps polling beside it.
mod picture;
#[cfg(test)]
mod tests;
mod view;

use super::api::{
    Request,
    walkthrough::{self as api, Kind, Step, Verdict},
};
use super::{
    delivery::Message,
    presentation::{self, Deliver, Inputs},
};
use crate::app::hosts::Selected;
use gpui_kit::*;
use std::sync::Arc;

pub(super) struct Back;
impl EventEmitter<Back> for Walkthrough {}

enum Screen {
    Picture(Arc<RenderImage>),
    Video(Entity<super::Media>),
}

pub(in crate::app) struct Walkthrough {
    owner: Selected,
    chat: Option<WeakEntity<super::ChatView>>,
    request: Request,
    task: String,
    data: Option<api::Walkthrough>,
    current: usize,
    screen: Option<Screen>,
    loading: Option<Task<()>>,
    error: Option<String>,
    notes: Inputs,
    saving: bool,
    failed: Option<Verdict>,
}

pub(super) fn video_areas(
    chat: Option<&WeakEntity<super::ChatView>>,
    cx: &Context<super::Media>,
) -> Vec<Stateful<Div>> {
    let Some(chat) = chat.and_then(WeakEntity::upgrade) else {
        return vec![];
    };
    let crate::app::View::Walkthrough(page) = &chat.read(cx).view else {
        return vec![];
    };
    let current = page.read(cx);
    if !matches!(&current.screen, Some(Screen::Video(player)) if player == &cx.entity()) {
        return vec![];
    }
    let Some(step) = current.step() else {
        return vec![];
    };
    picture::area_buttons(&step.areas, page)
}

impl Walkthrough {
    pub(super) fn new(
        owner: Selected,
        request: Request,
        task: String,
        notes: Inputs,
        chat: WeakEntity<super::ChatView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self {
            owner,
            chat: Some(chat),
            request,
            task,
            data: None,
            current: 0,
            screen: None,
            loading: None,
            error: None,
            notes,
            saving: false,
            failed: None,
        };
        cx.on_release(|page, cx| page.clear_screen(cx)).detach();
        page.load(cx);
        page
    }
    fn clear_screen(&mut self, cx: &mut App) {
        if let Some(Screen::Picture(image)) = self.screen.take() {
            cx.drop_image(image, None);
        }
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        let task = self.task.clone();
        self.error = None;
        self.loading = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { api::load(&task) })
                .await;
            let _ = this.update(cx, |page, cx| match result {
                Ok(data) => {
                    page.data = Some(data);
                    page.show(0, cx);
                }
                Err(e) => {
                    page.error = Some(format!("{e:#}"));
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
    fn step(&self) -> Option<&Step> {
        self.data.as_ref()?.steps.get(self.current)
    }
    fn go(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if let Some(index) = self
            .data
            .as_ref()
            .and_then(|d| d.steps.iter().position(|s| s.id == id))
        {
            self.show(index, cx);
        }
    }
    fn close_video(&mut self, cx: &mut App) {
        let Some(Screen::Video(player)) = &self.screen else {
            return;
        };
        let Some(chat) = self.chat.as_ref().and_then(WeakEntity::upgrade) else {
            return;
        };
        if chat.read(cx).tasks.full_video.as_ref() == Some(player) {
            chat.update(cx, |chat, cx| {
                chat.tasks.full_video = None;
                cx.notify();
            });
        }
    }

    fn show(&mut self, index: usize, cx: &mut Context<Self>) {
        self.current = index;
        self.failed = None;
        self.error = None;
        self.loading = None;
        self.close_video(cx);
        self.clear_screen(cx);
        cx.notify();
        let Some(id) = self.step().and_then(|s| s.attachment_id) else {
            return;
        };
        let task = self.task.clone();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { api::attachment(&task, id) })
                .await;
            let _ = this.update(cx, |page, cx| match result {
                Ok((bytes, mime)) => page.display_attachment(bytes, mime, cx),
                Err(e) => {
                    page.error = Some(format!("{e:#}"));
                    cx.notify();
                }
            });
        }));
    }

    fn display_attachment(&mut self, bytes: Vec<u8>, mime: String, cx: &mut Context<Self>) {
        if mime.starts_with("video/") {
            let player = cx.new(|cx| super::Media::new(bytes, mime, self.chat.clone(), cx));
            cx.observe(&player, |page, player, cx| {
                if let Some(error) = player.read(cx).error() {
                    page.close_video(cx);
                    page.screen = None;
                    page.error = Some(format!("Could not show video: {error}"));
                    cx.notify();
                }
            })
            .detach();
            self.screen = Some(Screen::Video(player));
            cx.notify();
            return;
        }
        let renderer = cx.svg_renderer();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { picture::decode_picture(bytes, renderer) })
                .await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    Ok(image) => page.screen = Some(Screen::Picture(image)),
                    Err(e) => page.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        }));
    }
    fn change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = self.step() else { return };
        let mut notes = self.notes.borrow_mut();
        let input = notes
            .entry((self.task.clone(), step.id.clone()))
            .or_insert_with(|| presentation::note_input(window, cx));
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }
    fn answer(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some(step) = self.step() else { return };
        let id = step.id.clone();
        let note = self
            .notes
            .borrow()
            .get(&(self.task.clone(), id.clone()))
            .map(|n| n.read(cx).value().to_string());
        let note = match verdict {
            Verdict::Right => None,
            Verdict::Change if note.as_ref().is_none_or(|n| n.trim().is_empty()) => return,
            Verdict::Change => note,
        };
        let task = self.task.clone();
        self.saving = true;
        self.failed = None;
        let page = cx.entity();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { api::answer(&task, &id, verdict, note.as_deref()) })
                .await;
            page.update(cx, |page, cx| page.answered(verdict, result, cx));
        })
        .detach();
        cx.notify();
    }
    fn answered(
        &mut self,
        verdict: Verdict,
        result: anyhow::Result<api::Walkthrough>,
        cx: &mut Context<Self>,
    ) {
        self.saving = false;
        match result {
            Ok(data) => {
                let Some(step) = self.step() else { return };
                let Some(answer) = data.answers.iter().rev().find(|a| a.step.id == step.id) else {
                    self.failed = Some(verdict);
                    cx.notify();
                    return;
                };
                if verdict == Verdict::Change {
                    cx.emit(Deliver(
                        self.owner.clone(),
                        Message::Change {
                            request_title: self.request.title.clone(),
                            task_id: self.task.clone(),
                            step_title: answer.step.title.clone(),
                            answer_id: answer.id.to_string(),
                            note: answer.note.clone(),
                        },
                    ));
                }
                self.notes
                    .borrow_mut()
                    .remove(&(self.task.clone(), step.id.clone()));
                self.current = data.steps.iter().position(|s| s.id == step.id).unwrap_or(0);
                self.data = Some(data);
            }
            Err(err) => {
                log::warn!("Saving walkthrough answer: {err:#}");
                self.failed = Some(verdict);
            }
        }
        cx.notify();
    }
}
