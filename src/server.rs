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

use crate::agents::Agent;
use crate::questions::QuestionsRequest;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// A worker of `pi server`: attachable while it runs.
    Server,
    /// A terminal (TUI) session. Running: opens in its TUI; ended: resumed
    /// under the server when opened.
    External,
}

/// The worker's turn state and when it began, in Unix seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionTurn {
    pub busy: bool,
    pub since: i64,
}

impl SessionTurn {
    fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            busy: value["busy"].as_bool()?,
            since: unix_seconds_of(&value["since"])?,
        })
    }
}

/// `SessionSummary` (§4), the fields pi-desktop uses.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionSummary {
    pub session_id: String,
    pub name: Option<String>,
    /// The label to display if the session has no name.
    first_message_line: Option<String>,
    pub cwd: String,
    pub owner: Owner,
    /// `status` is `running` (a worker or a TUI process has it open).
    pub running: bool,
    /// Set while a server worker runs the session.
    pub runtime_instance_id: Option<String>,
    /// Unix milliseconds, retained for newest-first session ordering.
    pub last_active_ms: Option<i64>,
    /// Available on server workers that report turn state.
    pub turn: Option<SessionTurn>,
    pub session_path: Option<String>,
    /// `"<provider>/<modelId>"` of the main thread; absent until the session records one.
    pub model: Option<String>,
    /// The session's active sub-agents; the hub omits `agents` when there are none.
    pub agents: Vec<Agent>,
    /// The configured Supervisor session (Ctrl+0).
    pub supervisor: bool,
}

/// A start reply identifies the worker to attach to. Later updates for the
/// same transcript can carry the transcript's ID instead.
enum SessionIdSource {
    Listed,
    StartReply,
}

impl SessionSummary {
    pub fn from_value(value: &Value) -> Option<Self> {
        let text = |key: &str| {
            let text = value[key].as_str().filter(|text| !text.trim().is_empty());
            text.map(str::to_owned)
        };
        Some(Self {
            session_id: value["sessionId"].as_str()?.to_owned(),
            name: text("name"),
            first_message_line: value["firstMessage"]
                .as_str()
                .map(label_line)
                .filter(|line| !line.is_empty())
                .map(str::to_owned),
            cwd: value["cwd"].as_str().unwrap_or_default().to_owned(),
            owner: match value["owner"].as_str() {
                Some("server") => Owner::Server,
                _ => Owner::External,
            },
            running: value["status"].as_str() == Some("running"),
            runtime_instance_id: value["runtimeInstanceId"].as_str().map(str::to_owned),
            last_active_ms: unix_millis_of(&value["lastActiveAt"]),
            turn: SessionTurn::from_value(&value["turn"]),
            session_path: value["sessionPath"].as_str().map(str::to_owned),
            model: text("model"),
            agents: value["agents"]
                .as_array()
                .map(|agents| agents.iter().filter_map(Agent::from_summary).collect())
                .unwrap_or_default(),
            supervisor: value["supervisor"].as_bool() == Some(true),
        })
    }

    pub fn last_active_seconds(&self) -> Option<i64> {
        self.last_active_ms.map(|ms| ms.div_euclid(1000))
    }

    /// A server worker runs it: it can be attached and stopped.
    pub fn is_live(&self) -> bool {
        self.server_runtime_id().is_some()
    }

    fn server_runtime_id(&self) -> Option<&str> {
        match self.owner {
            Owner::Server => self.runtime_instance_id.as_deref(),
            Owner::External => None,
        }
    }

    /// A TUI process runs it: it cannot be opened here.
    pub fn in_terminal(&self) -> bool {
        self.owner == Owner::External && self.running
    }

    /// The session name, else its first message, else a short form of its id.
    pub fn label(&self) -> String {
        self.name
            .as_deref()
            .map(label_line)
            .or(self.first_message_line.as_deref())
            .map_or_else(|| short_id(&self.session_id), str::to_owned)
    }
}

/// `QuestionSummary` (§4), the fields pi-desktop uses.
#[derive(Clone, Debug, PartialEq)]
pub struct QuestionSummary {
    /// `id` is the question id.
    pub request: QuestionsRequest,
    pub session_id: String,
    pub agent_id: Option<String>,
    /// Unix milliseconds.
    pub created_at_ms: Option<i64>,
    pub state: String,
    pub review: String,
}

impl QuestionSummary {
    pub fn from_value(value: &Value) -> Option<Self> {
        let request = QuestionsRequest::from_fields(
            value["questionId"].as_str()?,
            &value["questions"],
            value["toolCallId"].as_str(),
        )?;
        Some(Self {
            request,
            session_id: value["sessionId"].as_str().unwrap_or_default().to_owned(),
            agent_id: value["agentId"].as_str().map(str::to_owned),
            created_at_ms: unix_millis_of(&value["createdAt"]),
            state: value["state"].as_str().unwrap_or_default().to_owned(),
            review: value["review"].as_str().unwrap_or("none").to_owned(),
        })
    }

    pub fn id(&self) -> &str {
        &self.request.id
    }

    pub fn pending_from_main_session(&self, session_id: &str) -> bool {
        self.session_id == session_id && self.agent_id.is_none() && self.state == "pending"
    }

    /// The inbox shows only questions that reach the user: asked directly
    /// or escalated by the Supervisor, not ones a parent agent or the
    /// Supervisor still reviews (design §6).
    pub fn is_for_user(&self) -> bool {
        self.state == "pending" && matches!(self.review.as_str(), "none" | "escalated")
    }
}

/// Milliseconds since the Unix epoch, from either Pi timestamp format.
pub(crate) fn unix_millis_of(value: &Value) -> Option<i64> {
    match value {
        Value::Number(ms) => ms.as_i64(),
        Value::String(iso) => chrono::DateTime::parse_from_rfc3339(iso)
            .ok()
            .map(|at| at.timestamp_millis()),
        _ => None,
    }
}

pub(crate) fn unix_seconds_of(value: &Value) -> Option<i64> {
    unix_millis_of(value).map(|ms| ms.div_euclid(1000))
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

/// What the target machine does with a moving session's folder (`folder`
/// of `move_session`).
#[derive(Clone, Debug, PartialEq)]
pub enum FolderAction {
    /// The target has the folder.
    Existing,
    /// Not a git repository: the target creates it empty.
    Create,
    /// The target clones `origin` to `repo_path` on `branch`.
    Clone {
        origin: String,
        branch: String,
        repo_path: String,
    },
    /// The target clones (or fetches) the main repository at `repo_path` and
    /// adds the worktree on `branch`.
    Worktree {
        origin: String,
        branch: String,
        repo_path: String,
    },
}

impl FolderAction {
    fn from_value(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        match value["action"].as_str()? {
            "existing" => Some(Self::Existing),
            "create" => Some(Self::Create),
            "clone" => Some(Self::Clone {
                origin: text("origin")?,
                branch: text("branch")?,
                repo_path: text("repoPath")?,
            }),
            "worktree" => Some(Self::Worktree {
                origin: text("origin")?,
                branch: text("branch")?,
                repo_path: text("repoPath")?,
            }),
            _ => None,
        }
    }

    /// One sentence for the confirmation: what `to` does with `cwd`.
    pub fn describe(&self, cwd: &str, to: &str) -> String {
        match self {
            Self::Existing => format!("{to} has the folder {cwd}: the session uses it."),
            Self::Create => format!("{to} has no folder {cwd}: it is created, empty."),
            Self::Clone {
                origin,
                branch,
                repo_path,
            } => format!(
                "{to} has no folder {cwd}: it clones {origin} to {repo_path} and checks out {branch}."
            ),
            Self::Worktree {
                origin,
                branch,
                repo_path,
            } => format!(
                "{to} has no folder {cwd}: it adds the worktree on branch {branch} to {repo_path} (cloned from {origin} when missing)."
            ),
        }
    }
}

/// A `move_session` plan (dry run) or result, the fields pi-desktop uses.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionMove {
    pub session_id: String,
    pub name: Option<String>,
    /// The target machine's host id.
    pub to: String,
    pub cwd: String,
    /// Over pi's full-copy limit: only the history from the latest
    /// compaction moves.
    pub tail: bool,
    pub bytes: u64,
    pub folder: FolderAction,
    /// After the move: what the target did with the folder.
    pub folder_message: Option<String>,
    /// After the move: the machine that keeps the archived copy.
    pub archived_on: Option<String>,
}

impl SessionMove {
    fn from_value(data: &Value) -> Option<Self> {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        Some(Self {
            session_id: text(&data["sessionId"])?,
            name: text(&data["name"]),
            to: text(&data["toHostId"])?,
            cwd: text(&data["cwd"])?,
            tail: data["mode"] == "tail",
            bytes: data["bytes"].as_u64().unwrap_or_default(),
            folder: FolderAction::from_value(&data["folder"])?,
            folder_message: text(&data["folder"]["message"]),
            archived_on: text(&data["archivedOn"]),
        })
    }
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

/// A machine's load: CPU busy over the last 5 seconds and memory in use,
/// in whole percents.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Load {
    pub cpu: u8,
    pub memory: u8,
}

impl Load {
    fn from_value(value: &Value) -> Option<Self> {
        let percent = |key: &str| value[key].as_u64().filter(|n| *n <= 100).map(|n| n as u8);
        Some(Self {
            cpu: percent("cpu")?,
            memory: percent("memory")?,
        })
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

/// One open question in the merged inbox, keyed by `(host_id, question_id)`.
#[derive(Clone, Debug, PartialEq)]
pub struct InboxItem {
    /// Index into [`Hosts::list`].
    pub host: usize,
    pub host_id: String,
    pub question_id: String,
    pub session: String,
    pub agent_id: Option<String>,
    pub title: String,
    pub created_at_ms: Option<i64>,
    pub state: InboxState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InboxState {
    Waiting,
    Escalated,
    /// An answer is in flight.
    Sending,
    /// Last known while the machine is unreachable; not answerable now.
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

/// One account: a hub connection (an SSH destination) and what its hub said.
#[derive(Debug)]
pub struct Account {
    /// The hub's configured name (the SSH destination).
    pub hub: String,
    /// The hub connection.
    pub status: Status,
    /// The hub's own host id, from `hello`: untagged events are its own.
    pub hub_host_id: Option<String>,
    /// Host whose question center owns escalated questions, from `hello`.
    pub question_store_host: Option<String>,
    /// Last `list_questions` error, shown above the inbox.
    pub question_error: Option<String>,
    /// This computer's hostname: the machine with this host id is local.
    /// Empty for another user's account, which has no local machine.
    hostname: String,
    /// Outer command ids: the machine they were for (None: the hub's own
    /// commands) and what they were for.
    pending: HashMap<String, (Option<usize>, Pending)>,
    outbox: Vec<Value>,
}

impl Account {
    fn new(hub: &str, hostname: &str) -> Self {
        Self {
            hub: hub.to_owned(),
            status: Status::Unknown,
            hub_host_id: None,
            question_store_host: None,
            question_error: None,
            hostname: hostname.to_owned(),
            pending: HashMap::new(),
            outbox: Vec::new(),
        }
    }

    pub fn is_online(&self) -> bool {
        self.status == Status::Online
    }

    /// The user part of the destination (`allison@agent-server` → `allison`).
    fn user(&self) -> &str {
        self.hub.split_once('@').map_or(&self.hub, |(user, _)| user)
    }
}

/// The accounts and the machines their hubs report. Machines are never
/// removed, so their indices stay valid; each hub lists itself first. A
/// machine belongs to one account: equal host ids of two accounts are two
/// machines, and commands go through their own account's connection.
#[derive(Debug)]
pub struct Hosts {
    /// Account 0 is the user's own; others are added with [`Hosts::add_account`].
    pub accounts: Vec<Account>,
    pub list: Vec<Host>,
    next_id: u64,
}

/// Machine indices in display order: this computer first, then by account,
/// then hub order.
pub fn shown_order(hosts: &[Host]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..hosts.len()).collect();
    order.sort_by_key(|&ix| (!hosts[ix].local, hosts[ix].account));
    order
}

impl Hosts {
    /// The user's own account, reached through `hub`.
    pub fn new(hub: &str, hostname: &str) -> Self {
        Self {
            accounts: vec![Account::new(hub, hostname)],
            list: Vec::new(),
            next_id: 0,
        }
    }

    /// Another user's account: none of its machines is this computer.
    pub fn add_account(&mut self, hub: &str) -> usize {
        self.accounts.push(Account::new(hub, ""));
        self.accounts.len() - 1
    }

    /// The account of machine `ix`.
    pub fn account_of(&self, ix: usize) -> &Account {
        &self.accounts[self.list[ix].account]
    }

    /// Whether machine `ix` is its account's hub.
    pub fn is_hub(&self, ix: usize) -> bool {
        self.account_of(ix).hub_host_id.as_deref() == Some(self.list[ix].host_id.as_str())
    }

    /// Account `account`'s hub connection is up: say hello.
    pub fn connected(&mut self, account: usize) {
        let acc = &mut self.accounts[account];
        acc.pending.clear();
        acc.outbox.clear();
        acc.status = Status::Unknown;
        self.request(
            account,
            None,
            json!({"type": "hello", "version": PROTOCOL_VERSION}),
            Pending::Hello,
        );
    }

    /// Account `account`'s hub connection ended: its machines are
    /// unreachable, with their sessions and questions as last known.
    /// Returns the machine and session that were attached.
    pub fn disconnected(&mut self, account: usize, reason: String) -> Option<(usize, String)> {
        let acc = &mut self.accounts[account];
        acc.pending.clear();
        acc.outbox.clear();
        acc.status = Status::Offline(reason);
        let mut lost = None;
        for (ix, host) in self.list.iter_mut().enumerate() {
            if host.account != account {
                continue;
            }
            if let Some(session_id) = host.reset_link() {
                lost = Some((ix, session_id));
            }
            host.status = Status::Unknown;
        }
        lost
    }

    /// The RPC command types sent and not yet answered, sorted.
    #[cfg(test)]
    pub fn unanswered_rpc_types(&self) -> Vec<String> {
        let mut types: Vec<String> = (self.accounts.iter())
            .flat_map(|acc| acc.pending.values())
            .filter_map(|(_, pending)| match pending {
                Pending::Rpc { command, .. } => command["type"].as_str().map(str::to_owned),
                _ => None,
            })
            .collect();
        types.sort();
        types
    }

    /// Commands to write to account `account`'s hub, in order.
    pub fn take_outbox(&mut self, account: usize) -> Vec<Value> {
        std::mem::take(&mut self.accounts[account].outbox)
    }

    fn request(
        &mut self,
        account: usize,
        host: Option<usize>,
        mut command: Value,
        pending: Pending,
    ) {
        self.next_id += 1;
        let id = format!("c{}", self.next_id);
        command["id"] = json!(id);
        if let Some(ix) = host {
            command["hostId"] = json!(self.list[ix].host_id);
        }
        let acc = &mut self.accounts[account];
        acc.pending.insert(id, (host, pending));
        acc.outbox.push(command);
    }

    /// Move machine `ix`'s queued commands to its hub's outbox.
    fn drain(&mut self, ix: usize) {
        let account = self.list[ix].account;
        for (command, pending) in std::mem::take(&mut self.list[ix].requests) {
            self.request(account, Some(ix), command, pending);
        }
    }

    /// Whether account `account`'s hub is connected, else why not.
    pub fn require_hub(&self, account: usize) -> Result<(), String> {
        let acc = &self.accounts[account];
        match &acc.status {
            Status::Online => Ok(()),
            Status::Unknown => Err(format!("Not connected to the hub {} yet", acc.hub)),
            Status::Offline(reason) => Err(format!("The hub {} is unreachable: {reason}", acc.hub)),
        }
    }

    /// Run a command of machine `ix` and queue what it sends.
    fn on_host<T>(
        &mut self,
        ix: usize,
        command: impl FnOnce(&mut Host) -> Result<T, String>,
    ) -> Result<T, String> {
        self.require_hub(self.list[ix].account)?;
        let result = command(&mut self.list[ix]);
        self.drain(ix);
        result
    }

    /// Leaving the selection does not cancel the worker start. Its reply still updates inventory.
    pub fn leave_pending_resumes(&mut self) {
        for account in &mut self.accounts {
            for (_, pending) in account.pending.values_mut() {
                if let Pending::Start {
                    resume: Some(_),
                    open,
                } = pending
                {
                    *open = false;
                }
            }
        }
    }

    pub fn start_session(
        &mut self,
        ix: usize,
        cwd: &str,
        resume: Option<&str>,
    ) -> Result<(), String> {
        if let Some(id) = resume {
            let host = &self.list[ix];
            self.require_hub(host.account)?;
            host.require_online()?;
            for (target, pending) in self.accounts[host.account].pending.values_mut() {
                if *target == Some(ix)
                    && let Pending::Start {
                        resume: Some(session),
                        open,
                    } = pending
                    && session == id
                {
                    *open = true;
                    return Ok(());
                }
            }
        } else {
            self.leave_pending_resumes();
        }
        self.on_host(ix, |host| host.start_session(cwd, resume))
    }

    pub fn stop_session(&mut self, ix: usize, session_id: &str) -> Result<(), String> {
        self.on_host(ix, |host| host.stop_session(session_id))
    }

    pub fn delete_session(&mut self, ix: usize, session_id: &str) -> Result<(), String> {
        self.on_host(ix, |host| host.remove_session("delete_session", session_id))
    }

    pub fn archive_session(&mut self, ix: usize, session_id: &str) -> Result<(), String> {
        self.on_host(ix, |host| {
            host.remove_session("archive_session", session_id)
        })
    }

    pub fn rename_session(
        &mut self,
        ix: usize,
        session_id: &str,
        name: &str,
    ) -> Result<(), String> {
        self.on_host(ix, |host| host.rename_session(session_id, name))
    }

    /// Ask every online machine for its archived sessions.
    pub fn list_archived_sessions(&mut self) -> Result<(), String> {
        // An error only when no hub is connected: the others still list theirs.
        if !self.accounts.iter().any(Account::is_online) {
            self.require_hub(0)?;
        }
        for ix in 0..self.list.len() {
            if self.list[ix].is_online() && self.account_of(ix).is_online() {
                self.on_host(ix, Host::list_archived)?;
            }
        }
        Ok(())
    }

    /// Restore archived session `session_id` of machine `ix`; `open` opens
    /// it once restored ([`HostEvent::Unarchived`]).
    pub fn unarchive_session(
        &mut self,
        ix: usize,
        session_id: &str,
        open: bool,
    ) -> Result<(), String> {
        self.on_host(ix, |host| host.unarchive_session(session_id, open))
    }

    pub fn attach(&mut self, ix: usize, session_id: &str) -> Result<(), String> {
        self.on_host(ix, |host| host.attach(session_id))
    }

    pub fn detach(&mut self, ix: usize) {
        self.list[ix].detach();
        self.drain(ix);
    }

    pub fn leave_child_read(&mut self, ix: usize, request_id: &str) {
        let host = &mut self.list[ix];
        let matches_read = |command: &Value| {
            command["type"] == "get_agent_messages" && command["id"].as_str() == Some(request_id)
        };
        host.outbox.retain(|(_, command, _)| !matches_read(command));
        for (target, pending) in self.accounts[host.account].pending.values_mut() {
            if *target == Some(ix)
                && let Pending::Rpc {
                    command, attempt, ..
                } = pending
                && matches_read(command)
            {
                *attempt = RpcAttempt::LeftChild;
            }
        }
    }

    pub fn retry_child_read(&mut self, ix: usize, command: Value) -> Result<(), String> {
        self.on_host(ix, |host| host.send_rpc(command, RpcAttempt::Retry))
    }

    pub fn attach_read(&mut self, ix: usize, command: Value) -> Result<(), String> {
        self.on_host(ix, |host| {
            host.send_rpc(command, RpcAttempt::AttachRead(host.last_applied_attach))
        })
    }

    pub fn session_rpc(&mut self, ix: usize, command: Value) -> Result<(), String> {
        self.on_host(ix, |host| host.session_rpc(command))
    }

    pub fn answer(
        &mut self,
        ix: usize,
        question_id: &str,
        answers: Map<String, Value>,
    ) -> Result<(), String> {
        self.on_host(ix, |host| host.answer(question_id, answers))
    }

    pub fn list_directory(&mut self, ix: usize, path: &str) -> Result<(), String> {
        self.on_host(ix, |host| host.list_directory(path))
    }

    pub fn move_session(
        &mut self,
        ix: usize,
        session_id: &str,
        to: &str,
        dry_run: bool,
    ) -> Result<(), String> {
        self.on_host(ix, |host| host.move_session(session_id, to, dry_run))
    }

    /// Account `account`'s machine with `host_id`, added when its hub
    /// reports a new one.
    fn host_index(&mut self, account: usize, host_id: &str) -> usize {
        let found = (self.list.iter()).position(|h| h.account == account && h.host_id == host_id);
        if let Some(ix) = found {
            return ix;
        }
        let acc = &self.accounts[account];
        let local =
            !acc.hostname.is_empty() && crate::hub::is_this_computer(host_id, &acc.hostname);
        let mut host = Host::new(host_id.to_owned(), local);
        host.account = account;
        if account != 0 {
            host.label = format!("{host_id} ({})", acc.user());
        }
        self.list.push(host);
        self.list.len() - 1
    }

    /// The machine an event or list entry of account `account` belongs to:
    /// its `hostId` tag, else the hub itself.
    fn route(&mut self, account: usize, value: &Value) -> Option<usize> {
        let acc = &self.accounts[account];
        if let Some(tag) = value.get("hostId") {
            let Some(host_id) = parse_host_id(tag) else {
                log::warn!("{}: invalid hostId in hub message", acc.hub);
                return None;
            };
            return Some(self.host_index(account, host_id));
        }
        let Some(hub_id) = acc.hub_host_id.clone() else {
            log::warn!("{}: untagged hub message before hello", acc.hub);
            return None;
        };
        Some(self.host_index(account, &hub_id))
    }

    /// Apply one line from account `account`'s hub.
    pub fn receive(&mut self, account: usize, message: Value) -> Vec<Event> {
        match message["type"].as_str() {
            Some("response") => self.on_response(account, message),
            Some("machine_updated") => {
                let mut events = self.apply_machine(account, &message["machine"]);
                events.push(Event::Changed);
                events
            }
            _ => match self.route(account, &message) {
                Some(ix) => {
                    let events = self.list[ix].receive(message);
                    self.drain(ix);
                    at(ix, events)
                }
                None => Vec::new(),
            },
        }
    }

    fn on_response(&mut self, account: usize, message: Value) -> Vec<Event> {
        let id = message["id"].as_str().unwrap_or_default();
        let acc = &mut self.accounts[account];
        let Some((host, pending)) = acc.pending.remove(id) else {
            log::warn!("{}: response to unknown id {id:?}", acc.hub);
            return Vec::new();
        };
        if let (
            Some(ix),
            Pending::Rpc {
                session_id,
                visit,
                attempt,
                ..
            },
        ) = (host, &pending)
        {
            let machine = &self.list[ix];
            if *attempt == RpcAttempt::LeftChild
                || matches!(attempt, RpcAttempt::AttachRead(n) if *n != machine.last_applied_attach)
            {
                return Vec::new();
            }
            if machine.visit != *visit || machine.open_session_id() != Some(session_id.as_str()) {
                return at(
                    ix,
                    vec![HostEvent::LeftRpc(left_rpc_response(pending, message))],
                );
            }
        }
        let result = pending.response_data(message);
        match host {
            Some(ix) => {
                let events = match result {
                    Ok(mut data) => self.list[ix].on_data(pending, &mut data),
                    Err(error) => self.list[ix].on_failure(pending, &error),
                };
                self.drain(ix);
                at(ix, events)
            }
            None => match result {
                Ok(data) => self.on_hub_data(account, pending, &data),
                Err(error) => self.on_hub_failure(account, pending, &error),
            },
        }
    }

    fn on_hub_data(&mut self, account: usize, pending: Pending, data: &Value) -> Vec<Event> {
        match pending {
            Pending::Hello => self.on_hello(account, data),
            Pending::ListMachines => {
                let mut events = Vec::new();
                for machine in data["machines"].as_array().into_iter().flatten() {
                    events.extend(self.apply_machine(account, machine));
                }
                events.push(Event::MachinesListed);
                events
            }
            Pending::ListSessions => {
                let mut events = Vec::new();
                for (ix, sessions) in self.group_by_host(account, &data["sessions"]) {
                    let host = &mut self.list[ix];
                    host.sessions = sessions
                        .into_iter()
                        .filter_map(SessionSummary::from_value)
                        .collect();
                    host.sessions_revision = None;
                    events.push(Event::Host(ix, HostEvent::Changed));
                }
                events
            }
            Pending::ListQuestions => {
                self.accounts[account].question_error = None;
                for (ix, questions) in self.group_by_host(account, &data["questions"]) {
                    let host = &mut self.list[ix];
                    host.questions = parse_questions(questions);
                    host.questions_revision = None;
                }
                vec![Event::Changed]
            }
            other => {
                let hub = &self.accounts[account].hub;
                log::warn!("{hub}: hub response for a machine command {other:?}");
                Vec::new()
            }
        }
    }

    fn on_hub_failure(&mut self, account: usize, pending: Pending, error: &Value) -> Vec<Event> {
        let text = error_text(error);
        let acc = &mut self.accounts[account];
        match pending {
            Pending::Hello => {
                let reason = format!("hello refused: {text}");
                acc.status = Status::Offline(reason.clone());
                vec![Event::Rejected(reason)]
            }
            Pending::ListQuestions => {
                acc.question_error = Some(text);
                vec![Event::Changed]
            }
            _ => vec![Event::Failed(format!("{}: {text}", acc.hub))],
        }
    }

    /// A merged snapshot's entries by machine: every known machine of
    /// account `account` gets its list (empty when the hub has none for
    /// it), so the snapshot replaces what was cached. Other accounts'
    /// machines are not in it.
    fn group_by_host<'a>(
        &mut self,
        account: usize,
        entries: &'a Value,
    ) -> Vec<(usize, Vec<&'a Value>)> {
        let mut groups = Vec::new();
        for entry in entries.as_array().into_iter().flatten() {
            let Some(ix) = self.route(account, entry) else {
                continue;
            };
            if groups.len() <= ix {
                groups.resize(ix + 1, Vec::new());
            }
            groups[ix].push(entry);
        }
        groups.resize(self.list.len(), Vec::new());
        let list = &self.list;
        (groups.into_iter().enumerate())
            .filter(|(ix, _)| list[*ix].account == account)
            .collect()
    }

    fn on_hello(&mut self, account: usize, data: &Value) -> Vec<Event> {
        let acc = &mut self.accounts[account];
        if data["version"].as_u64() != Some(PROTOCOL_VERSION) {
            let reason = format!(
                "protocol version {} (pi-desktop speaks {PROTOCOL_VERSION})",
                data["version"]
            );
            acc.status = Status::Offline(reason.clone());
            return vec![Event::Rejected(reason)];
        }
        let Some(host_id) = parse_host_id(&data["hostId"]) else {
            let reason = "hello without a hostId".to_owned();
            acc.status = Status::Offline(reason.clone());
            return vec![Event::Rejected(reason)];
        };
        acc.hub_host_id = Some(host_id.to_owned());
        acc.question_store_host = data["questionStoreHost"].as_str().map(str::to_owned);
        acc.question_error = None;
        acc.status = Status::Online;
        // Machines first: the merged lists name them.
        self.request(
            account,
            None,
            json!({"type": "list_machines"}),
            Pending::ListMachines,
        );
        self.request(
            account,
            None,
            json!({"type": "list_sessions", "includeEnded": true}),
            Pending::ListSessions,
        );
        self.request(
            account,
            None,
            json!({"type": "list_questions"}),
            Pending::ListQuestions,
        );
        vec![Event::HubOnline, Event::Changed]
    }

    /// Apply one `{hostId, status, lastSeenAt, home?, load?}` of `list_machines` or
    /// `machine_updated`.
    fn apply_machine(&mut self, account: usize, machine: &Value) -> Vec<Event> {
        let Some(host_id) = parse_host_id(&machine["hostId"]) else {
            log::warn!(
                "{}: machine without a hostId: {machine}",
                self.accounts[account].hub
            );
            return Vec::new();
        };
        let online = match machine["status"].as_str() {
            Some("online") => true,
            Some("offline") => false,
            _ => {
                log::warn!(
                    "{}: invalid machine status for {host_id}",
                    self.accounts[account].hub
                );
                return Vec::new();
            }
        };
        let ix = self.host_index(account, host_id);
        let host = &mut self.list[ix];
        host.last_seen_at = unix_seconds_of(&machine["lastSeenAt"]);
        host.home = machine["home"].as_str().map(str::to_owned);
        host.load = Load::from_value(&machine["load"]);
        match (online, &host.status) {
            (true, Status::Online) | (false, Status::Offline(_)) => Vec::new(),
            (true, previous) => {
                // Back from offline: what changed meanwhile is not in the
                // snapshot taken at hello.
                if matches!(previous, Status::Offline(_)) {
                    host.request_sessions();
                    host.request_questions();
                }
                host.status = Status::Online;
                self.drain(ix);
                vec![Event::Host(ix, HostEvent::Online)]
            }
            (false, _) => {
                let attached = host.reset_link();
                let acc = &self.accounts[account];
                let hub = acc.hub_host_id.as_deref().unwrap_or(&acc.hub);
                host.status = Status::Offline(format!("not linked to the hub {hub}"));
                vec![Event::Host(ix, HostEvent::Offline { attached })]
            }
        }
    }

    /// Sidebar badge: count the same questions without preparing display rows.
    pub fn inbox_count(&self) -> usize {
        self.list
            .iter()
            .map(|host| host.inbox_questions().count())
            .sum()
    }

    /// Open questions for the user from every machine, oldest first;
    /// questions of an unreachable machine stay as last known.
    pub fn inbox(&self) -> Vec<InboxItem> {
        let mut items: Vec<InboxItem> = self
            .list
            .iter()
            .enumerate()
            .flat_map(|(ix, host)| {
                let store_offline = self.store_offline(host.account);
                host.inbox_questions()
                    .map(move |q| self.inbox_item(ix, q, store_offline))
            })
            .collect();
        items.sort_by(|a, b| {
            (a.created_at_ms, &a.host_id, &a.question_id).cmp(&(
                b.created_at_ms,
                &b.host_id,
                &b.question_id,
            ))
        });
        items
    }

    /// One visible inbox row, keyed by the machine that stores the question.
    pub fn inbox_question(&self, host: usize, id: &str) -> Option<InboxItem> {
        let question = self.question(host, id).filter(|q| q.is_for_user())?;
        Some(self.inbox_item(host, question, self.store_offline(self.list[host].account)))
    }

    fn inbox_item(&self, ix: usize, q: &QuestionSummary, store_offline: bool) -> InboxItem {
        let host = &self.list[ix];
        let escalated = q.review == "escalated";
        // An escalated question lives on the Supervisor's machine; its
        // session runs elsewhere, so look on every machine.
        let origin = self.find_session(ix, &q.session_id, escalated);
        let state = if escalated && store_offline {
            InboxState::Unavailable
        } else if !host.is_online() {
            InboxState::Offline
        } else if host.answering.contains(q.id()) {
            InboxState::Sending
        } else if escalated {
            InboxState::Escalated
        } else {
            InboxState::Waiting
        };
        InboxItem {
            host: ix,
            host_id: origin.map_or(&host.host_id, |(h, _)| &h.host_id).clone(),
            question_id: q.id().to_owned(),
            session: origin.map_or_else(|| short_id(&q.session_id), |(_, s)| s.label()),
            agent_id: q.agent_id.clone(),
            title: q
                .request
                .questions
                .first()
                .map(|first| first.question.clone())
                .unwrap_or_default(),
            created_at_ms: q.created_at_ms,
            state,
        }
    }

    /// `session_id`'s machine and summary: machine `first`, else (for an
    /// escalated question, stored away from its session) any machine.
    fn find_session(
        &self,
        first: usize,
        session_id: &str,
        anywhere: bool,
    ) -> Option<(&Host, &SessionSummary)> {
        let account = self.list[first].account;
        let others = if anywhere { &self.list[..] } else { &[] };
        let others = others.iter().filter(|host| host.account == account);
        std::iter::once(&self.list[first])
            .chain(others)
            .find_map(|host| Some((host, host.session(session_id)?)))
    }

    /// Whether, in some account, the machine that owns the
    /// escalated-question store is offline while its hub is up.
    pub fn question_store_offline(&self) -> bool {
        (0..self.accounts.len()).any(|account| self.store_offline(account))
    }

    /// Whether account `account`'s question-store machine is offline while
    /// its hub is up (a down hub is its own error).
    fn store_offline(&self, account: usize) -> bool {
        let acc = &self.accounts[account];
        let Some(store_host) = acc.question_store_host.as_deref() else {
            return false;
        };
        acc.is_online()
            && self.list.iter().any(|host| {
                host.account == account && host.host_id == store_host && !host.is_online()
            })
    }

    /// The first account's `list_questions` error, with its hub when it is
    /// not the user's own.
    pub fn question_error(&self) -> Option<String> {
        self.accounts.iter().enumerate().find_map(|(account, acc)| {
            let error = acc.question_error.as_ref()?;
            Some(match account {
                0 => error.clone(),
                _ => format!("{}: {error}", acc.hub),
            })
        })
    }

    /// The question behind an inbox row, if it is still open.
    pub fn question(&self, host: usize, question_id: &str) -> Option<&QuestionSummary> {
        self.list.get(host)?.questions.get(question_id)
    }

    /// The oldest non-dismissed question session `session_id`'s main agent asks, from the
    /// server's list: it covers a request asked before this client attached,
    /// which then saw no `extension_ui_request`. The session's own client
    /// answers it whatever its review ("supervisor" while the Supervisor has
    /// it too, then "escalated").
    pub fn session_question(
        &self,
        host: usize,
        session_id: &str,
        dismissed: Option<&HashSet<String>>,
    ) -> Option<&QuestionSummary> {
        self.session_questions(host, session_id)
            .filter(|q| !dismissed.is_some_and(|ids| ids.contains(q.id())))
            .min_by_key(|q| q.created_at_ms)
    }

    /// The pending question of session `session_id`'s main agent asked by
    /// the `ask_questions` call `tool_call_id`.
    pub fn session_question_of_call(
        &self,
        host: usize,
        session_id: &str,
        tool_call_id: &str,
    ) -> Option<&QuestionSummary> {
        self.session_questions(host, session_id)
            .find(|q| q.request.tool_call_id.as_deref() == Some(tool_call_id))
    }

    fn session_questions(
        &self,
        host: usize,
        session_id: &str,
    ) -> impl Iterator<Item = &QuestionSummary> {
        let questions = self.list.get(host).map(|h| h.questions.values());
        questions
            .into_iter()
            .flatten()
            .filter(move |q| q.pending_from_main_session(session_id))
    }
}

/// Events of machine `ix`.
fn at(ix: usize, events: Vec<HostEvent>) -> Vec<Event> {
    events.into_iter().map(|e| Event::Host(ix, e)).collect()
}

fn label_line(text: &str) -> &str {
    text.trim_start()
        .lines()
        .next()
        .unwrap_or_default()
        .trim_end()
}

fn short_id(id: &str) -> String {
    format!("Session {}", id.get(..8).unwrap_or(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_activity_before_the_epoch_has_the_same_date_in_both_wire_formats() {
        for at in [json!("1969-12-31T23:59:59.999Z"), json!(-1)] {
            let summary =
                SessionSummary::from_value(&json!({"sessionId": "s1", "lastActiveAt": at}))
                    .unwrap();
            assert_eq!(
                crate::picker::age(summary.last_active_seconds(), 700_000),
                "1969-12-31"
            );
        }
    }

    #[test]
    fn session_turn_parses_busy_and_since_only_when_both_are_valid() {
        let mut summary = json!({"sessionId": "s1", "status": "running", "owner": "server"});
        assert_eq!(SessionSummary::from_value(&summary).unwrap().turn, None);
        for (busy, iso, since) in [
            (false, "1970-01-01T00:05:00.000Z", 300),
            (true, "1970-01-01T00:05:01.000Z", 301),
        ] {
            summary["turn"] = json!({"busy": busy, "since": iso});
            assert_eq!(
                SessionSummary::from_value(&summary).unwrap().turn,
                Some(SessionTurn { busy, since })
            );
        }
        for turn in [
            json!({"since": "1970-01-01T00:05:00Z"}),
            json!({"busy": false, "since": "invalid"}),
        ] {
            summary["turn"] = turn;
            assert_eq!(SessionSummary::from_value(&summary).unwrap().turn, None);
        }
    }

    #[test]
    fn a_summary_lists_its_active_agents_and_none_without_the_field() {
        let summary = |extra: Value| {
            let mut value = json!({"sessionId": "s1", "cwd": "/p", "status": "running",
                "owner": "server", "runtimeInstanceId": "rt-1"});
            value
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            SessionSummary::from_value(&value).unwrap()
        };
        assert_eq!(summary(json!({})).agents, []);

        let with_agents = summary(json!({"agents": [
            {"id": "agent_1", "parentId": null, "displayName": "fix-footer",
             "agentType": "implement", "lifecycle": "running", "activity": "bash: cargo test"},
            {"id": "agent_2", "parentId": "agent_1", "displayName": "Explore",
             "agentType": "explore", "lifecycle": "waiting_for_input", "activity": "thinking"},
        ]}));
        let agents: Vec<_> = with_agents
            .agents
            .iter()
            .map(|a| {
                (
                    a.id.as_str(),
                    a.parent_id.as_deref(),
                    a.name.as_str(),
                    a.agent_type.as_str(),
                    a.lifecycle.as_str(),
                    a.activity.as_str(),
                )
            })
            .collect();
        assert_eq!(
            agents,
            [
                (
                    "agent_1",
                    None,
                    "fix-footer",
                    "implement",
                    "running",
                    "bash: cargo test"
                ),
                (
                    "agent_2",
                    Some("agent_1"),
                    "Explore",
                    "explore",
                    "waiting_for_input",
                    "thinking"
                ),
            ]
        );
    }

    #[test]
    fn an_unnamed_session_is_labelled_by_its_first_message() {
        let summary = |name: Value, first: Value| {
            SessionSummary::from_value(&json!({"sessionId": "0123456789", "cwd": "/p",
                "status": "ended", "owner": "external", "name": name, "firstMessage": first}))
            .unwrap()
            .label()
        };
        assert_eq!(
            summary(json!("Sidebar work"), json!("fix it")),
            "Sidebar work"
        );
        assert_eq!(
            summary(json!(null), json!("fix the sidebar\nplease")),
            "fix the sidebar"
        );
        assert_eq!(
            summary(json!(null), json!(" \r\n\t\n  Review chapter 2  \nNotes")),
            "Review chapter 2"
        );
        assert_eq!(summary(json!(null), json!(" \r\n\t")), "Session 01234567");
        assert_eq!(summary(json!(null), json!(null)), "Session 01234567");
    }

    #[test]
    fn only_running_tui_sessions_stay_in_their_terminal() {
        let tui = |status: &str| {
            SessionSummary::from_value(&json!({"sessionId": "t1", "cwd": "/p",
                "status": status, "owner": "external", "attachment": "terminal"}))
            .unwrap()
        };
        assert!(tui("running").in_terminal());
        let ended = tui("ended");
        assert!(!ended.in_terminal());
        assert!(
            !ended.is_live(),
            "an ended TUI session is resumed, not attached"
        );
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

    /// `value` as the hub tags it for machine `host_id`.
    fn on(host_id: &str, mut value: Value) -> Value {
        value["hostId"] = json!(host_id);
        value
    }

    fn ok(id: &Value, command: &str, data: Value) -> Value {
        json!({"type": "response", "id": id, "command": command, "success": true, "data": data})
    }

    fn sent(hosts: &mut Hosts) -> Vec<Value> {
        hosts.take_outbox(0)
    }

    fn ix(hosts: &Hosts, host_id: &str) -> usize {
        hosts
            .list
            .iter()
            .position(|h| h.host_id == host_id)
            .unwrap()
    }

    /// The hub agent-server, seen from aso: hello, then the machines
    /// (agent-server and aso online, travel-laptop offline) and the merged
    /// `sessions` and `questions` snapshots.
    fn hub(hello: Value, sessions: Vec<Value>, questions: Vec<Value>) -> Hosts {
        let mut hosts = Hosts::new("agent-server", "aso.home");
        hosts.connected(0);
        let hello_command = sent(&mut hosts).remove(0);
        assert_eq!(hello_command["type"], "hello");
        let mut data = json!({"version": 1, "hostId": "agent-server", "serverInstanceId": "s", "features": []});
        data.as_object_mut()
            .unwrap()
            .extend(hello.as_object().cloned().unwrap_or_default());
        assert_eq!(
            hosts.receive(0, ok(&hello_command["id"], "hello", data)),
            [Event::HubOnline, Event::Changed]
        );
        let lists = sent(&mut hosts);
        let kinds: Vec<_> = lists.iter().map(|c| c["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["list_machines", "list_sessions", "list_questions"]);
        assert!(
            lists.iter().all(|c| c.get("hostId").is_none()),
            "the hub's merged lists"
        );
        let machines = json!({"machines": [
            {"hostId": "agent-server", "status": "online", "lastSeenAt": "2026-11-26T10:00:00.000Z", "home": "/home/osso"},
            // An older pi on aso reports no home.
            {"hostId": "aso", "status": "online", "lastSeenAt": "2026-11-26T10:00:00.000Z"},
            {"hostId": "travel-laptop", "status": "offline", "lastSeenAt": "2026-11-26T09:00:00.000Z"},
        ]});
        hosts.receive(0, ok(&lists[0]["id"], "list_machines", machines));
        hosts.receive(
            0,
            ok(
                &lists[1]["id"],
                "list_sessions",
                json!({"sessions": sessions, "revision": 5}),
            ),
        );
        hosts.receive(
            0,
            ok(
                &lists[2]["id"],
                "list_questions",
                json!({"questions": questions, "revision": 3}),
            ),
        );
        hosts
    }

    /// Attach `session_id` on machine `host` and running `runtime`, from
    /// sequence 10.
    fn attach(hosts: &mut Hosts, host: usize, session_id: &str, runtime: &str) -> Vec<Event> {
        hosts.attach(host, session_id).unwrap();
        let command = sent(hosts).remove(0);
        assert_eq!(command["type"], "attach_session");
        assert_eq!(command["hostId"], json!(hosts.list[host].host_id));
        hosts.receive(
            0,
            ok(
                &command["id"],
                "attach_session",
                json!({
            "session": session(session_id, "/p", Some(runtime)),
            "runtimeInstanceId": runtime, "firstSequence": 10, "mode": "control"}),
            ),
        )
    }

    #[test]
    fn the_hub_lists_machines_hub_first_and_merged_entries_go_to_their_machine() {
        let hosts = hub(
            json!({}),
            vec![
                // Untagged: the hub's own.
                session("s1", "/srv", Some("r1")),
                on("aso", session("s1", "/home/osso/app", Some("r9"))),
                on("travel-laptop", session("t1", "/home/osso/trip", None)),
            ],
            vec![on(
                "travel-laptop",
                question("q1", "t1", "none", "2026-11-26T09:00:00Z"),
            )],
        );
        let machines: Vec<_> = hosts
            .list
            .iter()
            .map(|h| (h.host_id.as_str(), h.status.clone(), h.local))
            .collect();
        assert_eq!(
            machines,
            [
                ("agent-server", Status::Online, false),
                ("aso", Status::Online, true),
                (
                    "travel-laptop",
                    Status::Offline("not linked to the hub agent-server".into()),
                    false
                ),
            ]
        );
        let cwds: Vec<Vec<&str>> = hosts
            .list
            .iter()
            .map(|h| h.sessions.iter().map(|s| s.cwd.as_str()).collect())
            .collect();
        assert_eq!(
            cwds,
            [
                vec!["/srv"],
                vec!["/home/osso/app"],
                vec!["/home/osso/trip"]
            ]
        );
        assert_eq!(hosts.inbox()[0].state, InboxState::Offline);
    }

    #[test]
    fn session_commands_carry_the_host_id_and_responses_return_by_id() {
        let mut hosts = hub(
            json!({}),
            vec![
                session("s1", "/srv", Some("r1")),
                on("aso", session("s1", "/p", Some("r1"))),
            ],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        assert_eq!(
            hosts.session_rpc(aso, json!({"type": "get_state"})),
            Err("No session is open".into())
        );
        assert_eq!(
            attach(&mut hosts, aso, "s1", "r1"),
            [
                Event::Host(aso, HostEvent::Changed),
                Event::Host(
                    aso,
                    HostEvent::Attached {
                        session_id: "s1".into(),
                        read_only: false,
                        dialogs: Vec::new(),
                        history: Value::Null,
                        agents: Value::Null,
                    }
                )
            ]
        );
        hosts
            .session_rpc(
                aso,
                json!({"type": "get_agent_messages", "id": "agent-messages:a1", "agentId": "a1"}),
            )
            .unwrap();
        let envelope = sent(&mut hosts).remove(0);
        assert_eq!(
            (
                &envelope["type"],
                &envelope["hostId"],
                &envelope["sessionId"],
                &envelope["runtimeInstanceId"],
                &envelope["command"]["id"]
            ),
            (
                &json!("session_rpc"),
                &json!("aso"),
                &json!("s1"),
                &json!("r1"),
                &json!("agent-messages:a1")
            )
        );
        let inner = json!({"type": "response", "id": "agent-messages:a1", "command": "get_agent_messages",
            "success": true, "data": {"messages": [{"role":"assistant", "content":[{"type":"text", "text":"café\nsecond line"}]}]}});
        let events = hosts.receive(
            0,
            on(
                "aso",
                ok(&envelope["id"], "session_rpc", json!({"response": inner})),
            ),
        );
        assert_eq!(events, [Event::Host(aso, HostEvent::Rpc(inner))]);
    }

    #[test]
    fn events_go_to_the_machine_they_are_tagged_with_and_untagged_ones_to_the_hub() {
        let mut hosts = hub(
            json!({}),
            vec![
                session("s1", "/srv", Some("r1")),
                on("aso", session("s1", "/p", Some("r1"))),
            ],
            vec![],
        );
        let (hub_ix, aso) = (ix(&hosts, "agent-server"), ix(&hosts, "aso"));
        attach(&mut hosts, aso, "s1", "r1");
        let event = json!({"type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1",
            "sequence": 10, "event": {"type": "agent_start"}});
        // The same session id and runtime on the hub is another session.
        assert!(hosts.receive(0, event.clone()).is_empty());
        assert_eq!(
            hosts.receive(0, on("aso", event)),
            [Event::Host(
                aso,
                HostEvent::Rpc(json!({"type": "agent_start"}))
            )]
        );
        let mut renamed = session("s1", "/srv", Some("r1"));
        renamed["name"] = json!("Hub work");
        hosts.receive(
            0,
            json!({"type": "session_updated", "revision": 6, "session": renamed}),
        );
        assert_eq!(hosts.list[hub_ix].sessions[0].label(), "Hub work");
        assert_eq!(hosts.list[aso].sessions[0].label(), "Session s1");
        assert!(hosts.list[aso].attachment().is_some());
    }

    #[test]
    fn an_invalid_host_tag_cannot_remove_the_hubs_session() {
        let mut hosts = hub(
            json!({}),
            vec![
                session("s1", "/hub", None),
                on("aso", session("s1", "/local", None)),
            ],
            vec![],
        );
        let hub_ix = ix(&hosts, "agent-server");
        let aso = ix(&hosts, "aso");
        let removal = json!({"type":"session_removed", "revision":6, "sessionId":"s1"});
        for tag in [Value::Null, json!(17), json!("")] {
            let mut malformed = removal.clone();
            malformed["hostId"] = tag;
            assert!(hosts.receive(0, malformed).is_empty());
            assert!(hosts.list[hub_ix].session("s1").is_some());
            assert!(hosts.list[aso].session("s1").is_some());
        }
        hosts.receive(0, removal);
        assert!(hosts.list[hub_ix].session("s1").is_none());
        assert!(hosts.list[aso].session("s1").is_some());
    }

    #[test]
    fn a_refused_inner_command_reports_like_an_rpc_failure() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        hosts
            .session_rpc(aso, json!({"type": "new_session"}))
            .unwrap();
        let envelope = sent(&mut hosts).remove(0);
        let inner_id = envelope["command"]["id"].clone();
        assert!(inner_id.is_string(), "commands without an id get one");
        let events = hosts.receive(0, json!({"type": "response", "id": envelope["id"], "command": "session_rpc",
            "hostId": "aso", "success": false, "error": {"code": "identity_change", "message": "use start_session"}}));
        assert_eq!(
            events,
            [Event::Host(
                aso,
                HostEvent::Rpc(
                    json!({"type": "response", "id": inner_id, "command": "new_session",
                "success": false, "error": "use start_session (identity_change)"})
                )
            )]
        );
    }

    #[test]
    fn missing_worker_reply_reports_failure_to_the_original_request() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        hosts
            .session_rpc(
                aso,
                json!({"type":"get_agent_messages", "id":"child:2", "agentId":"helper"}),
            )
            .unwrap();
        let envelope = sent(&mut hosts).remove(0);
        let events = hosts.receive(0, json!({"type":"response", "command":"session_rpc", "id":envelope["id"], "hostId":"aso", "success":true, "data":{}}));
        assert_eq!(
            events,
            [Event::Host(
                aso,
                HostEvent::Rpc(
                    json!({"type":"response", "command":"get_agent_messages", "id":"child:2", "success":false, "error":"session_rpc returned no response object"})
                )
            )]
        );
    }

    #[test]
    fn only_the_attached_generation_reaches_the_view_in_sequence() {
        let mut hosts = hub(
            json!({}),
            vec![
                on("aso", session("s1", "/p", Some("r1"))),
                on("aso", session("s2", "/p", Some("r2"))),
            ],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        let event = |session: &str, runtime: &str, sequence: u64, text: &str| {
            on(
                "aso",
                json!({"type": "session_event", "sessionId": session, "runtimeInstanceId": runtime,
                "sequence": sequence, "event": {"type": "notice", "text": text}}),
            )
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
            seen.extend(hosts.receive(0, message));
        }
        let texts: Vec<_> = seen
            .iter()
            .map(|e| match e {
                Event::Host(_, HostEvent::Rpc(v)) => v["text"].as_str().unwrap().to_owned(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(texts, ["first", "second"]);
    }

    #[test]
    fn an_untyped_session_event_does_not_consume_its_sequence() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        let mut frame = on(
            "aso",
            json!({
                "type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1", "sequence": 10
            }),
        );
        for payload in [Value::Null, json!({"type":42})] {
            frame["event"] = payload;
            assert!(hosts.receive(0, frame.clone()).is_empty());
        }
        let notice = json!({"type":"notice", "text":"still attached"});
        frame["event"] = notice.clone();
        assert_eq!(
            hosts.receive(0, frame),
            [Event::Host(aso, HostEvent::Rpc(notice))]
        );
    }

    #[test]
    fn the_attach_snapshot_s_pending_dialogs_come_with_attached() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        hosts.attach(aso, "s1").unwrap();
        let request = sent(&mut hosts).remove(0);
        let dialog = json!({"type": "extension_ui_request", "id": "d1", "method": "input",
            "title": "Ask secret", "secret": true});
        let events = hosts.receive(
            0,
            ok(
                &request["id"],
                "attach_session",
                json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1",
            "firstSequence": 10, "mode": "control", "snapshot": {"pending_dialogs": [dialog]}}),
            ),
        );
        assert_eq!(
            events,
            at(
                aso,
                vec![
                    HostEvent::Changed,
                    HostEvent::Attached {
                        session_id: "s1".into(),
                        read_only: false,
                        dialogs: vec![dialog],
                        history: Value::Null,
                        agents: Value::Null,
                    },
                ]
            )
        );
    }

    #[test]
    fn events_before_the_attach_response_are_kept_and_a_busy_controller_falls_back_to_observe() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        hosts.attach(aso, "s1").unwrap();
        let first = sent(&mut hosts).remove(0);
        let message = json!({"type": "response", "id": first["id"], "command": "attach_session", "success": false,
            "error": {"code": "controller_busy", "message": "another client controls it"}});
        let busy = hosts.receive(0, message);
        assert!(busy.is_empty());
        let retry = sent(&mut hosts).remove(0);
        assert_eq!(
            (&retry["mode"], &retry["hostId"]),
            (&json!("observe"), &json!("aso"))
        );
        hosts.receive(
            0,
            on(
                "aso",
                json!({"type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1",
            "sequence": 10, "event": {"type": "agent_start"}}),
            ),
        );
        let events = hosts.receive(
            0,
            ok(
                &retry["id"],
                "attach_session",
                json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1",
            "firstSequence": 10, "mode": "observe"}),
            ),
        );
        assert_eq!(
            events,
            at(
                aso,
                vec![
                    HostEvent::Changed,
                    HostEvent::Attached {
                        session_id: "s1".into(),
                        read_only: true,
                        dialogs: Vec::new(),
                        history: Value::Null,
                        agents: Value::Null,
                    },
                    HostEvent::Rpc(json!({"type": "agent_start"})),
                ]
            )
        );
    }

    #[test]
    fn a_rejected_observer_request_reports_the_error_without_another_attach() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let machine = ix(&hosts, "aso");
        hosts.attach(machine, "s1").unwrap();
        for mode in ["control", "observe"] {
            let frames = sent(&mut hosts);
            assert_eq!(frames.len(), 1);
            let request = &frames[0];
            assert_eq!(request["mode"], mode);
            let response = json!({"type":"response", "id":request["id"], "command":"attach_session", "success":false,
                "error":{"code":"controller_busy", "message":"session busy"}});
            let events = hosts.receive(0, response);
            if mode == "control" {
                assert!(events.is_empty());
            } else {
                assert!(
                    matches!(events.as_slice(), [Event::Host(host, HostEvent::Failed(reason))] if *host == machine && reason.contains("session busy"))
                );
            }
        }
        assert!(sent(&mut hosts).is_empty());
    }

    #[test]
    fn a_worker_that_ended_while_away_ends_the_attachment_instead_of_failing() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        hosts.attach(aso, "s1").unwrap();
        let request = sent(&mut hosts).remove(0);
        let message = json!({"type": "response", "id": request["id"], "command": "attach_session", "success": false,
            "hostId": "aso", "error": {"code": "not_running", "message": "Session is not running"}});
        let events = hosts.receive(0, message);
        assert_eq!(
            events,
            at(
                aso,
                vec![HostEvent::AttachmentEnded {
                    session_id: "s1".into()
                }]
            )
        );
    }

    #[test]
    fn delete_removes_an_ended_session_on_its_machine_and_refuses_a_running_one() {
        let mut ended = session("old", "/p", None);
        ended["status"] = json!("ended");
        let mut hosts = hub(
            json!({}),
            vec![
                on("aso", ended),
                on("aso", session("live", "/p", Some("r1"))),
            ],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        assert_eq!(
            hosts.delete_session(aso, "live"),
            Err("Stop the session before you delete it".to_owned())
        );
        hosts.delete_session(aso, "old").unwrap();
        let command = sent(&mut hosts).remove(0);
        assert_eq!(
            (&command["type"], &command["hostId"], &command["sessionId"]),
            (&json!("delete_session"), &json!("aso"), &json!("old"))
        );
        let events = hosts.receive(
            0,
            on(
                "aso",
                ok(
                    &command["id"],
                    "delete_session",
                    json!({"sessionId": "old"}),
                ),
            ),
        );
        assert_eq!(events, [Event::Host(aso, HostEvent::Changed)]);
        assert!(hosts.list[aso].session("old").is_none());
        assert!(hosts.list[aso].session("live").is_some());
    }

    #[test]
    fn rename_names_a_session_and_archive_removes_an_ended_one() {
        let mut ended = session("old", "/p", None);
        ended["status"] = json!("ended");
        let mut hosts = hub(json!({}), vec![on("aso", ended)], vec![]);
        let aso = ix(&hosts, "aso");
        hosts.rename_session(aso, "old", " Footer fix ").unwrap();
        let command = sent(&mut hosts).remove(0);
        assert_eq!(
            (&command["type"], &command["sessionId"], &command["name"]),
            (
                &json!("rename_session"),
                &json!("old"),
                &json!("Footer fix")
            )
        );
        hosts.receive(
            0,
            on(
                "aso",
                ok(
                    &command["id"],
                    "rename_session",
                    json!({"sessionId": "old", "name": "Footer fix"}),
                ),
            ),
        );
        assert_eq!(
            hosts.list[aso].session("old").unwrap().name.as_deref(),
            Some("Footer fix")
        );
        hosts.archive_session(aso, "old").unwrap();
        let command = sent(&mut hosts).remove(0);
        assert_eq!(command["type"], "archive_session");
        hosts.receive(
            0,
            on(
                "aso",
                ok(
                    &command["id"],
                    "archive_session",
                    json!({"sessionId": "old"}),
                ),
            ),
        );
        assert!(hosts.list[aso].session("old").is_none());
    }

    #[test]
    fn archived_sessions_are_listed_per_online_machine_and_restored_into_the_list() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let (aso, laptop) = (ix(&hosts, "aso"), ix(&hosts, "travel-laptop"));
        hosts.list_archived_sessions().unwrap();
        let commands = sent(&mut hosts);
        let targets: Vec<_> = commands
            .iter()
            .map(|c| (c["type"].as_str().unwrap(), c["hostId"].as_str().unwrap()))
            .collect();
        // travel-laptop is offline: it is not asked.
        assert_eq!(
            targets,
            [
                ("list_archived_sessions", "agent-server"),
                ("list_archived_sessions", "aso")
            ]
        );
        let mut old = session("old", "/p", None);
        old["status"] = json!("ended");
        old["owner"] = json!("external");
        old["firstMessage"] = json!("fix the footer");
        let events = hosts.receive(
            0,
            on(
                "aso",
                ok(
                    &commands[1]["id"],
                    "list_archived_sessions",
                    json!({"sessions": [old.clone()]}),
                ),
            ),
        );
        assert_eq!(events, [Event::Host(aso, HostEvent::Changed)]);
        let archived: Vec<_> = hosts.list[aso].archived.iter().map(|s| s.label()).collect();
        assert_eq!(archived, ["fix the footer"]);
        assert!(
            hosts.list[aso].session("old").is_none(),
            "not an active session"
        );

        assert!(hosts.unarchive_session(aso, "other", false).is_err());
        assert!(hosts.unarchive_session(laptop, "old", false).is_err());
        hosts.unarchive_session(aso, "old", true).unwrap();
        let command = sent(&mut hosts).remove(0);
        assert_eq!(
            command,
            json!({"type": "unarchive_session", "sessionId": "old", "id": command["id"], "hostId": "aso"})
        );
        let events = hosts.receive(
            0,
            on(
                "aso",
                ok(&command["id"], "unarchive_session", json!({"session": old})),
            ),
        );
        assert_eq!(
            events,
            [
                Event::Host(aso, HostEvent::Changed),
                Event::Host(
                    aso,
                    HostEvent::Unarchived {
                        session_id: "old".into(),
                        open: true
                    }
                ),
            ]
        );
        assert!(hosts.list[aso].archived.is_empty());
        let restored = hosts.list[aso].session("old").unwrap();
        assert!(!restored.running && !restored.is_live());

        // A refused restore is a notice; nothing changes.
        hosts.list[aso].archived = vec![
            SessionSummary::from_value(&json!(
            {"sessionId": "gone", "cwd": "/p", "status": "ended"}))
            .unwrap(),
        ];
        hosts.unarchive_session(aso, "gone", false).unwrap();
        let command = sent(&mut hosts).remove(0);
        let refused = json!({"type": "response", "id": command["id"], "command": "unarchive_session",
            "success": false, "error": {"code": "not_found", "message": "No archived session has this ID"}});
        assert_eq!(
            hosts.receive(0, refused),
            [Event::Host(
                aso,
                HostEvent::Failed(
                    "Could not restore the session on aso: No archived session has this ID (not_found)"
                        .into()
                )
            )]
        );
        assert_eq!(hosts.list[aso].archived.len(), 1);
    }

    #[test]
    fn a_refused_start_is_a_start_failure_of_its_machine() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let aso = ix(&hosts, "aso");
        hosts.start_session(aso, "/nope", None).unwrap();
        let command = sent(&mut hosts).remove(0);
        let refused = json!({"type": "response", "id": command["id"], "command": "start_session",
            "success": false, "error": {"code": "not_found", "message": "No such directory"}});
        assert_eq!(
            hosts.receive(0, refused),
            [Event::Host(
                aso,
                HostEvent::StartFailed(
                    "Could not start a session on aso: No such directory (not_found)".into()
                )
            )]
        );
    }

    #[test]
    fn a_prompt_the_hub_lost_the_attachment_for_is_resent_after_reattaching() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        let prompt = json!({"type": "prompt", "message": "much better"});
        hosts.session_rpc(aso, prompt.clone()).unwrap();
        let rpc = sent(&mut hosts).remove(0);
        // The hub restarted and no longer has this client attached.
        let events = hosts.receive(0, json!({"type": "response", "id": rpc["id"], "command": "session_rpc",
            "success": false, "error": {"code": "not_attached", "message": "Attach to the session first"}}));
        assert!(events.is_empty(), "no failure is reported: {events:?}");
        let reattach = sent(&mut hosts).remove(0);
        assert_eq!(reattach["type"], "attach_session");
        // A command typed while it reattaches waits too.
        hosts
            .session_rpc(aso, json!({"type": "get_state"}))
            .unwrap();
        assert!(sent(&mut hosts).is_empty());
        hosts.receive(0, ok(&reattach["id"], "attach_session", json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1", "firstSequence": 0, "mode": "control"})));
        let resent = sent(&mut hosts);
        let inner: Vec<_> = resent
            .iter()
            .map(|c| (&c["type"], &c["command"]["type"], &c["command"]["message"]))
            .collect();
        assert_eq!(
            inner,
            [
                (
                    &json!("session_rpc"),
                    &json!("prompt"),
                    &json!("much better")
                ),
                (&json!("session_rpc"), &json!("get_state"), &Value::Null),
            ]
        );
    }

    #[test]
    fn incomplete_session_events_do_not_hide_valid_updates_at_the_same_revision() {
        for incomplete in [
            json!({"type":"session_updated", "revision":6, "session":{"cwd":"/bad"}}),
            json!({"type":"session_removed", "revision":6}),
        ] {
            let mut hosts = hub(json!({}), vec![], vec![]);
            let aso = ix(&hosts, "aso");
            hosts.receive(0, on("aso", incomplete));
            hosts.receive(0, on("aso", json!({"type":"session_updated", "revision":6, "session":session("s1", "/project", None)})));
            assert_eq!(
                hosts.list[aso].session("s1").map(|s| s.cwd.as_str()),
                Some("/project")
            );
        }
    }

    #[test]
    fn an_incomplete_question_does_not_hide_a_valid_question_at_the_same_revision() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        hosts.receive(
            0,
            on(
                "aso",
                json!({"type":"question_updated", "revision":4, "question":{"questionId":"q1"}}),
            ),
        );
        let request = question("q1", "s1", "none", "2026-11-26T10:00:00Z");
        hosts.receive(
            0,
            on(
                "aso",
                json!({"type":"question_updated", "revision":4, "question":request}),
            ),
        );
        let inbox = hosts.inbox();
        assert_eq!(
            inbox
                .iter()
                .map(|row| row.question_id.as_str())
                .collect::<Vec<_>>(),
            ["q1"]
        );
    }

    #[test]
    fn stop_targets_only_the_listed_server_worker() {
        let mut terminal = session("terminal", "/p", Some("external-runtime"));
        terminal["owner"] = json!("external");
        let mut hosts = hub(
            json!({}),
            vec![
                on("aso", terminal),
                on("aso", session("saved", "/p", None)),
                on("aso", session("live", "/p", Some("worker-2"))),
            ],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        for id in ["terminal", "saved"] {
            assert!(hosts.stop_session(aso, id).is_err());
        }
        assert!(sent(&mut hosts).is_empty());
        hosts.stop_session(aso, "live").unwrap();
        let frames = sent(&mut hosts);
        let [stop] = frames.as_slice() else {
            panic!("expected one stop request: {frames:?}")
        };
        assert_eq!(stop["type"], "stop_session");
        assert_eq!(stop["hostId"], "aso");
        assert_eq!(stop["sessionId"], "live");
        assert_eq!(stop["runtimeInstanceId"], "worker-2");
    }

    #[test]
    fn a_stopped_worker_ends_the_attachment_and_a_new_generation_reattaches() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        let updated = |revision: u64, runtime: Option<&str>| {
            on(
                "aso",
                json!({"type": "session_updated", "revision": revision, "session": session("s1", "/p", runtime)}),
            )
        };
        let resumed = hosts.receive(0, updated(6, Some("r2")));
        assert_eq!(resumed, [Event::Host(aso, HostEvent::Changed)]);
        let again = sent(&mut hosts).remove(0);
        assert_eq!(
            (&again["type"], &again["hostId"], &again["sessionId"]),
            (&json!("attach_session"), &json!("aso"), &json!("s1"))
        );
        hosts.receive(0, ok(&again["id"], "attach_session", json!({
            "session": session("s1", "/p", Some("r2")), "runtimeInstanceId": "r2", "firstSequence": 0, "mode": "control"})));
        assert_eq!(
            hosts.list[aso].attachment().unwrap().runtime_instance_id,
            "r2"
        );
        // A stale revision changes nothing.
        assert!(hosts.receive(0, updated(6, None)).is_empty());
        let ended = hosts.receive(0, updated(7, None));
        assert_eq!(
            ended,
            at(
                aso,
                vec![
                    HostEvent::Changed,
                    HostEvent::AttachmentEnded {
                        session_id: "s1".into()
                    }
                ]
            )
        );
        assert!(hosts.list[aso].attachment().is_none());
        assert!(!hosts.list[aso].session("s1").unwrap().is_live());
    }

    #[test]
    fn start_response_and_update_for_the_same_transcript_keep_one_sidebar_session() {
        let summary = |id| {
            let mut row = session(id, "/p", Some("runtime"));
            row["sessionPath"] = json!("/sessions/actual.jsonl");
            row
        };
        for update_first in [false, true] {
            let mut hosts = hub(json!({}), vec![], vec![]);
            let aso = ix(&hosts, "aso");
            hosts.start_session(aso, "/p", None).unwrap();
            let start = sent(&mut hosts).remove(0);
            assert_eq!(
                (&start["type"], &start["hostId"]),
                (&json!("start_session"), &json!("aso"))
            );
            let reply = ok(
                &start["id"],
                "start_session",
                json!({"session":summary("reserved-id")}),
            );
            let update = on(
                "aso",
                json!({"type":"session_updated", "revision":1, "session":summary("actual-id")}),
            );
            let frames = if update_first {
                [update, reply]
            } else {
                [reply, update]
            };
            let events: Vec<_> = frames
                .into_iter()
                .flat_map(|frame| hosts.receive(0, frame))
                .collect();
            assert!(events.contains(&Event::Host(
                aso,
                HostEvent::Started {
                    session_id: "reserved-id".into()
                }
            )));
            assert_eq!(hosts.list[aso].sessions.len(), 1);
            assert_eq!(
                hosts.list[aso].sessions[0].session_id, "reserved-id",
                "update_first={update_first}"
            );
        }
    }

    #[test]
    fn invalid_machine_status_does_not_disconnect_an_attached_session() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        for machine in [
            json!({"hostId":"aso"}),
            json!({"hostId":"aso", "status":"unrecognized"}),
        ] {
            hosts.receive(0, json!({"type":"machine_updated", "machine":machine}));
            assert!(hosts.list[aso].is_online());
            assert_eq!(
                hosts.list[aso].attachment().map(|a| a.session_id.as_str()),
                Some("s1")
            );
        }
        hosts.session_rpc(aso, json!({"type":"get_state"})).unwrap();
        let commands = sent(&mut hosts);
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0]["runtimeInstanceId"], "r1");
    }

    #[test]
    fn a_spoke_going_offline_keeps_its_stale_lists_and_reopens_when_it_is_back() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![
                on("aso", question("q1", "s1", "none", "2026-11-26T10:00:00Z")),
                question("q2", "h1", "none", "2026-11-26T10:01:00Z"),
            ],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        let events = hosts.receive(0, json!({"type": "machine_updated",
            "machine": {"hostId": "aso", "status": "offline", "lastSeenAt": "2026-11-26T10:30:00.000Z"}}));
        assert_eq!(
            events,
            [
                Event::Host(
                    aso,
                    HostEvent::Offline {
                        attached: Some("s1".into())
                    }
                ),
                Event::Changed
            ]
        );
        let host = &hosts.list[aso];
        assert_eq!(host.sessions.len(), 1, "the stale list stays");
        assert!(host.attachment().is_none());
        assert_eq!(host.last_seen_at, Some(1_795_689_000));
        let states: Vec<_> = hosts
            .inbox()
            .into_iter()
            .map(|i| (i.host_id, i.state))
            .collect();
        assert_eq!(
            states,
            [
                ("aso".into(), InboxState::Offline),
                ("agent-server".into(), InboxState::Waiting)
            ]
        );
        assert_eq!(
            hosts.attach(aso, "s1"),
            Err("aso is offline: not linked to the hub agent-server".into())
        );
        assert!(sent(&mut hosts).is_empty());

        let events = hosts.receive(0, json!({"type": "machine_updated",
            "machine": {"hostId": "aso", "status": "online", "lastSeenAt": "2026-11-26T10:40:00.000Z"}}));
        assert_eq!(
            events,
            [Event::Host(aso, HostEvent::Online), Event::Changed]
        );
        let lists = sent(&mut hosts);
        let kinds: Vec<_> = lists
            .iter()
            .map(|c| (c["type"].as_str().unwrap(), c["hostId"].as_str().unwrap()))
            .collect();
        assert_eq!(kinds, [("list_sessions", "aso"), ("list_questions", "aso")]);
        hosts.receive(0, ok(
            &lists[0]["id"],
            "list_sessions",
            json!({"sessions": [session("s1", "/p", Some("r2")), session("s3", "/p", None)], "revision": 40}),
        ));
        hosts.receive(
            0,
            ok(
                &lists[1]["id"],
                "list_questions",
                json!({"questions": [], "revision": 41}),
            ),
        );
        assert_eq!(hosts.list[aso].sessions.len(), 2);
        assert_eq!(hosts.inbox().len(), 1);
    }

    #[test]
    fn losing_the_hub_makes_every_machine_unreachable_and_keeps_their_lists() {
        let mut hosts = hub(
            json!({"questionStoreHost": "agent-server"}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![question("q1", "h1", "escalated", "2026-11-26T10:00:00Z")],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        assert_eq!(
            hosts.disconnected(0, "ssh: connection reset".into()),
            Some((aso, "s1".into()))
        );
        assert_eq!(
            hosts.accounts[0].status,
            Status::Offline("ssh: connection reset".into())
        );
        assert!(hosts.list.iter().all(|h| h.status == Status::Unknown));
        assert_eq!(hosts.list[aso].sessions.len(), 1);
        // One error, the hub's: not one per machine or question store.
        assert!(!hosts.question_store_offline());
        assert_eq!(hosts.inbox_count(), 1);
        assert_eq!(hosts.inbox()[0].state, InboxState::Offline);
        assert_eq!(
            hosts.start_session(aso, "/p", None),
            Err("The hub agent-server is unreachable: ssh: connection reset".into())
        );
        hosts.connected(0);
        let hello: Vec<_> = sent(&mut hosts)
            .into_iter()
            .map(|c| c["type"].clone())
            .collect();
        assert_eq!(hello, [json!("hello")]);
    }

    #[test]
    fn the_inbox_merges_machines_by_host_and_question_id_and_shows_only_questions_for_the_user() {
        let mut hosts = hub(
            json!({}),
            vec![on(
                "aso",
                json!({"sessionId": "s1", "name": "Sidebar work", "cwd": "/p", "owner": "server", "runtimeInstanceId": "r1"}),
            )],
            vec![
                on("aso", question("q1", "s1", "none", "2026-11-26T10:05:00Z")),
                on(
                    "aso",
                    question("q2", "s1", "parent", "2026-11-26T10:00:00Z"),
                ),
                on(
                    "aso",
                    question("q3", "s1", "supervisor", "2026-11-26T10:00:00Z"),
                ),
                // The same question id on another machine is another question.
                question("q1", "s9abcdef0", "escalated", "2026-11-26T10:01:00Z"),
            ],
        );
        assert_eq!(hosts.inbox_count(), 2);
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
            on(
                "aso",
                json!({"type": "question_updated", "revision": 4, "question": escalated}),
            ),
        );
        assert_eq!(hosts.inbox_count(), 3);
        let mut answered = question("q1", "s9abcdef0", "escalated", "2026-11-26T10:01:00Z");
        answered["state"] = json!("answered");
        hosts.receive(
            0,
            json!({"type": "question_updated", "revision": 5, "question": answered}),
        );
        assert_eq!(hosts.inbox_count(), 2);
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
    fn listed_questions_decode_the_same_choices_as_live_dialogs_with_their_own_id() {
        let questions = json!([{"question":"Targets?", "header":"Build", "multiSelect":true,
            "options":[{"label":"Linux", "description":"x86"}, {"label":"Mac"}]}, {"question":"Notes?"}]);
        let listed = QuestionSummary::from_value(
            &json!({"questionId":"s1:dialog", "questions":questions, "toolCallId":"tool-7"}),
        )
        .unwrap()
        .request;
        let live = QuestionsRequest::from_event(
            &json!({"id":"dialog", "questions":questions, "toolCallId":"tool-7"}),
        )
        .unwrap();
        assert_eq!(listed.id, "s1:dialog");
        assert_eq!(live.id, "dialog");
        assert_eq!(listed.questions, live.questions);
        assert_eq!(listed.tool_call_id.as_deref(), Some("tool-7"));
    }

    #[test]
    fn inbox_and_session_questions_keep_creation_order_within_one_second() {
        let mut later = question("a-later", "s1", "none", "");
        later["createdAt"] = json!(1002);
        let earlier = question("z-earlier", "s1", "none", "1970-01-01T00:00:01.001Z");
        let hosts = hub(
            json!({}),
            vec![],
            vec![on("aso", later), on("aso", earlier)],
        );
        let items = hosts.inbox();
        assert_eq!(
            items
                .iter()
                .map(|item| item.question_id.as_str())
                .collect::<Vec<_>>(),
            ["z-earlier", "a-later"]
        );
        assert_eq!(
            hosts
                .session_question(items[0].host, "s1", None)
                .unwrap()
                .id(),
            "z-earlier"
        );
    }

    #[test]
    fn a_session_shows_its_own_pending_question_asked_before_the_client_attached() {
        // With a Supervisor configured, pi lists the session's dialog with
        // review "supervisor" until the Supervisor escalates it: the
        // session's own client still shows it (it showed nothing before).
        let call = |mut q: Value, tool_call_id: &str| {
            q["toolCallId"] = json!(tool_call_id);
            q
        };
        let mut child = question("q-child", "s1", "parent", "2026-11-26T09:00:00Z");
        child["agentId"] = json!("agent_1");
        let hosts = hub(
            json!({}),
            vec![on(
                "aso",
                json!({"sessionId": "s1", "name": "Android", "cwd": "/p", "owner": "server", "runtimeInstanceId": "r1"}),
            )],
            vec![
                on(
                    "aso",
                    call(
                        question("s1:late", "s1", "escalated", "2026-11-26T10:05:00Z"),
                        "call-late",
                    ),
                ),
                on(
                    "aso",
                    call(
                        question("s1:first", "s1", "supervisor", "2026-11-26T10:00:00Z"),
                        "call-first",
                    ),
                ),
                on("aso", child),
                on(
                    "aso",
                    question("q-other", "s2", "none", "2026-11-26T09:00:00Z"),
                ),
            ],
        );
        let aso = hosts.list.iter().position(|h| h.host_id == "aso").unwrap();
        assert_eq!(
            hosts.session_question(aso, "s1", None).map(|q| q.id()),
            Some("s1:first")
        );
        assert_eq!(
            hosts.session_question(aso, "s3", None).map(|q| q.id()),
            None
        );
        // The transcript's "Asking" row finds its call's question.
        assert_eq!(
            hosts
                .session_question_of_call(aso, "s1", "call-late")
                .map(|q| q.id()),
            Some("s1:late")
        );
        assert_eq!(
            hosts
                .session_question_of_call(aso, "s1", "call-gone")
                .map(|q| q.id()),
            None
        );
        // The inbox still leaves out the one the Supervisor reviews.
        assert_eq!(hosts.inbox_question(aso, "s1:first"), None);
        let inbox: Vec<_> = hosts.inbox().into_iter().map(|q| q.question_id).collect();
        assert_eq!(inbox, ["q-other", "s1:late"]);
    }

    #[test]
    fn an_escalated_question_names_its_session_and_machine_from_another_machine() {
        let hosts = hub(
            json!({"questionStoreHost": "agent-server"}),
            vec![on(
                "aso",
                json!({"sessionId": "s1", "name": "Sidebar work", "cwd": "/p", "owner": "server", "runtimeInstanceId": "r1"}),
            )],
            // Stored on the hub (agent-server), asked by aso's session.
            vec![question("q1", "s1", "escalated", "2026-11-26T10:00:00Z")],
        );
        let item = &hosts.inbox()[0];
        assert_eq!(
            (item.host_id.as_str(), item.session.as_str()),
            ("aso", "Sidebar work")
        );
        // The answer still goes to the machine that stores the question.
        assert_eq!(hosts.list[item.host].host_id, "agent-server");
        assert_eq!(hosts.inbox_question(item.host, "q1").as_ref(), Some(item));
        let other = hosts
            .list
            .iter()
            .position(|host| host.host_id == "aso")
            .unwrap();
        assert_eq!(hosts.inbox_question(other, "q1"), None);
    }

    #[test]
    fn escalated_questions_are_unavailable_while_the_question_store_machine_is_offline() {
        let mut hosts = hub(
            json!({"questionStoreHost": "aso"}),
            vec![],
            vec![question("q1", "s1", "escalated", "2026-11-26T10:00:00Z")],
        );
        assert_eq!(
            hosts.accounts[0].question_store_host.as_deref(),
            Some("aso")
        );
        assert_eq!(hosts.inbox()[0].state, InboxState::Escalated);
        hosts.receive(
            0,
            json!({"type": "machine_updated", "machine": {"hostId": "aso", "status": "offline"}}),
        );
        assert!(hosts.question_store_offline());
        assert_eq!(hosts.inbox()[0].state, InboxState::Unavailable);
    }

    #[test]
    fn malformed_hub_lists_keep_cached_inventory_but_empty_arrays_clear_it() {
        let mut hosts = hub(
            json!({}),
            vec![session("s1", "/project", None)],
            vec![question("q1", "s1", "none", "2026-11-26T10:00:00Z")],
        );
        for valid in [false, true] {
            hosts.disconnected(0, "reconnecting".into());
            hosts.connected(0);
            let hello = sent(&mut hosts).remove(0);
            hosts.receive(
                0,
                ok(
                    &hello["id"],
                    "hello",
                    json!({"version":1,"hostId":"agent-server"}),
                ),
            );
            let lists = sent(&mut hosts);
            let sessions = if valid {
                json!({"sessions":[]})
            } else {
                json!({})
            };
            let questions = if valid {
                json!({"questions":[]})
            } else {
                json!({"questions":{}})
            };
            let events = hosts.receive(0, ok(&lists[1]["id"], "list_sessions", sessions));
            hosts.receive(0, ok(&lists[2]["id"], "list_questions", questions));
            assert_eq!(hosts.list[0].session("s1").is_none(), valid);
            assert_eq!(hosts.question(0, "q1").is_none(), valid);
            assert_eq!(hosts.question_error().is_none(), valid);
            assert_eq!(events.iter().any(|e| matches!(e, Event::Failed(_))), !valid);
        }
    }

    #[test]
    fn a_question_list_error_is_kept_for_the_inbox() {
        let mut hosts = Hosts::new("agent-server", "aso");
        hosts.connected(0);
        let hello = sent(&mut hosts).remove(0);
        hosts.receive(
            0,
            ok(
                &hello["id"],
                "hello",
                json!({"version": 1, "hostId": "agent-server"}),
            ),
        );
        let lists = sent(&mut hosts);
        let events = hosts.receive(
            0,
            json!({
                "type": "response", "id": lists[2]["id"], "command": "list_questions",
                "success": false, "error": {"code": "store_offline", "message": "store is offline"}
            }),
        );
        assert_eq!(events, [Event::Changed]);
        assert_eq!(
            hosts.accounts[0].question_error.as_deref(),
            Some("store is offline (store_offline)")
        );
    }

    #[test]
    fn a_question_accepts_a_retry_after_rejection_but_not_while_sending() {
        let pending = question("q7", "s1", "none", "2026-11-26T10:00:00Z");
        let mut hosts = hub(
            json!({}),
            vec![],
            vec![on("aso", pending.clone()), on("agent-server", pending)],
        );
        let aso = ix(&hosts, "aso");
        let hub = ix(&hosts, "agent-server");
        let answer = |value| Map::from_iter([("q7?".to_owned(), json!(value))]);
        hosts.answer(aso, "q7", answer("first")).unwrap();
        let first = sent(&mut hosts).remove(0);
        assert!(hosts.answer(aso, "q7", answer("second")).is_err());
        assert!(
            sent(&mut hosts).is_empty(),
            "a second answer must not leave the client"
        );
        hosts.answer(hub, "q7", answer("independent")).unwrap();
        assert_eq!(
            sent(&mut hosts).len(),
            1,
            "another machine can use the same question ID"
        );
        hosts.receive(0, json!({"type":"response", "id":first["id"], "command":"answer_question", "success":false,
            "error":{"code":"invalid_answer", "message":"Choose an option"}}));
        hosts.answer(aso, "q7", answer("yes")).unwrap();
        let retry = sent(&mut hosts);
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0]["answers"], json!({"q7?":"yes"}));
        assert_eq!(retry[0]["hostId"], "aso");
    }

    #[test]
    fn an_answer_receipt_does_not_clear_a_matching_question_on_another_machine() {
        let question = question("q7", "s1", "none", "2026-11-26T10:00:00Z");
        let mut hosts = hub(
            json!({}),
            vec![],
            vec![
                on("aso", question.clone()),
                on("agent-server", question.clone()),
            ],
        );
        let first = ix(&hosts, "aso");
        let second = ix(&hosts, "agent-server");
        let mut requests = Vec::new();
        for machine in [first, second] {
            hosts
                .answer(
                    machine,
                    "q7",
                    Map::from_iter([("q7?".into(), json!("yes"))]),
                )
                .unwrap();
            requests.extend(sent(&mut hosts));
        }
        assert_eq!(requests.len(), 2);
        let mut resolved = question;
        resolved["state"] = json!("answered");
        let events = hosts.receive(
            0,
            ok(
                &requests[0]["id"],
                "answer_question",
                json!({"question":resolved}),
            ),
        );
        assert_eq!(
            events,
            at(
                first,
                vec![
                    HostEvent::Changed,
                    HostEvent::Answered {
                        question_id: "q7".into(),
                        delivery: "accepted".into()
                    }
                ]
            )
        );
        let inbox = hosts.inbox();
        assert_eq!(inbox.len(), 1);
        assert_eq!(
            (
                inbox[0].host,
                inbox[0].question_id.as_str(),
                &inbox[0].state
            ),
            (second, "q7", &InboxState::Sending)
        );
    }

    #[test]
    fn answers_go_to_the_origin_machine_without_attaching() {
        let mut hosts = hub(
            json!({}),
            vec![],
            vec![on(
                "aso",
                question("q7", "s1", "none", "2026-11-26T10:00:00Z"),
            )],
        );
        let aso = ix(&hosts, "aso");
        let mut answers = Map::new();
        answers.insert("q7?".into(), json!("yes"));
        hosts.answer(aso, "q7", answers).unwrap();
        let command = sent(&mut hosts).remove(0);
        assert_eq!(
            (&command["type"], &command["hostId"], &command["answers"]),
            (
                &json!("answer_question"),
                &json!("aso"),
                &json!({"q7?": "yes"})
            )
        );
        assert!(hosts.list[aso].attachment().is_none());
        assert_eq!(hosts.inbox()[0].state, InboxState::Sending);
        let mut answered = question("q7", "s1", "none", "2026-11-26T10:00:00Z");
        answered["state"] = json!("answered");
        let events = hosts.receive(
            0,
            ok(
                &command["id"],
                "answer_question",
                json!({"question": answered, "delivery": "delivered"}),
            ),
        );
        assert_eq!(
            events[1],
            Event::Host(
                aso,
                HostEvent::Answered {
                    question_id: "q7".into(),
                    delivery: "delivered".into()
                }
            )
        );
        assert!(hosts.inbox().is_empty());
    }

    /// Account `account` says hello as `hub_id` and lists its machines and sessions.
    fn link_account(
        hosts: &mut Hosts,
        account: usize,
        hub_id: &str,
        machines: Value,
        sessions: Value,
    ) {
        hosts.connected(account);
        let hello = hosts.take_outbox(account).remove(0);
        let data = json!({"version": 1, "hostId": hub_id, "serverInstanceId": "s", "features": []});
        hosts.receive(account, ok(&hello["id"], "hello", data));
        let lists = hosts.take_outbox(account);
        hosts.receive(
            account,
            ok(
                &lists[0]["id"],
                "list_machines",
                json!({"machines": machines}),
            ),
        );
        let sessions = json!({"sessions": sessions, "revision": 1});
        hosts.receive(account, ok(&lists[1]["id"], "list_sessions", sessions));
        hosts.receive(
            account,
            ok(&lists[2]["id"], "list_questions", json!({"questions": []})),
        );
    }

    #[test]
    fn two_accounts_on_one_machine_keep_their_machines_sessions_and_commands_apart() {
        // From aso: the user's hub agent-server, and Allison's account on it.
        let mut hosts = Hosts::new("agent-server", "aso.home");
        let allison = hosts.add_account("allison@agent-server");
        let online = |id: &str| json!({"hostId": id, "status": "online", "lastSeenAt": "2026-11-30T10:00:00Z"});
        link_account(
            &mut hosts,
            0,
            "agent-server",
            json!([online("agent-server"), online("aso")]),
            json!([session("mine", "/home/osso/p", Some("r1"))]),
        );
        link_account(
            &mut hosts,
            allison,
            "agent-server",
            json!([online("agent-server")]),
            json!([session("hers", "/home/allison/p", Some("r2"))]),
        );
        let names: Vec<_> = hosts
            .list
            .iter()
            .map(|h| (h.account, h.label.as_str(), h.local))
            .collect();
        assert_eq!(
            names,
            [
                (0, "agent-server", false),
                (0, "aso", true),
                (1, "agent-server (allison)", false)
            ]
        );
        let ids: Vec<_> = hosts
            .list
            .iter()
            .map(|h| {
                h.sessions
                    .iter()
                    .map(|s| s.session_id.as_str())
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(ids, [vec!["mine"], vec![], vec!["hers"]]);
        // Shown: this computer, then the user's hub, then Allison's.
        assert_eq!(shown_order(&hosts.list), [1, 0, 2]);
        assert!(hosts.is_hub(0) && hosts.is_hub(2) && !hosts.is_hub(1));

        // A command for Allison's machine goes only to her hub.
        hosts.attach(2, "hers").unwrap();
        assert!(hosts.take_outbox(0).is_empty());
        let attach = hosts.take_outbox(allison).remove(0);
        assert_eq!(
            (attach["type"].as_str(), attach["hostId"].as_str()),
            (Some("attach_session"), Some("agent-server"))
        );
        // The same response id on the user's hub is not hers.
        let attached = json!({"session": session("hers", "/home/allison/p", Some("r2")),
            "runtimeInstanceId": "r2", "firstSequence": 1, "mode": "control"});
        assert!(
            hosts
                .receive(0, ok(&attach["id"], "attach_session", attached.clone()))
                .is_empty()
        );
        assert!(hosts.list[2].attachment().is_none());
        hosts.receive(allison, ok(&attach["id"], "attach_session", attached));
        assert!(hosts.list[2].attachment().is_some());

        // A new snapshot of the user's sessions (a reconnect) leaves Allison's alone.
        let machines = json!([online("agent-server"), online("aso")]);
        link_account(&mut hosts, 0, "agent-server", machines, json!([]));
        assert!(hosts.list[0].sessions.is_empty());
        assert_eq!(hosts.list[2].sessions.len(), 1);
        assert!(hosts.list[2].attachment().is_some());

        // Her hub going down leaves the user's machines online.
        hosts.disconnected(allison, "ssh: connection refused".into());
        assert!(hosts.accounts[0].is_online() && hosts.list[0].is_online());
        assert_eq!(hosts.list[2].status, Status::Unknown);
        assert_eq!(hosts.require_hub(0), Ok(()));
        assert!(
            hosts
                .attach(2, "hers")
                .unwrap_err()
                .contains("allison@agent-server")
        );
    }

    #[test]
    fn a_machine_reported_later_is_added_after_the_others() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        hosts.receive(0, json!({"type": "machine_updated", "machine": {"hostId": "build-box", "status": "online"}}));
        let ids: Vec<_> = hosts.list.iter().map(|h| h.host_id.as_str()).collect();
        assert_eq!(ids, ["agent-server", "aso", "travel-laptop", "build-box"]);
        assert!(hosts.list[3].is_online());
    }

    #[test]
    fn each_machine_keeps_the_home_the_hub_reports_and_none_from_an_older_pi() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let aso = ix(&hosts, "aso");
        assert_eq!(hosts.list[0].home.as_deref(), Some("/home/osso"));
        assert_eq!(hosts.list[aso].home, None);
        // aso's pi is updated: its next link reports its home.
        hosts.receive(
            0,
            json!({"type": "machine_updated",
            "machine": {"hostId": "aso", "status": "online", "home": "/home/ana"}}),
        );
        assert_eq!(hosts.list[aso].home.as_deref(), Some("/home/ana"));
        hosts.receive(
            0,
            json!({"type": "machine_updated",
            "machine": {"hostId": "build-box", "status": "online", "home": "/Users/ci"}}),
        );
        let build = ix(&hosts, "build-box");
        assert_eq!(hosts.list[build].home.as_deref(), Some("/Users/ci"));
        hosts.receive(
            0,
            json!({"type": "machine_updated",
            "machine": {"hostId": "build-box", "status": "offline", "home": "/Users/ci"}}),
        );
        assert_eq!(hosts.list[build].home.as_deref(), Some("/Users/ci"));
    }

    #[test]
    fn each_machine_keeps_its_latest_load_and_none_once_offline() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let aso = ix(&hosts, "aso");
        assert_eq!(hosts.list[aso].load, None);
        let update = |status: &str, load: Value| {
            json!({"type": "machine_updated",
                "machine": {"hostId": "aso", "status": status, "load": load}})
        };
        hosts.receive(0, update("online", json!({"cpu": 12, "memory": 41})));
        assert_eq!(
            hosts.list[aso].load,
            Some(Load {
                cpu: 12,
                memory: 41
            })
        );
        hosts.receive(0, update("online", json!({"cpu": 97, "memory": 43})));
        assert_eq!(
            hosts.list[aso].load,
            Some(Load {
                cpu: 97,
                memory: 43
            })
        );
        // Malformed: no load shown rather than a wrong one.
        hosts.receive(0, update("online", json!({"cpu": 250, "memory": 43})));
        assert_eq!(hosts.list[aso].load, None);
        hosts.receive(0, update("offline", Value::Null));
        assert_eq!(hosts.list[aso].load, None);
    }

    #[test]
    fn list_directory_goes_to_its_machine_and_answers_with_the_subdirectories() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let aso = ix(&hosts, "aso");
        hosts.list_directory(aso, "/home/ana/").unwrap();
        let command = sent(&mut hosts).remove(0);
        assert_eq!(
            (&command["type"], &command["hostId"], &command["path"]),
            (
                &json!("list_directory"),
                &json!("aso"),
                &json!("/home/ana/")
            )
        );
        let entries = json!({"entries": [
            {"name": ".config", "dir": true},
            {"name": "Projects", "dir": true},
            {"name": "notes.txt", "dir": false},
        ]});
        assert_eq!(
            hosts.receive(0, on("aso", ok(&command["id"], "list_directory", entries))),
            [Event::Host(
                aso,
                HostEvent::Listed {
                    path: "/home/ana/".into(),
                    dirs: vec![".config".into(), "Projects".into()]
                }
            )]
        );

        // A path typed halfway does not exist: no subdirectories, no notice.
        hosts.list_directory(aso, "/home/ana/Pro/").unwrap();
        let command = sent(&mut hosts).remove(0);
        let missing = json!({"type": "response", "id": command["id"], "command": "list_directory",
            "success": false, "hostId": "aso", "error": {"code": "not_found", "message": "No such directory"}});
        assert_eq!(
            hosts.receive(0, missing),
            [Event::Host(
                aso,
                HostEvent::Listed {
                    path: "/home/ana/Pro/".into(),
                    dirs: vec![]
                }
            )]
        );

        let laptop = ix(&hosts, "travel-laptop");
        assert!(hosts.list_directory(laptop, "/").is_err(), "offline");
        assert!(sent(&mut hosts).is_empty());
    }

    #[test]
    fn move_session_goes_to_the_sessions_machine_plans_then_moves_it_off() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("rt-1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        hosts.move_session(aso, "s1", "agent-server", true).unwrap();
        let command = sent(&mut hosts).remove(0);
        let mut frame = command.clone();
        frame.as_object_mut().unwrap().remove("id");
        assert_eq!(
            frame,
            json!({"type": "move_session", "hostId": "aso", "sessionId": "s1",
                "toHostId": "agent-server", "dryRun": true})
        );
        let plan = json!({"dryRun": true, "sessionId": "s1", "name": "Footer fix", "fromHostId": "aso",
            "toHostId": "agent-server", "cwd": "/p", "mode": "full", "bytes": 4096,
            "folder": {"action": "clone", "origin": "git@github.com:o/p.git", "branch": "main", "repoPath": "/p"}});
        let planned = SessionMove {
            session_id: "s1".into(),
            name: Some("Footer fix".into()),
            to: "agent-server".into(),
            cwd: "/p".into(),
            tail: false,
            bytes: 4096,
            folder: FolderAction::Clone {
                origin: "git@github.com:o/p.git".into(),
                branch: "main".into(),
                repo_path: "/p".into(),
            },
            folder_message: None,
            archived_on: None,
        };
        assert_eq!(
            hosts.receive(0, on("aso", ok(&command["id"], "move_session", plan))),
            [Event::Host(
                aso,
                HostEvent::MovePlanned(Box::new(planned.clone()))
            )]
        );
        assert!(
            hosts.list[aso].session("s1").is_some(),
            "a plan moves nothing"
        );

        hosts
            .move_session(aso, "s1", "agent-server", false)
            .unwrap();
        let command = sent(&mut hosts).remove(0);
        assert_eq!(command["dryRun"], false);
        let moved = json!({"sessionId": "s1", "name": "Footer fix", "fromHostId": "aso",
            "toHostId": "agent-server", "cwd": "/p", "mode": "tail", "bytes": 60_000_000,
            "folder": {"action": "existing", "message": "Uses the existing folder /p."},
            "targetSessionPath": "/home/osso/.config/pi/agent/sessions/--p--/s1.jsonl",
            "archivedOn": "aso", "archivedPath": "/home/ana/s1.jsonl.zst"});
        let events = hosts.receive(0, on("aso", ok(&command["id"], "move_session", moved)));
        let result = SessionMove {
            tail: true,
            bytes: 60_000_000,
            folder: FolderAction::Existing,
            folder_message: Some("Uses the existing folder /p.".into()),
            archived_on: Some("aso".into()),
            ..planned
        };
        assert_eq!(
            events,
            [
                Event::Host(aso, HostEvent::Moved(Box::new(result))),
                Event::Host(aso, HostEvent::Changed)
            ]
        );
        assert!(hosts.list[aso].session("s1").is_none(), "archived on aso");
    }

    #[test]
    fn a_move_reply_without_a_plan_keeps_the_source_session_listed() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("rt-1")))],
            vec![],
        );
        let source = ix(&hosts, "aso");
        hosts
            .move_session(source, "s1", "agent-server", false)
            .unwrap();
        let command = sent(&mut hosts).remove(0);
        let events = hosts.receive(0, on("aso", ok(&command["id"], "move_session", json!({}))));
        assert_eq!(
            events,
            [Event::Host(
                source,
                HostEvent::Failed("move_session answered without a plan".into())
            )]
        );
        assert!(hosts.list[source].session("s1").is_some());
    }

    #[test]
    fn a_refused_move_is_a_notice_naming_both_machines_and_the_reason() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("rt-1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        hosts.move_session(aso, "s1", "agent-server", true).unwrap();
        let command = sent(&mut hosts).remove(0);
        let refused = json!({"type": "response", "id": command["id"], "command": "move_session",
            "success": false, "hostId": "aso",
            "error": {"code": "not_idle", "message": "Only an idle session can move: a turn is running."}});
        assert_eq!(
            hosts.receive(0, refused),
            [Event::Host(
                aso,
                HostEvent::Failed(
                    "Could not move the session from aso to agent-server: Only an idle session can move: a turn is running. (not_idle)"
                        .into()
                )
            )]
        );
        assert!(hosts.list[aso].session("s1").is_some());
        assert!(
            hosts
                .move_session(aso, "gone", "agent-server", true)
                .is_err()
        );
        let laptop = ix(&hosts, "travel-laptop");
        assert!(
            hosts.move_session(laptop, "s1", "aso", true).is_err(),
            "offline"
        );
        assert!(sent(&mut hosts).is_empty());
    }

    #[test]
    fn each_folder_action_reads_as_one_sentence() {
        let clone = FolderAction::Clone {
            origin: "git@github.com:o/p.git".into(),
            branch: "main".into(),
            repo_path: "/src/p".into(),
        };
        let worktree = FolderAction::Worktree {
            origin: "git@github.com:o/p.git".into(),
            branch: "feature".into(),
            repo_path: "/src/p".into(),
        };
        assert_eq!(
            [
                FolderAction::Existing,
                FolderAction::Create,
                clone,
                worktree
            ]
            .map(|action| action.describe("/src/p-wt", "aso")),
            [
                "aso has the folder /src/p-wt: the session uses it.",
                "aso has no folder /src/p-wt: it is created, empty.",
                "aso has no folder /src/p-wt: it clones git@github.com:o/p.git to /src/p and checks out main.",
                "aso has no folder /src/p-wt: it adds the worktree on branch feature to /src/p (cloned from git@github.com:o/p.git when missing).",
            ]
        );
    }

    #[test]
    fn an_empty_hub_id_cannot_start_inventory_requests() {
        let mut hosts = Hosts::new("agent-server", "aso");
        hosts.connected(0);
        let hello = sent(&mut hosts).remove(0);
        let events = hosts.receive(
            0,
            ok(&hello["id"], "hello", json!({"version":1,"hostId":""})),
        );
        assert_eq!(events, [Event::Rejected("hello without a hostId".into())]);
        assert!(sent(&mut hosts).is_empty());
    }

    #[test]
    fn an_empty_machine_id_does_not_create_a_sidebar_host() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        hosts.receive(
            0,
            json!({"type":"machine_updated","machine":{"hostId":"","status":"online"}}),
        );
        assert!(hosts.list.iter().all(|host| !host.host_id.is_empty()));
    }

    #[test]
    fn an_unsupported_protocol_version_is_refused() {
        let mut hosts = Hosts::new("agent-server", "aso");
        hosts.connected(0);
        let hello = sent(&mut hosts).remove(0);
        let events = hosts.receive(
            0,
            ok(
                &hello["id"],
                "hello",
                json!({"version": 2, "hostId": "agent-server"}),
            ),
        );
        assert_eq!(
            events,
            [Event::Rejected(
                "protocol version 2 (pi-desktop speaks 1)".into()
            )]
        );
        assert!(sent(&mut hosts).is_empty(), "no lists after a refusal");
    }

    fn failed(id: &Value, command: &str, code: &str) -> Value {
        json!({"type": "response", "id": id, "command": command, "success": false,
            "error": {"code": code, "message": code}})
    }

    /// The inner commands of the `session_rpc` frames in `frames`.
    fn inner(frames: &[Value]) -> Vec<&Value> {
        frames
            .iter()
            .filter(|c| c["type"] == "session_rpc")
            .map(|c| &c["command"]["type"])
            .collect()
    }

    #[test]
    fn a_missing_session_in_a_start_reply_only_reports_failure_for_the_current_request() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let machine = ix(&hosts, "aso");
        hosts
            .start_session(machine, "/previous", Some("old"))
            .unwrap();
        let previous = sent(&mut hosts).remove(0);
        hosts.start_session(machine, "/current", None).unwrap();
        let current = sent(&mut hosts).remove(0);
        let reply = |request: &Value| ok(&request["id"], "start_session", json!({}));
        assert!(hosts.receive(0, reply(&previous)).is_empty());
        assert_eq!(
            hosts.receive(0, reply(&current)),
            [Event::Host(
                machine,
                HostEvent::StartFailed("start_session answered without a session".into())
            )]
        );
        assert!(hosts.list[machine].sessions.is_empty());
        assert!(sent(&mut hosts).is_empty());
    }

    #[test]
    fn a_failed_resume_can_retry_without_combining_other_worker_starts() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", None))],
            vec![],
        );
        let machine = ix(&hosts, "aso");
        hosts.start_session(machine, "/p", Some("s1")).unwrap();
        let first = sent(&mut hosts).remove(0);
        let events = hosts.receive(0, failed(&first["id"], "start_session", "launch_failed"));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Host(_, HostEvent::StartFailed(_))))
        );
        for target in [Some("s1"), Some("s2"), None, None] {
            hosts.start_session(machine, "/p", target).unwrap();
        }
        let frames = sent(&mut hosts);
        let targets: Vec<_> = frames
            .iter()
            .map(|f| f["resumeSessionId"].as_str())
            .collect();
        assert_eq!(targets, [Some("s1"), Some("s2"), None, None]);
    }

    #[test]
    fn every_command_the_hub_lost_the_attachment_for_is_resent_after_one_reattach() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        hosts
            .session_rpc(aso, json!({"type": "prompt", "message": "one"}))
            .unwrap();
        hosts
            .session_rpc(aso, json!({"type": "steer", "message": "two"}))
            .unwrap();
        let in_flight = sent(&mut hosts);
        assert!(
            hosts
                .receive(
                    0,
                    failed(&in_flight[0]["id"], "session_rpc", "not_attached")
                )
                .is_empty()
        );
        assert!(
            hosts
                .receive(
                    0,
                    failed(&in_flight[1]["id"], "session_rpc", "not_attached")
                )
                .is_empty()
        );
        let reattach = sent(&mut hosts);
        let kinds: Vec<_> = reattach.iter().map(|c| &c["type"]).collect();
        assert_eq!(kinds, ["attach_session"]);
        hosts.receive(0, ok(&reattach[0]["id"], "attach_session", json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1", "firstSequence": 0, "mode": "control"})));
        let retried = sent(&mut hosts);
        assert_eq!(inner(&retried), ["prompt", "steer"]);
        for (first, retry) in in_flight.iter().zip(&retried) {
            assert_eq!(first["command"], retry["command"]);
            let events = hosts.receive(0, failed(&retry["id"], "session_rpc", "not_attached"));
            let [Event::Host(host, HostEvent::Rpc(reply))] = events.as_slice() else {
                panic!("second rejection did not reach the caller: {events:?}");
            };
            assert_eq!(*host, aso);
            assert_eq!(reply["id"], first["command"]["id"]);
            assert_eq!(reply["command"], first["command"]["type"]);
            assert_eq!(reply["success"], false);
        }
        assert!(sent(&mut hosts).is_empty());
    }

    #[test]
    fn recovery_replaces_attach_reads_but_retries_an_explicit_read() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let machine = ix(&hosts, "aso");
        attach(&mut hosts, machine, "s1", "r1");
        for kind in ["get_entries", "get_state", "get_commands"] {
            hosts.attach_read(machine, json!({"type":kind})).unwrap();
        }
        hosts
            .session_rpc(machine, json!({"type":"get_state", "id":"manual"}))
            .unwrap();
        let pending = sent(&mut hosts);
        for index in [0, 3] {
            hosts.receive(
                0,
                failed(&pending[index]["id"], "session_rpc", "not_attached"),
            );
        }
        let recovery = sent(&mut hosts);
        assert_eq!(recovery.len(), 1);
        assert_eq!(recovery[0]["type"], "attach_session");
        hosts.receive(0, ok(&recovery[0]["id"], "attach_session", json!({
            "session":session("s1","/p",Some("r1")), "runtimeInstanceId":"r1", "mode":"control", "firstSequence":0
        })));
        let replay = sent(&mut hosts);
        assert_eq!(inner(&replay), ["get_state"]);
        assert_eq!(replay[0]["command"], pending[3]["command"]);
        let stale_state =
            json!({"response":{"success":true,"command":"get_state","data":{"isStreaming":true}}});
        assert!(
            hosts
                .receive(0, ok(&pending[1]["id"], "session_rpc", stale_state))
                .is_empty()
        );
        assert!(
            hosts
                .receive(0, failed(&pending[2]["id"], "session_rpc", "not_attached"))
                .is_empty()
        );
        assert!(sent(&mut hosts).is_empty());
    }

    #[test]
    fn late_rpc_replies_from_a_previous_visit_do_not_change_the_reopened_session() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let machine = ix(&hosts, "aso");
        attach(&mut hosts, machine, "a", "r1");
        for command in ["get_state", "get_session_stats"] {
            hosts.session_rpc(machine, json!({"type":command})).unwrap();
        }
        let earlier = sent(&mut hosts);
        hosts.detach(machine);
        sent(&mut hosts);
        attach(&mut hosts, machine, "b", "r2");
        hosts.detach(machine);
        sent(&mut hosts);
        attach(&mut hosts, machine, "a", "r1");
        hosts
            .session_rpc(machine, json!({"type":"get_state"}))
            .unwrap();
        let current = sent(&mut hosts).remove(0);
        let state = |request: &Value, model: &str| {
            json!({"type":"response", "success":true,
            "command":"get_state", "id":request["command"]["id"], "data":{"model":{"id":model}}})
        };
        let current_state = state(&current, "cedar");
        assert_eq!(
            hosts.receive(
                0,
                ok(
                    &current["id"],
                    "session_rpc",
                    json!({"response":current_state})
                )
            ),
            [Event::Host(machine, HostEvent::Rpc(current_state))]
        );
        // Late replies reach the app only as replies of a left session.
        let late_state = state(&earlier[0], "maple");
        assert_eq!(
            hosts.receive(
                0,
                ok(
                    &earlier[0]["id"],
                    "session_rpc",
                    json!({"response":late_state.clone()})
                )
            ),
            [Event::Host(machine, HostEvent::LeftRpc(late_state))]
        );
        let events = hosts.receive(0, failed(&earlier[1]["id"], "session_rpc", "not_attached"));
        let [Event::Host(_, HostEvent::LeftRpc(rejected))] = events.as_slice() else {
            panic!("an old rejection must not reach the reopened session: {events:?}");
        };
        assert_eq!(rejected["id"], earlier[1]["command"]["id"]);
        assert_eq!(rejected["success"], false);
        assert!(
            sent(&mut hosts).is_empty(),
            "an old rejection must not reopen the attachment"
        );
    }

    #[test]
    fn a_response_that_arrives_while_the_session_reattaches_reaches_the_app() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        hosts
            .session_rpc(aso, json!({"type": "clear_queue", "id": "q"}))
            .unwrap();
        let clear = sent(&mut hosts).remove(0);
        hosts.receive(
            0,
            on(
                "aso",
                json!({"type": "resync_required", "scope": "session", "sessionId": "s1"}),
            ),
        );
        assert_eq!(sent(&mut hosts)[0]["type"], "attach_session");
        let restored = json!({"type": "response", "id": "q", "command": "clear_queue", "success": true,
            "data": {"steering": ["typed earlier"], "followUp": []}});
        let events = hosts.receive(
            0,
            ok(&clear["id"], "session_rpc", json!({"response": restored})),
        );
        assert_eq!(events, [Event::Host(aso, HostEvent::Rpc(restored))]);
    }

    #[test]
    fn commands_queued_for_a_session_that_was_left_are_not_sent_when_it_reopens() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        hosts.attach(aso, "s1").unwrap();
        let first = sent(&mut hosts).remove(0);
        hosts
            .session_rpc(aso, json!({"type": "prompt", "message": "abandoned"}))
            .unwrap();
        hosts.detach(aso);
        // The first attach comes back after the user left: it is undone.
        hosts.receive(0, ok(&first["id"], "attach_session", json!({
            "session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1", "firstSequence": 0, "mode": "control"})));
        assert_eq!(sent(&mut hosts)[0]["type"], "detach_session");
        attach(&mut hosts, aso, "s1", "r1");
        assert_eq!(inner(&sent(&mut hosts)), Vec::<&Value>::new());
    }

    #[test]
    fn a_late_attach_error_cannot_cancel_or_downgrade_a_reopened_session() {
        for code in ["snapshot_failed", "not_running", "controller_busy"] {
            let mut hosts = hub(
                json!({}),
                vec![on("aso", session("s1", "/p", Some("r1")))],
                vec![],
            );
            let aso = ix(&hosts, "aso");
            hosts.attach(aso, "s1").unwrap();
            let old = sent(&mut hosts).remove(0);
            hosts.detach(aso);
            hosts.attach(aso, "s1").unwrap();
            let current = sent(&mut hosts).remove(0);
            let stale = hosts.receive(0, failed(&old["id"], "attach_session", code));
            assert!(stale.is_empty(), "{code}: {stale:?}");
            let snapshot = json!({"messages":[{"role":"user","content":"saved note"}]});
            let reply = ok(
                &current["id"],
                "attach_session",
                json!({"mode":"control", "firstSequence":1,
                "runtimeInstanceId":"r1", "snapshot":{"get_messages":snapshot}}),
            );
            let events = hosts.receive(0, reply);
            assert!(events.iter().any(|event| matches!(event, Event::Host(_, HostEvent::Attached {read_only:false, history, ..}) if history == &snapshot)));
            assert!(
                sent(&mut hosts).is_empty(),
                "{code}: unexpected observe or detach"
            );
        }
    }

    #[test]
    fn a_late_success_cannot_replace_a_newer_snapshot_or_rewind_its_replay_boundary() {
        let mut hosts = hub(json!({}), vec![], vec![]);
        let machine = ix(&hosts, "aso");
        hosts.attach(machine, "a").unwrap();
        let first = sent(&mut hosts).remove(0);
        hosts.detach(machine);
        attach(&mut hosts, machine, "b", "other");
        hosts.detach(machine);
        sent(&mut hosts);
        attach(&mut hosts, machine, "a", "r1"); // firstSequence: 10
        let old = json!({"mode":"control", "runtimeInstanceId":"r1", "firstSequence":5,
            "snapshot":{"get_messages":{"messages":[{"role":"user","content":"obsolete"}]}}});
        assert!(
            hosts
                .receive(0, ok(&first["id"], "attach_session", old))
                .is_empty()
        );
        assert!(
            sent(&mut hosts).is_empty(),
            "the reopened session must stay attached"
        );
        let live = |sequence| {
            on(
                "aso",
                json!({"type":"session_event", "sessionId":"a",
            "runtimeInstanceId":"r1", "sequence":sequence, "event":{"type":"agent_start"}}),
            )
        };
        assert!(hosts.receive(0, live(9)).is_empty());
        assert_eq!(
            hosts.receive(0, live(10)),
            [Event::Host(
                machine,
                HostEvent::Rpc(json!({"type":"agent_start"}))
            )]
        );
    }

    #[test]
    fn a_session_opened_twice_before_its_attach_answers_stays_attached() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        hosts.attach(aso, "s1").unwrap();
        let first = sent(&mut hosts).remove(0);
        // A second click on the row while it opens: leave, then open again.
        hosts.detach(aso);
        hosts.attach(aso, "s1").unwrap();
        let second = sent(&mut hosts).remove(0);
        let attached = |sequence: u64| {
            json!({"session": session("s1", "/p", Some("r1")), "runtimeInstanceId": "r1",
                "firstSequence": sequence, "mode": "control"})
        };
        let opened = Event::Host(
            aso,
            HostEvent::Attached {
                session_id: "s1".into(),
                read_only: false,
                dialogs: Vec::new(),
                history: Value::Null,
                agents: Value::Null,
            },
        );
        assert!(
            hosts
                .receive(0, ok(&first["id"], "attach_session", attached(5)))
                .contains(&opened)
        );
        assert!(
            hosts
                .receive(0, ok(&second["id"], "attach_session", attached(8)))
                .contains(&opened)
        );
        assert!(
            sent(&mut hosts).is_empty(),
            "no detach_session: the server has one attachment per session"
        );
        let event = |sequence: u64| {
            on(
                "aso",
                json!({"type": "session_event", "sessionId": "s1", "runtimeInstanceId": "r1",
                    "sequence": sequence, "event": {"type": "agent_start", "n": sequence}}),
            )
        };
        assert!(
            hosts.receive(0, event(7)).is_empty(),
            "in the second snapshot"
        );
        assert_eq!(hosts.receive(0, event(8)).len(), 1);
    }

    #[test]
    fn a_command_typed_while_a_session_opens_on_a_machine_that_went_offline_waits() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        hosts.attach(aso, "s1").unwrap();
        sent(&mut hosts);
        hosts.receive(
            0,
            json!({"type": "machine_updated",
            "machine": {"hostId": "aso", "status": "offline"}}),
        );
        hosts
            .session_rpc(aso, json!({"type": "prompt", "message": "later"}))
            .unwrap();
        hosts.receive(
            0,
            json!({"type": "machine_updated",
            "machine": {"hostId": "aso", "status": "online"}}),
        );
        sent(&mut hosts);
        attach(&mut hosts, aso, "s1", "r1");
        assert_eq!(inner(&sent(&mut hosts)), ["prompt"]);
    }

    #[test]
    fn detaching_from_an_attachment_the_server_already_dropped_is_no_failure() {
        let mut hosts = hub(
            json!({}),
            vec![on("aso", session("s1", "/p", Some("r1")))],
            vec![],
        );
        let aso = ix(&hosts, "aso");
        attach(&mut hosts, aso, "s1", "r1");
        hosts.detach(aso);
        let detach = sent(&mut hosts).remove(0);
        assert_eq!(detach["type"], "detach_session");
        let events = hosts.receive(0, failed(&detach["id"], "detach_session", "not_attached"));
        assert_eq!(events, []);
    }
}
