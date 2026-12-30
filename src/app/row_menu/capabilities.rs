//! A main session row's Capabilities submenu (user request
//! 2026-12-11): tools and sub-agents on this computer for a session of
//! another machine, computer use, session flags, authsudo,
//! config-guard access, and session grants.
//! Use local stdio, or direct primary SSH stdio for agent-server
//! computer use, session flags and signed authsudo. The menu shows "checking…" for what it
//! asks the server, then rebuilds with the answers.

use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::RowTarget;
use crate::remote_grants::{self, Change};
use crate::server::{Host, Hosts, SessionSummary};
use crate::session_grants::{self, Revoke, SessionGrants};
use serde_json::Value;

const CHECKING: &str = "checking…";

/// An answer of the local Pi server; None while the menu waits for it.
type Lookup<T> = Option<Result<T, String>>;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Lookups {
    pub(super) remote: Lookup<Change>,
    pub(super) authsudo: Lookup<Option<bool>>,
    pub(super) config_access: Lookup<Option<bool>>,
    pub(super) grants: Lookup<SessionGrants>,
}

/// A remote main session that this computer can let run tools here.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RemoteExecutionTarget {
    agent_dir: PathBuf,
    local_host_id: String,
    remote_host_id: String,
    session_id: String,
}

#[derive(Clone, Debug, PartialEq)]
enum RemoteExecution {
    Eligible(RemoteExecutionTarget),
    /// Shown disabled with the reason.
    Ineligible(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SessionFlag {
    label: &'static str,
    operation: &'static str,
    command: &'static str,
    id: &'static str,
}

const LOCAL_NETWORK: SessionFlag = SessionFlag {
    label: "Local network",
    operation: "update local network access",
    command: "set_local_network",
    id: "9",
};
const BROWSER_USE: SessionFlag = SessionFlag {
    label: "Browser use",
    operation: "update browser use",
    command: "set_browser_use",
    id: "10",
};
const WARP_ACCESS: SessionFlag = SessionFlag {
    label: "WARP access",
    operation: "update WARP access",
    command: "set_warp_access",
    id: "11",
};
const SERVER_CONTROL: SessionFlag = SessionFlag {
    label: "Pi server control",
    operation: "update Pi server control",
    command: "set_server_control",
    id: "12",
};
const DEPLOYMENTS: SessionFlag = SessionFlag {
    label: "Allow deployments",
    operation: "update deployment access",
    command: "set_allow_deployments",
    id: "14",
};
const JOURNAL_ACCESS: SessionFlag = SessionFlag {
    label: "Allow journal access",
    operation: "update journal access",
    command: "set_journal_access",
    id: "15",
};
const KEEP_OPEN: SessionFlag = SessionFlag {
    label: "Keep open",
    operation: "update Keep open",
    command: "set_keep_open",
    id: "13",
};

/// What a capability item does when clicked.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum CapabilityAction {
    RemoteExecution(RemoteExecutionTarget, Change),
    ComputerUse {
        hub: Option<String>,
        session_id: String,
        session_label: String,
        enable: bool,
    },
    SetFlag {
        flag: SessionFlag,
        hub: Option<String>,
        session_id: String,
        session_label: String,
        enable: bool,
    },
    Authsudo {
        hub: Option<String>,
        session_id: String,
        session_label: String,
        enable: bool,
    },
    RevokeConfigAccess {
        session_id: String,
        session_label: String,
    },
    Revoke {
        session_id: String,
        revokes: Vec<Revoke>,
        done: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct CapabilityItem {
    pub(super) label: String,
    pub(super) checked: bool,
    /// None: shown disabled.
    pub(super) action: Option<CapabilityAction>,
    /// Not empty: a submenu of these.
    pub(super) submenu: Vec<CapabilityItem>,
}

impl CapabilityItem {
    fn disabled(label: String) -> Self {
        Self {
            label,
            checked: false,
            action: None,
            submenu: Vec::new(),
        }
    }

    fn toggle(label: String, checked: bool, action: CapabilityAction) -> Self {
        Self {
            label,
            checked,
            action: Some(action),
            submenu: Vec::new(),
        }
    }
}

/// The row's capabilities as far as the machine list and local settings
/// tell; the rest comes from [`Capabilities::look_up`].
#[derive(Clone, Debug)]
pub(super) struct Capabilities {
    local_host: String,
    session_id: String,
    session_label: String,
    /// None: no entry (a second account's machine, or no local machine).
    remote_execution: Option<RemoteExecution>,
    computer_use: bool,
    local_network: bool,
    browser_use: bool,
    warp_access: bool,
    server_control: bool,
    allow_deployments: Option<bool>,
    journal_access: Option<bool>,
    keep_open: bool,
    direct_hub: Option<String>,
    live: bool,
    /// The session's machine when it is not this computer.
    elsewhere: Option<String>,
    authsudo_hub: Option<String>,
}

impl Capabilities {
    /// None for a sub-agent row or an unknown machine.
    pub(super) fn read_for_row(
        hosts: &Hosts,
        target: &RowTarget,
        agent_dir: Option<&Path>,
    ) -> Option<Self> {
        let RowTarget::Session { host, session_id } = target else {
            return None;
        };
        let machine = hosts.list.get(*host)?;
        let local = hosts.list.iter().find(|host| host.local);
        let session = machine.session(session_id);
        Some(Self {
            local_host: local.map_or_else(|| "this computer".into(), |l| l.host_id.clone()),
            session_id: session_id.clone(),
            session_label: session.map_or_else(|| session_id.clone(), SessionSummary::label),
            remote_execution: read_remote_execution(machine, local, session_id, agent_dir),
            computer_use: session.is_some_and(|session| session.computer_use),
            local_network: session.is_some_and(|session| session.local_network),
            browser_use: session.is_some_and(|session| session.browser_use),
            warp_access: session.is_some_and(|session| session.warp_access),
            server_control: session.is_some_and(|session| session.server_control),
            allow_deployments: session.and_then(|session| session.allow_deployments),
            journal_access: session.and_then(|session| session.journal_access),
            keep_open: session.is_some_and(|session| session.keep_open),
            direct_hub: direct_flag_hub(hosts, *host, local),
            live: session.is_some_and(SessionSummary::is_live),
            elsewhere: (!machine.local).then(|| machine.label.clone()),
            authsudo_hub: hosts.authsudo_hub(*host),
        })
    }

    /// Whether the menu asks the local server anything.
    pub(super) fn needs_lookup(&self) -> bool {
        self.eligible_target().is_some() || self.elsewhere.is_none() || self.authsudo_hub.is_some()
    }

    fn eligible_target(&self) -> Option<&RemoteExecutionTarget> {
        match &self.remote_execution {
            Some(RemoteExecution::Eligible(target)) => Some(target),
            _ => None,
        }
    }

    pub(super) async fn look_up(self, executor: BackgroundExecutor) -> Lookups {
        let remote = async {
            let target = self.eligible_target()?;
            let list = remote_grants::fetch_list(&executor).await;
            Some(list.map(|grants| grants.change_for(&target.remote_host_id, &target.session_id)))
        };
        let grants = async {
            match self.elsewhere {
                Some(_) => None,
                None => Some(session_grants::list(&self.session_id, &executor).await),
            }
        };
        let authsudo = async {
            if self.elsewhere.is_some() && self.authsudo_hub.is_none() {
                return None;
            }
            let state =
                crate::authsudo::fetch(&self.session_id, self.authsudo_hub.as_deref(), &executor)
                    .await;
            Some(state.map_err(|err| failed("check authsudo access", &err)))
        };
        let config_access = async {
            if self.elsewhere.is_some() {
                return None;
            }
            let state = crate::authsudo::fetch_config_access(&self.session_id, &executor).await;
            Some(state.map_err(|err| failed("check config-guard access", &err)))
        };
        let (remote, grants, authsudo, config_access) =
            futures::join!(remote, grants, authsudo, config_access);
        Lookups {
            authsudo,
            config_access,
            remote: remote.map(|result| result.map_err(|err| failed("list remote grants", &err))),
            grants: grants.map(|result| result.map_err(|err| failed("list session grants", &err))),
        }
    }

    pub(super) fn items(&self, lookups: &Lookups) -> Vec<CapabilityItem> {
        let mut items = Vec::new();
        items.extend(self.remote_execution_item(&lookups.remote));
        items.extend([
            self.computer_use_item(&lookups.remote),
            self.flag_item(LOCAL_NETWORK, self.local_network),
            self.flag_item(BROWSER_USE, self.browser_use),
            self.flag_item(WARP_ACCESS, self.warp_access),
            self.flag_item(SERVER_CONTROL, self.server_control),
        ]);
        for (flag, state) in [
            (DEPLOYMENTS, self.allow_deployments),
            (JOURNAL_ACCESS, self.journal_access),
        ] {
            if let Some(allowed) = state {
                items.push(self.flag_item(flag, allowed));
            }
        }
        items.push(self.authsudo_item(&lookups.authsudo));
        items.extend(self.config_access_item(&lookups.config_access));
        items.push(self.grants_item(&lookups.grants));
        items
    }

    /// Not a capability: the row menu shows it beside the submenu.
    pub(super) fn keep_open_item(&self) -> CapabilityItem {
        self.flag_item(KEEP_OPEN, self.keep_open)
    }

    fn remote_execution_item(&self, lookup: &Lookup<Change>) -> Option<CapabilityItem> {
        let title = format!("Tools and sub-agents on {}", self.local_host);
        let item = match (self.remote_execution.as_ref()?, lookup) {
            (RemoteExecution::Ineligible(reason), _) => {
                CapabilityItem::disabled(format!("{title} ({reason})"))
            }
            (RemoteExecution::Eligible(target), Some(Ok(change))) => {
                let action = CapabilityAction::RemoteExecution(target.clone(), *change);
                CapabilityItem::toggle(title, *change == Change::Revoke, action)
            }
            (_, Some(Err(error))) => CapabilityItem::disabled(format!("{title} ({error})")),
            (_, None) => CapabilityItem::disabled(format!("{title} ({CHECKING})")),
        };
        Some(item)
    }

    fn computer_use_item(&self, remote: &Lookup<Change>) -> CapabilityItem {
        if let Some(machine) = &self.elsewhere {
            if self.direct_hub.is_none() || !self.live {
                return CapabilityItem {
                    checked: self.computer_use,
                    ..CapabilityItem::disabled(format!("Computer use (set on {machine})"))
                };
            }
            if !self.computer_use && self.eligible_target().is_some() && remote.is_none() {
                return CapabilityItem::disabled(format!("Computer use ({CHECKING})"));
            }
            if !self.computer_use && !matches!(remote, Some(Ok(Change::Revoke))) {
                return CapabilityItem::disabled(format!(
                    "Computer use (allow tools on {} first)",
                    self.local_host
                ));
            }
        }
        let action = CapabilityAction::ComputerUse {
            hub: self.direct_hub.clone(),
            session_id: self.session_id.clone(),
            session_label: self.session_label.clone(),
            enable: !self.computer_use,
        };
        CapabilityItem::toggle("Computer use".into(), self.computer_use, action)
    }

    fn flag_item(&self, flag: SessionFlag, checked: bool) -> CapabilityItem {
        if let Some(machine) = &self.elsewhere
            && self.direct_hub.is_none()
        {
            return CapabilityItem {
                checked,
                ..CapabilityItem::disabled(format!("{} (set on {machine})", flag.label))
            };
        }
        let action = CapabilityAction::SetFlag {
            flag,
            hub: self.direct_hub.clone(),
            session_id: self.session_id.clone(),
            session_label: self.session_label.clone(),
            enable: !checked,
        };
        CapabilityItem::toggle(flag.label.into(), checked, action)
    }

    fn authsudo_item(&self, lookup: &Lookup<Option<bool>>) -> CapabilityItem {
        let unsupported = self
            .elsewhere
            .as_ref()
            .filter(|_| self.authsudo_hub.is_none());
        let reason = match (unsupported, lookup) {
            (Some(machine), _) => format!("set on {machine}"),
            (None, None) => CHECKING.into(),
            (None, Some(Err(error))) => {
                let reason = authsudo_failure(error);
                match &self.authsudo_hub {
                    Some(hub) => format!("{hub}: {reason}"),
                    None => reason.into(),
                }
            }
            (None, Some(Ok(None))) => "not available".into(),
            (None, Some(Ok(Some(false)))) if !self.live => "session not running".into(),
            (None, Some(Ok(Some(granted)))) => {
                let action = CapabilityAction::Authsudo {
                    hub: self.authsudo_hub.clone(),
                    session_id: self.session_id.clone(),
                    session_label: self.session_label.clone(),
                    enable: !granted,
                };
                return CapabilityItem::toggle("authsudo".into(), *granted, action);
            }
        };
        CapabilityItem::disabled(format!("authsudo ({reason})"))
    }

    /// Access can only be revoked here. No item for another machine's session,
    /// or when this computer cannot report the access.
    fn config_access_item(&self, lookup: &Lookup<Option<bool>>) -> Option<CapabilityItem> {
        if self.elsewhere.is_some() {
            return None;
        }
        let title = "Config-guard access";
        let reason = match lookup {
            None => CHECKING,
            Some(Err(error)) => authsudo_failure(error),
            Some(Ok(None)) => return None,
            Some(Ok(Some(false))) => "none",
            Some(Ok(Some(true))) => {
                let action = CapabilityAction::RevokeConfigAccess {
                    session_id: self.session_id.clone(),
                    session_label: self.session_label.clone(),
                };
                return Some(CapabilityItem::toggle(title.into(), true, action));
            }
        };
        Some(CapabilityItem::disabled(format!("{title} ({reason})")))
    }

    fn grants_item(&self, lookup: &Lookup<SessionGrants>) -> CapabilityItem {
        let note = match (&self.elsewhere, lookup) {
            (Some(_), _) => format!("only for sessions on {}", self.local_host),
            (None, None) => CHECKING.into(),
            (None, Some(Err(error))) => error.clone(),
            (None, Some(Ok(grants))) if grants.grants.is_empty() => match grants.sources.as_slice()
            {
                [] => "not available",
                [session_grants::Source::Network] => "Secrets Broker unavailable",
                [session_grants::Source::Broker] => "appfw unavailable",
                _ => "none",
            }
            .into(),
            (None, Some(Ok(grants))) => {
                return CapabilityItem {
                    submenu: self.grant_items(grants),
                    ..CapabilityItem::disabled("Session grants".into())
                };
            }
        };
        CapabilityItem::disabled(format!("Session grants ({note})"))
    }

    /// One item per grant, and Revoke all when there is more than one.
    fn grant_items(&self, grants: &SessionGrants) -> Vec<CapabilityItem> {
        let revoke = |revokes, done| CapabilityAction::Revoke {
            session_id: self.session_id.clone(),
            revokes,
            done,
        };
        let mut items: Vec<_> = grants
            .grants
            .iter()
            .map(|grant| {
                let action = revoke(
                    vec![grant.revoke.clone()],
                    format!("Revoked {}", grant.title),
                );
                CapabilityItem::toggle(grant.title.clone(), false, action)
            })
            .collect();
        if grants.grants.len() > 1 {
            let done = format!("Revoked the session grants of {}", self.session_label);
            let action = revoke(revoke_all(grants), done);
            items.push(CapabilityItem::toggle("Revoke all".into(), false, action));
        }
        items
    }

    /// Populate the Capabilities submenu.
    pub(super) fn append(
        &self,
        menu: PopupMenu,
        lookups: &Lookups,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        self.items(lookups).into_iter().fold(menu, |menu, item| {
            if item.submenu.is_empty() {
                return menu.item(menu_item(item));
            }
            let entries = item.submenu;
            menu.submenu(item.label, window, cx, move |menu, _, _| {
                entries
                    .iter()
                    .fold(menu, |menu, entry| menu.item(menu_item(entry.clone())))
            })
        })
    }
}

/// Why the server did not report an authd grant.
fn authsudo_failure(error: &str) -> &str {
    if error.starts_with("Authsudo needs an active local main session") {
        "needs active local session"
    } else {
        error
    }
}

/// Every source with a grant, revoked whole.
fn revoke_all(grants: &SessionGrants) -> Vec<Revoke> {
    let mut sources = Vec::new();
    for grant in &grants.grants {
        let source = grant.revoke.source();
        if !sources.contains(&source) {
            sources.push(source);
        }
    }
    sources.into_iter().map(Revoke::All).collect()
}

fn direct_flag_hub(hosts: &Hosts, host: usize, local: Option<&Host>) -> Option<String> {
    let machine = &hosts.list[host];
    (machine.account == 0
        && machine.host_id == "agent-server"
        && hosts.is_hub(host)
        && machine.is_online()
        && hosts.account_of(host).is_online()
        && local.is_some_and(|local| local.host_id == "aso"))
    .then(|| hosts.account_of(host).hub.clone())
}

/// The tools item of a row on `machine`: none for a second account's
/// machine, disabled for this computer's own sessions or when local
/// settings do not refuse remote execution.
fn read_remote_execution(
    machine: &Host,
    local: Option<&Host>,
    session_id: &str,
    agent_dir: Option<&Path>,
) -> Option<RemoteExecution> {
    let local = local?;
    if machine.user() != 0 {
        return None;
    }
    if machine.local {
        return Some(RemoteExecution::Ineligible("session runs here".into()));
    }
    let item = match agent_dir.map(remote_grants::read_exceptions_enabled) {
        Some(Ok(true)) => RemoteExecution::Eligible(RemoteExecutionTarget {
            agent_dir: agent_dir?.to_owned(),
            local_host_id: local.host_id.clone(),
            remote_host_id: machine.host_id.clone(),
            session_id: session_id.to_owned(),
        }),
        Some(Ok(false)) => RemoteExecution::Ineligible("allowed for all sessions".into()),
        Some(Err(err)) => {
            RemoteExecution::Ineligible(failed("read remote execution settings", &err))
        }
        None => RemoteExecution::Ineligible("no Pi settings folder".into()),
    };
    Some(item)
}

pub(super) fn menu_item(item: CapabilityItem) -> PopupMenuItem {
    let entry = PopupMenuItem::new(item.label).checked(item.checked);
    match item.action {
        Some(action) => entry.on_click(move |_, window, cx| action.run(window, cx)),
        None => entry.disabled(true),
    }
}

impl CapabilityAction {
    fn run(&self, window: &mut Window, cx: &mut App) {
        let executor = cx.background_executor().clone();
        let task = cx.background_executor().spawn(self.clone().send(executor));
        let (success, operation) = self.notice();
        notify_when_done(task, success, operation, window, cx);
    }

    /// The success notice, and what failed for the error notice.
    fn notice(&self) -> (String, &'static str) {
        match self {
            Self::RemoteExecution(target, change) => {
                (target.success(*change), "update remote execution")
            }
            Self::ComputerUse {
                session_label,
                enable,
                ..
            } => {
                let state = if *enable { "allowed" } else { "disabled" };
                let success = format!("Computer use {state} for {session_label}");
                (success, "update computer use")
            }
            Self::SetFlag {
                flag,
                session_label,
                enable,
                ..
            } => {
                let state = match (*flag, *enable) {
                    (KEEP_OPEN, true) => "turned on",
                    (KEEP_OPEN, false) => "turned off",
                    (_, true) => "allowed",
                    (_, false) => "disabled",
                };
                let label = match *flag {
                    DEPLOYMENTS => "Deployments",
                    JOURNAL_ACCESS => "Journal access",
                    _ => flag.label,
                };
                (
                    format!("{label} {state} for {session_label}"),
                    flag.operation,
                )
            }
            Self::Authsudo {
                session_label,
                enable,
                ..
            } => {
                let state = if *enable { "allowed" } else { "revoked" };
                (
                    format!("authsudo {state} for {session_label}"),
                    "update authsudo access",
                )
            }
            Self::RevokeConfigAccess { session_label, .. } => (
                format!("Config-guard access revoked for {session_label}"),
                "revoke config-guard access",
            ),
            Self::Revoke { done, .. } => (done.clone(), "revoke session grants"),
        }
    }

    /// The local Pi server commands a click sends, in order.
    pub(super) fn frames(&self) -> Vec<Value> {
        match self {
            Self::RemoteExecution(target, change) => {
                vec![change.frame(&target.remote_host_id, &target.session_id)]
            }
            Self::ComputerUse {
                session_id, enable, ..
            } => vec![crate::computer_use::set_frame(session_id, *enable)],
            Self::SetFlag {
                flag,
                session_id,
                enable,
                ..
            } => vec![serde_json::json!({
                "id":flag.id, "type":flag.command, "sessionId":session_id, "enabled":enable
            })],
            Self::Authsudo {
                session_id, enable, ..
            } => {
                vec![crate::authsudo::change_frame(session_id, *enable)]
            }
            Self::RevokeConfigAccess { session_id, .. } => {
                vec![crate::authsudo::revoke_config_access_frame(session_id)]
            }
            Self::Revoke {
                session_id,
                revokes,
                ..
            } => revokes
                .iter()
                .map(|revoke| revoke.frame(session_id))
                .collect(),
        }
    }

    async fn send(self, executor: BackgroundExecutor) -> anyhow::Result<()> {
        if let Self::RemoteExecution(target, _) = &self
            && !remote_grants::read_exceptions_enabled(&target.agent_dir)?
        {
            anyhow::bail!("Local settings no longer refuse remote execution");
        }
        for frame in self.frames() {
            if let Self::Authsudo { enable, hub, .. } = &self {
                let reply = remote_grants::request_at(frame, hub.as_deref(), &executor).await?;
                crate::authsudo::check_change(&reply, *enable)?;
            } else if let Self::RevokeConfigAccess { .. } = &self {
                let reply = remote_grants::request(frame, &executor).await?;
                crate::authsudo::check_config_access_revoked(&reply)?;
            } else if let Self::ComputerUse { hub, .. } | Self::SetFlag { hub, .. } = &self {
                remote_grants::request_at(frame, hub.as_deref(), &executor).await?;
            } else {
                let reply = remote_grants::request(frame.clone(), &executor).await?;
                session_grants::check_revoke_reply(&frame, &reply)?;
            }
        }
        Ok(())
    }
}

impl RemoteExecutionTarget {
    fn success(&self, change: Change) -> String {
        let state = match change {
            Change::Grant => "allowed",
            Change::Revoke => "revoked",
        };
        format!("Remote execution {state} on {}", self.local_host_id)
    }
}

fn notify_when_done(
    task: Task<anyhow::Result<()>>,
    success: String,
    operation: &'static str,
    window: &mut Window,
    cx: &mut App,
) {
    window
        .spawn(cx, async move |cx| {
            let notice = match task.await {
                Ok(()) => Notification::success(success),
                Err(err) => Notification::error(format!(
                    "Could not {operation}: {}",
                    failed(operation, &err)
                )),
            };
            let _ = cx.update(|window, cx| window.push_notification(notice, cx));
        })
        .detach();
}

/// The error's text for a label or notice, logged.
fn failed(operation: &str, err: &anyhow::Error) -> String {
    log::warn!("Could not {operation}: {err:#}");
    format!("{err:#}")
}

#[cfg(test)]
mod tests;
