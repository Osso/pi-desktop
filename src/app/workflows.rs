//! Self-contained panels for RPC-backed goal status and widgets.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::Button;
use serde_json::Value;

use super::ChatView;
use crate::theme::tokens;
use crate::workflows::WidgetPlacement;

/// The session’s workflow cards and which cards the user expanded.
#[derive(Default)]
pub(super) struct WorkflowDisplay {
    /// Goal / mission cards shown in full (by command name); others show one line.
    pub(super) expanded_workflows: std::collections::HashSet<&'static str>,
    pub(super) workflows: crate::workflows::Workflows,
}

impl ChatView {
    /// Apply extension UI state. `setWidget` is handled here,
    /// while `setStatus` also passes through to the existing footer model.
    pub(super) fn on_workflow_event(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        let handled = self.workflow_display.workflows.apply(event);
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
            "goal" => self.session.footer.goal(),
            _ => self.session.footer.mission(),
        }
    }

    /// A paused goal's status shows only why it was paused, so ask for the
    /// goal itself: Edit needs it.
    pub(super) fn request_paused_goal_text(&mut self, cx: &mut Context<Self>) {
        let paused = self
            .workflow_status("goal")
            .is_some_and(|status| WorkflowStatus::parse("goal", status).paused);
        if paused {
            self.send(serde_json::json!({"type": "get_state"}), cx);
        }
    }

    /// The text Edit puts after `/goal set` or `/mission set`. None when the
    /// goal is paused and the server did not report its text.
    fn workflow_objective(&self, command: &str) -> Option<&str> {
        let status = WorkflowStatus::parse(command, self.workflow_status(command)?);
        if command == "goal" && status.paused {
            return self.session.footer.goal_objective();
        }
        Some(status.text)
    }

    /// A card's Edit and Pause/Resume act only while the session and the
    /// status it was drawn for are still current: a click that lands before
    /// the repaint must not reach another session or a changed goal.
    fn workflow_card_current(
        &self,
        command: &str,
        shown: &(Option<super::hosts::Selected>, String),
    ) -> bool {
        self.session.selected == shown.0 && self.workflow_status(command) == Some(shown.1.as_str())
    }

    fn toggle_workflow(&mut self, command: &'static str, cx: &mut Context<Self>) {
        if !self.workflow_display.expanded_workflows.remove(command) {
            self.workflow_display.expanded_workflows.insert(command);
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
        let shown = (self.session.selected.clone(), raw_status.to_owned());
        let theme = cx.theme();
        let expanded = self.workflow_display.expanded_workflows.contains(command);
        h_flex()
            .id(SharedString::from(format!("workflow-{command}")))
            .role(Role::Button)
            .aria_label(format!("{} details", command.to_uppercase()))
            .aria_expanded(expanded)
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
            .child(workflow_expand_button(command, expanded, cx))
            .child(workflow_title(command, cx))
            .child(workflow_text(&status, expanded))
            .child(workflow_edit_button(
                command,
                shown.clone(),
                self.summary.edit.is_some(),
                cx,
            ))
            .child(workflow_toggle_button(command, &status, shown, cx))
            .into_any_element()
    }

    pub(super) fn render_widgets(
        &self,
        placement: WidgetPlacement,
        cx: &App,
    ) -> Option<AnyElement> {
        let mut widgets = self
            .workflow_display
            .workflows
            .widgets(placement)
            .peekable();
        widgets.peek()?;
        let theme = cx.theme();
        Some(
            v_flex()
                .gap_2()
                .children(widgets.map(|widget| {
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

/// A small ghost icon button of a workflow card.
fn workflow_button(id: String, icon: Lucide, tip: String) -> Button {
    Button::new(SharedString::from(id))
        .icon(Icon::new(icon))
        .ghost()
        .xsmall()
        .tooltip(tip)
}

fn workflow_expand_button(command: &'static str, expanded: bool, cx: &Context<ChatView>) -> Button {
    let (icon, tip) = if expanded {
        (Lucide::ChevronDown, "Collapse")
    } else {
        (Lucide::ChevronRight, "Expand")
    };
    workflow_button(format!("workflow-expand-{command}"), icon, tip.into()).on_click(cx.listener(
        move |this, _, _, cx| {
            cx.stop_propagation();
            this.toggle_workflow(command, cx);
        },
    ))
}

fn workflow_title(command: &str, cx: &App) -> Div {
    div()
        .flex_none()
        .pt(rems(0.125))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tokens::muted_text(cx))
        .child(command.to_uppercase())
}

fn workflow_text(status: &WorkflowStatus<'_>, expanded: bool) -> Div {
    let text = if status.paused {
        format!("Paused: {}", status.text)
    } else {
        status.text.to_owned()
    };
    div()
        .flex_1()
        .min_w_0()
        .text_sm()
        .when(!expanded, |el| el.truncate())
        .child(text)
}

/// Off while the prompt box holds a compaction summary: Enter would save the
/// command as that summary.
fn workflow_edit_button(
    command: &'static str,
    shown: (Option<super::hosts::Selected>, String),
    editing_summary: bool,
    cx: &Context<ChatView>,
) -> Div {
    div()
        .debug_selector(move || format!("workflow-edit-{command}"))
        .child(
            workflow_button(
                format!("workflow-edit-{command}"),
                Lucide::Pencil,
                format!("Edit the {command} (/{command} set)"),
            )
            .disabled(editing_summary)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if this.summary.edit.is_some() || !this.workflow_card_current(command, &shown) {
                    return;
                }
                let Some(objective) = this.workflow_objective(command) else {
                    let text = "The server did not report the text of the paused goal.";
                    this.notice(text.into(), true, cx);
                    return;
                };
                let text = format!("/{command} set {objective}");
                this.input.update(cx, |input, cx| {
                    super::composer::set_value_at_end(input, text, window, cx);
                    input.focus(window, cx);
                });
            })),
        )
}

fn workflow_toggle_button(
    command: &'static str,
    status: &WorkflowStatus<'_>,
    shown: (Option<super::hosts::Selected>, String),
    cx: &Context<ChatView>,
) -> Div {
    let (toggle, icon) = if status.paused {
        ("resume", Lucide::Play)
    } else {
        ("pause", Lucide::Pause)
    };
    div()
        .debug_selector(move || format!("workflow-toggle-{command}"))
        .child(
            workflow_button(
                format!("workflow-{toggle}-{command}"),
                icon,
                format!("/{command} {toggle}"),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if !this.workflow_card_current(command, &shown) {
                    return;
                }
                let message = format!("/{command} {toggle}");
                this.send(
                    serde_json::json!({"type": "prompt", "message": message, "automatic": true}),
                    cx,
                );
            })),
        )
}

/// A `goal` / `mission` footer status: `goal: <objective>` or
/// `goal paused: <reason>` (the goal extension's `goalFooterStatus`). A paused
/// mission keeps its objective: `mission paused: <objective>`.
#[derive(Debug, PartialEq)]
struct WorkflowStatus<'a> {
    paused: bool,
    text: &'a str,
}

impl<'a> WorkflowStatus<'a> {
    fn parse(command: &str, status: &'a str) -> Self {
        if let Some((label, text)) = status.split_once(':') {
            let (name, paused) = match label.strip_suffix(" paused") {
                Some(name) => (name, true),
                None => (label, false),
            };
            if name.eq_ignore_ascii_case(command) {
                return Self {
                    paused,
                    text: text.trim_start(),
                };
            }
        }
        Self {
            paused: false,
            text: status,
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
            parse("goal", "GOAL paused:   Review: café"),
            WorkflowStatus {
                paused: true,
                text: "Review: café"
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
    fn a_goal_toggle_drawn_for_another_session_sends_nothing(cx: &mut gpui_kit::TestAppContext) {
        use crate::app::tests::{click_before_repaint, draw, open_chat};
        use gpui_kit::VisualTestContext;
        use serde_json::json;

        let (window, chat) = open_chat(cx);
        let status = json!({"type":"extension_ui_request", "id":"s", "method":"setStatus", "statusKey":"goal", "statusText":"goal: ship it"});
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let second = json!({"sessionId":"s2", "cwd":"/fixture", "status":"running", "owner":"server", "runtimeInstanceId":"r2"});
            chat.hosts.list[0].sessions.push(crate::server::SessionSummary::from_value(&second).unwrap());
            chat.apply_rpc(status.clone(), cx);
            chat.hosts.take_outbox(0);
            cx.notify();
        });
        draw(cx, window);
        let at = VisualTestContext::from_window(window, cx)
            .debug_bounds("workflow-toggle-goal")
            .expect("goal toggle")
            .center();
        click_before_repaint(cx, window, &chat, at, |chat, cx| {
            chat.open_session(0, "s2", cx);
            let attach = chat
                .hosts
                .take_outbox(0)
                .into_iter()
                .find(|frame| frame["type"] == "attach_session")
                .unwrap();
            let response = crate::app::tests::build_attach_reply(
                &attach["id"],
                "r2",
                json!({"get_messages":{"messages":[]}}),
            );
            for event in chat.hosts.receive(0, response) {
                chat.on_hub_event(0, event, cx);
            }
            // The same status in s2 must not authorize a click drawn for s1.
            chat.apply_rpc(status, cx);
            assert_eq!(chat.session.selected.as_ref().unwrap().session_id, "s2");
            assert_eq!(chat.session.footer.goal(), Some("goal: ship it"));
            chat.hosts.take_outbox(0);
        });
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert!(
            frames
                .iter()
                .all(|frame| frame["command"]["type"] != "prompt"),
            "{frames:?}"
        );
    }

    #[gpui_kit::test]
    fn workflow_clicks_only_act_on_the_displayed_status(cx: &mut gpui_kit::TestAppContext) {
        for (command, action, selector) in [
            ("goal", "edit", "workflow-edit-goal"),
            ("goal", "pause", "workflow-toggle-goal"),
            ("goal", "resume", "workflow-toggle-goal"),
            ("mission", "edit", "workflow-edit-mission"),
            ("mission", "pause", "workflow-toggle-mission"),
            ("mission", "resume", "workflow-toggle-mission"),
        ] {
            for changed in [false, true] {
                check_workflow_click(cx, command, action, selector, changed);
            }
        }
    }

    /// Click Edit on a card with `status_text`, after the server answered
    /// `get_state` with `state` when that is given. Returns the draft.
    fn draft_after_edit(
        cx: &mut gpui_kit::TestAppContext,
        command: &str,
        selector: &'static str,
        status_text: &str,
        state: Option<serde_json::Value>,
    ) -> String {
        use crate::app::tests::{click_before_repaint, draw, open_chat};
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts.take_outbox(0);
            chat.apply_rpc(json!({"type":"extension_ui_request", "id":"s", "method":"setStatus", "statusKey":command, "statusText":status_text}), cx);
            let asked = chat.hosts.take_outbox(0).iter().any(|frame| frame["command"]["type"] == "get_state");
            assert_eq!(asked, command == "goal", "only a paused goal needs get_state");
            if let Some(data) = state {
                chat.apply_rpc(json!({"type":"response", "command":"get_state", "success":true, "data":data}), cx);
            }
            cx.notify();
        });
        draw(cx, window);
        let at = gpui_kit::VisualTestContext::from_window(window, cx)
            .debug_bounds(selector)
            .expect("edit button")
            .center();
        click_before_repaint(cx, window, &chat, at, |_, _| {});
        chat.read_with(cx, |chat, cx| chat.input.read(cx).value().to_string())
    }

    #[gpui_kit::test]
    fn edit_fills_the_text_of_a_paused_mission_or_goal(cx: &mut gpui_kit::TestAppContext) {
        use serde_json::json;
        let mission = "mission paused: Improve the platform: security and bug fixes";
        assert_eq!(
            draft_after_edit(cx, "mission", "workflow-edit-mission", mission, None),
            "/mission set Improve the platform: security and bug fixes"
        );
        let goal = "goal paused: Waiting for the user";
        let state = json!({"goal": {"objective": "Ship it", "paused": true, "pauseReason": "Waiting for the user", "mission": false}});
        assert_eq!(
            draft_after_edit(cx, "goal", "workflow-edit-goal", goal, Some(state)),
            "/goal set Ship it"
        );
        // An older worker reports no goal text: the reason must not become the goal.
        assert_eq!(
            draft_after_edit(cx, "goal", "workflow-edit-goal", goal, Some(json!({}))),
            ""
        );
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
        let paused = if action == "resume" { " paused" } else { "" };
        let status = |label: &str| json!({"type":"extension_ui_request", "id":"s", "method":"setStatus", "statusKey":command, "statusText":format!("{command}{paused}: {label}")});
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
            assert_workflow_click(chat, command, action, changed, cx)
        });
    }

    fn assert_workflow_click(
        chat: &mut super::ChatView,
        command: &str,
        action: &str,
        changed: bool,
        cx: &mut gpui_kit::Context<super::ChatView>,
    ) {
        use serde_json::json;
        let prompts: Vec<_> = chat
            .hosts
            .take_outbox(0)
            .into_iter()
            .filter(|f| f["command"]["type"] == "prompt")
            .map(|frame| {
                let command = &frame["command"];
                (command["message"].clone(), command["automatic"].clone())
            })
            .collect();
        let expected = if !changed && action != "edit" {
            vec![(json!(format!("/{command} {action}")), json!(true))]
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
    }
}
