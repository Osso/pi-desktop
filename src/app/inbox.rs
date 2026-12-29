//! The inbox, opened from the sidebar's Inbox button in place of the
//! transcript: open `ask_questions` requests for the user from every machine
//! behind the hub ([`crate::server::Hosts::inbox`]), then idle server
//! sessions ([`crate::server::Hosts::idle_sessions`]). A question's click
//! opens its form; its answer goes to the question's machine as
//! `answer_question`, without opening the session. An idle session's click
//! opens it and shows its last reply and the prompt box; a prompt sent there
//! returns to the list.

mod list;

use gpui_kit::component::notification::Notification;
use gpui_kit::component::{WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{ChatView, InboxOpen, View, rows, sidebar};
use crate::server::{DismissedSessions, InboxState};
use crate::theme::tokens;
use crate::transcript::Row;

enum IdleDismissal {
    ThisTurn,
    Always,
}

impl ChatView {
    /// The sidebar's Inbox button: show the inbox in place of the transcript,
    /// back to its list from an open question, or close it.
    pub(super) fn toggle_inbox_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inbox_cursor = self.inbox_entry().cloned();
        if !self.inbox_shown() {
            self.inbox_scroll = ScrollHandle::new();
        }
        self.leave_new_session_start();
        self.view = match self.view {
            View::Inbox { open: Some(_) } => View::Inbox { open: None },
            View::Inbox { open: None } => View::Transcript,
            _ => View::Inbox { open: None },
        };
        if matches!(self.view, View::Transcript) && self.picker.is_none() {
            self.focus_questions(window, cx);
        }
        cx.notify();
    }

    /// Ctrl+, and the sidebar's Settings entry.
    pub(super) fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        if matches!(self.view, View::Settings) {
            self.close_settings(cx);
            return;
        }
        self.leave_new_session_start();
        self.view = View::Settings;
        cx.notify();
    }

    /// The idle session opened from the inbox: where it is, its last reply
    /// and the prompt box.
    pub(super) fn render_inbox_session(
        &self,
        show_composer: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let selected = self.inbox_session()?;
        let host = &self.hosts.list[selected.host];
        let label = host
            .session(&selected.session_id)
            .map_or_else(|| selected.session_id.clone(), |s| s.label());
        let source = format!("From {} · {label}", host.host_id);
        let reply = match self.session.loading {
            true => None,
            false => self.render_last_reply(cx),
        };
        let note = match (self.session.loading, reply.is_some()) {
            (true, _) => Some("Loading…"),
            (false, false) => Some("No reply yet."),
            (false, true) => None,
        };
        Some(
            v_flex()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens::muted_text(cx))
                        .child(source),
                )
                .children(note.map(|note| {
                    div()
                        .text_sm()
                        .text_color(tokens::muted_text(cx))
                        .child(note)
                }))
                .children(reply.map(|reply| {
                    div()
                        .id("inbox-session-reply")
                        .max_h(window.viewport_size().height * 0.4)
                        .overflow_y_scroll()
                        .child(reply)
                }))
                .children(self.render_worker_stopped(cx))
                .when(show_composer && !self.needs_resume(), |el| {
                    el.child(self.render_composer(window, cx))
                })
                .into_any_element(),
        )
    }

    /// The open session's last assistant text, as the transcript shows it.
    fn render_last_reply(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rows = self.shown().rows();
        let ix = rows.iter().rposition(|row| matches!(row, Row::Text(_)))?;
        let markdown = self.row_display.markdown.get(ix)?.as_ref();
        let row_cx = self.row_context(rows, cx);
        Some(super::rows::render_row(
            ix, &rows[ix], markdown, &row_cx, cx,
        ))
    }

    /// "From <machine> · <session>" above an inbox question's form.
    pub(super) fn inbox_source(&self, host: usize, question_id: &str) -> String {
        let Some(item) = self.hosts.inbox_question(host, question_id) else {
            return String::new();
        };
        let note = match item.state {
            InboxState::Offline => " (machine offline: answer when it is back)",
            InboxState::Unavailable => " (escalated question store is offline)",
            _ => "",
        };
        format!("From {} · {}{note}", item.host_id, item.session)
    }

    /// The dismissals saved on this computer; an unreadable file is logged
    /// and dismissals then last for this run only.
    pub(super) fn load_dismissed_sessions(&mut self) {
        let Some(path) = DismissedSessions::default_path() else {
            return;
        };
        match DismissedSessions::load(path) {
            Ok(dismissed) => self.hosts.dismissed = dismissed,
            Err(err) => log::error!("inbox dismissals: {err:#}"),
        }
    }

    /// Hiding the idle row also closes its panel, but never stops the worker.
    fn dismiss_idle_session(
        &mut self,
        item: &crate::server::IdleSession,
        scope: IdleDismissal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = match scope {
            IdleDismissal::ThisTurn => self.hosts.dismiss_idle_session(item),
            IdleDismissal::Always => self.hosts.dismissed.ignore(item),
        };
        if let Err(err) = saved {
            let message = format!("Could not save the inbox dismissal: {err:#}");
            log::warn!("{message}");
            window.push_notification(Notification::error(message), cx);
        }
        if matches!(self.inbox_entry(), Some(InboxOpen::Session(host, id)) if *host == item.host && *id == item.session_id)
        {
            self.leave_new_session_start();
            self.view = View::Inbox { open: None };
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
