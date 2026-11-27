//! The client side of the `pi server` protocol (docs/pi-server-design.md §4):
//! one [`Host`] per configured machine holds its status, its session
//! directory and its open questions, wraps the attached session's RPC in
//! `session_rpc` envelopes and unwraps `session_event`s. [`Hosts`] merges the
//! machines: duplicate host ids and the questions inbox.
//!
//! Everything here is pure state; `app.rs` writes [`Host::take_outbox`] to
//! the machine's connection and feeds its lines to [`Hosts::receive`].

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Map, Value, json};

use crate::questions::QuestionsRequest;

pub const PROTOCOL_VERSION: u64 = 1;

/// A configured machine (see `machines.rs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    pub name: String,
    /// The command whose stdin/stdout speak the protocol.
    pub argv: Vec<String>,
    /// This computer: files under a session's cwd are readable here.
    pub local: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Not connected yet, or the handshake is pending.
    Unknown,
    Online,
    /// The connection failed or was lost; the text says why.
    Offline(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// A worker of `pi server`: attachable while it runs.
    Server,
    /// A terminal (TUI) session: listed, never attached.
    External,
}

/// `SessionSummary` (§4), the fields pi-desktop uses.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionSummary {
    pub session_id: String,
    pub name: Option<String>,
    pub cwd: String,
    pub owner: Owner,
    /// Set while a server worker runs the session.
    pub runtime_instance_id: Option<String>,
    /// Unix seconds.
    pub last_active_at: Option<i64>,
    pub session_path: Option<String>,
}

impl SessionSummary {
    pub fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            session_id: value["sessionId"].as_str()?.to_owned(),
            name: value["name"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .map(str::to_owned),
            cwd: value["cwd"].as_str().unwrap_or_default().to_owned(),
            owner: match value["owner"].as_str() {
                Some("server") => Owner::Server,
                _ => Owner::External,
            },
            runtime_instance_id: value["runtimeInstanceId"].as_str().map(str::to_owned),
            last_active_at: unix_seconds_of(&value["lastActiveAt"]),
            session_path: value["sessionPath"].as_str().map(str::to_owned),
        })
    }

    /// A server worker runs it: it can be attached and stopped.
    pub fn is_live(&self) -> bool {
        self.owner == Owner::Server && self.runtime_instance_id.is_some()
    }

    /// The session name, else a short form of its id.
    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => name.lines().next().unwrap_or(name).trim().to_owned(),
            None => format!(
                "Session {}",
                self.session_id.get(..8).unwrap_or(&self.session_id)
            ),
        }
    }
}

/// `QuestionSummary` (§4), the fields pi-desktop uses.
#[derive(Clone, Debug, PartialEq)]
pub struct QuestionSummary {
    /// `id` is the question id.
    pub request: QuestionsRequest,
    pub session_id: String,
    pub agent_id: Option<String>,
    /// Unix seconds.
    pub created_at: Option<i64>,
    pub state: String,
    pub review: String,
    pub answerable: bool,
}

impl QuestionSummary {
    pub fn from_value(value: &Value) -> Option<Self> {
        let id = value["questionId"].as_str()?;
        let request = QuestionsRequest::from_event(
            &json!({"id": id, "questions": value["questions"].clone()}),
        )?;
        Some(Self {
            request,
            session_id: value["sessionId"].as_str().unwrap_or_default().to_owned(),
            agent_id: value["agentId"].as_str().map(str::to_owned),
            created_at: unix_seconds_of(&value["createdAt"]),
            state: value["state"].as_str().unwrap_or_default().to_owned(),
            review: value["review"].as_str().unwrap_or("none").to_owned(),
            answerable: value["answerable"].as_bool().unwrap_or(false),
        })
    }

    pub fn id(&self) -> &str {
        &self.request.id
    }

    /// The inbox shows only questions that reach the user: asked directly
    /// or escalated by the Supervisor, not ones a parent agent or the
    /// Supervisor still reviews (design §6).
    pub fn is_for_user(&self) -> bool {
        self.state == "pending" && matches!(self.review.as_str(), "none" | "escalated")
    }
}

/// Unix seconds of an ISO 8601 UTC time or of epoch milliseconds.
fn unix_seconds_of(value: &Value) -> Option<i64> {
    match value {
        Value::Number(ms) => ms.as_i64().map(|ms| ms / 1000),
        Value::String(iso) => crate::picker::unix_seconds(iso),
        _ => None,
    }
}

/// What a line from a machine means for the view.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// An RPC event or response of the attached session, unwrapped.
    Rpc(Value),
    /// The handshake succeeded.
    Online,
    /// The machine refused the handshake or duplicates another machine;
    /// drop the connection.
    Rejected(String),
    /// Sessions or questions changed.
    Changed,
    Attached {
        session_id: String,
        read_only: bool,
    },
    /// The attached session's worker stopped or the session went away.
    AttachmentEnded {
        session_id: String,
    },
    /// `start_session` (new or resume) succeeded.
    Started {
        session_id: String,
    },
    Answered {
        question_id: String,
        delivery: String,
    },
    /// A command failed; the text is for a notice.
    Failed(String),
}

/// The attached session on one connection.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub session_id: String,
    pub runtime_instance_id: String,
    /// Another client controls the session: only reads are allowed.
    pub read_only: bool,
    /// Events below this sequence are in the attach snapshot.
    next_sequence: u64,
}

/// What an outer command id was for.
#[derive(Debug)]
enum Pending {
    Hello,
    ListSessions,
    ListQuestions,
    Start,
    Stop,
    Attach {
        session_id: String,
        observe: bool,
    },
    Detach,
    Rpc {
        session_id: String,
        command: String,
        id: Value,
    },
    Answer {
        question_id: String,
    },
}

/// One machine's connection state and cached directory.
#[derive(Debug)]
pub struct Host {
    pub machine: Machine,
    pub status: Status,
    /// From `hello`; kept while offline.
    pub host_id: Option<String>,
    /// Host whose question center owns escalated questions, from `hello`.
    pub question_store_host: Option<String>,
    /// Last list_questions error, shown on this machine's row.
    pub question_error: Option<String>,
    /// The last known sessions; kept while offline.
    pub sessions: Vec<SessionSummary>,
    /// Open questions by id; kept while offline.
    pub questions: BTreeMap<String, QuestionSummary>,
    /// Questions with an `answer_question` in flight.
    pub answering: HashSet<String>,
    attached: Option<Attachment>,
    /// The session an attach is pending for, and its early events.
    attaching: Option<(String, Vec<Value>)>,
    sessions_revision: Option<u64>,
    questions_revision: Option<u64>,
    next_id: u64,
    pending: HashMap<String, Pending>,
    outbox: Vec<Value>,
}

impl Host {
    pub fn new(machine: Machine) -> Self {
        Self {
            machine,
            status: Status::Unknown,
            host_id: None,
            question_store_host: None,
            question_error: None,
            sessions: Vec::new(),
            questions: BTreeMap::new(),
            answering: HashSet::new(),
            attached: None,
            attaching: None,
            sessions_revision: None,
            questions_revision: None,
            next_id: 0,
            pending: HashMap::new(),
            outbox: Vec::new(),
        }
    }

    /// A new connection is up: say hello.
    pub fn connected(&mut self) {
        self.reset_connection();
        self.status = Status::Unknown;
        self.request(
            json!({"type": "hello", "version": PROTOCOL_VERSION}),
            Pending::Hello,
        );
    }

    /// The connection ended. Sessions and questions stay as last known.
    /// Returns the session that was attached.
    pub fn disconnected(&mut self, reason: String) -> Option<String> {
        let attached = self.attached.take().map(|a| a.session_id);
        self.reset_connection();
        self.status = Status::Offline(reason);
        attached
    }

    fn reset_connection(&mut self) {
        self.attached = None;
        self.attaching = None;
        self.pending.clear();
        self.outbox.clear();
        self.answering.clear();
        self.sessions_revision = None;
        self.questions_revision = None;
    }

    /// Commands to write to the connection, in order.
    pub fn take_outbox(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.outbox)
    }

    pub fn is_online(&self) -> bool {
        self.status == Status::Online
    }

    pub fn attachment(&self) -> Option<&Attachment> {
        self.attached.as_ref()
    }

    pub fn session(&self, session_id: &str) -> Option<&SessionSummary> {
        self.sessions.iter().find(|s| s.session_id == session_id)
    }

    fn request(&mut self, mut command: Value, pending: Pending) {
        self.next_id += 1;
        let id = format!("c{}", self.next_id);
        command["id"] = json!(id);
        self.pending.insert(id, pending);
        self.outbox.push(command);
    }

    fn require_online(&self) -> Result<(), String> {
        match &self.status {
            Status::Online => Ok(()),
            Status::Unknown => Err(format!("{} is not connected yet", self.machine.name)),
            Status::Offline(reason) => Err(format!("{} is offline: {reason}", self.machine.name)),
        }
    }

    /// Start a worker: a new session in `cwd`, or resume `resume`.
    pub fn start_session(&mut self, cwd: &str, resume: Option<&str>) -> Result<(), String> {
        self.require_online()?;
        let mut command = json!({"type": "start_session", "cwd": cwd});
        if let Some(session_id) = resume {
            command["resumeSessionId"] = json!(session_id);
        }
        self.request(command, Pending::Start);
        Ok(())
    }

    /// Stop a server worker (not a turn abort).
    pub fn stop_session(&mut self, session_id: &str) -> Result<(), String> {
        self.require_online()?;
        let runtime = self
            .session(session_id)
            .filter(|s| s.is_live())
            .and_then(|s| s.runtime_instance_id.clone())
            .ok_or_else(|| "This session has no running server worker".to_owned())?;
        self.request(
            json!({"type": "stop_session", "sessionId": session_id, "runtimeInstanceId": runtime}),
            Pending::Stop,
        );
        Ok(())
    }

    /// Subscribe to `session_id` with control; another attachment ends first.
    pub fn attach(&mut self, session_id: &str) -> Result<(), String> {
        self.require_online()?;
        self.detach();
        self.attaching = Some((session_id.to_owned(), Vec::new()));
        self.request_attach(session_id, false);
        Ok(())
    }

    fn request_attach(&mut self, session_id: &str, observe: bool) {
        let mode = if observe { "observe" } else { "control" };
        self.request(
            json!({"type": "attach_session", "sessionId": session_id, "mode": mode}),
            Pending::Attach {
                session_id: session_id.to_owned(),
                observe,
            },
        );
    }

    /// Unsubscribe from the attached session; the worker keeps running.
    pub fn detach(&mut self) {
        self.attaching = None;
        if let Some(attached) = self.attached.take()
            && self.is_online()
        {
            self.send_detach(&attached.session_id, &attached.runtime_instance_id);
        }
    }

    fn send_detach(&mut self, session_id: &str, runtime: &str) {
        self.request(
            json!({"type": "detach_session", "sessionId": session_id, "runtimeInstanceId": runtime}),
            Pending::Detach,
        );
    }

    /// Wrap an RPC command for the attached session. Commands without an id
    /// get one, so their response can be matched.
    pub fn session_rpc(&mut self, mut command: Value) -> Result<(), String> {
        let Some(attached) = self.attached.as_ref() else {
            return Err(match &self.attaching {
                Some(_) => "The session is still opening".to_owned(),
                None => "No session is open".to_owned(),
            });
        };
        let (session_id, runtime) = (
            attached.session_id.clone(),
            attached.runtime_instance_id.clone(),
        );
        if command.get("id").is_none() {
            command["id"] = json!(format!("rpc-{}", self.next_id + 1));
        }
        let pending = Pending::Rpc {
            session_id: session_id.clone(),
            command: command["type"].as_str().unwrap_or_default().to_owned(),
            id: command["id"].clone(),
        };
        self.request(
            json!({"type": "session_rpc", "sessionId": session_id, "runtimeInstanceId": runtime, "command": command}),
            pending,
        );
        Ok(())
    }

    /// Answer an inbox question at its origin machine.
    pub fn answer(&mut self, question_id: &str, answers: Map<String, Value>) -> Result<(), String> {
        self.require_online()?;
        if !self.questions.contains_key(question_id) {
            return Err("The question is no longer open".to_owned());
        }
        self.answering.insert(question_id.to_owned());
        self.request(
            json!({"type": "answer_question", "questionId": question_id, "answers": answers}),
            Pending::Answer {
                question_id: question_id.to_owned(),
            },
        );
        Ok(())
    }

    /// Apply one line from the machine.
    pub fn receive(&mut self, message: Value) -> Vec<Event> {
        match message["type"].as_str() {
            Some("response") => self.on_response(&message),
            Some("session_event") => self.on_session_event(message),
            Some("session_updated") => self.on_session_updated(&message),
            Some("session_removed") => self.on_session_removed(&message),
            Some("question_updated") => self.on_question_updated(&message),
            Some("resync_required") => self.on_resync(&message),
            other => {
                log::warn!("{}: unknown message type {other:?}", self.machine.name);
                Vec::new()
            }
        }
    }

    fn on_response(&mut self, message: &Value) -> Vec<Event> {
        let id = message["id"].as_str().unwrap_or_default();
        let Some(pending) = self.pending.remove(id) else {
            log::warn!("{}: response to unknown id {id:?}", self.machine.name);
            return Vec::new();
        };
        let data = &message["data"];
        if message["success"] != true {
            return self.on_failure(pending, &message["error"]);
        }
        match pending {
            Pending::Hello => self.on_hello(data),
            Pending::ListSessions => {
                self.sessions_revision = data["revision"].as_u64();
                self.sessions = parse_list(&data["sessions"], SessionSummary::from_value);
                let mut events = vec![Event::Changed];
                events.extend(self.check_attachment());
                events
            }
            Pending::ListQuestions => {
                self.question_error = None;
                self.questions_revision = data["revision"].as_u64();
                self.questions = parse_list(&data["questions"], QuestionSummary::from_value)
                    .into_iter()
                    .map(|q| (q.id().to_owned(), q))
                    .collect();
                vec![Event::Changed]
            }
            Pending::Start => match SessionSummary::from_value(&data["session"]) {
                Some(session) => {
                    let session_id = session.session_id.clone();
                    self.upsert_session(session);
                    vec![Event::Changed, Event::Started { session_id }]
                }
                None => vec![Event::Failed(
                    "start_session answered without a session".into(),
                )],
            },
            Pending::Stop => {
                let mut events = vec![Event::Changed];
                if let Some(session) = SessionSummary::from_value(&data["session"]) {
                    self.upsert_session(session);
                    events.extend(self.check_attachment());
                }
                events
            }
            Pending::Attach { session_id, .. } => self.on_attached(session_id, data),
            Pending::Detach => Vec::new(),
            Pending::Rpc { session_id, .. } => {
                let current = self.attached.as_ref().map(|a| a.session_id.as_str());
                match &data["response"] {
                    response @ Value::Object(_) if current == Some(session_id.as_str()) => {
                        vec![Event::Rpc(response.clone())]
                    }
                    _ => Vec::new(),
                }
            }
            Pending::Answer { question_id } => {
                self.answering.remove(&question_id);
                if let Some(question) = QuestionSummary::from_value(&data["question"]) {
                    self.upsert_question(question);
                }
                vec![
                    Event::Changed,
                    Event::Answered {
                        question_id,
                        delivery: data["delivery"].as_str().unwrap_or("accepted").to_owned(),
                    },
                ]
            }
        }
    }

    fn on_hello(&mut self, data: &Value) -> Vec<Event> {
        if data["version"].as_u64() != Some(PROTOCOL_VERSION) {
            let reason = format!(
                "protocol version {} (pi-desktop speaks {PROTOCOL_VERSION})",
                data["version"]
            );
            self.status = Status::Offline(reason.clone());
            return vec![Event::Rejected(reason)];
        }
        self.host_id = data["hostId"].as_str().map(str::to_owned);
        self.question_store_host = data["questionStoreHost"].as_str().map(str::to_owned);
        self.question_error = None;
        self.status = Status::Online;
        self.request(
            json!({"type": "list_sessions", "includeEnded": true}),
            Pending::ListSessions,
        );
        self.request(json!({"type": "list_questions"}), Pending::ListQuestions);
        vec![Event::Online, Event::Changed]
    }

    fn on_failure(&mut self, pending: Pending, error: &Value) -> Vec<Event> {
        let code = error["code"].as_str().unwrap_or_default();
        let text = error_text(error);
        let machine = self.machine.name.clone();
        match pending {
            Pending::Hello => {
                let reason = format!("hello refused: {text}");
                self.status = Status::Offline(reason.clone());
                vec![Event::Rejected(reason)]
            }
            Pending::Attach {
                session_id,
                observe,
            } => {
                let wanted = self.attaching.as_ref().map(|(id, _)| id) == Some(&session_id);
                if !wanted {
                    return Vec::new();
                }
                if code == "controller_busy" && !observe {
                    // Another client controls it: watch instead.
                    self.request_attach(&session_id, true);
                    return Vec::new();
                }
                self.attaching = None;
                vec![Event::Failed(format!("Could not open the session: {text}"))]
            }
            Pending::Rpc {
                session_id,
                command,
                id,
            } => {
                let current = self.attached.as_ref().map(|a| a.session_id.as_str());
                if current != Some(session_id.as_str()) {
                    return Vec::new();
                }
                // The shape of an RPC failure, so the usual handlers report it.
                vec![Event::Rpc(json!({
                    "type": "response",
                    "id": id,
                    "command": command,
                    "success": false,
                    "error": text,
                }))]
            }
            Pending::Answer { question_id } => {
                self.answering.remove(&question_id);
                if matches!(code, "already_resolved" | "not_found") {
                    self.questions.remove(&question_id);
                }
                vec![
                    Event::Changed,
                    Event::Failed(format!("The answer was not taken by {machine}: {text}")),
                ]
            }
            Pending::Start => vec![Event::Failed(format!(
                "Could not start a session on {machine}: {text}"
            ))],
            Pending::Stop => vec![Event::Failed(format!(
                "Could not stop the session on {machine}: {text}"
            ))],
            Pending::ListQuestions => {
                self.question_error = Some(text);
                vec![Event::Changed]
            }
            Pending::ListSessions | Pending::Detach => {
                vec![Event::Failed(format!("{machine}: {text}"))]
            }
        }
    }

    fn on_attached(&mut self, session_id: String, data: &Value) -> Vec<Event> {
        let runtime = data["runtimeInstanceId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let wanted = self.attaching.as_ref().map(|(id, _)| id) == Some(&session_id);
        if !wanted {
            // The user moved on while this attach was in flight.
            self.send_detach(&session_id, &runtime);
            return Vec::new();
        }
        let (_, early) = self.attaching.take().unwrap_or_default();
        if let Some(session) = SessionSummary::from_value(&data["session"]) {
            self.upsert_session(session);
        }
        self.attached = Some(Attachment {
            session_id: session_id.clone(),
            runtime_instance_id: runtime,
            read_only: data["mode"] == "observe",
            next_sequence: data["firstSequence"].as_u64().unwrap_or(0),
        });
        let mut events = vec![
            Event::Changed,
            Event::Attached {
                session_id,
                read_only: data["mode"] == "observe",
            },
        ];
        for message in early {
            events.extend(self.on_session_event(message));
        }
        events
    }

    fn on_session_event(&mut self, message: Value) -> Vec<Event> {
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
            if sequence < attached.next_sequence {
                return Vec::new();
            }
            attached.next_sequence = sequence + 1;
        }
        let mut message = message;
        vec![Event::Rpc(message["event"].take())]
    }

    fn on_session_updated(&mut self, message: &Value) -> Vec<Event> {
        if !is_newer(&mut self.sessions_revision, message) {
            return Vec::new();
        }
        let Some(session) = SessionSummary::from_value(&message["session"]) else {
            return Vec::new();
        };
        self.upsert_session(session);
        let mut events = vec![Event::Changed];
        events.extend(self.check_attachment());
        events
    }

    fn on_session_removed(&mut self, message: &Value) -> Vec<Event> {
        if !is_newer(&mut self.sessions_revision, message) {
            return Vec::new();
        }
        let session_id = message["sessionId"].as_str().unwrap_or_default();
        self.sessions.retain(|s| s.session_id != session_id);
        let mut events = vec![Event::Changed];
        events.extend(self.check_attachment());
        events
    }

    fn on_question_updated(&mut self, message: &Value) -> Vec<Event> {
        if !is_newer(&mut self.questions_revision, message) {
            return Vec::new();
        }
        match QuestionSummary::from_value(&message["question"]) {
            Some(question) => {
                self.upsert_question(question);
                vec![Event::Changed]
            }
            None => Vec::new(),
        }
    }

    fn on_resync(&mut self, message: &Value) -> Vec<Event> {
        match message["scope"].as_str() {
            Some("sessions") => self.request(
                json!({"type": "list_sessions", "includeEnded": true}),
                Pending::ListSessions,
            ),
            Some("questions") => {
                self.request(json!({"type": "list_questions"}), Pending::ListQuestions)
            }
            Some("session") => {
                let session_id = message["sessionId"].as_str().unwrap_or_default();
                if let Some(attached) = self.attached.take_if(|a| a.session_id == session_id) {
                    self.attaching = Some((attached.session_id.clone(), Vec::new()));
                    self.request_attach(&attached.session_id, attached.read_only);
                }
            }
            other => log::warn!("{}: resync of unknown scope {other:?}", self.machine.name),
        }
        Vec::new()
    }

    /// After an inventory change: a stopped or removed attached session ends
    /// the attachment; a new worker generation is attached again.
    fn check_attachment(&mut self) -> Vec<Event> {
        let Some(attached) = self.attached.as_ref() else {
            return Vec::new();
        };
        let runtime = self
            .session(&attached.session_id)
            .filter(|s| s.is_live())
            .and_then(|s| s.runtime_instance_id.clone());
        match runtime {
            Some(runtime) if runtime == attached.runtime_instance_id => Vec::new(),
            Some(_) => {
                let attached = self.attached.take().expect("checked above");
                self.attaching = Some((attached.session_id.clone(), Vec::new()));
                self.request_attach(&attached.session_id, attached.read_only);
                Vec::new()
            }
            None => {
                let session_id = self.attached.take().expect("checked above").session_id;
                vec![Event::AttachmentEnded { session_id }]
            }
        }
    }

    fn upsert_session(&mut self, session: SessionSummary) {
        let existing = self.sessions.iter_mut().find(|existing| {
            existing.session_id == session.session_id
                || matches!(
                    (&existing.session_path, &session.session_path),
                    (Some(existing), Some(incoming)) if existing == incoming
                )
        });
        match existing {
            Some(existing) => {
                let session_id = existing.session_id.clone();
                *existing = session;
                existing.session_id = session_id;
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

/// Apply an event's revision: false when it is not newer than the snapshot.
fn is_newer(current: &mut Option<u64>, message: &Value) -> bool {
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
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(parse)
        .collect()
}

/// `{code, message}` as "message (code)"; a plain string as itself.
fn error_text(error: &Value) -> String {
    match (
        error["message"].as_str(),
        error["code"].as_str(),
        error.as_str(),
    ) {
        (Some(message), Some(code), _) => format!("{message} ({code})"),
        (Some(message), None, _) => message.to_owned(),
        (None, Some(code), _) => code.to_owned(),
        (None, None, Some(text)) => text.to_owned(),
        _ => "unknown error".to_owned(),
    }
}

/// One open question in the merged inbox, keyed by `(host_id, question_id)`.
#[derive(Clone, Debug, PartialEq)]
pub struct InboxItem {
    /// Index into [`Hosts::list`].
    pub host: usize,
    pub host_id: String,
    pub question_id: String,
    pub machine: String,
    pub session: String,
    pub agent_id: Option<String>,
    pub title: String,
    pub created_at: Option<i64>,
    pub state: InboxState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InboxState {
    Waiting,
    Escalated,
    /// An answer is in flight.
    Sending,
    /// Last known while the machine is offline; not answerable now.
    Offline,
    /// Escalated question center is owned by an offline machine.
    Unavailable,
}

impl InboxState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Waiting",
            Self::Escalated => "Escalated",
            Self::Sending => "Sending",
            Self::Offline => "Machine offline",
            Self::Unavailable => "Unavailable",
        }
    }
}

/// All configured machines.
#[derive(Debug, Default)]
pub struct Hosts {
    pub list: Vec<Host>,
}

impl Hosts {
    pub fn new(machines: Vec<Machine>) -> Self {
        Self {
            list: machines.into_iter().map(Host::new).collect(),
        }
    }

    /// Apply a line from machine `ix`. A host id another online machine
    /// already reported is rejected: rows are keyed by host id.
    pub fn receive(&mut self, ix: usize, message: Value) -> Vec<Event> {
        let events = self.list[ix].receive(message);
        if !events.contains(&Event::Online) {
            return events;
        }
        let host_id = self.list[ix].host_id.clone();
        let duplicate = self
            .list
            .iter()
            .enumerate()
            .find(|(j, h)| *j != ix && h.is_online() && h.host_id == host_id)
            .map(|(_, h)| h.machine.name.clone());
        match duplicate {
            Some(other) => {
                let reason = format!(
                    "host id {} is already connected as {other}",
                    host_id.unwrap_or_default()
                );
                let host = &mut self.list[ix];
                host.disconnected(reason.clone());
                host.host_id = None;
                host.sessions.clear();
                host.questions.clear();
                vec![Event::Rejected(reason)]
            }
            None => events,
        }
    }

    /// Open questions for the user from every machine, oldest first;
    /// questions of an offline machine stay as last known.
    pub fn inbox(&self) -> Vec<InboxItem> {
        let mut items: Vec<InboxItem> = self
            .list
            .iter()
            .enumerate()
            .filter_map(|(ix, host)| Some((ix, host, host.host_id.clone()?)))
            .flat_map(|(ix, host, host_id)| {
                host.questions
                    .values()
                    .filter(|q| q.is_for_user())
                    .map(move |q| InboxItem {
                        host: ix,
                        host_id: host_id.clone(),
                        question_id: q.id().to_owned(),
                        machine: host.machine.name.clone(),
                        session: host
                            .session(&q.session_id)
                            .map_or_else(|| short_id(&q.session_id), SessionSummary::label),
                        agent_id: q.agent_id.clone(),
                        title: q
                            .request
                            .questions
                            .first()
                            .map(|first| first.question.clone())
                            .unwrap_or_default(),
                        created_at: q.created_at,
                        state: if q.review == "escalated" && self.question_store_offline(host) {
                            InboxState::Unavailable
                        } else if !host.is_online() {
                            InboxState::Offline
                        } else if host.answering.contains(q.id()) {
                            InboxState::Sending
                        } else if q.review == "escalated" {
                            InboxState::Escalated
                        } else {
                            InboxState::Waiting
                        },
                    })
            })
            .collect();
        items.sort_by(|a, b| {
            (a.created_at, &a.host_id, &a.question_id).cmp(&(
                b.created_at,
                &b.host_id,
                &b.question_id,
            ))
        });
        items
    }

    /// Whether the host that owns the escalated-question store is offline.
    pub fn question_store_offline(&self, host: &Host) -> bool {
        let Some(store_host) = host.question_store_host.as_deref() else {
            return false;
        };
        self.list.iter().any(|candidate| {
            let matches_store = candidate.host_id.as_deref() == Some(store_host)
                || candidate.machine.name == store_host;
            matches_store && !candidate.is_online()
        })
    }

    /// The question behind an inbox row, if it is still open.
    pub fn question(&self, host: usize, question_id: &str) -> Option<&QuestionSummary> {
        self.list.get(host)?.questions.get(question_id)
    }
}

fn short_id(id: &str) -> String {
    format!("Session {}", id.get(..8).unwrap_or(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(name: &str) -> Machine {
        Machine {
            name: name.into(),
            argv: vec!["true".into()],
            local: false,
        }
    }

    fn session(id: &str, cwd: &str, runtime: Option<&str>) -> Value {
        json!({"sessionId": id, "name": null, "cwd": cwd, "status": "running", "owner": "server",
            "attachment": if runtime.is_some() { "rpc" } else { "none" },
            "runtimeInstanceId": runtime, "lastActiveAt": "2026-11-26T10:00:00.000Z"})
    }

    fn question(id: &str, session: &str, review: &str, created: &str) -> Value {
        json!({"questionId": id, "sessionId": session, "originSessionId": session, "agentId": null,
            "toolCallId": "t", "blocking": true, "createdAt": created, "state": "pending",
            "review": review, "answerable": true,
            "questions": [{"question": format!("{id}?"), "options": [{"label": "yes"}]}]})
    }

    fn ok(id: &str, command: &str, data: Value) -> Value {
        json!({"type": "response", "id": id, "command": command, "success": true, "data": data})
    }

    /// The outbox ids and types, then the outbox is empty.
    fn sent(host: &mut Host) -> Vec<(String, String)> {
        host.take_outbox()
            .into_iter()
            .map(|c| {
                (
                    c["id"].as_str().unwrap().to_owned(),
                    c["type"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// Hello and both snapshots answered: `host` is online with `sessions`.
    fn online(
        hosts: &mut Hosts,
        ix: usize,
        host_id: &str,
        sessions: Vec<Value>,
        questions: Vec<Value>,
    ) {
        hosts.list[ix].connected();
        let hello = sent(&mut hosts.list[ix]);
        assert_eq!(hello[0].1, "hello");
        hosts.receive(
            ix,
            ok(
                &hello[0].0,
                "hello",
                json!({"version": 1, "hostId": host_id, "serverInstanceId": "s", "features": []}),
            ),
        );
        let lists = sent(&mut hosts.list[ix]);
        assert_eq!(
            lists.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            ["list_sessions", "list_questions"]
        );
        hosts.receive(
            ix,
            ok(
                &lists[0].0,
                "list_sessions",
                json!({"sessions": sessions, "revision": 5}),
            ),
        );
        hosts.receive(
            ix,
            ok(
                &lists[1].0,
                "list_questions",
                json!({"questions": questions, "revision": 3}),
            ),
        );
    }

    /// Attach `session` on `runtime`, starting at sequence 10.
    fn attach(host: &mut Host, session_id: &str, runtime: &str) -> Vec<Event> {
        host.attach(session_id).unwrap();
        let (id, kind) = sent(host).remove(0);
        assert_eq!(kind, "attach_session");
        host.receive(ok(
            &id,
            "attach_session",
            json!({
            "session": session(session_id, "/p", Some(runtime)),
            "runtimeInstanceId": runtime, "firstSequence": 10, "mode": "control"}),
        ))
    }

    #[test]
    fn rpc_goes_out_in_an_envelope_and_its_response_comes_back_unwrapped() {
        let mut hosts = Hosts::new(vec![machine("aso")]);
        online(
            &mut hosts,
            0,
            "aso",
            vec![session("s1", "/p", Some("r1"))],
            vec![],
        );
        let host = &mut hosts.list[0];
        assert_eq!(
            host.session_rpc(json!({"type": "get_state"})),
            Err("No session is open".into())
        );
        assert_eq!(
            attach(host, "s1", "r1"),
            [
                Event::Changed,
                Event::Attached {
                    session_id: "s1".into(),
                    read_only: false
                }
            ]
        );
        host.session_rpc(
            json!({"type": "get_agent_messages", "id": "agent-messages:a1", "agentId": "a1"}),
        )
        .unwrap();
        let envelope = host.take_outbox().remove(0);
        assert_eq!(envelope["type"], "session_rpc");
        assert_eq!(envelope["sessionId"], "s1");
        assert_eq!(envelope["runtimeInstanceId"], "r1");
        assert_eq!(envelope["command"]["id"], "agent-messages:a1");
        let inner = json!({"type": "response", "id": "agent-messages:a1", "command": "get_agent_messages",
            "success": true, "data": {"messages": []}});
        let events = host.receive(ok(
            envelope["id"].as_str().unwrap(),
            "session_rpc",
            json!({"response": inner}),
        ));
        assert_eq!(events, [Event::Rpc(inner)]);
    }

    #[test]
    fn a_refused_inner_command_reports_like_an_rpc_failure() {
        let mut hosts = Hosts::new(vec![machine("aso")]);
        online(
            &mut hosts,
            0,
            "aso",
            vec![session("s1", "/p", Some("r1"))],
            vec![],
        );
        let host = &mut hosts.list[0];
        attach(host, "s1", "r1");
        host.session_rpc(json!({"type": "new_session"})).unwrap();
        let envelope = host.take_outbox().remove(0);
        let inner_id = envelope["command"]["id"].clone();
        assert!(inner_id.is_string(), "commands without an id get one");
        let events = host.receive(json!({"type": "response", "id": envelope["id"], "command": "session_rpc",
            "success": false, "error": {"code": "identity_change", "message": "use start_session"}}));
        assert_eq!(
            events,
            [Event::Rpc(
                json!({"type": "response", "id": inner_id, "command": "new_session",
                "success": false, "error": "use start_session (identity_change)"})
            )]
        );
    }

    #[test]
    fn only_the_attached_generation_reaches_the_view_in_sequence() {
        let mut hosts = Hosts::new(vec![machine("aso")]);
        online(
            &mut hosts,
            0,
            "aso",
            vec![
                session("s1", "/p", Some("r1")),
                session("s2", "/p", Some("r2")),
            ],
            vec![],
        );
        let host = &mut hosts.list[0];
        attach(host, "s1", "r1");
        let event = |session: &str, runtime: &str, sequence: u64, text: &str| {
            json!({"type": "session_event", "sessionId": session, "runtimeInstanceId": runtime,
                "sequence": sequence, "event": {"type": "notice", "text": text}})
        };
        let mut seen = Vec::new();
        for message in [
            event("s1", "r1", 9, "in the snapshot"),
            event("s1", "r1", 10, "first"),
            event("s2", "r2", 11, "other session"),
            event("s1", "r0", 11, "old generation"),
            event("s1", "r1", 10, "duplicate"),
            event("s1", "r1", 11, "second"),
        ] {
            seen.extend(host.receive(message));
        }
        let texts: Vec<_> = seen
            .iter()
            .map(|e| match e {
                Event::Rpc(v) => v["text"].as_str().unwrap().to_owned(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(texts, ["first", "second"]);
    }

    #[test]
    fn events_before_the_attach_response_are_kept_and_a_busy_controller_falls_back_to_observe() {
        let mut hosts = Hosts::new(vec![machine("aso")]);
        online(
            &mut hosts,
            0,
            "aso",
            vec![session("s1", "/p", Some("r1"))],
            vec![],
        );
        let host = &mut hosts.list[0];
        host.attach("s1").unwrap();
        let (id, _) = sent(host).remove(0);
        let busy = host.receive(
            json!({"type": "response", "id": id, "command": "attach_session", "success": false,
            "error": {"code": "controller_busy", "message": "another client controls it"}}),
        );
        assert!(busy.is_empty());
        let retry = host.take_outbox().remove(0);
        assert_eq!(retry["mode"], "observe");
        host.receive(
            json!({"type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1",
            "sequence": 10, "event": {"type": "agent_start"}}),
        );
        let events = host.receive(ok(
            retry["id"].as_str().unwrap(),
            "attach_session",
            json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1",
            "firstSequence": 10, "mode": "observe"}),
        ));
        assert_eq!(
            events,
            [
                Event::Changed,
                Event::Attached {
                    session_id: "s1".into(),
                    read_only: true
                },
                Event::Rpc(json!({"type": "agent_start"})),
            ]
        );
    }

    #[test]
    fn a_stopped_worker_ends_the_attachment_and_a_new_generation_reattaches() {
        let mut hosts = Hosts::new(vec![machine("aso")]);
        online(
            &mut hosts,
            0,
            "aso",
            vec![session("s1", "/p", Some("r1"))],
            vec![],
        );
        let host = &mut hosts.list[0];
        attach(host, "s1", "r1");
        let resumed = host.receive(json!({"type": "session_updated", "revision": 6, "session": session("s1", "/p", Some("r2"))}));
        assert_eq!(resumed, [Event::Changed]);
        let again = host.take_outbox().remove(0);
        assert_eq!(
            (again["type"].as_str(), again["sessionId"].as_str()),
            (Some("attach_session"), Some("s1"))
        );
        host.receive(ok(again["id"].as_str().unwrap(), "attach_session", json!({
            "session": session("s1", "/p", Some("r2")), "runtimeInstanceId": "r2", "firstSequence": 0, "mode": "control"})));
        assert_eq!(host.attachment().unwrap().runtime_instance_id, "r2");
        // A stale revision changes nothing.
        assert!(host.receive(json!({"type": "session_updated", "revision": 6, "session": session("s1", "/p", None)})).is_empty());
        let ended = host.receive(
            json!({"type": "session_updated", "revision": 7, "session": session("s1", "/p", None)}),
        );
        assert_eq!(
            ended,
            [
                Event::Changed,
                Event::AttachmentEnded {
                    session_id: "s1".into()
                }
            ]
        );
        assert!(host.attachment().is_none());
        assert!(!host.session("s1").unwrap().is_live());
    }

    #[test]
    fn start_response_and_update_for_the_same_transcript_keep_one_sidebar_session() {
        let mut host = Host::new(machine("aso"));
        host.connected();
        let (hello_id, _) = sent(&mut host).remove(0);
        host.receive(ok(
            &hello_id,
            "hello",
            json!({"version": 1, "hostId": "aso"}),
        ));
        sent(&mut host);
        host.start_session("/p", None).unwrap();
        let (start_id, _) = sent(&mut host).remove(0);
        let mut response_session = session("reserved-id", "/p", Some("runtime"));
        response_session["sessionPath"] = json!("/sessions/actual.jsonl");
        host.receive(ok(
            &start_id,
            "start_session",
            json!({"session": response_session}),
        ));
        let mut event_session = session("actual-id", "/p", Some("runtime"));
        event_session["sessionPath"] = json!("/sessions/actual.jsonl");
        host.receive(json!({"type": "session_updated", "revision": 1, "session": event_session}));
        assert_eq!(host.sessions.len(), 1);
        assert_eq!(host.sessions[0].session_id, "reserved-id");
    }

    #[test]
    fn a_question_list_error_stays_on_the_host_and_hello_records_question_store() {
        let mut host = Host::new(machine("aso"));
        host.connected();
        let (hello_id, _) = sent(&mut host).remove(0);
        host.receive(ok(
            &hello_id,
            "hello",
            json!({
                "version": 1, "hostId": "aso", "questionStoreHost": "agent-server"
            }),
        ));
        let requests = sent(&mut host);
        let question_request = &requests[1];
        let events = host.receive(json!({
            "type": "response", "id": &question_request.0, "command": "list_questions",
            "success": false, "error": {"code": "store_offline", "message": "store is offline"}
        }));
        assert_eq!(host.question_store_host.as_deref(), Some("agent-server"));
        assert_eq!(
            host.question_error.as_deref(),
            Some("store is offline (store_offline)")
        );
        assert_eq!(events, [Event::Changed]);
    }

    #[test]
    fn a_lost_connection_keeps_the_last_known_sessions_and_questions() {
        let mut hosts = Hosts::new(vec![machine("aso")]);
        online(
            &mut hosts,
            0,
            "aso",
            vec![session("s1", "/p", Some("r1"))],
            vec![question("q1", "s1", "none", "2026-11-26T10:00:00Z")],
        );
        let host = &mut hosts.list[0];
        attach(host, "s1", "r1");
        assert_eq!(
            host.disconnected("ssh: connection reset".into()),
            Some("s1".into())
        );
        assert_eq!(host.status, Status::Offline("ssh: connection reset".into()));
        assert_eq!(host.sessions.len(), 1);
        assert_eq!(hosts.inbox()[0].state, InboxState::Offline);
        assert_eq!(
            hosts.list[0].start_session("/p", None),
            Err("aso is offline: ssh: connection reset".into())
        );
    }

    #[test]
    fn the_inbox_merges_machines_and_shows_only_questions_for_the_user() {
        let mut hosts = Hosts::new(vec![machine("aso"), machine("agent-server")]);
        online(
            &mut hosts,
            0,
            "aso",
            vec![
                json!({"sessionId": "s1", "name": "Sidebar work", "cwd": "/p", "owner": "server", "runtimeInstanceId": "r1"}),
            ],
            vec![
                question("q1", "s1", "none", "2026-11-26T10:05:00Z"),
                question("q2", "s1", "parent", "2026-11-26T10:00:00Z"),
                question("q3", "s1", "supervisor", "2026-11-26T10:00:00Z"),
            ],
        );
        // The same question id on another machine is another question.
        online(
            &mut hosts,
            1,
            "agent-server",
            vec![],
            vec![question(
                "q1",
                "s9abcdef0",
                "escalated",
                "2026-11-26T10:01:00Z",
            )],
        );
        let rows: Vec<_> = hosts
            .inbox()
            .into_iter()
            .map(|i| (i.host_id, i.question_id, i.session, i.state))
            .collect();
        assert_eq!(
            rows,
            [
                (
                    "agent-server".into(),
                    "q1".into(),
                    "Session s9abcdef".into(),
                    InboxState::Escalated
                ),
                (
                    "aso".into(),
                    "q1".into(),
                    "Sidebar work".into(),
                    InboxState::Waiting
                ),
            ]
        );
        // A parent-reviewed question escalated later joins the inbox; an
        // answered one leaves it.
        let escalated = question("q2", "s1", "escalated", "2026-11-26T10:00:00Z");
        hosts.receive(
            0,
            json!({"type": "question_updated", "revision": 4, "question": escalated}),
        );
        let mut answered = question("q1", "s9abcdef0", "escalated", "2026-11-26T10:01:00Z");
        answered["state"] = json!("answered");
        hosts.receive(
            1,
            json!({"type": "question_updated", "revision": 5, "question": answered}),
        );
        let ids: Vec<_> = hosts
            .inbox()
            .into_iter()
            .map(|i| (i.host_id, i.question_id))
            .collect();
        assert_eq!(
            ids,
            [("aso".into(), "q2".into()), ("aso".into(), "q1".into())]
        );
    }

    #[test]
    fn cached_escalated_questions_are_unavailable_when_the_question_store_host_is_offline() {
        let mut hosts = Hosts::new(vec![machine("aso"), machine("agent-server")]);
        online(
            &mut hosts,
            0,
            "aso",
            vec![],
            vec![question("q1", "s1", "escalated", "2026-11-26T10:00:00Z")],
        );
        hosts.list[0].question_store_host = Some("agent-server".into());
        hosts.list[1].disconnected("connection refused".into());
        assert!(hosts.question_store_offline(&hosts.list[0]));
        assert_eq!(hosts.inbox()[0].state, InboxState::Unavailable);
    }

    #[test]
    fn answers_go_to_the_origin_machine_without_attaching() {
        let mut hosts = Hosts::new(vec![machine("aso"), machine("agent-server")]);
        online(&mut hosts, 0, "aso", vec![], vec![]);
        online(
            &mut hosts,
            1,
            "agent-server",
            vec![],
            vec![question("q7", "s1", "none", "2026-11-26T10:00:00Z")],
        );
        let mut answers = Map::new();
        answers.insert("q7?".into(), json!("yes"));
        hosts.list[1].answer("q7", answers).unwrap();
        assert!(hosts.list[0].take_outbox().is_empty());
        let command = hosts.list[1].take_outbox().remove(0);
        assert_eq!(command["type"], "answer_question");
        assert_eq!(command["answers"], json!({"q7?": "yes"}));
        assert!(hosts.list[1].attachment().is_none());
        assert_eq!(hosts.inbox()[0].state, InboxState::Sending);
        let mut answered = question("q7", "s1", "none", "2026-11-26T10:00:00Z");
        answered["state"] = json!("answered");
        let events = hosts.receive(
            1,
            ok(
                command["id"].as_str().unwrap(),
                "answer_question",
                json!({"question": answered, "delivery": "delivered"}),
            ),
        );
        assert_eq!(
            events[1],
            Event::Answered {
                question_id: "q7".into(),
                delivery: "delivered".into()
            }
        );
        assert!(hosts.inbox().is_empty());
    }

    #[test]
    fn a_second_machine_reporting_the_same_host_id_is_rejected() {
        let mut hosts = Hosts::new(vec![machine("aso"), machine("aso-alias")]);
        online(&mut hosts, 0, "aso", vec![], vec![]);
        hosts.list[1].connected();
        let (id, _) = sent(&mut hosts.list[1]).remove(0);
        let events = hosts.receive(1, ok(&id, "hello", json!({"version": 1, "hostId": "aso"})));
        assert_eq!(
            events,
            [Event::Rejected(
                "host id aso is already connected as aso".into()
            )]
        );
        assert!(matches!(hosts.list[1].status, Status::Offline(_)));
        assert!(
            hosts.list[1].take_outbox().is_empty(),
            "no lists after a rejection"
        );
    }

    #[test]
    fn an_unsupported_protocol_version_is_refused() {
        let mut host = Host::new(machine("aso"));
        host.connected();
        let (id, _) = sent(&mut host).remove(0);
        let events = host.receive(ok(&id, "hello", json!({"version": 2, "hostId": "aso"})));
        assert_eq!(
            events,
            [Event::Rejected(
                "protocol version 2 (pi-desktop speaks 1)".into()
            )]
        );
    }
}
