//! The hub's session, question, move and machine-load records (docs/pi-server-design.md
//! §4), parsed into the fields pi-desktop uses.

use serde_json::Value;

use crate::agents::Agent;
use crate::questions::QuestionsRequest;

pub(super) fn inventory_id(value: &Value) -> Option<&str> {
    value.as_str().filter(|id| !id.trim().is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// A worker of `pi server`: attachable while it runs.
    Server,
    /// A terminal (TUI) session. Running: opens in its TUI; ended: resumed
    /// under the server when opened.
    External,
}

/// The worker's turn state and when it began, in Unix milliseconds: a
/// turn that ends within the second still changes `since_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionTurn {
    pub busy: bool,
    pub since_ms: i64,
}

impl SessionTurn {
    fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            busy: value["busy"].as_bool()?,
            since_ms: unix_millis_of(&value["since"])?,
        })
    }
}

/// The open session's turn as this client sees it, ahead of the hub's summary.
#[derive(Clone, Copy, Debug)]
pub struct AttachedTurn<'a> {
    pub host: usize,
    pub session_id: &'a str,
    pub busy: bool,
}

/// Whether `session` on machine `host` is working: the open session's own
/// state, else the summary's turn and working agents. None: no turn known.
/// The sidebar, the inbox and the session list all use this.
pub fn session_busy(
    attached: Option<AttachedTurn>,
    host: usize,
    session: &SessionSummary,
) -> Option<bool> {
    attached
        .filter(|open| open.host == host && open.session_id == session.session_id)
        .map(|open| open.busy)
        .or_else(|| session.display_turn().map(|turn| turn.busy))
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
    /// `turn.supervisorWait`: the turn ended, and the Supervisor will review the goal later.
    pub supervisor_wait: bool,
    pub goal_active: bool,
    pub session_path: Option<String>,
    /// `"<provider>/<modelId>"` of the main thread; absent until the session records one.
    pub model: Option<String>,
    /// The session's active sub-agents; the hub omits `agents` when there are none.
    pub agents: Vec<Agent>,
    /// The configured Supervisor session (Ctrl+0).
    pub supervisor: bool,
    /// `computerUse`: the user allowed this session to drive the display.
    pub computer_use: bool,
    /// The session's own LAN permission, not its Internet access.
    pub local_network: bool,
    pub browser_use: bool,
    pub warp_access: bool,
    pub server_control: bool,
    /// None hides the toggle. A prior grant remains revocable after eligibility ends.
    pub allow_deployments: Option<bool>,
    pub journal_access: Option<bool>,
    /// Pi server does not unload the session when it is idle.
    pub keep_open: bool,
    /// Pi server unloaded the idle session; a resume wakes it.
    pub unloaded: bool,
    /// When Pi server resumes the session by itself (`schedule_resume`), in Unix
    /// milliseconds; also present while the session is loaded.
    pub scheduled_resume_ms: Option<i64>,
    /// Pi server is restoring the saved session; its worker is not ready yet.
    pub loading: bool,
    /// The managed project the session runs in; absent for ordinary paths.
    pub project_id: Option<String>,
}

/// A start reply identifies the worker to attach to. Later updates for the
/// same transcript can carry the transcript's ID instead.
pub(super) enum SessionIdSource {
    Listed,
    StartReply,
}

impl SessionSummary {
    pub fn from_value(value: &Value) -> Option<Self> {
        let text = |key: &str| {
            let text = value[key].as_str().filter(|text| !text.trim().is_empty());
            text.map(str::to_owned)
        };
        let eligible = value["deployEligible"].as_bool() == Some(true);
        let enrolled_flag = |key: &str| {
            let enabled = value[key].as_bool() == Some(true);
            (eligible || enabled).then_some(enabled)
        };
        Some(Self {
            allow_deployments: enrolled_flag("allowDeployments"),
            journal_access: enrolled_flag("journalAccess"),
            session_id: inventory_id(&value["sessionId"])?.to_owned(),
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
            runtime_instance_id: text("runtimeInstanceId"),
            last_active_ms: unix_millis_of(&value["lastActiveAt"]),
            turn: SessionTurn::from_value(&value["turn"]),
            supervisor_wait: value["turn"]["supervisorWait"].as_bool() == Some(true),
            goal_active: value["goalActive"].as_bool() == Some(true),
            session_path: text("sessionPath"),
            model: text("model"),
            agents: value["agents"]
                .as_array()
                .map(|agents| agents.iter().filter_map(Agent::from_summary).collect())
                .unwrap_or_default(),
            supervisor: value["supervisor"].as_bool() == Some(true),
            computer_use: value["computerUse"].as_bool() == Some(true),
            local_network: value["localNetwork"].as_bool() == Some(true),
            browser_use: value["browserUse"].as_bool() == Some(true),
            warp_access: value["warpAccess"].as_bool() == Some(true),
            server_control: value["serverControl"].as_bool() == Some(true),
            keep_open: value["keepOpen"].as_bool() == Some(true),
            unloaded: value["unloaded"].as_bool() == Some(true),
            scheduled_resume_ms: unix_millis_of(&value["scheduledResumeAt"]),
            loading: value["loading"].as_bool() == Some(true),
            project_id: text("projectId"),
        })
    }

    pub fn last_active_seconds(&self) -> Option<i64> {
        self.last_active_ms.map(|ms| ms.div_euclid(1000))
    }

    /// Keep the main worker's own turn intact for its timer and controls.
    pub fn display_turn(&self) -> Option<SessionTurn> {
        let mut turn = self.turn?;
        turn.busy |= self.running && self.agents.iter().any(Agent::is_working);
        Some(turn)
    }

    /// A wake can retain the unloaded marker until the new worker is ready.
    pub fn is_unloaded(&self) -> bool {
        self.unloaded && !self.loading && !self.running
    }

    /// When an unloaded session wakes by itself, in Unix milliseconds.
    pub fn wakes_at_ms(&self) -> Option<i64> {
        self.scheduled_resume_ms.filter(|_| self.is_unloaded())
    }

    /// A server worker runs it: it can be attached and stopped.
    pub fn is_live(&self) -> bool {
        self.server_runtime_id().is_some()
    }

    pub(super) fn server_runtime_id(&self) -> Option<&str> {
        if self.running && self.owner == Owner::Server {
            self.runtime_instance_id.as_deref()
        } else {
            None
        }
    }

    /// The runtime id a project move needs: this session's live server
    /// worker, when the session is ordinary (no managed project, not the
    /// Supervisor) and running. The row menu offers the move only
    /// where this is Some; a stopped session keeps its last runtime
    /// id but is not eligible.
    pub fn project_move_runtime(&self) -> Option<&str> {
        if self.supervisor || self.project_id.is_some() {
            return None;
        }
        self.server_runtime_id()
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
    pub session_name: Option<String>,
    /// Owning session, not the question's answer destination.
    pub root_ref: Option<(String, String)>,
    pub agent_id: Option<String>,
    /// Unix milliseconds.
    pub created_at_ms: Option<i64>,
    pub state: String,
    pub review: String,
    /// An authd approval: its answer needs an authsudo proof (see `accounts`).
    pub authsudo: bool,
}

impl QuestionSummary {
    pub fn from_value(value: &Value) -> Option<Self> {
        let request = QuestionsRequest::from_fields(
            inventory_id(&value["questionId"])?,
            &value["questions"],
            value["toolCallId"].as_str(),
        )?;
        let root_ref = value["rootRef"]
            .as_str()
            .and_then(split_root_ref)
            .map(|(host, session)| (host.to_owned(), session.to_owned()));
        Some(Self {
            request,
            root_ref,
            session_name: inventory_id(&value["sessionName"])
                .map(label_line)
                .map(str::to_owned),
            session_id: value["sessionId"].as_str().unwrap_or_default().to_owned(),
            agent_id: value["agentId"].as_str().map(str::to_owned),
            created_at_ms: unix_millis_of(&value["createdAt"]),
            state: value["state"].as_str().unwrap_or_default().to_owned(),
            review: value["review"].as_str().unwrap_or("none").to_owned(),
            authsudo: value["authsudo"].as_bool() == Some(true),
        })
    }

    pub fn id(&self) -> &str {
        &self.request.id
    }

    pub(super) fn approval_root(&self) -> Option<&(String, String)> {
        self.root_ref
            .as_ref()
            .filter(|_| self.request.is_approval())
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

pub(super) fn split_root_ref(root_ref: &str) -> Option<(&str, &str)> {
    root_ref
        .split_once('/')
        .filter(|(host, session)| !host.is_empty() && !session.is_empty())
}

/// Server-supplied context for a secrets-broker prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrokerPrompt {
    pub host_id: String,
    pub command: String,
    pub purpose: String,
    pub root_ref: String,
}

impl BrokerPrompt {
    fn from_prompt(prompt: &Value) -> Option<Self> {
        let broker = &prompt["broker"];
        Some(Self {
            host_id: inventory_id(&broker["hostId"])?.to_owned(),
            command: inventory_id(&broker["command"])?.to_owned(),
            purpose: broker["purpose"].as_str()?.to_owned(),
            root_ref: inventory_id(&prompt["rootRef"])?.to_owned(),
        })
    }
}

/// An open secret prompt: its location and context, never its value.
#[derive(Clone, Debug, PartialEq)]
pub struct SecretPrompt {
    pub session_id: String,
    pub dialog_id: String,
    pub title: String,
    /// A server-owned prompt, not a dialog of the session.
    pub broker: Option<BrokerPrompt>,
    /// Unix milliseconds.
    pub created_at_ms: Option<i64>,
}

impl SecretPrompt {
    pub fn from_value(value: &Value) -> Option<Self> {
        let (title, broker) = if value["broker"].is_null() {
            (label_line(value["title"].as_str()?).to_owned(), None)
        } else {
            let broker = BrokerPrompt::from_prompt(value)?;
            let title = format!("Broker: {}", label_line(&broker.command));
            (title, Some(broker))
        };
        Some(Self {
            session_id: inventory_id(&value["sessionId"])?.to_owned(),
            dialog_id: inventory_id(&value["dialogId"])?.to_owned(),
            title,
            broker,
            created_at_ms: unix_millis_of(&value["createdAt"]),
        })
    }

    pub(super) fn is_broker_dialog(&self, dialog_id: &str) -> bool {
        self.broker.is_some() && self.dialog_id == dialog_id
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
    pub(super) fn from_value(data: &Value) -> Option<Self> {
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

/// Space on one filesystem, independent of account and project limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskSpace {
    pub available_bytes: u64,
    pub total_bytes: u64,
}

impl DiskSpace {
    pub(super) fn from_value(value: &Value) -> Option<Self> {
        Self::new(
            value["totalBytes"].as_u64()?,
            value["availableBytes"].as_u64()?,
        )
    }

    pub(super) fn new(total_bytes: u64, available_bytes: u64) -> Option<Self> {
        (total_bytes > 0 && available_bytes <= total_bytes).then_some(Self {
            available_bytes,
            total_bytes,
        })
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
    pub(super) fn from_value(value: &Value) -> Option<Self> {
        let percent = |key: &str| value[key].as_u64().filter(|n| *n <= 100).map(|n| n as u8);
        Some(Self {
            cpu: percent("cpu")?,
            memory: percent("memory")?,
        })
    }
}

fn label_line(text: &str) -> &str {
    text.trim_start()
        .lines()
        .next()
        .unwrap_or_default()
        .trim_end()
}

pub(super) fn short_id(id: &str) -> String {
    format!("Session {}", id.get(..8).unwrap_or(id))
}
