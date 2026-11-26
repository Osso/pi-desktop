//! Above the composer: slash-command suggestions and the pending steering and
//! follow-up queue. Alt+Enter queues a follow-up, as in the TUI.

use std::process::Command;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use futures::channel::oneshot;
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use crate::transcript::Row;

/// Messages pi holds until the agent can take them (`queue_update`).
#[derive(Debug, Default)]
pub(super) struct Queue {
    steering: Vec<String>,
    follow_up: Vec<String>,
}

impl Queue {
    pub(super) fn is_empty(&self) -> bool {
        self.steering.is_empty() && self.follow_up.is_empty()
    }
}

impl ChatView {
    /// `queue_update` and the `get_commands` response; false for other events.
    pub(super) fn on_composer_event(&mut self, event: &Value) -> bool {
        let texts = |key: &str| -> Vec<String> {
            event[key]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|t| t.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        match (event["type"].as_str(), event["command"].as_str()) {
            (Some("queue_update"), _) => {
                self.queue = Queue {
                    steering: texts("steering"),
                    follow_up: texts("followUp"),
                };
                true
            }
            (Some("response"), Some("get_commands")) if event["success"] == true => {
                let commands = event["data"]["commands"].as_array().map(Vec::as_slice);
                self.commands.load(commands.unwrap_or_default());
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
        // A clear_queue and a navigate_tree response can both arrive before the next render.
        self.composer_restore = Some(match self.composer_restore.take() {
            Some(earlier) => format!("{earlier}\n\n{text}"),
            None => text,
        });
    }

    pub(super) fn apply_composer_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.composer_restore.take() else {
            return;
        };
        let current = self.input.read(cx).value().to_string();
        let value = if current.trim().is_empty() {
            text
        } else {
            format!("{text}\n\n{current}")
        };
        self.input.update(cx, |input, cx| {
            set_value_at_end(input, value, window, cx);
            input.focus(window, cx);
        });
    }

    /// Alt+Enter: queue the composer text until the agent finishes.
    pub(super) fn submit_follow_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().trim().to_owned();
        if (typed.is_empty() && self.attachments.is_empty()) || self.child.is_some() {
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        let text = super::paste::with_attachments(&typed, &std::mem::take(&mut self.attachments));
        self.send(
            json!({"type": "prompt", "message": text, "streamingBehavior": "followUp"}),
            cx,
        );
    }

    /// Run the configured external editor and restore its text to the composer.
    pub(super) fn open_external_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = std::env::var("VISUAL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                std::env::var("EDITOR")
                    .ok()
                    .filter(|value| !value.trim().is_empty())
            });
        let Some(editor) = editor else {
            self.notice(
                "Set VISUAL or EDITOR to use the external editor".into(),
                true,
                cx,
            );
            return;
        };
        let mut parts = editor.split_whitespace();
        let Some(program) = parts.next() else {
            self.notice(
                "The configured external editor command is empty".into(),
                true,
                cx,
            );
            return;
        };
        let arguments = parts.map(str::to_owned).collect::<Vec<_>>();
        let Some(path) = external_editor_file_path() else {
            self.notice(
                "Could not create an external editor file name".into(),
                true,
                cx,
            );
            return;
        };
        let initial = self.input.read(cx).value().to_string();
        if let Err(error) = std::fs::write(&path, initial) {
            self.notice(
                format!("Could not write editor file {}: {error}", path.display()),
                true,
                cx,
            );
            return;
        }

        let (result_sender, result_receiver) = oneshot::channel();
        let editor_file = path.clone();
        let program = program.to_owned();
        let spawn = thread::Builder::new()
            .name("pi-external-editor".into())
            .spawn(move || {
                let result = Command::new(&program)
                    .args(arguments)
                    .arg(&editor_file)
                    .status()
                    .map_err(|error| {
                        format!("Could not start external editor `{program}`: {error}")
                    })
                    .and_then(|status| {
                        if !status.success() {
                            return Err(format!("External editor exited with {status}"));
                        }
                        std::fs::read_to_string(&editor_file).map_err(|error| {
                            format!(
                                "Could not read editor file {}: {error}",
                                editor_file.display()
                            )
                        })
                    });
                if let Err(error) = std::fs::remove_file(&editor_file) {
                    log::warn!(
                        "remove external editor file {}: {error}",
                        editor_file.display()
                    );
                }
                let _ = result_sender.send(result);
            });
        if let Err(error) = spawn {
            let _ = std::fs::remove_file(&path);
            self.notice(
                format!("Could not start the external editor: {error}"),
                true,
                cx,
            );
            return;
        }

        let view = cx.entity();
        let handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let Ok(result) = result_receiver.await else {
                return;
            };
            if let Err(error) = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |this, cx| match result {
                    Ok(text) => this.input.update(cx, |input, cx| {
                        set_value_at_end(input, text, window, cx);
                        input.focus(window, cx);
                    }),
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
        let prompts: Vec<&String> = self
            .main
            .rows()
            .iter()
            .filter_map(|row| match row {
                Row::User(text) => Some(text),
                _ => None,
            })
            .collect();
        let current = self.input.read(cx).value().to_string();
        let browsing = self
            .history
            .filter(|ix| prompts.get(*ix).is_some_and(|text| **text == current));
        if browsing.is_none() && !current.is_empty() {
            return false;
        }
        let Some(step) = history_step(prompts.len(), browsing, older) else {
            return false;
        };
        let text = step.map(|ix| prompts[ix].clone()).unwrap_or_default();
        self.history = step;
        self.input
            .update(cx, |input, cx| set_value_at_end(input, text, window, cx));
        true
    }

    /// Enter on a partial `/command` completes it instead of sending; true when it did.
    pub(super) fn complete_command(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.input.read(cx).value().trim().to_owned();
        let completed = self.commands.complete(&text).or_else(|| {
            let (start, token) = file_token(&text)?;
            let query = token.strip_prefix('@')?;
            if query.chars().count() < 2 {
                return None;
            }
            let cwd = std::env::current_dir().ok()?;
            let path = crate::files::search(&cwd, query, 1).into_iter().next()?;
            Some(format!("{}@{} ", &text[..start], path))
        });
        let Some(completed) = completed else {
            return false;
        };
        self.input.update(cx, |input, cx| {
            set_value_at_end(input, completed, window, cx)
        });
        true
    }

    pub(super) fn render_above_composer(&self, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let text = self.input.read(cx).value();
        // A trailing space ends completion: `/loop ` shows no suggestions.
        let suggestions = self.commands.suggestions(text.trim_start());
        let file_suggestions = file_token(&text)
            .and_then(|(_, token)| {
                let query = token.strip_prefix('@')?;
                if query.chars().count() < 2 {
                    return None;
                }
                let cwd = std::env::current_dir().ok()?;
                Some(crate::files::search(&cwd, query, 6))
            })
            .unwrap_or_default();
        let queued = self
            .queue
            .steering
            .iter()
            .map(|t| ("steer", t))
            .chain(self.queue.follow_up.iter().map(|t| ("follow-up", t)));
        let lines: Vec<AnyElement> = suggestions
            .iter()
            .map(|c| {
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .flex_none()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.foreground)
                            .child(format!("/{}", c.name)),
                    )
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(c.description.clone()),
                    )
                    .into_any_element()
            })
            .chain(queued.map(|(kind, text)| {
                div()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(format!(
                        "{kind}: {}",
                        text.lines().next().unwrap_or_default()
                    ))
                    .into_any_element()
            }))
            .chain(file_suggestions.iter().map(|path| {
                h_flex()
                    .gap_3()
                    .child(
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.foreground)
                            .child(format!("@{path}")),
                    )
                    .child(div().text_color(theme.muted_foreground).child("file"))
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

fn external_editor_file_path() -> Option<std::path::PathBuf> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(std::env::temp_dir().join(format!(
        "pi-desktop-editor-{}-{timestamp}.md",
        std::process::id()
    )))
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

/// Replace the composer text with the caret after it: a multi-line
/// `set_value` leaves the caret at the start, where typing would prepend.
fn set_value_at_end(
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
mod tests {
    use super::{file_token, history_step};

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
            file_token("please read @src/main.rs"),
            Some((12, "@src/main.rs"))
        );
        assert_eq!(file_token("no file token"), None);
    }
}

/// Return the final whitespace-delimited composer token and its byte offset.
fn file_token(text: &str) -> Option<(usize, &str)> {
    let start = text
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(index, ch)| index + ch.len_utf8());
    let token = &text[start..];
    token.starts_with('@').then_some((start, token))
}
