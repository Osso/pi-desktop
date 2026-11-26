//! The status bar along the window's bottom edge: cwd (branch), cost and
//! context usage, running agents and extension status lines (goal, mission, ...).
//! The model shows in the composer.

use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use crate::footer::git_branch;

impl ChatView {
    /// Update footer data from `event`; true when the event is footer-only.
    pub(super) fn on_footer_event(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        if event["command"] == "get_state" && event["id"] == "settings" {
            return false;
        }
        if self.footer.apply(event) {
            return true;
        }
        match event["type"].as_str() {
            Some("agent_settled") => {
                self.refresh_footer(cx);
                self.refresh_sessions(cx);
            }
            Some("message_end") if event["message"]["role"] == "assistant" => {
                self.send(json!({"type": "get_session_stats"}), cx);
            }
            _ => {}
        }
        false
    }

    pub(super) fn refresh_footer(&mut self, cx: &mut Context<Self>) {
        self.branch = std::env::current_dir()
            .ok()
            .and_then(|dir| git_branch(&dir));
        self.send(json!({"type": "get_state"}), cx);
        self.send(json!({"type": "get_session_stats"}), cx);
    }

    pub(super) fn render_footer(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let cwd = std::env::current_dir()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default();
        let place = match &self.branch {
            Some(branch) => format!("{cwd} ({branch})"),
            None => cwd,
        };
        let running = self.agents.list().iter().filter(|a| a.is_active()).count();
        let mut left = self.footer.stats();
        if running > 0 {
            let agents = format!(
                "{running} agent{} running",
                if running == 1 { "" } else { "s" }
            );
            left = if left.is_empty() {
                agents
            } else {
                format!("{left}  {agents}")
            };
        }
        let left = if left.is_empty() {
            place
        } else {
            format!("{place}  ·  {left}")
        };
        let statuses = self.footer.status_lines().join("  ·  ");
        h_flex()
            .flex_none()
            .h(px(26.))
            .px_3()
            .gap_4()
            .justify_between()
            .border_t_1()
            .border_color(theme.status_bar_border)
            .bg(theme.status_bar)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.5))
                    .truncate()
                    .child(left),
            )
            .child(div().min_w_0().truncate().child(statuses))
    }
}
