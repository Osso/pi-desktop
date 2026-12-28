# Local server startup

Pi Desktop checks the local Pi server on launch and then every 10 seconds. The local daemon and the connection to a remote hub are independent.

## What it must do

- [x] Check the local server without blocking the window or remote sessions. Show a local error separately from the hub status.
- [x] On Linux, keep the socket path and handshake unchanged. If the socket is missing or refuses the connection, query only `ActiveState` for `pi-server@$USER.service` in the system systemd manager. Only `active` passes the service check; then wait for the socket to answer.
- [x] On Linux, never create, start, restart, or enable the unit. If the unit is inactive or missing, or the query fails, report that the local server is unavailable and direct the user to Maintenance to start it.
- [x] While the window is open, show the error when the server stops answering and remove it when the server answers again, without a Desktop restart. These later checks use only the socket; they never start a server.
- [x] On both platforms, send only a handshake to an answering server. Leave a listening but incompatible server alone.
- [x] On macOS, if the socket is missing or refuses the connection, start the installed launch agent. If the agent is missing and `~/.local/bin/pi` is executable, create it without overwriting existing configuration. Respect an explicitly disabled agent and verify that the socket answers after startup.
- [x] Do not download Pi, change hub or SSH settings, require root, or stop workers when Desktop exits.

## How it works

- [Local setup and what offline means](../../README.md#local-server-startup)
- [Server and worker lifecycle](../pi-server-design.md)
- [The link to this server for its sessions](hub-outage.md)

## Implementation inventory

- `src/local_server.rs`: Resolve the local runtime directory, send protocol v1 `hello`, and wait for readiness.
- `scripts/ensure-pi-server-linux.sh`: Read the Linux system unit's `ActiveState` and report when Maintenance must start it.
- `scripts/ensure-pi-server-macos.sh`: Embedded launchd setup.
- `src/main.rs`, `src/app.rs`, `src/app/header.rs`: Start the check in the background and show the error reason.

## Tests asserting this spec

- `src/local_server.rs`: Unix-socket tests for existing, incompatible and newly started servers, and a server that stops and starts again.
- `src/app/tests/startup_attach.rs`: A local setup failure leaves the remote composer usable. The error follows the server without a restart.
- `tests/local-server-linux.sh`: Check the system unit once without writes or starts. Verify the Maintenance message on failure.
- `tests/local-server-macos.sh`: Disposable launchd and filesystem fixtures for agent setup.

## Out of scope

Local readiness does not prove that a laptop can reach its hub. This feature does not repair SSH, wake a sleeping computer, install the Pi runtime, or restart a server that stops.
