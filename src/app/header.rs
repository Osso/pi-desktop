//! The bar above the transcript (sidebar toggle, session or agent title), the
//! empty-session placeholder, and the card style of the panels above the composer.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::ChatView;
use crate::picker::session_label;

/// Height of the transcript header and the sidebar header, so their borders line up.
pub(super) const HEADER_HEIGHT: f32 = 44.;

impl ChatView {
    /// The current session's label from the sidebar list.
    fn session_title(&self) -> String {
        let current = self.footer.session_file();
        self.sessions
            .iter()
            .find(|s| current.is_some() && s["path"].as_str() == current)
            .map(session_label)
            .unwrap_or_else(|| "New session".to_owned())
    }

    pub(super) fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let agent = self.shown_agent();
        let title = match agent {
            Some(agent) => agent.name.clone(),
            None => self.session_title(),
        };
        let detail = agent.map(|a| format!("{} agent · {}", a.agent_type, a.lifecycle));
        h_flex()
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .px_2()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                Button::new("toggle-sidebar")
                    .icon(IconName::PanelLeft)
                    .ghost()
                    .small()
                    .tooltip("Toggle sidebar (Ctrl+B)")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when_some(detail, |el, detail| {
                el.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(detail),
                )
                .child(div().flex_1())
                .child(
                    Button::new("show-main")
                        .label("Main session")
                        .ghost()
                        .small()
                        .tooltip("Alt+0")
                        .on_click(cx.listener(|this, _, _, cx| this.select_main(cx))),
                )
            })
    }

    pub(super) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_hidden = !self.sidebar_hidden;
        cx.notify();
    }

    /// Shown instead of the transcript while the session has no messages.
    pub(super) fn render_empty_state(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let cwd = std::env::current_dir()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default();
        let hints = [
            ("/", "commands, skills and prompts"),
            ("/resume", "open an earlier session"),
            ("Ctrl+L", "pick a model"),
            ("Shift+Tab", "change thinking level"),
        ];
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_2()
            .px_6()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("What should pi work on?"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .font_family(theme.mono_font_family.clone())
                    .child(cwd),
            )
            .child(
                v_flex()
                    .mt_6()
                    .gap_1p5()
                    .text_sm()
                    .children(hints.into_iter().map(|(key, what)| {
                        h_flex()
                            .gap_3()
                            .child(
                                div()
                                    .w(px(88.))
                                    .flex_none()
                                    .text_right()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_xs()
                                    .child(key),
                            )
                            .child(div().text_color(theme.muted_foreground).child(what))
                    })),
            )
    }
}

/// A floating card above the composer: pickers, dialogs, questions, suggestions.
pub(super) fn panel(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .p_3()
        .gap_2()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .shadow_md()
}
