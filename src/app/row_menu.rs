//! The right-click menus of the sidebar's rows. A right-click opens the menu
//! and does not open or select the row.
//!
//! Project quotas opens the hub panel from live session and sub-agent menus.
//! Other session actions: Rename, Select model, Thinking level, Stop (while a turn
//! runs), Restart, Move to machine…, Archive, Delete. A sub-agent row: Select
//! model, Thinking level, Close. Model, thinking, Stop and the sub-agent items go through the
//! attached session's RPC, so they show for the open session and its agents
//! only. Sub-agents change through pi's `call_tool` RPC with the
//! `set_agent_model` and `close_agent` tools. Restart, Archive and Delete
//! stop the worker first (pi refuses to archive or delete a running
//! session), wait until the machine lists the session as ended, then open,
//! archive or delete it. Archive and Delete ask first. Move to machine… lists the
//! other online machines; picking one asks pi for the plan (`move_session`
//! dry run), asks to confirm it with the target and the folder action, then
//! moves the session and opens it on the target. A main session row lists
//! its capabilities after a line (`capabilities`).

mod capabilities;

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

use super::ChatView;
use super::agents::close_agent_command;
use super::composer_card::level_title;
use super::hosts::Selected;
use super::move_session::move_targets;
use crate::agents::Agent;
use crate::remote_grants;
use crate::server::{Host, SessionSummary};
use capabilities::{Capabilities, Lookups};

/// How long a Restart, Archive or Delete waits for the worker to stop.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// One item of a row's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowAction {
    Rename,
    ProjectQuotas,
    SelectModel,
    ThinkingLevel,
    Stop,
    Restart,
    MoveTo,
    MoveProject,
    Archive,
    Delete,
    Close,
}

impl RowAction {
    /// The TUI's and the app's words: `/model` "Select model", the
    /// composer's "Thinking level" and "Stop", the sessions list's "Rename",
    /// "Archive" and "Delete".
    fn label(self) -> &'static str {
        match self {
            Self::Rename => "Rename",
            Self::ProjectQuotas => "Project quotas",
            Self::SelectModel => "Select model",
            Self::ThinkingLevel => "Thinking level",
            Self::Stop => "Stop",
            Self::Restart => "Restart",
            Self::MoveTo => "Move to machine…",
            Self::MoveProject => "Move to project…",
            Self::Archive => "Archive",
            Self::Delete => "Delete",
            Self::Close => "Close",
        }
    }
}

/// The items of a session row. `open`: the attached session; `turn_running`:
/// its turn runs; `live`: a server worker runs it (a terminal session has
/// none, and can only be renamed).
pub(super) fn session_actions(open: bool, turn_running: bool, live: bool) -> Vec<RowAction> {
    let mut actions = vec![RowAction::Rename];
    if open && live {
        actions.extend([RowAction::SelectModel, RowAction::ThinkingLevel]);
    }
    if open && live && turn_running {
        actions.push(RowAction::Stop);
    }
    if live {
        actions.extend([
            RowAction::ProjectQuotas,
            RowAction::Restart,
            RowAction::MoveTo,
            RowAction::Archive,
            RowAction::Delete,
        ]);
    }
    actions
}

/// The items of a sub-agent row: none unless its session is attached and the
/// agent still runs. A background job (pyrun, bash) has no model of its own.
pub(super) fn agent_actions(attached: bool, agent: &Agent) -> Vec<RowAction> {
    if !attached || !agent.is_active() {
        return Vec::new();
    }
    if !agent.can_set_effort() {
        return vec![RowAction::Close];
    }
    vec![
        RowAction::SelectModel,
        RowAction::ThinkingLevel,
        RowAction::ProjectQuotas,
        RowAction::Close,
    ]
}

/// The row a menu belongs to.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum RowTarget {
    Session {
        host: usize,
        session_id: String,
    },
    /// Agent IDs are scoped to their owning session.
    Agent {
        owner: Selected,
        id: String,
    },
}

/// What follows once a worker has stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AfterStop {
    Restart,
    Archive,
    Delete,
}

impl AfterStop {
    fn verb(self) -> &'static str {
        match self {
            Self::Restart => "restarted",
            Self::Archive => "archived",
            Self::Delete => "deleted",
        }
    }
}

/// A worker stop sent for a Restart, Archive or Delete.
#[derive(Debug)]
pub(super) struct StopThen {
    host: usize,
    session_id: String,
    then: AfterStop,
    /// Tells this stop's timeout from a later one's.
    started: Instant,
}

/// Where a stop-then stands, from the machine's summary of the session.
#[derive(Debug, PartialEq)]
enum StopStep {
    /// The worker still runs.
    Waiting,
    /// The session ended: do `then`.
    Ready(AfterStop),
    /// The session left the machine's list: pi removes a session with no
    /// messages when its worker stops.
    Gone(AfterStop),
}

fn after_stop_step(then: AfterStop, session: Option<&SessionSummary>) -> StopStep {
    match session {
        None => StopStep::Gone(then),
        Some(session) if session.running => StopStep::Waiting,
        Some(_) => StopStep::Ready(then),
    }
}

/// Take the stops on machine `ix` (`host`) whose wait is over, with their
/// step; the others keep waiting.
fn take_finished_stops(
    stopping: &mut Vec<StopThen>,
    ix: usize,
    host: &Host,
) -> Vec<(StopThen, StopStep)> {
    let (finished, waiting): (Vec<_>, Vec<_>) = std::mem::take(stopping)
        .into_iter()
        .map(|pending| {
            let step = match pending.host == ix {
                true => after_stop_step(pending.then, host.session(&pending.session_id)),
                false => StopStep::Waiting,
            };
            (pending, step)
        })
        .partition(|(_, step)| *step != StopStep::Waiting);
    *stopping = waiting.into_iter().map(|(pending, _)| pending).collect();
    finished
}

/// What a submenu item does to the view when clicked.
type Pick = Rc<dyn Fn(&mut ChatView, &mut Window, &mut Context<ChatView>)>;

/// A thinking level or a destination machine.
struct SubItem {
    title: SharedString,
    checked: bool,
    pick: Pick,
}

/// `items` appended to `menu`; a click runs the item's pick on the view.
fn sub_items(menu: PopupMenu, view: &WeakEntity<ChatView>, items: &[SubItem]) -> PopupMenu {
    items.iter().fold(menu, |menu, item| {
        let (view, pick, title) = (view.clone(), item.pick.clone(), item.title.clone());
        menu.item(
            PopupMenuItem::new(item.title.clone())
                .checked(item.checked)
                .on_click(move |_, window, cx| {
                    if let Err(err) = view.update(cx, |this, cx| pick(this, window, cx)) {
                        log::warn!("{title}: {err}");
                    }
                }),
        )
    })
}

struct RowMenuItems {
    view: WeakEntity<ChatView>,
    target: RowTarget,
    actions: Vec<RowAction>,
    thinking: Rc<Vec<SubItem>>,
    moves: Rc<Vec<SubItem>>,
    projects: Rc<Vec<SubItem>>,
}

impl RowMenuItems {
    fn build(
        &self,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        self.actions.iter().fold(menu, |menu, &action| {
            // The worker's actions after a line.
            let menu = match action {
                RowAction::Restart | RowAction::Close => menu.separator(),
                _ => menu,
            };
            match action {
                RowAction::ThinkingLevel => self.submenu(menu, action, &self.thinking, window, cx),
                RowAction::MoveTo => self.submenu(menu, action, &self.moves, window, cx),
                RowAction::MoveProject => self.submenu(menu, action, &self.projects, window, cx),
                _ => menu.item(self.action_item(action)),
            }
        })
    }

    fn submenu(
        &self,
        menu: PopupMenu,
        action: RowAction,
        items: &Rc<Vec<SubItem>>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        if items.is_empty() {
            return menu.item(PopupMenuItem::new(action.label()).disabled(true));
        }
        let (view, items) = (self.view.clone(), items.clone());
        menu.submenu(action.label(), window, cx, move |menu, _, _| {
            sub_items(menu, &view, &items)
        })
    }

    fn action_item(&self, action: RowAction) -> PopupMenuItem {
        let (view, target) = (self.view.clone(), self.target.clone());
        PopupMenuItem::new(action.label()).on_click(move |_, window, cx| {
            if let Err(err) = view.update(cx, |this, cx| {
                this.run_row_action(&target, action, window, cx)
            }) {
                log::warn!("{}: {err}", action.label());
            }
        })
    }

    /// The row's items, then its capabilities, checking what the local
    /// server keeps.
    fn open(
        self: &Rc<Self>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let menu = self.build(menu, window, cx);
        let Some(capabilities) = self.read_capabilities(cx) else {
            return menu;
        };
        if capabilities.needs_lookup() {
            self.clone()
                .look_up_capabilities(capabilities.clone(), window, cx);
        }
        capabilities.append(menu, &Lookups::default(), window, cx)
    }

    fn read_capabilities(&self, cx: &App) -> Option<Capabilities> {
        let view = self.view.upgrade()?;
        let agent_dir = remote_grants::agent_dir();
        Capabilities::read_for_row(&view.read(cx).hosts, &self.target, agent_dir.as_deref())
    }

    /// Ask the local Pi server, then rebuild the menu with its answers.
    fn look_up_capabilities(
        self: Rc<Self>,
        capabilities: Capabilities,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) {
        let executor = cx.background_executor().clone();
        let task = cx
            .background_executor()
            .spawn(capabilities.clone().look_up(executor));
        cx.spawn_in(window, async move |menu, cx| {
            let lookups = task.await;
            let _ = menu.update_in(cx, |menu, window, cx| {
                menu.rebuild(window, cx, |menu, window, cx| {
                    let menu = self.build(menu, window, cx);
                    capabilities.append(menu, &lookups, window, cx)
                });
            });
        })
        .detach();
    }
}

impl ChatView {
    /// The menu of a row with `actions`.
    pub(super) fn row_menu(
        &self,
        target: RowTarget,
        actions: Vec<RowAction>,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let mut actions = actions;
        if let RowTarget::Session { host, session_id } = &target
            && let Some(index) = actions
                .iter()
                .position(|action| *action == RowAction::MoveTo)
            && self.project_move_runtime(*host, session_id).is_some()
        {
            actions.insert(index, RowAction::MoveProject);
        }
        let thinking = if actions.contains(&RowAction::ThinkingLevel) {
            self.thinking_items(&target)
        } else {
            Vec::new()
        };
        let items = Rc::new(RowMenuItems {
            view: cx.entity().downgrade(),
            actions,
            thinking: Rc::new(thinking),
            moves: Rc::new(self.move_items(&target)),
            projects: Rc::new(self.project_items(&target)),
            target,
        });
        move |menu, window, cx| items.open(menu, window, cx)
    }

    fn thinking_items(&self, target: &RowTarget) -> Vec<SubItem> {
        let current = match target {
            RowTarget::Session { .. } => self.session.footer.thinking(),
            RowTarget::Agent { id, .. } => self
                .agents
                .get(id)
                .and_then(|a| a.thinking_level.as_deref()),
        };
        let item = |level: &str| {
            let target = target.clone();
            let level_pick = level.to_owned();
            SubItem {
                title: level_title(level).into(),
                checked: current == Some(level),
                pick: Rc::new(move |this, _, cx| this.set_row_thinking(&target, &level_pick, cx)),
            }
        };
        match target {
            RowTarget::Session { .. } => self
                .session
                .footer
                .thinking_levels()
                .iter()
                .map(|level| item(level))
                .collect(),
            RowTarget::Agent { .. } => crate::footer::THINKING_LEVELS
                .into_iter()
                .map(item)
                .collect(),
        }
    }

    fn project_items(&self, target: &RowTarget) -> Vec<SubItem> {
        let RowTarget::Session { host, session_id } = target else {
            return Vec::new();
        };
        let host = *host;
        if self.project_move_runtime(host, session_id).is_none() {
            return Vec::new();
        }
        self.hosts.list[host]
            .quotas
            .iter()
            .map(|project| {
                let session = session_id.clone();
                let id = project.project_id.clone();
                SubItem {
                    title: id.clone().into(),
                    checked: false,
                    pick: Rc::new(move |this, _, cx| {
                        this.open_project_move(host, &session, &id, cx)
                    }),
                }
            })
            .collect()
    }

    /// Other online machines for the Move to machine… submenu.
    fn move_items(&self, target: &RowTarget) -> Vec<SubItem> {
        let RowTarget::Session { host, .. } = target else {
            return Vec::new();
        };
        move_targets(&self.hosts.list, *host)
            .into_iter()
            .map(|to| {
                let target = target.clone();
                SubItem {
                    title: to.clone().into(),
                    checked: false,
                    pick: Rc::new(move |this, window, cx| {
                        this.request_move(&target, &to, window, cx)
                    }),
                }
            })
            .collect()
    }

    fn run_row_action(
        &mut self,
        target: &RowTarget,
        action: RowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (target, action) {
            (RowTarget::Session { host, session_id }, action) => {
                self.run_session_action(*host, session_id.clone(), action, window, cx)
            }
            (RowTarget::Agent { owner, .. }, _)
                if self.session.selected.as_ref() != Some(owner) => {}
            (RowTarget::Agent { .. }, RowAction::ProjectQuotas) => self.open_quotas(cx),
            (RowTarget::Agent { id, .. }, RowAction::SelectModel) => {
                let request = serde_json::json!({
                    "type": "get_available_models",
                    "id": format!("{AGENT_MODELS_PREFIX}{id}"),
                });
                self.send(request, cx);
            }
            (RowTarget::Agent { id, .. }, RowAction::Close) => {
                self.send(close_agent_command(id), cx)
            }
            (RowTarget::Agent { .. }, action) => {
                log::warn!("{} is not an agent row action", action.label())
            }
        }
    }

    fn run_session_action(
        &mut self,
        host: usize,
        session_id: String,
        action: RowAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            RowAction::Rename => self.open_rename_dialog(host, session_id, window, cx),
            RowAction::ProjectQuotas => self.open_quotas(cx),

            RowAction::SelectModel | RowAction::Stop if !self.is_open(host, &session_id) => (),
            RowAction::SelectModel => self.request_model_picker("", cx),
            RowAction::Stop => self.abort(cx),
            RowAction::Restart => self.stop_then(host, session_id, AfterStop::Restart, cx),
            RowAction::Archive => {
                self.confirm_stop_then(host, session_id, AfterStop::Archive, window, cx)
            }
            RowAction::Delete => {
                self.confirm_stop_then(host, session_id, AfterStop::Delete, window, cx)
            }
            RowAction::ThinkingLevel
            | RowAction::MoveTo
            | RowAction::MoveProject
            | RowAction::Close => {
                log::warn!("{} is not a session row action", action.label())
            }
        }
    }

    fn set_row_thinking(&mut self, target: &RowTarget, level: &str, cx: &mut Context<Self>) {
        match target {
            RowTarget::Session { host, session_id } => {
                if self.is_open(*host, session_id) {
                    self.set_thinking_level(level, cx);
                }
            }
            RowTarget::Agent { id, owner } => {
                if self.session.selected.as_ref() == Some(owner) {
                    self.set_child_effort(id, level, cx);
                }
            }
        }
    }

    fn rename_session(
        &mut self,
        host: usize,
        session_id: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        let renamed = self.hosts.rename_session(host, session_id, name);
        self.after_request(renamed, cx);
        cx.notify();
    }

    /// Archive and Delete ask first; the question says the worker stops.
    fn confirm_stop_then(
        &mut self,
        host: usize,
        session_id: String,
        then: AfterStop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self.hosts.list[host]
            .session(&session_id)
            .map_or_else(|| session_id.clone(), SessionSummary::label);
        let (action, variant) = match then {
            AfterStop::Delete => (RowAction::Delete, ButtonVariant::Danger),
            _ => (RowAction::Archive, ButtonVariant::Primary),
        };
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, session_id) = (view.clone(), session_id.clone());
            dialog
                .title(format!("{} session?", action.label()))
                .description(format!(
                    "“{label}” runs: its worker stops first, then the session is {}.",
                    then.verb()
                ))
                .show_cancel(true)
                .ok_text(action.label())
                .ok_variant(variant)
                .on_ok(move |_, _, cx| {
                    let session_id = session_id.clone();
                    if let Err(err) =
                        view.update(cx, |this, cx| this.stop_then(host, session_id, then, cx))
                    {
                        log::warn!("{}: {err}", action.label());
                    }
                    true
                })
        });
    }

    /// Stop the session's worker; once its machine lists it as ended, do `then`.
    fn stop_then(
        &mut self,
        host: usize,
        session_id: String,
        then: AfterStop,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.hosts.stop_session(host, &session_id) {
            self.notice(error, true, cx);
            return;
        }
        self.flush(cx);
        let started = Instant::now();
        // A later choice for the same session replaces the earlier one.
        let stopping = &mut self.sidebar.stopping;
        stopping.retain(|p| (p.host, p.session_id.as_str()) != (host, session_id.as_str()));
        stopping.push(StopThen {
            host,
            session_id,
            then,
            started,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STOP_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| this.stop_timed_out(started, cx));
        })
        .detach();
    }

    fn stop_timed_out(&mut self, started: Instant, cx: &mut Context<Self>) {
        let stopping = &mut self.sidebar.stopping;
        let Some(at) = stopping.iter().position(|p| p.started == started) else {
            return;
        };
        let pending = stopping.remove(at);
        let text = format!(
            "The worker of {} did not stop within {} s: the session was not {}.",
            pending.session_id,
            STOP_TIMEOUT.as_secs(),
            pending.then.verb()
        );
        self.notice(text, true, cx);
    }

    /// Machine `ix`'s sessions changed: do what waits for a stopped worker there.
    pub(super) fn continue_after_stop(&mut self, ix: usize, cx: &mut Context<Self>) {
        let finished = take_finished_stops(&mut self.sidebar.stopping, ix, &self.hosts.list[ix]);
        for (StopThen { session_id, .. }, step) in finished {
            self.after_stop(ix, session_id, step, cx);
        }
    }

    fn after_stop(
        &mut self,
        host: usize,
        session_id: String,
        step: StopStep,
        cx: &mut Context<Self>,
    ) {
        match step {
            StopStep::Waiting => {}
            // What a Delete wanted.
            StopStep::Gone(AfterStop::Delete) => {}
            StopStep::Gone(then) => self.notice(
                format!(
                    "{session_id} left the session list after its worker stopped: it was not {}.",
                    then.verb()
                ),
                true,
                cx,
            ),
            StopStep::Ready(AfterStop::Restart) => self.open_session(host, &session_id, cx),
            StopStep::Ready(AfterStop::Archive) => {
                let archived = self.hosts.archive_session(host, &session_id);
                self.after_request(archived, cx);
            }
            StopStep::Ready(AfterStop::Delete) => {
                let deleted = self.hosts.delete_session(host, &session_id);
                self.after_request(deleted, cx);
            }
        }
    }

    fn show_rename_alert(
        &self,
        host: usize,
        session_id: String,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity().downgrade();
        let field = input.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (view, field, session_id) = (view.clone(), field.clone(), session_id.clone());
            dialog
                .title("Rename session")
                .description(Input::new(&field))
                .show_cancel(true)
                .ok_text(RowAction::Rename.label())
                .on_ok(move |_, _, cx| {
                    let name = field.read(cx).value().to_string();
                    if let Err(err) = view.update(cx, |this, cx| {
                        this.rename_session(host, &session_id, &name, cx)
                    }) {
                        log::warn!("rename: {err}");
                    }
                    true
                })
        });
    }
}

/// The id of a `get_available_models` request for an agent's model picker.
pub(super) const AGENT_MODELS_PREFIX: &str = "agent-models:";

#[cfg(test)]
mod tests;

mod rename;
