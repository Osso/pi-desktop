//! One entry per editable command. GPUI actions retain their context predicates;
//! the other routes run in the window's existing key handlers.
use super::super::{picker::*, sessions_view::*};
use gpui_kit::Action;

pub(super) struct Definition {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub defaults: &'static [&'static str],
    pub route: Route,
}

#[derive(Clone, Copy)]
pub(in crate::app) enum Route {
    Bound(fn() -> Box<dyn Action>, &'static [&'static str]),
    Agent(u64),
    Session(usize),
    PickModel,
    NextModel,
    PreviousModel,
    ToggleTools,
    ToggleThinking,
}

fn boxed<A: Action + Default>() -> Box<dyn Action> {
    Box::new(A::default())
}

const fn chat<A: Action + Default>() -> Route {
    Route::Bound(boxed::<A>, &[CHAT_CONTEXT])
}

const FILTER: &str = "PiSessionsFilter > Input";

const fn entry(
    id: &'static str,
    group: &'static str,
    label: &'static str,
    defaults: &'static [&'static str],
    route: Route,
) -> Definition {
    Definition {
        id,
        group,
        label,
        defaults,
        route,
    }
}

use Route::*;

macro_rules! catalog {
    ($($n:literal),*) => { &[
        entry("toggle_settings", "Window", "Show or hide settings", &["ctrl-,"], chat::<ToggleSettings>()),
        entry("toggle_sidebar", "Window", "Show or hide sidebar", &["ctrl-shift-b"], chat::<ToggleSidebar>()),
        entry("toggle_diff", "Window", "Show or hide diff", &["ctrl-d"], chat::<ToggleDiff>()),
        entry("zoom_in", "Window", "Increase text size", &["ctrl-=", "ctrl-+"], chat::<ZoomIn>()),
        entry("zoom_out", "Window", "Decrease text size", &["ctrl--"], chat::<ZoomOut>()),
        entry("new_session", "Sessions", "New session", &["ctrl-n"], chat::<NewSession>()),
        entry("all_sessions", "Sessions", "Show or hide sessions", &["ctrl-l"], chat::<AllSessions>()),
        entry("next_running", "Sessions", "Next running session", &["ctrl-pagedown"], chat::<NextRunning>()),
        entry("previous_running", "Sessions", "Previous running session", &["ctrl-pageup"], chat::<PreviousRunning>()),
        entry("toggle_inbox", "Sessions", "Show or hide inbox", &["ctrl-shift-i"], chat::<ToggleInbox>()),
        entry("next_question", "Sessions", "Next inbox question", &["ctrl-i"], chat::<NextQuestion>()),
        entry("rename", "Sessions", "Rename session", &["f2"], chat::<RenameSelected>()),
        entry("rename_selected", "Session list", "Rename selected session", &["ctrl-r"], Bound(boxed::<RenameSelected>, &[SESSIONS_CONTEXT])),
        entry("delete_selected", "Session list", "Delete selected session", &["ctrl-d"], Bound(boxed::<DeleteSelected>, &[SESSIONS_CONTEXT])),
        entry("archive_selected", "Session list", "Archive selected session", &["ctrl-shift-a"], Bound(boxed::<ArchiveSelected>, &[FILTER])),
        entry("toggle_archived", "Session list", "Show or hide archived sessions", &["ctrl-h"], Bound(boxed::<ToggleArchived>, &[SESSIONS_CONTEXT, FILTER])),
        entry("queue_follow_up", "Composer", "Queue follow-up", &["alt-enter"], chat::<QueueFollowUp>()),
        entry("dequeue", "Composer", "Restore queued messages", &["alt-up"], chat::<Dequeue>()),
        entry("external_editor", "Composer", "Edit prompt in $EDITOR", &["ctrl-g"], chat::<ExternalEditor>()),
        entry("background_tool", "Composer", "Run tool in background", &["ctrl-b"], chat::<BackgroundTool>()),
        entry("cycle_thinking", "Composer", "Next thinking level", &["shift-tab"], chat::<CycleThinking>()),
        entry("pick_model", "Composer", "Pick a model", &["ctrl-m"], PickModel),
        entry("next_model", "Composer", "Next model", &["ctrl-p"], NextModel),
        entry("previous_model", "Composer", "Previous model", &["ctrl-shift-p"], PreviousModel),
        entry("toggle_tools", "Transcript", "Expand or collapse tool output", &["ctrl-o"], ToggleTools),
        entry("toggle_thinking", "Transcript", "Expand or collapse thinking", &["ctrl-t"], ToggleThinking),
        entry("session_0", "Running sessions", "Open Supervisor", &["ctrl-0"], Session(0)),
        $(entry(concat!("session_", $n), "Running sessions", concat!("Open session ", $n), &[concat!("ctrl-", $n)], Session($n)),)*
        entry("agent_0", "Agents", "Show main session", &["alt-0"], Agent(0)),
        $(entry(concat!("agent_", $n), "Agents", concat!("Show agent ", $n), &[concat!("alt-", $n)], Agent($n)),)*
    ] };
}

pub(super) const CATALOG: &[Definition] = catalog!(1, 2, 3, 4, 5, 6, 7, 8, 9);
