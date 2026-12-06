# Session turn status

The sidebar and Ctrl+L session list show whether a server worker is working or idle.

## What it must do

- [x] Read `turn.busy` and `turn.since` from a session summary. When `turn` is present, show the turn state instead of reply speed. When `turn` is absent, the open sidebar row shows the last measured reply speed (`tok/s`), or the activity age if no speed was measured.
- [x] Show `working` for a busy turn. Show `idle` for the first minute of inactivity, then the elapsed idle time (for example, `idle 5m`). Use the turn timestamp, not the heartbeat.
- [x] Use the attached client's turn state for the open session. If the summary still reports the prior turn as busy, show `idle` without an age until the idle timestamp arrives.
- [x] Use muted text for idle and retain the existing working color. Hovering over the detail explains the state.

## How it works

- [Pi server protocol design](../pi-server-design.md#4-minimal-api-contract-and-desktop-slice)

## Implementation inventory

- `src/server/summary.rs`: session summary parsing.
- `src/picker.rs`: turn label and tooltip.
- `src/app/sidebar.rs`, `src/app/sessions_view.rs`: session row details.
- `src/app/hosts.rs`: the attached client's turn state.

## Tests asserting this spec

- `src/server/tests.rs`, and `src/app/sidebar/tests.rs`, `src/app/sessions_view/tests.rs` and the tests in `src/picker.rs`.
- Installed aso build `4be39b6`, private display: both views showed the idle and working tooltips. The Ctrl+L list rendered an unselected idle label dimmer than an unselected working label; the sidebar used its existing muted detail color for both unselected rows.

## Known gaps (current cycle)

- [ ] Color and hover behavior do not have an automated render test.

## Out of scope

- Changing the server protocol implementation or other session pickers.
