use super::*;

const FINGERPRINT: &str = "SHA256:5tTbVrX6cyfpA6dMYlJVLS2vTO8UhkEdmiPYCu5U0PE";

fn pixel_request() -> Value {
    json!({"fingerprint": FINGERPRINT, "key": "cHVibGljLWtleQ==", "device": "Pixel 9",
        "sourceIp": "10.8.0.12", "firstSeen": "2026-12-07T10:00:00.000Z",
        "lastSeen": "2026-12-07T10:02:00.000Z"})
}

#[test]
fn device_requests_subscribe_on_each_online_machine_and_ignore_an_older_server() {
    let mut hosts = hub_with_device_discovery(json!({}), vec![], vec![]);
    let commands = sent(&mut hosts);
    let targets: Vec<_> = commands.iter().map(|cmd| &cmd["hostId"]).collect();
    assert_eq!(targets, [&json!("agent-server"), &json!("aso")]);
    assert!(
        commands
            .iter()
            .all(|cmd| cmd["type"] == "list_device_requests")
    );
    let unsupported = failed(
        &commands[0]["id"],
        "list_device_requests",
        "unknown_command",
    );
    assert!(
        hosts.receive(0, unsupported).is_empty(),
        "no notice or retry"
    );
    assert!(hosts.list[0].device_requests.is_empty());

    let snapshot = ok(
        &commands[1]["id"],
        "list_device_requests",
        json!({"requests":[pixel_request()]}),
    );
    hosts.receive(0, snapshot);
    assert_eq!(
        hosts.list[1].device_requests,
        [DeviceRequest {
            fingerprint: FINGERPRINT.into(),
            device: Some("Pixel 9".into()),
            source_ip: "10.8.0.12".into(),
            first_seen: 1_796_637_600,
            last_seen: 1_796_637_720,
        }]
    );
    let mut retry = pixel_request();
    retry["sourceIp"] = json!("fd12::9");
    retry["lastSeen"] = json!("2026-12-07T10:05:30.000Z");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type": "device_requests_updated", "requests": [retry]}),
        ),
    );
    assert_eq!(hosts.list[1].device_requests.len(), 1);
    let refreshed = &hosts.list[1].device_requests[0];
    assert_eq!(refreshed.source_ip, "fd12::9");
    assert_eq!(refreshed.first_seen, 1_796_637_600);
    assert_eq!(refreshed.last_seen, 1_796_637_930);
    assert!(hosts.list[0].device_requests.is_empty());
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn a_disconnect_during_device_discovery_is_not_an_access_error() {
    let machine = |status| json!({"type":"machine_updated", "machine":{"hostId":"23-10957", "status":status}});
    for offline_first in [true, false] {
        let mut hosts = hub(json!({}), vec![], vec![]);
        hosts.receive(0, machine("offline"));
        assert!(sent(&mut hosts).is_empty());
        hosts.receive(0, machine("online"));
        let request = sent(&mut hosts)
            .into_iter()
            .find(|frame| frame["type"] == "list_device_requests")
            .unwrap();
        assert_eq!(request["hostId"], "23-10957");
        if offline_first {
            hosts.receive(0, machine("offline"));
        }
        let mut reply = failed(&request["id"], "list_device_requests", "machine_offline");
        reply["error"]["message"] = json!("Machine 23-10957 disconnected");
        let events = hosts.receive(0, reply);
        assert!(events.is_empty(), "{events:?}");
        if !offline_first {
            hosts.receive(0, machine("offline"));
        }
        assert!(sent(&mut hosts).is_empty());
    }
}

#[test]
fn device_discovery_reports_other_errors_and_offline_decisions_still_fail() {
    let mut hosts = hub_with_device_discovery(json!({}), vec![], vec![]);
    let requests = sent(&mut hosts);
    let events = hosts.receive(
        0,
        failed(
            &requests[0]["id"],
            "list_device_requests",
            "permission_denied",
        ),
    );
    assert!(
        matches!(events.as_slice(), [Event::Host(_, HostEvent::DeviceRequestFailed(text))] if text.contains("permission_denied"))
    );
    hosts.receive(
        0,
        ok(
            &requests[1]["id"],
            "list_device_requests",
            json!({"requests":[pixel_request()]}),
        ),
    );
    let machine = ix(&hosts, "aso");
    for decision in [DeviceDecision::Approve, DeviceDecision::Deny] {
        hosts
            .send_device_decision(machine, FINGERPRINT, decision)
            .unwrap();
        let request = sent(&mut hosts).remove(0);
        let events = hosts.receive(
            0,
            failed(
                &request["id"],
                request["type"].as_str().unwrap(),
                "machine_offline",
            ),
        );
        assert!(
            matches!(events.as_slice(), [Event::Host(_, HostEvent::DeviceRequestFailed(text))] if text.contains("machine_offline"))
        );
    }
}

#[test]
fn device_requests_refresh_after_a_machine_reconnects_but_not_on_status_heartbeats() {
    let mut hosts = hub_with_device_discovery(json!({}), vec![], vec![]);
    let initial = sent(&mut hosts);
    let old = initial.iter().find(|cmd| cmd["hostId"] == "aso").unwrap();
    let machine =
        |status| json!({"type":"machine_updated", "machine":{"hostId":"aso","status":status}});
    let snapshot = || {
        on(
            "aso",
            json!({"type":"device_requests_updated", "requests":[pixel_request()]}),
        )
    };
    let aso = ix(&hosts, "aso");
    hosts.receive(0, snapshot());
    assert_eq!(hosts.list[aso].device_requests.len(), 1);
    hosts.receive(0, machine("offline"));
    let hub_request = initial
        .iter()
        .find(|cmd| cmd["hostId"] == "agent-server")
        .unwrap();
    hosts.receive(
        0,
        ok(
            &hub_request["id"],
            "list_device_requests",
            json!({"requests":[pixel_request()]}),
        ),
    );
    assert_eq!(
        hosts.list[ix(&hosts, "agent-server")].device_requests.len(),
        1
    );
    hosts.receive(0, snapshot());
    assert!(hosts.list[aso].device_requests.is_empty());
    hosts.receive(0, machine("online"));
    hosts.receive(0, machine("online"));
    let requests: Vec<_> = sent(&mut hosts)
        .into_iter()
        .filter(|cmd| cmd["type"] == "list_device_requests")
        .collect();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["hostId"], "aso");
    hosts.receive(
        0,
        ok(
            &requests[0]["id"],
            "list_device_requests",
            json!({"requests":[]}),
        ),
    );
    hosts.receive(
        0,
        ok(
            &old["id"],
            "list_device_requests",
            json!({"requests":[pixel_request()]}),
        ),
    );
    assert!(
        hosts.list[aso].device_requests.is_empty(),
        "the old connection restored an obsolete request"
    );
}
