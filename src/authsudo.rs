//! Per-session authsudo approval on this computer's Pi server, never on the
//! hub connection: whether sudo confirmation is granted "for this pi
//! session", listed and switched through the local `pi server --stdio`
//! (`session_grants`, source `authsudo`). The server resolves the session's
//! root from its own metadata, so only sessions of this computer can be
//! asked. A list reply of `unavailable` (no authd) reads as `None`; every
//! other unexpected reply is an error, never a guessed state.

use anyhow::bail;
use serde_json::{Value, json};

use crate::remote_grants::request;

/// The session's authsudo state: `Some(granted)`, or `None` when authd is
/// not available on this computer.
pub(crate) async fn fetch(
    session_id: &str,
    executor: &gpui_kit::BackgroundExecutor,
) -> anyhow::Result<Option<bool>> {
    let reply = request(list_frame(session_id), executor).await?;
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
