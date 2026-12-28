//! What the window shows of a link that is down, and the early reconnect of
//! the direct link.

use std::time::Instant;

use gpui_kit::Context;

use crate::app::ChatView;
use crate::server::Status;

impl ChatView {
    /// The local server answers again: link to it now, not after the delay.
    pub(in crate::app) fn reconnect_direct_link(&mut self, cx: &mut Context<Self>) {
        let direct = self.hosts.accounts.iter().position(|acc| acc.direct);
        if let Some(account) = direct.filter(|&ix| self.links[ix].conn.is_none()) {
            self.connect_hub(account, cx);
        }
    }

    /// Why account `account`'s link is down. The local server's own check
    /// already reports an outage of the direct link.
    pub(in crate::app) fn link_error(&self, account: usize) -> Option<&str> {
        let acc = &self.hosts.accounts[account];
        match &acc.status {
            Status::Offline(reason) if !acc.direct || self.local_server_error.is_none() => {
                Some(reason)
            }
            _ => None,
        }
    }

    /// When account `account`'s hub is down: when the next attempt starts.
    pub(in crate::app) fn hub_retry_text(&self, account: usize) -> String {
        match self.links[account].retry_at {
            Some(at) => {
                let left = at.saturating_duration_since(Instant::now());
                match left.as_secs_f32().ceil() as u64 {
                    0 => "Reconnecting…".to_owned(),
                    secs => format!("Retrying in {secs} s"),
                }
            }
            None => "Fix the hub file and restart pi-desktop".to_owned(),
        }
    }
}
