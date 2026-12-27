//! Rendering of the sessions search header, grouped list and row actions.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_widgets::{Palette, list_row};

use super::super::rpx;
use super::{
    ChatView, Entry, Group, Removal, SessionsView, folded_flags, is_machine_folded,
    is_project_folded, project_name,
};
use crate::app::field::field;
use crate::app::shortcuts::{hint, with_key};
use crate::picker::turn_tooltip;
use crate::theme::tokens;

/// Left padding of a project header: its folder icon is under the machine name.
const PROJECT_INDENT: f32 = 34.;
/// Left margin of a session row: its dot is under the project name.
const SESSION_INDENT: f32 = 40.;

/// Scope filter shortcuts separately from the inline rename field.
const FILTER_CONTEXT: &str = "PiSessionsFilter";

fn rename_tip(cx: &App) -> String {
    let keys = [hint("rename", cx), hint("rename_selected", cx)];
    let keys: Vec<_> = keys.into_iter().filter(|key| !key.is_empty()).collect();
    if keys.is_empty() {
        return "Rename".into();
    }
    format!("Rename ({})", keys.join(" or "))
}

fn session_keys_hint(archived: bool, cx: &App) -> String {
    let key = |id, what: &str| {
        let key = hint(id, cx);
        (!key.is_empty()).then(|| format!("{key} {what}"))
    };
    let hints = if archived {
        vec![
            Some("Enter restore and open".to_owned()),
            key("toggle_archived", "active"),
        ]
    } else {
        vec![
            Some("Enter open".to_owned()),
            key("rename", "rename"),
            key("delete_selected", "delete"),
            key("archive_selected", "archive"),
            key("toggle_archived", "archived"),
        ]
    };
    let close = Some("Esc close".to_owned());
    let shown: Vec<_> = hints.into_iter().chain([close]).flatten().collect();
    shown.join(" · ")
}

impl ChatView {
    /// The search header and list body share the same matching sessions.
    pub(in crate::app) fn render_sessions_view(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        let view = self.sessions_view()?;
        let muted = tokens::muted_text(cx);
        let entries = self.matching_entries(cx);
        let folded = folded_flags(&entries, &self.toggled_groups);
        let shown: Vec<_> = entries
            .iter()
            .enumerate()
            .filter_map(|(ix, entry)| (!folded[ix]).then_some(entry))
            .collect();
        let selected = shown
            .get(view.selected.index(&shown))
            .map(|entry| entry.key());
        let rows: Vec<_> = folded
            .into_iter()
            .enumerate()
            .map(|(ix, hidden)| {
                // Keep one child per match for scroll indexing, even if only its headers show.
                // Its id tells apart the headers of a machine or project listed at two ranks.
                let (host, session_id) = entries[ix].key();
                let group = v_flex()
                    .id(SharedString::from(format!(
                        "session-group-{host}-{session_id}"
                    )))
                    .children(self.entry_headers(&entries, ix, cx));
                if hidden {
                    group
                } else {
                    group.child(self.render_entry_row(
                        view,
                        ix,
                        &entries[ix],
                        selected.as_ref(),
                        cx,
                    ))
                }
            })
            .collect();
        let keys = session_keys_hint(view.archived, cx);
        Some((
            Self::render_sessions_search(view, entries.len(), cx),
            v_flex()
                .flex_1()
                .min_h_0()
                .px_6()
                .pt_2()
                .gap_2()
                .child(
                    div()
                        .id("session-entries")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&view.scroll)
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .child(
                    div()
                        .pb_2()
                        .text_xs()
                        .text_color(muted)
                        .whitespace_nowrap()
                        .truncate()
                        .child(keys),
                )
                .into_any_element(),
        ))
    }

    /// A machine's name above its first session, and a project's name above
    /// its first session in that machine.
    fn entry_headers(
        &self,
        entries: &[Entry],
        ix: usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let entry = &entries[ix];
        let previous = ix.checked_sub(1).map(|ix| &entries[ix]);
        let new_machine = previous.is_none_or(|p| p.host != entry.host);
        let new_project = new_machine || previous.is_some_and(|p| p.cwd != entry.cwd);
        if !new_project {
            return Vec::new();
        }
        let machine_folded = is_machine_folded(&self.toggled_groups, entry);
        let machine = new_machine
            .then(|| machine_header(entry, ix == 0, machine_folded, cx).into_any_element());
        let project = (!machine_folded).then(|| {
            let folded = is_project_folded(&self.toggled_groups, entry);
            let image = self.project_icons.for_cwd(&entry.cwd);
            project_header(entry, image, new_machine, folded, cx).into_any_element()
        });
        machine.into_iter().chain(project).collect()
    }

    /// One session row: status dot, title or rename field, removal note,
    /// detail, and the actions of the selected or archived entry.
    fn render_entry_row(
        &self,
        view: &SessionsView,
        ix: usize,
        entry: &Entry,
        selected: Option<&(usize, String)>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let clicked_key = entry.key();
        let is_selected = selected == Some(&clicked_key);
        let title = Self::render_entry_title(view, entry, &clicked_key, is_selected);
        let note = Self::render_entry_note(view, &clicked_key, is_selected, cx);
        Self::entry_row_shell(entry, clicked_key, is_selected, view.archived, cx)
            .child(Self::render_entry_dot(entry, cx))
            .child(div().flex_1().min_w_0().child(title))
            .children(note)
            .child(Self::render_entry_detail(entry, is_selected, cx))
            .map(|el| match view.archived {
                true => el.child(self.restore_button(ix, entry, cx)),
                false => el.when(is_selected, |el| el.child(self.entry_actions(entry, cx))),
            })
    }

    fn entry_row_shell(
        entry: &Entry,
        clicked_key: (usize, String),
        is_selected: bool,
        archived: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = (SharedString::from(entry.session_id.clone()), entry.host);
        list_row(id, &Palette::of(cx), entry.label.clone(), is_selected)
            .debug_selector(|| format!("session-entry-{}", entry.session_id))
            .aria_description(entry_description(entry))
            .ml(rpx(SESSION_INDENT))
            .px_3()
            .py(rpx(1.))
            .gap_2()
            .text_sm()
            .cursor_pointer()
            .when(entry.muted && !is_selected, |el| {
                el.text_color(tokens::muted_text(cx))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if this
                    .sessions_view()
                    .is_some_and(|view| view.archived == archived)
                {
                    this.click_session_entry(&clicked_key, window, cx);
                }
            }))
    }

    fn render_entry_dot(entry: &Entry, cx: &App) -> Div {
        div()
            .flex_none()
            .size(rpx(8.))
            .rounded_full()
            .when(entry.running, |el| el.bg(tokens::completed(cx)))
    }

    fn render_entry_title(
        view: &SessionsView,
        entry: &Entry,
        clicked_key: &(usize, String),
        is_selected: bool,
    ) -> AnyElement {
        let renaming = view
            .rename
            .as_ref()
            .filter(|editor| is_selected && editor.key == *clicked_key)
            .map(|editor| editor.input.clone());
        match renaming {
            Some(input) => div()
                .id("session-rename-field")
                .debug_selector(|| "session-rename-field".to_owned())
                .w_full()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(Input::new(&input).small())
                .into_any_element(),
            None => div()
                .truncate()
                .child(entry.label.clone())
                .into_any_element(),
        }
    }

    fn render_entry_note(
        view: &SessionsView,
        clicked_key: &(usize, String),
        is_selected: bool,
        cx: &App,
    ) -> Option<Div> {
        (is_selected && view.armed.as_ref() == Some(clicked_key)).then(|| {
            let delete = hint("delete_selected", cx);
            let delete = if delete.is_empty() {
                "Delete".into()
            } else {
                delete
            };
            div()
                .flex_none()
                .text_xs()
                .text_color(tokens::small_text(tokens::error(cx), cx))
                .child(format!("{delete} again deletes this session"))
        })
    }

    fn render_entry_detail(entry: &Entry, is_selected: bool, cx: &App) -> Stateful<Div> {
        let foreground = cx.theme().foreground;
        let muted = tokens::muted_text(cx);
        let detail_color = match (is_selected, entry.turn_busy) {
            (true, Some(false)) => foreground.opacity(0.65),
            (true, _) => foreground.opacity(0.8),
            (false, Some(false)) => muted.opacity(0.8),
            (false, _) => muted,
        };
        div()
            .id("session-detail")
            .flex_none()
            .text_xs()
            .text_color(detail_color)
            .child(entry.detail.clone())
            .when_some(entry.turn_busy, |el, busy| {
                el.tooltip(move |window, cx| Tooltip::new(turn_tooltip(busy)).build(window, cx))
            })
    }

    /// A click selects, and opens a running session (nothing to resume);
    /// Enter opens any. The click takes the focus from the search field:
    /// give it back, so typing filters.
    fn click_session_entry(
        &mut self,
        clicked_key: &(usize, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = self.filtered_entries(cx);
        if let Some(index) = entries.iter().position(|e| e.matches_key(clicked_key)) {
            let entry = &entries[index];
            if entry.running {
                self.open_entry(entry, window, cx);
                return;
            }
            if let Some(view) = self.sessions_view_mut() {
                view.selected.select(&entries, index);
                view.armed = None;
            }
        }
        self.focus_sessions_filter(window, cx);
        cx.notify();
    }

    /// Count all matches, including sessions inside folded groups.
    fn render_sessions_search(
        view: &SessionsView,
        matches: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = crate::worklog::plural(matches, "session");
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(div().flex_1().key_context(FILTER_CONTEXT).child(field(
                Input::new(&view.filter).small(),
                &view.filter,
                cx,
            )))
            .child(archived_toggle(view.archived, cx))
            .child(
                div()
                    .debug_selector(move || format!("session-match-count-{matches}"))
                    .flex_none()
                    .text_xs()
                    .text_color(tokens::muted_text(cx))
                    .child(count),
            )
            .into_any_element()
    }

    /// Rename, archive and delete buttons for the selected entry; an entry
    /// that runs can only be renamed.
    fn entry_actions(&self, entry: &Entry, cx: &mut Context<Self>) -> impl IntoElement {
        let rename = entry.key();
        let button = |id: &'static str, icon, tip: String| {
            action_button(id, icon, tip, cx).debug_selector(|| id.to_owned())
        };
        h_flex()
            .flex_none()
            .gap_1()
            .child(
                button("entry-rename", Lucide::Pencil, rename_tip(cx)).on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.start_rename(Some(&rename), window, cx);
                    },
                )),
            )
            .when(!entry.running, |el| {
                let archive = entry.key();
                let delete = entry.key();
                el.child(
                    button(
                        "entry-archive",
                        Lucide::Archive,
                        with_key("Archive", "archive_selected", cx),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.remove_selected(Removal::Archive, Some(&archive), cx);
                    })),
                )
                .child(
                    button(
                        "entry-delete",
                        Lucide::Trash,
                        with_key("Delete, press twice", "delete_selected", cx),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.remove_selected(Removal::Delete, Some(&delete), cx);
                    })),
                )
            })
    }
}

impl ChatView {
    /// An archived entry's Restore button: restores that entry, which
    /// stays closed.
    fn restore_button(&self, ix: usize, entry: &Entry, cx: &mut Context<Self>) -> impl IntoElement {
        let (host, session_id) = entry.key();
        action_button(
            ("entry-restore", ix),
            Lucide::ArchiveRestore,
            "Restore (Enter restores and opens)",
            cx,
        )
        .aria_label(format!("Restore {}", entry.label))
        .debug_selector(|| format!("restore-session-{host}-{session_id}"))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            if !this.archived_shown() {
                return;
            }
            // The click took the focus from the search field: give it back.
            this.focus_sessions_filter(window, cx);
            this.restore_entry(host, &session_id, false, cx);
        }))
    }
}

/// An entry's machine and directory, and that a worker runs it (its dot).
fn entry_description(entry: &Entry) -> String {
    let running = if entry.running { "Running · " } else { "" };
    format!("{running}{} · {}", entry.machine, entry.cwd)
}

/// A row action: an icon with a tooltip, which is also its accessible name.
fn action_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    tip: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let tip = tip.into();
    let name = tip.clone();
    let theme = cx.theme();
    let (muted, secondary, foreground) =
        (tokens::muted_text(cx), theme.secondary, theme.foreground);
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .flex_none()
        .size(rpx(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .text_color(muted)
        .hover(move |el| el.bg(secondary).text_color(foreground))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(Icon::new(icon).size(rpx(14.)))
}

/// Next to the search field: lists the archived sessions, filled with the
/// highlight color while they are shown.
fn archived_toggle(on: bool, cx: &mut Context<ChatView>) -> impl IntoElement {
    let theme = cx.theme();
    let (accent, secondary, muted, foreground) = (
        theme.accent,
        theme.secondary,
        tokens::muted_text(cx),
        theme.foreground,
    );
    h_flex()
        .id("sessions-archived")
        .role(Role::Button)
        .aria_label("Archived sessions")
        .aria_toggled(on.into())
        .flex_none()
        .h(rpx(26.))
        .px_2()
        .gap(rpx(6.))
        .rounded_md()
        .cursor_pointer()
        .text_sm()
        .map(|el| match on {
            true => el.bg(accent).text_color(foreground),
            false => el
                .text_color(muted)
                .hover(move |el| el.bg(secondary).text_color(foreground)),
        })
        .tooltip(|window, cx| {
            let tip = with_key("Archived sessions", "toggle_archived", cx);
            Tooltip::new(tip).build(window, cx)
        })
        .on_click(cx.listener(|this, _, window, cx| this.toggle_archived(window, cx)))
        .child(Icon::new(Lucide::Archive).size(rpx(14.)))
        .child("Archived")
}

/// A header's fold chevron: right when folded, down when not.
fn fold_chevron(folded: bool, cx: &App) -> Icon {
    let icon = if folded {
        Lucide::ChevronRight
    } else {
        Lucide::ChevronDown
    };
    Icon::new(icon)
        .size(rpx(12.))
        .text_color(tokens::muted_text(cx))
}

/// The first level above a machine's sessions: a fold chevron, a server
/// icon and the machine name; a click folds or unfolds the machine. A line
/// above it separates it from the previous machine.
fn machine_header(
    entry: &Entry,
    first: bool,
    folded: bool,
    cx: &mut Context<ChatView>,
) -> AnyElement {
    let group: Group = (entry.machine.clone(), None);
    let id = SharedString::from(format!("machine-header-{}", entry.machine));
    let theme = cx.theme();
    h_flex()
        .id(id.clone())
        .debug_selector(|| id.to_string())
        .role(Role::Button)
        .aria_label(entry.machine.clone())
        .aria_expanded(!folded)
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.focus_sessions_filter(window, cx);
            this.toggle_group(group.clone(), cx);
        }))
        .h(rpx(22.))
        .px_3()
        .gap_2()
        .when(!first, |el| {
            el.mt(rpx(4.))
                .pt(rpx(2.))
                .border_t_1()
                .border_color(theme.border)
        })
        .child(fold_chevron(folded, cx))
        .child(
            Icon::new(Lucide::Server)
                .size(rpx(14.))
                .text_color(tokens::muted_text(cx)),
        )
        .child(machine_header_label(entry, cx))
        .into_any_element()
}

fn machine_header_label(entry: &Entry, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .min_w_0()
        .truncate()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.foreground)
        .child(entry.machine.clone())
}

/// The second level, under the machine: a fold chevron, the project image,
/// the last component of the directory, then the full directory in a muted
/// color; a click folds or unfolds the project.
fn project_header(
    entry: &Entry,
    image: Option<std::path::PathBuf>,
    first_in_machine: bool,
    folded: bool,
    cx: &mut Context<ChatView>,
) -> AnyElement {
    let group: Group = (entry.machine.clone(), Some(entry.cwd.clone()));
    let id = SharedString::from(format!("project-header-{}-{}", entry.machine, entry.cwd));
    let name = project_name(&entry.cwd);
    let on_click = cx.listener(move |this, _, window, cx| {
        this.focus_sessions_filter(window, cx);
        this.toggle_group(group.clone(), cx);
    });
    let theme = cx.theme();
    h_flex()
        .id(id.clone())
        .debug_selector(|| id.to_string())
        .role(Role::Button)
        .aria_label(name.to_owned())
        .aria_description(entry.cwd.clone())
        .aria_expanded(!folded)
        .cursor_pointer()
        .on_click(on_click)
        .pl(rpx(PROJECT_INDENT))
        .pr_3()
        .pt(if first_in_machine { rpx(0.) } else { rpx(2.) })
        .gap(rpx(6.))
        .child(fold_chevron(folded, cx))
        .child(super::sidebar::project_image(image, cx))
        .child(
            div()
                .flex_none()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(name.to_owned()),
        )
        .children((name != entry.cwd).then(|| project_header_path(entry, cx)))
        .into_any_element()
}

fn project_header_path(entry: &Entry, cx: &App) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_xs()
        .text_color(tokens::muted_text(cx))
        .child(entry.cwd.clone())
}
