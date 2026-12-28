//! The model and thinking level that new sessions of a machine start with.

use serde_json::{Value, json};

use super::{Host, HostEvent, Hosts, Pending};

#[derive(Clone, Debug, PartialEq)]
pub struct ModelChoice {
    pub provider: String,
    pub id: String,
    pub thinking_levels: Vec<String>,
}

impl ModelChoice {
    fn parse(data: &Value) -> Option<Self> {
        let levels = data["thinkingLevels"].as_array()?.iter();
        Some(Self {
            provider: data["provider"].as_str()?.to_owned(),
            id: data["id"].as_str()?.to_owned(),
            thinking_levels: levels
                .map(|level| level.as_str().map(str::to_owned))
                .collect::<Option<_>>()?,
        })
    }

    pub fn label(&self) -> String {
        format!("{}/{}", self.provider, self.id)
    }
}

/// What the machine last reported.
#[derive(Clone, Debug, PartialEq)]
pub struct Defaults {
    /// Provider and model ID, `None` while not set. The model need not be in `models`.
    pub model: Option<(String, String)>,
    pub thinking_level: Option<String>,
    pub models: Vec<ModelChoice>,
}

impl Defaults {
    fn parse(data: &Value) -> Option<Self> {
        let text = |key: &str| data[key].as_str().map(str::to_owned);
        Some(Self {
            model: text("provider").zip(text("modelId")),
            thinking_level: text("thinkingLevel"),
            models: (data["models"].as_array()?.iter())
                .map(ModelChoice::parse)
                .collect::<Option<_>>()?,
        })
    }

    pub fn is_model(&self, choice: &ModelChoice) -> bool {
        (self.model.as_ref())
            .is_some_and(|(provider, id)| *provider == choice.provider && *id == choice.id)
    }
}

/// A change of the defaults; the other default stays as it is.
#[derive(Clone, Debug, PartialEq)]
pub enum DefaultChange {
    Model { provider: String, id: String },
    ThinkingLevel(String),
}

impl DefaultChange {
    fn command(&self) -> Value {
        match self {
            Self::Model { provider, id } => {
                json!({"type": "set_default_model", "provider": provider, "modelId": id})
            }
            Self::ThinkingLevel(level) => {
                json!({"type": "set_default_model", "thinkingLevel": level})
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct DefaultModel {
    /// A reading or a change waits for its reply.
    pub busy: bool,
    pub error: Option<String>,
    pub last: Option<Defaults>,
}

impl Host {
    fn request_default_model(&mut self, command: Value) -> Result<(), String> {
        self.require_online()?;
        if !self.default_model.busy {
            self.default_model.busy = true;
            self.request(command, Pending::DefaultModel);
        }
        Ok(())
    }

    pub(super) fn replace_default_model(&mut self, data: &Value) -> Vec<HostEvent> {
        self.default_model.busy = false;
        match Defaults::parse(data) {
            Some(defaults) => {
                self.default_model.error = None;
                self.default_model.last = Some(defaults);
            }
            None => {
                let error = "The pi server sent default models that this app cannot read.";
                self.default_model.error = Some(error.into());
            }
        }
        Vec::new()
    }

    pub(super) fn default_model_failed(&mut self, code: &str, text: &str) -> Vec<HostEvent> {
        self.default_model.busy = false;
        self.default_model.error = Some(match code {
            "unknown_command" => {
                "The pi server on this machine is too old for this setting. Update it.".into()
            }
            _ => text.to_owned(),
        });
        Vec::new()
    }
}

impl Hosts {
    pub fn read_default_model(&mut self, host: usize) -> Result<(), String> {
        let command = json!({"type": "get_default_model"});
        self.on_host(host, |machine| machine.request_default_model(command))
    }

    pub fn change_default_model(
        &mut self,
        host: usize,
        change: &DefaultChange,
    ) -> Result<(), String> {
        self.on_host(host, |machine| {
            machine.request_default_model(change.command())
        })
    }
}
