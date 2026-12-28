//! Full-window settings. Appearance and shortcuts belong to the computer;
//! auto-compaction belongs to the selected session.
//! Clicks delivered after leaving Settings do not apply changes or close the new view.

mod login;
mod new_sessions;
pub(super) mod notifications;

use gpui_kit::component::{ActiveTheme as _, ThemeRegistry};
use gpui_kit::*;
use gpui_widgets::{
    Palette, SettingsPage, SettingsPanel, ShortcutsPage, group, highlight_row, interface_size_row,
    row,
};
use serde_json::{Value, json};

use super::{ChatView, View};
use crate::theme;

/// Percent of the base text size.
const INTERFACE_SIZES: [u16; 10] = [75, 90, 100, 110, 120, 125, 150, 175, 200, 225];

#[derive(Default)]
pub(super) struct Settings {
    page: Page,
    login_checked: bool,
    /// Made when its page is first shown.
    shortcuts: Option<Entity<ShortcutsPage>>,
    /// Of the shown page; the next page starts with its own.
    scroll: ScrollHandle,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Page {
    #[default]
    General,
    Appearance,
    NewSessions,
    Notifications,
    Shortcuts,
}

impl Page {
    const ALL: [(Self, &str, &str); 5] = [
        (Self::General, "General", "sliders-horizontal"),
        (Self::Appearance, "Appearance", "sun"),
        (Self::NewSessions, "New sessions", "square-pen"),
        (Self::Notifications, "Notifications", "bell"),
        (Self::Shortcuts, "Shortcuts", "keyboard"),
    ];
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
        if window.focused(cx).is_none() || self.input.read(cx).focus_handle(cx).is_focused(window) {
            self.root_focus.focus(window, cx);
        }
        let p = Palette::of(cx);
        let page = self.settings.page;
        let content = match page {
            Page::General => vec![self.general_settings(&p, cx)],
            Page::Appearance => vec![self.appearance_settings(&p, cx)],
            Page::NewSessions => self.new_sessions_settings(&p, cx),
            Page::Notifications => notifications::panel(&p, cx),
            Page::Shortcuts => vec![self.shortcuts_page(cx).into_any_element()],
        };
        let pages = Page::ALL.map(|(page, label, icon)| SettingsPage::new(page, label, icon));
        let pick = cx.listener(|this, page: &Page, window, cx| this.pick_page(*page, window, cx));
        let panel = SettingsPanel::new(pages.into(), page, move |page, window, cx| {
            pick(&page, window, cx)
        })
        .done(
            "Done",
            cx.listener(|this, _, window, cx| {
                if matches!(this.view, View::Settings) {
                    this.close_body_view(window, cx);
                }
            }),
        )
        .track_scroll(&self.settings.scroll)
        .children(content);
        div()
            .size_full()
            .bg(cx.theme().background)
            .track_focus(&self.root_focus)
            .key_context(super::picker::CHAT_CONTEXT)
            .on_action(
                cx.listener(|this, _: &super::picker::ToggleSettings, _, cx| {
                    this.toggle_settings(cx)
                }),
            )
            .on_action(|_: &super::picker::ZoomIn, _, cx| theme::zoom(1, cx))
            .on_action(|_: &super::picker::ZoomOut, _, cx| theme::zoom(-1, cx))
            // Recording a shortcut takes its keys, Escape too, before this.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.on_settings_escape(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(panel)
    }

    fn pick_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.view, View::Settings) && self.settings.page != page {
            self.settings = Settings {
                page,
                ..Default::default()
            };
            self.root_focus.focus(window, cx);
            if page == Page::NewSessions {
                self.refresh_default_models(cx);
            }
            cx.notify();
        }
    }

    /// Leave Settings; a recording or a question on the Shortcuts page ends with it.
    pub(super) fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.view = View::Transcript;
        if let Some(shortcuts) = &self.settings.shortcuts {
            shortcuts.update(cx, |page, cx| page.clear(cx));
        }
        cx.notify();
    }

    /// Escape answers an open question on the Shortcuts page with no, else closes Settings.
    fn on_settings_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shortcuts = self.settings.shortcuts.clone();
        let answered = shortcuts
            .is_some_and(|page| page.update(cx, |page, cx| page.cancel_question(window, cx)));
        if !answered {
            self.close_body_view(window, cx);
        }
    }

    fn shortcuts_page(&mut self, cx: &mut Context<Self>) -> Entity<ShortcutsPage> {
        self.settings
            .shortcuts
            .get_or_insert_with(|| {
                let page = cx.new(ShortcutsPage::new);
                page.update(cx, |page, _| page.track_scroll(&self.settings.scroll));
                page
            })
            .clone()
    }

    fn general_settings(&mut self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        if !self.settings.login_checked {
            self.settings.login_checked = true;
            login::refresh(cx);
        }
        let compaction = self.session.footer.auto_compaction();
        let compaction_choices = boolean_choices("set_auto_compaction", compaction);
        let compaction = if self.session.selected.is_some() {
            let toggles = self.segmented("setting-compaction", compaction_choices, cx);
            row(p, "Auto-compaction", "", toggles)
        } else {
            let detail = "Open a session to change this setting.";
            row(p, "Auto-compaction", detail, div())
        };
        let rows = login::control(p, cx).into_iter().chain([compaction]);
        group(p, None, rows.collect())
    }

    fn appearance_settings(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let current_brightness = theme::brightness(cx);
        let brightness_choices = theme::BRIGHTNESS
            .iter()
            .map(|(name, _)| Choice {
                label: (*name).into(),
                selected: *name == current_brightness,
                command: json!({"type": "select_brightness", "name": name}),
            })
            .collect();
        let brightness = self.segmented("setting-brightness", brightness_choices, cx);
        let rows = vec![
            self.interface_size(p, cx),
            self.theme_row(p, cx),
            self.highlight(p, cx),
            row(p, "Text brightness", "", brightness),
        ];
        group(p, None, rows)
    }

    fn theme_row(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let current = theme::theme_choice(cx);
        let bundled = ThemeRegistry::global(cx).sorted_themes();
        let names = bundled.into_iter().map(|theme| theme.name.clone());
        let theme_choices = std::iter::once(theme::SYSTEM.into())
            .chain(names)
            .map(|name: SharedString| Choice {
                selected: name == current,
                command: json!({"type": "select_theme", "name": name.as_ref()}),
                label: name,
            })
            .collect();
        let themes = self.segmented("setting-theme", theme_choices, cx);
        row(p, "Theme", "", themes)
    }

    fn interface_size(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let pick = cx.listener(|this, percent: &u16, _, cx| {
            this.apply_appearance("Interface size", cx, |cx| {
                theme::set_interface_size_percent(*percent, cx)
            })
        });
        interface_size_row(
            p,
            &INTERFACE_SIZES,
            theme::interface_size_percent(cx),
            cx.text_scale_factor(),
            move |percent, window, cx| pick(&percent, window, cx),
        )
    }

    fn highlight(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let pick = cx.listener(|this, name: &&'static str, _, cx| {
            this.apply_appearance("Highlight", cx, |cx| theme::set_highlight(name, cx))
        });
        let options = theme::HIGHLIGHTS.map(|(name, _)| {
            let label = if name == "Theme" { "System" } else { name };
            (name, label.into(), theme::highlight_color(name, cx))
        });
        highlight_row(
            p,
            "System follows the Noctalia colours.",
            options,
            theme::highlight(cx),
            move |name, window, cx| pick(&name, window, cx),
        )
    }

    /// Apply a setting of this computer, unless the click arrives after Settings closed.
    fn apply_appearance(
        &mut self,
        setting: &str,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut App) -> anyhow::Result<()>,
    ) {
        if !matches!(self.view, View::Settings) {
            return;
        }
        if let Err(err) = apply(cx) {
            self.session_action_errors
                .push(format!("{setting}: {err:#}"));
        }
        cx.notify();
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
    use crate::app::{View, shortcuts};
    use crate::theme;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, ElementId, Entity, TestAppContext, VisualTestContext,
        point,
    };
    use serde_json::json;

    #[gpui_kit::test]
    fn dismissed_settings_controls_leave_the_inbox_and_session_unchanged(cx: &mut TestAppContext) {
        use crate::app::tests::click_before_repaint;
        let (window, chat) = open_chat(cx);
        let off = ElementId::from(("setting-compaction", 1_usize));
        for selector in [off, "settings-done".into()] {
            chat.update(cx, |chat, cx| {
                chat.links.clear();
                chat.hosts.take_outbox(0);
                chat.view = View::Settings;
                cx.notify();
            });
            draw(cx, window);
            let bounds = cx
                .update_window(window, |_, window, _| {
                    window.find(selector.clone()).bounds()
                })
                .unwrap();
            click_before_repaint(cx, window, &chat, bounds.center(), |chat, cx| {
                chat.view = View::Inbox { open: None };
                cx.notify();
            });
            chat.update(cx, |chat, _| {
                let frames = chat.hosts.take_outbox(0);
                assert!(frames.is_empty(), "{selector:?} sent {frames:?}");
                assert!(chat.inbox_shown(), "{selector:?} closed the inbox");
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

    fn settings_page(
        cx: &mut TestAppContext,
        index: usize,
    ) -> (AnyWindowHandle, Entity<crate::app::ChatView>) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| chat.toggle_settings(cx));
        click(cx, window, ("settings-page", index));
        (window, chat)
    }

    pub(super) fn click(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        id: impl Into<ElementId>,
    ) {
        draw(cx, window);
        cx.update_window(window, |_, window, cx| window.click(id, cx))
            .unwrap();
        draw(cx, window);
    }

    #[gpui_kit::test]
    fn recording_a_shortcut_runs_nothing_and_escape_stops_it_before_it_closes_settings(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shortcuts.json");
        let (window, chat) = settings_page(cx, 4);
        cx.update(|cx| shortcuts::load_from(&path, cx).unwrap());
        let in_settings = |cx: &mut TestAppContext| {
            chat.read_with(cx, |chat, _| matches!(chat.view, View::Settings))
        };
        let field = ("toggle_settings", 0_usize);
        click(cx, window, field);
        cx.simulate_keystrokes(window, "escape");
        assert!(in_settings(cx), "Escape stops the recording only");
        click(cx, window, field);
        cx.simulate_keystrokes(window, "ctrl-shift-j");
        assert_eq!(
            cx.update(|cx| shortcuts::hint("toggle_settings", cx)),
            "Ctrl+Shift+J"
        );
        click(cx, window, field);
        cx.simulate_keystrokes(window, "ctrl-shift-j");
        assert!(in_settings(cx), "a recorded key does not run its action");
        click(cx, window, field);
        cx.simulate_keystrokes(window, "ctrl-n");
        draw(cx, window);
        cx.simulate_keystrokes(window, "escape");
        assert!(in_settings(cx), "Escape refuses to take the key first");
        assert_eq!(cx.update(|cx| shortcuts::hint("new_session", cx)), "Ctrl+N");
        draw(cx, window);
        cx.simulate_keystrokes(window, "escape");
        assert!(!in_settings(cx), "Escape closes Settings");
        chat.read_with(cx, |chat, cx| {
            assert!(chat.input.read(cx).value().is_empty())
        });
    }

    #[gpui_kit::test]
    fn the_sidebar_row_its_key_and_done_open_and_close_settings(cx: &mut TestAppContext) {
        let (window, chat) = settings_page(cx, 4);
        let in_settings = |cx: &mut TestAppContext| {
            chat.read_with(cx, |chat, _| matches!(chat.view, View::Settings))
        };
        // Leave a question open: the key belongs to New session.
        click(cx, window, ("toggle_settings", 0_usize));
        cx.simulate_keystrokes(window, "ctrl-n");
        click(cx, window, "settings-done");
        assert!(!in_settings(cx), "Done closes");
        click(cx, window, "sidebar-settings");
        assert!(in_settings(cx), "the row opens");
        cx.simulate_keystrokes(window, "escape");
        assert!(!in_settings(cx), "closing dropped the open question");
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-,");
        assert!(in_settings(cx), "the key opens");
        draw(cx, window);
        cx.simulate_keystrokes(window, "ctrl-,");
        assert!(!in_settings(cx), "the key closes");
    }

    #[gpui_kit::test]
    fn appearance_offers_the_size_and_every_highlight(cx: &mut TestAppContext) {
        let (window, _) = settings_page(cx, 1);
        draw(cx, window);
        cx.update_window(window, |_, window, _| {
            assert!(window.try_find("size-larger").is_some());
            let last = theme::HIGHLIGHTS.len() - 1;
            assert!(window.try_find(("highlight", last)).is_some());
        })
        .unwrap();
    }
}
