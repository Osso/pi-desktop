//! Computer use per session on this computer's Pi server, never on the hub
//! connection. Off by default; Pi gives the tool processes of an enabled
//! session and its sub-agents `PI_COMPUTER_USE=1`, and niri refuses agent
//! input actions without it. Session summaries carry the state
//! (`computerUse`); only the change goes through the local server.

use anyhow::Result;
use gpui_kit::BackgroundExecutor;
use serde_json::{Value, json};

use crate::remote_grants::request;

pub(crate) async fn set(
    session_id: &str,
    enabled: bool,
    executor: &BackgroundExecutor,
) -> Result<()> {
    request(set_frame(session_id, enabled), executor).await?;
    Ok(())
}

fn set_frame(session_id: &str, enabled: bool) -> Value {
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

    fn send(frame: Value) -> Result<Value> {
        futures::executor::block_on(exchange(FAKE_PI, frame))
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
