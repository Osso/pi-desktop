//! `/tree`: picker rows for the session tree from a `get_tree` response,
//! with the TUI's default filter (no settings entries, no tool-only replies).

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::picker::PickerItem;
use crate::transcript::tool_summary;

/// Tool calls by id, for labelling their results.
type ToolCalls<'a> = HashMap<&'a str, &'a Value>;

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
/// changes nothing. `user_only` (the TUI's double Esc) keeps the user
/// messages and compactions, and selects the last one before the leaf.
pub fn tree_items(
    tree: &[Value],
    leaf_id: Option<&str>,
    user_only: bool,
) -> (Vec<PickerItem>, Option<usize>) {
    let mut items = Vec::new();
    let mut current = None;
    let on_path = leaf_path(tree, leaf_id);
    // An assistant entry is visited before its tool results, which are its descendants.
    let mut calls = ToolCalls::new();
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
        let parts = entry["message"]["content"].as_array().map(Vec::as_slice);
        for part in parts.unwrap_or_default() {
            if part["type"] == "toolCall"
                && let Some(call_id) = part["id"].as_str()
            {
                calls.insert(call_id, part);
            }
        }
        let shown = !user_only
            || entry["type"] == "compaction"
            || (entry["type"] == "message" && entry["message"]["role"] == "user");
        if user_only && shown && on_path.contains(id) {
            current = Some(items.len());
        }
        let is_leaf = is_leaf && !user_only;
        if let Some(text) = entry_text(entry, is_leaf, &calls).filter(|_| shown) {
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

/// Ids of the leaf and its ancestors.
fn leaf_path<'a>(tree: &'a [Value], leaf_id: Option<&str>) -> std::collections::HashSet<&'a str> {
    let mut parents: HashMap<&str, Option<&str>> = HashMap::new();
    let mut stack: Vec<(&Value, Option<&str>)> = tree.iter().map(|node| (node, None)).collect();
    while let Some((node, parent)) = stack.pop() {
        let id = node["entry"]["id"].as_str().unwrap_or_default();
        parents.insert(id, parent);
        let children = node["children"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        stack.extend(children.iter().map(|child| (child, Some(id))));
    }
    let mut path = std::collections::HashSet::new();
    let mut next = leaf_id.and_then(|leaf| parents.get_key_value(leaf).map(|(id, _)| *id));
    while let Some(id) = next {
        path.insert(id);
        next = parents.get(id).copied().flatten();
    }
    path
}

/// The `/tree` follow-up choice for `entry_id`, as in the TUI. The custom
/// prompt entry's `customInstructions` is filled in by a further step.
pub fn summary_items(entry_id: &str) -> Vec<PickerItem> {
    let item = |label: &str, command: Value| PickerItem {
        label: label.into(),
        detail: String::new(),
        command,
    };
    let navigate = json!({"type": "navigate_tree", "entryId": entry_id});
    let with = |key: &str, value: Value| {
        let mut command = navigate.clone();
        command[key] = value;
        command
    };
    vec![
        item("No summary", with("summarize", json!(false))),
        item("Summarize", with("summarize", json!(true))),
        item(
            "Summarize with custom prompt",
            json!({"type": "navigate_tree", "entryId": entry_id, "summarize": true, "customInstructions": ""}),
        ),
    ]
}

/// The row text for an entry, or None when the default filter hides it.
fn entry_text(entry: &Value, is_leaf: bool, calls: &ToolCalls) -> Option<String> {
    let kind = entry["type"].as_str().unwrap_or_default();
    if SETTINGS_ENTRIES.contains(&kind) {
        return None;
    }
    let text = match kind {
        "message" => message_text(&entry["message"], is_leaf, calls)?,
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

fn message_text(message: &Value, is_leaf: bool, calls: &ToolCalls) -> Option<String> {
    let text = content_text(&message["content"]);
    match message["role"].as_str().unwrap_or_default() {
        "user" => Some(format!("user: {text}")),
        "assistant" => {
            let stop = message["stopReason"].as_str().unwrap_or_default();
            let failed = !matches!(stop, "" | "stop" | "toolUse");
            if text.is_empty() && !failed && !is_leaf {
                // A reply that only called tools: its tool results show instead.
                return None;
            }
            let shown = if !text.is_empty() {
                text
            } else if stop == "aborted" {
                "(aborted)".into()
            } else if let Some(error) = message["errorMessage"].as_str() {
                one_line(error)
            } else {
                "(no content)".into()
            };
            Some(format!("assistant: {shown}"))
        }
        "toolResult" => {
            let call = message["toolCallId"].as_str().and_then(|id| calls.get(id));
            Some(match call {
                Some(call) => {
                    let name = call["name"].as_str().unwrap_or("tool");
                    format!(
                        "[{name}: {}]",
                        one_line(&tool_summary(name, &call["arguments"]))
                    )
                }
                None => format!("[{}]", message["toolName"].as_str().unwrap_or("tool")),
            })
        }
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
            .filter_map(crate::narration::assistant_block_text)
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
            json!([{"type": "toolCall", "id": "c1", "name": "bash", "arguments": {"command": "cargo\n test"}}]),
        );
        let tool_result = json!({"type": "message", "id": "t1",
            "message": {"role": "toolResult", "toolCallId": "c1", "toolName": "bash", "content": []}});
        // No stopReason and no text: hidden, as in the TUI.
        let empty =
            json!({"type": "message", "id": "e1", "message": {"role": "assistant", "content": []}});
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
                                    empty,
                                    vec![node(
                                        message(
                                            "u2",
                                            "user",
                                            json!([{"type": "text", "text": "retry"}]),
                                        ),
                                        vec![],
                                    )],
                                )],
                            ),
                        ],
                    )],
                )],
            )],
        )];
        let (items, current) = tree_items(&tree, Some("u2"), false);
        let labels: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "user: fix the bug",
                "[bash: cargo test]",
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

        // Double Esc: only the user messages; the leaf a2 is under u1.
        let (items, current) = tree_items(&tree, Some("a2"), true);
        let labels: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["user: fix the bug", "   user: retry"]);
        assert_eq!(current, Some(0));
        assert_eq!(
            items[0].command,
            json!({"type": "navigate_tree", "entryId": "u1"})
        );
    }
}
