# Pi server: per-machine session host and questions inbox

**Status:** design only, 2026-11-26. No implementation or deployment. The proposed interfaces below are not existing Pi interfaces.

## 1. Requirements and boundary

- Run a headless Pi service on each of `aso`, `agent-server`, and `travel-laptop`. The service is part of the Pi fork, not a fourth agent or an external orchestration product.
- Pi Desktop shows machines, their sessions, and the ability to start, stop, and attach on each machine. Disconnecting a client must not stop a session.
- Provide one inbox of pending `ask_questions` requests across sessions and child agents. Selecting a request opens its questions and permits the user to answer without first opening the associated session.
- Preserve the current Pi session, transcript, agent, Supervisor, and mailbox models. Do not copy conversations to a central host, run a model to discover sessions, or create another session registry in Pi Desktop.

**Recommendation (design):** a per-user `pi server` daemon with a private Unix socket; local connections over that socket and remote connections over SSH stdio; one persistent RPC worker per managed session. Pi Desktop is a multi-host JSONL client. The question inbox is a host-owned pending-request projection of the existing tool flows, not a projection of whatever dialog happens to be visible on a desktop.

## 2. Verified inventory

References in this section are relative to `/home/osso/Repos/pi/packages/coding-agent/` unless another root is given. Line references are from the local checkout, not an upstream release. Live deployment evidence is separately identified.

### 2.1 Session directory and liveness

| Mechanism | Verified source and consequence |
|---|---|
| Control DB | `src/core/session-control-db/control-db-path.ts:5–6` returns `<user state root>/control.sqlite`; `src/cli/control-command.ts:100–102` implements `pi control path`. `src/core/session-control-db/connection.ts:108` identifies it as shared across local Pi processes. |
| Registry | `src/core/session-control-db/schema.ts:24` defines runtime mailbox listeners; `:62` defines session metadata; `:172` defines session health. `src/core/agent-session.ts:3015–3049` registers and refreshes runtime mailbox listeners; `src/core/session-control-db/runtime-mailbox-registration.ts:93–107,194–204,252` writes registrations. |
| Live inventory | `src/core/session-directory.ts:42–77,145–204` reconciles live runtime bindings and heartbeat freshness with persisted health, constructs the list, and excludes subagent rows. `src/core/session-health.ts:38–57` defines sticky-dead and message eligibility. Do not treat PID existence as a sufficient liveness signal. |
| Agent-facing list | `src/core/tools/list-sessions.ts:9–17,31–57,76–80`: `list_sessions` reads the local directory; `include_ended` defaults to inclusion. It is not remote discovery and is not the same command as RPC `list_sessions`. |
| Saved-session list | `src/modes/rpc/rpc-sessions.ts:1–43`, `rpc-types.ts:78,116–128`, `rpc-mode.ts:399`, `docs/rpc.md:709–729`: RPC listing is a resume picker with `cwd`/`all` scope, not a live-process registry. Saved session path, session ID, cwd, name and history summary are available. |

Reuse `session-directory` for the host list, join by the actual Pi session ID to managed-worker state and saved-session metadata if additional display fields are necessary. Use the registry's liveness/health fields for unmanaged sessions. An ended transcript is not an attachable live process; a running process need not be server-owned.

### 2.2 Starting, stopping and attaching

**VERIFIED:** `src/modes/rpc/rpc-mode.ts:65–70,325–340,392` implements one active session with event subscriptions and JSONL stdin/stdout. `:466–470` (`new_session`) and `:618–628` (`switch_session`) replace the runtime inside this process; `src/core/agent-session-runtime.ts:298–323,483–519,663–687` implements runtime transitions/disposal. Neither RPC command attaches to another running Pi process. `rpc-mode.ts:450–464` aborts/interrupts work; `:733–751,816` disposes the RPC runtime on shutdown, including stdin EOF. A shutdown command is not a generic session supervisor.

**VERIFIED:** the interactive TUI resume picker (`src/modes/interactive/interactive-mode.ts:5829–5885,5946–5985`) switches the current runtime to a saved transcript. `src/cli/control-command.ts:74–83` uses session health and SIGHUP for a runtime restart; this is not an attachment interface. There is no equivalent current generic RPC attach interface demonstrated by these paths.

**VERIFIED:** Pi Desktop (`/syncthing/Sync/Projects/pi-desktop`) starts a local RPC child, reads/writes JSONL, and kills the child when its `Pi` handle drops (`src/pi.rs:1–67`). `src/app.rs:76–106` loads initial state; `src/app/sidebar.rs:133–137,322–419` lists/group sessions and uses new/switch commands. The current UI is a single-process client. Its RPC types, message renderer, agent view and question form can remain in use; process ownership and routing must move out of that client.

### 2.3 Existing remote transport

**VERIFIED:** `src/core/host-relay-client.ts:8–19` runs SSH with piped stdin/stdout and defaults to `pi relay serve`. `src/core/host-relay.ts:18–30,70–84,103–134,160` specifies newline-delimited hello/ack/mailbox/channel frames and sends queued records; `src/core/host-relay-store.ts:13–32,238–270` defines payloads and origin-based channel deduplication. Mailbox messages are addressed by session (and agent where applicable), with IDs and sequence information. Channel messages carry origin host/id, sender session/agent, body and time. `src/core/host-relay-resident.ts:33–89,144–175` starts and tracks the resident `pi relay connect` process; its identity check explicitly does not prove the SSH link is active (`:55`).

**INFERRED from the inspected protocol:** this is an asynchronous persisted delivery mechanism, not a session management RPC, host registry, or live event subscription protocol. Continue to use it for agent/agent and Supervisor messages. Do not tunnel interactive session streams and question list queries through mailbox/channel records. Reuse SSH authentication and the configured host names where suitable, not the relay's message format for an unrelated protocol. A machine can be reachable by SSH with a broken relay, and the reverse need not imply a reachable server.

### 2.4 Questions and answering

There are three distinct existing flows. They must not be confused with a single durable global inbox.

| Flow | Verified source and behavior |
|---|---|
| Main session asks | `src/core/tools/ask-questions.ts:24–94` defines the input/result (explicit `blocking`, one to four questions, choices or text, optional metadata); `:116–225` serializes UI panels in a process-local queue. `:241–269` runs local UI and optional Supervisor reply concurrently and dismisses/withdraws the other path. `:467–519` returns immediately for nonblocking calls or waits for the answer for blocking calls. |
| TUI and RPC UI | `ask-questions.ts:157–189` opens a custom TUI panel or `ui.questions`. `src/modes/rpc/rpc-mode.ts:93–136,159–162,783–785`, `rpc-types.ts:356–406`, `docs/rpc.md:1271–1278,1369–1390` implement `extension_ui_request` (`method: questions`), `extension_ui_response` with answers/cancel, and `extension_ui_dismiss`. The RPC dialog ID and promise are process-local; the dialog does not necessarily represent every queued question. |
| Nonblocking result | `ask-questions.ts:273–326,330–347,467–488` captures the original target and persists the resulting answer/cancellation as a runtime mailbox reply correlated with the tool-call ID. `docs/usage.md:254–258` documents that pending panels do not survive restart, although submitted answers are durable. |
| Supervisor | `src/core/tools/ask-questions-supervisor.ts:43–91` submits main-session requests to a configured Supervisor other than itself, watches mailbox replies, and withdraws a locally resolved request; it excludes child runtimes. `src/supervisor/mail.ts:14–25,48–80,145–190` routes by host/session. `extensions/supervisor-session/src/index.ts:187–189,210–234` opens escalated questions, reopens them after restart and stores user answers. |
| Existing question center | `src/core/session-control-db/schema.ts:44–57,199–215` defines user question and Supervisor request tables; `src/questions/question-center.ts:71–76,79–129,160–176` opens the store on the Supervisor host, lists both directions of questions and answers escalated questions. It rejects opening the remote store directly. `src/cli/questions-tui.ts:26–35,169–241,285–341` implements the question list and answer UI. `src/supervisor/question-answers.ts:14` is its user-answer entry point. Existing list history is bounded (three days); it is not a complete list of pending questions on all hosts. |
| Child agents | `extensions/agents-core/src/question-relay-tools.ts:26–56,72–84,104–138,155–243` sends the request to the parent, returns immediately or waits for a structured reply; the parent can answer or ask the user. `:261–334` validates the direct-child route and enqueues `ask_questions_answer` by child agent ID and request ID. A child question is currently not necessarily shown in the main user UI or submitted to the Supervisor. A parent may itself be a child. |

**INFERRED gap:** neither collecting RPC dialog events nor querying the Supervisor question center alone meets the requirement. It misses queued, unsupervised, TUI, and child questions. The pending-question lifecycle must be captured at the tool boundary shared by every participating runtime, including the child-aware wrapper. Preserve the existing result type, UI and mailbox delivery mechanisms rather than inventing an alternate tool.

### 2.5 `remote-agent` and this live session

**VERIFIED live on `aso`, 2026-11-26:** process ancestry of a Pyrun tool call in this session was Python → Pi tool worker PID 3856535 → Pi PID 3072908 → `/home/osso/.local/bin/remote-agent` PID 3072907 → user systemd PID 1860. The latter's command was `remote-agent __serve --state /home/osso/.local/state/remote-agent/sessions/pi-desktop`. `/proc/3072907/cgroup` and `/proc/3072908/cgroup` both identified `remote-agent@pi-desktop.service`; Pi's stdin/stdout/stderr were `/dev/pts/4`. This proves this session runs inside a remote-agent PTY, not an RPC worker. Other deployed versions/hosts were not inspected.

**VERIFIED separate source:** `/syncthing/Sync/Projects/cli/remote-agent` (Rust, not in the Pi fork):

- `src/main.rs:81–86,103–111`, `src/server.rs:92–149`, `remote-agent@.service:9`: hidden `__serve` launches its per-session service and runs a Pi child. `src/pty.rs:14–24,55–77` starts Pi on a PTY, independently of clients. `src/server.rs:283–310`, `src/pty.rs:84–112` handle process exit and terminate the process group when the owning service stops.
- `src/server.rs:16–27,165–240,312–350,440–498` serves authenticated QUIC peers, broadcasts and replays terminal state, and adjusts terminal geometry for attached clients. This is terminal I/O, not typed session RPC. Retained terminal state is in memory, not a durable transcript of rendered output across service restarts.
- `src/client.rs:520–526`, `src/local.rs:260–284,302–333` capture an image on the initiating desktop and encode/validate PNG; `src/server.rs:500–531,569–581` receives image frames, writes a server-side PNG and sends its path to Pi as bracketed paste. The local screenshot/clipboard does not require a desktop session on the remote host.

**Design reuse:** use remote-agent as an existing terminal attachment/lifecycle solution during migration. Do not make it a new mandatory dependency of the Pi RPC server. For a structured desktop RPC worker, existing `prompt`, `steer` and `follow_up` RPC commands already accept `ImageContent[]` (`src/modes/rpc/rpc-types.ts:23–28`); use that to send captured image content directly. No remote clipboard provider or terminal paste protocol is required for those commands. Preserve existing remote-agent TUI clipboard behavior for legacy sessions.

## 3. Proposed architecture

### 3.1 Ownership and lifecycle

`pi server` is a user-level service entry point in Pi, dispatched before normal session/model startup, similar to `pi control` and `pi relay`. The daemon owns a private Unix socket (proposed `$XDG_RUNTIME_DIR/pi/server.sock`, directory mode 0700, socket mode 0600). It does not start a model itself. `pi server --stdio` is a **connector** to the resident daemon; it does not own workers and does not create a daemon for each SSH connection.

Start each managed session as one `pi --mode rpc` worker with its own cwd and persisted session. Keep stdin open, continuously drain events/responses and explicitly track the worker's actual Pi session ID and runtime instance. To resume an ended session, launch with its existing persisted transcript via the existing Pi resume selection, not by sharing a transcript with another runtime. Reserve the session ID/path during start, use an atomic ownership check against the runtime registry (including unmanaged writers), and reject competing starts. A worker must not write another live session's transcript. Wait for worker state and registration before reporting successful start. Worker startup, exit and health are distinct from the results of a model turn.

Daemon holds worker process handles and subscriptions, not agent state. The latter remains in Pi. Do not duplicate its database registry. The daemon only adds ownership/attachment state; all ordinary inventory fields come from the directory. Sessions run as the configured OS user; no root, no HTTP listener, no new tokens.

Proposed `pi-server.service` user unit: `ExecStart=<installed pi> server`; `Restart=on-failure`, `KillMode=control-group`, `WantedBy=default.target`. Start on each machine; use systemd user lingering where the user wants execution without a login. On daemon/host failure the first slice does not automatically rerun prompts or resume model execution. Session history remains. Workers are terminated and shown as ended/interrupted; resume is explicit. This is different from **client** detach: closing a desktop, disconnecting SSH, or reconnecting a terminal client must never terminate a worker. If server-update survival becomes required, move worker ownership to individual user services with independent reconnectable RPC endpoints in a later slice (do not depend on an orphaned stdin pipe).

### 3.2 TUI lifecycle and migration

A live TUI has a Pi runtime coupled to its terminal. It cannot be converted to a managed RPC worker simply by finding its PID or opening its transcript. This is particularly important for the currently hosted `pi-desktop` session, which must not be disrupted by a migration.

- Existing remote-agent sessions already survive terminal detach under their own service. Include them in the host directory, mark them `terminal`/external, provide question inbox access after updating the Pi runtime, and preserve the existing terminal attachment route. Do not silently kill or restart them. For an unmanaged ordinary TUI, the same inventory/question access applies but terminal detach survival depends on its existing host (it is not provided by the server).
- New structured server sessions survive detachment regardless of which client started them. A future terminal attachment client (`pi attach`, or equivalent) should use the same resident worker and RPC protocol as GPUI. It must render the existing TUI features against session events/commands, not launch a second model session. The existing interactive mode is not presently an RPC client; this is real engineering work and requires parity testing. A server-owned TUI PTY backend with an in-process RPC adapter is an alternative if live existing TUI attachment is mandatory earlier, but it introduces competing UI ownership and integration work. Do not add both backends in slice one.
- To move a legacy TUI into structured server ownership, stop its owner intentionally, then resume its transcript under the server. Never attach a new worker to an existing live TUI's transcript. Provide an explicit `not_attachable` result rather than claiming full attachment support for these sessions.

Thus full native TUI client parity and adoption of arbitrary already-running TUI processes are **not** delivered by the minimal RPC-worker slice. Terminal-detachable legacy sessions remain available through remote-agent. If the user requires GPUI structured attachment to those exact live processes in the first release, the scope changes (see decisions).

### 3.3 Transport, authentication and clients

Pi Desktop configures one SSH destination per machine (local socket for its current host). Initial explicit destinations: `aso`, `agent-server`, `travel-laptop`. Use the same SSH identities and host verification as normal user SSH, e.g. SSH `-T` with a fixed `pi server --stdio` remote command. No new public port, relay mesh, or host discovery database. Reuse machine names from relay config when they are also valid SSH destinations; do not assume the current two-host relay config knows the laptop. On startup the server returns its actual host identifier, protocol version and instance ID. Reject ambiguous machine IDs; a UI row key is `(hostId, sessionId)`, never just a transcript filename or agent ID. Show connection loss per machine; do not turn it into an empty session or question list. Keep credentials on the SSH client and trust only the owner UID at the socket (private directory and peer check where supported). Worker logs go to stderr/journal, never into stdout JSONL.

Direct SSH allows Desktop to list and open sessions without the Supervisor or relay being online. The relay remains the delivery path for existing cross-host messages/decisions. No Desktop-to-Desktop protocol. Bound frames, queues and event buffers; disconnect a slow client rather than stalling a worker, and let clients resynchronize. Only authorized clients on the same user's machines can send ordinary Pi RPC commands; do not accept arbitrary user IDs or pretend a guest can have worker rights. Keep normal Pi project trust and tool approval semantics intact. The Desktop client must render required extension UI/approval requests; absence of a client is not consent.

### 3.4 Questions: one canonical origin record

**Design:** extend the existing local control DB schema and question-center code for pending `ask_questions` records. Capture at submission (before queueing the UI or sending the parent question), not from logs or RPC UI events. Key each record by a stable request ID scoped to the origin host, owning main session ID, originating runtime/agent identity, and tool-call ID. Persist questions, blocking flag, creation time, route, state, and optional linked Supervisor request reference. A source agent's own transcript/runtime ID and the owning main session ID are separate fields, unlike the current main-only directory. No second storage service.

Use one local transaction at origin for compare-and-set `pending → answered/cancelled` and recording a delivery reference. Keep terminal outcomes available for deduplication, but list pending records without the current three-day history cutoff. No model invocation. All answer surfaces (local TUI, Desktop, `answer_question` by parent, and Supervisor) must propose a resolution to the origin authority. Reuse existing validated answer types and delivery paths: settle the waiting blocking runtime once; enqueue nonblocking answers through its mailbox using the tool-call ID; route child replies via their existing structured answer mailbox; notify the parent that its child was answered by the user. Do not impersonate a parent-agent answer. Add a genuine user source to the child result/route. A disconnected Desktop does not withdraw a question; the originating runtime's actual abort/withdraw or stop does.

The Supervisor continues to decide or escalate as today. Link its request to the canonical origin ID and reconcile statuses via the existing relay/mail reply path. A Supervisor escalation does not create a duplicate inbox row. When a remote Supervisor proposes an answer, origin acceptance is authoritative; a simultaneous local answer must win or lose by that transaction, not by two unrelated process-local races. Propagate final outcome to the Supervisor store and dismiss any other panels. If origin is offline, mark the request unresolved/unavailable until synchronization; never acknowledge an answer as delivered from SSH alone. Local/remote Supervisor policy (whether to show questions still under its review) is a user decision; default show them with review status and allow the user to answer directly.

Pending child questions are visible even before their parent escalates them. Preserve the parent's right to answer; present the source (host, main session, agent, parent) and status to the user. The current child tool sends human-readable request text to the parent, not an independently addressable UI record, so extending that wrapper and all resolution routes is required. Expose unresolved child records through the same host API, not through `get_agents` or transcript parsing. If a parent re-asks a child question, treat it as its own request unless it provides an explicit linked request ID; add a `relatedRequestId` link if existing parent escalation paths can identify the exact request, never deduplicate by question text.

Recovery: pending nonblocking requests must remain listable through desktop/SSH restart and can deliver a persisted answer after the original runtime is resumed; blocking continuations cannot be restored merely by deserializing a promise after worker death. Mark such requests `interrupted`/not answerable as blocking unless Pi implements a resumable tool continuation; retain the request and permit an explicit follow-up on resume later. Do not claim that durable pending rows make the original blocked model turn resumable. On normal stop cancel pending requests tied to stopped blocking/child runtimes; distinguish an offline host (unknown, cache stale) from a stopped session. The scope and semantics of nonblocking requests from stopped child runtimes warrant an explicit decision; the first slice can mark them interrupted rather than route a misleading answer to a nonexistent child. The key acceptance requirement is that all **live** participating main and child requests, including queued ones, can be listed and answered while the user has no client connected to that session. Existing runtimes must load the instrumented tool code to participate; a daemon alone cannot recover old in-memory pending panels. Retain access to pre-upgrade Supervisor questions via their existing question-center interface; do not claim a complete inbox until all participating runtimes use the new tool path.

## 4. Minimal API contract and Desktop slice

One JSON object per line; the command and response IDs below are connection scoped. The daemon translates the inner RPC command ID to a worker-unique ID and maps the response back to its requesting connection. RPC event order is scoped to a worker runtime generation. These are proposed v1 names/types, not modifications of existing command shapes.

### Commands

| Request (JSON shape; `id` required except where inside existing RPC) | Successful `data` |
|---|---|
| `{id,type:"hello",version:1}` | `{version:1,hostId,serverInstanceId,features:["sessions","rpc","questions"]}`; unsupported versions return explicit error. |
| `{id,type:"list_sessions",includeEnded:true}` | `{sessions:SessionSummary[],revision}`; outer command does not use RPC resume-picker semantics. |
| `{id,type:"start_session",cwd:"/path",resumeSessionId?:string,name?:string}` | `{session:SessionSummary}`; new or resume, mutually exclusive with an existing live writer. Remote cwd is on target host. |
| `{id,type:"stop_session",sessionId,runtimeInstanceId}` | `{session:SessionSummary}` after graceful worker shutdown, or a clear error; this is not aborting a turn. Use owned process handle, never bare list PID. Externally owned sessions return `not_managed` until a supported lifecycle adapter is present. |
| `{id,type:"attach_session",sessionId,mode:"observe"\|"control"}` | `{session:SessionSummary,runtimeInstanceId,firstSequence,mode}`; subscribes to live events. One connection can hold control; request returns `controller_busy` if another holds it. Ended and legacy terminal-only sessions return respectively `not_running`/`not_attachable`. |
| `{id,type:"detach_session",sessionId,runtimeInstanceId}` | `{detached:true}`; unsubscribe only. |
| `{id,type:"session_rpc",sessionId,runtimeInstanceId,command:{type:"get_state",id:"rpc-request-id"}}` | `{response:RpcResponse}` preserving the inner RPC command/response contract. Requires attachment; require control mode for mutations, prompt and generic extension UI responses. Observers can request read-only state. |
| `{id,type:"list_questions"}` | `{questions:QuestionSummary[],revision}` for open local-origin requests (including questions under parent/Supervisor review). |
| `{id,type:"answer_question",questionId,answers:{"exact question text":"answer"}}` | `{question:QuestionSummary,delivery:"accepted"\|"delivered"}`; `already_resolved`, `stale_runtime`, `invalid_answer`, or `not_found` otherwise. Stable question ID makes answer retry safe: return recorded outcome on a matching retry; never submit it as a new answer. |

Generic response `{type:"response",id,command,success:true,data}` or `{type:"response",id,command,success:false,error:{code,message}}`. As with current RPC, command acceptance and action completion are not necessarily the same state. Do not forward `new_session`, `switch_session`, `fork` or `clone` blindly if they replace the current persisted identity or create a competing writer: treat start/resume as outer commands, reject identity-changing inner commands in v1 until mapped safely. Continue allowing existing read-only list/tree/agent APIs and same-session changes. The existing question-center `answerAgentQuestion` can continue to answer historic or revised Supervisor questions separately; the pending inbox does not revise a settled answer.

`SessionSummary`: `{sessionId,name,cwd,status,checkStatus,eligibleToReceive,agentGeneration,lastActiveAt,owner:"server"|"external",attachment:"rpc"|"terminal"|"none",runtimeInstanceId?:string,sessionPath?:string,agents?:[{id,parentId:string|null,displayName,agentType,lifecycle,activity}]}`. `agents` lists only the session's active sub-agents and is omitted when there are none; it changes through `session_updated`. Use actual directory health/status values, not invented meanings for them. The runtime instance prevents a stale connection from controlling a newly resumed process.

`QuestionSummary`: `{questionId,sessionId,originSessionId,agentId:null|string,parentAgentId?:string,toolCallId,blocking,questions:AskQuestionsToolInput["questions"],createdAt,state:"pending"|"answered"|"cancelled"|"interrupted",review:"none"|"parent"|"supervisor"|"escalated",answerable:boolean,answeredBy?:"user"|"parent"|"supervisor",delivery?:"accepted"|"delivered",relatedRequestId?:string}`; host ID comes from the connection. Reuse current question schema and exact-question-text answer mapping; no rendering of private tool metadata in the inbox. Validate questions/answers at origin. Terminal question changes can be included as events even if no longer in the pending list.

### Events

| Event | Meaning |
|---|---|
| `{type:"session_updated",revision,session:SessionSummary}` | Host inventory update (including ended state); sent independently of per-session attachment. |
| `{type:"session_removed",revision,sessionId}` | Session no longer in this host's visible directory (e.g. archive). Not a worker stop. |
| `{type:"session_event",sessionId,runtimeInstanceId,sequence,event:RpcEvent\|RpcExtensionUIRequest\|RpcExtensionUIDismiss}` | Attached-session RPC event, unchanged within envelope. Events are scoped to a generation; don't mix with another worker. |
| `{type:"question_updated",revision,question:QuestionSummary}` | Created, changed/reviewed, resolved, interrupted, cancelled or delivery changed. Remove from pending UI on terminal state. |
| `{type:"resync_required",scope:"sessions"\|"questions"\|"session",sessionId?:string}` | Snapshot/event gap or new runtime generation. Re-list or reattach and refresh. |

`list_sessions` and `list_questions` act as snapshot + subscription on the same connection (or registration at hello), with revision cursor for each collection. Subscribe before returning snapshot, buffer newer changes until snapshot is sent. A worker attach must synchronize initial state (`get_state`, `get_messages`, `get_agents`, relevant footer/status and outstanding extension dialogs) and buffer newer events until the initial state has been taken. Use worker sequence watermarks to drop events represented in the snapshot; add a worker snapshot/barrier if required so ongoing streaming text is neither duplicated nor omitted. Keep pending non-question extension UI dialogs until their response/dismiss; a generic RPC dialog is not an inbox question. Non-question interactive requests may require immediate client attention; the daemon never fabricates UI answers. `ask_questions` answers from the structured inbox and existing dialog responses both use the same origin resolution path. On reconnect, rebuild from snapshots, not an unbounded event journal.

Desktop consumes `get_messages` and `get_agents` from the attach snapshot before applying buffered events. If the agent list is missing or invalid, desktop requests it separately. Desktop still requests `get_state`: Pi Rust collects it before the history watermark, so state changes between those two reads may be excluded from the buffered events.

### Desktop behavior and acceptance

1. Replace `Pi::spawn` responsibility with `HostConnection` handles; one local socket or SSH connector per configured machine. Closing these handles closes only transport. Maintain host online/offline/unknown status.
2. Sidebar groups all local directories by host and cwd. Show running/ended status, name, and attachment mode. Start a new worker on the selected host or resume an ended session. Select a running managed session to subscribe; switch away to detach. Stop the selected owned worker with correct identity, after user intent. Terminal-only rows explain or invoke their existing remote terminal attach mechanism; no misleading RPC attach button on them.
3. Global pending-question view merges `list_questions` and `question_updated` from all reachable hosts keyed by `(hostId,questionId)`. Show machine, session, agent, waiting/review state and last known status when the host is offline. Clicking opens the existing form with choice/free-text/multi-select support; the result is sent to the originating host independently of current session attachment. Optional jump-to-session uses that session's ID and capability. Never discard offline cached questions as answered.
4. Integration proof before release: start sessions on two remote hosts and local, attach and detach while a turn runs, reconnect and observe current transcript/state without another model runtime, explicitly stop/resume one; include a laptop disconnect, slow observer, stale generation, simultaneous starts and competing answers. Exercise actual main blocking/nonblocking, queued behind an earlier panel, local TUI/remote-agent-hosted main, child blocking/nonblocking and nested child, Supervisor escalation/answer, remote relay outage, origin abort/exit, and a Desktop restart. Prove one accepted answer reaches its correct tool result or mailbox, no duplicates or missing live requests, and no accidental worker termination from client disconnect. Test permission failure and version mismatch without leaking worker data.

## 5. Risks and user decisions

| Risk / decision | Recommendation |
|---|---|
| TUI scope: must a live, externally hosted TUI become native GPUI-attachable immediately? | Preserve remote-agent terminal attachment, list all sessions/questions, and make new structured sessions server-owned in the first slice. Full existing-live-TUI GPUI attachment requires a runtime RPC side channel and UI arbitration or deliberate handover. If mandatory, it is not a minimal RPC-worker implementation. |
| Child and Supervisor authority | Make all outstanding child and main questions visible; the origin enforces first accepted resolution across user, parent and Supervisor. Decide whether still-under-review questions are immediately user-answerable (recommended yes), and whether stopped child requests should be retained for follow-up (recommended interrupted, not delivered). |
| Daemon and host restart | First release guarantees survival of client detachment, not a daemon/process/host crash or live model turn recovery. Use manual resume; do not assume automatic replay is safe. Decide whether surviving service upgrades is a release requirement. |
| Concurrent clients and transcript ownership | Allow multiple read attachment streams and globally arbitrate question answers. Start with only one active session-control client per managed worker (others observe; another client acquires control after the first releases it by detach/disconnect); avoid concurrent destructive session mutations. A question answer does not require that controller role. Ensure runtime registration and ownership reservation prevent both legacy and server clients opening a transcript for writing. |
| Host discovery and security | Use explicitly configured SSH destinations and existing SSH trust initially. Do not depend on relay membership to identify machines. User must decide whether the service should linger when logged out on every machine, particularly travel laptop. No deployment/config changes have been performed. |

**Bottom line:** the first essential implementation is not a new agent or message broker. It is durable host ownership of existing RPC workers, plus an authoritative question lifecycle at the existing main/child tool boundary. The current control DB and question/Supervisor code are strong foundations; the relay is already useful for cross-host answer routing, while SSH connections give Desktop simple independent live access to each machine.

## 6. User decisions (2026-11-26)

- Live TUI sessions (remote-agent hosted): migrate them later, when switching to pi-desktop. Slice one lists them per machine only if that is easy (read-only, from the session directory); no attach.
- Questions inbox: only questions escalated to the user (the Supervisor question center's escalated requests, and main-session questions that reach the user directly). Questions still under Supervisor or parent review are not shown.
- Service lifetime: systemd linger on aso and agent-server; on travel-laptop pi server runs only while the user is logged in.
- Machines: aso, agent-server, travel-laptop, reached by a local socket or `ssh <host> pi server --stdio`.
- Relay replacement (slice two, after slice one works): keep `host-relay-store` and its hello/ack/mailbox/channel frame model; move the transport into `pi server` (each daemon holds one outbound `ssh <peer> pi server --stdio` link and pushes its queue over it); then delete `pi relay serve`/`connect`, the resident autostart and the `relay` settings block, which the machines list replaces. Cutover is coordinated with the rollout owner.

## 7. Hub topology (user decision 2026-11-26, replaces direct per-machine connections)

agent-server is the hub. pi-desktop opens one connection, to the hub only; the hub reaches every other machine.

- Setting `server.hub` (pi settings) names the hub machine, an SSH destination (`agent-server`). On the hub it equals the local host; elsewhere the local `pi server` keeps one outbound link: `ssh -T <hub> pi server --link`, reconnecting with backoff. Spokes dial out, so the laptop works behind NAT and while it roams.
- The link starts with `{type:"link_hello",version:1,hostId,serverInstanceId}`; the hub registers the spoke under `hostId` (a second link with the same hostId replaces the first only when the first is dead; otherwise it is refused).
- Client frames take an optional `hostId` (absent = the hub itself). The hub forwards a frame for a spoke over its link with an id remapped per link, and tags every response and event from the spoke with `hostId`. All section 4 commands and events work this way unchanged.
- New hub command `list_machines` → `{machines:[{hostId,status:"online"|"offline",lastSeenAt,serverInstanceId?}]}`; event `machine_updated`. The hub lists itself first. A spoke that is offline keeps its last session/question snapshot on the hub, marked stale.
- `list_sessions` / `list_questions` with no hostId on the hub return every machine's entries, each with `hostId`; the hub keeps them current from the spokes' events.
- pi-desktop config: the hub's name only (default `agent-server`); it runs `ssh -T <hub> pi server --stdio`, or the local socket when it runs on the hub. The machines file is removed.
- When the hub is down, pi-desktop shows that one error; nothing else is reachable (accepted trade-off).
- Slice two (relay replacement) carries mailbox/channel frames over the same spoke links.

## 8. Rollout state and later decisions (verified: 2026-11-27)

- Deployed: pi `85e93e3f8` on aso and agent-server (osso); travel-laptop runs the same revision built with `bun build --target=bun-linux-x64-baseline` on aso, because the aso build reuses Arch's bun and needs glibc 2.44 (the laptop has 2.43). `server.hub=agent-server` on all three; `pi-server` user service on all three, linger only on aso and agent-server. The hub lists all three machines online.
- Session list: ended sessions only when `pi -r` offers them (indexed, not archived, not a sub-agent, with messages), plus every running session; entries carry `firstMessage`; the unnamed configured Supervisor session is named `Supervisor`. `delete_session` deletes an ended session as `pi -r` does.
- Terminal (TUI) sessions (user decision 2026-11-27, supersedes the slice-one "no attach" in §6): an ended one is resumed under the server when opened; a running one opens in a terminal with `remote-agent --host <machine> attach <name>` (name from `remote-agent list`). No pi change. aso sessions cannot open this way from aso itself: aso has no SSH access to itself, and the user declined to add it.
