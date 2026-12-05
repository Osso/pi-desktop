//! The composer, as T3 Code's `ChatComposer.tsx`: a 20 px-radius card with
//! the attachment chips and the text field over a toolbar: attach (paperclip), model picker,
//! thinking level, the Enter mode (steer or queue while a turn runs), and
//! the round send/stop button. Above it, the "Thinking... 12s" indicator.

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
use crate::theme::tokens;

/// Max width of the composer (T3 Code's `max-w-208`).
pub(super) const COMPOSER_WIDTH: f32 = 832.;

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

fn toolbar_model_label(
    child_selected: bool,
    child_model: Option<&str>,
    main_model: Option<String>,
) -> String {
    if child_selected {
        child_model.unwrap_or("No model").to_owned()
    } else {
        main_model.unwrap_or_else(|| "No model".to_owned())
    }
}

impl ChatView {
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
        let started = self.run_started?;
        let secs = started.elapsed().as_secs();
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
                .pl(rpx(6.))
                .pb_1()
                .gap_2()
                .text_size(rems(0.8125))
                .text_color(tokens::muted_text(cx).opacity(0.85))
                .child(h_flex().gap(rpx(3.)).children(dots))
                // The TUI's words: its working message, by default "Thinking...", then the time.
                .child(format!("{} {}", self.working_label(), working_timer(secs)))
                .into_any_element(),
        )
    }

    /// pi's working message, else what runs: "Waiting for agents..." during
    /// `wait_agent`, "Running <tool>..." during another tool, else the TUI's
    /// "Thinking...".
    fn working_label(&self) -> String {
        if let Some(message) = &self.working_message {
            return message.clone();
        }
        match self.main.running_tool() {
            Some("wait_agent") => "Waiting for agents...".into(),
            Some(tool) => format!("Running {tool}..."),
            None => "Thinking...".into(),
        }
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
        let attachments = self.render_attachments(cx);
        let toolbar = self.render_toolbar(cx);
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
                v_flex().px_4().pt_3().pb_1().children(attachments).child(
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
            .capture_action(cx.listener(|this, enter: &Enter, _, cx| {
                if !enter.shift && !this.composer_recipient_available() {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Paste, _, cx| {
                if this.paste_image(cx) {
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
            .child(Textarea::new(&self.input).appearance(false))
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
        let chips: Vec<AnyElement> = self
            .attachments
            .iter()
            .enumerate()
            .map(|(ix, path)| {
                let state = self.upload_state(path);
                let copying = matches!(state, Some(UploadState::Copying(_)));
                let content = if attach::image_mime_type(path).is_some() {
                    img(path.clone())
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .into_any_element()
                } else {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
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
                };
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
                            gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                .build(window, cx)
                        }
                    })
                    // Dimmed with a spinner over it while copying.
                    .child(
                        div()
                            .size_full()
                            .when(copying, |el| el.opacity(0.5))
                            .child(content),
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
                    .into_any_element()
            })
            .collect();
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
        let model = toolbar_model_label(
            self.child.is_some(),
            self.shown_agent().and_then(|agent| agent.model.as_deref()),
            self.footer.model_label(),
        );
        let model_button = Button::new("composer-model")
            .ghost()
            .small()
            .label(model)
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
        let queue = self.enter_queues;
        let mode = Button::new("composer-enter-mode")
            .ghost()
            .small()
            .icon(Icon::new(if queue {
                Lucide::ListEnd
            } else {
                Lucide::CornerDownRight
            }))
            .label(if queue { "Queue" } else { "Steer" })
            .text_color(muted)
            .tooltip(if queue {
                "While a turn runs, Enter queues a follow-up. Click to steer instead."
            } else {
                "While a turn runs, Enter steers it. Click to queue follow-ups instead."
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.enter_queues = !this.enter_queues;
                cx.notify();
            }));
        let main_view = self.child.is_none();
        let primary = if main_view && running && !has_content {
            self.render_stop(cx)
        } else {
            self.render_send(
                has_content && self.composer_recipient_available(),
                running,
                cx,
            )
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
                    .when(main_view, |el| el.child(Self::separator(cx)).child(mode)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .when_some(self.context_label(), |el, label| {
                        el.child(
                            div()
                                .text_size(rems(0.75))
                                .text_color(tokens::muted_text(cx).opacity(0.8))
                                .child(label),
                        )
                    })
                    .child(primary),
            )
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
        self.footer
            .context_percent()
            .map(|p| format!("{p:.0}% context"))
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

    fn render_send(&self, enabled: bool, running: bool, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let tip = match (running, self.enter_queues) {
            (true, true) => "Queue follow-up (Enter)",
            (true, false) => "Steer (Enter)",
            _ => "Send (Enter)",
        };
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
mod tests {
    use super::{level_title, toolbar_model_label, working_timer};

    #[test]
    fn working_timer_matches_t3_code() {
        assert_eq!(working_timer(12), "12s");
        assert_eq!(working_timer(185), "3m 5s");
        assert_eq!(working_timer(180), "3m");
        assert_eq!(working_timer(3720), "1h 2m");
        assert_eq!(working_timer(3600), "1h");
    }

    #[test]
    fn child_model_label_does_not_fall_back_to_the_main_model() {
        assert_eq!(
            toolbar_model_label(
                true,
                Some("proxy/gpt-6-luna"),
                Some("proxy/gpt-6.2-astra".into()),
            ),
            "proxy/gpt-6-luna"
        );
        assert_eq!(
            toolbar_model_label(false, None, Some("proxy/gpt-6.2-astra".into()),),
            "proxy/gpt-6.2-astra"
        );
        assert_eq!(
            toolbar_model_label(true, None, Some("parent-model".into())),
            "No model"
        );
        assert_eq!(toolbar_model_label(false, None, None), "No model");
    }

    #[gpui_kit::test]
    fn removing_an_attachment_cannot_remove_a_file_that_moved_under_the_pointer(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use gpui_kit::{MouseButton, VisualTestContext};
        use std::path::PathBuf;
        for repaint in [false, true] {
            let (window, chat) = open_chat(cx);
            draw(cx, window);
            let original = PathBuf::from("original.txt");
            let restored = PathBuf::from("restored.txt");
            chat.update(cx, |chat, cx| {
                chat.attachments.push(original.clone());
                cx.notify();
            });
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let at = visual.debug_bounds("remove-attachment-0").unwrap().center();
            visual.simulate_mouse_down(at, MouseButton::Left, Default::default());
            chat.update(&mut visual, |chat, cx| {
                chat.attachments.insert(0, restored.clone());
                if repaint {
                    cx.notify();
                }
            });
            if repaint {
                draw(&mut visual, window);
            }
            visual.simulate_mouse_up(at, MouseButton::Left, Default::default());
            let expected = if repaint {
                vec![restored, original]
            } else {
                vec![restored]
            };
            chat.read_with(&visual, |chat, _| assert_eq!(chat.attachments, expected));
        }
    }

    #[gpui_kit::test]
    fn an_attachment_remove_click_cannot_edit_a_draft_hidden_by_the_inbox(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::{
            View,
            tests::{click_before_repaint, draw, open_chat},
        };
        use gpui_kit::VisualTestContext;
        let (window, chat) = open_chat(cx);
        draw(cx, window);
        chat.update(cx, |chat, cx| {
            chat.attachments.push("report.txt".into());
            cx.notify();
        });
        draw(cx, window);
        let at = VisualTestContext::from_window(window, cx)
            .debug_bounds("remove-attachment-0")
            .unwrap()
            .center();
        click_before_repaint(cx, window, &chat, at, |chat, cx| {
            chat.view = View::Inbox { open: None };
            cx.notify();
        });
        chat.read_with(cx, |chat, _| {
            assert!(chat.inbox_shown());
            assert_eq!(chat.attachments, [std::path::PathBuf::from("report.txt")]);
        });
        cx.simulate_keystrokes(window, "escape");
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let chip = visual
            .debug_bounds("remove-attachment-0")
            .expect("attachment must survive the inbox visit");
        visual.simulate_click(chip.center(), Default::default());
        chat.read_with(&visual, |chat, _| assert!(chat.attachments.is_empty()));
    }

    #[gpui_kit::test]
    fn refreshing_a_running_turn_preserves_its_timer_until_an_idle_snapshot(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use serde_json::json;
        let (_, chat) = crate::app::tests::open_chat(cx);
        chat.update(cx, |chat, cx| {
            let state = |streaming| json!({"type":"response", "command":"get_state", "success":true, "data":{"isStreaming":streaming}});
            chat.apply_rpc(state(true), cx);
            let start = chat.run_started.expect("mid-turn attach starts the timer");
            assert!(chat.main.is_running());
            chat.apply_rpc(state(true), cx);
            assert_eq!(chat.run_started, Some(start));
            chat.apply_rpc(json!({"type":"response", "command":"get_state", "success":false, "error":"unavailable"}), cx);
            assert!(chat.main.is_running());
            assert_eq!(chat.run_started, Some(start));
            chat.apply_rpc(state(false), cx);
            assert!(!chat.main.is_running());
            assert_eq!(chat.run_started, None);
        });
    }

    #[gpui_kit::test]
    fn a_stop_click_only_aborts_the_visible_session_and_turn(cx: &mut gpui_kit::TestAppContext) {
        use crate::app::tests::{click_before_repaint, draw, open_chat};
        use gpui_kit::VisualTestContext;
        use serde_json::json;
        type Change = fn(&mut super::ChatView, &mut gpui_kit::Context<super::ChatView>);
        let changes: [Option<Change>; 5] = [
            None,
            Some(|chat, cx| {
                chat.view = crate::app::View::Inbox { open: None };
                cx.notify();
            }),
            Some(|chat, cx| {
                chat.apply_rpc(json!({"type":"agent_settled"}), cx);
                chat.apply_rpc(json!({"type":"agent_start"}), cx);
            }),
            Some(|chat, cx| chat.apply_rpc(json!({"type":"agent_settled"}), cx)),
            Some(|chat, cx| {
                attach_test_session(chat, "s2", "r2", cx);
                chat.main.set_running(true);
            }),
        ];
        for change in changes {
            let (window, chat) = open_chat(cx);
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                let second = json!({"sessionId":"s2", "cwd":"/fixture", "status":"running", "owner":"server", "runtimeInstanceId":"r2"});
                chat.hosts.list[0].sessions.push(crate::server::SessionSummary::from_value(&second).unwrap());
                chat.apply_rpc(json!({"type":"agent_start"}), cx);
                chat.hosts.take_outbox(0);
                cx.notify();
            });
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let at = visual
                .debug_bounds("composer-stop")
                .expect("Stop shown")
                .center();
            click_before_repaint(cx, window, &chat, at, |chat, cx| {
                if let Some(change) = change {
                    change(chat, cx);
                }
            });
            let aborted = chat
                .update(cx, |chat, _| chat.hosts.take_outbox(0))
                .iter()
                .any(|frame| frame["command"]["type"] == "abort");
            assert_eq!(aborted, change.is_none());
        }
    }

    #[gpui_kit::test]
    fn repainting_stop_for_a_new_turn_does_not_transfer_the_held_click(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use gpui_kit::{MouseButton, VisualTestContext};
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.apply_rpc(json!({"type":"agent_start"}), cx);
            chat.hosts.take_outbox(0);
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let at = visual
            .debug_bounds("composer-stop")
            .expect("first turn's Stop")
            .center();
        visual.simulate_mouse_down(at, MouseButton::Left, Default::default());
        chat.update(&mut visual, |chat, cx| {
            chat.apply_rpc(json!({"type":"agent_settled"}), cx);
            chat.apply_rpc(json!({"type":"agent_start"}), cx);
        });
        draw(&mut visual, window);
        let next = visual
            .debug_bounds("composer-stop")
            .expect("second turn's Stop");
        assert!(next.contains(&at));
        visual.simulate_mouse_up(at, MouseButton::Left, Default::default());
        let sent = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
        assert!(
            !sent.iter().any(|frame| frame["command"]["type"] == "abort"),
            "old click aborted the new turn: {sent:?}"
        );
        visual.simulate_mouse_down(next.center(), MouseButton::Left, Default::default());
        draw(&mut visual, window);
        visual.simulate_mouse_up(next.center(), MouseButton::Left, Default::default());
        let sent = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0]["command"]["type"], "abort");
    }

    fn attach_test_session(
        chat: &mut super::ChatView,
        id: &str,
        runtime: &str,
        cx: &mut gpui_kit::Context<super::ChatView>,
    ) {
        chat.open_session(0, id, cx);
        let attach = chat
            .hosts
            .take_outbox(0)
            .into_iter()
            .find(|frame| frame["type"] == "attach_session")
            .expect("attach request");
        let response = serde_json::json!({"type":"response", "id":attach["id"], "command":"attach_session", "success":true,
            "data":{"mode":"control", "runtimeInstanceId":runtime, "firstSequence":0, "snapshot":{"get_messages":{"messages":[]}}}});
        for event in chat.hosts.receive(0, response) {
            chat.on_hub_event(0, event, cx);
        }
    }

    /// A send (Enter or the Send button) that lands after another session
    /// attached but before the composer was redrawn sends nothing there; the
    /// text goes back to the draft of the session it was typed in.
    #[gpui_kit::test]
    fn changing_agents_during_a_send_click_keeps_the_draft_until_a_fresh_click(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{click_before_repaint, draw, open_chat};
        use gpui_kit::VisualTestContext;
        use serde_json::json;
        for (from, to, repaint) in [
            (None, Some("b"), false),
            (Some("a"), None, false),
            (Some("a"), Some("b"), false),
            (Some("a"), Some("b"), true),
        ] {
            let (window, chat) = open_chat(cx);
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.agents.load(&[
                    json!({"id":"a","lifecycle":"running"}),
                    json!({"id":"b","lifecycle":"running"}),
                ]);
                chat.select_agent(from.map(str::to_owned), cx);
                chat.hosts.take_outbox(0);
            });
            draw(cx, window);
            cx.simulate_input(window, "Review my notes");
            draw(cx, window);
            let at = VisualTestContext::from_window(window, cx)
                .debug_bounds("composer-send")
                .unwrap()
                .center();
            let switch = |chat: &mut super::ChatView,
                          cx: &mut gpui_kit::Context<super::ChatView>| {
                chat.select_agent(to.map(str::to_owned), cx);
                chat.hosts.take_outbox(0);
            };
            if repaint {
                let mut visual = VisualTestContext::from_window(window, cx);
                visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
                chat.update(&mut visual, switch);
                draw(&mut visual, window);
                visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
            } else {
                click_before_repaint(cx, window, &chat, at, switch);
            }
            chat.update(cx, |chat, cx| {
                let sent = chat.hosts.take_outbox(0);
                assert!(
                    sent.is_empty(),
                    "stale Send from {from:?} to {to:?}: {sent:?}"
                );
                assert_eq!(chat.input.read(cx).value(), "Review my notes");
            });
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let at = visual.debug_bounds("composer-send").unwrap().center();
            visual.simulate_click(at, Default::default());
            let sent = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
            assert_eq!(sent.len(), 1, "{sent:?}");
            let command = &sent[0]["command"];
            assert_eq!(
                command["type"],
                if to.is_some() {
                    "steer_agent"
                } else {
                    "prompt"
                }
            );
            assert_eq!(command["agentId"].as_str(), to);
            assert_eq!(command["message"], "Review my notes");
        }
    }

    #[gpui_kit::test]
    fn opening_the_inbox_during_a_send_click_preserves_the_draft(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::{
            View,
            tests::{click_before_repaint, draw, open_chat},
        };
        use gpui_kit::VisualTestContext;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| {
            chat.links.clear();
            chat.hosts.take_outbox(0);
        });
        draw(cx, window);
        cx.simulate_input(window, "Keep this draft");
        draw(cx, window);
        let at = VisualTestContext::from_window(window, cx)
            .debug_bounds("composer-send")
            .expect("Send button")
            .center();
        click_before_repaint(cx, window, &chat, at, |chat, cx| {
            chat.view = View::Inbox { open: None };
            cx.notify();
        });
        chat.update(cx, |chat, cx| {
            let sent = chat.hosts.take_outbox(0);
            assert!(sent.is_empty(), "stale Send sent {sent:?}");
            assert_eq!(chat.input.read(cx).value(), "Keep this draft");
            assert!(chat.inbox_shown());
        });
    }

    #[gpui_kit::test]
    fn a_send_before_the_switch_is_redrawn_keeps_the_text_with_its_session(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use gpui_kit::VisualTestContext;
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            let second = json!({"sessionId":"s2", "cwd":"/fixture", "status":"running", "owner":"server", "runtimeInstanceId":"r2"});
            chat.hosts.list[0].sessions.push(crate::server::SessionSummary::from_value(&second).unwrap());
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_input(window, "for s1 only");
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        chat.update_in(&mut visual, |chat, window, cx| {
            attach_test_session(chat, "s2", "r2", cx);
            chat.hosts.take_outbox(0);
            chat.submit(window, cx);
        });
        visual.run_until_parked();
        draw(&mut visual, window);
        chat.update(&mut visual, |chat, cx| {
            let sent = chat.hosts.take_outbox(0);
            assert!(
                sent.iter().all(|f| f["command"]["type"] != "prompt"),
                "{sent:?}"
            );
            assert_eq!(chat.input.read(cx).value(), "");
            attach_test_session(chat, "s1", "r1", cx);
            cx.notify();
        });
        draw(&mut visual, window);
        chat.read_with(&visual, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "for s1 only");
        });
    }

    #[gpui_kit::test]
    fn a_child_missing_from_the_agent_list_cannot_show_the_parent_stop_button(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use gpui_kit::VisualTestContext;
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.main.set_running(true);
            chat.agents.load(&[json!({"id":"child-1", "agentType":"implement", "lifecycle":"running"})]);
            chat.select_agent(Some("child-1".into()), cx);
            chat.apply_rpc(json!({"type":"response", "command":"get_agents", "success":true, "data":{"agents":[]}}), cx);
            chat.hosts.take_outbox(0);
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        if let Some(stop) = visual.debug_bounds("composer-stop") {
            visual.simulate_click(stop.center(), Default::default());
        }
        let frames = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
        assert!(frames.is_empty(), "child view sent {frames:?}");
        assert!(visual.debug_bounds("composer-stop").is_none());
        chat.update(&mut visual, |chat, cx| chat.select_main(cx));
        draw(&mut visual, window);
        assert!(visual.debug_bounds("composer-stop").is_some());
    }

    #[gpui_kit::test]
    fn enter_keeps_the_draft_when_the_selected_child_can_no_longer_receive_it(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use serde_json::json;
        for finished_list in [
            json!([]),
            json!([{"id":"helper", "agentType":"implement", "lifecycle":"completed"}]),
        ] {
            let (window, chat) = open_chat(cx);
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.agents.load(&[
                    json!({"id":"helper", "lifecycle":"running", "agentType":"implement"}),
                ]);
                chat.select_agent(Some("helper".into()), cx);
                chat.hosts.take_outbox(0);
            });
            draw(cx, window);
            cx.simulate_input(window, "Check the report");
            chat.update(cx, |chat, cx| {
                assert_eq!(chat.input.read(cx).value(), "Check the report", "draft before Enter");
                chat.apply_rpc(json!({"type":"response", "command":"get_agents", "success":true, "data":{"agents":finished_list}}), cx);
            });
            cx.simulate_keystrokes(window, "enter");
            chat.update(cx, |chat, cx| {
                let sent = chat.hosts.take_outbox(0);
                assert!(sent.is_empty(), "unexpected commands: {sent:?}");
                assert_eq!(chat.input.read(cx).value(), "Check the report");
            });
        }
    }

    #[gpui_kit::test]
    fn sub_agent_effort_menu_sends_only_the_child_setting(cx: &mut gpui_kit::TestAppContext) {
        use crate::app::tests::{draw, open_chat};
        use gpui_kit::VisualTestContext;
        use serde_json::json;
        for completed in [false, true] {
            let (window, chat) = open_chat(cx);
            chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.agents.load(&[json!({"id":"child-1", "agentType":"implement", "lifecycle":"running", "model":{"providerId":"proxy", "modelId":"astra", "thinkingLevel":"high"}})]);
            chat.select_agent(Some("child-1".into()), cx);
            chat.hosts.take_outbox(0);
        });
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let trigger = visual
                .debug_bounds("composer-effort-High")
                .expect("child effort beside model");
            visual.simulate_click(trigger.center(), Default::default());
            draw(&mut visual, window);
            if completed {
                chat.update(&mut visual, |chat, _| {
                chat.agents.update(&json!({"id":"child-1", "agentType":"implement", "lifecycle":"completed", "revision":2}));
            });
            }
            visual.simulate_keystrokes("down enter");
            let sent = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
            let commands: Vec<_> = sent.iter().map(|f| &f["command"]).collect();
            if completed {
                assert!(commands.is_empty(), "finished child: {commands:?}");
                continue;
            }
            assert_eq!(commands.len(), 1, "{commands:?}");
            assert_eq!(commands[0]["type"], "call_tool");
            assert_eq!(commands[0]["toolName"], "set_agent_model");
            assert_eq!(commands[0]["params"]["agentId"], "child-1");
            assert_eq!(commands[0]["params"]["thinkingLevel"], "off");
        }
    }

    #[gpui_kit::test]
    fn fast_selector_follows_session_status_and_preserves_the_draft(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use gpui_kit::VisualTestContext;
        use serde_json::json;
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.commands.load(&[json!({"name":"fast"})]);
            chat.apply_rpc(json!({"type":"response","command":"get_state","success":true,"data":{"model":{"provider":"openai-codex","id":"gpt-test","reasoning":true},"thinkingLevel":"high", "extensionStatuses":{"codex-fast":"fast ultra"}}}), cx);
        });
        draw(cx, window);
        cx.simulate_input(window, "unsent draft");
        let mut visual = VisualTestContext::from_window(window, cx);
        let fast = visual
            .debug_bounds("composer-fast-ultra")
            .expect("Ultra from the RPC snapshot");
        let effort = visual.debug_bounds("composer-effort-High").unwrap();
        assert!(fast.center().x > effort.center().x);
        visual.simulate_click(fast.center(), Default::default());
        draw(&mut visual, window);
        visual.simulate_keystrokes("down enter");
        chat.update(&mut visual, |chat,cx| {
            let frames = chat.hosts.take_outbox(0);
            assert_eq!(frames.len(),1);
            assert_eq!(frames[0]["command"]["message"],"/fast off");
            assert_eq!(chat.input.read(cx).value(),"unsent draft");
            chat.apply_rpc(json!({"type":"extension_ui_request","method":"setStatus","statusKey":"codex-fast"}),cx);
        });
        draw(&mut visual, window);
        assert!(visual.debug_bounds("composer-fast-off").is_some());
        chat.update(&mut visual, |chat, cx| {
            let owner = chat.selected.clone().unwrap();
            chat.select_agent(Some("helper".into()), cx);
            chat.hosts.take_outbox(0);
            chat.apply_composer_fast_mode(&owner, "ultra", cx);
            assert!(chat.hosts.take_outbox(0).is_empty());
        });
        draw(&mut visual, window);
        assert!(visual.debug_bounds("composer-fast-off").is_none());
        chat.update(&mut visual, |chat, cx| {
            chat.select_main(cx);
            chat.apply_rpc(
                json!({"type":"response", "command":"get_commands", "success":true, "data":{}}),
                cx,
            );
            cx.notify();
        });
        draw(&mut visual, window);
        assert!(
            visual.debug_bounds("composer-fast-off").is_some(),
            "a missing command list must not hide Fast"
        );
        chat.update(&mut visual, |chat, cx| {
            chat.apply_rpc(json!({"type":"response", "command":"get_commands", "success":true, "data":{"commands":[]}}), cx);
            cx.notify();
        });
        draw(&mut visual, window);
        assert!(visual.debug_bounds("composer-fast-off").is_none());
    }

    #[test]
    fn thinking_levels_read_as_titles() {
        assert_eq!(level_title("medium"), "Medium");
        assert_eq!(level_title("xhigh"), "XHigh");
        assert_eq!(level_title("off"), "No thinking");
    }
}
