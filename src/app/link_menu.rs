//! The right-click menu of a link in selectable text: "Copy link".

use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::text::TextView;
use gpui_kit::*;

use super::ChatView;

/// The link under the pointer and the text view that reported it.
pub(super) struct HoveredLink {
    owner: ElementId,
    url: SharedString,
}

/// Record the link under the pointer for the menu. `owner` names this text:
/// when the pointer jumps between texts, the left one may report last, so a
/// text clears only its own link.
pub(super) fn track_hovered_link(
    text: TextView,
    owner: ElementId,
    view: &WeakEntity<ChatView>,
) -> TextView {
    let view = view.clone();
    text.on_link_hover(move |url, _, cx| {
        let updated = view.update(cx, |chat, _| match url {
            Some(url) => {
                chat.hovered_link = Some(HoveredLink {
                    owner: owner.clone(),
                    url: url.clone(),
                });
            }
            None => {
                chat.hovered_link.take_if(|link| link.owner == owner);
            }
        });
        if let Err(error) = updated {
            log::warn!("hovered link: {error}");
        }
    })
}

/// Add "Copy link" when the pointer is on a link.
pub(super) fn copy_link_item(menu: PopupMenu, view: &WeakEntity<ChatView>, cx: &App) -> PopupMenu {
    let url = view
        .upgrade()
        .and_then(|chat| Some(chat.read(cx).hovered_link.as_ref()?.url.to_string()));
    let Some(url) = url else {
        return menu;
    };
    menu.item(PopupMenuItem::new("Copy link").on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
    }))
}

/// `content` with the link menu. Without a link under the pointer the menu is
/// empty, so nothing opens; menus inside `content` come first.
pub(super) fn with_link_menu(content: Div, view: WeakEntity<ChatView>) -> impl IntoElement {
    content
        .id("link-menu")
        .context_menu(move |menu, _, cx| copy_link_item(menu, &view, cx))
}

#[cfg(test)]
mod tests;
