#!/usr/bin/env python3
"""A local Pi stdio client with canned replies for remote execution grants,
computer use and session grants."""

import json
import sys


def reply(frame, *, data=None, error=None):
    response = dict(type="response", id=frame["id"], command=frame["type"], success=error is None)
    if error is None:
        response["data"] = data
    else:
        response["error"] = error
    print(json.dumps(response), flush=True)


BROKER_GRANTS = [{"scope": "mysql-gc:prod", "label": "Production", "grantedAt": 22}]
NETWORK_RULES = [{"id": 3, "rootRef": "aso/s1", "port": 443, "protocol": "tcp",
                  "destination": {"kind": "host", "host": "example.org"}}]


def session_grants(frame):
    """s1 holds one grant of each source; s2 has no broker and no rules."""
    selector = {"broker": "scope", "network": "ruleId"}[frame["source"]]
    keys = {"id", "type", "sessionId", "action", "source"}
    assert frame["id"] == {"list": "5", "revoke": "6"}[frame["action"]]
    assert set(frame) - keys <= ({selector} if frame["action"] == "revoke" else set())
    if frame["sessionId"] == "s1" and frame["action"] == "list":
        field, entries = {"broker": ("grants", BROKER_GRANTS), "network": ("rules", NETWORK_RULES)}[frame["source"]]
        reply(frame, data={"status": "ok", field: entries})
    elif frame["sessionId"] == "s1":
        assert frame.get(selector) in (None, "mysql-gc:prod", 3)
        reply(frame, data={"status": "ok", "scopes": ["mysql-gc:prod"], "removed": 1})
    elif frame["sessionId"] == "s2" and frame["source"] == "broker":
        reply(frame, data={"status": "unavailable"})
    elif frame["sessionId"] == "s2":
        reply(frame, data={"status": "ok", "rules": []})
    else:
        reply(frame, error={"code": "not_found", "message": "Session metadata not found"})


assert sys.argv[1:] == ["server", "--stdio"]
hello = json.loads(sys.stdin.readline())
assert hello == {"id": "0", "type": "hello", "version": 1}
reply(hello, data={"hostId": "aso", "version": 1})
frame = json.loads(sys.stdin.readline())
print('{"type":"event","event":"session_list_changed"}', flush=True)
command = frame["type"]
if command == "list_remote_grants":
    assert frame == {"id": "2", "type": command}
    reply(frame, data={"grants": [
        {"hostId": "agent-server", "sessionId": "s1", "createdAt": "2026-12-01T00:00:00Z"},
    ]})
elif command == "session_grants":
    session_grants(frame)
else:
    ids = {"grant_remote_execution": "1", "revoke_remote_execution": "3", "set_computer_use": "4"}
    assert frame["id"] == ids[command]
    if command == "set_computer_use":
        assert isinstance(frame["enabled"], bool)
    else:
        assert frame["hostId"] == "agent-server"
    if frame["sessionId"] == "s1":
        reply(frame, data={})
    else:
        reply(frame, error={"code": "not_managed", "message": "Session not running"})

# The server keeps its pipe open for further commands until the client leaves.
sys.stdin.read()
