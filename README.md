# pi-desktop

Native desktop client for our pi fork, built on [gpui-kit](https://crates.io/crates/gpui-kit). It runs `pi --mode rpc` as a child process and replaces the TUI chat loop.

## Run

```sh
cargo run --release -- [pi args]      # e.g. --continue, --session <id>, --no-session
cargo run --release --features fast   # GPUI Fast instead of upstream GPUI
```

`pi` must be on `PATH`. The working directory is the project pi works in.

## Keys

- Enter sends; Shift+Enter adds a line.
- While a turn runs, Enter steers it; Esc or Stop aborts it.

## Status

Milestone 1: transcript (user, streamed markdown, thinking, tool calls with output tail), prompt, steer, abort, history load via `get_messages`.
Extension dialogs (`select`, `confirm`, `input`, `editor`) are cancelled and shown as an error row.
Not yet: agent switcher, child transcripts, ask_questions, approval/sandbox selectors, goals, loop, Supervisor.
