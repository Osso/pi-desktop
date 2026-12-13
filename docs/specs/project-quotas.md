# Project quotas

Manage resource limits for projects on the connected hub without opening a session. The server chooses the project account and enforces the limits.

## What it must do

- Right-click a live session or active sub-agent and select **Project quotas** to open the same panel as the sidebar without switching sessions.

- List mapped projects from the hub, not from session directories. Never send quota commands to a spoke.
- Show disk usage and the hard limit in decimal GB. Show charged RAM, estimated working memory, the throttle threshold and the hard limit in GiB. Charged RAM includes cache. Both RAM limits apply across the project's managed workers, not to each worker separately.
- Apply edits only on explicit request. Preserve the exact byte values of unchanged limits. Either RAM limit can be unlimited. A finite throttle threshold cannot exceed a finite hard limit.
- Projects without a disk limit are read-only. Allow at least 5 GB above disk use for an edited disk limit and at least 1 GiB for a finite RAM limit. The server checks live usage before applying.
- Show the limits returned by the server after applying, including disk rounding. Display refusals without claiming success. Do not replay writes after a disconnect.

## Server commands

`list_project_quotas` and `set_project_quota` are outer server requests. A write includes `projectId`, `diskMaxBytes`, `memoryHighBytes` and `memoryMaxBytes`. Use JSON null for unlimited RAM. Both responses contain `projects` with the effective limits, `uid`, `diskUsedBytes`, `memoryCurrentBytes` and `memoryWorkingBytes`.
