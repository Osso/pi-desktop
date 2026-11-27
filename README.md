# pi-desktop

Native desktop client for our pi fork, built on [gpui-kit](https://crates.io/crates/gpui-kit). It connects to the `pi server` hub, which reaches every machine, and replaces the TUI chat loop. Sessions run in the servers' workers: closing pi-desktop or losing the connection does not stop them. The protocol is sections 4 and 7 of [docs/pi-server-design.md](docs/pi-server-design.md).

## Run

```sh
cargo run --release                                   # every machine behind the hub, no session open
cargo run --release -- --session aso:<session-id>     # open that session once the hub lists it on aso
cargo run --release --no-default-features             # upstream GPUI instead of GPUI Fast
```

## Hub

pi-desktop opens one connection, to the hub (docs/pi-server-design.md section 7); the hub reaches every other machine.

- `$XDG_CONFIG_HOME/pi-desktop/hub` (default `~/.config/pi-desktop/hub`) holds the hub's name, an SSH destination; `#` starts a comment. Without the file the hub is `agent-server`.
- On the hub itself (its name is this computer's hostname) pi-desktop runs `pi server --stdio`; elsewhere `ssh -T -o BatchMode=yes -o ConnectTimeout=10 <hub> ~/.local/bin/pi server --stdio` (the install path, because `~/.local/bin` is not on a non-interactive SSH `PATH`). SSH must work without a prompt. `PI_DESKTOP_PI=pi-dev` runs another pi executable on the hub itself.
- The machines are the hub's `list_machines` and `machine_updated`, the hub first (with a server-cog icon). Each shows Online, Offline (hover: not linked to the hub, and when it was last seen) or Unknown. An offline machine keeps its last known sessions and questions.
- Every command for a session or question carries the machine's `hostId`; responses come back by their id, events by their `hostId` tag (none: the hub's own).
- When the hub is unreachable, nothing else is: the header shows "Hub unreachable" and the machines list shows the reason once, with a countdown to the next attempt (2 s, doubling to 60 s, with jitter). Every machine keeps its last known sessions and questions; the open session reopens when the hub and its machine are back.

## Frame benchmark

`PI_DESKTOP_BENCH=scroll` (wheel up then down, 40 px per frame) or `PI_DESKTOP_BENCH=stream` (grow one markdown message per frame) measures inside the real window and prints one `PI_DESKTOP_BENCH {json}` line to stderr, then quits. `PI_DESKTOP_BENCH_FRAMES` sets the frame count (default 600). Use a long session, e.g. `-- --session <path>`.

The working directory is the project a new session starts in when you type with no session open (on this computer's machine).

## Keys

- Enter sends; Shift+Enter adds a line.
- While a turn runs, Enter steers it (sent as `prompt` with `streamingBehavior: "steer"`, so pi decides); Esc or Stop aborts it.
- Alt+Enter queues a follow-up, delivered when the agent finishes; pending steering and follow-ups show above the composer. Alt+Up moves them back into the composer.
- Look: T3 Code's dark theme (`assets/theme.json`, `src/theme.rs` tokens), DM Sans (bundled, `assets/fonts`, OFL) and Liberation Mono, Lucide icons (`src/assets.rs` embeds the ones beyond gpui-kit's defaults), syntax-highlighted code blocks.
- Transcript (T3 Code's `MessagesTimeline`): a centered 768 px column; user messages (markdown) are right-aligned bubbles. Consecutive thinking and tool calls form one work log card ("Work log (n)"; the last 6 entries, "Show n more" for the rest). Each entry is one line: icon, past-tense heading, preview (command, path and line range, question, agent) and facts (line count, +/− lines, exit code, elapsed time). A click on the line expands what the TUI shows: bash command, output (the tail while running), exit code, elapsed time and truncation; read path, range and content; edit diff (`details.diff`, else from the arguments); write path and content; ask_questions questions and answers; spawn_agent type, context, prompt and result; other tools their full input (code or JSON arguments). Expanded entries show up to 400 lines.
- Header: session or agent title, machine and project badges, and the diff panel toggle (Ctrl+D, as T3 Code's `diff.toggle`). The diff panel on the right lists every file the session edited or wrote, with all its edits as a stacked or split diff; the chips at the top filter by file.
- Sidebar (T3 Code's): Search sessions (the session picker over all machines), the questions inbox, then each machine (hub first) with its status and its running sessions, always open, newest started first; rows keep their place while sessions work, and the open session shows its agents under it. The first nine running sessions are numbered: Ctrl+1 … Ctrl+9 open them, Ctrl+PageDown / Ctrl+PageUp step to the next / previous one. Ctrl+L lists and searches every session on every machine (ended ones too); Ctrl+N starts a new session next to the open one; Ctrl+M (or the model button) opens the model picker, and with no session open it first starts one here; Ctrl+I opens the next inbox question. With no session open, or an inbox question shown, there is no prompt box. Questions answer from the keyboard too: Up/Down highlight an option, Enter picks it (the answers go once each question has one), Esc closes. A green dot marks a session whose server worker runs; the open session shows its status label and its agents nested under it. Clicking a running session attaches to it (another client controlling it makes it read-only); clicking an ended one resumes it under the server, then attaches. Switching away detaches; the worker keeps running. The list holds the sessions `pi -r` offers on that machine plus every running one; an unnamed session shows its first message. A running terminal (TUI) session is listed muted with "terminal"; clicking it opens `remote-agent --host <machine> attach <name>` in `$TERMINAL -e` (default `wezterm start --`), found by `remote-agent list`, so it needs remote-agent to host it and SSH to that machine; an ended one opens like any ended session. The pen on a machine starts a new session in a picked or typed directory; the stop icon on the open session ends its worker (resume it later by clicking it). The transcript shows the Supervisor's status lines as `[Supervisor] …` (one line per review, updated in place), as the TUI does; this needs pi 5cac63d1b (`get_entries` `customType`). `/delete` (after its confirm dialog) and `/archive` in the composer end the open session's worker and close the session. When a worker ended while its machine was away (for example a `pi-server` restart), the session shows that it stopped and resumes on a click. Delete an ended session by opening it (Ctrl+L) and typing `/delete`. Settings at the bottom. Ctrl+B or the header button hides or shows the sidebar; windows narrower than 900 px hide it unless opened, with separate wide and narrow choices.
- Questions inbox: open `ask_questions` requests addressed to you (asked directly, or escalated by the Supervisor) from every machine behind the hub (one row per machine and question id), oldest first, with machine, session and status (Waiting, Escalated, Sending, Machine offline, Unavailable). Questions a parent agent or the Supervisor still reviews are not shown. If the Supervisor's question-store host is offline, the inbox reports that escalated questions are unavailable and keeps cached escalated requests marked unavailable. A `list_questions` error appears above the inbox, not in the session transcript. Clicking an available request opens the questions form; Answer sends it to that machine without opening the session; Close leaves it open.
- Text: 24 px base (DM Sans; mono 22 px); the window's rem size follows the text size, and text, row heights, icons, spacing and panel widths are rem-based, so Ctrl+= / Ctrl+- zoom them 1 px per step (12–36 px) and Ctrl+0 resets. The size is saved per computer in `~/.config/pi-desktop/text-size` (a number of px) and applied at start.
- Settings (sidebar or `/settings`): thinking level, steering and follow-up delivery, automatic compaction and retry, plus bundled GPUI themes. The selected theme lasts only for this app run. The RPC `get_state` response does not report the current auto-retry value, so the initial On/Off state is unknown until you change it.
- Composer (T3 Code's): model (click: model picker), thinking level menu, the Enter mode while a turn runs (Steer or Queue), context usage, and a round Send/Stop button; "Working for Ns" shows above it while a turn runs; pi's `working_status` message (for example a Supervisor wait) replaces "Working".
- `/new` starts a new session next to the open one (same machine and directory), or on this computer when none is open. `/fork`, `/clone` and `/import` would replace the session's identity, which `pi server` rejects; they show a notice until the server maps them.
- `/tree` shows the session tree (the TUI's default filter, with branch gutters) and moves to the picked entry, optionally summarizing the abandoned branch (Esc stops the summary); a picked user message returns to the composer. Branch and compaction summaries show in the transcript.
- Ctrl+V with an image on the clipboard saves it to a temp file and shows it as an attachment chip above the text (× removes it); sending puts the paths in the message, as the TUI does. A session on another machine cannot read those files, so its prompts carry the images as RPC image content instead (steering a child agent there still sends paths). The files are removed when the app quits.
- Typing `/` lists matching slash commands from extensions, prompt templates, skills, and pi's built-ins; Enter on a partial name completes it. Commands supplied by extensions, templates, and skills run through RPC `prompt`.
- Ctrl+M or `/model` opens the model picker; `/model <query>` filters it. Ctrl+P cycles models; Shift+Tab cycles thinking levels; Ctrl+O expands or collapses tool output; Ctrl+T expands or collapses thinking blocks; Ctrl+G opens `$VISUAL` or `$EDITOR` on the composer text. `/resume <query>` filters this project's sessions, and `/resume all <query>` filters all projects.
- `@<query>` shows fuzzy file matches under the working directory and excludes gitignored files, for sessions on this computer only. Enter completes the best match.
- `/resume` lists this project's sessions on the open session's machine (Tab: all machines; `/resume all` starts there), type to filter, Enter opens (resuming an ended session).
- Alt+1–9 shows an agent slot (the active agent pinned to that slot, else the Nth active agent), Alt+0 the main session, as in the TUI. Clicking an agent in the sidebar does the same. With an agent shown, Enter or Steer steers that agent.
- Extension dialogs (tool approval, `/approvals`, `/sandbox`, extension `select`/`confirm`/`input`/`editor`) open a panel above the composer: ↑/↓ or 1–9 pick an option, Enter answers, Esc cancels, y/n answer a confirmation, Ctrl+Enter submits an editor.
- `ask_questions` opens a panel above the composer: pick options or type in the text field, Enter or Answer sends, Cancel cancels. It closes by itself when pi withdraws the questions (abort, Supervisor answer).

## Status

Milestone 1: transcript (user, streamed markdown, thinking, tool calls with output tail), prompt, steer, abort, history load via `get_messages`.
Milestone 2 and TUI gaps, need the pi fork's RPC additions (`clear_queue` for Alt+Up, `navigate_tree` for `/tree`):
- `ask_questions` panel (`questions` extension UI method, `extension_ui_dismiss`).
- Agents sidebar: list and lifecycle from `get_agents`/`agent_updated`, a child agent's transcript from `get_agent_messages` (updates are applied, and the shown agent reloaded, at most every 3 s), steering with `steer_agent`. Without a Supervisor (`--no-supervisor`) the sidebar stays hidden and a notice explains why.
- Extension dialogs, which carry tool approval and the RPC `/approvals` and `/sandbox` selectors.
- Status bar as in the TUI footer: cwd (git branch), reply speed (tok/s of the latest reply), cost and context usage, running agents, extension status lines (goal, mission, bwrap, multi-agent; statuses set before pi-desktop attached come from `get_state` `extensionStatuses`, pi acc37d689). The `(provider) model` and thinking level show in the composer; `/effort` changes update it at once (`thinking_level_changed`). `/goal`, `/loop`, `/approvals`, `/sandbox` and other slash commands run through `prompt`; their output arrives as notices and status lines.

Client-side built-ins currently handled: `/model`, `/resume`, `/new`, `/tree`, `/compact`, `/export`, `/copy`, `/session`, `/name`, `/agents`, `/settings`, and `/quit` (`/fork`, `/clone`, `/import`: a notice, see above). `/settings` covers steering/follow-up mode, automatic compaction, auto-retry, and thinking level.

`/scoped-models [models…]`, `/share` (URL copied), `/cd <dir>`, `/unname`, `/tools`, `/extensions`, `/changelog`, `/trust [yes|no]`, `/continue` and `/reload` use the pi RPC commands of the same purpose (pi fork with `get_tools` etc.); `/hotkeys` lists pi-desktop's shortcuts. `/login` and `/logout` are interactive sign-ins: run them in the `pi` TUI. `/agents` directs users to the sidebar agent list. Reverse model cycling (Shift+Ctrl+P) is not mapped.

Not yet: `/tree` compaction-summary editing.

## Tests

`cargo test` includes round trips through `tests/fixtures/fake_pi_server.py`, a fake `pi server` hub with two spokes that speaks the section 4 and 7 protocol (in-memory sessions and questions per machine, an echo instead of a model, and a fake-only `fake_link` command that takes a spoke offline): routing by `hostId`, a spoke going offline and back, the merged inbox. It also serves visual checks: on a computer named like the hub file's name, `PI_DESKTOP_PI=tests/fixtures/fake_pi_server.py` runs it as the hub (default state: hub agent-server, spokes aso and travel-laptop, the laptop offline).
