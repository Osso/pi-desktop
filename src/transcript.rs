//! Transcript model fed by pi RPC events (`pi --mode rpc`, see
//! `packages/coding-agent/docs/rpc.md` in the pi fork).
//!
//! The model is pure: [`Transcript::apply`] takes one decoded stdout line and
//! returns the row splices the view must mirror in its scroller.

use std::collections::{HashMap, VecDeque};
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
    Thinking(SharedString, ThinkingTime, Option<ThinkingSpeed>),
    /// Render snapshots share the card until a live update changes it.
    Tool(Arc<ToolRow>),
    Notice {
        text: String,
        error: bool,
    },
    Restart(&'static str),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThinkingSpeed {
    pub tokens_per_second: u64,
    pub estimated: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThinkingTime {
    #[default]
    Unknown,
    Running {
        started_ms: u64,
    },
    Finished {
        elapsed_ms: u64,
    },
}

impl ThinkingTime {
    pub fn elapsed_ms(self, now_ms: u64) -> Option<u64> {
        match self {
            Self::Unknown => None,
            Self::Running { started_ms } => now_ms.checked_sub(started_ms),
            Self::Finished { elapsed_ms } => Some(elapsed_ms),
        }
    }

    fn finish(&mut self, now_ms: u64) {
        *self = match self.elapsed_ms(now_ms) {
            Some(elapsed_ms) => Self::Finished { elapsed_ms },
            None => Self::Unknown,
        };
    }
}

/// One detached background job (`bash` or `pyrun_eval`) shown as a tool card
/// in the child view of a background agent, which has no transcript messages.
/// `output` is the job output so far (decoded); `command` is the bash command
/// or Pyrun code when the runtime reports one.
pub struct BackgroundJob {
    tool_name: String,
    command: Option<String>,
    output: String,
    status: ToolStatus,
}

impl BackgroundJob {
    /// The tool-card row for this job: bash shows `command`, pyrun_eval
    /// shows `code`, and `output` is the card's output text.
    fn tool_row(self) -> ToolRow {
        let mut args = serde_json::json!({});
        match (self.tool_name.as_str(), self.command) {
            ("bash", Some(command)) => args["command"] = Value::String(command),
            ("pyrun_eval", Some(code)) => args["code"] = Value::String(code),
            _ => {}
        }
        let mut tool = ToolRow {
            id: "background-job".to_owned(),
            summary: tool_summary(&self.tool_name, &args),
            name: self.tool_name,
            output: self.output.into(),
            status: self.status,
            args,
            ..Default::default()
        };
        if tool.name == "bash" {
            tool.details = Some(Arc::new(
                serde_json::json!({"exitCode": null, "truncated": false}),
            ));
        }
        tool
    }

    /// Build the job from a `get_agent_messages` reply's `backgroundJob`.
    /// `lifecycle` is the agent's: running/active jobs run, `failed` errors,
    /// other terminal lifecycles (`completed`, `aborted`) finish done.
    pub fn from_data(data: &Value, lifecycle: &str) -> Option<Self> {
        let job = &data["backgroundJob"];
        let tool_name = job["toolName"].as_str()?.to_owned();
        if tool_name.is_empty() {
            return None;
        }
        Some(Self {
            tool_name,
            command: job["command"].as_str().map(str::to_owned),
            output: job["output"].as_str().unwrap_or_default().to_owned(),
            status: status_for_lifecycle(lifecycle),
        })
    }
}

fn status_for_lifecycle(lifecycle: &str) -> ToolStatus {
    match lifecycle {
        "failed" => ToolStatus::Error,
        "completed" | "aborted" => ToolStatus::Done,
        _ => ToolStatus::Running,
    }
}

fn is_background_job_row(row: &Row) -> bool {
    matches!(row, Row::Tool(tool) if tool.id == "background-job")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolRow {
    pub id: String,
    pub name: String,
    pub summary: String,
    /// Pretty JSON for an expanded generic card; code is borrowed from `args`.
    pub formatted_args: OnceLock<String>,
    pub output: SharedString,
    /// Count read output only when its completed card is displayed.
    pub read_lines: OnceLock<usize>,
    /// Added and removed line counts shared by work log and diff panel.
    pub change_counts: OnceLock<(usize, usize)>,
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
        self.read_lines.take();
        self.change_counts.take();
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
    /// Latest completion in Unix milliseconds. Parallel calls can finish out of row order.
    last_tool_finish_ms: Option<u64>,
    /// Start row and row count of the assistant message being streamed.
    open: Option<(usize, usize)>,
    open_recorded_at: Option<i64>,
    /// RPC content indices, not row positions: some blocks have no visible row.
    thinking_times: HashMap<usize, ThinkingTime>,
    prompt_cache: Option<events::PromptCache>,
    /// When the latest compaction or branch summary in the loaded history was made, Unix ms.
    summary_at: Option<i64>,
    /// A user message_start was seen and its message_end is pending.
    user_open: bool,
    running: bool,
    /// Open extension dialogs (`select`, `confirm`, `input`, `editor`), oldest first.
    dialogs: VecDeque<Dialog>,
    /// Open `ask_questions` requests, oldest first; pi shows one at a time.
    questions: VecDeque<QuestionsRequest>,
    /// `!` commands run so far, for their row ids.
    shells: usize,
    /// The session's Supervisor and restart entries (`get_entries`, then live
    /// `entry_appended`), placed among the messages at every history load.
    statuses: Vec<Status>,
    /// `get_messages`' `toolCallStarts`: when each history tool call started, Unix ms.
    tool_starts: HashMap<String, u64>,
    /// The card owns the output. Polling only needs the last reported running state.
    background_job_running: bool,
    /// Row positions kept only until the attach's status entries arrive.
    attach_positions: Option<AttachStatusPositions>,
}

impl Transcript {
    pub fn row_times(&self) -> &[Option<i64>] {
        &self.row_times
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The prompts the user typed, oldest first: what Up/Down recalls.
    pub fn typed_prompts(&self) -> impl Iterator<Item = &str> {
        self.rows.iter().filter_map(|row| match row {
            Row::User(text, _) => Some(text.as_str()),
            _ => None,
        })
    }

    /// How many typed prompts are exactly `text`.
    pub fn count_prompts(&self, text: &str) -> usize {
        self.typed_prompts()
            .filter(|prompt| *prompt == text)
            .count()
    }

    /// True between `agent_start` and `agent_settled`.
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Whether the shown background job is still running.
    pub fn background_job_running(&self) -> bool {
        self.background_job_running
    }

    /// A terminal snapshot settles the card even if the final output read fails.
    pub fn finish_background_job(&mut self, lifecycle: &str) -> Option<Splice> {
        let status = status_for_lifecycle(lifecycle);
        if !self.background_job_running || status == ToolStatus::Running {
            return None;
        }
        let (ix, tool) = find_tool_row(&mut self.rows, "background-job")?;
        tool.status = status;
        self.background_job_running = false;
        Some(Splice {
            range: ix..ix + 1,
            count: 1,
        })
    }

    /// Append `job` as the last row, replacing any previous background-job
    /// card in place when one is already the last row. Called right after
    /// `load_messages`, whose splice replaces all rows first.
    pub fn set_background_job(&mut self, job: BackgroundJob) -> Vec<Splice> {
        self.background_job_running = job.status == ToolStatus::Running;
        let row = Row::Tool(Arc::new(job.tool_row()));
        if self.rows.last().is_some_and(is_background_job_row) {
            let ix = self.rows.len() - 1;
            self.rows[ix] = row;
            return vec![Splice {
                range: ix..ix + 1,
                count: 1,
            }];
        }
        self.push_row(row)
    }

    /// From `get_state`'s `isStreaming` when attaching mid-turn, or false
    /// when the worker or the connection is gone.
    pub fn set_running(&mut self, running: bool) {
        self.running = running;
    }

    /// Attached mid-turn: the latest turn's calls without a result are still
    /// executing. Show them running from their recorded start, so they count
    /// their duration and can move to the background.
    pub fn resume_running_calls(&mut self) -> Vec<Splice> {
        let turn = self
            .rows
            .iter()
            .rposition(|row| matches!(row, Row::User(..)))
            .map_or(0, |ix| ix + 1);
        let starts: Vec<_> = self.rows[turn..]
            .iter()
            .filter_map(|row| match row {
                Row::Tool(tool) => Some((tool.id.clone(), *self.tool_starts.get(&tool.id)?)),
                _ => None,
            })
            .collect();
        starts
            .into_iter()
            .filter_map(|(id, start)| self.resume_call(&id, start))
            .collect()
    }

    /// Call `id`, still without a result, is executing since `started_at`
    /// (Unix ms): show it running, counting its duration.
    pub fn resume_call(&mut self, id: &str, started_at: u64) -> Option<Splice> {
        if self.results.contains_key(id) {
            return None;
        }
        let ix = self.rows.iter().rposition(
            |row| matches!(row, Row::Tool(tool) if tool.id == id && tool.status == ToolStatus::Pending),
        )?;
        let Row::Tool(tool) = &mut self.rows[ix] else {
            return None;
        };
        let tool = Arc::make_mut(tool);
        tool.status = ToolStatus::Running;
        tool.started_at = Some(started_at);
        Some(Splice {
            range: ix..ix + 1,
            count: 1,
        })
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

    /// History can include tools from previous turns, so never exceed the current turn age.
    pub fn thinking_secs(&self, now_ms: u64, turn_secs: u64) -> u64 {
        match self.last_tool_finish_ms {
            Some(finish) => turn_secs.min(now_ms.saturating_sub(finish) / 1000),
            None => turn_secs,
        }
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

    pub fn questions(&self) -> impl Iterator<Item = &QuestionsRequest> {
        self.questions.iter()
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
}

mod events;

mod status;
pub use status::review_countdown;
use status::{AttachStatusPositions, Status, parse_status_entries};

mod text;
pub use text::content_text;
use text::*;
pub(crate) use text::{str_field, text_blocks, tool_summary};

#[cfg(test)]
mod tests;
