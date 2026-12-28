//! Use of the proxy's Claude and Codex subscription logins, read by the hub.

use chrono::{DateTime, Local, Utc};

use super::*;

/// One limit's use, e.g. of the current week.
#[derive(Clone, Debug, PartialEq)]
pub struct LimitUse {
    pub used_percent: f64,
    pub resets_at: Option<DateTime<Utc>>,
}

impl LimitUse {
    /// None for malformed data; `Some(None)` for a login without this limit.
    fn parse(data: &Value) -> Option<Option<Self>> {
        if data.is_null() {
            return Some(None);
        }
        Some(Some(Self {
            used_percent: data["used_percent"].as_f64()?,
            resets_at: parse_reset(&data["resets_at"])?,
        }))
    }
}

/// Claude reports an ISO time, Codex Unix seconds.
fn parse_reset(value: &Value) -> Option<Option<DateTime<Utc>>> {
    match value {
        Value::Null => Some(None),
        Value::String(text) => Some(Some(DateTime::parse_from_rfc3339(text).ok()?.to_utc())),
        seconds => Some(Some(DateTime::from_timestamp(seconds.as_i64()?, 0)?)),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Subscription {
    pub provider: String,
    pub name: String,
    pub state: String,
    /// The account type as the provider reports it; absent when unknown.
    pub plan: Option<String>,
    /// The weekly and the five-hour limit, or why the login could not be read.
    pub limits: Result<[Option<LimitUse>; 2], String>,
}

impl Subscription {
    fn parse(data: &Value) -> Option<Self> {
        let limits = match data["quota_error"].as_str() {
            Some(error) => Err(error.to_owned()),
            None => {
                let quota = data["quota"].as_object()?;
                Ok([
                    LimitUse::parse(quota.get("weekly")?)?,
                    LimitUse::parse(quota.get("five_hour")?)?,
                ])
            }
        };
        Some(Self {
            provider: data["provider"].as_str()?.to_owned(),
            name: data["name"].as_str()?.to_owned(),
            state: data["state"].as_str().unwrap_or_default().to_owned(),
            plan: data["plan"].as_str().map(str::to_owned),
            limits,
        })
    }
}

/// The last reading stays shown while a new one runs and after it fails.
#[derive(Debug, Default)]
pub struct Subscriptions {
    pub reading: bool,
    pub error: Option<String>,
    /// The time and the logins, without the disabled ones.
    pub last: Option<(DateTime<Local>, Vec<Subscription>)>,
}

impl Host {
    /// Read the logins, unless a reading is already under way.
    pub(super) fn request_subscriptions(&mut self) -> Result<(), String> {
        self.require_online()?;
        if !self.subscriptions.reading {
            self.subscriptions.reading = true;
            self.request(
                json!({"type": "list_subscription_quotas"}),
                Pending::ListSubscriptions,
            );
        }
        Ok(())
    }

    pub(super) fn replace_subscriptions(&mut self, data: &Value) -> Vec<HostEvent> {
        let rows = data.as_array().and_then(|rows| {
            let enabled = rows.iter().filter(|row| row["state"] != "disabled");
            enabled.map(Subscription::parse).collect()
        });
        self.subscriptions.reading = false;
        match rows {
            Some(rows) => {
                self.subscriptions.error = None;
                self.subscriptions.last = Some((Local::now(), rows));
            }
            None => {
                let error = "The hub sent usage data that this app cannot read.";
                self.subscriptions.error = Some(error.into());
            }
        }
        Vec::new()
    }

    pub(super) fn subscriptions_failed(&mut self, code: &str, text: &str) -> Vec<HostEvent> {
        self.subscriptions.reading = false;
        self.subscriptions.error = Some(match code {
            "unknown_command" => {
                "The pi server on the hub is too old to read subscription usage. Update it.".into()
            }
            _ => text.to_owned(),
        });
        Vec::new()
    }
}
