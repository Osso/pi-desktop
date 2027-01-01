//! What the window shows of a link that is down, and when it is tried again.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::Context;

use crate::app::ChatView;
use crate::server::Status;

pub(super) const HELLO_TIMEOUT: Duration = Duration::from_secs(30);

/// 2 s doubling to 60 s, plus up to a quarter of jitter.
pub(super) fn reconnect_delay(retries: u32) -> Duration {
    let base = Duration::from_secs(2u64 << retries.min(5)).min(Duration::from_secs(60));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    base + base.mul_f64(f64::from(nanos % 1000) / 4000.0)
}

fn updating(stopped: Option<i64>, now: i64) -> bool {
    stopped.is_some_and(|at| (0..10).contains(&now.saturating_sub(at)))
}

impl ChatView {
    pub(in crate::app) fn hub_updating(&self, account: usize, now: i64) -> bool {
        updating(
            self.links.get(account).and_then(|link| link.stopping_at),
            now,
        )
    }

    pub(in crate::app) fn machine_updating(&self, ix: usize, now: i64) -> bool {
        let host = &self.hosts.list[ix];
        if self.hosts.link_lost(ix) {
            return self.hub_updating(host.account, now);
        }
        updating(host.stopping_at, now)
    }

    pub(in crate::app) fn visible_local_error(&self) -> Option<&str> {
        let reason = self.local_server_error.as_deref()?;
        let now = crate::app::sidebar::unix_now();
        let restarting = self
            .hosts
            .accounts
            .iter()
            .enumerate()
            .any(|(ix, acc)| acc.direct && self.hub_updating(ix, now));
        (!restarting).then_some(reason)
    }

    /// An open transport whose server never answers `hello` is a lost link.
    pub(super) fn expect_hello(&self, account: usize, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HELLO_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| {
                let waiting = this.hosts.accounts[account].status == crate::server::Status::Unknown;
                if this.links[account].generation == generation && waiting {
                    this.connection_lost(account, "the pi server does not answer".into(), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn schedule_reconnect(&mut self, account: usize, cx: &mut Context<Self>) {
        let link = &mut self.links[account];
        let delay = reconnect_delay(link.retries);
        link.retries += 1;
        link.retry_at = Some(Instant::now() + delay);
        let generation = link.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                let link = &this.links[account];
                if link.generation == generation && link.conn.is_none() {
                    this.connect_hub(account, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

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
        if self.hub_updating(account, crate::app::sidebar::unix_now())
            || (acc.direct && self.local_server_error.is_some())
        {
            return None;
        }
        match &acc.status {
            Status::Offline(reason) => Some(reason),
            Status::Unknown if self.links.get(account)?.stopping_at.is_some() => {
                Some("The server did not return after the update")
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
            None if self.links[account].conn.is_some() => "Reconnecting…".to_owned(),
            None => "Fix the hub file and restart pi-desktop".to_owned(),
        }
    }
}
