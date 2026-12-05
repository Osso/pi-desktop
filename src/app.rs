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
    /// The questions inbox, with the question whose form is open (machine
    /// index and question id).
    Inbox {
        open: Option<(usize, String)>,
    },
    /// Ctrl+L's list of every session.
    Sessions(sessions_view::SessionsView),
    /// The New session page (Ctrl+N, a machine's New session button).
    NewSession(Box<new_session::NewSessionPage>),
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
            return;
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
        if self.attachments.is_empty() && self.run_builtin(&typed, cx) {
            return;
        }
        if self.child.is_none()
            && self.attachments.is_empty()
            && let Some(command) = typed.strip_prefix('!')
        {
            self.run_shell(command, cx);
            return;
        }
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

    fn inbox_open(&self) -> Option<&(usize, String)> {
        match &self.view {
            View::Inbox { open } => open.as_ref(),
            _ => None,
        }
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

    /// Clear the Inbox selection when its question closes or leaves user review.
    fn clear_stale_inbox_selection(&mut self) {
        if let View::Inbox { open } = &mut self.view
            && let Some((host, id)) = open
            && !self
                .hosts
                .question(*host, id)
                .is_some_and(|q| q.is_for_user())
        {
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
                .question(*host, id)
                .map(|q| (Some(*host), &q.request)),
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
        let composer_shown = self.selected.is_some()
            && !self.worker_stopped
            && !self.composer_pending()
            && !self.body_view()
            && !self.loading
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
        let row_cx = rows::RowContext {
            row_times: self.shown().row_times().to_vec(),
            view: cx.entity().downgrade(),
            expanded: self.expanded.clone(),
            rollback_session: self
                .selected
                .clone()
                .filter(|_| self.child.is_none() && !self.worker_stopped),
            child_tools: self.child_tool_targets(),
            slots: crate::worklog::slots(&rows),
            cwd: self.session_cwd().into(),
            now_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
            split_diff: self.diff.split,
        };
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
            return bottom.children(questions);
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
        // The composer belongs to a session: none open, or an inbox question
        // shown, has no prompt box.
        let inbox_shown = self.questions.as_ref().is_some_and(|p| p.inbox.is_some());
        let show_composer =
            self.selected.is_some() && !inbox_shown && !self.body_view() && !self.loading;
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
                            .when(!body_view || questions_visible, |el| {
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
mod tests {
    use super::{ChatView, step_option};
    use crate::server::Hosts;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, WindowOptions};
    use serde_json::{Value, json};

    fn ok(id: &Value, command: &str, data: Value) -> Value {
        json!({"type": "response", "id": id, "command": command, "success": true, "data": data})
    }

    fn startup_requests(cx: &mut TestAppContext, status: &str, sessions_first: bool) -> Vec<Value> {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.selected = None;
            chat.links.clear();
            chat.open_on_start = Some(("build".into(), "s2".into()));
            chat.hosts = Hosts::new("hub", "local");
            chat.hosts.connected(0);
            let hello = chat.hosts.take_outbox(0).remove(0);
            chat.hosts.receive(0, ok(&hello["id"], "hello", json!({"version":1,"hostId":"hub"})));
            let lists = chat.hosts.take_outbox(0);
            let machine = json!({"hostId":"build","status":"online"});
            let session = json!({"hostId":"build", "sessionId":"s2", "cwd":"/build", "status":status, "owner":"server", "attachment":"rpc", "runtimeInstanceId":(status == "running").then_some("r2")});
            let mut replies = [
                ok(&lists[0]["id"], "list_machines", json!({"machines":[machine]})),
                ok(&lists[1]["id"], "list_sessions", json!({"sessions":[session]})),
            ];
            if sessions_first { replies.reverse(); }
            let update = json!({"type":"machine_updated", "machine":{"hostId":"hub","status":"online"}});
            for message in [update].into_iter().chain(replies) {
                for event in chat.hosts.receive(0, message) { chat.on_hub_event(0, event, cx); }
            }
            chat.hosts.take_outbox(0)
        })
    }

    #[gpui_kit::test]
    fn startup_session_waits_for_the_hubs_machine_list(cx: &mut TestAppContext) {
        let frames = startup_requests(cx, "running", false);
        let attach = frames
            .iter()
            .find(|f| f["type"] == "attach_session")
            .expect("attach requested at startup");
        assert_eq!(
            (&attach["hostId"], &attach["sessionId"]),
            (&json!("build"), &json!("s2"))
        );
    }

    #[gpui_kit::test]
    fn startup_resumes_an_ended_session_listed_before_its_machine(cx: &mut TestAppContext) {
        let frames = startup_requests(cx, "ended", true);
        let resumes: Vec<_> = frames
            .iter()
            .filter(|f| f["type"] == "start_session")
            .map(|f| (&f["hostId"], &f["resumeSessionId"], &f["cwd"]))
            .collect();
        assert_eq!(resumes, [(&json!("build"), &json!("s2"), &json!("/build"))]);
    }

    /// The hub agent-server online, its running session s1 attached.
    fn attached_hub() -> Hosts {
        let mut hosts = Hosts::new("agent-server", "elsewhere");
        hosts.connected(0);
        let hello = hosts.take_outbox(0).remove(0);
        let hello_data = json!({"version": 1, "hostId": "agent-server"});
        hosts.receive(0, ok(&hello["id"], "hello", hello_data));
        let lists = hosts.take_outbox(0);
        let machines = json!({"machines": [{"hostId": "agent-server", "status": "online"}]});
        hosts.receive(0, ok(&lists[0]["id"], "list_machines", machines));
        let session = json!({"sessionId": "s1", "name": null, "cwd": "/p", "status": "running",
            "owner": "server", "attachment": "rpc", "runtimeInstanceId": "r1",
            "lastActiveAt": "2026-11-28T10:00:00.000Z"});
        let sessions = json!({"sessions": [session.clone()], "revision": 1});
        hosts.receive(0, ok(&lists[1]["id"], "list_sessions", sessions));
        hosts.attach(0, "s1").unwrap();
        let attach = hosts.take_outbox(0).remove(0);
        let attached = json!({"session": session, "runtimeInstanceId": "r1", "firstSequence": 0,
            "mode": "control"});
        hosts.receive(0, ok(&attach["id"], "attach_session", attached));
        hosts.take_outbox(0);
        hosts
    }

    /// The chat window with session s1 of [`attached_hub`] open and loaded.
    pub(super) fn open_chat(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ChatView>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| {
                    let mut chat = ChatView::without_hub(None, window, cx);
                    chat.hosts = attached_hub();
                    chat.selected = Some(super::hosts::Selected {
                        host: 0,
                        session_id: "s1".into(),
                    });
                    chat
                })
            })
            .expect("open test window")
        })
    }

    pub(super) fn draw(cx: &mut TestAppContext, window: AnyWindowHandle) {
        cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    }

    /// Press at `at` on the drawn frame, apply `change`, then release in the
    /// same update: no repaint between them, as when the release arrives
    /// before the next frame. (Test mode redraws a dirty window after every
    /// update, so a change in a separate update never leaves a stale frame.)
    pub(super) fn click_before_repaint(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        chat: &Entity<ChatView>,
        at: gpui_kit::Point<gpui_kit::Pixels>,
        change: impl FnOnce(&mut ChatView, &mut gpui_kit::Context<ChatView>),
    ) {
        let button = gpui_kit::MouseButton::Left;
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        visual.simulate_mouse_down(at, button, Default::default());
        visual
            .update_window(window, |_, window, cx| {
                chat.update(cx, change);
                let up = gpui_kit::MouseUpEvent {
                    position: at,
                    button,
                    modifiers: Default::default(),
                    click_count: 1,
                };
                window.dispatch_event(gpui_kit::PlatformInput::MouseUp(up), cx);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn local_server_setup_failure_leaves_remote_chat_usable(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.check_local_server(|| anyhow::bail!("Pi is not installed"), cx);
        });
        cx.run_until_parked();
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        assert!(visual.debug_bounds("local-server-error").is_some());
        visual.simulate_keystrokes("a enter");
        chat.update(&mut visual, |chat, _| {
            let frames = chat.hosts.take_outbox(0);
            assert!(
                frames
                    .iter()
                    .any(|frame| frame["command"]["type"] == "prompt"
                        && frame["command"]["message"] == "a")
            );
        });
    }

    #[gpui_kit::test]
    fn an_ended_session_resumes_once_and_does_not_reopen_after_switching(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let ended = json!({"sessionId":"ended", "cwd":"/p", "status":"ended"});
            chat.hosts.list[0].sessions.push(crate::server::SessionSummary::from_value(&ended).unwrap());
            chat.open_session(0, "ended", cx);
            chat.open_session(0, "ended", cx);
            let frames = chat.hosts.take_outbox(0);
            let resumes: Vec<_> = frames.iter().filter(|f| f["type"] == "start_session").collect();
            assert_eq!(resumes.len(), 1);
            assert_eq!(resumes[0]["resumeSessionId"], "ended");
            chat.open_session(0, "s1", cx);
            chat.hosts.take_outbox(0);
            let running = json!({"sessionId":"ended", "cwd":"/p", "status":"running", "owner":"server", "runtimeInstanceId":"r2", "attachment":"rpc"});
            let reply = ok(&resumes[0]["id"], "start_session", json!({"session":running}));
            for event in chat.hosts.receive(0, reply) {chat.on_hub_event(0, event, cx);}
            assert!(chat.hosts.list[0].session("ended").unwrap().is_live());
            assert_eq!(chat.selected.as_ref().unwrap().session_id, "s1");
            assert!(chat.hosts.take_outbox(0).is_empty());
        });
    }

    #[gpui_kit::test]
    fn selecting_a_session_twice_shares_the_attach_but_can_retry_a_failure(
        cx: &mut TestAppContext,
    ) {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.leave_session(cx);
            chat.hosts.take_outbox(0);
            chat.open_session(0, "s1", cx);
            chat.open_session(0, "s1", cx);
            let frames = chat.hosts.take_outbox(0);
            let [first] = frames.as_slice() else { panic!("expected one attach, got {frames:?}") };
            assert_eq!(first["type"], "attach_session");
            let failure = json!({"type":"response", "id":first["id"], "command":"attach_session",
                "success":false, "error":{"code":"snapshot_failed", "message":"worker unavailable"}});
            for event in chat.hosts.receive(0, failure) {
                chat.on_hub_event(0, event, cx);
            }
            assert!(!chat.loading);
            chat.open_session(0, "s1", cx);
            let retry = chat.hosts.take_outbox(0);
            assert!(matches!(retry.as_slice(), [frame] if frame["type"] == "attach_session" && frame["sessionId"] == "s1" && frame["id"] != first["id"]));
        });
    }

    #[gpui_kit::test]
    fn opening_a_session_paints_snapshot_history_before_status_entries(cx: &mut TestAppContext) {
        use crate::transcript::Row;

        let (window, chat) = open_chat(cx);
        let attach = chat.update(cx, |chat, cx| {
            // With no hub links, the transport leaves commands in the outbox.
            chat.links.clear();
            chat.leave_session(cx);
            chat.open_session(0, "s1", cx);
            assert!(chat.loading);
            chat.hosts
                .take_outbox(0)
                .into_iter()
                .find(|frame| frame["type"] == "attach_session")
                .unwrap()
        });
        let receive = |frame, cx: &mut TestAppContext| {
            chat.update(cx, |chat, cx| {
                for event in chat.hosts.receive(0, frame) {
                    chat.on_hub_event(0, event, cx);
                }
                cx.notify();
            });
        };
        let live = |sequence, event| {
            json!({"type": "session_event", "sessionId": "s1",
            "runtimeInstanceId": "r1", "sequence": sequence, "event": event})
        };
        let user =
            |text, timestamp| json!({"role": "user", "content": text, "timestamp": timestamp});
        let snapshot_row = |which: &str| {
            let at = if which == "first" {
                1_795_755_600_000_i64
            } else {
                1_795_755_660_000_i64
            };
            let text = format!("snapshot {which}");
            let key = crate::tree::PromptKey::from_message(&json!({"timestamp":at,"content":text}));
            Row::User(text.into(), key)
        };
        let assistant = |text| {
            json!({"role": "assistant", "timestamp": 1_795_755_720_000_i64,
            "content": [{"type": "text", "text": text}]})
        };
        receive(
            live(
                9,
                json!({"type": "message_end", "message": user("already covered", 0)}),
            ),
            cx,
        );
        receive(
            live(
                10,
                json!({"type": "message_start", "message": assistant("live partial")}),
            ),
            cx,
        );
        receive(
            ok(
                &attach["id"],
                "attach_session",
                json!({"mode": "control",
                "runtimeInstanceId": "r1", "firstSequence": 10, "snapshot": {"get_messages": {
                    "messages": [user("snapshot first", 1_795_755_600_000_i64),
                                 user("snapshot second", 1_795_755_660_000_i64)]
                }}}),
            ),
            cx,
        );
        draw(cx, window);
        let entries = chat.update(cx, |chat, _| {
            assert!(!chat.loading);
            assert_eq!(
                chat.shown().rows(),
                [
                    snapshot_row("first"),
                    snapshot_row("second"),
                    Row::Text("live partial".into())
                ]
            );
            let sent = chat.hosts.take_outbox(0);
            let commands: Vec<_> = sent
                .iter()
                .map(|frame| frame["command"]["type"].as_str().unwrap())
                .collect();
            assert_eq!(
                commands,
                [
                    "get_entries",
                    "get_agents",
                    "get_state",
                    "get_session_stats",
                    "get_commands"
                ]
            );
            sent.into_iter()
                .find(|frame| frame["command"]["type"] == "get_entries")
                .unwrap()
        });

        let status = |id, at, message| {
            json!({"type": "custom", "customType": "supervisor-status",
            "id": id, "timestamp": at, "data": {"displayId": "wait", "message": message}})
        };
        receive(
            live(
                11,
                json!({"type": "entry_appended", "entry":
            status("e2", "2026-11-27T05:02:00.000Z", "Live status") }),
            ),
            cx,
        );
        let response = ok(
            &entries["command"]["id"],
            "get_entries",
            json!({"entries": [
            status("e1", "2026-11-27T05:00:30.000Z", "Old status")]}),
        );
        receive(
            ok(&entries["id"], "session_rpc", json!({"response": response})),
            cx,
        );
        receive(
            live(
                12,
                json!({"type": "message_end", "message": assistant("live final")}),
            ),
            cx,
        );
        draw(cx, window);
        chat.update(cx, |chat, _| {
            assert_eq!(
                chat.shown().rows(),
                [
                    snapshot_row("first"),
                    Row::Supervisor {
                        key: "wait".into(),
                        message: "Live status".into(),
                        review_at: None,
                    },
                    snapshot_row("second"),
                    Row::Text("live final".into())
                ]
            );
            assert!(
                !chat
                    .hosts
                    .take_outbox(0)
                    .iter()
                    .any(|frame| frame["command"]["type"] == "get_messages")
            );
        });
    }

    #[gpui_kit::test]
    fn attach_loads_agents_before_buffered_updates_and_refreshes_state(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        let attach = chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.leave_session(cx);
            chat.open_session(0, "s1", cx);
            chat.hosts
                .take_outbox(0)
                .into_iter()
                .find(|frame| frame["type"] == "attach_session")
                .unwrap()
        });
        let receive = |frame, cx: &mut TestAppContext| {
            chat.update(cx, |chat, cx| {
                for event in chat.hosts.receive(0, frame) {
                    chat.on_hub_event(0, event, cx);
                }
            });
        };
        let agent = |id, revision, lifecycle| {
            json!({"id": id, "displayName": id,
            "agentType": "explore", "lifecycle": lifecycle, "revision": revision})
        };
        let live = |sequence, event| {
            json!({"type": "session_event", "sessionId": "s1",
            "runtimeInstanceId": "r1", "sequence": sequence, "event": event})
        };
        receive(
            live(
                5,
                json!({"type": "agent_updated", "agent": agent("covered", 1, "running")}),
            ),
            cx,
        );
        receive(
            live(
                6,
                json!({"type": "agent_updated", "agent": agent("helper", 2, "completed")}),
            ),
            cx,
        );
        receive(live(7, json!({"type": "agent_start"})), cx);
        receive(
            ok(
                &attach["id"],
                "attach_session",
                json!({"mode": "control",
                "runtimeInstanceId": "r1", "firstSequence": 6, "snapshot": {
                    "get_messages": {"messages": []},
                    "get_agents": {"agents": [agent("helper", 1, "running")]},
                    "get_state": {"isStreaming": false, "model": {"id": "old-model"}}
                }}),
            ),
            cx,
        );
        let state = chat.update(cx, |chat, _| {
            assert!(chat.agents.is_loaded());
            assert!(chat.agents.get("helper").unwrap().is_active());
            assert!(chat.main.is_running());
            assert!(
                chat.footer.model_label().is_none(),
                "the pre-watermark state is not current"
            );
            let frames = chat.hosts.take_outbox(0);
            let commands: Vec<_> = frames
                .iter()
                .map(|frame| frame["command"]["type"].as_str().unwrap())
                .collect();
            assert_eq!(
                commands,
                [
                    "get_entries",
                    "get_state",
                    "get_session_stats",
                    "get_commands"
                ]
            );
            frames
                .into_iter()
                .find(|frame| frame["command"]["type"] == "get_state")
                .unwrap()
        });
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(3));
        cx.run_until_parked();
        let response = ok(
            &state["command"]["id"],
            "get_state",
            json!({"isStreaming": true,
            "model": {"id": "current-model"}, "thinkingLevel": "high"}),
        );
        receive(
            ok(&state["id"], "session_rpc", json!({"response": response})),
            cx,
        );
        chat.update(cx, |chat, cx| {
            assert!(!chat.agents.get("helper").unwrap().is_active());
            assert!(chat.agents.get("covered").is_none());
            assert!(chat.main.is_running());
            assert_eq!(chat.footer.model_label().as_deref(), Some("current-model"));
            assert_eq!(chat.footer.thinking(), Some("high"));
            chat.refresh_session_metadata(cx);
            let frames = chat.hosts.take_outbox(0);
            let commands: Vec<_> = frames
                .iter()
                .map(|frame| frame["command"]["type"].as_str().unwrap())
                .collect();
            assert_eq!(commands, ["get_agents", "get_state", "get_session_stats"]);
        });
    }

    #[gpui_kit::test]
    fn attach_requests_agents_only_when_the_snapshot_list_is_unavailable(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            for (agents, loaded) in [
                (json!({"agents": []}), true),
                (json!({"agents": null}), false),
            ] {
                chat.leave_session(cx);
                chat.open_session(0, "s1", cx);
                let attach = chat
                    .hosts
                    .take_outbox(0)
                    .into_iter()
                    .find(|frame| frame["type"] == "attach_session")
                    .unwrap();
                let reply = ok(
                    &attach["id"],
                    "attach_session",
                    json!({"mode": "control",
                    "runtimeInstanceId": "r1", "firstSequence": 0, "snapshot": {
                        "get_messages": {"messages": []}, "get_agents": agents
                    }}),
                );
                for event in chat.hosts.receive(0, reply) {
                    chat.on_hub_event(0, event, cx);
                }
                assert_eq!(chat.agents.is_loaded(), loaded);
                assert!(chat.agents.list().is_empty());
                let frames = chat.hosts.take_outbox(0);
                let requests = frames
                    .iter()
                    .filter(|frame| frame["command"]["type"] == "get_agents")
                    .count();
                assert_eq!(requests, usize::from(!loaded));
            }
        });
    }

    /// The report: Esc on a tool approval prompt stopped the whole turn
    /// (the window's own Esc handler runs before the dialog's) and left the
    /// prompt open. Esc now answers the dialog with its cancellation.
    #[gpui_kit::test]
    fn esc_cancels_a_dialog_shown_during_a_turn_instead_of_aborting_it(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            cx.notify();
            chat.main.set_running(true);
            chat.main
                .apply(&json!({"type": "extension_ui_request", "id": "d1",
                "method": "select", "title": "Approve bash?", "options": ["Allow once", "Deny"]}));
        });
        draw(cx, window);
        assert!(chat.read_with(cx, |chat, _| chat.dialog.is_some()));

        cx.simulate_keystrokes(window, "escape");
        chat.read_with(cx, |chat, _| {
            assert!(chat.dialog.is_none(), "the panel closed");
            assert!(
                chat.main.active_dialog().is_none(),
                "the dialog was answered"
            );
        });
    }

    #[gpui_kit::test]
    fn releasing_a_click_on_a_replacement_question_does_not_select_its_option(
        cx: &mut TestAppContext,
    ) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            for id in ["first", "second"] {
                chat.main.apply(
                    &json!({"type":"extension_ui_request", "method":"questions", "id":id,
                    "questions":[{"question":id,"options":[{"label":"Yes"}]}]}),
                );
            }
            cx.notify();
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let at = visual.debug_bounds("question-choice-0-0").unwrap().center();
        visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
        chat.update(&mut visual, |chat, cx| {
            chat.main.close_questions("first");
            cx.notify();
        });
        draw(&mut visual, window);
        assert!(
            visual
                .debug_bounds("question-choice-0-0")
                .unwrap()
                .contains(&at)
        );
        visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
        let selected = |visual: &gpui_kit::VisualTestContext| {
            chat.read_with(visual, |chat, _| {
                let form = &chat.questions.as_ref().unwrap().form;
                assert_eq!(form.request.id, "second");
                form.is_selected(0, "Yes")
            })
        };
        assert!(!selected(&visual));
        visual.simulate_click(at, Default::default());
        assert!(selected(&visual));
    }

    #[gpui_kit::test]
    fn a_dismissed_questions_form_cannot_answer_cancel_or_abort_before_repaint(
        cx: &mut TestAppContext,
    ) {
        for key in ["ctrl-enter", "escape"] {
            check_withdrawn_question_key(cx, key);
        }
    }

    fn check_withdrawn_question_key(cx: &mut TestAppContext, key: &str) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.main.apply(&json!({"type":"agent_start"}));
            for id in ["first", "second"] {
                chat.main.apply(&json!({"type":"extension_ui_request", "method":"questions", "id":id, "questions":[{"question":id}]}));
            }
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_input(window, "old answer");
        draw(cx, window);
        chat.update(cx, |chat, _| {
            chat.main
                .apply(&json!({"type":"extension_ui_dismiss", "id":"first"}));
        });
        cx.simulate_keystrokes(window, key);
        let sent = |cx: &mut TestAppContext| chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let frames = sent(cx);
        assert!(frames.is_empty(), "{key} sent {frames:?} after dismissal");
        chat.read_with(cx, |chat, _| {
            assert!(chat.main.is_running());
            assert_eq!(chat.main.active_questions().unwrap().id, "second");
        });
        draw(cx, window);
        cx.simulate_input(window, "new answer");
        cx.simulate_keystrokes(window, "ctrl-enter");
        let frames = sent(cx);
        assert_eq!(frames.len(), 1);
        assert_eq!(
            frames[0]["command"],
            json!({"type":"extension_ui_response", "id":"second", "answers":{"second":"new answer"}})
        );
    }

    /// The report: with an `ask_questions` form above the composer, typing
    /// "run 2 tests" in the composer picked option 2 and lost the "2".
    /// Digits pick options only while the form has the keyboard.
    #[gpui_kit::test]
    fn digits_typed_in_the_composer_stay_text_while_a_questions_form_shows(
        cx: &mut TestAppContext,
    ) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            cx.notify();
            chat.main
                .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "questions": [{"question": "Which?",
                "options": [{"label": "A"}, {"label": "B"}]}]}));
        });
        draw(cx, window);
        let picked = |cx: &mut TestAppContext| {
            chat.read_with(cx, |chat, _| {
                let form = &chat.questions.as_ref().unwrap().form;
                form.is_selected(0, "B")
            })
        };
        cx.update_window(window, |_, window, cx| {
            let input = chat.read(cx).input.clone();
            input.update(cx, |input, cx| input.focus(window, cx));
        })
        .unwrap();
        draw(cx, window);

        cx.simulate_keystrokes(window, "2");
        let typed = chat.read_with(cx, |chat, cx| chat.input.read(cx).value().to_string());
        assert_eq!(typed, "2");
        assert!(!picked(cx));

        // In the form itself the digit picks.
        cx.update_window(window, |_, window, cx| {
            let other = chat.read(cx).questions.as_ref().unwrap().inputs[0].clone();
            other.update(cx, |input, cx| input.focus(window, cx));
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, "2");
        assert!(picked(cx));
    }

    #[gpui_kit::test]
    fn up_and_down_move_the_caret_in_a_free_text_question(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.main.apply(
                &json!({"type":"extension_ui_request", "id":"notes", "method":"questions",
                "questions":[{"question":"Release notes?"}]}),
            );
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "a shift-enter b");
        draw(cx, window);
        cx.simulate_keystrokes(window, "up x down y");
        chat.read_with(cx, |chat, cx| {
            let panel = chat.questions.as_ref().unwrap();
            assert_eq!(panel.inputs[0].read(cx).value(), "ax\nby");
        });
    }

    #[gpui_kit::test]
    fn typing_digits_in_an_answer_does_not_pick_another_questions_option(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        for (method, options) in [("free", json!([])), ("other", json!([{"label":"Default"}]))] {
            chat.update(cx, |chat, cx| {
                chat.main.apply(&json!({"type":"extension_ui_request", "id":method, "method":"questions",
                    "questions":[{"question":"Version?", "options":options}, {"question":"Target?", "options":[{"label":"A"}, {"label":"B"}]}]}));
                cx.notify();
            });
            draw(cx, window);
            cx.simulate_keystrokes(window, "v");
            draw(cx, window);
            cx.simulate_keystrokes(window, "2");
            chat.read_with(cx, |chat, cx| {
                let panel = chat.questions.as_ref().unwrap();
                assert_eq!(panel.inputs[0].read(cx).value(), "v2", "{method}");
                assert!(!panel.form.is_selected(1, "B"));
            });
            cx.simulate_keystrokes(window, "escape");
            draw(cx, window);
        }
    }

    #[gpui_kit::test]
    fn switching_projects_does_not_show_the_previous_git_branch_while_loading(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let project = |branch: &str| {
            let path = root.path().join(branch);
            std::fs::create_dir_all(path.join(".git")).unwrap();
            std::fs::write(
                path.join(".git/HEAD"),
                format!("ref: refs/heads/{branch}\n"),
            )
            .unwrap();
            path.display().to_string()
        };
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let host = &mut chat.hosts.list[0];
            host.local = true;
            host.sessions[0].cwd = project("first-branch");
            let mut second = host.sessions[0].clone();
            second.session_id = "s2".into();
            second.cwd = project("second-branch");
            host.sessions.push(second);
            chat.refresh_footer(cx);
            assert_eq!(chat.branch.as_deref(), Some("first-branch"));
            chat.open_session(0, "s2", cx);
            assert!(chat.loading);
            assert!(chat.branch.is_none());
            let request = chat
                .hosts
                .take_outbox(0)
                .into_iter()
                .find(|frame| frame["type"] == "attach_session")
                .unwrap();
            let response = ok(
                &request["id"],
                "attach_session",
                json!({"mode":"control", "runtimeInstanceId":"r2", "firstSequence":0,
                "snapshot":{"get_messages":{"messages":[]}}}),
            );
            for event in chat.hosts.receive(0, response) {
                chat.on_hub_event(0, event, cx);
            }
            assert_eq!(chat.branch.as_deref(), Some("second-branch"));
        });
    }

    #[gpui_kit::test]
    fn reconnect_closes_a_session_missing_from_the_new_inventory(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            let receive = |chat: &mut ChatView, frame, cx: &mut gpui_kit::Context<ChatView>| {
                for event in chat.hosts.receive(0, frame) {
                    chat.on_hub_event(0, event, cx);
                }
            };
            chat.apply_rpc(json!({"type":"message_end", "message":{"role":"user", "content":"Old transcript"}}), cx);
            chat.hosts.disconnected(0, "lost link".into());
            assert!(chat.selected.is_some());
            assert!(matches!(chat.shown().rows(), [crate::transcript::Row::User(text, _)] if text == "Old transcript"));
            chat.hosts.connected(0);
            let hello = chat.hosts.take_outbox(0).remove(0);
            chat.links = vec![Default::default()];
            receive(chat, ok(&hello["id"], "hello", json!({"version":1, "hostId":"agent-server"})), cx);
            chat.links.clear(); // Keep the simulated hub's requests in its outbox.
            let lists = chat.hosts.take_outbox(0);
            let request = |kind: &str| &lists.iter().find(|f| f["type"] == kind).unwrap()["id"];
            receive(chat, ok(request("list_machines"), "list_machines", json!({"machines":[{"hostId":"agent-server", "status":"online"}]})), cx);
            assert!(chat.selected.is_some(), "machine status alone does not remove a session");
            receive(chat, ok(request("list_sessions"), "list_sessions", json!({"sessions":[]})), cx);
            assert!(chat.hosts.list[0].sessions.is_empty());
            assert!(chat.selected.is_none(), "the missing session is no longer open");
            assert!(matches!(chat.shown().rows(), [crate::transcript::Row::Notice { text, .. }] if text == "The session was deleted or archived."));
        });
    }

    /// The report: after a hub restart the open session showed "This
    /// session's worker stopped." while it ran. When its machine lists it
    /// running again, the view reattaches and the banner goes.
    #[gpui_kit::test]
    fn a_session_listed_running_again_after_a_hub_restart_is_not_shown_stopped(
        cx: &mut TestAppContext,
    ) {
        let (window, chat) = open_chat(cx);
        let update = |revision: u64, runtime: Value| {
            json!({"type": "session_updated", "revision": revision, "session": {"sessionId": "s1",
                "name": null, "cwd": "/p", "status": "running", "owner": "server",
                "attachment": "rpc", "runtimeInstanceId": runtime,
                "lastActiveAt": "2026-11-28T10:00:00.000Z"}})
        };
        let receive = |message: Value, cx: &mut TestAppContext| {
            cx.update_window(window, |_, _, cx| {
                chat.update(cx, |chat, cx| {
                    for event in chat.hosts.receive(0, message) {
                        chat.on_hub_event(0, event, cx);
                    }
                })
            })
            .unwrap();
            draw(cx, window);
        };
        // No hub link: requests stay in the outbox, where the test reads them.
        chat.update(cx, |chat, _| chat.links.clear());
        cx.simulate_keystrokes(window, "a");
        receive(update(2, Value::Null), cx);
        assert!(chat.read_with(cx, |chat, _| chat.worker_stopped));
        cx.update_window(window, |_, window, cx| {
            chat.read(cx).root_focus.clone().focus(window, cx)
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, "b");
        receive(update(3, json!("r2")), cx);
        chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), "a"));
        chat.update(cx, |chat, _| {
            assert!(!chat.worker_stopped, "the banner went");
            let sent = chat.hosts.take_outbox(0);
            assert!(
                sent.iter()
                    .any(|m| m["type"] == "attach_session" && m["sessionId"] == "s1"),
                "reattached: {sent:?}"
            );
        });
    }

    /// A work-entry click drawn before the shown transcript shrank (here
    /// another agent's, empty) names rows that are gone: it changes nothing.
    #[gpui_kit::test]
    fn a_row_click_drawn_for_rows_that_are_gone_is_ignored(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            for i in 0..4 {
                chat.apply_rpc(
                    json!({"type": "message_end", "message": {"role": "assistant", "content": [
                        {"type": "text", "text": format!("step {i}")},
                        {"type": "toolCall", "id": format!("bash-{i}"), "name": "bash",
                            "arguments": {"command": "true"}}]}}),
                    cx,
                );
            }
            cx.notify();
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let last = chat.read_with(&visual, |chat, _| chat.shown().rows().len() - 1);
        let at = visual
            .debug_bounds(Box::leak(format!("work-entry-{last}").into_boxed_str()))
            .expect("last tool row shown")
            .center();
        click_before_repaint(cx, window, &chat, at, |chat, cx| {
            chat.open_agent_transcript(Some("child-x".into()), cx)
        });
        chat.read_with(cx, |chat, _| {
            assert!(chat.shown().rows().is_empty());
            assert!(!chat.expanded.contains("bash-3"));
        });
    }

    #[gpui_kit::test]
    fn a_read_result_image_is_visible_only_while_the_tool_is_expanded(cx: &mut TestAppContext) {
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR4nGP4z8DwHwQBEPgD/U6VwW8AAAAASUVORK5CYII=";
        let directory = tempfile::tempdir().unwrap();
        let remote_path = directory.path().join("remote.png");
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            assert!(!chat.hosts.list[0].local);
            assert!(!remote_path.exists());
            chat.apply_rpc(
                json!({"type": "message_end", "message": {"role": "assistant", "content": [
                    {"type": "toolCall", "id": "read-1", "name": "read", "arguments": {"path": remote_path}}
                ]}}),
                cx,
            );
            chat.apply_rpc(
                json!({"type": "tool_execution_end", "toolCallId": "read-1", "toolName": "read",
                    "isError": false, "result": {"content": [
                        {"type": "text", "text": "Read image file [image/png]"},
                        {"type": "image", "mimeType": "image/png", "data": PNG}
                    ]}}),
                cx,
            );
            cx.notify();
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        assert!(visual.debug_bounds("read-result-image-0").is_none());

        visual.simulate_keystrokes("ctrl-o");
        visual.run_until_parked();
        draw(&mut visual, window);
        let image = visual
            .debug_bounds("read-result-image-0")
            .expect("expanded Read card shows the returned image");
        assert!(image.size.width > gpui_kit::px(0.));
        assert!(image.size.height > gpui_kit::px(0.));

        visual.simulate_keystrokes("ctrl-o");
        visual.run_until_parked();
        draw(&mut visual, window);
        assert!(visual.debug_bounds("read-result-image-0").is_none());
    }

    #[gpui_kit::test]
    fn closing_sessions_shows_a_reply_received_while_the_transcript_was_hidden(
        cx: &mut TestAppContext,
    ) {
        let (window, chat) = open_chat(cx);
        cx.update(super::picker::bind_keys);
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        visual.simulate_keystrokes("ctrl-l");
        chat.update(&mut visual, |chat, cx| {
            assert!(chat.sessions_view().is_some());
            chat.apply_rpc(json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Reply while searching"}]}}), cx);
            cx.notify();
        });
        draw(&mut visual, window);
        assert!(visual.debug_bounds("message-text-0").is_none());
        visual.simulate_keystrokes("escape");
        draw(&mut visual, window);
        assert!(visual.debug_bounds("message-text-0").is_some());
        chat.read_with(&visual, |chat, _| assert!(matches!(chat.shown().rows(), [crate::transcript::Row::Text(text)] if text == "Reply while searching")));
    }

    /// The report: after Ctrl+L, typed text did not reach the search field
    /// until it was clicked: the hidden questions form gave the keyboard
    /// back to the composer. It now filters at once.
    #[gpui_kit::test]
    fn typing_after_ctrl_l_filters_the_sessions_list(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        cx.update(|cx| {
            super::picker::bind_keys(cx);
            super::sessions_view::bind_keys(cx);
        });
        // An open questions form: the sessions list hides it.
        chat.update(cx, |chat, cx| {
            cx.notify();
            chat.main
                .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "toolCallId": "call-1",
                "questions": [{"question": "Which?", "options": [{"label": "A"}]}]}));
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-l");
        draw(cx, window);
        cx.simulate_keystrokes(window, "z z");
        draw(cx, window);
        chat.read_with(cx, |chat, cx| {
            let view = chat.sessions_view().expect("the sessions list is shown");
            assert_eq!(view.filter.read(cx).value(), "zz");
            assert_eq!(
                chat.input.read(cx).value(),
                "",
                "nothing went to the composer"
            );
        });
    }

    #[gpui_kit::test]
    fn a_background_dialog_does_not_take_focus_from_session_search(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        cx.update(super::picker::bind_keys);
        chat.update(cx, |chat, _| chat.links.clear());
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-l");
        draw(cx, window);
        let request = |id: &str| json!({"type": "extension_ui_request", "id": id, "method": "input", "title": "Name?"});
        let mut deliver = |event: Value, keys: &str| {
            chat.update(cx, |chat, cx| {
                chat.main.apply(&event);
                cx.notify();
            });
            draw(cx, window);
            cx.simulate_keystrokes(window, keys);
        };
        deliver(request("first"), "a");
        deliver(json!({"type":"extension_ui_dismiss", "id":"first"}), "b");
        deliver(request("second"), "c");
        chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.sessions_view().unwrap().filter.read(cx).value(), "abc")
        });
        cx.simulate_keystrokes(window, "escape");
        draw(cx, window);
        cx.simulate_keystrokes(window, "x enter");
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert!(
            frames
                .iter()
                .any(|f| f["command"]["id"] == "second" && f["command"]["value"] == "x"),
            "{frames:?}"
        );
    }

    #[gpui_kit::test]
    fn clicked_prompt_ignores_superseded_failure_and_navigates_to_newer_selection(
        cx: &mut TestAppContext,
    ) {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let session = chat.selected.clone().unwrap();
            let message = |at: u64| json!({"role":"user","timestamp":at,"content":"again"});
            let request = |chat: &mut ChatView, at, cx: &mut gpui_kit::Context<ChatView>| {
                chat.request_message_rollback(&session, &crate::tree::PromptKey::from_message(&message(at)).unwrap(), cx);
                chat.hosts.take_outbox(0).into_iter().find(|f| f["command"]["type"] == "get_tree").unwrap()["command"]["id"].clone()
            };
            let first = request(chat, 1, cx);
            let second = request(chat, 2, cx);
            let before = chat.main.rows().to_vec();
            chat.on_picker_event(&json!({"id":first,"type":"response","command":"get_tree","success":false,"error":"old response"}), cx);
            assert_eq!(chat.main.rows(),before);
            let tree = json!([{"entry":{"type":"message","id":"first","message":message(1)},"children":[{"entry":{"type":"message","id":"second","message":message(2)},"children":[]}]}]);
            chat.on_picker_event(&json!({"id":second,"type":"response","command":"get_tree","success":true,"data":{"tree":tree.to_string(),"leafId":"second","branchSummarySkipPrompt":true}}), cx);
            let out = chat.hosts.take_outbox(0);
            assert_eq!(out.len(),1);
            assert_eq!(out[0]["command"]["type"],"navigate_tree");
            assert_eq!(out[0]["command"]["entryId"],"second");
        });
    }

    /// The report: no way to roll a conversation back. Esc twice on an idle
    /// session opens the TUI's rollback picker: only the user messages, and
    /// a pick sends `navigate_tree` to that message.
    #[gpui_kit::test]
    fn a_double_escape_opens_the_rollback_picker_of_user_messages(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| chat.links.clear());
        draw(cx, window);
        cx.simulate_keystrokes(window, "escape escape");
        let request = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let request = request
            .iter()
            .find(|m| m["command"]["type"] == "get_tree")
            .unwrap_or_else(|| panic!("get_tree sent: {request:?}"))
            .clone();
        let user = |id: &str, text: &str, children: Value| {
            json!({"entry": {"type": "message", "id": id,
                "message": {"role": "user", "content": text}}, "children": children})
        };
        let reply = json!({"entry": {"type": "message", "id": "a1", "message": {"role": "assistant",
            "content": [{"type": "text", "text": "Done."}], "stopReason": "stop"}},
            "children": [user("u2", "now the tests", json!([]))]});
        let tree = json!([user("u1", "fix the bug", json!([reply]))]);
        let response = json!({"type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1",
            "sequence": 1, "event": {"type": "response", "id": request["command"]["id"], "command": "get_tree",
            "success": true, "data": {"tree": tree, "leafId": "u2"}}});
        let Some(crate::host::Incoming::Event(response)) =
            crate::host::decode_line(&serde_json::to_vec(&response).unwrap())
        else {
            panic!("expected a decoded tree response");
        };
        cx.update_window(window, |_, _, cx| {
            chat.update(cx, |chat, cx| {
                for event in chat.hosts.receive(0, response) {
                    chat.on_hub_event(0, event, cx);
                }
            })
        })
        .unwrap();
        draw(cx, window);
        chat.read_with(cx, |chat, _| {
            assert_eq!(
                chat.picker_labels(),
                ["user: fix the bug", "user: now the tests"]
            );
        });
    }

    #[gpui_kit::test]
    fn an_empty_inbox_does_not_display_the_sessions_question(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.main.apply(&json!({"type":"extension_ui_request", "id":"local", "method":"questions", "questions":[{"question":"Which build?"}]}));
            cx.notify();
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        assert!(visual.debug_bounds("question-text-0").is_some());
        visual.simulate_keystrokes("a");
        visual.update(|window, cx| chat.update(cx, |chat, cx| chat.toggle_inbox_view(window, cx)));
        draw(&mut visual, window);
        assert!(
            visual.debug_bounds("question-text-0").is_none(),
            "no Inbox item is selected"
        );
        visual.simulate_keystrokes("ctrl-enter");
        chat.read_with(&visual, |chat, _| {
            assert!(
                chat.main.active_questions().is_some(),
                "a hidden answer must not be submitted"
            )
        });
        visual.simulate_keystrokes("escape");
        draw(&mut visual, window);
        assert!(
            visual.debug_bounds("question-text-0").is_some(),
            "the transcript request is still pending"
        );
        visual.simulate_keystrokes("b");
        chat.read_with(&visual, |chat, cx| {
            assert_eq!(
                chat.questions.as_ref().unwrap().inputs[0].read(cx).value(),
                "ab"
            )
        });
    }

    /// The report: a question's text could not be copied. A drag over it
    /// selects it, and Ctrl+C copies it.
    #[gpui_kit::test]
    fn a_question_text_can_be_selected_and_copied(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        let questions = json!([{"question": "Load the extension via vivaldi://extensions?",
            "options": [{"label": "Worked", "description": "the sign-in passed"}]}]);
        chat.update(cx, |chat, cx| {
            cx.notify();
            chat.main
                .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "toolCallId": "call-1", "questions": questions}));
        });
        draw(cx, window);
        let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
        let text = cx.debug_bounds("question-text-0").expect("question text");
        let (start, end) = (
            gpui::point(text.left() + gpui::px(1.), text.center().y),
            gpui::point(text.right() - gpui::px(1.), text.center().y),
        );
        cx.simulate_mouse_down(start, gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        cx.simulate_mouse_move(end, gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        cx.simulate_mouse_up(end, gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        // Copy is Cmd+C on macOS, Ctrl+C elsewhere.
        cx.simulate_keystrokes("secondary-c");
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
        assert_eq!(
            copied.as_deref(),
            Some("Load the extension via vivaldi://extensions?")
        );
    }

    #[gpui_kit::test]
    fn closing_one_listed_question_shows_the_next_without_answering_either(
        cx: &mut TestAppContext,
    ) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            for (revision, id) in [(10, "first"), (11, "second")] {
                chat.hosts.receive(0, json!({"type":"question_updated", "revision":revision, "question":{
                    "questionId":id, "sessionId":"s1", "createdAt":revision, "review":"none", "state":"pending", "questions":[{"question":id}]}}));
            }
            cx.notify();
        });
        draw(cx, window);
        let shown = |cx: &TestAppContext| {
            chat.read_with(cx, |chat, _| {
                chat.questions.as_ref().map(|p| p.form.request.id.clone())
            })
        };
        assert_eq!(shown(cx).as_deref(), Some("first"));
        cx.simulate_keystrokes(window, "escape");
        draw(cx, window);
        assert_eq!(shown(cx).as_deref(), Some("second"));
        cx.simulate_keystrokes(window, "escape");
        draw(cx, window);
        assert_eq!(shown(cx), None);
        chat.update(cx, |chat, _| {
            assert_eq!(chat.hosts.inbox_count(), 2);
            assert!(
                !chat
                    .hosts
                    .take_outbox(0)
                    .iter()
                    .any(|f| f["type"] == "answer_question")
            );
        });
    }

    #[gpui_kit::test]
    fn cycling_between_listed_questions_does_not_copy_an_answer_to_another_session(
        cx: &mut TestAppContext,
    ) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            for (revision, session) in [(10, "build"), (11, "release")] {
                chat.hosts.receive(0, json!({"type":"question_updated", "revision":revision, "question":{
                    "questionId":format!("{session}:q"), "sessionId":session, "toolCallId":"call-1", "createdAt":revision, "state":"pending", "review":"none", "questions":[{"question":"Notes?"}]}}));
            }
            chat.open_next_question(cx);
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "d r a f t");
        let displayed = |cx: &TestAppContext| {
            chat.read_with(cx, |chat, cx| {
                let panel = chat.questions.as_ref().unwrap();
                (
                    panel.form.request.id.clone(),
                    panel.inputs[0].read(cx).value().to_string(),
                )
            })
        };
        assert_eq!(displayed(cx), ("build:q".into(), "draft".into()));
        chat.update(cx, |chat, cx| chat.open_next_question(cx));
        draw(cx, window);
        assert_eq!(displayed(cx), ("release:q".into(), String::new()));
    }

    #[gpui_kit::test]
    fn another_sessions_or_child_agents_question_cannot_inherit_a_live_draft(
        cx: &mut TestAppContext,
    ) {
        for (session, agent) in [("other", None), ("s1", Some("worker"))] {
            assert_inbox_question_starts_blank(cx, session, agent);
        }
    }

    fn assert_inbox_question_starts_blank(
        cx: &mut TestAppContext,
        session: &str,
        agent: Option<&str>,
    ) {
        let (window, chat) = open_chat(cx);
        let id = format!("{session}:listed");
        let questions = json!([{"question":"Notes?"}]);
        chat.update(cx, |chat, cx| {
            chat.main.apply(&json!({"type":"extension_ui_request", "id":"q", "method":"questions", "toolCallId":"call-1", "questions":questions}));
            chat.hosts.receive(0, json!({"type":"question_updated", "revision":10, "question":{
                "questionId":id, "sessionId":session, "agentId":agent, "toolCallId":"call-1", "state":"pending", "review":"escalated", "questions":questions}}));
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "x");
        chat.read_with(cx, |chat, cx| {
            assert_eq!(
                chat.questions.as_ref().unwrap().inputs[0].read(cx).value(),
                "x"
            )
        });
        chat.update(cx, |chat, cx| chat.open_next_question(cx));
        draw(cx, window);
        chat.read_with(cx, |chat, cx| {
            let panel = chat.questions.as_ref().unwrap();
            assert_eq!(panel.form.request.id, id);
            assert_eq!(panel.inputs[0].read(cx).value(), "");
        });
    }

    /// A reattach clears the session's questions queue; the request comes
    /// back from the server's list as `s1:q1`, and the form was rebuilt,
    /// dropping the typed answer. It now keeps the form and answers through
    /// the server.
    #[gpui_kit::test]
    fn a_reattach_keeps_the_answer_typed_in_an_open_questions_form(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        let questions = json!([{"question": "Which?", "options": [{"label": "A"}]}]);
        chat.update(cx, |chat, cx| {
            cx.notify();
            chat.main
                .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "toolCallId": "call-1", "questions": questions}));
        });
        draw(cx, window);
        cx.update_window(window, |_, window, cx| {
            let other = chat.read(cx).questions.as_ref().unwrap().inputs[0].clone();
            other.update(cx, |input, cx| input.set_value("neither", window, cx));
        })
        .unwrap();

        chat.update(cx, |chat, cx| {
            cx.notify();
            chat.main.restore_dialogs(&[]);
            chat.hosts.receive(
                0,
                json!({"type": "question_updated", "revision": 10,
                "question": {"questionId": "s1:q1", "sessionId": "s1", "agentId": null,
                "toolCallId": "call-1", "blocking": true, "createdAt": "2026-11-28T10:00:00Z",
                "state": "pending", "review": "none", "answerable": true,
                "questions": questions}}),
            );
        });
        draw(cx, window);

        chat.read_with(cx, |chat, cx| {
            let panel = chat.questions.as_ref().expect("the form stays open");
            assert_eq!(panel.inputs[0].read(cx).value(), "neither");
            assert_eq!(
                (panel.inbox, panel.form.request.id.as_str()),
                (Some(0), "s1:q1"),
                "answered through the server"
            );
        });
    }

    #[test]
    fn a_dialog_and_its_server_listing_are_one_request() {
        use crate::questions::QuestionsRequest;
        let request = |id: &str, call: Option<&str>| QuestionsRequest {
            id: id.into(),
            questions: Vec::new(),
            tool_call_id: call.map(str::to_owned),
        };
        let same = super::same_request;
        assert!(same(&request("q1", None), &request("s1:q1", None)));
        assert!(same(&request("q1", Some("c")), &request("s1:x", Some("c"))));
        assert!(!same(&request("q1", None), &request("s1:q12", None)));
        assert!(!same(
            &request("q1", Some("c")),
            &request("s1:q1", Some("d"))
        ));
    }

    /// Type `text` in the composer of a session whose hub link just dropped
    /// and press Enter.
    fn submit_with_hub_down(
        cx: &mut TestAppContext,
        text: &str,
    ) -> (AnyWindowHandle, Entity<ChatView>) {
        let (window, chat) = open_chat(cx);
        draw(cx, window);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.hosts.disconnected(0, "ssh: connection reset".into());
                chat.input
                    .update(cx, |input, cx| input.set_value(text, window, cx));
                chat.submit(window, cx);
            })
        })
        .unwrap();
        draw(cx, window);
        (window, chat)
    }

    /// The report: a prompt sent while the hub was unreachable vanished
    /// from the composer, and "Thinking..." ran on. The text goes back to
    /// the composer, with nothing shown as sending.
    #[gpui_kit::test]
    fn a_prompt_the_hub_cannot_take_returns_to_the_composer(cx: &mut TestAppContext) {
        let (_, chat) = submit_with_hub_down(cx, "fix the bug");
        chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "fix the bug");
            assert!(chat.sending.is_empty());
            assert!(chat.run_started.is_none());
        });
    }

    #[gpui_kit::test]
    fn archive_cancels_the_open_turn_even_when_enter_queues(cx: &mut TestAppContext) {
        for enter_queues in [false, true] {
            let (window, chat) = open_chat(cx);
            draw(cx, window);
            cx.update_window(window, |_, window, cx| {
                chat.update(cx, |chat, cx| {
                    chat.links.clear();
                    chat.hosts.take_outbox(0);
                    chat.main.set_running(true);
                    chat.enter_queues = enter_queues;
                    chat.input
                        .update(cx, |input, cx| input.set_value("/archive", window, cx));
                    chat.submit(window, cx);
                    let sent = chat.hosts.take_outbox(0);
                    let types: Vec<_> =
                        sent.iter().map(|frame| &frame["command"]["type"]).collect();
                    assert_eq!(types, [&json!("abort"), &json!("prompt")]);
                    assert_eq!(sent[1]["command"]["message"], "/archive");
                    for frame in sent {
                        assert_eq!(frame["sessionId"], "s1");
                        assert_eq!(frame["runtimeInstanceId"], "r1");
                    }
                    assert!(chat.sending.is_empty());
                });
            })
            .unwrap();
        }
    }

    /// A `!command` the hub cannot take ends its card instead of running forever.
    #[gpui_kit::test]
    fn a_shell_command_the_hub_cannot_take_does_not_stay_running(cx: &mut TestAppContext) {
        use crate::transcript::{Row, ToolStatus};
        let (_, chat) = submit_with_hub_down(cx, "!ls");
        chat.read_with(cx, |chat, _| {
            let shell = chat
                .main
                .rows()
                .iter()
                .find_map(|row| match row {
                    Row::Tool(tool) if tool.name == "bash" => Some(tool),
                    _ => None,
                })
                .expect("shell card");
            assert_eq!(shell.status, ToolStatus::Error);
            let (reason, exit_code) = crate::worklog::bash_result(shell);
            assert!(reason.contains("ssh: connection reset"), "{reason}");
            assert_eq!(exit_code, None, "no process exit code was reported");
        });
    }

    /// Esc in the model picker during a turn closes the picker; it stopped
    /// the turn and left the picker open.
    #[gpui_kit::test]
    fn esc_closes_a_picker_opened_during_a_turn_instead_of_aborting_it(cx: &mut TestAppContext) {
        use crate::picker::{Picker, PickerKind};
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            cx.notify();
            chat.main.set_running(true);
            let picker = Picker::new(PickerKind::Model, Vec::new(), None);
            chat.picker = Some(super::picker::PickerState::Pending(picker));
        });
        draw(cx, window);
        draw(cx, window);
        assert!(chat.read_with(cx, |chat, _| chat.picker.is_some()));

        cx.simulate_keystrokes(window, "escape");
        assert!(chat.read_with(cx, |chat, _| chat.picker.is_none()));
    }

    /// A `/tree` summary still running in the session that was left made
    /// Esc in the next session send `abort_branch_summary`, not `abort`.
    #[gpui_kit::test]
    fn esc_in_the_next_session_aborts_its_turn_after_leaving_a_summary(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.summarizing = true;
            chat.reset_session_view(cx);
            chat.main.set_running(true);
        });
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| window.focus(&chat.root_focus, cx));
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, "escape");
        let sent = chat.read_with(cx, |chat, _| chat.hosts.unanswered_rpc_types());
        assert_eq!(sent, ["abort"]);
    }

    /// The report: a machine or project in the sessions list could not be
    /// folded. A click on its header folds it, a second click unfolds it.
    #[gpui_kit::test]
    fn a_click_on_a_sessions_list_header_folds_and_unfolds_it(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| chat.toggle_sessions_view(window, cx));
        })
        .unwrap();
        draw(cx, window);
        let shown = |cx: &mut TestAppContext| {
            chat.read_with(cx, |chat, cx| chat.filtered_entries(cx).len())
        };
        assert_eq!(shown(cx), 1);
        let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
        for (header, after) in [
            ("project-header-agent-server-/p", 0),
            ("project-header-agent-server-/p", 1),
            ("machine-header-agent-server", 0),
        ] {
            let bounds = cx.debug_bounds(header).expect(header);
            cx.simulate_click(bounds.center(), Default::default());
            cx.run_until_parked();
            assert_eq!(shown(&mut cx), after, "after a click on {header}");
            assert_eq!(
                cx.debug_bounds("session-entry-s1").is_some(),
                after == 1,
                "row visibility after clicking {header}"
            );
            assert!(
                cx.debug_bounds("session-match-count-1").is_some(),
                "folding a group does not change the search count"
            );
        }
        // The folded machine keeps its header; its project's is hidden.
        assert!(cx.debug_bounds("machine-header-agent-server").is_some());
        assert!(cx.debug_bounds("project-header-agent-server-/p").is_none());
        cx.update(|window, cx| {
            chat.update(cx, |chat, cx| {
                chat.focus_sessions_filter(window, cx);
            })
        });
        cx.simulate_keystrokes("z z");
        assert!(cx.debug_bounds("session-match-count-0").is_some());
    }

    /// Open a second running session through the actual sidebar and complete its attachment.
    fn switch_to_browser(
        cx: &mut gpui_kit::VisualTestContext,
        window: AnyWindowHandle,
        chat: &Entity<ChatView>,
        dialogs: Value,
    ) {
        use gpui_kit::test::TestWindowExt as _;

        let session = json!({"sessionId": "s2", "name": "Browser", "cwd": "/p",
            "status": "running", "owner": "server", "attachment": "rpc",
            "runtimeInstanceId": "r2"});
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts.list[0]
                .sessions
                .push(crate::server::SessionSummary::from_value(&session).unwrap());
            cx.notify();
        });
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(800.)));
        draw(cx, window);
        cx.simulate_keystrokes("a");
        chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), "a"));
        let center = cx.update(|window, _| window.find("session:0:s2").bounds().center());
        cx.simulate_click(center, Default::default());
        cx.run_until_parked();
        draw(cx, window);
        cx.simulate_keystrokes("x");
        let attach = chat.update(cx, |chat, cx| {
            assert!(chat.loading);
            assert_eq!(chat.selected.as_ref().unwrap().session_id, "s2");
            assert_eq!(chat.input.read(cx).value(), "", "no input while loading");
            chat.hosts
                .take_outbox(0)
                .into_iter()
                .find(|frame| frame["type"] == "attach_session")
                .unwrap()
        });
        chat.update(cx, |chat, cx| {
            let reply = ok(
                &attach["id"],
                "attach_session",
                json!({"mode": "control", "session": session,
                "runtimeInstanceId": "r2", "firstSequence": 0, "snapshot": {
                    "get_messages": {"messages": []}, "pending_dialogs": dialogs}}),
            );
            for event in chat.hosts.receive(0, reply) {
                chat.on_hub_event(0, event, cx);
            }
            cx.notify();
        });
        draw(cx, window);
        cx.run_until_parked();
        chat.read_with(cx, |chat, cx| {
            assert!(!chat.loading);
            assert!(!chat.composer_pending());
            assert_eq!(chat.input.read(cx).value(), "");
        });
    }

    #[gpui_kit::test]
    fn external_editor_return_keeps_session_search_focused(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        cx.update(super::picker::bind_keys);
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let (editor, result) = futures::channel::oneshot::channel();
        visual.update(|window, cx| {
            chat.update(cx, |chat, cx| {
                chat.receive_editor_result(chat.draft_owner.clone().unwrap(), result, window, cx);
            })
        });
        visual.simulate_keystrokes("ctrl-l");
        draw(&mut visual, window);
        visual.simulate_keystrokes("a");
        editor.send(Ok("Edited draft".into())).unwrap();
        visual.run_until_parked();
        visual.simulate_keystrokes("b");
        chat.read_with(&visual, |chat, cx| {
            assert_eq!(chat.sessions_view().unwrap().filter.read(cx).value(), "ab");
            assert_eq!(chat.input.read(cx).value(), "Edited draft");
        });
        visual.simulate_keystrokes("escape");
        draw(&mut visual, window);
        visual.simulate_keystrokes("x");
        chat.read_with(&visual, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "Edited draftx")
        });
    }

    #[gpui_kit::test]
    fn editor_return_after_switch_preserves_both_session_drafts(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        draw(cx, window);
        let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
        let (editor, result) = futures::channel::oneshot::channel();
        cx.update(|window, cx| {
            chat.update(cx, |chat, cx| {
                let owner = chat.draft_owner.clone().unwrap();
                chat.receive_editor_result(owner, result, window, cx);
            });
        });
        switch_to_browser(&mut cx, window, &chat, json!([]));
        cx.simulate_keystrokes("b");
        editor.send(Ok("Edited in A".into())).unwrap();
        cx.run_until_parked();
        chat.read_with(&cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), "b"));
        chat.update(&mut cx, |chat, cx| chat.open_session(0, "s1", cx));
        draw(&mut cx, window);
        chat.read_with(&cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "Edited in A")
        });
    }

    #[gpui_kit::test]
    fn sidebar_switch_restores_the_composer_keyboard(cx: &mut TestAppContext) {
        use gpui_kit::Focusable as _;
        let (window, chat) = open_chat(cx);
        let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
        switch_to_browser(&mut cx, window, &chat, json!([]));
        cx.update(|window, cx| {
            assert!(
                chat.read(cx)
                    .input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            );
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("paste".into()));
        });
        cx.simulate_keystrokes("secondary-v b");
        chat.read_with(&cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "pasteb")
        });
    }

    #[gpui_kit::test]
    fn sidebar_switch_gives_an_attached_dialog_the_keyboard(cx: &mut TestAppContext) {
        use gpui_kit::Focusable as _;
        let (window, chat) = open_chat(cx);
        let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
        switch_to_browser(
            &mut cx,
            window,
            &chat,
            json!([{
                "type": "extension_ui_request", "id": "d1", "method": "input", "title": "Answer"
            }]),
        );
        cx.update(|window, cx| {
            let chat = chat.read(cx);
            assert!(chat.dialog.is_some());
            assert!(!chat.input.read(cx).focus_handle(cx).is_focused(window));
        });
        cx.simulate_keystrokes("b enter");
        chat.read_with(&cx, |chat, cx| {
            assert!(chat.dialog.is_none());
            assert_eq!(chat.input.read(cx).value(), "");
        });
        let commands = chat.update(&mut cx, |chat, _| chat.hosts.take_outbox(0));
        assert!(
            commands
                .iter()
                .any(|frame| frame["command"]["type"] == "extension_ui_response"
                    && frame["command"]["value"] == "b")
        );
    }

    /// The report: a click on a running session in the sessions list only
    /// selected it. It now opens it, and the list closes.
    #[gpui_kit::test]
    fn a_click_on_a_running_session_in_the_sessions_list_opens_it(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| chat.selected = None);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| chat.toggle_sessions_view(window, cx));
        })
        .unwrap();
        draw(cx, window);
        let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
        let bounds = cx.debug_bounds("session-entry-s1").expect("row");
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
        chat.read_with(&cx, |chat, _| {
            assert!(chat.sessions_view().is_none(), "the list closed");
            assert_eq!(
                chat.selected.as_ref().map(|s| s.session_id.as_str()),
                Some("s1")
            );
        });
    }

    #[gpui_kit::test]
    fn clicking_a_drawn_session_does_not_open_a_new_arrival_in_its_place(cx: &mut TestAppContext) {
        for repaint in [false, true] {
            let (window, chat) = open_chat(cx);
            cx.update_window(window, |_, window, cx| {
                chat.update(cx, |chat, cx| {
                    chat.selected = None;
                    chat.toggle_sessions_view(window, cx);
                });
            })
            .unwrap();
            draw(cx, window);
            let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
            let target = visual
                .debug_bounds("session-entry-s1")
                .expect("drawn session")
                .center();
            visual.simulate_mouse_down(target, gpui_kit::MouseButton::Left, Default::default());
            // The inventory has changed but the user is still looking at the previous frame.
            chat.update(&mut visual, |chat, _| {
                let sessions = &mut chat.hosts.list[0].sessions;
                let mut arriving = sessions[0].clone();
                arriving.session_id = "new-arrival".into();
                sessions.insert(0, arriving);
            });
            if repaint {
                chat.update(&mut visual, |_, cx| cx.notify());
                draw(&mut visual, window);
            }
            visual.simulate_mouse_up(target, gpui_kit::MouseButton::Left, Default::default());
            chat.read_with(&visual, |chat, _| {
                // If a different row is now under the pointer, cancel the click.
                assert_eq!(
                    chat.selected.as_ref().map(|s| s.session_id.as_str()),
                    (!repaint).then_some("s1")
                );
            });
        }
    }

    #[gpui_kit::test]
    fn late_status_keeps_the_clicked_mailbox_message_expanded(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        let message = |name: &str, timestamp: i64| {
            json!({"role": "user", "inputSource": "extension",
            "content": format!("From:\n- agent: main\n\nMessage:\n{name}"), "timestamp": timestamp})
        };
        chat.update(cx, |chat, cx| {
            let splices = chat.main.load_attach_history(&json!({"messages": [
                message("First", 1000), message("Second", 3000), message("Third", 4000)
            ]}));
            chat.show_loaded_history(splices, cx);
            cx.notify();
        });
        draw(cx, window);
        let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
        let second = cx.debug_bounds("incoming-1").unwrap();
        cx.simulate_click(second.center(), Default::default());
        cx.run_until_parked();
        draw(&mut cx, window);
        assert!(cx.debug_bounds("incoming-collapse-1").is_some());
        chat.update(&mut cx, |chat, cx| {
            chat.apply_rpc(json!({"type":"response", "command":"get_entries", "success":true,
                "id": format!("{}{}", super::hosts::ATTACH_STATUS_PREFIX, chat.attach_status_request),
                "data":{"entries":[{"type":"custom", "customType":"supervisor-status", "id":"s", "timestamp":2000,
                    "data":{"message":"Checking"}}]}}), cx);
            cx.notify();
        });
        draw(&mut cx, window);
        assert!(
            cx.debug_bounds("incoming-collapse-2").is_some(),
            "Second moved to row 2 but must stay expanded"
        );
        assert!(
            cx.debug_bounds("incoming-3").is_some(),
            "Third must stay collapsed"
        );
    }

    /// 2026-12-01: a long answer relayed from another session showed whole.
    /// It now arrives collapsed to its sender and first line.
    #[gpui_kit::test]
    fn a_message_from_another_agent_arrives_collapsed_and_a_click_expands_it(
        cx: &mut TestAppContext,
    ) {
        let (window, chat) = open_chat(cx);
        let envelope =
            "From:\n- agent: main\n\nMessage:\nUser answered questions:\n\n- Cloudflare can do it.";
        chat.update(cx, |chat, cx| {
            chat.apply_rpc(
                json!({"type": "message_end", "message": {"role": "user",
                    "inputSource": "extension", "content": [{"type": "text", "text": envelope}]}}),
                cx,
            );
            cx.notify();
        });
        draw(cx, window);
        let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
        let collapsed = cx.debug_bounds("incoming-0").expect("collapsed row");
        assert!(cx.debug_bounds("incoming-collapse-0").is_none());
        cx.simulate_click(collapsed.center(), Default::default());
        cx.run_until_parked();
        draw(&mut cx, window);
        let chevron = cx
            .debug_bounds("incoming-collapse-0")
            .expect("expanded row");
        assert!(cx.debug_bounds("incoming-0").is_none());
        cx.simulate_click(chevron.center(), Default::default());
        cx.run_until_parked();
        draw(&mut cx, window);
        assert!(cx.debug_bounds("incoming-0").is_some(), "collapsed again");
    }

    #[gpui_kit::test]
    fn background_compaction_start_stays_in_chat_after_footer_clears(cx: &mut TestAppContext) {
        let (_window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            let start = json!({"type":"extension_ui_request", "id":"s1", "method":"setStatus",
                "statusKey":"background-compaction", "statusText":"compacting context"});
            let clear = json!({"type":"extension_ui_request", "id":"s2", "method":"setStatus",
                "statusKey":"background-compaction"});
            chat.apply_rpc(
                json!({"type":"response", "command":"get_state", "success":true,
                "data":{"extensionStatuses":{"background-compaction":"compacting context"}}}),
                cx,
            );
            chat.apply_rpc(clear.clone(), cx);
            assert!(
                chat.main.rows().is_empty(),
                "attach did not witness a start"
            );
            chat.apply_rpc(start.clone(), cx);
            chat.apply_rpc(start, cx);
            assert_eq!(
                chat.footer.status_line().as_deref(),
                Some("compacting context")
            );
            chat.apply_rpc(clear, cx);
            assert_eq!(chat.footer.status_line(), None);
            let [crate::transcript::Row::Notice { text, error: false }] = chat.shown().rows()
            else {
                panic!(
                    "expected a single start notice, got {:?}",
                    chat.shown().rows()
                );
            };
            let time = text
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix("] Background compaction started"))
                .unwrap();
            chrono::NaiveTime::parse_from_str(time, "%H:%M:%S").unwrap();
        });
    }

    /// Like the TUI, an extension `notify` is a transcript line that scrolls
    /// away with the chat, not a card pinned above the prompt box.
    #[gpui_kit::test]
    fn an_extension_notification_is_a_transcript_line(cx: &mut TestAppContext) {
        let (_window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.apply_rpc(
                json!({"type": "extension_ui_request", "id": "n1", "method": "notify",
                    "message": "The Supervisor asked the user to answer: owner access",
                    "notifyType": "info"}),
                cx,
            );
            assert_eq!(
                chat.main.rows().last(),
                Some(&crate::transcript::Row::Notice {
                    text: "The Supervisor asked the user to answer: owner access".into(),
                    error: false
                })
            );
        });
    }

    #[gpui_kit::test]
    #[ignore = "requires a disposable running agent-server session and the local Pi server"]
    async fn live_session_menu_grants_and_revokes_remote_execution(cx: &mut TestAppContext) {
        use crate::remote_grants::{self, Change};
        use gpui_kit::VisualTestContext;

        let session_id = std::env::var("PI_DESKTOP_LIVE_GRANT_SESSION").expect(
            "set PI_DESKTOP_LIVE_GRANT_SESSION to a disposable running agent-server session",
        );
        assert!(
            !session_id.trim().is_empty(),
            "the session ID must not be empty"
        );
        let executor = cx.executor();
        executor.allow_parking(); // The stdio connection wakes GPUI from a real reader thread.
        let read_grant = || async {
            remote_grants::fetch_list(&executor)
                .await
                .expect("list grants on the real local Pi server")
                .change_for("agent-server", &session_id)
        };
        assert_eq!(
            read_grant().await,
            Change::Grant,
            "fixture starts without a grant"
        );

        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.hosts = live_grant_hosts(&session_id);
            chat.selected = None;
            cx.notify();
        });
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(800.)));

        let row = format!("session:1:{session_id}");
        for (label, next_action) in [
            ("Allow tools and sub-agents on aso", Change::Revoke),
            ("Revoke tools and sub-agents on aso", Change::Grant),
        ] {
            click_live_grant_item(&mut cx, window, &row, label).await;
            assert_eq!(read_grant().await, next_action, "after clicking {label:?}");
            println!(
                "{label}: local grant {}",
                if next_action == Change::Revoke {
                    "present"
                } else {
                    "absent"
                }
            );
        }
    }

    fn live_grant_hosts(session_id: &str) -> Hosts {
        use crate::server::{Host, SessionSummary, Status};

        let mut hosts = Hosts::new("agent-server", "aso");
        let mut local = Host::new("aso".into(), true);
        local.status = Status::Online;
        let mut remote = Host::new("agent-server".into(), false);
        remote.status = Status::Online;
        let session = json!({"sessionId": session_id, "name": "grant-menu-e2e", "cwd": "/tmp",
            "status": "running", "owner": "server", "runtimeInstanceId": "live-fixture"});
        remote
            .sessions
            .push(SessionSummary::from_value(&session).unwrap());
        hosts.list = vec![local, remote];
        hosts
    }

    async fn click_live_grant_item(
        cx: &mut gpui_kit::VisualTestContext,
        window: AnyWindowHandle,
        row: &str,
        label: &str,
    ) {
        use gpui_kit::component::WindowExt as _;
        use gpui_kit::test::{TestAppContextExt as _, TestQueryExt as _, TestWindowExt as _};
        use std::time::Duration;

        const UI_TIMEOUT: Duration = Duration::from_secs(12);
        cx.update(|window, cx| window.right_click(row.to_owned(), cx));
        cx.wait_for(window, UI_TIMEOUT, |window, _| {
            window.try_find_by_label(label).is_some()
        })
        .await;
        let (center, before) = cx.update(|window, cx| {
            (
                window.find_by_label(label).bounds().center(),
                window.notifications(cx),
            )
        });
        cx.simulate_click(center, Default::default());
        // The menu reports completion after the write RPC finishes. Read the
        // server separately so a failure notice cannot make the test pass.
        cx.wait_for(window, UI_TIMEOUT, |window, cx| {
            window
                .notifications(cx)
                .iter()
                .any(|notice| !before.contains(notice))
        })
        .await;
    }

    #[test]
    fn a_digit_picks_in_the_highlighted_or_first_unanswered_question() {
        use super::numbered_option;
        let counts = [3, 2];
        assert_eq!(
            numbered_option(&counts, &[false, false], None, 2),
            Some((0, 1))
        );
        assert_eq!(
            numbered_option(&counts, &[true, false], None, 2),
            Some((1, 1))
        );
        assert_eq!(
            numbered_option(&counts, &[true, false], Some((0, 0)), 3),
            Some((0, 2))
        );
        assert_eq!(numbered_option(&counts, &[true, false], None, 3), None);
        assert_eq!(
            numbered_option(&counts, &[true, true], None, 1),
            Some((0, 0))
        );
    }

    #[test]
    fn up_down_walk_every_question_option_and_wrap() {
        // Question 0 has two options, question 1 none (free text), question 2 one.
        let counts = [2, 0, 1];
        assert_eq!(step_option(&counts, None, true), Some((0, 0)));
        assert_eq!(step_option(&counts, None, false), Some((2, 0)));
        assert_eq!(step_option(&counts, Some((0, 0)), true), Some((0, 1)));
        assert_eq!(step_option(&counts, Some((0, 1)), true), Some((2, 0)));
        assert_eq!(step_option(&counts, Some((2, 0)), true), Some((0, 0)));
        assert_eq!(step_option(&counts, Some((0, 0)), false), Some((2, 0)));
        assert_eq!(step_option(&counts, Some((2, 0)), false), Some((0, 1)));
        assert_eq!(step_option(&counts, Some((0, 1)), false), Some((0, 0)));
        assert_eq!(step_option(&counts, Some((1, 0)), false), Some((2, 0)));
        assert_eq!(step_option(&[0], None, true), None);
    }
}
