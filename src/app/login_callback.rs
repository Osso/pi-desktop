//! The localhost OAuth redirect listener for one login attempt.
//!
//! The browser runs on this computer, so it redirects to this listener even
//! when the pi server that owns the login is remote. A thread accepts on a
//! nonblocking socket and polls the stop flag, so dropping the panel's
//! `LoginCallback` closes the port within one poll interval.

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const CALLBACK_POLL: Duration = Duration::from_millis(50);
const CALLBACK_READ_TIMEOUT: Duration = Duration::from_secs(5);
const CALLBACK_MAX_REQUEST: usize = 64 * 1024;
const CALLBACK_PAGE: &str =
    "<p>Login complete. You can close this tab and return to pi-desktop.</p>";

/// The local OAuth redirect listener for one login attempt.
pub(super) struct LoginCallback {
    pub(super) stop: Arc<AtomicBool>,
    pub(super) result: Arc<Mutex<Option<String>>>,
}

/// A localhost `redirect_uri` parsed from an authorization URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CallbackTarget {
    pub(super) port: u16,
    pub(super) path: String,
}

impl LoginCallback {
    pub(super) fn listen(target: &CallbackTarget) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", target.port))
            .map_err(|error| listen_error(target.port, &error))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| listen_error(target.port, &error))?;
        let stop = Arc::new(AtomicBool::new(false));
        let result = Arc::new(Mutex::new(None));
        let thread_stop = stop.clone();
        let thread_result = result.clone();
        let path = target.path.clone();
        let port = target.port;
        std::thread::spawn(move || {
            serve_callback(listener, &path, port, &thread_stop, &thread_result)
        });
        Ok(Self { stop, result })
    }

    pub(super) fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for LoginCallback {
    fn drop(&mut self) {
        self.stop();
    }
}

fn listen_error(port: u16, error: &std::io::Error) -> String {
    format!("Could not listen on localhost:{port}: {error}")
}

fn serve_callback(
    listener: TcpListener,
    path: &str,
    port: u16,
    stop: &AtomicBool,
    result: &Mutex<Option<String>>,
) {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                if handle_callback(stream, path, port, result) {
                    return;
                }
            }
            Err(_) => std::thread::sleep(CALLBACK_POLL),
        }
    }
}

/// Handle one connection. True when it carried the login callback.
fn handle_callback(
    mut stream: TcpStream,
    path: &str,
    port: u16,
    result: &Mutex<Option<String>>,
) -> bool {
    let _ = stream.set_read_timeout(Some(CALLBACK_READ_TIMEOUT));
    let Some(request) = read_request_line(&mut stream) else {
        reply(&mut stream, 400, "Bad request");
        return false;
    };
    let Some(url) = callback_url(&request, path, port) else {
        reply(&mut stream, 400, "Bad request");
        return false;
    };
    if let Ok(mut slot) = result.lock() {
        *slot = Some(url);
    }
    reply(&mut stream, 200, CALLBACK_PAGE);
    true
}

fn read_request_line(stream: &mut TcpStream) -> Option<String> {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                bytes.extend_from_slice(&chunk[..read]);
                if bytes.windows(2).any(|pair| pair == b"\r\n")
                    || bytes.len() >= CALLBACK_MAX_REQUEST
                {
                    break;
                }
            }
            Err(_) => return None,
        }
    }
    String::from_utf8_lossy(&bytes)
        .lines()
        .next()
        .map(str::to_owned)
}

/// The full callback URL when `request` targets `path` with `code` and `state`.
/// The request line itself carries no authority, so the port comes from the
/// target the listener was bound for.
fn callback_url(request: &str, path: &str, port: u16) -> Option<String> {
    let target = request.split_whitespace().nth(1)?;
    let (request_path, query) = target.split_once('?')?;
    if request_path != path {
        return None;
    }
    let params = query_params(query);
    params.get("code")?;
    params.get("state")?;
    Some(format!("http://localhost:{port}{target}"))
}

fn reply(stream: &mut TcpStream, status: u16, body: &str) {
    let reason = if status == 200 { "OK" } else { "Bad Request" };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

/// Extract the redirect target from an authorization URL's `redirect_uri`.
/// Only an `http` loopback URL with an explicit port qualifies.
pub(crate) fn callback_target(url: &str) -> Option<CallbackTarget> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let redirect = parsed
        .query_pairs()
        .find(|(key, _)| key == "redirect_uri")
        .map(|(_, value)| value.into_owned())?;
    let target = reqwest::Url::parse(&redirect).ok()?;
    if target.scheme() != "http" {
        return None;
    }
    match target.host_str() {
        Some("localhost" | "127.0.0.1") => {}
        _ => return None,
    }
    let port = target.port()?;
    let path = if target.path().is_empty() {
        "/".to_owned()
    } else {
        target.path().to_owned()
    };
    Some(CallbackTarget { port, path })
}

fn query_params(query: &str) -> std::collections::HashMap<String, String> {
    let mut params = std::collections::HashMap::new();
    for pair in query.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            params.insert(percent_decode(key), percent_decode(value));
        }
    }
    params
}

fn hex_byte(bytes: &[u8], index: usize) -> Option<u8> {
    let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
    u8::from_str_radix(hex, 16).ok()
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len()
                && let Some(byte) = hex_byte(bytes, index) =>
            {
                decoded.push(byte);
                index += 3;
            }
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}
