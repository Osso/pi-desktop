//! The right-click menus of the sidebar's rows. A right-click opens the menu
//! and does not open or select the row.
//!
//! A session row: Rename, Select model, Thinking level, Stop (while a turn
//! runs), Restart, Move to…, Archive, Delete. A sub-agent row: Select
//! model, Thinking level, Close. Model, thinking, Stop and the sub-agent items go through the
//! attached session's RPC, so they show for the open session and its agents
//! only. Sub-agents change through pi's `call_tool` RPC with the
//! `set_agent_model` and `close_agent` tools. Restart, Archive and Delete
//! stop the worker first (pi refuses to archive or delete a running
//! session), wait until the machine lists the session as ended, then open,
//! archive or delete it. Archive and Delete ask first. Move to… lists the
//! other online machines; picking one asks pi for the plan (`move_session`
//! dry run), asks to confirm it with the target and the folder action, then
//! moves the session and opens it on the target. An eligible remote main
//! session can be granted remote execution on this computer's Pi server.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::ChatView;
use super::agents::close_agent_command;
use super::composer_card::level_title;
use super::hosts::Selected;
use super::move_session::move_targets;
use crate::agents::Agent;
use crate::remote_grants::{self, Change};
use crate::server::{Host, Hosts, SessionSummary};

/// How long a Restart, Archive or Delete waits for the worker to stop.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// One item of a row's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowAction {
    Rename,
    SelectModel,
    ThinkingLevel,
    Stop,
    Restart,
    MoveTo,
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
            Self::SelectModel => "Select model",
            Self::ThinkingLevel => "Thinking level",
            Self::Stop => "Stop",
            Self::Restart => "Restart",
            Self::MoveTo => "Move to…",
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
    /// The session left the machine's list.
    Gone,
}

fn after_stop_step(then: AfterStop, session: Option<&SessionSummary>) -> StopStep {
    match session {
        None => StopStep::Gone,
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

/// One item of a row menu's submenu: a thinking level or a Move to… machine.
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

/// The session and the local policy that lets its row offer a grant.
#[derive(Clone)]
struct RemoteExecutionTarget {
    agent_dir: PathBuf,
    local_host_id: String,
    remote_host_id: String,
    session_id: String,
}

impl RemoteExecutionTarget {
    fn read_for_row(
        hosts: &Hosts,
        target: &RowTarget,
        agent_dir: &Path,
    ) -> anyhow::Result<Option<Self>> {
        let RowTarget::Session { host, session_id } = target else {
            return Ok(None);
        };
        let Some(remote) = hosts.list.get(*host) else {
            return Ok(None);
        };
        if remote.local || remote.account != 0 {
            return Ok(None);
        }
        let Some(local) = hosts.list.iter().find(|host| host.local) else {
            return Ok(None);
        };
        if !remote_grants::read_exceptions_enabled(agent_dir)? {
            return Ok(None);
        }
        Ok(Some(Self {
            agent_dir: agent_dir.to_owned(),
            local_host_id: local.host_id.clone(),
            remote_host_id: remote.host_id.clone(),
            session_id: session_id.clone(),
        }))
    }

    fn label(&self, change: Change) -> String {
        let verb = match change {
            Change::Grant => "Allow",
            Change::Revoke => "Revoke",
        };
        format!("{verb} tools and sub-agents on {}", self.local_host_id)
    }

    fn menu_item(self, change: Change) -> PopupMenuItem {
        PopupMenuItem::new(self.label(change))
            .on_click(move |_, window, cx| self.apply(change, window, cx))
    }

    fn apply(&self, change: Change, window: &mut Window, cx: &mut App) {
        let target = self.clone();
        let executor = cx.background_executor().clone();
        let task = cx.background_executor().spawn(async move {
            if !remote_grants::read_exceptions_enabled(&target.agent_dir)? {
                anyhow::bail!("Local settings no longer refuse remote execution");
            }
            change
                .send(&target.remote_host_id, &target.session_id, &executor)
                .await
        });
        let host = self.local_host_id.clone();
        window
            .spawn(cx, async move |cx| {
                let notice = match task.await {
                    Ok(()) => {
                        let state = match change {
                            Change::Grant => "allowed",
                            Change::Revoke => "revoked",
                        };
                        Notification::success(format!("Remote execution {state} on {host}"))
                    }
                    Err(err) => remote_execution_error("update remote execution", &err),
                };
                let _ = cx.update(|window, cx| window.push_notification(notice, cx));
            })
            .detach();
    }
}

fn remote_execution_error(operation: &str, err: &anyhow::Error) -> Notification {
    let message = format!("Could not {operation}: {err:#}");
    log::warn!("{message}");
    Notification::error(message)
}

struct RowMenuItems {
    view: WeakEntity<ChatView>,
    target: RowTarget,
    actions: Vec<RowAction>,
    thinking: Rc<Vec<SubItem>>,
    moves: Rc<Vec<SubItem>>,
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

    fn read_remote_target(&self, cx: &App) -> anyhow::Result<Option<RemoteExecutionTarget>> {
        let (Some(view), Some(dir)) = (self.view.upgrade(), remote_grants::agent_dir()) else {
            return Ok(None);
        };
        RemoteExecutionTarget::read_for_row(&view.read(cx).hosts, &self.target, &dir)
    }

    fn fetch_remote_item(
        self: Rc<Self>,
        target: RemoteExecutionTarget,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) {
        let executor = cx.background_executor().clone();
        let task = cx
            .background_executor()
            .spawn(async move { remote_grants::fetch_list(&executor).await });
        cx.spawn_in(window, async move |menu, cx| {
            let result = task.await;
            let _ = menu.update_in(cx, |menu, window, cx| {
                let item = match result {
                    Ok(grants) => {
                        let change = grants.change_for(&target.remote_host_id, &target.session_id);
                        Some(target.menu_item(change))
                    }
                    Err(err) => {
                        let notice = remote_execution_error("list remote execution grants", &err);
                        window.push_notification(notice, cx);
                        None
                    }
                };
                menu.rebuild(window, cx, |menu, window, cx| {
                    self.build(menu, window, cx)
                        .when_some(item, |menu, item| menu.separator().item(item))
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
            target,
        });
        move |menu, window, cx| {
            let menu = items.build(menu, window, cx);
            match items.read_remote_target(cx) {
                Ok(Some(target)) => {
                    items.clone().fetch_remote_item(target, window, cx);
                    menu.separator().item(
                        PopupMenuItem::new("Checking remote execution grants…").disabled(true),
                    )
                }
                Ok(None) => menu,
                Err(err) => {
                    let notice = remote_execution_error("read remote execution settings", &err);
                    window.push_notification(notice, cx);
                    menu
                }
            }
        }
    }

    fn thinking_items(&self, target: &RowTarget) -> Vec<SubItem> {
        let current = match target {
            RowTarget::Session { .. } => self.footer.thinking(),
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

    /// Move to…'s submenu: the session's other online machines.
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
            (RowTarget::Agent { owner, .. }, _) if self.selected.as_ref() != Some(owner) => (),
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
            RowAction::ThinkingLevel | RowAction::MoveTo | RowAction::Close => {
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
                if self.selected.as_ref() == Some(owner) {
                    self.set_child_effort(id, level, cx);
                }
            }
        }
    }

    /// A dialog with the session's name; Enter or Rename saves it, as the
    /// sessions list's rename does.
    fn open_rename_dialog(
        &mut self,
        host: usize,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.hosts.list[host]
            .session(&session_id)
            .and_then(|s| s.name.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Session name");
            state.set_value(current, window, cx);
            state
        });
        // Lives as long as the input, which the dialog holds.
        cx.subscribe_in(&input, window, {
            let session_id = session_id.clone();
            move |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let name = input.read(cx).value().to_string();
                    this.rename_session(host, &session_id, &name, cx);
                    window.close_dialog(cx);
                }
            }
        })
        .detach();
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
        input.update(cx, |input, cx| input.focus(window, cx));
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
            StopStep::Gone => self.notice(
                format!("{session_id} left the session list after its worker stopped."),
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
}

/// The id of a `get_available_models` request for an agent's model picker.
pub(super) const AGENT_MODELS_PREFIX: &str = "agent-models:";

#[cfg(test)]
mod tests {
    use super::{
        AfterStop, Agent, Change, Host, Hosts, Instant, RemoteExecutionTarget, RowAction,
        RowTarget, SessionSummary, StopStep, StopThen, after_stop_step, agent_actions,
        session_actions, take_finished_stops,
    };
    use serde_json::json;
    use std::fs;

    fn agent(agent_type: &str, lifecycle: &str) -> Agent {
        Agent::from_summary(&json!({"id": "agent_1", "displayName": "helper",
            "agentType": agent_type, "lifecycle": lifecycle}))
        .unwrap()
    }

    fn summary(status: &str) -> SessionSummary {
        SessionSummary::from_value(&json!({"sessionId": "s1", "cwd": "/p", "status": status,
            "owner": "server", "runtimeInstanceId": "rt-1"}))
        .unwrap()
    }

    use RowAction::*;

    #[test]
    fn the_open_session_row_offers_stop_only_while_its_turn_runs() {
        assert_eq!(
            session_actions(true, true, true),
            [
                Rename,
                SelectModel,
                ThinkingLevel,
                Stop,
                Restart,
                MoveTo,
                Archive,
                Delete
            ]
        );
        assert_eq!(
            session_actions(true, false, true),
            [
                Rename,
                SelectModel,
                ThinkingLevel,
                Restart,
                MoveTo,
                Archive,
                Delete
            ]
        );
    }

    #[test]
    fn another_session_row_offers_only_the_machine_actions() {
        assert_eq!(
            session_actions(false, false, true),
            [Rename, Restart, MoveTo, Archive, Delete]
        );
        // A terminal session has no server worker to stop, restart or move.
        assert_eq!(session_actions(false, false, false), [Rename]);
    }

    #[test]
    fn the_remote_execution_item_requires_local_policy_and_an_own_remote_main_session() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        let mut hosts = Hosts::new("agent-server", "aso");
        let mut foreign = Host::new("agent-server".into(), false);
        foreign.account = hosts.add_account("allison@agent-server");
        hosts.list = vec![
            Host::new("aso".into(), true),
            Host::new("agent-server".into(), false),
            foreign,
        ];
        let session = |host| RowTarget::Session {
            host,
            session_id: "s1".into(),
        };
        let item_for =
            |target| RemoteExecutionTarget::read_for_row(&hosts, &target, dir.path()).unwrap();
        assert!(item_for(session(1)).is_none());
        for implicit_or_enabled in [r#"{}"#, r#"{"server":{"allowRemoteExecution":true}}"#] {
            fs::write(&settings, implicit_or_enabled).unwrap();
            assert!(item_for(session(1)).is_none());
        }
        fs::write(&settings, r#"{"server":{"allowRemoteExecution":false}}"#).unwrap();
        let target = item_for(session(1)).unwrap();
        assert_eq!(
            target.label(Change::Grant),
            "Allow tools and sub-agents on aso"
        );
        assert_eq!(
            target.label(Change::Revoke),
            "Revoke tools and sub-agents on aso"
        );
        assert!(item_for(session(0)).is_none());
        assert!(item_for(session(2)).is_none());
        assert!(
            item_for(RowTarget::Agent {
                owner: super::Selected {
                    host: 0,
                    session_id: "s1".into()
                },
                id: "agent_1".into()
            })
            .is_none()
        );
        fs::write(&settings, r#"{"server":{"allowRemoteExecution":true}}"#).unwrap();
        assert!(item_for(session(1)).is_none());
    }

    #[gpui_kit::test]
    fn an_old_session_menu_cannot_change_or_stop_the_new_session(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::{submission_tests::switch_session_and_render, tests::open_chat};
        use gpui_kit::AppContext as _;
        let (window, chat) = open_chat(cx);
        let target = RowTarget::Session {
            host: 0,
            session_id: "s1".into(),
        };
        let child = RowTarget::Agent {
            owner: super::Selected {
                host: 0,
                session_id: "s1".into(),
            },
            id: "agent_1".into(),
        };
        let snapshot = json!({"id":"agent_1", "agentType":"implement", "lifecycle":"running"});
        let (effort, child_effort) = chat.update(cx, |chat, _| {
            chat.links.clear();
            chat.agents.load(std::slice::from_ref(&snapshot));
            chat.footer.apply(&json!({"type":"response", "command":"get_state", "success":true, "data":{"model":{"id":"parent", "reasoning":true}, "thinkingLevel":"low"}}));
            chat.hosts.list[0].sessions.push(SessionSummary::from_value(&json!({"sessionId":"s2", "cwd":"/work", "owner":"server", "runtimeInstanceId":"r2"})).unwrap());
            let high = |target| chat.thinking_items(target).into_iter().find(|item| item.title == "High").unwrap();
            (high(&target), high(&child))
        });
        switch_session_and_render(cx, window, &chat, "s2", "r2");
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.main.set_running(true);
                chat.agents.load(&[snapshot]);
                (child_effort.pick)(chat, window, cx);
                chat.run_row_action(&child, SelectModel, window, cx);
                chat.run_row_action(&child, Close, window, cx);
                (effort.pick)(chat, window, cx);
                chat.run_row_action(&target, SelectModel, window, cx);
                chat.run_row_action(&target, Stop, window, cx);
                let frames = chat.hosts.take_outbox(0);
                assert!(frames.is_empty(), "commands from the old menu: {frames:?}");
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn child_row_effort_uses_that_agents_level_not_the_parent_model(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::open_chat;
        use gpui_kit::AppContext as _;
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.footer.apply(&json!({"type":"response", "command":"get_state", "success":true,
                "data":{"model":{"id":"parent", "reasoning":false}, "thinkingLevel":"off"}}));
            chat.agents.load(&[json!({"id":"child-2", "lifecycle":"running", "agentType":"implement", "model":{"modelId":"child-model", "thinkingLevel":"high"}})]);
            let items = chat.thinking_items(&RowTarget::Agent { owner: chat.selected.clone().unwrap(), id:"child-2".into() });
            let checked: Vec<_> = items.iter().filter(|item| item.checked).map(|item| item.title.as_ref()).collect();
            assert_eq!(checked, ["High"]);
            let low = items.iter().find(|item| item.title == "Low").unwrap();
            (low.pick)(chat, window, cx);
            let sent = chat.hosts.take_outbox(0);
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0]["command"]["params"], json!({"agentId":"child-2", "thinkingLevel":"low"}));
            chat.agents.update(&json!({"id":"child-2", "agentType":"implement", "lifecycle":"completed", "revision":2}));
            (low.pick)(chat, window, cx);
            assert!(chat.hosts.take_outbox(0).is_empty(), "an open submenu cannot change a finished agent");
        })).unwrap();
    }

    #[test]
    fn a_running_sub_agent_offers_model_thinking_and_close() {
        assert_eq!(
            agent_actions(true, &agent("implement", "running")),
            [SelectModel, ThinkingLevel, Close]
        );
        assert_eq!(
            agent_actions(true, &agent("explore", "waiting_for_input")),
            [SelectModel, ThinkingLevel, Close]
        );
        assert_eq!(
            agent_actions(true, &agent("background", "running")),
            [Close]
        );
    }

    #[test]
    fn a_finished_or_unattached_sub_agent_has_no_menu() {
        assert_eq!(agent_actions(true, &agent("implement", "completed")), []);
        assert_eq!(agent_actions(false, &agent("implement", "running")), []);
    }

    #[test]
    fn archive_waits_for_the_stopped_worker_then_runs() {
        let running = summary("running");
        let ended = summary("ended");
        let steps = [Some(&running), Some(&running), Some(&ended)]
            .map(|session| after_stop_step(AfterStop::Archive, session));
        assert_eq!(
            steps,
            [
                StopStep::Waiting,
                StopStep::Waiting,
                StopStep::Ready(AfterStop::Archive)
            ]
        );
        assert_eq!(after_stop_step(AfterStop::Delete, None), StopStep::Gone);
    }

    #[test]
    fn a_second_stop_then_does_not_drop_the_first() {
        let session = |id: &str, status: &str| {
            SessionSummary::from_value(&json!({"sessionId": id, "cwd": "/p", "status": status,
                "owner": "server", "runtimeInstanceId": "rt-1"}))
            .unwrap()
        };
        let pending = |host, id: &str, then| StopThen {
            host,
            session_id: id.into(),
            then,
            started: Instant::now(),
        };
        // Archive s1, then Delete s2 before s1's worker has stopped.
        let mut stopping = vec![
            pending(0, "s1", AfterStop::Archive),
            pending(0, "s2", AfterStop::Delete),
            pending(1, "s9", AfterStop::Restart),
        ];
        let mut aso = Host::new("aso".into(), false);
        aso.sessions = vec![session("s1", "running"), session("s2", "running")];
        assert!(take_finished_stops(&mut stopping, 0, &aso).is_empty());
        // s1 ends first: its archive runs; s2 and the other machine's stop keep waiting.
        aso.sessions = vec![session("s1", "ended"), session("s2", "running")];
        let done: Vec<(String, StopStep)> = take_finished_stops(&mut stopping, 0, &aso)
            .into_iter()
            .map(|(p, step)| (p.session_id, step))
            .collect();
        assert_eq!(done, [("s1".into(), StopStep::Ready(AfterStop::Archive))]);
        // s2 ends: its delete still runs.
        aso.sessions = vec![session("s1", "ended"), session("s2", "ended")];
        let done: Vec<(String, StopStep)> = take_finished_stops(&mut stopping, 0, &aso)
            .into_iter()
            .map(|(p, step)| (p.session_id, step))
            .collect();
        assert_eq!(done, [("s2".into(), StopStep::Ready(AfterStop::Delete))]);
        let left: Vec<&str> = stopping.iter().map(|p| p.session_id.as_str()).collect();
        assert_eq!(left, ["s9"]);
    }
}
