//! Ed25519 proof attached to the frames an authsudo decision travels in,
//! so the receiving pi server can tell the proof came from this desktop:
//! `session_grants` list/grant/revoke for source `authsudo`, and
//! `answer_question` carrying an authsudo approval answer. The signature
//! covers a compact JSON array binding the host, server instance, request,
//! command, action, session, question and decision; absent strings sign as
//! empty. The signing key is this desktop's `authsudo-key.pk8` in the
//! config directory, a regular file readable only by its owner.

use std::path::Path;

use anyhow::{Context as _, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::{
    rand::{SecureRandom as _, SystemRandom},
    signature::Ed25519KeyPair,
};
use serde_json::{Value, json};

const PROOF_FIELD: &str = "authsudoProof";
const KEY_FILE: &str = "authsudo-key.pk8";
const DOMAIN: &str = "pi-authsudo-v1";

/// The frame fields a proof binds, decoded from the frame itself.
struct SignedFields {
    host: String,
    instance: String,
    request_id: String,
    command: String,
    action: String,
    session: String,
    question_id: String,
    decision: String,
}

impl SignedFields {
    fn from_frame(frame: &Value, host: &str, instance: &str, session: &str) -> Result<Self> {
        if host.is_empty() || instance.is_empty() || session.is_empty() {
            bail!("authsudo proof needs a host, server instance and session id");
        }
        let request_id = required_string(
            frame
                .as_object()
                .ok_or_else(|| anyhow::anyhow!("authsudo proof frame must be an object"))?,
            "id",
        )?;
        let object = frame
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("authsudo proof frame must be an object"))?;
        let (command, action, question_id, decision) =
            match object.get("type").and_then(Value::as_str) {
                Some("session_grants") => session_grants_fields(object)?,
                Some("answer_question") => answer_question_fields(object)?,
                _ => bail!("authsudo proof only signs session_grants and answer_question frames"),
            };
        check_frame_session(object, session, command == "answer_question")?;
        Ok(Self {
            host: host.to_owned(),
            instance: instance.to_owned(),
            request_id,
            command,
            action,
            session: session.to_owned(),
            question_id,
            decision,
        })
    }
}

/// `list`/`grant`/`revoke` for source `authsudo`; the decision signs empty.
fn session_grants_fields(
    object: &serde_json::Map<String, Value>,
) -> Result<(String, String, String, String)> {
    if object.get("source").and_then(Value::as_str) != Some("authsudo") {
        bail!("authsudo proof only signs session_grants for source authsudo");
    }
    let action = object
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("session_grants frame has no action"))?;
    if !matches!(action, "list" | "grant" | "revoke") {
        bail!("authsudo proof only signs session_grants list, grant and revoke");
    }
    Ok((
        "session_grants".to_owned(),
        action.to_owned(),
        String::new(),
        String::new(),
    ))
}

/// The decision is the single answer, or `cancelled` for a cancelled reply.
fn answer_question_fields(
    object: &serde_json::Map<String, Value>,
) -> Result<(String, String, String, String)> {
    let question_id = required_string(object, "questionId")?;
    let cancelled = match object.get("cancelled") {
        None => false,
        Some(Value::Bool(cancelled)) => *cancelled,
        Some(_) => bail!("answer_question cancelled must be a boolean"),
    };
    let answers = object.get("answers");
    let decision = if cancelled {
        if answers.is_some() {
            bail!("answer_question carries either answers or cancelled, not both");
        }
        "cancelled".to_owned()
    } else {
        let answers = answers
            .and_then(Value::as_object)
            .ok_or_else(|| anyhow::anyhow!("answer_question has no answers"))?;
        if answers.len() != 1 {
            bail!("an authsudo proof binds exactly one answer");
        }
        let answer = answers
            .values()
            .next()
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("answer_question answer must be a string"))?;
        answer.to_owned()
    };
    Ok((String::new(), String::new(), question_id, decision))
}

/// A frame naming a session must name the session being signed for; only
/// `answer_question` may leave the session to the caller.
fn check_frame_session(
    object: &serde_json::Map<String, Value>,
    session: &str,
    session_optional: bool,
) -> Result<()> {
    match object.get("sessionId") {
        Some(Value::String(id)) if id == session => Ok(()),
        Some(Value::String(_)) => bail!("frame session does not match the signed session"),
        Some(_) => bail!("frame sessionId must be a string"),
        None if session_optional => Ok(()),
        None => bail!("session_grants frame has no sessionId"),
    }
}

fn required_string(object: &serde_json::Map<String, Value>, field: &str) -> Result<String> {
    let value = object
        .get(field)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| anyhow::anyhow!("frame has no {field}"))?;
    Ok(value.to_owned())
}

/// Sign `frame` in place, adding its `authsudoProof`. `host`, `instance`
/// and `session` are the ids the proof binds, not read from the frame;
/// the frame must carry a nonempty string `id`.
pub(crate) fn sign(frame: &mut Value, host: &str, instance: &str, session: &str) -> Result<()> {
    let fields = SignedFields::from_frame(frame, host, instance, session)?;
    let key = load_key(&default_key_path()?)?;
    apply_signature(frame, &fields, &key)
}

fn default_key_path() -> Result<std::path::PathBuf> {
    let dir = crate::hub::config_dir()
        .ok_or_else(|| anyhow::anyhow!("no config directory for the authsudo signing key"))?;
    Ok(dir.join(KEY_FILE))
}

/// The raw PKCS#8 key, only from a regular owner-readable file. Errors name
/// the path and its mode, never key material.
fn load_key(path: &Path) -> Result<Vec<u8>> {
    let metadata = std::fs::symlink_metadata(path)
        .with_context(|| format!("read authsudo signing key {}", path.display()))?;
    let kind = metadata.file_type();
    if kind.is_symlink() {
        bail!(
            "authsudo signing key {} must not be a symlink",
            path.display()
        );
    }
    if !kind.is_file() {
        bail!(
            "authsudo signing key {} must be a regular file",
            path.display()
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = metadata.permissions().mode() & 0o777;
        if mode != 0o600 {
            bail!(
                "authsudo signing key {} must have mode 0600 (found {mode:04o})",
                path.display()
            );
        }
    }
    #[cfg(not(unix))]
    bail!("authsudo signing key permissions cannot be checked on this platform");
    std::fs::read(path).with_context(|| format!("read authsudo signing key {}", path.display()))
}

fn apply_signature(frame: &mut Value, fields: &SignedFields, key_der: &[u8]) -> Result<()> {
    let issued_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .context("system time is before the epoch")?
        .as_millis()
        .try_into()
        .context("system time does not fit in a u64")?;
    let mut nonce = [0u8; 16];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| anyhow::anyhow!("random source unavailable"))?;
    let nonce = STANDARD.encode(nonce);

    let payload = signed_payload(fields, issued_at_ms, &nonce);
    let bytes = serde_json::to_vec(&payload).context("encode authsudo proof")?;
    let keypair = Ed25519KeyPair::from_pkcs8_maybe_unchecked(key_der)
        .map_err(|_| anyhow::anyhow!("invalid authsudo signing key"))?;
    let signature = STANDARD.encode(keypair.sign(&bytes).as_ref());

    frame[PROOF_FIELD] = json!({
        "issuedAtMs": issued_at_ms,
        "nonce": nonce,
        "signature": signature,
    });
    Ok(())
}

fn signed_payload(fields: &SignedFields, issued_at_ms: u64, nonce: &str) -> Value {
    json!([
        DOMAIN,
        fields.host,
        fields.instance,
        fields.request_id,
        fields.command,
        fields.action,
        fields.session,
        fields.question_id,
        fields.decision,
        issued_at_ms,
        nonce,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};

    fn synthetic_keypair() -> (Ed25519KeyPair, Vec<u8>) {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).expect("synthetic pkcs8");
        let der = pkcs8.as_ref().to_vec();
        let keypair = Ed25519KeyPair::from_pkcs8(der.as_slice()).expect("synthetic keypair");
        (keypair, der)
    }

    fn sign_with(frame: &mut Value, der: &[u8]) -> Result<()> {
        let fields = SignedFields::from_frame(frame, "host-1", "inst-1", "sess-1")?;
        apply_signature(frame, &fields, der)
    }

    fn expected_payload(frame: &Value, decision: &str) -> Value {
        let proof = &frame[PROOF_FIELD];
        json!([
            "pi-authsudo-v1",
            "host-1",
            "inst-1",
            frame["id"].as_str().unwrap_or_default(),
            frame["type"].as_str().unwrap_or_default(),
            frame["action"].as_str().unwrap_or_default(),
            "sess-1",
            frame["questionId"].as_str().unwrap_or_default(),
            decision,
            proof["issuedAtMs"].as_u64().unwrap(),
            proof["nonce"].as_str().unwrap(),
        ])
    }

    fn assert_signed(keypair: &Ed25519KeyPair, frame: &Value, decision: &str) {
        let proof = &frame[PROOF_FIELD];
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
        let payload = expected_payload(frame, decision);
        let bytes = serde_json::to_vec(&payload).unwrap();
        UnparsedPublicKey::new(&ring::signature::ED25519, keypair.public_key().as_ref())
            .verify(&bytes, &signature)
            .unwrap();
    }

    #[test]
    fn session_grants_and_answers_sign_the_bound_fields() {
        let (keypair, der) = synthetic_keypair();
        for action in ["list", "grant", "revoke"] {
            let mut frame = json!({"id": "7", "type": "session_grants", "sessionId": "sess-1", "action": action, "source": "authsudo"});
            sign_with(&mut frame, &der).unwrap();
            assert_signed(&keypair, &frame, "");
        }
        let mut frame = json!({"id": "r-1", "type": "answer_question", "questionId": "q-9", "answers": {"Allow sudo?": "yes"}});
        sign_with(&mut frame, &der).unwrap();
        assert_signed(&keypair, &frame, "yes");

        let mut frame =
            json!({"id": "r-2", "type": "answer_question", "questionId": "q-9", "cancelled": true});
        sign_with(&mut frame, &der).unwrap();
        assert_signed(&keypair, &frame, "cancelled");
    }

    #[test]
    fn malformed_frames_are_refused_before_signing() {
        let (_, der) = synthetic_keypair();
        let cases = [
            json!({"type": "session_grants", "sessionId": "sess-1", "action": "list", "source": "broker"}),
            json!({"id": "7", "type": "session_grants", "sessionId": "sess-1", "action": "take", "source": "authsudo"}),
            json!({"id": "7", "type": "session_grants", "sessionId": "sess-1", "source": "authsudo"}),
            json!({"id": "7", "type": "session_grants", "sessionId": "other", "action": "list", "source": "authsudo"}),
            json!({"id": "r-1", "type": "answer_question", "answers": {"Q?": "yes"}}),
            json!({"id": "r-1", "type": "answer_question", "questionId": "q-1", "answers": {"Q?": "yes", "R?": "no"}}),
            json!({"id": "r-1", "type": "answer_question", "questionId": "q-1", "answers": {"Q?": 1}}),
            json!({"id": "r-1", "type": "answer_question", "questionId": "q-1", "cancelled": true, "answers": {"Q?": "yes"}}),
            json!({"id": "r-1", "type": "answer_question", "questionId": "q-1", "cancelled": "yes"}),
            json!({"id": "r-1", "type": "other", "questionId": "q-1"}),
        ];
        for frame in cases {
            let mut frame = frame;
            let error = sign_with(&mut frame, &der).unwrap_err();
            assert!(frame.get(PROOF_FIELD).is_none(), "{error}");
        }
        let frame = json!({"id": "r-1", "type": "answer_question", "questionId": "q-1", "answers": {"Q?": "yes"}});
        assert!(SignedFields::from_frame(&frame, "", "inst-1", "sess-1").is_err());
        assert!(SignedFields::from_frame(&frame, "host-1", "inst-1", "").is_err());
        for bad_id in [
            json!({"type": "answer_question", "questionId": "q-1", "answers": {"Q?": "yes"}}),
            json!({"id": "", "type": "answer_question", "questionId": "q-1", "answers": {"Q?": "yes"}}),
            json!({"id": 7, "type": "answer_question", "questionId": "q-1", "answers": {"Q?": "yes"}}),
        ] {
            assert!(SignedFields::from_frame(&bad_id, "host-1", "inst-1", "sess-1").is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn key_file_must_be_regular_owner_only() {
        use std::os::unix::{ffi::OsStrExt as _, fs::PermissionsExt as _};
        let (_, der) = synthetic_keypair();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("authsudo-key.pk8");
        std::fs::write(&path, &der).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let error = load_key(&path).err().unwrap();
        assert!(error.to_string().contains("0600"), "{error:#}");
        assert!(!format!("{error:#}").contains(&STANDARD.encode(&der)));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(load_key(&path).unwrap(), der);
        let link = dir.path().join("link.pk8");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(
            load_key(&link)
                .err()
                .unwrap()
                .to_string()
                .contains("symlink")
        );
        assert_eq!(path.as_os_str().as_bytes().last(), Some(&b'8'));
    }

    #[test]
    fn a_wrong_key_cannot_sign() {
        let (_, other_der) = synthetic_keypair();
        let mut frame = json!({"id": "7", "type": "session_grants", "sessionId": "sess-1", "action": "list", "source": "authsudo"});
        sign_with(&mut frame, &other_der).unwrap();
        let got = STANDARD
            .decode(frame[PROOF_FIELD]["signature"].as_str().unwrap())
            .unwrap();
        let payload = expected_payload(&frame, "");
        let bytes = serde_json::to_vec(&payload).unwrap();
        assert!(
            UnparsedPublicKey::new(
                &ring::signature::ED25519,
                synthetic_keypair().0.public_key().as_ref()
            )
            .verify(&bytes, &got)
            .is_err()
        );
    }
}
