//! Resolve a clicked user message against the attached session's active branch.
//! History and streaming RPCs carry messages, not session entry IDs.

use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use crate::tree::{PromptKey, prompt_entry};

const PREFIX: &str = "clicked-prompt:";

#[derive(Default)]
pub(super) struct RollbackRequest {
    sequence: u64,
    prompt: Option<PromptKey>,
}

/// The rollback picker’s double-Esc gesture and pending message rollback request.
#[derive(Default)]
pub(super) struct RollbackState {
    /// The first Esc of a double Esc (the rollback picker).
    pub(super) last_escape: Option<std::time::Instant>,
    pub(super) rollback: RollbackRequest,
}

impl ChatView {
    pub(super) fn request_message_rollback(
        &mut self,
        session: &super::hosts::Selected,
        key: &PromptKey,
        cx: &mut Context<Self>,
    ) {
        if self.session.child.is_some() || self.session.selected.as_ref() != Some(session) {
            return;
        }
        self.rollback_state.rollback.sequence += 1;
        let id = format!("{PREFIX}{}", self.rollback_state.rollback.sequence);
        self.rollback_state.rollback.prompt = Some(key.clone());
        self.send(json!({"type":"get_tree", "id":id}), cx);
    }

    pub(super) fn cancel_message_rollback(&mut self) {
        self.rollback_state.rollback.prompt = None;
    }

    pub(super) fn on_message_rollback(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        let Some(sequence) = event["id"].as_str().and_then(|id| id.strip_prefix(PREFIX)) else {
            return false;
        };
        if sequence.parse::<u64>().ok() != Some(self.rollback_state.rollback.sequence) {
            return true;
        }
        let Some(key) = self.rollback_state.rollback.prompt.take() else {
            return true;
        };
        if event["success"] != true {
            let error = event["error"].as_str().unwrap_or("unknown error");
            self.notice(format!("Cannot open session tree: {error}"), true, cx);
            return true;
        }
        let data = &event["data"];
        let found = crate::tree_wire::with_tree(&data["tree"], |tree| {
            prompt_entry(tree, data["leafId"].as_str(), &key)
        });
        match found {
            Ok(Some(id)) => {
                self.choose_tree_target(&id, data["branchSummarySkipPrompt"] != true, cx)
            }
            Ok(None) => self.notice(
                "Cannot identify this prompt on the current branch. No rollback was made.".into(),
                true,
                cx,
            ),
            Err(error) => self.notice(format!("Cannot open session tree: {error}"), true, cx),
        }
        true
    }
}
