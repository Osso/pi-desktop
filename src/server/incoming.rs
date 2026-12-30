//! Host replies and events from the hub.

use super::*;

impl Host {
    /// Apply an event the hub tagged with this machine.
    pub(super) fn receive(&mut self, message: Value) -> Vec<HostEvent> {
        match message["type"].as_str() {
            Some("session_event") => self.on_session_event(message),
            Some("session_updated") => self.on_session_updated(&message),
            Some("session_removed") => self.on_session_removed(&message),
            Some("question_updated") => self.on_question_updated(&message),
            Some("device_requests_updated") => self.replace_device_requests(&message),
            Some("resync_required") => self.on_resync(&message),
            other => {
                log::warn!("{}: unknown message type {other:?}", self.host_id);
                Vec::new()
            }
        }
    }

    pub(super) fn on_data(&mut self, pending: Pending, data: &mut Value) -> Vec<HostEvent> {
        match pending {
            Pending::ListSessions => self.replace_sessions(data),
            Pending::ListQuestions => self.replace_questions(data),
            Pending::ListDeviceRequests => self.replace_device_requests(data),
            Pending::ListLogins => self.replace_logins(data),
            Pending::ListProjectQuotas => self.replace_project_quotas(data),
            Pending::ListSubscriptions => self.replace_subscriptions(data),
            Pending::DefaultModel => self.replace_default_model(data),
            Pending::SetProjectQuota { project_id } => {
                self.set_project_quota_reply(project_id, data)
            }
            Pending::SetAccountQuota {
                user,
                expected_disk_max_bytes,
            } => self.set_account_quota_reply(user, expected_disk_max_bytes, data),
            Pending::LoginAction { id, start } => self.login_reply(id, start, data),
            Pending::DecideDeviceRequest { .. } => Vec::new(),
            Pending::Start { open, .. } => self.on_start_reply(data, open),
            Pending::Stop { .. } | Pending::Unload { .. } => self.on_stop_reply(data),
            Pending::Remove { session_id, .. } => {
                self.sessions.retain(|s| s.session_id != session_id);
                vec![HostEvent::Changed]
            }
            Pending::Rename { session_id } => self.on_rename_reply(session_id, data),
            Pending::ListArchived { restored } => {
                self.archived = parse_list(&data["sessions"], |row| {
                    let session = SessionSummary::from_value(row)?;
                    (!restored.contains(&session.session_id)).then_some(session)
                });
                vec![HostEvent::Changed]
            }
            Pending::Unarchive { session_id, open } => {
                self.on_unarchive_reply(session_id, open, data)
            }
            Pending::Attach {
                session_id,
                attempt,
                mode,
            } => self.on_attached(session_id, attempt, mode, data),
            Pending::Rpc { .. } => vec![HostEvent::Rpc(data["response"].take())],
            Pending::Answer { question_id } => self.on_answer_reply(question_id, data),
            Pending::SecretAnswer { dialog_id } => self.remove_broker_prompt(&dialog_id),
            Pending::ListDirectory { path } => vec![HostEvent::Listed {
                path,
                dirs: subdirectories(&data["entries"]),
            }],
            Pending::Move {
                session_id,
                dry_run,
                ..
            } => self.on_move_reply(&session_id, dry_run, data),
            Pending::ProjectMove { request, confirm } => {
                self.project_move_reply(request, confirm, data)
            }
            Pending::Detach | Pending::Hello | Pending::ListMachines | Pending::SessionFile(_) => {
                Vec::new()
            }
        }
    }

    fn replace_sessions(&mut self, data: &Value) -> Vec<HostEvent> {
        if !accept_snapshot(&mut self.sessions_revision, data) {
            return Vec::new();
        }
        self.sessions = parse_list(&data["sessions"], SessionSummary::from_value);
        self.disconnected_turns.clear();
        self.sessions_changed()
    }

    fn replace_questions(&mut self, data: &Value) -> Vec<HostEvent> {
        if !accept_snapshot(&mut self.questions_revision, data) {
            return Vec::new();
        }
        self.questions = parse_questions(data["questions"].as_array().into_iter().flatten());
        self.secret_prompts = parse_list(&data["secretPrompts"], SecretPrompt::from_value);
        vec![HostEvent::Changed, HostEvent::QuestionsListed]
    }

    fn on_stop_reply(&mut self, data: &Value) -> Vec<HostEvent> {
        let Some(session) = SessionSummary::from_value(&data["session"]) else {
            return vec![HostEvent::Changed];
        };
        self.upsert_session(session, SessionIdSource::Listed);
        self.sessions_changed()
    }

    fn on_rename_reply(&mut self, session_id: String, data: &Value) -> Vec<HostEvent> {
        let name = data["name"].as_str().map(str::to_owned);
        if let Some(session) = self
            .sessions
            .iter_mut()
            .find(|s| s.session_id == session_id)
        {
            session.name = name;
        }
        vec![HostEvent::Changed]
    }

    fn on_unarchive_reply(
        &mut self,
        session_id: String,
        open: bool,
        data: &Value,
    ) -> Vec<HostEvent> {
        self.archived.retain(|s| s.session_id != session_id);
        if let Some(session) = SessionSummary::from_value(&data["session"]) {
            self.upsert_session(session, SessionIdSource::Listed);
        }
        vec![
            HostEvent::Changed,
            HostEvent::Unarchived { session_id, open },
        ]
    }

    fn on_answer_reply(&mut self, question_id: String, data: &Value) -> Vec<HostEvent> {
        self.answering.remove(&question_id);
        if let Some(question) = QuestionSummary::from_value(&data["question"]) {
            self.upsert_question(question);
        }
        let delivery = data["delivery"].as_str().unwrap_or("accepted").to_owned();
        vec![
            HostEvent::Changed,
            HostEvent::Answered {
                question_id,
                delivery,
            },
        ]
    }

    fn on_start_reply(&mut self, data: &Value, open: bool) -> Vec<HostEvent> {
        let Some(session) = SessionSummary::from_value(&data["session"]) else {
            if open {
                return vec![HostEvent::StartFailed(
                    "start_session answered without a session".into(),
                )];
            }
            log::warn!("the start of a session the user left answered without a session");
            return Vec::new();
        };
        let started = open.then(|| HostEvent::Started {
            session_id: session.session_id.clone(),
            text: data["text"].as_str().map(str::to_owned),
        });
        self.upsert_session(session, SessionIdSource::StartReply);
        let mut events = vec![HostEvent::Changed];
        events.extend(started);
        events
    }

    fn on_move_reply(&mut self, session_id: &str, dry_run: bool, data: &Value) -> Vec<HostEvent> {
        let Some(moved) = SessionMove::from_value(data) else {
            return vec![HostEvent::Failed(
                "move_session answered without a plan".into(),
            )];
        };
        if dry_run {
            return vec![HostEvent::MovePlanned(Box::new(moved))];
        }
        self.sessions
            .retain(|session| session.session_id != session_id);
        // Handle the move before the list refresh treats the open session as deleted.
        vec![HostEvent::Moved(Box::new(moved)), HostEvent::Changed]
    }

    fn remove_broker_prompt(&mut self, dialog_id: &str) -> Vec<HostEvent> {
        self.secret_prompts
            .retain(|prompt| !prompt.is_broker_dialog(dialog_id));
        vec![HostEvent::Changed]
    }

    pub(super) fn on_failure(&mut self, pending: Pending, error: &Value) -> Vec<HostEvent> {
        let code = error["code"].as_str().unwrap_or_default();
        if let Pending::SecretAnswer { dialog_id } = pending {
            if code == "already_resolved" {
                return self.remove_broker_prompt(&dialog_id);
            }
            // A server error could echo the submitted value.
            return vec![HostEvent::Failed(format!(
                "Could not answer the broker prompt on {}",
                self.host_id
            ))];
        }
        let text = error_text(error);
        let machine = self.host_id.clone();
        let failure = Failure {
            code,
            text: &text,
            machine: &machine,
        };
        match pending {
            Pending::Attach {
                session_id,
                mode,
                attempt,
            } => self.on_attach_failure(session_id, mode, attempt, failure.code, failure.text),
            Pending::Rpc {
                session_id,
                command,
                attempt,
                ..
            } => self.on_rpc_failure(session_id, command, attempt, failure.code, text.to_owned()),
            Pending::Answer { question_id } => {
                self.on_answer_failure(question_id, failure.code, failure.text)
            }
            Pending::DecideDeviceRequest { decision, .. } => {
                let verb = decision.verb();
                vec![HostEvent::DeviceRequestFailed(format!(
                    "Could not {verb} the request on {machine}: {text}"
                ))]
            }
            Pending::Remove {
                session_id,
                verb: "delete",
            } if code == "not_found" => {
                self.sessions.retain(|s| s.session_id != session_id);
                vec![HostEvent::Changed]
            }
            Pending::ListProjectQuotas => {
                self.quotas = ProjectQuotaList::Unavailable;
                self.clear_account_quotas();
                Vec::new()
            }
            Pending::ListSubscriptions => self.subscriptions_failed(failure.code, failure.text),
            Pending::DefaultModel => self.default_model_failed(failure.code, failure.text),
            Pending::ListLogins => {
                self.logins = LoginList::Unavailable;
                Vec::new()
            }
            pending => self.on_other_failure(pending, failure),
        }
    }

    fn on_other_failure(&mut self, pending: Pending, failure: Failure<'_>) -> Vec<HostEvent> {
        if let Some(events) = self.on_simple_failure(&pending, failure) {
            return events;
        }
        self.on_verb_failure(pending, failure)
    }

    fn on_simple_failure(
        &mut self,
        pending: &Pending,
        failure: Failure<'_>,
    ) -> Option<Vec<HostEvent>> {
        let Failure {
            code,
            text,
            machine,
        } = failure;
        match pending {
            Pending::ListDeviceRequests => Some(list_device_requests_failure(machine, code, text)),
            Pending::LoginAction { id, .. } => Some(vec![HostEvent::LoginAction {
                id: id.clone(),
                result: Err(text.to_owned()),
            }]),
            Pending::SetProjectQuota { project_id } => Some(vec![HostEvent::ProjectQuotaSet {
                project_id: project_id.clone(),
                result: Err(text.to_owned()),
            }]),
            Pending::SetAccountQuota { user, .. } => Some(vec![HostEvent::AccountQuotaSet {
                user: user.clone(),
                result: Err(text.to_owned()),
            }]),
            Pending::Start { open, .. } => Some(start_failure(machine, *open, text)),
            Pending::ProjectMove { request, confirm } => {
                Some(self.project_move_failure(request.clone(), *confirm, text.to_owned()))
            }
            Pending::ListDirectory { .. } => None,
            _ => None,
        }
    }

    fn on_verb_failure(&mut self, pending: Pending, failure: Failure<'_>) -> Vec<HostEvent> {
        let Failure {
            code,
            text,
            machine,
        } = failure;
        match pending {
            Pending::ListDirectory { path } => list_directory_failure(machine, path, code, text),
            Pending::Unload { session_id } => {
                let label = self
                    .session(&session_id)
                    .map_or(session_id, SessionSummary::label);
                let reason = unload_refusal(text);
                vec![HostEvent::SessionActionFailed(format!(
                    "Could not unload {label} on {machine}: {reason}"
                ))]
            }
            Pending::Stop { request_id } => vec![HostEvent::StopFailed {
                request_id,
                text: format!("Could not stop the session on {machine}: {text}"),
            }],
            Pending::Rename { .. } => vec![HostEvent::SessionActionFailed(format!(
                "Could not rename the session on {machine}: {text}"
            ))],
            Pending::Remove { verb, .. } => vec![HostEvent::SessionActionFailed(format!(
                "Could not {verb} the session on {machine}: {text}"
            ))],
            Pending::ListArchived { .. } | Pending::Unarchive { .. } | Pending::Move { .. } => {
                verb_failure(&pending, machine, text)
            }
            // Not attached (any more): what the detach was for.
            Pending::Detach if matches!(code, "not_attached" | "stale_runtime") => Vec::new(),
            Pending::ListSessions
            | Pending::ListQuestions
            | Pending::Detach
            | Pending::Hello
            | Pending::ListMachines => vec![HostEvent::Failed(format!("{machine}: {text}"))],
            _ => unreachable!(),
        }
    }

    fn on_answer_failure(&mut self, question_id: String, code: &str, text: &str) -> Vec<HostEvent> {
        self.answering.remove(&question_id);
        if matches!(code, "already_resolved" | "not_found") {
            self.questions.remove(&question_id);
        }
        vec![
            HostEvent::Changed,
            HostEvent::AnswerFailed {
                question_id,
                text: text.to_owned(),
            },
        ]
    }

    fn on_attach_failure(
        &mut self,
        session_id: String,
        mode: AttachMode,
        attempt: u64,
        code: &str,
        text: &str,
    ) -> Vec<HostEvent> {
        let wanted = self.attaching.as_ref().map(|(id, _)| id) == Some(&session_id);
        if attempt != self.attach_attempt || !wanted {
            return Vec::new();
        }
        if code == "controller_busy" && mode == AttachMode::Control {
            self.request_attach(&session_id, AttachMode::BusyObserver);
            return Vec::new();
        }
        self.attaching = None;
        if code == "not_running" {
            return vec![HostEvent::AttachmentEnded { session_id }];
        }
        vec![HostEvent::Failed(format!(
            "Could not open the session: {text}"
        ))]
    }

    fn on_rpc_failure(
        &mut self,
        session_id: String,
        command: Value,
        attempt: RpcAttempt,
        code: &str,
        text: String,
    ) -> Vec<HostEvent> {
        match (code, attempt) {
            ("not_attached", RpcAttempt::AttachRead(_)) => {
                // The next attachment supplies a fresh read.
                self.reattach();
                return Vec::new();
            }
            ("not_attached", RpcAttempt::Initial) => {
                self.reattach();
                self.outbox.push((session_id, command, RpcAttempt::Retry));
                return Vec::new();
            }
            ("not_attached", RpcAttempt::Once) => self.reattach(),
            _ => {}
        }
        vec![HostEvent::Rpc(json!({
            "type": "response",
            "id": command["id"],
            "command": command["type"],
            "success": false,
            "error": text,
        }))]
    }

    fn on_attached(
        &mut self,
        session_id: String,
        attempt: u64,
        mode: AttachMode,
        data: &mut Value,
    ) -> Vec<HostEvent> {
        let Some(runtime) = summary::inventory_id(&data["runtimeInstanceId"]) else {
            return self.on_attach_failure(
                session_id,
                mode,
                attempt,
                "invalid_response",
                "attach_session returned no valid runtimeInstanceId",
            );
        };
        if self.open_session_id() != Some(session_id.as_str()) {
            // The user moved on while this attach was in flight.
            self.send_detach(&session_id, runtime);
            return Vec::new();
        }
        if attempt < self.last_applied_attach {
            // Detaching here would also remove the newer attachment to this session.
            return Vec::new();
        }
        self.last_applied_attach = attempt;
        let early = self
            .attaching
            .take()
            .map(|(_, early)| early)
            .unwrap_or_default();
        if let Some(session) = SessionSummary::from_value(&data["session"]) {
            self.upsert_session(session, SessionIdSource::Listed);
        }
        let read_only = data["mode"] == "observe";
        self.attached = Some(Attachment {
            session_id: session_id.clone(),
            runtime_instance_id: runtime.to_owned(),
            read_only,
            controller_busy: read_only && mode == AttachMode::BusyObserver,
            next_sequence: Some(data["firstSequence"].as_u64().unwrap_or(0)),
        });
        let mut events = Self::take_attached_events(session_id, read_only, data);
        for message in early {
            events.extend(self.on_session_event(message));
        }
        self.send_waiting_commands();
        events
    }

    fn take_attached_events(
        session_id: String,
        read_only: bool,
        data: &mut Value,
    ) -> Vec<HostEvent> {
        vec![
            HostEvent::Changed,
            HostEvent::Attached {
                session_id,
                read_only,
                history: data["snapshot"]["get_messages"].take(),
                agents: data["snapshot"]["get_agents"].take(),
                dialogs: match data["snapshot"]["pending_dialogs"].take() {
                    Value::Array(dialogs) => dialogs,
                    _ => Vec::new(),
                },
            },
        ]
    }

    fn send_waiting_commands(&mut self) {
        let waiting = std::mem::take(&mut self.outbox);
        for (target, command, attempt) in waiting {
            let attached = self.attached.as_ref().map(|a| a.session_id.as_str());
            if attached == Some(target.as_str())
                && let Err(error) = self.send_rpc(command, attempt)
            {
                log::warn!("{}: queued command not sent: {error}", self.host_id);
            }
        }
    }

    fn on_session_event(&mut self, mut message: Value) -> Vec<HostEvent> {
        if !message["event"]["type"].is_string() {
            log::warn!("{}: session_event without an event type", self.host_id);
            return Vec::new();
        }
        let session_id = message["sessionId"].as_str().unwrap_or_default();
        if let Some((pending, early)) = self.attaching.as_mut()
            && pending == session_id
        {
            early.push(message);
            return Vec::new();
        }
        let Some(attached) = self.attached.as_mut() else {
            return Vec::new();
        };
        if attached.session_id != session_id
            || message["runtimeInstanceId"].as_str() != Some(&attached.runtime_instance_id)
        {
            return Vec::new();
        }
        if let Some(sequence) = message["sequence"].as_u64() {
            if attached.next_sequence.is_none_or(|next| sequence < next) {
                return Vec::new();
            }
            attached.next_sequence = sequence.checked_add(1);
        }
        vec![HostEvent::Rpc(message["event"].take())]
    }

    fn on_session_updated(&mut self, message: &Value) -> Vec<HostEvent> {
        let row = &message["session"];
        let Some(session) = SessionSummary::from_value(row) else {
            log::warn!("{}: session_updated without a session id", self.host_id);
            return Vec::new();
        };
        if !accept_revision(&mut self.sessions_revision, message) {
            return Vec::new();
        }
        let alert = self.settled_turn_alert(&session, &row["turn"]);
        self.upsert_session(session, SessionIdSource::Listed);
        let mut events = self.sessions_changed();
        events.extend(alert);
        events
    }

    fn settled_turn_alert(&self, session: &SessionSummary, turn: &Value) -> Option<HostEvent> {
        if !self.is_online() || session.supervisor {
            return None;
        }
        let runtime = session.server_runtime_id()?;
        let settled = session.turn.filter(|turn| !turn.busy)?;
        let previous = self
            .sessions
            .iter()
            .find(|row| same_session(row, session))?;
        let busy = previous.turn.filter(|turn| turn.busy)?;
        if previous.server_runtime_id() != Some(runtime) || settled.since_ms < busy.since_ms {
            return None;
        }
        if self.disconnected_turns.get(&previous.session_id) == Some(&busy) {
            return None;
        }
        let kind = desktop_turn_outcome(&turn["outcome"])?;
        Some(HostEvent::DesktopAlert {
            kind,
            session_id: previous.session_id.clone(),
            event_id: turn["since"]
                .as_str()
                .map_or_else(|| settled.since_ms.to_string(), str::to_owned),
        })
    }

    fn on_session_removed(&mut self, message: &Value) -> Vec<HostEvent> {
        let Some(session_id) = summary::inventory_id(&message["sessionId"]) else {
            log::warn!("{}: session_removed without a session id", self.host_id);
            return Vec::new();
        };
        if !accept_revision(&mut self.sessions_revision, message) {
            return Vec::new();
        }
        self.sessions.retain(|s| s.session_id != session_id);
        self.sessions_changed()
    }

    fn sessions_changed(&mut self) -> Vec<HostEvent> {
        let mut events = vec![HostEvent::Changed];
        events.extend(self.check_attachment());
        events
    }

    fn on_question_updated(&mut self, message: &Value) -> Vec<HostEvent> {
        let Some(question) = QuestionSummary::from_value(&message["question"]) else {
            log::warn!(
                "{}: question_updated without a valid question",
                self.host_id
            );
            return Vec::new();
        };
        if !accept_revision(&mut self.questions_revision, message) {
            return Vec::new();
        }
        let alert = self.new_question_alert(&question);
        self.upsert_question(question);
        let mut events = vec![HostEvent::Changed];
        events.extend(alert);
        events
    }

    fn new_question_alert(&self, question: &QuestionSummary) -> Option<HostEvent> {
        if !self.is_online() || !self.is_for_user(question) {
            return None;
        }
        let session_id = &question.session_id;
        if session_id.trim().is_empty() {
            return None;
        }
        if self.local && self.worker_notifies(question) {
            return None;
        }
        if self
            .questions
            .get(question.id())
            .is_some_and(|known| self.is_for_user(known))
        {
            return None;
        }
        Some(HostEvent::DesktopAlert {
            kind: DesktopAlert::Question,
            session_id: session_id.clone(),
            event_id: question.id().to_owned(),
        })
    }

    /// An ordinary local worker sends a native notification for its own
    /// questions. Nobody sends one for an approval, which the server asks.
    fn worker_notifies(&self, question: &QuestionSummary) -> bool {
        let approval = question.authsudo || question.request.is_approval();
        let managed = self
            .session(&question.session_id)
            .is_some_and(|row| row.project_id.is_some());
        !approval && !managed
    }

    fn on_resync(&mut self, message: &Value) -> Vec<HostEvent> {
        match message["scope"].as_str() {
            Some("sessions") => self.request_sessions(),
            Some("questions") => self.request_questions(),
            Some("session") => {
                let session_id = message["sessionId"].as_str();
                if self.attached.as_ref().map(|a| a.session_id.as_str()) == session_id {
                    self.reattach();
                }
            }
            other => log::warn!("{}: resync of unknown scope {other:?}", self.host_id),
        }
        Vec::new()
    }

    /// After an inventory change: a stopped or removed attached session ends
    /// the attachment; a new worker generation is attached again.
    pub(super) fn check_attachment(&mut self) -> Option<HostEvent> {
        let attached = self.attached.as_ref()?;
        let runtime = self
            .session(&attached.session_id)
            .and_then(SessionSummary::server_runtime_id);
        match runtime {
            Some(runtime) if runtime == attached.runtime_instance_id => None,
            Some(_) => {
                self.reattach();
                None
            }
            None => Some(HostEvent::AttachmentEnded {
                session_id: self.attached.take()?.session_id,
            }),
        }
    }

    /// Attach the attached session again (the hub lost the attachment, or
    /// a new worker runs it); commands meanwhile wait in the outbox.
    fn reattach(&mut self) {
        if let Some(attached) = self.attached.take() {
            self.attaching = Some((attached.session_id.clone(), Vec::new()));
            let mode = if attached.controller_busy {
                AttachMode::BusyObserver
            } else if attached.read_only {
                AttachMode::Observe
            } else {
                AttachMode::Control
            };
            self.request_attach(&attached.session_id, mode);
        }
    }

    pub(super) fn upsert_session(
        &mut self,
        mut session: SessionSummary,
        id_source: SessionIdSource,
    ) {
        let existing = self
            .sessions
            .iter_mut()
            .find(|row| same_session(row, &session));
        match existing {
            Some(existing) => {
                if matches!(id_source, SessionIdSource::Listed) {
                    session.session_id = std::mem::take(&mut existing.session_id);
                }
                *existing = session;
            }
            None => self.sessions.push(session),
        }
    }

    /// Terminal states leave the open-question list.
    fn upsert_question(&mut self, question: QuestionSummary) {
        if matches!(
            question.state.as_str(),
            "answered" | "cancelled" | "interrupted"
        ) {
            self.questions.remove(question.id());
        } else {
            self.questions.insert(question.id().to_owned(), question);
        }
    }
}

fn desktop_turn_outcome(outcome: &Value) -> Option<DesktopAlert> {
    match outcome.as_str()? {
        "completed" => Some(DesktopAlert::Completed),
        "error" => Some(DesktopAlert::Error),
        _ => None,
    }
}

fn same_session(existing: &SessionSummary, incoming: &SessionSummary) -> bool {
    existing.session_id == incoming.session_id
        || matches!(
            (&existing.session_path, &incoming.session_path),
            (Some(existing), Some(incoming)) if existing == incoming
        )
}

/// A failed hub reply's code, message and machine, for [`Host::on_failure`].
#[derive(Clone, Copy)]
struct Failure<'a> {
    code: &'a str,
    text: &'a str,
    machine: &'a str,
}

/// The verb phrase of a failed session command, for `on_verb_failure`.
fn verb_failure(pending: &Pending, machine: &str, text: &str) -> Vec<HostEvent> {
    let message = match pending {
        Pending::ListArchived { .. } => {
            format!("Could not list the archived sessions of {machine}: {text}")
        }
        Pending::Unarchive { .. } => {
            format!("Could not restore the session on {machine}: {text}")
        }
        Pending::Move { to, .. } => {
            format!("Could not move the session from {machine} to {to}: {text}")
        }
        _ => unreachable!(),
    };
    vec![HostEvent::Failed(message)]
}

/// A failed `start_session`: one the user left only logs.
fn start_failure(machine: &str, open: bool, text: &str) -> Vec<HostEvent> {
    if !open {
        log::warn!("Could not start a session the user left on {machine}: {text}");
        return Vec::new();
    }
    vec![HostEvent::StartFailed(format!(
        "Could not start a session on {machine}: {text}"
    ))]
}

/// Discovery can race a disconnect. The next online event requests a fresh list.
fn list_device_requests_failure(machine: &str, code: &str, text: &str) -> Vec<HostEvent> {
    if matches!(code, "unknown_command" | "machine_offline") {
        return Vec::new();
    }
    vec![HostEvent::DeviceRequestFailed(format!(
        "Could not list access requests on {machine}: {text}"
    ))]
}

/// A failed directory listing reads as an empty directory.
/// Pi server's reason for refusing an unload, in words.
fn unload_refusal(text: &str) -> &str {
    match text {
        "active_goal (busy)" => "it has an active goal. Pause or complete the goal first.",
        "pending_command (busy)" => {
            "it has not finished an earlier command, or is already unloading. Try again shortly."
        }
        _ => text,
    }
}

fn list_directory_failure(machine: &str, path: String, code: &str, text: &str) -> Vec<HostEvent> {
    // Typing passes through paths that do not exist yet.
    if !matches!(code, "not_found" | "not_a_directory") {
        log::warn!("{machine}: list_directory {path}: {text}");
    }
    vec![HostEvent::Listed {
        path,
        dirs: Vec::new(),
    }]
}

/// A resync may fill gaps at the current revision, but must not undo newer events.
fn accept_snapshot(current: &mut Option<u64>, data: &Value) -> bool {
    if data["revision"].as_u64() == *current {
        return true;
    }
    accept_revision(current, data)
}

/// Apply an event's revision: false when it is not newer than the snapshot.
pub(super) fn accept_revision(current: &mut Option<u64>, message: &Value) -> bool {
    match (message["revision"].as_u64(), *current) {
        (Some(revision), Some(seen)) if revision <= seen => false,
        (Some(revision), _) => {
            *current = Some(revision);
            true
        }
        (None, _) => true,
    }
}

fn parse_list<T>(value: &Value, parse: impl Fn(&Value) -> Option<T>) -> Vec<T> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(parse)
        .collect()
}

/// The names of the directories among `list_directory` entries `{name, dir}`.
fn subdirectories(entries: &Value) -> Vec<String> {
    entries
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["dir"] == true)
        .filter_map(|entry| entry["name"].as_str().map(str::to_owned))
        .collect()
}
