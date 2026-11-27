#!/usr/bin/env python3
"""A fake `pi server --stdio` that speaks the v1 protocol of
docs/pi-server-design.md section 4, for pi-desktop's tests and visual checks.

It keeps sessions and questions in memory; no model runs. A `prompt` answers
with "Echo from <host>: <text>"; a prompt containing "ask" also opens an
`ask_questions` request in the inbox. Identity-changing inner commands
(`new_session`, `switch_session`, `fork`, `clone`, `import_session`) are
rejected as the real server does.

Environment:
  FAKE_PI_HOST_ID  host id reported by `hello` (default "fake")
  FAKE_PI_STATE    JSON file with initial {"sessions": [...], "questions": [...],
                   "messages": {"<sessionId>": [...]}}; without it one running
                   session in the current directory
  FAKE_PI_LOG      append every received command, one JSON line each

Arguments (`server --stdio`) are accepted and ignored, so PI_DESKTOP_PI can
name this script.
"""

import json
import os
import sys
import time
import uuid

HOST_ID = os.environ.get("FAKE_PI_HOST_ID", "fake")
IDENTITY_CHANGES = {"new_session", "switch_session", "fork", "clone", "import_session"}
READS = {"get_state", "get_messages", "get_agents", "get_commands", "get_session_stats",
         "get_agent_messages", "get_available_models", "get_tree"}


def now_iso():
    return time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime())


def load_state():
    path = os.environ.get("FAKE_PI_STATE")
    if path:
        with open(path) as f:
            return json.load(f)
    return {
        "sessions": [{
            "sessionId": "demo-session", "name": "Demo", "cwd": os.getcwd(), "status": "running",
            "owner": "server", "attachment": "rpc", "runtimeInstanceId": "rt-demo",
            "lastActiveAt": now_iso(),
        }],
        "questions": [],
        "messages": {},
    }


class Server:
    def __init__(self, state):
        self.sessions = {s["sessionId"]: dict(s) for s in state.get("sessions", [])}
        self.questions = {q["questionId"]: dict(q) for q in state.get("questions", [])}
        self.messages = {k: list(v) for k, v in state.get("messages", {}).items()}
        self.attached = {}  # sessionId -> {"runtime", "mode"}
        self.sequence = {}  # sessionId -> last event sequence
        self.session_revision = 1
        self.question_revision = 1
        self.instance = uuid.uuid4().hex[:8]

    # Output -------------------------------------------------------------

    def out(self, message):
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

    def hello(self, cmd):
        if cmd.get("version") != 1:
            return self.fail(cmd, "unsupported_version", "this server speaks version 1")
        self.ok(cmd, {"version": 1, "hostId": HOST_ID, "serverInstanceId": self.instance,
                      "features": ["sessions", "rpc", "questions"]})

    def list_sessions(self, cmd):
        self.ok(cmd, {"sessions": list(self.sessions.values()), "revision": self.session_revision})

    def list_questions(self, cmd):
        open_questions = [q for q in self.questions.values() if q["state"] == "pending"]
        self.ok(cmd, {"questions": open_questions, "revision": self.question_revision})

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
        self.ok(cmd, {"session": session, "runtimeInstanceId": session["runtimeInstanceId"],
                      "firstSequence": first, "mode": mode})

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
        reply = {"role": "assistant", "content": [{"type": "text", "text": f"Echo from {HOST_ID}: {text}"}],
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
            "hello": self.hello, "list_sessions": self.list_sessions, "list_questions": self.list_questions,
            "start_session": self.start_session, "stop_session": self.stop_session,
            "attach_session": self.attach_session, "detach_session": self.detach_session,
            "session_rpc": self.session_rpc, "answer_question": self.answer_question,
        }.get(cmd.get("type"))
        if handler is None:
            return self.fail(cmd, "unknown_command", f"unknown command {cmd.get('type')}")
        handler(cmd)


def main():
    server = Server(load_state())
    log_path = os.environ.get("FAKE_PI_LOG")
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        cmd = json.loads(line)
        if log_path:
            with open(log_path, "a") as log:
                log.write(json.dumps(cmd) + "\n")
        server.handle(cmd)


if __name__ == "__main__":
    main()
