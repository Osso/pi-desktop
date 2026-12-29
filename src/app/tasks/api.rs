//! The shared task tracker's HTTP API, for one project's requests, tasks and
//! their pictures. Every call blocks: run it off the UI thread.
//!
//! Debug builds read `PI_DESKTOP_TASKS_URL`, a loopback `http` URL that
//! replaces the production server, so that tests never reach it.

use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, bail, ensure};
use reqwest::{
    Method, StatusCode, Url,
    blocking::{Client, Response},
    header,
};
use serde_json::Value;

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
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub description: String,
    pub status: String,
}

/// The requests and tasks of the project that `cwd` belongs to.
pub fn load(cwd: &str) -> Result<Board> {
    Api::from_env()?.load(cwd)
}

/// Replace the review of one request and return the stored request.
pub fn save(id: &str, fulfillment: &str, evidence: &str, task_ids: &[String]) -> Result<Request> {
    Api::from_env()?.save(id, fulfillment, evidence, task_ids)
}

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
        let mut client = Client::builder().timeout(Duration::from_secs(30));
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

    fn load(&self, cwd: &str) -> Result<Board> {
        let all = self.get_list("requests", &[], parse_request)?;
        let project = project_slug(all.iter().map(|r| r.project.as_str()), cwd)?;
        let tasks = self.get_list("tasks", &[("project", &project)], parse_item)?;
        let mut requests: Vec<_> = all.into_iter().filter(|r| r.project == project).collect();
        requests.sort_by_key(|r| !matches!(r.fulfillment.as_str(), "partial" | "missing"));
        Ok(Board {
            project,
            requests,
            tasks,
        })
    }

    fn save(
        &self,
        id: &str,
        fulfillment: &str,
        evidence: &str,
        task_ids: &[String],
    ) -> Result<Request> {
        let review = serde_json::json!({
            "fulfillment": fulfillment,
            "evidence": evidence,
            "task_ids": task_ids,
        });
        let path = format!("requests/{id}");
        let response = self.send(Method::PATCH, &path, &[], Some(&review))?;
        parse_request(&read_json(response)?)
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
            .map(|(id, mime)| {
                let path = format!("attachments/{id}");
                let response = self.send(Method::GET, &path, &[], None)?;
                let bytes = response.bytes().with_context(|| format!("read {path}"))?;
                Ok((bytes.to_vec(), mime))
            })
            .collect()
    }

    fn get_list<T>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        parse: impl Fn(&Value) -> Result<T>,
    ) -> Result<Vec<T>> {
        let response = self.send(Method::GET, path, query, None)?;
        read_json(response)?
            .as_array()
            .with_context(|| format!("{path} did not return a list"))?
            .iter()
            .map(parse)
            .collect()
    }

    /// Retry reads only. Repeating a save could overwrite another correction.
    fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Response> {
        let url = self.base.join(path)?;
        let what = format!("{method} /{path}");
        let mut attempt = 1;
        loop {
            let mut request = self
                .client
                .request(method.clone(), url.clone())
                .query(query)
                .bearer_auth(&self.token)
                .header("X-LT-Actor", "pi-desktop");
            if let Some(body) = body {
                request = request
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(serde_json::to_vec(body)?);
            }
            let result = request.send();
            let wait = match &result {
                _ if method != Method::GET || attempt == ATTEMPTS => None,
                Ok(response) => retry_wait(response, attempt),
                Err(err) => (err.is_connect() || err.is_timeout()).then(|| backoff(attempt)),
            };
            let Some(wait) = wait else {
                return check_status(result.with_context(|| what.clone())?, &what);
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

fn read_json(response: Response) -> Result<Value> {
    let bytes = response.bytes().context("read the tasks response")?;
    serde_json::from_slice(&bytes).context("parse the tasks response")
}

fn text(value: &Value, field: &str) -> Result<String> {
    value[field]
        .as_str()
        .map(str::to_owned)
        .with_context(|| format!("`{field}` is not a string"))
}

fn parse_request(value: &Value) -> Result<Request> {
    let task_ids = value["task_ids"]
        .as_array()
        .context("`task_ids` is not a list")?
        .iter()
        .map(|id| id.as_str().map(str::to_owned))
        .collect::<Option<_>>()
        .context("a task id is not a string")?;
    Ok(Request {
        id: text(value, "id")?,
        project: text(value, "project")?,
        title: text(value, "title")?,
        description: text(value, "description")?,
        fulfillment: text(value, "fulfillment")?,
        evidence: text(value, "evidence")?,
        task_ids,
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
        io::{Read as _, Write as _},
        net::{TcpListener, TcpStream},
        process::{Child, Command, Stdio},
    };

    use super::*;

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

    /// Answer one request per response, each on its own connection.
    fn serve(responses: &'static [&'static str]) -> Api {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]).unwrap();
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        Api::new(loopback_url(&url).unwrap(), "token").unwrap()
    }

    #[test]
    fn a_transient_failure_is_retried_and_a_refusal_is_reported() {
        let api = serve(&[
            "HTTP/1.1 503 Busy\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]",
            "HTTP/1.1 409 Conflict\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"error\":\"nope\"}",
        ]);
        assert_eq!(api.get_list("tasks", &[], parse_item).unwrap(), []);
        let err = api.get_list("tasks", &[], parse_item).unwrap_err();
        assert_eq!(err.to_string(), "GET /tasks: 409 Conflict: nope");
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
    fn a_local_lt_server_serves_loads_and_stores() {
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

        let request = &board.requests[0];
        let ids = vec!["lt-0ab7".to_owned()];
        let saved = save(&request.id, "fulfilled", "Checked here.", &ids).unwrap();
        let expected = Request {
            fulfillment: "fulfilled".into(),
            evidence: "Checked here.".into(),
            task_ids: ids,
            ..request.clone()
        };
        assert_eq!(saved, expected);
        let reloaded = load("/home/osso/osso-kernel/src").unwrap();
        assert!(reloaded.requests.contains(&expected));

        let err = save(&request.id, "fulfilled", "", &["lt-none".into()]).unwrap_err();
        assert!(err.to_string().starts_with("PATCH /requests/"), "{err}");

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
