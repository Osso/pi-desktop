# Tasks panel

Shows the open session's project requests and implementation tasks beside the transcript, and lets the user correct a request's recorded result. Source: `src/app/tasks.rs` and `src/app/tasks/`.

## What it must do

### Access and dependencies

- [ ] Use `https://tasks.localdomain` with the bearer token in `~/.config/llm-tasks/token` on the computer that runs Desktop. Only the Tasks client adds `/etc/ssl/osso/nas-ca.pem` to the system roots. It checks the server name and certificate. A missing or invalid CA file stops the request. A missing or empty token shows an error in the panel.
- [ ] Require `ffmpeg` and `ffprobe` on `PATH` for video attachments. If either is missing, that video shows an error; requests, tasks and pictures still work.
- [x] Retry transient read failures and report refusals. Do not repeat a save automatically.
- [x] Accept only a loopback `http` address in `PI_DESKTOP_TASKS_URL`. Only debug builds read this variable.

### Panel

- [ ] The checklist button in the session header opens and closes the panel. While open, it takes the place of the diff panel. It uses at most 34% of the window width to leave room for the conversation.
- [ ] **Original requests** lists `partial` and `missing` requests first. Opening or closing a request keeps the list order and scroll position. **Implementation tasks** hides completed tasks whose title starts with `Pictures: `; their media shows under the linked request.
- [x] Web addresses open in the browser; `lt-` ids open the task in the panel.
- [x] Pictures show inline. Videos play, pause, resume and rewind inline. Unreadable videos show the reason.

### Polling

- [ ] Load when the panel opens or the session directory changes, then again 20 s after each load ends. Closing the panel stops polling.
- [x] A failed refresh shows its error and keeps the last loaded lists. The next poll tries again.

### Project mapping

- [x] Map the session directory to a project in this order: `<slug>` in `/home/osso/<slug>/src`, a project with requests matching the directory (including worktrees such as `pi-desktop-tasks`), then the last directory name.

### Corrections

- [x] **Correct result** edits fulfillment, evidence and linked task ids. The form ignores clicks while it saves.
- [x] A failed save keeps the form and its text, and shows the error.
- [ ] Unsaved corrections survive a normal Desktop close and restart in the window snapshot. The panel reopens, and the first listed request with a draft expands. Drafts are not sent until **Save**.

## Implementation inventory

- `src/app/tasks.rs`: panel state, polling, drafts and saves
- `src/app/tasks/api.rs`: HTTP client, token and project mapping
- `src/app/tasks/view.rs`: tabs, rows and details
- `src/app/tasks/editor.rs`: correction form
- `src/app/tasks/links.rs`: links in descriptions
- `src/app/tasks/media.rs`: pictures and video
- `src/app/restart.rs`: saves and restores correction drafts
- `src/app/header.rs`: Tasks button
- `src/app/keys.rs`, `src/app/render.rs`: keyboard focus and panel placement

## Tests asserting this spec

- Unit tests in `src/app/tasks/api.rs`, `editor.rs`, `links.rs` and `media.rs`. The `lt serve` round trip in `api.rs` is ignored by default because it needs `~/.cache/panel-kit/{lt,sample.db}`.

- `src/app/tasks/tests.rs` checks stopping the poll, failed refresh and save, and restoring serialized correction drafts.

## Out of scope

- Creating requests or tasks, and editing implementation tasks: the panel only corrects request results.
