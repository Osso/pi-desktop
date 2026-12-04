# Child transcript recovery

When Desktop automatically reattaches to the same parent session, the user's selected child remains the reading target. See [the hub protocol](../pi-server-design.md) for attachment semantics.

## What it must do

- [x] If the recovered list contains the selected child, request its history once and show its current transcript.
- [x] If the recovered list omits the child, show the parent instead and do not request the absent child's history.
- [x] A later explicit selection takes precedence over an outstanding child lookup.

## Implementation and tests

`src/app/hosts.rs` handles the replacement snapshot and tests retained and removed children. `src/app/agents.rs` handles child selection and history receipts, and tests leaving a child while a request is pending. `src/server.rs` routes reads to the current attachment.
