#!/usr/bin/env python3
"""A local Pi stdio client with canned replies for remote execution grants
and computer use."""

import json
import sys


def reply(frame, *, data=None, error=None):
    response = dict(type="response", id=frame["id"], command=frame["type"], success=error is None)
    if error is None:
        response["data"] = data
    else:
        response["error"] = error
    print(json.dumps(response), flush=True)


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
