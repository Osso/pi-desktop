# Child transcript recovery

When Desktop automatically reattaches to the same parent session, the user's selected child remains the reading target. See [the hub protocol](../pi-server-design.md) for attachment semantics.

## What it must do

- [x] If the recovered list contains the selected child, request its history once for that recovery, even if the recovered revision differs from the revision before reattachment. Show the returned transcript without making a second request for the recovered revision. Later updates to the selected child can still refresh its history.
- [x] If the recovered list omits the child, show the parent instead and do not request the absent child's history. The recovered list sets sidebar membership for all children. An earlier update cannot restore an omitted child; a later update can add it again.
- [x] Selecting the same child again while the list is loading keeps the lookup active. Selecting the parent or a different child cancels that lookup for the original child.
- [x] Background poll ticks skip transcript reads for the selected child while the recovered child list is pending. Polling resumes if the list still contains that child.
- [x] If a terminal status update arrives for the selected background job while the recovered child list is pending, update its existing card without requesting transcript history. If the list request fails, keep the updated card and do not request history for that update.
- [x] If the list request fails or returns no list, show the error without immediately retrying. A later update for the selected child can refresh its history.

## Implementation and tests

`src/app/hosts.rs` handles the replacement snapshot. `reattach_refreshes_the_selected_child_only_while_listed` in `src/app/hosts/tests.rs` checks that recovery makes one history request for a changed revision and none when the list omits the child. `background_poll_waits_for_recovered_child_membership` in the same file checks that a poll tick skips the read while the list is pending and that polling resumes after recovery. `a_job_can_finish_while_the_recovery_list_is_pending` in the same file checks that the existing card shows completion without a history request, even when the list request fails. `src/app/agents.rs` handles child selection and history receipts, and tests leaving a child while a request is pending. `src/server.rs` routes reads to the current attachment.
