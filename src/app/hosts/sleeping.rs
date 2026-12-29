//! An open session that Pi server unloaded: its note, and waking it with a message.

use gpui_kit::*;

use crate::app::ChatView;
use crate::server::SessionSummary;
use crate::theme::tokens;

impl ChatView {
    /// The open session when Pi server unloaded it: it takes prompts, which wake it.
    pub(super) fn sleeping_session(&self) -> Option<&SessionSummary> {
        let open = self.session.selected.as_ref()?;
        self.hosts.list[open.host]
            .session(&open.session_id)
            .filter(|session| {
                self.session.worker_stopped && self.session.child.is_none() && session.is_unloaded()
            })
    }

    /// The open session's worker stopped and nothing wakes it but Resume.
    pub(in crate::app) fn needs_resume(&self) -> bool {
        self.session.worker_stopped && self.sleeping_session().is_none()
    }

    /// Wake the open sleeping session. Its draft stays in place until the
    /// session is attached, so a failed wake loses nothing.
    pub(in crate::app) fn wake_to_submit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.sleeping_session().is_none() {
            return false;
        }
        self.session.waking = self.session.selected.clone();
        self.resume_stopped(cx);
        true
    }

    /// Submit the draft that woke the open session, once it is attached.
    pub(in crate::app) fn submit_after_wake(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let attached = self
            .session
            .selected
            .as_ref()
            .filter(|_| !self.session.loading)
            .is_some_and(|open| self.hosts.list[open.host].attachment().is_some());
        if attached && self.session.waking.is_some() {
            self.session.waking = None;
            self.submit(window, cx);
        }
    }

    /// Above the composer of a sleeping session.
    pub(super) fn render_sleeping(session: &SessionSummary, cx: &App) -> AnyElement {
        let text = match session.wakes_at_ms() {
            Some(at) => format!(
                "Sleeping until {}. A message wakes it earlier. The scheduled prompt still arrives.",
                crate::picker::wake_time(at, crate::app::sidebar::unix_now())
            ),
            None => "This session is unloaded. A message wakes it.".into(),
        };
        let note = div()
            .debug_selector({
                let text = text.clone();
                move || format!("session-sleeping:{text}")
            })
            .text_sm()
            .text_color(tokens::muted_text(cx))
            .child(text);
        crate::app::rows::column(note).into_any_element()
    }
}
