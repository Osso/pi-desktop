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
- While a turn runs, Enter steers it; Esc or Stop aborts it.
- `ask_questions` opens a panel above the composer: pick options or type in the text field, Enter or Answer sends, Cancel cancels. It closes by itself when pi withdraws the questions (abort, Supervisor answer).

## Status

Milestone 1: transcript (user, streamed markdown, thinking, tool calls with output tail), prompt, steer, abort, history load via `get_messages`.
Milestone 2 (in progress): `ask_questions` over RPC (needs the pi fork with the `questions` extension UI method).
Extension dialogs (`select`, `confirm`, `input`, `editor`) are cancelled and shown as an error row.
Not yet: agent switcher, child transcripts, approval/sandbox selectors, goals, loop, Supervisor.
