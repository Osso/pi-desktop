use super::*;

const DIALOG: &str = "broker-secret-00000000-0000-4000-8000-000000000000";
const COMMAND: &str = "secrets-broker-admin recover";
const ROOT_REF: &str = "agent-server/root";
const DUMMY_VALUE: &str = "dummy value used only in this test";

fn broker_prompt() -> Value {
    json!({"sessionId": "s1", "dialogId": DIALOG, "title": "Untrusted title",
        "createdAt": "2026-12-30T13:00:00.000Z", "rootRef": ROOT_REF,
        "broker": {"hostId": "aso", "command": COMMAND, "purpose": "Dummy purpose"}})
}

fn update_prompts(hosts: &mut Hosts, revision: u64, prompts: Value) {
    hosts.receive(
        0,
        json!({"type": "secret_prompts_updated", "revision": revision, "secretPrompts": prompts}),
    );
}

fn hub_with_broker() -> (Hosts, usize) {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let aso = ix(&hosts, "aso");
    update_prompts(&mut hosts, 4, json!([on("aso", broker_prompt())]));
    (hosts, aso)
}

#[test]
fn broker_prompt_snapshot_uses_dialog_id_and_broker_metadata_until_withdrawn() {
    let mut root = session("root", "/project", None);
    root["name"] = json!("Recover the service");
    let mut hosts = hub(json!({}), vec![on("agent-server", root)], vec![]);
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type": "resync_required", "scope": "questions"}),
        ),
    );
    let request = sent(&mut hosts).remove(0);
    let mut malformed = broker_prompt();
    malformed["broker"]["purpose"] = json!(false);
    let mut missing_dialog = broker_prompt();
    missing_dialog.as_object_mut().unwrap().remove("dialogId");
    missing_dialog["questionId"] = json!("not-a-dialog");
    let mut missing_root = broker_prompt();
    missing_root.as_object_mut().unwrap().remove("rootRef");
    missing_root["broker"]["rootRef"] = json!(ROOT_REF);
    hosts.receive(
        0,
        ok(
            &request["id"],
            "list_questions",
            json!({"questions": [], "secretPrompts": [
                on("aso", broker_prompt()), on("aso", malformed), on("aso", missing_dialog),
                on("aso", missing_root),
                on("aso", json!({"sessionId": "s1", "dialogId": "ordinary", "title": "Agent title"})),
            ]}),
        ),
    );
    let prompts = hosts.secret_prompts();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0].prompt.dialog_id, "ordinary");
    assert_eq!(prompts[0].prompt.title, "Agent title");
    assert_eq!(prompts[0].prompt.broker, None);
    let broker = &prompts[1].prompt;
    assert_eq!(broker.dialog_id, DIALOG);
    assert_eq!(broker.title, format!("Broker: {COMMAND}"));
    assert_eq!(broker.broker.as_ref().unwrap().host_id, "aso");
    assert_eq!(broker.broker.as_ref().unwrap().command, COMMAND);
    assert_eq!(broker.broker.as_ref().unwrap().purpose, "Dummy purpose");
    assert_eq!(broker.broker.as_ref().unwrap().root_ref, ROOT_REF);
    assert_eq!(prompts[1].session, "Recover the service");

    let aso = ix(&hosts, "aso");
    let (root_host, root_session) = hosts.broker_root_session(aso, ROOT_REF).unwrap();
    assert_eq!(root_host, ix(&hosts, "agent-server"));
    assert_eq!(root_session.session_id, "root");
    assert!(hosts.answer_secret_prompt(aso, "ordinary", None).is_err());
    update_prompts(&mut hosts, 5, json!([]));
    assert!(hosts.secret_prompts().is_empty());
    assert!(hosts.answer_secret_prompt(aso, DIALOG, None).is_err());
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn broker_prompt_submission_routes_to_the_machine_and_removes_only_the_broker() {
    let (mut hosts, aso) = hub_with_broker();
    let hub_ix = ix(&hosts, "agent-server");
    assert_eq!(hosts.secret_prompts()[0].session, ROOT_REF);
    assert!(hosts.broker_root_session(aso, ROOT_REF).is_none());
    assert!(hosts.answer_secret_prompt(hub_ix, DIALOG, None).is_err());
    hosts
        .answer_secret_prompt(aso, DIALOG, Some(DUMMY_VALUE.into()))
        .unwrap();
    assert!(hosts.secret_answer_in_flight(aso, DIALOG));
    assert!(hosts.secret_prompts().is_empty());
    assert!(hosts.answer_secret_prompt(aso, DIALOG, None).is_err());
    assert!(!format!("{hosts:?}").contains(DUMMY_VALUE));
    let frames = sent(&mut hosts);
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0],
        json!({"id": frames[0]["id"], "type": "answer_secret_prompt", "hostId": "aso",
            "dialogId": DIALOG, "value": DUMMY_VALUE})
    );
    let prompts = json!([
        on("aso", broker_prompt()),
        on(
            "aso",
            json!({"sessionId": "s1", "dialogId": DIALOG, "title": "Ordinary dialog"})
        ),
    ]);
    update_prompts(&mut hosts, 5, prompts);
    assert_eq!(hosts.secret_prompts().len(), 1);
    assert_eq!(
        hosts.receive(0, ok(&frames[0]["id"], "answer_secret_prompt", Value::Null)),
        [Event::Host(aso, HostEvent::Changed)]
    );
    assert!(!hosts.secret_answer_in_flight(aso, DIALOG));
    let prompts = hosts.secret_prompts();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].prompt.title, "Ordinary dialog");
}

#[test]
fn broker_prompt_rejection_never_echoes_or_retries_and_already_resolved_closes_it() {
    let (mut hosts, aso) = hub_with_broker();
    hosts
        .answer_secret_prompt(aso, DIALOG, Some(DUMMY_VALUE.into()))
        .unwrap();
    let frame = sent(&mut hosts).remove(0);
    let failed = |id: &Value, code: &str| {
        json!({"id": id, "type": "response", "command": "answer_secret_prompt", "success": false,
            "error": {"code": code, "message": DUMMY_VALUE}})
    };
    assert_eq!(
        hosts.receive(0, failed(&frame["id"], "not_allowed")),
        [Event::Host(
            aso,
            HostEvent::Failed("Could not answer the broker prompt on aso".into())
        )]
    );
    assert_eq!(hosts.secret_prompts().len(), 1);
    assert!(sent(&mut hosts).is_empty());

    hosts.answer_secret_prompt(aso, DIALOG, None).unwrap();
    let frame = sent(&mut hosts).remove(0);
    assert_eq!(
        hosts.receive(0, failed(&frame["id"], "already_resolved")),
        [Event::Host(aso, HostEvent::Changed)]
    );
    assert!(hosts.secret_prompts().is_empty());
    assert!(hosts.answer_secret_prompt(aso, DIALOG, None).is_err());
    assert!(sent(&mut hosts).is_empty());
}

#[test]
fn broker_prompt_direct_cancel_has_no_host_tag() {
    let mut hosts = Hosts::new("agent-server", "aso.home");
    let direct = hosts.add_direct("aso");
    hosts.connected(direct);
    let hello = hosts.take_outbox(direct).remove(0);
    hosts.receive(
        direct,
        ok(
            &hello["id"],
            "hello",
            json!({"version": 1, "hostId": "aso"}),
        ),
    );
    let list = hosts
        .take_outbox(direct)
        .into_iter()
        .find(|frame| frame["type"] == "list_questions")
        .unwrap();
    hosts.receive(
        direct,
        ok(
            &list["id"],
            "list_questions",
            json!({"questions": [], "secretPrompts": [broker_prompt()]}),
        ),
    );
    let aso = ix(&hosts, "aso");
    hosts.answer_secret_prompt(aso, DIALOG, None).unwrap();
    let frames = hosts.take_outbox(direct);
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0],
        json!({"id": frames[0]["id"], "type": "answer_secret_prompt", "dialogId": DIALOG,
            "cancelled": true})
    );
    assert!(sent(&mut hosts).is_empty());
    assert_eq!(
        hosts.receive(
            direct,
            ok(&frames[0]["id"], "answer_secret_prompt", Value::Null)
        ),
        [Event::Host(aso, HostEvent::Changed)]
    );
    assert!(hosts.secret_prompts().is_empty());
}

#[test]
fn broker_prompt_limits_utf8_bytes_and_drops_unsent_value_when_the_link_ends() {
    let (mut hosts, aso) = hub_with_broker();
    let at_limit = "é".repeat(4096);
    for invalid in [String::new(), format!("{at_limit}z")] {
        assert!(
            hosts
                .answer_secret_prompt(aso, DIALOG, Some(invalid))
                .is_err()
        );
        assert_eq!(hosts.secret_prompts().len(), 1);
        assert!(sent(&mut hosts).is_empty());
    }
    hosts
        .answer_secret_prompt(aso, DIALOG, Some(at_limit))
        .unwrap();
    assert!(hosts.secret_answer_in_flight(aso, DIALOG));
    hosts.disconnected(0, "connection ended".into());
    assert!(!hosts.secret_answer_in_flight(aso, DIALOG));
    assert!(hosts.secret_prompts().is_empty());
    hosts.connected(0);
    let frames = sent(&mut hosts);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["type"], "hello");
}
