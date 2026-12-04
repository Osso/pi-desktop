//! Self-contained panels for RPC-backed goal status and widgets.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use super::ChatView;
use crate::theme::tokens;
use crate::workflows::WidgetPlacement;

impl ChatView {
    /// Apply extension UI state. `setWidget` is handled here,
    /// while `setStatus` also passes through to the existing footer model.
    pub(super) fn on_workflow_event(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        let handled = self.workflows.apply(event);
        if handled {
            cx.notify();
        }
        handled
    }

    /// The goal and the mission, each its own card, at the bottom of the
    /// main body under the prompt box: one line until expanded, with Edit
    /// and Pause/Resume as `/goal` and `/mission` offer.
    pub(super) fn render_goal_and_mission(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let cards: Vec<_> = ["goal", "mission"]
            .into_iter()
            .filter_map(|command| {
                let text = self.workflow_status(command)?;
                Some(self.workflow_card(command, text, cx))
            })
            .collect();
        (!cards.is_empty()).then(|| v_flex().gap_2().children(cards).into_any_element())
    }

    fn workflow_status(&self, command: &str) -> Option<&str> {
        match command {
            "goal" => self.footer.goal(),
            _ => self.footer.mission(),
        }
    }

    /// A card's Edit and Pause/Resume act only while the session and the
    /// status it was drawn for are still current: a click that lands before
    /// the repaint must not reach another session or a changed goal.
    fn workflow_card_current(
        &self,
        command: &str,
        shown: &(Option<super::hosts::Selected>, String),
    ) -> bool {
        self.selected == shown.0 && self.workflow_status(command) == Some(shown.1.as_str())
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
        raw_status: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let status = WorkflowStatus::parse(command, raw_status);
        let shown = (self.selected.clone(), raw_status.to_owned());
        let toggle_shown = shown.clone();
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
            .py_1()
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
                div()
                    .debug_selector(move || format!("workflow-edit-{command}"))
                    .child(
                        button(
                            format!("workflow-edit-{command}"),
                            Lucide::Pencil,
                            format!("Edit the {command} (/{command} set)"),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                if !this.workflow_card_current(command, &shown) {
                                    return;
                                }
                                let text = edit_text.clone();
                                this.input.update(cx, |input, cx| {
                                    super::composer::set_value_at_end(input, text, window, cx);
                                    input.focus(window, cx);
                                });
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .debug_selector(move || format!("workflow-toggle-{command}"))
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
                            if !this.workflow_card_current(command, &toggle_shown) {
                                return;
                            }
                            let message = format!("/{command} {toggle}");
                            this.send(
                                serde_json::json!({"type": "prompt", "message": message}),
                                cx,
                            );
                        })),
                    ),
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

    #[gpui_kit::test]
    fn a_goal_button_drawn_for_an_older_state_sends_nothing(cx: &mut gpui_kit::TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        use gpui_kit::{MouseButton, VisualTestContext};
        use serde_json::json;
        let status = |text: &str| json!({"type":"extension_ui_request", "id":"s", "method":"setStatus", "statusKey":"goal", "statusText":text});
        // None: the state is unchanged; else the change before the click is released.
        type Change = fn(&mut super::ChatView, &mut gpui_kit::Context<super::ChatView>);
        let changes: [Option<Change>; 3] = [
            None,
            Some(|chat, cx| {
                chat.apply_rpc(json!({"type":"extension_ui_request", "id":"s", "method":"setStatus", "statusKey":"goal", "statusText":"goal paused: waiting"}), cx)
            }),
            Some(|chat, cx| {
                chat.open_session(0, "s2", cx);
                assert_eq!(chat.selected.as_ref().unwrap().session_id, "s2");
            }),
        ];
        for change in changes {
            let (window, chat) = open_chat(cx);
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                let second = json!({"sessionId":"s2", "cwd":"/fixture", "status":"running", "owner":"server", "runtimeInstanceId":"r2"});
                let second = crate::server::SessionSummary::from_value(&second).unwrap();
                chat.hosts.list[0].sessions.push(second);
                chat.apply_rpc(status("goal: ship it"), cx);
                chat.hosts.take_outbox(0);
                cx.notify();
            });
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let at = visual
                .debug_bounds("workflow-toggle-goal")
                .expect("goal card")
                .center();
            visual.simulate_mouse_down(at, MouseButton::Left, Default::default());
            if let Some(change) = change {
                chat.update(&mut visual, change);
            }
            visual.simulate_mouse_up(at, MouseButton::Left, Default::default());
            let prompts: Vec<_> = chat
                .update(&mut visual, |chat, _| chat.hosts.take_outbox(0))
                .into_iter()
                .filter(|frame| frame["command"]["type"] == "prompt")
                .map(|frame| frame["command"]["message"].clone())
                .collect();
            let expected = if change.is_none() {
                vec![json!("/goal pause")]
            } else {
                Vec::new()
            };
            assert_eq!(prompts, expected);
        }
    }

    #[gpui_kit::test]
    fn workflow_clicks_only_act_on_the_displayed_status(cx: &mut gpui_kit::TestAppContext) {
        for (command, action, selector) in [
            ("goal", "edit", "workflow-edit-goal"),
            ("goal", "toggle", "workflow-toggle-goal"),
            ("mission", "edit", "workflow-edit-mission"),
            ("mission", "toggle", "workflow-toggle-mission"),
        ] {
            for changed in [false, true] {
                check_workflow_click(cx, command, action, selector, changed);
            }
        }
    }

    fn check_workflow_click(
        cx: &mut gpui_kit::TestAppContext,
        command: &str,
        action: &str,
        selector: &'static str,
        changed: bool,
    ) {
        use crate::app::tests::{click_before_repaint, draw, open_chat};
        use gpui_kit::VisualTestContext;
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        let status = |label: &str| json!({"type":"extension_ui_request", "id":"s", "method":"setStatus", "statusKey":command, "statusText":format!("{command}: {label}")});
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.apply_rpc(status("first objective"), cx);
            chat.hosts.take_outbox(0);
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_input(window, "keep my draft");
        let mut visual = VisualTestContext::from_window(window, cx);
        let at = visual
            .debug_bounds(selector)
            .expect("workflow button")
            .center();
        click_before_repaint(cx, window, &chat, at, |chat, cx| {
            if changed {
                chat.apply_rpc(status("second objective"), cx);
            }
        });
        chat.update(cx, |chat, cx| {
            let prompts: Vec<_> = chat
                .hosts
                .take_outbox(0)
                .into_iter()
                .filter(|f| f["command"]["type"] == "prompt")
                .map(|f| f["command"]["message"].clone())
                .collect();
            let expected = if !changed && action == "toggle" {
                vec![json!(format!("/{command} pause"))]
            } else {
                vec![]
            };
            assert_eq!(prompts, expected, "{command} {action}, changed={changed}");
            let draft = if !changed && action == "edit" {
                format!("/{command} set first objective")
            } else {
                "keep my draft".to_owned()
            };
            assert_eq!(chat.input.read(cx).value().as_str(), draft);
        });
    }
}
