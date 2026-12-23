//! Query and change grants on the executing Pi server. The primary remote
//! hub requires signed requests. An unavailable daemon is not an empty grant.

pub(crate) mod proof;

use anyhow::bail;
use serde_json::{Value, json};

use crate::remote_grants::request_at;

/// The session's authsudo state: `Some(granted)`, or `None` when authd is
/// not available on this computer.
pub(crate) async fn fetch(
    session_id: &str,
    hub: Option<&str>,
    executor: &gpui_kit::BackgroundExecutor,
) -> anyhow::Result<Option<bool>> {
    let reply = request_at(list_frame(session_id), hub, executor).await?;
    parse_list(&reply)
}

fn list_frame(session_id: &str) -> Value {
    json!({"id": "7", "type": "session_grants", "sessionId": session_id,
        "action": "list", "source": "authsudo"})
}

/// Grant (`enable`) or revoke authsudo for a session.
pub(crate) fn change_frame(session_id: &str, enable: bool) -> Value {
    json!({"id": "8", "type": "session_grants", "sessionId": session_id,
        "action": if enable { "grant" } else { "revoke" }, "source": "authsudo"})
}

/// Whether the session may edit guarded config files, or `None` when this
/// computer has no authd, or its authd or Pi server does not know the request.
pub(crate) async fn fetch_config_access(
    session_id: &str,
    executor: &gpui_kit::BackgroundExecutor,
) -> anyhow::Result<Option<bool>> {
    parse_config_access(request_at(config_access_frame(session_id), None, executor).await)
}

fn config_access_frame(session_id: &str) -> Value {
    json!({"id": "16", "type": "session_grants", "sessionId": session_id,
        "action": "list_config_access", "source": "authsudo"})
}

pub(crate) fn revoke_config_access_frame(session_id: &str) -> Value {
    json!({"id": "17", "type": "session_grants", "sessionId": session_id,
        "action": "revoke_config_access", "source": "authsudo"})
}

fn parse_config_access(reply: anyhow::Result<Value>) -> anyhow::Result<Option<bool>> {
    match reply {
        Err(error) if error.to_string().ends_with("(invalid_request)") => Ok(None),
        reply => parse_list(&reply?),
    }
}

pub(crate) fn check_config_access_revoked(reply: &Value) -> anyhow::Result<()> {
    match parse_list(reply)? {
        None => bail!("config-guard access is not available"),
        Some(false) => Ok(()),
        Some(true) => bail!("config-guard access was not revoked"),
    }
}

fn parse_list(reply: &Value) -> anyhow::Result<Option<bool>> {
    match reply["status"].as_str() {
        Some("unavailable") => Ok(None),
        Some("ok") => Ok(Some(granted(reply)?)),
        _ => bail!("Invalid authsudo reply"),
    }
}

/// A change succeeded only when the server reports the requested state:
/// `unavailable` (no authd) changes nothing, and a report of the opposite
/// state means the change did not take effect.
pub(crate) fn check_change(reply: &Value, enable: bool) -> anyhow::Result<()> {
    match parse_list(reply)? {
        None => bail!("authsudo is not available"),
        Some(granted) if granted == enable => Ok(()),
        Some(_) if enable => bail!("authsudo grant was not applied"),
        Some(_) => bail!("authsudo revoke was not applied"),
    }
}

fn granted(reply: &Value) -> anyhow::Result<bool> {
    reply["granted"]
        .as_bool()
        .ok_or_else(|| anyhow::anyhow!("Invalid authsudo reply"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_grants::exchange;

    const FAKE_PI: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fake_pi_grants.py"
    );

    fn send(frame: Value) -> anyhow::Result<Value> {
        futures::executor::block_on(exchange(FAKE_PI, frame))
    }

    /// Read only. Use an active main session on the configured signing hub.
    #[test]
    #[ignore = "requires the provisioned Desktop key and PI_AUTH_SUDO_TEST_SESSION"]
    fn live_signed_authsudo_list() {
        let session = std::env::var("PI_AUTH_SUDO_TEST_SESSION").unwrap();
        let hub = crate::hub::load().unwrap().remove(0);
        assert_eq!(hub.name, "agent-server");
        let reply = futures::executor::block_on(crate::remote_grants::exchange_at(
            &hub.name,
            &hub.argv,
            list_frame(&session),
            true,
        ))
        .unwrap();
        let granted = parse_list(&reply).unwrap();
        println!("Signed authsudo list: {granted:?}");
        assert!(granted.is_some(), "authd unavailable");
    }

    #[test]
    fn authsudo_state_and_changes_round_trip_through_local_stdio() {
        // s1 starts granted, s2 starts not granted: `false` is a state,
        // not the `None` an unavailable authd reports.
        assert_eq!(
            parse_list(&send(list_frame("s1")).unwrap()).unwrap(),
            Some(true)
        );
        assert_eq!(
            parse_list(&send(list_frame("s2")).unwrap()).unwrap(),
            Some(false)
        );
        for session_id in ["s1", "s2"] {
            check_change(&send(change_frame(session_id, true)).unwrap(), true).unwrap();
            check_change(&send(change_frame(session_id, false)).unwrap(), false).unwrap();
        }
    }

    #[test]
    fn config_access_is_hidden_only_when_the_server_cannot_report_it() {
        let list = |id| parse_config_access(send(config_access_frame(id)));
        assert_eq!(list("s1").unwrap(), Some(true));
        assert_eq!(list("s2").unwrap(), Some(false));
        assert_eq!(list("s3").unwrap(), None);
        // s6 is an older Pi server; s7 cannot read the grant.
        assert_eq!(list("s6").unwrap(), None);
        assert_eq!(
            list("s7").unwrap_err().to_string(),
            "Could not read the grant (grant_failed)"
        );
    }

    #[test]
    fn a_config_access_revoke_needs_the_server_to_report_no_access() {
        let revoke =
            |id| check_config_access_revoked(&send(revoke_config_access_frame(id)).unwrap());
        revoke("s1").unwrap();
        for (id, message) in [
            ("s3", "config-guard access is not available"),
            ("s4", "Invalid authsudo reply"),
            ("s5", "config-guard access was not revoked"),
        ] {
            assert_eq!(revoke(id).unwrap_err().to_string(), message);
        }
    }

    #[test]
    fn an_unavailable_authd_is_no_state_and_no_change() {
        assert_eq!(parse_list(&send(list_frame("s3")).unwrap()).unwrap(), None);
        for enable in [true, false] {
            let error =
                check_change(&send(change_frame("s3", enable)).unwrap(), enable).unwrap_err();
            assert_eq!(error.to_string(), "authsudo is not available");
        }
    }

    #[test]
    fn a_change_reporting_the_wrong_state_is_an_error() {
        // s5 reports the opposite of every requested change.
        let error = check_change(&send(change_frame("s5", true)).unwrap(), true).unwrap_err();
        assert_eq!(error.to_string(), "authsudo grant was not applied");
        let error = check_change(&send(change_frame("s5", false)).unwrap(), false).unwrap_err();
        assert_eq!(error.to_string(), "authsudo revoke was not applied");
    }

    #[test]
    fn a_malformed_reply_is_an_error_not_a_state() {
        // s4 answers every action with malformed data.
        assert_eq!(
            parse_list(&send(list_frame("s4")).unwrap())
                .unwrap_err()
                .to_string(),
            "Invalid authsudo reply"
        );
        for enable in [true, false] {
            assert_eq!(
                check_change(&send(change_frame("s4", enable)).unwrap(), enable)
                    .unwrap_err()
                    .to_string(),
                "Invalid authsudo reply"
            );
        }
    }

    #[test]
    fn an_unknown_session_is_refused_by_the_server() {
        for frame in [list_frame("other"), change_frame("other", true)] {
            assert_eq!(
                send(frame).unwrap_err().to_string(),
                "Session metadata not found (not_found)"
            );
        }
    }
}
