//! Slash commands for completion: pi's `get_commands` (extension commands,
//! prompt templates, skills) plus the client's built-ins.

use serde_json::Value;

/// Client-side commands (see `app/picker.rs` and `app/builtins.rs`).
pub(crate) const BUILTINS: &[(&str, &str)] = &[
    ("settings", "Open settings menu"),
    ("model", "Pick a model"),
    ("scoped-models", "Choose models for cycling"),
    ("export", "Export the session as HTML"),
    ("import", "Import and resume a session"),
    ("share", "Share the session as a secret gist"),
    ("copy", "Copy the last agent message"),
    ("cd", "Change the working directory"),
    ("name", "Set the session name"),
    ("unname", "Remove the session name"),
    ("session", "Show session information and stats"),
    ("session-id", "Copy the open session ID"),
    ("tools", "Show available tools"),
    ("extensions", "Show loaded extensions"),
    ("changelog", "Show changelog entries"),
    ("hotkeys", "Show keyboard shortcuts"),
    ("fork", "Fork from an earlier message"),
    ("clone", "Clone the current session"),
    ("tree", "Move to another point in the session tree"),
    ("trust", "Save the project trust decision"),
    ("login", "Configure provider authentication"),
    ("logout", "Remove provider authentication"),
    ("new", "Start a new session"),
    ("continue", "Continue the current transcript"),
    ("compact", "Compact the session context"),
    ("resume", "Resume a session (`/resume all`: all projects)"),
    ("agents", "Show how to select an agent in the sidebar"),
    ("reload", "Reload pi resources and settings"),
    ("quit", "Quit pi-desktop"),
];

/// Suggestions shown at once.
pub const MAX_SUGGESTIONS: usize = 6;

/// Split a built-in slash command from its arguments.
pub fn parse_builtin(text: &str) -> Option<(&str, &str)> {
    let body = text.strip_prefix('/')?;
    let (name, arguments) = body.split_once(char::is_whitespace).unwrap_or((body, ""));
    (!name.is_empty()).then_some((name, arguments.trim()))
}

/// Completion ends when the user starts typing arguments.
fn partial_command(text: &str) -> Option<&str> {
    let partial = text.strip_prefix('/')?;
    (!partial.contains(char::is_whitespace)).then_some(partial)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub name: String,
    pub description: String,
}

impl Command {
    pub fn completion(&self) -> String {
        format!("/{} ", self.name)
    }
}

#[derive(Debug)]
pub struct Commands {
    list: Vec<Command>,
}

impl Default for Commands {
    fn default() -> Self {
        let mut commands = Self { list: Vec::new() };
        commands.load(&[]);
        commands
    }
}

impl Commands {
    /// Replace pi's commands with a `get_commands` response's `data.commands`.
    pub fn load(&mut self, commands: &[Value]) {
        let builtins = BUILTINS.iter().map(|(name, description)| Command {
            name: (*name).to_owned(),
            description: (*description).to_owned(),
        });
        let from_pi = commands.iter().filter_map(|c| {
            let name = c["name"].as_str()?;
            if name.is_empty() || name.contains(char::is_whitespace) {
                return None;
            }
            Some(Command {
                name: name.to_owned(),
                description: c["description"].as_str().unwrap_or_default().to_owned(),
            })
        });
        self.list = builtins.chain(from_pi).collect();
        self.list.sort_by(|a, b| a.name.cmp(&b.name));
        self.list.dedup_by(|a, b| a.name == b.name);
    }

    pub fn contains(&self, name: &str) -> bool {
        self.list
            .binary_search_by(|c| c.name.as_str().cmp(name))
            .is_ok()
    }

    /// Keep a keyboard selection by name if it is still visible, otherwise keep the nearest row.
    pub fn reload_selection(
        &mut self,
        commands: &[Value],
        text: &str,
        selected: Option<usize>,
    ) -> Option<usize> {
        let partial = partial_command(text);
        let previous = selected.zip(partial).and_then(|(row, partial)| {
            self.ranked_matches(partial)
                .nth(row)
                .map(|c| c.name.clone())
        });
        self.load(commands);
        let old_row = selected?;
        let mut last_visible = None;
        for (row, command) in self.ranked_matches(partial?).enumerate() {
            if previous.as_deref() == Some(command.name.as_str()) {
                return Some(row);
            }
            last_visible = Some(row);
        }
        last_visible.map(|last| old_row.min(last))
    }

    /// Commands for a composer text `/partial` (no space yet): name prefix
    /// matches first, then names containing it.
    pub fn suggestions(&self, text: &str) -> Vec<&Command> {
        let Some(partial) = partial_command(text) else {
            return Vec::new();
        };
        self.ranked_matches(partial).collect()
    }

    fn ranked_matches<'a>(&'a self, partial: &str) -> impl Iterator<Item = &'a Command> {
        let start = self.list.partition_point(|c| c.name.as_str() < partial);
        let prefix = self.list[start..]
            .iter()
            .take_while(move |c| c.name.starts_with(partial));
        let inner = self
            .list
            .iter()
            .filter(move |c| !c.name.starts_with(partial) && c.name.contains(partial));
        prefix.chain(inner).take(MAX_SUGGESTIONS)
    }

    /// The completed text for Enter on a partial command, using the
    /// `selected` suggestion; `None` sends the text as is (not a command, or a
    /// full command name while the first suggestion is selected).
    pub fn complete(&self, text: &str, selected: usize) -> Option<String> {
        let partial = partial_command(text)?;
        let mut matches = self.ranked_matches(partial);
        let first = matches.next()?;
        let pick = match selected {
            0 => first,
            row => matches.nth(row - 1).unwrap_or(first),
        };
        // Already completed to this name: send it.
        (pick.name != partial).then(|| pick.completion())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn commands() -> Commands {
        Commands {
            list: [
                ("fork", "Fork"),
                ("goal", "Set a goal"),
                ("loop", "Recurring prompt"),
                ("model", "Pick a model"),
                ("skill:brave-search", "Search"),
            ]
            .into_iter()
            .map(|(name, description)| Command {
                name: name.into(),
                description: description.into(),
            })
            .collect(),
        }
    }

    #[test]
    fn complete_uses_the_selected_suggestion_even_past_an_exact_name() {
        let mut commands = Commands::default();
        commands.load(&[serde_json::json!({"name": "model-info"})]);
        // `/model` is a full name: Enter on the first suggestion runs it.
        assert_eq!(commands.complete("/model", 0), None);
        // Down selected the second one: it completes instead.
        assert_eq!(
            commands.complete("/model", 1).as_deref(),
            Some("/model-info ")
        );
        assert_eq!(commands.complete("/mo", 0).as_deref(), Some("/model "));
        assert_eq!(commands.complete("/mo", 99).as_deref(), Some("/model "));
        assert_eq!(commands.complete("hello", 0), None);
        // A stale highlight past the only suggestion does not complete it again.
        assert_eq!(commands.complete("/model-info", 1), None);
    }

    #[test]
    fn refresh_tracks_the_highlight_only_while_the_command_is_visible() {
        let mut commands = Commands::default();
        let entries = |names: &[&str]| {
            names
                .iter()
                .map(|name| serde_json::json!({"name": name}))
                .collect::<Vec<_>>()
        };
        commands.load(&entries(&["qa-c", "qa-z"]));
        let shifted = entries(&["qa-a", "qa-c", "qa-z"]);
        let row = commands.reload_selection(&shifted, "/qa", Some(1));
        assert_eq!(row, Some(2));
        assert_eq!(
            commands.complete("/qa", row.unwrap()).as_deref(),
            Some("/qa-z ")
        );

        let crowded = entries(&["qa-a", "qa-b", "qa-c", "qa-d", "qa-e", "qa-f", "qa-z"]);
        let row = commands.reload_selection(&crowded, "/qa", row);
        assert_eq!(row, Some(2));
        assert_eq!(
            commands.complete("/qa", row.unwrap()).as_deref(),
            Some("/qa-c ")
        );

        let row = commands.reload_selection(&entries(&["qa-f"]), "/qa", row);
        assert_eq!(row, Some(0));
        assert_eq!(
            commands.complete("/qa", row.unwrap()).as_deref(),
            Some("/qa-f ")
        );
    }

    #[test]
    fn refresh_without_visible_matches_clears_selection_and_loads_new_commands() {
        let mut commands = commands();
        let updated = [serde_json::json!({"name": "release"})];
        assert_eq!(commands.reload_selection(&updated, "/loop", Some(0)), None);
        assert_eq!(commands.complete("/rel", 0).as_deref(), Some("/release "));
    }

    #[test]
    fn completion_ignores_empty_and_multiword_command_names() {
        let mut commands = Commands::default();
        commands.load(
            &["", "qa build", "qa\u{2003}review", "qa:café"]
                .map(|name| serde_json::json!({"name":name})),
        );
        let visible: Vec<_> = commands
            .suggestions("/qa")
            .into_iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(visible, ["qa:café"]);
        assert_eq!(commands.complete("/qa", 0).as_deref(), Some("/qa:café "));
        assert!(commands.suggestions("/").iter().all(|c| !c.name.is_empty()));
    }

    #[test]
    fn suggestions_rank_prefix_matches_before_inner_matches() {
        let commands = commands();
        let names = |text| -> Vec<String> {
            commands
                .suggestions(text)
                .iter()
                .map(|c| c.name.clone())
                .collect()
        };
        assert_eq!(names("/mo"), ["model"]);
        assert_eq!(names("/o"), ["fork", "goal", "loop", "model"]);
        assert_eq!(names("/l"), ["loop", "goal", "model", "skill:brave-search"]);
        assert_eq!(names("/se"), ["skill:brave-search"]);
        assert!(names("/goal set x").is_empty(), "arguments end completion");
        assert!(names("hello").is_empty());
    }

    #[test]
    fn late_prefix_matches_fill_the_limit_before_substrings() {
        let mut commands = Commands::default();
        let mut extensions: Vec<_> = (0..8)
            .rev()
            .map(|i| serde_json::json!({"name": format!("zebra-{i}")}))
            .collect();
        extensions.push(serde_json::json!({"name": "a-zebra-7"}));
        commands.load(&extensions);
        let names = |query: &str| {
            commands
                .suggestions(query)
                .into_iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("/zebra"),
            [
                "zebra-0", "zebra-1", "zebra-2", "zebra-3", "zebra-4", "zebra-5"
            ]
        );
        assert_eq!(names("/zebra-7"), ["zebra-7", "a-zebra-7"]);
        assert_eq!(commands.complete("/zebra-7", 0), None);
        assert_eq!(
            commands.complete("/zebra-7", 1).as_deref(),
            Some("/a-zebra-7 ")
        );
    }

    #[test]
    fn all_tui_builtins_are_available_for_completion() {
        let commands = Commands::default();
        let names: Vec<_> = commands
            .list
            .iter()
            .map(|command| command.name.as_str())
            .collect();
        for name in [
            "settings",
            "model",
            "scoped-models",
            "export",
            "import",
            "share",
            "copy",
            "cd",
            "name",
            "unname",
            "session",
            "tools",
            "extensions",
            "changelog",
            "hotkeys",
            "fork",
            "clone",
            "tree",
            "trust",
            "login",
            "logout",
            "new",
            "continue",
            "compact",
            "resume",
            "agents",
            "reload",
            "quit",
        ] {
            assert!(names.contains(&name), "missing /{name}");
        }
    }

    #[test]
    fn builtin_parser_preserves_arguments_and_accepts_any_separator_whitespace() {
        assert_eq!(
            parse_builtin("/export\t/tmp/a.html"),
            Some(("export", "/tmp/a.html"))
        );
        assert_eq!(parse_builtin("/resume all"), Some(("resume", "all")));
        assert_eq!(parse_builtin("/model"), Some(("model", "")));
        assert_eq!(parse_builtin("/"), None);
        assert_eq!(parse_builtin("hello"), None);
    }

    #[test]
    fn enter_completes_a_partial_command_but_sends_a_full_one() {
        let commands = commands();
        assert_eq!(commands.complete("/lo", 0).as_deref(), Some("/loop "));
        assert_eq!(commands.complete("/loop", 0), None);
        assert_eq!(commands.complete("/zzz", 0), None);
        assert_eq!(commands.complete("plain text", 0), None);
    }
}
