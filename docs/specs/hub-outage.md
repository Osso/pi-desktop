# Hub outage

The sessions of the computer that runs Pi Desktop work while the hub is off (user request, 2026-12-28).

## What it must do

- [x] Link directly to the pi server of this computer (`pi server --stdio`) from launch on, also while the hub is up. There is no direct link when the primary hub is this computer.
- [x] List, open, read and write this computer's sessions, and answer their questions and approvals, only through the direct link. Ignore what the hub reports about this computer, so no session or question shows twice. Take only its load and disk space from the hub.
- [x] While the hub is off, keep the sessions, questions and drafts of the other machines, and show these machines as **Offline**.
- [ ] When the hub announces a clean stop and disconnects, show a quiet grey **Updating** status instead of hub and machine errors. Apply the same rule to manual clean stops and restarts. Clear **Updating** when the hub reconnects. If it is still disconnected 10 seconds after the disconnect, show the normal hub and machine errors.
- [x] If the hub disconnects without a clean-stop announcement, show the normal hub and machine errors immediately.
- [ ] Apply the same 10-second rule to a machine whose hub reports a clean stop.
- [x] Do not add a link error to the open transcript of a machine whose hub reports a clean stop.
- [x] A successful direct handshake clears a local check failure.
- [ ] **Updating** changes only what the window shows. Reconnect and send messages as usual.
- [x] When a server returns, reconnect without an app restart: 2 s after the loss, then at intervals that double to 60 s. Link to the local server at once when its [check](local-server-startup.md) succeeds again.
- [x] If the Supervisor of this computer's sessions runs on the hub, show questions that wait for its review in the Inbox while the hub is off. Hide them again when the hub returns.
- [x] Never wait for a server in the window: an SSH time-out or a stalled connection does not block it.
- [x] Report a failed direct link once: while the header shows **Local server unavailable**, do not also show the link's error.

Moves between machines go through the hub, also for this computer's sessions.

## Known gaps (current cycle)

- [ ] Start the hub's 10-second window at disconnect. The current timer starts when the announcement arrives. The test delivers the announcement and disconnect together, so it does not distinguish the two.
- [ ] Verify the remote machine's timeout and that **Updating** does not change reconnection or message delivery.

## Out of scope

Pi Desktop does not change what the sessions themselves need from the hub's computer: a model proxy or a Supervisor that runs there is off too.

## Implementation inventory

- `src/hub.rs` (`direct_link`): The command of the direct link.
- `src/server/accounts.rs` (`add_direct`, `link_of`, `update_supervisor_reach`): Which link serves a machine, and whose questions are the user's.
- `src/app/hosts.rs`: Connect, reconnect and report each link.
- `src/host.rs`: Read and write each connection on its own threads.

## Tests asserting this spec

- `src/server/tests/direct_link.rs`: The hub never reached, lost and returned; no duplicates in either order of connection; Supervisor questions; moves.
- `src/app/hosts/tests.rs`: Update status and link errors after a stop announcement, a successful handshake, and an unannounced disconnect; transcript and local check errors during a restart.
- `src/app/tests/startup_attach.rs`: `--session` opens a session of this computer before the hub answers.
- `src/host/tests.rs`: Sending to a server that reads nothing returns at once.
