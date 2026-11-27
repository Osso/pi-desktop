//! A filterable list the user picks one entry from: models (`/model`,
//! Ctrl+M), sessions (`/resume`), tree entries (`/tree`) and the directory
//! of a new session.

use serde_json::Value;

use crate::server::{Owner, SessionSummary};

/// Rows shown at once; the filter narrows longer lists.
pub const VISIBLE_ROWS: usize = 8;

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
    /// `Cwd`: this project on this machine; `All`: every machine.
    Session(SessionScope),
    /// The directory of a new session on machine `host`; a typed path that
    /// matches no entry is used as it is.
    Directory {
        host: usize,
    },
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
    /// Index into the filtered entries.
    selected: usize,
}

impl Picker {
    /// `current` is the index of the entry in use, selected first.
    pub fn new(kind: PickerKind, items: Vec<PickerItem>, current: Option<usize>) -> Self {
        Self {
            kind,
            items,
            query: String::new(),
            selected: current.unwrap_or(0),
        }
    }

    pub fn title(&self) -> &'static str {
        match self.kind {
            PickerKind::Model => "Model",
            PickerKind::Directory { .. } => "New session in (type a path or pick a project)",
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
    pub fn filtered(&self) -> Vec<&PickerItem> {
        if self.kind == PickerKind::TreeInstructions {
            return self.items.iter().collect();
        }
        let query = self.query.to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        self.items
            .iter()
            .filter(|item| {
                let text = format!("{} {}", item.label, item.detail).to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .collect()
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: &str) {
        if query != self.query {
            self.query = query.to_owned();
            self.selected = 0;
        }
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn move_selection(&mut self, down: bool) {
        let last = self.filtered().len().saturating_sub(1);
        self.selected = if down {
            (self.selected + 1).min(last)
        } else {
            self.selected.saturating_sub(1)
        };
    }

    /// Select the `ix`th filtered entry (a click), if it exists.
    pub fn select(&mut self, ix: usize) {
        if ix < self.filtered().len() {
            self.selected = ix;
        }
    }

    pub fn chosen(&self) -> Option<&PickerItem> {
        self.filtered().get(self.selected).copied()
    }
}

/// Model entries from a `get_available_models` response; the current model first-selected.
pub fn model_items(models: &[Value], current_id: Option<&str>) -> (Vec<PickerItem>, Option<usize>) {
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
    let current = current_id.and_then(|id| {
        items
            .iter()
            .position(|item| item.command["modelId"].as_str() == Some(id))
    });
    (items, current)
}

/// When `then` (Unix seconds) was, relative to `now`: "now", "5m", "3h",
/// "2d", then the date.
pub fn age(then: Option<i64>, now: i64) -> String {
    let Some(then) = then else {
        return String::new();
    };
    match now - then {
        age if age < 60 => "now".into(),
        age if age < 3_600 => format!("{}m", age / 60),
        age if age < 86_400 => format!("{}h", age / 3_600),
        age if age < 7 * 86_400 => format!("{}d", age / 86_400),
        _ => date(then),
    }
}

/// `YYYY-MM-DD` (UTC) of Unix seconds (Howard Hinnant's civil-from-days).
fn date(unix: i64) -> String {
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Unix seconds of a `YYYY-MM-DDTHH:MM:SS…` UTC time.
pub fn unix_seconds(iso: &str) -> Option<i64> {
    let field = |range: std::ops::Range<usize>| iso.get(range)?.parse::<i64>().ok();
    let (y, m, d) = (field(0..4)?, field(5..7)?, field(8..10)?);
    let (hh, mm, ss) = (field(11..13)?, field(14..16)?, field(17..19)?);
    // Days from 1970-01-01 to the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3_600 + mm * 60 + ss)
}

/// A session a picker can open: its machine index and name.
pub struct Listed<'a> {
    pub host: usize,
    pub machine: &'a str,
    pub session: &'a SessionSummary,
}

/// Sessions to open, named ones first as in the TUI, then newest first.
/// Terminal sessions and the open one are left out. Choosing one sends the
/// client command `open_session`.
pub fn session_items(
    sessions: &[Listed],
    current: Option<(usize, &str)>,
    now: i64,
) -> Vec<PickerItem> {
    let mut listed: Vec<&Listed> = sessions
        .iter()
        .filter(|l| l.session.owner == Owner::Server)
        .filter(|l| current != Some((l.host, l.session.session_id.as_str())))
        .collect();
    listed.sort_by_key(|l| {
        (
            l.session.name.is_none(),
            std::cmp::Reverse(l.session.last_active_at),
        )
    });
    listed
        .into_iter()
        .map(|l| {
            let state = if l.session.is_live() { "running" } else { "ended" };
            PickerItem {
                label: l.session.label(),
                detail: format!(
                    "{}  {state}  {}:{}",
                    age(l.session.last_active_at, now),
                    l.machine,
                    l.session.cwd
                ),
                command: serde_json::json!({"type": "open_session", "host": l.host, "sessionId": l.session.session_id}),
            }
        })
        .collect()
}

/// Directories to start a new session in on machine `host`; choosing one
/// sends the client command `start_session`.
pub fn directory_items(host: usize, dirs: &[String]) -> Vec<PickerItem> {
    dirs.iter()
        .map(|dir| PickerItem {
            label: dir.clone(),
            detail: String::new(),
            command: serde_json::json!({"type": "start_session", "host": host, "cwd": dir}),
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
        let (items, current) = model_items(&models, Some("gpt-6"));
        let mut picker = Picker::new(PickerKind::Model, items, current);
        assert_eq!(picker.chosen().unwrap().label, "openai-codex/gpt-6");

        picker.set_query("PROXY gpt");
        let labels: Vec<_> = picker.filtered().iter().map(|i| i.label.as_str()).collect();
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
        let at = |iso: &str| unix_seconds(iso);
        assert_eq!(unix_seconds("1970-01-01T00:00:00.000Z"), Some(0));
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
    fn session_picker_lists_server_sessions_named_first_without_the_open_one() {
        let session =
            |id: &str, name: Option<&str>, runtime: Option<&str>, owner: &str, at: &str| {
                SessionSummary::from_value(
                    &json!({"sessionId": id, "name": name, "cwd": "/p", "owner": owner,
                "runtimeInstanceId": runtime, "lastActiveAt": at}),
                )
                .unwrap()
            };
        let sessions = [
            session(
                "new1",
                None,
                Some("r"),
                "server",
                "2026-11-26T19:00:00.000Z",
            ),
            session(
                "open",
                Some("Open"),
                Some("r"),
                "server",
                "2026-11-26T19:00:00.000Z",
            ),
            session(
                "old1",
                Some("Bug hunt"),
                None,
                "server",
                "2026-11-26T15:00:00.000Z",
            ),
            session(
                "tui1",
                Some("Terminal"),
                None,
                "external",
                "2026-11-26T19:00:00.000Z",
            ),
        ];
        let listed: Vec<Listed> = sessions
            .iter()
            .map(|session| Listed {
                host: 1,
                machine: "agent-server",
                session,
            })
            .collect();
        let items = session_items(&listed, Some((1, "open")), 1_795_723_200);
        let rows: Vec<_> = items
            .iter()
            .map(|i| (i.label.as_str(), i.detail.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("Bug hunt", "5h  ended  agent-server:/p"),
                ("Session new1", "1h  running  agent-server:/p"),
            ]
        );
        assert_eq!(
            items[0].command,
            json!({"type": "open_session", "host": 1, "sessionId": "old1"})
        );
    }
}
