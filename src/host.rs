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
    stdin: ChildStdin,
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
    fn reader_delivers_large_snapshots_and_interleaved_updates_in_order() {
        let text = "ledger\u{2028}".repeat(180_000);
        let snapshot = serde_json::json!({"messages":[{"content":text}]});
        let update = serde_json::json!({"type":"agent_settled"});
        let frames = [&snapshot, &snapshot, &update, &snapshot];
        let mut wire = Vec::new();
        for frame in frames {
            serde_json::to_writer(&mut wire, frame).unwrap();
            wire.push(b'\n');
        }
        let (tx, mut rx) = unbounded();
        read_lines(BufReader::new(wire.as_slice()), &tx);
        drop(tx);
        for expected in frames {
            assert!(matches!(rx.try_recv(), Ok(Incoming::Event(value)) if &value == expected));
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn an_immediate_remote_command_failure_is_retained_as_the_hub_offline_reason() {
        let argv = vec![
            "python3".into(),
            "-c".into(),
            r"import os, sys; os.write(2, b'connecting\nretry 1\nretry 2\nretry 3\nretry 4\ncannot open /demo/\xff.log\r\n'); sys.exit(127)".into(),
        ];
        let (conn, mut lines) = HostConnection::spawn("agent-server", &argv).unwrap();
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
        let mut hosts = Hosts::new("agent-server", "aso");
        hosts.connected(0);
        hosts.disconnected(0, reason.clone());
        assert_eq!(hosts.accounts[0].status, Status::Offline(reason.clone()));
        assert_eq!(
            reason,
            "the connection closed:\nretry 1\nretry 2\nretry 3\nretry 4\ncannot open /demo/�.log"
        );
        drop(conn);
    }

    #[test]
    fn stderr_read_error_preserves_the_partial_line_and_stops_forwarding() {
        struct BrokenPipe {
            failed: bool,
        }
        impl Read for BrokenPipe {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                assert!(!self.failed, "read again after a terminal error");
                self.failed = true;
                Err(std::io::Error::other("pipe failed"))
            }
        }
        let source = b"connected\r\nread failed at byte 9"
            .as_slice()
            .chain(BrokenPipe { failed: false });
        let mut forwarded = Vec::new();
        let tail = forward_stderr(source, "[hub] ", &mut forwarded);
        assert_eq!(
            Vec::from(tail),
            [
                "connected",
                "read failed at byte 9",
                "read stderr: pipe failed"
            ]
        );
        assert_eq!(
            forwarded,
            b"[hub] connected\n[hub] read failed at byte 9\n[hub] read stderr: pipe failed\n"
        );
    }

    #[test]
    fn stderr_forwards_lossy_text_and_an_unterminated_final_line() {
        let mut forwarded = Vec::new();
        let tail = forward_stderr(
            b"path: \xff.txt\r\nclosed".as_slice(),
            "[hub] ",
            &mut forwarded,
        );
        assert_eq!(Vec::from(tail), ["path: �.txt", "closed"]);
        assert_eq!(
            String::from_utf8(forwarded).unwrap(),
            "[hub] path: �.txt\n[hub] closed\n"
        );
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

    use crate::server::{Event, HostEvent, Hosts, Status};
    use futures::channel::mpsc::TryRecvError;
    use serde_json::json;
    use std::time::{Duration, Instant};

    /// The fake hub (tests/fixtures/fake_pi_server.py) behind a real
    /// connection.
    struct Fake {
        hosts: Hosts,
        conn: HostConnection,
        lines: UnboundedReceiver<Incoming>,
        _state: tempfile::NamedTempFile,
    }

    impl Fake {
        fn start(state: serde_json::Value) -> Self {
            let state_file = tempfile::NamedTempFile::new().unwrap();
            serde_json::to_writer(state_file.as_file(), &state).unwrap();
            let script = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/fake_pi_server.py"
            );
            let argv: Vec<String> = [
                "env".to_owned(),
                format!("FAKE_PI_STATE={}", state_file.path().display()),
                "python3".to_owned(),
                script.to_owned(),
                "server".to_owned(),
                "--stdio".to_owned(),
            ]
            .into();
            let (conn, lines) = HostConnection::spawn("agent-server", &argv).unwrap();
            let mut hosts = Hosts::new("agent-server", "aso");
            hosts.connected(0);
            let mut fake = Self {
                hosts,
                conn,
                lines,
                _state: state_file,
            };
            // All three snapshots are in: every machine has sessions and
            // the fixture's questions are listed.
            fake.until(|hosts, _| {
                hosts.list.len() == 3
                    && hosts.list.iter().all(|h| !h.sessions.is_empty())
                    && !hosts.inbox().is_empty()
            });
            fake
        }

        fn ix(&self, host_id: &str) -> usize {
            self.hosts
                .list
                .iter()
                .position(|h| h.host_id == host_id)
                .unwrap()
        }

        /// Write queued commands and apply lines until `done`; the events seen.
        fn until(&mut self, done: impl Fn(&Hosts, &[Event]) -> bool) -> Vec<Event> {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut events = Vec::new();
            loop {
                for command in self.hosts.take_outbox(0) {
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
                    Ok(Incoming::Event(message)) => events.extend(self.hosts.receive(0, message)),
                    Ok(Incoming::Malformed { line, error }) => panic!("{error}: {line}"),
                    Ok(Incoming::Closed(reason)) => panic!("closed: {reason}"),
                    Err(TryRecvError::Closed) => panic!("stream ended"),
                    Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        }

        /// Bring spoke `host_id`'s link up or down (a fake-only command).
        fn link(&mut self, host_id: &str, status: &str) {
            self.conn
                .send(&json!({"type": "fake_link", "id": "link", "hostId": host_id, "status": status}))
                .unwrap();
        }
    }

    fn rpc_events(events: &[Event]) -> Vec<(usize, &serde_json::Value)> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Host(ix, HostEvent::Rpc(v)) => Some((*ix, v)),
                _ => None,
            })
            .collect()
    }

    fn has_rpc(events: &[Event], kind: &str) -> bool {
        rpc_events(events)
            .iter()
            .any(|(_, e)| e["type"] == kind || e["command"] == kind)
    }

    fn has(events: &[Event], wanted: impl Fn(&HostEvent) -> bool) -> bool {
        events
            .iter()
            .any(|e| matches!(e, Event::Host(_, event) if wanted(event)))
    }

    /// One session as the hub lists it.
    fn fixture_session(id: &str, owner: &str, attachment: &str, runtime: Option<&str>) -> Value {
        json!({"sessionId": id, "name": id, "cwd": "/work/app", "status": "running", "owner": owner,
            "attachment": attachment, "runtimeInstanceId": runtime, "lastActiveAt": "2026-11-26T10:00:00.000Z"})
    }

    fn fixture_question(id: &str, review: &str) -> Value {
        let options = json!([{"label": "Yes"}, {"label": "No"}]);
        json!({"questionId": id, "sessionId": "live", "originSessionId": "live", "agentId": null,
            "toolCallId": "t", "blocking": true, "createdAt": "2026-11-26T10:00:00.000Z", "state": "pending",
            "review": review, "answerable": true,
            "questions": [{"question": "Ship it?", "options": options}]})
    }

    fn fixture_messages(text: &str) -> Value {
        json!({"live": [{"role": "user", "content": [{"type": "text", "text": text}]}]})
    }

    /// The hub agent-server and spokes aso and travel-laptop. Both spokes
    /// have a running session with the same id, "live".
    fn state() -> serde_json::Value {
        json!({
            "hub": "agent-server",
            "machines": {
                "agent-server": {
                    "sessions": [fixture_session("hub-session", "server", "rpc", Some("rt-h"))],
                    "questions": [fixture_question("q-user", "none")],
                },
                "aso": {
                    "sessions": [
                        fixture_session("live", "server", "rpc", Some("rt-1")),
                        fixture_session("ended", "server", "none", None),
                        fixture_session("tui", "external", "terminal", None),
                    ],
                    "questions": [fixture_question("q-user", "none"), fixture_question("q-parent", "parent")],
                    "messages": fixture_messages("earlier on aso"),
                },
                "travel-laptop": {
                    "sessions": [fixture_session("live", "server", "rpc", Some("rt-2"))],
                    "questions": [],
                    "messages": fixture_messages("earlier on the laptop"),
                },
            },
        })
    }

    #[test]
    fn a_session_round_trip_through_the_fake_hub_is_routed_by_host_id() {
        let mut fake = Fake::start(state());
        assert_eq!(
            fake.hosts.accounts[0].hub_host_id.as_deref(),
            Some("agent-server")
        );
        let ids: Vec<_> = fake.hosts.list.iter().map(|h| h.host_id.as_str()).collect();
        assert_eq!(ids, ["agent-server", "aso", "travel-laptop"]);
        let (aso, laptop) = (fake.ix("aso"), fake.ix("travel-laptop"));
        let inbox: Vec<_> = fake
            .hosts
            .inbox()
            .into_iter()
            .map(|i| (i.host_id, i.question_id))
            .collect();
        assert_eq!(
            inbox,
            [
                ("agent-server".into(), "q-user".into()),
                ("aso".into(), "q-user".into())
            ],
            "merged by (host, question); parent-reviewed questions stay out"
        );

        // The same session id on two spokes: each machine gets its own.
        fake.hosts.attach(laptop, "live").unwrap();
        fake.until(|_, events| has(events, |e| matches!(e, HostEvent::Attached { .. })));
        fake.hosts
            .session_rpc(laptop, json!({"type": "get_messages"}))
            .unwrap();
        let events = fake.until(|_, events| has_rpc(events, "get_messages"));
        let (host, response) = rpc_events(&events)[0];
        assert_eq!(host, laptop);
        assert_eq!(
            response["data"]["messages"][0]["content"][0]["text"],
            "earlier on the laptop"
        );

        fake.hosts.attach(aso, "live").unwrap();
        fake.until(|_, events| has(events, |e| matches!(e, HostEvent::Attached { .. })));
        fake.hosts
            .session_rpc(aso, json!({"type": "new_session"}))
            .unwrap();
        let events = fake.until(|_, events| has_rpc(events, "new_session"));
        let (_, refused) = rpc_events(&events)[0];
        assert_eq!(refused["success"], false);
        assert!(
            refused["error"]
                .as_str()
                .unwrap()
                .ends_with("(identity_change)")
        );

        assert_prompt_round_trip(&mut fake, aso);

        let mut answers = serde_json::Map::new();
        answers.insert("Ship it?".into(), json!("Yes"));
        fake.hosts.answer(aso, "q-user", answers).unwrap();
        let events =
            fake.until(|_, events| has(events, |e| matches!(e, HostEvent::Answered { .. })));
        assert!(events.contains(&Event::Host(
            aso,
            HostEvent::Answered {
                question_id: "q-user".into(),
                delivery: "delivered".into()
            }
        )));
        let inbox: Vec<_> = fake.hosts.inbox().into_iter().map(|i| i.host_id).collect();
        assert_eq!(
            inbox,
            ["agent-server"],
            "the hub's q-user is another question"
        );

        fake.hosts
            .start_session(aso, "/work/app", Some("ended"))
            .unwrap();
        let events =
            fake.until(|_, events| has(events, |e| matches!(e, HostEvent::Started { .. })));
        assert!(events.contains(&Event::Host(
            aso,
            HostEvent::Started {
                session_id: "ended".into(),
                text: None,
            }
        )));
        assert!(fake.hosts.list[aso].session("ended").unwrap().is_live());

        fake.hosts.stop_session(aso, "live").unwrap();
        let events =
            fake.until(|_, events| has(events, |e| matches!(e, HostEvent::AttachmentEnded { .. })));
        assert!(events.contains(&Event::Host(
            aso,
            HostEvent::AttachmentEnded {
                session_id: "live".into()
            }
        )));
        assert!(fake.hosts.list[aso].attachment().is_none());
        assert!(
            fake.hosts.list[laptop].session("live").unwrap().is_live(),
            "the laptop's session of the same id still runs"
        );

        fake.hosts.attach(aso, "tui").unwrap();
        let events = fake.until(|_, events| has(events, |e| matches!(e, HostEvent::Failed(_))));
        let refused = has(
            &events,
            |e| matches!(e, HostEvent::Failed(text) if text.contains("not_attachable")),
        );
        assert!(refused, "{events:?}");
        assert!(fake.hosts.list[aso].attachment().is_none());
    }

    fn assert_prompt_round_trip(fake: &mut Fake, aso: usize) {
        fake.hosts
            .session_rpc(
                aso,
                json!({"type": "prompt", "message": "hello", "streamingBehavior": "steer"}),
            )
            .unwrap();
        let events = fake.until(|_, events| has_rpc(events, "agent_settled"));
        let rpc = rpc_events(&events);
        let kinds: Vec<_> = rpc
            .iter()
            .map(|(host, e)| (*host, e["type"].as_str().unwrap()))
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
            .map(|kind| (aso, kind))
        );
        assert_eq!(
            rpc[5].1["message"]["content"][0]["text"],
            "Echo from aso: hello"
        );
    }

    #[test]
    fn a_prompt_sent_after_a_spoke_restart_dropped_the_attachment_still_runs() {
        let mut fake = Fake::start(state());
        let aso = fake.ix("aso");
        fake.hosts.attach(aso, "live").unwrap();
        fake.until(|_, events| has(events, |e| matches!(e, HostEvent::Attached { .. })));
        // aso's pi server restarted: the hub link stayed up, the attachment is gone.
        fake.conn
            .send(&json!({"type": "fake_restart", "id": "restart", "hostId": "aso"}))
            .unwrap();
        fake.hosts
            .session_rpc(aso, json!({"type": "prompt", "message": "much better"}))
            .unwrap();
        let events = fake.until(|_, events| has_rpc(events, "agent_settled"));
        assert!(
            !rpc_events(&events)
                .iter()
                .any(|(_, e)| e["success"] == false),
            "no failure reaches the app: {events:?}"
        );
        let echo = rpc_events(&events)
            .into_iter()
            .find(|(_, e)| e["type"] == "message_end" && e["message"]["role"] == "assistant")
            .map(|(_, e)| e["message"]["content"][0]["text"].clone());
        assert_eq!(echo, Some(json!("Echo from aso: much better")));
    }

    #[test]
    fn a_spoke_going_offline_keeps_its_stale_lists_and_comes_back() {
        let mut fake = Fake::start(state());
        let aso = fake.ix("aso");
        fake.hosts.attach(aso, "live").unwrap();
        fake.until(|_, events| has(events, |e| matches!(e, HostEvent::Attached { .. })));

        fake.link("aso", "offline");
        let events =
            fake.until(|_, events| has(events, |e| matches!(e, HostEvent::Offline { .. })));
        assert!(events.contains(&Event::Host(
            aso,
            HostEvent::Offline {
                attached: Some("live".into())
            }
        )));
        let host = &fake.hosts.list[aso];
        assert!(matches!(host.status, Status::Offline(_)));
        assert_eq!(host.sessions.len(), 3, "the stale list stays");
        let inbox: Vec<_> = fake
            .hosts
            .inbox()
            .into_iter()
            .map(|i| (i.host_id, i.state))
            .collect();
        assert_eq!(
            inbox,
            [
                ("agent-server".into(), crate::server::InboxState::Waiting),
                ("aso".into(), crate::server::InboxState::Offline)
            ]
        );
        assert!(fake.hosts.attach(aso, "live").is_err());
        assert!(fake.hosts.list[fake.ix("agent-server")].is_online());

        fake.link("aso", "online");
        fake.until(|_, events| events.contains(&Event::Host(aso, HostEvent::Online)));
        fake.hosts.attach(aso, "live").unwrap();
        let events =
            fake.until(|_, events| has(events, |e| matches!(e, HostEvent::Attached { .. })));
        assert!(events.contains(&Event::Host(
            aso,
            HostEvent::Attached {
                session_id: "live".into(),
                read_only: false,
                dialogs: Vec::new(),
                history: json!({"messages": [{"role": "user", "content": [{"type": "text", "text": "earlier on aso"}]}]}),
                agents: Value::Null,
            }
        )));
    }

    #[test]
    fn a_dropped_hub_connection_reports_closed_and_keeps_every_machines_lists() {
        let mut fake = Fake::start(state());
        drop(fake.conn);
        let reason = loop {
            match futures::executor::block_on(fake.lines.next()) {
                Some(Incoming::Closed(reason)) => break reason,
                Some(_) => {}
                None => panic!("no close"),
            }
        };
        fake.hosts.disconnected(0, reason);
        assert!(matches!(fake.hosts.accounts[0].status, Status::Offline(_)));
        assert!(fake.hosts.list.iter().all(|h| h.status == Status::Unknown));
        let sessions: Vec<_> = fake.hosts.list.iter().map(|h| h.sessions.len()).collect();
        assert_eq!(sessions, [1, 3, 1]);
        assert_eq!(fake.hosts.inbox().len(), 2);
    }
}
