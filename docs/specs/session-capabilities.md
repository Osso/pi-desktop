# Session capabilities

Right-click a main session and open **Capabilities** in the [settings section of the row menu](../../README.md#session-and-agent-row-menus) to see its permissions and their current state.

## What it must do

- [x] Show one **Capabilities** submenu. It contains these items in order: tools and sub-agents on this computer, computer use, local network, browser use, WARP access, Pi server control, Allow deployments and Allow journal access (when applicable), authsudo, config-guard access (when applicable), session grants. Sub-agent rows have none. A second account's machine has no tools item.
- [x] **Tools and sub-agents on `<this host>`** ([remote execution grants](remote-execution-grants.md)): checked when the local server lists a grant for the session; a click grants or revokes it. Disabled with the reason when the session runs on this computer (`(session runs here)`), when local settings do not refuse remote execution (`(allowed for all sessions)`, also when `settings.json` is absent), or when the grant list fails (the error text).
- [x] **Computer use** ([computer use](computer-use.md)): checked from the summary's `computerUse`. On this computer a click sends `set_computer_use` with the opposite state through the local `pi server --stdio`. Remote items are disabled as `Computer use (set on <machine>)` unless the exception below applies. The check mark still follows `computerUse`.
- [x] On Desktop on `aso`, enable the Computer use item for a primary `agent-server` main session when it has an explicit **Tools and sub-agents on `aso`** grant or when Computer use is already on, so the user can turn it off after grant removal. Send the change through direct primary SSH stdio, never through the hub link. [Server enforcement is pending](computer-use.md#computer-use-on-aso-from-an-agent-server-session).
- [x] **Local network** (`localNetwork`, `set_local_network`): Allows access to LAN, private, and link-local addresses only. Internet access stays unchanged.
- [x] **Browser use** (`browserUse`, `set_browser_use`): Allows the session to obtain browser capability tokens.
- [x] **WARP access** (`warpAccess`, `set_warp_access`): On `aso`, appfw controls the session's traffic over Cloudflare WARP.
- [x] **Pi server control** (`serverControl`, `set_server_control`, user request 2026-12-18): Allows the session to start, stop, resume and restart other sessions, set capabilities, and change server or session settings. Pi server enforces it. Off by default; the server seeds it on for Maintenance.
- [x] Show both independent switches below when the host reports `deployEligible: true` for a main session, with or without a `projectId`. The host decides which sessions are eligible. Otherwise, show only switches with active grants for revocation. Changing either switch leaves an unloaded session unloaded.
- [x] **Allow deployments** (`allowDeployments`, `set_allow_deployments`): Controls deployment signing and API access together, without changing Local network. The grant covers the selected session’s worker, including local tools and sub-agents that run in the same process. Other sessions, forks, and remote workers do not inherit the grant.
- [x] **Allow journal access** (`journalAccess`, `set_journal_access`): Permit signed Release Manager `app.logs` requests only for the project's app. This does not grant system journal access or change deployment or LAN permissions.
- [x] **Keep open** (`keepOpen`, `set_keep_open`, user request 2026-12-18) is a session setting, not a capability (user request 2026-12-24). Show it directly below **Capabilities** in the main session row menu, never in the submenu: Pi server does not unload the session after 5 idle minutes. Off by default; on for the Supervisor.
- [x] For all seven flags, the check mark follows the Boolean in the session summary. Each flag defaults to off, including when its field is absent. Sub-agents inherit the other five settings. A click sends the matching command with `sessionId` and the opposite Boolean value in `enabled`, without a dialog. Show server errors even if the server saved the setting.
- [x] Route all seven commands through local `pi server --stdio` for local sessions. From `aso`, use direct SSH stdio, not the hub link, for sessions on the online primary `agent-server`. No Tools grant or running session is required. On other remotes, show the checked state but disable the item.
- [x] **authsudo**: Clicking the unchecked item on a running local main session opens a Pi Desktop approval with `Allow for this pi session` and `Deny`. Approval does not run a command. A click on a checked item revokes the grant. A stopped local main session can revoke an existing grant but cannot request one.
- [x] Authd scopes the grant to the UID and active root session. Archiving the root invalidates session grants from the menu or command prompt. Restoring it requires fresh approval. Policy denials still apply. See authd `docs/specs/pi-session-authsudo.md`.
- [x] The authsudo item has its own checked state. If its lookup fails or is unavailable, disable only that item. A broker or network lookup failure does not disable authsudo.
- [ ] When the authsudo lookup fails, show the reported reason in the disabled item. For a remote lookup, also show the name of the hub queried. Do not grant or revoke authsudo access as a result of the failure.
- [x] **Config-guard access** (user decision 2026-12-22; pi-rust `docs/specs/session-grants.md`, "Local authsudo grants"): for a session on this computer, checked when the session may edit guarded config files. A click revokes the access without a question; the notice gives the result. There is no action to add access: without access, show the disabled item `Config-guard access (none)`. Hide the item when the server answers `unavailable` or `invalid_request`, and for a session on another machine. When the state is unknown, show `(check failed)` or `(needs active local session)`, never `(none)`. The requests are `session_grants` with `source: "authsudo"` and `action: "list_config_access"` or `"revoke_config_access"`; they do not change the authsudo grant.
- [x] **Session grants** (pi-rust `docs/specs/session-grants.md`): for a session on this computer, a submenu with one item per Secrets Broker scope (`Secrets Broker: <scope> (<label>)`) and appfw network rule (`Network: <destination> port <port> <protocol>`). A click revokes it without a question; the notice gives the result. `Revoke all` follows when there is more than one broker or network grant and revokes those grants only. Retry an unavailable service's list request twice, never its revoke. Show `Session grants (none)` only when both services confirm empty lists. Keep any grants that the other service returned. If there are no entries to display, disable the item with the unavailable service's name when only one answers, `(not available)` when neither answers, with the error text when the listing fails or is refused, and `(only for sessions on <this host>)` for a session on another machine.
- [x] Show `(checking…)` for pending lookups. Refresh only the Capabilities submenu when the answers arrive. Keep Session grants nested inside it.
- [ ] The remote authsudo item shows `(checking…)` while it waits for the hub’s answer. A remote session with no pending lookup opens with complete menu state.
- [x] Local capability requests go through the local `pi server --stdio`. The **Session grants** submenu remains local-only; its network rules are separate from **Local network**.
- [x] For authsudo, use `session_grants` with `sessionId`, `source: "authsudo"`, and `action: "list"`, `"grant"`, or `"revoke"`. The reply has `status: "ok"` with a Boolean `granted`, or `status: "unavailable"`.

### Remote authsudo

- [ ] Enable remote authsudo only for main sessions on the primary account’s own `agent-server` hub, and only when that hub reports `hello.authsudoProofRequired: true`. Leave authsudo disabled for secondary accounts and spokes. Local authsudo does not use this proof and is unchanged.
- [ ] Send authsudo `session_grants` list, grant, and revoke requests over a direct SSH stdio connection to that same hub, not over the desktop’s hub connection. Sign each request with Ed25519. For those sessions, also sign answers to questions that the hub marks as authsudo. If the client cannot sign a required request or answer, do not send it unsigned.
- [ ] To activate the feature, install the Ed25519 private key at `$XDG_CONFIG_HOME/pi-desktop/authsudo-key.pk8` on the desktop with mode `0600`. Pin the matching public key on the primary hub with `server.authsudoPublicKey`. Do not commit or log private key material.
- [ ] Treat the key as authorization for any process or person that can read it. A valid signature proves access to the key, not human presence or approval.

## How it works

- The desktop uses `ring` 0.17 for Ed25519 signing with the PKCS#8 private key.
- `session_grants` (`{"type":"session_grants","sessionId","action":"list|revoke","source":"broker|network"}`, revoke with `scope` or `ruleId`, none for all of a source) is not refused through the hub link, but the server resolves the session's root from its own control DB and talks to its own daemons. Live probe 2026-12-11: agent-server's server answers `unavailable` for both sources (no broker, no appfw there); aso lists real broker grants; an unknown session gets `not_found`. Asking agent-server about its sessions would therefore show nothing, and aso does not know their metadata, so the menu lists grants only for this computer's sessions.

## Implementation inventory

- `src/app/row_menu/capabilities.rs`: the items, their state and clicks, including authsudo.
- `src/authsudo.rs`: local stdio list, grant, and revoke for authsudo; list and revoke for config-guard access.
- `src/session_grants.rs`: local stdio list and revoke for broker and network grants.
- `src/remote_grants.rs`, `src/computer_use.rs`: stdio commands for tools, Computer use, Local network, Browser use, and WARP access.

## Tests asserting this spec

- `src/app/row_menu/capabilities/tests.rs` and `src/remote_grants.rs`: Use the `session_flags_` test prefix for shared coverage of checked and disabled states, local and direct primary commands, wrong-host refusal, and errors after saving a flag.
- `src/app/row_menu/capabilities/tests.rs`: authsudo order, local and remote state, stopped-session revoke, independent lookup failures and exclusion from `Revoke all`.
- `src/app/row_menu/capabilities/tests.rs`: `config_guard_access_can_be_revoked_but_not_added`.
- `src/authsudo.rs` with `tests/fixtures/fake_pi_grants.py`: local stdio replies and refusal of malformed or mismatched results.
- `src/app/row_menu/capabilities/tests.rs`: `a_remote_main_session_lists_tools_and_the_capabilities_kept_on_its_machine`, `the_tools_item_is_disabled_with_its_reason_or_absent`, `computer_use_on_this_computer_toggles_the_summarys_state`, `session_grants_list_each_grant_with_its_revoke_and_revoke_all`, `session_grants_without_grants_are_disabled_with_the_reason`, `each_capability_click_sends_its_local_server_command` (the exact `grant_remote_execution`, `set_computer_use` and `session_grants` revoke frames of each click).
- `src/session_grants.rs`: `reopening_after_a_revoke_recovers_the_remaining_scopes` covers a delayed broker list. `session_grants_without_grants_are_disabled_with_the_reason` in `src/app/row_menu/capabilities/tests.rs` distinguishes incomplete and empty replies.
- `src/session_grants.rs` (fake local Pi server `tests/fixtures/fake_pi_grants.py`): `session_grants_list_both_sources_through_local_stdio`, `session_grant_revokes_send_the_selected_scope_or_rule` (an `unavailable` revoke is an error), `a_malformed_grant_list_is_an_error_not_an_empty_list`.

## Known gaps

- [ ] Broker and network grants of a session on another machine (e.g. an agent-server tree whose `host=aso` tools hold aso broker grants) are not listed: neither server can resolve that root for the desktop today.
- [ ] Not clicked on the user's display: tests assert each click's frames and run those frames against the fake local server. The ignored live test `live_session_menu_grants_and_revokes_remote_execution` clicks the tools item in a headless window; it was not run in this cycle.
