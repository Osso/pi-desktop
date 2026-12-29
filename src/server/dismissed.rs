//! Idle sessions dismissed from the inbox. A temporary dismissal names the
//! idle turn it hid (`turn.since`, in milliseconds): once the session works
//! and goes idle again, even within the same second, it is listed again. An
//! always-ignore names no turn and hides the session until it is removed by
//! hand. Saved per computer in `$XDG_CONFIG_HOME/pi-desktop/inbox-dismissed`
//! as a JSON object from `"<host id> <session id>"` to that turn's `since` in
//! Unix ms, or `null` for an always-ignore. Old files holding only integer
//! (temporary) values load unchanged.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context as _, Result};

use crate::server::IdleSession;

#[derive(Debug, Default)]
pub struct DismissedSessions {
    /// `None` keeps dismissals for this run only (tests, no home directory).
    path: Option<PathBuf>,
    /// Turn `since` in Unix ms for a temporary dismissal; `None` (JSON
    /// `null`) is a permanent always-ignore.
    turns: BTreeMap<String, Option<i64>>,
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
        match self.turns.get(&key(&item.host_id, &item.session_id)) {
            Some(None) => true,
            Some(Some(since_ms)) => *since_ms == item.turn.since_ms,
            None => false,
        }
    }

    /// Hide `item` until its next turn, and forget temporary dismissals of
    /// sessions that `known` no longer lists. Always-ignores are kept even
    /// when their session is missing, and a temporary dismissal never
    /// downgrades one. Saves when a file backs the list.
    pub fn dismiss(
        &mut self,
        item: &IdleSession,
        known: impl Fn(&str, &str) -> bool,
    ) -> Result<()> {
        self.reload()?;
        self.turns.retain(|entry, dismissal| {
            dismissal.is_none()
                || entry
                    .split_once(' ')
                    .is_some_and(|(host_id, session_id)| known(host_id, session_id))
        });
        let entry = key(&item.host_id, &item.session_id);
        if !matches!(self.turns.get(&entry), Some(None)) {
            self.turns.insert(entry, Some(item.turn.since_ms));
        }
        self.save()
    }

    /// Always hide `item`, across later turns and restarts, until its entry
    /// is removed from the saved file by hand. Saves when a file backs the
    /// list.
    pub fn ignore(&mut self, item: &IdleSession) -> Result<()> {
        self.reload()?;
        self.turns
            .insert(key(&item.host_id, &item.session_id), None);
        self.save()
    }

    /// Another window may have saved since this one read the file.
    fn reload(&mut self) -> Result<()> {
        if let Some(path) = &self.path {
            self.turns = Self::load(path.clone())?.turns;
        }
        Ok(())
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
        idle_on("aso", session_id, since_ms)
    }

    fn idle_on(host_id: &str, session_id: &str, since_ms: i64) -> IdleSession {
        IdleSession {
            host: 0,
            host_id: host_id.into(),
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
        let saved: BTreeMap<String, Option<i64>> =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved, BTreeMap::from([("aso s1".to_owned(), Some(2))]));
    }

    #[test]
    fn an_always_ignore_survives_new_turns_and_a_reload_on_its_host_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox-dismissed");
        let mut dismissed = DismissedSessions::load(path.clone()).unwrap();
        dismissed.ignore(&idle("s1", 100)).unwrap();
        assert!(dismissed.hides(&idle("s1", 100)));
        assert!(dismissed.hides(&idle("s1", 250)));
        // A temporary dismissal must not downgrade the always-ignore.
        dismissed.dismiss(&idle("s1", 250), |_, _| true).unwrap();
        assert!(dismissed.hides(&idle("s1", 375)));

        let reloaded = DismissedSessions::load(path).unwrap();
        assert!(reloaded.hides(&idle("s1", 100)));
        assert!(reloaded.hides(&idle("s1", 250)));
        assert!(!reloaded.hides(&idle_on("other", "s1", 100)));
        assert!(!reloaded.hides(&idle("s2", 100)));
    }

    #[test]
    fn a_second_window_keeps_what_the_first_one_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox-dismissed");
        let mut first = DismissedSessions::load(path.clone()).unwrap();
        let mut second = DismissedSessions::load(path.clone()).unwrap();
        first.ignore(&idle("a", 1)).unwrap();
        second.dismiss(&idle("b", 2), |_, _| true).unwrap();
        let saved = DismissedSessions::load(path).unwrap();
        assert!(saved.hides(&idle("a", 9)));
        assert!(saved.hides(&idle("b", 2)));
    }

    #[test]
    fn pruning_keeps_an_always_ignore_for_a_missing_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox-dismissed");
        let mut dismissed = DismissedSessions::load(path.clone()).unwrap();
        dismissed.ignore(&idle("gone", 1)).unwrap();
        dismissed.dismiss(&idle("temp", 2), |_, _| true).unwrap();
        // `gone` is no longer listed, so its temporary peers would be
        // forgotten; the always-ignore stays.
        dismissed
            .dismiss(&idle("s1", 3), |host, session| {
                host == "aso" && session == "s1"
            })
            .unwrap();
        let saved: BTreeMap<String, Option<i64>> =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(
            saved,
            BTreeMap::from([
                ("aso gone".to_owned(), None),
                ("aso s1".to_owned(), Some(3)),
            ])
        );
    }

    #[test]
    fn permanent_and_old_numeric_temporary_dismissals_coexist() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox-dismissed");
        std::fs::write(&path, r#"{"aso s1": 100, "aso s2": null, "other s1": 100}"#).unwrap();
        let dismissed = DismissedSessions::load(path).unwrap();
        assert!(dismissed.hides(&idle("s1", 100)));
        assert!(
            !dismissed.hides(&idle("s1", 250)),
            "the old numeric dismissal still ends with the turn"
        );
        assert!(dismissed.hides(&idle("s2", 999)));
        assert!(dismissed.hides(&idle_on("other", "s1", 100)));
        assert!(!dismissed.hides(&idle_on("other", "s2", 999)));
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
