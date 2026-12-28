//! The New sessions page: the model and thinking level each machine's new sessions start with.

use gpui_kit::component::h_flex;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;
use gpui_widgets::{Button, Palette, group, meta, row};

use super::{ChatView, Page, View};
use crate::app::composer_card::level_title;
use crate::footer::THINKING_LEVELS;
use crate::server::{DefaultChange, Defaults, Host, Status, shown_order};

const NOT_SET: &str = "Not set";

/// One entry of a menu.
struct Choice {
    label: String,
    checked: bool,
    change: DefaultChange,
}

impl ChatView {
    pub(in crate::app) fn new_sessions_settings_shown(&self) -> bool {
        matches!(self.view, View::Settings) && self.settings.page == Page::NewSessions
    }

    /// Read the defaults of every machine that is online; the page itself names the others.
    pub(in crate::app) fn refresh_default_models(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.hosts.list.len() {
            self.refresh_default_model(ix, cx);
        }
    }

    pub(in crate::app) fn refresh_default_model(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.hosts.read_default_model(ix).is_ok() {
            self.flush(cx);
        }
        cx.notify();
    }

    /// Clicks delivered after leaving the page change nothing.
    fn change_default_model(&mut self, ix: usize, change: &DefaultChange, cx: &mut Context<Self>) {
        if !self.new_sessions_settings_shown() {
            return;
        }
        if let Err(err) = self.hosts.change_default_model(ix, change) {
            self.session_action_errors.push(err);
        }
        self.flush(cx);
        cx.notify();
    }

    pub(super) fn new_sessions_settings(
        &self,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let intro = "The model and thinking level that new sessions start with. \
                     Open sessions keep theirs.";
        let machines = shown_order(&self.hosts.list)
            .into_iter()
            .map(|ix| machine_group(ix, &self.hosts.list[ix], p, cx));
        std::iter::once(meta(intro, p.text_muted).into_any_element())
            .chain(machines)
            .collect()
    }
}

fn machine_group(ix: usize, host: &Host, p: &Palette, cx: &mut Context<ChatView>) -> AnyElement {
    let state = &host.default_model;
    let mut rows = Vec::new();
    match (&host.status, &state.last) {
        (Status::Unknown, _) => rows.push(note("Not connected", p.text_muted)),
        (Status::Offline(_), _) => rows.push(note("Offline", p.text_muted)),
        (Status::Online, Some(defaults)) => {
            rows.push(model_row(ix, state.busy, defaults, p, cx));
            rows.push(thinking_row(ix, state.busy, defaults, p, cx));
        }
        (Status::Online, None) if state.busy => rows.push(note("Reading…", p.text_muted)),
        (Status::Online, None) => {}
    }
    if let Some(error) = state.error.as_ref().filter(|_| host.is_online()) {
        let error = note(error, p.danger);
        rows.push(
            div()
                .debug_selector(move || format!("default-model-error-{ix}"))
                .child(error)
                .into_any_element(),
        );
    }
    group(p, Some(&host.label), rows)
}

fn note(text: &str, color: Hsla) -> AnyElement {
    h_flex()
        .py_3()
        .child(meta(text.to_owned(), color))
        .into_any_element()
}

fn model_row(
    ix: usize,
    busy: bool,
    defaults: &Defaults,
    p: &Palette,
    cx: &mut Context<ChatView>,
) -> AnyElement {
    let current = defaults.model.as_ref();
    let label = current.map_or(NOT_SET.into(), |(provider, id)| format!("{provider}/{id}"));
    let choices = defaults.models.iter().map(|model| Choice {
        label: model.label(),
        checked: defaults.is_model(model),
        change: DefaultChange::Model {
            provider: model.provider.clone(),
            id: model.id.clone(),
        },
    });
    let menu = menu_button(
        ("default-model", ix),
        label,
        busy,
        choices.collect(),
        ix,
        cx,
    );
    row(p, "Model", "", menu)
}

fn thinking_row(
    ix: usize,
    busy: bool,
    defaults: &Defaults,
    p: &Palette,
    cx: &mut Context<ChatView>,
) -> AnyElement {
    let current = defaults.thinking_level.as_deref();
    let label = current.map_or(NOT_SET.into(), level_title);
    let choices = thinking_levels(defaults).into_iter().map(|level| Choice {
        label: level_title(&level),
        checked: current == Some(level.as_str()),
        change: DefaultChange::ThinkingLevel(level),
    });
    let id = ("default-thinking", ix);
    let menu = menu_button(id, label, busy, choices.collect(), ix, cx);
    row(p, "Thinking level", "", menu)
}

/// The levels of the default model; all of them when the list does not have that model.
fn thinking_levels(defaults: &Defaults) -> Vec<String> {
    let model = defaults
        .models
        .iter()
        .find(|model| defaults.is_model(model));
    match model {
        Some(model) => model.thinking_levels.clone(),
        None => THINKING_LEVELS.map(str::to_owned).to_vec(),
    }
}

fn menu_button(
    id: (&'static str, usize),
    label: String,
    busy: bool,
    choices: Vec<Choice>,
    ix: usize,
    cx: &mut Context<ChatView>,
) -> impl IntoElement + use<> {
    let view = cx.entity().downgrade();
    let choices = std::rc::Rc::new(choices);
    Button::new(id)
        .small()
        .label(label)
        .dropdown_caret(true)
        .disabled(busy || choices.is_empty())
        .tab_stop(true)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            choices.iter().fold(menu.scrollable(true), |menu, choice| {
                menu.item(menu_item(&view, choice, ix))
            })
        })
}

fn menu_item(view: &WeakEntity<ChatView>, choice: &Choice, ix: usize) -> PopupMenuItem {
    let (view, change) = (view.clone(), choice.change.clone());
    PopupMenuItem::new(choice.label.clone())
        .checked(choice.checked)
        .on_click(move |_, _, cx| {
            let changed = view.update(cx, |this, cx| this.change_default_model(ix, &change, cx));
            if let Err(err) = changed {
                log::warn!("set the default model: {err}");
            }
        })
}

#[cfg(test)]
mod tests;
