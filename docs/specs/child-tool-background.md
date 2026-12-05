# Background a child tool

Desktop can request that a live child move a running tool call to a background job. This does not start a second copy or cancel the call.

Wire: the selected child's `get_agent_messages` reply may include `data.detachableToolCallIds`, oldest first; the key is omitted when there are none. Desktop sends `{type:"detach_agent_tool", id, agentId, toolCallId}`. Success has no data. An error is shown in the child transcript, with no fallback.

## What it must do

- [x] Show **Background** on each reported call that is an unfinished tool row of the selected child. Ctrl+B in the child transcript detaches the newest reported call.
- [x] Send the selected session, child ID and tool-call ID. A stale click must not target a replacement. A reply must not change the parent or a sibling transcript.
- [x] A reported ID that is unknown or finished in the transcript gets no control. Without a reported call, neither control sends a request.
- [x] A refusal is shown in the child transcript, and that call is no longer offered.
- [x] Parent Ctrl+B keeps its existing behavior.

## How it works

- [Desktop session RPC](../pi-server-design.md)

## Implementation inventory

- `src/app/agents.rs`: accepts only the current child's history response.
- `src/app/child_background.rs`: validates the target, sends the request and handles the reply.
- `src/app/rows.rs`, `src/app.rs`: row button and keyboard action.

## Tests asserting this spec

- `src/app/child_background/tests.rs`: simulated tool rows, keyboard and mouse input, concurrent parent call, and late RPC replies.
- `src/app/submission_tests.rs`: parent Ctrl+B and its receipts.

## Known gaps (current cycle)

- [ ] Verify a disposable child tool against a runtime that implements checked detachment.

## Out of scope

- Detaching arbitrary historical tool calls or cancelling jobs.
