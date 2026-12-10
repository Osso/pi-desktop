//! The Background button on the open session's running tool. The runtime's
//! `detach_running_tool` moves its newest detachable call, with no call ID, so
//! the button shows only when one call can be that call. A call with a `host`
//! that names another machine runs there, and the runtime cannot detach it.

use super::{ChatView, hosts::Selected};
use crate::transcript::{Row, ToolRow, ToolStatus, Transcript};

/// The tools the runtime can move to a background job.
const DETACHABLE_TOOLS: [&str; 2] = ["bash", "pyrun_eval"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ParentToolTarget {
    pub owner: Selected,
    pub tool_call_id: String,
}

/// A running call the runtime on `session_host` can move to a background job.
fn is_detachable(tool: &ToolRow, session_host: &str) -> bool {
    let host = tool.args["host"].as_str().map(str::trim);
    tool.status == ToolStatus::Running
        && DETACHABLE_TOOLS.contains(&tool.name.as_str())
        && host.is_none_or(|host| host == session_host)
}

/// The only running call of a tool that can be detached, if there is exactly one.
fn single_detachable_call<'a>(transcript: &'a Transcript, session_host: &str) -> Option<&'a str> {
    let mut running = transcript.rows().iter().filter_map(|row| match row {
        Row::Tool(tool) if is_detachable(tool, session_host) => Some(tool.id.as_str()),
        _ => None,
    });
    let first = running.next()?;
    running.next().is_none().then_some(first)
}

impl ChatView {
    /// The open session's call that the Background button may detach now.
    pub(super) fn parent_tool_target(&self) -> Option<ParentToolTarget> {
        let owner = self.session.selected.as_ref()?;
        if self.session.child.is_some()
            || self.body_view()
            || self.session.worker_stopped
            || self.session.loading
        {
            return None;
        }
        if !self.session.main.is_running() {
            return None;
        }
        let session_host = &self.hosts.list.get(owner.host)?.host_id;
        Some(ParentToolTarget {
            owner: owner.clone(),
            tool_call_id: single_detachable_call(&self.session.main, session_host)?.to_owned(),
        })
    }

    /// A Background click: detach only if the clicked call is still the target.
    pub(super) fn background_parent_tool(
        &mut self,
        target: &ParentToolTarget,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.parent_tool_target().as_ref() == Some(target) {
            self.detach_parent_tool(cx);
        }
    }
}

#[cfg(test)]
mod tests;
