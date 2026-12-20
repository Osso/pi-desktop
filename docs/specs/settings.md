# Desktop Settings

`src/app/settings.rs` provides a full-window Settings page. The category list and grouped rows follow Email Client’s Settings design.

## What it must do

- [ ] Notifications separately controls questions, completed turns, failed turns and sound. The master switch disables the other four controls without changing their values. Linux Desktop sends one alert per eligible live update across windows, not for initial lists or aborted turns.
- [x] General changes auto-compaction for the open session, not other sessions.
- [x] Appearance offers the theme, highlight, text brightness and local interface size. At 100% the base sizes are 16 and 14 logical pixels. Multiply both by the local percentage and desktop text scale. Changes to either apply live, without saving the desktop factor.
- [x] Shortcuts filters grouped actions by name or key. Clicking a key records its replacement without running the action. Escape cancels. Explain conflicts. Persist changes and allow reset. Mark fixed context keys separately.
- [ ] Closing Settings restores chat without submitting text or acting on hidden questions.

## How it works

- [Desktop usage and keys](../../README.md#keys)

## Implementation inventory

- `src/app/settings.rs`, `src/app/settings/`: navigation and controls.
- `src/theme.rs`: local appearance and desktop text scaling.
- `src/app/shortcuts.rs`, `src/app/shortcuts/`: key registration and local overrides.
- `src/app.rs`, `src/app/render.rs`: shortcut capture and window content.

## Tests asserting this spec

- `src/app/settings.rs`, `src/app/settings/bindings.rs`, `src/app/settings/size.rs`: window interactions.
- `src/app/settings/notifications.rs`, `src/app/settings/notifications/delivery.rs`: saved preferences, category filtering, deduplication and sound.
- `src/server/tests/`: live inventory transitions.
- `src/theme.rs`: local sizing and system scale.
- `src/app/shortcuts/tests.rs`: dispatch, reload, conflicts, reset and persistence failures.

## Known gaps (current cycle)

None.

## Out of scope

Email-specific accounts, mail actions and keyboard presets do not apply to Pi sessions.
