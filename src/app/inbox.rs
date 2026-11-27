//! The questions inbox in the sidebar: open `ask_questions` requests for the
//! user from every machine behind the hub ([`crate::server::Hosts::inbox`]). A
//! click opens the questions form above the composer; its answer goes to
//! the question's machine as `answer_question`, without opening the session.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::ChatView;
use super::rpx;
use super::sidebar::section_label;
use crate::server::InboxState;
use crate::theme::tokens;

impl ChatView {
    pub(super) fn render_inbox(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let items = self.hosts.inbox();
        let escalated_unavailable = self.hosts.question_store_offline();
        let list_error = self.hosts.question_error.clone();
        if items.is_empty() && !escalated_unavailable && list_error.is_none() {
            return None;
        }
        let count = items.len();
        let rows: Vec<AnyElement> = items
            .into_iter()
            .enumerate()
            .map(|(n, item)| {
                let theme = cx.theme();
                let open = self.inbox_open.as_ref() == Some(&(item.host, item.question_id.clone()));
                let unavailable =
                    matches!(item.state, InboxState::Offline | InboxState::Unavailable);
                let source = match &item.agent_id {
                    Some(agent) => format!("{} · {} · {agent}", item.host_id, item.session),
                    None => format!("{} · {}", item.host_id, item.session),
                };
                let (host, question_id) = (item.host, item.question_id.clone());
                h_flex()
                    .id(("inbox", n))
                    .w_full()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_start()
                    .rounded_md()
                    .cursor_pointer()
                    .map(|el| match open {
                        true => el.bg(theme.accent.opacity(0.55)),
                        false => el.hover(|el| el.bg(theme.accent)),
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.inbox_open = Some((host, question_id.clone()));
                        cx.notify();
                    }))
                    .child(
                        Icon::new(Lucide::MessageCircleQuestionMark)
                            .size(rpx(14.))
                            .mt(rpx(2.))
                            .flex_none()
                            .text_color(match unavailable {
                                true => theme.muted_foreground.opacity(0.5),
                                false => tokens::awaiting_input(),
                            }),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(match unavailable {
                                        true => theme.muted_foreground,
                                        false => theme.foreground,
                                    })
                                    .child(item.title),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .text_size(rems(0.75))
                                    .text_color(theme.muted_foreground.opacity(0.7))
                                    .child(div().min_w_0().truncate().child(source))
                                    .child(div().flex_none().child("·"))
                                    .child(div().flex_none().child(item.state.label())),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        let theme = cx.theme();
        Some(
            v_flex()
                .px_2()
                .pt_2()
                .child(
                    h_flex()
                        .justify_between()
                        .child(section_label("QUESTIONS", cx))
                        .child(
                            div()
                                .mb_1()
                                .mr_2()
                                .text_size(rems(0.75))
                                .text_color(theme.muted_foreground.opacity(0.6))
                                .child(count.to_string()),
                        ),
                )
                .when_some(list_error, |el, error| {
                    el.child(
                        div()
                            .px_2()
                            .pb_1()
                            .text_size(rems(0.75))
                            .text_color(tokens::error())
                            .child(format!("Questions unavailable: {error}")),
                    )
                })
                .when(escalated_unavailable, |el| {
                    el.child(
                        div()
                            .px_2()
                            .pb_1()
                            .text_size(rems(0.75))
                            .text_color(tokens::error())
                            .child("Escalated questions are unavailable while their machine is offline."),
                    )
                })
                .children(rows)
                .pb_1()
                .into_any_element(),
        )
    }

    /// "From <machine> · <session>" above an inbox question's form.
    pub(super) fn inbox_source(&self, host: usize, question_id: &str) -> String {
        let item = self
            .hosts
            .inbox()
            .into_iter()
            .find(|i| i.host == host && i.question_id == question_id);
        match item {
            Some(item) if item.state == InboxState::Offline => format!(
                "From {} · {} (machine offline: answer when it is back)",
                item.host_id, item.session
            ),
            Some(item) if item.state == InboxState::Unavailable => format!(
                "From {} · {} (escalated question store is offline)",
                item.host_id, item.session
            ),
            Some(item) => format!("From {} · {}", item.host_id, item.session),
            None => String::new(),
        }
    }
}
