# Composer fast mode

The main-session composer shows Pi's fast mode immediately after the effort selector. See the [composer controls](../../README.md).

## What it must do

- Show Off, On, or Ultra from the attached session's status. Update the displayed value when Pi reports a change.
- Send the selected mode to that session without submitting or clearing the draft.
- Hide the selector for child agents, unsupported models, or sessions that do not advertise `/fast`. Do not send changes from an observer attachment.

- If a command refresh has no valid `commands` array, report the error and keep the last list for that session. A valid empty array removes `/fast` and hides the selector.

## Implementation inventory

- `src/footer.rs`: report the current fast mode from the model and extension status.
- `src/app/composer_card.rs`: render the selector and apply a choice to its session.
- `src/commands.rs`: check the advertised command list.

## Tests

`src/footer.rs` and `src/app/composer_card.rs` cover model eligibility, reported state, menu selection, and draft preservation. Per-child fast mode is out of scope: Pi controls this setting on the main thread.
