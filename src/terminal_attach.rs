//! Running TUI sessions open in a terminal through remote-agent, which hosts
//! them: `remote-agent --host <machine> attach <name>`. The name comes from
//! `remote-agent --host <machine> list`, matched by the pi session id.

use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail};
use serde_json::Value;

/// The terminal command that runs a program: `$TERMINAL -e`, else
/// `wezterm start --`.
fn terminal() -> Vec<String> {
    match std::env::var("TERMINAL") {
        Ok(terminal) if !terminal.trim().is_empty() => vec![terminal, "-e".to_owned()],
        _ => vec!["wezterm".to_owned(), "start".to_owned(), "--".to_owned()],
    }
}

/// The remote-agent session running pi session `session_id`, from a
/// `remote-agent list` reply.
pub fn remote_agent_name(list: &Value, session_id: &str) -> Option<String> {
    list["sessions"]
        .as_array()?
        .iter()
        .find(|s| s["conversation"].as_str() == Some(session_id) && s["running"] == true)
        .and_then(|s| s["name"].as_str())
        .map(str::to_owned)
}

fn list_remote_agent_sessions(host: &str) -> Result<Value> {
    let output = Command::new("remote-agent")
        .args(["--host", host, "list"])
        .stdin(Stdio::null())
        .output()
        .context("run remote-agent list")?;
    if !output.status.success() {
        bail!(
            "remote-agent list on {host}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    serde_json::from_slice(&output.stdout).context("parse remote-agent list")
}

/// Open session `session_id` on `host` in a new terminal; blocks on the list.
pub fn open(host: &str, session_id: &str) -> Result<()> {
    let list = list_remote_agent_sessions(host)?;
    let Some(name) = remote_agent_name(&list, session_id) else {
        bail!(
            "remote-agent on {host} does not host this session; open it in the terminal that runs it"
        );
    };
    let terminal = terminal();
    Command::new(&terminal[0])
        .args(&terminal[1..])
        .args(["remote-agent", "--host", host, "attach", &name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("start {}", terminal[0]))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::remote_agent_name;
    use serde_json::json;

    #[test]
    fn finds_the_running_remote_agent_session_by_pi_session_id() {
        let list = json!({"sessions": [
            {"name": "old", "conversation": "s1", "running": false},
            {"name": "world-of-osso", "conversation": "s1", "running": true},
            {"name": "other", "conversation": "s2", "running": true},
        ]});
        assert_eq!(
            remote_agent_name(&list, "s1").as_deref(),
            Some("world-of-osso")
        );
        assert_eq!(remote_agent_name(&list, "s3"), None);
    }
}
