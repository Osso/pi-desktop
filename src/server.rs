//! The client side of the `pi server` hub protocol (docs/pi-server-design.md
//! §4 and §7). pi-desktop has one hub connection per account; [`Hosts`]
//! holds each one's status and the machines its hub reports (`list_machines`,
//! `machine_updated`). Each [`Host`] keeps one machine's status, session
//! directory and open questions, wraps the attached session's RPC in
//! `session_rpc` envelopes and unwraps `session_event`s. Commands for a
//! machine carry its `hostId`; events are routed by their `hostId` tag
//! (untagged: the hub's own), responses by their connection-scoped id.
//!
//! Everything here is pure state; `app/hosts.rs` writes
//! [`Hosts::take_outbox`] to the connection and feeds its lines to
//! [`Hosts::receive`].

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Map, Value, json};

pub const PROTOCOL_VERSION: u64 = 1;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// The hub: not connected yet, or the handshake is pending. A machine:
    /// not reported yet, or the hub is unreachable.
    Unknown,
    Online,
    /// The hub connection failed or was lost, or the machine is not linked
    /// to the hub; the text says why.
    Offline(String),
}

/// What a line from the hub means for the view.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The hub's handshake succeeded.
    HubOnline,
    /// The hub refused the handshake; drop the connection.
    Rejected(String),
    /// The hub returned its full machine list.
    MachinesListed,
    /// The hub's state changed.
    Changed,
    /// A hub command failed; the text is for a notice.
    Failed(String),
    /// Something on machine `.0` (an index into [`Hosts::list`]).
    Host(usize, HostEvent),
}

/// What changed on one machine.
#[derive(Clone, Debug, PartialEq)]
pub enum HostEvent {
    /// The machine is linked to the hub (again).
    Online,
    /// The machine's link to the hub is gone; `attached` was open there.
    Offline { attached: Option<String> },
    /// An RPC event or response of the attached session, unwrapped.
    Rpc(Value),
    /// The response to a command of a session left before it answered.
    LeftRpc(Value),
    /// Sessions or questions changed.
    Changed,
    Attached {
        session_id: String,
        read_only: bool,
        /// The snapshot's `pending_dialogs`: the `extension_ui_request`
        /// frames of the dialogs open when the client attached.
        dialogs: Vec<Value>,
        /// The snapshot's `get_messages` data, including tool start times.
        history: Value,
        /// The snapshot's `get_agents` data, null if omitted.
        agents: Value,
    },
    /// The attached session's worker stopped or the session went away.
    AttachmentEnded { session_id: String },
    /// `start_session` (new or resume) succeeded.
    Started { session_id: String },
    /// `start_session` (new or resume) failed; the text is for the New
    /// session page or a notice.
    StartFailed(String),
    Answered {
        question_id: String,
        delivery: String,
    },
    /// `list_directory` of `path` answered: its subdirectories' names, none
    /// when it failed (a partly typed path does not exist).
    Listed { path: String, dirs: Vec<String> },
    /// A `move_session` dry run passed every check: the plan to confirm.
    MovePlanned(Box<SessionMove>),
    /// `move_session` moved the session off this machine.
    Moved(Box<SessionMove>),
    /// `unarchive_session` restored the session: it is listed again;
    /// `open` asks to open it.
    Unarchived { session_id: String, open: bool },
    /// A command failed; the text is for a notice.
    Failed(String),
}

/// The attached session on one machine.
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
    ListMachines,
    ListSessions,
    ListQuestions,
    Start {
        resume: Option<String>,
        open: bool,
    },
    Stop,
    /// `delete_session` or `archive_session` (`verb`): the session leaves the list.
    Remove {
        session_id: String,
        verb: &'static str,
    },
    Rename {
        session_id: String,
    },
    ListArchived,
    /// `unarchive_session`; `open` opens the session once restored.
    Unarchive {
        session_id: String,
        open: bool,
    },
    Attach {
        session_id: String,
        observe: bool,
        attempt: u64,
    },
    Detach,
    Rpc {
        session_id: String,
        visit: u64,
        attempt: RpcAttempt,
        /// The inner command, resent once when the hub lost the attachment.
        command: Value,
    },
    Answer {
        question_id: String,
    },
    ListDirectory {
        path: String,
    },
    /// `move_session` to machine `to`; `dry_run` asks for the plan only.
    Move {
        session_id: String,
        to: String,
        dry_run: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RpcAttempt {
    Initial,
    Retry,
    /// A new snapshot issues its own refresh; do not replay this read.
    AttachRead(u64),
    /// Consume the receipt without retrying a transcript the user left.
    LeftChild,
}

/// The inner response of a left session's command; a hub failure becomes a
/// failed response with the command's id. It is never retried there.
fn left_rpc_response(pending: Pending, message: Value) -> Value {
    let Pending::Rpc { command, .. } = &pending else {
        return Value::Null;
    };
    let (id, kind) = (command["id"].clone(), command["type"].clone());
    match pending.response_data(message) {
        Ok(mut data) => data["response"].take(),
        Err(error) => json!({"type": "response", "id": id, "command": kind,
            "success": false, "error": error_text(&error)}),
    }
}

impl Pending {
    /// Reject incomplete replies before dispatching them to the view.
    fn response_data(&self, mut message: Value) -> Result<Value, Value> {
        if message["success"] != true {
            return Err(message["error"].take());
        }
        let data = message["data"].take();
        let field = match self {
            Self::Rpc { .. } if !data["response"].is_object() => {
                return Err(json!("session_rpc returned no response object"));
            }
            Self::ListMachines => "machines",
            Self::ListSessions | Self::ListArchived => "sessions",
            Self::ListQuestions => "questions",
            _ => return Ok(data),
        };
        if data[field].is_array() {
            Ok(data)
        } else {
            Err(Value::String(format!(
                "Inventory response has no {field} array"
            )))
        }
    }
}

#[derive(Debug)]
pub struct Host {
    pub host_id: String,
    /// The account (hub connection) that reports this machine: an index
    /// into [`Hosts::accounts`]; 0 is the user's own.
    pub account: usize,
    /// The name shown: the host id, and for another account its user.
    pub label: String,
    /// From `list_machines` / `machine_updated`; Unknown while the hub is
    /// unreachable.
    pub status: Status,
    /// This computer: files under a session's cwd are readable here.
    pub local: bool,
    /// The machine's home directory, from `list_machines` /
    /// `machine_updated`; None from a pi server too old to report it.
    pub home: Option<String>,
    /// Unix seconds, from the hub.
    pub last_seen_at: Option<i64>,
    /// CPU and memory use, whole percents, from `list_machines` /
    /// `machine_updated` while online; None offline or from an older pi.
    pub load: Option<Load>,
    /// The last known sessions; kept while offline.
    pub sessions: Vec<SessionSummary>,
    /// The archived sessions of the last `list_archived_sessions`.
    pub archived: Vec<SessionSummary>,
    /// Open questions by id; kept while offline.
    pub questions: BTreeMap<String, QuestionSummary>,
    /// Questions with an `answer_question` in flight.
    answering: HashSet<String>,
    attached: Option<Attachment>,
    /// The session an attach is pending for, and its early events.
    attaching: Option<(String, Vec<Value>)>,
    /// A session can be left and reopened before its first attach answers.
    attach_attempt: u64,
    /// Do not replace a snapshot with one from an earlier attach request.
    last_applied_attach: u64,
    /// An explicit open starts a visit; automatic reattachment continues it.
    visit: u64,
    /// RPC commands waiting for the session's attachment (it is opening,
    /// or the hub lost it, e.g. when it restarted): sent once attached, so
    /// a prompt typed meanwhile is not lost.
    outbox: Vec<(String, Value, RpcAttempt)>,
    sessions_revision: Option<u64>,
    questions_revision: Option<u64>,
    /// Numbers inner RPC commands that come without an id.
    next_rpc: u64,
    /// Commands for this machine; [`Hosts`] sends them tagged with `hostId`.
    requests: Vec<(Value, Pending)>,
}

impl Host {
    pub(crate) fn new(host_id: String, local: bool) -> Self {
        Self {
            label: host_id.clone(),
            host_id,
            account: 0,
            status: Status::Unknown,
            local,
            home: None,
            last_seen_at: None,
            load: None,
            sessions: Vec::new(),
            archived: Vec::new(),
            questions: BTreeMap::new(),
            answering: HashSet::new(),
            attached: None,
            attaching: None,
            attach_attempt: 0,
            last_applied_attach: 0,
            visit: 0,
            outbox: Vec::new(),
            sessions_revision: None,
            questions_revision: None,
            next_rpc: 0,
            requests: Vec::new(),
        }
    }

    /// Forget what belonged to the link; sessions and questions stay as
    /// last known. Returns the session that was attached.
    fn reset_link(&mut self) -> Option<String> {
        self.answering.clear();
        self.requests.clear();
        self.sessions_revision = None;
        self.questions_revision = None;
        let attached = self.attached.take().map(|a| a.session_id);
        // The app attaches it (or the one still opening) again once back
        // online; commands sent meanwhile wait in the outbox.
        let open = attached.clone().or(self.attaching.take().map(|(id, _)| id));
        self.attaching = open.map(|id| (id, Vec::new()));
        attached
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

    fn request(&mut self, command: Value, pending: Pending) {
        self.requests.push((command, pending));
    }

    fn request_sessions(&mut self) {
        self.request(
            json!({"type": "list_sessions", "includeEnded": true}),
            Pending::ListSessions,
        );
    }

    fn inbox_questions(&self) -> impl Iterator<Item = &QuestionSummary> {
        self.questions.values().filter(|q| q.is_for_user())
    }

    fn request_questions(&mut self) {
        self.request(json!({"type": "list_questions"}), Pending::ListQuestions);
    }

    fn require_online(&self) -> Result<(), String> {
        match &self.status {
            Status::Online => Ok(()),
            Status::Unknown => Err(format!("{} is not connected yet", self.host_id)),
            Status::Offline(reason) => Err(format!("{} is offline: {reason}", self.host_id)),
        }
    }

    /// Start a worker: a new session in `cwd`, or resume `resume`.
    fn start_session(&mut self, cwd: &str, resume: Option<&str>) -> Result<(), String> {
        self.require_online()?;
        let mut command = json!({"type": "start_session", "cwd": cwd});
        if let Some(session_id) = resume {
            command["resumeSessionId"] = json!(session_id);
        }
        self.request(
            command,
            Pending::Start {
                resume: resume.map(str::to_owned),
                open: true,
            },
        );
        Ok(())
    }

    /// Stop a server worker (not a turn abort).
    fn stop_session(&mut self, session_id: &str) -> Result<(), String> {
        self.require_online()?;
        let runtime = self
            .session(session_id)
            .and_then(SessionSummary::server_runtime_id)
            .ok_or_else(|| "This session has no running server worker".to_owned())?;
        self.request(
            json!({"type": "stop_session", "sessionId": session_id, "runtimeInstanceId": runtime}),
            Pending::Stop,
        );
        Ok(())
    }

    /// Delete (`delete_session`) or archive (`archive_session`) an ended
    /// session, as `pi -r` does.
    fn remove_session(&mut self, command: &str, session_id: &str) -> Result<(), String> {
        self.require_online()?;
        let session = self
            .session(session_id)
            .ok_or_else(|| format!("{session_id} is not listed on {}", self.host_id))?;
        let verb = match command {
            "archive_session" => "archive",
            _ => "delete",
        };
        if session.running {
            return Err(format!("Stop the session before you {verb} it"));
        }
        self.request(
            json!({"type": command, "sessionId": session_id}),
            Pending::Remove {
                session_id: session_id.to_owned(),
                verb,
            },
        );
        Ok(())
    }

    /// Name a session; an empty name clears it.
    fn rename_session(&mut self, session_id: &str, name: &str) -> Result<(), String> {
        self.require_online()?;
        if self.session(session_id).is_none() {
            return Err(format!("{session_id} is not listed on {}", self.host_id));
        }
        self.request(
            json!({"type": "rename_session", "sessionId": session_id, "name": name.trim()}),
            Pending::Rename {
                session_id: session_id.to_owned(),
            },
        );
        Ok(())
    }

    /// Ask for the machine's archived sessions.
    fn list_archived(&mut self) -> Result<(), String> {
        self.require_online()?;
        self.request(
            json!({"type": "list_archived_sessions"}),
            Pending::ListArchived,
        );
        Ok(())
    }

    /// Restore an archived session; `open` opens it once restored.
    fn unarchive_session(&mut self, session_id: &str, open: bool) -> Result<(), String> {
        self.require_online()?;
        if !self.archived.iter().any(|s| s.session_id == session_id) {
            return Err(format!("{session_id} is not archived on {}", self.host_id));
        }
        self.request(
            json!({"type": "unarchive_session", "sessionId": session_id}),
            Pending::Unarchive {
                session_id: session_id.to_owned(),
                open,
            },
        );
        Ok(())
    }

    /// Subscribe to `session_id` with control; another attachment ends first.
    fn attach(&mut self, session_id: &str) -> Result<(), String> {
        self.require_online()?;
        // Commands queued for this session (typed while its machine was
        // away) still go out once attached.
        self.end_attachment();
        self.visit += 1;
        self.attaching = Some((session_id.to_owned(), Vec::new()));
        self.request_attach(session_id, false);
        Ok(())
    }

    fn request_attach(&mut self, session_id: &str, observe: bool) {
        self.attach_attempt += 1;
        let mode = if observe { "observe" } else { "control" };
        self.request(
            json!({"type": "attach_session", "sessionId": session_id, "mode": mode}),
            Pending::Attach {
                session_id: session_id.to_owned(),
                observe,
                attempt: self.attach_attempt,
            },
        );
    }

    /// Leave the open session; the worker keeps running. Commands still
    /// queued for it are dropped: they would go out when it is opened again.
    fn detach(&mut self) {
        self.outbox.clear();
        self.end_attachment();
    }

    /// Unsubscribe from the attached session.
    fn end_attachment(&mut self) {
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

    /// The session open here: attached, or being (re)attached.
    pub(crate) fn open_session_id(&self) -> Option<&str> {
        match (&self.attached, &self.attaching) {
            (Some(attached), _) => Some(&attached.session_id),
            (None, Some((session_id, _))) => Some(session_id),
            (None, None) => None,
        }
    }

    /// Wrap an RPC command for the attached session. Commands without an id
    /// get one, so their response can be matched.
    fn session_rpc(&mut self, command: Value) -> Result<(), String> {
        self.send_rpc(command, RpcAttempt::Initial)
    }

    fn send_rpc(&mut self, mut command: Value, attempt: RpcAttempt) -> Result<(), String> {
        let Some(attached) = self.attached.as_ref() else {
            return match &self.attaching {
                // The new snapshot schedules its own reads for the current selection.
                Some(_) if matches!(attempt, RpcAttempt::AttachRead(_)) => Ok(()),
                Some((session_id, _)) => {
                    self.outbox.push((session_id.clone(), command, attempt));
                    Ok(())
                }
                None => Err("No session is open".to_owned()),
            };
        };
        if command.get("id").is_none() {
            self.next_rpc += 1;
            command["id"] = json!(format!("rpc-{}", self.next_rpc));
        }
        let envelope = json!({
            "type": "session_rpc",
            "sessionId": attached.session_id,
            "runtimeInstanceId": attached.runtime_instance_id,
            "command": command,
        });
        let pending = Pending::Rpc {
            session_id: attached.session_id.clone(),
            visit: self.visit,
            attempt,
            command,
        };
        self.request(envelope, pending);
        Ok(())
    }

    /// Answer an inbox question at its origin machine.
    fn answer(&mut self, question_id: &str, answers: Map<String, Value>) -> Result<(), String> {
        self.require_online()?;
        if !self.questions.contains_key(question_id) {
            return Err("The question is no longer open".to_owned());
        }
        if !self.answering.insert(question_id.to_owned()) {
            return Err("An answer is already being sent for this question".to_owned());
        }
        self.request(
            json!({"type": "answer_question", "questionId": question_id, "answers": answers}),
            Pending::Answer {
                question_id: question_id.to_owned(),
            },
        );
        Ok(())
    }

    /// List one level of directory `path` (absolute) on this machine.
    fn list_directory(&mut self, path: &str) -> Result<(), String> {
        self.require_online()?;
        self.request(
            json!({"type": "list_directory", "path": path}),
            Pending::ListDirectory {
                path: path.to_owned(),
            },
        );
        Ok(())
    }

    /// Move a session to machine `to` through the hub; `dry_run` returns the
    /// plan (size, folder action) without changing anything.
    fn move_session(&mut self, session_id: &str, to: &str, dry_run: bool) -> Result<(), String> {
        self.require_online()?;
        if self.session(session_id).is_none() {
            return Err(format!("{session_id} is not listed on {}", self.host_id));
        }
        self.request(
            json!({"type": "move_session", "sessionId": session_id, "toHostId": to, "dryRun": dry_run}),
            Pending::Move {
                session_id: session_id.to_owned(),
                to: to.to_owned(),
                dry_run,
            },
        );
        Ok(())
    }

    /// Apply an event the hub tagged with this machine.
    fn receive(&mut self, message: Value) -> Vec<HostEvent> {
        match message["type"].as_str() {
            Some("session_event") => self.on_session_event(message),
            Some("session_updated") => self.on_session_updated(&message),
            Some("session_removed") => self.on_session_removed(&message),
            Some("question_updated") => self.on_question_updated(&message),
            Some("resync_required") => self.on_resync(&message),
            other => {
                log::warn!("{}: unknown message type {other:?}", self.host_id);
                Vec::new()
            }
        }
    }

    fn on_data(&mut self, pending: Pending, data: &mut Value) -> Vec<HostEvent> {
        match pending {
            Pending::ListSessions => {
                self.sessions_revision = data["revision"].as_u64();
                self.sessions = parse_list(&data["sessions"], SessionSummary::from_value);
                let mut events = vec![HostEvent::Changed];
                events.extend(self.check_attachment());
                events
            }
            Pending::ListQuestions => {
                self.questions_revision = data["revision"].as_u64();
                self.questions =
                    parse_questions(data["questions"].as_array().into_iter().flatten());
                vec![HostEvent::Changed]
            }
            Pending::Start { open, .. } => self.on_start_reply(data, open),
            Pending::Stop => {
                let mut events = vec![HostEvent::Changed];
                if let Some(session) = SessionSummary::from_value(&data["session"]) {
                    self.upsert_session(session, SessionIdSource::Listed);
                    events.extend(self.check_attachment());
                }
                events
            }
            Pending::Remove { session_id, .. } => {
                self.sessions.retain(|s| s.session_id != session_id);
                vec![HostEvent::Changed]
            }
            Pending::Rename { session_id } => {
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
            Pending::ListArchived => {
                self.archived = parse_list(&data["sessions"], SessionSummary::from_value);
                vec![HostEvent::Changed]
            }
            Pending::Unarchive { session_id, open } => {
                self.archived.retain(|s| s.session_id != session_id);
                if let Some(session) = SessionSummary::from_value(&data["session"]) {
                    self.upsert_session(session, SessionIdSource::Listed);
                }
                vec![
                    HostEvent::Changed,
                    HostEvent::Unarchived { session_id, open },
                ]
            }
            Pending::Attach {
                session_id,
                attempt,
                ..
            } => self.on_attached(session_id, attempt, data),
            Pending::Rpc { .. } => vec![HostEvent::Rpc(data["response"].take())],
            Pending::Answer { question_id } => self.on_answer_reply(question_id, data),
            Pending::ListDirectory { path } => vec![HostEvent::Listed {
                path,
                dirs: subdirectories(&data["entries"]),
            }],
            Pending::Move {
                session_id,
                dry_run,
                ..
            } => self.on_move_reply(&session_id, dry_run, data),
            Pending::Detach | Pending::Hello | Pending::ListMachines => Vec::new(),
        }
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
            log::warn!("resume of the previous session answered without a session");
            return Vec::new();
        };
        let started = open.then(|| HostEvent::Started {
            session_id: session.session_id.clone(),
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

    fn on_failure(&mut self, pending: Pending, error: &Value) -> Vec<HostEvent> {
        let code = error["code"].as_str().unwrap_or_default();
        let text = error_text(error);
        let machine = self.host_id.clone();
        match pending {
            Pending::Attach {
                session_id,
                observe,
                attempt,
            } => self.on_attach_failure(session_id, observe, attempt, code, &text),
            Pending::Rpc {
                session_id,
                command,
                attempt,
                ..
            } => self.on_rpc_failure(session_id, command, attempt, code, text),
            Pending::Answer { question_id } => {
                self.answering.remove(&question_id);
                if matches!(code, "already_resolved" | "not_found") {
                    self.questions.remove(&question_id);
                }
                vec![
                    HostEvent::Changed,
                    HostEvent::Failed(format!("The answer was not taken by {machine}: {text}")),
                ]
            }
            Pending::Start { open: false, .. } => {
                log::warn!("Could not resume the previous session on {machine}: {text}");
                Vec::new()
            }
            Pending::Start { .. } => vec![HostEvent::StartFailed(format!(
                "Could not start a session on {machine}: {text}"
            ))],
            Pending::Stop => vec![HostEvent::Failed(format!(
                "Could not stop the session on {machine}: {text}"
            ))],
            Pending::Remove { verb, .. } => vec![HostEvent::Failed(format!(
                "Could not {verb} the session on {machine}: {text}"
            ))],
            Pending::Rename { .. } => vec![HostEvent::Failed(format!(
                "Could not rename the session on {machine}: {text}"
            ))],
            Pending::ListArchived => vec![HostEvent::Failed(format!(
                "Could not list the archived sessions of {machine}: {text}"
            ))],
            Pending::Unarchive { .. } => vec![HostEvent::Failed(format!(
                "Could not restore the session on {machine}: {text}"
            ))],
            Pending::Move { to, .. } => vec![HostEvent::Failed(format!(
                "Could not move the session from {machine} to {to}: {text}"
            ))],
            Pending::ListDirectory { path } => {
                // Typing passes through paths that do not exist yet.
                if !matches!(code, "not_found" | "not_a_directory") {
                    log::warn!("{machine}: list_directory {path}: {text}");
                }
                vec![HostEvent::Listed {
                    path,
                    dirs: Vec::new(),
                }]
            }
            // Not attached (any more): what the detach was for.
            Pending::Detach if matches!(code, "not_attached" | "stale_runtime") => Vec::new(),
            Pending::ListSessions
            | Pending::ListQuestions
            | Pending::Detach
            | Pending::Hello
            | Pending::ListMachines => vec![HostEvent::Failed(format!("{machine}: {text}"))],
        }
    }

    fn on_attach_failure(
        &mut self,
        session_id: String,
        observe: bool,
        attempt: u64,
        code: &str,
        text: &str,
    ) -> Vec<HostEvent> {
        let wanted = self.attaching.as_ref().map(|(id, _)| id) == Some(&session_id);
        if attempt != self.attach_attempt || !wanted {
            return Vec::new();
        }
        if code == "controller_busy" && !observe {
            self.request_attach(&session_id, true);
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
                Vec::new()
            }
            ("not_attached", RpcAttempt::Initial) => {
                self.reattach();
                self.outbox.push((session_id, command, RpcAttempt::Retry));
                Vec::new()
            }
            _ => vec![HostEvent::Rpc(json!({
                "type": "response",
                "id": command["id"],
                "command": command["type"],
                "success": false,
                "error": text,
            }))],
        }
    }

    fn on_attached(
        &mut self,
        session_id: String,
        attempt: u64,
        data: &mut Value,
    ) -> Vec<HostEvent> {
        let runtime = data["runtimeInstanceId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if self.open_session_id() != Some(session_id.as_str()) {
            // The user moved on while this attach was in flight.
            self.send_detach(&session_id, &runtime);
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
            runtime_instance_id: runtime,
            read_only,
            next_sequence: data["firstSequence"].as_u64().unwrap_or(0),
        });
        let mut events = vec![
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
        ];
        for message in early {
            events.extend(self.on_session_event(message));
        }
        let waiting = std::mem::take(&mut self.outbox);
        for (target, command, attempt) in waiting {
            let attached = self.attached.as_ref().map(|a| a.session_id.as_str());
            if attached == Some(target.as_str())
                && let Err(error) = self.send_rpc(command, attempt)
            {
                log::warn!("{}: queued command not sent: {error}", self.host_id);
            }
        }
        events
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
            if sequence < attached.next_sequence {
                return Vec::new();
            }
            attached.next_sequence = sequence + 1;
        }
        vec![HostEvent::Rpc(message["event"].take())]
    }

    fn on_session_updated(&mut self, message: &Value) -> Vec<HostEvent> {
        let Some(session) = SessionSummary::from_value(&message["session"]) else {
            log::warn!("{}: session_updated without a session id", self.host_id);
            return Vec::new();
        };
        if !accept_revision(&mut self.sessions_revision, message) {
            return Vec::new();
        }
        self.upsert_session(session, SessionIdSource::Listed);
        let mut events = vec![HostEvent::Changed];
        events.extend(self.check_attachment());
        events
    }

    fn on_session_removed(&mut self, message: &Value) -> Vec<HostEvent> {
        let Some(session_id) = message["sessionId"].as_str() else {
            log::warn!("{}: session_removed without a session id", self.host_id);
            return Vec::new();
        };
        if !accept_revision(&mut self.sessions_revision, message) {
            return Vec::new();
        }
        self.sessions.retain(|s| s.session_id != session_id);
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
        self.upsert_question(question);
        vec![HostEvent::Changed]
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
    fn check_attachment(&mut self) -> Vec<HostEvent> {
        let Some(attached) = self.attached.as_ref() else {
            return Vec::new();
        };
        let runtime = self
            .session(&attached.session_id)
            .and_then(SessionSummary::server_runtime_id);
        match runtime {
            Some(runtime) if runtime == attached.runtime_instance_id => Vec::new(),
            Some(_) => {
                self.reattach();
                Vec::new()
            }
            None => {
                let session_id = self.attached.take().expect("checked above").session_id;
                vec![HostEvent::AttachmentEnded { session_id }]
            }
        }
    }

    /// Attach the attached session again (the hub lost the attachment, or
    /// a new worker runs it); commands meanwhile wait in the outbox.
    fn reattach(&mut self) {
        if let Some(attached) = self.attached.take() {
            self.attaching = Some((attached.session_id.clone(), Vec::new()));
            self.request_attach(&attached.session_id, attached.read_only);
        }
    }

    fn upsert_session(&mut self, mut session: SessionSummary, id_source: SessionIdSource) {
        let existing = self.sessions.iter_mut().find(|existing| {
            existing.session_id == session.session_id
                || matches!(
                    (&existing.session_path, &session.session_path),
                    (Some(existing), Some(incoming)) if existing == incoming
                )
        });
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

/// Apply an event's revision: false when it is not newer than the snapshot.
fn accept_revision(current: &mut Option<u64>, message: &Value) -> bool {
    match (message["revision"].as_u64(), *current) {
        (Some(revision), Some(seen)) if revision <= seen => false,
        (Some(revision), _) => {
            *current = Some(revision);
            true
        }
        (None, _) => true,
    }
}

fn parse_host_id(tag: &Value) -> Option<&str> {
    tag.as_str().filter(|id| !id.is_empty())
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

fn parse_questions<'a>(
    entries: impl IntoIterator<Item = &'a Value>,
) -> BTreeMap<String, QuestionSummary> {
    entries
        .into_iter()
        .filter_map(QuestionSummary::from_value)
        .map(|q| (q.id().to_owned(), q))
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

/// Events of machine `ix`.
fn at(ix: usize, events: Vec<HostEvent>) -> Vec<Event> {
    events.into_iter().map(|e| Event::Host(ix, e)).collect()
}

mod accounts;
mod inbox;
mod summary;
pub use accounts::{Account, Hosts, shown_order};
pub use inbox::{IdleSession, InboxState};
#[cfg(test)]
pub use summary::FolderAction;
pub use summary::{Load, QuestionSummary, SessionMove, SessionSummary, SessionTurn};
use summary::{SessionIdSource, short_id};
pub(crate) use summary::{unix_millis_of, unix_seconds_of};

#[cfg(test)]
mod tests;
