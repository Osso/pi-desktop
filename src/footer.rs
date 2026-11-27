//! Footer data, as in the TUI's default footer: cwd and git branch, cost and
//! context usage (`get_session_stats`), model, thinking level and queue
//! settings (`get_state`), and extension statuses (`setStatus`: goal, mission, ...).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

const GOAL_STATUS_KEY: &str = "goal";
const MISSION_STATUS_KEY: &str = "mission";

#[derive(Debug, Default)]
pub struct Footer {
    statuses: BTreeMap<String, String>,
    model: Option<String>,
    provider: Option<String>,
    /// Output speed of the latest finished reply (tokens/s), timed from its
    /// first streamed update as the TUI's default footer does.
    reply_speed: Option<f64>,
    /// When the streaming reply's first update arrived, Unix ms.
    reply_started_at: Option<u64>,
    session_file: Option<String>,
    thinking: Option<String>,
    /// Thinking levels the model offers, lowest first.
    thinking_levels: Vec<String>,
    /// `get_state` queue and compaction settings, for the settings panel.
    steering_mode: Option<String>,
    follow_up_mode: Option<String>,
    auto_compaction: Option<bool>,
    auto_retry: Option<bool>,
    cost: f64,
    /// Context percent (unknown right after compaction) and window size.
    context: Option<(Option<f64>, u64)>,
}

impl Footer {
    /// Apply a `setStatus` request or a `get_state`/`get_session_stats`
    /// response; true when the event was one of these.
    pub fn apply(&mut self, event: &Value) -> bool {
        match (
            event["type"].as_str(),
            event["method"].as_str(),
            event["command"].as_str(),
        ) {
            (Some("extension_ui_request"), Some("setStatus"), _) => {
                let key = event["statusKey"].as_str().unwrap_or_default().to_owned();
                match event["statusText"]
                    .as_str()
                    .map(sanitize)
                    .filter(|t| !t.is_empty())
                {
                    Some(text) => self.statuses.insert(key, text),
                    None => self.statuses.remove(&key),
                };
                true
            }
            (Some("response"), _, Some("get_state")) => {
                let data = &event["data"];
                self.model = data["model"]["id"].as_str().map(str::to_owned);
                self.provider = data["model"]["provider"].as_str().map(str::to_owned);
                // A late attach gets the statuses set before it here; setStatus updates them.
                if let Some(statuses) = data["extensionStatuses"].as_object() {
                    self.statuses = statuses
                        .iter()
                        .filter_map(|(key, text)| Some((key.clone(), sanitize(text.as_str()?))))
                        .filter(|(_, text)| !text.is_empty())
                        .collect();
                }
                self.thinking = data["thinkingLevel"].as_str().map(str::to_owned);
                self.session_file = data["sessionFile"].as_str().map(str::to_owned);
                self.thinking_levels = thinking_levels(&data["model"]);
                self.steering_mode = data["steeringMode"].as_str().map(str::to_owned);
                self.follow_up_mode = data["followUpMode"].as_str().map(str::to_owned);
                self.auto_compaction = data["autoCompactionEnabled"].as_bool();
                if let Some(enabled) = data["autoRetryEnabled"].as_bool() {
                    self.auto_retry = Some(enabled);
                }
                true
            }
            // `/effort` and other extension changes of the thinking level.
            (Some("thinking_level_changed"), _, _) => {
                self.thinking = event["level"].as_str().map(str::to_owned);
                true
            }
            (Some("response"), _, Some("get_session_stats")) => {
                let data = &event["data"];
                self.cost = data["cost"].as_f64().unwrap_or(0.0);
                let usage = &data["contextUsage"];
                self.context = usage["contextWindow"]
                    .as_u64()
                    .map(|window| (usage["percent"].as_f64(), window));
                true
            }
            _ => false,
        }
    }

    /// Time a streamed assistant reply: its first `message_update` starts the
    /// clock, its `message_end` sets the speed. `now` is Unix ms.
    pub fn record_reply(&mut self, event: &Value, now: u64) {
        let message = &event["message"];
        if message["role"] != "assistant" {
            return;
        }
        match event["type"].as_str() {
            Some("message_update") => {
                self.reply_started_at.get_or_insert(now);
            }
            Some("message_end") => {
                let started = self.reply_started_at.take();
                let finished = !matches!(message["stopReason"].as_str(), Some("error" | "aborted"));
                let output = message["usage"]["output"].as_f64().unwrap_or(0.0);
                if let Some(started) = started.filter(|s| finished && output > 0.0 && now > *s) {
                    self.reply_speed = Some(output / ((now - started) as f64 / 1000.0));
                }
            }
            _ => {}
        }
    }

    /// `(provider) model`, as the TUI's footer shows it.
    pub fn model_label(&self) -> Option<String> {
        let model = self.model.as_deref()?;
        Some(match &self.provider {
            Some(provider) => format!("({provider}) {model}"),
            None => model.to_owned(),
        })
    }

    /// Extension status lines: other statuses joined on one line, then mission, then goal.
    pub fn status_lines(&self) -> Vec<String> {
        let others: Vec<&str> = self
            .statuses
            .iter()
            .filter(|(key, _)| *key != GOAL_STATUS_KEY && *key != MISSION_STATUS_KEY)
            .map(|(_, text)| text.as_str())
            .collect();
        let others = (!others.is_empty()).then(|| others.join(" "));
        [
            others,
            self.statuses.get(MISSION_STATUS_KEY).cloned(),
            self.statuses.get(GOAL_STATUS_KEY).cloned(),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Cost and context usage, e.g. `cost $0.45  ctx 30.0%/200k`.
    pub fn stats(&self) -> String {
        let mut parts = Vec::new();
        if let Some(speed) = self.reply_speed {
            parts.push(format!("{} tok/s", speed.round()));
        }
        if self.cost > 0.0 {
            parts.push(format!("cost ${:.2}", self.cost));
        }
        if let Some((percent, window)) = self.context {
            let percent = percent.map_or("?".to_owned(), |p| format!("{p:.1}%"));
            parts.push(format!("ctx {percent}/{}", format_tokens(window)));
        }
        parts.join("  ")
    }

    pub fn model_id(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub fn session_file(&self) -> Option<&str> {
        self.session_file.as_deref()
    }

    /// Context window usage in percent, when known.
    pub fn context_percent(&self) -> Option<f64> {
        self.context.and_then(|(percent, _)| percent)
    }

    pub fn thinking(&self) -> Option<&str> {
        self.thinking.as_deref()
    }

    pub fn thinking_levels(&self) -> &[String] {
        &self.thinking_levels
    }

    pub fn steering_mode(&self) -> Option<&str> {
        self.steering_mode.as_deref()
    }

    pub fn follow_up_mode(&self) -> Option<&str> {
        self.follow_up_mode.as_deref()
    }

    pub fn auto_compaction(&self) -> Option<bool> {
        self.auto_compaction
    }

    pub fn auto_retry(&self) -> Option<bool> {
        self.auto_retry
    }

    pub fn set_auto_retry(&mut self, enabled: bool) {
        self.auto_retry = Some(enabled);
    }
}

/// pi's thinking levels in order (`EXTENDED_THINKING_LEVELS` in `packages/ai`).
const THINKING_LEVELS: [&str; 8] = [
    "off", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

/// The levels `model` supports, as pi's `getSupportedThinkingLevels`: only
/// "off" without reasoning; a level mapped to null is unsupported, and
/// xhigh/max/ultra need an explicit mapping.
fn thinking_levels(model: &Value) -> Vec<String> {
    if model.is_null() {
        return Vec::new();
    }
    if model["reasoning"] != true {
        return vec!["off".to_owned()];
    }
    let map = &model["thinkingLevelMap"];
    THINKING_LEVELS
        .iter()
        .filter(|level| {
            let mapped = map.get(**level);
            match **level {
                "xhigh" | "max" | "ultra" => mapped.is_some_and(|m| !m.is_null()),
                _ => !mapped.is_some_and(Value::is_null),
            }
        })
        .map(|level| (*level).to_owned())
        .collect()
}

/// One line, no control characters or ANSI styling.
fn sanitize(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Skip a CSI sequence: ESC [ parameters final-letter.
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else if c.is_control() {
            plain.push(' ');
        } else {
            plain.push(c);
        }
    }
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn format_tokens(tokens: u64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..1_000_000 => format!("{}k", tokens / 1_000),
        _ => format!("{:.1}M", tokens as f64 / 1_000_000.0),
    }
}

/// The git branch checked out in `dir` or a parent; "detached" for a detached HEAD.
pub fn git_branch(dir: &Path) -> Option<String> {
    let dot_git = dir
        .ancestors()
        .map(|d| d.join(".git"))
        .find(|p| p.exists())?;
    let git_dir = if dot_git.is_file() {
        // A worktree: `.git` holds `gitdir: <path>`.
        let link = std::fs::read_to_string(&dot_git).ok()?;
        let target = link.trim().strip_prefix("gitdir:")?.trim();
        dot_git.parent()?.join(target)
    } else {
        dot_git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    Some(match head.trim().strip_prefix("ref: refs/heads/") {
        Some(branch) => branch.to_owned(),
        None => "detached".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status(key: &str, text: Option<&str>) -> Value {
        json!({"type": "extension_ui_request", "id": "s", "method": "setStatus", "statusKey": key, "statusText": text})
    }

    #[test]
    fn statuses_follow_the_tui_order_and_clear() {
        let mut footer = Footer::default();
        for event in [
            status("goal", Some("goal: ship it")),
            status("zz", Some("\x1b[2mbwrap:\x1b[0m read-only")),
            status("mission", Some("mission: replace\nthe TUI")),
            status("effort", Some("multi-agent active")),
        ] {
            assert!(footer.apply(&event));
        }
        assert_eq!(
            footer.status_lines(),
            [
                "multi-agent active bwrap: read-only",
                "mission: replace the TUI",
                "goal: ship it"
            ]
        );
        footer.apply(&status("goal", None));
        footer.apply(&status("effort", Some("  ")));
        assert_eq!(
            footer.status_lines(),
            ["bwrap: read-only", "mission: replace the TUI"]
        );
    }

    #[test]
    fn stats_and_model_from_responses() {
        let mut footer = Footer::default();
        assert_eq!(footer.stats(), "");
        footer.apply(&json!({"type": "response", "command": "get_session_stats", "success": true,
            "data": {"cost": 0.4567, "contextUsage": {"tokens": 60000, "contextWindow": 200000, "percent": 30}}}));
        footer.apply(&json!({"type": "response", "command": "get_state", "success": true,
            "data": {"model": {"id": "claude-opus-5", "provider": "proxy"}, "thinkingLevel": "high"}}));
        assert_eq!(footer.stats(), "cost $0.46  ctx 30.0%/200k");
        assert_eq!(footer.model_id(), Some("claude-opus-5"));
        assert_eq!(footer.thinking(), Some("high"));
        footer.apply(&json!({"type": "response", "command": "get_session_stats", "success": true,
            "data": {"cost": 0, "contextUsage": {"tokens": null, "contextWindow": 1048576, "percent": null}}}));
        assert_eq!(footer.stats(), "ctx ?/1.0M");
        assert!(!footer.apply(&json!({"type": "response", "command": "prompt"})));
    }

    #[test]
    fn thinking_levels_follow_the_model_map() {
        let state = |model: Value| {
            json!({"type": "response", "command": "get_state", "success": true,
            "data": {"model": model, "thinkingLevel": "high", "steeringMode": "all", "autoCompactionEnabled": true, "autoRetryEnabled": true}})
        };
        let mut footer = Footer::default();
        footer.apply(&state(json!({"id": "m", "reasoning": true, "thinkingLevelMap": {"minimal": null, "xhigh": "xhigh"}})));
        assert_eq!(
            footer.thinking_levels(),
            ["off", "low", "medium", "high", "xhigh"]
        );
        assert_eq!(footer.steering_mode(), Some("all"));
        assert_eq!(footer.auto_compaction(), Some(true));
        assert_eq!(footer.auto_retry(), Some(true));
        footer.apply(&state(json!({"id": "m", "reasoning": false})));
        assert_eq!(footer.thinking_levels(), ["off"]);
    }

    #[test]
    fn git_branch_reads_head_and_worktree_links() {
        let root = std::env::temp_dir().join(format!("pidesk-git-{}", std::process::id()));
        let main = root.join("main");
        std::fs::create_dir_all(main.join(".git/worktrees/wt")).unwrap();
        std::fs::create_dir_all(main.join("src")).unwrap();
        std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/master\n").unwrap();
        std::fs::write(main.join(".git/worktrees/wt/HEAD"), "0123abcd\n").unwrap();
        let wt = root.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../main/.git/worktrees/wt\n").unwrap();

        assert_eq!(git_branch(&main.join("src")).as_deref(), Some("master"));
        assert_eq!(git_branch(&wt).as_deref(), Some("detached"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn late_attach_statuses_effort_changes_provider_and_reply_speed() {
        let mut footer = Footer::default();
        footer.apply(&json!({"type": "response", "command": "get_state", "data": {
            "model": {"id": "claude-opus-5", "provider": "proxy"}, "thinkingLevel": "high",
            "extensionStatuses": {"goal": "Goal: \u{1b}[2mship\u{1b}[22m", "bwrap": "bwrap: workspace", "empty": ""}}}));
        assert_eq!(footer.status_lines(), ["bwrap: workspace", "Goal: ship"]);
        assert_eq!(
            footer.model_label().as_deref(),
            Some("(proxy) claude-opus-5")
        );
        assert!(footer.apply(&json!({"type": "thinking_level_changed", "level": "low"})));
        assert_eq!(footer.thinking(), Some("low"));
        let message =
            |stop: &str| json!({"role": "assistant", "stopReason": stop, "usage": {"output": 200}});
        footer.record_reply(
            &json!({"type": "message_update", "message": message("stop")}),
            1_000,
        );
        footer.record_reply(
            &json!({"type": "message_update", "message": message("stop")}),
            1_500,
        );
        footer.record_reply(
            &json!({"type": "message_end", "message": message("stop")}),
            3_000,
        );
        assert!(footer.stats().starts_with("100 tok/s"));
        // An aborted reply keeps the last measured speed.
        footer.record_reply(
            &json!({"type": "message_update", "message": message("aborted")}),
            4_000,
        );
        footer.record_reply(
            &json!({"type": "message_end", "message": message("aborted")}),
            4_100,
        );
        assert!(footer.stats().starts_with("100 tok/s"));
    }
}
