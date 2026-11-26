//! The left sidebar: this project's sessions (click to switch) and, when
//! the session has any, its agents (`app/agents.rs`).

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use super::agents::sidebar_item;
use crate::picker::{session_age, session_label};

const SIDEBAR_WIDTH: f32 = 260.;
/// Request id of the sidebar's `list_sessions`, so its response does not open the picker.
pub(super) const SESSIONS_REQUEST: &str = "sessions-sidebar";

impl ChatView {
    /// Reload the session list: at startup, after a session change and after each run.
    pub(super) fn refresh_sessions(&mut self, cx: &mut Context<Self>) {
        self.send(
            json!({"type": "list_sessions", "scope": "cwd", "id": SESSIONS_REQUEST}),
            cx,
        );
    }

    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let agents = self.render_agents(cx);
        let current = self.footer.session_file();
        let sessions: Vec<_> = self
            .sessions
            .iter()
            .enumerate()
            .map(|(ix, session)| {
                let path = session["path"].as_str().unwrap_or_default().to_owned();
                let is_current = current == Some(path.as_str());
                render_session(session, is_current, ix, cx).when(!is_current, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.send(json!({"type": "switch_session", "sessionPath": path}), cx);
                    }))
                })
            })
            .collect();
        let theme = cx.theme();
        v_flex()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .p_2()
            .gap_1()
            .border_r_1()
            .border_color(theme.sidebar_border)
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .when_some(agents, |el, agents| {
                el.child(section_title("Agents", cx))
                    .child(v_flex().gap_0p5().children(agents))
            })
            .child(section_title("Sessions", cx))
            .child(
                v_flex()
                    .id("sidebar-sessions")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_0p5()
                    .children(sessions),
            )
            .into_any_element()
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

fn section_title(title: &'static str, cx: &App) -> Div {
    div()
        .px_2()
        .pt_2()
        .pb_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(title)
}

fn render_session(session: &Value, is_current: bool, ix: usize, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let detail = format!(
        "{} · {} msgs",
        session_age(session, unix_now()),
        session["messageCount"]
    );
    sidebar_item(("session", ix), is_current, cx)
        .child(div().truncate().child(session_label(session)))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(detail),
        )
}
