# Session turn status

The sidebar, Ctrl+L session list, and idle inbox use the session's busy state to distinguish working sessions from idle sessions.

## What it must do

- [x] Show `Compacting context…` above the main composer during reported compaction, including while a send waits and when reattaching mid-compaction. Clear the label when compaction ends. When `compaction_start` has `appliesBackgroundResult: true`, the summary was already made: show only the line `Background compaction applied`.
- [x] On return to a session, show the original pending message without resending it if a reply can still arrive. Acceptance clears the pending message. If switching sessions cancels a send before dispatch, restore the message and attachments to the original session’s draft without resending it.
- [x] Show the messages that Pi holds for the main session as the same dimmed bubbles at the end of its transcript, never as a plate above the prompt box: a steer with `Waiting for the agent to read it`, a follow-up with `Sent when this turn ends`. Show the whole text; a long one scrolls in its bubble, and many bubbles scroll within 40% of the window height. A child agent's view does not show them (user report 2026-12-23).
- [x] On attach, replace the previous queue with `snapshot.queueUpdate` before applying live updates. An absent queue clears the preview. In each main-session queue bubble, show the local sent date and time beside the delivery status when the sent time is known. In `queue_update`, match `steeringSentAtMs` to `steering` and `followUpSentAtMs` to `followUp` by array index. Each timestamp is Unix time in milliseconds or `null`. If the matching timestamp is missing or `null`, show only the delivery status. Never use the time Desktop received the update.
- [x] Show a message typed to a child agent at once as the user's own bubble at the end of the child's transcript, dimmed, with `Waiting for the agent to read it`. Keep it there after Pi accepts it, also when you leave the child and return, until the child's transcript has the message; then show only the real entry. The prompt box stays free once Pi accepted the message. If Pi refuses it, or the child ends without reading it, put the text back in the prompt box and give the reason in a window notification (user report 2026-12-22).
- [x] If a prompt is rejected after you switch sessions, restore its text and attachments to the original draft without resending it. Keep the remote paths of copied files so you can send the draft again without attaching the files again.
- [x] If the connection drops before acknowledgment, check the reconnect snapshot for confirmation. Show a confirmed prompt only in the transcript, not also in the draft. If the snapshot does not confirm the send, preserve its text and attachments in the original session’s draft. Do not resend it automatically.

- [x] Read `turn.busy` and `turn.since` from a session summary. When `turn` is present, show the turn state; when it is absent, show the activity age. The turn label's tooltip on the open session's row adds the last measured reply speed (`Last reply: 85 tok/s`) once Desktop measured one (user decision 2026-12-10).
- [x] Show `working` for a busy turn. Show `idle` for the first minute of inactivity, then the elapsed idle time (for example, `idle 5m`). Use the turn timestamp, not the heartbeat.
- [x] A click on a session or a child agent in the sidebar gives the prompt box the keyboard, also when that session is already open, so that typing and paste work at once. A question, dialog or picker keeps it (user report 2026-12-23).
- [x] A key without a character, such as a tap of Super, never puts its name in the prompt box, wherever the keyboard is (user report 2026-12-23).
- [x] Show child agent rows and the background job group only under the selected main session. Viewing one of its children or jobs keeps that session expanded. Selecting a different main session folds the previous session and shows only the new session's child and job rows. With no main session selected, show neither kind of row.
- [x] In the expanded session's sidebar section, group entries with `agentType: "background"` after the sub-agent rows. Use only `agentType` to classify background jobs; do not compare names. If the group is not empty, label it `1 background job` or `N background jobs` with the number of jobs in that session. For job headers, elapsed time, and owner labels, see [Background job view](child-background-view.md).
- [x] A sub-agent row in the sidebar has two lines: the name and the agent details. Each line is cut at the end of the row. The text is slightly smaller than in session rows, which keep one line (user decision 2026-12-28).
- [ ] Keep the sub-agent's own `type · model · activity` on its detail line, whether or not it owns a running background job. This replaces the `running: <job>` label on the parent row. Show job ownership in the grouped job row instead.
- [x] Hide unloaded sessions from the sidebar. Keep running and loading sessions visible even if the server still reports `unloaded: true`. Sidebar shortcuts (Ctrl+0–9 and Ctrl+PageDown / Ctrl+PageUp) use only the visible session rows. Unloaded sessions do not take a number or a step.
- [x] In Search sessions (Ctrl+L), keep unloaded sessions selectable. Mute the unselected row and show `Unloaded` instead of `idle` or an idle age, or `Sleeping until 18:00` when Pi server will resume the session by itself (`scheduledResumeAt`; local time, with the date unless it is today). Opening the session resumes it.
- [x] When Pi server unloads the open session, keep its prompt box and say above it that a message wakes the session. With a scheduled resume, give the time and say that an early message does not cancel the scheduled prompt. A sent message resumes the session and is submitted once it is attached; if the resume fails, the text stays in the prompt box. A worker that stopped for another reason shows `This session's worker stopped.` with **Resume session** (user report 2026-12-22).
- [x] The sidebar menu distinguishes **Stop turn** from **Stop session**. Offer **Unload** for idle server workers. Do not offer these actions while the session is loading.
- [x] While Pi server answers an **Unload**, show `unloading…` on the row, do not offer **Unload** again and do not send it twice. A refusal shows a window notification that names the session and says why in words. Pi server refuses to unload a session with an active goal (user decision 2026-12-21).
- [x] Apply the unloaded-session filter only to sidebar rows and their shortcuts. Do not change Search, Inbox, or the session actions available outside the sidebar. Where available for an unloaded session, **Stop session** keeps the transcript available in Search, and **Archive** sends the session directly to the archive. Neither action resumes the worker.
- [x] Use the attached client's turn state for the open session. If the summary still reports the prior turn as busy, show `idle` without an age until the idle timestamp arrives.
- [x] For an attached session, use live child updates to determine its busy state in the sidebar, Ctrl+L, and the idle inbox, even before the full child list loads. A live update, including one that reports a child has finished, overrides the matching summary child. Summary children with no matching live update still count until the full list loads. Then use the full list instead of the summary.
- [x] A session is working if its main turn is busy or at least one child agent is working. Show `working` in the sidebar and Ctrl+L, and exclude the session from the idle inbox. A child agent is working while it has a busy turn or an active background job, even if its turn has ended. When no child agent is working, use the main turn state again. This status rule does not start, extend, or reset the main turn or its composer timers.
- [x] Folding a session hides its child and job rows only. Their work still counts toward the parent session's status in the sidebar, Ctrl+L, and the idle inbox.
- [x] Use muted text for idle and retain the existing working color. Hovering over the detail explains the state.
- [x] When the open session's turn settles, the working line above the composer keeps its final time as `Worked for 1m 23s` until the next turn starts or another session opens (user request 2026-12-11). Desktop measures it from `agent_start`; it is not shown again after the session is reopened, because saved sessions do not record when the final reply ended.
- [x] When switching back to a busy session, use its `turn.since` to include time away in the working line and final total. While a main-session tool runs, label the elapsed time `Turn:` to distinguish the turn total from the tool row's duration. A child agent's timer still measures its current activity. A new turn starts fresh.
- [x] While a dialog waits for the user, the main working line says `Waiting for your input: <dialog title> · Turn: 3m 5s` instead of naming a tool. The title is its first line, cut after 60 characters. A dialog still open at the server, also a secret one, is shown again after a reattach or an app restart. A tool call that has not started has no timer and does not read as running (`Run command`, not `Running command`) (user report 2026-12-24).
- [x] Above the main composer, `Thinking...` counts from the most recent recorded tool completion in this turn, including after reattachment. If there is no recorded completion in this turn, count from turn start. When calls overlap, use the latest finish time, not the last row.
- [x] Show the main session's last measured output speed next to the timer, for example `Thinking... 9s · 85 tok/s` or `Worked for 1m 23s · 85 tok/s`. Use the full model request duration, including the wait for the first token. Never show the parent's rate in a child view.
- [x] Retain the last measured speed for each account, machine and session across switches, restarts and updates on this computer. Reopening an idle session shows `Last reply: 85 tok/s` without restoring a turn duration. Do not infer a rate when Desktop missed the start of a request or when the reply failed.
- [x] Use live stream timing for each Thinking row. Show its elapsed time next to the chevron while the block streams. When it ends, keep the measured duration there, as for tool rows. Show no duration for untimed history. Do not change the turn total.
- [x] A Thinking row shows the first line of the thought as its title, without the `**` marks around it. The opened text is unchanged.
- [x] Show Pi’s rate for each Thinking block beside its chevron, collapsed or expanded, including after reopening the session. Mark estimated rates with `≈`. Leave the rate blank if the block has none. Never substitute the whole reply’s speed.

- [x] Run the ChatView one-second clock only while it has a live timer to refresh: work in the shown main or child transcript, a visible background job with a start time, a Supervisor review countdown, a hub retry countdown, or the elapsed time for a new session that is starting. Start it when one of these needs updates and stop it when none do. A settled `Worked for` line or an idle transcript alone must not keep the clock running.

### Prompt origin

- [x] Mark prompts that Desktop authors as automatic. A user action that starts a Desktop workflow does not make the prompt text that Desktop writes user-authored.
- [x] Do not mark a prompt that the user types as automatic, even when Desktop adds context to it.
- [x] Show extension prompt text as an `Incoming` transcript row, not as a user prompt. Apply this to live messages and saved history.
- [x] Use the session summary's `firstMessage` as the title fallback. Pi excludes extension prompts when it sets `firstMessage`; Desktop does not derive this value from the transcript.

## How it works

- [Pi server protocol design](../pi-server-design.md#4-minimal-api-contract-and-desktop-slice)

## Implementation inventory

- `src/app.rs`: ChatView clock for live timers and countdowns.
- `src/server/summary.rs`: session summary parsing, including `firstMessage`.
- `src/picker.rs`: turn label and tooltip.
- `src/app/sidebar.rs`, `src/app/sessions_view.rs`: session row details.
- `src/app/hosts.rs`: the attached client's turn state.
- `src/footer.rs` and `src/app/reply_speeds.rs`: live measurement and saved rates.
- `src/app/paste.rs`: builds composer prompt commands and adds attachment context.
- `src/transcript/events.rs`: classifies live and saved extension prompt text as `Incoming`.

## Tests asserting this spec

- `src/app/composer_card/tests/working_line.rs`: `the_working_line_keeps_the_turn_time_once_the_turn_settles` and `switching_back_to_a_running_tool_keeps_the_whole_turn_time` cover totals. `thinking_counts_from_the_latest_tool_finish_even_after_reattach` covers the main thinking timer.
- `src/app/composer_card/tests/working_line.rs`: `reply_speed_appears_beside_the_live_and_settled_timers` and `measured_speed_follows_its_session_across_switches_and_restarts`. `src/app/tests/child_activity.rs` checks that a child does not inherit the parent's reading.
- `src/app/submission_tests/pending.rs`: `a_message_to_a_child_stays_visible_until_its_transcript_has_it`, `a_pending_message_to_a_child_shows_only_in_that_childs_view` `a_child_that_ends_without_reading_a_message_returns_its_text` and `a_refused_message_to_a_child_keeps_its_text_and_reports_the_reason`.
- `src/app/tests/transcript.rs`: Thinking row duration and block speeds in live and restored headers.
- `src/transcript/tests/mailbox.rs`: extension prompt rows in live messages and saved history.
- `src/app/tasks/delivery.rs`: the `request_work_click_*` tests verify that Desktop-authored prompts carry `automatic: true` on send and retry. `added_task_delivery_steers_the_session_to_the_existing_task` and `a_stored_correction_retries_only_its_message` verify that prompts with typed input omit `automatic`.
- `src/app/inbox/tests.rs`: `early_child_updates_drive_idle_status_before_the_full_list` covers early live updates, unmatched summary children, and the switch to the full list.
- `src/server/tests/session_lists.rs`: `an_unload_is_sent_once_and_its_refusal_names_the_session_and_reason`. `src/app/row_menu/tests.rs`: `an_unloading_row_says_so_and_does_not_offer_unload_again`.
- `src/server/tests.rs`, and `src/app/sidebar/tests.rs`, `src/app/sessions_view/tests.rs` and the tests in `src/picker.rs`.
- Installed aso build `4be39b6`, private display: both views showed the idle and working tooltips. The Ctrl+L list rendered an unselected idle label dimmer than an unselected working label; the sidebar used its existing muted detail color for both unselected rows.

## Known gaps (current cycle)

- [ ] Color and hover behavior do not have an automated render test.

## Out of scope

- Changing the server protocol implementation or other session pickers.
