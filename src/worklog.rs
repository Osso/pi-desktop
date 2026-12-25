//! The work log, as T3 Code's timeline groups agent activity
//! (`apps/web/src/components/chat/MessagesTimeline.tsx`): consecutive tool
//! calls and thinking blocks form one group, which shows its last
//! [`MAX_VISIBLE_ENTRIES`] entries, plus any running call, until expanded. Each entry reads
//! "Heading - preview"; [`meta`] adds what the TUI shows on the tool's card
//! (elapsed time, exit code, diff stats, line counts).
//!
//! Also collects the files the session edited, for the diff panel.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

use serde_json::Value;

use crate::diff::{self, DiffLine};
use crate::transcript::{Row, ToolRow, ToolStatus, str_field};

/// Entries a collapsed group shows (T3 Code's `MAX_VISIBLE_WORK_LOG_ENTRIES`).
pub const MAX_VISIBLE_ENTRIES: usize = 6;

/// A row's place in its work group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    /// Rows of the whole group.
    pub group: Range<usize>,
    /// Entries the expand control would reveal, excluding active calls.
    pub hidden_count: usize,
    pub running_in_background: bool,
    first: bool,
    last: bool,
    hidden_when_collapsed: bool,
    /// Every entry is a tool call (T3 labels such groups "Tool calls").
    pub only_tools: bool,
}

impl Slot {
    pub fn len(&self) -> usize {
        self.group.len()
    }
    pub fn is_first(&self) -> bool {
        self.first
    }
    pub fn is_last(&self) -> bool {
        self.last
    }
    /// Large groups keep their label even when every call is active.
    pub fn shows_header(&self) -> bool {
        self.len() > MAX_VISIBLE_ENTRIES || !self.only_tools
    }
    pub fn is_hidden(&self, group_expanded: bool) -> bool {
        !group_expanded && self.hidden_when_collapsed
    }
    /// "Tool calls (8)" or "Work log (8)".
    pub fn label(&self) -> String {
        let kind = if self.only_tools {
            "Tool calls"
        } else {
            "Work log"
        };
        format!("{kind} ({})", self.len())
    }
}

/// True for rows that belong to the work log. An `end_turn` call that
/// succeeded shows nothing (the composer shows the turn ended) and stays out.
fn is_work_entry(row: &Row) -> bool {
    match row {
        Row::Thinking(..) => true,
        Row::Tool(tool) => !is_hidden_tool(tool),
        _ => false,
    }
}

fn is_hidden_tool(tool: &ToolRow) -> bool {
    tool.name == "end_turn" && tool.status != ToolStatus::Error
}

/// The work-group slot of every row; `None` for rows outside the work log.
pub fn slots(rows: &[Row], running_calls: &HashSet<&str>) -> Vec<Option<Slot>> {
    let background =
        |row: &Row| matches!(row, Row::Tool(t) if running_calls.contains(t.id.as_str()));
    let mut slots = vec![None; rows.len()];
    let mut ix = 0;
    while ix < rows.len() {
        if !is_work_entry(&rows[ix]) {
            ix += 1;
            continue;
        }
        let end = ix + rows[ix..].iter().take_while(|r| is_work_entry(r)).count();
        let group = &rows[ix..end];
        let only_tools = group.iter().all(|r| matches!(r, Row::Tool(_)));
        let prefix = &group[..group.len().saturating_sub(MAX_VISIBLE_ENTRIES)];
        let can_hide = |row: &Row| {
            !background(row)
                && !matches!(row, Row::Tool(t) if matches!(t.status, ToolStatus::Pending | ToolStatus::Running))
        };
        let hidden_count = prefix.iter().filter(|row| can_hide(row)).count();
        for (pos, slot) in slots[ix..end].iter_mut().enumerate() {
            *slot = Some(Slot {
                group: ix..end,
                first: pos == 0,
                last: pos + 1 == group.len(),
                hidden_when_collapsed: prefix.get(pos).is_some_and(can_hide),
                running_in_background: background(&group[pos]),
                hidden_count,
                only_tools,
            });
        }
        ix = end;
    }
    slots
}

/// The rows to re-render when `range` changed: it, widened to the work groups
/// it touches and the row before it (whose group may have grown or ended).
pub fn affected_range(rows: &[Row], range: Range<usize>) -> Range<usize> {
    let in_group = |ix: usize| rows.get(ix).is_some_and(is_work_entry);
    let mut start = range.start.saturating_sub(1).min(rows.len());
    if in_group(start) {
        start -= rows[..start]
            .iter()
            .rev()
            .take_while(|r| is_work_entry(r))
            .count();
    }
    let mut end = range.end.min(rows.len());
    if end > 0 && in_group(end - 1) {
        end += rows[end..].iter().take_while(|r| is_work_entry(r)).count();
    }
    start..end.max(start)
}

/// A call that has not started does not read as running.
fn not_started_heading(tool: &ToolRow) -> Option<&'static str> {
    if tool.status != ToolStatus::Pending {
        return None;
    }
    match tool.name.as_str() {
        "bash" => Some("Run command"),
        "edit" => Some("Edit"),
        "write" => Some("Write"),
        _ => None,
    }
}

/// The entry's heading, as T3 Code's past-tense activity labels.
pub fn heading(tool: &ToolRow) -> String {
    if let Some(label) = not_started_heading(tool) {
        return label.to_owned();
    }
    let running = matches!(tool.status, ToolStatus::Pending | ToolStatus::Running);
    let label = match (tool.name.as_str(), running) {
        ("bash", true) => "Running command",
        ("bash", false) => "Ran command",
        ("read", _) => "Read",
        ("edit", true) => "Editing",
        ("edit", false) => "Edited",
        ("write", true) => "Writing",
        ("write", false) => "Wrote",
        ("grep", _) => "Searched",
        ("find", _) => "Found files",
        ("ls", _) => "Listed",
        ("web_search", _) => "Searched the web",
        ("ask_questions", true) => "Asking",
        ("ask_questions", false) => "Asked",
        ("spawn_agent", _) => "Spawned agent",
        ("end_turn", _) => "Ended turn",
        (name, _) => return capitalize(&name.replace('_', " ")),
    };
    label.to_owned()
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The entry's preview: command, path with line range, question, agent, ...
pub fn preview(tool: &ToolRow, cwd: &Path) -> String {
    let args = &tool.args;
    let path = || relative_path(str_field(args, "path"), cwd);
    match tool.name.as_str() {
        "bash" => str_field(args, "command")
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned(),
        "read" => format!("{}{}", path(), read_range(args)),
        "edit" | "write" | "ls" => path().to_owned(),
        "grep" => match args["path"].as_str() {
            Some(dir) => format!(
                "{} in {}",
                str_field(args, "pattern"),
                relative_path(dir, cwd)
            ),
            None => str_field(args, "pattern").to_owned(),
        },
        "find" => str_field(args, "pattern").to_owned(),
        "web_search" => str_field(args, "query").to_owned(),
        "ask_questions" => question_preview(&args["questions"]),
        "spawn_agent" => {
            let name = args["displayName"].as_str().unwrap_or("agent");
            match args["agentType"].as_str() {
                Some(kind) => format!("{name} · {kind}"),
                None => name.to_owned(),
            }
        }
        _ => tool.summary.clone(),
    }
}

fn question_preview(questions: &Value) -> String {
    let Some((first, rest)) = questions.as_array().and_then(|items| items.split_first()) else {
        return String::new();
    };
    let text = str_field(first, "question");
    if rest.is_empty() {
        text.to_owned()
    } else {
        format!("{text} (+{} more)", rest.len())
    }
}

/// `:start-end` for a read's `offset`/`limit`, as the TUI's `formatReadLineRange`.
fn read_range(args: &Value) -> String {
    let number = |key: &str| args[key].as_u64().filter(|n| *n > 0);
    let (offset, limit) = (number("offset"), number("limit"));
    if args["offset"].is_null() && args["limit"].is_null() {
        return String::new();
    }
    let start = offset.unwrap_or(1);
    match limit {
        Some(count) => {
            let end = u128::from(start) + u128::from(count) - 1;
            format!(":{start}-{end}")
        }
        None => format!(":{start}"),
    }
}

/// `path` relative to `cwd` when it lies inside it.
pub fn relative_path<'a>(path: &'a str, cwd: &Path) -> &'a str {
    Path::new(path)
        .strip_prefix(cwd)
        .ok()
        .filter(|rel| !rel.as_os_str().is_empty())
        .and_then(Path::to_str)
        .unwrap_or(path)
}

/// Milliseconds the call ran: until it finished, or until `now` while running.
pub fn elapsed_ms(tool: &ToolRow, now_ms: u64) -> Option<u64> {
    let start = tool.started_at?;
    let end = match tool.status {
        ToolStatus::Running | ToolStatus::Pending => tool.finished_at.unwrap_or(now_ms),
        _ => tool.finished_at?,
    };
    Some(end.saturating_sub(start))
}

/// Validate timestamps on redraw; format local time only when the tooltip opens.
pub fn timing_tooltip(start: Option<u64>, finish: Option<u64>) -> Option<impl Fn() -> String> {
    let stamp = |ms: u64| chrono::DateTime::from_timestamp_millis(i64::try_from(ms).ok()?);
    let start = start.and_then(stamp);
    let finish = finish.and_then(stamp);
    if start.is_none() && finish.is_none() {
        return None;
    }
    Some(move || {
        [("Started", start), ("Finished", finish)]
            .into_iter()
            .filter_map(|(label, stamp)| {
                let local = stamp?.with_timezone(&chrono::Local);
                Some(format!("{label} {}", local.format("%Y-%m-%d %H:%M:%S")))
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// T3 Code's `formatWorkingTimer`: `12s`, `3m 5s`, `3m`, `1h 2m`, `1h`.
pub fn working_timer(secs: u64) -> String {
    if secs < 60 {
        return format!("{secs}s");
    }
    let (hours, minutes, seconds) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match (hours, minutes, seconds) {
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, 0, _) => format!("{h}h"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

/// `0.4s`, `12.5s`, `3m 5s`, `1h 2m`.
pub fn format_elapsed(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        // Truncated tenths: 59.95s must not read 60.0s.
        0..60 => format!("{secs}.{}s", ms % 1000 / 100),
        60..3600 => format!("{}m {}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}

/// A shell command reports its exit code separately. The bash tool appends
/// a status paragraph to failures; all other paragraphs belong to the output.
pub fn bash_result(tool: &ToolRow) -> (&str, Option<i64>) {
    let output = tool.output.trim_end();
    if let Some(code) = tool.details().get("exitCode") {
        return (output, code.as_i64());
    }
    match tool.status {
        ToolStatus::Done => (output, Some(0)),
        ToolStatus::Error => match appended_exit_status(output) {
            Some((body, code)) => (body, Some(code)),
            None => (output, None),
        },
        _ => (output, None),
    }
}

fn appended_exit_status(output: &str) -> Option<(&str, i64)> {
    let (prefix, code) = output.rsplit_once("Command exited with code ")?;
    let body = match prefix {
        "" => "",
        _ => prefix
            .strip_suffix("\n\n")
            .or_else(|| prefix.strip_suffix("\r\n\r\n"))?,
    };
    Some((body, code.parse().ok()?))
}

/// How a [`meta`] item is colored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Muted,
    Added,
    Removed,
    Error,
}

/// The diff of an edit: pi's `details.diff` once applied, else the arguments.
pub fn edit_preview(tool: &ToolRow) -> (Vec<DiffLine<'_>>, (usize, usize)) {
    let lines = match tool.details()["diff"].as_str() {
        Some(text) => diff::parse_display_diff(text),
        None => diff::diff_from_edit_args(&tool.args),
    };
    let counts = *tool.change_counts.get_or_init(|| diff::stats(&lines));
    (lines, counts)
}

fn change_counts(tool: &ToolRow) -> (usize, usize) {
    *tool.change_counts.get_or_init(|| {
        if tool.name == "write" {
            return (
                diff::file_lines(str_field(&tool.args, "content")).count(),
                0,
            );
        }
        match tool.details()["diff"].as_str() {
            Some(display) => diff::display_stats(display),
            None => diff::edit_arg_stats(&tool.args),
        }
    })
}

/// Only scan the hidden tail when the work log has not counted it yet.
pub fn write_preview(tool: &ToolRow, limit: usize) -> (Vec<DiffLine<'_>>, usize) {
    let mut lines = diff::added_lines(str_field(&tool.args, "content"));
    let shown: Vec<_> = lines.by_ref().take(limit).collect();
    let (total, _) = *tool
        .change_counts
        .get_or_init(|| (shown.len() + lines.count(), 0));
    let hidden = total - shown.len();
    (shown, hidden)
}

/// Small facts at the end of an entry, as the TUI shows them on tool cards.
pub fn meta(tool: &ToolRow, now_ms: u64) -> Vec<(String, Tone)> {
    let elapsed = || {
        elapsed_ms(tool, now_ms)
            .map(|ms| (format_elapsed(ms), Tone::Muted))
            .into_iter()
    };
    match tool.name.as_str() {
        "bash" => {
            let exit = bash_result(tool).1.map(|code| {
                let tone = if code == 0 { Tone::Muted } else { Tone::Error };
                (format!("exit {code}"), tone)
            });
            elapsed().chain(exit).collect()
        }
        "edit" => {
            let (added, removed) = change_counts(tool);
            vec![
                (format!("+{added}"), Tone::Added),
                (format!("−{removed}"), Tone::Removed),
            ]
        }
        "write" => {
            let (lines, _) = change_counts(tool);
            vec![(format!("+{lines}"), Tone::Added)]
        }
        "read" if tool.status == ToolStatus::Done => {
            let lines = *tool.read_lines.get_or_init(|| tool.output.lines().count());
            vec![(plural(lines, "line"), Tone::Muted)]
        }
        "ask_questions" | "read" => Vec::new(),
        _ => elapsed().collect(),
    }
}

pub fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// One file the session changed, with its edits in order.
#[derive(Clone, Debug, PartialEq)]
pub struct EditedFile<'a> {
    pub path: &'a str,
    /// Each successful edit or write: its row and its diff lines.
    pub changes: Vec<(usize, Vec<DiffLine<'a>>)>,
    pub added: usize,
    pub removed: usize,
}

fn file_change(row: &Row) -> Option<&ToolRow> {
    let Row::Tool(tool) = row else { return None };
    let changed = tool.status == ToolStatus::Done && matches!(tool.name.as_str(), "edit" | "write");
    changed.then_some(tool)
}

/// Keep totals for every file, but only build diff lines for open cards.
pub fn edited_files<'a>(
    rows: &'a [Row],
    selected: Option<&str>,
    collapsed: &HashSet<String>,
) -> Vec<EditedFile<'a>> {
    let changes = rows.iter().enumerate().filter_map(|(ix, row)| {
        let tool = file_change(row)?;
        Some((ix, tool, str_field(&tool.args, "path")))
    });
    // A selection left over from another transcript shows all files.
    let selected = selected.filter(|&path| changes.clone().any(|(_, _, p)| p == path));
    let mut files = Vec::new();
    let mut by_path = HashMap::new();
    for (ix, tool, path) in changes {
        let file_ix = *by_path.entry(path).or_insert_with(|| {
            let index = files.len();
            files.push(EditedFile {
                path,
                changes: Vec::new(),
                added: 0,
                removed: 0,
            });
            index
        });
        let file = &mut files[file_ix];
        let visible = selected.is_none_or(|p| p == path) && !collapsed.contains(path);
        let (lines, (added, removed)) = changed_lines(tool, visible);
        file.added += added;
        file.removed += removed;
        file.changes.push((ix, lines));
    }
    files
}

/// An `edit`'s or `write`'s diff lines with their added and removed counts.
fn changed_lines(tool: &ToolRow, visible: bool) -> (Vec<DiffLine<'_>>, (usize, usize)) {
    if !visible {
        return (Vec::new(), change_counts(tool));
    }
    if tool.name == "write" {
        let (lines, _) = write_preview(tool, usize::MAX);
        let added = lines.len();
        return (lines, (added, 0));
    }
    edit_preview(tool)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use serde_json::json;

    fn tool(name: &str, args: Value, status: ToolStatus) -> ToolRow {
        ToolRow {
            id: format!("{name}-id"),
            name: name.into(),
            args,
            status,
            ..Default::default()
        }
    }

    fn tool_row(name: &str) -> Row {
        Row::Tool(Arc::new(tool(name, json!({}), ToolStatus::Done)))
    }

    fn tooltip_text(tool: &ToolRow) -> Option<String> {
        timing_tooltip(tool.started_at, tool.finished_at).map(|format| format())
    }

    #[test]
    fn the_duration_tooltip_gives_local_start_and_finish() {
        let mut tool = ToolRow::default();
        assert_eq!(tooltip_text(&tool), None);
        tool.started_at = Some(1_795_804_221_000);
        tool.finished_at = Some(1_795_804_225_500);
        let local = |ms: i64| {
            chrono::DateTime::from_timestamp_millis(ms)
                .unwrap()
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        };
        assert_eq!(
            tooltip_text(&tool).as_deref(),
            Some(
                format!(
                    "Started {}\nFinished {}",
                    local(1_795_804_221_000),
                    local(1_795_804_225_500)
                )
                .as_str()
            )
        );
        tool.started_at = None;
        assert_eq!(
            tooltip_text(&tool),
            Some(format!("Finished {}", local(1_795_804_225_500)))
        );
    }

    #[test]
    fn an_out_of_range_finish_does_not_hide_a_valid_start_or_invent_a_date() {
        let mut tool = ToolRow {
            started_at: Some(1_795_804_221_000),
            ..Default::default()
        };
        let start_only = tooltip_text(&tool).expect("valid start time");
        tool.finished_at = Some(u64::MAX);
        assert_eq!(tooltip_text(&tool), Some(start_only));
        tool.started_at = None;
        assert_eq!(tooltip_text(&tool), None);
    }

    #[test]
    fn consecutive_tools_and_thinking_form_groups() {
        let rows = vec![
            Row::User("go".into(), None),
            tool_row("read"),
            tool_row("bash"),
            Row::Text("ok".into()),
            Row::Thinking("hmm".into(), Default::default(), None),
            tool_row("edit"),
            tool_row("end_turn"),
        ];
        let slots = slots(&rows, &HashSet::new());
        assert_eq!(slots[0], None);
        let read = slots[1].clone().unwrap();
        assert_eq!(read.group, 1..3);
        assert!(read.is_first() && read.only_tools);
        assert!(slots[2].as_ref().unwrap().is_last());
        assert_eq!(slots[3], None);
        let mixed = slots[5].clone().unwrap();
        assert_eq!(mixed.group, 4..6);
        assert_eq!(mixed.label(), "Work log (2)");
        assert!(mixed.shows_header() && !read.shows_header());
        // A successful end_turn ends the group and shows nothing.
        assert_eq!(slots[6], None);
    }

    #[test]
    fn collapsed_groups_show_their_last_six_entries() {
        let rows: Vec<Row> = (0..8).map(|_| tool_row("read")).collect();
        let slots = slots(&rows, &HashSet::new());
        let hidden: Vec<bool> = slots
            .iter()
            .map(|s| s.as_ref().unwrap().is_hidden(false))
            .collect();
        assert_eq!(
            hidden,
            [true, true, false, false, false, false, false, false]
        );
        assert!(slots.iter().all(|s| !s.as_ref().unwrap().is_hidden(true)));
        assert_eq!(slots[0].as_ref().unwrap().label(), "Tool calls (8)");
        assert!(slots[0].as_ref().unwrap().shows_header());
    }

    #[test]
    fn expand_count_excludes_active_calls_before_the_last_six() {
        let active = |status| Row::Tool(Arc::new(tool("read", json!({}), status)));
        let mut rows = vec![
            active(ToolStatus::Running),
            tool_row("edit"),
            active(ToolStatus::Pending),
        ];
        let mut detached = tool("pyrun_eval", json!({}), ToolStatus::Done);
        detached.id = "deploy".into();
        rows.push(Row::Tool(Arc::new(detached)));
        rows.extend((0..6).map(|_| tool_row("read")));
        let slots = slots(&rows, &HashSet::from(["deploy"]));
        assert_eq!(slots[0].as_ref().unwrap().hidden_count, 1);
        let hidden: Vec<_> = slots
            .iter()
            .flatten()
            .enumerate()
            .filter_map(|(ix, slot)| slot.is_hidden(false).then_some(ix))
            .collect();
        assert_eq!(hidden, [1]);
    }

    #[test]
    fn affected_range_covers_whole_groups_and_the_row_before() {
        let rows = vec![
            Row::User("go".into(), None),
            tool_row("read"),
            tool_row("read"),
            tool_row("read"),
            Row::Text("done".into()),
        ];
        // A tool appended at 3 changes the group's first row (header) and last-row borders.
        assert_eq!(affected_range(&rows, 3..4), 1..4);
        assert_eq!(affected_range(&rows, 4..5), 1..5);
        // A changed user message leaves the group after it alone.
        assert_eq!(affected_range(&rows, 0..1), 0..1);
        // A changed first entry re-renders the rest of its group.
        assert_eq!(affected_range(&rows, 1..2), 0..4);
        assert_eq!(affected_range(&rows, 5..5), 4..5);
    }

    #[test]
    fn headings_and_previews_follow_the_tool() {
        let cwd = Path::new("/w");
        let read = tool(
            "read",
            json!({"path": "/w/src/a.rs", "offset": 10, "limit": 5}),
            ToolStatus::Done,
        );
        assert_eq!(
            (heading(&read), preview(&read, cwd)),
            ("Read".into(), "src/a.rs:10-14".into())
        );
        let bash = tool(
            "bash",
            json!({"command": "cargo test\n--quiet"}),
            ToolStatus::Running,
        );
        assert_eq!(
            (heading(&bash), preview(&bash, cwd)),
            ("Running command".into(), "cargo test".into())
        );
        let not_started = tool("bash", json!({}), ToolStatus::Pending);
        assert_eq!(heading(&not_started), "Run command");
        let spawn = tool(
            "spawn_agent",
            json!({"displayName": "fix-ci", "agentType": "implement"}),
            ToolStatus::Done,
        );
        assert_eq!(preview(&spawn, cwd), "fix-ci · implement");
        let custom = tool(
            "search_current_session_history",
            json!({}),
            ToolStatus::Done,
        );
        assert_eq!(heading(&custom), "Search current session history");
        assert_eq!(read_range(&json!({"offset": 7})), ":7");
        assert_eq!(read_range(&json!({"limit": 3})), ":1-3");
        assert_eq!(relative_path("/w/src/café.rs", cwd), "src/café.rs");
        assert_eq!(relative_path("/w", cwd), "/w");
        assert_eq!(relative_path("/work/a", cwd), "/work/a");
        assert_eq!(relative_path("/etc/hosts", cwd), "/etc/hosts");
    }

    #[test]
    fn question_previews_show_the_first_question_and_count_the_rest() {
        let questions = ["Which project?", "Which branch?", "Run tests?"]
            .map(|question| json!({"question": question}));
        for (count, expected) in [
            "",
            "Which project?",
            "Which project? (+1 more)",
            "Which project? (+2 more)",
        ]
        .into_iter()
        .enumerate()
        {
            let ask = tool(
                "ask_questions",
                json!({"questions": &questions[..count]}),
                ToolStatus::Running,
            );
            assert_eq!(preview(&ask, Path::new("/work")), expected);
        }
    }

    #[test]
    fn read_preview_displays_the_full_requested_line_range() {
        let read = tool(
            "read",
            json!({"path":"notes.txt", "offset":u64::MAX, "limit":2}),
            ToolStatus::Error,
        );
        assert_eq!(
            preview(&read, Path::new("/project")),
            "notes.txt:18446744073709551615-18446744073709551616"
        );
    }

    #[test]
    fn bash_separates_only_the_exit_status_appended_by_pi() {
        let log = "step 1\n\nCommand exited with code 7\nstep 2";
        let mut bash = tool("bash", json!({}), ToolStatus::Done);
        bash.output = log.into();
        assert_eq!(bash_result(&bash), (log, Some(0)));
        bash.status = ToolStatus::Error;
        bash.output = format!("{log}\n\nCommand aborted").into();
        assert_eq!(bash_result(&bash), (bash.output.as_str(), None));
        for newline in ["\n", "\r\n"] {
            let body = log.replace('\n', newline);
            bash.output = format!("{body}{newline}{newline}Command exited with code 3").into();
            assert_eq!(bash_result(&bash), (body.as_str(), Some(3)));
            bash.output = format!("{body}{newline}Command exited with code 3").into();
            assert_eq!(bash_result(&bash), (bash.output.as_str(), None));
        }
        bash.output = "Command exited with code 3".into();
        assert_eq!(bash_result(&bash), ("", Some(3)));
        bash.details = Some(json!({"exitCode": 2}).into());
        assert_eq!(bash_result(&bash), (bash.output.as_str(), Some(2)));
    }

    #[test]
    fn bash_meta_shows_elapsed_and_exit_code() {
        let mut bash = tool("bash", json!({"command": "false"}), ToolStatus::Error);
        bash.output = "oops\n\nCommand exited with code 2".into();
        bash.started_at = Some(1_000);
        bash.finished_at = Some(3_500);
        assert_eq!(
            meta(&bash, 0),
            [
                ("2.5s".to_owned(), Tone::Muted),
                ("exit 2".to_owned(), Tone::Error)
            ]
        );
        bash.status = ToolStatus::Running;
        bash.finished_at = None;
        assert_eq!(meta(&bash, 64_000), [("1m 3s".to_owned(), Tone::Muted)]);
        assert_eq!(format_elapsed(7_260_000), "2h 1m");
        assert_eq!(format_elapsed(400), "0.4s");
        assert_eq!(format_elapsed(12_500), "12.5s");
        assert_eq!(format_elapsed(59_999), "59.9s");
        assert_eq!(format_elapsed(60_000), "1m 0s");
    }

    #[test]
    fn write_preview_keeps_the_same_total_across_different_limits() {
        let write = tool(
            "write",
            json!({"content":"one\r\ttwo\r\n\nlast\r"}),
            ToolStatus::Done,
        );
        let (shown, hidden) = write_preview(&write, 2);
        assert_eq!((shown.len(), hidden), (2, 2));
        assert_eq!(meta(&write, 0), [("+4".into(), Tone::Added)]);
        assert_eq!(write_preview(&write, 0), (Vec::new(), 4));
        let (full, hidden) = write_preview(&write, usize::MAX);
        assert_eq!((full.len(), hidden), (4, 0));
        assert_eq!(shown, full[..2]);
    }

    #[test]
    fn edit_meta_and_edited_files_use_pi_diff() {
        let mut edit = tool(
            "edit",
            json!({"path": "/w/z.rs", "edits": [{"oldText": "x", "newText": "y"}]}),
            ToolStatus::Done,
        );
        edit.details = Some(json!({"diff": " 1 keep\n-2 old\n+2 new\n+3 more"}).into());
        assert_eq!(
            meta(&edit, 0),
            [
                ("+2".to_owned(), Tone::Added),
                ("−1".to_owned(), Tone::Removed)
            ]
        );
        let write = tool(
            "write",
            json!({"path": "/w/b.rs", "content": "1\r2\r\n3"}),
            ToolStatus::Done,
        );
        assert_eq!(meta(&write, 0), [("+3".to_owned(), Tone::Added)]);
        let rewrite = tool(
            "write",
            json!({"path": "/w/z.rs", "content": "done\n"}),
            ToolStatus::Done,
        );
        let failed = tool("edit", json!({"path": "/w/c.rs"}), ToolStatus::Error);
        let mut running_write = write.clone();
        running_write.status = ToolStatus::Running;
        let rows = vec![
            Row::Tool(Arc::new(running_write)),
            Row::Tool(Arc::new(edit.clone())),
            Row::Tool(Arc::new(write)),
            Row::Tool(Arc::new(failed)),
            Row::Tool(Arc::new(edit)),
            Row::Tool(Arc::new(rewrite)),
        ];
        let collapsed = HashSet::new();
        let files = edited_files(&rows, None, &collapsed);
        assert_eq!(edited_files(&rows, Some("/w/c.rs"), &collapsed), files);
        let filtered = edited_files(&rows, Some("/w/b.rs"), &collapsed);
        assert_eq!(filtered[1], files[1]);
        assert_eq!((filtered[0].added, filtered[0].removed), (5, 2));
        assert_eq!(filtered[0].changes.len(), 3);
        assert!(
            filtered[0]
                .changes
                .iter()
                .all(|(_, lines)| lines.is_empty())
        );
        let folded = edited_files(&rows, None, &HashSet::from(["/w/b.rs".into()]));
        assert_eq!(folded[0], files[0]);
        assert_eq!(folded[1].added, 3);
        assert!(folded[1].changes[0].1.is_empty());
        let summary: Vec<(&str, Vec<usize>, (usize, usize))> = files
            .iter()
            .map(|f| {
                (
                    f.path,
                    f.changes.iter().map(|c| c.0).collect(),
                    (f.added, f.removed),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("/w/z.rs", vec![1, 4, 5], (5, 2)),
                ("/w/b.rs", vec![2], (3, 0))
            ]
        );
    }
}
