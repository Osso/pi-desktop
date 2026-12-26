//! Verify the local Pi daemon independently of the remote hub connection.
use std::ffi::OsString;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail, ensure};
use serde_json::Value;

#[cfg(target_os = "linux")]
const SERVICE_SCRIPT: &str = include_str!("../scripts/ensure-pi-server-linux.sh");
#[cfg(target_os = "macos")]
const SERVICE_SCRIPT: &str = include_str!("../scripts/ensure-pi-server-macos.sh");
const HELLO: &[u8] = b"{\"id\":\"desktop-startup\",\"type\":\"hello\",\"version\":1}\n";

pub fn ensure_running() -> Result<()> {
    let (runtime_dir, socket) = server_paths()?;
    ensure_at(&socket, || run_service_helper(&runtime_dir))
        .with_context(|| format!("local Pi server at {}", socket.display()))
}

/// Check the socket only. Never start a server the user or Maintenance stopped.
pub fn probe() -> Result<()> {
    let (_, socket) = server_paths()?;
    probe_at(&socket).with_context(|| format!("local Pi server at {}", socket.display()))
}

fn probe_at(socket: &Path) -> Result<()> {
    ensure!(answers_hello(socket)?, "the server is not running");
    Ok(())
}

fn server_paths() -> Result<(PathBuf, PathBuf)> {
    let runtime_dir = runtime_dir()?;
    ensure!(
        runtime_dir.is_absolute(),
        "Pi runtime directory must be absolute: {}",
        runtime_dir.display()
    );
    let socket = runtime_dir.join("pi/server.sock");
    Ok((runtime_dir, socket))
}

fn configured_runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(target_os = "linux")]
fn runtime_dir() -> Result<PathBuf> {
    if let Some(path) = configured_runtime_dir() {
        return Ok(path);
    }
    let uid = command_text(Command::new("id").arg("-u"))?.parse::<u32>()?;
    Ok(PathBuf::from(format!("/run/user/{uid}")))
}

#[cfg(target_os = "macos")]
fn runtime_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    let plist = PathBuf::from(home).join("Library/LaunchAgents/works.earendil.pi-server.plist");
    if plist.try_exists()? {
        let json = command_text(
            Command::new("/usr/bin/plutil")
                .args(["-convert", "json", "-o", "-"])
                .arg(&plist),
        )?;
        let config: Value =
            serde_json::from_str(&json).context("read Pi launch agent environment")?;
        if let Some(dir) = config["EnvironmentVariables"]["XDG_RUNTIME_DIR"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            return Ok(PathBuf::from(dir));
        }
    }
    if let Some(dir) = configured_runtime_dir() {
        return Ok(dir);
    }
    Ok(PathBuf::from(command_text(
        Command::new("/usr/bin/getconf").arg("DARWIN_USER_TEMP_DIR"),
    )?))
}

fn command_text(cmd: &mut Command) -> Result<String> {
    let output = cmd.output().with_context(|| format!("run {cmd:?}"))?;
    ensure!(
        output.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8(output.stdout)?.trim_end().to_owned())
}

fn run_service_helper(runtime: &Path) -> Result<()> {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", SERVICE_SCRIPT, "pi-desktop"])
        .env("XDG_RUNTIME_DIR", runtime)
        .stdin(Stdio::null());
    // Finder does not inherit the user's shell PATH. The helper also passes this
    // search path to a newly created LaunchAgent for its SSH hub connection.
    let mut paths: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .collect();
    for bin in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        if !paths.iter().any(|p| p == Path::new(bin)) {
            paths.push(PathBuf::from(bin));
        }
    }
    let path: OsString = std::env::join_paths(paths)?;
    let output = command
        .env("PATH", path)
        .output()
        .context("run local Pi service helper")?;
    ensure!(
        output.status.success(),
        "service helper exited {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

fn ensure_at(socket: &Path, service_helper: impl FnOnce() -> Result<()>) -> Result<()> {
    if answers_hello(socket)? {
        return Ok(());
    }
    service_helper()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut delay = Duration::from_millis(50);
    while !answers_hello(socket)? {
        if Instant::now() >= deadline {
            bail!("the Pi server socket did not become ready within 10s");
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(Duration::from_millis(500));
    }
    Ok(())
}

/// Only missing or refused sockets require the platform service helper.
fn answers_hello(socket: &Path) -> Result<bool> {
    let mut stream = match UnixStream::connect(socket) {
        Ok(stream) => stream,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            return Ok(false);
        }
        Err(e) => return Err(e.into()),
    };
    let timeout = Some(Duration::from_secs(3));
    stream.set_write_timeout(timeout)?;
    stream.set_read_timeout(timeout)?;
    stream.write_all(HELLO).context("send Pi hello")?;
    let mut line = String::new();
    BufReader::new(stream)
        .take(64 * 1024)
        .read_line(&mut line)
        .context("read Pi hello")?;
    let reply: Value = serde_json::from_str(&line).context("invalid Pi hello response")?;
    ensure!(
        reply["id"] == "desktop-startup"
            && reply["success"] == true
            && reply["data"]["version"] == 1,
        "socket did not answer with a successful Pi protocol v1 hello"
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::thread::{self, JoinHandle};

    fn serve(listener: UnixListener, success: bool) -> JoinHandle<()> {
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            BufReader::new(&stream).read_line(&mut request).unwrap();
            let msg: Value = serde_json::from_str(&request).unwrap();
            assert_eq!(msg["type"], "hello");
            writeln!(stream, "{}", serde_json::json!({"type":"response","id":msg["id"],"success":success,"data":{"version":1}})).unwrap();
        })
    }

    #[test]
    fn a_listening_server_is_probed_without_starting_or_restarting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.sock");
        for success in [true, false] {
            let server = serve(UnixListener::bind(&path).unwrap(), success);
            let result = ensure_at(&path, || panic!("must leave existing socket alone"));
            assert_eq!(result.is_ok(), success);
            server.join().unwrap();
            std::fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn a_probe_follows_a_server_that_stops_and_starts_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.sock");
        assert!(probe_at(&path).is_err());
        for _ in 0..2 {
            let server = serve(UnixListener::bind(&path).unwrap(), true);
            probe_at(&path).unwrap();
            server.join().unwrap();
            // The stopped server leaves its socket file: connections are refused.
            assert!(probe_at(&path).is_err());
            std::fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn startup_waits_for_a_new_server_to_answer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.sock");
        let mut server = None;
        ensure_at(&path, || {
            let socket = path.clone();
            server = Some(thread::spawn(move || {
                thread::sleep(Duration::from_millis(70));
                serve(UnixListener::bind(socket).unwrap(), true)
                    .join()
                    .unwrap();
            }));
            Ok(())
        })
        .unwrap();
        server.unwrap().join().unwrap();
    }
}
