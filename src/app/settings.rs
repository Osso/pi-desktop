//! The settings panel the sidebar's Settings entry opens above the composer:
//! Session thinking level and auto-compaction (RPC), plus the saved theme,
//! highlight and text brightness.
//! Clicks delivered after leaving Settings do not apply changes or close the new view.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, Theme, ThemeMode, ThemeRegistry, h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use super::rpx;
use crate::theme::tokens;

impl ChatView {
    /// Send a settings command, then reload the state the panel shows.
    fn change_setting(&mut self, command: Value, cx: &mut Context<Self>) {
        if !matches!(self.view, super::View::Settings) {
            return;
        }
        let name = command["name"].as_str().unwrap_or_default();
        let applied = match command["type"].as_str() {
            Some("select_theme") => ("Theme", crate::theme::set_theme(name, cx)),
            Some("select_brightness") => {
                ("Text brightness", crate::theme::set_brightness(name, cx))
            }
            Some("select_highlight") => ("Highlight", crate::theme::set_highlight(name, cx)),
            _ => {
                self.send(command, cx);
                self.send(json!({"type": "get_state"}), cx);
                return;
            }
        };
        if let (setting, Err(err)) = applied {
            self.notice(format!("{setting}: {err:#}"), true, cx);
        }
    }

    pub(super) fn render_settings(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !matches!(self.view, super::View::Settings) {
            return None;
        }
        let label_color = tokens::muted_text(cx);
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
        let compaction = self.footer.auto_compaction();
        let compaction_choices = boolean_choices("set_auto_compaction", compaction);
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
        let toggles = self.segmented("setting-compaction", compaction_choices, cx);
        let theme = self.segmented("setting-theme", theme_choices, cx);
        let current_highlight = crate::theme::highlight(cx);
        let highlight_choices = crate::theme::HIGHLIGHTS
            .iter()
            .map(|(name, _)| Choice {
                label: (*name).into(),
                selected: *name == current_highlight,
                command: json!({"type": "select_highlight", "name": name}),
            })
            .collect();
        let highlight = self.segmented("setting-highlight", highlight_choices, cx);
        let current_brightness = crate::theme::brightness(cx);
        let brightness_choices = crate::theme::BRIGHTNESS
            .iter()
            .map(|(name, _)| Choice {
                label: (*name).into(),
                selected: *name == current_brightness,
                command: json!({"type": "select_brightness", "name": name}),
            })
            .collect();
        let brightness = self.segmented("setting-brightness", brightness_choices, cx);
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
                                .debug_selector(|| "settings-close".into())
                                .label("Done")
                                .ghost()
                                .xsmall()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if matches!(this.view, super::View::Settings) {
                                        this.view = super::View::Transcript;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
                .child(row("Thinking level", thinking))
                .child(row("Auto-compaction", toggles))
                .child(row("Theme", theme))
                .child(row("Highlight", highlight))
                .child(row("Text brightness", brightness))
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
            tokens::muted_text(cx),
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
                    .debug_selector(|| format!("{id}-{index}"))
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

#[cfg(test)]
mod tests {
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::{TestAppContext, VisualTestContext};
    use serde_json::json;

    #[gpui_kit::test]
    fn dismissed_settings_controls_leave_the_inbox_and_session_unchanged(cx: &mut TestAppContext) {
        use crate::app::{View, tests::click_before_repaint};
        let (window, chat) = open_chat(cx);
        for selector in ["setting-compaction-1", "settings-close"] {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts.take_outbox(0);
                chat.view = View::Settings;
                cx.notify();
            });
            draw(cx, window);
            let at = VisualTestContext::from_window(window, cx)
                .debug_bounds(selector)
                .expect(selector)
                .center();
            click_before_repaint(cx, window, &chat, at, |chat, cx| {
                chat.view = View::Inbox { open: None };
                cx.notify();
            });
            chat.update(cx, |chat, _| {
                let frames = chat.hosts.take_outbox(0);
                assert!(frames.is_empty(), "{selector} sent {frames:?}");
                assert!(chat.inbox_shown(), "{selector} closed the inbox");
            });
        }
    }

    #[gpui_kit::test]
    fn session_settings_send_their_command_then_reload_the_state(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.footer.apply(&json!({"type":"response", "command":"get_state", "success":true,
                "data":{"model":{"id":"m", "reasoning":true}, "thinkingLevel":"low", "autoCompactionEnabled":true}}));
            chat.view = super::super::View::Settings;
            chat.hosts.take_outbox(0);
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        for (selector, expected) in [
            (
                "setting-thinking-4",
                json!({"type":"set_thinking_level", "level":"high"}),
            ),
            (
                "setting-compaction-1",
                json!({"type":"set_auto_compaction", "enabled":false}),
            ),
        ] {
            let at = visual.debug_bounds(selector).expect(selector).center();
            visual.simulate_click(at, Default::default());
            let frames = chat.update(&mut visual, |chat, _| chat.hosts.take_outbox(0));
            let commands: Vec<_> = frames
                .iter()
                .map(|frame| {
                    let mut command = frame["command"].clone();
                    command.as_object_mut().unwrap().remove("id");
                    command
                })
                .collect();
            assert_eq!(commands, [expected, json!({"type":"get_state"})]);
        }
    }
}
