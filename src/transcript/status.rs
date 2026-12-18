//! Supervisor and server restart rows and their placement among history and live messages.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use super::{Row, Splice, Transcript, str_field};

/// The countdown after the latest `[Supervisor]` line, as the TUI's.
pub fn review_countdown(review_at: i64, now: i64) -> String {
    let left = review_at - now;
    if left <= 0 {
        return "Review due…".to_owned();
    }
    format!("Next review in {}:{:02}", left / 60, left % 60)
}

#[derive(Debug, Default)]
pub(super) struct AttachStatusPositions {
    before_messages: Vec<(i64, usize)>,
    /// Which message boundary belongs to the streaming assistant, even before its first row.
    streaming_boundary: Option<usize>,
}

/// Supervisor updates with the same display ID share one line. Each restart stands alone.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Status {
    id: String,
    row: Row,
    /// First entry in the group, in Unix milliseconds.
    at: Option<i64>,
    /// Timestamp of the displayed update.
    displayed_at: Option<i64>,
}

impl Status {
    pub(super) fn from_entry(entry: &Value) -> Option<Self> {
        if str_field(entry, "type") != "custom" {
            return None;
        }
        let data = &entry["data"];
        let id = str_field(entry, "id");
        let at = crate::server::unix_millis_of(&entry["timestamp"]);
        let row = match str_field(entry, "customType") {
            "supervisor-status" => Row::Supervisor {
                key: data["displayId"].as_str().unwrap_or(id).to_owned(),
                message: str_field(data, "message").to_owned(),
                review_at: crate::server::unix_seconds_of(&data["reviewAt"]),
            },
            "server_restart" => Row::Restart(match str_field(data, "reason") {
                "server" => "Pi server restarted this session",
                "crash" => "Pi server restarted this session after a worker crash",
                _ => return None,
            }),
            _ => return None,
        };
        Some(Self {
            id: id.to_owned(),
            row,
            at,
            displayed_at: at,
        })
    }

    fn supervisor_key(&self) -> Option<&str> {
        match &self.row {
            Row::Supervisor { key, .. } => Some(key),
            _ => None,
        }
    }
}

fn status_groups(statuses: &[Status]) -> Vec<Status> {
    let mut groups: Vec<Status> = Vec::new();
    let mut positions = HashMap::<&str, usize>::new();
    for status in statuses {
        if let Some(key) = status.supervisor_key() {
            if let Some(&index) = positions.get(key) {
                let group = &mut groups[index];
                group.displayed_at = status.displayed_at;
                group.row.clone_from(&status.row);
                continue;
            }
            positions.insert(key, groups.len());
        }
        groups.push(status.clone());
    }
    groups.sort_by_key(|group| group.at);
    groups
}

fn message_at(message: &Value) -> Option<i64> {
    // A compaction summary is stamped when the compaction ran, not where
    // its messages were: it neither bounds nor places the lines.
    if message["role"] == "compactionSummary" {
        return None;
    }
    message["timestamp"].as_i64()
}

fn visible_statuses(statuses: &[Status], first_at: Option<i64>) -> Vec<Status> {
    let latest = statuses.iter().rev().find_map(Status::supervisor_key);
    let mut groups = status_groups(statuses);
    // Position follows the first entry, but the countdown follows the last update.
    groups.retain(|group| {
        group.supervisor_key().is_none()
            || match first_at {
                Some(first) => group.at >= Some(first),
                None => group.supervisor_key() == latest,
            }
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    for group in &mut groups {
        if let Row::Supervisor { key, review_at, .. } = &mut group.row
            && (Some(key.as_str()) != latest || review_at.is_some_and(|at| at <= now))
        {
            *review_at = None;
        }
    }
    groups
}

pub(super) fn parse_status_entries(data: &Value) -> Vec<Status> {
    data["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Status::from_entry)
        .collect()
}

impl Transcript {
    /// A new `[Supervisor]` line; earlier lines lose their countdown, as
    /// a new status replaces the TUI's.
    fn push_status(&mut self, status: &Status) -> Vec<Splice> {
        let mut splices = self.clear_countdowns(None);
        splices.extend(self.push_dated_row(status.row.clone(), status.displayed_at));
        splices
    }

    /// Drop `review_at` from every `[Supervisor]` line except group `keep`.
    fn clear_countdowns(&mut self, keep: Option<&str>) -> Vec<Splice> {
        let mut splices = Vec::new();
        for (ix, row) in self.rows.iter_mut().enumerate() {
            if let Row::Supervisor { key, review_at, .. } = row
                && review_at.is_some()
                && Some(key.as_str()) != keep
            {
                *review_at = None;
                splices.push(Splice {
                    range: ix..ix + 1,
                    count: 1,
                });
            }
        }
        splices
    }

    /// A live status entry: a new line, or the new message of its group's line.
    pub(super) fn update_status(&mut self, status: &Status) -> Vec<Splice> {
        let Some(group) = status.supervisor_key() else {
            if self.statuses.iter().any(|old| old.id == status.id) {
                return Vec::new();
            }
            self.statuses.push(status.clone());
            return self.insert_restart(status);
        };
        self.statuses.push(status.clone());
        let old = self
            .rows
            .iter()
            .rposition(|row| matches!(row, Row::Supervisor { key, .. } if key == group));
        let Some(ix) = old else {
            return self.push_status(status);
        };
        let mut splices = self.clear_countdowns(Some(group));
        self.row_times[ix] = status.displayed_at;
        self.rows[ix] = status.row.clone();
        splices.push(Splice {
            range: ix..ix + 1,
            count: 1,
        });
        splices
    }

    fn insert_restart(&mut self, status: &Status) -> Vec<Splice> {
        let index = self
            .row_times
            .iter()
            .position(|at| *at > status.at)
            .unwrap_or(self.rows.len());
        self.rows.insert(index, status.row.clone());
        self.row_times.insert(index, status.at);
        if let Some((open, _)) = &mut self.open
            && *open >= index
        {
            *open += 1;
        }
        if let Some(positions) = &mut self.attach_positions {
            for (_, row) in &mut positions.before_messages {
                if *row >= index {
                    *row += 1;
                }
            }
        }
        vec![Splice {
            range: index..index,
            count: 1,
        }]
    }

    /// Load attach history now. The status entries will arrive separately.
    pub fn load_attach_history(&mut self, history: &Value) -> Vec<Splice> {
        self.statuses.clear();
        self.attach_positions = Some(AttachStatusPositions::default());
        let mut splices = self.load_history_data(history);
        let partial = &history["streamingMessage"];
        if partial["role"] == "assistant" {
            splices.extend(self.on_live_message(partial, false));
        }
        splices
    }

    pub(super) fn load_history_data(&mut self, data: &Value) -> Vec<Splice> {
        self.tool_starts = data["toolCallStarts"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(id, at)| Some((id.clone(), at.as_u64()?)))
            .collect();
        let messages = data["messages"].as_array().map(Vec::as_slice);
        self.load_messages(messages.unwrap_or_default())
    }

    /// Replace history, placing the supervisor lines already known.
    pub fn load_messages(&mut self, messages: &[Value]) -> Vec<Splice> {
        let old = self.rows.len();
        self.rows.clear();
        self.row_times.clear();
        self.results.clear();
        self.last_tool_finish_ms = None;
        self.open = None;
        self.open_recorded_at = None;
        self.thinking_times.clear();
        self.prompt_cache = None;
        self.summary_at = None;
        self.user_open = false;
        self.background_job_running = false;
        let first_at = messages.iter().find_map(message_at);
        if let Some(positions) = &mut self.attach_positions {
            *positions = AttachStatusPositions::default();
        }
        let mut statuses = visible_statuses(&self.statuses, first_at)
            .into_iter()
            .peekable();
        for message in messages {
            if let Some(at) = message_at(message) {
                while let Some(status) = statuses.next_if(|s| s.at < Some(at)) {
                    self.row_times.push(status.displayed_at);
                    self.rows.push(status.row.clone());
                }
                self.record_message_position(at);
            }
            self.on_message(message, true);
        }
        for status in statuses {
            self.row_times.push(status.displayed_at);
            self.rows.push(status.row.clone());
        }
        vec![Splice {
            range: 0..old,
            count: self.rows.len(),
        }]
    }

    /// Merge late entries with any status events already displayed. Edit only
    /// status rows: live messages, open tools and notices stay in place.
    pub fn apply_attach_statuses(&mut self, event: &Value) -> Vec<Splice> {
        let Some(positions) = self.attach_positions.take() else {
            return Vec::new();
        };
        if event["success"] == false {
            return self.on_response(event);
        }
        let mut fetched = parse_status_entries(&event["data"]);
        if fetched.is_empty() && self.statuses.is_empty() {
            return Vec::new();
        }
        let fetched_ids: HashSet<_> = fetched.iter().map(|status| status.id.as_str()).collect();
        self.statuses
            .retain(|status| status.id.is_empty() || !fetched_ids.contains(status.id.as_str()));
        fetched.append(&mut self.statuses);
        self.statuses = fetched;
        self.place_attach_statuses(positions)
    }

    fn place_attach_statuses(&mut self, positions: AttachStatusPositions) -> Vec<Splice> {
        // An empty snapshot can receive its first message before the entries reply.
        let first_at = positions.before_messages.first().map(|&(at, _)| at);
        let mut statuses = visible_statuses(&self.statuses, first_at)
            .into_iter()
            .peekable();
        let mut inserts = BTreeMap::<usize, Vec<Status>>::new();
        let mut before_stream = None;
        for (index, (at, row)) in positions.before_messages.into_iter().enumerate() {
            while let Some(status) = statuses.next_if(|s| s.at < Some(at)) {
                inserts.entry(row).or_default().push(status);
            }
            if positions.streaming_boundary == Some(index) {
                // Later statuses can land at the same row when the stream is still empty.
                before_stream = Some(inserts.get(&row).map_or(0, Vec::len));
            }
        }
        if statuses.peek().is_some() {
            inserts.entry(self.rows.len()).or_default().extend(statuses);
        }
        for (index, row) in self.rows.iter().enumerate() {
            if matches!(row, Row::Supervisor { .. } | Row::Restart(_)) {
                inserts.entry(index).or_default();
            }
        }
        self.splice_status_rows(inserts, before_stream)
    }

    fn splice_status_rows(
        &mut self,
        inserts: BTreeMap<usize, Vec<Status>>,
        before_stream: Option<usize>,
    ) -> Vec<Splice> {
        let original_open = self.open.map(|(row, _)| row);
        let mut old_cursor = 0;
        let mut new_cursor = 0;
        inserts
            .into_iter()
            .map(|(index, rows)| {
                let start = new_cursor + (index - old_cursor);
                let remove = usize::from(matches!(
                    self.rows.get(start),
                    Some(Row::Supervisor { .. } | Row::Restart(_))
                ));
                let count = rows.len();
                let range = start..start + remove;
                self.row_times
                    .splice(range.clone(), rows.iter().map(|s| s.displayed_at));
                self.rows
                    .splice(range.clone(), rows.into_iter().map(|s| s.row));
                if let (Some(original), Some((open, _))) = (original_open, &mut self.open) {
                    if index < original {
                        *open = *open + count - remove;
                    } else if index == original {
                        *open += before_stream.unwrap_or(count);
                    }
                }
                old_cursor = index + remove;
                new_cursor = start + count;
                Splice { range, count }
            })
            .collect()
    }

    fn record_message_position(&mut self, at: i64) {
        if let Some(positions) = &mut self.attach_positions {
            positions.before_messages.push((at, self.rows.len()));
        }
    }

    pub(super) fn on_live_message(&mut self, message: &Value, end: bool) -> Vec<Splice> {
        if let Some(positions) = &mut self.attach_positions {
            let role = str_field(message, "role");
            let starts = match role {
                "assistant" => self.open.is_none(),
                "user" => !self.user_open,
                _ => end,
            };
            if starts {
                let at = message_at(message);
                if role == "assistant" {
                    positions.streaming_boundary = at.map(|_| positions.before_messages.len());
                }
                if let Some(at) = at {
                    positions.before_messages.push((at, self.rows.len()));
                }
            }
        }
        self.on_message(message, end)
    }
}
