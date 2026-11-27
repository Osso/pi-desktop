//! Model, session, directory and tree pickers, model/thinking cycling and the
//! client-side commands `/model`, `/resume [all]`, `/new`, `/fork` and `/tree`
//! (TUI built-ins that pi's RPC prompt does not run).
//!
//! The server rejects RPC commands that change the session's identity
//! (`new_session`, `switch_session`, `fork`, `clone`): `/new` and `/resume`
//! start or open sessions through the machine (`app/hosts.rs`); `/fork` and
//! `/clone` have no server mapping yet and say so.
//!
//! Keys: Ctrl+M models, Ctrl+P next model, Shift+Tab next thinking level.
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
    Listed, Picker, PickerItem, PickerKind, SessionScope, VISIBLE_ROWS, directory_items,
    model_items, session_items,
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
        ToggleDiff,
        ExternalEditor,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        NewSession,
        NextRunning,
        PreviousRunning,
        NextQuestion,
        AllSessions,
        ToggleSettings
    ]
);

/// Key contexts: deeper than gpui-kit's `Root`, whose Tab/Shift+Tab move focus.
pub const CHAT_CONTEXT: &str = "PiChat";
const PICKER_CONTEXT: &str = "PiPicker";

/// Shift+Tab cycles thinking levels; Tab in a session picker switches its
/// scope; Alt+Enter queues a follow-up, Alt+Up restores the queue (`app/composer.rs`);
/// Ctrl+B hides or shows the sidebar; Ctrl+D toggles the diff panel; Ctrl+G opens the editor;
/// Ctrl+= / Ctrl+- / Ctrl+0 zoom the text; Ctrl+N starts a session; Ctrl+PageDown /
/// Ctrl+PageUp step through running sessions (Ctrl+1-9: `app/sidebar.rs`); Ctrl+I opens
/// the next inbox question; Ctrl+L lists every machine's sessions.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("shift-tab", CycleThinking, Some(CHAT_CONTEXT)),
        KeyBinding::new("alt-enter", QueueFollowUp, Some(CHAT_CONTEXT)),
        KeyBinding::new("alt-up", Dequeue, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-b", ToggleSidebar, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-d", ToggleDiff, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-g", ExternalEditor, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-=", ZoomIn, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-+", ZoomIn, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl--", ZoomOut, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-0", ZoomReset, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-n", NewSession, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-pagedown", NextRunning, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-pageup", PreviousRunning, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-i", NextQuestion, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-l", AllSessions, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-,", ToggleSettings, Some(CHAT_CONTEXT)),
        KeyBinding::new("tab", ToggleSessionScope, Some(PICKER_CONTEXT)),
    ]);
}

/// `/fork` creates another session from this one; the server starts only new
/// or resumed sessions so far.
pub(super) const NO_FORK: &str = "/fork and /clone are not available for server sessions yet: pi server starts only new or resumed sessions. Use /new, or /tree to move within this session.";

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
            "model" => self.request_model_picker(argument, cx),
            "resume" => self.request_session_picker(argument),
            "new" if argument.is_empty() => {
                self.new_session_here(cx);
            }
            "fork" => self.notice(NO_FORK.into(), true, cx),
            "tree" if argument.is_empty() => self.send(json!({"type": "get_tree"}), cx),
            "settings" if argument.is_empty() => {
                self.view = super::View::Settings;
                self.send(json!({"type": "get_state"}), cx);
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    pub(super) fn request_model_picker(&mut self, query: &str, cx: &mut Context<Self>) {
        let mut request = json!({"type": "get_available_models"});
        if !query.is_empty() {
            request["id"] = json!(format!("models-query:{query}"));
        }
        self.send_or_start(request, cx);
    }

    /// Send to the open session; with none open, start one here and send it there.
    fn send_or_start(&mut self, command: Value, cx: &mut Context<Self>) {
        match self.selected {
            Some(_) => self.send(command, cx),
            None => self.start_with_command(command, cx),
        }
    }

    fn request_session_picker(&mut self, query: &str) {
        let (scope, filter) = match query {
            "all" => (SessionScope::All, ""),
            query => query
                .strip_prefix("all ")
                .map_or((SessionScope::Cwd, query), |filter| {
                    (SessionScope::All, filter)
                }),
        };
        self.open_session_picker(scope, filter);
    }

    /// Sessions from the machines' lists: `Cwd` is the open session's
    /// project on its machine, `All` every machine.
    pub(super) fn open_session_picker(&mut self, scope: SessionScope, query: &str) {
        let here = self
            .selected
            .as_ref()
            .map(|s| s.host)
            .or_else(|| self.local_host());
        let cwd = self.session_cwd();
        let listed: Vec<Listed> = self
            .hosts
            .list
            .iter()
            .enumerate()
            .filter(|(ix, _)| scope == SessionScope::All || Some(*ix) == here)
            .flat_map(|(ix, host)| {
                host.sessions.iter().map(move |session| Listed {
                    host: ix,
                    machine: &host.host_id,
                    session,
                })
            })
            .filter(|l| scope == SessionScope::All || l.session.cwd == cwd)
            .collect();
        let current = self
            .selected
            .as_ref()
            .map(|s| (s.host, s.session_id.as_str()));
        let items = session_items(&listed, current, super::sidebar::unix_now());
        let mut picker = Picker::new(PickerKind::Session(scope), items, None);
        picker.set_query(query);
        self.view = super::View::Transcript;
        self.picker = Some(PickerState::Pending(picker));
    }

    /// The directory picker for a new session on machine `ix`: its known
    /// projects, or a typed path.
    /// Ctrl+N: choose the new session's project on the open session's
    /// machine, else this one.
    pub(super) fn pick_new_session_project(&mut self, cx: &mut Context<Self>) {
        let host = self.selected.as_ref().map(|s| s.host).or(self.local_host());
        match host {
            Some(ix) => self.open_directory_picker(ix, cx),
            None => {
                let why = self.hosts.require_hub().err().unwrap_or_else(|| {
                    "This computer is not among the hub's machines: use a machine's New session button in the sidebar.".to_owned()
                });
                self.notice(why, true, cx);
            }
        }
    }

    pub(super) fn open_directory_picker(&mut self, ix: usize, cx: &mut Context<Self>) {
        let host = &self.hosts.list[ix];
        let mut dirs: Vec<String> = Vec::new();
        if host.local {
            dirs.push(super::hosts::app_cwd());
        }
        for session in &host.sessions {
            if !session.cwd.is_empty() && !dirs.contains(&session.cwd) {
                dirs.push(session.cwd.clone());
            }
        }
        let picker = Picker::new(
            PickerKind::Directory { host: ix },
            directory_items(ix, &dirs),
            None,
        );
        self.view = super::View::Transcript;
        self.picker = Some(PickerState::Pending(picker));
        cx.notify();
    }

    /// Window shortcuts for models and thinking; true when handled.
    pub(super) fn on_model_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let m = &keystroke.modifiers;
        match keystroke.key.as_str() {
            // Ctrl+M (Ctrl+L lists sessions); with no session open it starts one for the model.
            "m" if m.control && !m.shift && !m.alt => self.request_model_picker("", cx),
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
        if !is_picker_response(command) {
            return false;
        }
        if event["success"] != true {
            let error = event["error"].as_str().unwrap_or("unknown error");
            self.notice(format!("{command} failed: {error}"), true, cx);
            return true;
        }
        if command == "set_auto_retry" {
            self.footer
                .set_auto_retry(event["id"] == "settings-auto-retry-on");
            cx.notify();
            return true;
        }
        if command == "navigate_tree" {
            self.summarizing = false;
        }
        let data = &event["data"];
        self.dispatch_picker_response(command, event, data, cx);
        true
    }

    fn dispatch_picker_response(
        &mut self,
        command: &str,
        event: &Value,
        data: &Value,
        cx: &mut Context<Self>,
    ) {
        match command {
            "get_available_models" => self.open_model_picker(event, data),
            "get_tree" => self.open_tree_picker(data, cx),
            "navigate_tree" => self.handle_tree_navigation(data, cx),
            "clear_queue" => self.restore_queued_messages(data),
            "abort_branch_summary" => {}
            _ => self.send(json!({"type": "get_state"}), cx),
        }
    }

    fn open_model_picker(&mut self, event: &Value, data: &Value) {
        let models = data["models"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let (items, current) = model_items(models, self.footer.model_id());
        let mut picker = Picker::new(PickerKind::Model, items, current);
        if let Some(query) = event["id"]
            .as_str()
            .and_then(|id| id.strip_prefix("models-query:"))
        {
            picker.set_query(query);
        }
        self.view = super::View::Transcript;
        self.picker = Some(PickerState::Pending(picker));
    }

    fn open_tree_picker(&mut self, data: &Value, cx: &mut Context<Self>) {
        let tree = data["tree"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let (items, current) = tree_items(tree, data["leafId"].as_str());
        if items.is_empty() {
            self.notice("No entries in session".into(), false, cx);
            return;
        }
        let summary_prompt = data["branchSummarySkipPrompt"] != true;
        let picker = Picker::new(PickerKind::Tree { summary_prompt }, items, current);
        self.view = super::View::Transcript;
        self.picker = Some(PickerState::Pending(picker));
    }

    fn handle_tree_navigation(&mut self, data: &Value, cx: &mut Context<Self>) {
        if data["aborted"] == true {
            self.notice("Branch summarization cancelled".into(), false, cx);
            self.send(json!({"type": "get_tree"}), cx);
        } else if data["cancelled"] == true {
            self.notice("Navigation cancelled by an extension".into(), false, cx);
        } else {
            self.restore_to_composer(data["editorText"].as_str().unwrap_or_default().to_owned());
            self.reload_session(cx);
        }
    }

    fn restore_queued_messages(&mut self, data: &Value) {
        let texts = data["steering"]
            .as_array()
            .into_iter()
            .chain(data["followUp"].as_array())
            .flatten();
        let restored: Vec<&str> = texts.filter_map(Value::as_str).collect();
        self.restore_to_composer(restored.join("\n\n"));
    }

    /// After opening a session or moving in its tree: reload the
    /// transcript, agents and footer.
    pub(super) fn reload_session(&mut self, cx: &mut Context<Self>) {
        self.select_main(cx);
        self.collapse_thinking();
        if self.loading {
            self.awaiting = vec![
                "get_entries",
                "get_messages",
                "get_agents",
                "get_state",
                "get_session_stats",
            ];
        }
        // Status lines first: the history load places them among the
        // messages. pi may answer two commands out of order, so the history
        // is asked for once the entries are in (`apply_rpc`).
        self.send(
            json!({"type": "get_entries", "customType": "supervisor-status"}),
            cx,
        );
        self.send(json!({"type": "get_agents"}), cx);
        self.refresh_footer(cx);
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
        let chosen = panel.picker.chosen().map(|item| item.command.clone());
        if let PickerKind::Directory { host } = kind {
            // A typed path that matches no project starts there.
            let cwd = match &chosen {
                Some(command) => command["cwd"].as_str().unwrap_or_default().to_owned(),
                None => query,
            };
            if !cwd.is_empty() {
                self.close_picker(window, cx);
                self.new_session(host, &cwd, cx);
            }
            return;
        }
        let Some(mut command) = chosen else {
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
            PickerKind::Session(_) => {
                let host = command["host"].as_u64().unwrap_or_default() as usize;
                let session_id = command["sessionId"].as_str().unwrap_or_default();
                self.open_session(host, session_id, cx);
            }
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
            let query = panel.picker.query().to_owned();
            self.open_session_picker(scope.toggled(), &query);
            cx.notify();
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
            PickerKind::Session(_) => "↑↓ move  ·  Enter or click open  ·  Tab scope  ·  Esc close",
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

fn is_picker_response(command: &str) -> bool {
    [
        "get_available_models",
        "set_model",
        "cycle_model",
        "cycle_thinking_level",
        "clear_queue",
        "get_tree",
        "navigate_tree",
        "abort_branch_summary",
        "get_state",
        "set_auto_retry",
    ]
    .contains(&command)
}
