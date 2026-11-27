//! The bar above the transcript, as T3 Code's `ChatHeader.tsx`: sidebar
//! toggle, session or agent title, project badge, and the diff panel toggle;
//! also the empty-session placeholder and the card style of the panels above
//! the composer.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::ChatView;
use super::rpx;
use crate::theme::tokens;
use gpui_kit::component::tooltip::Tooltip;

/// Height of the transcript, sidebar and diff panel headers (T3 Code's 52 px), so their borders line up.
pub(super) const HEADER_HEIGHT: f32 = 52.;

impl ChatView {
    /// The open session's label from its machine's list.
    fn session_title(&self) -> String {
        match self.selected_session() {
            Some(session) => session.label(),
            None => "New session".to_owned(),
        }
    }

    pub(super) fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let agent = self.shown_agent();
        let title = match agent {
            Some(agent) => agent.name.clone(),
            None => self.session_title(),
        };
        let detail = agent.map(|a| format!("{} agent · {}", a.agent_type, a.lifecycle));
        let cwd = self.session_cwd();
        let project = std::path::Path::new(&cwd)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        let machine = self.selected_host().map(|h| h.host_id.clone());
        let diff_open = self.diff.open;
        let hub_error = self.render_hub_error(cx);
        h_flex()
            .h(rpx(HEADER_HEIGHT))
            .flex_none()
            .pl_3()
            .pr_5()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                Button::new("toggle-sidebar")
                    .icon(IconName::PanelLeft)
                    .ghost()
                    .small()
                    .tooltip("Toggle sidebar (Ctrl+B)")
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx))),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .overflow_hidden()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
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
                    })
                    .when_some(machine.filter(|_| agent.is_none()), |el, machine| {
                        el.child(badge(machine, cx))
                    })
                    .when_some(project.filter(|_| agent.is_none()), |el, project| {
                        el.child(badge(project, cx))
                    }),
            )
            .children(hub_error)
            .when(agent.is_some(), |el| {
                el.child(
                    Button::new("show-main")
                        .label("Main session")
                        .outline()
                        .xsmall()
                        .tooltip("Alt+0")
                        .on_click(cx.listener(|this, _, _, cx| this.select_main(cx))),
                )
            })
            .child(
                Button::new("toggle-diff")
                    .icon(Icon::new(Lucide::Diff).size(rpx(12.)))
                    .outline()
                    .xsmall()
                    .selected(diff_open)
                    .tooltip("Toggle diff panel")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_diff_panel(cx))),
            )
    }

    /// "Hub unreachable" while the hub connection is down; the sidebar has
    /// the details, the tooltip the reason.
    fn render_hub_error(&self, cx: &App) -> Option<AnyElement> {
        let crate::server::Status::Offline(reason) = &self.hosts.status else {
            return None;
        };
        let tip = format!("{} — {reason}\n{}", self.hosts.hub, self.hub_retry_text());
        Some(
            h_flex()
                .id("hub-unreachable")
                .flex_none()
                .h(rpx(22.))
                .px(rpx(8.))
                .gap_1p5()
                .rounded(px(6.))
                .border_1()
                .border_color(tokens::error().opacity(0.35))
                .bg(tokens::error().opacity(0.08))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(
                    Icon::new(Lucide::ServerOff)
                        .size(rpx(12.))
                        .text_color(tokens::error()),
                )
                .child("Hub unreachable")
                .into_any_element(),
        )
    }

    /// Toggles the sidebar for the current window size (see [`super::sidebar::SidebarState`]).
    pub(super) fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.sidebar.toggle(window.viewport_size().width);
        cx.notify();
    }

    /// Shown instead of the transcript while the session has no messages.
    pub(super) fn render_empty_state(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let machine = self
            .selected_host()
            .map(|h| format!("{}:", h.host_id))
            .unwrap_or_default();
        let cwd = format!("{machine}{}", self.session_cwd());
        let hints = [
            ("/", "commands, skills and prompts"),
            ("/resume", "open a session on this machine"),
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
                                    .w(rpx(88.))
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

/// An outline badge (`Badge variant="outline"`): the project name in the header.
fn badge(text: String, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .max_w(rpx(220.))
        .truncate()
        .h(rpx(20.))
        .px(rpx(6.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.input)
        .text_xs()
        .line_height(rpx(18.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .child(text)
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
