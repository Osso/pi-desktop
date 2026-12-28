# Pi Desktop releases

[`deploy.sh`](../../deploy.sh) packages Pi Desktop for Release Manager on `aso`.
See the [release workflow](../wiki/systems/release-manager.md).

## What it must do

- [x] `./deploy.sh build` uses committed `HEAD` and `cargo build --release --locked` without contacting Release Manager. Reject tracked edits and changes to `HEAD`. Exclude untracked files. Export the commit to an emptied `target/rm/source` and compile incrementally; the fixed path lets Cargo reuse its earlier work. Publish the complete local tree atomically at `target/rm/pi-desktop-<full HEAD>` without replacing an existing tree.
- [x] `./deploy.sh stage` requires the current revision's existing tree with only a regular, nonempty `pi-desktop` file at mode `0755`. It publishes and stages for `aso` / `pi-desktop` without building or activating.
- [x] Use `https://releases.localdomain:9443` and `/etc/release-manager/nas-ca.pem`. Bind publication to the SHA-256 digest of the exact manifest bytes. Use the full revision, `1`, and commit subject for both requests. Set `RM_EXPECT_DIGEST` only for publication.
- [x] `./deploy.sh activate sha256:<64 lowercase hex digits>` and `./deploy.sh rollback sha256:<64 lowercase hex digits>` each require a subsequent status job to confirm that requested, installed and running digests match the argument, health is `healthy`, and diagnostic is null.
- [x] `./deploy.sh status` requires job success but does not require a healthy application.
- [x] Print the manifest digest, published digest and job records. Require `state` = `succeeded` and `output.ok` = `true`. Preserve failed job output and polling diagnostics. Stop on failure and direct operators to controller history. Never retry signed calls.
- [x] The Linux launcher runs `/home/osso/.local/libexec/pi-desktop/pi-desktop`.

## How it works

- [Release workflow](../wiki/systems/release-manager.md)

## Implementation inventory

- `deploy.sh` — release packaging and `/opt/release-manager/bin/release-manager client` commands.
- `assets/pi-desktop.desktop` — Linux launcher.

## Tests asserting this spec

- `tests/deploy-build-failure.sh` — disposable Git repository, fake Cargo and Release Manager, command order, release contents, diagnostics, status checks and launcher path.

## Known gaps (current cycle)

- [ ] Confirm the first cutover on `aso` with the external service.

## Out of scope

- The host supplies the persistent user `pi-desktop.service` and desktop assets. They are not release payloads.
