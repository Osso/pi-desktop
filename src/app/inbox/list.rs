//! Inbox list rendering, badge counts, and entry navigation.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::{Palette, list_row};

use super::super::rpx;
use super::{ChatView, IdleDismissal, InboxOpen, View};
use crate::server::{IdleSession, InboxItem, InboxState, SecretPromptItem};
use crate::theme::tokens;

/// What a question's or a password prompt's row shows.
struct WaitingRow {
    key: String,
    icon: Lucide,
    title: String,
    source: String,
    state: InboxState,
}

impl ChatView {
    pub(in crate::app) fn render_inbox_view(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.inbox_shown() {
            return None;
        }
        let items = self.hosts.inbox();
        let escalated_unavailable = self.hosts.question_store_offline();
        let list_error = self.hosts.question_error();
        let idle = self.idle_sessions();
        let secrets = self.hosts.secret_prompts();
        let empty = secrets.is_empty() && items.is_empty() && idle.is_empty();
        if self.inbox_list_only() {
            self.sync_inbox_cursor();
        }
        let now = super::sidebar::unix_now();
        let idle_rows: Vec<AnyElement> = idle
            .iter()
            .map(|item| self.render_idle_row(item, now, cx))
            .collect();
        let mut rows: Vec<_> = secrets
            .into_iter()
            .map(|item| self.render_secret_row(item, cx))
            .collect();
        for item in items {
            rows.push(self.render_question_row(item, cx));
        }
        let list = v_flex()
            .id("inbox-view")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.inbox_scroll)
            .gap_1()
            .pt_4()
            .child(
                v_flex()
                    .flex_none()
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
                    )),
            )
            .children(rows)
            .when(!idle_rows.is_empty(), |el| {
                el.child(
                    div()
                        .flex_none()
                        .pt_3()
                        .pb_1()
                        .text_xs()
                        .text_color(tokens::muted_text(cx))
                        .child("Idle sessions"),
                )
                .children(idle_rows)
            });
        Some(
            div()
                .flex_1()
                .min_h_0()
                .px_5()
                .child(super::rows::full_height_column(list))
                .into_any_element(),
        )
    }

    fn sync_inbox_cursor(&mut self) {
        let entries = self.inbox_entries();
        if !(self.inbox_cursor.as_ref()).is_some_and(|cursor| entries.contains(cursor)) {
            self.inbox_cursor = entries.into_iter().next();
            self.inbox_scroll.set_offset(Default::default());
        }
    }

    fn render_question_row(&self, item: InboxItem, cx: &mut Context<Self>) -> AnyElement {
        let source = match &item.agent_id {
            Some(agent) => format!("{} · {} · {agent}", item.host_id, item.session),
            None => format!("{} · {}", item.host_id, item.session),
        };
        let row = WaitingRow {
            key: format!("inbox-question-{}-{}", item.host, item.question_id),
            icon: Lucide::MessageCircleQuestionMark,
            title: item.title,
            source,
            state: item.state,
        };
        self.render_waiting_row(InboxOpen::Question(item.host, item.question_id), row, cx)
    }

    fn render_secret_row(&self, item: SecretPromptItem, cx: &mut Context<Self>) -> AnyElement {
        let (host, prompt) = (item.host, item.prompt);
        let row = WaitingRow {
            key: format!(
                "inbox-secret-{host}-{}-{}",
                prompt.session_id, prompt.dialog_id
            ),
            icon: Lucide::KeyRound,
            title: prompt.title,
            source: format!("{} · {}", item.host_id, item.session),
            state: item.state,
        };
        let entry = InboxOpen::Secret(host, prompt.session_id, prompt.dialog_id);
        self.render_waiting_row(entry, row, cx)
    }

    fn render_waiting_row(
        &self,
        entry: InboxOpen,
        row: WaitingRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let selected = self.highlighted_inbox_entry() == Some(&entry);
        let unavailable = matches!(row.state, InboxState::Offline | InboxState::Unavailable);
        let id = SharedString::from(row.key.clone());
        list_row(id, &Palette::of(cx), row.title.clone(), selected)
            .flex_none()
            .debug_selector(move || row.key)
            .aria_description(format!("{} · {}", row.source, row.state.label()))
            .w_full()
            .px_2()
            .py_1()
            .gap_2()
            .items_start()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.inbox_shown() && this.inbox_entries().contains(&entry) {
                    this.open_inbox_entry(entry.clone(), cx);
                }
            }))
            .child(
                Icon::new(row.icon)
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
                            .child(row.title),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .text_size(rems(0.75))
                            .text_color(tokens::muted_text(cx).opacity(0.85))
                            .child(div().min_w_0().truncate().child(row.source))
                            .child(div().flex_none().child("·"))
                            .child(div().flex_none().child(row.state.label())),
                    ),
            )
            .into_any_element()
    }

    fn highlighted_inbox_entry(&self) -> Option<&InboxOpen> {
        self.inbox_entry().or(self.inbox_cursor.as_ref())
    }

    pub(in crate::app) fn on_inbox_key(
        &mut self,
        key: &Keystroke,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.inbox_list_only()
            || !self.root_focus.is_focused(window)
            || self.picker.is_some()
            || self.session.dialog.is_some()
        {
            return false;
        }
        if key.modifiers != Modifiers::default()
            || !matches!(key.key.as_str(), "up" | "down" | "enter")
        {
            return false;
        }
        let entries = self.inbox_entries();
        let Some(index) = entries
            .iter()
            .position(|entry| Some(entry) == self.inbox_cursor.as_ref())
        else {
            return true;
        };
        let next = match key.key.as_str() {
            "enter" => {
                self.open_inbox_entry(entries[index].clone(), cx);
                return true;
            }
            "up" => index.saturating_sub(1),
            _ => (index + 1).min(entries.len() - 1),
        };
        // The header is one child; idle rows also follow the group label.
        let idle = matches!(entries[next], InboxOpen::Session(..));
        self.inbox_scroll
            .scroll_to_item(next + 1 + usize::from(idle));
        self.inbox_cursor = Some(entries[next].clone());
        cx.notify();
        true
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
                    .child("No questions, password prompts or idle sessions.")
            }),
        ]
        .into_iter()
        .flatten()
    }

    /// Idle sessions for the inbox and its badge. The open session counts as
    /// busy as soon as its own turn starts, before the hub's summary says so.
    pub(in crate::app) fn idle_sessions(&self) -> Vec<IdleSession> {
        self.hosts.idle_sessions(self.attached_turn())
    }

    /// The sidebar badge: password prompts, open questions and idle sessions.
    pub(in crate::app) fn inbox_badge_count(&self) -> usize {
        self.hosts.secret_prompts().len() + self.hosts.inbox_count() + self.idle_sessions().len()
    }

    /// Every inbox entry in list order: password prompts, questions, then
    /// idle sessions.
    fn inbox_entries(&self) -> Vec<InboxOpen> {
        let secrets = self.hosts.secret_prompts().into_iter().map(|item| {
            InboxOpen::Secret(item.host, item.prompt.session_id, item.prompt.dialog_id)
        });
        let questions = self
            .hosts
            .inbox()
            .into_iter()
            .map(|item| InboxOpen::Question(item.host, item.question_id));
        let sessions = self
            .idle_sessions()
            .into_iter()
            .map(|item| InboxOpen::Session(item.host, item.session_id));
        secrets.chain(questions).chain(sessions).collect()
    }

    /// Ctrl+I: open the next inbox entry in the main panel, cycling from the
    /// open one.
    pub(in crate::app) fn open_next_question(&mut self, cx: &mut Context<Self>) {
        let entries = self.inbox_entries();
        let next = entries
            .iter()
            .rposition(|entry| self.is_open_inbox_entry(entry))
            .and_then(|ix| entries.get(ix + 1))
            .or_else(|| entries.first())
            .cloned();
        match next {
            Some(entry) => self.open_inbox_entry(entry, cx),
            None => {
                self.leave_new_session_start();
                self.view = View::Inbox { open: None };
                cx.notify();
            }
        }
    }

    /// A password prompt is open while its session's transcript shows.
    fn is_open_inbox_entry(&self, entry: &InboxOpen) -> bool {
        match entry {
            InboxOpen::Secret(host, session_id, id) if !self.is_broker_entry(*host, id) => {
                matches!(self.view, View::Transcript) && self.is_open(*host, session_id)
            }
            _ => self.inbox_entry() == Some(entry),
        }
    }

    fn is_broker_entry(&self, host: usize, id: &str) -> bool {
        self.hosts.list[host]
            .secret_prompts
            .iter()
            .any(|p| p.dialog_id == id && p.broker.is_some())
    }

    /// Only extension prompts require a session attachment.
    fn open_inbox_entry(&mut self, entry: InboxOpen, cx: &mut Context<Self>) {
        if let InboxOpen::Secret(host, session_id, id) = &entry
            && !self.is_broker_entry(*host, id)
        {
            self.open_session(*host, session_id, cx);
            return;
        }
        if let InboxOpen::Session(host, session_id) = &entry {
            self.open_session(*host, session_id, cx);
            // The prompt box takes the keyboard once the session shows.
            self.composer.focus_after_navigation = true;
        }
        self.leave_new_session_start();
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
        let (host, session_id) = (item.host, item.session_id.clone());
        let idle = if self.hosts.is_unloading(host, &session_id) {
            "unloading…".into()
        } else {
            crate::picker::turn_label(item.turn, false, now).0
        };
        let key = format!("inbox-session-{host}-{session_id}");
        let selected = self.idle_row_is_selected(item);
        list_row(
            SharedString::from(key.clone()),
            &Palette::of(cx),
            item.label.clone(),
            selected,
        )
        .flex_none()
        .debug_selector(move || key.clone())
        .aria_description(format!("{} · {idle}", item.host_id))
        .w_full()
        .px_2()
        .py_1()
        .gap_2()
        .items_start()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| this.open_idle_session(host, &session_id, cx)))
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

    fn idle_row_is_selected(&self, item: &IdleSession) -> bool {
        matches!(
            self.highlighted_inbox_entry(),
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
            .child(Self::render_idle_unload(item, cx))
            .child(Self::render_idle_dismiss(item.clone(), cx))
            .child(Self::render_idle_stop(item, cx))
    }

    /// Stays in place while the unload runs, so a second click cannot reach
    /// another button; `Hosts::unload_session` sends the request once.
    fn render_idle_unload(item: &IdleSession, cx: &mut Context<Self>) -> impl IntoElement {
        let (host, session_id) = (item.host, item.session_id.clone());
        let name = format!("Unload {}", item.label);
        super::sidebar::icon_button(("inbox-unload-session", host), Lucide::Moon, name, cx)
            .debug_selector({
                let session_id = session_id.clone();
                move || format!("inbox-unload-{host}-{session_id}")
            })
            .tooltip(|window, cx| {
                Tooltip::new("Unload session (frees its worker; opening it resumes it)")
                    .build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.unload_session(host, &session_id, cx);
            }))
    }

    fn render_idle_dismiss(item: IdleSession, cx: &mut Context<Self>) -> impl IntoElement {
        let (host, session_id) = (item.host, item.session_id.clone());
        let name = format!("Dismiss {}", item.label);
        super::sidebar::icon_button(("inbox-dismiss-session", host), Lucide::X, name, cx)
            .debug_selector(move || format!("inbox-dismiss-{host}-{session_id}"))
            .tooltip(|window, cx| {
                Tooltip::new("Dismiss (listed again after its next turn)").build(window, cx)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.dismiss_idle_session(&item, IdleDismissal::ThisTurn, window, cx);
            }))
    }

    fn render_idle_stop(item: &IdleSession, cx: &mut Context<Self>) -> impl IntoElement {
        let (host, stop_id) = (item.host, item.session_id.clone());
        let name = format!("Stop {}", item.label);
        super::sidebar::icon_button(("inbox-stop-session", host), Lucide::CircleStop, name, cx)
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
