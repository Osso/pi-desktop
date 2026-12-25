//! Footer data, as in the TUI's default footer: cwd and git branch, cost and
//! context usage (`get_session_stats`), model, thinking level and queue
//! settings (`get_state`), and extension statuses (`setStatus`: goal, mission, ...).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

const GOAL_STATUS_KEY: &str = "goal";
const MISSION_STATUS_KEY: &str = "mission";
/// pi's default footer extension in RPC mode: `<url> <state> ✓ <passed> ○ <running> ✗ <failed>`.
const PULL_REQUEST_STATUS_KEY: &str = "pull-request";
const FAST_STATUS_KEY: &str = "codex-fast";

// `codex-fast` uses getProviders(), the keys of pi-ai's `models.generated.ts`.
const BUILT_IN_MODEL_PROVIDERS: &[&str] = &[
    "amazon-bedrock",
    "ant-ling",
    "anthropic",
    "cerebras",
    "cloudflare-ai-gateway",
    "cloudflare-workers-ai",
    "deepseek",
    "fireworks",
    "github-copilot",
    "google",
    "google-vertex",
    "groq",
    "huggingface",
    "kimi-coding",
    "minimax",
    "minimax-cn",
    "mistral",
    "moonshotai",
    "moonshotai-cn",
    "nvidia",
    "openai",
    "openai-codex",
    "openai-codex-gc",
    "openai-codex-team",
    "opencode",
    "opencode-go",
    "openrouter",
    "together",
    "vercel-ai-gateway",
    "xai",
    "xiaomi",
    "xiaomi-token-plan-ams",
    "xiaomi-token-plan-cn",
    "xiaomi-token-plan-sgp",
    "zai",
    "zai-coding-cn",
];

/// The session branch's GitHub pull request (the TUI footer's `#123 ✓ 4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    /// `open`, `closed` or `merged`.
    pub state: String,
    pub passed: u64,
    pub running: u64,
    pub failed: u64,
}

impl PullRequest {
    fn parse(text: &str) -> Option<Self> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let [url, state, "✓", passed, "○", running, "✗", failed] = words[..] else {
            return None;
        };
        let number = url
            .strip_prefix("https://github.com/")?
            .rsplit_once("/pull/")?
            .1
            .parse()
            .ok()?;
        Some(Self {
            number,
            url: url.to_owned(),
            state: state.to_owned(),
            passed: passed.parse().ok()?,
            running: running.parse().ok()?,
            failed: failed.parse().ok()?,
        })
    }
}

#[derive(Debug, Default)]
pub struct Footer {
    statuses: BTreeMap<String, String>,
    model: Option<String>,
    provider: Option<String>,
    fast_mode_supported: bool,
    /// Last measured output rate in tokens per second, including time to first token.
    pub(crate) reply_speed: Option<u64>,
    /// When `model_request_start` arrived, in Unix milliseconds.
    request_started_at: Option<u64>,
    session_file: Option<String>,
    thinking: Option<String>,
    /// Thinking levels the model offers, lowest first.
    thinking_levels: Vec<String>,
    /// The goal's own text from `get_state`: a paused goal's status shows only
    /// the pause reason. None until the server reports it for this status.
    goal_objective: Option<String>,
    /// `get_state` compaction setting, for the settings panel.
    auto_compaction: Option<bool>,
    pub compacting: bool,
    cost: f64,
    /// Context percent (unknown right after compaction) and window size.
    context: Option<(Option<f64>, u64)>,
}

impl Footer {
    /// Apply a `setStatus` request or a successful `get_state`/`get_session_stats`
    /// response; true when the event was one of these. A failed response
    /// keeps the footer and is left for the transcript's error notice.
    pub fn apply(&mut self, event: &Value) -> bool {
        if event["success"] == false {
            return false;
        }
        match (
            event["type"].as_str(),
            event["method"].as_str(),
            event["command"].as_str(),
        ) {
            (Some(kind @ ("compaction_start" | "compaction_end")), _, _) => {
                // A summary made in the background is only put in place.
                self.compacting =
                    kind == "compaction_start" && event["appliesBackgroundResult"] != true;
                false // The transcript also needs the notice.
            }
            (Some("extension_ui_request"), Some("setStatus"), _) => {
                let key = event["statusKey"].as_str().unwrap_or_default();
                self.set_extension_status(key, event["statusText"].as_str());
                true
            }
            (Some("response"), _, Some("get_state")) => {
                self.apply_session_state(&event["data"]);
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

    fn set_extension_status(&mut self, key: &str, text: Option<&str>) {
        if key == GOAL_STATUS_KEY {
            self.goal_objective = None;
        }
        if let Some(text) = text.map(sanitize).filter(|text| !text.is_empty()) {
            self.statuses.insert(key.to_owned(), text);
        } else {
            self.statuses.remove(key);
        }
    }

    fn apply_session_state(&mut self, data: &Value) {
        let model = &data["model"];
        self.model = model["id"].as_str().map(str::to_owned);
        self.provider = model["provider"].as_str().map(str::to_owned);
        self.fast_mode_supported = self.model.is_some() && model_supports_fast_mode(model);
        self.thinking_levels = thinking_levels(model);
        self.thinking = data["thinkingLevel"].as_str().map(str::to_owned);
        self.session_file = data["sessionFile"].as_str().map(str::to_owned);
        self.auto_compaction = data["autoCompactionEnabled"].as_bool();
        if let Some(active) = data["isCompacting"].as_bool() {
            self.compacting = active;
        }

        // Preserve live statuses when the snapshot does not include them.
        if let Some(statuses) = data["extensionStatuses"].as_object() {
            self.statuses.clear();
            for (key, text) in statuses {
                self.set_extension_status(key, text.as_str());
            }
        }
        self.goal_objective = data["goal"]["objective"].as_str().map(str::to_owned);
    }

    /// Time an assistant reply over its whole provider request, as the TUI
    /// does: `model_request_start` starts the clock, the reply's `message_end`
    /// sets the speed. Time to first token counts, because hidden reasoning
    /// tokens are part of the output but stream nothing. `now` is Unix ms.
    pub fn record_reply(&mut self, event: &Value, now: u64) {
        let message = &event["message"];
        match event["type"].as_str() {
            Some("model_request_start") => self.request_started_at = Some(now),
            Some("message_end") if message["role"] == "assistant" => {
                let started = self.request_started_at.take();
                let finished = !matches!(message["stopReason"].as_str(), Some("error" | "aborted"));
                let output = message["usage"]["output"].as_f64().unwrap_or(0.0);
                if let Some(started) = started.filter(|s| finished && output > 0.0 && now > *s) {
                    let speed = output / ((now - started) as f64 / 1000.0);
                    self.reply_speed = Some(speed.round() as u64);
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

    /// Extension statuses except the goal and the mission, on one line.
    pub fn status_line(&self) -> Option<String> {
        let others: Vec<&str> = self
            .statuses
            .iter()
            .filter(|(key, text)| match key.as_str() {
                GOAL_STATUS_KEY | MISSION_STATUS_KEY | PULL_REQUEST_STATUS_KEY | "bwrap" => false,
                "multi-agent-mode" => text.as_str() != "multi-agent: active",
                _ => true,
            })
            .map(|(_, text)| text.as_str())
            .collect();
        (!others.is_empty()).then(|| others.join(" "))
    }

    pub fn sandbox_status(&self) -> Option<&str> {
        self.statuses.get("bwrap").map(String::as_str)
    }

    /// The current `/fast` argument for a supported main model.
    pub fn fast_mode(&self) -> Option<&'static str> {
        if !self.fast_mode_supported {
            return None;
        }
        match self.statuses.get(FAST_STATUS_KEY).map(String::as_str) {
            None => Some("off"),
            Some("fast") => Some("on"),
            Some("fast ultra") => Some("ultra"),
            Some(_) => None,
        }
    }

    pub fn background_compaction_active(&self) -> bool {
        self.statuses.contains_key("background-compaction")
    }

    /// The goal extension's status (`goal` key), shown under the transcript.
    pub fn goal(&self) -> Option<&str> {
        self.statuses.get(GOAL_STATUS_KEY).map(String::as_str)
    }

    pub fn goal_objective(&self) -> Option<&str> {
        self.goal_objective.as_deref()
    }

    /// The branch's pull request, shown in the header.
    pub fn pull_request(&self) -> Option<PullRequest> {
        PullRequest::parse(self.statuses.get(PULL_REQUEST_STATUS_KEY)?)
    }

    /// The mission extension's status (`mission` key), shown under the transcript.
    pub fn mission(&self) -> Option<&str> {
        self.statuses.get(MISSION_STATUS_KEY).map(String::as_str)
    }

    /// Last measured speed for the composer and sidebar tooltip.
    pub fn reply_speed(&self) -> Option<String> {
        self.reply_speed.map(|speed| format!("{speed} tok/s"))
    }

    /// The session's cost, e.g. `cost $0.45` (the prompt box shows the context).
    pub fn stats(&self) -> String {
        match self.cost > 0.0 {
            true => format!("cost ${:.2}", self.cost),
            false => String::new(),
        }
    }

    pub fn current_model(&self) -> Option<(Option<&str>, &str)> {
        Some((self.provider.as_deref(), self.model.as_deref()?))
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

    pub fn auto_compaction(&self) -> Option<bool> {
        self.auto_compaction
    }
}

fn model_supports_fast_mode(model: &Value) -> bool {
    match model["provider"].as_str() {
        Some("openai-codex" | "openai-codex-gc" | "openai-codex-team") => true,
        Some(provider) if model["api"] == "openai-responses" => {
            !BUILT_IN_MODEL_PROVIDERS.contains(&provider)
        }
        _ => false,
    }
}

/// pi's thinking levels in order (`EXTENDED_THINKING_LEVELS` in `packages/ai`).
pub(crate) const THINKING_LEVELS: [&str; 8] = [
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

struct StatusText(String);

impl anstyle_parse::Perform for StatusText {
    fn print(&mut self, c: char) {
        self.0.push(if c.is_control() { ' ' } else { c });
    }

    fn execute(&mut self, _: u8) {
        self.0.push(' ');
    }
}

/// Keep the printable label, not terminal styling or hyperlink targets.
fn sanitize(text: &str) -> String {
    let mut plain = StatusText(String::with_capacity(text.len()));
    let mut parser: anstyle_parse::Parser = Default::default();
    for byte in text.bytes() {
        parser.advance(&mut plain, byte);
    }
    plain.0.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The git branch checked out in `dir` or a parent; "detached" for a detached HEAD.
pub fn git_branch(dir: &Path) -> Option<String> {
    let dot_git = dir
        .ancestors()
        .map(|d| d.join(".git"))
        .find(|p| p.exists())?;
    let git_dir = if dot_git.is_file() {
        // A worktree: `.git` holds `gitdir: <path>`.
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};
        let link = std::fs::read(&dot_git).ok()?;
        let target = link.strip_prefix(b"gitdir: ")?;
        let last = target.iter().rposition(|b| !matches!(b, b'\r' | b'\n'))?;
        dot_git.parent()?.join(OsStr::from_bytes(&target[..=last]))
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
    fn pull_request_status_parses_and_stays_off_the_status_line() {
        let mut footer = Footer::default();
        footer.apply(&status(
            "pull-request",
            Some("https://github.com/Globalcomix/gc/pull/4087 open ✓ 4 ○ 1 ✗ 0"),
        ));
        assert_eq!(
            footer.pull_request(),
            Some(PullRequest {
                number: 4087,
                url: "https://github.com/Globalcomix/gc/pull/4087".into(),
                state: "open".into(),
                passed: 4,
                running: 1,
                failed: 0,
            })
        );
        assert_eq!(footer.status_line(), None);
        // Not a GitHub pull URL: no link.
        footer.apply(&status(
            "pull-request",
            Some("https://evil.test/a/b/pull/1 open ✓ 1 ○ 0 ✗ 0"),
        ));
        assert_eq!(footer.pull_request(), None);
    }

    #[test]
    fn linked_extension_status_shows_its_label_without_the_terminal_controls() {
        let linked = "CI: \x1b]8;;https://example.test/build/7\x1b\\café\x1b]8;;\x1b\\\n ready";
        for event in [
            json!({"type":"response", "command":"get_state", "success":true, "data":{"extensionStatuses":{"ci":linked}}}),
            status("ci", Some(&linked.replace("\x1b\\", "\x07"))),
        ] {
            let mut footer = Footer::default();
            footer.apply(&event);
            assert_eq!(footer.status_line().as_deref(), Some("CI: café ready"));
        }
    }

    #[test]
    fn statuses_follow_the_tui_order_and_clear() {
        let mut footer = Footer::default();
        for event in [
            status("goal", Some("goal: ship it")),
            status("zz", Some("\x1b[2mbwrap:\x1b[0m read-only")),
            status("mission", Some("mission: replace\nthe TUI")),
            status("multi-agent-mode", Some("multi-agent: active")),
        ] {
            assert!(footer.apply(&event));
        }
        assert_eq!(footer.status_line().as_deref(), Some("bwrap: read-only"));
        assert_eq!(footer.mission(), Some("mission: replace the TUI"));
        assert_eq!(footer.goal(), Some("goal: ship it"));
        footer.apply(&status("goal", None));
        footer.apply(&status("effort", Some("  ")));
        assert_eq!(footer.status_line().as_deref(), Some("bwrap: read-only"));
        assert_eq!(footer.goal(), None);
    }

    #[test]
    fn snapshots_replace_live_badges_only_when_the_status_map_is_present() {
        let mut footer = Footer::default();
        footer.apply(&status("ci", Some("CI: running")));
        let snapshot =
            |data| json!({"type":"response", "command":"get_state", "success":true, "data":data});
        footer.apply(&snapshot(json!({"thinkingLevel":"high"})));
        assert_eq!(footer.status_line().as_deref(), Some("CI: running"));
        footer.apply(&snapshot(json!({"extensionStatuses": {
            "build": "\u{1b}[32mBuild: passed\u{1b}[0m", "goal": "\u{1b}[0m", "mission": false
        }})));
        assert_eq!(footer.status_line().as_deref(), Some("Build: passed"));
        assert_eq!(footer.goal(), None);
        assert_eq!(footer.mission(), None);
        footer.apply(&snapshot(json!({"extensionStatuses":{}})));
        assert_eq!(footer.status_line(), None);
    }

    fn fast_mode_snapshot(model: Value, statuses: Value) -> Value {
        json!({"type": "response", "command": "get_state", "success": true,
            "data": {"model": model, "extensionStatuses": statuses}})
    }

    #[test]
    fn fast_mode_follows_the_snapshot_and_live_status() {
        let model = json!({"id": "gpt-5.4", "provider": "proxy", "api": "openai-responses"});
        let mut footer = Footer::default();
        footer.apply(&fast_mode_snapshot(
            model.clone(),
            json!({"codex-fast": "fast ultra", "goal": "Goal: ship", "ci": "CI: passed"}),
        ));
        assert_eq!(footer.fast_mode(), Some("ultra"));
        assert_eq!(
            footer.status_line().as_deref(),
            Some("CI: passed fast ultra")
        );

        footer.apply(&status("codex-fast", Some("fast")));
        assert_eq!(footer.fast_mode(), Some("on"));

        footer.apply(
            &json!({"type": "extension_ui_request", "method": "setStatus",
            "statusKey": "codex-fast"}),
        );
        assert_eq!(footer.fast_mode(), Some("off"));
        assert_eq!(footer.status_line().as_deref(), Some("CI: passed"));
        assert_eq!(footer.goal(), Some("Goal: ship"));

        footer.apply(&status("codex-fast", Some("fast")));
        footer.apply(&fast_mode_snapshot(model, json!({})));
        assert_eq!(footer.fast_mode(), Some("off"));
    }

    #[test]
    fn fast_mode_requires_codex_or_a_custom_responses_model() {
        let mut footer = Footer::default();
        assert_eq!(footer.fast_mode(), None);
        for (provider, id, api, expected) in [
            (
                "openai-codex",
                "gpt-5.4",
                "openai-codex-responses",
                Some("off"),
            ),
            (
                "openai-codex-gc",
                "gpt-5.4",
                "openai-codex-responses",
                Some("off"),
            ),
            (
                "openai-codex-team",
                "gpt-5.4",
                "openai-codex-responses",
                Some("off"),
            ),
            ("cloudflare-ai-gateway", "gpt-4", "openai-responses", None),
            ("github-copilot", "gpt-5-mini", "openai-responses", None),
            ("openai", "gpt-4", "openai-responses", None),
            ("opencode", "gpt-5", "openai-responses", None),
            ("openrouter", "openai/gpt-5", "openai-responses", None),
            ("proxy", "claude-opus-5", "anthropic-messages", None),
        ] {
            let model = json!({"id": id, "provider": provider, "api": api});
            let statuses = if expected.is_some() {
                json!({})
            } else {
                json!({"codex-fast": "fast"})
            };
            footer.apply(&fast_mode_snapshot(model, statuses));
            assert_eq!(footer.fast_mode(), expected, "{provider}/{id}");
        }

        footer.apply(&fast_mode_snapshot(
            Value::Null,
            json!({"codex-fast": "fast"}),
        ));
        assert_eq!(footer.fast_mode(), None);
    }

    #[test]
    fn stats_and_model_from_responses() {
        let mut footer = Footer::default();
        assert_eq!(footer.stats(), "");
        footer.apply(&json!({"type": "response", "command": "get_session_stats", "success": true,
            "data": {"cost": 0.4567, "contextUsage": {"tokens": 60000, "contextWindow": 200000, "percent": 30}}}));
        footer.apply(&json!({"type": "response", "command": "get_state", "success": true,
            "data": {"model": {"id": "claude-opus-5", "provider": "proxy"}, "thinkingLevel": "high"}}));
        assert_eq!(footer.stats(), "cost $0.46");
        assert_eq!(
            footer.current_model(),
            Some((Some("proxy"), "claude-opus-5"))
        );
        assert_eq!(footer.thinking(), Some("high"));
        footer.apply(&json!({"type": "response", "command": "get_session_stats", "success": true,
            "data": {"cost": 0, "contextUsage": {"tokens": null, "contextWindow": 1048576, "percent": null}}}));
        assert_eq!(footer.stats(), "");
        assert_eq!(footer.context_percent(), None);
        assert!(!footer.apply(&json!({"type": "response", "command": "prompt"})));
    }

    // pi fails a command after 30 s: a timed-out get_state cleared the
    // model and thinking levels, and its error showed nowhere.
    #[test]
    fn failed_responses_keep_the_footer() {
        let mut footer = Footer::default();
        footer.apply(&json!({"type": "response", "command": "get_state", "success": true,
            "data": {"model": {"id": "claude-opus-5", "reasoning": false}, "thinkingLevel": "off"}}));
        footer.apply(
            &json!({"type": "response", "command": "get_session_stats", "success": true,
            "data": {"cost": 0.5, "contextUsage": {"contextWindow": 200000, "percent": 30}}}),
        );
        for command in ["get_state", "get_session_stats"] {
            let failed = json!({"type": "response", "command": command, "success": false, "error": "timed out"});
            assert!(!footer.apply(&failed));
        }
        assert_eq!(footer.current_model(), Some((None, "claude-opus-5")));
        assert_eq!(footer.thinking_levels(), ["off"]);
        assert_eq!(footer.stats(), "cost $0.50");
        assert_eq!(footer.context_percent(), Some(30.0));
    }

    #[test]
    fn thinking_levels_follow_the_model_map() {
        let state = |model: Value| {
            json!({"type": "response", "command": "get_state", "success": true,
            "data": {"model": model, "thinkingLevel": "high", "autoCompactionEnabled": true}})
        };
        let mut footer = Footer::default();
        footer.apply(&state(json!({"id": "m", "reasoning": true, "thinkingLevelMap": {"minimal": null, "xhigh": "xhigh"}})));
        assert_eq!(
            footer.thinking_levels(),
            ["off", "low", "medium", "high", "xhigh"]
        );
        assert_eq!(footer.auto_compaction(), Some(true));
        footer.apply(&state(json!({"id": "m", "reasoning": false})));
        assert_eq!(footer.thinking_levels(), ["off"]);
    }

    #[test]
    fn git_branch_reads_head_and_worktree_links() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("main");
        std::fs::create_dir_all(main.join(".git/worktrees/wt")).unwrap();
        std::fs::create_dir_all(main.join("src")).unwrap();
        std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/master\n").unwrap();
        std::fs::write(main.join(".git/worktrees/wt/HEAD"), "0123abcd\n").unwrap();
        let wt = root.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../main/.git/worktrees/wt\n").unwrap();

        assert_eq!(git_branch(&main.join("src")).as_deref(), Some("master"));
        assert_eq!(git_branch(&wt).as_deref(), Some("detached"));
    }

    /// Linux only: macOS file systems reject names that are not UTF-8.
    #[cfg(target_os = "linux")]
    #[test]
    fn git_branch_preserves_path_bytes_in_a_separate_git_directory() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

        let root = tempfile::tempdir().unwrap();
        let work = root.path().join("checkout");
        let metadata = root.path().join(OsStr::from_bytes(b"metadata-\xff "));
        let init = std::process::Command::new("git")
            .args([
                "init",
                "--quiet",
                "--initial-branch=topic",
                "--separate-git-dir",
            ])
            .arg(&metadata)
            .arg(&work)
            .output()
            .unwrap();
        assert!(
            init.status.success(),
            "{}",
            String::from_utf8_lossy(&init.stderr)
        );
        let branch = std::process::Command::new("git")
            .args(["branch", "--show-current"])
            .current_dir(&work)
            .output()
            .unwrap();
        assert!(branch.status.success());
        assert_eq!(branch.stdout, b"topic\n");
        assert_eq!(git_branch(&work).as_deref(), Some("topic"));
    }

    #[test]
    fn late_attach_restores_statuses_and_model_and_accepts_effort_changes() {
        let mut footer = Footer::default();
        footer.apply(&json!({"type": "response", "command": "get_state", "data": {
            "model": {"id": "claude-opus-5", "provider": "proxy"}, "thinkingLevel": "high",
            "extensionStatuses": {"goal": "Goal: \u{1b}[2mship\u{1b}[22m", "bwrap": "bwrap: workspace", "empty": ""}}}));
        assert_eq!(footer.status_line(), None);
        assert_eq!(footer.sandbox_status(), Some("bwrap: workspace"));
        footer.apply(&status("multi-agent-mode", Some("multi-agent: active")));
        assert_eq!(footer.status_line(), None);
        footer.apply(&status("multi-agent-mode", Some("multi-agent: disabled")));
        assert_eq!(
            footer.status_line().as_deref(),
            Some("multi-agent: disabled")
        );
        footer.apply(&status("bwrap", None));
        assert_eq!(footer.sandbox_status(), None);
        assert_eq!(footer.goal(), Some("Goal: ship"));
        assert_eq!(
            footer.model_label().as_deref(),
            Some("(proxy) claude-opus-5")
        );
        assert!(footer.apply(&json!({"type": "thinking_level_changed", "level": "low"})));
        assert_eq!(footer.thinking(), Some("low"));
    }

    #[test]
    fn reply_speed_times_the_whole_request_and_ignores_incomplete_samples() {
        let mut footer = Footer::default();
        let message =
            |stop: &str| json!({"role": "assistant", "stopReason": stop, "usage": {"output": 200}});
        // Attaching mid-request gives no start time, even if a token arrives.
        footer.record_reply(
            &json!({"type": "message_update", "message": message("stop")}),
            500,
        );
        footer.record_reply(
            &json!({"type": "message_end", "message": message("stop")}),
            750,
        );
        assert_eq!(footer.reply_speed(), None);

        // 200 tokens over the 2 s request, though the visible reply streamed
        // only in its last 0.1 s (hidden reasoning came first).
        footer.record_reply(&json!({"type": "model_request_start"}), 1_000);
        footer.record_reply(
            &json!({"type": "message_update", "message": message("stop")}),
            2_900,
        );
        footer.record_reply(
            &json!({"type": "message_end", "message": message("stop")}),
            3_000,
        );
        assert_eq!(footer.reply_speed().as_deref(), Some("100 tok/s"));
        // An aborted reply keeps the last measured speed.
        footer.record_reply(&json!({"type": "model_request_start"}), 4_000);
        footer.record_reply(
            &json!({"type": "message_end", "message": message("aborted")}),
            4_100,
        );
        assert_eq!(footer.reply_speed().as_deref(), Some("100 tok/s"));
    }
}
