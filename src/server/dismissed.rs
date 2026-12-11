//! Idle sessions dismissed from the inbox. A dismissal names the idle turn
//! it hid (`turn.since`, in milliseconds): once the session works and goes
//! idle again, even within the same second, it is listed again. Saved per
//! computer in `$XDG_CONFIG_HOME/pi-desktop/inbox-dismissed` as a JSON
//! object from `"<host id> <session id>"` to that turn's `since` in Unix ms.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context as _, Result};

use crate::server::IdleSession;

#[derive(Debug, Default)]
pub struct DismissedSessions {
    /// `None` keeps dismissals for this run only (tests, no home directory).
    path: Option<PathBuf>,
    turns: BTreeMap<String, i64>,
}

fn key(host_id: &str, session_id: &str) -> String {
    format!("{host_id} {session_id}")
}

impl DismissedSessions {
    /// The saved dismissals; a missing file is none.
    pub fn load(path: PathBuf) -> Result<Self> {
        let turns = match std::fs::read_to_string(&path) {
            Ok(text) => {
                serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(err) => return Err(err).with_context(|| format!("read {}", path.display())),
        };
        Ok(Self {
            path: Some(path),
            turns,
        })
    }

    /// `$XDG_CONFIG_HOME/pi-desktop/inbox-dismissed`.
    pub fn default_path() -> Option<PathBuf> {
        Some(crate::hub::config_dir()?.join("inbox-dismissed"))
    }

    pub fn hides(&self, item: &IdleSession) -> bool {
        self.turns.get(&key(&item.host_id, &item.session_id)) == Some(&item.turn.since_ms)
    }

    /// Hide `item` until its next turn, and forget dismissals of sessions
    /// that `known` no longer lists. Saves when a file backs the list.
    pub fn dismiss(
        &mut self,
        item: &IdleSession,
        known: impl Fn(&str, &str) -> bool,
    ) -> Result<()> {
        self.turns.retain(|entry, _| {
            entry
                .split_once(' ')
                .is_some_and(|(host_id, session_id)| known(host_id, session_id))
        });
        self.turns
            .insert(key(&item.host_id, &item.session_id), item.turn.since_ms);
        self.save()
    }

    fn save(&self) -> Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(&self.turns)?;
        let temp = path.with_extension("tmp");
        std::fs::write(&temp, text + "\n").with_context(|| format!("write {}", temp.display()))?;
        std::fs::rename(&temp, path).with_context(|| format!("replace {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::SessionTurn;

    fn idle(session_id: &str, since_ms: i64) -> IdleSession {
        IdleSession {
            host: 0,
            host_id: "aso".into(),
            session_id: session_id.into(),
            label: session_id.into(),
            turn: SessionTurn {
                busy: false,
                since_ms,
            },
        }
    }

    #[test]
    fn a_dismissal_survives_a_reload_and_ends_with_the_next_turn() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pi-desktop/inbox-dismissed");
        let mut dismissed = DismissedSessions::load(path.clone()).unwrap();
        dismissed.dismiss(&idle("s1", 100), |_, _| true).unwrap();

        let reloaded = DismissedSessions::load(path).unwrap();
        assert!(reloaded.hides(&idle("s1", 100)));
        assert!(
            !reloaded.hides(&idle("s1", 250)),
            "idle again after a new turn"
        );
        assert!(!reloaded.hides(&idle("s2", 100)));
    }

    #[test]
    fn dismissing_forgets_sessions_that_are_gone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox-dismissed");
        let mut dismissed = DismissedSessions::load(path.clone()).unwrap();
        dismissed.dismiss(&idle("gone", 1), |_, _| true).unwrap();
        dismissed
            .dismiss(&idle("s1", 2), |host, session| {
                host == "aso" && session == "s1"
            })
            .unwrap();
        let saved: BTreeMap<String, i64> =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved, BTreeMap::from([("aso s1".to_owned(), 2)]));
    }

    #[test]
    fn an_unreadable_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox-dismissed");
        std::fs::write(&path, "not json").unwrap();
        let error = DismissedSessions::load(path).expect_err("parse error");
        assert!(format!("{error:#}").contains("parse"), "{error:#}");
    }
}
