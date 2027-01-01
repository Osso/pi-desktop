//! This computer's own pi server is linked directly: its sessions work
//! without the hub and are never listed twice.

use super::*;

const DIRECT: usize = 1;

/// aso's app before any link answered: the hub agent-server and aso itself.
fn hosts() -> Hosts {
    let mut hosts = Hosts::new("agent-server", "aso.home");
    assert_eq!(hosts.add_direct("aso"), DIRECT);
    hosts
}

fn say_hello(hosts: &mut Hosts, account: usize, host_id: &str) -> Vec<Event> {
    hosts.connected(account);
    let hello = hosts.take_outbox(account).remove(0);
    let data = json!({"version": 1, "hostId": host_id, "serverInstanceId": "s",
        "home": "/home/osso", "questionStoreHost": "agent-server"});
    hosts.receive(account, ok(&hello["id"], "hello", data))
}

/// Answer the list commands in `account`'s outbox; returns their types.
fn answer_lists(
    hosts: &mut Hosts,
    account: usize,
    sessions: Value,
    questions: Value,
) -> Vec<String> {
    let machines = json!({"machines": [
        {"hostId": "agent-server", "status": "online"},
        {"hostId": "aso", "status": "online", "load": {"cpu": 7, "memory": 40}},
    ]});
    let commands = hosts.take_outbox(account);
    let mut kinds = Vec::new();
    for command in &commands {
        let kind = command["type"].as_str().unwrap();
        kinds.push(kind.to_owned());
        let reply = match kind {
            "list_machines" => ok(&command["id"], kind, machines.clone()),
            "list_sessions" => ok(
                &command["id"],
                kind,
                json!({"sessions": sessions, "revision": 1}),
            ),
            "list_questions" => ok(
                &command["id"],
                kind,
                json!({"questions": questions, "revision": 1}),
            ),
            _ => failed(&command["id"], kind, "unknown_command"),
        };
        hosts.receive(account, reply);
    }
    kinds
}

fn link_direct(hosts: &mut Hosts, questions: Value) -> Vec<String> {
    say_hello(hosts, DIRECT, "aso");
    let sessions = json!([session("s1", "/home/osso/app", Some("r1"))]);
    answer_lists(hosts, DIRECT, sessions, questions)
}

fn link_hub(hosts: &mut Hosts) {
    say_hello(hosts, 0, "agent-server");
    let sessions = json!([
        session("h1", "/srv", Some("r5")),
        on("aso", session("s1", "/home/osso/app", Some("r1"))),
    ]);
    let questions = json!([on(
        "aso",
        question("q1", "s1", "none", "2026-11-26T09:00:00Z")
    )]);
    answer_lists(hosts, 0, sessions, questions);
}

fn listed(hosts: &Hosts) -> Vec<(&str, &str)> {
    (hosts.list.iter())
        .flat_map(|host| {
            host.sessions
                .iter()
                .map(|s| (host.host_id.as_str(), s.session_id.as_str()))
        })
        .collect()
}

#[test]
fn own_sessions_work_while_the_hub_was_never_reached() {
    let mut hosts = hosts();
    hosts.connected(0);
    hosts.disconnected(0, "ssh: connect timed out".into());
    let kinds = link_direct(&mut hosts, json!([]));
    assert!(!kinds.contains(&"list_machines".to_owned()), "{kinds:?}");
    assert_eq!(listed(&hosts), [("aso", "s1")]);
    let aso = ix(&hosts, "aso");
    let machine = &hosts.list[aso];
    assert!(machine.is_online() && machine.local);
    assert_eq!(machine.label, "aso");
    assert!(!hosts.is_hub(aso));

    hosts.attach(aso, "s1").unwrap();
    let sent = hosts.take_outbox(DIRECT);
    assert_eq!(sent[0]["type"], "attach_session");
    assert!(hosts.take_outbox(0).is_empty());
}

#[test]
fn the_hubs_copy_of_this_computer_is_ignored_in_either_order() {
    for hub_first in [true, false] {
        let mut hosts = hosts();
        if hub_first {
            link_hub(&mut hosts);
            assert_eq!(listed(&hosts), [("agent-server", "h1")]);
            link_direct(&mut hosts, json!([]));
        } else {
            link_direct(&mut hosts, json!([]));
            link_hub(&mut hosts);
        }
        let mut sessions = listed(&hosts);
        sessions.sort();
        assert_eq!(sessions, [("agent-server", "h1"), ("aso", "s1")]);
        assert_eq!(hosts.list.len(), 2);
        assert_eq!(hosts.inbox_count(), 0, "the hub's copy of the question");
        let update = on(
            "aso",
            json!({"type": "session_updated", "revision": 9,
            "session": session("s9", "/x", Some("r9"))}),
        );
        hosts.receive(0, update);
        assert_eq!(listed(&hosts).len(), 2);
    }
}

#[test]
fn hub_stopping_time_applies_only_to_offline_machines_on_its_link() {
    let mut hosts = hosts();
    link_direct(&mut hosts, json!([]));
    let stopping_at = "2026-11-26T10:30:00.123Z";
    link_account(
        &mut hosts,
        0,
        "agent-server",
        json!([
            {"hostId": "agent-server", "status": "online"},
            {"hostId": "aso", "status": "offline", "stoppingAt": stopping_at},
            {"hostId": "travel-laptop", "status": "offline", "stoppingAt": stopping_at}
        ]),
        json!([]),
    );
    let own = ix(&hosts, "aso");
    let remote = ix(&hosts, "travel-laptop");
    assert!(hosts.list[own].is_online());
    assert_eq!(hosts.list[own].stopping_at, None);
    assert_eq!(hosts.list[remote].stopping_at, Some(1_795_689_000));

    hosts.receive(
        0,
        json!({"type": "machine_updated", "machine": {
            "hostId": "travel-laptop", "status": "offline", "stoppingAt": 1_795_689_060_999_i64
        }}),
    );
    assert_eq!(hosts.list[remote].stopping_at, Some(1_795_689_060));

    hosts.receive(
        0,
        json!({"type": "machine_updated", "machine": {
            "hostId": "travel-laptop", "status": "online", "stoppingAt": stopping_at
        }}),
    );
    assert!(hosts.list[remote].is_online());
    assert_eq!(hosts.list[remote].stopping_at, None);
}

#[test]
fn losing_the_hub_keeps_the_attached_own_session_and_its_return_adds_nothing() {
    let mut hosts = hosts();
    link_hub(&mut hosts);
    link_direct(&mut hosts, json!([]));
    let (aso, hub) = (ix(&hosts, "aso"), ix(&hosts, "agent-server"));
    hosts.attach(aso, "s1").unwrap();
    let command = hosts.take_outbox(DIRECT).remove(0);
    let data = json!({"session": session("s1", "/p", Some("r1")),
        "runtimeInstanceId": "r1", "firstSequence": 10, "mode": "control"});
    hosts.receive(DIRECT, ok(&command["id"], "attach_session", data));

    assert_eq!(hosts.disconnected(0, "ssh: timed out".into()), None);
    assert!(hosts.list[aso].is_online());
    assert!(hosts.list[aso].attachment().is_some());
    assert!(!hosts.list[hub].is_online() && hosts.link_lost(hub));
    assert!(!hosts.link_lost(aso));
    assert_eq!(listed(&hosts).len(), 2, "the hub's sessions stay listed");

    link_hub(&mut hosts);
    assert!(hosts.list[hub].is_online());
    assert!(hosts.list[aso].attachment().is_some());
    assert_eq!(listed(&hosts).len(), 2);
}

#[test]
fn questions_waiting_for_the_hubs_supervisor_are_the_users_while_it_is_off() {
    let mut hosts = hosts();
    link_hub(&mut hosts);
    let review = question("q1", "s1", "supervisor", "2026-11-26T09:00:00Z");
    link_direct(&mut hosts, json!([review]));
    assert_eq!(hosts.inbox_count(), 0);

    hosts.disconnected(0, "ssh: timed out".into());
    // A new attempt alone does not bring the Supervisor back.
    hosts.connected(0);
    let item = hosts.inbox().remove(0);
    assert_eq!(
        (item.host_id.as_str(), item.state),
        ("aso", InboxState::Waiting)
    );
    hosts
        .answer(item.host, "q1", serde_json::Map::new())
        .unwrap();
    assert_eq!(hosts.take_outbox(DIRECT)[0]["type"], "answer_question");
    let mut other = question("q2", "s1", "supervisor", "2026-11-26T09:01:00Z");
    other["sessionId"] = json!("s1");
    let event = json!({"type": "question_updated", "revision": 2, "question": other});
    hosts.receive(DIRECT, event);
    assert_eq!(hosts.inbox_count(), 1);

    link_hub(&mut hosts);
    assert_eq!(hosts.inbox_count(), 0);
}

#[test]
fn the_hub_still_moves_this_computers_sessions_and_measures_it() {
    let mut hosts = hosts();
    link_direct(&mut hosts, json!([]));
    link_hub(&mut hosts);
    hosts.take_outbox(0);
    let aso = ix(&hosts, "aso");
    assert!(hosts.list[aso].load.is_some());
    hosts.move_session(aso, "s1", "agent-server", true).unwrap();
    let sent = hosts.take_outbox(0);
    assert_eq!(
        (&sent[0]["type"], &sent[0]["hostId"]),
        (&json!("move_session"), &json!("aso"))
    );

    hosts.disconnected(0, "ssh: timed out".into());
    assert!(hosts.list[aso].load.is_none());
    let error = hosts
        .move_session(aso, "s1", "agent-server", true)
        .unwrap_err();
    assert_eq!(error, "The hub agent-server is unreachable: ssh: timed out");
}
