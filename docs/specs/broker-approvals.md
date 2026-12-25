# Secrets Broker approvals in the inbox

The pi server presents each Secrets Broker unlock approval for an attested pi session as an inbox question. Its `toolCallId` is `approval-<uuid>`, and its options are `Allow once`, `Allow for this pi session` and `Deny` (pi-rust `docs/specs/session-grants.md`). An approval can include an optional `rootRef` in the form `<host>/<session>`.

## What it must do

- [x] List and answer an approval like any other inbox question, on the machine that stores it.
- [x] Closing an approval's form without answering sends `answer_question` with `"cancelled": true` to that machine, so the broker denies the unlock at once instead of waiting for its timeout. Closing any other inbox question only hides it locally, and it stays open at its machine. (User-approved 2026-12-10.)
- [x] With `rootRef`, open the approval automatically on the selected root session in the same account, not on the worker. Show one Inbox row with the root session label.
- [x] Send answers and cancellations to the storage host with the original `questionId`.
- [x] Send a desktop notification when an approval opens, under the questions switch in [Settings](settings.md) (user decision 2026-12-24).
- [x] Keep existing behavior for ordinary questions and approvals without `rootRef`.

## Implementation inventory

- `src/questions.rs`: `QuestionsRequest::is_approval` recognizes the `approval-` prefix.
- `src/server.rs`: `Host::cancel` sends the cancellation through the hub.
- `src/app/questions_panel.rs`: `close_inbox_questions` cancels approvals on Close.

## Tests asserting this spec

- `server::tests::incoming_replies_and_events::desktop_alert_question_covers_approvals_but_not_native_local_questions`
- `app::inbox::tests::closing_a_secrets_broker_approval_denies_it_and_other_questions_stay_open`
