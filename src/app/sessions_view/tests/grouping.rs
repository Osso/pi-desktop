use super::host;
use crate::app::sessions_view::{Group, Selection, is_folded, project_name, session_entries};
use crate::server::{SessionSummary, Status};
use serde_json::json;
use std::collections::HashSet;

#[test]
fn sessions_list_turn_detail_uses_worker_state_and_keeps_legacy_rows() {
    let running = json!({"sessionId": "idle", "status": "running", "owner": "server",
        "lastActiveAt": "1970-01-01T00:10:00Z",
        "turn": {"busy": false, "since": "1970-01-01T00:05:00Z"}});
    let legacy = json!({"sessionId": "legacy", "status": "running", "owner": "server",
        "lastActiveAt": "1970-01-01T00:10:00Z"});
    let terminal = json!({"sessionId": "terminal", "status": "running", "owner": "external",
        "lastActiveAt": "1970-01-01T00:10:00Z"});
    let hosts = [host("aso", &[running, legacy, terminal])];
    let open = crate::server::AttachedTurn {
        host: 0,
        session_id: "idle",
        busy: true,
    };
    let entries = session_entries(&hosts, "", 600, false, None);
    assert_eq!(entries[0].detail, "idle 5m");
    assert_eq!(entries[1].detail, "now  ·  running");
    assert_eq!(entries[2].detail, "now  ·  running in a terminal");

    let entries = session_entries(&hosts, "", 600, false, Some(open));
    assert_eq!(entries[0].detail, "working");
    assert_eq!(entries[1].detail, "now  ·  running");
}

#[test]
fn groups_by_machine_then_project_newest_started_first_and_filters_by_every_word() {
    let hosts = [
        host(
            "aso",
            &[
                json!({"sessionId": "a1", "name": "Footer fix", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-11-01T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-01T00:00:00Z"}),
                json!({"sessionId": "a2", "firstMessage": "deploy the hub", "cwd": "/p/pi", "status": "running", "owner": "server", "runtimeInstanceId": "r", "sessionPath": "/s/2026-11-02T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-02T00:00:00Z"}),
                json!({"sessionId": "a3", "name": "Theme", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-11-05T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-05T00:00:00Z"}),
            ],
        ),
        host(
            "laptop",
            &[
                json!({"sessionId": "l1", "name": "Sidebar", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-11-03T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-03T00:00:00Z"}),
                json!({"sessionId": "l2", "name": "Notes", "cwd": "/p/notes", "status": "ended", "sessionPath": "/s/2026-11-04T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-04T00:00:00Z"}),
            ],
        ),
        host(
            "agent-server",
            &[
                json!({"sessionId": "s1", "name": "Relay", "cwd": "/home/osso/Repos/pi", "status": "ended", "sessionPath": "/s/2026-11-06T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-06T00:00:00Z"}),
            ],
        ),
    ];
    let now = 1_795_000_000;
    let all = session_entries(&hosts, "", now, false, None);
    let order: Vec<_> = all
        .iter()
        .map(|e| (e.machine.as_str(), e.cwd.as_str(), e.session_id.as_str()))
        .collect();
    // Machines keep their order. In aso, /p/desk (started 11-05) comes
    // before /p/pi (11-02).
    assert_eq!(
        order,
        [
            ("aso", "/p/desk", "a3"),
            ("aso", "/p/desk", "a1"),
            ("aso", "/p/pi", "a2"),
            ("laptop", "/p/notes", "l2"),
            ("laptop", "/p/desk", "l1"),
            ("agent-server", "/home/osso/Repos/pi", "s1"),
        ]
    );
    assert_eq!(all[2].host, 0);
    assert_eq!(all[2].label, "deploy the hub");
    assert!(all[2].running);
    assert!(all[2].detail.ends_with("running"));
    let desk: Vec<_> = session_entries(&hosts, "DESK laptop", now, false, None)
        .into_iter()
        .map(|e| e.session_id)
        .collect();
    assert_eq!(desk, ["l1"]);
    assert_eq!(project_name("/home/osso/Repos/pi"), "pi");
    assert_eq!(project_name("/"), "/");
}

#[test]
fn the_archived_list_has_only_archived_sessions_grouped_and_filtered_the_same_way() {
    let summary = |s: serde_json::Value| SessionSummary::from_value(&s).unwrap();
    let mut aso = host(
        "aso",
        &[
            json!({"sessionId": "a1", "name": "Footer fix", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-11-01T00-00-00Z_X.jsonl", "lastActiveAt": "2026-11-01T00:00:00Z"}),
        ],
    );
    aso.archived = vec![
        summary(
            json!({"sessionId": "x1", "name": "Old theme", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-10-01T00-00-00Z_X.jsonl", "lastActiveAt": "2026-10-01T00:00:00Z"}),
        ),
        summary(
            json!({"sessionId": "x2", "firstMessage": "relay notes", "cwd": "/p/pi", "status": "ended", "sessionPath": "/s/2026-10-03T00-00-00Z_X.jsonl", "lastActiveAt": "2026-10-03T00:00:00Z"}),
        ),
    ];
    let mut laptop = host("laptop", &[]);
    laptop.archived = vec![summary(
        json!({"sessionId": "y1", "name": "Old sidebar", "cwd": "/p/desk", "status": "ended", "sessionPath": "/s/2026-10-05T00-00-00Z_X.jsonl", "lastActiveAt": "2026-10-05T00:00:00Z"}),
    )];
    let hosts = [aso, laptop];
    let now = 1_795_000_000;
    let archived = session_entries(&hosts, "", now, true, None);
    let order: Vec<_> = archived
        .iter()
        .map(|e| (e.machine.as_str(), e.cwd.as_str(), e.session_id.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            ("aso", "/p/pi", "x2"),
            ("aso", "/p/desk", "x1"),
            ("laptop", "/p/desk", "y1"),
        ]
    );
    assert!(
        archived
            .iter()
            .all(|e| e.detail.ends_with("archived") && !e.running)
    );
    assert_eq!(archived[0].label, "relay notes");
    let old: Vec<_> = session_entries(&hosts, "old desk", now, true, None)
        .into_iter()
        .map(|e| e.session_id)
        .collect();
    assert_eq!(old, ["x1", "y1"]);
    // Back to the active list: no archived session in it.
    let active: Vec<_> = session_entries(&hosts, "", now, false, None)
        .into_iter()
        .map(|e| e.session_id)
        .collect();
    assert_eq!(active, ["a1"]);
}

#[test]
fn filtered_project_order_uses_matching_sessions_and_preserves_ties() {
    let session = |id: &str, year: u16, name: &str, cwd: &str| {
        json!({
            "sessionId": id, "sessionPath": format!("/s/{year}-01-01T00-00-00Z_{id}.jsonl"), "name": name, "cwd": cwd
        })
    };
    let machines = [host(
        "laptop",
        &[
            session("a-new", 2026, "Other", "/a"),
            session("z-first", 2025, "Review", "/z"),
            session("a-old", 2024, "Review", "/a"),
            session("z-second", 2025, "Review", "/z"),
        ],
    )];
    let ids = |query| {
        session_entries(&machines, query, 0, false, None)
            .into_iter()
            .map(|row| row.session_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids("  "), ["a-new", "a-old", "z-first", "z-second"]);
    assert_eq!(ids("REVIEW lap"), ["z-first", "z-second", "a-old"]);
}

#[test]
fn this_computer_comes_first_then_the_hub_order() {
    let session = |id: &str| {
        json!({"sessionId": id, "name": id, "cwd": "/p", "status": "ended",
               "sessionPath": format!("/s/2026-11-01T00-00-00Z_{id}.jsonl"),
               "lastActiveAt": "2026-11-01T00:00:00Z"})
    };
    let mut hosts = [
        host("agent-server", &[session("s1")]),
        host("laptop", &[session("l1")]),
        host("aso", &[session("a1")]),
    ];
    hosts[2].local = true;
    let machines: Vec<_> = session_entries(&hosts, "", 1_795_000_000, false, None)
        .into_iter()
        .map(|e| e.machine)
        .collect();
    assert_eq!(machines, ["aso", "agent-server", "laptop"]);
}

#[test]
fn activity_does_not_reorder_the_list_and_the_selection_follows_its_session() {
    let session = |id: &str, started: &str, active: &str| {
        json!({"sessionId": id, "name": id, "cwd": "/p", "status": "ended",
               "sessionPath": format!("/s/{started}_{id}.jsonl"), "lastActiveAt": active})
    };
    let now = 1_795_000_000;
    let mut hosts = [host(
        "aso",
        &[
            session("a", "2026-11-03T00-00-00", "2026-11-03T00:00:00Z"),
            session("b", "2026-11-02T00-00-00", "2026-11-02T00:00:00Z"),
            session("c", "2026-11-01T00-00-00", "2026-11-01T00:00:00Z"),
        ],
    )];
    let ids = |hosts: &[_]| -> Vec<String> {
        session_entries(hosts, "", now, false, None)
            .into_iter()
            .map(|e| e.session_id)
            .collect()
    };
    assert_eq!(ids(&hosts), ["a", "b", "c"]);
    let entries = session_entries(&hosts, "", now, false, None);
    let mut selection = Selection::default();
    // Down to "b".
    selection.select(&entries, selection.index(&entries) + 1);
    // "c" becomes the most recently active: the order stays.
    hosts[0].sessions[2] =
        SessionSummary::from_value(&session("c", "2026-11-01T00-00-00", "2026-11-04T00:00:00Z"))
            .unwrap();
    assert_eq!(ids(&hosts), ["a", "b", "c"]);
    // A new session starts: it goes first and the selection stays on "b".
    hosts[0].sessions.push(
        SessionSummary::from_value(&session("d", "2026-11-05T00-00-00", "2026-11-05T00:00:00Z"))
            .unwrap(),
    );
    let entries = session_entries(&hosts, "", now, false, None);
    assert_eq!(ids(&hosts), ["d", "a", "b", "c"]);
    assert_eq!(entries[selection.index(&entries)].session_id, "b");
    // "b" is deleted: the selection keeps its place, clamped, and Up moves at once.
    hosts[0].sessions.retain(|s| s.session_id != "b");
    let entries = session_entries(&hosts, "", now, false, None);
    // "b" was selected as the second row: "a" is the second row now.
    assert_eq!(entries[selection.index(&entries)].session_id, "a");
    selection.select(&entries, selection.index(&entries).saturating_sub(1));
    assert_eq!(entries[selection.index(&entries)].session_id, "d");
}

#[test]
fn a_folded_machine_or_project_hides_its_sessions() {
    let session =
        |id: &str, cwd: &str| json!({"sessionId": id, "name": id, "cwd": cwd, "status": "ended"});
    let hosts = [
        host("aso", &[session("a1", "/p/desk"), session("a2", "/p/pi")]),
        host("laptop", &[session("l1", "/p/desk")]),
    ];
    let entries = session_entries(&hosts, "", 1_795_000_000, false, None);
    let shown = |folded: &HashSet<Group>| -> Vec<&str> {
        entries
            .iter()
            .filter(|e| !is_folded(folded, e))
            .map(|e| e.session_id.as_str())
            .collect()
    };
    let mut folded = HashSet::new();
    assert_eq!(shown(&folded), ["a1", "a2", "l1"]);
    // aso's /p/desk only: laptop's /p/desk stays.
    folded.insert(("aso".to_owned(), Some("/p/desk".to_owned())));
    assert_eq!(shown(&folded), ["a2", "l1"]);
    folded.insert(("laptop".to_owned(), None));
    assert_eq!(shown(&folded), ["a2"]);
    folded.clear();
    folded.insert(("aso".to_owned(), None));
    assert_eq!(shown(&folded), ["l1"]);
}

#[test]
fn an_offline_machine_starts_folded_and_a_click_unfolds_it() {
    let session = |id: &str| json!({"sessionId": id, "name": id, "cwd": "/p", "status": "ended"});
    let mut laptop = host("laptop", &[session("l1")]);
    laptop.status = Status::Offline("not linked".into());
    let hosts = [host("aso", &[session("a1")]), laptop];
    let entries = session_entries(&hosts, "", 1_795_000_000, false, None);
    let shown = |toggled: &HashSet<Group>| -> Vec<&str> {
        entries
            .iter()
            .filter(|e| !is_folded(toggled, e))
            .map(|e| e.session_id.as_str())
            .collect()
    };
    let mut toggled = HashSet::new();
    assert_eq!(shown(&toggled), ["a1"]);
    toggled.insert(("laptop".to_owned(), None));
    assert_eq!(shown(&toggled), ["a1", "l1"]);
}

#[test]
fn a_session_name_match_comes_before_directory_matches() {
    let session = |id: &str, name: &str, cwd: &str| json!({"sessionId": id, "name": name, "cwd": cwd, "status": "ended"});
    let hosts = [
        host(
            "aso",
            &[
                session("enpass", "Enpass", "/Projects/desktop-apps/enpass"),
                session(
                    "email",
                    "Email Client",
                    "/Projects/desktop-apps/email-client",
                ),
            ],
        ),
        host(
            "agent-server",
            &[
                session("pi-desktop", "Pi Desktop", "/home/osso/pi-desktop/src"),
                session("prefix", "Desk lamp", "/home/osso/lamp"),
            ],
        ),
    ];
    let ids = |query| {
        session_entries(&hosts, query, 0, false, None)
            .into_iter()
            .map(|entry| entry.session_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids("desk"), ["prefix", "pi-desktop", "email", "enpass"]);
    assert_eq!(ids("Desktop pi")[0], "pi-desktop");
}
