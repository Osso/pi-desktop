# Background the open session's tool

The open session's running `bash` or `pyrun_eval` card has a **Background** button that moves the call to a background job, as Ctrl+B does. The user approved the button on 2026-12-05. For a child agent's tools, see [child tool backgrounding](child-tool-background.md).

Wire: `{type:"detach_running_tool", id}` in the session's `session_rpc`. The runtime moves its newest detachable call; the command names no call, so Desktop shows the button only where that call is known.

## What it must do

- [x] Show Background on a running `bash` or `pyrun_eval` card of the open main session while its turn runs, only when it is the one such running call. With two or more, no card shows it; once one ends, the other does.
- [x] A call whose `host` names another machine runs there, and the runtime cannot detach it: it shows no Background and is not counted. A call whose `host` names the session's own machine counts as local (bug 2026-12-08).
- [x] A click sends one `detach_running_tool` to that session. A held click on a call that finished, or on another session's call after a switch, sends nothing.
- [x] The reply shows "Detached tool to background job", or "No running tool could move to the background" when the runtime moved nothing (Ctrl+B shows the same).
- [x] A child transcript shows only the child's own Background buttons.
- [x] A collapsed work-log group shows its last six entries and any running calls outside those six, so their Background buttons stay reachable (user decision 2026-12-05). **SHOW N MORE** counts only entries that remain hidden. If no entries are hidden, the group shows no expand button.

## How it works

- [Desktop session RPC](../pi-server-design.md)

## Implementation inventory

- `src/app/parent_background.rs`: which call shows the button and the click check.
- `src/app/rows.rs`: the button on the tool card.
- `src/app.rs`: the request and its reply notice.

## Tests asserting this spec

- `src/app/parent_background/tests.rs`: click on a Pyrun card next to a running `read`, two running calls, a held click on a finished call, a reply that moved nothing, and a running call before the last six entries. That call keeps its Background button and the group has no expand button while it runs. When the call ends, **SHOW 1 MORE** appears and clicking it expands the group.

## Known gaps (current cycle)

- [x] Live check 2026-12-05 (VERIFIED): build dc03f4d in a private display, connected through the agent-server hub, with a disposable `aso` session: Background showed on the running `pyrun_eval` card; a click gave "Detached tool to background job" within 3 s and the turn went on.
- [ ] A `bash` call under a bwrap sandbox profile cannot detach (INFERRED from the runtime code); its button gets the "No running tool" notice.
