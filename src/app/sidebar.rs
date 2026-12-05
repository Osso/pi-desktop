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
use super::row_menu::{RowTarget, StopThen, agent_actions, session_actions};
use super::rpx;
use crate::agents::{self, Agent};
use crate::picker::{age, turn_label, turn_tooltip};
use crate::server::Host;
use crate::server::{SessionSummary, Status as HostStatus};
use crate::theme::tokens;
use gpui_kit::component::menu::ContextMenuExt as _;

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

/// A colored status: dot and label.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Status {
    pub label: &'static str,
    pub color: Hsla,
}

impl Status {
    fn working() -> Self {
        Self {
            label: "Working",
            color: tokens::working(),
        }
    }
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

/// The status of an agent, by lifecycle.
fn agent_status(agent: &Agent) -> Option<Status> {
    let (label, color) = match agent.lifecycle.as_str() {
        "completed" => ("Completed", tokens::completed()),
        "failed" => ("Failed", tokens::error()),
        "aborted" => return None,
        "waiting_for_input" => ("Awaiting Input", tokens::awaiting_input()),
        _ => ("Working", tokens::working()),
    };
    Some(Status { label, color })
}

/// A machine's status label, dot color and why it is offline.
/// A machine's status label, its dot's color and the label's tooltip. An
/// online machine that reports its load shows it in place of "Online".
fn machine_status(host: &Host, cx: &App) -> (String, Hsla, Option<String>) {
    match &host.status {
        HostStatus::Online => match host.load {
            Some(load) => (
                format!("{}% · {}%", load.cpu, load.memory),
                tokens::completed(),
                Some(format!("CPU {}% · RAM {}%", load.cpu, load.memory)),
            ),
            None => ("Online".to_owned(), tokens::completed(), None),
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
            ("Offline".to_owned(), tokens::error(), Some(tip))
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
            });
        }
        if self.main.active_questions().is_some() {
            return Some(Status {
                label: "Awaiting Input",
                color: tokens::awaiting_input(),
            });
        }
        self.main.is_running().then(Status::working)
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
                                            .text_color(tokens::awaiting_input())
                                            .child(pending.to_string()),
                                    )
                                })
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.toggle_inbox_view(window, cx),
                                )),
                            )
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

    fn render_session(
        &self,
        host: usize,
        session: &SessionSummary,
        label: String,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(format!("session:{host}:{}", session.session_id));
        let open = self.is_open(host, &session.session_id);
        let actions = session_actions(open, self.main.is_running(), session.is_live());
        let menu = self.row_menu(
            RowTarget::Session {
                host,
                session_id: session.session_id.clone(),
            },
            actions,
            cx,
        );
        if session.in_terminal() {
            let session_id = session.session_id.clone();
            return thread_row(
                id,
                RowLook {
                    lead: Lead::Terminal,
                    muted: true,
                    project: Some(project_image(self.project_icons.for_cwd(&session.cwd), cx)),
                    ..Default::default()
                },
                label,
                after_model(session.model.as_deref(), "terminal".into()),
                cx,
            )
            .tooltip(|window, cx| {
                Tooltip::new("Terminal session: opens in a terminal (remote-agent attach)")
                    .build(window, cx)
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.open_session(host, &session_id, cx)))
            .context_menu(menu)
            .into_any_element();
        }
        let lead = match (open, session.is_live()) {
            (true, _) => self.session_status().map_or(Lead::None, Lead::Status),
            (false, true) => Lead::Live,
            (false, false) => Lead::None,
        };
        let local_busy = self.attached_turn().filter(|_| open).map(|(_, busy)| busy);
        let (trailing, turn_busy) = session_trailing(
            session,
            local_busy,
            open.then(|| self.footer.reply_speed()).flatten(),
            unix_now(),
        );
        let look = RowLook {
            selected: open && self.child.is_none() && !self.body_view(),
            active: open,
            lead,
            muted: false,
            turn_busy,
            project: Some(project_image(self.project_icons.for_cwd(&session.cwd), cx)),
        };
        let session_id = session.session_id.clone();
        let stop_id = session.session_id.clone();
        thread_row(id, look, label, trailing, cx)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.open_session(host, &session_id, cx)))
            .when(open && session.is_live(), |row| {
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
            })
            .test_support()
            .context_menu(menu)
            .into_any_element()
    }

    /// The open session's agents, indented under it. Finished ones
    /// (completed pyrun/bash jobs, done sub-agents) are hidden as in the
    /// TUI, except the one being viewed.
    fn render_agent_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(owner) = self.selected.as_ref() else {
            return Vec::new();
        };
        let selected = self.child.as_ref().map(|c| c.id.clone());
        self.agents
            .visible(selected.as_deref())
            .map(|agent| {
                let id = agent.id.clone();
                let is_selected = selected.as_deref() == Some(agent.id.as_str());
                let look = RowLook {
                    selected: is_selected && !self.body_view(),
                    active: is_selected,
                    ..Default::default()
                };
                let depth = agents::depth(agent, self.agents.list());
                let row_id = format!("live-agent:{}:{}:{id}", owner.host, owner.session_id);
                let row = agent_row(row_id, agent, depth, look, cx);
                let actions = agent_actions(true, agent);
                let menu = (!actions.is_empty()).then(|| {
                    self.row_menu(
                        RowTarget::Agent {
                            owner: owner.clone(),
                            id: id.clone(),
                        },
                        actions,
                        cx,
                    )
                });
                let owner = owner.clone();
                let row = row.on_click(cx.listener(move |this, _, _, cx| {
                    if this.selected.as_ref() == Some(&owner) {
                        this.open_agent_transcript(Some(id.clone()), cx);
                    }
                }));
                match menu {
                    Some(menu) => row.context_menu(menu).into_any_element(),
                    None => row.into_any_element(),
                }
            })
            .collect()
    }

    /// The agents of a running session that is not open, from its summary;
    /// a click opens the session and shows the agent.
    fn render_summary_agent_rows(
        &self,
        host: usize,
        session: &SessionSummary,
        live: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        summary_agent_rows(session, live)
            .into_iter()
            .map(|(agent, depth)| {
                let id = format!("agent:{host}:{}:{}", session.session_id, agent.id);
                let session_id = session.session_id.clone();
                let agent_id = agent.id.clone();
                agent_row(id, agent, depth, RowLook::default(), cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_session_agent(host, &session_id, agent_id.clone(), cx)
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

/// The agent rows under a running session, with their nesting depth: the
/// agents its summary lists. A session whose live list is loaded (`live`)
/// shows that instead.
fn summary_agent_rows(session: &SessionSummary, live: bool) -> Vec<(&Agent, usize)> {
    if live || !session.running {
        return Vec::new();
    }
    session
        .agents
        .iter()
        .map(|agent| (agent, agents::depth(agent, &session.agents)))
        .collect()
}

/// An agent row, indented by `depth`: status dot, "name · activity", type.
fn agent_row(id: String, agent: &Agent, depth: usize, look: RowLook, cx: &App) -> Stateful<Div> {
    let label = if agent.activity.is_empty() {
        agent.name.clone()
    } else {
        format!("{} · {}", agent.name, agent.activity)
    };
    let look = RowLook {
        lead: agent_status(agent).map_or(Lead::None, Lead::Status),
        ..look
    };
    let trailing = match agent.model.as_deref() {
        Some(model) => format!("{} · {}", agent.agent_type, model_name(model)),
        None => agent.agent_type.clone(),
    };
    thread_row(id.clone().into(), look, label, trailing, cx)
        .debug_selector(move || id.clone())
        .cursor_pointer()
        .pl(rpx(8. + 12. * (1 + depth) as f32))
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
    turn_busy: Option<bool>,
    /// A session's project image ([`project_image`]).
    project: Option<AnyElement>,
}

/// The model's id without its provider (`proxy/claude-opus-5-5` → `claude-opus-5-5`).
fn model_name(model: &str) -> &str {
    model.rsplit('/').next().unwrap_or(model)
}

/// A session row's trailing text after its main thread's model, when the hub reports one.
fn after_model(model: Option<&str>, text: String) -> String {
    match model {
        Some(model) => format!("{} · {text}", model_name(model)),
        None => text,
    }
}

fn session_trailing(
    session: &SessionSummary,
    local_busy: Option<bool>,
    reply_speed: Option<String>,
    now: i64,
) -> (String, Option<bool>) {
    let (text, busy) = match session.turn {
        Some(turn) => {
            let (label, busy) = turn_label(turn, local_busy, now);
            (label, Some(busy))
        }
        // Older summaries still show the open session's reply speed or the activity age.
        None => (
            reply_speed.unwrap_or_else(|| age(session.last_active_seconds(), now)),
            None,
        ),
    };
    (after_model(session.model.as_deref(), text), busy)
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
                el.text_color(tokens::muted_text(cx).opacity(0.7))
            } else if look.selected {
                // The highlight color, as the open Inbox and Search sessions.
                el.bg(theme.primary)
                    .text_color(theme.primary_foreground)
                    .font_weight(FontWeight::MEDIUM)
                    .hover(|el| el.bg(theme.primary_hover))
            } else {
                el.text_color(tokens::muted_text(cx))
                    .hover(|el| el.bg(theme.accent).text_color(theme.foreground))
            }
        })
        .children(look.project)
        .children(lead)
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(
            div()
                .id("thread-detail")
                .flex_none()
                .text_size(rems(0.75))
                .text_color(match (look.selected, look.active, look.turn_busy) {
                    (true, _, Some(false)) => theme.primary_foreground.opacity(0.65),
                    (true, _, _) => theme.primary_foreground.opacity(0.8),
                    (false, true, None | Some(true)) => theme.foreground.opacity(0.72),
                    _ => tokens::muted_text(cx).opacity(0.6),
                })
                .child(trailing)
                .when_some(look.turn_busy, |el, busy| {
                    el.tooltip(move |window, cx| Tooltip::new(turn_tooltip(busy)).build(window, cx))
                }),
        )
}

/// A session's project image, 20 px; a folder icon for a project without
/// one (see [`crate::project_icons`]).
pub(super) fn project_image(path: Option<std::path::PathBuf>, cx: &App) -> AnyElement {
    let slot = div()
        .flex_none()
        .size(rpx(20.))
        .flex()
        .items_center()
        .justify_center();
    match path {
        Some(path) => slot
            .child(img(path).size(rpx(20.)).rounded(rpx(4.)))
            .into_any_element(),
        None => slot
            .text_color(tokens::muted_text(cx).opacity(0.8))
            .child(Icon::new(Lucide::Folder).size(rpx(16.)))
            .into_any_element(),
    }
}

/// `ThreadStatusLabel`'s dot, 6 px; its color says the status. It does not
/// pulse: an endless animation redraws the whole window every frame.
fn status_label(status: Status) -> AnyElement {
    let dot = div().size(rpx(6.)).rounded_full().bg(status.color);
    div().flex_none().child(dot).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{
        OpenBlock, SidebarState, needs_reveal, reveal_scroll_top, running_sessions,
        session_trailing, shortcut_numbers, summary_agent_rows,
    };
    use crate::server::{Host, SessionSummary};
    use gpui_kit::px;
    use serde_json::json;

    #[test]
    fn reveal_scrolls_the_least_to_show_the_whole_block() {
        let view = px(100.)..px(400.);
        // Fully visible, edges included: no scroll.
        assert_eq!(reveal_scroll_top(view.clone(), px(150.)..px(250.)), None);
        assert_eq!(reveal_scroll_top(view.clone(), px(100.)..px(400.)), None);
        // Agent rows cut off at the bottom: the block's bottom meets the viewport's.
        assert_eq!(
            reveal_scroll_top(view.clone(), px(350.)..px(462.)),
            Some(px(162.))
        );
        // Above the viewport: its top at the top.
        assert_eq!(
            reveal_scroll_top(view.clone(), px(40.)..px(124.)),
            Some(px(40.))
        );
        // Taller than the viewport: the session row at the top, from either side.
        assert_eq!(
            reveal_scroll_top(view.clone(), px(350.)..px(800.)),
            Some(px(350.))
        );
        assert_eq!(
            reveal_scroll_top(view.clone(), px(20.)..px(500.)),
            Some(px(20.))
        );
        // Taller and its row already at the top: no scroll.
        assert_eq!(reveal_scroll_top(view, px(100.)..px(700.)), None);
    }

    #[test]
    fn reveal_only_on_a_new_selection_or_more_agents() {
        let block = |session: &str, agents| OpenBlock {
            host: 0,
            session_id: session.into(),
            agents,
        };
        let open = block("s1", 2);
        assert!(needs_reveal(None, Some(&open)));
        assert!(!needs_reveal(Some(&open), Some(&block("s1", 2))));
        assert!(needs_reveal(Some(&open), Some(&block("s1", 3))));
        assert!(!needs_reveal(Some(&open), Some(&block("s1", 1))));
        assert!(needs_reveal(Some(&open), Some(&block("s2", 0))));
        let other_host = OpenBlock {
            host: 1,
            ..block("s1", 2)
        };
        assert!(needs_reveal(Some(&open), Some(&other_host)));
        assert!(!needs_reveal(Some(&open), None));
    }

    #[test]
    fn sidebar_session_turn_detail_keeps_the_model_and_replaces_heartbeat_age() {
        let mut summary = json!({"sessionId": "s1", "cwd": "/p", "status": "running",
            "owner": "server", "model": "proxy/claude-opus-5-5",
            "lastActiveAt": "1970-01-01T00:10:00Z"});
        let session = SessionSummary::from_value(&summary).unwrap();
        assert_eq!(
            session_trailing(&session, None, None, 600).0,
            "claude-opus-5-5 · now"
        );
        assert_eq!(
            session_trailing(&session, Some(false), Some("42 t/s".into()), 600).0,
            "claude-opus-5-5 · 42 t/s"
        );

        summary["turn"] = json!({"busy": false, "since": "1970-01-01T00:05:00Z"});
        let session = SessionSummary::from_value(&summary).unwrap();
        assert_eq!(
            session_trailing(&session, None, None, 600).0,
            "claude-opus-5-5 · idle 5m"
        );
        assert_eq!(
            session_trailing(&session, Some(true), None, 600).0,
            "claude-opus-5-5 · working"
        );
        summary["model"] = serde_json::Value::Null;
        let session = SessionSummary::from_value(&summary).unwrap();
        assert_eq!(session_trailing(&session, None, None, 600).0, "idle 5m");
    }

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
        // Recent activity must not move a-old above a-new, or the laptop above this computer.
        let aso = vec![
            session(
                "a-old",
                "running",
                "2026-11-26T08-00-00-000Z",
                "2026-11-26T12:00:00Z",
            ),
            session(
                "a-new",
                "running",
                "2026-11-26T09-00-00-000Z",
                "2026-11-26T09:01:00Z",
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
        // The hub lists the laptop first; this computer (aso) shows first.
        let mut hosts = [
            Host::new("laptop".into(), false),
            Host::new("aso".into(), true),
        ];
        hosts[0].sessions = laptop;
        hosts[1].sessions = aso;
        let running: Vec<(usize, &str)> = running_sessions(&hosts)
            .into_iter()
            .map(|(ix, s)| (ix, s.session_id.as_str()))
            .collect();
        assert_eq!(running, [(1, "a-new"), (1, "a-old"), (0, "l-new")]);
        let rows = super::numbered_machine_rows(&hosts);
        let labels = |ix: usize| {
            rows[ix]
                .iter()
                .map(|(s, n)| (s.session_id.as_str(), *n))
                .collect::<Vec<_>>()
        };
        assert_eq!(labels(1), [("a-new", Some(1)), ("a-old", Some(2))]);
        assert_eq!(labels(0), [("l-new", Some(3))]);
    }

    #[test]
    fn the_supervisor_is_always_number_zero() {
        let session = |id: &str, supervisor: bool| {
            SessionSummary::from_value(&json!({"sessionId": id, "cwd": "/p", "owner": "server",
                "status": "running", "supervisor": supervisor}))
            .unwrap()
        };
        let sessions: Vec<SessionSummary> =
            (0..11).map(|n| session(&format!("s{n}"), n == 2)).collect();
        let running: Vec<(usize, &SessionSummary)> = sessions.iter().map(|s| (0, s)).collect();
        let mut hosts = [
            Host::new("agent-server".into(), false),
            Host::new("agent-server".into(), false),
        ];
        let numbers = shortcut_numbers(&running, &hosts);
        assert_eq!(numbers[0], Some(1));
        assert_eq!(numbers[1], Some(2));
        assert_eq!(numbers[2], Some(0));
        assert_eq!(numbers[3], Some(3));
        assert_eq!(numbers[9], Some(9));
        assert_eq!(numbers[10], None);
        // Another account's Supervisor is an ordinary row: Ctrl+0 is the user's own.
        hosts[1].account = 1;
        let theirs: Vec<(usize, &SessionSummary)> = vec![(1, &sessions[2]), (0, &sessions[0])];
        assert_eq!(shortcut_numbers(&theirs, &hosts), [Some(1), Some(2)]);
    }

    #[gpui_kit::test]
    fn held_agent_click_does_not_open_the_same_child_id_in_another_session(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{click_before_repaint, draw, open_chat};
        use gpui_kit::VisualTestContext;
        let (window, chat) = open_chat(cx);
        let child = json!({"id":"agent_1", "displayName":"worker", "lifecycle":"running"});
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let mut second = chat.hosts.list[0].sessions[0].clone();
            second.session_id = "s2".into();
            chat.hosts.list[0].sessions.push(second);
            chat.agents.load(std::slice::from_ref(&child));
            cx.notify();
        });
        draw(cx, window);
        let at = VisualTestContext::from_window(window, cx)
            .debug_bounds("live-agent:0:s1:agent_1")
            .unwrap()
            .center();
        click_before_repaint(cx, window, &chat, at, |chat, cx| {
            chat.open_session(0, "s2", cx);
            chat.agents.load(std::slice::from_ref(&child));
        });
        chat.read_with(cx, |chat, _| {
            assert!(chat.is_open(0, "s2"));
            assert!(chat.child.is_none(), "the stale row opened s2's agent_1");
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let at = visual
            .debug_bounds("live-agent:0:s2:agent_1")
            .unwrap()
            .center();
        visual.simulate_click(at, Default::default());
        chat.read_with(&visual, |chat, _| {
            assert_eq!(chat.child.as_ref().unwrap().id, "agent_1")
        });
    }

    #[test]
    fn agents_show_under_running_sessions_that_are_not_open() {
        let session = |id: &str, status: &str| {
            SessionSummary::from_value(&json!({"sessionId": id, "cwd": "/p", "owner": "server",
            "status": status, "runtimeInstanceId": "rt-1", "agents": [
                {"id": "agent_1", "parentId": null, "displayName": "fix-footer",
                 "agentType": "implement", "lifecycle": "running", "activity": "bash: cargo test"},
                {"id": "agent_2", "parentId": "agent_1", "displayName": "Explore",
                 "agentType": "explore", "lifecycle": "waiting_for_input", "activity": ""},
            ]}))
            .unwrap()
        };
        let rows = |session: &SessionSummary, open| {
            summary_agent_rows(session, open)
                .into_iter()
                .map(|(agent, depth)| (agent.id.clone(), agent.name.clone(), depth))
                .collect::<Vec<_>>()
        };
        let running = session("s-run", "running");
        assert_eq!(
            rows(&running, false),
            [
                ("agent_1".to_owned(), "fix-footer".to_owned(), 0),
                ("agent_2".to_owned(), "Explore".to_owned(), 1),
            ]
        );
        // The open session shows its live list; ended sessions show none.
        assert_eq!(rows(&running, true), []);
        assert_eq!(rows(&session("s-ended", "ended"), false), []);
    }

    #[test]
    fn running_shortcuts_pick_the_nth_row_or_step_with_wrap() {
        use super::running_index;
        assert_eq!(running_index(1, Some(2), 3), Some(0));
        assert_eq!(running_index(-1, Some(0), 3), Some(2));
        assert_eq!(running_index(1, None, 3), Some(0));
        assert_eq!(running_index(-1, None, 3), Some(2));
        assert_eq!(running_index(1, None, 0), None);
    }
}
