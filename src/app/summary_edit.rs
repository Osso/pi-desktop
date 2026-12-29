//! Edit a compaction entry without navigating the session tree.

use gpui_kit::*;
use serde_json::{Value, json};

use super::{ChatView, composer::set_value_at_end, hosts::Selected};

const REFRESH_PREFIX: &str = "summary-refresh:";

pub(super) struct SummaryEdit {
    owner: Selected,
    entry_id: String,
    draft: String,
    phase: Phase,
}

enum Phase {
    Loading(String),
    Editing { initial: Option<String> },
    Saving(String),
    Restoring,
}

impl SummaryEdit {
    pub(super) fn composer_draft(&self) -> &str {
        &self.draft
    }

    pub(super) fn is_editable(&self) -> bool {
        matches!(self.phase, Phase::Editing { initial: None })
    }

    pub(super) fn status(&self) -> &'static str {
        match self.phase {
            Phase::Loading(_) => "Loading compaction summary… (Esc cancels)",
            Phase::Saving(_) => "Saving compaction summary…",
            _ => "Editing compaction summary (Enter saves, Esc cancels)",
        }
    }
}

pub(super) fn is_summary_refresh(event: &Value) -> bool {
    event["id"]
        .as_str()
        .is_some_and(|id| id.starts_with(REFRESH_PREFIX))
}

/// The running compaction summary and the state of editing a summary.
#[derive(Default)]
pub(super) struct SummaryState {
    /// A `/tree` branch summary is running; Esc stops it.
    pub(super) summarizing: bool,
    pub(super) edit: Option<SummaryEdit>,
    pub(super) edit_sequence: u64,
}

impl ChatView {
    pub(super) fn start_summary_edit(&mut self, command: &Value, cx: &mut Context<Self>) {
        let Some(owner) = self.session.selected.clone() else {
            return;
        };
        let Some(entry_id) = command["entryId"].as_str() else {
            return;
        };
        if self.summary.edit.is_some()
            || self.composer.draft_owner.as_ref() != Some(&owner)
            || self.composer_pending()
        {
            return;
        }
        self.select_main(cx);
        self.summary.edit_sequence += 1;
        let phase = if command["materialize"] == true {
            let id = format!("summary-load:{}", self.summary.edit_sequence);
            if let Err(error) = self.queue_rpc(
                json!({"type":"materialize_compaction_summary", "id":id, "entryId":entry_id}),
                cx,
            ) {
                self.notice(error, true, cx);
                return;
            }
            Phase::Loading(id)
        } else {
            Phase::Editing {
                initial: Some(command["summary"].as_str().unwrap_or_default().to_owned()),
            }
        };
        self.summary.edit = Some(SummaryEdit {
            owner,
            entry_id: entry_id.to_owned(),
            draft: self.input.read(cx).value().to_string(),
            phase,
        });
        self.composer.history = None;
        cx.notify();
    }

    /// Replace the editor text only in the owning draft, before switching drafts.
    pub(super) fn sync_summary_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .summary
            .edit
            .as_ref()
            .is_some_and(|edit| Some(&edit.owner) != self.session.selected.as_ref())
        {
            self.cancel_summary_edit(true, cx);
        }
        let Some(edit) = self.summary.edit.as_mut() else {
            return;
        };
        let text = match &mut edit.phase {
            Phase::Editing { initial } => initial.take(),
            Phase::Restoring => {
                let edit = self.summary.edit.take().unwrap();
                debug_assert_eq!(self.composer.draft_owner.as_ref(), Some(&edit.owner));
                Some(edit.draft)
            }
            _ => None,
        };
        if let Some(text) = text {
            self.input
                .update(cx, |input, cx| set_value_at_end(input, text, window, cx));
        }
    }

    /// Consume Enter whenever an edit is active, including while loading or saving.
    pub(super) fn submit_summary_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(edit) = self.summary.edit.as_ref() else {
            return false;
        };
        if self.session.selected.as_ref() != Some(&edit.owner)
            || self.composer.draft_owner.as_ref() != Some(&edit.owner)
            || !edit.is_editable()
        {
            return true;
        }
        self.summary.edit_sequence += 1;
        let id = format!("summary-save:{}", self.summary.edit_sequence);
        let command = json!({"type":"update_compaction_summary", "id":id, "entryId":edit.entry_id,
            "summary":self.input.read(cx).value().to_string()});
        match self.queue_rpc(command, cx) {
            Ok(()) => self.summary.edit.as_mut().unwrap().phase = Phase::Saving(id),
            Err(error) => self.notice(error, true, cx),
        }
        cx.notify();
        true
    }

    pub(super) fn cancel_summary_edit(&mut self, leaving: bool, cx: &mut Context<Self>) -> bool {
        let Some(edit) = self.summary.edit.as_mut() else {
            return false;
        };
        if !leaving && matches!(edit.phase, Phase::Saving(_)) {
            return true;
        }
        let loading = matches!(edit.phase, Phase::Loading(_))
            && self.session.selected.as_ref() == Some(&edit.owner);
        let pending = matches!(edit.phase, Phase::Saving(_) | Phase::Restoring);
        edit.phase = Phase::Restoring;
        if loading {
            self.send(
                json!({"type":"abort_compaction_summary_materialization"}),
                cx,
            );
        }
        if !pending {
            self.notice("Compaction summary edit cancelled".into(), false, cx);
        }
        cx.notify();
        true
    }

    /// The attachment ended, so no reply comes for the edit's request.
    pub(super) fn interrupt_summary_edit(&mut self) {
        let Some(edit) = self.summary.edit.as_mut() else {
            return;
        };
        let message = match edit.phase {
            Phase::Loading(_) => {
                edit.phase = Phase::Restoring;
                "The connection was lost before the compaction summary loaded."
            }
            Phase::Saving(_) => {
                edit.phase = Phase::Editing { initial: None };
                "The connection was lost: the compaction summary may not be saved. Your text is still in the editor; save it again."
            }
            Phase::Editing { .. } | Phase::Restoring => return,
        };
        self.session_action_errors.push(message.into());
    }

    pub(super) fn on_summary_edit_response(
        &mut self,
        event: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if event["type"] != "response" {
            return false;
        }
        let command = event["command"].as_str().unwrap_or_default();
        match command {
            "materialize_compaction_summary" | "update_compaction_summary" => {
                self.finish_summary_request(event, cx)
            }
            "abort_compaction_summary_materialization" => {
                if event["success"] != true {
                    self.notice(
                        format!("Could not abort materialization: {}", event["error"]),
                        true,
                        cx,
                    );
                }
            }
            _ => return false,
        }
        true
    }

    fn finish_summary_request(&mut self, event: &Value, cx: &mut Context<Self>) {
        let Some(edit) = self.summary.edit.as_mut() else {
            return;
        };
        if self.session.selected.as_ref() != Some(&edit.owner) {
            return;
        }
        let loading = match &edit.phase {
            Phase::Loading(id) if event["id"] == *id => true,
            Phase::Saving(id) if event["id"] == *id => false,
            _ => return,
        };
        if event["success"] != true {
            edit.phase = if loading {
                Phase::Restoring
            } else {
                Phase::Editing { initial: None }
            };
            self.notice(
                format!("{} failed: {}", event["command"], event["error"]),
                true,
                cx,
            );
        } else if loading {
            if let Some(summary) = event["data"]["summary"].as_str() {
                edit.phase = Phase::Editing {
                    initial: Some(summary.to_owned()),
                };
            } else {
                edit.phase = Phase::Restoring;
                self.notice("Compaction summary edit cancelled".into(), false, cx);
            }
        } else {
            edit.phase = Phase::Restoring;
            self.refresh_updated_summary(cx);
        }
        cx.notify();
    }

    fn refresh_updated_summary(&mut self, cx: &mut Context<Self>) {
        self.notice("Compaction summary updated".into(), false, cx);
        self.send(json!({"type":"get_messages", "id":format!("{REFRESH_PREFIX}{}", self.summary.edit_sequence)}), cx);
    }
}

#[cfg(test)]
mod tests;
