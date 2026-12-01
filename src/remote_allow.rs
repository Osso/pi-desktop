//! Local settings and exceptions for Pi's remote-execution policy.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::NamedTempFile;

pub(crate) const FILE_NAME: &str = "remote-execution-allow.json";

pub(crate) fn agent_dir() -> Option<PathBuf> {
    let override_dir = std::env::var_os("PI_CODING_AGENT_DIR").map(PathBuf::from);
    resolve_agent_dir(override_dir, std::env::home_dir())
}

fn resolve_agent_dir(override_dir: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    let Some(dir) = override_dir.filter(|dir| !dir.as_os_str().is_empty()) else {
        return Some(home?.join(".config/pi/agent"));
    };
    match dir.strip_prefix("~") {
        Ok(relative) => Some(home?.join(relative)),
        Err(_) => Some(dir),
    }
}

/// An exception applies only when the local settings explicitly refuse remote execution.
pub(crate) fn read_exceptions_enabled(agent_dir: &Path) -> Result<bool> {
    let Some(settings): Option<Value> = read_json(&agent_dir.join("settings.json"))? else {
        return Ok(false);
    };
    Ok(settings.pointer("/server/allowRemoteExecution") == Some(&Value::Bool(false)))
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct AllowList {
    sessions: Vec<Session>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    host_id: String,
    session_id: String,
}

impl Session {
    fn matches(&self, host_id: &str, session_id: &str) -> bool {
        self.host_id == host_id && self.session_id == session_id
    }
}

impl AllowList {
    pub(crate) fn contains(&self, host_id: &str, session_id: &str) -> bool {
        self.sessions
            .iter()
            .any(|row| row.matches(host_id, session_id))
    }
}

pub(crate) fn read(path: &Path) -> Result<AllowList> {
    Ok(read_json(path)?.unwrap_or_default())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err).with_context(|| format!("Read {}", path.display())),
    };
    let value =
        serde_json::from_slice(&bytes).with_context(|| format!("Parse {}", path.display()))?;
    Ok(Some(value))
}

/// Read the latest list and apply the menu's action without changing other entries.
pub(crate) fn set_allowed(
    path: &Path,
    host_id: &str,
    session_id: &str,
    allowed: bool,
) -> Result<()> {
    let mut list = read(path)?;
    if list.contains(host_id, session_id) == allowed {
        return Ok(());
    }
    if allowed {
        list.sessions.push(Session {
            host_id: host_id.to_owned(),
            session_id: session_id.to_owned(),
        });
    } else {
        list.sessions
            .retain(|row| !row.matches(host_id, session_id));
    }
    write(&list, path).with_context(|| format!("Write {}", path.display()))
}

fn write(list: &AllowList, path: &Path) -> Result<()> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = NamedTempFile::new_in(dir).context("Create a temporary allow file")?;
    serde_json::to_writer(temp.as_file_mut(), list).context("Write the temporary allow file")?;
    temp.persist(path).context("Replace the allow file")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_agent_dir_uses_the_local_home_or_the_override() {
        let home = PathBuf::from("/home/osso");
        let custom = PathBuf::from("/custom/pi");
        assert_eq!(
            resolve_agent_dir(None, Some(home.clone())),
            Some(home.join(".config/pi/agent"))
        );
        assert_eq!(resolve_agent_dir(Some(custom.clone()), None), Some(custom));
        assert_eq!(
            resolve_agent_dir(Some("~/pi-test".into()), Some(home.clone())),
            Some(home.join("pi-test"))
        );
    }

    #[test]
    fn granting_and_revoking_updates_only_the_exact_host_and_session_pair() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        assert!(!read(&path).unwrap().contains("agent-server", "s1"));
        set_allowed(&path, "agent-server", "s1", true).unwrap();
        set_allowed(&path, "agent-server", "s1", true).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
            json!({"sessions": [{"hostId": "agent-server", "sessionId": "s1"}]})
        );

        set_allowed(&path, "travel-laptop", "s1", true).unwrap();
        set_allowed(&path, "agent-server", "s2", true).unwrap();
        set_allowed(&path, "agent-server", "s1", false).unwrap();
        let list = read(&path).unwrap();
        assert!(!list.contains("agent-server", "s1"));
        assert!(list.contains("travel-laptop", "s1"));
        assert!(list.contains("agent-server", "s2"));
    }

    #[test]
    fn revoking_the_last_entry_replaces_the_file_without_changing_open_readers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        set_allowed(&path, "agent-server", "s1", true).unwrap();
        let before = fs::File::open(&path).unwrap();

        set_allowed(&path, "agent-server", "s1", false).unwrap();

        let old: AllowList = serde_json::from_reader(before).unwrap();
        assert!(old.contains("agent-server", "s1"));
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
            json!({"sessions": []})
        );
    }

    #[test]
    fn an_invalid_allow_file_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let invalid = r#"{"sessions":[{"hostId":"agent-server"}]}"#;
        fs::write(&path, invalid).unwrap();
        assert!(set_allowed(&path, "agent-server", "s1", true).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
    }
}
