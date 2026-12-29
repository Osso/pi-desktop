//! The shared task tracker's HTTP API, for one project's requests, tasks and
//! their pictures. Every call blocks: run it off the UI thread.
//!
//! Debug builds read `PI_DESKTOP_TASKS_URL`, a loopback `http` URL that
//! replaces the production server, so that tests never reach it.

use std::{
    fmt,
    io::Cursor,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, bail, ensure};
use reqwest::{
    Method, StatusCode, Url,
    blocking::{Body, Client, Response},
    header, redirect,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

pub mod walkthrough;

const PRODUCTION_URL: &str = "https://tasks.localdomain";
const NAS_CA: &str = "/etc/ssl/osso/nas-ca.pem";
const URL_OVERRIDE: &str = "PI_DESKTOP_TASKS_URL";
/// A project at `<root>/<slug>/src` is named by `<slug>`.
const MANAGED_ROOT: &str = "/home/osso";
const ATTEMPTS: u32 = 3;
const LONGEST_RETRY_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub project: String,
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

pub fn load(key: &str) -> Result<Board> {
    Api::from_env()?.load(key)
}

/// Create a task once. If the response does not confirm the outcome, look for
/// the task among those whose IDs are not in `known`.
pub fn create(project: &str, title: &str, description: &str, known: &[String]) -> Result<Item> {
    Api::from_env()?.create(project, title, description, known)
}

/// Find one exact match that was not in the task list before creation.
pub fn reconcile(
    project: &str,
    title: &str,
    description: &str,
    known: &[String],
) -> Result<Option<Item>> {
    let api = Api::from_env().context(Uncertain)?;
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

/// The images and videos attached to a task, each with its MIME type.
pub fn media(task_id: &str) -> Result<Vec<(Vec<u8>, String)>> {
    Api::from_env()?.media(task_id)
}

struct Api {
    base: Url,
    token: String,
    client: Client,
}

impl Api {
    fn from_env() -> Result<Self> {
        let injected = std::env::var_os(URL_OVERRIDE).filter(|_| cfg!(debug_assertions));
        let base = match &injected {
            Some(url) => loopback_url(url.to_str().context("the tasks URL is not UTF-8")?)?,
            None => Url::parse(PRODUCTION_URL)?,
        };
        let home = std::env::var_os("HOME").context("HOME is not set")?;
        let path = Path::new(&home).join(".config/llm-tasks/token");
        let token = std::fs::read_to_string(&path)
            .with_context(|| format!("read the tasks token {}", path.display()))?;
        Self::new(base, token.trim())
    }

    fn new(base: Url, token: &str) -> Result<Self> {
        ensure!(!token.is_empty(), "the tasks token is empty");
        let mut client = Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(redirect::Policy::none());
        if base.scheme() == "http" {
            // A proxy would carry the loopback request and its token away.
            client = client.no_proxy();
        } else {
            let pem = std::fs::read(NAS_CA).with_context(|| format!("read Tasks CA {NAS_CA}"))?;
            client =
                trust_tasks_ca(client, &pem).with_context(|| format!("load Tasks CA {NAS_CA}"))?;
        }
        Ok(Self {
            base,
            token: token.to_owned(),
            client: client.build()?,
        })
    }

    fn load(&self, key: &str) -> Result<Board> {
        let all = self.get_list("requests", &[], parse_request)?;
        let project = project_slug(all.iter().map(|r| r.project.as_str()), key)?;
        let tasks = self.get_list("tasks", &[("project", &project)], parse_item)?;
        let mut requests: Vec<_> = all.into_iter().filter(|r| r.project == project).collect();
        requests.sort_by_key(|r| !matches!(r.fulfillment.as_str(), "partial" | "missing"));
        Ok(Board {
            project,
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
        if response.as_ref().is_ok_and(|response| {
            let status = response.status();
            status.is_client_error() && status != StatusCode::REQUEST_TIMEOUT
        }) {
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

    fn media(&self, task_id: &str) -> Result<Vec<(Vec<u8>, String)>> {
        let path = format!("tasks/{task_id}/attachments");
        let attachments = self.get_list(&path, &[], |attachment| {
            let id = attachment["id"]
                .as_i64()
                .context("an attachment without id")?;
            Ok((id, text(attachment, "mime_type")?))
        })?;
        attachments
            .into_iter()
            .filter(|(_, mime)| mime.starts_with("image/") || mime.starts_with("video/"))
            .map(|(id, mime)| Ok((self.fetch_attachment(id)?, mime)))
            .collect()
    }

    fn fetch_attachment(&self, id: i64) -> Result<Vec<u8>> {
        let path = format!("attachments/{id}");
        let response = self.send(Method::GET, &path, &[], None)?;
        let bytes = response.bytes().with_context(|| format!("read {path}"))?;
        Ok(bytes.to_vec())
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
        let url = self.base.join(path)?;
        let mut attempt = 1;
        loop {
            let mut request = self
                .client
                .request(method.clone(), url.clone())
                .query(query)
                .bearer_auth(&self.token)
                .header("X-LT-Actor", "pi-desktop");
            if let Some(body) = body {
                let bytes = serde_json::to_vec(body)?;
                // A non-reusable body also prevents transport-level replays.
                let len = bytes.len() as u64;
                request = request
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::sized(Cursor::new(bytes), len));
            }
            let result = request.send();
            let wait = match &result {
                _ if method != Method::GET || attempt == ATTEMPTS => None,
                Ok(response) => retry_wait(response, attempt),
                Err(err) => (err.is_connect() || err.is_timeout()).then(|| backoff(attempt)),
            };
            let Some(wait) = wait else {
                return result.with_context(|| format!("{method} /{path}"));
            };
            std::thread::sleep(wait);
            attempt += 1;
        }
    }
}

fn trust_tasks_ca(
    client: reqwest::blocking::ClientBuilder,
    pem: &[u8],
) -> Result<reqwest::blocking::ClientBuilder> {
    let mut certs = reqwest::Certificate::from_pem_bundle(pem)?;
    ensure!(certs.len() == 1, "expected one Tasks CA certificate");
    Ok(client.add_root_certificate(certs.remove(0)))
}

fn loopback_url(url: &str) -> Result<Url> {
    let url = Url::parse(url).context("parse the tasks URL")?;
    let loopback = url.host_str().is_some_and(|host| {
        host.trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
    });
    ensure!(
        url.scheme() == "http" && loopback,
        "{URL_OVERRIDE} must be an http URL of a loopback address"
    );
    Ok(url)
}

/// How long to wait before another attempt; `None` when the answer stands.
fn retry_wait(response: &Response, attempt: u32) -> Option<Duration> {
    let transient = matches!(
        response.status(),
        StatusCode::TOO_MANY_REQUESTS
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    );
    if !transient {
        return None;
    }
    let asked = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok()?.parse().ok())
        .map(Duration::from_secs);
    match asked {
        // Too long to hold the panel: report the failure instead.
        Some(wait) if wait > LONGEST_RETRY_AFTER => None,
        Some(wait) => Some(wait),
        None => Some(backoff(attempt)),
    }
}

fn backoff(attempt: u32) -> Duration {
    let jitter = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| u64::from(now.subsec_millis() % 100));
    Duration::from_millis((100 << attempt) + jitter)
}

fn check_status(response: Response, what: &str) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response
        .text()
        .with_context(|| format!("{what}: {status}"))?;
    let message = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| value["error"].as_str().map(str::to_owned))
        .unwrap_or(body);
    bail!("{what}: {status}: {message}")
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
    let bytes = response.bytes().context("read the tasks response")?;
    serde_json::from_slice(&bytes).context("parse the tasks response")
}

fn text(value: &Value, field: &str) -> Result<String> {
    value[field]
        .as_str()
        .map(str::to_owned)
        .with_context(|| format!("`{field}` is not a string"))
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
mod tests {
    use std::{
        io::{BufRead as _, BufReader, Read as _, Write as _},
        net::{TcpListener, TcpStream},
        process::{Child, Command, Stdio},
    };

    use super::*;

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

    #[test]
    fn tasks_reject_an_invalid_ca_before_sending_a_request() {
        assert!(trust_tasks_ca(Client::builder(), b"not a certificate").is_err());
    }

    #[test]
    fn only_a_loopback_http_url_can_replace_the_server() {
        assert!(loopback_url("http://127.0.0.1:8095").is_ok());
        assert!(loopback_url("http://[::1]:8095").is_ok());
        for url in [
            PRODUCTION_URL,
            "http://192.168.1.2:8095",
            "http://127.0.0.1.example.com",
            "http://127.0.0.1@example.com",
            "nonsense",
        ] {
            assert!(loopback_url(url).is_err(), "{url}");
        }
    }

    pub(super) struct Exchange {
        request: &'static str,
        payload: Option<Value>,
        response: Vec<u8>,
    }

    impl Exchange {
        pub(super) fn new(request: &'static str, status: &str, body: &[u8]) -> Self {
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

        pub(super) fn with_payload(mut self, payload: Value) -> Self {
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
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for exchange in exchanges {
                let (stream, _) = listener.accept().unwrap();
                exchange.reply(stream);
            }
        });
        Api::new(loopback_url(&url).unwrap(), "token").unwrap()
    }

    #[test]
    fn a_transient_failure_is_retried_and_a_refusal_is_reported() {
        let api = serve(vec![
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
        for post in [create_exchange("503 Service Unavailable", b""), redirect] {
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

    struct Server(Child);

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    const CHILD: &str = "PI_DESKTOP_TASKS_TEST_CHILD";

    /// Runs `lt serve` on a copy of the sample database, then this test again
    /// with a temporary HOME and the injected URL, to use the public functions.
    #[test]
    #[ignore = "needs ~/.cache/panel-kit/{lt,sample.db}"]
    fn a_local_lt_server_serves_requests_tasks_and_media() {
        if std::env::var_os(CHILD).is_some() {
            return use_the_public_functions();
        }
        let kit = Path::new(&std::env::var_os("HOME").unwrap()).join(".cache/panel-kit");
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/llm-tasks");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("token"), "test-token\n").unwrap();
        let db = home.path().join("tasks.db");
        std::fs::copy(kit.join("sample.db"), &db).unwrap();
        let address = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let _server = Server(
            Command::new(kit.join("lt"))
                .arg("--db")
                .arg(&db)
                .args(["serve", "--addr", &address.to_string(), "--token-file"])
                .arg(config.join("token"))
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let started = std::time::Instant::now();
        while TcpStream::connect(address).is_err() {
            assert!(started.elapsed() < Duration::from_secs(10), "lt serve");
            std::thread::sleep(Duration::from_millis(20));
        }
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["a_local_lt_server", "--ignored", "--nocapture"])
            .env("HOME", home.path())
            .env(URL_OVERRIDE, format!("http://{address}"))
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn use_the_public_functions() {
        let board = load("/home/osso/osso-kernel/src").unwrap();
        assert_eq!(board.project, "osso-kernel");
        assert!(board.requests.iter().all(|r| r.project == board.project));
        let open: Vec<_> = board
            .requests
            .iter()
            .map(|r| matches!(r.fulfillment.as_str(), "partial" | "missing"))
            .collect();
        assert!(open.is_sorted_by(|a, b| a >= b), "{open:?}");
        assert!(open.contains(&true) && open.contains(&false), "{open:?}");
        let picture = board.tasks.iter().find(|t| t.id == "lt-0ab7").unwrap();
        assert_eq!(picture.title, "Pictures: Run Discord as it is");

        let pictures = media("lt-0ab7").unwrap();
        assert_eq!(pictures.len(), 1);
        assert_eq!(pictures[0].1, "image/png");
        assert_eq!(pictures[0].0.len(), 346475);
        assert!(pictures[0].0.starts_with(b"\x89PNG"));

        let tasks_only = load("/nowhere/no-such-project").unwrap();
        assert_eq!(tasks_only.project, "no-such-project");
        assert!(tasks_only.requests.is_empty() && tasks_only.tasks.is_empty());
        println!(
            "lt proof: {} requests, {} tasks",
            board.requests.len(),
            board.tasks.len()
        );
    }
}
