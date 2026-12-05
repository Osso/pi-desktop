//! The chat window: agents sidebar, transcript scroller over a composer.

mod agents;
mod attach;
mod builtins;
mod child_background;
mod composer;
mod composer_card;
mod dialog;
mod diffview;
mod footer;
mod header;
mod hosts;
mod image_view;
mod inbox;
mod message_rollback;
mod move_session;
pub mod new_session;
mod parent_background;
mod paste;
mod pdf;
pub mod picker;
mod row_menu;
mod rows;
mod scroll;
pub mod sessions_view;
mod settings;
mod sidebar;
#[cfg(test)]
mod submission_tests;
mod temp_file;
mod tools;
mod update;
mod workflows;

use crate::theme::tokens;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::{ActiveTheme as _, IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::agents::Agents;
use crate::commands::Commands;
use crate::footer::Footer;
use crate::questions::QuestionsForm;
use crate::server::Hosts;
use crate::transcript::{Row, Splice, ToolStatus, Transcript};

const MANUAL_DETACH_PREFIX: &str = "manual-detach-";

/// What the main body shows, one at a time; only its sidebar entry is
/// highlighted. Settings and pickers show above the transcript's composer.
enum View {
    Transcript,
    Settings,
    /// The inbox, with the question or idle session whose panel is open.
    Inbox {
        open: Option<InboxOpen>,
    },
    /// Ctrl+L's list of every session.
    Sessions(sessions_view::SessionsView),
    /// The New session page (Ctrl+N, a machine's New session button).
    NewSession(Box<new_session::NewSessionPage>),
}

/// An inbox entry whose panel is open: a question's form, or an idle
/// session's last reply and prompt box. Each holds the machine index and id.
#[derive(Clone, Debug, PartialEq)]
enum InboxOpen {
    Question(usize, String),
    Session(usize, String),
}

pub struct ChatView {
    /// The hub connection's state and the machines it reports: status,
    /// sessions and questions.
    hosts: Hosts,
    /// A newer release and its install progress (`app/update.rs`).
    update_state: crate::update::UpdateState,
    update_offer_id: usize,
    local_server_error: Option<String>,
    /// The sidebar's project images (see [`crate::project_icons`]).
    project_icons: crate::project_icons::ProjectIcons,
    /// The machines and projects whose fold the user flipped in the
    /// sessions list (offline machines start folded).
    toggled_groups: std::collections::HashSet<sessions_view::Group>,
    /// The hub transport.
    /// One hub transport per account, as [`Hosts::accounts`].
    links: Vec<hosts::Link>,
    /// The open session, attached or attaching.
    selected: Option<hosts::Selected>,
    /// A command given with no session open (a prompt, Ctrl+M), sent once the session started for it opens.
    pending_command: Option<Value>,
    /// Child selection to resolve against the attachment's agent list.
    pending_agent: Option<String>,
    /// `--session <machine>:<id>`, opened once its machine lists it.
    open_on_start: Option<(String, String)>,
    /// A Move to…'s result for session `.0`, shown once its history loads
    /// on the new machine (opening clears the transcript's notices).
    moved_notice: Option<(String, String)>,
    /// The main session's transcript.
    main: Transcript,
    agents: Agents,
    /// `agent_updated` snapshots not yet applied; flushed every 3 s.
    agent_updates: Vec<serde_json::Value>,
    agent_refresh: Option<Task<()>>,
    child_request_sequence: u64,
    /// What the main body shows.
    view: View,
    /// A session is opening: set until its history arrives or it fails.
    loading: bool,
    attach_started: Option<std::time::Instant>,
    /// The suggestion chosen with Up/Down. None highlights the first match as the user types.
    suggestion: Option<usize>,
    /// `@file` matches for the composer's last (cwd, query): a render must
    /// not walk the directory again while the text stays the same.
    file_matches: Option<((std::path::PathBuf, String), Vec<String>)>,
    /// Distinguishes status requests from successive attachments of a session.
    attach_status_request: u64,
    /// The open session's worker stopped: a Resume button replaces the composer.
    worker_stopped: bool,
    footer: Footer,
    /// Slash commands for completion.
    commands: Commands,
    queue: composer::Queue,
    /// Returned text to prepend when its draft renders (`None`: no session selected).
    composer_restores: std::collections::HashMap<Option<hosts::Selected>, String>,
    /// The first Esc of a double Esc (the rollback picker).
    last_escape: Option<std::time::Instant>,
    rollback: message_rollback::RollbackRequest,
    /// Unsent text, files and their copy state for sessions not open.
    drafts: std::collections::HashMap<hosts::Selected, composer::Draft>,
    /// The session whose draft the composer holds (`None`: no session open).
    draft_owner: Option<hosts::Selected>,
    /// Goal / mission cards shown in full (by command name); others show one line.
    expanded_workflows: std::collections::HashSet<&'static str>,
    /// A `/tree` branch summary is running; Esc stops it.
    summarizing: bool,
    pasted_images: paste::PastedImages,
    /// Expanded rows: tool calls by id, thinking blocks as `thinking:<row>`.
    expanded: std::collections::HashSet<String>,
    /// Ctrl+Shift+B hides the sidebar.
    sidebar: sidebar::SidebarState,
    /// The right-side diff panel (header toggle).
    diff: diffview::DiffPanel,
    /// Pasted images waiting to be sent with the next message.
    attachments: Vec<std::path::PathBuf>,
    /// Their copies on the session's machine when it is another one.
    uploads: attach::Uploads,
    /// Messages sent while their attachments still copied, oldest first.
    waiting: std::collections::VecDeque<attach::WaitingSend>,
    /// While a turn runs, Enter queues a follow-up instead of steering.
    enter_queues: bool,
    /// When the running turn started (`agent_start`), for "Thinking... 12s".
    run_started: Option<std::time::Instant>,
    /// Submitted messages stay in the composer until pi displays or rejects them.
    sending: Vec<composer::Submission>,
    /// Sends of sessions left before pi answered: a rejection returns them to their draft.
    left_sends: Vec<composer::Submission>,
    next_submission: u64,
    /// Dismissed question IDs by storage machine. They remain in the Inbox.
    closed_questions: std::collections::HashMap<usize, std::collections::HashSet<String>>,
    /// pi's `working_status` message (e.g. a Supervisor wait), shown in
    /// place of "Working".
    working_message: Option<String>,
    /// Distinguishes Ctrl+B requests from automatic detaches after steering.
    manual_detach_sequence: u64,
    /// Git branch of the working directory, refreshed when a run settles.
    branch: Option<String>,
    /// The child agent shown instead of the main session.
    child: Option<agents::ChildView>,
    /// Markdown state for each `Row::Text`, parallel to the shown transcript's rows.
    markdown: Vec<Option<Entity<TextViewState>>>,
    scroller: Entity<MessageScrollerState>,
    /// Index of the earlier prompt Up/Down recalled into the composer.
    history: Option<usize>,
    /// Painted row heights, for PageUp/PageDown.
    row_heights: scroll::RowHeights,
    input: Entity<TextareaState>,
    /// Text of the synthetic message `PI_DESKTOP_BENCH=stream` grows.
    bench_text: String,
    /// Model or session picker.
    picker: Option<picker::PickerState>,
    /// Panel for the main session's active extension dialog.
    dialog: Option<dialog::DialogPanel>,
    /// Form for the transcript's active `ask_questions` request.
    questions: Option<QuestionsPanel>,
    image_viewer: image_view::ImageViewer,
    /// Keep downloaded PDFs available to the external viewer until Desktop closes.
    pdf_copies: Vec<tempfile::TempPath>,
    workflows: crate::workflows::Workflows,
    /// Keeps the window's shortcuts working while no composer is shown.
    root_focus: FocusHandle,
    /// Restore the composer keyboard when navigation shows a transcript.
    focus_after_navigation: bool,
    _subscriptions: Vec<Subscription>,
}

impl ChatView {
    /// `open`: a machine and session id to open once the machine lists it.
    pub fn new(
        open: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::without_hub(open, window, cx);
        match crate::hub::load().and_then(|hubs| Ok((hubs, crate::hub::hostname()?))) {
            Ok((hubs, hostname)) => {
                view.hosts = Hosts::new(&hubs[0].name, &hostname);
                for hub in &hubs[1..] {
                    view.hosts.add_account(&hub.name);
                }
                view.links = (hubs.into_iter())
                    .map(|hub| hosts::Link::new(hub.argv))
                    .collect();
                for account in 0..view.links.len() {
                    view.connect_hub(account, cx);
                }
            }
            Err(err) => {
                view.hosts.accounts[0].status =
                    crate::server::Status::Offline(format!("hub file: {err:#}"))
            }
        }
        view
    }

    /// The local server is independent of the account hubs. In particular, a
    /// missing local install must not prevent a remote-only user from working.
    pub fn check_local_server(
        &self,
        ensure: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let check = cx.background_executor().spawn(async move { ensure() });
        cx.spawn(async move |view, cx| {
            if let Err(error) = check.await {
                log::warn!("local server unavailable: {error:#}");
                let _ = view.update(cx, |view, cx| {
                    view.local_server_error = Some(format!("{error:#}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The window before the hub connection starts.
    fn without_hub(
        open: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let scroller = cx.new(|cx| MessageScrollerState::new(0, cx));
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 12)
                .submit_on_enter(true)
                .placeholder("Ask anything, or / for commands")
        });
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.suggestion = None;
                cx.notify();
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.on_app_quit(|this: &mut Self, _| {
            this.pasted_images.remove_all();
            async {}
        })
        .detach();
        let mut view = Self {
            hosts: Hosts::new("", ""),
            update_state: Default::default(),
            update_offer_id: 0,
            local_server_error: None,
            project_icons: crate::project_icons::ProjectIcons::load(),
            toggled_groups: Default::default(),
            links: vec![hosts::Link::default()],
            selected: None,
            pending_command: None,
            pending_agent: None,
            open_on_start: open,
            moved_notice: None,
            root_focus: cx.focus_handle(),
            focus_after_navigation: false,
            main: Transcript::default(),
            agents: Agents::default(),
            agent_updates: Vec::new(),
            agent_refresh: None,
            child_request_sequence: 0,
            view: View::Transcript,
            loading: false,
            attach_started: None,
            suggestion: None,
            file_matches: None,
            attach_status_request: 0,
            worker_stopped: false,
            footer: Footer::default(),
            commands: Commands::default(),
            queue: composer::Queue::default(),
            composer_restores: Default::default(),
            last_escape: None,
            rollback: Default::default(),
            drafts: Default::default(),
            draft_owner: None,
            expanded_workflows: Default::default(),
            summarizing: false,
            pasted_images: paste::PastedImages::default(),
            expanded: Default::default(),
            sidebar: Default::default(),
            diff: Default::default(),
            attachments: Vec::new(),
            uploads: attach::Uploads::new(),
            waiting: Default::default(),
            enter_queues: false,
            run_started: None,
            sending: Vec::new(),
            left_sends: Vec::new(),
            next_submission: 0,
            closed_questions: Default::default(),
            working_message: None,
            manual_detach_sequence: 0,
            branch: None,
            child: None,
            markdown: Vec::new(),
            scroller,
            row_heights: Default::default(),
            history: None,
            input,
            bench_text: String::new(),
            picker: None,
            dialog: None,
            questions: None,
            image_viewer: image_view::ImageViewer::new(cx),
            pdf_copies: Vec::new(),
            workflows: crate::workflows::Workflows::default(),
            _subscriptions: vec![subscription],
        };
        // The prompt box's own Up/Down/Tab bindings run before key listeners:
        // the suggestion keys are taken ahead of them here.
        let this = cx.entity().downgrade();
        view._subscriptions
            .push(cx.intercept_keystrokes(move |event, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if !this.image_viewer.is_open()
                        && this.on_suggestion_key(&event.keystroke, window, cx)
                    {
                        cx.stop_propagation();
                    }
                });
            }));
        view.tick(cx);
        view
    }

    /// Once a second while a turn runs: advance "Thinking..." and the
    /// elapsed time of running tool calls; while the hub is down, its retry
    /// countdown.
    fn tick(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let alive = this.update(cx, |this, cx| {
                    if this.run_started.is_some() || this.has_review_countdown() {
                        this.refresh_running_tools(cx);
                        cx.notify();
                    } else if this.links.iter().any(|link| link.retry_at.is_some()) {
                        // The hub error counts down to the next attempt.
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The latest `[Supervisor]` line counts down to the next review.
    fn has_review_countdown(&self) -> bool {
        self.shown().rows().iter().any(|row| {
            matches!(
                row,
                Row::Supervisor {
                    review_at: Some(_),
                    ..
                }
            )
        })
    }

    /// Re-render the shown transcript's running tool calls and review countdown.
    fn refresh_running_tools(&mut self, cx: &mut Context<Self>) {
        let splices = self
            .shown()
            .rows()
            .iter()
            .enumerate()
            .filter(|(_, row)| match row {
                Row::Tool(t) => t.status == ToolStatus::Running,
                Row::Supervisor { review_at, .. } => review_at.is_some(),
                _ => false,
            })
            .map(|(ix, _)| Splice {
                range: ix..ix + 1,
                count: 1,
            })
            .collect();
        self.refresh_rows(splices, cx);
    }

    /// Apply an RPC event or response of the open session.
    fn apply_rpc(&mut self, mut event: Value, cx: &mut Context<Self>) {
        self.on_submission_response(&event);
        match event["type"].as_str() {
            Some("agent_start") => self.run_started = Some(std::time::Instant::now()),
            Some("agent_settled") => self.run_started = None,
            Some("response") if event["command"] == "detach_running_tool" => {
                self.report_manual_detach(&event, cx);
                return;
            }
            Some("working_status") => {
                self.working_message = event["message"].as_str().map(str::to_owned);
                return;
            }
            // Attached mid-turn: the turn is already running.
            Some("response") if event["command"] == "get_state" && event["success"] == true => {
                let streaming = event["data"]["isStreaming"] == true;
                self.apply_turn_snapshot(streaming);
            }
            _ => {}
        }
        if self.image_viewer.receive_rpc(&event)
            || self.on_workflow_event(&event, cx)
            || self.on_footer_event(&event, cx)
            || self.on_agent_event(&mut event, cx)
            || self.on_picker_event(&event, cx)
            || self.on_builtin_response(&event, cx)
            || self.on_composer_event(&event, cx)
        {
            return;
        }
        if event["type"] == "response" && event["command"] == "get_entries" {
            self.apply_status_entries(&event, cx);
            return;
        }
        let splices = self.main.apply(&event);
        if !splices.is_empty()
            && event["message"]["role"] == "user"
            && event["message"]["inputSource"] != "extension"
        {
            self.confirm_echo(
                &crate::transcript::text_blocks(&event["message"]["content"]),
                None,
            );
        }
        if event["command"] == "get_messages" {
            self.show_loaded_history(splices, cx);
        } else if self.child.is_none() {
            self.sync_rows(splices, cx);
        }
    }

    fn apply_turn_snapshot(&mut self, streaming: bool) {
        self.main.set_running(streaming);
        if streaming {
            self.run_started.get_or_insert_with(std::time::Instant::now);
        } else {
            self.run_started = None;
        }
    }

    fn apply_status_entries(&mut self, event: &Value, cx: &mut Context<Self>) {
        let attach_request = event["id"]
            .as_str()
            .and_then(|id| id.strip_prefix(hosts::ATTACH_STATUS_PREFIX));
        let splices = match attach_request {
            Some(id) if id.parse::<u64>() == Ok(self.attach_status_request) => {
                let splices = self.main.apply_attach_statuses(event);
                if self.child.is_none() {
                    self.shift_expanded_rows(&splices);
                }
                splices
            }
            Some(_) => return,
            // A tree reload needs new history after it gets the status entries.
            None => {
                let splices = self.main.apply(event);
                self.send(json!({"type": "get_messages"}), cx);
                splices
            }
        };
        if self.child.is_none() {
            self.sync_rows(splices, cx);
        }
    }

    fn show_loaded_history(&mut self, splices: Vec<Splice>, cx: &mut Context<Self>) {
        if self.child.is_none() {
            self.sync_rows(splices, cx);
            self.scroller
                .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        }
        self.show_moved_notice(cx);
    }

    /// Ctrl+B: move the open session's running tool call to a background
    /// job, as the TUI's `app.tool.background` does.
    fn background_running_tool(&mut self, cx: &mut Context<Self>) {
        if self.child.is_some() {
            if let Some(target) = self.child_tool_target() {
                self.background_child_tool(&target, cx);
            } else if !self.body_view() {
                self.notice(
                    "No detachable tool was reported for this child.".into(),
                    false,
                    cx,
                );
            }
            return;
        }
        if self.selected.is_none() || !self.main.is_running() {
            return;
        }
        self.detach_parent_tool(cx);
    }

    /// Ask the open session to move its running tool call to a background job.
    fn detach_parent_tool(&mut self, cx: &mut Context<Self>) {
        self.manual_detach_sequence += 1;
        let id = format!("{MANUAL_DETACH_PREFIX}{}", self.manual_detach_sequence);
        self.send(json!({"type": "detach_running_tool", "id": id}), cx);
    }

    fn report_manual_detach(&mut self, event: &Value, cx: &mut Context<Self>) {
        let manual = event["id"]
            .as_str()
            .is_some_and(|id| id.starts_with(MANUAL_DETACH_PREFIX));
        if !manual {
            return;
        }
        let (text, error) = if event["success"] == false {
            let reason = event["error"].as_str().unwrap_or("unknown error");
            (format!("Could not move tool to background: {reason}"), true)
        } else if event["data"]["detached"] == true {
            ("Detached tool to background job".into(), false)
        } else {
            ("No running tool could move to the background".into(), false)
        };
        if self.child.is_none() {
            self.notice(text, error, cx);
        } else {
            log::warn!("{text}");
            self.main.push_notice(text, error);
        }
    }

    fn notice(&mut self, text: String, error: bool, cx: &mut Context<Self>) {
        log::warn!("{text}");
        // A failure ends whatever was opening.
        self.loading &= !error;
        let splices = self.shown_mut().push_notice(text, error);
        self.sync_rows(splices, cx);
    }

    /// Send an RPC command to the open session, in a `session_rpc` envelope;
    /// a notice says why it could not be sent.
    fn send(&mut self, command: Value, cx: &mut Context<Self>) {
        if let Err(error) = self.queue_rpc(command, cx) {
            self.notice(error, true, cx);
        }
    }

    /// [`Self::send`] that returns why the command could not be sent.
    fn queue_rpc(&mut self, command: Value, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(host) = self.selected.as_ref().map(|s| s.host) else {
            return Err(
                "No session is open: pick one in the sidebar, or type a message to start one."
                    .into(),
            );
        };
        self.hosts.session_rpc(host, command)?;
        self.flush(cx);
        Ok(())
    }

    /// `!command` runs in pi's shell and goes into the context of the next
    /// prompt; `!!command` stays out of it, as in the TUI.
    fn run_shell(&mut self, command: &str, cx: &mut Context<Self>) {
        let (command, exclude) = match command.strip_prefix('!') {
            Some(command) => (command.trim(), true),
            None => (command.trim(), false),
        };
        if command.is_empty() {
            return;
        }
        let (id, splices) = self.main.start_shell(command);
        self.sync_rows(splices, cx);
        let bash =
            json!({"type": "bash", "id": id, "command": command, "excludeFromContext": exclude});
        if let Err(error) = self.queue_rpc(bash, cx) {
            // The card ends with the reason instead of running forever.
            let failed = json!({"type": "response", "command": "bash", "id": id,
                "success": false, "error": error});
            let splices = self.main.apply(&failed);
            self.sync_rows(splices, cx);
        }
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
    }

    fn shown(&self) -> &Transcript {
        self.child
            .as_ref()
            .map_or(&self.main, |child| &child.transcript)
    }

    fn shown_mut(&mut self) -> &mut Transcript {
        match self.child.as_mut() {
            Some(child) => &mut child.transcript,
            None => &mut self.main,
        }
    }

    /// Mirror the shown transcript's splices into the markdown cache and the
    /// scroller, then re-measure the work groups they touched: a group's
    /// header and card edges depend on its other rows.
    fn sync_rows(&mut self, splices: Vec<Splice>, cx: &mut Context<Self>) {
        let changed: Vec<std::ops::Range<usize>> = splices
            .iter()
            .map(|s| s.range.start..s.range.start + s.count)
            .collect();
        self.refresh_rows(splices, cx);
        let rows = self.shown().rows();
        // A full history replacement has no neighboring work rows to refresh.
        if matches!(changed.as_slice(), [range] if range.start == 0 && range.end == rows.len()) {
            return;
        }
        for range in changed {
            let affected = crate::worklog::affected_range(rows, range);
            if !affected.is_empty() {
                self.refresh_row_layout(affected.clone(), affected.len(), cx);
            }
        }
    }

    fn refresh_rows(&mut self, splices: Vec<Splice>, cx: &mut Context<Self>) {
        for Splice { range, count } in splices {
            // Borrow the fields directly: `shown()` would borrow all of `self`.
            let shown = self.child.as_ref().map_or(&self.main, |c| &c.transcript);
            let rows = &shown.rows()[range.start..range.start + count];
            let mut old = self
                .markdown
                .drain(range.clone())
                .collect::<Vec<_>>()
                .into_iter();
            let mut new = Vec::with_capacity(count);
            for row in rows {
                let reused = old.next().flatten();
                new.push(match row {
                    Row::Text(text) | Row::User(text, _) => {
                        Some(image_view::sync_message_markdown(text, reused, cx))
                    }
                    Row::Incoming(text) => {
                        reused.map(|state| image_view::sync_message_markdown(text, Some(state), cx))
                    }
                    _ => None,
                });
            }
            self.markdown.splice(range.start..range.start, new);
            self.refresh_row_layout(range, count, cx);
        }
    }

    fn refresh_row_layout(
        &self,
        range: std::ops::Range<usize>,
        count: usize,
        cx: &mut Context<Self>,
    ) {
        self.row_heights.forget_changed(&range, count);
        self.scroller.update(cx, |scroller, cx| {
            scroll::update_list_rows(scroller, range, count, cx)
        });
    }

    fn composer_recipient_available(&self) -> bool {
        self.child.is_none() || self.shown_agent().is_some_and(|agent| agent.is_active())
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer_pending() || !self.composer_recipient_available() {
            return;
        }
        let typed = self.input.read(cx).value().trim().to_owned();
        if (typed.is_empty() && self.attachments.is_empty()) || self.complete_command(window, cx) {
            return;
        }
        if self.enter_queues && self.main.is_running() && self.child.is_none() {
            self.submit_follow_up(window, cx);
            return;
        }
        self.clear_submitted_draft(window, cx);
        // From an idle session's inbox panel, a command's output shows in
        // the transcript; a prompt goes back to the inbox list.
        let from_inbox = self.inbox_session().is_some();
        if self.attachments.is_empty() && self.run_builtin(&typed, cx) {
            self.leave_inbox_panel(from_inbox, View::Transcript);
            return;
        }
        if self.child.is_none()
            && self.attachments.is_empty()
            && let Some(command) = typed.strip_prefix('!')
        {
            self.run_shell(command, cx);
            self.leave_inbox_panel(from_inbox, View::Transcript);
            return;
        }
        self.leave_inbox_panel(from_inbox, View::Inbox { open: None });
        let files = std::mem::take(&mut self.attachments);
        self.submit_message(
            attach::WaitingSend {
                agent: self.child.as_ref().map(|c| c.id.clone()),
                typed,
                files,
                follow_up: false,
            },
            cx,
        );
    }

    /// After a submission from an idle session's inbox panel, show `next`,
    /// unless the submission itself moved away from that panel.
    fn leave_inbox_panel(&mut self, from_inbox: bool, next: View) {
        if from_inbox && self.inbox_session().is_some() {
            self.view = next;
        }
    }

    /// Send the message `typed`, as `text` with the attachment paths and
    /// `images`: a follow-up, else a prompt (pi steers when a turn runs) or
    /// a steer of the child selected at submission. Err: why it could not be sent.
    fn send_prompt(
        &mut self,
        id: &str,
        text: String,
        images: Vec<Value>,
        message: &attach::WaitingSend,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let behavior = if message.follow_up {
            "followUp"
        } else {
            "steer"
        };
        let mut command = match message.agent.as_deref() {
            Some(id) => agents::steer_agent_command(id, text),
            None => paste::prompt_command(text, images, behavior),
        };
        command["id"] = json!(id);
        if !message.follow_up && self.selected.is_none() {
            self.queue_start_with_command(command)?;
            self.flush(cx);
            return Ok(());
        }
        self.queue_rpc(command, cx)?;
        if !message.follow_up && message.agent.is_none() && self.main.is_running() {
            // A steer waits for the running tool call; move that call to a
            // background job so the agent reads the steer now.
            self.send(json!({"type": "detach_running_tool"}), cx);
        }
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        Ok(())
    }

    /// Benchmark setup: follow the tail and, for streaming, start a run and
    /// open an assistant message, as a live turn does.
    pub fn bench_prepare(&mut self, mode: crate::bench::Mode, cx: &mut Context<Self>) {
        if mode == crate::bench::Mode::Stream {
            self.main.apply(&json!({"type": "agent_start"}));
            let splices = self.main.apply(&json!({
                "type": "message_start",
                "message": {"role": "assistant", "content": []},
            }));
            self.sync_rows(splices, cx);
        }
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        cx.notify();
    }

    /// Benchmark step: grow the open assistant message by `chunk`, as a `message_update` does.
    pub fn bench_stream(&mut self, chunk: &str, cx: &mut Context<Self>) {
        self.bench_text.push_str(chunk);
        let splices = self.main.apply(&json!({
            "type": "message_update",
            "message": {"role": "assistant", "content": [{"type": "text", "text": self.bench_text}]},
        }));
        self.sync_rows(splices, cx);
        cx.notify();
    }

    pub fn bench_row_count(&self) -> usize {
        self.main.rows().len()
    }

    fn inbox_shown(&self) -> bool {
        matches!(self.view, View::Inbox { .. })
    }

    fn inbox_list_only(&self) -> bool {
        matches!(self.view, View::Inbox { open: None })
    }

    fn inbox_entry(&self) -> Option<&InboxOpen> {
        match &self.view {
            View::Inbox { open } => open.as_ref(),
            _ => None,
        }
    }

    /// The inbox question whose form is open.
    fn inbox_open(&self) -> Option<(usize, &str)> {
        match self.inbox_entry()? {
            InboxOpen::Question(host, id) => Some((*host, id)),
            InboxOpen::Session(..) => None,
        }
    }

    /// The idle session opened from the inbox, once it is the open session.
    fn inbox_session(&self) -> Option<&hosts::Selected> {
        let InboxOpen::Session(host, id) = self.inbox_entry()? else {
            return None;
        };
        self.selected
            .as_ref()
            .filter(|s| s.host == *host && s.session_id == *id)
    }

    fn sessions_view(&self) -> Option<&sessions_view::SessionsView> {
        match &self.view {
            View::Sessions(view) => Some(view),
            _ => None,
        }
    }

    fn sessions_view_mut(&mut self) -> Option<&mut sessions_view::SessionsView> {
        match &mut self.view {
            View::Sessions(view) => Some(view),
            _ => None,
        }
    }

    /// The inbox, the sessions list or the New session page is shown in
    /// place of the transcript.
    fn body_view(&self) -> bool {
        matches!(
            self.view,
            View::Inbox { .. } | View::Sessions(_) | View::NewSession(_)
        )
    }

    /// Clear the Inbox selection when its question closes or leaves user
    /// review, or its session's worker is gone.
    fn clear_stale_inbox_selection(&mut self) {
        let View::Inbox { open } = &mut self.view else {
            return;
        };
        let current = match open {
            Some(InboxOpen::Question(host, id)) => self
                .hosts
                .question(*host, id)
                .is_some_and(|q| q.is_for_user()),
            Some(InboxOpen::Session(host, id)) => self.hosts.list[*host]
                .session(id)
                .is_some_and(|s| s.is_live()),
            None => true,
        };
        if !current {
            *open = None;
        }
    }

    /// The questions the form should show: an inbox question the user
    /// opened, else the open session's active request.
    fn wanted_questions(&self) -> Option<(Option<usize>, &crate::questions::QuestionsRequest)> {
        // The sessions list and the New session page keep the keyboard.
        if matches!(self.view, View::Sessions(_) | View::NewSession(_)) {
            return None;
        }
        match self.inbox_open() {
            Some((host, id)) => self
                .hosts
                .question(host, id)
                .map(|q| (Some(host), &q.request)),
            None => match self.main.active_questions() {
                Some(request) => Some((None, request)),
                // Asked before this client attached: answer it through the server.
                None => self.selected.as_ref().and_then(|s| {
                    self.hosts
                        .session_question(s.host, &s.session_id, self.closed_questions.get(&s.host))
                        .map(|q| (Some(s.host), &q.request))
                }),
            },
        }
    }

    /// Whether the open session's `ask_questions` call `tool_call_id` waits
    /// for an answer; a form the user closed for it is offered again.
    fn reopen_questions_of_call(&mut self, tool_call_id: &str) -> bool {
        if self.main.asks_in_call(tool_call_id) {
            return true;
        }
        let Some(selected) = &self.selected else {
            return false;
        };
        let listed =
            self.hosts
                .session_question_of_call(selected.host, &selected.session_id, tool_call_id);
        let Some(question) = listed else {
            return false;
        };
        if let Some(closed) = self.closed_questions.get_mut(&selected.host) {
            closed.remove(question.id());
        }
        true
    }

    /// Give the keyboard to the questions form's first answer field.
    fn focus_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.questions.as_ref().and_then(|p| p.inputs.first());
        if let Some(input) = first {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// Rebuild the questions panel when the wanted request changed.
    fn sync_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_stale_inbox_selection();
        let shown = self
            .questions
            .as_ref()
            .map(|p| (p.inbox, p.form.request.id.as_str()));
        let wanted = self.wanted_questions();
        if wanted.map(|(inbox, r)| (inbox, r.id.as_str())) == shown {
            return;
        }
        let wanted = wanted.map(|(inbox, request)| (inbox, request.clone()));
        // The same request by another route (after a reattach, the server's
        // list): keep what was typed, and answer it by the new route.
        if let (Some(panel), Some((inbox, request))) = (self.questions.as_mut(), &wanted)
            && let Some((host, listed_id)) = panel.listing_on_route_change(*inbox, request)
            && let Some(listed) = self.hosts.question(host, listed_id)
            && self
                .selected
                .as_ref()
                .is_some_and(|s| s.host == host && listed.pending_from_main_session(&s.session_id))
            && same_request(&panel.form.request, request)
        {
            panel.inbox = *inbox;
            panel.form.request = request.clone();
            return;
        }
        let closed = self.questions.is_some();
        let picker_closed =
            self.picker.is_none() && !self.new_session_shown() && !self.inbox_list_only();
        self.questions = wanted
            .map(|(inbox, request)| QuestionsPanel::new(inbox, request, picker_closed, window, cx));
        // Pages that replace the transcript keep the keyboard when the form closes.
        if closed && self.questions.is_none() && picker_closed && !self.body_view() {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// Answer questions from the keyboard: Up/Down highlight an option,
    /// Enter picks it, 1-9 pick that option of the current question (while
    /// its Other field is empty), Ctrl+Enter sends the answers, Esc closes.
    /// Typing goes to the Other field. True when handled.
    fn on_questions_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.inbox_list_only() {
            return false;
        }
        let Some(panel) = self.questions.as_ref() else {
            return false;
        };
        let m = &keystroke.modifiers;
        let key = keystroke.key.as_str();
        if key == "enter" && m.control && !m.alt && !m.shift {
            self.finish_questions(true, window, cx);
            return true;
        }
        if m.control || m.alt || m.platform {
            return false;
        }
        if key == "escape" {
            self.finish_questions(false, window, cx);
            return true;
        }
        // Typed into the composer or another panel, the keys are text.
        let form_has_keys =
            panel.focus.contains_focused(window, cx) || self.root_focus.is_focused(window);
        form_has_keys && self.on_option_key(key, m.shift, window, cx)
    }

    /// Up/Down highlight an option, Enter picks it, 1-9 pick that option of
    /// the current question. True when handled.
    fn on_option_key(
        &mut self,
        key: &str,
        shift: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(panel) = self.questions.as_mut() else {
            return false;
        };
        let pick = match key {
            "up" | "down" => {
                panel.cursor =
                    step_option(&option_counts(&panel.form), panel.cursor, key == "down");
                cx.notify();
                return true;
            }
            "enter" if !shift => panel.cursor,
            key => {
                let Some(digit) = key.parse::<usize>().ok().filter(|d| (1..=9).contains(d)) else {
                    return false;
                };
                // A free-text field or a started Other answer owns its digits,
                // even when the next unanswered question has numbered options.
                if panel.inputs.iter().enumerate().any(|(qi, input)| {
                    let input = input.read(cx);
                    input.focus_handle(cx).is_focused(window)
                        && (panel.form.request.questions[qi].options.is_empty()
                            || input.text().len() != 0)
                }) {
                    return false;
                }
                let counts = option_counts(&panel.form);
                let answered: Vec<bool> = (0..counts.len())
                    .map(|qi| panel.form.is_answered(qi))
                    .collect();
                let pick = numbered_option(&counts, &answered, panel.cursor, digit);
                // A digit typed into a started Other answer is text.
                if pick.is_some_and(|(qi, _)| !panel.inputs[qi].read(cx).value().is_empty()) {
                    return false;
                }
                pick
            }
        };
        let Some((qi, oi)) = pick else {
            return false;
        };
        self.pick_option(qi, oi, cx);
        true
    }

    /// Choose option `oi` of question `qi` and move the highlight there; a
    /// single-choice question then hands it to the next question.
    fn pick_option(&mut self, qi: usize, oi: usize, cx: &mut Context<Self>) {
        let Some(panel) = self.questions.as_mut() else {
            return;
        };
        let question = &panel.form.request.questions[qi];
        let label = question.options[oi].label.clone();
        let multi = question.multi_select;
        let counts = option_counts(&panel.form);
        panel.form.choose(qi, &label);
        panel.cursor = match multi {
            true => Some((qi, oi)),
            false => (qi + 1..counts.len())
                .find(|&next| counts[next] > 0)
                .map(|next| (next, 0))
                .or(Some((qi, oi))),
        };
        cx.notify();
    }

    fn choose(&mut self, question: usize, label: &str, cx: &mut Context<Self>) {
        if let Some(panel) = self.questions.as_mut() {
            panel.form.choose(question, label);
            cx.notify();
        }
    }

    /// Copy the "Other"/free-text inputs into the form.
    fn read_question_inputs(&mut self, cx: &App) {
        if let Some(panel) = self.questions.as_mut() {
            for (i, input) in panel.inputs.iter().enumerate() {
                panel.form.set_other(i, &input.read(cx).value());
            }
        }
    }

    /// Send the answers (once complete) or a cancellation for the active request.
    fn finish_questions(&mut self, answered: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.read_question_inputs(cx);
        let Some(panel) = self.questions.as_ref() else {
            return;
        };
        if answered && !panel.form.is_complete() {
            return;
        }
        let closed = match panel.inbox {
            Some(host) => self.close_inbox_questions(host, answered, cx),
            None => self.close_live_questions(answered, cx),
        };
        if !closed {
            return;
        }
        self.questions = None;
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// An inbox question: the answer goes to its machine; closing the form
    /// leaves it open there. False when the answer cannot be sent.
    fn close_inbox_questions(
        &mut self,
        host: usize,
        answered: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(panel) = self.questions.as_ref() else {
            return false;
        };
        let id = &panel.form.request.id;
        if answered && let Err(error) = self.hosts.answer(host, id, panel.form.answers()) {
            self.notice(error, true, cx);
            return false;
        }
        self.closed_questions
            .entry(host)
            .or_default()
            .insert(id.clone());
        if let View::Inbox { open } = &mut self.view {
            *open = None;
        }
        if answered {
            self.flush(cx);
        }
        true
    }

    /// Respond to the session's live request. False when the form shows a
    /// request the session has already withdrawn or replaced.
    fn close_live_questions(&mut self, answered: bool, cx: &mut Context<Self>) -> bool {
        let Some(panel) = self.questions.as_ref() else {
            return false;
        };
        let id = &panel.form.request.id;
        if self
            .main
            .active_questions()
            .is_none_or(|active| active.id != *id)
        {
            cx.notify();
            return false;
        }
        let response = if answered {
            panel.form.response()
        } else {
            panel.form.cancel_response()
        };
        self.main.close_questions(id);
        // The server lists the live dialog until it receives the response.
        if let Some(selected) = &self.selected {
            self.closed_questions
                .entry(selected.host)
                .or_default()
                .insert(format!("{}:{id}", selected.session_id));
        }
        self.send(response, cx);
        true
    }

    /// `max_height` caps the questions' part of the panel, which scrolls past
    /// it, so a long request keeps its buttons (and its end) on screen.
    fn render_questions(
        &mut self,
        max_height: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.read_question_inputs(cx);
        let panel = self.questions.as_ref()?;
        let theme = cx.theme();
        let form = &panel.form;
        let origin = panel.inbox.map_or(image_view::LinkOrigin::Session, |host| {
            image_view::LinkOrigin::Inbox {
                host,
                question_id: form.request.id.clone(),
            }
        });
        let view = cx.weak_entity();
        let count = form.request.questions.len();
        let questions = form.request.questions.iter().enumerate().map(|(qi, q)| {
            let options = q.options.iter().enumerate().map(|(oi, option)| {
                let label = option.label.clone();
                let highlighted = panel.cursor == Some((qi, oi));
                let button = Button::new(("question-option", qi * 16 + oi))
                    .label(match oi {
                        0..9 => format!("{}  {}", oi + 1, option.label),
                        _ => option.label.clone(),
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(qi, &label, cx)));
                // The outline variant draws `selected` like hover: a picked
                // option is a filled button with a check instead.
                let button = match form.is_selected(qi, &option.label) {
                    true => button.primary().icon(IconName::Check),
                    false => button.outline(),
                };
                // The keyboard's option (Up/Down) carries a focus ring.
                div()
                    .debug_selector(move || format!("question-choice-{qi}-{oi}"))
                    .rounded_lg()
                    .border_2()
                    .border_color(match highlighted {
                        true => theme.ring,
                        false => gpui_kit::transparent_black(),
                    })
                    .child(button)
            });
            let descriptions = q
                .options
                .iter()
                .filter_map(|o| o.description.as_ref().map(|d| format!("{}: {d}", o.label)));
            // Each question is its own block with an accent edge and its number,
            // so several questions in one request read apart.
            let title = match (&q.header, count) {
                (Some(header), 1) => header.clone(),
                (Some(header), _) => format!("Question {} of {count} · {header}", qi + 1),
                (None, 1) => String::new(),
                (None, _) => format!("Question {} of {count}", qi + 1),
            };
            // One question needs no box inside the panel's own.
            v_flex()
                .gap_1()
                .when(count > 1, |el| {
                    el.p_3()
                        .rounded_md()
                        .border_l_4()
                        .border_color(tokens::awaiting_input())
                        .bg(theme.foreground.opacity(0.04))
                })
                .when(!title.is_empty(), |el| {
                    el.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens::awaiting_input())
                            .child(title),
                    )
                })
                // Selectable, so the text can be copied.
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .debug_selector(move || format!("question-text-{qi}"))
                        .child(selectable_text(
                            format!("question-{}-{qi}", form.request.id),
                            &q.question,
                            &view,
                            &origin,
                        )),
                )
                .when(q.multi_select, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(tokens::muted_text(cx))
                            .child("Choose any"),
                    )
                })
                .child(h_flex().flex_wrap().gap_2().children(options))
                .children(descriptions.enumerate().map(|(di, d)| {
                    div()
                        .text_xs()
                        .text_color(tokens::muted_text(cx))
                        .child(selectable_text(
                            format!("question-{}-{qi}-{di}", form.request.id),
                            &d,
                            &view,
                            &origin,
                        ))
                }))
                .child(Textarea::new(&panel.inputs[qi]))
        });
        let complete = form.is_complete();
        let source = panel
            .inbox
            .map(|host| self.inbox_source(host, &form.request.id));
        let dismiss = if panel.inbox.is_some() {
            "Close"
        } else {
            "Cancel"
        };
        Some(
            header::panel(cx)
                .id(&panel.focus)
                .track_focus(&panel.focus)
                .gap_3()
                .when_some(source, |el, source| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(tokens::muted_text(cx))
                            .child(source),
                    )
                })
                .child(
                    div()
                        .id("questions-scroll")
                        .max_h(max_height)
                        .overflow_y_scroll()
                        .child(v_flex().gap_3().children(questions)),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(tokens::muted_text(cx))
                                .child("1-9 or ↑↓ Enter pick  ·  Ctrl+Enter answer  ·  Esc close"),
                        )
                        .child(Button::new("questions-cancel").label(dismiss).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.finish_questions(false, window, cx)
                            }),
                        ))
                        .child(
                            Button::new("questions-submit")
                                .label("Answer (Ctrl+Enter)")
                                .primary()
                                .disabled(!complete)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.finish_questions(true, window, cx)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Esc twice within 500 ms on an idle session with an empty composer
    /// opens the rollback picker, as in the TUI. True on the second Esc.
    fn on_idle_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let idle = self.selected.is_some()
            && !self.body_view()
            && self.questions.is_none()
            && self.input.read(cx).value().trim().is_empty();
        let now = std::time::Instant::now();
        let double = self
            .last_escape
            .is_some_and(|at| now.duration_since(at) < std::time::Duration::from_millis(500));
        self.last_escape = (idle && !double).then_some(now);
        if idle && double {
            self.request_rollback_picker(cx);
        }
        idle && double
    }

    fn restore_focus_after_navigation(
        &mut self,
        show_composer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !std::mem::take(&mut self.focus_after_navigation) || !show_composer {
            return;
        }
        if self.composer_pending() || self.worker_stopped {
            return;
        }
        if self.questions.is_some() || self.dialog.is_some() || self.picker.is_some() {
            return;
        }
        if !self.image_viewer.is_open() {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// The composer belongs to a session: none open, or an inbox question
    /// shown, has no prompt box. An idle session opened from the inbox takes
    /// prompts there.
    fn composer_visible(&self) -> bool {
        let inbox_question = self.questions.as_ref().is_some_and(|p| p.inbox.is_some());
        self.selected.is_some()
            && !inbox_question
            && (!self.body_view() || self.inbox_session().is_some())
            && !self.loading
    }

    /// Typing while the keyboard is elsewhere (the transcript, a click on
    /// the window) goes to the prompt box, which takes the focus. Panels
    /// with their own fields (questions, dialogs, pickers) keep it.
    fn type_into_composer(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &keystroke.modifiers;
        let Some(text) = keystroke.key_char.as_deref() else {
            return false;
        };
        if m.control || m.alt || m.platform || text.chars().any(char::is_control) {
            return false;
        }
        let composer_shown = self.composer_visible()
            && !self.worker_stopped
            && !self.composer_pending()
            && self.questions.is_none()
            && self.dialog.is_none()
            && self.picker.is_none();
        if !composer_shown || self.input.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        let text = text.to_owned();
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.insert(text, window, cx);
        });
        true
    }

    /// The window's keys, ahead of every panel's own (the capture phase
    /// runs from the root). Esc closes the sessions list or the inbox shown
    /// in place of the transcript, then the command output cards, then
    /// cancels the extension dialog or closes the picker;
    /// else it aborts the branch summary or the running turn, as in the
    /// TUI. True when handled.
    fn on_window_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let escape = keystroke.key == "escape";
        if self.image_viewer.is_open() {
            if escape {
                self.close_image(window, cx);
            }
            return true;
        }
        if self.on_sessions_key(keystroke, window, cx)
            || (escape && self.close_body_view(window, cx))
            || self.on_questions_key(keystroke, window, cx)
            || (escape && self.on_escape(window, cx))
        {
            return true;
        }
        self.select_slot(keystroke, cx)
            || self.select_running_slot(keystroke, cx)
            || self.on_model_key(keystroke, cx)
            || self.on_page_key(keystroke, window, cx)
            || self.type_into_composer(keystroke, window, cx)
    }

    /// Esc after the window-level views: cancel the dialog, close the picker,
    /// abort the branch summary or the turn, else the idle action.
    fn on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.dialog.is_some() {
            self.cancel_dialog(window, cx);
        } else if self.picker.is_some() {
            self.close_picker(window, cx);
        } else if self.summarizing {
            self.send(json!({"type": "abort_branch_summary"}), cx);
        } else if self.main.is_running() {
            self.abort(cx);
        } else {
            return self.on_idle_escape(cx);
        }
        true
    }

    /// Stop (Esc or the Stop button): the queued messages come back to the
    /// composer, then the turn stops.
    fn abort(&mut self, cx: &mut Context<Self>) {
        for command in self.queue.stop_commands() {
            self.send(command, cx);
        }
    }
}

/// The open `ask_questions` request with one text input per question.
struct QuestionsPanel {
    form: QuestionsForm,
    /// Tracked by the whole panel: its option keys apply while it holds the keyboard.
    focus: FocusHandle,
    /// The machine of an inbox question; None for the open session's request.
    inbox: Option<usize>,
    inputs: Vec<Entity<TextareaState>>,
    /// The option Up/Down highlights and Enter picks: (question, option).
    cursor: Option<(usize, usize)>,
    _subscriptions: Vec<Subscription>,
}

impl QuestionsPanel {
    fn new(
        inbox: Option<usize>,
        request: crate::questions::QuestionsRequest,
        focus_first: bool,
        window: &mut Window,
        cx: &mut Context<ChatView>,
    ) -> Self {
        let inputs: Vec<_> = request
            .questions
            .iter()
            .map(|q| {
                let placeholder = if q.options.is_empty() {
                    "Answer"
                } else {
                    "Other"
                };
                // Shift+Enter adds a line; Enter stays the form's key.
                cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(1, 8)
                        .submit_on_enter(true)
                        .placeholder(placeholder)
                })
            })
            .collect();
        let subscriptions = inputs
            .iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter {
                        secondary: true, ..
                    } = event
                    {
                        this.finish_questions(true, window, cx);
                    }
                    cx.notify();
                })
            })
            .collect();
        if let Some(first) = inputs.first().filter(|_| focus_first) {
            first.update(cx, |input, cx| input.focus(window, cx));
        }
        QuestionsPanel {
            form: QuestionsForm::new(request),
            focus: cx.focus_handle(),
            inbox,
            inputs,
            cursor: None,
            _subscriptions: subscriptions,
        }
    }

    /// Only a switch between a live dialog and a listed question can transfer a draft.
    fn listing_on_route_change<'a>(
        &'a self,
        inbox: Option<usize>,
        request: &'a crate::questions::QuestionsRequest,
    ) -> Option<(usize, &'a str)> {
        match (self.inbox, inbox) {
            (None, Some(host)) => Some((host, &request.id)),
            (Some(host), None) => Some((host, &self.form.request.id)),
            _ => None,
        }
    }
}

/// Whether `a` and `b` are one `ask_questions` request: the same call, or
/// the session's dialog `a` as the server lists it (`<session>:<id>`).
fn same_request(
    a: &crate::questions::QuestionsRequest,
    b: &crate::questions::QuestionsRequest,
) -> bool {
    let listed_as = |dialog: &str, listed: &str| {
        listed
            .strip_suffix(dialog)
            .is_some_and(|session| session.ends_with(':'))
    };
    let same_call = match (&a.tool_call_id, &b.tool_call_id) {
        (Some(a), Some(b)) => a == b,
        _ => listed_as(&a.id, &b.id) || listed_as(&b.id, &a.id),
    };
    same_call && a.questions == b.questions
}

/// Text the mouse can select and copy (as markdown, as the TUI shows it).
fn selectable_text(
    id: String,
    text: &str,
    view: &WeakEntity<ChatView>,
    origin: &image_view::LinkOrigin,
) -> TextView {
    let text = image_view::linkify_markdown(text);
    let markdown = TextView::markdown(SharedString::from(id), text.into_owned()).selectable(true);
    image_view::with_image_links(markdown, view, origin.clone())
}

/// Each question's option count.
fn option_counts(form: &QuestionsForm) -> Vec<usize> {
    let questions = &form.request.questions;
    questions.iter().map(|q| q.options.len()).collect()
}

/// Move one option down or up, wrapping past questions with no options.
fn step_option(
    counts: &[usize],
    cursor: Option<(usize, usize)>,
    down: bool,
) -> Option<(usize, usize)> {
    let cursor = cursor.filter(|&(q, o)| counts.get(q).is_some_and(|&n| o < n));
    if let Some((q, o)) = cursor {
        if down && o + 1 < counts[q] {
            return Some((q, o + 1));
        }
        if !down && o > 0 {
            return Some((q, o - 1));
        }
    }
    let start = cursor.map_or(0, |(q, _)| if down { q + 1 } else { q });
    let mut wrapped = (start..counts.len()).chain(0..start);
    if down {
        wrapped.find(|&q| counts[q] > 0).map(|q| (q, 0))
    } else {
        wrapped
            .rfind(|&q| counts[q] > 0)
            .map(|q| (q, counts[q] - 1))
    }
}

/// The option digit `digit` (1-based) picks: in the highlighted question,
/// else the first unanswered one, else the first.
fn numbered_option(
    counts: &[usize],
    answered: &[bool],
    cursor: Option<(usize, usize)>,
    digit: usize,
) -> Option<(usize, usize)> {
    let qi = cursor
        .map(|(qi, _)| qi)
        .or_else(|| answered.iter().position(|done| !done))
        .unwrap_or(0);
    let oi = digit.checked_sub(1)?;
    (oi < *counts.get(qi)?).then_some((qi, oi))
}

/// A size designed in px at the 16 px base text, as rems, so it scales with
/// the text size (the rem size follows it, see `render`).
fn rpx(px: f32) -> Rems {
    rems(px / 16.)
}

impl ChatView {
    /// What the transcript's rows need to render, for `rows`.
    fn row_context(&self, rows: &[Row], cx: &mut Context<Self>) -> rows::RowContext {
        rows::RowContext {
            row_times: self.shown().row_times().to_vec(),
            view: cx.entity().downgrade(),
            expanded: self.expanded.clone(),
            rollback_session: self
                .selected
                .clone()
                .filter(|_| self.child.is_none() && !self.worker_stopped),
            child_tools: self.child_tool_targets(),
            parent_tool: self.parent_tool_target(),
            slots: crate::worklog::slots(rows),
            cwd: self.session_cwd().into(),
            now_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
            split_diff: self.diff.split,
        }
    }

    /// Build the scroller only when the transcript is visible.
    fn render_timeline(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.shown().rows().to_vec();
        // Collapsed mailbox rows show plain previews. Parse the body on first expansion.
        for key in &self.expanded {
            if let Some(ix) = key
                .strip_prefix("incoming:")
                .and_then(|ix| ix.parse::<usize>().ok())
                && let Some(Row::Incoming(text)) = rows.get(ix)
                && let Some(slot @ None) = self.markdown.get_mut(ix)
            {
                *slot = Some(image_view::sync_message_markdown(text, None, cx));
            }
        }
        let markdown = self.markdown.clone();
        let heights = self.row_heights.clone();
        let row_cx = self.row_context(&rows, cx);
        MessageScroller::new(
            "transcript",
            self.scroller.clone(),
            move |ix, _, cx| match (rows.get(ix), markdown.get(ix)) {
                (Some(row), Some(md)) => {
                    let heights = heights.clone();
                    div()
                        .relative()
                        .child(rows::render_row(ix, row, md.as_ref(), &row_cx, cx))
                        .child(
                            canvas(
                                move |bounds, _, _| heights.record(ix, bounds.size.height),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                        .into_any_element()
                }
                _ => div().into_any_element(),
            },
        )
        .with_bottom_fade(cx.theme().background)
        .with_row_style(StyleRefinement::default().px_5().pb_0())
        .flex_1()
        .min_h_0()
    }
}

impl ChatView {
    /// Bring the frame's state up to date before anything reads it.
    fn sync_before_render(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // gpui-kit does not tie the rem size to the theme's text size: without
        // this, every rem-based size stays at 16 px whatever the zoom.
        window.set_rem_size(cx.theme().font_size);
        self.sync_questions(window, cx);
        if !self.body_view() {
            // Opening or dismissing a hidden transcript dialog must not move keyboard focus.
            self.sync_dialog(window, cx);
        }
        self.sync_picker(window, cx);
        self.sync_new_session_machines(window, cx);
        self.swap_draft(window, cx);
        self.apply_composer_restore(window, cx);
        self.refresh_file_matches(cx);
    }

    /// With no prompt box, the root keeps the keyboard shortcuts. An open
    /// picker or page input owns the keyboard: it is not in the focus tree
    /// until this frame is drawn, so it would look unfocused here.
    fn keep_root_focus(
        &mut self,
        show_composer: bool,
        questions_visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input_owns_keyboard = show_composer
            || questions_visible
            || self.sessions_view().is_some()
            || self.new_session_shown()
            || self.picker.is_some()
            || self.image_viewer.is_open();
        let root_lost_focus =
            self.inbox_list_only() || !self.root_focus.contains_focused(window, cx);
        if !input_owns_keyboard && root_lost_focus {
            self.root_focus.focus(window, cx);
        }
    }

    /// The main body: a page shown in place of the transcript, or the transcript.
    fn render_body(
        &mut self,
        sessions_body: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(sessions) = sessions_body {
            return sessions;
        }
        if let Some(page) = self.render_new_session_page(cx) {
            return page;
        }
        if let Some(inbox) = self.render_inbox_view(cx) {
            return inbox;
        }
        if self.loading && self.child.is_none() {
            return self.render_loading(cx).into_any_element();
        }
        if self.shown().rows().is_empty() && self.child.is_none() {
            return self.render_empty_state(cx).into_any_element();
        }
        div()
            .flex_1()
            .min_h_0()
            .pt_2()
            .flex()
            .flex_col()
            .child(self.render_timeline(cx))
            .into_any_element()
    }

    /// What shows under the body. The inbox and the sessions list take the
    /// full height: under them only the form of the inbox question being answered.
    fn render_bottom(
        &mut self,
        questions: Option<AnyElement>,
        show_composer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        use crate::workflows::WidgetPlacement;
        let bottom = v_flex().gap_2();
        if self.body_view() {
            return bottom
                .children(questions)
                .children(self.render_inbox_session(show_composer, window, cx));
        }
        let bottom = bottom
            .when(self.child.is_none(), |el| {
                el.children(self.render_working(cx).map(rows::column))
            })
            .children(self.render_settings(cx))
            .children(questions)
            .children(self.render_dialog(cx))
            .children(self.render_picker(cx))
            .children(self.render_widgets(WidgetPlacement::AboveEditor, cx))
            .children(self.render_above_composer(cx))
            .children(self.render_worker_stopped(cx));
        match show_composer && !self.worker_stopped {
            true => bottom.child(self.render_composer(window, cx)),
            false => bottom,
        }
        .children(self.render_widgets(WidgetPlacement::BelowEditor, cx))
    }

    /// The window-wide keyboard actions.
    fn bind_chat_actions(root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(Self::cycle_thinking))
            .on_action(cx.listener(|this, _: &picker::QueueFollowUp, window, cx| {
                this.submit_follow_up(window, cx)
            }))
            .on_action(cx.listener(|this, _: &picker::Dequeue, _, cx| this.dequeue(cx)))
            .on_action(|_: &picker::ZoomIn, _, cx| crate::theme::zoom(1, cx))
            .on_action(|_: &picker::ZoomOut, _, cx| crate::theme::zoom(-1, cx))
            .on_action(cx.listener(|this, _: &picker::BackgroundTool, _, cx| {
                this.background_running_tool(cx)
            }))
            .on_action(cx.listener(|this, _: &picker::ToggleSidebar, window, cx| {
                this.toggle_sidebar(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &picker::ToggleDiff, _, cx| this.toggle_diff_panel(cx)),
            )
            .on_action(cx.listener(|this, _: &picker::NewSession, window, cx| {
                this.open_new_session_page(None, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &picker::NextQuestion, _, cx| this.open_next_question(cx)),
            )
            .on_action(
                cx.listener(|this, _: &picker::ToggleSettings, _, cx| this.toggle_settings(cx)),
            )
            .on_action(cx.listener(|this, _: &picker::AllSessions, window, cx| {
                this.toggle_sessions_view(window, cx)
            }))
            .on_action(cx.listener(|this, _: &picker::NextRunning, _, cx| {
                this.switch_running(sidebar::RunningTarget::Step(1), cx)
            }))
            .on_action(cx.listener(|this, _: &picker::PreviousRunning, _, cx| {
                this.switch_running(sidebar::RunningTarget::Step(-1), cx)
            }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.on_window_key(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            }))
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_before_render(window, cx);
        // Keep the transcript's answer draft, but don't show it on the Inbox list.
        let questions = if self.inbox_list_only() {
            None
        } else {
            self.render_questions(window.viewport_size().height * 0.6, cx)
        };
        let questions_visible = questions.is_some();
        let inbox_session = self.inbox_session().is_some();
        let show_composer = self.composer_visible();
        self.restore_focus_after_navigation(show_composer, window, cx);
        self.keep_root_focus(show_composer, questions_visible, window, cx);
        let (sessions_search, sessions_body) = self.render_sessions_view(cx).unzip();
        let transcript = self.render_body(sessions_body, cx);
        let sidebar = self
            .sidebar
            .is_shown(window.viewport_size().width)
            .then(|| self.render_sidebar(window, cx));
        let diff_panel = self.diff.open.then(|| self.render_diff_panel(cx));
        let body_view = self.body_view();
        let bottom = self.render_bottom(questions, show_composer, window, cx);
        let root = v_flex()
            .relative()
            .size_full()
            .key_context(picker::CHAT_CONTEXT)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.attach_files(paths.paths(), cx)
            }))
            .track_focus(&self.root_focus);
        Self::bind_chat_actions(root, cx)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children(sidebar)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .when(sessions_search.is_some(), |column| {
                                Self::bind_sessions_actions(column, cx)
                            })
                            .child(self.render_header(sessions_search, cx))
                            .when(!body_view, |el| el.children(self.render_agent_details(cx)))
                            .child(transcript)
                            // The inbox and the sessions list take the whole body;
                            // only an inbox question's form shows under them.
                            .when(!body_view || questions_visible || inbox_session, |el| {
                                el.child(
                                    div().px_5().pt_2().pb_2().child(rows::column_of(
                                        composer_card::COMPOSER_WIDTH,
                                        bottom,
                                    )),
                                )
                            })
                            // Goal and mission under the prompt box, then the
                            // footer: both belong to the main body, not the sidebar.
                            .when(!body_view, |el| {
                                el.children(self.render_goal_and_mission(cx).map(|goal| {
                                    div()
                                        .px_5()
                                        .pb_2()
                                        .child(rows::column_of(composer_card::COMPOSER_WIDTH, goal))
                                }))
                                .children(self.render_footer(cx))
                            }),
                    )
                    .children(diff_panel),
            )
            .children(self.render_image_viewer(window, cx))
    }
}

#[cfg(test)]
mod tests;
