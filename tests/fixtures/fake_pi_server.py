#!/usr/bin/env python3
"""A fake pi server hub (`pi server --stdio` on the hub) that speaks the v1
protocol of docs/pi-server-design.md sections 4 and 7, for pi-desktop's tests
and visual checks.

The hub has its own machine and spokes. Commands with a `hostId` go to that
machine (an offline spoke fails them with `machine_offline`); without one they
are the hub's own, except `list_sessions` / `list_questions`, which return
every machine's entries tagged with `hostId` (an offline spoke's are stale).
What a spoke sends is tagged with its `hostId`; the hub's own lines are not.

Each machine keeps sessions and questions in memory; no model runs. A `prompt`
answers with "Echo from <host>: <text>"; a prompt containing "ask" also opens
an `ask_questions` request in the inbox. Identity-changing inner commands
(`new_session`, `switch_session`, `fork`, `clone`, `import_session`) are
rejected as the real server does.

Fake-only command: `{"type": "fake_link", "hostId": <spoke>, "status":
"online"|"offline"}` brings a spoke's link up or down (`machine_updated`).

Environment:
  FAKE_PI_STATE  JSON file: {"hub": "<hub host id>", "machines": {"<host id>":
                 {"sessions": [...], "questions": [...], "messages":
                 {"<sessionId>": [...]}}}, "offline": ["<spoke>"],
                 "questionStoreHost": "<host id>"}; without it the hub
                 agent-server with spokes aso and travel-laptop (offline)
  FAKE_PI_LOG    append every received command, one JSON line each

Arguments (`server --stdio`) are accepted and ignored, so PI_DESKTOP_PI can
name this script.
"""

import json
import os
import sys
import time
import uuid

IDENTITY_CHANGES = {"new_session", "switch_session", "fork", "clone", "import_session"}
READS = {"get_state", "get_messages", "get_agents", "get_commands", "get_session_stats",
         "get_agent_messages", "get_available_models", "get_tree", "get_fork_messages"}


def now_iso():
    return time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime())


def load_state():
    path = os.environ.get("FAKE_PI_STATE")
    if path:
        with open(path) as f:
            return json.load(f)
    return default_state()


class Machine:
    """One machine's pi server: its sessions, questions and attachments."""

    def __init__(self, host_id, tagged, state):
        self.host_id = host_id
        self.tagged = tagged  # the hub tags what its spokes send with hostId
        self.sessions = {s["sessionId"]: dict(s) for s in state.get("sessions", [])}
        self.questions = {q["questionId"]: dict(q) for q in state.get("questions", [])}
        self.messages = {k: list(v) for k, v in state.get("messages", {}).items()}
        self.imports = state.get("imports", {})
        self.attached = {}  # sessionId -> {"runtime", "mode"}
        self.sequence = {}  # sessionId -> last event sequence
        self.session_revision = 1
        self.question_revision = 1
        self.instance = uuid.uuid4().hex[:8]

    # Output -------------------------------------------------------------

    def out(self, message):
        if self.tagged:
            message["hostId"] = self.host_id
        sys.stdout.write(json.dumps(message) + "\n")
        sys.stdout.flush()

    def ok(self, cmd, data):
        self.out({"type": "response", "id": cmd.get("id"), "command": cmd["type"], "success": True, "data": data})

    def fail(self, cmd, code, message):
        self.out({"type": "response", "id": cmd.get("id"), "command": cmd["type"], "success": False,
                  "error": {"code": code, "message": message}})

    def session_updated(self, session):
        self.session_revision += 1
        self.out({"type": "session_updated", "revision": self.session_revision, "session": session})

    def question_updated(self, question):
        self.question_revision += 1
        self.out({"type": "question_updated", "revision": self.question_revision, "question": question})

    def emit(self, session_id, event):
        attachment = self.attached.get(session_id)
        self.sequence[session_id] = self.sequence.get(session_id, 0) + 1
        if attachment:
            self.out({"type": "session_event", "sessionId": session_id,
                      "runtimeInstanceId": attachment["runtime"],
                      "sequence": self.sequence[session_id], "event": event})

    # Outer commands -----------------------------------------------------

    def list_sessions(self, cmd):
        self.ok(cmd, {"sessions": list(self.sessions.values()), "revision": self.session_revision})

    def open_questions(self):
        return [q for q in self.questions.values() if q["state"] == "pending"]

    def list_questions(self, cmd):
        self.ok(cmd, {"questions": self.open_questions(), "revision": self.question_revision})

    def start_session(self, cmd):
        resume = cmd.get("resumeSessionId")
        if resume:
            session = self.sessions.get(resume)
            if session is None:
                return self.fail(cmd, "not_found", f"no session {resume}")
            if session.get("owner") != "server" and session.get("attachment") == "terminal":
                return self.fail(cmd, "not_attachable", "a terminal session owns this transcript")
            if session.get("runtimeInstanceId"):
                return self.fail(cmd, "already_running", "the session already runs")
        else:
            session_id = uuid.uuid4().hex
            session = {"sessionId": session_id, "name": cmd.get("name"), "cwd": cmd["cwd"],
                       "owner": "server", "sessionPath": f"/fake/{session_id}.jsonl"}
            self.sessions[session_id] = session
            self.messages[session_id] = []
        session.update(status="running", owner="server", attachment="rpc",
                       runtimeInstanceId="rt-" + uuid.uuid4().hex[:8], lastActiveAt=now_iso())
        self.ok(cmd, {"session": session})
        self.session_updated(session)

    def fork_messages(self, session_id):
        messages = self.messages.get(session_id, [])
        return [(index, message) for index, message in enumerate(messages) if message["role"] == "user"]

    @staticmethod
    def user_text(message):
        content = message["content"]
        if isinstance(content, str):
            return content
        return "".join(block["text"] for block in content if block["type"] == "text")

    def branch_session(self, cmd):
        session_id = cmd.get("sessionId")
        source = self.sessions.get(session_id)
        if source is None:
            return self.fail(cmd, "not_found", "no such session")
        messages = self.messages.get(session_id, [])
        text = None
        if cmd["type"] == "fork_session":
            target = next(((index, message) for index, message in self.fork_messages(session_id)
                           if cmd.get("entryId") == f"entry-{index}"), None)
            if target is None:
                return self.fail(cmd, "not_found", "no such entry")
            index, message = target
            text = self.user_text(message)
            messages = messages[:index]
        new_id = uuid.uuid4().hex
        session = {"sessionId": new_id, "name": None, "cwd": source["cwd"],
                   "owner": "server", "sessionPath": f"/fake/{new_id}.jsonl",
                   "status": "running", "attachment": "rpc",
                   "runtimeInstanceId": "rt-" + uuid.uuid4().hex[:8], "lastActiveAt": now_iso()}
        self.sessions[new_id] = session
        self.messages[new_id] = list(messages)
        data = {"session": session}
        if text is not None:
            data["text"] = text
        self.ok(cmd, data)
        self.session_updated(session)

    def import_session(self, cmd):
        path = cmd.get("path")
        if not isinstance(path, str) or not os.path.isabs(path):
            return self.fail(cmd, "invalid_request", "path must be absolute")
        source = self.imports.get(path)
        if source is None:
            return self.fail(cmd, "not_found", f"Session file not found: {path}")
        session_id = source["sessionId"]
        session = {"sessionId": session_id, "cwd": cmd.get("cwd", source["cwd"]),
                   "owner": "server", "sessionPath": f"/fake/{session_id}.jsonl",
                   "status": "running", "attachment": "rpc",
                   "runtimeInstanceId": "rt-" + uuid.uuid4().hex[:8], "lastActiveAt": now_iso()}
        self.sessions[session_id] = session
        self.messages[session_id] = list(source.get("messages", []))
        self.ok(cmd, {"session": session})
        self.session_updated(session)

    def stop_session(self, cmd):
        session = self.sessions.get(cmd.get("sessionId"))
        if session is None:
            return self.fail(cmd, "not_found", "no such session")
        if session.get("owner") != "server":
            return self.fail(cmd, "not_managed", "the session is not owned by pi server")
        if session.get("runtimeInstanceId") != cmd.get("runtimeInstanceId"):
            return self.fail(cmd, "stale_runtime", "the session runs another worker")
        session.update(status="ended", attachment="none", runtimeInstanceId=None)
        self.attached.pop(session["sessionId"], None)
        self.ok(cmd, {"session": session})
        self.session_updated(session)

    def attach_session(self, cmd):
        session = self.sessions.get(cmd.get("sessionId"))
        if session is None:
            return self.fail(cmd, "not_found", "no such session")
        if session.get("owner") != "server":
            return self.fail(cmd, "not_attachable", "terminal sessions open in their terminal")
        if not session.get("runtimeInstanceId"):
            return self.fail(cmd, "not_running", "the session has no worker")
        mode = cmd.get("mode", "observe")
        self.attached[session["sessionId"]] = {"runtime": session["runtimeInstanceId"], "mode": mode}
        first = self.sequence.get(session["sessionId"], 0) + 1
        snapshot = {kind: self.inner_data(session, {"type": kind}) for kind in ("get_messages", "get_state")}
        self.ok(cmd, {"session": session, "runtimeInstanceId": session["runtimeInstanceId"],
                      "firstSequence": first, "mode": mode, "snapshot": snapshot})

    def detach_session(self, cmd):
        self.attached.pop(cmd.get("sessionId"), None)
        self.ok(cmd, {"detached": True})

    def answer_question(self, cmd):
        question = self.questions.get(cmd.get("questionId"))
        if question is None:
            return self.fail(cmd, "not_found", "no such question")
        if question["state"] != "pending":
            return self.fail(cmd, "already_resolved", "the question was answered")
        wanted = {q["question"] for q in question["questions"]}
        answers = cmd.get("answers") or {}
        if set(answers) != wanted or not all(isinstance(v, str) and v for v in answers.values()):
            return self.fail(cmd, "invalid_answer", "answer every question by its exact text")
        question.update(state="answered", answeredBy="user", delivery="delivered", answers=answers)
        self.ok(cmd, {"question": question, "delivery": "delivered"})
        self.question_updated(question)

    # Inner RPC ----------------------------------------------------------

    def session_rpc(self, cmd):
        session_id = cmd.get("sessionId")
        attachment = self.attached.get(session_id)
        session = self.sessions.get(session_id)
        if attachment is None or session is None:
            return self.fail(cmd, "not_attached", "attach first")
        if cmd.get("runtimeInstanceId") != attachment["runtime"]:
            return self.fail(cmd, "stale_runtime", "the session runs another worker")
        inner = cmd.get("command") or {}
        kind = inner.get("type")
        if kind in IDENTITY_CHANGES:
            return self.fail(cmd, "identity_change", f"{kind} changes the session; use start_session")
        if attachment["mode"] != "control" and kind not in READS:
            return self.fail(cmd, "read_only", "another client controls this session")
        data = self.inner_data(session, inner)
        response = {"type": "response", "id": inner.get("id"), "command": kind, "success": True}
        if data is not None:
            response["data"] = data
        self.ok(cmd, {"response": response})
        if kind == "prompt":
            self.run_prompt(session, inner)

    def inner_data(self, session, inner):
        kind = inner.get("type")
        if kind == "get_messages":
            return {"messages": self.messages.get(session["sessionId"], [])}
        if kind == "get_fork_messages":
            return {"messages": [{"entryId": f"entry-{index}", "text": self.user_text(message)}
                                 for index, message in self.fork_messages(session["sessionId"])]}
        if kind == "get_state":
            return {"model": {"id": "fake-model", "provider": "fake", "reasoning": True},
                    "thinkingLevel": "medium", "isStreaming": False, "isCompacting": False,
                    "steeringMode": "all", "followUpMode": "all", "autoCompactionEnabled": True,
                    "sessionFile": session.get("sessionPath"), "sessionId": session["sessionId"]}
        if kind == "get_agents":
            return {"agents": []}
        if kind == "get_commands":
            return {"commands": [{"name": "goal", "description": "Set a goal", "source": "extension"}]}
        if kind == "get_session_stats":
            return {"cost": 0.0123, "contextUsage": {"tokens": 1200, "contextWindow": 200000, "percent": 0.6}}
        if kind == "prompt":
            return None
        return {}

    def run_prompt(self, session, inner):
        session_id = session["sessionId"]
        text = inner.get("message", "")
        user = {"role": "user", "content": [{"type": "text", "text": text}], "timestamp": int(time.time() * 1000)}
        reply = {"role": "assistant", "content": [{"type": "text", "text": f"Echo from {self.host_id}: {text}"}],
                 "timestamp": int(time.time() * 1000)}
        self.emit(session_id, {"type": "agent_start"})
        self.emit(session_id, {"type": "message_start", "message": user})
        self.emit(session_id, {"type": "message_end", "message": user})
        self.emit(session_id, {"type": "message_start", "message": {"role": "assistant", "content": []}})
        self.emit(session_id, {"type": "message_end", "message": reply})
        self.emit(session_id, {"type": "agent_end"})
        self.emit(session_id, {"type": "agent_settled"})
        self.messages.setdefault(session_id, []).extend([user, reply])
        session["lastActiveAt"] = now_iso()
        self.session_updated(session)
        if "ask" in text:
            question_id = "q-" + uuid.uuid4().hex[:6]
            question = {"questionId": question_id, "sessionId": session_id, "originSessionId": session_id,
                        "agentId": None, "toolCallId": "call-" + question_id, "blocking": True,
                        "createdAt": now_iso(), "state": "pending", "review": "none", "answerable": True,
                        "questions": [{"question": "Ship it?", "header": "Release",
                                       "options": [{"label": "Yes"}, {"label": "Not yet"}]}]}
            self.questions[question_id] = question
            self.question_updated(question)

    def handle(self, cmd):
        handler = {
            "list_sessions": self.list_sessions, "list_questions": self.list_questions,
            "start_session": self.start_session, "stop_session": self.stop_session,
            "fork_session": self.branch_session, "clone_session": self.branch_session,
            "import_session": self.import_session,
            "attach_session": self.attach_session, "detach_session": self.detach_session,
            "session_rpc": self.session_rpc, "answer_question": self.answer_question,
        }.get(cmd.get("type"))
        if handler is None:
            return self.fail(cmd, "unknown_command", f"unknown command {cmd.get('type')}")
        handler(cmd)


class Hub:
    """The hub: its own machine plus spokes, which it reaches over their links."""

    def __init__(self, state):
        self.host_id = state.get("hub", "agent-server")
        machines = state["machines"]
        self.machines = {host_id: Machine(host_id, host_id != self.host_id, machine)
                         for host_id, machine in machines.items()}
        self.online = {host_id: host_id not in state.get("offline", []) for host_id in machines}
        self.last_seen = {host_id: now_iso() for host_id in machines}
        self.question_store = state.get("questionStoreHost")
        self.own = self.machines[self.host_id]
        self.instance = uuid.uuid4().hex[:8]

    def machine_entry(self, host_id):
        return {"hostId": host_id, "status": "online" if self.online[host_id] else "offline",
                "lastSeenAt": self.last_seen[host_id],
                "serverInstanceId": self.machines[host_id].instance}

    def merged(self, entries):
        """Every machine's entries tagged with hostId; offline ones are stale."""
        merged = []
        for host_id, machine in self.machines.items():
            for entry in entries(machine):
                merged.append(dict(entry, hostId=host_id, stale=not self.online[host_id]))
        return merged

    def hello(self, cmd):
        if cmd.get("version") != 1:
            return self.own.fail(cmd, "unsupported_version", "this server speaks version 1")
        data = {"version": 1, "hostId": self.host_id, "serverInstanceId": self.instance,
                "features": ["sessions", "rpc", "questions", "machines"]}
        if self.question_store:
            data["questionStoreHost"] = self.question_store
        self.own.ok(cmd, data)

    def set_link(self, cmd):
        """Fake only: a spoke's link comes up or goes down."""
        host_id = cmd.get("hostId")
        if host_id not in self.machines or host_id == self.host_id:
            return self.own.fail(cmd, "not_found", f"no spoke {host_id}")
        online = cmd.get("status") == "online"
        self.online[host_id] = online
        self.last_seen[host_id] = now_iso()
        if not online:
            self.machines[host_id].attached.clear()
        self.own.ok(cmd, {})
        self.own.out({"type": "machine_updated", "machine": self.machine_entry(host_id)})

    def handle(self, cmd):
        kind = cmd.get("type")
        host_id = cmd.get("hostId")
        if kind == "hello":
            return self.hello(cmd)
        if kind == "fake_link":
            return self.set_link(cmd)
        if kind == "fake_restart":
            # Fake only: a machine's pi server restarted; it forgot its attachments.
            self.machines[cmd["hostId"]].attached.clear()
            return self.own.ok(cmd, {})
        if host_id is None:
            if kind == "list_machines":
                return self.own.ok(cmd, {"machines": [self.machine_entry(h) for h in self.machines]})
            if kind == "list_sessions":
                sessions = self.merged(lambda m: m.sessions.values())
                return self.own.ok(cmd, {"sessions": sessions, "revision": self.own.session_revision})
            if kind == "list_questions":
                questions = self.merged(Machine.open_questions)
                return self.own.ok(cmd, {"questions": questions, "revision": self.own.question_revision})
            return self.own.handle(cmd)
        machine = self.machines.get(host_id)
        if machine is None:
            return self.own.fail(cmd, "unknown_host", f"no machine {host_id}")
        if not self.online[host_id]:
            return machine.fail(cmd, "machine_offline", f"{host_id} is not linked to the hub")
        machine.handle(cmd)


def default_state():
    """The hub agent-server; spokes aso (sessions in the current directory and
    a terminal session) and travel-laptop (offline, with a question)."""
    cwd = os.getcwd()

    def session(session_id, name, cwd, runtime=None, owner="server", attachment=None):
        return {"sessionId": session_id, "name": name, "cwd": cwd, "status": "running" if runtime else "ended",
                "owner": owner, "attachment": attachment or ("rpc" if runtime else "none"),
                "runtimeInstanceId": runtime, "lastActiveAt": now_iso()}

    def question(question_id, session_id, text, review="none"):
        return {"questionId": question_id, "sessionId": session_id, "originSessionId": session_id,
                "agentId": None, "toolCallId": "call-" + question_id, "blocking": True,
                "createdAt": now_iso(), "state": "pending", "review": review, "answerable": True,
                "questions": [{"question": text, "options": [{"label": "Yes"}, {"label": "Not yet"}]}]}

    return {
        "hub": "agent-server",
        "questionStoreHost": "agent-server",
        "offline": ["travel-laptop"],
        "machines": {
            "agent-server": {
                "sessions": [session("hub-1", "Rollout checks", "/srv/pi", "rt-hub-1")],
                "questions": [question("q-hub", "hub-1", "Restart the relay now?", "escalated")],
            },
            "aso": {
                "sessions": [session("aso-1", "Hub client", cwd, "rt-aso-1"),
                             session("aso-2", "Sidebar polish", cwd),
                             session("aso-tui", "TUI session", cwd, owner="external", attachment="terminal")],
                "questions": [],
            },
            "travel-laptop": {
                "sessions": [session("lap-1", "Trip notes", "/home/osso/notes", "rt-lap-1")],
                "questions": [question("q-lap", "lap-1", "Sync the notes folder?")],
            },
        },
    }


def main():
    hub = Hub(load_state())
    log_path = os.environ.get("FAKE_PI_LOG")
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        cmd = json.loads(line)
        if log_path:
            with open(log_path, "a") as log:
                log.write(json.dumps(cmd) + "\n")
        hub.handle(cmd)


if __name__ == "__main__":
    main()
