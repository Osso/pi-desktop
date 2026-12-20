# Self-update

Standalone Pi Desktop installations update from this repository's GitHub Releases on Linux x86_64 and macOS Apple Silicon. The [Release Manager](release-manager.md) installation at `~/.local/libexec/pi-desktop/pi-desktop` must not offer in-place updates.

## What it must do

- [x] A `v*` tag whose version matches `Cargo.toml` builds `pi-desktop-linux-x86_64` and `pi-desktop-macos-aarch64`, runs the tests on both, and publishes them with `SHA256SUMS` as a release (`.github/workflows/release.yml`).
- [x] At start and every 6 hours, the app reads the repository's latest release. When its version is numerically newer than this build, the sidebar shows "Update to v…" above Settings. A successful check removes an offer that is no longer newer or replaces a retry for a superseded release. A failed check keeps the last offer. Checks do not interrupt an install. Other platforms do not check.
- [x] Nothing is downloaded or replaced until the user clicks it. The click downloads this platform's binary and `SHA256SUMS`, and replaces the running executable only when the SHA-256 matches the entry for that exact asset filename. The checksum is an integrity check, not a signature.
- [x] A failed download, a missing asset or a checksum mismatch leaves the installed executable unchanged and shows the error with "Retry update to v…".
- [x] After a replacement the app restarts in the same process with the same arguments. Settings, hub configuration and sessions (`~/.config/pi-desktop`, the pi servers) are not touched.

## How it works

- `src/update.rs`: release check, checksum verification, executable replacement (write to a new temporary file in the install directory, then rename it over the executable without touching neighboring files), restart (`exec`).
- `src/app/update.rs`: periodic check and the sidebar entry.

## Tests asserting this spec

- `src/update.rs`: against a local HTTP server: a newer release is an update and an equal or older one is not. If the binary or `SHA256SUMS` returns HTTP 404, the installer reports the failed URL and leaves the executable unchanged. A checksum mismatch also leaves it unchanged. A verified download replaces it and runs.

## Release acceptance — 2026-12-01

- [Release run 46757033223](https://github.com/Osso/pi-desktop/actions/runs/46757033223) passed the Linux x86_64 and Apple Silicon build/test jobs and published both v0.2.1 executables with `SHA256SUMS`.
- Linux: the v0.2.0 release ran on an isolated display on aso. Clicking **Update to v0.2.1** replaced the executable. The running process then mapped the new file, whose SHA-256 matched the Linux release.
- Apple Silicon: the local v0.2.0 build launched with a visible window. After the update, the same PID mapped a different executable inode; its SHA-256 matched the published arm64 v0.2.1 binary. The user confirmed that the hub sessions were visible after the update. The Mac install click was not independently observed.

## Sidebar regression coverage

- `src/app/update.rs`: window tests show the update entry after a newer release, keep it after an HTTP error, and hide it when a successful check finds no newer release. If a check replaces the offer while the mouse button is down, releasing it does not install either offer. A fresh click starts the replacement download.
