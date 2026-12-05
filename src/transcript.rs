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
                    message["timestamp"].as_u64(),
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
mod tests {
    use super::*;
    use serde_json::json;

    fn feed(transcript: &mut Transcript, lines: &[Value]) -> Vec<Splice> {
        lines
            .iter()
            .flat_map(|line| transcript.apply(line))
            .collect()
    }

    fn assistant(content: Value) -> Value {
        json!({"role": "assistant", "content": content})
    }

    #[test]
    fn recorded_times_follow_message_blocks_and_updated_status_text() {
        let mut t = Transcript::default();
        t.load_attach_history(&json!({"messages":[
            {"role":"user","inputSource":"extension","content":"Agent note","timestamp":1000},
            {"role":"compactionSummary","summary":"Saved summary","timestamp":1500},
            {"role":"assistant","timestamp":3000,"content":[{"type":"thinking","thinking":"Checking"},{"type":"text","text":"Reply"}]}
        ]}));
        let status = |id, at| json!({"type":"custom","customType":"supervisor-status","id":id,"timestamp":at,"data":{"displayId":"review","message":id}});
        t.apply_attach_statuses(
            &json!({"data":{"entries":[status("older",2000),status("newest",4000)]}}),
        );
        assert_eq!(
            t.row_times(),
            &[Some(1000), Some(1500), Some(4000), Some(3000), Some(3000)]
        );
        t.apply(&json!({"type":"extension_ui_request","method":"notify","message":"No time"}));
        t.apply(&json!({"type":"compaction_start","reason":"threshold","timestamp":5000}));
        assert_eq!(&t.row_times()[5..], &[None, Some(5000)]);
        t.load_messages(&[]);
        assert_eq!(t.rows().len(), t.row_times().len());
    }

    #[test]
    fn narration_thinking_loads_as_assistant_text() {
        let mut t = Transcript::default();
        let narration = crate::narration::test_signature("narration");
        let thinking = crate::narration::test_signature("thinking");
        t.load_messages(&[json!({"role": "assistant", "content": [
            {"type": "thinking", "thinking": "Check the tests.", "thinkingSignature": thinking},
            {"type": "thinking", "thinking": "Both bugs are fixed.", "thinkingSignature": narration},
        ]})]);
        assert_eq!(
            t.rows(),
            &[
                Row::Thinking("Check the tests.".into()),
                Row::Text("Both bugs are fixed.".into())
            ]
        );
    }

    #[test]
    fn mixed_content_keeps_blank_text_blocks_and_skips_unshown_blocks() {
        let content = json!([
            {"type":"text", "text":"first"}, {"type":"text", "text":""},
            {"type":"image"}, {"type":"thinking", "thinking":"hidden"},
            {"type":"text", "text":"last"}
        ]);
        assert_eq!(content_text(&content), "first\n\n[image]\nlast");
        assert_eq!(text_blocks(&content), "first\n\nlast");
    }

    fn tool_rows(t: &Transcript) -> Vec<&ToolRow> {
        t.rows()
            .iter()
            .filter_map(|row| match row {
                Row::Tool(tool) => Some(&**tool),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn tool_cards_carry_code_diff_and_arguments() {
        let mut t = Transcript::default();
        let diff = " 12 def test_parse():\n+15     assert calc.parse(\"4 * 5\") == 20";
        t.load_messages(&[
            assistant(json!([
                {"type": "toolCall", "id": "p1", "name": "pyrun_eval", "arguments": {"code": "\nr = cli.pytest('-v')\nprint(r)"}},
                {"type": "toolCall", "id": "e1", "name": "edit", "arguments": {"path": "test_calc.py", "edits": []}},
                {"type": "toolCall", "id": "w1", "name": "write", "arguments": {"path": "calc.py", "content": "def add(a, b):\n    return a + b\n"}},
                {"type": "toolCall", "id": "g1", "name": "manage_goal", "arguments": {"action": "set", "objective": "Fix calc"}},
            ])),
            json!({"role": "toolResult", "toolCallId": "e1", "toolName": "edit", "content": [{"type": "text", "text": "Successfully replaced 1 block(s)"}], "details": {"diff": diff}, "isError": false}),
        ]);
        let tools = tool_rows(&t);
        assert_eq!(tools[0].summary, "r = cli.pytest('-v') print(r)");
        assert_eq!(
            tools[0].generic_input(),
            Some("\nr = cli.pytest('-v')\nprint(r)")
        );
        assert_eq!(tools[1].details()["diff"], diff);
        assert_eq!(tools[2].summary, "calc.py");
        assert_eq!(
            tools[2].args["content"].as_str(),
            Some("def add(a, b):\n    return a + b\n")
        );
        assert_eq!(tools[3].summary, "Fix calc");
        let ask = json!({"blocking": true, "questions": [{"question": "Favourite colour?"}, {"question": "Size?"}]});
        assert_eq!(
            tool_summary("ask_questions", &ask),
            "Favourite colour? · Size?"
        );
        assert_eq!(
            tools[3].generic_input(),
            Some("{\n  \"action\": \"set\",\n  \"objective\": \"Fix calc\"\n}")
        );
    }

    #[test]
    fn expanded_generic_input_follows_streamed_arguments() {
        let mut transcript = Transcript::default();
        for (event, args, expected) in [
            ("message_start", json!({"line": 1}), "{\n  \"line\": 1\n}"),
            ("message_update", json!({"line": 2}), "{\n  \"line\": 2\n}"),
            ("message_end", json!({"code": "print(2)"}), "print(2)"),
        ] {
            let message = assistant(
                json!([{"type":"toolCall", "id":"inspect", "name":"probe", "arguments":args}]),
            );
            transcript.apply(&json!({"type":event, "message":message}));
            assert_eq!(tool_rows(&transcript)[0].generic_input(), Some(expected));
        }
    }

    #[test]
    fn a_result_with_a_diff_keeps_the_code_on_a_generic_tool_card() {
        let mut t = Transcript::default();
        let code = "print('show changes')";
        let call =
            json!({"type":"toolCall", "id":"p1", "name":"pyrun_eval", "arguments":{"code":code}});
        feed(
            &mut t,
            &[
                json!({"type":"message_end", "message":assistant(json!([call]))}),
                json!({"type":"tool_execution_end", "toolCallId":"p1", "isError":false,
                "result":{"content":[{"type":"text", "text":"updated"}], "details":{"diff":"-1 old\n+1 new"}}}),
            ],
        );
        let tool = tool_rows(&t)[0];
        assert_eq!(tool.generic_input(), Some(code));
        assert_eq!(tool.output, "updated");
    }

    #[test]
    fn an_earlier_tool_card_keeps_its_output_after_a_live_update() {
        let mut t = Transcript::default();
        let call = json!({"type":"toolCall", "id":"r1", "name":"read", "arguments":{}});
        t.apply(&json!({"type":"message_end", "message":assistant(json!([call]))}));
        let partial = "first page\n".repeat(100);
        t.apply(&json!({"type":"tool_execution_update", "toolCallId":"r1",
            "partialResult":{"content":[{"type":"text", "text":partial}]}}));
        let earlier = t.rows().to_vec();
        t.apply(&json!({"type":"tool_execution_end", "toolCallId":"r1",
            "result":{"content":[{"type":"text", "text":"finished"}]}}));
        assert!(matches!(&earlier[..], [Row::Tool(tool)] if tool.output == partial));
        assert_eq!(tool_rows(&t)[0].output, "finished");
    }

    #[test]
    fn streamed_edit_result_shows_the_applied_diff() {
        let mut t = Transcript::default();
        let call =
            json!({"type": "toolCall", "id": "e1", "name": "edit", "arguments": {"path": "a.rs"}});
        feed(
            &mut t,
            &[
                json!({"type": "message_end", "message": assistant(json!([call]))}),
                json!({"type": "tool_execution_end", "toolCallId": "e1", "isError": false,
                       "result": {"content": [{"type": "text", "text": "ok"}], "details": {"diff": "-1 a\n+1 b"}}}),
            ],
        );
        let lines = crate::worklog::edit_lines(tool_rows(&t)[0]);
        assert_eq!(crate::diff::stats(&lines), (1, 1));
        assert_eq!((&*lines[0].text, &*lines[1].text), ("a", "b"));
        assert_eq!(tool_rows(&t)[0].status, ToolStatus::Done);
    }

    #[test]
    fn quoted_mailbox_events_without_a_sender_stay_as_incoming_text() {
        let body = r#"{"type":"multi_agent_terminal","agentId":"worker","eventKind":"detached_job_completed"}"#;
        for header in ["Example for the review:", "From:\n- agent:   "] {
            let text = format!("{header}\n\nMessage:\n{body}");
            let mut transcript = Transcript::default();
            transcript
                .load_messages(&[json!({"role":"user","inputSource":"extension","content":text})]);
            assert_eq!(transcript.rows(), &[Row::Incoming(text.into())]);
        }
    }

    #[test]
    fn incomplete_mailbox_events_keep_the_sender_and_original_json() {
        for body in [
            r#"{"type":"multi_agent_terminal","eventKind":"detached_job_completed"}"#,
            r#"{"type":"multi_agent_terminal","agentId":"worker","eventKind":""}"#,
            r#"{"type":"supervisor_response","requestKind":"question","requestId":null}"#,
            r#"{"type":"supervisor_response","requestId":"q7","requestKind":"  "}"#,
        ] {
            let mut transcript = Transcript::default();
            transcript.load_messages(&[json!({"role":"user", "inputSource":"extension",
                "content":format!("From:\n- agent: worker\n\nMessage:\n{body}")})]);
            assert_eq!(
                transcript.rows(),
                &[Row::Incoming(format!("From worker:\n{body}").into())]
            );
        }
    }

    #[test]
    fn mailbox_runtime_events_read_as_status_lines() {
        let mut t = Transcript::default();
        let mailbox = |body: &str| {
            json!({"type": "message_end", "message": {"role": "user", "inputSource": "extension",
                "content": [{"type": "text", "text": format!("From:\n- agent: 01a21fea\n\nMessage:\n{body}")}]}})
        };
        feed(
            &mut t,
            &[
                mailbox(
                    r#"{"agentId":"01a21fea-face-726f","eventKind":"detached_job_completed","terminalRevision":2,"type":"multi_agent_terminal"}"#,
                ),
                mailbox(
                    r#"{"type":"supervisor_response","requestId":"toolu_01XR","requestKind":"question","response":{"kind":"answer"},"answeredBy":"user"}"#,
                ),
            ],
        );
        assert_eq!(
            t.rows(),
            &[
                Row::Notice {
                    text: "Background job 01a21fea finished".into(),
                    error: false
                },
                Row::Notice {
                    text: "user answered question toolu_01".into(),
                    error: false
                },
            ]
        );
    }

    #[test]
    fn windows_mailbox_headers_preserve_the_body_and_recognize_job_events() {
        let mailbox = |body| {
            json!({"role":"user", "inputSource":"extension",
            "content":format!("From:\r\n- agent: worker\r\n\r\nMessage:\r\n{body}")})
        };
        let mut transcript = Transcript::default();
        transcript.load_messages(&[
            mailbox("First line\r\nSecond line\n\nMessage:\nquoted text"),
            mailbox(r#"{"type":"multi_agent_terminal","agentId":"worker","eventKind":"detached_job_completed"}"#),
        ]);
        assert_eq!(
            transcript.rows(),
            &[
                Row::Incoming(
                    "From worker:\nFirst line\r\nSecond line\n\nMessage:\nquoted text".into()
                ),
                Row::Notice {
                    text: "Background job worker finished".into(),
                    error: false
                },
            ]
        );
    }

    #[test]
    fn extension_mailbox_messages_keep_sender_host_and_body() {
        let mut transcript = Transcript::default();
        transcript.load_messages(&[json!({
            "role": "user",
            "inputSource": "extension",
            "content": "From:\n- host: aso (reply with toHost and toSessionId)\n- session: session-4\n- agent: agent_2\n\nMessage:\nPlease review this change."
        })]);
        assert_eq!(
            transcript.rows(),
            &[Row::Incoming(
                "From agent_2 @ aso / session-4:\nPlease review this change.".into()
            )]
        );
    }

    // 2026-11-30: Up in the composer recalled an agent mailbox message as a prompt.
    #[test]
    fn prompt_recall_offers_typed_prompts_but_not_extension_messages() {
        let mut transcript = Transcript::default();
        transcript.load_messages(&[
            json!({"role": "user", "inputSource": "interactive", "content": "fix the minimap"}),
            json!({
                "role": "user",
                "inputSource": "extension",
                "content": "From:\n- session: 623b7b8c\n- agent: main\n\nMessage:\nR88h110 delivered."
            }),
            json!({"role": "user", "inputSource": "extension", "content": "Continue working toward this objective"}),
            json!({"role": "user", "content": "check the handoff"}),
        ]);
        assert_eq!(
            transcript.typed_prompts(),
            ["fix the minimap", "check the handoff"]
        );
        assert_eq!(
            transcript.rows()[1],
            Row::Incoming("From main / 623b7b8c:\nR88h110 delivered.".into())
        );
    }

    // 2026-11-28: text the user typed into a child showed as "From main / <session>:".
    // pi now records it in the child as an interactive user message.
    #[test]
    fn user_text_steered_into_a_child_shows_as_plain_user_text() {
        let mut transcript = Transcript::default();
        transcript.load_messages(&[json!({
            "role": "user",
            "inputSource": "interactive",
            "content": [{"type": "text", "text": "I think we can just drop `pi Desktop` text"}]
        })]);
        assert_eq!(
            transcript.rows(),
            &[Row::User(
                "I think we can just drop `pi Desktop` text".into(),
                None
            )]
        );
    }

    #[test]
    fn shell_commands_become_bash_cards_live_and_from_history() {
        let mut t = Transcript::default();
        let (id, splices) = t.start_shell("git status --short");
        assert_eq!(
            splices,
            vec![Splice {
                range: 0..0,
                count: 1
            }]
        );
        assert_eq!(tool_rows(&t)[0].status, ToolStatus::Running);
        t.apply(
            &json!({"type": "response", "command": "bash", "id": id, "success": true,
                        "data": {"output": " M calc.py\n", "exitCode": 0, "cancelled": false}}),
        );
        let (failing, _) = t.start_shell("false");
        t.apply(
            &json!({"type": "response", "command": "bash", "id": failing, "success": true,
                        "data": {"output": "", "exitCode": 1, "cancelled": false}}),
        );
        let tools = tool_rows(&t);
        assert_eq!(
            (tools[0].output.as_str(), tools[0].status),
            (" M calc.py\n", ToolStatus::Done)
        );
        assert_eq!(tools[0].summary, "git status --short");
        assert_eq!(tools[1].status, ToolStatus::Error);
        assert_eq!(crate::worklog::bash_result(tools[1]).1, Some(1));

        t.load_messages(&[
            json!({"role": "bashExecution", "command": "ls", "output": "calc.py", "exitCode": 0}),
        ]);
        let tools = tool_rows(&t);
        assert_eq!(tools.len(), 1);
        assert_eq!(
            (tools[0].name.as_str(), tools[0].output.as_str()),
            ("bash", "calc.py")
        );
        assert_eq!(tools[0].status, ToolStatus::Done);
    }

    #[test]
    fn shell_replies_in_reverse_order_update_only_their_own_cards() {
        let mut t = Transcript::default();
        let (first, _) = t.start_shell("first");
        let (second, _) = t.start_shell("second");
        t.apply(
            &json!({"type":"response","command":"bash","id":second,"success":true,
            "data":{"output":"stopped","exitCode":143,"cancelled":true}}),
        );
        assert_eq!(tool_rows(&t)[0].status, ToolStatus::Running);
        t.apply(&json!({"type":"response","command":"bash","id":first,"success":false,"error":"Session closed"}));
        let tools = tool_rows(&t);
        assert_eq!(
            crate::worklog::bash_result(tools[0]),
            ("Session closed", None)
        );
        assert_eq!(
            crate::worklog::bash_result(tools[1]),
            ("stopped", Some(143))
        );
        assert!(tools.iter().all(|tool| tool.status == ToolStatus::Error));
    }

    #[test]
    fn shell_cards_keep_truncation_and_the_reported_full_output_path() {
        let mut t = Transcript::default();
        let (id, _) = t.start_shell("list-files");
        let result = json!({"output":"last line", "exitCode":0, "truncated":true, "fullOutputPath":"/remote/run/full.log"});
        t.apply(
            &json!({"type":"response", "command":"bash", "id":id, "success":true, "data":result}),
        );
        let check = |t: &Transcript| {
            let tools = tool_rows(t);
            assert_eq!(tools[0].output, "last line");
            assert_eq!(tools[0].details()["truncated"], true);
            assert_eq!(tools[0].details()["fullOutputPath"], "/remote/run/full.log");
        };
        check(&t);
        let mut history = result;
        history["role"] = json!("bashExecution");
        history["command"] = json!("list-files");
        t.load_messages(&[history]);
        check(&t);
    }

    #[test]
    fn an_early_tool_result_waits_for_its_own_call_row() {
        let mut transcript = Transcript::default();
        feed(
            &mut transcript,
            &[
                json!({"type":"tool_execution_start", "toolCallId":"second", "toolName":"read", "startedAt":1000}),
                json!({"type":"tool_execution_end", "toolCallId":"second", "toolName":"read", "finishedAt":1120,
                "isError":true, "result":{"content":[{"type":"text","text":"not found"}]}}),
            ],
        );
        assert!(transcript.rows().is_empty());

        let call = |id, path| json!({"type":"toolCall", "id":id, "name":"read", "arguments":{"path":path}});
        let calls = json!([call("first", "present.txt"), call("second", "missing.txt")]);
        transcript.apply(&json!({"type":"message_end", "message":assistant(calls)}));
        let rows = tool_rows(&transcript);
        let [first, second] = rows.as_slice() else {
            panic!("expected two read calls")
        };
        assert_eq!(
            (first.id.as_str(), first.status, first.output.as_str()),
            ("first", ToolStatus::Pending, "")
        );
        assert_eq!(
            (second.id.as_str(), second.status, second.output.as_str()),
            ("second", ToolStatus::Error, "not found")
        );
        assert_eq!(
            (second.started_at, second.finished_at),
            (Some(1000), Some(1120))
        );
    }

    #[test]
    fn streaming_turn_with_tool_call_builds_rows_in_order() {
        let mut t = Transcript::default();
        let user = json!({"role": "user", "content": "list files"});
        let call = json!({"type": "toolCall", "id": "call_1", "name": "bash", "arguments": {"command": "ls -la"}});
        feed(
            &mut t,
            &[
                json!({"type": "agent_start"}),
                json!({"type": "message_start", "message": user}),
                json!({"type": "message_end", "message": user}),
                json!({"type": "message_start", "message": assistant(json!([]))}),
                json!({"type": "message_update", "message": assistant(json!([{"type": "thinking", "thinking": "Need ls"}, {"type": "text", "text": "Let me"}]))}),
                json!({"type": "message_end", "message": assistant(json!([{"type": "thinking", "thinking": "Need ls"}, {"type": "text", "text": "Let me look."}, call]))}),
                json!({"type": "tool_execution_start", "toolCallId": "call_1", "toolName": "bash", "args": {"command": "ls -la"}, "startedAt": 1000}),
                json!({"type": "tool_execution_update", "toolCallId": "call_1", "partialResult": {"content": [{"type": "text", "text": "total 4"}]}}),
            ],
        );
        assert!(t.is_running());
        let running_tool = ToolRow {
            id: "call_1".into(),
            name: "bash".into(),
            summary: "ls -la".into(),
            output: "total 4".into(),
            status: ToolStatus::Running,
            args: json!({"command": "ls -la"}),
            started_at: Some(1000),
            ..Default::default()
        };
        assert_eq!(
            t.rows(),
            &[
                Row::User("list files".into(), None),
                Row::Thinking("Need ls".into()),
                Row::Text("Let me look.".into()),
                Row::Tool(Arc::new(running_tool.clone())),
            ]
        );

        let splices = feed(
            &mut t,
            &[
                json!({"type": "tool_execution_end", "toolCallId": "call_1", "result": {"content": [{"type": "text", "text": "total 4\nsrc"}], "details": {"fullOutputPath": "/tmp/out"}}, "isError": false, "startedAt": 1000, "finishedAt": 3500}),
                json!({"type": "message_start", "message": {"role": "toolResult", "toolCallId": "call_1", "content": [{"type": "text", "text": "total 4\nsrc"}], "isError": false}}),
                json!({"type": "message_start", "message": assistant(json!([]))}),
                json!({"type": "message_end", "message": assistant(json!([{"type": "text", "text": "Done."}]))}),
                json!({"type": "agent_end", "messages": []}),
                json!({"type": "agent_settled", "aborted": false}),
            ],
        );
        assert_eq!(
            splices[0],
            Splice {
                range: 3..4,
                count: 1
            }
        );
        assert_eq!(
            splices.last(),
            Some(&Splice {
                range: 4..4,
                count: 1
            })
        );
        assert!(!t.is_running());
        assert_eq!(
            t.rows()[3],
            Row::Tool(Arc::new(ToolRow {
                output: "total 4\nsrc".into(),
                status: ToolStatus::Done,
                details: Some(Arc::new(json!({"fullOutputPath": "/tmp/out"}))),
                finished_at: Some(3500),
                ..running_tool
            }))
        );
        assert_eq!(t.rows()[4], Row::Text("Done.".into()));
        assert_eq!(t.rows().len(), 5);
    }

    #[test]
    fn attaching_mid_reply_shows_the_partial_until_an_update_or_completion_replaces_it() {
        let partial = |text: &str| assistant(json!([{"type":"text","text":text}]));
        let mut transcript = Transcript::default();
        transcript.load_attach_history(
            &json!({"messages":[{"role":"user","content":"Count the shelves"}],
            "streamingMessage":partial("Cedar notebooks")}),
        );
        let prompt = Row::User("Count the shelves".into(), None);
        assert_eq!(
            transcript.rows(),
            [prompt.clone(), Row::Text("Cedar notebooks".into())]
        );
        for (kind, text) in [
            ("message_update", "Cedar notebooks and violet"),
            ("message_end", "Cedar notebooks and violet receipts."),
        ] {
            transcript.apply(&json!({"type":kind,"message":partial(text)}));
            assert_eq!(
                transcript.rows(),
                [prompt.clone(), Row::Text(text.to_owned().into())]
            );
        }
        transcript.apply(&json!({"type":"message_end","message":partial("Next reply")}));
        assert_eq!(transcript.rows().len(), 3);
    }

    #[test]
    fn streaming_update_replaces_the_open_message_rows() {
        let mut t = Transcript::default();
        t.apply(&json!({"type": "message_start", "message": assistant(json!([]))}));
        let first = t.apply(&json!({"type": "message_update", "message": assistant(json!([{"type": "text", "text": "Hel"}]))}));
        let previous_frame = t.rows().to_vec();
        let second = t.apply(&json!({"type": "message_update", "message": assistant(json!([{"type": "text", "text": "Hello"}]))}));
        assert_eq!(previous_frame, [Row::Text("Hel".into())]);
        assert_eq!(
            first,
            vec![Splice {
                range: 0..0,
                count: 1
            }]
        );
        assert_eq!(
            second,
            vec![Splice {
                range: 0..1,
                count: 1
            }]
        );
        assert_eq!(t.rows(), &[Row::Text("Hello".into())]);
    }

    #[test]
    fn a_user_message_shows_its_images_under_its_text() {
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nfake");
        let mut t = Transcript::default();
        t.load_messages(&[json!({"role": "user", "content": [
            {"type": "text", "text": "can you also fix this"},
            {"type": "image", "data": png, "mimeType": "image/png"},
            {"type": "image", "data": "not base64!", "mimeType": "image/png"},
        ]})]);
        assert_eq!(t.rows().len(), 2);
        assert_eq!(t.rows()[0], Row::User("can you also fix this".into(), None));
        let Row::UserImage(image, _) = &t.rows()[1] else {
            panic!("expected an image row, got {:?}", t.rows()[1]);
        };
        assert_eq!(image.format, gpui_kit::ImageFormat::Png);
        assert!(image.bytes.starts_with(b"\x89PNG"));
    }

    #[test]
    fn saved_read_results_keep_the_returned_image_and_caption() {
        let mut t = Transcript::default();
        t.load_messages(&[
            assistant(json!([{"type":"toolCall", "id":"pic", "name":"read", "arguments":{"path":"/remote/absent.png"}}])),
            json!({"role":"toolResult","toolName":"read","toolCallId":"pic","content":[
                {"type":"text","text":"Read image file [image/png]"},
                {"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jE1sAAAAASUVORK5CYII="}
            ]}),
        ]);
        let rows = tool_rows(&t);
        assert_eq!(rows[0].output, "Read image file [image/png]");
        assert_eq!(rows[0].images.len(), 1);
        assert_eq!(rows[0].images[0].format, gpui_kit::ImageFormat::Png);
        assert!(rows[0].images[0].bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn load_messages_pairs_tool_results_from_history() {
        let mut t = Transcript::default();
        t.push_notice("old", false);
        let messages = json!([
            {"role": "user", "content": [{"type": "text", "text": "read it"}, {"type": "image", "data": "x"}]},
            assistant(json!([{"type": "toolCall", "id": "c9", "name": "read", "arguments": {"path": "/etc/hosts"}}])),
            {"role": "toolResult", "toolCallId": "c9", "toolName": "read", "content": [{"type": "text", "text": "no such file"}], "details": {"truncation": null}, "isError": true, "timestamp": 7000},
        ]);
        let splices = t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": {"messages": messages, "toolCallStarts": {"c9": 5000}}}));
        assert_eq!(
            splices,
            vec![Splice {
                range: 0..1,
                count: 2
            }]
        );
        assert_eq!(t.rows()[0], Row::User("read it".into(), None));
        assert_eq!(
            t.rows()[1],
            Row::Tool(Arc::new(ToolRow {
                id: "c9".into(),
                name: "read".into(),
                summary: "/etc/hosts".into(),
                formatted_args: Default::default(),
                output: "no such file".into(),
                images: vec![],
                status: ToolStatus::Error,
                args: json!({"path": "/etc/hosts"}),
                details: Some(Arc::new(json!({"truncation": null}))),
                started_at: Some(5000),
                finished_at: Some(7000),
            }))
        );
    }

    #[test]
    fn dialog_requests_queue_until_answered_or_dismissed() {
        let mut t = Transcript::default();
        let lines = [
            json!({"type": "extension_ui_request", "id": "r1", "method": "confirm", "title": "Run rm?", "message": "sure"}),
            json!({"type": "extension_ui_request", "id": "r2", "method": "setStatus", "statusKey": "k", "statusText": "x"}),
            json!({"type": "extension_ui_request", "id": "r3", "method": "select", "title": "Approve bash?", "options": ["Allow once", "Deny"]}),
        ];
        assert!(feed(&mut t, &lines).is_empty(), "dialogs add no rows");
        assert_eq!(t.active_dialog().map(|d| d.title.as_str()), Some("Run rm?"));
        t.apply(&json!({"type": "extension_ui_dismiss", "id": "r1"}));
        assert_eq!(t.active_dialog().map(|d| d.id.as_str()), Some("r3"));
        t.close_dialog("r3");
        assert_eq!(t.active_dialog(), None);
    }

    #[test]
    fn dialogs_open_at_attach_replace_the_queue() {
        let mut t = Transcript::default();
        feed(
            &mut t,
            &[
                json!({"type": "extension_ui_request", "id": "gone", "method": "confirm", "title": "Dismissed while away"}),
            ],
        );
        t.restore_dialogs(&[
            json!({"type": "extension_ui_request", "id": "s1", "method": "input", "title": "Ask secret", "placeholder": "Enter secret", "secret": true}),
            json!({"type": "extension_ui_request", "id": "s2", "method": "select", "title": "Approve?", "options": ["Allow", "Deny"]}),
        ]);
        let active = t.active_dialog().cloned();
        assert_eq!(
            active.map(|d| (d.id, d.title, d.kind)),
            Some((
                "s1".into(),
                "Ask secret".into(),
                crate::dialog::DialogKind::Input {
                    placeholder: "Enter secret".into(),
                    secret: true
                }
            ))
        );
        // A dismiss after the snapshot closes a restored dialog.
        t.apply(&json!({"type": "extension_ui_dismiss", "id": "s1"}));
        assert_eq!(t.active_dialog().map(|d| d.id.as_str()), Some("s2"));
        t.close_dialog("s2");
        assert_eq!(t.active_dialog(), None);
    }

    #[test]
    fn compaction_failure_notices_show_the_reason_with_one_prefix() {
        for reason in [
            "provider unavailable",
            "Compaction failed: provider unavailable",
        ] {
            let mut transcript = Transcript::default();
            transcript.apply(&json!({"type":"compaction_end", "reason":"manual", "aborted":false, "errorMessage":reason}));
            assert_eq!(
                transcript.rows(),
                &[Row::Notice {
                    text: "Compaction failed: provider unavailable".into(),
                    error: true
                }]
            );
        }
    }

    #[test]
    fn a_branch_summary_shows_its_text_and_a_compaction_starts_collapsed() {
        let mut t = Transcript::default();
        feed(
            &mut t,
            &[
                json!({"type": "message_end", "message": {"role": "branchSummary", "summary": "Tried GAMMA", "fromId": "x"}}),
                json!({"type": "message_end", "message": {"role": "compactionSummary", "summary": "Earlier work", "tokensBefore": 9000}}),
            ],
        );
        assert_eq!(
            t.rows(),
            [
                Row::Notice {
                    text: "[branch summary] Tried GAMMA".into(),
                    error: false
                },
                Row::Custom(Box::new(CustomMessage {
                    label: "[compaction]".into(),
                    summary: "Compacted from 9.0k tokens".into(),
                    body: "Earlier work".into(),
                })),
            ]
        );
    }

    #[test]
    fn the_compaction_line_has_the_tui_token_counts_and_duration() {
        let message = json!({"tokensBefore": 182_400, "tokensAfter": 950,
            "keptFromPreviousContextTokens": 12_000, "durationMs": 3_450});
        assert_eq!(
            super::compaction_line(&message),
            "Compacted from 182.4k to 950 tokens; kept 12.0k tokens in 3.5s"
        );
    }

    #[test]
    fn a_supervisor_wait_stays_shown_after_an_idle_compaction() {
        let mut t = Transcript::default();
        let status = |id: &str, message: &str, at: &str| {
            json!({"type": "custom", "customType": "supervisor-status", "id": id, "timestamp": at,
                "data": {"message": message, "displayId": id, "reviewAt": "2099-01-01T00:00:00.000Z"}})
        };
        let user = |text: &str, at: &str| {
            let ms = chrono_ms(at);
            json!({"role": "user", "content": text, "timestamp": ms})
        };
        // The 623b7b8c case: the wait at 19:24:58, an idle compaction at
        // 19:32:30 that keeps the turn from 19:20.
        t.apply(&json!({"type": "response", "command": "get_entries", "success": true, "data": {"entries": [
            status("e1", "Waiting: R88h122 was delivered", "2026-11-30T19:24:58.921Z"),
        ]}}));
        let summary = json!({"role": "compactionSummary", "summary": "Earlier work",
            "tokensBefore": 9000, "timestamp": chrono_ms("2026-11-30T19:32:30.020Z")});
        t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": {"messages": [
            summary.clone(),
            user("kept turn", "2026-11-30T19:20:00.000Z"),
        ]}}));
        let kinds = |t: &Transcript| -> Vec<String> {
            t.rows()
                .iter()
                .map(|row| match row {
                    Row::Custom(card) => card.label.clone(),
                    Row::User(text, _) => text.to_string(),
                    Row::Supervisor {
                        message, review_at, ..
                    } => {
                        format!("{message} {}", review_at.is_some())
                    }
                    other => format!("{other:?}"),
                })
                .collect()
        };
        assert_eq!(
            kinds(&t),
            [
                "[compaction]",
                "kept turn",
                "Waiting: R88h122 was delivered true"
            ]
        );
        // The compaction kept no message: the latest line still shows.
        t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": {"messages": [summary]}}));
        assert_eq!(
            kinds(&t),
            ["[compaction]", "Waiting: R88h122 was delivered true"]
        );
    }

    /// Unix milliseconds of an RFC 3339 time.
    fn chrono_ms(at: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(at)
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn supervisor_status_lines_show_in_history_and_update_live() {
        let mut t = Transcript::default();
        let status = |id: &str, display: &str, message: &str, at: &str| {
            json!({"type": "custom", "customType": "supervisor-status", "id": id, "timestamp": at,
                "data": {"message": message, "displayId": display}})
        };
        let user = |text: &str, ms: i64| json!({"role": "user", "content": text, "timestamp": ms});
        // 2026-11-27T05:00:00Z is 1795755600 s.
        t.apply(&json!({"type": "response", "command": "get_entries", "success": true, "data": {"entries": [
            status("e0", "old", "compacted away", "2026-11-27T04:00:00.000Z"),
            status("e1", "d1", "Waiting for Supervisor…", "2026-11-27T05:00:30.000Z"),
            status("e2", "d1", "Continue.", "2026-11-27T05:00:40.000Z"),
        ]}}));
        t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": {"messages": [
            user("first", 1_795_755_600_000),
            user("second", 1_795_755_660_000),
        ]}}));
        let rows = |t: &Transcript| -> Vec<String> {
            t.rows()
                .iter()
                .map(|row| match row {
                    Row::User(text, _) => text.to_string(),
                    Row::Notice { text, .. } => text.clone(),
                    Row::Supervisor { message, .. } => format!("[Supervisor] {message}"),
                    other => format!("{other:?}"),
                })
                .collect()
        };
        assert_eq!(rows(&t), ["first", "[Supervisor] Continue.", "second"]);
        t.apply(&json!({"type": "entry_appended", "entry": status("e3", "d2", "Reviewing…", "2026-11-27T05:02:00.000Z")}));
        let mut done = status("e4", "d2", "Done.", "2026-11-27T05:02:10.000Z");
        done["data"]["reviewAt"] = json!("2026-11-27T05:07:10.000Z");
        t.apply(&json!({"type": "entry_appended", "entry": done}));
        // Only the latest line counts down: 5 min after 05:02:10.
        let countdowns: Vec<_> = t
            .rows()
            .iter()
            .filter_map(|row| match row {
                Row::Supervisor { review_at, .. } => Some(*review_at),
                _ => None,
            })
            .collect();
        assert_eq!(countdowns, [None, Some(1_795_756_030)]);
        assert_eq!(
            review_countdown(1_795_756_030, 1_795_755_730),
            "Next review in 5:00"
        );
        assert_eq!(
            review_countdown(1_795_756_030, 1_795_756_021),
            "Next review in 0:09"
        );
        assert_eq!(
            review_countdown(1_795_756_030, 1_795_756_031),
            "Review due…"
        );
        assert_eq!(
            rows(&t),
            [
                "first",
                "[Supervisor] Continue.",
                "second",
                "[Supervisor] Done."
            ]
        );
        // A later history load (compaction, /cwd) keeps every line, live ones too.
        t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": {"messages": [
            user("first", 1_795_755_600_000),
            user("second", 1_795_755_660_000),
            user("third", 1_795_755_780_000),
        ]}}));
        assert_eq!(
            rows(&t),
            [
                "first",
                "[Supervisor] Continue.",
                "second",
                "[Supervisor] Done.",
                "third"
            ]
        );
    }

    #[test]
    fn reopening_keeps_the_countdown_on_the_most_recently_updated_group() {
        let mut t = Transcript::default();
        let messages = [json!({"role": "user", "content": "start", "timestamp": 1000})];
        t.load_messages(&messages);
        let review = "2099-01-01T00:00:00Z";
        for (id, group, message, ms) in [
            ("a1", "a", "First", 2000),
            ("b1", "b", "Second", 3000),
            ("a2", "a", "Updated", 4000),
        ] {
            t.apply(&json!({"type": "entry_appended", "entry": {"type": "custom", "customType": "supervisor-status", "id": id, "timestamp": ms, "data": {"displayId": group, "message": message, "reviewAt": review}}}));
        }
        let live = t.rows().to_vec();
        assert!(
            matches!(&live[1..], [Row::Supervisor { message: a, review_at: Some(_), .. }, Row::Supervisor { message: b, review_at: None, .. }] if a == "Updated" && b == "Second")
        );
        t.load_messages(&messages);
        assert_eq!(t.rows(), live);
        t.load_messages(&[]);
        assert_eq!(
            t.rows(),
            &live[1..2],
            "with no kept messages, retain only the latest update"
        );
    }

    #[test]
    fn supervisor_history_uses_milliseconds_for_order_and_the_compaction_boundary() {
        let history = json!({"messages": [
            {"role": "user", "timestamp": 1250, "content": "first"},
            {"role": "user", "timestamp": 1750, "content": "second"}
        ]});
        let entries = json!({"success": true, "type": "response", "command": "get_entries", "data": {"entries": [
            {"type": "custom", "customType": "supervisor-status", "id": "old", "timestamp": 1249, "data": {"message": "compacted"}},
            {"type": "custom", "customType": "supervisor-status", "id": "kept", "timestamp": "1970-01-01T00:00:01.500Z", "data": {"message": "checking"}}
        ]}});
        for late_entries in [false, true] {
            let mut t = Transcript::default();
            if late_entries {
                t.load_attach_history(&history);
                t.apply_attach_statuses(&entries);
            } else {
                t.apply(&entries);
                t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": history}));
            }
            let labels: Vec<_> = t
                .rows()
                .iter()
                .map(|row| match row {
                    Row::User(text, _) => text.as_str(),
                    Row::Supervisor { message, .. } => message.as_str(),
                    _ => panic!("unexpected row: {row:?}"),
                })
                .collect();
            assert_eq!(
                labels,
                ["first", "checking", "second"],
                "late entries: {late_entries}"
            );
        }
    }

    #[test]
    fn first_live_message_sets_the_status_boundary_after_an_empty_snapshot() {
        let mut t = Transcript::default();
        t.load_attach_history(&json!({"messages":[]}));
        let first = json!({"role":"user","timestamp":1000,"content":"start"});
        t.apply(&json!({"type":"message_end","message":first}));
        let entry = |id, time| json!({"type":"custom","customType":"supervisor-status","id":id,"timestamp":time,"data":{"message":id}});
        let past = entry("old", 999);
        let copper = entry("copper", 2000);
        let indigo = entry("indigo", 3000);
        for live in [&copper, &indigo] {
            t.apply(&json!({"type":"entry_appended","entry":live}));
        }
        let before = t.rows().to_vec();
        t.apply_attach_statuses(&json!({"success":true,"data":{"entries":[past,copper,indigo]}}));
        assert!(
            matches!(before.as_slice(), [Row::User(_, _), Row::Supervisor {message:a,..}, Row::Supervisor {message:b,..}] if a == "copper" && b == "indigo")
        );
        assert_eq!(t.rows(), before);
    }

    #[test]
    fn empty_attach_status_reply_still_places_a_live_status_in_history() {
        let mut t = Transcript::default();
        t.load_attach_history(&json!({"messages": [
            {"role": "user", "content": "first", "timestamp": 1000},
            {"role": "user", "content": "second", "timestamp": 3000}
        ]}));
        t.apply(
            &json!({"type": "entry_appended", "entry": {"type": "custom",
            "customType": "supervisor-status", "id": "live", "timestamp": 2000,
            "data": {"message": "checking"}}}),
        );
        t.apply_attach_statuses(&json!({"success": true, "data": {"entries": []}}));
        assert!(
            matches!(t.rows(), [Row::User(first, _), Row::Supervisor { message, .. }, Row::User(second, _)]
            if first == "first" && message == "checking" && second == "second")
        );
    }

    #[test]
    fn late_statuses_keep_an_empty_stream_between_earlier_and_later_reviews() {
        let prompt = json!({"role":"user","content":"start","timestamp":1000});
        let reply = |text: &str| json!({"role":"assistant","timestamp":2000,"content":[{"type":"text","text":text}]});
        let status = |id, at| json!({"type":"custom","customType":"supervisor-status","id":id,"timestamp":at,"data":{"message":id}});
        let early = status("Earlier", 1500);
        let late = status("Later", 2500);
        let entries = json!({"type":"response","command":"get_entries","success":true,"data":{"entries":[early,late]}});
        let mut live = Transcript::default();
        live.load_attach_history(&json!({"messages":[prompt]}));
        live.apply(&json!({"type":"message_start","message":{"role":"assistant","timestamp":2000,"content":[]}}));
        live.apply(&json!({"type":"entry_appended","entry":late}));
        live.apply_attach_statuses(&entries);
        live.apply(&json!({"type":"message_update","message":reply("partial")}));
        live.apply(&json!({"type":"message_end","message":reply("complete")}));
        let mut saved = Transcript::default();
        saved.apply(&entries);
        saved.load_messages(&[prompt, reply("complete")]);
        assert_eq!(live.rows(), saved.rows());
        assert!(
            matches!(live.rows(), [Row::User(_, _), Row::Supervisor {message:a,..}, Row::Text(text), Row::Supervisor {message:b,..}] if a == "Earlier" && text == "complete" && b == "Later")
        );
    }

    #[test]
    fn attach_keeps_statuses_on_both_sides_of_a_hidden_final_message() {
        let mut t = Transcript::default();
        t.load_attach_history(&json!({"messages": [
            {"role": "user", "content": "build", "timestamp": 1000},
            {"role": "custom", "display": false, "timestamp": 3000}
        ]}));
        let entry = |id: &str, ms: i64| json!({"id": id, "type": "custom", "customType": "supervisor-status", "timestamp": ms, "data": {"message": id}});
        let changes = t.apply_attach_statuses(&json!({"success": true, "data": {"entries": [entry("Waiting", 2000), entry("Done", 4000)]}}));
        assert!(
            matches!(t.rows(), [Row::User(text, _), Row::Supervisor { message: first, .. }, Row::Supervisor { message: last, .. }] if text == "build" && first == "Waiting" && last == "Done"),
            "{:?}",
            t.rows()
        );
        assert_eq!(
            changes,
            [Splice {
                range: 1..1,
                count: 2
            }]
        );
    }

    #[test]
    fn displayed_custom_messages_show_as_labelled_cards() {
        let mut t = Transcript::default();
        let custom = |event, content, display| json!({"type": event, "message": {"role": "custom", "customType": "loop", "content": content, "display": display}});
        feed(
            &mut t,
            &[
                custom("message_start", "", true),
                custom("message_update", "check", true),
            ],
        );
        assert!(t.rows().is_empty());
        feed(
            &mut t,
            &[
                custom("message_end", "check CI", true),
                custom("message_end", "hidden", false),
            ],
        );
        assert_eq!(
            t.rows(),
            &[Row::Custom(Box::new(
                crate::custom_message::CustomMessage {
                    label: "Loop".into(),
                    summary: "check CI".into(),
                    body: String::new(),
                }
            ))]
        );
    }

    #[test]
    fn retry_notices_show_the_delay_announced_by_the_runtime() {
        for (delay_ms, seconds) in [
            (json!(750), "0.75"),
            (json!(1250), "1.25"),
            (json!(1250.5), "1.2505"),
            (json!(2000), "2"),
        ] {
            let mut transcript = Transcript::default();
            transcript.apply(
                &json!({"type":"auto_retry_start", "attempt":1, "maxAttempts":3,
                "delayMs":delay_ms, "errorMessage":"busy"}),
            );
            assert_eq!(
                transcript.rows(),
                &[Row::Notice {
                    text: format!("Retry 1/3 in {seconds}s: busy"),
                    error: true
                }]
            );
        }
    }

    #[test]
    fn retry_completion_only_adds_a_notice_on_failure() {
        let mut transcript = Transcript::default();
        transcript.apply(&json!({"type":"auto_retry_end", "success":true, "attempt":1}));
        assert!(transcript.rows().is_empty());
        transcript.apply(&json!({"type":"auto_retry_end", "success":false, "attempt":3, "finalError":"provider unavailable"}));
        assert_eq!(
            transcript.rows(),
            &[Row::Notice {
                text: "Retries failed: provider unavailable".into(),
                error: true
            }]
        );
    }

    #[test]
    fn failed_responses_and_assistant_errors_become_error_notices() {
        let mut t = Transcript::default();
        t.apply(&json!({"type": "response", "command": "prompt", "success": true}));
        t.apply(&json!({"type": "response", "command": "steer", "success": false, "error": "not streaming"}));
        t.apply(&json!({"type": "message_end", "message": {"role": "assistant", "content": [], "errorMessage": "429 rate limited"}}));
        t.apply(&json!({"type": "message_end", "message": {"role": "assistant", "content": [], "stopReason": "aborted", "errorMessage": "Agent run aborted"}}));
        assert_eq!(
            t.rows(),
            &[
                Row::Notice {
                    text: "steer failed: not streaming".into(),
                    error: true
                },
                Row::Notice {
                    text: "429 rate limited".into(),
                    error: true
                },
                Row::Notice {
                    text: "Agent run aborted".into(),
                    error: false
                },
            ]
        );
    }

    #[test]
    fn long_tool_arguments_are_truncated_on_a_char_boundary() {
        let summary = tool_summary("bash", &json!({"command": "é".repeat(250)}));
        assert_eq!(summary.chars().count(), SUMMARY_MAX_CHARS + 1);
        assert!(summary.ends_with('…'));
        let word = "猫".repeat(SUMMARY_MAX_CHARS - 2);
        let exact = format!("{word} é");
        for (suffix, expected) in [("\u{2003}", exact.clone()), ("\nnext", format!("{exact}…"))] {
            let command = format!("\t{word}\r\n  é{suffix}");
            assert_eq!(tool_summary("bash", &json!({"command": command})), expected);
        }
        assert_eq!(tool_summary("custom", &json!({"a": 1})), "{\"a\":1}");
    }

    #[test]
    fn questions_requests_queue_until_answered_or_dismissed() {
        let mut t = Transcript::default();
        let ask = |id: &str| json!({"type": "extension_ui_request", "id": id, "method": "questions", "questions": [{"question": "Q?"}]});
        assert!(
            feed(&mut t, &[ask("a"), ask("b")]).is_empty(),
            "questions add no rows"
        );
        assert_eq!(t.active_questions().map(|q| q.id.as_str()), Some("a"));
        t.apply(&json!({"type": "extension_ui_dismiss", "id": "a"}));
        assert_eq!(t.active_questions().map(|q| q.id.as_str()), Some("b"));
        t.close_questions("b");
        assert_eq!(t.active_questions(), None);
    }

    // A question answered while the link was down kept its form after the
    // reattach: its `extension_ui_dismiss` went out before the new snapshot.
    #[test]
    fn a_reattach_drops_questions_asked_before_it() {
        let mut t = Transcript::default();
        t.apply(
            &json!({"type": "extension_ui_request", "id": "q1", "method": "questions",
            "toolCallId": "call-1", "questions": [{"question": "Deploy?"}]}),
        );
        t.restore_dialogs(&[]);
        assert_eq!(t.active_questions(), None);
        assert!(!t.asks_in_call("call-1"));
    }

    #[test]
    fn a_question_the_supervisor_reviews_waits_for_the_sessions_own_answer() {
        let mut t = Transcript::default();
        t.apply(
            &json!({"type": "extension_ui_request", "id": "d1", "method": "questions",
            "blocking": true, "toolCallId": "call-1", "review": "supervisor",
            "questions": [{"question": "Check Ctrl+L?"}]}),
        );
        t.apply(&json!({"type": "extension_ui_update", "id": "d1", "review": "escalated"}));
        assert_eq!(t.active_questions().map(|q| q.id.as_str()), Some("d1"));
        assert!(t.asks_in_call("call-1"));
        assert!(!t.asks_in_call("call-2"));
        t.close_questions("d1");
        assert!(!t.asks_in_call("call-1"));
    }
}
