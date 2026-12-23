//! Child agents: pick the main session or a child agent (sidebar, Alt+0-9),
//! read its transcript, and steer it. The sidebar lists them (`app/sidebar.rs`).

use gpui_kit::component::h_flex;
use gpui_kit::*;
use gpui_widgets::Button;
use serde_json::{Value, json};

use super::ChatView;

mod state;
use crate::agents::{Agent, Agents, LiveActivity};
use crate::theme::tokens;
use crate::transcript::{BackgroundJob, Splice, Transcript};
pub(super) use state::AgentSyncState;

/// A child agent's transcript, shown instead of the main one.
pub(super) struct ChildView {
    pub id: String,
    pub transcript: Transcript,
    /// Context usage from this child's last accepted transcript reply.
    pub context_percent: Option<f64>,
    pub background: super::child_background::ChildBackground,
    /// The `get_agent_messages` request whose response this view can accept.
    pending_request: Option<String>,
    /// A job link targets this call once the parent history arrives.
    reveal_call: Option<String>,
    /// The agent changed while loading; reload when the response arrives.
    stale: bool,
}

impl ChatView {
    /// Handle agent events and agent command responses; false for anything else.
    pub(super) fn on_agent_event(&mut self, event: &mut Value, cx: &mut Context<Self>) -> bool {
        match event["type"].as_str() {
            Some("agent_updated") => {
                self.queue_agent_update(event["agent"].take(), cx);
                true
            }
            Some("response") => self.on_agent_response(event, cx),
            _ => false,
        }
    }

    /// Agents report activity many times a second; apply their updates, and
    /// reload the shown agent's transcript, at most once per `AGENT_REFRESH`.
    fn queue_agent_update(&mut self, snapshot: Value, cx: &mut Context<Self>) {
        self.agent_sync.agent_updates.push(snapshot);
        if self.agent_sync.agent_refresh.is_some() {
            return;
        }
        self.agent_sync.agent_refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AGENT_REFRESH).await;
            let _ = this.update(cx, |this, cx| this.apply_agent_updates(cx));
        }));
    }

    pub(super) fn apply_agent_updates(&mut self, cx: &mut Context<Self>) {
        self.agent_sync.agent_refresh = None;
        let shown = self.session.child.as_ref().map(|c| c.id.as_str());
        if apply_queued_updates(&mut self.agents, &mut self.agent_sync.agent_updates, shown) {
            self.sync_background_job_status(cx);
            self.refresh_child(cx);
        }
        cx.notify();
    }

    /// Handle a response to an agent command; false when `event` is not one.
    fn on_agent_response(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        let command = event["command"].as_str().unwrap_or_default();
        match command {
            "detach_agent_tool" => self.child_background_reply(event, cx),
            "get_agent_messages" => self.child_loaded(event, cx),
            "get_agents" => self.on_agent_list(event, cx),
            "steer_agent" => {
                if let Some(error) = response_error(event) {
                    self.report_unsent_steer(error, cx);
                }
            }
            "call_tool" => {
                if let Some(error) = response_error(event) {
                    self.notice(format!("{command} failed: {error}"), true, cx);
                } else {
                    let (text, error) = tool_result_text(&event["data"]["result"]);
                    self.notice(text, error, cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Load a `get_agents` list, then open the child a click or recovery was waiting for.
    fn on_agent_list(&mut self, event: &Value, cx: &mut Context<Self>) {
        if let Some(error) = response_error(event) {
            self.clear_superseded_child_read();
            self.notice(format!("get_agents failed: {error}"), true, cx);
            return;
        }
        let Some(agents) = event["data"]["agents"].as_array() else {
            self.clear_superseded_child_read();
            self.notice("get_agents returned no agents array".into(), true, cx);
            return;
        };
        if let Some(id) = self.apply_agent_list(agents, cx) {
            self.notice_missing_agent(&id, cx);
        }
    }

    pub(super) fn notice_missing_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        self.notice(format!("Agent {id} is no longer listed."), false, cx);
    }

    /// Apply membership before requesting history so that the request covers this revision.
    pub(super) fn apply_agent_list(
        &mut self,
        agents: &[Value],
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let shown_changed = self.load_agent_list(agents);
        self.sync_background_job_status(cx);
        if let Some(target) = self.session.pending_agent.take() {
            if self.agents.get(&target).is_none() {
                self.select_main(cx);
                return Some(target);
            }
            self.select_pending_child(target, cx);
        } else if shown_changed {
            self.refresh_child(cx);
        }
        None
    }

    /// Apply older updates before the list replaces membership. Only refresh a retained child.
    fn load_agent_list(&mut self, snapshots: &[Value]) -> bool {
        self.agent_sync.agent_refresh = None;
        let shown = self.session.child.as_ref().map(|child| child.id.as_str());
        let queued_change =
            apply_queued_updates(&mut self.agents, &mut self.agent_sync.agent_updates, shown);
        let previous = self.agents.load(snapshots);
        let Some(current) = shown.and_then(|id| self.agents.get(id)) else {
            return false;
        };
        // First discovery on attach already has a child history request.
        queued_change || previous.get(&current.id).is_some_and(|old| old != current)
    }

    /// A failed recovery lookup cannot complete a read from the old attachment.
    fn clear_superseded_child_read(&mut self) {
        let target = self.session.pending_agent.take();
        if let Some(child) = &mut self.session.child
            && Some(child.id.as_str()) == target.as_deref()
        {
            child.pending_request = None;
            child.stale = false;
        }
    }

    /// Apply a `get_agent_messages` response if it is for the shown agent;
    /// responses for an agent no longer shown are dropped, errors included.
    fn child_loaded(&mut self, event: &Value, cx: &mut Context<Self>) {
        let Some(child) = self.session.child.as_mut() else {
            return;
        };
        let Some(pending) = child.pending_request.as_deref() else {
            return;
        };
        if event["id"].as_str() != Some(pending) {
            return;
        }
        child.pending_request = None;
        child.background.call_ids.clear();
        let reload = std::mem::take(&mut child.stale);
        if event["success"] != true {
            let error = event["error"].as_str().unwrap_or("unknown error");
            self.child_read_error(format!("get_agent_messages failed: {error}"), cx);
        } else if let Some(messages) = event["data"]["messages"].as_array() {
            let splices = Self::load_child_messages(child, &self.agents, &event["data"], messages);
            let reveal = child.reveal_call.take();
            self.drop_received_steers();
            self.sync_rows(splices, cx);
            let ended = self.shown_agent().is_some_and(|agent| !agent.is_active());
            if ended && !reload {
                self.return_unread_steers(cx);
            }
            if let Some(call) = reveal {
                self.reveal_job_call(call, cx);
            }
            self.schedule_background_poll(cx);
        } else {
            self.child_read_error("get_agent_messages returned no messages array".into(), cx);
        }
        if reload {
            self.refresh_child(cx);
        }
    }

    fn child_read_error(&mut self, message: String, cx: &mut Context<Self>) {
        // Keep polling the running job without appending the same notice every tick.
        if self.agent_sync.background_poll.is_some()
            && matches!(self.shown().rows().last(), Some(crate::transcript::Row::Notice { text, error: true }) if text == &message)
        {
            log::warn!("{message}");
            return;
        }
        self.notice(message, true, cx);
    }

    fn load_child_messages(
        child: &mut ChildView,
        agents: &Agents,
        data: &Value,
        messages: &[Value],
    ) -> Vec<Splice> {
        child.context_percent = data["contextUsage"]["percent"].as_f64();
        let mut splices = child.transcript.load_messages(messages);
        let agent = agents.get(&child.id);
        if let Some(LiveActivity::Tool {
            call_id,
            started_ms,
            ..
        }) = agent.and_then(|a| a.live.as_ref())
        {
            splices.extend(child.transcript.resume_call(call_id, *started_ms));
        }
        if let Some(job) = agent.and_then(|a| BackgroundJob::from_data(data, &a.lifecycle)) {
            splices.extend(child.transcript.set_background_job(job));
        }
        child.background.read_targets(data, &child.transcript);
        splices
    }

    /// Poll a shown running background job every `AGENT_REFRESH`: its
    /// snapshot revision may not change while its output grows, so the
    /// agent-update reload alone never fires. The loop stops when the
    /// agent is no longer a running background job (completed, failed,
    /// aborted, view switched) or when no job is shown.
    pub(super) fn schedule_background_poll(&mut self, cx: &mut Context<Self>) {
        if self.agent_sync.background_poll.is_some() || !self.shown_background_job_running() {
            return;
        }
        self.agent_sync.background_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AGENT_REFRESH).await;
                let alive = this.update(cx, |this, cx| {
                    let running = this.shown_background_job_running();
                    if !running {
                        this.agent_sync.background_poll = None;
                    } else if this
                        .session
                        .child
                        .as_ref()
                        .is_some_and(|child| child.pending_request.is_none())
                    {
                        this.refresh_child(cx);
                    }
                    running
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    fn shown_background_job_running(&self) -> bool {
        let (Some(child), Some(selected)) = (&self.session.child, &self.session.selected) else {
            return false;
        };
        if self.body_view() || self.hosts.list[selected.host].attachment().is_none() {
            return false;
        }
        child.transcript.background_job_running()
            && self
                .agents
                .get(&child.id)
                .is_some_and(|agent| agent.is_active())
    }

    fn refresh_child(&mut self, cx: &mut Context<Self>) {
        if self.session.pending_agent.is_none() {
            self.request_child_history(false, cx);
        }
    }

    /// A recovery lookup can delay history reads, but not a known terminal status.
    fn sync_background_job_status(&mut self, cx: &mut Context<Self>) {
        if let Some(child) = &mut self.session.child
            && child.transcript.background_job_running()
            && let Some(agent) = self.agents.get(&child.id)
            && let Some(splice) = child.transcript.finish_background_job(&agent.lifecycle)
        {
            self.agent_sync.background_poll = None;
            self.sync_rows(vec![splice], cx);
        }
    }

    fn request_child_history(&mut self, retry: bool, cx: &mut Context<Self>) {
        let (Some(child), Some(selected)) = (&mut self.session.child, &self.session.selected)
        else {
            return;
        };
        if child.pending_request.is_some() {
            child.stale = true;
            return;
        }
        self.agent_sync.child_request_sequence += 1;
        let id = format!("agent-messages:{}", self.agent_sync.child_request_sequence);
        let command = json!({
            "type": "get_agent_messages",
            "id": id,
            "agentId": child.id,
        });
        let sent = if retry {
            self.hosts.retry_child_read(selected.host, command)
        } else {
            self.hosts.attach_read(selected.host, command)
        };
        if matches!(sent, Ok(true)) {
            child.pending_request = Some(id);
        }
        self.after_request(sent.map(|_| ()), cx);
    }

    fn select_pending_child(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(child) = self.session.child.as_mut().filter(|child| child.id == id) {
            let retry = child.pending_request.take().is_some();
            child.stale = false;
            self.request_child_history(retry, cx);
        } else {
            self.select_agent(Some(id), cx);
        }
    }

    pub(super) fn select_main(&mut self, cx: &mut Context<Self>) {
        self.session.pending_agent = None;
        self.select_agent(None, cx);
    }

    /// Show agent `id`'s transcript, or the main one for `None`.
    pub(super) fn select_agent(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if id.as_deref() == self.session.child.as_ref().map(|c| c.id.as_str()) {
            return;
        }
        self.agent_sync.background_poll = None;
        self.cancel_message_rollback();
        self.collapse_thinking();
        if let Some(selected) = &self.session.selected
            && let Some(request) = self
                .session
                .child
                .as_ref()
                .and_then(|c| c.pending_request.as_deref())
        {
            self.hosts.leave_child_read(selected.host, request);
        }
        self.session.child = id.map(|id| ChildView {
            id,
            transcript: Transcript::default(),
            context_percent: None,
            background: Default::default(),
            pending_request: None,
            reveal_call: None,
            stale: false,
        });
        let shown = Splice {
            range: 0..self.row_display.markdown.len(),
            count: self.shown().rows().len(),
        };
        self.sync_rows(vec![shown], cx);
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        self.refresh_child(cx);
        cx.notify();
    }

    /// An explicit sidebar or keyboard selection also leaves the current page.
    pub(super) fn open_agent_transcript(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        if self.session.selected.is_none() {
            return;
        }
        if target != self.session.pending_agent {
            self.session.pending_agent = None;
        }
        self.composer.focus_after_navigation |=
            !matches!(self.view, super::View::Transcript) || self.picker.is_some();
        self.view = super::View::Transcript;
        self.picker = None;
        self.select_agent(target, cx);
        cx.notify();
    }

    /// Alt+0 shows the main session, Alt+1-9 an agent slot, as in the TUI.
    pub(super) fn select_slot(&mut self, slot: u64, cx: &mut Context<Self>) {
        let target = match slot {
            0 => None,
            n => match self.agents.slot_target(n) {
                Some(agent) => Some(agent.id.clone()),
                None => return,
            },
        };
        self.open_agent_transcript(target, cx);
    }

    /// Recheck the child when a menu item is picked; the menu can outlive it.
    pub(super) fn set_child_effort(&mut self, id: &str, level: &str, cx: &mut Context<Self>) {
        if self.agents.get(id).is_some_and(Agent::can_set_effort) {
            self.send(set_agent_thinking_command(id, level), cx);
        }
    }

    /// The shown child agent, if it is one.
    pub(super) fn shown_agent(&self) -> Option<&Agent> {
        self.agents.get(&self.session.child.as_ref()?.id)
    }

    fn open_job_call(&mut self, job_id: &str, cx: &mut Context<Self>) {
        let Some(job) = self.shown_agent().filter(|job| job.id == job_id) else {
            return;
        };
        let Some(call) = job.background_call.clone() else {
            return;
        };
        let parent = job.parent_id.clone().filter(|id| id != "main");
        self.open_agent_transcript(parent, cx);
        if let Some(child) = &mut self.session.child {
            child.reveal_call = Some(call);
        } else {
            self.reveal_job_call(call, cx);
        }
    }

    fn reveal_job_call(&mut self, call: String, cx: &mut Context<Self>) {
        let rows = self.shown().rows();
        let Some(ix) = rows
            .iter()
            .position(|row| matches!(row, crate::transcript::Row::Tool(t) if t.id == call))
        else {
            self.notice(
                "The original call is not in this transcript.".into(),
                false,
                cx,
            );
            return;
        };
        let group = crate::worklog::affected_range(rows, ix + 1..ix + 1);
        self.row_display
            .expanded
            .insert(format!("group:{}", group.start));
        self.row_display.expanded.insert(call);
        self.refresh_row_layout(group.clone(), group.len(), cx);
        self.scroller.update(cx, |s, cx| s.scroll_to_item(ix, cx));
    }

    fn job_link(&self, agent: &Agent, cx: &mut Context<Self>) -> Option<AnyElement> {
        agent.background_call.as_ref()?;
        let name = match agent.parent_id.as_deref()? {
            "main" => "main session",
            parent => &self.agents.get(parent)?.name,
        };
        let id = agent.id.clone();
        Some(
            div()
                .debug_selector(|| "job-source".to_owned())
                .child(
                    Button::new("job-source")
                        .ghost()
                        .xsmall()
                        .label(format!("Show call in {name}"))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_job_call(&id, cx))),
                )
                .into_any_element(),
        )
    }

    /// Compact details for the selected agent, including its model when known.
    pub(super) fn render_agent_details(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let agent = self.shown_agent()?;
        let details = self.agent_details(agent);
        Some(
            h_flex()
                .gap_3()
                .px_6()
                .py_1()
                .text_xs()
                .text_color(tokens::muted_text(cx))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .debug_selector(|| format!("agent-detail-{details}"))
                        .child(details),
                )
                .children(self.job_link(agent, cx))
                .into_any_element(),
        )
    }

    fn agent_details(&self, agent: &Agent) -> String {
        if agent.agent_type == "background" {
            return format!("{} · background job · {}", agent.name, agent.lifecycle);
        }
        let model = agent.model.as_deref().unwrap_or("model unavailable");
        let activity = if let Some(job) = self
            .agents
            .visible(None)
            .find(|a| a.agent_type == "background" && a.parent_id.as_ref() == Some(&agent.id))
        {
            format!("running: {}", job.name)
        } else if agent.activity.is_empty() {
            agent.lifecycle.clone()
        } else {
            agent.activity.clone()
        };
        format!(
            "{} · {} · {model} · {activity}",
            agent.name, agent.agent_type
        )
    }

    /// Open session `session_id` of machine `host`, then show agent
    /// `agent_id` once the session's agents load.
    pub(super) fn open_session_agent(
        &mut self,
        host: usize,
        session_id: &str,
        agent_id: String,
        cx: &mut Context<Self>,
    ) {
        self.open_session(host, session_id, cx);
        if self.is_open(host, session_id) {
            self.session.pending_agent = Some(agent_id);
        }
    }
}

const AGENT_REFRESH: std::time::Duration = std::time::Duration::from_secs(3);

/// Apply the queued `agent_updated` snapshots; true when agent `shown` changed.
fn apply_queued_updates(agents: &mut Agents, queued: &mut Vec<Value>, shown: Option<&str>) -> bool {
    let mut shown_changed = false;
    for snapshot in queued.drain(..) {
        if agents.update(&snapshot) && snapshot["id"].as_str() == shown {
            shown_changed = true;
        }
    }
    shown_changed
}

/// Forget the agents of the session being left: its list and the updates
/// still queued for it, which would otherwise land in the next session's list.
pub(super) fn clear_session_agents(agents: &mut Agents, queued: &mut Vec<Value>) {
    *agents = Agents::default();
    queued.clear();
}

/// The frame for `text` typed while child agent `agent_id` is shown: the
/// TUI's path, which pi records in the child as user input.
pub(super) fn steer_agent_command(agent_id: &str, text: &str) -> Value {
    json!({"type": "steer_agent", "agentId": agent_id, "message": text})
}

/// pi's `call_tool` RPC with one of the TUI's agent tools.
fn agent_tool_command(tool: &str, params: Value) -> Value {
    json!({"type": "call_tool", "toolName": tool, "params": params})
}

/// Give child agent `agent_id` the model of a picked `set_model` command.
pub(super) fn set_agent_model_command(agent_id: &str, set_model: &Value) -> Value {
    agent_tool_command(
        "set_agent_model",
        json!({"agentId": agent_id, "provider": set_model["provider"], "modelId": set_model["modelId"]}),
    )
}

/// Set child agent `agent_id`'s thinking level (pi clamps it to its model's).
pub(super) fn set_agent_thinking_command(agent_id: &str, level: &str) -> Value {
    agent_tool_command(
        "set_agent_model",
        json!({"agentId": agent_id, "thinkingLevel": level}),
    )
}

pub(super) fn close_agent_command(agent_id: &str) -> Value {
    agent_tool_command("close_agent", json!({"agentId": agent_id}))
}

/// The error of a failed response, "unknown error" when it names none.
fn response_error(event: &Value) -> Option<&str> {
    (event["success"].as_bool() != Some(true))
        .then(|| event["error"].as_str().unwrap_or("unknown error"))
}

/// A `call_tool` result's text, and whether the tool failed.
fn tool_result_text(result: &Value) -> (String, bool) {
    let text = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (text, result["isError"] == true)
}

#[cfg(test)]
mod tests;
