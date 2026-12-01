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
    fn widgets_update_clear_and_keep_placement() {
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
        workflows.apply(&json!({
            "type":"extension_ui_request", "method":"setWidget",
            "widgetKey":"build", "widgetLines":null
        }));
        assert_eq!(workflows.widgets(WidgetPlacement::BelowEditor).count(), 0);
    }
}
