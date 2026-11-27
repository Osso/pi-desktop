//! Ctrl+L: every session on every machine as the main body, as `pi -r`
//! lists them. Type to filter; Up/Down move; Enter or a click opens;
//! Ctrl+R renames (Enter saves, Esc cancels); Ctrl+D deletes and
//! Ctrl+Shift+A archives an ended session (each asks for the same key
//! again); Esc or Ctrl+L closes.

use gpui_kit::assets::IconName as Lucide;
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

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-r", RenameSelected, Some(SESSIONS_CONTEXT)),
        KeyBinding::new("ctrl-d", DeleteSelected, Some(SESSIONS_CONTEXT)),
        KeyBinding::new("ctrl-shift-a", ArchiveSelected, Some(SESSIONS_CONTEXT)),
    ]);
}

/// One listed session.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entry {
    pub host: usize,
    pub session_id: String,
    pub label: String,
    pub running: bool,
    /// Age, state and `machine:cwd`.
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
    _subscriptions: Vec<Subscription>,
}

/// Every machine's sessions whose label, machine or directory contain every
/// word of `query` (ignoring case), newest first.
pub(super) fn session_entries(hosts: &[Host], query: &str, now: i64) -> Vec<Entry> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut listed: Vec<(Option<i64>, Entry)> = hosts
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
                detail: format!(
                    "{}  ·  {state}  ·  {}:{}",
                    age(session.last_active_at, now),
                    host.host_id,
                    session.cwd
                ),
            };
            (session.last_active_at, entry)
        })
        .filter(|(_, entry)| {
            let text = format!("{} {}", entry.label, entry.detail).to_lowercase();
            words.iter().all(|word| text.contains(word))
        })
        .collect();
    listed.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    listed.into_iter().map(|(_, entry)| entry).collect()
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
            }
            "down" if view.rename.is_none() => {
                view.selected = (view.selected + 1).min(count.saturating_sub(1));
                view.armed = None;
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
                    Some(input) => Input::new(&input).into_any_element(),
                    None => div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(entry.label.clone())
                        .into_any_element(),
                };
                let note = armed.map(|removal| match removal {
                    Removal::Delete => "Ctrl+D again deletes this session",
                    Removal::Archive => "Ctrl+Shift+A again archives this session",
                });
                h_flex()
                    .id(("session-entry", ix))
                    .w_full()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .rounded_md()
                    .cursor_pointer()
                    .map(|el| match is_selected {
                        true => el.bg(accent),
                        false => el.hover(|el| el.bg(accent.opacity(0.5))),
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(view) = this.sessions_view.as_mut() {
                            view.selected = ix;
                        }
                        this.open_selected_entry(window, cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .size(rpx(8.))
                            .rounded_full()
                            .when(entry.running, |el| el.bg(tokens::completed())),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(title)
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(muted)
                                    .child(entry.detail.clone()),
                            )
                            .children(note.map(|note| {
                                div().text_xs().text_color(tokens::error()).child(note)
                            })),
                    )
                    .when(is_selected, |el| el.child(self.entry_actions(entry, cx)))
            })
            .collect::<Vec<_>>();
        let count = format!("{} sessions", entries.len());
        let keys = "↑↓ move  ·  Enter open  ·  Ctrl+R rename  ·  Ctrl+D delete  ·  Ctrl+Shift+A archive  ·  Esc close";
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
                                .text_xl()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Sessions"),
                        )
                        .child(div().text_sm().text_color(muted).child(count)),
                )
                .child(Input::new(&view.filter))
                .child(
                    div()
                        .id("session-entries")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(v_flex().gap_px().children(rows)),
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
                .size(rpx(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .text_color(muted)
                .hover(move |el| el.bg(secondary).text_color(foreground))
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .child(Icon::new(icon).size(rpx(16.)))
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
                    button(
                        "entry-archive",
                        Lucide::Archive,
                        "Archive (Ctrl+Shift+A, twice)",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.remove_selected(Removal::Archive, cx);
                    })),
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
    fn lists_every_machine_newest_first_and_filters_by_every_word() {
        let hosts = [
            host(
                "aso",
                &[
                    json!({"sessionId": "a1", "name": "Footer fix", "cwd": "/p/desk", "status": "ended", "lastActiveAt": "2026-11-01T00:00:00Z"}),
                    json!({"sessionId": "a2", "firstMessage": "deploy the hub", "cwd": "/p/pi", "status": "running", "owner": "server", "runtimeInstanceId": "r", "lastActiveAt": "2026-11-03T00:00:00Z"}),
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
        assert_eq!(order, [(0, "a2"), (1, "l1"), (0, "a1")]);
        assert_eq!(all[0].label, "deploy the hub");
        assert!(all[0].running);
        assert!(all[0].detail.contains("running  ·  aso:/p/pi"));
        let desk: Vec<_> = session_entries(&hosts, "DESK laptop", now)
            .into_iter()
            .map(|e| e.session_id)
            .collect();
        assert_eq!(desk, ["l1"]);
    }
}
