# Logins

The Logins page manages subscription sign-ins on every machine behind the configured hubs, independently of the open session.

## What it must do

- [x] The sidebar has a Logins entry; `/login` and `/logout` open that page without issuing a session command.
- [ ] The entry is directly under Access requests.
- [x] When the open session's live turn fails with `loginRequired`, the Logins page opens on that session's machine with the provider row highlighted. A failed `prompt` response and a live assistant `message_end` (`stopReason: "error"`) both redirect. Background sessions, child views and history replay do not redirect. The error stays in the transcript.
- [x] On opening the page, list logins on every online machine. Mark expired subscriptions as Expired and list failures as Logins unavailable on this machine, without a transcript notice. Show the login state and expiry.
- [ ] Ignore successful and failed `list_logins` replies from a previous machine link. Neither can replace the current login list after the machine reconnects. This rule applies only to inventory reads.
- [ ] Show each subscription name. Open the authorization link in the browser and display it as a selectable, clickable link.
- [x] For code flow, accept a pasted authorization code or redirect URL. Submit with the returned login ID. Keep the input and show the failure inline when rejected.
- [x] When the authorization URL's `redirect_uri` is an `http` loopback URL (`localhost` or `127.0.0.1`) with an explicit port, pi-desktop listens on that port before opening the browser. A request to that path with `code` and `state` gets the "Login complete" page and is submitted as `finish_login` with the full callback URL. While listening the row shows "Waiting for the browser…" with the clickable, selectable authorization link and Cancel. Other requests get 400 and listening continues. If binding fails, the row shows "Could not listen on localhost:<port>: …; paste the code instead" and keeps the paste field as the documented fallback. Listening stops when the login finishes, fails, is cancelled, times out (10 minutes), or the Logins page is left. If the page is left before the authorization URL arrives, neither the listener nor the browser starts; the login waits on the page with its link.
- [x] For device flow, show Done instead of an input. Done refreshes the inventory; Cancel cancels the login attempt.
- [ ] Show the user code and verification link in device flow.
- [x] Log out requires confirmation before sending the logout request. Refresh inventory after completed actions.
- [ ] Never show subscription tokens.

## How it works

- [Hub protocol](../pi-server-design.md)

## Implementation inventory

- `src/app/logins.rs`: page, login input, confirmation and action state.
- `src/app/rpc.rs`: the `loginRequired` redirect on a live failure of the open session.
- `src/app/login_callback.rs`: the local loopback listener and `redirect_uri` extraction for code-flow logins.
- `src/app/builtins.rs`: local slash commands.
- `src/server/logins.rs`: typed subscription inventory and machine requests.
- `src/server/accounts.rs`, `incoming.rs`: hub-routing and replies.

## Tests asserting this spec

- `src/app/logins/tests.rs`: composer, machine inventory, authorization, rejection, confirmation, device flow, the local callback listener (valid redirect, request without code, port already bound, cancel closes the listener), and the `loginRequired` redirect (failed prompt, live message_end, background session, child view, history replay, no-field frames).

## Known gaps (current cycle)

- Live authorization against the new server is outside the desktop test fixture.

## Out of scope

- API-key management and viewing subscription tokens.
