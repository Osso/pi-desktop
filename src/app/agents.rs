//! The agents sidebar: pick the main session or a child agent, read its
//! transcript, and steer it.

use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use crate::agents::Agent;
use crate::transcript::{Splice, Transcript};

/// A child agent's transcript, shown instead of the main one.
pub(super) struct ChildView {
    pub id: String,
    pub transcript: Transcript,
    /// A `get_agent_messages` request is in flight.
    loading: bool,
    /// The agent changed while loading; reload when the response arrives.
    stale: bool,
}

impl ChatView {
    /// Handle agent events and agent command responses; false for anything else.
    pub(super) fn on_agent_event(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        match event["type"].as_str() {
            Some("agent_updated") => {
                let changed = self.agents.update(&event["agent"]);
                if changed.is_some()
                    && changed.as_deref() == self.child.as_ref().map(|c| c.id.as_str())
                {
                    self.refresh_child(cx);
                }
                true
            }
            Some("response") => self.on_agent_response(event, cx),
            _ => false,
        }
    }

    fn on_agent_response(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        let command = event["command"].as_str().unwrap_or_default();
        if !matches!(command, "get_agents" | "get_agent_messages" | "steer_agent") {
            return false;
        }
        if command == "get_agent_messages" {
            self.child_loaded(event, cx);
            return true;
        }
        if event["success"].as_bool() != Some(true) {
            let error = event["error"].as_str().unwrap_or("unknown error");
            self.notice(format!("{command} failed: {error}"), true, cx);
            return true;
        }
        if command == "get_agents" {
            let agents = event["data"]["agents"].as_array().map(Vec::as_slice);
            self.agents.load(agents.unwrap_or_default());
        }
        true
    }

    /// Apply a `get_agent_messages` response if it is for the shown agent;
    /// responses for an agent no longer shown are dropped, errors included.
    fn child_loaded(&mut self, event: &Value, cx: &mut Context<Self>) {
        let Some(child) = self.child.as_mut() else {
            return;
        };
        if event["id"].as_str() != Some(messages_request_id(&child.id).as_str()) {
            return;
        }
        child.loading = false;
        let reload = std::mem::take(&mut child.stale);
        if event["success"].as_bool() == Some(true) {
            let messages = event["data"]["messages"].as_array().map(Vec::as_slice);
            let splices = child.transcript.load_messages(messages.unwrap_or_default());
            self.sync_rows(splices, cx);
        } else {
            let error = event["error"].as_str().unwrap_or("unknown error");
            self.notice(format!("get_agent_messages failed: {error}"), true, cx);
        }
        if reload {
            self.refresh_child(cx);
        }
    }

    fn refresh_child(&mut self, cx: &mut Context<Self>) {
        let Some(child) = self.child.as_mut() else {
            return;
        };
        if child.loading {
            child.stale = true;
            return;
        }
        child.loading = true;
        let command = json!({
            "type": "get_agent_messages",
            "id": messages_request_id(&child.id),
            "agentId": child.id,
        });
        self.send(command, cx);
    }

    pub(super) fn select_main(&mut self, cx: &mut Context<Self>) {
        self.select_agent(None, cx);
    }

    /// Show agent `id`'s transcript, or the main one for `None`.
    fn select_agent(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if id.as_deref() == self.child.as_ref().map(|c| c.id.as_str()) {
            return;
        }
        self.collapse_thinking();
        self.child = id.map(|id| ChildView {
            id,
            transcript: Transcript::default(),
            loading: false,
            stale: false,
        });
        let shown = Splice {
            range: 0..self.markdown.len(),
            count: self.shown().rows().len(),
        };
        self.sync_rows(vec![shown], cx);
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        self.refresh_child(cx);
        cx.notify();
    }

    /// Alt+0 shows the main session, Alt+1-9 an agent slot, as in the TUI.
    pub(super) fn select_slot(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let m = &keystroke.modifiers;
        if !m.alt || m.control || m.platform || m.shift {
            return false;
        }
        let Ok(slot) = keystroke.key.parse::<u64>() else {
            return false;
        };
        let target = match slot {
            0 => None,
            n => match self.agents.slot_target(n) {
                Some(agent) => Some(agent.id.clone()),
                None => return false,
            },
        };
        self.select_agent(target, cx);
        true
    }

    /// The shown child agent, if it is one.
    pub(super) fn shown_agent(&self) -> Option<&Agent> {
        self.agents.get(&self.child.as_ref()?.id)
    }

    /// Compact details for the selected agent, including its model when known.
    pub(super) fn render_agent_details(&self, cx: &App) -> Option<AnyElement> {
        let agent = self.shown_agent()?;
        let theme = cx.theme();
        let model = agent.model.as_deref().unwrap_or("model unavailable");
        let activity = if agent.activity.is_empty() {
            agent.lifecycle.as_str()
        } else {
            agent.activity.as_str()
        };
        Some(
            h_flex()
                .gap_3()
                .px_6()
                .py_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!(
                    "{} · {} · {} · {activity}",
                    agent.name, agent.agent_type, model
                ))
                .into_any_element(),
        )
    }

    /// Sidebar rows for the main session and its agents; None without agents.
    pub(super) fn render_agents(&self, cx: &mut Context<Self>) -> Option<Vec<AnyElement>> {
        if self.agents.list().is_empty() {
            return None;
        }
        let selected = self.child.as_ref().map(|c| c.id.as_str());
        let main = sidebar_item("agent-main", selected.is_none(), cx)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Main session"),
            )
            .on_click(cx.listener(|this, _, _, cx| this.select_agent(None, cx)));
        let agents = self.agents.list().iter().enumerate().map(|(ix, agent)| {
            let id = agent.id.clone();
            render_agent(
                agent,
                self.depth(agent),
                selected == Some(agent.id.as_str()),
                ix,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select_agent(Some(id.clone()), cx)))
            .into_any_element()
        });
        Some(
            std::iter::once(main.into_any_element())
                .chain(agents)
                .collect(),
        )
    }

    /// Nesting level of `agent` under other listed agents.
    fn depth(&self, agent: &Agent) -> usize {
        let mut depth = 0;
        let mut parent = agent.parent_id.as_deref();
        while let Some(found) = parent.and_then(|id| self.agents.get(id)) {
            depth += 1;
            parent = found.parent_id.as_deref();
            if depth > self.agents.list().len() {
                break;
            }
        }
        depth
    }
}

fn messages_request_id(agent_id: &str) -> String {
    format!("agent-messages:{agent_id}")
}

pub(super) fn sidebar_item(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    v_flex()
        .id(id)
        .gap_0p5()
        .px_2()
        .py_1p5()
        .rounded_md()
        .cursor_pointer()
        .text_sm()
        .when(selected, |el| {
            el.bg(theme.sidebar_accent)
                .text_color(theme.sidebar_accent_foreground)
        })
        .when(!selected, |el| el.hover(|el| el.bg(theme.list_hover)))
}

fn render_agent(agent: &Agent, depth: usize, selected: bool, ix: usize, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (mark, color) = match agent.lifecycle.as_str() {
        "completed" => (IconName::Check, theme.success),
        "failed" => (IconName::CircleX, theme.danger),
        "aborted" => (IconName::CircleX, theme.muted_foreground),
        "waiting_for_input" => (IconName::CircleAlert, theme.warning),
        _ => (IconName::LoaderCircle, theme.warning),
    };
    sidebar_item(("agent", ix), selected, cx)
        .pl(px(8. + 12. * depth as f32))
        .child(
            h_flex()
                .gap_2()
                .child(Icon::new(mark).small().text_color(color))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(agent.name.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(agent.agent_type.clone()),
                ),
        )
        .when(!agent.activity.is_empty(), |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(agent.activity.clone()),
            )
        })
}
