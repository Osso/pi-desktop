//! Child agents: pick the main session or a child agent (sidebar, Alt+0-9),
//! read its transcript, and steer it. The sidebar lists them (`app/sidebar.rs`).

use gpui_kit::component::h_flex;
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;

mod state;
use crate::agents::{Agent, Agents, LiveActivity};
use crate::theme::tokens;
use crate::transcript::{Splice, Transcript};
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
            "steer_agent" | "call_tool" => {
                if let Some(error) = response_error(event) {
                    self.notice(format!("{command} failed: {error}"), true, cx);
                } else if command == "call_tool" {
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
        let pending_agent = self.session.pending_agent.take();
        if let Some(error) = response_error(event) {
            self.clear_superseded_child_read(pending_agent.as_deref());
            self.notice(format!("get_agents failed: {error}"), true, cx);
            return;
        }
        let Some(agents) = event["data"]["agents"].as_array() else {
            self.clear_superseded_child_read(pending_agent.as_deref());
            self.notice("get_agents returned no agents array".into(), true, cx);
            return;
        };
        let shown_changed = self.load_agent_list(agents);
        if let Some(target) = pending_agent {
            match self.agents.get(&target) {
                Some(_) => self.select_pending_child(target, cx),
                None => {
                    self.select_main(cx);
                    self.notice(format!("Agent {target} is no longer listed."), false, cx);
                }
            }
        } else if shown_changed {
            self.refresh_child(cx);
        }
    }

    /// Apply older updates before the list replaces membership. Only refresh a retained child.
    fn load_agent_list(&mut self, snapshots: &[Value]) -> bool {
        self.agent_sync.agent_refresh = None;
        let shown = self.session.child.as_ref().map(|child| child.id.as_str());
        let previous = shown.and_then(|id| self.agents.get(id)).cloned();
        let queued_change =
            apply_queued_updates(&mut self.agents, &mut self.agent_sync.agent_updates, shown);
        self.agents.load(snapshots);
        let Some(current) = shown.and_then(|id| self.agents.get(id)) else {
            return false;
        };
        // First discovery on attach already has a child history request.
        queued_change || previous.as_ref().is_some_and(|old| old != current)
    }

    /// A failed recovery lookup cannot complete a read from the old attachment.
    fn clear_superseded_child_read(&mut self, target: Option<&str>) {
        if let Some(child) = &mut self.session.child
            && Some(child.id.as_str()) == target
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
            self.notice(format!("get_agent_messages failed: {error}"), true, cx);
        } else if let Some(messages) = event["data"]["messages"].as_array() {
            let splices = Self::load_child_messages(child, &self.agents, &event["data"], messages);
            self.sync_rows(splices, cx);
        } else {
            self.notice(
                "get_agent_messages returned no messages array".into(),
                true,
                cx,
            );
        }
        if reload {
            self.refresh_child(cx);
        }
    }

    fn load_child_messages(
        child: &mut ChildView,
        agents: &Agents,
        data: &Value,
        messages: &[Value],
    ) -> Vec<Splice> {
        child.context_percent = data["contextUsage"]["percent"].as_f64();
        let mut splices = child.transcript.load_messages(messages);
        let running = agents.get(&child.id).and_then(|agent| match &agent.live {
            Some(LiveActivity::Tool {
                call_id,
                started_ms,
                ..
            }) => child.transcript.resume_call(call_id, *started_ms),
            _ => None,
        });
        splices.extend(running);
        child.background.read_targets(data, &child.transcript);
        splices
    }

    fn refresh_child(&mut self, cx: &mut Context<Self>) {
        if self.session.pending_agent.is_none() {
            self.request_child_history(false, cx);
        }
    }

    fn request_child_history(&mut self, retry: bool, cx: &mut Context<Self>) {
        let Some(child) = self.session.child.as_mut() else {
            return;
        };
        if child.pending_request.is_some() {
            child.stale = true;
            return;
        }
        self.agent_sync.child_request_sequence += 1;
        let id = format!("agent-messages:{}", self.agent_sync.child_request_sequence);
        child.pending_request = Some(id.clone());
        let command = json!({
            "type": "get_agent_messages",
            "id": id,
            "agentId": child.id,
        });
        if retry && let Some(selected) = &self.session.selected {
            let sent = self.hosts.retry_child_read(selected.host, command);
            self.after_request(sent, cx);
        } else {
            self.send_attach_read(command, cx);
        }
    }

    pub(super) fn select_pending_child(&mut self, id: String, cx: &mut Context<Self>) {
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
        self.open_agent_transcript(target, cx);
        true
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

    /// Compact details for the selected agent, including its model when known.
    pub(super) fn render_agent_details(&self, cx: &App) -> Option<AnyElement> {
        let agent = self.shown_agent()?;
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
                .text_color(tokens::muted_text(cx))
                .child(format!(
                    "{} · {} · {} · {activity}",
                    agent.name, agent.agent_type, model
                ))
                .into_any_element(),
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
pub(super) fn steer_agent_command(agent_id: &str, text: String) -> Value {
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
mod tests {
    use super::{
        Agents, apply_queued_updates, clear_session_agents, close_agent_command,
        set_agent_model_command, set_agent_thinking_command, steer_agent_command, tool_result_text,
    };
    use serde_json::json;

    fn snapshot(id: &str, revision: u64) -> serde_json::Value {
        json!({"id": id, "displayName": "helper", "agentType": "implement",
            "lifecycle": "running", "revision": revision})
    }

    #[test]
    fn queued_updates_of_the_left_session_do_not_reach_the_next_one() {
        // Session A's sub-agent reports activity; the update waits for the 3 s flush.
        let mut agents = Agents::default();
        let mut queued = vec![snapshot("agent_a", 1)];
        // The user opens session B before the flush.
        clear_session_agents(&mut agents, &mut queued);
        agents.load(&[snapshot("agent_b", 1)]);
        assert!(!apply_queued_updates(&mut agents, &mut queued, None));
        let ids: Vec<&str> = agents.list().iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["agent_b"]);
    }

    #[test]
    fn queued_updates_apply_and_report_a_change_of_the_shown_agent() {
        let mut agents = Agents::default();
        agents.load(&[snapshot("agent_1", 1), snapshot("agent_2", 1)]);
        let mut queued = vec![snapshot("agent_2", 2)];
        assert!(!apply_queued_updates(
            &mut agents,
            &mut queued,
            Some("agent_1")
        ));
        assert!(queued.is_empty());
        queued.push(snapshot("agent_1", 0));
        assert!(!apply_queued_updates(
            &mut agents,
            &mut queued,
            Some("agent_1")
        ));
        queued.push(snapshot("agent_1", 2));
        assert!(apply_queued_updates(
            &mut agents,
            &mut queued,
            Some("agent_1")
        ));
    }

    #[gpui_kit::test]
    fn agent_shortcuts_show_the_requested_transcript_from_session_search(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        cx.update(crate::app::picker::bind_keys);
        chat.update(cx, |chat, _| {
            chat.links.clear();
            chat.agents.load(&[snapshot("helper", 1)]);
        });
        draw(cx, window);
        for (key, target) in [("alt-1", Some("helper")), ("alt-0", None), ("alt-0", None)] {
            cx.simulate_keystrokes(window, "ctrl-l");
            draw(cx, window);
            chat.read_with(cx, |chat, _| assert!(chat.sessions_view().is_some()));
            cx.simulate_keystrokes(window, key);
            draw(cx, window);
            chat.update(cx, |chat, _| {
                assert!(
                    matches!(chat.view, crate::app::View::Transcript),
                    "{key} left search open"
                );
                assert_eq!(
                    chat.session.child.as_ref().map(|child| child.id.as_str()),
                    target
                );
                let frames = chat.hosts.take_outbox(0);
                let reads: Vec<_> = frames
                    .iter()
                    .filter(|f| f["command"]["type"] == "get_agent_messages")
                    .map(|f| f["command"]["agentId"].as_str().unwrap())
                    .collect();
                assert_eq!(reads, target.into_iter().collect::<Vec<_>>());
            });
        }
    }

    #[gpui_kit::test]
    fn selecting_main_cancels_a_child_open_waiting_for_the_agent_list(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.refresh_session_metadata(cx);
            chat.open_session_agent(0, "s1", "helper".into(), cx);
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "alt-0");
        chat.update(cx, |chat, cx| {
            let frames = chat.hosts.take_outbox(0);
            let request = frames.iter().find(|f| f["command"]["type"] == "get_agents").unwrap();
            chat.apply_rpc(json!({"id":request["command"]["id"], "type":"response", "command":"get_agents", "success":true, "data":{"agents":[snapshot("helper", 1)]}}), cx);
            assert!(chat.agents.get("helper").is_some(), "the sidebar still refreshes");
            assert!(chat.session.child.is_none(), "a late reply reopened the child after Alt+0");
            assert!(!chat.hosts.take_outbox(0).iter().any(|f| f["command"]["type"] == "get_agent_messages"));
        });
    }

    #[gpui_kit::test]
    fn leaving_a_session_cancels_its_agent_refresh_timer(cx: &mut gpui_kit::TestAppContext) {
        let (_, chat) = crate::app::tests::open_chat(cx);
        let tick = |cx: &mut gpui_kit::TestAppContext| {
            cx.run_until_parked();
            cx.background_executor
                .advance_clock(super::AGENT_REFRESH / 2);
            cx.run_until_parked();
        };
        chat.update(cx, |chat, cx| {
            chat.apply_rpc(
                json!({"type":"agent_updated", "agent":snapshot("old", 1)}),
                cx,
            )
        });
        tick(cx);
        chat.update(cx, |chat, cx| {
            chat.reset_session_view(cx);
            let mut agent = snapshot("new", 1);
            agent["model"] = json!({"modelId":"child-model", "thinkingLevel":"high"});
            agent["currentActivity"] =
                json!({"phase":"tool", "toolName":"read", "detail":"café.md"});
            chat.apply_rpc(json!({"type":"agent_updated", "agent":agent}), cx);
        });
        tick(cx);
        chat.read_with(cx, |chat, _| {
            assert!(
                chat.agents.list().is_empty(),
                "the old deadline published the new agent"
            )
        });
        tick(cx);
        chat.read_with(cx, |chat, _| {
            assert_eq!(
                chat.agents
                    .list()
                    .iter()
                    .map(|a| a.id.as_str())
                    .collect::<Vec<_>>(),
                ["new"]
            );
            let agent = chat.agents.get("new").unwrap();
            assert_eq!(agent.thinking_level.as_deref(), Some("high"));
            assert_eq!(agent.activity, "read: café.md");
        });
    }

    #[gpui_kit::test]
    fn reopening_a_child_ignores_the_transcript_from_its_previous_visit(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let open_child = |chat: &mut super::ChatView, cx: &mut gpui_kit::Context<super::ChatView>| {
                chat.select_agent(Some("helper".into()), cx);
                chat.hosts.take_outbox(0).into_iter().find(|f| f["command"]["type"] == "get_agent_messages").unwrap()["command"]["id"].clone()
            };
            let first = open_child(chat, cx);
            chat.select_main(cx);
            let second = open_child(chat, cx);
            for (id, text) in [(second, "current"), (first, "outdated")] {
                chat.apply_rpc(json!({"type":"response","command":"get_agent_messages","id":id,"success":true,"data":{"messages":[{"role":"assistant","content":[{"type":"text","text":text}]}]}}), cx);
            }
            assert_eq!(chat.shown().rows(), [crate::transcript::Row::Text("current".into())]);
        });
    }

    #[gpui_kit::test]
    fn leaving_a_child_suppresses_recovery_for_its_late_rejection(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let mut reads = Vec::new();
            for id in ["cedar", "maple", "cedar"] {
                chat.select_agent(Some(id.into()), cx);
                reads.push(chat.hosts.take_outbox(0).into_iter().find(|f| f["command"]["type"] == "get_agent_messages").unwrap());
            }
            let reject = |request: &serde_json::Value| json!({"type":"response","id":request["id"],"command":"session_rpc","success":false,"error":{"code":"not_attached","message":"Not attached"}});
            for old in &reads[..2] {
                assert!(chat.hosts.receive(0, reject(old)).is_empty());
                assert!(chat.hosts.take_outbox(0).is_empty());
            }
            chat.hosts.receive(0, reject(&reads[2]));
            let recovery = chat.hosts.take_outbox(0);
            assert_eq!(recovery.len(), 1);
            assert_eq!(recovery[0]["type"], "attach_session");
            chat.select_main(cx);
            let result=json!({"type":"response","id":recovery[0]["id"],"command":"attach_session","success":true,"data":{"mode":"control","runtimeInstanceId":"r1","firstSequence":1,"snapshot":{"get_messages":{"messages":[]},"get_agents":{"agents":[]}}}});
            chat.hosts.receive(0, result);
            assert!(chat.hosts.take_outbox(0).is_empty(), "the abandoned child read was retried");
        });
    }

    #[gpui_kit::test]
    fn malformed_refreshes_preserve_the_child_list_and_transcript(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::transcript::Row;
        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let list = |agents| json!({"type":"response", "command":"get_agents", "success":true, "data":agents});
            chat.apply_rpc(list(json!({"agents":[snapshot("helper", 1)]})), cx);
            chat.apply_rpc(list(json!({})), cx);
            assert!(chat.agents.get("helper").is_some());
            assert!(matches!(chat.shown().rows().last(), Some(Row::Notice { error: true, .. })));
            chat.select_agent(Some("helper".into()), cx);
            let reply = |chat: &mut super::ChatView, data, cx: &mut gpui_kit::Context<super::ChatView>| {
                let frames = chat.hosts.take_outbox(0);
                let request = frames.iter().find(|f| f["command"]["type"] == "get_agent_messages").unwrap();
                chat.apply_rpc(json!({"type":"response", "command":"get_agent_messages", "id":request["command"]["id"], "success":true, "data":data}), cx);
            };
            reply(chat, json!({"messages":[{"role":"assistant", "content":[{"type":"text", "text":"draft report"}]}]}), cx);
            assert_eq!(chat.shown().rows(), [Row::Text("draft report".into())]);
            chat.refresh_child(cx);
            reply(chat, json!({"messages":{}}), cx);
            assert!(matches!(chat.shown().rows(), [Row::Text(text), Row::Notice { error:true, .. }] if text == "draft report"));
            chat.refresh_child(cx);
            reply(chat, json!({"messages":[]}), cx);
            assert!(chat.shown().rows().is_empty());
            chat.apply_rpc(list(json!({"agents":[]})), cx);
            assert!(chat.agents.list().is_empty());
        });
    }

    #[gpui_kit::test]
    fn a_replayed_agent_snapshot_does_not_reload_the_open_child(cx: &mut gpui_kit::TestAppContext) {
        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let agent = snapshot("helper", 7);
            chat.agents.load(std::slice::from_ref(&agent));
            chat.select_agent(Some("helper".into()), cx);
            let sent = chat.hosts.take_outbox(0);
            let request = sent.iter().find(|f| f["command"]["type"] == "get_agent_messages").unwrap();
            chat.apply_rpc(json!({"type":"response", "command":"get_agent_messages", "id": request["command"]["id"], "success":true, "data":{"messages":[]}}), cx);
        });
        for (revision, expected_requests) in [(7, 0), (8, 1)] {
            chat.update(cx, |chat, cx| {
                chat.apply_rpc(
                    json!({"type":"agent_updated", "agent":snapshot("helper", revision)}),
                    cx,
                )
            });
            cx.run_until_parked();
            cx.background_executor.advance_clock(super::AGENT_REFRESH);
            cx.run_until_parked();
            let sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
            assert_eq!(
                sent.iter()
                    .filter(|f| f["command"]["type"] == "get_agent_messages"
                        && f["command"]["agentId"] == "helper")
                    .count(),
                expected_requests,
                "revision {revision}"
            );
        }
    }

    #[test]
    fn text_typed_into_a_child_agent_is_sent_as_steer_agent_with_the_typed_text() {
        let typed = "I think we can just drop `pi Desktop` text";
        assert_eq!(
            steer_agent_command("agent_7", typed.to_owned()),
            json!({"type": "steer_agent", "agentId": "agent_7", "message": typed})
        );
    }

    #[test]
    fn sub_agent_menu_items_call_the_tui_agent_tools() {
        let picked = json!({"type": "set_model", "provider": "openai-codex", "modelId": "gpt-5.6"});
        assert_eq!(
            set_agent_model_command("agent_7", &picked),
            json!({"type": "call_tool", "toolName": "set_agent_model",
                "params": {"agentId": "agent_7", "provider": "openai-codex", "modelId": "gpt-5.6"}})
        );
        assert_eq!(
            set_agent_thinking_command("agent_7", "high"),
            json!({"type": "call_tool", "toolName": "set_agent_model",
                "params": {"agentId": "agent_7", "thinkingLevel": "high"}})
        );
        assert_eq!(
            close_agent_command("agent_7"),
            json!({"type": "call_tool", "toolName": "close_agent", "params": {"agentId": "agent_7"}})
        );
    }

    #[test]
    fn a_tool_result_reads_as_its_text() {
        let result = json!({"content": [{"type": "text", "text": "Cancelled helper."}]});
        assert_eq!(
            tool_result_text(&result),
            ("Cancelled helper.".to_owned(), false)
        );
        let failed = json!({"content": [{"type": "text", "text": "Agent not found: agent_9"}], "isError": true});
        assert_eq!(
            tool_result_text(&failed),
            ("Agent not found: agent_9".to_owned(), true)
        );
    }
}
