use super::{Api, Method, Result, dated};
use anyhow::ensure;
use chrono::NaiveDate;
use serde_json::json;

impl Api {
    pub(super) fn set_done(&self, id: &str, task: bool, done: bool, date: NaiveDate) -> Result<()> {
        ensure!(!id.is_empty(), "missing tracker ID");
        if task {
            return self.set_task_done(id, done);
        }
        self.set_request_done(id, done, date)
    }

    fn set_task_done(&self, id: &str, done: bool) -> Result<()> {
        let path = format!("tasks/{id}");
        if done {
            self.send(Method::POST, &format!("{path}/close"), &[], None)?;
        } else {
            self.send(
                Method::PATCH,
                &path,
                &[],
                Some(&json!({"status": "pending", "assignee": ""})),
            )?;
        }
        Ok(())
    }

    fn set_request_done(&self, id: &str, done: bool, date: NaiveDate) -> Result<()> {
        let mut evidence = self.read_request(id)?.evidence;
        let (fulfillment, words) = if done {
            ("fulfilled", "Alessio marked this done.")
        } else {
            ("partial", "Alessio reopened this.")
        };
        if !evidence.is_empty() {
            evidence.push_str("\n\n");
        }
        evidence.push_str(&dated(&date.to_string(), words));
        let payload = json!({"fulfillment": fulfillment, "evidence": evidence});
        self.send(
            Method::PATCH,
            &format!("requests/{id}"),
            &[],
            Some(&payload),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Exchange, serve};
    use super::*;

    const REQUEST_ID: &str = "req-target";

    fn date() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()
    }

    fn requests(id: &str, evidence: &str) -> Exchange {
        let list = json!([{
            "id": id,
            "project": "demo",
            "title": "Export reports",
            "description": "Keep the original words.",
            "fulfillment": "partial",
            "evidence": evidence,
            "task_ids": ["lt-linked"],
            "walkthroughs": ["lt-linked"],
        }]);
        Exchange::new("GET /requests", "200 OK", list.to_string().as_bytes())
    }

    fn patch_request(fulfillment: &str, evidence: &str) -> Exchange {
        Exchange::new("PATCH /requests/req-target", "200 OK", b"{}")
            .with_payload(json!({"fulfillment": fulfillment, "evidence": evidence}))
    }

    #[test]
    fn set_done_closes_a_task_without_a_payload() {
        let api = serve(vec![Exchange::new(
            "POST /tasks/lt-target/close",
            "204 No Content",
            b"",
        )]);
        api.set_done("lt-target", true, true, date()).unwrap();
    }

    #[test]
    fn set_done_reopens_a_task_as_pending() {
        let api = serve(vec![
            Exchange::new("PATCH /tasks/lt-target", "204 No Content", b"")
                .with_payload(json!({"status": "pending", "assignee": ""})),
        ]);
        api.set_done("lt-target", true, false, date()).unwrap();
    }

    #[test]
    fn set_done_marks_and_reopens_a_request_with_fresh_evidence() {
        let original = "  Build passed.\nScreenshot saved.  ";
        let marked = format!("{original}\n\n2026-12-31: Alessio marked this done.");
        let updated = format!("{marked}\n\nA newer check found a problem.");
        let reopened = format!("{updated}\n\n2026-12-31: Alessio reopened this.");
        let api = serve(vec![
            requests(REQUEST_ID, original),
            patch_request("fulfilled", &marked),
            requests(REQUEST_ID, &updated),
            patch_request("partial", &reopened),
        ]);
        api.set_done(REQUEST_ID, false, true, date()).unwrap();
        api.set_done(REQUEST_ID, false, false, date()).unwrap();
    }

    #[test]
    fn set_done_starts_empty_evidence_without_a_separator() {
        let api = serve(vec![
            requests(REQUEST_ID, ""),
            patch_request("fulfilled", "2026-12-31: Alessio marked this done."),
        ]);
        api.set_done(REQUEST_ID, false, true, date()).unwrap();
    }

    #[test]
    fn set_done_refuses_to_patch_when_the_request_is_missing() {
        let api = serve(vec![requests("req-other", "Do not change this.")]);
        let error = api.set_done(REQUEST_ID, false, true, date()).unwrap_err();
        assert_eq!(error.to_string(), "request req-target was not found");
    }
}
