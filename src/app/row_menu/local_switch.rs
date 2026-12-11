//! The session row's switches that this computer's Pi server keeps: a remote
//! main session's grant to run tools here, and a local main session's
//! computer use. Both change through the local `pi server --stdio` only.

use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::RowTarget;
use crate::remote_grants::{self, Change};
use crate::server::Hosts;

/// The session and the local policy that lets its row offer a grant.
#[derive(Clone)]
pub(super) struct RemoteExecutionTarget {
    agent_dir: PathBuf,
    local_host_id: String,
    pub(super) remote_host_id: String,
    pub(super) session_id: String,
}

impl RemoteExecutionTarget {
    pub(super) fn read_for_row(
        hosts: &Hosts,
        target: &RowTarget,
        agent_dir: &Path,
    ) -> anyhow::Result<Option<Self>> {
        let RowTarget::Session { host, session_id } = target else {
            return Ok(None);
        };
        let Some(remote) = hosts.list.get(*host) else {
            return Ok(None);
        };
        if remote.local || remote.account != 0 {
            return Ok(None);
        }
        let Some(local) = hosts.list.iter().find(|host| host.local) else {
            return Ok(None);
        };
        if !remote_grants::read_exceptions_enabled(agent_dir)? {
            return Ok(None);
        }
        Ok(Some(Self {
            agent_dir: agent_dir.to_owned(),
            local_host_id: local.host_id.clone(),
            remote_host_id: remote.host_id.clone(),
            session_id: session_id.clone(),
        }))
    }

    pub(super) fn label(&self, change: Change) -> String {
        let verb = match change {
            Change::Grant => "Allow",
            Change::Revoke => "Revoke",
        };
        format!("{verb} tools and sub-agents on {}", self.local_host_id)
    }

    pub(super) fn menu_item(self, change: Change) -> PopupMenuItem {
        PopupMenuItem::new(self.label(change))
            .on_click(move |_, window, cx| self.apply(change, window, cx))
    }

    fn apply(&self, change: Change, window: &mut Window, cx: &mut App) {
        let target = self.clone();
        let executor = cx.background_executor().clone();
        let task = cx.background_executor().spawn(async move {
            if !remote_grants::read_exceptions_enabled(&target.agent_dir)? {
                anyhow::bail!("Local settings no longer refuse remote execution");
            }
            change
                .send(&target.remote_host_id, &target.session_id, &executor)
                .await
        });
        let state = match change {
            Change::Grant => "allowed",
            Change::Revoke => "revoked",
        };
        let success = format!("Remote execution {state} on {}", self.local_host_id);
        notify_when_done(task, success, "update remote execution", window, cx);
    }
}

/// A main session on this computer: its computer use is off by default.
#[derive(Clone)]
pub(super) struct ComputerUseTarget {
    session_id: String,
    session_label: String,
    /// The machine's summary says it is on now.
    pub(super) enabled: bool,
}

impl ComputerUseTarget {
    pub(super) fn read_for_row(hosts: &Hosts, target: &RowTarget) -> Option<Self> {
        let RowTarget::Session { host, session_id } = target else {
            return None;
        };
        let host = hosts.list.get(*host).filter(|host| host.local)?;
        let session = host.session(session_id)?;
        Some(Self {
            session_id: session_id.clone(),
            session_label: session.label(),
            enabled: session.computer_use,
        })
    }

    pub(super) fn label(enabled: bool) -> &'static str {
        if enabled {
            "Disable computer use"
        } else {
            "Allow computer use"
        }
    }

    pub(super) fn menu_item(self) -> PopupMenuItem {
        let enable = !self.enabled;
        PopupMenuItem::new(Self::label(self.enabled))
            .on_click(move |_, window, cx| self.apply(enable, window, cx))
    }

    fn apply(&self, enable: bool, window: &mut Window, cx: &mut App) {
        let session_id = self.session_id.clone();
        let executor = cx.background_executor().clone();
        let task = cx
            .background_executor()
            .spawn(async move { crate::computer_use::set(&session_id, enable, &executor).await });
        let state = if enable { "allowed" } else { "disabled" };
        let success = format!("Computer use {state} for {}", self.session_label);
        notify_when_done(task, success, "update computer use", window, cx);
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
                Err(err) => local_error(operation, &err),
            };
            let _ = cx.update(|window, cx| window.push_notification(notice, cx));
        })
        .detach();
}

pub(super) fn local_error(operation: &str, err: &anyhow::Error) -> Notification {
    let message = format!("Could not {operation}: {err:#}");
    log::warn!("{message}");
    Notification::error(message)
}
