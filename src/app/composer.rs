//! Above the composer: slash-command suggestions and the pending steering and
//! follow-up queue. Alt+Enter queues a follow-up, as in the TUI.

use std::path::PathBuf;
use std::process::Command;
use std::thread;

use futures::channel::oneshot;
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use super::attach::Uploads;
use super::hosts::Selected;
use crate::theme::tokens;

#[derive(Default)]
pub(super) struct Draft {
    text: String,
    pub(super) files: Vec<PathBuf>,
    pub(super) uploads: Uploads,
}

/// Messages pi holds until the agent can take them (`queue_update`).
#[derive(Debug, Default)]
pub(super) struct Queue {
    steering: Vec<String>,
    follow_up: Vec<String>,
}

impl Queue {
    /// The queue a `queue_update` event reports.
    fn from_update(event: &Value) -> Self {
        Self {
            steering: queue_texts(&event["steering"]).map(str::to_owned).collect(),
            follow_up: queue_texts(&event["followUp"]).map(str::to_owned).collect(),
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
            for text in old {
                *counts.entry(text.as_str()).or_insert(0usize) += 1;
            }
            for text in new {
                let count = counts.entry(text.as_str()).or_default();
                if *count == 0 {
                    added.push((follow_up, text.as_str()));
                } else {
                    *count -= 1;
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
    pub text: String,
    pub message: super::attach::WaitingSend,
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
        let agent = self.child.as_ref().map(|child| &child.id);
        self.sending
            .iter()
            .map(|s| &s.message)
            .chain(&self.waiting)
            .filter(move |message| message.agent.as_ref() == agent)
    }

    pub(super) fn composer_pending(&self) -> bool {
        self.pending_prompts().next().is_some()
    }

    pub(super) fn restore_submission(&mut self, message: super::attach::WaitingSend) {
        self.restore_to_composer(message.typed);
        self.attachments = merge_attachments(message.files, std::mem::take(&mut self.attachments));
    }

    fn confirm_submission(&mut self, ix: usize) {
        for file in self.sending.remove(ix).message.files {
            let still_used = self.attachments.contains(&file)
                || self
                    .waiting
                    .iter()
                    .chain(self.sending.iter().map(|s| &s.message))
                    .any(|message| message.files.contains(&file));
            if !still_used {
                self.uploads.remove(&file);
            }
        }
    }

    /// Transcript echoes have no queue; queue updates must match the requested delivery mode.
    pub(super) fn confirm_echo(&mut self, text: &str, follow_up: Option<bool>) {
        if let Some(ix) = self.sending.iter().position(|s| {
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
        let Some(ix) = self.sending.iter().position(|s| event["id"] == s.id) else {
            return;
        };
        if event["success"] != true {
            let pending = self.sending.remove(ix);
            self.restore_submission(pending.message);
        } else {
            // Pi confirms acceptance before it streams the transcript.
            self.confirm_submission(ix);
        }
    }

    /// `queue_update` and the `get_commands` response; false for other events.
    pub(super) fn on_composer_event(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        match (event["type"].as_str(), event["command"].as_str()) {
            (Some("queue_update"), _) => {
                let next = Queue::from_update(event);
                for (follow_up, text) in next.additions(&self.queue) {
                    self.confirm_echo(text, Some(follow_up));
                }
                self.queue = next;
                true
            }
            (Some("response"), Some("get_commands")) if event["success"] == true => {
                let Some(commands) = event["data"]["commands"].as_array() else {
                    self.notice("get_commands returned no commands array".into(), true, cx);
                    return true;
                };
                let text = self.input.read(cx).value();
                self.suggestion =
                    self.commands
                        .reload_selection(commands, text.trim_start(), self.suggestion);
                true
            }
            _ => false,
        }
    }

    /// Alt+Up: move the pending queue back into the composer.
    pub(super) fn dequeue(&mut self, cx: &mut Context<Self>) {
        if !self.queue.is_empty() {
            self.send(json!({"type": "clear_queue"}), cx);
        }
    }

    /// Put `text` in front of the composer's text at the next render (needs the window).
    pub(super) fn restore_to_composer(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        let owner = self.selected.clone();
        let pending = self.composer_restores.entry(owner).or_default();
        if !pending.is_empty() {
            pending.push_str("\n\n");
        }
        pending.push_str(&text);
    }

    /// When another session opened, keep the composer text with the session
    /// it was typed for and show the new session's draft.
    pub(super) fn swap_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.selected.clone();
        if open == self.draft_owner {
            return;
        }
        // Messages still waiting for their copies were for the session left:
        // their text goes back to its draft, their files to the attachments.
        let mut texts = Vec::new();
        let mut files = Vec::new();
        for waiting in self.waiting.drain(..) {
            texts.push(waiting.typed);
            files = merge_attachments(files, waiting.files);
        }
        self.attachments = merge_attachments(files, std::mem::take(&mut self.attachments));
        texts.push(self.input.read(cx).value().to_string());
        texts.retain(|t| !t.is_empty());
        let current = Draft {
            text: texts.join("\n\n"),
            files: std::mem::take(&mut self.attachments),
            uploads: std::mem::take(&mut self.uploads),
        };
        let owner = std::mem::replace(&mut self.draft_owner, open.clone());
        let draft = switch_draft(&mut self.drafts, owner, open, current);
        self.attachments = draft.files;
        self.uploads = draft.uploads;
        self.input.update(cx, |input, cx| {
            set_value_at_end(input, draft.text, window, cx)
        });
    }

    pub(super) fn apply_composer_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.composer_restores.remove(&self.draft_owner) else {
            return;
        };
        let current = self.input.read(cx).value().to_string();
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
        if self.child.is_none() && message.files.is_empty() && message.typed == "/archive" {
            if let Err(error) = self.abort_and_archive(cx) {
                self.notice(error, true, cx);
                self.restore_to_composer(message.typed);
            }
            return;
        }
        self.waiting.push_back(message);
        self.send_copied(cx);
    }

    fn abort_and_archive(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        // The archive extension requests shutdown; RPC waits for streaming to end before quitting.
        self.queue_rpc(json!({"type": "abort"}), cx)?;
        self.queue_rpc(json!({"type": "prompt", "message": "/archive"}), cx)
    }

    pub(super) fn clear_submitted_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.history = None;
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// Alt+Enter: queue the composer text until the agent finishes.
    pub(super) fn submit_follow_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().trim().to_owned();
        if self.composer_pending()
            || (typed.is_empty() && self.attachments.is_empty())
            || self.child.is_some()
        {
            return;
        }
        self.clear_submitted_draft(window, cx);
        let files = std::mem::take(&mut self.attachments);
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
        let Some(owner) = self.draft_owner.clone() else {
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

        self.receive_editor_result(owner, receiver, window, cx);
    }

    pub(super) fn receive_editor_result(
        &self,
        owner: Selected,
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
                    Ok(text) if this.draft_owner.as_ref() == Some(&owner) => {
                        this.input
                            .update(cx, |input, cx| set_value_at_end(input, text, window, cx));
                    }
                    Ok(text) => this.drafts.entry(owner).or_default().text = text,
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
        let draft = self.input.read(cx).text();
        let empty = draft.len() == 0;
        if self.history.is_none() && (!empty || !older) {
            return false;
        }
        let prompts = self.main.typed_prompts();
        let browsing = self
            .history
            .filter(|ix| prompts.get(*ix).is_some_and(|prompt| draft == *prompt));
        if browsing.is_none() && !empty {
            return false;
        }
        let Some(step) = history_step(prompts.len(), browsing, older) else {
            return false;
        };
        let text = step.map(|ix| prompts[ix].to_owned()).unwrap_or_default();
        self.history = step;
        self.input
            .update(cx, |input, cx| set_value_at_end(input, text, window, cx));
        true
    }

    /// Complete an active `/command` or `@file` token instead of submitting.
    pub(super) fn complete_command(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.input.read(cx).value();
        let completed = self
            .commands
            .complete(text.trim_start(), self.suggestion.unwrap_or(0))
            .or_else(|| {
                let (start, _) = file_query(&text)?;
                let path = self.refresh_file_matches(cx).first()?;
                Some(format!("{}@{} ", &text[..start], path))
            });
        let Some(completed) = completed else {
            return false;
        };
        self.insert_completion(completed, window, cx);
        true
    }

    /// The best `@file` matches for the composer text, searched again only
    /// when the query or the working directory changed.
    pub(super) fn refresh_file_matches(&mut self, cx: &App) -> &[String] {
        let text = self.input.read(cx).value();
        let key =
            file_query(&text).and_then(|(_, query)| Some((self.local_cwd()?, query.to_owned())));
        let Some(key) = key else {
            self.file_matches = None;
            return &[];
        };
        if self
            .file_matches
            .as_ref()
            .is_none_or(|(cached, _)| *cached != key)
        {
            let found = crate::files::search(&key.0, &key.1, FILE_SUGGESTIONS);
            self.file_matches = Some((key, found));
        }
        self.file_matches
            .as_ref()
            .map_or(&[], |(_, found)| found.as_slice())
    }

    fn insert_completion(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| set_value_at_end(input, text, window, cx));
        self.suggestion = None;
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
        let matches = self.commands.suggestions(text.trim_start());
        let count = matches.len();
        if count == 0 {
            return false;
        }
        let highlighted = self.suggestion.unwrap_or(0).min(count - 1);
        match key {
            "down" => self.suggestion = Some((highlighted + 1) % count),
            "up" => self.suggestion = Some((highlighted + count - 1) % count),
            _ => self.insert_completion(matches[highlighted].completion(), window, cx),
        }
        cx.notify();
        true
    }

    /// A click on a suggestion: complete it.
    fn pick_suggestion(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        let matches = self.commands.suggestions(text.trim_start());
        if let Some(command) = matches.iter().find(|command| command.name == name) {
            self.insert_completion(command.completion(), window, cx);
        }
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub(super) fn render_above_composer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let text = self.input.read(cx).value();
        // A trailing space ends completion: `/loop ` shows no suggestions.
        let suggestions = self.commands.suggestions(text.trim_start());
        // Refreshed at the start of the render.
        let file_suggestions = self
            .file_matches
            .as_ref()
            .map_or(&[][..], |(_, found)| found);
        let queued = self
            .queue
            .steering
            .iter()
            .map(|t| ("steer", t.as_str()))
            .chain(
                self.queue
                    .follow_up
                    .iter()
                    .map(|t| ("follow-up", t.as_str())),
            );
        let highlighted = self
            .suggestion
            .unwrap_or(0)
            .min(suggestions.len().saturating_sub(1));
        let lines: Vec<AnyElement> = suggestions
            .iter()
            .enumerate()
            .map(|(ix, c)| {
                let name = c.name.clone();
                h_flex()
                    .id(SharedString::from(format!("command-suggestion-{name}")))
                    .debug_selector(|| format!("command-suggestion-{}", c.name))
                    .gap_3()
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    // The highlight color, as the sidebar's open entries.
                    .map(|el| match ix == highlighted {
                        true => el.bg(theme.primary).hover(|el| el.bg(theme.primary_hover)),
                        false => el.hover(|el| el.bg(theme.accent)),
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick_suggestion(&name, window, cx)
                    }))
                    .child(
                        div()
                            .flex_none()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(match ix == highlighted {
                                true => theme.primary_foreground,
                                false => theme.foreground,
                            })
                            .child(format!("/{}", c.name)),
                    )
                    .child(
                        div()
                            .text_color(match ix == highlighted {
                                true => theme.primary_foreground.opacity(0.8),
                                false => tokens::muted_text(cx),
                            })
                            .truncate()
                            .child(c.description.clone()),
                    )
                    .into_any_element()
            })
            .chain(queued.map(|(kind, text)| {
                h_flex()
                    .gap_1()
                    .text_color(tokens::muted_text(cx))
                    .child(div().truncate().child(format!(
                        "{kind}: {}",
                        text.lines().next().unwrap_or_default()
                    )))
                    .into_any_element()
            }))
            .chain(file_suggestions.iter().map(|path| {
                h_flex()
                    .debug_selector(|| format!("file-suggestion-{path}"))
                    .gap_3()
                    .child(
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.foreground)
                            .child(format!("@{path}")),
                    )
                    .child(div().text_color(tokens::muted_text(cx)).child("file"))
                    .into_any_element()
            }))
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

/// `@file` matches shown above the composer; Enter and Tab take the first.
const FILE_SUGGESTIONS: usize = 6;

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
    std::fs::read_to_string(path)
        .map_err(|error| format!("Could not read editor file {}: {error}", path.display()))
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

/// Keep the first occurrence of a file when combining two attachment lists.
fn merge_attachments(mut first: Vec<PathBuf>, second: Vec<PathBuf>) -> Vec<PathBuf> {
    if first.is_empty() {
        return second;
    }
    for file in second {
        if !first.contains(&file) {
            first.push(file);
        }
    }
    first
}

/// Keep the old session's draft and take the new one's. Unowned input goes
/// to the session that opens, after any draft it already has.
fn switch_draft(
    drafts: &mut std::collections::HashMap<Selected, Draft>,
    owner: Option<Selected>,
    open: Option<Selected>,
    current: Draft,
) -> Draft {
    let saved = open.and_then(|session| drafts.remove(&session));
    if let Some(owner) = owner {
        if !current.files.is_empty() || !current.text.trim().is_empty() {
            drafts.insert(owner, current);
        }
        return saved.unwrap_or_default();
    }
    let Some(mut saved) = saved else {
        return current;
    };
    if !current.text.trim().is_empty() {
        if !saved.text.is_empty() {
            saved.text.push_str("\n\n");
        }
        saved.text.push_str(&current.text);
    }
    saved.files = merge_attachments(saved.files, current.files);
    saved.uploads.extend(current.uploads);
    saved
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

/// A final `@` token with at least two query characters, and where it starts.
fn file_query(text: &str) -> Option<(usize, &str)> {
    let start = text
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(index, ch)| index + ch.len_utf8());
    let query = text[start..].strip_prefix('@')?;
    query.chars().nth(1).map(|_| (start, query))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Queue, file_query, history_step, queued_text, switch_draft};

    #[test]
    fn stop_takes_queued_messages_back_before_aborting() {
        let queued = Queue::from_update(&json!({
            "type": "queue_update",
            "steering": ["where's the button to make the password visible?"],
            "followUp": [],
        }));
        assert_eq!(
            queued.stop_commands(),
            [json!({"type": "clear_queue"}), json!({"type": "abort"})]
        );
        let empty =
            Queue::from_update(&json!({"type": "queue_update", "steering": [], "followUp": []}));
        assert_eq!(empty.stop_commands(), [json!({"type": "abort"})]);
        // pi's clear_queue response: the texts the composer gets back.
        let response = json!({"steering": ["check\nthe build", "repeat"], "followUp": ["repeat", "then summarize"]});
        assert_eq!(
            queued_text(&response),
            "check\nthe build\n\nrepeat\n\nrepeat\n\nthen summarize"
        );
    }

    #[test]
    fn external_editor_draft_is_private_and_removed_on_close() {
        use std::os::unix::fs::PermissionsExt as _;
        let file = super::write_external_editor_file("Private draft").unwrap();
        let path = file.to_path_buf();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(path.extension().unwrap(), "md");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Private draft");
        file.close().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn drafts_stay_with_their_session() {
        let mut drafts = std::collections::HashMap::new();
        let id = |s: &str| {
            Some(super::Selected {
                host: 0,
                session_id: s.into(),
            })
        };
        let draft = |text: &str| super::Draft {
            text: text.into(),
            ..Default::default()
        };
        // Typed in A, then B opens: B's composer is empty, A keeps its text.
        assert_eq!(
            switch_draft(&mut drafts, id("a"), id("b"), draft("fix it")).text,
            ""
        );
        // Back to A: its draft returns; B's empty text is not stored.
        assert_eq!(
            switch_draft(&mut drafts, id("b"), id("a"), draft(" ")).text,
            "fix it"
        );
        assert!(drafts.is_empty());
        // A resume passes through no session: the text is kept as A's draft.
        assert_eq!(
            switch_draft(&mut drafts, id("a"), None, draft("later")).text,
            ""
        );
        assert_eq!(
            switch_draft(&mut drafts, None, id("a"), draft("")).text,
            "later"
        );
        // Text typed with no session open goes to the session that opens.
        assert_eq!(
            switch_draft(&mut drafts, None, id("c"), draft("new")).text,
            "new"
        );
    }

    #[test]
    fn drafts_with_the_same_session_id_on_different_hosts_stay_separate() {
        let mut drafts = std::collections::HashMap::new();
        let session = |host| {
            Some(super::Selected {
                host,
                session_id: "shared-session".into(),
            })
        };
        let draft = |text: &str, file: &str| super::Draft {
            text: text.into(),
            files: vec![file.into()],
            ..Default::default()
        };
        let first_visit = switch_draft(
            &mut drafts,
            session(0),
            session(1),
            draft("Hub notes", "hub.txt"),
        );
        assert!(first_visit.text.is_empty() && first_visit.files.is_empty());
        // Close the laptop session so both drafts are stored before reopening either one.
        switch_draft(
            &mut drafts,
            session(1),
            None,
            draft("Laptop notes", "laptop.txt"),
        );
        let hub = switch_draft(&mut drafts, None, session(0), super::Draft::default());
        assert_eq!(hub.text, "Hub notes");
        assert_eq!(hub.files, [std::path::PathBuf::from("hub.txt")]);
        let laptop = switch_draft(&mut drafts, session(0), session(1), hub);
        assert_eq!(laptop.text, "Laptop notes");
        assert_eq!(laptop.files, [std::path::PathBuf::from("laptop.txt")]);
    }

    #[test]
    fn up_and_down_walk_prompt_history_and_return_to_an_empty_composer() {
        assert_eq!(history_step(3, None, true), Some(Some(2)));
        assert_eq!(history_step(3, Some(2), true), Some(Some(1)));
        assert_eq!(history_step(3, Some(0), true), Some(Some(0)));
        assert_eq!(history_step(3, Some(1), false), Some(Some(2)));
        assert_eq!(history_step(3, Some(2), false), Some(None));
        assert_eq!(history_step(3, None, false), None);
        assert_eq!(history_step(0, None, true), None);
    }

    #[test]
    fn finds_an_at_file_token_after_existing_text() {
        assert_eq!(
            file_query("please read @src/main.rs"),
            Some((12, "src/main.rs"))
        );
        assert_eq!(file_query("no file token"), None);
        assert_eq!(file_query("@é"), None);
        assert_eq!(file_query("@éx"), Some((0, "éx")));
        assert_eq!(file_query("@éx "), None);
    }
}
