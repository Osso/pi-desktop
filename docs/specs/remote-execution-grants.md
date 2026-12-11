# Remote execution grants

This computer refuses remote tools and sub-agents (`server.allowRemoteExecution: false`). The session menu lets one session on another machine of the user's own account run tools and sub-agents here.

## What it must do

- [x] Show "Tools and sub-agents on <this host>" in a main session row's [capabilities](session-capabilities.md), checked while granted; a click grants or revokes. Clickable only for a session on another machine of account 0 while local settings have `allowRemoteExecution: false`; otherwise disabled with the reason (`session runs here`, `allowed for all sessions`). No entry for sub-agent rows or a second account's machines (changed 2026-12-11, user request to list all capabilities).
- [x] Grant, revoke and list through the local `pi server --stdio` (`grant_remote_execution`, `revoke_remote_execution`, `list_remote_grants`), never through the hub. The Pi server refuses these commands from its hub link.
- [x] No per-run prompt. A granted session, its later sub-agents and their tool calls run here; other sessions stay refused. Revoke refuses later calls, including the granted session's already open tool session.
- [x] Show a notice on success or with the server's error (for example `not_managed` for a session that is not running).

## How it works

- Pi: `packages/coding-agent/docs/server.md`, "Granting one session" and the grant commands. This computer keeps only the SHA-256 of each token; the grantee machine keeps the token for that session.

## Implementation inventory

- `src/remote_grants.rs`: local stdio exchange and settings check.
- `src/app/row_menu/capabilities.rs`: menu entry, state and notices.

## Tests asserting this spec

- Inline tests in `src/remote_grants.rs` (fake Pi server), and `src/app/row_menu/capabilities/tests.rs` (`a_remote_main_session_lists_tools_and_the_capabilities_kept_on_its_machine`, `the_tools_item_is_disabled_with_its_reason_or_absent`).
- Pi: `test/suite/server-remote-grant.test.ts` (real processes).
- Live (2026-12-01, `/tmp/grantprobe.py`): granted session ran `bash` and `spawn_agent` on aso; ungranted and revoked sessions were refused.
- Live (2026-12-01): `src/remote_grants.rs` against the real local Pi server listed the grants and returned `not_managed` for a session that does not run.

## Known gaps (current cycle)

- [x] Menu clicks: `live_session_menu_grants_and_revokes_remote_execution` (ignored; run with `PI_DESKTOP_LIVE_GRANT_SESSION=<id> cargo test -- --ignored`) clicks the item twice (grant, then revoke) in a headless window against the real local Pi server and a running agent-server session (passed 2026-12-01). Not clicked on the user's display.
