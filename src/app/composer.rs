//! Above the composer: slash-command suggestions, and the pending steering and
//! follow-up queue as bubbles at the end of the transcript. Alt+Enter queues a follow-up, as in the TUI.

use std::process::Command;
use std::thread;

use futures::channel::oneshot;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::TextareaState;
use gpui_kit::*;
use gpui_widgets::{Palette, list_row};
use serde_json::{Value, json};

use super::ChatView;
use super::hosts::Selected;
use crate::theme::tokens;

pub(super) mod restart;
mod state;
mod steers;
pub(super) use state::{ComposerState, Draft};
use state::{merge_attachments, switch_draft};
pub(super) use steers::Steered;

/// When the agent takes a message it has not read yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Pending {
    Steer,
    FollowUp,
}

#[derive(Debug)]
struct QueuedMessage {
    text: String,
    sent_at_ms: Option<i64>,
}

/// Messages pi holds until the agent can take them (`queue_update`).
#[derive(Debug, Default)]
pub(super) struct Queue {
    steering: Vec<QueuedMessage>,
    follow_up: Vec<QueuedMessage>,
}

impl Queue {
    /// Every held message, in delivery order, with its optional Unix send time in milliseconds.
    pub(super) fn pending(&self) -> impl Iterator<Item = (Pending, String, Option<i64>)> {
        let steering = self
            .steering
            .iter()
            .map(|message| (Pending::Steer, message));
        let follow_up = self
            .follow_up
            .iter()
            .map(|message| (Pending::FollowUp, message));
        steering
            .chain(follow_up)
            .map(|(kind, message)| (kind, message.text.clone(), message.sent_at_ms))
    }

    /// The queue a `queue_update` event reports.
    pub(super) fn from_update(event: &Value) -> Self {
        Self {
            steering: parse_queue(&event["steering"], &event["steeringSentAtMs"]),
            follow_up: parse_queue(&event["followUp"], &event["followUpSentAtMs"]),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.steering.is_empty() && self.follow_up.is_empty()
    }

    /// New queue entries confirm submission; repeated snapshots do not.
    fn additions<'a>(&'a self, previous: &Self) -> Vec<(bool, &'a str)> {
        let mut added = Vec::new();
        for (follow_up, old, new) in [
            (false, &previous.steering, &self.steering),
            (true, &previous.follow_up, &self.follow_up),
        ] {
            let mut counts = std::collections::HashMap::new();
            for message in old {
                *counts.entry(message.text.as_str()).or_insert(0usize) += 1;
            }
            for message in new {
                let text = message.text.as_str();
                match counts.get_mut(text) {
                    Some(remaining) if *remaining > 0 => *remaining -= 1,
                    _ => added.push((follow_up, text)),
                }
            }
        }
        added
    }

    /// What Stop sends. pi's `abort` drops the queued messages, so as in the
    /// TUI they come back first: `clear_queue`, whose response puts them in
    /// the composer.
    pub(super) fn stop_commands(&self) -> Vec<Value> {
        let clear = (!self.is_empty()).then(|| json!({"type": "clear_queue"}));
        clear
            .into_iter()
            .chain([json!({"type": "abort"})])
            .collect()
    }
}

fn parse_queue(items: &Value, sent_times: &Value) -> Vec<QueuedMessage> {
    let Some(items) = items.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let text = item.as_str()?.to_owned();
            let sent_at_ms = sent_times.get(index).and_then(Value::as_i64);
            Some(QueuedMessage { text, sent_at_ms })
        })
        .collect()
}

fn queue_texts(items: &Value) -> impl Iterator<Item = &str> {
    items
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// The composer text for a `clear_queue` response: the steering, then the
/// follow-up messages, a blank line apart.
pub(super) fn queued_text(data: &Value) -> String {
    queue_texts(&data["steering"])
        .chain(queue_texts(&data["followUp"]))
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(super) struct Submission {
    pub id: String,
    /// The session it was sent to; a reply after leaving it returns the text there.
    pub owner: Option<Selected>,
    pub text: String,
    /// How many equal messages a child's transcript has once this one arrives.
    pub arrives_as: usize,
    pub message: super::attach::WaitingSend,
}

struct InterruptedPrompt {
    send: Submission,
    previous_matches: usize,
}

/// Text to show in the composer, including for a file-only message.
pub(super) fn waiting_label(waiting: &super::attach::WaitingSend) -> &str {
    match waiting.typed.as_str() {
        "" => waiting
            .files
            .first()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or_default(),
        typed => typed,
    }
}

impl ChatView {
    pub(super) fn pending_prompts(&self) -> impl Iterator<Item = &super::attach::WaitingSend> {
        let agent = self.session.child.as_ref().map(|child| &child.id);
        let interrupted = self
            .session
            .selected
            .as_ref()
            .and_then(|owner| self.composer.interrupted.get(owner));
        self.composer
            .left_sends
            .iter()
            .filter(|send| send.owner == self.session.selected)
            .chain(interrupted.map(|pending| &pending.send))
            .chain(&self.composer.sending)
            .map(|s| &s.message)
            .chain(&self.composer.waiting)
            .filter(move |message| message.agent.as_ref() == agent)
    }

    pub(super) fn composer_pending(&self) -> bool {
        self.pending_prompts().next().is_some()
    }

    pub(super) fn restore_submission(&mut self, message: super::attach::WaitingSend) {
        self.restore_to_composer(message.typed);
        self.composer.files =
            merge_attachments(message.files, std::mem::take(&mut self.composer.files));
    }

    pub(super) fn interrupt_submissions(&mut self) {
        for send in std::mem::take(&mut self.composer.sending) {
            let Some(owner) = send.owner.clone().filter(|_| send.message.agent.is_none()) else {
                self.restore_submission(send.message);
                continue;
            };
            // The composer permits only one outstanding main prompt per session.
            let previous_matches = self.session.main.count_prompts(&send.text);
            self.composer.interrupted.insert(
                owner,
                InterruptedPrompt {
                    send,
                    previous_matches,
                },
            );
        }
    }

    pub(super) fn resolve_interrupted_prompt(&mut self, has_history: bool) {
        let Some(owner) = &self.session.selected else {
            return;
        };
        let Some(pending) = self.composer.interrupted.remove(owner) else {
            return;
        };
        if has_history
            && self.session.main.count_prompts(&pending.send.text) > pending.previous_matches
        {
            self.release_submission_files(pending.send);
        } else {
            self.restore_left_send(pending.send);
        }
    }

    fn confirm_submission(&mut self, ix: usize) {
        let send = self.composer.sending.remove(ix);
        self.hold_steer(&send);
        self.release_submission_files(send);
    }

    fn release_submission_files(&mut self, send: Submission) {
        if send.owner != self.composer.draft_owner {
            let Some(owner) = send.owner else { return };
            let Some(draft) = self.composer.drafts.get_mut(&owner) else {
                return;
            };
            for file in send.message.files {
                if !draft.files.contains(&file) {
                    draft.uploads.remove(&file);
                }
            }
            if draft.is_empty() {
                self.composer.drafts.remove(&owner);
            }
            return;
        }
        for file in send.message.files {
            let still_used = self.composer.files.contains(&file)
                || self
                    .composer
                    .waiting
                    .iter()
                    .chain(self.composer.sending.iter().map(|s| &s.message))
                    .any(|message| message.files.contains(&file));
            if !still_used {
                self.composer.uploads.remove(&file);
            }
        }
    }

    /// Transcript echoes have no queue; queue updates must match the requested delivery mode.
    pub(super) fn confirm_echo(&mut self, text: &str, follow_up: Option<bool>) {
        if let Some(ix) = self.composer.sending.iter().position(|s| {
            s.message.agent.is_none()
                && s.text == text
                && follow_up.is_none_or(|mode| mode == s.message.follow_up)
        }) {
            self.confirm_submission(ix);
        }
    }

    pub(super) fn on_submission_response(&mut self, event: &Value) {
        if event["type"] != "response" {
            return;
        }
        let Some(ix) = self
            .composer
            .sending
            .iter()
            .position(|s| event["id"] == s.id)
        else {
            return;
        };
        if event["success"] != true {
            let pending = self.composer.sending.remove(ix);
            self.restore_submission(pending.message);
        } else {
            // Pi confirms acceptance before it streams the transcript.
            self.confirm_submission(ix);
        }
    }

    /// pi answered a send after its session was left: a rejection returns the
    /// text and files to that session's draft.
    pub(super) fn left_send_answered(&mut self, response: &Value, cx: &mut Context<Self>) {
        let Some(ix) = self
            .composer
            .left_sends
            .iter()
            .position(|s| response["id"] == s.id)
        else {
            return;
        };
        let send = self.composer.left_sends.remove(ix);
        if response["success"] == true {
            self.hold_steer(&send);
            self.release_submission_files(send);
        } else {
            if send.message.agent.is_some() {
                let reason = response["error"].as_str().unwrap_or("unknown error");
                self.report_unsent_steer(reason, cx);
            }
            self.restore_left_send(send);
        }
    }

    /// Detach drops unsent commands. A lost connection drops outstanding receipts.
    pub(super) fn recover_unanswered_sends(&mut self) {
        for send in std::mem::take(&mut self.composer.left_sends) {
            if send
                .owner
                .as_ref()
                .is_some_and(|owner| self.hosts.awaiting_rpc(owner.host, &send.id))
            {
                self.composer.left_sends.push(send);
            } else {
                self.restore_left_send(send);
            }
        }
    }

    fn restore_left_send(&mut self, send: Submission) {
        let Some(owner) = send.owner else {
            return;
        };
        let message = send.message;
        if self.composer.draft_owner.as_ref() == Some(&owner) {
            self.composer.files =
                merge_attachments(message.files, std::mem::take(&mut self.composer.files));
        } else {
            let draft = self.composer.drafts.entry(owner.clone()).or_default();
            draft.files = merge_attachments(message.files, std::mem::take(&mut draft.files));
        }
        self.restore_to_draft(Some(owner), message.typed);
    }

    /// `queue_update` and the `get_commands` response; false for other events.
    pub(super) fn on_composer_event(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        match (event["type"].as_str(), event["command"].as_str()) {
            (Some("queue_update"), _) => {
                let next = Queue::from_update(event);
                for (follow_up, text) in next.additions(&self.composer.queue) {
                    self.confirm_echo(text, Some(follow_up));
                }
                self.composer.queue = next;
                true
            }
            (Some("response"), Some("get_commands")) if event["success"] == true => {
                let Some(commands) = event["data"]["commands"].as_array() else {
                    self.notice("get_commands returned no commands array".into(), true, cx);
                    return true;
                };
                let text = self.input.read(cx).value();
                self.composer.suggestion = self.composer.commands.reload_selection(
                    commands,
                    text.trim_start(),
                    self.composer.suggestion,
                );
                true
            }
            _ => false,
        }
    }

    /// Alt+Up: move the pending queue back into the composer.
    pub(super) fn dequeue(&mut self, cx: &mut Context<Self>) {
        if !self.composer.queue.is_empty() {
            self.send(json!({"type": "clear_queue"}), cx);
        }
    }

    /// Put `text` in front of the composer's text at the next render (needs the window).
    pub(super) fn restore_to_composer(&mut self, text: String) {
        self.restore_to_draft(self.session.selected.clone(), text);
    }

    /// Put `text` in front of `owner`'s draft when that draft next renders.
    pub(super) fn restore_to_draft(&mut self, owner: Option<Selected>, text: String) {
        if text.is_empty() {
            return;
        }
        let pending = self.composer.composer_restores.entry(owner).or_default();
        if !pending.is_empty() {
            pending.push_str("\n\n");
        }
        pending.push_str(&text);
    }

    /// When another session opened, keep the composer text with the session
    /// it was typed for and show the new session's draft.
    pub(super) fn swap_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.session.selected.clone();
        if open == self.composer.draft_owner {
            return;
        }
        let current = self.take_current_draft(cx);
        let owner = std::mem::replace(&mut self.composer.draft_owner, open.clone());
        let draft = switch_draft(&mut self.composer.drafts, owner, open, current);
        self.composer.files = draft.files;
        self.composer.uploads = draft.uploads;
        self.upload_carried_files(cx);
        self.set_draft_input(draft.text, draft.selections, window, cx);
    }

    fn set_draft_input(
        &self,
        text: String,
        selections: state::EditorSelections,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |input, cx| {
            if selections.is_empty() {
                set_value_at_end(input, text, window, cx);
            } else {
                input.set_value(text, window, cx);
                input.set_selections(selections, cx);
            }
        });
    }

    /// Messages waiting for file copies belong before the current input in the outgoing draft.
    fn take_current_draft(&mut self, cx: &App) -> Draft {
        let mut draft = Draft::default();
        for waiting in self.composer.waiting.drain(..) {
            draft.append_text(&waiting.typed);
            draft.files = merge_attachments(draft.files, waiting.files);
        }
        draft.append_text(&self.input.read(cx).value());
        draft.files = merge_attachments(draft.files, std::mem::take(&mut self.composer.files));
        draft.uploads = std::mem::take(&mut self.composer.uploads);
        draft
    }

    pub(super) fn apply_composer_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.summary.edit.is_some() {
            return;
        }
        let Some(text) = self
            .composer
            .composer_restores
            .remove(&self.composer.draft_owner)
        else {
            return;
        };
        let current = self.input.read(cx).value();
        let value = if current.trim().is_empty() {
            text
        } else {
            format!("{text}\n\n{current}")
        };
        // A queue or submission reply restores text, not keyboard focus.
        self.input
            .update(cx, |input, cx| set_value_at_end(input, value, window, cx));
    }

    /// Both Enter modes run a bare /archive immediately, even if a file is still uploading.
    pub(super) fn submit_message(
        &mut self,
        message: super::attach::WaitingSend,
        cx: &mut Context<Self>,
    ) {
        if self.session.child.is_none() && message.files.is_empty() && message.typed == "/archive" {
            if let Err(error) = self.abort_and_archive(cx) {
                self.notice(error, true, cx);
                self.restore_to_composer(message.typed);
            }
            return;
        }
        self.copy_changed_files_again(&message.files, cx);
        self.composer.waiting.push_back(message);
        self.send_copied(cx);
    }

    fn abort_and_archive(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        // The archive extension requests shutdown; RPC waits for streaming to end before quitting.
        self.queue_rpc(json!({"type": "abort"}), cx)?;
        self.queue_rpc(json!({"type": "prompt", "message": "/archive"}), cx)
    }

    pub(super) fn clear_submitted_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.history = None;
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// Alt+Enter: queue the composer text until the agent finishes.
    pub(super) fn submit_follow_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.summary.edit.is_some() || self.wait_for_email(true, cx) {
            return;
        }
        let typed = self.input.read(cx).value().trim().to_owned();
        if self.composer_pending()
            || (typed.is_empty() && self.composer.files.is_empty())
            || self.session.child.is_some()
            || self.wake_to_submit(cx)
        {
            return;
        }
        self.clear_submitted_draft(window, cx);
        let files = std::mem::take(&mut self.composer.files);
        self.submit_message(
            super::attach::WaitingSend {
                agent: None,
                typed,
                files,
                follow_up: true,
            },
            cx,
        );
    }

    /// Run the configured external editor and restore its text to the composer.
    pub(super) fn open_external_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.summary.edit.is_some() {
            return;
        }
        let Some(owner) = self.composer.draft_owner.clone() else {
            return;
        };
        let (program, arguments) = match configured_editor() {
            Ok(command) => command,
            Err(error) => {
                self.notice(error, true, cx);
                return;
            }
        };
        let initial = self.input.read(cx).value().to_string();
        let editor_file = match write_external_editor_file(&initial) {
            Ok(path) => path,
            Err(error) => {
                self.notice(error, true, cx);
                return;
            }
        };
        let (sender, receiver) = oneshot::channel();
        let spawn = thread::Builder::new()
            .name("pi-external-editor".into())
            .spawn(move || {
                let result = run_external_editor(&program, arguments, &editor_file);
                if let Err(error) = editor_file.close() {
                    log::warn!("could not remove external editor draft: {error}");
                }
                let _ = sender.send(result);
            });
        if let Err(error) = spawn {
            self.notice(
                format!("Could not start the external editor: {error}"),
                true,
                cx,
            );
            return;
        }

        self.receive_editor_result(owner, initial, receiver, window, cx);
    }

    /// Replace the text the external editor got; text changed since then stays,
    /// and the editor's text goes in front of it.
    pub(super) fn apply_editor_text(
        &mut self,
        owner: Selected,
        initial: &str,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The editor's text comes without its final newline.
        if text == initial.strip_suffix('\n').unwrap_or(initial) {
            return;
        }
        if self.composer.draft_owner.as_ref() == Some(&owner) {
            if self.input.read(cx).value() == initial {
                self.input
                    .update(cx, |input, cx| set_value_at_end(input, text, window, cx));
                return;
            }
        } else {
            let draft = self.composer.drafts.entry(owner.clone()).or_default();
            if draft.text == initial {
                draft.text = text;
                return;
            }
        }
        self.restore_to_draft(Some(owner), text);
        let kept = "The prompt changed while the external editor was open. Both texts are in the prompt box.";
        self.notice(kept.into(), false, cx);
    }

    pub(super) fn receive_editor_result(
        &self,
        owner: Selected,
        initial: String,
        receiver: oneshot::Receiver<Result<String, String>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity();
        let handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let Ok(result) = receiver.await else {
                return;
            };
            if let Err(error) = handle.update(cx, |_, window, cx| {
                view.update(cx, |this, cx| match result {
                    Ok(text) => this.apply_editor_text(owner, &initial, text, window, cx),
                    Err(error) => this.notice(error, true, cx),
                });
            }) {
                log::warn!("return external editor text to composer: {error}");
            }
        })
        .detach();
    }

    /// Up/Down in an empty composer, or one showing a recalled prompt, step
    /// through this session's earlier prompts, as in the TUI; true when handled.
    pub(super) fn recall_prompt(
        &mut self,
        older: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.summary.edit.is_some() {
            return false;
        }
        let draft = self.input.read(cx).text();
        let empty = draft.len() == 0;
        if self.composer.history.is_none() && (!empty || !older) {
            return false;
        }
        let prompts: Vec<_> = self.session.main.typed_prompts().collect();
        let browsing = self
            .composer
            .history
            .filter(|ix| prompts.get(*ix).is_some_and(|prompt| draft == *prompt));
        if browsing.is_none() && !empty {
            return false;
        }
        let Some(step) = history_step(prompts.len(), browsing, older) else {
            return false;
        };
        let text = step.map(|ix| prompts[ix].to_owned()).unwrap_or_default();
        self.composer.history = step;
        self.input
            .update(cx, |input, cx| set_value_at_end(input, text, window, cx));
        true
    }

    /// Complete an active `/command` token instead of submitting.
    pub(super) fn complete_command(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.summary.edit.is_some() {
            return false;
        }
        let text = self.input.read(cx).value();
        let completed = self
            .composer
            .commands
            .complete(text.trim_start(), self.composer.suggestion.unwrap_or(0));
        let Some(completed) = completed else {
            return false;
        };
        self.insert_completion(completed, window, cx);
        true
    }

    fn insert_completion(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| set_value_at_end(input, text, window, cx));
        self.composer.suggestion = None;
    }

    /// While slash-command suggestions show in the focused prompt box:
    /// Up/Down move the highlight, Tab completes the highlighted one. True
    /// when handled.
    pub(super) fn on_suggestion_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.summary.edit.is_some() {
            return false;
        }
        let key = keystroke.key.as_str();
        if !matches!(key, "up" | "down" | "tab") {
            return false;
        }
        let m = &keystroke.modifiers;
        if m.control || m.alt || m.platform || m.shift {
            return false;
        }
        if !self.input.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        let text = self.input.read(cx).value();
        let matches = self.composer.commands.suggestions(text.trim_start());
        let count = matches.len();
        if count == 0 {
            return key == "tab" && text.is_empty() && self.tasks.focus_actions(window, cx);
        }
        let highlighted = self.composer.suggestion.unwrap_or(0).min(count - 1);
        match key {
            "down" => self.composer.suggestion = Some((highlighted + 1) % count),
            "up" => self.composer.suggestion = Some((highlighted + count - 1) % count),
            _ => self.insert_completion(matches[highlighted].completion(), window, cx),
        }
        cx.notify();
        true
    }

    /// A click on a suggestion: complete it.
    fn pick_suggestion(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.body_view() || self.summary.edit.is_some() {
            return;
        }
        let text = self.input.read(cx).value();
        let matches = self.composer.commands.suggestions(text.trim_start());
        if let Some(command) = matches.iter().find(|command| command.name == name) {
            self.insert_completion(command.completion(), window, cx);
        }
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub(super) fn render_suggestions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.summary.edit.is_some() {
            return None;
        }
        let theme = cx.theme();
        let text = self.input.read(cx).value();
        // A trailing space ends completion: `/loop ` shows no suggestions.
        let suggestions = self.composer.commands.suggestions(text.trim_start());
        let highlighted = self
            .composer
            .suggestion
            .unwrap_or(0)
            .min(suggestions.len().saturating_sub(1));
        let palette = Palette::of(cx);
        let lines: Vec<AnyElement> = suggestions
            .iter()
            .enumerate()
            .map(|(ix, c)| {
                let name = c.name.clone();
                let id = SharedString::from(format!("command-suggestion-{name}"));
                list_row(id, &palette, format!("/{}", c.name), ix == highlighted)
                    .debug_selector(|| format!("command-suggestion-{}", c.name))
                    .aria_description(c.description.clone())
                    .gap_3()
                    .px_1()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick_suggestion(&name, window, cx)
                    }))
                    .child(
                        div()
                            .flex_none()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.foreground)
                            .child(format!("/{}", c.name)),
                    )
                    .child(
                        div()
                            .text_color(match ix == highlighted {
                                true => theme.foreground.opacity(0.8),
                                false => tokens::muted_text(cx),
                            })
                            .truncate()
                            .child(c.description.clone()),
                    )
                    .into_any_element()
            })
            .collect();
        if lines.is_empty() {
            return None;
        }
        Some(
            super::header::panel(cx)
                .py_2()
                .gap_1()
                .text_sm()
                .children(lines)
                .into_any_element(),
        )
    }
}

fn configured_editor() -> Result<(String, Vec<String>), String> {
    let editor = std::env::var("VISUAL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .ok_or_else(|| "Set VISUAL or EDITOR to use the external editor".to_owned())?;
    let mut parts = editor.split_whitespace();
    let program = parts
        .next()
        .ok_or_else(|| "The configured external editor command is empty".to_owned())?;
    Ok((program.to_owned(), parts.map(str::to_owned).collect()))
}

fn write_external_editor_file(text: &str) -> Result<tempfile::TempPath, String> {
    super::temp_file::write_private_file(
        &std::env::temp_dir(),
        "pi-desktop-editor-",
        "md",
        text.as_bytes(),
    )
    .map_err(|error| format!("Could not write external editor draft: {error}"))
}

fn run_external_editor(
    program: &str,
    arguments: Vec<String>,
    path: &std::path::Path,
) -> Result<String, String> {
    let status = Command::new(program)
        .args(arguments)
        .arg(path)
        .status()
        .map_err(|error| format!("Could not start external editor `{program}`: {error}"))?;
    if !status.success() {
        return Err(format!("External editor exited with {status}"));
    }
    let mut text = std::fs::read_to_string(path)
        .map_err(|error| format!("Could not read editor file {}: {error}", path.display()))?;
    // Like the TUI, drop one final newline so the caret stays on the last line.
    if text.ends_with('\n') {
        text.pop();
    }
    Ok(text)
}

/// One Up (`older`) or Down step through `len` earlier prompts from
/// `browsing`, the one shown now: `None` when the key is not for history,
/// `Some(None)` to clear the composer, `Some(Some(ix))` to show prompt `ix`.
fn history_step(len: usize, browsing: Option<usize>, older: bool) -> Option<Option<usize>> {
    match (browsing, older) {
        (None, true) => len.checked_sub(1).map(Some),
        (None, false) => None,
        (Some(ix), true) => Some(Some(ix.saturating_sub(1))),
        (Some(ix), false) if ix + 1 < len => Some(Some(ix + 1)),
        (Some(_), false) => Some(None),
    }
}

/// Replace the composer text with the caret after it: `set_value` leaves
/// the caret at the start, where typing would prepend.
pub(super) fn set_value_at_end(
    input: &mut TextareaState,
    value: String,
    window: &mut Window,
    cx: &mut Context<TextareaState>,
) {
    let end = value.len();
    input.set_value(value, window, cx);
    input.set_selected_range(end..end, cx);
}

#[cfg(test)]
mod tests;
