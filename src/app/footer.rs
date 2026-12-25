//! The status bar under the main body: cost and extension
//! status lines. The header shows the machine, cwd and branch; the composer
//! the model and the context; cards above the footer the goal and mission.

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use crate::footer::git_branch;
use crate::theme::tokens;

impl ChatView {
    /// Update footer data from `event`; true when the event is footer-only.
    pub(super) fn on_footer_event(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        let was_compacting = self.session.footer.background_compaction_active();
        if self.session.footer.apply(event) {
            // A get_state snapshot can report ongoing work, but not when it started.
            if event["method"] == "setStatus"
                && !was_compacting
                && self.session.footer.background_compaction_active()
            {
                let at = chrono::Local::now();
                let time = at.format("%H:%M:%S");
                let splices = self.session.main.push_dated_notice(
                    format!("[{time}] Background compaction started"),
                    false,
                    Some(at.timestamp_millis()),
                );
                if self.session.child.is_none() {
                    self.sync_rows(splices, cx);
                }
            }
            if event["method"] == "setStatus" && event["statusKey"] == "goal" {
                self.request_paused_goal_text(cx);
            }
            return true;
        }
        self.record_reply_speed(event, crate::app::sidebar::unix_now_ms());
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
        self.refresh_footer_with(Self::send, cx);
    }

    pub(super) fn refresh_footer_with(
        &mut self,
        send: fn(&mut Self, Value, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        // The branch is read from disk, so only for a session on this computer.
        self.session.branch = self.local_cwd().and_then(|dir| git_branch(&dir));
        send(self, json!({"type": "get_state"}), cx);
        send(self, json!({"type": "get_session_stats"}), cx);
    }

    /// None when there is nothing to show.
    pub(super) fn render_footer(&self, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let stats = self.session.footer.stats();
        let statuses = self.session.footer.status_line();
        if stats.is_empty() && statuses.is_none() {
            return None;
        }
        // The numbers on the first line, the extensions' statuses below,
        // wrapped rather than cut.
        let footer = v_flex()
            .flex_none()
            .px_3()
            .py_1()
            .gap_0p5()
            .border_t_1()
            .border_color(theme.status_bar_border)
            .bg(theme.status_bar)
            .text_xs()
            .text_color(tokens::muted_text(cx))
            .when(!stats.is_empty(), |el| el.child(div().child(stats)))
            .children(statuses.map(|line| div().child(line)));
        Some(footer.into_any_element())
    }
}
