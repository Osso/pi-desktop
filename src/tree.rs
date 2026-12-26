//! `/tree`: picker rows for the session tree from a `get_tree` response,
//! with the TUI's default filter (no settings entries, no tool-only replies).

use std::collections::HashMap;

use ring::digest::{SHA256, digest};
use serde_json::{Value, json};

use crate::picker::PickerItem;
use crate::transcript::tool_summary;

/// Message RPCs omit the session entry ID. Keep a compact fingerprint of the
/// original content (including images), not a second copy of the attachments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptKey {
    timestamp: u64,
    content: [u8; 32],
}

impl PromptKey {
    pub fn from_message(message: &Value) -> Option<Self> {
        let timestamp = message["timestamp"].as_u64()?;
        let content = message["content"].to_string();
        Some(Self {
            timestamp,
            content: digest(&SHA256, content.as_bytes())
                .as_ref()
                .try_into()
                .expect("SHA-256 is 32 bytes"),
        })
    }

    pub fn sent_at(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        chrono::DateTime::from_timestamp_millis(i64::try_from(self.timestamp).ok()?)
    }

    fn matches(&self, entry: &Value) -> bool {
        let message = &entry["message"];
        entry["type"] == "message"
            && message["role"] == "user"
            && message["inputSource"] != "extension"
            && message["timestamp"].as_u64() == Some(self.timestamp)
            && Self::from_message(message).as_ref() == Some(self)
    }
}

/// Never guess between identical records, or select an entry on an old branch.
pub fn prompt_entry(tree: &[Value], leaf: Option<&str>, key: &PromptKey) -> Option<String> {
    let path = leaf_path(tree, leaf);
    let mut pending: Vec<_> = tree.iter().collect();
    let mut found = None;
    while let Some(node) = pending.pop() {
        let entry = &node["entry"];
        let id = entry["id"].as_str()?;
        if !path.contains(id) {
            continue;
        }
        if key.matches(entry) {
            if found.is_some() {
                return None;
            }
            found = Some(id.to_owned());
        }
        if let Some(children) = node["children"].as_array() {
            pending.extend(children);
        }
    }
    found
}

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
/// index of the current leaf. A compaction can be edited even at the leaf;
/// other leaf rows have a null command. `user_only` (the TUI's double Esc) keeps the user
/// messages and compactions, and selects the last one before the leaf.
pub fn tree_items(
    tree: &[Value],
    leaf_id: Option<&str>,
    user_only: bool,
) -> (Vec<PickerItem>, Option<usize>) {
    let mut items = Vec::new();
    let mut current = None;
    let rollback_path = user_only.then(|| leaf_path(tree, leaf_id));
    // An assistant entry is visited before its tool results, which are its descendants.
    let mut calls = ToolCalls::new();
    for (entry, gutter) in entries_with_gutters(tree) {
        let id = entry["id"].as_str().unwrap_or_default();
        let is_leaf = !user_only && leaf_id == Some(id);
        if !user_only {
            record_tool_calls(&mut calls, entry);
        } else if !is_rollback_entry(entry) {
            continue;
        }
        let Some(text) = entry_text(entry, is_leaf, &calls) else {
            continue;
        };
        if is_leaf || rollback_path.as_ref().is_some_and(|path| path.contains(id)) {
            current = Some(items.len());
        }
        let (detail, command) = if entry["type"] == "compaction" {
            (
                "Edit summary",
                json!({"type":"edit_compaction_summary", "entryId":id,
                "summary":entry["summary"], "materialize":!entry["providerNative"].is_null()}),
            )
        } else if is_leaf {
            ("current position", Value::Null)
        } else {
            ("", json!({"type": "navigate_tree", "entryId": id}))
        };
        items.push(PickerItem {
            label: format!("{gutter}{text}"),
            detail: detail.into(),
            command,
        });
    }
    (items, current)
}

fn is_rollback_entry(entry: &Value) -> bool {
    entry["type"] == "compaction"
        || (entry["type"] == "message" && entry["message"]["role"] == "user")
}

/// Visit entries in display order. Push siblings in reverse so the first is popped first.
fn entries_with_gutters(tree: &[Value]) -> impl Iterator<Item = (&Value, String)> {
    let mut stack: Vec<_> = tree
        .iter()
        .rev()
        .map(|node| (node, String::new(), String::new()))
        .collect();
    std::iter::from_fn(move || {
        let (node, gutter, inner) = stack.pop()?;
        let children = node["children"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        match children {
            [] => {}
            [child] => stack.push((child, inner.clone(), inner)),
            [earlier @ .., last] => {
                stack.push((last, format!("{inner}└─ "), format!("{inner}   ")));
                stack.extend(
                    earlier
                        .iter()
                        .rev()
                        .map(|child| (child, format!("{inner}├─ "), format!("{inner}│  "))),
                );
            }
        }
        Some((&node["entry"], gutter))
    })
}

/// The full tree uses the original tool calls to label their result rows.
fn record_tool_calls<'a>(calls: &mut ToolCalls<'a>, entry: &'a Value) {
    let Some(parts) = entry["message"]["content"].as_array() else {
        return;
    };
    for part in parts {
        if part["type"] == "toolCall"
            && let Some(id) = part["id"].as_str()
        {
            calls.insert(id, part);
        }
    }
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
    let navigate = |summarize: bool| json!({"type": "navigate_tree", "entryId": entry_id, "summarize": summarize});
    let mut custom = navigate(true);
    custom["customInstructions"] = json!("");
    vec![
        item("No summary", navigate(false)),
        item("Summarize", navigate(true)),
        item("Summarize with custom prompt", custom),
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
    match message["role"].as_str().unwrap_or_default() {
        "user" => Some(format!("user: {}", content_text(&message["content"]))),
        "assistant" => {
            assistant_reply_text(message, is_leaf).map(|text| format!("assistant: {text}"))
        }
        "toolResult" => Some(tool_result_label(message, calls)),
        "bashExecution" => Some(format!(
            "[bash]: {}",
            one_line(message["command"].as_str().unwrap_or_default())
        )),
        role => Some(format!("[{role}]")),
    }
}

fn tool_result_label(message: &Value, calls: &ToolCalls) -> String {
    let call = message["toolCallId"].as_str().and_then(|id| calls.get(id));
    let Some(call) = call else {
        return format!("[{}]", message["toolName"].as_str().unwrap_or("tool"));
    };
    let name = call["name"].as_str().unwrap_or("tool");
    let summary = tool_summary(name, &call["arguments"]);
    format!("[{name}: {}]", one_line(&summary))
}

fn assistant_reply_text(message: &Value, is_leaf: bool) -> Option<String> {
    let text = content_text(&message["content"]);
    if !text.is_empty() {
        return Some(text);
    }
    match message["stopReason"].as_str().unwrap_or_default() {
        "" | "stop" | "toolUse" if !is_leaf => None,
        "aborted" => Some("(aborted)".into()),
        _ => Some(
            message["errorMessage"]
                .as_str()
                .map(one_line)
                .unwrap_or_else(|| "(no content)".into()),
        ),
    }
}

/// The text parts of a message content (a string or a list of parts), on one line.
fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => one_line(text),
        Value::Array(parts) => {
            let text: String = parts
                .iter()
                .filter_map(crate::narration::assistant_block_text)
                .collect();
            one_line(&text)
        }
        _ => String::new(),
    }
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
    fn empty_reply_rows_distinguish_failures_from_the_current_position() {
        let reply = |id, reason, content| {
            node(
                json!({"type":"message", "id": id, "message": {
                    "role": "assistant", "stopReason": reason, "content": content,
                    "errorMessage": "request\nfailed"
                }}),
                vec![],
            )
        };
        let tree = [
            reply("hidden", "stop", ""),
            reply("failed", "error", ""),
            reply("cancelled", "aborted", ""),
            reply("partial", "aborted", "partial reply"),
            node(message("leaf", "assistant", json!([])), vec![]),
        ];
        let (rows, current) = tree_items(&tree, Some("leaf"), false);
        let labels: Vec<_> = rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "assistant: request failed",
                "assistant: (aborted)",
                "assistant: partial reply",
                "assistant: (no content)"
            ]
        );
        assert_eq!(current, Some(3));
    }

    #[test]
    fn tree_labels_join_public_blocks_before_collapsing_whitespace() {
        let parts = json!([
            {"type": "text", "text": "Ré"},
            {"type": "thinking", "thinking": "private"},
            {"type": "text", "text": "sumé\n"},
            {"type": "image", "data": "ignored"},
            {"type": "thinking", "thinkingSignature": crate::narration::test_signature("narration"), "thinking": "\u{2003}ready"}
        ]);
        for content in [json!("Résumé\n\u{2003}ready"), parts] {
            let tree = [node(message("reply", "assistant", content), vec![])];
            let (rows, _) = tree_items(&tree, Some("reply"), false);
            assert_eq!(rows[0].label, "assistant: Résumé ready");
        }
    }

    #[test]
    fn prompt_time_uses_recorded_milliseconds_only() {
        let sent_at =
            |message: Value| PromptKey::from_message(&message).and_then(|key| key.sent_at());
        let time = sent_at(json!({"timestamp": 1_700_000_000_123u64, "content": "hello"})).unwrap();
        assert_eq!(time.to_rfc3339(), "2023-11-14T22:13:20.123+00:00");
        assert_eq!(sent_at(json!({"content": "undated"})), None);
        assert_eq!(
            sent_at(json!({"timestamp": u64::MAX, "content": "invalid"})),
            None
        );
    }

    #[test]
    fn image_prompt_rollback_matches_the_attachment_and_ignores_extension_echoes() {
        let prompt = |id: &str, image: &str| {
            json!({"type": "message", "id": id, "message": {
                "role": "user", "timestamp": 100, "content": [
                    {"type": "text", "text": "Compare this image"},
                    {"type": "image", "mimeType": "image/png", "data": image}
                ]
            }})
        };
        let clicked = prompt("clicked", "AQID");
        let key = PromptKey::from_message(&clicked["message"]).unwrap();
        let mut echo = prompt("echo", "AQID");
        echo["message"]["inputSource"] = json!("extension");
        let other = prompt("other-image", "BAUG");
        let tree = [node(clicked, vec![node(other, vec![node(echo, vec![])])])];
        assert_eq!(
            prompt_entry(&tree, Some("echo"), &key).as_deref(),
            Some("clicked")
        );

        let duplicate = node(prompt("duplicate", "AQID"), tree.into());
        assert_eq!(prompt_entry(&[duplicate], Some("echo"), &key), None);
    }

    #[test]
    fn clicked_prompt_uses_active_branch_timestamp_and_content_and_rejects_ambiguity() {
        let prompt = |id: &str, at: u64, text: &str| json!({"type":"message","id":id,"message":{"role":"user","timestamp":at,"content":text}});
        let first = prompt("first", 100, "again");
        let key = PromptKey::from_message(&first["message"]).unwrap();
        let tree = [node(
            first,
            vec![
                node(prompt("abandoned", 100, "again"), vec![]),
                node(
                    prompt("later", 101, "again"),
                    vec![node(prompt("leaf", 100, "other"), vec![])],
                ),
            ],
        )];
        assert_eq!(
            prompt_entry(&tree, Some("leaf"), &key).as_deref(),
            Some("first")
        );
        assert_eq!(prompt_entry(&tree, Some("abandoned"), &key), None);
        assert_eq!(prompt_entry(&tree, Some("unknown"), &key), None);
    }

    #[test]
    fn nested_branches_keep_the_outer_guide_until_the_last_sibling() {
        let prompt = |id: &str, children| node(message(id, "user", json!(id)), children);
        let tree = [prompt(
            "root",
            vec![
                prompt("first", vec![prompt("a", vec![]), prompt("b", vec![])]),
                prompt("last", vec![prompt("c", vec![])]),
            ],
        )];
        let (rows, current) = tree_items(&tree, Some("b"), false);
        let labels: Vec<_> = rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "user: root",
                "├─ user: first",
                "│  ├─ user: a",
                "│  └─ user: b",
                "└─ user: last",
                "   user: c"
            ]
        );
        assert_eq!(current, Some(3));
    }

    #[test]
    fn rollback_selects_the_compaction_before_a_hidden_assistant_leaf() {
        let tree = [node(
            message("prompt", "user", json!("build")),
            vec![node(
                json!({"type":"compaction", "id":"compact", "tokensBefore":2000, "summary":"Earlier work"}),
                vec![node(
                    message("reply", "assistant", json!("build output\n".repeat(8192))),
                    vec![],
                )],
            )],
        )];
        let (rows, selected) = tree_items(&tree, Some("reply"), true);
        assert_eq!(
            rows.iter()
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>(),
            ["user: build", "[compaction: 2k tokens]: Earlier work"]
        );
        assert_eq!(
            rows[selected.unwrap()].command,
            json!({"type":"edit_compaction_summary", "entryId":"compact", "summary":"Earlier work", "materialize":false})
        );
    }

    #[test]
    fn a_tool_result_without_its_call_shows_its_name_not_its_output() {
        let result = json!({"type":"message", "id":"r1", "message": {
            "role":"toolResult", "toolCallId":"absent", "toolName":"read",
            "content":[{"type":"text", "text":"File contents"}]
        }});
        let (rows, current) = tree_items(&[node(result, vec![])], Some("r1"), false);
        assert_eq!(current, Some(0));
        assert_eq!(rows[0].label, "[read]");
    }

    #[test]
    fn tree_rows_follow_branches_hide_settings_and_tool_only_replies_and_mark_the_leaf() {
        let tool_only = message(
            "a1",
            "assistant",
            json!([{"type": "toolCall", "id": "c1", "name": "bash", "arguments": {"command": "cargo\n test"}}]),
        );
        let tool_result = json!({"type": "message", "id": "t1",
            "message": {"role": "toolResult", "toolCallId": "c1", "toolName": "bash", "content": [{"type": "text", "text": "build output\n".repeat(8192)}]}});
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
        assert_eq!(
            items[1].command,
            json!({"type": "navigate_tree", "entryId": "t1"})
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
