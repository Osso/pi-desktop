# Graceful restart

Pi Desktop keeps each window’s unsent work across normal shutdown and a [Release Manager](release-manager.md) restart. See `src/app/restart.rs`.

## What it must do

- [x] Window close, SIGTERM and SIGHUP save the open account, machine, session, selected agent and unsent composer drafts per window. An unsuccessful save must not report a successful exit.
- [x] Store snapshots and copies of temporary pasted attachments under `$XDG_STATE_HOME/pi-desktop/` (default `~/.local/state/pi-desktop/`) with file mode `0600`. Keep ordinary attachments by reference.
- [x] Restore each saved window, its selection and its editable drafts without submitting them. Do not discard the snapshot before successful restoration.
- [x] Do not start a stopped worker automatically.
- [x] Keep messages that a child agent accepted and has not read: show them again as pending, without sending them.
- [x] If the user opens another page before the saved session is listed, open that session only when the page closes.
- [x] A saved window that cannot be restored, for example because its account left the hub file, opens empty with a message. Its saved state stays on disk as `unrestored-…` and later starts do not read it.
- [x] Save the unsent option selections, text and pasted images of every question: the open form, forms the user left, and sent answers without a reply. This covers session and Inbox questions. Skip empty drafts. Keep the selected option even if **Other** hides it.
- [x] Restore the editable answers without sending them, and only when the same question is pending for the same hub, machine, session and agent. A change from a live dialog to its equivalent Inbox entry does not prevent restoration. A different request neither receives nor consumes the draft, also across several restarts.

## How it works

- [Deployment](release-manager.md)

## Implementation inventory

- `src/main.rs` — Unix signal delivery and startup windows.
- `src/app/restart.rs` — window snapshots and session identity.
- `src/app/composer/restart.rs` — draft, editor selection and attachment capture and restore.
- `src/app/restart/questions.rs` — unsent answers: capture, validation and matching, also while the app runs.

## Tests asserting this spec

- `tests/signal-restart.py` — real executable, private display, disposable hub, shutdown signals and failed write.
- `src/app/restart/tests.rs` — window claims, restore and unreadable data; `restart_restores_only_the_matching_answer_without_sending_it` and `restart_skips_approval_fields` cover question drafts; `a_second_restart_keeps_the_answer_that_was_not_opened_again` covers two restarts.
- `src/app/tests/unsent_answers.rs` — answers kept on Inbox navigation, on closing a form and after a link loss.
- `src/app/composer/restart.rs` — Unicode selection, inactive drafts, pending sends, attachment references and temporary files.

## Known gaps (current cycle)

- [ ] Verify the first managed handover on `aso`.

## Out of scope

Approval forms are not saved or restored as question drafts. A saved draft does not reopen a question that is no longer pending.

Crash recovery and SIGKILL cannot rely on a graceful shutdown handler.
