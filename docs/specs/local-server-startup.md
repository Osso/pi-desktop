# Local server startup

Pi Desktop v0.3.0 must ensure that a local Pi server is running when the app launches. This is an approved behavior, not a claim that the current build implements it. The local server is independent of Desktop's connection to the hub.

## What it must do

- [ ] Once per app launch, start the local-server check asynchronously. It must not delay the window or the hub connection.
- [ ] If an existing local Pi server answers, leave that server and its workers unchanged. Do not restart it.
- [ ] If no local server answers, start the per-user service. If the service does not exist, create it and start it: `pi-server.service` under systemd on Linux, or `works.earendil.pi-server` under launchd on macOS.
- [ ] Automatic service creation requires an installed Pi executable at `~/.local/bin/pi`. Show a local error if the prerequisite is missing; do not download or install Pi.
- [ ] Do not require elevated privileges. Do not change remote configuration or SSH settings; this feature is not approval to change them.
- [ ] Show local startup errors without preventing use of a reachable remote hub.
- [ ] Do not stop the local server or its workers when Desktop closes.
- [ ] Do not treat a running local server as proof that it is linked to the hub. Hub linkage remains a separate condition.

## How it works

- [Pi server protocol and lifecycle](../pi-server-design.md)

## Implementation inventory

- No implementation is identified in the tracked Desktop source as of this audit.

## Tests asserting this spec

- No tests have been identified for this contract.

## Known gaps (current cycle)

- [ ] Implement and test the approved startup behavior on Linux and macOS.
- [ ] Verify local error presentation and continued remote hub use.

## Out of scope

- Installing or downloading Pi, privileged service setup, remote configuration, and SSH changes.
- Promising Linux service persistence across logouts or local-server readiness on a laptop.
