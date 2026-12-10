# Logins

The Logins page manages subscription sign-ins on every machine behind the configured hubs, independently of the open session.

## What it must do

- [ ] The sidebar has a Logins entry under Access requests; `/login` and `/logout` open that page without issuing a session command.
- [ ] On opening the page, list logins on every online machine. Show each subscription name, login state and expiry. Mark expired subscriptions as Expired and list failures as Logins unavailable on this machine, without a transcript notice.
- [ ] Log in opens the authorization link in the browser and displays it as a selectable, clickable link. For code flow, accept a pasted authorization code or redirect URL. Submit with the returned login ID. Keep the input and show the failure inline when rejected.
- [ ] For device flow, show the user code and verification link instead of an input. Done refreshes the inventory; Cancel cancels the login attempt.
- [ ] Log out requires confirmation before sending the logout request. Refresh inventory after completed actions. Never show subscription tokens.

## How it works

- [Hub protocol](../pi-server-design.md)

## Implementation inventory

- `src/app/logins.rs`: page, login input, confirmation and action state.
- `src/app/builtins.rs`: local slash commands.
- `src/server/logins.rs`: typed subscription inventory and machine requests.
- `src/server/accounts.rs`, `incoming.rs`: hub-routing and replies.

## Tests asserting this spec

- `src/app/logins/tests.rs`: composer, machine inventory, authorization, rejection, confirmation and device flow.

## Known gaps (current cycle)

- Live authorization against the new server is outside the desktop test fixture.

## Out of scope

- API-key management and viewing subscription tokens.
