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
use gpui_kit::component::h_flex;
use gpui_kit::*;
use gpui_widgets::Button;
use serde_json::{Value, json};

use super::ChatView;
use crate::host::{HostConnection, Incoming};
use crate::server::{Event, Host, SessionSummary};

mod events;
mod state;
use crate::theme::tokens;
pub(super) use state::OpenSessionState;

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
        self.recover_unanswered_sends();
        if let super::View::ProjectMove(page) = &self.view
            && self.hosts.list[page.host].account == account
        {
            self.project_move_offline(page.host, cx);
        }
        self.logins
            .panels
            .retain(|(ix, _), _| self.hosts.list[*ix].account != account);
        self.quotas
            .panels
            .retain(|(ix, _), _| self.hosts.list[*ix].account != account);
        let in_account = |ix: &usize| self.hosts.list[*ix].account == account;
        // A pending resume is lost with the link.
        if self
            .session
            .selected
            .as_ref()
            .is_none_or(|s| in_account(&s.host))
        {
            self.session.loading =
                still_opening(self.session.loading, self.session.selected.as_ref());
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
        self.session.loading = false;
        self.session.worker_stopped = true;
        cx.notify();
    }

    fn start_failed(&mut self, ix: usize, text: String, cx: &mut Context<Self>) {
        self.session.loading = still_opening(self.session.loading, self.session.selected.as_ref());
        if let Some(asleep) = self.session.waking.take_if(|target| target.host == ix) {
            self.session.selected = Some(asleep);
            self.session.worker_stopped = true;
        }
        if !self.end_new_session_start(ix, text.clone(), cx) {
            self.notice(text, true, cx);
        }
    }

    /// The open session was shown stopped, but its machine lists it running
    /// again (a hub restart briefly reports it not live): reattach.
    fn reopen_running_again(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(selected) = self.session.selected.clone().filter(|s| s.host == ix) else {
            return;
        };
        let live = self.hosts.list[ix]
            .session(&selected.session_id)
            .is_some_and(|s| s.is_live());
        if self.session.worker_stopped && live {
            self.session.worker_stopped = false;
            self.attach(&selected, cx);
            cx.notify();
        }
    }

    /// The open session's turn no longer shows as running: its events stopped.
    fn end_turn_display(&mut self) {
        self.session.main.set_running(false);
        self.session.run_started = None;
        self.interrupt_submissions();
    }

    /// The open session left its machine's list (`/delete`, `/archive`, or
    /// deleted elsewhere): close it.
    fn close_vanished_session(&mut self, ix: usize, cx: &mut Context<Self>) {
        let host = &self.hosts.list[ix];
        let vanished = self.session.selected.as_ref().is_some_and(|s| {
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
        let selected = self.session.selected.as_ref()?;
        self.hosts.list[selected.host].session(&selected.session_id)
    }

    /// The open session's machine, else this computer.
    pub(super) fn selected_host(&self) -> Option<&Host> {
        match &self.session.selected {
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
    /// on this computer, or none open): for the git branch.
    pub(super) fn local_cwd(&self) -> Option<std::path::PathBuf> {
        match &self.session.selected {
            Some(selected) if !self.hosts.list[selected.host].local => None,
            _ => Some(self.session_cwd().into()),
        }
    }

    /// Only an explicit row selection retries control after another client held it.
    pub(super) fn select_session_row(
        &mut self,
        ix: usize,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.open_session(ix, session_id, cx);
        if let Some(selected) = self.session.selected.clone()
            && selected.host == ix
            && selected.session_id == session_id
            && self.hosts.list[ix]
                .attachment()
                .is_some_and(|a| a.session_id == session_id && a.controller_busy)
        {
            self.attach(&selected, cx);
        }
    }

    /// Open `session_id` on machine `ix`: attach to a running worker, resume
    /// an ended session (TUI ones too) under the server. Running terminal
    /// sessions are not attached.
    pub(super) fn open_session(&mut self, ix: usize, session_id: &str, cx: &mut Context<Self>) {
        // A re-selection of the session that is still attaching keeps its
        // pending command (Ctrl+M before it finished opening); switching
        // to another session cancels it.
        let same_attaching = self.session.loading
            && self.is_open(ix, session_id)
            && self.hosts.list[ix].open_session_id() == Some(session_id)
            && self.hosts.list[ix].attachment().is_none();
        if !same_attaching {
            self.session.pending_command = None;
        }
        let waking = |target: &Selected| target.host == ix && target.session_id == session_id;
        self.session.waking = self.session.waking.take().filter(waking);
        self.session.pending_agent = None;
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
            self.session.loading = true;
            let resumed = self.hosts.start_session(ix, &cwd, Some(session_id));
            self.after_request(resumed, cx);
            return;
        }
        let selected = Selected {
            host: ix,
            session_id: session_id.to_owned(),
        };
        let host = &self.hosts.list[ix];
        if self.session.selected.as_ref() == Some(&selected)
            && host.is_online()
            && host.open_session_id() == Some(session_id)
        {
            self.select_main(cx);
            return;
        }
        self.leave_session(cx);
        self.session.selected = Some(selected.clone());
        self.reset_session_view(cx);
        self.session.loading = true;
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
    pub(super) fn attached_turn(&self) -> Option<crate::server::AttachedTurn<'_>> {
        let selected = self.session.selected.as_ref()?;
        if self.session.loading || self.hosts.list.get(selected.host)?.attachment().is_none() {
            return None;
        }
        let summary = if self.agents.is_loaded() {
            &[][..]
        } else {
            self.hosts.list[selected.host]
                .session(&selected.session_id)?
                .agents
                .as_slice()
        };
        Some(crate::server::AttachedTurn {
            host: selected.host,
            session_id: &selected.session_id,
            busy: self.session.main.is_running() || self.agents.has_working_child(summary),
        })
    }

    fn attach(&mut self, selected: &Selected, cx: &mut Context<Self>) {
        let attached = self.hosts.attach(selected.host, &selected.session_id);
        self.session.attach_started = attached.is_ok().then(Instant::now);
        self.after_request(attached, cx);
    }

    /// Flush a queued request, or show why it was not queued.
    pub(super) fn after_request(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => self.flush(cx),
            Err(error) => self.notice(error, true, cx),
        }
    }

    /// The open session when Pi server unloaded it: it takes prompts, which wake it.
    fn sleeping_session(&self) -> Option<&SessionSummary> {
        let open = self.session.selected.as_ref()?;
        self.hosts.list[open.host]
            .session(&open.session_id)
            .filter(|session| {
                self.session.worker_stopped && self.session.child.is_none() && session.is_unloaded()
            })
    }

    /// The open session's worker stopped and nothing wakes it but Resume.
    pub(super) fn needs_resume(&self) -> bool {
        self.session.worker_stopped && self.sleeping_session().is_none()
    }

    /// Wake the open sleeping session. Its draft stays in place until the
    /// session is attached, so a failed wake loses nothing.
    pub(super) fn wake_to_submit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.sleeping_session().is_none() {
            return false;
        }
        self.session.waking = self.session.selected.clone();
        self.resume_stopped(cx);
        true
    }

    /// Submit the draft that woke the open session, once it is attached.
    pub(super) fn submit_after_wake(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let attached = self
            .session
            .selected
            .as_ref()
            .filter(|_| !self.session.loading)
            .is_some_and(|open| self.hosts.list[open.host].attachment().is_some());
        if attached && self.session.waking.is_some() {
            self.session.waking = None;
            self.submit(window, cx);
        }
    }

    /// Above the composer of a sleeping session.
    fn render_sleeping(session: &SessionSummary, cx: &App) -> AnyElement {
        let text = match session.wakes_at_ms() {
            Some(at) => format!(
                "Sleeping until {}. A message wakes it earlier and cancels this plan.",
                crate::picker::wake_time(at, super::sidebar::unix_now())
            ),
            None => "This session is unloaded. A message wakes it.".into(),
        };
        let note = div()
            .debug_selector({
                let text = text.clone();
                move || format!("session-sleeping:{text}")
            })
            .text_sm()
            .text_color(tokens::muted_text(cx))
            .child(text);
        super::rows::column(note).into_any_element()
    }

    /// Why the open session has no worker, with Resume unless it sleeps.
    pub(super) fn render_worker_stopped(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.session.worker_stopped || self.session.child.is_some() {
            return None;
        }
        if let Some(session) = self.sleeping_session() {
            return Some(Self::render_sleeping(session, cx));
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
        if let Some(selected) = self.session.selected.clone() {
            self.session.worker_stopped = false;
            self.open_session(selected.host, &selected.session_id, cx);
        }
    }

    /// Detach from the open session; its worker keeps running.
    pub(super) fn leave_session(&mut self, cx: &mut Context<Self>) {
        self.cancel_summary_edit(true, cx);
        self.hosts.leave_pending_resumes();
        if let Some(selected) = self.session.selected.take() {
            self.hosts.detach(selected.host);
            self.flush(cx);
        }
    }

    /// Queue `/new` next to the open session, else on this computer.
    pub(super) fn queue_new_session_here(&mut self) -> Result<(), String> {
        self.session.pending_command = None;
        let ix = self.session_start_host()?;
        let cwd = self.session_cwd();
        self.hosts.start_session(ix, &cwd, None)
    }

    pub(super) fn queue_import_session(&mut self, path: &str) -> Result<(), String> {
        self.session.pending_command = None;
        let ix = self.session_start_host()?;
        self.hosts.import_session(ix, path)
    }

    fn session_start_host(&self) -> Result<usize, String> {
        match self
            .session
            .selected
            .as_ref()
            .map(|s| s.host)
            .or(self.local_host())
        {
            Some(ix) => Ok(ix),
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
        self.session.pending_command = Some(command);
        Ok(())
    }

    pub(super) fn stop_session(&mut self, ix: usize, session_id: &str, cx: &mut Context<Self>) {
        let stopped = self.hosts.stop_session(ix, session_id).map(|_| ());
        self.after_request(stopped, cx);
    }

    pub(super) fn unload_session(&mut self, ix: usize, session_id: &str, cx: &mut Context<Self>) {
        match self.hosts.unload_session(ix, session_id) {
            Ok(()) => self.flush(cx),
            Err(error) => self.session_action_errors.push(error),
        }
        // The row shows that the unload is under way.
        cx.notify();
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
        self.composer.queue = Default::default();
        // A reattach refreshes the same parent. Resolve its selected child against the new list.
        if !history["messages"].is_array() || self.session.moved_notice.is_some() {
            self.select_main(cx);
        } else if self.session.pending_agent.is_none() {
            self.session.pending_agent = self.session.child.as_ref().map(|child| child.id.clone());
        }
        // These updates arrived before this snapshot; its agent list sets membership.
        if !self.agent_sync.agent_updates.is_empty() {
            self.apply_agent_updates(cx);
        }
        self.collapse_thinking();
        self.composer.focus_after_navigation = self.session.loading;
        self.session.loading = false;
        let received = Instant::now();
        // Select a retained child before rendering parent Markdown. Defer a missing
        // child's notice until the parent history can no longer overwrite it.
        let snapshots = agents["agents"].as_array();
        let missing = snapshots.and_then(|list| self.apply_agent_list(list, cx));
        self.load_attach_history(history, cx);
        self.resolve_interrupted_prompt(history["messages"].is_array());
        if let Some(started) = self.session.attach_started.take() {
            log::info!(
                "session open: attach to snapshot {:?}, build transcript rows {:?}",
                received.duration_since(started),
                received.elapsed()
            );
        }
        if let Some(id) = missing {
            self.notice_missing_agent(&id, cx);
        }
        if snapshots.is_none() {
            self.send_attach_read(json!({"type": "get_agents"}), cx);
        }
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
        if let Some(command) = self.session.pending_command.take() {
            self.send(command, cx);
        }
    }

    pub(super) fn send_attach_read(&mut self, command: Value, cx: &mut Context<Self>) {
        let Some(selected) = &self.session.selected else {
            return;
        };
        let sent = self.hosts.attach_read(selected.host, command).map(|_| ());
        self.after_request(sent, cx);
    }

    fn load_attach_history(&mut self, history: &Value, cx: &mut Context<Self>) {
        if !history["messages"].is_array() {
            self.notice(
                "The attach snapshot did not contain session messages.".into(),
                true,
                cx,
            );
            return;
        }
        let splices = self.session.main.load_attach_history(history);
        self.show_loaded_history(splices, cx);
        self.request_status_entries(true, cx);
    }

    /// Clear what belonged to the previous session before the next one loads.
    pub(super) fn reset_session_view(&mut self, cx: &mut Context<Self>) {
        self.cancel_message_rollback();
        self.composer.focus_after_navigation = false;
        self.session.child = None;
        self.session.main = Default::default();
        self.composer.commands = Default::default();
        self.composer.suggestion = None;
        self.composer.history = None;
        self.agent_sync.agent_refresh = None;
        self.agent_sync.background_poll = None;
        super::agents::clear_session_agents(&mut self.agents, &mut self.agent_sync.agent_updates);
        self.session.footer = Default::default();
        self.session.footer.reply_speed = self.saved_reply_speed();
        self.session.branch = None;
        self.composer.queue = Default::default();
        self.workflow_display.workflows = Default::default();
        self.session.run_started = None;
        self.session.last_run_secs = None;
        self.composer.left_sends.append(&mut self.composer.sending);
        self.recover_unanswered_sends();
        self.session.working_message = None;
        self.session.worker_stopped = false;
        self.summary.summarizing = false;
        self.row_display.expanded.clear();
        let all = crate::transcript::Splice {
            range: 0..self.row_display.markdown.len(),
            count: 0,
        };
        self.sync_rows(vec![all], cx);
        cx.notify();
    }

    /// `--session <machine>:<id>`: open it once its machine lists it.
    fn open_requested_session(&mut self, own_machines_listed: bool, cx: &mut Context<Self>) {
        self.open_restored_session(cx);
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
mod tests;
