use super::*;
use crate::questions::QuestionsRequest;

mod attachment_recovery;
mod authsudo_answers;
mod broker_prompts;
mod device_requests;
mod direct_link;
mod directories_and_moves;
mod hub_connections;
mod inbox;
mod incoming_replies_and_events;
mod project_move;
mod quotas;
mod session_lists;

fn session(id: &str, cwd: &str, runtime: Option<&str>) -> Value {
    json!({"sessionId": id, "name": null, "cwd": cwd, "status": "running", "owner": "server",
            "attachment": if runtime.is_some() { "rpc" } else { "none" },
            "runtimeInstanceId": runtime, "lastActiveAt": "2026-11-26T10:00:00.000Z"})
}

fn question(id: &str, session: &str, review: &str, created: &str) -> Value {
    json!({"questionId": id, "sessionId": session, "originSessionId": session, "agentId": null,
            "toolCallId": "t", "blocking": true, "createdAt": created, "state": "pending",
            "review": review, "answerable": true,
            "questions": [{"question": format!("{id}?"), "options": [{"label": "yes"}]}]})
}

/// `value` as the hub tags it for machine `host_id`.
fn on(host_id: &str, mut value: Value) -> Value {
    value["hostId"] = json!(host_id);
    value
}

fn ok(id: &Value, command: &str, data: Value) -> Value {
    json!({"type": "response", "id": id, "command": command, "success": true, "data": data})
}

fn sent(hosts: &mut Hosts) -> Vec<Value> {
    hosts.take_outbox(0)
}

fn ix(hosts: &Hosts, host_id: &str) -> usize {
    hosts
        .list
        .iter()
        .position(|h| h.host_id == host_id)
        .unwrap()
}

/// The hub agent-server, seen from aso: hello, then the machines
/// (agent-server and aso online, travel-laptop offline) and the merged
/// `sessions` and `questions` snapshots.
fn hub(hello: Value, sessions: Vec<Value>, questions: Vec<Value>) -> Hosts {
    let mut hosts = hub_with_device_discovery(hello, sessions, questions);
    finish_device_discovery(&mut hosts, 0);
    hosts
}

fn hub_with_device_discovery(hello: Value, sessions: Vec<Value>, questions: Vec<Value>) -> Hosts {
    let mut hosts = Hosts::new("agent-server", "aso.home");
    hosts.connected(0);
    let hello_command = sent(&mut hosts).remove(0);
    assert_eq!(hello_command["type"], "hello");
    let mut data =
        json!({"version": 1, "hostId": "agent-server", "serverInstanceId": "s", "features": []});
    data.as_object_mut()
        .unwrap()
        .extend(hello.as_object().cloned().unwrap_or_default());
    assert_eq!(
        hosts.receive(0, ok(&hello_command["id"], "hello", data)),
        [Event::HubOnline, Event::Changed]
    );
    let lists = sent(&mut hosts);
    let kinds: Vec<_> = lists.iter().map(|c| c["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["list_machines", "list_sessions", "list_questions"]);
    assert!(
        lists.iter().all(|c| c.get("hostId").is_none()),
        "the hub's merged lists"
    );
    receive_hub_snapshots(&mut hosts, &lists, sessions, questions);
    hosts
}

fn receive_hub_snapshots(
    hosts: &mut Hosts,
    lists: &[Value],
    sessions: Vec<Value>,
    questions: Vec<Value>,
) {
    let machines = json!({"machines": [
        {"hostId": "agent-server", "status": "online", "lastSeenAt": "2026-11-26T10:00:00.000Z", "home": "/home/osso"},
        // An older pi on aso reports no home.
        {"hostId": "aso", "status": "online", "lastSeenAt": "2026-11-26T10:00:00.000Z"},
        {"hostId": "travel-laptop", "status": "offline", "lastSeenAt": "2026-11-26T09:00:00.000Z"},
    ]});
    hosts.receive(0, ok(&lists[0]["id"], "list_machines", machines));
    hosts.receive(
        0,
        ok(
            &lists[1]["id"],
            "list_sessions",
            json!({"sessions": sessions, "revision": 5}),
        ),
    );
    hosts.receive(
        0,
        ok(
            &lists[2]["id"],
            "list_questions",
            json!({"questions": questions, "revision": 3}),
        ),
    );
}

/// Attach `session_id` on machine `host` and running `runtime`, from
/// sequence 10.
fn attach(hosts: &mut Hosts, host: usize, session_id: &str, runtime: &str) -> Vec<Event> {
    hosts.attach(host, session_id).unwrap();
    let command = sent(hosts).remove(0);
    assert_eq!(command["type"], "attach_session");
    assert_eq!(command["hostId"], json!(hosts.list[host].host_id));
    hosts.receive(
        0,
        ok(
            &command["id"],
            "attach_session",
            json!({
            "session": session(session_id, "/p", Some(runtime)),
            "runtimeInstanceId": runtime, "firstSequence": 10, "mode": "control"}),
        ),
    )
}

/// Account `account` says hello as `hub_id` and lists its machines and sessions.
fn link_account(hosts: &mut Hosts, account: usize, hub_id: &str, machines: Value, sessions: Value) {
    hosts.connected(account);
    let hello = hosts.take_outbox(account).remove(0);
    let data = json!({"version": 1, "hostId": hub_id, "serverInstanceId": "s", "features": []});
    hosts.receive(account, ok(&hello["id"], "hello", data));
    let lists = hosts.take_outbox(account);
    hosts.receive(
        account,
        ok(
            &lists[0]["id"],
            "list_machines",
            json!({"machines": machines}),
        ),
    );
    let sessions = json!({"sessions": sessions, "revision": 1});
    hosts.receive(account, ok(&lists[1]["id"], "list_sessions", sessions));
    hosts.receive(
        account,
        ok(&lists[2]["id"], "list_questions", json!({"questions": []})),
    );
    finish_device_discovery(hosts, account);
}

fn finish_device_discovery(hosts: &mut Hosts, account: usize) {
    for request in hosts.take_outbox(account) {
        let kind = request["type"].as_str().unwrap();
        assert_eq!(kind, "list_device_requests");
        hosts.receive(account, failed(&request["id"], kind, "unknown_command"));
    }
}

fn failed(id: &Value, command: &str, code: &str) -> Value {
    json!({"type": "response", "id": id, "command": command, "success": false,
            "error": {"code": code, "message": code}})
}

/// The inner commands of the `session_rpc` frames in `frames`.
fn inner(frames: &[Value]) -> Vec<&Value> {
    frames
        .iter()
        .filter(|c| c["type"] == "session_rpc")
        .map(|c| &c["command"]["type"])
        .collect()
}
