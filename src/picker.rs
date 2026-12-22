//! A filterable list the user picks one entry from: models (`/model`,
//! Ctrl+M), sessions (`/resume`) and tree entries (`/tree`).

use serde_json::Value;

use crate::server::{SessionSummary, SessionTurn};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionScope {
    Cwd,
    All,
}

impl SessionScope {
    pub fn toggled(self) -> Self {
        match self {
            Self::Cwd => Self::All,
            Self::All => Self::Cwd,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerKind {
    Model,
    /// User messages eligible to fork before.
    Fork,
    /// `Cwd`: this project on this machine; `All`: every machine.
    Session(SessionScope),
    /// A point in the session tree; `summary_prompt` asks whether to summarize the abandoned branch.
    Tree {
        summary_prompt: bool,
    },
    /// Whether to summarize the branch `/tree` leaves.
    TreeSummary,
    /// Summary instructions typed into the filter input; nothing is filtered.
    TreeInstructions,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PickerItem {
    pub label: String,
    pub detail: String,
    /// The command that applies this entry.
    pub command: Value,
}

#[derive(Debug)]
pub struct Picker {
    pub kind: PickerKind,
    items: Vec<PickerItem>,
    query: String,
    /// Matching item indices, in display order.
    matches: Vec<usize>,
    /// Index into the filtered entries.
    selected: usize,
}

impl Picker {
    /// `current` is the index of the entry in use, selected first.
    pub fn new(kind: PickerKind, items: Vec<PickerItem>, current: Option<usize>) -> Self {
        Self {
            kind,
            matches: (0..items.len()).collect(),
            items,
            query: String::new(),
            selected: current.unwrap_or(0),
        }
    }

    pub fn title(&self) -> &'static str {
        match self.kind {
            PickerKind::Model => "Model",
            PickerKind::Fork => "Fork before message",
            PickerKind::Tree { .. } => "Session tree",
            PickerKind::TreeSummary => "Summarize the abandoned branch?",
            PickerKind::TreeInstructions => "Custom summarization instructions",
            PickerKind::Session(SessionScope::Cwd) => {
                "Open session (this project · Tab: all machines)"
            }
            PickerKind::Session(SessionScope::All) => {
                "Open session (all machines · Tab: this project)"
            }
        }
    }

    /// Entries whose label or detail contain every word of the query, ignoring case.
    pub fn filtered(&self) -> impl ExactSizeIterator<Item = (usize, &PickerItem)> {
        self.matches.iter().map(|&ix| (ix, &self.items[ix]))
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: &str) {
        if query == self.query {
            return;
        }
        self.query = query.to_owned();
        self.selected = 0;
        if self.kind == PickerKind::TreeInstructions {
            return;
        }
        self.matches.clear();
        let lowercase = query.to_lowercase();
        let words: Vec<_> = lowercase.split_whitespace().collect();
        if words.is_empty() {
            self.matches.extend(0..self.items.len());
            return;
        }
        self.matches
            .extend(self.items.iter().enumerate().filter_map(|(ix, item)| {
                let text = format!("{} {}", item.label, item.detail).to_lowercase();
                words.iter().all(|word| text.contains(word)).then_some(ix)
            }));
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn move_selection(&mut self, down: bool) {
        let last = self.matches.len().saturating_sub(1);
        self.selected = if down {
            (self.selected + 1).min(last)
        } else {
            self.selected.saturating_sub(1)
        };
    }

    /// Accept a click only if the displayed item is still at its filtered position.
    pub fn select_displayed(&mut self, position: usize, item: usize) -> bool {
        if self.matches.get(position) != Some(&item) {
            return false;
        }
        self.selected = position;
        true
    }

    pub fn chosen(&self) -> Option<&PickerItem> {
        self.matches.get(self.selected).map(|&ix| &self.items[ix])
    }
}

/// Model entries from a `get_available_models` response; the current model first-selected.
pub fn model_items(
    models: &[Value],
    current_model: Option<(Option<&str>, &str)>,
) -> (Vec<PickerItem>, Option<usize>) {
    let items: Vec<PickerItem> = models
        .iter()
        .filter_map(|model| {
            let provider = model["provider"].as_str()?;
            let id = model["id"].as_str()?;
            Some(PickerItem {
                label: format!("{provider}/{id}"),
                detail: model["name"].as_str().unwrap_or_default().to_owned(),
                command: serde_json::json!({"type": "set_model", "provider": provider, "modelId": id}),
            })
        })
        .collect();
    let current = current_model.and_then(|(provider, id)| {
        items.iter().position(|item| {
            item.command["modelId"] == id && provider.is_none_or(|p| item.command["provider"] == p)
        })
    });
    (items, current)
}

/// When `then` (Unix seconds) was, relative to `now`: "now", "5m", "3h",
/// "2d", then the date.
pub fn age(then: Option<i64>, now: i64) -> String {
    let Some(then) = then else {
        return String::new();
    };
    if now.saturating_sub(then) >= 7 * 86_400 {
        return date(then);
    }
    relative_age(then, now)
}

pub fn relative_age(then: i64, now: i64) -> String {
    match now.saturating_sub(then) {
        age if age < 60 => "now".into(),
        age if age < 3_600 => format!("{}m", age / 60),
        age if age < 86_400 => format!("{}h", age / 3_600),
        age => format!("{}d", age / 86_400),
    }
}

pub const UNLOADED_LABEL: &str = "Unloaded";

/// When a sleeping session wakes, in local time; with the date unless it is today.
pub fn wake_time(wakes_at_ms: i64, now: i64) -> String {
    let local = |at: Option<chrono::DateTime<chrono::Utc>>| {
        at.unwrap_or_default().with_timezone(&chrono::Local)
    };
    let at = local(chrono::DateTime::from_timestamp_millis(wakes_at_ms));
    let today = local(chrono::DateTime::from_timestamp(now, 0));
    let format = if at.date_naive() == today.date_naive() {
        "%H:%M"
    } else {
        "%Y-%m-%d %H:%M"
    };
    at.format(format).to_string()
}

/// A session row's turn detail. The attached client can see an event before the summary.
/// `busy` comes from [`crate::server::session_busy`].
pub fn turn_label(turn: SessionTurn, busy: bool, now: i64) -> (String, bool) {
    if busy {
        return ("working".into(), true);
    }
    // A busy summary's `since` is the turn start, not the time it became idle.
    let since = (!turn.busy).then_some(turn.since_ms.div_euclid(1000));
    let text = match age(since, now).as_str() {
        "" | "now" => "idle".into(),
        elapsed => format!("idle {elapsed}"),
    };
    (text, false)
}

pub fn turn_tooltip(busy: bool) -> &'static str {
    if busy {
        "The session is working on a turn"
    } else {
        "The session is idle and ready for another turn"
    }
}

/// `YYYY-MM-DD` (UTC) of Unix seconds.
fn date(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|at| at.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// A session a picker can open: its machine index and name.
pub struct Listed<'a> {
    pub host: usize,
    pub machine: &'a str,
    pub session: &'a SessionSummary,
}

/// Sessions to open, named ones first as in the TUI, then newest first.
/// Running terminal sessions and the open one are left out. Choosing one sends the
/// client command `open_session`.
pub fn session_items<'a>(
    sessions: impl IntoIterator<Item = Listed<'a>>,
    current: Option<(usize, &str)>,
    now: i64,
) -> Vec<PickerItem> {
    let mut listed: Vec<_> = sessions
        .into_iter()
        .filter(|l| !l.session.in_terminal())
        .filter(|l| current != Some((l.host, l.session.session_id.as_str())))
        .collect();
    listed.sort_by_key(|l| {
        (
            l.session.name.is_none(),
            std::cmp::Reverse(l.session.last_active_ms),
        )
    });
    listed
        .into_iter()
        .map(|l| {
            let state = if l.session.is_live() { "running" } else { "ended" };
            let age = age(l.session.last_active_seconds(), now);
            let separator = if age.is_empty() { "" } else { "  " };
            PickerItem {
                label: l.session.label(),
                detail: format!("{age}{separator}{state}  {}:{}", l.machine, l.session.cwd),
                command: serde_json::json!({"type": "open_session", "host": l.host, "sessionId": l.session.session_id}),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn model_picker_filters_by_words_and_selects_the_current_model() {
        let models = [
            json!({"provider": "proxy", "id": "claude-opus-5", "name": "Claude Opus 5"}),
            json!({"provider": "openai-codex", "id": "gpt-6", "name": "GPT-6"}),
            json!({"provider": "proxy", "id": "gpt-6-astra", "name": "GPT-6 Astra"}),
        ];
        let (items, current) = model_items(&models, Some((None, "gpt-6")));
        let mut picker = Picker::new(PickerKind::Model, items, current);
        assert_eq!(picker.chosen().unwrap().label, "openai-codex/gpt-6");

        picker.set_query("PROXY gpt");
        let labels: Vec<_> = picker.filtered().map(|(_, i)| i.label.as_str()).collect();
        assert_eq!(labels, ["proxy/gpt-6-astra"]);
        assert_eq!(
            picker.chosen().unwrap().command,
            json!({"type": "set_model", "provider": "proxy", "modelId": "gpt-6-astra"})
        );
        picker.move_selection(true);
        assert_eq!(
            picker.selected(),
            0,
            "selection stays inside the filtered list"
        );
        picker.set_query("nothing matches");
        assert_eq!(picker.chosen(), None);
        picker.set_query("proxy");
        assert!(picker.select_displayed(1, 2));
        assert_eq!(picker.chosen().unwrap().label, "proxy/gpt-6-astra");
        picker.set_query("");
        assert_eq!(picker.chosen().unwrap().label, "proxy/claude-opus-5");
        picker.move_selection(true);
        assert_eq!(picker.chosen().unwrap().label, "openai-codex/gpt-6");
    }

    #[test]
    fn instructions_picker_keeps_its_entry_while_text_is_typed() {
        let item = PickerItem {
            label: "Summarize with these instructions".into(),
            detail: String::new(),
            command: json!({"type": "navigate_tree", "entryId": "e", "customInstructions": ""}),
        };
        let mut picker = Picker::new(PickerKind::TreeInstructions, vec![item], None);
        picker.set_query("focus on the failing test");
        assert_eq!(picker.query(), "focus on the failing test");
        assert_eq!(picker.chosen().unwrap().command["entryId"], "e");
    }

    #[test]
    fn age_is_relative_then_a_date() {
        // 2026-11-26T20:00:00Z
        let now = 1_795_723_200;
        let at = |iso: &str| {
            Some(
                chrono::DateTime::parse_from_rfc3339(iso)
                    .unwrap()
                    .timestamp(),
            )
        };
        assert_eq!(at("2026-11-26T20:00:00.000Z"), Some(now));
        assert_eq!(age(at("2026-11-26T19:59:30.000Z"), now), "now");
        assert_eq!(age(at("2026-11-26T19:15:00.000Z"), now), "45m");
        assert_eq!(age(at("2026-11-26T15:00:00.000Z"), now), "5h");
        assert_eq!(age(at("2026-11-24T20:00:00.000Z"), now), "2d");
        assert_eq!(age(at("2026-10-01T08:00:00.000Z"), now), "2026-10-01");
        assert_eq!(age(at("2024-02-29T08:00:00.000Z"), now), "2024-02-29");
        assert_eq!(age(None, now), "");
    }

    #[test]
    fn session_turn_label_uses_idle_since_and_respects_the_attached_state() {
        let idle = SessionTurn {
            busy: false,
            since_ms: 600_000,
        };
        let busy = SessionTurn {
            busy: true,
            since_ms: 600_000,
        };
        assert_eq!(turn_label(busy, true, 900), ("working".into(), true));
        assert_eq!(turn_label(idle, false, 900), ("idle 5m".into(), false));
        assert_eq!(turn_label(idle, false, 659), ("idle".into(), false));
        assert_eq!(turn_label(idle, false, 660), ("idle 1m".into(), false));
        assert_eq!(turn_label(idle, true, 900), ("working".into(), true));
        assert_eq!(turn_label(busy, false, 900), ("idle".into(), false));
    }

    #[test]
    fn resume_orders_activity_within_one_second_across_machines() {
        let summary = |id, at| {
            SessionSummary::from_value(&json!({"sessionId": id, "lastActiveAt": at})).unwrap()
        };
        let earlier = summary("earlier", json!(1_100));
        let later = summary("later", json!("1970-01-01T00:00:01.900Z"));
        let sessions = [
            Listed {
                host: 0,
                machine: "hub",
                session: &earlier,
            },
            Listed {
                host: 1,
                machine: "laptop",
                session: &later,
            },
        ];
        let items = session_items(sessions, None, 65);
        assert_eq!(items[0].command["sessionId"], "later");
        assert_eq!(items[1].command["sessionId"], "earlier");
        assert!(items.iter().all(|item| item.detail.starts_with("1m  ")));
    }

    #[test]
    fn session_picker_lists_resumable_sessions_named_first_without_the_open_one() {
        let session = |id: &str,
                       name: Option<&str>,
                       runtime: Option<&str>,
                       owner: &str,
                       status: &str,
                       at: &str| {
            SessionSummary::from_value(
                &json!({"sessionId": id, "name": name, "cwd": "/p", "owner": owner,
                "runtimeInstanceId": runtime, "status": status, "lastActiveAt": at}),
            )
            .unwrap()
        };
        let sessions = [
            SessionSummary::from_value(&json!({
                "sessionId": "past", "cwd": "/p", "status": "ended"
            }))
            .unwrap(),
            session(
                "new1",
                None,
                Some("r"),
                "server",
                "running",
                "2026-11-26T19:00:00.000Z",
            ),
            session(
                "open",
                Some("Open"),
                Some("r"),
                "server",
                "running",
                "2026-11-26T19:00:00.000Z",
            ),
            session(
                "old1",
                Some("Bug hunt"),
                None,
                "external",
                "ended",
                "2026-11-26T15:00:00.000Z",
            ),
            session(
                "tui1",
                Some("Terminal"),
                None,
                "external",
                "running",
                "2026-11-26T19:00:00.000Z",
            ),
        ];
        let listed = sessions.iter().map(|session| Listed {
            host: 1,
            machine: "agent-server",
            session,
        });
        let items = session_items(listed, Some((1, "open")), 1_795_723_200);
        let rows: Vec<_> = items
            .iter()
            .map(|i| (i.label.as_str(), i.detail.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("Bug hunt", "5h  ended  agent-server:/p"),
                ("Session new1", "1h  running  agent-server:/p"),
                ("Session past", "ended  agent-server:/p"),
            ]
        );
        assert_eq!(
            items[0].command,
            json!({"type": "open_session", "host": 1, "sessionId": "old1"})
        );
    }
}
