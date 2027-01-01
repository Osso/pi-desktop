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

use futures::channel::oneshot;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopAlert {
    Question,
    Completed,
    Error,
}

/// What changed on one machine.
#[derive(Clone, Debug, PartialEq)]
pub enum HostEvent {
    /// The machine is linked to the hub (again).
    Online,
    /// The machine's link to the hub is gone; `attached` was open there.
    Offline {
        attached: Option<String>,
    },
    /// An RPC event or response of the attached session, unwrapped.
    Rpc(Value),
    /// The response to a command of a session left before it answered.
    LeftRpc(Value),
    /// Sessions or questions changed.
    Changed,
    DesktopAlert {
        kind: DesktopAlert,
        session_id: String,
        event_id: String,
    },
    /// The access requests view should show a device-listener error as a notice.
    DeviceRequestFailed(String),
    /// Result of a subscription login action; list failures stay in Host::logins.
    LoginAction {
        id: String,
        result: Result<Option<LoginFlow>, String>,
    },
    /// A `set_project_quota` reply: the host inventory already holds the
    /// server read-back; this only clears the panel's busy/error state.
    ProjectQuotaSet {
        project_id: String,
        result: Result<(), String>,
    },
    /// A `set_account_quota` reply: the host inventory already holds the
    /// server read-back; this only clears the panel's busy/error state.
    AccountQuotaSet {
        user: String,
        result: Result<(), String>,
    },
    Attached {
        session_id: String,
        read_only: bool,
        /// The snapshot's `pending_dialogs`: the `extension_ui_request`
        /// frames of the dialogs open when the client attached.
        dialogs: Vec<Value>,
        queue_update: Value,
        /// The snapshot's `get_messages` data, including tool start times.
        history: Value,
        /// The snapshot's `get_agents` data, null if omitted.
        agents: Value,
    },
    /// The attached session's worker stopped or the session went away.
    AttachmentEnded {
        session_id: String,
    },
    /// A new, resumed, forked or cloned session started.
    Started {
        session_id: String,
        text: Option<String>,
    },
    /// `start_session` (new or resume) failed; the text is for the New
    /// session page or a notice.
    StartFailed(String),
    SessionActionFailed(String),
    StopFailed {
        request_id: u64,
        text: String,
    },
    Answered {
        question_id: String,
        delivery: String,
    },
    /// The machine sent its whole question list, e.g. after a link loss.
    QuestionsListed,
    /// The machine did not take an answer.
    AnswerFailed {
        question_id: String,
        text: String,
    },
    /// `list_directory` of `path` answered: its subdirectories' names, none
    /// when it failed (a partly typed path does not exist).
    Listed {
        path: String,
        dirs: Vec<String>,
    },
    /// A `move_session` dry run passed every check: the plan to confirm.
    MovePlanned(Box<SessionMove>),
    /// `move_session` moved the session off this machine.
    Moved(Box<SessionMove>),
    /// A `preview_project_move` reply: the plan, or why it was refused.
    ProjectMovePreview(ProjectMoveRequest, Result<Box<ProjectMovePlan>, String>),
    /// A confirming `project_move` reply; inventory already merged.
    ProjectMoveFinished(ProjectMoveRequest, Result<(), String>),
    /// `unarchive_session` restored the session: it is listed again;
    /// `open` asks to open it.
    Unarchived {
        session_id: String,
        open: bool,
    },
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
    /// Only an observer created by controller_busy can retry on re-selection.
    pub controller_busy: bool,
    /// First acceptable sequence. None after receiving the largest wire sequence.
    next_sequence: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AttachMode {
    Control,
    Observe,
    BusyObserver,
}

/// The data of a `read_session_file` (`mimeType`, base64 `data`) or
/// `write_session_file` (`path`) reply, or its error.
pub type FileReply = oneshot::Receiver<Result<Value, String>>;

/// What an outer command id was for.
#[derive(Debug)]
enum Pending {
    Hello,
    ListMachines,
    ListSessions,
    ListQuestions,
    ListDeviceRequests,
    ListLogins,
    ListProjectQuotas,
    ListSubscriptions,
    /// A reading or a change; both answer with the defaults.
    DefaultModel,
    SetProjectQuota {
        project_id: String,
    },
    SetAccountQuota {
        user: String,
        /// The read-back ceiling the server sets: the requested limit
        /// rounded up to whole KiB (see `account_disk_ceiling`).
        expected_disk_max_bytes: u64,
    },
    LoginAction {
        id: String,
        start: bool,
    },
    DecideDeviceRequest {
        fingerprint: String,
        decision: DeviceDecision,
    },
    Start {
        resume: Option<String>,
        open: bool,
    },
    Unload {
        session_id: String,
    },
    Stop {
        request_id: u64,
    },
    /// `delete_session` or `archive_session` (`verb`): the session leaves the list.
    Remove {
        session_id: String,
        verb: &'static str,
    },
    Rename {
        session_id: String,
    },
    ListArchived {
        /// Successful restores since this machine's archive read began.
        restored: HashSet<String>,
    },
    /// `unarchive_session`; `open` opens the session once restored.
    Unarchive {
        session_id: String,
        open: bool,
    },
    Attach {
        session_id: String,
        mode: AttachMode,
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
    /// `read_session_file` or `write_session_file`; dropped with the connection.
    SessionFile(oneshot::Sender<Result<Value, String>>),
    /// `move_session` to machine `to`; `dry_run` asks for the plan only.
    Move {
        session_id: String,
        to: String,
        dry_run: bool,
    },
    /// `preview_project_move`, or the confirming `project_move`.
    ProjectMove {
        request: ProjectMoveRequest,
        confirm: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RpcAttempt {
    Initial,
    Retry,
    /// Dispatch an explicit action without replay after reattachment.
    Once,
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
    /// Inventory reads return a list and belong to the connection that requested it.
    fn inventory_field(&self) -> Option<&'static str> {
        match self {
            Self::ListMachines => Some("machines"),
            Self::ListSessions | Self::ListArchived { .. } => Some("sessions"),
            Self::ListQuestions => Some("questions"),
            Self::ListDeviceRequests => Some("requests"),
            Self::ListLogins => Some("logins"),
            Self::ListProjectQuotas => Some("projects"),
            _ => None,
        }
    }

    /// Reject incomplete replies before dispatching them to the view.
    fn response_data(&self, mut message: Value) -> Result<Value, Value> {
        if message["success"] != true {
            return Err(message["error"].take());
        }
        let data = message["data"].take();
        if matches!(self, Self::Rpc { .. }) && !data["response"].is_object() {
            return Err(json!("session_rpc returned no response object"));
        }
        if let Some(field) = self.inventory_field()
            && !data[field].is_array()
        {
            return Err(Value::String(format!(
                "Inventory response has no {field} array"
            )));
        }
        Ok(data)
    }
}

#[derive(Debug)]
pub struct Host {
    pub host_id: String,
    /// The account (hub connection) that reports this machine: an index
    /// into [`Hosts::accounts`]; 0 is the user's own.
    pub account: usize,
    /// `account` is this computer's own link, not a hub's.
    direct: bool,
    /// Its Supervisor is out of reach: questions that wait for a review
    /// are the user's.
    supervisor_away: bool,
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
    /// The reported shutdown time, in Unix seconds, cleared when the link comes online.
    pub stopping_at: Option<i64>,
    /// CPU and memory use, whole percents, from `list_machines` /
    /// `machine_updated` while online; None offline or from an older pi.
    pub load: Option<Load>,
    pub disk: Option<DiskSpace>,
    /// The last known sessions; kept while offline.
    pub sessions: Vec<SessionSummary>,
    /// The archived sessions of the last `list_archived_sessions`.
    pub archived: Vec<SessionSummary>,
    /// Open questions by id; kept while offline.
    pub questions: BTreeMap<String, QuestionSummary>,
    /// Open password prompts; kept while the hub is unreachable.
    pub secret_prompts: Vec<SecretPrompt>,
    /// Questions with an `answer_question` in flight.
    answering: HashSet<String>,
    pub device_requests: Vec<DeviceRequest>,
    pub logins: LoginList,
    pub quotas: ProjectQuotaList,
    /// Account disk quotas the hub lists alongside the projects; empty
    /// until a quota reply lists them, and cleared with the link.
    pub account_quotas: Vec<AccountQuota>,
    /// The proxy logins this hub reads; empty for any other machine.
    pub subscriptions: Subscriptions,
    pub default_model: DefaultModel,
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
    /// A cached busy turn from a lost link is not evidence of a live transition.
    disconnected_turns: HashMap<String, SessionTurn>,
    /// Numbers inner RPC commands that come without an id.
    next_rpc: u64,
    /// One project move at a time on this machine.
    project_move_pending: bool,
    /// Commands for this machine; [`Hosts`] sends them tagged with `hostId`.
    requests: Vec<(Value, Pending)>,
}

impl Host {
    pub(crate) fn new(host_id: String, local: bool) -> Self {
        Self {
            label: host_id.clone(),
            host_id,
            account: 0,
            direct: false,
            supervisor_away: false,
            status: Status::Unknown,
            local,
            home: None,
            last_seen_at: None,
            stopping_at: None,
            load: None,
            disk: None,
            sessions: Vec::new(),
            archived: Vec::new(),
            questions: BTreeMap::new(),
            secret_prompts: Vec::new(),
            answering: HashSet::new(),
            device_requests: Vec::new(),
            logins: LoginList::default(),
            quotas: ProjectQuotaList::default(),
            account_quotas: Vec::new(),
            subscriptions: Subscriptions::default(),
            default_model: DefaultModel::default(),
            attached: None,
            attaching: None,
            attach_attempt: 0,
            last_applied_attach: 0,
            visit: 0,
            outbox: Vec::new(),
            sessions_revision: None,
            questions_revision: None,
            disconnected_turns: HashMap::new(),
            next_rpc: 0,
            project_move_pending: false,
            requests: Vec::new(),
        }
    }

    /// The account whose user owns this machine.
    pub fn user(&self) -> usize {
        if self.direct { 0 } else { self.account }
    }

    /// Forget what belonged to the link; sessions and questions stay as
    /// last known. Returns the session that was attached.
    fn reset_link(&mut self) -> Option<String> {
        self.answering.clear();
        self.device_requests.clear();
        self.logins = LoginList::default();
        self.quotas = ProjectQuotaList::default();
        self.account_quotas.clear();
        self.subscriptions.reading = false;
        self.default_model.busy = false;
        self.disk = None;
        self.project_move_pending = false;
        self.requests.clear();
        self.sessions_revision = None;
        self.questions_revision = None;
        self.disconnected_turns = self
            .sessions
            .iter()
            .filter_map(|session| {
                let turn = session.turn.filter(|turn| turn.busy)?;
                Some((session.session_id.clone(), turn))
            })
            .collect();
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

    /// Forget an answer that was never sent, so the question can be retried.
    pub(super) fn forget_answering(&mut self, question_id: &str) {
        self.answering.remove(question_id);
    }

    /// Whether open question `q` waits for the user.
    pub fn is_for_user(&self, q: &QuestionSummary) -> bool {
        q.is_for_user()
            || (self.supervisor_away && q.state == "pending" && q.review == "supervisor")
    }

    /// Questions for the user, without those whose answer is in flight:
    /// an answered question leaves at once, so it cannot be answered twice.
    fn inbox_questions(&self) -> impl Iterator<Item = &QuestionSummary> {
        self.questions
            .values()
            .filter(|q| self.is_for_user(q) && !self.answering.contains(q.id()))
    }

    fn request_questions(&mut self) {
        self.request(json!({"type": "list_questions"}), Pending::ListQuestions);
    }

    pub fn require_online(&self) -> Result<(), String> {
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

    /// Start a worker in a managed project: the server picks the project's
    /// default checkout, so no `cwd` is sent.
    fn start_project_session(&mut self, project_id: &str) -> Result<(), String> {
        self.require_online()?;
        self.request(
            json!({"type": "start_session", "projectId": project_id}),
            Pending::Start {
                resume: None,
                open: true,
            },
        );
        Ok(())
    }

    /// Start a separate worker with the selected branch or the current leaf.
    fn branch_session(&mut self, session_id: &str, entry_id: Option<&str>) -> Result<(), String> {
        self.require_online()?;
        let command = match entry_id {
            Some(entry_id) => {
                json!({"type": "fork_session", "sessionId": session_id, "entryId": entry_id})
            }
            None => json!({"type": "clone_session", "sessionId": session_id}),
        };
        self.request(
            command,
            Pending::Start {
                resume: None,
                open: true,
            },
        );
        Ok(())
    }

    /// Import a session file on this machine into a separate worker.
    fn import_session(&mut self, path: &str) -> Result<(), String> {
        self.require_online()?;
        self.request(
            json!({"type": "import_session", "path": path}),
            Pending::Start {
                resume: None,
                open: true,
            },
        );
        Ok(())
    }

    fn worker_command(&self, command: &str, session_id: &str) -> Result<Value, String> {
        self.require_online()?;
        let session = self
            .session(session_id)
            .ok_or_else(|| format!("{session_id} is not listed on {}", self.host_id))?;
        let mut frame = json!({"type":command, "sessionId":session_id});
        if let Some(runtime) = session.server_runtime_id() {
            frame["runtimeInstanceId"] = json!(runtime);
        } else if command != "stop_session" || !session.is_unloaded() {
            return Err("This session has no running server worker".into());
        }
        Ok(frame)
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

    /// Read a file as `session_id` sees it. The session need not be loaded or attached.
    fn read_session_file(&mut self, session_id: &str, path: &str) -> Result<FileReply, String> {
        self.require_online()?;
        let (reply, receiver) = oneshot::channel();
        self.request(
            json!({"type": "read_session_file", "sessionId": session_id, "path": path}),
            Pending::SessionFile(reply),
        );
        Ok(receiver)
    }

    /// Store a file for `session_id`; the reply has the path at which its agent reads it.
    fn write_session_file(
        &mut self,
        session_id: &str,
        name: &str,
        data: &str,
    ) -> Result<FileReply, String> {
        self.require_online()?;
        let (reply, receiver) = oneshot::channel();
        self.request(
            json!({"type": "write_session_file", "sessionId": session_id, "name": name, "data": data}),
            Pending::SessionFile(reply),
        );
        Ok(receiver)
    }

    /// Ask for the machine's archived sessions.
    fn list_archived(&mut self) -> Result<(), String> {
        self.require_online()?;
        self.request(
            json!({"type": "list_archived_sessions"}),
            Pending::ListArchived {
                restored: HashSet::new(),
            },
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
        self.request_attach(session_id, AttachMode::Control);
        Ok(())
    }

    fn request_attach(&mut self, session_id: &str, mode: AttachMode) {
        self.attach_attempt += 1;
        let wire_mode = if mode == AttachMode::Control {
            "control"
        } else {
            "observe"
        };
        self.request(
            json!({"type": "attach_session", "sessionId": session_id, "mode": wire_mode}),
            Pending::Attach {
                session_id: session_id.to_owned(),
                mode,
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
        self.send_rpc(command, RpcAttempt::Initial).map(|_| ())
    }

    fn session_rpc_once(&mut self, session_id: &str, command: Value) -> Result<(), String> {
        self.require_online()?;
        let attachment = self
            .attachment()
            .filter(|attachment| attachment.session_id == session_id)
            .ok_or("The original session is not attached.")?;
        if attachment.read_only {
            return Err("The original session is open read-only.".into());
        }
        self.send_rpc(command, RpcAttempt::Once).map(|_| ())
    }

    /// True if sent or queued; false if the next snapshot replaces the read.
    fn send_rpc(&mut self, mut command: Value, attempt: RpcAttempt) -> Result<bool, String> {
        let Some(attached) = self.attached.as_ref() else {
            return match &self.attaching {
                // The new snapshot schedules its own reads for the current selection.
                Some(_) if matches!(attempt, RpcAttempt::AttachRead(_)) => Ok(false),
                Some((session_id, _)) => {
                    self.outbox.push((session_id.clone(), command, attempt));
                    Ok(true)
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
        Ok(true)
    }

    /// Answer an inbox question at its origin machine.
    fn answer(
        &mut self,
        question_id: &str,
        answers: Map<String, Value>,
    ) -> Result<(Value, Pending), String> {
        self.send_answer(question_id, "answers", Value::Object(answers))
    }

    /// Dismiss an inbox question at its origin machine, so its asker stops waiting.
    fn cancel(&mut self, question_id: &str) -> Result<(Value, Pending), String> {
        self.send_answer(question_id, "cancelled", Value::Bool(true))
    }

    /// `field` is `answers` or `cancelled`. Marks the question as being
    /// answered but does not queue the frame: the caller assigns the
    /// request id, signs when needed, and enqueues.
    fn send_answer(
        &mut self,
        question_id: &str,
        field: &str,
        value: Value,
    ) -> Result<(Value, Pending), String> {
        self.require_online()?;
        if !self.questions.contains_key(question_id) {
            return Err("The question is no longer open".to_owned());
        }
        if !self.answering.insert(question_id.to_owned()) {
            return Err("An answer is already being sent for this question".to_owned());
        }
        let mut command = json!({"type": "answer_question", "questionId": question_id});
        command[field] = value;
        Ok((
            command,
            Pending::Answer {
                question_id: question_id.to_owned(),
            },
        ))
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
}

fn parse_host_id(tag: &Value) -> Option<&str> {
    tag.as_str().filter(|id| !id.is_empty())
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
mod default_model;
mod device_requests;
mod dismissed;
mod inbox;
mod incoming;
mod logins;
mod project_move;
mod quotas;
mod subscriptions;
mod summary;
pub use accounts::{Hosts, shown_order};
pub use default_model::{DefaultChange, DefaultModel, Defaults};
pub use device_requests::{DeviceDecision, DeviceRequest};
pub use dismissed::DismissedSessions;
pub use inbox::{IdleSession, InboxItem, InboxState, SecretPromptItem};
pub use logins::{Login, LoginAction, LoginFlow, LoginList};
pub use project_move::{ProjectMovePlan, ProjectMoveRequest};
pub use quotas::{AccountQuota, DataDisk, ProjectQuota, ProjectQuotaList, QuotaLimits};
pub use subscriptions::{LimitUse, Subscription, Subscriptions};
#[cfg(test)]
pub use summary::FolderAction;
pub use summary::{
    AttachedTurn, DiskSpace, Load, QuestionSummary, SecretPrompt, SessionMove, SessionSummary,
    SessionTurn, session_busy,
};
use summary::{SessionIdSource, short_id};
pub(crate) use summary::{unix_millis_of, unix_seconds_of};

#[cfg(test)]
mod tests;
