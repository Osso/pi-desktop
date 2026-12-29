use serde_json::Value;

use super::Selected;

/// The open session, its attachment lifecycle, transcript, and reported status.
#[derive(Default)]
pub(in crate::app) struct OpenSessionState {
    /// The open session, attached or attaching.
    pub(in crate::app) selected: Option<Selected>,
    /// A command given with no session open (a prompt, Ctrl+M), sent once the session started for it opens.
    pub(in crate::app) pending_command: Option<Value>,
    /// Child selection to resolve against the attachment's agent list.
    pub(in crate::app) pending_agent: Option<String>,
    /// The machine move result for session `.0`, shown once its history loads
    /// on the new machine (opening clears the transcript's notices).
    pub(in crate::app) moved_notice: Option<(String, String)>,
    /// The main session's transcript.
    pub(in crate::app) main: crate::transcript::Transcript,
    /// The child agent shown instead of the main session.
    pub(in crate::app) child: Option<crate::app::agents::ChildView>,
    /// Panel for the main session's active extension dialog.
    pub(in crate::app) dialog: Option<crate::app::dialog::DialogPanel>,
    /// Text of the synthetic message `PI_DESKTOP_BENCH=stream` grows.
    pub(in crate::app) bench_text: String,
    /// A session is opening: set until its history arrives or it fails.
    pub(in crate::app) loading: bool,
    pub(in crate::app) attach_started: Option<std::time::Instant>,
    /// Distinguishes status requests from successive attachments of a session.
    pub(in crate::app) attach_status_request: u64,
    /// First of the two filtered get_entries replies for the current history load.
    pub(in crate::app) pending_entries: Option<Vec<Value>>,
    /// The open session has no worker: a Resume button replaces the composer,
    /// unless Pi server unloaded the session (see `ChatView::needs_resume`).
    pub(in crate::app) worker_stopped: bool,
    /// The terminal session opened last, from which Next and Previous go on.
    pub(in crate::app) stepped_to_terminal: Option<(usize, String)>,
    /// The sleeping session being woken to submit its draft once it is attached.
    pub(in crate::app) waking: Option<Selected>,
    pub(in crate::app) footer: crate::footer::Footer,
    /// When the running turn started (`agent_start`), for "Thinking... 12s".
    pub(in crate::app) run_started: Option<std::time::Instant>,
    /// The working line's final seconds when the last turn settled, kept as
    /// "Worked for 12s" until the next turn starts.
    pub(in crate::app) last_run_secs: Option<u64>,
    /// pi's `working_status` message (e.g. a Supervisor wait), shown in
    /// place of "Working".
    pub(in crate::app) working_message: Option<String>,
    /// Distinguishes Ctrl+B requests from automatic detaches after steering.
    pub(in crate::app) manual_detach_sequence: u64,
    /// Git branch of the working directory, refreshed when a run settles.
    pub(in crate::app) branch: Option<String>,
}
