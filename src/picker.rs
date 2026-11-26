//! A filterable list the user picks one entry from: models (`/model`,
//! Ctrl+L), sessions (`/resume`), fork points (`/fork`) and tree entries (`/tree`).

use serde_json::Value;

/// Rows shown at once; the filter narrows longer lists.
pub const VISIBLE_ROWS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionScope {
    Cwd,
    All,
}

impl SessionScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cwd => "cwd",
            Self::All => "all",
        }
    }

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
    Settings,
    /// An earlier user message to fork the session from.
    Fork,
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
            PickerKind::Settings => "Settings",
            PickerKind::Fork => "Fork from message",
            PickerKind::Tree { .. } => "Session tree",
            PickerKind::TreeSummary => "Summarize the abandoned branch?",
            PickerKind::TreeInstructions => "Custom summarization instructions",
            PickerKind::Session(SessionScope::Cwd) => "Resume session (this project · Tab: all)",
            PickerKind::Session(SessionScope::All) => {
                "Resume session (all projects · Tab: this project)"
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

/// Fork points from a `get_fork_messages` response, newest first.
pub fn fork_items(messages: &[Value]) -> Vec<PickerItem> {
    messages
        .iter()
        .rev()
        .filter_map(|message| {
            let entry_id = message["entryId"].as_str()?;
            let text = message["text"].as_str().unwrap_or_default();
            Some(PickerItem {
                label: text.lines().next().unwrap_or_default().to_owned(),
                detail: String::new(),
                command: serde_json::json!({"type": "fork", "entryId": entry_id}),
            })
        })
        .collect()
}

/// pi's `firstMessage` for a session without messages.
const NO_MESSAGES: &str = "(no messages)";

/// A `list_sessions` entry's name, else the first line of its first
/// message; "New session" when it has neither.
pub fn session_label(session: &Value) -> String {
    let first = session["firstMessage"].as_str().unwrap_or_default();
    let text = session["name"].as_str().unwrap_or(first);
    match text.lines().map(str::trim).find(|line| !line.is_empty()) {
        Some(line) if line != NO_MESSAGES => line.to_owned(),
        _ => "New session".to_owned(),
    }
}

/// A `list_sessions` entry's last change as `YYYY-MM-DD HH:MM` (UTC).
pub fn session_time(session: &Value) -> String {
    let modified = session["modified"].as_str().unwrap_or_default();
    modified.get(..16).unwrap_or(modified).replace('T', " ")
}

/// How long ago `modified` (ISO 8601, UTC) was, relative to `now` (Unix
/// seconds): "now", "5m", "3h", "2d", then the date.
pub fn session_age(session: &Value, now: i64) -> String {
    let modified = session["modified"].as_str().unwrap_or_default();
    let Some(then) = unix_seconds(modified) else {
        return session_time(session);
    };
    match now - then {
        age if age < 60 => "now".into(),
        age if age < 3_600 => format!("{}m", age / 60),
        age if age < 86_400 => format!("{}h", age / 3_600),
        age if age < 7 * 86_400 => format!("{}d", age / 86_400),
        _ => modified.get(..10).unwrap_or(modified).to_owned(),
    }
}

/// Unix seconds of a `YYYY-MM-DDTHH:MM:SS…` UTC time.
fn unix_seconds(iso: &str) -> Option<i64> {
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

/// Session entries from a `list_sessions` response, named sessions first as in the TUI.
pub fn session_items(sessions: &[Value], current_path: Option<&str>) -> Vec<PickerItem> {
    let mut items: Vec<(bool, PickerItem)> = sessions
        .iter()
        .filter(|session| session["path"].as_str() != current_path)
        .filter_map(|session| {
            let path = session["path"].as_str()?;
            let cwd = session["cwd"].as_str().unwrap_or_default();
            Some((
                session["name"].is_string(),
                PickerItem {
                    label: session_label(session),
                    detail: format!(
                        "{}  {} msgs  {cwd}",
                        session_time(session),
                        session["messageCount"]
                    ),
                    command: serde_json::json!({"type": "switch_session", "sessionPath": path}),
                },
            ))
        })
        .collect();
    items.sort_by_key(|(named, _)| !named);
    items.into_iter().map(|(_, item)| item).collect()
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
    fn session_label_prefers_name_then_first_line() {
        assert_eq!(
            session_label(&json!({"name": "Refactor", "firstMessage": "fix it"})),
            "Refactor"
        );
        assert_eq!(
            session_label(&json!({"firstMessage": "\nfix the sidebar\nthen test"})),
            "fix the sidebar"
        );
        assert_eq!(
            session_label(&json!({"firstMessage": "(no messages)"})),
            "New session"
        );
        assert_eq!(session_label(&json!({})), "New session");
    }

    #[test]
    fn session_age_is_relative_then_a_date() {
        let at = |modified: &str| json!({"modified": modified});
        // 2026-11-26T20:00:00Z
        let now = 1_795_723_200;
        assert_eq!(unix_seconds("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(unix_seconds("2026-11-26T20:00:00.000Z"), Some(now));
        assert_eq!(session_age(&at("2026-11-26T19:59:30.000Z"), now), "now");
        assert_eq!(session_age(&at("2026-11-26T19:15:00.000Z"), now), "45m");
        assert_eq!(session_age(&at("2026-11-26T15:00:00.000Z"), now), "5h");
        assert_eq!(session_age(&at("2026-11-24T20:00:00.000Z"), now), "2d");
        assert_eq!(
            session_age(&at("2026-10-01T08:00:00.000Z"), now),
            "2026-10-01"
        );
    }

    #[test]
    fn fork_picker_lists_user_messages_newest_first() {
        let items = fork_items(&[
            json!({"entryId": "a", "text": "first prompt\nmore"}),
            json!({"entryId": "b", "text": "second prompt"}),
        ]);
        let rows: Vec<_> = items
            .iter()
            .map(|i| (i.label.as_str(), &i.command))
            .collect();
        assert_eq!(
            rows,
            [
                ("second prompt", &json!({"type": "fork", "entryId": "b"})),
                ("first prompt", &json!({"type": "fork", "entryId": "a"})),
            ]
        );
    }

    #[test]
    fn session_picker_lists_named_sessions_first_and_skips_the_current_one() {
        let session = |path: &str, name: Option<&str>| {
            json!({"path": path, "id": path, "cwd": "/p", "name": name, "modified": "2026-11-26T10:00:00.000Z",
                "messageCount": 3, "firstMessage": format!("first of {path}\nmore")})
        };
        let sessions = [
            session("/s/new.jsonl", None),
            session("/s/current.jsonl", Some("current")),
            session("/s/old.jsonl", Some("Bug hunt")),
        ];
        let items = session_items(&sessions, Some("/s/current.jsonl"));
        let rows: Vec<_> = items
            .iter()
            .map(|i| (i.label.as_str(), i.detail.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("Bug hunt", "2026-11-26 10:00  3 msgs  /p"),
                ("first of /s/new.jsonl", "2026-11-26 10:00  3 msgs  /p"),
            ]
        );
        assert_eq!(
            items[0].command,
            json!({"type": "switch_session", "sessionPath": "/s/old.jsonl"})
        );
    }
}
