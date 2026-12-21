# Desktop Settings

`src/app/settings.rs` provides a full-window Settings page. The category list and grouped rows follow Email Client’s Settings design.

## What it must do

- [x] Notifications separately controls questions, completed turns, failed turns and sound. The master switch disables the other four controls without changing their values. Linux Desktop sends one alert per eligible live update across windows, not for initial lists or aborted turns.
- [x] On managed Linux installs, however the app was started, opening General reads the user service’s current login state. Show a read failure as an error, not as disabled. Enabling or disabling login must not start a second instance, stop the current one or create an XDG autostart entry.
- [x] General changes auto-compaction for the open session, not other sessions.
- [x] Appearance offers the theme, highlight, text brightness and local interface size. At 100% the base sizes are 16 and 14 logical pixels. Multiply both by the local percentage and desktop text scale. Changes to either apply live, without saving the desktop factor.
- [ ] Settings → Appearance → Highlight defaults to **System** (previously **Theme**). On every theme, **System** uses Noctalia’s `mPrimary` for the highlight and `mOnPrimary` for its foreground from `$XDG_CONFIG_HOME/noctalia/colors.json` at startup and on changes. If Noctalia does not supply the colors, use the selected theme’s own colors. Keep **Blue** (pi Dark’s own `#366ffb`), **Violet**, **Emerald**, **Amber**, **Rose**, and **Slate** as explicit overrides. Noctalia updates must not change the selected theme, zoom, brightness, or an explicit override.
- [x] Shortcuts filters grouped actions by name or key. Clicking a key records its replacement without running the action. Escape cancels. Explain conflicts. Persist changes and allow reset. Mark fixed context keys separately.
- [x] Escape cancels recording first. Outside recording, Escape closes Settings and returns to chat without inserting shortcut search text into the composer.

## How it works

- [Desktop usage and keys](../../README.md#keys)

## Implementation inventory

- `src/app/settings.rs`, `src/app/settings/`: navigation and controls.
- `src/theme.rs`: local appearance and desktop text scaling.
- `src/app/settings/login.rs`, `src/update.rs`: managed install detection and login service control.
- `src/app/shortcuts.rs`, `src/app/shortcuts/`: key registration and local overrides.
- `src/app.rs`, `src/app/render.rs`: shortcut capture and window content.

## Tests asserting this spec

- `src/app/settings.rs`, `src/app/settings/bindings.rs`, `src/app/settings/size.rs`: window interactions.
- `src/app/settings/login/tests.rs`: login state and changes from a launcher start, across restarts and on read errors.
- `src/app/settings/notifications.rs`, `src/app/settings/notifications/delivery.rs`: saved preferences, category filtering, deduplication and sound.
- `src/server/tests/incoming_replies_and_events.rs`: live inventory transitions.
- `src/theme.rs`: local sizing and system scale.
- `src/app/shortcuts/tests.rs`: dispatch, reload, conflicts, reset and persistence failures.

## Known gaps (current cycle)

None.

## Out of scope

Email-specific accounts, mail actions and keyboard presets do not apply to Pi sessions.
