//! The left sidebar, after T3 Code's `Sidebar.tsx`: the wordmark, a search
//! row (the session picker over every machine), the questions inbox
//! (`app/inbox.rs`), then the hub's machines (hub first) with their status
//! (online, offline, unknown), their projects (sessions grouped by working
//! directory) and sessions, and a Settings entry. While the hub is
//! unreachable, one error above the machines says why and when the next
//! attempt starts.
//!
//! A machine that went offline keeps its last known sessions. Server sessions
//! open here; terminal (TUI) sessions are listed muted and read-only. Each
//! machine and project offers a new session; the open session's row stops
//! its worker. Ctrl+B hides the sidebar.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::ChatView;
use super::header::HEADER_HEIGHT;
use super::rpx;
use crate::agents::Agent;
use crate::picker::{SessionScope, age};
use crate::server::Host;
use crate::server::{SessionSummary, Status as HostStatus};
use crate::theme::tokens;

/// In rems, so the sidebar grows with the zoomed text.
const SIDEBAR_WIDTH: f32 = 17.;
/// Sessions a project lists before "Show more".
const THREAD_PREVIEW_COUNT: usize = 6;

/// Below this window width the sidebar is hidden unless opened explicitly.
const NARROW_WINDOW: f32 = 900.;

/// Whether the sidebar shows, and which machines, projects and session
/// lists the user opened or closed.
#[derive(Debug, Default)]
pub(super) struct SidebarState {
    /// Wide and narrow windows keep separate choices, so a narrow window starts without it.
    hidden_wide: bool,
    shown_narrow: bool,
    /// Machines the user closed (all start open).
    closed_machines: HashSet<usize>,
    /// Projects the user opened (true) or closed, by [`project_key`];
    /// others follow the default: the pinned project open, the rest closed.
    projects: HashMap<String, bool>,
    /// Projects listing all their sessions, by [`project_key`].
    show_all: HashSet<String>,
}

impl SidebarState {
    pub(super) fn is_shown(&self, window_width: Pixels) -> bool {
        match is_narrow(window_width) {
            true => self.shown_narrow,
            false => !self.hidden_wide,
        }
    }

    /// Toggles the sidebar for the current window size.
    pub(super) fn toggle(&mut self, window_width: Pixels) {
        match is_narrow(window_width) {
            true => self.shown_narrow = !self.shown_narrow,
            false => self.hidden_wide = !self.hidden_wide,
        }
    }
}

fn is_narrow(window_width: Pixels) -> bool {
    window_width < px(NARROW_WINDOW)
}

fn project_key(host: usize, dir: &str) -> String {
    format!("{host}\u{0}{dir}")
}

/// A colored status: dot, label, and whether it pulses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Status {
    pub label: &'static str,
    pub color: Hsla,
    pub pulse: bool,
}

impl Status {
    fn working() -> Self {
        Self {
            label: "Working",
            color: tokens::working(),
            pulse: true,
        }
    }
}

/// One machine's sessions grouped by working directory, newest session
/// first. `pinned` (the open session's project, or this computer's working
/// directory) comes first and is listed even without sessions; the other
/// projects follow by their newest session.
pub(super) fn group_projects<'a>(
    sessions: &'a [SessionSummary],
    pinned: Option<&str>,
) -> Vec<(String, Vec<&'a SessionSummary>)> {
    let mut sorted: Vec<&SessionSummary> = sessions.iter().collect();
    sorted.sort_by_key(|s| std::cmp::Reverse(s.last_active_at));
    let mut projects: Vec<(String, Vec<&SessionSummary>)> = pinned
        .map(|dir| vec![(dir.to_owned(), Vec::new())])
        .unwrap_or_default();
    for session in sorted {
        match projects.iter_mut().find(|(dir, _)| *dir == session.cwd) {
            Some((_, list)) => list.push(session),
            None => projects.push((session.cwd.clone(), vec![session])),
        }
    }
    projects
}

fn project_name(dir: &str) -> String {
    if dir.is_empty() {
        return "Other sessions".to_owned();
    }
    std::path::Path::new(dir)
        .file_name()
        .map_or_else(|| dir.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// The running sessions of every machine (one session list per machine,
/// in machine order), newest started first. Start order never changes
/// while they run, unlike `last_active_at`, so rows keep their place.
fn running_sessions<'a>(
    machines: impl IntoIterator<Item = &'a [SessionSummary]>,
) -> Vec<(usize, &'a SessionSummary)> {
    let mut running: Vec<(usize, &SessionSummary)> = machines
        .into_iter()
        .enumerate()
        .flat_map(|(ix, sessions)| sessions.iter().filter(|s| s.running).map(move |s| (ix, s)))
        .collect();
    running.sort_by(|(_, a), (_, b)| started_at(b).cmp(&started_at(a)));
    running
}

/// When the session started: pi names session files
/// `<start time>_<session id>.jsonl`, and that time sorts as text.
fn started_at(session: &SessionSummary) -> &str {
    session
        .session_path
        .as_deref()
        .and_then(|path| path.rsplit('/').next())
        .and_then(|file| file.split_once('_'))
        .map_or("", |(start, _)| start)
}

/// Which running session a shortcut opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum RunningTarget {
    /// Ctrl+1-9: the nth row of the Running section.
    Nth(usize),
    /// Ctrl+PageDown / Ctrl+PageUp: the next or previous row, wrapping.
    Step(isize),
}

/// The Running row `target` picks, given the open session's row.
fn running_index(target: RunningTarget, current: Option<usize>, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match target {
        RunningTarget::Nth(n) => (n < len).then_some(n),
        RunningTarget::Step(step) => {
            let from = match current {
                Some(ix) => ix as isize,
                // Nothing running is open: Next starts at the first row, Previous at the last.
                None if step > 0 => -1,
                None => len as isize,
            };
            Some((from + step).rem_euclid(len as isize) as usize)
        }
    }
}

impl ChatView {
    /// Open a running session by its place in the Running section.
    pub(super) fn switch_running(&mut self, target: RunningTarget, cx: &mut Context<Self>) {
        let running: Vec<(usize, String)> =
            running_sessions(self.hosts.list.iter().map(|h| h.sessions.as_slice()))
                .into_iter()
                .map(|(host, s)| (host, s.session_id.clone()))
                .collect();
        let current = self.selected.as_ref().and_then(|selected| {
            running
                .iter()
                .position(|(host, id)| *host == selected.host && *id == selected.session_id)
        });
        if let Some(ix) = running_index(target, current, running.len()) {
            let (host, session_id) = running[ix].clone();
            self.open_session(host, &session_id, cx);
        }
    }

    /// Ctrl+1-9 opens that Running row; Ctrl+0 stays the zoom reset.
    pub(super) fn select_running_slot(
        &mut self,
        keystroke: &Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &keystroke.modifiers;
        if !m.control || m.alt || m.platform || m.shift {
            return false;
        }
        match keystroke.key.parse::<usize>() {
            Ok(n @ 1..=9) => {
                self.switch_running(RunningTarget::Nth(n - 1), cx);
                true
            }
            _ => false,
        }
    }
}

pub(super) fn unix_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

pub(super) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// The status of an agent, by lifecycle.
fn agent_status(agent: &Agent) -> Option<Status> {
    let (label, color, pulse) = match agent.lifecycle.as_str() {
        "completed" => ("Completed", tokens::completed(), false),
        "failed" => ("Failed", tokens::error(), false),
        "aborted" => return None,
        "waiting_for_input" => ("Awaiting Input", tokens::awaiting_input(), false),
        _ => ("Working", tokens::working(), true),
    };
    Some(Status {
        label,
        color,
        pulse,
    })
}

/// A machine's status label, dot color and why it is offline.
fn machine_status(host: &Host, cx: &App) -> (&'static str, Hsla, Option<String>) {
    match &host.status {
        HostStatus::Online => ("Online", tokens::completed(), None),
        HostStatus::Unknown => ("Unknown", cx.theme().muted_foreground.opacity(0.6), None),
        HostStatus::Offline(reason) => {
            let seen = match age(host.last_seen_at, unix_now()).as_str() {
                "" => String::new(),
                "now" => " · last seen just now".to_owned(),
                seen if seen.contains('-') => format!(" · last seen {seen}"),
                seen => format!(" · last seen {seen} ago"),
            };
            ("Offline", tokens::error(), Some(format!("{reason}{seen}")))
        }
    }
}

/// What leads a session row.
#[derive(Default)]
enum Lead {
    #[default]
    None,
    /// The open session's status label.
    Status(Status),
    /// A worker runs this session.
    Live,
    /// A terminal session.
    Terminal,
}

impl ChatView {
    /// The open session's status, as T3 Code's thread status pill.
    fn session_status(&self) -> Option<Status> {
        if self.main.active_dialog().is_some() {
            return Some(Status {
                label: "Pending Approval",
                color: tokens::pending_approval(),
                pulse: false,
            });
        }
        if self.main.active_questions().is_some() {
            return Some(Status {
                label: "Awaiting Input",
                color: tokens::awaiting_input(),
                pulse: false,
            });
        }
        self.main.is_running().then(Status::working)
    }

    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let machines: Vec<AnyElement> = (0..self.hosts.list.len())
            .map(|ix| self.render_machine(ix, cx))
            .collect();
        let inbox = self.render_inbox(cx);
        let theme = cx.theme();
        v_flex()
            .w(rems(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .child(
                h_flex()
                    .h(rpx(HEADER_HEIGHT))
                    .flex_none()
                    .px_4()
                    .gap_1()
                    .child(
                        div()
                            .ml_1()
                            .text_size(rems(1.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child("pi"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted_foreground)
                            .child("Desktop"),
                    ),
            )
            .child(
                v_flex()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div().px_2().pt_2().pb_1().child(
                            menu_button("sidebar-search", Lucide::Search, "Search sessions", cx)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_session_picker(SessionScope::All, "");
                                    cx.notify();
                                })),
                        ),
                    )
                    .children(inbox)
                    .children(self.render_running(cx))
                    .child(
                        v_flex()
                            .px_2()
                            .py_2()
                            .gap_1()
                            .child(section_label("MACHINES", cx))
                            .children(self.render_hub_status(cx))
                            .children(machines),
                    ),
            )
            .child(
                div().p_2().child(
                    menu_button("sidebar-settings", Lucide::Settings, "Settings", cx)
                        .when(self.settings_open, |el| {
                            el.bg(theme.accent).text_color(theme.foreground)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_open = !this.settings_open;
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }

    /// Every running session on every machine, newest first, always shown,
    /// so a running session is never folded away in its project.
    fn render_running(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let running = running_sessions(self.hosts.list.iter().map(|h| h.sessions.as_slice()));
        if running.is_empty() {
            return None;
        }
        // The first nine carry their Ctrl+<number> shortcut.
        let rows = running
            .into_iter()
            .enumerate()
            .map(|(ix, (host, session))| {
                let machine = &self.hosts.list[host].host_id;
                let label = match ix {
                    0..9 => format!("{}  {} · {machine}", ix + 1, session.label()),
                    _ => format!("{} · {machine}", session.label()),
                };
                self.render_session(host, session, label, cx)
            });
        Some(
            v_flex()
                .id("running-sessions")
                .px_2()
                .pt_2()
                .gap_px()
                .child(section_label("RUNNING", cx))
                .children(rows)
                .into_any_element(),
        )
    }

    /// Above the machines while the hub is not connected: connecting, or
    /// the one hub error with its reason and the next attempt.
    fn render_hub_status(&self, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let hub = &self.hosts.hub;
        let reason = match &self.hosts.status {
            HostStatus::Online => return None,
            HostStatus::Unknown if self.hosts.list.is_empty() => {
                return Some(
                    div()
                        .h(rpx(24.))
                        .px_2()
                        .flex()
                        .items_center()
                        .text_size(rems(0.75))
                        .text_color(theme.muted_foreground.opacity(0.6))
                        .child(format!("Connecting to {hub}…"))
                        .into_any_element(),
                );
            }
            HostStatus::Unknown => return None,
            HostStatus::Offline(reason) => reason,
        };
        // ssh puts the cause on its last line; the tooltip has all of it.
        let cause = reason
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or(reason);
        let full = reason.clone();
        Some(
            h_flex()
                .id("hub-error")
                .mx_1()
                .mb_1()
                .px_2()
                .py(rpx(6.))
                .gap_2()
                .items_start()
                .rounded_md()
                .border_1()
                .border_color(tokens::error().opacity(0.35))
                .bg(tokens::error().opacity(0.08))
                .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                .child(
                    Icon::new(Lucide::ServerOff)
                        .size(rpx(14.))
                        .mt(rpx(2.))
                        .flex_none()
                        .text_color(tokens::error()),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(format!("Can't reach the hub {hub}").trim_end().to_owned()),
                        )
                        .child(
                            div()
                                .text_size(rems(0.75))
                                .text_color(theme.muted_foreground)
                                .line_clamp(3)
                                .child(cause.trim().to_owned()),
                        )
                        .child(
                            div()
                                .text_size(rems(0.75))
                                .text_color(theme.muted_foreground.opacity(0.7))
                                .child(self.hub_retry_text()),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The project listed first on machine `ix`.
    fn pinned_project(&self, ix: usize) -> Option<String> {
        match &self.selected {
            Some(selected) if selected.host == ix => Some(self.session_cwd()),
            _ => self.hosts.list[ix].local.then(super::hosts::app_cwd),
        }
    }

    fn render_machine(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let host = &self.hosts.list[ix];
        let expanded = !self.sidebar.closed_machines.contains(&ix);
        let (status, color, reason) = machine_status(host, cx);
        let is_hub = self.hosts.hub_host_id.as_deref() == Some(host.host_id.as_str());
        let online = host.is_online();
        let theme = cx.theme();
        let header = h_flex()
            .id(("machine", ix))
            .h(rpx(30.))
            .px_2()
            .gap_2()
            .rounded_lg()
            .cursor_pointer()
            .hover(|el| el.bg(theme.accent))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.sidebar.closed_machines.remove(&ix) {
                    this.sidebar.closed_machines.insert(ix);
                }
                cx.notify();
            }))
            .child(chevron(expanded, cx))
            .child(
                // The hub gets its own icon: a word would crowd out its name.
                div()
                    .id(("machine-kind", ix))
                    .flex_none()
                    .child(
                        Icon::new(if is_hub {
                            Lucide::ServerCog
                        } else {
                            Lucide::Server
                        })
                        .size(rpx(14.))
                        .text_color(theme.muted_foreground.opacity(0.8)),
                    )
                    .when(is_hub, |el| {
                        el.tooltip(|window, cx| {
                            Tooltip::new("The hub: pi-desktop reaches every machine through it")
                                .build(window, cx)
                        })
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(host.host_id.clone()),
            )
            .child(
                h_flex()
                    .id(("machine-status", ix))
                    .flex_none()
                    .gap_1()
                    .text_size(rems(0.75))
                    .text_color(theme.muted_foreground.opacity(0.8))
                    .child(div().size(rpx(6.)).rounded_full().bg(color))
                    .child(status)
                    .when_some(reason, |el, reason| {
                        el.tooltip(move |window, cx| {
                            Tooltip::new(format!("Offline: {reason}")).build(window, cx)
                        })
                    }),
            )
            .when(online, |el| {
                el.child(
                    icon_button(("new-session-machine", ix), Lucide::SquarePen, cx)
                        .tooltip(|window, cx| {
                            Tooltip::new("New session on this machine").build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_directory_picker(ix, cx);
                        })),
                )
            });
        if !expanded {
            return v_flex().child(header).into_any_element();
        }
        let pinned = self.pinned_project(ix);
        let projects = group_projects(&host.sessions, pinned.as_deref());
        let mut rows: Vec<AnyElement> = projects
            .iter()
            .map(|(dir, sessions)| self.render_project(ix, dir, sessions, cx))
            .collect();
        if rows.is_empty() {
            let text = match host.status {
                HostStatus::Online => "No sessions",
                HostStatus::Unknown | HostStatus::Offline(_) => "No sessions known",
            };
            rows.push(hint_row(text, cx));
        }
        v_flex()
            .child(header)
            .child(v_flex().pl_2().children(rows))
            .into_any_element()
    }

    fn render_project(
        &self,
        host: usize,
        dir: &str,
        sessions: &[&SessionSummary],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = project_key(host, dir);
        let pinned = self.pinned_project(host).as_deref() == Some(dir);
        let expanded = self.sidebar.projects.get(&key).copied().unwrap_or(pinned);
        let show_all = self.sidebar.show_all.contains(&key);
        let online = self.hosts.list[host].is_online();
        let theme = cx.theme();
        let toggle_key = key.clone();
        let new_dir = dir.to_owned();
        let header = h_flex()
            .id(SharedString::from(format!("project:{key}")))
            .h(rpx(28.))
            .px_2()
            .gap_2()
            .rounded_lg()
            .cursor_pointer()
            .hover(|el| el.bg(theme.accent))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sidebar.projects.insert(toggle_key.clone(), !expanded);
                cx.notify();
            }))
            .child(chevron(expanded, cx))
            .child(
                Icon::new(Lucide::Folder)
                    .size(rpx(14.))
                    .text_color(theme.muted_foreground.opacity(0.8)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground.opacity(0.9))
                    .child(project_name(dir)),
            )
            .when(online && !dir.is_empty(), |el| {
                el.child(
                    icon_button(
                        SharedString::from(format!("new:{key}")),
                        Lucide::SquarePen,
                        cx,
                    )
                    .tooltip(|window, cx| {
                        Tooltip::new("New session in this project").build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.new_session(host, &new_dir, cx);
                    })),
                )
            });
        if !expanded {
            return v_flex().child(header).into_any_element();
        }
        let shown = if show_all {
            sessions.len()
        } else {
            THREAD_PREVIEW_COUNT.min(sessions.len())
        };
        let mut threads: Vec<AnyElement> = Vec::new();
        for session in &sessions[..shown] {
            threads.push(self.render_session(host, session, session.label(), cx));
            if self.is_open(host, &session.session_id) {
                threads.extend(self.render_agent_rows(cx));
            }
        }
        if sessions.len() > THREAD_PREVIEW_COUNT {
            let more_key = key.clone();
            threads.push(
                div()
                    .id(SharedString::from(format!("show-more:{key}")))
                    .h(rpx(24.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .text_size(rems(0.75))
                    .text_color(theme.muted_foreground.opacity(0.6))
                    .cursor_pointer()
                    .hover(|el| {
                        el.bg(theme.accent)
                            .text_color(theme.muted_foreground.opacity(0.8))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.sidebar.show_all.remove(&more_key) {
                            this.sidebar.show_all.insert(more_key.clone());
                        }
                        cx.notify();
                    }))
                    .child(if show_all { "Show less" } else { "Show more" })
                    .into_any_element(),
            );
        }
        if threads.is_empty() {
            threads.push(hint_row("No sessions yet", cx));
        }
        v_flex()
            .child(header)
            .child(
                v_flex()
                    .ml_1()
                    .mr_1()
                    .px(rpx(6.))
                    .gap_0p5()
                    .border_l_1()
                    .border_color(theme.sidebar_border)
                    .children(threads),
            )
            .into_any_element()
    }

    fn is_open(&self, host: usize, session_id: &str) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|s| s.host == host && s.session_id == session_id)
    }

    fn render_session(
        &self,
        host: usize,
        session: &SessionSummary,
        label: String,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(format!("session:{host}:{}", session.session_id));
        if session.in_terminal() {
            let session_id = session.session_id.clone();
            return thread_row(
                id,
                RowLook {
                    lead: Lead::Terminal,
                    muted: true,
                    ..Default::default()
                },
                label,
                "terminal".into(),
                cx,
            )
            .tooltip(|window, cx| {
                Tooltip::new("Terminal session: opens in a terminal (remote-agent attach)")
                    .build(window, cx)
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.open_session(host, &session_id, cx)))
            .into_any_element();
        }
        let open = self.is_open(host, &session.session_id);
        let lead = match (open, session.is_live()) {
            (true, _) => self.session_status().map_or(Lead::None, Lead::Status),
            (false, true) => Lead::Live,
            (false, false) => Lead::None,
        };
        let look = RowLook {
            selected: open && self.child.is_none(),
            active: open,
            lead,
            muted: false,
        };
        let session_id = session.session_id.clone();
        let row = thread_row(id, look, label, age(session.last_active_at, unix_now()), cx)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.open_session(host, &session_id, cx)));
        if !session.running {
            return row
                .child(self.delete_button(host, &session.session_id, cx))
                .into_any_element();
        }
        if !(open && session.is_live()) {
            return row.into_any_element();
        }
        let stop_id = session.session_id.clone();
        row.child(
            icon_button(("stop-session", host), Lucide::CircleStop, cx)
                .tooltip(|window, cx| {
                    Tooltip::new("Stop session (ends its worker; resume it later)")
                        .build(window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.stop_session(host, &stop_id, cx);
                })),
        )
        .into_any_element()
    }

    /// Deletes an ended session on the second click; the first arms it.
    fn delete_button(&self, host: usize, session_id: &str, cx: &Context<Self>) -> impl IntoElement {
        let armed = self.armed_delete.as_ref() == Some(&(host, session_id.to_owned()));
        let session_id = session_id.to_owned();
        let id = SharedString::from(format!("delete-session:{host}:{session_id}"));
        let button = icon_button(id, Lucide::Trash, cx);
        let button = if armed {
            button.text_color(tokens::error())
        } else {
            button
        };
        button
            .tooltip(move |window, cx| {
                let text = if armed {
                    "Click again to delete this session"
                } else {
                    "Delete session (as pi -r does)"
                };
                Tooltip::new(text).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let target = (host, session_id.clone());
                if this.armed_delete.as_ref() == Some(&target) {
                    this.armed_delete = None;
                    this.delete_session(host, &session_id, cx);
                } else {
                    this.armed_delete = Some(target);
                    cx.notify();
                }
            }))
    }

    /// The open session's agents, indented under it. Finished ones
    /// (completed pyrun/bash jobs, done sub-agents) are hidden as in the
    /// TUI, except the one being viewed.
    fn render_agent_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let selected = self.child.as_ref().map(|c| c.id.clone());
        self.agents
            .visible(selected.as_deref())
            .map(|agent| {
                let id = agent.id.clone();
                let label = if agent.activity.is_empty() {
                    agent.name.clone()
                } else {
                    format!("{} · {}", agent.name, agent.activity)
                };
                let is_selected = selected.as_deref() == Some(agent.id.as_str());
                let look = RowLook {
                    selected: is_selected,
                    active: is_selected,
                    lead: agent_status(agent).map_or(Lead::None, Lead::Status),
                    muted: false,
                };
                thread_row(
                    SharedString::from(format!("agent:{id}")),
                    look,
                    label,
                    agent.agent_type.clone(),
                    cx,
                )
                .cursor_pointer()
                .pl(rpx(8. + 12. * (1 + self.depth(agent)) as f32))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.select_agent(Some(id.clone()), cx)),
                )
                .into_any_element()
            })
            .collect()
    }
}

/// `SidebarGroupLabel`: small muted caps above a section.
pub(super) fn section_label(text: &'static str, cx: &App) -> Div {
    div()
        .mb_1()
        .pl_2()
        .text_size(rems(0.75))
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground.opacity(0.6))
        .child(text)
}

fn chevron(expanded: bool, cx: &App) -> Icon {
    Icon::new(if expanded {
        Lucide::ChevronDown
    } else {
        Lucide::ChevronRight
    })
    .size(rpx(14.))
    .text_color(cx.theme().muted_foreground.opacity(0.7))
}

/// A muted one-line note inside a group.
fn hint_row(text: &'static str, cx: &App) -> AnyElement {
    div()
        .h(rpx(24.))
        .px_2()
        .flex()
        .items_center()
        .text_size(rems(0.75))
        .text_color(cx.theme().muted_foreground.opacity(0.6))
        .child(text)
        .into_any_element()
}

/// A 20 px icon button inside a row.
fn icon_button(id: impl Into<ElementId>, icon: Lucide, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(id)
        .flex_none()
        .size(rpx(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .text_color(theme.muted_foreground.opacity(0.6))
        .hover(|el| el.bg(theme.secondary).text_color(theme.foreground))
        .child(Icon::new(icon).size(rpx(14.)))
}

/// A sidebar menu button (`SidebarMenuButton size="sm"`): icon and label.
fn menu_button(id: &'static str, icon: Lucide, label: &'static str, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .h(rpx(28.))
        .px_2()
        .gap_2()
        .rounded_lg()
        .cursor_pointer()
        .text_xs()
        .text_color(theme.muted_foreground.opacity(0.7))
        .hover(|el| el.bg(theme.accent).text_color(theme.foreground))
        .child(Icon::new(icon).size(rpx(14.)))
        .child(div().flex_1().truncate().child(label))
}

/// How a session or agent row looks.
#[derive(Default)]
struct RowLook {
    /// Shown in the transcript now.
    selected: bool,
    /// The open session (or the shown agent): a brighter trailing text.
    active: bool,
    lead: Lead,
    /// Read-only (terminal sessions).
    muted: bool,
}

/// A session row (`resolveThreadRowClassName`): lead, title, and trailing text.
fn thread_row(
    id: SharedString,
    look: RowLook,
    label: String,
    trailing: String,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let lead = match look.lead {
        Lead::None => None,
        Lead::Status(status) => Some(status_label(status)),
        Lead::Live => Some(
            div()
                .flex_none()
                .size(rpx(6.))
                .rounded_full()
                .bg(tokens::completed())
                .into_any_element(),
        ),
        Lead::Terminal => Some(
            Icon::new(Lucide::SquareTerminal)
                .size(rpx(12.))
                .flex_none()
                .into_any_element(),
        ),
    };
    h_flex()
        .id(id)
        .h(rpx(28.))
        .w_full()
        .px_2()
        .gap_1p5()
        .rounded_md()
        .text_xs()
        .map(|el| {
            if look.muted {
                el.text_color(theme.muted_foreground.opacity(0.5))
            } else if look.selected {
                el.bg(theme.accent.opacity(0.55))
                    .text_color(theme.foreground)
                    .font_weight(FontWeight::MEDIUM)
                    .hover(|el| el.bg(theme.accent.opacity(0.7)))
            } else {
                el.text_color(theme.muted_foreground)
                    .hover(|el| el.bg(theme.accent).text_color(theme.foreground))
            }
        })
        .children(lead)
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(
            div()
                .flex_none()
                .text_size(rems(0.75))
                .text_color(if look.active {
                    theme.foreground.opacity(0.72)
                } else {
                    theme.muted_foreground.opacity(0.4)
                })
                .child(trailing),
        )
}

/// `ThreadStatusLabel`: a 6 px dot (pulsing while working) and the status name.
fn status_label(status: Status) -> AnyElement {
    let dot = div().size(rpx(6.)).rounded_full().bg(status.color);
    let dot = if status.pulse {
        dot.with_animation(
            status.label,
            Animation::new(Duration::from_secs(2))
                .repeat()
                .with_easing(pulsating_between(0.35, 1.0)),
            |el, delta| el.opacity(delta),
        )
        .into_any_element()
    } else {
        dot.into_any_element()
    };
    h_flex()
        .flex_none()
        .gap_1()
        .text_size(rems(0.75))
        .text_color(status.color)
        .child(dot)
        .child(status.label)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{SidebarState, group_projects, project_name, running_sessions};
    use crate::server::SessionSummary;
    use gpui_kit::px;
    use serde_json::json;

    #[test]
    fn sidebar_hides_on_narrow_windows_and_keeps_each_choice() {
        let mut sidebar = SidebarState::default();
        assert!(sidebar.is_shown(px(1280.)));
        assert!(!sidebar.is_shown(px(700.)));
        sidebar.toggle(px(700.));
        sidebar.toggle(px(1280.));
        assert!(sidebar.is_shown(px(700.)));
        assert!(!sidebar.is_shown(px(1280.)));
    }

    #[test]
    fn running_sessions_keep_start_order_whatever_their_activity() {
        let session = |id: &str, status: &str, started: &str, active: &str| {
            SessionSummary::from_value(&json!({"sessionId": id, "cwd": "/p", "owner": "external",
                "status": status, "lastActiveAt": active,
                "sessionPath": format!("/s/--p--/{started}_{id}.jsonl")}))
            .unwrap()
        };
        // a-old started first but was active last; l-new started last.
        let aso = vec![
            session(
                "a-old",
                "running",
                "2026-11-26T08-00-00-000Z",
                "2026-11-26T12:00:00Z",
            ),
            session(
                "a-ended",
                "ended",
                "2026-11-26T11-00-00-000Z",
                "2026-11-26T11:30:00Z",
            ),
        ];
        let laptop = vec![session(
            "l-new",
            "running",
            "2026-11-26T10-00-00-000Z",
            "2026-11-26T10:00:01Z",
        )];
        let running: Vec<(usize, &str)> = running_sessions([aso.as_slice(), laptop.as_slice()])
            .into_iter()
            .map(|(ix, s)| (ix, s.session_id.as_str()))
            .collect();
        assert_eq!(running, [(1, "l-new"), (0, "a-old")]);
    }

    #[test]
    fn running_shortcuts_pick_the_nth_row_or_step_with_wrap() {
        use super::{
            RunningTarget::{Nth, Step},
            running_index,
        };
        assert_eq!(running_index(Nth(1), None, 3), Some(1));
        assert_eq!(running_index(Nth(3), None, 3), None);
        assert_eq!(running_index(Step(1), Some(2), 3), Some(0));
        assert_eq!(running_index(Step(-1), Some(0), 3), Some(2));
        assert_eq!(running_index(Step(1), None, 3), Some(0));
        assert_eq!(running_index(Step(-1), None, 3), Some(2));
        assert_eq!(running_index(Step(1), None, 0), None);
    }

    #[test]
    fn sessions_group_by_cwd_pinned_first_then_by_newest_session() {
        let session = |id: &str, cwd: &str, at: &str| {
            SessionSummary::from_value(
                &json!({"sessionId": id, "cwd": cwd, "owner": "server", "lastActiveAt": at}),
            )
            .unwrap()
        };
        let sessions = vec![
            session("1", "/p/other", "2026-11-26T09:00:00Z"),
            session("2", "/p/here", "2026-11-26T08:00:00Z"),
            session("3", "/p/other", "2026-11-26T11:00:00Z"),
            session("4", "/p/third", "2026-11-26T10:00:00Z"),
            session("5", "", "2026-11-26T07:00:00Z"),
        ];
        let summary = |pinned| -> Vec<(String, Vec<String>)> {
            group_projects(&sessions, pinned)
                .into_iter()
                .map(|(dir, list)| (dir, list.iter().map(|s| s.session_id.clone()).collect()))
                .collect()
        };
        let row = |dir: &str, ids: &[&str]| {
            (
                dir.to_owned(),
                ids.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            summary(Some("/p/here")),
            [
                row("/p/here", &["2"]),
                row("/p/other", &["3", "1"]),
                row("/p/third", &["4"]),
                row("", &["5"]),
            ]
        );
        // Without a pinned project the newest project leads.
        assert_eq!(summary(None)[0], row("/p/other", &["3", "1"]));
        // The pinned project is listed before its first session.
        assert_eq!(group_projects(&[], Some("/p/new"))[0].0, "/p/new");
        assert!(group_projects(&[], None).is_empty());
        assert_eq!(project_name("/p/other"), "other");
        assert_eq!(project_name(""), "Other sessions");
    }
}
