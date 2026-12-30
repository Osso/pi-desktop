//! Running TUI sessions open in a terminal through remote-agent, which hosts
//! them: `remote-agent --host <machine> attach <name>`. The name comes from
//! `remote-agent --host <machine> list`, matched by the pi session id.

use std::process::{Command, Output, Stdio};

use anyhow::{Context as _, Result, bail};
use serde_json::Value;

/// An explicit `$TERMINAL` names a single executable that accepts `-e`.
fn configured_terminal(configured: Option<&str>) -> Option<&str> {
    configured
        .map(str::trim)
        .filter(|terminal| !terminal.is_empty())
}

/// Apps opened from Finder or the Dock may not have `~/.local/bin` on `PATH`.
fn find_remote_agent() -> String {
    if cfg!(target_os = "macos")
        && let Some(home) = std::env::var_os("HOME")
    {
        let installed = std::path::Path::new(&home).join(".local/bin/remote-agent");
        if installed.exists() {
            return installed.to_string_lossy().into_owned();
        }
    }
    "remote-agent".to_owned()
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

fn list_remote_agent_sessions(remote_agent: &str, host: &str) -> Result<Value> {
    let output = Command::new(remote_agent)
        .args(["--host", host, "list"])
        .stdin(Stdio::null())
        .output()
        .context("run remote-agent list")?;
    parse_session_list(host, &output)
}

fn parse_session_list(host: &str, output: &Output) -> Result<Value> {
    require_success(output, format_args!("remote-agent list on {host}"))?;
    serde_json::from_slice(&output.stdout).context("parse remote-agent list")
}

fn require_success(output: &Output, operation: impl std::fmt::Display) -> Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.trim();
    let separator = if detail.is_empty() { "" } else { ": " };
    bail!("{operation}: {}{separator}{detail}", output.status);
}

/// Open session `session_id` on `host` in a new terminal.
pub fn open(host: &str, session_id: &str) -> Result<()> {
    let remote_agent = find_remote_agent();
    let list = list_remote_agent_sessions(&remote_agent, host)?;
    let Some(name) = remote_agent_name(&list, session_id) else {
        bail!(
            "remote-agent on {host} does not host this session; open it in the terminal that runs it"
        );
    };
    let configured = std::env::var("TERMINAL").ok();
    let terminal = configured_terminal(configured.as_deref());
    let attach = [remote_agent.as_str(), "--host", host, "attach", &name];
    if cfg!(target_os = "macos") && terminal.is_none() {
        let command = attach.map(shell_quote).join(" ");
        return open_terminal_app(&command);
    }
    let terminal = terminal.unwrap_or("rio");
    Command::new(terminal)
        .arg("-e")
        .args(attach)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("start {terminal}"))?;
    Ok(())
}

fn open_terminal_app(command: &str) -> Result<()> {
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv"])
        .args(["-e", "tell application \"Terminal\""])
        .args(["-e", "activate"])
        .args(["-e", "do script (item 1 of argv)"])
        .args(["-e", "end tell"])
        .args(["-e", "end run"])
        .arg(command)
        .stdin(Stdio::null())
        .output()
        .context("run osascript to open Terminal.app")?;
    require_success(&output, "open Terminal.app through osascript")
}

/// Quote a single POSIX shell word for Terminal.app.
fn shell_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::{configured_terminal, remote_agent_name, shell_quote};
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
    fn configured_terminal_trims_the_executable_without_splitting_it() {
        assert_eq!(
            configured_terminal(Some(" /path with spaces/kitty \n")),
            Some("/path with spaces/kitty")
        );
        assert_eq!(configured_terminal(Some("  ")), None);
        assert_eq!(configured_terminal(None), None);
    }

    #[test]
    fn terminal_shell_quoting_preserves_argument_boundaries_and_literals() {
        let words = [
            "/path with spaces/remote-agent",
            "it's a host",
            "$HOME;*",
            "",
        ];
        let arguments = words.map(shell_quote).join(" ");
        let command = format!("printf '%s\\0' {arguments}");
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", &command])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            output.stdout,
            b"/path with spaces/remote-agent\0it's a host\0$HOME;*\0\0"
        );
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
