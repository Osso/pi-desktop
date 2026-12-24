//! The composer, as T3 Code's `ChatComposer.tsx`: a 20 px-radius card with
//! the attachment chips and the text field over a toolbar: attach (paperclip), model picker,
//! thinking level, the Enter mode (steer or queue while a turn runs), and
//! the round send/stop button. Above it, the "Thinking... 12s" indicator.

mod attachments;
mod selectors;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{
    Enter, IndentInline, MoveDown, MovePageDown, MovePageUp, MoveUp, Paste, Textarea,
};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::{Button, Look, Metal as _, Palette, Tone};
use serde_json::json;

use super::ChatView;
use super::hosts::Selected;
use super::picker::ExternalEditor;
use super::rpx;
use crate::agents::LiveActivity;
use crate::app::shortcuts::with_key;
use crate::theme::tokens;

/// Max width of the composer (T3 Code's `max-w-208`).
pub(super) const COMPOSER_WIDTH: f32 = 832.;

/// What runs: "Waiting for agents..." during `wait_agent`, "Running
/// <tool>..." during another tool, else the TUI's "Thinking...".
fn working_label(tool: Option<&str>) -> String {
    match tool {
        Some("wait_agent") => "Waiting for agents...".into(),
        Some(tool) => format!("Running {tool}..."),
        None => "Thinking...".into(),
    }
}

/// The first line of `title`, short enough to keep the timer after it in view.
fn waiting_label(title: &str) -> String {
    const TITLE_MAX_CHARS: usize = 60;
    let line = title.trim().lines().next().unwrap_or_default();
    let mut label = format!("Waiting for your input: {line}");
    if let Some((cut, _)) = line.char_indices().nth(TITLE_MAX_CHARS) {
        label.truncate(label.len() - line.len() + cut);
        label.push('…');
    }
    label
}

fn working_line(cx: &App) -> Div {
    h_flex()
        .debug_selector(|| "working-line".into())
        .pl(rpx(6.))
        .pb_1()
        .gap_2()
        .text_size(rems(0.8125))
        .text_color(tokens::muted_text(cx).opacity(0.85))
}

/// T3 Code's `formatWorkingTimer`: `12s`, `3m 5s`, `3m`, `1h 2m`, `1h`.
fn working_timer(secs: u64) -> String {
    if secs < 60 {
        return format!("{secs}s");
    }
    let (hours, minutes, seconds) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match (hours, minutes, seconds) {
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, 0, _) => format!("{h}h"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

/// "Medium" for "medium", "XHigh" for "xhigh".
pub(super) fn level_title(level: &str) -> String {
    match level {
        "xhigh" => "XHigh".to_owned(),
        "off" => "No thinking".to_owned(),
        level => {
            let mut chars = level.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    }
}

fn effort_item(
    view: &WeakEntity<ChatView>,
    owner: &Option<Selected>,
    child: &Option<String>,
    level: &str,
    current: Option<&String>,
) -> PopupMenuItem {
    let (view, owner, child, pick) = (view.clone(), owner.clone(), child.clone(), level.to_owned());
    PopupMenuItem::new(level_title(level))
        .checked(current.is_some_and(|current| current == level))
        .on_click(move |_, _, cx| {
            if let Err(err) = view.update(cx, |this, cx| {
                this.apply_composer_effort(owner.as_ref(), child.as_deref(), &pick, cx);
            }) {
                log::warn!("set thinking level: {err}");
            }
        })
}

fn fast_mode_item(
    view: &WeakEntity<ChatView>,
    owner: &Selected,
    mode: &'static str,
    label: &'static str,
    current: &str,
) -> PopupMenuItem {
    let (view, owner) = (view.clone(), owner.clone());
    PopupMenuItem::new(label)
        .checked(mode == current)
        .on_click(move |_, _, cx| {
            if let Err(err) = view.update(cx, |this, cx| {
                this.apply_composer_fast_mode(&owner, mode, cx)
            }) {
                log::warn!("set fast mode: {err}");
            }
        })
}

impl ChatView {
    fn toolbar_model_label(&self) -> String {
        let model = match &self.session.child {
            Some(child) => self
                .agents
                .get(&child.id)
                .and_then(|agent| agent.model.clone()),
            None => self.session.footer.model_label(),
        };
        model.unwrap_or_else(|| "No model".into())
    }

    pub(super) fn set_thinking_level(&mut self, level: &str, cx: &mut Context<Self>) {
        self.send(json!({"type": "set_thinking_level", "level": level}), cx);
        self.send(json!({"type": "get_state"}), cx);
    }

    /// Thin vertical divider between toolbar controls.
    fn separator(cx: &App) -> Div {
        div()
            .w_px()
            .h(rpx(16.))
            .mx_0p5()
            .flex_none()
            .bg(cx.theme().border)
    }

    /// Only a live timer has moving dots. A reopened idle session can still have a speed.
    pub(super) fn render_working(&self, cx: &App) -> Option<AnyElement> {
        let active = self.working_status();
        let text = self.working_text(active.as_ref())?;
        let Some((_, secs)) = active else {
            return Some(working_line(cx).child(text).into_any_element());
        };
        let lit = usize::try_from(secs % 3).unwrap_or(0);
        let dots = (0..3usize).map(|i| {
            let opacity = if i == lit { 1.0 } else { 0.3 };
            div()
                .size(rpx(4.))
                .rounded_full()
                .bg(tokens::muted_text(cx).opacity(opacity))
        });
        Some(
            working_line(cx)
                .child(h_flex().gap(rpx(3.)).children(dots))
                .child(text)
                .into_any_element(),
        )
    }

    fn working_text(&self, active: Option<&(String, u64)>) -> Option<String> {
        let timer = match active {
            Some((label, secs)) => Some(format!("{label} {}", working_timer(*secs))),
            None => self.worked_status(),
        };
        if self.session.child.is_some() {
            return timer;
        }
        let footer = &self.session.footer;
        let timer = if footer.compacting || footer.background_compaction_active() {
            Some(match timer {
                Some(text) => format!("Compacting context… · {text}"),
                None => "Compacting context…".to_owned(),
            })
        } else {
            timer
        };
        match (timer, footer.reply_speed()) {
            (Some(timer), Some(speed)) => Some(format!("{timer} · {speed}")),
            (None, Some(speed)) => Some(format!("Last reply: {speed}")),
            (timer, None) => timer,
        }
    }

    /// `Worked for 12s`: the main session's last turn, once it settled.
    pub(super) fn worked_status(&self) -> Option<String> {
        if self.session.child.is_some() || self.session.main.is_running() {
            return None;
        }
        let secs = self.session.last_run_secs?;
        Some(format!("Worked for {}", working_timer(secs)))
    }

    /// The shown transcript's working line and seconds: a child agent's from
    /// its reported activity, the main session's from its turn or last tool finish.
    /// None while it is idle.
    pub(super) fn working_status(&self) -> Option<(String, u64)> {
        if self.session.child.is_some() {
            let live = self.shown_agent()?.live.as_ref()?;
            let secs = super::sidebar::unix_now_ms().saturating_sub(live.started_ms()) / 1000;
            let tool = match live {
                LiveActivity::Tool { name, .. } => Some(name.as_str()),
                LiveActivity::Thinking { .. } => None,
            };
            return Some((working_label(tool), secs));
        }
        let turn_secs = self.session.run_started?.elapsed().as_secs();
        if let Some(dialog) = self.session.main.active_dialog() {
            let label = format!("{} · Turn:", waiting_label(&dialog.title));
            return Some((label, turn_secs));
        }
        if let Some(message) = &self.session.working_message {
            return Some((message.clone(), turn_secs));
        }
        if let Some(tool) = self.session.main.running_tool() {
            let label = format!("{} · Turn:", working_label(Some(tool)));
            return Some((label, turn_secs));
        }
        let secs = self
            .session
            .main
            .thinking_secs(super::sidebar::unix_now_ms(), turn_secs);
        Some((working_label(None), secs))
    }

    fn render_submitting(&self, cx: &App) -> Option<AnyElement> {
        // A child's transcript shows its pending messages as bubbles.
        if self.session.child.is_some() && !self.body_view() {
            return None;
        }
        let mut messages = self.pending_prompts().peekable();
        messages.peek()?;
        let muted = tokens::muted_text(cx);
        Some(
            v_flex()
                .id("pending-submission")
                .track_focus(&self.input.read(cx).focus_handle(cx))
                .debug_selector(|| "pending-submission".into())
                .w_full()
                .max_h(rpx(160.))
                .overflow_y_scroll()
                .children(messages.enumerate().map(|(ix, message)| {
                    h_flex()
                        .id(("submitting", ix))
                        .w_full()
                        .items_start()
                        .gap_2()
                        .text_color(tokens::pending_prompt(cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(super::composer::waiting_label(message).to_owned()),
                        )
                        .child(Spinner::new().small().color(muted))
                }))
                .into_any_element(),
        )
    }

    /// The composer card.
    pub(super) fn render_composer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let attachments = if self.summary.edit.is_none() {
            self.render_attachments(cx)
        } else {
            None
        };
        let toolbar = if self.summary.edit.is_none() {
            self.render_toolbar(cx)
        } else {
            h_flex()
        };
        v_flex()
            .w_full()
            .rounded(px(20.))
            .well(&Palette::of(cx), focused)
            .child(
                v_flex()
                    .px_4()
                    .pt_3()
                    .pb_1()
                    .children(attachments)
                    .when_some(self.summary.edit.as_ref(), |el, edit| {
                        el.child(
                            div()
                                .text_color(tokens::muted_text(cx))
                                .child(edit.status()),
                        )
                    })
                    .child(
                        self.render_submitting(cx)
                            .unwrap_or_else(|| self.editable_prompt(cx)),
                    ),
            )
            .child(toolbar)
    }

    fn editable_prompt(&self, cx: &mut Context<Self>) -> AnyElement {
        let prompt = div()
            // Ctrl+V reaches the composer as the input's Paste action; a clipboard image becomes an attachment.
            .on_action(cx.listener(|this, _: &ExternalEditor, window, cx| {
                this.open_external_editor(window, cx);
            }))
            // Complete or submit the original draft before the textarea can insert a newline.
            .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
                if !enter.shift {
                    cx.stop_propagation();
                    this.submit(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Paste, _, cx| {
                if this.summary.edit.is_none() && this.paste_image(cx) {
                    cx.stop_propagation();
                }
            }));
        Self::bind_prompt_navigation(prompt, cx)
            .child(
                Textarea::new(&self.input).appearance(false).disabled(
                    self.summary
                        .edit
                        .as_ref()
                        .is_some_and(|edit| !edit.is_editable()),
                ),
            )
            .into_any_element()
    }

    fn bind_prompt_navigation(prompt: Div, cx: &Context<Self>) -> Div {
        prompt
            // PageUp/PageDown scroll the transcript; Up/Down in an empty
            // composer recall earlier prompts; Tab completes a slash command
            // and keeps focus in the composer.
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
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let primary = self.render_toolbar_primary(cx);
        h_flex()
            .px_3()
            .pb_2()
            .gap_2()
            .justify_between()
            .child(self.render_toolbar_controls(cx))
            .child(self.render_toolbar_context(primary, cx))
    }

    fn render_toolbar_primary(&self, cx: &Context<Self>) -> AnyElement {
        let has_content =
            !self.input.read(cx).value().trim().is_empty() || !self.composer.files.is_empty();
        if self.session.child.is_none() && self.session.main.is_running() && !has_content {
            self.render_stop(cx)
        } else {
            self.render_send(has_content && self.composer_recipient_available(), cx)
        }
    }

    fn render_toolbar_controls(&self, cx: &mut Context<Self>) -> Div {
        let muted = tokens::muted_text(cx).opacity(0.85);
        let model = self.render_toolbar_model(muted, cx);
        let thinking = self.render_effort_selector(cx);
        let attach = self.render_toolbar_attach(muted, cx);
        let mode = self.render_enter_mode(muted, cx);
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .overflow_hidden()
            .child(attach)
            .child(model)
            .when_some(thinking, |el, thinking| {
                el.child(Self::separator(cx)).child(thinking)
            })
            .when_some(self.render_fast_selector(cx), |el, fast| {
                el.child(Self::separator(cx)).child(fast)
            })
            .when(self.session.child.is_none(), |el| {
                el.child(Self::separator(cx)).child(
                    div()
                        .debug_selector(|| "composer-enter-mode".into())
                        .child(mode),
                )
            })
    }

    fn render_toolbar_model(&self, muted: Hsla, cx: &Context<Self>) -> Button {
        Button::new("composer-model")
            .ghost()
            .small()
            .label(self.toolbar_model_label())
            .dropdown_caret(true)
            .text_color(muted)
            .tooltip(with_key("Pick a model", "pick_model", cx))
            .on_click(cx.listener(|this, _, _, cx| this.request_composer_model_picker("", cx)))
    }

    fn render_toolbar_attach(&self, muted: Hsla, cx: &Context<Self>) -> Button {
        Button::new("composer-attach")
            .ghost()
            .small()
            .icon(Icon::new(Lucide::Paperclip))
            .text_color(muted)
            .disabled(self.composer_pending())
            .tooltip("Attach files (or drop them on the window)")
            .on_click(cx.listener(|this, _, _, cx| this.pick_attachments(cx)))
    }

    fn render_toolbar_context(&self, primary: AnyElement, cx: &Context<Self>) -> Div {
        h_flex()
            .flex_none()
            .gap_2()
            .when_some(self.context_label(), |el, label| {
                el.child(
                    div()
                        .debug_selector(|| "composer-context".into())
                        .text_size(rems(0.75))
                        .text_color(tokens::muted_text(cx).opacity(0.8))
                        .child(label),
                )
            })
            .child(primary)
    }

    /// What Enter does while a turn runs: steer it or queue a follow-up.
    fn render_enter_mode(&self, color: Hsla, cx: &mut Context<Self>) -> Button {
        let (icon, label, tip) = if self.composer.enter_queues {
            (
                Lucide::ListEnd,
                "Queue",
                "While a turn runs, Enter queues a follow-up. Click to steer instead.",
            )
        } else {
            (
                Lucide::CornerDownRight,
                "Steer",
                "While a turn runs, Enter steers it. Click to queue follow-ups instead.",
            )
        };
        Button::new("composer-enter-mode")
            .debug_selector(|| "composer-enter-mode".into())
            .ghost()
            .small()
            .icon(Icon::new(icon))
            .label(label)
            .text_color(color)
            .tooltip(tip)
            .on_click(cx.listener(|this, _, _, cx| {
                if this.session.child.is_none() && !this.body_view() {
                    this.composer.enter_queues = !this.composer.enter_queues;
                    cx.notify();
                }
            }))
    }

    fn composer_targets(
        &self,
        owner: Option<&super::hosts::Selected>,
        child: Option<&str>,
    ) -> bool {
        self.session.selected.as_ref() == owner
            && self.session.child.as_ref().map(|c| c.id.as_str()) == child
    }

    /// Context usage for the toolbar, e.g. `30% context`.
    fn context_label(&self) -> Option<String> {
        let percent = match &self.session.child {
            Some(child) => child.context_percent,
            None => self.session.footer.context_percent(),
        }?;
        Some(format!("{percent:.0}% context"))
    }

    fn primary_button(id: impl Into<ElementId>, selector: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || selector.into())
            .size(rpx(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
    }

    fn render_stop(&self, cx: &Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let session = self.session.selected.clone();
        let started = self.session.run_started;
        // Preserve a held click across repaints of this turn, but not across turns or sessions.
        let id = SharedString::from(format!("composer-stop:{session:?}:{started:?}"));
        Button::new(id)
            .debug_selector(|| "composer-stop".into())
            .icon(Icon::new(Lucide::Square).text_color(p.danger))
            .accessibility_label("Stop")
            .tooltip("Stop (Esc)")
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.body_view()
                    && this.session.selected == session
                    && this.session.child.is_none()
                    && this.session.main.is_running()
                    && this.session.run_started == started
                {
                    this.abort(cx);
                }
            }))
            .into_any_element()
    }

    fn send_tooltip(&self) -> &'static str {
        if self.session.child.is_some() {
            return "Steer (Enter)";
        }
        match (self.session.main.is_running(), self.composer.enter_queues) {
            (true, true) => "Queue follow-up (Enter)",
            (true, false) => "Steer (Enter)",
            _ => "Send (Enter)",
        }
    }

    fn render_send(&self, enabled: bool, cx: &Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let tip = self.send_tooltip();
        // A repaint between press and release must not transfer the click to another recipient.
        let owner = self.session.selected.clone();
        let child = self.session.child.as_ref().map(|c| c.id.clone());
        let id = SharedString::from(format!("composer-send:{owner:?}:{child:?}"));
        Self::primary_button(id, "composer-send")
            .role(Role::Button)
            .aria_label(tip)
            .key(&p, Tone::Accent, Look::Rest)
            .text_color(p.on_accent)
            .when(!enabled, |el| el.opacity(0.3))
            .when(enabled, |el| {
                el.cursor_pointer()
                    .hover(|el| el.key(&p, Tone::Accent, Look::Hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.body_view()
                            && this.composer_targets(owner.as_ref(), child.as_deref())
                        {
                            this.submit(window, cx);
                        }
                    }))
            })
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
            })
            .child(Icon::new(Lucide::ArrowUp).size(rpx(16.)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
