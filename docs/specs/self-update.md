# Self-update

Pi Desktop updates itself from this repository's GitHub Releases on Linux x86_64 and macOS Apple Silicon.

## What it must do

- [x] A `v*` tag whose version matches `Cargo.toml` builds `pi-desktop-linux-x86_64` and `pi-desktop-macos-aarch64`, runs the tests on both, and publishes them with `SHA256SUMS` as a release (`.github/workflows/release.yml`).
- [x] At start and every 6 hours, the app reads the repository's latest release. When its version is numerically newer than this build, the sidebar shows "Update to v…" above Settings. Other platforms do not check.
- [x] Nothing is downloaded or replaced until the user clicks it. The click downloads this platform's binary and `SHA256SUMS`, and replaces the running executable only when the SHA-256 matches. The checksum is an integrity check, not a signature.
- [x] A failed download, a missing asset or a checksum mismatch leaves the installed executable unchanged and shows the error with "Retry update to v…".
- [x] After a replacement the app restarts in the same process with the same arguments. Settings, hub configuration and sessions (`~/.config/pi-desktop`, the pi servers) are not touched.

## How it works

- `src/update.rs`: release check, checksum verification, executable replacement (write beside it, then rename), restart (`exec`).
- `src/app/update.rs`: periodic check and the sidebar entry.

## Tests asserting this spec

- `src/update.rs`: against a local HTTP server: a newer release is an update and an equal or older one is not; a bad checksum leaves the executable unchanged; a verified download replaces it and runs.

## Known gaps (current cycle)

- [ ] No render test for the sidebar entry (a click would replace the test binary).
- [ ] macOS runtime acceptance (build, hub connection, update) on Allison's laptop is not yet done.
