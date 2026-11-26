//! The settings panel the sidebar's Settings entry opens above the composer:
//! the session settings pi's RPC can change (thinking level, how steering
//! and follow-up messages are delivered, auto-compaction).

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;

const QUEUE_MODES: [(&str, &str); 2] = [("all", "All at once"), ("one-at-a-time", "One at a time")];

impl ChatView {
    /// Send a settings command, then reload the state the panel shows.
    fn change_setting(&mut self, command: Value, cx: &mut Context<Self>) {
        self.send(command, cx);
        self.send(json!({"type": "get_state"}), cx);
    }

    pub(super) fn render_settings(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.settings_open {
            return None;
        }
        let label_color = cx.theme().muted_foreground;
        let row = |label: &'static str, control: Stateful<Div>| {
            h_flex()
                .gap_3()
                .child(
                    div()
                        .w(px(132.))
                        .flex_none()
                        .text_xs()
                        .text_color(label_color)
                        .child(label),
                )
                .child(control)
        };
        let thinking = self.footer.thinking().unwrap_or_default();
        let levels: Vec<Choice> = self
            .footer
            .thinking_levels()
            .iter()
            .map(|level| Choice {
                label: level.clone().into(),
                selected: level == thinking,
                command: json!({"type": "set_thinking_level", "level": level}),
            })
            .collect();
        let queue = |command: &'static str, current: Option<&str>| -> Vec<Choice> {
            QUEUE_MODES
                .iter()
                .map(|(mode, label)| Choice {
                    label: (*label).into(),
                    selected: current == Some(*mode),
                    command: json!({"type": command, "mode": mode}),
                })
                .collect()
        };
        let steering = queue("set_steering_mode", self.footer.steering_mode());
        let follow_up = queue("set_follow_up_mode", self.footer.follow_up_mode());
        let compaction = self.footer.auto_compaction();
        let toggles: Vec<Choice> = [(true, "On"), (false, "Off")]
            .into_iter()
            .map(|(enabled, label)| Choice {
                label: label.into(),
                selected: compaction == Some(enabled),
                command: json!({"type": "set_auto_compaction", "enabled": enabled}),
            })
            .collect();
        let thinking = self.segmented("setting-thinking", levels, cx);
        let steering = self.segmented("setting-steering", steering, cx);
        let follow_up = self.segmented("setting-follow-up", follow_up, cx);
        let toggles = self.segmented("setting-compaction", toggles, cx);
        Some(
            super::header::panel(cx)
                .gap_2p5()
                .child(
                    h_flex()
                        .justify_between()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child("Settings"),
                        )
                        .child(
                            Button::new("settings-close")
                                .label("Done")
                                .ghost()
                                .xsmall()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings_open = false;
                                    cx.notify();
                                })),
                        ),
                )
                .child(row("Thinking level", thinking))
                .child(row("Steering messages", steering))
                .child(row("Follow-up messages", follow_up))
                .child(row("Auto-compaction", toggles))
                .into_any_element(),
        )
    }

    /// A segmented control: one bordered group whose selected option is filled.
    fn segmented(
        &self,
        id: &'static str,
        options: Vec<Choice>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (selected_bg, foreground, muted, hover, border) = (
            theme.secondary_active,
            theme.foreground,
            theme.muted_foreground,
            theme.accent,
            theme.border,
        );
        h_flex()
            .id(id)
            .p(px(2.))
            .gap(px(2.))
            .rounded_lg()
            .border_1()
            .border_color(border)
            .children(options.into_iter().enumerate().map(|(index, option)| {
                let Choice {
                    label,
                    selected,
                    command,
                } = option;
                div()
                    .id(SharedString::from(format!("{id}-{index}")))
                    .h(px(22.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .text_xs()
                    .cursor_pointer()
                    .map(|item| {
                        if selected {
                            item.bg(selected_bg).text_color(foreground)
                        } else {
                            item.text_color(muted).hover(|item| item.bg(hover))
                        }
                    })
                    .child(label)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.change_setting(command.clone(), cx)),
                    )
            }))
    }
}

/// One option of a [`ChatView::segmented`] control and the command that selects it.
struct Choice {
    label: SharedString,
    selected: bool,
    command: Value,
}
