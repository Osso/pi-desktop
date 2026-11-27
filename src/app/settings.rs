//! The settings panel the sidebar's Settings entry opens above the composer:
//! RPC-controlled queue, retry, compaction and thinking settings, plus bundled themes.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, Theme, ThemeMode, ThemeRegistry, h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use super::rpx;

const QUEUE_MODES: [(&str, &str); 2] = [("all", "All at once"), ("one-at-a-time", "One at a time")];

impl ChatView {
    /// Send a settings command, then reload the state the panel shows.
    fn change_setting(&mut self, mut command: Value, cx: &mut Context<Self>) {
        if command["type"] == "set_auto_retry" {
            let Some(enabled) = command["enabled"].as_bool() else {
                self.notice(
                    "The auto-retry choice has no enabled value".into(),
                    true,
                    cx,
                );
                return;
            };
            command["id"] = json!(format!(
                "settings-auto-retry-{}",
                if enabled { "on" } else { "off" }
            ));
            self.send(command, cx);
            return;
        }
        if command["type"] == "select_theme" {
            self.select_theme(command["name"].as_str().unwrap_or_default(), cx);
            return;
        }
        self.send(command, cx);
        self.send(json!({"type": "get_state"}), cx);
    }

    fn select_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(theme) = ThemeRegistry::global(cx).themes().get(name).cloned() else {
            self.notice(format!("Theme {name:?} is not bundled"), true, cx);
            return;
        };
        let mode = theme.mode;
        match mode {
            ThemeMode::Light => Theme::global_mut(cx).light_theme = theme,
            ThemeMode::Dark => Theme::global_mut(cx).dark_theme = theme,
        }
        Theme::change(mode, None, cx);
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
                        .w(rpx(132.))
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
        let compaction_choices = boolean_choices("set_auto_compaction", compaction);
        let auto_retry_choices = boolean_choices("set_auto_retry", self.footer.auto_retry());
        let current_theme = Theme::global(cx);
        let current_theme_name = match current_theme.mode {
            ThemeMode::Light => current_theme.light_theme.name.clone(),
            ThemeMode::Dark => current_theme.dark_theme.name.clone(),
        };
        let theme_choices = ThemeRegistry::global(cx)
            .sorted_themes()
            .into_iter()
            .map(|theme| Choice {
                label: theme.name.clone(),
                selected: theme.name == current_theme_name,
                command: json!({"type": "select_theme", "name": theme.name.as_ref()}),
            })
            .collect();
        let thinking = self.segmented("setting-thinking", levels, cx);
        let steering = self.segmented("setting-steering", steering, cx);
        let follow_up = self.segmented("setting-follow-up", follow_up, cx);
        let toggles = self.segmented("setting-compaction", compaction_choices, cx);
        let auto_retry = self.segmented("setting-auto-retry", auto_retry_choices, cx);
        let theme = self.segmented("setting-theme", theme_choices, cx);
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
                .child(row("Auto-retry", auto_retry))
                .child(row("Theme", theme))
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
            .p(rpx(2.))
            .gap(rpx(2.))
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
                    .h(rpx(22.))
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

fn boolean_choices(command: &str, current: Option<bool>) -> Vec<Choice> {
    [(true, "On"), (false, "Off")]
        .into_iter()
        .map(|(enabled, label)| Choice {
            label: label.into(),
            selected: current == Some(enabled),
            command: json!({"type": command, "enabled": enabled}),
        })
        .collect()
}
