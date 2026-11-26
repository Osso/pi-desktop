# pi-desktop

Native desktop client for our pi fork, built on [gpui-kit](https://crates.io/crates/gpui-kit). It runs `pi --mode rpc` as a child process and replaces the TUI chat loop.

## Run

```sh
cargo run --release -- [pi args]      # e.g. --continue, --session <id>, --no-session
cargo run --release --no-default-features   # upstream GPUI instead of GPUI Fast
```

## Frame benchmark

`PI_DESKTOP_BENCH=scroll` (wheel up then down, 40 px per frame) or `PI_DESKTOP_BENCH=stream` (grow one markdown message per frame) measures inside the real window and prints one `PI_DESKTOP_BENCH {json}` line to stderr, then quits. `PI_DESKTOP_BENCH_FRAMES` sets the frame count (default 600). Use a long session, e.g. `-- --session <path>`.

`pi` must be on `PATH`; `PI_DESKTOP_PI=pi-dev` runs another pi executable. The working directory is the project pi works in.

## Keys

- Enter sends; Shift+Enter adds a line.
- While a turn runs, Enter steers it (sent as `prompt` with `streamingBehavior: "steer"`, so pi decides); Esc or Stop aborts it.
- Alt+Enter queues a follow-up, delivered when the agent finishes; pending steering and follow-ups show above the composer. Alt+Up moves them back into the composer.
- Look: T3 Code's dark theme (`assets/theme.json`, `src/theme.rs` tokens), DM Sans (bundled, `assets/fonts`, OFL) and Liberation Mono, Lucide icons (`src/assets.rs` embeds the ones beyond gpui-kit's defaults), syntax-highlighted code blocks.
- Transcript (T3 Code's `MessagesTimeline`): a centered 768 px column; user messages (markdown) are right-aligned bubbles. Consecutive thinking and tool calls form one work log card ("Work log (n)"; the last 6 entries, "Show n more" for the rest). Each entry is one line: icon, past-tense heading, preview (command, path and line range, question, agent) and facts (line count, +/− lines, exit code, elapsed time). A click on the line expands what the TUI shows: bash command, output (the tail while running), exit code, elapsed time and truncation; read path, range and content; edit diff (`details.diff`, else from the arguments); write path and content; ask_questions questions and answers; spawn_agent type, context, prompt and result; other tools their full input (code or JSON arguments). Expanded entries show up to 400 lines.
- Header: session or agent title, project badge, and the diff panel toggle (Ctrl+D, as T3 Code's `diff.toggle`). The diff panel on the right lists every file the session edited or wrote, with all its edits as a stacked or split diff; the chips at the top filter by file.
- Sidebar (T3 Code's): sessions grouped by project (working directory, current project first and open), up to 6 threads per project then "Show more", a status label on the running thread and on agents (nested under the main session), Search sessions (the `/resume` picker over all projects), + for a new thread in the current project, and Settings. Ctrl+B or the header button hides or shows it; windows narrower than 900 px hide it unless opened, with separate wide and narrow choices.
- Text: 16 px base (DM Sans; mono 14 px); all text sizes are rem-based, so Ctrl+= / Ctrl+- zoom them 1 px per step (12–24 px) and Ctrl+0 resets. The zoom is not saved.
- Settings (sidebar or `/settings`): thinking level, steering and follow-up delivery, automatic compaction and retry, plus bundled GPUI themes. The selected theme lasts only for this app run. The RPC `get_state` response does not report the current auto-retry value, so the initial On/Off state is unknown until you change it.
- Composer (T3 Code's): model (click: model picker), thinking level menu, the Enter mode while a turn runs (Steer or Queue), context usage, and a round Send/Stop button; "Working for Ns" shows above it while a turn runs; pi's `working_status` message (for example a Supervisor wait) replaces "Working".
- `/fork` picks an earlier user message, forks the session there and puts that message in the composer.
- `/tree` shows the session tree (the TUI's default filter, with branch gutters) and moves to the picked entry, optionally summarizing the abandoned branch (Esc stops the summary); a picked user message returns to the composer. Branch and compaction summaries show in the transcript.
- Ctrl+V with an image on the clipboard saves it to a temp file and shows it as an attachment chip above the text (× removes it); sending puts the paths in the message, as the TUI does. The files are removed when the app quits.
- Typing `/` lists matching slash commands from extensions, prompt templates, skills, and pi's built-ins; Enter on a partial name completes it. Commands supplied by extensions, templates, and skills run through RPC `prompt`.
- Ctrl+L or `/model` opens the model picker; `/model <query>` filters it. Ctrl+P cycles models; Shift+Tab cycles thinking levels; Ctrl+O expands or collapses tool output; Ctrl+T expands or collapses thinking blocks; Ctrl+G opens `$VISUAL` or `$EDITOR` on the composer text. `/resume <query>` filters this project's sessions, and `/resume all <query>` filters all projects.
- `@<query>` shows fuzzy file matches under the working directory and excludes gitignored files. Enter completes the best match.
- `/resume` lists this project's sessions (Tab: all projects; `/resume all` starts there), type to filter, Enter switches; `/new` starts a new session.
- Alt+1–9 shows an agent slot (the active agent pinned to that slot, else the Nth active agent), Alt+0 the main session, as in the TUI. Clicking an agent in the sidebar does the same. With an agent shown, Enter or Steer steers that agent.
- Extension dialogs (tool approval, `/approvals`, `/sandbox`, extension `select`/`confirm`/`input`/`editor`) open a panel above the composer: ↑/↓ or 1–9 pick an option, Enter answers, Esc cancels, y/n answer a confirmation, Ctrl+Enter submits an editor.
- `ask_questions` opens a panel above the composer: pick options or type in the text field, Enter or Answer sends, Cancel cancels. It closes by itself when pi withdraws the questions (abort, Supervisor answer).

## Status

Milestone 1: transcript (user, streamed markdown, thinking, tool calls with output tail), prompt, steer, abort, history load via `get_messages`.
Milestone 2 and TUI gaps, need the pi fork's RPC additions (`list_sessions` for `/resume`, `clear_queue` for Alt+Up, `navigate_tree` for `/tree`):
- `ask_questions` panel (`questions` extension UI method, `extension_ui_dismiss`).
- Agents sidebar: list and lifecycle from `get_agents`/`agent_updated`, a child agent's transcript from `get_agent_messages` (reloaded on each update of that agent), steering with `steer_agent`. Without a Supervisor (`--no-supervisor`) the sidebar stays hidden and a notice explains why.
- Extension dialogs, which carry tool approval and the RPC `/approvals` and `/sandbox` selectors.
- Status bar as in the TUI footer: cwd (git branch), cost and context usage, running agents, extension status lines (goal, mission, bwrap, multi-agent). The model and thinking level show in the composer. `/goal`, `/loop`, `/approvals`, `/sandbox` and other slash commands run through `prompt`; their output arrives as notices and status lines.

Client-side built-ins currently handled: `/model`, `/resume`, `/new`, `/fork`, `/tree`, `/clone`, `/compact`, `/export`, `/copy`, `/session`, `/name`, `/agents`, `/settings`, and `/quit`. `/settings` covers steering/follow-up mode, automatic compaction, auto-retry, and thinking level.

`/scoped-models [models…]`, `/import <file>`, `/share` (URL copied), `/cd <dir>`, `/unname`, `/tools`, `/extensions`, `/changelog`, `/trust [yes|no]`, `/continue` and `/reload` use the pi RPC commands of the same purpose (pi fork with `get_tools` etc.); `/hotkeys` lists pi-desktop's shortcuts. `/login` and `/logout` are interactive sign-ins: run them in the `pi` TUI. `/agents` directs users to the sidebar agent list. Reverse model cycling (Shift+Ctrl+P) is not mapped.

Not yet: `/tree` compaction-summary editing.
