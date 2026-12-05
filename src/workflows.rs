//! Serializable extension UI state supported by pi RPC.

use std::collections::BTreeMap;

use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WidgetPlacement {
    #[default]
    AboveEditor,
    BelowEditor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Widget {
    pub key: String,
    pub lines: Vec<String>,
    pub placement: WidgetPlacement,
}

#[derive(Debug, Default)]
pub struct Workflows {
    widgets: BTreeMap<String, Widget>,
}

impl Workflows {
    /// Apply a `setWidget` RPC event (statuses, goal and
    /// mission included, belong to the footer data).
    pub fn apply(&mut self, event: &Value) -> bool {
        if event["type"].as_str() != Some("extension_ui_request") {
            return false;
        }
        match event["method"].as_str() {
            Some("setWidget") => self.apply_widget(event),
            _ => false,
        }
    }

    fn apply_widget(&mut self, event: &Value) -> bool {
        let key = event["widgetKey"].as_str().unwrap_or_default();
        if key.is_empty() {
            return true;
        }
        if event["widgetLines"].is_null() {
            self.widgets.remove(key);
        } else if let Some(lines) = event["widgetLines"].as_array() {
            let lines = lines
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let placement = match event["widgetPlacement"].as_str() {
                Some("belowEditor") => WidgetPlacement::BelowEditor,
                _ => WidgetPlacement::AboveEditor,
            };
            self.widgets.insert(
                key.to_owned(),
                Widget {
                    key: key.to_owned(),
                    lines,
                    placement,
                },
            );
        }
        true
    }

    pub fn widgets(&self, placement: WidgetPlacement) -> impl Iterator<Item = &Widget> {
        self.widgets
            .values()
            .filter(move |widget| widget.placement == placement)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn updating_widget_placement_moves_it_and_clear_only_removes_that_key() {
        let mut workflows = Workflows::default();
        workflows.apply(&json!({
            "type":"extension_ui_request", "method":"setWidget",
            "widgetKey":"build", "widgetLines":["step 1", "step 2"],
            "widgetPlacement":"belowEditor"
        }));
        let widget = workflows
            .widgets(WidgetPlacement::BelowEditor)
            .next()
            .unwrap();
        assert_eq!(widget.lines, ["step 1", "step 2"]);
        assert_eq!(workflows.widgets(WidgetPlacement::AboveEditor).count(), 0);
        for (key, text) in [("notes", "keep me"), ("build", "finished")] {
            workflows.apply(&json!({
                "type":"extension_ui_request", "method":"setWidget",
                "widgetKey": key, "widgetLines": [text]
            }));
        }
        let above = |state: &Workflows| {
            state
                .widgets(WidgetPlacement::AboveEditor)
                .map(|widget| (widget.key.clone(), widget.lines.clone()))
                .collect::<Vec<_>>()
        };
        let notes = (String::from("notes"), vec![String::from("keep me")]);
        assert_eq!(
            above(&workflows),
            [("build".into(), vec!["finished".into()]), notes.clone()]
        );
        assert_eq!(workflows.widgets(WidgetPlacement::BelowEditor).count(), 0);
        workflows.apply(&json!({
            "type":"extension_ui_request", "method":"setWidget",
            "widgetKey":"build", "widgetLines":null
        }));
        assert_eq!(above(&workflows), [notes]);
    }
}
