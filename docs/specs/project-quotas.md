# Project quotas

Manage resource limits for projects on the connected hub without opening a session. On the local hub, create empty managed projects and select them when starting new sessions. The server chooses the project account and enforces the limits.

## What it must do

- In the session sidebar, **Project quotas** opens the same page without switching sessions. Show the shortcut on right-click for live session rows, whether open or not, and for active sub-agents of the attached session that support setting effort.
- List mapped projects from the hub, not from session directories. Never send quota commands to a spoke. Group projects under a distinct header for each machine. Show the machine name and one **Refresh** in that header.
- Show a compact usage summary for each project before its limit fields. Keep the summary visible when the fields are hidden. Show disk usage in decimal GB and charged RAM and estimated working memory in GiB. Charged RAM includes cache.
- Show a disk meter for disk usage and a RAM meter for charged RAM. Show each meter only when its current hard limit is finite and greater than zero. Keep the usage values visible without a meter. Do not use the RAM throttle threshold as a meter limit.
- Keep limit fields hidden by default. For each editable project, **Edit limits** shows its fields and **Apply**. **Hide limits** closes only that editor without applying or discarding unsaved edits. Reopening the editor restores those edits.
- Show all three limit fields in one row when space permits. Wrap them on narrower windows. Keep each current limit with its field. Use decimal GB for the disk hard limit and GiB for the RAM throttle threshold and hard limit. Both RAM limits apply across the project's managed workers, not to each worker separately.
- Provide one **Apply** per project to submit its limit edits together. Preserve the exact byte values of unchanged limits. Either RAM limit can be unlimited. A finite throttle threshold cannot exceed a finite hard limit.
- Projects without a disk limit are read-only. Show their usage and a read-only message, but no limit editor or **Edit limits** control. Allow at least 5 GB above disk use for an edited disk limit and at least 1 GiB for a finite RAM limit. The server checks live usage before applying.
- Show the limits returned by the server after applying, including disk rounding. Display refusals without claiming success. Do not replay writes after a disconnect.

## Managed project creation and session start

- [x] Create an empty managed project on the local hub without opening a session. Require a disk hard limit. Both RAM limits are optional.
- [x] In **New session**, **Start in <project ID>** starts a managed session directly. The server starts the session in the project's default checkout. Keep ordinary path selection and path-based starts unchanged.
- [x] Accept session summaries with or without `projectId`. Do not infer project membership from `cwd` when `projectId` is absent.

## Move to project

- [x] Show **Move to project…** in the session row menu only for ordinary live main sessions on an online hub. Do not offer it for managed sessions, sub-agents, offline sessions, or sessions on spokes.
- [x] Show **Move to project…** as a second-level submenu, like **Move to machine…**. List only existing projects on that hub. Do not offer project creation or quota fields in the move. The destination is a new subfolder named from the source directory's basename.
- [ ] The host must exclude Syncthing paths from project moves.
- [x] Before confirmation, show the planned source, destination, and project ID. List every affected session with its name, ID, current `cwd`, `newCwd`, and running state. Show the restart effects for affected sessions.
- [x] Before confirmation, explicitly warn that other agents in the destination project can read the full session history, including tool output.
- [x] Move only after the user confirms the displayed plan. Use the updated live session summaries returned by the hub. Do not replay either request after a disconnect.

## Server commands

- `list_project_quotas`, `set_project_quota`, and `create_project` are outer server requests. Send `create_project` only to the local hub.
- `create_project` takes `{projectId, diskMaxBytes, memoryHighBytes, memoryMaxBytes}`. It uses the same limit rules as `set_project_quota`: require `diskMaxBytes` and send JSON null for either unset RAM limit.
- `create_project` returns the same response as `set_project_quota`. All three quota responses contain `projects` with the effective limits, `uid`, `diskUsedBytes`, `memoryCurrentBytes` and `memoryWorkingBytes`.
- For a new managed session, send outer `start_session` with `projectId` and omit `cwd`. For an ordinary path-based start, send `cwd` as before and omit `projectId`.
- For the move preview, send `preview_project_move` to the hub with `{sessionId, runtimeInstanceId, projectId, create: false}`. Omit the limit fields.
- To confirm, send `project_move` to the same hub with the same fields and values, including `create: false`, plus the preview's `planId`. The response contains the updated live session summaries.
