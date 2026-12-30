//! Child agents of the pi session, from `get_agents` and `agent_updated`.

use std::collections::HashMap;

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub agent_type: String,
    /// Originating tool call in the parent transcript for a detached job.
    pub background_call: Option<String>,
    background_since_ms: Option<u64>,
    background_end_ms: Option<u64>,
    pub lifecycle: String,
    /// What the agent is doing now, else what it did last.
    pub activity: String,
    /// The snapshot's `currentActivity`, with its start: the child view's
    /// "Thinking..." line and its running call.
    pub live: Option<LiveActivity>,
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
            background_call: None,
            background_since_ms: timestamp_ms(&summary["createdAt"]),
            background_end_ms: None,
            lifecycle: text("lifecycle"),
            activity: text("activity"),
            live: None,
            model: summary["model"].as_str().map(str::to_owned),
            thinking_level: None,
            slot: None,
            revision: 0,
        })
    }

    fn from_snapshot(snapshot: &Value) -> Option<Self> {
        let mut agent = Self::from_summary(snapshot)?;
        if agent.is_background() {
            let source = if agent.is_active() {
                "worker"
            } else {
                agent.background_end_ms = timestamp_ms(&snapshot["updatedAt"]);
                "result"
            };
            agent.background_call = snapshot[source]["toolCallId"].as_str().map(str::to_owned);
        }
        Some(Self {
            activity: activity(snapshot),
            live: LiveActivity::from_snapshot(snapshot),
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
            revision: snapshot_revision(snapshot),
            ..agent
        })
    }

    pub fn is_background(&self) -> bool {
        self.agent_type == "background"
    }

    pub fn has_background_timer(&self) -> bool {
        self.is_background() && self.is_active() && self.background_since_ms.is_some()
    }

    /// The call may have run in the foreground before Pi created its job.
    pub fn background_detail(&self, now_ms: u64) -> String {
        let end = if self.is_active() {
            Some(now_ms)
        } else {
            self.background_end_ms
        };
        let Some((start, end)) = self.background_since_ms.zip(end) else {
            return self.lifecycle.clone();
        };
        let elapsed = crate::worklog::working_timer(end.saturating_sub(start) / 1000);
        if self.is_active() {
            format!("in background for {elapsed}")
        } else {
            format!("{} · in background for {elapsed}", self.lifecycle)
        }
    }

    /// Only a live model-backed agent accepts effort changes.
    pub fn can_set_effort(&self) -> bool {
        self.is_active() && !self.is_background()
    }

    pub fn is_working(&self) -> bool {
        self.is_active() && self.lifecycle != "waiting_for_input"
    }

    /// The agent can still take a steering message.
    pub fn is_active(&self) -> bool {
        !matches!(self.lifecycle.as_str(), "completed" | "failed" | "aborted")
    }
}

/// What a running agent is doing, from its snapshot's `currentActivity`.
#[derive(Clone, Debug, PartialEq)]
pub enum LiveActivity {
    /// The model is working between tool calls.
    Thinking { started_ms: u64 },
    Tool {
        call_id: String,
        name: String,
        started_ms: u64,
    },
}

fn timestamp_ms(value: &Value) -> Option<u64> {
    u64::try_from(crate::server::unix_millis_of(value)?).ok()
}

impl LiveActivity {
    fn from_snapshot(snapshot: &Value) -> Option<Self> {
        let current = &snapshot["currentActivity"];
        let started_ms = timestamp_ms(&current["startedAt"])?;
        match current["phase"].as_str()? {
            "thinking" => Some(Self::Thinking { started_ms }),
            "tool" => Some(Self::Tool {
                call_id: current["toolCallId"].as_str()?.to_owned(),
                name: current["toolName"].as_str().unwrap_or("tool").to_owned(),
                started_ms,
            }),
            _ => None,
        }
    }

    pub fn started_ms(&self) -> u64 {
        match self {
            Self::Thinking { started_ms } | Self::Tool { started_ms, .. } => *started_ms,
        }
    }
}

fn snapshot_revision(snapshot: &Value) -> u64 {
    snapshot["revision"].as_u64().unwrap_or(0)
}

fn activity(snapshot: &Value) -> String {
    let current = &snapshot["currentActivity"];
    match current["phase"].as_str() {
        Some("thinking") => return "thinking".to_owned(),
        Some("tool") => {
            let tool = current["toolName"].as_str().unwrap_or("tool");
            return match current["detail"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
            {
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

/// Sort by the positions from root to leaf. A parent path precedes all its
/// extensions, and siblings keep the order supplied by the session.
pub fn tree_rows<'a>(agents: impl Iterator<Item = &'a Agent>) -> Vec<(&'a Agent, usize)> {
    let rows: Vec<_> = agents.collect();
    let positions: HashMap<_, _> = rows
        .iter()
        .enumerate()
        .map(|(i, a)| (a.id.as_str(), i))
        .collect();
    let mut paths = Vec::with_capacity(rows.len());
    for index in 0..rows.len() {
        let mut path = vec![index];
        let mut parent = rows[index].parent_id.as_deref();
        while let Some(&i) = parent.and_then(|id| positions.get(id)) {
            if path.contains(&i) {
                break;
            }
            path.push(i);
            parent = rows[i].parent_id.as_deref();
        }
        path.reverse();
        paths.push((path, rows[index]));
    }
    paths.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    paths
        .into_iter()
        .map(|(path, agent)| (agent, path.len() - 1))
        .collect()
}

/// Agents in creation order.
#[derive(Debug, Default)]
pub struct Agents {
    list: Vec<Agent>,
    /// False until the first `get_agents` answer of the open session.
    loaded: bool,
}

/// A full live list replaces the summary. Before then, even a finished
/// child's live update replaces its summary entry.
pub fn remaining_summary<'a>(
    summary: &'a [Agent],
    live: Option<&'a Agents>,
) -> impl Iterator<Item = &'a Agent> {
    let remaining = if live.is_some_and(Agents::is_loaded) {
        &[]
    } else {
        summary
    };
    remaining
        .iter()
        .filter(move |agent| live.is_none_or(|agents| agents.get(&agent.id).is_none()))
}

impl Agents {
    #[cfg(test)]
    pub fn list(&self) -> &[Agent] {
        &self.list
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn has_working_child(&self, summary: &[Agent]) -> bool {
        self.list
            .iter()
            .chain(remaining_summary(summary, Some(self)))
            .any(Agent::is_working)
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

    /// Replace membership and order, but keep updates newer than the list reply.
    /// Return the old list so callers can compare retained agents without cloning them.
    pub fn load(&mut self, snapshots: &[Value]) -> Self {
        let previous: HashMap<_, _> = self.list.iter().map(|a| (a.id.as_str(), a)).collect();
        let list = snapshots
            .iter()
            .filter_map(|snapshot| {
                let id = snapshot["id"].as_str()?;
                match previous.get(id) {
                    Some(&old) if old.revision > snapshot_revision(snapshot) => Some(old.clone()),
                    _ => Agent::from_snapshot(snapshot),
                }
            })
            .collect();
        std::mem::replace(self, Self { list, loaded: true })
    }

    /// Apply an `agent_updated` snapshot; true if the list changed.
    pub fn update(&mut self, snapshot: &Value) -> bool {
        let Some(agent) = Agent::from_snapshot(snapshot) else {
            return false;
        };
        match self.list.iter_mut().find(|a| a.id == agent.id) {
            Some(old) if old.revision > agent.revision || *old == agent => return false,
            Some(old) => *old = agent,
            None => self.list.push(agent),
        }
        true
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
    fn background_age_starts_at_detachment_and_stops_at_completion() {
        let mut job = snapshot(
            "job",
            1,
            "running",
            json!({
                "agentType":"background", "displayName":"Build Desktop",
                "createdAt":"2026-12-30T10:30:05.123Z",
                "currentActivity":{"phase":"tool", "startedAt":"2026-12-30T10:20:05.123Z"}
            }),
        );
        let now = timestamp_ms(&json!("2026-12-30T10:31:10.123Z")).unwrap();
        let active = Agent::from_snapshot(&job).unwrap();
        assert!(active.has_background_timer());
        assert_eq!(active.background_detail(now), "in background for 1m 5s");
        job["lifecycle"] = json!("completed");
        job["updatedAt"] = json!("2026-12-30T10:30:25.123Z");
        let done = Agent::from_snapshot(&job).unwrap();
        assert!(!done.has_background_timer());
        assert_eq!(
            done.background_detail(now),
            "completed · in background for 20s"
        );
        job["createdAt"] = Value::Null;
        assert_eq!(
            Agent::from_snapshot(&job).unwrap().background_detail(now),
            "completed"
        );
    }

    #[test]
    fn depth_counts_distinct_ancestors_without_counting_the_agent_itself() {
        let rows = [
            ("self", "self"),
            ("a", "b"),
            ("b", "a"),
            ("leaf", "a"),
            ("child", "root"),
            ("root", "absent"),
            ("grandchild", "child"),
        ]
        .map(|(id, parent)| Agent::from_summary(&json!({"id":id, "parentId":parent})).unwrap());
        let by_id: HashMap<_, _> = tree_rows(rows.iter())
            .into_iter()
            .map(|(agent, depth)| (agent.id.as_str(), depth))
            .collect();
        let depths = rows.each_ref().map(|agent| by_id[agent.id.as_str()]);
        assert_eq!(depths, [0, 1, 1, 2, 1, 0, 2]);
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
        assert!(agents.update(&snapshot("agent_2", 1, "running", tool)));
        let done = json!({"lastActivity": {"description": "Wrote the report"}});
        assert!(agents.update(&snapshot("agent_1", 3, "completed", done)));
        assert!(!agents.update(&snapshot("agent_1", 2, "running", json!({}))));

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
    fn refreshing_the_list_preserves_newer_child_state_but_replaces_membership() {
        let mut agents = Agents::default();
        let old = snapshot(
            "worker",
            4,
            "running",
            json!({"model":{"thinkingLevel":"low"}}),
        );
        let done = snapshot(
            "worker",
            5,
            "completed",
            json!({"model":{"thinkingLevel":"high"}}),
        );
        agents.load(&[old.clone(), snapshot("removed", 1, "running", json!({}))]);
        agents.update(&done);
        agents.load(&[snapshot("added", 1, "running", json!({})), old]);

        assert_eq!(
            agents
                .visible(None)
                .map(|agent| agent.id.as_str())
                .collect::<Vec<_>>(),
            ["added"]
        );
        let worker = agents.get("worker").unwrap();
        assert_eq!(worker.thinking_level.as_deref(), Some("high"));
        assert!(!worker.can_set_effort());
        assert!(agents.get("removed").is_none());

        agents.load(&[
            json!({"revision": 9}),
            snapshot("worker", 5, "running", json!({})),
        ]);
        assert_eq!(agents.list().len(), 1);
        assert!(agents.get("worker").unwrap().can_set_effort());

        agents.load(&[snapshot(
            "worker",
            6,
            "running",
            json!({"model":{"thinkingLevel":"medium"}}),
        )]);
        let worker = agents.get("worker").unwrap();
        assert!(worker.can_set_effort());
        assert_eq!(worker.thinking_level.as_deref(), Some("medium"));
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
    fn tool_activity_adds_a_separator_only_for_a_visible_detail() {
        let mut agents = Agents::default();
        for (detail, expected) in [
            (Value::Null, "read"),
            (json!(""), "read"),
            (json!("  \t"), "read"),
            (json!("report notes.md"), "read: report notes.md"),
        ] {
            agents.update(&snapshot(
                "reader",
                1,
                "running",
                json!({"currentActivity": {
                    "phase":"tool", "toolName":"read", "detail":detail
                }}),
            ));
            assert_eq!(agents.get("reader").unwrap().activity, expected);
        }
    }

    #[test]
    fn live_activity_keeps_the_phase_call_and_start() {
        let mut agents = Agents::default();
        let at = |phase: Value| json!({"currentActivity": phase});
        agents.update(&snapshot(
            "worker",
            1,
            "running",
            at(json!({"phase": "thinking", "startedAt": "2026-12-07T18:00:00.000Z"})),
        ));
        assert_eq!(
            agents.get("worker").unwrap().live,
            Some(LiveActivity::Thinking {
                started_ms: 1_796_666_400_000
            })
        );
        agents.update(&snapshot(
            "worker",
            2,
            "running",
            at(
                json!({"phase": "tool", "startedAt": "2026-12-07T18:00:05.250Z",
                "toolCallId": "call-7", "toolName": "pyrun_eval"}),
            ),
        ));
        assert_eq!(
            agents.get("worker").unwrap().live,
            Some(LiveActivity::Tool {
                call_id: "call-7".into(),
                name: "pyrun_eval".into(),
                started_ms: 1_796_666_405_250
            })
        );
        agents.update(&snapshot("worker", 3, "completed", json!({})));
        assert_eq!(agents.get("worker").unwrap().live, None);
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
