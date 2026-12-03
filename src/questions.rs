//! `ask_questions` requests from pi (`extension_ui_request` with
//! `method: "questions"`) and the form state that answers them.
//!
//! Answers follow pi's TUI panel: a single-choice answer is the chosen label,
//! or the "Other" text when given; a multi-choice answer joins the chosen
//! labels in option order, then the "Other" text, with ", "; a free-text
//! question's answer is its text.

use serde_json::{Map, Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub label: String,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub question: String,
    pub header: Option<String>,
    /// Empty for a free-text question.
    pub options: Vec<Choice>,
    pub multi_select: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuestionsRequest {
    pub id: String,
    pub questions: Vec<Question>,
    /// The `ask_questions` call asking them.
    pub tool_call_id: Option<String>,
}

impl QuestionsRequest {
    /// Decode an `extension_ui_request` with `method: "questions"`.
    pub fn from_event(event: &Value) -> Option<Self> {
        Self::from_fields(
            event["id"].as_str()?,
            &event["questions"],
            event["toolCallId"].as_str(),
        )
    }

    /// The live dialog and the hub summary use different ID fields but the same questions.
    pub(crate) fn from_fields(
        id: &str,
        questions: &Value,
        tool_call_id: Option<&str>,
    ) -> Option<Self> {
        let questions = questions
            .as_array()?
            .iter()
            .map(|q| Question {
                question: q["question"].as_str().unwrap_or_default().to_owned(),
                header: q["header"].as_str().map(str::to_owned),
                options: q["options"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .map(|o| Choice {
                        label: o["label"].as_str().unwrap_or_default().to_owned(),
                        description: o["description"].as_str().map(str::to_owned),
                    })
                    .collect(),
                multi_select: q["multiSelect"].as_bool() == Some(true),
            })
            .collect();
        Some(Self {
            id: id.to_owned(),
            questions,
            tool_call_id: tool_call_id.map(str::to_owned),
        })
    }
}

/// What the user has entered for one request.
#[derive(Clone, Debug, PartialEq)]
pub struct QuestionsForm {
    pub request: QuestionsRequest,
    /// Chosen labels per question.
    selected: Vec<Vec<String>>,
    /// "Other" (or free) text per question.
    other: Vec<String>,
}

impl QuestionsForm {
    pub fn new(request: QuestionsRequest) -> Self {
        let n = request.questions.len();
        Self {
            request,
            selected: vec![Vec::new(); n],
            other: vec![String::new(); n],
        }
    }

    pub fn is_selected(&self, question: usize, label: &str) -> bool {
        self.selected[question].iter().any(|l| l == label)
    }

    /// Choose `label`; a single-choice question keeps only it, a multi-choice one toggles it.
    pub fn choose(&mut self, question: usize, label: &str) {
        let multi = self.request.questions[question].multi_select;
        let selected = &mut self.selected[question];
        if !multi {
            *selected = vec![label.to_owned()];
        } else if let Some(at) = selected.iter().position(|l| l == label) {
            selected.remove(at);
        } else {
            selected.push(label.to_owned());
        }
    }

    pub fn set_other(&mut self, question: usize, text: &str) {
        self.other[question] = text.trim().to_owned();
    }

    fn selected_labels(&self, index: usize) -> impl Iterator<Item = &str> {
        self.request.questions[index]
            .options
            .iter()
            .filter(move |option| self.is_selected(index, &option.label))
            .map(|option| option.label.as_str())
    }

    fn answer(&self, index: usize) -> Option<String> {
        let question = &self.request.questions[index];
        let other = Some(self.other[index].as_str()).filter(|t| !t.is_empty());
        if !question.multi_select {
            return other
                .map(str::to_owned)
                .or_else(|| self.selected[index].first().cloned());
        }
        let parts: Vec<_> = self.selected_labels(index).chain(other).collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    pub fn is_answered(&self, question: usize) -> bool {
        !self.other[question].is_empty()
            || if self.request.questions[question].multi_select {
                self.selected_labels(question).next().is_some()
            } else {
                !self.selected[question].is_empty()
            }
    }

    /// Every question has an answer.
    pub fn is_complete(&self) -> bool {
        (0..self.request.questions.len()).all(|i| self.is_answered(i))
    }

    /// Answers by exact question text, as `ask_questions` and the server's
    /// `answer_question` take them.
    pub fn answers(&self) -> Map<String, Value> {
        self.request
            .questions
            .iter()
            .enumerate()
            .map(|(i, q)| {
                (
                    q.question.clone(),
                    Value::String(self.answer(i).unwrap_or_default()),
                )
            })
            .collect()
    }

    /// The `extension_ui_response` carrying the answers.
    pub fn response(&self) -> Value {
        json!({"type": "extension_ui_response", "id": self.request.id, "answers": self.answers()})
    }

    pub fn cancel_response(&self) -> Value {
        json!({"type": "extension_ui_response", "id": self.request.id, "cancelled": true})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> QuestionsRequest {
        QuestionsRequest::from_event(&json!({
            "type": "extension_ui_request",
            "id": "q-1",
            "method": "questions",
            "questions": [
                {"question": "Runner?", "header": "Runner", "options": [{"label": "vitest", "description": "Fast"}, {"label": "jest"}]},
                {"question": "Targets?", "multiSelect": true, "options": [{"label": "linux"}, {"label": "mac"}, {"label": "win"}]},
                {"question": "Name?"}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn decodes_the_rpc_questions_request() {
        let request = request();
        assert_eq!(request.id, "q-1");
        assert_eq!(
            request.questions[0],
            Question {
                question: "Runner?".into(),
                header: Some("Runner".into()),
                options: vec![
                    Choice {
                        label: "vitest".into(),
                        description: Some("Fast".into())
                    },
                    Choice {
                        label: "jest".into(),
                        description: None
                    },
                ],
                multi_select: false,
            }
        );
        assert!(request.questions[1].multi_select);
        assert!(request.questions[2].options.is_empty());
    }

    #[test]
    fn builds_answers_like_the_tui_panel() {
        let mut form = QuestionsForm::new(request());
        form.choose(0, "vitest");
        form.choose(0, "jest"); // single choice: replaces
        form.choose(1, "win");
        form.choose(1, "linux");
        form.choose(1, "mac");
        form.choose(1, "mac"); // multi choice: toggles off
        form.set_other(1, " bsd ");
        assert!(!form.is_complete(), "free-text question still empty");
        form.set_other(2, "pi-desktop");
        assert!(form.is_complete());
        assert_eq!(
            form.response(),
            json!({
                "type": "extension_ui_response",
                "id": "q-1",
                "answers": {"Runner?": "jest", "Targets?": "linux, win, bsd", "Name?": "pi-desktop"}
            })
        );
    }

    #[test]
    fn a_complete_form_becomes_incomplete_when_its_last_choice_or_text_is_cleared() {
        let mut form = QuestionsForm::new(request());
        form.choose(0, "vitest");
        form.choose(1, "linux");
        form.set_other(2, "Desktop");
        assert!(form.is_complete());
        form.choose(1, "linux");
        assert!(!form.is_complete());
        form.set_other(1, "bsd");
        assert!(form.is_complete());
        form.set_other(2, " \t ");
        assert!(!form.is_complete());
    }

    #[test]
    fn other_text_overrides_a_single_choice() {
        let mut form = QuestionsForm::new(request());
        form.choose(0, "vitest");
        form.set_other(0, "bun test");
        assert_eq!(form.response()["answers"]["Runner?"], "bun test");
    }
}
