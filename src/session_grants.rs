//! Session grants of a session on this computer: the Secrets Broker scopes
//! and appfw network rules allowed "for this pi session", listed and revoked
//! through the local `pi server --stdio` (`session_grants`). The server
//! resolves the session's root from its own metadata, so only sessions of
//! this computer can be asked.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use gpui_kit::BackgroundExecutor;
use serde_json::{Value, json};

use crate::remote_grants::request;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Broker,
    Network,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Broker => "broker",
            Self::Network => "network",
        }
    }

    fn service(self) -> &'static str {
        match self {
            Self::Broker => "Secrets Broker",
            Self::Network => "appfw",
        }
    }
}

/// One revoke command: one scope or rule, or every grant of a source.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Revoke {
    Scope(String),
    Rule(u64),
    All(Source),
}

impl Revoke {
    pub(crate) fn frame(&self, session_id: &str) -> Value {
        let (source, selector) = match self {
            Self::Scope(scope) => (Source::Broker, Some(("scope", json!(scope)))),
            Self::Rule(id) => (Source::Network, Some(("ruleId", json!(id)))),
            Self::All(source) => (*source, None),
        };
        let mut frame = json!({"id": "6", "type": "session_grants", "sessionId": session_id,
            "action": "revoke", "source": source.name()});
        if let Some((key, value)) = selector {
            frame[key] = value;
        }
        frame
    }

    pub(crate) fn source(&self) -> Source {
        match self {
            Self::Scope(_) => Source::Broker,
            Self::Rule(_) => Source::Network,
            Self::All(source) => *source,
        }
    }
}

/// A revoke succeeded only when its service answered `ok`: an absent daemon
/// replies `unavailable` with success. Other commands' replies pass.
pub(crate) fn check_revoke_reply(frame: &Value, reply: &Value) -> Result<()> {
    if frame["type"] != "session_grants" {
        return Ok(());
    }
    let service = match frame["source"].as_str() {
        Some("network") => Source::Network.service(),
        _ => Source::Broker.service(),
    };
    match reply["status"].as_str() {
        Some("ok") => Ok(()),
        Some("unavailable") => bail!("{service} is not available"),
        _ => bail!("Invalid {service} revoke reply"),
    }
}

/// One grant, with the words the menu shows and the command that revokes it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SessionGrant {
    pub(crate) title: String,
    pub(crate) revoke: Revoke,
}

/// Only a service that answered can confirm that it has no grants.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SessionGrants {
    pub(crate) grants: Vec<SessionGrant>,
    pub(crate) sources: Vec<Source>,
}

pub(crate) async fn list(session_id: &str, executor: &BackgroundExecutor) -> Result<SessionGrants> {
    let read = |source| {
        list_source(session_id, source, executor, |frame| {
            request(frame, executor)
        })
    };
    let (broker, network) = futures::join!(read(Source::Broker), read(Source::Network));
    let mut grants = SessionGrants::default();
    for (source, reply) in [(Source::Broker, broker?), (Source::Network, network?)] {
        grants.add(source, &reply)?;
    }
    Ok(grants)
}

/// A daemon can be temporarily unavailable when the menu reopens. Only retry reads.
async fn list_source<F: Future<Output = Result<Value>>>(
    session_id: &str,
    source: Source,
    executor: &BackgroundExecutor,
    mut send: impl FnMut(Value) -> F,
) -> Result<Value> {
    let frame = list_frame(session_id, source);
    let mut reply = send(frame.clone()).await?;
    for delay_ms in [50, 100] {
        if reply["status"] != "unavailable" {
            break;
        }
        let jitter = SystemTime::now().duration_since(UNIX_EPOCH)?.subsec_nanos() % 25;
        executor
            .timer(Duration::from_millis(delay_ms + u64::from(jitter)))
            .await;
        reply = send(frame.clone()).await?;
    }
    Ok(reply)
}

fn list_frame(session_id: &str, source: Source) -> Value {
    json!({"id": "5", "type": "session_grants", "sessionId": session_id,
        "action": "list", "source": source.name()})
}

impl SessionGrants {
    fn add(&mut self, source: Source, reply: &Value) -> Result<()> {
        match reply["status"].as_str() {
            Some("unavailable") => return Ok(()),
            Some("ok") => {}
            _ => bail!("Invalid {} grants reply", source.service()),
        }
        let field = match source {
            Source::Broker => "grants",
            Source::Network => "rules",
        };
        let entries = reply[field]
            .as_array()
            .with_context(|| format!("{} reply has no {field}", source.service()))?;
        for entry in entries {
            let grant = match source {
                Source::Broker => broker_grant(entry)?,
                Source::Network => network_grant(entry)?,
            };
            self.grants.push(grant);
        }
        self.sources.push(source);
        Ok(())
    }
}

fn broker_grant(entry: &Value) -> Result<SessionGrant> {
    let scope = entry["scope"]
        .as_str()
        .context("Broker grant has no scope")?;
    let title = match entry["label"].as_str().filter(|label| !label.is_empty()) {
        Some(label) => format!("Secrets Broker: {scope} ({label})"),
        None => format!("Secrets Broker: {scope}"),
    };
    Ok(SessionGrant {
        title,
        revoke: Revoke::Scope(scope.to_owned()),
    })
}

fn network_grant(entry: &Value) -> Result<SessionGrant> {
    let id = entry["id"].as_u64().context("Network rule has no id")?;
    let port = entry["port"]
        .as_u64()
        .map_or_else(|| "all ports".to_owned(), |port| format!("port {port}"));
    let protocol = entry["protocol"].as_str().unwrap_or_default();
    let title = format!(
        "Network: {} {port} {protocol}",
        destination_text(&entry["destination"])
    );
    Ok(SessionGrant {
        title: title.trim_end().to_owned(),
        revoke: Revoke::Rule(id),
    })
}

/// appfw's destination: `{"kind":"host","host":"example.org"}` shows its
/// values other than the kind, or the kind alone (e.g. a network class).
fn destination_text(destination: &Value) -> String {
    let Some(fields) = destination.as_object() else {
        return destination
            .as_str()
            .map_or_else(|| destination.to_string(), str::to_owned);
    };
    let values: Vec<String> = fields
        .iter()
        .filter(|(key, _)| *key != "kind")
        .map(|(_, value)| {
            value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned)
        })
        .collect();
    match values.is_empty() {
        true => fields["kind"].as_str().unwrap_or("any").to_owned(),
        false => values.join(" "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_grants::exchange;

    const FAKE_PI: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fake_pi_grants.py"
    );

    fn send(frame: Value) -> Result<Value> {
        futures::executor::block_on(exchange(FAKE_PI, frame))
    }

    fn list_through_fake(session_id: &str) -> Result<SessionGrants> {
        let mut grants = SessionGrants::default();
        for source in [Source::Broker, Source::Network] {
            grants.add(source, &send(list_frame(session_id, source))?)?;
        }
        Ok(grants)
    }

    #[test]
    fn session_grants_list_both_sources_through_local_stdio() {
        let grants = list_through_fake("s1").unwrap();
        assert_eq!(grants.sources, [Source::Broker, Source::Network]);
        let shown: Vec<_> = grants
            .grants
            .iter()
            .map(|grant| (grant.title.as_str(), grant.revoke.clone()))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "Secrets Broker: mysql-gc:prod (Production)",
                    Revoke::Scope("mysql-gc:prod".into())
                ),
                ("Network: example.org port 443 tcp", Revoke::Rule(3)),
            ]
        );
        let without_broker = list_through_fake("s2").unwrap();
        assert_eq!(
            without_broker,
            SessionGrants {
                grants: vec![],
                sources: vec![Source::Network]
            }
        );
        let refused = list_through_fake("other").unwrap_err();
        assert_eq!(
            refused.to_string(),
            "Session metadata not found (not_found)"
        );
    }

    #[gpui_kit::test]
    fn reopening_after_a_revoke_recovers_the_remaining_scopes(cx: &mut gpui_kit::TestAppContext) {
        use futures::FutureExt as _;
        let executor = cx.executor();
        let mut replies = [
            json!({"status":"unavailable"}),
            json!({"status":"ok", "grants":[{"scope":"external"}, {"scope":"prod"}, {"scope":"replication"}]}),
        ].into_iter();
        let read = list_source("s1", Source::Broker, &executor, |frame| {
            assert_eq!(frame["action"], "list");
            assert_eq!(frame["source"], "broker");
            std::future::ready(Ok(replies.next().unwrap()))
        });
        futures::pin_mut!(read);
        assert!(read.as_mut().now_or_never().is_none());
        cx.background_executor
            .advance_clock(Duration::from_millis(100));
        let reply = read.now_or_never().unwrap().unwrap();
        let mut grants = SessionGrants::default();
        grants.add(Source::Broker, &reply).unwrap();
        let scopes: Vec<_> = grants
            .grants
            .into_iter()
            .map(|grant| grant.revoke)
            .collect();
        assert_eq!(
            scopes,
            ["external", "prod", "replication"].map(|s| Revoke::Scope(s.into()))
        );
    }

    #[test]
    fn session_grant_revokes_send_the_selected_scope_or_rule() {
        assert_eq!(
            Revoke::Scope("mysql-gc:prod".into()).frame("s1"),
            json!({"id":"6", "type":"session_grants", "sessionId":"s1", "action":"revoke",
                "source":"broker", "scope":"mysql-gc:prod"})
        );
        assert_eq!(
            Revoke::Rule(3).frame("s1"),
            json!({"id":"6", "type":"session_grants", "sessionId":"s1", "action":"revoke",
                "source":"network", "ruleId":3})
        );
        assert_eq!(
            Revoke::All(Source::Network).frame("s1"),
            json!({"id":"6", "type":"session_grants", "sessionId":"s1", "action":"revoke",
                "source":"network"})
        );
        for revoke in [
            Revoke::Scope("mysql-gc:prod".into()),
            Revoke::Rule(3),
            Revoke::All(Source::Broker),
        ] {
            let frame = revoke.frame("s1");
            check_revoke_reply(&frame, &send(frame.clone()).unwrap()).unwrap();
        }
        // An absent daemon answers with success but revokes nothing.
        let frame = Revoke::All(Source::Broker).frame("s2");
        let error = check_revoke_reply(&frame, &send(frame.clone()).unwrap()).unwrap_err();
        assert_eq!(error.to_string(), "Secrets Broker is not available");
    }

    #[test]
    fn a_malformed_grant_list_is_an_error_not_an_empty_list() {
        let mut grants = SessionGrants::default();
        let error = grants
            .add(Source::Network, &json!({"status":"ok"}))
            .unwrap_err();
        assert_eq!(error.to_string(), "appfw reply has no rules");
        let error = grants
            .add(
                Source::Broker,
                &json!({"status":"ok", "grants":[{"label":"x"}]}),
            )
            .unwrap_err();
        assert_eq!(error.to_string(), "Broker grant has no scope");
        assert!(
            grants
                .add(Source::Broker, &json!({"status":"denied"}))
                .is_err()
        );
    }
}
