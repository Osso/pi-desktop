//! Thinking effort and fast-mode selectors.
use super::*;
use crate::app::hosts::Selected;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};

impl ChatView {
    pub(super) fn render_effort_selector(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let child = self.child.as_ref().map(|c| c.id.clone());
        let (current, levels, tip) = self.effort_choices()?;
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
                    menu.item(effort_item(&view, &owner, &child, level, current.as_ref()))
                })
            });
        Some(
            div()
                .debug_selector(move || format!("composer-effort-{label}"))
                .child(button)
                .into_any_element(),
        )
    }

    fn effort_choices(&self) -> Option<(Option<String>, Vec<String>, &'static str)> {
        if self.child.is_some() {
            let agent = self.shown_agent()?;
            if !agent.can_set_effort() {
                return None;
            }
            Some((
                agent.thinking_level.clone(),
                crate::footer::THINKING_LEVELS
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                "Set sub-agent effort",
            ))
        } else {
            let levels = self.footer.thinking_levels();
            if levels.len() <= 1 {
                return None;
            }
            Some((
                Some(self.footer.thinking().unwrap_or("off").to_owned()),
                levels.to_vec(),
                "Thinking level (Shift+Tab)",
            ))
        }
    }

    fn composer_fast_mode(&self) -> Option<&'static str> {
        if self.child.is_some() || !self.commands.contains("fast") {
            return None;
        }
        self.footer.fast_mode()
    }

    pub(super) fn render_fast_selector(&self, cx: &Context<Self>) -> Option<AnyElement> {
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
                        menu.item(fast_mode_item(&view, &owner, mode, label, current))
                    })
            });
        Some(
            div()
                .debug_selector(move || format!("composer-fast-{current}"))
                .child(button)
                .into_any_element(),
        )
    }

    pub(super) fn apply_composer_fast_mode(
        &mut self,
        owner: &Selected,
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
        owner: Option<&Selected>,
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
}

fn effort_item(
    view: &WeakEntity<ChatView>,
    owner: &Option<Selected>,
    child: &Option<String>,
    level: &str,
    current: Option<&String>,
) -> PopupMenuItem {
    let (view, owner, child, pick) = (view.clone(), owner.clone(), child.clone(), level.to_owned());
    PopupMenuItem::new(level_title(level))
        .checked(current.is_some_and(|current| current == level))
        .on_click(move |_, _, cx| {
            if let Err(err) = view.update(cx, |this, cx| {
                this.apply_composer_effort(owner.as_ref(), child.as_deref(), &pick, cx);
            }) {
                log::warn!("set thinking level: {err}");
            }
        })
}

fn fast_mode_item(
    view: &WeakEntity<ChatView>,
    owner: &Selected,
    mode: &'static str,
    label: &'static str,
    current: &str,
) -> PopupMenuItem {
    let (view, owner) = (view.clone(), owner.clone());
    PopupMenuItem::new(label)
        .checked(mode == current)
        .on_click(move |_, _, cx| {
            if let Err(err) = view.update(cx, |this, cx| {
                this.apply_composer_fast_mode(&owner, mode, cx)
            }) {
                log::warn!("set fast mode: {err}");
            }
        })
}
