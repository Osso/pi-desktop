# Pi Desktop releases

[`deploy.sh`](../../deploy.sh) packages Pi Desktop for Release Manager on `aso`.
See the [release workflow](../wiki/systems/release-manager.md).

## What it must do

- [x] Build committed `HEAD` with `cargo build --release --locked`. Ignore local edits and untracked files. Publish only `pi-desktop` with mode `0755`.
- [x] Use `https://releases.localdomain:9443` and `/etc/release-manager/nas-ca.pem`. Bind publication to the SHA-256 digest of the exact manifest bytes. Use the full Git revision, `1`, and commit subject for both requests.
- [x] `./deploy.sh` publishes, stages, and activates the same digest for `aso` / `pi-desktop`. For the first cutover, run `./deploy.sh --stage-only`, then `./deploy.sh --activate sha256:<64 lowercase hex digits>` when the host is ready. Activation must not rebuild or republish.
- [x] `--status` and `--rollback` request only the corresponding application job.
- [x] Print the release digest and terminal job records. Preserve failure and poll diagnostics. Stop on errors or digest mismatch. Never retry signed calls.
- [x] The Linux launcher runs `/home/osso/.local/libexec/pi-desktop/pi-desktop`.

## How it works

- [Release workflow](../wiki/systems/release-manager.md)

## Implementation inventory

- `deploy.sh` — release packaging and `/opt/release-manager/bin/release-manager` commands.
- `assets/pi-desktop.desktop` — Linux launcher.

## Tests asserting this spec

- `tests/deploy-build-failure.sh` — disposable Git checkout, fake Cargo and Release Manager, command order, release contents, diagnostics, and launcher path.

## Known gaps (current cycle)

- [ ] Confirm the first cutover on `aso` with the external service.

## Out of scope

- The host supplies the persistent user `pi-desktop.service` and desktop assets. They are not release payloads.
