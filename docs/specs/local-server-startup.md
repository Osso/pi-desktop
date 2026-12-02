# Local server startup

Pi Desktop checks the local Pi server once on launch. The local daemon and the connection to a remote hub are independent.

## What it must do

- [x] Check the local server without blocking the window or remote sessions. An answering server receives only a handshake; Desktop does not restart it or its workers.
- [x] If the socket is missing or refuses the connection, start the installed per-user service. If the service is missing and `~/.local/bin/pi` is executable, create it and start it without overwriting existing configuration. Respect a masked Linux unit or an explicitly disabled macOS agent.
- [x] Verify that the socket answers after startup. If setup fails, show a local error separately from the hub status. Leave a listening but incompatible server alone.
- [x] Do not download Pi, change hub or SSH settings, require root, or stop workers when Desktop exits.

## How it works

- [Local setup and what offline means](../../README.md#local-server-startup)
- [Server and worker lifecycle](../pi-server-design.md)

## Implementation inventory

- `src/local_server.rs`: Resolve the local runtime directory, send protocol v1 `hello`, and wait for readiness.
- `scripts/ensure-pi-server-{linux,macos}.sh`: Embedded per-user systemd and launchd setup.
- `src/main.rs`, `src/app.rs`, `src/app/header.rs`: Start the check in the background and show the error reason.

## Tests asserting this spec

- `src/local_server.rs`: Unix-socket tests for existing, incompatible and newly started servers.
- `src/app.rs`: A local setup failure leaves the remote composer usable.
- `tests/local-server-linux.sh`, `tests/local-server-macos.sh`: Disposable manager and filesystem fixtures. A missing installation, disabled service, malformed manager reply or failed start is not reported as successful.

## Out of scope

Local readiness does not prove that a laptop can reach its hub. This feature does not repair SSH, wake a sleeping computer, install the Pi runtime, or supervise the service continuously. New Linux units are not enabled at login by Desktop.
