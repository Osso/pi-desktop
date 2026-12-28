//! Local Pi stdio and direct primary SSH requests for computer use and signed authsudo.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use futures::future::{Either, select};
use gpui_kit::BackgroundExecutor;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::host::{HostConnection, Incoming};
use crate::server::PROTOCOL_VERSION;

const RESPONSE_TIMEOUT: Duration = Duration::from_secs(10);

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

/// An exception applies only when local settings explicitly refuse remote execution.
pub(crate) fn read_exceptions_enabled(agent_dir: &Path) -> Result<bool> {
    let path = agent_dir.join("settings.json");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err).with_context(|| format!("Read {}", path.display())),
    };
    let settings: Value =
        serde_json::from_slice(&bytes).with_context(|| format!("Parse {}", path.display()))?;
    Ok(settings.pointer("/server/allowRemoteExecution") == Some(&Value::Bool(false)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Grant,
    Revoke,
}

impl Change {
    pub(crate) fn frame(self, host_id: &str, session_id: &str) -> Value {
        let (id, command) = match self {
            Self::Grant => ("1", "grant_remote_execution"),
            Self::Revoke => ("3", "revoke_remote_execution"),
        };
        json!({"id": id, "type": command, "hostId": host_id, "sessionId": session_id})
    }
}

#[derive(Deserialize)]
pub(crate) struct GrantList {
    grants: Vec<Grant>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    host_id: String,
    session_id: String,
}

impl GrantList {
    pub(crate) fn change_for(&self, host_id: &str, session_id: &str) -> Change {
        let granted = self
            .grants
            .iter()
            .any(|grant| grant.host_id == host_id && grant.session_id == session_id);
        if granted {
            Change::Revoke
        } else {
            Change::Grant
        }
    }
}

pub(crate) async fn fetch_list(executor: &BackgroundExecutor) -> Result<GrantList> {
    let data = request(list_frame(), executor).await?;
    serde_json::from_value(data).context("Read the local Pi grant list")
}

fn list_frame() -> Value {
    json!({"id": "2", "type": "list_remote_grants"})
}

fn hello_frame() -> Value {
    json!({"id": "0", "type": "hello", "version": PROTOCOL_VERSION})
}

pub(crate) fn find_local_pi() -> String {
    if let Ok(program) = std::env::var("PI_DESKTOP_PI") {
        return program;
    }
    if let Some(path) = std::env::home_dir().map(|home| home.join(".local/bin/pi"))
        && path.is_file()
        && let Some(path) = path.to_str()
    {
        return path.to_owned();
    }
    "pi".to_owned()
}

pub(crate) async fn request(frame: Value, executor: &BackgroundExecutor) -> Result<Value> {
    request_at(frame, None, executor).await
}

pub(crate) async fn request_at(
    frame: Value,
    hub: Option<&str>,
    executor: &BackgroundExecutor,
) -> Result<Value> {
    let send = async {
        match hub {
            None => exchange(&find_local_pi(), frame.clone()).await,
            Some(name) => {
                let remote = crate::hub::load()?
                    .into_iter()
                    .next()
                    .filter(|h| h.name == name && h.argv.first().is_some_and(|s| s == "ssh"))
                    .context("Primary SSH hub changed")?;
                exchange_at(&remote.name, &remote.argv, frame.clone(), true).await
            }
        }
    };
    // An authsudo grant waits for a user decision (up to 600s) and the server reply.
    let deadline = if frame["type"] == "session_grants"
        && frame["source"] == "authsudo"
        && frame["action"] == "grant"
    {
        Duration::from_secs(630)
    } else {
        RESPONSE_TIMEOUT
    };
    let timeout = executor.timer(deadline);
    match select(Box::pin(send), timeout).await {
        Either::Left((result, _)) => result,
        Either::Right(_) => bail!("The Pi server did not respond in time"),
    }
}

pub(crate) async fn exchange(program: &str, command: Value) -> Result<Value> {
    let argv = [program.to_owned(), "server".into(), "--stdio".into()];
    exchange_at("local Pi", &argv, command, false).await
}

pub(crate) async fn exchange_at(
    name: &str,
    argv: &[String],
    mut command: Value,
    primary_ssh: bool,
) -> Result<Value> {
    let (mut connection, mut incoming) = HostConnection::spawn(name, argv)?;
    let hello = send_frame(&mut connection, &mut incoming, hello_frame()).await?;
    let toggle = match command["type"].as_str() {
        Some("set_computer_use") => Some("computer use"),
        Some("set_local_network") => Some("local network"),
        Some("set_browser_use") => Some("browser use"),
        Some("set_warp_access") => Some("WARP access"),
        Some("set_server_control") => Some("Pi server control"),
        Some("set_keep_open") => Some("Keep open"),
        Some("set_allow_deployments") => Some("deployment access"),
        Some("set_journal_access") => Some("journal access"),
        _ => None,
    };
    if primary_ssh && let Some(name) = toggle {
        if hello["hostId"] != "agent-server" {
            bail!("Expected agent-server for {name}");
        }
    } else if primary_ssh {
        let instance = signing_instance(&hello)?;
        let session = command["sessionId"]
            .as_str()
            .context("Missing authsudo session")?
            .to_owned();
        crate::authsudo::proof::sign(&mut command, "agent-server", instance, &session)?;
    }
    send_frame(&mut connection, &mut incoming, command).await
}

fn signing_instance(hello: &Value) -> Result<&str> {
    if hello["hostId"] != "agent-server" || hello["authsudoProofRequired"] != true {
        bail!("Expected an authenticated authsudo endpoint on agent-server");
    }
    hello["serverInstanceId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .context("Missing Pi server instance")
}

async fn send_frame(
    connection: &mut HostConnection,
    incoming: &mut UnboundedReceiver<Incoming>,
    frame: Value,
) -> Result<Value> {
    connection.send(&frame)?;
    while let Some(message) = incoming.next().await {
        match message {
            Incoming::Event(message) => {
                if let Some(data) = response_data(message, &frame)? {
                    return Ok(data);
                }
            }
            Incoming::Malformed { error, .. } => bail!("Invalid Pi reply: {error}"),
            Incoming::Closed(reason) => bail!("Pi server: {reason}"),
        }
    }
    bail!("The Pi server closed without a reply")
}

fn response_data(mut message: Value, frame: &Value) -> Result<Option<Value>> {
    if message["type"] != "response" || message["id"] != frame["id"] {
        return Ok(None);
    }
    let command = &frame["type"];
    if message["command"] != *command {
        bail!("Expected a reply to {command}, got {}", message["command"]);
    }
    match message["success"].as_bool() {
        Some(true) => Ok(Some(
            message
                .get_mut("data")
                .context("Pi reply has no data")?
                .take(),
        )),
        Some(false) => {
            let error = message["error"]["message"]
                .as_str()
                .context("Pi reply has no error message")?;
            let code = message["error"]["code"]
                .as_str()
                .context("Pi reply has no error code")?;
            bail!("{error} ({code})");
        }
        None => bail!("Pi reply has no success flag"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_grants_require_the_expected_hub_and_instance() {
        let mut hello = json!({"hostId":"agent-server","serverInstanceId":"run-1","authsudoProofRequired":true});
        assert_eq!(signing_instance(&hello).unwrap(), "run-1");
        for (field, value) in [
            ("hostId", json!("aso")),
            ("serverInstanceId", json!("")),
            ("authsudoProofRequired", json!(false)),
        ] {
            let original = hello[field].take();
            hello[field] = value;
            assert!(signing_instance(&hello).is_err());
            hello[field] = original;
        }
    }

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
    fn the_remote_grant_requests_use_the_local_server_frames() {
        assert_eq!(hello_frame(), json!({"id":"0","type":"hello","version":1}));
        assert_eq!(list_frame(), json!({"id":"2","type":"list_remote_grants"}));
        assert_eq!(
            Change::Grant.frame("agent-server", "s1"),
            json!({
                "id":"1", "type":"grant_remote_execution", "hostId":"agent-server", "sessionId":"s1"
            })
        );
        assert_eq!(
            Change::Revoke.frame("agent-server", "s1"),
            json!({
                "id":"3", "type":"revoke_remote_execution", "hostId":"agent-server", "sessionId":"s1"
            })
        );
    }

    #[test]
    fn remote_grant_replies_match_id_and_command_and_keep_server_errors() {
        let frame = Change::Grant.frame("agent-server", "not-running");
        let mut response = json!({"type":"response", "id":"1", "command":"grant_remote_execution",
            "success":false, "error":{"code":"not_managed","message":"Session not running"}});
        let err = response_data(response.clone(), &frame).unwrap_err();
        assert_eq!(err.to_string(), "Session not running (not_managed)");
        response["id"] = json!("99");
        assert_eq!(response_data(response.clone(), &frame).unwrap(), None);
        response["id"] = json!("1");
        response["command"] = json!("list_remote_grants");
        assert!(response_data(response, &frame).is_err());
    }

    #[test]
    fn remote_grants_round_trip_through_local_stdio() {
        let program = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fake_pi_grants.py"
        );
        let exchange = |frame| futures::executor::block_on(exchange(program, frame));
        let grants: GrantList = serde_json::from_value(exchange(list_frame()).unwrap()).unwrap();
        assert_eq!(grants.change_for("agent-server", "s1"), Change::Revoke);
        assert_eq!(grants.change_for("agent-server", "s2"), Change::Grant);
        assert_eq!(grants.change_for("another-machine", "s1"), Change::Grant);
        for change in [Change::Grant, Change::Revoke] {
            assert_eq!(
                exchange(change.frame("agent-server", "s1")).unwrap(),
                json!({})
            );
        }
        let error = exchange(Change::Grant.frame("agent-server", "s2")).unwrap_err();
        assert_eq!(error.to_string(), "Session not running (not_managed)");
    }

    #[test]
    fn session_flags_stdio_set_clear_and_server_error() {
        let program = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fake_pi_grants.py"
        );
        let send = |frame| futures::executor::block_on(exchange(program, frame));
        for (id, command, label) in [
            ("9", "set_local_network", "local network"),
            ("10", "set_browser_use", "browser use"),
            ("11", "set_warp_access", "WARP access"),
            ("12", "set_server_control", "Pi server control"),
            ("13", "set_keep_open", "Keep open"),
            ("14", "set_allow_deployments", "deployment access"),
            ("15", "set_journal_access", "journal access"),
        ] {
            let frame = |session_id: &str, enabled: bool| json!({"id": id, "type": command, "sessionId": session_id, "enabled": enabled});
            for enabled in [true, false] {
                assert_eq!(send(frame("s1", enabled)).unwrap(), json!({}));
            }
            let error = send(frame("s2", true)).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "The managed-project helper failed; the {label} flag is still saved (server_error)"
                )
            );
        }
    }
}
