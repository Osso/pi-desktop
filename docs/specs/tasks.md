# Tasks panel

Shows the open session's project requests and implementation tasks beside the transcript, and lets the user add tasks, request changes and answer walkthroughs. Source: `src/app/tasks.rs` and `src/app/tasks/`.

## What it must do

### Access and dependencies

- [x] Use `/usr/local/bin/lt api --status` as `pi-desktop` for all tracker calls, including attachments. Only `lt` obtains the address, CA and token from Secrets Broker. Desktop must not read the token. Send JSON on stdin. Ignore `LT_DB` and stop each attempt after 30 seconds. Show errors in the panel.
- [ ] Require `ffmpeg` and `ffprobe` on `PATH` for video attachments. If either is missing, that video shows an error; requests, tasks and pictures still work.
- [x] Try a read at most three times for a timeout, an incomplete reply (`lt` exit 4), or HTTP 429, 502, 503 or 504. Honor `Retry-After`; report the error instead of waiting more than five seconds. Do not retry a broker refusal or repeat a save automatically.

### Panel

- [ ] The checklist button in the session header, or Ctrl+T, opens and closes the panel. While open, it takes the place of the diff panel. It uses at most 34% of the window width to leave room for the conversation.
- [ ] The panel starts closed, even if it was open when Desktop closed or Desktop restores unsent drafts.
- [x] Opening **Subscription usage** closes **Tasks** and stops polling. Ctrl+T cannot reopen Tasks on that page. Returning to the conversation keeps Tasks closed and preserves both drafts.
- [ ] **Original requests** lists `partial` and `missing` requests first. Opening an entry scrolls its title and actions to the top without reordering requests. **Implementation tasks** hides completed tasks whose title starts with `Pictures: `; their media shows under the linked request.
- [ ] In open and closed rows, wrap task and request titles to show the full text without truncation and keep the row controls visible.
- [x] Web addresses open in the browser; `lt-` ids open the task in the panel.
- **Zoom** opens a request, task or walkthrough picture in the viewer. It opens at **Fit**, which never enlarges the picture. **100%** shows actual screen pixels; **−** and **+** step through 100, 125, 150, 200, 300 and 400%. Scroll or press the arrow keys to move around a larger picture. **Close** or Escape returns to the same step. Marked areas still navigate between steps.
- [x] Pictures show inline. Videos play, pause, resume and rewind inline. Unreadable videos show the reason.

### Video playback (`req-5c7e19d297d763d1e3982fa6570aa392`)

- [x] Play MP4 and WebM attachments in task details and walkthrough steps in the existing Tasks panel. The tracker allows up to 50 MiB per attachment.
- [x] In both places, let the user play, pause and seek, and select a playback speed of 0.25×, 0.5× or 1×.
- [x] Click the video frame to open the same video in a full-window player. Keep the playback controls available there. Escape returns to the same task or walkthrough step.
- [x] A walkthrough step uses `kind: picture` for a recording of the running product and `kind: drawing` for planned material. The step uses `attachment_id` to identify its video attachment.
- [x] Show walkthrough `areas` at their fractional positions on the displayed video frame, inline and in the full-window player. Clicking an area goes to its target step instead of opening the full-window player.

### Markdown chat links

- [ ] Follow `[Task](pi://task/lt-716d)` or `[Request](pi://request/req-...)` to open the Tasks board for the item's project and show the item. Replace `req-...` with the full request ID.
- [ ] Follow `[Task walkthrough](pi://walkthrough/lt-716d)` to open that task's walkthrough, or `[Request walkthrough](pi://walkthrough/req-...)` to open the first walkthrough for that request. The Tasks board shows the item's project.
- [ ] Following a link does not change the selected chat, even when the item belongs to a different project. Messages still go to the selected session. Closing and reopening the Tasks panel with the checklist button shows the selected session's project again.
- [ ] If the link has no ID or the ID does not match an item, show a clear error instead of opening a different item.

### Form controls

- [ ] In **Change It**, **Request a Change** and **Add Task**, put the form buttons below the fields and align them to the right. **Ctrl+Enter** submits when the form is valid, including when the **Add Task** title has focus. **Enter** inserts a newline in multiline fields.

### Add Task

- [ ] Show **Add Task** on both **Original requests** and **Implementation tasks**, even when the board is empty. Open a form for the current project.
- [ ] Require a nonblank title in **What should be done?**. **Details** is optional. **Cancel** closes the form without saving. **Add** captures the selected project session at submission and saves the task to the tracker.
- [ ] As soon as the tracker confirms the save, close the form, switch to **Implementation tasks**, and show the stored task without waiting for the next poll.
- [ ] After the tracker confirms the save, send a steer message to the captured session to start work on the stored task. Include the task ID, title and details. Do not wait for the active turn to end or redirect the message if the user switches sessions.
- [ ] If the message fails or its receipt is unconfirmed, show the reason and **Retry message** in the captured session. Retry only the steer message to that session; do not send a second task-creation POST. Warn that retrying an unconfirmed message can send a duplicate message.
- [ ] If a save fails, show the reason and keep the title and details. If the result is uncertain, check the tracker before allowing a retry. If the tracker confirms that it stored the task, show it without saving again. Allow a retry only after confirming that the task was not stored. If the check cannot confirm either result, keep the draft and do not repeat the save.

### Row actions and completion

- [ ] With Tasks open, Tab from an empty composer moves focus to **Original requests**. Subsequent Tab presses reach **Implementation tasks**, then the visible row titles and tick buttons. Enter activates the focused tab, row title or tick button.
- [ ] On both tabs, put a round tick button immediately to the right of the item's state. The button works when the row is collapsed or expanded. Its accessible label is **Mark Done** for unfinished items and **Reopen** for completed tasks or fulfilled requests.
- [ ] On an original request, **Mark Done** sets fulfillment to `fulfilled`; **Reopen** sets it to `partial`. Append dated evidence of each change without replacing earlier evidence.
- [x] On an implementation task, **Mark Done** closes the task; **Reopen** returns it to `pending` and clears the assignee in the same write to release the prior claim.
- [ ] These actions change only the selected item. Do not change linked requests or tasks, and do not send a session message. Show the new state only after the tracker confirms the save. If the save fails, show the reason and keep the displayed state and available action unchanged.
- [ ] In expanded rows on both tabs, put **Request a Change** and the available walkthrough actions in **More**. Keep dated changes, comments and **Walkthrough requested** visible outside **More**.

### Request Work

- [ ] In expanded rows, show the blue **Request Work** button as the primary action only for unfinished implementation tasks and original requests that are not fulfilled.
- [ ] Show **Request Work** only in a session for the item's own project. In another project's session, show which project to open instead of the button. Do not send a work request from that session.
- [x] For an implementation task, one click sends a steer message that requests work on the existing task and includes its ID, title and details. Do not create a task or write to the tracker.
- [ ] For an original request, one click sends a steer message that asks the session to continue work on the existing request. Include the request ID, title and linked task IDs. Do not create a task or write to the tracker.
- [ ] On either tab, send the message to the selected project session without waiting for its active turn to end. If the message fails or its receipt is unconfirmed, show the reason and **Retry message**. Retry sends only the steer message and is subject to the same project rule.
- [ ] When the receipt is confirmed, show **Work requested** while that item stays expanded.

### Walkthroughs

- Always show fulfillment in the request row, whether collapsed or expanded. Show walkthrough actions through **Ask for Walkthrough**, **Asked** or **Walk Through** in the expanded row's **More** menu.
- On a task, check for a walkthrough when the detail opens. Only a 404 means none exists. Save an ask on the linked request or, for an unlinked task, as the exact comment `Walkthrough asked by Alessio`. Show **Asked** after the tracker accepts it.
- **Fill Tasks** stays in the header, including for empty or new projects. Show **Asked** until the project's request list changes. Do not write a tracker record for this action.
- Send each ask to the selected project session without confirmation or stopping its turn. Asks and changes steer an active turn; they do not wait for it to finish. Include the walkthrough skill and the requested item type, ID and title, or the project slug and instructions to fill requests and link tasks.
- **Walk Through** replaces the conversation with the original words, ordered steps, picture or video, note and question. The Tasks panel stays open. **Back to Conversation** restores the conversation. A request with several walkthroughs has one **More** menu entry for each, labeled with its task ID.
- If the steps, a picture or a video do not load, show the reason and **Try Again**.
- Long request titles, step notes, saved answers and load errors wrap within the page. They do not push the controls or labels beside them out of view.
- [ ] Show about three lines of a long original request, with a control to expand and collapse the full text.
- [ ] Pin **Right**, **Change It** and the open note field to the bottom of the page. The content above them scrolls. At 1280×720 neither a long original request nor a tall picture pushes them below the window.
- Fit the picture and its marked areas in the space above the note and question.
- Show **Real picture**, **Drawing** or **Not shown**. A step without a picture explains why. Selecting a step or pressing a marked picture area opens that step.
- **Right** saves immediately. **Change It** takes a nonblank note. A refused save keeps the note and offers **Send Again**. Unsent notes survive a normal restart.
- After a saved change, send the request title, task ID, step title, answer ID and exact note to the session that opened the walkthrough. **Right** sends no session message. No answer requires approval or blocks the work.
- Except for **Fill Tasks**, which has no tracker write, send session messages only after the tracker write succeeds. If the message fails, or its receipt is not confirmed, show the reason and **Retry message** in that session. Retry sends only the message, not the tracker write. After an unconfirmed receipt, warn that a retry may send a duplicate.
- Keep undelivered messages through a normal restart. A message that was still being sent returns as unconfirmed. Do not resend automatically.
- API, relative to the Tasks address:
  - `GET /tasks/{id}/walkthrough`: steps and answers; `404` means the task has no walkthrough
  - `GET /tasks/{id}/comments`: finds an earlier ask on an unlinked task by its exact `content`; shows and checks requested task changes
  - `PATCH /requests/{id}`: `add_words`; appends a dated change to the request after an empty line
  - `POST /tasks/{id}/comments`: `content`; saves an ask on an unlinked task or a requested task change and returns `201`
  - `POST /tasks/{id}/walkthrough/answers`: `step_id`, `verdict` (`right` or `change`) and, for a change, `note`; returns `201` and the updated walkthrough
  - `POST /requests/{id}/walkthrough/ask`: no body; returns `200` and the updated request
  - `GET /attachments/{id}`: step picture or video, where `{id}` is the step's `attachment_id`

### Polling

- [ ] Load when the panel opens or the selected session's directory or mapped project changes, then again 20 s after each load ends. Closing the panel stops polling.
- [x] A failed refresh shows its error and keeps the last loaded lists. The next poll, or **Try Again**, loads them again.

### Project mapping

- [x] Select `vermintide-engine` for Vermintide 2 Engine session `01a26c13-7d86-7600-93ff-95557c792e3f`. Reload when switching to or from the game in the same checkout. World of Osso uses `world-of-osso`; Osso Lang uses `osso-lang`.
- [x] Otherwise map the session directory to a project in this order: `<slug>` in `/home/osso/<slug>/src`, a project with requests matching the directory (including worktrees such as `pi-desktop-tasks`), then the last directory name.

### Request a Change

- [x] **Request a Change** in an opened request or task opens an empty **What should change?** field. **Send** needs nonblank text. Apart from the row's **Mark Done** and **Reopen** actions, the panel does not edit fulfillment or evidence. Linked tasks are read-only in request details.
- [x] **Send** first stores the exact words. On a request, append `YYYY-MM-DD: <words>` with the user's local date below the earlier entries. On a task, save a comment. If the save fails, send no session message, show the reason and keep the text (user report 2026-12-31).
- [x] Then close the field and show the stored entry at once: in the request, or below the task's description as `YYYY-MM-DD: <words>`. An opened task shows all changes the user requested in Desktop, not the comments of agents.
- [x] If the tracker does not confirm the save, lock the words and offer **Check**. It looks for words added since **Send** and never writes. If they are missing, **Send** is available again. This state survives a restart. Words the user sends twice are stored twice.
- [x] Then steer the selected project session with the item type, ID, title and text, and the statement that the dated words are already stored, and instructions to update state and evidence, and make the correction.
- [x] In the steering message for a request or task, start the user's exact words on a separate line from the surrounding instructions. Preserve whitespace and line breaks, and add no punctuation to the user's text.
- [x] A failed or unconfirmed session message shows **Tracker saved** with the reason and **Retry message**. Retry does not store the words again.
- [ ] Unsent text survives a normal Desktop close and restart in the window snapshot. When the user opens the panel manually, the restored drafts are available and the first listed request with a draft expands. Drafts are not sent until **Send**.

### Blockers

- [x] An opened task shows **Blocked by** below its description and dated changes: the ID, title and status of each task that blocks it, or **No blockers**. The ID opens that task, also in another project. Read the blockers when the task opens and at each poll. If the read fails, show the reason and **Try Again**.
- [x] **Add Blocker** opens a search field with the uncompleted tasks of the project that match by ID or title. It leaves out the task itself and its present blockers. A full task ID adds a task of another project or a completed task. A click adds a task, **Enter** adds the first one, and **Escape** closes the search.
- [x] **X** beside a blocker removes it without a confirmation.
- [x] After each change, show the blockers that the tracker has stored. If the tracker refuses a change, show its reason, including for a duplicate or a cycle. Do not repeat the change automatically.
- API, relative to the Tasks address:
  - `GET /tasks/{id}/dependencies`: the `depends_on` task IDs; `GET /tasks/{id}` reads a blocker that is not in the loaded project
  - `POST /tasks/{id}/dependencies`: `depends_on`
  - `DELETE /tasks/{id}/dependencies/{blocker}`

## Implementation inventory

- `src/app/tasks.rs`: panel state, polling and drafts
- `src/app/tasks/api.rs`: tracker calls and project mapping
- `src/app/tasks/api/lt.rs`: run `lt`, limit request time and interpret status and `Retry-After`
- `src/app/tasks/api/change.rs`: store and check requested changes
- `src/app/tasks/blockers.rs`, `src/app/tasks/api/blockers.rs`: show, add and remove blockers
- `src/app/tasks/api/walkthrough.rs`: walkthrough data and calls
- `src/app/tasks/presentation.rs`: opens and asks for walkthroughs; keeps step notes
- `src/app/tasks/walkthrough.rs`, `src/app/tasks/walkthrough/`: walkthrough page and pictures
- `src/app/tasks/delivery.rs`: session messages and retry
- `src/app/tasks/view.rs`: tabs, rows and details
- `src/app/composer.rs`: moves keyboard focus from the empty composer to Tasks
- `src/app/tasks/done.rs`, `src/app/tasks/api/done.rs`: row completion controls and tracker writes
- `src/app/tasks/editor.rs`: **Request a Change** form and dated task changes
- `src/app/tasks/links.rs`: links in descriptions
- `src/app/tasks/media.rs`: pictures and video
- `src/app/tasks/zoom.rs`, `src/app/image_view.rs`: zoom controls and the picture viewer
- `src/app/restart.rs`: saves and restores change drafts, step notes and undelivered messages
- `src/app/header.rs`: Tasks button
- `src/app/keys.rs`, `src/app/render.rs`: keyboard focus and panel placement

## Tests asserting this spec

- Unit tests in `src/app/tasks/api.rs`, `links.rs` and `media.rs`. The API tests use `tests/fixtures/tasks_lt.py` as a test-only `lt` stand-in and a loopback server.

- `src/app/tasks/done.rs` checks Tab and Enter from the empty composer through the tabs to a collapsed implementation task's **Reopen** button. It also checks closing and reopening a collapsed task. `src/app/tasks/api/done.rs` checks that reopen sends `pending` and an empty assignee in one PATCH.
- `src/app/tasks/view.rs` checks fulfillment badges with and without walkthroughs and that an opened request scrolls its actions to the top.
- `src/app/tasks/tests.rs` checks when **Fill Tasks** can be used again, stopping the poll, keeping the text after a failed refresh or task comment, and restoring serialized change drafts.
- `src/app/tasks/api/change.rs` checks repeated words, lost answers and refusals; `src/app/tasks/editor.rs` checks a saved change and an unconfirmed one after a restart.
- `src/app/tasks/api/blockers.rs` checks blockers of another project, the stored list after a change, a lost reply and a refusal; `src/app/tasks/blockers.rs` checks the offered tasks, the controls and a late result.
- `src/app/tasks/api/walkthrough.rs` checks the walkthrough and comment calls and invalid steps.
- `src/app/tasks/walkthrough/picture.rs` checks that marked areas follow the picture size and accept clicks; `src/app/tasks/walkthrough/tests.rs` checks restoring step notes.
- `src/app/tasks/delivery.rs` checks the receiving session, message text, steering, keeping a change pending until its receipt, retry and no automatic resend; `src/app/restart/tests.rs` checks that undelivered messages survive a restart.

## Out of scope

- Creating original requests and editing implementation task titles or details directly in the panel.
