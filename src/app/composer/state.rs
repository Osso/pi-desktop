use std::ops::Range;
use std::path::PathBuf;

use crate::app::attach::Uploads;
use crate::app::hosts::Selected;

/// The prompt draft, its attachments, and messages waiting for delivery.
#[derive(Default)]
pub(in crate::app) struct ComposerState {
    /// The suggestion chosen with Up/Down. None highlights the first match as the user types.
    pub(in crate::app) suggestion: Option<usize>,
    /// Slash commands for completion.
    pub(in crate::app) commands: crate::commands::Commands,
    pub(in crate::app) queue: super::Queue,
    /// Returned text to prepend when its draft renders (`None`: no session selected).
    pub(in crate::app) composer_restores:
        std::collections::HashMap<Option<crate::app::hosts::Selected>, String>,
    /// Unsent text, files and their copy state for sessions not open.
    pub(in crate::app) drafts: std::collections::HashMap<crate::app::hosts::Selected, Draft>,
    /// The session whose draft the composer holds (`None`: no session open).
    pub(in crate::app) draft_owner: Option<crate::app::hosts::Selected>,
    pub(in crate::app) pasted_images: crate::app::paste::PastedImages,
    pub(in crate::app) emails: crate::app::email_link::EmailLinks,
    /// Pasted images waiting to be sent with the next message.
    pub(in crate::app) files: Vec<std::path::PathBuf>,
    /// Their copies on the session's machine when it is another one.
    pub(in crate::app) uploads: crate::app::attach::Uploads,
    pub(in crate::app) next_upload: u64,
    /// Held while a file goes to a pi server, until its reply.
    pub(in crate::app) upload_turn: std::sync::Arc<futures::lock::Mutex<()>>,
    /// Messages sent while their attachments still copied, oldest first.
    pub(in crate::app) waiting: std::collections::VecDeque<crate::app::attach::WaitingSend>,
    /// While a turn runs, Enter queues a follow-up instead of steering.
    pub(in crate::app) enter_queues: bool,
    /// Submitted messages stay in the composer until pi displays or rejects them.
    pub(in crate::app) sending: Vec<super::Submission>,
    /// Sends of sessions left before pi answered: a rejection returns them to their draft.
    pub(in crate::app) left_sends: Vec<super::Submission>,
    /// Steers a child agent accepted but its transcript does not show yet, oldest first.
    pub(in crate::app) steered: Vec<super::Steered>,
    /// Keep lost receipts separate from editable drafts until the session reattaches.
    pub(super) interrupted: std::collections::HashMap<Selected, super::InterruptedPrompt>,
    pub(in crate::app) next_submission: u64,
    /// Index of the earlier prompt Up/Down recalled into the composer.
    pub(in crate::app) history: Option<usize>,
    /// Restore the composer keyboard when navigation shows a transcript.
    pub(in crate::app) focus_after_navigation: bool,
}

pub(super) type EditorSelections = Vec<(Range<usize>, bool)>;

#[derive(Default)]
pub(in crate::app) struct Draft {
    pub(super) text: String,
    pub(super) selections: EditorSelections,
    pub(in crate::app) files: Vec<PathBuf>,
    pub(in crate::app) uploads: Uploads,
}

impl Draft {
    pub(super) fn append_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if !self.text.is_empty() {
            self.text.push_str("\n\n");
        }
        self.text.push_str(text);
    }

    pub(super) fn is_empty(&self) -> bool {
        // A dispatched prompt owns its files, but the draft still holds their remote paths.
        self.files.is_empty() && self.uploads.is_empty() && self.text.trim().is_empty()
    }
}

/// Keep the first occurrence of a file when combining two attachment lists.
pub(super) fn merge_attachments(mut first: Vec<PathBuf>, second: Vec<PathBuf>) -> Vec<PathBuf> {
    if first.is_empty() {
        return second;
    }
    let mut seen: std::collections::HashSet<_> = first.iter().cloned().collect();
    first.extend(second.into_iter().filter(|file| seen.insert(file.clone())));
    first
}

/// Keep the old session's draft and take the new one's. Unowned input goes
/// to the session that opens, after any draft it already has.
pub(super) fn switch_draft(
    drafts: &mut std::collections::HashMap<Selected, Draft>,
    owner: Option<Selected>,
    open: Option<Selected>,
    current: Draft,
) -> Draft {
    let saved = open.and_then(|session| drafts.remove(&session));
    if let Some(owner) = owner {
        if !current.is_empty() {
            drafts.insert(owner, current);
        }
        return saved.unwrap_or_default();
    }
    let Some(mut saved) = saved else {
        return current;
    };
    if !current.text.trim().is_empty() {
        saved.append_text(&current.text);
    }
    saved.files = merge_attachments(saved.files, current.files);
    saved.uploads.extend(current.uploads);
    saved
}
