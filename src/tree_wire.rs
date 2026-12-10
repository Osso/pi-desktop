//! Pi nests each session entry inside its parent's `children`. Keep that one
//! field as raw JSON while the hub routes and clones the response. Only the
//! tree picker needs to expand it; ordinary frames retain the JSON depth limit.

use std::collections::HashMap;

use anyhow::{Context as _, Result};
use serde::Deserialize as _;
use serde_json::{Value, value::RawValue};

type Fields<'a> = HashMap<String, &'a RawValue>;

fn fields(raw: &RawValue) -> Option<Fields<'_>> {
    serde_json::from_str(raw.get()).ok()
}

/// Both the direct RPC receipt and a replayed session event carry the inner reply.
fn raw_tree(line: &[u8]) -> Option<(&str, &'static str)> {
    let outer: Fields<'_> = serde_json::from_slice(line).ok()?;
    let (reply, path) = match outer.get("type")?.get() {
        "\"session_event\"" => (*outer.get("event")?, "/event/data/tree"),
        "\"response\"" if outer.get("command")?.get() == "\"session_rpc\"" => (
            *fields(outer.get("data")?)?.get("response")?,
            "/data/response/data/tree",
        ),
        _ => return None,
    };
    let reply = fields(reply)?;
    if reply.get("command")?.get() != "\"get_tree\"" {
        return None;
    }
    let data = fields(reply.get("data")?)?;
    Some((data.get("tree")?.get(), path))
}

pub(crate) fn decode_frame(line: &[u8]) -> serde_json::Result<Value> {
    // Pi writes literal command names. Avoid scanning unrelated frames as maps.
    if let Ok(text) = std::str::from_utf8(line)
        && text.contains("\"get_tree\"")
        && let Some((tree, path)) = raw_tree(line)
    {
        let start = tree.as_ptr() as usize - line.as_ptr() as usize;
        let mut envelope = Vec::with_capacity(line.len() - tree.len() + 4);
        envelope.extend_from_slice(&line[..start]);
        envelope.extend_from_slice(b"null");
        envelope.extend_from_slice(&line[start + tree.len()..]);
        let mut frame: Value = serde_json::from_slice(&envelope)?;
        *frame.pointer_mut(path).expect("located the wire tree") = Value::String(tree.to_owned());
        return Ok(frame);
    }
    serde_json::from_slice(line)
}

pub(crate) fn with_tree<T>(raw: &Value, visit: impl FnOnce(&[Value]) -> T) -> Result<T> {
    let mut decoder =
        serde_json::Deserializer::from_str(raw.as_str().context("missing tree payload")?);
    decoder.disable_recursion_limit();
    let nodes = Vec::<Value>::deserialize(serde_stacker::Deserializer::new(&mut decoder))?;
    let result = visit(&nodes);
    drop_tree(nodes);
    Ok(result)
}

/// A default `Value` drop would recurse through the same thousands of nodes.
fn drop_tree(mut stack: Vec<Value>) {
    while let Some(value) = stack.pop() {
        match value {
            Value::Array(children) => stack.extend(children),
            Value::Object(fields) => stack.extend(fields.into_values()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{Incoming, decode_line};
    use crate::tree::tree_items;

    const TREE_REPLY_PREFIX: &str = r#"{"type":"response","success":true,"command":"get_tree","id":"tree-user-only","data":{"leafId":"3529","branchSummarySkipPrompt":true,"tree":["#;
    const TREE_NODE_SUFFIX: &str = "]}";
    const TREE_REPLY_SUFFIX: &str = "]}}";

    fn deep_tree_reply() -> String {
        let mut reply = String::from(TREE_REPLY_PREFIX);
        for id in 0..3530 {
            reply.push_str(&tree_node_prefix(id));
        }
        reply.push_str(&TREE_NODE_SUFFIX.repeat(3530));
        reply.push_str(TREE_REPLY_SUFFIX);
        reply
    }

    const TREE_ENTRY_PREFIX: &str = r#"{"entry":{"type":"message","id":""#;
    const TREE_MESSAGE_PREFIX: &str = r#"","message":{"role":"user","content":"prompt "#;
    const TREE_CHILDREN_PREFIX: &str = r#""}},"children":["#;

    fn tree_node_prefix(id: usize) -> String {
        format!("{TREE_ENTRY_PREFIX}{id}{TREE_MESSAGE_PREFIX}{id}{TREE_CHILDREN_PREFIX}")
    }

    #[test]
    fn rollback_decodes_a_3530_entry_rpc_receipt_and_targets_the_last_prompt() {
        let reply = deep_tree_reply();
        let wire = format!(
            r#"{{"type":"response","id":"c297","command":"session_rpc","data":{{"response":{reply}}}}}"#
        );
        let Some(Incoming::Event(frame)) = decode_line(wire.as_bytes()) else {
            panic!("deep receipt was discarded");
        };
        assert_last_prompt(&frame["data"]["response"]);
    }

    #[test]
    fn replayed_deep_tree_keeps_its_session_identity_sequence_and_last_prompt() {
        let reply = deep_tree_reply();
        let wire = format!(
            r#"{{"type":"session_event","hostId":"build","sessionId":"s1","runtimeInstanceId":"r2","sequence":17,"event":{reply}}}"#
        );
        let Some(Incoming::Event(frame)) = decode_line(wire.as_bytes()) else {
            panic!("deep session event was discarded");
        };
        assert_eq!(frame["hostId"], "build");
        assert_eq!(frame["sessionId"], "s1");
        assert_eq!(frame["runtimeInstanceId"], "r2");
        assert_eq!(frame["sequence"], 17);
        assert_last_prompt(&frame["event"]);
    }

    fn assert_last_prompt(response: &Value) {
        assert_eq!(response["id"], "tree-user-only");
        let data = &response["data"];
        assert_eq!(data["branchSummarySkipPrompt"], true);
        with_tree(&data["tree"], |nodes| {
            for rollback in [false, true] {
                let (rows, current) = tree_items(nodes, data["leafId"].as_str(), rollback);
                assert_eq!(rows.len(), 3530);
                let selected = &rows[current.unwrap()];
                assert_eq!(selected.label, "user: prompt 3529");
                if rollback {
                    assert_eq!(
                        selected.command,
                        serde_json::json!({"type":"navigate_tree","entryId":"3529"})
                    );
                } else {
                    assert_eq!(selected.detail, "current position");
                    assert_eq!(selected.command, Value::Null);
                }
            }
        })
        .unwrap();
    }

    #[test]
    fn a_deep_non_tree_property_still_fails_at_the_transport_boundary() {
        let deep = format!("{}0{}", "[".repeat(150), "]".repeat(150));
        let wire = format!(
            r#"{{"type":"response","command":"session_rpc","data":{{"response":{{"command":"get_tree","data":{{"tree":[],"other":{deep}}}}}}}}}"#
        );
        assert!(
            matches!(decode_line(wire.as_bytes()), Some(Incoming::Malformed{error,..}) if error.contains("recursion limit exceeded"))
        );
    }
}
