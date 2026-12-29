//! Project requests and implementation work for the selected session.
mod api;
pub(super) mod delivery;
mod presentation;
mod walkthrough;
pub(super) use presentation::Notes;
pub(super) use walkthrough::Walkthrough;
mod editor;
mod links;
mod media;
#[cfg(test)]
mod tests;
mod view;
pub(super) mod zoom;

use super::ChatView;
use editor::{Action, Editor};
use gpui_kit::*;
use media::Media;
use std::collections::HashMap;
use std::time::Duration;

pub(super) type Drafts = HashMap<String, editor::Edits>;
#[derive(Default)]
pub(super) struct Tasks {
    pub open: bool,
    pub(super) deliveries: delivery::Deliveries,
    inputs: presentation::Inputs,
    panel: Option<Entity<Panel>>,
}

impl Tasks {
    pub fn focused(&self, window: &Window, cx: &App) -> bool {
        self.open
            && self.panel.as_ref().is_some_and(|p| {
                p.read(cx)
                    .editors
                    .values()
                    .any(|e| e.read(cx).is_focused(window, cx))
            })
    }
    pub fn drafts(&self, cx: &App) -> Drafts {
        let Some(panel) = &self.panel else {
            return Drafts::new();
        };
        panel
            .read(cx)
            .editors
            .iter()
            .map(|(id, e)| (id.clone(), e.read(cx).edits(cx)))
            .collect()
    }
}

impl ChatView {
    pub(super) fn toggle_tasks(&mut self, cx: &mut Context<Self>) {
        self.diff.open = false;
        self.tasks.open = !self.tasks.open;
        if matches!(self.view, super::View::Walkthrough(_)) {
            self.back_to_conversation(cx);
        }
        cx.notify();
    }
    fn ensure_tasks(&mut self, cx: &mut Context<Self>) -> Entity<Panel> {
        self.tasks
            .panel
            .get_or_insert_with(|| {
                let chat = Some(cx.weak_entity());
                let panel = cx.new(|_| Panel {
                    chat,
                    ..Default::default()
                });
                cx.subscribe(&panel, Self::presentation).detach();
                cx.subscribe(&panel, |this, _, _: &Close, cx| this.toggle_tasks(cx))
                    .detach();
                panel
            })
            .clone()
    }
    pub(super) fn restore_task_drafts(
        &mut self,
        drafts: Drafts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if drafts.is_empty() {
            return;
        }
        self.tasks.open = true;
        self.ensure_tasks(cx).update(cx, |panel, cx| {
            for (id, edits) in drafts {
                panel.edit(id, edits, window, cx);
            }
        });
    }
    pub(super) fn task_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self
            .selected_session()
            .filter(|_| self.tasks.open)
            .map(|s| api::project_key(&s.session_id, &s.cwd).to_owned());
        let Some(key) = key else {
            if let Some(panel) = &self.tasks.panel {
                if panel.read(cx).poll.is_some() {
                    panel.update(cx, |p, cx| {
                        p.poll = None;
                        p.board = None;
                        p.select(false, None, cx);
                    });
                }
            }
            return None;
        };
        let panel = self.ensure_tasks(cx);
        if panel.read(cx).poll.is_none() || panel.read(cx).project_key != key {
            panel.update(cx, |p, cx| p.start(key, cx));
        }
        Some(panel.into_any_element())
    }
}

struct Close;
impl EventEmitter<Close> for Panel {}
#[derive(Default)]
struct Panel {
    chat: Option<WeakEntity<ChatView>>,
    project_key: String,
    board: Option<api::Board>,
    poll: Option<Task<()>>,
    error: Option<String>,
    implementation: bool,
    request_scroll: ScrollHandle,
    expanded: Option<String>,
    asking: std::collections::HashSet<String>,
    fill_requests: HashMap<String, Vec<api::Request>>,
    task_lookup: Option<Task<()>>,
    task_walk: Option<Result<presentation::TaskWalk, String>>,
    editors: HashMap<String, Entity<Editor>>,
    failures: HashMap<String, String>,
    attachments: Vec<Entity<Media>>,
    loading: Option<Task<()>>,
    media_error: Option<String>,
}

impl Panel {
    fn start(&mut self, key: String, cx: &mut Context<Self>) {
        if self.project_key != key {
            self.board = None;
            self.error = None;
            self.project_key = key.clone();
            self.select(false, None, cx);
        }
        self.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let project = key.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { api::load(&project) })
                    .await;
                if this
                    .update(cx, |panel, cx| panel.loaded(result, cx))
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(20))
                    .await;
            }
        }));
        cx.notify();
    }
    fn loaded(&mut self, result: anyhow::Result<api::Board>, cx: &mut Context<Self>) {
        match result {
            Ok(board) => {
                let restored = self.selection_after_refresh(&board);
                if self.fill_requests.get(&board.project) != Some(&board.requests) {
                    self.fill_requests.remove(&board.project);
                }
                self.board = Some(board);
                self.refresh_task_walk(cx);
                self.error = None;
                if restored.is_some() {
                    self.select(false, restored, cx);
                }
            }
            Err(err) => self.error = Some(format!("{err:#}")),
        }
        cx.notify();
    }
    fn selection_after_refresh(&self, board: &api::Board) -> Option<String> {
        let Some(previous) = &self.board else {
            return board
                .requests
                .iter()
                .find(|r| self.editors.contains_key(&r.id))
                .map(|r| r.id.clone());
        };
        let id = self.expanded.as_ref()?;
        let old = previous.requests.iter().find(|r| &r.id == id)?;
        let new = board.requests.iter().find(|r| &r.id == id)?;
        (old.task_ids != new.task_ids).then(|| id.clone())
    }
    fn open_task(&mut self, id: String, cx: &mut Context<Self>) {
        self.select(true, Some(id), cx);
    }
    fn select(&mut self, implementation: bool, id: Option<String>, cx: &mut Context<Self>) {
        self.implementation = implementation;
        if !implementation
            && let Some(id) = &id
            && let Some(index) = self
                .board
                .as_ref()
                .and_then(|b| b.requests.iter().position(|r| r.id == *id))
        {
            self.request_scroll.scroll_to_top_of_item(index);
        }
        self.expanded = id;
        self.task_walk = None;
        self.refresh_task_walk(cx);
        self.loading = None;
        self.attachments.clear();
        self.media_error = None;
        if let Some(id) = &self.expanded {
            let ids = if implementation {
                vec![id.clone()]
            } else {
                self.board
                    .iter()
                    .flat_map(|b| &b.requests)
                    .find(|r| r.id == *id)
                    .map(|r| r.task_ids.clone())
                    .unwrap_or_default()
            };
            if !ids.is_empty() {
                self.fetch_media(ids, cx);
            }
        }
        cx.notify();
    }
    fn fetch_media(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        self.loading = Some(cx.spawn(async move |this, cx| {
            for id in ids {
                let result = cx
                    .background_executor()
                    .spawn(async move { api::media(&id) })
                    .await;
                let _ = this.update(cx, |p, cx| p.add_media(result, cx));
            }
            let _ = this.update(cx, |p, cx| {
                p.loading = None;
                cx.notify();
            });
        }));
    }
    fn add_media(
        &mut self,
        result: anyhow::Result<Vec<(Vec<u8>, String)>>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(files) => {
                self.attachments
                    .extend(files.into_iter().map(|(bytes, mime)| {
                        cx.new(|cx| Media::new(bytes, mime, self.chat.clone(), cx))
                    }))
            }
            Err(err) => self.media_error = Some(format!("{err:#}")),
        }
        cx.notify();
    }
    fn edit(
        &mut self,
        id: String,
        edits: editor::Edits,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| {
            Editor::new(
                edits.fulfillment,
                edits.evidence,
                edits.task_ids,
                window,
                cx,
            )
        });
        self.subscribe_editor(id.clone(), &editor, cx);
        self.editors.insert(id, editor);
        cx.notify();
    }
    fn subscribe_editor(&self, key: String, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        cx.subscribe(editor, move |panel, editor, event: &Action, cx| {
            panel.failures.remove(&key);
            match event.clone() {
                Action::Cancel => {
                    panel.editors.remove(&key);
                }
                Action::Save {
                    fulfillment,
                    evidence,
                    task_ids,
                } => {
                    editor.update(cx, |e, cx| e.set_saving(true, cx));
                    panel.save(
                        key.clone(),
                        editor::Edits {
                            fulfillment,
                            evidence,
                            task_ids,
                        },
                        cx,
                    );
                }
            }
            cx.notify();
        })
        .detach();
    }
    fn save(&mut self, id: String, edits: editor::Edits, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let key = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    api::save(&key, &edits.fulfillment, &edits.evidence, &edits.task_ids)
                })
                .await;
            let _ = this.update(cx, |p, cx| p.saved(id, result, cx));
        })
        .detach();
    }
    fn saved(&mut self, id: String, result: anyhow::Result<api::Request>, cx: &mut Context<Self>) {
        match result {
            Ok(request) => {
                self.editors.remove(&id);
                if let Some(row) = self
                    .board
                    .iter_mut()
                    .flat_map(|b| &mut b.requests)
                    .find(|r| r.id == id)
                {
                    *row = request;
                    if self.expanded.as_ref() == Some(&id) {
                        self.select(false, Some(id), cx);
                    }
                    if self.poll.is_some() {
                        self.start(self.project_key.clone(), cx);
                    }
                }
            }
            Err(err) => {
                self.failures
                    .insert(id.clone(), format!("Could not save: {err:#}"));
                self.editors[&id].update(cx, |e, cx| e.set_saving(false, cx));
            }
        }
        cx.notify();
    }
}
