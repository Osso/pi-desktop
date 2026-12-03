//! Displayed pi custom messages (`role: "custom"`, `display: true`) as a
//! labelled card: a readable label from the `customType`, a one-line summary,
//! and the rest of the text, shown when the card is expanded.

use serde_json::Value;

const INSTRUCTION_OPEN: &str = "<supervisor-instruction>";
const INSTRUCTION_CLOSE: &str = "</supervisor-instruction>";

#[derive(Clone, Debug, PartialEq)]
pub struct CustomMessage {
    pub label: String,
    pub summary: String,
    pub body: String,
}

/// The card for a custom message of type `custom_type` with text `text`.
pub fn custom_message(custom_type: &str, text: &str) -> CustomMessage {
    let text = text.trim();
    let text = match custom_type {
        "supervisor" => strip_instruction_wrapper(text).trim(),
        _ => text,
    };
    let label = label(custom_type);
    let text = strip_repeated_label(text, &label);
    let request = match custom_type {
        "supervisor_request" => supervisor_request(text),
        _ => None,
    };
    let (summary, body) = request.unwrap_or_else(|| {
        let (summary, body) = text.split_once('\n').unwrap_or((text, ""));
        (summary.trim().to_owned(), body.trim().to_owned())
    });
    CustomMessage {
        label,
        summary,
        body,
    }
}

/// `supervisor_request` → "Supervisor request", `loop` → "Loop".
fn label(custom_type: &str) -> String {
    let words = custom_type.replace(['_', '-'], " ");
    let mut chars = words.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Message".to_owned(),
    }
}

/// The goal extension wraps Supervisor instructions in
/// `<supervisor-instruction>` tags for the model; the reader needs the text only.
fn strip_instruction_wrapper(text: &str) -> &str {
    text.strip_prefix(INSTRUCTION_OPEN)
        .and_then(|body| body.strip_suffix(INSTRUCTION_CLOSE))
        .unwrap_or(text)
}

/// A leading `[Supervisor request]` repeats the card's label.
fn strip_repeated_label<'a>(text: &'a str, label: &str) -> &'a str {
    match text
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("] "))
    {
        Some((tag, rest)) if tag.eq_ignore_ascii_case(label) => rest.trim_start(),
        _ => text,
    }
}

/// A Supervisor request: instructions for the model, then `Request:` and a
/// JSON object. The summary is its kind and objective; the body, the request.
fn supervisor_request(text: &str) -> Option<(String, String)> {
    let (_, json) = text
        .split_once("\nRequest:\n")
        .or_else(|| text.split_once("\nRequest:\r\n"))?;
    let request: Value = serde_json::from_str(json.trim()).ok()?;
    let kind = request["kind"].as_str()?.replace('_', " ");
    let summary = match request["payload"]["objective"].as_str() {
        Some(objective) if objective.contains(['\r', '\n']) => {
            let lines: Vec<_> = objective
                .split(['\r', '\n'])
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect();
            format!("{kind} · {}", lines.join(" "))
        }
        Some(objective) => format!("{kind} · {objective}"),
        None => kind,
    };
    let body = serde_json::to_string_pretty(&request).ok()?;
    Some((summary, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_supervisor_request_shows_its_kind_and_objective_with_the_request_below() {
        let request =
            serde_json::json!({"kind": "goal_idle_review", "payload": {"objective": "Improve GC"}});
        for newline in ["\n", "\r\n"] {
            let text =
                format!("[Supervisor request] Review the goal.{newline}Request:{newline}{request}");
            let message = custom_message("supervisor_request", &text);
            assert_eq!(message.label, "Supervisor request");
            assert_eq!(message.summary, "goal idle review · Improve GC");
            assert_eq!(
                serde_json::from_str::<Value>(&message.body).unwrap(),
                request
            );
        }
    }

    #[test]
    fn a_multiline_objective_stays_intact_in_the_body_but_fits_one_summary_line() {
        let objective = "Review the build.\r\n\n  Check the test output.";
        let request = serde_json::json!({"kind":"goal_review", "payload":{"objective":objective}});
        let card = custom_message(
            "supervisor_request",
            &format!("Review requested.\nRequest:\n{request}"),
        );
        assert_eq!(
            card.summary,
            "goal review · Review the build. Check the test output."
        );
        assert_eq!(serde_json::from_str::<Value>(&card.body).unwrap(), request);
    }

    #[test]
    fn a_loop_quoting_a_request_keeps_its_own_summary_and_body() {
        let body =
            "Request:\n{\"kind\":\"goal_idle_review\",\"payload\":{\"objective\":\"Review CI\"}}";
        let message = custom_message("loop", &format!("Check the example below.\n{body}"));
        assert_eq!(message.summary, "Check the example below.");
        assert_eq!(message.body, body);
    }

    #[test]
    fn supervisor_instructions_lose_their_tags() {
        let message = custom_message(
            "supervisor",
            "<supervisor-instruction>\nContinue working.\nAsk with ask_questions.\n</supervisor-instruction>",
        );
        assert_eq!(
            message,
            CustomMessage {
                label: "Supervisor".into(),
                summary: "Continue working.".into(),
                body: "Ask with ask_questions.".into(),
            }
        );
    }

    #[test]
    fn whitespace_outside_a_supervisor_wrapper_does_not_become_card_content() {
        let text = "\r\n  <supervisor-instruction>\r\nCheck the build.\r\nKeep the log.\r\n</supervisor-instruction>\r\n";
        let message = custom_message("supervisor", text);
        assert_eq!(message.summary, "Check the build.");
        assert_eq!(message.body, "Keep the log.");
    }

    #[test]
    fn literal_instruction_tags_survive_inside_and_outside_supervisor_messages() {
        let example = "<supervisor-instruction>example</supervisor-instruction>";
        let wrapped =
            format!("{INSTRUCTION_OPEN}\nCopy this example:\n{example}\n{INSTRUCTION_CLOSE}");
        let supervisor = custom_message("supervisor", &wrapped);
        assert_eq!(supervisor.summary, "Copy this example:");
        assert_eq!(supervisor.body, example);
        assert_eq!(custom_message("loop", example).summary, example);
        assert_eq!(
            custom_message("supervisor", INSTRUCTION_OPEN).summary,
            INSTRUCTION_OPEN
        );
    }

    #[test]
    fn only_a_repeated_card_label_is_removed_from_the_summary() {
        for (text, expected) in [
            ("[Loop] check CI", "check CI"),
            ("[FAILED] check CI", "[FAILED] check CI"),
            ("[x] checked CI", "[x] checked CI"),
        ] {
            let message = custom_message("loop", text);
            assert_eq!(message.label, "Loop");
            assert_eq!(message.summary, expected);
        }
    }

    #[test]
    fn other_types_get_a_readable_label() {
        let message = custom_message("supervisor_restriction_recovery", "Retry the turn.");
        assert_eq!(message.label, "Supervisor restriction recovery");
        assert_eq!(message.summary, "Retry the turn.");
        assert_eq!(message.body, "");
        assert_eq!(custom_message("loop", "check CI").label, "Loop");
    }
}
