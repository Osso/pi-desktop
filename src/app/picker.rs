//! Model, session, fork and tree pickers, model/thinking cycling and the
//! client-side commands `/model`, `/resume [all]`, `/new`, `/fork` and `/tree`
//! (TUI built-ins that pi's RPC prompt does not run).
//!
//! Keys: Ctrl+L models, Ctrl+P next model, Shift+Tab next thinking level.
//! Tab and Shift+Tab are key bindings ([`bind_keys`]) so they win over
//! gpui-kit's focus navigation.
//! In a picker: type to filter, ↑/↓, Enter picks, Esc closes, Tab switches
//! the session list between this project and all projects.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use crate::commands::parse_builtin;
use crate::picker::{
    Picker, PickerItem, PickerKind, SessionScope, VISIBLE_ROWS, fork_items, model_items,
    session_items,
};
use crate::tree::{summary_items, tree_items};

/// The open picker, or one that arrived with a response and opens at the next render.
pub(super) enum PickerState {
    Pending(Picker),
    Open(PickerPanel),
}

actions!(
    pi_desktop,
    [
        CycleThinking,
        ToggleSessionScope,
        QueueFollowUp,
        Dequeue,
        ToggleSidebar,
        ToggleDiff
    ]
);

/// Key contexts: deeper than gpui-kit's `Root`, whose Tab/Shift+Tab move focus.
pub const CHAT_CONTEXT: &str = "PiChat";
const PICKER_CONTEXT: &str = "PiPicker";

/// Shift+Tab cycles thinking levels; Tab in a session picker switches its
/// scope; Alt+Enter queues a follow-up, Alt+Up restores the queue (`app/composer.rs`);
/// Ctrl+B hides or shows the sidebar; Ctrl+D the diff panel (T3 Code's `diff.toggle`).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("shift-tab", CycleThinking, Some(CHAT_CONTEXT)),
        KeyBinding::new("alt-enter", QueueFollowUp, Some(CHAT_CONTEXT)),
        KeyBinding::new("alt-up", Dequeue, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-b", ToggleSidebar, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-d", ToggleDiff, Some(CHAT_CONTEXT)),
        KeyBinding::new("tab", ToggleSessionScope, Some(PICKER_CONTEXT)),
    ]);
}

pub(super) struct PickerPanel {
    picker: Picker,
    filter: Entity<InputState>,
    _subscription: Subscription,
}

impl ChatView {
    /// Run session/model commands handled by this picker.
    pub(super) fn run_builtin(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some((command, argument)) = parse_builtin(text) else {
            return false;
        };
        match command {
            "model" if argument.is_empty() => {
                self.send(json!({"type": "get_available_models"}), cx)
            }
            "model" => self.send(
                json!({"type": "get_available_models", "id": format!("models-query:{argument}")}),
                cx,
            ),
            "resume" if argument.is_empty() => self.list_sessions(SessionScope::Cwd, cx),
            "resume" if argument == "all" => self.list_sessions(SessionScope::All, cx),
            "resume" => {
                let (scope, query) = argument
                    .strip_prefix("all ")
                    .map_or((SessionScope::Cwd, argument), |query| {
                        (SessionScope::All, query)
                    });
                self.list_sessions_filtered(scope, query, cx);
            }
            "new" if argument.is_empty() => {
                self.replace_session(json!({"type": "new_session"}), cx)
            }
            "fork" if argument.is_empty() => self.send(json!({"type": "get_fork_messages"}), cx),
            "tree" if argument.is_empty() => self.send(json!({"type": "get_tree"}), cx),
            _ => return false,
        }
        true
    }
            _ => return false,
        }
        true
    }

    /// Send `switch_session` or `new_session`. pi tears the running turn
    /// down on a session change, so while it works this only explains how to
    /// stop it instead of dropping the run.
    pub(super) fn replace_session(&mut self, command: Value, cx: &mut Context<Self>) {
        if self.main.is_running() {
            self.notice(
                "pi is still working in this session. Stop it (Esc) before switching sessions."
                    .into(),
                true,
                cx,
            );
            return;
        }
        self.send(command, cx);
    }

    /// The request id tells the response which scope it lists.
    pub(super) fn list_sessions(&mut self, scope: SessionScope, cx: &mut Context<Self>) {
        let id = format!("sessions-{}", scope.as_str());
        self.send(
            json!({"type": "list_sessions", "scope": scope.as_str(), "id": id}),
            cx,
        );
    }

    fn list_sessions_filtered(&mut self, scope: SessionScope, query: &str, cx: &mut Context<Self>) {
        let id = format!("sessions-{}-query:{query}", scope.as_str());
        self.send(
            json!({"type": "list_sessions", "scope": scope.as_str(), "id": id}),
            cx,
        );
    }

    /// Window shortcuts for models and thinking; true when handled.
    pub(super) fn on_model_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let m = &keystroke.modifiers;
        match keystroke.key.as_str() {
            "l" if m.control && !m.shift && !m.alt => {
                self.send(json!({"type": "get_available_models"}), cx);
            }
            "p" if m.control && !m.shift && !m.alt => {
                self.send(json!({"type": "cycle_model"}), cx);
            }
            "o" if m.control && !m.shift && !m.alt => self.toggle_all_tools(cx),
            "t" if m.control && !m.shift && !m.alt => self.toggle_all_thinking(cx),
            _ => return false,
        }
        true
    }

    fn toggle_all_tools(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .shown()
            .rows()
            .iter()
            .filter_map(|row| match row {
                crate::transcript::Row::Tool(tool) => Some(tool.id.clone()),
                _ => None,
            })
            .collect();
        let expand = ids.iter().any(|id| !self.expanded.contains(id));
        for id in ids {
            if expand {
                self.expanded.insert(id);
            } else {
                self.expanded.remove(&id);
            }
        }
        cx.notify();
    }

    fn toggle_all_thinking(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .shown()
            .rows()
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row, crate::transcript::Row::Thinking(_)))
            .map(|(ix, _)| format!("thinking:{ix}"))
            .collect();
        let expand = ids.iter().any(|id| !self.expanded.contains(id));
        for id in ids {
            if expand {
                self.expanded.insert(id);
            } else {
                self.expanded.remove(&id);
            }
        }
        cx.notify();
    }

    /// Responses to picker and session commands; false for other events.
    pub(super) fn on_picker_event(&mut self, event: &Value, cx: &mut Context<Self>) -> bool {
        if event["type"] != "response" {
            return false;
        }
        let command = event["command"].as_str().unwrap_or_default();
        if !matches!(
            command,
            "get_available_models"
                | "list_sessions"
                | "set_model"
                | "cycle_model"
                | "cycle_thinking_level"
                | "switch_session"
                | "new_session"
                | "get_fork_messages"
                | "fork"
                | "clone"
                | "clear_queue"
                | "get_tree"
                | "navigate_tree"
                | "abort_branch_summary"
                | "clone"
                | "compact"
                | "export_html"
                | "get_last_assistant_text"
                | "get_session_stats"
                | "get_state"
                | "set_session_name"
                | "set_steering_mode"
                | "set_follow_up_mode"
                | "set_auto_compaction"
                | "set_auto_retry"
                | "set_thinking_level"
        ) {
            return false;
        }
        if command == "navigate_tree" {
            self.summarizing = false;
        }
        if event["success"] != true {
            let error = event["error"].as_str().unwrap_or("unknown error");
            self.notice(format!("{command} failed: {error}"), true, cx);
            return true;
        }
        let data = &event["data"];
        if command == "get_state" && event["id"] == "settings" {
            let current_steering = data["steeringMode"].as_str().unwrap_or("all");
            let current_follow_up = data["followUpMode"].as_str().unwrap_or("one-at-a-time");
            let auto_compact = data["autoCompactionEnabled"].as_bool().unwrap_or(true);
            let mut items = vec![
                PickerItem {
                    label: format!("Steering mode: {current_steering}"),
                    detail: "Switch between all and one-at-a-time".into(),
                    command: json!({"type": "set_steering_mode", "mode": if current_steering == "all" { "one-at-a-time" } else { "all" }}),
                },
                PickerItem {
                    label: format!("Follow-up mode: {current_follow_up}"),
                    detail: "Switch between all and one-at-a-time".into(),
                    command: json!({"type": "set_follow_up_mode", "mode": if current_follow_up == "all" { "one-at-a-time" } else { "all" }}),
                },
                PickerItem {
                    label: format!(
                        "Automatic compaction: {}",
                        if auto_compact { "on" } else { "off" }
                    ),
                    detail: "Toggle automatic context compaction".into(),
                    command: json!({"type": "set_auto_compaction", "enabled": !auto_compact}),
                },
                PickerItem {
                    label: "Auto-retry: enable".into(),
                    detail: "Turn on retries for transient errors".into(),
                    command: json!({"type": "set_auto_retry", "enabled": true}),
                },
                PickerItem {
                    label: "Auto-retry: disable".into(),
                    detail: "Turn off retries for transient errors".into(),
                    command: json!({"type": "set_auto_retry", "enabled": false}),
                },
            ];
            for level in [
                "off", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
            ] {
                items.push(PickerItem {
                    label: format!("Thinking level: {level}"),
                    detail: "Set reasoning depth".into(),
                    command: json!({"type": "set_thinking_level", "level": level}),
                });
            }
            self.picker = Some(PickerState::Pending(Picker::new(
                PickerKind::Settings,
                items,
                None,
            )));
            return true;
        }
        match command {
            "get_available_models" => {
                let models = data["models"].as_array().map(Vec::as_slice);
                let (items, current) =
                    model_items(models.unwrap_or_default(), self.footer.model_id());
                let mut picker = Picker::new(PickerKind::Model, items, current);
                if let Some(query) = event["id"]
                    .as_str()
                    .and_then(|id| id.strip_prefix("models-query:"))
                {
                    picker.set_query(query);
                }
                self.picker = Some(PickerState::Pending(picker));
            }
            "list_sessions" if event["id"] == super::sidebar::SESSIONS_REQUEST => {
                self.sessions = data["sessions"].as_array().cloned().unwrap_or_default();
            }
            "list_sessions" => {
                let request_id = event["id"].as_str().unwrap_or_default();
                let scope = if request_id.starts_with("sessions-all") {
                    SessionScope::All
                } else {
                    SessionScope::Cwd
                };
                let query = request_id
                    .split_once("-query:")
                    .map(|(_, query)| query)
                    .unwrap_or_default();
                let sessions = data["sessions"].as_array().map(Vec::as_slice);
                let items = session_items(sessions.unwrap_or_default(), self.footer.session_file());
                let mut picker = Picker::new(PickerKind::Session(scope), items, None);
                picker.set_query(query);
                self.picker = Some(PickerState::Pending(picker));
            }
            "get_fork_messages" => {
                let messages = data["messages"].as_array().map(Vec::as_slice);
                let picker = Picker::new(
                    PickerKind::Fork,
                    fork_items(messages.unwrap_or_default()),
                    None,
                );
                self.picker = Some(PickerState::Pending(picker));
            }
            "get_tree" => {
                let tree = data["tree"].as_array().map(Vec::as_slice);
                let (items, current) =
                    tree_items(tree.unwrap_or_default(), data["leafId"].as_str());
                if items.is_empty() {
                    self.notice("No entries in session".into(), false, cx);
                } else {
                    let summary_prompt = data["branchSummarySkipPrompt"] != true;
                    let picker = Picker::new(PickerKind::Tree { summary_prompt }, items, current);
                    self.picker = Some(PickerState::Pending(picker));
                }
            }
            "navigate_tree" if data["aborted"] == true => {
                // As in the TUI, the tree opens again to pick another point.
                self.notice("Branch summarization cancelled".into(), false, cx);
                self.send(json!({"type": "get_tree"}), cx);
            }
            "navigate_tree" if data["cancelled"] == true => {
                self.notice("Navigation cancelled by an extension".into(), false, cx);
            }
            "navigate_tree" => {
                // As in the TUI, a picked user message returns to the composer for editing.
                self.restore_to_composer(
                    data["editorText"].as_str().unwrap_or_default().to_owned(),
                );
                self.reload_session(cx);
            }
            "abort_branch_summary" => {}
            "clear_queue" => {
                let texts = data["steering"]
                    .as_array()
                    .into_iter()
                    .chain(data["followUp"].as_array())
                    .flatten();
                let restored: Vec<&str> = texts.filter_map(Value::as_str).collect();
                self.restore_to_composer(restored.join("\n\n"));
            }
            "switch_session" | "new_session" | "fork" | "clone" if data["cancelled"] == true => {
                self.notice("Session change cancelled by an extension".into(), false, cx);
            }
            "fork" => {
                // As in the TUI, the forked-from message returns to the composer for editing.
                self.restore_to_composer(data["text"].as_str().unwrap_or_default().to_owned());
                self.reload_session(cx);
            }
            "switch_session" | "new_session" | "clone" => self.reload_session(cx),
            "set_steering_mode"
            | "set_follow_up_mode"
            | "set_auto_compaction"
            | "set_auto_retry"
            | "set_thinking_level" => {
                self.run_builtin("/settings", cx);
            }
            _ => self.send(json!({"type": "get_state"}), cx),
        }
        true
    }

    /// After a session switch: reload the transcript, agents and footer.
    fn reload_session(&mut self, cx: &mut Context<Self>) {
        self.select_main(cx);
        self.collapse_thinking();
        self.send(json!({"type": "get_messages"}), cx);
        self.send(json!({"type": "get_agents"}), cx);
        self.refresh_footer(cx);
        self.refresh_sessions(cx);
    }

    /// Open a picker that arrived with a response; needs the window for its filter input.
    pub(super) fn sync_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(PickerState::Pending(_)) = self.picker
            && let Some(PickerState::Pending(picker)) = self.picker.take()
        {
            self.open_picker(picker, window, cx);
        }
    }

    fn open_picker(&mut self, picker: Picker, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match picker.kind {
            PickerKind::TreeInstructions => "Instructions for the summary",
            _ => "Filter",
        };
        let query = picker.query().to_owned();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        if !query.is_empty() {
            filter.update(cx, |input, cx| input.set_value(query, window, cx));
        }
        let subscription = cx.subscribe_in(
            &filter,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    if let Some(PickerState::Open(panel)) = this.picker.as_mut() {
                        panel.picker.set_query(&query);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.choose_picked(window, cx),
                _ => {}
            },
        );
        filter.update(cx, |input, cx| input.focus(window, cx));
        self.picker = Some(PickerState::Open(PickerPanel {
            picker,
            filter,
            _subscription: subscription,
        }));
        cx.notify();
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn choose_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PickerState::Open(panel)) = self.picker.as_ref() else {
            return;
        };
        let kind = panel.picker.kind;
        let query = panel.picker.query().trim().to_owned();
        let Some(mut command) = panel.picker.chosen().map(|item| item.command.clone()) else {
            return;
        };
        self.close_picker(window, cx);
        match kind {
            PickerKind::TreeSummary if command.get("customInstructions").is_some() => {
                let item = PickerItem {
                    label: "Summarize with these instructions".into(),
                    detail: "Type them above, then Enter".into(),
                    command,
                };
                let picker = Picker::new(PickerKind::TreeInstructions, vec![item], None);
                self.open_picker(picker, window, cx);
            }
            PickerKind::TreeInstructions => {
                command["customInstructions"] = json!(query);
                self.navigate_tree(command, cx);
            }
            _ if command.is_null() => self.notice("Already at this point".into(), false, cx),
            PickerKind::Tree {
                summary_prompt: true,
            } => {
                let entry_id = command["entryId"].as_str().unwrap_or_default();
                let picker = Picker::new(PickerKind::TreeSummary, summary_items(entry_id), None);
                self.open_picker(picker, window, cx);
            }
            PickerKind::Tree { .. } | PickerKind::TreeSummary => self.navigate_tree(command, cx),
            PickerKind::Session(_) => self.replace_session(command, cx),
            _ => self.send(command, cx),
        }
    }

    /// Move in the tree. Navigation stops a running turn, so queued messages
    /// first return to the composer, as in the TUI.
    fn navigate_tree(&mut self, command: Value, cx: &mut Context<Self>) {
        if !self.queue.is_empty() {
            self.send(json!({"type": "clear_queue"}), cx);
        }
        if command["summarize"] == true {
            self.summarizing = true;
            self.notice("Summarizing branch… (Esc cancels)".into(), false, cx);
        }
        self.send(command, cx);
    }

    fn on_picker_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PickerState::Open(panel)) = self.picker.as_mut() else {
            return;
        };
        match event.keystroke.key.as_str() {
            "escape" => self.close_picker(window, cx),
            "up" => panel.picker.move_selection(false),
            "down" => panel.picker.move_selection(true),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn cycle_thinking(
        &mut self,
        _: &CycleThinking,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send(json!({"type": "cycle_thinking_level"}), cx);
    }

    fn toggle_session_scope(
        &mut self,
        _: &ToggleSessionScope,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(PickerState::Open(panel)) = &self.picker
            && let PickerKind::Session(scope) = panel.picker.kind
        {
            self.list_sessions(scope.toggled(), cx);
        }
    }

    pub(super) fn render_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(PickerState::Open(panel)) = self.picker.as_ref() else {
            return None;
        };
        let theme = cx.theme();
        let filtered = panel.picker.filtered();
        let selected = panel.picker.selected();
        // Tree gutters line up only in a monospace font.
        let mono = matches!(panel.picker.kind, PickerKind::Tree { .. });
        // Keep the selection inside the visible window of rows.
        let first = selected.saturating_sub(VISIBLE_ROWS - 1);
        let rows = filtered
            .iter()
            .enumerate()
            .skip(first)
            .take(VISIBLE_ROWS)
            .map(|(ix, item)| {
                div()
                    .id(("picker-row", ix))
                    .px_2()
                    .py_1p5()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .when(ix == selected, |el| {
                        el.bg(theme.accent).text_color(theme.accent_foreground)
                    })
                    .when(ix != selected, |el| {
                        el.hover(|el| el.bg(theme.accent.opacity(0.5)))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(PickerState::Open(panel)) = this.picker.as_mut() {
                            panel.picker.select(ix);
                        }
                        this.choose_picked(window, cx);
                    }))
                    .child(
                        div()
                            .truncate()
                            .when(mono, |el| el.font_family(theme.mono_font_family.clone()))
                            .child(item.label.clone()),
                    )
                    .when(!item.detail.is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(item.detail.clone()),
                        )
                    })
            });
        let count = format!("{} of {}", filtered.len().min(selected + 1), filtered.len());
        let keys = match panel.picker.kind {
            PickerKind::Session(_) => {
                "↑↓ move  ·  Enter or click open  ·  Tab all projects  ·  Esc close"
            }
            _ => "↑↓ move  ·  Enter or click pick  ·  Esc close",
        };
        Some(
            super::header::panel(cx)
                .key_context(PICKER_CONTEXT)
                .on_action(cx.listener(Self::toggle_session_scope))
                .capture_key_down(cx.listener(Self::on_picker_key))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(panel.picker.title()),
                )
                .child(Input::new(&panel.filter))
                .child(v_flex().gap_px().children(rows))
                .child(
                    h_flex()
                        .justify_between()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(keys)
                        .child(count),
                )
                .into_any_element(),
        )
    }
}
