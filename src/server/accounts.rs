//! The accounts (one hub connection each) and the machines their hubs
//! report: command routing by `hostId`, and replies and events by account.

use super::*;

/// Whether this hub requires signed authsudo answers, from its `hello`.
/// A configured hello that required proofs but named no instance is
/// `Malformed`: answers then fail instead of going unsigned.
#[derive(Debug)]
enum AuthsudoProof {
    NotRequired,
    Required { instance: String },
    Malformed,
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
    /// The hub instance authsudo answers sign for, from `hello`.
    authsudo_proof: AuthsudoProof,
    /// This computer's hostname: the machine with this host id is local.
    /// Empty for another user's account, which has no local machine.
    hostname: String,
    /// This computer's own pi server, linked without a hub. Its machine
    /// belongs to the user of account 0.
    pub direct: bool,
    /// The link failed and has not come back since.
    lost: bool,
    /// Outer command ids: the machine they were for (None: the hub's own
    /// commands) and what they were for.
    pending: HashMap<String, (Option<usize>, Pending)>,
    outbox: Outbox,
}

#[derive(Default)]
struct Outbox(Vec<Value>);

impl std::fmt::Debug for Outbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A queued frame can carry a broker secret.
        f.debug_struct("Outbox")
            .field("len", &self.0.len())
            .finish()
    }
}

impl Account {
    fn record_restore(&mut self, machine: usize, session_id: &str) {
        for (target, pending) in self.pending.values_mut() {
            if *target == Some(machine)
                && let Pending::ListArchived { restored } = pending
            {
                restored.insert(session_id.to_owned());
            }
        }
    }

    fn new(hub: &str, hostname: &str) -> Self {
        Self {
            hub: hub.to_owned(),
            status: Status::Unknown,
            hub_host_id: None,
            question_store_host: None,
            question_error: None,
            authsudo_proof: AuthsudoProof::NotRequired,
            hostname: hostname.to_owned(),
            direct: false,
            lost: false,
            pending: HashMap::new(),
            outbox: Outbox::default(),
        }
    }

    pub fn is_online(&self) -> bool {
        self.status == Status::Online
    }

    /// The user part of the destination (`allison@agent-server` → `allison`).
    pub fn user(&self) -> &str {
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
    /// Idle sessions dismissed from the inbox until their next turn.
    pub dismissed: super::DismissedSessions,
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
            dismissed: Default::default(),
            next_id: 0,
        }
    }

    /// Another user's account: none of its machines is this computer.
    pub fn add_account(&mut self, hub: &str) -> usize {
        self.accounts.push(Account::new(hub, ""));
        self.accounts.len() - 1
    }

    /// This computer's own pi server, reached without the hub. Its sessions
    /// use only this link: what the hub reports about this computer is
    /// ignored, except its load and disk space.
    pub fn add_direct(&mut self, name: &str) -> usize {
        let mut account = Account::new(name, &self.accounts[0].hostname);
        account.direct = true;
        self.accounts.push(account);
        self.accounts.len() - 1
    }

    fn direct_account(&self) -> Option<usize> {
        self.accounts.iter().position(|acc| acc.direct)
    }

    /// The link that serves `host_id` when account `account` names it.
    fn link_of(&self, account: usize, host_id: &str) -> usize {
        let is_own = |direct: &usize| {
            let acc = &self.accounts[*direct];
            acc.hub_host_id.as_deref() == Some(host_id)
                || crate::hub::is_this_computer(host_id, &acc.hostname)
        };
        match account {
            0 => self.direct_account().filter(is_own).unwrap_or(0),
            _ => account,
        }
    }

    /// The Supervisor on the hub cannot review this computer's questions
    /// while the hub is unreachable: they are the user's until it returns.
    fn update_supervisor_reach(&mut self) {
        let Some(direct) = self.direct_account() else {
            return;
        };
        let own = &self.accounts[direct];
        let away = self.accounts[0].lost && own.question_store_host != own.hub_host_id;
        for host in self.list.iter_mut().filter(|host| host.account == direct) {
            host.supervisor_away = away;
        }
    }

    /// The account of machine `ix`.
    pub fn account_of(&self, ix: usize) -> &Account {
        &self.accounts[self.list[ix].account]
    }

    /// The link of machine `ix` failed and has not come back since.
    pub fn link_lost(&self, ix: usize) -> bool {
        self.account_of(ix).lost
    }

    /// Whether machine `ix` is its account's hub.
    pub fn is_hub(&self, ix: usize) -> bool {
        let acc = self.account_of(ix);
        !acc.direct && acc.hub_host_id.as_deref() == Some(self.list[ix].host_id.as_str())
    }

    /// The user's own hub, once it is listed.
    pub fn primary_hub(&self) -> Option<usize> {
        (0..self.list.len()).find(|&ix| self.list[ix].account == 0 && self.is_hub(ix))
    }

    /// The primary account's configured hub name when machine `ix` is that
    /// hub itself (`agent-server`) and its hello required authsudo proofs;
    /// a spoke synced through a hub never qualifies.
    pub fn authsudo_hub(&self, ix: usize) -> Option<String> {
        if self.list[ix].account != 0 || !self.is_hub(ix) || !self.is_authsudo_hub(ix) {
            return None;
        }
        let acc = &self.accounts[0];
        if !acc.is_online()
            || !self.list[ix].is_online()
            || !matches!(acc.authsudo_proof, AuthsudoProof::Required { .. })
        {
            return None;
        }
        Some(acc.hub.clone())
    }

    /// Machine `ix` is the primary account's own `agent-server` hub: the
    /// only host whose authsudo answers are signed.
    fn is_authsudo_hub(&self, ix: usize) -> bool {
        self.list[ix].account == 0 && self.list[ix].host_id == "agent-server" && self.is_hub(ix)
    }

    /// Account `account`'s hub connection is up: say hello.
    pub fn connected(&mut self, account: usize) {
        let acc = &mut self.accounts[account];
        acc.pending.clear();
        acc.outbox.0.clear();
        acc.authsudo_proof = AuthsudoProof::NotRequired;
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
        acc.outbox.0.clear();
        acc.authsudo_proof = AuthsudoProof::NotRequired;
        acc.status = Status::Offline(reason);
        acc.lost = true;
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
        if account == 0 {
            self.forget_hub_measurements();
        }
        self.update_supervisor_reach();
        lost
    }

    /// The hub measures this computer too: without it the values are old.
    fn forget_hub_measurements(&mut self) {
        for host in self.list.iter_mut().filter(|host| host.user() == 0) {
            host.load = None;
            host.disk = None;
        }
    }

    /// Only dispatched commands can still receive a reply after detach.
    pub fn awaiting_rpc(&self, ix: usize, id: &str) -> bool {
        self.account_of(ix).pending.values().any(|(host, pending)| {
            *host == Some(ix)
                && matches!(pending, Pending::Rpc { command, .. } if command["id"] == id)
        })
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
        std::mem::take(&mut self.accounts[account].outbox.0)
    }

    fn request(
        &mut self,
        account: usize,
        host: Option<usize>,
        mut command: Value,
        pending: Pending,
    ) {
        let (_, id) = self.address_command(host, &mut command);
        self.enqueue(account, host, id, command, pending);
    }

    /// Return the local sequence and the exact ID used to match the hub reply.
    fn address_command(&mut self, host: Option<usize>, command: &mut Value) -> (u64, String) {
        self.next_id += 1;
        let id = format!("c{}", self.next_id);
        command["id"] = Value::String(id.clone());
        if let Some(ix) = host {
            command["hostId"] = json!(self.list[ix].host_id);
        }
        (self.next_id, id)
    }

    fn enqueue(
        &mut self,
        account: usize,
        host: Option<usize>,
        id: String,
        command: Value,
        pending: Pending,
    ) {
        let acc = &mut self.accounts[account];
        acc.pending.insert(id, (host, pending));
        acc.outbox.0.push(command);
    }

    /// Sign an authsudo approval's answer on the primary account's own hub;
    /// any other answer goes unsigned. A malformed configured hello fails
    /// here, so no unsigned authsudo answer leaves.
    fn sign_authsudo_answer(
        &self,
        ix: usize,
        question_id: &str,
        command: &mut Value,
    ) -> Result<(), String> {
        if !self.is_authsudo_hub(ix) {
            return Ok(());
        }
        let machine = &self.list[ix];
        let Some(question) = machine.questions.get(question_id) else {
            return Ok(());
        };
        if !question.authsudo {
            return Ok(());
        }
        let session = question.session_id.clone();
        match &self.accounts[machine.account].authsudo_proof {
            AuthsudoProof::NotRequired => Ok(()),
            AuthsudoProof::Malformed => Err(format!(
                "The hub {} requires authsudo proofs but its hello named no server instance",
                machine.host_id
            )),
            AuthsudoProof::Required { instance } => {
                crate::authsudo::proof::sign(command, &machine.host_id, instance, &session)
                    .map_err(|err| format!("Cannot sign the authsudo answer: {err:#}"))
            }
        }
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
        let server = match acc.direct {
            true => "Pi server of this computer".to_owned(),
            false => format!("hub {}", acc.hub),
        };
        match &acc.status {
            Status::Online => Ok(()),
            Status::Unknown => Err(format!("Not connected to the {server} yet")),
            Status::Offline(reason) => Err(format!("The {server} is unreachable: {reason}")),
        }
    }

    /// Run a command of machine `ix` and queue what it sends.
    pub(super) fn on_host<T>(
        &mut self,
        ix: usize,
        command: impl FnOnce(&mut Host) -> Result<T, String>,
    ) -> Result<T, String> {
        self.require_hub(self.list[ix].account)?;
        let result = command(&mut self.list[ix]);
        self.drain(ix);
        result
    }

    pub fn list_logins(&mut self, host: usize) -> Result<(), String> {
        self.on_host(host, Host::request_logins)
    }

    pub fn send_login_action(
        &mut self,
        host: usize,
        id: &str,
        action: LoginAction<'_>,
    ) -> Result<(), String> {
        self.on_host(host, |machine| machine.queue_login_action(id, action))
    }

    /// Only the user's own hub has the proxy's management key.
    pub fn list_subscriptions(&mut self) -> Result<(), String> {
        let hub = self.primary_hub().ok_or("The hub is not connected")?;
        self.on_host(hub, Host::request_subscriptions)
    }

    /// Project quotas are managed by the hub itself; a spoke machine is
    /// never a quota target (its projects are the hub's).
    fn require_quota_hub(&self, host: usize) -> Result<(), String> {
        if self.is_hub(host) {
            Ok(())
        } else {
            Err(format!(
                "Project quotas are managed on the hub; {} is not a hub",
                self.list[host].host_id
            ))
        }
    }

    pub fn list_project_quotas(&mut self, host: usize) -> Result<(), String> {
        self.require_quota_hub(host)?;
        self.on_host(host, Host::request_project_quotas)
    }

    pub fn set_project_quota(
        &mut self,
        host: usize,
        project_id: &str,
        disk_max_bytes: Option<u64>,
        memory_high_bytes: Option<u64>,
        memory_max_bytes: Option<u64>,
    ) -> Result<(), String> {
        self.require_quota_hub(host)?;
        self.on_host(host, |machine| {
            machine.queue_set_project_quota(
                project_id,
                disk_max_bytes,
                memory_high_bytes,
                memory_max_bytes,
            )
        })
    }

    /// Set one listed account's disk hard limit on the primary hub;
    /// the reply's read-back confirms through `AccountQuotaSet`.
    pub fn set_account_quota(
        &mut self,
        host: usize,
        user: &str,
        disk_max_bytes: u64,
    ) -> Result<(), String> {
        self.require_quota_hub(host)?;
        if self.list[host].account != 0 {
            return Err(format!(
                "Account quotas are managed on the primary hub; {} is not the primary hub",
                self.list[host].host_id
            ));
        }
        self.on_host(host, |machine| {
            machine.queue_set_account_quota(user, disk_max_bytes)
        })
    }

    /// Create a project on the hub; the reply's read-back replaces the
    /// host's quota inventory and confirms through `ProjectQuotaSet`,
    /// like `set_project_quota`.
    pub fn create_project(
        &mut self,
        host: usize,
        project_id: &str,
        limits: QuotaLimits,
    ) -> Result<(), String> {
        self.require_quota_hub(host)?;
        self.on_host(host, |machine| {
            machine.queue_create_project(project_id, limits)
        })
    }

    /// Preview (`plan_id: None`) or confirm (`Some(plan_id)`) moving
    /// `request.session_id` into a project on the hub. Hub only, like
    /// the quota commands; the request itself checks the session.
    pub fn project_move(
        &mut self,
        host: usize,
        request: ProjectMoveRequest,
        plan_id: Option<&str>,
    ) -> Result<(), String> {
        self.require_quota_hub(host)?;
        self.on_host(host, |machine| {
            machine.queue_project_move(&request, plan_id)
        })
    }

    pub fn device_decision_pending(&self, host: usize, fingerprint: &str) -> bool {
        self.account_of(host)
            .pending
            .values()
            .any(|(target, pending)| {
                let Pending::DecideDeviceRequest {
                    fingerprint: key, ..
                } = pending
                else {
                    return false;
                };
                *target == Some(host) && key == fingerprint
            })
    }

    pub fn send_device_decision(
        &mut self,
        host: usize,
        fingerprint: &str,
        decision: DeviceDecision,
    ) -> Result<(), String> {
        if self.device_decision_pending(host, fingerprint) {
            return Ok(());
        }
        self.on_host(host, |machine| {
            machine.queue_device_decision(fingerprint, decision)
        })
    }

    /// Leaving cancels automatic opening, not the restore or worker start itself.
    pub fn leave_pending_resumes(&mut self) {
        for account in &mut self.accounts {
            for (_, pending) in account.pending.values_mut() {
                match pending {
                    Pending::Start {
                        resume: Some(_),
                        open,
                    }
                    | Pending::Unarchive { open, .. } => *open = false,
                    _ => {}
                }
            }
        }
    }

    /// The user left the New session page: its pending start on machine `ix`
    /// goes on, but the session does not open.
    pub fn leave_new_starts(&mut self, ix: usize) {
        let account = self.list[ix].account;
        for (target, pending) in self.accounts[account].pending.values_mut() {
            if *target == Some(ix)
                && let Pending::Start { resume: None, open } = pending
            {
                *open = false;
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

    /// Start a session in a managed project on the hub: no `cwd` is sent;
    /// the hub picks the project's default checkout.
    pub fn start_project_session(&mut self, host: usize, project_id: &str) -> Result<(), String> {
        self.require_quota_hub(host)?;
        self.on_host(host, |machine| machine.start_project_session(project_id))
    }

    pub fn branch_session(
        &mut self,
        ix: usize,
        session_id: &str,
        entry_id: Option<&str>,
    ) -> Result<(), String> {
        self.on_host(ix, |host| host.branch_session(session_id, entry_id))
    }

    pub fn import_session(&mut self, ix: usize, path: &str) -> Result<(), String> {
        self.leave_pending_resumes();
        self.on_host(ix, |host| host.import_session(path))
    }

    pub fn stop_session(&mut self, ix: usize, session_id: &str) -> Result<u64, String> {
        let account = self.list[ix].account;
        self.require_hub(account)?;
        let mut command = self.list[ix].worker_command("stop_session", session_id)?;
        let (request_id, id) = self.address_command(Some(ix), &mut command);
        self.enqueue(account, Some(ix), id, command, Pending::Stop { request_id });
        Ok(request_id)
    }

    /// Whether an unload of the session is sent and not answered yet. Pi server
    /// can take minutes: it may summarize the session first.
    pub fn is_unloading(&self, ix: usize, session_id: &str) -> bool {
        self.account_of(ix).pending.values().any(|(host, pending)| {
            *host == Some(ix)
                && matches!(pending, Pending::Unload { session_id: id } if id == session_id)
        })
    }

    pub fn unload_session(&mut self, ix: usize, session_id: &str) -> Result<(), String> {
        if self.is_unloading(ix, session_id) {
            return Ok(());
        }
        self.on_host(ix, |host| {
            let command = host.worker_command("unload_session", session_id)?;
            let session_id = session_id.to_owned();
            host.request(command, Pending::Unload { session_id });
            Ok(())
        })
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

    pub fn read_session_file(
        &mut self,
        ix: usize,
        session_id: &str,
        path: &str,
    ) -> Result<FileReply, String> {
        self.on_host(ix, |host| host.read_session_file(session_id, path))
    }

    pub fn write_session_file(
        &mut self,
        ix: usize,
        session_id: &str,
        name: &str,
        data: &str,
    ) -> Result<FileReply, String> {
        self.on_host(ix, |host| host.write_session_file(session_id, name, data))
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

    pub fn retry_child_read(&mut self, ix: usize, command: Value) -> Result<bool, String> {
        self.on_host(ix, |host| host.send_rpc(command, RpcAttempt::Retry))
    }

    pub fn attach_read(&mut self, ix: usize, command: Value) -> Result<bool, String> {
        self.on_host(ix, |host| {
            host.send_rpc(command, RpcAttempt::AttachRead(host.last_applied_attach))
        })
    }

    pub fn session_rpc(&mut self, ix: usize, command: Value) -> Result<(), String> {
        self.on_host(ix, |host| host.session_rpc(command))
    }

    pub fn session_rpc_once(
        &mut self,
        ix: usize,
        session_id: &str,
        command: Value,
    ) -> Result<(), String> {
        self.on_host(ix, |host| host.session_rpc_once(session_id, command))
    }

    #[cfg(test)]
    pub fn answer(
        &mut self,
        ix: usize,
        question_id: &str,
        answers: Map<String, Value>,
    ) -> Result<(), String> {
        self.answer_with_images(ix, question_id, answers, Vec::new())
    }

    pub fn answer_with_images(
        &mut self,
        ix: usize,
        question_id: &str,
        answers: Map<String, Value>,
        images: Vec<Value>,
    ) -> Result<(), String> {
        self.require_hub(self.list[ix].account)?;
        let (mut command, pending) = self.list[ix].answer(question_id, answers)?;
        if !images.is_empty() {
            command["images"] = Value::Array(images);
        }
        self.send_answer(ix, question_id, command, pending)
    }

    pub fn cancel(&mut self, ix: usize, question_id: &str) -> Result<(), String> {
        self.require_hub(self.list[ix].account)?;
        let (command, pending) = self.list[ix].cancel(question_id)?;
        self.send_answer(ix, question_id, command, pending)
    }

    /// Submit or cancel a broker prompt. Its value goes only in the frame,
    /// never in the pending receipt.
    pub fn answer_secret_prompt(
        &mut self,
        host: usize,
        dialog_id: &str,
        value: Option<String>,
    ) -> Result<(), String> {
        let machine = &self.list[host];
        let account = machine.account;
        self.require_hub(account)?;
        machine.require_online()?;
        let is_current = machine
            .secret_prompts
            .iter()
            .any(|prompt| prompt.is_broker_dialog(dialog_id));
        if !is_current {
            return Err("The broker prompt is no longer open".into());
        }
        if self.secret_answer_in_flight(host, dialog_id) {
            return Err("An answer is already being sent for this broker prompt".into());
        }
        let mut command = secret_answer_frame(dialog_id, value)?;
        let route = (!machine.direct).then_some(host);
        let (_, id) = self.address_command(route, &mut command);
        let pending = Pending::SecretAnswer {
            dialog_id: dialog_id.to_owned(),
        };
        self.enqueue(account, Some(host), id, command, pending);
        Ok(())
    }

    pub(crate) fn secret_answer_in_flight(&self, host: usize, dialog_id: &str) -> bool {
        self.account_of(host)
            .pending
            .values()
            .any(|(target, pending)| {
                *target == Some(host)
                    && matches!(pending, Pending::SecretAnswer { dialog_id: id } if id == dialog_id)
            })
    }

    /// Assign the request id, sign when required, and enqueue. On failure
    /// nothing is enqueued and the question can be answered again.
    fn send_answer(
        &mut self,
        ix: usize,
        question_id: &str,
        mut command: Value,
        pending: Pending,
    ) -> Result<(), String> {
        let (_, id) = self.address_command(Some(ix), &mut command);
        // Sign the final frame, including the hub request and machine IDs.
        if let Err(error) = self.sign_authsudo_answer(ix, question_id, &mut command) {
            self.list[ix].forget_answering(question_id);
            return Err(error);
        }
        self.enqueue(self.list[ix].account, Some(ix), id, command, pending);
        Ok(())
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
        // The hub moves sessions between its machines, this computer too.
        let hub = self.list[ix].user();
        self.require_hub(hub)?;
        self.list[ix].move_session(session_id, to, dry_run)?;
        for (command, pending) in std::mem::take(&mut self.list[ix].requests) {
            self.request(hub, Some(ix), command, pending);
        }
        Ok(())
    }

    /// Account `account`'s machine with `host_id`, added when its hub
    /// reports a new one.
    pub(crate) fn host_index(&mut self, account: usize, host_id: &str) -> usize {
        let account = self.link_of(account, host_id);
        let found = (self.list.iter()).position(|h| h.account == account && h.host_id == host_id);
        if let Some(ix) = found {
            return ix;
        }
        let acc = &self.accounts[account];
        let local =
            !acc.hostname.is_empty() && crate::hub::is_this_computer(host_id, &acc.hostname);
        let mut host = Host::new(host_id.to_owned(), local);
        host.account = account;
        host.direct = acc.direct;
        if host.user() != 0 {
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
            if self.link_of(account, host_id) != account {
                return None; // This computer's own link reports it.
            }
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
            Some("secret_prompts_updated") => self.on_secret_prompts_updated(account, &message),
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
        self.dispatch_response(account, host, pending, message)
    }

    fn dispatch_response(
        &mut self,
        account: usize,
        host: Option<usize>,
        pending: Pending,
        message: Value,
    ) -> Vec<Event> {
        let result = pending.response_data(message);
        if let Pending::SessionFile(reply) = pending {
            // The viewer may have closed.
            let _ = reply.send(result.map_err(|error| file_read_error(&error)));
            return Vec::new();
        }
        match host {
            Some(ix) => {
                if let (Ok(_), Pending::Unarchive { session_id, .. }) = (&result, &pending) {
                    self.accounts[account].record_restore(ix, session_id);
                }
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
                let machines = self.replace_hub_questions(account, data);
                let listed = |ix| Event::Host(ix, HostEvent::QuestionsListed);
                (std::iter::once(Event::Changed))
                    .chain(machines.into_iter().map(listed))
                    .collect()
            }
            other => {
                let hub = &self.accounts[account].hub;
                log::warn!("{hub}: hub response for a machine command {other:?}");
                Vec::new()
            }
        }
    }

    /// Returns the machines the list covers.
    fn replace_hub_questions(&mut self, account: usize, data: &Value) -> Vec<usize> {
        self.accounts[account].question_error = None;
        let mut machines = Vec::new();
        for (ix, questions) in self.group_by_host(account, &data["questions"]) {
            let host = &mut self.list[ix];
            host.questions = parse_questions(questions);
            host.questions_revision = None;
            machines.push(ix);
        }
        self.replace_secret_prompts(account, data);
        machines
    }

    /// The hub's prompts of all its machines: an update carries no `hostId` of
    /// its own, and a machine without an entry has none open.
    fn replace_secret_prompts(&mut self, account: usize, data: &Value) {
        for (ix, prompts) in self.group_by_host(account, &data["secretPrompts"]) {
            self.list[ix].secret_prompts = prompts
                .into_iter()
                .filter_map(SecretPrompt::from_value)
                .collect();
        }
    }

    /// The hub numbers these updates with its own machine's question changes.
    fn on_secret_prompts_updated(&mut self, account: usize, message: &Value) -> Vec<Event> {
        let Some(hub) = self.route(account, message) else {
            return Vec::new();
        };
        if !incoming::accept_revision(&mut self.list[hub].questions_revision, message) {
            return Vec::new();
        }
        self.replace_secret_prompts(account, message);
        vec![Event::Changed]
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
        acc.authsudo_proof = authsudo_proof(account, host_id, data);
        acc.question_store_host = data["questionStoreHost"].as_str().map(str::to_owned);
        acc.question_error = None;
        acc.status = Status::Online;
        acc.lost = false;
        let mut events = vec![Event::HubOnline];
        if acc.direct {
            let ix = self.host_index(account, host_id);
            self.list[ix].home = data["home"].as_str().map(str::to_owned);
            events.extend(self.update_machine_link(account, ix, true));
        } else {
            // Machines first: the merged lists name them.
            let command = json!({"type": "list_machines"});
            self.request(account, None, command, Pending::ListMachines);
        }
        self.update_supervisor_reach();
        self.request_initial_snapshots(account);
        events.push(Event::Changed);
        events
    }

    fn request_initial_snapshots(&mut self, account: usize) {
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
    }

    /// Apply one `{hostId, status, lastSeenAt, home?, load?, disk?}` of `list_machines` or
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
        host.load = Load::from_value(&machine["load"]);
        host.disk = super::DiskSpace::from_value(&machine["disk"]);
        if host.account != account {
            return Vec::new(); // This computer's own link reports the rest.
        }
        host.last_seen_at = unix_seconds_of(&machine["lastSeenAt"]);
        host.home = machine["home"].as_str().map(str::to_owned);
        self.update_machine_link(account, ix, online)
    }

    fn update_machine_link(&mut self, account: usize, ix: usize, online: bool) -> Vec<Event> {
        let host = &mut self.list[ix];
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
                host.request_device_requests();
                self.drain(ix);
                vec![Event::Host(ix, HostEvent::Online)]
            }
            (false, _) => {
                let attached = host.reset_link();
                let acc = &mut self.accounts[account];
                // Inventory replies belong to the old link. Keep receipts for explicit actions.
                acc.pending.retain(|_, (target, pending)| {
                    *target != Some(ix) || pending.inventory_field().is_none()
                });
                let hub = acc.hub_host_id.as_deref().unwrap_or(&acc.hub);
                host.status = Status::Offline(format!("not linked to the hub {hub}"));
                vec![Event::Host(ix, HostEvent::Offline { attached })]
            }
        }
    }
}

fn secret_answer_frame(dialog_id: &str, value: Option<String>) -> Result<Value, String> {
    const MAX_BROKER_SECRET_BYTES: usize = 8192;
    let mut command = json!({"type": "answer_secret_prompt", "dialogId": dialog_id});
    match value {
        Some(value) if (1..=MAX_BROKER_SECRET_BYTES).contains(&value.len()) => {
            command["value"] = Value::String(value);
        }
        Some(_) => {
            return Err(format!(
                "The broker secret must contain 1 to {MAX_BROKER_SECRET_BYTES} UTF-8 bytes"
            ));
        }
        None => command["cancelled"] = Value::Bool(true),
    }
    Ok(command)
}

/// A hello's authsudo proof state: required only on the primary account's
/// own `agent-server` hub, with its server instance kept for signing.
fn authsudo_proof(account: usize, host_id: &str, data: &Value) -> AuthsudoProof {
    if account != 0
        || host_id != "agent-server"
        || data["authsudoProofRequired"].as_bool() != Some(true)
    {
        return AuthsudoProof::NotRequired;
    }
    match data["serverInstanceId"]
        .as_str()
        .filter(|id| !id.is_empty())
    {
        Some(instance) => AuthsudoProof::Required {
            instance: instance.to_owned(),
        },
        None => AuthsudoProof::Malformed,
    }
}

fn file_read_error(error: &Value) -> String {
    match error["code"].as_str() {
        Some("unknown_command") => {
            "the pi server on this machine is too old to send files. Update it.".into()
        }
        _ => error["message"]
            .as_str()
            .map_or_else(|| error_text(error), str::to_owned),
    }
}
