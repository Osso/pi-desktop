//! The connection to the hub's `pi server`: a child process (`pi server
//! --stdio` on the hub, `ssh -T -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3 <hub> ~/.local/bin/pi server --stdio`
//! elsewhere) whose stdin/stdout carry the protocol's JSON lines. Dropping
//! the handle ends only the transport; the servers keep their sessions
//! running.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};

use anyhow::{Context as _, Result};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use serde_json::Value;

/// One stdout line from the server, or the reason the stream ended.
pub enum Incoming {
    Event(Value),
    Malformed { line: String, error: String },
    Closed(String),
}

pub struct HostConnection {
    child: Child,
    /// Lines for the thread that writes the child's stdin: a stalled ssh
    /// stops reading, and the window must not wait for it.
    lines: std::sync::mpsc::Sender<Vec<u8>>,
}

impl HostConnection {
    /// Start `argv`; `name` labels its stderr lines.
    pub fn spawn(name: &str, argv: &[String]) -> Result<(Self, UnboundedReceiver<Incoming>)> {
        let (program, args) = argv.split_first().context("empty hub command")?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("start `{}`", argv.join(" ")))?;
        let stdin = child.stdin.take().context("server stdin")?;
        let stdout = child.stdout.take().context("server stdout")?;
        let stderr = child.stderr.take().context("server stderr")?;
        let prefix = format!("[{name}] ");
        let stderr_tail = std::thread::Builder::new()
            .name(format!("{name}-stderr"))
            .spawn(move || forward_stderr(stderr, &prefix, &mut std::io::stderr()))
            .context("spawn the server stderr thread")?;
        let (lines, queued) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name(format!("{name}-stdin"))
            .spawn(move || {
                // The reader reports the end of the connection with its cause.
                if let Err(err) = write_lines(stdin, &queued) {
                    log::warn!("{err:#}");
                }
            })
            .context("spawn the server writer thread")?;
        let (tx, rx) = unbounded();
        std::thread::Builder::new()
            .name(format!("{name}-stdout"))
            .spawn(move || {
                let reason = read_lines(BufReader::new(stdout), &tx);
                // Why the connection ended is on its stderr (e.g. ssh: host unreachable).
                let tail = stderr_tail.join().unwrap_or_else(|_| {
                    log::warn!("the server stderr thread panicked");
                    VecDeque::new()
                });
                let reason = close_reason_with_stderr(reason, tail);
                // The view may be gone already.
                let _ = tx.unbounded_send(Incoming::Closed(reason));
            })
            .context("spawn the server reader thread")?;
        Ok((Self { child, lines }, rx))
    }

    pub fn send(&mut self, command: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(command)?;
        line.push(b'\n');
        (self.lines.send(line)).map_err(|_| anyhow::anyhow!("the server connection has ended"))
    }
}

/// Write queued lines until the connection is dropped.
fn write_lines(mut stdin: ChildStdin, lines: &std::sync::mpsc::Receiver<Vec<u8>>) -> Result<()> {
    for line in lines {
        stdin.write_all(&line).context("write to the server")?;
        stdin.flush().context("flush the server stdin")?;
    }
    Ok(())
}

impl Drop for HostConnection {
    fn drop(&mut self) {
        if let Err(err) = self.child.kill() {
            log::warn!("end the server connection: {err}");
        }
        if let Err(err) = self.child.wait() {
            log::warn!("wait for the server connection: {err}");
        }
    }
}

fn close_reason_with_stderr(mut reason: String, tail: VecDeque<String>) -> String {
    if !tail.is_empty() {
        reason.push(':');
        for line in tail {
            reason.push('\n');
            reason.push_str(&line);
        }
    }
    reason
}

/// Lines of the connection's stderr kept for the offline reason.
const STDERR_TAIL_LINES: usize = 5;

/// Copy stderr to ours with `prefix` and return its last lines once it closes.
fn forward_stderr(stderr: impl Read, prefix: &str, out: &mut impl Write) -> VecDeque<String> {
    let mut tail = VecDeque::with_capacity(STDERR_TAIL_LINES);
    let mut reader = BufReader::new(stderr);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let result = reader.read_until(b'\n', &mut buf);
        if !buf.is_empty() {
            let line = buf
                .strip_suffix(b"\r\n")
                .or_else(|| buf.strip_suffix(b"\n"))
                .unwrap_or(&buf);
            forward_stderr_line(
                String::from_utf8_lossy(line).into_owned(),
                prefix,
                out,
                &mut tail,
            );
        }
        match result {
            Ok(0) => break,
            Ok(_) => continue,
            Err(err) => {
                forward_stderr_line(format!("read stderr: {err}"), prefix, out, &mut tail);
                break;
            }
        }
    }
    tail
}

fn forward_stderr_line(
    line: String,
    prefix: &str,
    out: &mut impl Write,
    tail: &mut VecDeque<String>,
) {
    if let Err(err) = writeln!(out, "{prefix}{line}") {
        log::warn!("forward server stderr: {err}");
    }
    if tail.len() == STDERR_TAIL_LINES {
        tail.pop_front();
    }
    tail.push_back(line);
}

// Reuse large buffers across consecutive snapshots, not across idle traffic.
const LARGE_HUB_FRAME: usize = 1024 * 1024;

/// Split on LF only: pi's JSON strings may contain U+2028/U+2029.
/// Returns why the stream ended.
fn read_lines(mut reader: impl BufRead, tx: &UnboundedSender<Incoming>) -> String {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => return "the connection closed".to_owned(),
            Ok(_) => {}
            Err(err) => return format!("read the server stdout: {err}"),
        }
        let incoming = decode_line(&buf);
        if buf.capacity() > LARGE_HUB_FRAME && buf.len() < LARGE_HUB_FRAME {
            buf = Vec::new();
        }
        if let Some(incoming) = incoming
            && tx.unbounded_send(incoming).is_err()
        {
            return "the view closed".to_owned();
        }
    }
}

pub(crate) fn decode_line(raw: &[u8]) -> Option<Incoming> {
    let line = raw.strip_suffix(b"\n").unwrap_or(raw);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.is_empty() {
        return None;
    }
    Some(match crate::tree_wire::decode_frame(line) {
        Ok(value) => Incoming::Event(value),
        Err(err) => Incoming::Malformed {
            line: String::from_utf8_lossy(line).into_owned(),
            error: err.to_string(),
        },
    })
}

#[cfg(test)]
mod tests;
