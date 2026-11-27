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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationKind {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub id: u64,
    pub message: String,
    pub kind: NotificationKind,
}

#[derive(Debug, Default)]
pub struct Workflows {
    widgets: BTreeMap<String, Widget>,
    notifications: Vec<Notification>,
    next_notification_id: u64,
}

impl Workflows {
    /// Apply a `setWidget` or `notify` RPC event (statuses, goal and
    /// mission included, belong to the footer data).
    pub fn apply(&mut self, event: &Value) -> bool {
        if event["type"].as_str() != Some("extension_ui_request") {
            return false;
        }
        match event["method"].as_str() {
            Some("setWidget") => self.apply_widget(event),
            Some("notify") => {
                self.push_notification(event);
                true
            }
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

    fn push_notification(&mut self, event: &Value) {
        let kind = match event["notifyType"].as_str() {
            Some("warning") => NotificationKind::Warning,
            Some("error") => NotificationKind::Error,
            _ => NotificationKind::Info,
        };
        self.next_notification_id += 1;
        self.notifications.push(Notification {
            id: self.next_notification_id,
            message: event["message"].as_str().unwrap_or_default().to_owned(),
            kind,
        });
    }

    pub fn widgets(&self, placement: WidgetPlacement) -> impl Iterator<Item = &Widget> {
        self.widgets
            .values()
            .filter(move |widget| widget.placement == placement)
    }

    pub fn notifications(&self) -> &[Notification] {
        &self.notifications
    }

    /// A new prompt or command: the earlier output has been read.
    pub fn clear_notifications(&mut self) {
        self.notifications.clear();
    }

    pub fn dismiss_notification(&mut self, id: u64) {
        self.notifications
            .retain(|notification| notification.id != id);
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

    #[test]
    fn notifications_keep_severity_and_can_be_dismissed() {
        let mut workflows = Workflows::default();
        workflows.apply(&json!({
            "type":"extension_ui_request", "method":"notify",
            "message":"Tool needs attention", "notifyType":"warning"
        }));
        let notification = &workflows.notifications()[0];
        assert_eq!(notification.message, "Tool needs attention");
        assert_eq!(notification.kind, NotificationKind::Warning);
        workflows.dismiss_notification(notification.id);
        assert!(workflows.notifications().is_empty());
    }
}
