//! Rendering of session and agent thread rows.

use std::collections::HashMap;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::{Palette, list_row};

use super::super::ChatView;
use super::super::row_menu::{RowAction, RowTarget, agent_actions, session_actions};
use super::super::rpx;
use super::{icon_button, section_label, unix_now, unix_now_ms};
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
        let busy = crate::server::session_busy(self.attached_turn(), host, session);
        let mut actions = session_actions(
            session,
            open,
            self.session.main.is_running(),
            busy == Some(true),
        );
        let unloading = self.hosts.is_unloading(host, &session.session_id);
        if unloading {
            actions.retain(|action| *action != RowAction::Unload);
        }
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
        let (trailing, turn_busy) = if unloading {
            ("unloading…".into(), None)
        } else {
            session_trailing(session, busy, unix_now())
        };
        let lead = match (open, session.is_live()) {
            (true, _) => self
                .session_status(busy.unwrap_or_else(|| self.session.main.is_running()), cx)
                .map_or(Lead::None, Lead::Status),
            (false, true) => Lead::Live,
            (false, false) => Lead::None,
        };
        let look = RowLook {
            selected: open && self.session.child.is_none() && !self.body_view(),
            active: open,
            lead,
            two_lines: false,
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
                    icon_button(
                        ("stop-session", host),
                        Lucide::CircleStop,
                        "Stop session",
                        cx,
                    )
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

    pub(super) fn render_agent_rows(
        &self,
        host: usize,
        session: &SessionSummary,
        open: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let owner = self.session.selected.as_ref().filter(|_| open);
        let selected = self.session.child.as_ref().map(|c| c.id.as_str());
        let live = open.then_some(&self.agents);
        let agents = agent_rows(session, live, selected);
        let render = |agent: &Agent, depth, detail| {
            if let Some(owner) = owner
                && self.agents.get(&agent.id).is_some()
            {
                return self.live_agent_row(owner, agent, depth, detail, cx);
            }
            summary_agent_row(host, &session.session_id, agent, depth, detail, cx)
        };
        let mut rows: Vec<_> = agents
            .models
            .iter()
            .map(|&(agent, depth)| render(agent, depth, agent_detail(agent)))
            .collect();
        if !agents.jobs.is_empty() {
            rows.push(background_label(
                host,
                &session.session_id,
                agents.jobs.len(),
                cx,
            ));
            let now = unix_now_ms();
            rows.extend(
                agents
                    .job_details(now)
                    .map(|(job, detail)| render(job, 0, detail)),
            );
        }
        rows
    }

    fn live_agent_row(
        &self,
        owner: &super::super::hosts::Selected,
        agent: &Agent,
        depth: usize,
        detail: String,
        cx: &Context<Self>,
    ) -> AnyElement {
        let selected = self.session.child.as_ref().map(|c| c.id.as_str());
        let id = agent.id.clone();
        let is_selected = selected == Some(agent.id.as_str());
        let look = RowLook {
            selected: is_selected && !self.body_view(),
            active: is_selected,
            ..Default::default()
        };
        let row_id = format!("live-agent:{}:{}:{id}", owner.host, owner.session_id);
        let row = agent_row(row_id, agent, depth, look, detail, cx);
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
    }
}

pub(super) struct AgentRows<'a> {
    pub(super) models: Vec<(&'a Agent, usize)>,
    jobs: Vec<&'a Agent>,
}

impl<'a> AgentRows<'a> {
    fn job_details(&self, now: u64) -> impl Iterator<Item = (&'a Agent, String)> {
        let agents = self
            .models
            .iter()
            .map(|&(agent, _)| agent)
            .chain(self.jobs.iter().copied());
        let names: HashMap<_, _> = agents
            .map(|agent| (agent.id.as_str(), agent.name.as_str()))
            .collect();
        self.jobs
            .iter()
            .map(move |&job| (job, background_detail(job, &names, now)))
    }
}

/// Model agents form a tree; the flat job group keeps the merged list's order.
pub(super) fn agent_rows<'a>(
    session: &'a SessionSummary,
    live: Option<&'a agents::Agents>,
    selected: Option<&'a str>,
) -> AgentRows<'a> {
    let (jobs, models): (Vec<_>, Vec<_>) =
        visible_agents(session, live, selected).partition(|agent| agent.is_background());
    AgentRows {
        models: agents::tree_rows(models.into_iter()),
        jobs,
    }
}

pub(super) fn visible_agents<'a>(
    session: &'a SessionSummary,
    live: Option<&'a agents::Agents>,
    selected: Option<&'a str>,
) -> impl Iterator<Item = &'a Agent> {
    let summary = if session.running {
        session.agents.as_slice()
    } else {
        &[]
    };
    let active = live
        .into_iter()
        .flat_map(move |agents| agents.visible(selected));
    active.chain(agents::remaining_summary(summary, live))
}

fn background_detail(job: &Agent, names: &HashMap<&str, &str>, now: u64) -> String {
    let detail = job.background_detail(now);
    let parent = job.parent_id.as_deref().and_then(|id| names.get(id));
    match parent {
        Some(name) if !name.is_empty() => format!("{detail} · {name}"),
        _ => detail,
    }
}

fn background_label(host: usize, session_id: &str, count: usize, cx: &App) -> AnyElement {
    let text = if count == 1 {
        "1 background job".to_owned()
    } else {
        format!("{count} background jobs")
    };
    let selector = format!("background-jobs:{host}:{session_id}:{text}");
    section_label(text, cx)
        .pl(agent_indent(0))
        .debug_selector(move || selector.clone())
        .into_any_element()
}

fn summary_agent_row(
    host: usize,
    session_id: &str,
    agent: &Agent,
    depth: usize,
    detail: String,
    cx: &Context<ChatView>,
) -> AnyElement {
    let id = format!("agent:{host}:{session_id}:{}", agent.id);
    let session_id = session_id.to_owned();
    let agent_id = agent.id.clone();
    agent_row(id, agent, depth, RowLook::default(), detail, cx)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_session_agent(host, &session_id, agent_id.clone(), cx)
        }))
        .into_any_element()
}

fn agent_indent(depth: usize) -> Rems {
    rpx(8. + 12. * (1 + depth) as f32)
}

/// An agent row: status dot and name, with model activity or background detail below.
fn agent_row(
    id: String,
    agent: &Agent,
    depth: usize,
    look: RowLook,
    detail: String,
    cx: &App,
) -> Stateful<Div> {
    let look = RowLook {
        lead: agent_status(agent, cx).map_or(Lead::None, Lead::Status),
        two_lines: true,
        ..look
    };
    thread_row(id.clone().into(), look, agent.name.clone(), detail, cx)
        .debug_selector(move || id.clone())
        .cursor_pointer()
        .pl(agent_indent(depth))
}

/// "type · model · activity", without the parts the agent does not report.
fn agent_detail(agent: &Agent) -> String {
    let model = agent.model.as_deref().map_or("", model_name);
    [agent.agent_type.as_str(), model, agent.activity.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// How a session or agent row looks.
#[derive(Default)]
struct RowLook {
    /// Shown in the transcript now.
    selected: bool,
    /// The open session (or the shown agent): a brighter trailing text.
    active: bool,
    lead: Lead,
    /// The detail stands below the label, not at the row's end.
    two_lines: bool,
    /// Terminal session.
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

/// `busy` comes from [`crate::server::session_busy`].
pub(super) fn session_trailing(
    session: &SessionSummary,
    busy: Option<bool>,
    now: i64,
) -> (String, Option<bool>) {
    let (text, busy) = match (session.display_turn(), busy) {
        (Some(turn), Some(busy)) => {
            let (label, busy) = turn_label(turn, busy, now);
            (label, Some(busy))
        }
        _ => (age(session.last_active_seconds(), now), None),
    };
    (after_model(session.model.as_deref(), text), busy)
}

/// A session or agent row (`resolveThreadRowClassName`): lead, title and detail.
fn thread_row(
    id: SharedString,
    look: RowLook,
    label: String,
    trailing: String,
    cx: &App,
) -> Stateful<Div> {
    let lead = render_thread_lead(&look.lead, cx);
    let description = match &look.lead {
        // The dot shows the status by colour only.
        Lead::Status(status) => format!("{} · {trailing}", status.label),
        _ => trailing.clone(),
    };
    let name = SharedString::from(label.clone());
    let detail = render_thread_detail(&id, &look, trailing, cx);
    let label = div()
        .when(!look.two_lines, |el| el.flex_1())
        .min_w_0()
        .truncate()
        .debug_selector(|| format!("thread-label:{id}:{label}"))
        .child(label);
    let height = if look.two_lines { 36. } else { 28. };
    list_row(id, &Palette::of(cx), name, look.selected)
        .aria_description(description)
        .h(rpx(height))
        .w_full()
        .px_2()
        .gap_1p5()
        .text_xs()
        .text_color(thread_text(&look, cx))
        .when(look.selected, |el| el.font_weight(FontWeight::MEDIUM))
        .children(look.project)
        .children(lead)
        .map(|row| match look.two_lines {
            true => row.child(two_lines(label, detail)),
            false => row.child(label).child(detail),
        })
}

/// The label above its detail, in smaller text than a session row; each is cut
/// at the row's end.
fn two_lines(label: Div, detail: Stateful<Div>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .text_size(rems(0.6875))
        .line_height(rpx(16.))
        .child(label)
        .child(detail.text_size(rems(0.6875)).min_w_0().truncate())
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

fn thread_text(look: &RowLook, cx: &App) -> Hsla {
    match (look.selected, look.muted) {
        (true, _) => cx.theme().foreground,
        (false, true) => tokens::muted_title(cx),
        (false, false) => tokens::muted_text(cx),
    }
}

fn render_thread_detail(id: &str, look: &RowLook, trailing: String, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    div()
        .id("thread-detail")
        .debug_selector(|| format!("thread-detail:{id}:{trailing}"))
        .flex_none()
        .text_size(rems(0.75))
        .text_color(match (look.selected, look.active, look.turn_busy) {
            (true, _, Some(false)) => theme.foreground.opacity(0.65),
            (true, _, _) => theme.foreground.opacity(0.8),
            (false, true, None | Some(true)) => theme.foreground.opacity(0.72),
            _ => tokens::row_detail(cx),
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
