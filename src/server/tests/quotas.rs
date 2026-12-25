use super::*;

fn quota_project(disk_max: Option<u64>, memory_high: Option<u64>) -> Value {
    json!({"projectId": "alpha", "uid": 1001, "diskUsedBytes": 107374182400u64,
            "diskMaxBytes": disk_max, "memoryCurrentBytes": 1610612736u64,
            "memoryWorkingBytes": 2147483648u64, "memoryHighBytes": memory_high,
            "memoryMaxBytes": 8589934592u64})
}

fn quota_data(disk_max: Option<u64>) -> Value {
    json!({"projects": [quota_project(disk_max, Some(4294967296))]})
}

fn account_quota(user: &str, uid: Value, used: u64, disk_max: Value) -> Value {
    json!({"user": user, "uid": uid, "diskUsedBytes": used, "diskMaxBytes": disk_max,
            "memoryCurrentBytes": 37048320u64, "memoryWorkingBytes": 29040640u64,
            "memoryHighBytes": 6442450944u64, "memoryMaxBytes": 8589934592u64})
}

fn list_reply(hosts: &mut Hosts, hub_ix: usize, data: Value) {
    hosts.list_project_quotas(hub_ix).unwrap();
    let [request]: [Value; 1] = sent(hosts).try_into().unwrap();
    assert_eq!(request["type"], "list_project_quotas");
    hosts.receive(0, ok(&request["id"], "list_project_quotas", data));
}

fn account_data(disk_max: u64) -> Value {
    let mut data = quota_data(Some(200_000_000_000));
    data["accountQuotas"] = json!([account_quota(
        "allison",
        json!(1001),
        107374182400u64,
        json!(disk_max)
    )]);
    data
}

#[test]
fn project_quotas_target_the_hub_only_and_spokes_are_rejected() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let hub_ix = ix(&hosts, "agent-server");
    let spoke = ix(&hosts, "aso");
    assert!(hosts.is_hub(hub_ix) && !hosts.is_hub(spoke));

    // A spoke is never a quota target: no frame is queued for it.
    let error = hosts.list_project_quotas(spoke).unwrap_err();
    assert!(error.contains("not a hub"), "{error}");
    let error = hosts
        .set_project_quota(spoke, "alpha", Some(250_000_000_000), None, None)
        .unwrap_err();
    assert!(error.contains("not a hub"), "{error}");
    assert!(sent(&mut hosts).is_empty());

    assert!(matches!(
        hosts.list[hub_ix].quotas,
        ProjectQuotaList::Loading
    ));
    hosts.list_project_quotas(hub_ix).unwrap();
    let frames = sent(&mut hosts);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["type"], "list_project_quotas");
    assert_eq!(frames[0]["hostId"], "agent-server");
    assert!(
        frames[0].get("sessionId").is_none(),
        "quotas need no active session: {frames:?}"
    );

    hosts.receive(
        0,
        ok(
            &frames[0]["id"],
            "list_project_quotas",
            quota_data(Some(214748364800)),
        ),
    );
    assert_eq!(
        hosts.list[hub_ix].quotas,
        ProjectQuotaList::Available(vec![ProjectQuota {
            project_id: "alpha".into(),
            uid: "1001".into(),
            disk_used_bytes: 107374182400,
            disk_max_bytes: Some(214748364800),
            memory_current_bytes: 1610612736,
            memory_working_bytes: 2147483648,
            memory_high_bytes: Some(4294967296),
            memory_max_bytes: Some(8589934592),
        }])
    );
    assert!(
        matches!(hosts.list[spoke].quotas, ProjectQuotaList::Loading),
        "the spoke inventory stays untouched"
    );

    hosts
        .set_project_quota(
            hub_ix,
            "alpha",
            Some(250_000_000_000),
            None,
            Some(8589934592),
        )
        .unwrap();
    let frames = sent(&mut hosts);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["type"], "set_project_quota");
    assert_eq!(frames[0]["hostId"], "agent-server");
    assert_eq!(frames[0]["projectId"], "alpha");
    assert_eq!(frames[0]["diskMaxBytes"], 250_000_000_000u64);
    assert_eq!(frames[0]["memoryHighBytes"], Value::Null);
    assert_eq!(frames[0]["memoryMaxBytes"], 8589934592u64);
    assert!(
        frames[0].get("sessionId").is_none(),
        "set needs no active session: {frames:?}"
    );

    let events = hosts.receive(
        0,
        ok(
            &frames[0]["id"],
            "set_project_quota",
            quota_data(Some(250_000_000_000)),
        ),
    );
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::ProjectQuotaSet {
                project_id: "alpha".into(),
                result: Ok(()),
            }
        )]
    );
}

#[test]
fn quota_write_requires_the_edited_project_in_the_readback() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let hub_ix = ix(&hosts, "agent-server");
    hosts.list_project_quotas(hub_ix).unwrap();
    let list = sent(&mut hosts).remove(0);
    hosts.receive(
        0,
        ok(
            &list["id"],
            "list_project_quotas",
            quota_data(Some(200_000_000_000)),
        ),
    );
    hosts
        .set_project_quota(hub_ix, "alpha", Some(250_000_000_000), None, None)
        .unwrap();
    let set = sent(&mut hosts).remove(0);
    let events = hosts.receive(
        0,
        ok(&set["id"], "set_project_quota", json!({"projects":[]})),
    );
    assert!(matches!(
        events.as_slice(),
        [Event::Host(
            _,
            HostEvent::ProjectQuotaSet { result: Err(_), .. }
        )]
    ));
}

#[test]
fn project_quota_failures_mark_inventory_unavailable_and_report_set_errors() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let hub_ix = ix(&hosts, "agent-server");

    hosts.list_project_quotas(hub_ix).unwrap();
    let request = sent(&mut hosts).remove(0);
    hosts.receive(
        0,
        failed(&request["id"], "list_project_quotas", "unknown_command"),
    );
    assert!(matches!(
        hosts.list[hub_ix].quotas,
        ProjectQuotaList::Unavailable
    ));

    hosts.list_project_quotas(hub_ix).unwrap();
    let request = sent(&mut hosts).remove(0);
    hosts.receive(
        0,
        ok(
            &request["id"],
            "list_project_quotas",
            json!({"projects": [{"projectId": "alpha"}]}),
        ),
    );
    assert!(
        matches!(hosts.list[hub_ix].quotas, ProjectQuotaList::Unavailable),
        "a malformed project entry must not parse partially"
    );

    let error = hosts
        .set_project_quota(hub_ix, "alpha", Some(250_000_000_000), None, None)
        .unwrap_err();
    assert!(error.contains("not listed"), "{error}");
    assert!(sent(&mut hosts).is_empty());

    hosts.list_project_quotas(hub_ix).unwrap();
    let request = sent(&mut hosts).remove(0);
    hosts.receive(
        0,
        ok(&request["id"], "list_project_quotas", quota_data(None)),
    );
    assert!(matches!(
        hosts.list[hub_ix].quotas,
        ProjectQuotaList::Available(_)
    ));
    let error = hosts
        .set_project_quota(hub_ix, "alpha", Some(0), None, None)
        .unwrap_err();
    assert_eq!(error, "Disk limit must be greater than 0");
    assert!(sent(&mut hosts).is_empty());

    hosts
        .set_project_quota(hub_ix, "alpha", Some(250_000_000_000), None, None)
        .unwrap();
    let request = sent(&mut hosts).remove(0);
    let events = hosts.receive(
        0,
        failed(&request["id"], "set_project_quota", "quota_rejected"),
    );
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::ProjectQuotaSet {
                project_id: "alpha".into(),
                result: Err("quota_rejected (quota_rejected)".into()),
            }
        )]
    );

    hosts.receive(
        0,
        json!({"type": "machine_updated", "machine": {"hostId": "agent-server", "status": "offline"}}),
    );
    let error = hosts.list_project_quotas(hub_ix).unwrap_err();
    assert!(error.contains("offline"), "{error}");
    let error = hosts
        .set_project_quota(hub_ix, "alpha", Some(250_000_000_000), None, None)
        .unwrap_err();
    assert!(error.contains("offline"), "{error}");
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn create_project_targets_the_hub_only_and_reuses_the_quota_reply() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let hub_ix = ix(&hosts, "agent-server");
    let spoke = ix(&hosts, "aso");
    let limits = QuotaLimits {
        disk_max_bytes: Some(250_000_000_000),
        memory_high_bytes: None,
        memory_max_bytes: Some(8_589_934_592),
    };

    // A spoke is never a project target: no frame is queued for it.
    let error = hosts.create_project(spoke, "beta", limits).unwrap_err();
    assert!(error.contains("not a hub"), "{error}");
    let error = hosts.start_project_session(spoke, "beta").unwrap_err();
    assert!(error.contains("not a hub"), "{error}");
    assert!(sent(&mut hosts).is_empty());

    // A disk limit is required; the project need not be listed first.
    let error = hosts
        .create_project(hub_ix, "beta", QuotaLimits::default())
        .unwrap_err();
    assert_eq!(error, "Disk limit is required");
    let error = hosts
        .create_project(
            hub_ix,
            "beta",
            QuotaLimits {
                disk_max_bytes: Some(0),
                ..limits
            },
        )
        .unwrap_err();
    assert_eq!(error, "Disk limit must be greater than 0");
    assert!(sent(&mut hosts).is_empty());

    hosts.create_project(hub_ix, "beta", limits).unwrap();
    let frames = sent(&mut hosts);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["type"], "create_project");
    assert_eq!(frames[0]["hostId"], "agent-server");
    assert_eq!(frames[0]["projectId"], "beta");
    assert_eq!(frames[0]["diskMaxBytes"], 250_000_000_000u64);
    assert_eq!(frames[0]["memoryHighBytes"], Value::Null);
    assert_eq!(frames[0]["memoryMaxBytes"], 8_589_934_592u64);

    let mut created = quota_project(Some(250_000_000_000), None);
    created["projectId"] = json!("beta");
    let events = hosts.receive(
        0,
        ok(
            &frames[0]["id"],
            "create_project",
            json!({"projects": [created]}),
        ),
    );
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::ProjectQuotaSet {
                project_id: "beta".into(),
                result: Ok(()),
            }
        )]
    );
    assert_eq!(
        hosts.list[hub_ix]
            .quotas
            .iter()
            .map(|project| project.project_id.as_str())
            .collect::<Vec<_>>(),
        ["beta"]
    );

    hosts.create_project(hub_ix, "gamma", limits).unwrap();
    let request = sent(&mut hosts).remove(0);
    let events = hosts.receive(
        0,
        failed(&request["id"], "create_project", "quota_rejected"),
    );
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::ProjectQuotaSet {
                project_id: "gamma".into(),
                result: Err("quota_rejected (quota_rejected)".into()),
            }
        )]
    );
}

#[test]
fn start_project_session_sends_no_cwd_and_the_start_reply_opens_it() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let hub_ix = ix(&hosts, "agent-server");
    hosts.start_project_session(hub_ix, "beta").unwrap();
    let frames = sent(&mut hosts);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["type"], "start_session");
    assert_eq!(frames[0]["hostId"], "agent-server");
    assert_eq!(frames[0]["projectId"], "beta");
    assert!(frames[0].get("cwd").is_none(), "no cwd: {frames:?}");
    assert!(
        frames[0].get("resumeSessionId").is_none(),
        "no resume: {frames:?}"
    );

    let mut started = session("s1", "/srv/projects/beta", Some("rt-1"));
    started["projectId"] = json!("beta");
    let events = hosts.receive(
        0,
        ok(
            &frames[0]["id"],
            "start_session",
            json!({"session": started}),
        ),
    );
    assert_eq!(
        events,
        [
            Event::Host(hub_ix, HostEvent::Changed),
            Event::Host(
                hub_ix,
                HostEvent::Started {
                    session_id: "s1".into(),
                    text: None,
                }
            ),
        ]
    );
    let summary = hosts.list[hub_ix]
        .session("s1")
        .expect("the started session is listed");
    assert_eq!(summary.project_id.as_deref(), Some("beta"));

    hosts.start_project_session(hub_ix, "beta").unwrap();
    let request = sent(&mut hosts).remove(0);
    let events = hosts.receive(0, failed(&request["id"], "start_session", "launch_failed"));
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::StartFailed(
                "Could not start a session on agent-server: launch_failed (launch_failed)".into(),
            )
        )]
    );
}

#[test]
fn account_quotas_parse_beside_projects_and_clear_on_unavailable() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let hub_ix = ix(&hosts, "agent-server");
    assert!(hosts.list[hub_ix].account_quotas.is_empty());

    list_reply(&mut hosts, hub_ix, account_data(214748364800));
    assert_eq!(
        hosts.list[hub_ix].account_quotas,
        [AccountQuota {
            user: "allison".into(),
            uid: "1001".into(),
            disk_used_bytes: 107374182400,
            disk_max_bytes: Some(214748364800),
            data_disk: None,
            memory_current_bytes: 37048320,
            memory_working_bytes: 29040640,
            memory_high_bytes: Some(6442450944),
            memory_max_bytes: Some(8589934592),
        }]
    );

    // A null limit reads as no hard limit, and a string uid stays as sent.
    let mut data = quota_data(Some(200_000_000_000));
    data["accountQuotas"] = json!([account_quota("allison", json!("1001"), 1, Value::Null)]);
    list_reply(&mut hosts, hub_ix, data);
    assert_eq!(
        hosts.list[hub_ix].account_quotas,
        [AccountQuota {
            user: "allison".into(),
            uid: "1001".into(),
            disk_used_bytes: 1,
            disk_max_bytes: None,
            data_disk: None,
            memory_current_bytes: 37048320,
            memory_working_bytes: 29040640,
            memory_high_bytes: Some(6442450944),
            memory_max_bytes: Some(8589934592),
        }]
    );

    // A zero diskMaxBytes is not null: the row is malformed, so the
    // whole list clears (never a zero limit read from a bad value).
    let mut data = quota_data(Some(200_000_000_000));
    data["accountQuotas"] = json!([account_quota("allison", json!(1001), 1, json!(0))]);
    list_reply(&mut hosts, hub_ix, data);
    assert!(
        matches!(hosts.list[hub_ix].quotas, ProjectQuotaList::Available(_)),
        "the projects still parse"
    );
    assert!(
        hosts.list[hub_ix].account_quotas.is_empty(),
        "a zero diskMaxBytes clears, not a zero-limit row"
    );

    // A malformed account row likewise clears, never a partial list.
    list_reply(&mut hosts, hub_ix, account_data(214748364800));
    assert_eq!(hosts.list[hub_ix].account_quotas.len(), 1);
    let mut data = quota_data(Some(200_000_000_000));
    data["accountQuotas"] = json!([{"user": "allison"}]);
    list_reply(&mut hosts, hub_ix, data);
    assert!(
        hosts.list[hub_ix].account_quotas.is_empty(),
        "a malformed account list clears, not keeps stale rows"
    );

    // A failure makes the whole inventory unavailable, accounts included.
    list_reply(&mut hosts, hub_ix, account_data(214748364800));
    assert_eq!(hosts.list[hub_ix].account_quotas.len(), 1);
    hosts.list_project_quotas(hub_ix).unwrap();
    let request = sent(&mut hosts).remove(0);
    hosts.receive(
        0,
        failed(&request["id"], "list_project_quotas", "unknown_command"),
    );
    assert!(matches!(
        hosts.list[hub_ix].quotas,
        ProjectQuotaList::Unavailable
    ));
    assert!(
        hosts.list[hub_ix].account_quotas.is_empty(),
        "unavailable clears account quotas"
    );

    // A reply without accountQuotas clears the rows (no fallback to
    // earlier rows); the project write still confirms.
    list_reply(&mut hosts, hub_ix, account_data(214748364800));
    assert_eq!(hosts.list[hub_ix].account_quotas.len(), 1);
    list_reply(&mut hosts, hub_ix, quota_data(Some(200_000_000_000)));
    assert!(hosts.list[hub_ix].account_quotas.is_empty());

    // Start with a populated account list so the write must clear it too.
    list_reply(&mut hosts, hub_ix, account_data(214748364800));
    assert_eq!(hosts.list[hub_ix].account_quotas.len(), 1);
    hosts
        .set_project_quota(hub_ix, "alpha", Some(250_000_000_000), None, None)
        .unwrap();
    let set = sent(&mut hosts).remove(0);
    let events = hosts.receive(
        0,
        ok(
            &set["id"],
            "set_project_quota",
            quota_data(Some(250_000_000_000)),
        ),
    );
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::ProjectQuotaSet {
                project_id: "alpha".into(),
                result: Ok(()),
            }
        )]
    );
    assert!(
        hosts.list[hub_ix].account_quotas.is_empty(),
        "a write reply without accountQuotas clears the rows"
    );
}

#[test]
fn account_quota_write_gates_and_verifies_the_kib_ceiling_readback() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let hub_ix = ix(&hosts, "agent-server");
    let spoke = ix(&hosts, "aso");
    let other = hosts.add_account("allison@agent-server");
    link_account(
        &mut hosts,
        other,
        "agent-server",
        json!([{"hostId": "agent-server", "status": "online"}]),
        json!([]),
    );
    let other_hub = hosts
        .list
        .iter()
        .position(|machine| machine.account == other && machine.host_id == "agent-server")
        .expect("the second account lists its own agent-server");
    assert_eq!(hosts.list[other_hub].account, other);
    assert_eq!(hosts.accounts[other].user(), "allison");
    assert_eq!(hosts.accounts[0].user(), "agent-server");

    list_reply(&mut hosts, hub_ix, account_data(214748364800));

    // Spokes and the second account's hub are never account targets.
    for target in [spoke, other_hub] {
        let error = hosts
            .set_account_quota(target, "allison", 250_000_000_000)
            .unwrap_err();
        assert!(
            error.contains("primary hub") || error.contains("not a hub"),
            "{error}"
        );
    }
    assert!(
        hosts.take_outbox(other).is_empty(),
        "no frame queued for the second account"
    );
    let error = hosts
        .set_account_quota(hub_ix, "oscar", 250_000_000_000)
        .unwrap_err();
    assert!(error.contains("not listed"), "{error}");
    let error = hosts.set_account_quota(hub_ix, "allison", 0).unwrap_err();
    assert_eq!(error, "Disk limit must be greater than 0");
    assert!(sent(&mut hosts).is_empty());

    // Only the wire fields the hub needs: user and diskMaxBytes.
    hosts
        .set_account_quota(hub_ix, "allison", 250_000_000_001)
        .unwrap();
    let frames = sent(&mut hosts);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["type"], "set_account_quota");
    assert_eq!(frames[0]["hostId"], "agent-server");
    assert_eq!(frames[0]["user"], "allison");
    assert_eq!(frames[0]["diskMaxBytes"], 250_000_000_001u64);
    assert!(
        frames[0].get("sessionId").is_none(),
        "set needs no active session: {frames:?}"
    );

    // The server stores the request rounded up to whole KiB, so the
    // ceiling is the verified read-back.
    let events = hosts.receive(
        0,
        ok(
            &frames[0]["id"],
            "set_account_quota",
            account_data(250_000_001_024),
        ),
    );
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::AccountQuotaSet {
                user: "allison".into(),
                result: Ok(()),
            }
        )]
    );
    assert_eq!(
        hosts.list[hub_ix].account_quotas[0].disk_max_bytes,
        Some(250_000_001_024)
    );

    // A read-back below the ceiling is not the write that was sent.
    hosts
        .set_account_quota(hub_ix, "allison", 250_000_000_001)
        .unwrap();
    let request = sent(&mut hosts).remove(0);
    let events = hosts.receive(
        0,
        ok(
            &request["id"],
            "set_account_quota",
            account_data(214748364800),
        ),
    );
    assert!(matches!(
        events.as_slice(),
        [Event::Host(
            _,
            HostEvent::AccountQuotaSet { result: Err(_), .. }
        )]
    ));
    assert_eq!(
        hosts.list[hub_ix].account_quotas[0].disk_max_bytes,
        Some(250_000_001_024),
        "an unverified read-back does not replace the rows"
    );

    // No accountQuotas in the reply cannot verify the write either.
    hosts
        .set_account_quota(hub_ix, "allison", 250_000_000_001)
        .unwrap();
    let request = sent(&mut hosts).remove(0);
    let events = hosts.receive(
        0,
        ok(
            &request["id"],
            "set_account_quota",
            quota_data(Some(200_000_000_000)),
        ),
    );
    assert!(matches!(
        events.as_slice(),
        [Event::Host(
            _,
            HostEvent::AccountQuotaSet { result: Err(_), .. }
        )]
    ));

    hosts
        .set_account_quota(hub_ix, "allison", 250_000_000_001)
        .unwrap();
    let request = sent(&mut hosts).remove(0);
    let events = hosts.receive(
        0,
        failed(&request["id"], "set_account_quota", "quota_rejected"),
    );
    assert_eq!(
        events,
        [Event::Host(
            hub_ix,
            HostEvent::AccountQuotaSet {
                user: "allison".into(),
                result: Err("quota_rejected (quota_rejected)".into()),
            }
        )]
    );
}

#[test]
fn quota_replies_from_a_previous_machine_link_cannot_replace_current_limits() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let machine = ix(&hosts, "agent-server");
    hosts.list_project_quotas(machine).unwrap();
    hosts.list_project_quotas(machine).unwrap();
    let old = sent(&mut hosts);
    for status in ["offline", "online"] {
        hosts.receive(
            0,
            json!({"type":"machine_updated", "machine":{"hostId":"agent-server", "status":status}}),
        );
    }
    sent(&mut hosts);
    list_reply(&mut hosts, machine, account_data(250_000_000_000));
    for stale in [
        ok(
            &old[0]["id"],
            "list_project_quotas",
            quota_data(Some(120_000_000_000)),
        ),
        failed(&old[1]["id"], "list_project_quotas", "machine_offline"),
    ] {
        hosts.receive(0, stale);
        let host = &hosts.list[machine];
        assert!(
            matches!(&host.quotas, ProjectQuotaList::Available(rows) if rows[0].disk_max_bytes == Some(200_000_000_000))
        );
        assert_eq!(host.account_quotas[0].disk_max_bytes, Some(250_000_000_000));
    }
}

#[test]
fn account_quotas_clear_on_disconnect_and_refuse_offline() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let hub_ix = ix(&hosts, "agent-server");
    list_reply(&mut hosts, hub_ix, account_data(214748364800));
    assert_eq!(hosts.list[hub_ix].account_quotas.len(), 1);

    hosts.disconnected(0, "link lost".into());
    assert!(
        hosts.list[hub_ix].account_quotas.is_empty(),
        "disconnect clears account quotas"
    );
    let error = hosts
        .set_account_quota(hub_ix, "allison", 250_000_000_000)
        .unwrap_err();
    assert_eq!(error, "The hub agent-server is unreachable: link lost");
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn an_account_row_reports_its_own_disk() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let hub_ix = ix(&hosts, "agent-server");
    let mut read = |data_disk: Value| {
        let mut data = account_data(1_900_000_000_000);
        data["accountQuotas"][0]["dataDisk"] = data_disk;
        list_reply(&mut hosts, hub_ix, data);
        hosts.list[hub_ix].account_quotas.clone()
    };
    let mount = "/home/allison/Projects";
    let rows = read(json!({"mount": mount,
        "space": {"totalBytes": 2000398934016u64, "freeBytes": 1137564307456u64}}));
    let space = rows[0].data_disk.as_ref().unwrap().space.unwrap();
    assert_eq!(space.total_bytes, 2000398934016);
    assert_eq!(space.available_bytes, 1137564307456);

    let rows = read(json!({"mount": mount, "space": null}));
    let disk = rows[0].data_disk.as_ref().unwrap();
    assert_eq!((disk.mount.as_str(), disk.space), (mount, None));

    let rows = read(json!({"mount": mount, "space": {"totalBytes": 1, "freeBytes": 2}}));
    assert!(rows.is_empty(), "more free than total is malformed");
}
