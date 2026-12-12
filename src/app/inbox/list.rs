//! Inbox list rendering, badge counts, and entry navigation.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::super::rpx;
use super::{ChatView, IdleDismissal, InboxOpen, View};
use crate::server::{IdleSession, InboxState};
use crate::theme::tokens;

impl ChatView {
    pub(in crate::app) fn render_inbox_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.inbox_shown() {
            return None;
        }
        let items = self.hosts.inbox();
        let escalated_unavailable = self.hosts.question_store_offline();
        let list_error = self.hosts.question_error();
        let idle = self.idle_sessions();
        let empty = items.is_empty() && idle.is_empty();
        let now = super::sidebar::unix_now();
        let idle_rows: Vec<AnyElement> = idle
            .iter()
            .map(|item| self.render_idle_row(item, now, cx))
            .collect();
        let rows: Vec<AnyElement> = items
            .into_iter()
            .map(|item| {
                let theme = cx.theme();
                let open = self
                    .inbox_open()
                    .is_some_and(|(host, id)| host == item.host && id == item.question_id);
                let unavailable =
                    matches!(item.state, InboxState::Offline | InboxState::Unavailable);
                let source = match &item.agent_id {
                    Some(agent) => format!("{} · {} · {agent}", item.host_id, item.session),
                    None => format!("{} · {}", item.host_id, item.session),
                };
                let (host, question_id) = (item.host, item.question_id);
                h_flex()
                    .id(SharedString::from(format!(
                        "inbox-question-{host}-{question_id}"
                    )))
                    .debug_selector(|| format!("inbox-question-{host}-{question_id}"))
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
                        let View::Inbox { open } = &mut this.view else {
                            return;
                        };
                        *open = Some(InboxOpen::Question(host, question_id.clone()));
                        cx.notify();
                    }))
                    .child(
                        Icon::new(Lucide::MessageCircleQuestionMark)
                            .size(rpx(14.))
                            .mt(rpx(2.))
                            .flex_none()
                            .text_color(match unavailable {
                                true => tokens::muted_text(cx).opacity(0.7),
                                false => tokens::awaiting_input(cx),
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
                                        true => tokens::muted_text(cx),
                                        false => theme.foreground,
                                    })
                                    .child(item.title),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .text_size(rems(0.75))
                                    .text_color(tokens::muted_text(cx).opacity(0.85))
                                    .child(div().min_w_0().truncate().child(source))
                                    .child(div().flex_none().child("·"))
                                    .child(div().flex_none().child(item.state.label())),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        let list = Self::render_inbox_list(
            rows,
            idle_rows,
            list_error,
            escalated_unavailable,
            empty,
            cx,
        );
        Some(
            div()
                .id("inbox-view")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px_5()
                .pt_4()
                .child(super::rows::column(list))
                .into_any_element(),
        )
    }

    fn render_inbox_list(
        rows: Vec<AnyElement>,
        idle_rows: Vec<AnyElement>,
        list_error: Option<String>,
        escalated_unavailable: bool,
        empty: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .gap_1()
            .child(
                div()
                    .pb_2()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Inbox"),
            )
            .children(Self::render_inbox_messages(
                list_error,
                escalated_unavailable,
                empty,
                cx,
            ))
            .children(rows)
            .when(!idle_rows.is_empty(), |el| {
                el.child(
                    div()
                        .pt_3()
                        .pb_1()
                        .text_xs()
                        .text_color(tokens::muted_text(cx))
                        .child("Idle sessions"),
                )
                .children(idle_rows)
            })
    }

    fn render_inbox_messages(
        list_error: Option<String>,
        escalated_unavailable: bool,
        empty: bool,
        cx: &mut Context<Self>,
    ) -> impl Iterator<Item = Div> {
        [
            list_error.map(|error| {
                div()
                    .text_xs()
                    .text_color(tokens::error(cx))
                    .child(format!("Questions unavailable: {error}"))
            }),
            escalated_unavailable.then(|| {
                div()
                    .text_xs()
                    .text_color(tokens::error(cx))
                    .child("Escalated questions are unavailable while their machine is offline.")
            }),
            empty.then(|| {
                div()
                    .text_sm()
                    .text_color(tokens::muted_text(cx))
                    .child("No questions or idle sessions.")
            }),
        ]
        .into_iter()
        .flatten()
    }

    /// Idle sessions for the inbox and its badge. The open session counts as
    /// busy as soon as its own turn starts, before the hub's summary says so.
    pub(in crate::app) fn idle_sessions(&self) -> Vec<IdleSession> {
        let busy_here = self
            .attached_turn()
            .filter(|(_, busy)| *busy)
            .map(|(selected, _)| selected.clone());
        let mut items = self.hosts.idle_sessions();
        items.retain(|item| {
            busy_here
                .as_ref()
                .is_none_or(|s| s.host != item.host || s.session_id != item.session_id)
        });
        items
    }

    /// The sidebar badge: open questions and idle sessions.
    pub(in crate::app) fn inbox_badge_count(&self) -> usize {
        self.hosts.inbox_count() + self.idle_sessions().len()
    }

    /// Every inbox entry in list order: questions, then idle sessions.
    fn inbox_entries(&self) -> Vec<InboxOpen> {
        let questions = self
            .hosts
            .inbox()
            .into_iter()
            .map(|item| InboxOpen::Question(item.host, item.question_id));
        let sessions = self
            .idle_sessions()
            .into_iter()
            .map(|item| InboxOpen::Session(item.host, item.session_id));
        questions.chain(sessions).collect()
    }

    /// Ctrl+I: open the next inbox entry in the main panel, cycling from the
    /// open one.
    pub(in crate::app) fn open_next_question(&mut self, cx: &mut Context<Self>) {
        let entries = self.inbox_entries();
        let next = self
            .inbox_entry()
            .and_then(|open| entries.iter().position(|entry| entry == open))
            .and_then(|ix| entries.get(ix + 1))
            .or_else(|| entries.first())
            .cloned();
        match next {
            Some(entry) => self.open_inbox_entry(entry, cx),
            None => {
                self.view = View::Inbox { open: None };
                cx.notify();
            }
        }
    }

    /// Show `entry`'s panel; an idle session is opened (attached) first.
    fn open_inbox_entry(&mut self, entry: InboxOpen, cx: &mut Context<Self>) {
        if let InboxOpen::Session(host, session_id) = &entry {
            self.open_session(*host, session_id, cx);
            // The prompt box takes the keyboard once the session shows.
            self.composer.focus_after_navigation = true;
        }
        self.view = View::Inbox { open: Some(entry) };
        cx.notify();
    }

    /// A click on an idle session row, when the row still lists that session.
    fn open_idle_session(&mut self, host: usize, session_id: &str, cx: &mut Context<Self>) {
        let listed = self
            .idle_sessions()
            .iter()
            .any(|item| item.host == host && item.session_id == session_id);
        if self.inbox_shown() && listed {
            self.open_inbox_entry(InboxOpen::Session(host, session_id.to_owned()), cx);
        }
    }

    fn render_idle_row(&self, item: &IdleSession, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let open = self.idle_row_is_open(item);
        let (idle, _) = crate::picker::turn_label(item.turn, None, now);
        let (host, session_id) = (item.host, item.session_id.clone());
        let key = format!("inbox-session-{host}-{session_id}");
        h_flex()
            .id(SharedString::from(key.clone()))
            .debug_selector(move || key.clone())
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
            .on_click(
                cx.listener(move |this, _, _, cx| this.open_idle_session(host, &session_id, cx)),
            )
            .child(
                Icon::new(Lucide::MessageSquareReply)
                    .size(rpx(14.))
                    .mt(rpx(2.))
                    .flex_none()
                    .text_color(tokens::awaiting_input(cx)),
            )
            .child(Self::render_idle_label(item, &idle, cx))
            .child(Self::render_idle_actions(item, cx))
            .context_menu(Self::idle_menu(item.clone(), cx))
            .into_any_element()
    }

    fn idle_menu(
        item: IdleSession,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let view = cx.entity().downgrade();
        move |menu, _, _| {
            let (view, item) = (view.clone(), item.clone());
            menu.item(
                PopupMenuItem::new("Always ignore").on_click(move |_, window, cx| {
                    if let Err(err) = view.update(cx, |chat, cx| {
                        chat.dismiss_idle_session(&item, IdleDismissal::Always, window, cx);
                    }) {
                        log::warn!("ignore idle session: {err}");
                    }
                }),
            )
        }
    }

    fn idle_row_is_open(&self, item: &IdleSession) -> bool {
        matches!(
            self.inbox_entry(),
            Some(InboxOpen::Session(host, id)) if *host == item.host && *id == item.session_id
        )
    }

    fn render_idle_label(
        item: &IdleSession,
        idle: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .text_xs()
                    .text_color(theme.foreground)
                    .child(item.label.clone()),
            )
            .child(
                div()
                    .truncate()
                    .text_size(rems(0.75))
                    .text_color(tokens::muted_text(cx).opacity(0.85))
                    .child(format!("{} · {idle}", item.host_id)),
            )
    }

    fn render_idle_actions(item: &IdleSession, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_none()
            .child(Self::render_idle_dismiss(item.clone(), cx))
            .child(Self::render_idle_stop(
                item.host,
                item.session_id.clone(),
                cx,
            ))
    }

    fn render_idle_dismiss(item: IdleSession, cx: &mut Context<Self>) -> impl IntoElement {
        let (host, session_id) = (item.host, item.session_id.clone());
        super::sidebar::icon_button(("inbox-dismiss-session", host), Lucide::X, cx)
            .debug_selector(move || format!("inbox-dismiss-{host}-{session_id}"))
            .tooltip(|window, cx| {
                Tooltip::new("Dismiss (listed again after its next turn)").build(window, cx)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.dismiss_idle_session(&item, IdleDismissal::ThisTurn, window, cx);
            }))
    }

    fn render_idle_stop(host: usize, stop_id: String, cx: &mut Context<Self>) -> impl IntoElement {
        super::sidebar::icon_button(("inbox-stop-session", host), Lucide::CircleStop, cx)
            .debug_selector({
                let stop_id = stop_id.clone();
                move || format!("inbox-stop-{host}-{stop_id}")
            })
            .tooltip(|window, cx| {
                Tooltip::new("Stop session (ends its worker; resume it later)").build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.stop_session(host, &stop_id, cx);
            }))
    }
}
