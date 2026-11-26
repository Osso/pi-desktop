//! The footer under the composer: cwd (branch), cost and context usage,
//! model, running agents and extension status lines (goal, mission, ...).

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use crate::footer::git_branch;

impl ChatView {
    /// Update footer data from `event`; true when the event is footer-only.
    pub(super) fn on_footer_event(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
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
        v_flex()
            .px_3()
            .pb_1p5()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                h_flex()
                    .justify_between()
                    .gap_4()
                    .child(div().min_w_0().truncate().child(left))
                    .child(div().flex_none().child(self.footer.model())),
            )
            .children(
                self.footer
                    .status_lines()
                    .into_iter()
                    .map(|line| div().truncate().child(line)),
            )
    }
}
