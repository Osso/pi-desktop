//! Extension dialogs pi sends as `extension_ui_request` (`select`, `confirm`,
//! `input`, `editor`) and the `extension_ui_response` that answers each.
//! Tool approval prompts arrive as `select` dialogs.

use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub enum DialogKind {
    Select {
        options: Vec<String>,
    },
    Confirm {
        message: String,
    },
    /// `secret`: mask the entry (a masked field also keeps it off the
    /// clipboard).
    Input {
        placeholder: String,
        secret: bool,
    },
    Editor {
        prefill: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dialog {
    pub id: String,
    pub title: String,
    pub kind: DialogKind,
}

impl Dialog {
    /// Decode a dialog request; `None` for other methods.
    pub fn from_event(event: &Value) -> Option<Self> {
        let text = |key: &str| event[key].as_str().unwrap_or_default().to_owned();
        let kind = match event["method"].as_str()? {
            "select" => DialogKind::Select {
                options: event["options"]
                    .as_array()?
                    .iter()
                    .filter_map(|o| o.as_str().map(str::to_owned))
                    .collect(),
            },
            "confirm" => DialogKind::Confirm {
                message: text("message"),
            },
            "input" => DialogKind::Input {
                placeholder: text("placeholder"),
                secret: event["secret"] == true,
            },
            "editor" => DialogKind::Editor {
                prefill: text("prefill"),
            },
            _ => return None,
        };
        Some(Self {
            id: event["id"].as_str()?.to_owned(),
            title: text("title"),
            kind,
        })
    }

    /// Answer a `select` with option `index`; `None` when out of range.
    pub fn select_response(&self, index: usize) -> Option<Value> {
        let DialogKind::Select { options } = &self.kind else {
            return None;
        };
        Some(self.response("value", options.get(index)?.as_str().into()))
    }

    pub fn confirm_response(&self, confirmed: bool) -> Value {
        self.response("confirmed", confirmed.into())
    }

    /// Answer an `input` or `editor` with `text`.
    pub fn text_response(&self, text: &str) -> Value {
        self.response("value", text.into())
    }

    pub fn cancel_response(&self) -> Value {
        self.response("cancelled", true.into())
    }

    fn response(&self, field: &str, value: Value) -> Value {
        let mut response = json!({"type": "extension_ui_response", "id": self.id});
        response[field] = value;
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_select_round_trip() {
        let dialog = Dialog::from_event(&json!({
            "type": "extension_ui_request", "id": "d1", "method": "select",
            "title": "Approve bash?\n{\"command\": \"ls\"}",
            "options": ["Allow once", "Allow always", "Deny"], "timeout": 1000,
        }))
        .unwrap();
        assert_eq!(dialog.title, "Approve bash?\n{\"command\": \"ls\"}");
        assert_eq!(
            dialog.select_response(2),
            Some(json!({"type": "extension_ui_response", "id": "d1", "value": "Deny"}))
        );
        assert_eq!(dialog.select_response(3), None);
        assert_eq!(
            dialog.cancel_response(),
            json!({"type": "extension_ui_response", "id": "d1", "cancelled": true})
        );
    }

    #[test]
    fn confirm_input_and_editor_answers() {
        let request = |method: &str, extra: Value| {
            let mut event =
                json!({"type": "extension_ui_request", "id": "x", "method": method, "title": "T"});
            event
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            Dialog::from_event(&event).unwrap()
        };
        let confirm = request("confirm", json!({"message": "Clear session?"}));
        assert_eq!(
            confirm.kind,
            DialogKind::Confirm {
                message: "Clear session?".into()
            }
        );
        assert_eq!(
            confirm.confirm_response(false),
            json!({"type":"extension_ui_response", "id":"x", "confirmed":false})
        );
        let editor = request("editor", json!({"prefill": "a\nb"}));
        assert_eq!(
            editor.kind,
            DialogKind::Editor {
                prefill: "a\nb".into()
            }
        );
        assert_eq!(
            editor.text_response("edited\nsecond line"),
            json!({"type":"extension_ui_response", "id":"x", "value":"edited\nsecond line"})
        );
        assert_eq!(
            request("input", json!({"placeholder": "name"})).text_response("pi"),
            json!({"type": "extension_ui_response", "id": "x", "value": "pi"})
        );
        assert_eq!(
            Dialog::from_event(&json!({"id": "n", "method": "notify"})),
            None
        );
    }

    #[test]
    fn input_secret_flag() {
        let input = |extra: Value| {
            let mut event = json!({"type": "extension_ui_request", "id": "s", "method": "input",
                "title": "OpenRouter API key", "placeholder": "Enter secret"});
            event
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            Dialog::from_event(&event).unwrap().kind
        };
        let kind = |secret| DialogKind::Input {
            placeholder: "Enter secret".into(),
            secret,
        };
        assert_eq!(input(json!({"secret": true})), kind(true));
        assert_eq!(input(json!({})), kind(false));
        assert_eq!(input(json!({"secret": false})), kind(false));
    }
}
