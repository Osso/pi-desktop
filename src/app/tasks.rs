//! Project requests and implementation work for the selected session.
mod add;
mod api;
mod blockers;
mod create;
pub(super) mod delivery;
mod presentation;
mod walkthrough;
pub(super) use add::AdditionDrafts;
pub(super) use presentation::Notes;
pub(super) use walkthrough::Walkthrough;
mod deep_link;
mod done;
mod editor;
mod links;
mod media;
#[cfg(test)]
mod tests;
mod view;
pub(super) mod zoom;

use super::ChatView;
use editor::Editor;
use gpui_kit::*;
use media::Media;
use std::collections::HashMap;
use std::time::Duration;

pub(super) type Drafts = HashMap<String, editor::Edits>;
#[derive(Default)]
pub(super) struct Tasks {
    pub open: bool,
    full_video: Option<Entity<Media>>,
    pub(super) deliveries: delivery::Deliveries,
    inputs: presentation::Inputs,
    panel: Option<Entity<Panel>>,
}

impl Tasks {
    pub(super) fn focus_actions(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(panel) = self.panel.as_ref().filter(|_| self.open) else {
            return false;
        };
        let Some(tabs) = panel.read(cx).tabs_focus.clone() else {
            return false;
        };
        tabs.focus(window, cx);
        true
    }
    pub fn focused(&self, window: &Window, cx: &App) -> bool {
        self.open
            && self.panel.as_ref().is_some_and(|panel| {
                let panel = panel.read(cx);
                panel
                    .current_addition()
                    .is_some_and(|form| form.focused(window, cx))
                    || panel
                        .editors
                        .values()
                        .any(|editor| editor.focus_handle(cx).contains_focused(window, cx))
            })
    }
    pub fn drafts(&self, cx: &App) -> Drafts {
        let Some(panel) = &self.panel else {
            return Drafts::new();
        };
        let panel = panel.read(cx);
        panel
            .editors
            .iter()
            .map(|(id, e)| {
                let edits = editor::Edits {
                    text: e.read(cx).value().to_string(),
                    attempt: panel.attempts.get(id).cloned(),
                };
                (id.clone(), edits)
            })
            .collect()
    }
}

impl ChatView {
    fn toggle_task_video(
        &mut self,
        video: &Entity<Media>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tasks.full_video.take().is_none() {
            self.tasks.full_video = Some(video.clone());
        }
        self.root_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn full_task_video(&self, cx: &Context<Self>) -> Option<AnyElement> {
        use gpui_kit::component::ActiveTheme as _;
        let video = self.tasks.full_video.as_ref()?;
        Some(
            div()
                .id("full-task-video")
                .debug_selector(|| "full-task-video".into())
                .size_full()
                .bg(cx.theme().background)
                .text_color(cx.theme().foreground)
                .track_focus(&self.root_focus)
                .on_key_down(cx.listener(|chat, key: &KeyDownEvent, _, cx| {
                    if key.keystroke.key == "escape" {
                        chat.tasks.full_video = None;
                        cx.notify();
                        cx.stop_propagation();
                    }
                }))
                .child(video.clone())
                .into_any_element(),
        )
    }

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
                cx.subscribe(&panel, |chat, _, msg: &presentation::Deliver, cx| {
                    chat.deliver_task_message(msg.0.clone(), msg.1.clone(), cx)
                })
                .detach();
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
                        p.pending_link = None;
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
    pending_link: Option<deep_link::Target>,
    board: Option<api::Board>,
    poll: Option<Task<()>>,
    error: Option<String>,
    implementation: bool,
    tabs_focus: Option<FocusHandle>,
    request_scroll: ScrollHandle,
    expanded: Option<String>,
    work_requested: Option<String>,
    saving_done: std::collections::HashSet<String>,
    done_errors: HashMap<String, String>,
    asking: std::collections::HashSet<String>,
    fill_requests: HashMap<String, Vec<api::Request>>,
    blockers: blockers::Blockers,
    task_lookup: Option<Task<()>>,
    task_walk: Option<Result<presentation::TaskWalk, String>>,
    editors: HashMap<String, Entity<Editor>>,
    additions: HashMap<String, add::Form>,
    failures: HashMap<String, String>,
    sending: std::collections::HashSet<String>,
    attempts: HashMap<String, api::change::Attempt>,
    comments: Vec<api::change::Comment>,
    comment_lookup: Option<Task<()>>,
    comment_error: Option<String>,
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
            self.pending_link = None;
            self.select(false, None, cx);
        }
        self.poll = Some(cx.spawn(async move |this, cx| {
            while let Ok(load) = this.read_with(cx, |panel, _| panel.board_load()) {
                let result = cx.background_executor().spawn(async move { load() }).await;
                let keep_polling = this.update(cx, |panel, cx| {
                    panel.loaded(result, cx);
                    panel.pending_link.is_none()
                });
                if !matches!(keep_polling, Ok(true)) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(20))
                    .await;
            }
        }));
        cx.notify();
    }
    fn board_load(&self) -> impl FnOnce() -> anyhow::Result<api::Board> + use<> {
        let link = self.pending_link.clone();
        let key = self.project_key.clone();
        let displayed = self.board.as_ref().map(|b| b.project.clone());
        move || match link {
            Some(target) => api::linked_board(&target.id, &key),
            None => api::load(&key, displayed),
        }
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
                self.refresh_blockers(cx);
                self.error = None;
                if let Some(target) = self.pending_link.take() {
                    self.show_target(target, cx);
                } else if restored.is_some() {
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
        if self
            .board
            .as_ref()
            .is_some_and(|b| b.tasks.iter().any(|t| t.id == id))
        {
            self.select(true, Some(id), cx);
        } else {
            self.follow_link(
                deep_link::Target {
                    id,
                    walkthrough: false,
                },
                cx,
            );
        }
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
        self.work_requested = None;
        self.task_walk = None;
        self.refresh_task_walk(cx);
        self.load_comments(cx);
        self.blockers.clear_opened();
        self.refresh_blockers(cx);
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
}
