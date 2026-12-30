# View a detached background job in the child transcript

Opening a detached background job agent (`agentType: "background"`) shows its job in one tool card. For detaching a live child tool, see [background a child tool](child-tool-background.md).

Wire: the `get_agent_messages` success `data` may include `"backgroundJob": {"toolName": "bash"|"pyrun_eval", "command"?: string, "output": string}`. `output` is decoded job output, at most ~64 KiB, possibly starting with `[Showing last 65536 bytes]`. `command` is the bash command or the Pyrun code.

## What it must do

- [ ] In the sidebar job row and the selected job detail, the header identifies the entry as a `background job` and shows its lifecycle, not agent model information.
- [ ] Show the elapsed time in both headers as `in background for …`. Measure it from `createdAt` to the current time while the job runs. When the job finishes, freeze the duration at `updatedAt` minus `createdAt`. Omit the elapsed text if a timestamp necessary for the calculation is not available.
- [x] While a direct child background job runs, show the job name in the parent agent’s sidebar row instead of the parent’s last activity. When the job ends, stop showing it as running.
- [x] Use the job’s `parentId` (`main` for the session) and `worker.toolCallId` (`result.toolCallId` after completion) to open and expand its original call. Keep that call visible and marked `running in background` while the job runs, even after the detach result. Do not mark a later call or another agent’s call.

- [x] When `data.backgroundJob` is present, the child view shows one tool card built with the existing tool-card rendering: bash `command` / pyrun_eval `code` as the call arguments, `output` as the card output text (`src/transcript.rs` `BackgroundJob::tool_row`, `src/app/tools.rs`).
- [x] The card shows running while the agent lifecycle is running/active, finished (`Done`) when `completed` or `aborted`, and error when `failed`. A terminal agent state update changes the status of the visible card without waiting for the final history read.
- [x] A later reply replaces the card in place with grown output; exactly one background-job card is shown.
- [x] While the shown agent is a running background job, Desktop uses a poll timer to request `get_agent_messages` every `AGENT_REFRESH` (3 s), even when the snapshot revision does not change. If a read is pending when the timer ticks, Desktop skips that tick without scheduling a catch-up request. Polling stops when the job is terminal, the view switches, or the session resets. When the user returns from a full-page view, polling resumes if the displayed job is still running.
- [ ] Polling pauses while the session is detached from its host. Desktop does not mark a history read as pending unless it sends the request.
- [x] If a history read fails while the child view already shows a running background-job card, the card keeps its last output and polling continues every 3 s. The failure itself does not trigger an immediate retry. If the job finished during the read, Desktop still requests its final output. If the final read fails, the card keeps its last output and terminal status, the view shows a read error notice, and polling does not resume.
- [x] Without `backgroundJob`, behavior is unchanged: no card is added and no poll starts.

## How it works

- [Background the open session's tool](session-tool-background.md)
- [Background a child tool](child-tool-background.md)

## Implementation inventory

- `src/transcript.rs`: `BackgroundJob` parses the reply and uses the lifecycle to set the card status. `Transcript::set_background_job` moves the output into the card and retains only the `background_job_running` flag alongside it.
- `src/transcript/status.rs`: `load_messages` clears the previous rows and resets `background_job_running`.
- `src/app/agents.rs`: `load_child_messages` appends the card; `child_loaded` schedules the poll; poll loop and cancellation in `select_agent`.
- `src/app/agents/state.rs`: `background_poll` task handle.
- `src/app/hosts.rs`: `reset_session_view` cancels the poll.

## Tests asserting this spec

- `src/app/sidebar/tests.rs`: `parent_rows_show_a_running_background_job_in_summary_mixed_and_live_rows`, `running_background_job_stays_visible_beside_a_long_parent_name`, and `parent_running_background_job_ends_when_the_child_completes`.

- `src/app/agents/tests.rs`: `background_link_to_main_uses_the_loaded_session_without_a_child_read` checks navigation to the main session. `background_link_opens_the_parent_call_and_tracks_job_completion` checks the job header, opens and expands the original call, and verifies that only that call is marked `running in background` and that the label clears on completion.
- `src/app/agents/tests.rs`: `a_running_pyrun_background_job_shows_a_running_card_with_code_and_output`, `a_later_background_reply_replaces_the_card_output`, `terminal_bash_jobs_show_their_final_status_without_polling`, `a_failed_final_read_keeps_output_but_not_a_running_job`, `a_running_background_job_poll_sends_reads_until_it_completes`, `returning_from_access_requests_resumes_the_visible_job_poll`.
- `src/app/agents/tests.rs`: `a_disconnected_poll_does_not_create_a_phantom_history_request` covers detached polling and unsent reads.

## Known gaps (current cycle)

- [ ] Live check against the runtime wire (parallel slice): open a detached `pyrun_eval`/`bash` job and confirm the card, growing output, and stop on completion.

## Out of scope

- Showing output for background agents whose reply has no `backgroundJob` (empty panel as before).
