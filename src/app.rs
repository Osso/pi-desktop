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
mod keys;
mod message_rollback;
mod move_session;
pub mod new_session;
mod parent_background;
mod paste;
mod pdf;
pub mod picker;
mod questions_panel;
mod render;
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

use questions_panel::QuestionsPanel;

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

/// A size designed in px at the 16 px base text, as rems, so it scales with
/// the text size (the rem size follows it, see `render`).
fn rpx(px: f32) -> Rems {
    rems(px / 16.)
}

#[cfg(test)]
mod tests;
