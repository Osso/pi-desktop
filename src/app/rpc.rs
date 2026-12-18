//! Apply RPC events and send commands for the open session.

use super::*;

impl ChatView {
    /// Apply an RPC event or response of the open session.
    pub(super) fn apply_rpc(&mut self, mut event: Value, cx: &mut Context<Self>) {
        self.open_logins_on_login_failure(&event, cx);
        self.on_submission_response(&event);
        if self.on_summary_edit_response(&event, cx) {
            return;
        }
        match event["type"].as_str() {
            Some("agent_start") => {
                self.session.run_started = Some(std::time::Instant::now());
                self.session.last_run_secs = None;
            }
            Some("agent_settled") => {
                let started = self.session.run_started.take();
                self.session.last_run_secs = started.map(|start| start.elapsed().as_secs());
            }
            Some("response") if event["command"] == "detach_running_tool" => {
                self.report_manual_detach(&event, cx);
                return;
            }
            Some("working_status") => {
                self.session.working_message = event["message"].as_str().map(str::to_owned);
                return;
            }
            // Attached mid-turn: the turn is already running.
            Some("response") if event["command"] == "get_state" && event["success"] == true => {
                let streaming = event["data"]["isStreaming"] == true;
                self.apply_turn_snapshot(streaming, cx);
            }
            _ => {}
        }
        if self.dispatch_rpc(&mut event, cx) {
            return;
        }
        if event["type"] == "response" && event["command"] == "get_entries" {
            self.apply_status_entries(event, cx);
            return;
        }
        self.apply_transcript_event(&event, cx);
    }

    fn apply_transcript_event(&mut self, event: &Value, cx: &mut Context<Self>) {
        let splices = self.session.main.apply_at(event, sidebar::unix_now_ms());
        if !splices.is_empty()
            && event["message"]["role"] == "user"
            && event["message"]["inputSource"] != "extension"
        {
            self.confirm_echo(
                &crate::transcript::text_blocks(&event["message"]["content"]),
                None,
            );
        }
        if event["command"] == "get_messages" {
            self.show_loaded_history(splices, cx);
            if event["success"] == true && super::summary_edit::is_summary_refresh(event) {
                self.notice("Compaction summary updated".into(), false, cx);
            }
        } else if self.session.child.is_none() {
            if event["type"] == "entry_appended" {
                self.shift_expanded_rows(&splices);
            }
            self.sync_rows(splices, cx);
        }
    }

    fn dispatch_rpc(&mut self, event: &mut Value, cx: &mut Context<Self>) -> bool {
        self.image_viewer.receive_rpc(event)
            || self.on_workflow_event(event, cx)
            || self.on_footer_event(event, cx)
            || self.on_agent_event(event, cx)
            || self.on_picker_event(event, cx)
            || self.on_builtin_response(event, cx)
            || self.on_composer_event(event, cx)
    }

    /// The worker's busy timestamp survives switching sessions. Convert it once
    /// so the running line and the final total use the same monotonic clock.
    fn attached_turn_start(&self) -> std::time::Instant {
        let now = std::time::Instant::now();
        let turn = self.selected_session().and_then(|session| session.turn);
        let Some(busy) = turn.filter(|turn| turn.busy && turn.since_ms > 0) else {
            return now;
        };
        let age_ms = sidebar::unix_now_ms().saturating_sub(busy.since_ms as u64);
        now.checked_sub(std::time::Duration::from_millis(age_ms))
            .unwrap_or(now)
    }

    fn apply_turn_snapshot(&mut self, streaming: bool, cx: &mut Context<Self>) {
        self.session.main.set_running(streaming);
        if streaming {
            if self.session.run_started.is_none() {
                self.session.run_started = Some(self.attached_turn_start());
            }
            let splices = self.session.main.resume_running_calls();
            if self.session.child.is_none() {
                self.sync_rows(splices, cx);
            }
        } else {
            self.session.run_started = None;
        }
    }

    fn merge_status_replies(&mut self, mut event: Value, cx: &mut Context<Self>) -> Option<Value> {
        let entries = match event
            .get_mut("data")
            .and_then(|d| d.get_mut("entries"))
            .and_then(Value::as_array_mut)
        {
            Some(rows) => std::mem::take(rows),
            None => {
                self.notice(format!("get_entries failed: {}", event["error"]), true, cx);
                Vec::new()
            }
        };
        let Some(mut combined) = self.session.pending_entries.take() else {
            self.session.pending_entries = Some(entries);
            return None;
        };
        combined.extend(entries);
        let mut response = json!({"type":"response", "command":"get_entries", "success":true});
        response["data"]["entries"] = Value::Array(combined);
        Some(response)
    }

    fn apply_status_entries(&mut self, event: Value, cx: &mut Context<Self>) {
        let Some((prefix, _)) = event["id"].as_str().and_then(|id| id.rsplit_once(':')) else {
            return;
        };
        let current = self.session.attach_status_request;
        let attach = prefix == format!("{}{current}", hosts::ATTACH_STATUS_PREFIX);
        if !attach && prefix != format!("reload-status:{current}") {
            return;
        }
        let Some(response) = self.merge_status_replies(event, cx) else {
            return;
        };
        let splices = if attach {
            let changes = self.session.main.apply_attach_statuses(&response);
            if self.session.child.is_none() {
                self.shift_expanded_rows(&changes);
            }
            changes
        } else {
            let changes = self.session.main.apply(&response);
            self.send(json!({"type": "get_messages"}), cx);
            changes
        };
        if self.session.child.is_none() {
            self.sync_rows(splices, cx);
        }
    }

    pub(super) fn show_loaded_history(&mut self, splices: Vec<Splice>, cx: &mut Context<Self>) {
        if self.session.child.is_none() {
            self.sync_rows(splices, cx);
            self.scroller
                .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        }
        self.show_moved_notice(cx);
    }

    /// Ctrl+B: move the open session's running tool call to a background
    /// job, as the TUI's `app.tool.background` does.
    pub(super) fn background_running_tool(&mut self, cx: &mut Context<Self>) {
        if self.session.child.is_some() {
            if let Some(target) = self.child_tool_target() {
                self.background_child_tool(&target, cx);
            } else if !self.body_view() {
                self.notice(
                    "No detachable tool was reported for this child.".into(),
                    false,
                    cx,
                );
            }
            return;
        }
        if self.session.selected.is_none() || !self.session.main.is_running() {
            return;
        }
        self.detach_parent_tool(cx);
    }

    /// Ask the open session to move its running tool call to a background job.
    pub(super) fn detach_parent_tool(&mut self, cx: &mut Context<Self>) {
        self.session.manual_detach_sequence += 1;
        let id = format!(
            "{MANUAL_DETACH_PREFIX}{}",
            self.session.manual_detach_sequence
        );
        self.send(json!({"type": "detach_running_tool", "id": id}), cx);
    }

    fn report_manual_detach(&mut self, event: &Value, cx: &mut Context<Self>) {
        let manual = event["id"]
            .as_str()
            .is_some_and(|id| id.starts_with(MANUAL_DETACH_PREFIX));
        if !manual {
            return;
        }
        let (text, error) = if event["success"] == false {
            let reason = event["error"].as_str().unwrap_or("unknown error");
            (format!("Could not move tool to background: {reason}"), true)
        } else if event["data"]["detached"] == true {
            ("Detached tool to background job".into(), false)
        } else {
            ("No running tool could move to the background".into(), false)
        };
        if self.session.child.is_none() {
            self.notice(text, error, cx);
        } else {
            log::warn!("{text}");
            self.session.main.push_notice(text, error);
        }
    }

    pub(super) fn notice(&mut self, text: String, error: bool, cx: &mut Context<Self>) {
        log::warn!("{text}");
        // A failure ends whatever was opening.
        self.session.loading &= !error;
        let splices = self.shown_mut().push_notice(text, error);
        self.sync_rows(splices, cx);
    }

    /// Send an RPC command to the open session, in a `session_rpc` envelope;
    /// a notice says why it could not be sent.
    pub(super) fn send(&mut self, command: Value, cx: &mut Context<Self>) {
        if let Err(error) = self.queue_rpc(command, cx) {
            self.notice(error, true, cx);
        }
    }

    /// [`Self::send`] that returns why the command could not be sent.
    pub(super) fn queue_rpc(
        &mut self,
        command: Value,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(host) = self.session.selected.as_ref().map(|s| s.host) else {
            return Err(
                "No session is open: pick one in the sidebar, or type a message to start one."
                    .into(),
            );
        };
        self.hosts.session_rpc(host, command)?;
        self.flush(cx);
        Ok(())
    }

    /// `!command` runs in pi's shell and goes into the context of the next
    /// prompt; `!!command` stays out of it, as in the TUI.
    pub(super) fn run_shell(&mut self, command: &str, cx: &mut Context<Self>) {
        let (command, exclude) = match command.strip_prefix('!') {
            Some(command) => (command.trim(), true),
            None => (command.trim(), false),
        };
        if command.is_empty() {
            return;
        }
        let (id, splices) = self.session.main.start_shell(command);
        self.sync_rows(splices, cx);
        let bash =
            json!({"type": "bash", "id": id, "command": command, "excludeFromContext": exclude});
        if let Err(error) = self.queue_rpc(bash, cx) {
            // The card ends with the reason instead of running forever.
            let failed = json!({"type": "response", "command": "bash", "id": id,
                "success": false, "error": error});
            let splices = self.session.main.apply(&failed);
            self.sync_rows(splices, cx);
        }
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
    }

    /// Send the message `typed`, as `text` with the attachment paths and
    /// `images`: a follow-up, else a prompt (pi steers when a turn runs) or
    /// a steer of the child selected at submission. Err: why it could not be sent.
    pub(super) fn send_prompt(
        &mut self,
        id: &str,
        text: &str,
        images: Vec<Value>,
        message: &attach::WaitingSend,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let behavior = if message.follow_up {
            "followUp"
        } else {
            "steer"
        };
        let mut command = match message.agent.as_deref() {
            Some(id) => agents::steer_agent_command(id, text),
            None => paste::prompt_command(text, images, behavior),
        };
        command["id"] = json!(id);
        if !message.follow_up && self.session.selected.is_none() {
            self.queue_start_with_command(command)?;
            self.flush(cx);
            return Ok(());
        }
        self.queue_rpc(command, cx)?;
        if !message.follow_up && message.agent.is_none() && self.session.main.is_running() {
            // A steer waits for the running tool call; move that call to a
            // background job so the agent reads the steer now.
            self.send(json!({"type": "detach_running_tool"}), cx);
        }
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        Ok(())
    }

    /// A live failure of the open session that needs a login opens the
    /// Logins page on its machine. The frame is still applied below, so the
    /// error stays in the transcript and a rejected prompt returns to the
    /// composer. History replay never reaches `apply_rpc`.
    fn open_logins_on_login_failure(&mut self, event: &Value, cx: &mut Context<Self>) {
        if self.session.child.is_some() {
            return;
        }
        let (Some(selected), Some(provider)) = (
            self.session.selected.as_ref(),
            login_required_provider(event),
        ) else {
            return;
        };
        self.open_logins_for(selected.host, provider, cx);
    }
}

fn login_required_provider(event: &Value) -> Option<String> {
    let provider = event["loginRequired"]["provider"].as_str()?.to_owned();
    let failed_prompt =
        event["type"] == "response" && event["command"] == "prompt" && event["success"] != true;
    let failed_reply = event["type"] == "message_end"
        && event["message"]["role"] == "assistant"
        && event["message"]["stopReason"] == "error";
    (failed_prompt || failed_reply).then_some(provider)
}
