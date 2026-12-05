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

/// `/fork` creates another session from this one; the server starts only new
/// or resumed sessions so far.
pub(super) const NO_FORK: &str = "/fork and /clone are not available for server sessions yet: pi server starts only new or resumed sessions. Use /new, or /tree to move within this session.";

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
            "p" if m.control && !m.shift && !m.alt => {
                if self.child.is_some() {
                    self.request_composer_model_picker("", cx);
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
        // A sidebar agent row's Select model: the picked model goes to that agent.
        let agent_request = event["id"]
            .as_str()
            .and_then(|id| id.strip_prefix(super::row_menu::AGENT_MODELS_PREFIX))
            .map(|request| request.split_once(':').unwrap_or((request, "")));
        let current = match agent_request {
            Some((id, _)) => self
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
        if let Some((id, _)) = agent_request {
            for item in &mut items {
                item.command = super::agents::set_agent_model_command(id, &item.command);
            }
        }
        let mut picker = Picker::new(PickerKind::Model, items, current);
        let query = agent_request
            .map(|(_, query)| query)
            .filter(|query| !query.is_empty())
            .or_else(|| {
                event["id"]
                    .as_str()
                    .and_then(|id| id.strip_prefix("models-query:"))
            });
        if let Some(query) = query {
            picker.set_query(query);
        }
        self.view = super::View::Transcript;
        self.picker = Some(PickerState::Pending(picker));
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
            PickerKind::Tree { summary_prompt } => {
                if let Some(id) = command["entryId"].as_str() {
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
    ]
    .contains(&command)
}

#[cfg(test)]
mod tests {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::{TestAppContext, VisualTestContext, point, px};
    use serde_json::json;

    fn open_many_model_picker(
        cx: &mut TestAppContext,
    ) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<super::ChatView>) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| chat.links.clear());
        let models: Vec<_> = (0..16)
            .map(|ix| json!({"provider": "test", "id": format!("choice-{ix}"), "name": ""}))
            .collect();
        chat.update(cx, |chat, cx| {
            chat.open_model_picker(&json!({}), &json!({"models": models}), cx);
        });
        draw(cx, window);
        (window, chat)
    }

    #[gpui_kit::test]
    fn escape_stops_the_turn_after_a_branch_summary_request_is_refused(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        draw(cx, window);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.main.set_running(true);
            chat.navigate_tree(json!({"type":"navigate_tree", "entryId":"branch", "summarize":true}), cx);
            let frame = chat.hosts.take_outbox(0).into_iter().find(|f| f["command"]["type"] == "navigate_tree").unwrap();
            let reply = json!({"type":"response", "id":frame["id"], "command":"session_rpc", "success":false,
                "error":{"code":"read_only", "message":"Session is read-only"}});
            for event in chat.hosts.receive(0, reply) { chat.on_hub_event(0, event, cx); }
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "escape");
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let commands: Vec<_> = frames.iter().map(|f| &f["command"]["type"]).collect();
        assert_eq!(commands, [&json!("abort")]);
    }

    #[gpui_kit::test]
    fn an_offline_tree_request_does_not_announce_a_running_summary(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.hosts.disconnected(0, "connection reset".into());
            chat.navigate_tree(
                json!({"type":"navigate_tree", "entryId":"branch", "summarize":true}),
                cx,
            );
            let notices: Vec<_> = chat
                .main
                .rows()
                .iter()
                .filter_map(|row| match row {
                    crate::transcript::Row::Notice { text, error } => Some((text, error)),
                    _ => None,
                })
                .collect();
            assert_eq!(
                notices.len(),
                1,
                "only the connection error should be shown"
            );
            assert!(*notices[0].1 && notices[0].0.contains("connection reset"));
        });
    }

    #[gpui_kit::test]
    fn standard_tree_summary_choices_navigate_without_custom_instructions(cx: &mut TestAppContext) {
        for (keys, summarize) in [("enter", false), ("down enter", true)] {
            let (window, chat) = open_chat(cx);
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.choose_tree_target("branch-2", true, cx);
            });
            draw(cx, window);
            cx.simulate_keystrokes(window, keys);
            let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
            assert_eq!(frames.len(), 1);
            let command = &frames[0]["command"];
            assert_eq!(command["type"], "navigate_tree");
            assert_eq!(command["entryId"], "branch-2");
            assert_eq!(command["summarize"], summarize);
            assert!(command.get("customInstructions").is_none());
        }
    }

    #[gpui_kit::test]
    fn cancelled_tree_navigation_keeps_the_draft_and_only_an_abort_requests_the_tree(
        cx: &mut TestAppContext,
    ) {
        for (data, expected_notice, expected_commands) in [
            (
                json!({"aborted":true}),
                "Branch summarization cancelled",
                &["get_tree"][..],
            ),
            (
                json!({"cancelled":true}),
                "Navigation cancelled by an extension",
                &[][..],
            ),
        ] {
            let (window, chat) = open_chat(cx);
            chat.update(cx, |chat, _| chat.links.clear());
            draw(cx, window);
            cx.simulate_input(window, "Unsent notes");
            let response =
                json!({"type":"response", "command":"navigate_tree", "success":true, "data":data});
            chat.update(cx, |chat, cx| chat.apply_rpc(response, cx));
            draw(cx, window);
            chat.update(cx, |chat, cx| {
                assert_eq!(chat.input.read(cx).value(), "Unsent notes");
                let notice_shown = chat.main.rows().iter().any(|row| {
                    matches!(row, crate::transcript::Row::Notice { text, error: false } if text == expected_notice)
                });
                assert!(notice_shown, "missing notice: {expected_notice}");
                let frames = chat.hosts.take_outbox(0);
                let commands: Vec<_> = frames
                    .iter()
                    .map(|frame| frame["command"]["type"].as_str().unwrap())
                    .collect();
                assert_eq!(commands, expected_commands);
            });
        }
    }

    #[gpui_kit::test]
    fn custom_tree_instructions_are_sent_with_the_selected_branch(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.choose_tree_target("branch-2", true, cx);
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "down down enter");
        draw(cx, window);
        cx.simulate_input(window, "  explain the café test  ");
        cx.simulate_keystrokes(window, "enter");
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(frames.len(), 1);
        let command = &frames[0]["command"];
        assert_eq!(command["type"], "navigate_tree");
        assert_eq!(command["entryId"], "branch-2");
        assert_eq!(command["summarize"], true);
        assert_eq!(command["customInstructions"], "explain the café test");
    }

    #[gpui_kit::test]
    fn missing_models_do_not_replace_a_filtered_picker(cx: &mut TestAppContext) {
        let (window, chat) = open_many_model_picker(cx);
        cx.simulate_input(window, "choice-12");
        chat.update(cx, |chat, cx| {
            let reply = |data| json!({"type":"response", "command":"get_available_models", "success":true, "data":data});
            assert_eq!(chat.picker_labels(), ["test/choice-12"]);
            chat.apply_rpc(reply(json!({})), cx);
            assert_eq!(chat.picker_labels(), ["test/choice-12"]);
            assert!(chat.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:true } if text.contains("get_available_models"))));
            chat.apply_rpc(reply(json!({"models":[]})), cx);
            assert!(chat.picker_labels().is_empty());
        });
    }

    #[gpui_kit::test]
    fn typing_extends_a_prefilled_model_query(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.open_model_picker(
                &json!({"id":"models-query:café"}),
                &json!({"models":[
                    {"provider":"local","id":"café1"}, {"provider":"local","id":"café2"},
                    {"provider":"local","id":"alternate2"}
                ]}),
                cx,
            );
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, "2");
        chat.read_with(cx, |chat, _| {
            assert_eq!(chat.picker_labels(), ["local/café2"])
        });
    }

    #[gpui_kit::test]
    fn resume_picker_reopens_an_ended_external_session_with_its_original_id(
        cx: &mut TestAppContext,
    ) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let session = crate::server::SessionSummary::from_value(&json!({
                "sessionId": "saved-id", "name": "Saved work", "cwd": "/p",
                "owner": "external", "status": "ended", "attachment": "none"
            }))
            .unwrap();
            chat.hosts.list[0].sessions.push(session);
            chat.request_session_picker("Saved work");
            cx.notify();
        });
        draw(cx, window);
        assert_eq!(
            chat.read_with(cx, |chat, _| chat.picker_labels()),
            ["Saved work"]
        );
        cx.simulate_keystrokes(window, "enter");
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let starts: Vec<_> = frames
            .iter()
            .filter(|f| f["type"] == "start_session")
            .collect();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0]["resumeSessionId"], "saved-id");
        assert_eq!(starts[0]["cwd"], "/p");
    }

    #[gpui_kit::test]
    fn resume_all_filters_same_machine_sessions_by_account(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            let session = |id: &str| crate::server::SessionSummary::from_value(&json!({
                "sessionId": id, "name": "Build", "cwd": "/p", "owner": "external", "status": "ended"
            })).unwrap();
            chat.hosts.list[0].sessions.push(session("own-build"));
            let mut other = crate::server::Host::new("agent-server".into(), false);
            other.account = chat.hosts.add_account("allison@agent-server");
            other.label = "agent-server (allison)".into();
            other.sessions.push(session("other-build"));
            chat.hosts.list.push(other);
            for command in ["/resume all allison Build", "/resume all\tallison Build"] {
                assert!(chat.run_builtin(command, cx));
                let Some(super::PickerState::Pending(picker)) = &chat.picker else { panic!("expected resume picker") };
                assert_eq!(picker.filtered().len(), 1, "{command:?}");
                assert_eq!(picker.chosen().unwrap().command, json!({"type":"open_session","host":1,"sessionId":"other-build"}));
            }
            assert!(chat.run_builtin("/resume allison Build", cx));
            assert!(chat.picker_labels().is_empty(), "allison is a filter word, not the all scope");
        });
    }

    #[gpui_kit::test]
    fn escape_closes_filtered_model_picker_without_interrupting_turn(cx: &mut TestAppContext) {
        use gpui_kit::{AppContext as _, Focusable as _};

        let (window, chat) = open_many_model_picker(cx);
        chat.update(cx, |chat, _| {
            chat.main.set_running(true);
            chat.hosts.take_outbox(0);
        });
        cx.simulate_keystrokes(window, "1");
        draw(cx, window);
        assert_eq!(chat.read_with(cx, |chat, _| chat.picker_labels().len()), 7);
        // The composer remains visible and can take focus while the picker is open.
        cx.update_window(window, |_, window, cx| {
            chat.read(cx)
                .input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        })
        .unwrap();
        draw(cx, window);
        cx.simulate_keystrokes(window, "escape");
        draw(cx, window);
        cx.update_window(window, |_, window, cx| {
            let chat = chat.read(cx);
            assert!(chat.picker.is_none(), "Escape left the picker open");
            assert!(chat.input.read(cx).focus_handle(cx).is_focused(window));
        })
        .unwrap();
        assert!(
            chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
                .is_empty()
        );
    }

    #[gpui_kit::test]
    fn composer_model_picker_uses_child_id_and_filter_from_rpc_response(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        let request_id = chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.agents.load(&[json!({
                "id": "agent_7",
                "displayName": "helper",
                "agentType": "implement",
                "lifecycle": "running",
                "model": {"providerId": "proxy", "modelId": "gpt-6-luna"}
            })]);
            chat.select_agent(Some("agent_7".into()), cx);
            chat.hosts.take_outbox(0);
            chat.request_composer_model_picker("astra", cx);
            let sent = chat.hosts.take_outbox(0);
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0]["command"]["type"], "get_available_models");
            sent[0]["command"]["id"].as_str().unwrap().to_owned()
        });
        assert_eq!(request_id, "agent-models:agent_7:astra");

        chat.update(cx, |chat, cx| {
            let response = json!({
                "type": "response",
                "id": request_id,
                "command": "get_available_models",
                "success": true,
                "data": {"models": [
                    {"provider": "proxy", "id": "gpt-6-luna", "name": "Luna"},
                    {"provider": "proxy", "id": "gpt-6-astra", "name": "Astra"}
                ]}
            });
            assert!(chat.on_picker_event(&response, cx));
            assert_eq!(chat.picker_labels(), ["proxy/gpt-6-astra"]);
            let Some(super::PickerState::Pending(picker)) = chat.picker.as_mut() else {
                panic!("model picker should be pending");
            };
            assert_eq!(
                picker.chosen().unwrap().command,
                json!({"type": "call_tool", "toolName": "set_agent_model",
                    "params": {"agentId": "agent_7", "provider": "proxy", "modelId": "gpt-6-astra"}})
            );

            chat.request_model_picker("", cx);
            let main_request = chat.hosts.take_outbox(0).remove(0);
            let main_request_id = main_request["command"]["id"].as_str().unwrap();
            assert!(!main_request_id.starts_with("agent-models:"));
            let main_response = json!({
                "type": "response",
                "id": main_request_id,
                "command": "get_available_models",
                "success": true,
                "data": {"models": [
                    {"provider": "proxy", "id": "gpt-6-astra", "name": "Astra"}
                ]}
            });
            assert!(chat.on_picker_event(&main_response, cx));
            let Some(super::PickerState::Pending(picker)) = chat.picker.as_ref() else {
                panic!("main model picker should be pending");
            };
            assert_eq!(
                picker.chosen().unwrap().command,
                json!({"type": "set_model", "provider": "proxy", "modelId": "gpt-6-astra"})
            );
        });
        draw(cx, window);
    }

    #[gpui_kit::test]
    fn model_pickers_keep_the_current_provider_for_a_shared_model_id(cx: &mut TestAppContext) {
        let (_, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.footer.apply(
                &json!({"type":"response", "command":"get_state", "success":true,
                "data":{"model":{"provider":"second", "id":"shared"}}}),
            );
            chat.agents.load(&[
                json!({"id":"agent_7", "model":{"providerId":"third", "modelId":"shared"}}),
            ]);
            let data = json!({"models":[{"provider":"first", "id":"shared"},
                {"provider":"second", "id":"shared"}, {"provider":"third", "id":"shared"}]});
            for (request, expected) in [
                ("main-models", "second/shared"),
                ("agent-models:agent_7", "third/shared"),
            ] {
                chat.open_model_picker(&json!({"id":request}), &data, cx);
                let Some(super::PickerState::Pending(picker)) = &chat.picker else {
                    panic!("expected model picker")
                };
                assert_eq!(picker.chosen().unwrap().label, expected);
            }
        });
    }

    #[gpui_kit::test]
    fn wheel_scroll_reveals_and_click_selects_an_initially_hidden_model(cx: &mut TestAppContext) {
        let (window, chat) = open_many_model_picker(cx);
        let mut visual = VisualTestContext::from_window(window, cx);
        visual.simulate_keystrokes("down");
        let list = visual.debug_bounds("picker-items").expect("picker list");
        visual.simulate_event(gpui_kit::ScrollEvent {
            position: list.center(),
            delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-500.))),
            ..Default::default()
        });
        let choice = visual
            .debug_bounds("picker-row-15")
            .expect("wheel reveals the initially hidden choice");
        visual.simulate_click(choice.center(), Default::default());

        visual.update(|_, cx| {
            assert!(chat.read(cx).picker.is_none(), "click closes the picker");
            chat.update(cx, |chat, _| {
                let sent = chat.hosts.take_outbox(0);
                assert!(
                    sent.iter()
                        .any(|message| message["command"]["modelId"] == "choice-15"),
                    "click selects the scrolled-to model: {sent:?}"
                );
            });
        });
    }

    #[gpui_kit::test]
    fn filtering_during_a_model_click_does_not_switch_to_the_replacement(cx: &mut TestAppContext) {
        for repaint in [false, true] {
            let (window, chat) = open_many_model_picker(cx);
            let mut visual = VisualTestContext::from_window(window, cx);
            visual.simulate_keystrokes("down");
            let at = visual
                .debug_bounds("picker-row-0")
                .expect("first model visible")
                .center();
            visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
            chat.update(&mut visual, |chat, cx| {
                let Some(super::PickerState::Open(panel)) = &mut chat.picker else {
                    panic!("open picker")
                };
                panel.picker.set_query("choice-1");
                if repaint {
                    cx.notify();
                }
            });
            if repaint {
                draw(&mut visual, window);
            }
            visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
            chat.update(&mut visual, |chat, _| {
                let sent = chat.hosts.take_outbox(0);
                assert!(
                    !sent
                        .iter()
                        .any(|frame| frame["command"]["type"] == "set_model"),
                    "{sent:?}"
                );
                assert!(matches!(chat.picker, Some(super::PickerState::Open(_))));
            });
        }
    }

    #[gpui_kit::test]
    fn keyboard_navigation_scrolls_the_selected_model_into_view(cx: &mut TestAppContext) {
        let (window, _) = open_many_model_picker(cx);
        let mut visual = VisualTestContext::from_window(window, cx);
        visual.simulate_keystrokes(
            "down down down down down down down down down down down down down down down",
        );

        let list = visual.debug_bounds("picker-items").expect("picker list");
        let selected = visual
            .debug_bounds("picker-row-15")
            .expect("keyboard selection reveals row 15");
        assert!(
            selected.top() >= list.top() && selected.bottom() <= list.bottom(),
            "selected row {selected:?} must be inside list bounds {list:?}"
        );
    }
}
