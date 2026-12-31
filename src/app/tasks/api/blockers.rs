//! The tasks that must be completed before a task is ready.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    Add,
    Remove,
}

/// Load the blockers of a task. Only those not in `known` need a request each.
pub fn load(task_id: &str, known: &[Item]) -> Result<Vec<Item>> {
    Api::default().load_blockers(task_id, known)
}

/// Add or remove one blocker and return the blockers as stored.
pub fn change(
    task_id: &str,
    blocker_id: &str,
    change: Change,
    known: &[Item],
) -> Result<Vec<Item>> {
    Api::default().change_blocker(task_id, blocker_id, change, known)
}

impl Api {
    fn load_blockers(&self, task_id: &str, known: &[Item]) -> Result<Vec<Item>> {
        let path = format!("tasks/{task_id}/dependencies");
        self.get_list(&path, &[], |entry| text(entry, "depends_on"))?
            .into_iter()
            .map(|id| match known.iter().find(|task| task.id == id) {
                Some(task) => Ok(task.clone()),
                None => self.load_task(&id),
            })
            .collect()
    }

    fn load_task(&self, id: &str) -> Result<Item> {
        let path = format!("tasks/{id}");
        let response = self.send(Method::GET, &path, &[], None)?;
        parse_item(&read_json(response)?).with_context(|| format!("read GET /{path}"))
    }

    fn change_blocker(
        &self,
        task_id: &str,
        blocker_id: &str,
        change: Change,
        known: &[Item],
    ) -> Result<Vec<Item>> {
        let path = format!("tasks/{task_id}/dependencies");
        let (method, path, payload) = match change {
            Change::Add => (
                Method::POST,
                path,
                Some(serde_json::json!({"depends_on": blocker_id})),
            ),
            Change::Remove => (Method::DELETE, format!("{path}/{blocker_id}"), None),
        };
        let what = format!("{method} /{path}");
        let reply = self.send_raw(method, &path, &[], payload.as_ref());
        let rejected = refused(&reply);
        let error = match reply.and_then(|response| check_status(response, &what)) {
            Ok(_) => return self.load_blockers(task_id, known),
            Err(error) if rejected => return Err(error),
            Err(error) => error,
        };
        let stored = self.load_blockers(task_id, known);
        // The answer can be lost after the server saved the change.
        let wanted = change == Change::Add;
        match stored {
            Ok(list) if list.iter().any(|task| task.id == blocker_id) == wanted => Ok(list),
            _ => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Exchange, serve};
    use super::*;

    const LIST: &str = "GET /tasks/lt-a/dependencies";
    const ADD: &str = "POST /tasks/lt-a/dependencies";
    const REMOVE: &str = "DELETE /tasks/lt-a/dependencies/lt-b";
    const STORED: &[u8] = br#"[{"task_id":"lt-a","depends_on":"lt-b","dep_type":"blocks"}]"#;

    fn known() -> Vec<Item> {
        vec![Item {
            id: "lt-b".into(),
            title: "First".into(),
            status: "pending".into(),
            ..Default::default()
        }]
    }

    fn add(response: &str, body: &[u8]) -> Exchange {
        Exchange::new(ADD, response, body).with_payload(serde_json::json!({"depends_on": "lt-b"}))
    }

    #[test]
    fn blockers_of_another_project_are_read_by_id() {
        let api = serve(vec![
            Exchange::new(
                LIST,
                "200 OK",
                br#"[{"depends_on":"lt-b"},{"depends_on":"lt-far"}]"#,
            ),
            Exchange::new(
                "GET /tasks/lt-far",
                "200 OK",
                br#"{"id":"lt-far","title":"Far","description":null,"status":"completed"}"#,
            ),
        ]);
        let blockers = api.load_blockers("lt-a", &known()).unwrap();
        let shown: Vec<_> = blockers.iter().map(|b| (&*b.title, &*b.status)).collect();
        assert_eq!(shown, [("First", "pending"), ("Far", "completed")]);
    }

    #[test]
    fn blocker_changes_return_the_stored_list() {
        let api = serve(vec![
            add("204 No Content", b""),
            Exchange::new(LIST, "200 OK", STORED),
            Exchange::new(REMOVE, "204 No Content", b""),
            Exchange::new(LIST, "200 OK", b"[]"),
        ]);
        let change = |change| api.change_blocker("lt-a", "lt-b", change, &known());
        assert_eq!(change(Change::Add).unwrap(), known());
        assert_eq!(change(Change::Remove).unwrap(), []);
    }

    #[test]
    fn a_blocker_saved_before_a_lost_reply_is_not_sent_again() {
        let api = serve(vec![
            add("502 Bad Gateway", b""),
            Exchange::new(LIST, "200 OK", STORED),
        ]);
        let stored = api.change_blocker("lt-a", "lt-b", Change::Add, &known());
        assert_eq!(stored.unwrap(), known());
    }

    #[test]
    fn a_refused_blocker_reports_the_reason() {
        let api = serve(vec![add(
            "409 Conflict",
            br#"{"error":"dependency cycle"}"#,
        )]);
        let error = api
            .change_blocker("lt-a", "lt-b", Change::Add, &[])
            .unwrap_err();
        assert!(
            error
                .to_string()
                .ends_with("409 Conflict: dependency cycle"),
            "{error}"
        );
    }
}
