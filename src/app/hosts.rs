//! The hub connections and the open session. pi-desktop has one connection
//! per account (`hub.rs`), each reconnected with backoff when it ends; an
//! account's hub reaches every machine of that account. The open session is a `(machine, session id)`
//! pair: opening one attaches to its worker (an ended one is resumed first);
//! leaving it detaches, and its worker keeps running. All of the session's
//! RPC goes through [`crate::server::Hosts`] as `session_rpc` envelopes
//! tagged with the machine's `hostId`.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use crate::host::{HostConnection, Incoming};
use crate::server::{Event, Host, HostEvent, SessionSummary};
use crate::theme::tokens;

pub(super) const ATTACH_STATUS_PREFIX: &str = "attach-status:";

/// The open session: a machine index and a session id.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct Selected {
    pub host: usize,
    pub session_id: String,
}

/// One account's hub transport. `generation` tells apart the lines of an
/// earlier connection that are still queued.
#[derive(Default)]
pub(super) struct Link {
    /// The command that reaches the hub; empty when the hub file is broken.
    pub argv: Vec<String>,
    conn: Option<HostConnection>,
    generation: u64,
    retries: u32,
    /// When the next connection attempt starts, while the hub is down.
    pub retry_at: Option<Instant>,
}

impl Link {
    pub(super) fn new(argv: Vec<String>) -> Self {
        Self {
            argv,
            ..Default::default()
        }
    }
}

/// 2 s doubling to 60 s, plus up to a quarter of jitter.
fn reconnect_delay(retries: u32) -> Duration {
    let base = Duration::from_secs(2u64 << retries.min(5)).min(Duration::from_secs(60));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    base + base.mul_f64(f64::from(nanos % 1000) / 4000.0)
}

impl ChatView {
    /// Connect account `account`'s hub.
    pub(super) fn connect_hub(&mut self, account: usize, cx: &mut Context<Self>) {
        let link = &mut self.links[account];
        link.generation += 1;
        link.retry_at = None;
        let generation = link.generation;
        match HostConnection::spawn(&self.hosts.accounts[account].hub, &link.argv) {
            Ok((conn, lines)) => {
                link.conn = Some(conn);
                self.hosts.connected(account);
                self.flush(cx);
                self.listen(account, generation, lines, cx);
            }
            Err(err) => self.connection_lost(account, format!("{err:#}"), cx),
        }
    }

    fn listen(
        &mut self,
        account: usize,
        generation: u64,
        mut lines: UnboundedReceiver<Incoming>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Some(first) = lines.next().await {
                // Apply everything already queued in one update.
                let mut batch = vec![first];
                while let Ok(next) = lines.try_recv() {
                    batch.push(next);
                }
                let applied =
                    this.update(cx, |this, cx| this.receive(account, generation, batch, cx));
                if applied.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn receive(
        &mut self,
        account: usize,
        generation: u64,
        batch: Vec<Incoming>,
        cx: &mut Context<Self>,
    ) {
        for incoming in batch {
            if self.links[account].generation != generation {
                return;
            }
            match incoming {
                Incoming::Event(message) => {
                    let events = self.hosts.receive(account, message);
                    self.flush(cx);
                    for event in events {
                        self.on_hub_event(account, event, cx);
                    }
                }
                Incoming::Malformed { line, error } => {
                    let hub = &self.hosts.accounts[account].hub;
                    log::warn!("{hub}: unreadable line ({error}): {line}");
                }
                Incoming::Closed(reason) => self.connection_lost(account, reason, cx),
            }
        }
        cx.notify();
    }

    /// Write each account's queued commands to its hub.
    pub(super) fn flush(&mut self, cx: &mut Context<Self>) {
        for account in 0..self.links.len() {
            let commands = self.hosts.take_outbox(account);
            let Some(conn) = self.links[account].conn.as_mut() else {
                continue;
            };
            let failed = commands.iter().find_map(|command| conn.send(command).err());
            if let Some(err) = failed {
                self.connection_lost(account, format!("{err:#}"), cx);
            }
        }
    }

    /// End the transport and try again later. Every machine keeps its last
    /// known sessions; the header and the machines list show the reason.
    fn connection_lost(&mut self, account: usize, reason: String, cx: &mut Context<Self>) {
        let link = &mut self.links[account];
        link.conn = None;
        link.generation += 1;
        let reason = reason.trim().to_owned();
        log::warn!("hub {}: {reason}", self.hosts.accounts[account].hub);
        if self.hosts.disconnected(account, reason).is_some() {
            self.end_turn_display();
        }
        let in_account = |ix: &usize| self.hosts.list[*ix].account == account;
        // A pending resume is lost with the link.
        if self.selected.as_ref().is_none_or(|s| in_account(&s.host)) {
            self.loading = still_opening(self.loading, self.selected.as_ref());
        }
        // So is the New session page's start: it gets no answer.
        if let Some(ix) = self.new_session_start_host().filter(in_account) {
            let error = "The link to the hub was lost before the session started.";
            self.end_new_session_start(ix, error.to_owned(), cx);
        }
        self.sync_directory_listing(cx);
        self.schedule_reconnect(account, cx);
    }

    fn schedule_reconnect(&mut self, account: usize, cx: &mut Context<Self>) {
        let link = &mut self.links[account];
        let delay = reconnect_delay(link.retries);
        link.retries += 1;
        link.retry_at = Some(Instant::now() + delay);
        let generation = link.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                let link = &this.links[account];
                if link.generation == generation && link.conn.is_none() {
                    this.connect_hub(account, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn on_hub_event(&mut self, account: usize, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::HubOnline => self.links[account].retries = 0,
            Event::Rejected(reason) => self.connection_lost(account, reason, cx),
            Event::Changed | Event::MachinesListed => {
                self.sync_directory_listing(cx);
                let own_machines_listed = account == 0 && matches!(event, Event::MachinesListed);
                self.open_requested_session(own_machines_listed, cx);
            }
            Event::Failed(text) => self.notice(text, true, cx),
            Event::Host(ix, event) => self.on_host_event(ix, event, cx),
        }
    }

    fn on_host_event(&mut self, ix: usize, event: HostEvent, cx: &mut Context<Self>) {
        let selected_here = self.selected.as_ref().is_some_and(|s| s.host == ix);
        match event {
            HostEvent::Rpc(event) => {
                if selected_here {
                    self.apply_rpc(event, cx);
                }
            }
            HostEvent::LeftRpc(response) => self.left_send_answered(&response),
            HostEvent::Online => {
                // Reopen the session that was open when the machine or the
                // hub went away.
                if let Some(selected) = self.selected.clone().filter(|_| selected_here) {
                    self.attach(&selected, cx);
                }
            }
            HostEvent::Offline { attached } => {
                self.host_went_offline(ix, selected_here && attached.is_some(), cx)
            }
            HostEvent::Changed => {
                self.reopen_running_again(ix, cx);
                self.continue_after_stop(ix, cx);
                self.close_vanished_session(ix, cx);
                self.open_requested_session(false, cx);
            }
            HostEvent::Attached {
                session_id,
                read_only,
                dialogs,
                history,
                agents,
            } => {
                if self.is_open(ix, &session_id) {
                    // Dialogs sent before this attachment, e.g. while another
                    // session was open or the link was down.
                    self.main.restore_dialogs(&dialogs);
                    self.session_attached(read_only, &history, agents, cx);
                }
            }
            HostEvent::AttachmentEnded { session_id } => self.attachment_ended(ix, &session_id, cx),
            HostEvent::Started { session_id } => {
                // The command waits for this session's attachment, not another one's.
                let command = self.pending_command.take();
                self.open_session(ix, &session_id, cx);
                self.pending_command = command;
            }
            HostEvent::Answered { .. } => {}
            HostEvent::Listed { path, dirs } => self.directory_listed(ix, &path, dirs, cx),
            HostEvent::MovePlanned(plan) => self.confirm_move(ix, *plan, cx),
            HostEvent::Moved(moved) => self.session_moved(ix, *moved, cx),
            HostEvent::Unarchived { session_id, open } => {
                if open {
                    self.open_session(ix, &session_id, cx);
                }
            }
            HostEvent::StartFailed(text) => self.start_failed(ix, text, cx),
            HostEvent::Failed(text) => self.notice(text, true, cx),
        }
    }

    /// A machine dropped off the hub: end its pending start, and stop showing
    /// the open session's turn when `open_attached` is that machine's session.
    fn host_went_offline(&mut self, ix: usize, open_attached: bool, cx: &mut Context<Self>) {
        let name = self.hosts.list[ix].host_id.clone();
        let error = format!("{name} went offline before the session started.");
        self.end_new_session_start(ix, error, cx);
        if !open_attached {
            return;
        }
        self.end_turn_display();
        self.notice(
            format!(
                "{name} lost its link to the hub. The session keeps running there and reopens when {name} is back."
            ),
            true,
            cx,
        );
    }

    fn attachment_ended(&mut self, ix: usize, session_id: &str, cx: &mut Context<Self>) {
        if !self.is_open(ix, session_id) {
            return;
        }
        self.end_turn_display();
        self.loading = false;
        self.worker_stopped = true;
        cx.notify();
    }

    fn start_failed(&mut self, ix: usize, text: String, cx: &mut Context<Self>) {
        self.loading = still_opening(self.loading, self.selected.as_ref());
        if !self.end_new_session_start(ix, text.clone(), cx) {
            self.notice(text, true, cx);
        }
    }

    /// The open session was shown stopped, but its machine lists it running
    /// again (a hub restart briefly reports it not live): reattach.
    fn reopen_running_again(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(selected) = self.selected.clone().filter(|s| s.host == ix) else {
            return;
        };
        let live = self.hosts.list[ix]
            .session(&selected.session_id)
            .is_some_and(|s| s.is_live());
        if self.worker_stopped && live {
            self.worker_stopped = false;
            self.attach(&selected, cx);
            cx.notify();
        }
    }

    /// The open session's turn no longer shows as running: its events stopped.
    fn end_turn_display(&mut self) {
        self.main.set_running(false);
        self.run_started = None;
        for pending in std::mem::take(&mut self.sending) {
            self.restore_submission(pending.message);
        }
    }

    /// The open session left its machine's list (`/delete`, `/archive`, or
    /// deleted elsewhere): close it.
    fn close_vanished_session(&mut self, ix: usize, cx: &mut Context<Self>) {
        let host = &self.hosts.list[ix];
        let vanished = self.selected.as_ref().is_some_and(|s| {
            s.host == ix && host.is_online() && host.session(&s.session_id).is_none()
        });
        if !vanished {
            return;
        }
        self.leave_session(cx);
        self.reset_session_view(cx);
        self.notice("The session was deleted or archived.".into(), false, cx);
    }

    /// When account `account`'s hub is down: when the next attempt starts.
    pub(super) fn hub_retry_text(&self, account: usize) -> String {
        match self.links[account].retry_at {
            Some(at) => {
                let left = at.saturating_duration_since(Instant::now());
                match left.as_secs_f32().ceil() as u64 {
                    0 => "Reconnecting…".to_owned(),
                    secs => format!("Retrying in {secs} s"),
                }
            }
            None => "Fix the hub file and restart pi-desktop".to_owned(),
        }
    }

    /// The open session's summary, when its machine lists it.
    pub(super) fn selected_session(&self) -> Option<&SessionSummary> {
        let selected = self.selected.as_ref()?;
        self.hosts.list[selected.host].session(&selected.session_id)
    }

    /// The open session's machine, else this computer.
    pub(super) fn selected_host(&self) -> Option<&Host> {
        match &self.selected {
            Some(selected) => Some(&self.hosts.list[selected.host]),
            None => self.local_host().map(|ix| &self.hosts.list[ix]),
        }
    }

    pub(super) fn local_host(&self) -> Option<usize> {
        self.hosts.list.iter().position(|h| h.local)
    }

    /// The open session's working directory (on its machine), else ours.
    pub(super) fn session_cwd(&self) -> String {
        match self.selected_session() {
            Some(session) => session.cwd.clone(),
            None => app_cwd(),
        }
    }

    /// The working directory when its files are readable here (a session
    /// on this computer, or none open): for git branch and `@file`
    /// completion.
    pub(super) fn local_cwd(&self) -> Option<std::path::PathBuf> {
        match &self.selected {
            Some(selected) if !self.hosts.list[selected.host].local => None,
            _ => Some(self.session_cwd().into()),
        }
    }

    /// Open `session_id` on machine `ix`: attach to a running worker, resume
    /// an ended session (TUI ones too) under the server. Running terminal
    /// sessions are not attached.
    pub(super) fn open_session(&mut self, ix: usize, session_id: &str, cx: &mut Context<Self>) {
        self.pending_command = None;
        self.pending_agent = None;
        // The chosen session shows in place of the inbox, the sessions
        // list or the New session page; a picker belonged to the previous one.
        self.view = super::View::Transcript;
        self.picker = None;
        let Some(session) = self.hosts.list[ix].session(session_id) else {
            self.notice(
                format!("{session_id} is not listed on this machine"),
                true,
                cx,
            );
            return;
        };
        if session.in_terminal() {
            self.open_in_terminal(ix, session_id, cx);
            return;
        }
        if !session.is_live() {
            // Resuming takes a worker start, then the attach below.
            let cwd = session.cwd.clone();
            self.leave_session(cx);
            self.reset_session_view(cx);
            self.loading = true;
            let resumed = self.hosts.start_session(ix, &cwd, Some(session_id));
            self.after_request(resumed, cx);
            return;
        }
        let selected = Selected {
            host: ix,
            session_id: session_id.to_owned(),
        };
        let host = &self.hosts.list[ix];
        if self.selected.as_ref() == Some(&selected)
            && host.is_online()
            && host.open_session_id() == Some(session_id)
        {
            self.select_main(cx);
            return;
        }
        self.leave_session(cx);
        self.selected = Some(selected.clone());
        self.reset_session_view(cx);
        self.loading = true;
        self.attach(&selected, cx);
    }

    /// A running TUI session opens in a terminal through remote-agent.
    fn open_in_terminal(&mut self, ix: usize, session_id: &str, cx: &mut Context<Self>) {
        // remote-agent reaches a machine as this user, not as another account.
        if self.hosts.list[ix].account != 0 {
            let error = "This session runs in a terminal of another account: open it there.";
            self.notice(error.to_owned(), true, cx);
            return;
        }
        let host = self.hosts.list[ix].host_id.clone();
        let session_id = session_id.to_owned();
        let opening = cx
            .background_executor()
            .spawn(async move { crate::terminal_attach::open(&host, &session_id) });
        cx.spawn(async move |this, cx| {
            if let Err(error) = opening.await {
                let _ = this.update(cx, |this, cx| this.notice(format!("{error:#}"), true, cx));
            }
        })
        .detach();
    }

    /// The live turn state is local only while the open session is attached.
    pub(super) fn attached_turn(&self) -> Option<(&Selected, bool)> {
        let selected = self.selected.as_ref()?;
        if self.loading || self.hosts.list.get(selected.host)?.attachment().is_none() {
            return None;
        }
        Some((selected, self.main.is_running()))
    }

    fn attach(&mut self, selected: &Selected, cx: &mut Context<Self>) {
        let attached = self.hosts.attach(selected.host, &selected.session_id);
        self.attach_started = attached.is_ok().then(Instant::now);
        self.after_request(attached, cx);
    }

    /// Flush a queued request, or show why it was not queued.
    pub(super) fn after_request(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => self.flush(cx),
            Err(error) => self.notice(error, true, cx),
        }
    }

    /// In place of the composer when the open session's worker stopped.
    pub(super) fn render_worker_stopped(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.worker_stopped || self.child.is_some() {
            return None;
        }
        let card = super::header::panel(cx).child(
            h_flex()
                .gap_3()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .text_color(tokens::muted_text(cx))
                        .child("This session's worker stopped."),
                )
                .child(
                    Button::new("resume-worker")
                        .label("Resume session")
                        .primary()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.resume_stopped(cx))),
                ),
        );
        Some(super::rows::column(card).into_any_element())
    }

    /// The Resume button: start the stopped session's worker again.
    fn resume_stopped(&mut self, cx: &mut Context<Self>) {
        if let Some(selected) = self.selected.clone() {
            self.worker_stopped = false;
            self.open_session(selected.host, &selected.session_id, cx);
        }
    }

    /// Detach from the open session; its worker keeps running.
    pub(super) fn leave_session(&mut self, cx: &mut Context<Self>) {
        self.hosts.leave_pending_resumes();
        if let Some(selected) = self.selected.take() {
            self.hosts.detach(selected.host);
            self.flush(cx);
        }
    }

    /// Queue `/new` next to the open session, else on this computer.
    pub(super) fn queue_new_session_here(&mut self) -> Result<(), String> {
        self.pending_command = None;
        let host = self.selected.as_ref().map(|s| s.host).or(self.local_host());
        match host {
            Some(ix) => {
                let cwd = self.session_cwd();
                self.hosts.start_session(ix, &cwd, None)
            }
            None => {
                let why = self.hosts.require_hub(0).err().unwrap_or_else(|| {
                    "This computer is not among the hub's machines: pick a project in the sidebar and use its New session button.".to_owned()
                });
                Err(why)
            }
        }
    }

    /// A command for a session when none is open (typed text, Ctrl+M's
    /// model list): start one here and send it once it opens.
    pub(super) fn queue_start_with_command(&mut self, command: Value) -> Result<(), String> {
        self.queue_new_session_here()?;
        self.pending_command = Some(command);
        Ok(())
    }

    pub(super) fn stop_session(&mut self, ix: usize, session_id: &str, cx: &mut Context<Self>) {
        let stopped = self.hosts.stop_session(ix, session_id);
        self.after_request(stopped, cx);
    }

    /// Paint the snapshot before the hub's buffered live events.
    fn session_attached(
        &mut self,
        read_only: bool,
        history: &Value,
        agents: Value,
        cx: &mut Context<Self>,
    ) {
        // The snapshot has no queued text. Only queue updates on this attachment are current.
        self.queue = Default::default();
        // A reattach refreshes the same parent. Resolve its selected child against the new list.
        if !history["messages"].is_array() || self.moved_notice.is_some() {
            self.select_main(cx);
        } else if self.pending_agent.is_none() {
            self.pending_agent = self.child.as_ref().map(|child| child.id.clone());
        }
        // These updates arrived before this snapshot; its agent list sets membership.
        if !self.agent_updates.is_empty() {
            self.apply_agent_updates(cx);
        }
        self.collapse_thinking();
        self.focus_after_navigation = self.loading;
        self.loading = false;
        let received = Instant::now();
        // A sidebar child click needs the parent's history model, not its Markdown.
        // History errors and move notices still belong to the main transcript.
        if history["messages"].is_array() && self.moved_notice.is_none() {
            self.select_snapshot_child(&agents, cx);
        }
        self.load_attach_history(history, cx);
        if let Some(started) = self.attach_started.take() {
            log::info!(
                "session open: attach to snapshot {:?}, build transcript rows {:?}",
                received.duration_since(started),
                received.elapsed()
            );
        }
        self.load_attach_agents(agents, cx);
        // The server reads get_state before the history sequence watermark.
        // State changes in that gap may not be replayed, so refresh it live.
        self.refresh_footer_with(Self::send_attach_read, cx);
        self.send_attach_read(json!({"type": "get_commands"}), cx);
        if read_only {
            self.notice(
                "Another client controls this session: it is shown read-only.".into(),
                false,
                cx,
            );
        }
        if let Some(command) = self.pending_command.take() {
            self.send(command, cx);
        }
    }

    fn select_snapshot_child(&mut self, agents: &Value, cx: &mut Context<Self>) {
        let child = self.pending_agent.take_if(|target| {
            agents["agents"].as_array().is_some_and(|list| {
                list.iter()
                    .any(|agent| agent["id"].as_str() == Some(target.as_str()))
            })
        });
        if let Some(target) = child {
            self.select_pending_child(target, cx);
        }
    }

    fn load_attach_agents(&mut self, agents: Value, cx: &mut Context<Self>) {
        if agents["agents"].is_array() {
            let mut response =
                json!({"type": "response", "command": "get_agents", "success": true});
            // Move the list into the response; json! would serialize the whole list again.
            response["data"] = agents;
            self.apply_rpc(response, cx);
        } else {
            self.send_attach_read(json!({"type": "get_agents"}), cx);
        }
    }

    pub(super) fn send_attach_read(&mut self, command: Value, cx: &mut Context<Self>) {
        let Some(selected) = &self.selected else {
            return;
        };
        let sent = self.hosts.attach_read(selected.host, command);
        self.after_request(sent, cx);
    }

    fn load_attach_history(&mut self, history: &Value, cx: &mut Context<Self>) {
        self.attach_status_request += 1;
        if !history["messages"].is_array() {
            self.notice(
                "The attach snapshot did not contain session messages.".into(),
                true,
                cx,
            );
            return;
        }
        let splices = self.main.load_attach_history(history);
        self.show_loaded_history(splices, cx);
        self.request_status_entries(
            Some(format!(
                "{ATTACH_STATUS_PREFIX}{}",
                self.attach_status_request
            )),
            cx,
        );
    }

    /// Clear what belonged to the previous session before the next one loads.
    pub(super) fn reset_session_view(&mut self, cx: &mut Context<Self>) {
        self.cancel_message_rollback();
        self.focus_after_navigation = false;
        self.child = None;
        self.main = Default::default();
        self.commands = Default::default();
        self.suggestion = None;
        self.history = None;
        self.agent_refresh = None;
        super::agents::clear_session_agents(&mut self.agents, &mut self.agent_updates);
        self.footer = Default::default();
        self.branch = None;
        self.queue = Default::default();
        self.workflows = Default::default();
        self.run_started = None;
        self.left_sends.append(&mut self.sending);
        self.working_message = None;
        self.worker_stopped = false;
        self.summarizing = false;
        self.expanded.clear();
        let all = crate::transcript::Splice {
            range: 0..self.markdown.len(),
            count: 0,
        };
        self.sync_rows(vec![all], cx);
        cx.notify();
    }

    /// `--session <machine>:<id>`: open it once its machine lists it.
    fn open_requested_session(&mut self, own_machines_listed: bool, cx: &mut Context<Self>) {
        let Some((machine, session_id)) = self.open_on_start.clone() else {
            return;
        };
        // The user's own account: `--session` names a host id.
        let position =
            (self.hosts.list.iter()).position(|h| h.account == 0 && h.host_id == machine);
        let Some(ix) = position else {
            if own_machines_listed {
                self.open_on_start = None;
                self.notice(format!("The hub has no machine named {machine}"), true, cx);
            }
            return;
        };
        let host = &self.hosts.list[ix];
        // A session list can introduce the machine before its status arrives.
        if host.status == crate::server::Status::Unknown || host.session(&session_id).is_none() {
            return;
        }
        self.open_on_start = None;
        self.open_session(ix, &session_id, cx);
    }
}

/// Whether a session still opens once a start failed or the link went
/// down: an attach to the selected session does; a resume (no session
/// selected until it starts) does not.
fn still_opening(loading: bool, selected: Option<&Selected>) -> bool {
    loading && selected.is_some()
}

/// Whether "Opening…" shows once a resume start is sent: with no session
/// selected; a selected one stays shown until the resumed session opens.
pub(super) fn opening_on_resume(loading: bool, selected: Option<&Selected>) -> bool {
    loading || selected.is_none()
}

pub(super) fn app_cwd() -> String {
    std::env::current_dir()
        .map(|dir| dir.display().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{Selected, opening_on_resume, reconnect_delay, still_opening};
    use std::time::Duration;

    #[test]
    fn a_failed_resume_stops_opening_but_an_attach_keeps_opening() {
        // A resume clears the selection and waits for its start: when the
        // start fails, "Opening the session…" must end.
        assert!(!still_opening(true, None));
        // An attach to another session in progress keeps its spinner.
        let attaching = Selected {
            host: 1,
            session_id: "s2".into(),
        };
        assert!(still_opening(true, Some(&attaching)));
        assert!(!still_opening(false, Some(&attaching)));
    }

    #[test]
    fn moving_another_session_keeps_the_open_one_shown_even_when_its_start_fails() {
        let open = Selected {
            host: 0,
            session_id: "a".into(),
        };
        // Session a is shown; session b moves and resumes on the target.
        let loading = opening_on_resume(false, Some(&open));
        assert!(!loading, "a stays shown while b starts");
        // b's start fails: a is still shown, not a spinner.
        assert!(!still_opening(loading, Some(&open)));
        // With nothing open, the moved session shows "Opening…" until it starts.
        assert!(opening_on_resume(false, None));
    }

    #[gpui_kit::test]
    fn opening_a_listed_child_keeps_parent_history_and_live_updates(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::transcript::Row;
        use serde_json::json;

        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.open_session_agent(0, "s1", "helper".into(), cx);
            let message = |text| json!({"role":"assistant", "content":[{"type":"text", "text":text}]});
            let parent = json!({"messages":[message("parent note")]});
            chat.session_attached(false, &parent, json!({"agents":[{"id":"helper"}]}), cx);
            let frames = chat.hosts.take_outbox(0);
            let mut requests = frames.iter().map(|f| &f["command"]).filter(|cmd| cmd["type"] == "get_agent_messages");
            let request = requests.next().expect("the selected child needs its history");
            assert_eq!(request["agentId"], "helper");
            assert!(requests.next().is_none());
            chat.apply_rpc(json!({"type":"response", "command":"get_agent_messages", "id":request["id"], "success":true, "data":{"messages":[message("child note")]}}), cx);
            chat.apply_rpc(json!({"type":"message_end", "message":message("later parent note")}), cx);
            assert_eq!(chat.shown().rows(), [Row::Text("child note".into())]);
            chat.select_main(cx);
            assert_eq!(chat.shown().rows(), [Row::Text("parent note".into()), Row::Text("later parent note".into())]);
        });
    }

    #[gpui_kit::test]
    fn reattach_refreshes_the_selected_child_only_while_listed(cx: &mut gpui_kit::TestAppContext) {
        use crate::transcript::Row;
        use serde_json::json;
        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.select_agent(Some("cedar".into()), cx);
            let first = chat.hosts.take_outbox(0);
            let parent = json!({"messages":[{"role":"user", "content":"new parent history"}]});
            chat.session_attached(false, &parent, json!({"agents":[{"id":"cedar"}]}), cx);
            let sent = chat.hosts.take_outbox(0);
            let mut reads = sent.iter().map(|f| &f["command"]).filter(|cmd| cmd["type"] == "get_agent_messages");
            let read = reads.next().expect("refresh selected child");
            assert!(reads.next().is_none());
            assert_eq!(read["agentId"], "cedar");
            assert_ne!(read["id"], first.last().unwrap()["command"]["id"]);
            chat.apply_rpc(json!({"type":"response","command":"get_agent_messages","id":read["id"],"success":true,"data":{"messages":[{"role":"assistant","content":[{"type":"text","text":"new child history"}]}]}}), cx);
            assert_eq!(chat.shown().rows(), [Row::Text("new child history".into())]);
            chat.session_attached(false, &parent, json!({"agents":[]}), cx);
            assert!(chat.child.is_none());
            assert!(chat.main.rows().iter().any(|r| matches!(r, Row::User(text, _) if text.as_ref()=="new parent history")));
            assert!(!chat.hosts.take_outbox(0).iter().any(|f| f["command"]["type"]=="get_agent_messages"));
        });
    }

    #[gpui_kit::test]
    fn reselecting_child_during_recovery_still_loads_its_history(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::transcript::Row;
        use serde_json::json;
        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.select_agent(Some("cedar".into()), cx);
            chat.session_attached(false, &json!({"messages":[]}), json!({}), cx);
            chat.open_agent_transcript(Some("cedar".into()), cx);
            chat.hosts.take_outbox(0);
            chat.apply_rpc(
                json!({"type":"response", "command":"get_agents", "success":true,
                "data":{"agents":[{"id":"cedar"}]}}),
                cx,
            );
            let sent = chat.hosts.take_outbox(0);
            let reads: Vec<_> = sent
                .iter()
                .map(|frame| &frame["command"])
                .filter(|cmd| cmd["type"] == "get_agent_messages")
                .collect();
            assert_eq!(reads.len(), 1);
            assert_eq!(reads[0]["agentId"], "cedar");
            chat.apply_rpc(
                json!({"type":"response", "command":"get_agent_messages",
                "id":reads[0]["id"], "success":true, "data":{"messages":[{"role":"assistant",
                "content":[{"type":"text","text":"Recovered cedar page"}]}]}}),
                cx,
            );
            assert_eq!(
                chat.shown().rows(),
                [Row::Text("Recovered cedar page".into())]
            );
        });
    }

    #[gpui_kit::test]
    fn a_child_update_refreshes_history_after_an_unusable_recovery_list(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use serde_json::json;
        for response in [
            json!({"success":false,"error":"Lookup interrupted"}),
            json!({"success":true,"data":{"agents":null}}),
        ] {
            let (_, chat) = crate::app::tests::open_chat(cx);
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.select_agent(Some("cedar".into()), cx);
                chat.session_attached(false, &json!({"messages":[]}), json!({}), cx);
                chat.hosts.take_outbox(0);
                let mut reply = response;
                reply["type"] = json!("response");
                reply["command"] = json!("get_agents");
                chat.apply_rpc(reply, cx);
                assert!(chat.hosts.take_outbox(0).is_empty());
                chat.apply_rpc(
                    json!({"type":"agent_updated","agent":{"id":"cedar","revision":2}}),
                    cx,
                );
                chat.apply_agent_updates(cx);
                let sent = chat.hosts.take_outbox(0);
                assert_eq!(sent.len(), 1);
                let command = &sent[0]["command"];
                assert_eq!(command["type"], "get_agent_messages");
                assert_eq!(command["agentId"], "cedar");
            });
        }
    }

    #[gpui_kit::test]
    fn reattach_orders_queued_agent_updates_before_snapshot_membership(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use serde_json::json;
        let (_, chat) = crate::app::tests::open_chat(cx);
        let child = |id, revision, name| json!({"id":id,"revision":revision,"displayName":name,"lifecycle":"running","agentType":"implement"});
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            for agent in [
                child("gone", 1, "Old helper"),
                child("kept", 4, "Updated helper"),
            ] {
                chat.apply_rpc(json!({"type":"agent_updated","agent":agent}), cx);
            }
            chat.session_attached(
                false,
                &json!({"messages":[]}),
                json!({"agents":[child("kept",2,"Earlier name")]}),
                cx,
            );
            chat.apply_rpc(
                json!({"type":"agent_updated","agent":child("new",1,"New helper")}),
                cx,
            );
        });
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(4));
        cx.run_until_parked();
        chat.read_with(cx, |chat, _| {
            let names: Vec<_> = chat.agents.list().iter().map(|a| a.name.as_str()).collect();
            assert_eq!(names, ["Updated helper", "New helper"]);
        });
    }

    #[gpui_kit::test]
    fn a_fallback_list_removes_older_updates_but_accepts_later_children(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use serde_json::json;
        let (_, chat) = crate::app::tests::open_chat(cx);
        let update = |id| json!({"type":"agent_updated", "agent":{"id":id,"revision":1}});
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.select_agent(Some("old".into()), cx);
            chat.session_attached(false, &json!({"messages":[]}), json!({}), cx);
            chat.hosts.take_outbox(0);
            chat.apply_rpc(update("old"), cx);
            chat.apply_rpc(
                json!({"type":"response", "command":"get_agents", "success":true,
                "data":{"agents":[]}}),
                cx,
            );
            chat.apply_rpc(update("new"), cx);
        });
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(4));
        cx.run_until_parked();
        chat.update(cx, |chat, _| {
            assert!(chat.child.is_none());
            let ids: Vec<_> = chat.agents.list().iter().map(|a| a.id.as_str()).collect();
            assert_eq!(ids, ["new"]);
            assert!(
                !chat
                    .hosts
                    .take_outbox(0)
                    .iter()
                    .any(|frame| frame["command"]["type"] == "get_agent_messages")
            );
        });
    }

    #[gpui_kit::test]
    fn reattach_discards_old_queue_labels_until_a_new_queue_update(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use serde_json::json;
        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.apply_rpc(json!({"type":"queue_update","steering":["Check the index"],"followUp":["Publish the report"]}), cx);
            assert!(!chat.queue.is_empty());
            chat.session_attached(false, &json!({"messages":[]}), json!({"agents":[]}), cx);
            assert!(chat.queue.is_empty());
            let outgoing = chat.hosts.take_outbox(0);
            assert!(!outgoing.iter().any(|frame| frame["command"]["type"] == "clear_queue"));
            chat.apply_rpc(json!({"type":"queue_update","steering":[],"followUp":["Review the summary"]}), cx);
            assert!(!chat.queue.is_empty());
        });
    }

    #[test]
    fn reconnects_back_off_to_a_minute() {
        let first = reconnect_delay(0);
        assert!(first >= Duration::from_secs(2) && first <= Duration::from_millis(2500));
        let later = reconnect_delay(20);
        assert!(later >= Duration::from_secs(60) && later <= Duration::from_secs(75));
    }
}
