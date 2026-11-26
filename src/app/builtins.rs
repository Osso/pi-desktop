//! The pi TUI's built-in slash commands that RPC can serve (`/compact`,
//! `/name`, `/copy`, `/export`, `/clone`, `/session`, `/quit`). The other TUI
//! built-ins only exist in the TUI: they show a notice instead of reaching
//! the model as a prompt.

use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;

/// TUI built-ins without an RPC counterpart (`core/slash-commands.ts` in the pi fork).
const TUI_ONLY: &[&str] = &[
    "settings",
    "scoped-models",
    "import",
    "share",
    "cd",
    "unname",
    "tools",
    "extensions",
    "changelog",
    "hotkeys",
    "trust",
    "login",
    "logout",
    "continue",
    "agents",
    "reload",
];

/// What a typed built-in does.
#[derive(Debug, PartialEq)]
pub(super) enum Builtin {
    Send(Value),
    Session,
    Quit,
    /// Explains why nothing was sent.
    Notice(String),
}

/// The built-in `text` invokes, if it is one of these commands.
pub(super) fn parse_builtin(text: &str) -> Option<Builtin> {
    let rest = text.strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let args = args.trim();
    Some(match name {
        "compact" if args.is_empty() => Builtin::Send(json!({"type": "compact"})),
        "compact" => Builtin::Send(json!({"type": "compact", "customInstructions": args})),
        "name" if args.is_empty() => Builtin::Notice("Usage: /name <session name>".into()),
        "name" => Builtin::Send(json!({"type": "set_session_name", "name": args})),
        "copy" => Builtin::Send(json!({"type": "get_last_assistant_text"})),
        "export" if args.ends_with(".jsonl") => {
            Builtin::Notice("pi-desktop exports HTML only (RPC export_html)".into())
        }
        "export" if args.is_empty() => Builtin::Send(json!({"type": "export_html"})),
        "export" => Builtin::Send(json!({"type": "export_html", "outputPath": args})),
        "clone" => Builtin::Send(json!({"type": "clone"})),
        "session" => Builtin::Session,
        "quit" => Builtin::Quit,
        name if TUI_ONLY.contains(&name) => Builtin::Notice(format!(
            "/{name} is a pi TUI command that pi-desktop does not support yet; nothing was sent"
        )),
        _ => return None,
    })
}

impl ChatView {
    /// Run a TUI built-in typed in the composer; false for other text.
    pub(super) fn run_tui_builtin(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(builtin) = parse_builtin(text) else {
            return false;
        };
        match builtin {
            Builtin::Send(command) => {
                if command["type"] == "compact" {
                    self.notice("Compacting context…".into(), false, cx);
                }
                self.send(command, cx);
            }
            Builtin::Session => {
                let file = self.footer.session_file().unwrap_or("(no session file)");
                let text = format!("Session {file}\n{}", self.footer.stats());
                self.notice(text, false, cx);
            }
            Builtin::Quit => cx.quit(),
            Builtin::Notice(text) => self.notice(text, true, cx),
        }
        true
    }

    /// Responses to the built-ins above; false for other events.
    pub(super) fn on_builtin_response(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        let command = event["command"].as_str().unwrap_or_default();
        if event["type"] != "response"
            || !matches!(
                command,
                "compact" | "set_session_name" | "get_last_assistant_text" | "export_html"
            )
        {
            return false;
        }
        if event["success"] != true {
            let error = event["error"].as_str().unwrap_or("unknown error");
            self.notice(format!("{command} failed: {error}"), true, cx);
            return true;
        }
        let data = &event["data"];
        match command {
            "compact" => {
                let before = data["tokensBefore"].as_f64().unwrap_or_default() / 1000.;
                let after = data["estimatedTokensAfter"].as_f64().unwrap_or_default() / 1000.;
                self.notice(
                    format!("Context compacted: {before:.0}k → about {after:.0}k tokens"),
                    false,
                    cx,
                );
                self.send(json!({"type": "get_messages"}), cx);
                self.refresh_footer(cx);
            }
            "set_session_name" => {
                self.refresh_sessions(cx);
                self.notice("Session renamed".into(), false, cx);
            }
            "get_last_assistant_text" => match data["text"].as_str() {
                Some(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                    self.notice("Copied the last reply".into(), false, cx);
                }
                None => self.notice("No reply to copy yet".into(), true, cx),
            },
            _ => {
                let path = data["path"].as_str().unwrap_or_default();
                self.notice(format!("Exported to {path}"), false, cx);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Builtin, parse_builtin};
    use serde_json::json;

    #[test]
    fn tui_builtins_map_to_rpc_commands_or_explain_themselves() {
        assert_eq!(
            parse_builtin("/compact keep the diffs"),
            Some(Builtin::Send(
                json!({"type": "compact", "customInstructions": "keep the diffs"})
            ))
        );
        assert_eq!(
            parse_builtin("/compact"),
            Some(Builtin::Send(json!({"type": "compact"})))
        );
        assert_eq!(
            parse_builtin("/name calc fixes"),
            Some(Builtin::Send(
                json!({"type": "set_session_name", "name": "calc fixes"})
            ))
        );
        assert!(matches!(parse_builtin("/name"), Some(Builtin::Notice(_))));
        assert_eq!(
            parse_builtin("/export /tmp/s.html"),
            Some(Builtin::Send(
                json!({"type": "export_html", "outputPath": "/tmp/s.html"})
            ))
        );
        assert!(matches!(
            parse_builtin("/hotkeys"),
            Some(Builtin::Notice(_))
        ));
        assert_eq!(parse_builtin("/quit"), Some(Builtin::Quit));
        // Extension commands and plain text are not built-ins.
        assert_eq!(parse_builtin("/goal fix it"), None);
        assert_eq!(parse_builtin("compact"), None);
    }
}
