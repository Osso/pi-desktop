# Subscription usage

The Subscription usage page shows how much of each Claude and Codex subscription login of the proxy is used. It is not about the disk and RAM limits of [Project quotas](project-quotas.md).

## What it must do

- [x] The sidebar has a **Subscription usage** entry below Logins. It opens the page without switching sessions.
- [x] Read with `list_subscription_quotas` from the user's own hub only. The proxy's management key stays on the hub.
- [x] Read when the page opens, when the hub comes back while the page is open, and on **Refresh**; no timer. A read can take 60 s: the window stays usable, and no second read starts before the first ends.
- [x] For each login show the whole account name, wrapped when it is long, the provider, the account type (`plan`) if the hub sends it (user request 2026-12-28: `claude_max` shows as "Claude Max", `claude_team` as "Claude Team", another value as sent with spaces for `_`), the used percentage of the week and of five hours with a meter and the reset in local time, and the state as the hub reports it, except that `quota blocked` shows as `quota used` (user request 2026-12-28). Show `-` for a limit that the login does not have. From 90% on, use the error color.
- [x] Do not show logins in the state `disabled`, neither in the graph nor in the list (user request 2026-12-28).
- [x] For a login that could not be read, show its error in place of the limits.
- [x] Above the list, the **Quota windows** graph (user request 2026-12-28) has one lane for each login:
  - **Weekly** shows two weeks from yesterday in day columns; **5-hour** shows 24 hours from about six hours ago in two-hour columns. The arrows move by one such page, **Today** returns, and changing the limit returns to today. Opening the page starts at Weekly, today.
  - The current window goes from its opening (reset minus 7 days or 5 hours) to its reset. The used share is darker, from the left. Its text is the percentage left and the reset in local time.
  - Texts do not overlap: when the current window's text is longer than its bar, the next window's text starts after it.
  - Upcoming windows are dashed and elapsed ones faint. Both are calculated from the current reset, and the legend says so. A reading whose reset has passed has no current window, and every window that has ended is elapsed.
  - A line marks the current time. Claude and Codex have different colors.
  - A login without the limit, without a reset time or with an error keeps its lane, with that text in it.
  - A narrow window scrolls the graph sideways.
  - Not shown, because the hub does not send them: limits for one model and the expiry of manual resets.
- [x] Show the time of the last reading. Keep that reading on screen during a new read and after a failed one, with the error above it.
- [x] Do not write login names to logs: they contain email addresses.

## Implementation inventory

- `src/server/subscriptions.rs`: the request and its reply.
- `src/app/subscriptions.rs`: the page and its list.
- `src/app/subscriptions/timeline.rs`: the Quota windows graph.

## Tests asserting this spec

- `src/app/subscriptions/tests.rs`
- `src/app/subscriptions/timeline/tests.rs`
