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
//! session: the page waits with a spinner and takes no input until it
//! opens, or shows why it did not start. Esc or Cancel returns to the
//! previous view (a start keeps going and opens the session). A Cancel click
//! delivered after the page closes leaves the current view alone.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IndexPath, Sizable as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{ChatView, View};
use crate::new_session::{
    CwdError, Start, contract_home, cwd_to_start, default_machine, expand_home, is_path,
    listing_dir, suggestions, without_trailing_slashes,
};
use crate::server::Host;
use crate::theme::tokens;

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

/// The directory being completed on machine `host` and its subdirectories'
/// names (empty until another machine answers).
struct Listing {
    host: usize,
    dir: String,
    names: Vec<String>,
    // Dropping the listing cancels a remote request that is still waiting to be sent.
    _delay: Option<Task<()>>,
}

impl Listing {
    fn matches(&self, host: usize, dir: &str) -> bool {
        self.host == host && self.dir == dir
    }

    /// Read local names now. Wait for typing to settle before asking a remote machine.
    fn new(host: usize, dir: String, local: bool, cx: &mut Context<ChatView>) -> Self {
        let (names, delay) = if local {
            (read_subdirs(&dir), None)
        } else {
            let path = dir.clone();
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REMOTE_LISTING_DELAY).await;
                let _ = this.update(cx, |this, cx| this.request_listing(host, &path, cx));
            });
            (Vec::new(), Some(task))
        };
        Self {
            host,
            dir,
            names,
            _delay: delay,
        }
    }
}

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

enum DirectoryAction {
    Tab,
    Enter,
    Create,
}

enum DirectoryHighlight {
    First,
    Chosen { index: usize, path: String },
}

impl NewSessionPage {
    fn highlighted_index(&self, found: &[String]) -> Option<usize> {
        let last = found.len().checked_sub(1)?;
        Some(match self.highlight.as_ref()? {
            DirectoryHighlight::First => 0,
            DirectoryHighlight::Chosen { index, path } => found
                .iter()
                .position(|p| p == path)
                .unwrap_or((*index).min(last)),
        })
    }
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

/// The names of the subdirectories of `dir` on this computer; none when it
/// cannot be read (a partly typed path).
fn read_subdirs(dir: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            // Skip ordinary files without a path lookup. Check directories and link targets
            // by path so entries that cannot be reached are still omitted.
            let Ok(kind) = entry.file_type() else {
                return false;
            };
            (kind.is_dir() || kind.is_symlink()) && entry.path().is_dir()
        })
        .filter_map(|entry| entry.file_name().into_string().ok())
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
        self.path_changed(cx);
    }

    /// Esc or Cancel: back to the view the page replaced.
    pub(super) fn close_new_session_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.new_session_page_mut() else {
            return;
        };
        self.view = std::mem::replace(&mut *page.previous, View::Transcript);
        if !self.focus_sessions_filter(window, cx) && !self.focus_dialog(window, cx) {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    /// Whether the page waits for its session to start: it takes no input.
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
            Start::Waiting(host) => Some(host),
            Start::Idle => None,
        }
    }

    fn choose_machine(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_session_starting() {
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
            self.path_changed(cx);
        }
    }

    fn path_changed(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.new_session_page_mut() else {
            return;
        };
        let value = page.path.read(cx).value();
        page.highlight = (!is_path(value.trim_start())).then_some(DirectoryHighlight::First);
        page.error = None;
        self.sync_directory_listing(cx);
        cx.notify();
    }

    /// Keep local listings available offline; remote listings require an online machine.
    pub(super) fn sync_directory_listing(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.new_session_page() else {
            return;
        };
        let value = page.path.read(cx).value();
        let typed = value.trim_start();
        let wanted = page.host.and_then(|ix| {
            let host = &self.hosts.list[ix];
            if !host.local && !host.is_online() {
                return None;
            }
            let home = self.machine_home(ix);
            listing_dir(typed, home.as_deref()).map(|dir| (ix, dir))
        });
        let current = page.listing.as_ref().map(|l| (l.host, &l.dir));
        if current == wanted.as_ref().map(|(ix, dir)| (*ix, dir)) {
            return;
        }
        let listing = wanted.map(|(ix, dir)| Listing::new(ix, dir, self.hosts.list[ix].local, cx));
        if let Some(page) = self.new_session_page_mut() {
            page.listing = listing;
        }
    }

    fn request_listing(&mut self, ix: usize, dir: &str, cx: &mut Context<Self>) {
        let listing = self
            .new_session_page()
            .and_then(|page| page.listing.as_ref());
        if !listing.is_some_and(|listing| listing.matches(ix, dir)) {
            return;
        }
        match self.hosts.list_directory(ix, dir) {
            Ok(()) => self.flush(cx),
            Err(error) => log::warn!("list_directory {dir}: {error}"),
        }
    }

    /// The subdirectories of `dir` on machine `ix`; a reply for a directory
    /// or machine the page no longer completes is stale and dropped.
    pub(super) fn directory_listed(
        &mut self,
        ix: usize,
        dir: &str,
        names: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(listing) = self
            .new_session_page_mut()
            .and_then(|page| page.listing.as_mut())
            .filter(|listing| listing.matches(ix, dir))
        {
            listing.names = names;
            cx.notify();
        }
    }

    /// The suggested directories (full paths) and the chosen machine's home.
    fn new_session_suggestions(&self, cx: &App) -> (Vec<String>, Option<String>) {
        let Some(page) = self.new_session_page() else {
            return (Vec::new(), None);
        };
        let Some(ix) = page.host else {
            return (Vec::new(), None);
        };
        let typed = page.path.read(cx).value();
        let home = self.machine_home(ix);
        let listed = |dir: &str| {
            page.listing
                .as_ref()
                .filter(|listing| listing.matches(ix, dir))
                .map(|listing| listing.names.as_slice())
        };
        let projects = self.machine_projects(ix, home.as_deref());
        let found = suggestions(&typed, home.as_deref(), &projects, listed);
        (found, home)
    }

    /// ↑/↓ move the highlight over the suggestions. True when handled.
    fn on_new_session_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let down = match keystroke.key.as_str() {
            "down" => true,
            "up" => false,
            _ => return false,
        };
        let m = &keystroke.modifiers;
        if m.control || m.alt || m.platform || m.shift || self.new_session_starting() {
            return false;
        }
        let found = self.new_session_suggestions(cx).0;
        let Some(page) = self.new_session_page_mut() else {
            return false;
        };
        let current = page.highlighted_index(&found);
        let next = if down {
            found
                .len()
                .checked_sub(1)
                .map(|last| current.map_or(0, |ix| (ix + 1).min(last)))
        } else {
            current.map(|ix| ix.saturating_sub(1))
        };
        page.highlight = next.map(|index| DirectoryHighlight::Chosen {
            index,
            path: found[index].clone(),
        });
        if let Some(ix) = next {
            page.scroll.scroll_to_item(ix);
        }
        cx.notify();
        true
    }

    fn pick_directory(
        &mut self,
        host: Option<usize>,
        mut shown: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self
            .new_session_page()
            .filter(|p| p.host == host && !p.start.is_waiting())
        else {
            return;
        };
        // A final slash keeps a directory's own whitespace distinct from input padding.
        if shown.ends_with(char::is_whitespace) {
            shown.push('/');
        }
        // A click on a suggestion takes the focus: give it back, so Enter creates.
        page.path.update(cx, |input, cx| {
            input.set_value(shown, window, cx);
            input.focus(window, cx);
        });
        self.path_changed(cx);
    }

    /// Tab completes. Enter completes a highlighted path, otherwise it starts a session.
    /// The Create button always starts a session.
    fn submit_directory(
        &mut self,
        action: DirectoryAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.new_session_page().filter(|p| !p.start.is_waiting()) else {
            return;
        };
        let (found, home) = self.new_session_suggestions(cx);
        let selected = page.highlighted_index(&found).map(|ix| &found[ix]);
        let typed = page.path.read(cx).value();
        let completion = match action {
            DirectoryAction::Tab if found.is_empty() => return,
            DirectoryAction::Tab => selected.or(found.first()),
            DirectoryAction::Enter if is_path(typed.trim_start()) => selected,
            _ => None,
        };
        if let Some(path) = completion {
            let mut shown = contract_home(path, home.as_deref());
            if !shown.ends_with('/') {
                shown.push('/');
            }
            self.pick_directory(page.host, shown, window, cx);
            return;
        }
        let Some(ix) = page.host else {
            let error = "No machine is online to start the session on.".to_owned();
            self.set_new_session_error(error, cx);
            return;
        };
        let directory = match selected {
            Some(path) => Ok(without_trailing_slashes(path.clone())),
            None => cwd_to_start(&typed, home.as_deref()),
        };
        self.start_in_directory(ix, directory, cx);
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
        self.pending_command = None;
        match self.hosts.start_session(ix, &cwd, None) {
            Ok(()) => {
                if let Some(page) = self.new_session_page_mut() {
                    page.start = Start::Waiting(ix);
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

    /// The page in place of the transcript.
    pub(super) fn render_new_session_page(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = self.new_session_page()?;
        let (found, home) = self.new_session_suggestions(cx);
        let typed = page.path.read(cx).value().to_string();
        let machine = page.host.map(|ix| &self.hosts.list[ix]);
        let starting = page.start.is_waiting();
        let can_create = machine.is_some_and(Host::is_online) && !starting;
        // `~/…` cannot start where the home directory is unknown: say so as it is typed.
        let note = match (machine, expand_home(typed.trim(), home.as_deref())) {
            (Some(host), None) => Some(unknown_home(&host.host_id)),
            _ => page.error.clone().or_else(|| {
                let account = machine.map_or(0, |host| host.account);
                self.hosts.require_hub(account).err()
            }),
        };
        let theme = cx.theme();
        let (accent, muted) = (theme.accent, tokens::muted_text(cx));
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
            let shown = contract_home(path, home.as_deref());
            let clicked = shown.clone();
            div()
                .id(SharedString::from(format!(
                    "new-session-dir-{host:?}-{path}"
                )))
                .debug_selector(|| format!("new-session-dir-{path}"))
                .px_3()
                .py_1()
                .rounded_md()
                .text_sm()
                .truncate()
                .cursor_pointer()
                .map(|el| match highlight == Some(ix) {
                    true => el.bg(accent),
                    false => el.hover(|el| el.bg(accent.opacity(0.5))),
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_directory(host, clicked.clone(), window, cx);
                }))
                .child(shown)
        });
        let status = match machine.filter(|_| starting) {
            Some(host) => h_flex()
                .gap_2()
                .text_sm()
                .text_color(muted)
                .child(Spinner::new().small().color(muted))
                .child(format!("Starting session on {}…", host.host_id)),
            None => h_flex()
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
                        .small()
                        .disabled(starting)
                        .placeholder("No machine online"),
                ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if this.on_new_session_key(&event.keystroke, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .child(label("Project"))
                    .child(Input::new(&page.path).small().disabled(starting)),
            )
            .children(note.map(|note| {
                div()
                    .debug_selector(|| format!("new-session-note-{note}"))
                    .text_xs()
                    .text_color(tokens::error())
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
                                    .disabled(starting)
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
                .child(super::rows::column(form).flex_1().min_h_0())
                .into_any_element(),
        )
    }
}

/// Why `~/…` cannot start a session on `machine`.
fn unknown_home(machine: &str) -> String {
    format!(
        "The home directory for {machine} is unknown. Type the full path, or ~ alone to start in its home."
    )
}

#[cfg(test)]
mod tests {
    use super::ChatView;
    use crate::server::Hosts;
    use gpui_kit::{AppContext as _, TestAppContext, WindowOptions};
    use serde_json::{Value, json};

    #[cfg(unix)]
    #[test]
    fn local_directory_listing_includes_only_folders_and_links_to_folders() {
        use std::{fs, os::unix::fs::symlink};

        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        fs::create_dir(path.join("folder")).unwrap();
        fs::write(path.join("file"), "").unwrap();
        symlink("folder", path.join("linked folder")).unwrap();
        symlink("file", path.join("linked file")).unwrap();
        symlink("missing", path.join("broken link")).unwrap();

        let mut names = super::read_subdirs(path.to_str().unwrap());
        names.sort();
        assert_eq!(names, ["folder", "linked folder"]);
    }

    #[cfg(unix)]
    #[test]
    fn local_directory_listing_never_substitutes_a_different_path_for_invalid_utf8() {
        use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt};

        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        fs::create_dir(path.join(OsStr::from_bytes(b"project-\xff"))).unwrap();
        assert!(super::read_subdirs(path.to_str().unwrap()).is_empty());

        fs::create_dir(path.join("project-�")).unwrap();
        assert_eq!(super::read_subdirs(path.to_str().unwrap()), ["project-�"]);
    }

    #[track_caller]
    fn take_only_start(chat: &gpui_kit::Entity<ChatView>, cx: &mut TestAppContext) -> Value {
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let mut starts = frames
            .into_iter()
            .filter(|frame| frame["type"] == "start_session");
        let first = starts.next().expect("no start_session request");
        assert!(starts.next().is_none(), "duplicate start_session request");
        first
    }

    fn ok(id: &Value, command: &str, data: Value) -> Value {
        json!({"type": "response", "id": id, "command": command, "success": true, "data": data})
    }

    /// The hub agent-server and this computer (aso), both online.
    fn hub_with_this_computer() -> Hosts {
        let mut hosts = Hosts::new("agent-server", "aso");
        hosts.connected(0);
        let hello = hosts.take_outbox(0).remove(0);
        hosts.receive(
            0,
            ok(
                &hello["id"],
                "hello",
                json!({"version": 1, "hostId": "agent-server"}),
            ),
        );
        let lists = hosts.take_outbox(0);
        let machines = json!({"machines": [{"hostId": "agent-server", "status": "online"},
            {"hostId": "aso", "status": "online"}]});
        hosts.receive(0, ok(&lists[0]["id"], "list_machines", machines));
        hosts.take_outbox(0);
        hosts
    }

    #[gpui_kit::test]
    fn cancel_only_closes_a_new_session_page_that_is_still_open(cx: &mut TestAppContext) {
        use crate::app::View;
        use crate::app::tests::{click_before_repaint, draw, open_chat};
        let (window, chat) = open_chat(cx);
        let open_page = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                chat.update(cx, |chat, cx| {
                    chat.open_new_session_page(Some(0), window, cx)
                });
            })
            .unwrap();
            draw(cx, window);
            gpui_kit::VisualTestContext::from_window(window, cx)
                .debug_bounds("new-session-cancel")
                .expect("Cancel button")
                .center()
        };
        chat.update(cx, |chat, _| chat.links.clear());
        let cancel = open_page(cx);
        click_before_repaint(cx, window, &chat, cancel, |chat, cx| {
            chat.view = View::Settings;
            cx.notify();
        });
        chat.read_with(cx, |chat, _| {
            assert!(
                matches!(chat.view, View::Settings),
                "stale Cancel closed Settings"
            )
        });
        let cancel = open_page(cx);
        gpui_kit::VisualTestContext::from_window(window, cx)
            .simulate_click(cancel, Default::default());
        chat.read_with(cx, |chat, _| {
            assert!(
                matches!(chat.view, View::Settings),
                "Cancel must restore the previous view"
            )
        });
    }

    #[gpui_kit::test]
    fn new_session_shows_the_hub_error_until_reconnected(cx: &mut TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.hosts.disconnected(0, "connection refused".into());
                chat.open_new_session_page(None, window, cx);
            })
        })
        .unwrap();
        let note = "new-session-note-The hub agent-server is unreachable: connection refused";
        let visible = |cx: &mut TestAppContext| {
            draw(cx, window);
            gpui_kit::VisualTestContext::from_window(window, cx)
                .debug_bounds(note)
                .is_some()
        };
        assert!(visible(cx), "show why no hub is available on open");
        cx.simulate_input(window, "/work");
        assert!(visible(cx), "typing does not reconnect the hub");
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.hosts.connected(0);
                let hello = chat.hosts.take_outbox(0).remove(0);
                chat.hosts.receive(
                    0,
                    ok(
                        &hello["id"],
                        "hello",
                        json!({"version": 1, "hostId": "agent-server"}),
                    ),
                );
                chat.sync_new_session_machines(window, cx);
                cx.notify();
            })
        })
        .unwrap();
        assert!(!visible(cx), "remove the old connection error");
    }

    #[gpui_kit::test]
    fn an_empty_reported_home_does_not_start_a_session_under_root(cx: &mut TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts = hub_with_this_computer();
                chat.hosts.receive(
                    0,
                    json!({"type":"machine_updated", "machine":{
                        "hostId":"agent-server", "status":"online", "home":""
                    }}),
                );
                chat.open_new_session_page(Some(0), window, cx);
            });
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_input(window, "~/project");
        cx.simulate_keystrokes(window, "enter");
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert!(
            !frames.iter().any(|f| f["type"] == "start_session"),
            "{frames:?}"
        );
        draw(cx, window);
        let note = "new-session-note-The home directory for agent-server is unknown. Type the full path, or ~ alone to start in its home.";
        assert!(
            gpui_kit::VisualTestContext::from_window(window, cx)
                .debug_bounds(note)
                .is_some()
        );
    }

    #[gpui_kit::test]
    fn a_reported_home_lists_an_already_typed_tilde_path(cx: &mut TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts = hub_with_this_computer();
                chat.open_new_session_page(Some(0), window, cx);
            });
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_input(window, "~/Projects/");
        chat.update(cx, |chat, cx| {
            let update = json!({"type": "machine_updated", "machine": {
                "hostId":"agent-server", "status":"online", "home":"/home/ana"
            }});
            for event in chat.hosts.receive(0, update) {
                chat.on_hub_event(0, event, cx);
            }
            cx.notify();
        });
        draw(cx, window);
        cx.background_executor
            .advance_clock(super::REMOTE_LISTING_DELAY);
        cx.run_until_parked();
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let paths: Vec<_> = frames
            .iter()
            .filter(|f| f["type"] == "list_directory")
            .map(|f| f["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, ["/home/ana/Projects/"]);
    }

    #[gpui_kit::test]
    fn late_directory_replies_do_not_replace_the_current_machines_suggestions(
        cx: &mut TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts = hub_with_this_computer();
                chat.open_new_session_page(Some(0), window, cx);
            });
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_input(window, "/work/");
        chat.update(cx, |chat, cx| {
            for (host, path, child) in [
                (0, "/work/", "current"),
                (1, "/work/", "other-machine"),
                (0, "/old/", "other-path"),
            ] {
                chat.directory_listed(host, path, vec![child.to_owned()], cx);
                assert_eq!(chat.new_session_suggestions(cx).0, ["/work/current"]);
            }
        });
    }

    #[gpui_kit::test]
    fn a_remote_machine_coming_back_lists_the_current_directory(cx: &mut TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.selected = None;
                chat.hosts = hub_with_this_computer();
                chat.open_new_session_page(Some(0), window, cx);
            });
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_input(window, "/work/");
        let update = |cx: &mut TestAppContext, status| {
            chat.update(cx, |chat, cx| {
                let message = json!({"type":"machine_updated", "machine":{"hostId":"agent-server", "status":status}});
                for event in chat.hosts.receive(0, message) { chat.on_hub_event(0, event, cx); }
            });
            cx.background_executor
                .advance_clock(super::REMOTE_LISTING_DELAY);
            cx.run_until_parked();
            chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
                .into_iter()
                .filter(|f| f["type"] == "list_directory")
                .map(|f| f["path"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert!(update(cx, "offline").is_empty());
        assert_eq!(update(cx, "online"), ["/work/"]);
        assert!(update(cx, "online").is_empty());
    }

    #[gpui_kit::test]
    fn revisiting_a_remote_directory_restarts_its_listing_delay(cx: &mut TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.open_new_session_page(Some(0), window, cx);
            })
        })
        .unwrap();
        draw(cx, window);
        let listings = |cx: &mut TestAppContext| {
            chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
                .into_iter()
                .filter(|f| f["type"] == "list_directory")
                .map(|f| f["path"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let tick = |cx: &mut TestAppContext| {
            cx.background_executor
                .advance_clock(super::REMOTE_LISTING_DELAY / 2);
            cx.run_until_parked();
        };
        cx.simulate_input(window, "/work/");
        tick(cx);
        cx.simulate_input(window, "a/");
        cx.simulate_keystrokes(window, "backspace backspace");
        tick(cx);
        assert!(
            listings(cx).is_empty(),
            "the first visit must not issue a request"
        );
        tick(cx);
        assert_eq!(listings(cx), ["/work/"]);
    }

    #[gpui_kit::test]
    fn directory_reordering_during_a_click_never_selects_the_replacement(cx: &mut TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        for repaint in [false, true] {
            let (window, chat) = open_chat(cx);
            cx.update_window(window, |_, window, cx| {
                chat.update(cx, |chat, cx| {
                    chat.links.clear();
                    chat.hosts.list[0].sessions[0].cwd = "/work/original".into();
                    chat.open_new_session_page(Some(0), window, cx);
                })
            })
            .unwrap();
            draw(cx, window);
            cx.simulate_keystrokes(window, "w o r k");
            draw(cx, window);
            let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
            let at = visual
                .debug_bounds("new-session-dir-/work/original")
                .unwrap()
                .center();
            visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
            chat.update(&mut visual, |chat, cx| {
                let mut other = chat.hosts.list[0].sessions[0].clone();
                other.session_id = "s2".into();
                other.cwd = "/work/new".into();
                chat.hosts.list[0].sessions.insert(0, other);
                if repaint {
                    cx.notify();
                }
            });
            if repaint {
                draw(&mut visual, window);
            }
            visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
            chat.read_with(&visual, |chat, cx| {
                let path = chat.new_session_page().unwrap().path.read(cx).value();
                assert_eq!(path, if repaint { "work" } else { "/work/original" });
            });
        }
    }

    #[gpui_kit::test]
    fn enter_starts_the_keyboard_selected_project_after_a_refresh_reorders_it(
        cx: &mut TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts.list[0].sessions = ["/work/one", "/work/two"]
                    .into_iter()
                    .map(|cwd| {
                        crate::server::SessionSummary::from_value(
                            &json!({"sessionId":cwd, "cwd":cwd}),
                        )
                        .unwrap()
                    })
                    .collect();
                chat.open_new_session_page(Some(0), window, cx);
            })
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, "w o r k down");
        chat.update(cx, |chat, cx| {
            chat.hosts.list[0].sessions.reverse();
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "enter");
        let start = take_only_start(&chat, cx);
        assert_eq!(start["cwd"], "/work/two");
    }

    #[gpui_kit::test]
    fn picking_a_project_preserves_its_trailing_space(cx: &mut TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        let path = "/work/café ";
        let mut requested = Vec::new();
        for click in [false, true] {
            let (window, chat) = open_chat(cx);
            cx.update_window(window, |_, window, cx| {
                chat.update(cx, |chat, cx| {
                    chat.links.clear();
                    chat.hosts.list[0].sessions[0].cwd = path.into();
                    chat.open_new_session_page(Some(0), window, cx);
                });
            })
            .unwrap();
            draw(cx, window);
            cx.simulate_input(window, "café");
            draw(cx, window);
            if click {
                let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
                let at = visual
                    .debug_bounds("new-session-dir-/work/café ")
                    .unwrap()
                    .center();
                visual.simulate_click(at, Default::default());
            }
            cx.simulate_keystrokes(window, "enter");
            let start = take_only_start(&chat, cx);
            requested.push(start["cwd"].as_str().unwrap().to_owned());
        }
        assert_eq!(requested, [path, path]);
    }

    #[gpui_kit::test]
    fn enter_uses_the_visible_project_after_suggestions_shrink(cx: &mut TestAppContext) {
        let (window, chat) = crate::app::tests::open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                let host = &mut chat.hosts.list[0];
                host.sessions = ["/work/one", "/work/two", "/work/three"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, cwd)| {
                        crate::server::SessionSummary::from_value(
                            &json!({"sessionId": i.to_string(), "cwd": cwd}),
                        )
                        .unwrap()
                    })
                    .collect();
                chat.open_new_session_page(Some(0), window, cx);
            })
        })
        .unwrap();
        crate::app::tests::draw(cx, window);
        cx.simulate_keystrokes(window, "w o r k down down");
        chat.update(cx, |chat, cx| {
            chat.hosts.list[0].sessions.pop();
            cx.notify();
        });
        crate::app::tests::draw(cx, window);
        cx.simulate_keystrokes(window, "enter");
        let start = take_only_start(&chat, cx);
        assert_eq!(start["cwd"], "/work/two");
    }

    #[gpui_kit::test]
    fn down_on_the_machine_selector_does_not_select_another_project(cx: &mut TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                let sessions = &mut chat.hosts.list[0].sessions;
                sessions[0].cwd = "/work/one".into();
                let mut second = sessions[0].clone();
                second.session_id = "second".into();
                second.cwd = "/work/two".into();
                sessions.push(second);
                chat.open_new_session_page(Some(0), window, cx);
            });
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_input(window, "work");
        cx.update_window(window, |_, window, cx| {
            let machines = chat.read(cx).new_session_page().unwrap().machines.clone();
            machines.update(cx, |select, cx| select.focus(window, cx));
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, "down");
        cx.update_window(window, |_, window, cx| {
            let path = chat.read(cx).new_session_page().unwrap().path.clone();
            path.update(cx, |input, cx| input.focus(window, cx));
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, "enter");
        let start = take_only_start(&chat, cx);
        assert_eq!(start["cwd"], "/work/one");
    }

    #[gpui_kit::test]
    fn a_failed_start_keeps_the_directory_and_accepts_one_retry(cx: &mut TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.open_new_session_page(Some(0), window, cx);
            })
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_input(window, "/work/retry");
        cx.simulate_keystrokes(window, "enter enter");
        let first = take_only_start(&chat, cx);
        assert_eq!(first["cwd"], "/work/retry");
        chat.update(cx, |chat, cx| {
            let reply = json!({"type":"response", "command":"start_session", "id":first["id"], "success":false, "error":{"code":"not_found","message":"No such directory"}});
            for event in chat.hosts.receive(0, reply) { chat.on_hub_event(0, event, cx); }
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        assert!(visual.debug_bounds("new-session-note-Could not start a session on agent-server: No such directory (not_found)").is_some());
        cx.simulate_keystrokes(window, "enter");
        let retry = take_only_start(&chat, cx);
        assert_eq!(retry["cwd"], "/work/retry");
        assert_ne!(retry["id"], first["id"]);
    }

    #[gpui_kit::test]
    fn enter_completes_a_highlighted_path_before_starting_the_session(cx: &mut TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts.list[0].sessions[0].cwd = "/work/café".into();
                chat.open_new_session_page(Some(0), window, cx);
            })
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_input(window, "/work/");
        cx.simulate_keystrokes(window, "down enter");
        chat.update(cx, |chat, cx| {
            assert_eq!(
                chat.new_session_page().unwrap().path.read(cx).value(),
                "/work/café/"
            );
            assert!(
                !chat
                    .hosts
                    .take_outbox(0)
                    .iter()
                    .any(|f| f["type"] == "start_session")
            );
        });
        cx.simulate_keystrokes(window, "enter");
        let start = take_only_start(&chat, cx);
        assert_eq!(start["cwd"], "/work/café");
    }

    #[gpui_kit::test]
    fn typing_then_down_and_tab_completes_a_directory_without_starting_a_session(
        cx: &mut TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update(super::bind_keys);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                let sessions = &mut chat.hosts.list[0].sessions;
                sessions[0].cwd = "/work/first".into();
                let mut second = sessions[0].clone();
                second.session_id = "s2".into();
                second.cwd = "/work/café folder".into();
                sessions.push(second);
                chat.open_new_session_page(Some(0), window, cx);
            })
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, "w o r k down tab");
        cx.simulate_keystrokes(window, "s r c");
        chat.update(cx, |chat, cx| {
            assert_eq!(
                chat.new_session_page().unwrap().path.read(cx).value(),
                "/work/café folder/src"
            );
            assert!(
                !chat
                    .hosts
                    .take_outbox(0)
                    .iter()
                    .any(|frame| frame["type"] == "start_session")
            );
        });
    }

    #[gpui_kit::test]
    fn a_padded_directory_lists_its_children_but_enter_starts_in_that_directory(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("child project");
        std::fs::create_dir(&child).unwrap();
        let (window, chat) = crate::app::tests::open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts = hub_with_this_computer();
                chat.open_new_session_page(None, window, cx);
            });
        })
        .unwrap();
        crate::app::tests::draw(cx, window);
        cx.update(|cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(format!(
                "  {}/",
                dir.path().display()
            )))
        });
        cx.simulate_keystrokes(window, "secondary-v");
        chat.read_with(cx, |chat, cx| {
            let (found, _) = chat.new_session_suggestions(cx);
            assert_eq!(found, [child.to_str().unwrap()]);
        });
        cx.simulate_keystrokes(window, "enter");
        let start = take_only_start(&chat, cx);
        assert_eq!(start["cwd"], dir.path().to_str().unwrap());
    }

    #[gpui_kit::test]
    fn a_new_session_starts_on_this_computer_in_its_claude_directory(cx: &mut TestAppContext) {
        let (window, chat) = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| {
                    let mut chat = ChatView::without_hub(None, window, cx);
                    chat.hosts = hub_with_this_computer();
                    chat
                })
            })
            .expect("open test window")
        });
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.open_new_session_page(None, window, cx);
                let page = chat.new_session_page().expect("the page is shown");
                assert_eq!(chat.hosts.list[page.host.unwrap()].host_id, "aso");
                // The select shows that machine, though it is listed first and is not machine 0.
                let shown = *page.machines.read(cx).selected_value().unwrap();
                assert_eq!(chat.hosts.list[shown].host_id, "aso");
                let home = std::env::var("HOME").unwrap();
                let default = format!("{}/claude", home.trim_end_matches('/'));
                let sessions = ["/work/z", default.as_str(), "", "/work/a", "/work/z"];
                chat.hosts.list[shown]
                    .sessions
                    .extend(sessions.iter().enumerate().map(|(id, cwd)| {
                        crate::server::SessionSummary::from_value(
                            &json!({"sessionId": id.to_string(), "cwd": cwd}),
                        )
                        .unwrap()
                    }));
                let (found, _) = chat.new_session_suggestions(cx);
                assert_eq!(found, [default.as_str(), "/work/z", "/work/a"]);
            })
        })
        .unwrap();
    }
}
