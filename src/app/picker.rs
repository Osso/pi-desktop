//! Model, session, directory and tree pickers, model/thinking cycling and the
//! client-side commands `/model`, `/resume [all]`, `/new`, `/fork` and `/tree`
//! (TUI built-ins that pi's RPC prompt does not run).
//!
//! The server rejects RPC commands that change the session's identity
//! (`new_session`, `switch_session`, `fork`, `clone`): `/new` and `/resume`
//! start or open sessions through the machine (`app/hosts.rs`); `/fork` and
//! `/clone` start separate workers through the outer server commands.
//!
//! Keys: Ctrl+M models, Ctrl+P next model, Shift+Ctrl+P previous model,
//! Shift+Tab next thinking level.
//! Tab and Shift+Tab are key bindings ([`bind_keys`]) so they win over
//! gpui-kit's focus navigation.
//! In a picker: type to filter, ↑/↓, Enter picks, Esc closes, Tab switches
//! the session list between this project and all projects.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::{ChatView, rpx};
use crate::picker::{
    Listed, Picker, PickerItem, PickerKind, SessionScope, model_items, session_items,
};
use crate::theme::tokens;
use crate::tree::{summary_items, tree_items};

/// Request id of the double-Esc `get_tree`.
const USER_ONLY_TREE: &str = "tree-user-only";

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
        BackgroundTool,
        ToggleDiff,
        ExternalEditor,
        ZoomIn,
        ZoomOut,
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
/// Ctrl+B moves the running tool call to a background job (the TUI's `app.tool.background`);
/// Ctrl+Shift+B hides or shows the sidebar; Ctrl+D toggles the diff panel; Ctrl+G opens the editor;
/// Ctrl+= / Ctrl+- zoom the text (Ctrl+0 is the Supervisor); Ctrl+N opens the New session page; Ctrl+PageDown /
/// Ctrl+PageUp step through running sessions (Ctrl+1-9: `app/sidebar.rs`); Ctrl+I opens
/// the next inbox question; Ctrl+L lists every machine's sessions.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("shift-tab", CycleThinking, Some(CHAT_CONTEXT)),
        KeyBinding::new("alt-enter", QueueFollowUp, Some(CHAT_CONTEXT)),
        KeyBinding::new("alt-up", Dequeue, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-b", BackgroundTool, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-shift-b", ToggleSidebar, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-d", ToggleDiff, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-g", ExternalEditor, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-=", ZoomIn, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-+", ZoomIn, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl--", ZoomOut, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-n", NewSession, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-pagedown", NextRunning, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-pageup", PreviousRunning, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-i", NextQuestion, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-l", AllSessions, Some(CHAT_CONTEXT)),
        KeyBinding::new("ctrl-,", ToggleSettings, Some(CHAT_CONTEXT)),
        KeyBinding::new("tab", ToggleSessionScope, Some(PICKER_CONTEXT)),
    ]);
}

pub(super) struct PickerPanel {
    picker: Picker,
    filter: Entity<InputState>,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

impl ChatView {
    /// The open picker's rows, as shown.
    #[cfg(test)]
    pub(super) fn picker_labels(&self) -> Vec<String> {
        let picker = match self.picker.as_ref() {
            Some(PickerState::Pending(picker)) => picker,
            Some(PickerState::Open(panel)) => &panel.picker,
            None => return Vec::new(),
        };
        picker.filtered().map(|(_, i)| i.label.clone()).collect()
    }

    /// Run session/model commands handled by this picker.
    pub(super) fn run_picker_command(
        &mut self,
        command: &str,
        argument: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        match command {
            "model" => self.request_composer_model_picker(argument, cx),
            "resume" => self.request_session_picker(argument),
            "new" if argument.is_empty() => {
                let started = self.queue_new_session_here();
                self.after_request(started, cx);
            }
            "fork" => self.send(json!({"type": "get_fork_messages"}), cx),
            "clone" => self.branch_session(None, cx),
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

    /// Double Esc on an empty, idle composer: the tree with only the user
    /// messages, to roll back to one (the TUI's default `doubleEscapeAction`).
    pub(super) fn request_rollback_picker(&mut self, cx: &mut Context<Self>) {
        self.send(json!({"type": "get_tree", "id": USER_ONLY_TREE}), cx);
    }

    pub(super) fn request_model_picker(&mut self, query: &str, cx: &mut Context<Self>) {
        let mut request = json!({"type": "get_available_models"});
        if !query.is_empty() {
            request["id"] = json!(format!("models-query:{query}"));
        }
        self.send_or_start(request, cx);
    }

    pub(super) fn request_composer_model_picker(&mut self, query: &str, cx: &mut Context<Self>) {
        let Some(agent) = &self.child else {
            self.request_model_picker(query, cx);
            return;
        };
        let id = format!("{}{}", super::row_menu::AGENT_MODELS_PREFIX, agent.id);
        let request_id = if query.is_empty() {
            id
        } else {
            format!("{id}:{query}")
        };
        let request = json!({"type": "get_available_models", "id": request_id});
        self.send_or_start(request, cx);
    }

    /// Send to the open session; with none open, start one here and send it there.
    fn send_or_start(&mut self, command: Value, cx: &mut Context<Self>) {
        match self.selected {
            Some(_) => self.send(command, cx),
            None => {
                let started = self.queue_start_with_command(command);
                self.after_request(started, cx);
            }
        }
    }

    fn request_session_picker(&mut self, query: &str) {
        let (first, rest) = query.split_once(char::is_whitespace).unwrap_or((query, ""));
        let (scope, filter) = match first {
            "all" => (SessionScope::All, rest),
            _ => (SessionScope::Cwd, query),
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
        let listed = self
            .hosts
            .list
            .iter()
            .enumerate()
            .filter(|(ix, _)| scope == SessionScope::All || Some(*ix) == here)
            .flat_map(|(ix, host)| {
                host.sessions.iter().map(move |session| Listed {
                    host: ix,
                    machine: &host.label,
                    session,
                })
            })
            .filter(|l| scope == SessionScope::All || l.session.cwd == cwd);
        let current = self
            .selected
            .as_ref()
            .map(|s| (s.host, s.session_id.as_str()));
        let items = session_items(listed, current, super::sidebar::unix_now());
        let mut picker = Picker::new(PickerKind::Session(scope), items, None);
        picker.set_query(query);
        self.view = super::View::Transcript;
        self.picker = Some(PickerState::Pending(picker));
    }

    /// Window shortcuts for models and thinking; true when handled.
    pub(super) fn on_model_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let m = &keystroke.modifiers;
        match keystroke.key.as_str() {
            // Ctrl+M (Ctrl+L lists sessions); with no session open it starts one for the model.
            "m" if m.control && !m.shift && !m.alt => {
                self.request_composer_model_picker("", cx);
            }
            "p" if m.control && !m.alt => {
                if self.child.is_some() {
                    self.request_composer_model_picker("", cx);
                } else if m.shift {
                    self.send(json!({"type": "cycle_model", "direction": "backward"}), cx);
                } else {
                    self.send(json!({"type": "cycle_model"}), cx);
                }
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
        self.toggle_all_expanded(ids, cx);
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
        self.toggle_all_expanded(ids, cx);
    }

    /// Expand all of `ids`, or collapse them when all are expanded already.
    fn toggle_all_expanded(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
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
        if command == "get_tree" && self.on_message_rollback(event, cx) {
            return true;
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
            "get_available_models" => self.open_model_picker(event, data, cx),
            "get_tree" => self.open_tree_picker(event, data, cx),
            "get_fork_messages" => self.open_fork_picker(data, cx),
            "navigate_tree" => self.handle_tree_navigation(data, cx),
            "clear_queue" => self.restore_to_composer(super::composer::queued_text(data)),
            "abort_branch_summary" => {}
            _ => self.send(json!({"type": "get_state"}), cx),
        }
    }

    fn open_model_picker(&mut self, event: &Value, data: &Value, cx: &mut Context<Self>) {
        let Some(models) = data["models"].as_array() else {
            self.notice(
                "get_available_models returned no models array".into(),
                true,
                cx,
            );
            return;
        };
        let (agent, query) = model_picker_target(event["id"].as_str().unwrap_or_default());
        let current = match agent {
            Some(id) => self
                .agents
                .get(id)
                .and_then(|a| a.model.as_deref())
                .map(|model| {
                    model
                        .split_once('/')
                        .map_or((None, model), |(provider, id)| (Some(provider), id))
                }),
            None => self.footer.current_model(),
        };
        let (mut items, current) = model_items(models, current);
        if let Some(id) = agent {
            for item in &mut items {
                item.command = super::agents::set_agent_model_command(id, &item.command);
            }
        }
        let mut picker = Picker::new(PickerKind::Model, items, current);
        picker.set_query(query);
        self.view = super::View::Transcript;
        self.picker = Some(PickerState::Pending(picker));
    }

    fn open_fork_picker(&mut self, data: &Value, cx: &mut Context<Self>) {
        let items: Vec<_> = data["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|message| {
                let entry_id = message["entryId"].as_str()?;
                let text = message["text"].as_str()?;
                Some(PickerItem {
                    label: text.to_owned(),
                    detail: String::new(),
                    command: json!({"entryId": entry_id}),
                })
            })
            .collect();
        if items.is_empty() {
            self.notice("No user messages to fork".into(), false, cx);
            return;
        }
        self.view = super::View::Transcript;
        self.picker = Some(PickerState::Pending(Picker::new(
            PickerKind::Fork,
            items,
            None,
        )));
    }

    fn branch_session(&mut self, entry_id: Option<&str>, cx: &mut Context<Self>) {
        let Some(selected) = &self.selected else {
            self.notice("Open a session first".into(), true, cx);
            return;
        };
        let result = self
            .hosts
            .branch_session(selected.host, &selected.session_id, entry_id);
        self.after_request(result, cx);
    }

    fn open_tree_picker(&mut self, event: &Value, data: &Value, cx: &mut Context<Self>) {
        let user_only = event["id"] == USER_ONLY_TREE;
        let rows = crate::tree_wire::with_tree(&data["tree"], |tree| {
            tree_items(tree, data["leafId"].as_str(), user_only)
        });
        let (items, current) = match rows {
            Ok(rows) => rows,
            Err(error) => {
                self.notice(format!("Cannot open session tree: {error}"), true, cx);
                return;
            }
        };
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

    /// After moving in the tree, fetch status entries before replacing history.
    fn reload_session(&mut self, cx: &mut Context<Self>) {
        self.select_main(cx);
        self.collapse_thinking();
        self.request_status_entries(None, cx);
        self.refresh_session_metadata(cx);
    }

    pub(super) fn request_status_entries(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let mut command = json!({"type": "get_entries", "customType": "supervisor-status"});
        if let Some(id) = id {
            command["id"] = json!(id);
            self.send_attach_read(command, cx);
        } else {
            self.send(command, cx);
        }
    }

    pub(super) fn refresh_session_metadata(&mut self, cx: &mut Context<Self>) {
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
        let query = picker.query();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        if !query.is_empty() {
            filter.update(cx, |input, cx| input.set_value(query, window, cx));
        }
        let subscription = cx.subscribe_in(
            &filter,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if let Some(PickerState::Open(panel)) = this.picker.as_mut() {
                        panel.picker.set_query(&input.read(cx).value());
                        panel.scroll.scroll_to_item(0);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.choose_picked(window, cx),
                _ => {}
            },
        );
        filter.update(cx, |input, cx| input.focus(window, cx));
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(picker.selected());
        self.picker = Some(PickerState::Open(PickerPanel {
            picker,
            filter,
            scroll,
            _subscription: subscription,
        }));
        cx.notify();
    }

    pub(super) fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn choose_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(PickerState::Open(panel)) = self.picker.as_ref() else {
            return;
        };
        let kind = panel.picker.kind;
        let Some(item) = panel.picker.chosen() else {
            return;
        };
        let mut command = item.command.clone();
        if kind == PickerKind::TreeInstructions {
            command["customInstructions"] = json!(panel.picker.query().trim());
        }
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
            _ if command.is_null() => self.notice("Already at this point".into(), false, cx),
            PickerKind::Fork => {
                if let Some(entry_id) = command["entryId"].as_str() {
                    self.branch_session(Some(entry_id), cx);
                }
            }
            PickerKind::Tree { summary_prompt } => {
                if command["type"] == "edit_compaction_summary" {
                    self.start_summary_edit(&command, cx);
                } else if let Some(id) = command["entryId"].as_str() {
                    self.choose_tree_target(id, summary_prompt, cx);
                }
            }
            PickerKind::TreeSummary | PickerKind::TreeInstructions => {
                self.navigate_tree(command, cx)
            }
            PickerKind::Session(_) => {
                let host = command["host"].as_u64().unwrap_or_default() as usize;
                let session_id = command["sessionId"].as_str().unwrap_or_default();
                self.open_session(host, session_id, cx);
            }
            _ => self.send(command, cx),
        }
    }

    pub(super) fn choose_tree_target(
        &mut self,
        entry_id: &str,
        summary_prompt: bool,
        cx: &mut Context<Self>,
    ) {
        if summary_prompt {
            self.picker = Some(PickerState::Pending(Picker::new(
                PickerKind::TreeSummary,
                summary_items(entry_id),
                None,
            )));
            cx.notify();
        } else {
            self.navigate_tree(json!({"type": "navigate_tree", "entryId": entry_id}), cx);
        }
    }

    /// Move in the tree. Navigation stops a running turn, so queued messages
    /// first return to the composer, as in the TUI.
    fn navigate_tree(&mut self, command: Value, cx: &mut Context<Self>) {
        if !self.queue.is_empty() {
            self.send(json!({"type": "clear_queue"}), cx);
        }
        let summarize = command["summarize"] == true;
        if let Err(error) = self.queue_rpc(command, cx) {
            self.notice(error, true, cx);
            return;
        }
        if summarize {
            self.summarizing = true;
            self.notice("Summarizing branch… (Esc cancels)".into(), false, cx);
        }
    }

    fn on_picker_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(PickerState::Open(panel)) = self.picker.as_mut() else {
            return;
        };
        match event.keystroke.key.as_str() {
            "up" => panel.picker.move_selection(false),
            "down" => panel.picker.move_selection(true),
            _ => return,
        }
        panel.scroll.scroll_to_item(panel.picker.selected());
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn cycle_thinking(
        &mut self,
        _: &CycleThinking,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.child.is_none() {
            self.send(json!({"type": "cycle_thinking_level"}), cx);
        }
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
        let count = format!("{} of {}", filtered.len().min(selected + 1), filtered.len());
        let panel_id = panel.filter.entity_id();
        let row_namespace = SharedString::from(format!("picker-row-{panel_id}"));
        let rows = filtered.enumerate().map(|(ix, (item_index, item))| {
            div()
                .id(ElementId::named_usize(row_namespace.clone(), item_index))
                .debug_selector(|| format!("picker-row-{ix}"))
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
                    if let Some(PickerState::Open(panel)) = this.picker.as_mut()
                        && panel.filter.entity_id() == panel_id
                        && panel.picker.select_displayed(ix, item_index)
                    {
                        this.choose_picked(window, cx);
                    }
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
                            .text_color(tokens::muted_text(cx))
                            .truncate()
                            .child(item.detail.clone()),
                    )
                })
        });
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
                .child(
                    div()
                        .id("picker-items")
                        .debug_selector(|| "picker-items".into())
                        .max_h(rpx(320.))
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&panel.scroll)
                        .flex()
                        .flex_col()
                        .gap_px()
                        .children(rows),
                )
                .child(
                    h_flex()
                        .justify_between()
                        .text_xs()
                        .text_color(tokens::muted_text(cx))
                        .child(keys)
                        .child(count),
                )
                .into_any_element(),
        )
    }
}

/// Decode the optional agent and initial search text from a model picker request ID.
fn model_picker_target(request: &str) -> (Option<&str>, &str) {
    if let Some(target) = request.strip_prefix(super::row_menu::AGENT_MODELS_PREFIX) {
        let (agent, query) = target.split_once(':').unwrap_or((target, ""));
        return (Some(agent), query);
    }
    (
        None,
        request.strip_prefix("models-query:").unwrap_or_default(),
    )
}

fn is_picker_response(command: &str) -> bool {
    [
        "get_available_models",
        "set_model",
        "cycle_model",
        "cycle_thinking_level",
        "clear_queue",
        "get_tree",
        "get_fork_messages",
        "navigate_tree",
        "abort_branch_summary",
        "get_state",
    ]
    .contains(&command)
}

#[cfg(test)]
mod tests;
