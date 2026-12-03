//! Mailbox sender headers and runtime status text for transcript rows.

use serde_json::Value;

use super::str_field;

/// Split at the blank line and `Message:` header without changing line endings in the body.
fn split_mailbox_message(text: &str) -> Option<(&str, &str)> {
    for (offset, marker) in text.match_indices("\nMessage:") {
        let before = &text[..offset];
        let before = before.strip_suffix('\r').unwrap_or(before);
        let after = &text[offset + marker.len()..];
        let after = after.strip_prefix('\r').unwrap_or(after);
        if let Some(header) = before.strip_suffix('\n')
            && let Some(body) = after.strip_prefix('\n')
        {
            return Some((header.trim_end_matches('\r'), body));
        }
    }
    None
}

/// A mailbox message whose body is a JSON runtime event, as one readable line.
pub(super) fn mailbox_event_line(body: &str) -> Option<String> {
    let event: Value = serde_json::from_str(body.trim()).ok()?;
    let required = |key: &str| event[key].as_str().filter(|text| !text.trim().is_empty());
    let short = |id: &str| id.get(..8).unwrap_or(id).to_owned();
    match str_field(&event, "type") {
        "multi_agent_terminal" => {
            let agent = short(required("agentId")?);
            Some(match required("eventKind")? {
                "detached_job_completed" => format!("Background job {agent} finished"),
                "detached_job_failed" => format!("Background job {agent} failed"),
                kind => format!("Agent {agent}: {}", kind.replace('_', " ")),
            })
        }
        "supervisor_response" => {
            let answered = event["response"]["answeredBy"]
                .as_str()
                .or(event["answeredBy"].as_str())
                .unwrap_or("Supervisor");
            Some(format!(
                "{} answered {} {}",
                answered,
                required("requestKind")?.replace('_', " "),
                short(required("requestId")?)
            ))
        }
        _ => None,
    }
}

/// Parse an extension mailbox envelope and retain its sender metadata in the transcript.
pub(super) fn parse_mailbox_message(text: &str) -> Option<(String, &str)> {
    let (header, body) = split_mailbox_message(text)?;
    let mut lines = header.lines();
    if lines.next()? != "From:" {
        return None;
    }
    let mut agent = None;
    let mut host = None;
    let mut session = None;
    for line in lines {
        if let Some(value) = line.strip_prefix("- agent: ") {
            agent = Some(value.trim());
        } else if let Some(value) = line.strip_prefix("- host: ") {
            host = Some(value.split(" (reply with").next()?.trim());
        } else {
            let value = line.strip_prefix("- session: ")?;
            session = Some(value.trim());
        }
    }
    let mut sender = agent.filter(|name| !name.is_empty())?.to_owned();
    if let Some(host) = host {
        sender.push_str(&format!(" @ {host}"));
    }
    if let Some(session) = session {
        sender.push_str(&format!(" / {session}"));
    }
    Some((sender, body))
}
