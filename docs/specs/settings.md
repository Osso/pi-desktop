# Desktop Settings

`src/app/settings.rs` provides a full-window Settings page. The page list, the rows and the Shortcuts page come from `gpui-widgets`, so that every app has the same settings. Settings are flat: thin lines between the rows, no cards, and text in line with the page title (user decision 2026-12-26).

## What it must do

- [x] Notifications separately controls questions, completed turns, failed turns and sound. The master switch disables the other four controls without changing their values. Linux Desktop sends one alert per eligible live update across windows, not for initial lists or aborted turns. Authorization prompts (`authsudo`, protected files, Secrets Broker) follow the questions switch, also for local sessions (user decision 2026-12-24).
- [x] On managed Linux installs, however the app was started, opening General reads the user service’s current login state. Show a read failure as an error, not as disabled. Enabling or disabling login must not start a second instance, stop the current one or create an XDG autostart entry.
- [x] General changes auto-compaction for the open session, not other sessions.
- [x] Appearance offers the theme, highlight, text brightness and local interface size. At 100% the base sizes are 16 and 14 logical pixels. Multiply both by the local percentage and desktop text scale. Code blocks in replies use the monospace size. Changes to either apply live, without saving the desktop factor.
- [x] Settings → Appearance → Theme defaults to **System**: pi Light or pi Dark, as the desktop’s light or dark mode. The open app follows desktop changes live, keeps the highlight, zoom and brightness, and shows no light flash at start on a dark desktop. A bundled theme is an explicit override that desktop changes do not replace.
- [x] In pi Light, Pi Desktop uses stronger colors than the other pi apps: page `#f4f4f4`, sidebar `#e4e5e7`, white cards with a clear border, near-black text and saturated status colors. Work log icons have thicker lines on every light theme. Status colors used as small text on the page or sidebar, and comments in code blocks, have at least 4.5:1 contrast. At Normal text brightness, session details in the sidebar have at least 5.5:1. Dark themes and the backgrounds of other light themes are unchanged.
- [ ] Settings → Appearance → Highlight defaults to **System** (previously **Theme**). On every theme, **System** uses Noctalia’s `mPrimary` for the highlight and `mOnPrimary` for its foreground from `$XDG_CONFIG_HOME/noctalia/colors.json` at startup and on changes. If Noctalia does not supply the colors, use the selected theme’s own colors. Keep **Blue** (pi Dark’s own `#366ffb`), **Violet**, **Emerald**, **Amber**, **Rose**, and **Slate** as explicit overrides. Noctalia updates must not change the selected theme, zoom, brightness, or an explicit override.
- [x] New sessions shows, for each machine, the model and the thinking level that its new sessions start with, and changes them there (user decision 2026-12-28). A change of one leaves the other, open sessions and other machines as they are. The model and thinking menus of a session change only that session. The page reads the values when it opens and when a machine connects. A refused change keeps the shown values and shows the reason; a pi server too old for this says so. Models that an extension adds inside a session are not offered.
- [x] Shortcuts filters grouped actions by name or key. Clicking a key records its replacement, one key or two in sequence, without running the action. Escape cancels. A key that another action has in the same place is taken from it only after a confirmation. Fixed context keys are listed separately and refused. Persist changes and allow reset.
- [x] `~/.config/pi-desktop/shortcuts.json` holds a list of keys for each changed action. A file from an earlier version, with one key for each action, is converted once at startup and keeps every change. A file that cannot be read leaves the default keys in use and is not written over.
- [x] The bottom of the sidebar is the shared footer of all our apps: a line, an offered update, and the Settings row, which does not show its shortcut (user decision 2026-12-26). The Settings row and the fixed Inbox row have little space above and below them (user request 2026-12-28). Inbox, Access requests, Logins, Subscription usage, Project quotas and Search sessions are the same shared row (user decision 2026-12-26). The Settings row, its shortcut and **Done** open or close Settings. Closing drops a recording or a question on the Shortcuts page (user decision 2026-12-23).
- [x] A tooltip or hint names no key for an action that has none.
- [x] Escape cancels recording first. Outside recording, Escape closes Settings and returns to chat without inserting shortcut search text into the composer.

- [x] After five seconds without input activity, keep the focused caret visible without blinking. Resume blinking on focus, editing or cursor movement.
- [x] After the initial appearance is applied, use window appearance events for light and dark mode changes and use Noctalia file events for palette changes, including creation, replacement, and removal of `colors.json`. Do not poll for appearance changes once per second.

## How it works

- [Desktop usage and keys](../../README.md#keys)

## Implementation inventory

- `src/app/settings.rs`, `src/app/settings/`: navigation and controls.
- `src/app/settings/new_sessions.rs`, `src/server/default_model.rs`: defaults of new sessions, through `get_default_model` and `set_default_model`.
- `src/main.rs`: registers the Desktop window appearance observer.
- `src/theme.rs`: local appearance, desktop text scaling, and Noctalia palette monitoring.
- `src/app/settings/login.rs`, `src/update.rs`: managed install detection and login service control.
- `src/app/shortcuts.rs`, `src/app/shortcuts/`: the table of actions, conversion of earlier files and key hints. `gpui-widgets` binds, saves and records the keys.
- `src/app/render.rs`: the actions’ handlers.

## Tests asserting this spec

- `src/app/settings.rs`: window interactions.
- `src/app/settings/login/tests.rs`: login state and changes from a launcher start, across restarts and on read errors.
- `src/app/settings/new_sessions/tests.rs`: reading, changing one default, refused changes, an older server.
- `src/app/settings/notifications.rs`, `src/app/settings/notifications/delivery.rs`: saved preferences, category filtering, deduplication and sound.
- `src/server/tests/incoming_replies_and_events.rs`: live inventory transitions.
- `src/theme.rs`: local sizing and system scale.
- `src/app/shortcuts/tests.rs`: dispatch, reload, conversion, reset, refused keys and unreadable files.

## Known gaps (current cycle)

None.

## Out of scope

Email-specific accounts, mail actions and keyboard presets do not apply to Pi sessions.
