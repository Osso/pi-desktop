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
- Dark theme (`assets/theme.json`: One Dark palette, Inter, JetBrains Mono), Lucide icons, and syntax-highlighted code blocks.
- Layout: the transcript and composer share a centered 760 px column. User messages are cards, thinking is collapsed to its first line, and tool calls are cards (icon, arguments, line count, status) whose output expands on click. The header shows the session or agent title, and the composer shows the model (click: model picker) and the Send/Stop button.
- The left sidebar lists this project's sessions (click to switch, + starts a new one) above the agents; Ctrl+B or the header button hides or shows it.
- `/fork` picks an earlier user message, forks the session there and puts that message in the composer.
- `/tree` shows the session tree (the TUI's default filter, with branch gutters) and moves to the picked entry, optionally summarizing the abandoned branch (Esc stops the summary); a picked user message returns to the composer. Branch and compaction summaries show in the transcript.
- Ctrl+V with an image on the clipboard saves it to a temp file and puts the path in the composer, as in the TUI; the files are removed when the app quits.
- Typing `/` lists matching slash commands (pi's extension commands, prompt templates, skills, and the built-ins `/model`, `/resume`, `/new`, `/fork`, `/tree`); Enter on a partial name completes it.
- Ctrl+L or `/model` opens the model picker; Ctrl+P cycles models; Shift+Tab cycles thinking levels. Like the TUI, these save the default model and thinking level to settings.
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

Not yet: `/tree` compaction-summary editing.
