//! Self-contained panels for RPC-backed goal status, widgets and notifications.

use std::time::Duration;

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;

use super::ChatView;
use crate::workflows::{NotificationKind, WidgetPlacement};

impl ChatView {
    /// Apply extension UI state. `notify` and `setWidget` are handled here,
    /// while `setStatus` also passes through to the existing footer model.
    pub(super) fn on_workflow_event(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        let old_notifications = self.workflows.notifications().len();
        let handled = self.workflows.apply(event);
        if self.workflows.notifications().len() > old_notifications {
            let id = self.workflows.notifications().last().map(|item| item.id);
            if let Some(id) = id {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(5)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.workflows.dismiss_notification(id);
                        cx.notify();
                    });
                })
                .detach();
            }
            cx.notify();
        }
        if event["method"].as_str() == Some("setWidget") {
            cx.notify();
            return true;
        }
        event["method"].as_str() == Some("notify") && handled
    }

    /// The goal and the mission, each its own card, at the bottom of the
    /// main body under the prompt box.
    pub(super) fn render_goal_and_mission(&self, cx: &App) -> Option<AnyElement> {
        let cards: Vec<_> = [
            ("GOAL", self.footer.goal()),
            ("MISSION", self.footer.mission()),
        ]
        .into_iter()
        .filter_map(|(title, text)| Some(workflow_card(title, strip_label(title, text?), cx)))
        .collect();
        (!cards.is_empty()).then(|| v_flex().gap_2().children(cards).into_any_element())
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

    pub(super) fn render_notifications(&self, cx: &App) -> Option<AnyElement> {
        let notifications = self.workflows.notifications();
        if notifications.is_empty() {
            return None;
        }
        let theme = cx.theme();
        Some(
            v_flex()
                .gap_2()
                .px_4()
                .pt_2()
                .children(notifications.iter().map(|notification| {
                    let color = match notification.kind {
                        NotificationKind::Info => theme.accent,
                        NotificationKind::Warning => theme.warning,
                        NotificationKind::Error => theme.danger,
                    };
                    div()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(color)
                        .bg(theme.secondary)
                        .text_sm()
                        .child(notification.message.clone())
                }))
                .into_any_element(),
        )
    }
}

/// One compact card: a small title and the status text.
fn workflow_card(title: &'static str, text: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .items_start()
        .gap_3()
        .px_3()
        .py_1p5()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary)
        .child(
            div()
                .flex_none()
                .pt(rems(0.125))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(title),
        )
        .child(div().min_w_0().text_sm().child(text.to_owned()))
        .into_any_element()
}

/// The status text without its own `goal:` / `mission:` label: the card's
/// title already says it.
fn strip_label<'a>(title: &str, text: &'a str) -> &'a str {
    match text.get(..title.len() + 1) {
        Some(head) if head[..title.len()].eq_ignore_ascii_case(title) && head.ends_with(':') => {
            text[title.len() + 1..].trim_start()
        }
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn strip_label_drops_the_status_prefix_only() {
        assert_eq!(super::strip_label("GOAL", "goal: ship it"), "ship it");
        assert_eq!(super::strip_label("MISSION", "Mission:replace"), "replace");
        assert_eq!(super::strip_label("GOAL", "goals: many"), "goals: many");
        assert_eq!(super::strip_label("GOAL", "go"), "go");
    }
}
