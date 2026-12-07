//! Pending device requests belong to the machine that runs the listener.

use super::*;

#[derive(Debug, PartialEq, Eq)]
pub struct DeviceRequest {
    pub fingerprint: String,
    pub device: Option<String>,
    pub source_ip: String,
    pub first_seen: i64,
    pub last_seen: i64,
}

impl DeviceRequest {
    fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            fingerprint: value["fingerprint"].as_str()?.to_owned(),
            device: value["device"].as_str().map(str::to_owned),
            source_ip: value["sourceIp"].as_str()?.to_owned(),
            first_seen: unix_seconds_of(&value["firstSeen"])?,
            last_seen: unix_seconds_of(&value["lastSeen"])?,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub enum DeviceDecision {
    Approve,
    Deny,
}

impl DeviceDecision {
    fn command(self) -> &'static str {
        match self {
            Self::Approve => "approve_device",
            Self::Deny => "deny_device",
        }
    }

    pub(crate) fn verb(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Deny => "deny",
        }
    }
}

impl Host {
    pub(super) fn request_device_requests(&mut self) {
        self.request(
            json!({"type": "list_device_requests"}),
            Pending::ListDeviceRequests,
        );
    }

    pub(super) fn replace_device_requests(&mut self, data: &Value) -> Vec<HostEvent> {
        if !self.is_online() {
            return Vec::new();
        }
        let requests = data["requests"].as_array().and_then(|entries| {
            entries
                .iter()
                .map(DeviceRequest::from_value)
                .collect::<Option<Vec<_>>>()
        });
        let Some(requests) = requests else {
            return vec![HostEvent::DeviceRequestFailed(format!(
                "{} sent an invalid access request list",
                self.host_id
            ))];
        };
        self.device_requests = requests;
        Vec::new()
    }

    pub(super) fn queue_device_decision(
        &mut self,
        fingerprint: &str,
        decision: DeviceDecision,
    ) -> Result<(), String> {
        self.require_online()?;
        if !self
            .device_requests
            .iter()
            .any(|request| request.fingerprint == fingerprint)
        {
            return Err(format!(
                "The access request is no longer listed on {}",
                self.host_id
            ));
        }
        self.request(
            json!({"type": decision.command(), "fingerprint": fingerprint}),
            Pending::DecideDeviceRequest {
                fingerprint: fingerprint.to_owned(),
                decision,
            },
        );
        Ok(())
    }
}
