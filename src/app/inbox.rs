//! The inbox, opened from the sidebar's Inbox button in place of the
//! transcript: open `ask_questions` requests for the user from every machine
//! behind the hub ([`crate::server::Hosts::inbox`]), then idle server
//! sessions ([`crate::server::Hosts::idle_sessions`]). A question's click
//! opens its form; its answer goes to the question's machine as
//! `answer_question`, without opening the session. An idle session's click
//! opens it and shows its last reply and the prompt box; a prompt sent there
//! returns to the list.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::rpx;
use super::{ChatView, InboxOpen, View};
use crate::server::{IdleSession, InboxState};
use crate::theme::tokens;
use crate::transcript::Row;

impl ChatView {
    /// The sidebar's Inbox button: show the inbox in place of the transcript,
    /// back to its list from an open question, or close it.
    pub(super) fn toggle_inbox_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view = match self.view {
            View::Inbox { open: Some(_) } => View::Inbox { open: None },
            View::Inbox { open: None } => View::Transcript,
            _ => View::Inbox { open: None },
        };
        if matches!(self.view, View::Transcript) && self.picker.is_none() {
            self.focus_questions(window, cx);
        }
        cx.notify();
    }

    /// Ctrl+, and the sidebar's Settings entry.
    pub(super) fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.view = match self.view {
            View::Settings => View::Transcript,
            _ => View::Settings,
        };
        cx.notify();
    }

    pub(super) fn render_inbox_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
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
        let list =
            v_flex()
                .gap_1()
                .child(
                    div()
                        .pb_2()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child("Inbox"),
                )
                .when_some(list_error, |el, error| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(tokens::error())
                            .child(format!("Questions unavailable: {error}")),
                    )
                })
                .when(escalated_unavailable, |el| {
                    el.child(div().text_xs().text_color(tokens::error()).child(
                        "Escalated questions are unavailable while their machine is offline.",
                    ))
                })
                .when(empty, |el| {
                    el.child(
                        div()
                            .text_sm()
                            .text_color(tokens::muted_text(cx))
                            .child("No questions or idle sessions."),
                    )
                })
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
                });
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

    /// Idle sessions for the inbox and its badge. The open session counts as
    /// busy as soon as its own turn starts, before the hub's summary says so.
    pub(super) fn idle_sessions(&self) -> Vec<IdleSession> {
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
    pub(super) fn inbox_badge_count(&self) -> usize {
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
    pub(super) fn open_next_question(&mut self, cx: &mut Context<Self>) {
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
            self.focus_after_navigation = true;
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
        let open = matches!(
            self.inbox_entry(),
            Some(InboxOpen::Session(host, id)) if *host == item.host && *id == item.session_id
        );
        let (idle, _) = crate::picker::turn_label(item.turn, None, now);
        let (host, session_id) = (item.host, item.session_id.clone());
        let stop_id = session_id.clone();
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
                    .text_color(tokens::awaiting_input()),
            )
            .child(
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
                    ),
            )
            .child(
                super::sidebar::icon_button(("inbox-stop-session", host), Lucide::CircleStop, cx)
                    .debug_selector({
                        let stop_id = stop_id.clone();
                        move || format!("inbox-stop-{host}-{stop_id}")
                    })
                    .tooltip(|window, cx| {
                        Tooltip::new("Stop session (ends its worker; resume it later)")
                            .build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stop_session(host, &stop_id, cx);
                    })),
            )
            .into_any_element()
    }

    /// The idle session opened from the inbox: where it is, its last reply
    /// and the prompt box.
    pub(super) fn render_inbox_session(
        &self,
        show_composer: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let selected = self.inbox_session()?;
        let host = &self.hosts.list[selected.host];
        let label = host
            .session(&selected.session_id)
            .map_or_else(|| selected.session_id.clone(), |s| s.label());
        let source = format!("From {} · {label}", host.host_id);
        let reply = match self.loading {
            true => None,
            false => self.render_last_reply(cx),
        };
        let note = match (self.loading, reply.is_some()) {
            (true, _) => Some("Loading…"),
            (false, false) => Some("No reply yet."),
            (false, true) => None,
        };
        Some(
            v_flex()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens::muted_text(cx))
                        .child(source),
                )
                .children(note.map(|note| {
                    div()
                        .text_sm()
                        .text_color(tokens::muted_text(cx))
                        .child(note)
                }))
                .children(reply.map(|reply| {
                    div()
                        .id("inbox-session-reply")
                        .max_h(window.viewport_size().height * 0.4)
                        .overflow_y_scroll()
                        .child(reply)
                }))
                .children(self.render_worker_stopped(cx))
                .when(show_composer && !self.worker_stopped, |el| {
                    el.child(self.render_composer(window, cx))
                })
                .into_any_element(),
        )
    }

    /// The open session's last assistant text, as the transcript shows it.
    fn render_last_reply(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rows = self.shown().rows();
        let ix = rows.iter().rposition(|row| matches!(row, Row::Text(_)))?;
        let markdown = self.markdown.get(ix)?.as_ref();
        let row_cx = self.row_context(rows, cx);
        Some(super::rows::render_row(
            ix, &rows[ix], markdown, &row_cx, cx,
        ))
    }

    /// "From <machine> · <session>" above an inbox question's form.
    pub(super) fn inbox_source(&self, host: usize, question_id: &str) -> String {
        let Some(item) = self.hosts.inbox_question(host, question_id) else {
            return String::new();
        };
        let note = match item.state {
            InboxState::Offline => " (machine offline: answer when it is back)",
            InboxState::Unavailable => " (escalated question store is offline)",
            _ => "",
        };
        format!("From {} · {}{note}", item.host_id, item.session)
    }
}

#[cfg(test)]
mod tests {

    #[gpui_kit::test]
    fn a_question_click_requires_an_open_inbox_and_a_listed_question(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{click_before_repaint, draw, open_chat};
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        let question = |revision, review: &str| json!({"type":"question_updated", "revision":revision, "question":{"questionId":"q", "sessionId":"other", "state":"pending", "review":review, "questions":[{"question":"Which build?"}]}});
        let row = |cx: &mut gpui_kit::TestAppContext| {
            draw(cx, window);
            gpui_kit::VisualTestContext::from_window(window, cx)
                .debug_bounds("inbox-question-0-q")
                .expect("listed question")
                .center()
        };
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts.receive(0, question(10, "none"));
            chat.view = super::View::Inbox { open: None };
            cx.notify();
        });
        let at = row(cx);
        click_before_repaint(cx, window, &chat, at, |chat, cx| chat.toggle_settings(cx));
        chat.read_with(cx, |chat, _| {
            assert!(
                matches!(chat.view, super::View::Settings),
                "stale row reopened the inbox"
            )
        });
        chat.update(cx, |chat, cx| {
            chat.view = super::View::Inbox { open: None };
            cx.notify();
        });
        let at = row(cx);
        click_before_repaint(cx, window, &chat, at, |chat, cx| {
            chat.hosts.receive(0, question(11, "supervisor"));
            cx.notify();
        });
        chat.read_with(cx, |chat, _| assert_eq!(chat.inbox_open(), None));
        chat.update(cx, |chat, cx| {
            chat.hosts.receive(0, question(12, "none"));
            cx.notify();
        });
        let at = row(cx);
        gpui_kit::VisualTestContext::from_window(window, cx).simulate_click(at, Default::default());
        chat.read_with(cx, |chat, _| assert_eq!(chat.inbox_open(), Some((0, "q"))));
    }

    #[gpui_kit::test]
    fn an_inbox_refresh_cannot_redirect_a_click_to_a_different_question(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        let update = |id: &str, revision: usize, time: &str| json!({"type":"question_updated", "revision":revision, "question":{"questionId":id, "sessionId":"other", "createdAt":time, "state":"pending", "review":"none", "questions":[{"question":id}]}});
        chat.update(cx, |chat, cx| {
            chat.hosts
                .receive(0, update("original", 10, "2026-12-01T10:01:00Z"));
            chat.view = super::View::Inbox { open: None };
            cx.notify();
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let at = visual
            .debug_bounds("inbox-question-0-original")
            .expect("original row")
            .center();
        visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
        chat.update(&mut visual, |chat, cx| {
            chat.hosts
                .receive(0, update("replacement", 11, "2026-12-01T10:00:00Z"));
            cx.notify();
        });
        draw(&mut visual, window);
        assert!(
            visual
                .debug_bounds("inbox-question-0-replacement")
                .unwrap()
                .contains(&at)
        );
        visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
        chat.read_with(&visual, |chat, _| assert_eq!(chat.inbox_open(), None));
        visual.simulate_click(at, Default::default());
        chat.read_with(&visual, |chat, _| {
            assert_eq!(chat.inbox_open(), Some((0, "replacement")))
        });
    }

    #[gpui_kit::test]
    fn a_question_returned_to_supervisor_review_closes_only_in_the_inbox(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use serde_json::json;

        let (window, chat) = open_chat(cx);
        let update = |revision: u64, review: &str| {
            json!({
                "type": "question_updated", "revision": revision,
                "question": {"questionId":"s1:q", "sessionId":"s1", "state":"pending",
                             "review":review, "questions":[{"question":"Which build?"}]}
            })
        };
        chat.update(cx, |chat, cx| {
            chat.hosts.receive(0, update(10, "none"));
            chat.open_next_question(cx);
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        assert!(visual.debug_bounds("question-text-0").is_some());
        visual.simulate_keystrokes("a");
        chat.update(&mut visual, |chat, cx| {
            chat.hosts.receive(0, update(11, "supervisor"));
            chat.hosts.take_outbox(0);
            cx.notify();
        });
        draw(&mut visual, window);
        assert!(visual.debug_bounds("inbox-question-0-s1:q").is_none());
        assert!(visual.debug_bounds("question-text-0").is_none());
        visual.simulate_keystrokes("ctrl-enter");
        chat.update(&mut visual, |chat, _| {
            assert!(chat.hosts.take_outbox(0).is_empty());
        });
        visual.simulate_keystrokes("escape");
        draw(&mut visual, window);
        assert!(visual.debug_bounds("question-text-0").is_some());
    }

    #[gpui_kit::test]
    fn dismissing_a_question_on_one_machine_keeps_the_other_machines_form_open(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use gpui_kit::AppContext as _;
        use serde_json::json;

        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            for (host, created) in [("laptop", 100), ("agent-server", 200)] {
                chat.hosts.receive(0, json!({
                    "type":"question_updated", "hostId":host, "revision":10,
                    "question":{"questionId":"s1:q", "sessionId":"s1", "state":"pending",
                                "review":"none", "createdAt":created, "questions":[{"question":host}]}
                }));
            }
            chat.open_next_question(cx);
        });
        let question = |cx: &gpui_kit::TestAppContext| {
            chat.read_with(cx, |chat, _| {
                chat.questions
                    .as_ref()
                    .map(|p| p.form.request.questions[0].question.clone())
            })
        };
        draw(cx, window);
        assert_eq!(question(cx).as_deref(), Some("laptop"));
        // Invoke the Inbox form's Close action. Escape in the Inbox navigates back.
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| chat.finish_questions(false, window, cx));
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, "escape"); // Return to the hub session.
        draw(cx, window);
        assert_eq!(question(cx).as_deref(), Some("agent-server"));
        chat.read_with(cx, |chat, _| assert_eq!(chat.hosts.inbox_count(), 2));
    }

    #[gpui_kit::test]
    fn an_offline_question_keeps_its_draft_until_the_user_retries(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use serde_json::json;

        let (window, chat) = open_chat(cx);
        let machine = |status| json!({"type":"machine_updated","machine":{"hostId":"laptop","status":status}});
        chat.update(cx, |chat, cx| {
            chat.links.clear(); // Inspect commands queued for the hub.
            chat.hosts.receive(0, machine("online"));
            chat.hosts.receive(0, json!({"type":"question_updated","hostId":"laptop","revision":10,
                "question":{"questionId":"q","sessionId":"build","state":"pending","review":"none","questions":[{"question":"Target?"}]}}));
            chat.open_next_question(cx);
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "l i n u");
        chat.update(cx, |chat, cx| {
            chat.hosts.receive(0, machine("offline"));
            chat.hosts.take_outbox(0);
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-enter");
        draw(cx, window);
        chat.update(cx, |chat, cx| {
            assert!(
                chat.inbox_open().is_some(),
                "a rejected submission must keep the form open"
            );
            assert!(chat.hosts.take_outbox(0).is_empty());
            chat.hosts.receive(0, machine("online"));
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "x ctrl-enter");
        chat.update(cx, |chat, _| {
            let frames = chat.hosts.take_outbox(0);
            let answers: Vec<_> = frames
                .iter()
                .filter(|f| f["type"] == "answer_question")
                .collect();
            assert_eq!(answers.len(), 1);
            assert_eq!(answers[0]["questionId"], "q");
            assert_eq!(answers[0]["hostId"], "laptop");
            assert_eq!(answers[0]["answers"], json!({"Target?":"linux"}));
            assert!(chat.inbox_open().is_none());
        });
    }

    #[gpui_kit::test]
    fn ctrl_i_walks_the_inbox_and_wraps(cx: &mut gpui_kit::TestAppContext) {
        use serde_json::json;
        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.open_next_question(cx);
            assert!(chat.inbox_open().is_none());
            let update = |host, created: u64, revision, state| {
                json!({
                    "type":"question_updated", "hostId":host, "revision":revision,
                    "question":{"questionId":"q", "sessionId":"s1", "createdAt":created,
                        "state":state, "questions":[{"question":"Build target?"}]}
                })
            };
            chat.hosts
                .receive(0, update("agent-server", 200, 10, "pending"));
            chat.hosts.receive(0, update("laptop", 100, 10, "pending"));
            for expected in ["laptop", "agent-server", "laptop"] {
                chat.open_next_question(cx);
                let (host, id) = chat.inbox_open().unwrap();
                assert_eq!(
                    (chat.hosts.list[host].host_id.as_str(), id),
                    (expected, "q")
                );
            }
            chat.hosts.receive(0, update("laptop", 100, 11, "answered"));
            chat.open_next_question(cx);
            let (host, id) = chat.inbox_open().unwrap();
            assert_eq!(
                (chat.hosts.list[host].host_id.as_str(), id),
                ("agent-server", "q")
            );
        });
    }

    /// A running server session; `turn` is `(busy, since)`.
    fn listed(
        id: &str,
        turn: Option<(bool, &str)>,
        extra: serde_json::Value,
    ) -> crate::server::SessionSummary {
        let mut summary = serde_json::json!({"sessionId": id, "name": id, "cwd": "/p",
            "status": "running", "owner": "server", "attachment": "rpc",
            "runtimeInstanceId": if id == "s1" { "r1".to_owned() } else { format!("r-{id}") }});
        if let Some((busy, since)) = turn {
            summary["turn"] = serde_json::json!({"busy": busy, "since": since});
        }
        for (key, value) in extra.as_object().into_iter().flatten() {
            summary[key] = value.clone();
        }
        crate::server::SessionSummary::from_value(&summary).unwrap()
    }

    fn open_inbox(chat: &mut super::ChatView, cx: &mut gpui_kit::Context<super::ChatView>) {
        chat.links.clear();
        chat.view = super::View::Inbox { open: None };
        cx.notify();
    }

    #[gpui_kit::test]
    fn an_idle_session_takes_a_prompt_in_the_inbox_and_returns_to_the_list(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.hosts.list[0].sessions = vec![listed(
                "s1",
                Some((false, "2026-11-28T10:00:00Z")),
                json!({}),
            )];
            for text in ["First reply", "Build passed"] {
                chat.apply_rpc(
                    json!({"type": "message_end", "message": {"role": "assistant",
                        "content": [{"type": "text", "text": text}]}}),
                    cx,
                );
            }
            open_inbox(chat, cx);
        });
        let last = chat.read_with(cx, |chat, _| chat.shown().rows().len() - 1);
        let (last_text, earlier_text) = (
            format!("message-text-{last}").leak() as &'static str,
            format!("message-text-{}", last - 1).leak() as &'static str,
        );
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        assert!(visual.debug_bounds(last_text).is_none());
        let row = visual
            .debug_bounds("inbox-session-0-s1")
            .expect("idle row")
            .center();
        visual.simulate_click(row, Default::default());
        assert!(
            visual.debug_bounds(last_text).is_some(),
            "the panel shows the last reply"
        );
        assert!(visual.debug_bounds(earlier_text).is_none());
        visual.simulate_keystrokes("h i enter");
        chat.update(&mut visual, |chat, _| {
            let frames = chat.hosts.take_outbox(0);
            let prompts: Vec<_> = frames
                .iter()
                .filter(|f| f["type"] == "session_rpc" && f["command"]["type"] == "prompt")
                .collect();
            assert_eq!(prompts.len(), 1, "{frames:?}");
            assert_eq!(prompts[0]["sessionId"], "s1");
            assert_eq!(prompts[0]["command"]["message"], "hi");
            assert!(matches!(chat.view, super::View::Inbox { open: None }));
        });
    }

    #[gpui_kit::test]
    fn the_inbox_badge_and_ctrl_i_take_questions_then_sessions_idle_longest(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use super::InboxOpen;
        use serde_json::json;
        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts.list[0].sessions = vec![
                listed("s1", Some((false, "2026-11-28T10:05:00Z")), json!({})),
                listed("s2", Some((false, "2026-11-28T10:00:00Z")), json!({})),
                listed("busy", Some((true, "2026-11-28T09:00:00Z")), json!({})),
                listed("sup", Some((false, "2026-11-28T09:00:00Z")), json!({"supervisor": true})),
                listed("tui", Some((false, "2026-11-28T09:00:00Z")), json!({"owner": "external"})),
                listed("old", None, json!({})),
            ];
            chat.hosts.receive(0, json!({"type":"question_updated", "hostId":"agent-server", "revision":10,
                "question":{"questionId":"q", "sessionId":"s1", "state":"pending", "questions":[{"question":"Target?"}]}}));
            assert_eq!(chat.inbox_badge_count(), 3);
            let mut seen = Vec::new();
            for _ in 0..4 {
                chat.open_next_question(cx);
                seen.push(chat.inbox_entry().cloned().unwrap());
            }
            assert_eq!(
                seen,
                [
                    InboxOpen::Question(0, "q".into()),
                    InboxOpen::Session(0, "s2".into()),
                    InboxOpen::Session(0, "s1".into()),
                    InboxOpen::Question(0, "q".into()),
                ]
            );
            let attaches: Vec<_> = chat
                .hosts
                .take_outbox(0)
                .into_iter()
                .filter(|f| f["type"] == "attach_session")
                .map(|f| f["sessionId"].clone())
                .collect();
            assert_eq!(attaches, [json!("s2"), json!("s1")]);
        });
    }

    #[gpui_kit::test]
    fn an_idle_rows_stop_ends_only_that_worker_without_opening_it(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.hosts.list[0].sessions = vec![
                listed("s1", Some((false, "2026-11-28T10:00:00Z")), json!({})),
                listed("s2", Some((false, "2026-11-28T10:05:00Z")), json!({})),
            ];
            open_inbox(chat, cx);
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let stop = visual
            .debug_bounds("inbox-stop-0-s2")
            .expect("stop button")
            .center();
        visual.simulate_click(stop, Default::default());
        chat.update(&mut visual, |chat, _| {
            let stops: Vec<_> = chat
                .hosts
                .take_outbox(0)
                .into_iter()
                .filter(|f| f["type"] == "stop_session" || f["type"] == "attach_session")
                .collect();
            assert_eq!(stops.len(), 1, "{stops:?}");
            assert_eq!(stops[0]["type"], "stop_session");
            assert_eq!(stops[0]["sessionId"], "s2");
            assert_eq!(stops[0]["runtimeInstanceId"], "r-s2");
            assert!(matches!(chat.view, super::View::Inbox { open: None }));
        });
    }

    #[gpui_kit::test]
    fn a_held_click_on_a_session_that_started_working_does_not_open_it(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{click_before_repaint, draw, open_chat};
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.hosts.list[0].sessions = vec![
                listed("s1", Some((false, "2026-11-28T10:00:00Z")), json!({})),
                listed("s2", Some((false, "2026-11-28T10:05:00Z")), json!({})),
            ];
            open_inbox(chat, cx);
        });
        draw(cx, window);
        let row = gpui_kit::VisualTestContext::from_window(window, cx)
            .debug_bounds("inbox-session-0-s2")
            .expect("idle row")
            .center();
        click_before_repaint(cx, window, &chat, row, |chat, _| {
            chat.hosts.list[0].sessions[1] =
                listed("s2", Some((true, "2026-11-28T10:06:00Z")), json!({}));
        });
        chat.read_with(cx, |chat, _| {
            assert!(chat.inbox_entry().is_none());
            assert_eq!(chat.selected.as_ref().unwrap().session_id, "s1");
        });
    }

    #[gpui_kit::test]
    fn an_opened_idle_session_whose_worker_ended_closes_its_panel(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.hosts.list[0].sessions = vec![listed(
                "s1",
                Some((false, "2026-11-28T10:00:00Z")),
                json!({}),
            )];
            open_inbox(chat, cx);
            chat.open_next_question(cx);
            assert!(chat.inbox_session().is_some());
        });
        draw(cx, window);
        chat.update(cx, |chat, cx| {
            let ended = json!({"sessionId": "s1", "cwd": "/p", "status": "ended"});
            chat.hosts.list[0].sessions =
                vec![crate::server::SessionSummary::from_value(&ended).unwrap()];
            cx.notify();
        });
        draw(cx, window);
        chat.read_with(cx, |chat, _| {
            assert!(matches!(chat.view, super::View::Inbox { open: None }));
        });
    }

    #[gpui_kit::test]
    fn a_shell_command_from_an_idle_panel_shows_its_output_in_the_transcript(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.hosts.list[0].sessions = vec![listed(
                "s1",
                Some((false, "2026-11-28T10:00:00Z")),
                json!({}),
            )];
            open_inbox(chat, cx);
            chat.open_next_question(cx);
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        visual.simulate_keystrokes("! e c h o space h i enter");
        chat.update(&mut visual, |chat, _| {
            let frames = chat.hosts.take_outbox(0);
            let bash: Vec<_> = frames
                .iter()
                .filter(|f| f["type"] == "session_rpc" && f["command"]["type"] == "bash")
                .collect();
            assert_eq!(bash.len(), 1, "{frames:?}");
            assert_eq!(bash[0]["sessionId"], "s1");
            assert_eq!(bash[0]["command"]["command"], "echo hi");
            assert!(matches!(chat.view, super::View::Transcript));
        });
    }

    #[gpui_kit::test]
    fn an_idle_session_opened_from_the_inbox_attaches_and_takes_the_prompt(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        let attach = chat.update(cx, |chat, cx| {
            chat.hosts.list[0].sessions = vec![
                listed("s1", Some((true, "2026-11-28T10:00:00Z")), json!({})),
                listed("s2", Some((false, "2026-11-28T10:05:00Z")), json!({})),
            ];
            open_inbox(chat, cx);
            chat.open_next_question(cx);
            assert_eq!(chat.selected.as_ref().unwrap().session_id, "s2");
            chat.hosts
                .take_outbox(0)
                .into_iter()
                .find(|f| f["type"] == "attach_session" && f["sessionId"] == "s2")
                .expect("s2 attach")
        });
        draw(cx, window);
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        assert!(
            visual.debug_bounds("message-text-0").is_none(),
            "still loading"
        );
        chat.update(&mut visual, |chat, cx| {
            let reply = json!({"type": "response", "id": attach["id"], "command": "attach_session",
                "success": true, "data": {"mode": "control", "runtimeInstanceId": "r-s2",
                "firstSequence": 0, "snapshot": {"get_messages": {"messages": [
                    {"role": "assistant", "content": [{"type": "text", "text": "Deployed."}]}]}}}});
            for event in chat.hosts.receive(0, reply) {
                chat.on_hub_event(0, event, cx);
            }
            cx.notify();
        });
        draw(&mut visual, window);
        assert!(
            visual.debug_bounds("message-text-0").is_some(),
            "the panel shows s2's reply"
        );
        visual.simulate_keystrokes("o k enter");
        chat.update(&mut visual, |chat, _| {
            let prompts: Vec<_> = chat
                .hosts
                .take_outbox(0)
                .into_iter()
                .filter(|f| f["type"] == "session_rpc" && f["command"]["type"] == "prompt")
                .collect();
            assert_eq!(prompts.len(), 1);
            assert_eq!(prompts[0]["sessionId"], "s2");
            assert_eq!(prompts[0]["command"]["message"], "ok");
            assert!(matches!(chat.view, super::View::Inbox { open: None }));
        });
    }
}
