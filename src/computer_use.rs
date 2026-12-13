//! Computer use per session via local or primary SSH stdio, never over the hub
//! link. Off by default; Pi gives the tool processes of an enabled
//! session and its sub-agents `PI_COMPUTER_USE=1`, and niri refuses agent
//! input actions without it. Session summaries carry the state
//! (`computerUse`); the session's own server handles the change.

use serde_json::{Value, json};

pub(crate) fn set_frame(session_id: &str, enabled: bool) -> Value {
    json!({"id": "4", "type": "set_computer_use", "sessionId": session_id, "enabled": enabled})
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
    fn remote_computer_use_requires_agent_server_stdio() {
        let send_to = |host: &str, enabled| {
            let argv = [
                FAKE_PI.into(),
                "server".into(),
                "--stdio".into(),
                host.into(),
            ];
            futures::executor::block_on(crate::remote_grants::exchange_at(
                "primary",
                &argv,
                set_frame("s1", enabled),
                true,
            ))
        };
        for enabled in [true, false] {
            assert_eq!(send_to("agent-server", enabled).unwrap(), json!({}));
        }
        assert_eq!(
            send_to("aso", true).unwrap_err().to_string(),
            "Expected agent-server for computer use"
        );
    }

    #[test]
    fn computer_use_switches_through_local_stdio() {
        for enabled in [true, false] {
            assert_eq!(send(set_frame("s1", enabled)).unwrap(), json!({}));
        }
        let error = send(set_frame("s2", true)).unwrap_err();
        assert_eq!(error.to_string(), "Session not running (not_managed)");
    }
}
