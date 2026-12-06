//! Running TUI sessions open in a terminal through remote-agent, which hosts
//! them: `remote-agent --host <machine> attach <name>`. The name comes from
//! `remote-agent --host <machine> list`, matched by the pi session id.

use std::process::{Command, Output, Stdio};

use anyhow::{Context as _, Result, bail};
use serde_json::Value;

/// The terminal that runs a program with `-e`: `$TERMINAL`, else `rio`.
fn terminal(configured: Option<&str>) -> &str {
    configured
        .map(str::trim)
        .filter(|terminal| !terminal.is_empty())
        .unwrap_or("rio")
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
    parse_session_list(host, &output)
}

fn parse_session_list(host: &str, output: &Output) -> Result<Value> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        let separator = if detail.is_empty() { "" } else { ": " };
        bail!(
            "remote-agent list on {host}: {}{separator}{detail}",
            output.status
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
    let configured = std::env::var("TERMINAL").ok();
    let terminal = terminal(configured.as_deref());
    Command::new(terminal)
        .args(["-e", "remote-agent", "--host", host, "attach", &name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("start {terminal}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{remote_agent_name, terminal};
    use serde_json::json;

    #[test]
    fn listing_failure_reports_the_host_and_exit_status_even_without_stderr() {
        for (diagnostic, suffix) in [("", ""), ("host offline", ": host offline")] {
            let output = std::process::Command::new("/bin/sh")
                .args([
                    "-c",
                    "printf '%s' \"$1\" >&2; exit 7",
                    "fixture",
                    diagnostic,
                ])
                .output()
                .unwrap();
            let error = super::parse_session_list("spoke", &output).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("remote-agent list on spoke: exit status: 7{suffix}")
            );
        }
    }

    #[test]
    fn terminal_uses_the_trimmed_setting_or_rio() {
        assert_eq!(terminal(Some(" kitty \n")), "kitty");
        assert_eq!(terminal(Some("  ")), "rio");
        assert_eq!(terminal(None), "rio");
    }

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
