//! Full-window settings. Appearance and shortcuts belong to the computer;
//! auto-compaction belongs to the selected session.
//! Clicks delivered after leaving Settings do not apply changes or close the new view.

mod bindings;
mod login;
pub(super) mod notifications;
mod size;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode, ThemeRegistry, h_flex};
use gpui_kit::component::{Icon, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::{Button, Metal as _, Palette, list_row};
use serde_json::{Value, json};

use super::rpx;
use super::{ChatView, View};
use crate::theme::tokens;

#[derive(Default)]
pub(super) struct Settings {
    page: Page,
    login_checked: bool,
    bindings: Option<bindings::Editor>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Page {
    #[default]
    General,
    Appearance,
    Notifications,
    Shortcuts,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Notifications => "Notifications",
            Self::Shortcuts => "Shortcuts",
        }
    }
}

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
            self.session_action_errors
                .push(format!("{setting}: {err:#}"));
            cx.notify();
        }
    }

    pub(super) fn render_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let narrow = window.viewport_size().width < cx.theme().font_size * (610. / 16.);
        if window.focused(cx).is_none() || self.input.read(cx).focus_handle(cx).is_focused(window) {
            self.root_focus.focus(window, cx);
        }
        let page = self.settings.page;
        let body = match page {
            Page::General => self.general_settings(cx),
            Page::Appearance => self.appearance_settings(cx),
            Page::Notifications => notifications::panel(cx),
            Page::Shortcuts => self.shortcut_settings(window, cx),
        };
        let done = Button::new("settings-close")
            .debug_selector(|| "settings-close".into())
            .label("Done")
            .ghost()
            .small()
            .on_click(cx.listener(|this, _, window, cx| {
                if matches!(this.view, View::Settings) {
                    this.close_body_view(window, cx);
                }
            }));
        let content = v_flex()
            .w_full()
            .max_w(rpx(600.))
            .gap_5()
            .pb_8()
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(page.title()),
                    )
                    .child(done),
            )
            .child(body);
        let scroll = div()
            .id(("settings-scroll", page as usize))
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_y_scroll()
            .child(h_flex().justify_center().items_start().p_5().child(content));
        let root = if narrow { v_flex() } else { h_flex() };
        root.size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.root_focus)
            .key_context(super::picker::CHAT_CONTEXT)
            .on_action(
                cx.listener(|this, _: &super::picker::ToggleSettings, _, cx| {
                    this.toggle_settings(cx)
                }),
            )
            .on_action(|_: &super::picker::ZoomIn, _, cx| crate::theme::zoom(1, cx))
            .on_action(|_: &super::picker::ZoomOut, _, cx| crate::theme::zoom(-1, cx))
            .child(self.settings_navigation(narrow, cx))
            .child(scroll)
    }

    fn settings_navigation(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let nav = if narrow {
            h_flex().flex_wrap().border_b_1().w_full()
        } else {
            v_flex().w(rpx(210.)).h_full().border_r_1()
        };
        let items = [
            (Page::General, Lucide::Zap),
            (Page::Appearance, Lucide::Sun),
            (Page::Notifications, Lucide::Bell),
            (Page::Shortcuts, Lucide::Keyboard),
        ];
        let palette = Palette::of(cx);
        nav.flex_none()
            .bg(cx.theme().sidebar)
            .border_color(cx.theme().border)
            .p_3()
            .gap_1()
            .children(items.into_iter().map(|(page, icon)| {
                let active = self.settings.page == page;
                let theme = cx.theme();
                list_row(page.title(), &palette, active)
                    .tab_index(0)
                    .focus_visible(|el| el.bg(theme.accent))
                    .debug_selector(move || format!("settings-{}", page.title()).into())
                    .gap_3()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .cursor_pointer()
                    .when(active, |item| item.font_weight(FontWeight::MEDIUM))
                    .when(!active, |item| item.text_color(tokens::muted_text(cx)))
                    .child(
                        Icon::new(icon)
                            .size(rpx(18.))
                            .when(active, |icon| icon.text_color(palette.accent_text())),
                    )
                    .child(page.title())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if matches!(this.view, View::Settings) && this.settings.page != page {
                            this.settings = Settings {
                                page,
                                ..Default::default()
                            };
                            this.root_focus.focus(window, cx);
                            cx.notify();
                        }
                    }))
            }))
    }

    fn general_settings(&mut self, cx: &mut Context<Self>) -> Div {
        if !self.settings.login_checked {
            self.settings.login_checked = true;
            login::refresh(cx);
        }
        let compaction = self.session.footer.auto_compaction();
        let compaction_choices = boolean_choices("set_auto_compaction", compaction);
        let toggles = self.segmented("setting-compaction", compaction_choices, cx);
        let control = if self.session.selected.is_some() {
            toggles.into_any_element()
        } else {
            div()
                .text_sm()
                .text_color(tokens::muted_text(cx))
                .child("Open a session to change this setting.")
                .into_any_element()
        };
        let login = login::control(cx);
        let compaction = row("Auto-compaction", control).when(login.is_some(), |item| {
            item.border_t_1().border_color(cx.theme().border)
        });
        group(cx).children(login).child(compaction)
    }

    fn appearance_settings(&self, cx: &mut Context<Self>) -> Div {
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
        let theme = self.segmented("setting-theme", theme_choices, cx);
        let current_highlight = crate::theme::highlight(cx);
        let highlight_choices = crate::theme::HIGHLIGHTS
            .iter()
            .map(|(name, _)| Choice {
                label: if *name == "Theme" { "System" } else { *name }.into(),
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
        v_flex().gap_5().child(size::interface_size(cx)).child(
            group(cx)
                .child(row("Theme", theme))
                .child(
                    row("Highlight", highlight)
                        .border_t_1()
                        .border_color(cx.theme().border),
                )
                .child(
                    row("Text brightness", brightness)
                        .border_t_1()
                        .border_color(cx.theme().border),
                ),
        )
    }

    fn segmented(&self, id: &'static str, options: Vec<Choice>, cx: &mut Context<Self>) -> Div {
        let picked = options.iter().position(|option| option.selected);
        let commands: Vec<_> = options
            .iter()
            .map(|option| option.command.clone())
            .collect();
        let labels = options.into_iter().map(|option| option.label).enumerate();
        let pick = cx.listener(move |this, index: &Option<usize>, _, cx| {
            if let Some(command) = index.and_then(|index| commands.get(index)) {
                this.change_setting(command.clone(), cx);
            }
        });
        gpui_widgets::segmented(
            id,
            &Palette::of(cx),
            labels.map(|(index, label)| (Some(index), label)),
            picked,
            move |index, window, cx| pick(&index, window, cx),
        )
        .flex_wrap()
        .debug_selector(|| id.into())
    }
}

fn group(cx: &App) -> Div {
    v_flex().w_full().rounded(rpx(14.)).plate(&Palette::of(cx))
}

fn row(label: &'static str, control: impl IntoElement) -> Div {
    h_flex()
        .flex_wrap()
        .justify_between()
        .gap_x_4()
        .gap_y(rpx(10.))
        .min_h(rpx(48.))
        .px_4()
        .py(rpx(10.))
        .text_sm()
        .child(label)
        .child(control)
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
    use gpui_kit::{TestAppContext, VisualTestContext, point};
    use serde_json::json;

    #[gpui_kit::test]
    fn dismissed_settings_controls_leave_the_inbox_and_session_unchanged(cx: &mut TestAppContext) {
        use crate::app::{View, tests::click_before_repaint};
        let (window, chat) = open_chat(cx);
        for selector in ["setting-compaction", "settings-close"] {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts.take_outbox(0);
                chat.view = View::Settings;
                cx.notify();
            });
            draw(cx, window);
            let bounds = VisualTestContext::from_window(window, cx)
                .debug_bounds(selector)
                .expect(selector);
            // The right side: Off, of On and Off.
            let at = bounds.origin + point(bounds.size.width * 0.75, bounds.size.height / 2.);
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
            chat.session.footer.apply(&json!({"type":"response", "command":"get_state", "success":true,
                "data":{"model":{"id":"m", "reasoning":true}, "thinkingLevel":"low", "autoCompactionEnabled":true}}));
            chat.view = super::super::View::Settings;
            chat.hosts.take_outbox(0);
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        assert!(
            visual.debug_bounds("setting-thinking-0").is_none(),
            "the thinking level is per session: the composer's menu, not Settings"
        );
        assert!(
            visual.debug_bounds("composer-effort-Low").is_none(),
            "the settings page replaces the composer"
        );
        let bounds = visual
            .debug_bounds("setting-compaction")
            .expect("auto-compaction");
        // The right side: Off, of On and Off.
        let at = bounds.origin + point(bounds.size.width * 0.75, bounds.size.height / 2.);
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
        assert_eq!(
            commands,
            [
                json!({"type":"set_auto_compaction", "enabled":false}),
                json!({"type":"get_state"})
            ]
        );
    }
}
