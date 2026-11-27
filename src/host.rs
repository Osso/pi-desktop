//! The connection to one machine's `pi server`: a child process (`pi server
//! --stdio` here, `ssh -T <host> pi server --stdio` elsewhere) whose
//! stdin/stdout carry the protocol's JSON lines. Dropping the handle ends
//! only the transport; the server keeps its sessions running.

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
    stdin: ChildStdin,
}

impl HostConnection {
    /// Start `argv`; `name` labels its stderr lines.
    pub fn spawn(name: &str, argv: &[String]) -> Result<(Self, UnboundedReceiver<Incoming>)> {
        let (program, args) = argv.split_first().context("empty machine command")?;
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
                let reason = if tail.is_empty() {
                    reason
                } else {
                    format!("{reason}:\n{}", Vec::from(tail).join("\n"))
                };
                // The view may be gone already.
                let _ = tx.unbounded_send(Incoming::Closed(reason));
            })
            .context("spawn the server reader thread")?;
        Ok((Self { child, stdin }, rx))
    }

    pub fn send(&mut self, command: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(command)?;
        line.push(b'\n');
        self.stdin.write_all(&line).context("write to the server")?;
        self.stdin.flush().context("flush the server stdin")
    }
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

/// Lines of the connection's stderr kept for the offline reason.
const STDERR_TAIL_LINES: usize = 5;

/// Copy stderr to ours with `prefix` and return its last lines once it closes.
fn forward_stderr(stderr: impl Read, prefix: &str, out: &mut impl Write) -> VecDeque<String> {
    let mut tail = VecDeque::with_capacity(STDERR_TAIL_LINES);
    for line in BufReader::new(stderr).lines() {
        let line = match line {
            Ok(line) => line,
            Err(err) => format!("read stderr: {err}"),
        };
        if let Err(err) = writeln!(out, "{prefix}{line}") {
            log::warn!("forward server stderr: {err}");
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
            Ok(0) => return "the connection closed".to_owned(),
            Ok(_) => {}
            Err(err) => return format!("read the server stdout: {err}"),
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
        assert_eq!(read_lines(input, &tx), "the connection closed");
        drop(tx);
        let items: Vec<Incoming> = futures::executor::block_on(rx.collect());
        assert_eq!(items.len(), 3);
        assert!(matches!(&items[0], Incoming::Event(v) if v["t"] == "x\u{2028}y"));
        assert!(matches!(&items[1], Incoming::Malformed { line, .. } if line == "not json"));
        assert!(matches!(&items[2], Incoming::Event(v) if v["type"] == "b"));
    }

    #[test]
    fn an_immediate_remote_command_failure_is_retained_as_the_machine_offline_reason() {
        let argv = vec![
            "python3".into(),
            "-c".into(),
            "import sys; print('bash: /nonexistent/pi: No such file or directory', file=sys.stderr); sys.exit(127)".into(),
        ];
        let (conn, mut lines) = HostConnection::spawn("broken-machine", &argv).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let reason = loop {
            assert!(Instant::now() < deadline, "connection did not close");
            match lines.try_recv() {
                Ok(Incoming::Closed(reason)) => break reason,
                Ok(Incoming::Event(_)) | Ok(Incoming::Malformed { .. }) => {
                    panic!("unexpected protocol data from failed command")
                }
                Err(TryRecvError::Closed) => panic!("connection closed without a reason"),
                Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        let mut host = crate::server::Host::new(Machine {
            name: "broken-machine".into(),
            argv,
            local: false,
        });
        host.disconnected(reason.clone());
        assert_eq!(host.status, Status::Offline(reason.clone()));
        assert!(reason.contains("No such file or directory"));
        drop(conn);
    }

    #[test]
    fn stderr_is_forwarded_and_its_last_lines_kept() {
        let input = (1..=7).map(|n| format!("line {n}\n")).collect::<String>();
        let mut forwarded = Vec::new();
        let tail = forward_stderr(input.as_bytes(), "[aso] ", &mut forwarded);
        let prefixed = (1..=7)
            .map(|n| format!("[aso] line {n}\n"))
            .collect::<String>();
        assert_eq!(String::from_utf8(forwarded).unwrap(), prefixed);
        assert_eq!(
            Vec::from(tail),
            ["line 3", "line 4", "line 5", "line 6", "line 7"]
        );
    }

    use crate::server::{Event, Hosts, Machine, Status};
    use futures::channel::mpsc::TryRecvError;
    use serde_json::json;
    use std::time::{Duration, Instant};

    /// A fake `pi server --stdio` (tests/fixtures/fake_pi_server.py) behind a
    /// real connection.
    struct Fake {
        hosts: Hosts,
        conn: HostConnection,
        lines: UnboundedReceiver<Incoming>,
        _state: tempfile_path::TempFile,
    }

    mod tempfile_path {
        /// A file removed on drop.
        pub struct TempFile(pub std::path::PathBuf);
        impl Drop for TempFile {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
    }

    impl Fake {
        fn start(host_id: &str, state: serde_json::Value) -> Self {
            let path = std::env::temp_dir().join(format!(
                "pi-desktop-fake-{}-{host_id}.json",
                std::process::id()
            ));
            std::fs::write(&path, state.to_string()).unwrap();
            let script = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/fake_pi_server.py"
            );
            let argv: Vec<String> = [
                "env".to_owned(),
                format!("FAKE_PI_HOST_ID={host_id}"),
                format!("FAKE_PI_STATE={}", path.display()),
                "python3".to_owned(),
                script.to_owned(),
                "server".to_owned(),
                "--stdio".to_owned(),
            ]
            .into();
            let (conn, lines) = HostConnection::spawn(host_id, &argv).unwrap();
            let mut hosts = Hosts::new(vec![Machine {
                name: host_id.to_owned(),
                argv,
                local: false,
            }]);
            hosts.list[0].connected();
            let mut fake = Self {
                hosts,
                conn,
                lines,
                _state: tempfile_path::TempFile(path),
            };
            // Both snapshots are in: the fixtures have sessions and questions.
            fake.until(|hosts, _| {
                let host = &hosts.list[0];
                host.is_online() && !host.sessions.is_empty() && !host.questions.is_empty()
            });
            fake
        }

        /// Write queued commands and apply lines until `done`; the events seen.
        fn until(&mut self, done: impl Fn(&Hosts, &[Event]) -> bool) -> Vec<Event> {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut events = Vec::new();
            loop {
                for command in self.hosts.list[0].take_outbox() {
                    self.conn.send(&command).unwrap();
                }
                if done(&self.hosts, &events) {
                    return events;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out; events so far: {events:?}"
                );
                match self.lines.try_recv() {
                    Ok(Incoming::Event(message)) => {
                        events.extend(self.hosts.receive(0, message));
                    }
                    Ok(Incoming::Malformed { line, error }) => panic!("{error}: {line}"),
                    Ok(Incoming::Closed(reason)) => panic!("closed: {reason}"),
                    Err(TryRecvError::Closed) => panic!("stream ended"),
                    Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        }
    }

    fn rpc_events(events: &[Event]) -> Vec<&serde_json::Value> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Rpc(v) => Some(v),
                _ => None,
            })
            .collect()
    }

    fn has_rpc(events: &[Event], kind: &str) -> bool {
        rpc_events(events)
            .iter()
            .any(|e| e["type"] == kind || e["command"] == kind)
    }

    fn state() -> serde_json::Value {
        let session = |id: &str, owner: &str, attachment: &str, runtime: Option<&str>| {
            json!({"sessionId": id, "name": id, "cwd": "/work/app", "status": "running", "owner": owner,
                "attachment": attachment, "runtimeInstanceId": runtime, "lastActiveAt": "2026-11-26T10:00:00.000Z"})
        };
        let question = |id: &str, review: &str| {
            json!({"questionId": id, "sessionId": "live", "originSessionId": "live", "agentId": null,
                "toolCallId": "t", "blocking": true, "createdAt": "2026-11-26T10:00:00.000Z", "state": "pending",
                "review": review, "answerable": true,
                "questions": [{"question": "Ship it?", "options": [{"label": "Yes"}, {"label": "No"}]}]})
        };
        json!({
            "sessions": [
                session("live", "server", "rpc", Some("rt-1")),
                session("ended", "server", "none", None),
                session("tui", "external", "terminal", None),
            ],
            "questions": [question("q-user", "none"), question("q-parent", "parent")],
            "messages": {"live": [{"role": "user", "content": [{"type": "text", "text": "earlier"}]}]},
        })
    }

    #[test]
    fn a_session_round_trip_through_a_fake_pi_server() {
        let mut fake = Fake::start("test-host", state());
        assert_eq!(fake.hosts.list[0].host_id.as_deref(), Some("test-host"));
        let inbox: Vec<_> = fake
            .hosts
            .inbox()
            .into_iter()
            .map(|i| i.question_id)
            .collect();
        assert_eq!(inbox, ["q-user"], "parent-reviewed questions stay out");

        fake.hosts.list[0].attach("live").unwrap();
        fake.until(|_, events| events.iter().any(|e| matches!(e, Event::Attached { .. })));

        fake.hosts.list[0]
            .session_rpc(json!({"type": "get_messages"}))
            .unwrap();
        let events = fake.until(|_, events| has_rpc(events, "get_messages"));
        assert_eq!(
            rpc_events(&events)[0]["data"]["messages"][0]["content"][0]["text"],
            "earlier"
        );

        fake.hosts.list[0]
            .session_rpc(json!({"type": "new_session"}))
            .unwrap();
        let events = fake.until(|_, events| has_rpc(events, "new_session"));
        let refused = rpc_events(&events)[0];
        assert_eq!(refused["success"], false);
        assert!(
            refused["error"]
                .as_str()
                .unwrap()
                .ends_with("(identity_change)")
        );

        fake.hosts.list[0]
            .session_rpc(
                json!({"type": "prompt", "message": "hello", "streamingBehavior": "steer"}),
            )
            .unwrap();
        let events = fake.until(|_, events| has_rpc(events, "agent_settled"));
        let kinds: Vec<_> = rpc_events(&events)
            .iter()
            .map(|e| e["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            kinds,
            [
                "response",
                "agent_start",
                "message_start",
                "message_end",
                "message_start",
                "message_end",
                "agent_end",
                "agent_settled"
            ]
        );
        assert_eq!(
            rpc_events(&events)[5]["message"]["content"][0]["text"],
            "Echo from test-host: hello"
        );

        let mut answers = serde_json::Map::new();
        answers.insert("Ship it?".into(), json!("Yes"));
        fake.hosts.list[0].answer("q-user", answers).unwrap();
        let events =
            fake.until(|_, events| events.iter().any(|e| matches!(e, Event::Answered { .. })));
        assert!(events.contains(&Event::Answered {
            question_id: "q-user".into(),
            delivery: "delivered".into()
        }));
        assert!(fake.hosts.inbox().is_empty());

        fake.hosts.list[0]
            .start_session("/work/app", Some("ended"))
            .unwrap();
        let events =
            fake.until(|_, events| events.iter().any(|e| matches!(e, Event::Started { .. })));
        assert!(events.contains(&Event::Started {
            session_id: "ended".into()
        }));
        assert!(fake.hosts.list[0].session("ended").unwrap().is_live());

        fake.hosts.list[0].stop_session("live").unwrap();
        let events = fake.until(|_, events| {
            events
                .iter()
                .any(|e| matches!(e, Event::AttachmentEnded { .. }))
        });
        assert!(events.contains(&Event::AttachmentEnded {
            session_id: "live".into()
        }));
        assert!(fake.hosts.list[0].attachment().is_none());

        fake.hosts.list[0].attach("tui").unwrap();
        let events = fake.until(|_, events| events.iter().any(|e| matches!(e, Event::Failed(_))));
        let refused = events
            .iter()
            .any(|e| matches!(e, Event::Failed(text) if text.contains("not_attachable")));
        assert!(refused, "{events:?}");
        assert!(fake.hosts.list[0].attachment().is_none());
    }

    #[test]
    fn a_dropped_connection_reports_closed_and_keeps_the_last_known_sessions() {
        let mut fake = Fake::start("gone", state());
        drop(fake.conn);
        let reason = loop {
            match futures::executor::block_on(fake.lines.next()) {
                Some(Incoming::Closed(reason)) => break reason,
                Some(_) => {}
                None => panic!("no close"),
            }
        };
        fake.hosts.list[0].disconnected(reason);
        assert!(matches!(fake.hosts.list[0].status, Status::Offline(_)));
        assert_eq!(fake.hosts.list[0].sessions.len(), 3);
        assert_eq!(fake.hosts.inbox().len(), 1);
    }
}
