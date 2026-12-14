# Access requests

The Access requests page lets the desktop user review phones waiting for approval on a Pi hub or one of its machines.

## What it must do

- [x] Subscribe to `list_device_requests` on each online machine through its hub. Use the machine's latest snapshot or `device_requests_updated` event. Ignore `unknown_command` for discovery only.
- [ ] Skip offline machines during automatic discovery. Do not show a notice if discovery returns `machine_offline`. Refresh the machine's request list when it reconnects. A reply to a discovery request sent before the disconnect must not replace the list after the machine reconnects.
- [ ] Show the total pending count in the sidebar when nonzero. For each request, show the device name, full selectable monospace fingerprint, source IP, machine, and relative first and last seen times.
- [x] Send Approve or Deny to that request's machine with its fingerprint. Keep the row until the server updates the list. Report decision failures as notices, including `machine_offline`.

## Implementation inventory

- `src/server/device_requests.rs`: per-machine list and decisions through the hub.
- `src/app/access_requests.rs`: list and decision controls.
- `src/app/sidebar.rs`: navigation entry and badge.

## Tests asserting this spec

- `src/server/tests/device_requests.rs`: discovery, snapshots, events, and errors.
- `src/app/access_requests/tests.rs`: sidebar navigation and Approve / Deny commands.

## Out of scope

- Viewing or revoking approved devices.
