//! The left sidebar, after T3 Code's `Sidebar.tsx`: the wordmark, a search
//! row (the session picker over every machine), the questions inbox
//! (`app/inbox.rs`), then the hub's machines (hub first) with their status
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
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::ChatView;
use super::row_menu::StopThen;
use super::rpx;
use crate::picker::age;
use crate::server::Host;
use crate::server::{SessionSummary, Status as HostStatus};
use crate::theme::tokens;

mod thread_rows;
pub(super) use thread_rows::project_image;

/// In rems, so the sidebar grows with the zoomed text. Wide enough for
/// sub-agent names beside their type and model; the niri rule for the
/// laptop's pi-desktop column (`default-column-width`) includes it.
const SIDEBAR_WIDTH: f32 = 23.;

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
    /// The window of a Move to… whose plan is on its way: it confirms there.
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

/// The running sessions of every machine (one session list per machine,
/// in machine order), by machine, then newest started first. Start order
/// never changes while they run, unlike the last activity time, so rows keep their place.
fn running_sessions(hosts: &[Host]) -> Vec<(usize, &SessionSummary)> {
    let order = crate::server::shown_order(hosts);
    order
        .into_iter()
        .flat_map(|ix| {
            let mut running: Vec<_> = hosts[ix].sessions.iter().filter(|s| s.running).collect();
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
            if session.supervisor && hosts[*ix].account == 0 {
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
                let current = summaries
                    .iter()
                    .position(|(host, s)| self.is_open(*host, &s.session_id));
                running_index(step, current, summaries.len())
            }
        };
        if let Some(&(host, session)) = ix.and_then(|ix| summaries.get(ix)) {
            let session_id = session.session_id.clone();
            self.open_session(host, &session_id, cx);
        }
    }

    /// Ctrl+1-9 opens that Running row; Ctrl+0 the Supervisor.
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
            Ok(n @ 0..=9) => {
                self.switch_running(RunningTarget::Number(n), cx);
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

/// A machine's status label, dot color and why it is offline.
/// A machine's status label, its dot's color and the label's tooltip. An
/// online machine that reports its load shows it in place of "Online".
fn machine_status(host: &Host, cx: &App) -> (String, Hsla, Option<String>) {
    match &host.status {
        HostStatus::Online => match host.load {
            Some(load) => (
                format!("{}% · {}%", load.cpu, load.memory),
                tokens::completed(cx),
                Some(format!("CPU {}% · RAM {}%", load.cpu, load.memory)),
            ),
            None => ("Online".to_owned(), tokens::completed(cx), None),
        },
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
    fn render_access_requests_entry(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let count = self.access_request_count();
        menu_button(
            "sidebar-access-requests",
            Lucide::KeyRound,
            "Access requests",
            self.access_requests_shown(),
            cx,
        )
        .debug_selector(|| "sidebar-access-requests".into())
        .when(count > 0, |el| {
            el.child(
                div()
                    .flex_none()
                    .text_color(tokens::awaiting_input(cx))
                    .child(count.to_string()),
            )
        })
        .on_click(cx.listener(|this, _, _, cx| this.toggle_access_requests(cx)))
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
        let pending = self.inbox_badge_count();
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
                v_flex()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.sidebar.scroll)
                    .child(
                        v_flex()
                            .px_2()
                            .pt_2()
                            .pb_1()
                            .gap_0p5()
                            .child(
                                menu_button(
                                    "sidebar-inbox",
                                    Lucide::Inbox,
                                    "Inbox",
                                    self.inbox_shown(),
                                    cx,
                                )
                                .when(pending > 0, |el| {
                                    el.child(
                                        div()
                                            .flex_none()
                                            .text_color(tokens::awaiting_input(cx))
                                            .child(pending.to_string()),
                                    )
                                })
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.toggle_inbox_view(window, cx),
                                )),
                            )
                            .child(self.render_access_requests_entry(cx))
                            .child(
                                menu_button(
                                    "sidebar-search",
                                    Lucide::Search,
                                    "Search sessions",
                                    self.sessions_view().is_some(),
                                    cx,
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
            .children(self.render_update(cx))
            .child(
                div().p_2().child(
                    menu_button(
                        "sidebar-settings",
                        Lucide::Settings,
                        "Settings",
                        matches!(self.view, super::View::Settings),
                        cx,
                    )
                    .tooltip(|window, cx| Tooltip::new("Settings (Ctrl+,)").build(window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_settings(cx))),
                ),
            )
            .into_any_element()
    }

    /// Above the machines while account `account`'s hub is not connected:
    /// connecting, or its error with the reason and the next attempt.
    fn render_hub_status(&self, account: usize, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let acc = &self.hosts.accounts[account];
        let hub = &acc.hub;
        let reason = match &acc.status {
            HostStatus::Online => return None,
            HostStatus::Unknown if !self.hosts.list.iter().any(|h| h.account == account) => {
                return Some(
                    div()
                        .h(rpx(24.))
                        .px_2()
                        .flex()
                        .items_center()
                        .text_size(rems(0.75))
                        .text_color(tokens::muted_text(cx).opacity(0.8))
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
                .id(("hub-error", account))
                .mx_1()
                .mb_1()
                .px_2()
                .py(rpx(6.))
                .gap_2()
                .items_start()
                .rounded_md()
                .border_1()
                .border_color(tokens::error(cx).opacity(0.35))
                .bg(tokens::error(cx).opacity(0.08))
                .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                .child(
                    Icon::new(Lucide::ServerOff)
                        .size(rpx(14.))
                        .mt(rpx(2.))
                        .flex_none()
                        .text_color(tokens::error(cx)),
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
                                .text_color(tokens::muted_text(cx))
                                .line_clamp(3)
                                .child(cause.trim().to_owned()),
                        )
                        .child(
                            div()
                                .text_size(rems(0.75))
                                .text_color(tokens::muted_text(cx).opacity(0.85))
                                .child(self.hub_retry_text(account)),
                        ),
                )
                .into_any_element(),
        )
    }

    /// A machine and its running sessions, with their sidebar shortcuts.
    fn render_machine(
        &self,
        ix: usize,
        running: &[(&SessionSummary, Option<usize>)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = &self.hosts.list[ix];
        let (status, color, tip) = machine_status(host, cx);
        let is_hub = self.hosts.is_hub(ix);
        let online = host.is_online();
        let theme = cx.theme();
        let header = h_flex()
            .id(("machine", ix))
            .h(rpx(30.))
            .px_2()
            .gap_2()
            .rounded_lg()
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
                        .text_color(tokens::muted_text(cx).opacity(0.8)),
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
                    .child(host.label.clone()),
            )
            .child(
                h_flex()
                    .id(("machine-status", ix))
                    .flex_none()
                    .gap_1()
                    .text_size(rems(0.75))
                    .text_color(tokens::muted_text(cx).opacity(0.8))
                    .child(div().size(rpx(6.)).rounded_full().bg(color))
                    .child(status)
                    .when_some(tip, |el, tip| {
                        el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    }),
            )
            .when(online, |el| {
                el.child(
                    icon_button(("new-session-machine", ix), Lucide::SquarePen, cx)
                        .debug_selector(move || format!("new-session-machine-{ix}"))
                        .tooltip(|window, cx| {
                            Tooltip::new("New session on this machine").build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_new_session_page(Some(ix), window, cx);
                        })),
                )
            });
        let mut rows: Vec<AnyElement> = running
            .iter()
            .flat_map(|(session, number)| {
                let label = match number {
                    Some(n) => format!("{n}  {}", session.label()),
                    None => session.label(),
                };
                let open = self.is_open(ix, &session.session_id);
                let mut rows = vec![self.render_session(ix, session, label, cx)];
                if open {
                    // The open session's agents, nested under it.
                    rows.extend(self.render_agent_rows(cx));
                }
                // Until the open session's own list loads, its summary's agents stand in.
                let live = open && self.agents.is_loaded();
                rows.extend(self.render_summary_agent_rows(ix, session, live, cx));
                if !open {
                    return rows;
                }
                // One block, so it can scroll into view whole.
                *self.sidebar.shown_block.borrow_mut() = Some(OpenBlock {
                    host: ix,
                    session_id: session.session_id.clone(),
                    agents: rows.len() - 1,
                });
                vec![
                    v_flex()
                        .id("open-session-block")
                        .track_scroll(&self.sidebar.open_block)
                        .children(rows)
                        .into_any_element(),
                ]
            })
            .collect();
        // An offline machine's header already says why nothing runs.
        if rows.is_empty() && online {
            rows.push(hint_row("No running sessions", cx));
        }
        v_flex()
            .child(header)
            .child(v_flex().pl_2().children(rows))
            .into_any_element()
    }

    pub(super) fn is_open(&self, host: usize, session_id: &str) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|s| s.host == host && s.session_id == session_id)
    }
}

/// `SidebarGroupLabel`: small muted caps above a section.
pub(super) fn section_label(text: &'static str, cx: &App) -> Div {
    div()
        .mb_1()
        .pl_2()
        .text_size(rems(0.75))
        .font_weight(FontWeight::MEDIUM)
        .text_color(tokens::muted_text(cx).opacity(0.8))
        .child(text)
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

/// A 20 px icon button inside a row.
pub(super) fn icon_button(id: impl Into<ElementId>, icon: Lucide, cx: &App) -> Stateful<Div> {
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
        .text_color(tokens::muted_text(cx).opacity(0.8))
        .hover(|el| el.bg(theme.secondary).text_color(theme.foreground))
        .child(Icon::new(icon).size(rpx(14.)))
}

/// A sidebar menu button (`SidebarMenuButton size="sm"`): icon and label;
/// `active` (its view is shown) fills it with the highlight. gpui allows one
/// `hover` per element, so both looks are chosen here.
fn menu_button(
    id: &'static str,
    icon: Lucide,
    label: &'static str,
    active: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, bg, hover_fg, hover_bg) = if active {
        let fg = theme.primary_foreground;
        (fg, theme.primary, fg, theme.primary_hover)
    } else {
        let fg = tokens::muted_text(cx).opacity(0.85);
        (
            fg,
            gpui::transparent_black(),
            theme.foreground,
            theme.accent,
        )
    };
    h_flex()
        .id(id)
        .h(rpx(28.))
        .px_2()
        .gap_2()
        .rounded_lg()
        .cursor_pointer()
        .text_xs()
        .text_color(fg)
        .bg(bg)
        .hover(move |el| el.bg(hover_bg).text_color(hover_fg))
        .child(Icon::new(icon).size(rpx(14.)))
        .child(div().flex_1().truncate().child(label))
}

#[cfg(test)]
mod tests;
