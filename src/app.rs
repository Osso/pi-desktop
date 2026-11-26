//! The chat window: agents sidebar, transcript scroller over a composer.

mod agents;
mod builtins;
mod composer;
mod dialog;
mod footer;
mod header;
mod paste;
pub mod picker;
mod rows;
mod scroll;
mod sidebar;
mod workflows;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    IndentInline, Input, InputEvent, InputState, MoveDown, MovePageDown, MovePageUp, MoveUp, Paste,
    Textarea, TextareaState,
};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::agents::Agents;
use crate::commands::Commands;
use crate::footer::Footer;
use crate::pi::{Incoming, Pi};
use crate::questions::QuestionsForm;
use crate::transcript::{Row, Splice, Transcript};

pub struct ChatView {
    pi: Option<Pi>,
    /// The main session's transcript.
    main: Transcript,
    agents: Agents,
    footer: Footer,
    /// Slash commands for completion.
    commands: Commands,
    queue: composer::Queue,
    /// Text for the composer from `/fork`, `/tree` or Alt+Up, applied at the next render.
    composer_restore: Option<String>,
    /// A `/tree` branch summary is running; Esc stops it.
    summarizing: bool,
    pasted_images: paste::PastedImages,
    /// This project's sessions (`list_sessions`), newest first, for the sidebar.
    sessions: Vec<Value>,
    /// Expanded rows: tool calls by id, thinking blocks as `thinking:<row>`.
    expanded: std::collections::HashSet<String>,
    /// Ctrl+B hides the sidebar.
    sidebar: header::SidebarState,
    /// Git branch of the working directory, refreshed when a run settles.
    branch: Option<String>,
    /// The child agent shown instead of the main session.
    child: Option<agents::ChildView>,
    /// Markdown state for each `Row::Text`, parallel to the shown transcript's rows.
    markdown: Vec<Option<Entity<TextViewState>>>,
    scroller: Entity<MessageScrollerState>,
    /// Index of the earlier prompt Up/Down recalled into the composer.
    history: Option<usize>,
    /// Painted row heights, for PageUp/PageDown.
    row_heights: scroll::RowHeights,
    input: Entity<TextareaState>,
    /// Text of the synthetic message `PI_DESKTOP_BENCH=stream` grows.
    bench_text: String,
    /// Model or session picker.
    picker: Option<picker::PickerState>,
    /// Panel for the main session's active extension dialog.
    dialog: Option<dialog::DialogPanel>,
    /// Form for the transcript's active `ask_questions` request.
    questions: Option<QuestionsPanel>,
    workflows: crate::workflows::Workflows,
    _subscriptions: Vec<Subscription>,
}

impl ChatView {
    pub fn new(pi_args: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroller = cx.new(|cx| MessageScrollerState::new(0, cx));
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 12)
                .submit_on_enter(true)
                .placeholder("Message pi")
        });
        let subscription =
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                    // Re-render the command suggestions.
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            });
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.on_app_quit(|this: &mut Self, _| {
            this.pasted_images.remove_all();
            async {}
        })
        .detach();
        let mut view = Self {
            pi: None,
            main: Transcript::default(),
            agents: Agents::default(),
            footer: Footer::default(),
            commands: Commands::default(),
            queue: composer::Queue::default(),
            composer_restore: None,
            summarizing: false,
            pasted_images: paste::PastedImages::default(),
            sessions: Vec::new(),
            expanded: Default::default(),
            sidebar: Default::default(),
            branch: None,
            child: None,
            markdown: Vec::new(),
            scroller,
            row_heights: Default::default(),
            history: None,
            input,
            bench_text: String::new(),
            picker: None,
            dialog: None,
            questions: None,
            workflows: crate::workflows::Workflows::default(),
            _subscriptions: vec![subscription],
        };
        match Pi::spawn(&pi_args) {
            Ok((pi, events)) => {
                view.pi = Some(pi);
                view.listen(events, cx);
                view.send(json!({"type": "get_messages"}), cx);
                view.send(json!({"type": "get_agents"}), cx);
                view.send(json!({"type": "get_commands"}), cx);
                view.refresh_footer(cx);
                view.refresh_sessions(cx);
            }
            Err(err) => view.notice(format!("{err:#}"), true, cx),
        }
        view
    }

    fn listen(&mut self, mut events: UnboundedReceiver<Incoming>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some(first) = events.next().await {
                // Apply everything already queued in one update.
                let mut batch = vec![first];
                while let Ok(next) = events.try_recv() {
                    batch.push(next);
                }
                if this.update(cx, |this, cx| this.receive(batch, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn receive(&mut self, batch: Vec<Incoming>, cx: &mut Context<Self>) {
        for incoming in batch {
            match incoming {
                Incoming::Event(event) => {
                    if self.on_workflow_event(&event, cx)
                        || self.on_footer_event(&event, cx)
                        || self.on_agent_event(&event, cx)
                        || self.on_picker_event(&event, cx)
                        || self.on_builtin_response(&event, cx)
                        || self.on_composer_event(&event)
                    {
                        continue;
                    }
                    let splices = self.main.apply(&event);
                    if self.child.is_none() {
                        self.sync_rows(splices, cx);
                        // A loaded or reloaded session opens at its latest message.
                        if event["command"] == "get_messages" {
                            self.scroller
                                .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
                        }
                    }
                }
                Incoming::Malformed { line, error } => self.notice(
                    format!("Unreadable line from pi ({error}): {line}"),
                    true,
                    cx,
                ),
                Incoming::Closed(reason) => {
                    self.pi = None;
                    self.notice(reason, true, cx);
                }
            }
        }
        cx.notify();
    }

    fn notice(&mut self, text: String, error: bool, cx: &mut Context<Self>) {
        log::warn!("{text}");
        let splices = self.shown_mut().push_notice(text, error);
        self.sync_rows(splices, cx);
    }

    fn send(&mut self, command: Value, cx: &mut Context<Self>) {
        let Some(pi) = self.pi.as_mut() else {
            self.notice("pi is not running".into(), true, cx);
            return;
        };
        if let Err(err) = pi.send(&command) {
            self.notice(format!("{err:#}"), true, cx);
        }
    }

    /// `!command` runs in pi's shell and goes into the context of the next
    /// prompt; `!!command` stays out of it, as in the TUI.
    fn run_shell(&mut self, command: &str, cx: &mut Context<Self>) {
        let (command, exclude) = match command.strip_prefix('!') {
            Some(command) => (command.trim(), true),
            None => (command.trim(), false),
        };
        if command.is_empty() {
            return;
        }
        let (id, splices) = self.main.start_shell(command);
        self.sync_rows(splices, cx);
        self.send(
            json!({"type": "bash", "id": id, "command": command, "excludeFromContext": exclude}),
            cx,
        );
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
    }

    fn shown(&self) -> &Transcript {
        self.child
            .as_ref()
            .map_or(&self.main, |child| &child.transcript)
    }

    fn shown_mut(&mut self) -> &mut Transcript {
        match self.child.as_mut() {
            Some(child) => &mut child.transcript,
            None => &mut self.main,
        }
    }

    /// Mirror the shown transcript's splices into the markdown cache and the scroller.
    fn sync_rows(&mut self, splices: Vec<Splice>, cx: &mut Context<Self>) {
        for Splice { range, count } in splices {
            // Borrow the fields directly: `shown()` would borrow all of `self`.
            let shown = self.child.as_ref().map_or(&self.main, |c| &c.transcript);
            let rows = &shown.rows()[range.start..range.start + count];
            let mut old = self
                .markdown
                .drain(range.clone())
                .collect::<Vec<_>>()
                .into_iter();
            let mut new = Vec::with_capacity(count);
            for row in rows {
                let reused = old.next().flatten();
                new.push(match row {
                    Row::Text(text) | Row::User(text) => Some(match reused {
                        Some(state) => {
                            state.update(cx, |state, cx| state.set_text(text, cx));
                            state
                        }
                        None => cx.new(|cx| TextViewState::markdown(text, cx)),
                    }),
                    _ => None,
                });
            }
            self.markdown.splice(range.start..range.start, new);
            self.row_heights.forget_from(range.start);
            self.scroller.update(cx, |scroller, cx| {
                scroller.splice(range, count, cx);
            });
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        if text.is_empty() || self.complete_command(window, cx) {
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        if self.run_builtin(&text, cx) || self.run_tui_builtin(&text, cx) {
            return;
        }
        if self.child.is_none()
            && let Some(command) = text.strip_prefix('!')
        {
            self.run_shell(command, cx);
            return;
        }
        // pi decides between prompting and steering: the client's running
        // flag lags behind a prompt that was just sent.
        let command = match &self.child {
            Some(child) => json!({"type": "steer_agent", "agentId": child.id, "message": text}),
            None => json!({"type": "prompt", "message": text, "streamingBehavior": "steer"}),
        };
        self.send(command, cx);
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
    }

    /// Benchmark setup: follow the tail and, for streaming, start a run and
    /// open an assistant message, as a live turn does.
    pub fn bench_prepare(&mut self, mode: crate::bench::Mode, cx: &mut Context<Self>) {
        if mode == crate::bench::Mode::Stream {
            self.main.apply(&json!({"type": "agent_start"}));
            let splices = self.main.apply(&json!({
                "type": "message_start",
                "message": {"role": "assistant", "content": []},
            }));
            self.sync_rows(splices, cx);
        }
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        cx.notify();
    }

    /// Benchmark step: grow the open assistant message by `chunk`, as a `message_update` does.
    pub fn bench_stream(&mut self, chunk: &str, cx: &mut Context<Self>) {
        self.bench_text.push_str(chunk);
        let splices = self.main.apply(&json!({
            "type": "message_update",
            "message": {"role": "assistant", "content": [{"type": "text", "text": self.bench_text}]},
        }));
        self.sync_rows(splices, cx);
        cx.notify();
    }

    pub fn bench_row_count(&self) -> usize {
        self.main.rows().len()
    }

    /// Rebuild the questions panel when the active request changed.
    fn sync_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.main.active_questions();
        if active.map(|r| &r.id) == self.questions.as_ref().map(|p| &p.form.request.id) {
            return;
        }
        let closed = self.questions.is_some();
        self.questions = active.cloned().map(|request| {
            let inputs: Vec<_> = request
                .questions
                .iter()
                .map(|q| {
                    let placeholder = if q.options.is_empty() {
                        "Answer"
                    } else {
                        "Other"
                    };
                    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
                })
                .collect();
            let subscriptions = inputs
                .iter()
                .map(|input| {
                    cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                        if let InputEvent::PressEnter { .. } = event {
                            this.finish_questions(true, window, cx);
                        }
                        cx.notify();
                    })
                })
                .collect();
            if let Some(first) = inputs.first() {
                first.update(cx, |input, cx| input.focus(window, cx));
            }
            QuestionsPanel {
                form: QuestionsForm::new(request),
                inputs,
                _subscriptions: subscriptions,
            }
        });
        if closed && self.questions.is_none() {
            // pi dismissed the questions: give the keyboard back to the composer.
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn choose(&mut self, question: usize, label: &str, cx: &mut Context<Self>) {
        if let Some(panel) = self.questions.as_mut() {
            panel.form.choose(question, label);
            cx.notify();
        }
    }

    /// Copy the "Other"/free-text inputs into the form.
    fn read_question_inputs(&mut self, cx: &App) {
        if let Some(panel) = self.questions.as_mut() {
            for (i, input) in panel.inputs.iter().enumerate() {
                panel.form.set_other(i, &input.read(cx).value());
            }
        }
    }

    /// Send the answers (once complete) or a cancellation for the active request.
    fn finish_questions(&mut self, answered: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.read_question_inputs(cx);
        if answered
            && !self
                .questions
                .as_ref()
                .is_some_and(|p| p.form.is_complete())
        {
            return;
        }
        let Some(panel) = self.questions.take() else {
            return;
        };
        self.input.update(cx, |input, cx| input.focus(window, cx));
        let response = if answered {
            panel.form.response()
        } else {
            panel.form.cancel_response()
        };
        self.main.close_questions(&panel.form.request.id);
        self.send(response, cx);
        cx.notify();
    }

    fn render_questions(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.read_question_inputs(cx);
        let panel = self.questions.as_ref()?;
        let theme = cx.theme();
        let form = &panel.form;
        let questions = form.request.questions.iter().enumerate().map(|(qi, q)| {
            let options = q.options.iter().enumerate().map(|(oi, option)| {
                let label = option.label.clone();
                let button = Button::new(("question-option", qi * 16 + oi))
                    .label(option.label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(qi, &label, cx)));
                // The outline variant draws `selected` like hover: a picked
                // option is a filled button with a check instead.
                match form.is_selected(qi, &option.label) {
                    true => button.primary().icon(IconName::Check),
                    false => button.outline(),
                }
            });
            let descriptions = q
                .options
                .iter()
                .filter_map(|o| o.description.as_ref().map(|d| format!("{}: {d}", o.label)));
            v_flex()
                .gap_1()
                .when_some(q.header.clone(), |el, header| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(header),
                    )
                })
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(q.question.clone()),
                )
                .when(q.multi_select, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Choose any"),
                    )
                })
                .child(h_flex().flex_wrap().gap_2().children(options))
                .children(
                    descriptions
                        .map(|d| div().text_sm().text_color(theme.muted_foreground).child(d)),
                )
                .child(Input::new(&panel.inputs[qi]))
        });
        let complete = form.is_complete();
        Some(
            header::panel(cx)
                .gap_3()
                .children(questions)
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(Button::new("questions-cancel").label("Cancel").on_click(
                            cx.listener(|this, _, window, cx| {
                                this.finish_questions(false, window, cx)
                            }),
                        ))
                        .child(
                            Button::new("questions-submit")
                                .label("Answer")
                                .primary()
                                .disabled(!complete)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.finish_questions(true, window, cx)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    fn abort(&mut self, cx: &mut Context<Self>) {
        self.send(json!({"type": "abort"}), cx);
    }

    /// The composer card: the text field over a toolbar with the model
    /// (click: model picker) and the Send, Stop or Steer button.
    fn render_composer(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let running = self.main.is_running();
        let empty = self.input.read(cx).value().trim().is_empty();
        let action = if let Some(agent) = self.shown_agent() {
            Button::new("steer-agent")
                .label("Steer")
                .primary()
                .disabled(!agent.is_active() || empty)
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
        } else if running && empty {
            Button::new("abort")
                .icon(IconName::Square)
                .label("Stop")
                .danger()
                .tooltip("Stop (Esc)")
                .on_click(cx.listener(|this, _, _, cx| this.abort(cx)))
        } else {
            Button::new("send")
                .icon(IconName::ArrowUp)
                .primary()
                .disabled(empty)
                .tooltip(if running {
                    "Steer (Enter)"
                } else {
                    "Send (Enter)"
                })
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
        };
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        v_flex()
            .rounded_xl()
            .border_1()
            .border_color(if focused { theme.ring } else { theme.input })
            .bg(theme.secondary)
            .shadow_sm()
            // Ctrl+V reaches the composer as the input's Paste action; a clipboard image becomes a file path.
            .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                if this.paste_image(window, cx) {
                    cx.stop_propagation();
                }
            }))
            // PageUp/PageDown scroll the transcript; Tab completes a slash
            // command and keeps focus in the composer.
            .capture_action(cx.listener(|this, _: &MovePageUp, window, cx| {
                this.scroll_page(-1., window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MovePageDown, window, cx| {
                this.scroll_page(1., window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.recall_prompt(true, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.recall_prompt(false, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                this.complete_command(window, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .px_1()
                    .pt_1p5()
                    .child(Textarea::new(&self.input).appearance(false)),
            )
            .child(
                h_flex()
                    .px_2()
                    .pb_2()
                    .gap_2()
                    .justify_between()
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_2()
                            .child(self.render_model_button(cx))
                            .when(running, |el| {
                                el.child(
                                    h_flex()
                                        .flex_none()
                                        .gap_1p5()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(Icon::new(IconName::LoaderCircle).xsmall())
                                        .child("Working"),
                                )
                            }),
                    )
                    .child(div().flex_none().child(action.small())),
            )
    }

    /// The model and thinking level; click opens the model picker (Ctrl+L).
    fn render_model_button(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id("composer-model")
            .min_w_0()
            .truncate()
            .px_2()
            .py_1()
            .rounded_md()
            .text_xs()
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .hover(|el| el.bg(theme.list_hover).text_color(theme.foreground))
            .child(self.footer.model())
            .on_click(
                cx.listener(|this, _, _, cx| {
                    this.send(json!({"type": "get_available_models"}), cx)
                }),
            )
    }
}

/// The open `ask_questions` request with one text input per question.
struct QuestionsPanel {
    form: QuestionsForm,
    inputs: Vec<Entity<InputState>>,
    _subscriptions: Vec<Subscription>,
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_questions(window, cx);
        self.sync_dialog(window, cx);
        self.sync_picker(window, cx);
        self.apply_composer_restore(window, cx);
        let questions = self.render_questions(cx);
        let dialog = self.render_dialog(cx);
        let picker = self.render_picker(cx);
        let goal = self.render_goal_panel(cx);
        let agent_details = self.render_agent_details(cx);
        let notifications = self.render_notifications(cx);
        let widgets_above = self.render_widgets(crate::workflows::WidgetPlacement::AboveEditor, cx);
        let widgets_below = self.render_widgets(crate::workflows::WidgetPlacement::BelowEditor, cx);
        let rows = self.shown().rows().to_vec();
        let markdown = self.markdown.clone();
        let heights = self.row_heights.clone();
        let row_cx = rows::RowContext {
            view: cx.entity().downgrade(),
            expanded: self.expanded.clone(),
        };
        let timeline = MessageScroller::new(
            "transcript",
            self.scroller.clone(),
            move |ix, _, cx| match (rows.get(ix), markdown.get(ix)) {
                (Some(row), Some(md)) => {
                    let heights = heights.clone();
                    div()
                        .relative()
                        .child(rows::render_row(ix, row, md.as_ref(), &row_cx, cx))
                        .child(
                            canvas(
                                move |bounds, _, _| heights.record(ix, bounds.size.height),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                        .into_any_element()
                }
                _ => div().into_any_element(),
            },
        )
        .with_bottom_fade(cx.theme().background)
        .with_row_style(StyleRefinement::default().px_6().pb_0())
        .flex_1()
        .min_h_0();
        let transcript = if self.shown().rows().is_empty() && self.child.is_none() {
            self.render_empty_state(cx).into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .pt_2()
                .flex()
                .flex_col()
                .child(timeline)
                .into_any_element()
        };
        let sidebar = self
            .sidebar
            .is_shown(window.viewport_size().width)
            .then(|| self.render_sidebar(cx));
        let bottom = v_flex()
            .gap_2()
            .children(questions)
            .children(dialog)
            .children(picker)
            .children(widgets_above)
            .children(goal)
            .children(self.render_above_composer(cx))
            .child(self.render_composer(window, cx))
            .children(widgets_below);
        v_flex()
            .size_full()
            .key_context(picker::CHAT_CONTEXT)
            .on_action(cx.listener(Self::cycle_thinking))
            .on_action(cx.listener(|this, _: &picker::QueueFollowUp, window, cx| {
                this.submit_follow_up(window, cx)
            }))
            .on_action(cx.listener(|this, _: &picker::Dequeue, _, cx| this.dequeue(cx)))
            .on_action(cx.listener(|this, _: &picker::ToggleSidebar, window, cx| {
                this.toggle_sidebar(window, cx)
            }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                // Esc aborts the branch summary or the running turn, as in the TUI.
                if event.keystroke.key == "escape" && this.summarizing {
                    this.send(json!({"type": "abort_branch_summary"}), cx);
                    cx.stop_propagation();
                } else if event.keystroke.key == "escape" && this.main.is_running() {
                    this.abort(cx);
                    cx.stop_propagation();
                } else if this.select_slot(&event.keystroke, cx)
                    || this.on_model_key(&event.keystroke, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children(sidebar)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.render_header(cx))
                            .children(agent_details)
                            .children(notifications)
                            .child(transcript)
                            .child(div().px_6().pb_4().child(rows::column(bottom))),
                    ),
            )
            .child(self.render_footer(cx))
    }
}
