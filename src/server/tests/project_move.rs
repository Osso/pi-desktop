use super::*;
use crate::server::project_move::ProjectMoveSession;

// The hub session under move: ordinary (no project), live server worker.
// A second session stays untouched so a merge can be told from a replace.
fn move_request(limits: Option<QuotaLimits>) -> ProjectMoveRequest {
    ProjectMoveRequest {
        session_id: "s1".into(),
        runtime_instance_id: "rt-1".into(),
        project_id: "beta".into(),
        limits,
    }
}

fn move_hosts() -> Hosts {
    hub(
        json!({}),
        vec![
            on("agent-server", session("s1", "/p", Some("rt-1"))),
            on("agent-server", session("s2", "/other", Some("rt-2"))),
        ],
        vec![],
    )
}

fn move_plan() -> Value {
    json!({"planId": "plan-1", "source": "/p", "destination": "/srv/projects/beta/src",
            "projectId": "beta",
            "sessions": [
                {"sessionId": "s1", "name": "Footer fix", "cwd": "/p",
                 "newCwd": "/srv/projects/beta/src", "running": true},
                {"sessionId": "s2", "name": null, "cwd": "/other",
                 "newCwd": "/other", "running": false}]})
}

fn sent_move(hosts: &mut Hosts) -> Value {
    let frames = sent(hosts);
    assert_eq!(frames.len(), 1, "{frames:?}");
    frames.into_iter().next().unwrap()
}

#[test]
fn project_move_targets_the_hub_only_and_previews_with_no_plan_id() {
    let mut hosts = move_hosts();
    let hub_ix = ix(&hosts, "agent-server");
    let spoke = ix(&hosts, "aso");
    let request = move_request(None);

    // A spoke is never a move target: nothing is queued for it.
    let error = hosts
        .project_move(spoke, request.clone(), None)
        .unwrap_err();
    assert!(error.contains("not a hub"), "{error}");
    assert!(sent(&mut hosts).is_empty());

    hosts.project_move(hub_ix, request.clone(), None).unwrap();
    let frame = sent_move(&mut hosts);
    let mut stripped = frame.clone();
    stripped.as_object_mut().unwrap().remove("hostId");
    assert_eq!(
        stripped,
        json!({"type": "preview_project_move", "sessionId": "s1",
                "runtimeInstanceId": "rt-1", "projectId": "beta", "create": false,
                "id": frame["id"]})
    );

    // A second move while this one is in flight is refused, preview or
    // confirm alike: a re-open cannot confirm a stale preview.
    let error = hosts
        .project_move(hub_ix, request.clone(), None)
        .unwrap_err();
    assert!(error.contains("already in progress"), "{error}");
    let error = hosts
        .project_move(hub_ix, request.clone(), Some("plan-1"))
        .unwrap_err();
    assert!(error.contains("already in progress"), "{error}");
    assert!(sent(&mut hosts).is_empty());

    let events = hosts.receive(0, ok(&frame["id"], "preview_project_move", move_plan()));
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::ProjectMovePreview(
                request.clone(),
                Ok(Box::new(ProjectMovePlan {
                    plan_id: "plan-1".into(),
                    source: "/p".into(),
                    destination: "/srv/projects/beta/src".into(),
                    project_id: "beta".into(),
                    sessions: vec![
                        ProjectMoveSession {
                            session_id: "s1".into(),
                            name: Some("Footer fix".into()),
                            cwd: "/p".into(),
                            new_cwd: "/srv/projects/beta/src".into(),
                            running: true,
                        },
                        ProjectMoveSession {
                            session_id: "s2".into(),
                            name: None,
                            cwd: "/other".into(),
                            new_cwd: "/other".into(),
                            running: false,
                        },
                    ],
                })),
            ),
        )]
    );
    // A preview changes nothing.
    assert_eq!(hosts.list[hub_ix].session("s1").unwrap().cwd, "/p");

    // The reply clears the gate: a new preview may go out.
    hosts.project_move(hub_ix, request, None).unwrap();
    assert_eq!(sent_move(&mut hosts)["type"], "preview_project_move");
}

#[test]
fn a_creating_move_sends_the_limit_fields_and_validates_disk() {
    let mut hosts = move_hosts();
    let hub_ix = ix(&hosts, "agent-server");
    let limits = QuotaLimits {
        disk_max_bytes: Some(250_000_000_000),
        memory_high_bytes: None,
        memory_max_bytes: Some(8_589_934_592),
    };

    let error = hosts
        .project_move(hub_ix, move_request(Some(QuotaLimits::default())), None)
        .unwrap_err();
    assert_eq!(error, "Disk limit is required");
    let error = hosts
        .project_move(
            hub_ix,
            move_request(Some(QuotaLimits {
                disk_max_bytes: Some(0),
                ..limits
            })),
            None,
        )
        .unwrap_err();
    assert_eq!(error, "Disk limit must be greater than 0");
    assert!(sent(&mut hosts).is_empty());

    hosts
        .project_move(hub_ix, move_request(Some(limits)), Some("plan-1"))
        .unwrap();
    let frame = sent_move(&mut hosts);
    assert_eq!(frame["type"], "project_move");
    assert_eq!(frame["hostId"], "agent-server");
    assert_eq!(frame["sessionId"], "s1");
    assert_eq!(frame["runtimeInstanceId"], "rt-1");
    assert_eq!(frame["projectId"], "beta");
    assert_eq!(frame["create"], true);
    assert_eq!(frame["diskMaxBytes"], 250_000_000_000u64);
    assert_eq!(frame["memoryHighBytes"], Value::Null);
    assert_eq!(frame["memoryMaxBytes"], 8_589_934_592u64);
    assert_eq!(frame["planId"], "plan-1");
}

#[test]
fn only_an_ordinary_live_main_session_may_be_previewed() {
    let mut hosts = move_hosts();
    let hub_ix = ix(&hosts, "agent-server");

    let mut managed = SessionSummary::from_value(&session("managed", "/p", Some("rt-m"))).unwrap();
    managed.project_id = Some("alpha".into());
    let mut supervisor =
        SessionSummary::from_value(&session("supervisor", "/p", Some("rt-s"))).unwrap();
    supervisor.supervisor = true;
    // A stopped session keeps its last runtime id but is not live.
    let mut stopped = SessionSummary::from_value(&session("stopped", "/p", Some("rt-e"))).unwrap();
    stopped.running = false;
    {
        let machine = &mut hosts.list[hub_ix];
        machine.sessions.push(managed);
        machine.sessions.push(supervisor);
        machine.sessions.push(stopped);
    }

    // The eligibility the row menu asks about.
    assert_eq!(
        hosts.list[hub_ix]
            .session("s1")
            .unwrap()
            .project_move_runtime(),
        Some("rt-1")
    );

    for (id, runtime) in [
        ("gone", "rt-x"),
        ("s1", "rt-stale"),
        ("managed", "rt-m"),
        ("supervisor", "rt-s"),
        ("stopped", "rt-e"),
    ] {
        let error = hosts
            .project_move(
                hub_ix,
                ProjectMoveRequest {
                    session_id: id.into(),
                    runtime_instance_id: runtime.into(),
                    project_id: "beta".into(),
                    limits: None,
                },
                None,
            )
            .unwrap_err();
        assert!(
            error.contains("ordinary live main") || !error.is_empty(),
            "{error}"
        );
        assert!(sent(&mut hosts).is_empty(), "nothing queued for {id}");
    }

    // An empty plan id never leaves as a confirm.
    let error = hosts
        .project_move(hub_ix, move_request(None), Some(""))
        .unwrap_err();
    assert_eq!(error, "A project move needs the plan it was previewed with");
    assert!(sent(&mut hosts).is_empty());

    for id in ["managed", "supervisor", "stopped"] {
        assert_eq!(
            hosts.list[hub_ix]
                .session(id)
                .unwrap()
                .project_move_runtime(),
            None,
            "{id}"
        );
    }
}

#[test]
fn confirming_merges_updated_summaries_preserving_others_and_reattaches() {
    let mut hosts = move_hosts();
    let hub_ix = ix(&hosts, "agent-server");
    let s2_before = hosts.list[hub_ix].session("s2").unwrap().clone();
    attach(&mut hosts, hub_ix, "s1", "rt-1");
    assert!(hosts.list[hub_ix].attachment().is_some());

    let request = move_request(None);
    hosts
        .project_move(hub_ix, request.clone(), Some("plan-1"))
        .unwrap();
    let frame = sent_move(&mut hosts);

    // The hub answers with every affected session's updated summary: the
    // moved session keeps its id and path but runs from the new cwd in
    // the new project under a new worker; s2 reports no change.
    let mut moved = session("s1", "/srv/projects/beta/src", Some("rt-9"));
    moved["projectId"] = json!("beta");
    let events = hosts.receive(
        0,
        ok(
            &frame["id"],
            "project_move",
            json!({"sessions": [moved, session("s2", "/other", Some("rt-2"))]}),
        ),
    );
    assert_eq!(
        events,
        [
            Event::Host(hub_ix, HostEvent::Changed),
            Event::Host(
                hub_ix,
                HostEvent::ProjectMoveFinished(request.clone(), Ok(())),
            ),
        ]
    );

    let summary = hosts.list[hub_ix].session("s1").unwrap();
    assert_eq!(summary.cwd, "/srv/projects/beta/src");
    assert_eq!(summary.project_id.as_deref(), Some("beta"));
    assert_eq!(summary.runtime_instance_id.as_deref(), Some("rt-9"));
    assert_eq!(*hosts.list[hub_ix].session("s2").unwrap(), s2_before);

    // The runtime changed under the open session: check_attachment
    // reattaches it (a new attach frame is queued for the new worker).
    assert!(hosts.list[hub_ix].attachment().is_none());
    let reattach = sent_move(&mut hosts);
    assert_eq!(reattach["type"], "attach_session");
    assert_eq!(reattach["sessionId"], "s1");
}

#[test]
fn malformed_replies_and_failures_report_through_the_move_events() {
    let mut hosts = move_hosts();
    let hub_ix = ix(&hosts, "agent-server");
    let request = move_request(None);

    // A preview without a complete plan reports an error and moves nothing.
    hosts.project_move(hub_ix, request.clone(), None).unwrap();
    let frame = sent_move(&mut hosts);
    let events = hosts.receive(
        0,
        ok(
            &frame["id"],
            "preview_project_move",
            json!({"planId": "plan-1", "source": "/p"}),
        ),
    );
    let preview_error = match events.as_slice() {
        [Event::Host(_, HostEvent::ProjectMovePreview(req, Err(error)))] => {
            assert_eq!(*req, request);
            error.clone()
        }
        other => panic!("expected one preview error, got {other:?}"),
    };
    assert_eq!(
        preview_error,
        "preview_project_move answered without a valid plan"
    );

    // A plan for another project, or one that omits the moving session,
    // is rejected instead of being shown.
    for (label, plan) in [
        ("other project", {
            let mut plan = move_plan();
            plan["projectId"] = json!("alpha");
            plan
        }),
        ("no moving session", {
            let mut plan = move_plan();
            plan["sessions"] = json!([{"sessionId": "s2", "name": null, "cwd": "/other",
                 "newCwd": "/other", "running": false}]);
            plan
        }),
    ] {
        hosts.project_move(hub_ix, request.clone(), None).unwrap();
        let frame = sent_move(&mut hosts);
        let events = hosts.receive(0, ok(&frame["id"], "preview_project_move", plan));
        let previewed_request = match events.as_slice() {
            [Event::Host(_, HostEvent::ProjectMovePreview(req, Err(_)))] => req.clone(),
            other => panic!("{label}: expected one preview error, got {other:?}"),
        };
        assert_eq!(previewed_request, request, "{label}");
    }

    // A refused preview surfaces the hub's text in the preview event.
    hosts.project_move(hub_ix, request.clone(), None).unwrap();
    let frame = sent_move(&mut hosts);
    let events = hosts.receive(
        0,
        failed(&frame["id"], "preview_project_move", "syncthing_path"),
    );
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::ProjectMovePreview(
                request.clone(),
                Err("syncthing_path (syncthing_path)".into()),
            ),
        )]
    );

    // A confirm answered without updated summaries is an error, and the
    // inventory is untouched.
    hosts
        .project_move(hub_ix, request.clone(), Some("plan-1"))
        .unwrap();
    let frame = sent_move(&mut hosts);
    let events = hosts.receive(0, ok(&frame["id"], "project_move", json!({"sessions": []})));
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::ProjectMoveFinished(
                request.clone(),
                Err("project_move answered without updated sessions".into()),
            ),
        )]
    );
    assert_eq!(hosts.list[hub_ix].session("s1").unwrap().cwd, "/p");
    assert!(
        hosts.list[hub_ix]
            .session("s1")
            .unwrap()
            .project_id
            .is_none()
    );

    // A single malformed summary rejects the whole confirm reply:
    // nothing is merged and nothing is dropped silently.
    let mut bad = session("s1", "/srv/projects/beta/src", Some("rt-9"));
    bad.as_object_mut().unwrap().remove("sessionId");
    hosts
        .project_move(hub_ix, request.clone(), Some("plan-1"))
        .unwrap();
    let frame = sent_move(&mut hosts);
    let events = hosts.receive(
        0,
        ok(&frame["id"], "project_move", json!({"sessions": [bad]})),
    );
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::ProjectMoveFinished(
                request.clone(),
                Err("project_move answered with malformed sessions".into()),
            ),
        )]
    );
    assert_eq!(hosts.list[hub_ix].session("s1").unwrap().cwd, "/p");

    // A refused confirm reports through the finished event; the gate
    // clears so the user may preview again.
    hosts
        .project_move(hub_ix, request.clone(), Some("plan-1"))
        .unwrap();
    let frame = sent_move(&mut hosts);
    let events = hosts.receive(0, failed(&frame["id"], "project_move", "plan_stale"));
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::ProjectMoveFinished(request, Err("plan_stale (plan_stale)".into()),),
        )]
    );
    hosts
        .project_move(hub_ix, move_request(None), None)
        .unwrap();
    assert_eq!(sent_move(&mut hosts)["type"], "preview_project_move");
}

#[test]
fn a_disconnect_clears_the_move_gate_without_replaying_the_request() {
    let mut hosts = move_hosts();
    let hub_ix = ix(&hosts, "agent-server");
    hosts
        .project_move(hub_ix, move_request(None), Some("plan-1"))
        .unwrap();
    let _frame = sent_move(&mut hosts);

    hosts.receive(
        0,
        json!({"type": "machine_updated", "machine": {"hostId": "agent-server", "status": "offline"}}),
    );
    let _ = sent(&mut hosts);
    hosts.receive(
        0,
        json!({"type": "machine_updated", "machine": {"hostId": "agent-server", "status": "online"}}),
    );
    // Coming back online re-lists sessions and questions only: the
    // confirming move is never replayed.
    let resent: Vec<String> = sent(&mut hosts)
        .iter()
        .filter_map(|frame| frame["type"].as_str().map(str::to_owned))
        .collect();
    assert!(
        resent
            .iter()
            .all(|kind| kind != "project_move" && kind != "preview_project_move"),
        "no replay after reconnect: {resent:?}"
    );

    // The gate itself is free again.
    hosts
        .project_move(hub_ix, move_request(None), None)
        .unwrap();
    assert_eq!(sent_move(&mut hosts)["type"], "preview_project_move");
}
