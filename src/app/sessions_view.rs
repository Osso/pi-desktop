//! Ctrl+L: every session on every machine as the main body, as `pi -r`
//! lists them, grouped by project. Type to filter; Up/Down or a click
//! select; Enter opens; Ctrl+R renames (Enter saves, Esc cancels); Ctrl+D
//! deletes and Ctrl+A archives an ended session (each asks for the same
//! key again); Esc or Ctrl+L closes.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{ChatView, rpx};
use crate::picker::age;
use crate::server::Host;
use crate::theme::tokens;

actions!(
    pi_sessions,
    [RenameSelected, DeleteSelected, ArchiveSelected]
);

/// Deeper than the chat context, so Ctrl+D here is not the diff toggle.
const SESSIONS_CONTEXT: &str = "PiSessions";
/// Around the search field: Ctrl+A there archives (as in `pi -r`) instead
/// of the text field's own Ctrl+A. The rename field keeps its Ctrl+A.
const FILTER_CONTEXT: &str = "PiSessionsFilter";

/// Bound after gpui-kit's keys, so at the text field's depth these win.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-r", RenameSelected, Some(SESSIONS_CONTEXT)),
        KeyBinding::new("ctrl-d", DeleteSelected, Some(SESSIONS_CONTEXT)),
        KeyBinding::new("ctrl-a", ArchiveSelected, Some("PiSessionsFilter > Input")),
    ]);
}

/// One listed session.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entry {
    pub host: usize,
    pub session_id: String,
    pub label: String,
    pub running: bool,
    /// `machine:cwd`: entries are grouped under it.
    pub project: String,
    /// Age and state.
    pub detail: String,
}

impl Entry {
    /// Machine and session id: what stays the same while the list refreshes.
    fn key(&self) -> (usize, String) {
        (self.host, self.session_id.clone())
    }
}

/// What the next press of a destructive key confirms.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Removal {
    Delete,
    Archive,
}

pub(super) struct SessionsView {
    filter: Entity<InputState>,
    /// Index into the filtered entries.
    selected: usize,
    /// The new name being typed for a session: (machine, session id).
    rename: Option<((usize, String), Entity<InputState>)>,
    /// A delete or archive asked for once on a session.
    armed: Option<((usize, String), Removal)>,
    /// Keeps the selected entry in view.
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

/// Every machine's sessions whose label, machine or directory contain every
/// word of `query` (ignoring case), grouped by project (`machine:cwd`):
/// the project with the newest session first, newest first inside it.
pub(super) fn session_entries(hosts: &[Host], query: &str, now: i64) -> Vec<Entry> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let listed: Vec<(Option<i64>, Entry)> = hosts
        .iter()
        .enumerate()
        .flat_map(|(ix, host)| host.sessions.iter().map(move |s| (ix, host, s)))
        .map(|(ix, host, session)| {
            let state = match (session.running, session.in_terminal()) {
                (true, true) => "running in a terminal",
                (true, false) => "running",
                (false, _) => "ended",
            };
            let entry = Entry {
                host: ix,
                session_id: session.session_id.clone(),
                label: session.label(),
                running: session.running,
                project: format!("{}:{}", host.host_id, session.cwd),
                detail: format!("{}  ·  {state}", age(session.last_active_at, now)),
            };
            (session.last_active_at, entry)
        })
        .filter(|(_, entry)| {
            let text = format!("{} {}", entry.label, entry.project).to_lowercase();
            words.iter().all(|word| text.contains(word))
        })
        .collect();
    let mut newest: std::collections::HashMap<&str, Option<i64>> = Default::default();
    for (at, entry) in &listed {
        let top = newest.entry(entry.project.as_str()).or_default();
        *top = (*top).max(*at);
    }
    let mut keyed: Vec<_> = listed
        .iter()
        .map(|(at, entry)| {
            let group = newest[entry.project.as_str()];
            (
                std::cmp::Reverse(group),
                entry.project.clone(),
                std::cmp::Reverse(*at),
                entry.clone(),
            )
        })
        .collect();
    keyed.sort_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
    keyed.into_iter().map(|(.., entry)| entry).collect()
}

impl ChatView {
    /// Ctrl+L: show the session list, or close it when shown.
    pub(super) fn toggle_sessions_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sessions_view.is_some() {
            self.close_sessions_view(window, cx);
            return;
        }
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Search sessions"));
        let subscription = cx.subscribe_in(
            &filter,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if let Some(view) = this.sessions_view.as_mut() {
                        view.selected = 0;
                        view.armed = None;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.open_selected_entry(window, cx),
                _ => {}
            },
        );
        filter.update(cx, |input, cx| input.focus(window, cx));
        self.sessions_view = Some(SessionsView {
            filter,
            selected: 0,
            rename: None,
            armed: None,
            scroll: ScrollHandle::new(),
            _subscriptions: vec![subscription],
        });
        cx.notify();
    }

    fn close_sessions_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sessions_view = None;
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn filtered_entries(&self, cx: &App) -> Vec<Entry> {
        let query = self
            .sessions_view
            .as_ref()
            .map(|view| view.filter.read(cx).value().to_string())
            .unwrap_or_default();
        session_entries(&self.hosts.list, &query, super::sidebar::unix_now())
    }

    fn selected_entry(&self, cx: &App) -> Option<Entry> {
        let view = self.sessions_view.as_ref()?;
        let entries = self.filtered_entries(cx);
        entries
            .get(view.selected.min(entries.len().checked_sub(1)?))
            .cloned()
    }

    fn open_selected_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.selected_entry(cx) else {
            return;
        };
        self.close_sessions_view(window, cx);
        self.open_session(entry.host, &entry.session_id, cx);
    }

    fn on_sessions_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.filtered_entries(cx).len();
        let Some(view) = self.sessions_view.as_mut() else {
            return;
        };
        match event.keystroke.key.as_str() {
            "escape" if view.rename.is_some() => {
                view.rename = None;
                view.filter.update(cx, |input, cx| input.focus(window, cx));
            }
            "escape" => self.close_sessions_view(window, cx),
            "up" if view.rename.is_none() => {
                view.selected = view.selected.saturating_sub(1);
                view.armed = None;
                view.scroll.scroll_to_item(view.selected);
            }
            "down" if view.rename.is_none() => {
                view.selected = (view.selected + 1).min(count.saturating_sub(1));
                view.armed = None;
                view.scroll.scroll_to_item(view.selected);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.selected_entry(cx) else {
            return;
        };
        let current = self.hosts.list[entry.host]
            .session(&entry.session_id)
            .and_then(|s| s.name.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Session name");
            state.set_value(current, window, cx);
            state
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let name = input.read(cx).value().to_string();
                    this.finish_rename(&name, window, cx);
                }
            },
        );
        input.update(cx, |input, cx| input.focus(window, cx));
        if let Some(view) = self.sessions_view.as_mut() {
            view.armed = None;
            view.rename = Some((entry.key(), input));
            view._subscriptions.push(subscription);
        }
        cx.notify();
    }

    fn finish_rename(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.sessions_view.as_mut() else {
            return;
        };
        let Some(((host, session_id), _)) = view.rename.take() else {
            return;
        };
        view.filter.update(cx, |input, cx| input.focus(window, cx));
        let renamed = self.hosts.rename_session(host, &session_id, name);
        self.after_request(renamed, cx);
        cx.notify();
    }

    /// The first press arms a delete or archive of the selected entry; the
    /// same key again does it.
    fn remove_selected(&mut self, removal: Removal, cx: &mut Context<Self>) {
        let Some(entry) = self.selected_entry(cx) else {
            return;
        };
        let Some(view) = self.sessions_view.as_mut() else {
            return;
        };
        let target = (entry.key(), removal);
        if view.armed.as_ref() != Some(&target) {
            view.armed = Some(target);
            cx.notify();
            return;
        }
        view.armed = None;
        let removed = match removal {
            Removal::Delete => self.hosts.delete_session(entry.host, &entry.session_id),
            Removal::Archive => self.hosts.archive_session(entry.host, &entry.session_id),
        };
        self.after_request(removed, cx);
        cx.notify();
    }

    /// The list in place of the transcript.
    pub(super) fn render_sessions_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.sessions_view.as_ref()?;
        let accent = cx.theme().accent;
        let muted = cx.theme().muted_foreground;
        let entries = self.filtered_entries(cx);
        let selected = view.selected.min(entries.len().saturating_sub(1));
        let rows = entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| {
                let is_selected = ix == selected;
                let renaming = view
                    .rename
                    .as_ref()
                    .filter(|(key, _)| is_selected && *key == entry.key())
                    .map(|(_, input)| input.clone());
                let armed = view
                    .armed
                    .as_ref()
                    .filter(|(key, _)| is_selected && *key == entry.key())
                    .map(|(_, removal)| *removal);
                let title = match renaming {
                    Some(input) => Input::new(&input).small().into_any_element(),
                    None => div()
                        .truncate()
                        .child(entry.label.clone())
                        .into_any_element(),
                };
                // A project's name above its first session.
                let header = (ix == 0 || entries[ix - 1].project != entry.project).then(|| {
                    div()
                        .pt(if ix == 0 { rpx(0.) } else { rpx(10.) })
                        .pb_1()
                        .px_3()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .truncate()
                        .child(entry.project.clone())
                        .into_any_element()
                });
                let note = armed.map(|removal| match removal {
                    Removal::Delete => "Ctrl+D again deletes this session",
                    Removal::Archive => "Ctrl+A again archives this session",
                });
                let row = h_flex()
                    .id(("session-entry", ix))
                    .w_full()
                    .px_3()
                    .py_1()
                    .gap_2()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .map(|el| match is_selected {
                        true => el.bg(accent),
                        false => el.hover(|el| el.bg(accent.opacity(0.5))),
                    })
                    // A click selects; Enter opens.
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(view) = this.sessions_view.as_mut() {
                            view.selected = ix;
                            view.armed = None;
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_none()
                            .size(rpx(8.))
                            .rounded_full()
                            .when(entry.running, |el| el.bg(tokens::completed())),
                    )
                    .child(div().flex_1().min_w_0().child(title))
                    .children(note.map(|note| {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(tokens::error())
                            .child(note)
                    }))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(entry.detail.clone()),
                    )
                    .when(is_selected, |el| el.child(self.entry_actions(entry, cx)));
                // One child per entry, so the scroll handle's item index is the entry's.
                v_flex().children(header).child(row)
            })
            .collect::<Vec<_>>();
        let count = format!("{} sessions", entries.len());
        let keys = "↑↓ or click select  ·  Enter open  ·  Ctrl+R rename  ·  Ctrl+D delete  ·  Ctrl+A archive  ·  Esc close";
        Some(
            v_flex()
                .flex_1()
                .min_h_0()
                .px_6()
                .pt_4()
                .gap_3()
                .key_context(SESSIONS_CONTEXT)
                .capture_key_down(cx.listener(Self::on_sessions_key))
                .on_action(
                    cx.listener(|this, _: &RenameSelected, window, cx| {
                        this.start_rename(window, cx)
                    }),
                )
                .on_action(cx.listener(|this, _: &DeleteSelected, _, cx| {
                    this.remove_selected(Removal::Delete, cx)
                }))
                .on_action(cx.listener(|this, _: &ArchiveSelected, _, cx| {
                    this.remove_selected(Removal::Archive, cx)
                }))
                .child(
                    h_flex()
                        .justify_between()
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Sessions"),
                        )
                        .child(div().text_xs().text_color(muted).child(count)),
                )
                .child(
                    div()
                        .key_context(FILTER_CONTEXT)
                        .child(Input::new(&view.filter).small()),
                )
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
                .child(div().pb_3().text_xs().text_color(muted).child(keys))
                .into_any_element(),
        )
    }

    /// Rename, archive and delete buttons for the selected entry; an entry
    /// that runs can only be renamed.
    fn entry_actions(&self, entry: &Entry, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, secondary, foreground) = {
            let theme = cx.theme();
            (theme.muted_foreground, theme.secondary, theme.foreground)
        };
        let button = move |id: &'static str, icon: Lucide, tip: &'static str| {
            div()
                .id(id)
                .flex_none()
                .size(rpx(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .text_color(muted)
                .hover(move |el| el.bg(secondary).text_color(foreground))
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .child(Icon::new(icon).size(rpx(14.)))
        };
        h_flex()
            .flex_none()
            .gap_1()
            .child(
                button("entry-rename", Lucide::Pencil, "Rename (Ctrl+R)").on_click(cx.listener(
                    |this, _, window, cx| {
                        cx.stop_propagation();
                        this.start_rename(window, cx);
                    },
                )),
            )
            .when(!entry.running, |el| {
                el.child(
                    button("entry-archive", Lucide::Archive, "Archive (Ctrl+A, twice)").on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.remove_selected(Removal::Archive, cx);
                        }),
                    ),
                )
                .child(
                    button("entry-delete", Lucide::Trash, "Delete (Ctrl+D, twice)").on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.remove_selected(Removal::Delete, cx);
                        }),
                    ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::session_entries;
    use crate::server::{Host, SessionSummary};
    use serde_json::json;

    fn host(id: &str, sessions: &[serde_json::Value]) -> Host {
        let mut host = Host::new(id.to_owned(), false);
        host.sessions = sessions
            .iter()
            .map(|s| SessionSummary::from_value(s).unwrap())
            .collect();
        host
    }

    #[test]
    fn groups_every_machine_by_project_newest_first_and_filters_by_every_word() {
        let hosts = [
            host(
                "aso",
                &[
                    json!({"sessionId": "a1", "name": "Footer fix", "cwd": "/p/desk", "status": "ended", "lastActiveAt": "2026-11-01T00:00:00Z"}),
                    json!({"sessionId": "a2", "firstMessage": "deploy the hub", "cwd": "/p/pi", "status": "running", "owner": "server", "runtimeInstanceId": "r", "lastActiveAt": "2026-11-03T00:00:00Z"}),
                    json!({"sessionId": "a3", "name": "Theme", "cwd": "/p/desk", "status": "ended", "lastActiveAt": "2026-11-04T00:00:00Z"}),
                ],
            ),
            host(
                "laptop",
                &[
                    json!({"sessionId": "l1", "name": "Sidebar", "cwd": "/p/desk", "status": "ended", "lastActiveAt": "2026-11-02T00:00:00Z"}),
                ],
            ),
        ];
        let now = 1_795_000_000;
        let all = session_entries(&hosts, "", now);
        let order: Vec<_> = all
            .iter()
            .map(|e| (e.host, e.session_id.as_str()))
            .collect();
        // aso:/p/desk holds the newest session, so its older one follows it.
        assert_eq!(order, [(0, "a3"), (0, "a1"), (0, "a2"), (1, "l1")]);
        assert_eq!(all[2].label, "deploy the hub");
        assert!(all[2].running);
        assert_eq!(all[2].project, "aso:/p/pi");
        assert!(all[2].detail.ends_with("running"));
        let desk: Vec<_> = session_entries(&hosts, "DESK laptop", now)
            .into_iter()
            .map(|e| e.session_id)
            .collect();
        assert_eq!(desk, ["l1"]);
    }
}
