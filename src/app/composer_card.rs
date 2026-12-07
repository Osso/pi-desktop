//! The composer, as T3 Code's `ChatComposer.tsx`: a 20 px-radius card with
//! the attachment chips and the text field over a toolbar: attach (paperclip), model picker,
//! thinking level, the Enter mode (steer or queue while a turn runs), and
//! the round send/stop button. Above it, the "Thinking... 12s" indicator.

use std::path::Path;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    Enter, IndentInline, MoveDown, MovePageDown, MovePageUp, MoveUp, Paste, Textarea,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::json;

use super::ChatView;
use super::attach::{self, UploadState};
use super::picker::ExternalEditor;
use super::rpx;
use crate::agents::LiveActivity;
use crate::theme::tokens;

/// Max width of the composer (T3 Code's `max-w-208`).
pub(super) const COMPOSER_WIDTH: f32 = 832.;

/// T3 Code's `formatWorkingTimer`: `12s`, `3m 5s`, `3m`, `1h 2m`, `1h`.
/// What runs: "Waiting for agents..." during `wait_agent`, "Running
/// <tool>..." during another tool, else the TUI's "Thinking...".
fn working_label(tool: Option<&str>) -> String {
    match tool {
        Some("wait_agent") => "Waiting for agents...".into(),
        Some(tool) => format!("Running {tool}..."),
        None => "Thinking...".into(),
    }
}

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

fn attachment_preview(path: &Path) -> AnyElement {
    if attach::image_mime_type(path).is_some() {
        return img(path.to_owned())
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element();
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    v_flex()
        .size_full()
        .p_1()
        .pt(rpx(22.))
        .items_center()
        .gap_1()
        .child(Icon::new(Lucide::File).size(rpx(16.)))
        .child(
            div()
                .w_full()
                .text_size(rems(0.625))
                .text_center()
                .truncate()
                .child(name),
        )
        .into_any_element()
}

impl ChatView {
    fn toolbar_model_label(&self) -> String {
        let model = match &self.child {
            Some(child) => self
                .agents
                .get(&child.id)
                .and_then(|agent| agent.model.clone()),
            None => self.footer.model_label(),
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

    /// `Thinking... 12s` (as the TUI) with three dots, while a turn runs.
    /// The lit dot moves once a second with the timer's tick: an endless
    /// animation would redraw the whole window every frame.
    pub(super) fn render_working(&self, cx: &App) -> Option<AnyElement> {
        let (label, secs) = self.working_status()?;
        let lit = usize::try_from(secs % 3).unwrap_or(0);
        let dots = (0..3usize).map(|i| {
            let opacity = if i == lit { 1.0 } else { 0.3 };
            div()
                .size(rpx(4.))
                .rounded_full()
                .bg(tokens::muted_text(cx).opacity(opacity))
        });
        Some(
            h_flex()
                .debug_selector(|| "working-line".into())
                .pl(rpx(6.))
                .pb_1()
                .gap_2()
                .text_size(rems(0.8125))
                .text_color(tokens::muted_text(cx).opacity(0.85))
                .child(h_flex().gap(rpx(3.)).children(dots))
                // The TUI's words: its working message, by default "Thinking...", then the time.
                .child(format!("{label} {}", working_timer(secs)))
                .into_any_element(),
        )
    }

    /// The shown transcript's working line and seconds: a child agent's from
    /// its reported activity and start, the main session's from its turn.
    /// None while it is idle.
    pub(super) fn working_status(&self) -> Option<(String, u64)> {
        if self.child.is_some() {
            let live = self.shown_agent()?.live.as_ref()?;
            let secs = super::sidebar::unix_now_ms().saturating_sub(live.started_ms()) / 1000;
            let tool = match live {
                LiveActivity::Tool { name, .. } => Some(name.as_str()),
                LiveActivity::Thinking { .. } => None,
            };
            return Some((working_label(tool), secs));
        }
        let secs = self.run_started?.elapsed().as_secs();
        let label = match &self.working_message {
            Some(message) => message.clone(),
            None => working_label(self.main.running_tool()),
        };
        Some((label, secs))
    }

    fn render_submitting(&self, cx: &App) -> Option<AnyElement> {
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
        let attachments = if self.summary_edit.is_none() {
            self.render_attachments(cx)
        } else {
            None
        };
        let toolbar = if self.summary_edit.is_none() {
            self.render_toolbar(cx)
        } else {
            h_flex()
        };
        let theme = cx.theme();
        v_flex()
            .w_full()
            .rounded(px(20.))
            .border_1()
            .border_color(if focused {
                theme.ring.opacity(0.45)
            } else {
                theme.border
            })
            .bg(theme.group_box)
            .child(
                v_flex()
                    .px_4()
                    .pt_3()
                    .pb_1()
                    .children(attachments)
                    .when_some(self.summary_edit.as_ref(), |el, edit| {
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
        div()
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
                if this.summary_edit.is_none() && this.paste_image(cx) {
                    cx.stop_propagation();
                }
            }))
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
            .child(
                Textarea::new(&self.input).appearance(false).disabled(
                    self.summary_edit
                        .as_ref()
                        .is_some_and(|edit| !edit.is_editable()),
                ),
            )
            .into_any_element()
    }

    /// Attachments as 64 px chips with a remove button: images as
    /// thumbnails, other files by name; dimmed with a spinner while copying
    /// to another machine.
    fn render_attachments(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.attachments.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let chips = self.attachments.iter().enumerate().map(|(ix, path)| {
            let state = self.upload_state(path);
            let copying = matches!(state, Some(UploadState::Copying(_)));
            let owner = self.draft_owner.clone();
            let file = std::sync::Arc::<std::path::Path>::from(path.as_path());
            div()
                .id(file.clone())
                .relative()
                .size(rpx(64.))
                .overflow_hidden()
                .rounded_lg()
                .border_1()
                .border_color(match state {
                    Some(UploadState::Failed(_)) => theme.danger,
                    _ => theme.border.opacity(0.8),
                })
                .bg(theme.background)
                .tooltip({
                    let tip = match state {
                        Some(UploadState::Failed(error)) => {
                            format!("{}\n{error}", path.display())
                        }
                        Some(UploadState::Copying(_)) => {
                            format!("{}\nCopying...", path.display())
                        }
                        _ => path.display().to_string(),
                    };
                    move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    }
                })
                // Dimmed with a spinner over it while copying.
                .child(
                    div()
                        .size_full()
                        .when(copying, |el| el.opacity(0.5))
                        .child(attachment_preview(path)),
                )
                .when(copying, |el| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Spinner::new().color(theme.foreground)),
                    )
                })
                .child(
                    div()
                        .id("remove-attachment")
                        .debug_selector(|| format!("remove-attachment-{ix}"))
                        .absolute()
                        .top_1()
                        .right_1()
                        .size(rpx(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .bg(theme.background.opacity(0.8))
                        .hover(|el| el.bg(theme.background.opacity(0.9)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.body_view()
                                && this.draft_owner == owner
                                && this.selected == owner
                            {
                                this.remove_attachment(&file, cx);
                            }
                        }))
                        .child(Icon::new(Lucide::X).size(rpx(12.))),
                )
        });
        Some(
            h_flex()
                .id(SharedString::from(format!(
                    "attachments:{:?}",
                    self.draft_owner
                )))
                .mb_3()
                .flex_wrap()
                .gap_2()
                .children(chips)
                .into_any_element(),
        )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let running = self.main.is_running();
        let has_content =
            !self.input.read(cx).value().trim().is_empty() || !self.attachments.is_empty();
        let muted = tokens::muted_text(cx).opacity(0.85);
        let model_button = Button::new("composer-model")
            .ghost()
            .small()
            .label(self.toolbar_model_label())
            .dropdown_caret(true)
            .text_color(muted)
            .tooltip("Pick a model (Ctrl+M)")
            .on_click(cx.listener(|this, _, _, cx| this.request_composer_model_picker("", cx)));
        let thinking = self.render_effort_selector(cx);
        let attach = Button::new("composer-attach")
            .ghost()
            .small()
            .icon(Icon::new(Lucide::Paperclip))
            .text_color(muted)
            .disabled(self.composer_pending())
            .tooltip("Attach files (or drop them on the window)")
            .on_click(cx.listener(|this, _, _, cx| this.pick_attachments(cx)));
        let mode = self.render_enter_mode(muted, cx);
        let main_view = self.child.is_none();
        let primary = if main_view && running && !has_content {
            self.render_stop(cx)
        } else {
            self.render_send(has_content && self.composer_recipient_available(), cx)
        };
        h_flex()
            .px_3()
            .pb_2()
            .gap_2()
            .justify_between()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .overflow_hidden()
                    .child(attach)
                    .child(model_button)
                    .when_some(thinking, |el, thinking| {
                        el.child(Self::separator(cx)).child(thinking)
                    })
                    .when_some(self.render_fast_selector(cx), |el, fast| {
                        el.child(Self::separator(cx)).child(fast)
                    })
                    .when(main_view, |el| {
                        el.child(Self::separator(cx)).child(
                            div()
                                .debug_selector(|| "composer-enter-mode".into())
                                .child(mode),
                        )
                    }),
            )
            .child(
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
                    .child(primary),
            )
    }

    /// What Enter does while a turn runs: steer it or queue a follow-up.
    fn render_enter_mode(&self, color: Hsla, cx: &mut Context<Self>) -> Button {
        let (icon, label, tip) = if self.enter_queues {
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
            .ghost()
            .small()
            .icon(Icon::new(icon))
            .label(label)
            .text_color(color)
            .tooltip(tip)
            .on_click(cx.listener(|this, _, _, cx| {
                if this.child.is_none() && !this.body_view() {
                    this.enter_queues = !this.enter_queues;
                    cx.notify();
                }
            }))
    }

    fn render_effort_selector(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let child = self.child.as_ref().map(|c| c.id.clone());
        let (current, levels, tip) = if child.is_some() {
            let agent = self.shown_agent()?;
            if !agent.can_set_effort() {
                return None;
            }
            (
                agent.thinking_level.clone(),
                crate::footer::THINKING_LEVELS
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                "Set sub-agent effort",
            )
        } else {
            let levels = self.footer.thinking_levels();
            if levels.len() <= 1 {
                return None;
            }
            (
                Some(self.footer.thinking().unwrap_or("off").to_owned()),
                levels.to_vec(),
                "Thinking level (Shift+Tab)",
            )
        };
        let label = current
            .as_deref()
            .map(level_title)
            .unwrap_or_else(|| "Effort".into());
        let owner = self.selected.clone();
        let view = cx.entity().downgrade();
        let button = Button::new("composer-thinking")
            .ghost()
            .small()
            .icon(Icon::new(Lucide::Brain))
            .label(label.clone())
            .dropdown_caret(true)
            .text_color(tokens::muted_text(cx).opacity(0.85))
            .tooltip(tip)
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                levels.iter().fold(menu, |menu, level| {
                    let (view, owner, child, pick) =
                        (view.clone(), owner.clone(), child.clone(), level.clone());
                    menu.item(
                        PopupMenuItem::new(level_title(level))
                            .checked(Some(level) == current.as_ref())
                            .on_click(move |_, _, cx| {
                                if let Err(err) = view.update(cx, |this, cx| {
                                    this.apply_composer_effort(
                                        owner.as_ref(),
                                        child.as_deref(),
                                        &pick,
                                        cx,
                                    );
                                }) {
                                    log::warn!("set thinking level: {err}");
                                }
                            }),
                    )
                })
            });
        Some(
            div()
                .debug_selector(move || format!("composer-effort-{label}"))
                .child(button)
                .into_any_element(),
        )
    }

    fn composer_fast_mode(&self) -> Option<&'static str> {
        if self.child.is_some() || !self.commands.contains("fast") {
            return None;
        }
        self.footer.fast_mode()
    }

    fn render_fast_selector(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let current = self.composer_fast_mode()?;
        let owner = self.selected.clone()?;
        let attached = self.selected_host()?.attachment()?;
        let view = cx.entity().downgrade();
        let button = Button::new("composer-fast-mode")
            .ghost()
            .small()
            .label(format!("Fast: {current}"))
            .dropdown_caret(true)
            .disabled(attached.read_only)
            .text_color(tokens::muted_text(cx).opacity(0.85))
            .tooltip("Fast mode for this session")
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                [("off", "Off"), ("on", "On"), ("ultra", "Ultra")]
                    .into_iter()
                    .fold(menu, |menu, (mode, label)| {
                        let view = view.clone();
                        let owner = owner.clone();
                        menu.item(PopupMenuItem::new(label).checked(mode == current).on_click(
                            move |_, _, cx| {
                                if let Err(err) = view.update(cx, |this, cx| {
                                    this.apply_composer_fast_mode(&owner, mode, cx)
                                }) {
                                    log::warn!("set fast mode: {err}");
                                }
                            },
                        ))
                    })
            });
        Some(
            div()
                .debug_selector(move || format!("composer-fast-{current}"))
                .child(button)
                .into_any_element(),
        )
    }

    fn apply_composer_fast_mode(
        &mut self,
        owner: &super::hosts::Selected,
        mode: &str,
        cx: &mut Context<Self>,
    ) {
        if self.selected.as_ref() != Some(owner) || self.composer_fast_mode().is_none() {
            return;
        }
        if self
            .selected_host()
            .and_then(|host| host.attachment())
            .is_none_or(|a| a.read_only)
        {
            return;
        }
        self.send(json!({"type":"prompt", "message":format!("/fast {mode}"), "streamingBehavior":"steer"}), cx);
    }

    fn apply_composer_effort(
        &mut self,
        owner: Option<&super::hosts::Selected>,
        child: Option<&str>,
        level: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.composer_targets(owner, child) {
            return;
        }
        match child {
            Some(id) => self.set_child_effort(id, level, cx),
            None => self.set_thinking_level(level, cx),
        }
    }

    fn composer_targets(
        &self,
        owner: Option<&super::hosts::Selected>,
        child: Option<&str>,
    ) -> bool {
        self.selected.as_ref() == owner && self.child.as_ref().map(|c| c.id.as_str()) == child
    }

    /// Context usage for the toolbar, e.g. `30% context`.
    fn context_label(&self) -> Option<String> {
        let percent = match &self.child {
            Some(child) => child.context_percent,
            None => self.footer.context_percent(),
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
            .text_color(gpui_kit::white())
    }

    fn render_stop(&self, cx: &Context<Self>) -> AnyElement {
        let session = self.selected.clone();
        let started = self.run_started;
        // Preserve a held click across repaints of this turn, but not across turns or sessions.
        let id = SharedString::from(format!("composer-stop:{session:?}:{started:?}"));
        Self::primary_button(id, "composer-stop")
            .bg(tokens::stop())
            .cursor_pointer()
            .hover(|el| el.bg(tokens::stop().opacity(1.0)))
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new("Stop (Esc)").build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.body_view()
                    && this.selected == session
                    && this.child.is_none()
                    && this.main.is_running()
                    && this.run_started == started
                {
                    this.abort(cx);
                }
            }))
            .child(Icon::new(Lucide::Square).size(rpx(14.)))
            .into_any_element()
    }

    fn send_tooltip(&self) -> &'static str {
        if self.child.is_some() {
            return "Steer (Enter)";
        }
        match (self.main.is_running(), self.enter_queues) {
            (true, true) => "Queue follow-up (Enter)",
            (true, false) => "Steer (Enter)",
            _ => "Send (Enter)",
        }
    }

    fn render_send(&self, enabled: bool, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let tip = self.send_tooltip();
        // A repaint between press and release must not transfer the click to another recipient.
        let owner = self.selected.clone();
        let child = self.child.as_ref().map(|c| c.id.clone());
        let id = SharedString::from(format!("composer-send:{owner:?}:{child:?}"));
        Self::primary_button(id, "composer-send")
            .bg(theme.primary.opacity(0.9))
            .when(!enabled, |el| el.opacity(0.3))
            .when(enabled, |el| {
                el.cursor_pointer()
                    .hover(|el| el.bg(theme.primary))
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
