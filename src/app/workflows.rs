//! Self-contained panels for RPC-backed goal status, widgets and notifications.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use super::ChatView;
use crate::theme::tokens;
use crate::workflows::{NotificationKind, WidgetPlacement};

impl ChatView {
    /// Apply extension UI state. `notify` and `setWidget` are handled here,
    /// while `setStatus` also passes through to the existing footer model.
    pub(super) fn on_workflow_event(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        let handled = self.workflows.apply(event);
        if handled {
            cx.notify();
        }
        if event["method"].as_str() == Some("setWidget") {
            cx.notify();
            return true;
        }
        event["method"].as_str() == Some("notify") && handled
    }

    /// The goal and the mission, each its own card, at the bottom of the
    /// main body under the prompt box: one line until expanded, with Edit
    /// and Pause/Resume as `/goal` and `/mission` offer.
    pub(super) fn render_goal_and_mission(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let cards: Vec<_> = [
            ("goal", self.footer.goal()),
            ("mission", self.footer.mission()),
        ]
        .into_iter()
        .filter_map(|(command, text)| {
            let status = WorkflowStatus::parse(command, text?);
            Some(self.workflow_card(command, status, cx))
        })
        .collect();
        (!cards.is_empty()).then(|| v_flex().gap_2().children(cards).into_any_element())
    }

    fn toggle_workflow(&mut self, command: &'static str, cx: &mut Context<Self>) {
        if !self.expanded_workflows.remove(command) {
            self.expanded_workflows.insert(command);
        }
        cx.notify();
    }

    fn workflow_card(
        &self,
        command: &'static str,
        status: WorkflowStatus,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let expanded = self.expanded_workflows.contains(command);
        let title = command.to_uppercase();
        let text = match status.paused {
            true => format!("Paused: {}", status.text),
            false => status.text.to_owned(),
        };
        // A paused status shows the pause reason, not the objective.
        let edit_text = match status.paused {
            true => format!("/{command} set "),
            false => format!("/{command} set {}", status.text),
        };
        let toggle = if status.paused { "resume" } else { "pause" };
        let button = |id: String, icon: Lucide, tip: String| {
            Button::new(SharedString::from(id))
                .icon(Icon::new(icon))
                .ghost()
                .xsmall()
                .tooltip(tip)
        };
        h_flex()
            .id(SharedString::from(format!("workflow-{command}")))
            .items_start()
            .gap_2()
            .px_3()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .cursor_pointer()
            // A click anywhere on the card expands or collapses it.
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_workflow(command, cx)))
            .child(
                button(
                    format!("workflow-expand-{command}"),
                    if expanded {
                        Lucide::ChevronDown
                    } else {
                        Lucide::ChevronRight
                    },
                    if expanded {
                        "Collapse".into()
                    } else {
                        "Expand".into()
                    },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_workflow(command, cx);
                })),
            )
            .child(
                div()
                    .flex_none()
                    .pt(rems(0.125))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens::muted_text(cx))
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .when(!expanded, |el| el.truncate())
                    .child(text),
            )
            .child(
                button(
                    format!("workflow-edit-{command}"),
                    Lucide::Pencil,
                    format!("Edit the {command} (/{command} set)"),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let text = edit_text.clone();
                    this.input.update(cx, |input, cx| {
                        super::composer::set_value_at_end(input, text, window, cx);
                        input.focus(window, cx);
                    });
                })),
            )
            .child(
                button(
                    format!("workflow-{toggle}-{command}"),
                    if status.paused {
                        Lucide::Play
                    } else {
                        Lucide::Pause
                    },
                    format!("/{command} {toggle}"),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let message = format!("/{command} {toggle}");
                    this.send(
                        serde_json::json!({"type": "prompt", "message": message}),
                        cx,
                    );
                })),
            )
            .into_any_element()
    }

    pub(super) fn render_widgets(
        &self,
        placement: WidgetPlacement,
        cx: &App,
    ) -> Option<AnyElement> {
        let widgets: Vec<_> = self.workflows.widgets(placement).collect();
        if widgets.is_empty() {
            return None;
        }
        let theme = cx.theme();
        Some(
            v_flex()
                .gap_2()
                .children(widgets.into_iter().map(|widget| {
                    v_flex()
                        .id(format!("extension-widget-{}", widget.key))
                        .gap_1()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.secondary)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(widget.key.clone()),
                        )
                        .children(
                            widget
                                .lines
                                .iter()
                                .map(|line| div().text_sm().child(line.clone())),
                        )
                }))
                .into_any_element(),
        )
    }

    /// Esc: close the command output cards; false when none is shown.
    pub(super) fn close_notifications(&mut self, cx: &mut Context<Self>) -> bool {
        if self.workflows.notifications().is_empty() {
            return false;
        }
        self.workflows.clear_notifications();
        cx.notify();
        true
    }

    /// Command and extension output (`notify`, e.g. `/periodic-checks status`):
    /// bordered cards above the prompt box, until closed or the next prompt.
    pub(super) fn render_notifications(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notifications = self.workflows.notifications();
        if notifications.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let cards: Vec<_> = notifications
            .iter()
            .map(|notification| {
                let color = match notification.kind {
                    NotificationKind::Info => theme.border,
                    NotificationKind::Warning => theme.warning,
                    NotificationKind::Error => theme.danger,
                };
                let id = notification.id;
                h_flex()
                    .items_start()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .py_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(color)
                    .bg(theme.secondary)
                    .child(
                        v_flex().flex_1().min_w_0().text_sm().children(
                            notification
                                .message
                                .lines()
                                .map(|line| div().child(line.to_owned())),
                        ),
                    )
                    .child(
                        Clipboard::new(("notification-copy", id as usize))
                            .value(notification.message.clone())
                            .tooltip("Copy"),
                    )
                    .child(
                        Button::new(("notification-close", id as usize))
                            .icon(Icon::new(Lucide::X).size(rems(0.75)))
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.workflows.dismiss_notification(id);
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        Some(v_flex().gap_2().children(cards).into_any_element())
    }
}

/// One compact card: a small title and the status text.
/// A `goal` / `mission` footer status: `goal: <objective>` or
/// `goal paused: <reason>` (the goal extension's `goalFooterStatus`).
#[derive(Debug, PartialEq)]
struct WorkflowStatus<'a> {
    paused: bool,
    text: &'a str,
}

impl<'a> WorkflowStatus<'a> {
    fn parse(command: &str, status: &'a str) -> Self {
        let rest = status
            .get(..command.len())
            .filter(|head| head.eq_ignore_ascii_case(command))
            .map(|_| &status[command.len()..]);
        match rest {
            Some(rest) if rest.starts_with(" paused:") => WorkflowStatus {
                paused: true,
                text: rest[" paused:".len()..].trim_start(),
            },
            Some(rest) if rest.starts_with(':') => WorkflowStatus {
                paused: false,
                text: rest[1..].trim_start(),
            },
            _ => WorkflowStatus {
                paused: false,
                text: status,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::WorkflowStatus;

    #[test]
    fn a_status_splits_into_paused_and_its_text() {
        let parse = WorkflowStatus::parse;
        assert_eq!(
            parse("goal", "goal: ship it"),
            WorkflowStatus {
                paused: false,
                text: "ship it"
            }
        );
        assert_eq!(
            parse("goal", "goal paused: waiting on review"),
            WorkflowStatus {
                paused: true,
                text: "waiting on review"
            }
        );
        assert_eq!(
            parse("mission", "mission paused: keep CI green"),
            WorkflowStatus {
                paused: true,
                text: "keep CI green"
            }
        );
        assert_eq!(
            parse("goal", "goals: many"),
            WorkflowStatus {
                paused: false,
                text: "goals: many"
            }
        );
        assert_eq!(
            parse("goal", "go"),
            WorkflowStatus {
                paused: false,
                text: "go"
            }
        );
    }
}
