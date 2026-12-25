//! The New session page, in place of the transcript as the Inbox is
//! (sidebar's New session button on a machine, Ctrl+N): the machine to
//! start on, a select where offline machines are disabled, and the project
//! directory, typed or picked from suggestions (`crate::new_session`).
//!
//! Type to filter the machine's projects or, for a path (`/…`, `~…`), to
//! see the folders that complete it, refreshed as you type (listed on this
//! computer's disk, or with `list_directory` on another machine). ↑/↓
//! highlight; Tab, or Enter on a highlighted folder, completes it with a
//! trailing `/`; a click picks. Enter otherwise, or Create, starts the
//! session: the page waits with a spinner and takes only Cancel until it
//! opens, or shows why it did not start. Esc or Cancel returns to the
//! previous view; a start keeps going, but its session then only appears in
//! the sidebar. A Cancel click
//! delivered after the page closes leaves the current view alone.

use std::time::Instant;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{IndexPath, Sizable as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use gpui_widgets::{Button, Palette, list_row};

use super::{ChatView, View};
use crate::new_session::{
    CwdError, Start, contract_home, default_machine, expand_home, waiting_text,
};
use crate::server::{Host, ProjectQuotaList};
use crate::theme::tokens;

mod completion;

#[cfg(all(test, unix))]
use completion::read_subdirs;
use completion::{DirectoryAction, DirectoryHighlight, Listing};

actions!(pi_new_session, [CompletePath]);

/// Deeper than gpui-kit's `Root`, whose Tab moves focus.
const NEW_SESSION_CONTEXT: &str = "PiNewSession";

/// How long the typed directory must stay the same before another machine
/// is asked to list it, so typing does not send a request per keystroke.
const REMOTE_LISTING_DELAY: std::time::Duration = std::time::Duration::from_millis(150);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "tab",
        CompletePath,
        Some(NEW_SESSION_CONTEXT),
    )]);
}

/// One machine in the select; one that is not online cannot be chosen.
#[derive(Clone, PartialEq)]
struct MachineChoice {
    ix: usize,
    title: SharedString,
    offline: bool,
}

impl SelectItem for MachineChoice {
    type Value = usize;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &usize {
        &self.ix
    }

    fn disabled(&self) -> bool {
        self.offline
    }
}

type MachineSelect = SelectState<Vec<MachineChoice>>;

pub(super) struct NewSessionPage {
    /// The machine whose New session button opened the page.
    clicked: Option<usize>,
    /// The chosen machine; none while no machine is online.
    host: Option<usize>,
    machines: Entity<MachineSelect>,
    /// The machines as the select lists them, to refresh it when one changes.
    choices: Vec<MachineChoice>,
    path: Entity<InputState>,
    /// The highlighted suggestion: the first while filtering projects, none
    /// while a path is typed until ↑/↓.
    highlight: Option<DirectoryHighlight>,
    listing: Option<Listing>,
    /// Why the last Create did not start a session.
    error: Option<String>,
    start: Start,
    /// The view to return to on Esc or Cancel.
    previous: Box<View>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

/// Every machine the hubs report; the hubs and machines that are not online say so.
fn machine_choices(hosts: &crate::server::Hosts) -> Vec<MachineChoice> {
    crate::server::shown_order(&hosts.list)
        .into_iter()
        .map(|ix| (ix, &hosts.list[ix]))
        .map(|(ix, host)| {
            let state = match &host.status {
                crate::server::Status::Online => "",
                crate::server::Status::Unknown => " · not connected",
                crate::server::Status::Offline(_) => " · offline",
            };
            let hub = if hosts.is_hub(ix) { " (hub)" } else { "" };
            MachineChoice {
                ix,
                title: format!("{}{hub}{state}", host.label).into(),
                offline: !host.is_online(),
            }
        })
        .collect()
}

impl ChatView {
    fn new_session_page(&self) -> Option<&NewSessionPage> {
        match &self.view {
            View::NewSession(page) => Some(page),
            _ => None,
        }
    }

    fn new_session_page_mut(&mut self) -> Option<&mut NewSessionPage> {
        match &mut self.view {
            View::NewSession(page) => Some(page),
            _ => None,
        }
    }

    pub(super) fn new_session_shown(&self) -> bool {
        self.new_session_page().is_some()
    }

    /// The user's own hub.
    fn hub_index(&self) -> Option<usize> {
        let hub = self.hosts.accounts[0].hub_host_id.as_deref()?;
        (self.hosts.list.iter()).position(|h| h.account == 0 && h.host_id == hub)
    }

    fn default_new_session_host(&self, clicked: Option<usize>) -> Option<usize> {
        default_machine(clicked, self.local_host(), self.hub_index(), |ix| {
            self.hosts.list.get(ix).is_some_and(Host::is_online)
        })
    }

    /// Machine `ix`'s home directory: this computer's `HOME`, else the one
    /// the hub reports (none from an older pi server).
    fn machine_home(&self, ix: usize) -> Option<String> {
        let host = &self.hosts.list[ix];
        match host.local {
            true => std::env::var("HOME").ok(),
            false => host.home.clone(),
        }
        .filter(|home| !home.is_empty())
    }

    /// Machine `ix`'s projects: `~/claude` on this computer (the default),
    /// then the directories of its sessions in first-seen order.
    fn machine_projects(&self, ix: usize, home: Option<&str>) -> Vec<String> {
        let host = &self.hosts.list[ix];
        let default = home
            .filter(|_| host.local)
            .map(|home| format!("{}/claude", home.trim_end_matches('/')));
        let mut seen = std::collections::HashSet::new();
        default
            .as_deref()
            .into_iter()
            .chain(host.sessions.iter().map(|session| session.cwd.as_str()))
            .filter(|&dir| !dir.is_empty() && seen.insert(dir))
            .map(str::to_owned)
            .collect()
    }

    /// Open the page on the machine whose button was clicked (`clicked`),
    /// else this computer, else the hub. When shown already, a click switches its machine.
    pub(super) fn open_new_session_page(
        &mut self,
        clicked: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.new_session_shown() {
            if let Some(ix) = clicked {
                self.choose_machine(ix, window, cx);
            }
            if let Some(page) = self.new_session_page() {
                page.path.update(cx, |input, cx| input.focus(window, cx));
            }
            return;
        }
        let host = self.default_new_session_host(clicked);
        let choices = machine_choices(&self.hosts);
        // The select counts rows in shown order, not machine indices.
        let selected = host
            .and_then(|ix| choices.iter().position(|c| c.ix == ix))
            .map(IndexPath::new);
        let items = choices.clone();
        let machines = cx.new(|cx| MachineSelect::new(items, selected, window, cx));
        let path =
            cx.new(|cx| InputState::new(window, cx).placeholder("Type a path or pick a project"));
        let subscriptions = vec![
            cx.subscribe_in(
                &machines,
                window,
                |this, _, event: &SelectEvent<Vec<MachineChoice>>, window, cx| {
                    if let SelectEvent::Confirm(Some(ix)) = event {
                        this.choose_machine(*ix, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &path,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.path_changed(cx),
                    InputEvent::PressEnter { .. } => {
                        this.submit_directory(DirectoryAction::Enter, window, cx)
                    }
                    _ => {}
                },
            ),
        ];
        path.update(cx, |input, cx| input.focus(window, cx));
        self.picker = None;
        let previous = std::mem::replace(&mut self.view, View::Transcript);
        self.view = View::NewSession(Box::new(NewSessionPage {
            clicked,
            host,
            machines,
            choices,
            path,
            highlight: Some(DirectoryHighlight::First),
            listing: None,
            error: None,
            start: Start::Idle,
            previous: Box::new(previous),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }));
        self.refresh_session_projects(cx);
        self.path_changed(cx);
    }

    fn refresh_session_projects(&mut self, cx: &mut Context<Self>) {
        if let Some(ix) = self.new_session_page().and_then(|page| page.host)
            && self.hosts.list[ix].is_online()
        {
            self.refresh_quotas(ix, cx);
        }
    }

    /// Esc or Cancel: back to the view the page replaced.
    pub(super) fn close_new_session_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_new_session_start();
        let Some(page) = self.new_session_page_mut() else {
            return;
        };
        self.view = std::mem::replace(&mut *page.previous, View::Transcript);
        if !self.focus_sessions_filter(window, cx) && !self.focus_dialog(window, cx) {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    /// The session the page waits for, if any, must not open once it starts.
    pub(super) fn leave_new_session_start(&mut self) {
        if let Some(host) = self.new_session_start_host() {
            self.hosts.leave_new_starts(host);
        }
    }

    /// Whether the page waits for its session to start: it takes no input but Cancel.
    fn new_session_starting(&self) -> bool {
        self.new_session_page()
            .is_some_and(|page| page.start.is_waiting())
    }

    /// The page's start on machine `host` failed, or cannot answer any more:
    /// show `error` with the inputs enabled again. False when the page does
    /// not wait on `host`.
    pub(super) fn end_new_session_start(
        &mut self,
        host: usize,
        error: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(page) = self.new_session_page_mut() else {
            return false;
        };
        if !page.start.end_on(host) {
            return false;
        }
        page.error = Some(error);
        cx.notify();
        true
    }

    /// The machine the page waits on, if it does.
    pub(super) fn new_session_start_host(&self) -> Option<usize> {
        match self.new_session_page()?.start {
            Start::Waiting { host, .. } => Some(host),
            Start::Idle => None,
        }
    }

    fn choose_machine(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_session_starting() || !self.hosts.list.get(ix).is_some_and(Host::is_online) {
            return;
        }
        let Some(page) = self.new_session_page_mut() else {
            return;
        };
        page.host = Some(ix);
        page.error = None;
        page.machines
            .update(cx, |select, cx| select.set_selected_value(&ix, window, cx));
        page.path.update(cx, |input, cx| input.focus(window, cx));
        self.refresh_session_projects(cx);
        self.path_changed(cx);
    }

    /// Keep the select in step with the hub's machines; choose one once a
    /// machine comes online while none is chosen.
    pub(super) fn sync_new_session_machines(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.new_session_page() else {
            return;
        };
        let choices = machine_choices(&self.hosts);
        if choices == page.choices {
            return;
        }
        let host = page
            .host
            .or_else(|| self.default_new_session_host(page.clicked));
        let Some(page) = self.new_session_page_mut() else {
            return;
        };
        page.choices = choices.clone();
        let changed = page.host != host;
        page.host = host;
        page.machines.update(cx, |select, cx| {
            select.set_items(choices, window, cx);
            if let Some(ix) = host {
                select.set_selected_value(&ix, window, cx);
            }
        });
        if changed {
            self.refresh_session_projects(cx);
            self.path_changed(cx);
        }
    }

    fn start_in_directory(
        &mut self,
        ix: usize,
        directory: Result<String, CwdError>,
        cx: &mut Context<Self>,
    ) {
        let cwd = match directory {
            Ok(cwd) => cwd,
            Err(CwdError::Empty) => {
                self.set_new_session_error("Type a path or pick a project.".to_owned(), cx);
                return;
            }
            Err(CwdError::UnknownHome) => {
                let error = unknown_home(&self.hosts.list[ix].host_id);
                self.set_new_session_error(error, cx);
                return;
            }
        };
        self.session.pending_command = None;
        let result = self.hosts.start_session(ix, &cwd, None);
        self.track_session_start(ix, result, cx);
    }

    fn start_in_project(&mut self, ix: usize, id: &str, cx: &mut Context<Self>) {
        let Some(page) = self.new_session_page() else {
            return;
        };
        if page.host != Some(ix) || page.start.is_waiting() {
            return;
        }
        self.session.pending_command = None;
        let result = self.hosts.start_project_session(ix, id);
        self.track_session_start(ix, result, cx);
    }

    fn track_session_start(
        &mut self,
        ix: usize,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => {
                if let Some(page) = self.new_session_page_mut() {
                    page.start = Start::Waiting {
                        host: ix,
                        since: Instant::now(),
                    };
                    page.error = None;
                }
                self.flush(cx);
                cx.notify();
            }
            Err(error) => self.set_new_session_error(error, cx),
        }
    }

    fn set_new_session_error(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(page) = self.new_session_page_mut() {
            page.error = Some(error);
            cx.notify();
        }
    }

    fn managed_project_starts(&self, ix: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let host = &self.hosts.list[ix];
        if !self.hosts.is_hub(ix) || !host.is_online() {
            return None;
        }
        let label = div().text_xs().text_color(tokens::muted_text(cx));
        let projects = match &host.quotas {
            ProjectQuotaList::Loading => {
                return Some(label.child("Loading managed projects…").into_any_element());
            }
            ProjectQuotaList::Unavailable => {
                return Some(
                    label
                        .child("Managed projects unavailable")
                        .into_any_element(),
                );
            }
            ProjectQuotaList::Available(projects) if projects.is_empty() => return None,
            ProjectQuotaList::Available(projects) => projects,
        };
        let buttons = projects.iter().map(|project| {
            let id = project.project_id.clone();
            Button::new(SharedString::from(format!("start-project-{ix}-{id}")))
                .debug_selector(|| format!("start-project-{ix}-{id}"))
                .small()
                .label(format!("Start in {id}"))
                .disabled(self.new_session_starting())
                .on_click(cx.listener(move |this, _, _, cx| this.start_in_project(ix, &id, cx)))
        });
        Some(
            v_flex()
                .gap_1()
                .child(label.child("Managed projects · default checkout"))
                .child(
                    h_flex()
                        .id("managed-projects")
                        .flex_wrap()
                        .gap_1()
                        .max_h(rems(7.))
                        .overflow_y_scroll()
                        .children(buttons),
                )
                .into_any_element(),
        )
    }

    /// The page in place of the transcript.
    pub(super) fn render_new_session_page(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = self.new_session_page()?;
        let (found, home) = self.new_session_suggestions(cx);
        let typed = page.path.read(cx).value().to_string();
        let machine = page.host.map(|ix| &self.hosts.list[ix]);
        let starting = page.start.is_waiting();
        let can_create = machine.is_some_and(Host::is_online) && !starting;
        // `~/…` cannot start where the home directory is unknown: say so as it is typed.
        let note = self.new_session_note(page, machine, &typed, home.as_deref());
        let muted = tokens::muted_text(cx);
        let label = |text: &'static str| {
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(text)
        };
        let highlight = page.highlighted_index(&found);
        let host = page.host;
        let rows = found.iter().enumerate().map(|(ix, path)| {
            Self::render_directory_row(host, path, home.as_deref(), highlight == Some(ix), cx)
        });
        let status = match page.start {
            Start::Waiting { host, since } => h_flex()
                .gap_2()
                .text_sm()
                .text_color(muted)
                .child(Spinner::new().small().color(muted))
                .child(waiting_text(
                    &self.hosts.list[host].host_id,
                    since.elapsed().as_secs(),
                )),
            Start::Idle => h_flex()
                .text_xs()
                .text_color(muted)
                .child("↑↓ move  ·  Tab complete  ·  Enter create  ·  Esc cancel"),
        };
        let form = v_flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("New session"),
            )
            .child(
                v_flex().gap_1().child(label("Machine")).child(
                    Select::new(&page.machines)
                        .accessibility_label("Machine")
                        .small()
                        .disabled(starting)
                        .placeholder("No machine online"),
                ),
            )
            .children(host.and_then(|ix| self.managed_project_starts(ix, cx)))
            .child(
                v_flex()
                    .gap_1()
                    .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if this.on_new_session_key(&event.keystroke, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .child(label("Directory"))
                    .child(super::field::field(
                        Input::new(&page.path).small().disabled(starting),
                        &page.path,
                        cx,
                    )),
            )
            .children(note.map(|note| {
                div()
                    .debug_selector(|| format!("new-session-note-{note}"))
                    .text_xs()
                    .text_color(tokens::error(cx))
                    .child(note)
            }))
            .child(
                div()
                    .id("new-session-dirs")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&page.scroll)
                    .flex()
                    .flex_col()
                    .children(rows),
            )
            .child(
                h_flex()
                    .pb_3()
                    .gap_2()
                    .justify_between()
                    .child(status)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("new-session-cancel")
                                    .debug_selector(|| "new-session-cancel".into())
                                    .label("Cancel")
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_new_session_page(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("new-session-create")
                                    .label("Create")
                                    .primary()
                                    .small()
                                    .disabled(!can_create)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_directory(DirectoryAction::Create, window, cx)
                                    })),
                            ),
                    ),
            );
        Some(
            div()
                .id("new-session-page")
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .px_5()
                .pt_4()
                .key_context(NEW_SESSION_CONTEXT)
                .on_action(cx.listener(|this, _: &CompletePath, window, cx| {
                    this.submit_directory(DirectoryAction::Tab, window, cx)
                }))
                // Full height: the fields stay at the top and the buttons at the
                // bottom whatever the number of suggestions.
                .child(super::rows::full_height_column(form))
                .into_any_element(),
        )
    }
    fn new_session_note(
        &self,
        page: &NewSessionPage,
        machine: Option<&Host>,
        typed: &str,
        home: Option<&str>,
    ) -> Option<String> {
        if let Some(error) = &page.error {
            return Some(error.clone());
        }
        match (machine, expand_home(typed.trim(), home)) {
            (Some(host), None) => Some(unknown_home(&host.host_id)),
            _ => self
                .hosts
                .require_hub(machine.map_or(0, |host| host.account))
                .err(),
        }
    }

    fn render_directory_row(
        host: Option<usize>,
        path: &str,
        home: Option<&str>,
        selected: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let shown = contract_home(path, home);
        let clicked = shown.clone();
        let id = SharedString::from(format!("new-session-dir-{host:?}-{path}"));
        list_row(id, &Palette::of(cx), shown.clone(), selected)
            .debug_selector(|| format!("new-session-dir-{path}"))
            .flex_none()
            .px_3()
            .py_1()
            .text_sm()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pick_directory(host, clicked.clone(), window, cx);
            }))
            .child(div().min_w_0().truncate().child(shown))
    }
}

/// Why `~/…` cannot start a session on `machine`.
fn unknown_home(machine: &str) -> String {
    format!(
        "The home directory for {machine} is unknown. Type the full path, or ~ alone to start in its home."
    )
}

#[cfg(test)]
mod tests;
