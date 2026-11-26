//! Above the composer: slash-command suggestions and the pending steering and
//! follow-up queue. Alt+Enter queues a follow-up, as in the TUI.

use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;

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
        let text = self.input.read(cx).value().trim().to_owned();
        if text.is_empty() || self.child.is_some() {
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.send(
            json!({"type": "prompt", "message": text, "streamingBehavior": "followUp"}),
            cx,
        );
    }

    /// Enter on a partial `/command` completes it instead of sending; true when it did.
    pub(super) fn complete_command(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.input.read(cx).value().trim().to_owned();
        let Some(completed) = self.commands.complete(&text) else {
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
