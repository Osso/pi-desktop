//! Where the file behind a link is, and how to read it from another machine over SSH.

use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail};

use super::{
    ChatView,
    hosts::Selected,
    image_view::{LinkOrigin, home_relative_path},
};
use crate::server::{Account, Host};

/// The machine and session whose text links a file.
pub(super) struct LinkSource<'a> {
    pub host: &'a Host,
    pub cwd: String,
    /// Whether this is the open session, which can read the file itself.
    pub open: bool,
}

impl ChatView {
    /// An Inbox question names its own session, whichever session is open.
    pub(super) fn link_source(&self, origin: &LinkOrigin) -> Result<LinkSource<'_>> {
        let LinkOrigin::Inbox { host, question_id } = origin else {
            return Ok(LinkSource {
                host: self
                    .selected_host()
                    .context("Open the session to view its file.")?,
                cwd: self.session_cwd(),
                open: true,
            });
        };
        let (ix, session_id) = self
            .hosts
            .question_session(*host, question_id)
            .context("The question is no longer open.")?;
        let host = &self.hosts.list[ix];
        // Without its session, an escalated question names only the machine that stores it.
        let cwd = host
            .session(&session_id)
            .context("No connected machine lists the question's session.")?
            .cwd
            .clone();
        let source = Selected {
            host: ix,
            session_id,
        };
        Ok(LinkSource {
            host,
            cwd,
            open: self.session.selected.as_ref() == Some(&source),
        })
    }
}

pub(super) fn ssh() -> Command {
    let mut ssh = Command::new("ssh");
    ssh.args([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ControlPath=~/.ssh/pi-desktop-%C",
        "--",
    ]);
    ssh
}

pub(super) fn ssh_destination(host: &Host, account: &Account) -> Result<String> {
    if account.hub_host_id.as_deref() == Some(&host.host_id) {
        return Ok(account.hub.clone());
    }
    if let Some((user, _)) = account.hub.split_once('@') {
        return Ok(format!("{user}@{}", host.host_id));
    }
    if host.account == 0 {
        return Ok(host.host_id.clone());
    }
    bail!("No SSH user configured for this session host")
}

/// Write the file at `path` on `destination` to standard output.
pub(super) fn remote_cat(mut ssh: Command, destination: &str, path: &str) -> Command {
    // An SSH command starts in the remote user's home. Quote the filename for its shell.
    let path = home_relative_path(path).unwrap_or(path);
    let quoted = path.replace('\'', "'\\''");
    ssh.arg(destination)
        .arg(format!("cat < '{quoted}'"))
        .stdin(Stdio::null());
    ssh
}

#[cfg(test)]
mod tests {
    #[test]
    fn ssh_destinations_distinguish_accounts_on_the_same_machines() {
        use crate::server::{Host, Hosts};

        let mut hosts = Hosts::new("primary-hub", "desktop");
        let reviewer = hosts.add_account("reviewer@review-hub");
        let alias_only = hosts.add_account("other-hub-alias");
        for account in &mut hosts.accounts {
            account.hub_host_id = Some("hub-machine".into());
        }
        let destination = |account, machine: &str| {
            let mut host = Host::new(machine.into(), false);
            host.account = account;
            super::ssh_destination(&host, &hosts.accounts[account])
        };
        for (account, hub, spoke) in [
            (0, "primary-hub", "worker"),
            (reviewer, "reviewer@review-hub", "reviewer@worker"),
        ] {
            assert_eq!(destination(account, "hub-machine").unwrap(), hub);
            assert_eq!(destination(account, "worker").unwrap(), spoke);
        }
        assert_eq!(
            destination(alias_only, "hub-machine").unwrap(),
            "other-hub-alias"
        );
        assert!(
            destination(alias_only, "worker").is_err(),
            "an unknown SSH user must not default to the primary account"
        );
    }
}
