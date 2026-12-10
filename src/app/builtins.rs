//! The pi TUI's built-in slash commands that run over RPC (`/compact`,
//! `/name`, `/copy`, `/export`, `/tools`, `/share`, `/trust`, …). `/login` and
//! `/logout` are interactive OAuth flows that only the TUI offers: they show a
//! notice instead of reaching the model as a prompt. `/import` starts a
//! separate server worker.

use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;

/// Shortcuts pi-desktop binds (`app/picker.rs`, `app/composer.rs`).
const HOTKEYS: &[(&str, &str)] = &[
    ("Enter", "Send (steer while a turn runs)"),
    ("Shift+Enter", "New line"),
    ("Alt+Enter", "Queue a follow-up"),
    ("Alt+Up", "Restore queued messages"),
    ("Escape", "Abort the turn / close a panel"),
    (
        "Escape Escape",
        "Roll back to an earlier prompt (idle, empty composer)",
    ),
    ("Up / Down", "Recall earlier prompts (empty composer)"),
    ("PageUp / PageDown", "Scroll the transcript"),
    ("Shift+Tab", "Cycle the thinking level"),
    (
        "Ctrl+P",
        "Next model (a selected child agent: pick its model)",
    ),
    (
        "Shift+Ctrl+P",
        "Previous model (a selected child agent: pick its model)",
    ),
    ("Ctrl+O", "Expand or collapse all tool output"),
    ("Ctrl+T", "Expand or collapse all thinking"),
    ("Ctrl+B", "Detach running tool to background"),
    ("Ctrl+Shift+B", "Show or hide the sidebar"),
    ("Ctrl+D", "Show or hide the diff panel"),
    ("Ctrl+G", "Edit the prompt in $EDITOR"),
    ("Ctrl+N", "New session"),
    (
        "Ctrl+M",
        "Pick the model (starts a session when none is open)",
    ),
    (
        "Ctrl+1 … Ctrl+9",
        "Open that numbered running session in the sidebar",
    ),
    ("Ctrl+0", "Open the Supervisor session"),
    ("Alt+1 … Alt+9", "Show that agent slot"),
    ("Alt+0", "Show the main session"),
    (
        "Ctrl+PageDown / Ctrl+PageUp",
        "Next / previous running session",
    ),
    ("Ctrl+I", "Next question in the inbox"),
    (
        "Ctrl+L",
        "Every session on every machine: open, rename, archive, delete",
    ),
    ("1-9, or Up/Down and Enter (questions)", "Pick an answer"),
    ("Ctrl+Enter (questions)", "Send the answers"),
    ("Ctrl+= / Ctrl+-", "Larger / smaller text"),
    ("Ctrl+,", "Show or hide the settings"),
    ("Ctrl+V", "Paste text or an image"),
    ("Tab (pickers)", "Switch session scope"),
];

/// RPC commands whose responses this module handles.
const HANDLED: &[&str] = &[
    "compact",
    "set_session_name",
    "clear_session_name",
    "get_last_assistant_text",
    "export_html",
    "get_scoped_models",
    "set_scoped_models",
    "get_tools",
    "get_extensions",
    "get_changelog",
    "share_session",
    "set_cwd",
    "get_project_trust",
    "set_project_trust",
    "continue",
    "reload",
];

/// What a typed built-in does.
#[derive(Debug, PartialEq)]
enum Builtin {
    Send(Value),
    Import(String),
    Session,
    /// `/session-id`: copy the open session's id.
    CopySessionId,
    Quit,
    /// Text shown in the transcript; `true` marks a refusal.
    Notice(String, bool),
}

fn send(command: Value) -> Option<Builtin> {
    Some(Builtin::Send(command))
}

fn usage(text: &str) -> Option<Builtin> {
    Some(Builtin::Notice(format!("Usage: {text}"), true))
}

/// `/trust yes|no` as the boolean `set_project_trust` takes.
fn trust_decision(args: &str) -> Option<bool> {
    match args {
        "yes" | "on" | "true" | "trust" => Some(true),
        "no" | "off" | "false" | "untrust" => Some(false),
        _ => None,
    }
}

/// RPC built-ins that do not take arguments.
const SIMPLE_RPC: &[(&str, &str)] = &[
    ("unname", "clear_session_name"),
    ("copy", "get_last_assistant_text"),
    ("tools", "get_tools"),
    ("extensions", "get_extensions"),
    ("changelog", "get_changelog"),
    ("share", "share_session"),
    ("continue", "continue"),
    ("reload", "reload"),
];

/// The action for a recognized TUI built-in.
fn builtin_action(name: &str, args: &str) -> Option<Builtin> {
    if let Some((_, command)) = SIMPLE_RPC.iter().find(|(alias, _)| *alias == name) {
        return send(json!({"type": command}));
    }
    match name {
        "session-id" => Some(Builtin::CopySessionId),
        "hotkeys" => Some(Builtin::Notice(hotkeys_text(), false)),
        "agents" => Some(Builtin::Notice(
            "Agents are listed in the sidebar: click one or press Alt+1–9 to show it, Alt+0 for the main session".into(),
            false,
        )),
        "session" => Some(Builtin::Session),
        "quit" => Some(Builtin::Quit),
        "login" | "logout" => Some(Builtin::Notice(
            format!(
                "/{name} runs an interactive sign-in; use `pi` in a terminal, then restart pi-desktop. Nothing was sent"
            ),
            true,
        )),
        _ => builtin_with_args(name, args),
    }
}

fn builtin_with_args(name: &str, args: &str) -> Option<Builtin> {
    match (name, args) {
        ("compact", "") => send(json!({"type": "compact"})),
        ("compact", _) => send(json!({"type": "compact", "customInstructions": args})),
        ("name", "") => usage("/name <session name>"),
        ("name", _) => send(json!({"type": "set_session_name", "name": args})),
        ("export", _) => export_action(args),
        ("scoped-models", "") => send(json!({"type": "get_scoped_models"})),
        ("scoped-models", _) => {
            let models: Vec<&str> = args
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|m| !m.is_empty())
                .collect();
            send(json!({"type": "set_scoped_models", "models": models}))
        }
        ("import", "") => usage("/import <path>"),
        ("import", _) => Some(Builtin::Import(args.to_owned())),
        ("cd", "") => usage("/cd <directory>"),
        ("cd", _) => send(json!({"type": "set_cwd", "cwd": args})),
        ("trust", "") => send(json!({"type": "get_project_trust"})),
        ("trust", _) => match trust_decision(args) {
            Some(trusted) => send(json!({"type": "set_project_trust", "trusted": trusted})),
            None => usage("/trust [yes|no]"),
        },
        _ => None,
    }
}

fn export_action(args: &str) -> Option<Builtin> {
    if args.ends_with(".jsonl") {
        return Some(Builtin::Notice(
            "pi-desktop exports HTML only (RPC export_html)".into(),
            true,
        ));
    }
    if args.is_empty() {
        return send(json!({"type": "export_html"}));
    }
    send(json!({"type": "export_html", "outputPath": args}))
}

fn hotkeys_text() -> String {
    let lines = HOTKEYS
        .iter()
        .map(|(keys, what)| format!("  {keys} — {what}"));
    std::iter::once("Keyboard shortcuts".to_owned())
        .chain(lines)
        .collect::<Vec<_>>()
        .join("\n")
}

fn model_list(data: &Value) -> String {
    let models: Vec<String> = data["models"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let id = format!(
                "{}/{}",
                m["provider"].as_str().unwrap_or("?"),
                m["id"].as_str().unwrap_or("?")
            );
            match m["thinkingLevel"].as_str() {
                Some(level) => format!("  {id}:{level}"),
                None => format!("  {id}"),
            }
        })
        .collect();
    if models.is_empty() {
        "Scoped models: none (cycling uses all models). Set with /scoped-models <provider/model> …"
            .into()
    } else {
        format!("Scoped models\n{}", models.join("\n"))
    }
}

fn tool_list(data: &Value) -> String {
    let tools: Vec<String> = data["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            let description = t["description"].as_str().unwrap_or_default();
            let line = description.lines().next().unwrap_or_default();
            let first = line.split_once(". ").map_or(line, |(sentence, _)| sentence);
            format!("  {} — {first}", t["name"].as_str().unwrap_or("?"))
        })
        .collect();
    format!("Active tools ({})\n{}", tools.len(), tools.join("\n"))
}

fn extension_list(data: &Value) -> String {
    let paths = |key: &str| -> Vec<String> {
        data[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| match e["error"].as_str() {
                Some(error) => format!("  {} — {error}", e["path"].as_str().unwrap_or("?")),
                None => format!("  {}", e["path"].as_str().unwrap_or("?")),
            })
            .collect()
    };
    let (loaded, errors) = (paths("extensions"), paths("errors"));
    let mut text = format!("Extensions ({})\n{}", loaded.len(), loaded.join("\n"));
    if !errors.is_empty() {
        text += &format!("\nFailed to load ({})\n{}", errors.len(), errors.join("\n"));
    }
    text
}

fn trust_text(data: &Value) -> String {
    let cwd = data["cwd"].as_str().unwrap_or("?");
    match data["decision"].as_bool() {
        Some(true) => format!(
            "{cwd} is trusted ({})",
            data["path"].as_str().unwrap_or("?")
        ),
        Some(false) => format!(
            "{cwd} is not trusted ({})",
            data["path"].as_str().unwrap_or("?")
        ),
        None => format!("No trust decision saved for {cwd}. Use /trust yes or /trust no"),
    }
}

impl ChatView {
    /// Handle a local slash command. Other text stays on the prompt path.
    pub(super) fn run_builtin(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some((name, args)) = crate::commands::parse_builtin(text) else {
            return false;
        };
        if self.run_picker_command(name, args, cx) {
            return true;
        }
        let Some(builtin) = builtin_action(name, args) else {
            return false;
        };
        match builtin {
            Builtin::Send(command) => {
                if command["type"] == "compact" {
                    self.notice("Compacting context…".into(), false, cx);
                }
                self.send(command, cx);
            }
            Builtin::Import(path) => {
                let imported = self.queue_import_session(&path);
                self.after_request(imported, cx);
            }
            Builtin::Session => {
                let file = self
                    .session
                    .footer
                    .session_file()
                    .unwrap_or("(no session file)");
                let place = match (&self.session.selected, self.selected_host()) {
                    (Some(selected), Some(host)) => {
                        format!("{} on {}", selected.session_id, host.host_id)
                    }
                    _ => "No session open".to_owned(),
                };
                let text = format!("Session {place}\n{file}\n{}", self.session.footer.stats());
                self.notice(text, false, cx);
            }
            Builtin::CopySessionId => match &self.session.selected {
                Some(selected) => {
                    let id = selected.session_id.clone();
                    cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
                    self.notice(format!("Session ID {id} (copied)"), false, cx);
                }
                None => self.notice("No session open".into(), true, cx),
            },
            Builtin::Quit => cx.quit(),
            Builtin::Notice(text, error) => self.notice(text, error, cx),
        }
        true
    }

    /// Reload what a working-directory change or a compaction affects:
    /// transcript, footer.
    fn reload_session_view(&mut self, cx: &mut Context<Self>) {
        self.send(json!({"type": "get_messages"}), cx);
        self.refresh_footer(cx);
    }

    /// Responses to the built-ins above; false for other events.
    pub(super) fn on_builtin_response(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        let command = event["command"].as_str().unwrap_or_default();
        if event["type"] != "response" || !HANDLED.contains(&command) {
            return false;
        }
        if event["success"] != true {
            let error = event["error"].as_str().unwrap_or("unknown error");
            self.notice(format!("{command} failed: {error}"), true, cx);
            return true;
        }
        let data = &event["data"];
        match command {
            // The reloaded transcript starts with the compaction summary.
            "compact" => self.reload_session_view(cx),
            "set_session_name" | "clear_session_name" => {
                let text = if command == "set_session_name" {
                    "Session renamed"
                } else {
                    "Session name removed"
                };
                self.notice(text.into(), false, cx);
            }
            "get_last_assistant_text" => match data["text"].as_str() {
                Some(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                    self.notice("Copied the last reply".into(), false, cx);
                }
                None => self.notice("No reply to copy yet".into(), true, cx),
            },
            "export_html" => {
                let path = data["path"].as_str().unwrap_or_default();
                self.notice(format!("Exported to {path}"), false, cx);
            }
            "get_scoped_models" | "set_scoped_models" => self.notice(model_list(data), false, cx),
            "get_tools" => self.notice(tool_list(data), false, cx),
            "get_extensions" => self.notice(extension_list(data), false, cx),
            "get_changelog" => {
                let text = data["changelog"].as_str().unwrap_or_default().to_owned();
                self.notice(text, false, cx);
            }
            "share_session" => {
                let url = data["url"].as_str().unwrap_or_default().to_owned();
                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                self.notice(format!("Shared: {url} (copied)"), false, cx);
            }
            "set_cwd" => {
                let cwd = data["cwd"].as_str().unwrap_or_default();
                self.notice(format!("Working directory: {cwd}"), false, cx);
                self.reload_session_view(cx);
            }
            "get_project_trust" | "set_project_trust" => self.notice(trust_text(data), false, cx),
            "reload" => {
                self.send(json!({"type": "get_commands"}), cx);
                self.refresh_footer(cx);
                self.notice("Reloaded pi resources and settings".into(), false, cx);
            }
            // `continue` streams its turn as ordinary events.
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Builtin, builtin_action, extension_list, model_list, tool_list, trust_text};
    use serde_json::json;

    fn parse_builtin(text: &str) -> Option<Builtin> {
        let (name, args) = crate::commands::parse_builtin(text)?;
        builtin_action(name, args)
    }

    fn sends(text: &str) -> serde_json::Value {
        match parse_builtin(text) {
            Some(Builtin::Send(command)) => command,
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn tui_builtins_map_to_rpc_commands_or_explain_themselves() {
        assert_eq!(
            sends("/compact keep the diffs"),
            json!({"type": "compact", "customInstructions": "keep the diffs"})
        );
        assert_eq!(sends("/compact"), json!({"type": "compact"}));
        assert_eq!(
            sends("/name calc fixes"),
            json!({"type": "set_session_name", "name": "calc fixes"})
        );
        assert!(matches!(
            parse_builtin("/name"),
            Some(Builtin::Notice(_, true))
        ));
        assert_eq!(
            sends("/export /tmp/s.html"),
            json!({"type": "export_html", "outputPath": "/tmp/s.html"})
        );
        assert_eq!(sends("/unname"), json!({"type": "clear_session_name"}));
        assert_eq!(sends("/tools"), json!({"type": "get_tools"}));
        assert_eq!(sends("/share"), json!({"type": "share_session"}));
        // The desktop knows the open session's id: it copies it itself.
        assert_eq!(parse_builtin("/session-id"), Some(Builtin::CopySessionId));
        assert_eq!(
            parse_builtin("/import /tmp/a file.jsonl"),
            Some(Builtin::Import("/tmp/a file.jsonl".into()))
        );
        assert_eq!(
            parse_builtin("/import"),
            Some(Builtin::Notice("Usage: /import <path>".into(), true))
        );
        assert_eq!(parse_builtin("/clone"), None);
        assert_eq!(sends("/cd ../x"), json!({"type": "set_cwd", "cwd": "../x"}));
        assert_eq!(sends("/trust"), json!({"type": "get_project_trust"}));
        assert_eq!(
            sends("/trust no"),
            json!({"type": "set_project_trust", "trusted": false})
        );
        assert!(matches!(
            parse_builtin("/trust maybe"),
            Some(Builtin::Notice(_, true))
        ));
        assert_eq!(
            sends("/scoped-models anthropic/claude-opus-5-5, openai/gpt-6:high"),
            json!({"type": "set_scoped_models", "models": ["anthropic/claude-opus-5-5", "openai/gpt-6:high"]})
        );
        assert_eq!(sends("/continue"), json!({"type": "continue"}));
        assert_eq!(sends("/reload"), json!({"type": "reload"}));
        match parse_builtin("/hotkeys") {
            Some(Builtin::Notice(text, false)) => {
                for keys in [
                    "Ctrl+D",
                    "Ctrl+P",
                    "Shift+Ctrl+P",
                    "Ctrl+O",
                    "Ctrl+T",
                    "Ctrl+0",
                    "Alt+0",
                    "Ctrl+,",
                ] {
                    assert!(text.contains(&format!("  {keys} — ")), "{keys} missing");
                }
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            parse_builtin("/login"),
            Some(Builtin::Notice(_, true))
        ));
        assert_eq!(parse_builtin("/quit"), Some(Builtin::Quit));
        // Extension commands and plain text are not built-ins.
        assert_eq!(parse_builtin("/goal fix it"), None);
        assert_eq!(parse_builtin("compact"), None);
    }

    #[gpui_kit::test]
    fn agents_points_to_the_sidebar_instead_of_prompting_the_model(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| {
            chat.links.clear();
            chat.hosts.take_outbox(0);
        });
        draw(cx, window);
        cx.simulate_input(window, "/agents");
        cx.simulate_keystrokes(window, "enter");
        chat.update(cx, |chat, _| {
            assert!(chat.hosts.take_outbox(0).is_empty());
            assert!(chat.session.main.rows().iter().any(|row| matches!(row,
                crate::transcript::Row::Notice { text, error: false } if text.starts_with("Agents are listed in the sidebar"))));
        });
    }

    /// Completion offers these as Desktop commands, so none may reach the
    /// model as a prompt. (`/quit` would end the test process.)
    #[gpui_kit::test]
    fn every_completed_builtin_is_handled_without_a_prompt(cx: &mut gpui_kit::TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        let mut submit = |text: &str| {
            let (window, chat) = open_chat(cx);
            chat.update(cx, |chat, _| {
                chat.links.clear();
                chat.hosts.take_outbox(0);
            });
            draw(cx, window);
            cx.simulate_input(window, text);
            cx.simulate_keystrokes(window, "enter");
            chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
        };
        let control = submit("Check the ledger");
        assert!(control.iter().any(|frame| {
            let command = &frame["command"];
            command["type"] == "prompt" && command["message"] == "Check the ledger"
        }));
        for &(name, _) in crate::commands::BUILTINS {
            if name == "quit" {
                continue;
            }
            let frames = submit(&format!("/{name}"));
            let prompted = frames
                .iter()
                .any(|frame| frame["command"]["type"] == "prompt");
            assert!(!prompted, "/{name} produced a prompt: {frames:?}");
        }
    }

    #[test]
    fn info_responses_render_as_readable_lists() {
        assert_eq!(
            tool_list(&json!({"tools": [
                {"name": "bash", "description": "Run a command. Output is truncated\nMore detail"},
                {"name": "read", "description": "Read a file"}
            ]})),
            "Active tools (2)\n  bash — Run a command\n  read — Read a file"
        );
        assert_eq!(
            extension_list(&json!({
                "extensions": [{"path": "/x/goal.ts"}],
                "errors": [{"path": "/x/bad.ts", "error": "SyntaxError"}]
            })),
            "Extensions (1)\n  /x/goal.ts\nFailed to load (1)\n  /x/bad.ts — SyntaxError"
        );
        assert_eq!(
            model_list(
                &json!({"models": [{"provider": "proxy", "id": "claude-opus-5-5", "thinkingLevel": "high"}]})
            ),
            "Scoped models\n  proxy/claude-opus-5-5:high"
        );
        assert!(model_list(&json!({"models": []})).starts_with("Scoped models: none"));
        assert_eq!(
            trust_text(&json!({"cwd": "/p", "decision": null, "path": null})),
            "No trust decision saved for /p. Use /trust yes or /trust no"
        );
        assert_eq!(
            trust_text(&json!({"cwd": "/p", "decision": true, "path": "/p"})),
            "/p is trusted (/p)"
        );
    }
}
