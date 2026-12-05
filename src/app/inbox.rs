//! The questions inbox, opened from the sidebar's Inbox button in place of
//! the transcript: open `ask_questions` requests for the user from every
//! machine behind the hub ([`crate::server::Hosts::inbox`]). A click opens
//! the questions form above the composer; its answer goes to the question's
//! machine as `answer_question`, without opening the session.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::rpx;
use super::{ChatView, View};
use crate::server::InboxState;
use crate::theme::tokens;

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
        let empty = items.is_empty();
        let rows: Vec<AnyElement> = items
            .into_iter()
            .map(|item| {
                let theme = cx.theme();
                let open = self
                    .inbox_open()
                    .is_some_and(|(host, id)| *host == item.host && *id == item.question_id);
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
                        *open = Some((host, question_id.clone()));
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
                            .child("No pending questions."),
                    )
                })
                .children(rows);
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

    /// Ctrl+I: open the next inbox question's form in the main panel,
    /// cycling from the open one.
    pub(super) fn open_next_question(&mut self, cx: &mut Context<Self>) {
        let items = self.hosts.inbox();
        let mut rows = items.iter();
        let next = self.inbox_open().and_then(|(host, id)| {
            rows.find(|item| item.host == *host && item.question_id == *id)?;
            rows.next()
        });
        let open = next
            .or_else(|| items.first())
            .map(|item| (item.host, item.question_id.clone()));
        self.view = View::Inbox { open };
        cx.notify();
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
        chat.read_with(cx, |chat, _| {
            assert_eq!(chat.inbox_open(), Some(&(0, "q".into())))
        });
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
            assert_eq!(chat.inbox_open(), Some(&(0, "replacement".into())))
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
                    (chat.hosts.list[*host].host_id.as_str(), id.as_str()),
                    (expected, "q")
                );
            }
            chat.hosts.receive(0, update("laptop", 100, 11, "answered"));
            chat.open_next_question(cx);
            let (host, id) = chat.inbox_open().unwrap();
            assert_eq!(
                (chat.hosts.list[*host].host_id.as_str(), id.as_str()),
                ("agent-server", "q")
            );
        });
    }
}
