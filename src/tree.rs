//! `/tree`: picker rows for the session tree from a `get_tree` response,
//! with the TUI's default filter (no settings entries, no tool-only replies).

use serde_json::{Value, json};

use crate::picker::PickerItem;

/// Entries the TUI's default tree filter hides; their children still show.
const SETTINGS_ENTRIES: [&str; 5] = [
    "label",
    "custom",
    "model_change",
    "thinking_level_change",
    "session_info",
];

/// Rows in depth-first order, with `├─`/`└─` gutters where the tree branches, and the
/// index of the current leaf. The leaf's row has a null command: picking it
/// changes nothing.
pub fn tree_items(tree: &[Value], leaf_id: Option<&str>) -> (Vec<PickerItem>, Option<usize>) {
    let mut items = Vec::new();
    let mut current = None;
    // (node, own gutter, gutter for its descendants); children are pushed in
    // reverse so the first is visited first.
    let mut stack: Vec<(&Value, String, String)> = tree
        .iter()
        .rev()
        .map(|node| (node, String::new(), String::new()))
        .collect();
    while let Some((node, gutter, inner)) = stack.pop() {
        let entry = &node["entry"];
        let id = entry["id"].as_str().unwrap_or_default();
        let is_leaf = leaf_id == Some(id);
        if let Some(text) = entry_text(entry, is_leaf) {
            if is_leaf {
                current = Some(items.len());
            }
            items.push(PickerItem {
                label: format!("{gutter}{text}"),
                detail: if is_leaf {
                    "current position".into()
                } else {
                    String::new()
                },
                command: if is_leaf {
                    Value::Null
                } else {
                    json!({"type": "navigate_tree", "entryId": id})
                },
            });
        }
        let children = node["children"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let branches = children.len() > 1;
        let last = children.len().saturating_sub(1);
        stack.extend(children.iter().enumerate().rev().map(|(ix, child)| {
            let (own, below) = match (branches, ix == last) {
                (false, _) => (inner.clone(), inner.clone()),
                (true, false) => (format!("{inner}├─ "), format!("{inner}│  ")),
                (true, true) => (format!("{inner}└─ "), format!("{inner}   ")),
            };
            (child, own, below)
        }));
    }
    (items, current)
}

/// The `/tree` follow-up choice for `entry_id`, as in the TUI.
pub fn summary_items(entry_id: &str) -> Vec<PickerItem> {
    [("No summary", false), ("Summarize", true)]
        .into_iter()
        .map(|(label, summarize)| PickerItem {
            label: label.into(),
            detail: String::new(),
            command: json!({"type": "navigate_tree", "entryId": entry_id, "summarize": summarize}),
        })
        .collect()
}

/// The row text for an entry, or None when the default filter hides it.
fn entry_text(entry: &Value, is_leaf: bool) -> Option<String> {
    let kind = entry["type"].as_str().unwrap_or_default();
    if SETTINGS_ENTRIES.contains(&kind) {
        return None;
    }
    let text = match kind {
        "message" => message_text(&entry["message"], is_leaf)?,
        "custom_message" => format!(
            "[{}]: {}",
            entry["customType"].as_str().unwrap_or_default(),
            content_text(&entry["content"])
        ),
        "compaction" => format!(
            "[compaction: {}k tokens]: {}",
            (entry["tokensBefore"].as_f64().unwrap_or_default() / 1000.0).round(),
            one_line(entry["summary"].as_str().unwrap_or_default())
        ),
        "branch_summary" => format!(
            "[branch summary]: {}",
            one_line(entry["summary"].as_str().unwrap_or_default())
        ),
        _ => return None,
    };
    Some(text)
}

fn message_text(message: &Value, is_leaf: bool) -> Option<String> {
    let text = content_text(&message["content"]);
    match message["role"].as_str().unwrap_or_default() {
        "user" => Some(format!("user: {text}")),
        "assistant" => {
            let stop = message["stopReason"].as_str().unwrap_or_default();
            if !text.is_empty() {
                Some(format!("assistant: {text}"))
            } else if stop == "aborted" {
                Some("assistant: (aborted)".into())
            } else if let Some(error) = message["errorMessage"].as_str() {
                Some(format!("assistant: {}", one_line(error)))
            } else if is_leaf || !matches!(stop, "stop" | "toolUse") {
                Some("assistant: (no content)".into())
            } else {
                // A reply that only called tools: its tool results show instead.
                None
            }
        }
        "toolResult" => Some(format!(
            "[{}]",
            message["toolName"].as_str().unwrap_or("tool")
        )),
        "bashExecution" => Some(format!(
            "[bash]: {}",
            one_line(message["command"].as_str().unwrap_or_default())
        )),
        role => Some(format!("[{role}]")),
    }
}

/// The text parts of a message content (a string or a list of parts), on one line.
fn content_text(content: &Value) -> String {
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect(),
        _ => String::new(),
    };
    one_line(&text)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(entry: Value, children: Vec<Value>) -> Value {
        json!({"entry": entry, "children": children})
    }

    fn message(id: &str, role: &str, content: Value) -> Value {
        json!({"type": "message", "id": id, "message": {"role": role, "content": content, "stopReason": "toolUse"}})
    }

    #[test]
    fn tree_rows_follow_branches_hide_settings_and_tool_only_replies_and_mark_the_leaf() {
        let tool_only = message(
            "a1",
            "assistant",
            json!([{"type": "toolCall", "name": "bash"}]),
        );
        let tool_result = json!({"type": "message", "id": "t1",
            "message": {"role": "toolResult", "toolName": "bash", "content": []}});
        let tree = [node(
            message("u1", "user", json!("fix the\nbug")),
            vec![node(
                json!({"type": "model_change", "id": "m1", "modelId": "x"}),
                vec![node(
                    tool_only,
                    vec![node(
                        tool_result,
                        vec![
                            node(
                                message(
                                    "a2",
                                    "assistant",
                                    json!([{"type": "text", "text": "Fixed."}]),
                                ),
                                vec![],
                            ),
                            node(
                                json!({"type": "branch_summary", "id": "b1", "summary": "Tried X"}),
                                vec![node(
                                    message(
                                        "u2",
                                        "user",
                                        json!([{"type": "text", "text": "retry"}]),
                                    ),
                                    vec![],
                                )],
                            ),
                        ],
                    )],
                )],
            )],
        )];
        let (items, current) = tree_items(&tree, Some("u2"));
        let labels: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "user: fix the bug",
                "[bash]",
                "├─ assistant: Fixed.",
                "└─ [branch summary]: Tried X",
                "   user: retry",
            ]
        );
        assert_eq!(current, Some(4));
        assert_eq!(items[4].command, Value::Null);
        assert_eq!(
            items[2].command,
            json!({"type": "navigate_tree", "entryId": "a2"})
        );
    }
}
