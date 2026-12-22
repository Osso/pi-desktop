use super::*;

#[derive(Debug)]
pub(super) struct PromptCache {
    provider: String,
    model: String,
    upstream: Option<String>,
    read: u64,
    at: Option<i64>,
}

impl PromptCache {
    fn from_message(message: &Value) -> Option<Self> {
        if matches!(str_field(message, "stopReason"), "error" | "aborted") {
            return None;
        }
        let usage = &message["usage"];
        let read = usage["cacheRead"].as_f64()?;
        if read < 0.0 || read.fract() != 0.0 {
            return None;
        }
        // An all-zero usage record does not establish a cache miss.
        let has_uncached_input = ["input", "cacheWrite"]
            .iter()
            .any(|key| usage[*key].as_f64().is_some_and(|n| n > 0.0));
        if read == 0.0 && !has_uncached_input {
            return None;
        }
        Some(Self {
            provider: message["provider"].as_str()?.to_owned(),
            model: message["model"].as_str()?.to_owned(),
            upstream: message["upstreamProvider"]
                .as_str()
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            read: read as u64,
            at: crate::server::unix_millis_of(&message["timestamp"]),
        })
    }

    /// `summary_at` is the latest compaction or branch summary. History lists the messages it
    /// kept after it, so a kept message is no baseline for the first request after the summary.
    fn warning_after(&self, previous: &Self, summary_at: Option<i64>) -> Option<Row> {
        if self.provider != previous.provider || self.model != previous.model || previous.read == 0
        {
            return None;
        }
        if let (Some(summary), Some(before), Some(after)) = (summary_at, previous.at, self.at)
            && before < summary
            && summary <= after
        {
            return None;
        }
        const MIN_PARTIAL_DROP: u64 = 4096;
        let drop = previous.read.saturating_sub(self.read);
        let large_drop = drop >= MIN_PARTIAL_DROP && self.read <= previous.read / 2;
        if self.read != 0 && !large_drop {
            return None;
        }
        let host_change = match (&previous.upstream, &self.upstream) {
            (Some(from), Some(to)) if from != to => format!(" (host changed: {from} → {to})"),
            _ => String::new(),
        };
        Some(Row::Notice {
            text: format!(
                "Warning: Prompt cache reuse dropped from {} to {} tokens{host_change}.",
                token_count(previous.read),
                token_count(self.read)
            ),
            error: false,
        })
    }
}

fn thinking_speed(block: &Value) -> Option<ThinkingSpeed> {
    let rate = block["tokensPerSecond"].as_f64()?;
    (rate > 0.0).then(|| ThinkingSpeed {
        tokens_per_second: rate.round() as u64,
        estimated: block["tokensPerSecondEstimated"] == true,
    })
}

impl Transcript {
    /// Measure live blocks at receipt. Replaying a message supplies no block timing.
    pub fn apply_at(&mut self, event: &Value, now_ms: u64) -> Vec<Splice> {
        if event["message"]["role"] != "assistant" {
            return self.apply(event);
        }
        match str_field(event, "type") {
            "message_start" => self.thinking_times.clear(),
            "message_update" => self.time_thinking(&event["assistantMessageEvent"], now_ms),
            "message_end" => {
                for time in self.thinking_times.values_mut() {
                    time.finish(now_ms);
                }
            }
            _ => {}
        }
        self.apply(event)
    }

    fn time_thinking(&mut self, update: &Value, now_ms: u64) {
        let Some(index) = update["contentIndex"]
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
        else {
            return;
        };
        // The hub can coalesce the end into the following block's update.
        let kind = str_field(update, "type");
        for (&block, time) in &mut self.thinking_times {
            if block < index || (block == index && kind == "thinking_end") {
                time.finish(now_ms);
            }
        }
        if matches!(kind, "thinking_start" | "thinking_delta") {
            self.thinking_times
                .entry(index)
                .or_insert(ThinkingTime::Running { started_ms: now_ms });
        }
    }

    pub(super) fn apply_event(&mut self, event: &Value) -> Vec<Splice> {
        match str_field(event, "type") {
            "agent_start" => {
                self.last_tool_finish_ms = None;
                self.running = true;
                Vec::new()
            }
            "agent_settled" => {
                self.running = false;
                Vec::new()
            }
            "message_start" | "message_update" => self.on_live_message(&event["message"], false),
            "message_end" => self.on_live_message(&event["message"], true),
            "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
                self.on_tool_execution(event)
            }
            "response" => self.on_response(event),
            "auto_retry_start" | "auto_retry_end" | "compaction_start" | "compaction_end"
            | "extension_error" => self.on_notice_event(event),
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

    fn on_tool_execution(&mut self, event: &Value) -> Vec<Splice> {
        match str_field(event, "type") {
            "tool_execution_start" => self.set_tool_result(event, ToolStatus::Running, None),
            "tool_execution_update" => {
                self.set_tool_result(event, ToolStatus::Running, Some(&event["partialResult"]))
            }
            "tool_execution_end" => {
                let status = result_status(event["isError"] == true);
                self.set_tool_result(event, status, Some(&event["result"]))
            }
            _ => Vec::new(),
        }
    }

    fn on_notice_event(&mut self, event: &Value) -> Vec<Splice> {
        match str_field(event, "type") {
            "auto_retry_start" => self.push_notice(retry_start_notice(event), true),
            "auto_retry_end" if event["success"].as_bool() == Some(false) => self.push_notice(
                format!("Retries failed: {}", str_field(event, "finalError")),
                true,
            ),
            "compaction_start" if event["appliesBackgroundResult"] == true => {
                self.push_notice("Background compaction applied", false)
            }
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
            _ => Vec::new(),
        }
    }

    pub(super) fn on_message(&mut self, message: &Value, end: bool) -> Vec<Splice> {
        if message["role"] == "assistant" {
            return self.on_assistant(message, end);
        }
        let start = self.rows.len();
        if matches!(
            str_field(message, "role"),
            "compactionSummary" | "branchSummary"
        ) {
            self.prompt_cache = None;
            self.summary_at = crate::server::unix_millis_of(&message["timestamp"]);
        }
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
            "toolResult" => self.record_tool_result_message(message),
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

    fn record_tool_result_message(&mut self, message: &Value) -> Vec<Splice> {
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
        let mut new_rows = self.assistant_rows(message);
        if end {
            self.thinking_times.clear();
            let previous =
                std::mem::replace(&mut self.prompt_cache, PromptCache::from_message(message));
            if let (Some(current), Some(previous)) = (&self.prompt_cache, previous) {
                new_rows.extend(current.warning_after(&previous, self.summary_at));
            }
        }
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
            .enumerate()
            .filter_map(|(index, block)| self.block_row(index, block))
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

    fn block_row(&self, index: usize, block: &Value) -> Option<Row> {
        if let Some(text) = assistant_block_text(block) {
            return Some(Row::Text(text.into()));
        }
        match str_field(block, "type") {
            "thinking" => {
                let thinking = str_field(block, "thinking").trim();
                let time = self.thinking_times.get(&index).copied().unwrap_or_default();
                (!thinking.is_empty())
                    .then(|| Row::Thinking(thinking.into(), time, thinking_speed(block)))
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
        self.last_tool_finish_ms = self.last_tool_finish_ms.max(finished_at);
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

    pub(super) fn on_response(&mut self, event: &Value) -> Vec<Splice> {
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
        self.prompt_cache = None;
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
