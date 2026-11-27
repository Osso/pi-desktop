//! The status bar along the window's bottom edge: cwd (branch), cost and
//! context usage, running agents and extension status lines (goal, mission, ...).
//! The model shows in the composer.

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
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
        self.footer
            .record_reply(event, crate::app::sidebar::unix_now_ms());
        match event["type"].as_str() {
            Some("agent_settled") => self.refresh_footer(cx),
            Some("message_end") if event["message"]["role"] == "assistant" => {
                self.send(json!({"type": "get_session_stats"}), cx);
            }
            _ => {}
        }
        false
    }

    pub(super) fn refresh_footer(&mut self, cx: &mut Context<Self>) {
        // The branch is read from disk, so only for a session on this computer.
        self.branch = self.local_cwd().and_then(|dir| git_branch(&dir));
        self.send(json!({"type": "get_state"}), cx);
        self.send(json!({"type": "get_session_stats"}), cx);
    }

    pub(super) fn render_footer(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let machine = self
            .selected_host()
            .map(|h| format!("{}:", h.host_id))
            .unwrap_or_default();
        let cwd = format!("{machine}{}", self.session_cwd());
        let place = match &self.branch {
            Some(branch) => format!("{cwd} ({branch})"),
            None => cwd,
        };
        let running = self.agents.list().iter().filter(|a| a.is_active()).count();
        let mut stats = self.footer.stats();
        if running > 0 {
            let agents = format!(
                "{running} agent{} running",
                if running == 1 { "" } else { "s" }
            );
            stats = if stats.is_empty() {
                agents
            } else {
                format!("{stats}  {agents}")
            };
        }
        let statuses = self.footer.status_lines();
        // As the TUI's footer: the place and the numbers on the first line,
        // the extensions' statuses below, wrapped rather than cut.
        v_flex()
            .flex_none()
            .px_3()
            .py_1()
            .gap_0p5()
            .border_t_1()
            .border_color(theme.status_bar_border)
            .bg(theme.status_bar)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                h_flex()
                    .gap_4()
                    .justify_between()
                    .child(div().min_w_0().truncate().child(place))
                    .child(div().flex_none().child(stats)),
            )
            .when(!statuses.is_empty(), |el| {
                el.child(
                    h_flex()
                        .flex_wrap()
                        .gap_x_4()
                        .children(statuses.into_iter().map(|status| div().child(status))),
                )
            })
    }
}
