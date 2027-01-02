//! Blocking tracker calls. Run them off the UI thread.
use anyhow::{Context as _, Result, bail, ensure};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    fmt,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
pub mod blockers;
pub mod change;
mod done;
mod lt;
use lt::Response;
pub mod walkthrough;
/// A project at `<root>/<slug>/src` is named by `<slug>`.
const MANAGED_ROOT: &str = "/home/osso";
const ATTEMPTS: u32 = 3;
const ACTOR: &str = "pi-desktop";
const LONGEST_RETRY_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub project: String,
    pub other_project: bool,
    /// The `partial` and `missing` ones first, else in the server's order.
    pub requests: Vec<Request>,
    pub tasks: Vec<Item>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub id: String,
    pub project: String,
    pub title: String,
    pub description: String,
    pub fulfillment: String,
    pub evidence: String,
    pub task_ids: Vec<String>,
    pub walkthroughs: Vec<String>,
    pub walkthrough_asked: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub description: String,
    pub status: String,
}

pub fn project_key<'a>(session: &str, cwd: &'a str) -> &'a str {
    // The engine and the game share a checkout, but not a tracker project.
    match session {
        "01a26c13-7d86-7600-93ff-95557c792e3f" => "vermintide-engine",
        _ => cwd,
    }
}

pub fn load(key: &str, displayed: Option<String>) -> Result<Board> {
    Api::default().load(key, displayed)
}

/// Load the project board that contains this exact task or request ID.
pub fn linked_board(id: &str, key: &str) -> Result<Board> {
    Api::default().linked_board(id, key)
}

/// Create a task once. If the response does not confirm the outcome, look for
/// the task among those whose IDs are not in `known`.
pub fn create(project: &str, title: &str, description: &str, known: &[String]) -> Result<Item> {
    Api::default().create(project, title, description, known)
}

/// Find one exact match that was not in the task list before creation.
pub fn reconcile(
    project: &str,
    title: &str,
    description: &str,
    known: &[String],
) -> Result<Option<Item>> {
    let api = Api::default();
    api.reconcile(project, title, description, known)
        .context(Uncertain)
}

/// The task might have been created. Check the task list before posting again.
#[derive(Debug)]
pub struct Uncertain;

impl fmt::Display for Uncertain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Task creation is uncertain. Check the task list before trying again.")
    }
}

impl std::error::Error for Uncertain {}

/// Mark only this tracker item as done, or reopen it.
pub fn set_done(id: &str, task: bool, done: bool) -> Result<()> {
    Api::default().set_done(id, task, done, chrono::Local::now().date_naive())
}

/// The images and videos attached to a task, each with its MIME type.
pub fn media(task_id: &str) -> Result<Vec<(Vec<u8>, String)>> {
    Api::default().media(task_id)
}

struct Api {
    #[cfg(test)]
    fixture: Option<std::net::SocketAddr>,
}
impl Default for Api {
    fn default() -> Self {
        Self {
            #[cfg(test)]
            fixture: tests::FIXTURE.get(),
        }
    }
}
impl Api {
    fn load(&self, key: &str, displayed: Option<String>) -> Result<Board> {
        self.load_project(key, displayed, self.load_requests()?)
    }

    fn linked_board(&self, id: &str, key: &str) -> Result<Board> {
        ensure!(!id.is_empty(), "missing tracker ID");
        let board = if id.starts_with("req-") {
            let requests = self.load_requests()?;
            let request = requests
                .iter()
                .find(|request| request.id == id)
                .with_context(|| format!("request {id} was not found"))?;
            self.load_project(key, Some(request.project.clone()), requests)?
        } else {
            let project = self.load_task_project(id)?;
            self.load(key, Some(project))?
        };
        ensure!(
            board.tasks.iter().any(|task| task.id == id)
                || board.requests.iter().any(|request| request.id == id),
            "ID {id} was not found on the {} board",
            board.project
        );
        Ok(board)
    }

    fn load_requests(&self) -> Result<Vec<Request>> {
        self.get_list("requests", &[], parse_request)
    }

    fn read_request(&self, id: &str) -> Result<Request> {
        self.load_requests()?
            .into_iter()
            .find(|request| request.id == id)
            .with_context(|| format!("request {id} was not found"))
    }

    fn load_task_project(&self, id: &str) -> Result<String> {
        let segment: String = form_urlencoded::byte_serialize(id.as_bytes()).collect();
        let path = format!("tasks/{}", segment.replace('+', "%20"));
        let response = self.send(Method::GET, &path, &[], None)?;
        read_json(response)
            .and_then(|value| text(&value, "project"))
            .with_context(|| format!("read GET /{path}"))
    }

    fn load_project(
        &self,
        key: &str,
        displayed: Option<String>,
        all: Vec<Request>,
    ) -> Result<Board> {
        let selected = project_slug(all.iter().map(|r| r.project.as_str()), key)?;
        let other_project = displayed.as_ref().is_some_and(|slug| slug != &selected);
        let project = displayed.unwrap_or(selected);
        let tasks = self.get_list("tasks", &[("project", &project)], parse_item)?;
        let mut requests: Vec<_> = all.into_iter().filter(|r| r.project == project).collect();
        requests.sort_by_key(|r| !matches!(r.fulfillment.as_str(), "partial" | "missing"));
        Ok(Board {
            project,
            other_project,
            requests,
            tasks,
        })
    }

    fn create(
        &self,
        project: &str,
        title: &str,
        description: &str,
        known: &[String],
    ) -> Result<Item> {
        let payload = serde_json::json!({
            "project": project,
            "title": title,
            "description": description,
        });
        let response = self.send_raw(Method::POST, "tasks", &[], Some(&payload));
        if refused(&response) {
            return read_created_task(response?);
        }
        let post_error = match response.and_then(read_created_task) {
            Ok(item) => return Ok(item),
            Err(error) => error,
        };
        self.reconcile(project, title, description, known)
            .and_then(|item| item.context("no new matching task was found"))
            .map_err(|error| post_error.context(format!("could not reconcile the POST: {error:#}")))
            .context(Uncertain)
    }

    fn reconcile(
        &self,
        project: &str,
        title: &str,
        description: &str,
        known: &[String],
    ) -> Result<Option<Item>> {
        let tasks = self.get_list("tasks", &[("project", project)], parse_item)?;
        let mut matches = tasks.into_iter().filter(|task| {
            task.title == title && task.description == description && !known.contains(&task.id)
        });
        let first = matches.next();
        ensure!(matches.next().is_none(), "more than one new task matches");
        Ok(first)
    }

    fn attachments(&self, task_id: &str) -> Result<Vec<(i64, String)>> {
        let path = format!("tasks/{task_id}/attachments");
        self.get_list(&path, &[], |attachment| {
            let id = attachment["id"]
                .as_i64()
                .context("an attachment without id")?;
            Ok((id, text(attachment, "mime_type")?))
        })
    }

    fn media(&self, task_id: &str) -> Result<Vec<(Vec<u8>, String)>> {
        self.attachments(task_id)?
            .into_iter()
            .filter(|(_, mime)| mime.starts_with("image/") || mime.starts_with("video/"))
            .map(|(id, mime)| Ok((self.fetch_attachment(id)?, mime)))
            .collect()
    }

    fn fetch_attachment(&self, id: i64) -> Result<Vec<u8>> {
        let path = format!("attachments/{id}");
        Ok(self.send(Method::GET, &path, &[], None)?.body)
    }

    fn get_list<T>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        parse: impl Fn(&Value) -> Result<T>,
    ) -> Result<Vec<T>> {
        let response = self.send(Method::GET, path, query, None)?;
        let value: Value = read_json(response)?;
        value
            .as_array()
            .with_context(|| format!("{path} did not return a list"))?
            .iter()
            .map(parse)
            .collect()
    }

    fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Response> {
        let what = format!("{method} /{path}");
        let response = self.send_raw(method, path, query, body)?;
        check_status(response, &what)
    }

    /// Return the response without checking its status. Retry reads only.
    fn send_raw(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Response> {
        let mut route = format!("/{path}");
        if !query.is_empty() {
            route.push('?');
            let start = route.len();
            form_urlencoded::Serializer::for_suffix(&mut route, start)
                .extend_pairs(query)
                .finish();
        }
        let mut attempt = 1;
        loop {
            let result = self.call_lt(&method, &route, body);
            let wait = match &result {
                _ if method != Method::GET || attempt == ATTEMPTS => None,
                Ok(response) => response.retry_wait(attempt),
                Err(error) if error.is::<lt::Incomplete>() => Some(backoff(attempt)),
                Err(_) => None,
            };
            let Some(wait) = wait else {
                return result.with_context(|| format!("{method} /{path}"));
            };
            std::thread::sleep(wait);
            attempt += 1;
        }
    }
}

fn backoff(attempt: u32) -> Duration {
    let jitter = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| u64::from(now.subsec_millis() % 100));
    Duration::from_millis((100 << attempt) + jitter)
}

fn refused(reply: &Result<Response>) -> bool {
    reply.as_ref().is_ok_and(|response| {
        let status = response.status();
        status.is_client_error() && status != StatusCode::REQUEST_TIMEOUT
    })
}

fn check_status(response: Response, what: &str) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    bail!(
        "{what}: {status}: {}",
        String::from_utf8_lossy(&response.body)
    )
}

fn read_created_task(response: Response) -> Result<Item> {
    let response = check_status(response, "POST /tasks")?;
    let status = response.status();
    ensure!(
        status == StatusCode::CREATED,
        "POST /tasks: expected 201 Created, got {status}"
    );
    let value = read_json(response).context("read POST /tasks")?;
    parse_item(&value).context("read POST /tasks")
}

fn read_json<T: DeserializeOwned>(response: Response) -> Result<T> {
    serde_json::from_slice(&response.body).context("parse the tasks response")
}

fn text(value: &Value, field: &str) -> Result<String> {
    value[field]
        .as_str()
        .map(str::to_owned)
        .with_context(|| format!("`{field}` is not a string"))
}

fn dated(date: &str, words: &str) -> String {
    format!("{date}: {words}")
}

fn task_ids(value: &Value, field: &str) -> Result<Vec<String>> {
    let ids = value
        .as_array()
        .with_context(|| format!("`{field}` is not a list"))?;
    ids.iter()
        .map(|id| id.as_str().map(str::to_owned))
        .collect::<Option<_>>()
        .with_context(|| format!("an id in `{field}` is not a string"))
}

fn parse_request(value: &Value) -> Result<Request> {
    let walkthroughs = match value.get("walkthroughs") {
        Some(ids) => task_ids(ids, "walkthroughs")?,
        None => Vec::new(),
    };
    let walkthrough_asked = match &value["walkthrough_asked_at"] {
        Value::Null => false,
        Value::String(_) => true,
        _ => bail!("`walkthrough_asked_at` is not a string or null"),
    };
    Ok(Request {
        id: text(value, "id")?,
        project: text(value, "project")?,
        title: text(value, "title")?,
        description: text(value, "description")?,
        fulfillment: text(value, "fulfillment")?,
        evidence: text(value, "evidence")?,
        task_ids: task_ids(&value["task_ids"], "task_ids")?,
        walkthroughs,
        walkthrough_asked,
    })
}

fn parse_item(value: &Value) -> Result<Item> {
    Ok(Item {
        id: text(value, "id")?,
        title: text(value, "title")?,
        // The tracker stores a task without a description as null.
        description: match value["description"] {
            Value::Null => String::new(),
            _ => text(value, "description")?,
        },
        status: text(value, "status")?,
    })
}

/// Managed checkout names are exact, even when only a shorter prefix has requests.
fn project_slug<'a>(with_requests: impl Iterator<Item = &'a str>, cwd: &str) -> Result<String> {
    if !cwd.is_empty() && !cwd.contains('/') {
        return Ok(cwd.to_owned());
    }
    if let Some(project) = managed_slug(cwd) {
        return Ok(project.to_owned());
    }
    let mut slugs: Vec<_> = with_requests.collect();
    slugs.sort_by_key(|slug| (std::cmp::Reverse(slug.len()), *slug));
    slugs.dedup();
    if let Some(slug) = crate::project_icons::project_name(slugs.iter().copied(), cwd) {
        return Ok(slug.to_owned());
    }
    Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .with_context(|| format!("no project name in {cwd}"))
}

fn managed_slug(cwd: &str) -> Option<&str> {
    let mut parts = Path::new(cwd).strip_prefix(MANAGED_ROOT).ok()?.iter();
    let slug = parts.next()?;
    (parts.next()? == "src").then(|| slug.to_str())?
}

#[cfg(test)]
pub(super) mod tests {
    use std::{
        cell::Cell,
        io::{BufRead as _, BufReader, Read as _, Write as _},
        net::{TcpListener, TcpStream},
    };

    use super::*;

    thread_local! {
        /// The tracker of [`Api::default`] in a UI test, set by [`serve_ui`].
        pub(super) static FIXTURE: Cell<Option<std::net::SocketAddr>> = const { Cell::new(None) };
    }

    /// Answer the panel's own calls, which run on the test's thread.
    pub(in crate::app::tasks) fn serve_ui(exchanges: Vec<Exchange>) {
        FIXTURE.set(serve(exchanges).fixture);
    }

    #[test]
    fn shared_checkout_keeps_engine_and_game_requests_separate() {
        let cwd = "/home/osso/world-of-osso/src";
        let project = |session, dir| {
            project_slug(
                ["vermintide", "world-of-osso"].into_iter(),
                project_key(session, dir),
            )
            .unwrap()
        };
        assert_eq!(
            project("01a26c13-7d86-7600-93ff-95557c792e3f", cwd),
            "vermintide-engine"
        );
        assert_eq!(
            project("01a11b35-eff4-7f84-90eb-c1d4d71a5801", cwd),
            "world-of-osso"
        );
        assert_eq!(
            project(
                "01a2a2b7-4d13-781f-9612-edd01d042e6c",
                "/home/osso/osso-lang/src"
            ),
            "osso-lang"
        );
    }

    #[test]
    fn the_project_comes_from_the_checkout_then_requests_then_the_directory() {
        assert_eq!(
            project_slug(["pi"].into_iter(), "/home/osso/pi-desktop/src").unwrap(),
            "pi-desktop"
        );
        let slug = |cwd: &str| project_slug(["pi", "pi-desktop", "pi"].into_iter(), cwd).unwrap();
        assert_eq!(slug("/home/osso/pi-desktop/src"), "pi-desktop");
        assert_eq!(slug("/home/osso/.worktrees/pi-desktop-tasks"), "pi-desktop");
        assert_eq!(slug("/home/osso/llm-tasks/src"), "llm-tasks");
        assert_eq!(slug("/home/osso/llm-tasks/src/ui"), "llm-tasks");
        assert_eq!(slug("/syncthing/Sync/Projects/cli/slack"), "slack");
        assert!(project_slug(std::iter::empty(), "/").is_err());
    }

    pub(in crate::app::tasks) struct Exchange {
        request: &'static str,
        payload: Option<Value>,
        response: Vec<u8>,
    }

    impl Exchange {
        pub(in crate::app::tasks) fn new(request: &'static str, status: &str, body: &[u8]) -> Self {
            let len = body.len();
            let headers =
                format!("HTTP/1.1 {status}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n");
            let mut response = headers.into_bytes();
            response.extend_from_slice(body);
            Self {
                request,
                payload: None,
                response,
            }
        }

        pub(in crate::app::tasks) fn with_payload(mut self, payload: Value) -> Self {
            self.payload = Some(payload);
            self
        }

        fn reply(self, stream: TcpStream) {
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            stream.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), format!("{} HTTP/1.1", self.request));
            let len = read_content_length(&mut stream);
            let mut body = vec![0; len];
            stream.read_exact(&mut body).unwrap();
            match self.payload {
                Some(expected) => {
                    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), expected)
                }
                None => assert!(body.is_empty(), "unexpected body for {}", self.request),
            }
            stream.get_mut().write_all(&self.response).unwrap();
        }
    }

    fn read_content_length(stream: &mut BufReader<TcpStream>) -> usize {
        let mut len = 0;
        loop {
            let mut line = String::new();
            assert_ne!(
                stream.read_line(&mut line).unwrap(),
                0,
                "incomplete headers"
            );
            if line == "\r\n" {
                return len;
            }
            let (name, value) = line.split_once(':').unwrap();
            if name.eq_ignore_ascii_case("content-length") {
                len = value.trim().parse().unwrap();
            }
        }
    }

    /// Check and answer one request per response, each on its own connection.
    pub(super) fn serve(exchanges: Vec<Exchange>) -> Api {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let fixture = Some(listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for exchange in exchanges {
                let (stream, _) = listener.accept().unwrap();
                exchange.reply(stream);
            }
        });
        Api { fixture }
    }

    #[test]
    fn a_transient_failure_is_retried_and_a_refusal_is_reported() {
        let api = serve(vec![
            Exchange {
                response: Vec::new(),
                ..Exchange::new("GET /tasks", "200 OK", b"")
            },
            Exchange::new("GET /tasks", "503 Service Unavailable", b""),
            Exchange::new("GET /tasks", "200 OK", b"[]"),
            Exchange::new("GET /tasks", "409 Conflict", br#"{"error":"nope"}"#),
        ]);
        assert_eq!(api.get_list("tasks", &[], parse_item).unwrap(), []);
        let err = api.get_list("tasks", &[], parse_item).unwrap_err();
        assert_eq!(err.to_string(), "GET /tasks: 409 Conflict: nope");
    }

    const TASK_TITLE: &str = "  Fix the Café label  ";
    const TASK_DESCRIPTION: &str = "First line.\nSecond line.";
    const PROJECT_TASKS: &str = "GET /tasks?project=demo";
    const CREATED_TASK: &[u8] =
        br#"{"id":"lt-new","title":"Saved title","description":null,"status":"todo"}"#;

    fn create_exchange(status: &str, body: &[u8]) -> Exchange {
        Exchange::new("POST /tasks", status, body).with_payload(serde_json::json!({
            "project": "demo",
            "title": TASK_TITLE,
            "description": TASK_DESCRIPTION,
        }))
    }

    #[test]
    fn create_posts_exact_fields_and_reads_created_task() {
        let api = serve(vec![create_exchange("201 Created", CREATED_TASK)]);
        let item = api
            .create("demo", TASK_TITLE, TASK_DESCRIPTION, &[])
            .unwrap();
        assert_eq!(
            item,
            Item {
                id: "lt-new".into(),
                title: "Saved title".into(),
                description: String::new(),
                status: "todo".into(),
            }
        );
    }

    #[test]
    fn create_reconciles_uncertain_post_without_resending_it() {
        let task = |id, title, description| serde_json::json!({"id": id, "title": title, "description": description, "status": "todo"});
        let matching_tasks = serde_json::json!([
            task("lt-known", TASK_TITLE, TASK_DESCRIPTION),
            task("lt-short-title", TASK_TITLE.trim(), TASK_DESCRIPTION),
            task("lt-short-description", TASK_TITLE, "First line."),
            task("lt-new", TASK_TITLE, TASK_DESCRIPTION),
        ]);
        let redirect = Exchange {
            response: b"HTTP/1.1 303 See Other\r\nLocation: /tasks\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            ..create_exchange("303 See Other", b"")
        };
        for post in [
            create_exchange("503 Service Unavailable", b""),
            create_exchange("408 Request Timeout", b""),
            redirect,
        ] {
            let api = serve(vec![
                post,
                Exchange::new(
                    PROJECT_TASKS,
                    "200 OK",
                    matching_tasks.to_string().as_bytes(),
                ),
            ]);
            let known = ["lt-known".into()];
            let item = api
                .create("demo", TASK_TITLE, TASK_DESCRIPTION, &known)
                .unwrap();
            assert_eq!(item.id, "lt-new");
        }
    }

    #[test]
    fn create_reports_uncertainty_when_reconciliation_cannot_confirm() {
        let matching_task = |id| {
            serde_json::json!({
                "id": id, "title": TASK_TITLE, "description": TASK_DESCRIPTION, "status": "todo",
            })
        };
        let duplicates = serde_json::json!([matching_task("lt-1"), matching_task("lt-2")]);
        let cases = [
            (
                create_exchange("200 OK", CREATED_TASK),
                Exchange::new(PROJECT_TASKS, "200 OK", b"[]"),
                "expected 201 Created, got 200 OK",
                "no new matching task was found",
            ),
            (
                create_exchange("201 Created", b"[]"),
                Exchange::new(PROJECT_TASKS, "200 OK", duplicates.to_string().as_bytes()),
                "`id` is not a string",
                "more than one new task matches",
            ),
            (
                Exchange {
                    response: Vec::new(),
                    ..create_exchange("201 Created", b"")
                },
                Exchange::new(
                    PROJECT_TASKS,
                    "403 Forbidden",
                    br#"{"error":"not allowed"}"#,
                ),
                "POST /tasks",
                "403 Forbidden: not allowed",
            ),
        ];
        for (post, read, post_failure, read_failure) in cases {
            let api = serve(vec![post, read]);
            let error = api
                .create("demo", TASK_TITLE, TASK_DESCRIPTION, &[])
                .unwrap_err();
            assert!(error.is::<Uncertain>());
            let message = format!("{error:#}");
            assert!(message.contains(post_failure), "{message}");
            assert!(message.contains(read_failure), "{message}");
        }
    }

    #[test]
    fn create_reports_refusal_without_reconciling() {
        let api = serve(vec![create_exchange(
            "422 Unprocessable Entity",
            br#"{"error":"project rejected"}"#,
        )]);
        let error = api
            .create("demo", TASK_TITLE, TASK_DESCRIPTION, &[])
            .unwrap_err();
        assert!(!error.is::<Uncertain>());
        assert_eq!(
            error.to_string(),
            "POST /tasks: 422 Unprocessable Entity: project rejected"
        );
    }

    const LINKED_TASK: &str =
        r#"{"id":"lt-1234","title":"Task","description":null,"status":"todo","project":"demo"}"#;
    const LINKED_REQUESTS: &[u8] = br#"[
        {"id":"req-neighbor","project":"other","title":"Other project","description":"",
         "fulfillment":"missing","evidence":"","task_ids":[],"walkthroughs":[]},
        {"id":"req-linked","project":"demo","title":"Request","description":"",
         "fulfillment":"missing","evidence":"","task_ids":[],"walkthroughs":[]}
    ]"#;

    fn linked_task_board(tasks: &str) -> Api {
        serve(vec![
            Exchange::new("GET /tasks/lt-1234", "200 OK", LINKED_TASK.as_bytes()),
            Exchange::new("GET /requests", "200 OK", LINKED_REQUESTS),
            Exchange::new(PROJECT_TASKS, "200 OK", tasks.as_bytes()),
        ])
    }

    #[test]
    fn linked_board_loads_the_task_project() {
        let api = linked_task_board(&format!("[{LINKED_TASK}]"));
        let board = api.linked_board("lt-1234", "/home/osso/other/src").unwrap();
        assert!(board.other_project);
        assert_eq!(board.project, "demo");
        assert_eq!(board.tasks[0].id, "lt-1234");
        assert_eq!(board.requests[0].id, "req-linked");
    }

    #[test]
    fn linked_board_reports_a_task_missing_from_the_loaded_board() {
        let other_task = LINKED_TASK.replace("lt-1234", "lt-12345");
        let api = linked_task_board(&format!("[{other_task}]"));
        assert_eq!(
            api.linked_board("lt-1234", "demo").unwrap_err().to_string(),
            "ID lt-1234 was not found on the demo board"
        );
    }

    #[test]
    fn linked_board_reuses_the_request_list_for_the_board() {
        let api = serve(vec![
            Exchange::new("GET /requests", "200 OK", LINKED_REQUESTS),
            Exchange::new(PROJECT_TASKS, "200 OK", b"[]"),
        ]);
        let board = api
            .linked_board("req-linked", "/home/osso/demo/src")
            .unwrap();
        assert!(!board.other_project);
        assert_eq!(board.project, "demo");
        assert_eq!(board.requests.len(), 1);
        assert_eq!(board.requests[0].id, "req-linked");
    }

    #[test]
    fn linked_board_reports_a_missing_request_id() {
        let api = serve(vec![Exchange::new(
            "GET /requests",
            "200 OK",
            LINKED_REQUESTS,
        )]);
        assert_eq!(
            api.linked_board("req-link", "demo")
                .unwrap_err()
                .to_string(),
            "request req-link was not found"
        );
    }

    #[test]
    fn linked_board_reports_a_missing_task_id() {
        let api = serve(vec![Exchange::new(
            "GET /tasks/lt-1234",
            "404 Not Found",
            br#"{"error":"Task not found: lt-1234"}"#,
        )]);
        let message = api.linked_board("lt-1234", "demo").unwrap_err().to_string();
        assert_eq!(
            message,
            "GET /tasks/lt-1234: 404 Not Found: Task not found: lt-1234"
        );
    }

    #[test]
    fn board_and_binary_media_use_lt_with_encoded_project() {
        let picture = [0, 255, 10, 13];
        let api = serve(vec![
            Exchange::new("GET /requests", "200 OK", b"[]"),
            Exchange::new("GET /tasks?project=a%26b+c", "200 OK", b"[]"),
            Exchange::new(
                "GET /tasks/lt-1/attachments",
                "200 OK",
                br#"[{"id":42,"mime_type":"image/png"}]"#,
            ),
            Exchange::new("GET /attachments/42", "200 OK", &picture),
        ]);
        assert_eq!(api.load("a&b c", None).unwrap().project, "a&b c");
        assert_eq!(
            api.media("lt-1").unwrap(),
            [(picture.to_vec(), "image/png".into())]
        );
    }
}
