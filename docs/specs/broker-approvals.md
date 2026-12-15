# Secrets Broker approvals in the inbox

The pi server presents each Secrets Broker unlock approval for an attested pi session as an inbox question. Its `toolCallId` is `approval-<uuid>`, and its options are `Allow once`, `Allow for this pi session` and `Deny` (pi-rust `docs/specs/session-grants.md`). An approval can include an optional `rootRef` in the form `<host>/<session>`.

## What it must do

- [x] List and answer an approval like any other inbox question, on the machine that stores it.
- [x] Closing an approval's form without answering sends `answer_question` with `"cancelled": true` to that machine, so the broker denies the unlock at once instead of waiting for its timeout. Closing any other inbox question only hides it locally, and it stays open at its machine. (User-approved 2026-12-10.)
- [ ] If `rootRef` identifies a root session on the same account as the session that requested the approval, show the approval in the root session's inbox view. List it once, labeled with the root session, not also under the requesting session. Do not use `rootRef` to show an approval to a root session on another account.
- [ ] When the user answers or closes the root-labeled approval, send `answer_question` to the host that stores the approval with its original `toolCallId`. On close without an answer, include `"cancelled": true`. The root label does not change where the approval is stored or how it is addressed.
- [ ] Approvals without `rootRef` remain listed under the requesting session. Their answer and close behavior is unchanged. Ordinary inbox questions keep their existing listing, answer, and close behavior.

## Implementation inventory

- `src/questions.rs`: `QuestionsRequest::is_approval` recognizes the `approval-` prefix.
- `src/server.rs`: `Host::cancel` sends the cancellation through the hub.
- `src/app/questions_panel.rs`: `close_inbox_questions` cancels approvals on Close.

## Tests asserting this spec

- `app::inbox::tests::closing_a_secrets_broker_approval_denies_it_and_other_questions_stay_open`
