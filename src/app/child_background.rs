//! A manual detach belongs to one child and one live tool call, never the parent.

use gpui_kit::Context;
use serde_json::{Value, json};

use super::{ChatView, hosts::Selected};
use crate::transcript::{Row, ToolStatus, Transcript};

#[derive(Default)]
pub(super) struct ChildBackground {
    pub call_id: Option<String>,
    /// Request ID and the tool call the user chose before sending it.
    pending_request: Option<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChildToolTarget {
    pub owner: Selected,
    pub agent_id: String,
    pub tool_call_id: String,
}

impl ChildBackground {
    pub(super) fn read_target(&mut self, data: &Value, transcript: &Transcript) {
        self.call_id = data["detachableToolCallId"]
            .as_str()
            .filter(|id| {
                !id.is_empty()
                    && transcript.rows().iter().rev().any(|row| match row {
                        Row::Tool(tool) => {
                            tool.id == *id
                                && matches!(tool.status, ToolStatus::Running | ToolStatus::Pending)
                        }
                        _ => false,
                    })
            })
            .map(str::to_owned);
    }
}

impl ChatView {
    pub(super) fn child_tool_target(&self) -> Option<ChildToolTarget> {
        let child = self.child.as_ref()?;
        if self.body_view() || self.worker_stopped || child.background.pending_request.is_some() {
            return None;
        }
        Some(ChildToolTarget {
            owner: self.selected.clone()?,
            agent_id: child.id.clone(),
            tool_call_id: child.background.call_id.clone()?,
        })
    }

    pub(super) fn background_child_tool(
        &mut self,
        target: &ChildToolTarget,
        cx: &mut Context<Self>,
    ) {
        if self.child_tool_target().as_ref() != Some(target) {
            return;
        }
        self.manual_detach_sequence += 1;
        let id = format!("child-detach:{}", self.manual_detach_sequence);
        let command = json!({"type":"detach_agent_tool", "id":id, "agentId":target.agent_id, "toolCallId":target.tool_call_id});
        match self.queue_rpc(command, cx) {
            Ok(()) => {
                self.child.as_mut().unwrap().background.pending_request =
                    Some((id, target.tool_call_id.clone()))
            }
            Err(error) => self.notice(error, true, cx),
        }
        cx.notify();
    }

    pub(super) fn child_background_reply(&mut self, event: &Value, cx: &mut Context<Self>) {
        let Some(child) = &mut self.child else { return };
        let Some((pending, call)) = &child.background.pending_request else {
            return;
        };
        if event["id"].as_str() != Some(pending) {
            return;
        }
        if child.background.call_id.as_ref() == Some(call) {
            child.background.call_id = None;
        }
        child.background.pending_request = None;
        let (text, error) = if event["success"] != true {
            let reason = event["error"].as_str().unwrap_or("unknown error");
            (
                format!("Could not move child tool to background: {reason}"),
                true,
            )
        } else if event["data"]["detached"] == true {
            ("Detached child tool to background job".into(), false)
        } else {
            ("The child tool was not detached.".into(), false)
        };
        self.notice(text, error, cx);
    }
}

#[cfg(test)]
mod tests;
