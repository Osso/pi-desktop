//! Answers that did not reach their question: it went away before the user sent
//! them, or its machine refused them. A message says so, and typed text goes
//! to the prompt box of the session that asked. An answer lost with the link
//! goes back to its form instead.

use gpui_kit::{App, Context};
use serde_json::Value;

use super::ChatView;
use super::hosts::Selected;
use super::questions_panel::QuestionsPanel;
use super::restart::questions::QuestionDraft;
use crate::server::Host;

/// A form's answer and the session that asked.
pub(super) struct UnsentAnswer {
    owner: Selected,
    /// The first question's text.
    question: String,
    /// The answered questions with their answers; empty when nothing was typed.
    text: String,
    images: bool,
    /// A sent answer as typed, for the case that the link drops with it.
    pub(super) draft: Option<QuestionDraft>,
    /// The link ended before the machine's reply.
    link_lost: bool,
}

impl UnsentAnswer {
    /// None when the form holds no answer, or is an approval.
    pub(super) fn from_panel(panel: &QuestionsPanel, cx: &App) -> Option<Self> {
        let owner = panel.owner.clone()?;
        let form = &panel.form;
        let questions = &form.request.questions;
        let images = panel.images.iter().any(|images| !images.is_empty());
        let typed = (panel.inputs.iter()).any(|input| !input.read(cx).value().trim().is_empty());
        let chosen = form.selections().iter().any(|labels| !labels.is_empty());
        if !(typed || chosen || images) {
            return None;
        }
        let answers = form.answers();
        let answered = questions.iter().filter_map(|question| {
            let answer = answers[&question.question].as_str()?;
            (!answer.is_empty()).then(|| format!("{}\n{answer}", question.question))
        });
        Some(Self {
            owner,
            question: questions.first()?.question.clone(),
            text: match typed {
                true => answered.collect::<Vec<_>>().join("\n\n"),
                false => String::new(),
            },
            images,
            draft: None,
            link_lost: false,
        })
    }

    /// What happened to the answer, and where its text now is.
    fn describe(&self, session: &str, outcome: &str) -> String {
        let outcome = outcome.trim_end_matches('.');
        let mut message = format!("Your answer to “{}” {outcome}.", self.question);
        if !self.text.is_empty() {
            message.push_str(&format!(" It is now in the prompt box of {session}."));
        }
        if self.images {
            message.push_str(" Its images were not kept.");
        }
        message
    }
}

impl ChatView {
    /// The open form's question was answered elsewhere or withdrawn. True when
    /// the form held an answer.
    pub(super) fn keep_answer_of_closed_question(&mut self, cx: &mut Context<Self>) -> bool {
        self.read_question_inputs(cx);
        let unsent = (self.questions.as_ref()).and_then(|p| UnsentAnswer::from_panel(p, cx));
        let Some(unsent) = unsent else {
            return false;
        };
        let message = self.return_answer(
            unsent,
            "was not sent: the question was answered elsewhere or withdrawn",
        );
        self.session_action_errors.push(message);
        true
    }

    /// Keep the open form's answer until its machine confirms it.
    pub(super) fn remember_sent_answer(&mut self, cx: &App) {
        let Some(panel) = &self.questions else {
            return;
        };
        let Some(mut answer) = UnsentAnswer::from_panel(panel, cx) else {
            return;
        };
        answer.draft = self.capture_question_draft(cx);
        let host = panel.inbox.unwrap_or(answer.owner.host);
        let id = panel.form.request.id.clone();
        self.sent_answers.insert((host, id), answer);
    }

    /// No reply comes any more for the answers sent to the `lost` machines.
    pub(super) fn answers_lost_link(&mut self, lost: impl Fn(&Host) -> bool) {
        for ((host, _), answer) in &mut self.sent_answers {
            answer.link_lost |= lost(&self.hosts.list[*host]);
        }
    }

    /// Machine `host` listed its questions after a link loss: an answer whose
    /// question is still open did not arrive, so its form offers it again.
    pub(super) fn return_lost_answers(&mut self, host: usize) {
        let lost: Vec<_> = (self.sent_answers)
            .extract_if(|(ix, _), answer| *ix == host && answer.link_lost)
            .collect();
        for ((_, id), answer) in lost {
            if let Some(draft) = answer.draft {
                self.keep_question_draft(draft);
            }
            // The server lists a session's live dialog as `<session>:<id>`.
            let listed = [format!("{}:{id}", answer.owner.session_id), id];
            let open = |id: &String| {
                (self.hosts.question(host, id)).is_some_and(|question| question.state == "pending")
            };
            let Some(id) = listed.iter().find(|id| open(id)) else {
                continue;
            };
            if let Some(closed) = self.closed_questions.get_mut(&host) {
                closed.remove(id);
            }
            self.session_action_errors.push(format!(
                "Your answer to “{}” did not arrive: the link was lost. It is in the question's form again; send it once more.",
                answer.question
            ));
        }
    }

    /// The machine's reply to a live question's answer; true when it refused it.
    pub(super) fn on_live_answer_response(&mut self, host: usize, response: &Value) -> bool {
        if response["type"] != "response" || response["command"] != "extension_ui_response" {
            return false;
        }
        let id = response["id"].as_str().unwrap_or_default();
        if response["success"] == false {
            let error = response["error"].as_str().unwrap_or("unknown error");
            return self.answer_refused(host, id, error);
        }
        self.sent_answers.remove(&(host, id.to_owned()));
        false
    }

    pub(super) fn listed_answer_failed(
        &mut self,
        host: usize,
        id: &str,
        error: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.answer_refused(host, id, error) {
            let machine = &self.hosts.list[host].host_id;
            let message = format!("The answer was not taken by {machine}: {error}");
            self.session_action_errors.push(message);
        }
        cx.notify();
    }

    /// False when no sent answer to `id` is known.
    fn answer_refused(&mut self, host: usize, id: &str, error: &str) -> bool {
        let Some(unsent) = self.sent_answers.remove(&(host, id.to_owned())) else {
            return false;
        };
        let message = self.return_answer(unsent, &format!("was refused: {error}"));
        self.session_action_errors.push(message);
        true
    }

    /// Move typed text to its session's prompt box; the message for the user.
    fn return_answer(&mut self, unsent: UnsentAnswer, outcome: &str) -> String {
        let session = self.hosts.list[unsent.owner.host]
            .session(&unsent.owner.session_id)
            .map_or_else(|| unsent.owner.session_id.clone(), |s| s.label());
        let message = unsent.describe(&session, outcome);
        self.restore_to_draft(Some(unsent.owner), unsent.text);
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_says_what_happened_and_what_was_kept() {
        let mut unsent = UnsentAnswer {
            owner: Selected {
                host: 0,
                session_id: "s1".into(),
            },
            question: "Which port?".into(),
            text: "Which port?\nuse 8080".into(),
            images: false,
            draft: None,
            link_lost: false,
        };
        assert_eq!(
            unsent.describe("Orchard", "was refused: Already resolved."),
            "Your answer to “Which port?” was refused: Already resolved. It is now in the prompt box of Orchard."
        );
        unsent.text.clear();
        unsent.images = true;
        assert_eq!(
            unsent.describe("Orchard", "was not sent"),
            "Your answer to “Which port?” was not sent. Its images were not kept."
        );
    }
}
