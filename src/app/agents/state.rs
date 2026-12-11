/// Pending agent snapshots, scheduled refresh, and transcript request sequence.
#[derive(Default)]
pub(in crate::app) struct AgentSyncState {
    /// `agent_updated` snapshots not yet applied; flushed every 3 s.
    pub(in crate::app) agent_updates: Vec<serde_json::Value>,
    pub(in crate::app) agent_refresh: Option<gpui_kit::Task<()>>,
    /// Polls `get_agent_messages` while the shown child is a running
    /// background job; its output grows without any snapshot change.
    pub(in crate::app) background_poll: Option<gpui_kit::Task<()>>,
    pub(in crate::app) child_request_sequence: u64,
}
