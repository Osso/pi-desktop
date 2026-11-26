//! The `pi --mode rpc` child process: JSON lines on stdin/stdout.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};

use anyhow::{Context as _, Result};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use serde_json::Value;

/// One stdout line from pi, or the reason the stream ended.
pub enum Incoming {
    Event(Value),
    Malformed { line: String, error: String },
    Closed(String),
}

pub struct Pi {
    child: Child,
    stdin: ChildStdin,
}

impl Pi {
    /// Start `pi --mode rpc` with extra CLI `args` (e.g. `--continue`).
    /// `PI_DESKTOP_PI` names another pi executable, e.g. `pi-dev`.
    pub fn spawn(args: &[String]) -> Result<(Self, UnboundedReceiver<Incoming>)> {
        let program = std::env::var("PI_DESKTOP_PI").unwrap_or_else(|_| "pi".to_owned());
        let mut child = Command::new(&program)
            .args(["--mode", "rpc"])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("start `{program} --mode rpc`"))?;
        let stdin = child.stdin.take().context("pi stdin")?;
        let stdout = child.stdout.take().context("pi stdout")?;
        let stderr = child.stderr.take().context("pi stderr")?;
        let stderr_tail = std::thread::Builder::new()
            .name("pi-stderr".into())
            .spawn(move || forward_stderr(stderr, &mut std::io::stderr()))
            .context("spawn the pi stderr thread")?;
        let (tx, rx) = unbounded();
        std::thread::Builder::new()
            .name("pi-stdout".into())
            .spawn(move || {
                let reason = read_lines(BufReader::new(stdout), &tx);
                // Why pi stopped is on its stderr (e.g. the session is open elsewhere).
                let tail = stderr_tail.join().unwrap_or_else(|_| {
                    log::warn!("the pi stderr thread panicked");
                    VecDeque::new()
                });
                let reason = if tail.is_empty() {
                    reason
                } else {
                    format!("{reason}:\n{}", Vec::from(tail).join("\n"))
                };
                // The view may be gone already.
                let _ = tx.unbounded_send(Incoming::Closed(reason));
            })
            .context("spawn the pi reader thread")?;
        Ok((Self { child, stdin }, rx))
    }

    pub fn send(&mut self, command: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(command)?;
        line.push(b'\n');
        self.stdin.write_all(&line).context("write to pi stdin")?;
        self.stdin.flush().context("flush pi stdin")
    }
}

impl Drop for Pi {
    fn drop(&mut self) {
        if let Err(err) = self.child.kill() {
            log::warn!("kill pi: {err}");
        }
        if let Err(err) = self.child.wait() {
            log::warn!("wait for pi: {err}");
        }
    }
}

/// Lines of pi's stderr kept for the exit notice.
const STDERR_TAIL_LINES: usize = 5;

/// Copy pi's stderr to ours and return its last lines once pi closes it.
fn forward_stderr(stderr: impl Read, out: &mut impl Write) -> VecDeque<String> {
    let mut tail = VecDeque::with_capacity(STDERR_TAIL_LINES);
    for line in BufReader::new(stderr).lines() {
        let line = match line {
            Ok(line) => line,
            Err(err) => format!("read pi stderr: {err}"),
        };
        if let Err(err) = writeln!(out, "{line}") {
            log::warn!("forward pi stderr: {err}");
        }
        if tail.len() == STDERR_TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(line);
    }
    tail
}

/// Split on LF only: pi's JSON strings may contain U+2028/U+2029.
/// Returns why the stream ended.
fn read_lines(mut reader: impl BufRead, tx: &UnboundedSender<Incoming>) -> String {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => return "pi exited".to_owned(),
            Ok(_) => {}
            Err(err) => return format!("read pi stdout: {err}"),
        }
        let incoming = decode_line(&buf);
        if let Some(incoming) = incoming
            && tx.unbounded_send(incoming).is_err()
        {
            return "the view closed".to_owned();
        }
    }
}

fn decode_line(raw: &[u8]) -> Option<Incoming> {
    let line = raw.strip_suffix(b"\n").unwrap_or(raw);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.is_empty() {
        return None;
    }
    Some(match serde_json::from_slice(line) {
        Ok(value) => Incoming::Event(value),
        Err(err) => Incoming::Malformed {
            line: String::from_utf8_lossy(line).into_owned(),
            error: err.to_string(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt as _;

    #[test]
    fn reader_splits_on_lf_only_and_reports_close() {
        let input =
            "{\"type\":\"a\",\"t\":\"x\u{2028}y\"}\r\n\nnot json\n{\"type\":\"b\"}".as_bytes();
        let (tx, rx) = unbounded();
        assert_eq!(read_lines(input, &tx), "pi exited");
        drop(tx);
        let items: Vec<Incoming> = futures::executor::block_on(rx.collect());
        assert_eq!(items.len(), 3);
        assert!(matches!(&items[0], Incoming::Event(v) if v["t"] == "x\u{2028}y"));
        assert!(matches!(&items[1], Incoming::Malformed { line, .. } if line == "not json"));
        assert!(matches!(&items[2], Incoming::Event(v) if v["type"] == "b"));
    }

    #[test]
    fn stderr_is_forwarded_and_its_last_lines_kept() {
        let input = (1..=7).map(|n| format!("line {n}\n")).collect::<String>();
        let mut forwarded = Vec::new();
        let tail = forward_stderr(input.as_bytes(), &mut forwarded);
        assert_eq!(String::from_utf8(forwarded).unwrap(), input);
        assert_eq!(
            Vec::from(tail),
            ["line 3", "line 4", "line 5", "line 6", "line 7"]
        );
    }
}
