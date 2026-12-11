# Computer use

Agents may change focus and send input on the user's display only when the user allows it for their session (user request, 2026-12-11: "disable computer use for agents by default and add it as an option to enable in the right click menu").

## What it must do

- [x] Computer use is off for every session until the user allows it.
- [x] The row menu of a main session shows "Computer use" in its [capabilities](session-capabilities.md), checked when it is on; on this computer a click switches it. For a session on another machine it is disabled, "Computer use (set on <machine>)" (changed 2026-12-11, user request to list all capabilities). Sub-agent rows have no entry.
- [x] The label follows the session summary's `computerUse` (absent when off). Set and clear only through the local `pi server --stdio` (`set_computer_use {sessionId, enabled}`), never through the hub; the server refuses it from the hub link (`not_allowed`).
- [x] Show a notice on success ("Computer use allowed for <session>") or with the server's error.
- [ ] Pi gives the tool processes of an allowed session and its sub-agents `PI_COMPUTER_USE=1` (Pi Rust).
- [ ] niri refuses actions, virtual keyboard/pointer and send-keys/send-click to agent processes (`PI_CODING_AGENT=true`) without `PI_COMPUTER_USE=1`, and tells the agent to ask the user for this menu entry (Maintenance, patched niri).

## How it works

- Pi keeps the flag per session in its control DB (it survives restarts and resume). A session's effective flag is its own or any ancestor main session's, read at each tool process spawn; running processes keep their environment. Same local-only path as [remote execution grants](remote-execution-grants.md).
- Only this computer's server can switch it, so no other machine, including the hub, can enable input on this display.

## Implementation inventory

- `src/computer_use.rs`: the local stdio commands.
- `src/app/row_menu/capabilities.rs`: the menu entry, its state and notices (shared with the other capabilities).

## Tests asserting this spec

- `src/computer_use.rs` inline test: set and clear through a fake local Pi server (`tests/fixtures/fake_pi_grants.py`), including a `not_managed` error.
- `src/app/row_menu/capabilities/tests.rs`: `computer_use_on_this_computer_toggles_the_summarys_state`, `a_remote_main_session_lists_tools_and_the_capabilities_kept_on_its_machine` (disabled on another machine).
