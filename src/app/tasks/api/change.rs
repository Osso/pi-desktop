//! Store the user's change words, dated, on a request or a task.
//!
//! The tracker only appends and keeps the text as it is. An [`Attempt`] knows
//! what was there before the write, so a lost answer can be checked instead of
//! written again, also after a restart.

use super::walkthrough::ASK_COMMENT;
use super::{Api, Request, Result, check_status, text};
use anyhow::Context as _;
use chrono::{DateTime, Local, NaiveDate};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// On a task, else on a request.
    pub task: bool,
    pub id: String,
    pub words: String,
    /// The user's local date, `YYYY-MM-DD`.
    date: String,
}

/// A write that was started. Check it before writing the words again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attempt {
    pub change: Change,
    /// The description's length, or the number of comments, before the write.
    before: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    actor: String,
    date: NaiveDate,
    content: String,
}

/// The item with the stored words.
#[derive(Debug, PartialEq)]
pub enum Stored {
    Request(Request),
    Task(Vec<Comment>),
}

/// The words might have been stored.
#[derive(Debug)]
pub struct Unconfirmed;

impl fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The tracker did not confirm the change. Select Check before you send again")
    }
}

impl std::error::Error for Unconfirmed {}

impl Change {
    pub fn new(task: bool, id: String, words: String) -> Self {
        let date = Local::now().date_naive().to_string();
        Self {
            task,
            id,
            words,
            date,
        }
    }

    /// Read the item, to know later whether the write added the words.
    pub fn prepare(self) -> Result<Attempt> {
        Api::default().prepare_change(self)
    }
}

impl Attempt {
    /// Write the words once.
    pub fn write(&self) -> Result<Stored> {
        Api::default().write_change(self)
    }

    /// Find the words of an earlier write. `None`: they were not stored.
    pub fn check(&self) -> Result<Option<Stored>> {
        Api::default().check_change(self).context(Unconfirmed)
    }

    fn is_in(&self, item: &Stored) -> bool {
        let words = &self.change.words;
        match item {
            Stored::Request(request) => {
                let added = request.description.get(self.before..).unwrap_or_default();
                let entry = dated(&self.change.date, words);
                format!("\n\n{added}\n\n").contains(&format!("\n\n{entry}\n\n"))
            }
            Stored::Task(comments) => comments
                .iter()
                .skip(self.before)
                .any(|comment| comment.actor == super::ACTOR && &comment.content == words),
        }
    }
}

impl Comment {
    /// `2026-12-31: words`, for a comment the user wrote in Desktop.
    pub fn user_entry(&self) -> Option<String> {
        let by_user = self.actor == super::ACTOR && self.content != ASK_COMMENT;
        by_user.then(|| dated(&self.date.to_string(), &self.content))
    }
}

pub fn comments(task_id: &str) -> Result<Vec<Comment>> {
    Api::default().comments(task_id)
}

fn dated(date: &str, words: &str) -> String {
    format!("{date}: {words}")
}

impl Api {
    fn prepare_change(&self, change: Change) -> Result<Attempt> {
        let before = match self.read_item(&change)? {
            Stored::Request(request) => request.description.len(),
            Stored::Task(comments) => comments.len(),
        };
        Ok(Attempt { change, before })
    }

    fn write_change(&self, attempt: &Attempt) -> Result<Stored> {
        let change = &attempt.change;
        let (method, path, payload) = if change.task {
            let path = format!("tasks/{}/comments", change.id);
            (Method::POST, path, json!({"content": change.words}))
        } else {
            let entry = dated(&change.date, &change.words);
            let path = format!("requests/{}", change.id);
            (Method::PATCH, path, json!({"add_words": entry}))
        };
        let what = format!("{method} /{path}");
        let response = self.send_raw(method, &path, &[], Some(&payload));
        let refused = super::refused(&response);
        let written = response.and_then(|response| check_status(response, &what));
        let failure = match written {
            Err(error) if refused => return Err(error),
            Err(error) => error,
            Ok(_) => anyhow::anyhow!("{what}: the words are missing"),
        };
        // The read shows the stored words, also when the answer was lost.
        match self.check_change(attempt) {
            Ok(Some(item)) => Ok(item),
            Ok(None) => Err(failure.context(Unconfirmed)),
            Err(error) => Err(error.context(Unconfirmed)),
        }
    }

    fn check_change(&self, attempt: &Attempt) -> Result<Option<Stored>> {
        let item = self.read_item(&attempt.change)?;
        Ok(attempt.is_in(&item).then_some(item))
    }

    fn read_item(&self, change: &Change) -> Result<Stored> {
        if change.task {
            return self.comments(&change.id).map(Stored::Task);
        }
        self.load_requests()?
            .into_iter()
            .find(|request| request.id == change.id)
            .map(Stored::Request)
            .with_context(|| format!("request {} was not found", change.id))
    }

    fn comments(&self, task_id: &str) -> Result<Vec<Comment>> {
        self.get_list(&format!("tasks/{task_id}/comments"), &[], parse_comment)
    }
}

fn parse_comment(value: &Value) -> Result<Comment> {
    let created_at = text(value, "created_at")?;
    let created_at = DateTime::parse_from_rfc3339(&created_at)
        .with_context(|| format!("read the comment time {created_at}"))?;
    Ok(Comment {
        actor: text(value, "actor")?,
        date: created_at.with_timezone(&Local).date_naive(),
        content: text(value, "content")?,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Exchange, serve};
    use super::*;

    const WORDS: &str = "  Make it \"blue\".\nKeep the icon.";
    const PATCH: &str = "PATCH /requests/req-1";
    const COMMENTS: &str = "GET /tasks/lt-1/comments";

    fn change(task: bool) -> Change {
        Change {
            task,
            id: if task { "lt-1" } else { "req-1" }.into(),
            words: WORDS.into(),
            date: "2026-12-31".into(),
        }
    }

    fn requests(description: &str) -> Exchange {
        let list = json!([{"id": "req-1", "project": "demo", "title": "Label",
            "description": description, "fulfillment": "partial", "evidence": "",
            "task_ids": []}]);
        Exchange::new("GET /requests", "200 OK", list.to_string().as_bytes())
    }

    fn patch(status: &str, body: &[u8]) -> Exchange {
        Exchange::new(PATCH, status, body)
            .with_payload(json!({"add_words": format!("2026-12-31: {WORDS}")}))
    }

    fn comments(contents: &[&str]) -> Exchange {
        let list: Vec<_> = contents
            .iter()
            .map(|content| {
                json!({"actor": "pi-desktop", "content": content,
                "created_at": "2026-12-31T12:00:00Z"})
            })
            .collect();
        Exchange::new(COMMENTS, "200 OK", json!(list).to_string().as_bytes())
    }

    fn description(item: Stored) -> String {
        match item {
            Stored::Request(request) => request.description,
            Stored::Task(_) => panic!("expected a request"),
        }
    }

    #[test]
    fn change_adds_equal_words_again_when_the_user_sends_them_again() {
        let once = format!("First\n\n2026-12-31: {WORDS}");
        let twice = format!("{once}\n\n2026-12-31: {WORDS}");
        let api = serve(vec![
            requests(&once),
            patch("200 OK", b"{}"),
            requests(&twice),
        ]);
        let attempt = api.prepare_change(change(false)).unwrap();
        assert_eq!(description(api.write_change(&attempt).unwrap()), twice);
    }

    #[test]
    fn change_with_a_lost_answer_is_found_without_a_second_write() {
        let saved = format!("First\n\n2026-12-31: {WORDS}");
        let api = serve(vec![
            requests("First"),
            patch("502 Bad Gateway", b""),
            requests(&saved),
        ]);
        let attempt = api.prepare_change(change(false)).unwrap();
        assert_eq!(description(api.write_change(&attempt).unwrap()), saved);
    }

    #[test]
    fn change_without_confirmation_stays_checkable_and_a_refusal_does_not() {
        let once = format!("First\n\n2026-12-31: {WORDS}");
        let api = serve(vec![
            requests(&once),
            patch("502 Bad Gateway", b""),
            requests(&once),
            requests(&once),
            patch("400 Bad Request", br#"{"error":"empty"}"#),
        ]);
        let attempt = api.prepare_change(change(false)).unwrap();
        assert!(api.write_change(&attempt).unwrap_err().is::<Unconfirmed>());
        assert_eq!(api.check_change(&attempt).unwrap(), None);
        let refused = api.write_change(&attempt).unwrap_err();
        assert!(!refused.is::<Unconfirmed>());
        assert_eq!(
            refused.to_string(),
            "PATCH /requests/req-1: 400 Bad Request: empty"
        );
    }

    #[test]
    fn change_by_another_actor_does_not_confirm_a_lost_reply() {
        let other =
            json!([{"actor":"worker", "content":WORDS, "created_at":"2026-12-31T12:00:00Z"}]);
        let api = serve(vec![
            comments(&[]),
            Exchange::new("POST /tasks/lt-1/comments", "502 Bad Gateway", b"")
                .with_payload(json!({"content": WORDS})),
            Exchange::new(COMMENTS, "200 OK", other.to_string().as_bytes()),
        ]);
        let attempt = api.prepare_change(change(true)).unwrap();
        assert!(api.write_change(&attempt).unwrap_err().is::<Unconfirmed>());
    }

    #[test]
    fn change_on_a_task_is_a_new_dated_comment() {
        let post = Exchange::new("POST /tasks/lt-1/comments", "201 Created", b"{}")
            .with_payload(json!({"content": WORDS}));
        let api = serve(vec![
            comments(&[ASK_COMMENT, WORDS]),
            post,
            comments(&[ASK_COMMENT, WORDS, WORDS]),
        ]);
        let attempt = api.prepare_change(change(true)).unwrap();
        let Stored::Task(saved) = api.write_change(&attempt).unwrap() else {
            panic!("expected comments")
        };
        let entries: Vec<_> = saved.iter().filter_map(Comment::user_entry).collect();
        let entry = format!("2026-12-31: {WORDS}");
        assert_eq!(entries, [entry.clone(), entry]);
    }
}
