//! Window keys: Esc handling, typing into the composer, focus after navigation, and Stop.

use super::*;

impl ChatView {
    /// Esc twice within 500 ms on an idle session with an empty composer
    /// opens the rollback picker, as in the TUI. True on the second Esc.
    pub(super) fn on_idle_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let idle = self.session.selected.is_some()
            && !self.body_view()
            && self.questions.is_none()
            && self.input.read(cx).value().trim().is_empty();
        let now = std::time::Instant::now();
        let double = self
            .rollback_state
            .last_escape
            .is_some_and(|at| now.duration_since(at) < std::time::Duration::from_millis(500));
        self.rollback_state.last_escape = (idle && !double).then_some(now);
        if idle && double {
            self.request_rollback_picker(cx);
        }
        idle && double
    }

    pub(super) fn restore_focus_after_navigation(
        &mut self,
        show_composer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !std::mem::take(&mut self.composer.focus_after_navigation) || !show_composer {
            return;
        }
        if self.composer_pending() || self.needs_resume() {
            return;
        }
        if self.questions.is_some() || self.session.dialog.is_some() || self.picker.is_some() {
            return;
        }
        if !self.image_viewer.is_open() {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// The composer belongs to a session: none open, or an inbox question
    /// shown, has no prompt box. An idle session opened from the inbox takes
    /// prompts there.
    pub(super) fn composer_visible(&self) -> bool {
        // A question opened from the Inbox replaces the prompt box; the open
        // session's own question listed by the server does not.
        self.session.selected.is_some()
            && self.inbox_open().is_none()
            && (!self.body_view() || self.inbox_session().is_some())
            && !self.session.loading
    }

    /// Typing while the keyboard is elsewhere (the transcript, a click on
    /// the window) goes to the prompt box, which takes the focus. Panels
    /// with their own fields (questions, dialogs, pickers) keep it.
    pub(super) fn type_into_composer(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &keystroke.modifiers;
        let Some(text) = keystroke.key_char.as_deref() else {
            return false;
        };
        if m.control || m.alt || m.platform || text.chars().any(char::is_control) {
            return false;
        }
        if self
            .summary
            .edit
            .as_ref()
            .is_some_and(|edit| !edit.is_editable())
        {
            return false;
        }
        let composer_shown = self.composer_visible()
            && !self.needs_resume()
            && !self.composer_pending()
            && self.questions.is_none()
            && self.session.dialog.is_none()
            && self.picker.is_none();
        if !composer_shown || self.input.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        let text = text.to_owned();
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.insert(text, window, cx);
        });
        true
    }

    /// The window's keys, ahead of every panel's own (the capture phase
    /// runs from the root). Esc closes the sessions list or the inbox shown
    /// in place of the transcript, then the command output cards, then
    /// cancels the extension dialog or closes the picker;
    /// else it aborts the branch summary or the running turn, as in the
    /// TUI. True when handled.
    pub(super) fn on_window_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let escape = keystroke.key == "escape";
        if self.image_viewer.is_open() {
            if escape {
                self.close_image(window, cx);
                return true;
            }
            return self
                .task_image_zoom()
                .is_none_or(|zoom| zoom.key(keystroke, window));
        }
        if self.tasks.focused(window, cx) {
            return false;
        }
        if matches!(self.view, super::View::Walkthrough(_)) {
            if escape {
                self.back_to_conversation(cx);
            }
            return escape;
        }
        if self.on_inbox_key(keystroke, window, cx)
            || self.on_sessions_key(keystroke, window, cx)
            || (escape && self.close_body_view(window, cx))
            || self.on_questions_key(keystroke, window, cx)
            || (escape && self.on_escape(window, cx))
        {
            return true;
        }
        self.on_page_key(keystroke, window, cx) || self.type_into_composer(keystroke, window, cx)
    }

    /// A key pressed while the keyboard is on a reply's text view that is no
    /// longer drawn (it scrolled out of the list) reaches no view, so PageUp and typing did nothing until a click in
    /// the composer. Give the keyboard back to the window root and handle
    /// the key as a window key. True when handled.
    pub(super) fn on_stray_focus_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.root_focus.contains_focused(window, cx) {
            return false;
        }
        // Virtualized editors keep focus and drafts, but receive no page actions.
        let editor_focused =
            |input: &Entity<TextareaState>| input.read(cx).focus_handle(cx).is_focused(window);
        if editor_focused(&self.input)
            || self
                .questions
                .as_ref()
                .is_some_and(|panel| panel.inputs.iter().any(editor_focused))
        {
            return self.on_page_key(keystroke, window, cx);
        }
        let on_reply = self
            .row_display
            .markdown
            .iter()
            .flatten()
            .any(|reply| reply.read(cx).focus_handle().is_focused(window));
        if !on_reply {
            return false;
        }
        self.root_focus.focus(window, cx);
        if !self.on_window_key(keystroke, window, cx) {
            // The bindings of this event were already looked up from the old focus.
            let keystroke = keystroke.clone();
            window.defer(cx, move |window, cx| {
                // Not `dispatch_keystroke`: it types the name of a key without a character,
                // as "platform" for a tap of Super.
                let event = KeyDownEvent {
                    keystroke,
                    is_held: false,
                    prefer_character_input: false,
                };
                window.dispatch_event(gpui_kit::PlatformInput::KeyDown(event), cx);
            });
        }
        true
    }

    /// Esc after the window-level views: cancel the dialog, close the picker,
    /// abort the branch summary or the turn, else the idle action.
    pub(super) fn on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.session.dialog.is_some() {
            self.cancel_dialog(window, cx);
        } else if self.picker.is_some() {
            self.close_picker(window, cx);
        } else if self.cancel_summary_edit(false, cx) {
            self.sync_summary_edit(window, cx);
        } else if self.summary.summarizing {
            self.send(json!({"type": "abort_branch_summary"}), cx);
        } else if self.session.main.is_running() {
            self.abort(cx);
        } else {
            return self.on_idle_escape(cx);
        }
        true
    }

    /// Stop (Esc or the Stop button): the queued messages come back to the
    /// composer, then the turn stops.
    pub(super) fn abort(&mut self, cx: &mut Context<Self>) {
        for command in self.composer.queue.stop_commands() {
            self.send(command, cx);
        }
    }
}
