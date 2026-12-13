//! Authsudo approval answers: signed only on the primary account's own
//! `agent-server` hub when its hello required proofs. Tests that sign run
//! in a re-executed child process carrying a synthetic key in a temp
//! config dir, never the real key or the parent's environment.

use super::*;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};

const CHILD_ENV: &str = "PI_DESKTOP_AUTHSUDO_CHILD";

fn in_child() -> bool {
    std::env::var_os(CHILD_ENV).is_some()
}

fn synthetic_keypair() -> (Ed25519KeyPair, Vec<u8>) {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).expect("synthetic pkcs8");
    let der = pkcs8.as_ref().to_vec();
    let keypair = Ed25519KeyPair::from_pkcs8(der.as_slice()).expect("synthetic keypair");
    (keypair, der)
}

/// Re-run only this test in a fresh process. The child's env alone gets a
/// temp `XDG_CONFIG_HOME` holding a synthetic key with `key_mode`, or no
/// key when `None`; this process's environment is untouched.
fn run_child(test: &str, key_mode: Option<u32>) {
    let dir = tempfile::tempdir().unwrap();
    if let Some(mode) = key_mode {
        let (_, der) = synthetic_keypair();
        let key_dir = dir.path().join("pi-desktop");
        std::fs::create_dir_all(&key_dir).unwrap();
        let path = key_dir.join("authsudo-key.pk8");
        std::fs::write(&path, &der).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    }
    let (_, test) = test.split_once("::").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("XDG_CONFIG_HOME", dir.path())
        .env(CHILD_ENV, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed;"),
        "child {test} failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn config_key() -> Vec<u8> {
    let path = crate::hub::config_dir().unwrap().join("authsudo-key.pk8");
    std::fs::read(path).unwrap()
}

fn verify_signed(frame: &Value, der: &[u8], decision: &str) {
    let proof = &frame["authsudoProof"];
    let signature = STANDARD
        .decode(proof["signature"].as_str().unwrap())
        .unwrap();
    assert_eq!(signature.len(), 64);
    assert_eq!(
        STANDARD
            .decode(proof["nonce"].as_str().unwrap())
            .unwrap()
            .len(),
        16
    );
    assert!(proof["issuedAtMs"].as_u64().is_some());
    let payload = json!([
        "pi-authsudo-v1",
        "agent-server",
        "inst-1",
        frame["id"].as_str().unwrap(),
        "answer_question",
        "",
        "s1",
        frame["questionId"].as_str().unwrap(),
        decision,
        proof["issuedAtMs"].as_u64().unwrap(),
        proof["nonce"].as_str().unwrap(),
    ]);
    let bytes = serde_json::to_vec(&payload).unwrap();
    let keypair = Ed25519KeyPair::from_pkcs8(der).unwrap();
    UnparsedPublicKey::new(&ring::signature::ED25519, keypair.public_key().as_ref())
        .verify(&bytes, &signature)
        .unwrap();
}

/// The hub `agent-server` after hello (with `hello_extra` merged in), its
/// machines online, and the given sessions and questions.
fn authsudo_hub(hello_extra: Value, sessions: Vec<Value>, questions: Vec<Value>) -> Hosts {
    let mut hosts = Hosts::new("agent-server", "aso");
    hosts.connected(0);
    let hello_command = hosts.take_outbox(0).remove(0);
    let mut data = json!({"version": 1, "hostId": "agent-server", "serverInstanceId": "inst-1", "features": []});
    data.as_object_mut()
        .unwrap()
        .extend(hello_extra.as_object().cloned().unwrap_or_default());
    assert_eq!(
        hosts.receive(0, ok(&hello_command["id"], "hello", data)),
        [Event::HubOnline, Event::Changed]
    );
    let lists = hosts.take_outbox(0);
    hosts.receive(
        0,
        ok(
            &lists[0]["id"],
            "list_machines",
            json!({"machines": [
                {"hostId": "agent-server", "status": "online"},
                {"hostId": "aso", "status": "online"},
            ]}),
        ),
    );
    hosts.receive(
        0,
        ok(
            &lists[1]["id"],
            "list_sessions",
            json!({"sessions": sessions, "revision": 1}),
        ),
    );
    hosts.receive(
        0,
        ok(
            &lists[2]["id"],
            "list_questions",
            json!({"questions": questions, "revision": 1}),
        ),
    );
    finish_device_discovery(&mut hosts, 0);
    hosts
}

fn authsudo_question(id: &str) -> Value {
    let mut value = question(id, "s1", "none", "2026-11-26T10:00:00Z");
    value["authsudo"] = json!(true);
    value
}

fn yes_answers(id: &str) -> Map<String, Value> {
    Map::from_iter([(format!("{id}?"), json!("yes"))])
}

#[cfg(unix)]
#[test]
fn an_authsudo_answer_on_the_primary_hub_is_signed() {
    if !in_child() {
        run_child(
            &format!(
                "{}::an_authsudo_answer_on_the_primary_hub_is_signed",
                module_path!()
            ),
            Some(0o600),
        );
        return;
    }
    let der = config_key();
    let mut hosts = authsudo_hub(
        json!({"authsudoProofRequired": true}),
        vec![],
        vec![authsudo_question("q1")],
    );
    let hub_ix = ix(&hosts, "agent-server");
    assert_eq!(hosts.authsudo_hub(hub_ix).as_deref(), Some("agent-server"));
    hosts.answer(hub_ix, "q1", yes_answers("q1")).unwrap();
    let frames = hosts.take_outbox(0);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["type"], "answer_question");
    assert_eq!(frames[0]["hostId"], "agent-server");
    assert_eq!(frames[0]["answers"], json!({"q1?": "yes"}));
    assert!(frames[0]["id"].as_str().is_some_and(|id| !id.is_empty()));
    verify_signed(&frames[0], &der, "yes");
}

#[cfg(unix)]
#[test]
fn an_authsudo_cancel_on_the_primary_hub_is_signed() {
    if !in_child() {
        run_child(
            &format!(
                "{}::an_authsudo_cancel_on_the_primary_hub_is_signed",
                module_path!()
            ),
            Some(0o600),
        );
        return;
    }
    let der = config_key();
    let mut hosts = authsudo_hub(
        json!({"authsudoProofRequired": true}),
        vec![],
        vec![authsudo_question("q1")],
    );
    let hub_ix = ix(&hosts, "agent-server");
    hosts.cancel(hub_ix, "q1").unwrap();
    let frames = hosts.take_outbox(0);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["cancelled"], true);
    verify_signed(&frames[0], &der, "cancelled");
}

#[cfg(unix)]
#[test]
fn a_signing_failure_sends_nothing_and_the_question_can_be_retried() {
    if !in_child() {
        run_child(
            &format!(
                "{}::a_signing_failure_sends_nothing_and_the_question_can_be_retried",
                module_path!()
            ),
            None,
        );
        return;
    }
    let mut hosts = authsudo_hub(
        json!({"authsudoProofRequired": true}),
        vec![],
        vec![authsudo_question("q1")],
    );
    let hub_ix = ix(&hosts, "agent-server");
    let error = hosts.answer(hub_ix, "q1", yes_answers("q1")).unwrap_err();
    assert!(error.contains("sign"), "{error}");
    assert!(
        hosts.take_outbox(0).is_empty(),
        "nothing unsigned may leave"
    );
    assert_eq!(hosts.inbox().len(), 1, "the question stays for a retry");
    let (_, der) = synthetic_keypair();
    let key_path = crate::hub::config_dir().unwrap().join("authsudo-key.pk8");
    std::fs::create_dir_all(key_path.parent().unwrap()).unwrap();
    std::fs::write(&key_path, &der).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    hosts.answer(hub_ix, "q1", yes_answers("q1")).unwrap();
    let frames = hosts.take_outbox(0);
    assert_eq!(frames.len(), 1);
    verify_signed(&frames[0], &der, "yes");
}

#[cfg(unix)]
#[test]
fn a_key_with_wrong_permissions_is_refused() {
    if !in_child() {
        run_child(
            &format!(
                "{}::a_key_with_wrong_permissions_is_refused",
                module_path!()
            ),
            Some(0o644),
        );
        return;
    }
    let mut hosts = authsudo_hub(
        json!({"authsudoProofRequired": true}),
        vec![],
        vec![authsudo_question("q1")],
    );
    let hub_ix = ix(&hosts, "agent-server");
    let error = hosts.answer(hub_ix, "q1", yes_answers("q1")).unwrap_err();
    assert!(error.contains("0600"), "{error}");
    assert!(hosts.take_outbox(0).is_empty());
    assert_eq!(hosts.inbox().len(), 1);
}

#[test]
fn a_malformed_configured_hello_never_sends_an_unsigned_authsudo_answer() {
    let mut hosts = authsudo_hub(
        json!({"authsudoProofRequired": true, "serverInstanceId": ""}),
        vec![],
        vec![authsudo_question("q1")],
    );
    let hub_ix = ix(&hosts, "agent-server");
    assert_eq!(hosts.authsudo_hub(hub_ix), None);
    let error = hosts.answer(hub_ix, "q1", yes_answers("q1")).unwrap_err();
    assert!(error.contains("server instance"), "{error}");
    assert!(hosts.take_outbox(0).is_empty());
    assert_eq!(hosts.inbox().len(), 1);
    assert!(hosts.cancel(hub_ix, "q1").is_err());
    assert!(hosts.take_outbox(0).is_empty());
}

#[test]
fn an_authsudo_answer_on_a_spoke_stays_unsigned() {
    let mut hosts = authsudo_hub(
        json!({"authsudoProofRequired": true}),
        vec![],
        vec![on("aso", authsudo_question("q1"))],
    );
    let aso = ix(&hosts, "aso");
    assert_eq!(hosts.authsudo_hub(aso), None);
    hosts.answer(aso, "q1", yes_answers("q1")).unwrap();
    let frames = hosts.take_outbox(0);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["hostId"], "aso");
    assert!(frames[0].get("authsudoProof").is_none());
}

#[test]
fn an_authsudo_answer_without_a_proof_requirement_stays_unsigned() {
    let mut hosts = authsudo_hub(json!({}), vec![], vec![authsudo_question("q1")]);
    let hub_ix = ix(&hosts, "agent-server");
    assert_eq!(hosts.authsudo_hub(hub_ix), None);
    hosts.answer(hub_ix, "q1", yes_answers("q1")).unwrap();
    let frames = hosts.take_outbox(0);
    assert_eq!(frames.len(), 1);
    assert!(frames[0].get("authsudoProof").is_none());
}

#[test]
fn a_plain_question_on_the_primary_hub_stays_unsigned() {
    let mut hosts = authsudo_hub(
        json!({"authsudoProofRequired": true}),
        vec![],
        vec![question("q1", "s1", "none", "2026-11-26T10:00:00Z")],
    );
    let hub_ix = ix(&hosts, "agent-server");
    hosts.answer(hub_ix, "q1", yes_answers("q1")).unwrap();
    let frames = hosts.take_outbox(0);
    assert_eq!(frames.len(), 1);
    assert!(frames[0].get("authsudoProof").is_none());
}

#[test]
fn authsudo_hub_names_only_the_online_primary_hub() {
    let mut hosts = authsudo_hub(
        json!({"authsudoProofRequired": true}),
        vec![],
        vec![authsudo_question("q1")],
    );
    let hub_ix = ix(&hosts, "agent-server");
    let aso = ix(&hosts, "aso");
    assert_eq!(hosts.authsudo_hub(hub_ix).as_deref(), Some("agent-server"));
    assert_eq!(hosts.authsudo_hub(aso), None, "a spoke is not its hub");
    hosts.disconnected(0, "gone".to_owned());
    assert_eq!(hosts.authsudo_hub(hub_ix), None, "disconnected hub");
}

#[test]
fn a_two_answer_authsudo_reply_fails_without_sending() {
    let mut hosts = authsudo_hub(
        json!({"authsudoProofRequired": true}),
        vec![],
        vec![authsudo_question("q1")],
    );
    let hub_ix = ix(&hosts, "agent-server");
    let mut answers = yes_answers("q1");
    answers.insert("again?".to_owned(), json!("yes"));
    let error = hosts.answer(hub_ix, "q1", answers).unwrap_err();
    assert!(error.contains("sign"), "{error}");
    assert!(hosts.take_outbox(0).is_empty());
    assert_eq!(hosts.inbox().len(), 1);
}
