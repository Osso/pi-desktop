use super::*;
use serde_json::json;

mod dialogs;
mod mailbox;
mod messages;
mod notices_and_summaries;
mod supervisor;
mod tools;

fn feed(transcript: &mut Transcript, lines: &[Value]) -> Vec<Splice> {
    lines
        .iter()
        .flat_map(|line| transcript.apply(line))
        .collect()
}

fn assistant(content: Value) -> Value {
    json!({"role": "assistant", "content": content})
}

fn tool_rows(t: &Transcript) -> Vec<&ToolRow> {
    t.rows()
        .iter()
        .filter_map(|row| match row {
            Row::Tool(tool) => Some(&**tool),
            _ => None,
        })
        .collect()
}

/// Unix milliseconds of an RFC 3339 time.
fn chrono_ms(at: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(at)
        .unwrap()
        .timestamp_millis()
}
