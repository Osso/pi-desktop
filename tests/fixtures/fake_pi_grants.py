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


def authsudo_grants(frame):
    """s1 is granted and s2 is not; s3 has no authsudo daemon, s4 replies
    malformed data and s5 reports the opposite of the requested change. s6 is
    a server without the config access actions; s7 cannot read the grant."""
    assert frame["id"] == {"list": "7", "grant": "8", "revoke": "8",
                           "list_config_access": "16", "revoke_config_access": "17"}[frame["action"]]
    assert set(frame) == {"id", "type", "sessionId", "action", "source"}
    session_id, action = frame["sessionId"], frame["action"].removesuffix("_config_access")
    if session_id == "s1":
        reply(frame, data={"status": "ok", "granted": action != "revoke"})
    elif session_id == "s2":
        reply(frame, data={"status": "ok", "granted": action == "grant"})
    elif session_id == "s3":
        reply(frame, data={"status": "unavailable"})
    elif session_id == "s4":
        data = {"list": {"status": "ok", "granted": "yes"},
                "grant": {"status": "ok"},
                "revoke": {"status": "denied", "granted": False}}[action]
        reply(frame, data=data)
    elif session_id == "s5":
        # The requested change does not take effect.
        granted = {"list": False, "grant": False, "revoke": True}[action]
        reply(frame, data={"status": "ok", "granted": granted})
    elif session_id == "s6":
        reply(frame, error={"code": "invalid_request", "message": "Unknown action"})
    elif session_id == "s7":
        reply(frame, error={"code": "grant_failed", "message": "Could not read the grant"})
    else:
        reply(frame, error={"code": "not_found", "message": "Session metadata not found"})


def session_grants(frame):
    """s1 holds one grant of each source; s2 has no broker and no rules."""
    if frame["source"] == "authsudo":
        authsudo_grants(frame)
        return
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


assert sys.argv[1:3] == ["server", "--stdio"]
host = sys.argv[3] if len(sys.argv) == 4 else "aso"
hello = json.loads(sys.stdin.readline())
assert hello == {"id": "0", "type": "hello", "version": 1}
reply(hello, data={"hostId": host, "version": 1})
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
    ids = {"grant_remote_execution": "1", "revoke_remote_execution": "3", "set_computer_use": "4",
           "set_local_network": "9", "set_browser_use": "10", "set_warp_access": "11",
           "set_server_control": "12",
           "set_keep_open": "13", "set_allow_deployments": "14", "set_journal_access": "15"}
    labels = {"set_local_network": "local network", "set_browser_use": "browser use",
              "set_warp_access": "WARP access", "set_server_control": "Pi server control",
              "set_keep_open": "Keep open", "set_allow_deployments": "deployment access",
              "set_journal_access": "journal access"}
    assert frame["id"] == ids[command]
    if command in ("set_computer_use", *labels):
        assert isinstance(frame["enabled"], bool)
    else:
        assert frame["hostId"] == "agent-server"
    if frame["sessionId"] == "s1":
        reply(frame, data={})
    elif command in labels and frame["sessionId"] == "s2":
        reply(frame, error={"code": "server_error", "message":
                            f"The managed-project helper failed; the {labels[command]} flag is still saved"})
    else:
        reply(frame, error={"code": "not_managed", "message": "Session not running"})

# The server keeps its pipe open for further commands until the client leaves.
sys.stdin.read()
