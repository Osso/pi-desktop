//! Walkthrough data and blocking calls for the Tasks panel.

use std::collections::HashSet;

use anyhow::{Context as _, Result, ensure};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};

use super::{Api, Request, Response, check_status, parse_request, read_json, text};

pub(super) const ASK_COMMENT: &str = "Walkthrough asked by Alessio";

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Walkthrough {
    pub task_id: String,
    pub steps: Vec<Step>,
    pub actor: String,
    pub updated_at: String,
    /// Oldest first, as returned by the server.
    pub answers: Vec<Answer>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Step {
    pub id: String,
    pub title: String,
    pub kind: Kind,
    pub note: String,
    pub question: String,
    pub attachment_id: Option<i64>,
    pub areas: Vec<Area>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Picture,
    Drawing,
    NotShown,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Area {
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub to: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Answer {
    pub id: i64,
    /// The step as it was when this answer was recorded.
    pub step: Step,
    pub verdict: Verdict,
    pub note: String,
    pub actor: String,
    pub created_at: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Right,
    Change,
}

/// Load the walkthrough and its answer history for a task.
pub fn load(task_id: &str) -> Result<Walkthrough> {
    Api::default().load_walkthrough(task_id)
}

/// Record an answer and return the updated walkthrough.
pub fn answer(
    task_id: &str,
    step_id: &str,
    verdict: Verdict,
    note: Option<&str>,
) -> Result<Walkthrough> {
    Api::default().answer_walkthrough(task_id, step_id, verdict, note)
}

/// Ask for a walkthrough and return the updated request.
pub fn ask(request_id: &str) -> Result<Request> {
    Api::default().ask_walkthrough(request_id)
}

/// Check whether the task has a walkthrough, without parsing it.
pub fn task_walkthrough_exists(task_id: &str) -> Result<bool> {
    Api::default().task_walkthrough_exists(task_id)
}

/// Check whether the task has the walkthrough request comment.
pub fn task_asked(task_id: &str) -> Result<bool> {
    Api::default().task_asked(task_id)
}

/// Post the walkthrough request comment on the task.
pub fn ask_task(task_id: &str) -> Result<()> {
    Api::default().comment(task_id, ASK_COMMENT)
}

/// `lt api` returns the binary body without its Content-Type.
pub fn attachment(task: &str, id: i64) -> Result<(Vec<u8>, String)> {
    Api::default().step_attachment(task, id)
}

impl Api {
    fn step_attachment(&self, task: &str, id: i64) -> Result<(Vec<u8>, String)> {
        let (_, mime) = self
            .attachments(task)?
            .into_iter()
            .find(|(key, _)| *key == id)
            .with_context(|| format!("Task {task} has no attachment {id}"))?;
        Ok((self.fetch_attachment(id)?, mime))
    }

    fn load_walkthrough(&self, task_id: &str) -> Result<Walkthrough> {
        let path = format!("tasks/{task_id}/walkthrough");
        let response = self.send(Method::GET, &path, &[], None)?;
        read_walkthrough(response).with_context(|| format!("read GET /{path}"))
    }

    fn answer_walkthrough(
        &self,
        task_id: &str,
        step_id: &str,
        verdict: Verdict,
        note: Option<&str>,
    ) -> Result<Walkthrough> {
        let path = format!("tasks/{task_id}/walkthrough/answers");
        let mut payload = serde_json::json!({"step_id": step_id, "verdict": verdict});
        if let Some(note) = note {
            payload["note"] = note.into();
        }
        let response = self.send(Method::POST, &path, &[], Some(&payload))?;
        expect_status(&response, Method::POST, &path, StatusCode::CREATED)?;
        read_walkthrough(response).with_context(|| format!("read POST /{path}"))
    }

    fn ask_walkthrough(&self, request_id: &str) -> Result<Request> {
        let path = format!("requests/{request_id}/walkthrough/ask");
        let response = self.send(Method::POST, &path, &[], None)?;
        expect_status(&response, Method::POST, &path, StatusCode::OK)?;
        parse_request(&read_json(response)?).with_context(|| format!("read POST /{path}"))
    }

    fn task_walkthrough_exists(&self, task_id: &str) -> Result<bool> {
        let path = format!("tasks/{task_id}/walkthrough");
        let response = self.send_raw(Method::GET, &path, &[], None)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        let response = check_status(response, &format!("GET /{path}"))?;
        expect_status(&response, Method::GET, &path, StatusCode::OK)?;
        Ok(true)
    }

    fn task_asked(&self, task_id: &str) -> Result<bool> {
        let path = format!("tasks/{task_id}/comments");
        let contents = self.get_list(&path, &[], |comment| text(comment, "content"))?;
        Ok(contents.iter().any(|content| content == ASK_COMMENT))
    }

    fn comment(&self, task_id: &str, content: &str) -> Result<()> {
        let path = format!("tasks/{task_id}/comments");
        let payload = serde_json::json!({"content": content});
        let response = self.send(Method::POST, &path, &[], Some(&payload))?;
        expect_status(&response, Method::POST, &path, StatusCode::CREATED)
    }
}

fn expect_status(
    response: &Response,
    method: Method,
    path: &str,
    expected: StatusCode,
) -> Result<()> {
    let status = response.status();
    ensure!(
        status == expected,
        "{method} /{path}: expected {expected}, got {status}"
    );
    Ok(())
}

fn read_walkthrough(response: Response) -> Result<Walkthrough> {
    let walkthrough: Walkthrough = read_json(response)?;
    validate_steps(&walkthrough.steps)?;
    Ok(walkthrough)
}

fn validate_steps(steps: &[Step]) -> Result<()> {
    ensure!(!steps.is_empty(), "the walkthrough has no steps");
    let ids: HashSet<_> = steps.iter().map(|step| step.id.as_str()).collect();
    for step in steps {
        for area in &step.areas {
            ensure!(
                ids.contains(area.to.as_str()),
                "step `{}` has an area leading to unknown step `{}`",
                step.id,
                area.to
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::tests::{Exchange, serve};
    use super::*;

    const GET: &str = "GET /tasks/lt-demo/walkthrough";
    const POST: &str = "POST /tasks/lt-demo/walkthrough/answers";
    const GET_COMMENTS: &str = "GET /tasks/lt-demo/comments";
    const POST_COMMENT: &str = "POST /tasks/lt-demo/comments";
    const ISO: &str = "2026-12-29T12:00:00Z";

    fn request(id: &str) -> Value {
        json!({
            "id": id, "project": "demo", "title": "Open the gate", "description": "",
            "fulfillment": "missing", "evidence": "", "task_ids": ["lt-demo"],
        })
    }

    fn walkthrough() -> Value {
        let current = json!({
            "id": "open", "title": "Open the gate", "kind": "picture", "note": "Lift the latch",
            "question": "Does it open?", "attachment_id": 42,
            "areas": [{"label": "Latch", "x": 0.125, "y": 0.25, "width": 0.5, "height": 0.75, "to": "close"}],
        });
        let mut old = current.clone();
        old["title"] = "Try the old gate".into();
        old["areas"][0]["to"] = "removed-step".into();
        json!({
            "task_id": "lt-demo", "actor": "builder", "updated_at": ISO,
            "steps": [current, {
                "id": "close", "title": "Close the gate", "kind": "drawing", "note": "",
                "question": "Does it close?", "areas": [],
            }, {
                "id": "check", "title": "Check the latch", "kind": "not_shown", "note": "",
                "question": "Does it latch?", "attachment_id": null, "areas": [],
            }],
            "answers": [{
                "id": 21, "step": old, "verdict": "change", "note": "The latch sticks",
                "actor": "reviewer", "created_at": "2026-12-29T11:00:00Z",
            }, {
                "id": 22, "step": current, "verdict": "right", "note": "",
                "actor": "reviewer", "created_at": ISO,
            }],
        })
    }

    fn json_exchange(method_path: &'static str, status: &str, value: &Value) -> Exchange {
        Exchange::new(method_path, status, &serde_json::to_vec(value).unwrap())
    }

    #[test]
    fn task_walkthrough_exists_checks_status_without_parsing_the_body() {
        let api = serve(vec![
            Exchange::new(GET, "200 OK", b"not JSON"),
            Exchange::new(GET, "404 Not Found", b""),
            Exchange::new(GET, "204 No Content", b""),
            Exchange::new(GET, "403 Forbidden", br#"{"error":"not allowed"}"#),
        ]);

        assert!(api.task_walkthrough_exists("lt-demo").unwrap());
        assert!(!api.task_walkthrough_exists("lt-demo").unwrap());
        assert_eq!(
            api.task_walkthrough_exists("lt-demo")
                .unwrap_err()
                .to_string(),
            "GET /tasks/lt-demo/walkthrough: expected 200 OK, got 204 No Content"
        );
        assert_eq!(
            api.task_walkthrough_exists("lt-demo")
                .unwrap_err()
                .to_string(),
            "GET /tasks/lt-demo/walkthrough: 403 Forbidden: not allowed"
        );
    }

    #[test]
    fn task_asked_matches_only_the_exact_comment_content() {
        let mut comments = vec![
            json!({"content": "Walkthrough asked by Alessio "}),
            json!({"content": "Walkthrough asked by alessio"}),
        ];
        let without_match = json_exchange(GET_COMMENTS, "200 OK", &json!(comments));
        comments.push(json!({"content": "Walkthrough asked by Alessio"}));
        let with_match = json_exchange(GET_COMMENTS, "200 OK", &json!(comments));
        let api = serve(vec![without_match, with_match]);

        assert!(!api.task_asked("lt-demo").unwrap());
        assert!(api.task_asked("lt-demo").unwrap());
    }

    #[test]
    fn task_asked_reports_http_and_invalid_comment_errors() {
        let api = serve(vec![
            Exchange::new(GET_COMMENTS, "404 Not Found", br#"{"error":"no task"}"#),
            Exchange::new(GET_COMMENTS, "200 OK", br#"[{"content":null}]"#),
        ]);

        assert_eq!(
            api.task_asked("lt-demo").unwrap_err().to_string(),
            "GET /tasks/lt-demo/comments: 404 Not Found: no task"
        );
        assert_eq!(
            api.task_asked("lt-demo").unwrap_err().to_string(),
            "`content` is not a string"
        );
    }

    #[test]
    fn comment_posts_text_verbatim_without_retry_and_requires_201() {
        let content = "  Change the label to \"Café\".\nKeep the icon.  ";
        let post = |status, body: &[u8]| {
            Exchange::new(POST_COMMENT, status, body).with_payload(json!({"content": content}))
        };
        let api = serve(vec![
            post("201 Created", b""),
            post("200 OK", b""),
            post("503 Service Unavailable", br#"{"error":"busy"}"#),
            Exchange::new(GET_COMMENTS, "200 OK", b"[]"),
        ]);

        api.comment("lt-demo", content).unwrap();
        assert_eq!(
            api.comment("lt-demo", content).unwrap_err().to_string(),
            "POST /tasks/lt-demo/comments: expected 201 Created, got 200 OK"
        );
        assert_eq!(
            api.comment("lt-demo", content).unwrap_err().to_string(),
            "POST /tasks/lt-demo/comments: 503 Service Unavailable: busy"
        );
        assert!(!api.task_asked("lt-demo").unwrap());
    }

    #[test]
    fn walkthrough_request_fields_during_rollout() {
        let legacy = request("r-old");
        let mut linked = request("r-linked");
        linked["walkthroughs"] = json!(["lt-demo", "lt-second"]);
        linked["walkthrough_asked_at"] = Value::Null;
        let api = serve(vec![
            json_exchange("GET /requests", "200 OK", &json!([legacy, linked])),
            Exchange::new("GET /tasks?project=demo", "200 OK", b"[]"),
        ]);

        let board = api.load("/home/osso/demo/src", None).unwrap();
        assert_eq!(board.requests.len(), 2);
        assert_eq!(board.requests[0].walkthroughs, Vec::<String>::new());
        assert!(!board.requests[0].walkthrough_asked);
        assert_eq!(board.requests[1].task_ids, ["lt-demo"]);
        assert_eq!(board.requests[1].walkthroughs, ["lt-demo", "lt-second"]);
        assert!(!board.requests[1].walkthrough_asked);
    }

    #[test]
    fn walkthrough_load_preserves_answer_copies_and_fetches_picture_bytes() {
        let picture = b"\x89PNG\r\n\x1a\n\xff\x00";
        let api = serve(vec![
            json_exchange(GET, "200 OK", &walkthrough()),
            Exchange::new(
                "GET /tasks/lt-demo/attachments",
                "200 OK",
                br#"[{"id":41,"mime_type":"video/mp4"},{"id":42,"mime_type":"image/png"}]"#,
            ),
            Exchange::new("GET /attachments/42", "200 OK", picture),
        ]);

        let loaded = api.load_walkthrough("lt-demo").unwrap();
        assert_eq!(loaded.task_id, "lt-demo");
        assert_eq!(loaded.actor, "builder");
        assert_eq!(loaded.updated_at, ISO);
        assert_eq!(loaded.steps[0].kind, Kind::Picture);
        assert_eq!(loaded.steps[1].kind, Kind::Drawing);
        assert_eq!(loaded.steps[2].kind, Kind::NotShown);
        assert_eq!(loaded.steps[1].attachment_id, None);
        assert_eq!(
            loaded.steps[0].areas,
            [Area {
                label: "Latch".into(),
                x: 0.125,
                y: 0.25,
                width: 0.5,
                height: 0.75,
                to: "close".into(),
            }]
        );
        assert_eq!(loaded.answers.len(), 2);
        assert_eq!(loaded.answers[0].id, 21);
        assert_eq!(loaded.answers[0].step.title, "Try the old gate");
        assert_eq!(loaded.answers[0].step.areas[0].to, "removed-step");
        assert_eq!(loaded.answers[0].verdict, Verdict::Change);
        assert_eq!(loaded.answers[0].note, "The latch sticks");
        assert_eq!(loaded.answers[0].actor, "reviewer");
        assert_eq!(loaded.answers[1].id, 22);
        assert_eq!(loaded.answers[1].step, loaded.steps[0]);
        assert_eq!(loaded.answers[1].created_at, ISO);
        let id = loaded.steps[0].attachment_id.unwrap();
        assert_eq!(
            api.step_attachment("lt-demo", id).unwrap(),
            (picture.to_vec(), "image/png".into())
        );
    }

    #[test]
    fn walkthrough_load_rejects_missing_steps_and_unknown_targets() {
        let mut empty = walkthrough();
        empty["steps"] = json!([]);
        let mut dangling = walkthrough();
        dangling["steps"][0]["areas"][0]["to"] = "unknown".into();
        let api = serve(vec![
            json_exchange(GET, "200 OK", &empty),
            json_exchange(GET, "200 OK", &dangling),
        ]);

        let empty = api.load_walkthrough("lt-demo").unwrap_err();
        assert!(format!("{empty:#}").contains("the walkthrough has no steps"));
        let dangling = api.load_walkthrough("lt-demo").unwrap_err();
        assert!(
            format!("{dangling:#}")
                .contains("step `open` has an area leading to unknown step `unknown`")
        );
    }

    #[test]
    fn walkthrough_answer_reads_the_full_201_response_including_the_saved_id() {
        let mut saved = walkthrough();
        saved["answers"][1]["verdict"] = "change".into();
        saved["answers"][1]["note"] = "The latch sticks".into();
        let response = || {
            json_exchange(POST, "201 Created", &saved).with_payload(json!({
                "step_id": "open", "verdict": "change", "note": "The latch sticks",
            }))
        };
        let api = serve(vec![response(), response()]);

        let submit = || {
            api.answer_walkthrough("lt-demo", "open", Verdict::Change, Some("The latch sticks"))
                .unwrap()
        };
        let updated = submit();
        assert_eq!(updated.task_id, "lt-demo");
        assert_eq!(updated.steps[0].question, "Does it open?");
        assert_eq!(updated.answers.len(), 2);
        assert_eq!(updated.answers[1].id, 22);
        assert_eq!(updated.answers[1].verdict, Verdict::Change);
        assert_eq!(submit(), updated);
    }

    #[test]
    fn walkthrough_answer_omits_absent_note_and_does_not_retry_post() {
        let api = serve(vec![
            Exchange::new(POST, "503 Service Unavailable", br#"{"error":"busy"}"#)
                .with_payload(json!({"step_id": "open", "verdict": "right"})),
            json_exchange(GET, "200 OK", &walkthrough()),
        ]);

        let error = api
            .answer_walkthrough("lt-demo", "open", Verdict::Right, None)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "POST /tasks/lt-demo/walkthrough/answers: 503 Service Unavailable: busy"
        );
        assert_eq!(api.load_walkthrough("lt-demo").unwrap().task_id, "lt-demo");
    }

    #[test]
    fn walkthrough_ask_posts_without_body_and_reads_the_updated_request() {
        let mut asked = request("r-ask");
        asked["walkthrough_asked_at"] = ISO.into();
        asked["walkthroughs"] = json!(["lt-demo"]);
        let api = serve(vec![json_exchange(
            "POST /requests/r-ask/walkthrough/ask",
            "200 OK",
            &asked,
        )]);

        let request = api.ask_walkthrough("r-ask").unwrap();
        assert_eq!(request.id, "r-ask");
        assert!(request.walkthrough_asked);
        assert_eq!(request.walkthroughs, ["lt-demo"]);
    }
}
