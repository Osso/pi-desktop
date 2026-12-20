//! Search and record shortcuts without dispatching the key to the chat.
use super::*;
use crate::app::{builtins::FIXED_HOTKEYS, shortcuts};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};

pub(super) struct Editor {
    search: Entity<InputState>,
    _subscription: Subscription,
    recording: Option<&'static str>,
    error: Option<String>,
}

impl Editor {
    fn new(window: &mut Window, cx: &mut Context<ChatView>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search shortcuts"));
        let subscription = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            search,
            _subscription: subscription,
            recording: None,
            error: None,
        }
    }
}

impl ChatView {
    pub(in crate::app) fn capture_shortcut(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.root_focus.is_focused(window)
            && let Some(editor) = self.settings.bindings.as_mut()
            && let Some(id) = editor.recording.take()
        {
            if key.key != "escape" {
                editor.error = shortcuts::rebind(id, key, cx)
                    .err()
                    .map(|e| format!("{e:#}"));
            }
            cx.notify();
            return true;
        }
        key.key == "escape"
            && self.root_focus.contains_focused(window, cx)
            && self.close_body_view(window, cx)
    }

    fn confirm_reset_shortcuts(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = &mut self.settings.bindings else {
            return;
        };
        editor.recording = None;
        window.open_alert_dialog(cx, |dialog, _, _| {
            dialog
                .title("Reset all shortcuts?")
                .description("This removes your custom key assignments.")
                .show_cancel(true)
                .ok_text("Reset all")
                .on_ok(|_, window, cx| {
                    if let Err(error) = shortcuts::reset_all(cx) {
                        window.push_notification(
                            gpui_kit::component::notification::Notification::error(format!(
                                "{error:#}"
                            )),
                            cx,
                        );
                    }
                    true
                })
        });
    }

    pub(super) fn shortcut_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let editor = self
            .settings
            .bindings
            .get_or_insert_with(|| Editor::new(window, cx));
        if !self.root_focus.is_focused(window) {
            editor.recording = None;
        }
        let query = editor.search.read(cx).value().to_lowercase();
        let matches = |label: &str, key: &str| {
            let text = format!("{label} {key}").to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        };
        let mut sections: Vec<(&str, Vec<AnyElement>)> = Vec::new();
        let border = cx.theme().border;
        let mut add = |section: &'static str, item: Div| {
            if let Some((_, rows)) = sections.iter_mut().find(|(title, _)| *title == section) {
                rows.push(item.border_t_1().border_color(border).into_any_element());
            } else {
                sections.push((section, vec![item.into_any_element()]));
            }
        };
        let shortcuts = shortcuts::list(cx);
        let modified = shortcuts.iter().any(|item| item.modified);
        for shortcut in shortcuts {
            if matches(shortcut.label, &shortcut.key) {
                add(
                    shortcut.group,
                    shortcut_row(&shortcut, editor.recording == Some(shortcut.id), cx),
                );
            }
        }
        for &(key, label) in FIXED_HOTKEYS {
            if matches(label, key) {
                add("Context keys · fixed", row(label, keycap(key, cx)));
            }
        }
        let hint = editor
            .error
            .as_deref()
            .unwrap_or("Click a shortcut to change it. Esc cancels.");
        v_flex()
            .gap_4()
            .child(search_bar(&editor.search, modified, cx))
            .child(
                div()
                    .text_sm()
                    .text_color(if editor.error.is_some() {
                        cx.theme().danger
                    } else {
                        tokens::muted_text(cx)
                    })
                    .child(hint.to_owned()),
            )
            .when(sections.is_empty(), |page| {
                page.child(group(cx).p_5().child("No matching shortcuts"))
            })
            .children(sections.into_iter().map(|(title, rows)| {
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .pl_1()
                            .text_color(tokens::muted_text(cx))
                            .child(title.to_uppercase()),
                    )
                    .child(group(cx).children(rows))
            }))
    }
}

fn search_bar(search: &Entity<InputState>, modified: bool, cx: &mut Context<ChatView>) -> Div {
    let input = Input::new(search)
        .prefix(Icon::new(Lucide::Search).size(rpx(16.)))
        .cleanable(true);
    let reset = Button::new("reset-shortcuts")
        .small()
        .label("Reset all")
        .on_click(cx.listener(ChatView::confirm_reset_shortcuts));
    h_flex()
        .gap_3()
        .child(div().flex_1().min_w_0().child(input))
        .when(modified, |el| el.child(reset))
}

fn keycap(key: &str, cx: &App) -> Div {
    div()
        .rounded_sm()
        .px_1()
        .text_xs()
        .font_family(cx.theme().mono_font_family.clone())
        .bg(cx.theme().foreground.opacity(0.08))
        .child(key.to_string())
}

fn shortcut_row(
    shortcut: &shortcuts::Shortcut,
    recording: bool,
    cx: &mut Context<ChatView>,
) -> Div {
    let id = shortcut.id;
    let primary = cx.theme().primary;
    let field = h_flex()
        .id(id)
        .debug_selector(move || format!("bind-{id}").into())
        .tab_index(0)
        .focus_visible(move |el| el.border_color(primary))
        .min_h(rpx(28.))
        .px(rpx(6.))
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().foreground.opacity(0.05))
        .cursor_pointer()
        .hover(move |el| el.border_color(primary))
        .when(recording, |el| {
            el.border_color(primary).text_sm().child("Press keys…")
        })
        .when(!recording, |el| el.child(keycap(&shortcut.key, cx)))
        .on_click(cx.listener(move |this, _, window, cx| {
            if let Some(editor) = &mut this.settings.bindings {
                editor.error = None;
                editor.recording = Some(id);
                this.root_focus.focus(window, cx);
                cx.notify();
            }
        }));
    let controls = h_flex()
        .gap_2()
        .when(shortcut.modified, |el| {
            el.child(
                Button::new(SharedString::from(format!("reset-{id}")))
                    .label("Reset")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(editor) = &mut this.settings.bindings {
                            editor.recording = None;
                            editor.error = shortcuts::reset(id, cx).err().map(|e| format!("{e:#}"));
                            cx.notify();
                        }
                    })),
            )
        })
        .child(field);
    row(shortcut.label, controls)
}

#[cfg(test)]
mod tests {
    use super::{Value, View, shortcuts};
    use crate::app::tests::{draw, open_chat};
    use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext};

    #[gpui_kit::test]
    fn search_and_rebind_without_dispatching_the_captured_key(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shortcuts.json");
        let (window, chat) = open_chat(cx);
        cx.update(|cx| shortcuts::load_from(path.clone(), cx).unwrap());
        chat.update(cx, |chat, cx| chat.toggle_settings(cx));
        let click = |cx: &mut TestAppContext, selector: &'static str| {
            draw(cx, window);
            let mut visual = VisualTestContext::from_window(window, cx);
            let at = visual.debug_bounds(selector).expect(selector).center();
            visual.simulate_click(at, Default::default());
        };
        click(cx, "settings-Shortcuts");
        draw(cx, window);
        cx.update_window(window, |_, window, cx| {
            let search = chat
                .read(cx)
                .settings
                .bindings
                .as_ref()
                .unwrap()
                .search
                .clone();
            search.update(cx, |input, cx| input.focus(window, cx));
        })
        .unwrap();
        cx.simulate_keystrokes(window, "s i d e b a r");
        draw(cx, window);
        assert!(
            VisualTestContext::from_window(window, cx)
                .debug_bounds("bind-toggle_diff")
                .is_none()
        );
        click(cx, "bind-toggle_sidebar");
        cx.simulate_keystrokes(window, "escape");
        assert!(!path.exists());
        click(cx, "bind-toggle_sidebar");
        cx.simulate_keystrokes(window, "ctrl-l");
        chat.read_with(cx, |chat, cx| {
            assert!(matches!(chat.view, View::Settings));
            assert!(chat.settings.bindings.as_ref().unwrap().error.is_some());
            assert!(chat.input.read(cx).value().is_empty());
        });
        click(cx, "bind-toggle_sidebar");
        cx.simulate_keystrokes(window, "ctrl-shift-j");
        assert_eq!(
            cx.update(|cx| shortcuts::label_for("toggle_sidebar", cx)),
            "Ctrl+Shift+J"
        );
        let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(saved["toggle_sidebar"], "ctrl-shift-j");
        cx.simulate_keystrokes(window, "escape");
        draw(cx, window);
        chat.read_with(cx, |chat, cx| {
            assert!(matches!(chat.view, View::Transcript));
            assert!(chat.input.read(cx).value().is_empty());
        });
    }
}
