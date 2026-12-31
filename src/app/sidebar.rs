//! The left sidebar, after T3 Code's `Sidebar.tsx`: the questions inbox
//! (`app/inbox.rs`) fixed at the top, then the scrolling rows: search (the
//! session picker over every machine) and the other pages, the hub's machines (hub first) with their status
//! (online, offline, unknown) and their running sessions (numbered for
//! Ctrl+1-9, the Supervisor Ctrl+0, each with its active agents: the open one's live list, the
//! others' from their summaries), and a Settings entry. Ctrl+L
//! lists every session. While the hub is
//! unreachable, one error above the machines says why and when the next
//! attempt starts.
//!
//! A machine that went offline keeps its last known sessions. Server sessions
//! open here; terminal (TUI) sessions are listed muted and read-only. Each
//! machine's New session button opens the New session page on that machine
//! (`app/new_session.rs`); the open session's row stops
//! its worker. Ctrl+Shift+B hides the sidebar. A right-click on a session or
//! agent row opens its menu (`app/row_menu.rs`).
//!
//! When a session opens, or its agent list grows, the sidebar scrolls the
//! open session's row and its agent rows into view.

use std::cell::RefCell;
use std::ops::Range;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::Button as BaseButton;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::{Palette, dp, nav_count, nav_row, settings_entry, sidebar_footer};

use super::ChatView;
use super::row_menu::StopThen;
use super::rpx;
use crate::picker::age;
use crate::server::Host;
use crate::server::{SessionSummary, Status as HostStatus};
use crate::theme::tokens;

mod machines;
mod thread_rows;
pub(super) use thread_rows::project_image;

/// In rems, so the sidebar grows with the zoomed text. Wide enough for
/// sub-agent names beside their type and model; the niri rule for the
/// laptop's pi-desktop column (`default-column-width`) includes it.
const SIDEBAR_WIDTH: f32 = 23.;

/// Above and below the fixed Inbox row and the fixed Settings row, in `dp`.
const EDGE_PADDING: f32 = 4.;

/// Below this window width the sidebar is hidden unless opened explicitly.
const NARROW_WINDOW: f32 = 900.;

/// Whether the sidebar shows, and its scroll position.
#[derive(Debug, Default)]
pub(super) struct SidebarState {
    /// Wide and narrow windows keep separate choices, so a narrow window starts without it.
    hidden_wide: bool,
    shown_narrow: bool,
    /// The scrolling list of machines and their sessions.
    scroll: ScrollHandle,
    /// The open session's block: its row, then its agent rows.
    open_block: ScrollHandle,
    /// The open session's block drawn by the last render.
    shown_block: RefCell<Option<OpenBlock>>,
    /// Row menu Restarts, Archives and Deletes waiting for their workers to stop.
    pub(super) stopping: Vec<StopThen>,
    /// The window where the user requested the machine move plan.
    pub(super) move_window: Option<AnyWindowHandle>,
}

/// The open session's block in the sidebar, as drawn.
#[derive(Debug, PartialEq)]
struct OpenBlock {
    host: usize,
    session_id: String,
    /// Its agent rows.
    agents: usize,
}

/// Whether the open session's block must scroll into view: it was just
/// selected, or it got more agent rows. Other renders keep the user's scroll.
fn needs_reveal(previous: Option<&OpenBlock>, shown: Option<&OpenBlock>) -> bool {
    match (previous, shown) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(previous), Some(shown)) => {
            (previous.host, &previous.session_id) != (shown.host, &shown.session_id)
                || shown.agents > previous.agents
        }
    }
}

/// The scroll top that shows `block` in a viewport now showing `view`
/// (both in content pixels from the top): the least scroll that shows all of
/// it, or its top at the top when it is taller than the viewport. `None`
/// when that is the current scroll (a fully visible block stays).
fn reveal_scroll_top(view: Range<Pixels>, block: Range<Pixels>) -> Option<Pixels> {
    let view_height = view.end - view.start;
    let top = if block.end - block.start > view_height || block.start < view.start {
        block.start
    } else if block.end > view.end {
        block.end - view_height
    } else {
        view.start
    };
    (top != view.start).then_some(top)
}

impl SidebarState {
    /// After this frame, scrolls the open session's block into view (see
    /// [`reveal_scroll_top`]); its bounds are known once it is laid out.
    fn reveal_open_block(&self, window: &mut Window) {
        let scroll = self.scroll.clone();
        let block = self.open_block.clone();
        window.on_next_frame(move |window, _| {
            let last = block.children_count().saturating_sub(1);
            let (Some(first), Some(last)) = (block.bounds_for_item(0), block.bounds_for_item(last))
            else {
                return;
            };
            let viewport = scroll.bounds();
            let offset = scroll.offset();
            // Child bounds are drawn at the current scroll; the offset is negative.
            let scroll_top = -offset.y;
            let block_top = first.top() - viewport.top() + scroll_top;
            let view = scroll_top..scroll_top + viewport.size.height;
            let block = block_top..block_top + (last.bottom() - first.top());
            if let Some(top) = reveal_scroll_top(view, block) {
                scroll.set_offset(point(offset.x, -top));
                window.refresh();
            }
        });
    }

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

fn shown_session(session: &SessionSummary) -> bool {
    session.running || session.loading
}

/// Running and loading sessions by machine, newest started first. Start order
/// never changes while they run, unlike the last activity time, so rows keep their place.
fn running_sessions(hosts: &[Host]) -> Vec<(usize, &SessionSummary)> {
    let order = crate::server::shown_order(hosts);
    order
        .into_iter()
        .flat_map(|ix| {
            let mut running: Vec<_> = hosts[ix]
                .sessions
                .iter()
                .filter(|session| shown_session(session))
                .collect();
            running.sort_by(|a, b| started_at(b).cmp(started_at(a)));
            running.into_iter().map(move |s| (ix, s))
        })
        .collect()
}

/// When the session started: pi names session files
/// `<start time>_<session id>.jsonl`, and that time sorts as text.
pub(super) fn started_at(session: &SessionSummary) -> &str {
    session
        .session_path
        .as_deref()
        .and_then(|path| path.rsplit('/').next())
        .and_then(|file| file.split_once('_'))
        .map_or("", |(start, _)| start)
}

/// Each running row's Ctrl+<number>: the user's own Supervisor is always 0,
/// the others 1-9 in sidebar order; later rows have none.
fn shortcut_numbers(running: &[(usize, &SessionSummary)], hosts: &[Host]) -> Vec<Option<usize>> {
    let mut next = 1;
    running
        .iter()
        .map(|(ix, session)| {
            if session.supervisor && hosts[*ix].user() == 0 {
                return Some(0);
            }
            let n = (next <= 9).then_some(next);
            next += 1;
            n
        })
        .collect()
}

/// Group numbered rows by host index without restarting the shortcut sequence.
fn numbered_machine_rows(hosts: &[Host]) -> Vec<Vec<(&SessionSummary, Option<usize>)>> {
    let running = running_sessions(hosts);
    let numbers = shortcut_numbers(&running, hosts);
    let mut machines = vec![Vec::new(); hosts.len()];
    for ((host, session), number) in running.into_iter().zip(numbers) {
        machines[host].push((session, number));
    }
    machines
}

/// Which running session a shortcut opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum RunningTarget {
    /// Ctrl+0-9: the running session with that number in the sidebar.
    Number(usize),
    /// Ctrl+PageDown / Ctrl+PageUp: the next or previous row, wrapping.
    Step(isize),
}

/// The Running row `step` rows from the open session's row, wrapping.
fn running_index(step: isize, current: Option<usize>, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let from = match current {
        Some(ix) => ix as isize,
        // Nothing running is open: Next starts at the first row, Previous at the last.
        None if step > 0 => -1,
        None => len as isize,
    };
    Some((from + step).rem_euclid(len as isize) as usize)
}

impl ChatView {
    /// Open a running session by its number in the sidebar.
    pub(super) fn switch_running(&mut self, target: RunningTarget, cx: &mut Context<Self>) {
        let summaries = running_sessions(&self.hosts.list);
        let ix = match target {
            RunningTarget::Number(n) => shortcut_numbers(&summaries, &self.hosts.list)
                .iter()
                .position(|slot| *slot == Some(n)),
            RunningTarget::Step(step) => {
                let at_terminal = summaries.iter().position(|(host, s)| {
                    (self.session.stepped_to_terminal.as_ref()).is_some_and(|(ix, id)| {
                        ix == host && *id == s.session_id && s.in_terminal()
                    })
                });
                let open =
                    |(host, s): &(usize, &SessionSummary)| self.is_open(*host, &s.session_id);
                let current = at_terminal.or_else(|| summaries.iter().position(open));
                running_index(step, current, summaries.len())
            }
        };
        if let Some(&(host, session)) = ix.and_then(|ix| summaries.get(ix)) {
            let session_id = session.session_id.clone();
            self.open_session(host, &session_id, cx);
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

/// A machine's status label, its dot's color and the label's tooltip. An
/// online machine that reports its load shows it in place of "Online".
/// `link_lost`: the link that reports the machine failed.
fn machine_status(host: &Host, link_lost: bool, cx: &App) -> (String, Hsla, Option<String>) {
    match &host.status {
        HostStatus::Online => match host.load {
            Some(load) => (
                format!("{}% · {}%", load.cpu, load.memory),
                tokens::completed(cx),
                Some(format!("CPU {}% · RAM {}%", load.cpu, load.memory)),
            ),
            None => ("Online".to_owned(), tokens::completed(cx), None),
        },
        HostStatus::Unknown if link_lost => ("Offline".to_owned(), tokens::error(cx), None),
        HostStatus::Unknown => (
            "Unknown".to_owned(),
            tokens::muted_text(cx).opacity(0.8),
            None,
        ),
        HostStatus::Offline(reason) => {
            let seen = match age(host.last_seen_at, unix_now()).as_str() {
                "" => String::new(),
                "now" => " · last seen just now".to_owned(),
                seen if seen.contains('-') => format!(" · last seen {seen}"),
                seen => format!(" · last seen {seen} ago"),
            };
            let tip = format!("Offline: {reason}{seen}");
            ("Offline".to_owned(), tokens::error(cx), Some(tip))
        }
    }
}

impl ChatView {
    fn render_access_requests_entry(&self, cx: &mut Context<Self>) -> BaseButton {
        let on = self.access_requests_shown();
        let row = nav_row(
            "sidebar-access-requests",
            &Palette::of(cx),
            "Access requests",
            "key-round",
            on,
        );
        with_count(row, self.access_request_count(), on, cx)
            .debug_selector(|| "sidebar-access-requests".into())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_access_requests(cx)))
    }

    /// The Inbox row, fixed above the scrolling rows so its count always shows.
    fn render_inbox_entry(&self, cx: &mut Context<Self>) -> BaseButton {
        let on = self.inbox_shown();
        let row = nav_row("sidebar-inbox", &Palette::of(cx), "Inbox", "inbox", on);
        with_count(row, self.inbox_badge_count(), on, cx)
            .debug_selector(|| "sidebar-inbox".into())
            .on_click(cx.listener(|this, _, window, cx| this.toggle_inbox_view(window, cx)))
    }

    pub(super) fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let running = numbered_machine_rows(&self.hosts.list);
        let previous = self.sidebar.shown_block.take();
        let machines: Vec<AnyElement> = crate::server::shown_order(&self.hosts.list)
            .into_iter()
            .map(|ix| self.render_machine(ix, &running[ix], cx))
            .collect();
        if needs_reveal(
            previous.as_ref(),
            self.sidebar.shown_block.borrow().as_ref(),
        ) {
            self.sidebar.reveal_open_block(window);
        }
        let p = Palette::of(cx);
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
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .px(dp(10.))
                    .py(dp(EDGE_PADDING))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(self.render_inbox_entry(cx)),
            )
            .child(
                v_flex()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.sidebar.scroll)
                    .child(
                        v_flex()
                            .px(dp(10.))
                            .pt(dp(10.))
                            .pb_1()
                            .gap(dp(2.))
                            .child(self.render_access_requests_entry(cx))
                            .child(
                                nav_row(
                                    "sidebar-logins",
                                    &p,
                                    "Logins",
                                    "log-in",
                                    self.logins_shown(),
                                )
                                .debug_selector(|| "sidebar-logins".into())
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_logins(cx))),
                            )
                            .child(
                                nav_row(
                                    "sidebar-subscriptions",
                                    &p,
                                    "Subscription usage",
                                    "gauge",
                                    self.subscriptions_shown(),
                                )
                                .debug_selector(|| "sidebar-subscriptions".into())
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.toggle_subscriptions(cx)),
                                ),
                            )
                            .child(
                                nav_row(
                                    "sidebar-quotas",
                                    &p,
                                    "Project quotas",
                                    "sliders-horizontal",
                                    self.quotas_shown(),
                                )
                                .debug_selector(|| "sidebar-quotas".into())
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_quotas(cx))),
                            )
                            .child(
                                nav_row(
                                    "sidebar-search",
                                    &p,
                                    "Search sessions",
                                    "search",
                                    self.sessions_view().is_some(),
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.toggle_sessions_view(window, cx),
                                )),
                            ),
                    )
                    .child(
                        v_flex()
                            .px_2()
                            .py_2()
                            .gap_1()
                            .child(section_label("MACHINES", cx))
                            .children(
                                (0..self.hosts.accounts.len())
                                    .filter_map(|account| self.render_hub_status(account, cx)),
                            )
                            .children(machines),
                    ),
            )
            .child(self.render_bottom_panel(cx))
            .into_any_element()
    }

    /// The fixed area below the scrolling sessions: an offered update and Settings.
    fn render_bottom_panel(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::of(cx);
        sidebar_footer(&p)
            .py(dp(EDGE_PADDING))
            .children(self.render_update(cx))
            .child(
                settings_entry(&p, "Settings", false)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_settings(cx))),
            )
    }

    pub(super) fn sidebar_has_job_timer(&self) -> bool {
        let selected = self.session.child.as_ref().map(|child| child.id.as_str());
        crate::server::shown_order(&self.hosts.list)
            .into_iter()
            .any(|host| {
                let sessions = &self.hosts.list[host].sessions;
                sessions
                    .iter()
                    .filter(|session| {
                        self.is_open(host, &session.session_id) && shown_session(session)
                    })
                    .any(|session| {
                        thread_rows::visible_agents(session, Some(&self.agents), selected)
                            .any(crate::agents::Agent::has_background_timer)
                    })
            })
    }

    pub(super) fn is_open(&self, host: usize, session_id: &str) -> bool {
        self.open_session_owner(host, session_id).is_some()
    }

    fn open_session_owner(&self, host: usize, session_id: &str) -> Option<&super::hosts::Selected> {
        self.session
            .selected
            .as_ref()
            .filter(|s| s.host == host && s.session_id == session_id)
    }
}

/// `SidebarGroupLabel`: small muted text above a section.
pub(super) fn section_label(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .mb_1()
        .pl_2()
        .text_size(rems(0.75))
        .font_weight(FontWeight::MEDIUM)
        .text_color(tokens::muted_text(cx).opacity(0.8))
        .child(text.into())
}

/// A muted one-line note inside a group.
fn hint_row(text: &'static str, cx: &App) -> AnyElement {
    div()
        .h(rpx(24.))
        .px_2()
        .flex()
        .items_center()
        .text_size(rems(0.75))
        .text_color(tokens::muted_text(cx).opacity(0.8))
        .child(text)
        .into_any_element()
}

/// A 20 px icon button inside a row; `name` is its accessible name.
pub(super) fn icon_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    name: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .flex_none()
        .size(rpx(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .text_color(tokens::muted_text(cx).opacity(0.8))
        .hover(|el| el.bg(theme.secondary).text_color(theme.foreground))
        .child(Icon::new(icon).size(rpx(14.)))
}

/// The number of waiting items at the end of a sidebar row; nothing for none.
fn with_count(row: BaseButton, count: usize, on: bool, cx: &App) -> BaseButton {
    row.when(count > 0, |row| {
        row.aria_description(format!("{count} waiting"))
            .child(nav_count(&Palette::of(cx), count.to_string(), on))
    })
}

#[cfg(test)]
mod tests;
