//! Rendering of session and agent thread rows.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::super::ChatView;
use super::super::row_menu::{RowTarget, agent_actions, session_actions};
use super::super::rpx;
use super::{icon_button, unix_now};
use crate::agents::{self, Agent};
use crate::picker::{age, turn_label, turn_tooltip};
use crate::server::SessionSummary;
use crate::theme::tokens;

/// A colored status: dot and label.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Status {
    pub label: &'static str,
    pub color: Hsla,
}

impl Status {
    fn working(cx: &App) -> Self {
        Self {
            label: "Working",
            color: tokens::working(cx),
        }
    }
}

/// The status of an agent, by lifecycle.
fn agent_status(agent: &Agent, cx: &App) -> Option<Status> {
    let (label, color) = match agent.lifecycle.as_str() {
        "completed" => ("Completed", tokens::completed(cx)),
        "failed" => ("Failed", tokens::error(cx)),
        "aborted" => return None,
        "waiting_for_input" => ("Awaiting Input", tokens::awaiting_input(cx)),
        _ => ("Working", tokens::working(cx)),
    };
    Some(Status { label, color })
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
    fn session_status(&self, busy: bool, cx: &App) -> Option<Status> {
        if self.session.main.active_dialog().is_some() {
            return Some(Status {
                label: "Pending Approval",
                color: tokens::pending_approval(cx),
            });
        }
        if self.session.main.active_questions().is_some() {
            return Some(Status {
                label: "Awaiting Input",
                color: tokens::awaiting_input(cx),
            });
        }
        busy.then(|| Status::working(cx))
    }

    pub(super) fn render_session(
        &self,
        host: usize,
        session: &SessionSummary,
        label: String,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(format!("session:{host}:{}", session.session_id));
        let open = self.is_open(host, &session.session_id);
        let actions = session_actions(open, self.session.main.is_running(), session.is_live());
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
        let local_busy = if open {
            self.attached_turn().map(|(_, busy)| busy)
        } else {
            None
        };
        let (trailing, turn_busy) = session_trailing(session, local_busy, unix_now());
        let lead = match (open, session.is_live()) {
            (true, _) => self
                .session_status(
                    turn_busy
                        .or(local_busy)
                        .unwrap_or_else(|| self.session.main.is_running()),
                    cx,
                )
                .map_or(Lead::None, Lead::Status),
            (false, true) => Lead::Live,
            (false, false) => Lead::None,
        };
        let look = RowLook {
            selected: open && self.session.child.is_none() && !self.body_view(),
            active: open,
            lead,
            muted: false,
            turn_busy,
            reply_speed: open.then(|| self.session.footer.reply_speed()).flatten(),
            project: Some(project_image(self.project_icons.for_cwd(&session.cwd), cx)),
        };
        let session_id = session.session_id.clone();
        let stop_id = session.session_id.clone();
        thread_row(id, look, label, trailing, cx)
            .cursor_pointer()
            .on_click(
                cx.listener(move |this, _, _, cx| this.select_session_row(host, &session_id, cx)),
            )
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
    pub(super) fn render_agent_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(owner) = self.session.selected.as_ref() else {
            return Vec::new();
        };
        let selected = self.session.child.as_ref().map(|c| c.id.as_str());
        self.agents
            .visible(selected)
            .map(|agent| {
                let id = agent.id.clone();
                let is_selected = selected == Some(agent.id.as_str());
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
                    if this.session.selected.as_ref() == Some(&owner) {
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

    /// Show summary agents until the session's live list loads.
    pub(super) fn render_summary_agent_rows(
        &self,
        host: usize,
        session: &SessionSummary,
        open: bool,
        cx: &Context<Self>,
    ) -> impl Iterator<Item = AnyElement> {
        summary_agent_rows(session, open && self.agents.is_loaded())
            .filter(move |(agent, _)| !open || self.agents.get(&agent.id).is_none())
            .map(move |(agent, depth)| {
                let id = format!("agent:{host}:{}:{}", session.session_id, agent.id);
                let session_id = session.session_id.clone();
                let agent_id = agent.id.clone();
                agent_row(id, agent, depth, RowLook::default(), cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_session_agent(host, &session_id, agent_id.clone(), cx)
                    }))
                    .into_any_element()
            })
    }
}

/// The agent rows under a running session, with their nesting depth: the
/// agents its summary lists. A session whose live list is loaded (`live`)
/// shows that instead.
pub(super) fn summary_agent_rows(
    session: &SessionSummary,
    live: bool,
) -> impl Iterator<Item = (&Agent, usize)> {
    let agents = if live || !session.running {
        &[]
    } else {
        session.agents.as_slice()
    };
    agents
        .iter()
        .map(move |agent| (agent, agents::depth(agent, agents)))
}

/// An agent row, indented by `depth`: status dot, "name · activity", type.
fn agent_row(id: String, agent: &Agent, depth: usize, look: RowLook, cx: &App) -> Stateful<Div> {
    let label = if agent.activity.is_empty() {
        agent.name.clone()
    } else {
        format!("{} · {}", agent.name, agent.activity)
    };
    let look = RowLook {
        lead: agent_status(agent, cx).map_or(Lead::None, Lead::Status),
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
    /// The open session's last measured reply speed, e.g. `85 tok/s`.
    reply_speed: Option<String>,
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

pub(super) fn session_trailing(
    session: &SessionSummary,
    local_busy: Option<bool>,
    now: i64,
) -> (String, Option<bool>) {
    let (text, busy) = match session.display_turn() {
        Some(turn) => {
            let (label, busy) = turn_label(turn, local_busy, now);
            (label, Some(busy))
        }
        None => (age(session.last_active_seconds(), now), None),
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
    let lead = render_thread_lead(&look.lead, cx);
    let detail = render_thread_detail(&look, trailing, cx);
    h_flex()
        .id(id)
        .h(rpx(28.))
        .w_full()
        .px_2()
        .gap_1p5()
        .rounded_md()
        .text_xs()
        .map(|el| style_thread_row(el, &look, cx))
        .children(look.project)
        .children(lead)
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(detail)
}

fn render_thread_lead(lead: &Lead, cx: &App) -> Option<AnyElement> {
    match lead {
        Lead::None => None,
        Lead::Status(status) => Some(status_label(*status)),
        Lead::Live => Some(
            div()
                .flex_none()
                .size(rpx(6.))
                .rounded_full()
                .bg(tokens::completed(cx))
                .into_any_element(),
        ),
        Lead::Terminal => Some(
            Icon::new(Lucide::SquareTerminal)
                .size(rpx(12.))
                .flex_none()
                .into_any_element(),
        ),
    }
}

fn style_thread_row(el: Stateful<Div>, look: &RowLook, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();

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
}

fn render_thread_detail(look: &RowLook, trailing: String, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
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
            let tip = detail_tooltip(busy, look.reply_speed.as_deref());
            el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        })
}

/// The turn state, then the open session's last reply speed when measured.
pub(super) fn detail_tooltip(busy: bool, reply_speed: Option<&str>) -> String {
    match reply_speed {
        Some(speed) => format!("{}\nLast reply: {speed}", turn_tooltip(busy)),
        None => turn_tooltip(busy).to_owned(),
    }
}

/// A session's project image, 20 px; a folder icon for a project without
/// one (see [`crate::project_icons`]).
pub(in crate::app) fn project_image(path: Option<std::path::PathBuf>, cx: &App) -> AnyElement {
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
