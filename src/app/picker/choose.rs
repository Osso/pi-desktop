use super::*;

impl ChatView {
    pub(super) fn choose_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PickerState::Open(panel)) = self.picker.as_ref() else {
            return;
        };
        let kind = panel.picker.kind;
        let Some(item) = panel.picker.chosen() else {
            return;
        };
        let mut command = item.command.clone();
        if kind == PickerKind::TreeInstructions {
            command["customInstructions"] = json!(panel.picker.query().trim());
        }
        self.close_picker(window, cx);
        self.dispatch_picked(kind, command, window, cx);
    }

    fn dispatch_picked(
        &mut self,
        kind: PickerKind,
        command: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            PickerKind::TreeSummary if command.get("customInstructions").is_some() => {
                let item = PickerItem {
                    label: "Summarize with these instructions".into(),
                    detail: "Type them above, then Enter".into(),
                    command,
                };
                let picker = Picker::new(PickerKind::TreeInstructions, vec![item], None);
                self.open_picker(picker, window, cx);
            }
            _ if command.is_null() => self.notice("Already at this point".into(), false, cx),
            PickerKind::Fork => {
                if let Some(entry_id) = command["entryId"].as_str() {
                    self.branch_session(Some(entry_id), cx);
                }
            }
            PickerKind::Tree { summary_prompt } => {
                if command["type"] == "edit_compaction_summary" {
                    self.start_summary_edit(&command, cx);
                } else if let Some(id) = command["entryId"].as_str() {
                    self.choose_tree_target(id, summary_prompt, cx);
                }
            }
            PickerKind::TreeSummary | PickerKind::TreeInstructions => {
                self.navigate_tree(command, cx)
            }
            PickerKind::Session(_) => {
                let host = command["host"].as_u64().unwrap_or_default() as usize;
                let session_id = command["sessionId"].as_str().unwrap_or_default();
                self.select_session_row(host, session_id, cx);
            }
            _ => self.send(command, cx),
        }
    }
}
