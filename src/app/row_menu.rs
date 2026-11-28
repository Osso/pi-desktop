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
//! moves the session and opens it on the target.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

use super::ChatView;
use super::agents::{close_agent_command, set_agent_thinking_command};
use super::composer_card::level_title;
use crate::agents::Agent;
use crate::server::{Host, SessionMove, SessionSummary};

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

/// The machines Move to… offers for a session on machine `from`: the other
/// online ones, in the hub's order.
pub(super) fn move_targets(hosts: &[Host], from: usize) -> Vec<String> {
    hosts
        .iter()
        .enumerate()
        .filter(|&(ix, host)| ix != from && host.is_online())
        .map(|(_, host)| host.host_id.clone())
        .collect()
}

/// The confirmation of a move plan: the session, both machines, the folder
/// action, the worker stop, a tail move, and where the archived copy stays.
pub(super) fn move_question(label: &str, from: &str, plan: &SessionMove) -> String {
    let to = &plan.to;
    let mut text = format!(
        "“{label}” moves from {from} to {to}. {} A running worker stops first.",
        plan.folder.describe(&plan.cwd, to)
    );
    if plan.tail {
        text.push_str(&format!(
            " It is {:.1} MB: only the history from its latest compaction moves.",
            plan.bytes as f64 / 1_000_000.0
        ));
    }
    text.push_str(&format!(" {from} keeps an archived copy."));
    text
}

/// The items of a sub-agent row: none unless its session is attached and the
/// agent still runs. A background job (pyrun, bash) has no model of its own.
pub(super) fn agent_actions(attached: bool, agent: &Agent) -> Vec<RowAction> {
    if !attached || !agent.is_active() {
        return Vec::new();
    }
    if agent.agent_type == "background" {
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
    /// An agent of the open session.
    Agent {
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

/// A menu builder, as `ContextMenuExt::context_menu` takes it.
type MenuBuilder = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

impl ChatView {
    /// The menu of a row with `actions`; the thinking levels are the open
    /// session's model's.
    pub(super) fn row_menu(
        &self,
        target: RowTarget,
        actions: Vec<RowAction>,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let view = cx.entity().downgrade();
        let levels = self.footer.thinking_levels().to_vec();
        let current = match target {
            RowTarget::Session { .. } => self.footer.thinking().map(str::to_owned),
            // pi's agent snapshots do not carry the thinking level.
            RowTarget::Agent { .. } => None,
        };
        let levels_menu: MenuBuilder = {
            let (view, target) = (view.clone(), target.clone());
            Rc::new(move |menu, _, _| {
                levels.iter().fold(menu, |menu, level| {
                    let (view, target, level_pick) = (view.clone(), target.clone(), level.clone());
                    menu.item(
                        PopupMenuItem::new(level_title(level))
                            .checked(current.as_deref() == Some(level.as_str()))
                            .on_click(move |_, _, cx| {
                                if let Err(err) = view.update(cx, |this, cx| {
                                    this.set_row_thinking(&target, &level_pick, cx)
                                }) {
                                    log::warn!("set thinking level: {err}");
                                }
                            }),
                    )
                })
            })
        };
        let has_levels = !self.footer.thinking_levels().is_empty();
        let targets = match &target {
            RowTarget::Session { host, .. } => move_targets(&self.hosts.list, *host),
            RowTarget::Agent { .. } => Vec::new(),
        };
        move |menu, window, cx| {
            actions.iter().fold(menu, |menu, &action| {
                // The worker's actions after a line.
                let menu = match action {
                    RowAction::Restart | RowAction::Close => menu.separator(),
                    _ => menu,
                };
                if action == RowAction::ThinkingLevel {
                    if !has_levels {
                        return menu.item(PopupMenuItem::new(action.label()).disabled(true));
                    }
                    let levels_menu = levels_menu.clone();
                    return menu.submenu(action.label(), window, cx, move |menu, window, cx| {
                        levels_menu(menu, window, cx)
                    });
                }
                if action == RowAction::MoveTo {
                    if targets.is_empty() {
                        return menu.item(PopupMenuItem::new(action.label()).disabled(true));
                    }
                    let (view, target, targets) = (view.clone(), target.clone(), targets.clone());
                    return menu.submenu(action.label(), window, cx, move |menu, _, _| {
                        targets.iter().fold(menu, |menu, to| {
                            let (view, target, to) = (view.clone(), target.clone(), to.clone());
                            menu.item(PopupMenuItem::new(to.clone()).on_click(
                                move |_, window, cx| {
                                    if let Err(err) = view.update(cx, |this, cx| {
                                        this.request_move(&target, &to, window, cx)
                                    }) {
                                        log::warn!("move to {to}: {err}");
                                    }
                                },
                            ))
                        })
                    });
                }
                let (view, target) = (view.clone(), target.clone());
                menu.item(
                    PopupMenuItem::new(action.label()).on_click(move |_, window, cx| {
                        if let Err(err) = view.update(cx, |this, cx| {
                            this.run_row_action(&target, action, window, cx)
                        }) {
                            log::warn!("{}: {err}", action.label());
                        }
                    }),
                )
            })
        }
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
            (RowTarget::Agent { id }, RowAction::SelectModel) => {
                let request = serde_json::json!({
                    "type": "get_available_models",
                    "id": format!("{AGENT_MODELS_PREFIX}{id}"),
                });
                self.send(request, cx);
            }
            (RowTarget::Agent { id }, RowAction::Close) => self.send(close_agent_command(id), cx),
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

    /// Move to… `to`: ask the session's machine for the plan first.
    fn request_move(
        &mut self,
        target: &RowTarget,
        to: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let RowTarget::Session { host, session_id } = target else {
            return;
        };
        self.sidebar.move_window = Some(window.window_handle());
        let planned = self.hosts.move_session(*host, session_id, to, true);
        self.after_request(planned, cx);
    }

    /// The plan of a Move to… arrived from machine `from`: confirm it, then move.
    pub(super) fn confirm_move(&mut self, from: usize, plan: SessionMove, cx: &mut Context<Self>) {
        let Some(handle) = self.sidebar.move_window.take() else {
            log::warn!(
                "move plan for {} with no window to confirm it",
                plan.session_id
            );
            return;
        };
        let from_id = self.hosts.list[from].host_id.clone();
        let label = self.hosts.list[from]
            .session(&plan.session_id)
            .map_or_else(|| plan.session_id.clone(), SessionSummary::label);
        let question = move_question(&label, &from_id, &plan);
        let view = cx.entity().downgrade();
        // The dialog opens once this update ends: it needs the window.
        cx.spawn(async move |_, cx| {
            let opened = handle.update(cx, |_, window, cx| {
                window.open_alert_dialog(cx, move |dialog, _, _| {
                    let (view, plan) = (view.clone(), plan.clone());
                    dialog
                        .title(format!("Move session to {}?", plan.to))
                        .description(question.clone())
                        .show_cancel(true)
                        .ok_text("Move")
                        .on_ok(move |_, _, cx| {
                            if let Err(err) = view.update(cx, |this, cx| {
                                let moved = this.hosts.move_session(
                                    from,
                                    &plan.session_id,
                                    &plan.to,
                                    false,
                                );
                                this.after_request(moved, cx);
                            }) {
                                log::warn!("move: {err}");
                            }
                            true
                        })
                });
            });
            if let Err(err) = opened {
                log::warn!("move confirmation: {err}");
            }
        })
        .detach();
    }

    /// The session left machine `from` for `moved.to`: say where the archived
    /// copy is, and open it there.
    pub(super) fn session_moved(
        &mut self,
        from: usize,
        moved: SessionMove,
        cx: &mut Context<Self>,
    ) {
        let from_id = self.hosts.list[from].host_id.clone();
        let label = moved
            .name
            .clone()
            .unwrap_or_else(|| moved.session_id.clone());
        let archived_on = moved.archived_on.clone().unwrap_or(from_id);
        let folder = moved.folder_message.clone().unwrap_or_default();
        let was_open = self
            .selected
            .as_ref()
            .is_some_and(|s| s.host == from && s.session_id == moved.session_id);
        if was_open {
            // Not "deleted or archived": it reopens on the target below.
            self.leave_session(cx);
            self.reset_session_view(cx);
        }
        let text = format!(
            "Moved “{label}” to {}. {folder} The archived copy stays on {archived_on}.",
            moved.to
        );
        let Some(to) = self.hosts.list.iter().position(|h| h.host_id == moved.to) else {
            self.notice(text, false, cx);
            self.notice(
                format!("The hub has no machine named {}", moved.to),
                true,
                cx,
            );
            return;
        };
        match self
            .hosts
            .start_session(to, &moved.cwd, Some(&moved.session_id))
        {
            Ok(()) => {
                self.moved_notice = Some((moved.session_id, text));
                self.loading = true;
                self.flush(cx);
            }
            Err(error) => {
                self.notice(text, false, cx);
                self.notice(error, true, cx);
            }
        }
    }

    /// The moved session's history loaded on its new machine: say where it came from.
    pub(super) fn show_moved_notice(&mut self, cx: &mut Context<Self>) {
        let open = self.selected.as_ref().map(|s| s.session_id.as_str());
        if let Some((_, text)) = self
            .moved_notice
            .take_if(|(id, _)| open == Some(id.as_str()))
        {
            self.notice(text, false, cx);
        }
    }

    fn set_row_thinking(&mut self, target: &RowTarget, level: &str, cx: &mut Context<Self>) {
        match target {
            RowTarget::Session { .. } => self.set_thinking_level(level, cx),
            RowTarget::Agent { id } => self.send(set_agent_thinking_command(id, level), cx),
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
        self.sidebar.stopping = Some(StopThen {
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
        let Some(pending) = stopping.take_if(|p| p.started == started) else {
            return;
        };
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
        let Some(pending) = self.sidebar.stopping.as_ref().filter(|p| p.host == ix) else {
            return;
        };
        let session = self.hosts.list[ix].session(&pending.session_id);
        let step = after_stop_step(pending.then, session);
        if step == StopStep::Waiting {
            return;
        }
        let Some(StopThen {
            host, session_id, ..
        }) = self.sidebar.stopping.take()
        else {
            return;
        };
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
        AfterStop, Agent, Host, RowAction, SessionMove, SessionSummary, StopStep, after_stop_step,
        agent_actions, move_question, move_targets, session_actions,
    };
    use crate::server::{FolderAction, Status};
    use serde_json::json;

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

    fn machine(host_id: &str, status: Status) -> Host {
        let mut host = Host::new(host_id.into(), false);
        host.status = status;
        host
    }

    #[test]
    fn move_to_offers_the_other_online_machines_in_hub_order() {
        let hosts = [
            machine("agent-server", Status::Online),
            machine("aso", Status::Online),
            machine("travel-laptop", Status::Offline("no route".into())),
            machine("build-box", Status::Online),
        ];
        assert_eq!(move_targets(&hosts, 1), ["agent-server", "build-box"]);
        assert_eq!(move_targets(&hosts, 0), ["aso", "build-box"]);
        let alone = [
            machine("agent-server", Status::Online),
            machine("aso", Status::Unknown),
        ];
        assert!(move_targets(&alone, 0).is_empty());
    }

    #[test]
    fn the_move_confirmation_names_the_target_the_folder_action_and_the_archived_copy() {
        let mut plan = SessionMove {
            session_id: "s1".into(),
            name: Some("Footer fix".into()),
            to: "agent-server".into(),
            cwd: "/src/p".into(),
            tail: false,
            bytes: 4_000,
            folder: FolderAction::Create,
            folder_message: None,
            archived_on: None,
        };
        assert_eq!(
            move_question("Footer fix", "aso", &plan),
            "“Footer fix” moves from aso to agent-server. agent-server has no folder /src/p: \
             it is created, empty. A running worker stops first. aso keeps an archived copy."
        );
        plan.tail = true;
        plan.bytes = 62_500_000;
        plan.folder = FolderAction::Existing;
        assert_eq!(
            move_question("Footer fix", "aso", &plan),
            "“Footer fix” moves from aso to agent-server. agent-server has the folder /src/p: \
             the session uses it. A running worker stops first. It is 62.5 MB: only the history \
             from its latest compaction moves. aso keeps an archived copy."
        );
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
}
