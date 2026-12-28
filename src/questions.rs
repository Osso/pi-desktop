//! `ask_questions` requests from pi (`extension_ui_request` with
//! `method: "questions"`) and the form state that answers them.
//!
//! Answers follow pi's TUI panel: a single-choice answer is the chosen label,
//! or the "Other" text when given; a multi-choice answer joins the chosen
//! labels in option order, then the "Other" text, with ", "; a free-text
//! question's answer is its text.

use serde_json::{Map, Value, json};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Choice {
    pub label: String,
    pub description: Option<String>,
    /// The path of a picture, as the asking session sees it.
    pub image: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Question {
    pub question: String,
    pub header: Option<String>,
    /// As [`Choice::image`].
    pub image: Option<String>,
    /// Empty for a free-text question.
    pub options: Vec<Choice>,
    pub multi_select: bool,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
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
                image: q["image"].as_str().map(str::to_owned),
                options: q["options"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .map(|o| Choice {
                        label: o["label"].as_str().unwrap_or_default().to_owned(),
                        description: o["description"].as_str().map(str::to_owned),
                        image: o["image"].as_str().map(str::to_owned),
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

    /// The path of each picture, once.
    pub fn pictures(&self) -> std::collections::BTreeSet<String> {
        let of_question = |question: &Question| {
            let options = question.options.iter().map(|option| option.image.clone());
            options.chain([question.image.clone()]).collect::<Vec<_>>()
        };
        self.questions
            .iter()
            .flat_map(of_question)
            .flatten()
            .collect()
    }

    /// A Secrets Broker approval the pi server shows for the broker (`approval-<uuid>`).
    pub fn is_approval(&self) -> bool {
        self.tool_call_id
            .as_deref()
            .is_some_and(|id| id.starts_with("approval-"))
    }
}

const USER_ANSWER_TITLE: &str = "User answered questions (request ";
const SUPERVISOR_ANSWER_TITLE: &str = "Supervisor answered questions (request ";
const ANSWER_SEPARATOR: &str = " → ";

/// Decode the unescaped body produced by Pi's `deliverQueuedAnswers`.
/// The caller must establish the reply's provenance and supply the original
/// call's request ID and `questions` argument. Answer strings include any
/// Supervisor reason exactly as delivered. Ambiguous record boundaries fail.
pub fn parse_queued_answers(
    body: &str,
    request_id: &str,
    questions: &Value,
) -> Option<Map<String, Value>> {
    if queued_answer_request_id(body)? != request_id {
        return None;
    }
    let (_, mut remaining) = body.split_once('\n')?;
    let questions = questions
        .as_array()?
        .iter()
        .map(|q| q["question"].as_str())
        .collect::<Option<Vec<_>>>()?;
    if !(1..=4).contains(&questions.len()) || remaining.is_empty() {
        return None;
    }
    let mut answers = Map::new();
    while !remaining.is_empty() {
        let (question, answer_and_rest) = match_answer_record(remaining, &questions)?;
        let (answer, rest) = split_answer_body(answer_and_rest, &questions);
        let is_duplicate = answers.contains_key(question);
        let is_ambiguous = has_queued_title(answer);
        if answer.is_empty() || is_duplicate || is_ambiguous {
            return None;
        }
        answers.insert(question.to_owned(), Value::String(answer.to_owned()));
        remaining = rest;
    }
    (answers.len() == questions.len()).then_some(answers)
}

/// Read the request ID from an exact queued-answer title, not the answer lines.
/// The caller must establish the message's provenance and validate the records.
pub fn queued_answer_request_id(body: &str) -> Option<&str> {
    let (title, _) = body.split_once('\n')?;
    let request_id = title
        .strip_prefix(USER_ANSWER_TITLE)
        .or_else(|| title.strip_prefix(SUPERVISOR_ANSWER_TITLE))?
        .strip_suffix("):")?;
    (!request_id.is_empty()).then_some(request_id)
}

fn strip_answer_prefix<'a>(record: &'a str, question: &str) -> Option<&'a str> {
    record
        .strip_prefix("- ")?
        .strip_prefix(question)?
        .strip_prefix(ANSWER_SEPARATOR)
}

fn match_answer_record<'a, 'q>(
    record: &'a str,
    questions: &[&'q str],
) -> Option<(&'q str, &'a str)> {
    let mut matches = questions
        .iter()
        .filter_map(|&question| Some((question, strip_answer_prefix(record, question)?)));
    let matched = matches.next()?;
    matches.next().is_none().then_some(matched)
}

fn split_answer_body<'a>(body: &'a str, questions: &[&str]) -> (&'a str, &'a str) {
    for (newline, _) in body.match_indices("\n- ") {
        let candidate = &body[newline + 1..];
        let first_line = candidate.split('\n').next().unwrap_or_default();
        // A record-like line must be parsed even if it names an unknown
        // question. An exact prefix can also span multiple question lines.
        let looks_like_record = first_line.contains(ANSWER_SEPARATOR);
        let matches_question = questions
            .iter()
            .any(|q| strip_answer_prefix(candidate, q).is_some());
        if looks_like_record || matches_question {
            return (&body[..newline], candidate);
        }
    }
    (body, "")
}

fn has_queued_title(answer: &str) -> bool {
    answer.split('\n').any(|line| {
        line.starts_with(USER_ANSWER_TITLE) || line.starts_with(SUPERVISOR_ANSWER_TITLE)
    })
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

    /// Includes single-choice selections temporarily masked by Other text.
    pub(crate) fn selections(&self) -> &[Vec<String>] {
        &self.selected
    }

    pub fn is_selected(&self, question: usize, label: &str) -> bool {
        if !self.request.questions[question].multi_select && !self.other[question].is_empty() {
            return false;
        }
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
        let text = text.trim();
        if self.other[question] != text {
            text.clone_into(&mut self.other[question]);
        }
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
        let mut response = json!({"type": "extension_ui_response", "id": self.request.id});
        response["answers"] = Value::Object(self.answers());
        response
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
    fn parses_a_queued_user_answer_by_exact_question_text() {
        let questions = json!([
            {"question": "Runner?", "options": [{"label": "vitest"}, {"label": "jest"}]},
            {"question": "Targets?", "multiSelect": true},
            {"question": "Name?"}
        ]);
        let body = "User answered questions (request call_42):\n- Runner? → jest\n- Targets? → linux, mac\n- Name? → pi-desktop";
        assert_eq!(
            parse_queued_answers(body, "call_42", &questions),
            Some(
                json!({"Runner?": "jest", "Targets?": "linux, mac", "Name?": "pi-desktop"})
                    .as_object()
                    .unwrap()
                    .clone()
            )
        );
    }

    #[test]
    fn preserves_multiline_supervisor_notes_and_answer_order_independence() {
        let questions = json!([{"question": "Runner?"}, {"question": "Targets?"}]);
        let body = "Supervisor answered questions (request call_43):\n- Targets? → linux (Supervisor: Use the existing runner.\n\n- No new hosts\n- No new dependencies)\n- Runner? → vitest (Supervisor: Already installed)";
        let answers = parse_queued_answers(body, "call_43", &questions).unwrap();
        assert_eq!(
            answers["Targets?"],
            "linux (Supervisor: Use the existing runner.\n\n- No new hosts\n- No new dependencies)"
        );
        assert_eq!(answers["Runner?"], "vitest (Supervisor: Already installed)");
        assert_eq!(answers.len(), 2);
    }

    #[test]
    fn preserves_multiline_question_and_free_text_answer() {
        let questions =
            json!([{"question": "Name?"}, {"question": "Given this context:\nWhat next?"}]);
        let body = "User answered questions (request call_44):\n- Name? → A\n- Given this context:\nWhat next? → First line\nSecond line";
        let answers = parse_queued_answers(body, "call_44", &questions).unwrap();
        assert_eq!(answers["Name?"], "A");
        assert_eq!(
            answers["Given this context:\nWhat next?"],
            "First line\nSecond line"
        );
    }

    #[test]
    fn extracts_request_id_only_from_an_exact_answer_title() {
        for title in [
            "User answered questions (request call_42):",
            "Supervisor answered questions (request call_42):",
        ] {
            let body = format!("{title}\n- Runner? → jest");
            assert_eq!(queued_answer_request_id(&body), Some("call_42"));
        }
        for title in [
            "User answered questions (request call_42)",
            "Supervisor answered questions (request call_42): ",
            "Questions cancelled (request call_42)",
            "User answered questions (request ):",
            "Quote: User answered questions (request call_42):",
        ] {
            let body = format!("{title}\n- Runner? → jest");
            assert_eq!(queued_answer_request_id(&body), None, "accepted {title:?}");
        }
    }

    #[test]
    fn rejects_wrong_request_id_even_with_the_same_questions() {
        let questions = json!([{"question": "Runner?"}]);
        let body = "User answered questions (request call_42):\n- Runner? → jest";
        assert!(parse_queued_answers(body, "call_4", &questions).is_none());
        assert!(parse_queued_answers(body, "call_43", &questions).is_none());
        assert!(parse_queued_answers(body, "call_42", &json!([{"question": "runner?"}])).is_none());
    }

    #[test]
    fn rejects_unknown_incomplete_duplicate_or_unrecognized_answer_records() {
        let questions = json!([{"question": "Runner?"}, {"question": "Targets?"}]);
        let invalid = [
            "User answered questions (request call_42):\n- Runner? → jest",
            "User answered questions (request call_42):\n- Runner? → jest\n- Target? → linux",
            "User answered questions (request call_42):\n- Runner? → jest\n- Targets? → linux\n- Extra? → no",
            "User answered questions (request call_42):\n- Runner? → jest\n- Targets? → linux\n- Runner? → vitest",
            "User answered questions (request call_42):\n- Runner? → \n- Targets? → linux",
            "User answered questions (request call_42):\n- Runner? -> jest\n- Targets? → linux",
            "Questions cancelled (request call_42)\n- Runner? → jest\n- Targets? → linux",
            "Questions failed (request call_42): unavailable",
            "Quoted message:\nUser answered questions (request call_42):\n- Runner? → jest\n- Targets? → linux",
            "User answered questions (request call_42):\n- Runner? → jest\n- Targets? → linux\nSupervisor answered questions (request call_42):",
        ];
        for body in invalid {
            assert!(
                parse_queued_answers(body, "call_42", &questions).is_none(),
                "accepted {body:?}"
            );
        }
    }

    #[test]
    fn rejects_ambiguous_question_prefixes_and_duplicate_arguments() {
        let body = "User answered questions (request call_42):\n- A → B → yes\n- A → no";
        let overlapping = json!([{"question": "A"}, {"question": "A → B"}]);
        assert!(parse_queued_answers(body, "call_42", &overlapping).is_none());
        let duplicate = json!([{"question": "A"}, {"question": "A"}]);
        assert!(parse_queued_answers(body, "call_42", &duplicate).is_none());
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
                image: None,
                options: vec![
                    Choice {
                        label: "vitest".into(),
                        description: Some("Fast".into()),
                        image: None,
                    },
                    Choice {
                        label: "jest".into(),
                        description: None,
                        image: None,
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
        for other in ["bun test", "[image 1]"] {
            form.set_other(0, other);
            assert_eq!(form.response()["answers"]["Runner?"], other);
            assert!(!form.is_selected(0, "vitest"));
            form.set_other(0, " ");
            assert!(form.is_selected(0, "vitest"));
            assert_eq!(form.response()["answers"]["Runner?"], "vitest");
        }
    }
}
