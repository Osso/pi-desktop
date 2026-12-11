# Remote execution grants

This computer refuses remote tools and sub-agents (`server.allowRemoteExecution: false`). The session menu lets one session on another machine of the user's own account run tools and sub-agents here.

## What it must do

- [x] Show "Allow tools and sub-agents on <this host>" or "Revoke tools and sub-agents on <this host>" in the row menu of a main session on another machine of account 0, only while local settings have `allowRemoteExecution: false`. No entry for sub-agent rows or a second account's machines.
- [x] Grant, revoke and list through the local `pi server --stdio` (`grant_remote_execution`, `revoke_remote_execution`, `list_remote_grants`), never through the hub. The Pi server refuses these commands from its hub link.
- [x] No per-run prompt. A granted session, its later sub-agents and their tool calls run here; other sessions stay refused. Revoke refuses later calls, including the granted session's already open tool session.
- [x] Show a notice on success or with the server's error (for example `not_managed` for a session that is not running).

## How it works

- Pi: `packages/coding-agent/docs/server.md`, "Granting one session" and the grant commands. This computer keeps only the SHA-256 of each token; the grantee machine keeps the token for that session.

## Implementation inventory

- `src/remote_grants.rs`: local stdio exchange and settings check.
- `src/app/row_menu/local_switch.rs`: menu entry, label and notices.

## Tests asserting this spec

- Inline tests in `src/remote_grants.rs` (fake Pi server), and `src/app/row_menu/tests.rs`.
- Pi: `test/suite/server-remote-grant.test.ts` (real processes).
- Live (2026-12-01, `/tmp/grantprobe.py`): granted session ran `bash` and `spawn_agent` on aso; ungranted and revoked sessions were refused.
- Live (2026-12-01): `src/remote_grants.rs` against the real local Pi server listed the grants and returned `not_managed` for a session that does not run.

## Known gaps (current cycle)

- [x] Menu clicks: `live_session_menu_grants_and_revokes_remote_execution` (ignored; run with `PI_DESKTOP_LIVE_GRANT_SESSION=<id> cargo test -- --ignored`) clicks Allow and Revoke in a headless window against the real local Pi server and a running agent-server session (passed 2026-12-01). Not clicked on the user's display.
