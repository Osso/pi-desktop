# Project quotas

Manage resource limits for projects on the connected hub without opening a session. The server chooses the project account and enforces the limits.

## What it must do

- In the session sidebar, **Project quotas** opens the same page without switching sessions. Show the shortcut on right-click for live session rows, whether open or not, and for active sub-agents of the attached session that support setting effort.
- List mapped projects from the hub, not from session directories. Never send quota commands to a spoke. Provide one **Refresh** per machine to reload its project quotas.
- Show a compact usage summary for each project. Show disk usage in decimal GB and charged RAM and estimated working memory in GiB. Charged RAM includes cache.
- Show a disk meter for disk usage and a RAM meter for charged RAM. Show each meter only when its current hard limit is finite and greater than zero. Keep the usage values visible without a meter. Do not use the RAM throttle threshold as a meter limit.
- Show all three limit fields in one row when space permits. Wrap them on narrower windows. Keep each current limit with its field. Use decimal GB for the disk hard limit and GiB for the RAM throttle threshold and hard limit. Both RAM limits apply across the project's managed workers, not to each worker separately.
- Provide one **Apply** per project to submit its limit edits together. Preserve the exact byte values of unchanged limits. Either RAM limit can be unlimited. A finite throttle threshold cannot exceed a finite hard limit.
- Projects without a disk limit are read-only. Allow at least 5 GB above disk use for an edited disk limit and at least 1 GiB for a finite RAM limit. The server checks live usage before applying.
- Show the limits returned by the server after applying, including disk rounding. Display refusals without claiming success. Do not replay writes after a disconnect.

## Server commands

`list_project_quotas` and `set_project_quota` are outer server requests. A write includes `projectId`, `diskMaxBytes`, `memoryHighBytes` and `memoryMaxBytes`. Use JSON null for unlimited RAM. Both responses contain `projects` with the effective limits, `uid`, `diskUsedBytes`, `memoryCurrentBytes` and `memoryWorkingBytes`.
