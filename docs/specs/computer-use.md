# Computer use

Agents may change focus and send input on the user's display only when the user allows it for their session (user request, 2026-12-11: "disable computer use for agents by default and add it as an option to enable in the right click menu").

## What it must do

- [x] Computer use is off for every session until the user allows it.
- [x] The row menu of a main session shows "Computer use" in its [capabilities](session-capabilities.md). The check mark follows the session summary's `computerUse` (absent when off). Sub-agent rows have no entry.
- [x] For a local session, a click switches computer use through the local `pi server --stdio` (`set_computer_use {sessionId, enabled}`). This does not require a remote execution grant.
- [x] Remote sessions outside the exception below show a disabled `Computer use (set on <machine>)` item. The check mark still follows `computerUse`.
- [x] The server refuses `set_computer_use` from the hub link (`not_allowed`). Desktop must not send it through that link.
- [x] Show a notice on success ("Computer use allowed for <session>") or with the server's error.
- [ ] Pi gives the tool processes of an allowed session and its sub-agents `PI_COMPUTER_USE=1` (Pi Rust).
- [ ] niri refuses actions, virtual keyboard/pointer and send-keys/send-click to agent processes (`PI_CODING_AGENT=true`) without `PI_COMPUTER_USE=1`, and tells the agent to ask the user for this menu entry (Maintenance, patched niri).

### Computer use on `aso` from an `agent-server` session

- [ ] Desktop on `aso` lets the user turn on Computer use for a main session on the primary `agent-server` only when the session has an explicit [Tools and sub-agents on `aso` grant](remote-execution-grants.md). A policy that permits remote execution for all sessions does not count as an explicit grant.
- [ ] Desktop lets the user turn Computer use off for that session even after the `aso` grant is removed. Both actions send `set_computer_use` through the direct primary SSH `pi server --stdio` connection to `agent-server`, never through the hub link.
- [ ] **Server enforcement pending:** When starting a tool process on `aso` for an `agent-server` session or one of its sub-agents, allow computer use only if the session's effective Computer use flag is on and its explicit `aso` grant is present. Neither permission alone allows computer use on `aso`. This does not change local computer use.

## How it works

- Pi keeps the flag per session in its control DB (it survives restarts and resume). A session's effective flag is its own or any ancestor main session's, read at each tool process spawn; running processes keep their environment.

## Implementation inventory

- `src/computer_use.rs`: the local stdio commands.
- `src/app/row_menu/capabilities.rs`: the menu entry, its state and notices (shared with the other capabilities).

## Tests asserting this spec

- `src/computer_use.rs` inline test: set and clear through a fake local Pi server (`tests/fixtures/fake_pi_grants.py`), including a `not_managed` error.
- `src/app/row_menu/capabilities/tests.rs`: `computer_use_on_this_computer_toggles_the_summarys_state`, `a_remote_main_session_lists_tools_and_the_capabilities_kept_on_its_machine` (disabled on another machine).
