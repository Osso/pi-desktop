//! One entry per editable command, and the keys that never change.
use super::super::{picker::*, sessions_view::*};
use gpui_kit::Action;
use gpui_widgets::shortcuts::{FixedKey, Shortcut};

fn boxed<A: Action + Default>() -> Box<dyn Action> {
    Box::new(A::default())
}

const CHAT: &[&str] = &[CHAT_CONTEXT];
const SESSIONS: &[&str] = &[SESSIONS_CONTEXT];
const FILTER: &str = "PiSessionsFilter > Input";

fn entry(
    id: &'static str,
    group: &'static str,
    label: &'static str,
    defaults: &'static [&'static str],
    contexts: &'static [&'static str],
    action: fn() -> Box<dyn Action>,
) -> Shortcut {
    Shortcut {
        id,
        group: group.into(),
        label: label.into(),
        defaults,
        contexts,
        action,
    }
}

macro_rules! catalog {
    ($($n:literal),*) => { vec![
        entry("toggle_settings", "Window", "Show or hide settings", &["ctrl-,"], CHAT, boxed::<ToggleSettings>),
        entry("toggle_sidebar", "Window", "Show or hide sidebar", &["ctrl-shift-b"], CHAT, boxed::<ToggleSidebar>),
        entry("toggle_diff", "Window", "Show or hide diff", &["ctrl-d"], CHAT, boxed::<ToggleDiff>),
        entry("zoom_in", "Window", "Increase text size", &["ctrl-=", "ctrl-+"], CHAT, boxed::<ZoomIn>),
        entry("zoom_out", "Window", "Decrease text size", &["ctrl--"], CHAT, boxed::<ZoomOut>),
        entry("new_session", "Sessions", "New session", &["ctrl-n"], CHAT, boxed::<NewSession>),
        entry("all_sessions", "Sessions", "Show or hide sessions", &["ctrl-l"], CHAT, boxed::<AllSessions>),
        entry("next_running", "Sessions", "Next running session", &["ctrl-pagedown"], CHAT, boxed::<NextRunning>),
        entry("previous_running", "Sessions", "Previous running session", &["ctrl-pageup"], CHAT, boxed::<PreviousRunning>),
        entry("toggle_inbox", "Sessions", "Show or hide inbox", &["alt-i"], CHAT, boxed::<ToggleInbox>),
        entry("next_question", "Sessions", "Next inbox question", &["ctrl-i"], CHAT, boxed::<NextQuestion>),
        entry("rename", "Sessions", "Rename session", &["f2"], CHAT, boxed::<RenameSelected>),
        entry("rename_selected", "Session list", "Rename selected session", &["ctrl-r"], SESSIONS, boxed::<RenameSelected>),
        entry("delete_selected", "Session list", "Delete selected session", &["ctrl-d"], SESSIONS, boxed::<DeleteSelected>),
        entry("archive_selected", "Session list", "Archive selected session", &["ctrl-shift-a"], &[FILTER], boxed::<ArchiveSelected>),
        entry("toggle_archived", "Session list", "Show or hide archived sessions", &["ctrl-h"], &[SESSIONS_CONTEXT, FILTER], boxed::<ToggleArchived>),
        entry("queue_follow_up", "Composer", "Queue follow-up", &["alt-enter"], CHAT, boxed::<QueueFollowUp>),
        entry("dequeue", "Composer", "Restore queued messages", &["alt-up"], CHAT, boxed::<Dequeue>),
        entry("external_editor", "Composer", "Edit prompt in $EDITOR", &["ctrl-g"], CHAT, boxed::<ExternalEditor>),
        entry("background_tool", "Composer", "Run tool in background", &["ctrl-b"], CHAT, boxed::<BackgroundTool>),
        entry("cycle_thinking", "Composer", "Next thinking level", &["shift-tab"], CHAT, boxed::<CycleThinking>),
        entry("pick_model", "Composer", "Pick a model", &["ctrl-m"], CHAT, boxed::<PickModel>),
        entry("next_model", "Composer", "Next model", &["ctrl-p"], CHAT, boxed::<NextModel>),
        entry("previous_model", "Composer", "Previous model", &["ctrl-shift-p"], CHAT, boxed::<PreviousModel>),
        entry("toggle_tools", "Transcript", "Expand or collapse tool output", &["ctrl-o"], CHAT, boxed::<ToggleTools>),
        entry("toggle_thinking", "Transcript", "Expand or collapse thinking", &["ctrl-t"], CHAT, boxed::<ToggleThinking>),
        entry("session_0", "Running sessions", "Open Supervisor", &["ctrl-0"], CHAT, || Box::new(OpenRunning(0))),
        $(entry(concat!("session_", $n), "Running sessions", concat!("Open session ", $n), &[concat!("ctrl-", $n)], CHAT, || Box::new(OpenRunning($n))),)*
        entry("agent_0", "Agents", "Show main session", &["alt-0"], CHAT, || Box::new(ShowAgent(0))),
        $(entry(concat!("agent_", $n), "Agents", concat!("Show agent ", $n), &[concat!("alt-", $n)], CHAT, || Box::new(ShowAgent($n))),)*
    ] };
}

pub(super) fn shortcuts() -> Vec<Shortcut> {
    catalog!(1, 2, 3, 4, 5, 6, 7, 8, 9)
}

pub(super) fn fixed() -> Vec<FixedKey> {
    let fixed: [(&'static [&'static str], &'static str); 10] = [
        (&["enter"], "Send (steer while a turn runs)"),
        (&["shift-enter"], "New line"),
        (&["escape"], "Abort the turn or close a panel"),
        (
            &["escape escape"],
            "Roll back to an earlier prompt (idle, empty composer)",
        ),
        (&["up", "down"], "Recall earlier prompts (empty composer)"),
        (&["pageup", "pagedown"], "Scroll the transcript"),
        (
            &["1", "2", "3", "4", "5", "6", "7", "8", "9"],
            "Pick an answer (questions)",
        ),
        (&["ctrl-enter"], "Send the answers (questions)"),
        (&["ctrl-v"], "Paste text or an image"),
        (&["tab"], "Switch session scope (pickers)"),
    ];
    fixed
        .into_iter()
        .map(|(keys, label)| FixedKey {
            keys,
            group: "Context keys · fixed".into(),
            label: label.into(),
        })
        .collect()
}
