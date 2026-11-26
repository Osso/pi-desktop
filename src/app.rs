//! The chat window: agents sidebar, transcript scroller over a composer.

mod agents;
mod composer;
mod dialog;
mod footer;
mod paste;
pub mod picker;
mod sidebar;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Paste, Textarea, TextareaState};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::agents::Agents;
use crate::commands::Commands;
use crate::footer::Footer;
use crate::pi::{Incoming, Pi};
use crate::questions::QuestionsForm;
use crate::transcript::{Row, Splice, ToolRow, ToolStatus, Transcript};

/// Lines of tool output shown under a tool row.
const TOOL_OUTPUT_TAIL_LINES: usize = 12;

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
    /// Git branch of the working directory, refreshed when a run settles.
    branch: Option<String>,
    /// The child agent shown instead of the main session.
    child: Option<agents::ChildView>,
    /// Markdown state for each `Row::Text`, parallel to the shown transcript's rows.
    markdown: Vec<Option<Entity<TextViewState>>>,
    scroller: Entity<MessageScrollerState>,
    input: Entity<TextareaState>,
    /// Text of the synthetic message `PI_DESKTOP_BENCH=stream` grows.
    bench_text: String,
    /// Model or session picker.
    picker: Option<picker::PickerState>,
    /// Panel for the main session's active extension dialog.
    dialog: Option<dialog::DialogPanel>,
    /// Form for the transcript's active `ask_questions` request.
    questions: Option<QuestionsPanel>,
    _subscriptions: Vec<Subscription>,
}

impl ChatView {
    pub fn new(pi_args: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroller = cx.new(|cx| MessageScrollerState::new(0, cx));
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 12)
                .submit_on_enter(true)
                .placeholder("Message pi  ·  Enter sends, Shift+Enter adds a line")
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
            branch: None,
            child: None,
            markdown: Vec::new(),
            scroller,
            input,
            bench_text: String::new(),
            picker: None,
            dialog: None,
            questions: None,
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
                    if self.on_footer_event(&event, cx)
                        || self.on_agent_event(&event, cx)
                        || self.on_picker_event(&event, cx)
                        || self.on_composer_event(&event)
                    {
                        continue;
                    }
                    let splices = self.main.apply(&event);
                    if self.child.is_none() {
                        self.sync_rows(splices, cx);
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
                    Row::Text(text) => Some(match reused {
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
        if self.run_builtin(&text, cx) {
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

    /// Benchmark setup: follow the tail and, for streaming, open an assistant message.
    pub fn bench_prepare(&mut self, mode: crate::bench::Mode, cx: &mut Context<Self>) {
        if mode == crate::bench::Mode::Stream {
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
                Button::new(("question-option", qi * 16 + oi))
                    .label(option.label.clone())
                    .outline()
                    .selected(form.is_selected(qi, &option.label))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(qi, &label, cx)))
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
            v_flex()
                .gap_3()
                .p_3()
                .border_t_1()
                .border_color(theme.border)
                .bg(theme.secondary)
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

    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.main.is_running();
        let action = if let Some(agent) = self.shown_agent() {
            Button::new("steer-agent")
                .label("Steer")
                .primary()
                .disabled(!agent.is_active())
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
        } else if running {
            Button::new("abort")
                .label("Stop")
                .danger()
                .on_click(cx.listener(|this, _, _, cx| this.abort(cx)))
        } else {
            Button::new("send")
                .label("Send")
                .primary()
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
        };
        // As tall as a one-line composer; bottom-aligned, it stays on the last line as the composer grows.
        let action = action.h(px(COMPOSER_LINE_HEIGHT));
        h_flex()
            .gap_2()
            .p_3()
            .items_end()
            .border_t_1()
            .border_color(cx.theme().border)
            // Ctrl+V reaches the composer as the input's Paste action; a clipboard image becomes a file path.
            .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                if this.paste_image(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(div().flex_1().child(Textarea::new(&self.input)))
            .child(action)
    }
}

/// The open `ask_questions` request with one text input per question.
struct QuestionsPanel {
    form: QuestionsForm,
    inputs: Vec<Entity<InputState>>,
    _subscriptions: Vec<Subscription>,
}

/// Border-box height of the one-line composer (measured: 36 px).
const COMPOSER_LINE_HEIGHT: f32 = 36.;

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_questions(window, cx);
        self.sync_dialog(window, cx);
        self.sync_picker(window, cx);
        self.apply_composer_restore(window, cx);
        let questions = self.render_questions(cx);
        let dialog = self.render_dialog(cx);
        let picker = self.render_picker(cx);
        let rows = self.shown().rows().to_vec();
        let markdown = self.markdown.clone();
        let timeline = MessageScroller::new(
            "transcript",
            self.scroller.clone(),
            move |ix, _, cx| match (rows.get(ix), markdown.get(ix)) {
                (Some(row), Some(md)) => render_row(row, md.as_ref(), cx),
                _ => div().into_any_element(),
            },
        )
        .with_bottom_fade(cx.theme().background)
        .with_row_style(StyleRefinement::default().pb_2())
        .flex_1()
        .min_h_0();
        let sidebar = self.render_sidebar(cx);
        h_flex()
            .size_full()
            .key_context(picker::CHAT_CONTEXT)
            .on_action(cx.listener(Self::cycle_thinking))
            .on_action(cx.listener(|this, _: &picker::QueueFollowUp, window, cx| {
                this.submit_follow_up(window, cx)
            }))
            .on_action(cx.listener(|this, _: &picker::Dequeue, _, cx| this.dequeue(cx)))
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
            .child(sidebar)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .px_4()
                            .pt_3()
                            .flex()
                            .flex_col()
                            .child(timeline),
                    )
                    .children(questions)
                    .children(dialog)
                    .children(picker)
                    .children(self.render_above_composer(cx))
                    .child(self.render_composer(cx))
                    .child(self.render_footer(cx)),
            )
    }
}

fn render_row(row: &Row, markdown: Option<&Entity<TextViewState>>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    match row {
        Row::User(text) => div()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(theme.secondary)
            .child(text.clone())
            .into_any_element(),
        Row::Text(text) => match markdown {
            Some(md) => TextView::new(md).selectable(true).into_any_element(),
            None => div().child(text.clone()).into_any_element(),
        },
        Row::Thinking(text) => div()
            .text_sm()
            .italic()
            .text_color(theme.muted_foreground)
            .child(text.clone())
            .into_any_element(),
        Row::Tool(tool) => render_tool(tool, cx),
        Row::Notice { text, error } => div()
            .text_sm()
            .text_color(if *error {
                theme.danger
            } else {
                theme.muted_foreground
            })
            .child(text.clone())
            .into_any_element(),
    }
}

fn render_tool(tool: &ToolRow, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (mark, color) = match tool.status {
        ToolStatus::Pending => ("○", theme.muted_foreground),
        ToolStatus::Running => ("◐", theme.warning),
        ToolStatus::Done => ("●", theme.success),
        ToolStatus::Error => ("✕", theme.danger),
    };
    v_flex()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .text_sm()
        .child(
            h_flex()
                .gap_2()
                .child(div().text_color(color).child(mark))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tool.name.clone()),
                )
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(tool.summary.clone()),
                ),
        )
        .when(!tool.output.is_empty(), |this| {
            this.child(
                div()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(output_tail(&tool.output)),
            )
        })
        .into_any_element()
}

/// The last lines of tool output, with a count of the hidden ones.
fn output_tail(output: &str) -> String {
    let lines: Vec<&str> = output.trim_end().lines().collect();
    let hidden = lines.len().saturating_sub(TOOL_OUTPUT_TAIL_LINES);
    let tail = lines[hidden..].join("\n");
    if hidden == 0 {
        tail
    } else {
        format!("… {hidden} more lines\n{tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::output_tail;

    #[test]
    fn output_tail_keeps_last_lines_and_counts_hidden() {
        let output = (1..=15)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            output_tail(&output),
            "… 3 more lines\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15"
        );
        assert_eq!(output_tail("a\nb\n"), "a\nb");
    }
}
