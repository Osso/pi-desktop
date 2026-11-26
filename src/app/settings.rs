//! The settings panel the sidebar's Settings entry opens above the composer:
//! the session settings pi's RPC can change (thinking level, how steering
//! and follow-up messages are delivered, auto-compaction).

use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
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
        let theme = cx.theme();
        let row = |label: &'static str, controls: Vec<Button>| {
            h_flex()
                .gap_3()
                .child(
                    div()
                        .w(px(132.))
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(h_flex().flex_wrap().gap_1().children(controls))
        };
        let thinking = self.footer.thinking().unwrap_or_default();
        let levels: Vec<Button> = self
            .footer
            .thinking_levels()
            .iter()
            .map(|level| {
                let pick = level.clone();
                Button::new(SharedString::from(format!("setting-thinking-{level}")))
                    .label(level.clone())
                    .outline()
                    .xsmall()
                    .selected(level == thinking)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_setting(
                            json!({"type": "set_thinking_level", "level": pick}),
                            cx,
                        )
                    }))
            })
            .collect();
        let queue = |command: &'static str, current: Option<&str>| -> Vec<Button> {
            QUEUE_MODES
                .iter()
                .map(|(mode, label)| {
                    Button::new(SharedString::from(format!("{command}-{mode}")))
                        .label(*label)
                        .outline()
                        .xsmall()
                        .selected(current == Some(*mode))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.change_setting(json!({"type": command, "mode": mode}), cx)
                        }))
                })
                .collect()
        };
        let steering = queue("set_steering_mode", self.footer.steering_mode());
        let follow_up = queue("set_follow_up_mode", self.footer.follow_up_mode());
        let compaction = self.footer.auto_compaction();
        let toggles: Vec<Button> = [(true, "On"), (false, "Off")]
            .into_iter()
            .map(|(enabled, label)| {
                Button::new(SharedString::from(format!("auto-compaction-{label}")))
                    .label(label)
                    .outline()
                    .xsmall()
                    .selected(compaction == Some(enabled))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_setting(
                            json!({"type": "set_auto_compaction", "enabled": enabled}),
                            cx,
                        )
                    }))
            })
            .collect();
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
                .child(row("Thinking level", levels))
                .child(row("Steering messages", steering))
                .child(row("Follow-up messages", follow_up))
                .child(row("Auto-compaction", toggles))
                .into_any_element(),
        )
    }
}
