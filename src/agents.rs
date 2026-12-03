//! Child agents of the pi session, from `get_agents` and `agent_updated`.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub agent_type: String,
    pub lifecycle: String,
    /// What the agent is doing now, else what it did last.
    pub activity: String,
    /// Provider and model id from the agent snapshot, when available.
    pub model: Option<String>,
    /// Effort reported by the child, not the parent session.
    pub thinking_level: Option<String>,
    /// Pinned agent slot (Alt+N).
    slot: Option<u64>,
    revision: u64,
}

impl Agent {
    /// An entry of a session summary's `agents` (the session's active
    /// sub-agents, as the hub lists them).
    pub fn from_summary(summary: &Value) -> Option<Self> {
        let text = |key: &str| summary[key].as_str().unwrap_or_default().to_owned();
        Some(Self {
            id: summary["id"].as_str()?.to_owned(),
            parent_id: summary["parentId"].as_str().map(str::to_owned),
            name: text("displayName"),
            agent_type: text("agentType"),
            lifecycle: text("lifecycle"),
            activity: text("activity"),
            model: summary["model"].as_str().map(str::to_owned),
            thinking_level: None,
            slot: None,
            revision: 0,
        })
    }

    fn from_snapshot(snapshot: &Value) -> Option<Self> {
        Some(Self {
            activity: activity(snapshot),
            model: snapshot["model"]["modelId"].as_str().map(|model_id| {
                match snapshot["model"]["providerId"].as_str() {
                    Some(provider) => format!("{provider}/{model_id}"),
                    None => model_id.to_owned(),
                }
            }),
            thinking_level: snapshot["model"]["thinkingLevel"]
                .as_str()
                .map(str::to_owned),
            slot: snapshot["slot"]["index"].as_u64(),
            revision: snapshot["revision"].as_u64().unwrap_or(0),
            ..Self::from_summary(snapshot)?
        })
    }

    /// Only a live model-backed agent accepts effort changes.
    pub fn can_set_effort(&self) -> bool {
        self.is_active() && self.agent_type != "background"
    }

    /// The agent can still take a steering message.
    pub fn is_active(&self) -> bool {
        !matches!(self.lifecycle.as_str(), "completed" | "failed" | "aborted")
    }
}

fn activity(snapshot: &Value) -> String {
    let current = &snapshot["currentActivity"];
    match current["phase"].as_str() {
        Some("thinking") => return "thinking".to_owned(),
        Some("tool") => {
            let tool = current["toolName"].as_str().unwrap_or("tool");
            return match current["detail"].as_str() {
                Some(detail) => format!("{tool}: {detail}"),
                None => tool.to_owned(),
            };
        }
        _ => {}
    }
    if let Some(error) = snapshot["error"]["message"].as_str() {
        return error.to_owned();
    }
    snapshot["lastActivity"]["description"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// Nesting level of `agent` under the other agents of `list`.
pub fn depth(agent: &Agent, list: &[Agent]) -> usize {
    let mut depth = 0;
    let mut parent = agent.parent_id.as_deref();
    while let Some(found) = parent.and_then(|id| list.iter().find(|a| a.id == id)) {
        depth += 1;
        parent = found.parent_id.as_deref();
        if depth > list.len() {
            break;
        }
    }
    depth
}

/// Agents in creation order.
#[derive(Debug, Default)]
pub struct Agents {
    list: Vec<Agent>,
    /// False until the first `get_agents` answer of the open session.
    loaded: bool,
}

impl Agents {
    pub fn list(&self) -> &[Agent] {
        &self.list
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// The agents a list shows: running ones, as in the TUI, plus `viewed`
    /// when it has finished.
    pub fn visible<'a>(&'a self, viewed: Option<&'a str>) -> impl Iterator<Item = &'a Agent> {
        self.list
            .iter()
            .filter(move |a| a.is_active() || viewed == Some(a.id.as_str()))
    }

    pub fn get(&self, id: &str) -> Option<&Agent> {
        self.list.iter().find(|a| a.id == id)
    }

    /// The agent for slot key Alt+`slot` (1-9), as in the TUI: the active agent
    /// pinned to that slot, else the slot-th active agent.
    pub fn slot_target(&self, slot: u64) -> Option<&Agent> {
        let mut active = self.list.iter().filter(|a| a.is_active());
        active
            .clone()
            .find(|a| a.slot == Some(slot))
            .or_else(|| active.nth(usize::try_from(slot).ok()?.checked_sub(1)?))
    }

    /// Replace the list with a `get_agents` response's `data.agents`.
    pub fn load(&mut self, snapshots: &[Value]) {
        self.list = snapshots.iter().filter_map(Agent::from_snapshot).collect();
        self.loaded = true;
    }

    /// Apply an `agent_updated` snapshot; returns the agent's id when it changed.
    pub fn update(&mut self, snapshot: &Value) -> Option<String> {
        let agent = Agent::from_snapshot(snapshot)?;
        let id = agent.id.clone();
        match self.list.iter_mut().find(|a| a.id == agent.id) {
            Some(old) if old.revision > agent.revision || *old == agent => return None,
            Some(old) => *old = agent,
            None => self.list.push(agent),
        }
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot(id: &str, revision: u64, lifecycle: &str, extra: Value) -> Value {
        let mut value = json!({
            "id": id, "parentId": null, "displayName": format!("{id}-name"),
            "agentType": "implement", "lifecycle": lifecycle, "revision": revision,
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        value
    }

    #[test]
    fn finished_agents_are_hidden_unless_viewed() {
        let mut agents = Agents::default();
        agents.load(&[
            snapshot("job", 1, "completed", json!({})),
            snapshot("worker", 1, "running", json!({})),
            snapshot("failed", 1, "failed", json!({})),
        ]);
        let ids = |viewed| {
            agents
                .visible(viewed)
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(None), ["worker"]);
        assert_eq!(ids(Some("failed")), ["worker", "failed"]);
    }

    #[test]
    fn updates_add_replace_and_ignore_stale_revisions() {
        let mut agents = Agents::default();
        agents.load(&[snapshot("agent_1", 1, "running", json!({}))]);
        let tool = json!({"currentActivity": {"phase": "tool", "toolName": "bash", "detail": "cargo test"}});
        assert_eq!(
            agents.update(&snapshot("agent_2", 1, "running", tool)),
            Some("agent_2".into())
        );
        let done = json!({"lastActivity": {"description": "Wrote the report"}});
        assert_eq!(
            agents.update(&snapshot("agent_1", 3, "completed", done)),
            Some("agent_1".into())
        );
        assert_eq!(
            agents.update(&snapshot("agent_1", 2, "running", json!({}))),
            None
        );

        let rows: Vec<_> = agents
            .list()
            .iter()
            .map(|a| {
                (
                    a.id.as_str(),
                    a.lifecycle.as_str(),
                    a.activity.as_str(),
                    a.is_active(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("agent_1", "completed", "Wrote the report", false),
                ("agent_2", "running", "bash: cargo test", true),
            ]
        );
        assert_eq!(agents.get("agent_2").unwrap().name, "agent_2-name");
        assert_eq!(agents.get("agent_2").unwrap().model, None);
    }

    #[test]
    fn slot_keys_pick_pinned_then_nth_active_agent() {
        let mut agents = Agents::default();
        agents.load(&[
            snapshot("done", 1, "completed", json!({})),
            snapshot("a", 1, "running", json!({})),
            snapshot("b", 1, "running", json!({})),
            snapshot(
                "pinned",
                1,
                "waiting_for_input",
                json!({"slot": {"index": 1, "pinned": true}}),
            ),
        ]);
        let target = |n| agents.slot_target(n).map(|a| a.id.as_str());
        assert_eq!(target(1), Some("pinned"));
        assert_eq!(target(2), Some("b"));
        assert_eq!(target(3), Some("pinned"));
        assert_eq!(target(4), None);
        assert_eq!(target(0), None);
    }

    #[test]
    fn agent_snapshot_model_is_preserved() {
        let mut agents = Agents::default();
        agents.update(&snapshot(
            "agent_3",
            1,
            "running",
            json!({"model": {"providerId": "anthropic", "modelId": "claude-opus"}}),
        ));
        assert_eq!(
            agents.get("agent_3").unwrap().model.as_deref(),
            Some("anthropic/claude-opus")
        );
    }

    #[test]
    fn failed_agent_shows_its_error() {
        let mut agents = Agents::default();
        let failed =
            json!({"error": {"message": "model refused"}, "lastActivity": {"description": "x"}});
        agents.update(&snapshot("agent_9", 1, "failed", failed));
        assert_eq!(agents.list()[0].activity, "model refused");
    }
}
