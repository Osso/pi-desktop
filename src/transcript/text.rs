//! Text the transcript derives from messages: content blocks, mailbox
//! envelopes, compaction and retry notices, and one-line tool summaries.

use super::*;

pub(super) fn retry_start_notice(event: &Value) -> String {
    let delay_ms = event["delayMs"].as_f64().unwrap_or_default().max(0.0);
    let seconds = delay_ms / 1000.0;
    let error = str_field(event, "errorMessage");
    format!(
        "Retry {}/{} in {seconds}s: {error}",
        event["attempt"], event["maxAttempts"]
    )
}

/// `value[key]` as a string; empty when it is not one.
pub(crate) fn str_field<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// Split at the first blank line followed by a `Message:` line. Leave the body untouched.
pub(super) fn split_mailbox_message(text: &str) -> Option<(&str, &str)> {
    text.match_indices("\nMessage:")
        .find_map(|(offset, marker)| {
            let before = &text[..offset];
            let header = before
                .strip_suffix('\r')
                .unwrap_or(before)
                .strip_suffix('\n')?;
            let after = &text[offset + marker.len()..];
            let body = after
                .strip_prefix("\r\n")
                .or_else(|| after.strip_prefix('\n'))?;
            Some((header.trim_end_matches('\r'), body))
        })
}

/// A mailbox message whose body is a JSON runtime event, as one readable line.
pub(super) fn mailbox_event_line(body: &str) -> Option<String> {
    let event: Value = serde_json::from_str(body.trim()).ok()?;
    let required = |key: &str| event[key].as_str().filter(|s| !s.trim().is_empty());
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

/// The text blocks of a user message's `content`; its images are rows of their own.
pub(crate) fn text_blocks(content: &Value) -> String {
    join_content_blocks(content, None)
}

/// The images of a message `content` (`{type: "image", data: <base64>, mimeType}`);
/// one that does not decode is left out with a log line.
pub(super) fn content_images(
    content: &Value,
) -> impl Iterator<Item = std::sync::Arc<gpui_kit::Image>> + '_ {
    use base64::Engine as _;
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    blocks
        .iter()
        .filter(|b| b["type"] == "image")
        .filter_map(|block| {
            let mime = str_field(block, "mimeType");
            let Some(format) = gpui_kit::ImageFormat::from_mime_type(mime) else {
                log::warn!("message image: unsupported type {mime:?}");
                return None;
            };
            match base64::engine::general_purpose::STANDARD.decode(str_field(block, "data")) {
                Ok(bytes) => Some(std::sync::Arc::new(gpui_kit::Image::from_bytes(
                    format, bytes,
                ))),
                Err(err) => {
                    log::warn!("message image: {err}");
                    None
                }
            }
        })
}

/// Text of a message `content`: a string or an array of content blocks.
pub fn content_text(content: &Value) -> String {
    join_content_blocks(content, Some("[image]"))
}

pub(super) fn join_content_blocks(content: &Value, image_placeholder: Option<&str>) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    blocks
        .iter()
        .filter_map(|block| match str_field(block, "type") {
            "text" => Some(str_field(block, "text")),
            "image" => image_placeholder,
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) const SUMMARY_MAX_CHARS: usize = 200;

/// Arguments that say what a call does, most telling first; a tool
/// without one of them is summarized by its first string argument.
const SUMMARY_KEYS: &[&str] = &[
    "command",
    "code",
    "path",
    "pattern",
    "query",
    "url",
    "objective",
    "action",
    "name",
];

/// The TUI's collapsed compaction line: "Compacted from 9.0k to 1.2k tokens;
/// kept 800 tokens in 3.4s".
pub(super) fn compaction_line(message: &Value) -> String {
    let tokens = |key: &str| message[key].as_u64().map(token_count);
    let before = tokens("tokensBefore").unwrap_or_else(|| "?".into());
    let mut line = match tokens("tokensAfter") {
        Some(after) => format!("Compacted from {before} to {after} tokens"),
        None => format!("Compacted from {before} tokens"),
    };
    if let Some(kept) = tokens("keptFromPreviousContextTokens") {
        line.push_str(&format!("; kept {kept} tokens"));
    }
    if let Some(remote) = tokens("compactedResultTokens") {
        line.push_str(&format!("; remote result {remote} tokens"));
    }
    match message["durationMs"].as_u64() {
        Some(ms) if ms < 1000 => line.push_str(&format!(" in {ms}ms")),
        Some(ms) => line.push_str(&format!(" in {:.1}s", ms as f64 / 1000.)),
        None => {}
    }
    line
}

/// `formatTokenCount`: under 1000 as is, else thousands with one decimal.
pub(super) fn token_count(tokens: u64) -> String {
    match tokens < 1000 {
        true => tokens.to_string(),
        false => format!("{:.1}k", tokens as f64 / 1000.),
    }
}

/// One line for the card header: the main argument, whitespace collapsed.
pub(crate) fn tool_summary(name: &str, args: &Value) -> String {
    let key = match name {
        "bash" => Some("command"),
        "read" | "write" | "edit" | "ls" => Some("path"),
        "grep" | "find" => Some("pattern"),
        _ => SUMMARY_KEYS
            .iter()
            .copied()
            .find(|key| args[*key].is_string()),
    };
    let main = key
        .and_then(|key| args[key].as_str())
        .or_else(|| args.as_object()?.values().find_map(Value::as_str));
    if let Some(value) = main {
        return collapsed_summary(value);
    }
    if let Some(questions) = args["questions"].as_array() {
        let prompts = questions
            .iter()
            .filter_map(|question| question["question"].as_str());
        return joined_summary(prompts, " · ");
    }
    clipped_summary(args.to_string().chars())
}

/// Collapse whitespace without scanning to the end of a word that the header clips.
pub(super) fn collapsed_summary(value: &str) -> String {
    let mut chars = value.trim_start().chars().peekable();
    clipped_summary(std::iter::from_fn(|| {
        let ch = chars.next()?;
        if !ch.is_whitespace() {
            return Some(ch);
        }
        while chars.next_if(|ch| ch.is_whitespace()).is_some() {}
        chars.peek().map(|_| ' ')
    }))
}

/// Join only as much text as the header can display.
pub(super) fn joined_summary<'a>(
    parts: impl Iterator<Item = &'a str>,
    separator: &'a str,
) -> String {
    let chars = parts.enumerate().flat_map(|(index, part)| {
        let prefix = if index == 0 { "" } else { separator };
        prefix.chars().chain(part.chars())
    });
    clipped_summary(chars)
}

pub(super) fn clipped_summary(mut chars: impl Iterator<Item = char>) -> String {
    let mut summary: String = chars.by_ref().take(SUMMARY_MAX_CHARS).collect();
    if chars.next().is_some() {
        summary.push('…');
    }
    summary
}
