#!/usr/bin/env python3
"""A fake `pi server --stdio` hub with invented machines, sessions and a
transcript, for README screenshots without real session data.

    mkdir -p /tmp/demo-config/pi-desktop
    hostname > /tmp/demo-config/pi-desktop/hub
    XDG_CONFIG_HOME=/tmp/demo-config PI_DESKTOP_PI=scripts/demo-hub.py ./target/debug/pi-desktop
"""
import json
import sys
from datetime import datetime, timedelta, timezone

NOW = datetime.now(timezone.utc)
MS = int(NOW.timestamp() * 1000)


def iso(minutes_ago):
    return (NOW - timedelta(minutes=minutes_ago)).isoformat().replace("+00:00", "Z")


HUB = "devbox"
MACHINES = [
    {"hostId": HUB, "status": "online", "lastSeenAt": iso(0)},
    {"hostId": "laptop", "status": "online", "lastSeenAt": iso(0)},
    {"hostId": "build-01", "status": "offline", "lastSeenAt": iso(300)},
]
OPEN = "a1b2c3d4-0000-4000-8000-000000000001"


def session(sid, name, cwd, host, model, busy=False, idle=3, agents=()):
    return {
        "sessionId": sid, "name": name, "cwd": cwd, "status": "running", "owner": "server",
        "attachment": "rpc", "runtimeInstanceId": "rt-" + sid[-4:], "hostId": host,
        "lastActiveAt": iso(idle), "model": model,
        "turn": {"busy": busy, "since": iso(idle)},
        "agents": list(agents),
    }


SESSIONS = [
    session(OPEN, "Add rate limiting to the API", "/home/demo/projects/acme-api", HUB,
            "anthropic/claude-sonnet-4-5", busy=True, idle=0,
            agents=[{"id": "agent_1", "name": "write-tests", "agentType": "implement",
                     "lifecycle": "running", "model": "openai/gpt-5"}]),
    session("a1b2c3d4-0000-4000-8000-000000000002", "Fix flaky checkout test",
            "/home/demo/projects/storefront", HUB, "openai/gpt-5", idle=12),
    session("a1b2c3d4-0000-4000-8000-000000000003", "Dark mode for settings page",
            "/home/demo/projects/storefront", "laptop", "anthropic/claude-sonnet-4-5", idle=45),
    session("a1b2c3d4-0000-4000-8000-000000000004", "Weekly dependency updates",
            "/home/demo/projects/infra", "laptop", "openai/gpt-5", busy=True, idle=0),
]


def user(text, at):
    return {"role": "user", "content": [{"type": "text", "text": text}], "timestamp": at}


def assistant(*blocks, at):
    return {"role": "assistant", "content": list(blocks), "timestamp": at,
            "provider": "anthropic", "model": "claude-sonnet-4-5", "stopReason": "stop"}


def call(cid, name, args):
    return {"type": "toolCall", "id": cid, "name": name, "arguments": args}


def result(cid, name, text, at):
    return {"role": "toolResult", "toolCallId": cid, "toolName": name,
            "content": [{"type": "text", "text": text}], "isError": False, "timestamp": at}


T = MS - 600_000
MESSAGES = [
    user("Add per-client rate limiting to the public API: 100 requests per minute, "
         "and return 429 with a Retry-After header.", T),
    assistant({"type": "thinking", "thinking": "**Finding the request pipeline**"},
              call("c1", "bash", {"command": "rg -n 'fn router|middleware' src"}), at=T + 5000),
    result("c1", "bash", "src/server.rs:42:pub fn router(state: AppState) -> Router {\n"
           "src/middleware/mod.rs:1:pub mod auth;", T + 6000),
    assistant(call("c2", "read", {"path": "src/server.rs", "offset": 30, "limit": 40}), at=T + 9000),
    result("c2", "read", "pub fn router(state: AppState) -> Router {\n    Router::new()\n"
           "        .route(\"/v1/items\", get(list_items))\n        .layer(auth::layer())\n}", T + 9500),
    assistant(call("c3", "write", {"path": "src/middleware/rate_limit.rs",
                                   "content": "//! Token bucket per API key.\n"}), at=T + 20000),
    result("c3", "write", "Wrote src/middleware/rate_limit.rs", T + 20500),
    assistant(call("c4", "edit", {"path": "src/server.rs", "edits": [
        {"oldText": "        .layer(auth::layer())",
         "newText": "        .layer(rate_limit::layer(100, Duration::from_secs(60)))\n"
                    "        .layer(auth::layer())"}]}), at=T + 30000),
    result("c4", "edit", "Successfully replaced 1 block(s) in src/server.rs.", T + 30500),
    assistant(call("c5", "bash", {"command": "cargo test rate_limit"}), at=T + 40000),
    result("c5", "bash", "running 3 tests\ntest rate_limit::allows_burst ... ok\n"
           "test rate_limit::rejects_over_limit_with_retry_after ... ok\n"
           "test rate_limit::buckets_are_per_key ... ok\n\ntest result: ok. 3 passed", T + 52000),
    assistant({"type": "text", "text":
               "Rate limiting is in place:\n\n"
               "- `src/middleware/rate_limit.rs`: a token bucket per API key, 100 requests per minute.\n"
               "- Requests over the limit get **429** with `Retry-After` in seconds.\n"
               "- Three tests cover bursts, rejection and per-key buckets; all pass.\n\n"
               "Next I can add the limit to the OpenAPI docs."}, at=T + 60000),
    user("Yes, document it, and make the limit configurable per plan.", MS - 60_000),
    assistant({"type": "thinking", "thinking": "**Locating plan configuration**"},
              call("c6", "bash", {"command": "rg -n 'enum Plan' src"}), at=MS - 50_000),
    result("c6", "bash", "src/billing/plan.rs:8:pub enum Plan {", MS - 49_000),
]

STATE = {"model": {"id": "claude-sonnet-4-5", "name": "Claude Sonnet 4.5", "provider": "anthropic",
                   "reasoning": True, "contextWindow": 200000},
         "thinkingLevel": "medium", "isStreaming": True, "sessionId": OPEN,
         "sessionName": SESSIONS[0]["name"], "messageCount": len(MESSAGES)}


DEFAULT_MODEL = {"provider": "openai-codex", "modelId": "gpt-5.6", "thinkingLevel": "high", "models": [
    {"provider": "openai-codex", "id": "gpt-5.6", "name": "GPT-5.6",
     "thinkingLevels": ["off", "low", "medium", "high", "xhigh"]},
    {"provider": "anthropic", "id": "claude-sonnet-4-5", "name": "Claude Sonnet 4.5",
     "thinkingLevels": ["off", "low", "medium", "high"]}]}


def send(frame):
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()


def ok(frame, data=None):
    send({"type": "response", "id": frame.get("id"), "command": frame["type"], "success": True,
          "data": data if data is not None else {}, **({"hostId": frame["hostId"]} if "hostId" in frame else {})})


def rpc_response(command):
    kind = command.get("type")
    data = {"get_state": STATE, "get_messages": {"messages": MESSAGES},
            "get_entries": {"entries": []}, "get_commands": {"commands": []},
            "get_agents": {"agents": []}, "get_available_models": {"models": []}}.get(kind, {})
    return {"type": "response", "id": command.get("id"), "command": kind, "success": True, "data": data}


for line in sys.stdin:
    frame = json.loads(line)
    kind = frame.get("type")
    if kind == "hello":
        ok(frame, {"version": 1, "hostId": HUB, "serverInstanceId": "demo",
                   "features": ["sessions", "rpc", "questions", "machines"]})
    elif kind == "list_machines":
        ok(frame, {"machines": MACHINES})
    elif kind == "list_sessions":
        ok(frame, {"sessions": SESSIONS, "revision": 1})
    elif kind == "list_questions":
        ok(frame, {"questions": [], "revision": 1})
    elif kind == "attach_session":
        s = next(s for s in SESSIONS if s["sessionId"] == frame["sessionId"])
        ok(frame, {"mode": "control", "session": s, "runtimeInstanceId": s["runtimeInstanceId"],
                   "firstSequence": 1,
                   "snapshot": {"get_state": STATE, "get_messages": {"messages": MESSAGES},
                                "pending_dialogs": []}})
    elif kind == "session_rpc":
        ok(frame, {"response": rpc_response(frame["command"])})
    elif kind == "get_default_model":
        ok(frame, DEFAULT_MODEL)
    elif kind == "set_default_model":
        DEFAULT_MODEL.update({k: frame[k] for k in ("provider", "modelId", "thinkingLevel") if k in frame})
        ok(frame, DEFAULT_MODEL)
    else:
        ok(frame)
