//! Authsudo approval answers: signed only on the primary account's own
//! `agent-server` hub when its hello required proofs. Signing uses a
//! synthetic key in a temp config dir, never the real one.

use super::*;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use std::sync::Mutex;

static CONFIG_ENV: Mutex<()> = Mutex::new(());

struct SigningEnv {
    dir: tempfile::TempDir,
    keypair: Ed25519KeyPair,
    previous: Option<std::ffi::OsString>,
    _guard: std::sync::MutexGuard<'static, ()>,
}

fn synthetic_keypair() -> Ed25519KeyPair {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).expect("synthetic pkcs8");
    Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("synthetic keypair")
}

impl SigningEnv {
    fn new(key_mode: u32) -> Self {
        let guard = CONFIG_ENV.lock().unwrap();
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: CONFIG_ENV serializes every test that touches this variable.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", dir.path()) };
        let keypair = synthetic_keypair();
        let key_dir = dir.path().join("pi-desktop");
        std::fs::create_dir_all(&key_dir).unwrap();
        let path = key_dir.join("authsudo-key.pk8");
        std::fs::write(&path, keypair.pkcs8().as_ref()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(key_mode)).unwrap();
        }
        Self {
            dir,
            keypair,
            previous,
            _guard: guard,
        }
    }

    fn without_key() -> Self {
        let guard = CONFIG_ENV.lock().unwrap();
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: CONFIG_ENV serializes every test that touches this variable.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", dir.path()) };
        let keypair = synthetic_keypair();
        Self {
            dir,
            keypair,
            previous,
            _guard: guard,
        }
    }

    fn verify(&self, frame: &Value, decision: &str) {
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
        UnparsedPublicKey::new(
            &ring::signature::ED25519,
            self.keypair.public_key().as_ref(),
        )
        .verify(&bytes, &signature)
        .unwrap();
    }
}

impl Drop for SigningEnv {
    fn drop(&mut self) {
        match &self.previous {
            // SAFETY: CONFIG_ENV serializes every test that touches this variable.
            Some(value) => unsafe { std::env::set_var("XDG_CONFIG_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
    }
}

/// A hello from hub `agent-server` (the stock test setup's hub), with the
/// given extra fields, then its machines and `sessions`/`questions`.
fn authsudo_hub(hello_extra: Value, sessions: Vec<Value>, questions: Vec<Value>) -> Hosts {
    host_with_hello(hello_extra, sessions, questions)
}

fn host_with_hello(hello_extra: Value, sessions: Vec<Value>, questions: Vec<Value>) -> Hosts {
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

fn signed_answer(env: &SigningEnv) {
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
    let frame = &frames[0];
    assert_eq!(frame["type"], "answer_question");
    assert_eq!(frame["hostId"], "agent-server");
    assert_eq!(frame["answers"], json!({"q1?": "yes"}));
    assert!(frame["id"].as_str().is_some_and(|id| !id.is_empty()));
    env.verify(frame, "yes");
}

#[test]
fn an_authsudo_answer_on_the_primary_hub_is_signed() {
    let env = SigningEnv::new(0o600);
    signed_answer(&env);
}

#[test]
fn an_authsudo_cancel_on_the_primary_hub_is_signed() {
    let env = SigningEnv::new(0o600);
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
    env.verify(&frames[0], "cancelled");
}

#[test]
fn a_signing_failure_sends_nothing_and_the_question_can_be_retried() {
    let mut env = SigningEnv::without_key();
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
    // Install a synthetic key afterwards: the retry signs and sends.
    let key_dir = env.dir.path().join("pi-desktop");
    std::fs::create_dir_all(&key_dir).unwrap();
    std::fs::write(
        key_dir.join("authsudo-key.pk8"),
        env.keypair.pkcs8().as_ref(),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(
            key_dir.join("authsudo-key.pk8"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    hosts.answer(hub_ix, "q1", yes_answers("q1")).unwrap();
    let frames = hosts.take_outbox(0);
    assert_eq!(frames.len(), 1);
    env.verify(&frames[0], "yes");
}

#[test]
fn a_key_with_wrong_permissions_is_refused() {
    let env = SigningEnv::new(0o644);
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
    let _ = &env;
}

#[test]
fn a_malformed_configured_hello_never_sends_an_unsigned_authsudo_answer() {
    let _env = SigningEnv::new(0o600);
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
    let _env = SigningEnv::new(0o600);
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
    let _env = SigningEnv::new(0o600);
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
    let env = SigningEnv::without_key();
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
    let _ = &env;
}

#[test]
fn authsudo_hub_names_only_the_online_primary_hub() {
    let _env = SigningEnv::new(0o600);
    let mut hosts = authsudo_hub(
        json!({"authsudoProofRequired": true}),
        vec![],
        vec![authsudo_question("q1")],
    );
    let hub_ix = ix(&hosts, "agent-server");
    let aso = ix(&hosts, "aso");
    assert_eq!(hosts.authsudo_hub(hub_ix).as_deref(), Some("agent-server"));
    assert_eq!(hosts.authsudo_hub(aso), None, "a spoke is not its hub");
    hosts.receive(
        0,
        json!({"type": "machine_updated", "machine": {"hostId": "agent-server", "status": "offline"}}),
    );
    assert_eq!(hosts.authsudo_hub(hub_ix), None, "offline hub");
}

#[test]
fn a_two_answer_authsudo_reply_fails_without_sending() {
    let _env = SigningEnv::new(0o600);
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
