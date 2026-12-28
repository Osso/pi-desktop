//! The last measured output rate follows the session. The start of an
//! unfinished request belongs only to the attachment that observed it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use serde_json::Value;

use super::ChatView;

#[derive(Default)]
pub(super) struct ReplySpeeds {
    path: Option<PathBuf>,
    rates: BTreeMap<String, u64>,
}

impl ReplySpeeds {
    pub(super) fn load(path: PathBuf) -> Self {
        let rates = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("parse reply speeds"),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(err) => Err(err).context("read reply speeds"),
        };
        match rates {
            Ok(rates) => Self {
                path: Some(path),
                rates,
            },
            Err(err) => {
                log::error!("{}: {err:#}", path.display());
                Self::default()
            }
        }
    }

    fn save(&mut self, key: String, speed: u64) -> Result<()> {
        self.rates.insert(key, speed);
        let Some(path) = &self.path else {
            return Ok(());
        };
        let dir = path.parent().context("missing reply speed directory")?;
        std::fs::create_dir_all(dir)?;
        let file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&file, &self.rates)?;
        file.persist(path)?;
        Ok(())
    }
}

impl ChatView {
    fn reply_speed_key(&self) -> Option<String> {
        let selected = self.session.selected.as_ref()?;
        let machine = &self.hosts.list[selected.host];
        let (hub, host) = (&self.hosts.accounts[machine.user()].hub, &machine.host_id);
        Some(format!("{hub} {host} {}", selected.session_id))
    }

    pub(super) fn saved_reply_speed(&self) -> Option<u64> {
        self.reply_speeds
            .rates
            .get(&self.reply_speed_key()?)
            .copied()
    }

    pub(super) fn record_reply_speed(&mut self, event: &Value, now: u64) {
        let previous = self.session.footer.reply_speed;
        self.session.footer.record_reply(event, now);
        let current = self.session.footer.reply_speed;
        if current == previous {
            return;
        }
        if let (Some(speed), Some(key)) = (current, self.reply_speed_key())
            && let Err(error) = self.reply_speeds.save(key, speed)
        {
            log::error!("Could not save reply speed: {error:#}");
        }
    }
}
