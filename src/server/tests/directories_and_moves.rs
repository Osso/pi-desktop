use super::*;

#[test]
fn list_directory_goes_to_its_machine_and_answers_with_the_subdirectories() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let aso = ix(&hosts, "aso");
    hosts.list_directory(aso, "/home/ana/").unwrap();
    let command = sent(&mut hosts).remove(0);
    assert_eq!(
        (&command["type"], &command["hostId"], &command["path"]),
        (
            &json!("list_directory"),
            &json!("aso"),
            &json!("/home/ana/")
        )
    );
    let entries = json!({"entries": [
        {"name": ".config", "dir": true},
        {"name": "Projects", "dir": true},
        {"name": "notes.txt", "dir": false},
    ]});
    assert_eq!(
        hosts.receive(0, on("aso", ok(&command["id"], "list_directory", entries))),
        [Event::Host(
            aso,
            HostEvent::Listed {
                path: "/home/ana/".into(),
                dirs: vec![".config".into(), "Projects".into()]
            }
        )]
    );

    // A path typed halfway does not exist: no subdirectories, no notice.
    hosts.list_directory(aso, "/home/ana/Pro/").unwrap();
    let command = sent(&mut hosts).remove(0);
    let missing = json!({"type": "response", "id": command["id"], "command": "list_directory",
            "success": false, "hostId": "aso", "error": {"code": "not_found", "message": "No such directory"}});
    assert_eq!(
        hosts.receive(0, missing),
        [Event::Host(
            aso,
            HostEvent::Listed {
                path: "/home/ana/Pro/".into(),
                dirs: vec![]
            }
        )]
    );

    let laptop = ix(&hosts, "travel-laptop");
    assert!(hosts.list_directory(laptop, "/").is_err(), "offline");
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn move_session_goes_to_the_sessions_machine_plans_then_moves_it_off() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("rt-1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    hosts.move_session(aso, "s1", "agent-server", true).unwrap();
    let command = sent(&mut hosts).remove(0);
    let mut frame = command.clone();
    frame.as_object_mut().unwrap().remove("id");
    assert_eq!(
        frame,
        json!({"type": "move_session", "hostId": "aso", "sessionId": "s1",
                "toHostId": "agent-server", "dryRun": true})
    );
    let plan = json!({"dryRun": true, "sessionId": "s1", "name": "Footer fix", "fromHostId": "aso",
            "toHostId": "agent-server", "cwd": "/p", "mode": "full", "bytes": 4096,
            "folder": {"action": "clone", "origin": "git@github.com:o/p.git", "branch": "main", "repoPath": "/p"}});
    let planned = SessionMove {
        session_id: "s1".into(),
        name: Some("Footer fix".into()),
        to: "agent-server".into(),
        cwd: "/p".into(),
        tail: false,
        bytes: 4096,
        folder: FolderAction::Clone {
            origin: "git@github.com:o/p.git".into(),
            branch: "main".into(),
            repo_path: "/p".into(),
        },
        folder_message: None,
        archived_on: None,
    };
    assert_eq!(
        hosts.receive(0, on("aso", ok(&command["id"], "move_session", plan))),
        [Event::Host(
            aso,
            HostEvent::MovePlanned(Box::new(planned.clone()))
        )]
    );
    assert!(
        hosts.list[aso].session("s1").is_some(),
        "a plan moves nothing"
    );

    hosts
        .move_session(aso, "s1", "agent-server", false)
        .unwrap();
    let command = sent(&mut hosts).remove(0);
    assert_eq!(command["dryRun"], false);
    let moved = json!({"sessionId": "s1", "name": "Footer fix", "fromHostId": "aso",
            "toHostId": "agent-server", "cwd": "/p", "mode": "tail", "bytes": 60_000_000,
            "folder": {"action": "existing", "message": "Uses the existing folder /p."},
            "targetSessionPath": "/home/osso/.config/pi/agent/sessions/--p--/s1.jsonl",
            "archivedOn": "aso", "archivedPath": "/home/ana/s1.jsonl.zst"});
    let events = hosts.receive(0, on("aso", ok(&command["id"], "move_session", moved)));
    let result = SessionMove {
        tail: true,
        bytes: 60_000_000,
        folder: FolderAction::Existing,
        folder_message: Some("Uses the existing folder /p.".into()),
        archived_on: Some("aso".into()),
        ..planned
    };
    assert_eq!(
        events,
        [
            Event::Host(aso, HostEvent::Moved(Box::new(result))),
            Event::Host(aso, HostEvent::Changed)
        ]
    );
    assert!(hosts.list[aso].session("s1").is_none(), "archived on aso");
}

#[test]
fn a_move_reply_without_a_plan_keeps_the_source_session_listed() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("rt-1")))],
        vec![],
    );
    let source = ix(&hosts, "aso");
    hosts
        .move_session(source, "s1", "agent-server", false)
        .unwrap();
    let command = sent(&mut hosts).remove(0);
    let events = hosts.receive(0, on("aso", ok(&command["id"], "move_session", json!({}))));
    assert_eq!(
        events,
        [Event::Host(
            source,
            HostEvent::Failed("move_session answered without a plan".into())
        )]
    );
    assert!(hosts.list[source].session("s1").is_some());
}

#[test]
fn a_refused_move_is_a_notice_naming_both_machines_and_the_reason() {
    let mut hosts = hub(
        json!({}),
        vec![on("aso", session("s1", "/p", Some("rt-1")))],
        vec![],
    );
    let aso = ix(&hosts, "aso");
    hosts.move_session(aso, "s1", "agent-server", true).unwrap();
    let command = sent(&mut hosts).remove(0);
    let refused = json!({"type": "response", "id": command["id"], "command": "move_session",
            "success": false, "hostId": "aso",
            "error": {"code": "not_idle", "message": "Only an idle session can move: a turn is running."}});
    assert_eq!(
            hosts.receive(0, refused),
            [Event::Host(
                aso,
                HostEvent::Failed(
                    "Could not move the session from aso to agent-server: Only an idle session can move: a turn is running. (not_idle)"
                        .into()
                )
            )]
        );
    assert!(hosts.list[aso].session("s1").is_some());
    assert!(
        hosts
            .move_session(aso, "gone", "agent-server", true)
            .is_err()
    );
    let laptop = ix(&hosts, "travel-laptop");
    assert!(
        hosts.move_session(laptop, "s1", "aso", true).is_err(),
        "offline"
    );
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn each_folder_action_reads_as_one_sentence() {
    let clone = FolderAction::Clone {
        origin: "git@github.com:o/p.git".into(),
        branch: "main".into(),
        repo_path: "/src/p".into(),
    };
    let worktree = FolderAction::Worktree {
        origin: "git@github.com:o/p.git".into(),
        branch: "feature".into(),
        repo_path: "/src/p".into(),
    };
    assert_eq!(
        [
            FolderAction::Existing,
            FolderAction::Create,
            clone,
            worktree
        ]
        .map(|action| action.describe("/src/p-wt", "aso")),
        [
            "aso has the folder /src/p-wt: the session uses it.",
            "aso has no folder /src/p-wt: it is created, empty.",
            "aso has no folder /src/p-wt: it clones git@github.com:o/p.git to /src/p and checks out main.",
            "aso has no folder /src/p-wt: it adds the worktree on branch feature to /src/p (cloned from git@github.com:o/p.git when missing).",
        ]
    );
}
