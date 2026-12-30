# Password prompts and idle sessions in the inbox

The inbox lists running server sessions that wait for a prompt, under the questions, so one place keeps every session moving. The user approved this behavior on 2026-12-05.

An idle session is a server worker on an online machine whose summary reports `turn.busy: false` and that has no [working child agents](session-turn-status.md#what-it-must-do). Sessions with an active goal (`goalActive: true`) do not appear in the idle list, badge count or Ctrl+I cycle, even between turns. This does not change scheduled wake-ups or the server's manual unload guard. The Supervisor session, terminal (TUI) sessions and summaries without turn state are not listed.

## What it must do

- [x] List open password prompts from every machine above the questions, oldest first, with a title, the machine and the session. They count in the sidebar Inbox badge. For an ordinary `ask_secret` prompt, show the first line of its title. A click, Enter or Ctrl+I opens its session, where the password is entered and sent outside the Inbox (user decision 2026-12-24). Broker prompts use the separate Inbox dialog below. The rows come from `secretPrompts` in the `list_questions` reply; a server without that list shows none.
- [x] Add and remove these rows as soon as a prompt opens or closes: `secret_prompts_updated` carries the full list of the hub's online machines and replaces the old one, unless its `revision` is not newer.
- [x] A question row shows only the first paragraph of the question, on one line.
- [x] An image or PDF link in a question opens without opening the question's session (user report 2026-12-27). The file comes from the machine of the session that asked, never from the machine of the open session. On another machine its pi server reads the file as that session sees it, also when the session is unloaded. If no connected machine lists that session, nothing is read and an error is shown. A file that cannot be read gives an error with the machine and the cause.
- [x] List idle sessions under the questions, idle longest first (oldest `turn.since`), with the session label, the machine and the idle time.
- [x] Count idle sessions in the sidebar Inbox badge with the open questions.
- [x] Keep the Inbox row and its count at the top of the sidebar while the rows below it scroll (user request 2026-12-25).
- [x] Alt+I toggles the Inbox like the sidebar Inbox button. The shortcut is editable in Settings → Shortcuts.
- [x] When the user enters the Inbox list, select its first row, if any. In the list, plain Up and Down move the visible selection through both groups (password prompts, questions, then idle sessions) and scroll to keep the selected row in view.
- [x] Enter opens the selected row as a click on that row would. It does not submit an answer or a prompt, or dismiss an item.
- [x] Ctrl+I steps through the password prompts, the questions, then the idle sessions, and wraps.
- [x] While a session has a pending question in the Inbox, exclude that source session from the idle list, the idle-session count in the badge, and the idle-session stops in Ctrl+I. When its last pending Inbox question clears, apply the usual idle eligibility and dismissal rules again. This exclusion does not change how the Inbox shows, counts, or cycles through questions.
- [x] As soon as a child agent is working, exclude its session from the idle list, the idle-session count in the badge, and the idle-session stops in Ctrl+I. This applies even if only a child background job is active. When no child agent is working, apply the usual idle eligibility and dismissal rules again. Do not change the display, badge count, or Ctrl+I order of open questions.
- [x] While a session waits for its Supervisor (`turn.supervisorWait: true` in its summary), exclude it from the idle list, the idle-session count in the badge, and the idle-session stops in Ctrl+I (user request 2026-12-28). This is also so for the open session. When the wait ends without a new turn, list the session again with the end of its last turn as its idle time. A server without this field shows such a session as idle.
- [x] A click on an idle row opens that session (it attaches) and shows, in the inbox, the machine and session, its last assistant reply and the prompt box, which takes the keyboard. A held click on a row whose session started working, or is gone, opens nothing.
- [x] A prompt sent there goes to that session and the inbox returns to its list.
- [x] A `/command` or `!shell` command sent there shows the session transcript, where its output appears.
- [x] For the open session, Desktop's own turn and child-agent state replaces the hub's summary, which can lag. The session stops being listed as soon as its own turn starts, and it is listed as soon as that turn ends.
- [x] The inbox, the sidebar and the sessions list take the working or idle state from one function (`server::session_busy`), so a session never shows as idle in one and working in another (user report 2026-12-19).
- [x] Each idle row has Stop: it ends that session's worker (as the sidebar Stop does) without opening the session.
- [x] Each idle row has Unload (user request 2026-12-22), with the rules of the [sidebar's Unload](session-turn-status.md#what-it-must-do). It does not open the session. The row shows `unloading…` until Pi server answers, and another click sends nothing. An unloaded session leaves the list.
- [x] An opened idle session whose worker is gone closes its panel.
- [x] Each idle row has Dismiss (user-approved 2026-12-11): the session leaves the list, the badge and Ctrl+I without stopping or opening it, and comes back once it works and goes idle again (a new `turn.since`). An open panel of that session returns to the list. Dismissing removes only temporary dismissals for sessions no machine lists any more.
- [x] Right-click an idle row and select **Always ignore** to hide that session on that host from Idle sessions, the badge and Ctrl+I across turns and Desktop restarts, even if the session stops appearing in the host's list. This does not open or stop the session or hide its questions. The X button still dismisses only the current idle period.

Both actions save to `~/.config/pi-desktop/inbox-dismissed` (or `$XDG_CONFIG_HOME/pi-desktop/inbox-dismissed` if set). On a save error, Desktop shows a notice and keeps the change for the current run. To undo **Always ignore**, close Desktop, remove the entry for that host and session from the file, then start Desktop again.

### Broker prompts

- [x] Use the server-supplied `broker` object (`hostId`, `command`, and `purpose`) and require `rootRef` at the top level of the prompt, not inside `broker`. Title the Inbox row `Broker: <command>` using the first line of the command, not the prompt title.
- [x] A click, Enter or Ctrl+I on a broker row opens a separate Inbox dialog without attaching to or switching sessions. Show **Secrets Broker**, the broker host, command and purpose, and the **Send to broker** button. Show the root session's label as a link if that session is listed in the same account. Only following that link opens the session. If it is not listed, show the `rootRef` as plain text.
- [x] Keep the value masked at all times. Allow paste, but do not offer a reveal control. Keep the value only in the open input field until it is sent or cleared. Do not put it in drafts, logs, or saved session or application state.
- [x] Send `answer_secret_prompt` with the prompt's `dialogId` to the server that owns the prompt, not to the host shown in the dialog. Through the hub, use the prompt's outer `hostId`. On a direct connection, omit `hostId`. Send either `value` (1 to 8192 UTF-8 bytes, inclusive) or `cancelled: true`, never both. Do not send an invalid value.
- [x] When Desktop queues a valid answer or cancellation, clear the input and return to the Inbox list. When Pi server removes a timed-out prompt, remove its Inbox row and clear and close its dialog if open. Do not send an answer on timeout.

## How it works

- [Inbox question forms](../../README.md#keys) are separate from the list of questions and idle sessions.
- [Pi server sessions and turn state](../pi-server-design.md)

## Implementation inventory

- `src/server/inbox.rs`: `Hosts::secret_prompts` orders the password prompts; `Hosts::idle_sessions` filters and orders the listed sessions.
- `src/app/inbox.rs`: the session panel and dismissal actions.
- `src/app/broker.rs`: the separate broker dialog, its masked field and its root session link.
- `src/app/inbox/list.rs`: rows, Unload, Stop, Dismiss, the Always ignore menu, Ctrl+I and the badge count.
- `src/server/dismissed.rs`: the saved dismissals.
- `src/app/linked_file.rs`: `ChatView::link_source` finds the machine and session behind a link; `linked_file` reads the file here or asks for it with `read_session_file`.
- `src/app.rs`: `InboxOpen`, `composer_visible`, and the return to the list after a prompt.

## Tests asserting this spec

- `src/server/tests.rs`: idle sessions of an offline machine are left out.
- `src/app/inbox.rs`: prompt from the panel with the last reply shown (the already open session, and one that attaches first), a shell command from the panel, badge and Ctrl+I order with excluded sessions, Stop on one row, Dismiss until the next turn, and a held click on a session that started working.
- `src/server/tests/inbox.rs`: password prompts from the question list, their order, an older server without them, and updates that replace them on every machine.
- `src/server/tests/broker_prompts.rs`: top-level `rootRef`, broker row title and root label, answer routing, value limits, and prompt removal.
- `src/app/inbox/tests.rs`: `an_unlisted_sessions_broker_row_opens_without_attaching_and_clears_on_exit` checks the root link, no session attachment, masked paste, and cleanup on submit, cancel or timeout.
- `src/app/inbox/tests.rs`: a password prompt row opens its session, and Ctrl+I goes on from there; a Supervisor wait hides the open session and another one until it ends; Unload on one row is sent once and a refusal shows a notification; choose Always ignore from the idle row menu and check the badge, questions and worker.
- `src/app/image_view/tests.rs`: image and PDF links in a question while another session is open, on this computer and on another machine; a question whose session is not listed.
- `src/app/linked_file.rs`: the error names the machine and the cause; an older pi server; a lost connection.
- `src/server/dismissed.rs`: temporary and permanent dismissals survive a reload. Only temporary dismissals expire or get pruned. An unreadable file is an error.

## Known gaps (current cycle)

- [x] Live check 2026-12-05 (VERIFIED): build dc03f4d in a private display, connected through the agent-server hub, with a disposable `aso` session: the idle session was listed under the questions with the other idle sessions (badge 7 = 2 questions + 5 sessions); its row opened the panel with its last reply and the prompt box; a prompt sent there returned to the list.
- [x] Live Stop check 2026-12-05 (VERIFIED), same setup: Stop on a disposable session's idle row ended its worker without opening it, and the row left the list.
- [ ] Ctrl+I was not driven live.

## Out of scope

- Sending a prompt without attaching the session (the hub accepts `session_rpc` only from an attached client).
