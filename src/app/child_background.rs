//! A manual detach belongs to one child and one live tool call, never the parent.

use gpui_kit::Context;
use serde_json::{Value, json};

use super::{ChatView, hosts::Selected};
use crate::transcript::{Row, ToolStatus, Transcript};

#[derive(Default)]
pub(super) struct ChildBackground {
    /// Detachable calls the runtime reported for this child, oldest first.
    pub call_ids: Vec<String>,
    /// Request ID and the tool call the user chose before sending it.
    pub(super) pending_request: Option<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChildToolTarget {
    pub owner: Selected,
    pub agent_id: String,
    pub tool_call_id: String,
}

impl ChildBackground {
    /// Keep only reported calls that are unfinished rows of this transcript.
    pub(super) fn read_targets(&mut self, data: &Value, transcript: &Transcript) {
        let reported = data["detachableToolCallIds"]
            .as_array()
            .into_iter()
            .flatten();
        self.call_ids = reported
            .filter_map(Value::as_str)
            .filter(|id| is_unfinished_call(transcript, id))
            .map(str::to_owned)
            .collect();
    }
}

fn is_unfinished_call(transcript: &Transcript, id: &str) -> bool {
    let unfinished =
        |status: ToolStatus| matches!(status, ToolStatus::Running | ToolStatus::Pending);
    !id.is_empty()
        && transcript.rows().iter().any(|row| match row {
            Row::Tool(tool) => tool.id == id && unfinished(tool.status),
            _ => false,
        })
}

impl ChatView {
    fn detachable_child(&self) -> Option<(&Selected, &super::agents::ChildView)> {
        let child = self.session.child.as_ref()?;
        if self.body_view()
            || self.session.worker_stopped
            || child.background.pending_request.is_some()
        {
            return None;
        }
        Some((self.session.selected.as_ref()?, child))
    }

    /// Every call of the shown child that a click may detach now, oldest first.
    pub(super) fn child_tool_targets(&self) -> impl DoubleEndedIterator<Item = ChildToolTarget> {
        self.detachable_child()
            .into_iter()
            .flat_map(|(owner, child)| {
                let calls = &child.background.call_ids;
                calls.iter().map(move |id| ChildToolTarget {
                    owner: owner.clone(),
                    agent_id: child.id.clone(),
                    tool_call_id: id.clone(),
                })
            })
    }

    /// Ctrl+B detaches the newest reported call, as the TUI does.
    pub(super) fn child_tool_target(&self) -> Option<ChildToolTarget> {
        self.child_tool_targets().next_back()
    }

    pub(super) fn background_child_tool(
        &mut self,
        target: &ChildToolTarget,
        cx: &mut Context<Self>,
    ) {
        let Some((owner, child)) = self.detachable_child() else {
            return;
        };
        if owner != &target.owner
            || child.id != target.agent_id
            || !child.background.call_ids.contains(&target.tool_call_id)
        {
            return;
        }
        self.session.manual_detach_sequence += 1;
        let id = format!("child-detach:{}", self.session.manual_detach_sequence);
        let command = json!({"type":"detach_agent_tool", "id":id, "agentId":target.agent_id, "toolCallId":target.tool_call_id});
        match self.queue_rpc(command, cx) {
            Ok(()) => {
                self.session
                    .child
                    .as_mut()
                    .unwrap()
                    .background
                    .pending_request = Some((id, target.tool_call_id.clone()))
            }
            Err(error) => self.notice(error, true, cx),
        }
        cx.notify();
    }

    pub(super) fn child_background_reply(&mut self, event: &Value, cx: &mut Context<Self>) {
        let Some(child) = &mut self.session.child else {
            return;
        };
        let Some((pending, call)) = child.background.pending_request.take() else {
            return;
        };
        if event["id"].as_str() != Some(pending.as_str()) {
            child.background.pending_request = Some((pending, call));
            return;
        }
        child.background.call_ids.retain(|id| *id != call);
        let (text, error) = match event["success"] == true {
            true => ("Detached child tool to background job".to_owned(), false),
            false => {
                let reason = event["error"].as_str().unwrap_or("unknown error");
                let text = format!("Could not move child tool to background: {reason}");
                (text, true)
            }
        };
        self.notice(text, error, cx);
    }
}

#[cfg(test)]
mod tests;
