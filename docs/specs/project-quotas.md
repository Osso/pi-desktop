# Project quotas

Manage project limits and Allison’s account disk quota without opening a session. On the local hub, create empty managed projects and select them when starting new sessions. The server chooses the project account and enforces the limits.

## What it must do

- Keep the **Project quotas** shortcut at the top of the session sidebar. It opens the page without switching sessions. Do not show this shortcut in the session or agent row menus.
- List mapped projects from the hub, not from session directories. Never send quota commands to a spoke. Group projects under a distinct header for each machine. Show the machine name and one **Refresh** in that header. Show the project count beside the machine name when the machine is online and the quota list is available.
- In each online machine header, show the available and total space in decimal GB for the filesystem that contains the machine’s home directory, when the machine reports those values. Show this space even if the project list is empty or unavailable. These values describe the filesystem, not a Unix user quota or a project quota. For the login of an account with its own disk, show that disk instead.
- Show a compact table under each machine header when its project list is available and nonempty. Use one row per project under the shared **Project**, **Disk (GB)**, **RAM (GiB)**, and **Limits** headings. Show disk usage in decimal GB and charged RAM in GiB. Charged RAM includes cache.
- In each usage cell, show the amount on the left and the percentage or limit status on the right. For a finite positive hard limit, show the amount used and the limit, with a meter below them. Use the error color for both the meter fill and the percentage when the used byte count is at least 90% of the hard limit in bytes. Use the exact byte counts, not the rounded percentage shown in the cell. Without a finite positive hard limit, omit the meter and percentage. Show **No limit** for Disk or **No hard limit** for RAM. Do not use the RAM throttle threshold as a meter limit.
- On hover, show the UID for the project name, disk usage with the limit and free space when applicable, and charged RAM with the working-memory estimate and hard limit when applicable. On hover over **Read-only**, explain that no disk limit is set.
- Keep limit fields hidden by default. For each editable project, **Edit** opens its fields and **Apply** directly below its row without hiding its usage. **Hide** closes only that editor without applying or discarding unsaved edits. Reopening the editor restores those edits.
- If **Refresh** fails while the machine remains online, keep its projects’ unsaved limit edits. If a successful project list no longer includes a project, discard that project’s unsaved limit edits.
- Show all three limit fields in one row when space permits. Wrap them on narrower windows. Keep each current limit with its field. Use decimal GB for the disk hard limit and GiB for the RAM throttle threshold and hard limit. Both RAM limits apply across the project's managed workers, not to each worker separately.
- Provide one **Apply** per project to submit its limit edits together, except during a limit conflict. Preserve the exact byte values of unchanged limits. Either RAM limit can be unlimited. A finite throttle threshold cannot exceed a finite hard limit.
- When a successful refresh reports server limits that differ from the values on which a project’s unsaved edits are based, replace that project’s **Apply** with **Reload limits**. Show **Reload limits** only while this conflict exists. Selecting it discards only that project’s unsaved limit edits and fills its fields with the latest limits already received from the server. Do not send a write request.
- Projects without a disk limit are read-only. Show their usage and a **Read-only** label, but no limit editor or **Edit** button. Allow at least 5 GB above disk use for an edited disk limit and at least 1 GiB for a finite RAM limit. The server checks live usage before applying.
- Keep the editor open after **Apply** and show the limits returned by the server, including disk rounding. Display refusals without claiming success. Do not replay writes after a disconnect.

## Account disk quota

- [ ] Show Allison’s account quota under the machine header whose account matches the quota user. Show the row even when project quotas for that machine are unavailable. Do not treat filesystem space in the header as account quota data.
- [ ] Show used space, free space under the hard limit, and the hard limit in decimal GB. Show a meter for used space against the hard limit.
- When the account row has `dataDisk`, first show a **Projects disk** row with that disk’s used, total and free space, without **Edit**. Name the quota row **Home, system disk**; **Edit** changes only that quota.
- When `dataDisk.space` is null, say in the row and in the machine header that the disk is not mounted. Never show the system disk’s numbers in its place. When the quota list of the machine that owns the account cannot be read, show no disk space in the header.
- [ ] Account rows also show RAM use and limit, read-only.
- [ ] Provide one disk limit field under **Edit**. Require at least 5 GB above current disk use. Apply the same value to the disk soft and hard limits. Do not change inode limits.
- [ ] If **Refresh** fails while the machine remains online, keep the account quota editor’s unsaved disk limit. If a successful quota inventory no longer lists the account, close its editor and discard its unsaved disk limit.
- [ ] Report write failures. Do not retry an account quota write automatically, including after a disconnect.

## Managed project creation and session start

- Show the **New project** form in a separate bordered card with **Cancel** in its header.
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
- [ ] Ignore successful and failed `list_project_quotas` replies from a previous machine link. Neither can replace the current project or account quota list after the machine reconnects. This rule applies only to inventory reads.
- `create_project` takes `{projectId, diskMaxBytes, memoryHighBytes, memoryMaxBytes}`. It uses the same limit rules as `set_project_quota`: require `diskMaxBytes` and send JSON null for either unset RAM limit.
- `create_project` returns the same response as `set_project_quota`. All three quota responses contain `projects` with the effective limits, `uid`, `diskUsedBytes`, `memoryCurrentBytes` and `memoryWorkingBytes`.
- [ ] Read `accountQuotas` alongside `projects` in the quota response from the primary authorized hub. Send the outer `set_account_quota` request with `{user, diskMaxBytes}` through that hub only. Account quota reads and writes do not require a separate account daemon.
- For a new managed session, send outer `start_session` with `projectId` and omit `cwd`. For an ordinary path-based start, send `cwd` as before and omit `projectId`.
- For the move preview, send `preview_project_move` to the hub with `{sessionId, runtimeInstanceId, projectId, create: false}`. Omit the limit fields.
- To confirm, send `project_move` to the same hub with the same fields and values, including `create: false`, plus the preview's `planId`. The response contains the updated live session summaries.
