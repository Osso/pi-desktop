# Graceful restart

Pi Desktop keeps each window’s unsent work across normal shutdown and a [Release Manager](release-manager.md) restart. See `src/app/restart.rs`.

## What it must do

- [x] Window close, SIGTERM and SIGHUP save the open account, machine, session, selected agent and unsent composer drafts per window. An unsuccessful save must not report a successful exit.
- [x] Store snapshots and copies of temporary pasted attachments under `~/.local/state/pi-desktop/` with file mode `0600`. Keep ordinary attachments by reference.
- [x] Restore each saved window, its selection and its editable drafts without submitting them. Do not discard the snapshot before successful restoration.
- [x] Do not start a stopped worker automatically.

## How it works

- [Deployment](release-manager.md)

## Implementation inventory

- `src/main.rs` — Unix signal delivery and startup windows.
- `src/app/restart.rs` — window snapshots and session identity.
- `src/app/composer/restart.rs` — draft, editor selection and attachment capture and restore.

## Tests asserting this spec

- `tests/signal-restart.py` — real executable, private display, disposable hub, shutdown signals and failed write.
- `src/app/restart/tests.rs` — window claims, restore and unreadable data.
- `src/app/composer/restart.rs` — Unicode selection, inactive drafts, pending sends, attachment references and temporary files.

## Known gaps (current cycle)

- [ ] Verify the first managed handover on `aso`.

## Out of scope

Crash recovery and SIGKILL cannot rely on a graceful shutdown handler.
