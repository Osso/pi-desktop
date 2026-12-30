//! The chat window: agents sidebar, transcript scroller over a composer.

mod access_requests;
mod agents;
mod attach;
mod broker;
mod builtins;
mod child_background;
mod composer;
mod composer_card;
mod dialog;
mod diffview;
mod email_link;
mod field;
mod footer;
mod header;
mod hosts;
mod image_view;
mod inbox;
mod keys;
mod link_menu;
mod linked_file;
pub(super) mod login_callback;
mod logins;
mod message_rollback;
mod move_session;
pub mod new_session;
mod parent_background;
mod paste;
mod pdf;
pub mod picker;
mod question_pictures;
mod questions_panel;
mod quotas;
mod render;
mod reply_speeds;
pub(crate) mod restart;
mod row_menu;
mod rows;
mod rpc;
mod scroll;
pub mod sessions_view;
mod settings;
pub(crate) mod shortcuts;
mod sidebar;
#[cfg(test)]
mod submission_tests;
mod subscriptions;
mod summary_edit;
mod tasks;
mod temp_file;
mod tools;
mod unsent_answers;
mod update;
mod workflows;

use questions_panel::QuestionsPanel;
use quotas::ProjectQuotas as QuotaState;

use crate::theme::tokens;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::Button;
use serde_json::{Value, json};

use crate::agents::Agents;
use crate::questions::QuestionsForm;
use crate::server::Hosts;
use crate::transcript::{Row, Splice, ThinkingTime, ToolStatus, Transcript};

const MANUAL_DETACH_PREFIX: &str = "manual-detach-";

/// What the main body shows, one at a time; only its sidebar entry is
/// highlighted. Settings replaces the whole chat window.
enum View {
    Transcript,
    Walkthrough(Entity<tasks::Walkthrough>),
    Settings,
    AccessRequests,
    Logins,
    ProjectQuotas,
    Subscriptions(subscriptions::Timeline),
    ProjectMove(Box<quotas::ProjectMovePage>),
    /// The inbox, with the question or idle session whose panel is open.
    Inbox {
        open: Option<InboxOpen>,
    },
    /// Ctrl+L's list of every session.
    Sessions(sessions_view::SessionsView),
    /// The New session page (Ctrl+N, a machine's New session button).
    NewSession(Box<new_session::NewSessionPage>),
}

/// An inbox entry, with its machine index and id. A question's form and an
/// idle session's last reply and broker prompts open in the inbox.
/// Only an extension password prompt opens its session instead.
#[derive(Clone, Debug, PartialEq)]
enum InboxOpen {
    Secret(usize, String, String),
    Question(usize, String),
    Session(usize, String),
}

/// How often the window checks that the local server still answers.
const LOCAL_SERVER_POLL: std::time::Duration = std::time::Duration::from_secs(10);
const UI_TICK: std::time::Duration = std::time::Duration::from_secs(1);

pub struct ChatView {
    /// The hub connection's state and the machines it reports: status,
    /// sessions and questions.
    hosts: Hosts,
    update_offer: update::UpdateOfferState,
    local_server_error: Option<String>,
    access_request_error: Option<String>,
    session_action_errors: Vec<String>,
    logins: logins::Logins,
    quotas: QuotaState,
    /// The sidebar's project images (see [`crate::project_icons`]).
    project_icons: crate::project_icons::ProjectIcons,
    /// Web pages of projects, for the header.
    project_links: crate::project_links::ProjectLinks,
    /// The machines and projects whose fold the user flipped in the
    /// sessions list (offline machines start folded).
    toggled_groups: std::collections::HashSet<sessions_view::Group>,
    /// The hub transport.
    /// One hub transport per account, as [`Hosts::accounts`].
    links: Vec<hosts::Link>,
    session: hosts::OpenSessionState,
    reply_speeds: reply_speeds::ReplySpeeds,
    /// `--session <machine>:<id>`, opened once its machine lists it.
    open_on_start: Option<(String, String)>,
    restart: restart::WindowState,
    agents: Agents,
    agent_sync: agents::AgentSyncState,
    /// What the main body shows.
    view: View,
    inbox_cursor: Option<InboxOpen>,
    broker: Option<broker::BrokerPanel>,
    inbox_scroll: ScrollHandle,
    settings: settings::Settings,
    composer: composer::ComposerState,
    rollback_state: message_rollback::RollbackState,
    workflow_display: workflows::WorkflowDisplay,
    summary: summary_edit::SummaryState,
    row_display: rows::TranscriptRowDisplay,
    /// Ctrl+Shift+B hides the sidebar.
    sidebar: sidebar::SidebarState,
    /// The right-side diff panel (header toggle).
    diff: diffview::DiffPanel,
    tasks: tasks::Tasks,
    /// Dismissed question IDs by storage machine. They remain in the Inbox.
    closed_questions: std::collections::HashMap<usize, std::collections::HashSet<String>>,
    /// Form for the transcript's active `ask_questions` request.
    questions: Option<QuestionsPanel>,
    /// Answers on their way, by machine and request ID, in case it refuses them.
    sent_answers: std::collections::HashMap<(usize, String), unsent_answers::UnsentAnswer>,
    scroller: Entity<MessageScrollerState>,
    input: Entity<TextareaState>,
    /// Model or session picker.
    picker: Option<picker::PickerState>,
    image_viewer: image_view::ImageViewer,
    hovered_link: Option<link_menu::HoveredLink>,
    /// Keep downloaded PDFs available to the external viewer until Desktop closes.
    pdf_copies: Vec<tempfile::TempPath>,
    /// Keeps the window's shortcuts working while no composer is shown.
    root_focus: FocusHandle,
    render_tick: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

fn review_counting_down(row: &Row, now: i64) -> bool {
    matches!(row, Row::Supervisor { review_at: Some(at), .. } if *at > now)
}

/// Use the scheduling time to include the review's last update at expiry.
fn timer_row_updates(rows: &[Row], scheduled_at: i64) -> Vec<Splice> {
    rows.iter()
        .enumerate()
        .filter(|(_, row)| match row {
            Row::Tool(tool) => tool.status == ToolStatus::Running,
            Row::Thinking(_, ThinkingTime::Running { .. }, _) => true,
            _ => review_counting_down(row, scheduled_at),
        })
        .map(|(ix, _)| Splice {
            range: ix..ix + 1,
            count: 1,
        })
        .collect()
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
                let pi = crate::remote_grants::find_local_pi();
                let direct = crate::hub::direct_link(&hubs, &hostname, &pi);
                if let Some(link) = &direct {
                    view.hosts.add_direct(&link.name);
                }
                view.links = (hubs.into_iter().chain(direct))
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
        view.load_dismissed_sessions();
        if let Some(dir) = crate::hub::config_dir() {
            view.reply_speeds = reply_speeds::ReplySpeeds::load(dir.join("reply-speeds"));
        }
        view
    }

    /// The local server is independent of the account hubs. In particular, a
    /// missing local install must not prevent a remote-only user from working.
    /// `ensure` runs once; `probe` then follows the server while the window is
    /// open, because it can start late or restart (boot, resume, update).
    pub fn watch_local_server(
        &self,
        ensure: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
        probe: fn() -> anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let mut check = executor.spawn(async move { ensure() });
            loop {
                let result = check.await;
                let shown = view.update(cx, |view, cx| view.local_server_checked(result, cx));
                if shown.is_err() {
                    return;
                }
                executor.timer(LOCAL_SERVER_POLL).await;
                check = executor.spawn(async move { probe() });
            }
        })
        .detach();
    }

    /// Keep the first reason of an outage: the launch check explains it best.
    fn local_server_checked(&mut self, result: anyhow::Result<()>, cx: &mut Context<Self>) {
        match result {
            Ok(()) if self.local_server_error.take().is_some() => {
                log::info!("local server available again");
                self.reconnect_direct_link(cx);
            }
            Err(error) if self.local_server_error.is_none() => {
                log::warn!("local server unavailable: {error:#}");
                self.local_server_error = Some(format!("{error:#}"));
            }
            _ => return,
        }
        cx.notify();
    }

    /// The window before the hub connection starts.
    fn without_hub(
        open: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Transcript splices always precede the final row of conversation controls.
        let scroller =
            cx.new(|cx| MessageScrollerState::new(1, cx).with_alignment(ListAlignment::Bottom));
        let (input, subscription) = Self::create_prompt_input(window, cx);
        let mut view = Self::from_input_and_scroller(open, input, scroller, subscription, cx);
        view.session_action_errors
            .extend(shortcuts::take_load_error(cx));
        // The prompt box's own Up/Down/Tab bindings run before key listeners:
        // the suggestion keys are taken ahead of them here, and so are keys
        // that would reach no view (see `on_stray_focus_key`).
        let this = cx.entity().downgrade();
        view._subscriptions
            .push(cx.intercept_keystrokes(move |event, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if matches!(this.view, View::Settings) {
                        return;
                    }
                    if !this.image_viewer.is_open()
                        && (this.on_stray_focus_key(&event.keystroke, window, cx)
                            || this.on_suggestion_key(&event.keystroke, window, cx))
                    {
                        cx.stop_propagation();
                    }
                });
            }));
        view
    }

    fn create_prompt_input(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextareaState>, Subscription) {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 12)
                .submit_on_enter(true)
                .placeholder("Ask anything, or / for commands")
        });
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.composer.suggestion = None;
                cx.notify();
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        (input, subscription)
    }

    fn from_input_and_scroller(
        open: Option<(String, String)>,
        input: Entity<TextareaState>,
        scroller: Entity<MessageScrollerState>,
        subscription: Subscription,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            hosts: Hosts::new("", ""),
            update_offer: Default::default(),
            local_server_error: None,
            access_request_error: None,
            session_action_errors: Vec::new(),
            logins: Default::default(),
            quotas: Default::default(),
            project_icons: crate::project_icons::ProjectIcons::load(),
            project_links: crate::project_links::ProjectLinks::load(),
            toggled_groups: Default::default(),
            links: vec![hosts::Link::default()],
            session: Default::default(),
            reply_speeds: Default::default(),
            open_on_start: open,
            restart: Default::default(),
            root_focus: cx.focus_handle(),
            composer: Default::default(),
            agents: Agents::default(),
            agent_sync: Default::default(),
            view: View::Transcript,
            inbox_cursor: None,
            broker: None,
            inbox_scroll: ScrollHandle::new(),
            settings: Default::default(),
            rollback_state: Default::default(),
            workflow_display: Default::default(),
            summary: Default::default(),
            row_display: Default::default(),
            sidebar: Default::default(),
            diff: Default::default(),
            tasks: Default::default(),
            closed_questions: Default::default(),
            sent_answers: Default::default(),
            questions: None,
            scroller,
            input,
            picker: None,
            image_viewer: image_view::ImageViewer::new(cx),
            hovered_link: None,
            pdf_copies: Vec::new(),
            render_tick: None,
            _subscriptions: vec![subscription],
        }
    }

    /// Render decides whether to request another tick after this one.
    fn schedule_tick(&mut self, scheduled_at: i64, cx: &mut Context<Self>) {
        if self.render_tick.is_some() {
            return;
        }
        self.render_tick = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UI_TICK).await;
            let _ = this.update(cx, |this, cx| {
                this.render_tick = None;
                if this.transcript_shown() {
                    let splices = timer_row_updates(this.shown().rows(), scheduled_at);
                    this.refresh_rows(splices, cx);
                }
                cx.notify();
            });
        }));
    }

    fn transcript_shown(&self) -> bool {
        let loading_main = self.session.loading && self.session.child.is_none();
        !self.body_view() && !loading_main
    }

    fn transcript_needs_tick(&self, now: i64) -> bool {
        self.transcript_shown()
            && (self.working_status().is_some()
                || self
                    .shown()
                    .rows()
                    .iter()
                    .rev()
                    .any(|row| review_counting_down(row, now)))
    }

    fn shown(&self) -> &Transcript {
        self.session
            .child
            .as_ref()
            .map_or(&self.session.main, |child| &child.transcript)
    }

    fn shown_mut(&mut self) -> &mut Transcript {
        match self.session.child.as_mut() {
            Some(child) => &mut child.transcript,
            None => &mut self.session.main,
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
            let shown = self
                .session
                .child
                .as_ref()
                .map_or(&self.session.main, |c| &c.transcript);
            let rows = &shown.rows()[range.start..range.start + count];
            let mut old = self
                .row_display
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
            self.row_display
                .markdown
                .splice(range.start..range.start, new);
            self.refresh_row_layout(range, count, cx);
        }
    }

    fn refresh_row_layout(
        &self,
        range: std::ops::Range<usize>,
        count: usize,
        cx: &mut Context<Self>,
    ) {
        self.row_display.row_heights.forget_changed(&range, count);
        self.scroller.update(cx, |scroller, cx| {
            scroll::update_list_rows(scroller, range, count, cx)
        });
    }

    fn composer_recipient_available(&self) -> bool {
        self.session.child.is_none() || self.shown_agent().is_some_and(|agent| agent.is_active())
    }

    fn queue_on_enter(&self) -> bool {
        self.composer.enter_queues && self.session.main.is_running() && self.session.child.is_none()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submit_summary_edit(cx)
            || self.composer_pending()
            || !self.composer_recipient_available()
        {
            return;
        }
        if self.wait_for_email(false, cx) {
            return;
        }
        let typed = self.input.read(cx).value().trim().to_owned();
        if self.submit_handled_early(&typed, window, cx) {
            return;
        }
        if self.wake_to_submit(cx) {
            return;
        }
        self.clear_submitted_draft(window, cx);
        if !self.run_submitted_command(&typed, cx) {
            self.submit_prompt(typed, cx);
        }
    }

    fn submit_handled_early(
        &mut self,
        typed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if matches!(typed, "/login" | "/logout") && self.composer.files.is_empty() {
            self.clear_submitted_draft(window, cx);
            self.run_builtin(typed, cx);
            return true;
        }
        if (typed.is_empty() && self.composer.files.is_empty()) || self.complete_command(window, cx)
        {
            return true;
        }
        if self.queue_on_enter() {
            self.submit_follow_up(window, cx);
            return true;
        }
        false
    }

    fn run_submitted_command(&mut self, typed: &str, cx: &mut Context<Self>) -> bool {
        // From an idle session's inbox panel, a command's output shows in
        // the transcript; a prompt goes back to the inbox list.
        let from_inbox = self.inbox_session().is_some();
        if self.composer.files.is_empty() && self.run_builtin(typed, cx) {
            self.leave_inbox_panel(from_inbox, View::Transcript);
            return true;
        }
        if self.session.child.is_some() || !self.composer.files.is_empty() {
            return false;
        }
        let Some(command) = typed.strip_prefix('!') else {
            return false;
        };
        self.run_shell(command, cx);
        self.leave_inbox_panel(from_inbox, View::Transcript);
        true
    }

    fn submit_prompt(&mut self, typed: String, cx: &mut Context<Self>) {
        self.leave_inbox_panel(self.inbox_session().is_some(), View::Inbox { open: None });
        let files = std::mem::take(&mut self.composer.files);
        self.submit_message(
            attach::WaitingSend {
                agent: self.session.child.as_ref().map(|c| c.id.clone()),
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

    /// Benchmark setup: follow the tail and, for streaming, start a run and
    /// open an assistant message, as a live turn does.
    pub fn bench_prepare(&mut self, mode: crate::bench::Mode, cx: &mut Context<Self>) {
        if mode == crate::bench::Mode::Stream {
            self.session.main.apply(&json!({"type": "agent_start"}));
            let splices = self.session.main.apply(&json!({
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
        self.session.bench_text.push_str(chunk);
        let splices = self.session.main.apply(&json!({
            "type": "message_update",
            "message": {"role": "assistant", "content": [{"type": "text", "text": self.session.bench_text}]},
        }));
        self.sync_rows(splices, cx);
        cx.notify();
    }

    pub fn bench_row_count(&self) -> usize {
        self.session.main.rows().len()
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
            InboxOpen::Session(..) | InboxOpen::Secret(..) => None,
        }
    }

    /// The idle session opened from the inbox, once it is the open session.
    fn inbox_session(&self) -> Option<&hosts::Selected> {
        let InboxOpen::Session(host, id) = self.inbox_entry()? else {
            return None;
        };
        self.session
            .selected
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

    /// A full-height page is shown in place of the transcript.
    fn body_view(&self) -> bool {
        matches!(
            self.view,
            View::Inbox { .. }
                | View::Walkthrough(_)
                | View::Settings
                | View::AccessRequests
                | View::Logins
                | View::ProjectQuotas
                | View::Subscriptions(_)
                | View::ProjectMove(_)
                | View::Sessions(_)
                | View::NewSession(_)
        )
    }

    /// Clear the Inbox selection when its question closes or leaves user
    /// review, or its session's worker is gone.
    /// True when the open entry is gone from the Inbox.
    fn clear_stale_inbox_selection(&mut self) -> bool {
        let View::Inbox { open } = &mut self.view else {
            return false;
        };
        let current = match open {
            Some(InboxOpen::Question(host, id)) => self
                .hosts
                .question(*host, id)
                .is_some_and(|q| self.hosts.list[*host].is_for_user(q)),
            Some(InboxOpen::Session(host, id)) => self.hosts.list[*host]
                .session(id)
                .is_some_and(|s| s.is_live()),
            Some(InboxOpen::Secret(host, session, id)) => self.hosts.list[*host]
                .secret_prompts
                .iter()
                .any(|p| p.session_id == *session && p.dialog_id == *id && p.broker.is_some()),
            None => true,
        };
        if !current {
            *open = None;
        }
        !current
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
    let id = SharedString::from(id);
    let markdown = TextView::markdown(id.clone(), text.into_owned()).selectable(true);
    let markdown = link_menu::track_hovered_link(markdown, id.into(), view);
    image_view::with_image_links(markdown, view, origin.clone())
}

/// A size designed in px at the 16 px base text, as rems, so it scales with
/// the text size (the rem size follows it, see `render`).
fn rpx(px: f32) -> Rems {
    rems(px / 16.)
}

#[cfg(test)]
mod tests;
