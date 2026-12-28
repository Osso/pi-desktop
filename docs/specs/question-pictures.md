# Pictures in questions

An agent can attach a picture to a question and to each of its options, for example two mockups to choose from (user request 2026-12-28).

## What it must do

- [x] `ask_questions` has an optional `image` on a question and on each option. The pi server checks the file and sends its absolute path, without picture data: PNG, JPEG, GIF or WebP, at most 20971520 bytes.
- [x] The question card shows the question's picture below its text and an option's picture inside the option, in the session and in the Inbox. Options with pictures stand side by side where the width allows it. A picture is made smaller to fit, never larger.
- [x] Read each file once when the card opens, from the machine and session that asked, with the same path as [picture links](../pi-server-design.md). Tell the format by the bytes, not by the file name.
- [x] A press on a picture enlarges it and does not pick the option.
- [x] While a picture loads, and when it cannot be read, a short note takes its place. The question can be answered in both cases.

## Implementation inventory

- `src/questions.rs`: the fields.
- `src/app/question_pictures.rs`: loading and display.
- `src/app/image_view.rs`: decoding and the enlarged view.

## Tests asserting this spec

- `src/app/question_pictures/tests.rs`
