//! The local interface size, applied on top of the desktop text scale.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    Anchor, App, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Styled as _, WeakEntity, div,
};

use super::super::{ChatView, View, shortcuts};
use crate::theme::{self, tokens};

const PRESETS: [u16; 10] = [75, 90, 100, 110, 120, 125, 150, 175, 200, 225];
const SUBTITLE: &str = "Applies on top of system scaling";

pub(super) fn interface_size(cx: &mut Context<ChatView>) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .justify_between()
        .gap_3()
        .px_4()
        .py(super::rpx(10.))
        .rounded(super::rpx(14.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.sidebar)
        .child(
            v_flex()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child("Interface size"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens::muted_text(cx))
                        .child(subtitle(cx)),
                ),
        )
        .child(div().flex_none().child(preset_dropdown(cx)))
}

fn subtitle(cx: &App) -> String {
    let zoom_in = shortcuts::label_for("zoom_in", cx);
    let zoom_out = shortcuts::label_for("zoom_out", cx);
    format!("{SUBTITLE} ({zoom_in} and {zoom_out})")
}

fn preset_dropdown(cx: &Context<ChatView>) -> impl IntoElement {
    let view = cx.entity().downgrade();
    let current = theme::interface_size_percent(cx);
    Button::new("setting-interface-size")
        .debug_selector(move || format!("setting-interface-size-{current}"))
        .outline()
        .small()
        .label(format!("{current}%"))
        .accessibility_label(format!("Interface size: {current}%"))
        .dropdown_caret(true)
        .dropdown_menu_with_anchor(Anchor::BottomRight, move |menu, _, cx| {
            if active_settings(&view, cx).is_none() {
                return menu;
            }
            let current = theme::interface_size_percent(cx);
            PRESETS
                .into_iter()
                .fold(menu.scrollable(true), |menu, percent| {
                    menu.item(preset_item(&view, percent, current))
                })
        })
}

fn active_settings(view: &WeakEntity<ChatView>, cx: &App) -> Option<Entity<ChatView>> {
    view.upgrade().filter(|chat| {
        matches!(chat.read(cx).view, View::Settings)
            && chat.read(cx).settings.page == super::Page::Appearance
    })
}

fn preset_item(view: &WeakEntity<ChatView>, percent: u16, current: u16) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(format!("{percent}%"))
        .checked(percent == current)
        .on_click(move |_, _, cx| {
            if let Some(chat) = active_settings(&view, cx) {
                chat.update(cx, |chat, cx| {
                    if let Err(err) = theme::set_interface_size_percent(percent, cx) {
                        chat.session_action_errors
                            .push(format!("Interface size: {err:#}"));
                        cx.notify();
                    }
                });
            }
        })
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::app::tests::{click_before_repaint, draw, open_chat};

    #[gpui_kit::test]
    fn interface_size_is_shown_only_in_settings(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.view = View::Settings;
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let tab = visual.debug_bounds("settings-Appearance").unwrap().center();
        visual.simulate_click(tab, Default::default());
        draw(cx, window);
        let selector = "setting-interface-size-100";
        let at = VisualTestContext::from_window(window, cx)
            .debug_bounds(selector)
            .expect("Interface size preset at 100%")
            .center();
        click_before_repaint(cx, window, &chat, at, |chat, cx| {
            chat.view = View::Inbox { open: None };
            cx.notify();
        });
        draw(cx, window);
        assert!(
            VisualTestContext::from_window(window, cx)
                .debug_bounds(selector)
                .is_none()
        );
        chat.update(cx, |chat, cx| {
            assert!(chat.inbox_shown());
            assert_eq!(theme::interface_size_percent(cx), 100);
        });
    }
}
