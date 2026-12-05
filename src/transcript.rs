//! Transcript model fed by pi RPC events (`pi --mode rpc`, see
//! `packages/coding-agent/docs/rpc.md` in the pi fork).
//!
//! The model is pure: [`Transcript::apply`] takes one decoded stdout line and
//! returns the row splices the view must mirror in its scroller.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use gpui_kit::SharedString;
use serde_json::Value;

use crate::custom_message::CustomMessage;
use crate::dialog::Dialog;
use crate::narration::assistant_block_text;
use crate::questions::QuestionsRequest;

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// Text the user typed; Up/Down in the composer recalls these.
    User(SharedString, Option<crate::tree::PromptKey>),
    /// User-role text the user did not type (agent mailbox messages, extension
    /// prompts): shown like a user message, never recalled as a prompt.
    Incoming(SharedString),
    /// An image the user sent, under their message.
    UserImage(
        std::sync::Arc<gpui_kit::Image>,
        Option<crate::tree::PromptKey>,
    ),
    Text(SharedString),
    Thinking(SharedString),
    /// Render snapshots share the card until a live update changes it.
    Tool(Arc<ToolRow>),
    Notice {
        text: String,
        error: bool,
    },
    /// A `[Supervisor]` status line; `key` is its display group. Only the
    /// latest line keeps `review_at` (Unix s), for its countdown.
    Supervisor {
        key: String,
        message: String,
        review_at: Option<i64>,
    },
    /// A displayed custom message (Supervisor requests and instructions, loop
    /// prompts): a labelled card whose body expands on click.
    Custom(Box<CustomMessage>),
}

/// The countdown after the latest `[Supervisor]` line, as the TUI's.
pub fn review_countdown(review_at: i64, now: i64) -> String {
    let left = review_at - now;
    if left <= 0 {
        return "Review due…".to_owned();
    }
    format!("Next review in {}:{:02}", left / 60, left % 60)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolRow {
    pub id: String,
    pub name: String,
    pub summary: String,
    /// Pretty JSON for an expanded generic card; code is borrowed from `args`.
    pub formatted_args: OnceLock<String>,
    pub output: SharedString,
    pub images: Vec<std::sync::Arc<gpui_kit::Image>>,
    pub status: ToolStatus,
    /// The call's arguments, as streamed so far.
    pub args: Value,
    /// Share the result payload (edit diff, bash truncation, etc.) with replay and render snapshots.
    pub details: Option<Arc<Value>>,
    /// Execution start and end in Unix ms; history only knows the end.
    pub started_at: Option<u64>,
    pub finished_at: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolStatus {
    #[default]
    Pending,
    Running,
    Done,
    Error,
}

impl ToolRow {
    pub fn details(&self) -> &Value {
        self.details.as_deref().unwrap_or(&Value::Null)
    }

    pub fn generic_input(&self) -> Option<&str> {
        // These tools already show their arguments in the header.
        if matches!(self.name.as_str(), "ls" | "grep" | "find") {
            return None;
        }
        if let Some(code) = self.args["code"].as_str() {
            return Some(code);
        }
        if self.args.as_object()?.is_empty() {
            return None;
        }
        Some(self.formatted_args.get_or_init(|| {
            serde_json::to_string_pretty(&self.args).expect("format JSON tool arguments")
        }))
    }

    fn show_result(&mut self, result: &ToolResult) {
        self.status = result.status;
        self.output.clone_from(&result.output);
        self.images.clone_from(&result.images);
        self.details.clone_from(&result.details);
        if let (Some(answers), Some(details)) = (&result.queued_answers, &mut self.details)
            && details["queued"] == true
            && details["requestId"].as_str() == Some(&self.id)
        {
            Arc::make_mut(details)["answers"] = answers.clone();
        }
        self.started_at = result.started_at;
        self.finished_at = result.finished_at;
    }
}

fn find_tool_row<'a>(rows: &'a mut [Row], id: &str) -> Option<(usize, &'a mut ToolRow)> {
    rows.iter_mut()
        .enumerate()
        .rev()
        .find_map(|(ix, row)| match row {
            Row::Tool(tool) if tool.id == id => Some((ix, Arc::make_mut(tool))),
            _ => None,
        })
}

fn result_status(failed: bool) -> ToolStatus {
    match failed {
        true => ToolStatus::Error,
        false => ToolStatus::Done,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct ToolResult {
    output: SharedString,
    images: Vec<std::sync::Arc<gpui_kit::Image>>,
    status: ToolStatus,
    details: Option<Arc<Value>>,
    /// A subsequent inbox answer; a repeated queue receipt must not erase it.
    queued_answers: Option<Value>,
    started_at: Option<u64>,
    finished_at: Option<u64>,
}

/// Execution start and end of a tool call, Unix ms.
type Timing = (Option<u64>, Option<u64>);

/// Replace `range` of the previous rows with `count` rows of the current ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Splice {
    pub range: Range<usize>,
    pub count: usize,
}

#[derive(Debug, Default)]
pub struct Transcript {
    rows: Vec<Row>,
    /// Recorded source time for each displayed row; never the render or receipt time.
    row_times: Vec<Option<i64>>,
    results: HashMap<String, ToolResult>,
    /// Start row and row count of the assistant message being streamed.
    open: Option<(usize, usize)>,
    open_recorded_at: Option<i64>,
    /// A user message_start was seen and its message_end is pending.
    user_open: bool,
    running: bool,
    /// Open extension dialogs (`select`, `confirm`, `input`, `editor`), oldest first.
    dialogs: VecDeque<Dialog>,
    /// Open `ask_questions` requests, oldest first; pi shows one at a time.
    questions: VecDeque<QuestionsRequest>,
    /// `!` commands run so far, for their row ids.
    shells: usize,
    /// The session's `supervisor-status` entries (`get_entries`, then live
    /// `entry_appended`), placed among the messages at every history load.
    statuses: Vec<Status>,
    /// `get_messages`' `toolCallStarts`: when each history tool call started, Unix ms.
    tool_starts: HashMap<String, u64>,
    /// Row positions kept only until the attach's status entries arrive.
    attach_positions: Option<AttachStatusPositions>,
}

#[derive(Debug, Default)]
struct AttachStatusPositions {
    before_messages: Vec<(i64, usize)>,
    /// Which message boundary belongs to the streaming assistant, even before its first row.
    streaming_boundary: Option<usize>,
}

/// One `supervisor-status` entry: the TUI's `[Supervisor]` line. Entries
/// with the same `displayId` are one line that shows the latest message.
#[derive(Clone, Debug, PartialEq)]
struct Status {
    id: String,
    key: String,
    message: String,
    /// Unix milliseconds for transcript ordering.
    at: Option<i64>,
    /// Timestamp of the entry whose text is displayed (not the group position).
    displayed_at: Option<i64>,
    /// Unix seconds for the displayed countdown.
    review_at: Option<i64>,
}

const STATUS_TYPE: &str = "supervisor-status";

impl Status {
    fn from_entry(entry: &Value) -> Option<Self> {
        if str_field(entry, "type") != "custom" || str_field(entry, "customType") != STATUS_TYPE {
            return None;
        }
        let data = &entry["data"];
        let id = str_field(entry, "id");
        let at = crate::server::unix_millis_of(&entry["timestamp"]);
        let key = data["displayId"].as_str().unwrap_or(id).to_owned();
        Some(Self {
            id: id.to_owned(),
            key,
            message: str_field(data, "message").to_owned(),
            at,
            displayed_at: at,
            review_at: crate::server::unix_seconds_of(&data["reviewAt"]),
        })
    }

    fn row(&self) -> Row {
        Row::Supervisor {
            key: self.key.clone(),
            message: self.message.clone(),
            review_at: self.review_at,
        }
    }
}

/// One row per display group, at its first entry's time, with the group's
/// latest message.
fn status_groups(statuses: &[Status]) -> Vec<Status> {
    let mut groups: Vec<Status> = Vec::new();
    let mut positions = HashMap::<&str, usize>::new();
    for status in statuses {
        if let Some(&index) = positions.get(status.key.as_str()) {
            let group = &mut groups[index];
            group.displayed_at = status.displayed_at;
            group.message.clone_from(&status.message);
            group.review_at = status.review_at;
        } else {
            positions.insert(&status.key, groups.len());
            groups.push(status.clone());
        }
    }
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
    let Some(latest) = statuses.last() else {
        return Vec::new();
    };
    let mut groups = status_groups(statuses);
    // Position follows the first entry, but the countdown follows the last update.
    groups.retain(|group| match first_at {
        Some(first) => group.at >= Some(first),
        None => group.key == latest.key,
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    for group in &mut groups {
        if group.key != latest.key || group.review_at.is_some_and(|at| at <= now) {
            group.review_at = None;
        }
    }
    groups
}

fn parse_status_entries(data: &Value) -> Vec<Status> {
    data["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Status::from_entry)
        .collect()
}

impl Transcript {
    pub fn row_times(&self) -> &[Option<i64>] {
        &self.row_times
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The prompts the user typed, oldest first: what Up/Down recalls.
    pub fn typed_prompts(&self) -> Vec<&str> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                Row::User(text, _) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// True between `agent_start` and `agent_settled`.
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// From `get_state`'s `isStreaming` when attaching mid-turn, or false
    /// when the worker or the connection is gone.
    pub fn set_running(&mut self, running: bool) {
        self.running = running;
    }

    /// The extension dialog waiting for an answer.
    pub fn active_dialog(&self) -> Option<&Dialog> {
        self.dialogs.front()
    }

    /// The dialogs open when the client attached (the attach snapshot's
    /// `pending_dialogs`) replace the queue, so one answered or dismissed
    /// while detached is gone. The snapshot has no `questions` requests:
    /// the server's question list covers the ones still open.
    pub fn restore_dialogs(&mut self, requests: &[Value]) {
        self.dialogs = requests.iter().filter_map(Dialog::from_event).collect();
        self.questions.clear();
    }

    /// The client answered or cancelled dialog `id`.
    pub fn close_dialog(&mut self, id: &str) {
        self.dialogs.retain(|dialog| dialog.id != id);
    }

    /// The name of the latest tool call still running, if any.
    pub fn running_tool(&self) -> Option<&str> {
        self.rows.iter().rev().find_map(|row| match row {
            Row::Tool(tool) if tool.status == ToolStatus::Running => Some(tool.name.as_str()),
            _ => None,
        })
    }

    /// The `ask_questions` request waiting for an answer.
    pub fn active_questions(&self) -> Option<&QuestionsRequest> {
        self.questions.front()
    }

    /// Whether the `ask_questions` call `tool_call_id` waits for an answer.
    pub fn asks_in_call(&self, tool_call_id: &str) -> bool {
        self.questions
            .iter()
            .any(|request| request.tool_call_id.as_deref() == Some(tool_call_id))
    }

    /// The client answered or cancelled request `id`.
    pub fn close_questions(&mut self, id: &str) {
        self.questions.retain(|request| request.id != id);
    }

    /// A `!command` the user runs through RPC `bash`: a running bash card
    /// whose id is the request id; the `bash` response fills it in.
    pub fn start_shell(&mut self, command: &str) -> (String, Vec<Splice>) {
        self.shells += 1;
        let id = format!("shell-{}", self.shells);
        let args = serde_json::json!({ "command": command });
        let splices = self.push_row(Row::Tool(Arc::new(ToolRow {
            id: id.clone(),
            name: "bash".to_owned(),
            summary: tool_summary("bash", &args),
            status: ToolStatus::Running,
            args,
            ..Default::default()
        })));
        (id, splices)
    }

    /// Fill shell row `id` from a `BashResult` or a `bashExecution` message.
    fn finish_shell(&mut self, id: &str, result: Result<&Value, &str>) -> Vec<Splice> {
        let Some((ix, tool)) = find_tool_row(&mut self.rows, id) else {
            return Vec::new();
        };
        let (output, status, details) = match result {
            Ok(result) => {
                let failed = result["cancelled"] == true
                    || result["exitCode"].as_i64().is_some_and(|code| code != 0);
                let details = serde_json::json!({
                    "exitCode": result["exitCode"], "truncated": result["truncated"],
                    "fullOutputPath": result["fullOutputPath"],
                });
                (str_field(result, "output"), result_status(failed), details)
            }
            // An RPC failure has a reason, not a process exit code.
            Err(reason) => (
                reason,
                ToolStatus::Error,
                serde_json::json!({"exitCode": null}),
            ),
        };
        tool.output = output.into();
        tool.status = status;
        tool.details = Some(Arc::new(details));
        vec![Splice {
            range: ix..ix + 1,
            count: 1,
        }]
    }

    /// A new `[Supervisor]` line; earlier lines lose their countdown, as
    /// a new status replaces the TUI's.
    fn push_status(&mut self, status: &Status) -> Vec<Splice> {
        let mut splices = self.clear_countdowns(None);
        splices.extend(self.push_dated_row(status.row(), status.displayed_at));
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
    fn update_status(&mut self, status: &Status) -> Vec<Splice> {
        self.statuses.push(status.clone());
        let old = self
            .rows
            .iter()
            .rposition(|row| matches!(row, Row::Supervisor { key, .. } if *key == status.key));
        let Some(ix) = old else {
            return self.push_status(status);
        };
        let mut splices = self.clear_countdowns(Some(&status.key));
        self.row_times[ix] = status.displayed_at;
        self.rows[ix] = status.row();
        splices.push(Splice {
            range: ix..ix + 1,
            count: 1,
        });
        splices
    }

    pub fn push_notice(&mut self, text: impl Into<String>, error: bool) -> Vec<Splice> {
        self.push_dated_notice(text, error, None)
    }

    pub fn push_dated_notice(
        &mut self,
        text: impl Into<String>,
        error: bool,
        at: Option<i64>,
    ) -> Vec<Splice> {
        self.push_dated_row(
            Row::Notice {
                text: text.into(),
                error,
            },
            at,
        )
    }

    fn push_row(&mut self, row: Row) -> Vec<Splice> {
        self.push_dated_row(row, None)
    }

    fn push_dated_row(&mut self, row: Row, at: Option<i64>) -> Vec<Splice> {
        self.row_times.push(at);
        let start = self.rows.len();
        self.rows.push(row);
        vec![Splice {
            range: start..start,
            count: 1,
        }]
    }

    /// Apply one JSON line from pi's stdout.
    pub fn apply(&mut self, event: &Value) -> Vec<Splice> {
        let start = self.rows.len();
        let changes = self.apply_event(event);
        if matches!(
            str_field(event, "type"),
            "auto_retry_start"
                | "auto_retry_end"
                | "compaction_start"
                | "compaction_end"
                | "extension_error"
                | "extension_ui_request"
        ) {
            self.row_times[start..].fill(crate::server::unix_millis_of(&event["timestamp"]));
        }
        changes
    }

    fn apply_event(&mut self, event: &Value) -> Vec<Splice> {
        match str_field(event, "type") {
            "agent_start" => {
                self.running = true;
                Vec::new()
            }
            "agent_settled" => {
                self.running = false;
                Vec::new()
            }
            "message_start" | "message_update" => self.on_live_message(&event["message"], false),
            "message_end" => self.on_live_message(&event["message"], true),
            "tool_execution_start" => self.set_tool_result(event, ToolStatus::Running, None),
            "tool_execution_update" => {
                self.set_tool_result(event, ToolStatus::Running, Some(&event["partialResult"]))
            }
            "tool_execution_end" => {
                let status = result_status(event["isError"] == true);
                self.set_tool_result(event, status, Some(&event["result"]))
            }
            "response" => self.on_response(event),
            "auto_retry_start" => self.push_notice(retry_start_notice(event), true),
            "auto_retry_end" if event["success"].as_bool() == Some(false) => self.push_notice(
                format!("Retries failed: {}", str_field(event, "finalError")),
                true,
            ),
            "compaction_start" => self.push_notice(
                format!("Compacting context ({})", str_field(event, "reason")),
                false,
            ),
            "compaction_end" => self.on_compaction_end(event),
            "extension_error" => self.push_notice(
                format!(
                    "Extension error in {} ({}): {}",
                    str_field(event, "extensionPath"),
                    str_field(event, "event"),
                    str_field(event, "error")
                ),
                true,
            ),
            "extension_ui_request" => self.on_extension_ui(event),
            "entry_appended" => match Status::from_entry(&event["entry"]) {
                Some(status) => self.update_status(&status),
                None => Vec::new(),
            },
            "extension_ui_dismiss" => {
                let id = str_field(event, "id");
                self.close_questions(id);
                self.close_dialog(id);
                Vec::new()
            }
            _ => Vec::new(),
        }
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

    fn load_history_data(&mut self, data: &Value) -> Vec<Splice> {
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
        self.open = None;
        self.open_recorded_at = None;
        self.user_open = false;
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
                    self.rows.push(status.row());
                }
                self.record_message_position(at);
            }
            self.on_message(message, true);
        }
        for status in statuses {
            self.row_times.push(status.displayed_at);
            self.rows.push(status.row());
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
            if matches!(row, Row::Supervisor { .. }) {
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
                let remove =
                    usize::from(matches!(self.rows.get(start), Some(Row::Supervisor { .. })));
                let count = rows.len();
                let range = start..start + remove;
                self.row_times
                    .splice(range.clone(), rows.iter().map(|s| s.displayed_at));
                self.rows
                    .splice(range.clone(), rows.iter().map(Status::row));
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

    fn on_live_message(&mut self, message: &Value, end: bool) -> Vec<Splice> {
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

    fn on_message(&mut self, message: &Value, end: bool) -> Vec<Splice> {
        if message["role"] == "assistant" {
            return self.on_assistant(message, end);
        }
        let start = self.rows.len();
        let edits = self.non_assistant_message(message, end);
        let at = crate::server::unix_millis_of(&message["timestamp"]);
        self.row_times.resize(self.rows.len(), None);
        self.row_times[start..].fill(at);
        edits
    }

    fn non_assistant_message(&mut self, message: &Value, end: bool) -> Vec<Splice> {
        match str_field(message, "role") {
            "user" => self.on_user_message(message, end),
            _ if !end => Vec::new(),
            "toolResult" => {
                let status = result_status(message["isError"] == true);
                let id = str_field(message, "toolCallId");
                let timing = (
                    self.tool_starts.get(id).copied(),
                    crate::server::unix_millis_of(&message["timestamp"])
                        .and_then(|ms| u64::try_from(ms).ok()),
                );
                self.record_result(
                    id,
                    str_field(message, "toolName"),
                    status,
                    Some(message),
                    timing,
                )
            }
            "bashExecution" => {
                let (id, splices) = self.start_shell(str_field(message, "command"));
                self.finish_shell(&id, Ok(message));
                splices
            }
            "custom" if message["display"].as_bool() == Some(true) => {
                let card = crate::custom_message::custom_message(
                    str_field(message, "customType"),
                    &content_text(&message["content"]),
                );
                self.push_row(Row::Custom(Box::new(card)))
            }
            "branchSummary" => self.push_notice(
                format!("[branch summary] {}", str_field(message, "summary")),
                false,
            ),
            // Collapsed, as in the TUI: its token counts, the summary once expanded.
            "compactionSummary" => self.push_row(Row::Custom(Box::new(CustomMessage {
                label: "[compaction]".into(),
                summary: compaction_line(message),
                body: str_field(message, "summary").trim().to_owned(),
            }))),
            "" | "custom" => Vec::new(),
            other => self.push_notice(format!("[{other} message]"), false),
        }
    }

    fn on_user_message(&mut self, message: &Value, end: bool) -> Vec<Splice> {
        // A streamed user message arrives as message_start then message_end;
        // history loads only see the final message.
        let streamed = std::mem::replace(&mut self.user_open, !end);
        if end && streamed {
            return Vec::new();
        }
        let start = self.rows.len();
        let text = text_blocks(&message["content"]);
        let extension = message["inputSource"].as_str() == Some("extension");
        let mut splices = Vec::new();
        let text = if extension && let Some((sender, body)) = parse_mailbox_message(&text) {
            if let Some(line) = mailbox_event_line(body) {
                return self.push_notice(line, false);
            }
            if sender == "main" {
                splices.extend(self.apply_queued_answer(body));
            }
            format!("From {sender}:\n{}", body.trim_end())
        } else {
            text
        };
        let key = (!extension)
            .then(|| crate::tree::PromptKey::from_message(message))
            .flatten();
        if !text.is_empty() {
            self.rows.push(match extension {
                true => Row::Incoming(text.into()),
                false => Row::User(text.into(), key.clone()),
            });
        }
        self.rows.extend(
            content_images(&message["content"]).map(|image| Row::UserImage(image, key.clone())),
        );
        splices.push(Splice {
            range: start..start,
            count: self.rows.len() - start,
        });
        splices
    }

    fn apply_queued_answer(&mut self, body: &str) -> Option<Splice> {
        let id = crate::questions::queued_answer_request_id(body)?;
        let (index, tool) = find_tool_row(&mut self.rows, id)?;
        if tool.name != "ask_questions" || tool.args["blocking"] != false {
            return None;
        }
        let answers = crate::questions::parse_queued_answers(body, id, &tool.args["questions"])?;
        let result = self.results.entry(id.to_owned()).or_default();
        result.queued_answers = Some(Value::Object(answers));
        tool.show_result(result);
        Some(Splice {
            range: index..index + 1,
            count: 1,
        })
    }

    fn on_assistant(&mut self, message: &Value, end: bool) -> Vec<Splice> {
        let (start, old_len) = self.open.unwrap_or((self.rows.len(), 0));
        let new_rows = self.assistant_rows(message);
        let count = new_rows.len();
        let at = crate::server::unix_millis_of(&message["timestamp"]).or(self.open_recorded_at);
        self.open_recorded_at = if end { None } else { at };
        self.row_times
            .splice(start..start + old_len, std::iter::repeat_n(at, count));
        self.rows.splice(start..start + old_len, new_rows);
        self.open = if end { None } else { Some((start, count)) };
        if old_len == 0 && count == 0 {
            return Vec::new();
        }
        vec![Splice {
            range: start..start + old_len,
            count,
        }]
    }

    fn assistant_rows(&self, message: &Value) -> Vec<Row> {
        let blocks = message["content"].as_array().map(Vec::as_slice);
        let mut rows: Vec<Row> = blocks
            .unwrap_or_default()
            .iter()
            .filter_map(|block| self.block_row(block))
            .collect();
        if let Some(error) = message["errorMessage"].as_str() {
            // A user abort is not a failure: the tool cards already show it.
            rows.push(Row::Notice {
                text: error.to_owned(),
                error: message["stopReason"] != "aborted",
            });
        }
        rows
    }

    fn block_row(&self, block: &Value) -> Option<Row> {
        if let Some(text) = assistant_block_text(block) {
            return Some(Row::Text(text.into()));
        }
        match str_field(block, "type") {
            "thinking" => {
                let thinking = str_field(block, "thinking").trim();
                (!thinking.is_empty()).then(|| Row::Thinking(thinking.into()))
            }
            "toolCall" => Some(Row::Tool(Arc::new(self.tool_row(block)))),
            _ => None,
        }
    }

    fn tool_row(&self, block: &Value) -> ToolRow {
        let name = str_field(block, "name");
        let args = &block["arguments"];
        let mut tool = ToolRow {
            id: str_field(block, "id").to_owned(),
            name: name.to_owned(),
            summary: tool_summary(name, args),
            args: args.clone(),
            ..Default::default()
        };
        if let Some(result) = self.results.get(&tool.id) {
            tool.show_result(result);
        }
        tool
    }

    fn set_tool_result(
        &mut self,
        event: &Value,
        status: ToolStatus,
        result: Option<&Value>,
    ) -> Vec<Splice> {
        let timing = (event["startedAt"].as_u64(), event["finishedAt"].as_u64());
        self.record_result(
            str_field(event, "toolCallId"),
            str_field(event, "toolName"),
            status,
            result,
            timing,
        )
    }

    /// `result` is a tool result (`content`, optional `details`): an
    /// execution event's result or a history `toolResult` message.
    fn record_result(
        &mut self,
        id: &str,
        name: &str,
        status: ToolStatus,
        result: Option<&Value>,
        (started_at, finished_at): Timing,
    ) -> Vec<Splice> {
        let row = find_tool_row(&mut self.rows, id);
        let is_read = row
            .as_ref()
            .map_or(name == "read", |(_, tool)| tool.name == "read");
        let entry = self.results.entry(id.to_owned()).or_default();
        entry.status = status;
        if let Some(result) = result {
            let content = &result["content"];
            entry.images = if is_read {
                content_images(content).collect()
            } else {
                Vec::new()
            };
            entry.output = if entry.images.is_empty() {
                content_text(content)
            } else {
                text_blocks(content)
            }
            .into();
            if !result["details"].is_null() {
                entry.details = Some(Arc::new(result["details"].clone()));
            }
        }
        entry.started_at = started_at.or(entry.started_at);
        entry.finished_at = finished_at.or(entry.finished_at);
        let Some((index, tool)) = row else {
            return Vec::new();
        };
        tool.show_result(entry);
        vec![Splice {
            range: index..index + 1,
            count: 1,
        }]
    }

    fn on_response(&mut self, event: &Value) -> Vec<Splice> {
        let id = str_field(event, "id");
        let command = str_field(event, "command");
        let failed = event["success"] == false;
        if command == "get_entries" {
            // If a tree reload overlaps an attach, its response takes precedence.
            self.attach_positions = None;
        }
        if command == "bash" && id.starts_with("shell-") {
            let result = if failed {
                Err(str_field(event, "error"))
            } else {
                Ok(&event["data"])
            };
            return self.finish_shell(id, result);
        }
        let data = &event["data"];
        match command {
            _ if failed => self.push_notice(
                format!("{command} failed: {}", str_field(event, "error")),
                true,
            ),
            "get_entries" => {
                self.statuses = parse_status_entries(data);
                Vec::new()
            }
            "get_messages" => self.load_history_data(data),
            _ => Vec::new(),
        }
    }

    fn on_compaction_end(&mut self, event: &Value) -> Vec<Splice> {
        if let Some(error) = event["errorMessage"].as_str() {
            const PREFIX: &str = "Compaction failed: ";
            if error.starts_with(PREFIX) {
                return self.push_notice(error, true);
            }
            return self.push_notice(format!("{PREFIX}{error}"), true);
        }
        if event["aborted"].as_bool() == Some(true) {
            return self.push_notice("Compaction aborted", true);
        }
        self.push_notice("Context compacted", false)
    }

    fn on_extension_ui(&mut self, event: &Value) -> Vec<Splice> {
        let method = str_field(event, "method");
        match method {
            "select" | "confirm" | "input" | "editor" => match Dialog::from_event(event) {
                Some(dialog) => {
                    self.dialogs.push_back(dialog);
                    Vec::new()
                }
                None => self.push_notice(format!("Unreadable {method} request: {event}"), true),
            },
            "questions" => match QuestionsRequest::from_event(event) {
                Some(request) => {
                    self.questions.push_back(request);
                    Vec::new()
                }
                None => self.push_notice(format!("Unreadable questions request: {event}"), true),
            },
            "notify" => {
                let error = str_field(event, "notifyType") == "error";
                self.push_notice(str_field(event, "message"), error)
            }
            _ => Vec::new(),
        }
    }
}

fn retry_start_notice(event: &Value) -> String {
    let delay_ms = event["delayMs"].as_f64().unwrap_or_default().max(0.0);
    let seconds = delay_ms / 1000.0;
    let error = str_field(event, "errorMessage");
    format!(
        "Retry {}/{} in {seconds}s: {error}",
        event["attempt"], event["maxAttempts"]
    )
}

/// `value[key]` as a string; empty when it is not one.
pub(crate) fn str_field<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// Split at the first blank line followed by a `Message:` line. Leave the body untouched.
fn split_mailbox_message(text: &str) -> Option<(&str, &str)> {
    text.match_indices("\nMessage:")
        .find_map(|(offset, marker)| {
            let before = &text[..offset];
            let header = before
                .strip_suffix('\r')
                .unwrap_or(before)
                .strip_suffix('\n')?;
            let after = &text[offset + marker.len()..];
            let body = after
                .strip_prefix("\r\n")
                .or_else(|| after.strip_prefix('\n'))?;
            Some((header.trim_end_matches('\r'), body))
        })
}

/// A mailbox message whose body is a JSON runtime event, as one readable line.
fn mailbox_event_line(body: &str) -> Option<String> {
    let event: Value = serde_json::from_str(body.trim()).ok()?;
    let required = |key: &str| event[key].as_str().filter(|s| !s.trim().is_empty());
    let short = |id: &str| id.get(..8).unwrap_or(id).to_owned();
    match str_field(&event, "type") {
        "multi_agent_terminal" => {
            let agent = short(required("agentId")?);
            Some(match required("eventKind")? {
                "detached_job_completed" => format!("Background job {agent} finished"),
                "detached_job_failed" => format!("Background job {agent} failed"),
                kind => format!("Agent {agent}: {}", kind.replace('_', " ")),
            })
        }
        "supervisor_response" => {
            let answered = event["response"]["answeredBy"]
                .as_str()
                .or(event["answeredBy"].as_str())
                .unwrap_or("Supervisor");
            Some(format!(
                "{} answered {} {}",
                answered,
                required("requestKind")?.replace('_', " "),
                short(required("requestId")?)
            ))
        }
        _ => None,
    }
}

/// Parse an extension mailbox envelope and retain its sender metadata in the transcript.
fn parse_mailbox_message(text: &str) -> Option<(String, &str)> {
    let (header, body) = split_mailbox_message(text)?;
    let mut lines = header.lines();
    if lines.next()? != "From:" {
        return None;
    }
    let mut agent = None;
    let mut host = None;
    let mut session = None;
    for line in lines {
        if let Some(value) = line.strip_prefix("- agent: ") {
            agent = Some(value.trim());
        } else if let Some(value) = line.strip_prefix("- host: ") {
            host = Some(value.split(" (reply with").next()?.trim());
        } else {
            let value = line.strip_prefix("- session: ")?;
            session = Some(value.trim());
        }
    }
    let mut sender = agent.filter(|name| !name.is_empty())?.to_owned();
    if let Some(host) = host {
        sender.push_str(&format!(" @ {host}"));
    }
    if let Some(session) = session {
        sender.push_str(&format!(" / {session}"));
    }
    Some((sender, body))
}

/// The text blocks of a user message's `content`; its images are rows of their own.
pub(crate) fn text_blocks(content: &Value) -> String {
    join_content_blocks(content, None)
}

/// The images of a message `content` (`{type: "image", data: <base64>, mimeType}`);
/// one that does not decode is left out with a log line.
fn content_images(content: &Value) -> impl Iterator<Item = std::sync::Arc<gpui_kit::Image>> + '_ {
    use base64::Engine as _;
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    blocks
        .iter()
        .filter(|b| b["type"] == "image")
        .filter_map(|block| {
            let mime = str_field(block, "mimeType");
            let Some(format) = gpui_kit::ImageFormat::from_mime_type(mime) else {
                log::warn!("message image: unsupported type {mime:?}");
                return None;
            };
            match base64::engine::general_purpose::STANDARD.decode(str_field(block, "data")) {
                Ok(bytes) => Some(std::sync::Arc::new(gpui_kit::Image::from_bytes(
                    format, bytes,
                ))),
                Err(err) => {
                    log::warn!("message image: {err}");
                    None
                }
            }
        })
}

/// Text of a message `content`: a string or an array of content blocks.
pub fn content_text(content: &Value) -> String {
    join_content_blocks(content, Some("[image]"))
}

fn join_content_blocks(content: &Value, image_placeholder: Option<&str>) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    blocks
        .iter()
        .filter_map(|block| match str_field(block, "type") {
            "text" => Some(str_field(block, "text")),
            "image" => image_placeholder,
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

const SUMMARY_MAX_CHARS: usize = 200;

/// Arguments that say what a call does, most telling first; a tool
/// without one of them is summarized by its first string argument.
const SUMMARY_KEYS: &[&str] = &[
    "command",
    "code",
    "path",
    "pattern",
    "query",
    "url",
    "objective",
    "action",
    "name",
];

/// The TUI's collapsed compaction line: "Compacted from 9.0k to 1.2k tokens;
/// kept 800 tokens in 3.4s".
fn compaction_line(message: &Value) -> String {
    let tokens = |key: &str| message[key].as_u64().map(token_count);
    let before = tokens("tokensBefore").unwrap_or_else(|| "?".into());
    let mut line = match tokens("tokensAfter") {
        Some(after) => format!("Compacted from {before} to {after} tokens"),
        None => format!("Compacted from {before} tokens"),
    };
    if let Some(kept) = tokens("keptFromPreviousContextTokens") {
        line.push_str(&format!("; kept {kept} tokens"));
    }
    if let Some(remote) = tokens("compactedResultTokens") {
        line.push_str(&format!("; remote result {remote} tokens"));
    }
    match message["durationMs"].as_u64() {
        Some(ms) if ms < 1000 => line.push_str(&format!(" in {ms}ms")),
        Some(ms) => line.push_str(&format!(" in {:.1}s", ms as f64 / 1000.)),
        None => {}
    }
    line
}

/// `formatTokenCount`: under 1000 as is, else thousands with one decimal.
fn token_count(tokens: u64) -> String {
    match tokens < 1000 {
        true => tokens.to_string(),
        false => format!("{:.1}k", tokens as f64 / 1000.),
    }
}

/// One line for the card header: the main argument, whitespace collapsed.
pub(crate) fn tool_summary(name: &str, args: &Value) -> String {
    let key = match name {
        "bash" => Some("command"),
        "read" | "write" | "edit" | "ls" => Some("path"),
        "grep" | "find" => Some("pattern"),
        _ => SUMMARY_KEYS
            .iter()
            .copied()
            .find(|key| args[*key].is_string()),
    };
    let main = key
        .and_then(|key| args[key].as_str())
        .or_else(|| args.as_object()?.values().find_map(Value::as_str));
    if let Some(value) = main {
        return collapsed_summary(value);
    }
    if let Some(questions) = args["questions"].as_array() {
        let prompts = questions
            .iter()
            .filter_map(|question| question["question"].as_str());
        return joined_summary(prompts, " · ");
    }
    clipped_summary(args.to_string().chars())
}

/// Collapse whitespace without scanning to the end of a word that the header clips.
fn collapsed_summary(value: &str) -> String {
    let mut chars = value.trim_start().chars().peekable();
    clipped_summary(std::iter::from_fn(|| {
        let ch = chars.next()?;
        if !ch.is_whitespace() {
            return Some(ch);
        }
        while chars.next_if(|ch| ch.is_whitespace()).is_some() {}
        chars.peek().map(|_| ' ')
    }))
}

/// Join only as much text as the header can display.
fn joined_summary<'a>(parts: impl Iterator<Item = &'a str>, separator: &'a str) -> String {
    let chars = parts.enumerate().flat_map(|(index, part)| {
        let prefix = if index == 0 { "" } else { separator };
        prefix.chars().chain(part.chars())
    });
    clipped_summary(chars)
}

fn clipped_summary(mut chars: impl Iterator<Item = char>) -> String {
    let mut summary: String = chars.by_ref().take(SUMMARY_MAX_CHARS).collect();
    if chars.next().is_some() {
        summary.push('…');
    }
    summary
}

#[cfg(test)]
mod tests;
