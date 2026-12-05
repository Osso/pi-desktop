# Background a child tool

Desktop can request that a live child move its current tool call to a background job. This does not start a second copy or cancel the call.

## What it must do

- [ ] Show **Background** only on the matching unfinished tool row when the selected child's history response identifies a detachable call. Ctrl+B in the child transcript requests the same action.
- [ ] Send the selected session, child ID and tool-call ID. A stale click must not target a replacement. A reply must not change the parent or a sibling transcript.
- [ ] Without a reported call, neither control may send a detach request. Parent Ctrl+B keeps its existing behavior.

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
