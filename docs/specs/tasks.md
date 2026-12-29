# Tasks panel

Shows the open session's project requests and implementation tasks beside the transcript, and lets the user correct a request's recorded result and answer its walkthroughs. Source: `src/app/tasks.rs` and `src/app/tasks/`.

## What it must do

### Access and dependencies

- [ ] Use `https://tasks.localdomain` with the bearer token in `~/.config/llm-tasks/token` on the computer that runs Desktop. Only the Tasks client adds `/etc/ssl/osso/nas-ca.pem` to the system roots. It checks the server name and certificate. A missing or invalid CA file stops the request. A missing or empty token shows an error in the panel.
- [ ] Require `ffmpeg` and `ffprobe` on `PATH` for video attachments. If either is missing, that video shows an error; requests, tasks and pictures still work.
- [x] Retry transient read failures and report refusals. Do not repeat a save automatically.
- [x] Accept only a loopback `http` address in `PI_DESKTOP_TASKS_URL`. Only debug builds read this variable.

### Panel

- [ ] The checklist button in the session header opens and closes the panel. While open, it takes the place of the diff panel. It uses at most 34% of the window width to leave room for the conversation.
- [ ] **Original requests** lists `partial` and `missing` requests first. Opening an entry scrolls its title and actions to the top without reordering requests. **Implementation tasks** hides completed tasks whose title starts with `Pictures: `; their media shows under the linked request.
- [x] Web addresses open in the browser; `lt-` ids open the task in the panel.
- **Zoom** opens a request, task or walkthrough picture in the viewer. It opens at **Fit**, which never enlarges the picture. **100%** shows actual screen pixels; **−** and **+** step through 100, 125, 150, 200, 300 and 400%. Scroll or press the arrow keys to move around a larger picture. **Close** or Escape returns to the same step. Marked areas still navigate between steps.
- [x] Pictures show inline. Videos play, pause, resume and rewind inline. Unreadable videos show the reason.

### Walkthroughs

- A request without a walkthrough shows **No walkthrough** or **Asked for** in its row and its fulfillment in the opened details. A request with a walkthrough shows its fulfillment in the row.
- Put **Walk Through** or **Ask for Walkthrough** above the evidence in each request and task. On a task, check for a walkthrough when the detail opens. Only a 404 means none exists. Save an ask on the linked request or, for an unlinked task, as the exact comment `Walkthrough asked by Alessio`. Show **Asked** after the tracker accepts it.
- **Fill Tasks** stays in the header, including for empty or new projects. Show **Asked** until the project's request list changes. Do not write a tracker record for this action.
- Send each ask to the selected project session without confirmation or stopping its turn. Asks and changes steer an active turn; they do not wait for it to finish. Include the walkthrough skill and the requested item type, ID and title, or the project slug and instructions to fill requests and link tasks.
- **Walk Through** replaces the conversation with the original words, ordered steps, picture, note and question. The Tasks panel stays open. **Back to Conversation** restores the conversation. A request with several walkthroughs has one button for each, labeled with its task ID.
- If the steps or a picture do not load, show the reason and **Try Again**.
- Long request titles, step notes, saved answers and load errors wrap within the page. They do not push the controls or labels beside them out of view.
- Fit the picture and its marked areas in the space above the note and question. At 1280×720 a tall picture must not push **Right** or **Change It** below the window.
- Show **Real picture**, **Drawing** or **Not shown**. A step without a picture explains why. Selecting a step or pressing a marked picture area opens that step.
- **Right** saves immediately. **Change It** takes a nonblank note. A refused save keeps the note and offers **Send Again**. Unsent notes survive a normal restart.
- After a saved change, send the request title, task ID, step title, answer ID and exact note to the session that opened the walkthrough. **Right** sends no session message. No answer requires approval or blocks the work.
- Except for **Fill Tasks**, which has no tracker write, send session messages only after the tracker write succeeds. If the message fails, or its receipt is not confirmed, show the reason and **Retry message** in that session. Retry sends only the message, not the tracker write. After an unconfirmed receipt, warn that a retry may send a duplicate.
- Keep undelivered messages through a normal restart. A message that was still being sent returns as unconfirmed. Do not resend automatically.
- API, relative to the Tasks address:
  - `GET /tasks/{id}/walkthrough`: steps and answers; `404` means the task has no walkthrough
  - `GET /tasks/{id}/comments`: finds an earlier ask on an unlinked task by its exact `content`
  - `POST /tasks/{id}/comments`: `content`; saves an ask on an unlinked task and returns `201`
  - `POST /tasks/{id}/walkthrough/answers`: `step_id`, `verdict` (`right` or `change`) and, for a change, `note`; returns `201` and the updated walkthrough
  - `POST /requests/{id}/walkthrough/ask`: no body; returns `200` and the updated request
  - `GET /attachments/{id}`: step picture

### Polling

- [ ] Load when the panel opens or the selected session's directory or mapped project changes, then again 20 s after each load ends. Closing the panel stops polling.
- [x] A failed refresh shows its error and keeps the last loaded lists. The next poll, or **Try Again**, loads them again.

### Project mapping

- [x] Select `vermintide-engine` for Vermintide 2 Engine session `01a26c13-7d86-7600-93ff-95557c792e3f`. Reload when switching to or from the game in the same checkout. World of Osso uses `world-of-osso`; Osso Lang uses `osso-lang`.
- [x] Otherwise map the session directory to a project in this order: `<slug>` in `/home/osso/<slug>/src`, a project with requests matching the directory (including worktrees such as `pi-desktop-tasks`), then the last directory name.

### Corrections

- [x] **Correct result** edits fulfillment, evidence and linked task ids. The form ignores clicks while it saves.
- [x] A failed save keeps the form and its text, and shows the error.
- [ ] Unsaved corrections survive a normal Desktop close and restart in the window snapshot. The panel reopens, and the first listed request with a draft expands. Drafts are not sent until **Save**.

## Implementation inventory

- `src/app/tasks.rs`: panel state, polling, drafts and saves
- `src/app/tasks/api.rs`: HTTP client, token and project mapping
- `src/app/tasks/api/walkthrough.rs`: walkthrough data and calls
- `src/app/tasks/presentation.rs`: opens and asks for walkthroughs; keeps step notes
- `src/app/tasks/walkthrough.rs`, `src/app/tasks/walkthrough/`: walkthrough page and pictures
- `src/app/tasks/delivery.rs`: session messages and retry
- `src/app/tasks/view.rs`: tabs, rows and details
- `src/app/tasks/editor.rs`: correction form
- `src/app/tasks/links.rs`: links in descriptions
- `src/app/tasks/media.rs`: pictures and video
- `src/app/tasks/zoom.rs`, `src/app/image_view.rs`: zoom controls and the picture viewer
- `src/app/restart.rs`: saves and restores correction drafts, step notes and undelivered messages
- `src/app/header.rs`: Tasks button
- `src/app/keys.rs`, `src/app/render.rs`: keyboard focus and panel placement

## Tests asserting this spec

- Unit tests in `src/app/tasks/api.rs`, `editor.rs`, `links.rs` and `media.rs`. The `lt serve` round trip in `api.rs` is ignored by default because it needs `~/.cache/panel-kit/{lt,sample.db}`.

- `src/app/tasks/view.rs` checks that an opened request scrolls its actions to the top.
- `src/app/tasks/tests.rs` checks when **Fill Tasks** can be used again, stopping the poll, failed refresh and save, and restoring serialized correction drafts.
- `src/app/tasks/api/walkthrough.rs` checks the walkthrough and comment calls and invalid steps.
- `src/app/tasks/walkthrough/picture.rs` checks that marked areas follow the picture size and accept clicks; `src/app/tasks/walkthrough/tests.rs` checks restoring step notes.
- `src/app/tasks/delivery.rs` checks the receiving session, message text, steering, retry and no automatic resend; `src/app/restart/tests.rs` checks that undelivered messages survive a restart.

## Out of scope

- Creating requests or tasks, and editing implementation tasks: the panel only corrects request results, asks the session to fill Tasks, asks for walkthroughs and records step answers.
